//! Takes every `Option`, `Result` and enum with fields of a function apart, before the function is written.
//!
//! Such a value becomes several words, each an i64. The first is the number of its case, which is 1 for `Some` and `Ok`.
//! Then comes the content, which can be such a value itself, or the cells that the cases of an enum share. What a case
//! does not use is 0, and so is an error. A local of such a type becomes one local for each word, and a parameter one
//! parameter. A function returns the last word and leaves the others in memory, behind the state, where its caller reads
//! them at once. What is left is a function with ints and bools only, apart from the forms that `Part` recognises.
use crate::{Module, unsupported};
use atto_nominal_source::{Binary, CliOp, Function, Instruction, Ty, Value as Source, Widths};

// Schemas that the checker never uses. They mark the forms that only this pass makes, as a `SumUnwrap` of them.
const CONTENT: i64 = -1;
const CONTENT_OF: i64 = -2;
const RETURNED: i64 = -3;
const RETURN: i64 = -4;

/// A form that only this pass makes.
pub enum Part<'a> {
    /// An int, a bool or a reference as an i64.
    Content(&'a Source),
    /// An i64 as what it was.
    ContentOf(&'a Source),
    /// This word of what the last call returned.
    Returned(usize),
    /// Leaves this word of what this function returns.
    Return(usize, &'a Source),
}

impl<'a> Part<'a> {
    pub fn of(value: &'a Source) -> Option<Self> {
        match value {
            Source::SumUnwrap(CONTENT, _, value) => Some(Part::Content(value)),
            Source::SumUnwrap(CONTENT_OF, _, value) => Some(Part::ContentOf(value)),
            Source::SumUnwrap(RETURN, word, value) => Some(Part::Return(*word as usize, value)),
            Source::SumUnwrap(RETURNED, word, _) => Some(Part::Returned(*word as usize)),
            _ => None,
        }
    }

    /// The value inside, if there is one.
    pub fn inside(&self) -> Option<&'a Source> {
        match self {
            Part::Content(value) | Part::ContentOf(value) | Part::Return(_, value) => Some(value),
            Part::Returned(_) => None,
        }
    }
}

fn part(mark: i64, word: usize, value: Source) -> Source {
    Source::SumUnwrap(mark, word as i64, Box::new(value))
}

fn is_error(ty: Ty) -> bool {
    matches!(ty, Ty::Error | Ty::ErrorClass(_))
}

/// The locals that hold one value of such a type, next to each other.
#[derive(Clone, Copy)]
struct Words {
    first: usize,
    count: usize,
}

impl Words {
    fn all(self) -> impl DoubleEndedIterator<Item = usize> {
        self.first..self.first + self.count
    }

    /// Those behind the case.
    fn content(self) -> Words {
        Words {
            first: self.first + 1,
            count: self.count - 1,
        }
    }
}

/// Gives the local its first value, or another one.
fn store(first: bool, to: usize, value: Source) -> Instruction {
    if first {
        Instruction::Let(to, value)
    } else {
        Instruction::Set(to, value)
    }
}

struct Apart<'a> {
    functions: &'a [Function],
    widths: &'a Widths,
    types: &'a [Ty],
    /// The new number of each local, or the first of several.
    places: Vec<usize>,
    locals: Vec<Ty>,
    own: Option<usize>,
    /// The case of a value that a condition around this place has tested already.
    known: Vec<(usize, i64)>,
}

/// The same function without `Option`, `Result` and enums with fields.
pub fn apart(module: &Module<'_>, function: &Function, own: Option<usize>) -> Result<Function, String> {
    let widths = &module.program.widths;
    let (mut places, mut locals) = (Vec::new(), Vec::new());
    for ty in &function.local_types {
        places.push(locals.len());
        match widths.of(*ty) {
            1 => locals.push(*ty),
            words => locals.extend(vec![Ty::Int; words]),
        }
    }
    let mut parts = Apart {
        functions: &module.program.functions,
        widths,
        types: &function.local_types,
        places,
        locals,
        own,
        known: Vec::new(),
    };
    let apart = widths.of(function.result) > 1;
    let body = parts.code(&function.body, apart)?;
    Ok(Function {
        routine: function.routine,
        suspends: function.suspends,
        spawns_tasks: function.spawns_tasks,
        gives_task: function.gives_task,
        actor: function.actor,
        result: if apart { Ty::Int } else { function.result },
        parameters: (function.local_types[..function.parameters].iter()).map(|ty| widths.of(*ty)).sum(),
        locals: parts.locals.len(),
        local_types: parts.locals,
        body,
    })
}

