//! Writes the code around the places where a function waits, see `wait`, and keeps the frames between turns.
//!
//! In memory a frame is its place, the frame of the function that it called, and the values that are needed again. The
//! receive's own frame is the first. With the state they are kept as
//!
//! ```text
//! [length: 4 bytes] [id: 8 bytes] [place, values...]...
//! ```
//!
//! for each receive that waits, the highest byte first. Two frames can hold the same object, and a change that one
//! makes has to be seen by the other. So an object is written once, and after that only its number.
use crate::asm::{Function, Kind};
use crate::codec::{Shape, Wire};
use crate::runtime::function;
use crate::wait::{asks_host, places};
use crate::{Lower, Output, function_name, unsupported};
use Kind::{I32, I64};
use atto_nominal_source::{ERROR_SCHEMA, NioOp, Ty, Value};
use std::collections::BTreeSet;
use std::fmt::Write;

/// A service of the host. One kind of the module stands for it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Service {
    Files,
    Web,
}

const PERMISSION_DENIED: &str = "permission_denied";
const RESOURCE_LIMIT: &str = "resource_limit";

const HEADERS: &str = "[class std.http.HttpHeader{val name:String;val value:String;}]";

impl Service {
    fn of(op: NioOp) -> Service {
        if op == NioOp::HttpGet { Service::Web } else { Service::Files }
    }

    pub fn name(self) -> &'static str {
        match self {
            Service::Files => "atto.std.fs",
            Service::Web => "atto.std.http",
        }
    }

    /// The messages that it takes.
    pub fn requests(self) -> Vec<Wire> {
        let wire = |name: &str, fields: &[Shape]| Wire {
            name: name.into(),
            shape: Shape::Record(0, [&[Shape::Int], fields].concat()),
        };
        match self {
            Service::Files => vec![
                wire("class std.fs.ReadText{val id:int;val path:String;}", &[Shape::Text]),
                wire(
                    "class std.fs.WriteText{val id:int;val path:String;val text:String;}",
                    &[Shape::Text, Shape::Text],
                ),
            ],
            Service::Web => vec![wire(
                &format!("class std.http.HttpCall{{val id:int;val method:String;val url:String;val headers:{HEADERS};val body:String;}}"),
                &[Shape::Text, Shape::Text, headers(), Shape::Text],
            )],
        }
    }

    /// What an actor gets back: the number of its request, and what it asked for or the name of an `FsErrorKind` or an
    /// `HttpErrorKind`. In memory the outcome has the number of the service as its schema.
    pub fn answer(self) -> Wire {
        let (name, good) = match self {
            Service::Files => (
                "class std.fs.FileAnswer{val id:int;val outcome:Result<String,String>;}".into(),
                Shape::Text,
            ),
            Service::Web => (
                format!(
                    "class std.http.HttpAnswer{{val id:int;val outcome:Result<class std.http.HttpReply{{val status:int;val headers:{HEADERS};val body:String;}},String>;}}"
                ),
                Shape::Record(0, vec![Shape::Int, headers(), Shape::Text]),
            ),
        };
        Wire {
            name,
            shape: Shape::Record(0, vec![Shape::Int, Shape::Result(self as i64, Box::new((good, Shape::Text)))]),
        }
    }
}

fn headers() -> Shape {
    Shape::Array(Box::new(Shape::Record(0, vec![Shape::Text, Shape::Text])))
}

/// The values that one place keeps: the names of the locals, and None for those that are not addresses.
type Kept = Vec<(String, Shape)>;

/// For a module in which a receive can wait.
pub struct Waiting {
    /// Functions that can wait.
    pub functions: BTreeSet<usize>,
    /// By number, over all functions.
    places: Vec<Kept>,
    /// Those that the program can ask, in the order of their kinds, and the number of the first.
    pub services: Vec<Service>,
    pub first: usize,
    /// 8 bytes: the number of this turn, which is the number of what it asks for.
    pub turn: u32,
}

