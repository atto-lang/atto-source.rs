//! Fail-closed static bound for synchronous actor call chains in the browser
//! compiler. This is AOT admission, NOT resumable actor-owned frame lowering.
//! The generator runtime has a separate bounded continuation-frame ABI.
use crate::check::{TExpr, TFunc, TProgram, TStmt, TE};
use crate::diag::{Diagnostic, Pos};

/// Conservative bound on statically nested source calls reachable from an
/// actor receive function. A recursion cycle is never admitted by this profile.
pub const MAX_ACTOR_STATIC_CALL_DEPTH: usize = 64;

enum Work<'a> { Stmt(&'a TStmt), Expr(&'a TE) }

fn direct_calls(work: Vec<Work<'_>>) -> Vec<usize> { inspect(work, &mut |_| {}) }

/// The direct calls of `work`. `seen` gets every statement and expression in it.
fn inspect<'a>(mut work: Vec<Work<'a>>, seen: &mut dyn FnMut(&Work<'a>)) -> Vec<usize> {
    let mut calls = Vec::new();
    while let Some(item) = work.pop() {
        seen(&item);
        match item {
            Work::Stmt(stmt) => match stmt {
                TStmt::Set(_, v) | TStmt::GlobalSet(_, v) | TStmt::Expr(v) |
                TStmt::StateRegister(v) => work.push(Work::Expr(v)),
                TStmt::Throw(v) | TStmt::Raise(v) =>
                    work.push(Work::Expr(v.as_expr())),
                TStmt::FieldSet { obj, value, .. } |
                TStmt::StateFieldWrite { obj, value, .. } |
                TStmt::CollectionStore { array: obj, value, .. } => {
                    work.push(Work::Expr(obj)); work.push(Work::Expr(value));
                }
                TStmt::Return(v) => if let Some(v) = v { work.push(Work::Expr(v)); },
                TStmt::Suspend { op, .. } =>
                    work.extend(crate::check::suspend_operands(op).into_iter().map(Work::Expr)),
                TStmt::Try { body, catch, finally, .. } => {
                    work.extend(body.iter().map(Work::Stmt));
                    if let Some(catch) = catch { work.extend(catch.iter().map(Work::Stmt)); }
                    if let Some(finally) = finally { work.extend(finally.iter().map(Work::Stmt)); }
                }
                TStmt::Defer { args, body, .. } | TStmt::Recover { args, body, .. } => {
                    work.extend(args.iter().map(|(_, v)| Work::Expr(v)));
                    work.extend(body.iter().map(Work::Stmt));
                }
                TStmt::StateCriticalWrite(body) => work.extend(body.iter().map(Work::Stmt)),
                TStmt::ForIn { source, body, .. } => {
                    work.push(Work::Expr(source));
                    work.extend(body.iter().map(Work::Stmt));
                }
                TStmt::If(arms, otherwise) => {
                    for (condition, body) in arms {
                        work.push(Work::Expr(condition));
                        work.extend(body.iter().map(Work::Stmt));
                    }
                    if let Some(body) = otherwise { work.extend(body.iter().map(Work::Stmt)); }
                }
                TStmt::Loop { cond, body, update } => {
                    if let Some(v) = cond { work.push(Work::Expr(v)); }
                    work.extend(body.iter().map(Work::Stmt));
                    work.extend(update.iter().map(Work::Stmt));
                }
                TStmt::Block(body) => work.extend(body.iter().map(Work::Stmt)),
                TStmt::Break | TStmt::Continue | TStmt::Unreachable | TStmt::Panic(_) |
                TStmt::RecoverNext | TStmt::UnwindFrame { .. } => {}
            },
            Work::Expr(expr) => match &expr.e {
                TExpr::Call(idx, args) => {
                    calls.push(*idx as usize);
                    work.extend(args.iter().map(Work::Expr));
                }
                TExpr::LayoutCell { obj, store, .. } => {
                    work.push(Work::Expr(obj));
                    if let Some(v) = store { work.push(Work::Expr(v)); }
                }
                TExpr::ArrayCell { store, .. } => {
                    if let Some(v) = store { work.push(Work::Expr(v)); }
                }
                TExpr::ArrayStorage { cells: v, .. } |
                TExpr::ErrorNew { message: v, .. } |
                TExpr::RefinementCheck(v, ..) |
                TExpr::IntToFloat(v) | TExpr::FNeg(v) | TExpr::Neg(v) |
                TExpr::Not(v) | TExpr::AdtPayload(v) | TExpr::DataField(v, _) | TExpr::FieldGet { obj: v, .. } |
                TExpr::StateFieldRead { obj: v, .. } |
                TExpr::CollectionLoad { array: v, .. } |
                TExpr::AdtIs { obj: v, .. } | TExpr::AdtPropagate { source: v, .. } |
                TExpr::AdtExpect { source: v, .. } |
                TExpr::Print { value: v, .. } | TExpr::PrintStrVal { value: v, .. } |
                TExpr::PrintObj { obj: v, .. } => {
                    work.push(Work::Expr(v));
                }
                TExpr::Bin(_, a, b) | TExpr::Builtin(_, a, b) => {
                    work.push(Work::Expr(a)); work.push(Work::Expr(b));
                }
                TExpr::Trap { value, ok, err, .. } => {
                    work.push(Work::Expr(value)); work.push(Work::Expr(ok));
                    work.push(Work::Expr(err));
                }
                TExpr::Sequence(steps, tail) => {
                    work.push(Work::Expr(tail));
                    work.extend(steps.iter().map(Work::Stmt));
                }
                TExpr::Ternary(a, b, c) => {
                    work.push(Work::Expr(a)); work.push(Work::Expr(b));
                    work.push(Work::Expr(c));
                }
                TExpr::Str(_, v, other) => {
                    work.push(Work::Expr(v));
                    if let Some(other) = other { work.push(Work::Expr(other)); }
                }
                TExpr::Send { target, value } => {
                    work.push(Work::Expr(target)); work.push(Work::Expr(value));
                }
                TExpr::DataNew { values, .. } => for (_, v) in values { work.push(Work::Expr(v)); },
                TExpr::AdtNew { payload, .. } => {
                    if let Some(v) = payload { work.push(Work::Expr(v)); }
                }
                TExpr::I64(_) | TExpr::F64(_) | TExpr::Bool(_) | TExpr::StrConst(..) |
                TExpr::Local(_) | TExpr::PrintStr { .. } | TExpr::EnumVal(_) |
                TExpr::ErrorHandle(_) | TExpr::ErrorMessage(_) | TExpr::ErrorSameIdentity(..) |
                TExpr::GlobalGet(_) | TExpr::Alloc(_) | TExpr::CollectionAlloc(_) |
                TExpr::Spawn(_) | TExpr::RemoteActor(_) | TExpr::TraceSpanBegin { .. } | TExpr::TraceSpanEnd { .. } => {}
            }
        }
    }
    calls.sort_unstable();
    calls.dedup();
    calls
}

/// What a statement or expression does that a function may not do for an actor.
///
/// A panic in an actor runs no cleanup, and state containers would outlive the
/// memory of the turn. An error matters only where it leaves the function that
/// the actor calls, so `check::escaping_errors` decides that.
fn effect(item: &Work<'_>) -> Option<&'static str> {
    match item {
        Work::Stmt(stmt) => match stmt {
            TStmt::Defer { .. } | TStmt::Recover { .. } | TStmt::RecoverNext
            | TStmt::Try { finally: Some(_), .. } => Some("has cleanup to run"),
            TStmt::Suspend { .. } => Some("can wait"),
            TStmt::ForIn { .. } => Some("reads from a generator"),
            TStmt::StateRegister(_) | TStmt::StateFieldWrite { .. } | TStmt::StateCriticalWrite(_) =>
                Some("uses a class with guarded state"),
            TStmt::Throw(_) | TStmt::Raise(_) | TStmt::Try { finally: None, .. } | TStmt::UnwindFrame { .. }
            | TStmt::Set(..) | TStmt::CollectionStore { .. } | TStmt::FieldSet { .. } | TStmt::GlobalSet(..)
            | TStmt::Expr(_) | TStmt::Return(_) | TStmt::If(..) | TStmt::Loop { .. } | TStmt::Break
            | TStmt::Continue | TStmt::Block(_) | TStmt::Panic(_) | TStmt::Unreachable => None,
        },
        Work::Expr(expr) => match &expr.e {
            TExpr::Spawn(_) => Some("starts an actor"),
            TExpr::Send { .. } | TExpr::RemoteActor(_) => Some("sends to an actor"),
            TExpr::StateFieldRead { .. } => Some("uses a class with guarded state"),
            TExpr::TraceSpanBegin { .. } | TExpr::TraceSpanEnd { .. } => Some("writes a trace"),
            TExpr::Trap { .. } | TExpr::ErrorNew { .. } | TExpr::ErrorHandle(_) | TExpr::ErrorMessage(_)
            | TExpr::ErrorSameIdentity(..)
            | TExpr::I64(_) | TExpr::RefinementCheck(..) | TExpr::F64(_) | TExpr::Bool(_) | TExpr::StrConst(..)
            | TExpr::IntToFloat(_) | TExpr::FNeg(_) | TExpr::Str(..) | TExpr::PrintStrVal { .. } | TExpr::Local(_)
            | TExpr::Neg(_) | TExpr::Not(_) | TExpr::Bin(..) | TExpr::Sequence(..) | TExpr::Ternary(..)
            | TExpr::Call(..) | TExpr::Builtin(..) | TExpr::Print { .. } | TExpr::PrintStr { .. }
            | TExpr::EnumVal(_) | TExpr::DataNew { .. } | TExpr::DataField(..) | TExpr::AdtNew { .. } | TExpr::AdtIs { .. } | TExpr::AdtPayload(_)
            | TExpr::AdtExpect { .. } | TExpr::AdtPropagate { .. } | TExpr::CollectionLoad { .. }
            | TExpr::LayoutCell { .. } | TExpr::CollectionAlloc(_) | TExpr::ArrayCell { .. }
            | TExpr::ArrayStorage { .. } | TExpr::FieldGet { .. } | TExpr::GlobalGet(_) | TExpr::Alloc(_)
            | TExpr::PrintObj { .. } => None,
        },
    }
}

/// Why an actor may not call function `root`, if something that `root` reaches
/// says so. `resumes` tells which functions are lowered apart
/// from `funcs`, so that their bodies here do not show what they do.
pub(crate) fn call_effect(funcs: &[TFunc], resumes: impl Fn(usize) -> bool, root: usize) -> Option<&'static str> {
    let (mut open, mut seen) = (vec![root], std::collections::BTreeSet::from([root]));
    while let Some(at) = open.pop() {
        if resumes(at) { return Some("can wait"); }
        let Some(func) = funcs.get(at) else { return Some("has no known body") };
        let mut found = None;
        let calls = inspect(func.body.iter().map(Work::Stmt).collect(), &mut |item| found = found.or_else(|| effect(item)));
        if found.is_some() { return found; }
        open.extend(calls.into_iter().filter(|callee| seen.insert(*callee)));
    }
    None
}

// Reuse the exhaustive typed call inventory for scalar resource certificates.
pub(crate) fn function_direct_calls(body: &[TStmt]) -> Vec<usize> {
    direct_calls(body.iter().map(Work::Stmt).collect())
}

fn reject(code: &'static str, detail: impl Into<String>) -> Diagnostic {
    // Typed IR currently has no call-site span; future MIR must retain one.
    Diagnostic::new(Pos { line: 1, col: 1 }, code, detail)
}

fn bound_root(actor_name: &str, root: usize, graph: &[Vec<usize>], state: &mut [u8], depth: &mut [usize]) -> Result<usize, Diagnostic> {
    if root >= graph.len() {
        return Err(reject("E_ACTOR_STACK_CALL", "actor handler outside typed function table"));
    }
    // Completed nodes have a verified longest suffix independent of the root.
    // Reuse them across actor entries instead of rescanning the whole graph.
    if state[root] == 2 { return Ok(depth[root]); }
    let mut traversal = vec![(root, 0usize)];
    state[root] = 1;
    while let Some(&(function, next)) = traversal.last() {
        if next == graph[function].len() {
            depth[function] = 1 + graph[function].iter().map(|&i| depth[i]).max().unwrap_or(0);
            state[function] = 2;
            traversal.pop();
            continue;
        }
        traversal.last_mut().unwrap().1 += 1;
        let callee = graph[function][next];
        if callee >= graph.len() {
            return Err(reject("E_ACTOR_STACK_CALL", "invalid typed call index"));
        }
        match state[callee] {
            1 => return Err(reject("E_ACTOR_STACK_RECURSION",
                format!("actor {} reaches a recursive synchronous call cycle", actor_name))),
            0 => {
                // The direct DFS path is already beyond the AOT profile limit;
                // fail immediately instead of growing the compiler stack.
                if traversal.len() >= MAX_ACTOR_STATIC_CALL_DEPTH {
                    return Err(reject("E_ACTOR_STACK_DEPTH",
                        format!("actor {} exceeds {} source call frames", actor_name,
                                MAX_ACTOR_STATIC_CALL_DEPTH)));
                }
                state[callee] = 1;
                traversal.push((callee, 0));
            }
            _ => {}
        }
    }
    if depth[root] > MAX_ACTOR_STATIC_CALL_DEPTH {
        return Err(reject("E_ACTOR_STACK_DEPTH",
            format!("actor {} exceeds {} source call frames", actor_name,
                    MAX_ACTOR_STATIC_CALL_DEPTH)));
    }
    Ok(depth[root])
}

/// Called after typing but before emitting any guest Wasm bytes.
pub fn verify(program: &TProgram) -> Result<(), Diagnostic> {
    if program.actors.is_empty() { return Ok(()); }
    let graph: Vec<_> = program.funcs.iter()
        .map(|f| function_direct_calls(&f.body)).collect();
    let mut state = vec![0u8; graph.len()]; // 0 unseen, 1 active, 2 complete
    let mut depth = vec![0usize; graph.len()];
    for actor in &program.actors {
        if let Some(root) = actor.receive {
            bound_root(&actor.name, root as usize, &graph, &mut state, &mut depth)?;
        }
        if !actor.inits.is_empty() {
            // A synthesized initializer consumes one frame, but it is not a
            // typed function. Never append it to the real index namespace:
            // a forged typed index must not alias an initializer entry.
            for callee in direct_calls(actor.inits.iter()
                .map(|(_, value)| Work::Expr(value)).collect()) {
                let suffix = bound_root(&actor.name, callee, &graph, &mut state, &mut depth)?;
                if suffix >= MAX_ACTOR_STATIC_CALL_DEPTH {
                    return Err(reject("E_ACTOR_STACK_DEPTH",
                        format!("actor {} initializer exceeds {} source call frames",
                            actor.name, MAX_ACTOR_STATIC_CALL_DEPTH)));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::TActor;
    use crate::ast::Type;
    fn call(idx: u32) -> TStmt {
        TStmt::Expr(TE { e: TExpr::Call(idx, vec![]), ty: Type::Void })
    }
    fn function(body: Vec<TStmt>) -> TFunc {
        TFunc { name: "f".into(), params: vec![], ret: Type::Void,
                locals: vec![], body }
    }
    fn program(bodies: Vec<Vec<TStmt>>, root: u32) -> TProgram {
        TProgram {
            tasks: vec![], task_main: false,
            funcs: bodies.into_iter().map(function).collect(),
            generators: vec![], main: 0, imports: vec![], data: vec![],
            heap: false, globals: vec![], state_records: Default::default(), strings: false, guest_eh: false,
            raise_tag: false, catch_depth: false, arith_errors: None,
            actors: vec![TActor { name: "Worker".into(), kind: crate::ast::ActorKind::Default,
                                 payload: Type::Int, payload_values: None, inits: vec![], init_locals: vec![], state: vec![],
                                 receive: Some(root) }],
        }
    }
    #[test]
    fn exhaustive_small_actor_call_graph_matches_root_path_oracle() {
        fn rank(edges: u16, node: usize, path: u8) -> Option<usize> {
            let bit = 1u8 << node;
            if path & bit != 0 {
                return None;
            }
            let mut maximum = 0;
            for callee in 0..3 {
                if edges & (1 << (node * 3 + callee)) != 0 {
                    maximum = maximum.max(rank(edges, callee, path | bit)?);
                }
            }
            Some(maximum + 1)
        }

        let mut accepted = 0;
        let mut rejected = 0;
        for edges in 0u16..512 {
            let bodies: Vec<Vec<TStmt>> = (0..3)
                .map(|node| {
                    (0..3)
                        .filter(|&callee| edges & (1 << (node * 3 + callee)) != 0)
                        .map(|callee| call(callee as u32))
                        .collect()
                })
                .collect();
            for root in 0..3 {
                let p = program(bodies.clone(), root as u32);
                let expected = rank(edges, root, 0);
                let actual = verify(&p);
                assert_eq!(actual.is_ok(), expected.is_some(), "edges={edges} root={root}");
                if expected.is_some() {
                    accepted += 1;
                } else {
                    rejected += 1;
                    assert_eq!(actual.unwrap_err().code, "E_ACTOR_STACK_RECURSION");
                }
            }
        }
        assert_eq!((accepted, rejected), (255, 1281));
    }

    #[test] fn accepts_finite_calls() {
        let p = program(vec![vec![call(1)], vec![call(2)], vec![]], 0);
        assert!(verify(&p).is_ok());
    }
    #[test] fn rejects_direct_recursion() {
        let p = program(vec![vec![call(0)]], 0);
        assert!(verify(&p).is_err());
    }
    #[test] fn rejects_indirect_recursion() {
        let p = program(vec![vec![call(1)], vec![call(0)]], 0);
        assert!(verify(&p).is_err());
    }
    #[test] fn accepts_exact_frame_limit() {
        let mut bodies = vec![vec![]; MAX_ACTOR_STATIC_CALL_DEPTH];
        for (i, body) in bodies.iter_mut().enumerate().take(MAX_ACTOR_STATIC_CALL_DEPTH - 1) {
            body.push(call((i + 1) as u32));
        }
        assert!(verify(&program(bodies, 0)).is_ok());
    }
    #[test] fn shared_tail_cannot_hide_overdepth_path() {
        // Visit the long tail directly first, then via one extra helper.
        // The cached tail depth must still be counted in the second path.
        let mut bodies = vec![vec![]; MAX_ACTOR_STATIC_CALL_DEPTH + 1];
        bodies[0] = vec![call(1), call(MAX_ACTOR_STATIC_CALL_DEPTH as u32)];
        for (i, body) in bodies.iter_mut().enumerate().take(MAX_ACTOR_STATIC_CALL_DEPTH - 1).skip(1) {
            body.push(call((i + 1) as u32));
        }
        bodies[MAX_ACTOR_STATIC_CALL_DEPTH].push(call(1));
        assert!(verify(&program(bodies, 0)).is_err());
    }
    #[test]
    fn shared_leaf_first_counts_exact_longest_path() {
        for frames in [MAX_ACTOR_STATIC_CALL_DEPTH, MAX_ACTOR_STATIC_CALL_DEPTH + 1] {
            let mut bodies = vec![vec![]; frames];
            // Visit the shared leaf before the long chain. The final edge
            // in the chain reaches a completed node, not a new DFS frame.
            bodies[0] = vec![call(1), call(2)];
            for (i, body) in bodies.iter_mut().enumerate().take(frames - 1).skip(2) {
                body.push(call((i + 1) as u32));
            }
            bodies[frames - 1].push(call(1));
            let result = verify(&program(bodies, 0));
            if frames == MAX_ACTOR_STATIC_CALL_DEPTH {
                assert!(result.is_ok());
            } else {
                assert_eq!(result.unwrap_err().code, "E_ACTOR_STACK_DEPTH");
            }
        }
    }

    #[test] fn rejects_deep_acyclic_chains() {
        let mut bodies = vec![vec![]; MAX_ACTOR_STATIC_CALL_DEPTH + 1];
        for (i, body) in bodies.iter_mut().enumerate().take(MAX_ACTOR_STATIC_CALL_DEPTH) {
            body.push(call((i + 1) as u32));
        }
        assert!(verify(&program(bodies, 0)).is_err());
    }
    #[test] fn ignores_unreachable_recursive_helpers() {
        let p = program(vec![vec![], vec![call(1)]], 0);
        assert!(verify(&p).is_ok());
    }
    #[test] fn initializer_only_actor_rejects_recursive_helper() {
        let mut p = program(vec![vec![call(0)]], 0);
        p.actors[0].receive = None;
        p.actors[0].inits.push((0, TE { e: TExpr::Call(0, vec![]), ty: Type::Void }));
        assert!(verify(&p).is_err());
    }
    #[test] fn initializer_charges_its_entry_frame() {
        let mut bodies = vec![vec![]; MAX_ACTOR_STATIC_CALL_DEPTH];
        for (i, body) in bodies.iter_mut().enumerate().take(MAX_ACTOR_STATIC_CALL_DEPTH - 1) {
            body.push(call((i + 1) as u32));
        }
        let mut p = program(bodies, 0);
        p.actors[0].receive = None;
        p.actors[0].inits.push((0, TE { e: TExpr::Call(1, vec![]), ty: Type::Void }));
        assert!(verify(&p).is_ok());
        p.actors[0].inits[0].1.e = TExpr::Call(0, vec![]);
        assert!(verify(&p).is_err());
    }
    #[test] fn refinement_check_cannot_hide_recursive_call() {
        let wrapped = TStmt::Expr(TE {
            e: TExpr::RefinementCheck(Box::new(TE {
                e: TExpr::Call(0, vec![]), ty: Type::Int,
            }), 0, 100, 0),
            ty: Type::Int,
        });
        assert!(verify(&program(vec![vec![wrapped]], 0)).is_err());
    }
    #[test] fn refinement_check_counts_finite_call() {
        let wrapped = TStmt::Expr(TE {
            e: TExpr::RefinementCheck(Box::new(TE {
                e: TExpr::Call(1, vec![]), ty: Type::Int,
            }), 0, 100, 0),
            ty: Type::Int,
        });
        assert!(verify(&program(vec![vec![wrapped], vec![]], 0)).is_ok());
    }
    #[test]
    fn checked_error_message_keeps_call_graph_edges() {
        use crate::check::CheckedErrorOperand;
        let error = CheckedErrorOperand::literal_message(0, 1, 0, 1);
        let TExpr::ErrorNew { handle_tmp, .. } = &error.as_expr().e else {
            panic!("expected fresh Error");
        };
        let with_call = TE {
            e: TExpr::ErrorNew {
                message: Box::new(TE { e: TExpr::Call(0, vec![]), ty: Type::Str }),
                message_tmp: 0,
                handle_tmp: *handle_tmp,
            },
            ty: Type::Error,
        };
        assert_eq!(direct_calls(vec![Work::Expr(&with_call)]), vec![0]);
        let recursive = program(vec![vec![TStmt::Expr(with_call)]], 0);
        assert_eq!(verify(&recursive).unwrap_err().code, "E_ACTOR_STACK_RECURSION");
        let literal_only = program(vec![vec![TStmt::Throw(error.clone()), TStmt::Raise(error)]], 0);
        assert!(verify(&literal_only).is_ok());
    }
    #[test]
    fn cached_receive_suffix_cannot_hide_initializer_overdepth() {
        let mut bodies = vec![vec![]; MAX_ACTOR_STATIC_CALL_DEPTH];
        for (i, body) in bodies.iter_mut().enumerate().take(MAX_ACTOR_STATIC_CALL_DEPTH - 1) {
            body.push(call((i + 1) as u32));
        }
        let mut p = program(bodies, 0);
        let mut other = p.actors[0].clone();
        other.name = "Other".into();
        other.receive = None;
        other.inits.push((0, TE { e: TExpr::Call(0, vec![]), ty: Type::Void }));
        p.actors.push(other);
        assert_eq!(verify(&p).unwrap_err().code, "E_ACTOR_STACK_DEPTH");
        p.actors[1].inits[0].1.e = TExpr::Call(1, vec![]);
        assert!(verify(&p).is_ok());
    }

    #[test]
    fn malformed_typed_index_cannot_alias_synthetic_initializer() {
        let mut p = program(vec![vec![call(1)]], 0);
        p.actors[0].receive = None;
        p.actors[0].inits.push((0, TE { e: TExpr::Call(0, vec![]), ty: Type::Void }));
        assert_eq!(verify(&p).unwrap_err().code, "E_ACTOR_STACK_CALL");
    }

    #[test]
    fn repeated_actor_roots_share_verified_suffixes() {
        let mut p = program(vec![vec![call(1)], vec![]], 0);
        let actor = p.actors[0].clone();
        for i in 0..1024 {
            let mut other = actor.clone();
            other.name = format!("Actor{i}");
            p.actors.push(other);
        }
        assert!(verify(&p).is_ok());
    }

    #[test] fn rejects_bad_typed_indices() {
        let p = program(vec![vec![call(999)]], 0);
        assert!(verify(&p).is_err());
    }
}