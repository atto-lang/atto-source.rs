//! Takes every `Option`, `Result`, enum with fields and object of a function apart, before the function is written.
//!
//! Such a value becomes several words, each an i64. An `Option`, a `Result` and an enum start with the number of the case,
//! which is 1 for `Some` and `Ok`. Then comes the content, which can be such a value itself, or the cells that the cases of
//! an enum share. `Ok` and `Err` share theirs too, unless only one of them has a string there. What a case does not use is 0.
//! An object has the words of its fields. No field of it ever changes, so a copy is as good as the object. A reference to an
//! actor is the number of its slot, and slot 0 is empty.
//!
//! An error is 0 if the actor never looks into one. If it does, an error is a code word, which also says what class it has, its
//! message, and then the words that the fields of all error classes share.
//!
//! A local of such a type becomes one local for each word, a parameter one parameter and a result one result. What is left
//! is a function with ints, bools and references only, apart from the forms that `Part` recognises.
use crate::function::{Callee, Uses, type_name, uses, walk};
use crate::{Mail, Module, in_tail, unsupported};
use atto_nominal_source::{
    ActorStateField, Binary, CliOp, ERROR_SCHEMA, Function, Instruction, LoopScratch, RESULT_SCHEMAS, TrapLayers, Ty, Value as Source,
    Widths,
};
use std::collections::BTreeMap;

// Schemas that the checker never uses. They mark the forms that only this pass makes, as a `SumUnwrap` of them.
const CONTENT: i64 = -1;
const CONTENT_OF: i64 = -2;
const RETURNED: i64 = -3;
const RETURN: i64 = -4;
const MESSAGE: i64 = -5;
const THROW: i64 = -6;
const THROWN: i64 = -7;
/// The forms for arrays: these numbers and less.
const ACCESS: i64 = -8;

/// What to do with an array, or with the address of one of its elements.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Access {
    /// The address of the element, which has to be there. The operand is an `ArrayGet`.
    At,
    /// The same, to change the element.
    Slot,
    /// The same, for an element that is there for sure.
    Inside,
    /// The same, or 0 if it is not there.
    Maybe,
    /// How many elements there are.
    Count,
    /// Makes room for one more at the end, and gives its address.
    Grow,
    /// Takes the last one off, and gives its address, or 0 if there is none.
    Pop,
    /// An i64 from the address: this word of an element.
    Load,
    /// A new array with room for so many bytes. The operand is ignored.
    New,
}

impl Access {
    const ALL: [Access; 9] = [
        Access::At,
        Access::Slot,
        Access::Inside,
        Access::Maybe,
        Access::Count,
        Access::Grow,
        Access::Pop,
        Access::Load,
        Access::New,
    ];

    fn mark(self) -> i64 {
        ACCESS - self as i64
    }
}

/// The words in front of the first element of a new array.
const HEADER: usize = 2;

/// What goes wrong in an operation or an `unwrap`. Such an error is this number, which is negative, until someone catches it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fault {
    Overflow = -1,
    ZeroDivisor = -2,
    ShiftCount = -3,
    UnwrapOption = -4,
    UnwrapResult = -5,
}

/// The code of an error that the language makes, and the code word of the one that `trap!` makes of `None`. That has a class
/// of its own and no code.
const FAULT_CODE: i64 = 1;
const ABSENT: i64 = 1 << 62;

