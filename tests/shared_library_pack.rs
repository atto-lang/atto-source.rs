//! `src/shared_units.packed` holds the library files that `src/shared_units.rs`
//! lists. As plain text they took 255 KB of the browser compiler, which may have
//! at most 4 MiB. After a change of a file or of the list, write it again with
//!
//!     ATTO_WRITE_PACKED=1 cargo test --test shared_library_pack
//!
//! The file is in the repository because a `build.rs` would make the compiler's
//! bytes differ between macOS and Linux.
use std::{collections::BTreeMap, env, fs};

#[path = "../src/unpack.rs"]
mod unpack;
use unpack::{unpack, MIN_COPY};

const PACKED: &str = "src/shared_units.packed";
/// How many earlier places with the same start to compare.
const MAX_TRIES: usize = 256;

#[test]
fn the_packed_file_is_up_to_date() {
    let mut text = Vec::new();
    let list = fs::read_to_string("src/shared_units.rs").unwrap();
    for name in list.lines().filter_map(|line| line.trim().strip_prefix('"')?.strip_suffix("\",")) {
        let file = fs::read(format!("vendor/atto-stdlib/upstream/stdlib/{name}.atto")).unwrap();
        assert!(!file.contains(&0), "{name} has a zero byte, which ends a file in the packed text");
        text.extend(file);
        text.push(0);
    }
    let mut packed = Vec::new();
    number(&mut packed, text.len());
    packed.extend(pack(&text));
    assert!(unpack(&packed) == text, "the packed text does not read back");
    if env::var_os("ATTO_WRITE_PACKED").is_some() { fs::write(PACKED, &packed).unwrap(); }
    assert!(fs::read(PACKED).is_ok_and(|current| current == packed),
        "{PACKED} is out of date: run ATTO_WRITE_PACKED=1 cargo test --test shared_library_pack");
}

fn pack(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut places: BTreeMap<&[u8], Vec<usize>> = BTreeMap::new();
    let (mut at, mut new_from) = (0, 0);
    while at < text.len() {
        let (size, distance) = longest(text, &places, at);
        remember(text, &mut places, at);
        // Take one more new byte if the copy that starts after it is longer.
        if size < MIN_COPY || longest(text, &places, at + 1).0 > size { at += 1; continue; }
        step(&mut out, &text[new_from..at], Some((size, distance)));
        for next in at + 1..at + size { remember(text, &mut places, next); }
        at += size;
        new_from = at;
    }
    if new_from < at { step(&mut out, &text[new_from..at], None); }
    out
}

fn remember<'a>(text: &'a [u8], places: &mut BTreeMap<&'a [u8], Vec<usize>>, at: usize) {
    if let Some(start) = text.get(at..at + MIN_COPY) { places.entry(start).or_default().push(at); }
}

/// The longest earlier copy of the text at `at`, and the nearest one of that length.
fn longest(text: &[u8], places: &BTreeMap<&[u8], Vec<usize>>, at: usize) -> (usize, usize) {
    let Some(earlier) = text.get(at..at + MIN_COPY).and_then(|start| places.get(start)) else { return (0, 0) };
    let mut best = (0, 0);
    for &from in earlier.iter().rev().take(MAX_TRIES) {
        let size = text[at..].iter().zip(&text[from..]).take_while(|(a, b)| a == b).count();
        if size > best.0 { best = (size, at - from); }
    }
    best
}

fn step(out: &mut Vec<u8>, new: &[u8], copy: Option<(usize, usize)>) {
    let extra = copy.map_or(0, |(size, _)| size - MIN_COPY);
    out.push(((new.len().min(15) << 4) | extra.min(15)) as u8);
    if new.len() >= 15 { number(out, new.len() - 15); }
    out.extend_from_slice(new);
    if let Some((_, distance)) = copy {
        if extra >= 15 { number(out, extra - 15); }
        number(out, distance);
    }
}

fn number(out: &mut Vec<u8>, mut value: usize) {
    while value >= 128 { out.push(value as u8 | 128); value >>= 7; }
    out.push(value as u8);
}
