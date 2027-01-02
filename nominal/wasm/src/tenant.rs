//! Actors for a tenant VM: one module, in which every instance is one actor.
//!
//! The host runs an actor one turn at a time. Each actor type is a kind, numbered in source order, and a `main` that
//! does not suspend is one more kind after them. For kind `n` the module exports
//!
//! ```text
//! atto_turn_n(input, length, output, capacity, turn) -> i64
//! ```
//!
//! which takes one message and returns the length of its reply, or a negative number. `turn` counts the turns this
//! actor was ever given, from 1, and those that failed count too. Messages and replies are the
//! frames of `codec`; a general actor replies with nothing. An actor with `init` arguments has to get those first, as
//! one frame. The single byte nil is no message: an actor that starts another one sends it, so that the other starts.
//!
//! The first turn of every instance has length 0. It runs the start hook, unless that waits for arguments. It is a turn
//! of its own, so that a message that fails later does not undo what the hook wrote.
//!
//! What an actor keeps between turns is not the memory of the turn before. After every turn its state is written out
//! to one block of at most `state_bytes`, and the next turn starts with empty memory and reads the block again. So
//! nothing a turn allocates outlives it, and a host that keeps a copy of the block outside the actor's memory can
//! restart the actor: it makes a new instance, puts the copy at `atto_state_at()` and calls `atto_restore(length)`.
//!
//! The same lets a host give a running actor another version of its code: it calls `atto_restore` on an instance of the
//! new module, and leaves out the turn of length 0, so that the start hook does not run again. Both modules must have the
//! same `state` line for the actor, and the same messages.
//!
//! If the `state` lines differ, the block has to be rewritten first. For kind `n` the module exports
//!
//! ```text
//! atto_migrate_n(input, length)
//! ```
//!
//! which the host calls after `atto_restore`, in an instance that it uses for nothing else. Afterwards the block is what
//! the other version reads. The first byte of the input is the way: 0 carries the fields over by name and gives new ones
//! their literals, and `w` runs the `w`-th block of the actor, in source order. Then come 3 bytes for each cell of the
//! module that does not run the code: its form (`I`, `B` or `S`, `A` for an array of numbers and `T` for one of strings), and its number in the code's own count, low byte first.
//! For `upgrade from` and way 0 those are the cells of the block that is read, in its order. For `downgrade to`, which the
//! old module runs, they are the cells of the block to write. The host gets the fields of both from the section: a `field`
//! line has the name and type, the forms of its cells, and whether it has a literal. `upgrade` and `downgrade` start a
//! block, and its `other` lines are the other version's fields and their numbers of cells, in the order of the code.
//!
//! A receive can wait for the host. Then its turn ends, and the block goes on after the state with the frames of that
//! receive, see `frames`. Without such a receive the block has only the state. In a module in which one can wait, the
//! last kinds before `main` are `atto.std.fs`, `atto.std.http` or both. They stand for the host's file service and its
//! service for web servers, and their own turns do nothing. What kind `n` of them takes is sent to the reference
//! `-1 - n`, with the number of the turn as its `id`. `atto_vm_send` returns 1 if the
//! service has the request, 0 if this VM has none, and -1 if it does not take this one. The answer goes to the actor as
//! its last messages, `std.fs.FileAnswer` and `std.http.HttpAnswer`. One that no receive waits for changes nothing, and after a restart none does.
//! `atto_waiting()` is the number of receives of this actor that wait, as of the last turn.
//!
//! Receivers never see bytes that are not a whole valid message of a type they take: the turn returns -2.
use crate::asm::{Function, Import, Kind, Module, Signature};
use crate::codec::{Codec, Shape, Wire, hex};
use crate::frames::{self, Service, Waiting};
use crate::runtime::{self, function};
use crate::sha256::sha256;
use crate::{Lower, Needs, Output, function_name, output, settled, unsupported, wait, written};
use Kind::{I32, I64};
use atto_nominal_source::{
    ActorInterface, ActorKind, CliOp, MAIL_SCHEMA, MailActorProgram, MailDefault, Program, SEND_ERROR_SCHEMA, STATE_TEXT_ARRAY, Value,
};
use std::collections::BTreeSet;
use std::fmt::Write;

/// Spec chapter 30: a tenant VM refuses threads, whatever its limit. Programs to run cannot suspend here yet, so they
/// never get this far.
pub(super) const NO_THREADS: &str = "E_THREAD: a tenant VM cannot start threads";

/// Makes the host start an actor that has nothing to do yet.
const NO_MESSAGE: u8 = 0xc0;
const WRONG_MESSAGE: i64 = -2;
const NO_ROOM: i64 = -3;
const MAIN_RAN: i64 = -4;
/// A general actor's state cells, as the checker numbers their kinds.
const CELLS: [Shape; 3] = [Shape::Int, Shape::Bool, Shape::Text];
const STATE_ARRAY: u64 = 4;

struct Actor {
    name: String,
    init: Option<Wire>,
    messages: Vec<Wire>,
    replies: Vec<Wire>,
    state: Vec<Shape>,
    /// The state's fields with their types, all by name. None if a type has no name that means the same in every build.
    keeps: Option<String>,
    /// A receive of it can wait.
    waits: bool,
    /// Index into the program's general actors if its state can be rewritten for another version.
    migrates: Option<usize>,
}

/// What the code of every function in the module refers to.
pub struct Guest {
    actors: Vec<Actor>,
    /// Kind of each general actor.
    mail: Vec<usize>,
    codec: Codec,
    /// For the values in frames.
    pub held: Codec,
    /// None if no receive can wait.
    pub waiting: Option<Waiting>,
    /// 8 bytes each: how many turns were no message, a reply given with `respond_with`, then the actor's state.
    cells: u32,
    /// The state that a migration block builds, in the same form.
    next_cells: u32,
    /// The hooks of those blocks.
    migrations: BTreeSet<usize>,
    state_at: u32,
    state_bytes: u32,
}

