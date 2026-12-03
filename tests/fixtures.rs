//! Native-host checks over the shared fixture corpus (the Node harness runs
//! the same corpus through the wasm32 build and executes the guests).
use std::fs;

fn header<'a>(src: &'a str, key: &str) -> Option<&'a str> {
    let prefix = format!("// {key}: ");
    src.lines().find_map(|l| l.strip_prefix(prefix.as_str()))
}

fn corpus(kind: &str) -> Vec<(String, String)> {
    let mut v: Vec<_> = fs::read_dir(format!("tests/fixtures/{kind}"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "atto"))
        .map(|p| (p.display().to_string(), fs::read_to_string(&p).unwrap()))
        .collect();
    v.sort();
    v
}

// Preserve corpus order and all existing acceptance criteria, but report
// every mismatch in a run. A failure must still fail the entire test.
fn check_corpus(
    cases: impl IntoIterator<Item = (String, String)>,
    mut check: impl FnMut(&str) -> Result<(), String>,
) -> Result<(), String> {
    let mut count = 0;
    let mut failures = Vec::new();
    for (name, src) in cases {
        count += 1;
        if let Err(reason) = check(&src) {
            failures.push(format!("{name}: {reason}"));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{} of {count} fixtures failed:\n{}",
            failures.len(),
            failures.join("\n")
        ))
    }
}

// Keep independent checks visible even when a single fixture fails twice.
fn finish_checks(failures: Vec<String>) -> Result<(), String> {
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; "))
    }
}

#[test]
fn fixture_reporting_preserves_multiple_checks_per_case() {
    assert!(finish_checks(Vec::new()).is_ok());
    assert_eq!(
        finish_checks(vec!["wrong code".to_string(), "wrong line".to_string()]).unwrap_err(),
        "wrong code; wrong line"
    );
}

#[test]
fn fixture_reporting_preserves_order_and_failure_status() {
    let cases = [
        ("a.atto".to_string(), "bad-a".to_string()),
        ("b.atto".to_string(), "good".to_string()),
        ("c.atto".to_string(), "bad-c".to_string()),
    ];
    let mut visited = Vec::new();
    let failure = check_corpus(cases.clone(), |src| {
        visited.push(src.to_string());
        if src == "good" {
            Ok(())
        } else {
            Err(src.to_string())
        }
    })
    .unwrap_err();
    assert_eq!(visited, ["bad-a", "good", "bad-c"]);
    assert_eq!(failure, "2 of 3 fixtures failed:\na.atto: bad-a\nc.atto: bad-c");
    assert!(check_corpus(cases, |_| Ok(())).is_ok());
}

#[test]
fn positive_fixtures_compile_to_valid_looking_modules() {
    let c = corpus("pass");
    assert!(c.len() >= 25);
    check_corpus(c.into_iter().chain(corpus("panic")), |src| {
        let bytes = atto_compiler::compile(src).map_err(|d| d.to_string())?;
        let mut failures = Vec::new();
        if !bytes.starts_with(b"\0asm\x01\0\0\0") {
            failures.push("invalid or truncated Wasm header".to_string());
        }
        match atto_compiler::compile(src) {
            Ok(repeated) if repeated == bytes => {}
            Ok(_) => failures.push("deterministic compilation mismatch".to_string()),
            Err(d) => failures.push(format!("repeat compilation failed: {d}")),
        }
        finish_checks(failures)
    })
    .unwrap_or_else(|reason| panic!("{reason}"));
}

#[test]
fn negative_fixtures_fail_closed_with_expected_code() {
    let c = corpus("fail");
    assert!(c.len() >= 25);
    check_corpus(c, |src| {
        let want = header(src, "expect-error").ok_or_else(|| "no expect-error".to_string())?;
        let d = match atto_compiler::compile(src) {
            Ok(_) => return Err(format!("unexpected acceptance; expected {want}")),
            Err(d) => d,
        };
        let mut failures = Vec::new();
        if d.code != want {
            failures.push(format!("expected {want}, got {}: {d}", d.code));
        }
        if let Some(line) = header(src, "expect-line") {
            if d.pos.line.to_string() != line {
                failures.push(format!("expected line {line}, got {}", d.pos.line));
            }
        }
        finish_checks(failures)
    })
    .unwrap_or_else(|reason| panic!("{reason}"));
}

#[test]
fn diagnostics_carry_line_and_column() {
    let d = atto_compiler::compile("pub fnc main(): int {\n  val x = 1;\n  x = 2;\n  return x;\n}").unwrap_err();
    assert_eq!((d.code, d.pos.line, d.pos.col), ("E_IMMUTABLE", 3, 3));
    let d = atto_compiler::compile("pub fnc main(): int {\n  return y;\n}").unwrap_err();
    assert_eq!((d.code, d.pos.line, d.pos.col), ("E_UNBOUND", 2, 10));
}

#[test]
fn source_limit_is_enforced() {
    let big = format!("pub fnc main(): int {{ return 0; }}{}", " ".repeat(atto_compiler::SOURCE_CAP));
    assert_eq!(atto_compiler::compile(&big).unwrap_err().code, "E_SOURCE_LIMIT");
}

#[test]
fn long_operator_and_elif_chains_fail_closed_instead_of_overflowing() {
    let chain = |n: usize, op: &str| format!("pub fnc main(): int {{ return {}; }}", vec!["1"; n].join(op));
    assert!(atto_compiler::compile(&chain(250, " + ")).is_ok());
    for op in [" + ", " * ", " - ", " == ", " < "] {
        assert_eq!(atto_compiler::compile(&chain(3_000, op)).unwrap_err().code, "E_NESTING", "{op}");
    }
    let elif = |n: usize| {
        let arms = (1..n)
            .map(|i| format!("elif x eq {i} then return {i};"))
            .collect::<Vec<_>>()
            .join("\n");
        format!("pub fnc main(): int {{\nval x = 1;\nif x eq 0 then return 0;\n{arms}\nfi\nreturn 0;\n}}")
    };
    assert!(atto_compiler::compile(&elif(250)).is_ok());
    assert_eq!(atto_compiler::compile(&elif(300)).unwrap_err().code, "E_NESTING");
}

#[test]
fn legacy_switch_is_recognized_but_never_emitted(){
    let legacy=include_str!("fixtures/fail/34-match.atto");
    assert_eq!(atto_compiler::compile(legacy).unwrap_err().code,"E_UNSUPPORTED");
    for src in [
        "pub fnc main(): int { switch 1 case 1 -> { return 1; } end return 0; }",
        "pub fnc main(): int { switch 1 over case 1: return 1; default: return 0; end return 2; }",
        "pub fnc main(): int { do switch 1 case 1 -> { return 1; } end return 0; }",
    ] {
        assert!(atto_compiler::compile(src).is_err(),"{src}");
    }
}
