//! The single-source attoc CLI selects its project root from the source file
//! and its nearest `.atto.pkg.toml`, never from the caller's working directory
//! (spec/09 "Project root and resolver safety"; language/namespace-modes-v2.md).
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const MANIFEST: &str = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n";
const MATH: &str = "pub fnc double(int x): int { return x+x; }";
const MAIN: &str = "import double from \"../math.atto\"; pub fnc main(): int { return double(21); }";

/// A fresh tree under the system temp directory. The no-manifest cases assume
/// no `.atto.pkg.toml` exists above `temp_dir()` (e.g. TMPDIR is not set to a
/// folder inside a checkout of this repository, which now has one at its root).
struct Workspace(PathBuf);

impl Workspace {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("attoc-manifest-root-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("project/src/app")).unwrap();
        fs::create_dir_all(dir.join("elsewhere")).unwrap();
        fs::write(dir.join("project/src/math.atto"), MATH).unwrap();
        fs::write(dir.join("project/src/app/main.atto"), MAIN).unwrap();
        Workspace(dir)
    }
    fn project(&self) -> PathBuf {
        self.0.join("project")
    }
    fn manifest(&self, text: &str) {
        fs::write(self.project().join(".atto.pkg.toml"), text).unwrap();
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn attoc(cwd: &Path, input: &Path, out: &Path) -> Output {
    let _ = fs::remove_file(out);
    Command::new(env!("CARGO_BIN_EXE_attoc"))
        .current_dir(cwd)
        .args([input.as_os_str(), "-o".as_ref(), out.as_os_str()])
        .output()
        .expect("attoc must be launchable")
}

fn compiled(cwd: &Path, input: &Path, out: &Path) -> Vec<u8> {
    let result = attoc(cwd, input, out);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    fs::read(out).unwrap()
}

#[test]
fn output_does_not_depend_on_the_working_directory() {
    let w = Workspace::new("cwd");
    w.manifest(MANIFEST);
    let out = w.0.join("out.wasm");
    let from_root = compiled(&w.project(), Path::new("src/app/main.atto"), &out);
    let from_leaf = compiled(&w.project().join("src/app"), Path::new("main.atto"), &out);
    let from_elsewhere = compiled(&w.0.join("elsewhere"), &w.project().join("src/app/main.atto"), &out);
    assert!(from_root.starts_with(b"\0asm"));
    assert_eq!(from_root, from_leaf);
    assert_eq!(from_root, from_elsewhere);
}

#[test]
fn without_a_manifest_the_root_is_the_file_directory() {
    let w = Workspace::new("nomanifest");
    let out = w.0.join("out.wasm");
    // Before: the cwd (project/) was the root, so ../math.atto was admitted.
    let result = attoc(&w.project(), Path::new("src/app/main.atto"), &out);
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("E_IMPORT_PATH"), "{stderr}");
    assert!(stderr.contains("hint: no .atto.pkg.toml"), "missing migration hint: {stderr}");
    assert!(!out.exists(), "a rejected compile must not write output");
    // Imports within the file's own directory still work without a manifest.
    fs::write(w.project().join("src/app/math.atto"), MATH).unwrap();
    fs::write(
        w.project().join("src/app/local.atto"),
        "import double from \"./math.atto\"; pub fnc main(): int { return double(21); }",
    )
    .unwrap();
    compiled(&w.0.join("elsewhere"), &w.project().join("src/app/local.atto"), &out);
}

#[test]
fn imports_cannot_escape_the_manifest_root() {
    let w = Workspace::new("escape");
    w.manifest(MANIFEST);
    fs::write(w.0.join("outside.atto"), MATH).unwrap();
    fs::write(
        w.project().join("src/app/escape.atto"),
        "import double from \"../../../outside.atto\"; pub fnc main(): int { return double(21); }",
    )
    .unwrap();
    let out = w.0.join("out.wasm");
    // Even when run from the directory that contains outside.atto.
    let result = attoc(&w.0, &w.project().join("src/app/escape.atto"), &out);
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("E_IMPORT_PATH"), "{stderr}");
    assert!(!stderr.contains("hint:"), "a manifest was found, so no hint: {stderr}");
    assert!(!out.exists());
}

#[test]
fn default_namespace_uses_manifest_relative_folders() {
    let w = Workspace::new("namespace");
    w.manifest(MANIFEST);
    fs::write(
        w.project().join("src/app/ns.atto"),
        "use default namespace; pub fnc main(): int { return 7; }",
    )
    .unwrap();
    let out = w.0.join("out.wasm");
    let a = compiled(&w.project(), Path::new("src/app/ns.atto"), &out);
    let b = compiled(&w.project().join("src/app"), Path::new("ns.atto"), &out);
    assert_eq!(a, b, "the namespace must not change with the working directory");
    // The folder comes from the manifest root: without one there is no folder
    // to name, wherever attoc runs (main derived it from the cwd instead).
    fs::remove_file(w.project().join(".atto.pkg.toml")).unwrap();
    let result = attoc(&w.project(), Path::new("src/app/ns.atto"), &out);
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("E_NAMESPACE_DEPTH"), "{stderr}");
    assert!(stderr.contains("hint: no .atto.pkg.toml"), "{stderr}");
}

