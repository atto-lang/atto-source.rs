//! Forward may-state analysis for independent resource slots. Each node
//! has one event. Split edges before supplying outcome-specific events.
//! No aliases, overlapping loans or conditional refinement in this profile.
use std::collections::VecDeque;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Policy {
    Affine,
    Linear,
    // Dormant until the edge that creates the obligation is taken.
    LinearOnAcquire,
}

// The analysis covers the full event vocabulary; the current owned-unwind
// lowering emits Acquire, Consume and Exit nodes.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub enum Event {
    Pass,
    Consume(usize),
    Drop(usize),
    Acquire(usize),
    Borrow(usize),
    Release(usize),
    Exit,
}

#[derive(Debug)]
pub struct Node {
    pub event: Event,
    pub edges: Vec<usize>,
}

const LIVE: u8 = 1;
const GONE: u8 = 2;
const LOAN: u8 = 4;

pub fn check(policy: &[Policy], nodes: &[Node]) -> Result<(), &'static str> {
    if nodes.is_empty() || nodes.len() > 4096 || policy.is_empty() || policy.len() > 64 {
        return Err("E_RESOURCE_GRAPH");
    }
    for node in nodes {
        if node.edges.len() > 2 || node.edges.iter().any(|&i| i >= nodes.len())
            || matches!(node.event, Event::Exit) != node.edges.is_empty()
        {
            return Err("E_RESOURCE_GRAPH");
        }
        match node.event {
            Event::Pass | Event::Exit => (),
            Event::Consume(i) | Event::Drop(i) | Event::Acquire(i)
            | Event::Borrow(i) | Event::Release(i) if i < policy.len() => (),
            _ => return Err("E_RESOURCE_GRAPH"),
        }
    }
    let mut incoming = vec![vec![0u8; policy.len()]; nodes.len()];
    for (bits, kind) in incoming[0].iter_mut().zip(policy) {
        *bits = if *kind == Policy::LinearOnAcquire { GONE } else { LIVE };
    }
    let mut work = VecDeque::from([0usize]);
    let mut queued = vec![false; nodes.len()];
    queued[0] = true;
    while let Some(pc) = work.pop_front() {
        queued[pc] = false;
        let mut state = incoming[pc].clone();
        let node = &nodes[pc];
        match node.event {
            Event::Exit => {
                for (&bits, &kind) in state.iter().zip(policy) {
                    if bits & LOAN != 0 {
                        return Err("E_RESOURCE_LOAN");
                    }
                    if kind != Policy::Affine && bits & LIVE != 0 {
                        return Err("E_LINEAR_EXIT");
                    }
                }
            }
            Event::Pass => (),
            Event::Acquire(i) => {
                if state[i] != GONE {
                    return Err("E_RESOURCE_OVERWRITE");
                }
                state[i] = LIVE;
            }
            Event::Release(i) => {
                if state[i] != LOAN {
                    return Err("E_RESOURCE_LOAN");
                }
                state[i] = LIVE;
            }
            Event::Consume(i) | Event::Drop(i) | Event::Borrow(i) => {
                if state[i] & LOAN != 0 {
                    return Err("E_RESOURCE_LOAN");
                }
                if state[i] != LIVE {
                    return Err("E_MOVED");
                }
                if matches!(node.event, Event::Drop(_)) && policy[i] != Policy::Affine {
                    return Err("E_LINEAR_DROP");
                }
                state[i] = if matches!(node.event, Event::Borrow(_)) { LOAN } else { GONE };
            }
        }
        // Each bit grows monotonically at a point. At most 3 * slots
        // additions per point, even with cycles and duplicate edges.
        for &next in &node.edges {
            let mut changed = false;
            for (dst, &src) in incoming[next].iter_mut().zip(&state) {
                changed |= *dst & src != src;
                *dst |= src;
            }
            if changed && !queued[next] {
                queued[next] = true;
                work.push_back(next);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{check, Event::*, Node, Policy::*};

    fn n(event: super::Event, edges: &[usize]) -> Node {
        Node { event, edges: edges.to_vec() }
    }

    #[test]
    fn skipped_recovery_and_missing_cleanup() {
        let graph = [n(Consume(0), &[1, 2]), n(Consume(1), &[2]), n(Exit, &[])];
        assert_eq!(check(&[Linear, Affine], &graph), Ok(()));
        assert_eq!(check(&[Linear, Linear], &graph), Err("E_LINEAR_EXIT"));
    }

    #[test]
    fn conditional_obligation_cannot_escape_after_activation() {
        let mut graph = [n(Pass, &[1, 3]), n(Acquire(0), &[2]), n(Consume(0), &[3]), n(Exit, &[])];
        assert_eq!(check(&[LinearOnAcquire], &graph), Ok(()));
        graph[2].event = Pass;
        assert_eq!(check(&[LinearOnAcquire], &graph), Err("E_LINEAR_EXIT"));
        graph[2].event = Drop(0);
        assert_eq!(check(&[LinearOnAcquire], &graph), Err("E_LINEAR_DROP"));
        graph[2].event = Acquire(0);
        assert_eq!(check(&[LinearOnAcquire], &graph), Err("E_RESOURCE_OVERWRITE"));
        graph[2].event = Consume(0);
        graph[0].edges = vec![1, 2];
        assert_eq!(check(&[LinearOnAcquire], &graph), Err("E_MOVED"));
    }

    #[test]
    fn backedge_requires_fresh_instance() {
        let mut graph = [n(Consume(0), &[1, 2]), n(Pass, &[0]), n(Exit, &[])];
        assert_eq!(check(&[Linear], &graph), Err("E_MOVED"));
        graph[1].event = Acquire(0);
        assert_eq!(check(&[Linear], &graph), Ok(()));
        graph[0].event = Acquire(0);
        assert_eq!(check(&[Linear], &graph), Err("E_RESOURCE_OVERWRITE"));
    }

    #[test]
    fn cancellation_cannot_retire_a_loan() {
        let mut graph = [n(Borrow(0), &[1, 2]), n(Release(0), &[3]),
                         n(Pass, &[3]), n(Consume(0), &[4]), n(Exit, &[])];
        assert_eq!(check(&[Affine], &graph), Err("E_RESOURCE_LOAN"));
        graph[2].event = Release(0);
        assert_eq!(check(&[Linear], &graph), Ok(()));
    }

    #[test]
    fn drop_and_unreachable_code() {
        let graph = [n(Drop(0), &[1]), n(Exit, &[]), n(Consume(0), &[2])];
        assert_eq!(check(&[Affine], &graph), Ok(()));
        assert_eq!(check(&[Linear], &graph), Err("E_LINEAR_DROP"));
        assert_eq!(check(&[Affine], &[n(Pass, &[1])]), Err("E_RESOURCE_GRAPH"));
        assert_eq!(check(&[Affine], &[n(Pass, &[])]), Err("E_RESOURCE_GRAPH"));
    }

    #[test]
    fn mixed_join_cannot_consume() {
        let graph = [n(Pass, &[1, 2]), n(Consume(0), &[3]), n(Pass, &[3]),
                     n(Consume(0), &[4]), n(Exit, &[])];
        assert_eq!(check(&[Affine], &graph), Err("E_MOVED"));
    }
}
