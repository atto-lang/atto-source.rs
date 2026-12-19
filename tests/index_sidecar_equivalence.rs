//! The native compiler recorder is a host-side sidecar, never guest code.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!(
            "atto-index-aot-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&p).unwrap();
        Self(p)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(root: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_attoc"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn index_flag_preserves_exact_guest_artifacts_and_rejects_invalid_source() {
    let temp = Temp::new();
    let root = &temp.0;
    let cases = [
        "fnc helper(int x) -> int { return x + 1; } fnc main() -> int { return helper(41); }",
        "fnc main() -> int { const int x = 40; const int y = x + 2; return y; }",
    ];
    for source in cases {
        std::fs::write(root.join("case.atto"), source).unwrap();
        let plain = run(root, &["case.atto", "-o", "plain.wasm"]);
        assert!(plain.status.success(), "{}", String::from_utf8_lossy(&plain.stderr));
        let indexed = run(root, &["--index", "facts.jsonl", "--index-unit", "case.atto",
            "case.atto", "-o", "indexed.wasm"]);
        assert!(indexed.status.success(), "{}", String::from_utf8_lossy(&indexed.stderr));
        let bytes = std::fs::read(root.join("plain.wasm")).unwrap();
        assert!(bytes.starts_with(b"\0asm"));
        assert_eq!(bytes, std::fs::read(root.join("indexed.wasm")).unwrap(),
            "indexing altered emitted Wasm");
        let facts = std::fs::read_to_string(root.join("facts.jsonl")).unwrap();
        assert!(facts.contains("atto-index-facts-v1"));
        assert!(facts.contains("\"outcome\":\"accepted\""));
        let checked = run(root, &["--check", "case.atto", "--index", "check.jsonl",
            "--index-unit", "case.atto"]);
        assert!(checked.status.success(), "{}", String::from_utf8_lossy(&checked.stderr));
        assert_eq!(facts, std::fs::read_to_string(root.join("check.jsonl")).unwrap(),
            "check-only and code generation must record identical facts for this profile");
    }
    std::fs::write(root.join("bad.atto"), "fnc main() -> int { return missing; }").unwrap();
    let plain = run(root, &["bad.atto", "-o", "bad-plain.wasm"]);
    let indexed = run(root, &["bad.atto", "--index", "bad.jsonl", "-o", "bad-indexed.wasm"]);
    assert_eq!(plain.status.code(), Some(1));
    assert_eq!(indexed.status.code(), plain.status.code());
    assert_eq!(indexed.stderr, plain.stderr);
    assert!(!root.join("bad-plain.wasm").exists());
    assert!(!root.join("bad-indexed.wasm").exists());
    let facts = std::fs::read_to_string(root.join("bad.jsonl")).unwrap();
    assert!(facts.contains("\"outcome\":\"rejected\""));
}


    // Portable corpus independently authored for the LLVM declaration pilot.
    // The Java producer uses identical UTF-8 inputs and declaration expectations.
