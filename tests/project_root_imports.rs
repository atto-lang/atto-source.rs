//! `"+src/x.atto"` paths, `ns`, the default import kind and exact letter case,
//! in a single-file build and in a package build. The rules are in atto-spec
//! language/import-path-resolution-v1.md and static-imports-v2.md.
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);
struct Project(PathBuf);
impl Project {
    fn new(manifest: bool) -> Self {
        let name = format!("atto-root-imports-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let project = Self(std::env::temp_dir().join(name));
        std::fs::create_dir_all(project.0.join("src/util")).unwrap();
        if manifest { project.write(".atto.pkg.toml", "[package]\nname=\"org.demo.db\"\nversion=\"1.2.3\"\n"); }
        project.write("src/util/math.atto", "pub fnc two(): int { return 42; }\nfnc hidden(): int { return 1; }\n");
        project
    }
    fn write(&self, path: &str, text: &str) { std::fs::write(self.0.join(path), text).unwrap(); }
    /// The guest bytes, or the compiler's message.
    fn build(&self, source: &str, flags: &[&str]) -> Result<Vec<u8>, String> {
        self.write("src/main.atto", source);
        let _ = std::fs::remove_file(self.0.join("out.wasm"));
        let out = Command::new(env!("CARGO_BIN_EXE_attoc")).current_dir(&self.0)
            .args(flags).args(["src/main.atto", "-o", "out.wasm"]).output().unwrap();
        if out.status.success() { return Ok(std::fs::read(self.0.join("out.wasm")).unwrap()); }
        assert!(!self.0.join("out.wasm").exists(), "no artifact after an import error");
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}
impl Drop for Project {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

const MODES: [&[&str]; 2] = [&[], &["--package"]];

#[test]
fn a_root_path_names_the_same_file_as_a_relative_one() {
    let project = Project::new(true);
    for (import, call) in [
        ("import fnc two from \"./util/math.atto\";", "two()"),
        ("import fnc two as t from \"./util/math.atto\";", "t()"),
        ("import * as math from \"./util/math.atto\";", "math.two()"),
    ] {
        for mode in MODES {
            let build = |import: &str| project.build(&format!("{import}\npub fnc main(): int {{ return {call}; }}\n"), mode)
                .unwrap_or_else(|e| panic!("{import} {mode:?}\n{e}"));
            let relative = build(import);
            assert_eq!(build(&import.replace("./", "+src/")), relative, "{import}");
            assert_eq!(build(&import.replace("./", "+src/").replace("math.atto", "math")), relative, "{import}");
            assert_eq!(build(&import.replace(".atto", "")), relative, "{import}");
        }
    }
}

#[test]
fn ns_and_no_kind_both_mean_namespace() {
    let project = Project::new(true);
    let build = |import: &str| project.build(
        &format!("{import}\npub fnc main(): int {{ return math.two(); }}\n"), &[]);
    let explicit = build("import namespace math from \"+src/util/math.atto\";").unwrap();
    assert_eq!(build("import ns math from \"+src/util/math.atto\";").unwrap(), explicit);
    assert_eq!(build("import math from \"+src/util/math.atto\";").unwrap(), explicit);
    assert_eq!(build("import ns math from \"./util/math.atto\";").unwrap(), explicit);
    // `ns` stays an ordinary name where a name is expected.
    assert!(project.build("import ns from \"+src/util/math.atto\";\npub fnc main(): int { return ns.two(); }\n", &[]).is_ok());
    assert!(project.build("fnc twice(int ns): int { return ns + ns; }\npub fnc main(): int { return twice(21); }\n", &[]).is_ok());
    // Without a kind, "./" keeps its older meaning: a function.
    assert!(project.build("import two from \"./util/math.atto\";\npub fnc main(): int { return two(); }\n", &[]).is_ok());
}

#[test]
fn bad_paths_are_refused_in_both_modes() {
    let project = Project::new(true);
    for path in ["+/src/util/math.atto", "+src//util/math.atto", "+src/../src/util/math.atto", "+./src/util/math.atto",
                 "+src/util/", "+", "+src/a b.atto", "+src/util/math.ores", "+src/none.atto", "+src\\\\util\\\\math.atto",
                 "+src/$DIR/math.atto", "+src/${DIR}/math.atto", "./$DIR/math.atto", "+src/Util/math.atto", "./util/Math.atto"] {
        for mode in MODES {
            let text = project.build(&format!("import fnc two from \"{path}\";\npub fnc main(): int {{ return two(); }}\n"), mode)
                .expect_err(path);
            assert!(text.contains("E_IMPORT"), "{path} {mode:?}: {text}");
        }
    }
    // A root path gives no extra rights, and is never a package name.
    for mode in MODES {
        assert!(project.build("import fnc hidden from \"+src/util/math.atto\";\npub fnc main(): int { return hidden(); }\n", mode)
            .unwrap_err().contains("E_PRIVATE"));
        assert!(project.build("import fnc two from pkg \"+src/util/math.atto\";\npub fnc main(): int { return two(); }\n", mode).is_err());
    }
}

#[test]
fn there_is_no_package_root_without_a_manifest() {
    let project = Project::new(false);
    let main = "pub fnc main(): int { return two(); }\n";
    assert!(project.build(&format!("import fnc two from \"./util/math.atto\";\n{main}"), &[]).is_ok());
    let text = project.build(&format!("import fnc two from \"+util/math.atto\";\n{main}"), &[]).unwrap_err();
    assert!(text.contains("main.atto: 1:21: E_IMPORT_PATH") && text.contains(".atto.pkg.toml"), "{text}");
    // Also when only an imported file uses such a path.
    project.write("src/util/more.atto", "import fnc two from \"+util/math.atto\";\npub fnc three(): int { return two(); }\n");
    let text = project.build("import fnc three from \"./util/more.atto\";\npub fnc main(): int { return three(); }\n", &[]).unwrap_err();
    assert!(text.contains("needs a package root"), "{text}");
}

#[test]
fn index_facts_follow_a_root_path() {
    let project = Project::new(true);
    let facts = |path: &str| {
        project.write("src/main.atto", &format!("import fnc two from \"{path}\";\npub fnc main(): int {{ return two(); }}\n"));
        let out = Command::new(env!("CARGO_BIN_EXE_attoc")).current_dir(&project.0)
            .args(["--check", "src/main.atto", "--index", "facts.jsonl", "--index-unit", "src/main.atto"]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        std::fs::read_to_string(project.0.join("facts.jsonl")).unwrap()
    };
    for text in [facts("./util/math.atto"), facts("+src/util/math.atto")] {
        assert!(text.contains(r#""unit":"src/util/math.atto""#), "{text}");
        assert!(text.contains("src/util/math.atto::two/0"), "{text}");
    }
}
