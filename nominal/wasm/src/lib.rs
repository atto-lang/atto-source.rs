//! WebAssembly for checked Atto programs with classes, interfaces and generics.
//!
//! `atto-nominal-source` reads and checks the program, with the same rules as the
//! Cranelift and LLVM compilers; this crate only writes code. Anything that needs a
//! host beyond printing, clocks, sleeping and whole files, such as HTTP, is refused. Local request
//! turns run to completion. For tenant hosts, see `tenant`.
/// Appends code to the function being written.
macro_rules! put {
    ($lower:expr, $($format:tt)*) => {{ use std::fmt::Write; let _ = write!($lower.body, $($format)*); $lower.body.push(' '); }};
}

mod asm;
mod codec;
mod frames;
mod host_waits;
mod local_requests;
mod runtime;
mod sha256;
mod tenant;
mod wait;

use asm::{Function, Import, Kind, Module, Signature};
use atto_nominal_source::{
    Binary, CliOp, DoubleOp, ERROR_SCHEMA, Instruction, LoopScratch, NioOp, ProcessOp, Program, RESULT_SCHEMAS, TrapLayers, Ty, Unary,
    Value,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
pub use tenant::compile_tenant;

/// What the checker decided about ownership, one JSON row for each function, in the format atto-borrow-checker.rs reads. A
/// refused program is a result too. Nothing is compiled, so a program that this crate cannot compile yet has a report as well.
pub fn borrow_report(source: &std::path::Path, compiler_git_sha: &str) -> Result<String, String> {
    let report = atto_nominal_source::borrow_report_file(source, compiler_git_sha, |bytes| codec::hex(&sha256::sha256(bytes)))?;
    // The checker is a copy from LLVM and writes that name. A quote inside a JSON string is escaped, so only the field matches.
    let (copied, own) = (r#""backend":"llvm""#, r#""backend":"rs""#);
    if report.lines().any(|row| row.matches(copied).count() != 1) {
        return Err("a row of the borrow report does not name its compiler".into());
    }
    Ok(report.replace(copied, own))
}

/// 256 MiB. A program that needs more traps.
const MAX_PAGES: u32 = 4096;
const INVALID_SCALAR: &str = "invalid Unicode scalar";

// What the global `failed` says after a call. `error` holds the error of the last two.
const PANICKED: i64 = 1;
const THROWN: i64 = 2;
const RAISED: i64 = 3;

/// Errors of arithmetic and of `unwrap()`. `error` holds the number; a record is made where one is caught.
const FAULTS: [(i64, &str); 5] = [
    (OVERFLOW, "integer overflow"),
    (ZERO_DIVISOR, "division by zero"),
    (SHIFT_COUNT, "shift count out of range"),
    (OPTION_UNWRAP, "called Option::unwrap() on a None value"),
    (RESULT_UNWRAP, "called Result::unwrap() on an Err value"),
];
const OVERFLOW: i64 = -1;
const ZERO_DIVISOR: i64 = -2;
const SHIFT_COUNT: i64 = -3;
const OPTION_UNWRAP: i64 = -4;
const RESULT_UNWRAP: i64 = -5;
/// What `trap!` makes of a `None`, as the native compilers write it.
const ABSENT: i64 = 1 << 62;
const ABSENT_MESSAGE: &str = "value is None";

// How control left the statements that a cleanup follows. A failure is 3 more than in `failed`.
const RETURNED: i64 = 1;
const BROKE: i64 = 2;
const CONTINUED: i64 = 3;

/// What the program needs. A failure that nothing can observe just traps.
#[derive(Clone, Copy, Default, PartialEq)]
struct Needs {
    /// An error can be caught, or a cleanup runs before it goes on.
    errors: bool,
    /// A panic runs cleanups too.
    cleanups: bool,
}

pub fn compile(program: &Program) -> Result<Vec<u8>, String> {
    module(program)?.assemble()
}

/// The generated functions as text.
pub fn listing(program: &Program) -> Result<String, String> {
    Ok(module(program)?.listing())
}

fn unsupported<T>(what: &str) -> Result<T, String> {
    Err(format!("E_NOMINAL_WASM_UNSUPPORTED: {what} is not compiled to WebAssembly yet"))
}

/// Programs and literals met while writing functions.
struct Output<'a> {
    program: &'a Program,
    texts: BTreeMap<String, u32>,
    data: Vec<(u32, Vec<u8>)>,
    next: u32,
    imports: BTreeSet<&'static str>,
    wanted: BTreeSet<usize>,
    /// Per written function: whether it fails by itself, and the calls whose
    /// failures leave it.
    throws: BTreeMap<usize, (bool, BTreeSet<usize>)>,
    needs: Needs,
    /// What the functions written so far ask for.
    found: Needs,
    tenant: Option<tenant::Guest>,
}

impl Output<'_> {
    fn text(&mut self, value: &str) -> u32 {
        if let Some(address) = self.texts.get(value) {
            return *address;
        }
        let mut bytes = (value.len() as u64).to_le_bytes().to_vec();
        bytes.extend_from_slice(value.as_bytes());
        let address = self.bytes(bytes);
        self.texts.insert(value.into(), address);
        address
    }

    fn bytes(&mut self, bytes: Vec<u8>) -> u32 {
        let address = self.reserve(bytes.len() as u32);
        self.data.push((address, bytes));
        address
    }

    /// Memory that no object uses, zero at first.
    fn reserve(&mut self, size: u32) -> u32 {
        let address = self.next;
        self.next += size.next_multiple_of(8);
        address
    }
}

const IMPORTS: [(&str, &[Kind], Option<Kind>); 10] = [
    ("print_str", &[Kind::I32, Kind::I32], None),
    ("print_newline", &[], None),
    ("monotonic_ns", &[], Some(Kind::I64)),
    ("unix_ms", &[], Some(Kind::I64)),
    ("sleep_ms", &[Kind::I64], None),
    ("read_text", &[Kind::I32, Kind::I32], Some(Kind::I32)),
    ("write_text", &[Kind::I32, Kind::I32, Kind::I32, Kind::I32], Some(Kind::I32)),
    ("env_state", &[Kind::I32, Kind::I32], Some(Kind::I32)),
    ("env_text", &[Kind::I32, Kind::I32], Some(Kind::I32)),
    (host_waits::TAKES_TEXT, &[Kind::I32], None),
];

