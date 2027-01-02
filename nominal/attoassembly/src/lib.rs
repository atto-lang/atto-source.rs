//! AttoAssembly for the actors of a checked Atto program.
//!
//! `atto-nominal-source` reads and checks the program, with the same rules as the Cranelift and LLVM compilers; this
//! crate only writes code. Every actor becomes one module, which an AttoAssembly backend compiles to native
//! code for a tenant VM. What a module cannot express is refused by name.
//!
//! An `int` is an i64 and a `bool` an i32. A message, a reply and what an actor is started with are words: an i64 for each
//! int and bool and for the case of an enum or `Option`, and a reference for each `ActorRef`. An object has the words of
//! its fields, in order. The module says how many there are and which are references.
//!
//! State fields lie in the kept part of the memory, eight bytes each. The memory of a new actor is zero, so each field
//! is stored combined with its first value by exclusive or. Then no turn has to find out whether it is the first. An actor
//! with `init`, `on_start` or a first value that has to be computed gets a start step instead.
//!
//! An actor that has to do with strings is a version 9 module, which has memory for each turn, and any other a version 8 one.
//! A string is a word that says where its bytes are in that memory. They travel behind the words of a message, a reply or the
//! state, and the words then count from the first of those bytes. The elements of arrays travel the same way.
//!
//! An error is nothing but the way to its `catch`, unless the actor looks into one. Then it has words for its code and its
//! message, and the actor needs memory for strings.
mod code;
mod copies;
mod function;
mod routines;
mod sums;

pub use code::{Type, listing};

use atto_nominal_source::{ActorInterface, ActorKind, CliOp, Instruction, Program, Ty, Value as Source, Widths};
use code::{Code, END, Steps};
use std::cell::Cell as Flag;
use std::collections::BTreeMap;

const MAX_FUNCTIONS: usize = 16;
pub(crate) const MAX_LOCALS: usize = 64;
pub(crate) const MAX_BLOCKS: usize = 32;
const MAX_STEPS: usize = 4096;
/// The same in version 9.
const MAX_FUNCTIONS_WITH_MEMORY: usize = 64;
const MAX_STEPS_WITH_MEMORY: usize = 16384;
/// Of these, how many may use the slot of an actor. The format also limits steps that take memory, to 1,024, and steps with the
/// tail of the state, to 16. Code from here has at least 22 steps for each of the first and two of the second.
const MAX_SLOT_STEPS: usize = 1024;
/// What a tenant may have: actors, and steps of all their turns and start steps.
const MAX_ACTORS: usize = 64;
const MAX_TENANT_STEPS: usize = 1 << 18;
const MAX_HEIGHT: usize = 256;
const MAX_KEPT: usize = 4096;
const MAX_WORDS: usize = 16;
/// Slot 0 stays empty, for a reference that is not there, so there is one less than the format has.
const MAX_SLOTS: usize = 15;

/// Bytes for the strings of an actor that has some. Each is a power of two.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// All strings of one turn, with those that it makes on the way: 4 KiB to 1 MiB. A tenant pays three times this much for
    /// every such actor.
    pub turn: usize,
    /// The strings in its state: 64 bytes to 64 KiB, and no more than a turn has.
    pub state: usize,
    /// The strings that it is started with, the same.
    pub start: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            turn: 1 << 16,
            state: 1 << 14,
            start: 1 << 14,
        }
    }
}

impl Limits {
    fn check(&self) -> Result<(), String> {
        let fits = |bytes: usize, most: usize| bytes.is_power_of_two() && (64..=most.min(1 << 16)).contains(&bytes);
        let turn = self.turn.is_power_of_two() && (1 << 12..=1 << 20).contains(&self.turn);
        if turn && fits(self.state, self.turn) && fits(self.start, self.turn) {
            return Ok(());
        }
        Err("E_NOMINAL_ATTOASSEMBLY_LIMITS: a turn has 4096 to 1048576 bytes, state and start 64 to 65536 and no more than a turn, all powers of two".into())
    }
}