#[test]
fn portable_scalar_declaration_projection() {
    let temp = Temp::new();
    let root = &temp.0;
    check_portable_projection(root, "fnc choose(bool enabled, int first, int second): int {\n  if enabled {\n    return first;\n  }\n  return second;\n}\nfnc main(): int { return choose(true, 21, 42); }\n", "src/scalar_order.atto", "ecfc11313a22e6c23a2534de8a3eab295681968482455dd0f2f8b147b880030b", &[
        &["\"kind\":\"function\"", "\"id\":\"choose/3\"", "\"qname\":\"choose\"", "\"arity\":3", "\"owner\":\"top\"", "\"ret\":\"int\"", "\"suspends\":false"],
        &["\"kind\":\"function\"", "\"id\":\"main/0\"", "\"qname\":\"main\"", "\"arity\":0", "\"owner\":\"top\"", "\"ret\":\"int\"", "\"suspends\":false"],
        &["\"kind\":\"binding\"", "\"id\":\"choose/3#enabled@0\"", "\"fn\":\"choose/3\"", "\"name\":\"enabled\"", "\"type\":\"bool\"", "\"param_index\":0", "\"mutable\":false", "\"role\":\"param\""],
        &["\"kind\":\"binding\"", "\"id\":\"choose/3#first@0\"", "\"fn\":\"choose/3\"", "\"name\":\"first\"", "\"type\":\"int\"", "\"param_index\":1", "\"mutable\":false", "\"role\":\"param\""],
        &["\"kind\":\"binding\"", "\"id\":\"choose/3#second@0\"", "\"fn\":\"choose/3\"", "\"name\":\"second\"", "\"type\":\"int\"", "\"param_index\":2", "\"mutable\":false", "\"role\":\"param\""],
    ]);
    check_portable_projection(root, "fnc increment(int input): int { return input + 1; }\nfnc twice(int input): int { return input + input; }\nfnc main(): int { return twice(increment(10)); }\n", "src/scalar_chain.atto", "0f1e58f6498709a43f27e086211ab9cf9290ea8b01ec2c7678326669c1472ea6", &[
        &["\"kind\":\"function\"", "\"id\":\"increment/1\"", "\"qname\":\"increment\"", "\"arity\":1", "\"owner\":\"top\"", "\"ret\":\"int\"", "\"suspends\":false"],
        &["\"kind\":\"function\"", "\"id\":\"twice/1\"", "\"qname\":\"twice\"", "\"arity\":1", "\"owner\":\"top\"", "\"ret\":\"int\"", "\"suspends\":false"],
        &["\"kind\":\"function\"", "\"id\":\"main/0\"", "\"qname\":\"main\"", "\"arity\":0", "\"owner\":\"top\"", "\"ret\":\"int\"", "\"suspends\":false"],
        &["\"kind\":\"binding\"", "\"id\":\"increment/1#input@0\"", "\"fn\":\"increment/1\"", "\"name\":\"input\"", "\"type\":\"int\"", "\"param_index\":0", "\"mutable\":false", "\"role\":\"param\""],
        &["\"kind\":\"binding\"", "\"id\":\"twice/1#input@0\"", "\"fn\":\"twice/1\"", "\"name\":\"input\"", "\"type\":\"int\"", "\"param_index\":0", "\"mutable\":false", "\"role\":\"param\""],
    ]);
    check_portable_projection(root, "fnc choose(int first, int second): int { return first - second; }\nfnc main(): int { return choose(42, 21); }\n", "src/int_order.atto", "efc616bcd76ee5ea8699ccc0463f75adeac3da7d1a9fe5a960756031a945904f", &[
        &["\"kind\":\"function\"", "\"id\":\"choose/2\"", "\"qname\":\"choose\"", "\"arity\":2", "\"owner\":\"top\"", "\"ret\":\"int\"", "\"suspends\":false"],
        &["\"kind\":\"function\"", "\"id\":\"main/0\"", "\"qname\":\"main\"", "\"arity\":0", "\"owner\":\"top\"", "\"ret\":\"int\"", "\"suspends\":false"],
        &["\"kind\":\"binding\"", "\"id\":\"choose/2#first@0\"", "\"fn\":\"choose/2\"", "\"name\":\"first\"", "\"type\":\"int\"", "\"param_index\":0", "\"mutable\":false", "\"role\":\"param\""],
        &["\"kind\":\"binding\"", "\"id\":\"choose/2#second@0\"", "\"fn\":\"choose/2\"", "\"name\":\"second\"", "\"type\":\"int\"", "\"param_index\":1", "\"mutable\":false", "\"role\":\"param\""],
    ]);
}

fn check_portable_projection(root: &Path, source: &str, unit: &str, digest: &str, expected: &[&[&str]]) {
    std::fs::write(root.join("portable.atto"), source).unwrap();
    let result = run(root, &["--check", "portable.atto", "--index", "portable.jsonl", "--index-unit", unit]);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let output = std::fs::read_to_string(root.join("portable.jsonl")).unwrap();
    let header = output.lines().next().unwrap();
    assert!(header.contains(&format!("\"source_sha256\":\"{digest}\"")), "{header}");
    assert!(header.contains(&format!("\"unit\":\"{unit}\"")), "{header}");
    assert!(header.contains("\"outcome\":\"accepted\""), "{header}");
    let declarations: Vec<_> = output.lines().filter(|line|
        line.contains("\"kind\":\"function\"") ||
        (line.contains("\"kind\":\"binding\"") && line.contains("\"role\":\"param\""))).collect();
    assert_eq!(declarations.len(), expected.len(), "{output}");
    for fields in expected {
        assert_eq!(declarations.iter().filter(|line| fields.iter().all(|f| line.contains(*f))).count(), 1, "{output}");
    }
}