/// Which functions are reached, and so what they need, is known only after writing them.
fn settled(write: impl Fn(Needs) -> Result<(Module, Needs), String>) -> Result<Module, String> {
    let mut needs = Needs::default();
    loop {
        let (module, found) = write(needs)?;
        if found == needs {
            return Ok(module);
        }
        needs = found;
    }
}

fn output(program: &Program, needs: Needs) -> Output<'_> {
    Output {
        program,
        texts: BTreeMap::new(),
        data: Vec::new(),
        next: runtime::DATA_START.next_multiple_of(8),
        imports: BTreeSet::new(),
        wanted: BTreeSet::new(),
        throws: BTreeMap::new(),
        needs,
        found: Needs::default(),
        tenant: None,
    }
}

/// The runtime and every wanted function, and which of those can fail.
fn written(output: &mut Output) -> Result<(Vec<Function>, BTreeSet<usize>), String> {
    let needs = output.needs;
    let invalid = output.text(INVALID_SCALAR);
    let mut functions = runtime::functions(ERROR_SCHEMA, invalid);
    if needs.errors {
        let faults = FAULTS.map(|(fault, message)| (fault, output.text(message)));
        let absent = output.text(ABSENT_MESSAGE);
        functions.extend(runtime::errors(ERROR_SCHEMA, &faults, (ABSENT, absent)));
        runtime::report_failures(&mut functions, needs.cleanups);
    }
    let mut written = BTreeMap::new();
    while let Some(index) = output.wanted.iter().find(|index| !written.contains_key(*index)).copied() {
        written.insert(index, emit(output, index)?);
    }
    // A call that can throw is followed by a test. Which ones can is known only now.
    let mut throwing: BTreeSet<usize> = (output.throws.iter())
        .filter_map(|(index, (own, _))| own.then_some(*index))
        .collect();
    loop {
        let before = throwing.len();
        for (index, (_, calls)) in &output.throws {
            if !calls.is_disjoint(&throwing) {
                throwing.insert(*index);
            }
        }
        if throwing.len() == before {
            break;
        }
    }
    for (_, mut function) in written {
        function.body = resolve_checks(&function.body, &throwing);
        functions.push(function);
    }
    Ok((functions, throwing))
}

fn module(program: &Program) -> Result<Module, String> {
    settled(|needs| write_module(program, needs))
}

fn write_module(program: &Program, needs: Needs) -> Result<(Module, Needs), String> {
    let mut output = output(program, needs);
    output.wanted.insert(program.entry);
    let (mut functions, throwing) = written(&mut output)?;
    if output.imports.contains(host_waits::TAKES_TEXT) {
        functions.push(host_waits::taken_text());
    }
    let mut body = format!("call {} ", function_name(program.entry));
    if throwing.contains(&program.entry) {
        body += "global.get failed if uncaught unreachable end";
    }
    functions.push(Function {
        name: "main".into(),
        signature: Signature {
            parameters: vec![],
            result: Some(Kind::I64),
        },
        parameters: vec![],
        locals: vec![],
        body,
    });
    let pages = (output.next >> 16) + 1;
    let module = Module {
        imports: (IMPORTS.iter().filter(|(name, ..)| output.imports.contains(name)))
            .map(|(name, parameters, result)| Import {
                from: "atto",
                name,
                signature: Signature {
                    parameters: parameters.to_vec(),
                    result: *result,
                },
            })
            .collect(),
        functions,
        globals: vec![("heap", output.next as i32), ("failed", 0), ("error", 0)],
        data: output.data,
        pages,
        max_pages: Some(MAX_PAGES),
        exports: vec![("main".into(), "main".into())],
        notes: vec![],
    };
    Ok((module, output.found))
}

/// `?<function>:<catch>:<cleanup>` after a call becomes a test, or nothing.
fn resolve_checks(body: &str, throwing: &BTreeSet<usize>) -> String {
    let mut out = String::with_capacity(body.len());
    for word in body.split_whitespace() {
        let Some((function, edges)) = word.strip_prefix('?').and_then(|check| check.split_once(':')) else {
            out.push_str(word);
            out.push(' ');
            continue;
        };
        if function.parse().is_ok_and(|function| throwing.contains(&function)) {
            let (thrown, other) = edges.split_once(':').unwrap_or((edges, edges));
            let _ = write!(out, "global.get failed if leave {} end ", leave(thrown, other));
        }
    }
    out
}

/// Goes where the failure in `failed` belongs. No label stands for the caller.
fn leave(thrown: &str, other: &str) -> String {
    let to = |label: &str| match label {
        "" => "i64.const 0 return".to_string(),
        _ => format!("br {label}"),
    };
    if thrown == other {
        return to(other);
    }
    format!("global.get failed i32.const {THROWN} i32.eq br_if {thrown} {}", to(other))
}

/// Where a failure goes.
enum Handler {
    /// `catch`, which takes only what was thrown.
    Catch(String),
    /// A cleanup, which runs first whatever the failure.
    Cleanup(String),
}

/// Statements with a cleanup after them, while they are written.
struct Protected {
    kind: usize,
    value: usize,
    cleanup: String,
    /// How many loops surround it: a `break` at the same depth leaves it.
    loops: usize,
    returned: bool,
    broke: bool,
    continued: bool,
}

fn function_name(index: usize) -> String {
    format!("f{index}")
}

struct Lower<'a, 'b> {
    output: &'a mut Output<'b>,
    body: String,
    /// Locals that only live between two instructions of one expression.
    scratch: usize,
    loops: usize,
    labels: usize,
    breaks: Vec<String>,
    continues: Vec<String>,
    handlers: Vec<Handler>,
    protects: Vec<Protected>,
    throws: bool,
    calls: BTreeSet<usize>,
    /// The kind of actor this function belongs to.
    kind: Option<usize>,
    /// It builds the state of another version, apart from the one it reads.
    migrates: bool,
    /// Its number, and what it needs if it can wait.
    index: usize,
    resumable: Option<frames::Resumable>,
}

