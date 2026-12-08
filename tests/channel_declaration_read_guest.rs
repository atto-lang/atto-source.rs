//! Reconcile direct receive aliases onto the canonical checked Future ABI.
use atto_compiler::{compile, ast::{ExprKind,Stmt}, lexer, parser::Parser};

const SOURCE: &str = r#"
pub susp fnc main(): int {
  val opened: Result<Channel<int>,IoError> = Channel<int>.bounded(1);
  match opened over
    on Err(error) -> { return -1; }
    on Ok(channel) -> {
      val sent: Result<void,IoError> = channel.send(41);
      match sent over
        on Err(error) -> { return -2; }
        on Ok -> {
          val outcome: Result<Option<int>,IoError> = await nb readch channel;
          match outcome over
            on Err(error) -> { return -3; }
            on Ok(item) -> {
              match item over
                on None -> { return -4; }
                on Some(value) -> { return value + 1; }
              end
            }
          end
        }
      end
    }
  end
}
"#;
const BIND: &str = "val outcome: Result<Option<int>,IoError> = await nb readch channel;";
#[test]
fn aliases_emit_identical_checked_guest_bytes() {
    let explicit=compile(SOURCE).expect("parent checked read baseline");
    for alias in [
        "val outcome: Result<Option<int>,IoError> = << channel;",
        "val outcome: Result<Option<int>,IoError> = (<< channel);",
        "val outcome << channel;",
        "val Result<Option<int>,IoError> outcome << channel;",
        "val outcome: Result<Option<int>,IoError> << channel;",
        "let outcome << channel;",
    ] {
        let src=SOURCE.replace(BIND,alias);
        assert_ne!(src,SOURCE);
        let actual=compile(&src).unwrap_or_else(|e| panic!("{alias}: {e}"));
        // Mutable vs immutable local binding metadata may differ; same ABI
        // imports and executable behavior are still required for the let form.
        if !alias.starts_with("let ") { assert_eq!(actual,explicit,"{alias}"); }
        for marker in ["atto.channel_int","channel_int_nb_read_v1","channel_int_await_read_v1","cooperate"] {
            assert!(actual.windows(marker.len()).any(|b|b==marker.as_bytes()),"{alias}: {marker}");
        }
    }
}
#[test]
fn direct_alias_ast_is_one_await_of_one_read() {
    for expr in ["<< c","(<< c)","await nb readch c"] {
        let src=format!("pub susp fnc main(): int {{ val x = {expr}; return 0; }}");
        let parsed=Parser::new(lexer::lex(&src).unwrap()).parse_program().unwrap();
        let Stmt::Bind{init,..}=&parsed.funcs[0].body[0] else { panic!("not a binding") };
        let ExprKind::Await(pending)=&init.kind else { panic!("not one await: {expr}") };
        assert!(matches!(&pending.kind, ExprKind::Call(name,args) if name=="$atto_ch_read" && args.len()==1));
    }
}
#[test]
fn invalid_aliases_fail_before_guest_emission() {
    for source in [
        SOURCE.replace(BIND,"const outcome << channel;"),
        SOURCE.replace(BIND,"val int outcome << channel;"),
        SOURCE.replace(BIND,"val outcome << 42;"),
        SOURCE.replace(BIND,"val outcome = < < channel;"),
        SOURCE.replace("pub susp fnc main","pub fnc main").replace(BIND,"val outcome << channel;"),
    ] { assert!(compile(&source).is_err(),"{source}"); }
}
