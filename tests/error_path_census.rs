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

#[test]
fn checked_nested_rethrow_retains_operand_provenance(){
    use atto_compiler::error_path_census::{LexicalRoute,OperandOrigin};
    let source=r#"pub fnc main(): int {
        try {
            try { throw Error("same"); }
            catch (Error original) { throw original; }
        } catch (Error outer) { stdio.println(outer.message); return 42; }
    }"#;
    let (guest,census)=compile_with_error_path_census(source).unwrap();
    assert_eq!(guest,compile(source).unwrap());
    let h=&census.lexical_handlers;
    assert_eq!(h.catches.len(),2);
    assert_eq!(h.events.len(),2);
    assert_eq!(h.catches[1].outer_catch,Some(h.catches[0].ordinal));
    assert_eq!(h.events[0].operand,OperandOrigin::FreshBuiltinError);
    assert_eq!(h.events[0].route,LexicalRoute::CatchCandidate(h.catches[1].ordinal));
    assert_eq!(h.events[1].operand,OperandOrigin::CaughtBuiltinError{handle_slot:h.catches[1].snapshot_slot});
    assert_eq!(h.events[1].route,LexicalRoute::CatchCandidate(h.catches[0].ordinal));
    assert!(!census.proof_available());
}
#[test]
fn checked_raise_bypasses_ordinary_catch_candidate(){
    use atto_compiler::error_path_census::{LexicalRoute,OperandOrigin};
    let source=r#"pub fnc main(): int {
        try { raise Error("raised"); }
        catch (Error e) { return 7; }
    }"#;
    let (guest,census)=compile_with_error_path_census(source).unwrap();
    assert_eq!(guest,compile(source).unwrap());
    let h=&census.lexical_handlers;
    assert_eq!(h.catches.len(),1);
    assert_eq!(h.events.len(),1);
    assert_eq!(h.events[0].kind,Kind::Raise);
    assert_eq!(h.events[0].operand,OperandOrigin::FreshBuiltinError);
    assert_eq!(h.events[0].route,LexicalRoute::OutsideLocalCatch);
}


#[test]
fn nested_active_catch_can_rethrow_older_lexical_snapshot(){
    use atto_compiler::error_path_census::{LexicalRoute,OperandOrigin};
    let source=r#"pub fnc main(): int {
        try {
            try { throw Error("original"); }
            catch (Error original) {
                try { throw Error("inner"); }
                catch (Error inner) { throw original; }
            }
        } catch (Error outer) { stdio.println(outer.message); return 42; }
    }"#;
    let (guest,census)=compile_with_error_path_census(source).unwrap();
    assert_eq!(guest,compile(source).unwrap());
    let h=&census.lexical_handlers;
    assert_eq!(h.catches.len(),3);
    assert_eq!(h.events.len(),3);
    assert_ne!(h.catches[1].snapshot_slot,h.catches[2].snapshot_slot);
    assert_eq!(h.events[2].operand,OperandOrigin::CaughtBuiltinError{handle_slot:h.catches[1].snapshot_slot});
    assert_eq!(h.events[2].route,LexicalRoute::CatchCandidate(h.catches[0].ordinal));
    assert!(!census.proof_available());
}


#[test]
fn scoped_error_local_is_distinct_from_caught_snapshot(){
    use atto_compiler::error_path_census::{LexicalRoute,OperandOrigin};
    let source=r#"pub fnc main(): int {
        val Error first = Error("same");
        try { throw first; }
        catch (Error caught) { throw caught; }
    }"#;
    let (guest,census)=compile_with_error_path_census(source).unwrap();
    assert_eq!(guest,compile(source).unwrap());
    let h=&census.lexical_handlers;
    assert_eq!(h.catches.len(),1);
    assert_eq!(h.events.len(),2);
    match h.events[0].operand {
        OperandOrigin::LocalBuiltinError{handle_slot} =>
            assert_ne!(handle_slot,h.catches[0].snapshot_slot),
        other => panic!("unexpected operand: {other:?}"),
    }
    assert_eq!(h.events[0].route,LexicalRoute::CatchCandidate(h.catches[0].ordinal));
    assert_eq!(h.events[1].operand,OperandOrigin::CaughtBuiltinError{handle_slot:h.catches[0].snapshot_slot});
    assert_eq!(h.events[1].route,LexicalRoute::OutsideLocalCatch);
    assert!(!census.proof_available());
}


#[test]
fn sequential_affine_error_move_preserves_checked_owner_provenance() {
    use atto_compiler::error_path_census::{LexicalRoute,OperandOrigin};
    let source=r#"pub fnc main(): int {
        val Error a = Error("original");
        val Error b = take! a;
        val Error c = take! b;
        try { throw c; }
        catch (Error err) { return 42; }
    }"#;
    let (guest,census)=compile_with_error_path_census(source).unwrap();
    assert_eq!(guest,compile(source).unwrap());
    let h=&census.lexical_handlers;
    assert_eq!(h.catches.len(),1);
    assert_eq!(h.events.len(),1);
    assert!(matches!(h.events[0].operand,OperandOrigin::LocalBuiltinError{..}));
    assert_eq!(h.events[0].route,LexicalRoute::CatchCandidate(h.catches[0].ordinal));
    assert!(!census.proof_available());
    let bad=source.replace("throw c","throw a");
    assert!(compile_with_error_path_census(&bad).is_err());
}
