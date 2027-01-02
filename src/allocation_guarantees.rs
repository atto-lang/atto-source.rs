//! Conservative, actual typed-IR allocation/copy proof for closed scalar modules.
//! No annotations are discarded by an alternate lowering path.
use crate::{ast::{Type, BinOp}, check::{TExpr, TStmt, TE}, lexer::{Tok, Token}, Diagnostic, Pos};

fn marker(t: &Tok) -> Option<&'static str> {
    match t {
        Tok::Ident(s) if s == "noalloc" => Some("E_NOALLOC"),
        Tok::Ident(s) if s == "nocopy" => Some("E_NOCOPY"),
        _ => None,
    }
}
pub(crate) fn present(t: &[Token]) -> bool {
    t.windows(2).any(|w| w[0].tok == Tok::At && marker(&w[1].tok).is_some())
}
fn scalar(t: Type) -> bool { matches!(t, Type::Int | Type::Bool) }
// Collect direct calls while checking the same closed scalar IR grammar.
fn expr(e: &TE, count: usize, calls: &mut Vec<usize>) -> bool {
    // Iterative traversal keeps proof stack use independent of the admitted
    // expression depth (#686). Compiler workspace is not guest storage.
    let mut pending = vec![e];
    while let Some(e) = pending.pop() {
        if !scalar(e.ty) { return false; }
        match &e.e {
            TExpr::I64(_) | TExpr::Bool(_) | TExpr::Local(_) => {}
            // Add/sub/mul/neg lower through the memoryless checked scalar
            // helpers (local integer ops, panic_code global, trap). Division
            // and every other helper remain denied.
            TExpr::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul |
                BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::LShr |
                BinOp::AShr | BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt |
                BinOp::Ge | BinOp::And | BinOp::Or, a, b) => pending.extend([&**b, &**a]),
            TExpr::Not(a) | TExpr::Neg(a) => pending.push(a),
            TExpr::Ternary(c, a, b) => pending.extend([&**b, &**a, &**c]),
            TExpr::Call(target, args) => {
                let target = *target as usize;
                if target >= count { return false; }
                calls.push(target);
                pending.extend(args);
            }
            _ => return false,
        }
    }
    true
}

fn block(body: &[TStmt], count: usize, calls: &mut Vec<usize>, slots: usize) -> bool {
    body.iter().all(|s| match s {
        TStmt::Set(slot, value) => (*slot as usize) < slots && expr(value, count, calls),
        TStmt::Return(Some(value)) => expr(value, count, calls),
        TStmt::If(arms, fallback) => arms.iter().all(|(condition, body)|
            condition.ty == Type::Bool && expr(condition, count, calls)
            && block(body, count, calls, slots))
            && fallback.as_ref().is_none_or(|body| block(body, count, calls, slots)),
        TStmt::Block(body) => block(body, count, calls, slots),
        TStmt::Unreachable | TStmt::Panic(_) => true,
        _ => false,
    })
}

// Worklist certificate: a locally eligible leaf has rank 1. Every other
// admitted function has rank 1 + max(callee ranks). Zero means unproved.
// Each direct edge is consumed once (parallel edges are also counted).
// This is call nesting, not target frame bytes or local-loop termination.
fn call_ranks(graph: &[Vec<usize>], eligible: &[bool]) -> Option<Vec<usize>> {
    let n = graph.len();
    if eligible.len() != n { return None; }
    let mut pending: Vec<usize> = graph.iter().map(Vec::len).collect();
    let mut parents = vec![Vec::<usize>::new(); n];
    let mut ranks = vec![0usize; n];
    let mut maximum = vec![0usize; n];
    let mut ready = std::collections::VecDeque::new();
    for (i, edges) in graph.iter().enumerate() {
        for &callee in edges {
            parents.get_mut(callee)?.push(i);
        }
        if eligible[i] && pending[i] == 0 {
            ranks[i] = 1;
            ready.push_back(i);
        }
    }
    while let Some(child) = ready.pop_front() {
        for &parent in &parents[child] {
            pending[parent] = pending[parent].checked_sub(1)?;
            maximum[parent] = maximum[parent].max(ranks[child]);
            if eligible[parent] && pending[parent] == 0 {
                ranks[parent] = maximum[parent].checked_add(1)?;
                ready.push_back(parent);
            }
        }
    }
    Some(ranks)
}

