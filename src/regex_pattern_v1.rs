//! Closed Atto regex Pattern profile. Compile to a private, fixed-page
//! Wasm DFA. No host imports, runtime regex parsing or capture bindings.
use crate::{
    diag::{Diagnostic, Pos},
    lexer::{self, Tok, Token},
};
use std::collections::{BTreeMap, BTreeSet};
type R<T> = Result<T, &'static str>;
const BAD: &str = "E_REGEX_SYNTAX";
const LIMIT: &str = "E_REGEX_BUDGET";

enum Re {
    Set(Vec<(u32, u32)>, bool),
    Seq(Vec<Re>),
    Alt(Vec<Re>),
    Repeat(Box<Re>, usize, Option<usize>),
}
struct Reader {
    cs: Vec<char>,
    i: usize,
}
impl Reader {
    fn eat(&mut self, c: char) -> bool {
        if self.cs.get(self.i) == Some(&c) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn next(&mut self) -> R<char> {
        let c = *self.cs.get(self.i).ok_or(BAD)?;
        self.i += 1;
        Ok(c)
    }
    fn number(&mut self) -> R<usize> {
        let start = self.i;
        let mut n = 0;
        while let Some(d) = self.cs.get(self.i).and_then(|c| c.to_digit(10)) {
            n = n * 10 + d as usize;
            if n > 128 {
                return Err(LIMIT);
            }
            self.i += 1;
        }
        if start == self.i {
            Err(BAD)
        } else {
            Ok(n)
        }
    }
    fn read(&mut self, depth: usize) -> R<Re> {
        if depth > 24 {
            return Err(LIMIT);
        }
        let mut alts = vec![];
        loop {
            let mut parts = vec![];
            while !matches!(self.cs.get(self.i), None | Some(')' | '|')) {
                let c = self.next()?;
                let mut atom = match c {
                    '(' => {
                        if self.eat('?') && !self.eat(':') {
                            return Err("E_REGEX_UNSUPPORTED");
                        }
                        let body = self.read(depth + 1)?;
                        if !self.eat(')') {
                            return Err(BAD);
                        }
                        body
                    }
                    '[' => {
                        let neg = self.eat('^');
                        let mut ranges = vec![];
                        while !self.eat(']') {
                            let a = self.next()?;
                            if a == '\\' {
                                return Err("E_REGEX_UNSUPPORTED");
                            }
                            let b = if self.cs.get(self.i) == Some(&'-')
                                && self.cs.get(self.i + 1) != Some(&']')
                            {
                                self.i += 1;
                                self.next()?
                            } else {
                                a
                            };
                            if a > b || b == '\\' {
                                return Err(BAD);
                            }
                            ranges.push((a as u32, b as u32));
                        }
                        if ranges.is_empty() {
                            return Err(BAD);
                        }
                        Re::Set(ranges, neg)
                    }
                    '.' => Re::Set(vec![(10, 10), (13, 13)], true),
                    '\\' => match self.next()? {
                        'd' => Re::Set(vec![(48, 57)], false),
                        v if v.is_ascii_punctuation() => Re::Set(vec![(v as u32, v as u32)], false),
                        _ => return Err("E_REGEX_UNSUPPORTED"),
                    },
                    '^' | '$' | '*' | '+' | '?' | '{' | '}' => return Err(BAD),
                    v => Re::Set(vec![(v as u32, v as u32)], false),
                };
                let rep = if self.eat('*') {
                    Some((0, None))
                } else if self.eat('+') {
                    Some((1, None))
                } else if self.eat('?') {
                    Some((0, Some(1)))
                } else if self.eat('{') {
                    let n = self.number()?;
                    let end = if self.eat(',') {
                        if self.cs.get(self.i) == Some(&'}') {
                            None
                        } else {
                            Some(self.number()?)
                        }
                    } else {
                        Some(n)
                    };
                    if !self.eat('}') || end.is_some_and(|e| e < n) {
                        return Err(BAD);
                    }
                    Some((n, end))
                } else {
                    None
                };
                if let Some((lo, hi)) = rep {
                    self.eat('?');
                    atom = Re::Repeat(Box::new(atom), lo, hi);
                }
                parts.push(atom);
            }
            alts.push(Re::Seq(parts));
            if !self.eat('|') {
                break;
            }
        }
        Ok(Re::Alt(alts))
    }
}
/// Code point ranges, whether they are negated, and the target state.
type Edge = (Vec<(u32, u32)>, bool, usize);
#[derive(Default)]
struct State {
    eps: Vec<usize>,
    edge: Option<Edge>,
    accept: Option<usize>,
}
#[derive(Default)]
struct Graph {
    nodes: Vec<State>,
    cuts: BTreeSet<u32>,
}
impl Graph {
    fn node(&mut self) -> R<usize> {
        if self.nodes.len() >= 512 {
            return Err(LIMIT);
        }
        self.nodes.push(State::default());
        Ok(self.nodes.len() - 1)
    }
    fn link(&mut self, r: &Re, a: usize, b: usize) -> R<()> {
        match r {
            Re::Set(ranges, neg) => {
                for &(l, h) in ranges {
                    self.cuts.insert(l);
                    if h < 0x10ffff {
                        self.cuts.insert(h + 1);
                    }
                }
                let start = self.node()?;
                self.nodes[a].eps.push(start);
                self.nodes[start].edge = Some((ranges.clone(), *neg, b));
            }
            Re::Seq(parts) => {
                let mut at = a;
                for p in parts {
                    let dest = self.node()?;
                    self.link(p, at, dest)?;
                    at = dest;
                }
                self.nodes[at].eps.push(b);
            }
            Re::Alt(parts) => {
                for p in parts {
                    self.link(p, a, b)?;
                }
            }
            Re::Repeat(p, min, max) => {
                // A loop must never return to a shared arm/alternation entry.
                // Otherwise 1* followed by a sibling 2 would also accept 12.
                let mut at = self.node()?;
                self.nodes[a].eps.push(at);
                for _ in 0..*min {
                    let d = self.node()?;
                    self.link(p, at, d)?;
                    at = d;
                }
                self.nodes[at].eps.push(b);
                if let Some(max) = max {
                    for _ in *min..*max {
                        let d = self.node()?;
                        self.link(p, at, d)?;
                        at = d;
                        self.nodes[at].eps.push(b);
                    }
                } else {
                    let d = self.node()?;
                    self.link(p, at, d)?;
                    self.nodes[d].eps.push(at);
                }
            }
        }
        Ok(())
    }
    fn close(&self, mut todo: Vec<usize>, work: &mut usize) -> R<Vec<usize>> {
        let mut seen = BTreeSet::new();
        while let Some(q) = todo.pop() {
            *work = work.checked_sub(1).ok_or(LIMIT)?;
            if seen.insert(q) {
                todo.extend(&self.nodes[q].eps);
            }
        }
        Ok(seen.into_iter().collect())
    }
    fn dfa(&self, values: &[u64], fallback: Option<u64>, first: bool) -> R<Dfa> {
        let mut work = 1_000_000usize;
        let mut cuts: Vec<_> = self
            .cuts
            .iter()
            .copied()
            .filter(|c| !(0xd800..0xe000).contains(c))
            .collect();
        cuts.extend([0, 0xe000]);
        cuts.sort_unstable();
        cuts.dedup();
        let mut states = vec![self.close(vec![0], &mut work)?];
        let mut ids = BTreeMap::from([(states[0].clone(), 0u16)]);
        let mut rows = vec![];
        let mut results = vec![];
        let mut used = BTreeSet::new();
        while results.len() < states.len() {
            let state = states[results.len()].clone();
            let mut hits = state.iter().filter_map(|&i| self.nodes[i].accept);
            let arm = hits.next().unwrap_or(values.len());
            if !first && hits.next().is_some() {
                return Err("E_REGEX_OVERLAP");
            }
            used.insert(arm);
            results.push(
                values
                    .get(arm)
                    .copied()
                    .or(fallback)
                    .ok_or("E_REGEX_COVERAGE")?,
            );
            for &cp in &cuts {
                let mut next = vec![];
                for &q in &state {
                    work = work.checked_sub(1).ok_or(LIMIT)?;
                    if let Some((ranges, neg, dest)) = &self.nodes[q].edge {
                        work = work.checked_sub(ranges.len()).ok_or(LIMIT)?;
                        if ranges.iter().any(|&(lo, hi)| lo <= cp && cp <= hi) != *neg {
                            next.push(*dest);
                        }
                    }
                }
                let target = self.close(next, &mut work)?;
                if !ids.contains_key(&target) {
                    if states.len() >= 512 || (states.len() + 1) * cuts.len() > 16384 {
                        return Err("E_REGEX_PROOF_BUDGET");
                    }
                    ids.insert(target.clone(), states.len() as u16);
                    states.push(target.clone());
                }
                rows.push(ids[&target]);
            }
        }
        if used.len() != values.len() + usize::from(fallback.is_some()) {
            return Err("E_REGEX_UNREACHABLE");
        }
        Ok(Dfa {
            cuts,
            rows,
            results,
        })
    }
}
struct Dfa {
    cuts: Vec<u32>,
    rows: Vec<u16>,
    results: Vec<u64>,
}

#[derive(Clone)]
enum Pattern {
    Regex(usize),
    Number(u64),
    Int,
}
struct Parser {
    tokens: Vec<Token>,
    at: usize,
    names: BTreeSet<String>,
    regex: BTreeMap<String, usize>,
    trees: Vec<Re>,
    patterns: BTreeMap<String, Vec<Pattern>>,
    arrays: BTreeSet<String>,
    // Private total projections are specialized at each descriptor use.
    projections: BTreeMap<String, (usize, usize)>,
}
impl Parser {
    fn peek(&self) -> &Tok {
        &self.tokens[self.at].tok
    }
    fn eat(&mut self, t: Tok) -> bool {
        if self.peek() == &t {
            self.at += 1;
            true
        } else {
            false
        }
    }
    fn take(&mut self, t: Tok) -> R<()> {
        if self.eat(t) {
            Ok(())
        } else {
            Err(BAD)
        }
    }
    fn word(&mut self, s: &str) -> R<()> {
        self.take(Tok::Ident(s.into()))
    }
    fn id(&mut self) -> R<String> {
        if let Tok::Ident(s) = self.peek().clone() {
            self.at += 1;
            Ok(s)
        } else {
            Err(BAD)
        }
    }
    fn name(&mut self) -> R<String> {
        let name = self.id()?;
        if name.len() > 64
            || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            || matches!(
                name.as_str(),
                "_" | "regex"
                    | "Regex"
                    | "Pattern"
                    | "int"
                    | "string"
                    | "const"
                    | "define"
                    | "fnc"
                    | "pub"
                    | "return"
                    | "match"
                    | "over"
                    | "end"
                    | "first"
                    | "on"
                    | "is"
                    | "true"
                    | "false"
                    | "let"
                    | "if"
                    | "else"
                    | "class"
                    | "actor"
                    | "as"
                    | "mut"
                    | "val"
                    | "void"
                    | "bool"
                    | "for"
                    | "while"
                    | "switch"
                    | "case"
                    | "default"
            )
            || !self.names.insert(name.clone())
        {
            return Err("E_REGEX_NAME");
        }
        Ok(name)
    }
    fn int(&mut self) -> R<u64> {
        if let Tok::Int(Some(n)) = self.peek() {
            let v = *n;
            self.at += 1;
            Ok(v)
        } else {
            Err(BAD)
        }
    }
    fn string(&mut self) -> R<String> {
        if let Tok::Str(s) = self.peek().clone() {
            if s.len() > 256 {
                return Err(LIMIT);
            }
            self.at += 1;
            Ok(s)
        } else {
            Err(BAD)
        }
    }
    fn projection(&mut self) -> R<()> {
        if self.projections.len() >= 32 {
            return Err(LIMIT);
        }
        self.word("define")?;
        self.word("fnc")?;
        let function = self.name()?;
        self.take(Tok::LParen)?;
        let mut params = vec![];
        loop {
            if params.len() >= 16 {
                return Err(LIMIT);
            }
            self.word("Pattern")?;
            params.push(self.name()?);
            if !self.eat(Tok::Comma) {
                break;
            }
        }
        self.take(Tok::RParen)?;
        self.take(Tok::Colon)?;
        self.word("Pattern")?;
        self.take(Tok::LBrace)?;
        self.word("return")?;
        let result = self.id()?;
        let slot = params
            .iter()
            .position(|p| *p == result)
            .ok_or("E_PATTERN_RETURN")?;
        self.take(Tok::Semi)?;
        self.take(Tok::RBrace)?;
        for param in &params {
            self.names.remove(param);
        }
        self.projections.insert(function, (params.len(), slot));
        Ok(())
    }
    fn descriptor(&mut self) -> R<Pattern> {
        self.descriptor_at(0)
    }
    fn descriptor_at(&mut self, depth: usize) -> R<Pattern> {
        if depth > 32 {
            return Err(LIMIT);
        }
        let name = self.id()?;
        if let Some(&(arity, slot)) = self.projections.get(&name) {
            self.take(Tok::LParen)?;
            let mut selected = None;
            for i in 0..arity {
                if i != 0 {
                    self.take(Tok::Comma)?;
                }
                // Type-check every operand, including unselected arguments.
                let arg = self.descriptor_at(depth + 1)?;
                if i == slot {
                    selected = Some(arg);
                }
            }
            self.take(Tok::RParen)?;
            return selected.ok_or(BAD);
        }
        match name.as_str() {
            "regex!" => {
                let id = self.id()?;
                Ok(Pattern::Regex(
                    *self.regex.get(&id).ok_or("E_REGEX_OPERAND")?,
                ))
            }
            "on" => Ok(Pattern::Number(self.int()?)),
            "is" => {
                self.word("int")?;
                Ok(Pattern::Int)
            }
            _ => {
                let index = if self.arrays.contains(&name) {
                    self.take(Tok::LBracket)?;
                    let n = usize::try_from(self.int()?).map_err(|_| BAD)?;
                    self.take(Tok::RBracket)?;
                    n
                } else {
                    0
                };
                self.patterns
                    .get(&name)
                    .and_then(|v| v.get(index))
                    .cloned()
                    .ok_or("E_PATTERN_INDEX")
            }
        }
    }
    fn parse(&mut self) -> R<Vec<u8>> {
        while self.eat(Tok::Ident("const".into())) {
            if self.names.len() >= 64 {
                return Err(LIMIT);
            }
            if self.eat(Tok::Ident("Regex".into())) {
                let name = self.name()?;
                self.take(Tok::Assign)?;
                self.word("Regex")?;
                self.take(Tok::LParen)?;
                let mut reader = Reader {
                    cs: self.string()?.chars().collect(),
                    i: 0,
                };
                let tree = reader.read(0)?;
                if reader.i != reader.cs.len() {
                    return Err(BAD);
                }
                self.take(Tok::RParen)?;
                self.regex.insert(name, self.trees.len());
                self.trees.push(tree);
            } else {
                self.word("Pattern")?;
                let array = self.eat(Tok::LBracket);
                if array {
                    self.take(Tok::RBracket)?;
                }
                let name = self.name()?;
                self.take(Tok::Assign)?;
                let mut parts = vec![];
                if array {
                    self.take(Tok::LBracket)?;
                    loop {
                        if parts.len() >= 64 {
                            return Err(LIMIT);
                        }
                        let p = self.descriptor()?;
                        if parts.iter().any(|q| match (&p, q) {
                            (Pattern::Number(a), Pattern::Number(b)) => a == b,
                            (Pattern::Int, Pattern::Int) => true,
                            _ => false,
                        }) {
                            return Err("E_PATTERN_DUPLICATE");
                        }
                        parts.push(p);
                        if !self.eat(Tok::Comma) {
                            break;
                        }
                    }
                    self.take(Tok::RBracket)?;
                    self.arrays.insert(name.clone());
                } else {
                    parts.push(self.descriptor()?);
                }
                self.patterns.insert(name, parts);
            }
            self.take(Tok::Semi)?;
        }
        while matches!(self.peek(), Tok::Ident(s) if s == "define")
            && matches!(self.tokens.get(self.at + 1).map(|t| &t.tok), Some(Tok::Ident(s)) if s == "fnc")
        {
            self.projection()?;
        }
        self.word("define")?;
        self.word("pub")?;
        self.word("fnc")?;
        let export = self.name()?;
        self.take(Tok::LParen)?;
        let param = if self.eat(Tok::Ident("int".into())) {
            Some(self.name()?)
        } else {
            None
        };
        self.take(Tok::RParen)?;
        if !self.eat(Tok::Colon) {
            self.take(Tok::Arrow)?;
        }
        self.word("int")?;
        self.take(Tok::LBrace)?;
        let local = if let Some(n) = param {
            self.word("const")?;
            self.word("string")?;
            let s = self.name()?;
            self.take(Tok::Assign)?;
            self.word(&format!("@decimal:{n}"))?;
            self.take(Tok::Semi)?;
            Some(s)
        } else {
            None
        };
        self.word("return")?;
        self.word("match")?;
        self.take(Tok::Lt)?;
        self.word("int")?;
        self.take(Tok::Gt)?;
        let first = self.eat(Tok::Ident("first".into()));
        let literal = if let Some(s) = local {
            self.word(&s)?;
            None
        } else {
            Some(self.string()?)
        };
        self.word("over")?;
        let mut graph = Graph::default();
        graph.node()?;
        let mut values = vec![];
        let mut fallback = None;
        loop {
            if fallback.is_some() {
                return Err("E_REGEX_UNREACHABLE");
            }
            if self.eat(Tok::Ident("_".into())) {
                self.take(Tok::Arrow)?;
                fallback = Some(self.int()?);
            } else {
                if values.len() >= 16 {
                    return Err(LIMIT);
                }
                let Pattern::Regex(id) = self.descriptor()? else {
                    return Err("E_REGEX_DOMAIN");
                };
                self.take(Tok::Arrow)?;
                let end = graph.node()?;
                graph.nodes[end].accept = Some(values.len());
                graph.link(&self.trees[id], 0, end)?;
                values.push(self.int()?);
            }
            if !self.eat(Tok::Comma) {
                break;
            }
        }
        self.word("end")?;
        self.take(Tok::Semi)?;
        self.take(Tok::RBrace)?;
        self.take(Tok::Eof)?;
        if values.is_empty() || self.at != self.tokens.len() {
            return Err(BAD);
        }
        let dfa = graph.dfa(&values, fallback, first)?;
        Ok(emit(&dfa, &export, literal.as_deref()))
    }
}
pub fn compile(source: &str) -> Result<Vec<u8>, Diagnostic> {
    if source.len() > crate::SOURCE_CAP {
        return Err(Diagnostic::new(
            Pos { line: 1, col: 1 },
            LIMIT,
            "regex guest size",
        ));
    }
    let tokens = lexer::lex_regex_guest(source)?;
    let mut p = Parser {
        tokens,
        at: 0,
        names: BTreeSet::new(),
        regex: BTreeMap::new(),
        trees: vec![],
        patterns: BTreeMap::new(),
        arrays: BTreeSet::new(),
        projections: BTreeMap::new(),
    };
    p.parse().map_err(|code| {
        Diagnostic::new(
            p.tokens[p.at.min(p.tokens.len() - 1)].pos,
            code,
            "closed regular-language match profile",
        )
    })
}

fn uleb(out: &mut Vec<u8>, mut n: usize) {
    while n >= 128 {
        out.push((n as u8 & 127) | 128);
        n >>= 7;
    }
    out.push(n as u8);
}
fn constant(out: &mut Vec<u8>, op: u8, mut n: i64) {
    out.push(op);
    loop {
        let b = n as u8 & 127;
        n >>= 7;
        if (n == 0 && b & 64 == 0) || (n == -1 && b & 64 != 0) {
            out.push(b);
            break;
        }
        out.push(b | 128);
    }
}
fn blob(out: &mut Vec<u8>, data: &[u8]) {
    uleb(out, data.len());
    out.extend(data);
}
fn section(out: &mut Vec<u8>, id: u8, data: &[u8]) {
    out.push(id);
    blob(out, data);
}
fn emit(d: &Dfa, name: &str, literal: Option<&str>) -> Vec<u8> {
    let mut w = b"\0asm\x01\0\0\0".to_vec();
    let mut types = vec![2, 0x60, 2, 0x7f, 0x7f, 1, 0x7f, 0x60];
    if literal.is_some() {
        types.push(0)
    } else {
        types.extend([1, 0x7e])
    }
    types.extend([1, 0x7e]);
    section(&mut w, 1, &types);
    section(&mut w, 3, &[2, 0, 1]);
    section(&mut w, 5, &[1, 1, 1, 1]);
    let mut exports = vec![1];
    blob(&mut exports, name.as_bytes());
    exports.extend([0, 1]);
    section(&mut w, 7, &exports);
    // step(q,cp): find the last interval start <= cp. Scalar intervals
    // include a fresh boundary after the surrogate gap. No guest stores.
    let mut step = vec![1, 1, 0x7f];
    for (i, &c) in d.cuts.iter().enumerate().skip(1) {
        step.extend([0x20, 1]);
        constant(&mut step, 0x41, c.into());
        step.extend([0x4f, 0x04, 0x40]);
        constant(&mut step, 0x41, i as i64);
        step.extend([0x21, 2, 0x0b]);
    }
    step.extend([0x20, 0]);
    constant(&mut step, 0x41, d.cuts.len() as i64);
    step.extend([0x6c, 0x20, 2, 0x6a, 0x41, 1, 0x74, 0x2f, 1, 0, 0x0b]);
    let mut body = vec![1, 1, 0x7f];
    let q = if let Some(input) = literal {
        for c in input.chars() {
            body.extend([0x20, 0]);
            constant(&mut body, 0x41, c as i64);
            body.extend([0x10, 0, 0x21, 0]);
        }
        0
    } else {
        // Emit '-' for negatives, then use unsigned magnitude (including 2^63).
        body.extend([
            0x20, 0, 0x42, 0, 0x53, 0x04, 0x40, 0x20, 1, 0x41, 45, 0x10, 0, 0x21, 1, 0x42, 0, 0x20,
            0, 0x7d, 0x21, 0, 0x0b,
        ]);
        for power in (0..=18).rev() {
            let div = 10i64.pow(power);
            if power > 0 {
                body.extend([0x20, 0]);
                constant(&mut body, 0x42, div);
                body.extend([0x5a, 0x04, 0x40]);
            }
            body.extend([0x20, 1, 0x20, 0]);
            constant(&mut body, 0x42, div);
            body.extend([0x80, 0x42, 10, 0x82, 0xa7, 0x41, 48, 0x6a, 0x10, 0, 0x21, 1]);
            if power > 0 {
                body.push(0x0b)
            }
        }
        1
    };
    // Each row entry is u16. Results are i64 after the transition table.
    body.extend([0x20, q, 0x41, 3, 0x74, 0x29, 0]);
    uleb(&mut body, d.rows.len() * 2);
    body.push(0x0b);
    let mut code = vec![2];
    blob(&mut code, &step);
    blob(&mut code, &body);
    section(&mut w, 10, &code);
    let mut bytes = vec![];
    for row in &d.rows {
        bytes.extend(row.to_le_bytes())
    }
    for n in &d.results {
        bytes.extend(n.to_le_bytes())
    }
    let mut data = vec![1, 0, 0x41, 0, 0x0b];
    blob(&mut data, &bytes);
    section(&mut w, 11, &data);
    w
}
