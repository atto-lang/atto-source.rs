//! Typed callable metadata is validated but does not enable first-class
//! source function types or Wasm indirect calls.
use atto_compiler::{
    ast::{Expr, ExprKind, Stmt, Type},
    check::{self, callable_ir::{CallableSignature, CallableTarget, TypedCallable}},
    lexer, parser::Parser, Pos,
};

fn parse_lambda(text: &str) -> Expr {
    let source = format!("pub fnc main(): int {{ val callback = {text}; return 0; }}");
    let program = Parser::new(lexer::lex(&source).expect("lex"))
        .parse_program().expect("lambda parsed");
    let Stmt::Bind { init, .. } = &program.funcs[0].body[0] else {
        panic!("expected callback binding")
    };
    assert!(matches!(init.kind, ExprKind::Lambda { .. }));
    init.clone()
}

#[test]
fn scalar_signature_supports_checked_contextual_lambda() {
    let lambda = parse_lambda("|n| : bool -> n < 4");
    let sig = CallableSignature::from_noncapturing(
        &lambda, Some(&[Type::Int]), Some(Type::Bool)).unwrap();
    assert_eq!(sig.params, [Type::Int]);
    assert_eq!(sig.result, Type::Bool);
    assert_eq!(sig.check_arguments(&[Type::Int], lambda.pos).unwrap(), Type::Bool);
}

#[test]
fn invocation_checks_arity_and_exact_types() {
    let p = Pos { line: 1, col: 1 };
    let sig = CallableSignature::scalar(vec![Type::Int, Type::Float], Type::Bool, p).unwrap();
    assert_eq!(sig.check_arguments(&[Type::Int], p).unwrap_err().code, "E_ARITY");
    assert_eq!(sig.check_arguments(&[Type::Int, Type::Int], p).unwrap_err().code, "E_TYPE");
    assert_eq!(sig.check_arguments(&[Type::Int, Type::Float], p).unwrap(), Type::Bool);
}

#[test]
fn scalar_signature_rejects_unsendable_or_unlowered_types() {
    let p = Pos { line: 1, col: 1 };
    assert_eq!(CallableSignature::scalar(vec![Type::Void], Type::Int, p).unwrap_err().code,
        "E_UNSUPPORTED_TYPE");
    assert_eq!(CallableSignature::scalar(vec![Type::Class(0)], Type::Int, p).unwrap_err().code,
        "E_UNSUPPORTED_TYPE");
    assert_eq!(CallableSignature::scalar(vec![Type::Int], Type::GeneratorInt, p).unwrap_err().code,
        "E_UNSUPPORTED_TYPE");
    assert_eq!(CallableSignature::scalar(vec![Type::Int; 33], Type::Int, p).unwrap_err().code,
        "E_SOURCE_LIMIT");
    assert!(CallableSignature::scalar(vec![], Type::Void, p).is_ok());
}

#[test]
fn wrong_contextual_annotation_and_captures_stay_rejected() {
    let lambda = parse_lambda("|n| : int -> n < 4");
    assert_eq!(CallableSignature::from_noncapturing(&lambda, Some(&[Type::Int]), None)
        .unwrap_err().code, "E_TYPE");
    let capture = parse_lambda("|n| -> n + outside");
    assert_eq!(CallableSignature::from_noncapturing(&capture, Some(&[Type::Int]), None)
        .unwrap_err().code, "E_CAPTURE");
}

#[test]
fn direct_target_is_index_bounded() {
    let p = Pos { line: 1, col: 1 };
    let sig = CallableSignature::scalar(vec![Type::Int], Type::Int, p).unwrap();
    let c = TypedCallable::checked(sig.clone(), CallableTarget::Direct { function_index: 1 }, p)
        .unwrap();
    assert_eq!(c.target(), CallableTarget::Direct { function_index: 1 });
    assert_eq!(c.signature(), &sig);
    assert_eq!(c.check_arguments(&[Type::Int], p).unwrap(), Type::Int);
    assert_eq!(TypedCallable::checked(sig, CallableTarget::Direct { function_index: 1024 }, p)
        .unwrap_err().code, "E_SOURCE_LIMIT");
}

#[test]
fn indirect_target_is_not_prematurely_executable() {
    let p = Pos { line: 1, col: 1 };
    let sig = CallableSignature::scalar(vec![Type::Int], Type::Int, p).unwrap();
    let intent = CallableTarget::Indirect {
        table_index: 1, generation: 7, type_index: 2
    };
    let err = TypedCallable::checked(sig, intent, p).unwrap_err();
    assert_eq!(err.code, "E_UNSUPPORTED", "{err}");
}

#[test]
fn integration_keeps_same_direct_lambda_function_indices() {
    let source = "pub fnc main(): int { val double = |n| : int -> n * 2; return double(21); }";
    let ast = Parser::new(lexer::lex(source).unwrap()).parse_program().unwrap();
    let typed = check::check(&ast).unwrap();
    assert_eq!(typed.funcs.len(), 2);
    assert_eq!(typed.funcs[1].name, "$lambda_0");
    assert_eq!(typed.funcs[1].params, [Type::Int]);
    let wasm = atto_compiler::compile(source).expect("direct lambda stays executable");
    assert_eq!(wasm, atto_compiler::compile(source).unwrap());
}

#[test]
fn passing_callable_as_value_remains_fail_closed() {
    let source = "pub fnc main(): int { val double = |n| -> n * 2; val alias = double; return 0; }";
    assert_eq!(atto_compiler::compile(source).unwrap_err().code, "E_UNSUPPORTED");
}


