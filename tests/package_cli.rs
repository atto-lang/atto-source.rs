//! Native attoc CLI package mode and backwards-compatibility tests.
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);
struct Workspace {
    root: PathBuf,
}
impl Workspace {
    fn new() -> Self {
        let i = NEXT.fetch_add(1, Ordering::Relaxed);
        // macOS temp_dir() is reached through /var -> /private/var, and the
        // resolver refuses symlinked entry paths. Start from the canonical
        // directory so these tests exercise package mode, not the alias.
        let root = fs::canonicalize(std::env::temp_dir())
            .expect("canonical temporary directory")
            .join(format!("atto-cli-{}-{i}", std::process::id()));
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("lib")).unwrap();
        fs::write(
            root.join(".atto.pkg.toml"),
            "[package]\nname = \"cli_fixture\"\nversion = \"1.0.0\"\n",
        )
        .unwrap();
        fs::write(
            root.join("src/main.atto"),
            "use namespace main;\nimport module Math from \"+lib/math.atto\";\npub fnc main(): int { return Math.double(21); }",
        )
        .unwrap();
        fs::write(
            root.join("lib/math.atto"),
            "export pub[pkg] module Math;\ndefine module Math as\npub fnc double(int x): int { return x * 2; }\nend",
        )
        .unwrap();
        Self { root }
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn cli(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_attoc"))
        .args(args)
        .output()
        .expect("attoc CLI must spawn")
}

#[test]
fn package_mode_creates_real_wasm_instead_of_trusting_caller_identity() {
    let w = Workspace::new();
    let out = w.root.join("out.wasm");
    let result = cli(&[
        "--package-root",
        w.root.to_str().unwrap(),
        "--entry",
        "src/main.atto",
        "-o",
        out.to_str().unwrap(),
    ]);
    assert!(result.status.success(), "{:?}", String::from_utf8_lossy(&result.stderr));
    assert!(fs::read(out).unwrap().starts_with(b"\0asm\x01\0\0\0"));
}
#[test]
fn legacy_single_file_cli_still_compiles() {
    let w = Workspace::new();
    let source = w.root.join("one.atto");
    fs::write(&source, "pub fnc main(): int { return 42; }").unwrap();
    let result = cli(&[source.to_str().unwrap()]);
    assert!(result.status.success(), "{:?}", String::from_utf8_lossy(&result.stderr));
    assert!(result.stdout.starts_with(b"\0asm\x01\0\0\0"));
}
#[test]
fn bad_flag_combinations_fail_before_compilation() {
    let result = cli(&["--package-root", "somewhere", "--bad", "src/main.atto"]);
    assert_eq!(result.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&result.stderr).contains("usage:"));
}
#[test]
fn package_mode_rejects_untrusted_manifest_and_traversal_without_guest() {
    let w = Workspace::new();
    let out = w.root.join("out.wasm");
    let result = cli(&[
        "--package-root",
        w.root.to_str().unwrap(),
        "--entry",
        "../outside.atto",
        "-o",
        out.to_str().unwrap(),
    ]);
    assert_eq!(result.status.code(), Some(1));
    assert!(!out.exists(), "invalid package must not create output artifact");
    fs::write(
        w.root.join(".atto.pkg.toml"),
        "[package]\nname=\"cli_fixture\"\nversion=\"1.0.0\"\nversion=\"1.0.1\"",
    )
    .unwrap();
    let result = cli(&[
        "--package-root",
        w.root.to_str().unwrap(),
        "--entry",
        "src/main.atto",
        "-o",
        out.to_str().unwrap(),
    ]);
    assert_eq!(result.status.code(), Some(1));
    assert!(!out.exists(), "invalid manifest must not create output artifact");
}

#[test]
fn discovered_cli_package_root_compiles_and_matches_explicit_mode() {
    let w = Workspace::new();
    let entry = w.root.join("src/main.atto");
    let explicit = w.root.join("explicit.wasm");
    let automatic = w.root.join("auto.wasm");
    let a = cli(&[
        "--package-root",
        w.root.to_str().unwrap(),
        "--entry",
        "src/main.atto",
        "-o",
        explicit.to_str().unwrap(),
    ]);
    let b = cli(&["--package", entry.to_str().unwrap(), "-o", automatic.to_str().unwrap()]);
    assert!(a.status.success(), "{}", String::from_utf8_lossy(&a.stderr));
    assert!(b.status.success(), "{}", String::from_utf8_lossy(&b.stderr));
    assert_eq!(fs::read(explicit).unwrap(), fs::read(automatic).unwrap());
}
#[test]
fn discovered_cli_never_falls_back_to_untrusted_single_file_mode() {
    let w = Workspace::new();
    fs::remove_file(w.root.join(".atto.pkg.toml")).unwrap();
    let entry = w.root.join("src/main.atto");
    let output = w.root.join("unexpected.wasm");
    let result = cli(&["--package", entry.to_str().unwrap(), "-o", output.to_str().unwrap()]);
    assert_eq!(result.status.code(), Some(1));
    assert!(!output.exists());
}