/// A form that only this pass makes.
pub enum Part<'a> {
    /// An int, a bool, a reference or a string as an i64.
    Content(&'a Source),
    /// An i64 as what it was.
    ContentOf(&'a Source),
    /// This word of what the last call returned.
    Returned(usize),
    /// Leaves this word of what this function returns.
    Return(usize, &'a Source),
    /// This word of the message, as an i64.
    Message(usize),
    /// Leaves this word of the error that is thrown next.
    Throw(usize, &'a Source),
    /// This word of the error that a `catch` begins with.
    Thrown(usize),
    /// The number is how many words an element has, or as the kind of access says.
    Array(Access, usize, &'a Source),
}

impl<'a> Part<'a> {
    pub fn of(value: &'a Source) -> Option<Self> {
        match value {
            Source::SumUnwrap(CONTENT, _, value) => Some(Part::Content(value)),
            Source::SumUnwrap(CONTENT_OF, _, value) => Some(Part::ContentOf(value)),
            Source::SumUnwrap(RETURN, word, value) => Some(Part::Return(*word as usize, value)),
            Source::SumUnwrap(RETURNED, word, _) => Some(Part::Returned(*word as usize)),
            Source::SumUnwrap(MESSAGE, word, _) => Some(Part::Message(*word as usize)),
            Source::SumUnwrap(THROW, word, value) => Some(Part::Throw(*word as usize, value)),
            Source::SumUnwrap(THROWN, word, _) => Some(Part::Thrown(*word as usize)),
            Source::SumUnwrap(mark, number, value) if *mark <= ACCESS => {
                let access = *Access::ALL.get(usize::try_from(ACCESS - mark).ok()?)?;
                Some(Part::Array(access, *number as usize, value))
            }
            _ => None,
        }
    }

    /// The value inside, if there is one.
    pub fn inside(&self) -> Option<&'a Source> {
        match self {
            Part::Content(value) | Part::ContentOf(value) | Part::Array(_, _, value) => Some(value),
            Part::Return(_, value) | Part::Throw(_, value) => Some(value),
            Part::Returned(_) | Part::Message(_) | Part::Thrown(_) => None,
        }
    }
}

fn part(mark: i64, word: usize, value: Source) -> Source {
    Source::SumUnwrap(mark, word as i64, Box::new(value))
}

fn word_of_message(word: usize) -> Source {
    part(MESSAGE, word, Source::Int(0))
}

fn array(access: Access, number: usize, operand: Source) -> Source {
    part(access.mark(), number, operand)
}

fn element(array: Source, index: Source) -> Source {
    Source::ArrayGet(Box::new(array), Box::new(index))
}

/// Stores a word behind an address.
fn put(address: Source, word: usize, value: Source) -> Instruction {
    let word = Source::Int(word as i64);
    Instruction::Eval(Source::ArraySet(Box::new(address), Box::new(word), Box::new(value), Ty::Int))
}

/// Whoever moves strings and arrays has to find them, so their locals keep that type.
fn in_memory(word: Ty) -> bool {
    in_tail(word)
}

pub(crate) fn is_error(ty: Ty) -> bool {
    matches!(ty, Ty::Error | Ty::ErrorClass(_))
}

/// Whether the words refer to an actor. `Void` is a word that does so in one case of a `Result`.
fn refers(words: &[Ty]) -> bool {
    words.iter().any(|word| matches!(word, Ty::ActorRef(_) | Ty::Void))
}

fn class_schema(class: usize) -> i64 {
    class as i64 + 1
}

/// Where the code and the message of an error are, and after the word for its shape its fields.
const MESSAGE_OF_ERROR: usize = 1;
const FIRST_FIELD: usize = 3;

/// The class that the code word of an error names.
fn class_of_code(code: i64) -> Option<usize> {
    (((code >> 32) & 0x1fff_ffff) as usize).checked_sub(1)
}

/// The locals that hold one value of such a type, next to each other.
#[derive(Clone, Copy)]
struct Words {
    first: usize,
    count: usize,
}

impl Words {
    fn all(self) -> std::ops::Range<usize> {
        self.first..self.first + self.count
    }

    /// Those behind the case.
    fn content(self) -> impl Iterator<Item = usize> {
        self.all().skip(1)
    }

    fn part(self, (first, count): (usize, usize)) -> Words {
        Words {
            first: self.first + first,
            count,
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

/// What `trap!` looks at: an `Option` or `Result` that it joins with its own, the `Result` that it gives, or anything else.
enum Trapped {
    Joined(TrapLayers),
    Result,
    Value,
}

struct Apart<'a> {
    module: &'a Module<'a>,
    widths: &'a Widths,
    function: &'a Function,
    types: &'a [Ty],
    /// The new number of each local, or the first of several.
    places: Vec<usize>,
    locals: Vec<Ty>,
    callee: Callee,
    /// The case of a value that a condition around this place has tested already.
    known: Vec<(usize, i64)>,
}

/// The same function without `Option`, `Result`, enums with fields and objects.
pub fn apart(module: &Module<'_>, function: &Function, callee: Callee) -> Result<Function, String> {
    let widths = module.widths;
    let (mut places, mut locals) = (Vec::new(), Vec::new());
    let mut all = BTreeMap::new();
    uses(&function.body, &mut all);
    for (index, ty) in function.local_types.iter().enumerate() {
        places.push(locals.len());
        let words = widths.words(*ty);
        // A place that starts an actor uses its slot again the next time. So nothing may keep a reference for longer.
        let Uses { lets, sets, .. } = all.get(&index).copied().unwrap_or_default();
        if *ty != Ty::Void && refers(&words) && (sets > 0 || lets > 1 && !(lets == 2 && chosen(&function.body, index))) {
            return unsupported("a variable reference to an actor");
        }
        if let Some(word) = words.iter().find_map(|word| not_held(widths, *word, &mut Vec::new())) {
            return unsupported(&format!("an array of values that hold {}", type_name(word)));
        }
        if words.len() == 1 {
            // An object with nothing but a string is that string.
            locals.push(if in_memory(words[0]) { words[0] } else { *ty });
            continue;
        }
        let strange = |word: &&Ty| {
            use Ty::*;
            !matches!(
                word,
                Int | Bool | Text | Array(_) | Void | Enum(_) | ActorRef(_) | SendAck | SendError | ReplyError
            ) && !is_error(**word)
        };
        if let Some(word) = words.iter().find(strange) {
            return unsupported(&format!("a value of type {}", type_name(*word)));
        }
        locals.extend(words.iter().map(|word| if in_memory(*word) { *word } else { Ty::Int }));
    }
    if function.result != Ty::Void && refers(&widths.words(function.result)) {
        return unsupported("a function that returns a reference to an actor");
    }
    let mut parts = Apart {
        module,
        function,
        widths,
        types: &function.local_types,
        places,
        locals,
        callee,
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

/// Whether both arms of a condition end with a value for this local.
fn chosen(code: &[Instruction], local: usize) -> bool {
    let mut found = false;
    let mut look = |instruction: &Instruction| {
        let gives = |arm: &[Instruction]| matches!(arm.last(), Some(Instruction::Let(index, _)) if *index == local);
        found |= matches!(instruction, Instruction::If(_, yes, no) if gives(yes) && gives(no));
    };
    walk(code, &mut look, &mut |_| {});
    found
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

    /// Whether this is an error and has no word that says anything.
    fn is_silent(&self, ty: Ty) -> bool {
        is_error(ty) && !self.module.errors
    }

    /// The class of an error that someone reads a field of.
    fn error_class(&self, error: &Source) -> Option<usize> {
        let class = |ty| match ty {
            Ty::ErrorClass(class) => Some(class),
            _ => None,
        };
        match error {
            Source::Local(index) => class(self.types[*index]),
            Source::Call(function, _) | Source::CallOrdered(function, _, _) => class(self.module.program.functions[*function].result),
            Source::Product(ERROR_SCHEMA, cells) => match cells.first() {
                Some(Source::Int(code)) => class_of_code(*code),
                _ => None,
            },
            Source::Block(_, result) | Source::StateGuard(_, result) | Source::ActorInline(_, result) => self.error_class(result),
            Source::Choose(_, yes, no) => self.error_class(yes).or_else(|| self.error_class(no)),
            _ => None,
        }
    }

    /// The words of a field of an object or error.
    fn field(&self, class: usize, at: usize, object: &Source) -> Result<(usize, usize), String> {
        if class_schema(class) != ERROR_SCHEMA || at <= MESSAGE_OF_ERROR {
            return Ok(self.widths.part(class_schema(class), at));
        }
        let class = self.error_class(object);
        match class.and_then(|class| self.widths.error_field(class, at - FIRST_FIELD)) {
            Some(word) => Ok((word, 1)),
            None => unsupported("a field of an error that has no name yet"),
        }
    }

    /// What an actor that replies got.
    fn is_payload(&self, value: &Source) -> bool {
        matches!((self.callee, value), (Callee::Receive(_), Source::Field(_, 1, mail) | Source::TextField(_, 1, mail)) if matches!(mail.as_ref(), Source::Local(0)))
    }

    /// The first word of it in the message, if the value is the message or a part of it. Only for one of several words.
    fn in_message(&self, value: &Source) -> Option<usize> {
        if self.module.message.words.len() == 1 {
            return None;
        }
        match value {
            value if self.is_payload(value) => Some(0),
            Source::Field(class, at, object) | Source::TextField(class, at, object) => {
                let first = self.in_message(object)?;
                Some(first + self.field(*class, *at, object).ok()?.0)
            }
            _ => None,
        }
    }

    /// How many words the value has.
    fn width(&self, value: &Source) -> usize {
        match value {
            value if self.is_payload(value) => self.module.message.words.len(),
            Source::New(class, ..) => self.widths.of_schema(class_schema(*class)),
            Source::Field(class, at, object) if self.widths.of_schema(class_schema(*class)) > 1 => {
                self.field(*class, *at, object).map_or(1, |(_, count)| count)
            }
            Source::ProductIndex(schema, _, _, at) if self.widths.of_schema(*schema) > 1 => match at.as_ref() {
                Source::Int(at) => self.widths.part(*schema, *at as usize).1,
                _ => 1,
            },
            Source::Cli(CliOp::MailSend(_, _, schema, _) | CliOp::ActorStageReply(schema) | CliOp::ActorStageReplyV2(schema), _) => {
                self.widths.of_schema(*schema)
            }
            Source::Sum(schema, ..) | Source::Product(schema, _) => self.widths.of_schema(*schema),
            Source::SumUnwrap(schema, case, _) => self.widths.part(*schema, *case as usize).1,
            Source::SumUnwrapOr(schema, ..) => self.widths.part(*schema, 1).1,
            Source::TrapCall(_, true, operand) => self.width(operand),
            Source::TrapCall(schema, false, _) => self.widths.of_schema(*schema),
            Source::TrapFlat(layers, _) => self.widths.of_schema(layers.target),
            Source::Local(index) => self.widths.of(self.types[*index]),
            Source::Call(function, _) | Source::CallOrdered(function, _, _) => {
                self.widths.of(self.module.program.functions[*function].result)
            }
            Source::Choose(_, yes, no) => self.width(yes).max(self.width(no)),
            Source::Block(_, result) | Source::StateGuard(_, result) | Source::ActorInline(_, result) => self.width(result),
            Source::ArrayGet(array, _) => self.element_words(array).unwrap_or(1),
            Source::ArrayGetCopy(schema, ..) | Source::ArrayPop(schema, _) | Source::TextFromCodepoints(schema, _) => {
                self.widths.of_schema(*schema)
            }
            _ => 1,
        }
    }

    /// The words of the content in this case. The errors of a `Result` can have no place where nobody may look at them.
    fn case(&self, held: Words, schema: i64, case: i64) -> Words {
        let (first, count) = self.widths.part(schema, case as usize);
        let count = count.min(held.count.saturating_sub(first));
        held.part((first, count))
    }

    /// The type of an array.
    fn array_type(&self, value: &Source) -> Result<Ty, String> {
        let word = |schema, at| {
            let (first, _) = self.widths.part(schema, at);
            self.widths.word_of_schema(schema, first)
        };
        let found = match value {
            Source::Local(index) => self.widths.words(self.types[*index]).first().copied(),
            Source::Call(function, _) | Source::CallOrdered(function, _, _) => {
                let result = self.module.program.functions[*function].result;
                self.widths.words(result).first().copied()
            }
            Source::Field(class, at, object) => match word(class_schema(*class), *at) {
                None => return self.array_type(object),
                found => found,
            },
            Source::SumUnwrap(schema, case, _) => word(*schema, *case as usize),
            Source::SumUnwrapOr(schema, ..) => word(*schema, 1),
            Source::Choose(_, value, _) | Source::Block(_, value) | Source::StateGuard(_, value) => return self.array_type(value),
            Source::ActorInline(_, value) | Source::ArrayView(value) => return self.array_type(value),
            Source::Cli(CliOp::ActorStateGet(field, ..), _) => self.state_field(*field).map(|field| field.ty),
            Source::ArrayGet(outer, _) => self
                .widths
                .element(self.array_type(outer)?)
                .and_then(|words| words.first().copied()),
            _ => None,
        };
        match found {
            Some(ty @ Ty::Array(_)) => Ok(ty),
            _ => unsupported("an array that has no name yet"),
        }
    }

    /// A state field of an actor that replies. Each has one word.
    fn state_field(&self, field: usize) -> Option<&ActorStateField> {
        Some(&self.module.program.actors[self.function.actor?].fields[field])
    }

    /// The number of an array in the state of an actor that replies, as a general actor counts its own.
    fn state_array(&self, value: &Source) -> Option<usize> {
        let Source::Cli(CliOp::ActorStateGet(field, ..), _) = value else {
            return None;
        };
        let state = &self.module.state;
        state[*field]
            .array
            .then(|| state[..*field].iter().filter(|cell| cell.array).count())
    }

    /// An array that nobody changes here.
    fn seen(&mut self, array: &Source) -> Result<Source, String> {
        match self.state_array(array) {
            Some(array) => Ok(Source::Cli(CliOp::MailStateArray(array, 0), vec![])),
            None => self.value(array),
        }
    }

    /// Gives a state field of an actor that replies a value.
    fn set_state(&mut self, op: CliOp, field: usize, value: &Source) -> Result<Source, String> {
        let place = Source::Cli(CliOp::ActorStateGet(field, 0, false), vec![]);
        let op = self.state_array(&place).map_or(op, CliOp::MailStateAssign);
        let set = Source::Cli(op, vec![self.value(value)?]);
        // A restart keeps the fields that only `on_start` gives a first value.
        let first = matches!(self.callee, Callee::Begin(_)) && self.state_field(field).is_some_and(|field| !field.has_initial);
        if !first || !self.module.starts_again {
            return Ok(set);
        }
        let restarted = Source::Cli(CliOp::MailRestarted, vec![]);
        let set = Instruction::If(restarted, vec![], vec![Instruction::Eval(set)]);
        Ok(after(vec![set], Source::Int(0)))
    }

    /// How many words an element of the array has.
    fn element_words(&self, array: &Source) -> Result<usize, String> {
        // Another name for an array of numbers that lasts for a loop in which the array keeps its size. So it never has to be
        // moved, and its type may say int.
        if matches!(array, Source::Viewed(_) | Source::TextSplit(..) | Source::TextCodepoints(_)) {
            return Ok(1);
        }
        if let Source::ArrayNew(values) = array {
            return Ok(values.first().map_or(1, |value| self.width(value)));
        }
        let ty = self.array_type(array)?;
        Ok(self.widths.element(ty).map_or(1, <[Ty]>::len))
    }

    fn calls_itself(&self, value: &Source) -> bool {
        matches!(value, Source::Call(function, _) | Source::CallOrdered(function, _, _) if Some(*function) == self.callee.plain())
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
            Instruction::ForEach(all, counter, element, values, body) => {
                return self.each([*all, *counter, *element], values, body, apart, out);
            }
            // Its memory comes back when the turn or a loop around it ends.
            Instruction::DropArray(_) => return Ok(()),
            Instruction::Let(index, value) | Instruction::Set(index, value) => {
                let (to, first) = (self.of_local(*index), matches!(instruction, Instruction::Let(..)));
                if to.count > 1 {
                    return self.assign(to, value, first, out);
                }
                let value = self.value(value)?;
                // Nothing looks at an error, so only the way to it counts.
                if self.is_silent(self.types[*index]) {
                    Instruction::Eval(value)
                } else {
                    store(first, to.first, value)
                }
            }
            Instruction::Eval(value) if self.width(value) > 1 && !matches!(value, Source::Cli(..)) => {
                let to = self.words(self.width(value));
                return self.assign(to, value, true, out);
            }
            Instruction::Eval(value) => Instruction::Eval(self.value(value)?),
            // A call of the function itself goes round again and returns nothing yet.
            Instruction::Return(Some(value)) if apart && !self.calls_itself(value) => {
                let to = self.words(self.widths.of(self.function.result));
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
                let body = self.code(body, apart)?;
                let mut handler = Vec::new();
                if self.module.errors {
                    let thrown = |(at, word)| Instruction::Let(word, part(THROWN, at, Source::Int(0)));
                    handler.extend(self.of_local(*error).all().enumerate().map(thrown));
                }
                handler.extend(self.code(catch, apart)?);
                Instruction::Try(body, self.places[*error], handler)
            }
            // Whether something catches it is not known here. If nothing does, its words are never found.
            Instruction::Throw(error) if self.module.errors => {
                let mut code = Vec::new();
                let words = self.held(error, &mut code)?.all().enumerate();
                code.extend(words.map(|(at, word)| Instruction::Eval(part(THROW, at, Source::Local(word)))));
                Instruction::Throw(Source::Block(code, Box::new(Source::Int(0))))
            }
            Instruction::Throw(error) => Instruction::Throw(if crate::function::plain_error(error) {
                Source::Int(0)
            } else {
                // Somebody would have to find it, if something catches it.
                Source::Block(vec![], Box::new(Source::Int(0)))
            }),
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

    /// A loop over the elements that an array has when it begins. Nothing in the loop can change how many there are.
    fn each(
        &mut self,
        [all, counter, one]: [usize; 3],
        values: &Source,
        body: &[Instruction],
        apart: bool,
        out: &mut Vec<Instruction>,
    ) -> Result<(), String> {
        let ty = self.types[all];
        let width = self.widths.element(ty).map_or(1, <[Ty]>::len);
        let (all, counter, count, at) = (self.places[all], self.places[counter], self.fresh(Ty::Int), self.fresh(Ty::Int));
        out.push(Instruction::Let(all, self.value(values)?));
        out.push(Instruction::Let(count, array(Access::Count, width, Source::Local(all))));
        let found = array(Access::Inside, width, element(Source::Local(all), Source::Local(counter)));
        let mut inside = vec![Instruction::Let(at, found)];
        let to = self.of_local(one);
        inside.extend(
            to.all()
                .enumerate()
                .map(|(word, to)| Instruction::Let(to, part(CONTENT_OF, 0, loaded(at, word)))),
        );
        inside.extend(self.code(body, apart)?);
        out.push(Instruction::For(
            vec![Instruction::Let(counter, Source::Int(0))],
            both(Binary::Lt, Source::Local(counter), Source::Local(count)),
            vec![Instruction::Set(counter, both(Binary::Add, Source::Local(counter), Source::Int(1)))],
            inside,
            LoopScratch::None,
        ));
        Ok(())
    }

    /// The value, which is found now if finding it does anything.
    fn placed(&mut self, value: &Source, out: &mut Vec<Instruction>) -> Result<Source, String> {
        let found = self.value(value)?;
        if matches!(value, Source::Int(_) | Source::Local(_) | Source::Viewed(_)) {
            return Ok(found);
        }
        let kept = self.fresh(Ty::Int);
        out.push(Instruction::Let(kept, found));
        Ok(Source::Local(kept))
    }

    /// The words of an element that an array gets, each an i64 that is there already.
    fn element(&mut self, value: &Source, width: usize, out: &mut Vec<Instruction>) -> Result<Vec<Source>, String> {
        if width > 1 {
            let held = self.held(value, out)?;
            return Ok(held.all().take(width).map(Source::Local).collect());
        }
        let found = self.content(value)?;
        if matches!(value, Source::Int(_) | Source::Local(_)) {
            return Ok(vec![found]);
        }
        let kept = self.fresh(Ty::Int);
        out.push(Instruction::Let(kept, found));
        Ok(vec![Source::Local(kept)])
    }

    /// Stores the words of an element at an address that is found last.
    fn put(&mut self, address: Source, words: Vec<Source>, mut out: Vec<Instruction>) -> Source {
        if let [word] = words.as_slice() {
            out.push(put(address, 0, word.clone()));
        } else {
            let at = self.fresh(Ty::Int);
            out.push(Instruction::Let(at, address));
            out.extend(
                words
                    .into_iter()
                    .enumerate()
                    .map(|(at_word, word)| put(Source::Local(at), at_word, word)),
            );
        }
        Source::Block(out, Box::new(Source::Int(0)))
    }

    fn set_element(&mut self, all: &Source, index: &Source, value: &Source) -> Result<Source, String> {
        let (width, mut out) = (self.element_words(all)?, Vec::new());
        let (all, index) = (self.placed(all, &mut out)?, self.placed(index, &mut out)?);
        let words = self.element(value, width, &mut out)?;
        Ok(self.put(array(Access::Slot, width, element(all, index)), words, out))
    }

    fn add_element(&mut self, all: &Source, value: &Source) -> Result<Source, String> {
        let (width, mut out) = (self.element_words(all)?, Vec::new());
        let all = self.placed(all, &mut out)?;
        let words = self.element(value, width, &mut out)?;
        Ok(self.put(array(Access::Grow, width, all), words, out))
    }

    fn new_array(&mut self, values: &[Source]) -> Result<Source, String> {
        let width = values.first().map_or(1, |value| self.width(value));
        let (new, mut out) = (self.fresh(Ty::Int), Vec::new());
        out.push(Instruction::Let(new, array(Access::New, 8 * width * values.len(), Source::Int(0))));
        for (at, value) in values.iter().enumerate() {
            let words = self.element(value, width, &mut out)?;
            let first = HEADER + at * width;
            out.extend(
                words
                    .into_iter()
                    .enumerate()
                    .map(|(word, value)| put(Source::Local(new), first + word, value)),
            );
        }
        Ok(Source::Block(out, Box::new(Source::Local(new))))
    }

    /// `Some` with the element at the address, or `None` if that is 0.
    fn assign_found(&mut self, to: Words, address: Source, first: bool, out: &mut Vec<Instruction>) {
        let at = self.fresh(Ty::Int);
        out.push(Instruction::Let(at, address));
        let words = |found: fn(usize, usize) -> Source| to.content().enumerate().map(move |(word, to)| store(first, to, found(at, word)));
        let some = words(loaded).chain([store(first, to.first, Source::Int(1))]).collect();
        let none = words(|_, _| Source::Int(0))
            .chain([store(first, to.first, Source::Int(0))])
            .collect();
        out.push(Instruction::If(both(Binary::Ne, Source::Local(at), Source::Int(0)), some, none));
    }

    /// Finds the value, and then stores all of its words.
    fn assign(&mut self, to: Words, value: &Source, first: bool, out: &mut Vec<Instruction>) -> Result<(), String> {
        match value {
            Source::Sum(schema, case, content) => {
                let mut own = self.case(to, *schema, *case);
                match content {
                    Some(content) if own.count > 0 => self.assign_content(own, content, first, out)?,
                    Some(content) => {
                        let found = self.content(content)?;
                        out.push(Instruction::Eval(found));
                    }
                    None => own.count = 0,
                }
                let rest = to.content().filter(|word| !own.all().contains(word));
                out.extend(rest.map(|word| store(first, word, Source::Int(0))));
                out.push(store(first, to.first, Source::Int(*case)));
            }
            Source::Product(ERROR_SCHEMA, cells) => self.assign_error(to, cells, first, out)?,
            Source::Product(schema, cells) => {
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
                for (at, cell) in cells.iter().enumerate() {
                    self.assign_content(to.part(self.widths.part(*schema, at)), cell, first, out)?;
                }
            }
            Source::New(class, _, fields) => {
                // A field may fail or read what this changes. Then all of them are found first.
                let direct = first || fields.iter().all(at_hand);
                let found = if direct { to } else { self.words(to.count) };
                for (at, field) in fields.iter().enumerate() {
                    self.assign_content(found.part(self.widths.part(class_schema(*class), at)), field, first || !direct, out)?;
                }
                if !direct {
                    out.extend(to.all().zip(found.all()).map(|(to, from)| store(first, to, Source::Local(from))));
                }
            }
            value if self.in_message(value).is_some() => {
                let from = self.in_message(value).expect("a part of the message");
                out.extend(to.all().zip(from..).map(|(to, word)| store(first, to, word_of_message(word))));
            }
            Source::Field(class, at, object) if self.widths.of_schema(class_schema(*class)) > 1 => {
                let field = self.field(*class, *at, object)?;
                let held = self.held(object, out)?.part(field);
                out.extend(to.all().zip(held.all()).map(|(to, from)| store(first, to, Source::Local(from))));
            }
            Source::ProductIndex(schema, _, record, at) => {
                let Source::Int(at) = at.as_ref() else {
                    return unsupported("this field of an enum");
                };
                let held = self.held(record, out)?.part(self.widths.part(*schema, *at as usize));
                out.extend(to.all().zip(held.all()).map(|(to, from)| store(first, to, Source::Local(from))));
            }
            // `Ok` if the host took it. A reply always arrives: the checker allows only one.
            Source::Cli(op, _) => {
                let done = self.value(value)?;
                if matches!(op, CliOp::MailSend(..)) {
                    out.push(store(first, to.first, part(CONTENT, 0, done)));
                } else {
                    out.push(Instruction::Eval(done));
                    out.push(store(first, to.first, Source::Int(1)));
                }
                out.extend(to.content().map(|word| store(first, word, Source::Int(0))));
            }
            Source::ArrayGet(all, index) => {
                let width = self.element_words(all)?;
                let (all, index) = (self.seen(all)?, self.value(index)?);
                let at = self.fresh(Ty::Int);
                out.push(Instruction::Let(at, array(Access::At, width, element(all, index))));
                out.extend(to.all().enumerate().map(|(word, to)| store(first, to, loaded(at, word))));
            }
            Source::ArrayGetCopy(_, all, index) => {
                let width = self.element_words(all)?;
                let found = element(self.seen(all)?, self.value(index)?);
                self.assign_found(to, array(Access::Maybe, width, found), first, out);
            }
            Source::ArrayPop(_, all) => {
                let found = array(Access::Pop, self.element_words(all)?, self.value(all)?);
                self.assign_found(to, found, first, out);
            }
            Source::TextFromCodepoints(schema, all) => {
                let found = self.fresh(Ty::Int);
                out.push(Instruction::Let(found, Source::TextFromCodepoints(*schema, self.boxed(all)?)));
                let (good, bad) = (self.case(to, *schema, 1), self.case(to, *schema, 0));
                let good = self.ending(to, 1, good, vec![Source::Local(found)], first);
                let bad = self.ending(to, 0, bad, self.made(FAULT_CODE, "invalid Unicode scalar"), first);
                out.push(Instruction::If(both(Binary::Ge, Source::Local(found), Source::Int(0)), good, bad));
            }
            Source::Local(index) => {
                let from = self.of_local(*index);
                out.extend(to.all().zip(from.all()).map(|(to, from)| store(first, to, Source::Local(from))));
            }
            // An error has more words than anyone wants here.
            Source::Call(..) | Source::CallOrdered(..) if self.width(value) > to.count => {
                let held = self.held(value, out)?;
                out.extend(to.all().zip(held.all()).map(|(to, from)| store(first, to, Source::Local(from))));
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
            Source::SumUnwrap(schema, case, sum) => {
                let held = self.opened(*schema, sum, *case, out)?;
                out.extend(to.all().zip(held.all()).map(|(to, from)| store(first, to, Source::Local(from))));
            }
            Source::SumUnwrapOr(schema, sum, other) => {
                let found = self.opened_or(*schema, sum, other, out)?;
                out.extend(to.all().zip(found).map(|(to, found)| store(first, to, found)));
            }
            Source::TrapFlat(layers, trapped) => match trapped.as_ref() {
                Source::TrapCall(_, false, operand) => self.trap(to, operand, (layers.target, Trapped::Joined(*layers)), first, out)?,
                trapped => {
                    let outer = self.held(trapped, out)?;
                    let (inner, error) = (self.case(outer, layers.wrapped, 1), self.case(outer, layers.wrapped, 0));
                    let error = error.all().map(Source::Local).collect();
                    let failed = self.ending(to, 0, self.case(to, layers.target, 0), error, first);
                    let joined = self.joined(to, inner, *layers, first);
                    out.push(Instruction::If(is_case(outer, 1, Binary::Eq), joined, failed));
                }
            },
            Source::TrapCall(schema, result, operand) => {
                let form = if *result { Trapped::Result } else { Trapped::Value };
                self.trap(to, operand, (*schema, form), first, out)?
            }
            _ => return unsupported("this kind of enum, Option or Result"),
        }
        Ok(())
    }

    /// Stores what `Some`, `Ok`, `Err` or one cell of an enum holds. It can have fewer words than there is room for.
    fn assign_content(&mut self, to: Words, value: &Source, first: bool, out: &mut Vec<Instruction>) -> Result<(), String> {
        let count = self.width(value).min(to.count);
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

    /// The words of an error of this class, or of none.
    fn assign_error(&mut self, to: Words, cells: &[Source], first: bool, out: &mut Vec<Instruction>) -> Result<(), String> {
        let class = match cells.first() {
            Some(Source::Int(code)) => class_of_code(*code),
            _ => None,
        };
        let mut given = vec![Source::Int(0); to.count];
        // The word behind the message only says what fields there are.
        for (at, cell) in cells.iter().enumerate().filter(|(at, _)| *at != FIRST_FIELD - 1) {
            let word = match at.checked_sub(FIRST_FIELD) {
                None => Some(at),
                Some(field) => class.and_then(|class| self.widths.error_field(class, field)),
            };
            let word = word.ok_or("E_NOMINAL_ATTOASSEMBLY_ERROR: an error with a field of no class")?;
            let found = self.content(cell)?;
            given[word] = if at_hand(cell) {
                found
            } else {
                // The next one may fail or read what this changes.
                let kept = self.fresh(Ty::Int);
                out.push(Instruction::Let(kept, found));
                Source::Local(kept)
            };
        }
        out.extend(to.all().zip(given).map(|(to, word)| store(first, to, word)));
        Ok(())
    }

    /// The words of an error that the language makes. None if nobody looks into it.
    fn made(&self, code: i64, message: &str) -> Vec<Source> {
        if self.module.errors {
            vec![Source::Int(code), Source::Text(message.into())]
        } else {
            vec![]
        }
    }

    /// Stores a `Result` in this case. What is missing of the content is 0.
    fn ending(&self, to: Words, case: i64, own: Words, content: Vec<Source>, first: bool) -> Vec<Instruction> {
        let mut words = vec![Source::Int(0); to.count];
        words[0] = Source::Int(case);
        for (word, value) in own.all().zip(content) {
            words[word - to.first] = value;
        }
        to.all().zip(words).map(|(to, word)| store(first, to, word)).collect()
    }

    /// Stores what `trap!` makes of an `Option` or a `Result`, which is there.
    fn joined(&self, to: Words, inner: Words, layers: TrapLayers, first: bool) -> Vec<Instruction> {
        let content = |case| self.case(inner, layers.inner, case).all().map(Source::Local).collect();
        let error = if layers.option {
            self.made(ABSENT, "value is None")
        } else {
            content(0)
        };
        let good = self.ending(to, 1, self.case(to, layers.target, 1), content(1), first);
        let bad = self.ending(to, 0, self.case(to, layers.target, 0), error, first);
        vec![Instruction::If(is_case(inner, 1, Binary::Eq), good, bad)]
    }

    /// The answer of `trap!`, if the operand does not throw, and the error if it does.
    fn trap(
        &mut self,
        to: Words,
        operand: &Source,
        (schema, form): (i64, Trapped),
        first: bool,
        out: &mut Vec<Instruction>,
    ) -> Result<(), String> {
        // What is thrown must not leave half a value, so the words are only stored when all are known.
        let found = self.words(to.count);
        let mut body = Vec::new();
        match form {
            Trapped::Value => {
                self.assign_content(self.case(found, schema, 1), operand, false, &mut body)?;
                body.push(Instruction::Set(found.first, Source::Int(1)));
            }
            Trapped::Joined(layers) if layers.option && self.module.errors => {
                let inner = self.held(operand, &mut body)?;
                body.extend(self.joined(found, inner, layers, false));
            }
            // They have the same words, and an error that nobody looks into is as good as nothing at all.
            Trapped::Result | Trapped::Joined(_) => self.assign(found, operand, false, &mut body)?,
        }
        let mut failed: Vec<_> = found.all().rev().map(|word| Instruction::Set(word, Source::Int(0))).collect();
        if self.module.errors {
            let words = self.case(found, schema, 0).all().enumerate();
            failed.extend(words.map(|(at, word)| Instruction::Set(word, part(THROWN, at, Source::Int(0)))));
        }
        let error = self.fresh(Ty::Error);
        out.push(Instruction::Try(body, error, failed));
        out.extend(to.all().zip(found.all()).map(|(to, from)| store(first, to, Source::Local(from))));
        Ok(())
    }

    /// One word of what `Some`, `Ok`, `Err` or an enum holds.
    fn content(&mut self, value: &Source) -> Result<Source, String> {
        if matches!(value, Source::Local(index) if self.is_silent(self.types[*index])) {
            return Ok(Source::Int(0));
        }
        let value = self.value(value)?;
        Ok(if matches!(value, Source::Int(_)) {
            value
        } else {
            part(CONTENT, 0, value)
        })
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
    fn opened(&mut self, schema: i64, sum: &Source, case: i64, out: &mut Vec<Instruction>) -> Result<Words, String> {
        let held = self.held(sum, out)?;
        if !matches!(sum, Source::Local(index) if self.known.contains(&(*index, case))) {
            let fault = if schema < RESULT_SCHEMAS {
                Fault::UnwrapOption
            } else {
                Fault::UnwrapResult
            };
            let wrong = vec![Instruction::Throw(Source::Int(fault as i64))];
            out.push(Instruction::If(is_case(held, case, Binary::Ne), wrong, vec![]));
        }
        Ok(self.case(held, schema, case))
    }

    /// The words of the content, or of the other value.
    fn opened_or(&mut self, schema: i64, sum: &Source, other: &Source, out: &mut Vec<Instruction>) -> Result<Vec<Source>, String> {
        // Kept apart from the local, which the other value may change.
        let held = self.words(self.width(sum));
        self.assign(held, sum, true, out)?;
        let content = self.case(held, schema, 1);
        if at_hand(other) {
            // Nobody sees whether it was found, so it takes the place of what is missing.
            let mut missing = Vec::new();
            self.assign_content(content, other, false, &mut missing)?;
            out.push(Instruction::If(is_case(held, 1, Binary::Ne), missing, vec![]));
            return Ok(content.all().map(Source::Local).collect());
        }
        let fallback = self.words(content.count);
        self.assign_content(fallback, other, true, out)?;
        let choose = |(word, other)| {
            Source::Choose(
                Box::new(is_case(held, 1, Binary::Eq)),
                Box::new(Source::Local(word)),
                Box::new(Source::Local(other)),
            )
        };
        Ok(content.all().zip(fallback.all()).map(choose).collect())
    }

    fn values(&mut self, values: &[Source]) -> Result<Vec<Source>, String> {
        values.iter().map(|value| self.value(value)).collect()
    }

    fn boxed(&mut self, value: &Source) -> Result<Box<Source>, String> {
        Ok(Box::new(self.value(value)?))
    }

    /// An int, a bool, a string, or nothing at all.
    fn value(&mut self, value: &Source) -> Result<Source, String> {
        if let Some(word) = self.in_message(value) {
            return Ok(part(CONTENT_OF, 0, word_of_message(word)));
        }
        Ok(match value {
            Source::Local(index) if self.widths.of(self.types[*index]) > 1 => {
                return unsupported("an object, enum, Option or Result here");
            }
            Source::Local(index) | Source::Viewed(index) => Source::Local(self.places[*index]),
            Source::ArrayNew(values) => self.new_array(values)?,
            Source::ArrayView(array) => self.value(array)?,
            Source::ArraySize(all) => array(Access::Count, self.element_words(all)?, self.seen(all)?),
            Source::ArrayGet(all, index) => {
                let found = element(self.seen(all)?, self.value(index)?);
                let address = array(Access::At, self.element_words(all)?, found);
                part(CONTENT_OF, 0, array(Access::Load, 0, address))
            }
            Source::ArraySet(all, index, value, _) | Source::FlatArraySet(_, all, index, value) => self.set_element(all, index, value)?,
            Source::ArrayAdd(all, value, _) | Source::FlatArrayAdd(_, all, value) => self.add_element(all, value)?,
            Source::Unary(op, operand) => Source::Unary(*op, self.boxed(operand)?),
            Source::Binary(op, left, right) => Source::Binary(*op, self.boxed(left)?, self.boxed(right)?),
            Source::Choose(condition, yes, no) => {
                let found = self.boxed(condition)?;
                let yes = self.knowing(condition, true, |parts| parts.boxed(yes))?;
                let no = self.knowing(condition, false, |parts| parts.boxed(no))?;
                Source::Choose(found, yes, no)
            }
            Source::New(class, mask, fields) => Source::New(*class, *mask, self.values(fields)?),
            Source::Product(ERROR_SCHEMA, _) if !self.module.errors => {
                if !crate::function::plain_error(value) {
                    return self.module.met.errors();
                }
                Source::Int(0)
            }
            Source::Field(class, ..) if class_schema(*class) == ERROR_SCHEMA && !self.module.errors => return self.module.met.errors(),
            Source::Field(class, at, object) | Source::TextField(class, at, object) if self.widths.of_schema(class_schema(*class)) > 1 => {
                let (mut code, field) = (Vec::new(), self.field(*class, *at, object)?);
                let held = self.held(object, &mut code)?.part(field);
                after(code, part(CONTENT_OF, 0, Source::Local(held.first)))
            }
            Source::Field(class, field, object) | Source::TextField(class, field, object) => {
                Source::Field(*class, *field, self.boxed(object)?)
            }
            Source::TextLength(text) => Source::TextLength(self.boxed(text)?),
            Source::TextCodepoints(text) => Source::TextCodepoints(self.boxed(text)?),
            Source::TextSplit(text, part) => Source::TextSplit(self.boxed(text)?, self.boxed(part)?),
            Source::ToText(ty, operand) => Source::ToText(*ty, self.boxed(operand)?),
            Source::StartsWith(text, start) => Source::StartsWith(self.boxed(text)?, self.boxed(start)?),
            Source::TextContains(text, other) => Source::TextContains(self.boxed(text)?, self.boxed(other)?),
            Source::Replace(text, old, new) => Source::Replace(self.boxed(text)?, self.boxed(old)?, self.boxed(new)?),
            Source::Cli(op @ CliOp::MailSend(actor, ..), operands) => {
                let [target, message] = operands.as_slice() else {
                    return Err("E_NOMINAL_ATTOASSEMBLY_SEND".into());
                };
                let mut all = vec![self.value(target)?];
                all.extend(self.sent(std::slice::from_ref(message), &self.module.mail_message(*actor)?)?);
                Source::Cli(*op, all)
            }
            Source::Cli(op @ CliOp::MailSpawn(actor, ..), operands) => {
                let start = self.module.mail_start(*actor)?.unwrap_or_default();
                Source::Cli(*op, self.sent(operands, &start)?)
            }
            Source::Cli(op @ (CliOp::ActorStageReply(_) | CliOp::ActorStageReplyV2(_)), operands) => {
                let [mail, given] = operands.as_slice() else {
                    return Err("E_NOMINAL_ATTOASSEMBLY_REPLY".into());
                };
                let mut all = vec![mail.clone()];
                all.extend(self.sent(std::slice::from_ref(given), &self.module.reply)?);
                Source::Cli(*op, all)
            }
            Source::Cli(op @ (CliOp::ActorStateSet(field, _) | CliOp::ActorScalarStateSet(field)), operands) => {
                let [value] = operands.as_slice() else {
                    return Err("E_NOMINAL_ATTOASSEMBLY_STATE".into());
                };
                self.set_state(*op, *field, value)?
            }
            Source::Cli(CliOp::ActorStateGet(_, _, taken), _) if self.state_array(value).is_some() => {
                if *taken {
                    return unsupported("an array that leaves the state");
                }
                let array = self.state_array(value).expect("an array");
                Source::Cli(CliOp::MailStateArray(array, 1), vec![])
            }
            Source::Cli(op, operands) => Source::Cli(*op, self.values(operands)?),
            Source::Call(function, arguments) => {
                let slots: Vec<usize> = (0..arguments.len()).collect();
                Source::Call(*function, self.arguments(*function, arguments, &slots)?)
            }
            Source::CallOrdered(function, arguments, slots) => {
                let callee = &self.module.program.functions[*function];
                let mut placed = Vec::new();
                for slot in slots {
                    let first: usize = callee.local_types[..*slot].iter().map(|ty| self.widths.of(*ty)).sum();
                    placed.extend(first..first + self.widths.of(callee.local_types[*slot]));
                }
                Source::CallOrdered(*function, self.arguments(*function, arguments, slots)?, placed)
            }
            Source::Block(code, result) => Source::Block(self.code(code, false)?, self.boxed(result)?),
            Source::StateGuard(code, result) => Source::StateGuard(self.code(code, false)?, self.boxed(result)?),
            Source::ActorInline(code, result) => Source::ActorInline(self.code(code, false)?, self.boxed(result)?),
            Source::SumTest(_, case, sum) => {
                let mut code = Vec::new();
                let held = self.held(sum, &mut code)?;
                Source::Block(code, Box::new(is_case(held, *case, Binary::Eq)))
            }
            Source::SumUnwrap(schema, case, sum) => {
                let mut code = Vec::new();
                let held = self.opened(*schema, sum, *case, &mut code)?;
                Source::Block(code, Box::new(part(CONTENT_OF, 0, Source::Local(held.first))))
            }
            Source::SumUnwrapOr(schema, sum, other) => {
                let mut code = Vec::new();
                let mut found = self.opened_or(*schema, sum, other, &mut code)?;
                Source::Block(code, Box::new(part(CONTENT_OF, 0, found.remove(0))))
            }
            Source::ProductIndex(schema, _, record, at) if self.widths.of_schema(*schema) > 1 => {
                let Source::Int(at) = at.as_ref() else {
                    return unsupported("this field of an enum");
                };
                let mut code = Vec::new();
                let held = self.held(record, &mut code)?.part(self.widths.part(*schema, *at as usize));
                after(code, part(CONTENT_OF, 0, Source::Local(held.first)))
            }
            other => other.clone(),
        })
    }

    /// An argument for each word, the first of which brings the statements. `slots` are the parameters they are for.
    fn arguments(&mut self, function: usize, arguments: &[Source], slots: &[usize]) -> Result<Vec<Source>, String> {
        let types = &self.module.program.functions[function].local_types;
        let mut out = Vec::new();
        for (argument, slot) in arguments.iter().zip(slots) {
            let words = self.widths.words(types[*slot]);
            // A function that goes round again would lose the actor if it starts another one at the same place.
            if Some(function) == self.callee.plain() && refers(&words) && !matches!(argument, Source::Local(index) if index == slot) {
                return unsupported("a variable reference to an actor");
            }
            if words.len() == 1 {
                out.push(self.value(argument)?);
                continue;
            }
            let mut code = Vec::new();
            let held = self.held(argument, &mut code)?;
            out.push(Source::Block(code, Box::new(Source::Local(held.first))));
            out.extend(held.all().take(words.len()).skip(1).map(Source::Local));
        }
        Ok(out)
    }

    /// The words of values that leave the actor: an i64 for each, or the slot of a reference.
    fn sent(&mut self, values: &[Source], mail: &Mail) -> Result<Vec<Source>, String> {
        let (mut out, mut last) = (Vec::new(), Vec::new());
        for (value, count) in values.iter().zip(&mail.values) {
            let first = out.len();
            let words = &mail.words[first..first + count];
            let reference = |word: &Ty| matches!(word, Ty::ActorRef(_));
            if let [word] = words {
                out.push(if reference(word) {
                    self.value(value)?
                } else {
                    self.content(value)?
                });
                continue;
            }
            let mut code = Vec::new();
            let held = self.held(value, &mut code)?;
            let local = |word: usize| Source::Local(held.first + word - first);
            for (word, when) in mail.mixed.iter().filter(|(word, _)| (first..first + count).contains(word)) {
                let test = |(word, case): &(usize, i64)| equal(local(*word), *case);
                let all = when
                    .iter()
                    .filter_map(|when| when.iter().map(test).reduce(|one, other| both(Binary::And, one, other)));
                let holds = all
                    .reduce(|one, other| both(Binary::Or, one, other))
                    .expect("when it is a reference");
                // The number, and the slot. One of them is 0.
                for (yes, no) in [(Source::Int(0), local(*word)), (local(*word), Source::Int(0))] {
                    let kept = self.fresh(Ty::Int);
                    let choice = Source::Choose(Box::new(holds.clone()), Box::new(yes), Box::new(no));
                    code.push(Instruction::Let(kept, choice));
                    last.push((*word, kept));
                }
            }
            for (at, word) in words.iter().enumerate() {
                let number = last.iter().find(|(mixed, _)| *mixed == first + at);
                let found = number.map_or_else(|| local(first + at), |(_, kept)| Source::Local(*kept));
                let found = if reference(word) { part(CONTENT_OF, 0, found) } else { found };
                out.push(after(std::mem::take(&mut code), found));
            }
        }
        let slots = last.chunks(2).map(|kept| part(CONTENT_OF, 0, Source::Local(kept[1].1)));
        out.extend(slots);
        Ok(out)
    }
}

/// This word of the element that begins at the address in the local.
fn loaded(address: usize, word: usize) -> Source {
    array(Access::Load, word, Source::Local(address))
}

/// Whether an array can have such a word in its elements.
pub(crate) fn kept(word: Ty) -> bool {
    matches!(word, Ty::Int | Ty::Bool | Ty::Enum(_) | Ty::Text)
}

/// What an array cannot hold, if this is an array with such a thing at any depth. A class can have an array of itself.
fn not_held(widths: &Widths, array: Ty, known: &mut Vec<Ty>) -> Option<Ty> {
    if known.contains(&array) {
        return None;
    }
    known.push(array);
    let mut words = widths.element(array)?.iter();
    words.find_map(|word| match word {
        Ty::Array(_) => not_held(widths, *word, known),
        word => (!kept(*word)).then_some(*word),
    })
}

/// Whether the value is there without any work.
fn at_hand(value: &Source) -> bool {
    match value {
        Source::Int(_) | Source::Local(_) | Source::Text(_) => true,
        Source::Sum(_, _, content) => content.as_deref().is_none_or(at_hand),
        Source::Product(_, cells) => cells.iter().all(at_hand),
        _ => false,
    }
}

/// The value, behind the statements that it needs.
fn after(code: Vec<Instruction>, value: Source) -> Source {
    if code.is_empty() {
        value
    } else {
        Source::Block(code, Box::new(value))
    }
}

fn is_case(held: Words, case: i64, op: Binary) -> Source {
    both(op, Source::Local(held.first), Source::Int(case))
}

fn equal(value: Source, number: i64) -> Source {
    both(Binary::Eq, value, Source::Int(number))
}

fn both(op: Binary, one: Source, other: Source) -> Source {
    Source::Binary(op, Box::new(one), Box::new(other))
}
