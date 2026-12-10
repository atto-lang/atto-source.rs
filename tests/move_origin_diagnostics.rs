use atto_compiler::{compile, Pos};
#[test]
fn straight_line_move_origin_is_checker_owned() {
    let src = "pub fnc main(): int {\n  val x = 42;\n  val y = take! x;\n  return x;\n}";
    let d = compile(src).unwrap_err();
    assert_eq!(d.code, "E_MOVED");
    assert_eq!(d.checked_move_origin, Some(Pos { line: 3, col: 11 }));
    assert_eq!(d.pos, Pos { line: 4, col: 10 });
}
#[test]
fn branching_denial_does_not_claim_one_origin() {
    let src = "pub fnc main(): int {\n  val x = 42;\n  if true then\n    val y = take! x;\n  fi\n  return x;\n}";
    let d = compile(src).unwrap_err();
    assert_eq!(d.code, "E_MOVED");
    assert_eq!(d.checked_move_origin, None);
}
#[test]
fn unrelated_diagnostic_has_no_origin() {
    let d = compile("pub fnc main(): int { return missing; }").unwrap_err();
    assert_eq!(d.checked_move_origin, None);
    let src = "pub fnc main(): int { val x = 42; val y = take! x; return y; }";
    assert!(compile(src).is_ok());
}
