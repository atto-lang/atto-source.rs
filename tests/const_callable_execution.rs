//! Closed const callable values become checked direct calls without a runtime
//! function table, closure environment, mutable reference or forgeable handle.
use atto_compiler::{
    ast::{ExprKind, Stmt, Type},
    lexer,
    parser::Parser,
};

fn parse(source: &str) -> atto_compiler::ast::Program {
    Parser::new(lexer::lex(source).unwrap())
        .parse_program()
        .unwrap()
}
fn rejects(source: &str, expected: &str) {
    let d = atto_compiler::compile(source).expect_err("must not emit a guest");
    assert_eq!(d.code, expected, "{source}: {d}");
}

#[test]
fn five_global_signature_spellings_generate_checked_direct_functions() {
    for signature in [
        "(int, int) => int",
        "fnc(int, int) => int",
        "fnc|int, int| => int",
        "|int, int| => int",
        "fnc(int, int) -> int",
    ] {
        let source = format!(
            "type Binary = {signature};
             const Binary calculate = |a: int, b: int| :int -> a + b;
             pub fnc main(): int {{ return calculate(20, 22); }}"
        );
        let p = parse(&source);
        assert_eq!(p.funcs.len(), 2);
        assert_eq!(p.funcs[0].name, "calculate");
        assert_eq!(p.funcs[0].ret, Type::Int);
        assert_eq!(
            p.funcs[0].params.iter().map(|p| p.ty).collect::<Vec<_>>(),
            [Type::Int, Type::Int]
        );
        let guest = atto_compiler::compile(&source).unwrap_or_else(|e| panic!("{signature}: {e}"));
        assert!(guest.starts_with(b"\0asm"));
        assert_eq!(
            guest,
            atto_compiler::compile(&source).unwrap(),
            "deterministic Wasm"
        );
    }
}

#[test]
fn inline_and_zero_arity_global_signatures_compile() {
    for (signature, lambda, call) in [
        (
            "((int,int)=>int)",
            "|int a, int b| :int -> a+b",
            "add(20,22)",
        ),
        ("(|| => int)", "|| :int -> 42", "add()"),
        ("(fnc()=>int)", "|| :int -> 42", "add()"),
    ] {
        let source =
            format!("const {signature} add = {lambda}; pub fnc main():int {{ return {call}; }}");
        assert!(atto_compiler::compile(&source).is_ok(), "{source}");
    }
}

#[test]
fn closed_local_const_calls_are_statically_lowered_even_with_nonliteral_arguments() {
    let source = r#"
      type Binary = (int,int)=>int;
      fnc calculate(int x):int {
        const Binary add = |int a, b:int| :int -> a+b;
        return add(x,22);
      }
      pub fnc main():int { return calculate(20); }
    "#;
    let p = parse(source);
    let Stmt::Bind {
        ty: Some(Type::Callable(_)),
        init,
        ..
    } = &p.funcs[0].body[0]
    else {
        panic!("typed local constant not parsed");
    };
    assert!(matches!(init.kind, ExprKind::Lambda { .. }));
    assert!(atto_compiler::compile(source).is_ok());
}

#[test]
fn unused_typed_closed_binding_needs_no_runtime_environment() {
    let source =
        "type F = (int)=>int; pub fnc main():int { const F f = |int n| :int -> n+1; return 42; }";
    assert!(atto_compiler::compile(source).is_ok());
}

#[test]
fn global_rejects_wrong_return_wrong_arity_and_unsafe_capture() {
    rejects(
        "type F=(int,int)=>int; const F f=|a:bool,b:int| :int -> b; pub fnc main():int{return 0;}",
        "E_TYPE",
    );
    rejects(
        "type F=(int,int)=>int; const F f=|a:int| :int -> a; pub fnc main():int{return 0;}",
        "E_ARITY",
    );
    rejects("type F=(int,int)=>int; const F f=|a:int,b:int| :bool -> true; pub fnc main():int{return 0;}", "E_TYPE");
    rejects(
        "type F=(int)=>int; const F f=|a:int| :int -> a+outside; pub fnc main():int{return 0;}",
        "E_CAPTURE",
    );
}

