
use atto_compiler::{compile,compile_with_shared_class_loan_wire};
const SOURCE:&str="define class C as pub let int value = 21; end pub fnc main(): int { val x = new C(); val a = borrow! x; return a.value + a.value; }";
const GENERIC:&str="define class C as pub let int value = 21; end fnc id<T, lt! a>(Borrow<T, lt=a> x): Borrow<T, lt=a> { return x; } pub fnc main(): int { val x = new C(); val a = id(x); return a.value + a.value; }";
#[test]
fn current_checked_guest_and_wire(){
 for source in [SOURCE,GENERIC]{
  let (bytes,wire)=compile_with_shared_class_loan_wire(source).unwrap();
  assert_eq!(bytes,compile(source).unwrap());
  assert!(wire.starts_with("ATTO_LOAN_CFG_V1\nF|main|1|"));
  assert!(wire.ends_with("END\n"));
  assert_eq!(wire.matches("|I|").count(),1);
  assert_eq!(wire.matches("|E|").count(),1);
  assert!(wire.contains("2:1,2:1"));
  assert_eq!(wire,compile_with_shared_class_loan_wire(source).unwrap().1);
 }
}
#[test]
fn unsupported_division_and_scalar_snapshot_fail_closed(){
 for source in [SOURCE.replace("a.value + a.value","Integer.div_trunc(a.value, 1)"),"pub fnc main(): int { val x = 42; val a = borrow! x; return a; }".into()]{
  assert!(compile(&source).is_ok());
  assert!(compile_with_shared_class_loan_wire(&source).is_err());
 }
}
