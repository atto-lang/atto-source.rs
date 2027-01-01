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
        // Package discovery rejects symlink components, including macOS's /var alias.
        let temp_root = fs::canonicalize(std::env::temp_dir()).unwrap();
        let root = temp_root.join(format!("atto-cli-{}-{i}", std::process::id()));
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
    assert!(String::from_utf8_lossy(&result.stderr).contains("E_MANIFEST"));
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

#[test]
fn package_reports_bind_original_manifest_sources_in_every_build_mode() {
    use atto_compiler::borrow_export::{self, ReportContext};
    use atto_compiler::package_resolver::{compile_locked_snapshot, SnapshotSource};
    use atto_compiler::sha256::hex_digest;

    const SHA: &str = "a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0";
    const MAIN: &str = "import api from pkg '@org/project/package/provider';\r\npub fnc main(): int { return api.answer(); }\r\n";
    const PROVIDER: &str = "use namespace api;\r\nfnc helper(): int { return 42; }\r\npub fnc answer(): int { return api.helper(); }\r\n";
    let w = Workspace::new();
    let manifest = "[package]\nname = \"@org/project/package\"\nversion = \"1.0.0\"\n[namespaces]\napi = \"lib/math.atto\"\n[exports]\n\"provider\" = \"api\"\n";
    fs::write(w.root.join(".atto.pkg.toml"), manifest).unwrap();
    let entry = w.root.join("src/main.atto");
    let provider = w.root.join("lib/math.atto");
    fs::write(&entry, MAIN).unwrap();
    fs::write(&provider, PROVIDER).unwrap();
    let sources = [
        SnapshotSource {
            path: "lib/math.atto",
            source: PROVIDER,
        },
        SnapshotSource {
            path: "src/main.atto",
            source: MAIN,
        },
    ];
    let mut lock = format!("[lock]\nmanifest_sha256=\"{}\"\n[files]\n", hex_digest(manifest.as_bytes()));
    for unit in sources {
        lock.push_str(&format!("\"{}\"=\"{}\"\n", unit.path, hex_digest(unit.source.as_bytes())));
    }
    fs::write(w.root.join(".atto.pkg.lock"), &lock).unwrap();
    let trusted = hex_digest(lock.as_bytes());
    let root = w.root.to_str().unwrap();
    let explicit = ["--package-root", root, "--entry", "src/main.atto"];
    let locked = [explicit.as_slice(), &["--trusted-lock-sha256", &trusted]].concat();
    let discovered = ["--package", entry.to_str().unwrap()];

    let clean = cli(&explicit);
    assert!(clean.status.success(), "{}", String::from_utf8_lossy(&clean.stderr));
    assert!(clean.stdout.starts_with(b"\0asm"));
    let out = w.root.join("report.jsonl");
    let flags = ["--borrow-report", out.to_str().unwrap(), "--compiler-git-sha", SHA];
    let mut baseline = None;
    for mode in [&explicit[..], &discovered[..], &locked[..]] {
        let result = cli(&[mode, &flags].concat());
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        assert_eq!(result.stdout, clean.stdout);
        let report = fs::read_to_string(&out).unwrap();
        if let Some(previous) = &baseline {
            assert_eq!(&report, previous);
        } else {
            baseline = Some(report);
        }
    }
    let report = baseline.unwrap();
    let rows: Vec<_> = report.lines().collect();
    assert_eq!(rows.len(), 3);
    for (unit, expected_id, expected_count) in [(sources[0], 2, 2), (sources[1], 1, 1)] {
        let path = format!("\"sourcePath\":\"{}\"", unit.path);
        let digest = hex_digest(unit.source.as_bytes());
        let actual: Vec<_> = rows.iter().filter(|row| row.contains(&path)).collect();
        assert_eq!(actual.len(), expected_count, "{report}");
        assert!(actual
            .iter()
            .all(|row| row.contains(&format!("\"sourceSha256\":\"{digest}\",\"sourceUnitId\":{expected_id},"))));
    }
    assert!(rows[0].contains("_6_helper\""));
    assert!(rows[1].contains("_6_answer\""));

    borrow_export::begin();
    let snapshot = compile_locked_snapshot("src/main.atto", manifest, &lock, &trusted, &sources);
    let records = borrow_export::finish();
    assert_eq!(snapshot.unwrap(), clean.stdout);
    assert_eq!(
        borrow_export::report_lines(
            &records,
            &ReportContext {
                compiler_git_sha: SHA,
                source_sha256: "",
                source_path: "",
                case: None,
            }
        ),
        report
    );

    fs::write(&provider, PROVIDER.replace("42", "43")).unwrap();
    let denied = cli(&[locked.as_slice(), &flags].concat());
    assert_eq!(denied.status.code(), Some(1));
    assert!(denied.stdout.is_empty());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("E_LOCK_HASH"));
    let denied_report = fs::read_to_string(out).unwrap();
    assert!(denied_report.contains("\"mirUnavailable\":"));
    assert!(!denied_report.contains("\"mir\":"));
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
    let args = |out: &std::path::Path| {
        cli(&[
            "--package-root",
            w.root.to_str().unwrap(),
            "--entry",
            "src/main.atto",
            "-o",
            out.to_str().unwrap(),
        ])
    };
    assert!(args(&legacy).status.success());
    fs::write(
        w.root.join(".atto.pkg.toml"),
        PROJECT_V1
            .replace("synthetic-parity-probe", "cli_fixture")
            .replace("0.1.0", "1.0.0"),
    )
    .unwrap();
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
        let result = cli(&[
            "--package-root",
            w.root.to_str().unwrap(),
            "--entry",
            "src/main.atto",
            "-o",
            out.to_str().unwrap(),
        ]);
        assert_eq!(result.status.code(), Some(1), "{bad}");
        assert!(String::from_utf8_lossy(&result.stderr).contains("E_MANIFEST"), "{bad}");
        assert!(!out.exists());
    }
    fs::write(w.root.join(".atto.pkg.toml"), PROJECT_V1).unwrap();
    // Existing Workspace entry imports +lib/math.atto: the project profile
    // must not widen the declared src/ source authority.
    let result = cli(&[
        "--package-root",
        w.root.to_str().unwrap(),
        "--entry",
        "src/main.atto",
        "-o",
        out.to_str().unwrap(),
    ]);
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&result.stderr).contains("E_IMPORT_PATH"));
    assert!(!out.exists());
    fs::write(w.root.join("src/alternate.atto"), "pub fnc main(): int { return 42; }").unwrap();
    let result = cli(&[
        "--package",
        w.root.join("src/alternate.atto").to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
    ]);
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&result.stderr).contains("E_MANIFEST"));
    assert!(!out.exists());
}

