//! Lets a local that only repeats another one share its place.
//!
//! A match or a call keeps its value in a local of its own. If neither that local nor the one it came from ever changes,
//! both are the same, and a function may only have 16.
use crate::function::{Uses, parts, uses};
use atto_nominal_source::{Function, Instruction, Value as Source};
use std::collections::BTreeMap;

pub fn share(function: &mut Function) {
    let mut all = BTreeMap::new();
    uses(&function.body, &mut all);
    let of = |index: usize| all.get(&index).copied().unwrap_or_default();
    let fixed = |index: usize| {
        let Uses { lets, sets, .. } = of(index);
        sets == 0 && (lets == 1 || (lets == 0 && index < function.parameters))
    };
    let mut same = BTreeMap::new();
    copies(&function.body, &mut |to, from| {
        if fixed(to) && fixed(from) && function.local_types[to] == function.local_types[from] {
            same.insert(to, from);
        }
    });
    if !same.is_empty() {
        code(&mut function.body, &same);
    }
}

/// Every local that starts as another one, wherever it is.
fn copies(code: &[Instruction], found: &mut impl FnMut(usize, usize)) {
    for instruction in code {
        match instruction {
            Instruction::Let(to, Source::Local(from)) => found(*to, *from),
            Instruction::Let(_, value)
            | Instruction::Set(_, value)
            | Instruction::Eval(value)
            | Instruction::Throw(value)
            | Instruction::Return(Some(value)) => copies_inside(value, found),
            Instruction::If(condition, yes, no) => {
                copies_inside(condition, found);
                copies(yes, found);
                copies(no, found);
            }
            Instruction::For(init, condition, step, body, _) => {
                copies_inside(condition, found);
                copies(init, found);
                copies(step, found);
                copies(body, found);
            }
            Instruction::Loop(body, _) => copies(body, found),
            Instruction::Try(body, _, after) | Instruction::Protect(body, _, _, after, _) => {
                copies(body, found);
                copies(after, found);
            }
            _ => {}
        }
    }
}

fn copies_inside(value: &Source, found: &mut impl FnMut(usize, usize)) {
    if let Source::Block(code, _) | Source::StateGuard(code, _) | Source::ActorInline(code, _) = value {
        copies(code, found);
    }
    for part in parts(value) {
        copies_inside(part, found);
    }
}

fn code(list: &mut Vec<Instruction>, same: &BTreeMap<usize, usize>) {
    list.retain(|instruction| !matches!(instruction, Instruction::Let(to, Source::Local(_)) if same.contains_key(to)));
    for instruction in list {
        match instruction {
            Instruction::Let(_, found)
            | Instruction::Set(_, found)
            | Instruction::Eval(found)
            | Instruction::Throw(found)
            | Instruction::Return(Some(found)) => value(found, same),
            Instruction::If(condition, yes, no) => {
                value(condition, same);
                code(yes, same);
                code(no, same);
            }
            Instruction::For(init, condition, step, body, _) => {
                value(condition, same);
                [init, step, body].into_iter().for_each(|list| code(list, same));
            }
            Instruction::Loop(body, _) => code(body, same),
            Instruction::Try(body, _, catch) => [body, catch].into_iter().for_each(|list| code(list, same)),
            Instruction::Protect(body, _, _, cleanup, _) => [body, cleanup].into_iter().for_each(|list| code(list, same)),
            _ => {}
        }
    }
}

/// The same values that `function::parts` knows.
fn value(found: &mut Source, same: &BTreeMap<usize, usize>) {
    match found {
        Source::Local(index) => {
            while let Some(from) = same.get(index) {
                *index = *from;
            }
        }
        Source::SumUnwrap(_, _, operand) | Source::Unary(_, operand) | Source::Field(_, _, operand) => value(operand, same),
        Source::TextField(_, _, operand) | Source::TextLength(operand) | Source::ToText(_, operand) => value(operand, same),
        Source::TextCodepoints(operand) | Source::TextFromCodepoints(_, operand) => value(operand, same),
        Source::Binary(_, left, right)
        | Source::StartsWith(left, right)
        | Source::TextContains(left, right)
        | Source::ArrayGet(left, right)
        | Source::TextSplit(left, right) => [left, right].into_iter().for_each(|side| value(side, same)),
        Source::Choose(one, two, three) | Source::Replace(one, two, three) | Source::ArraySet(one, two, three, _) => {
            [one, two, three].into_iter().for_each(|part| value(part, same))
        }
        Source::New(_, _, values) | Source::Call(_, values) | Source::CallOrdered(_, values, _) | Source::Cli(_, values) => {
            values.iter_mut().for_each(|part| value(part, same))
        }
        Source::Block(list, result) | Source::StateGuard(list, result) | Source::ActorInline(list, result) => {
            code(list, same);
            value(result, same);
        }
        _ => {}
    }
}