/// Hooks of general actors are tasks. They are numbered after the functions.
fn emit(output: &mut Output, index: usize) -> Result<Function, String> {
    let program = output.program;
    let hook = index.checked_sub(program.functions.len()).map(|task| &program.tasks[task]);
    let function = hook.map_or_else(|| &program.functions[index], |hook| &hook.function);
    if output.tenant.is_none() && function.actor.is_some_and(|i| !local_requests::supported(&program.actors[i])) {
        return unsupported("an actor outside a tenant VM");
    }
    let kind = (function.actor).and_then(|actor| program.actor_interfaces.iter().position(|kind| kind.actor == actor));
    let migrates = output.tenant.as_ref().is_some_and(|guest| guest.migrates(index));
    let waits = (output.waiting()).filter(|waiting| waiting.functions.contains(&index));
    let kept = waits.map(|waiting| wait::kept(&function.body, &waiting.functions)).transpose()?;
    let resumable = kept.map(|kept| output.resumable(kept));
    let mut lower = Lower {
        output,
        kind,
        migrates,
        index,
        resumable,
        body: String::new(),
        scratch: 0,
        loops: 0,
        labels: 0,
        breaks: Vec::new(),
        continues: Vec::new(),
        handlers: Vec::new(),
        protects: Vec::new(),
        throws: false,
        calls: BTreeSet::new(),
    };
    lower.statements(&function.body)?;
    put!(lower, "i64.const 0");
    let Lower {
        body,
        scratch,
        loops,
        throws,
        calls,
        resumable,
        ..
    } = lower;
    output.throws.insert(index, (throws, calls));
    let body = resumable.as_ref().map_or_else(String::new, |own| output.enter(own)) + &body;
    // What a hook is given becomes its locals of those numbers.
    let parameters: Vec<usize> = match hook {
        Some(hook) => hook.captures.iter().map(|(local, _)| *local).collect(),
        None => (0..function.parameters).collect(),
    };
    let mut locals: Vec<(String, Kind)> = (0..function.locals)
        .filter(|local| !parameters.contains(local))
        .map(|local| (format!("v{local}"), Kind::I64))
        .collect();
    locals.extend((0..scratch).map(|index| (format!("t{index}"), Kind::I64)));
    locals.extend((0..loops).map(|index| (format!("n{index}"), Kind::I64)));
    locals.push(("p".into(), Kind::I32));
    if resumable.is_some() {
        locals.push(("place".into(), Kind::I32));
    }
    Ok(Function {
        name: function_name(index),
        signature: Signature {
            parameters: vec![Kind::I64; parameters.len()],
            result: Some(Kind::I64),
        },
        parameters: parameters.iter().map(|local| format!("v{local}")).collect(),
        locals,
        body,
    })
}

impl Lower<'_, '_> {
    fn label(&mut self, kind: &str) -> String {
        self.labels += 1;
        format!("{kind}{}", self.labels)
    }

    /// Moves `count` values from the stack to scratch locals, the last one to `t{count-1}`.
    fn take(&mut self, count: usize) {
        self.scratch = self.scratch.max(count);
        for index in (0..count).rev() {
            put!(self, "local.set t{index}");
        }
    }

    fn all(&mut self, values: &[Value]) -> Result<(), String> {
        values.iter().try_for_each(|value| self.value(value))
    }

    /// The labels for a thrown error and for a raise or panic; empty is the caller.
    fn edges(&self) -> (String, String) {
        let thrown = self.handlers.last().map(|handler| match handler {
            Handler::Catch(label) | Handler::Cleanup(label) => label.clone(),
        });
        let other = self.handlers.iter().rev().find_map(|handler| match handler {
            Handler::Cleanup(label) => Some(label.clone()),
            Handler::Catch(_) => None,
        });
        (thrown.unwrap_or_default(), other.unwrap_or_default())
    }

    /// Whether anything can observe this kind of failure.
    fn observed(&self, failure: i64) -> bool {
        if failure == PANICKED {
            self.output.needs.cleanups
        } else {
            self.output.needs.errors
        }
    }

    /// Ends the running code. For an error, `error` is already set.
    fn fail(&mut self, failure: i64) {
        if !self.observed(failure) {
            return put!(self, "unreachable");
        }
        let (thrown, other) = self.edges();
        let label = if failure == THROWN { thrown } else { other };
        self.throws |= label.is_empty();
        put!(self, "i32.const {failure} global.set failed {}", leave(&label, &label));
    }

    /// Panics if the i32 on the stack is not zero.
    fn fail_if(&mut self) {
        put!(self, "if failed");
        self.fail(PANICKED);
        put!(self, "end");
    }

    /// Throws an error of arithmetic if the i32 on the stack is not zero.
    fn fault_if(&mut self, fault: i64) {
        put!(self, "if failed");
        if self.observed(THROWN) {
            put!(self, "i32.const {fault} global.set error");
        }
        self.fail(THROWN);
        put!(self, "end");
    }

    /// Calls a function of the runtime that can fail in this way.
    fn checked(&mut self, name: &str, failure: i64) {
        put!(self, "call {name}");
        if self.observed(failure) {
            let (thrown, other) = self.edges();
            let label = if failure == THROWN { thrown } else { other };
            self.throws |= label.is_empty();
            put!(self, "global.get failed if leave {} end", leave(&label, &label));
        }
    }

    /// An object with the values on the stack as its fields.
    fn object(&mut self, schema: i64, fields: usize) {
        self.take(fields);
        put!(
            self,
            "i32.const {} call alloc local.tee p i64.const {schema} i64.store",
            8 + 8 * fields
        );
        for index in 0..fields {
            put!(self, "local.get p local.get t{index} i64.store offset={}", 8 + 8 * index);
        }
        put!(self, "local.get p i64.extend_i32_u");
    }

    fn call(&mut self, function: usize) -> Result<(), String> {
        if self.output.waiting().is_some_and(|waiting| waiting.functions.contains(&function)) {
            return unsupported("this call of a function that waits");
        }
        self.output.wanted.insert(function);
        let (thrown, other) = self.edges();
        if other.is_empty() {
            self.calls.insert(function);
        }
        put!(self, "call {} ?{function}:{thrown}:{other}", function_name(function));
        Ok(())
    }

