//! Current-main typed actor contract regression. No scheduler or ADT transport claim.
use atto_compiler::{ast::{ActorSendEffect, Type}, check, compile, lexer, parser::Parser};

const BASE: &str = "define actor Worker receives int sends never as receive(ActorMail<int> mail): void { return; } end\npub fnc main(): int { return 0; }";
fn parse(s: &str) -> atto_compiler::ast::Program {
    Parser::new(lexer::lex(s).unwrap()).parse_program().unwrap()
}

#[test]
fn explicit_never_remains_distinct_from_absence_and_void() {
    let parsed = parse(BASE);
    assert_eq!(parsed.actors[0].receives, Some(Type::Int));
    assert_eq!(parsed.actors[0].sends, Some(ActorSendEffect::Never));
    assert!(compile(BASE).unwrap().starts_with(b"\0asm"));
    let legacy = BASE.replace(" receives int sends never", "");
    assert_eq!(parse(&legacy).actors[0].sends, None);
    assert!(compile(&legacy).unwrap().starts_with(b"\0asm"));
    let bounded = BASE.replace("sends never", "sends bool");
    assert!(compile(&bounded).unwrap().starts_with(b"\0asm"));
    let mut forged = parsed;
    forged.actors[0].sends = Some(ActorSendEffect::Payload(Type::Void));
    assert_eq!(check::check(&forged).unwrap_err().code, "E_ACTOR_SEND_CONTRACT");
}

#[test]
fn header_handler_mismatch_and_invalid_clauses_do_not_emit_artifacts() {
    for (source, code) in [
        (BASE.replace("receives int", "receives bool"), "E_ACTOR_RECEIVES"),
        (BASE.replace("sends never", "sends void"), "E_ACTOR_SEND_CONTRACT"),
        (BASE.replace("sends never", "sends never sends int"), "E_ACTOR_CONTRACT"),
        (BASE.replace("receives int sends never", "sends never receives int"), "E_ACTOR_CONTRACT"),
        (BASE.replace("receives int", "receives never"), "E_ACTOR_RECEIVES"),
        (BASE.replace("receive(ActorMail<int> mail): void { return; }", ""), "E_ACTOR_RECEIVES"),
    ] {
        assert_eq!(compile(&source).unwrap_err().code, code, "{source}");
    }
}

#[test]
fn external_senders_are_not_constrained_by_destination_never() {
    let good = BASE.replace("return 0; }", "val w = spawn Worker(); w.send(42); return 0; }");
    assert!(compile(&good).unwrap().starts_with(b"\0asm"));
    let bad = good.replace("w.send(42)", "w.send(true)");
    assert_eq!(compile(&bad).unwrap_err().code, "E_TYPE");
}

#[test]
fn scalar_only_transport_is_preserved() {
    let bool_source = BASE.replace("receives int", "receives bool").replace("ActorMail<int>", "ActorMail<bool>");
    assert!(compile(&bool_source).unwrap().starts_with(b"\0asm"));
    // A variant without fields travels as its number. Text and an enum with
    // fields travel as bytes, which the module declares in a section of its own.
    let nominal = |variant: &str| compile(&format!("define enum Msg {{ {variant} }}\n{}",
        BASE.replace("receives int", "receives Msg").replace("ActorMail<int>", "ActorMail<Msg>")));
    assert!(nominal("Ready, Busy").unwrap().starts_with(b"\0asm"));
    let declares_bytes = |module: &[u8]| module.windows(18).any(|part| part == b"atto.mail_bytes.v1");
    assert!(!declares_bytes(&nominal("Ready, Busy").unwrap()));
    assert!(declares_bytes(&nominal("Ready, Busy { by: int }").unwrap()));
    let other = BASE.replace("receives int", "receives double").replace("ActorMail<int>", "ActorMail<double>");
    assert_eq!(compile(&other).unwrap_err().code, "E_UNSUPPORTED_TYPE");
    let mut forged = parse(BASE);
    forged.actors[0].receives = Some(Type::Bool);
    assert_eq!(check::check(&forged).unwrap_err().code, "E_ACTOR_RECEIVES");
}

