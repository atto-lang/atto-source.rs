use atto_compiler::compile;
const SOURCE: &str = include_str!("fixtures/pass/180-standalone-state-critical.atto");
#[test]
fn short_state_intrinsics_emit_identical_scalar_guest() {
    let canonical = compile(SOURCE).unwrap();
    for (write, read) in [("state_w", "state_ro"), ("handle_state_w", "handle_state_ro"),
                          ("self.state_w", "self.state_ro"), ("self.handle_state_w", "self.handle_state_ro")] {
        let variant = SOURCE.replace("handle_state(critical |", &format!("{write}(|"))
            .replace("handle_state(critical-write |", &format!("{write}(|"))
            .replace("handle_state(critical-read |", &format!("{read}(|"));
        assert_eq!(compile(&variant).unwrap(), canonical);
    }
}
#[test]
fn alias_modes_and_shadowing_fail_closed() {
    for variant in [
        SOURCE.replace("handle_state(critical |", "state_ro(|"),
        SOURCE.replace("handle_state(critical-read |", "state_w(|"),
        SOURCE.replace("pub increment(int amount)", "pub increment(int state_ro)"),
        SOURCE.replace("pub increment(int amount)", "pub state_w(int amount)"),
        SOURCE.replace("handle_state(critical |s|", "state_w(|state_ro|"),
        SOURCE.replace("handle_state(critical |s|", "state_w(|s|").replace("s.count + amount", "state_ro(|r| -> r.count)"),
    ] {
        assert!(compile(&variant).is_err(), "unexpectedly accepted {variant}");
    }
}