impl Guest {
    fn cell(&self, index: usize) -> usize {
        self.cells as usize + 16 + 8 * index
    }
    pub fn migrates(&self, function: usize) -> bool {
        self.migrations.contains(&function)
    }
}

impl Actor {
    fn of(program: &Program, interface: &ActorInterface) -> Result<Actor, String> {
        let signature = &program.actors[interface.actor];
        // The host has nowhere to keep such a state, and an actor that only looks saved would lose it without a word.
        if let ActorKind::Mail(mail) = interface.kind {
            let mail = &program.mail_actors[mail];
            if mail.outputs {
                return unsupported(&format!("self.send of actor {}", interface.name));
            }
            if mail.hosted {
                return unsupported(&format!("the durable actor {}", interface.name));
            }
            if mail.converses {
                return unsupported(&format!("the protocol actor {}", interface.name));
            }
            if !mail.answers.is_empty() {
                return unsupported(&format!("requests to the general actor {}", interface.name));
            }
        }
        if signature.retire.is_some() {
            return unsupported(&format!("tear_down of actor {}", interface.name));
        }
        let wires = |types: &[_]| types.iter().map(Wire::of).collect::<Result<Vec<_>, _>>();
        let state: Vec<Shape> = match interface.kind {
            ActorKind::Mail(mail) => (program.mail_actors[mail].state_kinds.iter())
                .map(|kind| match *kind {
                    STATE_ARRAY => Ok(Shape::Array(Box::new(Shape::Int))),
                    STATE_TEXT_ARRAY => Ok(Shape::Array(Box::new(Shape::Text))),
                    kind => match CELLS.get(kind as usize - 1) {
                        Some(shape) => Ok(shape.clone()),
                        None => unsupported(&format!("a state field of actor {}", interface.name)),
                    },
                })
                .collect::<Result<_, _>>()?,
            ActorKind::Request => (interface.state.iter().zip(&signature.fields))
                .map(|(ty, field)| match ty {
                    Some(ty) => Shape::of(&ty.layout),
                    None => unsupported(&format!("state field {} of actor {}", field.name, interface.name)),
                })
                .collect::<Result<_, _>>()?,
        };
        let init = wires(&interface.init)?;
        let keeps: String = match interface.kind {
            ActorKind::Mail(mail) => program.mail_actors[mail].contract.state.clone(),
            ActorKind::Request => (interface.state.iter().zip(&signature.fields))
                .map(|(ty, field)| {
                    let binding = if field.mutable { "let" } else { "val" };
                    let ty = ty.as_ref().map_or("?", |ty| &ty.name);
                    format!("{binding} {}:{ty};", field.name)
                })
                .collect(),
        };
        Ok(Actor {
            name: interface.name.clone(),
            init: (!init.is_empty()).then(|| {
                let names: Vec<&str> = init.iter().map(|wire| wire.name.as_str()).collect();
                Wire {
                    name: format!("init {}({})", interface.name, names.join(",")),
                    shape: Shape::Record(0, init.iter().map(|wire| wire.shape.clone()).collect()),
                }
            }),
            messages: wires(&interface.messages)?,
            waits: false,
            replies: wires(&interface.replies)?,
            migrates: match interface.kind {
                ActorKind::Mail(mail) if !keeps.contains('?') && state.iter().all(|cell| form(cell).is_some()) => Some(mail),
                _ => None,
            },
            state,
            keeps: (!keeps.contains('?')).then_some(keeps),
        })
    }
}

impl Actor {
    /// Names what the block of a turn holds, apart from the `init` arguments. Modules with the same name can read each
    /// other's. Another order of the fields, or another form of the block, has to give another name.
    fn state_name(&self) -> Option<String> {
        let shape = Shape::Record(0, self.state.clone()).descriptor();
        let text = format!("atto.tenant.state.v1/{}/{shape}", self.keeps.as_ref()?);
        Some(format!("atto.state.v1.{}", hex(&sha256(text.as_bytes()))))
    }
}

/// The letter of a cell that a migration can move.
fn form(cell: &Shape) -> Option<char> {
    match cell {
        Shape::Int => Some('I'),
        Shape::Bool => Some('B'),
        Shape::Text => Some('S'),
        Shape::Array(element) => match **element {
            Shape::Int => Some('A'),
            Shape::Text => Some('T'),
            _ => None,
        },
        _ => None,
    }
}

/// Code that puts the constant bytes of `wire`'s frame.
fn put_prefix(output: &mut Output, wire: &Wire) -> String {
    let prefix = wire.prefix();
    let count = prefix.len();
    format!("i32.const {} i32.const {count} call put_bytes ", output.bytes(prefix))
}

/// Code that leaves whether the input continues with `wire`'s frame.
fn expect_prefix(output: &mut Output, wire: &Wire) -> String {
    let prefix = wire.prefix();
    let count = prefix.len();
    format!("i32.const {} i32.const {count} call expect ", output.bytes(prefix))
}

/// Code that calls `index` and fails the turn if an error leaves it.
fn run(index: usize, throwing: &BTreeSet<usize>) -> String {
    let check = if throwing.contains(&index) {
        "global.get failed if uncaught unreachable end "
    } else {
        ""
    };
    format!("call {} {check}", function_name(index))
}

