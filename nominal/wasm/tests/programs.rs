//! Compiles each program in `programs/`, runs it in Node and compares what it
//! printed. The `.out` files were written by the native LLVM compiler for the
//! same source; `trap` as the last line means that the program must fail there.
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::Command;

fn folder(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join(name)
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

fn sources(name: &str) -> Vec<PathBuf> {
    let mut sources: Vec<PathBuf> = std::fs::read_dir(folder(name))
        .expect(name)
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "atto"))
        .collect();
    sources.sort();
    sources
}

fn prints_what_it_should(name: &str, at_least: usize) {
    let sources = sources(name);
    assert!(sources.len() >= at_least, "only {} programs", sources.len());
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
    let source = folder("programs").join("interfaces.atto");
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
    for name in ["typed-ask", "correlated", "stopped", "deadline", "mailbox"] {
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
    ] {
        assert!(
            compile(&fixtures.join(format!("{name}.atto")))
                .unwrap_err()
                .contains("E_NOMINAL_SOURCE"),
            "{name}"
        );
    }
}

#[test]
fn programs_print_what_the_native_compiler_prints() {
    prints_what_it_should("programs", 22);
}

#[test]
fn programs_that_wait_print_what_the_native_compiler_prints() {
    prints_what_it_should("waits", 26);
}

/// What the first lines of a program from atto-source.llvm say about `word`.
fn said<'a>(source: &'a str, word: &str) -> Vec<&'a str> {
    let start = format!("// {word}: ");
    source.lines().filter_map(|line| line.strip_prefix(&start)).collect()
}

/// A line such as `NAME=a\xffb`, where `\xff` is a byte.
fn variable(line: &str) -> (OsString, OsString) {
    let (name, value) = line.split_once('=').expect("a variable");
    let mut parts = value.split("\\x");
    let mut bytes = parts.next().expect("a first part").as_bytes().to_vec();
    for part in parts {
        bytes.push(u8::from_str_radix(&part[..2], 16).expect("a byte"));
        bytes.extend(&part.as_bytes()[2..]);
    }
    (name.into(), OsString::from_vec(bytes))
}

/// Runs a program once for each line of options, every time in a new folder. `before` and `after` run there too. Lines of
/// `order` come in that order, with others in between; `says` is somewhere and `never` nowhere.
fn runs_as_it_says(source: &Path) {
    let name = source.file_stem().and_then(|name| name.to_str()).expect("a name");
    let text = std::fs::read_to_string(source).expect("source");
    let unique = format!("granted-{name}-{}", std::process::id());
    let place = Path::new(env!("CARGO_TARGET_TMPDIR")).join(unique);
    std::fs::create_dir(&place).expect("a new folder");
    let module = place.join("program.wasm");
    std::fs::write(&module, compile(source).expect("compiles")).expect("module");
    let runs = said(&text, "flags");
    for (number, options) in runs.iter().chain(runs.is_empty().then_some(&"")).enumerate() {
        let folder = place.join(number.to_string());
        std::fs::create_dir(&folder).expect("a new folder");
        let shell = |word: &str| {
            let script = said(&text, word).join("\n");
            let done = Command::new("bash")
                .args(["-euo", "pipefail", "-c", &script])
                .current_dir(&folder)
                .output();
            let done = done.expect("bash");
            assert!(done.status.success(), "{name}: {word}: {}", String::from_utf8_lossy(&done.stderr));
        };
        shell("before");
        // `--carriers 4` is about the threads of a native program.
        let options = options
            .split_whitespace()
            .filter(|word| word.starts_with("--") && *word != "--carriers");
        let done = Command::new("node")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../run.mjs"))
            .arg(&module)
            .args(options)
            .envs(said(&text, "env").into_iter().map(variable))
            .current_dir(&folder)
            .output()
            .expect("node");
        let printed = String::from_utf8(done.stdout).expect("text");
        let all = printed.clone() + &String::from_utf8_lossy(&done.stderr);
        let fails = !said(&text, "exit").is_empty();
        assert_eq!(!done.status.success(), fails, "{name}, run {number}: {all}");
        assert!(fails || printed.ends_with("42\n"), "{name}, run {number}: {all}");
        for order in said(&text, "order") {
            let mut lines = printed.lines();
            for wanted in order.split(" | ") {
                assert!(
                    lines.any(|line| line == wanted),
                    "{name}, run {number}: no {wanted:?} in its place in\n{all}"
                );
            }
        }
        // An error that nothing catches has no message here.
        for wanted in said(&text, "says").iter().filter(|wanted| !wanted.starts_with("FsError")) {
            assert!(all.contains(wanted), "{name}, run {number}: no {wanted:?} in\n{all}");
        }
        for wrong in said(&text, "never") {
            assert!(!all.contains(wrong), "{name}, run {number}: {wrong:?} in\n{all}");
        }
        shell("after");
    }
    std::fs::remove_dir_all(&place).expect("its own folder");
}

