use atto_compiler::{compile,compile_with_error_path_census,error_path_census::Kind,sha256::hex_digest};

#[test]
fn checked_main_census_preserves_guest_bytes_and_identity(){
    let source="fnc main(): int { return 42; }";
    let ordinary=compile(source).unwrap();
    let (guest,census)=compile_with_error_path_census(source).unwrap();
    assert_eq!(ordinary,guest);
    assert_eq!(census.source_sha256,hex_digest(source.as_bytes()));
    assert_eq!(census.guest_sha256,hex_digest(&guest));
    assert_eq!(census.function_name,"main");
    assert_eq!(census.nodes.len(),1);
    assert_eq!(census.nodes[0].kind,Kind::Return);
    assert!(!census.complete()&&!census.proof_available()&&census.unknown_remainder());
}
#[test]
fn checked_nonliteral_return_is_not_asserted_clean(){
    let source="fnc main(): int { let x = 42; return x; }";
    let (guest,census)=compile_with_error_path_census(source).unwrap();
    assert_eq!(guest,compile(source).unwrap());
    assert_eq!(census.nodes[0].kind,Kind::Gap);
    assert!(!census.proof_available());
}
#[test]
fn invalid_source_never_gets_a_census(){
    for source in ["\0","fnc main(): int { return true; }"]{
        assert!(compile_with_error_path_census(source).is_err());
    }
}


#[test]
fn checked_source_catch_candidate_preserves_guest_bytes(){
    use atto_compiler::error_path_census::LexicalRoute;
    let source=r#"fnc main(): int {
        try { throw Error("bad"); }
        catch (Error e) { return 7; }
        return 9;
    }"#;
    let ordinary=compile(source).unwrap();
    let (guest,census)=compile_with_error_path_census(source).unwrap();
    assert_eq!(guest,ordinary);
    let handlers=&census.lexical_handlers;
    assert_eq!(handlers.catches.len(),1);
    assert_eq!(handlers.events.len(),1);
    assert_eq!(handlers.events[0].kind,Kind::Throw);
    assert_eq!(handlers.events[0].route,LexicalRoute::CatchCandidate(handlers.catches[0].ordinal));
    assert!(handlers.opaque_regions>0);
    assert!(!census.complete()&&!census.proof_available());
}