impl Apart<'_> {
    fn fresh(&mut self, ty: Ty) -> usize {
        self.locals.push(ty);
        self.locals.len() - 1
    }

    fn words(&mut self, count: usize) -> Words {
        let first = self.locals.len();
        self.locals.extend(vec![Ty::Int; count]);
        Words { first, count }
    }

    fn of_local(&self, index: usize) -> Words {
        Words {
            first: self.places[index],
            count: self.widths.of(self.types[index]),
        }
    }

    /// How many words the value has.
    fn width(&self, value: &Source) -> usize {
        match value {
            Source::Sum(schema, ..) | Source::Product(schema, _) => self.widths.of_schema(*schema),
            Source::SumUnwrap(schema, ..) | Source::SumUnwrapOr(schema, ..) => self.widths.of_schema(*schema).max(2) - 1,
            Source::TrapCall(_, true, operand) => self.width(operand),
            Source::TrapCall(_, false, operand) => 1 + self.width(operand),
            Source::TrapFlat(_, trapped) => match trapped.as_ref() {
                Source::TrapCall(_, _, operand) => self.width(operand),
                trapped => self.width(trapped),
            },
            Source::Local(index) => self.widths.of(self.types[*index]),
            Source::Call(function, _) | Source::CallOrdered(function, _, _) => self.widths.of(self.functions[*function].result),
            Source::Choose(_, yes, no) => self.width(yes).max(self.width(no)),
            Source::Block(_, result) | Source::StateGuard(_, result) | Source::ActorInline(_, result) => self.width(result),
            _ => 1,
        }
    }

    fn calls_itself(&self, value: &Source) -> bool {
        matches!(value, Source::Call(function, _) | Source::CallOrdered(function, _, _) if Some(*function) == self.own)
    }

    // Statements. `apart` says that the function returns several words.

    fn code(&mut self, code: &[Instruction], apart: bool) -> Result<Vec<Instruction>, String> {
        let mut out = Vec::new();
        for instruction in code {
            self.statement(instruction, apart, &mut out)?;
        }
        Ok(out)
    }

    fn statement(&mut self, instruction: &Instruction, apart: bool, out: &mut Vec<Instruction>) -> Result<(), String> {
        let written = match instruction {
            Instruction::Let(index, value) | Instruction::Set(index, value) => {
                let (to, first) = (self.of_local(*index), matches!(instruction, Instruction::Let(..)));
                if to.count > 1 {
                    return self.assign(to, value, first, out);
                }
                let value = self.value(value)?;
                // Nothing can look at an error, so only the way to it counts.
                if is_error(self.types[*index]) {
                    Instruction::Eval(value)
                } else {
                    store(first, to.first, value)
                }
            }
            Instruction::Eval(value) if self.width(value) > 1 => {
                let to = self.words(self.width(value));
                return self.assign(to, value, true, out);
            }
            Instruction::Eval(value) => Instruction::Eval(self.value(value)?),
            // A call of the function itself goes round again and returns nothing yet.
            Instruction::Return(Some(value)) if apart && !self.calls_itself(value) => {
                let to = self.words(self.width(value));
                self.assign(to, value, true, out)?;
                let last = to.first + to.count - 1;
                out.extend((to.first..last).map(|word| Instruction::Eval(part(RETURN, word - to.first, Source::Local(word)))));
                Instruction::Return(Some(Source::Local(last)))
            }
            Instruction::Return(Some(value)) => Instruction::Return(Some(self.value(value)?)),
            Instruction::If(condition, yes, no) => {
                let found = self.value(condition)?;
                let yes = self.knowing(condition, true, |parts| parts.code(yes, apart))?;
                let no = self.knowing(condition, false, |parts| parts.code(no, apart))?;
                Instruction::If(found, yes, no)
            }
            Instruction::For(init, condition, step, body, scratch) => Instruction::For(
                self.code(init, apart)?,
                self.value(condition)?,
                self.code(step, apart)?,
                self.code(body, apart)?,
                *scratch,
            ),
            Instruction::Loop(body, exits) => Instruction::Loop(self.code(body, apart)?, *exits),
            Instruction::Try(body, error, catch) => {
                Instruction::Try(self.code(body, apart)?, self.places[*error], self.code(catch, apart)?)
            }
            Instruction::Protect(body, kind, value, cleanup, finally) => Instruction::Protect(
                self.code(body, apart)?,
                self.places[*kind],
                self.places[*value],
                self.code(cleanup, apart)?,
                *finally,
            ),
            other => other.clone(),
        };
        out.push(written);
        Ok(())
    }

    /// Finds the value, and then stores all of its words.
    fn assign(&mut self, to: Words, value: &Source, first: bool, out: &mut Vec<Instruction>) -> Result<(), String> {
        match value {
            Source::Sum(_, case, content) => {
                match content {
                    Some(content) => self.assign_content(to.content(), content, first, out)?,
                    None => out.extend(to.content().all().map(|word| store(first, word, Source::Int(0)))),
                }
                out.push(store(first, to.first, Source::Int(*case)));
            }
            Source::Product(_, cells) => {
                // The checker has found every part already, or it is a cell of the state. So nothing can fail while only some
                // words are stored.
                let found = |cell: &Source| match cell {
                    Source::ProductIndex(_, _, record, _) => at_hand(record),
                    Source::Cli(op, _) => matches!(op, CliOp::MailStateGet(_)),
                    cell => at_hand(cell),
                };
                if !cells.iter().all(found) {
                    return unsupported("an enum made of this");
                }
                for (word, cell) in to.all().zip(cells) {
                    self.assign_content(Words { first: word, count: 1 }, cell, first, out)?;
                }
            }
            Source::Local(index) => {
                let from = self.of_local(*index);
                out.extend(to.all().zip(from.all()).map(|(to, from)| store(first, to, Source::Local(from))));
            }
            Source::Call(..) | Source::CallOrdered(..) => {
                let call = self.value(value)?;
                let last = to.first + to.count - 1;
                out.push(store(first, last, call));
                out.extend((to.first..last).map(|word| store(first, word, part(RETURNED, word - to.first, Source::Int(0)))));
            }
            Source::Choose(condition, yes, no) => {
                let found = self.value(condition)?;
                let (mut first_arm, mut second_arm) = (Vec::new(), Vec::new());
                self.knowing(condition, true, |parts| parts.assign(to, yes, first, &mut first_arm))?;
                self.knowing(condition, false, |parts| parts.assign(to, no, first, &mut second_arm))?;
                out.push(Instruction::If(found, first_arm, second_arm));
            }
            Source::Block(code, result) | Source::StateGuard(code, result) | Source::ActorInline(code, result) => {
                out.extend(self.code(code, false)?);
                self.assign(to, result, first, out)?;
            }
            Source::SumUnwrap(_, case, sum) => {
                let held = self.opened(sum, *case, out)?;
                out.extend(to.all().zip(held.all()).map(|(to, from)| store(first, to, Source::Local(from))));
            }
            Source::SumUnwrapOr(_, sum, other) => {
                let found = self.opened_or(sum, other, out)?;
                out.extend(to.all().zip(found).map(|(to, found)| store(first, to, found)));
            }
            // Both layers have the same numbers for their cases, and an absent value and an error the same content. So the
            // joined value is the inner one, or an error.
            Source::TrapFlat(_, trapped) => match trapped.as_ref() {
                Source::TrapCall(_, false, operand) => self.trap(to, operand, true, first, out)?,
                trapped => self.assign(to, trapped, first, out)?,
            },
            Source::TrapCall(_, whole, operand) => self.trap(to, operand, *whole, first, out)?,
            _ => return unsupported("this kind of enum, Option or Result"),
        }
        Ok(())
    }

    /// Stores what `Some`, `Ok`, `Err` or one cell of an enum holds. It can have fewer words than there is room for.
    fn assign_content(&mut self, to: Words, value: &Source, first: bool, out: &mut Vec<Instruction>) -> Result<(), String> {
        let count = self.width(value);
        let known = Words { count, ..to };
        if count > 1 {
            self.assign(known, value, first, out)?;
        } else {
            let content = self.content(value)?;
            out.push(store(first, to.first, content));
        }
        out.extend(to.all().skip(count).map(|word| store(first, word, Source::Int(0))));
        Ok(())
    }

    /// `whole` says that the operand is an `Option` or a `Result` itself, and the answer if it does not throw.
    fn trap(&mut self, to: Words, operand: &Source, whole: bool, first: bool, out: &mut Vec<Instruction>) -> Result<(), String> {
        // What is thrown must not leave half a value, so the words are only stored when all are known.
        let found = self.words(to.count);
        let mut body = Vec::new();
        if whole {
            self.assign(found, operand, false, &mut body)?;
        } else {
            self.assign_content(found.content(), operand, false, &mut body)?;
            body.push(Instruction::Set(found.first, Source::Int(1)));
        }
        let failed = found.all().rev().map(|word| Instruction::Set(word, Source::Int(0))).collect();
        let error = self.fresh(Ty::Error);
        out.push(Instruction::Try(body, error, failed));
        out.extend(to.all().zip(found.all()).map(|(to, from)| store(first, to, Source::Local(from))));
        Ok(())
    }

    /// One word of what `Some`, `Ok`, `Err` or an enum holds.
    fn content(&mut self, value: &Source) -> Result<Source, String> {
        if crate::function::plain_error(value) && matches!(value, Source::Product(..)) {
            return Ok(Source::Int(0));
        }
        if matches!(value, Source::Local(index) if is_error(self.types[*index])) {
            return Ok(Source::Int(0));
        }
        if matches!(value, Source::Int(_)) {
            return Ok(value.clone());
        }
        Ok(part(CONTENT, 0, self.value(value)?))
    }

    // Values.

    /// The locals that hold the value, after the statements that find it.
    fn held(&mut self, value: &Source, out: &mut Vec<Instruction>) -> Result<Words, String> {
        if let Source::Local(index) = value {
            return Ok(self.of_local(*index));
        }
        let to = self.words(self.width(value));
        self.assign(to, value, true, out)?;
        Ok(to)
    }

    /// Does this where the condition has turned out so.
    fn knowing<T>(&mut self, condition: &Source, holds: bool, work: impl FnOnce(&mut Self) -> T) -> T {
        let outer = self.known.len();
        if let Source::SumTest(_, case, sum) = condition
            && let Source::Local(index) = sum.as_ref()
        {
            // There are two cases, and an `Option` or a `Result` never changes.
            self.known.push((*index, if holds { *case } else { 1 - *case }));
        }
        let done = work(self);
        self.known.truncate(outer);
        done
    }

    /// The content of the value. It throws if the value is in another case.
    fn opened(&mut self, sum: &Source, case: i64, out: &mut Vec<Instruction>) -> Result<Words, String> {
        let held = self.held(sum, out)?;
        if !matches!(sum, Source::Local(index) if self.known.contains(&(*index, case))) {
            let wrong = vec![Instruction::Throw(Source::Int(0))];
            out.push(Instruction::If(is_case(held, case, Binary::Ne), wrong, vec![]));
        }
        Ok(held.content())
    }

    /// The words of the content, or of the other value.
    fn opened_or(&mut self, sum: &Source, other: &Source, out: &mut Vec<Instruction>) -> Result<Vec<Source>, String> {
        // Kept apart from the local, which the other value may change.
        let held = self.words(self.width(sum));
        self.assign(held, sum, true, out)?;
        if at_hand(other) {
            // Nobody sees whether it was found, so it takes the place of what is missing.
            let mut missing = Vec::new();
            self.assign_content(held.content(), other, false, &mut missing)?;
            out.push(Instruction::If(is_case(held, 1, Binary::Ne), missing, vec![]));
            return Ok(held.content().all().map(Source::Local).collect());
        }
        let fallback = self.words(held.count - 1);
        self.assign_content(fallback, other, true, out)?;
        let choose = |(word, other)| {
            Source::Choose(
                Box::new(is_case(held, 1, Binary::Eq)),
                Box::new(Source::Local(word)),
                Box::new(Source::Local(other)),
            )
        };
        Ok(held.content().all().zip(fallback.all()).map(choose).collect())
    }

    fn values(&mut self, values: &[Source]) -> Result<Vec<Source>, String> {
        values.iter().map(|value| self.value(value)).collect()
    }

    fn boxed(&mut self, value: &Source) -> Result<Box<Source>, String> {
        Ok(Box::new(self.value(value)?))
    }

    /// An int, a bool, or nothing at all.
    fn value(&mut self, value: &Source) -> Result<Source, String> {
        Ok(match value {
            Source::Local(index) if self.widths.of(self.types[*index]) > 1 => return unsupported("an enum, Option or Result here"),
            Source::Local(index) => Source::Local(self.places[*index]),
            Source::Unary(op, operand) => Source::Unary(*op, self.boxed(operand)?),
            Source::Binary(op, left, right) => Source::Binary(*op, self.boxed(left)?, self.boxed(right)?),
            Source::Choose(condition, yes, no) => {
                let found = self.boxed(condition)?;
                let yes = self.knowing(condition, true, |parts| parts.boxed(yes))?;
                let no = self.knowing(condition, false, |parts| parts.boxed(no))?;
                Source::Choose(found, yes, no)
            }
            Source::New(class, mask, fields) => Source::New(*class, *mask, self.values(fields)?),
            Source::Field(class, field, object) => Source::Field(*class, *field, self.boxed(object)?),
            Source::Cli(op, operands) => Source::Cli(*op, self.values(operands)?),
            Source::Call(function, arguments) => Source::Call(*function, self.arguments(arguments)?),
            Source::CallOrdered(function, arguments, slots) => {
                let callee = &self.functions[*function];
                let mut placed = Vec::new();
                for slot in slots {
                    let first: usize = callee.local_types[..*slot].iter().map(|ty| self.widths.of(*ty)).sum();
                    placed.extend(first..first + self.widths.of(callee.local_types[*slot]));
                }
                Source::CallOrdered(*function, self.arguments(arguments)?, placed)
            }
            Source::Block(code, result) => Source::Block(self.code(code, false)?, self.boxed(result)?),
            Source::StateGuard(code, result) => Source::StateGuard(self.code(code, false)?, self.boxed(result)?),
            Source::ActorInline(code, result) => Source::ActorInline(self.code(code, false)?, self.boxed(result)?),
            Source::SumTest(_, case, sum) => {
                let mut code = Vec::new();
                let held = self.held(sum, &mut code)?;
                Source::Block(code, Box::new(is_case(held, *case, Binary::Eq)))
            }
            Source::SumUnwrap(_, case, sum) => {
                let mut code = Vec::new();
                let held = self.opened(sum, *case, &mut code)?;
                Source::Block(code, Box::new(part(CONTENT_OF, 0, Source::Local(held.first))))
            }
            Source::SumUnwrapOr(_, sum, other) => {
                let mut code = Vec::new();
                let mut found = self.opened_or(sum, other, &mut code)?;
                Source::Block(code, Box::new(part(CONTENT_OF, 0, found.remove(0))))
            }
            Source::ProductIndex(schema, _, record, at) if self.widths.of_schema(*schema) > 1 => {
                let Source::Int(at) = at.as_ref() else {
                    return unsupported("this field of an enum");
                };
                let mut code = Vec::new();
                let held = self.held(record, &mut code)?;
                let cell = part(CONTENT_OF, 0, Source::Local(held.first + *at as usize));
                if code.is_empty() {
                    cell
                } else {
                    Source::Block(code, Box::new(cell))
                }
            }
            other => other.clone(),
        })
    }

    /// An argument for each word, the first of which brings the statements.
    fn arguments(&mut self, arguments: &[Source]) -> Result<Vec<Source>, String> {
        let mut out = Vec::new();
        for argument in arguments {
            if self.width(argument) == 1 {
                out.push(self.value(argument)?);
                continue;
            }
            let mut code = Vec::new();
            let held = self.held(argument, &mut code)?;
            out.push(Source::Block(code, Box::new(Source::Local(held.first))));
            out.extend(held.content().all().map(Source::Local));
        }
        Ok(out)
    }
}

/// Whether the value is there without any work.
fn at_hand(value: &Source) -> bool {
    match value {
        Source::Int(_) | Source::Local(_) => true,
        Source::Sum(_, _, content) => content.as_deref().is_none_or(at_hand),
        Source::Product(_, cells) => cells.iter().all(at_hand),
        _ => false,
    }
}

fn is_case(held: Words, case: i64, op: Binary) -> Source {
    Source::Binary(op, Box::new(Source::Local(held.first)), Box::new(Source::Int(case)))
}
