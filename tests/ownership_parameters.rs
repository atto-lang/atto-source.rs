//! `mut` and `rebind` parameters, after atto-spec
//! decisions/2026-12-31-ownership-operators-call-site-only.md.
use atto_compiler::compile;

const PRELUDE: &str = "define class P as pub let int v = 42; pub fnc get(): int { return self.v; } end
define class Tool as
  let int seen = 0;
  constructor(rebind P p) { self.seen = p.v; }
  pub fnc get(): int { return self.seen; }
  pub fnc read(rebind P p): int { return p.v; }
  pub fnc write(mut P p): void { p.v = 7; }
  pub fnc same(rebind P p): P { return p; }
  pub static fnc make(rebind P p): P { return p; }
end
fnc plain(P p): int { return p.v; }
fnc read(rebind P p): int { return p.v; }
fnc read_mut(mut P p): int { return p.v; }
fnc write(mut P p): void { p.v = p.v + 1; }
fnc keep(rebind P p): P { return p; }
fnc keep_mut(mut P p): P { return take! p; }
fnc keep_sometimes(rebind P p, bool yes): P { if yes { return p; } return new P(); }
fnc second(rebind P a, rebind P b): P { val x = a.v; return b; }
fnc two(rebind P a, rebind P b): int { return a.v + b.v; }
fnc write_two(mut P a, rebind P b): int { a.v = 1; return b.v; }
fnc through(rebind P p): int { return read(p); }
fnc through_keep(rebind P p): P { return keep(take! p); }
fnc lent_twice(rebind P p): int { return read(p) + read(p); }
fnc even(rebind P p, int n): int { if n == 0 { return p.v; } return odd(p, n - 1); }
fnc odd(rebind P p, int n): int { if n == 0 { return 0; } return even(p, n - 1); }
";

fn check(decls: &str, body: &str) -> Result<Vec<u8>, atto_compiler::Diagnostic> {
    compile(&format!("{PRELUDE}{decls}\npub fnc main(): int {{ {body} }}"))
}

/// Compiles, and the compiled program returns 42.
fn passes(decls: &str, body: &str) {
    use std::{io::Write, process::{Command, Stdio}};
    let wasm = check(decls, body).unwrap_or_else(|e| panic!("{decls}\n{body}\n{e}"));
    let js = "const b=require('node:fs').readFileSync(0); const m=new WebAssembly.Instance(new WebAssembly.Module(b),{}); process.stdout.write(String(m.exports.main()));";
    let mut child = Command::new("node").args(["-e", js]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout), "42", "{decls}\n{body}");
}

fn fails(decls: &str, body: &str, code: &str) {
    match check(decls, body) {
        Ok(_) => panic!("must be rejected with {code}: {decls}\n{body}"),
        Err(e) => assert_eq!(e.code, code, "{decls}\n{body}\n{e}"),
    }
}

#[test]
fn a_parameter_that_only_reads_can_be_lent() {
    for body in [
        "val a = new P(); return read(a);",
        "val a = new P(); return read(borrow! a);",
        "val a = new P(); return read(a) + read(a) - a.v;",
        "val a = new P(); return read(take! a);",
        "return read(new P());",
        "return read(keep(new P()));",
        "val a = new P(); return two(a, a) - 42;",
        "val a = new P(); return through(a) + lent_twice(a) - 84;",
        "val a = new P(); return even(a, 4);",
        "val a = new P(); return read_mut(borrow! a);",
        "val k = new Tool(new P()); val a = new P(); return k.read(a) + a.v - 42;",
    ] {
        passes("", body);
    }
}

