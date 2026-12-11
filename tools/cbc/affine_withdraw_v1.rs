// Standalone host VC producer. Inputs are candidate facts, not trusted compiler facts.
fn emit(max: i64, relation: bool, upper: bool) -> Option<String> {
    if max < 0 { return None; }
    let evidence = if upper {
        if relation { "{\"kind\":\"combination\",\"witness\":[\"0\",\"0\"],\"weights\":[\"0\",\"1\",\"1\",\"0\",\"0\"]}" } else { "{\"kind\":\"combination\",\"witness\":[\"0\",\"0\"],\"weights\":[\"0\",\"1\",\"1\",\"0\"]}" }
    } else if relation { "{\"kind\":\"combination\",\"witness\":[\"0\",\"0\"],\"weights\":[\"0\",\"0\",\"0\",\"0\",\"1\"]}" }
    else if max == 0 { "{\"kind\":\"combination\",\"witness\":[\"0\",\"0\"],\"weights\":[\"1\",\"0\",\"0\",\"1\"]}" } else { "{\"kind\":\"counterexample\",\"point\":[\"0\",\"1\"]}" };
    Some("{\"vc\":{\"version\":1,\"theory\":\"affine-int-ge0\",\"id\":\"CBC.withdraw.@ID@\",\"variables\":[\"b\",\"a\"],\"assumptions\":[[\"0\",\"1\",\"0\"],[\"0\",\"0\",\"1\"],[\"@MAX@\",\"-1\",\"0\"],[\"@MAX@\",\"0\",\"-1\"]@REL@],\"goal\":@GOAL@},\"evidence\":@EVIDENCE@}"
        .replace("@ID@", if upper { "upper" } else { "lower" })
        .replace("@REL@", if relation { ",[\"0\",\"1\",\"-1\"]" } else { "" })
        .replace("@GOAL@", if upper { "[\"@MAX@\",\"-1\",\"1\"]" } else { "[\"0\",\"1\",\"-1\"]" })
        .replace("@MAX@", &max.to_string()).replace("@EVIDENCE@", evidence))
}
fn main() {
    for bound in [i64::MAX, 0, 7] {
        for relation in [false, true] {
            println!("{}", emit(bound, relation, false).expect("valid bound"));
            println!("{}", emit(bound, relation, true).expect("valid bound"));
        }
    }
}
#[test]
fn negative_bound_is_not_admitted() { assert!(emit(-1, true, false).is_none()); }