/// The WebAssembly module of a program's actors. `state_bytes` limits what one actor can keep between turns.
pub fn compile_tenant(program: &Program, state_bytes: u32) -> Result<Vec<u8>, String> {
    // A panic inside an actor ends the turn without running any cleanup.
    let without_panics = |needs| Needs { cleanups: false, ..needs };
    settled(|needs| module(program, state_bytes, needs).map(|(module, found)| (module, without_panics(found))))?.assemble()
}

/// What the program can ask of the host.
fn services_of(output: &Output) -> Vec<Service> {
    output.waiting().map_or(vec![], |waiting| waiting.services.clone())
}

fn module(program: &Program, state_bytes: u32, needs: Needs) -> Result<(Module, Needs), String> {
    let interfaces = &program.actor_interfaces;
    let waiting = wait::waiting(program);
    if interfaces.len() != program.actors.len() {
        return unsupported("an actor that streams or serves HTTP");
    }
    if interfaces.is_empty() {
        return Err("E_NOMINAL_WASM_ACTORS: the program declares no actor".into());
    }
    let mut output = output(program, needs);
    let mut actors = interfaces
        .iter()
        .map(|actor| Actor::of(program, actor))
        .collect::<Result<Vec<_>, _>>()?;
    let blocks = || (program.mail_actors.iter()).flat_map(|actor| &actor.migrations);
    let others = blocks().map(|block| block.fields.iter().map(|field| field.cells).sum());
    let most = actors.iter().map(|actor| actor.state.len()).chain(others).max().unwrap_or(0);
    let cells = output.reserve(16 + 8 * most as u32);
    let next_cells = output.reserve(8 * most as u32);
    let migrations: BTreeSet<usize> = blocks().map(|block| program.functions.len() + block.task).collect();
    output.wanted.extend(&migrations);
    let state_at = output.reserve(state_bytes);
    let services = match (program.uses_files, program.uses_http_get) {
        (true, true) => vec![Service::Files, Service::Web],
        (false, true) => vec![Service::Web],
        _ => vec![Service::Files],
    };
    let waiting = (!waiting.is_empty()).then(|| Waiting::new(waiting, services, interfaces.len(), output.reserve(8)));
    // The start hook and the receiver of each kind.
    let hooks: Vec<(Option<usize>, usize)> = (interfaces.iter())
        .map(|actor| match actor.kind {
            ActorKind::Mail(mail) => {
                let hooks = &program.mail_actors[mail];
                let task = |task: usize| program.functions.len() + task;
                (Some(task(hooks.start)), task(hooks.receive))
            }
            ActorKind::Request => {
                let signature = &program.actors[actor.actor];
                (signature.init, signature.function)
            }
        })
        .collect();
    if let Some(waiting) = &waiting {
        let waits = |function: &usize| waiting.functions.contains(function);
        if migrations
            .iter()
            .chain(hooks.iter().filter_map(|(start, _)| start.as_ref()))
            .any(waits)
        {
            return unsupported("an await outside of receive");
        }
        for (kind, (_, receive)) in hooks.iter().enumerate() {
            actors[kind].waits = waits(receive);
            if actors[kind].waits && matches!(interfaces[kind].kind, ActorKind::Request) {
                return unsupported("an await in an actor that replies");
            }
        }
    }
    output.tenant = Some(Guest {
        actors,
        mail: (interfaces.iter().enumerate())
            .filter_map(|(kind, actor)| matches!(actor.kind, ActorKind::Mail(_)).then_some(kind))
            .collect(),
        codec: Codec::default(),
        held: Codec::held(program),
        waiting,
        cells,
        next_cells,
        migrations,
        state_at,
        state_bytes,
    });
    output
        .wanted
        .extend(hooks.iter().flat_map(|(start, receive)| start.iter().copied().chain([*receive])));
    let has_main = !program.functions[program.entry].suspends;
    if has_main {
        output.wanted.insert(program.entry);
    }
    let (mut functions, throwing) = written(&mut output)?;
    let mut exports = Vec::new();
    let mut note = format!("state_bytes\t{state_bytes}\n");
    for (kind, interface) in interfaces.iter().enumerate() {
        let (start, receive) = hooks[kind];
        functions.extend(actor_functions(&mut output, kind, interface, start, receive, &throwing));
        exports.push((format!("turn{kind}"), format!("atto_turn_{kind}")));
        if let Some(migrate) = migrate(&mut output, kind, most, &throwing) {
            functions.push(migrate);
            exports.push((format!("migrate{kind}"), format!("atto_migrate_{kind}")));
        }
        let actor = &output.tenant.as_ref().expect("a guest").actors[kind];
        let _ = writeln!(note, "actor\t{}", actor.name);
        if let Some(state) = actor.state_name() {
            let _ = writeln!(note, "state\t{state}");
        }
        if let Some(mail) = actor.migrates {
            note += &migration_lines(actor, &program.mail_actors[mail]);
        }
        let mut line = |what: &str, wire: &Wire| {
            let _ = writeln!(note, "{what}\t{}\t{}\t{}", wire.name, wire.schema(), wire.shape.descriptor());
        };
        if let Some(init) = &actor.init {
            line("init", init);
        }
        for (at, message) in actor.messages.iter().enumerate() {
            line("message", message);
            if let Some(reply) = actor.replies.get(at) {
                line("reply", reply);
            }
        }
        for service in services_of(&output).iter().filter(|_| actor.waits) {
            line("message", &service.answer());
        }
    }
    for (at, service) in services_of(&output).into_iter().enumerate() {
        let _ = writeln!(note, "actor\t{}", service.name());
        // A host replaces code only if it knows what each kind keeps. This one never keeps anything.
        let _ = writeln!(note, "state\tatto.state.v1.{}", hex(&sha256(b"atto.tenant.service.v1")));
        for request in service.requests() {
            let _ = writeln!(
                note,
                "message\t{}\t{}\t{}",
                request.name,
                request.schema(),
                request.shape.descriptor()
            );
        }
        let kind = interfaces.len() + at;
        let only_starts = format!("local.get length i32.eqz if start i64.const 0 return end i64.const {WRONG_MESSAGE}");
        functions.push(turn(&format!("turn{kind}"), &only_starts));
        exports.push((format!("turn{kind}"), format!("atto_turn_{kind}")));
    }
    if output.waiting().is_some() {
        functions.extend(frames::functions(&mut output));
        exports.push(("waits_now".into(), "atto_waiting".into()));
    }
    if has_main {
        let wire = Wire {
            name: "int".into(),
            shape: Shape::Int,
        };
        let _ = writeln!(note, "main\t{}\t{}\t{}", wire.name, wire.schema(), wire.shape.descriptor());
        let prefix = put_prefix(&mut output, &wire);
        let body = format!(
            "global.get state_length if again i64.const {MAIN_RAN} return end
             i32.const 1 global.set state_length
             {} local.set reply local.get output local.get capacity call open
             {prefix} local.get reply call put_int global.get refused if full i64.const {NO_ROOM} return end
             global.get cursor local.get output i32.sub i64.extend_i32_u",
            run(program.entry, &throwing)
        );
        functions.push(turn("turn_main", &body));
        exports.push(("turn_main".into(), "atto_turn_main".into()));
    }
    let constant = |name: &str, value: u32| function(name, &[], Some(I32), &[], &format!("i32.const {value}"));
    functions.extend([
        constant("state_at", state_at),
        function("state_length_now", &[], Some(I32), &[], "global.get state_length"),
        function(
            "restore",
            &[("length", I32)],
            None,
            &[],
            &format!(
                "
            local.get length i32.const {state_bytes} i32.gt_u if wrong unreachable end
            local.get length global.set state_length local.get length i32.const 0 i32.ne global.set restarted"
            ),
        ),
        function(
            "open",
            &[("at", I32), ("size", I32)],
            None,
            &[],
            "
            local.get at global.set cursor local.get at local.get size i32.add global.set limit
            i32.const 0 global.set refused",
        ),
        // A message to another actor is written above the heap, where nothing else is, and cleared again.
        function(
            "outbox",
            &[],
            None,
            &[],
            "
            global.get heap memory.size i32.const 16 i32.shl global.get heap i32.sub call open",
        ),
        function(
            "post",
            &[("target", I64)],
            Some(I32),
            &[("accepted", I32)],
            "
            global.get refused if memory unreachable end
            local.get target global.get heap global.get cursor global.get heap i32.sub call atto_vm_send local.set accepted
            global.get heap global.get cursor call clear
            local.get accepted",
        ),
        // Everything a turn finds besides the state: nothing.
        function(
            "reset",
            &[],
            None,
            &[],
            &format!(
                "
            i32.const {heap} global.get heap call clear i32.const {heap} global.set heap
            i32.const {free} i32.const {data} call clear
            i32.const {cells} i32.const {state_at} call clear
            i32.const 0 global.set failed {nothing_waits}",
                nothing_waits = match output.waiting() {
                    Some(_) =>
                        "i32.const 0 global.set paused i32.const 0 global.set resuming i32.const 0 global.set rest_length \
                                i32.const 0 global.set waits",
                    None => "",
                },
                heap = output.next,
                free = runtime::FREE_LISTS,
                data = runtime::DATA_START
            ),
        ),
    ]);
    for (function, name) in [
        ("state_at", "atto_state_at"),
        ("state_length_now", "atto_state_length"),
        ("restore", "atto_restore"),
    ] {
        exports.push((function.into(), name.into()));
    }
    let guest = output.tenant.take().expect("a guest");
    functions.extend(guest.codec.functions());
    functions.extend(guest.held.only());
    for function in &mut functions {
        // The tenant VM takes no bulk memory instructions.
        function.body = function.body.replace("memory.copy", "call copy");
    }
    let import = |name, parameters: &[Kind], result| Import {
        from: "env",
        name,
        signature: Signature {
            parameters: parameters.to_vec(),
            result: Some(result),
        },
    };
    let mut globals = vec![
        ("heap", output.next as i32),
        ("failed", 0),
        ("error", 0),
        ("cursor", 0),
        ("limit", 0),
        ("refused", 0),
        ("state_length", 0),
        ("restarted", 0),
    ];
    if guest.waiting.is_some() {
        globals.extend(frames::GLOBALS.map(|name| (name, 0)));
    }
    let module = Module {
        imports: vec![
            import("oreslang_vm_spawn", &[I64], I64),
            import("atto_vm_send", &[I64, I32, I32], I32),
            import("atto_vm_stop", &[I64], I32),
        ],
        functions,
        globals,
        data: output.data,
        pages: (output.next >> 16) + 1,
        max_pages: None,
        exports,
        notes: vec![("atto.tenant.actors.v1", note.into_bytes())],
    };
    Ok((module, output.found))
}

