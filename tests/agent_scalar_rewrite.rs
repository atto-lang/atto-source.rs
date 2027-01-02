use atto_compiler::compare_scalar_rewrite_v1;
const A:&str="fnc main():int{return 42;}";
#[test]
fn actual_scalar_projection_and_guest_comparison() {
    let git="a".repeat(40);
    let (same,report)=compare_scalar_rewrite_v1(A,"// formatting only\nfnc main(): int { return 42; }\n","src/main.atto",&git).unwrap();
    assert!(same);
    assert!(report.contains("\"cfg_equal\":true,\"guest_equal\":true"));
    assert!(report.contains("\"state\":\"IDENTICAL_PROJECTION_AND_GUEST\""));
    assert!(report.contains("\"can_apply_fixes\":false"));
    for candidate in ["fnc main():int{return 43;}","fnc main():int{return 40+2;}"] {
        let (same,report)=compare_scalar_rewrite_v1(A,candidate,"src/main.atto",&git).unwrap();
        assert!(!same);
        assert!(report.contains("\"state\":\"DIFFERENT_PROJECTION_OR_GUEST\""));
    }
}
#[test]
fn rejects_unadmitted_or_rejected_programs() {
    let git="a".repeat(40);
    for bad in [A,"fnc main():int{return true;}","fnc main():int{stdio.println(42);return 0;}"] {
        assert!(compare_scalar_rewrite_v1(A,bad,"src/main.atto",&git).is_err());
    }
    assert!(compare_scalar_rewrite_v1(A,"fnc main():int{return 43;}","../main.atto",&git).is_err());
}
