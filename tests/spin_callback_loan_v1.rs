//! Shared Spin callback source admission; real guest execution is a separate CI step.
use atto_compiler::{check, lexer, parser::Parser};

#[test]
fn shared_callback_corpus_frontend_observations() {
    let cases = [
        ("local-callback-suspension", "CHECK_ACCEPT", include_str!("fixtures/spin-callback-loan-v1/local-callback-suspension.atto")),
        ("direct-callback-execution", "GUEST_RESULT_42", include_str!("fixtures/spin-callback-loan-v1/direct-callback-execution.atto")),
        ("stored-signature-characterization", "CURRENT_JAVA_REJECT_TARGET_UNRESOLVED", include_str!("fixtures/spin-callback-loan-v1/stored-signature-characterization.atto")),
        ("nested-loan-storage", "SEMANTIC_REJECT", include_str!("fixtures/spin-callback-loan-v1/nested-loan-storage.atto")),
        ("captured-loan", "SEMANTIC_REJECT", include_str!("fixtures/spin-callback-loan-v1/captured-loan.atto")),
    ];
    let mut failures = Vec::new();
    for (id, expectation, source) in cases {
        let tokens = match lexer::lex(source) {
            Ok(tokens) => tokens,
            Err(e) => { failures.push(format!("{id}: lexical rejection: {e:?}")); continue; }
        };
        let parsed = match Parser::new(tokens).parse_program() {
            Ok(parsed) => parsed,
            Err(e) => { failures.push(format!("{id}: parse rejection: {e:?}")); continue; }
        };
        let checked = check::check(&parsed);
        match (expectation, checked) {
            ("CURRENT_JAVA_REJECT_TARGET_UNRESOLVED", Ok(_)) =>
                println!("SPIN_RUST_CHARACTERIZATION_ONLY|{id}|ACCEPT"),
            ("CURRENT_JAVA_REJECT_TARGET_UNRESOLVED", Err(e)) =>
                println!("SPIN_RUST_CHARACTERIZATION_ONLY|{id}|REJECT|{e:?}"),
            ("SEMANTIC_REJECT", Err(e)) if matches!(e.code, "E_BORROW" | "E_LIFETIME") =>
                println!("SPIN_RUST_OWNERSHIP_REJECT|{id}|{}", e.code),
            ("CHECK_ACCEPT" | "GUEST_RESULT_42", Ok(_)) =>
                println!("SPIN_RUST_CHECK_ACCEPT|{id}"),
            (_, Err(e)) => failures.push(format!("{id}: unexpected semantic diagnostic {e:?}")),
            (_, Ok(_)) => failures.push(format!("{id}: unexpected acceptance")),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
