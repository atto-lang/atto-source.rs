//! Experimental test-only direct-call rewrite over the actual checked TProgram.
//! Not enabled in attoc. This closed scalar profile is deliberately much smaller
//! than the production IR; no inferred effects, ownership or exported ABI claims.
use atto_compiler::{ast::Type, check::{self, TExpr, TProgram, TStmt, TE}, lexer, parser, wasm};
use std::collections::BTreeSet;

fn scalar(t: Type) -> bool { matches!(t, Type::Int | Type::Bool) }

fn return_expr(f: &check::TFunc) -> Option<&TE> {
    if !f.locals.is_empty() || !scalar(f.ret) || f.params.len() > 16
        || !f.params.iter().copied().all(scalar) { return None; }
    match f.body.as_slice() {
        [TStmt::Return(Some(e))] if e.ty == f.ret => Some(e),
        _ => None,
    }
}

fn atom(e: &TE, params: &[Type]) -> bool {
    match &e.e {
        TExpr::Local(i) => params.get(*i as usize) == Some(&e.ty),
        TExpr::I64(_) => e.ty == Type::Int,
        TExpr::Bool(_) => e.ty == Type::Bool,
        _ => false,
    }
}

// Validate all reachable and unreachable functions of the tiny closed profile.
// There can be only one direct edge per function, and no calls in operands.
fn edges(p: &TProgram) -> Option<Vec<Option<usize>>> {
    if p.funcs.is_empty() || p.funcs.len() > 64 || !p.generators.is_empty()
        || !p.tasks.is_empty() || p.task_main || !p.imports.is_empty()
        || !p.data.is_empty() || p.heap || !p.globals.is_empty()
        || !p.actors.is_empty() || p.strings || p.guest_eh || p.raise_tag
        || p.catch_depth || !p.funcs.get(p.main as usize)?.params.is_empty() {
        return None;
    }
    let mut result = Vec::with_capacity(p.funcs.len());
    for f in &p.funcs {
        let e = return_expr(f)?;
        match &e.e {
            TExpr::Call(i, args) => {
                let t = p.funcs.get(*i as usize)?;
                if e.ty != t.ret || args.len() != t.params.len()
                    || !args.iter().zip(&t.params).all(|(a, t)| a.ty == *t && atom(a, &f.params)) {
                    return None;
                }
                result.push(Some(*i as usize));
            }
            _ if atom(e, &f.params) => result.push(None),
            _ => return None,
        }
    }
    // Preserve the logical recursive stack contract. Reject any cycle, rather
    // than altering the emitter's SCC/stack accounting.
    for start in 0..result.len() {
        let mut seen = BTreeSet::new();
        let mut i = start;
        loop {
            if !seen.insert(i) { return None; }
            match result[i] { Some(next) => i = next, None => break }
        }
    }
    Some(result)
}

fn identity_edge(p: &TProgram, i: usize, target: usize) -> bool {
    let f = &p.funcs[i];
    let t = &p.funcs[target];
    if f.params != t.params || f.ret != t.ret { return false; }
    let Some(TE { e: TExpr::Call(_, args), .. }) = return_expr(f) else { return false; };
    args.iter().enumerate().all(|(slot, a)| matches!(&a.e, TExpr::Local(i) if *i as usize == slot))
}

// Test-only publication: clone the checked IR, change exactly the direct callee
// index of main's return, validate the resulting closed graph, retain symbols.
fn rewrite_main(p: &TProgram, allow_frame_elision: bool) -> Option<(TProgram, usize)> {
    // Caller must explicitly select the experimental uninstrumented profile.
    // The typed IR alone does not prove source-level frame unobservability.
    if !allow_frame_elision { return None; }
    let graph = edges(p)?;
    let caller = p.main as usize;
    let mut target = graph[caller]?;
    let original = target;
    let mut count = 0;
    while let Some(next) = graph[target] {
        if !identity_edge(p, target, next) { break; }
        target = next;
        count += 1;
    }
    if count == 0 { return None; }
    let mut q = p.clone();
    let [TStmt::Return(Some(TE { e: TExpr::Call(idx, _), .. }))] =
        q.funcs[caller].body.as_mut_slice() else { return None; };
    if *idx as usize != original { return None; }
    *idx = target as u32;
    edges(&q)?;
    Some((q, count))
}

fn checked(src: &str) -> TProgram {
    let ast = parser::Parser::new(lexer::lex(src).expect("lex")).parse_program().expect("parse");
    check::check(&ast).expect("check")
}

fn run_guest(bytes: &[u8], script: &str) -> String {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new("node").args(["-e",
        script])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("Node is required");
    child.stdin.take().expect("stdin").write_all(bytes).expect("write guest");
    let output = child.wait_with_output().expect("execute Wasm");
    assert!(output.status.success(), "guest execution failed");
    String::from_utf8(output.stdout).expect("UTF-8 guest result")
}

