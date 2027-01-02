//! A small assembler: flat WebAssembly text with named functions, locals and
//! labels in, module bytes out. Only the instructions this compiler writes.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Kind {
    I32,
    I64,
}

impl Kind {
    fn byte(self) -> u8 {
        match self {
            Kind::I32 => 0x7f,
            Kind::I64 => 0x7e,
        }
    }
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Signature {
    pub parameters: Vec<Kind>,
    pub result: Option<Kind>,
}

pub struct Function {
    pub name: String,
    pub signature: Signature,
    /// Names of the parameters, then the other locals with their types.
    pub parameters: Vec<String>,
    pub locals: Vec<(String, Kind)>,
    pub body: String,
}

pub struct Import {
    pub from: &'static str,
    pub name: &'static str,
    pub signature: Signature,
}

#[derive(Default)]
pub struct Module {
    pub imports: Vec<Import>,
    pub functions: Vec<Function>,
    /// Mutable i32 globals.
    pub globals: Vec<(&'static str, i32)>,
    pub data: Vec<(u32, Vec<u8>)>,
    pub pages: u32,
    /// `None` for memory that the host provides and that never grows.
    pub max_pages: Option<u32>,
    /// Function names, and the names they are exported under.
    pub exports: Vec<(String, String)>,
    /// Name and contents of custom sections.
    pub notes: Vec<(&'static str, Vec<u8>)>,
}

fn unsigned(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

fn signed(out: &mut Vec<u8>, mut value: i64) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 && byte & 0x40 == 0 || value == -1 && byte & 0x40 != 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

fn text(out: &mut Vec<u8>, value: &str) {
    unsigned(out, value.len() as u64);
    out.extend_from_slice(value.as_bytes());
}

fn section(out: &mut Vec<u8>, id: u8, items: usize, content: &[u8]) {
    let mut body = Vec::new();
    unsigned(&mut body, items as u64);
    body.extend_from_slice(content);
    out.push(id);
    unsigned(out, body.len() as u64);
    out.extend_from_slice(&body);
}

/// Instructions without an operand.
fn plain(name: &str) -> Option<u8> {
    Some(match name {
        "unreachable" => 0x00,
        "else" => 0x05,
        "return" => 0x0f,
        "drop" => 0x1a,
        "select" => 0x1b,
        "i32.eqz" => 0x45,
        "i32.eq" => 0x46,
        "i32.ne" => 0x47,
        "i32.lt_u" => 0x49,
        "i32.gt_u" => 0x4b,
        "i32.ge_u" => 0x4f,
        "i64.eqz" => 0x50,
        "i64.eq" => 0x51,
        "i64.ne" => 0x52,
        "i64.lt_s" => 0x53,
        "i64.lt_u" => 0x54,
        "i64.gt_s" => 0x55,
        "i64.gt_u" => 0x56,
        "i64.le_s" => 0x57,
        "i64.ge_s" => 0x59,
        "i64.ge_u" => 0x5a,
        "f64.eq" => 0x61,
        "f64.ne" => 0x62,
        "f64.lt" => 0x63,
        "f64.gt" => 0x64,
        "f64.le" => 0x65,
        "f64.ge" => 0x66,
        "i32.add" => 0x6a,
        "i32.sub" => 0x6b,
        "i32.mul" => 0x6c,
        "i32.rem_u" => 0x70,
        "i32.and" => 0x71,
        "i32.or" => 0x72,
        "i32.shl" => 0x74,
        "i32.shr_u" => 0x76,
        "i64.add" => 0x7c,
        "i64.sub" => 0x7d,
        "i64.mul" => 0x7e,
        "i64.div_s" => 0x7f,
        "i64.rem_s" => 0x81,
        "i64.rem_u" => 0x82,
        "i64.div_u" => 0x80,
        "i64.and" => 0x83,
        "i64.or" => 0x84,
        "i64.xor" => 0x85,
        "i64.shl" => 0x86,
        "i64.shr_s" => 0x87,
        "i64.shr_u" => 0x88,
        "f64.add" => 0xa0,
        "f64.sub" => 0xa1,
        "f64.mul" => 0xa2,
        "f64.div" => 0xa3,
        "i32.wrap_i64" => 0xa7,
        "i64.extend_i32_s" => 0xac,
        "i64.extend_i32_u" => 0xad,
        "f64.convert_i64_s" => 0xb9,
        "i64.reinterpret_f64" => 0xbd,
        "f64.reinterpret_i64" => 0xbf,
        _ => return None,
    })
}

/// Loads and stores: opcode and alignment.
fn memory(name: &str) -> Option<(u8, u8)> {
    Some(match name {
        "i32.load" => (0x28, 2),
        "i64.load" => (0x29, 3),
        "i32.load8_u" => (0x2d, 0),
        "i32.store" => (0x36, 2),
        "i64.store" => (0x37, 3),
        "i32.store8" => (0x3a, 0),
        _ => return None,
    })
}

struct Names<'a> {
    functions: BTreeMap<&'a str, u32>,
    globals: BTreeMap<&'a str, u32>,
}

fn encode(function: &Function, names: &Names) -> Result<Vec<u8>, String> {
    let wrong = |what: &str| format!("E_NOMINAL_WASM_ASSEMBLY: {what} in {}", function.name);
    let locals: BTreeMap<&str, usize> = function
        .parameters
        .iter()
        .chain(function.locals.iter().map(|(name, _)| name))
        .enumerate()
        .map(|(index, name)| (name.as_str(), index))
        .collect();
    let mut out = Vec::new();
    // Neighbours of one type share an entry.
    let mut groups: Vec<(u64, Kind)> = Vec::new();
    for (_, kind) in &function.locals {
        match groups.last_mut() {
            Some((count, last)) if last == kind => *count += 1,
            _ => groups.push((1, *kind)),
        }
    }
    unsigned(&mut out, groups.len() as u64);
    for (count, kind) in groups {
        unsigned(&mut out, count);
        out.push(kind.byte());
    }
    let mut labels: Vec<&str> = Vec::new();
    let mut words = function.body.split_whitespace().peekable();
    while let Some(word) = words.next() {
        if let Some(code) = plain(word) {
            out.push(code);
            continue;
        }
        if let Some((code, align)) = memory(word) {
            out.extend([code, align]);
            let offset = match words.peek().and_then(|next| next.strip_prefix("offset=")) {
                Some(offset) => {
                    words.next();
                    offset.parse().map_err(|_| wrong("offset"))?
                }
                None => 0,
            };
            unsigned(&mut out, offset);
            continue;
        }
        let mut operand = || words.next().ok_or_else(|| wrong(word));
        match word {
            "block" | "loop" | "if" => {
                out.push(match word {
                    "block" => 0x02,
                    "loop" => 0x03,
                    _ => 0x04,
                });
                labels.push(operand()?);
                out.push(match words.peek() {
                    Some(&"=>i64") => {
                        words.next();
                        Kind::I64.byte()
                    }
                    Some(&"=>i32") => {
                        words.next();
                        Kind::I32.byte()
                    }
                    _ => 0x40,
                });
            }
            "end" => {
                labels.pop().ok_or_else(|| wrong("end"))?;
                out.push(0x0b);
            }
            "br" | "br_if" => {
                let label = operand()?;
                let depth = labels.iter().rev().position(|known| *known == label);
                out.push(if word == "br" { 0x0c } else { 0x0d });
                unsigned(&mut out, depth.ok_or_else(|| wrong(label))? as u64);
            }
            "call" => {
                let name = operand()?;
                out.push(0x10);
                unsigned(&mut out, (*names.functions.get(name).ok_or_else(|| wrong(name))?).into());
            }
            "local.get" | "local.set" | "local.tee" => {
                let name = operand()?;
                out.push(match word {
                    "local.get" => 0x20,
                    "local.set" => 0x21,
                    _ => 0x22,
                });
                unsigned(&mut out, *locals.get(name).ok_or_else(|| wrong(name))? as u64);
            }
            "global.get" | "global.set" => {
                let name = operand()?;
                out.push(if word == "global.get" { 0x23 } else { 0x24 });
                unsigned(&mut out, (*names.globals.get(name).ok_or_else(|| wrong(name))?).into());
            }
            "i32.const" | "i64.const" => {
                let value: i64 = operand()?.parse().map_err(|_| wrong(word))?;
                out.push(if word == "i32.const" { 0x41 } else { 0x42 });
                signed(&mut out, value);
            }
            "memory.size" => out.extend([0x3f, 0]),
            "memory.grow" => out.extend([0x40, 0]),
            "memory.copy" => out.extend([0xfc, 10, 0, 0]),
            _ => return Err(wrong(word)),
        }
    }
    if !labels.is_empty() {
        return Err(wrong("missing end"));
    }
    out.push(0x0b);
    Ok(out)
}

impl Module {
    pub fn assemble(&self) -> Result<Vec<u8>, String> {
        let signatures: BTreeSet<&Signature> = (self.imports.iter().map(|i| &i.signature))
            .chain(self.functions.iter().map(|f| &f.signature))
            .collect();
        let signatures: Vec<&Signature> = signatures.into_iter().collect();
        let index = |signature: &Signature| signatures.partition_point(|known| *known < signature) as u64;
        let all = (self.imports.iter().map(|i| i.name)).chain(self.functions.iter().map(|f| f.name.as_str()));
        let names = Names {
            functions: all.zip(0..).collect(),
            globals: self.globals.iter().map(|(name, _)| *name).zip(0..).collect(),
        };
        let mut out = b"\0asm\x01\0\0\0".to_vec();
        let mut content = Vec::new();
        for signature in &signatures {
            content.push(0x60);
            unsigned(&mut content, signature.parameters.len() as u64);
            content.extend(signature.parameters.iter().map(|kind| kind.byte()));
            unsigned(&mut content, signature.result.iter().count() as u64);
            content.extend(signature.result.iter().map(|kind| kind.byte()));
        }
        section(&mut out, 1, signatures.len(), &content);
        let host_memory = self.max_pages.is_none();
        if host_memory || !self.imports.is_empty() {
            content.clear();
            if host_memory {
                text(&mut content, "env");
                text(&mut content, "memory");
                content.extend([2, 0]);
                unsigned(&mut content, self.pages.into());
            }
            for import in &self.imports {
                text(&mut content, import.from);
                text(&mut content, import.name);
                content.push(0);
                unsigned(&mut content, index(&import.signature));
            }
            section(&mut out, 2, self.imports.len() + usize::from(host_memory), &content);
        }
        content.clear();
        for function in &self.functions {
            unsigned(&mut content, index(&function.signature));
        }
        section(&mut out, 3, self.functions.len(), &content);
        if let Some(max_pages) = self.max_pages {
            content = vec![1];
            unsigned(&mut content, self.pages.into());
            unsigned(&mut content, max_pages.into());
            section(&mut out, 5, 1, &content);
        }
        content.clear();
        for (_, start) in &self.globals {
            content.extend([Kind::I32.byte(), 1, 0x41]);
            signed(&mut content, (*start).into());
            content.push(0x0b);
        }
        section(&mut out, 6, self.globals.len(), &content);
        content.clear();
        if !host_memory {
            text(&mut content, "memory");
            content.extend([2, 0]);
        }
        for (function, name) in &self.exports {
            text(&mut content, name);
            content.push(0);
            let function = names.functions.get(function.as_str());
            unsigned(&mut content, (*function.ok_or("E_NOMINAL_WASM_ENTRY")?).into());
        }
        section(&mut out, 7, self.exports.len() + usize::from(!host_memory), &content);
        content.clear();
        for function in &self.functions {
            let body = encode(function, &names)?;
            unsigned(&mut content, body.len() as u64);
            content.extend_from_slice(&body);
        }
        section(&mut out, 10, self.functions.len(), &content);
        if !self.data.is_empty() {
            content.clear();
            for (address, bytes) in &self.data {
                content.extend([0, 0x41]);
                signed(&mut content, (*address).into());
                content.push(0x0b);
                unsigned(&mut content, bytes.len() as u64);
                content.extend_from_slice(bytes);
            }
            section(&mut out, 11, self.data.len(), &content);
        }
        for (name, note) in &self.notes {
            content.clear();
            text(&mut content, name);
            content.extend_from_slice(note);
            out.push(0);
            unsigned(&mut out, content.len() as u64);
            out.extend_from_slice(&content);
        }
        Ok(out)
    }

    /// The text this module was assembled from, for reading and debugging.
    pub fn listing(&self) -> String {
        let mut out = String::new();
        for function in &self.functions {
            let _ = writeln!(out, "{} {:?}\n{}\n", function.name, function.parameters, function.body.trim());
        }
        out
    }
}
