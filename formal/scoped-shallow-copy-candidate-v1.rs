//! Standalone bounded witness candidate; NOT wired to compiler admission.
//! Paths describe the complete canonical descendant inventory, not source annotations.
//! Trusted producer, typed IR provenance and emitted-copy refinement remain obligations.
use std::collections::{BTreeMap, BTreeSet};

type Path = Vec<u32>;
type Groups = BTreeMap<(u32, Path), u32>;
const MAX_CELLS: usize = 64;
const MAX_ROOTS: usize = 64;
const MAX_DEPTH: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Snapshot {
    // Trusted, non-reused compilation/snapshot domain in this abstract model.
    domain: u64,
    epoch: u64,
    // Includes occupied roots without tracked mutable descendants.
    roots: BTreeSet<u32>,
    cells: Groups,
    active_loans: BTreeSet<u32>,
}
#[derive(Debug, PartialEq, Eq)]
enum Denial { Budget, Layout, Coverage, LiveLoan, Send, Stale, Exhausted }

#[derive(Debug)]
struct Candidate {
    before: Snapshot,
    after: Snapshot,
}
fn valid_path(p: &[u32]) -> bool {
    !p.is_empty() && p.len() <= MAX_DEPTH && p.iter().all(|&x| x != 0)
}
fn plan(before: &Snapshot, source: u32, dest: u32,
        inventory: &BTreeSet<Path>, send: bool) -> Result<Candidate, Denial> {
    if send { return Err(Denial::Send); }
    if before.cells.len() > MAX_CELLS || inventory.len() > MAX_CELLS || before.active_loans.len() > MAX_CELLS || before.roots.len() >= MAX_ROOTS {
        return Err(Denial::Budget);
    }
    if before.domain == 0 || source == 0 || dest == 0 || source == dest ||
       before.roots.contains(&0) || !before.roots.contains(&source) || before.roots.contains(&dest) ||
       before.cells.iter().any(|((r,p),g)| !before.roots.contains(r) || *g == 0 || !valid_path(p)) ||
       inventory.iter().any(|p| !valid_path(p)) ||
       before.active_loans.iter().any(|g| *g == 0 || !before.cells.values().any(|v| v == g)) {
        return Err(Denial::Layout);
    }
    let epoch = before.epoch.checked_add(1).ok_or(Denial::Exhausted)?;
    let actual: BTreeSet<_> = before.cells.keys()
        .filter(|(r,_)| *r == source).map(|(_,p)| p.clone()).collect();
    if actual.is_empty() || &actual != inventory { return Err(Denial::Coverage); }
    if before.cells.len().checked_add(actual.len()).ok_or(Denial::Budget)? > MAX_CELLS {
        return Err(Denial::Budget);
    }
    let mut after = before.clone();
    after.epoch = epoch;
    after.roots.insert(dest);
    for path in actual {
        let group = before.cells[&(source,path.clone())];
        if before.active_loans.contains(&group) { return Err(Denial::LiveLoan); }
        after.cells.insert((dest,path),group);
    }
    Ok(Candidate { before: before.clone(), after })
}
// The canonical descriptor producer remains trusted; this adapter independently
// enumerates every mutable descendant occurrence in a bounded acyclic layout.
// No public boolean or user-provided list can substitute for this enumeration.
// Inheritance and recursive layouts are deliberately outside this first slice.
#[path = "../src/copy_graph_v1.rs"]
mod canonical;
use canonical::{FieldKind, TypeDescriptor, TypeId};

