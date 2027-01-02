//! AttoAssembly for the actors of a checked Atto program.
//!
//! `atto-nominal-source` reads and checks the program, with the same rules as the Cranelift and LLVM compilers; this
//! crate only writes code. Every actor becomes one version 8 module, which an AttoAssembly backend compiles to native
//! code for a tenant VM. What a module cannot express is refused by name.
//!
//! An `int` is an i64 and a `bool` an i32. A message, a reply and what an actor is started with are words: an i64 for each
//! int and bool and for the case of an enum or `Option`, and a reference for each `ActorRef`. An object has the words of
//! its fields, in order. The module says how many there are and which are references.
//!
//! State fields lie in the kept part of the memory, eight bytes each. The memory of a new actor is zero, so each field
//! is stored combined with its first value by exclusive or. Then no turn has to find out whether it is the first. An actor
//! with `init`, `on_start` or a first value that has to be computed gets a start step instead.
mod code;
mod copies;
mod function;
mod sums;

pub use code::{Type, listing};

use atto_nominal_source::{ActorInterface, ActorKind, CliOp, Instruction, Program, Ty, Value as Source};
use code::{Code, END};
use std::collections::BTreeMap;

const VERSION: u8 = 8;
const MAX_FUNCTIONS: usize = 16;
pub(crate) const MAX_LOCALS: usize = 64;
pub(crate) const MAX_BLOCKS: usize = 32;
const MAX_STEPS: usize = 4096;
const MAX_HEIGHT: usize = 256;
const MAX_KEPT: usize = 4096;
const MAX_WORDS: usize = 16;
/// Slot 0 stays empty, for a reference that is not there, so there is one less than the format has.
const MAX_SLOTS: usize = 15;

/// One actor of the program. Its position in the list is the kind that other actors start it by.
pub struct Actor {
    pub name: String,
    pub module: Vec<u8>,
    /// Names of the message type and, for an actor that replies, of the reply type.
    pub message: String,
    pub reply: Option<String>,
    /// The words of a message, of what the actor is started with if it has a start step, and of a reply.
    pub message_words: Vec<Word>,
    pub start_words: Option<Vec<Word>>,
    pub reply_words: usize,
}

/// What a word of a message is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Word {
    /// An int, a bool as 0 or 1, or the number of a case.
    Number,
    Actor,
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
    let interfaces = &program.actor_interfaces;
    if interfaces.len() != program.actors.len() {
        return unsupported("an actor that streams or serves HTTP");
    }
    if interfaces.is_empty() {
        return Err("E_NOMINAL_ATTOASSEMBLY_ACTORS: the program declares no actor".into());
    }
    (interfaces.iter())
        .map(|interface| actor(program, interface).map_err(|error| format!("{error} (in actor {})", interface.name)))
        .collect()
}

fn primitive(kind: u32) -> Option<Type> {
    match kind {
        1 => Some(Type::I64),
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
    pub fn of(program: &Program, types: &[Ty], what: &str) -> Result<Mail, String> {
        let mut mail = Mail::default();
        for ty in types {
            let first = mail.words.len();
            for (word, when) in program.widths.references(*ty) {
                let when = when.iter().map(|(word, case)| (first + word, *case)).collect();
                match mail.mixed.iter_mut().find(|(known, _)| *known == first + word) {
                    Some((_, all)) => all.push(when),
                    None => mail.mixed.push((first + word, vec![when])),
                }
            }
            mail.words.extend(program.widths.words(*ty));
            mail.values.push(mail.words.len() - first);
        }
        mail.mixed.sort();
        for (word, _) in &mail.mixed {
            mail.words[*word] = Ty::Int;
        }
        if let Some(word) = mail
            .words
            .iter()
            .find(|word| !matches!(word, Ty::Int | Ty::Bool | Ty::Enum(_) | Ty::ActorRef(_)))
        {
            return unsupported(&format!("{what} that holds {}", function::type_name(*word)));
        }
        let count = mail.words.len() + mail.mixed.len();
        if count > MAX_WORDS {
            return limit(&format!("values in {what}"), count, MAX_WORDS);
        }
        Ok(mail)
    }

    /// The words of the message, and whether each is a reference.
    pub fn sent(&self) -> impl Iterator<Item = bool> {
        let words = self.words.iter().map(|word| matches!(word, Ty::ActorRef(_)));
        words.chain(self.mixed.iter().map(|_| true))
    }
}

/// A state field and the value it starts with.
#[derive(Clone, Copy)]
pub(crate) struct Cell {
    pub ty: Type,
    pub first: i64,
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
}

/// The module being written: one actor and the functions it reaches.
pub(crate) struct Module<'a> {
    pub program: &'a Program,
    /// Number of each kind of general actor.
    pub kinds: Vec<usize>,
    pub message: Mail,
    pub reply: Mail,
    pub state: Vec<Cell>,
    /// How many actor slots the turns use.
    pub slots: usize,
    /// The step that starts the actor, and the words that it takes.
    pub start: Option<(Compiled, Mail)>,
    pub functions: Vec<Compiled>,
    pub known: BTreeMap<function::Callee, usize>,
    /// Functions being written, to notice recursion.
    pub open: Vec<usize>,
}

