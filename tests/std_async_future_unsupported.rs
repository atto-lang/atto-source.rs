//! std.async Future composition (atto-spec language/std-async-composition-v1)
//! is not lowered by the browser compiler. Each operation must be rejected
//! with its own positioned E_UNSUPPORTED diagnostic and no Wasm artifact,
//! never misreported as an unknown name and never emulated.
use atto_compiler::compile;

const OPS: &[&str] = &["all", "race", "first", "all_settled", "any", "map_limit", "parallel_limit"];

#[test]
fn every_std_async_future_operation_rejects_before_emitting_wasm() {
    for op in OPS {
        let src = format!("pub fnc main(): int {{\n  val x = Future.{op}(1);\n  return 0;\n}}\n");
        let diagnostic = compile(&src).expect_err("Future composition must not emit Wasm").to_string();
        assert!(diagnostic.contains("E_UNSUPPORTED"), "{op}: {diagnostic}");
        assert!(diagnostic.contains(&format!("Future.{op}")), "{op}: {diagnostic}");
        assert!(diagnostic.contains("2:"), "{op} diagnostic must be positioned: {diagnostic}");
    }
}

#[test]
fn unknown_future_member_is_unbound_not_unsupported() {
    let diagnostic = compile("pub fnc main(): int {\n  val x = Future.mapLimit(1);\n  return 0;\n}\n")
        .expect_err("unknown member").to_string();
    assert!(diagnostic.contains("E_UNBOUND"), "{diagnostic}");
    assert!(diagnostic.contains("unknown Future member 'mapLimit'"), "{diagnostic}");
}

#[test]
fn a_user_class_named_future_is_not_the_namespace() {
    let src = "define class Future as\n  pub fnc all(int x): int { return x; }\nend\npub fnc main(): int {\n  return Future.all(4);\n}\n";
    if let Err(d) = compile(src) {
        assert!(!d.to_string().contains("std.async"), "shadowed Future must not hit the namespace rule: {d}");
    }
}