/// One actor of the program. Its position in the list is the kind that other actors start it by.
pub struct Actor {
    pub name: String,
    pub module: Vec<u8>,
    /// The instructions of its turn and of its start step, with all calls expanded.
    pub steps: usize,
    /// Names of the message type and, for an actor that replies, of the reply type.
    pub message: String,
    pub reply: Option<String>,
    /// The words of a message, of what the actor is started with if it has a start step, and of a reply.
    pub message_words: Vec<Word>,
    pub start_words: Option<Vec<Word>>,
    pub reply_words: Vec<Word>,
}

/// What a word of a message is.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Word {
    /// An int, a bool as 0 or 1, or the number of a case.
    Number,
    Actor,
    /// A string: its first byte behind the words, and above 32 bits how many there are.
    Text,
    /// An array: the same for its elements, which are words of eight bytes. These are the words of one element. The strings
    /// in them are behind the words of the message too.
    Array(Vec<Word>),
}

pub(crate) fn unsupported<T>(what: &str) -> Result<T, String> {
    Err(format!(
        "E_NOMINAL_ATTOASSEMBLY_UNSUPPORTED: {what} is not compiled to AttoAssembly yet"
    ))
}

pub(crate) fn limit<T>(what: &str, needed: usize, most: usize) -> Result<T, String> {
    Err(format!(
        "E_NOMINAL_ATTOASSEMBLY_LIMIT: {what}: {needed}, and AttoAssembly allows {most}"
    ))
}

pub fn compile(program: &Program) -> Result<Vec<Actor>, String> {
    compile_within(program, &Limits::default())
}

pub fn compile_within(program: &Program, limits: &Limits) -> Result<Vec<Actor>, String> {
    limits.check()?;
    let interfaces = &program.actor_interfaces;
    if interfaces.len() != program.actors.len() {
        return unsupported("an actor that streams or serves HTTP");
    }
    if interfaces.is_empty() {
        return Err("E_NOMINAL_ATTOASSEMBLY_ACTORS: the program declares no actor".into());
    }
    if interfaces.len() > MAX_ACTORS {
        return limit("actors", interfaces.len(), MAX_ACTORS);
    }
    let actors: Vec<Actor> = (interfaces.iter())
        .map(|interface| {
            let met = Met::default();
            let compiled = loop {
                let before = met.clone();
                let compiled = actor(program, interface, before.text.get().then_some(*limits), before.errors.get(), &met);
                if met == before {
                    break compiled;
                }
            };
            compiled.map_err(|error| format!("{error} (in actor {})", interface.name))
        })
        .collect::<Result<_, String>>()?;
    let steps = actors.iter().map(|actor| actor.steps).sum();
    if steps > MAX_TENANT_STEPS {
        return limit("steps of all actors with their calls expanded", steps, MAX_TENANT_STEPS);
    }
    Ok(actors)
}

/// What an actor turned out to need while it was compiled. Without it that attempt is an error.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Met {
    /// Memory for strings.
    text: Flag<bool>,
    /// The code and the message of errors.
    errors: Flag<bool>,
    /// How many places hold a reference while others choose a slot, if the state has references.
    holders: Flag<usize>,
    /// Whether the state can lose a reference that a value from it still names.
    rebinds: Flag<bool>,
}

impl Met {
    pub fn errors<T>(&self) -> Result<T, String> {
        self.errors.set(true);
        unsupported("a look into an error")
    }
}

fn primitive(kind: u32) -> Option<Type> {
    match kind {
        1 | 3 => Some(Type::I64),
        2 => Some(Type::I32),
        _ => None,
    }
}

/// Each of these words has this value.
type Condition = Vec<(usize, i64)>;

