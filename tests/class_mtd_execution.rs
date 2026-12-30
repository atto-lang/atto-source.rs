//! Class-only mtd linkage uses the production checked method path. Actor
//! receivers, namespaces and mutable loans are still rejected without guest
//! artifacts; no caller may infer general actor mtd execution from these tests.
use atto_compiler::compile;

const GOOD: &str = include_str!("fixtures/pass/173-class-mtd-executable.atto");

#[test]
fn concrete_immutable_class_mtd_emits_deterministic_guest_wasm() {
    let wasm = compile(GOOD).unwrap();
    assert_eq!(&wasm[0..8], b"\0asm\x01\0\0\0");
    assert_eq!(wasm, compile(GOOD).unwrap());
}

#[test]
fn actor_namespace_and_mutable_receivers_remain_unlowered() {
    for (source, code) in [
        ("define class C as end mtd (mut self: C) write() -> int :: 2 end pub fnc main(): int { return 0; }", "E_UNSUPPORTED"),
        ("use namespace x; define class C as end mtd (self: C) test() -> int :: 2 end pub fnc main(): int { return 0; }", "E_UNSUPPORTED"),
        ("declare actor A; mtd (self: A) read() -> int :: 2 end", "E_UNSUPPORTED"),
    ] {
        let d = compile(source).unwrap_err();
        assert_eq!(d.code, code, "{source}: {d}");
    }
}

#[test]
fn signature_duplicates_and_unsupported_types_reject_without_output() {
    for (source, code) in [
        ("define class C as foo(): int { return 1; } end mtd (self: C) foo() -> int :: 2 end", "E_DUPLICATE"),
        ("define class C as end mtd (self: C) weird(List<int> x) -> int :: 2 end", "E_UNSUPPORTED_TYPE"),
        ("define class C as end mtd (self: C) invalid() -> int :: true end pub fnc main(): int { return 0; }", "E_TYPE"),
    ] {
        let d = compile(source).unwrap_err();
        assert_eq!(d.code, code, "{source}: {d}");
    }
}

#[test]
fn immutable_class_mtd_rejects_mutation_alias_escape_and_inline_mutators() {
    for (source, expected) in [
        (
            "define class C as let int value = 1; end mtd (self: C) update() -> int { self.value = 2; return 2; } pub fnc main(): int { return 0; }",
            "E_OWNERSHIP"
        ),
        (
            "define class C as int value: 1; end mtd (self: C) leak() -> int :: val alias = self, 2 end pub fnc main(): int { return 0; }",
            "E_OWNERSHIP"
        ),
        (
            "define class C as int value: 1; mtd unsafe_call(): int { return 2; } end mtd (self: C) query() -> int :: self.unsafe_call() end pub fnc main(): int { return 0; }",
            "E_UNSUPPORTED"
        )
    ] {
        let d = compile(source).expect_err("immutable receiver mutation must be refused");
        assert_eq!(d.code, expected, "{source}: {d}");
    }
}

#[test]
fn grouped_methods_emit_the_same_wasm_as_explicit_receivers() {
    let grouped = GOOD
        .replacen("pub mtd (self: Counter)", "impl Counter as\npub mtd", 1)
        .replace("pub mtd (self: Counter)", "pub mtd")
        .replace("pub fnc main", "end\npub fnc main");
    assert!(grouped.contains("impl Counter as"));
    assert_eq!(compile(&grouped).unwrap(), compile(GOOD).unwrap());
    let split = grouped.replace("pub mtd double_value", "end\nimpl Counter as\npub mtd double_value");
    assert_eq!(compile(&split).unwrap(), compile(GOOD).unwrap());
}

#[test]
fn impl_preserves_owner_and_duplicate_checks() {
    for (extra, code) in [
        ("impl Missing as pub mtd read(): int { return 1; } end", "E_UNBOUND"),
        ("impl Counter as pub mtd get_value(): int { return 1; } end", "E_DUPLICATE"),
        ("impl Counter as pub mtd (self: Counter) read(): int { return 1; } end", "E_SYNTAX"),
        ("impl Counter as end", "E_SYNTAX"),
        ("impl Counter as fnc read(): int { return 1; } end", "E_SYNTAX"),
        ("impl Counter as mtd read(): int { return 1; }", "E_SYNTAX"),
    ] {
        let error = compile(&format!("{GOOD}\n{extra}")).unwrap_err();
        assert_eq!(error.code, code, "{extra}: {error}");
    }
}

#[test]
fn impl_struct_receiver_is_parsed_without_inventing_class_identity() {
    let src = "declare struct Point; impl Point as pub mtd zero(): int { return 0; } end";
    let tokens = atto_compiler::lexer::lex(src).unwrap();
    let headers = atto_compiler::target_syntax::parse_target_declarations(&tokens).unwrap();
    assert_eq!(headers.receivers[0].owner, "Point");
    assert!(compile(src).is_err());
}
