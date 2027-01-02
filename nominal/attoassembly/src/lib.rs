//! AttoAssembly for the actors of a checked Atto program.
//!
//! `atto-nominal-source` reads and checks the program, with the same rules as the Cranelift and LLVM compilers; this
//! crate only writes code. Every actor becomes one version 7 module, which an AttoAssembly backend compiles to native
//! code for a tenant VM. What a module cannot express is refused by name.
//!
//! An `int` is an i64 and a `bool` an i32. A class with a single field is that field, and this is how messages and
//! replies travel: eight little-endian bytes for an int, four for a bool.
//!
//! State fields lie in the kept part of the memory, eight bytes each. The memory of a new actor is zero, so each field
//! is stored combined with its first value by exclusive or. Then no turn has to find out whether it is the first.
mod code;
mod copies;
mod function;
mod sums;

pub use code::{Type, listing};

use atto_nominal_source::{ActorInterface, ActorKind, ActorValueLayout, CliOp, Instruction, Program, Ty, Value as Source};
use code::{Code, END};
use std::collections::BTreeMap;

const VERSION: u8 = 7;
const MAX_FUNCTIONS: usize = 16;
pub(crate) const MAX_LOCALS: usize = 16;
pub(crate) const MAX_BLOCKS: usize = 32;
const MAX_STEPS: usize = 4096;
const MAX_HEIGHT: usize = 256;
const MAX_KEPT: usize = 4096;
pub(crate) const MAX_SLOTS: usize = 16;

/// One actor of the program. Its position in the list is the kind that other actors start it by.
pub struct Actor {
    pub name: String,
    pub module: Vec<u8>,
    /// Names of the message type and, for an actor that replies, of the reply type.
    pub message: String,
    pub reply: Option<String>,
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
    let records = records(interfaces);
    (interfaces.iter())
        .map(|interface| actor(program, &records, interface).map_err(|error| format!("{error} (in actor {})", interface.name)))
        .collect()
}

/// Classes with a single int or bool, by class. They are that int or bool.
fn records(interfaces: &[ActorInterface]) -> BTreeMap<usize, Type> {
    let layouts = interfaces.iter().flat_map(|actor| {
        let named = actor.messages.iter().chain(&actor.replies).chain(actor.state.iter().flatten());
        named.map(|ty| &ty.layout)
    });
    let mut records = BTreeMap::new();
    for layout in layouts {
        for node in &layout.nodes {
            if (node.kind, node.child_count) == (4, 1)
                && let Some(ty) = field(layout, node.child_begin)
            {
                records.insert(node.schema as usize - 1, ty);
            }
        }
    }
    records
}

fn field(layout: &ActorValueLayout, edge: u64) -> Option<Type> {
    primitive(layout.nodes[layout.edges[edge as usize] as usize].kind)
}

fn primitive(kind: u32) -> Option<Type> {
    match kind {
        1 => Some(Type::I64),
        2 => Some(Type::I32),
        _ => None,
    }
}

/// The type of a message, reply or state field.
fn scalar(layout: &ActorValueLayout, what: &str) -> Result<Type, String> {
    let root = &layout.nodes[layout.root as usize];
    let ty = match (root.kind, root.child_count) {
        (4, 1) => field(layout, root.child_begin),
        (kind, _) => primitive(kind),
    };
    ty.map_or_else(|| unsupported(&format!("{what} that is not one int or bool")), Ok)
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
    pub result: Type,
    pub code: Code,
    pub height: usize,
    pub host: bool,
    /// It tells its caller when it threw.
    pub throws: bool,
    /// How many words of what it returns it leaves in memory.
    pub tells: usize,
}

/// The module being written: one actor and the functions it reaches.
pub(crate) struct Module<'a> {
    pub program: &'a Program,
    pub records: &'a BTreeMap<usize, Type>,
    /// Number of each kind of general actor.
    pub kinds: Vec<usize>,
    pub message: Type,
    pub state: Vec<Cell>,
    pub slots: usize,
    pub functions: Vec<Compiled>,
    pub known: BTreeMap<function::Callee, usize>,
    /// Functions being written, to notice recursion.
    pub open: Vec<usize>,
}

