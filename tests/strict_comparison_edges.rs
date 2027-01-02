use atto_compiler::compile_verified_strict;
use std::io::Write;
use std::process::{Command, Stdio};

fn source(body: &str, args: &str) -> String {
    format!(
        "type Small = int where self >= 1 and self <= 8;
         fnc guarded(int x, Small limit) -> int {{ {body} }}
         pub fnc main() -> int {{ return guarded({args}); }}"
    )
}

#[test]
fn rejects_missing_or_invalidated_facts() {
    for body in [
        "if limit != x { return Integer.div_trunc(42, x); } return 0;",
        "if limit >= x { return Integer.div_trunc(42, x); } return 0;",
        "let int d = x; if limit < d { set d <- 0; return Integer.div_trunc(42, d); } return 0;",
        "let int d = x; while d < limit { break; } return Integer.div_trunc(42, d);",
        "if x > limit { val z = 1; } return Integer.div_trunc(42, x);",
    ] {
        let err = compile_verified_strict(&source(body, "0, 1")).unwrap_err();
        assert_eq!(err.code, "E_VERIFY_UNPROVEN", "{body}: {err}");
    }
}

#[test]
fn strict_guarded_branches_and_loop_execute() {
    for (body, args, want) in [
        ("if 0 < x { return Integer.div_trunc(42, x); } return 0;", "2, 1", 21),
        ("if limit < x { return Integer.div_trunc(42, x); } return 0;", "7, 3", 6),
        ("if x < limit { return 0; } return Integer.div_trunc(42, x);", "3, 2", 14),
        ("if limit eq x { return Integer.div_trunc(42, x); } return 0;", "6, 6", 7),
        (
            "if limit < x && Integer.div_trunc(42, x) > 0 { return x; } return 0;",
            "0, 1",
            0,
        ),
        (
            "let int d = x; while d < limit { set d <- d + 1; } return Integer.div_trunc(42, d);",
            "0, 3",
            14,
        ),
        (
            "let int d = x; while d < limit { set d <- d + 1; } return Integer.div_trunc(42, d);",
            "7, 3",
            6,
        ),
    ] {
        let wasm = compile_verified_strict(&source(body, args))
            .unwrap_or_else(|err| panic!("{body}: {err}"));
        let mut node = Command::new("node")
            .args([
                "-e",
                r#"
const assert = require('node:assert/strict');
const mod = new WebAssembly.Module(require('node:fs').readFileSync(0));
const instance = new WebAssembly.Instance(mod);
assert.equal(instance.exports.main(), BigInt(process.argv[1]));
"#,
            ])
            .arg(want.to_string())
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        node.stdin.take().unwrap().write_all(&wasm).unwrap();
        assert!(node.wait().unwrap().success(), "{body}");
    }
}