fn actor(program: &Program, interface: &ActorInterface) -> Result<Actor, String> {
    // The host has nowhere to keep such a state, and an actor that only looks saved would lose it without a word.
    if let ActorKind::Mail(mail) = interface.kind {
        let mail = &program.mail_actors[mail];
        if mail.outputs {
            return unsupported("self.send");
        }
        if mail.hosted {
            return unsupported("a durable actor");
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
        let kept = |word: &Ty| matches!(word, Ty::Int | Ty::Bool | Ty::Enum(_));
        if let Some(word) = program.widths.words(field.ty).iter().find(|word| !kept(word)) {
            return unsupported(&format!("a state field that holds {} ({})", function::type_name(*word), field.name));
        }
    }
    let (state, message, reply, entry, start) = match interface.kind {
        ActorKind::Request => {
            if signature.init.is_some() {
                return unsupported("init or on_start of an actor that replies");
            }
            let fields = signature.fields.iter().map(|field| match (field.ty, &field.initial) {
                (Ty::Int | Ty::Enum(_), Source::Int(first)) => Ok(Cell {
                    ty: Type::I64,
                    first: *first,
                }),
                (Ty::Bool, Source::Int(first)) => Ok(Cell {
                    ty: Type::I32,
                    first: *first,
                }),
                _ => unsupported(&format!("this state field of an actor that replies ({})", field.name)),
            });
            let protocol = signature.generic.as_ref().and_then(|generic| generic.protocols.first());
            let protocol = protocol.ok_or("E_NOMINAL_ATTOASSEMBLY_ACTORS: an actor without messages")?;
            let reply = Mail::of(program, &[protocol.reply], "a reply")?;
            if reply.sent().any(|reference| reference) {
                return unsupported("a reply that holds a reference to an actor");
            }
            (
                fields.collect::<Result<Vec<_>, _>>()?,
                Ty::Class(protocol.message),
                reply,
                function::Callee::Receive(signature.function),
                None,
            )
        }
        ActorKind::Mail(mail) => {
            let hooks = &program.mail_actors[mail];
            let start = start_types(program, mail);
            let state = match start {
                Some(_) => cells(program, mail)?,
                None => first_state(program, mail)?,
            };
            let message = program.tasks[hooks.receive].captures[0].1;
            let start = start.map(|types| (hooks.start, types));
            (state, message, Mail::default(), function::Callee::Hook(hooks.receive), start)
        }
    };
    let kinds =
        (program.actor_interfaces.iter().enumerate()).filter_map(|(kind, actor)| matches!(actor.kind, ActorKind::Mail(_)).then_some(kind));
    let mut module = Module {
        program,
        kinds: kinds.collect(),
        message: Mail::of(program, &[message], "a message")?,
        reply,
        state,
        slots: 0,
        start: None,
        functions: Vec::new(),
        known: BTreeMap::new(),
        open: Vec::new(),
    };
    if let Some((task, types)) = start {
        let arguments = Mail::of(program, &types, "an argument of init")?;
        module.start = Some((module.start_step(task, &arguments)?, arguments));
    }
    module.function(entry)?;
    // Turns overlap only where nothing is shared: the actor slots are, like all of the memory. And one has to be first.
    let serial = signature.serial || !module.state.is_empty() || module.slots > 0 || module.start.is_some();
    let of = |mail: &Mail| {
        let word = |reference| if reference { Word::Actor } else { Word::Number };
        mail.sent().map(word).collect()
    };
    Ok(Actor {
        name: interface.name.clone(),
        message: message_type.name.clone(),
        reply: interface.replies.first().map(|reply| reply.name.clone()),
        message_words: of(&module.message),
        start_words: module.start.as_ref().map(|(_, arguments)| of(arguments)),
        reply_words: module.reply.words.len(),
        module: module.assemble(serial)?,
    })
}

/// A cell for each state field of a general actor, and for an enum with fields one for each of its words.
fn cells(program: &Program, mail: usize) -> Result<Vec<Cell>, String> {
    let kinds = program.mail_actors[mail].state_kinds.iter();
    kinds
        .map(|kind| match primitive(*kind as u32) {
            Some(ty) => Ok(Cell { ty, first: 0 }),
            None => unsupported("a state field that is not an int or bool"),
        })
        .collect()
}

/// The types of the arguments of `init`, if the actor needs a start step.
fn start_types(program: &Program, mail: usize) -> Option<Vec<Ty>> {
    let captures = &program.tasks[program.mail_actors[mail].start].captures;
    let needed = !captures.is_empty() || first_state(program, mail).is_err();
    needed.then(|| captures.iter().map(|(_, ty)| *ty).collect())
}

/// A general actor gives its fields their first values in its start hook. Only constants can become part of the code.
fn first_state(program: &Program, mail: usize) -> Result<Vec<Cell>, String> {
    let hooks = &program.mail_actors[mail];
    let mut state = cells(program, mail)?;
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
        let Source::Int(first) = value else { return computed() };
        state[*index].first = *first;
    }
    Ok(())
}