fn actor(program: &Program, records: &BTreeMap<usize, Type>, interface: &ActorInterface) -> Result<Actor, String> {
    let signature = &program.actors[interface.actor];
    if signature.retire.is_some() {
        return unsupported("tear_down");
    }
    if !interface.init.is_empty() {
        return unsupported("init with arguments");
    }
    let [message] = interface.messages.as_slice() else {
        return unsupported("an actor with more than one message type");
    };
    let (state, entry) = match interface.kind {
        ActorKind::Request => {
            if signature.init.is_some() {
                return unsupported("init");
            }
            let fields = interface.state.iter().zip(&signature.fields).map(|(ty, field)| {
                let what = format!("state field {}", field.name);
                let Some(ty) = ty else { return unsupported(&what) };
                let Source::Int(first) = field.initial else {
                    return unsupported(&format!("the first value of {what}"));
                };
                Ok(Cell {
                    ty: scalar(&ty.layout, &what)?,
                    first,
                })
            });
            (
                fields.collect::<Result<Vec<_>, _>>()?,
                function::Callee::Receive(signature.function),
            )
        }
        ActorKind::Mail(mail) => {
            let hooks = &program.mail_actors[mail];
            (first_state(program, mail)?, function::Callee::Hook(hooks.receive))
        }
    };
    let kinds =
        (program.actor_interfaces.iter().enumerate()).filter_map(|(kind, actor)| matches!(actor.kind, ActorKind::Mail(_)).then_some(kind));
    let mut module = Module {
        program,
        records,
        kinds: kinds.collect(),
        message: scalar(&message.layout, "a message")?,
        state,
        slots: 0,
        functions: Vec::new(),
        known: BTreeMap::new(),
        open: Vec::new(),
    };
    let reply = interface
        .replies
        .first()
        .map(|reply| scalar(&reply.layout, "a reply"))
        .transpose()?;
    module.function(entry, reply)?;
    // Turns overlap only where nothing is shared: the actor slots are, like all of the memory.
    let serial = signature.serial || !module.state.is_empty() || module.slots > 0 || module.answers_in_memory();
    Ok(Actor {
        name: interface.name.clone(),
        module: module.assemble(serial)?,
        message: message.name.clone(),
        reply: interface.replies.first().map(|reply| reply.name.clone()),
    })
}

/// A general actor gives its fields their first values in its start hook. Only constants can become part of the code.
fn first_state(program: &Program, mail: usize) -> Result<Vec<Cell>, String> {
    let hooks = &program.mail_actors[mail];
    let mut state = (hooks.state_kinds.iter())
        .map(|kind| match primitive(*kind as u32) {
            Some(ty) => Ok(Cell { ty, first: 0 }),
            None => unsupported("a state field that is not an int or bool"),
        })
        .collect::<Result<Vec<_>, _>>()?;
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
    pub(crate) fn mail_message(&self, actor: usize) -> Result<Type, String> {
        let of = |interface: &&ActorInterface| matches!(interface.kind, ActorKind::Mail(mail) if mail == actor);
        match self
            .program
            .actor_interfaces
            .iter()
            .find(of)
            .map(|interface| interface.messages.as_slice())
        {
            Some([message]) => scalar(&message.layout, "a message"),
            _ => unsupported("an actor with more than one message type"),
        }
    }

    /// Where a function that throws says so, behind the state. Nothing reads it in another turn.
    pub(crate) fn thrown(&self) -> code::Value {
        code::Value::constant(Type::I32, 8 * self.state.len() as i64)
    }

    /// Where a function leaves this word of an enum, `Option` or `Result`. The caller reads it at once.
    pub(crate) fn returned(&self, word: usize) -> code::Value {
        code::Value::constant(Type::I32, 8 * (self.state.len() + 1 + word) as i64)
    }

    fn answers_in_memory(&self) -> bool {
        self.functions.iter().any(|function| function.throws || function.tells > 0)
    }

    pub(crate) fn ty(&self, ty: Ty) -> Option<Type> {
        match ty {
            // An enum without fields is the number of its case.
            Ty::Int | Ty::Enum(_) => Some(Type::I64),
            // What a function returns of one. No local holds one.
            Ty::Option(_) | Ty::Result(_) | Ty::Data(_) => Some(Type::I64),
            // A reference is the number of the slot that holds it.
            Ty::Bool | Ty::ActorRef(_) => Some(Type::I32),
            Ty::Class(class) => self.records.get(&class).copied(),
            _ => None,
        }
    }

    fn assemble(self, serial: bool) -> Result<Vec<u8>, String> {
        let kept = 8 * self.state.len();
        if kept > MAX_KEPT {
            return limit("bytes of state", kept, MAX_KEPT);
        }
        if self.functions.len() > MAX_FUNCTIONS {
            return limit("functions that the actor uses", self.functions.len(), MAX_FUNCTIONS);
        }
        let words = self.functions.iter().map(|function| function.tells).max().unwrap_or(0);
        let memory = (kept + 8 + 8 * words.max(1)).next_power_of_two().max(256).ilog2() as u8;
        let mut out = b"ATAB".to_vec();
        out.extend([VERSION, memory, u8::from(serial), self.message.tag()]);
        out.extend((kept as u16).to_le_bytes());
        out.push(self.functions.len() as u8);
        for function in &self.functions {
            if function.steps() > MAX_STEPS {
                return limit("steps of one function with its calls expanded", function.steps(), MAX_STEPS);
            }
            if function.height > MAX_HEIGHT {
                return limit("values on the stack", function.height, MAX_HEIGHT);
            }
            out.extend([function.parameters.len() as u8, function.locals.len() as u8]);
            out.extend(function.parameters.iter().chain(&function.locals).map(|ty| ty.tag()));
            out.extend([function.result.tag(), u8::from(function.host)]);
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
