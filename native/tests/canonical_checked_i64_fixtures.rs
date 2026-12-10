//! Exact historical Java-origin source fixtures for native signed-i64 preflight.
use oreslang_source_rs::compile_preflight_checked_i64;

#[test]
fn canonical_checked_overflow_sources_reject_before_native_emission() {
    for (name, source) in [
        ("checked-add-overflow.atto", include_str!("../../tests/fixtures/atto_scalar_checked_v1/checked-add-overflow.atto")),
        ("checked-sub-overflow.atto", include_str!("../../tests/fixtures/atto_scalar_checked_v1/checked-sub-overflow.atto")),
        ("checked-mul-overflow.atto", include_str!("../../tests/fixtures/atto_scalar_checked_v1/checked-mul-overflow.atto")),
        ("eager-unused-overflow.atto", include_str!("../../tests/fixtures/atto_scalar_checked_v1/eager-unused-overflow.atto")),
    ] {
        assert!(source.ends_with('\n'), "{name}: missing canonical newline");
        let error = compile_preflight_checked_i64(source).expect_err("preflight must reject");
        assert!(error.starts_with("checked_overflow:"), "{name}: {error}");
    }
}
