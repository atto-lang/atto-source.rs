//! Mail that is text or an enum with fields (docs/BYTE_MAIL_V1.md).
//!
//! Every actor has a memory of its own, so the host carries the bytes. They
//! arrive in the last page of the memory, which the heap leaves free, and are
//! copied from there before the host gets control back.
//!
//! The bytes of an enum are a count, then its records, each after the records
//! that it refers to. Word 1 of a record is its type; a field that is a record
//! holds the number of that record, and a text field its length, with the text
//! behind the record. So a part that two values share is sent once, and a
//! reader that goes forward can check everything.
//!
//! Word 1 of a record in the heap is free otherwise. While a value is encoded it
//! holds the number of the record plus 1, or -1 before that is known.
use super::{uleb, Emit, Frame, Layout, Sig, H_ALLOC, HEAP_PAGES, I32, I64, PANIC_HEAP};
use crate::ast::Type;
use crate::check::{Import, TActor, TProgram};

const PAGE: i32 = 65536;
/// The most bytes of one message.
const MAX_BYTES: i32 = PAGE;
const INBOX: i32 = (HEAP_PAGES as i32 - 1) * PAGE;
const WORD: u32 = 4;
const HEAP: u32 = 1;

// The functions, in order. One encode, one forget and one send for every enum follow.
const TEXT_OK: u32 = 0;
const SEND_TEXT: u32 = 1;
const RECEIVE_TEXT: u32 = 2;
const ROOM: u32 = 3;
const RECEIVE_RECORD: u32 = 4;
const PER_TYPE: u32 = 5;

/// 0: a number, 1: text, 2: an enum with fields.
pub(super) fn kind(payload: Type) -> u8 {
    match payload { Type::Str => 1, Type::Data(_) => 2, _ => 0 }
}

pub(super) fn used(p: &TProgram) -> bool { p.actors.iter().any(|a| kind(a.payload) != 0) }

/// Where the heap and what belongs to it end.
pub(super) fn heap_end(p: &TProgram) -> i32 { if used(p) { INBOX } else { HEAP_PAGES as i32 * PAGE } }

pub(super) fn names(p: &TProgram) -> Vec<String> {
    if !used(p) { return Vec::new(); }
    let mut all: Vec<String> = ["text_ok", "send_text", "receive_text", "room", "receive_record"].iter().map(|n| format!("atto.mail.{n}")).collect();
    for what in ["encode", "forget", "send"] { all.extend(p.records.mail.keys().map(|i| format!("atto.mail.{what}.{i}"))); }
    all
}

fn number(p: &TProgram, ty: u32) -> u32 {
    p.records.mail.keys().position(|k| *k == ty).expect("every enum in mail is listed") as u32
}

/// Send the value on the stack to the actor below it.
pub(super) fn send(e: &mut Emit, payload: Type) {
    let of = match payload { Type::Data(i) => e.l.mail_sends[&i], _ => SEND_TEXT };
    e.call(e.l.byte_mail_base + of);
}

/// The index of the send function of every enum, for `Layout::mail_sends`.
pub(super) fn sends(p: &TProgram) -> std::collections::BTreeMap<u32, u32> {
    let types = p.records.mail.len() as u32;
    p.records.mail.keys().enumerate().map(|(i, k)| (*k, PER_TYPE + 2 * types + i as u32)).collect()
}

/// Replace the word from the host in local `value` by the value that `actor` reads.
pub(super) fn receive(e: &mut Emit, p: &TProgram, actor: &TActor, value: u32) {
    match actor.payload {
        Type::Str => { e.get(value); e.call(e.l.byte_mail_base + RECEIVE_TEXT); e.set(value); }
        Type::Data(i) => {
            e.get(value); e.i32c(number(p, i) as i32 + 1);
            e.call(e.l.byte_mail_base + RECEIVE_RECORD);
            e.op(0xAD); e.set(value);
        }
        _ => {}
    }
}

