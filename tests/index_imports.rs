//! `--check FILE --index OUT` for a FILE that imports other files.
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Tree(PathBuf);
impl Tree {
    fn new(files: &[(&str, &str)]) -> Self {
        let root = std::env::temp_dir().join(format!("atto-index-imports-{}-{}",
            std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        for (path, source) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, source).unwrap();
        }
        Self(root)
    }
    fn run(&self, args: &[&str]) -> (Option<i32>, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_attoc")).current_dir(&self.0).args(args).output().unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
    }
    /// Facts of an accepted unit.
    fn facts(&self, unit: &str) -> String {
        let (code, stderr) = self.run(&["--check", unit, "--index", "out.jsonl", "--index-unit", unit]);
        assert_eq!(code, Some(0), "{unit}: {stderr}");
        std::fs::read_to_string(self.0.join("out.jsonl")).unwrap()
    }
    /// The only line written for a rejected unit.
    fn rejection(&self, unit: &str) -> String {
        let (code, stderr) = self.run(&["--check", unit, "--index", "out.jsonl", "--index-unit", unit]);
        assert_eq!(code, Some(1), "{unit}: {stderr}");
        let facts = std::fs::read_to_string(self.0.join("out.jsonl")).unwrap();
        assert_eq!(facts.lines().count(), 1, "{facts}");
        assert!(facts.contains(r#""outcome":"rejected""#), "{facts}");
        facts
    }
    fn sha256(&self, unit: &str) -> String {
        atto_compiler::sha256::hex_digest(&std::fs::read(self.0.join(unit)).unwrap())
    }
    /// The header's dependency list when every named file could be read.
    fn dependencies(&self, units: &[&str]) -> String {
        let list: Vec<_> = units.iter().map(|u| format!(r#"{{"unit":"{u}","sha256":"{}"}}"#, self.sha256(u))).collect();
        format!(r#""dependencies":[{}]"#, list.join(","))
    }
}
impl Drop for Tree {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

const MATH: &str = "pub fnc square(int x): int { return x * x; }\n";
const TEXT: &str = "define module text as\n  pub fnc twice(int x): int { return x + x; }\n  fnc hidden(int x): int { return x; }\nend\n";

fn functions(facts: &str) -> Vec<&str> {
    facts.lines().filter_map(|l| l.strip_prefix(r#"{"kind":"function","id":""#))
        .map(|l| &l[..l.find('"').unwrap()]).collect()
}

#[test]
fn a_call_into_another_file_names_that_file_and_its_declarations_stay_there() {
    let t = Tree::new(&[("src/math.atto", MATH), ("src/main.atto",
        "import square from \"./math.atto\";\npub fnc main(): int {\n  const int y = 3;\n  return square(y);\n}\n")]);
    let facts = t.facts("src/main.atto");
    assert_eq!(functions(&facts), ["main/0"]);
    assert!(facts.lines().next().unwrap().contains(&t.dependencies(&["src/math.atto"])), "{facts}");
    assert!(facts.contains(r#""callee":"src/math.atto::square/1","call_kind":"call","certainty":"EXACT","line":4,"col":10"#), "{facts}");
    assert!(facts.contains(r##""dst":"src/math.atto::square/1#param0","src":"main/0#y@0""##), "{facts}");
    assert!(facts.contains(r##""dst":"main/0#return","src":"src/math.atto::square/1#return""##), "{facts}");
    assert!(!facts.contains("__atto_"), "{facts}");
    // The other file describes the same function under the same key.
    let math = t.facts("src/math.atto");
    assert_eq!(functions(&math), ["square/1"]);
    assert!(!math.contains("dependencies"), "{math}");
}

#[test]
fn imports_of_imports_are_followed_and_every_file_read_is_listed() {
    let t = Tree::new(&[("src/math.atto", MATH),
        ("src/mid.atto", "import square from \"./math.atto\";\npub fnc quad(int x): int { return square(square(x)); }\n"),
        ("src/top.atto", "import * as mid from \"./mid.atto\";\npub fnc top(int x): int { return mid.quad(x); }\n")]);
    let facts = t.facts("src/top.atto");
    assert_eq!(functions(&facts), ["top/1"]);
    assert!(facts.contains(&t.dependencies(&["src/math.atto", "src/mid.atto"])), "{facts}");
    assert!(facts.contains(r#""callee":"src/mid.atto::quad/1""#), "{facts}");
    assert!(!facts.contains("math.atto::"), "{facts}");
}

#[test]
fn module_imports_use_the_names_written_in_the_source() {
    let t = Tree::new(&[("src/math.atto", MATH), ("src/text.atto", TEXT),
        ("src/sub/calc.atto", "import module text from \"../text\";\ndefine module calc as\n  pub fnc four(int x): int { return text.twice(text.twice(x)); }\nend\n"),
        ("src/main.atto", "import module calc from \"./sub/calc.atto\";\nimport square from \"./math.atto\";\npub fnc main(): int { return calc.four(square(3)); }\n")]);
    assert_eq!(functions(&t.facts("src/text.atto")), ["text.twice/1", "text.hidden/1"]);
    let calc = t.facts("src/sub/calc.atto");
    assert_eq!(functions(&calc), ["calc.four/1"]);
    assert!(calc.contains(r#""callee":"src/text.atto::text.twice/1""#), "{calc}");
    let main = t.facts("src/main.atto");
    assert_eq!(functions(&main), ["main/0"]);
    assert!(main.contains(r#""callee":"src/sub/calc.atto::calc.four/1""#), "{main}");
    assert!(main.contains(r#""callee":"src/math.atto::square/1""#), "{main}");
    assert!(main.contains(&t.dependencies(&["src/math.atto", "src/sub/calc.atto", "src/text.atto"])), "{main}");
}

#[test]
fn modules_that_import_each_other_are_indexed_separately() {
    let t = Tree::new(&[
        ("a.atto", "import module b from \"./b\";\ndefine module a as\n  pub fnc one(int x): int { if x > 0 { return b.two(x - 1); } return 0; }\nend\n"),
        ("b.atto", "import module a from \"./a\";\ndefine module b as\n  pub fnc two(int x): int { return a.one(x); }\nend\n")]);
    let (a, b) = (t.facts("a.atto"), t.facts("b.atto"));
    assert!(functions(&a) == ["a.one/1"] && functions(&b) == ["b.two/1"], "{a}{b}");
    assert!(a.contains(r#""callee":"b.atto::b.two/1""#) && b.contains(r#""callee":"a.atto::a.one/1""#), "{a}{b}");
    // A file is never its own dependency.
    assert!(a.contains(&t.dependencies(&["b.atto"])) && b.contains(&t.dependencies(&["a.atto"])), "{a}{b}");
}

#[test]
fn compiler_library_calls_are_builtins_not_functions_of_the_importing_file() {
    let t = Tree::new(&[("main.atto", "import module num from \"core/num\";\npub fnc main(): int { return num.min(1, 2); }\n")]);
    let facts = t.facts("main.atto");
    assert_eq!(functions(&facts), ["main/0"]);
    assert!(facts.contains(r#""callee":"builtin:num.min","call_kind":"builtin","certainty":"EXACT""#), "{facts}");
}

#[test]
fn a_missing_or_broken_import_is_reported_with_the_file_to_watch() {
    let t = Tree::new(&[("bad.atto", "pub fnc bad(): int {\n  return true;\n}\n"),
        ("uses_bad.atto", "import bad from \"./bad.atto\";\npub fnc main(): int { return bad(); }\n"),
        ("uses_gone.atto", "import gone from \"./gone.atto\";\npub fnc main(): int { return gone(); }\n"),
        ("uses_gone_module.atto", "import module gone from \"./gone\";\npub fnc main(): int { return gone.f(); }\n")]);
    let bad = t.rejection("uses_bad.atto");
    assert!(bad.contains("in imported file bad.atto:2:10: ") && bad.contains(r#""code":"E_TYPE""#), "{bad}");
    assert!(bad.contains(&t.dependencies(&["bad.atto"])), "{bad}");
    for unit in ["uses_gone.atto", "uses_gone_module.atto"] {
        let gone = t.rejection(unit);
        assert!(gone.contains(r#""code":"E_IMPORT""#), "{gone}");
        assert!(gone.contains(r#""dependencies":[{"unit":"gone.atto","sha256":null}]"#), "{gone}");
    }
}

#[test]
fn linking_never_lends_a_file_names_it_did_not_import() {
    let t = Tree::new(&[("text.atto", TEXT),
        ("mid.atto", "import module text from \"./text\";\ndefine module mid as\n  pub fnc f(int x): int { return text.twice(x); }\nend\n"),
        ("private.atto", "import module text from \"./text\";\npub fnc main(): int { return text.hidden(1); }\n"),
        ("through.atto", "import module mid from \"./mid\";\npub fnc main(): int { return text.twice(1); }\n"),
        ("leaky.atto", "define module leaky as\n  pub fnc f(int x): int { return helper(x); }\nend\n"),
        ("lends.atto", "import module leaky from \"./leaky\";\nfnc helper(int x): int { return x; }\npub fnc main(): int { return leaky.f(1); }\n"),
        ("mixed.atto", "define module mixed as\n  pub fnc f(): int { return 1; }\nend\nfnc loose(): int { return 1; }\n"),
        ("uses_mixed.atto", "import module mixed from \"./mixed\";\npub fnc main(): int { return mixed.f(); }\n"),
        ("wrong_name.atto", "import module other from \"./text\";\npub fnc main(): int { return other.twice(1); }\n")]);
    for (unit, code, message) in [
        ("private.atto", "E_PRIVATE", "text.hidden"),
        ("through.atto", "E_UNBOUND", "module 'text' is not imported by this file"),
        ("lends.atto", "E_UNBOUND", "in imported file leaky.atto:2:34: function 'helper'"),
        ("uses_mixed.atto", "E_UNSUPPORTED", "in imported file mixed.atto:4:1: "),
        ("wrong_name.atto", "E_UNBOUND", "does not declare module 'other'"),
    ] {
        let facts = t.rejection(unit);
        assert!(facts.contains(&format!(r#""code":"{code}""#)) && facts.contains(message), "{unit}: {facts}");
    }
}

#[test]
fn imports_stay_inside_the_tree_the_unit_key_describes() {
    let t = Tree::new(&[("math.atto", MATH),
        ("tree/src/up.atto", "import square from \"../../math.atto\";\npub fnc main(): int { return square(2); }\n"),
        ("tree/src/main.atto", "import square from \"./math.atto\";\npub fnc main(): int { return square(2); }\n"),
        ("tree/src/math.atto", MATH)]);
    // `src/up.atto` puts the root at `tree`, so `../../` leaves it.
    let (code, _) = t.run(&["--check", "tree/src/up.atto", "--index", "out.jsonl", "--index-unit", "src/up.atto"]);
    let facts = std::fs::read_to_string(t.0.join("out.jsonl")).unwrap();
    assert!(code == Some(1) && facts.contains("import escapes project root"), "{facts}");
    // With no matching unit key there is no honest name for the import.
    let (code, _) = t.run(&["--check", "tree/src/main.atto", "--index", "out.jsonl", "--index-unit", "other.atto"]);
    let facts = std::fs::read_to_string(t.0.join("out.jsonl")).unwrap();
    assert!(code == Some(1) && facts.contains("E_INDEX_DEPENDENCY_UNVERIFIED") && !facts.contains("dependencies\""), "{facts}");
}

#[test]
fn ordinary_checking_is_unchanged() {
    let t = Tree::new(&[("text.atto", TEXT),
        ("main.atto", "import module text from \"./text\";\npub fnc main(): int { return text.twice(1); }\n")]);
    assert!(t.facts("main.atto").contains(r#""outcome":"accepted""#));
    let (code, stderr) = t.run(&["--check", "main.atto"]);
    assert!(code == Some(1) && stderr.contains("expected 'from' in import"), "{stderr}");
}

#[test]
fn constants_and_functions_can_come_from_one_file() {
    let t = Tree::new(&[("lib.atto", "define pub const int LIMIT = 7;\npub fnc square(int x): int { return x * x; }\n"),
        ("main.atto", "import const (LIMIT as top), fnc (square) from \"./lib.atto\";\npub fnc main(): int { return square(top); }\n")]);
    let facts = t.facts("main.atto");
    assert_eq!(functions(&facts), ["main/0"]);
    assert!(facts.contains(&t.dependencies(&["lib.atto"])), "{facts}");
    assert!(facts.contains(r#""callee":"lib.atto::square/1","call_kind":"call","certainty":"EXACT","line":2"#), "{facts}");
}