impl Waiting {
    pub fn new(functions: BTreeSet<usize>, services: Vec<Service>, first: usize, turn: u32) -> Waiting {
        Waiting {
            functions,
            places: vec![],
            services,
            first,
            turn,
        }
    }
}

/// The function being written, if it can wait.
pub struct Resumable {
    first: usize,
    next: usize,
    kept: Vec<BTreeSet<usize>>,
    /// The loops around this place that have their length in a local.
    pub lengths: Vec<usize>,
    /// Whether the statements being written can be skipped one by one. It is not set inside of one that is skipped whole.
    pub skips: bool,
    /// Whether the next place to wait is in a function that a record named, whose number the local `which` has.
    chosen: bool,
}

impl Output<'_> {
    pub fn waiting(&self) -> Option<&Waiting> {
        self.tenant.as_ref()?.waiting.as_ref()
    }
    fn waiting_mut(&mut self) -> &mut Waiting {
        self.tenant.as_mut().and_then(|guest| guest.waiting.as_mut()).expect("waits")
    }

    /// Reserves the numbers of a function's places.
    pub fn resumable(&mut self, kept: Vec<BTreeSet<usize>>) -> Resumable {
        let places = &mut self.waiting_mut().places;
        let first = places.len();
        places.resize(first + kept.len(), vec![]);
        Resumable {
            first,
            next: first,
            kept,
            lengths: vec![],
            skips: true,
            chosen: false,
        }
    }

    /// The start of a function that can wait: takes its frame if there is one, and sets `place` to where it goes on.
    pub fn enter(&self, own: &Resumable) -> String {
        let places = &self.waiting().expect("waits").places;
        let mut code = String::from(
            "global.get resuming if again
               global.get resuming local.tee p i64.load offset=8 i32.wrap_i64 global.set resuming
               local.get p i32.load local.set place ",
        );
        for (place, kept) in places.iter().enumerate().take(own.next).skip(own.first) {
            let _ = write!(code, "local.get place i32.const {} i32.eq if this ", place + 1);
            for (at, (local, _)) in kept.iter().enumerate() {
                let _ = write!(code, "local.get p i64.load offset={} local.set {local} ", 16 + 8 * at);
            }
            code += "end ";
        }
        code + "end "
    }
}

impl Lower<'_, '_> {
    fn count(&self, count: impl Fn(&BTreeSet<usize>) -> usize) -> usize {
        self.output.waiting().map_or(0, |waiting| count(&waiting.functions))
    }

    pub fn places_in(&self, value: &Value) -> usize {
        self.count(|waiting| places(value, waiting))
    }

    pub fn places_in_code(&self, code: &[atto_nominal_source::Instruction]) -> usize {
        self.count(|waiting| crate::wait::code_places(code, waiting))
    }

    pub fn places_in_statement(&self, instruction: &atto_nominal_source::Instruction) -> usize {
        self.count(|waiting| crate::wait::instruction_places(instruction, waiting))
    }

    /// Leaves whether the function goes on at one of the `count` places after the next `skip` ones.
    pub fn goes_on(&mut self, skip: usize, count: usize) {
        let next = self.resumable.as_ref().map_or(0, |own| own.next) + 1 + skip;
        match count {
            0 => put!(self, "i32.const 0"),
            _ => put!(self, "local.get place i32.const {next} i32.sub i32.const {count} i32.lt_u"),
        }
    }

    /// Leaves whether code with `count` places runs now, and not only what comes after it.
    pub fn runs(&mut self, count: usize) {
        put!(self, "local.get place i32.eqz");
        if count > 0 {
            self.goes_on(0, count);
            put!(self, "i32.or");
        }
    }

    fn place(&mut self) -> Result<usize, String> {
        let own = self.resumable.as_mut().ok_or("E_NOMINAL_WASM_PLACE")?;
        own.next += 1;
        Ok(own.next - 1)
    }