    fn import(&mut self, name: &'static str) -> Result<(), String> {
        if self.output.tenant.is_some() {
            return unsupported("printing or a clock in a tenant VM");
        }
        self.output.imports.insert(name);
        put!(self, "call {name}");
        Ok(())
    }

    fn condition(&mut self, value: &Value) -> Result<(), String> {
        self.value(value)?;
        put!(self, "i32.wrap_i64");
        Ok(())
    }

    fn value(&mut self, value: &Value) -> Result<(), String> {
        match value {
            Value::Int(value) => put!(self, "i64.const {value}"),
            Value::Text(text) => {
                let address = self.output.text(text);
                put!(self, "i64.const {address}");
            }
            Value::Local(index) => put!(self, "local.get v{index}"),
            Value::Unary(Unary::Not, operand) => {
                self.value(operand)?;
                put!(self, "i64.const 1 i64.xor");
            }
            Value::Unary(Unary::Negate, operand) => {
                self.value(operand)?;
                self.take(1);
                put!(self, "local.get t0 i64.const {} i64.eq", i64::MIN);
                self.fault_if(OVERFLOW);
                put!(self, "i64.const 0 local.get t0 i64.sub");
            }
            Value::Unary(Unary::ToDouble, operand) => {
                self.value(operand)?;
                put!(self, "f64.convert_i64_s i64.reinterpret_f64");
            }
            Value::Unary(Unary::NegateDouble, operand) => {
                self.value(operand)?;
                put!(self, "i64.const {} i64.xor", i64::MIN);
            }
            Value::Binary(Binary::Double(op), left, right) => self.double(*op, left, right)?,
            Value::Binary(op, left, right) => self.binary(*op, left, right)?,
            Value::Choose(condition, yes, no) => {
                self.condition(condition)?;
                put!(self, "if choose =>i64");
                self.value(yes)?;
                put!(self, "else");
                self.value(no)?;
                put!(self, "end");
            }
            Value::New(class, _, fields) => {
                self.all(fields)?;
                self.object(*class as i64 + 1, fields.len());
            }
            Value::Product(schema, fields) => {
                self.all(fields)?;
                self.object(*schema, fields.len());
            }
            Value::Sum(schema, tag, payload) => {
                put!(self, "i64.const {schema} i64.const {tag}");
                match payload {
                    Some(payload) => self.value(payload)?,
                    None => put!(self, "i64.const 0"),
                }
                put!(self, "call sum");
            }
            Value::SumTest(_, tag, sum) => {
                self.value(sum)?;
                put!(self, "i32.wrap_i64 i64.load offset=8 i64.const {tag} i64.eq i64.extend_i32_u");
            }
            Value::SumUnwrap(schema, tag, sum) => {
                self.value(sum)?;
                self.take(1);
                put!(self, "local.get t0 i32.wrap_i64 i64.load offset=8 i64.const {tag} i64.ne");
                self.fault_if(if *schema < RESULT_SCHEMAS { OPTION_UNWRAP } else { RESULT_UNWRAP });
                put!(self, "local.get t0 i32.wrap_i64 i64.load offset=16");
            }
            Value::SumUnwrapOr(_, sum, fallback) => {
                self.value(sum)?;
                self.value(fallback)?;
                self.take(2);
                put!(
                    self,
                    "local.get t0 i32.wrap_i64 i64.load offset=16 local.get t1 \
                     local.get t0 i32.wrap_i64 i64.load offset=8 i64.const 1 i64.eq select"
                );
            }
            Value::InterfaceCast(object) => self.value(object)?,
            Value::InterfaceCall(targets, receiver, arguments) => {
                self.value(receiver)?;
                self.all(arguments)?;
                let count = arguments.len() + 1;
                self.take(count);
                let done = self.label("called");
                put!(self, "block {done} =>i64");
                for (class, function) in targets.list() {
                    put!(self, "local.get t0 i32.wrap_i64 i64.load i64.const {} i64.eq if class", class + 1);
                    (0..count).for_each(|index| put!(self, "local.get t{index}"));
                    self.call(function)?;
                    put!(self, "br {done} end");
                }
                put!(self, "unreachable end");
            }
            Value::Field(_, field, object) | Value::TextField(_, field, object) => {
                self.value(object)?;
                put!(self, "i32.wrap_i64 i64.load offset={}", 8 + 8 * field);
            }
            Value::Call(function, arguments) => {
                self.all(arguments)?;
                self.call(*function)?;
            }
            Value::CallOrdered(function, arguments, slots) => {
                self.all(arguments)?;
                self.take(arguments.len());
                for slot in 0..arguments.len() {
                    let at = slots.iter().position(|known| *known == slot).ok_or("E_NOMINAL_ARGUMENT_ORDER")?;
                    put!(self, "local.get t{at}");
                }
                self.call(*function)?;
            }
            Value::ProductIndex(_, count, product, index) => {
                self.value(product)?;
                self.value(index)?;
                self.take(2);
                put!(self, "local.get t1 i64.const {count} i64.ge_u");
                self.fail_if();
                put!(
                    self,
                    "local.get t0 i32.wrap_i64 local.get t1 i32.wrap_i64 i32.const 3 i32.shl i32.add i64.load offset=8"
                );
            }
            Value::ArrayNew(elements) => {
                self.all(elements)?;
                self.take(elements.len());
                // `t` may be used again by an enclosing value only after this.
                let array = elements.len();
                self.scratch = self.scratch.max(array + 1);
                put!(self, "call array_new local.set t{array}");
                for index in 0..elements.len() {
                    put!(self, "local.get t{array} local.get t{index} call array_add");
                }
                put!(self, "local.get t{array}");
            }
            Value::ArraySize(array) => {
                self.value(array)?;
                put!(self, "i32.wrap_i64 i64.load");
            }
            Value::ArrayGet(array, index) => {
                self.value(array)?;
                self.value(index)?;
                self.checked("array_get", PANICKED);
            }
            // An array keeps its address when it grows, so its view is the array itself.
            Value::ArrayView(array) => self.value(array)?,
            Value::Viewed(view) => put!(self, "local.get v{view}"),
            Value::ArrayGetCopy(schema, array, index) => {
                self.value(array)?;
                self.value(index)?;
                self.take(2);
                put!(self, "local.get t1 local.get t0 i32.wrap_i64 i64.load i64.lt_u if some =>i64");
                put!(
                    self,
                    "i64.const {schema} i64.const 1 local.get t0 local.get t1 call array_get call sum else"
                );
                put!(self, "i64.const {schema} i64.const 0 i64.const 0 call sum end")
            }
            Value::ArrayAdd(array, element, _) | Value::FlatArrayAdd(_, array, element) => {
                self.value(array)?;
                self.value(element)?;
                put!(self, "call array_add i64.const 0");
            }
            Value::ArraySet(array, index, element, _) | Value::FlatArraySet(_, array, index, element) => {
                self.value(array)?;
                self.value(index)?;
                self.value(element)?;
                self.checked("array_set", PANICKED);
                put!(self, "i64.const 0");
            }
            Value::ArrayPop(schema, array) => {
                self.value(array)?;
                put!(self, "i64.const {schema} call array_pop");
            }
            Value::TextLength(text) => {
                self.value(text)?;
                put!(self, "call text_length");
            }
            Value::TextCodepoints(text) => {
                self.value(text)?;
                put!(self, "call text_codepoints");
            }
            Value::TextFromCodepoints(schema, array) => {
                self.value(array)?;
                put!(self, "i64.const {schema} call text_from_codepoints");
            }
            Value::StartsWith(text, part) => self.pair(text, part, "text_starts")?,
            Value::TextContains(text, part) => self.pair(text, part, "text_contains")?,
            Value::TextSplit(text, part) => {
                self.value(text)?;
                self.value(part)?;
                self.checked("text_split", PANICKED);
            }
            Value::Replace(text, part, with) => {
                self.value(text)?;
                self.value(part)?;
                self.value(with)?;
                self.checked("text_replace", PANICKED);
            }
            Value::TrapCall(schema, is_result, operand) => self.trap(*schema, *is_result, operand)?,
            Value::TrapFlat(layers, value) => {
                self.output.found.errors = true;
                let TrapLayers { target, inner, option, .. } = *layers;
                self.value(value)?;
                let kind = if option { 2 } else { i32::from(inner != target) };
                if self.output.needs.errors {
                    put!(self, "i64.const {target} i32.const {kind} call trap_flat");
                }
            }
            Value::ToText(ty, value) => {
                self.value(value)?;
                self.append_text(*ty)?;
            }
            Value::Print(ty, stderr, newline, value) => {
                if *stderr {
                    return unsupported("printing to stderr");
                }
                self.value(value)?;
                self.append_text(*ty)?;
                self.take(1);
                put!(
                    self,
                    "local.get t0 i32.wrap_i64 i32.const 8 i32.add local.get t0 i32.wrap_i64 i32.load"
                );
                self.import("print_str")?;
                if *newline {
                    self.import("print_newline")?;
                }
                put!(self, "i64.const 0");
            }
            Value::Process(ProcessOp::UniqueId) => return unsupported("process.unique_id"),
            Value::Process(ProcessOp::MonotonicNs) => self.import("monotonic_ns")?,
            Value::Process(ProcessOp::UnixMs) => self.import("unix_ms")?,
            // One turn of an actor runs at a time, so a loan of its state needs no lock.
            Value::Block(code, result) | Value::StateGuard(code, result) | Value::ActorInline(code, result) => {
                self.statements(code)?;
                self.value(result)?;
            }
            Value::Http(..) | Value::HttpServe(..) => return unsupported("HTTP"),
            Value::Cli(op @ (CliOp::EnvState | CliOp::EnvText), arguments) => self.environment(op, arguments)?,
            Value::Cli(op, arguments) if self.output.tenant.is_none() => self.local_request(op, arguments)?,
            Value::Cli(op, arguments) => self.actor_operation(op, arguments)?,
            Value::Await(_, pending)
                if self.output.tenant.is_none()
                    && matches!(
                        &**pending,
                        Value::Cli(
                            CliOp::ActorAwaitSpawn | CliOp::ActorAwaitRequest(_) | CliOp::ActorAwaitRequestV2(_) | CliOp::ActorAwaitDone,
                            _
                        )
                    ) =>
            {
                self.value(pending)?
            }

            Value::CliStaticSelect(..) | Value::CliMixedSelect(..) => return unsupported("select"),
            Value::TaskSpawn(..) | Value::TaskSpawnV2(..) | Value::TaskSpawnV3(..) | Value::ChannelNew(..) => {
                return unsupported("a task or channel");
            }
            Value::Await(_, pending)
                if self.output.tenant.is_some() && matches!(&**pending, Value::Cli(CliOp::Nio(NioOp::ThreadJoin(_)), _)) =>
            {
                return Err(tenant::NO_THREADS.into());
            }
            Value::TrapAwait(schema, operand) => self.trap(*schema, false, operand)?,
            Value::Await(_, pending) if self.output.tenant.is_none() => self.wait(pending)?,
            Value::Await(_, pending) if self.output.tenant.is_some() => match &**pending {
                Value::SuspCall(function, arguments) if self.places_in(value) > self.places_in(pending) => {
                    self.wait_for_call(*function, arguments)?;
                }
                // It never has to wait for anything.
                Value::SuspCall(function, arguments) => {
                    self.all(arguments)?;
                    self.call(*function)?;
                }
                _ if wait::asks_host(value).is_some() => self.wait_for_host(value)?,
                _ => return unsupported("this await"),
            },
            Value::SuspCall(..) | Value::HeldAwait(..) | Value::Await(..) => return unsupported("await"),
            Value::StreamSink(..) | Value::PipeOpen(..) => return unsupported("a stream"),
            Value::Row(..) => return Err("E_NOMINAL_ROW_PLACE".into()),
        }
        Ok(())
    }

