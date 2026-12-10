use atto_compiler::{lexer, parser::{Parser, PlacementField, PlacementSyntax}};

fn preview(source: &str, actor: bool) -> Result<PlacementSyntax, atto_compiler::Diagnostic> {
    Parser::new(lexer::lex(source)?).parse_placement_preview(actor)
}

#[test]
fn ordered_fields_and_policy_forms() {
    let PlacementSyntax::Fields(fields) = preview("with { telemetry: true, affinity: policy, max_parallelism: 2, }", true).unwrap() else {
        panic!("expected fields");
    };
    assert_eq!(fields.iter().map(|(field, _)| *field).collect::<Vec<_>>(),
        vec![PlacementField::Telemetry, PlacementField::Affinity, PlacementField::MaxParallelism]);
    assert!(matches!(preview("with {}", false).unwrap(), PlacementSyntax::Fields(fields) if fields.is_empty()));
    for source in ["with policy", "with (policy)", "with (choose(1))"] {
        assert!(matches!(preview(source, false).unwrap(), PlacementSyntax::Policy(_)));
    }
}

#[test]
fn closed_fields_and_full_input_consumption() {
    for (source, actor, code) in [
        ("with { telemetry: true, telemetry: false }", false, "E_PLACEMENT_DUPLICATE"),
        ("with { bogus: 1 }", true, "E_PLACEMENT_FIELD"),
        ("with { max_parallelism: 2 }", false, "E_PLACEMENT_ACTOR_ONLY"),
    ] {
        assert_eq!(preview(source, actor).unwrap_err().code, code);
    }
    for source in ["with {,}", "with { telemetry true }", "with policy(1)", "with {} {}", "with (policy", "with"] {
        assert!(preview(source, true).is_err(), "{source}");
    }
}
