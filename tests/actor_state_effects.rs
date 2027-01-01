//! `using state.read, state.write` on the callables of an actor
//! (atto-spec language/actor-attached-state-and-lifecycle-v1.md).
use atto_compiler::compile;

fn actor(receive: &str, method: &str) -> String {
    format!(
        "define actor Counter as\n  state {{ let int count = 0; }}\n  \
         bump(int by): void {method}{{ self.handle_state(critical-write |s| -> {{ s.count = s.count + by; }}); }}\n  \
         receive(ActorMail<int> mail): void {receive}{{\n    \
         self.bump(mail.value);\n    \
         stdio.println(self.handle_state(critical-read |s| -> s.count));\n  }}\nend\n\
         pub fnc main(): int {{ val c = spawn Counter(); c.send(1); return 0; }}\n"
    )
}

fn refused(receive: &str, method: &str) -> String {
    let error = compile(&actor(receive, method)).expect_err("must be refused");
    assert_eq!(error.code, "E_EFFECT", "{error:?}");
    error.message
}

#[test]
fn the_clause_does_not_change_the_program() {
    let plain = compile(&actor("", "")).expect("without the clause");
    for (receive, method) in [
        ("using state.read ", "using state.write "),
        ("using state.read, state.write ", "using state.write, state.read "),
    ] {
        assert!(plain == compile(&actor(receive, method)).expect("with the clause"));
    }
}

#[test]
fn a_guard_needs_the_effect_that_its_callable_declares() {
    assert!(refused("using state.write ", "").contains("critical-read requires 'using state.read'"));
    assert!(refused("", "using state.read ").contains("critical-write requires 'using state.write'"));
}

#[test]
fn only_read_and_write_can_be_named_once() {
    assert!(refused("using state.read, state.read ", "").contains("declared twice"));
    assert!(refused("using state.own ", "").contains("unknown state effect"));
}

#[test]
fn a_function_outside_an_actor_has_no_state_effect() {
    assert!(compile("pub fnc main(): int using state.read { return 0; }").is_err());
}
