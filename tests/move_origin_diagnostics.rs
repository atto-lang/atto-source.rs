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

#[test]
fn if_join_preserves_only_unanimous_checked_origin() {
    let prior = "pub fnc main(): int {\n  val x = 42;\n  val y = take! x;\n  if true then\n    val z = 1;\n  fi\n  return x;\n}";
    let d = compile(prior).unwrap_err();
    assert_eq!(d.code, "E_MOVED");
    assert_eq!(d.checked_move_origin, Some(Pos { line: 3, col: 11 }));
    let distinct = "pub fnc main(): int {\n  val x = 42;\n  if true then\n    val a = take! x;\n  else\n    val b = take! x;\n  fi\n  return x;\n}";
    let d = compile(distinct).unwrap_err();
    assert_eq!(d.code, "E_MOVED");
    assert_eq!(d.checked_move_origin, None);
    let exiting = "pub fnc main(): int {\n  val x = 42;\n  if true then\n    return 1;\n  else\n    val y = take! x;\n  fi\n  return x;\n}";
    let d = compile(exiting).unwrap_err();
    assert_eq!(d.code, "E_MOVED");
    assert_eq!(d.checked_move_origin, Some(Pos { line: 6, col: 13 }));
}

#[test]
fn reassignment_clears_old_origin_and_next_move_is_exact() {
    let src = "pub fnc main(): int {\n  let mut x = 42;\n  val y = take! x;\n  set x <- 7;\n  val z = take! x;\n  return x;\n}";
    let d=compile(src).unwrap_err();
    assert_eq!(d.code,"E_MOVED","{d:?}");
    assert_eq!(d.checked_move_origin,Some(Pos {line:5,col:11}));
}
