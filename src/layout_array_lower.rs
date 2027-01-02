//! Local `Array<Struct, layout=...>` values inside ordinary functions.
//!
//! Each array literal becomes one object of consecutive 8-byte integer cells in
//! the physical order its layout asks for (spec chapter 27). Reads and writes
//! go through generated methods that check the index and then compute the cell
//! address, so the ordinary parser, checker and Wasm emitter stay in charge.
//!
//! Scope: a binding with a literal of `int`-field structs, used through
//! `a[i].f`, `a.columns.f[i]` and `a.length`. Whole arrays and whole rows do not
//! move, escape or reach another function yet; those uses are refused.

use crate::ast::{ArrayType, BindKind};
use crate::collection_layout_plan::{Plan, ScalarField, Storage};
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{self, Tok, Token};
use std::collections::BTreeMap;

type R<T> = Result<T, Diagnostic>;

/// Source cannot spell a NUL, so only this pass can create these calls.
pub const CELL: &str = "\0layout_cell";
const CELL_PLACEHOLDER: &str = "__atto_layout_cell";
pub const CLASS_PREFIX: &str = "__atto_layout_";
const MAX_FIELDS: usize = 8;
const MAX_ROWS: usize = 1024;
const MAX_CELLS: u64 = 1024;
const MAX_ARRAYS: usize = 64;
const BOUNDS_MESSAGE: &str = "array index outside logical length";

/// `cell = (i >> shift) * mul + (i & mask) + add`, for an index below the logical
/// length. The generated code checks that first and traps, like a plain array.
/// Covers AoS, SoA and AoSoA.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellMap {
    pub shift: u32,
    pub mul: u32,
    pub mask: u32,
    pub add: u32,
}

impl CellMap {
    pub fn cell(&self, index: u32) -> u32 {
        (index >> self.shift) * self.mul + (index & self.mask) + self.add
    }
    fn new(layout: Storage, fields: u32, rows: u32, field: u32) -> Self {
        match layout {
            Storage::Aos => CellMap { shift: 0, mul: fields, mask: 0, add: field },
            Storage::Soa => CellMap { shift: 0, mul: 1, mask: 0, add: field * rows },
            Storage::Aosoa(lanes) => {
                let lanes = u32::from(lanes);
                CellMap { shift: lanes.trailing_zeros(), mul: fields * lanes, mask: lanes - 1, add: field * lanes }
            }
        }
    }
}

struct Array {
    class: usize,
    fields: Vec<String>,
    rows: usize,
    declared: BindKind,
    /// Brace depth of the block that owns the binding.
    depth: usize,
}

#[derive(PartialEq)]
struct Shape {
    element: String,
    layout: Storage,
    fields: usize,
    rows: usize,
}

struct Lower<'a> {
    t: &'a [Token],
    structs: BTreeMap<String, Vec<String>>,
    shapes: Vec<Shape>,
    live: BTreeMap<String, Array>,
}

fn err<T>(pos: Pos, code: &'static str, message: impl Into<String>) -> R<T> {
    Err(Diagnostic::new(pos, code, message))
}
fn word(t: &[Token], i: usize, s: &str) -> bool {
    matches!(t.get(i).map(|x| &x.tok), Some(Tok::Ident(n)) if n == s)
}
fn is(t: &[Token], i: usize, tok: Tok) -> bool {
    t.get(i).is_some_and(|x| x.tok == tok)
}
fn name(t: &[Token], i: usize) -> Option<&str> {
    match t.get(i).map(|x| &x.tok) {
        Some(Tok::Ident(n)) => Some(n),
        _ => None,
    }
}
fn pos(t: &[Token], i: usize) -> Pos {
    t.get(i).or(t.last()).map_or(Pos { line: 1, col: 1 }, |x| x.pos)
}
fn fragment(src: &str, at: Pos) -> R<Vec<Token>> {
    let mut out = lexer::lex(src)?;
    if is(&out, out.len().wrapping_sub(1), Tok::Eof) { out.pop(); }
    for x in &mut out {
        x.pos = at;
        if matches!(&x.tok, Tok::Ident(n) if n == CELL_PLACEHOLDER) { x.tok = Tok::Ident(CELL.into()); }
    }
    Ok(out)
}

