use atto_compiler::{compile,compile_with_loan_binding_census,loan_binding_census::Kind};
const CLASS:&str="define class C as pub let int x = 21; end ";
#[test]
fn actual_shared_loan_repeated_typed_reads_and_end(){
 let s=format!("{CLASS}pub fnc main(): int {{ val c = new C(); val v = borrow! c; return v.x + v.x; }}");
 let (bytes,r)=compile_with_loan_binding_census(&s).unwrap();
 assert_eq!(bytes,compile(&s).unwrap());assert_eq!(r.len(),1);
 let b=&r[0];assert_eq!(b.kind,Kind::SharedClass);assert_eq!((b.owner,b.alias,b.issue,b.end),(0,1,1,Some(2)));assert_eq!(b.reads,vec![2,2]);
}
#[test]
fn scalar_snapshot_does_not_claim_live_loan(){
 let s="pub fnc main(): int { let n = 21; val v = borrow! n; set n <- 7; return v+v; }";
 let (bytes,r)=compile_with_loan_binding_census(s).unwrap();
 assert_eq!(bytes,compile(s).unwrap());assert_eq!(r.len(),1);
 assert_eq!(r[0].kind,Kind::ScalarSnapshot);assert_eq!(r[0].end,None);assert_eq!(r[0].reads,vec![3,3]);
}
#[test]
fn field_snapshot_and_mutable_class_have_distinct_provenance(){
 let field=format!("{CLASS}pub fnc main(): int {{ val c = new C(); val v = borrow! c.x; return v+v; }}");
 let (bytes,r)=compile_with_loan_binding_census(&field).unwrap();
 assert_eq!(bytes,compile(&field).unwrap());assert_eq!(r[0].kind,Kind::FieldSnapshot);assert_eq!(r[0].field,Some(0));assert_eq!(r[0].reads,vec![2,2]);
 let mutclass=format!("{CLASS}pub fnc main(): int {{ let mut c = new C(); val v = borrow! mut c; v.x = 42; return v.x; }}");
 let (bytes,r)=compile_with_loan_binding_census(&mutclass).unwrap();
 assert_eq!(bytes,compile(&mutclass).unwrap());assert_eq!(r[0].kind,Kind::MutableClass);assert_eq!(r[0].reads,vec![2,3]);
}
#[test]
fn unsupported_or_rejected_does_not_publish_and_guard_resets(){
 for s in [
 "pub fnc main(): int { let n = 21; val v = borrow! n; if true { return v+v; } else {return 0;} }",
 "pub fnc main(): int { let n = 21; val v = borrow! mut n; return v; }",
 "fnc twice(int x):int{return x+x;} pub fnc main(): int { let n=21; val v=borrow! n; return twice(v); }"
 ]{assert!(compile_with_loan_binding_census(s).is_err(),"{s}");}
 assert!(compile_with_loan_binding_census("pub fnc main():int{return 42;}").unwrap().1.is_empty());
}

#[test]
fn overlapping_shared_loans_and_disjoint_exclusive_epochs(){
 let shared=format!("{CLASS}pub fnc main(): int {{ let c = new C(); val a = borrow! c; val b = borrow! c; return a.x+b.x; }}");
 let (bytes,r)=compile_with_loan_binding_census(&shared).unwrap();
 assert_eq!(bytes,compile(&shared).unwrap());assert_eq!(r.len(),2);
 assert!(r.iter().all(|b|b.kind==Kind::SharedClass));
 let disjoint=format!("{CLASS}pub fnc main(): int {{ let mut c = new C(); val a = borrow! mut c; a.x = 42; val n=a.x; val b=borrow! c; return b.x+n; }}");
 let (bytes,r)=compile_with_loan_binding_census(&disjoint).unwrap();
 assert_eq!(bytes,compile(&disjoint).unwrap());assert_eq!(r.len(),2);
 assert_eq!(r[0].kind,Kind::MutableClass);assert_eq!(r[1].kind,Kind::SharedClass);
 assert!(r[0].end.unwrap()<r[1].issue);
 let invalid=format!("{CLASS}pub fnc main(): int {{ let mut c = new C(); val a = borrow! c; val b = borrow! mut c; return a.x+b.x; }}");
 assert!(compile(&invalid).is_err());assert!(compile_with_loan_binding_census(&invalid).is_err());
}
