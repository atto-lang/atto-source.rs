//! Standalone bounded witness candidate; NOT wired to compiler admission.
//! Paths describe the complete canonical descendant inventory, not source annotations.
//! Trusted producer, typed IR provenance and emitted-copy refinement remain obligations.
use std::collections::{BTreeMap, BTreeSet};

type Path = Vec<u32>;
type Groups = BTreeMap<(u32, Path), u32>;
const MAX_CELLS: usize = 64;
const MAX_DEPTH: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Snapshot {
    // Trusted, non-reused compilation/snapshot domain in this abstract model.
    domain: u64,
    epoch: u64,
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
    if before.cells.len() > MAX_CELLS || inventory.len() > MAX_CELLS || before.active_loans.len() > MAX_CELLS {
        return Err(Denial::Budget);
    }
    if before.domain == 0 || source == 0 || dest == 0 || source == dest ||
       before.cells.iter().any(|((r,p),g)| *r == 0 || *g == 0 || !valid_path(p)) ||
       inventory.iter().any(|p| !valid_path(p)) ||
       before.active_loans.iter().any(|g| *g == 0 || !before.cells.values().any(|v| v == g)) {
        return Err(Denial::Layout);
    }
    let epoch = before.epoch.checked_add(1).ok_or(Denial::Exhausted)?;
    if before.cells.keys().any(|(r,_)| *r == dest) {
        return Err(Denial::Layout);
    }
    let actual: BTreeSet<_> = before.cells.keys()
        .filter(|(r,_)| *r == source).map(|(_,p)| p.clone()).collect();
    if actual.is_empty() || &actual != inventory { return Err(Denial::Coverage); }
    if before.cells.len().checked_add(actual.len()).ok_or(Denial::Budget)? > MAX_CELLS {
        return Err(Denial::Budget);
    }
    let mut after = before.clone();
    after.epoch = epoch;
    for path in actual {
        let group = before.cells[&(source,path.clone())];
        if before.active_loans.contains(&group) { return Err(Denial::LiveLoan); }
        after.cells.insert((dest,path),group);
    }
    Ok(Candidate { before: before.clone(), after })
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
        Snapshot { domain: 1, epoch: 7, cells: [((1,vec![1]),1),((1,vec![1,2]),2),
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
    #[test]
    fn bound_and_malformed_path_controls() {
        let mut s=snapshot();
        s.cells.insert((3,vec![0]),3);
        assert_eq!(plan(&s,1,2,&paths(),false).unwrap_err(),Denial::Layout);
        s=snapshot();
        for i in 1..=62 { s.cells.insert((4,vec![i]),3); }
        assert_eq!(plan(&s,1,2,&paths(),false).unwrap_err(),Denial::Budget);
    }
}
