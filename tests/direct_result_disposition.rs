//! Direct typed Result expression-statement gate (bounded existing ADT subset).
use atto_compiler::compile;
use std::io::Write;
use std::process::{Command, Stdio};

const STR: &str = "fnc fallible(): Result<int,string> { return Err(\"bad\"); }";
const INT: &str = "fnc fallible(): Result<int,int> { return Err(7); }";

#[test]
fn directly_discarded_results_emit_no_artifact() {
    for decl in [STR, INT] {
        for body in [
            "fallible(); return 42;",
            "if true then fallible(); fi return 42;",
        ] {
            let source = format!("{decl} pub fnc main(): int {{ {body} }}");
            let error = compile(&source).expect_err("discarded Result must reject");
            assert_eq!(error.code, "E_RESULT_DISPOSITION", "{source}: {error}");
            assert!(error.pos.line > 0 && error.pos.col > 0, "{error}");
        }
    }
}

fn run_guest(source: &str) {
    let bytes = compile(source).unwrap_or_else(|e| panic!("{source}: {e}"));
    assert!(bytes.starts_with(b"\0asm\x01\0\0\0"));
    let script = r#"
      const fs = require('node:fs');
      const forbidden = () => { throw Error('unexpected host call'); };
      (async () => {
        const {instance} = await WebAssembly.instantiate(fs.readFileSync(0), {
          atto: {print_i64: forbidden, print_bool: forbidden, print_str: forbidden,
            print_newline: forbidden, actor_spawn: forbidden, actor_send: forbidden}
        });
        if (instance.exports.main() !== 42n) throw Error('wrong guest result');
        if (instance.exports.panic_code && instance.exports.panic_code.value !== 0)
          throw Error('guest panic');
      })().catch(e => { console.error(e); process.exitCode = 1; });
    "#;
    let mut child = Command::new("node").arg("-e").arg(script)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("Node required for real Wasm guest");
    child.stdin.take().expect("piped stdin").write_all(&bytes).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(out.stdout.is_empty() && out.stderr.is_empty());
}

#[test]
fn ordinary_scalar_and_void_statements_remain_admitted() {
    run_guest("fnc scalar(): int { return 7; } fnc ordinary_void(): void { return; } pub fnc main(): int { scalar(); ordinary_void(); return 42; }");
}

#[test]
fn explicit_return_and_exhaustive_match_remain_admitted() {
    run_guest("fnc fallible(): Result<int,string> { return Err(\"bad\"); } fnc propagate(): Result<int,string> { return fallible(); } pub fnc main(): int { val result = propagate(); match result over on Ok(value) -> { return value; } on Err(message) -> { return 42; } end }");
    run_guest("fnc fallible(): Result<int,int> { return Ok(42); } pub fnc main(): int { val result = fallible(); match result over on Ok(value) -> { return value; } on Err(code) -> { return 0; } end }");
}

#[test]
fn whole_underscore_binding_and_assignment_reject_but_pattern_remains() {
    for (statement, code) in [
        ("let _ = 1;", "E_WILDCARD_BINDING"),
        ("val _ = fallible();", "E_WILDCARD_BINDING"),
        ("const int _ = 7;", "E_WILDCARD_BINDING"),
        ("set _ <- fallible();", "E_WILDCARD_ASSIGNMENT"),
    ] {
        let source = format!("{STR} pub fnc main(): int {{ {statement} return 42; }}");
        let error = compile(&source).expect_err("bare underscore must reject");
        assert_eq!(error.code, code, "{source}: {error}");
    }
    run_guest("pub fnc main(): int { val _ordinary = 42; match 0 over on 1 -> { return 7; } on _ -> { return _ordinary; } end }");
}

#[test]
fn integer_error_payload_and_ok_payload_remain_distinct() {
    run_guest("fnc f(): Result<int,int> { return Err(42); } pub fnc main(): int { val r = f(); match r over on Ok(v) -> { return 0; } on Err(e) -> { return e; } end }");
    run_guest("fnc f(): Result<int,int> { return Ok(42); } pub fnc main(): int { val r = f(); match r over on Ok(v) -> { return v; } on Err(e) -> { return 0; } end }");
}