#[test]
fn checked_ir_boundary_revalidates_public_signature_fields() {
    let p = Pos { line: 1, col: 1 };
    let target = CallableTarget::Direct { function_index: 0 };
    for (params, result, code) in [
        (vec![Type::Void], Type::Int, "E_UNSUPPORTED_TYPE"),
        (vec![Type::Class(0)], Type::Int, "E_UNSUPPORTED_TYPE"),
        (vec![], Type::GeneratorInt, "E_UNSUPPORTED_TYPE"),
        (vec![Type::Int; 33], Type::Int, "E_SOURCE_LIMIT"),
    ] {
        let descriptor = CallableSignature { params, result };
        assert_eq!(TypedCallable::checked(descriptor, target, p).unwrap_err().code, code);
    }
}

#[test]
fn checked_ir_preserves_all_bounded_scalar_signature_shapes() {
    let p = Pos { line: 1, col: 1 };
    let scalar = [Type::Int, Type::Bool, Type::Float, Type::Str];
    let results = [Type::Int, Type::Bool, Type::Float, Type::Str, Type::Void];
    let mut tested = 0;
    for arity in 0..=4u32 {
        for ordinal in 0..4usize.pow(arity) {
            let params = (0..arity).map(|i| scalar[(ordinal / 4usize.pow(i)) % 4])
                .collect::<Vec<_>>();
            for result in results {
                let descriptor = CallableSignature::scalar(params.clone(), result, p).unwrap();
                let typed = TypedCallable::checked(descriptor.clone(),
                    CallableTarget::Direct { function_index: 0 }, p).unwrap();
                assert_eq!(typed.signature(), &descriptor);
                assert_eq!(typed.check_arguments(&params, p).unwrap(), result);
                for i in 0..params.len() {
                    let mut altered = params.clone();
                    altered[i] = scalar.iter().copied().find(|t| *t != params[i]).unwrap();
                    assert_eq!(typed.check_arguments(&altered, p).unwrap_err().code, "E_TYPE");
                }
                let mut extra = params.clone();
                extra.push(Type::Int);
                assert_eq!(typed.check_arguments(&extra, p).unwrap_err().code, "E_ARITY");
                tested += 1;
            }
        }
    }
    assert_eq!(tested, 1705);
}


#[test]
fn inferred_const_direct_callable_has_no_environment_in_checked_ir() {
    for binding in ["val", "const"] {
        for (head, args, params) in [
            ("-> 42", "", vec![]),
            ("|x| -> <int> x+1", "41", vec![Type::Int]),
            ("|x,y| -> (int) x*10+y", "4,2", vec![Type::Int, Type::Int]),
        ] {
            let source = format!("pub fnc main(): int {{ {binding} f = {head}; return f({args}); }}");
            let ast = Parser::new(lexer::lex(&source).unwrap()).parse_program().unwrap();
            let ir = check::check(&ast).unwrap_or_else(|d| panic!("{source}: {d}"));
            assert_eq!(ir.funcs.len(), 2, "{source}");
            assert_eq!(ir.funcs[1].name, "$lambda_0", "{source}");
            assert_eq!(ir.funcs[1].params, params, "{source}");
            assert_eq!(ir.funcs[1].ret, Type::Int, "{source}");
            assert!(!ir.heap && !ir.strings, "{source}: unexpected heap or string runtime");
            assert!(ir.imports.is_empty() && ir.tasks.is_empty(), "{source}");
            assert!(ir.actors.is_empty() && ir.generators.is_empty(), "{source}");
        }
    }
}

#[test]
fn immutable_scalar_capture_is_lifted_not_heap_allocated() {
    let source = "pub fnc main(): int { val offset = 2; val f = |x| -> x+offset; return f(40); }";
    let ast = Parser::new(lexer::lex(source).unwrap()).parse_program().unwrap();
    let ir = check::check(&ast).unwrap();
    assert_eq!(ir.funcs.len(), 2);
    assert_eq!(ir.funcs[1].params, [Type::Int, Type::Int]);
    assert_eq!(ir.funcs[1].ret, Type::Int);
    assert!(!ir.heap && !ir.strings);
    assert!(ir.imports.is_empty());
}

#[test]
fn immutable_capture_source_provenance_preserves_private_scalar_abi() {
    for (body, arity) in [
        ("const offset = 10; val f = |x| -> x+offset; return f(32);", 2),
        ("val offset = 2*5; val f = |x| -> x+offset; return f(32);", 2),
        ("const a = 10; val b = a+2; val f = |x| -> b+x; return f(30);", 2),
        ("const a = 20; const b = 3; val f = |x| -> b-a+x; return f(34);", 3),
        ("const offset = 10; val f = |x| -> offset+x+offset; return f(22);", 2),
        ("const x = 99; val f = |x| -> x+1; return f(41);", 1),
    ] {
        let source = format!("pub fnc main(): int {{ {body} }}");
        let ast = Parser::new(lexer::lex(&source).unwrap()).parse_program().unwrap();
        let ir = check::check(&ast).unwrap_or_else(|d| panic!("{source}: {d}"));
        assert_eq!(ir.funcs.len(), 2, "{source}");
        assert_eq!(ir.funcs[1].name, "$lambda_0", "{source}");
        assert_eq!(ir.funcs[1].params, vec![Type::Int; arity], "{source}");
        assert_eq!(ir.funcs[1].ret, Type::Int, "{source}");
        assert!(!ir.heap && !ir.strings, "{source}");
        assert!(ir.imports.is_empty() && ir.tasks.is_empty(), "{source}");
    }
}
