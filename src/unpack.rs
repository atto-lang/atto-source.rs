//! The reader of the packed library text. `tests/shared_library_pack.rs` writes that text.
//!
//! The data starts with the size of the text. Then comes a list of steps. A step is one byte with two counts of four
//! bits, then new bytes, then a copy of earlier output:
//! - high bits: how many new bytes follow,
//! - low bits: the length of the copy, minus `MIN_COPY`.
//!
//! A count of 15 goes on in the next bytes. The copy's distance is a number of
//! one to three bytes. The last step has no copy.

pub const MIN_COPY: usize = 4;

pub fn unpack(data: &[u8]) -> Vec<u8> {
    let mut at = 0;
    let size = number(data, &mut at);
    let mut out = Vec::with_capacity(size);
    while out.len() < size {
        let step = data[at];
        at += 1;
        let new = count(data, &mut at, step >> 4);
        out.extend_from_slice(&data[at..at + new]);
        at += new;
        if out.len() >= size { break; }
        let copy = count(data, &mut at, step & 15) + MIN_COPY;
        let from = out.len() - number(data, &mut at);
        // The copy may overlap its own output, so it goes byte by byte.
        for index in from..from + copy { out.push(out[index]); }
    }
    assert!(out.len() == size && at == data.len(), "the packed library text is damaged");
    out
}

fn count(data: &[u8], at: &mut usize, bits: u8) -> usize {
    if bits < 15 { usize::from(bits) } else { 15 + number(data, at) }
}

/// Seven bits per byte, the lowest first. The top bit says that more follow.
fn number(data: &[u8], at: &mut usize) -> usize {
    let (mut value, mut shift) = (0, 0);
    loop {
        let byte = data[*at];
        *at += 1;
        value |= usize::from(byte & 127) << shift;
        if byte < 128 { return value; }
        shift += 7;
    }
}
