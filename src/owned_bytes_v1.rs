//! Host-only candidate for sealed OwnedBytes. No Atto guest lowering/linking.
//! Requires trusted caller identity, quota admission and future TenantVM integration.
#![allow(dead_code)]

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Owner { tenant: u64, actor: u64, generation: u64 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fault { Owner, Bounds, Value, Quota, Allocation, Retired }
#[derive(Clone, Copy, Debug)]
pub(crate) enum Endian { Little, Big }
pub(crate) struct OwnedBytes { owner: Owner, data: Vec<u8>, retired: bool }

impl OwnedBytes {
    pub fn allocate_zeroed(owner: Owner, size: i64, limit: usize) -> Result<Self, Fault> {
        if owner.tenant == 0 || owner.actor == 0 || owner.generation == 0 { return Err(Fault::Owner); }
        let size = usize::try_from(size).map_err(|_| Fault::Quota)?;
        if size > limit { return Err(Fault::Quota); }
        let mut data = Vec::new();
        data.try_reserve_exact(size).map_err(|_| Fault::Allocation)?;
        data.resize(size, 0);
        Ok(Self { owner, data, retired: false })
    }
    fn owner_check(&self, caller: Owner) -> Result<(), Fault> {
        if self.retired { return Err(Fault::Retired); }
        if caller != self.owner { return Err(Fault::Owner); }
        Ok(())
    }
    pub fn length(&self, caller: Owner) -> Result<usize, Fault> {
        self.owner_check(caller)?;
        Ok(self.data.len())
    }
    fn check(&self, caller: Owner, offset: i64, width: usize) -> Result<usize, Fault> {
        self.owner_check(caller)?;
        let index = usize::try_from(offset).map_err(|_| Fault::Bounds)?;
        if width > self.data.len() || index > self.data.len() - width { return Err(Fault::Bounds); }
        Ok(index)
    }
    pub fn read(&self, caller: Owner, offset: i64, width: usize, endian: Endian)
        -> Result<i64, Fault>
    {
        if !matches!(width, 1 | 2 | 4) { return Err(Fault::Value); }
        let start = self.check(caller, offset, width)?;
        let mut output = 0u64;
        for i in 0..width {
            let shift = 8 * match endian { Endian::Little => i, Endian::Big => width - i - 1 };
            output |= u64::from(self.data[start + i]) << shift;
        }
        Ok(output as i64)
    }
    pub fn write(&mut self, caller: Owner, offset: i64, width: usize,
                 value: i64, endian: Endian) -> Result<(), Fault>
    {
        if !matches!(width, 1 | 2 | 4) { return Err(Fault::Value); }
        let start = self.check(caller, offset, width)?;
        if value < 0 || (value as u64) > ((1u64 << (width * 8)) - 1) {
            return Err(Fault::Value);
        }
        // Fully validate before any mutation; no allocation or suspension.
        for i in 0..width {
            let shift = 8 * match endian { Endian::Little => i, Endian::Big => width - i - 1 };
            self.data[start + i] = (((value as u64) >> shift) & 255) as u8;
        }
        Ok(())
    }
    pub fn retire(&mut self, caller: Owner) -> Result<(), Fault> {
        self.owner_check(caller)?;
        self.data.fill(0);
        self.retired = true;
        Ok(())
    }
}
impl Drop for OwnedBytes {
    fn drop(&mut self) { self.data.fill(0); }
}
#[cfg(test)]
mod tests {
    use super::*;
    const A: Owner = Owner { tenant: 1, actor: 2, generation: 3 };
    const B: Owner = Owner { tenant: 9, actor: 2, generation: 3 };
    #[test] fn roundtrip_and_endian() {
        for order in [Endian::Little, Endian::Big] {
            let mut b = OwnedBytes::allocate_zeroed(A, 8, 8).unwrap();
            b.write(A, 1, 4, 0x12345678, order).unwrap();
            assert_eq!(b.read(A, 1, 4, order), Ok(0x12345678));
            assert_eq!(b.read(A, 5, 1, order), Ok(0));
            let expected: &[u8] = match order {
                Endian::Little => &[0x78, 0x56, 0x34, 0x12],
                Endian::Big => &[0x12, 0x34, 0x56, 0x78],
            };
            assert_eq!(&b.data[1..5], expected);
        }
    }
    #[test] fn fail_atomic_and_bad_offsets() {
        let mut b = OwnedBytes::allocate_zeroed(A, 8, 8).unwrap();
        b.write(A, 0, 4, 0x12345678, Endian::Little).unwrap();
        let original = b.data.clone();
        for offset in [-1, 5, i64::MAX, i64::MIN] {
            assert_eq!(b.write(A, offset, 4, 42, Endian::Little), Err(Fault::Bounds));
            assert_eq!(b.data, original);
        }
        for value in [-1, 4294967296, i64::MAX] {
            assert_eq!(b.write(A, 0, 4, value, Endian::Big), Err(Fault::Value));
            assert_eq!(b.data, original);
        }
    }
    #[test] fn owner_quota_retire() {
        assert!(matches!(OwnedBytes::allocate_zeroed(A, -1, 8), Err(Fault::Quota)));
        assert!(matches!(OwnedBytes::allocate_zeroed(A, 9, 8), Err(Fault::Quota)));
        let mut b = OwnedBytes::allocate_zeroed(A, 4, 8).unwrap();
        assert_eq!(b.read(B, 0, 1, Endian::Little), Err(Fault::Owner));
        assert_eq!(b.write(B, 0, 1, 1, Endian::Little), Err(Fault::Owner));
        b.retire(A).unwrap();
        assert_eq!(b.data, vec![0; 4]);
        assert_eq!(b.read(A, 0, 1, Endian::Little), Err(Fault::Retired));
        assert_eq!(b.retire(A), Err(Fault::Retired));
        let z = OwnedBytes::allocate_zeroed(A, 0, 0).unwrap();
        assert_eq!(z.length(A), Ok(0));
        assert_eq!(z.read(A, 0, 1, Endian::Little), Err(Fault::Bounds));
    }
    #[test] fn stress_100k_roundtrips() {
        let mut b = OwnedBytes::allocate_zeroed(A, 12, 12).unwrap();
        let mut seed = 0x9e3779b97f4a7c15u64;
        for _ in 0..100_000 {
            seed ^= seed << 7;
            seed ^= seed >> 9;
            seed ^= seed << 8;
            let v = (seed & 0xffff_ffff) as i64;
            let order = if seed & 1 == 0 { Endian::Little } else { Endian::Big };
            b.write(A, 3, 4, v, order).unwrap();
            assert_eq!(b.read(A, 3, 4, order), Ok(v));
        }
    }
}