#[test]
fn rejected_compilation_publishes_only_diagnostic_header_even_after_checked_helper() {
    let temp = Temp::new();
    let root = &temp.0;
    for source in [
        "fnc main(): int { const invalid: int = true; return invalid; }",
        "fnc helper(int x): int { return x + 1; } fnc main(): int { const invalid: int = true; return helper(invalid); }",
        "fnc main(): int { return missing; }",
    ] {
        std::fs::write(root.join("invalid.atto"), source).unwrap();
        for args in [
            vec!["--check", "invalid.atto", "--index", "reject.jsonl", "--index-unit", "src/invalid.atto"],
            vec!["invalid.atto", "-o", "invalid.wasm", "--index", "reject.jsonl", "--index-unit", "src/invalid.atto"],
        ] {
            // A fresh failed compilation must replace a previous accepted receipt.
            std::fs::write(root.join("reject.jsonl"), "stale accepted evidence").unwrap();
            let result = run(root, &args);
            assert_eq!(result.status.code(), Some(1), "{}", String::from_utf8_lossy(&result.stderr));
            assert!(!root.join("invalid.wasm").exists());
            let output = std::fs::read_to_string(root.join("reject.jsonl")).unwrap();
            assert_eq!(output.lines().count(), 1, "{output}");
            assert!(output.contains("\"outcome\":\"rejected\""), "{output}");
            assert!(output.contains("\"unit\":\"src/invalid.atto\""), "{output}");
            assert!(!output.contains("\"diagnostic\":null"), "{output}");
        }
    }
}


#[test]
fn unsupported_index_modes_never_publish_a_sidecar(){
    let temp=Temp::new();let root=&temp.0;
    std::fs::write(root.join("case.atto"),"fnc main() -> int { return 42; }").unwrap();
    for args in [&["--verify=strict","--check","case.atto","--index","facts.jsonl"][..],
                 &["--package","case.atto","--index","facts.jsonl"][..]] {
        assert!(!run(root,args).status.success());
        assert!(!root.join("facts.jsonl").exists());
    }
}

#[test]
fn canonical_unit_identity_admission(){
    let temp=Temp::new();let root=&temp.0;
    std::fs::write(root.join("main.atto"),"fnc main(): int { return 42; }").unwrap();
    for bad in ["", "/main.atto", "./main.atto", "a/../main.atto", "a//main.atto", "a\\main.atto", "a:b.atto", "a\u{85}.atto"] {
        let out=run(root,&["--check","main.atto","--index","facts.jsonl","--index-unit",bad]);
        assert_eq!(out.status.code(),Some(2),"{bad:?}");
        assert!(!root.join("facts.jsonl").exists());
    }
    let absolute=root.join("main.atto");
    assert_eq!(run(root,&["--check",absolute.to_str().unwrap(),"--index","facts.jsonl"]).status.code(),Some(2));
    assert!(!root.join("facts.jsonl").exists());
    let out=run(root,&["--check","main.atto","--index","facts.jsonl","--index-unit","src/日本.atto"]);
    assert!(out.status.success(),"{:?}",out.stderr);
    assert!(std::fs::read_to_string(root.join("facts.jsonl")).unwrap().contains("src/日本.atto"));
}

#[test]
fn closed_index_lane_refuses_actual_linked_source_without_altering_normal_build() {
    let temp = Temp::new();
    let root = &temp.0;
    std::fs::write(root.join("math.atto"), "pub fnc square(int x): int { return x * x; }").unwrap();
    std::fs::write(root.join("main.atto"), "import square from \"./math.atto\"; pub fnc main(): int { return square(7); }").unwrap();
    let ordinary = run(root, &["main.atto", "-o", "linked.wasm"]);
    assert!(ordinary.status.success(), "{}", String::from_utf8_lossy(&ordinary.stderr));
    assert!(std::fs::read(root.join("linked.wasm")).unwrap().starts_with(b"\0asm"));
    for args in [vec!["--check", "main.atto", "--index", "facts.jsonl"],
                 vec!["main.atto", "--index", "facts.jsonl", "-o", "indexed.wasm"]] {
        let result = run(root, &args);
        assert_eq!(result.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&result.stderr).contains("E_INDEX_DEPENDENCY_UNVERIFIED"));
        assert!(!root.join("facts.jsonl").exists());
        assert!(!root.join("indexed.wasm").exists());
    }
}

