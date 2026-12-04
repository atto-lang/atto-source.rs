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
    claim(*msg, Type::Int)?;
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
        sites.push(Site {recovery,activation,captures});
    }
    Ok(Layout {sites})
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> TFunc {
        let pos = Pos {line:1,col:1};
        TFunc { name:"cleanup".into(), params:vec![Type::Int], ret:Type::Int,
            locals:vec![Type::Int,Type::Bool,Type::Int,Type::Bool,Type::Bool,Type::Int,Type::Bool,Type::Bool,Type::Bool],
            body:vec![
                TStmt::UnwindFrame {ret:Some(1),saved:2,msg:3,kind:4,pending:5},
                TStmt::Defer {flag:7,args:vec![(6,TE {e:TExpr::I64(7),ty:Type::Int})],body:vec![],pos},
                TStmt::Recover {flag:9,args:vec![(8,TE {e:TExpr::Bool(true),ty:Type::Bool})],body:vec![TStmt::RecoverNext],pos}
            ] }
    }
    #[test]
    fn all_fixed_slots_are_aligned_and_disjoint() {
        assert_eq!(TASK_FRAME_BYTES, 552);
        for slot in 0..MAX_TASK_SLOTS {
            let offset=task_slot_offset(slot).unwrap();
            assert_eq!(offset, 40 + 8 * slot as u32);
            assert_eq!(offset % 8, 0);
            assert!(offset + 8 <= TASK_FRAME_BYTES);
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
}
