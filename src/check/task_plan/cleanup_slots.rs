//! Candidate persistent cleanup placement over actual typed IR.
//! This is a layout check only, not an admission certificate for execution:
//! liveness, all writes, effects, cancellation and destruction remain unproved.
use super::*;

#[derive(Debug, PartialEq, Eq)]
struct Site {
    recovery: bool,
    activation: u32,
    captures: Vec<(u32, Type)>,
}

impl Site {
    // Bit positions are field ordinals, NOT physical slot numbers. The
    // emitter must separately retain the lexical initialization order.
    fn capture_mask(&self) -> u64 {
        prefix_mask(self.captures.len()).expect("bounded capture layout")
    }

    // A partially built scalar environment may only contain a prefix of
    // the declared fields. Produce the reverse-order clearing plan; owned
    // captures will additionally need verified typed drop identities.
    fn rollback_offsets(&self, initialized: u64) -> Option<Vec<u32>> {
        let count = initialized.count_ones() as usize;
        if prefix_mask(count)? != initialized || initialized & !self.capture_mask() != 0 {
            return None;
        }
        Some(self.captures[..count].iter().rev().map(|(offset, _)| *offset).collect())
    }
}

fn prefix_mask(count: usize) -> Option<u64> {
    match count {
        0..=63 => Some((1u64 << count) - 1),
        64 => Some(u64::MAX),
        _ => None,
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Layout {
    sites: Vec<Site>,
}

impl Layout {
    pub(super) fn summary(&self) -> String {
        let captures: usize = self.sites.iter().map(|s| s.captures.len()).sum();
        let recoveries = self.sites.iter().filter(|s| s.recovery).count();
        format!("candidate persistent layout: {} activation slots, {captures} capture slots, {recoveries} recovery sites",
            self.sites.len())
    }
}

// Only top-level, unique lexical sites with identity-free scalar captures.
// Existing synchronous string descriptors and owned/borrowed values are
// deliberately outside this candidate; no storage promotion is implied.
pub(super) fn layout(f: &TFunc) -> Result<Layout, &'static str> {
    if f.params.len().checked_add(f.locals.len()).is_none_or(|n| n > MAX_TASK_SLOTS) {
        return Err("frame slot quota");
    }
    let mut claimed = 0u64;
    let mut claim = |slot: u32, ty: Type| -> Result<u32, &'static str> {
        let index = slot as usize;
        let local = index.checked_sub(f.params.len()).ok_or("parameter alias")?;
        if f.locals.get(local) != Some(&ty) { return Err("slot type or range"); }
        let offset = task_slot_offset(index).ok_or("frame slot range")?;
        let bit = 1u64.checked_shl(slot).ok_or("frame slot range")?;
        if claimed & bit != 0 { return Err("overlapping cleanup or unwind slots"); }
        claimed |= bit;
        Ok(offset)
    };
    let Some(TStmt::UnwindFrame {ret,saved,msg,kind,pending}) = f.body.first() else {
        return Err("missing leading unwind frame");
    };
    match (ret, f.ret) {
        (None, Type::Void) => {},
        (Some(slot), t) if t != Type::Void => { claim(*slot, t)?; },
        _ => return Err("return slot mismatch"),
    }
    claim(*saved, Type::Bool)?;
    claim(*msg, Type::Error)?;
    claim(*kind, Type::Bool)?;
    claim(*pending, Type::Bool)?;
    let mut sites = Vec::new();
    for stmt in &f.body[1..] {
        let (recovery, flag, args, body) = match stmt {
            TStmt::Defer {flag,args,body,..} => (false,flag,args,body),
            TStmt::Recover {flag,args,body,..} => (true,flag,args,body),
            _ => {
                if requires_continuation_unwind(std::slice::from_ref(stmt)) {
                    return Err("nested or unsupported unwind shape");
                }
                continue;
            }
        };
        if stmt_exists(body, &|s| matches!(s, TStmt::UnwindFrame {..} | TStmt::Try {..} |
            TStmt::Defer {..} | TStmt::Recover {..} | TStmt::Suspend {..})) {
            return Err("nested or suspending cleanup body");
        }
        let activation = claim(*flag, Type::Bool)?;
        let mut captures = Vec::new();
        for (slot, value) in args {
            if !matches!(value.ty, Type::Int | Type::Bool | Type::Float) {
                return Err("capture not an identity-free scalar");
            }
            captures.push((claim(*slot, value.ty)?, value.ty));
        }
        let site = Site {recovery,activation,captures};
        // Preflight the complete clearing plan and each legal partial
        // prefix. This does not execute or publish any cleanup record.
        for n in 0..=site.captures.len() {
            let initialized = prefix_mask(n).ok_or("capture mask capacity")?;
            let rollback = site.rollback_offsets(initialized).ok_or("invalid initialization prefix")?;
            if rollback.len() != n { return Err("incomplete capture clearing plan"); }
        }
        sites.push(site);
    }
    Ok(Layout {sites})
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> TFunc {
        let pos = Pos {line:1,col:1};
        TFunc { name:"cleanup".into(), params:vec![Type::Int], ret:Type::Int,
            locals:vec![Type::Int,Type::Bool,Type::Error,Type::Bool,Type::Bool,Type::Int,Type::Bool,Type::Bool,Type::Bool],
            body:vec![
                TStmt::UnwindFrame {ret:Some(1),saved:2,msg:3,kind:4,pending:5},
                TStmt::Defer {flag:7,args:vec![(6,TE {e:TExpr::I64(7),ty:Type::Int})],body:vec![],pos},
                TStmt::Recover {flag:9,args:vec![(8,TE {e:TExpr::Bool(true),ty:Type::Bool})],body:vec![TStmt::RecoverNext],pos}
            ] }
    }
    #[test]
    fn all_fixed_slots_are_aligned_and_disjoint() {
        let max_frame = TASK_FRAME_HEADER_BYTES + TASK_SLOT_BYTES * MAX_TASK_SLOTS as u32;
        assert_eq!(max_frame, 552);
        for slot in 0..MAX_TASK_SLOTS {
            let offset=task_slot_offset(slot).unwrap();
            assert_eq!(offset, 40 + 8 * slot as u32);
            assert_eq!(offset % 8, 0);
            assert!(offset + 8 <= max_frame);
            if slot > 0 {
                assert_eq!(task_slot_offset(slot-1).unwrap()+8, offset);
            }
        }
        assert_eq!(task_slot_offset(MAX_TASK_SLOTS), None);
        assert_eq!(task_slot_offset(usize::MAX), None);
    }

    #[test]
    fn typed_sites_share_the_runtime_frame_addressing() {
        let f=fixture();
        let p=layout(&f).unwrap();
        assert_eq!(p.sites, vec![
            Site {recovery:false,activation:96,captures:vec![(88,Type::Int)]},
            Site {recovery:true,activation:112,captures:vec![(104,Type::Bool)]},
        ]);
    }
    #[test]
    fn capture_masks_cover_full_word_without_shift_overflow() {
        assert_eq!(prefix_mask(0), Some(0));
        assert_eq!(prefix_mask(63), Some(u64::MAX >> 1));
        assert_eq!(prefix_mask(64), Some(u64::MAX));
        assert_eq!(prefix_mask(65), None);
    }

    #[test]
    fn rollback_uses_lexical_order_not_physical_offset_order() {
        let s = Site {recovery:false, activation:40,
            captures:vec![(112,Type::Int),(48,Type::Bool),(88,Type::Float)]};
        assert_eq!(s.capture_mask(), 7);
        assert_eq!(s.rollback_offsets(0), Some(vec![]));
        assert_eq!(s.rollback_offsets(1), Some(vec![112]));
        assert_eq!(s.rollback_offsets(3), Some(vec![48,112]));
        assert_eq!(s.rollback_offsets(7), Some(vec![88,48,112]));
        for bad in [2,4,5,6,8,15,u64::MAX] {
            assert_eq!(s.rollback_offsets(bad), None);
        }
    }

    #[test]
    fn denies_bad_slots_types_shapes_and_overlap() {
        for bad in [0,1,2,7,9,64,u32::MAX] {
            let mut f=fixture();
            if let TStmt::Defer {args,..}=&mut f.body[1] {args[0].0=bad;}
            assert!(layout(&f).is_err(), "bad capture slot {bad}");
        }
        let mut f=fixture();
        if let TStmt::Recover {flag,..}=&mut f.body[2] {*flag=7;}
        assert!(layout(&f).is_err());
        let mut f=fixture();
        if let TStmt::Defer {args,..}=&mut f.body[1] {args[0].1.ty=Type::Str;}
        assert!(layout(&f).is_err());
        let mut f=fixture();
        f.body.remove(0);
        assert!(layout(&f).is_err());
        let mut f=fixture();
        let site=f.body.pop().unwrap();
        f.body.push(TStmt::Block(vec![site]));
        assert!(layout(&f).is_err());
        let mut f=fixture();
        f.locals.resize(64,Type::Int);
        assert!(layout(&f).is_err());
    }

    #[test]
    fn exhaustive_prefix_rollback_against_ordinal_scan() {
        // Independently scan bits in lexical field order, not popcount or
        // numeric slot order. Include every 16-bit mask for every extent.
        let mut accepted = 0usize;
        let mut denied = 0usize;
        for extent in 0..=16usize {
            let s = Site { recovery:false, activation:40,
                captures:(0..extent).map(|i| (48+8*((i*7)%16) as u32, Type::Int)).collect() };
            for mask in 0..=u16::MAX as u64 {
                let count = (0..64).take_while(|i| mask & (1u64 << i) != 0).count();
                let expected = if count <= extent && (count..64).all(|i| mask & (1u64 << i) == 0) {
                    Some((0..count).rev().map(|i| 48+8*((i*7)%16) as u32).collect::<Vec<_>>())
                } else { None };
                assert_eq!(s.rollback_offsets(mask), expected, "extent {extent} mask {mask:#x}");
                if expected.is_some() { accepted+=1; } else { denied+=1; }
            }
        }
        assert_eq!(accepted,153);
        assert_eq!(accepted+denied,1_114_112);
        // Exercise full-width helper arithmetic independently of the actual
        // frame metadata quota, which further limits admitted capture count.
        let s=Site { recovery:true, activation:40,
            captures:(0..64u32).map(|i| (48+8*((i*17)%64),Type::Bool)).collect() };
        for count in 0..=64usize {
            let mut mask=0u64;
            for i in 0..count { mask |= 1u64<<i; }
            let expected=(0..count).rev().map(|i| 48+8*((i*17)%64) as u32).collect::<Vec<_>>();
            assert_eq!(s.rollback_offsets(mask),Some(expected));
            if (2..64).contains(&count) {
                assert_eq!(s.rollback_offsets(mask & !1),None);
                assert_eq!(s.rollback_offsets((mask & !1) | (1u64<<count)),None);
            }
        }
        println!("CLEANUP_PREFIX_ACTUAL_PASS cases={} accepted={} denied={} full_width=65",accepted+denied,accepted,denied);
    }
}