fn copy(e: &mut Emit) { e.code.extend_from_slice(&[0xFC, 0x0A, 0, 0]); }
fn round_up(e: &mut Emit) { e.i32c(7); e.op(0x6A); e.i32c(-8); e.op(0x71); }
fn when(e: &mut Emit, then: impl FnOnce(&mut Emit)) {
    e.open(0x04, 0x40, Frame::Other); then(e); e.close();
}
/// Only a broken host gets here, so the instance ends without an error of the program.
fn refuse(e: &mut Emit) { when(e, |e| e.op(0x00)); }
fn byte(e: &mut Emit, at: u32, offset: u8) { e.get(at); e.code.extend_from_slice(&[0x2D, 0, offset]); }

/// Check the word from the host, and set `len` to the number of bytes in the inbox.
fn inbox(e: &mut Emit, len: u32) {
    e.get(0); e.i64c(32); e.op(0x88); e.i64c(i64::from(INBOX)); e.op(0x52); refuse(e);
    e.get(0); e.op(0xA7); e.set(len);
    e.get(len); e.i32c(MAX_BYTES); e.op(0x4B); refuse(e);
}

pub(super) fn bodies(p: &TProgram, l: &Layout) -> Vec<(Sig, Vec<u8>)> {
    if !used(p) { return Vec::new(); }
    let base = l.byte_mail_base;
    let types = p.records.mail.len() as u32;
    let (encode, forget) = (base + PER_TYPE, base + PER_TYPE + types);
    let make = |params: u32, locals: &[Type]| {
        let mut e = super::state_emit(l, params + locals.len() as u32);
        e.code = super::locals_decl(locals);
        e
    };
    let sends = p.imports.contains(&Import::ActorSendBytes);
    let mut out = Vec::new();
    let mut done = |mut e: Emit, params: Vec<u8>, results: Vec<u8>| { e.op(0x0B); out.push((Sig(params, results), e.code)); };

    // text_ok(at, len): the bytes are well-formed UTF-8.
    let (at, end, b, more, low, high) = (0, 2, 3, 4, 5, 6);
    let mut e = make(2, &[Type::Bool; 5]);
    e.get(at); e.get(1); e.op(0x6A); e.set(end);
    e.open(0x02, 0x40, Frame::Other); e.open(0x03, 0x40, Frame::Other);
    e.get(at); e.get(end); e.op(0x46); e.op(0x0D); e.op(1);
    byte(&mut e, at, 0); e.set(b);
    e.get(b); e.i32c(0x80); e.op(0x49);
    when(&mut e, |e| { e.get(at); e.i32c(1); e.op(0x6A); e.set(at); e.op(0x0C); e.op(1); });
    e.get(b); e.i32c(0xC2); e.op(0x49); e.get(b); e.i32c(0xF4); e.op(0x4B); e.op(0x72); refuse(&mut e);
    e.i32c(1); e.get(b); e.i32c(0xE0); e.op(0x4F); e.op(0x6A); e.get(b); e.i32c(0xF0); e.op(0x4F); e.op(0x6A); e.set(more);
    e.i32c(0x80); e.set(low); e.i32c(0xBF); e.set(high);
    for (lead, bound, value) in [(0xE0, low, 0xA0), (0xED, high, 0x9F), (0xF0, low, 0x90), (0xF4, high, 0x8F)] {
        e.get(b); e.i32c(lead); e.op(0x46); when(&mut e, |e| { e.i32c(value); e.set(bound); });
    }
    e.get(end); e.get(at); e.op(0x6B); e.get(more); e.op(0x4D); refuse(&mut e);
    byte(&mut e, at, 1); e.set(b);
    e.get(b); e.get(low); e.op(0x49); e.get(b); e.get(high); e.op(0x4B); e.op(0x72); refuse(&mut e);
    for n in [2, 3] {
        e.get(more); e.i32c(n); e.op(0x4F);
        when(&mut e, |e| { byte(e, at, n as u8); e.i32c(0xC0); e.op(0x71); e.i32c(0x80); e.op(0x47); refuse(e); });
    }
    e.get(at); e.get(more); e.op(0x6A); e.i32c(1); e.op(0x6A); e.set(at);
    e.op(0x0C); e.op(0);
    e.close(); e.close();
    done(e, vec![I32, I32], vec![]);

    // send_text(actor, text)
    let mut e = make(2, &[]);
    if sends {
        e.get(1); e.op(0xA7); e.i32c(MAX_BYTES); e.op(0x4B);
        when(&mut e, |e| super::panic(&mut e.code, PANIC_HEAP));
        e.get(0); e.get(1); e.call(l.import(Import::ActorSendBytes));
    } else { e.op(0x00); }
    done(e, vec![I32, I64], vec![]);

    // receive_text(word) -> text
    let (len, to) = (1, 2);
    let mut e = make(1, &[Type::Bool; 2]);
    inbox(&mut e, len);
    e.i32c(INBOX); e.get(len); e.call(base + TEXT_OK);
    e.get(len); round_up(&mut e); e.call(l.helper(H_ALLOC)); e.set(to);
    e.get(to); e.i32c(INBOX); e.get(len); copy(&mut e);
    e.get(to); e.op(0xAD); e.i64c(32); e.op(0x86); e.get(len); e.op(0xAD); e.op(0x84);
    done(e, vec![I64], vec![I64]);

    // room(bytes, start) -> address, or -1 if the heap or the message that began
    // at `start` would get too long
    let mut e = make(2, &[Type::Bool]);
    e.get(0); round_up(&mut e); e.global_get(HEAP); e.op(0x6A); e.set(2);
    e.get(2); e.i32c(l.heap_limit); e.op(0x4B);
    e.get(2); e.get(1); e.op(0x6B); e.i32c(MAX_BYTES); e.op(0x4B); e.op(0x72);
    when(&mut e, |e| { e.i32c(-1); e.op(0x0F); });
    e.global_get(HEAP); e.get(2); e.global_set(HEAP);
    done(e, vec![I32, I32], vec![I32]);

    // receive_record(word, type) -> record
    let (root, len, block, end, count, table, at, n, next, child, value) = (1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11);
    let mut e = make(2, &[[Type::Bool; 9].as_slice(), &[Type::Int]].concat());
    let entry = |e: &mut Emit, n: u32| { e.get(table); e.get(n); e.i32c(2); e.op(0x74); e.op(0x6A); };
    inbox(&mut e, len);
    e.get(len); e.i32c(16); e.op(0x49); e.get(len); e.i32c(7); e.op(0x71); e.op(0x72); refuse(&mut e);
    e.get(len); e.call(l.helper(H_ALLOC)); e.set(block);
    e.get(block); e.i32c(INBOX); e.get(len); copy(&mut e);
    e.get(block); e.load_i32(0); e.set(count);
    e.get(count); e.op(0x45); e.get(count); e.get(len); e.i32c(3); e.op(0x76); e.op(0x4B); e.op(0x72);
    e.get(block); e.load_i32(WORD); e.op(0x72); refuse(&mut e);
    e.get(count); e.i32c(2); e.op(0x74); round_up(&mut e); e.call(l.helper(H_ALLOC)); e.set(table);
    e.get(block); e.i32c(8); e.op(0x6A); e.set(at);
    e.get(block); e.get(len); e.op(0x6A); e.set(end);
    e.open(0x02, 0x40, Frame::Other); e.open(0x03, 0x40, Frame::Other);
    e.get(n); e.get(count); e.op(0x46); e.op(0x0D); e.op(1);
    e.get(end); e.get(at); e.op(0x6B); e.i32c(8); e.op(0x49); refuse(&mut e);
    e.open(0x02, 0x40, Frame::Other); // left when the record is fine
    for (k, variants) in p.records.mail.values().enumerate() {
        for (tag, fields) in variants.iter().enumerate() {
            e.get(at); e.load_i32(WORD); e.i32c(k as i32 + 1); e.op(0x46);
            e.get(at); e.load_i32(0); e.i32c(tag as i32); e.op(0x46); e.op(0x71);
            e.open(0x04, 0x40, Frame::Other);
            let size = 8 + 8 * fields.len() as i32;
            e.get(end); e.get(at); e.op(0x6B); e.i32c(size); e.op(0x49); refuse(&mut e);
            e.get(at); e.i32c(size); e.op(0x6A); e.set(next);
            for (i, ty) in fields.iter().enumerate() {
                let offset = 8 + 8 * i as u32;
                e.get(at); e.load_i64(offset); e.set(value);
                let below = |e: &mut Emit, limit: i64| { e.get(value); e.i64c(limit); e.op(0x5A); refuse(e); };
                match ty {
                    Type::Bool => below(&mut e, 2),
                    Type::Enum(i) => below(&mut e, i64::from(p.records.enum_sizes[*i as usize])),
                    Type::Str => {
                        below(&mut e, i64::from(MAX_BYTES) + 1);
                        e.get(value); e.op(0xA7); round_up(&mut e); e.get(end); e.get(next); e.op(0x6B); e.op(0x4B); refuse(&mut e);
                        e.get(next); e.get(value); e.op(0xA7); e.call(base + TEXT_OK);
                        e.get(at); e.get(next); e.op(0xAD); e.i64c(32); e.op(0x86); e.get(value); e.op(0x84); e.store_i64(offset);
                        e.get(next); e.get(value); e.op(0xA7); round_up(&mut e); e.op(0x6A); e.set(next);
                    }
                    Type::Data(j) => {
                        e.get(value); e.get(n); e.op(0xAD); e.op(0x5A); refuse(&mut e); // an earlier record
                        e.get(value); e.op(0xA7); e.set(child);
                        entry(&mut e, child); e.load_i32(0); e.set(child);
                        e.get(child); e.load_i32(WORD); e.i32c(number(p, *j) as i32 + 1); e.op(0x47); refuse(&mut e);
                        e.get(at); e.get(child); e.op(0xAD); e.store_i64(offset);
                    }
                    _ => {}
                }
            }
            e.op(0x0C); e.op(1);
            e.close();
        }
    }
    e.op(0x00); // no such type or variant
    e.close();
    entry(&mut e, n); e.get(at); e.store_i32(0);
    e.get(n); e.i32c(1); e.op(0x6A); e.set(n);
    e.get(next); e.set(at);
    e.op(0x0C); e.op(0);
    e.close(); e.close();
    e.get(at); e.get(end); e.op(0x47); refuse(&mut e);
    e.get(count); e.i32c(1); e.op(0x6B); e.set(n);
    entry(&mut e, n); e.load_i32(0); e.set(child);
    e.get(child); e.load_i32(WORD); e.get(root); e.op(0x47); refuse(&mut e);
    // The word is free from here on.
    e.open(0x03, 0x40, Frame::Other);
    entry(&mut e, n); e.load_i32(0); e.i32c(0); e.store_i32(WORD);
    e.get(n); e.i32c(1); e.op(0x6B); e.set(n);
    e.get(n); e.i32c(0); e.op(0x4E); e.op(0x0D); e.op(0);
    e.close();
    e.get(child);
    done(e, vec![I64, I32], vec![I32]);

    // encode(record, start) -> its number, or -1 if there is no room
    for (k, variants) in p.records.mail.values().enumerate() {
        let (to, len, text) = (2, 3, 4);
        let records = |fields: &[Type]| fields.iter().filter(|t| matches!(t, Type::Data(_))).count();
        let most = variants.iter().map(|fields| records(fields)).max().unwrap_or(0);
        let mut e = make(2, &vec![Type::Bool; 3 + most]);
        let full = |e: &mut Emit, slot: u32| {
            e.get(slot); e.i32c(-1); e.op(0x46); when(e, |e| { e.i32c(-1); e.op(0x0F); });
        };
        e.get(0); e.load_i32(WORD);
        when(&mut e, |e| { e.get(0); e.load_i32(WORD); e.i32c(1); e.op(0x6B); e.op(0x0F); });
        e.get(0); e.i32c(-1); e.store_i32(WORD);
        for (tag, fields) in variants.iter().enumerate() {
            e.get(0); e.load_i32(0); e.i32c(tag as i32); e.op(0x46);
            e.open(0x04, 0x40, Frame::Other);
            let mut slot = 5;
            for (i, ty) in fields.iter().enumerate() {
                let Type::Data(j) = ty else { continue };
                e.get(0); e.load_i32(8 + 8 * i as u32); e.get(1); e.call(encode + number(p, *j)); e.set(slot);
                full(&mut e, slot);
                slot += 1;
            }
            let size = 8 + 8 * fields.len() as i32;
            e.i32c(size); e.get(1); e.call(base + ROOM); e.set(to); full(&mut e, to);
            e.get(to); e.get(0); e.i32c(size); copy(&mut e);
            e.get(to); e.i32c(k as i32 + 1); e.store_i32(WORD);
            let mut slot = 5;
            for (i, ty) in fields.iter().enumerate() {
                let offset = 8 + 8 * i as u32;
                match ty {
                    Type::Data(_) => { e.get(to); e.get(slot); e.op(0xAD); e.store_i64(offset); slot += 1; }
                    Type::Str => {
                        e.get(0); e.load_i32(offset); e.set(len);
                        e.get(to); e.get(len); e.op(0xAD); e.store_i64(offset);
                        e.get(len); e.get(1); e.call(base + ROOM); e.set(text); full(&mut e, text);
                        e.get(text); e.get(0); e.load_i32(offset + 4); e.get(len); copy(&mut e);
                    }
                    _ => {}
                }
            }
            e.get(1); e.get(1); e.load_i32(0); e.i32c(1); e.op(0x6A); e.store_i32(0);
            e.get(0); e.get(1); e.load_i32(0); e.store_i32(WORD);
            e.get(0); e.load_i32(WORD); e.i32c(1); e.op(0x6B); e.op(0x0F);
            e.close();
        }
        e.op(0x00);
        done(e, vec![I32, I32], vec![I32]);
    }

    // forget(record): free the words again that encode used
    for variants in p.records.mail.values() {
        let mut e = make(1, &[]);
        e.get(0); e.load_i32(WORD); e.op(0x45); when(&mut e, |e| e.op(0x0F));
        e.get(0); e.i32c(0); e.store_i32(WORD);
        for (tag, fields) in variants.iter().enumerate().filter(|(_, fields)| fields.iter().any(|t| matches!(t, Type::Data(_)))) {
            e.get(0); e.load_i32(0); e.i32c(tag as i32); e.op(0x46);
            when(&mut e, |e| for (i, ty) in fields.iter().enumerate() {
                let Type::Data(j) = ty else { continue };
                e.get(0); e.load_i32(8 + 8 * i as u32); e.call(forget + number(p, *j));
            });
        }
        done(e, vec![I32], vec![]);
    }

    // send(actor, record). The bytes are above everything in use, and that
    // memory is free again afterwards.
    for k in 0..types {
        let (before, start, n) = (2, 3, 4);
        let mut e = make(2, &[Type::Bool; 3]);
        if !sends { e.op(0x00); done(e, vec![I32, I32], vec![]); continue; }
        let clear = |e: &mut Emit| {
            e.get(start); e.i32c(0); e.global_get(HEAP); e.get(start); e.op(0x6B); e.code.extend_from_slice(&[0xFC, 0x0B, 0]); // memory.fill
            e.get(before); e.global_set(HEAP);
        };
        e.global_get(HEAP); e.set(before);
        e.get(before); round_up(&mut e); e.set(start); e.get(start); e.global_set(HEAP);
        e.i32c(8); e.get(start); e.call(base + ROOM); e.set(n);
        e.get(n); e.i32c(-1); e.op(0x47);
        when(&mut e, |e| {
            e.get(1); e.get(start); e.call(encode + k); e.set(n);
            e.get(1); e.call(forget + k);
        });
        e.get(n); e.i32c(-1); e.op(0x46);
        when(&mut e, |e| { clear(e); super::panic(&mut e.code, PANIC_HEAP); });
        e.get(0);
        e.get(start); e.op(0xAD); e.i64c(32); e.op(0x86);
        e.global_get(HEAP); e.get(start); e.op(0x6B); e.op(0xAD); e.op(0x84);
        e.call(l.import(Import::ActorSendBytes));
        clear(&mut e);
        done(e, vec![I32, I32], vec![]);
    }
    out
}

/// Custom section `atto.mail_bytes.v1`: the number of actors, then the kind of
/// mail of each one in `atto.actors` order.
pub(super) fn section(p: &TProgram) -> Option<Vec<u8>> {
    if !used(p) { return None; }
    let mut s = Vec::new();
    super::name(&mut s, "atto.mail_bytes.v1");
    uleb(&mut s, p.actors.len() as u64);
    s.extend(p.actors.iter().map(|a| kind(a.payload)));
    Some(s)
}
