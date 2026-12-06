use atto_compiler::compile;

const ACTOR: &str = r#"
define actor Counter as
  let int total = 0;
  receive(msg: int): void {
    val previous = handle_state(critical-read |s| -> s.total);
    handle_state(critical-write |s| -> {
      self.total = previous + msg;
    });
    return;
  }
  mtd increment(int delta): void {
    val previous = handle_state(critical-read |s| -> s.total);
    handle_state(critical-write |s| -> {
      self.total = previous + delta;
    });
    return;
  }
  mtd read_total(): int {
    return handle_state(critical-read |s| -> s.total);
  }
end
pub fnc main(): int {
  val counter = spawn Counter();
  counter.send(2);
  return 42;
}
"#;

#[test]
fn actor_receive_and_methods_accept_only_scoped_state_access() {
    let wasm = compile(ACTOR).expect("sealed actor state program must compile");
    assert_eq!(&wasm[..8], b"\0asm\x01\0\0\0");
}

#[test]
fn direct_actor_state_read_is_rejected_before_codegen() {
    let source = ACTOR.replace(
        "return handle_state(critical-read |s| -> s.total);",
        "return self.total;",
    );
    let error = compile(&source).expect_err("direct actor state read must fail");
    assert_eq!(error.code, "E_STATE_ACCESS");
}

#[test]
fn direct_actor_state_write_is_rejected_before_codegen() {
    let source = ACTOR.replace(
        "val previous = handle_state(critical-read |s| -> s.total);\n    handle_state(critical-write |s| -> {\n      self.total = previous + delta;\n    });",
        "self.total = helper(delta);",
    );
    let error = compile(&source).expect_err("direct actor state write must fail");
    assert_eq!(error.code, "E_STATE_BORROW");
}

#[test]
fn actor_state_scope_cannot_call_or_escape() {
    let call = ACTOR.replace(
        "self.total = helper(delta);",
        "self.total = helper(delta);",
    );
    assert!(compile(&call).is_err(), "calls are not admitted in write scopes");

    let nested = ACTOR.replace(
        "self.total = self.total + delta;",
        "handle_state(critical-write |inner| -> { self.total = delta; });",
    );
    assert!(compile(&nested).is_err(), "nested state leases must fail closed");

    let escape = ACTOR.replace(
        "self.total = self.total + delta;",
        "return;",
    );
    assert!(compile(&escape).is_err(), "early return must not escape a write lease");
}

#[test]
fn actor_state_read_cannot_be_rebound_as_a_lease_alias() {
    let source = ACTOR.replace(
        "return handle_state(critical-read |s| -> s.total);",
        "val snapshot = handle_state(critical-read |s| -> s.total); return snapshot;",
    );
    let wasm = compile(&source).expect("by-value scalar snapshot may outlive read scope");
    assert_eq!(&wasm[..8], b"\0asm\x01\0\0\0");
}
