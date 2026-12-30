//! Regression gate for merging the 2026-11 typed actor ingress compiler
//! into the later persistence-aware default-branch parser. Parse assertions
//! deliberately do not certify mailbox scheduling or TenantVM confinement.
use atto_compiler::ast::{ActorKind, ActorPersistenceMode};
use atto_compiler::{check, lexer, parser::Parser};

fn parse(source: &str) -> atto_compiler::ast::Program {
    Parser::new(lexer::lex(source).expect("lex"))
        .parse_program().expect("parse")
}
fn actor(decl: &str) -> atto_compiler::ast::ActorDecl {
    let source=format!("{decl}\npub fnc main(): int {{ return 0; }}");
    let mut program=parse(&source);
    assert_eq!(program.actors.len(),1);
    program.actors.remove(0)
}

#[test]
fn actor_kind_and_typed_payload_remain_distinct_after_mainline_merge() {
    let ordinary=actor("define actor Counter as receive(ActorMail<int> mail): void { return; } end");
    assert_eq!(ordinary.kind,ActorKind::Default);
    assert!(ordinary.receive.is_some());

    let serial=actor("define serial actor Counter as receive(ActorMail<int> msg): void { return; } end");
    assert_eq!(serial.kind,ActorKind::Serial);
    let recv=serial.receive.unwrap();
    assert_eq!(recv.payload, atto_compiler::ast::Type::Int);
    assert_eq!(recv.mail,"msg");

    let legacy=actor("serial actor Counter receive(ActorMail<bool> mail): void { return; } end");
    assert_eq!(legacy.kind,ActorKind::Serial);
    assert!(legacy.receive.is_some());
}

#[test]
fn newer_actor_persistence_qualifiers_survive_typed_receiver_merge() {
    let persisted=actor(
        "define persistent actor PersistentCounter as receive(ActorMail<int> mail): void { return; } end");
    assert_eq!(persisted.persistence,ActorPersistenceMode::Persistent);
    assert_eq!(persisted.kind,ActorKind::Default);

    let durable=actor(
        "define durable actor DurableCounter as receive(ActorMail<int> mail): void { return; } end");
    assert_eq!(durable.persistence,ActorPersistenceMode::Durable);
    assert_eq!(durable.kind,ActorKind::Default);
}

#[test]
fn unproved_shared_or_isolated_actors_cannot_lower_to_browser_wasm() {
    for (source, kind) in [
        ("define isolated actor Guest as receive(ActorMail<int> msg): void { return; } end", ActorKind::Isolated),
        ("define shared actor Guest as receive(ActorMail<int> msg): void { return; } end", ActorKind::Shared),
        ("define untrusted actor Guest as receive(ActorMail<int> msg): void { return; } end", ActorKind::Untrusted),
    ] {
        let source = format!("{source}\npub fnc main(): int {{ return 0; }}");
        let p = parse(&source);
        assert_eq!(p.actors[0].kind, kind);
        let e = check::check(&p).expect_err("unproved actor isolation must fail closed");
        assert_eq!(e.code, "E_UNSUPPORTED");
        assert_eq!(atto_compiler::compile(&source).unwrap_err().code, "E_UNSUPPORTED");
    }
    // Mixed modifiers and obsolete spellings cannot downgrade to ordinary actors.
    for declaration in [
        "define shared isolated actor Guest as receive(ActorMail<int> msg): void { return; } end",
        "define isoactor Guest as receive(ActorMail<int> msg): void { return; } end",
    ] {
        let source = format!("{declaration}\npub fnc main(): int {{ return 0; }}");
        assert!(atto_compiler::compile(&source).is_err());
    }
}

#[test]
fn reject_payload_only_handlers() {
    for param in ["msg: int", "msg: bool", "int msg", "msg"] {
        let src = format!("define actor B as receive({param}) -> void {{ return; }} end\npub fnc main(): int {{ return 0; }}");
        let error = atto_compiler::compile(&src).unwrap_err();
        assert_eq!(error.code, "E_TYPE");
        assert!(error.message.contains("ActorMail"));
    }
}

#[test]
fn actor_without_receive_is_rejected_except_at_pure_syntax_level() {
    let src="define actor Worker as end\npub fnc main(): int { return 0; }";
    let p=parse(src);
    assert!(p.actors[0].receive.is_none());
    assert_eq!(check::check(&p).unwrap_err().code,"E_TYPE");
}
