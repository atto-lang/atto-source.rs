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
        ("a.slice(lo,2)[0]", 42),
        ("a.slice(-2,3).get(0)", 42),
        ("a.slice(1,2).len()", 1),
        ("a.len() + a[0]", 13),
        ("a.slice(0,1)[1]", -1),
        ("a[:2].get(1)", 42),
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
        let bytes = compile(&source(expr)).unwrap_or_else(|err| panic!("{expr}: {err}"));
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
        assert!(child.wait().unwrap().success(), "{expr}");
    }
}

#[test]
fn no_escaping_writable_or_strided_view() {
    for expr in ["a.slice(0,1)", "a.slice(1).len()", "a[:]", "a[::2][0]", "a[true:].len()", "a[:].set(0,1)", "a[:].get()"] {
        assert!(compile(&source(expr)).is_err(), "{expr}");
    }
}
