//! Static argument slot planning. Inputs must come from authenticated typed
//! IR: this module neither resolves source identifiers nor executes operands.
//! Plans are in source order; the eventual lowering evaluates each operand
//! once, then projects values and fills ABI slots. No implicit copy or move.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item<'a> {
    Positional,
    Named(&'a str),
    /// Explicit spread of an authenticated Pair whose decoded key is
    /// statically proven. Dynamic keys must be classified Unsupported.
    Pair(&'a str),
    Record(&'a [&'a str]),
    /// Explicit spread of a proven fixed Tuple only; preserve each complete element.
    /// An ordinary Tuple-valued call argument is Positional or Named, never this variant.
    Tuple(usize),
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    UnknownName, Duplicate, Missing, Arity, PositionalAfterNamed,
    Unsupported, Limit, InvalidSignature,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    pub operand: usize,
    /// The operand is evaluated once; this selects only the admitted value.
    pub projection: Projection,
    pub parameter: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Projection {
    Whole,
    PairValue,
    RecordField(usize),
    TupleElement(usize),
}

const MAX_SLOTS: usize = 1024;

pub fn plan(items: &[Item<'_>], formals: &[&str], defaults: &[bool])
    -> Result<Vec<Slot>, (usize, Error)>
{
    if formals.len() > MAX_SLOTS || items.len() > MAX_SLOTS {
        return Err((0, Error::Limit));
    }
    if defaults.len() != formals.len() {
        return Err((0, Error::InvalidSignature));
    }
    let mut occupied = vec![false; formals.len()];
    let mut out = Vec::new();
    let mut next = 0;
    let mut named = false;
    let mut names = std::collections::BTreeMap::new();
    for (i, &name) in formals.iter().enumerate() {
        // Ignored private ABI slots are positional-only. The caller supplies
        // authenticated source parameter names, never a synthetic name.
        if name.is_empty() || name.starts_with('$') || name == "_" { continue; }
        if names.insert(name, i).is_some() {
            return Err((0, Error::InvalidSignature));
        }
    }
    for (operand, item) in items.iter().enumerate() {
        let count = match item {
            Item::Positional | Item::Named(_) | Item::Pair(_) => 1,
            Item::Record(fields) => fields.len(),
            Item::Tuple(n) => *n,
            Item::Unsupported => return Err((operand, Error::Unsupported)),
        };
        if count > MAX_SLOTS || out.len().saturating_add(count) > MAX_SLOTS {
            return Err((operand, Error::Limit));
        }
        for i in 0..count {
            let label = match item {
                Item::Named(s) | Item::Pair(s) => Some(*s),
                Item::Record(fields) => Some(fields[i]),
                _ => None,
            };
            let parameter = if let Some(name) = label {
                named = true;
                *names.get(name).ok_or((operand, Error::UnknownName))?
            } else {
                if named { return Err((operand, Error::PositionalAfterNamed)); }
                if next >= formals.len() { return Err((operand, Error::Arity)); }
                let slot = next;
                next += 1;
                slot
            };
            if occupied[parameter] { return Err((operand, Error::Duplicate)); }
            occupied[parameter] = true;
            let projection = match item {
                Item::Positional | Item::Named(_) => Projection::Whole,
                Item::Pair(_) => Projection::PairValue,
                Item::Record(_) => Projection::RecordField(i),
                Item::Tuple(_) => Projection::TupleElement(i),
                Item::Unsupported => unreachable!("unsupported item was rejected before planning"),
            };
            out.push(Slot { operand, projection, parameter });
        }
    }
    if occupied.iter().zip(defaults).any(|(&used, &default)| !used && !default) {
        return Err((items.len(), Error::Missing));
    }
    Ok(out)
}

/// One source operand evaluation, including operands contributing zero ABI
/// slots (e.g. an effectful expression returning an empty Record or Tuple).
/// The range indexes projections in CallPlan::slots, not runtime storage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Evaluation {
    pub operand: usize,
    pub slots: std::ops::Range<usize>,
}

/// Compiler-side plan only. A lowering must evaluate the receiver first,
/// stage each operand once in source order, check ownership/projections, and
/// transfer the staged values into ABI slots only after admission. Default
/// argument evaluation and unwind are governed by their own typed contracts.
/// These Vecs are compiler metadata, not allocations emitted into guests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallPlan {
    pub evaluations: Vec<Evaluation>,
    pub slots: Vec<Slot>,
}

pub fn plan_evaluations(items: &[Item<'_>], formals: &[&str], defaults: &[bool])
    -> Result<CallPlan, (usize, Error)>
{
    let slots = plan(items, formals, defaults)?;
    let mut evaluations = Vec::with_capacity(items.len());
    let mut cursor = 0;
    for operand in 0..items.len() {
        let start = cursor;
        while cursor < slots.len() && slots[cursor].operand == operand {
            cursor += 1;
        }
        evaluations.push(Evaluation { operand, slots: start..cursor });
    }
    debug_assert_eq!(cursor, slots.len());
    Ok(CallPlan { evaluations, slots })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn record_remaps_by_name_without_reordering_operands() {
        let p = plan(&[Item::Record(&["active", "name", "age"])], &["name","age","active"], &[false;3]).unwrap();
        assert_eq!(p, vec![
            Slot { operand:0,projection:Projection::RecordField(0),parameter:2 },
            Slot { operand:0,projection:Projection::RecordField(1),parameter:0 },
            Slot { operand:0,projection:Projection::RecordField(2),parameter:1 },
        ]);
    }
    #[test]
    fn records_and_explicit_and_empty_spread_compose() {
        let p = plan(&[Item::Tuple(0),Item::Positional,Item::Record(&["b"]),Item::Named("c")],
            &["a","b","c","d"], &[false,false,false,true]).unwrap();
        assert_eq!(p.iter().map(|x|(x.operand,x.parameter)).collect::<Vec<_>>(),vec![(1,0),(2,1),(3,2)]);
        assert_eq!(p[1].projection,Projection::RecordField(0));
    }
    #[test]
    fn every_tuple_is_positional_even_with_reversed_formal_names() {
        let p = plan(&[Item::Tuple(2)], &["a","b"], &[false;2]).unwrap();
        assert_eq!(p, vec![Slot { operand:0,projection:Projection::TupleElement(0),parameter:0 }, Slot { operand:0,projection:Projection::TupleElement(1),parameter:1 }]);
    }
    #[test]
    fn reject_duplicate_unknown_missing_order_and_unsupported() {
        let f = &["a","b"];
        let d = &[false;2];
        for (items, error) in [
            (vec![Item::Positional,Item::Record(&["a"])],Error::Duplicate),
            (vec![Item::Record(&["z"])],Error::UnknownName),
            (vec![Item::Named("a")],Error::Missing),
            (vec![Item::Named("a"),Item::Tuple(0),Item::Positional],Error::PositionalAfterNamed),
            (vec![Item::Unsupported],Error::Unsupported),
            (vec![Item::Tuple(usize::MAX)],Error::Limit),
        ] { assert_eq!(plan(&items,f,d).unwrap_err().1,error); }
    }
    #[test]
    fn tuple_and_record_permutations_are_distinct() {
        for names in [["a", "b", "c"], ["a", "c", "b"], ["b", "a", "c"],
                      ["b", "c", "a"], ["c", "a", "b"], ["c", "b", "a"]] {
            for n in 0..=names.len() {
                let p = plan(&[Item::Tuple(n)], &names[..n], &vec![false; n]).unwrap();
                for (i, slot) in p.iter().enumerate() {
                    assert_eq!(*slot, Slot { operand: 0, projection: Projection::TupleElement(i), parameter: i });
                }
            }
            for fields in [["a", "b", "c"], ["a", "c", "b"], ["b", "a", "c"],
                           ["b", "c", "a"], ["c", "a", "b"], ["c", "b", "a"]] {
                let p = plan(&[Item::Record(&fields)], &names, &[false; 3]).unwrap();
                for (i, slot) in p.iter().enumerate() {
                    assert_eq!(slot.projection, Projection::RecordField(i));
                    assert_eq!(names[slot.parameter], fields[i]);
                }
            }
        }
    }
    #[test]
    fn distinguish_arity_from_resource_limit_and_validate_signatures() {
        assert_eq!(plan(&[Item::Tuple(2)], &["x"], &[false]), Err((0, Error::Arity)));
        assert_eq!(plan(&[Item::Tuple(MAX_SLOTS + 1)], &["x"], &[false]), Err((0, Error::Limit)));
        assert_eq!(plan(&[], &["x", "x"], &[true; 2]), Err((0, Error::InvalidSignature)));
        assert_eq!(plan(&[], &["x"], &[]), Err((0, Error::InvalidSignature)));
        let p = plan(&[Item::Tuple(MAX_SLOTS)], &vec!["_"; MAX_SLOTS], &vec![false; MAX_SLOTS]).unwrap();
        assert_eq!(p.len(), MAX_SLOTS);
        assert_eq!(p[MAX_SLOTS - 1].parameter, MAX_SLOTS - 1);
    }
    #[test]
    fn private_ignored_slots_do_not_become_named_parameters() {
        assert_eq!(plan(&[Item::Named("$ignored_lambda_0")], &["$ignored_lambda_0"], &[false]).unwrap_err().1,Error::UnknownName);
        assert!(plan(&[Item::Positional], &["$ignored_lambda_0"], &[false]).is_ok());
    }

    // Bounded refinement oracle: enumerate all injective assignments, rather
    // than replaying the planner's greedy state machine or its name map.
    // This establishes agreement on the finite domain, not arbitrary source
    // parsing, runtime operand evaluation, defaults evaluation or ownership.
    fn assignment_oracle(
        items: &[Item<'_>], formals: &[&str], defaults: &[bool],
    ) -> Option<Vec<Slot>> {
        let mut projections = Vec::new();
        for (operand, item) in items.iter().enumerate() {
            match item {
                Item::Positional => projections.push((operand, Projection::Whole, None)),
                Item::Named(label) => projections.push((operand, Projection::Whole, Some(*label))),
                Item::Pair(label) => projections.push((operand, Projection::PairValue, Some(*label))),
                Item::Tuple(n) => projections.extend((0..*n).map(|i| (operand, Projection::TupleElement(i), None))),
                Item::Record(fields) => projections.extend(fields.iter().enumerate()
                    .map(|(i, label)| (operand, Projection::RecordField(i), Some(*label)))),
                Item::Unsupported => return None,
            }
        }
        if projections.len() > formals.len() {
            return None;
        }
        // Positional projections must occupy the initial contiguous prefix.
        if projections.iter().enumerate().any(|(i, (_, _, label))| {
            label.is_none() && projections[..i].iter().any(|(_, _, prior)| prior.is_some())
        }) {
            return None;
        }
        fn search(
            projections: &[(usize, Projection, Option<&str>)],
            formals: &[&str], defaults: &[bool], candidate: &mut Vec<Slot>,
            solutions: &mut Vec<Vec<Slot>>,
        ) {
            let i = candidate.len();
            if i == projections.len() {
                if defaults.iter().enumerate().all(|(j, default)| {
                    *default || candidate.iter().any(|s| s.parameter == j)
                }) {
                    solutions.push(candidate.clone());
                }
                return;
            }
            let (operand, projection, label) = projections[i];
            for (parameter, formal) in formals.iter().enumerate() {
                let matches = match label {
                    None => parameter == i,
                    Some(name) => *formal == name && !formal.is_empty()
                        && *formal != "_" && !formal.starts_with('$'),
                };
                if matches && !candidate.iter().any(|s| s.parameter == parameter) {
                    candidate.push(Slot { operand, projection, parameter });
                    search(projections, formals, defaults, candidate, solutions);
                    candidate.pop();
                }
            }
        }
        let mut solutions = Vec::new();
        search(&projections, formals, defaults, &mut Vec::new(), &mut solutions);
        assert!(solutions.len() <= 1, "valid signatures have unique plans");
        solutions.pop()
    }

    #[test]
    fn bounded_assignment_refinement() {
        let alphabet = [
            Item::Positional, Item::Named("a"), Item::Named("b"), Item::Named("z"),
            Item::Named("_"), Item::Named("$x"), Item::Pair("a"), Item::Pair("b"), Item::Pair("z"), Item::Tuple(0), Item::Tuple(1),
            Item::Tuple(2), Item::Record(&[]), Item::Record(&["a", "b"]),
            Item::Record(&["b", "a"]), Item::Record(&["a", "a"]), Item::Unsupported,
        ];
        let signatures: &[&[&str]] = &[&[], &["a"], &["a", "b"], &["b", "a", "c"], &["_", "a"], &["$x", ""]];
        let mut checked = 0;
        for formals in signatures {
            for mask in 0..(1usize << formals.len()) {
                let defaults: Vec<bool> = (0..formals.len()).map(|i| mask & (1 << i) != 0).collect();
                for length in 0..=3u32 {
                    for encoded in 0..alphabet.len().pow(length) {
                        let mut digits = encoded;
                        let items: Vec<Item<'_>> = (0..length).map(|_| {
                            let item = alphabet[digits % alphabet.len()].clone();
                            digits /= alphabet.len();
                            item
                        }).collect();
                        let expected = assignment_oracle(&items, formals, &defaults);
                        assert_eq!(plan(&items, formals, &defaults).ok(), expected,
                            "items={items:?}, formals={formals:?}, defaults={defaults:?}");
                        let scheduled = plan_evaluations(&items, formals, &defaults).ok();
                        assert_eq!(scheduled.as_ref().map(|p| &p.slots), expected.as_ref());
                        if let Some(p) = scheduled {
                            assert_eq!(p.evaluations.len(), items.len());
                            let mut cursor = 0;
                            for (operand, evaluation) in p.evaluations.iter().enumerate() {
                                assert_eq!(evaluation.operand, operand);
                                let count = p.slots.iter().filter(|slot| slot.operand == operand).count();
                                assert_eq!(evaluation.slots, cursor..cursor + count);
                                cursor += count;
                            }
                            assert_eq!(cursor, p.slots.len());
                        }
                        checked += 1;
                    }
                }
            }
        }
        assert_eq!(checked, 120_060);
        println!("bounded assignment refinement: {checked} cases (planner only)");
    }

    #[test]
    fn exact_error_position_and_empty_spread_phase() {
        assert_eq!(plan(&[Item::Named("b"), Item::Record(&[]), Item::Tuple(0),
                         Item::Positional], &["a", "b"], &[false; 2]),
                   Err((3, Error::PositionalAfterNamed)));
        assert_eq!(plan(&[Item::Tuple(0), Item::Record(&["b", "b"])],
                        &["a", "b"], &[true, false]), Err((1, Error::Duplicate)));
        assert_eq!(plan(&[Item::Record(&[]), Item::Named("z")],
                        &["a"], &[true]), Err((1, Error::UnknownName)));
        assert_eq!(plan(&[Item::Record(&[]), Item::Tuple(0)],
                        &["a"], &[false]), Err((2, Error::Missing)));
        assert_eq!(plan(&[Item::Tuple(1), Item::Tuple(MAX_SLOTS)],
                        &["a"], &[false]), Err((1, Error::Limit)));
        assert_eq!(plan(&[Item::Named("b"), Item::Record(&[]), Item::Tuple(0)],
                        &["a", "b"], &[true, false]).unwrap(),
                   vec![Slot { operand: 0, projection: Projection::Whole, parameter: 1 }]);
    }
    #[test]
    fn inline_tuple_payload_is_one_whole_call_item_not_spread() {
        let names = &["v", "g"];
        let defaults = &[false; 2];
        // The payload type is checked separately. This tests the planner's
        // representation contract for a whole tuple value in either slot.
        for inputs in [
            vec![Item::Positional, Item::Positional],
            vec![Item::Named("v"), Item::Named("g")],
            vec![Item::Positional, Item::Named("g")],
        ] {
            assert_eq!(plan(&inputs, names, defaults).unwrap(), vec![
                Slot { operand: 0, projection: Projection::Whole, parameter: 0 },
                Slot { operand: 1, projection: Projection::Whole, parameter: 1 },
            ]);
        }
        assert_eq!(plan(&[Item::Named("g"), Item::Named("v")], names, defaults).unwrap(), vec![
            Slot { operand: 0, projection: Projection::Whole, parameter: 1 },
            Slot { operand: 1, projection: Projection::Whole, parameter: 0 },
        ]);
        assert_eq!(plan(&[Item::Positional, Item::Tuple(3)], names, defaults).unwrap_err().1, Error::Arity);
        assert_eq!(plan(&[Item::Positional, Item::Named("v"), Item::Named("g")], names, defaults).unwrap_err().1, Error::Duplicate);
    }

    #[test]
    fn individual_pair_spread_binds_named_payload_and_preserves_other_layers() {
        assert_eq!(plan(&[Item::Pair("b"), Item::Pair("a")], &["a", "b"], &[false; 2]).unwrap(), vec![
            Slot { operand: 0, projection: Projection::PairValue, parameter: 1 },
            Slot { operand: 1, projection: Projection::PairValue, parameter: 0 },
        ]);
        assert_eq!(plan(&[Item::Tuple(1), Item::Pair("b")], &["a", "b"], &[false; 2]).unwrap(), vec![
            Slot { operand: 0, projection: Projection::TupleElement(0), parameter: 0 },
            Slot { operand: 1, projection: Projection::PairValue, parameter: 1 },
        ]);
        assert_eq!(plan(&[Item::Record(&["a"]), Item::Pair("b")], &["a", "b"], &[false; 2]).unwrap()[0].projection,
                   Projection::RecordField(0));
        assert_eq!(plan(&[Item::Pair("a"), Item::Named("a")], &["a"], &[false]), Err((1, Error::Duplicate)));
        assert_eq!(plan(&[Item::Pair("missing")], &["a"], &[false]), Err((0, Error::UnknownName)));
        assert_eq!(plan(&[Item::Pair("a"), Item::Positional], &["a", "b"], &[false; 2]), Err((1, Error::PositionalAfterNamed)));
        assert_eq!(plan(&[Item::Pair("$x")], &["$x"], &[false]), Err((0, Error::UnknownName)));
    }

    #[test]
    fn empty_spreads_have_evaluations_but_no_abi_slots() {
        let p = plan_evaluations(&[
            Item::Tuple(0), Item::Pair("b"), Item::Record(&[]),
            Item::Named("a"), Item::Tuple(0)
        ], &["a", "b"], &[false; 2]).unwrap();
        assert_eq!(p.evaluations, vec![
            Evaluation { operand: 0, slots: 0..0 },
            Evaluation { operand: 1, slots: 0..1 },
            Evaluation { operand: 2, slots: 1..1 },
            Evaluation { operand: 3, slots: 1..2 },
            Evaluation { operand: 4, slots: 2..2 },
        ]);
        assert_eq!(p.slots[0].parameter, 1);
        assert_eq!(p.slots[1].parameter, 0);
        assert_eq!(p.slots[0].projection, Projection::PairValue);
        assert_eq!(p.slots[1].projection, Projection::Whole);
        let empty = plan_evaluations(&[Item::Record(&[]), Item::Tuple(0)], &[], &[]).unwrap();
        assert_eq!(empty.evaluations.len(), 2);
        assert!(empty.slots.is_empty());
    }

}