#[test]
fn authenticated_cli_lock_digest_rejects_tampered_source() {
    use atto_compiler::sha256::hex_digest;
    let w = Workspace::new();
    let manifest = fs::read(w.root.join(".atto.pkg.toml")).unwrap();
    let mut lock = format!("[lock]\nmanifest_sha256=\"{}\"\n[files]\n", hex_digest(&manifest));
    for file in ["lib/math.atto", "src/main.atto"] {
        let contents = fs::read(w.root.join(file)).unwrap();
        lock.push_str(&format!("\"{file}\"=\"{}\"\n", hex_digest(&contents)));
    }
    fs::write(w.root.join(".atto.pkg.lock"), &lock).unwrap();
    let digest = hex_digest(lock.as_bytes());
    let output = w.root.join("verified.wasm");
    let cmd = || {
        cli(&[
            "--package-root",
            w.root.to_str().unwrap(),
            "--entry",
            "src/main.atto",
            "--trusted-lock-sha256",
            &digest,
            "-o",
            output.to_str().unwrap(),
        ])
    };
    let good = cmd();
    assert!(good.status.success(), "{}", String::from_utf8_lossy(&good.stderr));
    fs::remove_file(&output).unwrap();
    let tampered = fs::read_to_string(w.root.join("lib/math.atto")).unwrap().replace("x * 2", "x * 3");
    fs::write(w.root.join("lib/math.atto"), tampered).unwrap();
    let bad = cmd();
    assert_eq!(bad.status.code(), Some(1));
    assert!(!output.exists());
}


const PROJECT_V1: &str = r#"schema_version = "1"
[project]
name = "synthetic-parity-probe"
version = "0.1.0"
root = "."
[source]
roots = ["src"]
import_paths = []
[entrypoints]
main = "src/main.atto"
[build]
library_profile = "std"
"#;

#[test]
fn bounded_project_v1_package_matches_legacy_and_discovery() {
    let w = Workspace::new();
    let entry = w.root.join("src/main.atto");
    fs::write(&entry, "pub fnc main(): int { return 42; }").unwrap();
    let legacy = w.root.join("legacy.wasm");
    let explicit = w.root.join("project.wasm");
    let discovered = w.root.join("discovered.wasm");
    let args = |out: &std::path::Path| cli(&[
        "--package-root", w.root.to_str().unwrap(), "--entry", "src/main.atto", "-o",
        out.to_str().unwrap(),
    ]);
    assert!(args(&legacy).status.success());
    fs::write(w.root.join(".atto.pkg.toml"), PROJECT_V1.replace("synthetic-parity-probe", "cli_fixture").replace("0.1.0", "1.0.0")).unwrap();
    let result = args(&explicit);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let result = cli(&["--package", entry.to_str().unwrap(), "-o", discovered.to_str().unwrap()]);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let bytes = fs::read(legacy).unwrap();
    assert_eq!(bytes, fs::read(explicit).unwrap());
    assert_eq!(bytes, fs::read(discovered).unwrap());
}

#[test]
fn bounded_project_v1_rejects_unsupported_metadata_and_source_authority() {
    let w = Workspace::new();
    let out = w.root.join("rejected.wasm");
    for bad in [
        PROJECT_V1.replace("schema_version = \"1\"", "schema_version = \"2\""),
        PROJECT_V1.replace("root = \".\"", "root = \"..\""),
        PROJECT_V1.replace("roots = [\"src\"]", "roots = [\"src\", \"lib\"]"),
        PROJECT_V1.replace("import_paths = []", "import_paths = [\"../other\"]"),
        PROJECT_V1.replace("main = \"src/main.atto\"", "main = \"lib/math.atto\""),
        PROJECT_V1.replace("library_profile = \"std\"", "library_profile = \"custom\""),
        PROJECT_V1.replace("root = \".\"", ""),
        format!("{PROJECT_V1}\n[package]\nname = \"other\"\n"),
        PROJECT_V1.replace("root = \".\"", "root = \".\"\nroot = \".\""),
        PROJECT_V1.replace("name = \"synthetic-parity-probe\"", "name = \"../probe\""),
    ] {
        fs::write(w.root.join(".atto.pkg.toml"), &bad).unwrap();
        let result = cli(&["--package-root", w.root.to_str().unwrap(), "--entry", "src/main.atto", "-o", out.to_str().unwrap()]);
        assert_eq!(result.status.code(), Some(1), "{bad}");
        assert!(String::from_utf8_lossy(&result.stderr).contains("E_MANIFEST"), "{bad}");
        assert!(!out.exists());
    }
    fs::write(w.root.join(".atto.pkg.toml"), PROJECT_V1).unwrap();
    // Existing Workspace entry imports +lib/math.atto: the project profile
    // must not widen the declared src/ source authority.
    let result = cli(&["--package-root", w.root.to_str().unwrap(), "--entry", "src/main.atto", "-o", out.to_str().unwrap()]);
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&result.stderr).contains("E_IMPORT_PATH"));
    assert!(!out.exists());
    fs::write(w.root.join("src/alternate.atto"), "pub fnc main(): int { return 42; }").unwrap();
    let result = cli(&["--package", w.root.join("src/alternate.atto").to_str().unwrap(), "-o", out.to_str().unwrap()]);
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&result.stderr).contains("E_MANIFEST"));
    assert!(!out.exists());
}
