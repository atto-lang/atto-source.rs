use atto_nominal_source::{check_file, parse_file};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let directory = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "atto-nominal-graph-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&directory).unwrap();
        Self(directory)
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

const ROOT: &str = r#"[package]
name = "@atto-test.nominal.root"
version = "0.1.0"
[source]
roots = ["src"]
import_paths = []
"#;
const DECLARED_DEP: &str = r#"[dependencies]
"@atto-test.nominal.dep" = { path = "dependencies/dep" }
"#;
const DEP: &str = r#"[package]
name = "@atto-test.nominal.dep"
version = "0.1.0"
[source]
roots = ["src"]
import_paths = []
[namespaces]
api = "src/dep.atto"
[exports]
api = "api"
"#;
const MODULE: &str = "namespace api;\ndefine pub module dep as\n pub fnc answer(): int { return 42; }\nend\n";
const ENTRY: &str = "import module dep from pkg \"@atto-test.nominal.dep/api\";\npub fnc main(): int { return dep.answer(); }\n";

fn package(declare: bool) -> Fixture {
    let fixture = Fixture::new();
    let root = if declare { format!("{ROOT}{DECLARED_DEP}") } else { ROOT.to_owned() };
    fixture.write(".atto.pkg.toml", &root);
    fixture.write("src/main.atto", ENTRY);
    fixture.write("dependencies/dep/.atto.pkg.toml", DEP);
    fixture.write("dependencies/dep/src/dep.atto", MODULE);
    fixture
}

fn error(path: &Path) -> String {
    match parse_file(path) {
        Ok(_) => panic!("unauthorized or invalid source graph was accepted"),
        Err(error) => error,
    }
}

#[test]
fn declared_export_resolves_actual_checked_calls() {
    let fixture = package(true);
    let program = parse_file(&fixture.path("src/main.atto")).unwrap();
    assert_eq!(program.functions.len(), 2);
    assert_eq!(program.actors.len(), 0);
}

#[test]
fn unlisted_dependency_and_mismatched_namespace_fail_closed() {
    let undeclared = package(false);
    assert!(error(&undeclared.path("src/main.atto")).contains("E_PACKAGE_UNDECLARED"));

    let mismatched = package(true);
    mismatched.write("dependencies/dep/src/dep.atto", &MODULE.replace("namespace api;", "namespace other;"));
    assert!(error(&mismatched.path("src/main.atto")).contains("E_PACKAGE_NAMESPACE"));
}

#[test]
fn hidden_unicode_control_is_rejected_before_header_removal() {
    let fixture = package(true);
    fixture.write("dependencies/dep/src/dep.atto", &format!("// concealed \u{202e}\n{MODULE}"));
    assert!(error(&fixture.path("src/main.atto")).contains("source_unicode_control"));
}

#[cfg(unix)]
#[test]
fn linked_symlink_is_not_admitted_as_an_export() {
    let fixture = package(true);
    let exported = fixture.path("dependencies/dep/src/dep.atto");
    let alternate = fixture.write("alternate.atto", MODULE);
    fs::remove_file(&exported).unwrap();
    std::os::unix::fs::symlink(alternate, exported).unwrap();
    let failure = error(&fixture.path("src/main.atto"));
    assert!(failure.contains("denied") || failure.contains("symlink"), "{failure}");
}

#[test]
fn actor_only_source_is_checked_without_an_executable_entry() {
    let fixture = Fixture::new();
    let source = fixture.write("actor.atto", r#"define actor Echo as
      susp receive(ActorMail<String> mail): void {
        val request = http.claim(mail.value);
        await request.respond(200, "text/plain", "echo");
        return;
      }
    end"#);
    assert!(check_file(&source).is_ok());
    assert!(parse_file(&source).is_err());
}
