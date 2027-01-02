//! Keeps the enums with fields that an actor holds between two turns.
//!
//! A turn's memory is given back after it, so what the state still refers to
//! has to move out of the way first. Every such record is copied once to the end
//! of the heap, then the copies slide down to where the turn started. Word 1 of a
//! record is free, so the old record keeps the address of its copy there: a part
//! that two values share stays shared, and a small value cannot grow.
//!
//! Only enums of plain values get here. They cannot contain themselves, so the
//! depth of the calls has a fixed bound.
use super::{uleb, Emit, Frame, Layout, Sig, StateText, H_ALLOC, I32, I64, KEPT, MARK};
use crate::ast::Type;
use crate::check::TProgram;

/// The free word of a record: 0, or the final address of its copy plus 1.
const MOVED: u32 = 4;
const HEAP: u32 = 1;

pub(super) fn names(p: &TProgram) -> Vec<String> {
    if !super::keeps_state_records(p) { return Vec::new(); }
    std::iter::once("atto.keep_text".into())
        .chain(p.state_records.keys().map(|i| format!("atto.keep_record.{i}"))).collect()
}

/// The function that keeps a value of type `ty`, if it can refer to memory.
fn keeper(p: &TProgram, l: &Layout, ty: Type) -> Option<u32> {
    match ty {
        Type::Str => Some(l.state_records_base),
        Type::Data(i) => {
            let at = p.state_records.keys().position(|k| *k == i).expect("every enum in state is listed");
            Some(l.state_records_base + 1 + at as u32)
        }
        _ => None,
    }
}

/// `(value, mark, delta) -> value` for text and for every enum. Memory below
/// `mark` stays where it is. A copy lies `delta` above its final address.
pub(super) fn bodies(p: &TProgram, l: &Layout) -> Vec<(Sig, Vec<u8>)> {
    if !super::keeps_state_records(p) { return Vec::new(); }
    let (mark, delta) = (1, 2);
    let make = |locals: &[Type]| {
        let mut e = super::state_emit(l, 3 + locals.len() as u32);
        e.code = super::locals_decl(locals);
        e
    };
    let mut out = Vec::new();

    // Text is `address << 32 | length`.
    let (from, len, to) = (3, 4, 5);
    let mut e = make(&[Type::Bool; 3]);
    e.get(0); e.op(0xA7); e.set(len);
    e.get(0); e.i64c(32); e.op(0x88); e.op(0xA7); e.set(from);
    e.get(len); e.op(0x45); e.get(from); e.get(mark); e.op(0x49); e.op(0x72); // empty, or below mark
    e.open(0x04, 0x40, Frame::Other);
    e.get(0); e.op(0x0F);
    e.close();
    e.get(len); e.i32c(7); e.op(0x6A); e.i32c(-8); e.op(0x71); // records stay aligned
    e.call(l.helper(H_ALLOC)); e.set(to);
    e.get(to); e.get(from); e.get(len); e.code.extend_from_slice(&[0xFC, 0x0A, 0, 0]); // memory.copy
    e.get(to); e.get(delta); e.op(0x6B); e.op(0xAD); e.i64c(32); e.op(0x86);
    e.get(len); e.op(0xAD); e.op(0x84);
    e.op(0x0B);
    out.push((Sig(vec![I64, I32, I32], vec![I64]), e.code));

    for variants in p.state_records.values() {
        let to = 3;
        let mut e = make(&[Type::Bool]);
        e.get(0); e.get(mark); e.op(0x49);
        e.open(0x04, 0x40, Frame::Other);
        e.get(0); e.op(0x0F);
        e.close();
        e.get(0); e.load_i32(MOVED);
        e.open(0x04, 0x40, Frame::Other);
        e.get(0); e.load_i32(MOVED); e.i32c(1); e.op(0x6B); e.op(0x0F);
        e.close();
        for (tag, fields) in variants.iter().enumerate() {
            let size = 8 + 8 * fields.len() as i32;
            e.get(0); e.load_i32(0); e.i32c(tag as i32); e.op(0x46);
            e.open(0x04, 0x40, Frame::Other);
            e.i32c(size); e.call(l.helper(H_ALLOC)); e.set(to);
            e.get(to); e.get(0); e.i32c(size); e.code.extend_from_slice(&[0xFC, 0x0A, 0, 0]); // memory.copy
            e.get(0); e.get(to); e.get(delta); e.op(0x6B); e.i32c(1); e.op(0x6A); e.store_i32(MOVED);
            for (index, ty) in fields.iter().enumerate() {
                let Some(keep) = keeper(p, l, *ty) else { continue };
                let at = 8 + 8 * index as u32;
                e.get(to);
                e.get(to); super::field_op(&mut e.code, *ty, at, false);
                e.get(mark); e.get(delta); e.call(keep);
                super::field_op(&mut e.code, *ty, at, true);
            }
            e.get(to); e.get(delta); e.op(0x6B); e.op(0x0F);
            e.close();
        }
        e.op(0x00); // no such variant
        e.op(0x0B);
        out.push((Sig(vec![I32, I32, I32], vec![I32]), e.code));
    }
    out
}

/// After a turn: keep what the state `fields` refer to, from `MARK` up, and set
/// `KEPT` to its end. This needs room for a second copy of what is kept; without
/// it the turn fails with a full heap, like a turn that makes too much.
pub(super) fn keep(c: &mut Vec<u8>, p: &TProgram, l: &Layout, fields: &[u32], text: StateText) {
    const COPIES: u8 = 6;
    let (mark, kept, copies) = (u32::from(MARK), u32::from(KEPT), u32::from(COPIES));
    let mut e = super::state_emit(l, 0);
    let align = |e: &mut Emit| { e.i32c(7); e.op(0x6A); e.i32c(-8); e.op(0x71); };
    e.get(mark); align(&mut e); e.set(mark);
    e.global_get(HEAP); align(&mut e); e.set(copies);
    e.get(copies); e.global_set(HEAP);
    for &g in fields {
        let Some(keep) = keeper(p, l, p.globals[g as usize]) else { continue };
        e.global_get(l.state_base + g);
        e.get(mark); e.get(copies); e.get(mark); e.op(0x6B);
        e.call(keep);
        e.global_set(l.state_base + g);
    }
    e.get(mark); e.get(copies);
    e.global_get(HEAP); e.get(copies); e.op(0x6B);
    e.code.extend_from_slice(&[0xFC, 0x0A, 0, 0]); // memory.copy, which allows overlap
    e.get(mark); e.global_get(HEAP); e.op(0x6A); e.get(copies); e.op(0x6B); e.set(kept);
    e.get(mark); e.op(0x24); uleb(&mut e.code, u64::from(text.start));
    c.extend(e.code);
}
