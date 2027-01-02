//! `attoc --index` says where a guest can stop with a runtime panic, and
//! `attoc --index-scopes` lists what a package exports. atto-index reads both.
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);
struct Dir(PathBuf);
impl Dir {
    fn new() -> Self {
        let name = format!("atto-panic-sites-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_attoc")).current_dir(&self.0).args(args).output().unwrap()
    }
    /// The function lines of the index, from `--check` and from a full build.
    fn facts(&self, source: &str) -> Vec<String> {
        std::fs::write(self.0.join("p.atto"), source).unwrap();
        let read = |args: &[&str]| {
            let out = self.run(args);
            assert!(out.status.success(), "{source}\n{}", String::from_utf8_lossy(&out.stderr));
            std::fs::read_to_string(self.0.join("f.jsonl")).unwrap().lines()
                .filter(|l| l.starts_with(r#"{"kind":"function""#)).map(str::to_owned).collect::<Vec<_>>()
        };
        let checked = read(&["--check", "p.atto", "--index", "f.jsonl", "--index-unit", "p.atto"]);
        let built = read(&["--index", "f.jsonl", "--index-unit", "p.atto", "p.atto", "-o", "p.wasm"]);
        assert_eq!(checked, built, "a check and a build must report the same sites");
        checked
    }
}
impl Drop for Dir {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

/// (line, column) of every site with this code in one function line.
fn sites(function: &str, code: &str) -> Vec<(u32, u32)> {
    let (_, list) = function.split_once(r#""sites":["#).expect("diagnostic_index_v1");
    list.split("}").filter(|s| s.contains(code)).map(|s| {
        let number = |key: &str| s.split_once(key).unwrap().1.split(|c: char| !c.is_ascii_digit()).next().unwrap().parse().unwrap();
        (number(r#""line":"#), number(r#""col":"#))
    }).collect()
}
fn hash(function: &str, key: &str) -> String {
    function.split_once(&format!("\"{key}\":\"")).unwrap_or_else(|| panic!("{key}: {function}")).1[..64].to_owned()
}

#[test]
fn arithmetic_and_allocation_sites() {
    let dir = Dir::new();
    let f = dir.facts("fnc scale(int x): int {\n return (x + 1) * 2;\n}\nfnc text(string s): string { return s + \"!\"; }\nfnc real(float d): float { return d + 1.5; }\npub fnc main(): int { stdio.println(text(\"a\")); return scale(-scale(2)); }\n");
    assert_eq!(f.len(), 4);
    assert_eq!(sites(&f[0], "E_INT_OVERFLOW").len(), 2);
    assert!(sites(&f[0], "E_INT_OVERFLOW").iter().all(|s| s.0 == 2));
    assert_eq!(sites(&f[1], "E_HEAP_EXHAUSTED").len(), 1);
    // A double never overflows into a panic. Its function still has a record.
    assert!(f[2].contains(r#""sites":[]"#), "{}", f[2]);
    assert_eq!(sites(&f[3], "E_INT_OVERFLOW").len(), 1, "unary minus");
}

#[test]
fn only_calls_inside_a_cycle_can_exhaust_the_stack() {
    let dir = Dir::new();
    let cycle = "fnc one(int x): int { if x < 1 do return 0; fi return two(x); }\nfnc two(int y): int { return leaf(y) + one(y - 1); }\nfnc leaf(int z): int { return z; }\nfnc alone(int n): int { if n < 1 do return 0; fi return alone(n - 1); }\npub fnc main(): int { return one(3) + alone(2); }\n";
    let f = dir.facts(cycle);
    let count = |i: usize| sites(&f[i], "E_STACK_EXHAUSTED").len();
    assert_eq!([count(0), count(1), count(2), count(3), count(4)], [1, 1, 0, 1, 0]);
    let f = dir.facts(&cycle.replace("+ one(y - 1)", "").replace("alone(n - 1)", "n"));
    assert!(f.iter().all(|l| sites(l, "E_STACK_EXHAUSTED").is_empty()));
}

#[test]
fn fingerprints_follow_the_signature_and_the_effects() {
    let dir = Dir::new();
    let leaf = |text: &str| dir.facts(&format!("{text}\nfnc caller(int x): int {{ return leaf(x); }}\npub fnc main(): int {{ return 1; }}\n"));
    let plain = leaf("fnc leaf(int x): int { return x; }");
    let body = leaf("fnc leaf(int x): int { return x + 1; }");
    let renamed = leaf("fnc leaf(int z): int { return z; }");
    let declared = leaf("fnc leaf(int x): int throws(Error) { return x; }");
    let throwing = leaf("fnc leaf(int x): int throws(Error) { throw! new Error(\"bad\"); }");
    let same = |a: &[String], b: &[String], i: usize, key: &str| hash(&a[i], key) == hash(&b[i], key);
    assert!(same(&plain, &body, 0, "interface") && same(&plain, &body, 0, "effects"));
    assert!(!same(&plain, &renamed, 0, "interface"), "arguments can be named");
    assert!(same(&plain, &declared, 0, "interface") && !same(&plain, &declared, 0, "effects"));
    assert!(!same(&declared, &throwing, 0, "effects"));
    assert!(!same(&declared, &throwing, 1, "effects"), "the error escapes through the caller");
    assert!(same(&declared, &throwing, 2, "effects"));
}

#[test]
fn a_rejected_source_has_no_sites_and_a_long_list_is_cut() {
    let dir = Dir::new();
    std::fs::write(dir.0.join("p.atto"), "fnc ok(int x): int { return x + 1; }\npub fnc main(): int { return missing; }\n").unwrap();
    let out = dir.run(&["--check", "p.atto", "--index", "f.jsonl", "--index-unit", "p.atto"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(!std::fs::read_to_string(dir.0.join("f.jsonl")).unwrap().contains("diagnostic_index_v1"));
    let mut source = String::from("pub fnc main(): int {\n let int n = 0;\n");
    for _ in 0..4200 { source.push_str(" n = n + 1;\n"); }
    source.push_str(" return 1;\n}\n");
    let f = dir.facts(&source);
    assert_eq!(sites(&f[0], "E_INT_OVERFLOW").len(), 4096, "atto-index refuses a longer list");
    assert!(f[0].contains("the list is cut"));
}

#[test]
fn package_scopes_name_the_exported_entries() {
    let dir = Dir::new();
    let manifest = "[package]\nname=\"org.demo.db\"\nversion=\"1.2.3\"\n[namespaces]\nworker=\"src/task.atto\"\n";
    std::fs::write(dir.0.join("m.toml"), manifest).unwrap();
    assert!(dir.run(&["--index-scopes", "m.toml", "out.tsv"]).status.success());
    assert_eq!(std::fs::read_to_string(dir.0.join("out.tsv")).unwrap(),
        format!("atto-index-scopes-v1\t{}\torg.demo.db@1.2.3\nworker\tsrc/task.atto\n",
            atto_compiler::sha256::hex_digest(manifest.as_bytes())));
    assert_eq!(dir.run(&["--index-scopes", "m.toml", "out.tsv"]).status.code(), Some(2), "never overwrite");
    std::fs::write(dir.0.join("m.toml"), manifest.replace("src/task", "../task")).unwrap();
    assert_eq!(dir.run(&["--index-scopes", "m.toml", "new.tsv"]).status.code(), Some(2));
    assert!(!dir.0.join("new.tsv").exists());
}