    fn pair(&mut self, left: &Value, right: &Value, function: &str) -> Result<(), String> {
        self.value(left)?;
        self.value(right)?;
        put!(self, "call {function}");
        Ok(())
    }

    /// `trap!`: what the operand throws becomes `Err`, everything else passes.
    fn trap(&mut self, schema: i64, is_result: bool, operand: &Value) -> Result<(), String> {
        self.output.found.errors = true;
        let (caught, done) = (self.label("caught"), self.label("trapped"));
        put!(self, "block {done} =>i64 block {caught}");
        if !is_result {
            put!(self, "i64.const {schema} i64.const 1");
        }
        self.handlers.push(Handler::Catch(caught));
        let value = self.value(operand);
        self.handlers.pop();
        value?;
        if !is_result {
            put!(self, "call sum");
        }
        put!(self, "br {done} end i64.const {schema} i64.const 0");
        self.caught();
        put!(self, "call sum end");
        Ok(())
    }

    /// The record of the error that was just caught.
    fn caught(&mut self) {
        if self.output.needs.errors {
            put!(self, "call caught");
        } else {
            put!(self, "i64.const 0");
        }
    }

    fn append_text(&mut self, ty: Ty) -> Result<(), String> {
        match ty {
            Ty::Text => {}
            Ty::Int => put!(self, "call text_from_int"),
            Ty::Bool => {
                let (yes, no) = (self.output.text("true"), self.output.text("false"));
                put!(self, "i32.wrap_i64 if choose =>i64 i64.const {yes} else i64.const {no} end");
            }
            Ty::Double => return unsupported("a double as text"),
            _ => return unsupported("this value as text"),
        }
        Ok(())
    }