pub(crate) fn compile(tokens: Vec<Token>) -> Result<Vec<u8>, Diagnostic> {
    let mut plain = Vec::with_capacity(tokens.len());
    let mut i = 0;
    let mut depth = 0usize;
    let mut obligations = Vec::new();
    while i < tokens.len() {
        if tokens[i].tok == Tok::At {
            let pos = tokens[i].pos;
            if depth != 0 || !plain.last().is_none_or(|t: &Token| t.tok == Tok::RBrace) {
                return Err(Diagnostic::new(pos, "E_ANNOTATION", "guarantee must precede a top-level brace callable"));
            }
            let mut seen = [false; 2];
            while tokens.get(i).is_some_and(|t| t.tok == Tok::At) {
                let code = tokens.get(i+1).and_then(|t| marker(&t.tok))
                    .ok_or_else(|| Diagnostic::new(pos, "E_ANNOTATION", "unsupported annotation in guarantee profile"))?;
                let index = usize::from(code == "E_NOCOPY");
                if seen[index] { return Err(Diagnostic::new(pos, "E_ANNOTATION", "duplicate guarantee")); }
                seen[index] = true;
                obligations.push((pos, code));
                i += 2;
            }
            let mut j = i;
            let is = |n, s: &str| matches!(tokens.get(n), Some(Token {tok: Tok::Ident(w), ..}) if w == s);
            if is(j, "pub") { j += 1; }
            if is(j, "define") { j += 1; if is(j, "pub") { j += 1; } }
            if !is(j, "fnc") && !crate::parser::Parser::return_first_header_tokens(
                tokens.get(j..).unwrap_or_default()) {
                return Err(Diagnostic::new(pos, "E_ANNOTATION", "guarantees require a named callable"));
            }
            continue;
        }
        match tokens[i].tok {
            Tok::LBrace => depth += 1,
            Tok::RBrace => depth = depth.saturating_sub(1),
            _ => {}
        }
        plain.push(tokens[i].clone());
        i += 1;
    }
    let (pos, code) = obligations.first().copied().unwrap_or((Pos {line:1,col:1}, "E_NOALLOC"));
    let deny = || Diagnostic::new(pos, code, "cannot prove all reachable allocation/copy effects in closed scalar profile");
    let program = crate::parser::Parser::new(plain).parse_program()?;
    let typed = crate::check::check(&program)?;
    // Deliberately prove the entire module in v1, stronger than callable scope.
    // Deny every helper, host import, object, string, continuation or unwind ABI.
    if typed.heap || typed.strings || typed.guest_eh || typed.raise_tag || typed.catch_depth ||
       !typed.imports.is_empty() || !typed.data.is_empty() || !typed.globals.is_empty() ||
       !typed.actors.is_empty() || !typed.generators.is_empty() || !typed.tasks.is_empty() || typed.task_main { return Err(deny()); }
    // Preserve the existing conservative whole-module guarantee scope.
    // Inspect each body once; then certify its direct-call dependencies.
    let count = typed.funcs.len();
    let mut graph = Vec::with_capacity(count);
    let mut eligible = Vec::with_capacity(count);
    for func in &typed.funcs {
        let mut calls = Vec::new();
        let local = scalar(func.ret) && func.params.iter().copied().all(scalar)
            && func.locals.iter().copied().all(scalar)
            && block(&func.body, count, &mut calls, func.params.len() + func.locals.len());
        eligible.push(local);
        graph.push(calls);
    }
    let ranks = call_ranks(&graph, &eligible).ok_or_else(deny)?;
    if ranks.contains(&0) { return Err(deny()); }
    crate::actor_stack_bound::verify(&typed)?;
    let bytes = crate::wasm::emit(&typed);
    if bytes.len() > crate::wasm::MAX_OUTPUT {
        return Err(Diagnostic::new(pos, "E_OUTPUT_LIMIT", "generated module exceeds 1 MiB"));
    }
    if !memoryless_sections(&bytes) {
        return Err(Diagnostic::new(pos, code, "emitted scalar module violates memoryless guarantee envelope"));
    }
    Ok(bytes)
}

// Defense in depth: require the actual emitted binary to have no imports,
// linear memory, tables, element/data segments, start function or tags.
// This is NOT a general Wasm verifier or an independent all-path proof.
fn memoryless_sections(bytes: &[u8]) -> bool {
    if !bytes.starts_with(b"\0asm\x01\0\0\0") { return false; }
    let mut i = 8usize;
    let mut seen = [false; 13];
    let mut previous = 0u8;
    while i < bytes.len() {
        let id = bytes[i]; i += 1;
        // The closed scalar emitter needs only these core sections.
        if !matches!(id, 0 | 1 | 3 | 6 | 7 | 10) { return false; }
        if id != 0 {
            if id <= previous || seen[id as usize] { return false; }
            previous = id;
            seen[id as usize] = true;
        }
        let mut size = 0u32;
        let mut complete = false;
        for shift in (0..35).step_by(7) {
            let Some(&b) = bytes.get(i) else { return false; };
            i += 1;
            if shift == 28 && b > 0x0f { return false; }
            size |= u32::from(b & 0x7f) << shift;
            if b & 0x80 == 0 { complete = true; break; }
        }
        if !complete { return false; }
        let Some(end) = i.checked_add(size as usize) else { return false; };
        if end > bytes.len() { return false; }
        i = end;
    }
    seen[1] && seen[3] && seen[7] && seen[10]
}

