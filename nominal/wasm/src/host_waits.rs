//! `await` in a program of its own.
//!
//! Such a program has nothing else to run while it waits: tasks, channels and threads are refused. So the host finishes
//! the operation before its import returns, and a function that waits is an ordinary function. A host that has other work
//! meanwhile can suspend the whole instance inside the import.
//!
//! - `sleep_ms(ms)`
//! - `read_text(path, length)` is how many bytes the text has, or minus the length of the name of an `FsErrorKind`. The
//!   host keeps that text or name for `take_text`.
//! - `write_text(path, length, text, length)` is 0, or minus the length of such a name.
//! - `take_text(at)` writes what the host keeps to `at`.
//!
//! The environment is here too, because it needs `take_text`. Nothing waits for it, and neither operation fails.
//!
//! - `env_state(name, length)` is 0 for a variable that is set, 1 if it is not, 2 if the program may not read it and 3 for a
//!   name that no variable can have.
//! - `env_text(name, length)` is how many bytes its value has, which the host keeps, and 0 in every other state.
use crate::runtime::function;
use crate::{ERROR_SCHEMA, Function, Kind, Lower, NioOp, THROWN, Value, unsupported};
use atto_nominal_source::CliOp;

pub const TAKES_TEXT: &str = "take_text";
/// The longest sleep, a day, as in the native compilers.
const LONGEST_SLEEP: i64 = 86_400_000;
const SLEEP_ERROR: &str = "sleep duration: Invalid argument";

/// Written only for a program that uses files, because it needs the import.
pub fn taken_text() -> Function {
    function(
        "taken_text",
        &[("length", Kind::I32)],
        Some(Kind::I64),
        &[("at", Kind::I32)],
        "local.get length i32.const 8 i32.add call alloc local.tee at
         local.get length i64.extend_i32_u i64.store
         local.get at i32.const 8 i32.add call take_text
         local.get at i64.extend_i32_u",
    )
}

impl Lower<'_, '_> {
    pub(super) fn wait(&mut self, pending: &Value) -> Result<(), String> {
        // A turn ends before its sender goes on, so nothing, a deadline for example, would see that the actor waited.
        let program = self.output.program;
        if program.functions.get(self.index).is_none_or(|function| function.actor.is_some()) {
            return unsupported("an actor that waits");
        }
        match pending {
            Value::SuspCall(function, arguments) => {
                self.all(arguments)?;
                self.call(*function)
            }
            Value::HeldAwait(record, held, calls) => self.call_record(record, *held, calls),
            Value::Cli(CliOp::Nio(NioOp::Sleep), arguments) => {
                self.all(arguments)?;
                self.take(1);
                put!(self, "local.get t0 i64.const {LONGEST_SLEEP} i64.gt_u if failed");
                let message = self.output.text(SLEEP_ERROR);
                self.throw_text(&format!("i64.const {message}"));
                put!(self, "end local.get t0");
                self.import("sleep_ms")?;
                put!(self, "i64.const 0");
                Ok(())
            }
            Value::Cli(CliOp::Nio(op @ (NioOp::ReadText | NioOp::WriteText)), arguments) => {
                self.all(arguments)?;
                self.take(arguments.len());
                self.scratch = self.scratch.max(arguments.len() + 1);
                let (answer, reads) = (arguments.len(), *op == NioOp::ReadText);
                for text in 0..arguments.len() {
                    put!(
                        self,
                        "local.get t{text} i32.wrap_i64 i32.const 8 i32.add local.get t{text} i32.wrap_i64 i32.load"
                    );
                }
                self.import(if reads { "read_text" } else { "write_text" })?;
                self.output.imports.insert(TAKES_TEXT);
                put!(self, "i64.extend_i32_s local.tee t{answer} i64.const 0 i64.lt_s if failed");
                self.throw_text(&format!("i32.const 0 local.get t{answer} i32.wrap_i64 i32.sub call taken_text"));
                put!(self, "end");
                match reads {
                    true => put!(self, "local.get t{answer} i32.wrap_i64 call taken_text"),
                    false => put!(self, "i64.const 0"),
                }
                Ok(())
            }
            Value::Cli(CliOp::Nio(NioOp::HttpGet), _) => unsupported("http.get outside a TenantVM, whose host has a web client"),
            Value::Cli(CliOp::Nio(NioOp::ThreadJoin(_)), _) => unsupported("a thread"),
            Value::Cli(CliOp::TaskAwait, _) => unsupported("a task or channel"),
            Value::Http(..) => unsupported("HTTP"),
            _ => unsupported("this await"),
        }
    }

    /// Calls what a record names, if none of these functions has to end the turn.
    pub(super) fn call_record(&mut self, record: &Value, held: usize, calls: &[(i64, usize, Vec<Value>)]) -> Result<(), String> {
        self.value(record)?;
        let done = self.label("called");
        put!(self, "local.set v{held} block {done} =>i64");
        for (schema, function, arguments) in calls {
            put!(self, "local.get v{held} i32.wrap_i64 i64.load i64.const {schema} i64.eq if call");
            self.all(arguments)?;
            self.call(*function)?;
            put!(self, "br {done} end");
        }
        put!(self, "unreachable end");
        Ok(())
    }

    pub(super) fn environment(&mut self, op: &CliOp, arguments: &[Value]) -> Result<(), String> {
        if self.output.tenant.is_some() {
            return unsupported("the environment in a tenant VM");
        }
        self.all(arguments)?;
        self.take(1);
        put!(
            self,
            "local.get t0 i32.wrap_i64 i32.const 8 i32.add local.get t0 i32.wrap_i64 i32.load"
        );
        if *op == CliOp::EnvState {
            self.import("env_state")?;
            put!(self, "i64.extend_i32_s");
        } else {
            self.import("env_text")?;
            self.output.imports.insert(TAKES_TEXT);
            put!(self, "call taken_text");
        }
        Ok(())
    }

    /// Throws an `Error` with the String that this code gives as its message.
    fn throw_text(&mut self, message: &str) {
        put!(
            self,
            "i64.const {ERROR_SCHEMA} i64.const 0 {message} call sum i32.wrap_i64 global.set error"
        );
        self.fail(THROWN);
    }
}
