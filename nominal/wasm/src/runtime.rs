//! Memory, arrays and strings, written in the text form of `asm`.
//!
//! Every Atto value is an i64: an integer, 0 or 1, or the address of an object.
//! - object: its schema, then one i64 per field
//! - array: length, capacity, address of the elements
//! - String: byte length, then UTF-8 bytes. Memory after the bytes up to the next
//!   multiple of 8 is zero, because fresh memory is zero and never reused here.
//!
//! Objects and strings stay until the instance is dropped. The element block of an
//! array is reused once the array has outgrown or lost it.
use crate::asm::{Function, Kind, Signature};
use Kind::{I32, I64};

/// Addresses of reusable blocks, one list per power of two.
pub const FREE_LISTS: u32 = 16;
pub const DATA_START: u32 = FREE_LISTS + 32 * 4;

pub fn function(name: &str, parameters: &[(&str, Kind)], result: Option<Kind>, locals: &[(&str, Kind)], body: &str) -> Function {
    Function {
        name: name.into(),
        signature: Signature {
            parameters: parameters.iter().map(|(_, kind)| *kind).collect(),
            result,
        },
        parameters: parameters.iter().map(|(name, _)| (*name).into()).collect(),
        locals: locals.iter().map(|(name, kind)| ((*name).into(), *kind)).collect(),
        body: body.into(),
    }
}

/// For programs that catch errors or clean up: what a caught error is, and `trap!`.
/// `faults` and `absent` pair a number with the address of its message.
pub fn errors(error_schema: i64, faults: &[(i64, u32)], absent: (i64, u32)) -> Vec<Function> {
    let mut caught = String::from(
        "global.get error i64.extend_i32_s local.set error i32.const 0 global.set failed
        local.get error i64.const 0 i64.gt_s if given local.get error return end ",
    );
    for (fault, message) in faults {
        caught += &format!(
            "local.get error i64.const {fault} i64.eq if this
              i64.const {error_schema} i64.const 1 i64.const {message} call sum return end "
        );
    }
    caught += "unreachable";
    let (code, message) = absent;
    vec![
        function("caught", &[], Some(I64), &[("error", I64)], &caught),
        // Joins the two layers of a trapped value. `kind`: 0 when the inner value already is
        // the wanted Result, 1 for another Result, 2 for an Option.
        function(
            "trap_flat",
            &[("value", I64), ("target", I64), ("kind", I32)],
            Some(I64),
            &[("inner", I64)],
            &format!(
                "
            local.get value i32.wrap_i64 i64.load offset=16 local.set inner
            local.get value i32.wrap_i64 i64.load offset=8 i64.eqz if threw
              local.get target i64.const 0 local.get inner call sum return
            end
            local.get kind i32.eqz if same local.get inner return end
            local.get inner i32.wrap_i64 i64.load offset=8 i64.eqz i32.eqz if present
              local.get target i64.const 1 local.get inner i32.wrap_i64 i64.load offset=16 call sum return
            end
            local.get target i64.const 0
            local.get kind i32.const 2 i32.eq if option =>i64
              i64.const {error_schema} i64.const {code} i64.const {message} call sum
            else local.get inner i32.wrap_i64 i64.load offset=16 end
            call sum"
            ),
        ),
    ]
}

/// Lets a failure inside a runtime function reach its caller through the global `failed`
/// where that can be observed. Running out of memory still traps.
pub fn report_failures(functions: &mut [Function], panics: bool) {
    for function in functions {
        let failure = match function.name.as_str() {
            "mul" => "i32.const -1 global.set error i32.const 2 global.set failed i64.const 0 return",
            "array_get" | "text_split" | "text_replace" if panics => "i32.const 1 global.set failed i64.const 0 return",
            "array_set" if panics => "i32.const 1 global.set failed return",
            _ => continue,
        };
        function.body = function.body.replace("unreachable", failure);
    }
}