// Fixed, actor-owned host arena candidate. Independent of Vec-backed OwnedBytes;
// no guest linkage, scheduler admission or TenantVM-wide accounting yet.
// The caller supplies the backing array; no allocation occurs inside operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RegionId { owner: Owner, arena_epoch: u64, slot: usize, generation: u32 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Region { offset: usize, cap: usize, generation: u32, live: bool }
const EMPTY_REGION: Region = Region { offset: 0, cap: 0, generation: 0, live: false };
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ArenaFault { Owner, Stale, Bounds, Quota, Allocation, Injected }
pub(crate) struct FixedOwnedArena<'a> {
    owner: Owner,
    arena_epoch: u64,
    bytes: &'a mut [u8],
    regions: [Region; 4],
    quota: usize,
    charged: usize,
    per_region_charge: usize,
}
impl<'a> FixedOwnedArena<'a> {
    pub(crate) fn new(owner: Owner, arena_epoch: u64, bytes: &'a mut [u8], quota: usize, per_region_charge: usize)
        -> Result<Self, ArenaFault>
    {
        if owner.tenant == 0 || owner.actor == 0 || owner.generation == 0 || arena_epoch == 0 {
            return Err(ArenaFault::Owner);
        }
        if bytes.len() > u32::MAX as usize || quota > u32::MAX as usize ||
            per_region_charge > quota { return Err(ArenaFault::Quota); }
        bytes.fill(0);
        Ok(Self { owner, arena_epoch, bytes, regions: [EMPTY_REGION; 4], quota, charged: 0, per_region_charge })
    }
    fn check_owner(&self, caller: Owner) -> Result<(), ArenaFault> {
        if caller != self.owner { return Err(ArenaFault::Owner); }
        Ok(())
    }
    fn region(&self, caller: Owner, id: RegionId) -> Result<Region, ArenaFault> {
        self.check_owner(caller)?;
        if id.owner != self.owner || id.arena_epoch != self.arena_epoch { return Err(ArenaFault::Stale); }
        let r = *self.regions.get(id.slot).ok_or(ArenaFault::Stale)?;
        if !r.live || r.generation != id.generation { return Err(ArenaFault::Stale); }
        Ok(r)
    }
    pub(crate) fn allocate(&mut self, caller: Owner, cap: usize) -> Result<RegionId, ArenaFault> {
        self.check_owner(caller)?;
        if cap == 0 || cap > self.bytes.len() { return Err(ArenaFault::Bounds); }
        let charge = cap.checked_add(self.per_region_charge).ok_or(ArenaFault::Quota)?;
        if self.charged > self.quota || charge > self.quota - self.charged {
            return Err(ArenaFault::Quota);
        }
        let slot = self.regions.iter().position(|r| !r.live && r.generation < u32::MAX)
            .ok_or(ArenaFault::Allocation)?;
        // Bounded first fit: at most four live intervals can obstruct placement.
        let mut offset = 0usize;
        loop {
            if cap > self.bytes.len() - offset { return Err(ArenaFault::Allocation); }
            let end = offset + cap;
            let overlap = self.regions.iter().find(|r| r.live &&
                offset < r.offset + r.cap && r.offset < end);
            match overlap {
                Some(r) => offset = r.offset + r.cap,
                None => break,
            }
        }
        let generation = self.regions[slot].generation + 1;
        self.bytes[offset..offset+cap].fill(0);
        self.regions[slot] = Region { offset, cap, generation, live: true };
        self.charged += charge;
        Ok(RegionId { owner: self.owner, arena_epoch: self.arena_epoch, slot, generation })
    }
    pub(crate) fn read(&self, caller: Owner, id: RegionId, offset: usize) -> Result<u8, ArenaFault> {
        let r = self.region(caller, id)?;
        if offset >= r.cap { return Err(ArenaFault::Bounds); }
        Ok(self.bytes[r.offset+offset])
    }
    pub(crate) fn write(&mut self, caller: Owner, id: RegionId, offset: usize, value: u8)
        -> Result<(), ArenaFault>
    {
        let r = self.region(caller, id)?;
        if offset >= r.cap { return Err(ArenaFault::Bounds); }
        self.bytes[r.offset+offset] = value;
        Ok(())
    }
    // Rust's shared borrow of the arena excludes growth or retirement.
    // This is a host borrow only; the Atto guest compiler must refine it.
    pub(crate) fn view(&self, caller: Owner, id: RegionId, used: usize)
        -> Result<&[u8], ArenaFault>
    {
        let r = self.region(caller, id)?;
        if used > r.cap { return Err(ArenaFault::Bounds); }
        Ok(&self.bytes[r.offset..r.offset+used])
    }
    fn retire_region(&mut self, id: RegionId, r: Region) {
        self.bytes[r.offset..r.offset+r.cap].fill(0);
        self.charged -= r.cap + self.per_region_charge;
        self.regions[id.slot].live = false;
        self.regions[id.slot].cap = 0;
        self.regions[id.slot].offset = 0;
    }
    pub(crate) fn retire(&mut self, caller: Owner, id: RegionId) -> Result<(), ArenaFault> {
        let r = self.region(caller, id)?;
        self.retire_region(id, r);
        Ok(())
    }
    pub(crate) fn grow(&mut self, caller: Owner, id: RegionId, used: usize, cap: usize)
        -> Result<RegionId, ArenaFault>
    {
        self.grow_inner(caller, id, used, cap, false)
    }
    fn grow_inner(&mut self, caller: Owner, id: RegionId, used: usize, cap: usize, fail: bool)
        -> Result<RegionId, ArenaFault>
    {
        let old = self.region(caller, id)?;
        if used > old.cap || cap < old.cap { return Err(ArenaFault::Bounds); }
        if cap == old.cap { return Ok(id); }
        let fresh = self.allocate(caller, cap)?;
        let r = self.regions[fresh.slot];
        // Both intervals were validated and are disjoint. No allocation, callback
        // or fallible operation after publication; the &mut borrow is exclusive.
        self.bytes.copy_within(old.offset..old.offset+used, r.offset);
        if fail {
            self.retire_region(fresh, r);
            return Err(ArenaFault::Injected);
        }
        self.retire_region(id, old);
        Ok(fresh)
    }
}
impl Drop for FixedOwnedArena<'_> {
    fn drop(&mut self) { self.bytes.fill(0); }
}
#[cfg(test)]
mod fixed_arena_tests {
    use super::*;
    const A: Owner = Owner { tenant: 1, actor: 2, generation: 3 };
    const B: Owner = Owner { tenant: 1, actor: 2, generation: 4 };
    #[test]
    fn exhaust_growth_and_peak_accounting() {
        let mut cases = 0;
        for quota in 3..=20 {
            for cap in 1..=8 {
                if cap+2 > quota { continue; }
                for used in 0..=cap {
                    for target in cap..=8 {
                        for fail in [false, true] {
                            let mut bytes = [0u8;16];
                            let mut arena = FixedOwnedArena::new(A,1,&mut bytes,quota,2).unwrap();
                            let old = arena.allocate(A,cap).unwrap();
                            for i in 0..used { arena.write(A,old,i,(i+1) as u8).unwrap(); }
                            let result = arena.grow_inner(A,old,used,target,fail);
                            let ok = target == cap || (!fail && cap+target+4 <= quota);
                            assert_eq!(result.is_ok(),ok);
                            let current = result.unwrap_or(old);
                            let expected_cap = if ok { target } else { cap };
                            assert_eq!(arena.charged,expected_cap+2);
                            for i in 0..used { assert_eq!(arena.read(A,current,i),Ok((i+1) as u8)); }
                            assert_eq!(arena.view(A,current,used).unwrap().len(),used);
                            if ok && target != cap { assert_eq!(arena.read(A,old,0),Err(ArenaFault::Stale)); }
                            assert_eq!(arena.read(B,current,0),Err(ArenaFault::Owner));
                            arena.retire(A,current).unwrap();
                            assert_eq!(arena.charged,0);
                            assert!(arena.bytes.iter().all(|b|*b==0));
                            cases+=1;
                        }
                    }
                }
            }
        }
        println!("fixed arena cases={cases}");
    }
    #[test]
    fn arena_epoch_and_owner_isolation() {
        let mut left = [0u8;8];
        let mut right = [0u8;8];
        let mut a = FixedOwnedArena::new(A,1,&mut left,8,0).unwrap();
        let mut b = FixedOwnedArena::new(A,2,&mut right,8,0).unwrap();
        let x=a.allocate(A,4).unwrap();
        let y=b.allocate(A,4).unwrap();
        assert_eq!(x.slot,y.slot);
        assert_eq!(x.generation,y.generation);
        assert_eq!(b.read(A,x,0),Err(ArenaFault::Stale));
        assert_eq!(b.write(A,x,0,1),Err(ArenaFault::Stale));
        assert_eq!(b.retire(A,x),Err(ArenaFault::Stale));
        assert_eq!(b.read(B,y,0),Err(ArenaFault::Owner));
        assert_eq!(b.read(A,y,0),Ok(0));
    }
    #[test]
    fn equal_epoch_and_slot_in_different_owner_domains() {
        let mut left = [0u8;8];
        let mut right = [0u8;8];
        let mut a=FixedOwnedArena::new(A,1,&mut left,8,0).unwrap();
        let mut b=FixedOwnedArena::new(B,1,&mut right,8,0).unwrap();
        let x=a.allocate(A,4).unwrap();
        let y=b.allocate(B,4).unwrap();
        assert_eq!((x.arena_epoch,x.slot,x.generation),(y.arena_epoch,y.slot,y.generation));
        assert_ne!(x,y);
        assert_eq!(b.read(B,x,0),Err(ArenaFault::Stale));
        assert_eq!(b.write(B,x,0,42),Err(ArenaFault::Stale));
        assert_eq!(b.grow(B,x,0,5),Err(ArenaFault::Stale));
        assert_eq!(b.retire(B,x),Err(ArenaFault::Stale));
        assert_eq!(b.read(B,y,0),Ok(0));
        assert_eq!(b.charged,4);
    }
    #[test]
    fn aggregate_quota_fragmentation_and_generation() {
        let mut bytes = [9u8;12];
        let mut a=FixedOwnedArena::new(A,1,&mut bytes,18,2).unwrap();
        let x=a.allocate(A,4).unwrap();
        let y=a.allocate(A,4).unwrap();
        let z=a.allocate(A,4).unwrap();
        assert_eq!(a.allocate(A,1),Err(ArenaFault::Quota));
        a.retire(A,y).unwrap();
        assert_eq!(a.grow(A,x,4,5),Err(ArenaFault::Quota));
        assert_eq!(a.allocate(A,5),Err(ArenaFault::Quota));
        let n=a.allocate(A,4).unwrap();
        assert_ne!(n,y);
        assert_eq!(a.read(A,y,0),Err(ArenaFault::Stale));
        a.retire(A,n).unwrap(); a.retire(A,z).unwrap();
        a.regions[n.slot].generation=u32::MAX;
        let next=a.grow(A,x,0,5).unwrap();
        assert_ne!(next.slot,n.slot);
        assert_eq!(a.read(A,x,0),Err(ArenaFault::Stale));
        a.retire(A,next).unwrap();
        assert_eq!(a.charged,0);
    }
}
