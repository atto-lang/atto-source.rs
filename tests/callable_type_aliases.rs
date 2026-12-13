//! Four equivalent callable typedef spellings, grouped inline types, and typed llambdas.
//! Source type acceptance must not accidentally enable first-class Wasm dispatch.
use atto_compiler::{
    ast::{ExprKind, Stmt, Type}, lexer, parser::Parser,
    check::callable_ir::CallableSignature,
};

fn parsed(src: &str) -> atto_compiler::ast::Program {
    Parser::new(lexer::lex(src).expect("lex")).parse_program()
        .unwrap_or_else(|e| panic!("{src}: {e}"))
}
fn bad_parse(src: &str) -> &'static str {
    Parser::new(lexer::lex(src).expect("lex")).parse_program()
        .expect_err("expected syntax/type error").code
}
const DEFINITIONS: &str = r#"
    type F1 = (int, int) => int;
    type F2 = fnc(int, int) => int;
    type F3 = fnc|int, int| => int;
    type F4 = |int, int| => int;
    type F5 = fnc(int, int) -> int;
    type F6 = F1;
"#;

#[test]
fn aliases_are_structurally_interned_across_all_spellings() {
    let src = format!("{DEFINITIONS}
        pub fnc main(): int {{
            const F1 a = |int x, int y| :int -> x + y;
            const F2 b = |x: int, y: int| :int -> x + y;
            const F3 c = |x: int, int y| :int -> x + y;
            const F4 d = |int x, int y| :int -> x + y;
            const F5 e = |x: int, y: int| :int -> x + y;
            const F6 f = |x: int, y: int| :int -> x + y;
            const ((int, int) => int) g = |x: int, y: int| :int -> x + y;
            return 0;
        }}");
    let p = parsed(&src);
    assert_eq!(p.type_names.len(), 1, "one structural signature, not six nominal types");
    let mut ty = None;
    for stmt in &p.funcs[0].body[..7] {
        let Stmt::Bind { ty: Some(t), init, .. } = stmt else { panic!("typed binding"); };
        assert!(matches!(init.kind, ExprKind::Lambda { .. }));
        assert!(matches!(t, Type::Callable(_)));
        if let Some(previous) = ty { assert_eq!(*t, previous); }
        ty = Some(*t);
    }
    let signature = CallableSignature::from_source_type(
        ty.unwrap(), &p.type_names, p.funcs[0].pos).unwrap();
    assert_eq!(signature.params, [Type::Int, Type::Int]);
    assert_eq!(signature.result, Type::Int);
    assert_eq!(signature.source_spelling(), "fnc(int,int)->int");
}

#[test]
fn lambda_parameter_annotations_are_preserved_not_discarded() {
    let p = parsed("pub fnc main(): int {
        val f = |int a, b: float| :float -> a + b;
        return 0;
    }");
    let Stmt::Bind { init, .. } = &p.funcs[0].body[0] else { panic!("binding"); };
    let ExprKind::Lambda { params, param_types, .. } = &init.kind else { panic!("lambda"); };
    assert_eq!(params, &["a", "b"]);
    assert_eq!(param_types, &[Some("int".to_owned()), Some("float".to_owned())]);
}

#[test]
fn mismatching_lambda_annotations_fail_before_wasm_gate() {
    for (parameter, expected) in [
        ("|a: bool, b: int| :int -> b", "E_TYPE"),
        ("|int a| :int -> a", "E_ARITY"),
        ("|int a, int b| :bool -> a + b", "E_TYPE"),
    ] {
        let src = format!("type Binary = (int,int)=>int;
            pub fnc main(): int {{ const Binary f = {parameter}; return 0; }}");
        let d = atto_compiler::compile(&src).expect_err("invalid callable must reject");
        assert_eq!(d.code, expected, "{parameter}: {d}");
    }
}

#[test]
fn well_typed_callable_values_still_fail_closed_without_indirect_dispatch() {
    let source = format!("{DEFINITIONS}
        pub fnc main(): int {{
            const F1 f = |int a, int b| :int -> a + b;
            return 0;
        }}");
    let d = atto_compiler::compile(&source).expect_err("no first-class ABI yet");
    assert_eq!(d.code, "E_UNSUPPORTED", "{d}");
    assert!(d.message.contains("indirect dispatch"), "{d}");
}

#[test]
fn malformed_and_unsupported_signatures_reject() {
    for source in [
        "type F = (int, void) => int;",
        "type F = (int) => Option<int>;",
        "type F = (int,int);",
        "type F = fnc|int,int| -> int;",
        "type F = (int,)=>int;",
        "type F = (int,int)=>int; type F = (bool)=>int;",
        "type F = (int,int)=>int; type int = F;",
        "type F = (int,int)=>int; type B = Missing;",
    ] {
        let code = bad_parse(source);
        assert!(matches!(code, "E_UNSUPPORTED_TYPE" | "E_SYNTAX" | "E_DUPLICATE"
            | "E_SEMICOLON"), "{source}: {code}");
    }
}

#[test]
fn existing_direct_lambda_wasm_path_remains_executable() {
    let source = "pub fnc main(): int {
        val add = |int a, b: int| :int -> a + b;
        return add(20, 22);
    }";
    let output = atto_compiler::compile(source).unwrap();
    assert!(output.starts_with(b"\0asm"));
}

#[test]
fn dotted_callable_spellings_preserve_structural_identity_and_arity() {
    for (params, expected) in [
        ("", vec![]),
        ("int", vec![Type::Int]),
        ("int,bool", vec![Type::Int, Type::Bool]),
    ] {
        let src = format!(
            "type A = ({params}). => int;\n\
             type B = ({params}). -> int;\n\
             type C = |{params}|. => int;\n\
             type D = |{params}|.->int;\n\
             pub fnc main(): int {{ return 0; }}"
        );
        let p = parsed(&src);
        assert_eq!(p.type_names.len(), 1, "{src}");
        let signature = CallableSignature::from_source_type(
            Type::Callable(0), &p.type_names, p.funcs[0].pos,
        ).unwrap();
        assert_eq!(signature.params, expected);
        assert_eq!(signature.result, Type::Int);
    }
}

#[test]
fn dotted_inline_and_named_types_share_one_identity() {
    let p = parsed("type F = |int|. => int;
        pub fnc main(): int {
            const F a = |x:int| :int -> x;
            const (int). -> int b = |x:int| :int -> x;
            const c: |int|.=>int = |x:int| :int -> x;
            return 0;
        }");
    assert_eq!(p.type_names.len(), 1);
    for stmt in &p.funcs[0].body[..3] {
        let Stmt::Bind { ty: Some(t), init, .. } = stmt else {
            panic!("expected typed callable binding");
        };
        assert_eq!(*t, Type::Callable(0));
        assert!(matches!(init.kind, ExprKind::Lambda { .. }));
    }
}

#[test]
fn dotted_marker_is_not_a_value_or_a_recovery_path() {
    for source in [
        "type F = (int). int;",
        "type F = (int).. => int;",
        "type F = |int|. -> ;",
        "type F = (int. => int;",
        "pub fnc main(): int { const x = (int). => int; return 0; }",
        "pub fnc main(): int { const x = |int|. -> int; return 0; }",
    ] {
        let _ = bad_parse(source);
    }
}

#[test]
fn wrapped_typed_lambda_headers_keep_parameter_annotations() {
    let p = parsed("pub fnc main(): int {
        val a = (|int x|) -> x;
        val b = (|x: int|) -> x;
        val c = (|int x, y: int|) -> x + y;
        val d = (|int x| -> x);
        return 0;
    }");
    for (i, stmt) in p.funcs[0].body[..4].iter().enumerate() {
        let Stmt::Bind { init, .. } = stmt else { panic!("expected binding"); };
        let ExprKind::Lambda { params, param_types, .. } = &init.kind else {
            panic!("expected lambda, not aggregate");
        };
        let expected = if i == 2 { 2 } else { 1 };
        assert_eq!(params.len(), expected);
        assert_eq!(param_types, &vec![Some("int".to_owned()); expected]);
    }
}

#[test]
fn wrapped_lambda_direct_call_compiles_without_erasing_types() {
    let source = "pub fnc main(): int {
        val add = (|int x, y: int|) -> x + y;
        return add(20, 22);
    }";
    let wasm = atto_compiler::compile(source).unwrap();
    assert!(wasm.starts_with(b"\0asm"));
}

#[test]
fn wrapped_typed_header_never_falls_back_to_entry_or_untyped_lambda() {
    for expression in [
        "(|int v|) => 3", "(|v: int|) => 3", "(|int v|). => 3",
        "(|v: int|). -> 3", "(|int v, int v|) -> 3",
        "(|v|) -> 3", "(|v,w|) -> 3", "(||) -> 3",
    ] {
        let source = format!("pub fnc main(): int {{ val f = {expression}; return 0; }}");
        let _ = bad_parse(&source);
    }
    for source in [
        "type F = (50). => int;", "type F = (50.0). => int;",
        "type F = |50|. -> int;", "type F = |50.0|. -> int;",
    ] {
        let _ = bad_parse(source);
    }
}

#[test]
fn value_identifiers_cannot_be_reused_as_wrapped_parameter_types() {
    for expression in ["(|m v|) -> 3", "(|v: m|) -> 3"] {
        let source = format!(
            "type F = (int). -> int;
             pub fnc main(): int {{ const m = 5; const F f = {expression}; return 0; }}"
        );
        let d = atto_compiler::compile(&source).expect_err("value name is not a type");
        assert_eq!(d.code, "E_UNSUPPORTED_TYPE", "{source}: {d}");
    }
}


// All explicit parameter-tuple spellings denote the same ordered scalar
// signature. These tests exercise the production lexer, parser and interner.
#[test]
fn zero_parameter_aliases_and_return_first_fnc_share_identity() {
    let p = parsed(r#"
        type A = () => int;
        type B = () -> int;
        type C = (). => int;
        type D = (). -> int;
        type E = ||. => int;
        type F = ||. -> int;
        type G = Fnc<int, ()>;
        type H = Fnc<int, .()>;
        type I = Fnc<int, (||)>;
        pub fnc main(): int { return 42; }
    "#);
    assert_eq!(p.type_names.len(), 1);
    let signature = CallableSignature::from_source_type(
        Type::Callable(0), &p.type_names, p.funcs[0].pos,
    ).unwrap();
    assert!(signature.params.is_empty());
    assert_eq!(signature.result, Type::Int);
}

#[test]
fn return_first_fnc_parameter_tuple_is_ordered_and_not_runtime_tuple() {
    let p = parsed(r#"
        type A = (int,bool). -> int;
        type B = |int,bool|. => int;
        type C = Fnc<int, (int,bool)>;
        type D = Fnc<int, .(int,bool)>;
        type E = Fnc<int, (|int,bool|)>;
        pub fnc main(): int { return 42; }
    "#);
    assert_eq!(p.type_names.len(), 1);
    let signature = CallableSignature::from_source_type(
        Type::Callable(0), &p.type_names, p.funcs[0].pos,
    ).unwrap();
    assert_eq!(signature.params, [Type::Int, Type::Bool]);
    assert_eq!(signature.result, Type::Int);
}

#[test]
fn zero_parameter_types_compile_without_runtime_storage() {
    for signature in [
        "() => int", "() -> int", "(). => int", "(). -> int",
        "||. => int", "||. -> int", "Fnc<int,()>",
        "Fnc<int,.()>", "Fnc<int,(||)>",
    ] {
        let source = format!("type D = {signature}; pub fnc main(): int {{ return 42; }}");
        let wasm = atto_compiler::compile(&source)
            .unwrap_or_else(|d| panic!("{signature}: {d}"));
        assert!(wasm.starts_with(b"\0asm"), "{signature}");
    }
}

#[test]
fn scalar_fnc_constructor_rejects_malformed_and_unrepresented_types() {
    for source in [
        "type D = Fnc<int>;",
        "type D = Fnc<int,int>;",
        "type D = Fnc<int,(),bool>;",
        "type D = Fnc<int,(int,)>;",
        "type D = Fnc<int,(|int|>;",
        "type D = Fnc<int,(void)>;",
        "type D = Fnc<Option<int>,()>;",
        "type D = Fnc<int,((||))>;",
        "type D = Fnc<int,. (|int|)>;",
        "type Fnc = (). -> int;",
    ] {
        assert!(matches!(bad_parse(source),
            "E_UNSUPPORTED_TYPE" | "E_SYNTAX" | "E_DUPLICATE" |
            "E_SEMICOLON" | "E_UNKNOWN_TYPE"), "{source}");
    }
}

#[test]
fn callable_adt_storage_fails_closed_until_typed_dispatch_exists() {
    // These are deliberate unsupported-profile controls, NOT a claim that
    // Option/Result of callable values are implemented.
    for ty in ["Option<D>", "Result<D,string>", "Result<int,D>"] {
        let src = format!(
            "type D = (). -> int; fnc probe({ty} x): int {{ return 42; }} \
             pub fnc main(): int {{ return 42; }}"
        );
        let error = atto_compiler::compile(&src).expect_err("no callable ADT ABI");
        assert_eq!(error.code, "E_UNSUPPORTED_TYPE", "{ty}: {error}");
    }
}
