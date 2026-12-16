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
fn expr(e: &TE, proven: &[bool]) -> bool {
    scalar(e.ty) && match &e.e {
        TExpr::I64(_) | TExpr::Bool(_) | TExpr::Local(_) => true,
        // Direct scalar opcodes only. Checked arithmetic helpers and
        // additional effectful IR remain outside this proof revision.
        TExpr::Bin(op, a, b) => matches!(op, BinOp::BitAnd | BinOp::BitOr |
            BinOp::BitXor | BinOp::Shl | BinOp::LShr | BinOp::AShr |
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt |
            BinOp::Ge | BinOp::And | BinOp::Or) && expr(a, proven) && expr(b, proven),
        TExpr::Not(a) => expr(a, proven),
        TExpr::Ternary(c, a, b) => expr(c, proven) && expr(a, proven) && expr(b, proven),
        TExpr::Call(target, args) => proven.get(*target as usize) == Some(&true)
            && args.iter().all(|a| expr(a, proven)),
        _ => false,
    }
}
// Checked scalar CFG only. Local scalar stores and branches emit Wasm
// local.set / if / block, not guest storage allocation or aggregate copies.
// Unreachable emits a Wasm trap, never an allocation or host unwind.
// Loops, arbitrary expressions as statements, and all unknown effects remain denied.
fn block(body: &[TStmt], proven: &[bool], slots: usize) -> bool {
    body.iter().all(|s| match s {
        TStmt::Set(slot, value) => (*slot as usize) < slots && expr(value, proven),
        TStmt::Return(Some(value)) => expr(value, proven),
        TStmt::If(arms, fallback) => arms.iter().all(|(condition, body)|
            condition.ty == Type::Bool && expr(condition, proven) && block(body, proven, slots))
            && fallback.as_ref().is_none_or(|body| block(body, proven, slots)),
        TStmt::Block(body) => block(body, proven, slots),
        TStmt::Unreachable => true,
        _ => false,
    })
}
// All calls must resolve before this graph is consumed. A rank of zero
// denotes an uncertified node; every certified edge strictly decreases rank.
// This is a source-call depth witness, not a machine stack-byte guarantee.
fn call_ranks(graph: &[Vec<usize>], eligible: &[bool]) -> Option<Vec<usize>> {
    use std::collections::VecDeque;
    let n = graph.len();
    if eligible.len() != n {
        return None;
    }
    let mut parents = vec![Vec::new(); n];
    let mut pending: Vec<_> = graph.iter().map(Vec::len).collect();
    let mut ranks = vec![0usize; n];
    let mut longest = vec![0usize; n];
    let mut queue = VecDeque::new();
    for (i, calls) in graph.iter().enumerate() {
        for &callee in calls {
            parents.get_mut(callee)?.push(i);
        }
        if eligible[i] && pending[i] == 0 {
            ranks[i] = 1;
            queue.push_back(i);
        }
    }
    while let Some(callee) = queue.pop_front() {
        for &caller in &parents[callee] {
            pending[caller] = pending[caller].checked_sub(1)?;
            longest[caller] = longest[caller].max(ranks[callee]);
            if eligible[caller] && pending[caller] == 0 {
                ranks[caller] = longest[caller].checked_add(1)?;
                queue.push_back(caller);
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
    // First establish local eligibility, treating every valid typed target as
    // provisionally eligible. Then prove the complete direct-call graph in
    // reverse dependency order. This preserves the v1 whole-module policy.
    let possible = vec![true; typed.funcs.len()];
    let mut graph = Vec::with_capacity(typed.funcs.len());
    for func in &typed.funcs {
        if !scalar(func.ret) || !func.params.iter().copied().all(scalar)
            || !func.locals.iter().copied().all(scalar)
            || !block(&func.body, &possible, func.params.len() + func.locals.len()) {
            return Err(deny());
        }
        graph.push(crate::actor_stack_bound::function_direct_calls(&func.body));
    }
    let ranks = call_ranks(&graph, &possible).ok_or_else(deny)?;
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
    use super::memoryless_sections;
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
    fn signed_literal_is_not_dynamic_checked_negation() {
        let signed = crate::compile("@noalloc\n@nocopy\npub fnc main():int { return -130; }").unwrap();
        assert!(memoryless_sections(&signed));
        let minimum = crate::compile("@noalloc\npub fnc main():int { return -9223372036854775808; }").unwrap();
        assert!(memoryless_sections(&minimum));
        for source in [
            "@noalloc\nfnc f(int x):int { return -x; } pub fnc main():int { return f(1); }",
            "@noalloc\npub fnc main():int { return -(-9223372036854775808); }",
        ] {
            assert!(crate::compile(source).is_err(), "{source}");
        }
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