/// `define struct S { f: int; }` or `define struct S as int f; end`, with only
/// `int` fields. Any other struct stays with the existing passes.
fn int_struct(t: &[Token], i: usize) -> Option<(String, Vec<String>, usize)> {
    if !word(t, i, "define") || !word(t, i + 1, "struct") { return None; }
    let owner = name(t, i + 2)?.to_owned();
    let braces = is(t, i + 3, Tok::LBrace);
    if !braces && !word(t, i + 3, "as") { return None; }
    let (mut j, mut fields) = (i + 4, Vec::<String>::new());
    loop {
        if if braces { is(t, j, Tok::RBrace) } else { word(t, j, "end") } { break; }
        let field = if word(t, j, "int") && name(t, j + 1).is_some() {
            j += 2;
            name(t, j - 1)?
        } else if is(t, j + 1, Tok::Colon) && word(t, j + 2, "int") {
            j += 3;
            name(t, j - 3)?
        } else {
            return None;
        };
        if !is(t, j, Tok::Semi) || fields.iter().any(|f| f == field) || fields.len() >= MAX_FIELDS { return None; }
        fields.push(field.to_owned());
        j += 1;
    }
    (!fields.is_empty()).then_some((owner, fields, j + 1))
}

/// A binding whose type is an Array of a known struct. Returns the binding
/// name, its declaration, the array type and the index of the first token
/// after `=`.
fn binding(t: &[Token], i: usize, structs: &BTreeMap<String, Vec<String>>)
    -> R<Option<(String, BindKind, ArrayType, usize)>> {
    let explicit_mut = word(t, i + 1, "mut");
    let declared = match name(t, i) {
        Some("let") if explicit_mut => BindKind::LetMutOwner,
        Some("let") => BindKind::Let,
        Some("const") if !explicit_mut => BindKind::Const,
        Some("val" | "const") => BindKind::Val,
        _ => return Ok(None),
    };
    let i = i + usize::from(explicit_mut);
    let (at, named) = if word(t, i + 1, "Array") && is(t, i + 2, Tok::Lt) {
        (i + 1, None)
    } else if is(t, i + 2, Tok::Colon) && word(t, i + 3, "Array") && is(t, i + 4, Tok::Lt) {
        (i + 3, name(t, i + 1))
    } else {
        return Ok(None);
    };
    // Another Array profile may own this source; its errors are not ours.
    let Ok((ty, mut next)) = crate::collection_layout_type::parse(t, at) else { return Ok(None) };
    if !structs.contains_key(&ty.element) { return Ok(None); }
    let bound = match named {
        Some(n) => n,
        None => {
            next += 1;
            match name(t, next - 1) {
                Some(n) => n,
                None => return err(pos(t, next - 1), "E_SYNTAX", "expected a name after the Array type"),
            }
        }
    };
    if !is(t, next, Tok::Assign) {
        return err(pos(t, next), "E_SYNTAX", "an Array binding needs '=' and a literal");
    }
    Ok(Some((bound.to_owned(), declared, ty, next + 1)))
}

/// End of an expression: the first `,`, `;` or closing bracket outside nesting.
fn expression_end(t: &[Token], mut i: usize) -> usize {
    let mut depth = 0usize;
    while let Some(x) = t.get(i) {
        match x.tok {
            Tok::LParen | Tok::LBracket | Tok::LBrace => depth += 1,
            Tok::RParen | Tok::RBracket | Tok::RBrace if depth == 0 => break,
            Tok::RParen | Tok::RBracket | Tok::RBrace => depth -= 1,
            Tok::Comma | Tok::Semi if depth == 0 => break,
            Tok::Eof => break,
            _ => {}
        }
        i += 1;
    }
    i
}

