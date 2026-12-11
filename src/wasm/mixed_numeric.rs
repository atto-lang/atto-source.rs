//! Exact signed-i64/binary64 comparison. Result is a mask of true predicates:
//! eq=1, ne=2, lt=4, le=8, gt=16, ge=32. Unordered makes only ne true.
//! Input conversion is guarded; neither an i64-to-f64 roundoff nor a Wasm
//! trapping conversion can decide an unequal comparison incorrectly.
use super::{Sig, I32, I64, F64, uleb};

// (i64, f64) -> i32; one i64 temporary at local 2.
// f64 constants are little-endian binary64 +/-2^63.
pub(super) const EXACT_BODY: &[u8] = &[
    0x20,1,0x20,1,0x62,0x04,0x40,0x41,2,0x0f,0x0b, // NaN: ne only
    0x20,1,0x44,0,0,0,0,0,0,0xe0,0x43,0x66,0x04,0x40,0x41,14,0x0f,0x0b, // f >= 2^63
    0x20,1,0x44,0,0,0,0,0,0,0xe0,0xc3,0x63,0x04,0x40,0x41,50,0x0f,0x0b, // f < -2^63
    0x20,1,0xb0,0x21,2, // safe i64.trunc_f64_s
    0x20,0,0x20,2,0x53,0x04,0x40,0x41,14,0x0f,0x0b, // i < trunc(f)
    0x20,0,0x20,2,0x55,0x04,0x40,0x41,50,0x0f,0x0b, // i > trunc(f)
    0x20,1,0x20,2,0xb9,0x64,0x04,0x40,0x41,14,0x0f,0x0b, // positive fraction
    0x20,1,0x20,2,0xb9,0x63,0x04,0x40,0x41,50,0x0f,0x0b, // negative fraction
    0x41,41,0x0b, // equal
];

pub(super) fn bodies(base: u32) -> [(Sig, Vec<u8>, Vec<u8>); 2] {
    // Reverse signature keeps source evaluation order. Its returned mask
    // still describes i64 versus f64; the caller reverses the predicate.
    let mut reverse = vec![0x20,1,0x20,0,0x10];
    uleb(&mut reverse, base as u64);
    reverse.push(0x0b);
    [(Sig(vec![I64,F64],vec![I32]),vec![1,1,I64],EXACT_BODY.to_vec()),
     (Sig(vec![F64,I64],vec![I32]),vec![0],reverse)]
}
