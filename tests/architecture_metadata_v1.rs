use atto_compiler::architecture_metadata_v1::inspect;

#[test]
fn aliases_and_golden_metadata() {
    let a = inspect("define architecture Empty as end").unwrap();
    assert_eq!(a, inspect("/* alias */ define arch Empty as end").unwrap());
    assert_ne!(a, inspect("define arch Different as end").unwrap());
    assert_eq!(a, r#"{"version":1,"complete":false,"declarations":[{"kind":"architecture","name":"Empty","pub":false,"components":[],"edges":[],"claims":[]}]}"#);
    assert_eq!(inspect("define topic Event as payload: int; end").unwrap(), r#"{"version":1,"complete":false,"declarations":[{"kind":"topic","name":"Event","pub":false,"payload":"int"}]}"#);
    let x = "define arch X as component A: ActorA; component B: ActorB; dependency A -> B: communication; require A reaches B; end";
    let y = "define architecture X as require A reaches B; dependency A -> B: communication; component B: ActorB; component A: ActorA; end";
    assert_eq!(inspect(x).unwrap(), inspect(y).unwrap());
    assert_eq!(inspect(x).unwrap(), r#"{"version":1,"complete":false,"declarations":[{"kind":"architecture","name":"X","pub":false,"components":[{"name":"A","type":"ActorA"},{"name":"B","type":"ActorB"}],"edges":[{"from":"A","to":"B","kind":"communication"}],"claims":[{"kind":"require_path","from":"A","to":"B"}]}]}"#);
    assert!(inspect("define deployment Local as architecture: Empty; end define arch Empty as end").is_ok());
    assert!(inspect("define pub arch Empty as end").unwrap().contains("\"pub\":true"));
}

#[test]
fn reject_invalid_declarations() {
    for source in [
        "define architecture Empty as end define arch Empty as end",
        "define deployment Local as architecture: Missing; end",
        "define architecture Empty as",
        "define topic X as payload: int end",
        "define arch X as component A: T; component A: U; end",
        "define arch X as dependency A -> B: communication; end",
        "define arch X as component A: T; component B: T; dependency A -> B: invalid; end",
        "define arch X as component A: T; component B: T; dependency A -> B: build; dependency A -> B: build; end",
        "define arch X as component A: T; require A reaches A; end",
        "define arch X as component A: T; component B: T; require A reaches B only_through A; end",
        "define topic X as payload: int; end define deployment Y as architecture: X; end",
        "define actor X as end",
        "define arch X as component A: T end",
        "define arch susp as end",
        "define arch X as end unexpected",
    ] { assert!(inspect(source).is_err(), "{source}"); }
}