/// An element place, or the constant length of an array or one of its columns.
enum Use {
    Cell { field: usize, index: (usize, usize), end: usize },
    Length { end: usize },
}

impl Lower<'_> {
    fn field(&self, array: &Array, i: usize) -> R<usize> {
        let found = name(self.t, i).and_then(|f| array.fields.iter().position(|x| x == f));
        match found {
            Some(k) => Ok(k),
            None => err(pos(self.t, i), "E_STRUCT_FIELD", "the array element has no such field"),
        }
    }

    fn index(&self, rows: usize, open: usize) -> R<(usize, usize)> {
        let close = expression_end(self.t, open + 1);
        if close == open + 1 || !is(self.t, close, Tok::RBracket) {
            return err(pos(self.t, close), "E_SYNTAX", "expected one index expression and ']'");
        }
        // A literal index is settled now; any other index is checked when it runs.
        let negative = is(self.t, open + 1, Tok::Minus);
        let literal = open + 1 + usize::from(negative);
        if let (Some(Tok::Int(n)), true) = (self.t.get(literal).map(|x| &x.tok), literal + 1 == close) {
            if !n.is_some_and(|n| n < rows as u64 && (!negative || n == 0)) {
                return err(pos(self.t, open + 1), "E_LAYOUT_BOUNDS", BOUNDS_MESSAGE);
            }
        }
        Ok((open + 1, close))
    }

    fn usage(&self, array: &Array, i: usize) -> R<Use> {
        let t = self.t;
        if is(t, i + 1, Tok::LBracket) {
            let index = self.index(array.rows, i + 1)?;
            if !is(t, index.1 + 1, Tok::Dot) {
                return err(pos(t, i), "E_UNSUPPORTED",
                    "a whole row cannot be read or replaced yet; use one field, such as a[i].x");
            }
            let field = self.field(array, index.1 + 2)?;
            return Ok(Use::Cell { field, index, end: index.1 + 3 });
        }
        if is(t, i + 1, Tok::Dot) && word(t, i + 2, "length") { return Ok(Use::Length { end: i + 3 }); }
        if is(t, i + 1, Tok::Dot) && word(t, i + 2, "columns") && is(t, i + 3, Tok::Dot) {
            let field = self.field(array, i + 4)?;
            if is(t, i + 5, Tok::Dot) && word(t, i + 6, "length") { return Ok(Use::Length { end: i + 7 }); }
            if is(t, i + 5, Tok::LBracket) {
                let index = self.index(array.rows, i + 5)?;
                return Ok(Use::Cell { field, index, end: index.1 + 1 });
            }
        }
        err(pos(t, i), "E_UNSUPPORTED",
            "a layout array cannot be renamed, passed, returned or captured yet; use a[i].field, a.columns.field[i] or a.length")
    }

    /// `name.method(index...` with the index itself lowered.
    fn open_call(&mut self, out: &mut Vec<Token>, at: usize, method: String, index: (usize, usize)) -> R<()> {
        let p = pos(self.t, at);
        out.push(self.t[at].clone());
        out.extend([Tok::Dot, Tok::Ident(method), Tok::LParen].map(|tok| Token { tok, pos: p }));
        self.range(index.0, index.1, out, 0)?;
        Ok(())
    }

    /// Lower tokens `i..end` into `out`. `depth` counts open braces.
    fn range(&mut self, mut i: usize, end: usize, out: &mut Vec<Token>, mut depth: usize) -> R<()> {
        let t = self.t;
        while i < end {
            let p = t[i].pos;
            if let Some((_, _, next)) = int_struct(t, i) {
                let (owner, fields, _) = int_struct(t, i).expect("just matched");
                let mut src = format!("define struct {owner} as\n");
                for f in &fields { src.push_str(&format!("int {f};\n")); }
                src.push_str("end\n");
                out.extend(fragment(&src, p)?);
                i = next;
                continue;
            }
            if let Some((bound, declared, ty, first)) = binding(t, i, &self.structs)? {
                if self.live.contains_key(&bound) {
                    return err(p, "E_UNSUPPORTED", format!("layout array '{bound}' cannot be shadowed"));
                }
                i = self.literal(bound, ty, declared, first, depth, out)?;
                continue;
            }
            match &t[i].tok {
                Tok::LBrace => depth += 1,
                Tok::RBrace => {
                    self.live.retain(|_, a| a.depth < depth);
                    depth = depth.saturating_sub(1);
                }
                Tok::Ident(n) if matches!(n.as_str(), "fnc" | "mtd" | "define") && depth == 0 => self.live.clear(),
                Tok::Ident(n) if self.live.contains_key(n)
                    // `other.name` and the label in `call(name: value)` are not this binding.
                    && !(i > 0 && is(t, i - 1, Tok::Dot))
                    && !(is(t, i + 1, Tok::Colon) && i > 0
                        && matches!(t[i - 1].tok, Tok::LParen | Tok::Comma | Tok::LBrace)) =>
                {
                    let array = &self.live[n];
                    let (rows, declared) = (array.rows, array.declared);
                    match self.usage(array, i)? {
                        Use::Length { end } => {
                            out.push(Token { tok: Tok::Int(Some(rows as u64)), pos: p });
                            i = end;
                        }
                        Use::Cell { field, index, end } => i = self.cell(i, field, index, end, declared, out)?,
                    }
                    continue;
                }
                _ => {}
            }
            out.push(t[i].clone());
            i += 1;
        }
        Ok(())
    }

    fn cell(&mut self, at: usize, field: usize, index: (usize, usize), end: usize, declared: BindKind,
        out: &mut Vec<Token>) -> R<usize> {
        let t = self.t;
        let p = pos(t, at);
        let set = at > 0 && word(t, at - 1, "set");
        let (method, value) = match t.get(end).map(|x| &x.tok) {
            Some(Tok::Assign) => ('s', true),
            Some(Tok::LeftArrow) if set => ('s', true),
            Some(Tok::PlusAssign) => ('a', true),
            Some(Tok::PlusPlus) => ('a', false),
            _ if set => return err(pos(t, end), "E_SYNTAX", "expected '<-' after the element to set"),
            _ => {
                self.open_call(out, at, format!("g{field}"), index)?;
                out.push(Token { tok: Tok::RParen, pos: p });
                return Ok(end);
            }
        };
        if let Some(why) = name(t, at).and_then(|n| crate::check::read_only_object(declared, n)) { return err(p, "E_IMMUTABLE", why); }
        if set { out.pop(); }
        self.open_call(out, at, format!("{method}{field}"), index)?;
        out.push(Token { tok: Tok::Comma, pos: p });
        let mut next = end + 1;
        if value {
            let stop = expression_end(t, next);
            if stop == next { return err(pos(t, next), "E_SYNTAX", "expected a value"); }
            self.range(next, stop, out, 0)?;
            next = stop;
        } else {
            out.push(Token { tok: Tok::Int(Some(1)), pos: p });
        }
        out.push(Token { tok: Tok::RParen, pos: p });
        Ok(next)
    }

    /// `[S{f: e, ...}, S(f=e, ...)]`: allocate, then store every field expression
    /// once, in source order.
    fn literal(&mut self, bound: String, ty: ArrayType, declared: BindKind, open: usize, depth: usize,
        out: &mut Vec<Token>) -> R<usize> {
        let t = self.t;
        let p = pos(t, open);
        let fields = self.structs[&ty.element].clone();
        if !is(t, open, Tok::LBracket) {
            return err(p, "E_UNSUPPORTED", "a layout array must start from a literal such as [S{x: 1}]");
        }
        let (mut i, mut rows, mut stores) = (open + 1, 0usize, Vec::<Token>::new());
        while !is(t, i, Tok::RBracket) {
            if rows >= MAX_ROWS { return err(pos(t, i), "E_SOURCE_LIMIT", "array literal exceeds 1024 rows"); }
            let row = pos(t, i);
            let braces = is(t, i + 1, Tok::LBrace);
            if !word(t, i, &ty.element) || !(braces || is(t, i + 1, Tok::LParen)) {
                return err(row, "E_TYPE", format!("expected a {} value", ty.element));
            }
            let (separator, close) = if braces { (Tok::Colon, Tok::RBrace) } else { (Tok::Assign, Tok::RParen) };
            let mut seen = vec![false; fields.len()];
            i += 2;
            while !is(t, i, close.clone()) {
                let at = pos(t, i);
                let Some(k) = name(t, i).and_then(|f| fields.iter().position(|x| x == f)) else {
                    return err(at, "E_STRUCT_FIELD", "unknown struct field");
                };
                if std::mem::replace(&mut seen[k], true) { return err(at, "E_STRUCT_FIELD", "duplicate struct field"); }
                if !is(t, i + 1, separator.clone()) {
                    return err(pos(t, i + 1), "E_LAYOUT_SYNTAX", "use S{field: value} or S(field=value)");
                }
                let stop = expression_end(t, i + 2);
                if stop == i + 2 { return err(pos(t, stop), "E_SYNTAX", "expected a field value"); }
                if (i + 2..stop).any(|k| word(t, k, &bound)) {
                    return err(at, "E_UNKNOWN_NAME", format!("'{bound}' is not available in its own initializer"));
                }
                stores.extend(fragment(&format!("{bound}.s{k}({rows},"), at)?);
                self.range(i + 2, stop, &mut stores, 0)?;
                stores.extend(fragment(");", at)?);
                i = stop;
                if is(t, i, Tok::Comma) { i += 1; } else if !is(t, i, close.clone()) {
                    return err(pos(t, i), "E_LAYOUT_SYNTAX", "expected ',' or the end of the struct value");
                }
            }
            if let Some(k) = seen.iter().position(|s| !s) {
                return err(row, "E_STRUCT_FIELD", format!("missing field '{}'", fields[k]));
            }
            i += 1;
            rows += 1;
            if is(t, i, Tok::Comma) {
                i += 1;
                if is(t, i, Tok::RBracket) { return err(pos(t, i), "E_LAYOUT_SYNTAX", "trailing row comma"); }
            } else if !is(t, i, Tok::RBracket) {
                return err(pos(t, i), "E_LAYOUT_SYNTAX", "expected ',' or ']' after an array element");
            }
        }
        if !is(t, i + 1, Tok::Semi) {
            return err(pos(t, i + 1), "E_UNSUPPORTED", "expected ';' after the array literal");
        }
        let shape = Shape { element: ty.element, layout: ty.layout, fields: fields.len(), rows };
        cells(&shape, ty.pos)?;
        let class = match self.shapes.iter().position(|s| *s == shape) {
            Some(k) => k,
            None if self.shapes.len() >= MAX_ARRAYS => return err(p, "E_SOURCE_LIMIT", "too many array shapes"),
            None => { self.shapes.push(shape); self.shapes.len() - 1 }
        };
        // The private object must be initialized even for a read-only array.
        // Source-level writes are checked by cell() against the original binding.
        out.extend(fragment(&format!("val {bound} = new {CLASS_PREFIX}{class}();"), p)?);
        out.extend(stores);
        self.live.insert(bound, Array { class, fields, rows, declared, depth });
        Ok(i + 2)
    }
}

