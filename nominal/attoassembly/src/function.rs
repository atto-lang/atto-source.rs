//! Writes one function.
//!
//! AttoAssembly allows a conditional or a loop only while the stack is empty. So a value that needs one is written in
//! two parts: statements that come first, and instructions that push the value. An operand that stands before such a
//! value is kept in a local, so that everything still happens in the order of the source.
//!
//! There is no instruction that returns. A return in the last place just leaves the value. For any other the whole body
//! becomes a loop that runs once, and a return leaves it. A function that calls itself last goes round again.
use crate::code::*;
use crate::copies;
use crate::routines::Routine;
use crate::sums::{self, Access, Fault, Part};
use crate::{Compiled, MAX_BLOCKS, MAX_LOCALS, Mail, Module, elements, in_tail, limit, unsupported};
use atto_nominal_source::{Binary, CliOp, Function, Instruction, LoopScratch, Ty, Unary, Value as Source};
use std::collections::{BTreeMap, BTreeSet};

mod arrays;
mod text;

use text::Round;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Callee {
    /// The receiver of an actor that replies.
    Receive(usize),
    /// The receiver of a general actor, which is a task.
    Hook(usize),
    /// The task that starts a general actor.
    Start(usize),
    /// The function that starts an actor that replies.
    Begin(usize),
    Plain(usize),
    /// The same function, for a caller that catches what it throws: it returns and says so.
    Caught(usize),
    /// The remainder that is never negative.
    Modulo,
    /// Whether a product does not fit.
    LargeProduct,
    /// What strings need.
    Text(Routine),
}

impl Callee {
    pub fn plain(self) -> Option<usize> {
        match self {
            Callee::Plain(index) | Callee::Caught(index) => Some(index),
            _ => None,
        }
    }
}

/// Why a function could not be written.
enum Stop {
    Refused(String),
    /// It returns from the middle, so its body has to be a loop.
    Wrap,
}

impl From<String> for Stop {
    fn from(error: String) -> Self {
        Stop::Refused(error)
    }
}

type Step<T> = Result<T, Stop>;

fn refuse<T>(what: &str) -> Step<T> {
    Ok(unsupported(what)?)
}

/// Parts of the mail that a general actor's receiver gets as its first locals, behind the message.
const SEQUENCE: usize = 0;
const ORDINAL: usize = 1;

impl Module<'_> {
    /// Writes a function, unless that is done already, and gives its number.
    pub(crate) fn function(&mut self, callee: Callee) -> Result<usize, String> {
        if let Some(index) = self.known.get(&callee) {
            return Ok(*index);
        }
        let (program, message) = (self.program, self.message.clone());
        let compiled = match callee {
            Callee::Modulo => modulo(),
            Callee::LargeProduct => large_product(),
            Callee::Text(routine) => {
                let inner = routine.calls().map(|inner| self.function(Callee::Text(inner))).transpose()?;
                routine.write(inner.map(|inner| (inner, self.functions[inner].steps())))
            }
            Callee::Receive(index) | Callee::Begin(index) => self.write(&program.functions[index], callee, &message)?,
            Callee::Hook(task) | Callee::Start(task) => self.write(&program.tasks[task].function, callee, &message)?,
            Callee::Plain(index) | Callee::Caught(index) => {
                let function = &program.functions[index];
                if function.suspends {
                    return unsupported("a suspending function");
                }
                if self.open.contains(&index) {
                    return unsupported("recursion, other than a function that returns a call of itself");
                }
                self.open.push(index);
                let compiled = self.write(function, callee, &Mail::default());
                self.open.pop();
                compiled?
            }
        };
        // What never throws is the same for every caller.
        if let (Callee::Caught(index), false) = (callee, compiled.throws) {
            self.known.entry(Callee::Plain(index)).or_insert(self.functions.len());
        }
        self.functions.push(compiled);
        self.known.insert(callee, self.functions.len() - 1);
        Ok(self.functions.len() - 1)
    }

    /// Writes the step that starts an actor. Nothing calls it, so it is not one of the functions yet.
    pub(crate) fn start_step(&mut self, callee: Callee, arguments: &Mail) -> Result<Compiled, String> {
        let program = self.program;
        let function = match callee {
            Callee::Start(task) => &program.tasks[task].function,
            Callee::Begin(index) => &program.functions[index],
            _ => return Err("E_NOMINAL_ATTOASSEMBLY_START".into()),
        };
        self.write(function, callee, arguments)
    }

    /// `inputs` are the words that the function finds in the message.
    fn write(&mut self, function: &Function, callee: Callee, inputs: &Mail) -> Result<Compiled, String> {
        let mut function = sums::apart(self, function, callee)?;
        copies::share(&mut function);
        // `on_start` runs at every start, and `init(...)` only at the first.
        if matches!(callee, Callee::Begin(_)) && !self.starts_again {
            let restarted = Source::Cli(CliOp::MailRestarted, vec![]);
            function.body = vec![Instruction::If(restarted, vec![], function.body)];
        }
        for wrapped in [false, true] {
            let slots = self.slots;
            match Writer::new(self, &function, callee, inputs, wrapped).and_then(Writer::finish) {
                Ok(compiled) => return Ok(compiled),
                Err(Stop::Refused(error)) => return Err(error),
                Err(Stop::Wrap) => self.slots = slots,
            }
        }
        Err("E_NOMINAL_ATTOASSEMBLY_RETURN".into())
    }
}

/// `a - a / b * b`, plus the size of `b` if that is negative. The size of the least int is no int, hence two cases.
fn modulo() -> Compiled {
    let mut code = Code::default();
    code.get(0);
    code.get(1);
    code.op(REM64);
    code.set(2);
    let negative = |code: &mut Code, local| {
        code.get(local);
        code.constant(Type::I64, 0);
        code.op(LT64);
        code.begin_if();
    };
    negative(&mut code, 2);
    negative(&mut code, 1);
    for op in [SUB64, ADD64] {
        code.get(2);
        code.get(1);
        code.op(op);
        code.set(2);
        if op == SUB64 { code.begin_else() } else { code.end() }
    }
    code.begin_else();
    code.end();
    code.get(2);
    Compiled {
        parameters: vec![Type::I64; 2],
        locals: vec![Type::I64],
        results: vec![Type::I64],
        code,
        height: 2,
        host: false,
        throws: false,
        takes: false,
        text_state: false,
        changes: Vec::new(),
    }
}

/// Compares `x` with the limits divided by `y`. Dividing by -1 needs a case of its own, and 0 has none.
fn large_product() -> Compiled {
    let mut code = Code::default();
    let compare = |code: &mut Code, value: i64, op| {
        code.get(1);
        code.constant(Type::I64, value);
        code.op(op);
        code.begin_if();
    };
    // Whether `x` is past the least int divided by `y`, or past the greatest.
    let outside = |code: &mut Code, least, greatest| {
        for (limit, op) in [(i64::MIN, least), (i64::MAX, greatest)] {
            code.get(0);
            code.constant(Type::I64, limit);
            code.get(1);
            code.op(DIV64);
            code.op(op);
        }
        code.op(OR);
        code.set(2);
    };
    compare(&mut code, 0, GT64);
    outside(&mut code, LT64, GT64);
    code.begin_else();
    compare(&mut code, -1, LT64);
    outside(&mut code, GT64, LT64);
    code.begin_else();
    compare(&mut code, -1, EQ64);
    code.get(0);
    code.constant(Type::I64, i64::MIN);
    code.op(EQ64);
    code.set(2);
    code.begin_else();
    (0..3).for_each(|_| code.end());
    code.get(2);
    Compiled {
        parameters: vec![Type::I64; 2],
        locals: vec![Type::I32],
        results: vec![Type::I32],
        code,
        height: 4,
        host: false,
        throws: false,
        takes: false,
        text_state: false,
        changes: Vec::new(),
    }
}

/// Calls this for every value in the code.
fn values(code: &[Instruction], look: &mut dyn FnMut(&Source)) {
    walk(code, &mut |_| {}, look);
}

/// Calls these for every instruction and every value in the code, also for the code in values.
pub(crate) fn walk(code: &[Instruction], each: &mut dyn FnMut(&Instruction), look: &mut dyn FnMut(&Source)) {
    for instruction in code {
        each(instruction);
        let (own, inside): (Option<&Source>, Vec<&[Instruction]>) = match instruction {
            Instruction::Let(_, value) | Instruction::Set(_, value) => (Some(value), vec![]),
            Instruction::Return(Some(value)) | Instruction::Eval(value) | Instruction::Throw(value) => (Some(value), vec![]),
            Instruction::If(condition, yes, no) => (Some(condition), vec![yes, no]),
            Instruction::For(init, condition, step, body, _) => (Some(condition), vec![init, step, body]),
            Instruction::ForEach(_, _, _, array, body) => (Some(array), vec![body]),
            Instruction::Loop(body, _) => (None, vec![body]),
            Instruction::Try(body, _, other) | Instruction::Protect(body, _, _, other, _) => (None, vec![body, other]),
            _ => (None, vec![]),
        };
        if let Some(value) = own {
            walk_value(value, each, look);
        }
        inside.into_iter().for_each(|code| walk(code, each, look));
    }
}

fn walk_value(value: &Source, each: &mut dyn FnMut(&Instruction), look: &mut dyn FnMut(&Source)) {
    look(value);
    if let Source::Block(code, _) | Source::StateGuard(code, _) | Source::ActorInline(code, _) = value {
        walk(code, each, look);
    }
    parts(value).into_iter().for_each(|part| walk_value(part, each, look));
}

/// How a local of the source is used.
#[derive(Clone, Copy, Default)]
pub(crate) struct Uses {
    /// Every place that names it.
    all: usize,
    pub(crate) lets: usize,
    pub(crate) sets: usize,
}

pub(crate) fn uses(code: &[Instruction], out: &mut BTreeMap<usize, Uses>) {
    for instruction in code {
        instruction_uses(instruction, out);
    }
}

