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

#[test]
fn placement_nominal_type_product() {
    use atto_compiler::task_actor_scheduling_policy_v1::{
        check_placement, PlacementKind as K, PlacementTypingError as E,
    };
    let kinds = [K::Affinity, K::Bool, K::Parallelism, K::TaskPolicy, K::ActorPolicy, K::Other];
    let mut cases = 0;
    for actor in [false, true] {
        let policy = preview("with policy", actor).unwrap();
        for kind in kinds {
            assert_eq!(check_placement(&policy, actor, |_| Some(kind)).is_ok(),
                kind == if actor { K::ActorPolicy } else { K::TaskPolicy });
            cases += 1;
        }
        for (source, expected) in [
            ("with { affinity: p }", K::Affinity),
            ("with { telemetry: p }", K::Bool),
            ("with { max_parallelism: p }", K::Parallelism),
        ] {
            let syntax = preview(source, true).unwrap();
            for kind in kinds {
                let checked = check_placement(&syntax, actor, |_| Some(kind));
                assert_eq!(checked.is_ok(), kind == expected && (actor || expected != K::Parallelism));
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 48);
    let syntax = preview("with { telemetry: p, affinity: q }", true).unwrap();
    let mut kinds = [K::Bool, K::Affinity].into_iter();
    assert!(check_placement(&syntax, true, |_| kinds.next()).is_ok());
    assert!(kinds.next().is_none());
    let named = preview("with policy", false).unwrap();
    assert!(matches!(check_placement(&named, false, |_| None), Err(E::Type)));
    let PlacementSyntax::Fields(mut fields) = preview("with { telemetry: p, affinity: q }", true).unwrap() else {
        panic!("expected fields");
    };
    fields[1].0 = PlacementField::Telemetry;
    assert!(matches!(check_placement(&PlacementSyntax::Fields(fields), true, |_| Some(K::Bool)), Err(E::Duplicate)));
}