/// The values that go into a message, or that an actor is started with.
#[derive(Clone, Default)]
pub(crate) struct Mail {
    /// How many words each value has.
    pub values: Vec<usize>,
    /// What the program sees.
    pub words: Vec<Ty>,
    /// Words of an enum that are a reference in some cases and a number in others. A message has one word for each kind, and
    /// the references come last, in the order of these. Each entry has all the conditions under which its word is the reference.
    pub mixed: Vec<(usize, Vec<Condition>)>,
}

impl Mail {
    /// The same for values of these types, one behind the other.
    pub fn of(widths: &Widths, met: &Met, types: &[Ty], what: &str) -> Result<Mail, String> {
        let mut mail = Mail::default();
        for ty in types {
            let first = mail.words.len();
            for (word, when) in widths.references(*ty) {
                let when = when.iter().map(|(word, case)| (first + word, *case)).collect();
                match mail.mixed.iter_mut().find(|(known, _)| *known == first + word) {
                    Some((_, all)) => all.push(when),
                    None => mail.mixed.push((first + word, vec![when])),
                }
            }
            mail.words.extend(widths.words(*ty));
            mail.values.push(mail.words.len() - first);
        }
        mail.mixed.sort();
        for (word, _) in &mail.mixed {
            mail.words[*word] = Ty::Int;
        }
        for word in mail.words.iter().filter(|word| matches!(word, Ty::Array(_))) {
            if let Some(held) = elements(widths, *word).iter().find(|held| !sums::kept(**held)) {
                return unsupported(&format!("{what} with an array of values that hold {}", function::type_name(*held)));
            }
        }
        let known = |word: &Ty| sums::kept(*word) || matches!(word, Ty::ActorRef(_) | Ty::Array(_));
        if mail.words.iter().any(|word| sums::is_error(*word)) {
            return met.errors();
        }
        if let Some(word) = mail.words.iter().find(|word| !known(word)) {
            return unsupported(&format!("{what} that holds {}", function::type_name(*word)));
        }
        let count = mail.words.len() + mail.mixed.len();
        if count > MAX_WORDS {
            return limit(&format!("values in {what}"), count, MAX_WORDS);
        }
        Ok(mail)
    }

    /// Whether some of it travels behind the words.
    pub fn has_tail(&self) -> bool {
        self.words.iter().any(|word| in_tail(*word))
    }

    /// What to tell the host about each word.
    fn described(&self, widths: &Widths) -> Vec<Word> {
        let plain = |word: &Ty| if *word == Ty::Text { Word::Text } else { Word::Number };
        let word = |(at, reference)| match self.words.get(at) {
            Some(Ty::Array(_)) => Word::Array(elements(widths, self.words[at]).iter().map(plain).collect()),
            _ if reference => Word::Actor,
            word => word.map_or(Word::Number, plain),
        };
        self.sent().enumerate().map(word).collect()
    }

    /// The words of the message, and whether each is a reference.
    pub fn sent(&self) -> impl Iterator<Item = bool> {
        let words = self.words.iter().map(|word| matches!(word, Ty::ActorRef(_)));
        words.chain(self.mixed.iter().map(|_| true))
    }
}

/// Whether such a word says where something is that lies elsewhere.
pub(crate) fn in_tail(word: Ty) -> bool {
    matches!(word, Ty::Text | Ty::Array(_))
}

/// The words of an element of such an array.
pub(crate) fn elements(widths: &Widths, array: Ty) -> &[Ty] {
    widths.element(array).unwrap_or(&[])
}

/// A state field and the value it starts with.
#[derive(Clone, Copy)]
pub(crate) struct Cell {
    pub ty: Type,
    pub first: i64,
    pub text: bool,
    /// Its word is that of the bytes of the elements. While a turn runs it is where the header lies, and that never changes.
    pub array: bool,
    /// The number of a slot, or 0.
    pub reference: bool,
}