#[test]
fn global_const_identity_conflicts_fail_closed_regardless_of_arity_and_order() {
    rejects("type F=(int)=>int; const F f=|x:int| :int -> x; const F f=|x:int| :int -> x; pub fnc main():int{return 0;}", "E_DUPLICATE");
    rejects("type F=(int)=>int; const F f=|x:int| :int -> x; fnc f():int{return 0;} pub fnc main():int{return 0;}", "E_DUPLICATE");
    rejects("fnc f():int{return 0;} type F=(int)=>int; const F f=|x:int| :int -> x; pub fnc main():int{return 0;}", "E_DUPLICATE");
    rejects(
        "type F=(int)=>int; const F F=|x:int| :int -> x; pub fnc main():int{return 0;}",
        "E_DUPLICATE",
    );
    rejects(
        "const ((int)=>int) f=|x:int| :int -> x; type f=(int)=>int; pub fnc main():int{return 0;}",
        "E_DUPLICATE",
    );
    rejects(
        "type f=(int)=>int; fnc f():int{return 0;} pub fnc main():int{return 0;}",
        "E_DUPLICATE",
    );
}

#[test]
fn a_let_callable_can_change_and_a_const_cannot() {
    for body in ["let F f = |x:int| :int -> x; set f <- |y:int| :int -> y+1; return f(41);", "const F f=|x:int| :int -> x; val alias = f; return alias(42);"] {
        let source = format!("type F=(int)=>int; pub fnc main():int {{ {body} }}");
        atto_compiler::compile(&source).unwrap_or_else(|d| panic!("{source}: {d}"));
    }
    rejects("type F=(int)=>int; pub fnc main():int { const F f=|x:int| :int -> x; set f <- |y:int| :int -> y; return 0; }", "E_IMMUTABLE");
    rejects(
        "type F=(int)=>int; pub fnc main():int { const F f=|x:int| :int -> x; return f; }",
        "E_TYPE",
    );
}

#[test]
fn unsupported_file_const_forms_fail_without_runtime_storage() {
    rejects(
        "const int n = 42; pub fnc main():int {return 0;}",
        "E_UNSUPPORTED_TYPE",
    );
    rejects(
        "type F=(int)=>int; const F f = 42; pub fnc main():int {return 0;}",
        "E_TYPE",
    );
    rejects(
        "type F=(int)=>int; pub fnc main():int { const F f=|x:int| :int -> x; return f(1,2); }",
        "E_ARITY",
    );
    rejects(
        "type F=(int)=>int; pub fnc main():int { const F f=|x:int| :int -> x; return f(true); }",
        "E_TYPE",
    );
}

#[test]
fn four_local_const_void_lambda_spellings_compile_to_checked_wasm() {
    // atto-platform-conformance#240: all four declarations must have the
    // same static ABI and must invoke the guest callback before returning 42.
    for declaration in [
        "const v = |int foo, string x| -> { return; };",
        "const v = |foo: int, x: string| -> { return; }",
        "const v = |foo: int, x: string| -> void { return; }",
        "const v = |foo: int, x: string| : void -> { return; }",
    ] {
        let source =
            format!("pub fnc main(): int {{\n{declaration}\nv(5, \"ok\");\nreturn 42;\n}}");
        let guest = atto_compiler::compile(&source)
            .unwrap_or_else(|error| panic!("{declaration}: {error}"));
        assert!(
            guest.starts_with(b"\0asm"),
            "{declaration}: not a Wasm guest"
        );
        assert_eq!(
            guest,
            atto_compiler::compile(&source).unwrap(),
            "{declaration}: nondeterministic emitted guest"
        );
    }
}