#[test]
fn a_parameter_that_writes_takes_an_exclusive_loan() {
    passes("", "val a = new P(); write(borrow! a); write(borrow! a); return a.v - 2;");
    passes("", "val a = new P(); val b = new P(); return write_two(borrow! a, b);");
    fails("", "val a = new P(); return write_two(borrow! a, a);", "E_BORROW");
    fails("", "val a = new P(); return write_two(borrow! a, take! a);", "E_BORROW");
    fails("fnc f(rebind P p): void { p.v = 1; }", "return 0;", "E_IMMUTABLE");
    fails("fnc f(rebind P p): void { write(borrow! p); }", "val a = new P(); f(a); return 0;", "E_IMMUTABLE");
    passes("fnc f(mut P p): void { write(borrow! p); write(borrow! p); }", "val a = new P(); f(borrow! a); return a.v - 2;");
    passes("fnc f(rebind mut P p): void { p.v = 42; }", "val a = new P(); f(borrow! a); return a.v;");
    passes("fnc f(p: mut P): void { p.v = 42; }", "val a = new P(); f(borrow! a); return a.v;");
    passes("fnc f(rebind p: mut P): void { p.v = 42; }", "val a = new P(); f(borrow! a); return a.v;");
    passes("", "val t = new Tool(new P()); val a = new P(); t.write(borrow! a); return a.v + 35;");
    passes("", "write(new P()); return 42;");
    fails("", "val a = new P(); write(a); return 0;", "E_BORROW_MUT_REQUIRED");
    fails("", "val a = new P(); write(borrow! a); write(take! a); return a.v;", "E_MOVED");
    fails("", "val a = new P(); val w = borrow! a; write(borrow! a); return w.v;", "E_BORROW");
    fails("", "val a = new P(); val w = borrow! a; write(borrow! w); return w.v;", "E_BORROW");
    fails("fnc f(rebind P p): P { block { val w = borrow! mut p; w.v = 1; } return p; }", "return 0;", "E_IMMUTABLE");
    passes("fnc f(mut P p): P { block { val w = borrow! mut p; w.v = 1; } return p; }",
        "val a = new P(); val b = f(take! a); return b.v + 41;");
    fails("fnc f(mut mut P p): void { p.v = 1; }", "return 0;", "E_SYNTAX");
    fails("fnc f(mut p: mut P): void { p.v = 1; }", "return 0;", "E_SYNTAX");
}

#[test]
fn a_parameter_that_keeps_needs_take() {
    for body in [
        "val a = new P(); val b = keep(take! a); return b.v;",
        "val b = keep(new P()); return b.v;",
        "val a = new P(); val b = keep_mut(take! a); return b.v;",
        "val a = new P(); val b = keep_sometimes(take! a, true); return b.v;",
        "val a = new P(); val b = through_keep(take! a); return b.v;",
        "val a = new P(); val b = new P(); val c = second(a, take! b); return a.v + c.v - 42;",
        "val a = new P(); val b = Tool.make(take! a); return b.v;",
        "val k = new Tool(new P()); val a = new P(); val b = k.same(take! a); return b.v;",
    ] {
        passes("", body);
    }
    for call in ["keep(a)", "keep(borrow! a)", "keep_mut(a)", "keep_sometimes(a, false)", "through_keep(a)",
                 "second(new P(), a)", "Tool.make(a)", "new Tool(new P()).same(a)"] {
        fails("", &format!("val a = new P(); val b = {call}; return 0;"), "E_OWNERSHIP");
    }
}

#[test]
fn a_value_given_up_is_gone() {
    for call in ["read(take! a)", "read_mut(take! a)", "keep(take! a).v"] {
        fails("", &format!("val a = new P(); val x = {call}; return a.v;"), "E_MOVED");
    }
    fails("", "val a = new P(); return two(take! a, a);", "E_MOVED");
    fails("", "val a = new P(); return two(a, take! a);", "E_BORROW");
    fails("", "val a = new P(); let n = 0; while n < 2 { val x = read(take! a); set n <- n + 1; } return 0;", "E_MOVED");
}

#[test]
fn a_loan_cannot_leave_the_body() {
    // Each body keeps `p`, so lending is refused and giving it up works.
    for (decl, call) in [
        ("fnc f(rebind P p): P { if p.v > 0 { return p; } return new P(); }", "f"),
        ("fnc f(rebind P p): P { val q = p; return q; }", "f"),
        ("fnc f(rebind P p): P { val q = take! p; return q; }", "f"),
        ("fnc g(rebind P p): P { return f(take! p); } fnc f(rebind P p): P { return p; }", "g"),
    ] {
        fails(decl, &format!("val a = new P(); val b = {call}(a); return 0;"), "E_OWNERSHIP");
        passes(decl, &format!("val a = new P(); val b = {call}(take! a); return b.v;"));
    }
}