fn guest_result(bytes: &[u8]) -> String {
    run_guest(bytes, "const fs=require('fs');const b=fs.readFileSync(0);const m=new WebAssembly.Module(b);const i=new WebAssembly.Instance(m,{});process.stdout.write(String(i.exports.main()));")
}

// Diagnostic instrumentation is a witness to eliminated dynamic calls, NOT an
// equivalence claim in coverage mode. Production coverage must disable elision.
fn coverage_entries(p: &TProgram) -> Vec<u32> {
    let bytes = wasm::emit_function_coverage(p).expect("scalar coverage profile");
    let output = run_guest(&bytes, "const fs=require('fs');const i=new WebAssembly.Instance(new WebAssembly.Module(fs.readFileSync(0)),{});i.exports.main();const e=i.exports;let a=[];for(let n=0;Object.hasOwn(e,'__atto_cov_fn_'+n);n++)a.push(e['__atto_cov_fn_'+n]());process.stdout.write(a.join(','));");
    output.split(',').map(|n| n.parse().expect("coverage count")).collect()
}

#[test]
fn actual_checked_source_and_wasm_differential() {
    let p = checked("fnc leaf(int x, bool y): int { return x; }\nfnc w1(int a, bool b): int { return leaf(a,b); }\nfnc w2(int a, bool b): int { return w1(a,b); }\npub fnc main(): int { return w2(42,true); }");
    let (q, count) = rewrite_main(&p, true).expect("eligible chain");
    assert_eq!(count, 2);
    assert_eq!(p.funcs.len(), q.funcs.len(), "symbols retained");
    let before = wasm::emit(&p);
    let after = wasm::emit(&q);
    assert_ne!(before, after, "actual emitted call must change");
    assert_eq!(guest_result(&before), "42");
    assert_eq!(guest_result(&after), "42");
    assert!(rewrite_main(&p, false).is_none(), "frame-preserving mode");
    let counts_before = coverage_entries(&p);
    let counts_after = coverage_entries(&q);
    assert_eq!(counts_before.len(), p.funcs.len());
    assert_eq!(counts_after.len(), q.funcs.len());
    for (i, f) in p.funcs.iter().enumerate() {
        assert_eq!(counts_before[i], 1, "original entry {}", f.name);
        assert_eq!(counts_after[i], u32::from(f.name == "main" || f.name == "leaf"), "optimized entry {}", f.name);
    }
    let main = q.main as usize;
    let Some(TE { e: TExpr::Call(i, args), .. }) = return_expr(&q.funcs[main]) else { panic!("not a direct call"); };
    assert_eq!(q.funcs[*i as usize].name, "leaf");
    assert!(matches!(&args[0].e, TExpr::I64(42)));
    assert!(matches!(&args[1].e, TExpr::Bool(true)));
}

#[test]
fn actual_checked_permutation_not_bypassed() {
    let p = checked("fnc leaf(int x, int y): int { return x; }\nfnc swap(int a, int b): int { return leaf(b,a); }\npub fnc main(): int { return swap(4,9); }");
    assert!(rewrite_main(&p, true).is_none());
    assert_eq!(guest_result(&wasm::emit(&p)), "9");
}

#[test]
fn chain_stops_at_nonidentity_edge() {
    let p = checked("fnc leaf(int x, int y): int { return x; }\nfnc swap(int a, int b): int { return leaf(b,a); }\nfnc wrap(int a, int b): int { return swap(a,b); }\npub fnc main(): int { return wrap(4,9); }");
    let (q, count) = rewrite_main(&p, true).expect("identity prefix");
    assert_eq!(count, 1);
    let Some(TE { e: TExpr::Call(i, _), .. }) = return_expr(&q.funcs[q.main as usize]) else { panic!("not a call"); };
    assert_eq!(q.funcs[*i as usize].name, "swap");
    assert_eq!(guest_result(&wasm::emit(&p)), "9");
    assert_eq!(guest_result(&wasm::emit(&q)), "9");
}

#[test]
fn malformed_checked_graphs_are_never_emitted() {
    let p = checked("fnc leaf(int x): int { return x; }\nfnc wrap(int a): int { return leaf(a); }\npub fnc main(): int { return wrap(42); }");
    let w = p.funcs.iter().position(|f| f.name == "wrap").expect("wrapper");
    for defect in 0..6 {
        let mut q = p.clone();
        let [TStmt::Return(Some(TE { e: TExpr::Call(idx, args), .. }))] = q.funcs[w].body.as_mut_slice() else { panic!("not a call"); };
        match defect {
            0 => *idx = u32::MAX,
            1 => *idx = w as u32,
            2 => args.clear(),
            3 => args[0].e = TExpr::Local(u32::MAX),
            4 => args[0].ty = Type::Bool,
            _ => q.heap = true,
        }
        assert!(rewrite_main(&q, true).is_none(), "defect {defect} admitted");
    }
    assert_eq!(guest_result(&wasm::emit(&p)), "42");
}
