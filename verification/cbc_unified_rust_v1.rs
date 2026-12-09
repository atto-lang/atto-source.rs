//! Independent HOST_ONLY bounded unified-exit verifier. No source or native lowering.
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Channel { Normal, Throw, Raise, Panic, Cancel }
#[derive(Clone, Copy, Debug)]
enum Event { Keep, Throw, Raise, HandleThrow, HandleRaise, Panic, Cancel }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Exit { None, Return, Panicked, Cancelled }
#[derive(Clone, Copy, Debug)]
enum Op { Acquire, Use, Consume }
#[derive(Clone, Copy)]
struct Edge { dest: usize, event: Event, tag: u8 }
struct Node { ch: Channel, tag: u8, ops: Vec<(Op, usize)>, edges: Vec<Edge>, exit: Exit }
const MAX_NODES: usize = 4097;
const MAX_EDGES: usize = 32768;
const MAX_OPS: usize = 65536;
const MAX_SLOTS: usize = 256;

fn known(t: u8) -> bool { t == 1 || t == 2 }
fn recoverable(c: Channel) -> bool { matches!(c, Channel::Throw | Channel::Raise) }
fn transition(n: &Node, e: Edge, d: &Node) -> bool {
    use Channel as C;
    match e.event {
        Event::Keep => e.tag == 0 && n.ch == d.ch && n.tag == d.tag,
        Event::Throw => n.ch == C::Normal && d.ch == C::Throw && known(e.tag) && e.tag == d.tag,
        Event::Raise => n.ch == C::Normal && d.ch == C::Raise && known(e.tag) && e.tag == d.tag,
        Event::HandleThrow => n.ch == C::Throw && d.ch == C::Normal && e.tag == n.tag,
        Event::HandleRaise => n.ch == C::Raise && d.ch == C::Normal && e.tag == n.tag,
        Event::Panic => n.ch == C::Normal && d.ch == C::Panic && e.tag == 0,
        Event::Cancel => n.ch == C::Normal && d.ch == C::Cancel && e.tag == 0,
    }
}
fn verify(g: &[Node]) -> bool {
    use Channel as C;
    if g.is_empty() || g.len() > MAX_NODES || g[0].ch != C::Normal { return false; }
    let (mut edges, mut ops, mut pending) = (0, 0, 0);
    let mut degree = vec![0usize; g.len()];
    // One scratch stamp per target instead of an allocation per node.
    let mut seen = vec![usize::MAX; g.len()];
    for (i, n) in g.iter().enumerate() {
        if if recoverable(n.ch) { !known(n.tag) } else { n.tag != 0 } { return false; }
        if n.ch != C::Normal { pending += 1; }
        if n.edges.len() > MAX_EDGES - edges || n.ops.len() > MAX_OPS - ops { return false; }
        edges += n.edges.len(); ops += n.ops.len();
        if n.edges.is_empty() {
            if !matches!((n.ch,n.exit),(C::Normal,Exit::Return)|(C::Panic,Exit::Panicked)|(C::Cancel,Exit::Cancelled)) { return false; }
        } else if n.exit != Exit::None { return false; }
        for &e in &n.edges {
            let Some(d) = g.get(e.dest) else { return false; };
            if seen[e.dest] == i || !transition(n,e,d) { return false; }
            seen[e.dest] = i;
            if n.ch != C::Normal && d.ch != C::Normal { degree[e.dest] += 1; }
        }
    }
    let mut q = VecDeque::new();
    for (i,n) in g.iter().enumerate() {
        if n.ch != C::Normal && degree[i] == 0 { q.push_back(i); }
    }
    let mut visited = 0;
    while let Some(i) = q.pop_front() {
        visited += 1;
        for e in &g[i].edges {
            if g[e.dest].ch != C::Normal {
                degree[e.dest] -= 1;
                if degree[e.dest] == 0 { q.push_back(e.dest); }
            }
        }
    }
    if visited != pending { return false; }
    let mut incoming = vec![None::<Vec<usize>>;g.len()];
    incoming[0] = Some(Vec::new());
    q.push_back(0); visited = 0;
    while let Some(i) = q.pop_front() {
        visited += 1;
        let mut stack = incoming[i].as_ref().expect("queued state").clone();
        for &(op,slot) in &g[i].ops {
            if slot >= MAX_SLOTS { return false; }
            match op {
                Op::Acquire => { if stack.contains(&slot) { return false; } stack.push(slot); }
                Op::Use => if !stack.contains(&slot) { return false; },
                Op::Consume => if stack.pop() != Some(slot) { return false; },
            }
        }
        if g[i].edges.is_empty() && !stack.is_empty() { return false; }
        for e in &g[i].edges {
            match &incoming[e.dest] {
                Some(old) if old != &stack => return false,
                Some(_) => (),
                None => { incoming[e.dest] = Some(stack.clone()); q.push_back(e.dest); }
            }
        }
    }
    visited == g.len()
}
fn edge(dest: usize,event: Event,tag: u8) -> Edge { Edge {dest,event,tag} }
fn node(ch: Channel,tag: u8,ops: Vec<(Op,usize)>,edges: Vec<Edge>,exit: Exit) -> Node {
    Node {ch,tag,ops,edges,exit}
}
fn normal_end() -> Node { node(Channel::Normal,0,vec![],vec![],Exit::Return) }
fn ops(a: &[usize],op: Op) -> Vec<(Op,usize)> { a.iter().map(|&s|(op,s)).collect() }
fn key(a: &[usize]) -> String { a.iter().map(|&s|(b'a'+s as u8) as char).collect() }
fn reverse(a: &[usize],d: &[usize]) -> bool { a.iter().rev().eq(d.iter()) }

