use atto_compiler::{compile, compile_js};

#[test]
fn nominal_type_is_not_array_data() {
    let source = include_str!("fixtures/fail/999-class-type-as-list-element.atto");
    assert_eq!(compile(source).expect_err("nominal type is not a value").code, "E_TYPE_NOT_VALUE");
    assert_eq!(compile_js(source).expect_err("nominal type is not a value").code, "E_TYPE_NOT_VALUE");
}

#[test]
fn javascript_accepts_scalar_arrays_and_both_targets_refuse_object_arrays() {
    for source in [
        "pub fnc main(): int { val values = [42]; return 0; }",
        "pub fnc main(): int { val x = 42; val values = [x]; return 0; }",
    ] {
        // Scalar array lowering is shared with the executable scalar-array-esm suite.
        compile(source).expect("scalar array in Wasm");
        let js = compile_js(source).expect("scalar array in JavaScript");
        assert!(js.contains("export function instantiate("));
    }
    let objects = "define class Parcel as end pub fnc main(): int { val values = [new Parcel()]; return 0; }";
    assert_eq!(compile(objects).expect_err("no lowering for arrays of objects").code, "E_UNSUPPORTED");
    assert_eq!(compile_js(objects).expect_err("no lowering for arrays of objects").code, "E_UNSUPPORTED");
}