    /// Writes down the frame of this function for `place` and returns. `paused` is the frame of the one it called.
    fn pause(&mut self, place: usize) -> Result<(), String> {
        let own = self.resumable.as_ref().ok_or("E_NOMINAL_WASM_PLACE")?;
        let (program, index) = (self.output.program, self.index);
        let function = match index.checked_sub(program.functions.len()) {
            Some(hook) => &program.tasks[hook].function,
            None => &program.functions[index],
        };
        let mut kept: Kept = vec![];
        for local in &own.kept[place - own.first] {
            if function.local_types[*local] == Ty::Void {
                continue;
            }
            let Some(Some(layout)) = program.local_layouts[index].get(*local) else {
                return unsupported("a value of this type that is needed after an await");
            };
            let shape = Shape::of(layout)?;
            if shape.has_error() && !self.output.tenant.as_ref().is_some_and(|guest| guest.held.takes_errors()) {
                return unsupported("an error that is needed after an await, with such fields in one of the error classes");
            }
            kept.push((format!("v{local}"), shape));
        }
        kept.extend(own.lengths.iter().map(|length| (format!("n{length}"), Shape::Int)));
        kept.extend(own.chosen.then(|| ("which".into(), Shape::Int)));
        put!(
            self,
            "i32.const {} call alloc local.tee p i64.const {} i64.store",
            16 + 8 * kept.len(),
            place + 1
        );
        put!(self, "local.get p global.get paused i64.extend_i32_u i64.store offset=8");
        for (at, (local, _)) in kept.iter().enumerate() {
            put!(self, "local.get p local.get {local} i64.store offset={}", 16 + 8 * at);
        }
        put!(self, "local.get p global.set paused i64.const 0 return");
        self.output.waiting_mut().places[place] = kept;
        Ok(())
    }

    /// Calls a function that can wait. When this function goes on, so does that one, and its arguments do not matter.
    pub fn wait_for_call(&mut self, function: usize, arguments: &[Value]) -> Result<(), String> {
        let inside: usize = arguments.iter().map(|argument| self.places_in(argument)).sum();
        if !arguments.is_empty() {
            let own = self.resumable.as_ref().ok_or("E_NOMINAL_WASM_PLACE")?.next + inside;
            put!(self, "local.get place i32.const {} i32.ne if starts", own + 1);
            self.all(arguments)?;
            self.take(arguments.len());
            put!(self, "end");
        }
        let place = self.place()?;
        self.call_at(place, function, arguments.len())
    }

    /// Awaits what a record names: a call that was kept, or the method of an object behind an interface. When this
    /// function goes on, only which function it was matters. The arguments are in the frame of that one.
    pub fn wait_for_record(&mut self, record: &Value, held: usize, calls: &[(i64, usize, Vec<Value>)]) -> Result<(), String> {
        let own = self.resumable.as_ref().ok_or("E_NOMINAL_WASM_PLACE")?.next + self.places_in(record);
        put!(self, "local.get place i32.const {} i32.ne if starts", own + 1);
        self.value(record)?;
        put!(self, "local.tee v{held} i32.wrap_i64 i64.load local.set which end");
        let place = self.place()?;
        let done = self.label("called");
        put!(self, "block {done} =>i64");
        for (schema, function, arguments) in calls {
            put!(self, "local.get which i64.const {schema} i64.eq if call");
            if self.output.waiting().is_some_and(|waiting| waiting.functions.contains(function)) {
                if !arguments.is_empty() {
                    put!(self, "local.get place i32.eqz if starts");
                    self.all(arguments)?;
                    self.take(arguments.len());
                    put!(self, "end");
                }
                self.resumable.as_mut().ok_or("E_NOMINAL_WASM_PLACE")?.chosen = true;
                let called = self.call_at(place, *function, arguments.len());
                self.resumable.as_mut().ok_or("E_NOMINAL_WASM_PLACE")?.chosen = false;
                called?;
            } else {
                self.all(arguments)?;
                self.call(*function)?;
            }
            put!(self, "br {done} end");
        }
        put!(self, "unreachable end");
        Ok(())
    }

