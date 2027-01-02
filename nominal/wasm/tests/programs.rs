//! Compiles each program in `programs/`, runs it in Node and compares what it
//! printed. The `.out` files were written by the native LLVM compiler for the
//! same source; `trap` as the last line means that the program must fail there.
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/programs")
}

fn compile(source: &Path) -> Result<Vec<u8>, String> {
    atto_nominal_wasm::compile(&atto_nominal_source::parse_file(source)?)
}

fn run(source: &Path) -> Result<String, String> {
    let output = Path::new(env!("CARGO_TARGET_TMPDIR")).join(source.with_extension("wasm").file_name().expect("a file"));
    std::fs::write(&output, compile(source)?).map_err(|error| error.to_string())?;
    let host = Path::new(env!("CARGO_MANIFEST_DIR")).join("../run.mjs");
    let done = Command::new("node")
        .arg(host)
        .arg(&output)
        .output()
        .map_err(|error| error.to_string())?;
    let mut printed = String::from_utf8(done.stdout).map_err(|error| error.to_string())?;
    if !done.status.success() {
        let errors = String::from_utf8_lossy(&done.stderr);
        // A module that does not validate, or a missing host function, is not a trap.
        if !errors.contains("RuntimeError: ") {
            return Err(errors.into_owned());
        }
        printed += "trap\n";
    }
    Ok(printed)
}

#[test]
fn programs_print_what_the_native_compiler_prints() {
    let mut sources: Vec<PathBuf> = std::fs::read_dir(root())
        .expect("programs")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "atto"))
        .collect();
    sources.sort();
    assert!(sources.len() >= 22, "only {} programs", sources.len());
    let wrong: Vec<String> = sources
        .iter()
        .filter_map(|source| {
            let expected = std::fs::read_to_string(source.with_extension("out")).expect("expected output");
            let actual = run(source);
            (actual.as_ref() != Ok(&expected)).then(|| format!("{}: {actual:?}", source.display()))
        })
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Writes a program of its own and returns the compiler's answer.
fn refusal(name: &str, source: &str) -> String {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).canonicalize().expect("folder").join(name);
    std::fs::write(&path, source).expect("write");
    compile(&path).expect_err("must be refused")
}

#[test]
fn host_features_are_refused_by_name() {
    let error = refusal(
        "unique.atto",
        "pub fnc main(): int { stdio.println(process.unique_id()); return 0; }\n",
    );
    assert!(error.contains("E_NOMINAL_WASM_UNSUPPORTED: process.unique_id"), "{error}");
    for text in ["stdio.println(0.5);", "val text = to_string(0.5); stdio.println(text);"] {
        let error = refusal("double_text.atto", &format!("pub fnc main(): int {{ {text} return 0; }}\n"));
        assert!(error.contains("E_NOMINAL_WASM_UNSUPPORTED: a double as text"), "{text}: {error}");
    }
}

#[test]
fn output_is_the_same_every_time() {
    let source = root().join("interfaces.atto");
    assert_eq!(compile(&source), compile(&source));
}

/// The native runtime stops at 512 calls; here the engine's own stack is the limit.
#[test]
fn recursion_deeper_than_the_native_limit_runs() {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .canonicalize()
        .expect("folder")
        .join("deep.atto");
    let source = "fnc down(int n): int { if (n == 0) { return 0; } return 1 + down(n - 1); }\n\
                  pub fnc main(): int { return down(600); }\n";
    std::fs::write(&path, source).expect("write");
    assert_eq!(run(&path), Ok("600\n".into()));
}

#[test]
fn local_request_turns_return_their_own_receipts() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/actor-api-v1");
    for name in ["typed-ask", "correlated", "stopped", "deadline", "mailbox", "timers", "timer-after", "timer-periodic", "timer-idle"] {
        assert_eq!(run(&fixtures.join(format!("{name}.atto"))).unwrap(), "42\n", "{name}");
    }
    for name in [
        "reject-bare-handler",
        "reject-request-type",
        "reject-reply-type",
        "reject-timeout-type",
        "reject-timeout-positional",
        "reject-mailbox-zero",
        "reject-mailbox-drop",
        "reject-mailbox-duplicate",
        "reject-mailbox-type",
        "reject-timer-type",
        "reject-timer-name",
    ] {
        assert!(
            compile(&fixtures.join(format!("{name}.atto")))
                .unwrap_err()
                .contains("E_NOMINAL_SOURCE"),
            "{name}"
        );
    }
}