#[test]
fn ordinary_helpers_are_checked_transitively() {
    let helpers = "fnc leaf(): void { val w = spawn Worker(); w.send(42); return; }\nfnc middle(): void { leaf(); return; }\n";
    let source = format!("{helpers}{}", BASE.replace("mail): void { return; }", "mail): void { middle(); return; }"));
    // No actor-originated spawn/initialization authority is certified in this
    // bounded profile. It must not return runnable Wasm for this contract.
    assert!(compile(&source).is_err());
    let unused = format!("{helpers}{BASE}");
    assert!(compile(&unused).unwrap().starts_with(b"\0asm"));
}

#[test]
fn nominal_actor_inbox_does_not_fall_back_to_scalar_mail() {
    // Same closed local nominal receiver shape as the JS compiler profile.
    // This frontend is still scalar-only; neither known tags nor a host
    // codec qualify nominal transport. No artifact may be emitted.
    let source = "define enum Work as Ready = 1 Run: int = 2 end\n\
define actor Worker receives Work sends never as\n\
receive(ActorMail<Work> mail): void {\n\
match mail.value over\n\
on Work.Ready -> { stdio.println(-7); }\n\
on Work.Run(number) -> { stdio.println(number); }\n\
end return; } end\n\
pub fnc main(): int { val worker = spawn Worker(); return 0; }";
    for candidate in [
        source.to_owned(),
        source.replace("receives Work", "receives int"),
        source.replace("ActorMail<Work>", "ActorMail<int>"),
        source.replace("Run: int = 2", "Run: int = 1"),
        source.replace("on Work.Run(number)", "on Other.Run(number)"),
        source.replace("on Work.Run(number) -> { stdio.println(number); }", ""),
    ] {
        assert!(compile(&candidate).is_err(), "unlowered nominal mailbox emitted Wasm");
    }
    let positive = "define actor Worker receives int sends never as receive(ActorMail<int> mail): void { return; } end\npub fnc main(): int { val worker = spawn Worker(); worker.send(42); return 0; }";
    assert!(compile(positive).unwrap().starts_with(b"\0asm"), "scalar positive control");
}

#[test]
fn explicit_contract_scalar_profile_and_ordinary_helper_controls() {
    for source in [
        BASE.replace("receives int sends never", "sends never"),
        BASE.replace("sends never", "sends int"),
        format!("fnc helper(): int {{ return 42; }}\n{}",
            BASE.replace("return 0; }", "return helper(); }")),
    ] {
        assert!(compile(&source).unwrap().starts_with(b"\0asm"), "{source}");
    }
    // An actor may call a function of its file. What the function sends counts
    // as sent by the actor.
    let ambient = format!("fnc helper(): int {{ return 42; }}\n{}",
        BASE.replace("mail): void { return; }", "mail): void { val value = helper(); return; }"));
    assert!(compile(&ambient).unwrap().starts_with(b"\0asm"));
    let legacy_missing = BASE.replace(" receives int sends never", "")
        .replace("receive(ActorMail<int> mail): void { return; }", "");
    assert_eq!(compile(&legacy_missing).unwrap_err().code, "E_TYPE");
    for (source, code) in [
        (BASE.replace("receives int", "receives void"), "E_ACTOR_RECEIVES"),
        // The contract code covers void and bound violations; a payload type
        // outside the verified mailbox profile is an unsupported type.
        (BASE.replace("sends never", "sends void"), "E_ACTOR_SEND_CONTRACT"),
        (BASE.replace("sends never", "sends string"), "E_UNSUPPORTED_TYPE"),
    ] {
        assert_eq!(compile(&source).unwrap_err().code, code, "{source}");
    }
}