#[test]
fn files_are_read_and_written_where_the_options_allow_it() {
    let sources = sources("files");
    assert_eq!(sources.len(), 3);
    sources.iter().for_each(|source| runs_as_it_says(source));
}

#[test]
fn variables_are_read_where_the_options_allow_it() {
    let sources = sources("env");
    assert_eq!(sources.len(), 5);
    sources.iter().for_each(|source| runs_as_it_says(source));
}

#[test]
fn a_constant_from_the_environment_has_rules() {
    let sources = sources("env/reject");
    assert_eq!(sources.len(), 6);
    for source in sources {
        let text = std::fs::read_to_string(&source).expect("source");
        let error = compile(&source).expect_err("must be refused");
        assert!(error.contains(said(&text, "expect")[0]), "{}: {error}", source.display());
    }
}

/// A program that waits still does one thing at a time.
#[test]
fn what_would_run_beside_a_waiting_program_is_refused() {
    let later = "fnc only(int n): int { return n; }\n\
                 susp fnc later(): int { await process.sleep_async(1); return 1; }\n";
    for (name, body, what) in [
        (
            "task",
            "val work = task<int> { return await later(); }; return await work;",
            "a task or channel",
        ),
        ("thread", "return await thread.create(only, 1).run().join();", "a thread"),
    ] {
        let error = refusal(
            &format!("beside_{name}.atto"),
            &format!("{later}pub susp fnc main(): int {{ {body} }}\n"),
        );
        assert!(error.contains(&format!("E_NOMINAL_WASM_UNSUPPORTED: {what}")), "{name}: {error}");
    }
}

/// The host grants nothing by itself, and an option that it does not know stops it.
#[test]
fn an_unknown_option_is_an_error() {
    let source = folder("files").join("copy.atto");
    let module = Path::new(env!("CARGO_TARGET_TMPDIR")).join("files-options.wasm");
    std::fs::write(&module, compile(&source).expect("compiles")).expect("module");
    let host = Path::new(env!("CARGO_MANIFEST_DIR")).join("../run.mjs");
    for option in ["--allow-read", "--allow-read=../up", "--allow-write=/", "--allow-all"] {
        let done = Command::new("node").arg(&host).arg(&module).arg(option).output().expect("node");
        let errors = String::from_utf8_lossy(&done.stderr);
        assert!(!done.status.success() && errors.contains(option), "{option}: {errors}");
    }
}

/// Its turn ends before the sender goes on, so nothing could run while it waits.
#[test]
fn an_actor_of_a_program_cannot_wait() {
    let source = std::fs::read_to_string(folder("actor-api-v1").join("mailbox.atto")).expect("source");
    let wait = "susp receive(ActorMail<int> mail) -> void { await process.sleep_async(1);";
    let changed = source.replace("receive(ActorMail<int> mail) -> void {", wait);
    assert_ne!(source, changed);
    let error = refusal("waiting_actor.atto", &changed);
    assert!(error.contains("E_NOMINAL_WASM_UNSUPPORTED: an actor that waits"), "{error}");
}