fn turn(name: &str, body: &str) -> Function {
    let parameters = [("input", I32), ("length", I32), ("output", I32), ("capacity", I32), ("turn", I64)];
    function(name, &parameters, Some(I64), &[("value", I64), ("reply", I64), ("at", I32)], body)
}

/// The turn of one kind, and how it reads and writes its state.
fn actor_functions(
    output: &mut Output,
    kind: usize,
    interface: &ActorInterface,
    start: Option<usize>,
    receive: usize,
    throwing: &BTreeSet<usize>,
) -> [Function; 4] {
    let program = output.program;
    let mut guest = output.tenant.take().expect("a guest");
    let actor = &guest.actors[kind];
    let (cells, state_at) = (guest.cells, guest.state_at);
    let state_end = state_at + guest.state_bytes;
    let codec = &mut guest.codec;
    let arguments: Vec<usize> = match actor.init.as_ref().map(|init| &init.shape) {
        Some(Shape::Record(_, fields)) => fields.iter().map(|field| codec.of(field)).collect(),
        _ => vec![],
    };

    // The block: length of the init arguments, the arguments as they came, the turns without a message, the state.
    let after_arguments = format!("i32.const {} i32.const {state_at} i32.load i32.add", state_at + 4);
    let mut save = format!(
        "{after_arguments} local.tee at i32.const {state_end} local.get at i32.sub call open
         i32.const {cells} i64.load call put_int "
    );
    let mut load = format!(
        "{after_arguments} local.tee at i32.const {state_at} global.get state_length i32.add local.get at i32.sub call open
         i32.const {cells} call get_int i64.store "
    );
    for (at, shape) in actor.state.iter().enumerate() {
        let (field, cell) = (codec.of(shape), cells as usize + 16 + 8 * at);
        let _ = write!(save, "i32.const {cell} i64.load call write{field} ");
        let _ = write!(load, "i32.const {cell} call read{field} i64.store ");
    }
    if actor.waits {
        save += "call keep ";
    }
    // More state than fits fails the turn, and the host goes back to what it kept.
    let _ = write!(
        save,
        "global.get refused if full unreachable end global.get cursor i32.const {state_at} i32.sub global.set state_length"
    );
    load += if actor.waits {
        "call take_rest"
    } else {
        "call finished i32.eqz if wrong unreachable end"
    };

    // The start hook, given its arguments from the block.
    let mut begin = String::new();
    if let Some(start) = start {
        if actor.init.is_some() {
            let _ = write!(
                begin,
                "i32.const {} i32.const {state_at} i32.load call open i32.const {} call get_exactly ",
                state_at + 4,
                arguments.len()
            );
            arguments.iter().for_each(|field| {
                let _ = write!(begin, "call read{field} ");
            });
        }
        begin += &run(start, throwing);
        begin += "drop";
    }

    // Values before the start hook runs.
    let mut first = String::new();
    for (at, shape) in actor.state.iter().enumerate() {
        let cell = cells as usize + 16 + 8 * at;
        let initial = match interface.kind {
            ActorKind::Mail(_) if matches!(shape, Shape::Array(_)) => "call array_new".into(),
            ActorKind::Mail(_) if *shape == Shape::Text => format!("i64.const {}", output.text("")),
            ActorKind::Mail(_) => "i64.const 0".into(),
            ActorKind::Request => match &program.actors[interface.actor].fields[at].initial {
                Value::Int(value) => format!("i64.const {value}"),
                Value::Text(text) => format!("i64.const {}", output.text(text)),
                _ => "unreachable".into(),
            },
        };
        let _ = write!(first, "i32.const {cell} {initial} i64.store ");
    }

    // After a restart the state is as of the last turn that ended. The start hook of a general actor runs again then. The
    // checker has made it skip the fields that it gives their first value.
    let again = match interface.kind {
        // What waited is gone: its answers will find nothing.
        ActorKind::Mail(_) if actor.waits => {
            format!("call load{kind} i32.const 0 global.set rest_length i32.const 0 global.set waits call begin{kind} call save{kind}")
        }
        ActorKind::Mail(_) => format!("call load{kind} call begin{kind} call save{kind}"),
        ActorKind::Request if start.is_some() && program.actors[interface.actor].starts_again => {
            format!("call load{kind} call begin{kind} call save{kind}")
        }
        ActorKind::Request => String::new(),
    };
    let begin_first = match &actor.init {
        None => format!("{first} call begin{kind} call save{kind}"),
        Some(_) => String::new(),
    };
    let mut body = format!(
        "call reset local.get length i32.eqz if start
           global.get state_length i32.eqz if fresh {begin_first}
           else global.get restarted if again {again} i32.const 0 global.set restarted end end
           i64.const 0 return end
         global.get state_length i32.eqz if waiting "
    );
    let no_message =
        format!("i32.const {cells} i32.const {cells} i64.load i64.const 1 i64.add i64.store call save{kind} i64.const 0 return ");
    if let Some(init) = &actor.init {
        let _ = write!(
            body,
            "local.get input local.get length call open {} i32.eqz if other i64.const {WRONG_MESSAGE} return end
             global.get cursor local.set at i32.const {} call get_exactly ",
            expect_prefix(output, init),
            arguments.len()
        );
        arguments.iter().for_each(|field| {
            let _ = write!(body, "call read{field} drop ");
        });
        // The arguments are kept for a restart.
        let _ = write!(
            body,
            "call finished i32.eqz if wrong i64.const {WRONG_MESSAGE} return end
             i32.const {} i32.const {} call open
             local.get at local.get input local.get length i32.add local.get at i32.sub local.tee length call put_bytes
             global.get refused if full unreachable end
             i32.const {state_at} local.get length i32.store ",
            state_at + 4,
            guest.state_bytes - 4
        );
        // No turn so far was a message, and neither is this one.
        let _ = write!(
            body,
            "{first} i32.const {cells} local.get turn i64.store call begin{kind} call save{kind} i64.const 0 return end "
        );
    } else {
        let _ = write!(body, "i64.const {WRONG_MESSAGE} return end ");
    }
    let _ = write!(
        body,
        "call load{kind}
         local.get length i32.const 1 i32.eq if short local.get input i32.load8_u i32.const {NO_MESSAGE} i32.eq if only
         {no_message} end end "
    );
    if let Some(waiting) = guest.waiting.as_ref().filter(|_| actor.waits) {
        let _ = write!(body, "i32.const {} local.get turn i64.store ", waiting.turn);
        // The turn is not a message. The receive goes on with what its frames have, not with these arguments.
        for answer in waiting.services.iter().map(|service| service.answer()) {
            let read = codec.of(&answer.shape);
            let _ = write!(
                body,
                "local.get input local.get length call open {} if answer
             call read{read} local.set value
             call finished i32.eqz if wrong i64.const {WRONG_MESSAGE} return end
             local.get value i32.wrap_i64 i64.load offset=8 call find local.tee at i32.eqz if unknown {no_message} end
             local.get at call go_on
             i32.const {cells} i32.const {cells} i64.load i64.const 1 i64.add i64.store
             local.get value i32.wrap_i64 i64.load offset=16 i32.wrap_i64 global.set answer
             i64.const 0 i64.const 0 i64.const 0 {} drop call save{kind} i64.const 0 return end ",
                expect_prefix(output, &answer),
                run(receive, throwing)
            );
        }
    }
    for (ordinal, message) in actor.messages.iter().enumerate() {
        let read = codec.of(&message.shape);
        let _ = write!(
            body,
            "local.get input local.get length call open {} if message{ordinal}
             call read{read} local.set value
             call finished i32.eqz if wrong i64.const {WRONG_MESSAGE} return end ",
            expect_prefix(output, message)
        );
        match interface.kind {
            ActorKind::Mail(_) => {
                let _ = write!(
                    body,
                    "local.get value local.get turn i32.const {cells} i64.load i64.sub i64.const {ordinal} {} drop
                     call save{kind} i64.const 0 return end ",
                    run(receive, throwing)
                );
            }
            ActorKind::Request => {
                let reply = &actor.replies[ordinal];
                // An actor that returns its reply, or one that gave it with `respond_with`.
                let given = if program.actors[interface.actor].unary {
                    "local.set reply".into()
                } else {
                    format!("drop i32.const {cells} i64.load offset=8 local.set reply")
                };
                let write = codec.of(&reply.shape);
                let _ = write!(
                    body,
                    "i32.const 32 call alloc local.tee at i64.const {MAIL_SCHEMA} i64.store
                     local.get at local.get value i64.store offset=16
                     local.get at i64.const {ordinal} i64.store offset=24
                     local.get at i64.extend_i32_u {} {given}
                     local.get output local.get capacity call open {} local.get reply call write{write}
                     global.get refused if full i64.const {NO_ROOM} return end
                     global.get cursor local.get output i32.sub local.set at
                     call save{kind} local.get at i64.extend_i32_u return end ",
                    run(receive, throwing),
                    put_prefix(output, reply)
                );
            }
        }
    }
    let _ = write!(body, "i64.const {WRONG_MESSAGE}");
    output.tenant = Some(guest);
    let part = |name: &str, body: &str| function(&format!("{name}{kind}"), &[], None, &[("at", I32)], body);
    [
        turn(&format!("turn{kind}"), &body),
        part("save", &save),
        part("load", &load),
        part("begin", &begin),
    ]
}