pub(crate) struct Compiled {
    pub parameters: Vec<Type>,
    pub locals: Vec<Type>,
    /// The words that it gives, and whether it threw if it `throws`.
    pub results: Vec<Type>,
    pub code: Code,
    pub height: usize,
    pub host: bool,
    pub throws: bool,
    /// Whether it takes memory for strings, and whether it has to do with strings in the state.
    pub takes: bool,
    pub text_state: bool,
    /// Whether each parameter is an array that it may change.
    pub changes: Vec<bool>,
}

/// The module being written: one actor and the functions it reaches.
pub(crate) struct Module<'a> {
    pub program: &'a Program,
    /// Only a module for version 9 has them. Without them the first string ends the attempt, and is noted here.
    pub limits: Option<Limits>,
    /// What to read types with, and whether the code looks into errors.
    pub widths: &'a Widths,
    pub errors: bool,
    pub met: &'a Met,
    /// Number of each kind of general actor.
    pub kinds: Vec<usize>,
    pub message: Mail,
    pub reply: Mail,
    pub state: Vec<Cell>,
    /// Strings that the state starts with, other than empty ones.
    pub first_texts: Vec<(usize, String)>,
    /// Whether the functions written so far make an array.
    pub arrays: bool,
    /// How many actor slots the turns use.
    pub slots: usize,
    /// The step that starts the actor, and the words that it takes.
    pub start: Option<(Compiled, Mail)>,
    /// Whether all of that step runs again after a restart. That of a general actor asks for itself.
    pub starts_again: bool,
    pub functions: Vec<Compiled>,
    pub known: BTreeMap<function::Callee, usize>,
    /// Functions being written, to notice recursion.
    pub open: Vec<usize>,
    /// Whether the start step is being written.
    pub starting: bool,
}

