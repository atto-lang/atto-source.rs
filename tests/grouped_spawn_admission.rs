//! Production parser fail-closed tests; not actor runtime support.
use atto_compiler::{lexer, parser::Parser};

fn parse(source: &str) -> Result<atto_compiler::ast::Program, atto_compiler::Diagnostic> {
    Parser::new(lexer::lex(source)?).parse_program()
}

#[test]
fn grouped_options_cannot_degrade_to_plain_spawn() {
    for expr in [
        "spawn Worker() with { schedule { max_parallelism = 2; affinity = sticky; } }",
        "spawn Worker() with { resources { heap_size = 64 * 1024 * 1024; stack_size = 65536; mailbox_capacity = 1024; } }",
        "spawn Worker() with { init { name = \"worker-1\"; seed = 42; } }",
        "spawn Worker() /* nested /* comment */ ok */ with { init {} }",
        "spawn Worker() with { unknown {} }",
        "spawn Worker() with { init {} init {} }",
    ] {
        let source = format!("pub fnc main(): int {{ let a = {expr}; return 0; }}");
        assert_eq!(parse(&source).unwrap_err().code, "E_SPAWN_OPTIONS_UNSUPPORTED", "{expr}");
    }
}

#[test]
fn legacy_spawn_and_inert_controls_remain_distinct() {
    for source in [
        "pub fnc main(): int { let a = spawn Worker(); return 0; }",
        "pub fnc main(): int { let s = \"spawn Worker() with {}\"; return 0; }",
        "pub fnc main(): int { /* spawn Worker() with {} */ return 0; }",
        "pub fnc main(): int { let with = 42; return with; }",
    ] {
        assert!(parse(source).is_ok(), "{source}");
    }
}

#[test]
fn awaited_spawn_still_fails_closed_at_existing_await_gate() {
    let source = "pub fnc main(): int { let a = await spawn Worker() with {}; return 0; }";
    assert!(parse(source).is_err());
}

#[test]
fn scheduling_options_never_degrade_to_default_spawn() {
    for expr in [
        "spawn Worker() with policy",
        "spawn Worker() with (policy)",
        "spawn Worker() with schedule(max_parallelism = 1)",
        "spawn Worker() with { affinity: Affinity.PinCpu(3) }",
        "spawn Worker() /* comment */ with policy",
        "spawn Worker() with",
    ] {
        let source = format!("pub fnc main(): int {{ let a = {expr}; return 0; }}");
        assert_eq!(parse(&source).unwrap_err().code, "E_SPAWN_OPTIONS_UNSUPPORTED", "{expr}");
    }
}

#[test]
fn task_scheduling_options_fail_before_unconfigured_task_ast() {
    for stmt in [
        "let f = task with { telemetry: true } { return 42; };",
        "let f = task with policy { return 42; };",
        "let f = await task with (policy) { return 42; };",
        "do task with { telemetry: true } {};",
        "do task with policy {};",
    ] {
        let source = format!("pub susp fnc main(): int {{ {stmt} return 0; }}");
        assert_eq!(parse(&source).unwrap_err().code, "E_TASK_OPTIONS_UNSUPPORTED", "{stmt}");
    }
}

#[test]
fn typed_and_inline_scheduling_requests_also_reject() {
    for stmt in [
        "let f = task<int> with { telemetry: true } { return 42; };",
        "let f = sync task with policy { return 42; };",
        "do task<int> with policy { return 42; };",
        "do sync task with policy {};",
    ] {
        let source = format!("pub susp fnc main(): int {{ {stmt} return 0; }}");
        assert!(parse(&source).is_err(), "{stmt}");
    }
}

#[test]
fn unrelated_with_tokens_and_existing_task_syntax_are_preserved() {
    for stmt in [
        "let with = 1;",
        "let s = \"task with policy { return 42; }\";",
        "/* task with policy {} */ let n = 1;",
        "let f = task { return 42; };",
        "do task {};",
    ] {
        let source = format!("pub susp fnc main(): int {{ {stmt} return 0; }}");
        assert!(parse(&source).is_ok(), "{stmt}");
    }
}

#[test]
fn empty_placement_clauses_preserve_legacy_parser_admission() {
    for stmt in [
        "let f = task with {} { return 42; };",
        "let f = task with { /* no options */ } { return 42; };",
        "let f = await task with {} { return 42; };",
        "do task with {} {};",
        "let a = spawn Worker() with {};",
    ] {
        let source = format!("pub susp fnc main(): int {{ {stmt} return 0; }}");
        assert!(parse(&source).is_ok(), "{stmt}");
    }
    for stmt in [
        "let f = task with {};",
        "let f = task with {,} { return 42; };",
        "let f = sync task with {} { return 42; };",
        "do sync task with {} {};",
        "let f = task<int> with {} { return 42; };",
    ] {
        let source = format!("pub susp fnc main(): int {{ {stmt} return 0; }}");
        assert!(parse(&source).is_err(), "{stmt}");
    }
    // An ordinary fnc may start a task, so the checker refuses this, not the
    // parser: main needs susp.
    for stmt in ["do task with {} {};", "do task {};"] {
        let source = format!("pub fnc main(): int {{ {stmt} return 0; }}");
        assert_eq!(atto_compiler::compile(&source).unwrap_err().code, "E_SUSPEND", "{stmt}");
    }
}
