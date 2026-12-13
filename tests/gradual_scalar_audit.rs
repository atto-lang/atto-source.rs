use atto_compiler::{compile_with_gradual_scalar_audit, compile_with_scalar_cfg};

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
fn unsupported_dynamic_division_preserves_original_compiler_rejection() {
    let source=r#"
pub fnc guarded(int a, int b): int {
    if (b > 0) { return a / b; }
    else { return a / b; }
}
pub fnc main(): int { return guarded(84, 2); }
"#;
    let ordinary=compile_with_scalar_cfg(source,"division.atto").unwrap_err();
    let audited=compile_with_gradual_scalar_audit(source,"division.atto","guarded").unwrap_err();
    assert_eq!(ordinary.code,audited.code);
    assert_eq!(ordinary.message,audited.message);
    assert_eq!(ordinary.code,"E_UNSUPPORTED");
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
