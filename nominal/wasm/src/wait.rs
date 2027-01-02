//! Where a function waits, and what it needs again when it goes on.
//!
//! A turn of an actor never blocks. When a receive has to wait, every function it is in writes down a frame, the place
//! and its locals, and returns. The turn ends, and the frames are kept with the actor's state. The answer is a turn of
//! its own: it calls the same functions again, each takes its frame and skips to its place.
//!
//! The places of a function are numbered in the order of its code. `order` in the three functions that walk over code
//! below has to be the order in which `Lower` writes it.
use crate::unsupported;
use atto_nominal_source::{Binary, CliOp, Instruction, NioOp, Program, Value};
use std::collections::BTreeSet;

type Locals = BTreeSet<usize>;

/// The functions that can wait. Hooks are numbered after the functions.
pub fn waiting(program: &Program) -> BTreeSet<usize> {
    let bodies: Vec<&[Instruction]> = (program.functions.iter().map(|function| &*function.body))
        .chain(program.tasks.iter().map(|task| &*task.function.body))
        .collect();
    let mut known = BTreeSet::new();
    loop {
        let before = known.len();
        for (index, body) in bodies.iter().enumerate() {
            if !known.contains(&index) && code_places(body, &known) > 0 {
                known.insert(index);
            }
        }
        if known.len() == before {
            return known;
        }
    }
}

/// A call to the host that is answered later.
pub fn asks_host(value: &Value) -> Option<(NioOp, &[Value])> {
    match value {
        Value::Await(_, pending) => match &**pending {
            Value::Cli(CliOp::Nio(op @ (NioOp::ReadText | NioOp::WriteText | NioOp::HttpGet)), arguments) => Some((*op, arguments)),
            _ => None,
        },
        _ => None,
    }
}

/// Whether the value itself is a place to wait, apart from its parts.
fn waits(value: &Value, waiting: &BTreeSet<usize>) -> bool {
    match value {
        Value::Await(_, pending) => match &**pending {
            Value::SuspCall(function, _) => waiting.contains(function),
            Value::HeldAwait(_, _, calls) => calls.iter().any(|(_, function, _)| waiting.contains(function)),
            _ => asks_host(value).is_some(),
        },
        _ => false,
    }
}

/// The values that are computed for this one, in their order. None are given for what is refused anyway.
fn parts(value: &Value) -> Vec<&Value> {
    use Value::*;
    match value {
        Await(_, pending) => match &**pending {
            SuspCall(_, all) | Cli(_, all) => all.iter().collect(),
            // The arguments are locals or fields of the record, see `arguments_of`.
            HeldAwait(record, _, _) => vec![&**record],
            _ => vec![],
        },
        Unary(_, a)
        | Field(_, _, a)
        | TextField(_, _, a)
        | TextLength(a)
        | TextCodepoints(a)
        | TextFromCodepoints(_, a)
        | ArrayView(a)
        | ArraySize(a)
        | SumTest(_, _, a)
        | SumUnwrap(_, _, a)
        | InterfaceCast(a)
        | Print(_, _, _, a)
        | ToText(_, a)
        | TrapAwait(_, a)
        | TrapCall(_, _, a)
        | TrapFlat(_, a)
        | ArrayPop(_, a) => vec![a],
        Binary(_, a, b)
        | StartsWith(a, b)
        | TextContains(a, b)
        | TextSplit(a, b)
        | ProductIndex(_, _, a, b)
        | ArrayGet(a, b)
        | ArrayGetCopy(_, a, b)
        | ArrayAdd(a, b, _)
        | FlatArrayAdd(_, a, b) => vec![a, b],
        Choose(a, b, c) | Replace(a, b, c) | ArraySet(a, b, c, _) | FlatArraySet(_, a, b, c) => vec![a, b, c],
        New(_, _, all) | Call(_, all) | CallOrdered(_, all, _) | ArrayNew(all) | Product(_, all) | Cli(_, all) | SuspCall(_, all) => {
            all.iter().collect()
        }
        Sum(_, _, payload) => payload.iter().map(|payload| &**payload).collect(),
        InterfaceCall(_, receiver, all) => [&**receiver].into_iter().chain(all).collect(),
        _ => vec![],
    }
}

/// The arguments of every function that the record can name, and the local that has the record by then.
fn arguments_of(value: &Value) -> Option<(usize, impl Iterator<Item = &Value>)> {
    let Value::Await(_, pending) = value else { return None };
    match &**pending {
        Value::HeldAwait(_, held, calls) => Some((*held, calls.iter().flat_map(|(_, _, arguments)| arguments))),
        _ => None,
    }
}

pub fn places(value: &Value, waiting: &BTreeSet<usize>) -> usize {
    let inside = match value {
        Value::Block(code, result) | Value::StateGuard(code, result) | Value::ActorInline(code, result) => {
            code_places(code, waiting) + places(result, waiting)
        }
        _ => parts(value).iter().map(|part| places(part, waiting)).sum(),
    };
    inside + usize::from(waits(value, waiting))
}