#[test]
fn scalars_can_be_rebound() {
    passes("fnc f(rebind int n): int { set n <- n + 1; return n; }", "val a = 41; return f(a);");
    passes("fnc f(rebind n: int): int { set n <- n + 1; return n; }", "return f(41);");
    fails("fnc f(int n): int { set n <- n + 1; return n; }", "return f(41);", "E_IMMUTABLE");
    fails("fnc f(mut int n): int { set n <- n + 1; return n; }", "return f(41);", "E_IMMUTABLE");
    fails("fnc f(rebind P p): void { set p <- new P(); }", "return 0;", "E_IMMUTABLE");
}

#[test]
fn rebind_is_only_a_modifier_in_front_of_a_parameter() {
    passes("fnc f(int rebind): int { return rebind; }", "return f(42);");
    passes("fnc f(rebind: int): int { return rebind; }", "return f(42);");
    passes("fnc f(int a, int rebind): int { val x = rebind; return x + a; }", "return f(0, 42);");
}

#[test]
fn ownership_operators_do_not_belong_in_a_signature() {
    for form in ["take! P p", "rebind take! P p", "mut borrow! P p", "borrow! P p", "share! P p"] {
        fails(&format!("fnc f({form}): int {{ return 0; }}"), "return 0;", "E_SIGNATURE");
    }
}

#[test]
fn reject_operators_in_type_positions_and_lambda_heads() {
    for op in ["borrow!", "take!", "move!", "share!", "copy!", "copy!!"] {
        for declaration in [
            format!("fnc f(x: {op} int): int {{ return x; }}"),
            format!("fnc f(x: mut {op} int): int {{ return x; }}"),
            format!("fnc f(fnc({op} int) => int cb): int {{ return cb(1); }}"),
            format!("fnc f(): int {{ val g = |{op} int x| -> x; return g(1); }}"),
            format!("fnc f(): int {{ val g = |x: {op} int| -> x; return g(1); }}"),
        ] {
            fails(&declaration, "return 0;", "E_SIGNATURE");
        }
    }
}

#[test]
fn a_broken_body_reports_its_own_error() {
    fails("fnc f(rebind P p): P { val int x = true; return p; }", "val a = new P(); val b = f(a); return 0;", "E_TYPE");
}

#[test]
fn a_suspending_function_owns_its_marked_parameter() {
    let program = |argument: &str| compile(&format!(
        "{PRELUDE}susp fnc park(rebind P p): int {{ await sleeper(1); return p.v; }}
pub susp fnc main(): int {{ val a = new P(); return await park({argument}); }}"
    ));
    program("take! a").unwrap();
    program("new P()").unwrap();
    for argument in ["a", "borrow! a"] {
        assert_eq!(program(argument).unwrap_err().code, "E_BORROW_ACROSS_SUSPENSION");
    }
}

/// Each parameter is decided alone. A body that writes to one parameter used to
/// make the others undecidable, and calls then skipped every check for them.
#[test]
fn a_write_to_one_parameter_does_not_decide_another() {
    let reads = "fnc copy(rebind P src, mut P to): int { to.v = src.v; return to.v; }
fnc copy_two(rebind P a, rebind P b, mut P to): int { to.v = a.v + b.v; return to.v; }
fnc swap(mut P a, mut P b): int { val x = a.v; a.v = b.v; b.v = x; return a.v; }
fnc countdown(rebind P p, mut P to, int n): int { to.v = p.v; if n == 0 { return to.v; } return countdown(p, borrow! to, n - 1); }";
    passes(reads, "val a = new P(); val b = new P(); return copy(a, borrow! b);");
    passes(reads, "val a = new P(); val b = new P(); return copy_two(a, a, borrow! b) - 42;");
    passes(reads, "val a = new P(); val b = new P(); return swap(borrow! a, borrow! b);");
    for call in [
        "copy(a, borrow! a)", "copy(a, take! a)", "copy_two(a, a, borrow! a)", "copy_two(b, a, borrow! a)",
        "swap(borrow! a, borrow! a)", "countdown(a, borrow! a, 2)",
    ] {
        fails(reads, &format!("val a = new P(); val b = new P(); return {call};"), "E_BORROW");
    }
    fails(reads, "val a = new P(); val b = new P(); return copy(a, b);", "E_BORROW_MUT_REQUIRED");

    let keeps = "fnc keep_and_write(rebind P kept, mut P to): P { to.v = 3; return kept; }";
    passes(keeps, "val a = new P(); val b = new P(); val c = keep_and_write(take! a, borrow! b); return c.v + b.v - 3;");
    fails(keeps, "val a = new P(); val b = new P(); val c = keep_and_write(a, borrow! b); return c.v;", "E_OWNERSHIP");
    fails(keeps, "val a = new P(); val b = new P(); val c = keep_and_write(take! a, borrow! b); return a.v;", "E_MOVED");
    // A parameter that is both kept and written directly has no working mode yet.
    fails("fnc both(mut P p, rebind P q): P { p.v = q.v; return p; }", "return 0;", "E_OWNERSHIP");
}

