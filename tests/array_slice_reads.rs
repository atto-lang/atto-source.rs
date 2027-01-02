use atto_compiler::compile;
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn source(expr: &str) -> String {
    format!("pub fnc main():int {{ val a=[10,42,30]; val int lo=1; return {expr}; }}")
}

#[test]
fn windows_check_both_the_array_and_the_relative_index() {
    for (expr, expected) in [
        ("a[lo:2][0]", 42),
        ("a[lo:][:1][0]", 42),
        ("a[lo-1:2][1]", 42),
        ("a[lo:2][:2].len()", -1),
        ("a.slice(lo,2)[0]", 42),
        ("a.slice(-2,3).get(0).unwrap_or(0)", 42),
        ("a.slice(1,2).len()", 1),
        ("a.len() + a[0]", 13),
        ("a.slice(0,1)[1]", -1),
        ("a[:2].get(1).unwrap_or(0)", 42),
        ("a[1:2].get(1).unwrap_or(42)", 42),
        ("a[1:2].get_copy(9223372036854775807).unwrap_or(42)", 42),
        ("a[1:].first().unwrap_or(0)", 42),
        ("a[:2].last().unwrap_or(0)", 42),
        ("a[:0].last().unwrap_or(42)", 42),
        ("a[lo:][0]", 42),
        ("a[:].len()", 3),
        ("a[-2:-1][0]", 42),
        ("a[3:1].len()", 0),
        ("a[3:].len()", 0),
        ("a[0:1][1]", -1),
        ("a[1:1][0]", -1),
        ("a[-4:].len()", -1),
        ("a[:4].len()", -1),
        ("a[1:][-1]", -1),
    ] {
        run_guest(&source(expr), expected);
    }
}

fn run_guest(program: &str, expected: i64) {
    let bytes = compile(program).unwrap_or_else(|err| panic!("{program}: {err}"));
    let js = r#"
            const assert = require('node:assert/strict');
            const mod = new WebAssembly.Module(require('node:fs').readFileSync(0));
            const guest = new WebAssembly.Instance(mod, {}).exports;
            const expected = BigInt(process.argv[1]);
            if (expected < 0) {
                assert.throws(() => guest.main(), WebAssembly.RuntimeError);
                assert.equal(Number(guest.panic_code.value), 10);
            } else assert.equal(guest.main(), expected);
        "#;
    let mut child = Command::new("node")
        .args(["-e", js, "--", &expected.to_string()])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&bytes).unwrap();
    assert!(child.wait().unwrap().success(), "{program}");
}

#[test]
fn no_escaping_writable_or_strided_view() {
    for expr in [
        "a.slice(0,1)",
        "a.slice(1).len()",
        "a[:]",
        "a[::2][0]",
        "a[true:].len()",
        "a[:].set(0,1)",
        "a[:].get()",
    ] {
        assert!(compile(&source(expr)).is_err(), "{expr}");
    }
}

#[test]
fn saved_views_keep_bounds_and_borrow_the_original_owner() {
    for body in [
        "val v=a[1:]; val w=v[:1]; return w[0];",
        "val v=a[1:2]; let int total=0; for x in v { set total <- total + x; } return total;",
        "let int total=0; for x in a[1:2] { set total <- total + x; } return total;",
    ] {
        run_guest(&format!("pub fnc main():int {{ val a=[10,42,30]; {body} }}"), 42);
    }
    for body in [
        "return v;",
        "a.add(0); return v[0];",
        "v[0]=0; return v[0];",
        "val w=v[:]; a.set(0,9); return w[0];",
    ] {
        assert!(
            compile(&format!("pub fnc main():int {{ val a=[10,42,30]; val v=a[1:]; {body} }}")).is_err(),
            "{body}"
        );
    }
}

#[test]
fn exclusive_windows_and_owned_copies() {
    run_guest(
        "pub fnc main():int {let mut Array<int> a=[1,2]; val v=a.slice_mut(1,2); v[0]=42; return v[0];}",
        42,
    );
    run_guest(
        "pub fnc main():int {val a=[10,42]; val b=a[1:].to_array(); a.set(1,0); return b[0];}",
        42,
    );
    for body in ["a.add(4);", "val b=v;", "val w=a[:];", "val n=a[0];"] {
        let program = format!("pub fnc main():int {{let mut Array<int> a=[1,2]; val v=a.slice_mut(1,2); {body} return v[0];}}");
        assert!(compile(&program).is_err(), "{body}");
    }
}

#[test]
fn bounded_vector_windows_are_relative() {
    let program = |expr: &str| format!("pub fnc main():int {{val Vector<int> v=[11,42,13]; return {expr};}}");
    for expr in ["v[1:3][0]", "v.slice(-2,3)[0]", "v[:2][1:][0]"] {
        run_guest(&program(expr), 42);
    }
    for expr in ["v[1:2][1]", "v[:4].len()", "v[1:2][:2][0]"] {
        assert!(compile(&program(expr)).is_err(), "{expr}");
    }
}

#[test]
fn fixed_int_windows_check_length_before_erasure() {
    run_guest("pub fnc main():int {val FixedArray<int,3> v=[11,42,13]; return v[1:3][0];}", 42);
    for declaration in ["int,4", "int,2", "int,0", "int,18446744073709551615", "bool,3"] {
        let program = format!("pub fnc main():int {{val FixedArray<{declaration}> v=[11,42,13]; return v[0];}}");
        assert!(compile(&program).is_err(), "{program}");
    }
}

#[test]
fn tuple_projections_keep_the_selected_type_and_relative_bounds() {
    run_guest("pub fnc main():int {val t=(11,42,13); return t[1:2][0] + t.len() - 3;}", 42);
    run_guest("pub fnc main():int {val t=(true,42,13); return t[1];}", 42);
    for expr in ["t[i]", "t[1:2][1]", "t[:4].len()"] {
        let program = format!("pub fnc main():int {{val t=(true,42,13);val i=1;return {expr};}}");
        assert!(compile(&program).is_err(), "{program}");
    }
}

#[test]
fn emptiness_checks_validate_the_parent() {
    for (expr, answer) in [("a[2:1]", 42), ("a[:1]", 0), ("a[:4]", -1)] {
        let program = format!("pub fnc main():int {{ val a=[10,42,30]; val empty = {expr}.is_empty(); return empty ? 42 : 0; }}");
        run_guest(&program, answer);
    }
}