    /// A `double` is kept as its 64 bits, so only these operations see a number.
    fn double(&mut self, op: DoubleOp, left: &Value, right: &Value) -> Result<(), String> {
        for side in [left, right] {
            self.value(side)?;
            put!(self, "f64.reinterpret_i64");
        }
        let (code, result) = match op {
            DoubleOp::Add => ("add", "i64.reinterpret_f64"),
            DoubleOp::Sub => ("sub", "i64.reinterpret_f64"),
            DoubleOp::Mul => ("mul", "i64.reinterpret_f64"),
            DoubleOp::Div => ("div", "i64.reinterpret_f64"),
            DoubleOp::Eq => ("eq", "i64.extend_i32_u"),
            DoubleOp::Ne => ("ne", "i64.extend_i32_u"),
            DoubleOp::Lt => ("lt", "i64.extend_i32_u"),
            DoubleOp::Le => ("le", "i64.extend_i32_u"),
            DoubleOp::Gt => ("gt", "i64.extend_i32_u"),
            DoubleOp::Ge => ("ge", "i64.extend_i32_u"),
        };
        put!(self, "f64.{code} {result}");
        Ok(())
    }

    fn binary(&mut self, op: Binary, left: &Value, right: &Value) -> Result<(), String> {
        if matches!(op, Binary::And | Binary::Or) {
            self.condition(left)?;
            put!(self, "if choose =>i64");
            if op == Binary::Or {
                put!(self, "i64.const 1 else");
                self.value(right)?;
            } else {
                self.value(right)?;
                put!(self, "else i64.const 0");
            }
            put!(self, "end");
            return Ok(());
        }
        self.value(left)?;
        self.value(right)?;
        match op {
            Binary::Add | Binary::Sub => {
                // It overflowed when the sign cannot come from these operands.
                self.take(2);
                self.scratch = self.scratch.max(3);
                let (code, other) = if op == Binary::Add { ("add", "t2") } else { ("sub", "t1") };
                put!(self, "local.get t0 local.get t1 i64.{code} local.set t2");
                put!(self, "local.get t0 local.get {other} i64.xor");
                match op {
                    Binary::Add => put!(self, "local.get t1 local.get t2 i64.xor"),
                    _ => put!(self, "local.get t0 local.get t2 i64.xor"),
                }
                put!(self, "i64.and i64.const 0 i64.lt_s");
                self.fault_if(OVERFLOW);
                put!(self, "local.get t2");
            }
            Binary::Mul => self.checked("mul", THROWN),
            // These trap on zero, and division also on the one quotient that does not fit.
            Binary::Div => {
                if self.observed(THROWN) {
                    self.take(2);
                    put!(self, "local.get t1 i64.eqz");
                    self.fault_if(ZERO_DIVISOR);
                    put!(
                        self,
                        "local.get t0 i64.const {} i64.eq local.get t1 i64.const -1 i64.eq i32.and",
                        i64::MIN
                    );
                    self.fault_if(OVERFLOW);
                    put!(self, "local.get t0 local.get t1");
                }
                put!(self, "i64.div_s");
            }
            Binary::Rem | Binary::Mod => {
                if self.observed(THROWN) {
                    self.take(2);
                    put!(self, "local.get t1 i64.eqz");
                    self.fault_if(ZERO_DIVISOR);
                    put!(self, "local.get t0 local.get t1");
                }
                put!(self, "{}", if op == Binary::Rem { "i64.rem_s" } else { "call mod" });
            }
            Binary::BitAnd => put!(self, "i64.and"),
            Binary::BitOr => put!(self, "i64.or"),
            Binary::BitXor => put!(self, "i64.xor"),
            Binary::ShiftLeft | Binary::LogicalShiftRight | Binary::ArithmeticShiftRight => {
                self.take(2);
                put!(self, "local.get t1 i64.const 63 i64.gt_u");
                self.fault_if(SHIFT_COUNT);
                let code = match op {
                    Binary::ShiftLeft => "shl",
                    Binary::LogicalShiftRight => "shr_u",
                    _ => "shr_s",
                };
                put!(self, "local.get t0 local.get t1 i64.{code}");
            }
            Binary::Eq | Binary::Ne | Binary::Lt | Binary::Le | Binary::Gt | Binary::Ge => {
                let code = match op {
                    Binary::Eq => "eq",
                    Binary::Ne => "ne",
                    Binary::Lt => "lt_s",
                    Binary::Le => "le_s",
                    Binary::Gt => "gt_s",
                    _ => "ge_s",
                };
                put!(self, "i64.{code} i64.extend_i32_u");
            }
            Binary::Concat => put!(self, "call text_concat"),
            Binary::TextEq => put!(self, "call text_equal"),
            Binary::TextNe => put!(self, "call text_equal i64.const 1 i64.xor"),
            Binary::And | Binary::Or | Binary::Double(_) => unreachable!(),
        }
        Ok(())
    }

