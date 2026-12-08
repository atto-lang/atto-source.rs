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
        Command::new(env!("CARGO_BIN_EXE_oresc"))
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
