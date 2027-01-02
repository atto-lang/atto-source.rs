//! Typed messages as bytes: MessagePack frames of wire version 2.
//!
//! A frame is `[2, schema, digest, payload]`. `schema` names the type, and `digest` is the SHA-256 of its shape, so
//! a frame for another type never reaches an actor. The shapes known to every backend are `B`, `I`, `S`, `T[...]` and
//! `A[...]`. Three more are needed here: `O[T]` is an Option, `[]` or `[value]`. `R[T,E]` is a Result,
//! `[true, value]` or `[false, error]`. `N` is no value, nil.
//!
//! Only the shortest form of every number and length is accepted, so a value has one encoding.
use crate::asm::{Function, Kind, Signature};
use crate::runtime::function;
use crate::sha256::sha256;
use crate::unsupported;
use Kind::{I32, I64};
use atto_nominal_source::{ActorType, ActorValueLayout, ERROR_HAS_FIELDS, ERROR_SCHEMA, Program};
use std::collections::BTreeMap;
use std::fmt::Write;

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Shape {
    Int,
    Bool,
    Text,
    Nothing,
    /// An object: its schema in memory and its fields.
    Record(i64, Vec<Shape>),
    Option(i64, Box<Shape>),
    Result(i64, Box<(Shape, Shape)>),
    Array(Box<Shape>),
    /// The record of an error, whatever its class. Only frames have them.
    Error,
    /// One of these records. Its schema in memory says which. Only frames have them.
    OneOf(Vec<Shape>),
}

impl Shape {
    pub fn of(layout: &ActorValueLayout) -> Result<Shape, String> {
        Self::node(layout, layout.root)
    }

    fn node(layout: &ActorValueLayout, index: u64) -> Result<Shape, String> {
        let node = &layout.nodes[index as usize];
        let edges = &layout.edges[node.child_begin as usize..][..node.child_count as usize];
        let mut children = edges
            .iter()
            .map(|child| Self::node(layout, *child))
            .collect::<Result<Vec<_>, _>>()?;
        let mut only = || children.pop().map(Box::new).ok_or_else(|| "E_NOMINAL_WASM_SHAPE".to_string());
        Ok(match node.kind {
            1 => Shape::Int,
            2 => Shape::Bool,
            3 => Shape::Text,
            4 => Shape::Record(node.schema, children),
            5 => Shape::Nothing,
            6 => Shape::Option(node.schema, only()?),
            7 => {
                let error = *only()?;
                Shape::Result(node.schema, Box::new((*only()?, error)))
            }
            8 => Shape::Array(only()?),
            12 => Shape::OneOf(children),
            11 => Shape::Error,
            _ => return unsupported("a message, argument or state field with bytes or a channel in it"),
        })
    }

    pub fn has_error(&self) -> bool {
        match self {
            Shape::Error => true,
            Shape::Record(_, fields) | Shape::OneOf(fields) => fields.iter().any(Shape::has_error),
            Shape::Option(_, value) | Shape::Array(value) => value.has_error(),
            Shape::Result(_, both) => both.0.has_error() || both.1.has_error(),
            Shape::Int | Shape::Bool | Shape::Text | Shape::Nothing => false,
        }
    }

    pub fn descriptor(&self) -> String {
        let list = |shapes: &[Shape]| shapes.iter().map(Shape::descriptor).collect::<Vec<_>>().join(",");
        match self {
            Shape::Int => "I".into(),
            Shape::Bool => "B".into(),
            Shape::Text => "S".into(),
            Shape::Nothing => "N".into(),
            Shape::Record(_, fields) => format!("T[{}]", list(fields)),
            Shape::Option(_, value) => format!("O[{}]", value.descriptor()),
            Shape::Result(_, both) => format!("R[{},{}]", both.0.descriptor(), both.1.descriptor()),
            Shape::Array(element) => format!("A[{}]", element.descriptor()),
            Shape::Error => "E".into(),
            // Only in frames, which no other compiler reads.
            Shape::OneOf(records) => format!("F[{}]", list(records)),
        }
    }
}