fn cells(s: &Shape, at: Pos) -> R<u64> {
    let plan = Plan::new(s.layout, vec![ScalarField { size: 8, align: 8 }; s.fields], s.rows as u64);
    match plan {
        Ok(plan) if plan.total_bytes() / 8 <= MAX_CELLS => Ok(plan.total_bytes() / 8),
        _ => err(at, "E_SOURCE_LIMIT", "a layout array is limited to 1024 cells, padding included"),
    }
}

fn class_source(id: usize, s: &Shape, count: u64) -> String {
    let mut src = format!("define class {CLASS_PREFIX}{id} as\n");
    for k in 0..count.max(1) { src.push_str(&format!("let int c{k} = 0;\n")); }
    for f in 0..s.fields {
        let m = CellMap::new(s.layout, s.fields as u32, s.rows as u32, f as u32);
        let at = format!("{CELL_PLACEHOLDER}(i, {}, {}, {}, {}, {}", m.shift, m.mul, m.mask, m.add, s.rows);
        src.push_str(&format!("pub mtd g{f}(int i): int {{\nreturn {at});\n}}\n"));
        src.push_str(&format!("pub mtd s{f}(mut self)(int i, int v): void {{\n{at}, v);\nreturn;\n}}\n"));
        src.push_str(&format!("pub mtd a{f}(mut self)(int i, int v): void {{\n{at}, {at}) + v);\nreturn;\n}}\n"));
    }
    src.push_str("end\n");
    src
}