    /// Leaves the function with the value on the stack, after the cleanups around it.
    fn finish_return(&mut self) {
        let Some(scope) = self.protects.last_mut() else {
            return put!(self, "return");
        };
        scope.returned = true;
        let (kind, value, cleanup) = (scope.kind, scope.value, scope.cleanup.clone());
        put!(self, "local.set v{value} i64.const {RETURNED} local.set v{kind} br {cleanup}");
    }

    fn finish_loop_exit(&mut self, continues: bool) -> Result<(), String> {
        let loops = self.breaks.len();
        if let Some(scope) = self.protects.last_mut().filter(|scope| scope.loops == loops) {
            let exit = if continues { CONTINUED } else { BROKE };
            scope.continued |= continues;
            scope.broke |= !continues;
            let (kind, cleanup) = (scope.kind, scope.cleanup.clone());
            put!(self, "i64.const {exit} local.set v{kind} br {cleanup}");
            return Ok(());
        }
        let targets = if continues { &self.continues } else { &self.breaks };
        let target = targets.last().cloned().ok_or("E_NOMINAL_LOOP_TARGET")?;
        put!(self, "br {target}");
        Ok(())
    }

    /// Statements and then a cleanup, on every way out. There is one copy of the cleanup;
    /// the locals `kind` and `value` remember where to go afterwards.
    fn protect(&mut self, body: &[Instruction], kind: usize, value: usize, cleanup: &[Instruction], finally: bool) -> Result<(), String> {
        self.output.found = Needs {
            errors: true,
            cleanups: true,
        };
        let (start, escaped, done) = (self.label("cleanup"), self.label("escaped"), self.label("cleaned"));
        self.protects.push(Protected {
            kind,
            value,
            cleanup: start.clone(),
            loops: self.breaks.len(),
            returned: false,
            broke: false,
            continued: false,
        });
        put!(self, "block {start}");
        self.handlers.push(Handler::Cleanup(start));
        let written = self.statements(body);
        self.handlers.pop();
        let exits = self.protects.pop().ok_or("E_CLEANUP_SCOPE")?;
        written?;
        put!(self, "i64.const 0 local.set v{kind} end");
        put!(self, "global.get failed if pending");
        put!(self, "global.get failed i32.const 3 i32.add i64.extend_i32_u local.set v{kind}");
        put!(
            self,
            "global.get error i64.extend_i32_s local.set v{value} i32.const 0 global.set failed end"
        );
        put!(self, "block {done} block {escaped}");
        self.handlers.push(Handler::Cleanup(escaped));
        let written = self.statements(cleanup);
        self.handlers.pop();
        written?;
        put!(self, "br {done} end");
        if finally {
            self.second_error(kind, value);
        } else {
            self.fail(PANICKED);
        }
        put!(self, "end");
        if exits.returned {
            put!(self, "local.get v{kind} i64.const {RETURNED} i64.eq if again local.get v{value}");
            self.finish_return();
            put!(self, "end");
        }
        for (used, exit) in [(exits.broke, BROKE), (exits.continued, CONTINUED)] {
            if used {
                put!(self, "local.get v{kind} i64.const {exit} i64.eq if again");
                self.finish_loop_exit(exit == CONTINUED)?;
                put!(self, "end");
            }
        }
        put!(self, "local.get v{kind} i64.const {CONTINUED} i64.gt_s if again");
        put!(self, "local.get v{value} i32.wrap_i64 global.set error");
        put!(self, "local.get v{kind} i32.wrap_i64 i32.const 3 i32.sub global.set failed");
        let (thrown, other) = self.edges();
        self.throws |= other.is_empty();
        put!(self, "{} end", leave(&thrown, &other));
        Ok(())
    }

    /// Starts code that computes this value, and is left out if the function goes on after it. False if that cannot be.
    fn guard(&mut self, value: &Value) -> bool {
        let skips = self.skipping();
        if skips {
            let count = self.places_in(value);
            self.runs(count);
            put!(self, "if runs");
        }
        skips
    }

    /// A failure left a `finally`. It takes the place of how the statements had ended, but
    /// a panic stays. When another error was on its way, it is a panic inside an actor;
    /// outside, a raise also stays when the new error is only thrown.
    fn second_error(&mut self, kind: usize, value: usize) {
        if self.output.tenant.is_some() {
            put!(self, "local.get v{kind} i64.const {CONTINUED} i64.gt_s if second");
        } else {
            put!(self, "local.get v{kind} i64.const {} i64.eq if second", CONTINUED + PANICKED);
        }
        self.fail(PANICKED);
        put!(self, "end");
        if self.output.tenant.is_none() {
            put!(self, "local.get v{kind} i64.const {} i64.eq", CONTINUED + RAISED);
            put!(self, "global.get failed i32.const {THROWN} i32.eq i32.and if raised");
            put!(self, "local.get v{value} i32.wrap_i64 global.set error");
            put!(self, "i32.const {RAISED} global.set failed end");
        }
        let (thrown, other) = self.edges();
        self.throws |= other.is_empty();
        put!(self, "{}", leave(&thrown, &other));
    }

    /// The body of a loop, with `continue` leaving `round` and `break` leaving `exit`.
    fn round(&mut self, body: &[Instruction], round: &str, exit: &str) -> Result<(), String> {
        self.breaks.push(exit.into());
        self.continues.push(round.into());
        put!(self, "block {round}");
        self.statements(body)?;
        put!(self, "end");
        self.breaks.pop();
        self.continues.pop();
        Ok(())
    }

    fn statements(&mut self, code: &[Instruction]) -> Result<(), String> {
        if !self.skipping() {
            return code.iter().try_for_each(|instruction| self.statement(instruction));
        }
        // When the function goes on at a later place, everything before that is skipped.
        let groups = code.chunk_by(|one, next| self.places_in_statement(one) + self.places_in_statement(next) == 0);
        for group in groups.collect::<Vec<_>>() {
            let count = self.places_in_code(group);
            self.runs(count);
            put!(self, "if runs");
            self.skip(count > 0);
            group.iter().try_for_each(|instruction| self.statement(instruction))?;
            self.skip(true);
            put!(self, "end");
        }
        Ok(())
    }