    /// Calls a function that can wait, at `place` of this one. Its arguments are in the first temporaries.
    fn call_at(&mut self, place: usize, function: usize, arguments: usize) -> Result<(), String> {
        for index in 0..arguments {
            put!(self, "local.get t{index}");
        }
        self.output.wanted.insert(function);
        let (thrown, other) = self.edges();
        if other.is_empty() {
            self.calls.insert(function);
        }
        put!(
            self,
            "i32.const 0 local.set place call {} global.get paused if waits",
            function_name(function)
        );
        self.pause(place)?;
        put!(self, "end ?{function}:{thrown}:{other}");
        Ok(())
    }

    /// Asks a service of the host. Without one, or if it takes no more, the answer is there at once.
    pub fn wait_for_host(&mut self, value: &Value) -> Result<(), String> {
        let (op, arguments) = asks_host(value).ok_or("E_NOMINAL_WASM_PLACE")?;
        let inside: usize = arguments.iter().map(|argument| self.places_in(argument)).sum();
        let own = self.resumable.as_ref().ok_or("E_NOMINAL_WASM_PLACE")?.next + inside;
        let service = Service::of(op);
        let wire = &service.requests()[usize::from(op == NioOp::WriteText)];
        put!(self, "local.get place i32.const {} i32.ne if starts", own + 1);
        self.all(arguments)?;
        let place = self.place()?;
        // The writers of one text and of the number that a request starts with need no codec of their own.
        self.take(arguments.len());
        self.scratch = self.scratch.max(arguments.len() + 1);
        let sent = arguments.len();
        let prefix = wire.prefix();
        let count = prefix.len();
        let prefix = self.output.bytes(prefix);
        let (turn, kind) = {
            let waiting = self.output.waiting().expect("waits");
            let at = waiting.services.iter().position(|known| *known == service);
            (waiting.turn, waiting.first + at.ok_or("E_NOMINAL_WASM_SERVICE")?)
        };
        put!(self, "call outbox i32.const {prefix} i32.const {count} call put_bytes");
        let Shape::Record(_, fields) = &wire.shape else {
            return Err("E_NOMINAL_WASM_SERVICE".into());
        };
        put!(
            self,
            "i32.const {} call put_array i32.const {turn} i64.load call put_int",
            fields.len()
        );
        match service {
            Service::Files => {
                for index in 0..sent {
                    put!(self, "local.get t{index} call put_text");
                }
            }
            Service::Web => {
                let (get, nothing) = (self.output.text("GET"), self.output.text(""));
                put!(
                    self,
                    "i64.const {get} call put_text local.get t0 call put_text i32.const 0 call put_array i64.const {nothing} call put_text"
                );
            }
        }
        // 1 if the service has the request, 0 if there is none, and -1 if it does not take this one.
        put!(
            self,
            "i64.const {} call ask_service i64.extend_i32_s local.tee t{sent}",
            -1 - kind as i64
        );
        put!(self, "i64.const 0 i64.gt_s if asked");
        self.pause(place)?;
        let (denied, limit) = (self.output.text(PERMISSION_DENIED), self.output.text(RESOURCE_LIMIT));
        put!(
            self,
            "end i64.const {} i64.const 0 i64.const {denied} i64.const {limit} local.get t{sent} i64.eqz select call sum
             i32.wrap_i64 global.set answer end i32.const 0 local.set place",
            service as i64
        );
        // An answer of another service would be something else in memory. No host sends one.
        put!(
            self,
            "global.get answer i64.load i64.const {} i64.ne if other unreachable end",
            service as i64
        );
        put!(self, "global.get answer i32.load offset=8 i32.eqz if failed");
        put!(
            self,
            "i64.const {ERROR_SCHEMA} i64.const 0 global.get answer i64.load offset=16 call sum i32.wrap_i64 global.set error"
        );
        self.fail(crate::THROWN);
        put!(self, "end");
        match op {
            NioOp::ReadText => put!(self, "global.get answer i64.load offset=16"),
            NioOp::HttpGet => put!(self, "global.get answer i64.load offset=16 call http_parts"),
            _ => put!(self, "i64.const 0"),
        }
        Ok(())
    }
}

