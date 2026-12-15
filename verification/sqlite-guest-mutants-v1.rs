//! Compiled negative controls for the real SQLite guest compiler and emitter.
use std::{env, fs, path::{Path, PathBuf}, process::{Command, Output}};

const CHECKER: [(&str, &str, &str, &str); 4] = [
    ("grant-and-instead-of-or", "if !disk||!fs_write", "if !disk&&!fs_write", "capability_matrix"),
    ("duplicate-bindings-allowed", "||self.bindings.contains_key(&n)", "", "immutable_bindings"),
    ("empty-required-string", "(!nonempty||!s.is_empty())", "(nonempty||!s.is_empty())", "fail_closed"),
    ("revision-overflow-boundary", "*n<i64::MAX as u64", "*n<=i64::MAX as u64", "immutable_bindings"),
];
const EMITTER: [(&str, &str, &str); 4] = [
    ("unsigned-negative-test", "0x42,0,0x53,0x20", "0x42,0,0x54,0x20"),
    ("and-instead-of-or", "0x51,0x72,0x04", "0x51,0x71,0x04"),
    ("max-not-equal", "0x51,0x72,0x04", "0x52,0x72,0x04"),
    ("wrong-invalid-status", "i32c(&mut body,7);body.extend([0x0f", "i32c(&mut body,4);body.extend([0x0f"),
];

fn checked(mut cmd: Command) {
    let status = cmd.status().expect("launch command");
    assert!(status.success(), "command failed: {cmd:?}, {status}");
}
fn timed(seconds: &str, program: &str) -> Command {
    let mut cmd = Command::new("timeout");
    cmd.args(["--kill-after=5s", seconds, program]);
    cmd
}
fn report(out: &Output) -> String {
    format!("{}\n{}\n{}", out.status, String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}
fn mutate(source: &str, name: &str, before: &str, after: &str) -> String {
    assert_eq!(source.matches(before).count(), 1, "{name}: mutation anchor changed");
    source.replacen(before, after, 1)
}
fn checker(checkout: &Path, module: &Path, source: &str, target: &str) -> Output {
    fs::write(module, source).expect("write compiler module");
    timed("180s", "cargo").args(["test", "--lib", target, "--", "--nocapture"])
        .current_dir(checkout).output().expect("execute compiler tests")
}
fn emitter(checkout: &Path, module: &Path, source: &str, scratch: &Path, observer: &Path) -> Output {
    fs::write(module, source).expect("write emitter module");
    let mut build = timed("180s", "cargo");
    build.args(["build", "--bin", "attoc"]).current_dir(checkout);
    checked(build);
    let guest = scratch.join("guest.wasm");
    if guest.exists() { fs::remove_file(&guest).expect("remove old artifact"); }
    let mut cli = timed("10s", checkout.join("target/debug/attoc").to_str().expect("UTF-8 path"));
    cli.args(["--sqlite-mutation-guest-v1", "--grant=SQLITE_DISK", "--grant=FILESYSTEM_WRITE"])
        .arg(scratch.join("fixture.atto")).arg("-o").arg(&guest);
    checked(cli);
    timed("20s", "node").arg(observer).arg(&guest).output().expect("observe emitted WASM")
}
fn main() {
    let args: Vec<_> = env::args_os().skip(1).collect();
    assert_eq!(args.len(), 3, "mode, source root, empty scratch directory");
    let mode = args[0].to_str().expect("mode");
    assert!(matches!(mode, "checker" | "emitter"));
    let root = fs::canonicalize(&args[1]).expect("source root");
    let scratch = fs::canonicalize(&args[2]).expect("scratch directory");
    assert!(fs::read_dir(&scratch).expect("scratch directory").next().is_none());
    let archive = scratch.join("source.tar");
    let checkout: PathBuf = scratch.join("checkout");
    fs::create_dir(&checkout).expect("new checkout");
    let mut git = timed("60s", "git");
    git.arg("-C").arg(&root).args(["archive", "--format=tar", "-o"]).arg(&archive).arg("HEAD");
    checked(git);
    let mut tar = timed("60s", "tar");
    tar.arg("-xf").arg(&archive).arg("-C").arg(&checkout);
    checked(tar);
    let rel = "src/sqlite_mutation_guest_v1.rs";
    let module = checkout.join(rel);
    let source = fs::read_to_string(root.join(rel)).expect("source");
    assert_eq!(fs::read_to_string(&module).expect("archive source"), source, "working source differs from archived HEAD");
    if mode == "checker" {
        let control = checker(&checkout, &module, &source, "sqlite_mutation_guest_v1::tests::");
        assert!(control.status.success() && String::from_utf8_lossy(&control.stdout).contains("4 passed"), "{}", report(&control));
        println!("PASS unmodified compiler-profile control");
        for (name, before, after, test) in CHECKER {
            let result = checker(&checkout, &module, &mutate(&source, name, before, after), &format!("sqlite_mutation_guest_v1::tests::{test}"));
            assert!(result.status.code() == Some(101) && String::from_utf8_lossy(&result.stdout).contains("1 failed") && String::from_utf8_lossy(&result.stderr).contains("panicked at"), "{name}: {}", report(&result));
            println!("REJECT {name}");
        }
        println!("PASS compiler mutation sensitivity: 4/4 strictly compiled mutants rejected");
    } else {
        let fixture = fs::read_to_string(root.join("tests/fixtures/sqlite-mutation-guest-v1.atto")).expect("fixture");
        let fixture = fixture.replace("main()", "main(int revision)").replace("0, \"hello\"", "revision, \"hello\"");
        assert!(fixture.contains("main(int revision)") && fixture.contains("revision, \"hello\""));
        fs::write(scratch.join("fixture.atto"), fixture).expect("write fixture");
        let observer = checkout.join("verification/sqlite-dynamic-guard-observer-v1.mjs");
        assert_eq!(fs::read(&observer).expect("archived observer"), fs::read(root.join("verification/sqlite-dynamic-guard-observer-v1.mjs")).expect("working observer"));
        let control = emitter(&checkout, &module, &source, &scratch, &observer);
        assert!(control.status.success() && String::from_utf8_lossy(&control.stdout).contains("GUARD_CASES 8204 failures 0"), "{}", report(&control));
        println!("PASS actual emitted WASM guard: 8204 signed i64 cases");
        for (name, before, after) in EMITTER {
            let result = emitter(&checkout, &module, &mutate(&source, name, before, after), &scratch, &observer);
            let stdout = String::from_utf8_lossy(&result.stdout);
            assert!(result.status.code() == Some(9) && stdout.contains("GUARD_MISMATCH"), "{name}: {}", report(&result));
            println!("REJECT {name} {}", stdout.lines().next().expect("mismatch"));
        }
        println!("PASS actual compiled emitter mutants: 4/4 rejected");
    }
}
