use atto_compiler::compile;

#[test]
fn closed_int_match_binding_admits_exact_scalar_arms() {
    for source in [
        "pub fnc main(): int { val int chosen = match true over on true -> { val int local = 42; return local; } on false -> { return 7; } end; return chosen; }",
        "pub fnc main(): int { val chosen: int = match false over on true -> 7, on false -> 42 end; return chosen; }",
        "fnc choose(bool flag): int { val int local = 9; val int chosen = match flag over on true -> { val int local = 21; return local; } on false -> { val int local = 22; return local; } end; return chosen + local; } pub fnc main(): int { return choose(true) + choose(false); }",
    ] {
        let wasm = compile(source).unwrap_or_else(|e| panic!("unexpected denial: {:?}", e));
        assert!(wasm.starts_with(b"\0asm"));
    }
}

#[test]
fn closed_int_match_binding_rejects_incomplete_or_escaping_arms() {
    for source in [
        "pub fnc main(): int { val int chosen = match true over on true -> { return 42; } end; return chosen; }",
        "pub fnc main(): int { val int chosen = match true over on true -> { return false; } on false -> { return 7; } end; return chosen; }",
        "pub fnc main(): int { val int chosen = match true over on true -> { return 1; return 42; } on false -> { return 7; } end; return chosen; }",
        "pub fnc main(): int { val int chosen = match true over on true -> { let int local = 42; return local; } on false -> { return 7; } end; return chosen; }",
        "pub fnc main(): int { val int chosen = match true over on true -> { val int local = 42; } on false -> { return 7; } end; return chosen; }",
        "pub fnc main(): int { val int chosen = match true over on true -> { val int local = 42; return local; } on false -> { return 7; } end; return local; }",
    ] {
        assert!(compile(source).is_err(), "unexpected admission: {source}");
    }
}