fn descriptor_paths(descriptors: &[TypeDescriptor], root: TypeId) -> Result<BTreeSet<Path>, Denial> {
    if descriptors.is_empty() || descriptors.len() > MAX_CELLS { return Err(Denial::Budget); }
    let mut all = BTreeMap::new();
    let mut fields = 0usize;
    for d in descriptors {
        if d.id == 0 || d.parent.is_some() || all.insert(d.id, d).is_some() {
            return Err(Denial::Layout);
        }
        fields = fields.checked_add(d.fields.len()).ok_or(Denial::Budget)?;
        if fields > MAX_CELLS { return Err(Denial::Budget); }
        let mut ids = BTreeSet::new();
        for f in &d.fields {
            if f.id == 0 || !ids.insert(f.id) { return Err(Denial::Layout); }
        }
    }
    fn walk(id: TypeId, all: &BTreeMap<TypeId, &TypeDescriptor>, path: &mut Path,
            pending: &mut BTreeSet<TypeId>, result: &mut BTreeSet<Path>,
            work: &mut usize) -> Result<(), Denial> {
        if !pending.insert(id) { return Err(Denial::Layout); }
        let ty = all.get(&id).ok_or(Denial::Layout)?;
        if !ty.shallow_copy_witness { return Err(Denial::Layout); }
        for f in &ty.fields {
            *work = work.checked_add(1).ok_or(Denial::Budget)?;
            if *work > MAX_CELLS { return Err(Denial::Budget); }
            match f.kind {
                FieldKind::Scalar | FieldKind::ImmutableShared => {}
                FieldKind::OwnedMutable(child) | FieldKind::SharedMutable(child) => {
                    if path.len() >= MAX_DEPTH || result.len() >= MAX_CELLS {
                        return Err(Denial::Budget);
                    }
                    path.push(f.id);
                    if !result.insert(path.clone()) { return Err(Denial::Layout); }
                    walk(child, all, path, pending, result, work)?;
                    path.pop();
                }
                FieldKind::Borrowed | FieldKind::Resource | FieldKind::Unresolved => {
                    return Err(Denial::Layout);
                }
            }
        }
        pending.remove(&id);
        Ok(())
    }
    let mut result = BTreeSet::new();
    walk(root, &all, &mut Vec::new(), &mut BTreeSet::new(), &mut result, &mut 0)?;
    Ok(result)
}

fn plan_from_descriptors(before: &Snapshot, source: u32, dest: u32,
                         descriptors: &[TypeDescriptor], root: TypeId, send: bool)
                         -> Result<Candidate, Denial> {
    if send { return Err(Denial::Send); }
    let paths = descriptor_paths(descriptors, root)?;
    plan(before, source, dest, &paths, false)
}

fn install(current: &mut Snapshot, candidate: Candidate) -> Result<(), Denial> {
    if *current != candidate.before { return Err(Denial::Stale); }
    *current = candidate.after;
    Ok(())
}
fn unique(snapshot: &Snapshot, group: u32) -> bool {
    group != 0 && !snapshot.active_loans.contains(&group) &&
        snapshot.cells.values().filter(|&&g| g == group).take(2).count() == 1
}

