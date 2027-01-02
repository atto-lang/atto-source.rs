//! Takes every `Option` and `Result` of a function apart, before the function is written.
//!
//! Such a value becomes two: the number of its case, which is 1 for `Some` and `Ok`, and its content as an i64, which is
//! 0 for `None` and for an error. So a local of such a type becomes two locals, and a parameter two parameters. A
//! function returns the content and leaves the case in memory, behind the state, where its caller reads it at once.
//! What is left is a function with ints and bools only, apart from the forms that `Part` recognises.
use crate::{Module, unsupported};
use atto_nominal_source::{Binary, Function, Instruction, Ty, Value as Source};

// Schemas that the checker never uses. They mark the forms that only this pass makes, as a `SumUnwrap` of them.
const CONTENT: i64 = -1;
const CONTENT_OF: i64 = -2;
const RETURNED_CASE: i64 = -3;
const RETURN_CASE: i64 = -4;

/// A form that only this pass makes.
pub enum Part<'a> {
    /// An int, a bool or a reference as an i64.
    Content(&'a Source),
    /// An i64 as what it was.
    ContentOf(&'a Source),
    /// The case of what the last call returned.
    ReturnedCase,
    /// Leaves the case of what this function returns.
    ReturnCase(&'a Source),
}

impl<'a> Part<'a> {
    pub fn of(value: &'a Source) -> Option<Self> {
        match value {
            Source::SumUnwrap(CONTENT, _, value) => Some(Part::Content(value)),
            Source::SumUnwrap(CONTENT_OF, _, value) => Some(Part::ContentOf(value)),
            Source::SumUnwrap(RETURN_CASE, _, value) => Some(Part::ReturnCase(value)),
            Source::SumUnwrap(RETURNED_CASE, ..) => Some(Part::ReturnedCase),
            _ => None,
        }
    }

    /// The value inside, if there is one.
    pub fn inside(&self) -> Option<&'a Source> {
        match self {
            Part::Content(value) | Part::ContentOf(value) | Part::ReturnCase(value) => Some(value),
            Part::ReturnedCase => None,
        }
    }
}

fn part(mark: i64, value: Source) -> Source {
    Source::SumUnwrap(mark, 0, Box::new(value))
}

fn is_sum(ty: Ty) -> bool {
    matches!(ty, Ty::Option(_) | Ty::Result(_))
}

fn is_error(ty: Ty) -> bool {
    matches!(ty, Ty::Error | Ty::ErrorClass(_))
}

/// The locals that hold one value of such a type.
#[derive(Clone, Copy)]
struct Pair {
    case: usize,
    content: usize,
}

struct Apart<'a> {
    functions: &'a [Function],
    types: &'a [Ty],
    /// The new number of each local, or the first of two.
    places: Vec<usize>,
    locals: Vec<Ty>,
    own: Option<usize>,
}

/// The same function without `Option` and `Result`.
pub fn apart(module: &Module<'_>, function: &Function, own: Option<usize>) -> Result<Function, String> {
    let (mut places, mut locals) = (Vec::new(), Vec::new());
    for ty in &function.local_types {
        places.push(locals.len());
        if is_sum(*ty) {
            locals.extend([Ty::Int, Ty::Int]);
        } else {
            locals.push(*ty);
        }
    }
    let mut parts = Apart {
        functions: &module.program.functions,
        types: &function.local_types,
        places,
        locals,
        own,
    };
    let body = parts.code(&function.body, is_sum(function.result))?;
    Ok(Function {
        routine: function.routine,
        suspends: function.suspends,
        spawns_tasks: function.spawns_tasks,
        actor: function.actor,
        result: if is_sum(function.result) { Ty::Int } else { function.result },
        parameters: parameters(function),
        locals: parts.locals.len(),
        local_types: parts.locals,
        body,
    })
}

/// How many parameters the function has then.
fn parameters(function: &Function) -> usize {
    function.parameters + function.local_types[..function.parameters].iter().filter(|ty| is_sum(**ty)).count()
}