/// An error that has nothing to do with the parameter used to be reported as a
/// wrong write to it.
#[test]
fn a_marked_parameter_does_not_hide_another_error() {
    let body = "val a = new P(); return f(borrow! a);";
    fails("fnc f(mut P p): int { p.v = 1; val a = new P(); val b = take! a; return a.v; }", body, "E_MOVED");
    fails("fnc f(mut P p): int { p.v = 1; val a = new P(); val r = borrow! a; val b = take! a; return r.v; }", body, "E_BORROW");
    fails("fnc f(mut P p): int { p.v = 1; return missing; }", body, "E_UNBOUND");
}

/// `T x` is a read-only loan: the caller keeps the value, and cannot give it up.
#[test]
fn a_parameter_without_a_marker_only_reads() {
    let more = "fnc both(P a, P b): int { return a.v + b.v; }
fnc on(P p): int { return plain(p) + read(p); }
define class Reader as
  let int seen = 0;
  constructor(P p) { self.seen = p.v; }
  pub fnc get(): int { return self.seen; }
  pub fnc read(P p): int { return p.v; }
end";
    for body in [
        "val a = new P(); return plain(a) + plain(borrow! a) - a.v;",
        "return plain(new P());",
        "val a = new P(); return both(a, a) - a.v;",
        "val a = new P(); return on(a) - a.v;",
        "val a = new P(); val r = new Reader(a); return r.get() + r.read(a) - a.v;",
    ] {
        passes(more, body);
    }
    for (decls, body, code) in [
        ("", "val a = new P(); return plain(take! a);", "E_OWNERSHIP"),
        (more, "val a = new P(); val r = new Reader(take! a); return r.get();", "E_OWNERSHIP"),
        ("fnc f(P p): P { return p; }", "return 0;", "E_BORROW"),
        ("fnc f(P p): P { return take! p; }", "return 0;", "E_BORROW"),
        ("fnc f(P p): int { p.v = 1; return p.v; }", "return 0;", "E_BORROW"),
        ("fnc f(P p): int { write(borrow! p); return p.v; }", "return 0;", "E_BORROW"),
        ("fnc f(P a, mut P b): int { b.v = a.v; return b.v; }", "val a = new P(); return f(a, borrow! a);", "E_BORROW"),
        ("fnc f(P a, rebind P b): int { return a.v + b.v; }", "val a = new P(); return f(a, take! a);", "E_BORROW"),
    ] {
        fails(decls, body, code);
    }
    // Scalars and tuples are values, not objects to lend.
    passes("fnc add(int a, int b): int { return a + b; }", "val n = 21; return add(n, n);");
}

#[test]
fn a_call_lends_with_borrow_and_not_with_mut() {
    for call in [
        "write(mut a);", "write(mut! a);", "write(mut a.v);", "write(mut borrow! a);",
        "write mut a;", "write.call mut a;", "write_two(mut a, b);", "write_two(borrow! a, mut b);",
        "val t = new Tool(mut b);", "val t = new Tool(new P()); t.write(mut a);",
    ] {
        fails("", &format!("let mut a = new P(); let b = new P(); {call} return a.v;"), "E_CALLSITE_MUT_REQUIRES_BORROW");
    }
    for call in ["write(borrow! a);", "write(borrow! mut a);", "write.call borrow! a;"] {
        passes("", &format!("let mut a = new P(); {call} return a.v - 1;"));
    }
}