/// Lower every supported layout array. `None` means the source has none.
pub fn lower(t: &[Token]) -> R<Option<Vec<Token>>> {
    let structs: BTreeMap<_, _> = (0..t.len()).filter_map(|i| int_struct(t, i)).map(|(n, f, _)| (n, f)).collect();
    if structs.is_empty() { return Ok(None); }
    let mut any = false;
    for i in 0..t.len() { any |= binding(t, i, &structs)?.is_some(); }
    if !any { return Ok(None); }
    if let Some(x) = t.iter().find(|x| matches!(&x.tok, Tok::Ident(n) if n.starts_with(CLASS_PREFIX))) {
        return err(x.pos, "E_RESERVED", "compiler-owned array names cannot appear in source");
    }
    let mut pass = Lower { t, structs, shapes: vec![], live: BTreeMap::new() };
    let mut out = Vec::with_capacity(t.len());
    pass.range(0, t.len(), &mut out, 0)?;
    debug_assert!(pass.live.values().all(|a| a.class < pass.shapes.len()));
    // Generated declarations go last, so file headers stay first.
    let end = if is(&out, out.len().wrapping_sub(1), Tok::Eof) { out.pop() } else { None };
    let at = pos(t, 0);
    for (id, s) in pass.shapes.iter().enumerate() {
        out.extend(fragment(&class_source(id, s, cells(s, at)?), at)?);
    }
    out.extend(end);
    if out.len() > lexer::MAX_TOKENS { return err(pos(t, 0), "E_SOURCE_LIMIT", "arrays expand past the token limit"); }
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_initialization_does_not_authorize_writes_to_a_constant_array() {
        let src = "define struct Point { x: int; } pub fnc main(): int { const a: Array<Point, layout=soa> = [Point(x=40 + 2)]; return a[0].x; }";
        crate::compile(src).expect("initialize the private storage of a constant layout array");
        for write in ["a[0].x = 9;", "a.columns.x[0] += 1;", "set a[0].x <- 42;"] {
            let program = src.replace("return", &format!("{write} return"));
            assert_eq!(crate::compile(&program).unwrap_err().code, "E_IMMUTABLE", "{write}");
        }
    }

    /// The address formula and the shared layout planner must agree everywhere.
    #[test]
    fn cell_map_matches_the_layout_plan() {
        for layout in [Storage::Aos, Storage::Soa, Storage::Aosoa(1), Storage::Aosoa(4), Storage::Aosoa(16)] {
            for fields in 1..=5u32 {
                for rows in 1..=19u32 {
                    let cell = ScalarField { size: 8, align: 8 };
                    let plan = Plan::new(layout, vec![cell; fields as usize], u64::from(rows)).unwrap();
                    let mut used = std::collections::BTreeSet::new();
                    for f in 0..fields {
                        let map = CellMap::new(layout, fields, rows, f);
                        for i in 0..rows {
                            let c = map.cell(i);
                            assert_eq!(Some(u64::from(c) * 8), plan.offset(u64::from(i), f as usize),
                                "{layout:?} fields {fields} rows {rows} field {f} index {i}");
                            assert!(used.insert(c), "two elements share a cell");
                        }
                    }
                }
            }
        }
    }
}
