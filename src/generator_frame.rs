//! Bounded generator continuation-frame and handle ABI contract. This module
//! is pure/host-independent; native guest-Wasm new/next/close emission lives in
//! wasm/generator_runtime.rs and enforces an equal-sized per-module frame profile.
//!
//! Each generator has its own bounded, 8-byte-aligned frame in its actor/
//! tenant-owned guest arena. A handle is (nonzero generation, 32-bit arena
//! offset), not an unguarded pointer and not a cross-actor capability.
//!
//! Header layout (byte offsets):
//!   0  u32 generator type id
//!   4  u32 resume PC
//!   8  u32 lifecycle status
//!   12 u32 generation
//!   16 i64 last yielded value
//!   24 u32 free-list next offset (meaningful only after cleanup)
//!   28 u32 reserved
//!   32 ... per-generator immutable parameter, legacy local, delegated child
//!   56 ... dense persistent typed i64 slots (56–184 bytes per module)
//!
//! The runtime checks generation + arena bounds on handle dereference,
//! recursively closes live delegates on normal/early close, and increments
//! generations before recycling frames. These pure layout utilities do not
//! by themselves prove the runtime's unwinding or isolation properties.

use crate::diag::{Diagnostic, Pos};

pub const FRAME_HEADER_BYTES: u32 = 32;
pub const FRAME_ALIGNMENT: u32 = 8;
pub const MAX_GENERATOR_FRAME_BYTES: u32 = 64 * 1024;
/// The current fixed guest heap is 16 Wasm pages (1 MiB).
pub const MAX_GUEST_ARENA_BYTES: u32 = 16 * 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GeneratorFrameLayout {
    pub parameters_offset: u32,
    pub locals_offset: u32,
    pub delegates_offset: u32,
    pub frame_bytes: u32,
    pub parameters: u32,
    pub locals: u32,
    pub delegates: u32,
}

fn frame_error(pos: Pos, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(pos, "E_GENERATOR_FRAME", message)
}

impl GeneratorFrameLayout {
    /// All slots are 8-byte aligned. Call this AFTER typed IR lowering with
    /// its complete local and temporary count (including hidden iterator
    /// temporaries); an AST-only estimate is a separate admission precheck.
    pub fn new(parameters: u32, locals: u32, delegates: u32, pos: Pos) -> Result<Self, Diagnostic> {
        let end = |base: u32, count: u32| -> Result<u32, Diagnostic> {
            base.checked_add(count.checked_mul(8).ok_or_else(|| frame_error(pos,
                "generator slot byte count overflow"))?).ok_or_else(|| frame_error(pos,
                "generator slot offset overflow"))
        };
        let locals_offset = end(FRAME_HEADER_BYTES, parameters)?;
        let delegates_offset = end(locals_offset, locals)?;
        let frame_bytes = end(delegates_offset, delegates)?;
        if frame_bytes > MAX_GENERATOR_FRAME_BYTES {
            return Err(frame_error(pos, format!(
                "generator frame {} bytes exceeds {}-byte limit",
                frame_bytes, MAX_GENERATOR_FRAME_BYTES
            )));
        }
        Ok(Self {
            parameters_offset: FRAME_HEADER_BYTES,
            locals_offset,
            delegates_offset,
            frame_bytes,
            parameters,
            locals,
            delegates,
        })
    }

    fn offset(&self, base: u32, count: u32, index: u32) -> Option<u32> {
        (index < count).then(|| base + index * 8)
    }

    pub fn parameter_offset(&self, index: u32) -> Option<u32> {
        self.offset(self.parameters_offset, self.parameters, index)
    }

    pub fn local_offset(&self, index: u32) -> Option<u32> {
        self.offset(self.locals_offset, self.locals, index)
    }

