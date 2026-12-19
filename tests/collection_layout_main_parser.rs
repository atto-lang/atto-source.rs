//! Production parser/semantic type contracts, independent of the bounded
//! source-compiled guest specialization. Generic type support alone MUST NOT
//! admit unproved general-purpose allocation, borrowing or transport.

use atto_compiler::{
    ast::{Stmt, Type},
    check, lexer,
    parser::Parser,
};

fn parse(source: &str) -> atto_compiler::ast::Program {
    Parser::new(lexer::lex(source).expect("lex")).parse_program().expect("main parser")
}

#[test]
fn canonical_reordered_named_generics_share_one_type_identity() {
    let p = parse(
        r#"
        fnc main() -> int {
            let first: Array<Particle, layout=soa> = [];
            let second: Array<layout=soa, T=Particle> = [];
            let third: Array<T=Particle, layout=soa> = [];
            return 0;
        }
    "#,
    );
    assert_eq!(p.array_types.len(), 1, "reordering named args must not change type identity");
    assert_eq!(p.array_types[0].element, "Particle");
    assert_eq!(p.array_types[0].layout, atto_compiler::collection_layout_plan::Storage::Soa);
    let f = &p.funcs[0];
    for stmt in &f.body[..3] {
        let Stmt::Bind {
            ty: Some(Type::Array(i)), ..
        } = stmt
        else {
            panic!("missing typed Array")
        };
        assert_eq!(*i, 0);
    }
}

#[test]
fn default_aos_is_canonical_and_soa_aosoa_remain_distinct() {
    let p = parse(
        r#"
        fnc main() -> int {
            let x: Array<Particle> = [];
            let y: Array<T=Particle, layout=aos> = [];
            let z: Array<Particle, layout=soa> = [];
            let w: Array<Particle, layout=aosoa(16)> = [];
            return 0;
        }
    "#,
    );
    assert_eq!(p.array_types.len(), 3);
    let slots: Vec<u32> = p.funcs[0]
        .body
        .iter()
        .filter_map(|stmt| match stmt {
            Stmt::Bind {
                ty: Some(Type::Array(i)), ..
            } => Some(*i),
            _ => None,
        })
        .collect();
    assert_eq!(slots, [0, 0, 1, 2]);
}

#[test]
fn aosoa_min_and_max_power_of_two_widths_keep_distinct_type_identities() {
    let p = parse(
        r#"
        fnc main() -> int {
            let lo: Array<Particle, layout=aosoa(1)> = [];
            let hi: Array<Particle, layout=aosoa(1024)> = [];
            return 0;
        }
    "#,
    );
    assert_eq!(p.array_types.len(), 2, "lane width is part of the type identity");
    assert_eq!(p.array_types[0].layout, atto_compiler::collection_layout_plan::Storage::Aosoa(1));
    assert_eq!(p.array_types[1].layout, atto_compiler::collection_layout_plan::Storage::Aosoa(1024));
}

#[test]
fn nominal_element_is_checked_and_runtime_requires_proven_lowering() {
    let missing = parse("fnc main() -> int { let a: Array<Undefined,layout=soa> = []; return 0; }");
    assert_eq!(check::check(&missing).unwrap_err().code, "E_UNKNOWN_TYPE");
    let declared = parse(
        r#"
        define class Particle as end
        fnc main() -> int {
            let a: Array<Particle, layout=soa> = [];
            return 0;
        }
    "#,
    );
    assert_eq!(declared.array_types.len(), 1);
    let err = check::check(&declared).expect_err("general Array allocation requires proven storage and borrow checking");
    assert_eq!(err.code, "E_UNSUPPORTED");
    assert!(err.message.contains("general-purpose Array storage"));
}