impl Apart<'_> {
    fn fresh(&mut self, ty: Ty) -> usize {
        self.locals.push(ty);
        self.locals.len() - 1
    }

    fn pair(&mut self) -> Pair {
        Pair {
            case: self.fresh(Ty::Int),
            content: self.fresh(Ty::Int),
        }
    }

    /// Whether the value is an `Option` or a `Result`.
    fn sum(&self, value: &Source) -> bool {
        match value {
            Source::Sum(..) | Source::TrapCall(..) | Source::TrapFlat(..) => true,
            Source::Local(index) => is_sum(self.types[*index]),
            Source::Call(function, _) | Source::CallOrdered(function, _, _) => is_sum(self.functions[*function].result),
            Source::Choose(_, yes, no) => self.sum(yes) || self.sum(no),
            Source::Block(_, result) | Source::StateGuard(_, result) | Source::ActorInline(_, result) => self.sum(result),
            _ => false,
        }
    }

    fn calls_itself(&self, value: &Source) -> bool {
        matches!(value, Source::Call(function, _) | Source::CallOrdered(function, _, _) if Some(*function) == self.own)
    }

    // Statements. `pair` says that the function returns an Option or a Result.

    fn code(&mut self, code: &[Instruction], pair: bool) -> Result<Vec<Instruction>, String> {
        let mut out = Vec::new();
        for instruction in code {
            self.statement(instruction, pair, &mut out)?;
        }
        Ok(out)
    }

    fn statement(&mut self, instruction: &Instruction, pair: bool, out: &mut Vec<Instruction>) -> Result<(), String> {
        let written = match instruction {
            Instruction::Let(index, value) | Instruction::Set(index, value) => {
                let (ty, place) = (self.types[*index], self.places[*index]);
                let first = matches!(instruction, Instruction::Let(..));
                if is_sum(ty) {
                    let to = Pair {
                        case: place,
                        content: place + 1,
                    };
                    return self.assign(to, value, first, out);
                }
                let value = self.value(value)?;
                match first {
                    // Nothing can look at the error, so only the way to it counts.
                    _ if is_error(ty) => Instruction::Eval(value),
                    true => Instruction::Let(place, value),
                    false => Instruction::Set(place, value),
                }
            }
            Instruction::Eval(value) if self.sum(value) => {
                let to = self.pair();
                return self.assign(to, value, true, out);
            }
            Instruction::Eval(value) => Instruction::Eval(self.value(value)?),
            // A call of the function itself goes round again and returns nothing yet.
            Instruction::Return(Some(value)) if pair && !self.calls_itself(value) => {
                let to = self.pair();
                self.assign(to, value, true, out)?;
                out.push(Instruction::Eval(part(RETURN_CASE, Source::Local(to.case))));
                Instruction::Return(Some(Source::Local(to.content)))
            }
            Instruction::Return(Some(value)) => Instruction::Return(Some(self.value(value)?)),
            Instruction::If(condition, yes, no) => Instruction::If(self.value(condition)?, self.code(yes, pair)?, self.code(no, pair)?),
            Instruction::For(init, condition, step, body, scratch) => Instruction::For(
                self.code(init, pair)?,
                self.value(condition)?,
                self.code(step, pair)?,
                self.code(body, pair)?,
                *scratch,
            ),
            Instruction::Loop(body, exits) => Instruction::Loop(self.code(body, pair)?, *exits),
            Instruction::Try(body, error, catch) => Instruction::Try(self.code(body, pair)?, self.places[*error], self.code(catch, pair)?),
            Instruction::Protect(body, kind, value, cleanup, finally) => Instruction::Protect(
                self.code(body, pair)?,
                self.places[*kind],
                self.places[*value],
                self.code(cleanup, pair)?,
                *finally,
            ),
            other => other.clone(),
        };
        out.push(written);
        Ok(())
    }

    /// Finds the value, and then stores both parts of it.
    fn assign(&mut self, to: Pair, value: &Source, first: bool, out: &mut Vec<Instruction>) -> Result<(), String> {
        let store = |case: Source, content: Source, out: &mut Vec<Instruction>| {
            // The content comes first: to find it can need the old case.
            out.extend(if first {
                [Instruction::Let(to.content, content), Instruction::Let(to.case, case)]
            } else {
                [Instruction::Set(to.content, content), Instruction::Set(to.case, case)]
            });
        };
        match value {
            Source::Sum(_, case, content) => {
                let content = match content {
                    Some(content) => self.content(content)?,
                    None => Source::Int(0),
                };
                store(Source::Int(*case), content, out);
            }
            Source::Local(index) => {
                let place = self.places[*index];
                store(Source::Local(place), Source::Local(place + 1), out);
            }
            Source::Call(..) | Source::CallOrdered(..) => {
                let call = self.value(value)?;
                store(part(RETURNED_CASE, Source::Int(0)), call, out);
            }
            Source::Choose(condition, yes, no) => {
                let condition = self.value(condition)?;
                let (mut first_arm, mut second_arm) = (Vec::new(), Vec::new());
                self.assign(to, yes, first, &mut first_arm)?;
                self.assign(to, no, first, &mut second_arm)?;
                out.push(Instruction::If(condition, first_arm, second_arm));
            }
            Source::Block(code, result) | Source::StateGuard(code, result) | Source::ActorInline(code, result) => {
                out.extend(self.code(code, false)?);
                self.assign(to, result, first, out)?;
            }
            // Both layers have the same numbers for their cases, and an absent value and an error the same content. So the
            // joined value is the inner one, or an error.
            Source::TrapFlat(_, trapped) => match trapped.as_ref() {
                Source::TrapCall(_, false, operand) => self.trap(to, operand, true, first, out)?,
                trapped => self.assign(to, trapped, first, out)?,
            },
            Source::TrapCall(_, whole, operand) => self.trap(to, operand, *whole, first, out)?,
            _ => return unsupported("this kind of Option or Result"),
        }
        Ok(())
    }

    /// `whole` says that the operand is an `Option` or a `Result` itself, and the answer if it does not throw.
    fn trap(&mut self, to: Pair, operand: &Source, whole: bool, first: bool, out: &mut Vec<Instruction>) -> Result<(), String> {
        // What is thrown must not leave half a value, so the parts are only stored when both are known.
        let found = self.pair();
        let mut body = Vec::new();
        if whole {
            self.assign(found, operand, false, &mut body)?;
        } else {
            let content = self.content(operand)?;
            body.extend([
                Instruction::Set(found.content, content),
                Instruction::Set(found.case, Source::Int(1)),
            ]);
        }
        let failed = vec![
            Instruction::Set(found.content, Source::Int(0)),
            Instruction::Set(found.case, Source::Int(0)),
        ];
        let error = self.fresh(Ty::Error);
        out.push(Instruction::Try(body, error, failed));
        let parts = [(to.content, found.content), (to.case, found.case)];
        out.extend(parts.map(|(to, from)| match first {
            true => Instruction::Let(to, Source::Local(from)),
            false => Instruction::Set(to, Source::Local(from)),
        }));
        Ok(())
    }

    /// What `Some`, `Ok` or `Err` holds.
    fn content(&mut self, value: &Source) -> Result<Source, String> {
        if self.sum(value) {
            return unsupported("an Option or Result inside another one");
        }
        if crate::function::plain_error(value) && matches!(value, Source::Product(..)) {
            return Ok(Source::Int(0));
        }
        if matches!(value, Source::Local(index) if is_error(self.types[*index])) {
            return Ok(Source::Int(0));
        }
        Ok(part(CONTENT, self.value(value)?))
    }

    // Values.

    /// The locals that hold the value, after the statements that find it.
    fn held(&mut self, value: &Source, out: &mut Vec<Instruction>) -> Result<Pair, String> {
        if let Source::Local(index) = value {
            let case = self.places[*index];
            return Ok(Pair { case, content: case + 1 });
        }
        let to = self.pair();
        self.assign(to, value, true, out)?;
        Ok(to)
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
            Source::Local(index) if is_sum(self.types[*index]) => return unsupported("an Option or Result here"),
            Source::Local(index) => Source::Local(self.places[*index]),
            Source::Unary(op, operand) => Source::Unary(*op, self.boxed(operand)?),
            Source::Binary(op, left, right) => Source::Binary(*op, self.boxed(left)?, self.boxed(right)?),
            Source::Choose(condition, yes, no) => Source::Choose(self.boxed(condition)?, self.boxed(yes)?, self.boxed(no)?),
            Source::New(class, mask, fields) => Source::New(*class, *mask, self.values(fields)?),
            Source::Field(class, field, object) => Source::Field(*class, *field, self.boxed(object)?),
            Source::Cli(op, operands) => Source::Cli(*op, self.values(operands)?),
            Source::Call(function, arguments) => Source::Call(*function, self.arguments(arguments)?),
            Source::CallOrdered(function, arguments, slots) => {
                let callee = &self.functions[*function];
                let before = |slot: usize| callee.local_types[..slot].iter().filter(|ty| is_sum(**ty)).count();
                let mut placed = Vec::new();
                for slot in slots {
                    placed.push(slot + before(*slot));
                    if is_sum(callee.local_types[*slot]) {
                        placed.push(slot + before(*slot) + 1);
                    }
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
                let held = self.held(sum, &mut code)?;
                let wrong = vec![Instruction::Panic(Source::Int(0))];
                code.push(Instruction::If(is_case(held, *case, Binary::Ne), wrong, vec![]));
                Source::Block(code, Box::new(part(CONTENT_OF, Source::Local(held.content))))
            }
            Source::SumUnwrapOr(_, sum, other) => {
                let mut code = Vec::new();
                // Kept apart from the local, which the other value may change.
                let held = self.pair();
                self.assign(held, sum, true, &mut code)?;
                let content = self.content(other)?;
                let fallback = self.fresh(Ty::Int);
                code.push(Instruction::Let(fallback, content));
                let found = Source::Choose(
                    Box::new(is_case(held, 1, Binary::Eq)),
                    Box::new(Source::Local(held.content)),
                    Box::new(Source::Local(fallback)),
                );
                Source::Block(code, Box::new(part(CONTENT_OF, found)))
            }
            other => other.clone(),
        })
    }

    /// Two arguments for an `Option` or a `Result`, the first of which brings the statements.
    fn arguments(&mut self, arguments: &[Source]) -> Result<Vec<Source>, String> {
        let mut out = Vec::new();
        for argument in arguments {
            if !self.sum(argument) {
                out.push(self.value(argument)?);
                continue;
            }
            let mut code = Vec::new();
            let held = self.held(argument, &mut code)?;
            out.push(Source::Block(code, Box::new(Source::Local(held.case))));
            out.push(Source::Local(held.content));
        }
        Ok(out)
    }
}

fn is_case(held: Pair, case: i64, op: Binary) -> Source {
    Source::Binary(op, Box::new(Source::Local(held.case)), Box::new(Source::Int(case)))
}
