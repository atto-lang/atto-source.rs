use atto_compiler::{compile, compile_with_gradual_scalar_audit, compile_with_scalar_cfg};
use std::io::Write;
use std::process::{Command, Stdio};

const GUARDED: &str = r#"
pub fnc guarded(int a, int b): int {
    if (b > 0) { return b - 1; }
    else { return b - 1; }
}
pub fnc main(): int { return guarded(84, 43); }
"#;

#[test]
fn actual_checked_cfg_distinguishes_branch_paths_and_preserves_guest() {
    let (ordinary,cfg)=compile_with_scalar_cfg(GUARDED,"guarded.atto").unwrap();
    let (guest,report)=compile_with_gradual_scalar_audit(GUARDED,"guarded.atto","guarded").unwrap();
    assert_eq!(ordinary,guest);
    assert!(report.contains(r#""policy":"audit_only""#));
    assert!(report.contains(r#""evidence":"model_only""#));
    assert!(report.contains(r#""callable":"guarded""#));
    assert!(report.contains(&format!(r#""cfg_sha256":"{}""#,atto_compiler::sha256::hex_digest(cfg.as_bytes()))));
    assert!(report.contains(&format!(r#""guest_sha256":"{}""#,atto_compiler::sha256::hex_digest(&guest))));
    assert_eq!(report.matches(r#""op":"CheckedSubtract""#).count(),2);
    assert_eq!(report.matches(r#""result":"model_safe""#).count(),1);
    assert_eq!(report.matches(r#""result":"unknown""#).count(),1);
    assert_eq!(report.matches(r#""disposition":"no_change_requested""#).count(),2);
}

#[test]
fn unknown_selector_and_invalid_source_do_not_produce_reports() {
    assert!(compile_with_gradual_scalar_audit(GUARDED,"guarded.atto","missing").is_err());
    assert!(compile_with_gradual_scalar_audit(GUARDED,"../guarded.atto","guarded").is_err());
    assert!(compile_with_gradual_scalar_audit("pub fnc main(): int { return false; }","invalid.atto","main").is_err());
}

#[test]
fn opaque_call_does_not_certify_selected_caller() {
    let (_,report)=compile_with_gradual_scalar_audit(GUARDED,"guarded.atto","main").unwrap();
    assert!(report.contains(r#""coverage":"unsupported""#));
    assert!(report.contains(r#""reason":"opaque_call""#));
    assert!(report.contains(r#""obligations":[]"#));
}

#[test]
fn independent_unannotated_callable_is_not_required_to_prove_arithmetic() {
    let source=r#"
pub fnc risky(int a, int b): int { return a + b; }
pub fnc bounded(int a): int {
    if (a > 0) { return a - 1; }
    else { return 0; }
}
pub fnc main(): int { return bounded(43); }
"#;
    let (guest,report)=compile_with_gradual_scalar_audit(source,"mixed.atto","bounded").unwrap();
    assert_eq!(guest,compile_with_scalar_cfg(source,"mixed.atto").unwrap().0);
    assert_eq!(report.matches(r#""result":"model_safe""#).count(),1);
    assert!(!report.contains(r#""callable":"risky""#));
    let (_,other)=compile_with_gradual_scalar_audit(source,"mixed.atto","risky").unwrap();
    assert_eq!(other.matches(r#""result":"unknown""#).count(),1);
}

#[test]
fn audit_refuses_a_checked_division_like_the_scalar_index() {
    let source=r#"
pub fnc guarded(int a, int b): int {
    if (b > 0) { return Integer.div_trunc(a, b); }
    else { return Integer.div_trunc(a, b); }
}
pub fnc main(): int { return guarded(84, 2); }
"#;
    // The program is valid. Neither record can describe its division yet.
    assert!(compile(source).is_ok());
    let ordinary=compile_with_scalar_cfg(source,"division.atto").unwrap_err();
    let audited=compile_with_gradual_scalar_audit(source,"division.atto","guarded").unwrap_err();
    assert_eq!(ordinary.code,audited.code);
    assert_eq!(ordinary.message,audited.message);
    assert_eq!(ordinary.code,"E_INDEX_CFG_UNSUPPORTED");
}

#[test]
fn equivalent_constant_operand_order_preserves_compiled_audit() {
    let reversed=GUARDED.replace("b > 0","0 < b");
    let (guest,report)=compile_with_gradual_scalar_audit(&reversed,"reversed.atto","guarded").unwrap();
    assert_eq!(guest,compile_with_scalar_cfg(&reversed,"reversed.atto").unwrap().0);
    assert_eq!(report.matches(r#""result":"model_safe""#).count(),1);
    assert_eq!(report.matches(r#""result":"unknown""#).count(),1);
    assert_eq!(report.matches(r#""disposition":"no_change_requested""#).count(),2);
}

#[test]
fn relational_subtraction_tracks_the_taken_branch_and_preserves_checked_wasm() {
    let runner = r#"
const assert = require('node:assert/strict');
const wasm = require('node:fs').readFileSync(0);
const guest = new WebAssembly.Instance(new WebAssembly.Module(wasm), {}).exports;
if (process.argv[1] === 'overflow') {
    assert.throws(() => guest.main(), WebAssembly.RuntimeError);
    assert.equal(guest.panic_code.value, 1);
} else {
    assert.equal(guest.main(), 42n);
    assert.equal(guest.panic_code.value, 0);
}
"#;
    for order in ["a >= b", "b <= a"] {
        for (inputs, expected) in [
            ("43, 1", "success"),
            ("(0 - 9223372036854775807 - 1), 1", "overflow"),
        ] {
            let source = format!(
                "pub fnc difference(int a, int b): int {{
                    if (b >= 0) {{
                        if ({order}) {{ return a - b; }}
                        else {{ return a - b; }}
                    }} else {{ return 0; }}
                }}
                pub fnc main(): int {{ return difference({inputs}); }}"
            );
            let (guest, report) = compile_with_gradual_scalar_audit(
                &source, "difference.atto", "difference",
            ).unwrap();
            assert_eq!(guest, compile_with_scalar_cfg(&source, "difference.atto").unwrap().0);
            let rows: Vec<_> = report
                .split('{')
                .filter(|row| row.contains(r#""op":"CheckedSubtract""#))
                .collect();
            assert_eq!(rows.len(), 2, "{report}");
            assert!(rows[0].contains(r#""block":"b3""#) && rows[0].contains(r#""result":"model_safe""#), "{report}");
            assert!(rows[1].contains(r#""block":"b4""#) && rows[1].contains(r#""result":"unknown""#), "{report}");
            assert_eq!(report.matches(r#""disposition":"no_change_requested""#).count(), 2);
            let mut node = Command::new("node")
                .args(["-e", runner, expected])
                .stdin(Stdio::piped())
                .spawn()
                .expect("Node required to execute compiled Wasm");
            node.stdin.take().unwrap().write_all(&guest).unwrap();
            assert!(node.wait().unwrap().success(), "{order}, {inputs}");
        }
    }
}
