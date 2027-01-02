use atto_nominal_source::check;

#[test]
fn broadcast_report_must_be_read_after_binding() {
    let source = r#"
define actor Fan receives int as
  state { val ActorTargets<int> targets; let int admitted = 0; }
  init(ActorTargets<int> edges): void using state.write {
    handle_state(critical-write |s| -> { s.targets = edges; });
  }
  receive(ActorMail<int> mail): void using state.read, state.write {
    val report = self.targets.broadcast(mail.value);
    USE_REPORT
  }
end
pub fnc main(): int { return 0; }
"#;
    let run = |tail| check(&source.replace("USE_REPORT", tail), &[]);
    for tail in ["", "return;", "if (mail.value eq 1) { return; }"] {
        let error = run(tail).unwrap_err();
        assert!(
            error.contains("E_UNUSED") && error.contains("DeliveryReport"),
            "{error}"
        );
    }
    run("handle_state(critical-write |s| -> { s.admitted = report.admitted_count; });").unwrap();
    run("if (report.admitted_count < report.count) { panic! Error(\"refused\"); }").unwrap();
}
