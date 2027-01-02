//! Import-free type names (atto-spec `automatic-prelude-v1`) in the nominal front end.
use atto_nominal_source::parse;

const SOURCE: &str = "define class Cell as pub let INT count = 0; \
pub get(): INT { return self.count; } end \
fnc pick(INT x, BOOL keep): INT { return keep ? x : 0; } \
pub fnc main(): INT { val cell = new Cell(); return pick(cell.get(), true); }";

fn source(int: &str, boolean: &str) -> String {
    SOURCE.replace("INT", int).replace("BOOL", boolean)
}

/// The result and local types of every function.
fn types(source: &str) -> Vec<String> {
    let program = parse(source, &[]).unwrap();
    program.functions.iter().map(|f| format!("{:?} {:?}", f.result, f.local_types)).collect()
}

#[test]
fn every_spelling_gives_the_same_types() {
    let expected = types(&source("int", "bool"));
    for (int, boolean) in [("i64", "bool"), ("int64", "boolean"), ("int", "boolean")] {
        assert_eq!(types(&source(int, boolean)), expected, "{int} {boolean}");
    }
}

#[test]
fn a_32_bit_name_is_not_int() {
    assert!(parse(&source("int32", "bool"), &[]).is_err());
}
