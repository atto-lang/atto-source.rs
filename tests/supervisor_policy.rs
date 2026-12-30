use atto_compiler::{
    compile,
    lexer::lex,
    v2::{self, ast::RestartStrategy, parse::Parser},
};

fn supervisor(block: &str) -> String {
    format!("define supervisor Workers as {block} end")
}

#[test]
fn policy_retains_strategy_and_budget_without_silent_execution() {
    for (name, expected) in [
        ("one_for_one", RestartStrategy::OneForOne),
        ("one_for_all", RestartStrategy::OneForAll),
        ("rest_for_one", RestartStrategy::RestForOne),
    ] {
        let source = supervisor(&format!("policy{{ strategy: #{name}, max_restarts: 3, within_ms: 10000 }}"));
        let tokens = lex(&source).unwrap();
        let program = Parser::new(tokens.clone()).parse_program().unwrap();
        let policy = program.objects[0].policy.unwrap();
        assert_eq!(policy.strategy, expected);
        assert_eq!((policy.max_restarts, policy.within_ms), (3, 10000));
        for err in [compile(&source).unwrap_err(), v2::compile(tokens).unwrap_err()] {
            assert_eq!(err.code, "E_UNSUPPORTED");
            assert!(err.message.contains("supervisor policy"));
        }
    }
}

#[test]
fn policy_is_order_independent_and_zero_disables_restarts() {
    let source = supervisor("policy{within_ms: 1, max_restarts: 0, strategy: #one_for_all,}");
    let program = Parser::new(lex(&source).unwrap()).parse_program().unwrap();
    assert_eq!(program.objects[0].policy.unwrap().max_restarts, 0);
}

#[test]
fn malformed_policies_fail_during_parsing() {
    let valid = "policy{strategy: #one_for_one, max_restarts: 3, within_ms: 10000}";
    for source in [
        supervisor(&valid.replace('{', "(").replace('}', ")")),
        supervisor(&valid.replace("#one_for_one", "#other")),
        supervisor(&valid.replace("#one_for_one", "one_for_one")),
        supervisor(&valid.replace("10000", "0")),
        supervisor(&valid.replace("10000", "9223372036854775808")),
        supervisor(&valid.replace("3", "-1")),
        supervisor(&valid.replace("3", "budget")),
        supervisor(&valid.replace("3", "3, max_restarts: 4")),
        supervisor(&valid.replace("max_restarts", "other")),
        supervisor(&valid.replace("max_restarts: 3,", "")),
        supervisor(&format!("{valid} {valid}")),
        format!("define actor A as {valid} end"),
    ] {
        assert!(Parser::new(lex(&source).unwrap()).parse_program().is_err(), "{source}");
        assert!(compile(&source).is_err(), "{source}");
    }
}

#[test]
fn v2_requires_explicit_mail() {
    for arg in ["int m", "m: int", "ActorMail<int> m"] {
        let src = format!("define actor Foo as receive({arg}) -> void {{}} end");
        assert_eq!(
            Parser::new(lex(&src).unwrap()).parse_program().is_ok(),
            arg.starts_with("ActorMail")
        );
    }
}