fn actor(program: &Program, interface: &ActorInterface, limits: Option<Limits>, errors: bool, met: &Met) -> Result<Actor, String> {
    let widths = if errors { &program.widths_with_errors } else { &program.widths };
    let general = matches!(interface.kind, ActorKind::Mail(_));
    if program.actors[interface.actor].converses {
        return unsupported("a protocol actor");
    }
    // The host has nowhere to keep such a state, and an actor that only looks saved would lose it without a word.
    if let ActorKind::Mail(mail) = interface.kind {
        let mail = &program.mail_actors[mail];
        if mail.outputs {
            return unsupported("self.send");
        }
        if mail.hosted {
            return unsupported("a durable actor");
        }
        if !mail.answers.is_empty() {
            return unsupported("requests to a general actor");
        }
    }
    let signature = &program.actors[interface.actor];
    if signature.retire.is_some() {
        return unsupported("tear_down");
    }
    let [message_type] = interface.messages.as_slice() else {
        return unsupported("an actor with more than one message type");
    };
    for field in &signature.fields {
        let kept = |word: &Ty| match word {
            Ty::Array(_) => matches!(elements(widths, *word), [Ty::Int | Ty::Bool | Ty::Enum(_)]),
            Ty::ActorRef(_) => general,
            word => sums::kept(*word),
        };
        if let Some(word) = widths.words(field.ty).iter().find(|word| !kept(word)) {
            if *word == Ty::Void {
                return unsupported("a state field that holds a reference in some cases and a number in others");
            }
            return unsupported(&format!("a state field that holds {} ({})", function::type_name(*word), field.name));
        }
    }
    let mut first_texts = Vec::new();
    let (state, message, reply, entry, start) = match interface.kind {
        ActorKind::Request => {
            let fields = signature
                .fields
                .iter()
                .enumerate()
                .map(|(at, field)| match (field.ty, &field.initial) {
                    (Ty::Int | Ty::Enum(_), Source::Int(first)) => Ok(Cell {
                        ty: Type::I64,
                        first: *first,
                        text: false,
                        array: false,
                        reference: false,
                    }),
                    (Ty::Bool, Source::Int(first)) => Ok(Cell {
                        ty: Type::I32,
                        first: *first,
                        text: false,
                        array: false,
                        reference: false,
                    }),
                    // Without a first value it stays empty until the start step.
                    (Ty::Array(_), _) => Ok(Cell {
                        ty: Type::I64,
                        first: 0,
                        text: false,
                        array: true,
                        reference: false,
                    }),
                    (Ty::Text, Source::Text(first)) => {
                        if !first.is_empty() {
                            first_texts.push((at, first.clone()));
                        }
                        Ok(Cell {
                            ty: Type::I64,
                            first: 0,
                            text: true,
                            array: false,
                            reference: false,
                        })
                    }
                    _ => unsupported(&format!("this state field of an actor that replies ({})", field.name)),
                });
            let protocol = signature.generic.as_ref().and_then(|generic| generic.protocols.first());
            let protocol = protocol.ok_or("E_NOMINAL_ATTOASSEMBLY_ACTORS: an actor without messages")?;
            let reply = Mail::of(widths, met, &[protocol.reply], "a reply")?;
            if reply.sent().any(|reference| reference) {
                return unsupported("a reply that holds a reference to an actor");
            }
            (
                fields.collect::<Result<Vec<_>, _>>()?,
                Ty::Class(protocol.message),
                reply,
                function::Callee::Receive(signature.function),
                signature.init.map(|init| {
                    let function = &program.functions[init];
                    let types = function.local_types[..function.parameters].to_vec();
                    (function::Callee::Begin(init), types)
                }),
            )
        }
        ActorKind::Mail(mail) => {
            let hooks = &program.mail_actors[mail];
            let start = start_types(program, mail, widths);
            let state = match start {
                Some(_) => cells(program, mail, widths)?,
                None => first_state(program, mail, widths)?,
            };
            let message = program.tasks[hooks.receive].captures[0].1;
            let start = start.map(|types| (function::Callee::Start(hooks.start), types));
            (state, message, Mail::default(), function::Callee::Hook(hooks.receive), start)
        }
    };
    let kinds =
        (program.actor_interfaces.iter().enumerate()).filter_map(|(kind, actor)| matches!(actor.kind, ActorKind::Mail(_)).then_some(kind));
    let mut module = Module {
        program,
        limits,
        widths,
        errors,
        met,
        kinds: kinds.collect(),
        message: Mail::of(widths, met, &[message], "a message")?,
        reply,
        state,
        first_texts,
        arrays: false,
        slots: 0,
        start: None,
        starts_again: signature.starts_again,
        functions: Vec::new(),
        known: BTreeMap::new(),
        open: Vec::new(),
        starting: false,
    };
    if module.has_references() {
        module.text()?;
    }
    if module.message.has_tail() || module.reply.has_tail() || module.has_text_state() {
        module.text()?;
    }
    if let Some((callee, types)) = start {
        let arguments = Mail::of(widths, met, &types, "an argument of init")?;
        if arguments.has_tail() {
            module.text()?;
        }
        module.starting = true;
        module.start = Some((module.start_step(callee, &arguments)?, arguments));
        module.starting = false;
    }
    module.function(entry)?;
    if module.has_references() {
        met.holders.set(module.slots);
    }
    // Turns overlap only where nothing is shared: the actor slots and the state are. And one has to be first.
    let serial = signature.serial || !module.state.is_empty() || module.slots > 0 || module.start.is_some();
    let started = module.start.as_ref().map_or(0, |(step, _)| step.steps().all);
    let steps = started + module.functions.last().map_or(0, |entry| entry.steps().all);
    Ok(Actor {
        steps,
        name: interface.name.clone(),
        message: message_type.name.clone(),
        reply: interface.replies.first().map(|reply| reply.name.clone()),
        message_words: module.message.described(widths),
        start_words: module.start.as_ref().map(|(_, arguments)| arguments.described(widths)),
        reply_words: module.reply.described(widths),
        module: module.assemble(serial)?,
    })
}

