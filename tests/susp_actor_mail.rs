//! The typed-actor-bool-v1 contract distinguishes a handler qualifier from
//! actual suspension. No scheduler support inside receive is implied.
use atto_compiler::compile;

const FLAG: &str = r#"
define serial actor Flag receives bool sends never as
  state { let bool enabled = false; }
  susp receive(ActorMail<bool> mail): void {
    self.handle_state(critical-write |s| -> { s.enabled = mail.value; });
    stdio.println(self.handle_state(critical-read |s| -> s.enabled));
    return;
  }
end
pub susp fnc main(): int {
  val flag = spawn Flag();
  return 0;
}
"#;

#[test]
fn explicit_mail_contracts_with_susp_entry() {
    for prefix in ["susp receive", "suspends receive", "receive"] {
        let source = FLAG.replace("susp receive", prefix);
        assert!(compile(&source).unwrap().starts_with(b"\0asm"));
        let send = source.replace("return 0;", "flag.send(true); flag.send(false); return 0;");
        assert!(compile(&send).unwrap().starts_with(b"\0asm"));
    }
}

#[test]
fn rejects_invalid_contracts_before_emission() {
    for (before, after, expected) in [
        ("receives bool", "receives int", "E_ACTOR_RECEIVES"),
        ("sends never", "sends void", "E_ACTOR_SEND_CONTRACT"),
        ("sends never", "sends never sends int", "E_ACTOR_CONTRACT"),
        ("susp receive", "pub susp receive", "E_ACTOR"),
        ("return 0;", "flag.send(1); return 0;", "E_TYPE"),
    ] {
        let source = FLAG.replace(before, after);
        assert_eq!(compile(&source).unwrap_err().code, expected, "{source}");
    }
}

#[test]
fn actual_suspension_and_unaudited_effects_still_fail_closed() {
    for source in [
        FLAG.replace("return;", "await sleeper(1); return;"),
        FLAG.replace("return;", "val child = spawn Flag(); child.send(true); return;"),
        FLAG.replace("return 0;", "await sleeper(1); return 0;"),
        FLAG.replace("pub susp", "susp fnc other(): int { return 1; } pub susp"),
    ] {
        assert!(compile(&source).is_err(), "{source}");
    }
}