fn instruction_uses(instruction: &Instruction, out: &mut BTreeMap<usize, Uses>) {
    match instruction {
        Instruction::Let(index, value) | Instruction::Set(index, value) => {
            let uses = out.entry(*index).or_default();
            uses.all += 1;
            if matches!(instruction, Instruction::Let(..)) {
                uses.lets += 1
            } else {
                uses.sets += 1
            }
            value_uses(value, out);
        }
        Instruction::If(condition, yes, no) => {
            value_uses(condition, out);
            uses(yes, out);
            uses(no, out);
        }
        Instruction::For(init, condition, step, body, _) => {
            value_uses(condition, out);
            [init, step, body].into_iter().for_each(|code| uses(code, out));
        }
        Instruction::Loop(body, _) => uses(body, out),
        Instruction::ForEach(_, _, _, array, body) => {
            value_uses(array, out);
            uses(body, out);
        }
        Instruction::Try(body, _, catch) => [body, catch].into_iter().for_each(|code| uses(code, out)),
        Instruction::Protect(body, _, _, cleanup, _) => [body, cleanup].into_iter().for_each(|code| uses(code, out)),
        Instruction::Return(Some(value)) | Instruction::Eval(value) | Instruction::Throw(value) => value_uses(value, out),
        _ => {}
    }
}

fn value_uses(value: &Source, out: &mut BTreeMap<usize, Uses>) {
    if let Source::Local(index) = value {
        out.entry(*index).or_default().all += 1;
    }
    if let Source::Block(code, _) | Source::StateGuard(code, _) | Source::ActorInline(code, _) = value {
        uses(code, out);
    }
    parts(value).into_iter().for_each(|part| value_uses(part, out));
}

/// The values directly inside a value. Empty for everything that is refused anyway.
pub(crate) fn parts(value: &Source) -> Vec<&Source> {
    if let Some(part) = Part::of(value) {
        return part.inside().into_iter().collect();
    }
    match value {
        Source::Unary(_, operand) | Source::Field(_, _, operand) | Source::TextField(_, _, operand) => vec![operand],
        Source::TextLength(operand) | Source::ToText(_, operand) => vec![operand],
        Source::TextCodepoints(operand) | Source::TextFromCodepoints(_, operand) => vec![operand],
        Source::TextSplit(left, right) => vec![left, right],
        Source::Binary(_, left, right) | Source::StartsWith(left, right) | Source::TextContains(left, right) => vec![left, right],
        Source::Choose(one, two, three) | Source::Replace(one, two, three) => vec![one, two, three],
        Source::New(_, _, values) | Source::Call(_, values) | Source::CallOrdered(_, values, _) | Source::Cli(_, values) => {
            values.iter().collect()
        }
        Source::ArrayNew(values) => values.iter().collect(),
        Source::ArrayView(array) | Source::ArraySize(array) | Source::ArrayPop(_, array) => vec![array],
        Source::ArrayGet(array, other) | Source::ArrayGetCopy(_, array, other) => vec![array, other],
        Source::ArrayAdd(array, other, _) | Source::FlatArrayAdd(_, array, other) => vec![array, other],
        Source::ArraySet(array, index, value, _) | Source::FlatArraySet(_, array, index, value) => vec![array, index, value],
        Source::Block(_, result) | Source::StateGuard(_, result) | Source::ActorInline(_, result) => vec![result],
        _ => vec![],
    }
}

/// Whether the value cannot fail, change anything or run for long, so that it may be found even if nobody asks.
fn simple(value: &Source) -> bool {
    let itself = match value {
        Source::Int(_) | Source::Local(_) | Source::Field(..) | Source::New(..) => true,
        Source::Unary(op, _) => *op == Unary::Not,
        Source::Binary(op, _, _) => {
            use Binary::*;
            matches!(op, Eq | Ne | Lt | Le | Gt | Ge | And | Or | BitAnd | BitOr | BitXor)
        }
        Source::Cli(op, _) => matches!(op, CliOp::ActorStateGet(..) | CliOp::MailStateGet(_)),
        _ => match Part::of(value) {
            Some(Part::Return(..) | Part::Throw(..)) | None => false,
            Some(Part::Array(access, ..)) => matches!(access, Access::Count | Access::Load),
            Some(_) => true,
        },
    };
    itself && parts(value).into_iter().all(simple)
}

/// Whether all of an error is known in advance, so that making it can neither fail nor take long.
pub(crate) fn plain_error(value: &Source) -> bool {
    match value {
        Source::Text(_) | Source::Int(_) | Source::Local(_) => true,
        Source::Product(_, parts) => parts.iter().all(plain_error),
        _ => false,
    }
}

/// Whether nothing after the statement in the same list ever runs.
fn leaves(instruction: &Instruction) -> bool {
    match instruction {
        Instruction::Return(_) | Instruction::Throw(_) | Instruction::Raise(_) | Instruction::Panic(_) => true,
        Instruction::Break | Instruction::Continue => true,
        Instruction::If(_, yes, no) => yes.iter().any(leaves) && no.iter().any(leaves),
        Instruction::Protect(body, _, _, cleanup, _) => body.iter().chain(cleanup).any(leaves),
        Instruction::Try(body, _, catch) => body.iter().any(leaves) && catch.iter().any(leaves),
        _ => false,
    }
}

/// Whether a `continue` in the code belongs to the loop around it.
fn continues(code: &[Instruction]) -> bool {
    code.iter().any(|instruction| match instruction {
        Instruction::Continue => true,
        Instruction::If(_, yes, no) | Instruction::Try(yes, _, no) => continues(yes) || continues(no),
        Instruction::Protect(body, _, _, cleanup, _) => continues(body) || continues(cleanup),
        _ => false,
    })
}

/// Whether the code catches anything, in a value too.
fn tries(code: &[Instruction]) -> bool {
    let mut found = false;
    values(code, &mut |value| {
        if let Source::Block(code, _) | Source::StateGuard(code, _) | Source::ActorInline(code, _) = value {
            found |= tries(code);
        }
    });
    found
        || code.iter().any(|instruction| match instruction {
            Instruction::Try(..) => true,
            Instruction::If(_, one, other) | Instruction::Protect(one, _, _, other, _) => tries(one) || tries(other),
            Instruction::For(_, _, _, body, _) | Instruction::Loop(body, _) => tries(body),
            _ => false,
        })
}

/// Whether the code can go on somewhere else than after its end. `inside` says that it is in a loop of its own.
fn jumps(code: &[Instruction], inside: bool) -> bool {
    code.iter().any(|instruction| match instruction {
        Instruction::Return(_) => true,
        Instruction::Break | Instruction::Continue => !inside,
        Instruction::If(_, yes, no) | Instruction::Try(yes, _, no) => jumps(yes, inside) || jumps(no, inside),
        Instruction::For(_, _, _, body, _) | Instruction::Loop(body, _) => jumps(body, true),
        Instruction::Protect(body, _, _, cleanup, _) => jumps(body, inside) || jumps(cleanup, inside),
        _ => false,
    })
}

/// A loop of the module that surrounds the code being written.
#[derive(Default)]
struct Loop {
    breaks: usize,
    /// Loops outside this one that code inside it goes on to leave.
    further: BTreeSet<usize>,
}

/// A loop of the source: which loop of the module a `break` leaves, and which one a `continue` does.
struct Targets {
    end: usize,
    next: usize,
}

/// Statements with a cleanup, while they are being written.
struct Protected {
    /// The loop of the module around them. To leave it is to go to the cleanup.
    around: usize,
    /// Holds the loop to leave after the cleanup, or 0.
    pending: usize,
    /// Those loops.
    targets: BTreeSet<usize>,
}

/// What becomes of an error that is thrown.
#[derive(Clone, Copy, PartialEq)]
enum Handler {
    /// A `catch`, behind this loop of the module.
    Catch(usize),
    /// It leaves a `defer`, and nothing catches that.
    Cleanup,
    /// It leaves a `finally`, and goes on to the handler around it. But if this local of the
    /// module says that another error is going there already, nothing catches it.
    Finally(usize),
}

struct Writer<'a, 'p> {
    module: &'a mut Module<'p>,
    function: &'a Function,
    callee: Callee,
    wrapped: bool,
    /// What the message has, or what the actor was started with.
    inputs: &'a Mail,
    /// The slot for each word of it that is a reference.
    slots: BTreeMap<usize, Value>,
    /// Holds each word that is either a reference or a number.
    mixed: BTreeMap<usize, usize>,
    /// Holds the reply that `respond_with` gives, if that is how the actor replies.
    reply: Vec<usize>,
    /// Holds all words but the last of what the last call returned, until they are stored.
    returned: Vec<usize>,
    code: Code,
    /// The locals of the module, parameters first, and the ones not in use.
    locals: Vec<Type>,
    free: Vec<usize>,
    uses: BTreeMap<usize, Uses>,
    homes: BTreeMap<usize, usize>,
    /// Locals of the source that are never stored, because their value can be written again anywhere.
    known: BTreeMap<usize, Value>,
    loops: Vec<Loop>,
    targets: Vec<Targets>,
    protected: Vec<Protected>,
    handlers: Vec<Handler>,
    /// Says that the function throws, if it can.
    threw: Option<usize>,
    /// Hold the words of the error that is on its way to a `catch`, if the actor looks into errors.
    thrown: Vec<usize>,
    /// All words but the last of the enum, `Option` or `Result` that the function returns.
    words: BTreeMap<usize, usize>,
    blocks: usize,
    /// Says which loop to leave next, when that is not the innermost one.
    exit: Option<usize>,
    result: Option<usize>,
    last: Option<Value>,
    height: usize,
    host: bool,
    /// Whether it took memory so far, and whether it had to do with strings in the state.
    takes: bool,
    text_state: bool,
    /// Where the strings of the state begin in the memory of the turn, if this starts or ends it.
    base: Option<usize>,
    /// For a function that calls itself and goes round: what a loop has for that, and whether anything uses it.
    round: Option<(Round, bool)>,
}