#[test]
fn local_const_lambda_rejections_match_four_style_conformance() {
    for (declaration, diagnostic) in [
        (
            "const v = |int foo, foo: string| -> { return; };",
            "E_DUPLICATE",
        ),
        (
            "const v = |foo: int, x: string| : void -> { return 7; };",
            "E_TYPE",
        ),
        (
            "const v = |void foo, string x| : void -> { return; };",
            "E_UNSUPPORTED_TYPE",
        ),
        (
            "const v = |foo: int, x: string| -> void return;",
            "E_SYNTAX",
        ),
    ] {
        let source = format!("pub fnc main(): int {{ {declaration} v(5, \"ok\"); return 42; }}");
        rejects(&source, diagnostic);
    }
    // Literal calls infer the scalar ABI. Unused untyped bindings cannot.
    assert!(atto_compiler::compile(r#"pub fnc main(): int { const v = |foo, x| -> { return; }; v(5, "ok"); return 42; }"#).is_ok());
    rejects("pub fnc main(): int { const v = |foo, x| -> { return; }; return 42; }", "E_UNSUPPORTED");
    rejects(
        "pub fnc main(): int { const int secret = 7; const v = |foo: int| : int -> { return secret; }; v(5); return 42; }",
        "E_CAPTURE",
    );
    // A lambda with known types is also a value (see function_values).
    assert!(atto_compiler::compile("pub fnc main(): int { const v = |foo: int| : void -> { return; }; val escaped = v; return 42; }").is_ok());
    rejects(
        "pub fnc main(): int { const v = |foo: int| : void -> { return; }; v(\"wrong\"); return 42; }",
        "E_TYPE",
    );
    rejects(
        "pub fnc main(): int { const v = |foo: int| : void -> { return; }; v(5, 6); return 42; }",
        "E_ARITY",
    );
}

#[test]
fn local_callable_call_intrinsic_reuses_the_direct_wasm_target() {
    for (signature, lambda, args) in [
        ("(int,int)=>int", "|int a,int b| :int -> a+b", "20,22"),
        ("(int,bool)=>int", "|int a,bool b| :int -> a+2", "40,true"),
        ("()=>int", "|| :int -> 42", ""),
    ] {
        let prefix =
            format!("type F={signature}; pub fnc main():int {{ const F f={lambda}; return ");
        let direct = format!("{prefix}f({args}); }}");
        let intrinsic = format!("{prefix}f.call({args}); }}");
        let direct_wasm =
            atto_compiler::compile(&direct).unwrap_or_else(|e| panic!("{direct}: {e}"));
        let intrinsic_wasm =
            atto_compiler::compile(&intrinsic).unwrap_or_else(|e| panic!("{intrinsic}: {e}"));
        assert_eq!(
            direct_wasm, intrinsic_wasm,
            "intrinsic must not introduce guest machinery"
        );
    }
    let prefix =
        "type F=(int,int)=>int; pub fnc main():int { const F f=|int a,int b| :int -> a+b; return ";
    rejects(&format!("{prefix}f.call(20); }}"), "E_ARITY");
    rejects(&format!("{prefix}f.call(0,20,22); }}"), "E_ARITY");
    rejects(&format!("{prefix}f.call(20,true); }}"), "E_TYPE");
    rejects(&format!("{prefix}f.bind(20); }}"), "E_UNSUPPORTED");
}

#[test]
fn immediate_typed_apply_is_byte_identical_to_direct_invocation() {
    for (signature, lambda, args, tuple) in [
        (
            "(int,int)=>int",
            "|int a,int b| :int -> a+b",
            "20,22",
            "(20,22)",
        ),
        (
            "(int,bool)=>int",
            "|int a,bool b| :int -> a+2",
            "40,true",
            "(40,true)",
        ),
        ("(int)=>int", "|int a| :int -> a+2", "40", "(40,)"),
        ("()=>int", "|| :int -> 42", "", "()"),
    ] {
        let prefix =
            format!("type F={signature}; pub fnc main():int {{ const F f={lambda}; return ");
        let direct = format!("{prefix}f({args}); }}");
        let call = format!("{prefix}f.call({args}); }}");
        let apply = format!("{prefix}f.apply({tuple}); }}");
        let expected = atto_compiler::compile(&direct).unwrap_or_else(|e| panic!("{direct}: {e}"));
        assert_eq!(expected, atto_compiler::compile(&call).unwrap(), "{call}");
        assert_eq!(expected, atto_compiler::compile(&apply).unwrap(), "{apply}");
    }
}

#[test]
fn immediate_apply_rejects_unproven_operands_and_wrong_signature() {
    let prefix =
        "type F=(int,int)=>int; pub fnc main():int { const F f=|int a,int b| :int -> a+b; return ";
    for (expr, code) in [
        ("f.apply((20,))", "E_ARITY"),
        ("f.apply((20,22,0))", "E_ARITY"),
        ("f.apply((20,true))", "E_TYPE"),
        ("f.apply(20,22)", "E_ARITY"),
        ("f.apply((20))", "E_UNSUPPORTED"),
        ("f.apply([20,22])", "E_UNSUPPORTED"),
        ("f.apply((20+0,22))", "E_UNSUPPORTED"),
        ("f.apply(tuple(20,22))", "E_UNSUPPORTED"),
    ] {
        rejects(&format!("{prefix}{expr}; }}"), code);
    }
}