/// macOS and Windows open `Lib.atto` for `lib.atto`; Linux does not. The same
/// source must be rejected everywhere, whether the disk finds the file or not.
#[test]
fn file_imports_are_portable_and_stay_in_their_package() {
    let ws = Workspace::new();
    let library = "pub fnc twice(int x): int { return x + x; }\n";
    for folder in ["src/deep", "src/dep"] {
        fs::create_dir_all(ws.root.join(folder)).unwrap();
        fs::write(ws.root.join(folder).join("lib.atto"), library).unwrap();
    }
    fs::write(ws.root.join("src/lib.atto"), library).unwrap();
    fs::write(
        ws.root.join("src/dep/.atto.pkg.toml"),
        "[package]\nname = \"dep\"\nversion = \"1.0.0\"\n",
    )
    .unwrap();
    let entry = ws.root.join("src/portable.atto");
    let out = ws.root.join("portable.wasm");
    // An empty reason means that the import works.
    for (source, reason) in [
        ("./lib.atto", ""),
        ("./deep/lib.atto", ""),
        ("./Lib.atto", "the name on disk is 'lib.atto'"),
        ("./Deep/lib.atto", "the name on disk is 'deep'"),
        ("./dep/lib.atto", "nested package 'src/dep'"),
        ("./none.atto", "NotFound"),
    ] {
        let accepted = reason.is_empty();
        let _ = fs::remove_file(&out);
        fs::write(
            &entry,
            format!("import fnc twice from \"{source}\";\npub fnc main(): int {{ return twice(21); }}\n"),
        )
        .unwrap();
        let result = cli(&[entry.to_str().unwrap(), "-o", out.to_str().unwrap()]);
        let error = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.success(), accepted, "{source}: {error}");
        assert!(error.contains(reason), "{source}: {error}");
        assert_eq!(out.exists(), accepted, "{source}: artifact");
    }
}

/// A folder with either manifest name is another package, also when a symlink
/// inside this package leads to it.
#[cfg(unix)]
#[test]
fn file_imports_do_not_enter_a_nested_package_through_a_symlink() {
    let ws = Workspace::new();
    let library = "pub fnc twice(int x): int { return x + x; }\n";
    for (folder, marker) in [("src/dep", ".atto.pkg.toml"), ("src/old", ".ores.pkg.toml")] {
        fs::create_dir_all(ws.root.join(folder).join("inner")).unwrap();
        fs::write(ws.root.join(folder).join("inner/lib.atto"), library).unwrap();
        fs::write(
            ws.root.join(folder).join(marker),
            "[package]\nname = \"dep\"\nversion = \"1.0.0\"\n",
        )
        .unwrap();
    }
    fs::create_dir_all(ws.root.join("src/own")).unwrap();
    fs::write(ws.root.join("src/own/lib.atto"), library).unwrap();
    for (target, link) in [("dep/inner", "to_dep"), ("own", "to_own")] {
        std::os::unix::fs::symlink(ws.root.join("src").join(target), ws.root.join("src").join(link)).unwrap();
    }
    let entry = ws.root.join("src/linked.atto");
    let out = ws.root.join("linked.wasm");
    for (source, accepted) in [
        ("./to_own/lib.atto", true),
        ("./to_dep/lib.atto", false),
        ("./dep/inner/lib.atto", false),
        ("./old/inner/lib.atto", false),
    ] {
        let _ = fs::remove_file(&out);
        fs::write(
            &entry,
            format!("import fnc twice from \"{source}\";\npub fnc main(): int {{ return twice(21); }}\n"),
        )
        .unwrap();
        let result = cli(&[entry.to_str().unwrap(), "-o", out.to_str().unwrap()]);
        let error = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.success(), accepted, "{source}: {error}");
        assert!(accepted || error.contains("nested package"), "{source}: {error}");
        assert_eq!(out.exists(), accepted, "{source}: artifact");
    }
}