/// A cell for each state field of a general actor, and for an enum with fields one for each of its words.
fn cells(program: &Program, mail: usize, widths: &Widths) -> Result<Vec<Cell>, String> {
    let kinds = program.mail_actors[mail].state_kinds.iter();
    let cells = kinds
        .map(|kind| match primitive(*kind as u32) {
            Some(ty) => Ok(Cell {
                ty,
                first: 0,
                text: *kind == 3,
                array: false,
                reference: false,
            }),
            None if *kind == 4 => Ok(Cell {
                ty: Type::I64,
                first: 0,
                text: false,
                array: true,
                reference: false,
            }),
            None => unsupported("a state field that is not an int, bool, String or array of numbers"),
        })
        .collect::<Result<Vec<Cell>, String>>();
    let mut cells = cells?;
    // The checker counts a reference as a number.
    let signature = program.actors.iter().filter(|actor| actor.mail.is_some()).nth(mail);
    let fields = signature.ok_or("E_NOMINAL_ATTOASSEMBLY_ACTORS")?.fields.iter();
    let words: Vec<Ty> = fields.flat_map(|field| widths.words(field.ty)).collect();
    if words.iter().any(|word| matches!(word, Ty::ActorRef(_))) {
        if words.len() != cells.len() {
            return unsupported("a state with references to actors and with such fields");
        }
        for (cell, _) in cells.iter_mut().zip(words).filter(|(_, word)| matches!(word, Ty::ActorRef(_))) {
            (cell.ty, cell.reference) = (Type::I32, true);
        }
    }
    Ok(cells)
}

/// The types of the arguments of `init`, if the actor needs a start step.
fn start_types(program: &Program, mail: usize, widths: &Widths) -> Option<Vec<Ty>> {
    let captures = &program.tasks[program.mail_actors[mail].start].captures;
    let needed = !captures.is_empty() || first_state(program, mail, widths).is_err();
    needed.then(|| captures.iter().map(|(_, ty)| *ty).collect())
}

/// A general actor gives its fields their first values in its start hook. Only constants can become part of the code.
fn first_state(program: &Program, mail: usize, widths: &Widths) -> Result<Vec<Cell>, String> {
    let hooks = &program.mail_actors[mail];
    let mut state = cells(program, mail, widths)?;
    let body = program.tasks[hooks.start].function.body.as_slice();
    let body = match body {
        [first @ .., Instruction::Return(None)] => first,
        body => body,
    };
    let defaults = match body {
        [] => [].as_slice(),
        [Instruction::If(Source::Cli(CliOp::MailRestarted, _), yes, first)] if yes.is_empty() => first.as_slice(),
        _ => return unsupported("init or on_start"),
    };
    for default in defaults {
        let Instruction::Eval(default) = default else {
            return unsupported("init or on_start");
        };
        first_values(default, &mut state)?;
    }
    Ok(state)
}

/// What one field starts with. An enum with fields has a cell for its case and for each place that its cases share.
fn first_values(default: &Source, state: &mut [Cell]) -> Result<(), String> {
    const WHAT: &str = "a first value of a state field that is not a constant";
    let computed = || unsupported(WHAT);
    // An `Option` can only start as `None`, and its cells are 0 then, as every cell is that has no first value.
    if let Source::Block(code, _) = default
        && let [Instruction::Let(_, Source::Sum(_, 0, None)), Instruction::If(..)] = code.as_slice()
    {
        return Ok(());
    }
    let (cells, writes) = match default {
        Source::Cli(..) => (None, vec![default]),
        Source::Block(code, last) => {
            let [Instruction::Let(local, value), writes @ ..] = code.as_slice() else {
                return computed();
            };
            // Every array begins empty.
            let nothing = |value: &Source| matches!(value, Source::ArrayNew(values) if values.is_empty());
            let assigns = |write: &Instruction| matches!(write, Instruction::Eval(Source::Cli(CliOp::MailStateAssign(_), _)));
            if writes.iter().all(assigns) && !writes.is_empty() {
                return match value {
                    Source::New(_, _, arrays) if arrays.iter().all(nothing) => Ok(()),
                    value if nothing(value) => Ok(()),
                    _ => computed(),
                };
            }
            let Source::Product(_, cells) = value else { return computed() };
            let writes = writes.iter().map(|write| match write {
                Instruction::Eval(write) => Ok(write),
                _ => unsupported(WHAT),
            });
            let writes = writes.chain([Ok(last.as_ref())]).collect::<Result<Vec<&Source>, _>>()?;
            (Some((*local, cells)), writes)
        }
        _ => return unsupported("init or on_start"),
    };
    for write in writes {
        let Source::Cli(CliOp::MailStateSet(index), values) = write else {
            return unsupported("init or on_start");
        };
        let value = match (values.as_slice(), cells) {
            ([Source::ProductIndex(_, _, record, at)], Some((local, cells))) => match (record.as_ref(), at.as_ref()) {
                (Source::Local(known), Source::Int(at)) if *known == local => &cells[*at as usize],
                _ => return computed(),
            },
            ([value], _) => value,
            _ => return computed(),
        };
        match value {
            Source::Int(first) => state[*index].first = *first,
            Source::Text(text) if text.is_empty() => {}
            _ => return computed(),
        }
    }
    Ok(())
}

