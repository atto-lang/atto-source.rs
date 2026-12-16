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

#[test]
fn common_preview_admission() {
    for word in ["abstract","actor","arr","as","async","await","block","break","catch","cb","class","conforms","const","continue","contract","cpu","def","default","defer","define","do","done","elif","else","elseif","end","eq","export","extends","false","fi","finally","fnc","for","from","generator","gpu","guard","if","ifnot","impl","implements","import","interface","is","isoactor","let","loop","match","matches","module","mut","namespace","nb","neq","new","nlex","null","obj","of","over","panic","private","pub","quantum","raise","readch","recover","return","routine","rt","select","self","shared","spawn","static","stop","struct","super","susp","suspends","switch","then","throw","trait","trap","true","try","type","typeof","types","unless","unsafe","untrusted","val","void","while","writech","yield"] {
        assert!(inspect(&format!("define arch {word} as end")).is_err(), "{word}");
    }
    assert!(inspect("define arch Class as end").is_ok());
    assert_eq!(inspect("define arch X as end").unwrap(), inspect("define arch X as\r\nend\r\n").unwrap());
    for source in ["define arch X as end // é", "define arch X as\rend"] { assert!(inspect(source).is_err()); }
    assert!(inspect(&format!("define arch X as end{}", " ".repeat(32768))).is_err());
}
