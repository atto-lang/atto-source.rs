//! Direct scalar lambda slice only: no escaping closure or managed fallback.
use atto_compiler::{compile, ast::{ExprKind, Stmt}, lexer::lex, parser::Parser};
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn nullary_heads_execute_without_imports_or_indirect_dispatch() {
    for head in ["-> 42", "-> { return 42; }", "|| { return 42; }",
        "{ -> return 42; }", "|| -> 42", "|| -> { return 42; }",
        "-> <int> 42", "-> int { return 42; }", "-> <int> { return 42; }",
        "|| -> <int> 42", "-> (21 + 21)"] {
        let source = format!("pub fnc main(): int {{ val f = {head}; return f(); }}");
        let p = Parser::new(lex(&source).unwrap()).parse_program().unwrap();
        let Stmt::Bind { init, .. } = &p.funcs[0].body[0] else { panic!("{source}") };
        assert!(matches!(&init.kind, ExprKind::Lambda { params, .. } if params.is_empty()), "{source}");
        let bytes = compile(&source).unwrap_or_else(|e| panic!("{source}: {e}"));
        let script = "const fs=require('node:fs');const m=new WebAssembly.Module(fs.readFileSync(0));if(WebAssembly.Module.imports(m).length)process.exit(2);const i=new WebAssembly.Instance(m,{});if(i.exports.main()!==42n)process.exit(1)";
        let mut child = Command::new("node").args(["-e",script]).stdin(Stdio::piped()).spawn().expect("Node required");
        child.stdin.take().unwrap().write_all(&bytes).unwrap();
        assert!(child.wait().unwrap().success(), "{source}");
    }
}

#[test]
fn shorthand_preserves_existing_rejections() {
    for (head,call) in [
        ("-> 42", "f(1)"), ("-> 42", "f(())"),
        ("-> <int> \"foo\"", "f()"), ("-> <int 42", "f()"),
        ("-> <int>", "f()"), ("|| 42", "f()"),
        ("|x| { return x; }", "f(42)"),
        ("-> it", "f()"), ("-> { return 42; }", "0")
    ] {
        let source = format!("pub fnc main(): int {{ val f = {head}; return {call}; }}");
        assert!(compile(&source).is_err(), "unexpected artifact: {source}");
    }
}

#[test]
fn prefix_and_infix_tokens_keep_distinct_roles() {
    let source = "pub fnc main(): int { val f = -> (false || true); if f() then return 42; fi return 1; }";
    assert!(compile(source).is_ok());
    let nested = format!("pub fnc main(): int {{ val f = {}42; return 0; }}", "-> ".repeat(150));
    let err = Parser::new(lex(&nested).unwrap()).parse_program().unwrap_err();
    assert_eq!(err.code, "E_NESTING");
}
