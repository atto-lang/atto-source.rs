//! Current-main integration candidate: actual compiler admission, not ADT mailbox lowering.
use atto_compiler::{ast::{ActorSendEffect, Type}, check, compile, lexer, parser::Parser};

const SRC: &str = include_str!("fixtures/pass/typed-actor-header-direct-v1.atto");
fn rejected(source: &str, code: &str) {
    let err = compile(source).expect_err("negative source must emit no guest");
    assert_eq!(err.code, code, "{err}");
    assert!(err.pos.line > 0 && err.pos.col > 0);
}
#[test]
fn both_existing_receiver_forms_keep_typed_headers() {
    let bytes = compile(SRC).expect("direct int ingress");
    assert!(bytes.starts_with(b"\0asm\x01\0\0\0"));
    assert_eq!(bytes, compile(SRC).unwrap());
    let envelope = SRC.replace("msg: int", "ActorMail<int> msg").replace("println(msg)", "println(msg.value)");
    assert!(compile(&envelope).is_ok());
    let boolean = envelope.replace("receives int", "receives bool")
        .replace("ActorMail<int>", "ActorMail<bool>").replace("send(42)", "send(true)");
    assert!(compile(&boolean).is_ok());
}
#[test]
fn malformed_or_mismatched_headers_fail_closed() {
    for header in ["receives int sends never sends int", "sends never receives int"] {
        rejected(&SRC.replace("receives int sends never", header), "E_ACTOR_CONTRACT");
    }
    rejected(&SRC.replace("receives int", "receives bool"), "E_ACTOR_RECEIVES");
    rejected(&SRC.replace("sends never", "sends void"), "E_ACTOR_SEND_CONTRACT");
    rejected(&SRC.replace("sends never", "sends string"), "E_UNSUPPORTED_TYPE");
    rejected("define actor Missing receives int as end\npub fnc main(): int { return 0; }", "E_ACTOR_RECEIVES");
}
#[test]
fn forged_void_effect_is_rejected_in_checker() {
    let mut p = Parser::new(lexer::lex(SRC).unwrap()).parse_program().unwrap();
    assert_eq!(p.actors[0].sends, Some(ActorSendEffect::Never));
    p.actors[0].sends = Some(ActorSendEffect::Payload(Type::Void));
    assert_eq!(check::check(&p).unwrap_err().code, "E_ACTOR_SEND_CONTRACT");
}
#[test]
fn nominal_and_nested_adt_inboxes_do_not_gain_scalar_wire_admission() {
    let nominal = format!("define enum Msg as Ready Stop end\n{}", SRC.replace("receives int sends never", "receives Msg")
        .replace("msg: int", "ActorMail<Msg> msg").replace("println(msg)", "println(msg.value)").replace("send(42)", "send(Msg.Ready)"));
    rejected(&nominal, "E_UNSUPPORTED_TYPE");
    let nested = SRC.replace("receives int", "receives Option<Result<int,string>>")
        .replace("msg: int", "ActorMail<Option<Result<int,string>>> msg");
    rejected(&nested, "E_UNSUPPORTED_TYPE");
}
#[test]
fn no_public_or_isolated_domain_admission_is_relaxed() {
    for prefix in ["define shared actor", "define untrusted actor", "define isoactor"] {
        rejected(&SRC.replace("define actor", prefix), "E_UNSUPPORTED");
    }
    rejected(&SRC.replace("define actor", "pub define actor"), "E_UNSUPPORTED");
}
#[test]
fn take_cannot_hide_under_scalar_ascription_or_expression() {
    for payload in ["take! value", "(take! value) + 1", "(take! value) as int"] {
        let s = SRC.replace("worker.send(42);", &format!("val value = 42; worker.send({payload});"));
        rejected(&s, "E_ACTOR_TRANSFER_UNSUPPORTED");
    }
    assert!(compile(SRC).is_ok(), "rejection must not poison subsequent compilation");
}
