//! Exercise the source-ID CLI, its sidecar, and the actual linked object.
#![cfg(target_os = "linux")]

use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

const SOURCE: &str = "pub fnc main(): int { return 42; }\n";
const REGISTRY: &str = r#"{
  "schema": "atto.telemetry.source-ids.v1",
  "routines": [{
    "id": "rid_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    "source": "main.atto",
    "symbol": "main():int"
  }],
  "sites": []
}"#;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "atto-source-id-pair-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        fs::write(path.join("main.atto"), SOURCE).unwrap();
        fs::write(path.join("registry.json"), REGISTRY).unwrap();
        Self(path)
    }

    fn compile(&self) -> Output {
        Command::new(env!("CARGO_BIN_EXE_attoc"))
            .current_dir(&self.0)
            .args([
                "--compile-with-source-ids",
                "main.atto",
                "registry.json",
                "main.atto",
                "main.o",
                "main.map.json",
            ])
            .output()
            .unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn source_id_cli_pair_links_and_executes_without_claiming_instrumentation() {
    let scratch = Scratch::new();
    let output = scratch.compile();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let object = scratch.0.join("main.o");
    let sidecar = scratch.0.join("main.map.json");
    let bytes = fs::read(&object).unwrap();
    let map_bytes = fs::read(&sidecar).unwrap();
    assert!(bytes.starts_with(b"\x7fELF"));
    let map: serde_json::Value = serde_json::from_slice(&map_bytes).unwrap();
    assert_eq!(
        map["functions"][0]["routine_id"],
        "rid_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    );
    assert_eq!(map["instrumentation_status"], "not_implemented");
    assert_eq!(map["sites"].as_array().unwrap().len(), 0);
    let link = Command::new("cc")
        .current_dir(&scratch.0)
        .args(["main.o", "-o", "guest"])
        .output()
        .unwrap();
    assert!(
        link.status.success(),
        "{}",
        String::from_utf8_lossy(&link.stderr)
    );
    let guest = Command::new(scratch.0.join("guest")).output().unwrap();
    assert_eq!(guest.status.code(), Some(42));
    // A second invocation must not overwrite either published artifact.
    assert!(!scratch.compile().status.success());
    assert_eq!(fs::read(&object).unwrap(), bytes);
    assert_eq!(fs::read(&sidecar).unwrap(), map_bytes);
    assert_eq!(
        fs::read_to_string(scratch.0.join("main.atto")).unwrap(),
        SOURCE
    );
}

#[test]
fn stale_registry_rejects_before_either_output_is_created() {
    let scratch = Scratch::new();
    let stale = REGISTRY.replace("main():int", "missing():int");
    fs::write(scratch.0.join("registry.json"), &stale).unwrap();
    assert!(!scratch.compile().status.success());
    assert!(!scratch.0.join("main.o").exists());
    assert!(!scratch.0.join("main.map.json").exists());
    assert_eq!(
        fs::read_to_string(scratch.0.join("registry.json")).unwrap(),
        stale
    );
}

fn compile_bundle(scratch: &Scratch) -> Output {
    Command::new(env!("CARGO_BIN_EXE_attoc"))
        .current_dir(&scratch.0)
        .args([
            "--compile-with-source-id-bundle",
            "main.atto",
            "registry.json",
            "main.atto",
            "bundle",
        ])
        .output()
        .unwrap()
}

fn no_bundle_staging(scratch: &Scratch) {
    for entry in fs::read_dir(&scratch.0).unwrap() {
        let name = entry.unwrap().file_name();
        assert!(!name.to_string_lossy().starts_with(".atto-source-id-"));
    }
}

fn verify_bundle(scratch: &Scratch) {
    let bundle = scratch.0.join("bundle");
    let bytes = fs::read(bundle.join("object.o")).unwrap();
    assert!(bytes.starts_with(b"\x7fELF"));
    let map: serde_json::Value =
        serde_json::from_slice(&fs::read(bundle.join("source-map.json")).unwrap()).unwrap();
    assert_eq!(
        map["functions"][0]["routine_id"],
        "rid_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    );
    assert_eq!(map["instrumentation_status"], "not_implemented");
    let binding = fs::read(bundle.join("binding.v1")).unwrap();
    let map_bytes = fs::read(bundle.join("source-map.json")).unwrap();
    let pin = oreslang_source_rs::bundle_binding::digest(&binding);
    assert!(oreslang_source_rs::bundle_binding::verify(
        &binding, &bytes, &map_bytes, &pin
    ));
    assert!(!oreslang_source_rs::bundle_binding::verify(
        &binding, &map_bytes, &bytes, &pin
    ));
    assert_eq!(fs::read_dir(bundle).unwrap().count(), 3);
}

#[test]
fn atomic_bundle_links_executes_and_does_not_replace() {
    let scratch = Scratch::new();
    let result = compile_bundle(&scratch);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    verify_bundle(&scratch);
    let object = scratch.0.join("bundle/object.o");
    let map = scratch.0.join("bundle/source-map.json");
    let before = (fs::read(&object).unwrap(), fs::read(&map).unwrap());
    let binding_before = fs::read(scratch.0.join("bundle/binding.v1")).unwrap();
    let link = Command::new("cc")
        .current_dir(&scratch.0)
        .args(["bundle/object.o", "-o", "guest"])
        .output()
        .unwrap();
    assert!(link.status.success());
    assert_eq!(
        Command::new(scratch.0.join("guest"))
            .status()
            .unwrap()
            .code(),
        Some(42)
    );
    assert!(!compile_bundle(&scratch).status.success());
    assert_eq!(
        (fs::read(&object).unwrap(), fs::read(&map).unwrap()),
        before
    );
    assert_eq!(
        fs::read(scratch.0.join("bundle/binding.v1")).unwrap(),
        binding_before
    );
    no_bundle_staging(&scratch);
}

#[test]
fn bundle_collision_preserves_existing_empty_directory() {
    let scratch = Scratch::new();
    let destination = scratch.0.join("bundle");
    fs::create_dir(&destination).unwrap();
    assert!(!compile_bundle(&scratch).status.success());
    assert_eq!(fs::read_dir(destination).unwrap().count(), 0);
    no_bundle_staging(&scratch);
}

#[test]
fn competing_bundle_publishers_have_exactly_one_winner() {
    let scratch = Scratch::new();
    let outcomes = std::thread::scope(|scope| {
        let first = scope.spawn(|| compile_bundle(&scratch));
        let second = scope.spawn(|| compile_bundle(&scratch));
        [
            first.join().unwrap().status.success(),
            second.join().unwrap().status.success(),
        ]
    });
    assert_eq!(outcomes.into_iter().filter(|success| *success).count(), 1);
    verify_bundle(&scratch);
    no_bundle_staging(&scratch);
}

#[test]
fn legacy_compiler_alias_matches_canonical_cli_admission() {
    let scratch = Scratch::new();
    let canonical = Command::new(env!("CARGO_BIN_EXE_attoc"))
        .current_dir(&scratch.0)
        .args(["--check", "main.atto"])
        .output()
        .unwrap();
    let legacy = Command::new(env!("CARGO_BIN_EXE_oresc"))
        .current_dir(&scratch.0)
        .args(["--check", "main.atto"])
        .output()
        .unwrap();
    assert!(canonical.status.success());
    assert_eq!(canonical.status.code(), legacy.status.code());
    assert_eq!(canonical.stdout, legacy.stdout);
    assert_eq!(canonical.stderr, legacy.stderr);
}

#[test]
fn legacy_alias_preserves_diagnostic_prefix_and_canonical_error() {
    let scratch = Scratch::new();
    fs::write(
        scratch.0.join("bad.atto"),
        "pub fnc main(): int { return absent_scalar; }",
    )
    .unwrap();
    let invoke = |binary: &str| {
        Command::new(binary)
            .current_dir(&scratch.0)
            .args(["--check", "bad.atto"])
            .output()
            .unwrap()
    };
    let canonical = invoke(env!("CARGO_BIN_EXE_attoc"));
    let legacy = invoke(env!("CARGO_BIN_EXE_oresc"));
    assert!(!canonical.status.success());
    assert_eq!(canonical.status.code(), legacy.status.code());
    assert_eq!(canonical.stdout, legacy.stdout);
    let canonical_error = String::from_utf8(canonical.stderr).unwrap();
    let legacy_error = String::from_utf8(legacy.stderr).unwrap();
    let diagnostic = canonical_error.strip_prefix("attoc: ").unwrap();
    assert!(diagnostic.contains("unknown_name"));
    assert_eq!(legacy_error.strip_prefix("oresc: "), Some(diagnostic));
}

#[test]
fn verified_loader_owns_bytes_used_after_path_replacement() {
    use oreslang_source_rs::{bundle_binding, bundle_loader};
    let scratch = Scratch::new();
    assert!(compile_bundle(&scratch).status.success());
    let bundle = scratch.0.join("bundle");
    let binding = fs::read(bundle.join("binding.v1")).unwrap();
    let pin = bundle_binding::digest(&binding);
    let admitted = bundle_loader::load(&bundle, &pin).unwrap();
    let original = admitted.object().to_vec();
    fs::rename(&bundle, scratch.0.join("original")).unwrap();
    fs::create_dir(&bundle).unwrap();
    fs::write(bundle.join("object.o"), b"untrusted replacement").unwrap();
    assert_eq!(admitted.object(), original);
    assert!(bundle_loader::load(&bundle, &pin).is_err());
    // Link the verified owned bytes, not the replaced source path.
    fs::write(scratch.0.join("verified.o"), admitted.object()).unwrap();
    let link = Command::new("cc")
        .current_dir(&scratch.0)
        .args(["verified.o", "-o", "verified-guest"])
        .status()
        .unwrap();
    assert!(link.success());
    assert_eq!(
        Command::new(scratch.0.join("verified-guest"))
            .status()
            .unwrap()
            .code(),
        Some(42)
    );
}

#[test]
fn verified_loader_rejects_invalid_paths_entries_and_budget() {
    use oreslang_source_rs::{bundle_binding, bundle_loader};
    use std::os::unix::fs::symlink;
    let scratch = Scratch::new();
    assert!(compile_bundle(&scratch).status.success());
    let bundle = scratch.0.join("bundle");
    let binding = fs::read(bundle.join("binding.v1")).unwrap();
    let pin = bundle_binding::digest(&binding);
    assert!(bundle_loader::load(&bundle, &pin).is_ok());
    assert!(bundle_loader::load(&bundle, &"0".repeat(64)).is_err());
    assert!(bundle_loader::load(&bundle, &pin.to_uppercase()).is_err());
    let alias = scratch.0.join("alias");
    symlink(&bundle, &alias).unwrap();
    assert!(bundle_loader::load(&alias, &pin).is_err());
    let object = bundle.join("object.o");
    let original = fs::read(&object).unwrap();
    fs::remove_file(&object).unwrap();
    symlink(scratch.0.join("main.atto"), &object).unwrap();
    assert!(bundle_loader::load(&bundle, &pin).is_err());
    fs::remove_file(&object).unwrap();
    fs::create_dir(&object).unwrap();
    assert!(bundle_loader::load(&bundle, &pin).is_err());
    fs::remove_dir(&object).unwrap();
    let file = fs::File::create(&object).unwrap();
    file.set_len(bundle_loader::MAX_OBJECT_BYTES as u64 + 1)
        .unwrap();
    drop(file);
    assert!(bundle_loader::load(&bundle, &pin).is_err());
    fs::write(&object, b"").unwrap();
    assert!(bundle_loader::load(&bundle, &pin).is_err());
    fs::write(&object, b"mutated").unwrap();
    assert!(bundle_loader::load(&bundle, &pin).is_err());
    fs::write(&object, original).unwrap();
    assert!(bundle_loader::load(&bundle, &pin).is_ok());
}
