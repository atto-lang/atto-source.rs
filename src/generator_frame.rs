//! Bounded generator continuation-frame and handle ABI contract. This module
//! is pure/host-independent; native guest-Wasm new/next/close emission lives in
//! wasm/generator_runtime.rs and enforces an equal-sized frame profile per
//! size class (types sharing a maximum simultaneous yield-live slot count).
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
//!   28 u32 self arena offset (allocation-start provenance)
//!   32 ... per-generator immutable parameter, legacy local, delegated child
//!   56 ... dense persistent typed i64 slots
//!
//! Each generator type is assigned a size class `56 + 8*k` bytes, where `k`
//! is the maximum number of its i64 slots simultaneously live across a yield.
//! Types with equal `k` share one class and therefore one free list; different
//! classes are never mixed. Classes present in a module cost 56–184 bytes.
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