impl<'a, 'p> Writer<'a, 'p> {
    fn new(module: &'a mut Module<'p>, function: &'a Function, callee: Callee, inputs: &'a Mail, wrapped: bool) -> Step<Self> {
        let mut all = BTreeMap::new();
        uses(&function.body, &mut all);
        let mut writer = Writer {
            module,
            function,
            callee,
            wrapped,
            inputs,
            slots: BTreeMap::new(),
            mixed: BTreeMap::new(),
            reply: Vec::new(),
            returned: Vec::new(),
            code: Code::default(),
            locals: Vec::new(),
            free: Vec::new(),
            uses: all,
            homes: BTreeMap::new(),
            known: BTreeMap::new(),
            loops: Vec::new(),
            targets: Vec::new(),
            protected: Vec::new(),
            handlers: Vec::new(),
            threw: None,
            thrown: Vec::new(),
            words: BTreeMap::new(),
            blocks: 0,
            exit: None,
            result: None,
            last: None,
            height: 1,
            host: false,
            takes: false,
            text_state: false,
            base: None,
            round: None,
        };
        match callee {
            Callee::Plain(_) | Callee::Caught(_) => {
                for index in 0..function.parameters {
                    let ty = writer.local_type(index)?;
                    writer.locals.push(ty);
                    writer.homes.insert(index, index);
                }
            }
            Callee::Hook(_) => {
                let behind = inputs.words.len();
                // There is one message type.
                writer.known.insert(behind + ORDINAL, Value::constant(Type::I64, 0));
                if writer.uses.contains_key(&(behind + SEQUENCE)) {
                    return refuse("mail.sequence");
                }
            }
            Callee::Start(_) | Callee::Begin(_) | Callee::Receive(_) | Callee::Modulo | Callee::LargeProduct | Callee::Text(_) => {}
        }
        Ok(writer)
    }

    fn finish(mut self) -> Step<Compiled> {
        let parameters = self.locals.len();
        if parameters > MAX_LOCALS {
            return Ok(limit("parameters of one function", parameters, MAX_LOCALS)?);
        }
        let result = self.result_type()?;
        if self.is_turn() && self.module.has_text_state() {
            self.base = Some(self.local(Type::I64)?);
        }
        self.take_inputs()?;
        let function = self.function;
        let body: Vec<&Instruction> = function.body.iter().collect();
        if self.wrapped {
            self.begin_rounds()?;
            self.begin_loop()?;
            self.statements(&body, true)?;
            self.end_loop();
        } else {
            self.statements(&body, true)?;
        }
        // All words but the last, or those of the reply that `respond_with` gave. One is missing if it never returns.
        let word = |word| (self.words.get(&word)).map_or_else(|| Value::constant(Type::I64, 0), |local| self.read(*local));
        let before = (0..self.returned_words() - 1).map(word);
        let mut results: Vec<Value> = before.chain(self.reply.iter().map(|local| self.read(*local))).collect();
        if let Some(result) = result {
            let last = match (self.last.take(), self.result) {
                (Some(last), _) => last,
                (None, Some(local)) => self.read(local),
                // It never comes this far.
                (None, None) => Value::constant(result, 0),
            };
            results.push(if matches!(self.callee, Callee::Receive(_)) {
                widened(last)
            } else {
                last
            });
        }
        if self.is_turn() {
            results = self.end_turn(results)?;
        }
        self.end_rounds();
        if self.threw.is_some() {
            results.extend(self.thrown.iter().map(|word| self.read(*word)));
        }
        results.extend(self.threw.map(|threw| self.read(threw)));
        for (below, value) in results.iter().enumerate() {
            self.height = self.height.max(below + value.height);
            self.code.append(&value.code);
        }
        let changes = self.changes();
        let mut locals = self.locals;
        let own = locals.split_off(parameters);
        Ok(Compiled {
            parameters: locals,
            locals: own,
            results: results.iter().map(|value| value.ty).collect(),
            code: self.code,
            height: self.height,
            host: self.host,
            throws: self.threw.is_some(),
            takes: self.takes,
            text_state: self.text_state,
            changes,
        })
    }

    /// How many words the function returns.
    fn returned_words(&self) -> usize {
        let result = match self.callee {
            Callee::Receive(index) | Callee::Plain(index) | Callee::Caught(index) => self.module.program.functions[index].result,
            _ => Ty::Void,
        };
        self.module.widths.of(result)
    }

    /// What `return` gives, or for one of several words the last.
    fn result_type(&self) -> Step<Option<Type>> {
        match self.function.result {
            Ty::Void => Ok(None),
            ty => Ok(Some(self.ty(ty)?)),
        }
    }