/// `schemas` holds the schema of `Error`.
pub fn functions(error_schema: i64, invalid_scalar: u32) -> Vec<Function> {
    vec![
        // Zeroed memory. Traps when the limit is reached.
        function("alloc", &[("size", I32)], Some(I32), &[("at", I32), ("end", I64), ("have", I64)], "
            global.get heap local.tee at i64.extend_i32_u
            local.get size i64.extend_i32_u i64.add i64.const 7 i64.add i64.const -8 i64.and local.set end
            memory.size i64.extend_i32_u i64.const 16 i64.shl local.set have
            local.get end local.get have i64.gt_u if grow
              local.get end local.get have i64.sub i64.const 65535 i64.add i64.const 16 i64.shr_u i32.wrap_i64
              memory.grow i32.const -1 i32.eq if full unreachable end
            end
            local.get end i32.wrap_i64 global.set heap
            local.get at"),
        function("mul", &[("a", I64), ("b", I64)], Some(I64), &[("r", I64)], "
            local.get a local.get b i64.mul local.set r
            local.get a i64.const 2147483648 i64.add i64.const 4294967296 i64.ge_u
            local.get b i64.const 2147483648 i64.add i64.const 4294967296 i64.ge_u i32.or if wide
              local.get a i64.eqz i32.eqz if nonzero
                local.get a i64.const -1 i64.eq if negate
                  local.get b i64.const -9223372036854775808 i64.eq if overflow unreachable end
                else
                  local.get r local.get a i64.div_s local.get b i64.ne if overflow unreachable end
                end
              end
            end
            local.get r"),
        // Euclidean modulus: never negative.
        function("mod", &[("a", I64), ("b", I64)], Some(I64), &[("r", I64)], "
            local.get a local.get b i64.rem_s local.tee r i64.const 0 i64.lt_s if negative =>i64
              local.get r local.get b i64.const 0 i64.lt_s if size =>i64
                i64.const 0 local.get b i64.sub else local.get b end i64.add
            else local.get r end"),
        // A block for 4, 8, 16 ... elements.
        function("block_take", &[("count", I32)], Some(I32), &[("list", I32), ("at", I32), ("n", I32)], "
            i32.const 0 local.set list
            local.get count local.set n
            block found loop next
              local.get n i32.const 4 i32.gt_u i32.eqz br_if found
              local.get n i32.const 1 i32.shr_u local.set n
              local.get list i32.const 4 i32.add local.set list
              br next
            end end
            local.get list i32.load offset=16 local.tee at if reuse
              local.get list local.get at i32.load i32.store offset=16
              local.get at return
            end
            local.get count i32.const 268435456 i32.ge_u if limit unreachable end
            local.get count i32.const 3 i32.shl call alloc"),
        function("block_give", &[("at", I32), ("count", I32)], None, &[("list", I32)], "
            local.get count i32.eqz if none return end
            i32.const 0 local.set list
            block found loop next
              local.get count i32.const 4 i32.gt_u i32.eqz br_if found
              local.get count i32.const 1 i32.shr_u local.set count
              local.get list i32.const 4 i32.add local.set list
              br next
            end end
            local.get at local.get list i32.load offset=16 i32.store
            local.get list local.get at i32.store offset=16"),
        function("array_new", &[], Some(I64), &[], "i32.const 24 call alloc i64.extend_i32_u"),
        function("array_add", &[("array", I64), ("value", I64)], None,
            &[("a", I32), ("length", I32), ("room", I32), ("more", I32), ("block", I32)], "
            local.get array i32.wrap_i64 local.tee a i32.load local.set length
            local.get a i32.load offset=8 local.set room
            local.get length local.get room i32.eq if full
              local.get room i32.const 1 i32.shl i32.const 4 local.get room select local.tee more call block_take local.set block
              local.get block local.get a i32.load offset=16 local.get length i32.const 3 i32.shl memory.copy
              local.get a i32.load offset=16 local.get room call block_give
              local.get a local.get block i32.store offset=16
              local.get a local.get more i32.store offset=8
            end
            local.get a i32.load offset=16 local.get length i32.const 3 i32.shl i32.add local.get value i64.store
            local.get a local.get length i32.const 1 i32.add i32.store"),
        function("array_get", &[("array", I64), ("index", I64)], Some(I64), &[("a", I32)], "
            local.get index local.get array i32.wrap_i64 local.tee a i64.load i64.ge_u if bounds unreachable end
            local.get a i32.load offset=16 local.get index i32.wrap_i64 i32.const 3 i32.shl i32.add i64.load"),
        function("array_set", &[("array", I64), ("index", I64), ("value", I64)], None, &[("a", I32)], "
            local.get index local.get array i32.wrap_i64 local.tee a i64.load i64.ge_u if bounds unreachable end
            local.get a i32.load offset=16 local.get index i32.wrap_i64 i32.const 3 i32.shl i32.add local.get value i64.store"),
        // `Some(last)` and a shorter array, or `None`.
        function("array_pop", &[("array", I64), ("schema", I64)], Some(I64), &[("a", I32), ("length", I64)], "
            local.get array i32.wrap_i64 local.tee a i64.load local.tee length i64.eqz if empty
              local.get schema i64.const 0 i64.const 0 call sum return
            end
            local.get a local.get length i64.const 1 i64.sub local.tee length i64.store
            local.get schema i64.const 1
            local.get a i32.load offset=16 local.get length i32.wrap_i64 i32.const 3 i32.shl i32.add i64.load call sum"),
        // The array has no owner any more.
        function("array_drop", &[("array", I64)], None, &[("a", I32)], "
            local.get array i32.wrap_i64 local.tee a i32.load offset=16 local.get a i32.load offset=8 call block_give
            local.get a i64.const 0 i64.store
            local.get a i64.const 0 i64.store offset=8
            local.get a i64.const 0 i64.store offset=16"),
        // An Option, a Result or an Error.
        function("sum", &[("schema", I64), ("tag", I64), ("payload", I64)], Some(I64), &[("at", I32)], "
            i32.const 24 call alloc local.tee at local.get schema i64.store
            local.get at local.get tag i64.store offset=8
            local.get at local.get payload i64.store offset=16
            local.get at i64.extend_i32_u"),
        function("text_new", &[("length", I64)], Some(I32), &[("at", I32)], "
            local.get length i64.const 1073741824 i64.gt_u if limit unreachable end
            local.get length i32.wrap_i64 i32.const 8 i32.add call alloc local.tee at local.get length i64.store
            local.get at"),
        function("text_concat", &[("left", I64), ("right", I64)], Some(I64), &[("at", I32), ("first", I32)], "
            local.get left i32.wrap_i64 i64.load local.get right i32.wrap_i64 i64.load i64.add call text_new local.set at
            local.get left i32.wrap_i64 i32.load local.set first
            local.get at i32.const 8 i32.add local.get left i32.wrap_i64 i32.const 8 i32.add local.get first memory.copy
            local.get at i32.const 8 i32.add local.get first i32.add
            local.get right i32.wrap_i64 i32.const 8 i32.add local.get right i32.wrap_i64 i32.load memory.copy
            local.get at i64.extend_i32_u"),
        // Whole words, the length first.
        function("text_equal", &[("left", I64), ("right", I64)], Some(I64), &[("a", I32), ("b", I32), ("end", I32)], "
            local.get left i32.wrap_i64 local.tee a i32.const 8 i32.add local.get a i32.load i32.add local.set end
            local.get right i32.wrap_i64 local.set b
            loop next
              local.get a i64.load local.get b i64.load i64.ne if differ i64.const 0 return end
              local.get b i32.const 8 i32.add local.set b
              local.get a i32.const 8 i32.add local.tee a local.get end i32.lt_u br_if next
            end
            i64.const 1"),
        function("bytes_equal", &[("a", I32), ("b", I32), ("count", I32)], Some(I32), &[], "
            block same loop next
              local.get count i32.eqz br_if same
              local.get a i32.load8_u local.get b i32.load8_u i32.ne if differ i32.const 0 return end
              local.get a i32.const 1 i32.add local.set a
              local.get b i32.const 1 i32.add local.set b
              local.get count i32.const 1 i32.sub local.set count
              br next
            end end
            i32.const 1"),
        // Where `part` starts in `text` at or after byte `from`, or -1. `part` is not empty.
        function("text_find", &[("text", I64), ("part", I64), ("from", I32)], Some(I32),
            &[("t", I32), ("p", I32), ("size", I32), ("length", I32)], "
            local.get text i32.wrap_i64 local.tee t i32.load local.set length
            local.get part i32.wrap_i64 local.tee p i32.load local.set size
            block none loop next
              local.get from local.get size i32.add local.get length i32.gt_u br_if none
              local.get t local.get from i32.add i32.load8_u offset=8 local.get p i32.load8_u offset=8 i32.eq if first
                local.get t local.get from i32.add i32.const 8 i32.add local.get p i32.const 8 i32.add local.get size call bytes_equal
                if found local.get from return end
              end
              local.get from i32.const 1 i32.add local.set from
              br next
            end end
            i32.const -1"),
        function("text_starts", &[("text", I64), ("part", I64)], Some(I64), &[("size", I32)], "
            local.get part i32.wrap_i64 i32.load local.tee size local.get text i32.wrap_i64 i32.load i32.gt_u if longer i64.const 0 return end
            local.get text i32.wrap_i64 i32.const 8 i32.add local.get part i32.wrap_i64 i32.const 8 i32.add local.get size
            call bytes_equal i64.extend_i32_u"),
        function("text_contains", &[("text", I64), ("part", I64)], Some(I64), &[], "
            local.get part i32.wrap_i64 i32.load i32.eqz if empty i64.const 1 return end
            local.get text local.get part i32.const 0 call text_find i32.const -1 i32.ne i64.extend_i32_u"),
        function("text_slice", &[("text", I64), ("from", I32), ("to", I32)], Some(I64), &[("at", I32)], "
            local.get to local.get from i32.sub i64.extend_i32_u call text_new local.tee at i32.const 8 i32.add
            local.get text i32.wrap_i64 i32.const 8 i32.add local.get from i32.add
            local.get to local.get from i32.sub memory.copy
            local.get at i64.extend_i32_u"),
        function("text_split", &[("text", I64), ("part", I64)], Some(I64), &[("array", I64), ("from", I32), ("at", I32)], "
            local.get part i32.wrap_i64 i32.load i32.eqz if empty unreachable end
            call array_new local.set array
            block done loop next
              local.get text local.get part local.get from call text_find local.tee at i32.const -1 i32.eq br_if done
              local.get array local.get text local.get from local.get at call text_slice call array_add
              local.get at local.get part i32.wrap_i64 i32.load i32.add local.set from
              br next
            end end
            local.get array local.get text local.get from local.get text i32.wrap_i64 i32.load call text_slice call array_add
            local.get array"),
        function("text_replace", &[("text", I64), ("part", I64), ("with", I64)], Some(I64),
            &[("count", I64), ("from", I32), ("at", I32), ("out", I32), ("end", I32)], "
            local.get part i32.wrap_i64 i32.load i32.eqz if empty unreachable end
            block counted loop next
              local.get text local.get part local.get from call text_find local.tee at i32.const -1 i32.eq br_if counted
              local.get count i64.const 1 i64.add local.set count
              local.get at local.get part i32.wrap_i64 i32.load i32.add local.set from
              br next
            end end
            local.get count i64.eqz if same local.get text return end
            local.get text i32.wrap_i64 i64.load
            local.get count local.get with i32.wrap_i64 i64.load local.get part i32.wrap_i64 i64.load i64.sub i64.mul i64.add
            call text_new local.tee out i32.const 8 i32.add local.set end
            i32.const 0 local.set from
            block done loop next
              local.get text local.get part local.get from call text_find local.tee at i32.const -1 i32.eq br_if done
              local.get end local.get text i32.wrap_i64 i32.const 8 i32.add local.get from i32.add local.get at local.get from i32.sub memory.copy
              local.get end local.get at local.get from i32.sub i32.add local.set end
              local.get end local.get with i32.wrap_i64 i32.const 8 i32.add local.get with i32.wrap_i64 i32.load memory.copy
              local.get end local.get with i32.wrap_i64 i32.load i32.add local.set end
              local.get at local.get part i32.wrap_i64 i32.load i32.add local.set from
              br next
            end end
            local.get end local.get text i32.wrap_i64 i32.const 8 i32.add local.get from i32.add
            local.get text i32.wrap_i64 i32.load local.get from i32.sub memory.copy
            local.get out i64.extend_i32_u"),
        // Unicode scalar values, not bytes.
        function("text_length", &[("text", I64)], Some(I64), &[("at", I32), ("end", I32), ("count", I64)], "
            local.get text i32.wrap_i64 i32.const 8 i32.add local.tee at local.get text i32.wrap_i64 i32.load i32.add local.set end
            block done loop next
              local.get at local.get end i32.eq br_if done
              local.get count local.get at i32.load8_u i32.const 192 i32.and i32.const 128 i32.ne i64.extend_i32_u i64.add local.set count
              local.get at i32.const 1 i32.add local.set at
              br next
            end end
            local.get count"),
        function("text_from_int", &[("value", I64)], Some(I64), &[("rest", I64), ("digits", I64), ("at", I32), ("end", I32)], "
            local.get value i64.const 0 i64.lt_s if negative =>i64 i64.const 0 local.get value i64.sub else local.get value end local.set rest
            local.get value i64.const 0 i64.lt_s i64.extend_i32_u i64.const 1 i64.add local.set digits
            local.get rest local.set value
            block counted loop next
              local.get value i64.const 10 i64.lt_u br_if counted
              local.get value i64.const 10 i64.div_u local.set value
              local.get digits i64.const 1 i64.add local.set digits
              br next
            end end
            local.get digits call text_new local.tee at i32.const 8 i32.add local.get digits i32.wrap_i64 i32.add local.set end
            local.get at i32.const 45 i32.store8 offset=8
            loop next
              local.get end i32.const 1 i32.sub local.tee end
              local.get rest i64.const 10 i64.rem_u i32.wrap_i64 i32.const 48 i32.add i32.store8
              local.get rest i64.const 10 i64.div_u local.tee rest i64.eqz i32.eqz br_if next
            end
            local.get at i64.extend_i32_u"),
        function("text_codepoints", &[("text", I64)], Some(I64), &[("array", I64), ("at", I32), ("end", I32), ("byte", I32), ("more", I32), ("value", I32)], "
            call array_new local.set array
            local.get text i32.wrap_i64 i32.const 8 i32.add local.tee at local.get text i32.wrap_i64 i32.load i32.add local.set end
            block done loop next
              local.get at local.get end i32.eq br_if done
              local.get at i32.load8_u local.tee byte i32.const 128 i32.lt_u if size
                i32.const 0 local.set more local.get byte local.set value
              else local.get byte i32.const 224 i32.lt_u if two
                i32.const 1 local.set more local.get byte i32.const 31 i32.and local.set value
              else local.get byte i32.const 240 i32.lt_u if three
                i32.const 2 local.set more local.get byte i32.const 15 i32.and local.set value
              else
                i32.const 3 local.set more local.get byte i32.const 7 i32.and local.set value
              end end end
              local.get at i32.const 1 i32.add local.set at
              block whole loop rest
                local.get more i32.eqz br_if whole
                local.get value i32.const 6 i32.shl local.get at i32.load8_u i32.const 63 i32.and i32.or local.set value
                local.get at i32.const 1 i32.add local.set at
                local.get more i32.const 1 i32.sub local.set more
                br rest
              end end
              local.get array local.get value i64.extend_i32_u call array_add
              br next
            end end
            local.get array"),
        // `Ok(text)`, or `Err` when a number is not a Unicode scalar value.
        function("text_from_codepoints", &[("array", I64), ("schema", I64)], Some(I64),
            &[("index", I64), ("value", I64), ("size", I64), ("count", I64), ("at", I32), ("out", I32)], &format!("
            local.get array i32.wrap_i64 i64.load local.set count
            block sized loop next
              local.get index local.get count i64.ge_u br_if sized
              local.get array local.get index call array_get local.tee value i64.const 1114112 i64.ge_u
              local.get value i64.const -2048 i64.and i64.const 55296 i64.eq i32.or if invalid
                local.get schema i64.const 0
                i64.const {error_schema} i64.const 1 i64.const {invalid_scalar} call sum call sum return
              end
              local.get size i64.const 1 i64.add
              local.get value i64.const 128 i64.ge_u i64.extend_i32_u i64.add
              local.get value i64.const 2048 i64.ge_u i64.extend_i32_u i64.add
              local.get value i64.const 65536 i64.ge_u i64.extend_i32_u i64.add local.set size
              local.get index i64.const 1 i64.add local.set index
              br next
            end end
            local.get size call text_new local.tee out i32.const 8 i32.add local.set at
            i64.const 0 local.set index
            block done loop next
              local.get index local.get count i64.ge_u br_if done
              local.get array local.get index call array_get local.set value
              local.get value i64.const 128 i64.lt_u if size
                local.get at local.get value i32.wrap_i64 i32.store8
                local.get at i32.const 1 i32.add local.set at
              else
                local.get value i64.const 2048 i64.lt_u if two
                  local.get at local.get value i64.const 6 i64.shr_u i32.wrap_i64 i32.const 192 i32.or i32.store8
                  local.get at i32.const 1 i32.add local.set at
                else
                  local.get value i64.const 65536 i64.lt_u if three
                    local.get at local.get value i64.const 12 i64.shr_u i32.wrap_i64 i32.const 224 i32.or i32.store8
                    local.get at i32.const 1 i32.add local.set at
                  else
                    local.get at local.get value i64.const 18 i64.shr_u i32.wrap_i64 i32.const 240 i32.or i32.store8
                    local.get at local.get value i64.const 12 i64.shr_u i32.wrap_i64 i32.const 63 i32.and i32.const 128 i32.or i32.store8 offset=1
                    local.get at i32.const 2 i32.add local.set at
                  end
                  local.get at local.get value i64.const 6 i64.shr_u i32.wrap_i64 i32.const 63 i32.and i32.const 128 i32.or i32.store8
                  local.get at i32.const 1 i32.add local.set at
                end
                local.get at local.get value i32.wrap_i64 i32.const 63 i32.and i32.const 128 i32.or i32.store8
                local.get at i32.const 1 i32.add local.set at
              end
              local.get index i64.const 1 i64.add local.set index
              br next
            end end
            local.get schema i64.const 1 local.get out i64.extend_i32_u call sum")),
    ]
}
