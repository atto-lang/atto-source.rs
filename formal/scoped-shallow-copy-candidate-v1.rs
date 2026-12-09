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

fn descriptor_inventory(descriptors: &[TypeDescriptor], root: TypeId) -> Result<BTreeMap<Path, (TypeId, FieldKind)>, Denial> {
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
            pending: &mut BTreeSet<TypeId>, result: &mut BTreeMap<Path, (TypeId, FieldKind)>,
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
                    if result.insert(path.clone(), (child, f.kind)).is_some() { return Err(Denial::Layout); }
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
    let mut result = BTreeMap::new();
    walk(root, &all, &mut Vec::new(), &mut BTreeSet::new(), &mut result, &mut 0)?;
    Ok(result)
}

fn descriptor_paths(descriptors: &[TypeDescriptor], root: TypeId) -> Result<BTreeSet<Path>, Denial> {
    Ok(descriptor_inventory(descriptors, root)?.into_keys().collect())
}

// A separate typed staging API. No external receipt decoding, authentication
// of producer identities or production admission is implied. Bind the entire
// descriptor table and root/type mapping to the snapshot; never select a root
// type from a caller's requested copy type. OwnedMutable remains denied until
// a distinct transition contract exists for ownership-bearing fields.
#[derive(Clone, Debug, PartialEq, Eq)]
struct TypedSnapshot {
    state: Snapshot,
    root_types: BTreeMap<u32, TypeId>,
    descriptors: Vec<TypeDescriptor>,
}
#[derive(Debug)]
struct TypedCandidate {
    before: TypedSnapshot,
    after: TypedSnapshot,
}
fn validate_typed(before: &TypedSnapshot) -> Result<(), Denial> {
    if before.root_types.len() > MAX_ROOTS || before.state.cells.len() > MAX_CELLS
        || before.descriptors.len() > MAX_CELLS {
        return Err(Denial::Budget);
    }
    if before.root_types.keys().copied().collect::<BTreeSet<_>>() != before.state.roots {
        return Err(Denial::Layout);
    }
    let mut group_types = BTreeMap::new();
    // An alias of the same physical parent must name the same child for
    // each field. Otherwise a nested group may appear falsely unique.
    let mut group_edges = BTreeMap::new();
    let mut covered = 0usize;
    for (&root, &ty) in &before.root_types {
        let expected = descriptor_inventory(&before.descriptors, ty)?;
        let actual: BTreeMap<_,_> = before.state.cells.iter()
            .filter(|((r,_),_)| *r == root)
            .map(|((_,p),g)| (p.clone(), *g)).collect();
        if actual.keys().ne(expected.keys()) { return Err(Denial::Coverage); }
        covered += actual.len();
        for (path, (child, kind)) in expected {
            if matches!(kind, FieldKind::OwnedMutable(_)) { return Err(Denial::Layout); }
            let group = actual[&path];
            if group == 0 || group_types.insert(group, child).is_some_and(|old| old != child) {
                return Err(Denial::Layout);
            }
            if path.len() > 1 {
                let prefix = &path[..path.len()-1];
                let parent = *actual.get(prefix).ok_or(Denial::Coverage)?;
                let field = path[path.len()-1];
                if group_edges.insert((parent, field), group).is_some_and(|old| old != group) {
                    return Err(Denial::Layout);
                }
            }
        }
    }
    if covered != before.state.cells.len() { return Err(Denial::Coverage); }
    Ok(())
}
fn plan_typed(before: &TypedSnapshot, source: u32, dest: u32, send: bool)
              -> Result<TypedCandidate, Denial> {
    if send { return Err(Denial::Send); }
    validate_typed(before)?;
    let ty = *before.root_types.get(&source).ok_or(Denial::Layout)?;
    let paths = descriptor_paths(&before.descriptors, ty)?;
    let transition = plan(&before.state, source, dest, &paths, false)?;
    let mut after = before.clone();
    after.state = transition.after;
    after.root_types.insert(dest, ty);
    validate_typed(&after)?;
    Ok(TypedCandidate { before: before.clone(), after })
}
fn install_typed(current: &mut TypedSnapshot, candidate: TypedCandidate) -> Result<(), Denial> {
    if *current != candidate.before { return Err(Denial::Stale); }
    *current = candidate.after;
    Ok(())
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
    fn typed_snapshot() -> TypedSnapshot {
        let mut state = snapshot();
        // Unrelated root has a scalar-only layout and no mutable paths.
        state.cells.remove(&(3,vec![2]));
        let mut descriptors = layout();
        descriptors[1].fields[0].kind = FieldKind::SharedMutable(3);
        TypedSnapshot { state, root_types: [(1,1),(3,3)].into_iter().collect(), descriptors }
    }
    #[test]
    fn typed_plan_derives_root_type_and_installs_exact_destination_type() {
        let mut s = typed_snapshot();
        let before = s.clone();
        let c = plan_typed(&s,1,2,false).unwrap();
        assert_eq!(s,before);
        install_typed(&mut s,c).unwrap();
        assert_eq!(s.root_types[&2],1);
        assert_eq!(s.root_types[&3],3);
        assert_eq!(s.state.cells[&(2,vec![1,2])],2);
        assert_eq!(s.descriptors,before.descriptors);
        assert!(!unique(&s.state,1) && !unique(&s.state,2));
    }
    #[test]
    fn typed_plan_rejects_wrong_types_and_inconsistent_alias_groups() {
        let mut s=typed_snapshot();
        s.root_types.insert(1,2);
        assert_eq!(plan_typed(&s,1,2,false).unwrap_err(),Denial::Coverage);
        s=typed_snapshot();
        s.state.cells.insert((1,vec![1,2]),1);
        assert_eq!(plan_typed(&s,1,2,false).unwrap_err(),Denial::Layout);
        s=typed_snapshot();
        s.descriptors[1].fields[0].kind=FieldKind::OwnedMutable(3);
        assert_eq!(plan_typed(&s,1,2,false).unwrap_err(),Denial::Layout);
        s=typed_snapshot();
        s.root_types.remove(&3);
        assert_eq!(plan_typed(&s,1,2,false).unwrap_err(),Denial::Layout);
        s=typed_snapshot();
        s.state.cells.insert((3,vec![1]),3);
        assert_eq!(plan_typed(&s,1,2,false).unwrap_err(),Denial::Coverage);
    }
    #[test]
    fn typed_receipts_reject_descriptor_and_root_type_drift() {
        for variant in 0..4 {
            let mut s=typed_snapshot();
            let c=plan_typed(&s,1,2,false).unwrap();
            match variant {
                0=>{s.descriptors[2].fields[0].kind=FieldKind::ImmutableShared;},
                1=>{s.root_types.insert(1,2);},
                2=>{s.descriptors.reverse();},
                _=>{s.state.domain=2;},
            }
            let before=s.clone();
            assert_eq!(install_typed(&mut s,c),Err(Denial::Stale));
            assert_eq!(s,before);
        }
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

    #[test]
    fn aliases_of_same_parent_must_agree_on_child_identity() {
        let mut s = typed_snapshot();
        let c = plan_typed(&s,1,2,false).unwrap();
        install_typed(&mut s,c).unwrap();
        assert!(validate_typed(&s).is_ok());
        // Both paths to parent group 1 must agree on field 2.
        s.state.cells.insert((2,vec![1,2]),4);
        assert_eq!(validate_typed(&s),Err(Denial::Layout));
        let before=s.clone();
        assert_eq!(plan_typed(&s,1,4,false).unwrap_err(),Denial::Layout);
        assert_eq!(s,before);
    }
    #[test]
    fn repeated_parent_occurrences_within_root_must_agree() {
        let mut s=typed_snapshot();
        s.descriptors[0].fields.push(canonical::Field { id:3, kind:FieldKind::SharedMutable(2) });
        s.state.cells.insert((1,vec![3]),1);
        s.state.cells.insert((1,vec![3,2]),2);
        assert!(validate_typed(&s).is_ok());
        s.state.cells.insert((1,vec![3,2]),4);
        assert_eq!(validate_typed(&s),Err(Denial::Layout));
    }

}