#[test]
fn generic_errors_from_production_parser_match_guest_parser() {
    for (generic, expected) in [
        ("Array<Particle, layout=bogus>", "E_LAYOUT_VALUE"),
        ("Array<Particle, layout=aosoa(n)>", "E_LAYOUT_SIZE"),
        ("Array<Particle, layout=aosoa(0)>", "E_LAYOUT_SIZE"),
        ("Array<Particle, layout=aosoa(3)>", "E_LAYOUT_SIZE"),
        ("Array<Particle, layout=aosoa(7)>", "E_LAYOUT_SIZE"),
        ("Array<Particle, layout=aosoa(1023)>", "E_LAYOUT_SIZE"),
        ("Array<Particle, layout=aosoa(1025)>", "E_LAYOUT_SIZE"),
        ("Array<layout=soa, Particle>", "E_GENERIC_ORDER"),
        ("Array<Particle, layout=soa, layout=aos>", "E_GENERIC_DUP"),
        ("Array<Particle, bogus=soa>", "E_GENERIC_NAME"),
    ] {
        let source = format!("fnc main() -> int {{ let x: {generic} = []; return 0; }}");
        let err = Parser::new(lexer::lex(&source).unwrap()).parse_program().unwrap_err();
        assert_eq!(err.code, expected, "{generic}");
    }
}

#[test]
fn ordinary_compile_uses_production_nominal_resolver_not_token_preflight() {
    let missing = atto_compiler::compile("fnc main() -> int { let xs: Array<NeverDefined,layout=soa> = []; return 0; }")
        .expect_err("unknown nominal element must fail");
    assert_eq!(missing.code, "E_UNKNOWN_TYPE");

    let known = atto_compiler::compile(
        r#"
        define class Particle as end
        fnc main() -> int {
            let xs: Array<layout=soa, T=Particle> = [];
            return 0;
        }
    "#,
    )
    .expect_err("unproven general Array runtime must fail");
    assert_eq!(known.code, "E_UNSUPPORTED");
    assert!(known.message.contains("general-purpose Array storage"));

    let invalid = atto_compiler::compile("fnc main() -> int { let xs: Array<Particle,layout=aosoa(n)> = []; return 0; }")
        .expect_err("dynamic lane count must be rejected");
    assert_eq!(invalid.code, "E_LAYOUT_SIZE");
}

#[test]
fn array_like_text_does_not_trigger_generic_source_admission() {
    let ordinary = "fnc main() -> int { return 7; } // Array<Particle,layout=soa>";
    let wasm = atto_compiler::compile(ordinary).expect("comment must not authorize array lowering");
    assert_eq!(&wasm[..4], b"\0asm");
}


#[test]
fn canonical_aosoa_boundary_widths_are_distinct() {
    let p = parse("fnc main() -> int { let lo: Array<Particle, layout=aosoa(1)> = []; let hi: Array<Particle, layout=aosoa(1024)> = []; return 0; }");
    assert_eq!(p.array_types.len(), 2);
    assert_eq!(p.array_types[0].layout, atto_compiler::collection_layout_plan::Storage::Aosoa(1));
    assert_eq!(p.array_types[1].layout, atto_compiler::collection_layout_plan::Storage::Aosoa(1024));
}


#[test]
fn all_bounded_aosoa_widths_match_production_parser() {
    use atto_compiler::collection_layout_plan::Storage;
    for lanes in 0u16..=1025 {
        let source = format!(
            "fnc main() -> int {{ let x: Array<Particle, layout=aosoa({lanes})> = []; return 0; }}"
        );
        let result = Parser::new(lexer::lex(&source).unwrap()).parse_program();
        let expected = matches!(lanes, 1 | 2 | 4 | 8 | 16 | 32 | 64 | 128 | 256 | 512 | 1024);
        if expected {
            let program = result.unwrap();
            assert_eq!(program.array_types.len(), 1, "{lanes}");
            assert_eq!(program.array_types[0].layout, Storage::Aosoa(lanes), "{lanes}");
        } else {
            assert_eq!(result.unwrap_err().code, "E_LAYOUT_SIZE", "{lanes}");
        }
    }
}
