//! Narrow task ownership guard: a pending host request cannot carry a live
//! lexical loan without a separate pinned-frame and cancellation proof.
//! Immediately-ready scalar await is not a host request.
use atto_compiler::{borrow_export, compile};

const PREFIX: &str = "define class Payload as pub let int value = 42; end\nsusp fnc next_value(): int { return 1; }\n";

fn source(body: &str) -> String {
    format!("{PREFIX}pub susp fnc main(): int {{ {body} }}")
}

#[test]
fn live_shared_and_exclusive_loan_reject_pending_call() {
    for loan in ["borrow! owner", "borrow! mut owner"] {
        let program = source(&format!(
            "let mut owner = new Payload(); val view = {loan}; \
             val next = await next_value(); return view.value + next;"
        ));
        let error = compile(&program).expect_err("pending call must not retain live loan");
        assert_eq!(error.code, "E_LOAN_SUSPEND", "{error}");
    }
}

#[test]
fn pending_timer_rejects_live_loan() {
    let program = source(
        "let owner = new Payload(); val view = borrow! owner; \
         await sleeper(1ms); return view.value;",
    );
    let error = compile(&program).expect_err("pending timer must not retain live loan");
    assert_eq!(error.code, "E_LOAN_SUSPEND", "{error}");
}

#[test]
fn ready_scalar_await_does_not_require_pinned_loan() {
    let program = source(
        "let owner = new Payload(); val view = borrow! owner; \
         val next = await 0; return view.value + next;",
    );
    assert!(compile(&program).is_ok(), "ready scalar await is not a pending effect");
}

#[test]
fn ended_loan_does_not_block_pending_call() {
    let program = source(
        "let owner = new Payload(); let prior = 0; \
         block { val view = borrow! owner; set prior <- view.value; } \
         val next = await next_value(); return prior + next;",
    );
    assert!(compile(&program).is_ok(), "closed lexical loan must not block a task");
}

#[test]
fn pending_task_is_not_exported_as_complete_lexical_graph() {
    let program = source("val next = await next_value(); return next;");
    borrow_export::begin();
    let compiled = compile(&program);
    let records = borrow_export::finish();
    assert!(compiled.is_ok());
    let main = records.iter().find(|r| r.function == "main").unwrap();
    assert!(matches!(&main.mir, Err(reason) if reason.contains("pending suspension")));
}