    /// Whether statements are skipped one by one. Nothing is in a function that does not wait.
    fn skipping(&self) -> bool {
        self.resumable.as_ref().is_some_and(|own| own.skips)
    }

    fn skip(&mut self, skips: bool) {
        if let Some(own) = &mut self.resumable {
            own.skips = skips;
        }
    }

    fn statement(&mut self, instruction: &Instruction) -> Result<(), String> {
        {
            match instruction {
                Instruction::Cover(_) => {}
                Instruction::Let(index, value) | Instruction::Set(index, value) => {
                    self.value(value)?;
                    put!(self, "local.set v{index}");
                }
                Instruction::SetField(_, field, ty, object, value, moved) => {
                    self.value(object)?;
                    self.value(value)?;
                    self.take(2);
                    let offset = 8 + 8 * field;
                    if matches!(ty, Ty::Array(_)) {
                        // One array cannot be both the old and the new owner.
                        self.scratch = self.scratch.max(3);
                        put!(
                            self,
                            "local.get t0 i32.wrap_i64 i64.load offset={offset} local.tee t2 local.get t1 i64.eq"
                        );
                        self.fail_if();
                        if !moved {
                            put!(self, "local.get t2 call array_drop");
                        }
                    }
                    put!(self, "local.get t0 i32.wrap_i64 local.get t1 i64.store offset={offset}");
                }
                Instruction::For(init, condition, step, body, scratch) => {
                    if *scratch != LoopScratch::None {
                        return unsupported("a loop over host input");
                    }
                    let (exit, next, round) = (self.label("exit"), self.label("next"), self.label("round"));
                    self.statements(init)?;
                    put!(self, "block {exit} loop {next}");
                    let guarded = self.guard(condition);
                    self.condition(condition)?;
                    put!(self, "i32.eqz br_if {exit}{}", if guarded { " end" } else { "" });
                    self.round(body, &round, &exit)?;
                    self.statements(step)?;
                    put!(self, "br {next} end end");
                }
                Instruction::ForEach(array, counter, element, source, body) => {
                    let (exit, next, round) = (self.label("exit"), self.label("next"), self.label("round"));
                    // The length when the loop starts.
                    let length = self.loops;
                    self.loops += 1;
                    let guarded = self.guard(source);
                    let end = if guarded { "end" } else { "" };
                    self.value(source)?;
                    put!(self, "local.tee v{array} i32.wrap_i64 i64.load local.set n{length}");
                    put!(self, "i64.const 0 local.set v{counter} {end} block {exit} loop {next}");
                    if guarded {
                        put!(self, "local.get place i32.eqz if round");
                    }
                    put!(self, "local.get v{counter} local.get n{length} i64.ge_u br_if {exit}");
                    put!(
                        self,
                        "local.get v{array} local.get v{counter} call array_get local.set v{element} {end}"
                    );
                    if let Some(own) = &mut self.resumable {
                        own.lengths.push(length);
                    }
                    self.round(body, &round, &exit)?;
                    if let Some(own) = &mut self.resumable {
                        own.lengths.pop();
                    }
                    put!(
                        self,
                        "local.get v{counter} i64.const 1 i64.add local.set v{counter} br {next} end end"
                    );
                }
                Instruction::Loop(body, _) => {
                    let (exit, next, round) = (self.label("exit"), self.label("next"), self.label("round"));
                    put!(self, "block {exit} loop {next}");
                    self.round(body, &round, &exit)?;
                    put!(self, "br {next} end end");
                }
                Instruction::Break => self.finish_loop_exit(false)?,
                Instruction::Continue => self.finish_loop_exit(true)?,
                Instruction::Protect(body, kind, value, cleanup, finally) => self.protect(body, *kind, *value, cleanup, *finally)?,
                Instruction::Try(body, failure, catch) => {
                    self.output.found.errors = true;
                    let (handler, done) = (self.label("catch"), self.label("tried"));
                    put!(self, "block {done} block {handler}");
                    let count = self.places_in_code(catch);
                    if count > 0 {
                        let skip = self.places_in_code(body);
                        self.goes_on(skip, count);
                        put!(self, "br_if {handler}");
                    }
                    self.handlers.push(Handler::Catch(handler));
                    let tried = self.statements(body);
                    self.handlers.pop();
                    tried?;
                    put!(self, "br {done} end");
                    if count > 0 {
                        put!(self, "local.get place i32.eqz if caught");
                    }
                    self.caught();
                    put!(self, "local.set v{failure}{}", if count > 0 { " end" } else { "" });
                    self.statements(catch)?;
                    put!(self, "end");
                }
                Instruction::Throw(error) | Instruction::Raise(error) => {
                    self.value(error)?;
                    put!(self, "i32.wrap_i64 global.set error");
                    self.fail(if matches!(instruction, Instruction::Throw(_)) {
                        THROWN
                    } else {
                        RAISED
                    });
                }
                Instruction::Panic(error) => {
                    self.value(error)?;
                    put!(self, "drop");
                    self.fail(PANICKED);
                }
                Instruction::Return(value) => {
                    match value {
                        Some(value) => self.value(value)?,
                        None => put!(self, "i64.const 0"),
                    }
                    self.finish_return();
                }
                Instruction::If(condition, yes, no) => {
                    let (before, count) = (self.places_in(condition), self.places_in_code(yes));
                    if before + count + self.places_in_code(no) > 0 {
                        // Going on in one of the two, the condition is not asked again.
                        self.runs(before);
                        put!(self, "if decide =>i32");
                        self.condition(condition)?;
                        put!(self, "else");
                        self.goes_on(0, count);
                        put!(self, "end");
                    } else {
                        self.condition(condition)?;
                    }
                    put!(self, "if choose");
                    self.statements(yes)?;
                    if !no.is_empty() {
                        put!(self, "else");
                        self.statements(no)?;
                    }
                    put!(self, "end");
                }
                Instruction::Eval(value) => {
                    self.value(value)?;
                    put!(self, "drop");
                }
                Instruction::DropArray(old) => {
                    self.value(old)?;
                    put!(self, "call array_drop");
                }
            }
        }
        Ok(())
    }
}