#[test]
fn supervisor_with_start_hook_and_child_restart_modes() {
    let source = supervisor(
        r#"
        policy{strategy: #rest_for_one, max_restarts: 3, within_ms: 10000}
        async on_start() -> void {
            await self.spawn_actor(Store(), restart: #permanent);
            await self.spawn_actor(Worker(), restart = #transient);
            await self.spawn_supervisor(Jobs(), restart: #temporary);
        }
    "#,
    );
    let program = Parser::new(lex(&source).unwrap()).parse_program().unwrap();
    assert!(program.objects[0].methods[0].suspends);
    assert_eq!(compile(&source).unwrap_err().code, "E_UNSUPPORTED");
    let invalid = source.replace("#permanent", "#unknown");
    assert!(Parser::new(lex(&invalid).unwrap()).parse_program().is_err());
}

#[test]
fn reserved_members_cannot_be_disguised_as_methods() {
    for member in [
        "pub receive(int n)",
        "fnc receive(int n)",
        "mtd receive(int n)",
        "suspends receive(int n)",
        "receive(ActorMail<int> m)",
    ] {
        let src = format!("define actor A as {member} {{}} end");
        assert!(Parser::new(lex(&src).unwrap()).parse_program().is_err(), "{src}");
        assert!(compile(&src).is_err(), "{src}");
    }
    for member in ["pub policy()", "fnc policy()", "mtd policy()", "fnc receive(int n)"] {
        let src = supervisor(&format!("{member} -> void {{}}"));
        assert!(Parser::new(lex(&src).unwrap()).parse_program().is_err(), "{src}");
    }
}

#[test]
fn restart_symbols_belong_to_direct_supervisor_spawn_calls() {
    for call in [
        "self.spawn_actor()",
        "self.spawn_actor(restart: #temporary)",
        "other.spawn_actor(A(), restart: #temporary)",
        "self.work(A(), restart: #temporary)",
        "work(A(), restart: #temporary)",
        "self.spawn_actor(A(), restart: #temporary, restart: #permanent)",
        "self.spawn_actor(A(), restart: 1)",
        "self.spawn_actor(A(), restart: #temporary, B())",
        "self.spawn_actor(A(restart: #temporary))",
    ] {
        let src = supervisor(&format!("async on_start() -> void {{ await {call}; }}"));
        assert!(Parser::new(lex(&src).unwrap()).parse_program().is_err(), "{src}");
    }
    let actor = "define actor A as receive(ActorMail<int> m) -> void { self.spawn_actor(A(), restart: #temporary); } end";
    assert!(Parser::new(lex(actor).unwrap()).parse_program().is_err());
}

#[test]
fn supervisor_authority_never_falls_back_to_plain_object_execution() {
    for prefix in ["define", "define pub", "pub define"] {
        for block in ["", "policy{ strategy: #one_for_one, max_restarts: 1, within_ms: 2 }"] {
            let source = format!("{prefix} supervisor S as {block} end\npub fnc main() -> int {{ return 0; }}");
            let tokens = lex(&source).unwrap();
            Parser::new(tokens.clone()).parse_program().unwrap();
            for error in [compile(&source).unwrap_err(), v2::compile(tokens).unwrap_err()] {
                assert_eq!(error.code, "E_UNSUPPORTED", "{source}");
                assert!(error.message.contains("supervisor"), "{error}");
            }
        }
    }
}

#[test]
fn truncated_and_duplicate_fields_have_local_diagnostics() {
    for key in ["strategy: #rest_for_one", "within_ms: 10", "max_restarts: 1"] {
        let src = supervisor(&format!("policy{{strategy: #one_for_one, within_ms: 1, max_restarts: 0,\n{key}}}"));
        let error = compile(&src).unwrap_err();
        assert_eq!(error.code, "E_DUPLICATE");
        assert_eq!(error.pos.line, 2);
    }
    let src = supervisor("policy{strategy: #one_for_one, max_restarts: 3, within_ms: 10000}");
    for (idx, _) in src.char_indices().skip(1) {
        assert!(lex(&src[..idx]).and_then(|tokens| Parser::new(tokens).parse_program()).is_err());
    }
}

#[test]
fn sealed_receive_markers_preserve_mailbox_dispatch() {
    for marker in ["", "mtd ", "susp ", "suspends "] {
        let src = format!("define actor A as {marker}receive(ActorMail<int> m) -> void {{}} end");
        let program = Parser::new(lex(&src).unwrap()).parse_program().unwrap();
        assert!(program.objects[0].receive.is_some());
        assert!(program.objects[0].methods.is_empty());
        let duplicate = src.replace(" end", " receive(ActorMail<int> m) -> void {} end");
        assert_eq!(
            Parser::new(lex(&duplicate).unwrap()).parse_program().unwrap_err().code,
            "E_DUPLICATE"
        );
    }
    let missing = "define actor A as end pub fnc main() -> int { return 0; }";
    for err in [compile(missing).unwrap_err(), v2::compile(lex(missing).unwrap()).unwrap_err()] {
        assert_eq!(err.code, "E_TYPE");
        assert!(err.message.contains("ActorMail"));
    }
}

#[test]
fn duplicate_supervisor_hooks_and_policy_boundaries() {
    let src = supervisor("async on_start() -> void {} on_start() -> void {}");
    assert_eq!(compile(&src).unwrap_err().code, "E_DUPLICATE");
    let src = supervisor("policy{within_ms: 9223372036854775807, strategy: /* comment */ #one_for_all, max_restarts: 0}");
    let p = Parser::new(lex(&src).unwrap()).parse_program().unwrap();
    assert_eq!(p.objects[0].policy.unwrap().within_ms, i64::MAX as u64);
    let non_policy = "pub fnc main() -> int { /* define supervisor S as policy{} end */ return 0; }";
    assert!(compile(non_policy).is_ok());
}
