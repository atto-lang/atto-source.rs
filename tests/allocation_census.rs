use atto_compiler::{compile,compile_with_allocation_census};
#[test]
fn actual_typed_class_allocations_are_counted_per_call_occurrence(){
 let source="define class C as pub let int x = 21; end fnc make(): int { val c = new C(); return c.x; } pub fnc main(): int { return make()+make(); }";
 let (bytes,c)=compile_with_allocation_census(source).unwrap();
 assert_eq!(bytes,compile(source).unwrap());
 assert!(c.heap_enabled);assert_eq!(c.bytes,16);assert_eq!(c.allocations.len(),2);
 assert_eq!(c.allocations[0],c.allocations[1]);
 assert_eq!(c,compile_with_allocation_census(source).unwrap().1);
}
#[test]
fn scalar_path_has_no_allocation_and_unchanged_guest(){
 let source="fnc twice(int x): int { return x+x; } pub fnc main(): int { return twice(21); }";
 let (bytes,c)=compile_with_allocation_census(source).unwrap();
 assert_eq!(bytes,compile(source).unwrap());assert!(!c.heap_enabled);assert_eq!(c.bytes,0);assert!(c.allocations.is_empty());
}
#[test]
fn uncalled_constructor_does_not_count_as_executed_allocation(){
 let source="define class C as pub let int x = 42; end pub fnc main(): int { return 42; }";
 let (_,c)=compile_with_allocation_census(source).unwrap();
 assert!(c.heap_enabled);assert_eq!(c.bytes,0);assert!(c.allocations.is_empty());
}
#[test]
fn unsupported_profiles_do_not_get_counts(){
 for s in ["pub fnc main(): int { if true { return 42; } else { return 7; } }",
 "pub fnc main(): int { stdio.println(42); return 0; }",
 "pub fnc main(): int { return true; }"]{
 assert!(compile_with_allocation_census(s).is_err(),"{s}");}
}
