//! `i64` and `int64` are `int`, `int32` is `i32`, and `uint`/`uint64` are `u64`
//! (atto-spec automatic-prelude-v1).
use oreslang_source_rs::{compile, compile_guarded_i32, compile_static_checked_i32};

#[test]
fn spellings_of_one_width_give_the_same_object() {
    let program = "fnc add(@ a, @ b): @ { return a + b; }\npub fnc main(@ x): @ { const @ y = add(x, 2); return y; }";
    let want = compile(&program.replace('@', "int")).expect("int");
    for name in ["i64", "int64"] {
        assert!(
            compile(&program.replace('@', name)).expect(name) == want,
            "{name}"
        );
    }
    assert!(compile("fnc add(i64 a, int b): int64 { return a + b; }\npub fnc main(int64 x): int { const i64 y = add(x, 2); return y; }").unwrap() == want);

    let guarded = "pub fnc main(@ x): @ { do if x > 0 then return 1; fi return 0; }";
    assert!(
        compile_guarded_i32(&guarded.replace('@', "i32")).unwrap()
            == compile_guarded_i32(&guarded.replace('@', "int32")).unwrap()
    );
    assert!(
        compile_static_checked_i32(&guarded.replace('@', "i32")).unwrap()
            == compile_static_checked_i32(&guarded.replace('@', "int32")).unwrap()
    );
}

#[test]
fn a_width_never_changes() {
    let guarded = "pub fnc main(@ x): @ { do if x > 0 then return 1; fi return 0; }";
    for name in ["int", "i64", "int64", "uint", "uint32", "Int32"] {
        assert!(
            compile_guarded_i32(&guarded.replace('@', name)).is_err(),
            "{name}"
        );
    }
    for name in ["i32", "int32", "uint64", "boolean", "Int64"] {
        assert!(
            compile(&format!("pub fnc main({name} x): {name} {{ return x; }}")).is_err(),
            "{name}"
        );
    }
}