#[cfg(test)]
mod tests {
    use super::{call_ranks, memoryless_sections};
    #[test]
    fn call_rank_worklist_matches_legacy_fixed_point() {
        let mut checks = 0;
        let mut accepted = 0;
        for edges in 0u16..512 {
            let graph: Vec<Vec<usize>> = (0..3).map(|i|
                (0..3).filter(|&j| edges & (1 << (i * 3 + j)) != 0).collect()).collect();
            for mask in 0u8..8 {
                let eligible: Vec<bool> = (0..3).map(|i| mask & (1 << i) != 0).collect();
                let mut old = [false; 3];
                for _ in 0..3 {
                    for i in 0..3 {
                        if eligible[i] && graph[i].iter().all(|&j| old[j]) { old[i] = true; }
                    }
                }
                fn oracle(g: &[Vec<usize>], e: &[bool], i: usize, path: u8) -> usize {
                    if !e[i] || path & (1 << i) != 0 { return 0; }
                    let mut rank = 1;
                    for &j in &g[i] {
                        let child = oracle(g, e, j, path | (1 << i));
                        if child == 0 { return 0; }
                        rank = rank.max(child + 1);
                    }
                    rank
                }
                let ranks = call_ranks(&graph, &eligible).unwrap();
                for i in 0..3 {
                    assert_eq!(ranks[i], oracle(&graph, &eligible, i, 0));
                    assert_eq!(ranks[i] > 0, old[i]);
                    checks += 1;
                    accepted += usize::from(old[i]);
                }
            }
        }
        assert_eq!((checks, accepted), (12_288, 879));
    }
    #[test]
    fn rank_worklist_handles_deep_chain_parallel_edges_and_invalid_indices() {
        let n = 100_000;
        let graph: Vec<Vec<usize>> = (0..n).map(|i|
            if i + 1 < n { vec![i + 1, i + 1] } else { vec![] }).collect();
        let ranks = call_ranks(&graph, &vec![true; n]).unwrap();
        assert_eq!(ranks[0], n);
        assert_eq!(ranks[n-1], 1);
        assert!(call_ranks(&[vec![1]], &[true]).is_none());
        assert!(call_ranks(&[vec![]], &[]).is_none());
        assert_eq!(call_ranks(&[vec![0], vec![]], &[true, true]), Some(vec![0, 1]));
    }

    #[test]
    fn rank_queue_matches_synchronous_fixed_point() {
        use super::call_ranks;
        let mut checks = 0;
        let mut certified = 0;
        for edges in 0u16..512 {
            let graph: Vec<Vec<usize>> = (0..3)
                .map(|i| (0..3).filter(|&j| edges & (1 << (i * 3 + j)) != 0).collect())
                .collect();
            for mask in 0u8..8 {
                let eligible: Vec<bool> = (0..3).map(|i| mask & (1 << i) != 0).collect();
                let mut expected = vec![0; 3];
                for round in 1..=3 {
                    let mut next = expected.clone();
                    for i in 0..3 {
                        if expected[i] == 0 && eligible[i]
                            && graph[i].iter().all(|&j| expected[j] != 0) {
                            next[i] = round;
                        }
                    }
                    expected = next;
                }
                let actual = call_ranks(&graph, &eligible).unwrap();
                assert_eq!(actual, expected, "edges={edges} mask={mask}");
                checks += 3;
                certified += actual.iter().filter(|&&r| r != 0).count();
            }
        }
        assert_eq!((checks, certified), (12_288, 879));
        assert!(call_ranks(&[vec![1]], &[true]).is_none());
        let size = 100_000;
        let graph: Vec<Vec<usize>> = (0..size)
            .map(|i| if i == 0 { vec![] } else { vec![i - 1] })
            .collect();
        let ranks = call_ranks(&graph, &vec![true; size]).unwrap();
        assert_eq!(ranks[size - 1], size);
    }

    #[test]
    fn signed_literals_and_checked_negation_are_memoryless() {
        let signed = crate::compile("@noalloc\n@nocopy\npub fnc main():int { return -130; }").unwrap();
        assert!(memoryless_sections(&signed));
        let minimum = crate::compile("@noalloc\npub fnc main():int { return -9223372036854775808; }").unwrap();
        assert!(memoryless_sections(&minimum));
        // Checked negation traps through a memoryless helper (#686).
        for source in [
            "@noalloc\nfnc f(int x):int { return -x; } pub fnc main():int { return f(1); }",
            "@noalloc\npub fnc main():int { return -(-9223372036854775808); }",
        ] {
            assert!(memoryless_sections(&crate::compile(source).unwrap()), "{source}");
        }
        assert!(crate::compile("@noalloc\nfnc f(int x):int { return Integer.div_trunc(x, 2); } pub fnc main():int { return f(1); }").is_err());
    }
    #[test]
    fn rejects_forbidden_sections_and_truncation() {
        let actual = crate::compile("@noalloc\n@nocopy\npub fnc main():int { return 42; }").unwrap();
        assert!(memoryless_sections(&actual));
        for id in [2, 4, 5, 8, 9, 11, 12, 13] {
            let mut altered = actual.clone();
            altered.extend([id, 0]);
            assert!(!memoryless_sections(&altered), "forbidden section {id}");
        }
        for suffix in [&[0, 0x80][..], &[0, 0xff, 0xff, 0xff, 0xff, 0x10][..], &[0, 10, 1][..]] {
            let mut altered = actual.clone(); altered.extend(suffix);
            assert!(!memoryless_sections(&altered));
        }
    }
}