    pub fn delegate_offset(&self, index: u32) -> Option<u32> {
        self.offset(self.delegates_offset, self.delegates, index)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GeneratorHandle(u64);

impl GeneratorHandle {
    /// Zero is never a live handle. Reserve the first 8 arena bytes so a
    /// nonzero offset can never alias a null or uninitialized handle.
    pub fn new(offset: u32, generation: u32, pos: Pos) -> Result<Self, Diagnostic> {
        if offset < FRAME_ALIGNMENT || offset % FRAME_ALIGNMENT != 0
            || offset >= MAX_GUEST_ARENA_BYTES || generation == 0 {
            return Err(frame_error(pos,
                "invalid generator arena offset/alignment or zero generation"));
        }
        Ok(Self(((generation as u64) << 32) | offset as u64))
    }

    pub fn from_bits(bits: u64, pos: Pos) -> Result<Self, Diagnostic> {
        let offset = bits as u32;
        let generation = (bits >> 32) as u32;
        Self::new(offset, generation, pos)
    }

    pub fn bits(self) -> u64 { self.0 }
    pub fn arena_offset(self) -> u32 { self.0 as u32 }
    pub fn generation(self) -> u32 { (self.0 >> 32) as u32 }

    pub fn next_generation(self, pos: Pos) -> Result<u32, Diagnostic> {
        self.generation().checked_add(1).ok_or_else(|| frame_error(pos,
            "generator handle generation exhausted; frame reuse prohibited"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum GeneratorState {
    Created = 0,
    Running = 1,
    Suspended = 2,
    Done = 3,
    Closing = 4,
    Closed = 5,
}

impl GeneratorState {
    fn state_error(self, operation: &str, pos: Pos) -> Diagnostic {
        Diagnostic::new(pos, "E_GENERATOR_STATE",
            format!("cannot {operation} a generator in state {self:?}"))
    }

    /// Successful pull grants exclusive resumption of the generator frame.
    /// A DONE iterator remains DONE on repeated pulls. RUNNING is non-reentrant.
    pub fn begin_pull(self, pos: Pos) -> Result<Self, Diagnostic> {
        match self {
            Self::Created | Self::Suspended => Ok(Self::Running),
            Self::Done => Ok(Self::Done),
            _ => Err(self.state_error("resume", pos)),
        }
    }

    pub fn yield_item(self, pos: Pos) -> Result<Self, Diagnostic> {
        if self == Self::Running { Ok(Self::Suspended) }
        else { Err(self.state_error("yield from", pos)) }
    }

    pub fn finish(self, pos: Pos) -> Result<Self, Diagnostic> {
        if self == Self::Running { Ok(Self::Done) }
        else { Err(self.state_error("finish", pos)) }
    }

    /// For a RUNNING generator, closure first requests cancellation and the
    /// active continuation MUST unwind delegated frames before becoming CLOSED.
    pub fn request_close(self) -> Self {
        match self {
            Self::Running => Self::Closing,
            Self::Closed => Self::Closed,
            Self::Closing => Self::Closing,
            _ => Self::Closed,
        }
    }

    pub fn complete_unwind(self, pos: Pos) -> Result<Self, Diagnostic> {
        if self == Self::Closing { Ok(Self::Closed) }
        else { Err(self.state_error("complete cleanup of", pos)) }
    }
}

/// Current guest header (including immutable parameter, legacy counter and child).
pub const GUEST_HEADER_BYTES: u32 = 56;
pub const GUEST_SLOT_CLASSES: usize = 17;

/// Bounded compiler-owned inventory of the exact frame class needed by each
/// generator. This is a layout plan, not an allocator or handle authenticator.
/// The active emitter still uses one module-wide maximum class.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuestClassPlan {
    classes: Vec<u8>,
    used: u32,
    max: u8,
}
impl GuestClassPlan {
    /// Input is one maximum yield-live slot count per generator type.
    pub fn new(counts: &[usize]) -> Option<Self> {
        if counts.len() > 4096 || counts.iter().any(|&n| n >= GUEST_SLOT_CLASSES) {
            return None;
        }
        let mut classes=Vec::new();
        classes.try_reserve_exact(counts.len()).ok()?;
        let mut used=0u32;
        let mut max=0u8;
        for &n in counts {
            let class=n as u8;
            classes.push(class);
            used|=1u32<<class;
            max=max.max(class);
        }
        Some(Self{classes,used,max})
    }
    pub fn max_slots(&self)->usize { self.max as usize }
    pub fn class_of(&self, generator:usize)->Option<u8> { self.classes.get(generator).copied() }
    pub fn used_mask(&self)->u32 { self.used }
    pub fn frame_bytes(class:u8)->Option<u32> {
        if class as usize>=GUEST_SLOT_CLASSES {return None;}
        Some(GUEST_HEADER_BYTES+8*u32::from(class))
    }
    /// Dense global index relative to the start of a future class-head table.
    /// Unused classes have no head. No dynamic allocation or free-list access.
    pub fn head_index(&self,class:u8)->Option<u32> {
        if class as usize>=GUEST_SLOT_CLASSES || self.used&(1u32<<class)==0 {return None;}
        Some((self.used&((1u32<<class)-1)).count_ones())
    }
    pub fn head_count(&self)->u32 { self.used.count_ones() }
}

#[cfg(test)]
mod guest_class_plan_tests {
    use super::*;
    #[test]
    fn exact_classes_and_dense_heads() {
        // All possible subsets of the seventeen exact size classes.
        for mask in 0u32..(1u32<<GUEST_SLOT_CLASSES) {
            let counts:Vec<usize>=(0..GUEST_SLOT_CLASSES).filter(|&i|mask&(1u32<<i)!=0).collect();
            let p=GuestClassPlan::new(&counts).unwrap();
            assert_eq!(p.used_mask(),mask);
            assert_eq!(p.max_slots(),counts.last().copied().unwrap_or(0));
            assert_eq!(p.head_count(),counts.len() as u32);
            for i in 0..GUEST_SLOT_CLASSES {
                assert_eq!(p.head_index(i as u8),counts.iter().position(|&j|j==i).map(|j|j as u32));
                assert_eq!(GuestClassPlan::frame_bytes(i as u8),Some(56+8*i as u32));
            }
            for (i,&c) in counts.iter().enumerate(){assert_eq!(p.class_of(i),Some(c as u8));}
            assert_eq!(p.class_of(counts.len()),None);
        }
        let p=GuestClassPlan::new(&[16,0,16,2]).unwrap();
        assert_eq!(p.head_count(),3);
        assert_eq!(p.class_of(2),Some(16));
        assert_eq!(p.head_index(16),Some(2));
        assert!(GuestClassPlan::new(&[17]).is_none());
        assert!(GuestClassPlan::new(&vec![0;4097]).is_none());
        assert_eq!(p.head_index(255),None);
        assert_eq!(GuestClassPlan::frame_bytes(255),None);
    }
}


/// Reference inventory for a future segregated generator allocator.
/// Counts are in physical capacity classes, not requested classes.
/// Retired backing remains charged. All totals exclude unrelated arena
/// allocations, alignment gaps and allocator metadata.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GuestClassCounts {
    pub live: u32,
    pub reusable: u32,
    pub retired: u32,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GuestBackingCensus {
    pub live_backing: u64,
    pub reusable_backing: u64,
    pub retired_backing: u64,
    pub total_backing: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuestClassChoice {
    Reuse { capacity_class: u8 },
    Fresh { capacity_class: u8 },
}

/// Diagnostic-only census over a fixed 17-class inventory. The supplied
/// budget is for generator backing only, not total arena or process RSS.
pub fn guest_backing_census(
    counts: &[GuestClassCounts; GUEST_SLOT_CLASSES],
    cap: u64,
) -> Option<GuestBackingCensus> {
    let mut out = GuestBackingCensus::default();
    for (i, c) in counts.iter().enumerate() {
        let bytes = u64::from(GuestClassPlan::frame_bytes(i as u8)?);
        out.live_backing = out.live_backing.checked_add(bytes.checked_mul(u64::from(c.live))?)?;
        out.reusable_backing = out.reusable_backing.checked_add(bytes.checked_mul(u64::from(c.reusable))?)?;
        out.retired_backing = out.retired_backing.checked_add(bytes.checked_mul(u64::from(c.retired))?)?;
    }
    out.total_backing = out.live_backing.checked_add(out.reusable_backing)?
        .checked_add(out.retired_backing)?;
    if out.total_backing > cap { return None; }
    Some(out)
}

/// Policy candidate only: prefer the smallest reusable capacity >= request,
/// then a fresh exact-class extent if generator backing and contiguous arena
/// tail both permit it. The caller must separately validate actual list
/// membership, generation, extent provenance and allocator metadata.
/// This function does not mutate the inventory or reserve physical bytes.
pub fn guest_class_choice(
    counts: &[GuestClassCounts; GUEST_SLOT_CLASSES],
    requested_class: u8,
    cap: u64,
    contiguous_tail: u64,
) -> Option<GuestClassChoice> {
    let bytes = u64::from(GuestClassPlan::frame_bytes(requested_class)?);
    let census = guest_backing_census(counts, cap)?;
    for (i, c) in counts.iter().enumerate().skip(requested_class as usize) {
        if c.reusable != 0 {
            return Some(GuestClassChoice::Reuse { capacity_class: i as u8 });
        }
    }
    if bytes <= cap.checked_sub(census.total_backing)? && bytes <= contiguous_tail {
        Some(GuestClassChoice::Fresh { capacity_class: requested_class })
    } else { None }
}

#[cfg(test)]
mod guest_backing_census_tests {
    use super::*;
    #[test]
    fn all_class_masks_choose_smallest_adequate_extent() {
        for mask in 0u32..(1u32<<GUEST_SLOT_CLASSES) {
            let mut counts = [GuestClassCounts::default(); GUEST_SLOT_CLASSES];
            let mut backing = 0u64;
            for (i, c) in counts.iter_mut().enumerate() {
                c.reusable = (mask >> i) & 1;
                backing += u64::from(c.reusable) * (56 + 8*i as u64);
            }
            let census = guest_backing_census(&counts, backing).unwrap();
            assert_eq!(census.reusable_backing, backing);
            assert_eq!(census.total_backing, backing);
            for requested in 0..GUEST_SLOT_CLASSES {
                let expected = (requested..GUEST_SLOT_CLASSES)
                    .find(|&i| mask & (1u32 << i) != 0)
                    .map(|i| GuestClassChoice::Reuse { capacity_class: i as u8 });
                assert_eq!(guest_class_choice(&counts, requested as u8, backing, 0), expected);
                let bytes=56+8*requested as u64;
                let fresh=Some(GuestClassChoice::Fresh { capacity_class: requested as u8 });
                assert_eq!(guest_class_choice(&counts, requested as u8, backing+bytes, bytes),
                    expected.or(fresh));
            }
        }
    }
    #[test]
    fn retired_backing_and_tail_are_never_refunded_by_choice() {
        let mut counts=[GuestClassCounts::default(); GUEST_SLOT_CLASSES];
        counts[0].live=1; counts[1].reusable=1; counts[16].retired=1;
        let c=guest_backing_census(&counts,304).unwrap();
        assert_eq!((c.live_backing,c.reusable_backing,c.retired_backing,c.total_backing),
            (56,64,184,304));
        assert!(guest_backing_census(&counts,303).is_none());
        assert_eq!(guest_class_choice(&counts,0,304,0),
            Some(GuestClassChoice::Reuse{capacity_class:1}));
        assert_eq!(guest_class_choice(&counts,2,376,71),None);
        assert_eq!(guest_class_choice(&counts,2,375,72),None);
        assert_eq!(guest_class_choice(&counts,2,376,72),
            Some(GuestClassChoice::Fresh{capacity_class:2}));
        assert_eq!(guest_class_choice(&counts,17,u64::MAX,u64::MAX),None);
    }
}


/// Diagnostic extent inventory for a *dedicated* contiguous generator arena.
/// Not valid for the current mixed-object Wasm bump heap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuestExtentState { Live, Reusable, Retired }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GuestExtent {
    pub start: u32,
    pub capacity_class: u8,
    pub state: GuestExtentState,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GuestTailPlan {
    pub keep_extents: usize,
    pub new_tail: u32,
    pub candidate_bytes: u32,
}

/// Computes a maximal non-live suffix from a complete contiguous inventory.
/// No memory is freed, no generation is reset, and no charge is refunded.
/// Runtime must authenticate the inventory, establish physical drain, unlink
/// reclaimed free-list nodes and preserve a non-reused issuance namespace
/// before committing a trim. Mixed arenas and incomplete extents are rejected.
pub fn guest_tail_plan(start: u32, tail: u32, limit: u32, extents: &[GuestExtent])
    -> Option<GuestTailPlan>
{
    if start < FRAME_ALIGNMENT || start % FRAME_ALIGNMENT != 0
        || tail < start || tail > limit || limit > MAX_GUEST_ARENA_BYTES
        || extents.len() > (MAX_GUEST_ARENA_BYTES / GUEST_HEADER_BYTES) as usize {
        return None;
    }
    let mut cursor = start;
    let mut keep = 0usize;
    let mut new_tail = start;
    for (i, extent) in extents.iter().enumerate() {
        if extent.start != cursor { return None; }
        cursor = cursor.checked_add(GuestClassPlan::frame_bytes(extent.capacity_class)?)?;
        if cursor > tail { return None; }
        if extent.state == GuestExtentState::Live {
            keep = i + 1;
            new_tail = cursor;
        }
    }
    if cursor != tail { return None; }
    Some(GuestTailPlan { keep_extents: keep, new_tail,
        candidate_bytes: tail.checked_sub(new_tail)? })
}

#[cfg(test)]
mod guest_tail_plan_tests {
    use super::*;

    #[test]
    fn tail_plan_exhaustive_four_extent_states() {
        let states = [GuestExtentState::Live, GuestExtentState::Reusable, GuestExtentState::Retired];
        let mut cases = 0;
        for sizes in 0u32..16 {
            for mut phases in 0u32..81 {
                let mut cursor = 8u32;
                let mut extents = Vec::new();
                for i in 0..4 {
                    let class = ((sizes >> i) & 1) as u8;
                    extents.push(GuestExtent { start: cursor, capacity_class: class,
                        state: states[(phases % 3) as usize] });
                    phases /= 3;
                    cursor += GuestClassPlan::frame_bytes(class).unwrap();
                }
                let suffix: u32 = extents.iter().rev()
                    .take_while(|e| e.state != GuestExtentState::Live)
                    .map(|e| GuestClassPlan::frame_bytes(e.capacity_class).unwrap()).sum();
                let plan = guest_tail_plan(8,cursor,MAX_GUEST_ARENA_BYTES,&extents).unwrap();
                assert_eq!(plan.candidate_bytes,suffix);
                assert_eq!(plan.new_tail,cursor-suffix);
                assert_eq!(plan.keep_extents,extents.iter().rposition(|e|e.state==GuestExtentState::Live)
                    .map_or(0,|i|i+1));
                let mut gap = extents.clone();
                gap[1].start += 8;
                assert!(guest_tail_plan(8,cursor,MAX_GUEST_ARENA_BYTES,&gap).is_none());
                assert!(guest_tail_plan(8,cursor+8,MAX_GUEST_ARENA_BYTES,&extents).is_none());
                cases += 1;
            }
        }
        assert_eq!(cases,1296);
        assert_eq!(guest_tail_plan(8,8,8,&[]),Some(GuestTailPlan{
            keep_extents:0,new_tail:8,candidate_bytes:0}));
        assert!(guest_tail_plan(0,0,8,&[]).is_none());
    }
}


/// Host reference for a dedicated, preallocated continuation arena.
/// This is not the guest allocator. No external pointers or loans escape.
/// Private receipts carry a non-reused process/instance-local arena identity.
/// No serialization or cross-process authentication is provided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GuestArenaReceipt {
    arena: u64,
    offset: u32,
    generation: u32,
}
#[derive(Clone, Copy, Debug)]
struct ArenaExtent {
    offset: u32,
    capacity: u8,
    requested: Option<u8>,
    generation: u32,
}
static NEXT_GUEST_ARENA: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub struct GuestArenaReference {
    arena: u64,
    bytes: Vec<u8>,
    extents: Vec<ArenaExtent>,
    extent_cap: usize,
    tail: u32,
    last_generation: u32,
    requested_bytes: u32,
    live_bytes: u32,
}
impl GuestArenaReference {
    pub fn new(bytes: u32, extent_cap: usize) -> Option<Self> {
        if !(8..=MAX_GUEST_ARENA_BYTES).contains(&bytes)
            || bytes % FRAME_ALIGNMENT != 0
            || extent_cap > (MAX_GUEST_ARENA_BYTES / GUEST_HEADER_BYTES) as usize {
            return None;
        }
        let mut storage = Vec::new();
        storage.try_reserve_exact(bytes as usize).ok()?;
        storage.resize(bytes as usize, 0);
        let mut extents = Vec::new();
        extents.try_reserve_exact(extent_cap).ok()?;
        let arena = NEXT_GUEST_ARENA.fetch_update(std::sync::atomic::Ordering::Relaxed,
            std::sync::atomic::Ordering::Relaxed, |n| n.checked_add(1)).ok()?;
        Some(Self { arena, bytes: storage, extents, extent_cap, tail: 8, last_generation: 0,
            requested_bytes: 0, live_bytes: 0 })
    }
    /// Exact physical start plus current generation and live-state check.
    fn live_index(&self, r: GuestArenaReceipt) -> Option<usize> {
        if r.arena != self.arena { return None; }
        let i = self.extents.binary_search_by_key(&r.offset, |e| e.offset).ok()?;
        let e = self.extents[i];
        if r.generation == 0 || e.generation != r.generation || e.requested.is_none() {
            return None;
        }
        Some(i)
    }
    pub fn allocate(&mut self, requested: u8) -> Option<GuestArenaReceipt> {
        let size = GuestClassPlan::frame_bytes(requested)?;
        let generation = self.last_generation.checked_add(1)?;
        // Deterministic best-fit, then earliest physical extent.
        let reuse = self.extents.iter().enumerate()
            .filter(|(_, e)| e.requested.is_none() && e.capacity >= requested)
            .min_by_key(|(_, e)| (e.capacity, e.offset)).map(|(i, _)| i);
        let i = if let Some(i) = reuse { i } else {
            let end = self.tail.checked_add(size)?;
            if end as usize > self.bytes.len() || self.extents.len() == self.extent_cap {
                return None;
            }
            let i = self.extents.len();
            self.extents.push(ArenaExtent { offset: self.tail, capacity: requested,
                requested: None, generation: 0 });
            self.tail = end;
            i
        };
        // Split only a representable free remainder and only when preallocated
        // metadata has room. Otherwise retain the larger backing extent.
        let old = self.extents[i];
        let old_bytes = GuestClassPlan::frame_bytes(old.capacity).expect("validated capacity");
        let remainder = old_bytes - size;
        if remainder >= GUEST_HEADER_BYTES && self.extents.len() < self.extent_cap {
            let remainder_class = ((remainder - GUEST_HEADER_BYTES) / 8) as u8;
            self.extents[i].capacity = requested;
            self.extents.insert(i + 1, ArenaExtent { offset: old.offset + size,
                capacity: remainder_class, requested: None, generation: 0 });
        }
        let e = &mut self.extents[i];
        let end = e.offset + GuestClassPlan::frame_bytes(e.capacity).expect("validated capacity");
        self.bytes[e.offset as usize..end as usize].fill(0);
        e.generation = generation;
        e.requested = Some(requested);
        self.last_generation = generation;
        self.requested_bytes += size;
        self.live_bytes += end - e.offset;
        Some(GuestArenaReceipt { arena: self.arena, offset: e.offset, generation })
    }
    /// Scalar payload only; never expose header or unused capacity.
    pub fn write_slot(&mut self, r: GuestArenaReceipt, slot: u8, value: u64) -> Option<()> {
        let e = self.extents[self.live_index(r)?];
        if slot >= e.requested? { return None; }
        let offset = (e.offset + GUEST_HEADER_BYTES + 8 * u32::from(slot)) as usize;
        self.bytes[offset..offset+8].copy_from_slice(&value.to_le_bytes());
        Some(())
    }
    pub fn read_slot(&self, r: GuestArenaReceipt, slot: u8) -> Option<u64> {
        let e = self.extents[self.live_index(r)?];
        if slot >= e.requested? { return None; }
        let offset = (e.offset + GUEST_HEADER_BYTES + 8 * u32::from(slot)) as usize;
        Some(u64::from_le_bytes(self.bytes[offset..offset+8].try_into().ok()?))
    }
    pub fn close(&mut self, r: GuestArenaReceipt) -> Option<()> {
        let i = self.live_index(r)?;
        let e = &mut self.extents[i];
        let end = e.offset + GuestClassPlan::frame_bytes(e.capacity).expect("validated capacity");
        self.bytes[e.offset as usize..end as usize].fill(0);
        self.requested_bytes -= GuestClassPlan::frame_bytes(e.requested.expect("live")).expect("valid request");
        self.live_bytes -= end - e.offset;
        e.requested = None;
        Some(())
    }
    /// Coalesce adjacent scrubbed free extents in a single stable compaction
    /// pass. Each source extent is read once and each retained extent written
    /// at most twice per input pair; no repeated Vec::remove shifts.
    /// Live payloads and the issuance watermark are unchanged.
    pub fn coalesce(&mut self) -> usize {
        let len = self.extents.len();
        let mut write = 0usize;
        for read in 0..len {
            let next = self.extents[read];
            if write != 0 {
                let prev = &mut self.extents[write - 1];
                let a = GuestClassPlan::frame_bytes(prev.capacity).expect("valid capacity");
                let b = GuestClassPlan::frame_bytes(next.capacity).expect("valid capacity");
                if prev.requested.is_none() && next.requested.is_none()
                    && prev.offset + a == next.offset && a + b <= 184 {
                    prev.capacity = ((a + b - GUEST_HEADER_BYTES) / 8) as u8;
                    prev.generation = 0;
                    continue;
                }
            }
            self.extents[write] = next;
            write += 1;
        }
        self.extents.truncate(write);
        len - write
    }
    /// Synchronous scrub and exclusive ownership establish drain in this
    /// reference. Trim returns arena capacity to the tail, NOT OS memory.
    pub fn trim(&mut self) -> u32 {
        let old = self.tail;
        while let Some(e) = self.extents.last() {
            if e.requested.is_some() { break; }
            self.tail = e.offset;
            self.extents.pop();
        }
        old - self.tail
    }
    /// Requested bytes, live physical capacity, reusable capacity and
    /// committed extent bytes; excludes the 8-byte reserved prefix.
    pub fn usage(&self) -> (u32, u32, u32, u32) {
        let committed = self.tail - 8;
        (self.requested_bytes, self.live_bytes, committed - self.live_bytes, committed)
    }

    /// Independent inventory audit for diagnostics and qualification, not a
    /// hot-path operation. Checks the partition, zeroized free backing and
    /// cached totals. Bound by the configured arena and extent capacity.
    pub fn audit_usage(&self) -> bool {
        let (mut cursor, mut requested, mut live) = (8u32, 0u32, 0u32);
        if self.extents.len() > self.extent_cap || self.tail as usize > self.bytes.len() {
            return false;
        }
        for e in &self.extents {
            let Some(capacity) = GuestClassPlan::frame_bytes(e.capacity) else { return false; };
            let Some(end) = cursor.checked_add(capacity) else { return false; };
            if e.offset != cursor || end > self.tail || e.generation > self.last_generation {
                return false;
            }
            if let Some(c) = e.requested {
                let Some(n) = GuestClassPlan::frame_bytes(c) else { return false; };
                if n > capacity || e.generation == 0 { return false; }
                requested += n;
                live += capacity;
            } else if self.bytes[cursor as usize..end as usize].iter().any(|&b| b != 0) {
                return false;
            }
            cursor = end;
        }
        cursor == self.tail && requested == self.requested_bytes && live == self.live_bytes
    }
}

#[cfg(test)]
mod guest_arena_reference_tests {
    use super::*;
    #[test]
    fn exact_start_best_fit_trim_and_generation_fence() {
        let mut arena = GuestArenaReference::new(8 + 64 + 72, 2).unwrap();
        let a = arena.allocate(1).unwrap();
        let b = arena.allocate(2).unwrap();
        assert_eq!(arena.usage(), (136,136,0,136));
        assert!(arena.allocate(0).is_none());
        arena.write_slot(b,1,99).unwrap();
        assert_eq!(arena.read_slot(b,1),Some(99));
        assert_eq!(arena.read_slot(GuestArenaReceipt{arena:b.arena,offset:b.offset+8,generation:b.generation},0),None);
        arena.close(b).unwrap();
        let small = arena.allocate(0).unwrap();
        assert_eq!(small.offset,b.offset);
        assert!(small.generation>b.generation);
        assert_eq!(arena.usage(),(120,136,0,136));
        assert_eq!(arena.read_slot(b,1),None);
        assert_eq!(arena.write_slot(small,0,1),None);
        arena.close(small).unwrap();
        assert_eq!(arena.trim(),72);
        assert_eq!(arena.usage(),(64,64,0,64));
        for _ in 0..64 {
            let c=arena.allocate(2).unwrap();
            assert_eq!(c.offset,b.offset);
            assert_eq!(arena.read_slot(c,1),Some(0));
            assert_eq!(arena.read_slot(b,1),None);
            arena.write_slot(c,1,42).unwrap();
            arena.close(c).unwrap();
            assert_eq!(arena.trim(),72);
        }
        arena.close(a).unwrap();
        assert_eq!(arena.trim(),64);
        assert_eq!(arena.usage(),(0,0,0,0));
        arena.last_generation=u32::MAX;
        assert!(arena.allocate(0).is_none());
        assert_eq!(arena.usage(),(0,0,0,0));
    }
    #[test]
    fn coalesce_split_and_foreign_arena_denial() {
        let mut a = GuestArenaReference::new(8 + 56 + 64 + 56, 3).unwrap();
        let mut b = GuestArenaReference::new(8 + 56 + 64 + 56, 3).unwrap();
        let x = a.allocate(0).unwrap();
        let y = a.allocate(1).unwrap();
        let guard = a.allocate(0).unwrap();
        let foreign = b.allocate(0).unwrap();
        assert_eq!(x.offset, foreign.offset);
        assert_eq!(x.generation, foreign.generation);
        assert!(a.close(foreign).is_none());
        assert!(b.close(x).is_none());
        a.close(x).unwrap();
        a.close(y).unwrap();
        assert_eq!(a.coalesce(), 1);
        assert_eq!(a.usage(), (56,56,120,176));
        let z = a.allocate(1).unwrap();
        assert_eq!(z.offset, x.offset);
        assert_eq!(a.usage(), (120,120,56,176));
        assert_eq!(a.read_slot(z,0),Some(0));
        assert!(a.close(x).is_none());
        assert!(a.close(y).is_none());
        let w = a.allocate(0).unwrap();
        assert_eq!(w.offset, z.offset + 64);
        assert_eq!(a.usage(), (176,176,0,176));
        assert!(a.allocate(0).is_none());
        assert_eq!(a.coalesce(),0);
        a.close(z).unwrap();
        a.close(w).unwrap();
        assert_eq!(a.coalesce(),1);
        assert_eq!(a.trim(),0);
        a.close(guard).unwrap();
        assert_eq!(a.trim(),176);
        assert_eq!(a.usage(), (0,0,0,0));
    }

    #[test]
    fn cached_usage_and_linear_compaction_match_inventory() {
        let mut a = GuestArenaReference::new(8 + 16 * 184, 32).unwrap();
        let mut slots = [None;16];
        let mut seed = 123456789u32;
        for _ in 0..16384 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let i = ((seed >> 16) & 15) as usize;
            match (seed >> 24) & 7 {
                0..=3 => {
                    if slots[i].is_none() {
                        slots[i] = a.allocate(((seed >> 8) % 17) as u8);
                    }
                }
                4..=5 => {
                    if let Some(r) = slots[i].take() { a.close(r).unwrap(); }
                }
                6 => { a.coalesce(); }
                _ => { a.trim(); }
            }
            assert!(a.audit_usage());
        }
        for r in slots.into_iter().flatten() { a.close(r).unwrap(); }
        a.trim();
        assert_eq!(a.usage(), (0,0,0,0));
        assert!(a.audit_usage());
        a.live_bytes = 1;
        assert!(!a.audit_usage());
    }

    #[test]
    fn concurrent_arena_issuance_is_unique() {
        let workers: Vec<_> = (0..8).map(|_| std::thread::spawn(|| {
            (0..128).map(|_| GuestArenaReference::new(64,1).unwrap().arena)
                .collect::<Vec<_>>()
        })).collect();
        let mut ids: Vec<_> = workers.into_iter().flat_map(|w| w.join().unwrap()).collect();
        ids.sort_unstable();
        assert_eq!(ids.len(),1024);
        assert!(ids.windows(2).all(|pair| pair[0] < pair[1]));
    }

}


/// Preallocated segregated index for stable extent IDs. This component
/// tracks membership only; the owning allocator must validate the extent,
/// drain state, generation and backing before inserting an ID.
/// Equal-size ties use LIFO rather than physical-address order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FreeIndexNode {
    class: u8,
    prev: Option<usize>,
    next: Option<usize>,
}

pub struct GuestFreeIndex {
    heads: [Option<usize>; GUEST_SLOT_CLASSES],
    nodes: Vec<Option<FreeIndexNode>>,
    available: u32,
    count: usize,
}

impl GuestFreeIndex {
    pub fn new(capacity: usize) -> Option<Self> {
        if capacity > (MAX_GUEST_ARENA_BYTES / GUEST_HEADER_BYTES) as usize {
            return None;
        }
        let mut nodes = Vec::new();
        nodes.try_reserve_exact(capacity).ok()?;
        nodes.resize(capacity, None);
        Some(Self {
            heads: [None; GUEST_SLOT_CLASSES],
            nodes,
            available: 0,
            count: 0,
        })
    }

    /// Select the smallest adequate class without scanning extent records.
    pub fn choose(&self, requested: u8) -> Option<usize> {
        if requested as usize >= GUEST_SLOT_CLASSES {
            return None;
        }
        let eligible = self.available & (u32::MAX << requested);
        if eligible == 0 {
            return None;
        }
        self.heads[eligible.trailing_zeros() as usize]
    }

    pub fn insert(&mut self, id: usize, class: u8) -> Option<()> {
        let c = class as usize;
        if c >= GUEST_SLOT_CLASSES || self.nodes.get(id)?.is_some() {
            return None;
        }
        let head = self.heads[c];
        if let Some(h) = head {
            self.nodes[h].as_mut().expect("private list head").prev = Some(id);
        }
        self.nodes[id] = Some(FreeIndexNode { class, prev: None, next: head });
        self.heads[c] = Some(id);
        self.available |= 1u32 << c;
        self.count += 1;
        Some(())
    }

    pub fn remove(&mut self, id: usize) -> Option<u8> {
        let n = self.nodes.get(id)?.as_ref().copied()?;
        let c = n.class as usize;
        if let Some(p) = n.prev {
            self.nodes[p].as_mut().expect("private predecessor").next = n.next;
        } else {
            self.heads[c] = n.next;
        }
        if let Some(q) = n.next {
            self.nodes[q].as_mut().expect("private successor").prev = n.prev;
        }
        self.nodes[id] = None;
        if self.heads[c].is_none() {
            self.available &= !(1u32 << c);
        }
        self.count -= 1;
        Some(n.class)
    }

    pub fn take(&mut self, requested: u8) -> Option<(usize, u8)> {
        let id = self.choose(requested)?;
        Some((id, self.remove(id).expect("chosen member")))
    }

    pub fn len(&self) -> usize { self.count }
    pub fn is_empty(&self) -> bool { self.count == 0 }

    /// Independent bounded membership audit. No auxiliary allocation.
    /// Each reachable node must agree with its class and predecessor.
    /// A repeated/cyclic visit exceeds the total slot capacity.
    pub fn audit(&self) -> bool {
        let mut mask = 0u32;
        let mut visited = 0usize;
        for (class, &head) in self.heads.iter().enumerate() {
            if head.is_some() { mask |= 1u32 << class; }
            let mut prev = None;
            let mut next = head;
            while let Some(id) = next {
                let Some(Some(n)) = self.nodes.get(id) else { return false; };
                if n.class as usize != class || n.prev != prev {
                    return false;
                }
                visited += 1;
                if visited > self.nodes.len() { return false; }
                prev = Some(id);
                next = n.next;
            }
        }
        mask == self.available && visited == self.count
            && visited == self.nodes.iter().filter(|n| n.is_some()).count()
    }
}

#[cfg(test)]
mod guest_free_index_tests {
    use super::*;

    #[test]
    fn all_masks_and_requests_match_scan() {
        let mut index = GuestFreeIndex::new(GUEST_SLOT_CLASSES).unwrap();
        for mask in 0u32..(1u32 << GUEST_SLOT_CLASSES) {
            for i in 0..GUEST_SLOT_CLASSES {
                if mask & (1u32 << i) != 0 {
                    index.insert(i, i as u8).unwrap();
                }
            }
            assert!(index.audit());
            for requested in 0..GUEST_SLOT_CLASSES {
                let expected = (requested..GUEST_SLOT_CLASSES)
                    .find(|&i| mask & (1u32 << i) != 0);
                assert_eq!(index.choose(requested as u8), expected);
            }
            for i in 0..GUEST_SLOT_CLASSES {
                if mask & (1u32 << i) != 0 {
                    assert_eq!(index.remove(i), Some(i as u8));
                }
            }
            assert!(index.is_empty());
            assert!(index.audit());
        }
    }

    #[test]
    fn middle_remove_duplicate_denial_and_lifo() {
        let mut index = GuestFreeIndex::new(4).unwrap();
        for id in 0..3 { index.insert(id, 5).unwrap(); }
        index.insert(3, 8).unwrap();
        assert!(index.insert(1, 0).is_none());
        assert!(index.insert(4, 0).is_none());
        assert!(index.insert(4, 17).is_none());
        assert!(index.choose(17).is_none());
        assert_eq!(index.remove(1), Some(5));
        assert!(index.remove(1).is_none());
        assert!(index.audit());
        assert_eq!(index.take(5), Some((2, 5)));
        assert_eq!(index.take(5), Some((0, 5)));
        assert_eq!(index.take(5), Some((3, 8)));
        assert!(index.take(0).is_none());
        assert!(index.audit());
        assert!(index.is_empty());
        // Audit must detect an omitted availability bit.
        index.insert(1, 2).unwrap();
        index.available = 0;
        assert!(!index.audit());
    }
}


/// Stable-slot host candidate. The old reference remains a comparison baseline.
/// No guest ABI change; receipts are private, instance-local capabilities.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GuestStableArenaReceipt {
    arena: u64,
    slot: usize,
    generation: u32,
}
#[derive(Clone, Copy, Debug)]
struct StableArenaExtent {
    offset: u32,
    capacity: u8,
    requested: Option<u8>,
    generation: u32,
    prev: Option<usize>,
    next: Option<usize>,
}
// Test-only instrumentation of actual helper invocations, not wall-clock cost.
#[cfg(test)]
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
struct StableArenaWork {
    choose: u32,
    insert: u32,
    remove: u32,
    link: u32,
    unlink: u32,
    merge: u32,
    scrub_bytes: u32,
}
pub struct GuestStableArenaReference {
    arena: u64,
    bytes: Vec<u8>,
    slots: Vec<Option<StableArenaExtent>>,
    vacant: Vec<usize>,
    free: GuestFreeIndex,
    first: Option<usize>,
    last: Option<usize>,
    tail: u32,
    generation: u32,
    requested: u32,
    live: u32,
    #[cfg(test)]
    work: StableArenaWork,
}
impl GuestStableArenaReference {
    pub fn new(bytes: u32, cap: usize) -> Option<Self> {
        if !(8..=MAX_GUEST_ARENA_BYTES).contains(&bytes)
            || bytes % FRAME_ALIGNMENT != 0
            || cap > (MAX_GUEST_ARENA_BYTES / GUEST_HEADER_BYTES) as usize {
            return None;
        }
        let mut storage = Vec::new();
        storage.try_reserve_exact(bytes as usize).ok()?;
        storage.resize(bytes as usize, 0);
        let mut slots = Vec::new();
        slots.try_reserve_exact(cap).ok()?;
        slots.resize(cap, None);
        let mut vacant = Vec::new();
        vacant.try_reserve_exact(cap).ok()?;
        vacant.extend((0..cap).rev());
        let free = GuestFreeIndex::new(cap)?;
        let arena = NEXT_GUEST_ARENA.fetch_update(std::sync::atomic::Ordering::Relaxed,
            std::sync::atomic::Ordering::Relaxed, |n| n.checked_add(1)).ok()?;
        Some(Self { arena, bytes: storage, slots, vacant, free, first: None,
            last: None, tail: 8, generation: 0, requested: 0, live: 0,
            #[cfg(test)]
            work: StableArenaWork::default(),
        })
    }
    fn index_choose(&mut self, requested: u8) -> Option<usize> {
        #[cfg(test)]
        { self.work.choose += 1; }
        self.free.choose(requested)
    }
    fn index_insert(&mut self, id: usize, class: u8) -> Option<()> {
        #[cfg(test)]
        { self.work.insert += 1; }
        self.free.insert(id, class)
    }
    fn index_remove(&mut self, id: usize) -> Option<u8> {
        #[cfg(test)]
        { self.work.remove += 1; }
        self.free.remove(id)
    }
    fn extent(&self, id: usize) -> StableArenaExtent {
        self.slots[id].expect("linked slot")
    }
    fn size(class: u8) -> u32 {
        GuestClassPlan::frame_bytes(class).expect("validated class")
    }
    fn insert_after(&mut self, prev: Option<usize>, mut e: StableArenaExtent) -> usize {
        #[cfg(test)]
        { self.work.link += 1; }
        let id = self.vacant.pop().expect("preflight metadata");
        let next = prev.map_or(self.first, |p| self.extent(p).next);
        e.prev = prev;
        e.next = next;
        self.slots[id] = Some(e);
        if let Some(p) = prev {
            self.slots[p].as_mut().unwrap().next = Some(id);
        } else { self.first = Some(id); }
        if let Some(n) = next {
            self.slots[n].as_mut().unwrap().prev = Some(id);
        } else { self.last = Some(id); }
        id
    }
    fn unlink(&mut self, id: usize) {
        #[cfg(test)]
        { self.work.unlink += 1; }
        let e = self.extent(id);
        if let Some(p) = e.prev {
            self.slots[p].as_mut().unwrap().next = e.next;
        } else { self.first = e.next; }
        if let Some(n) = e.next {
            self.slots[n].as_mut().unwrap().prev = e.prev;
        } else { self.last = e.prev; }
        self.slots[id] = None;
        self.vacant.push(id);
    }
    fn resolve(&self, r: GuestStableArenaReceipt) -> Option<StableArenaExtent> {
        if r.arena != self.arena || r.generation == 0 { return None; }
        let e = self.slots.get(r.slot)?.as_ref().copied()?;
        if e.generation != r.generation || e.requested.is_none() { return None; }
        Some(e)
    }
    /// Fixed-class best fit; LIFO equal-class ties. Split only if representable
    /// and a metadata slot is available; otherwise charge the entire extent.
    pub fn allocate(&mut self, requested: u8) -> Option<GuestStableArenaReceipt> {
        let size = GuestClassPlan::frame_bytes(requested)?;
        let generation = self.generation.checked_add(1)?;
        let id = if let Some(id) = self.index_choose(requested) {
            self.index_remove(id).expect("chosen free extent");
            id
        } else {
            let end = self.tail.checked_add(size)?;
            if end as usize > self.bytes.len() || self.vacant.is_empty() { return None; }
            let id = self.insert_after(self.last, StableArenaExtent {
                offset: self.tail, capacity: requested, requested: None,
                generation: 0, prev: None, next: None });
            self.tail = end;
            id
        };
        let e = self.extent(id);
        let remainder = Self::size(e.capacity) - size;
        if remainder >= GUEST_HEADER_BYTES && !self.vacant.is_empty() {
            let c = ((remainder - GUEST_HEADER_BYTES) / FRAME_ALIGNMENT) as u8;
            self.slots[id].as_mut().unwrap().capacity = requested;
            let rid = self.insert_after(Some(id), StableArenaExtent {
                offset: e.offset + size, capacity: c, requested: None,
                generation: 0, prev: None, next: None });
            // Splitting can make a previously too-large neighbor pair fit.
            if let Some(n) = self.extent(rid).next {
                let right = self.extent(n);
                if right.requested.is_none() && Self::size(c) + Self::size(right.capacity) <= 184 {
                    self.index_remove(n).expect("indexed successor");
                    self.merge_pair(rid, n);
                }
            }
            let remainder_capacity = self.extent(rid).capacity;
            self.index_insert(rid, remainder_capacity).expect("new remainder");
        }
        let e = self.slots[id].as_mut().unwrap();
        e.requested = Some(requested);
        e.generation = generation;
        self.live += Self::size(e.capacity);
        self.requested += size;
        self.generation = generation;
        Some(GuestStableArenaReceipt { arena: self.arena, slot: id, generation })
    }
    pub fn write_slot(&mut self, r: GuestStableArenaReceipt, slot: u8, value: u64) -> Option<()> {
        let e = self.resolve(r)?;
        if slot >= e.requested? { return None; }
        let offset = (e.offset + GUEST_HEADER_BYTES + 8 * u32::from(slot)) as usize;
        self.bytes[offset..offset+8].copy_from_slice(&value.to_le_bytes());
        Some(())
    }
    pub fn read_slot(&self, r: GuestStableArenaReceipt, slot: u8) -> Option<u64> {
        let e = self.resolve(r)?;
        if slot >= e.requested? { return None; }
        let offset = (e.offset + GUEST_HEADER_BYTES + 8 * u32::from(slot)) as usize;
        Some(u64::from_le_bytes(self.bytes[offset..offset+8].try_into().ok()?))
    }
    /// Remove the neighboring indexed free extent and combine physical links.
    /// The caller's newly closed extent is not indexed until both checks finish.
    fn merge_pair(&mut self, left: usize, right: usize) {
        #[cfg(test)]
        { self.work.merge += 1; }
        let size = Self::size(self.extent(left).capacity) + Self::size(self.extent(right).capacity);
        self.unlink(right);
        self.slots[left].as_mut().unwrap().capacity =
            ((size - GUEST_HEADER_BYTES) / FRAME_ALIGNMENT) as u8;
        self.slots[left].as_mut().unwrap().generation = 0;
    }
    /// Synchronous scrub, at most two physical-neighbor coalesces.
    pub fn close(&mut self, r: GuestStableArenaReceipt) -> Option<()> {
        let e = self.resolve(r)?;
        let bytes = Self::size(e.capacity);
        self.bytes[e.offset as usize..(e.offset + bytes) as usize].fill(0);
        #[cfg(test)]
        { self.work.scrub_bytes += bytes; }
        self.live -= bytes;
        self.requested -= Self::size(e.requested.expect("resolved live extent"));
        let mut id = r.slot;
        self.slots[id].as_mut().unwrap().requested = None;
        self.slots[id].as_mut().unwrap().generation = 0;
        if let Some(p) = e.prev {
            let left = self.extent(p);
            if left.requested.is_none() && Self::size(left.capacity) + bytes <= 184 {
                self.index_remove(p).expect("indexed predecessor");
                self.merge_pair(p, id);
                id = p;
            }
        }
        if let Some(n) = self.extent(id).next {
            let right = self.extent(n);
            if right.requested.is_none()
                && Self::size(self.extent(id).capacity) + Self::size(right.capacity) <= 184 {
                self.index_remove(n).expect("indexed successor");
                self.merge_pair(id, n);
            }
        }
        let capacity = self.extent(id).capacity;
        self.index_insert(id, capacity).expect("closed extent");
        Some(())
    }
    /// Incremental suffix retirement; one extent at most, no OS release.
    pub fn trim_one(&mut self) -> u32 {
        let Some(id) = self.last else { return 0; };
        let e = self.extent(id);
        if e.requested.is_some() { return 0; }
        self.index_remove(id).expect("indexed tail");
        self.unlink(id);
        self.tail = e.offset;
        Self::size(e.capacity)
    }
    pub fn usage(&self) -> (u32, u32, u32, u32) {
        let committed = self.tail - 8;
        (self.requested, self.live, committed - self.live, committed)
    }
    /// Diagnostic-only independent partition, membership and accounting audit.
    pub fn audit(&self) -> bool {
        if !self.free.audit() || self.tail as usize > self.bytes.len() { return false; }
        let (mut next, mut prev, mut cursor, mut count) = (self.first, None, 8u32, 0usize);
        let (mut requested, mut live) = (0u32, 0u32);
        while let Some(id) = next {
            let Some(Some(e)) = self.slots.get(id) else { return false; };
            let Some(size) = GuestClassPlan::frame_bytes(e.capacity) else { return false; };
            let Some(end) = cursor.checked_add(size) else { return false; };
            count += 1;
            if count > self.slots.len() || e.prev != prev || e.offset != cursor || end > self.tail {
                return false;
            }
            if let Some(c) = e.requested {
                let Some(n) = GuestClassPlan::frame_bytes(c) else { return false; };
                if n > size || e.generation == 0 || e.generation > self.generation
                    || self.free.nodes[id].is_some() { return false; }
                requested += n;
                live += size;
            } else {
                if let Some(p) = prev {
                    let left = self.extent(p);
                    if left.requested.is_none() && Self::size(left.capacity) + size <= 184 { return false; }
                }
                if e.generation != 0 || self.free.nodes[id].map(|n| n.class) != Some(e.capacity)
                    || self.bytes[cursor as usize..end as usize].iter().any(|&b| b != 0) {
                    return false;
                }
            }
            cursor = end;
            prev = Some(id);
            next = e.next;
        }
        if cursor != self.tail || prev != self.last || requested != self.requested || live != self.live
            || count != self.slots.iter().filter(|s| s.is_some()).count()
            || count + self.vacant.len() != self.slots.len() { return false; }
        // No allocation in audit; quadratic vacancy census is diagnostic-only.
        self.slots.iter().enumerate().all(|(id, s)| {
            let unique_generation = match s {
                Some(e) if e.requested.is_some() => self.slots.iter().enumerate()
                    .all(|(other, x)| other == id || !x.as_ref().is_some_and(|q|
                        q.requested.is_some() && q.generation == e.generation)),
                _ => true,
            };
            unique_generation
                && self.vacant.iter().filter(|&&v| v == id).count() == (if s.is_none() { 1 } else { 0 })
                && (s.is_some() || self.free.nodes[id].is_none())
        })
    }
}
#[cfg(test)]
mod guest_stable_arena_tests {
    use super::*;
    #[test]
    fn stable_slots_split_coalesce_trim_and_fence() {
        let mut a = GuestStableArenaReference::new(1024, 3).unwrap();
        let x = a.allocate(0).unwrap();
        let y = a.allocate(0).unwrap();
        let z = a.allocate(1).unwrap();
        a.write_slot(z, 0, 99).unwrap();
        a.close(y).unwrap();
        a.close(x).unwrap();
        assert!(a.audit());
        let q = a.allocate(0).unwrap();
        assert_eq!(q.slot, x.slot);
        assert_ne!(q.generation, x.generation);
        assert_eq!(a.close(x), None);
        assert_eq!(a.close(y), None);
        assert_eq!(a.read_slot(z, 0), Some(99));
        assert_eq!(a.read_slot(q, 0), None);
        let mut b = GuestStableArenaReference::new(1024, 1).unwrap();
        assert_eq!(b.close(q), None);
        let h = b.allocate(16).unwrap();
        b.close(h).unwrap();
        let k = b.allocate(0).unwrap();
        assert_eq!(b.usage(), (56,184,0,184));
        b.close(k).unwrap();
        assert_eq!(b.trim_one(), 184);
        assert!(b.audit());
        a.close(q).unwrap();
        a.close(z).unwrap();
        while a.trim_one() != 0 { assert!(a.audit()); }
        assert_eq!(a.usage(), (0,0,0,0));
        assert!(a.audit());
    }

    #[test]
    fn split_remainder_merges_and_trim_reuses_slot_without_authority() {
        let mut a = GuestStableArenaReference::new(248, 3).unwrap();
        let large = a.allocate(16).unwrap();
        let small = a.allocate(0).unwrap();
        a.close(large).unwrap();
        a.close(small).unwrap();
        assert!(a.audit());
        // 56-byte free neighbor is too small for 64-byte request;
        // split 184 into 64+120, then merge 120+56 into 176.
        let r = a.allocate(1).unwrap();
        assert_eq!(a.usage(), (64,64,176,240));
        assert!(a.audit());
        let rest = a.allocate(15).unwrap();
        assert_eq!(a.usage(), (240,240,0,240));
        assert_eq!(a.allocate(0), None);
        assert_eq!(a.close(large), None);
        assert_eq!(a.close(small), None);
        a.write_slot(rest, 14, u64::MAX).unwrap();
        a.close(rest).unwrap();
        assert_eq!(a.trim_one(), 176);
        let reused = a.allocate(15).unwrap();
        assert_eq!(reused.slot, rest.slot);
        assert_ne!(reused.generation, rest.generation);
        assert_eq!(a.read_slot(reused, 14), Some(0));
        assert_eq!(a.read_slot(rest, 14), None);
        assert_eq!(a.write_slot(rest, 14, 5), None);
        assert_eq!(a.close(rest), None);
        assert!(a.audit());
        a.close(reused).unwrap();
        a.close(r).unwrap();
        while a.trim_one() != 0 {}
        assert_eq!(a.usage(), (0,0,0,0));
        assert!(a.audit());
    }
    #[test]
    fn independent_audit_detects_duplicate_live_generation_and_index_corruption() {
        let mut a = GuestStableArenaReference::new(248, 3).unwrap();
        let x = a.allocate(0).unwrap();
        let y = a.allocate(1).unwrap();
        assert!(a.audit());
        a.slots[y.slot].as_mut().unwrap().generation = x.generation;
        assert!(!a.audit());
        a.slots[y.slot].as_mut().unwrap().generation = y.generation;
        assert!(a.audit());
        a.close(x).unwrap();
        a.free.remove(x.slot).unwrap();
        assert!(!a.audit());
        a.free.insert(x.slot,0).unwrap();
        assert!(a.audit());
    }

    #[test]
    fn actual_helper_work_is_bounded_across_capacity_profiles() {
        // Bounds are counts of actual index/link/merge helper invocations.
        // Audit work, constructor, OS paging and timing are not included.
        for cap in [1usize, 3, 16, 64] {
            let mut a = GuestStableArenaReference::new(8 + 184 * cap as u32, cap).unwrap();
            let mut active = [None; 64];
            let mut seed = 0x9825a1fdu32;
            for step in 0..16384 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let i = ((seed >> 16) as usize) % cap;
                a.work = StableArenaWork::default();
                if let Some(r) = active[i].take() {
                    a.close(r).unwrap();
                    let w = a.work;
                    assert_eq!(w.choose, 0);
                    assert_eq!(w.insert, 1);
                    assert!(w.remove <= 2 && w.merge <= 2 && w.unlink <= 2);
                    assert_eq!(w.remove, w.merge);
                    assert_eq!(w.unlink, w.merge);
                    assert_eq!(w.link, 0);
                    assert!((56..=184).contains(&w.scrub_bytes));
                    a.work = StableArenaWork::default();
                    assert_eq!(a.close(r), None);
                    assert_eq!(a.work, StableArenaWork::default());
                } else {
                    active[i] = a.allocate(((seed >> 24) % 17) as u8);
                    let w = a.work;
                    assert_eq!(w.choose, 1);
                    assert!(w.insert <= 1 && w.remove <= 2 && w.link <= 1);
                    assert!(w.merge <= 1 && w.unlink <= 1);
                    assert_eq!(w.unlink, w.merge);
                    assert_eq!(w.scrub_bytes, 0);
                    if active[i].is_none() {
                        assert_eq!(w, StableArenaWork { choose: 1, ..Default::default() });
                    }
                }
                if step % 5 == 0 {
                    a.work = StableArenaWork::default();
                    let bytes = a.trim_one();
                    let n = if bytes == 0 { 0 } else { 1 };
                    assert_eq!(a.work, StableArenaWork {
                        remove: n, unlink: n, ..Default::default()
                    });
                }
                assert!(a.audit());
            }
            for r in active.into_iter().flatten() { a.close(r).unwrap(); }
            while a.trim_one() != 0 {}
            assert_eq!(a.usage(), (0,0,0,0));
            assert!(a.audit());
        }
    }

    #[test]
    fn mixed_trace_and_generation_exhaustion() {
        let mut a = GuestStableArenaReference::new(2048, 16).unwrap();
        let mut live = [None; 16];
        let mut seed = 7u32;
        for step in 0..16384 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let i = ((seed >> 16) & 15) as usize;
            if let Some(r) = live[i].take() {
                a.close(r).unwrap();
                let before = a.usage();
                assert_eq!(a.close(r), None);
                assert_eq!(a.usage(), before);
            } else {
                live[i] = a.allocate(((seed >> 24) % 17) as u8);
            }
            if step % 7 == 0 { a.trim_one(); }
            assert!(a.audit());
        }
        a.generation = u32::MAX;
        let before = a.usage();
        assert_eq!(a.allocate(0), None);
        assert_eq!(a.usage(), before);
        assert!(a.audit());
    }
}
