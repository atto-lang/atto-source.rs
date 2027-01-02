//! Semantic forward-port of the quorum invariant from historical PR #153.
//! Uses today's typed scalar return-match grammar, not the obsolete pair syntax.
//! The widened oracle is independent of compiler arithmetic and lowering.
use std::{fs, path::PathBuf, process::Command, time::{SystemTime, UNIX_EPOCH}};

const EDGES: [i64; 14] = [
    i64::MIN, i64::MIN + 1, -2, -1, 0, 1, 2, 3, 4,
    i64::MAX / 2, i64::MAX / 2 + 1, i64::MAX - 2, i64::MAX - 1, i64::MAX,
];

fn oracle(v: i64, a: i64) -> bool {
    v >= 1 && a >= 1 && a <= v && 2 * i128::from(a) > i128::from(v)
}

fn guarded(v: i64, a: i64) -> bool {
    if v < 1 || a < 1 || a > v { return false; }
    a > v / 2
}

#[test]
fn quorum_model_equivalence_and_mutation_controls() {
    let mut cases = 0;
    let mut nonstrict = 0;
    let mut missing_upper_bound = 0;
    let mut check = |v: i64, a: i64| {
        let expected = oracle(v, a);
        assert_eq!(guarded(v, a), expected, "v={v}, a={a}");
        if v >= 1 && a >= 1 && a <= v {
            assert_eq!(a > v.checked_sub(a).unwrap(), expected);
        }
        nonstrict += usize::from((v >= 1 && a >= 1 && a <= v && a >= v / 2) != expected);
        missing_upper_bound += usize::from((v >= 1 && a >= 1 && a > v / 2) != expected);
        cases += 1;
    };
    for v in -128..=128 {
        for a in -128..=128 { check(v, a); }
    }
    for v in EDGES {
        for a in EDGES { check(v, a); }
    }
    assert_eq!((cases, nonstrict, missing_upper_bound), (66245, 132, 8164));
}

const QUORUM: &str = r#"
fnc has_quorum(int voters, int acknowledgements): bool {
    return match<bool> voters over
        on n when n < 1 -> false,
        on n when acknowledgements < 1 -> false,
        on n when acknowledgements > n -> false,
        on n when acknowledgements > Integer.div_trunc(n, 2) -> true,
        on _ -> false
    end;
}
"#;

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

#[test]
fn quorum_source_executes_boundary_guests() {
    let dir = Temp(std::env::temp_dir().join(format!(
        "atto-quorum-{}-{}", std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
    )));
    fs::create_dir(&dir.0).unwrap();
    let engine = dir.0.join("guest.cjs");
    fs::write(&engine, r#"
const fs = require('node:fs');
const assert = require('node:assert/strict');
const mod = new WebAssembly.Module(fs.readFileSync(process.argv[2]));
assert.deepEqual(WebAssembly.Module.imports(mod), []);
const g = new WebAssembly.Instance(mod, {});
assert.equal(g.exports.main(), 42n);
assert.equal(g.exports.panic_code.value, 0);
"#).unwrap();
    let mut pairs = Vec::new();
    for v in EDGES {
        for a in EDGES { pairs.push((v, a)); }
    }
    for (batch, chunk) in pairs.chunks(8).enumerate() {
        let mut source = format!("{QUORUM}\npub fnc main(): int {{\n");
        for (i, &(v, a)) in chunk.iter().enumerate() {
            let negation = if oracle(v, a) { "!" } else { "" };
            source.push_str(&format!(
                "if {negation}has_quorum({v}, {a}) then return {}; fi\n", i + 1
            ));
        }
        source.push_str("return 42; }\n");
        let bytes = atto_compiler::compile(&source)
            .unwrap_or_else(|d| panic!("quorum batch {batch}: {d}"));
        let wasm = dir.0.join(format!("batch-{batch}.wasm"));
        fs::write(&wasm, bytes).unwrap();
        let output = Command::new("node").arg(&engine).arg(&wasm).output()
            .expect("Node is required for actual Wasm execution");
        assert!(output.status.success(), "batch {batch}: {output:?}");
    }
    assert_eq!(pairs.len(), 196);
}

#[test]
fn quorum_match_rejects_invalid_guards_and_arms() {
    for (body, code) in [
        ("on n when n -> true, on _ -> false", "E_TYPE"),
        ("on n when n > 0 -> 1, on _ -> false", "E_TYPE"),
        ("on n when n > 0 -> true", "E_MATCH"),
    ] {
        let source = format!(
            "fnc q(int v): bool {{ return match<bool> v over {body} end; }} pub fnc main(): int {{ return 0; }}"
        );
        let error = atto_compiler::compile(&source).expect_err("invalid match emitted a guest");
        assert_eq!(error.code, code, "{body}: {error}");
    }
}
