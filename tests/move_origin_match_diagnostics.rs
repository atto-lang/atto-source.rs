use atto_compiler::{compile, Pos};

fn assert_origin(source: &str, origin: Option<Pos>) {
    let d = compile(source).unwrap_err();
    assert_eq!(d.code, "E_MOVED", "{d:?}");
    assert_eq!(d.checked_move_origin, origin, "{d:?}");
}

#[test]
fn unguarded_scalar_match_preserves_preexisting_origin() {
    assert_origin("pub fnc main(): int {\n  val x = 42;\n  val y = take! x;\n  match true over\n    on true -> { val a = 1; }\n    on false -> { val b = 2; }\n  end\n  return x;\n}", Some(Pos { line: 3, col: 11 }));
}

#[test]
fn scalar_match_distinct_origins_and_guarded_match_remain_imprecise() {
    assert_origin("pub fnc main(): int {\n  val x = 42;\n  match true over\n    on true -> { val a = take! x; }\n    on false -> { val b = take! x; }\n  end\n  return x;\n}", None);
    assert_origin("pub fnc main(): int {\n  val x = 42;\n  val y = take! x;\n  match true over\n    on true when false -> { val a = 1; }\n    on _ -> { val b = 2; }\n  end\n  return x;\n}", None);
}

#[test]
fn unguarded_adt_match_preserves_origin_and_excludes_returning_arm() {
    assert_origin("fnc value(): Option<int> { return Some(42); }\npub fnc main(): int {\n  val x = 42;\n  match value() over\n    on Some(n) -> { return n; }\n    on None -> { val y = take! x; }\n  end\n  return x;\n}", Some(Pos { line: 6, col: 26 }));
}