/// A type that crosses the boundary of an actor.
pub struct Wire {
    pub name: String,
    pub shape: Shape,
}

impl Wire {
    pub fn of(ty: &ActorType) -> Result<Wire, String> {
        Ok(Wire {
            name: ty.name.clone(),
            shape: Shape::of(&ty.layout)?,
        })
    }

    pub fn schema(&self) -> String {
        format!("atto.type.v1.{}", hex(&sha256(self.name.as_bytes())))
    }

    /// Everything of a frame before its payload.
    pub fn prefix(&self) -> Vec<u8> {
        let schema = self.schema();
        // A text of 32 to 255 bytes.
        let mut out = vec![0x94, 2, 0xd9, schema.len() as u8];
        out.extend_from_slice(schema.as_bytes());
        out.extend([0xc4, 32]);
        let shape = format!("oreslang.actor.shape.v2/{}", self.shape.descriptor());
        out.extend(sha256(shape.as_bytes()));
        out
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

/// The words of an error before its own fields: code, message, and what its fields are.
const ERROR_FIELDS: usize = 3;
/// Only the number of an object that was written before. Otherwise it gets the next one.
const KNOWN_OUT: &str = "
    local.get value i32.wrap_i64 i64.load i64.const 0 i64.lt_s if known
      i64.const 0 local.get value i32.wrap_i64 i64.load i64.sub call put_int return
    end
    i32.const 0 call put
    global.get objects i32.const 1 i32.add global.set objects
    local.get value i32.wrap_i64 i64.const 0 global.get objects i64.extend_i32_u i64.sub i64.store";
/// The object with this number, unless it follows. `objects` is the array of those that were read.
const KNOWN_IN: &str = "
    call get_int local.tee value i64.eqz i32.eqz if known
      global.get objects i64.extend_i32_u local.get value i64.const 1 i64.sub call array_get return
    end";
const NUMBERED: &str = "global.get objects i64.extend_i32_u local.get value call array_add";

/// One reader and one writer for every shape in use.
#[derive(Default)]
pub struct Codec {
    known: BTreeMap<Shape, usize>,
    functions: Vec<Function>,
    /// For frames. The same object can be in several places there. The first time it is 0 and its contents, and then its
    /// number, from 1. Writing puts the number, negative, over the first word of the object.
    held: bool,
    /// The fields of each error class, or None if this compiler cannot keep one.
    errors: Vec<Option<Vec<Shape>>>,
}

impl Codec {
    /// Its functions are `held_write{n}` and `held_read{n}`.
    pub fn held(program: &Program) -> Codec {
        let fields = |class: &Option<Vec<ActorValueLayout>>| class.as_ref()?.iter().map(|field| Shape::of(field).ok()).collect();
        Codec {
            held: true,
            errors: program.error_layouts.iter().map(fields).collect(),
            ..Codec::default()
        }
    }

    /// Whether every error can be written.
    pub fn takes_errors(&self) -> bool {
        self.errors.iter().all(Option::is_some)
    }

    /// The number `n` of the functions `write{n}` and `read{n}`.
    pub fn of(&mut self, shape: &Shape) -> usize {
        if let Some(index) = self.known.get(shape) {
            return *index;
        }
        let index = self.known.len();
        self.known.insert(shape.clone(), index);
        let (write, read) = match shape {
            Shape::Int => ("local.get value call put_int".into(), "call get_int".into()),
            Shape::Bool => (
                "local.get value i32.wrap_i64 i32.const 194 i32.add call put".into(),
                "call get local.tee at i32.const 195 i32.gt_u local.get at i32.const 194 i32.lt_u i32.or \
                 if wrong call refuse i64.const 0 return end local.get at i32.const 194 i32.sub i64.extend_i32_u"
                    .into(),
            ),
            Shape::Text => ("local.get value call put_text".into(), "call get_text".into()),
            Shape::Nothing => (
                "i32.const 192 call put".into(),
                "call get i32.const 192 i32.ne if wrong call refuse end i64.const 0".to_string(),
            ),
            Shape::Record(schema, fields) => {
                let mut write = format!("i32.const {} call put_array", fields.len());
                let mut read = format!(
                    "i32.const {} call get_exactly i32.const {} call alloc local.tee at i64.const {schema} i64.store",
                    fields.len(),
                    8 + 8 * fields.len()
                );
                if self.held {
                    write = format!("{KNOWN_OUT} {write}");
                    read = format!("{KNOWN_IN} {read} local.get at i64.extend_i32_u local.set value {NUMBERED}");
                }
                for (at, field) in fields.iter().enumerate() {
                    let (field, offset) = (self.of(field), 8 + 8 * at);
                    let _ = write!(write, " local.get value i32.wrap_i64 i64.load offset={offset} call write{field}");
                    let _ = write!(read, " local.get at call read{field} i64.store offset={offset}");
                }
                (write, read + " local.get at i64.extend_i32_u")
            }
            Shape::Option(schema, value) => {
                let value = self.of(value);
                (
                    format!(
                        "local.get value i32.wrap_i64 i64.load offset=8 i64.const 1 i64.eq if some \
                         i32.const 1 call put_array local.get value i32.wrap_i64 i64.load offset=16 call write{value} \
                         else i32.const 0 call put_array end"
                    ),
                    format!(
                        "call get_array local.tee at i32.eqz if none i64.const {schema} i64.const 0 i64.const 0 call sum return end \
                         local.get at i32.const 1 i32.ne if wrong call refuse end \
                         i64.const {schema} i64.const 1 call read{value} call sum"
                    ),
                )
            }
            Shape::Result(schema, both) => {
                let (yes, no, is) = (self.of(&both.0), self.of(&both.1), self.of(&Shape::Bool));
                (
                    format!(
                        "i32.const 2 call put_array local.get value i32.wrap_i64 i64.load offset=8 call write{is} \
                         local.get value i32.wrap_i64 i32.load offset=8 if yes \
                         local.get value i32.wrap_i64 i64.load offset=16 call write{yes} \
                         else local.get value i32.wrap_i64 i64.load offset=16 call write{no} end"
                    ),
                    format!(
                        "i32.const 2 call get_exactly call read{is} i32.wrap_i64 if yes =>i64 \
                         i64.const {schema} i64.const 1 call read{yes} call sum \
                         else i64.const {schema} i64.const 0 call read{no} call sum end"
                    ),
                )
            }
            // The number of an object that was written before, or 0, which of the records it is, and the record.
            Shape::OneOf(records) => {
                let mut write = String::from(
                    "local.get value i32.wrap_i64 i64.load i64.const 0 i64.lt_s if known
                       i64.const 0 local.get value i32.wrap_i64 i64.load i64.sub call put_int return
                     end i64.const 0 call put_int ",
                );
                let mut read = format!("{KNOWN_IN} call get_int local.set value ");
                for (at, record) in records.iter().enumerate() {
                    let Shape::Record(schema, _) = record else { continue };
                    let record = self.of(record);
                    let _ = write!(
                        write,
                        "local.get value i32.wrap_i64 i64.load i64.const {schema} i64.eq if record{at}
                         i64.const {at} call put_int local.get value call write{record} return end "
                    );
                    let _ = write!(
                        read,
                        "local.get value i64.const {at} i64.eq if record{at} call read{record} return end "
                    );
                }
                (write + "unreachable", read + "call refuse i64.const 0")
            }
            // The code word says the class. One with fields has their number and kinds after the message.
            Shape::Error => {
                let load = |at: usize| format!("local.get value i32.wrap_i64 i64.load offset={}", 8 + 8 * at);
                let mut write = format!("{KNOWN_OUT} {} call put_int {} call put_text ", load(0), load(1));
                let mut read = format!(
                    "{KNOWN_IN} i32.const {} call alloc local.tee at i64.extend_i32_u local.set value {NUMBERED}
                     local.get at i64.const {ERROR_SCHEMA} i64.store
                     local.get at call get_int i64.store offset=8 local.get at call get_text i64.store offset=16 ",
                    8 + 8 * (ERROR_FIELDS + self.errors.iter().flatten().map(Vec::len).max().unwrap_or(0))
                );
                for (class, fields) in self.errors.clone().into_iter().enumerate() {
                    let fields = fields.unwrap_or_default();
                    if fields.is_empty() {
                        continue;
                    }
                    let is = format!(
                        "{} i64.const {} i64.and i64.const {} i64.eq if class{class} ",
                        load(0),
                        !0xffff_ffff_i64,
                        ERROR_HAS_FIELDS | (class as i64 + 1) << 32
                    );
                    write += &format!("{is} {} call put_int ", load(2));
                    read += &format!("{is} local.get at call get_int i64.store offset=24 ");
                    for (at, field) in fields.iter().enumerate() {
                        let (field, at) = (self.of(field), ERROR_FIELDS + at);
                        write += &format!("{} call write{field} ", load(at));
                        read += &format!("local.get at call read{field} i64.store offset={} ", 8 + 8 * at);
                    }
                    write += "end ";
                    read += "end ";
                }
                (write, read + "local.get value")
            }
            Shape::Array(element) if self.held => {
                let element = self.of(element);
                (
                    format!(
                        "local.get value i32.wrap_i64 i32.load local.set count {KNOWN_OUT} local.get count call put_array \
                         block done loop next local.get at local.get count i32.ge_u br_if done \
                         local.get value i32.wrap_i64 i32.load offset=16 local.get at i32.const 3 i32.shl i32.add i64.load \
                         call write{element} local.get at i32.const 1 i32.add local.set at br next end end"
                    ),
                    format!(
                        "{KNOWN_IN} call array_new local.set value {NUMBERED} call get_array local.set count \
                         block done loop next local.get at local.get count i32.ge_u br_if done \
                         local.get value call read{element} call array_add \
                         local.get at i32.const 1 i32.add local.set at br next end end local.get value"
                    ),
                )
            }
            Shape::Array(element) => {
                let element = self.of(element);
                (
                    format!(
                        "local.get value i32.wrap_i64 i32.load local.tee count call put_array \
                         block done loop next local.get at local.get count i32.ge_u br_if done \
                         local.get value local.get at i64.extend_i32_u call array_get call write{element} \
                         local.get at i32.const 1 i32.add local.set at br next end end"
                    ),
                    format!(
                        "call get_array local.set count call array_new local.set value \
                         block done loop next local.get at local.get count i32.ge_u br_if done \
                         local.get value call read{element} call array_add \
                         local.get at i32.const 1 i32.add local.set at br next end end local.get value"
                    ),
                )
            }
        };
        let locals = |names: &[(&str, Kind)]| names.iter().map(|(name, kind)| ((*name).into(), *kind)).collect();
        let (mut write, mut read): (String, String) = (write, read);
        if self.held {
            for code in [&mut write, &mut read] {
                *code = code.replace("call write", "call held_write").replace("call read", "call held_read");
            }
        }
        let prefix = if self.held { "held_" } else { "" };
        self.functions.push(Function {
            name: format!("{prefix}write{index}"),
            signature: Signature {
                parameters: vec![I64],
                result: None,
            },
            parameters: vec!["value".into()],
            locals: locals(&[("at", I32), ("count", I32)]),
            body: write,
        });
        self.functions.push(Function {
            name: format!("{prefix}read{index}"),
            signature: Signature {
                parameters: vec![],
                result: Some(I64),
            },
            parameters: vec![],
            locals: locals(&[("value", I64), ("at", I32), ("count", I32)]),
            body: read,
        });
        index
    }

    /// Only the functions above. The helpers they call are those of the other codec.
    pub fn only(self) -> Vec<Function> {
        self.functions
    }

    /// The functions above and the helpers they call. The helpers work at `cursor`, never at or after `limit`. What
    /// does not fit or is not a valid frame sets `refused`; the caller tests it once at the end.
    pub fn functions(self) -> Vec<Function> {
        // Byte, size, what to add, and the values this form is for.
        let forms: [(u32, u32, i64, i64, i64); 8] = [
            (0xcc, 1, 0, 128, 255),
            (0xcd, 2, 0, 256, 65535),
            (0xce, 4, 0, 65536, 4294967295),
            (0xcf, 8, 0, 4294967296, i64::MAX),
            (0xd0, 1, -256, -128, -33),
            (0xd1, 2, -65536, -32768, -129),
            (0xd2, 4, -4294967296, -2147483648, -32769),
            (0xd3, 8, 0, i64::MIN, -2147483649),
        ];
        let (mut put_int, mut get_int) = (String::new(), String::new());
        for (byte, size, add, low, high) in forms {
            let range = format!("local.get value i64.const {low} i64.ge_s local.get value i64.const {high} i64.le_s i32.and");
            let _ = write!(
                put_int,
                "{range} if form i32.const {byte} call put local.get value i32.const {size} call put_big return end "
            );
            let _ = write!(
                get_int,
                "local.get byte i32.const {byte} i32.eq if form
                 i32.const {size} call get_big i64.const {add} i64.add local.set value
                 {range} i32.eqz if wrong call refuse end local.get value return end "
            );
        }
        let mut functions = self.functions;
        functions.extend([
            function("refuse", &[], None, &[], "i32.const 1 global.set refused"),
            function(
                "copy",
                &[("to", I32), ("from", I32), ("count", I32)],
                None,
                &[],
                "
                block words loop next
                  local.get count i32.const 8 i32.lt_u br_if words
                  local.get to local.get from i64.load i64.store
                  local.get to i32.const 8 i32.add local.set to
                  local.get from i32.const 8 i32.add local.set from
                  local.get count i32.const 8 i32.sub local.set count
                  br next
                end end
                block done loop next
                  local.get count i32.eqz br_if done
                  local.get to local.get from i32.load8_u i32.store8
                  local.get to i32.const 1 i32.add local.set to
                  local.get from i32.const 1 i32.add local.set from
                  local.get count i32.const 1 i32.sub local.set count
                  br next
                end end",
            ),
            function(
                "clear",
                &[("from", I32), ("to", I32)],
                None,
                &[],
                "
                block done loop next
                  local.get from local.get to i32.ge_u br_if done
                  local.get from i64.const 0 i64.store
                  local.get from i32.const 8 i32.add local.set from
                  br next
                end end",
            ),
            function(
                "put",
                &[("byte", I32)],
                None,
                &[],
                "
                global.get cursor global.get limit i32.ge_u if full call refuse return end
                global.get cursor local.get byte i32.store8
                global.get cursor i32.const 1 i32.add global.set cursor",
            ),
            // The lowest `size` bytes of a number, the highest of them first.
            function(
                "put_big",
                &[("value", I64), ("size", I32)],
                None,
                &[],
                "
                loop next
                  local.get size i32.const 1 i32.sub local.set size
                  local.get value local.get size i64.extend_i32_u i64.const 3 i64.shl i64.shr_u i32.wrap_i64
                  i32.const 255 i32.and call put
                  local.get size br_if next
                end",
            ),
            function(
                "put_bytes",
                &[("from", I32), ("count", I32)],
                None,
                &[],
                "
                local.get count global.get limit global.get cursor i32.sub i32.gt_u if full call refuse return end
                global.get cursor local.get from local.get count call copy
                global.get cursor local.get count i32.add global.set cursor",
            ),
            function(
                "put_int",
                &[("value", I64)],
                None,
                &[],
                &format!(
                    "
                local.get value i64.const -32 i64.ge_s local.get value i64.const 127 i64.le_s i32.and if short
                  local.get value i32.wrap_i64 i32.const 255 i32.and call put return end
                {put_int}"
                ),
            ),
            function(
                "put_array",
                &[("count", I32)],
                None,
                &[],
                "
                local.get count i32.const 16 i32.lt_u if short
                  local.get count i32.const 144 i32.or call put return end
                local.get count i32.const 65536 i32.lt_u if middle
                  i32.const 220 call put local.get count i64.extend_i32_u i32.const 2 call put_big return end
                i32.const 221 call put local.get count i64.extend_i32_u i32.const 4 call put_big",
            ),
            function(
                "put_text",
                &[("text", I64)],
                None,
                &[("count", I32)],
                "
                local.get text i32.wrap_i64 i32.load local.tee count i32.const 32 i32.lt_u if short
                  local.get count i32.const 160 i32.or call put
                else local.get count i32.const 256 i32.lt_u if middle
                  i32.const 217 call put local.get count call put
                else local.get count i32.const 65536 i32.lt_u if long
                  i32.const 218 call put local.get count i64.extend_i32_u i32.const 2 call put_big
                else
                  i32.const 219 call put local.get count i64.extend_i32_u i32.const 4 call put_big
                end end end
                local.get text i32.wrap_i64 i32.const 8 i32.add local.get count call put_bytes",
            ),
            function(
                "get",
                &[],
                Some(I32),
                &[],
                "
                global.get cursor global.get limit i32.ge_u if empty call refuse i32.const 0 return end
                global.get cursor i32.load8_u
                global.get cursor i32.const 1 i32.add global.set cursor",
            ),
            function(
                "get_big",
                &[("size", I32)],
                Some(I64),
                &[("value", I64)],
                "
                loop next
                  local.get value i64.const 8 i64.shl call get i64.extend_i32_u i64.add local.set value
                  local.get size i32.const 1 i32.sub local.tee size br_if next
                end
                local.get value",
            ),
            function(
                "get_int",
                &[],
                Some(I64),
                &[("byte", I32), ("value", I64)],
                &format!(
                    "
                call get local.tee byte i32.const 128 i32.lt_u if small local.get byte i64.extend_i32_u return end
                local.get byte i32.const 224 i32.ge_u if negative local.get byte i32.const 256 i32.sub i64.extend_i32_s return end
                {get_int} call refuse i64.const 0"
                ),
            ),
            // The number of elements, each of which takes at least one byte.
            function(
                "get_array",
                &[],
                Some(I32),
                &[("byte", I32), ("count", I64)],
                "
                call get local.tee byte i32.const 240 i32.and i32.const 144 i32.eq if short =>i64
                  local.get byte i32.const 15 i32.and i64.extend_i32_u
                else local.get byte i32.const 220 i32.eq if middle =>i64
                  i32.const 2 call get_big local.tee count i64.const 16 i64.lt_u if wrong call refuse end local.get count
                else local.get byte i32.const 221 i32.eq if long =>i64
                  i32.const 4 call get_big local.tee count i64.const 65536 i64.lt_u if wrong call refuse end local.get count
                else call refuse i64.const 0 end end end
                i32.wrap_i64 call get_room",
            ),
            // `count` if that many bytes are left and nothing was refused, or 0.
            function(
                "get_room",
                &[("count", I32)],
                Some(I32),
                &[],
                "
                local.get count global.get limit global.get cursor i32.sub i32.gt_u if wrong call refuse end
                global.get refused if nothing i32.const 0 return end
                local.get count",
            ),
            function(
                "get_exactly",
                &[("count", I32)],
                None,
                &[],
                "
                call get_array local.get count i32.ne if wrong call refuse end",
            ),
            function(
                "get_text",
                &[],
                Some(I64),
                &[("byte", I32), ("count", I64), ("size", I32), ("text", I32)],
                "
                call get local.tee byte i32.const 224 i32.and i32.const 160 i32.eq if short =>i64
                  local.get byte i32.const 31 i32.and i64.extend_i32_u
                else local.get byte i32.const 217 i32.eq if middle =>i64
                  i32.const 1 call get_big local.tee count i64.const 32 i64.lt_u if wrong call refuse end local.get count
                else local.get byte i32.const 218 i32.eq if long =>i64
                  i32.const 2 call get_big local.tee count i64.const 256 i64.lt_u if wrong call refuse end local.get count
                else local.get byte i32.const 219 i32.eq if huge =>i64
                  i32.const 4 call get_big local.tee count i64.const 65536 i64.lt_u if wrong call refuse end local.get count
                else call refuse i64.const 0 end end end end
                i32.wrap_i64 call get_room local.tee size i64.extend_i32_u call text_new local.set text
                global.get cursor local.get size call utf8 i32.eqz if wrong call refuse end
                local.get text i32.const 8 i32.add global.get cursor local.get size call copy
                global.get cursor local.get size i32.add global.set cursor
                local.get text i64.extend_i32_u",
            ),
            // Whether these bytes are UTF-8: no surrogates and nothing longer than it has to be.
            function(
                "utf8",
                &[("at", I32), ("count", I32)],
                Some(I32),
                &[("end", I32), ("byte", I32), ("more", I32), ("low", I32), ("high", I32)],
                "
                local.get at local.get count i32.add local.set end
                block done loop next
                  local.get at local.get end i32.ge_u br_if done
                  local.get at i32.load8_u local.set byte
                  local.get at i32.const 1 i32.add local.set at
                  local.get byte i32.const 128 i32.lt_u br_if next
                  local.get byte i32.const 194 i32.lt_u local.get byte i32.const 244 i32.gt_u i32.or if lead i32.const 0 return end
                  i32.const 1 i32.const 2 i32.const 3 local.get byte i32.const 240 i32.lt_u select
                  local.get byte i32.const 224 i32.lt_u select local.set more
                  i32.const 160 i32.const 144 i32.const 128 local.get byte i32.const 240 i32.eq select
                  local.get byte i32.const 224 i32.eq select local.set low
                  i32.const 159 i32.const 143 i32.const 191 local.get byte i32.const 244 i32.eq select
                  local.get byte i32.const 237 i32.eq select local.set high
                  local.get more local.get end local.get at i32.sub i32.gt_u if cut i32.const 0 return end
                  loop follow
                    local.get at i32.load8_u local.tee byte local.get low i32.lt_u
                    local.get byte local.get high i32.gt_u i32.or if wrong i32.const 0 return end
                    i32.const 128 local.set low i32.const 191 local.set high
                    local.get at i32.const 1 i32.add local.set at
                    local.get more i32.const 1 i32.sub local.tee more br_if follow
                  end
                  br next
                end end
                i32.const 1",
            ),
            // Moves past `count` bytes if they are the ones at `same`.
            function(
                "expect",
                &[("same", I32), ("count", I32)],
                Some(I32),
                &[],
                "
                local.get count global.get limit global.get cursor i32.sub i32.gt_u if short i32.const 0 return end
                global.get cursor local.get same local.get count call bytes_equal i32.eqz if other i32.const 0 return end
                global.get cursor local.get count i32.add global.set cursor
                i32.const 1",
            ),
            // Whether everything was read and nothing refused.
            function(
                "finished",
                &[],
                Some(I32),
                &[],
                "
                global.get refused i32.eqz global.get cursor global.get limit i32.eq i32.and",
            ),
        ]);
        functions
    }
}
