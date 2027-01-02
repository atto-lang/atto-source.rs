use atto_compiler::{compile, compile_with_error_exit_plan};
use atto_compiler::check::error_exit_plan_v1::{Exit, RootEvent};

#[test]
fn actual_checked_main_derives_reverse_release_and_move() {
    let source = r#"pub fnc main(): int {
        val Error a = Error("first");
        val Error b = Error("second");
        val Error c = take! a;
        return 42;
    }"#;
    let (bytes, p) = compile_with_error_exit_plan(source).unwrap();
    assert_eq!(bytes, compile(source).unwrap());
    let [RootEvent::Allocate { slot: a, .. }, RootEvent::Allocate { slot: b, .. },
        RootEvent::Transfer { source, dest }] = p.events.as_slice() else {
        panic!("unexpected root events: {:?}", p.events);
    };
    assert_eq!(source, a);
    assert_eq!(p.exit, Exit::Return);
    assert_eq!(p.release, vec![*dest, *b]);
}

#[test]
fn actual_checked_main_preserves_outgoing_root() {
    let source = r#"pub fnc main(): int {
        val Error a = Error("first");
        val Error b = Error("second");
        throw a;
    }"#;
    let (_, p) = compile_with_error_exit_plan(source).unwrap();
    let [RootEvent::Allocate { slot: a, .. }, RootEvent::Allocate { slot: b, .. }]
        = p.events.as_slice() else { panic!("unexpected plan") };
    assert_eq!(p.exit, Exit::ThrowRoot(*a));
    assert_eq!(p.release, vec![*b]);
}

#[test]
fn unsupported_control_flow_and_effects_emit_no_plan() {
    for source in [
        r#"pub fnc main(): int { val Error a = Error("x"); if true { return 1; } return 2; }"#,
        r#"pub fnc main(): int { val Error a = Error("x"); stdio.println(a.message); return 0; }"#,
        r#"pub fnc main(): int { try { throw Error("x"); } catch (Error e) { return 1; } }"#,
    ] {
        assert!(compile(source).is_ok(), "expected normal compilation: {source}");
        assert_eq!(compile_with_error_exit_plan(source).unwrap_err().code, "E_ERROR_EXIT_PLAN");
    }
}
