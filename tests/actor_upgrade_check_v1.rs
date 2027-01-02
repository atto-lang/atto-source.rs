//! `attoc --upgrade-from`: an actor upgrade whose state cannot be derived is
//! refused at compile time and publishes nothing (atto-cbc21 HU02, HU03).
use std::{fs, path::PathBuf, process::Command};

struct Dir(PathBuf);
impl Dir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("attoc-upgrade-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }
    fn path(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_string()
    }
    fn write(&self, name: &str, text: &str) -> String {
        fs::write(self.0.join(name), text).unwrap();
        self.path(name)
    }
    /// Exit status and stderr.
    fn attoc(&self, args: &[&str]) -> (i32, String) {
        let run = Command::new(env!("CARGO_BIN_EXE_attoc")).args(args).output().unwrap();
        (run.status.code().unwrap(), String::from_utf8(run.stderr).unwrap())
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn counter(kind: &str, mail: &str, fields: &str) -> String {
    format!("define {kind}actor Counter as\n  state {{ {fields} }}\n  receive(ActorMail<{mail}> mail): void {{ return; }}\nend\n\
             pub fnc main(): int {{ val c = spawn Counter(); return 0; }}\n")
}
const V1: &str = "let int count = 0; let bool on = true;";

#[test]
fn only_a_derivable_upgrade_is_published() {
    let d = Dir::new("verdicts");
    let v1 = d.write("v1.atto", &counter("", "int", V1));
    let (old, new, out) = (d.path("v1.manifest"), d.path("v2.manifest"), d.path("v2.wasm"));
    assert_eq!(d.attoc(&["--check", &format!("--actor-state-manifest={old}"), &v1]), (0, String::new()));

    let with = |extra: &str| counter("", "int", &format!("{V1} {extra}"));
    let removed = |field: &str| format!("E_UPGRADE_MIGRATE_MISSING: actor Counter: field '{field}' was removed or renamed");
    let unsourced = "E_UPGRADE_FIELD_UNSOURCED: actor Counter: new field 'seen'".to_string();
    let cases = [
        (with(""), None),
        (with("let int seen = 7;"), None),
        (with("let int seen = -7;"), None),
        (with("let bool seen = false;"), None),
        (counter("", "int", "let bool on = false; let int count = 1 + 1;"), None), // reordered; both carried
        (counter("", "int", "let int sum = 0; let bool on = true;"), Some(removed("count"))),
        (counter("", "int", "let int count = 0;"), Some(removed("on"))),
        (counter("", "int", "let bool count = false; let bool on = true;"),
            Some("E_UPGRADE_MIGRATE_MISSING: actor Counter: field 'count' changed type from int to bool".into())),
        (with("let int seen = 1 + 1;"), Some(unsourced)),
        (counter("", "bool", V1), Some("E_UPGRADE_SEAM_INCOMPATIBLE: actor Counter: message protocol changed".into())),
        (counter("serial ", "int", V1), Some("E_UPGRADE_SEAM_INCOMPATIBLE: actor Counter: actor kind changed".into())),
        ("pub fnc main(): int { return 0; }".into(), Some("E_UPGRADE_ACTOR_REMOVED: actor Counter".into())),
    ];
    for (source, refusal) in cases {
        let v2 = d.write("v2.atto", &source);
        // The options change nothing about the module itself.
        assert_eq!(d.attoc(&[&v2, "-o", &out]), (0, String::new()), "{source}");
        let plain = fs::read(&out).unwrap();
        fs::remove_file(&out).unwrap();
        let (status, err) = d.attoc(&[&format!("--upgrade-from={old}"),
            &format!("--actor-state-manifest={new}"), &v2, "-o", &out]);
        match refusal {
            None => {
                assert_eq!((status, err), (0, String::new()), "{source}");
                assert_eq!(fs::read(&out).unwrap(), plain);
                fs::remove_file(&out).unwrap();
                fs::remove_file(&new).unwrap();
            }
            Some(expected) => {
                assert_eq!(status, 1, "{source}\n{err}");
                assert!(err.contains(&expected), "{source}\n{err}");
                assert!(!PathBuf::from(&out).exists() && !PathBuf::from(&new).exists(), "{source}");
            }
        }
    }
}

#[test]
fn an_unreadable_or_edited_manifest_refuses_the_build() {
    let d = Dir::new("manifest");
    let v1 = d.write("v1.atto", &counter("", "int", V1));
    let old = d.path("old.manifest");
    assert_eq!(d.attoc(&["--check", &format!("--actor-state-manifest={old}"), &v1]).0, 0);
    let text = fs::read_to_string(&old).unwrap();
    let edits = [text.replace("field count", "field total"), text.replacen("field on bool\n", "", 1),
        text.trim_end().to_string(), format!("{text}x"), text[..text.len() / 2].to_string(), String::new()];
    for edited in edits {
        assert_ne!(edited, text);
        let bad = d.write("bad.manifest", &edited);
        let (status, err) = d.attoc(&["--check", &format!("--upgrade-from={bad}"), &v1]);
        assert!(status == 1 && err.contains("E_UPGRADE_MANIFEST_INVALID"), "{edited}\n{err}");
    }
    assert_eq!(d.attoc(&["--check", &format!("--upgrade-from={}", d.path("absent")), &v1]).0, 1);

    // One file can be both old and new, but never the source or the output.
    let same = [format!("--upgrade-from={old}"), format!("--actor-state-manifest={old}")];
    assert_eq!(d.attoc(&["--check", &same[0], &same[1], &v1]), (0, String::new()));
    assert_eq!(fs::read_to_string(&old).unwrap(), text);
    assert_eq!(d.attoc(&["--check", &format!("--actor-state-manifest={v1}"), &v1]).0, 2);
    let out = d.path("same.out");
    assert_eq!(d.attoc(&[&format!("--actor-state-manifest={out}"), &v1, "-o", &out]).0, 2);
}

#[test]
fn a_mode_that_skips_the_check_refuses_the_options() {
    let d = Dir::new("modes");
    let v1 = d.write("v1.atto", &counter("", "int", V1));
    let old = d.path("old.manifest");
    assert_eq!(d.attoc(&["--check", &format!("--actor-state-manifest={old}"), &v1]).0, 0);
    let renamed = d.write("v2.atto", &counter("", "int", "let int sum = 0; let bool on = true;"));
    let from = format!("--upgrade-from={old}");
    for mode in ["--emit=js", "--verify=strict", "--owned-unwind-v1", "--mobile-step-v1", "--coverage=functions",
        "--single-source", "--language-version", "--durable-scalar-v1", "--durable-counter-actor-v1",
        "--checked-task-wakes-v1", "--private-scalar-memory-v1", "--counted-ready-v1", "--mobile-counter-wasm-v1",
        "--allocation-census-v1", "--diagnostic-format=jsonl", "--package"] {
        let mut args = vec![mode];
        if mode == "--language-version" { args.push("1"); }
        args.extend([from.as_str(), renamed.as_str()]);
        assert_ne!(d.attoc(&args).0, 0, "{mode} ignored --upgrade-from");
        args.extend(["-o", "/dev/null"]);
        assert_ne!(d.attoc(&args).0, 0, "{mode} -o ignored --upgrade-from");
    }
    assert_eq!(d.attoc(&[&from, &from, &v1]).0, 2);
    assert_eq!(d.attoc(&["--upgrade-from=", &v1]).0, 2);
}