fn main() {
    use Channel as C;
    use Event as E;
    use Exit as X;
    use std::io::{self, Write};
    let args: Vec<_> = std::env::args().skip(1).collect();
    let trace = args.len() == 1 && args[0] == "--trace";
    assert!(args.is_empty() || trace);
    let mut out = io::BufWriter::new(io::stdout().lock());
    let orders = [[0,1,2],[0,2,1],[1,0,2],[1,2,0],[2,0,1],[2,1,0]];
    let mut cases = 0;
    let mut positive = 0;
    let mut check = |g: Vec<Node>, expected: bool, id: String| {
        let actual = verify(&g);
        assert_eq!(actual,expected,"{id}");
        cases += 1;
        positive += usize::from(actual);
        if trace { writeln!(out,"{}\t{}",id,u8::from(actual)).expect("write trace"); }
    };
    for (ch,emit,handle,name) in [(C::Throw,E::Throw,E::HandleThrow,"THROW"),(C::Raise,E::Raise,E::HandleRaise,"RAISE")] {
        for a in &orders { for d in &orders { for split in 0..=3 { for t in [1,2,3,0] { for h in [1,2,3,0] {
            check(vec![
                node(C::Normal,0,ops(a,Op::Acquire),vec![edge(1,emit,t)],X::None),
                node(ch,t,ops(&d[..split],Op::Consume),vec![edge(2,E::Keep,0)],X::None),
                node(ch,t,ops(&d[split..],Op::Consume),vec![edge(3,handle,h)],X::None),normal_end()],
                known(t)&&t==h&&reverse(a,d),format!("E\t{name}\t{}\t{}\t{split}\t{t}\t{h}",key(a),key(d)));
        }}}}}
    }
    for a in &orders { for b in &orders { for d in &orders { for t in [1,2] {
        check(vec![
            node(C::Normal,0,vec![],vec![edge(1,E::Keep,0),edge(2,E::Keep,0)],X::None),
            node(C::Normal,0,ops(a,Op::Acquire),vec![edge(3,E::Throw,t)],X::None),
            node(C::Normal,0,ops(b,Op::Acquire),vec![edge(3,E::Throw,t)],X::None),
            node(C::Throw,t,ops(d,Op::Consume),vec![edge(4,E::HandleThrow,t)],X::None),normal_end()],
            a==b&&reverse(a,d),format!("J\t{}\t{}\t{}\t{t}",key(a),key(b),key(d)));
    }}}}
    for (ch,event,end,name) in [(C::Panic,E::Panic,X::Panicked,"PANIC"),(C::Cancel,E::Cancel,X::Cancelled,"CANCEL")] {
        for a in &orders { for d in &orders {
            check(vec![node(C::Normal,0,ops(a,Op::Acquire),vec![edge(1,event,0)],X::None),
                node(ch,0,ops(d,Op::Consume),vec![],end)],reverse(a,d),format!("T\t{name}\t{}\t{}",key(a),key(d)));
        }}
    }
    assert_eq!((cases,positive),(5112,120));
    assert!(verify(&[node(C::Normal,0,vec![],vec![edge(0,E::Keep,0),edge(1,E::Keep,0)],X::None),normal_end()]));
    assert!(!verify(&[node(C::Normal,0,vec![],vec![edge(1,E::Throw,1)],X::None),node(C::Throw,1,vec![],vec![edge(1,E::Keep,0),edge(2,E::HandleThrow,1)],X::None),normal_end()]));
    assert!(!verify(&[node(C::Normal,0,vec![],vec![edge(1,E::Raise,1)],X::None),node(C::Raise,1,vec![],vec![],X::Return)]));
    assert!(!verify(&[node(C::Normal,0,vec![],vec![edge(1,E::Keep,0),edge(1,E::Keep,0)],X::None),normal_end()]));
    assert!(!verify(&[node(C::Normal,0,vec![],vec![edge(1,E::Keep,0)],X::None)]));
    assert!(!verify(&[normal_end(),normal_end()]));
    assert!(!verify(&[node(C::Normal,0,vec![(Op::Acquire,0)],vec![],X::Return)]));
    assert!(!verify(&[node(C::Normal,0,vec![(Op::Use,0)],vec![],X::Return)]));
    assert!(!verify(&[node(C::Normal,0,vec![(Op::Acquire,256)],vec![],X::Return)]));
    assert!(!verify(&[node(C::Normal,0,vec![],vec![edge(1,E::Throw,1)],X::None),node(C::Throw,1,vec![],vec![edge(2,E::Keep,0)],X::None),node(C::Throw,2,vec![],vec![edge(3,E::HandleThrow,2)],X::None),normal_end()]));
    if !trace { writeln!(out,"CBC_RUST_UNIFIED_PASS cases={cases} positive={positive} negative={} controls=10",cases-positive).expect("write summary"); }
    out.flush().expect("flush output");
}