    /// Puts the actors that the message refers to in slots, and says where the program finds its words.
    fn take_inputs(&mut self) -> Step<()> {
        for (word, _) in self.inputs.sent().enumerate().filter(|(_, reference)| *reference) {
            // It is not in `kept`, so its local stays its own.
            let slot = self.place(&mut Vec::new())?;
            self.slots.insert(word, slot.clone());
            self.host = true;
            self.emit(&slot);
            self.code.op(RECEIVE);
            self.code.bytes.push(word as u8);
        }
        for (at, (word, when)) in self.inputs.mixed.iter().enumerate() {
            let number = self.input(*word, false);
            let local = self.local(Type::I64)?;
            self.store(local, &number);
            let test = |(word, case): &(usize, i64)| {
                let both = [self.word(*word), Value::constant(Type::I64, *case)];
                Value::apply(&both, Type::I32, |code| code.op(EQ64))
            };
            let join = |op: u8| move |one: Value, other: Value| Value::apply(&[one, other], Type::I32, |code| code.op(op));
            let all = when.iter().filter_map(|when| when.iter().map(test).reduce(join(AND)));
            let reference = all.reduce(join(OR)).expect("when it is a reference");
            self.emit(&reference);
            self.enter()?;
            self.code.begin_if();
            let slot = self.slots[&(self.inputs.words.len() + at)].clone();
            self.store(local, &widened(slot));
            self.code.begin_else();
            self.code.end();
            self.blocks -= 1;
            self.mixed.insert(*word, local);
        }
        self.check_texts()?;
        match self.callee {
            // It sees them as its first locals.
            Callee::Hook(_) | Callee::Start(_) | Callee::Begin(_) => {
                for word in 0..self.inputs.words.len() {
                    let Some(uses) = self.uses.get(&word).copied() else { continue };
                    let ty = self.local_type(word)?;
                    let value = self.input(word, ty == self.input_type(word));
                    if let Some(local) = self.mixed.get(&word) {
                        self.homes.insert(word, *local);
                        continue;
                    }
                    if uses.sets == 0 {
                        self.known.insert(word, value);
                        continue;
                    }
                    let home = self.local(ty)?;
                    self.homes.insert(word, home);
                    self.store(home, &value);
                }
            }
            Callee::Receive(_) if self.function.result == Ty::Void => {
                for _ in 0..self.module.reply.words.len() {
                    let word = self.local(Type::I64)?;
                    self.reply.push(word);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn ty(&self, ty: Ty) -> Step<Type> {
        match self.module.ty(ty) {
            Some(ty) => Ok(ty),
            None => refuse(&format!("a value of type {}", type_name(ty))),
        }
    }

    fn local_type(&self, index: usize) -> Step<Type> {
        self.ty(self.function.local_types[index])
    }

    /// A local of the module that nothing uses now.
    fn local(&mut self, ty: Type) -> Step<usize> {
        if let Some(at) = self.free.iter().position(|local| self.locals[*local] == ty) {
            return Ok(self.free.swap_remove(at));
        }
        self.fresh(ty)
    }

    /// A local that held nothing before, so it is zero until it is set.
    fn fresh(&mut self, ty: Type) -> Step<usize> {
        if self.locals.len() == MAX_LOCALS {
            return Ok(limit(
                "values that one function keeps at the same time",
                MAX_LOCALS + 1,
                MAX_LOCALS,
            )?);
        }
        self.locals.push(ty);
        Ok(self.locals.len() - 1)
    }

    fn read(&self, local: usize) -> Value {
        let mut code = Code::default();
        code.get(local);
        Value::of(code, self.locals[local])
    }

    fn input_type(&self, word: usize) -> Type {
        self.module.ty(self.inputs.words[word]).unwrap_or(Type::I64)
    }

    /// A word as it came.
    fn word(&self, word: usize) -> Value {
        let mut code = Code::default();
        code.op(WORD);
        code.bytes.push(word as u8);
        Value::of(code, Type::I64)
    }

    /// A word of the message, as what it is or as an i64.
    fn input(&self, word: usize, native: bool) -> Value {
        if let Some(slot) = self.slots.get(&word) {
            return if native { slot.clone() } else { widened(slot.clone()) };
        }
        if let Some(local) = self.mixed.get(&word) {
            return self.read(*local);
        }
        let mut value = self.word(word);
        if self.input_type(word) == Type::I32 {
            // Any number but 0 is true, so that the program only ever sees 0 and 1.
            value = Value::apply(&[value, Value::constant(Type::I64, 0)], Type::I32, |code| code.op(NE64));
            value = if native { value } else { widened(value) };
        }
        value.stable = true;
        value
    }

    fn emit(&mut self, value: &Value) {
        self.height = self.height.max(value.height);
        self.code.append(&value.code);
    }

    fn store(&mut self, local: usize, value: &Value) {
        self.emit(value);
        self.code.set(local);
    }

    // Control flow.

    fn enter(&mut self) -> Step<()> {
        self.blocks += 1;
        if self.blocks > MAX_BLOCKS {
            return Ok(limit("blocks inside each other", self.blocks, MAX_BLOCKS)?);
        }
        Ok(())
    }

    fn begin_loop(&mut self) -> Step<()> {
        self.enter()?;
        self.code.begin_loop();
        self.loops.push(Loop::default());
        Ok(())
    }

    fn break_if(&mut self) {
        self.code.break_if();
        self.loops.last_mut().expect("a loop").breaks += 1;
    }

    fn end_loop(&mut self) {
        if self.loops.last().expect("a loop").breaks == 0 {
            // The format wants a way out of every loop, even where the program has none.
            self.code.constant(Type::I32, 0);
            self.break_if();
        }
        self.code.end();
        self.blocks -= 1;
        let mut further = self.loops.pop().expect("a loop").further;
        let innermost = self.loops.len();
        if further.is_empty() {
            return;
        }
        // Still on the way to a loop further out. If that is the one around this, the journey ends there.
        let exit = self.exit.expect("a local for the way out");
        self.code.get(exit);
        if further.remove(&innermost) {
            if further.is_empty() {
                self.code.constant(Type::I32, 0);
            } else {
                self.code.get(exit);
                self.code.get(exit);
                self.code.constant(Type::I32, innermost as i64);
                self.code.op(NE);
                self.code.op(MUL);
            }
            self.code.set(exit);
        }
        self.height = self.height.max(4);
        self.break_if();
        self.loops.last_mut().expect("a loop").further.append(&mut further);
    }

    /// Goes on after the loop number `target`, counted from the outside and from 1. Cleanups on the way there run first.
    fn leave(&mut self, mut target: usize) -> Step<()> {
        if let Some(protected) = self.protected.last_mut().filter(|protected| target < protected.around) {
            protected.targets.insert(target);
            let (pending, last) = (protected.pending, target);
            target = protected.around;
            self.store(pending, &Value::constant(Type::I32, last as i64));
        }
        if target != self.loops.len() {
            let exit = match self.exit {
                Some(exit) => exit,
                None => self.fresh(Type::I32)?,
            };
            self.exit = Some(exit);
            self.store(exit, &Value::constant(Type::I32, target as i64));
            self.loops.last_mut().expect("a loop").further.insert(target);
        }
        self.code.constant(Type::I32, 1);
        self.break_if();
        Ok(())
    }

    // Statements.

    /// `tail` says that the function ends after them.
    fn statements(&mut self, code: &[&Instruction], tail: bool) -> Step<()> {
        let mut seen: BTreeMap<usize, Uses> = BTreeMap::new();
        for (at, instruction) in code.iter().enumerate() {
            let rest = &code[at + 1..];
            let tail = tail && self.targets.is_empty();
            if let (true, false, Instruction::If(condition, yes, no)) = (tail, rest.is_empty(), instruction) {
                let (first, second) = (yes.iter().any(leaves), no.iter().any(leaves));
                if first || second {
                    // What follows belongs to the arm that gets there, so nothing has to jump over it.
                    let (mut yes, mut no): (Vec<_>, Vec<_>) = (yes.iter().collect(), no.iter().collect());
                    if !first {
                        yes.extend(rest);
                    }
                    if !second {
                        no.extend(rest);
                    }
                    return self.conditional(condition, &yes, &no, true);
                }
            }
            self.statement(instruction, tail && rest.is_empty())?;
            if leaves(instruction) {
                return Ok(());
            }
            // Gives back the locals of everything that is never named again.
            instruction_uses(instruction, &mut seen);
            let over: Vec<usize> = (self.homes.keys().copied())
                .filter(|index| seen.get(index).is_some_and(|seen| seen.all == self.uses[index].all))
                .filter(|index| self.callee.plain().is_none() || *index >= self.function.parameters)
                .collect();
            for index in over {
                let home = self.homes.remove(&index).expect("a home");
                self.free.push(home);
            }
        }
        if tail && self.wrapped && self.targets.is_empty() {
            self.leave(1)?;
        }
        Ok(())
    }

    fn block(&mut self, code: &[Instruction]) -> Step<()> {
        self.statements(&code.iter().collect::<Vec<_>>(), false)
    }

    fn conditional(&mut self, condition: &Source, yes: &[&Instruction], no: &[&Instruction], tail: bool) -> Step<()> {
        let condition = self.value(condition, Type::I32)?;
        self.emit(&condition);
        self.enter()?;
        self.code.begin_if();
        self.statements(yes, tail)?;
        self.code.begin_else();
        self.statements(no, tail)?;
        self.code.end();
        self.blocks -= 1;
        Ok(())
    }

    fn statement(&mut self, instruction: &Instruction, tail: bool) -> Step<()> {
        // What a statement keeps for itself is free again after it.
        let mut kept = Vec::new();
        self.write_statement(instruction, tail, &mut kept)?;
        self.free.append(&mut kept);
        Ok(())
    }

    fn write_statement(&mut self, instruction: &Instruction, tail: bool, kept: &mut Vec<usize>) -> Step<()> {
        match instruction {
            Instruction::Cover(_) => {}
            Instruction::Let(index, value) | Instruction::Set(index, value) => self.assign(*index, value, kept)?,
            Instruction::Eval(value) => self.discard(value, kept)?,
            Instruction::If(condition, yes, no) => {
                let (yes, no): (Vec<_>, Vec<_>) = (yes.iter().collect(), no.iter().collect());
                self.conditional(condition, &yes, &no, tail)?;
            }
            Instruction::For(init, condition, step, body, LoopScratch::None) => {
                self.block(init)?;
                self.repeat(Some(condition), step, body)?;
            }
            Instruction::Loop(body, _) => self.repeat(None, &[], body)?,
            Instruction::Break | Instruction::Continue => {
                let targets = self.targets.last().ok_or_else(|| "E_NOMINAL_LOOP_TARGET".to_string())?;
                let target = if matches!(instruction, Instruction::Break) {
                    targets.end
                } else {
                    targets.next
                };
                self.leave(target)?;
            }
            Instruction::Return(value) => self.finish_with(value.as_ref(), tail, kept)?,
            Instruction::Throw(Source::Int(fault)) => self.throw(*fault)?,
            Instruction::Throw(error) if self.catches() => {
                if !self.module.errors {
                    return Ok(self.module.met.errors()?);
                }
                self.discard(error, kept)?;
                self.go()?;
            }
            Instruction::Throw(_) => self.go()?,
            // Nothing can see the error: the turn is undone and the actor restarts.
            Instruction::Raise(_) | Instruction::Panic(_) => self.code.op(FAIL),
            Instruction::Try(body, _, catch) => self.catch(body, catch)?,
            Instruction::Protect(body, _, _, cleanup, finally) => self.protect(body, cleanup, *finally)?,
            Instruction::For(..) | Instruction::ForEach(..) => return refuse("a loop over an array or host input"),
            Instruction::SetField(..) => return refuse("a change of a field of an object"),
            Instruction::DropArray(_) => return refuse("an array"),
        }
        Ok(())
    }

    /// Two loops that run once. An error leaves the inner one, and the handler comes after it. All else leaves the outer.
    fn catch(&mut self, body: &[Instruction], catch: &[Instruction]) -> Step<()> {
        self.begin_loop()?;
        let after = self.loops.len();
        self.begin_loop()?;
        self.handlers.push(Handler::Catch(self.loops.len()));
        self.block(body)?;
        self.handlers.pop();
        if !body.iter().any(leaves) {
            self.leave(after)?;
        }
        self.end_loop();
        self.block(catch)?;
        if !catch.iter().any(leaves) {
            self.leave(after)?;
        }
        self.end_loop();
        Ok(())
    }

    /// Whether something catches an error thrown here.
    fn catches(&self) -> bool {
        match self.handlers.iter().rfind(|handler| !matches!(handler, Handler::Finally(_))) {
            Some(handler) => *handler != Handler::Cleanup,
            None => matches!(self.callee, Callee::Caught(_)),
        }
    }

    /// The loop that an error leaves on its way to what catches it.
    fn caught_behind(&self) -> usize {
        (self.handlers.iter().rev())
            .find_map(|handler| match handler {
                Handler::Catch(around) => Some(*around),
                _ => None,
            })
            .unwrap_or(1)
    }

    /// The locals for the words of an error on its way.
    fn thrown(&mut self) -> Step<Vec<usize>> {
        while self.module.errors && self.thrown.len() < self.module.widths.of(Ty::Error) {
            let word = self.fresh(Type::I64)?;
            self.thrown.push(word);
        }
        Ok(self.thrown.clone())
    }

    /// Throws the error of a `Fault`.
    fn throw(&mut self, fault: i64) -> Step<()> {
        if self.catches()
            && let Some(code) = self.thrown()?.first()
        {
            self.store(*code, &Value::constant(Type::I64, fault));
        }
        self.go()
    }

    /// Goes to the handler, and runs the cleanups on the way.
    fn go(&mut self) -> Step<()> {
        match self.handlers.last() {
            Some(Handler::Catch(around)) => self.leave(*around),
            Some(Handler::Finally(pending)) if self.catches() => {
                let (pending, own) = (*pending, self.handlers.pop().expect("the last handler"));
                self.fail_if_another(pending)?;
                let gone = self.go();
                self.handlers.push(own);
                gone
            }
            None if matches!(self.callee, Callee::Caught(_)) => {
                if !self.wrapped {
                    return Err(Stop::Wrap);
                }
                let threw = match self.threw {
                    Some(threw) => threw,
                    None => self.fresh(Type::I32)?,
                };
                self.threw = Some(threw);
                self.store(threw, &Value::constant(Type::I32, 1));
                self.leave(1)
            }
            // The turn is undone, so nothing can see the error.
            _ => {
                self.code.op(FAIL);
                Ok(())
            }
        }
    }

    /// Fails if an error was on its way when the cleanup began.
    fn fail_if_another(&mut self, pending: usize) -> Step<()> {
        let target = self.caught_behind();
        // A `return` leaves the same loop as an error that leaves the function.
        let threw = match (target, self.threw) {
            (1, None) => return Ok(()),
            (1, threw) => threw,
            _ => None,
        };
        self.height = self.height.max(2);
        self.code.get(pending);
        self.code.constant(Type::I32, target as i64);
        self.code.op(EQ);
        if let Some(threw) = threw {
            self.code.get(threw);
            self.code.op(AND);
        }
        self.enter()?;
        self.code.begin_if();
        self.code.op(FAIL);
        self.code.begin_else();
        self.code.end();
        self.blocks -= 1;
        Ok(())
    }

    fn throw_if(&mut self, condition: &Value, fault: Fault) -> Step<()> {
        self.when(condition, |writer| writer.throw(fault as i64), |_| Ok(()))
    }

    fn cleanup(&mut self, cleanup: &[Instruction], errors: Handler) -> Step<()> {
        self.handlers.push(errors);
        self.block(cleanup)?;
        self.handlers.pop();
        Ok(())
    }

    /// Statements and then a cleanup. If nothing catches an error of the statements, the turn is undone, and nobody could
    /// see what the cleanup did. So it runs on the other ways out, and there is one copy of it.
    fn protect(&mut self, body: &[Instruction], cleanup: &[Instruction], finally: bool) -> Step<()> {
        if !jumps(body, false) && !self.catches() {
            self.block(body)?;
            return self.cleanup(cleanup, Handler::Cleanup);
        }
        let pending = self.local(Type::I32)?;
        self.store(pending, &Value::constant(Type::I32, 0));
        self.begin_loop()?;
        self.protected.push(Protected {
            around: self.loops.len(),
            pending,
            targets: BTreeSet::new(),
        });
        self.block(body)?;
        let targets = self.protected.pop().expect("the cleanup's own scope").targets;
        // What the cleanup itself catches takes the same place.
        let saves = targets.contains(&self.caught_behind()) && tries(cleanup);
        let thrown = if saves { self.thrown()? } else { Vec::new() };
        if !body.iter().any(leaves) {
            self.code.constant(Type::I32, 1);
            self.break_if();
        }
        self.end_loop();
        let errors = if finally { Handler::Finally(pending) } else { Handler::Cleanup };
        let mut saved = Vec::new();
        for word in &thrown {
            self.keep(&self.read(*word), &mut saved)?;
        }
        self.cleanup(cleanup, errors)?;
        for (word, saved) in thrown.iter().zip(&saved) {
            self.store(*word, &self.read(*saved));
        }
        self.free.append(&mut saved);
        for target in targets {
            self.height = self.height.max(2);
            self.code.get(pending);
            self.code.constant(Type::I32, target as i64);
            self.code.op(EQ);
            self.enter()?;
            self.code.begin_if();
            self.leave(target)?;
            self.code.begin_else();
            self.code.end();
            self.blocks -= 1;
        }
        self.free.push(pending);
        Ok(())
    }

    fn repeat(&mut self, condition: Option<&Source>, step: &[Instruction], body: &[Instruction]) -> Step<()> {
        let round = self.begin_round()?;
        self.begin_loop()?;
        let end = self.loops.len();
        if let Some(condition) = condition {
            let mut kept = Vec::new();
            let go_on = self.operand(condition, Some(Type::I32), &mut kept)?;
            if go_on.constant != Some(1) {
                self.emit(&negated(go_on));
                self.break_if();
            }
            self.free.append(&mut kept);
        }
        // A `continue` still runs the step, so it leaves a loop around the body alone.
        let inner = !step.is_empty() && continues(body);
        if inner {
            self.begin_loop()?;
        }
        if !inner && continues(body) {
            self.repeat_plain(end, body)?;
            self.end_round(round, condition, &[body])?;
            self.end_loop();
            return Ok(());
        }
        self.targets.push(Targets {
            end,
            next: self.loops.len(),
        });
        self.block(body)?;
        self.targets.pop();
        if inner {
            self.code.constant(Type::I32, 1);
            self.break_if();
            self.end_loop();
        }
        self.block(step)?;
        self.end_round(round, condition, &[body, step])?;
        self.end_loop();
        Ok(())
    }

    /// The body of a loop without a step, if it has a `continue`.
    fn repeat_plain(&mut self, end: usize, body: &[Instruction]) -> Step<()> {
        self.begin_loop()?;
        self.targets.push(Targets {
            end,
            next: self.loops.len(),
        });
        self.block(body)?;
        self.targets.pop();
        self.code.constant(Type::I32, 1);
        self.break_if();
        self.end_loop();
        Ok(())
    }

    fn finish_with(&mut self, value: Option<&Source>, tail: bool, kept: &mut Vec<usize>) -> Step<()> {
        if let (Some(own), Some(call)) = (self.callee.plain(), value)
            && let Some((arguments, slots)) = own_call(call, own)
        {
            return self.again(arguments, slots, tail, kept);
        }
        if !tail && !self.wrapped {
            return Err(Stop::Wrap);
        }
        match value {
            Some(value) if self.function.result != Ty::Void => {
                let wanted = self.ty(self.function.result)?;
                let value = self.value_kept(value, wanted, kept)?;
                if self.blocks == 0 {
                    // The very last statement: the value stays on the stack.
                    self.last = Some(value);
                    return Ok(());
                }
                let result = match self.result {
                    Some(result) => result,
                    None => self.local(value.ty)?,
                };
                self.result = Some(result);
                self.store(result, &value);
            }
            Some(value) => self.discard(value, kept)?,
            None => {}
        }
        if self.wrapped { self.leave(1) } else { Ok(()) }
    }

    /// Returns a call of the function itself: new arguments, and round again.
    fn again(&mut self, arguments: &[Source], slots: Option<&[usize]>, tail: bool, kept: &mut Vec<usize>) -> Step<()> {
        if !tail {
            return refuse("recursion from the middle of a function");
        }
        if !self.wrapped {
            return Err(Stop::Wrap);
        }
        let place = |at: usize| slots.map_or(at, |slots| slots[at]);
        let wanted: Vec<_> = (arguments.iter().enumerate())
            .map(|(at, value)| (value, Some(self.locals[place(at)])))
            .collect();
        let values = self.operands(&wanted, kept)?;
        for (at, value) in values.iter().enumerate() {
            self.height = self.height.max(at + value.height);
            self.code.append(&value.code);
        }
        (0..arguments.len()).rev().for_each(|at| self.code.set(place(at)));
        let same = |(at, value): (usize, &Source)| matches!(value, Source::Local(local) if *local == place(at));
        let arrays = |at: &usize| matches!(self.function.local_types[place(*at)], Ty::Array(_));
        // Someone may still have the array that was here, and nothing here could find it.
        let lost = (arguments.iter().enumerate()).any(|(at, value)| arrays(&at) && !same((at, value)));
        if lost { Ok(()) } else { self.collect_arguments() }
    }

    fn assign(&mut self, index: usize, value: &Source, kept: &mut Vec<usize>) -> Step<()> {
        let uses = self.uses[&index];
        if uses.all == 1 {
            return self.discard(value, kept);
        }
        let ty = self.local_type(index)?;
        let once = uses.lets == 1 && uses.sets == 0;
        let value = self.value_kept(value, ty, kept)?;
        // Only what the message or the program fixes: a local could be given back before this one.
        if once && value.stable {
            self.known.insert(index, value);
            return Ok(());
        }
        let home = match self.homes.get(&index) {
            Some(home) => *home,
            None => {
                let home = self.local(ty)?;
                self.homes.insert(index, home);
                home
            }
        };
        self.store(home, &value);
        Ok(())
    }

    /// Finds a value that nobody wants, for what it does on the way.
    fn discard(&mut self, value: &Source, kept: &mut Vec<usize>) -> Step<()> {
        let quiet = simple(value);
        let value = self.operand(value, None, kept)?;
        // What the host said is in a local already.
        let read = value.code.steps.all == 1 && value.code.bytes[0] == GET;
        if !quiet && !read && value.constant.is_none() {
            let local = self.local(value.ty)?;
            self.store(local, &value);
            kept.push(local);
        }
        Ok(())
    }

    // Values.

    /// The type of a value, if it does not depend on where it stands.
    fn type_of(&self, value: &Source) -> Option<Type> {
        use Binary::*;
        match Part::of(value) {
            Some(Part::Content(_) | Part::Returned(_) | Part::Message(_) | Part::Thrown(_) | Part::Array(..)) => return Some(Type::I64),
            Some(Part::ContentOf(_)) => return None,
            Some(Part::Return(..) | Part::Throw(..)) => return Some(Type::I32),
            None => {}
        }
        match value {
            Source::Int(_) => None,
            Source::Local(index) => match self.known.get(index) {
                Some(value) => Some(value.ty),
                None => self.module.ty(self.function.local_types[*index]),
            },
            Source::Unary(op, _) => Some(if *op == Unary::Not { Type::I32 } else { Type::I64 }),
            Source::Binary(op, _, _) => Some(match op {
                Eq | Ne | Lt | Le | Gt | Ge | And | Or | TextEq | TextNe => Type::I32,
                _ => Type::I64,
            }),
            Source::Text(_) | Source::ToText(..) | Source::Replace(..) | Source::TextLength(_) => Some(Type::I64),
            Source::TextSplit(..) | Source::TextCodepoints(_) | Source::TextFromCodepoints(..) => Some(Type::I64),
            Source::Choose(_, yes, no) => self.type_of(yes).or_else(|| self.type_of(no)),
            Source::Field(_, 1, mail) if self.is_mail(mail) => Some(self.input_type(0)),
            Source::Field(_, 2, mail) if self.is_mail(mail) => Some(Type::I64),
            Source::Field(class, _, _) | Source::New(class, _, _) => self.module.ty(Ty::Class(*class)),
            Source::Call(function, _) | Source::CallOrdered(function, _, _) => match self.module.program.functions[*function].result {
                Ty::Void => Some(Type::I32),
                ty => self.module.ty(ty),
            },
            Source::Block(_, result) | Source::StateGuard(_, result) | Source::ActorInline(_, result) => self.type_of(result),
            Source::Cli(CliOp::ActorStateGet(index, ..) | CliOp::MailStateGet(index), _) => {
                self.module.state.get(*index).map(|cell| cell.ty)
            }
            _ => Some(Type::I32),
        }
    }

    fn is_mail(&self, value: &Source) -> bool {
        matches!((self.callee, value), (Callee::Receive(_), Source::Local(0)))
    }

    /// Whether statements have to come before the instructions that push the value.
    fn needs_statements(&self, value: &Source) -> bool {
        use Binary::*;
        let itself = match value {
            _ if matches!(Part::of(value), Some(Part::Return(..) | Part::Throw(..))) => true,
            Source::Choose(..) | Source::ArraySet(..) => true,
            Source::Binary(And | Or, _, right) => !simple(right),
            // Where an error is caught, a fault has to be found before it happens.
            Source::Binary(op, _, _) => {
                self.catches() && !matches!(op, Eq | Ne | Lt | Le | Gt | Ge | BitAnd | BitOr | BitXor | Concat | TextEq | TextNe)
            }
            Source::Unary(Unary::Negate, _) => self.catches(),
            // Nothing or several words: that is no value for the next instruction.
            Source::Call(function, _) | Source::CallOrdered(function, _, _) => {
                let result = self.module.program.functions[*function].result;
                self.catches() || result == Ty::Void || self.module.widths.of(result) > 1
            }
            Source::Block(code, _) | Source::StateGuard(code, _) | Source::ActorInline(code, _) => !code.is_empty(),
            Source::Cli(CliOp::MailStateGet(cell), _) => self.module.state[*cell].reference,
            Source::Cli(op, _) => !matches!(op, CliOp::ActorStateGet(..)),
            _ => false,
        };
        itself || parts(value).into_iter().any(|part| self.needs_statements(part))
    }

    /// A value for the next instruction. What it keeps in locals is given back at once, so nothing may come between.
    fn value(&mut self, value: &Source, ty: Type) -> Step<Value> {
        let mut kept = Vec::new();
        let value = self.value_kept(value, ty, &mut kept)?;
        self.free.append(&mut kept);
        Ok(value)
    }

    fn value_kept(&mut self, value: &Source, ty: Type, kept: &mut Vec<usize>) -> Step<Value> {
        self.operand(value, Some(ty), kept)
    }

    fn operand(&mut self, source: &Source, wanted: Option<Type>, kept: &mut Vec<usize>) -> Step<Value> {
        let value = self.write_value(source, wanted, kept)?;
        match wanted {
            Some(ty) if ty != value.ty => Err(Stop::Refused("E_NOMINAL_ATTOASSEMBLY_TYPE: a value has another type".into())),
            _ => Ok(value),
        }
    }

    /// Operands of one instruction, in order. Those before one that needs statements go to locals.
    fn operands(&mut self, sources: &[(&Source, Option<Type>)], kept: &mut Vec<usize>) -> Step<Vec<Value>> {
        let last = sources.iter().rposition(|(source, _)| self.needs_statements(source)).unwrap_or(0);
        let mut values = Vec::new();
        for (at, (source, wanted)) in sources.iter().enumerate() {
            let mut value = self.operand(source, *wanted, kept)?;
            if at < last && !value.stable {
                value = self.keep(&value, kept)?;
            }
            values.push(value);
        }
        Ok(values)
    }

    fn keep(&mut self, value: &Value, kept: &mut Vec<usize>) -> Step<Value> {
        let local = self.local(value.ty)?;
        self.store(local, value);
        kept.push(local);
        Ok(self.read(local))
    }

    fn write_value(&mut self, source: &Source, wanted: Option<Type>, kept: &mut Vec<usize>) -> Step<Value> {
        if let Some(part) = Part::of(source) {
            return self.part(part, wanted, kept);
        }
        Ok(match source {
            Source::Int(value) => Value::constant(wanted.unwrap_or(Type::I64), *value),
            Source::Local(index) => match (self.known.get(index), self.homes.get(index)) {
                (Some(value), _) => value.clone(),
                (None, Some(home)) => self.read(*home),
                _ => {
                    self.local_type(*index)?;
                    return Err(Stop::Refused("E_NOMINAL_ATTOASSEMBLY_LOCAL: a local without a value".into()));
                }
            },
            Source::Unary(Unary::Not, operand) => negated(self.operand(operand, Some(Type::I32), kept)?),
            Source::Unary(Unary::Negate, operand) => {
                let mut operand = self.operand(operand, Some(Type::I64), kept)?;
                if self.catches() && operand.constant.is_none() {
                    operand = self.repeatable(operand, kept)?;
                    let least = Value::constant(Type::I64, i64::MIN);
                    self.throw_if(
                        &Value::apply(&[operand.clone(), least], Type::I32, |code| code.op(EQ64)),
                        Fault::Overflow,
                    )?;
                }
                Value::apply(&[Value::constant(Type::I64, 0), operand], Type::I64, |code| code.op(SUB64))
            }
            Source::Unary(Unary::ToDouble | Unary::NegateDouble, _) | Source::Binary(Binary::Double(_), _, _) => {
                return refuse("a double");
            }
            Source::Binary(op, left, right) => self.binary(*op, left, right, kept)?,
            Source::Choose(condition, yes, no) => {
                let ty = match wanted.or_else(|| self.type_of(source)) {
                    Some(ty) => ty,
                    None => Type::I64,
                };
                self.choose(condition, yes, no, ty, kept)?
            }
            Source::New(class, _, fields) => match (self.module.ty(Ty::Class(*class)), fields.as_slice()) {
                (Some(ty), [field]) => self.operand(field, Some(ty), kept)?,
                (Some(ty), []) => Value::constant(ty, 0),
                _ => return refuse("this object"),
            },
            Source::Field(_, 1, mail) if self.is_mail(mail) => self.input(0, true),
            Source::Field(_, 2, mail) if self.is_mail(mail) => Value::constant(Type::I64, 0),
            Source::Field(class, _, object) => match self.module.ty(Ty::Class(*class)) {
                Some(ty) => self.operand(object, Some(ty), kept)?,
                None => return refuse("a field of this object"),
            },
            Source::Call(function, arguments) => self.call(*function, arguments, None, kept)?,
            Source::CallOrdered(function, arguments, slots) => self.call(*function, arguments, Some(slots), kept)?,
            Source::Block(code, result) | Source::StateGuard(code, result) | Source::ActorInline(code, result) => {
                self.block(code)?;
                self.operand(result, wanted, kept)?
            }
            Source::Cli(op, arguments) => self.actor_operation(op, arguments, kept)?,
            Source::ArraySet(address, word, value, _) => self.put(address, word, value, kept)?,
            Source::Text(text) => self.literal(text)?,
            Source::Replace(text, old, new) => self.text_routine(Routine::Replace, &[text, old, new], kept)?,
            Source::TextLength(text) => self.text_routine(Routine::Length, &[text], kept)?,
            Source::StartsWith(text, start) => self.text_routine(Routine::StartsWith, &[text, start], kept)?,
            Source::TextContains(text, part) => self.text_routine(Routine::Contains, &[text, part], kept)?,
            Source::ToText(Ty::Int, value) => self.text_routine(Routine::FromInt, &[value], kept)?,
            Source::ToText(Ty::Bool, value) => self.text_routine(Routine::FromBool, &[value], kept)?,
            Source::ToText(..) => return refuse("a double"),
            Source::TextField(..) => return refuse("a string in this object"),
            Source::TextSplit(text, part) => self.text_routine(Routine::Split, &[text, part], kept)?,
            Source::TextCodepoints(text) => self.text_routine(Routine::Codepoints, &[text], kept)?,
            Source::TextFromCodepoints(_, array) => self.text_routine(Routine::FromCodepoints, &[array], kept)?,
            Source::Product(..) | Source::ProductIndex(..) => return refuse("a tuple or error"),
            Source::Sum(..) | Source::SumTest(..) | Source::SumUnwrap(..) | Source::SumUnwrapOr(..) => {
                return refuse("an enum, Option or Result");
            }
            Source::InterfaceCast(_) | Source::InterfaceCall(..) => return refuse("an interface or function value"),
            Source::TrapCall(..) | Source::TrapFlat(..) => return refuse("trap!"),
            Source::Print(..) | Source::Process(_) => return refuse("printing or a clock in a tenant VM"),
            Source::Http(..) | Source::HttpServe(..) => return refuse("HTTP"),
            Source::SuspCall(..) | Source::HeldAwait(..) | Source::TrapAwait(..) | Source::Await(..) => {
                return refuse("await");
            }
            Source::TaskSpawn(..) | Source::TaskSpawnV2(..) | Source::TaskSpawnV3(..) | Source::ChannelNew(..) => {
                return refuse("a task or channel");
            }
            _ => return refuse("an array, stream or select"),
        })
    }

    fn part(&mut self, part: Part, wanted: Option<Type>, kept: &mut Vec<usize>) -> Step<Value> {
        Ok(match part {
            Part::Content(value) => {
                let ty = self.type_of(value).unwrap_or(Type::I64);
                widened(self.operand(value, Some(ty), kept)?)
            }
            Part::ContentOf(value) => {
                let value = self.operand(value, Some(Type::I64), kept)?;
                match (wanted, value.constant) {
                    (Some(Type::I32), Some(known)) => Value::constant(Type::I32, known),
                    (Some(Type::I32), None) => Value::apply(&[value], Type::I32, |code| code.op(NARROW)),
                    _ => value,
                }
            }
            Part::Returned(word) => {
                let value = self.read(self.returned[word]);
                if word + 1 == self.returned.len() {
                    kept.append(&mut self.returned);
                }
                value
            }
            Part::Message(word) => self.input(word, false),
            Part::Throw(word, value) => {
                let value = self.operand(value, Some(Type::I64), kept)?;
                let local = self.thrown()?[word];
                self.store(local, &value);
                Value::constant(Type::I32, 0)
            }
            Part::Thrown(word) => {
                let thrown = self.thrown()?;
                let (code, own) = (self.read(thrown[0]), self.read(thrown[word]));
                match word {
                    0 => fault_code(code),
                    1 => self.routine(Routine::FaultText, &[code, own])?,
                    _ => own,
                }
            }
            Part::Array(access, number, operand) => self.access(access, number, operand, kept)?,
            Part::Return(word, value) => {
                let value = self.operand(value, Some(Type::I64), kept)?;
                let local = match self.words.get(&word) {
                    Some(local) => *local,
                    None => self.local(Type::I64)?,
                };
                self.words.insert(word, local);
                self.store(local, &value);
                Value::constant(Type::I32, 0)
            }
        })
    }

    fn binary(&mut self, op: Binary, left: &Source, right: &Source, kept: &mut Vec<usize>) -> Step<Value> {
        if matches!(op, Binary::And | Binary::Or) {
            if !simple(right) {
                let (yes, no) = match op {
                    Binary::And => (right, &Source::Int(0)),
                    _ => (&Source::Int(1), right),
                };
                return self.choose(left, yes, no, Type::I32, kept);
            }
            let both = self.operands(&[(left, Some(Type::I32)), (right, Some(Type::I32))], kept)?;
            return Ok(Value::apply(&both, Type::I32, |code| {
                code.op(if op == Binary::And { AND } else { OR })
            }));
        }
        match op {
            Binary::Concat => return self.text_routine(Routine::Concat, &[left, right], kept),
            Binary::TextEq => return self.text_routine(Routine::Equal, &[left, right], kept),
            Binary::TextNe => return Ok(negated(self.text_routine(Routine::Equal, &[left, right], kept)?)),
            _ => {}
        }
        let compares = matches!(op, Binary::Eq | Binary::Ne);
        let operand = match compares {
            true => self.type_of(left).or_else(|| self.type_of(right)).unwrap_or(Type::I64),
            false => Type::I64,
        };
        let mut both = self.operands(&[(left, Some(operand)), (right, Some(operand))], kept)?;
        if self.catches() {
            both = self.without_fault(op, both, kept)?;
        }
        let (code, ty) = match (op, operand) {
            (Binary::Eq, Type::I32) => (EQ, Type::I32),
            (Binary::Ne, Type::I32) => (NE, Type::I32),
            (Binary::Eq, Type::I64) => (EQ64, Type::I32),
            (Binary::Ne, Type::I64) => (NE64, Type::I32),
            (Binary::Lt, _) => (LT64, Type::I32),
            (Binary::Le, _) => (LE64, Type::I32),
            (Binary::Gt, _) => (GT64, Type::I32),
            (Binary::Ge, _) => (GE64, Type::I32),
            (Binary::Add, _) => (ADD64, Type::I64),
            (Binary::Sub, _) => (SUB64, Type::I64),
            (Binary::Mul, _) => (MUL64, Type::I64),
            (Binary::Div, _) => (DIV64, Type::I64),
            (Binary::Rem, _) => (REM64, Type::I64),
            (Binary::BitAnd, _) => (AND64, Type::I64),
            (Binary::BitOr, _) => (OR64, Type::I64),
            (Binary::BitXor, _) => (XOR64, Type::I64),
            (Binary::ShiftLeft, _) => (SHL64, Type::I64),
            (Binary::ArithmeticShiftRight, _) => (SHR64, Type::I64),
            (Binary::LogicalShiftRight, _) => (SHR64_UNSIGNED, Type::I64),
            (Binary::Mod, _) => {
                let function = self.module.function(Callee::Modulo)?;
                return Ok(self.called(function, &both));
            }
            _ => return refuse("this operation"),
        };
        Ok(Value::apply(&both, ty, |out| out.op(code)))
    }

    /// A value that can be written more than once and is still found once.
    fn repeatable(&mut self, value: Value, kept: &mut Vec<usize>) -> Step<Value> {
        let read = value.code.steps.all == 1 && value.code.bytes[0] == GET;
        if value.stable || read { Ok(value) } else { self.keep(&value, kept) }
    }

    /// Throws if the operation has no result for these operands. A fault of the machine could not be caught.
    fn without_fault(&mut self, op: Binary, both: Vec<Value>, kept: &mut Vec<usize>) -> Step<Vec<Value>> {
        use Binary::*;
        let known = both[1].constant;
        let fine = match op {
            Add | Sub | Mul => false,
            Div | Rem | Mod => known.is_some_and(|by| by != 0 && (by != -1 || op != Div)),
            ShiftLeft | LogicalShiftRight | ArithmeticShiftRight => known.is_some_and(|by| (0..64).contains(&by)),
            _ => true,
        };
        if fine {
            return Ok(both);
        }
        let mut operands = Vec::new();
        for value in both {
            operands.push(self.repeatable(value, kept)?);
        }
        let (x, y) = (operands[0].clone(), operands[1].clone());
        let number = |value| Value::constant(Type::I64, value);
        let wide = |op, left: Value, right: Value| Value::apply(&[left, right], Type::I64, |code| code.op(op));
        let test = |op, left: Value, right: Value| Value::apply(&[left, right], Type::I32, |code| code.op(op));
        let fault = match (op, known) {
            // The limit, moved by the constant.
            (Add, Some(by)) if by >= 0 => test(GT64, x, number(i64::MAX - by)),
            (Add, Some(by)) => test(LT64, x, number(i64::MIN - by)),
            (Sub, Some(by)) if by >= 0 => test(LT64, x, number(i64::MIN + by)),
            (Sub, Some(by)) => test(GT64, x, number(i64::MAX + by)),
            (Add | Sub, _) => {
                // Half of the exact result, rounded down. That fits, and the result does if the two highest bits agree.
                let half = |value: &Value| wide(SHR64, value.clone(), number(1));
                let (way, first) = match op {
                    Add => (ADD64, x.clone()),
                    _ => (SUB64, wide(XOR64, x.clone(), number(-1))),
                };
                let odd = wide(AND64, wide(AND64, first, y.clone()), number(1));
                let sum = wide(way, wide(way, half(&x), half(&y)), odd);
                let sum = self.keep(&sum, kept)?;
                let twice = wide(SHL64, sum.clone(), number(1));
                test(LT64, wide(XOR64, sum, twice), number(0))
            }
            (Mul, _) => {
                let function = self.module.function(Callee::LargeProduct)?;
                self.called(function, &operands)
            }
            (Div, _) => {
                self.throw_if(&test(EQ64, y.clone(), number(0)), Fault::ZeroDivisor)?;
                let large = [test(EQ64, x, number(i64::MIN)), test(EQ64, y, number(-1))];
                Value::apply(&large, Type::I32, |code| code.op(AND))
            }
            (Rem | Mod, _) => test(EQ64, y, number(0)),
            _ => test(NE64, wide(SHR64_UNSIGNED, y, number(6)), number(0)),
        };
        let error = match op {
            Add | Sub | Mul | Div => Fault::Overflow,
            Rem | Mod => Fault::ZeroDivisor,
            _ => Fault::ShiftCount,
        };
        self.throw_if(&fault, error)?;
        Ok(operands)
    }

    /// One of two values, of which only that one is found.
    fn choose(&mut self, condition: &Source, yes: &Source, no: &Source, ty: Type, kept: &mut Vec<usize>) -> Step<Value> {
        let condition = self.operand(condition, Some(Type::I32), kept)?;
        let local = self.local(ty)?;
        kept.push(local);
        self.emit(&condition);
        self.enter()?;
        self.code.begin_if();
        for (at, arm) in [yes, no].into_iter().enumerate() {
            let mut inside = Vec::new();
            let value = self.operand(arm, Some(ty), &mut inside)?;
            self.store(local, &value);
            self.free.append(&mut inside);
            if at == 0 {
                self.code.begin_else();
            }
        }
        self.code.end();
        self.blocks -= 1;
        Ok(self.read(local))
    }

    fn call(&mut self, function: usize, arguments: &[Source], slots: Option<&[usize]>, kept: &mut Vec<usize>) -> Step<Value> {
        let callee = if self.catches() {
            Callee::Caught(function)
        } else {
            Callee::Plain(function)
        };
        let function = self.module.function(callee)?;
        let types = self.module.functions[function].parameters.clone();
        let Some(slots) = slots.filter(|slots| !slots.is_sorted()) else {
            let wanted: Vec<_> = arguments.iter().zip(&types).map(|(value, ty)| (value, Some(*ty))).collect();
            let values = self.operands(&wanted, kept)?;
            return self.returned(function, &values, kept);
        };
        // Named arguments in another order than the parameters: found as they stand, then passed in place.
        let mut placed = Vec::new();
        for (value, slot) in arguments.iter().zip(slots) {
            let value = self.operand(value, Some(types[*slot]), kept)?;
            let value = if value.stable { value } else { self.keep(&value, kept)? };
            placed.push((*slot, value));
        }
        placed.sort_by_key(|(slot, _)| *slot);
        let values: Vec<Value> = placed.into_iter().map(|(_, value)| value).collect();
        self.returned(function, &values, kept)
    }

    /// The result of a call, or the last word of it, after a look at whether it has one.
    fn returned(&mut self, function: usize, arguments: &[Value], kept: &mut Vec<usize>) -> Step<Value> {
        let call = self.called(function, arguments);
        let Compiled { results, throws, .. } = &self.module.functions[function];
        let (results, throws) = (results.clone(), *throws);
        if results.len() == 1 && !throws {
            return Ok(call);
        }
        self.emit(&call);
        let mut found = Vec::new();
        for ty in results.iter().rev() {
            let local = self.local(*ty)?;
            self.code.set(local);
            found.push(local);
        }
        found.reverse();
        let threw = throws.then(|| found.pop().expect("whether it threw"));
        let thrown = if throws { self.thrown()? } else { Vec::new() };
        let error = found.split_off(found.len() - thrown.len());
        let last = found.pop();
        self.returned = found;
        kept.extend(threw.into_iter().chain(error.iter().copied()).chain(last));
        if let Some(threw) = threw {
            let throw = |writer: &mut Self| {
                for (to, from) in thrown.iter().zip(&error) {
                    writer.store(*to, &writer.read(*from));
                }
                writer.go()
            };
            self.when(&self.read(threw), throw, |_| Ok(()))?;
        }
        Ok(last.map_or_else(|| Value::constant(Type::I32, 0), |last| self.read(last)))
    }

    /// Pushes the results, in order.
    fn called(&mut self, function: usize, arguments: &[Value]) -> Value {
        let callee = &self.module.functions[function];
        self.host |= callee.host;
        self.takes |= callee.takes;
        self.text_state |= callee.text_state;
        let last = callee.results.last().copied().unwrap_or(Type::I32);
        let mut value = Value::apply(arguments, last, |code| code.call(function, callee.steps()));
        value.height = value.height.max(callee.height).max(callee.results.len());
        value
    }

    // Actors.

    fn actor_operation(&mut self, op: &CliOp, arguments: &[Source], kept: &mut Vec<usize>) -> Step<Value> {
        let nothing = Value::constant(Type::I32, 0);
        Ok(match op {
            CliOp::MailStateGet(index) if self.module.state[*index].reference => self.reference(*index, kept)?,
            CliOp::ActorStateGet(index, ..) | CliOp::MailStateGet(index) => {
                self.text_state |= self.module.state[*index].text;
                self.state(*index)
            }
            CliOp::ActorStateSet(index, _) | CliOp::ActorScalarStateSet(index) | CliOp::MailStateSet(index) => {
                let [value] = arguments else {
                    return Err(Stop::Refused("E_NOMINAL_ATTOASSEMBLY_STATE".into()));
                };
                let cell = self.module.state[*index];
                if cell.reference && !matches!(self.callee, Callee::Start(_)) {
                    self.module.met.rebinds.set(true);
                }
                let value = self.operand(value, Some(cell.ty), kept)?;
                if self.module.limits.is_some() {
                    self.keep_word(*index, value);
                    return Ok(nothing);
                }
                let (store, place) = (if cell.ty == Type::I64 { STORE64 } else { STORE }, place(*index));
                let stored = mixed(value, cell.first);
                let both = Value::apply(&[place, stored], cell.ty, |code| code.op(store));
                self.emit(&both);
                nothing
            }
            CliOp::MailStateArray(array, touched) => self.state_array(*array, *touched > 0),
            CliOp::MailStateAssign(array) => {
                let [value] = arguments else {
                    return Err(Stop::Refused("E_NOMINAL_ATTOASSEMBLY_STATE".into()));
                };
                let value = self.operand(value, Some(Type::I64), kept)?;
                self.assign_state_array(*array, value, kept)?;
                nothing
            }
            CliOp::ActorStageReply(_) | CliOp::ActorStageReplyV2(_) => {
                if self.reply.is_empty() {
                    return refuse("respond_with outside the receiver");
                }
                let wanted: Vec<_> = arguments[1..].iter().map(|word| (word, Some(Type::I64))).collect();
                let given = self.operands(&wanted, kept)?;
                for (word, value) in self.reply.clone().into_iter().zip(&given) {
                    self.store(word, value);
                }
                nothing
            }
            CliOp::MailSend(actor, _, _, _) => {
                let mail = self.module.mail_message(*actor)?;
                if mail.has_tail() {
                    self.module.text()?;
                }
                let wanted = [Type::I32].into_iter().chain(mail.sent().map(sent_as));
                let wanted: Vec<_> = arguments.iter().zip(wanted.map(Some)).collect();
                let all = self.operands(&wanted, kept)?;
                if mail.has_tail() {
                    let (all, block) = self.packed(all, 1, &mail, kept)?;
                    let last = |code: &mut Code| {
                        code.op(SEND_TAIL);
                        code.bytes.extend(shape(&mail));
                    };
                    let sent = self.host(all, last, kept)?;
                    self.release(block);
                    return Ok(sent);
                }
                let last = |code: &mut Code| {
                    code.op(SEND);
                    code.bytes.extend(shape(&mail));
                };
                self.host(all, last, kept)?
            }
            CliOp::ActorStop => {
                let [target] = arguments else {
                    return Err(Stop::Refused("E_NOMINAL_ATTOASSEMBLY_STOP".into()));
                };
                let target = self.operand(target, Some(Type::I32), kept)?;
                self.host(vec![target], |code| code.op(STOP), kept)?
            }
            CliOp::MailSpawn(actor, _, _, None) => {
                let start = self.module.mail_start(*actor)?;
                let sent = start.iter().flat_map(Mail::sent);
                let wanted: Vec<_> = arguments.iter().zip(sent.map(|word| Some(sent_as(word)))).collect();
                let (slot, kind) = (self.place(kept)?, self.module.kinds[*actor]);
                let mut all = vec![slot.clone()];
                all.append(&mut self.operands(&wanted, kept)?);
                let tail = match start.as_ref().filter(|start| start.has_tail()) {
                    Some(start) => {
                        self.module.text()?;
                        let (packed, _) = self.packed(all, 1, start, kept)?;
                        all = packed;
                        self.module.limits.map(|limits| limits.start.ilog2() as u8)
                    }
                    None => None,
                };
                let started = Value::apply(&all, Type::I32, |code| {
                    code.op(match (&start, tail) {
                        (_, Some(_)) => SPAWN_TAIL,
                        (Some(_), _) => SPAWN_WITH,
                        (None, _) => SPAWN,
                    });
                    code.bytes.push(kind as u8);
                    code.bytes.extend(tail);
                    if let Some(start) = &start {
                        code.bytes.extend(shape(start));
                    }
                });
                self.host = true;
                self.emit(&started);
                self.enter()?;
                self.code.begin_if();
                self.code.begin_else();
                self.code.op(FAIL);
                self.code.end();
                self.blocks -= 1;
                slot
            }
            CliOp::MailRestarted => {
                let mut code = Code::default();
                code.op(FIRST);
                negated(Value::of(code, Type::I32))
            }
            CliOp::ThreadCreate(..) | CliOp::ThreadRun | CliOp::ThreadRunResult(..) => {
                return Err(Stop::Refused("E_THREAD: a tenant VM cannot start threads".into()));
            }
            _ => return refuse("a host input, file, task or this actor operation"),
        })
    }

    /// The slot for an actor that is started or received here. A reference that is not in the state never outlives the turn and
    /// is never assigned again, so the place can use its slot again the next time. The state may have taken the last one, though.
    /// Then there are more slots than anyone can use, and the place takes one that nobody does.
    fn place(&mut self, kept: &mut Vec<usize>) -> Step<Value> {
        let own = self.module.slot()?;
        if !self.module.has_references() {
            return Ok(Value::constant(Type::I32, own as i64));
        }
        let state = (0..self.module.state.len()).filter(|cell| self.module.state[*cell].reference);
        let others = (1..=self.module.met.holders.get()).filter(|place| *place != own);
        let words = state.chain(others.map(|place| self.module.holder(place)));
        let wide = |op, one: Value, other: Value| Value::apply(&[one, other], Type::I64, |code| code.op(op));
        let number = |value| Value::constant(Type::I64, value);
        // Slot 0 stays empty.
        let used = words.fold(number(1), |used, word| {
            wide(OR64, used, wide(SHL64, number(1), widened(self.kept_word(word))))
        });
        let free = self.routine(Routine::FreeSlot, &[used])?;
        let slot = self.keep(&Value::apply(&[free], Type::I32, |code| code.op(NARROW)), kept)?;
        self.occupy(own, &slot);
        Ok(slot)
    }

    /// Says that the slot is in use, for every place that chooses one later.
    fn occupy(&mut self, place: usize, slot: &Value) {
        self.emit(&widened(slot.clone()));
        self.code.kept(KEPT_SET, self.module.holder(place));
    }

    /// A reference in the state. If the state can get another one while this is in use, its slot counts as used here too.
    fn reference(&mut self, cell: usize, kept: &mut Vec<usize>) -> Step<Value> {
        if self.module.starting {
            self.module.met.rebinds.set(true);
        }
        let slot = self.state(cell);
        if !self.module.met.rebinds.get() {
            return Ok(slot);
        }
        let place = self.module.slot()?;
        let slot = self.keep(&slot, kept)?;
        self.occupy(place, &slot);
        Ok(slot)
    }

    /// Runs an operation of the host at once, and keeps what it says.
    fn host(&mut self, operands: Vec<Value>, last: impl FnOnce(&mut Code), kept: &mut Vec<usize>) -> Step<Value> {
        self.host = true;
        let done = Value::apply(&operands, Type::I32, last);
        self.keep(&done, kept)
    }

    fn state(&self, index: usize) -> Value {
        let cell = self.module.state[index];
        if self.module.limits.is_some() {
            return mixed(self.kept_word(index), cell.first);
        }
        let load = if cell.ty == Type::I64 { LOAD64 } else { LOAD };
        mixed(Value::apply(&[place(index)], cell.ty, |code| code.op(load)), cell.first)
    }
}

/// 1 for the number of a `Fault`, and any other code word as it is.
fn fault_code(code: Value) -> Value {
    let wide = |op, one: Value, other: Value| Value::apply(&[one, other], Type::I64, |code| code.op(op));
    let number = |value| Value::constant(Type::I64, value);
    let fault = wide(SHR64, code.clone(), number(63));
    wide(SUB64, code.clone(), wide(AND64, fault, wide(SUB64, code, number(1))))
}

/// An i32 as an i64.
fn widened(value: Value) -> Value {
    match (value.ty, value.constant) {
        (Type::I64, _) => value,
        (_, Some(known)) => Value::constant(Type::I64, known),
        _ => Value::apply(&[value], Type::I64, |code| code.op(EXTEND)),
    }
}

/// What the stack holds for a word that is sent: for a reference its slot.
fn sent_as(reference: bool) -> Type {
    if reference { Type::I32 } else { Type::I64 }
}

/// The count of the words and what each is, as the format has it.
pub(crate) fn shape(mail: &Mail) -> impl Iterator<Item = u8> {
    let tags = mail.sent().map(|reference| if reference { 3 } else { 2 });
    [mail.sent().count() as u8].into_iter().chain(tags)
}

/// Where a state field lies.
fn place(index: usize) -> Value {
    Value::constant(Type::I32, 8 * index as i64)
}

/// Between a field and its stored form, either way.
fn mixed(value: Value, first: i64) -> Value {
    if first == 0 {
        return value;
    }
    let ty = value.ty;
    let op = if ty == Type::I64 { XOR64 } else { XOR };
    Value::apply(&[value, Value::constant(ty, first)], ty, |code| code.op(op))
}

fn negated(value: Value) -> Value {
    if let Some(known) = value.constant {
        return Value::constant(Type::I32, known ^ 1);
    }
    let stable = value.stable;
    let mut out = Value::apply(&[value, Value::constant(Type::I32, 1)], Type::I32, |code| code.op(XOR));
    out.stable = stable;
    out
}

/// The arguments, if the value is a call of this function, and the parameters they are for.
fn own_call(value: &Source, own: usize) -> Option<(&[Source], Option<&[usize]>)> {
    match value {
        Source::Call(function, arguments) if *function == own => Some((arguments, None)),
        Source::CallOrdered(function, arguments, slots) if *function == own => Some((arguments, Some(slots))),
        Source::Block(code, result) if code.is_empty() => own_call(result, own),
        _ => None,
    }
}

pub(crate) fn type_name(ty: Ty) -> &'static str {
    match ty {
        Ty::Double => "double",
        Ty::Text => "String",
        Ty::Void => "a reference to an actor in the place of something else",
        Ty::ActorRef(_) => "a reference to an actor",
        Ty::Error | Ty::ErrorClass(_) => "an error",
        Ty::Class(_) => "a class that holds itself or more than 64 values",
        Ty::Owning(_) => "an enum that holds an object or array",
        Ty::Array(_) => "Array",
        Ty::Option(_) => "Option",
        Ty::Result(_) => "Result",
        Ty::Interface(_) | Ty::Function(_) => "an interface or function",
        Ty::Enum(_) | Ty::Data(_) => "enum",
        _ => "another kind than int, bool and reference",
    }
}