pub fn code_places(code: &[Instruction], waiting: &BTreeSet<usize>) -> usize {
    code.iter().map(|instruction| instruction_places(instruction, waiting)).sum()
}

pub fn instruction_places(instruction: &Instruction, waiting: &BTreeSet<usize>) -> usize {
    let value = |value| places(value, waiting);
    let code = |code| code_places(code, waiting);
    match instruction {
        Instruction::Let(_, a) | Instruction::Set(_, a) | Instruction::Eval(a) | Instruction::DropArray(a) => value(a),
        Instruction::Panic(a) | Instruction::Throw(a) | Instruction::Raise(a) => value(a),
        Instruction::SetField(_, _, _, a, b, _) => value(a) + value(b),
        Instruction::For(init, condition, step, body, _) => code(init) + value(condition) + code(step) + code(body),
        Instruction::ForEach(_, _, _, source, body) => value(source) + code(body),
        Instruction::Loop(body, _) => code(body),
        Instruction::Try(body, _, after) | Instruction::Protect(body, _, _, after, _) => code(body) + code(after),
        Instruction::If(condition, yes, no) => value(condition) + code(yes) + code(no),
        Instruction::Return(a) => a.as_ref().map_or(0, value),
        Instruction::Break | Instruction::Continue | Instruction::Cover(_) => 0,
    }
}

/// What is read after a jump to each of these.
#[derive(Clone, Default)]
struct Exits {
    breaks: Locals,
    continues: Locals,
    returns: Locals,
    /// Any statement can fail.
    fails: Locals,
}

struct Plan<'a> {
    waiting: &'a BTreeSet<usize>,
    /// For each place, the locals that are read after it.
    kept: Vec<Locals>,
}

/// For each place of this code, the locals that are read after it.
pub fn kept(code: &[Instruction], waiting: &BTreeSet<usize>) -> Result<Vec<Locals>, String> {
    let mut plan = Plan {
        waiting,
        kept: vec![Locals::new(); code_places(code, waiting)],
    };
    plan.code(code, 0, &Locals::new(), &Exits::default())?;
    Ok(plan.kept)
}

fn joined(sets: &[&Locals]) -> Locals {
    sets.iter().flat_map(|set| set.iter().copied()).collect()
}