/// What another version has to know to read this actor's state, or to have it written in its own form.
fn migration_lines(actor: &Actor, program: &MailActorProgram) -> String {
    let mut lines = String::new();
    let mut cells = actor.state.iter().map(|cell| form(cell).expect("checked"));
    for field in &program.fields {
        let forms: String = cells.by_ref().take(field.cells).collect();
        let _ = writeln!(lines, "field\t{}\t{forms}\t{}", field.text, u8::from(field.default.is_some()));
    }
    for block in &program.migrations {
        lines += if block.reverse { "downgrade\n" } else { "upgrade\n" };
        for field in &block.fields {
            let _ = writeln!(lines, "other\t{}\t{}", field.text, field.cells);
        }
    }
    lines
}

/// `atto_migrate_n`, as described at the top. `most` is how many cells there is room for.
fn migrate(output: &mut Output, kind: usize, most: usize, throwing: &BTreeSet<usize>) -> Option<Function> {
    let mut guest = output.tenant.take().expect("a guest");
    let found = guest.actors[kind].migrates.map(|mail| &output.program.mail_actors[mail]);
    let Some(actor) = found else {
        output.tenant = Some(guest);
        return None;
    };
    let (cells, next, state_at) = (guest.cells, guest.next_cells, guest.state_at);
    let state_end = state_at + guest.state_bytes;
    let [flag, text] = [Shape::Bool, Shape::Text].map(|shape| guest.codec.of(&shape));
    let own = guest.actors[kind].state.clone();
    // The other version can have arrays that this one does not keep, but only a block can read or write those.
    let other_arrays = (actor.migrations.iter()).any(|block| block.fields.iter().any(|field| field.text.contains("Array<")));
    let arrays: Vec<(char, usize)> = if other_arrays || own.iter().any(|cell| matches!(cell, Shape::Array(_))) {
        ([Shape::Int, Shape::Text].into_iter())
            .map(|element| Shape::Array(Box::new(element)))
            .map(|shape| (form(&shape).expect("an array"), guest.codec.of(&shape)))
            .collect()
    } else {
        vec![]
    };
    output.tenant = Some(guest);
    let first_cell = cells + 16;
    let after_arguments = format!("i32.const {} i32.const {state_at} i32.load i32.add", state_at + 4);

    // For each cell of the other version: `form` and the address of the cell, `base` being where the code has them.
    let each = |base: u32, body: &str| {
        format!(
            "block done loop cells
               local.get entry local.get end i32.ge_u br_if done
               local.get entry i32.load8_u local.set form
               local.get entry i32.load8_u offset=1 local.get entry i32.load8_u offset=2 i32.const 8 i32.shl i32.or local.tee cell
               i32.const {most} i32.ge_u if wrong unreachable end
               local.get cell i32.const 3 i32.shl i32.const {base} i32.add local.set cell
               {body}
               local.get entry i32.const 3 i32.add local.set entry br cells
             end end "
        )
    };
    let by_form = |verb: &str, int: &str, code: &dyn Fn(&str) -> String, before_array: &str| {
        let plain = [
            ('I', int.to_owned()),
            ('B', format!("{verb}{flag}")),
            ('S', format!("{verb}{text}")),
        ];
        let plain = plain.map(|(form, function)| (form, code(&function)));
        let arrays = arrays
            .iter()
            .map(|(form, function)| (*form, format!("{before_array} {}", code(&format!("{verb}{function}")))));
        let cases: Vec<(char, String)> = plain.into_iter().chain(arrays).collect();
        let tests = cases
            .iter()
            .map(|(form, code)| format!("local.get form i32.const {} i32.eq if form{form} {code} else ", *form as u32));
        format!("{} unreachable {}", tests.collect::<String>(), "end ".repeat(cases.len()))
    };
    // A block writes for an array the number of the cell that has it, and nothing for one without elements. This puts
    // the array itself there.
    let nothing = |cell: usize| format!("i32.const {} i64.const -1 i64.store ", next as usize + 8 * cell);
    let found = |cells: usize| {
        format!(
            "local.get cell i64.load i64.const -1 i64.eq if none local.get cell call array_new i64.store else
             local.get cell i64.load i64.const {cells} i64.ge_u if outside unreachable end
             local.get cell local.get cell i64.load i32.wrap_i64 i32.const 3 i32.shl i32.const {first_cell} i32.add i64.load i64.store end "
        )
    };
    let read = format!(
        "{after_arguments} local.tee at i32.const {state_at} global.get state_length i32.add local.get at i32.sub call open
         i32.const {cells} call get_int i64.store {} call finished i32.eqz if wrong unreachable end ",
        each(
            first_cell,
            &by_form(
                "read",
                "get_int",
                &|function| format!("local.get cell call {function} i64.store"),
                ""
            )
        )
    );
    let write = format!(
        "{after_arguments} local.tee at i32.const {state_end} local.get at i32.sub call open
         i32.const {cells} i64.load call put_int {}
         global.get refused if full unreachable end global.get cursor i32.const {state_at} i32.sub global.set state_length ",
        each(
            next,
            &by_form(
                "write",
                "put_int",
                &|function| format!("local.get cell i64.load call {function}"),
                &found(own.len())
            )
        )
    );

    let mut defaults = String::new();
    let mut at = 0;
    for field in &actor.fields {
        let value = match &field.default {
            Some(MailDefault::Word(word)) => Some(format!("i64.const {word}")),
            Some(MailDefault::Text(text)) => Some(format!("i64.const {}", output.text(text))),
            Some(MailDefault::Empty) => Some("call array_new".into()),
            None => None,
        };
        // Only an array can have more than one cell and a default.
        for cell in at..at + field.cells {
            if let Some(value) = &value {
                let _ = write!(defaults, "i32.const {} {value} i64.store ", first_cell as usize + 8 * cell);
            }
        }
        at += field.cells;
    }
    let mut body = format!(
        "call reset local.get input local.get length i32.add local.set end
         local.get length i32.eqz if empty unreachable end
         local.get length i32.const 1 i32.sub i32.const 3 i32.rem_u if uneven unreachable end
         local.get input i32.const 1 i32.add local.set entry local.get input i32.load8_u local.set way
         local.get way i32.eqz if carried {defaults} {read} call save{kind} return end "
    );
    for (way, block) in (1..).zip(&actor.migrations) {
        let hook = run(output.program.functions.len() + block.task, throwing);
        let _ = write!(body, "local.get way i32.const {way} i32.eq if block{way} ");
        let others = block.fields.iter().map(|field| field.cells).sum();
        let arrays: Vec<usize> = (0..own.len()).filter(|cell| matches!(own[*cell], Shape::Array(_))).collect();
        let _ = match block.reverse {
            true => write!(
                body,
                "call load{kind} {} {hook} drop {write} return end ",
                (0..others).map(nothing).collect::<String>()
            ),
            false => write!(
                body,
                "{read} {} {hook} drop {} i32.const {first_cell} i32.const {next} i32.const {} call copy call save{kind} return end ",
                arrays.iter().copied().map(nothing).collect::<String>(),
                (arrays.iter())
                    .map(|cell| format!("i32.const {} local.set cell {}", next as usize + 8 * cell, found(others)))
                    .collect::<String>(),
                8 * at
            ),
        };
    }
    body += "unreachable";
    let locals = [
        ("at", I32),
        ("end", I32),
        ("entry", I32),
        ("way", I32),
        ("form", I32),
        ("cell", I32),
    ];
    Some(function(
        &format!("migrate{kind}"),
        &[("input", I32), ("length", I32)],
        None,
        &locals,
        &body,
    ))
}

