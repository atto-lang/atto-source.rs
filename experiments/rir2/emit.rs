use std::io::{self, Read, Write};

type Row = (u8, u8, u8);
struct Region {
    width: u8,
    count: u8,
    rows: Vec<Row>,
}

fn decimal(bytes: &[u8]) -> Option<u8> {
    if !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(10 * (bytes[0] - b'0') + bytes[1] - b'0')
}

fn parse(src: &[u8]) -> Option<Region> {
    if !(17..=1547).contains(&src.len())
        || !(src.len() - 11).is_multiple_of(6)
        || !src.starts_with(b"RIR2 ")
        || src[7] != b' '
        || src[10] != 10
    {
        return None;
    }
    let width = decimal(&src[5..7])?;
    let count = decimal(&src[8..10])?;
    if !matches!(width, 8 | 16 | 32 | 64) || !(2..=16).contains(&count) {
        return None;
    }
    let mut rows = Vec::new();
    for row in src[11..].chunks_exact(6) {
        let d = decimal(&row[1..3])?;
        let s = decimal(&row[3..5])?;
        if !matches!(row[0], b'a' | b's' | b'x' | b'w')
            || row[5] != 10
            || d >= count
            || s >= count
            || d == s
        {
            return None;
        }
        rows.push((row[0], d, s));
    }
    Some(Region { width, count, rows })
}

fn main() -> io::Result<()> {
    let mut input = Vec::new();
    io::stdin().take(1548).read_to_end(&mut input)?;
    let mut region = parse(&input).ok_or(io::ErrorKind::InvalidData)?;
    let forward = emit(&region);
    region.rows.reverse();
    for (op, _, _) in &mut region.rows {
        *op = match *op {
            b'a' => b's',
            b's' => b'a',
            other => other,
        };
    }
    let bytes = package(forward, emit(&region), region.count);
    let mut out = io::stdout().lock();
    out.write_all(&bytes)?;
    out.flush()
}
// Build-time memoryless Wasm. Pass n canonical unsigned words as i64 parameters.
fn sized(dst: &mut Vec<u8>, bytes: &[u8]) {
    let mut n = bytes.len();
    while n >= 128 {
        dst.push(128 | (n as u8 & 127));
        n >>= 7;
    }
    dst.push(n as u8);
    dst.extend(bytes);
}

fn emit(r: &Region) -> Vec<u8> {
    let mut out = vec![0];
    for &(op, d, s) in &r.rows {
        out.extend([32, d, 32, s]);
        if op == b'w' {
            out.extend([33, d, 33, s]);
            continue;
        }
        out.push(match op {
            b'a' => 124,
            b's' => 125,
            b'x' => 133,
            _ => unreachable!(),
        });
        if r.width < 64 {
            out.push(66);
            let mut mask = (1u64 << r.width) - 1;
            while mask >= 64 {
                out.push(128 | (mask as u8 & 127));
                mask >>= 7;
            }
            out.extend([mask as u8, 131]);
        }
        out.extend([33, d]);
    }
    for i in 0..r.count {
        out.extend([32, i]);
    }
    out.push(11);
    out
}

fn package(f: Vec<u8>, b: Vec<u8>, n: u8) -> Vec<u8> {
    let mut module = b"\0asm\x01\0\0\0\x01".to_vec();
    let mut sig = vec![1, 96];
    for _ in 0..2 {
        sig.push(n);
        sig.extend(std::iter::repeat_n(126, n as usize));
    }
    sized(&mut module, &sig);
    module.extend([3, 3, 2, 0, 0, 7]);
    sized(&mut module, b"\x02\x07forward\0\0\x07inverse\0\x01");
    module.push(10);
    let mut code = vec![2];
    sized(&mut code, &f);
    sized(&mut code, &b);
    sized(&mut module, &code);
    module
}