impl Plan<'_> {
    /// Adds what the value reads to `live`, which is what is read after it.
    fn value(&mut self, value: &Value, first: usize, live: &mut Locals) -> Result<(), String> {
        if places(value, self.waiting) > 0 {
            self.inside(value, first, live)?;
        }
        self.reads(value, live)
    }

    fn reads(&mut self, value: &Value, live: &mut Locals) -> Result<(), String> {
        match value {
            Value::Local(local) | Value::Viewed(local) => {
                live.insert(*local);
            }
            Value::Block(code, result) | Value::StateGuard(code, result) | Value::ActorInline(code, result) => {
                self.reads(result, live)?;
                // No place to wait is in there, so the exits do not matter: a guard cannot leave its statement.
                let exits = Exits {
                    breaks: live.clone(),
                    continues: live.clone(),
                    returns: live.clone(),
                    fails: Locals::new(),
                };
                *live = self.code(code, 0, &live.clone(), &exits)?;
            }
            _ => {
                live.extend(self.arguments(value)?);
                parts(value).iter().try_for_each(|part| self.reads(part, live))?;
            }
        }
        Ok(())
    }

    /// What the functions that a record can name read, apart from the record.
    fn arguments(&mut self, value: &Value) -> Result<Locals, String> {
        let mut read = Locals::new();
        if let Some((held, mut arguments)) = arguments_of(value) {
            arguments.try_for_each(|argument| self.reads(argument, &mut read))?;
            read.remove(&held);
        }
        Ok(read)
    }

    /// The places in a value. When the function goes on, the value is computed again from its start, so only constants
    /// and locals can come before the place.
    fn inside(&mut self, value: &Value, first: usize, after: &Locals) -> Result<(), String> {
        let parts = parts(value);
        let counts: Vec<usize> = parts.iter().map(|part| places(part, self.waiting)).collect();
        let mut place = first;
        if let Some(at) = counts.iter().position(|count| *count > 0) {
            let simple = |part: &&Value| matches!(part, Value::Int(_) | Value::Text(_) | Value::Local(_));
            let conditional = matches!(value, Value::Choose(..) | Value::Binary(Binary::And | Binary::Or, ..));
            if !parts[..at].iter().all(simple) || counts[at + 1..].iter().any(|count| *count > 0) || (conditional && at > 0) {
                return unsupported("an await after another part of the same expression");
            }
            let mut after = after.clone();
            after.extend(self.arguments(value)?);
            for (other, part) in parts.iter().enumerate() {
                if other != at {
                    self.reads(part, &mut after)?;
                }
            }
            self.inside(parts[at], first, &after)?;
            place += counts[at];
        }
        if waits(value, self.waiting) {
            self.kept[place].extend(after);
            place += 1;
        }
        if place != first + places(value, self.waiting) {
            return unsupported("an await in a critical section or a nested block");
        }
        Ok(())
    }

    /// What is read from the start of the code, if `after` is read after its end.
    fn code(&mut self, code: &[Instruction], first: usize, after: &Locals, exits: &Exits) -> Result<Locals, String> {
        let mut live = joined(&[after, &exits.fails]);
        let mut first = first + code_places(code, self.waiting);
        for instruction in code.iter().rev() {
            first -= instruction_places(instruction, self.waiting);
            live = self.instruction(instruction, first, live, exits)?;
            live.extend(&exits.fails);
        }
        Ok(live)
    }

    fn instruction(&mut self, instruction: &Instruction, first: usize, mut live: Locals, exits: &Exits) -> Result<Locals, String> {
        match instruction {
            Instruction::Cover(_) => {}
            Instruction::Let(local, value) | Instruction::Set(local, value) => {
                live.remove(local);
                live.extend(&exits.fails);
                self.value(value, first, &mut live)?;
            }
            Instruction::Eval(value) | Instruction::DropArray(value) => self.value(value, first, &mut live)?,
            Instruction::SetField(_, _, _, object, value, _) => {
                let in_object = places(object, self.waiting);
                if places(value, self.waiting) > 0 && !matches!(object, Value::Local(_)) {
                    return unsupported("an await after another part of the same statement");
                }
                self.reads(object, &mut live)?;
                self.value(value, first + in_object, &mut live)?;
                self.value(object, first, &mut live)?;
            }
            Instruction::Panic(value) | Instruction::Throw(value) | Instruction::Raise(value) => {
                live = exits.fails.clone();
                self.value(value, first, &mut live)?;
            }
            Instruction::Return(value) => {
                live = joined(&[&exits.returns, &exits.fails]);
                if let Some(value) = value {
                    self.value(value, first, &mut live)?;
                }
            }
            Instruction::Break => live = exits.breaks.clone(),
            Instruction::Continue => live = exits.continues.clone(),
            Instruction::If(condition, yes, no) => {
                let yes_first = first + places(condition, self.waiting);
                let no_first = yes_first + code_places(yes, self.waiting);
                let taken = self.code(yes, yes_first, &live, exits)?;
                live = self.code(no, no_first, &live, exits)?;
                live.extend(taken);
                self.value(condition, first, &mut live)?;
            }
            Instruction::Loop(body, _) => {
                let mut head = Locals::new();
                live = loop {
                    let exits = Exits {
                        breaks: live.clone(),
                        continues: head.clone(),
                        ..exits.clone()
                    };
                    let next = self.code(body, first, &head, &exits)?;
                    if next.is_subset(&head) {
                        break head;
                    }
                    head.extend(next);
                };
            }
            Instruction::For(init, condition, step, body, _) => {
                let at_condition = first + code_places(init, self.waiting);
                let at_body = at_condition + places(condition, self.waiting);
                let at_step = at_body + code_places(body, self.waiting);
                let mut head = Locals::new();
                let head = loop {
                    let after_body = self.code(step, at_step, &head, exits)?;
                    let inner = Exits {
                        breaks: live.clone(),
                        continues: after_body.clone(),
                        ..exits.clone()
                    };
                    let mut next = self.code(body, at_body, &after_body, &inner)?;
                    next.extend(&live);
                    self.value(condition, at_condition, &mut next)?;
                    if next.is_subset(&head) {
                        break head;
                    }
                    head.extend(next);
                };
                live = self.code(init, first, &head, exits)?;
            }
            Instruction::ForEach(array, counter, element, source, body) => {
                let at_body = first + places(source, self.waiting);
                let mut head = joined(&[&live, &Locals::from([*array, *counter])]);
                loop {
                    let inner = Exits {
                        breaks: live.clone(),
                        continues: head.clone(),
                        ..exits.clone()
                    };
                    let mut next = self.code(body, at_body, &head, &inner)?;
                    next.remove(element);
                    if next.is_subset(&head) {
                        break;
                    }
                    head.extend(next);
                }
                head.remove(array);
                head.remove(counter);
                live = head;
                self.value(source, first, &mut live)?;
            }
            Instruction::Protect(body, kind, value, cleanup, _) => {
                if code_places(cleanup, self.waiting) > 0 {
                    return unsupported("an await in a cleanup");
                }
                let out = joined(&[&live, &exits.breaks, &exits.continues, &exits.returns, &exits.fails]);
                let mut cleanup = self.code(cleanup, first, &out, exits)?;
                cleanup.remove(kind);
                cleanup.remove(value);
                let inner = Exits {
                    breaks: cleanup.clone(),
                    continues: cleanup.clone(),
                    returns: cleanup.clone(),
                    fails: cleanup.clone(),
                };
                live = self.code(body, first, &cleanup, &inner)?;
            }
            Instruction::Try(body, failure, catch) => {
                let mut caught = self.code(catch, first + code_places(body, self.waiting), &live, exits)?;
                caught.remove(failure);
                let inner = Exits {
                    fails: joined(&[&caught, &exits.fails]),
                    ..exits.clone()
                };
                live = self.code(body, first, &live, &inner)?;
            }
        }
        Ok(live)
    }
}