impl Lower<'_, '_> {
    fn guest(&mut self) -> Result<&mut Guest, String> {
        self.output
            .tenant
            .as_mut()
            .ok_or(())
            .or_else(|()| unsupported("a host input, file or actor operation"))
    }

    /// Code that puts `wire`'s frame of the value in `local`.
    fn frame(&mut self, kind: usize, pick: impl Fn(&Actor) -> &Wire) -> Result<(String, Vec<usize>), String> {
        let mut guest = self.output.tenant.take().expect("a guest");
        let wire = pick(&guest.actors[kind]);
        let writers = match &wire.shape {
            Shape::Record(0, fields) => fields.iter().map(|field| guest.codec.of(field)).collect(),
            shape => vec![guest.codec.of(shape)],
        };
        let prefix = put_prefix(self.output, wire);
        self.output.tenant = Some(guest);
        Ok((prefix, writers))
    }

    /// Whether this is in the `on_start` of an actor that replies and sets a field without a value of its own. The checker
    /// tells general actors itself.
    fn first_by_start(&self, op: &CliOp) -> bool {
        let (CliOp::ActorStateSet(field, _) | CliOp::ActorScalarStateSet(field)) = op else {
            return false;
        };
        let program = self.output.program;
        let hook = program.functions.get(self.index).and_then(|function| function.actor);
        hook.map(|actor| &program.actors[actor])
            .is_some_and(|actor| actor.init == Some(self.index) && actor.starts_again && !actor.fields[*field].has_initial)
    }