#[test]
fn a_broken_or_oversized_manifest_fails_closed_even_without_imports() {
    let w = Workspace::new("broken");
    fs::write(w.project().join("src/app/plain.atto"), "pub fnc main(): int { return 7; }").unwrap();
    let out = w.0.join("out.wasm");
    for manifest in ["not a manifest".to_string(), format!("{MANIFEST}#{}\n", "x".repeat(9000))] {
        w.manifest(&manifest);
        let result = attoc(&w.0.join("elsewhere"), &w.project().join("src/app/plain.atto"), &out);
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(stderr.contains("E_MANIFEST") && stderr.contains(".atto.pkg.toml:"), "{stderr}");
        assert!(!out.exists());
    }
}

#[test]
fn ancestor_discovery_is_bounded() {
    let w = Workspace::new("deep");
    let mut dir = w.0.join("deep");
    for _ in 0..70 {
        dir.push("d");
    }
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("plain.atto"), "pub fnc main(): int { return 7; }").unwrap();
    let result = attoc(&dir, Path::new("plain.atto"), &w.0.join("out.wasm"));
    assert!(String::from_utf8_lossy(&result.stderr).contains("ancestor budget"), "{result:?}");
}

#[cfg(unix)]
#[test]
fn a_symlinked_source_takes_its_identity_from_the_link_not_the_target() {
    let w = Workspace::new("symlink");
    w.manifest(MANIFEST);
    fs::create_dir_all(w.0.join("other")).unwrap();
    std::os::unix::fs::symlink(w.project().join("src/app/main.atto"), w.0.join("other/link.atto")).unwrap();
    let out = w.0.join("out.wasm");
    // The link lives outside the project, so ../math.atto is outside its root.
    let result = attoc(&w.0.join("elsewhere"), &w.0.join("other/link.atto"), &out);
    assert!(String::from_utf8_lossy(&result.stderr).contains("E_IMPORT_PATH"), "{result:?}");
    assert!(!out.exists());
}

#[test]
fn an_invalid_or_symlinked_manifest_fails_closed() {
    let w = Workspace::new("invalid");
    let out = w.0.join("out.wasm");
    w.manifest("not a manifest");
    let result = attoc(&w.project(), Path::new("src/app/main.atto"), &out);
    assert!(String::from_utf8_lossy(&result.stderr).contains("E_MANIFEST"), "{result:?}");
    assert!(!out.exists());
    #[cfg(unix)]
    {
        fs::remove_file(w.project().join(".atto.pkg.toml")).unwrap();
        fs::write(w.0.join("real.toml"), MANIFEST).unwrap();
        std::os::unix::fs::symlink(w.0.join("real.toml"), w.project().join(".atto.pkg.toml")).unwrap();
        let result = attoc(&w.project(), Path::new("src/app/main.atto"), &out);
        assert!(String::from_utf8_lossy(&result.stderr).contains("E_MANIFEST"), "{result:?}");
        assert!(!out.exists());
    }
}

#[test]
fn an_import_free_source_compiles_identically_from_any_directory() {
    let w = Workspace::new("closed");
    // Annotated sources are refused by the file linker, so before this change
    // this compiled only when the file lay outside the working directory.
    let source = "@noalloc\n@nocopy\nfnc answer(int v):int { return 42; } pub fnc main():int { return answer(1); }";
    fs::write(w.project().join("src/app/closed.atto"), source).unwrap();
    let out = w.0.join("out.wasm");
    let inside = compiled(&w.project().join("src/app"), Path::new("closed.atto"), &out);
    let outside = compiled(&w.0.join("elsewhere"), &w.project().join("src/app/closed.atto"), &out);
    assert_eq!(inside, outside);
    assert_eq!(inside, atto_compiler::compile(source).unwrap(), "same bytes as the browser entry");
}

#[test]
fn manifest_root_matches_the_browser_project_file_set() {
    use atto_compiler::browser_project_v1::compile_request;
    let w = Workspace::new("browser");
    w.manifest(MANIFEST);
    let native = compiled(
        &w.0.join("elsewhere"),
        &w.project().join("src/app/main.atto"),
        &w.0.join("out.wasm"),
    );
    // The browser receives the same files keyed by their manifest-relative paths.
    let files = [("src/math.atto", MATH), ("src/app/main.atto", MAIN)];
    let mut request = b"ATP1".to_vec();
    request.extend_from_slice(&(files.len() as u16).to_le_bytes());
    request.extend_from_slice(&1u16.to_le_bytes());
    for (path, source) in files {
        request.extend_from_slice(&(path.len() as u16).to_le_bytes());
        request.extend_from_slice(&(source.len() as u32).to_le_bytes());
        request.extend_from_slice(path.as_bytes());
        request.extend_from_slice(source.as_bytes());
    }
    let browser = compile_request(&request).expect("browser project compile");
    assert_eq!(native, browser);
}
