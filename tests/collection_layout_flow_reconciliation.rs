//! Static typed layout and ownership-flow reconciliation; not guest evidence.
use atto_compiler::{collection_types::{self, LiteralType as T}, diag::Diagnostic, lexer, parser::Parser};
fn analyze(body: &str) -> Result<Vec<collection_types::TypedBinding>, Diagnostic> {
    let source = format!("fnc main(): int {{\n{body}\nreturn 0;\n}}");
    let program = Parser::new(lexer::lex(&source)?).parse_program()?;
    collection_types::analyze(&program)
}
#[test]
fn closed_row_tracks_source_order_and_lexical_scalar_types() {
    let typed = analyze("let n=40; val Record<{a: int,z: bool}> r=Record.of(z=true,a=n+2);").unwrap();
    assert_eq!(typed[0].value.ty,T::Record(vec![("a".into(),T::Int),("z".into(),T::Bool)]));
    assert_eq!(typed[0].value.source_to_record_slot,vec![1,0]);
    assert_eq!(typed[0].value.children[0].ty,T::Bool);
    assert_eq!(typed[0].value.children[1].ty,T::Int);
}
#[test]
fn nested_factories_cannot_hide_invalid_hash_keys_or_implicit_aliases() {
    assert_eq!(analyze("val Record<{m: Map<float,int>}> r=Record.of(m={});").unwrap_err().code,"E_MAP_KEY");
    assert_eq!(analyze("val a=Array.of(1,2); val r=Record.of(x=a);").unwrap_err().code,"E_OWNERSHIP");
}
#[test]
fn closed_record_members_are_not_inferred_from_unknown_names() {
    assert_eq!(analyze("val r=Record.of(x=missing);").unwrap_err().code,"E_UNBOUND");
    assert_eq!(analyze("val Record<{a: int,b: bool}> r=Record.of(a=1);").unwrap_err().code,"E_NO_FIELD");
}
#[test]
fn open_record_does_not_gain_static_presence_by_construction() {
    assert_eq!(analyze("let Record r=Record.of(x=1); let x=r.x;").unwrap_err().code,"E_FIELD_PRESENCE");
}