/// What the turns of kinds that wait need, written after all other functions.
///
/// - `frames_out(frame)` and `frames_in()` write the frames at `cursor`, and read them up to `limit`
/// - `find(id)` is where the entry of that receive starts among those at `rest`, or 0
/// - `go_on(id)` takes that entry out and makes its frames the ones to go on with
/// - `keep()` writes the entries after the state, with that of this turn if it waits
pub fn functions(output: &mut Output) -> Vec<Function> {
    let mut guest = output.tenant.take().expect("a guest");
    let waiting = guest.waiting.as_ref().expect("waits");
    let codec = &mut guest.held;
    let (mut write, mut read) = (String::new(), String::new());
    for (place, kept) in waiting.places.iter().enumerate() {
        let _ = write!(write, "local.get place i32.const {} i32.eq if this ", place + 1);
        let _ = write!(
            read,
            "local.get place i32.const {} i32.eq if this i32.const {} call alloc local.tee p local.get place i64.extend_i32_u i64.store ",
            place + 1,
            16 + 8 * kept.len()
        );
        for (at, (_, shape)) in kept.iter().enumerate() {
            let (kind, at) = (codec.of(shape), 16 + 8 * at);
            if matches!(shape, Shape::Int | Shape::Bool) {
                let _ = write!(write, "local.get frame i64.load offset={at} call held_write{kind} ");
                let _ = write!(read, "local.get p call held_read{kind} i64.store offset={at} ");
            } else {
                // A local that has no value yet on this way through the code. No other value starts with this byte.
                let _ = write!(
                    write,
                    "local.get frame i64.load offset={at} i64.eqz if unset i32.const {NOTHING} call put
                     else local.get frame i64.load offset={at} call held_write{kind} end "
                );
                let _ = write!(
                    read,
                    "global.get cursor i32.load8_u i32.const {NOTHING} i32.eq if unset call get drop
                     else local.get p call held_read{kind} i64.store offset={at} end "
                );
            }
        }
        write += "end ";
        read += "local.get p return end ";
    }
    let turn = waiting.turn;
    output.tenant = Some(guest);
    vec![
        function(
            "ask_service",
            &[("service", I64)],
            Some(I32),
            &[("answer", I32)],
            "
            global.get refused if full
              global.get heap memory.size i32.const 16 i32.shl call clear i32.const -1 return
            end
            local.get service global.get heap global.get cursor global.get heap i32.sub call atto_vm_send local.set answer
            global.get heap global.get cursor call clear
            local.get answer",
        ),
        // An `HttpReply` as the list of texts that `host_http.get` gives.
        function(
            "http_parts",
            &[("reply", I64)],
            Some(I64),
            &[("out", I64), ("headers", I32), ("header", I32), ("at", I32)],
            "
            call array_new local.set out
            local.get out local.get reply i32.wrap_i64 i64.load offset=8 call text_from_int call array_add
            local.get out local.get reply i32.wrap_i64 i64.load offset=24 call array_add
            local.get reply i32.wrap_i64 i32.load offset=16 local.set headers
            block done loop next
              local.get at local.get headers i32.load i32.ge_u br_if done
              local.get headers i32.load offset=16 local.get at i32.const 3 i32.shl i32.add i32.load local.set header
              local.get out local.get header i64.load offset=8 call array_add
              local.get out local.get header i64.load offset=16 call array_add
              local.get at i32.const 1 i32.add local.set at
              br next
            end end
            local.get out",
        ),
        function(
            "frames_out",
            &[("frame", I32)],
            None,
            &[("place", I32)],
            &format!(
                "
            i32.const 0 global.set objects
            block done loop next
              local.get frame i32.eqz br_if done
              local.get frame i32.load local.tee place i64.extend_i32_u call put_int
              {write}
              local.get frame i32.load offset=8 local.set frame
              br next
            end end"
            ),
        ),
        function(
            "frame_in",
            &[],
            Some(I32),
            &[("place", I32), ("p", I32)],
            &format!("call get_int i32.wrap_i64 local.set place {read} unreachable"),
        ),
        function(
            "frames_in",
            &[],
            None,
            &[("frame", I32), ("last", I32)],
            "
            call array_new i32.wrap_i64 global.set objects
            block done loop next
              global.get cursor global.get limit i32.ge_u br_if done
              call frame_in local.set frame
              global.get refused if wrong unreachable end
              local.get last if inner local.get last local.get frame i32.store offset=8
              else local.get frame global.set resuming end
              local.get frame local.set last
              br next
            end end",
        ),
        function(
            "find",
            &[("id", I64)],
            Some(I32),
            &[("at", I32), ("end", I32), ("length", I32)],
            "
            global.get rest local.tee at global.get rest_length i32.add local.set end
            block none loop next
              local.get at local.get end i32.ge_u br_if none
              local.get at i32.const 12 call open
              i32.const 4 call get_big i32.wrap_i64 local.set length
              i32.const 8 call get_big local.get id i64.eq if found local.get at return end
              local.get at i32.const 12 i32.add local.get length i32.add local.set at
              br next
            end end
            i32.const 0",
        ),
        function(
            "go_on",
            &[("at", I32)],
            None,
            &[("size", I32), ("end", I32)],
            "
            local.get at i32.const 4 call open i32.const 4 call get_big i32.wrap_i64 i32.const 12 i32.add local.set size
            local.get at i32.const 12 i32.add local.get size i32.const 12 i32.sub call open
            call frames_in
            global.get rest global.get rest_length i32.add local.set end
            local.get at local.get at local.get size i32.add local.get end local.get at local.get size i32.add i32.sub call copy
            global.get rest_length local.get size i32.sub global.set rest_length
            global.get waits i32.const 1 i32.sub global.set waits",
        ),
        // What is left of the state after the cells, and how many receives that is.
        function(
            "take_rest",
            &[],
            None,
            &[("at", I32), ("end", I32)],
            "
            global.get refused if wrong unreachable end
            global.get limit global.get cursor i32.sub global.set rest_length
            global.get rest_length call alloc global.set rest
            global.get rest global.get cursor global.get rest_length call copy
            i32.const 0 global.set waits
            global.get rest local.tee at global.get rest_length i32.add local.set end
            block done loop next
              local.get at local.get end i32.ge_u br_if done
              local.get at i32.const 4 call open
              local.get at i32.const 4 call get_big i32.wrap_i64 i32.add i32.const 12 i32.add local.set at
              global.get waits i32.const 1 i32.add global.set waits
              br next
            end end
            local.get at local.get end i32.ne if wrong unreachable end",
        ),
        function(
            "keep",
            &[],
            None,
            &[("at", I32), ("end", I32)],
            &format!(
                "
            global.get rest global.get rest_length call put_bytes
            global.get paused i32.eqz if none return end
            global.get cursor local.set at
            i64.const 0 i32.const 4 call put_big i32.const {turn} i64.load i32.const 8 call put_big
            global.get paused call frames_out
            global.get refused if full return end
            global.get cursor local.set end
            local.get at global.set cursor
            local.get end local.get at i32.sub i32.const 12 i32.sub i64.extend_i32_u i32.const 4 call put_big
            local.get end global.set cursor
            i32.const 0 global.set paused
            global.get waits i32.const 1 i32.add global.set waits"
            ),
        ),
        function("waits_now", &[], Some(I32), &[], "global.get waits"),
    ]
}

const NOTHING: u8 = 0xc0;
/// The globals that these functions use besides those of the codec.
pub const GLOBALS: [&str; 7] = ["paused", "resuming", "answer", "objects", "rest", "rest_length", "waits"];
