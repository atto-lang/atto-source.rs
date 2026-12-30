//! Preserve original fixture and expected diagnostic; never admit mixed nominal execution.
#[test]
fn original_fixture() {
 let src=include_str!("fixtures/fail/1000-class-type-as-generic-value.atto");
 let e=atto_compiler::compile(src).unwrap_err();
 assert_eq!(e.code,"E_TYPE_NOT_VALUE");
 assert_eq!(e.pos.line,7);
}
#[test]
fn probe_does_not_admit_mixed_nominal_source(){
 for src in [
 "define class Parcel as end fnc identity<T>(T item): T { return item; } pub fnc main(): int { val int Parcel = 42; return identity(Parcel); }",
 "define class Parcel as end fnc identity<T>(T item): T { return item; } pub fnc main(): int { return identity<int>(42); }",
 "define class Parcel as end fnc identity<T>(T item): T { return item; } pub fnc main(): int { return identity(42); }",
 "define class Parcel as end fnc identity<T>(T item): T { return item; } pub fnc main(): int { return other.identity(Parcel); }",
 "define class Parcel as end fnc identity<T>(T item): T { return item; } pub fnc main(): int { val identity = 1; return identity(Parcel); }",
 ] {
  assert_eq!(atto_compiler::compile(src).unwrap_err().code,"E_UNSUPPORTED","{src}");
 }
}

#[test]
fn original_payload_enum_is_not_a_named_pattern() {
 let e=atto_compiler::compile(include_str!("fixtures/fail/67-enum-payload.atto")).unwrap_err();
 assert_eq!(e.code,"E_UNSUPPORTED");
}