#[cfg(test)]
mod tests {
    use super::*;
    fn paths() -> BTreeSet<Path> { [vec![1],vec![1,2]].into_iter().collect() }
    fn snapshot() -> Snapshot {
        Snapshot { domain: 1, epoch: 7, roots: [1,3].into_iter().collect(), cells: [((1,vec![1]),1),((1,vec![1,2]),2),
            ((3,vec![2]),3)].into_iter().collect(), active_loans: BTreeSet::new() }
    }
    #[test]
    fn exact_nested_transition_and_unchanged_unrelated_group() {
        let mut s=snapshot();
        assert!(unique(&s,1) && unique(&s,2) && unique(&s,3));
        let c=plan(&s,1,2,&paths(),false).unwrap();
        assert_eq!(s,snapshot());
        install(&mut s,c).unwrap();
        assert_eq!(s.epoch,8);
        assert_eq!(s.cells[&(2,vec![1])],1);
        assert_eq!(s.cells[&(2,vec![1,2])],2);
        assert!(!unique(&s,1) && !unique(&s,2) && unique(&s,3));
    }
    #[test]
    fn invalid_requests_never_change_snapshot() {
        let mut s=snapshot();
        assert_eq!(plan(&s,1,2,&[vec![1]].into_iter().collect(),false).unwrap_err(),Denial::Coverage);
        assert_eq!(plan(&s,1,2,&[vec![1],vec![1,2],vec![9]].into_iter().collect(),false).unwrap_err(),Denial::Coverage);
        assert_eq!(plan(&s,1,3,&paths(),false).unwrap_err(),Denial::Layout);
        assert_eq!(plan(&s,1,1,&paths(),false).unwrap_err(),Denial::Layout);
        assert_eq!(plan(&s,1,2,&paths(),true).unwrap_err(),Denial::Send);
        assert_eq!(s,snapshot());
        s.active_loans.insert(2);
        let before=s.clone();
        assert_eq!(plan(&s,1,2,&paths(),false).unwrap_err(),Denial::LiveLoan);
        assert_eq!(s,before);
        s.epoch=u64::MAX;
        assert_eq!(plan(&s,1,2,&paths(),false).unwrap_err(),Denial::Exhausted);
    }
    #[test]
    fn stale_receipt_rejects_epoch_path_and_loan_changes() {
        for variant in 0..4 {
            let mut s=snapshot();
            let c=plan(&s,1,2,&paths(),false).unwrap();
            match variant {
                0 => s.epoch+=1,
                1 => { s.cells.insert((3,vec![2]),4); },
                2 => { s.active_loans.insert(2); },
                _ => { s.domain=2; },
            }
            let before=s.clone();
            assert_eq!(install(&mut s,c),Err(Denial::Stale));
            assert_eq!(s,before);
        }
    }
    #[test]
    fn concurrent_candidates_cannot_install_twice() {
        let mut s=snapshot();
        let c=plan(&s,1,2,&paths(),false).unwrap();
        let d=plan(&s,1,4,&paths(),false).unwrap();
        install(&mut s,c).unwrap();
        let before=s.clone();
        assert_eq!(install(&mut s,d),Err(Denial::Stale));
        assert_eq!(s,before);
    }
    #[test]
    fn exhaustive_two_path_group_assignment_and_unrelated_loan() {
        let mut count=0;
        for a in 1..=3 { for b in 1..=3 { for other in 1..=3 {
            for loan in 0..=3 {
                let mut s=snapshot();
                s.cells.insert((1,vec![1]),a);
                s.cells.insert((1,vec![1,2]),b);
                s.cells.insert((3,vec![2]),other);
                if loan!=0 { s.active_loans.insert(loan); }
                let before=s.clone();
                let result=plan(&s,1,2,&paths(),false);
                if loan != 0 && loan != a && loan != b && loan != other {
                    assert_eq!(result.unwrap_err(),Denial::Layout);
                    assert_eq!(s,before);
                } else if loan==a || loan==b {
                    assert_eq!(result.unwrap_err(),Denial::LiveLoan);
                    assert_eq!(s,before);
                } else {
                    install(&mut s,result.unwrap()).unwrap();
                    assert_eq!(s.cells[&(2,vec![1])],a);
                    assert_eq!(s.cells[&(2,vec![1,2])],b);
                    assert_eq!(s.cells[&(3,vec![2])],other);
                    assert!(!unique(&s,a) && !unique(&s,b));
                    assert_eq!(s.active_loans,before.active_loans);
                }
                count+=1;
            }
        }}}
        assert_eq!(count,108);
    }
    #[test]
    fn invalid_domain_and_loan_inventory_fail_closed() {
        let mut s=snapshot();
        s.domain=0;
        assert_eq!(plan(&s,1,2,&paths(),false).unwrap_err(),Denial::Layout);
        s=snapshot();
        for g in [0,99] {
            s.active_loans.insert(g);
            assert_eq!(plan(&s,1,2,&paths(),false).unwrap_err(),Denial::Layout);
            s.active_loans.clear();
        }
        s.active_loans.extend(1..=65);
        assert_eq!(plan(&s,1,2,&paths(),false).unwrap_err(),Denial::Budget);
    }
    fn desc(id:u32, fields:Vec<(u32, FieldKind)>) -> TypeDescriptor {
        TypeDescriptor { id, parent: None,
            fields: fields.into_iter().map(|(id,kind)| canonical::Field { id,kind }).collect(),
            shallow_copy_witness:true, deep_copy_witness:true, sendable:false }
    }
    fn layout() -> Vec<TypeDescriptor> {
        vec![desc(1,vec![(1,FieldKind::SharedMutable(2))]),
             desc(2,vec![(2,FieldKind::OwnedMutable(3))]),
             desc(3,vec![(1,FieldKind::Scalar)])]
    }
    #[test]
    fn descriptor_adapter_derives_nested_inventory_without_claimed_paths() {
        let d=layout();
        assert_eq!(descriptor_paths(&d,1).unwrap(),paths());
        let mut s=snapshot();
        let receipt=plan_from_descriptors(&s,1,2,&d,1,false).unwrap();
        install(&mut s,receipt).unwrap();
        assert_eq!(s.cells[&(2,vec![1,2])],2);
        // The canonical unscoped API must still reject this layout.
        let r=canonical::CopyRequest { concrete_type:1,static_type:1,
            mode:canonical::CopyMode::Shallow,actor_send:false };
        assert_eq!(canonical::admit_copy(&d,r).unwrap_err().0,"E_COPY_SHALLOW_ALIAS");
        let deep=canonical::CopyRequest { mode:canonical::CopyMode::Deep,..r };
        assert!(canonical::admit_copy(&d,deep).is_ok());
    }
    #[test]
    fn descriptor_adapter_rejects_invalid_or_incomplete_layouts() {
        for variant in 0..8 {
            let mut d=layout();
            match variant {
                0=>{d[1].fields[0].kind=FieldKind::SharedMutable(1);},
                1=>{d[1].fields[0].kind=FieldKind::OwnedMutable(99);},
                2=>{d[2].fields[0].kind=FieldKind::Borrowed;},
                3=>{d[2].fields[0].kind=FieldKind::Resource;},
                4=>{d[2].fields[0].kind=FieldKind::Unresolved;},
                5=>{d[2].parent=Some(1);},
                6=>{d[2].shallow_copy_witness=false;},
                _=>{let duplicate = d[2].fields[0].clone(); d[2].fields.push(duplicate);},
            }
            assert_eq!(descriptor_paths(&d,1),Err(Denial::Layout));
        }
        let mut s=snapshot();
        s.cells.remove(&(1,vec![1,2]));
        assert_eq!(plan_from_descriptors(&s,1,2,&layout(),1,false).unwrap_err(),Denial::Coverage);
        let mut d=layout();
        d[2].fields[0].kind=FieldKind::ImmutableShared;
        assert_eq!(descriptor_paths(&d,1).unwrap(),paths());
    }
    #[test]
    fn descriptor_adapter_counts_repeated_type_occurrences_not_just_types() {
        let mut d=layout();
        d[0].fields.push(canonical::Field {id:3,kind:FieldKind::SharedMutable(2)});
        let expected:BTreeSet<Path>=[vec![1],vec![1,2],vec![3],vec![3,2]].into_iter().collect();
        assert_eq!(descriptor_paths(&d,1).unwrap(),expected);
        let chain:Vec<_>=(1..=6).map(|id|desc(id,if id<6 {
            vec![(1,FieldKind::SharedMutable(id+1))]
        } else {vec![]})).collect();
        assert_eq!(descriptor_paths(&chain,1),Err(Denial::Budget));
    }
    #[test]
    fn bound_and_malformed_path_controls() {
        let mut s=snapshot();
        s.cells.insert((3,vec![0]),3);
        assert_eq!(plan(&s,1,2,&paths(),false).unwrap_err(),Denial::Layout);
        s=snapshot();
        s.roots.insert(4);
        for i in 1..=62 { s.cells.insert((4,vec![i]),3); }
        assert_eq!(plan(&s,1,2,&paths(),false).unwrap_err(),Denial::Budget);
    }
    #[test]
    fn occupied_scalar_only_destination_is_not_vacant() {
        let mut s=snapshot();
        s.roots.insert(2);
        let before=s.clone();
        assert_eq!(plan(&s,1,2,&paths(),false).unwrap_err(),Denial::Layout);
        assert_eq!(s,before);
        s.roots.remove(&2);
        let candidate=plan(&s,1,2,&paths(),false).unwrap();
        install(&mut s,candidate).unwrap();
        assert_eq!(s.roots,[1,2,3].into_iter().collect());
    }
    #[test]
    fn orphan_cells_and_root_only_snapshot_changes_fail_closed() {
        let mut s=snapshot();
        s.roots.remove(&3);
        assert_eq!(plan(&s,1,2,&paths(),false).unwrap_err(),Denial::Layout);
        s=snapshot();
        let c=plan(&s,1,2,&paths(),false).unwrap();
        s.roots.insert(4);
        let before=s.clone();
        assert_eq!(install(&mut s,c),Err(Denial::Stale));
        assert_eq!(s,before);
    }
    #[test]
    fn root_budget_includes_scalar_only_roots() {
        let mut s=snapshot();
        s.roots.extend(4..=64);
        assert_eq!(s.roots.len(),63);
        let c=plan(&s,1,2,&paths(),false).unwrap();
        install(&mut s,c).unwrap();
        assert_eq!(s.roots.len(),64);
        assert_eq!(plan(&s,1,65,&paths(),false).unwrap_err(),Denial::Budget);
    }

}
