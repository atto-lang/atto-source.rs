//! The report that atto-borrow-checker.rs compares with the expected answers.
use std::path::Path;
use std::process::Command;

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";
const CLASS: &str = "define class C as pub let int n; pub constructor(int n) { self.n = n; } end\n\
    fnc eat(rebind C c): int { return c.n; }\n";

fn report(name: &str, source: &str) -> String {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).canonicalize().expect("folder").join(name);
    std::fs::write(&path, source).expect("write");
    atto_nominal_wasm::borrow_report(&path, COMMIT).expect("report")
}

#[test]
fn a_report_names_this_compiler_and_gives_the_verdict() {
    let fine = format!("{CLASS}pub fnc main(): int {{ val c = new C(1); return eat(take! c); }}\n");
    let accepted = report("report_accept.atto", &fine);
    let twice = format!("{CLASS}pub fnc main(): int {{ val c = new C(1); return eat(take! c) + eat(take! c); }}\n");
    let rejected = report("report_reject.atto", &twice);
    for rows in [&accepted, &rejected] {
        assert!(
            !rows.is_empty() && rows.lines().all(|row| row.contains(r#""backend":"rs""#)),
            "{rows}"
        );
        assert!(rows.contains(COMMIT), "{rows}");
    }
    let refused = r#""verdict":"reject""#;
    assert!(!accepted.contains(refused), "{accepted}");
    assert!(
        rejected.contains(refused) && rejected.contains("\"code\":\"E_MOVED\""),
        "{rejected}"
    );
}

#[test]
fn text_in_the_program_cannot_change_the_name() {
    let source = "pub fnc main(): int { val s = \"\\\"backend\\\":\\\"llvm\\\"\"; return s.length; }\n";
    let rows = report("report_text.atto", source);
    assert!(rows.lines().all(|row| row.matches(r#""backend":"rs""#).count() == 1), "{rows}");
}

#[test]
fn the_command_writes_a_new_file_only() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).canonicalize().expect("folder");
    let (source, output) = (folder.join("report_command.atto"), folder.join("report_command.jsonl"));
    std::fs::write(&source, "pub fnc main(): int { return 1; }\n").expect("write");
    let _ = std::fs::remove_file(&output);
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_atto-nominal-wasm"))
            .arg("--emit-borrow-report")
            .arg(&source)
            .arg("--out")
            .arg(&output)
            .args(["--compiler-git-sha", COMMIT])
            .output()
            .expect("run")
    };
    let first = run();
    assert!(first.status.success(), "{first:?}");
    assert!(std::fs::read_to_string(&output).expect("report").contains(r#""verdict":"accept""#));
    assert!(!run().status.success(), "an existing report must stay");
}