impl Module<'_> {
    /// Says that there are strings. Without memory for them that is an error.
    pub(crate) fn text(&self) -> Result<(), String> {
        self.met.text.set(true);
        if self.limits.is_some() {
            Ok(())
        } else {
            unsupported("a string without memory")
        }
    }

    pub(crate) fn has_text_state(&self) -> bool {
        self.state.iter().any(|cell| cell.text || cell.array)
    }

    /// A word of the state behind the fields: 0 if nothing ever looked at the strings, 2 once a turn has changed one, and 1
    /// when that is stored.
    pub(crate) fn text_mark(&self) -> usize {
        self.state.len()
    }

    pub(crate) fn has_references(&self) -> bool {
        self.state.iter().any(|cell| cell.reference)
    }

    /// The word with the slot that such a place uses now. They come behind all others, and nobody reads them in a later turn.
    pub(crate) fn holder(&self, place: usize) -> usize {
        self.state.len() + usize::from(self.has_text_state()) + place - 1
    }

    /// The word of the state with this array.
    pub(crate) fn array_cell(&self, array: usize) -> usize {
        let mut cells = self.state.iter().enumerate().filter(|(_, cell)| cell.array);
        cells.nth(array).expect("an array in the state").0
    }

    /// What a general actor of the program takes.
    pub(crate) fn mail_message(&self, actor: usize) -> Result<Mail, String> {
        let hooks = &self.program.mail_actors[actor];
        if hooks.messages.len() != 1 {
            return unsupported("an actor with more than one message type");
        }
        Mail::of(
            self.widths,
            self.met,
            &[self.program.tasks[hooks.receive].captures[0].1],
            "a message",
        )
    }

    /// What a general actor is started with, if it has a start step.
    pub(crate) fn mail_start(&self, actor: usize) -> Result<Option<Mail>, String> {
        let types = start_types(self.program, actor, self.widths);
        types
            .map(|types| Mail::of(self.widths, self.met, &types, "an argument of init"))
            .transpose()
    }

    /// A slot that nothing else uses.
    pub(crate) fn slot(&mut self) -> Result<usize, String> {
        self.slots += 1;
        // One for each reference of the state too, so that a place always finds a free slot.
        let needed = self.slots + self.state.iter().filter(|cell| cell.reference).count();
        if needed > MAX_SLOTS {
            return limit("places that start, receive or keep an actor", needed, MAX_SLOTS);
        }
        Ok(self.slots)
    }

    pub(crate) fn ty(&self, ty: Ty) -> Option<Type> {
        match ty {
            // An array is where its header lies.
            Ty::Text | Ty::Array(_) => self.text().ok().map(|()| Type::I64),
            // An enum without fields is the number of its case.
            Ty::Int | Ty::Enum(_) => Some(Type::I64),
            // What a function returns of one comes last. No local holds one.
            Ty::Option(_) | Ty::Result(_) | Ty::Data(_) => Some(Type::I64),
            // A reference is the number of the slot that holds it.
            Ty::Bool | Ty::ActorRef(_) => Some(Type::I32),
            // An object with one value is that value.
            Ty::Class(_) => match self.widths.words(ty).as_slice() {
                [Ty::Class(_)] => None,
                [word] => self.ty(*word),
                _ => Some(Type::I64),
            },
            Ty::Error | Ty::ErrorClass(_) => self.met.errors().unwrap_or(None),
            _ => None,
        }
    }

    fn assemble(self, serial: bool) -> Result<Vec<u8>, String> {
        let holders = if self.has_references() { self.slots } else { 0 };
        let kept = 8 * (self.state.len() + usize::from(self.has_text_state()) + holders);
        if kept > MAX_KEPT {
            return limit("bytes of state", kept, MAX_KEPT);
        }
        let (entry, called) = self.functions.split_last().expect("the entry");
        let start = self.start.as_ref().map(|(step, _)| step);
        let functions: Vec<&Compiled> = called.iter().chain(start).chain([entry]).collect();
        let (most_functions, most_steps) = match self.limits {
            Some(_) => (MAX_FUNCTIONS_WITH_MEMORY, MAX_STEPS_WITH_MEMORY),
            None => (MAX_FUNCTIONS, MAX_STEPS),
        };
        if functions.len() > most_functions {
            return limit("functions that the actor uses", functions.len(), most_functions);
        }
        let log2 = |bytes: usize| bytes.ilog2() as u8;
        let (version, memory) = match self.limits {
            Some(limits) => (9, limits.turn),
            None => (8, kept.next_power_of_two().max(256)),
        };
        let mut out = b"ATAB".to_vec();
        out.extend([version, log2(memory), u8::from(serial)]);
        out.extend((kept as u16).to_le_bytes());
        if let Some(limits) = self.limits {
            out.push(if self.has_text_state() { log2(limits.state) } else { 0 });
            out.push(u8::from(self.message.has_tail()) | u8::from(self.reply.has_tail()) << 1);
        }
        out.extend(function::shape(&self.message));
        match (&self.start, self.limits) {
            (None, _) => out.push(0),
            (Some((_, arguments)), Some(limits)) if arguments.has_tail() => {
                out.push(2);
                out.extend(function::shape(arguments));
                out.push(log2(limits.start));
            }
            (Some((_, arguments)), _) => {
                out.push(1);
                out.extend(function::shape(arguments));
            }
        }
        out.push(functions.len() as u8);
        for function in functions {
            let steps = function.steps();
            for (what, needed, most) in [
                ("steps of one function with its calls expanded", steps.all, most_steps),
                (
                    "steps of one function that send to actors, start or stop them",
                    steps.slots,
                    MAX_SLOT_STEPS,
                ),
            ] {
                if needed > most {
                    return limit(what, needed, most);
                }
            }
            if function.height > MAX_HEIGHT {
                return limit("values on the stack", function.height, MAX_HEIGHT);
            }
            out.extend([function.parameters.len() as u8, function.locals.len() as u8]);
            out.extend(function.parameters.iter().chain(&function.locals).map(|ty| ty.tag()));
            out.push(function.results.len() as u8);
            out.extend(function.results.iter().map(|ty| ty.tag()));
            out.push(u8::from(function.host));
            out.extend_from_slice(&function.code.bytes);
            out.push(END);
        }
        if out.len() > 65536 {
            return limit("bytes of code", out.len(), 65536);
        }
        Ok(out)
    }
}

impl Compiled {
    /// As the validator counts them: a set for each parameter, and a constant and a set for each local.
    pub(crate) fn steps(&self) -> Steps {
        let mut steps = self.code.steps;
        steps.all += self.parameters.len() + 2 * self.locals.len();
        steps
    }
}