#[test]
fn canonical_set_index_lineage_and_wasm_equivalence() {
    let temp=Temp::new();
    let root=&temp.0;
    let cases=[
        ("fnc main(): int { let int x = 10; set x = x + x; return x; }", 1, 3, 2, 2),
        ("fnc main(): int { let int x = 10; val int y = x; set x = y; return x; }", 2, 3, 3, 3),
    ];
    for (source,bindings,reads,writes,flows) in cases {
        std::fs::write(root.join("mutable.atto"),source).unwrap();
        let plain=run(root,&["mutable.atto","-o","plain.wasm"]);
        assert!(plain.status.success(), "{}",String::from_utf8_lossy(&plain.stderr));
        let indexed=run(root,&["mutable.atto","--index","mutable.jsonl","--index-unit","src/mutable.atto","-o","indexed.wasm"]);
        assert!(indexed.status.success(), "{}",String::from_utf8_lossy(&indexed.stderr));
        assert_eq!(std::fs::read(root.join("plain.wasm")).unwrap(),std::fs::read(root.join("indexed.wasm")).unwrap());
        let facts=std::fs::read_to_string(root.join("mutable.jsonl")).unwrap();
        let body:Vec<_>=facts.lines().filter(|l|l.contains(r#""fn":"main/0""#)).collect();
        assert_eq!(body.iter().filter(|r|r.contains(r#""kind":"binding""#)).count(),bindings,"{facts}");
        assert_eq!(body.iter().filter(|r|r.contains(r#""kind":"ref""#)&&r.contains(r#""access":"read""#)).count(),reads,"{facts}");
        assert_eq!(body.iter().filter(|r|r.contains(r#""kind":"ref""#)&&r.contains(r#""access":"write""#)).count(),writes,"{facts}");
        assert_eq!(body.iter().filter(|r|r.contains(r#""kind":"flow""#)).count(),flows,"{facts}");
        assert!(facts.contains(r#""id":"main/0#x@0""#)&&facts.contains(r#""mutable":true"#),"{facts}");
        let check=run(root,&["--check","mutable.atto","--index","check.jsonl","--index-unit","src/mutable.atto"]);
        assert!(check.status.success(),"{}",String::from_utf8_lossy(&check.stderr));
        assert_eq!(facts,std::fs::read_to_string(root.join("check.jsonl")).unwrap());
    }
    for source in [
        "fnc main(): int { val int x = 1; set x = 2; return x; }",
        "fnc main(): int { set x = 1; return x; }",
        "fnc main(): int { let int x = x; return x; }",
    ] {
        std::fs::write(root.join("mutable.atto"),source).unwrap();
        let result=run(root,&["--check","mutable.atto","--index","check.jsonl","--index-unit","src/mutable.atto"]);
        assert_eq!(result.status.code(),Some(1),"{}",String::from_utf8_lossy(&result.stderr));
        let facts=std::fs::read_to_string(root.join("check.jsonl")).unwrap();
        assert_eq!(facts.lines().count(),1,"{facts}");
        assert!(facts.contains(r#""outcome":"rejected""#),"{facts}");
    }
}

#[test]
fn dependency_evidence_is_opt_in_checked_and_no_clobber() {
    let temp=Temp::new();let root=&temp.0;
    std::fs::write(root.join("case.atto"),"fnc helper(int x): int { return x + 1; } fnc main(): int { return helper(41); }").unwrap();
    let args=["--check","case.atto","--index","bundle.json","--index-dependency-evidence"];
    let result=run(root,&args);
    assert!(result.status.success(),"{:?}",result.stderr);
    let bundle=std::fs::read_to_string(root.join("bundle.json")).unwrap();
    assert!(bundle.contains(r#""schema":"atto-index-dependency-evidence-v1""#));
    assert!(bundle.contains(r#""direct_calls":[["main/0","helper/1"]]"#));
    assert!(bundle.contains(r#""dependency_complete":false"#));
    assert_eq!(run(root,&args).status.code(),Some(2));
    assert_eq!(std::fs::read_to_string(root.join("bundle.json")).unwrap(),bundle);
    let plain=run(root,&["--check","case.atto","--index","plain.jsonl"]);
    assert!(plain.status.success());
    let facts=std::fs::read(root.join("plain.jsonl")).unwrap();
    let digest=atto_compiler::sha256::hex_digest(&facts);
    assert!(bundle.contains(&format!(r#""facts_sha256":"{digest}""#)));
    std::fs::write(root.join("bad.atto"),"fnc main(): int { return missing; }").unwrap();
    assert_eq!(run(root,&["--check","bad.atto","--index","bad.json","--index-dependency-evidence"]).status.code(),Some(1));
    assert!(!root.join("bad.json").exists());
    assert_eq!(run(root,&["case.atto","--index","unsupported.json","--index-dependency-evidence"]).status.code(),Some(2));
    assert!(!root.join("unsupported.json").exists());
}