impl Module<'_> {
    /// What a general actor of the program takes.
    pub(crate) fn mail_message(&self, actor: usize) -> Result<Mail, String> {
        let hooks = &self.program.mail_actors[actor];
        if hooks.messages.len() != 1 {
            return unsupported("an actor with more than one message type");
        }
        Mail::of(self.program, &[self.program.tasks[hooks.receive].captures[0].1], "a message")
    }

    /// What a general actor is started with, if it has a start step.
    pub(crate) fn mail_start(&self, actor: usize) -> Result<Option<Mail>, String> {
        let types = start_types(self.program, actor);
        types.map(|types| Mail::of(self.program, &types, "an argument of init")).transpose()
    }

    /// A slot that nothing else uses.
    pub(crate) fn slot(&mut self) -> Result<usize, String> {
        self.slots += 1;
        if self.slots > MAX_SLOTS {
            return limit("places that start or receive an actor", self.slots, MAX_SLOTS);
        }
        Ok(self.slots)
    }

    pub(crate) fn ty(&self, ty: Ty) -> Option<Type> {
        match ty {
            // An enum without fields is the number of its case.
            Ty::Int | Ty::Enum(_) => Some(Type::I64),
            // What a function returns of one comes last. No local holds one.
            Ty::Option(_) | Ty::Result(_) | Ty::Data(_) => Some(Type::I64),
            // A reference is the number of the slot that holds it.
            Ty::Bool | Ty::ActorRef(_) => Some(Type::I32),
            // An object with one value is that value.
            Ty::Class(_) => match self.program.widths.words(ty).as_slice() {
                [Ty::Class(_)] => None,
                [word] => self.ty(*word),
                _ => Some(Type::I64),
            },
            _ => None,
        }
    }

    fn assemble(self, serial: bool) -> Result<Vec<u8>, String> {
        let kept = 8 * self.state.len();
        if kept > MAX_KEPT {
            return limit("bytes of state", kept, MAX_KEPT);
        }
        let (entry, called) = self.functions.split_last().expect("the entry");
        let start = self.start.as_ref().map(|(step, _)| step);
        let functions: Vec<&Compiled> = called.iter().chain(start).chain([entry]).collect();
        if functions.len() > MAX_FUNCTIONS {
            return limit("functions that the actor uses", functions.len(), MAX_FUNCTIONS);
        }
        let memory = kept.next_power_of_two().max(256).ilog2() as u8;
        let mut out = b"ATAB".to_vec();
        out.extend([VERSION, memory, u8::from(serial)]);
        out.extend((kept as u16).to_le_bytes());
        out.extend(function::shape(&self.message));
        out.push(u8::from(start.is_some()));
        out.extend(self.start.iter().flat_map(|(_, arguments)| function::shape(arguments)));
        out.push(functions.len() as u8);
        for function in functions {
            if function.steps() > MAX_STEPS {
                return limit("steps of one function with its calls expanded", function.steps(), MAX_STEPS);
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
    pub(crate) fn steps(&self) -> usize {
        self.parameters.len() + 2 * self.locals.len() + self.code.steps
    }
}