    pub(super) fn actor_operation(&mut self, op: &CliOp, arguments: &[Value]) -> Result<(), String> {
        let kind = self.kind;
        let guest = self.guest()?;
        // General actors number their arrays apart from their other cells.
        let index = match op {
            CliOp::MailStateArray(index, _) | CliOp::MailStateAssign(index) => {
                let state = &guest.actors[kind.ok_or("E_NOMINAL_WASM_STATE")?].state;
                let mut arrays = (0..state.len()).filter(|cell| matches!(state[*cell], Shape::Array(_)));
                arrays.nth(*index).ok_or("E_NOMINAL_WASM_STATE")?
            }
            CliOp::MailStateGet(index) | CliOp::ActorStateGet(index, _, _) => *index,
            CliOp::MailStateSet(index) | CliOp::ActorStateSet(index, _) | CliOp::ActorScalarStateSet(index) => *index,
            _ => 0,
        };
        let (reply, cell, next) = (guest.cells + 8, guest.cell(index), guest.next_cells as usize + 8 * index);
        match op {
            CliOp::MailStateGet(_) | CliOp::ActorStateGet(..) | CliOp::MailStateArray(..) => {
                put!(self, "i32.const {cell} i64.load");
            }
            CliOp::MailStateSet(_) | CliOp::ActorStateSet(..) | CliOp::ActorScalarStateSet(_) | CliOp::MailStateAssign(_) => {
                // A restart keeps the fields that only `on_start` gives a first value.
                let first = self.first_by_start(op);
                if first {
                    put!(self, "global.get restarted i32.eqz if first");
                }
                put!(self, "i32.const {}", if self.migrates { next } else { cell });
                self.all(arguments)?;
                put!(self, "i64.store {} i64.const 0", if first { "end" } else { "" });
            }
            CliOp::MailRestarted => put!(self, "global.get restarted i64.extend_i32_u"),
            CliOp::ActorStageReply(schema) | CliOp::ActorStageReplyV2(schema) => {
                let [mail, given] = arguments else {
                    return Err("E_NOMINAL_WASM_REPLY".into());
                };
                self.value(mail)?;
                put!(self, "drop i32.const {reply}");
                self.value(given)?;
                put!(self, "i64.store i64.const {schema} i64.const 1 i64.const 0 call sum");
            }
            CliOp::MailSend(actor, ordinal, schema, _) => {
                self.all(arguments)?;
                self.take(2);
                let kind = self.guest()?.mail[*actor];
                let (prefix, writers) = self.frame(kind, |actor| &actor.messages[*ordinal])?;
                let refused = self.output.text("the actor does not take messages");
                put!(
                    self,
                    "call outbox {prefix} local.get t1 call write{} local.get t0 call post",
                    writers[0]
                );
                // The sequence an accepted message gets is the receiver's own business here.
                put!(
                    self,
                    "if sent =>i64 i64.const {schema} i64.const 1 i64.const 0 call sum else
                     i64.const {schema} i64.const 0 i64.const {SEND_ERROR_SCHEMA} i64.const 0 i64.const {refused} call sum call sum end"
                );
            }
            CliOp::MailSpawn(actor, _, _, None) => {
                self.all(arguments)?;
                self.take(arguments.len());
                let child = arguments.len();
                self.scratch = self.scratch.max(child + 1);
                let kind = self.guest()?.mail[*actor];
                put!(self, "i64.const {kind} call oreslang_vm_spawn local.set t{child} call outbox");
                if arguments.is_empty() {
                    put!(self, "i32.const {NO_MESSAGE} call put");
                } else {
                    let (prefix, writers) = self.frame(kind, |actor| actor.init.as_ref().expect("arguments"))?;
                    put!(self, "{prefix} i32.const {} call put_array", writers.len());
                    for (at, writer) in writers.iter().enumerate() {
                        put!(self, "local.get t{at} call write{writer}");
                    }
                }
                put!(self, "local.get t{child} call post i32.eqz");
                self.fail_if();
                put!(self, "local.get t{child}");
            }
            CliOp::ActorStop => {
                self.all(arguments)?;
                put!(self, "call atto_vm_stop drop i64.const 0");
            }
            CliOp::ThreadCreate(..) | CliOp::ThreadRun | CliOp::ThreadRunResult(..) => {
                return Err(NO_THREADS.into());
            }
            _ => return unsupported("a host input, file, task or this actor operation"),
        }
        Ok(())
    }
}
