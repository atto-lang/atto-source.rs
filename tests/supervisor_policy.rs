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
            await self.spawn_actor(Worker(), restart: #transient);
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
