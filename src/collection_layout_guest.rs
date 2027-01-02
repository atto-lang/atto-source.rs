//! First ACTUAL guest-Wasm collection storage profile. This intentionally
//! supports only one local fixed-size Array of scalar-i64 nominal struct rows
//! in a single main(), plus checked row/column cell operations. No actor
//! transfer, dynamic indexing, escaping views, arbitrary expressions, lists,
//! nested elements, or general-purpose array API is admitted.
//!
//! This is a narrowly parsed and TYPE-CHECKED source profile. It lowers into
//! the production typed IR and uses the existing Wasm heap allocator, i64
//! memory loads/stores and checked integer arithmetic helpers. Unsupported
//! sources fail closed before artifact emission. The broader compiler must
//! eventually integrate Array as a first-class nominal generic AST type.

use crate::ast::{BinOp, BindKind, Type};
use crate::check::{Import, TExpr, TFunc, TProgram, TStmt, TE};
use crate::collection_layout_plan::{Plan, ScalarField, Storage};
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{Tok, Token};

const MAX_FIELDS: usize = 64;
const MAX_ROWS: usize = 1024;
// Reserve some heap for the nonzero Wasm allocator start and other metadata.
const MAX_GUEST_ARRAY_BYTES: u64 = (crate::wasm::HEAP_PAGES as u64) * 65_536 - 4_096;

fn error(pos: Pos, code: &'static str, msg: impl Into<String>) -> Diagnostic {
    Diagnostic::new(pos, code, msg)
}

fn unsupported(pos: Pos, what: &str) -> Diagnostic {
    error(pos, "E_UNSUPPORTED", format!("collection guest v1 does not support {what}"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ResolvedType {
    nominal_struct: String,
    layout: Storage,
}

struct Parser<'a> {
    tokens: &'a [Token],
    at: usize,
}
impl<'a> Parser<'a> {
    fn new(tokens: &'a [Token]) -> Self { Self { tokens, at: 0 } }
    fn pos(&self) -> Pos { self.tokens.get(self.at).map_or(Pos::default(), |t| t.pos) }
    fn peek(&self) -> &Tok { &self.tokens[self.at].tok }
    fn take(&mut self) -> Tok {
        let tok = self.peek().clone();
        if tok != Tok::Eof { self.at += 1; }
        tok
    }
    fn eat(&mut self, tok: Tok) -> bool {
        if *self.peek() == tok { self.take(); true } else { false }
    }
    fn expect(&mut self, tok: Tok, expected: &str) -> Result<(), Diagnostic> {
        if self.eat(tok) { Ok(()) } else {
            Err(error(self.pos(), "E_LAYOUT_SYNTAX", format!("expected {expected}")))
        }
    }
    fn word(&mut self, want: &str) -> Result<(), Diagnostic> {
        match self.peek() {
            Tok::Ident(v) if v == want => { self.take(); Ok(()) },
            _ => Err(error(self.pos(), "E_LAYOUT_SYNTAX", format!("expected '{want}'"))),
        }
    }
    fn ident(&mut self) -> Result<String, Diagnostic> {
        match self.take() {
            Tok::Ident(s) => Ok(s),
            _ => Err(error(self.pos(), "E_LAYOUT_SYNTAX", "expected identifier")),
        }
    }
    fn number(&mut self) -> Result<i64, Diagnostic> {
        let pos = self.pos();
        let neg = self.eat(Tok::Minus);
        match self.take() {
            Tok::Int(Some(n)) if (!neg && n <= i64::MAX as u64)
                || (neg && n <= (i64::MAX as u64) + 1) => {
                if neg && n == (i64::MAX as u64) + 1 { Ok(i64::MIN) }
                else if neg { Ok(-(n as i64)) }
                else { Ok(n as i64) }
            }
            _ => Err(error(pos, "E_INTEGER_RANGE", "the scalar layout profile needs a signed i64 constant")),
        }
    }
    fn index(&mut self, len: usize) -> Result<u64, Diagnostic> {
        let pos = self.pos();
        self.expect(Tok::LBracket, "'['")?;
        let n = self.number()?;
        self.expect(Tok::RBracket, "']'")?;
        if n < 0 || n as u64 >= len as u64 {
            return Err(error(pos, "E_LAYOUT_BOUNDS", "array index outside the logical length"));
        }
        Ok(n as u64)
    }
}

/// Reuse the production parser's canonical generic argument resolution.
/// Guest admission remains restricted to a proved local nominal struct.
fn collection_type(p: &mut Parser<'_>, nominal: &str) -> Result<ResolvedType, Diagnostic> {
    let (specialization, next) = crate::collection_layout_type::parse(p.tokens, p.at)?;
    p.at = next;
    if specialization.element != nominal {
        return Err(error(specialization.pos, "E_UNKNOWN_TYPE",
            format!("this scope declares '{nominal}', not '{}'", specialization.element)));
    }
    Ok(ResolvedType { nominal_struct: specialization.element, layout: specialization.layout })
}

/// Single file-local seed, only for the existing bounded struct-array profile.
/// The declared element formal is T, not an invented alias for it.
struct Seed {
    name: String,
    size: i64,
    layout: Storage,
}
fn bundle_name(p: &mut Parser<'_>) -> Result<String, Diagnostic> {
    let pos = p.pos();
    let name = p.ident()?;
    if name.len() > 96 || crate::parser::is_reserved(&name)
        || crate::parser::is_unlowered_ownership_intrinsic(&name)
        || matches!(name.as_str(), "Array" | "infer" | "from" | "make" | "new" | "type"
            | "int" | "bool" | "string" | "byte" | "char" | "float" | "double"
            | "i8" | "i16" | "i32" | "i64" | "u8" | "u16" | "u32" | "u64" | "f32" | "f64"
            | "Map" | "Set" | "List" | "Vector" | "Record" | "Tuple" | "Option" | "Result"
            | "Pointer" | "Channel" | "Future" | "Symbol") {
        return Err(error(pos, "E_GENERIC_NAME", "invalid bundle identifier"));
    }
    Ok(name)
}
fn seed_declaration(p: &mut Parser<'_>, nominal: &str) -> Result<Option<Seed>, Diagnostic> {
    if !matches!(p.peek(), Tok::Ident(w) if w == "type") { return Ok(None); }
    p.word("type")?;
    let name = bundle_name(p)?;
    if name == nominal { return Err(error(p.pos(), "E_GENERIC_DUP", "bundle conflicts with nominal type")); }
    p.expect(Tok::Assign, "'=' after bundle name")?;
    p.expect(Tok::Lt, "'<' before bundle fields")?;
    let mut element = None;
    let mut size = None;
    let mut layout = None;
    loop {
        let pos = p.pos();
        let key = p.ident()?;
        p.expect(Tok::Assign, "'=' after bundle field")?;
        match key.as_str() {
            "T" if element.is_none() => element = Some(p.ident()?),
            "size" if size.is_none() => size = Some(p.number()?),
            "layout" if layout.is_none() => {
                layout = Some(crate::collection_layout_type::layout(p.tokens, &mut p.at)?);
            }
            "T" | "size" | "layout" => return Err(error(pos, "E_GENERIC_DUP", "duplicate bundle field")),
            _ => return Err(error(pos, "E_GENERIC_NAME", "seed requires declared formals T, size, layout")),
        }
        if !p.eat(Tok::Comma) { break; }
    }
    p.expect(Tok::Gt, "'>' after seed bundle")?;
    p.expect(Tok::Semi, "';' after seed declaration")?;
    if element.as_deref() != Some(nominal) {
        return Err(error(p.pos(), "E_UNKNOWN_TYPE", "seed element must resolve to the local nominal struct"));
    }
    let size = size.filter(|n| *n >= 0 && *n <= MAX_ROWS as i64)
        .ok_or_else(|| error(p.pos(), "E_LAYOUT_SIZE", "seed size missing or outside supported range"))?;
    let layout = layout.ok_or_else(|| error(p.pos(), "E_LAYOUT_VALUE", "seed layout must be explicit"))?;
    Ok(Some(Seed { name, size, layout }))
}

fn struct_row(p: &mut Parser<'_>, struct_name: &str, fields: &[String]) -> Result<Vec<i64>, Diagnostic> {
    let pos = p.pos();
    // The Array element type has already resolved to this exact nominal
    // struct, so contextual make cannot select a different same-shape type.
    // Reference construction never initializes an inline struct slot.
    if matches!(p.peek(), Tok::Ident(w) if w == "new") {
        return Err(error(pos, "E_CONSTRUCTION_CATEGORY", "reference construction cannot initialize an inline struct slot"));
    }
    let contextual = matches!(p.peek(), Tok::Ident(w) if w == "make");
    let braces = if contextual {
        p.word("make")?;
        if matches!(p.peek(), Tok::Ident(_)) { p.word(struct_name)?; }
        if p.eat(Tok::LParen) { false } else {
            p.expect(Tok::LBrace, "'(' or '{' after value construction")?;
            true
        }
    } else {
        p.word(struct_name)?;
        if p.eat(Tok::LParen) { false } else {
            p.expect(Tok::LBrace, "'(' or '{' after struct constructor")?;
            true
        }
    };
    let mut out = vec![None; fields.len()];
    let mut count = 0usize;
    loop {
        let field_pos = p.pos();
        let field = p.ident()?;
        if braces && !contextual { p.expect(Tok::Colon, "':' in struct initializer")?; }
        else { p.expect(Tok::Assign, "'=' in struct initializer")?; }
        let value = p.number()?;
        let idx = fields.iter().position(|f| f == &field)
            .ok_or_else(|| error(field_pos, "E_STRUCT_FIELD", format!("unknown field '{field}'")))?;
        if out[idx].replace(value).is_some() {
            return Err(error(field_pos, "E_STRUCT_FIELD", format!("duplicate field '{field}'")));
        }
        count += 1;
        if count > fields.len() { return Err(error(pos, "E_STRUCT_FIELD", "too many initializers")); }
        if !p.eat(Tok::Comma) { break; }
    }
    p.expect(if braces { Tok::RBrace } else { Tok::RParen }, "end of struct constructor")?;
    if out.iter().any(Option::is_none) {
        return Err(error(pos, "E_STRUCT_FIELD", "missing required struct field"));
    }
    Ok(out.into_iter().map(|v| v.expect("validated all fields")).collect())
}

fn loc() -> TE {
    TE { e: TExpr::Local(0), ty: Type::Array(0) }
}
fn i64_const(n: i64) -> TE {
    TE { e: TExpr::I64(n), ty: Type::Int }
}
fn cell(offset: u32) -> TE {
    TE { e: TExpr::CollectionLoad { array: Box::new(loc()), offset }, ty: Type::Int }
}
fn write(offset: u32, value: TE) -> TStmt {
    TStmt::CollectionStore { array: loc(), offset, value }
}

fn build(p: &mut Parser<'_>) -> Result<TProgram, Diagnostic> {
    p.word("define")?;
    p.word("struct")?;
    let nominal = p.ident()?;
    p.expect(Tok::LBrace, "'{' in struct declaration")?;
    let mut fields: Vec<String> = Vec::new();
    while *p.peek() != Tok::RBrace {
        if fields.len() >= MAX_FIELDS {
            return Err(error(p.pos(), "E_SOURCE_LIMIT", "too many scalar struct fields"));
        }
        let pos = p.pos();
        let f = p.ident()?;
        if fields.contains(&f) { return Err(error(pos, "E_STRUCT_FIELD", "duplicate declared field")); }
        p.expect(Tok::Colon, "':' after struct field")?;
        if p.word("int").is_err() { return Err(unsupported(pos, "non-int struct fields")); }
        p.expect(Tok::Semi, "';' after struct field")?;
        fields.push(f);
    }
    p.expect(Tok::RBrace, "'}' after struct definition")?;
    if fields.is_empty() { return Err(error(p.pos(), "E_STRUCT_FIELD", "struct cannot be empty")); }
    p.eat(Tok::Semi);
    let seed = seed_declaration(p, &nominal)?;
    p.word("fnc")?;
    p.word("main")?;
    p.expect(Tok::LParen, "'(' after main")?;
    p.expect(Tok::RParen, "')' after main")?;
    p.expect(Tok::Arrow, "'->' after main")?;
    p.word("int")?;
    p.expect(Tok::LBrace, "'{' in main")?;
    let keyword = p.ident()?;
    let explicit_mut = p.word("mut").is_ok();
    let declared = match keyword.as_str() {
        "let" if explicit_mut => BindKind::LetMutOwner,
        "let" => BindKind::Let,
        "val" => BindKind::Val,
        _ => return Err(error(p.pos(), "E_LAYOUT_SYNTAX", "expected 'let' or 'val'")),
    };
    let variable = p.ident()?;
    p.expect(Tok::Colon, "':' after binding")?;
    let mut capture = None;
    let ty = if let Some(base) = &seed {
        p.word("Array")?;
        p.expect(Tok::Lt, "'<' before inferred bundle")?;
        p.word("infer")?;
        let name = bundle_name(p)?;
        if name == base.name || name == nominal || name == variable || variable == base.name || variable == nominal {
            return Err(error(p.pos(), "E_GENERIC_DUP", "conflicting bundle or value binding"));
        }
        p.word("from")?;
        p.word(&base.name)?;
        p.expect(Tok::Gt, "'>' after seed reference")?;
        capture = Some(name);
        ResolvedType { nominal_struct: nominal.clone(), layout: base.layout }
    } else {
        collection_type(p, &nominal)?
    };
    debug_assert_eq!(ty.nominal_struct, nominal);
    p.expect(Tok::Assign, "'=' after Array type")?;
    p.expect(Tok::LBracket, "'[' for array initializer")?;
    let mut rows: Vec<Vec<i64>> = Vec::new();
    if *p.peek() != Tok::RBracket {
        loop {
            if rows.len() >= MAX_ROWS { return Err(error(p.pos(), "E_SOURCE_LIMIT", "array literal exceeds 1024 rows")); }
            rows.push(struct_row(p, &nominal, &fields)?);
            if !p.eat(Tok::Comma) { break; }
            if *p.peek() == Tok::RBracket { return Err(error(p.pos(), "E_LAYOUT_SYNTAX", "trailing row comma")); }
        }
    }
    p.expect(Tok::RBracket, "']' after array literal")?;
    // Resolve size only after all explicit rows are checked. A seed remains
    // unchanged unless its size is explicitly replaced or reopened.
    use crate::parametric_bundle::{bind, refine_inferred, Formal, Mode};
    let schema = [Formal { name: "size", accepts: |n: &i64| *n >= 0 && *n <= MAX_ROWS as i64 }];
    let inherited = seed.as_ref().map(|base| vec![("size", base.size)]).unwrap_or_default();
    let mut fixed_size = seed.as_ref().map(|base| base.size);
    if matches!(p.peek(), Tok::Ident(word) if word == "with") {
        p.word("with")?;
        if *p.peek() == Tok::LBrace {
            return Err(error(p.pos(), "E_LAYOUT_SYNTAX", "write this clause in angle brackets, as in `with <size=2>`"));
        }
        p.expect(Tok::Lt, "'<' after parametric with")?;
        p.word("size")?;
        p.expect(Tok::Assign, "'=' after size")?;
        let pos = p.pos();
        let resolved = if matches!(p.peek(), Tok::Ident(w) if w == "infer") {
            p.word("infer")?;
            if seed.is_none() {
                return Err(error(pos, "E_LAYOUT_SIZE", "explicit inherited size inference requires a seed"));
            }
            refine_inferred(&schema, &inherited, &[], &["size"], &[("size", rows.len() as i64)])
        } else {
            let size = p.number()?;
            bind(&schema, &inherited, &[("size", size)],
                if seed.is_some() { Mode::Refinement } else { Mode::Application })
        }.map_err(|_| error(pos, "E_LAYOUT_SIZE", "invalid fixed size or inference evidence"))?;
        p.expect(Tok::Gt, "'>' after size parameter")?;
        fixed_size = resolved.first().map(|(_, n)| *n);
    }
    if fixed_size.is_some_and(|n| n != rows.len() as i64) {
        return Err(error(p.pos(), "E_ARRAY_SIZE_MISMATCH", "fixed size must equal explicit initialized row count"));
    }
    p.expect(Tok::Semi, "';' after binding")?;

    let plan = Plan::new(ty.layout, vec![ScalarField { size: 8, align: 8 }; fields.len()], rows.len() as u64)
        .map_err(|e| error(p.pos(), "E_LAYOUT_SIZE", format!("cannot represent collection physical layout: {e:?}")))?;
    if plan.total_bytes() > MAX_GUEST_ARRAY_BYTES {
        return Err(error(p.pos(), "E_LAYOUT_SIZE", "array exceeds the guest heap budget"));
    }
    let bytes = u32::try_from(plan.total_bytes().max(8))
        .map_err(|_| error(p.pos(), "E_LAYOUT_SIZE", "array is too large for wasm32"))?;
    let mut body = vec![TStmt::Set(0, TE { e: TExpr::CollectionAlloc(bytes), ty: Type::Array(0) })];
    for (row, values) in rows.iter().enumerate() {
        for (field, value) in values.iter().enumerate() {
            let offset = plan.offset(row as u64, field).ok_or_else(||
                error(p.pos(), "E_LAYOUT_BOUNDS", "invalid field allocation offset"))?;
            body.push(write(offset as u32, i64_const(*value)));
        }
    }

    // Only checked fixed-index writes are admitted. Disallow address-taking,
    // column views that escape, or any borrowed row alias.
    while !matches!(p.peek(), Tok::Ident(x) if x == "return") {
        let pos = p.pos();
        let owner = p.ident()?;
        if owner != variable { return Err(unsupported(pos, "non-owner mutation")); }
        let row = p.index(rows.len())?;
        p.expect(Tok::Dot, "'.' before field")?;
        let field = p.ident()?;
        let idx = fields.iter().position(|f| f == &field)
            .ok_or_else(|| error(pos, "E_STRUCT_FIELD", "unknown struct field"))?;
        p.expect(Tok::PlusAssign, "'+=' on mutable scalar cell")?;
        if let Some(why) = crate::check::read_only_object(declared, &variable) { return Err(error(pos, "E_IMMUTABLE", why)); }
        let delta = p.number()?;
        p.expect(Tok::Semi, "';' after mutation")?;
        let offset = plan.offset(row, idx).ok_or_else(||
            error(pos, "E_LAYOUT_BOUNDS", "invalid mutation offset"))? as u32;
        body.push(write(offset, TE {
            e: TExpr::Bin(BinOp::Add, Box::new(cell(offset)), Box::new(i64_const(delta))),
            ty: Type::Int,
        }));
    }

    p.word("return")?;
    let pos = p.pos();
    let owner = p.ident()?;
    let result = if let Some(base) = seed.as_ref().filter(|base|
        owner == base.name || capture.as_deref() == Some(owner.as_str())) {
        // A compile-time projection of either checked lexical bundle. No
        // runtime bundle object and no projection before initialization.
        p.expect(Tok::Dot, "'.' before bundle projection")?;
        p.word("size")?;
        let n = if owner == base.name { base.size } else {
            fixed_size.ok_or_else(|| error(pos, "E_LAYOUT_SIZE", "unresolved captured size"))?
        };
        i64_const(n)
    } else {
        if owner != variable { return Err(error(pos, "E_UNBOUND", "return must read from the array owner")); }
        p.expect(Tok::Dot, "'.' in column read")?;
        p.word("columns")?;
        p.expect(Tok::Dot, "'.' before column name")?;
        let f = p.ident()?;
        let field = fields.iter().position(|x| x == &f)
            .ok_or_else(|| error(pos, "E_STRUCT_FIELD", "unknown column"))?;
        let row = p.index(rows.len())?;
        let offset = plan.offset(row, field)
            .ok_or_else(|| error(pos, "E_LAYOUT_BOUNDS", "invalid column read"))? as u32;
        cell(offset)
    };
    p.expect(Tok::Semi, "';' after return")?;
    p.expect(Tok::RBrace, "'}' after main")?;
    if *p.peek() != Tok::Eof {
        return Err(unsupported(p.pos(), "additional top-level source after main"));
    }
    body.push(TStmt::Return(Some(result)));
    Ok(TProgram {
        funcs: vec![TFunc { name: "main".to_owned(), params: vec![], ret: Type::Int,
            locals: vec![Type::Array(0)], body }],
        generators: vec![], tasks: vec![], task_main: false, main: 0, imports: vec![], data: vec![],
        heap: true, globals: vec![], state_records: Default::default(), actors: vec![],
        strings: false, guest_eh: false, raise_tag: false, catch_depth: false, arith_errors: None,
    })
}


// First bounded scalar Array<int> owner profile. Reuses the same typed
// CollectionAlloc/Load/Store IR as the nominal struct layout path.
// The whole program must be a single scalar entry with one local owner.
// No aliases, calls, escaping values, dynamic indices, or recovery are admitted.
const MAX_FLOAT_CELLS: usize = 256;
const MAX_FLOAT_STEPS: usize = 1024;
const MAX_SCALAR_CELLS: usize = 32;
const MAX_SCALAR_WRITES: usize = 128;

fn scalar_literal(p: &mut Parser<'_>) -> Result<i64, Diagnostic> {
    let pos = p.pos();
    let negative = p.eat(Tok::Minus);
    match p.take() {
        Tok::Int(Some(n)) if n <= i64::MAX as u64 => {
            let n = n as i64;
            Ok(if negative { -n } else { n })
        }
        Tok::Int(None) if negative => Ok(i64::MIN),
        _ => Err(error(pos, "E_UNSUPPORTED", "bounded scalar Array requires signed i64 literals")),
    }
}

fn scalar_cell_offset(p: &mut Parser<'_>, len: usize) -> Result<u32, Diagnostic> {
    let pos = p.pos();
    p.expect(Tok::LBracket, "'[' before scalar index")?;
    let index = scalar_literal(p)?;
    p.expect(Tok::RBracket, "']' after scalar index")?;
    // Validate the original signed-wide value before any conversion.
    // No negative normalization or truncation into an in-bounds alias.
    if index < 0 || index >= len as i64 {
        return Err(error(pos, "E_LAYOUT_BOUNDS", "static scalar Array index outside logical length"));
    }
    Ok(((index as u32) + 1) * 8)
}

// Exactly one leading, zero-argument scalar selector returning a signed
// literal is admitted. It is emitted as a real function, not folded into
// a static offset. Broader expressions/calls remain on the normal pipeline.
fn scalar_selector_prefix(toks: &[Token]) -> Option<usize> {
    let w = |i: usize, want: &str| matches!(toks.get(i).map(|t| &t.tok), Some(Tok::Ident(s)) if s == want);
    let t = |i: usize, want: Tok| toks.get(i).is_some_and(|t| t.tok == want);
    if !w(0,"fnc") || !matches!(toks.get(1).map(|t| &t.tok), Some(Tok::Ident(n)) if n != "main")
        || !t(2,Tok::LParen) || !t(3,Tok::RParen)
        || !(t(4,Tok::Colon) || t(4,Tok::Arrow)) || !w(5,"int")
        || !t(6,Tok::LBrace) || !w(7,"return") { return None; }
    let literal = 8 + usize::from(t(8,Tok::Minus));
    if !matches!(toks.get(literal).map(|t| &t.tok), Some(Tok::Int(_)))
        || !t(literal+1,Tok::Semi) || !t(literal+2,Tok::RBrace) { return None; }
    Some(literal+3)
}

#[derive(Clone, Copy)]
enum ScalarCell { Static(u32), Dynamic }
impl ScalarCell {
    fn offset(self, selected: u32) -> u32 {
        match self { Self::Static(offset) => offset, Self::Dynamic => selected }
    }
}
fn scalar_cell(p: &mut Parser<'_>, len: usize, index_name: Option<&str>) -> Result<ScalarCell, Diagnostic> {
    if matches!(p.tokens.get(p.at+1).map(|t| &t.tok), Some(Tok::Ident(n)) if Some(n.as_str()) == index_name)
        && *p.peek() == Tok::LBracket {
        p.expect(Tok::LBracket,"'['")?;
        p.word(index_name.expect("matched index binding"))?;
        p.expect(Tok::RBracket,"']'")?;
        return Ok(ScalarCell::Dynamic);
    }
    scalar_cell_offset(p,len).map(ScalarCell::Static)
}
/// A bad `a[i]` is a contained trap, as in `scalar_array`: `catch` does not see
/// it and `finally` still runs.
const BAD_INDEX: TStmt = TStmt::Panic(crate::sequence_index_guest::INDEX_PANIC);
fn scalar_dispatch(len: usize, store: Option<i64>) -> TStmt {
    dispatch_cell(len, |offset| match store {
        Some(value) => write(offset, i64_const(value)),
        None => TStmt::Return(Some(cell(offset))),
    })
}

fn dispatch_cell(len: usize, action: impl Fn(u32) -> TStmt) -> TStmt {
    // Compare the original i64 local directly against every admitted cell.
    // Only the matching branch contains a load/store at a proven constant
    // offset. No dynamic pointer arithmetic, narrowing, or speculative write.
    if len == 0 { return BAD_INDEX; }
    let arms = (0..len).map(|index| {
        let test = TE { e: TExpr::Bin(BinOp::Eq,
            Box::new(TE { e: TExpr::Local(1), ty: Type::Int }),
            Box::new(i64_const(index as i64))), ty: Type::Bool };
        let offset = ((index+1)*8) as u32;
        (test, vec![action(offset)])
    }).collect();
    TStmt::If(arms, Some(vec![BAD_INDEX]))
}

// Restricted void recovery profile: one lexical try with catch/finally,
// no return/throw inside handlers, no escaping array or caught Error view.
// Every statement is independently parsed, not matched against a corpus.
struct ScalarRecovery<'a> {
    owner: &'a str,
    index: &'a str,
    len: usize,
    data: Vec<u8>,
    imports: std::collections::BTreeSet<Import>,
    statements: usize,
}
impl ScalarRecovery<'_> {
    fn statement(&mut self,p: &mut Parser<'_>, dynamic_allowed: bool) -> Result<TStmt,Diagnostic> {
        self.statements+=1;
        if self.statements > MAX_SCALAR_WRITES {
            return Err(error(p.pos(),"E_SOURCE_LIMIT","scalar recovery exceeds 128 statements"));
        }
        if matches!(p.peek(),Tok::Ident(w) if w=="stdio") {
            p.word("stdio")?;p.expect(Tok::Dot,"'.'")?;p.word("println")?;
            p.expect(Tok::LParen,"'('")?;
            let expression=if let Tok::Str(s)=p.peek().clone() {
                p.take();
                if self.data.len()+s.len()>65536 {
                    return Err(error(p.pos(),"E_SOURCE_LIMIT","scalar recovery string budget"));
                }
                let offset=self.data.len() as u32;
                self.data.extend_from_slice(s.as_bytes());
                self.imports.insert(Import::PrintStr);
                TExpr::PrintStr{offset,len:s.len() as u32,newline:true}
            }else{
                let value=if matches!(p.peek(),Tok::Ident(w) if w==self.owner) {
                    p.word(self.owner)?;
                    cell(scalar_cell_offset(p,self.len)?)
                }else{i64_const(scalar_literal(p)?)};
                self.imports.insert(Import::PrintI64);
                TExpr::Print{value:Box::new(value),newline:true}
            };
            self.imports.insert(Import::PrintNewline);
            p.expect(Tok::RParen,"')'")?;p.expect(Tok::Semi,"';'")?;
            return Ok(TStmt::Expr(TE{e:expression,ty:Type::Void}));
        }
        p.word(self.owner)?;
        let target=scalar_cell(p,self.len,Some(self.index))?;
        p.expect(Tok::Assign,"'='")?;
        let replacement=scalar_literal(p)?;
        p.expect(Tok::Semi,"';'")?;
        match target{
            ScalarCell::Static(offset)=>Ok(write(offset,i64_const(replacement))),
            ScalarCell::Dynamic if dynamic_allowed=>Ok(scalar_dispatch(self.len,Some(replacement))),
            ScalarCell::Dynamic=>Err(unsupported(p.pos(),"dynamic mutation inside cleanup")),
        }
    }
    fn block(&mut self,p: &mut Parser<'_>, dynamic_allowed: bool)->Result<Vec<TStmt>,Diagnostic>{
        p.expect(Tok::LBrace,"'{'")?;
        let mut body=Vec::new();
        while !p.eat(Tok::RBrace){
            body.push(self.statement(p,dynamic_allowed)?);
        }
        Ok(body)
    }
}

fn finish_scalar_recovery(p: &mut Parser<'_>,owner: &str,index: &str,len: usize,
    selector: (String,i64), mut body: Vec<TStmt>,mut locals:Vec<Type>) -> Result<TProgram,Diagnostic>{
    let mut recovery=ScalarRecovery{owner,index,len,
        data:vec![],
        imports:Default::default(),statements:0};
    let pos=p.pos();
    if owner=="stdio" || index=="stdio" || selector.0=="stdio" {
        return Err(error(pos,"E_RESERVED","stdio must resolve to the builtin"));
    }
    // Same typed unwind slots as the checked scalar compiler's void fnc:
    // locals 0=array, 1=index, 2=saved, 3=message, 4=kind, 5=pending,
    // 6=try saved depth.
    // Catch binder is not readable in this profile.
    locals.extend([Type::Bool,Type::Error,Type::Bool,Type::Bool,Type::Bool]);
    body.insert(0,TStmt::UnwindFrame{ret:None,saved:2,msg:3,kind:4,pending:5});
    p.word("try")?;
    let protected=recovery.block(p,true)?;
    p.word("catch")?;p.expect(Tok::LParen,"'('")?;
    if matches!(p.peek(),Tok::Ident(w) if w=="Error"){p.word("Error")?;}
    let binder=p.ident()?;
    if binder=="_" || binder==owner || binder==index || binder==selector.0 ||
        crate::parser::is_reserved(&binder) || crate::prelude::core_constructor(&binder) ||
        matches!(binder.as_str(),"self"|"stdio"|"process"|"Error"|"And"|"Or"|"Xor"|"sleeper"|"main"){
        return Err(error(pos,"E_RESERVED","caught Error binder conflicts with existing name"));
    }
    p.expect(Tok::RParen,"')'")?;
    let caught=recovery.block(p,false)?;
    p.word("finally")?;
    let cleanup=recovery.block(p,false)?;
    body.push(TStmt::Try{saved:6,body:protected,catch:Some(caught),finally:Some(cleanup),pos});
    while !matches!(p.peek(),Tok::Ident(w) if w=="return"){
        body.push(recovery.statement(p,true)?);
    }
    p.word("return")?;p.expect(Tok::Semi,"';'")?;
    p.expect(Tok::RBrace,"'}'")?;
    if *p.peek()!=Tok::Eof{return Err(unsupported(p.pos(),"additional scalar recovery source"));}
    body.push(TStmt::Return(None));
    Ok(TProgram{
        funcs:vec![TFunc{name:selector.0,params:vec![],ret:Type::Int,locals:vec![],
            body:vec![TStmt::Return(Some(i64_const(selector.1)))]},
            TFunc{name:"main".into(),params:vec![],ret:Type::Void,locals,body}],
        generators:vec![],tasks:vec![],task_main:false,main:1,
        imports:recovery.imports.into_iter().collect(),data:recovery.data,
        heap:true,globals:vec![], state_records: Default::default(),actors:vec![],strings:true,
        guest_eh:true,raise_tag:false,catch_depth:false, arith_errors:None,
    })
}

fn scalar_array_candidate(toks: &[Token]) -> bool {
    let selector = scalar_selector_prefix(toks);
    let toks = &toks[selector.unwrap_or(0)..];
    // Do not hijack other collection profiles, overloaded or generic calls,
    // or functions with arbitrary declarations. Match the narrow prefix.
    let start = usize::from(matches!(toks.first().map(|t| &t.tok),
        Some(Tok::Ident(w)) if w == "pub"));
    let Some(prefix) = toks.get(start..start+15) else { return false; };
    let word = |i: usize, want: &str| matches!(&prefix[i].tok, Tok::Ident(w) if w == want);
    word(0, "fnc") && word(1, "main") &&
        prefix[2].tok == Tok::LParen && prefix[3].tok == Tok::RParen &&
        matches!(prefix[4].tok, Tok::Colon | Tok::Arrow) &&
        (word(5, "int") || (selector.is_some() && word(5, "void"))) && prefix[6].tok == Tok::LBrace &&
        word(7, "val") && word(8, "Array") &&
        prefix[9].tok == Tok::Lt && (word(10, "int") || word(10, "float")) &&
        prefix[11].tok == Tok::Gt &&
        matches!(&prefix[12].tok, Tok::Ident(_)) &&
        prefix[13].tok == Tok::Assign && prefix[14].tok == Tok::LBracket
}

// Fixed owner-local FP64 storage extends the same checked collection IR.
// Only literal/static cell expressions are admitted; no escaping reference,
// dynamic selector, arbitrary calls, host storage or implicit conversions.
fn scalar_float_const(p: &mut Parser<'_>) -> Result<TE, Diagnostic> {
    let pos = p.pos();
    let negative = p.eat(Tok::Minus);
    let Tok::Float(bits) = p.take() else {
        return Err(error(pos, "E_LAYOUT_TYPE", "Array<float> requires an explicit float literal"));
    };
    let v = f64::from_bits(bits);
    if !v.is_finite() { return Err(error(pos, "E_LAYOUT_TYPE", "nonfinite array literal")); }
    Ok(TE { e: TExpr::F64(if negative { -v } else { v }), ty: Type::Float })
}

fn float_cell(offset: u32) -> TE {
    TE { e: TExpr::CollectionLoad { array: Box::new(loc()), offset }, ty: Type::Float }
}

const MAX_FLOAT_EXPR_DEPTH: usize = 32;
const MAX_FLOAT_EXPR_NODES: usize = 128;
fn float_budget(p: &Parser<'_>, budget: &mut usize) -> Result<(), Diagnostic> {
    if *budget == 0 { return Err(error(p.pos(), "E_SOURCE_LIMIT", "Array<float> expression exceeds node budget")); }
    *budget -= 1;
    Ok(())
}
fn float_expr(p: &mut Parser<'_>, owner: &str, len: usize, depth: usize,
    min_prec: u8, budget: &mut usize) -> Result<TE, Diagnostic> {
    if depth >= MAX_FLOAT_EXPR_DEPTH {
        return Err(error(p.pos(), "E_SOURCE_LIMIT", "Array<float> expression nesting exceeds budget"));
    }
    float_budget(p, budget)?;
    let mut left = if p.eat(Tok::Minus) {
        let arg = float_expr(p,owner,len,depth+1,3,budget)?;
        TE { e: TExpr::FNeg(Box::new(arg)), ty: Type::Float }
    } else if p.eat(Tok::LParen) {
        let value = float_expr(p,owner,len,depth+1,0,budget)?;
        p.expect(Tok::RParen, "')' after float expression")?;
        value
    } else if matches!(p.peek(), Tok::Ident(n) if n == owner) {
        p.word(owner)?;
        let offset = if p.eat(Tok::Dot) {
            p.word("get")?;
            p.expect(Tok::LParen, "'(' after get")?;
            let pos=p.pos();
            let n=scalar_literal(p)?;
            p.expect(Tok::RParen, "')' after get index")?;
            if n<0 || n as u64>=len as u64 {
                return Err(error(pos, "E_LAYOUT_BOUNDS", "array index outside logical length"));
            }
            ((n as u32)+1)*8
        } else { scalar_cell_offset(p,len)? };
        float_cell(offset)
    } else {
        scalar_float_const(p)?
    };
    loop {
        let (op,prec) = match p.peek() {
            Tok::Plus => (BinOp::Add,1),
            Tok::Minus => (BinOp::Sub,1),
            Tok::Star => (BinOp::Mul,2),
            _ => break,
        };
        if prec < min_prec { break; }
        float_budget(p,budget)?;
        p.take();
        let right=float_expr(p,owner,len,depth+1,prec+1,budget)?;
        left=TE { e:TExpr::Bin(op,Box::new(left),Box::new(right)),ty:Type::Float };
    }
    Ok(left)
}
fn finish_float_array(p: &mut Parser<'_>, owner: &str, len: usize,
    mut body: Vec<TStmt>) -> Result<TProgram,Diagnostic> {
    // The same typed heap, bounded static offsets and exact local owner are
    // used for reads and writes. Every parse/type/bounds check finishes before
    // emitting the module; no user-controlled offset is passed to Wasm.
    let mut steps=0;
    while !matches!(p.peek(),Tok::Ident(w) if w=="return") {
        if steps==MAX_FLOAT_STEPS {
            return Err(error(p.pos(),"E_SOURCE_LIMIT","float Array exceeds 1024 operations"));
        }
        let mut budget=MAX_FLOAT_EXPR_NODES;
        let prefix = p.eat(Tok::Ident("do".into()));
        if prefix || matches!(p.peek(),Tok::Ident(w) if w=="if") {
            p.word("if")?;
            let left=float_expr(p,owner,len,0,0,&mut budget)?;
            let pos=p.pos();
            let op=match p.take() {
                Tok::Ident(w) if w=="eq" => BinOp::Eq,
                Tok::Ident(w) if w=="neq" => BinOp::Ne,
                Tok::EqEq => BinOp::Eq,
                Tok::NotEq => BinOp::Ne,
                _=>return Err(error(pos,"E_LAYOUT_SYNTAX","expected float equality guard")),
            };
            let right=float_expr(p,owner,len,0,0,&mut budget)?;
            let braced = !prefix && p.eat(Tok::LBrace);
            // Preserve bare 'then' in the migration-compatible parser.
            if prefix || (!braced && !p.eat(Tok::Ident("do".into()))) {
                p.word("then")?;
            }
            p.word("return")?;
            let code=scalar_literal(p)?;
            p.expect(Tok::Semi,"';' after guarded return")?;
            if braced {
                p.expect(Tok::RBrace, "'}' after guarded return")?;
            } else {
                p.word("fi")?;
            }
            body.push(TStmt::If(vec![(TE {e:TExpr::Bin(op,Box::new(left),Box::new(right)),ty:Type::Bool},
                vec![TStmt::Return(Some(i64_const(code)))])],None));
        } else {
            let pos=p.pos();
            if p.ident()?!=owner {
                return Err(error(pos,"E_UNSUPPORTED","scalar Array mutation requires its exact local owner"));
            }
            let offset=scalar_cell_offset(p,len)?;
            p.expect(Tok::Assign,"'=' in scalar cell write")?;
            let value=float_expr(p,owner,len,0,0,&mut budget)?;
            p.expect(Tok::Semi,"';' after scalar cell write")?;
            body.push(write(offset,value));
        }
        steps+=1;
    }
    p.word("return")?;
    body.push(TStmt::Return(Some(i64_const(scalar_literal(p)?))));
    p.expect(Tok::Semi,"';' after return")?;
    p.expect(Tok::RBrace,"'}' after main")?;
    if *p.peek()!=Tok::Eof { return Err(unsupported(p.pos(),"additional source in bounded Array<float> profile")); }
    Ok(TProgram {
        funcs:vec![TFunc {name:"main".into(),params:vec![],ret:Type::Int,locals:vec![Type::Array(0)],body}],
        generators:vec![],tasks:vec![],task_main:false,main:0,imports:vec![],data:vec![],
        heap:true,globals:vec![], state_records: Default::default(),actors:vec![],strings:false,guest_eh:false,raise_tag:false,catch_depth:false, arith_errors:None,
    })
}

fn build_scalar_array(p: &mut Parser<'_>) -> Result<TProgram, Diagnostic> {
    let selector = if let Some(end) = scalar_selector_prefix(p.tokens) {
        p.word("fnc")?;
        let pos = p.pos();
        let name = p.ident()?;
        if name == "_" || crate::parser::is_reserved(&name) {
            return Err(error(pos,"E_RESERVED","invalid scalar selector"));
        }
        if crate::check::reserved_top_level_function_name(&name) {
            return Err(error(pos,"E_DUPLICATE",format!("'{name}' is a builtin and cannot be redefined")));
        }
        p.expect(Tok::LParen,"'('")?; p.expect(Tok::RParen,"')'")?;
        if !p.eat(Tok::Colon) { p.expect(Tok::Arrow,"return type")?; }
        p.word("int")?; p.expect(Tok::LBrace,"'{'")?;
        p.word("return")?;
        let value = scalar_literal(p)?;
        p.expect(Tok::Semi,"';'")?; p.expect(Tok::RBrace,"'}'")?;
        debug_assert_eq!(p.at,end);
        Some((name,value))
    } else { None };
    if matches!(p.peek(), Tok::Ident(w) if w == "pub") { p.word("pub")?; }
    p.word("fnc")?;
    p.word("main")?;
    p.expect(Tok::LParen, "'('")?;
    p.expect(Tok::RParen, "')'")?;
    if !p.eat(Tok::Colon) { p.expect(Tok::Arrow, "return type")?; }
    let void_main=matches!(p.peek(),Tok::Ident(w) if w=="void");
    p.word(if void_main {"void"} else {"int"})?;
    p.expect(Tok::LBrace, "'{'")?;
    p.word("val")?;
    p.word("Array")?;
    p.expect(Tok::Lt, "'<'")?;
    let float_owner = matches!(p.peek(), Tok::Ident(w) if w=="float");
    if float_owner && (selector.is_some() || void_main) {
        return Err(unsupported(p.pos(),"dynamic selector or recovery in bounded Array<float>"));
    }
    p.word(if float_owner {"float"} else {"int"})?;
    p.expect(Tok::Gt, "'>'")?;
    let pos = p.pos();
    let owner = p.ident()?;
    if owner == "_" || crate::parser::is_reserved(&owner) {
        return Err(error(pos, "E_RESERVED", "invalid scalar Array owner"));
    }
    p.expect(Tok::Assign, "'='")?;
    p.expect(Tok::LBracket, "'['")?;
    let mut values = Vec::new();
    if !p.eat(Tok::RBracket) {
        loop {
            if float_owner && values.len() >= MAX_FLOAT_CELLS {
                return Err(error(p.pos(), "E_SOURCE_LIMIT", "float Array exceeds 256 cells"));
            }
            if !float_owner && values.len() >= MAX_SCALAR_CELLS {
                return Err(error(p.pos(), "E_SOURCE_LIMIT", "scalar Array exceeds 32 cells"));
            }
            values.push(if float_owner { scalar_float_const(p)? } else { i64_const(scalar_literal(p)?) });
            if p.eat(Tok::RBracket) { break; }
            p.expect(Tok::Comma, "','")?;
            if p.eat(Tok::RBracket) { break; }
        }
    }
    p.expect(Tok::Semi, "';'")?;
    let len = values.len();
    // Slot zero is the length header, consistent with List scalar storage.
    // The fixed upper bound makes every allocated byte offset representable.
    let mut body = vec![TStmt::Set(0, TE {
        e: TExpr::CollectionAlloc(((len + 1) * 8) as u32), ty: Type::Array(0),
    }), write(0, i64_const(len as i64))];
    for (index, value) in values.into_iter().enumerate() {
        body.push(write(((index + 1) * 8) as u32, value));
    }
    if float_owner { return finish_float_array(p,&owner,len,body); }
    let mut locals = vec![Type::Array(0)];
    let mut index_name = None;
    if let Some((name,_)) = &selector {
        p.word("val")?; p.word("int")?;
        let pos=p.pos();
        let index=p.ident()?;
        if index == "_" || index == owner || index == *name || crate::parser::is_reserved(&index) || owner == *name {
            return Err(error(pos,"E_RESERVED","scalar selector and local owners must be distinct"));
        }
        p.expect(Tok::Assign,"'='")?; p.word(name)?;
        p.expect(Tok::LParen,"'('")?; p.expect(Tok::RParen,"')'")?;
        p.expect(Tok::Semi,"';'")?;
        locals.push(Type::Int);
        body.push(TStmt::Set(1, TE { e: TExpr::Call(0,vec![]), ty:Type::Int }));
        index_name=Some(index);
    }
    if void_main {
        let selector=selector.ok_or_else(||unsupported(p.pos(),"void recovery without scalar selector"))?;
        let index=index_name.as_deref().ok_or_else(||unsupported(p.pos(),"missing scalar index binding"))?;
        return finish_scalar_recovery(p,&owner,index,len,selector,body,locals);
    }
    let mut writes = 0;
    while !matches!(p.peek(), Tok::Ident(w) if w == "return") {
        if writes == MAX_SCALAR_WRITES {
            return Err(error(p.pos(), "E_SOURCE_LIMIT", "scalar Array exceeds 128 writes"));
        }
        let pos = p.pos();
        if p.ident()? != owner {
            return Err(error(pos, "E_UNSUPPORTED", "scalar Array mutation requires its exact local owner"));
        }
        // A member setter is only an alias for the checked owner-local
        // scalar write. No arbitrary method calls or aliasing are admitted.
        let setter = p.eat(Tok::Dot);
        let target = if setter {
            p.word("set")?;
            p.expect(Tok::LParen,"'(' after set")?;
            let target = if matches!(p.peek(),Tok::Ident(n) if Some(n.as_str())==index_name.as_deref()) {
                p.word(index_name.as_deref().expect("matched selector"))?;
                ScalarCell::Dynamic
            } else {
                let pos=p.pos();
                let n=scalar_literal(p)?;
                if n<0 || n as u64>=len as u64 {
                    return Err(error(pos,"E_LAYOUT_BOUNDS","array index outside logical length"));
                }
                ScalarCell::Static(((n as u32)+1)*8)
            };
            p.expect(Tok::Comma,"',' after set index")?;
            target
        } else {
            let target=scalar_cell(p,len,index_name.as_deref())?;
            p.expect(Tok::Assign,"'=' in scalar cell write")?;
            target
        };
        if matches!(p.peek(), Tok::Ident(w) if w == &owner) {
            p.word(&owner)?;
            let source = scalar_cell(p, len, index_name.as_deref())?;
            if setter { p.expect(Tok::RParen,"')' after set value")?; }
            p.expect(Tok::Semi, "';' after array copy")?;
            // Both dynamic operands must refer to the single proven selector.
            // Keep the load inside its checked arm, including for self-copy.
            match (target, source) {
                (ScalarCell::Static(dst), ScalarCell::Static(src)) => body.push(write(dst, cell(src))),
                _ => {
                    body.push(dispatch_cell(len, |selected| {
                        write(target.offset(selected), cell(source.offset(selected)))
                    }));
                }
            }
            writes += 1;
            continue;
        }
        let replacement = scalar_literal(p)?;
        if setter { p.expect(Tok::RParen,"')' after set value")?; }
        p.expect(Tok::Semi, "';'")?;
        match target {
            ScalarCell::Static(offset) => body.push(write(offset,i64_const(replacement))),
            ScalarCell::Dynamic => body.push(scalar_dispatch(len,Some(replacement))),
        }
        writes += 1;
    }
    p.word("return")?;
    if matches!(p.peek(), Tok::Ident(w) if w == &owner) {
        p.word(&owner)?;
        // The exact local owner is required. Size reads its immutable
        // length header; get uses the same logical bounds and offsets as [].
        if p.eat(Tok::Dot) {
            let pos=p.pos();
            match p.ident()?.as_str() {
                "size" => body.push(TStmt::Return(Some(cell(0)))),
                "get" => {
                    p.expect(Tok::LParen,"'(' after get")?;
                    if matches!(p.peek(),Tok::Ident(n) if Some(n.as_str())==index_name.as_deref()) {
                        p.word(index_name.as_deref().expect("matched selector"))?;
                        body.push(scalar_dispatch(len,None));
                        body.push(TStmt::Unreachable);
                    } else {
                        let n=scalar_literal(p)?;
                        if n<0 || n as u64>=len as u64 {
                            return Err(error(pos,"E_LAYOUT_BOUNDS","array index outside logical length"));
                        }
                        body.push(TStmt::Return(Some(cell(((n as u32)+1)*8))));
                    }
                    p.expect(Tok::RParen,"')' after get index")?;
                }
                _ => return Err(unsupported(pos,"scalar Array member")),
            }
        } else {
            match scalar_cell(p,len,index_name.as_deref())? {
                ScalarCell::Static(offset) => body.push(TStmt::Return(Some(cell(offset)))),
                ScalarCell::Dynamic => {
                    body.push(scalar_dispatch(len,None));
                    // All admitted arms return; the fallback traps. Explicit
                    // unreachable satisfies the emitter's result typing.
                    body.push(TStmt::Unreachable);
                }
            }
        }
    } else {
        body.push(TStmt::Return(Some(i64_const(scalar_literal(p)?))));
    }
    p.expect(Tok::Semi, "';' after return")?;
    p.expect(Tok::RBrace, "'}' after main")?;
    if *p.peek() != Tok::Eof {
        return Err(unsupported(p.pos(), "additional source in bounded scalar Array profile"));
    }
    let mut funcs=Vec::new();
    if let Some((name,value))=selector {
        funcs.push(TFunc {name,params:vec![],ret:Type::Int,locals:vec![],
            body:vec![TStmt::Return(Some(i64_const(value)))]});
    }
    let main=funcs.len() as u32;
    funcs.push(TFunc {name:"main".into(),params:vec![],ret:Type::Int,locals,body});
    Ok(TProgram {
        funcs, generators: vec![], tasks: vec![], task_main: false, main, imports: vec![],
        data: vec![],
        heap: true, globals: vec![], state_records: Default::default(), actors: vec![],
        strings: false, guest_eh: false, raise_tag: false, catch_depth: false, arith_errors: None,
    })
}

// Closed two-function read-only loan profile. The only call site owns the
// entire literal allocation. No export, loan storage, recursion, mutation,
// forwarding, suspension, or returned pointer is admitted. The callee's
// dispatch length is derived from that single checked allocation, not a
// caller assertion. General borrowed-array ABI is intentionally unsupported.
fn borrowed_array_read_candidate(toks: &[Token]) -> bool {
    let w=|i:usize,s:&str| matches!(toks.get(i).map(|t| &t.tok),Some(Tok::Ident(n)) if n==s);
    w(0,"fnc") && toks.get(2).is_some_and(|t| t.tok==Tok::LParen)
        && w(3,"borrow") && w(4,"Array")
        && toks.get(5).is_some_and(|t| t.tok==Tok::Lt)
        && w(6,"int") && toks.get(7).is_some_and(|t| t.tok==Tok::Gt)
}
fn borrowed_array_read(p:&mut Parser<'_>)->Result<TProgram,Diagnostic> {
    fn name(p:&mut Parser<'_>)->Result<String,Diagnostic>{
        let pos=p.pos(); let n=p.ident()?;
        if n=="_" || n=="main" || crate::parser::is_reserved(&n)
            || crate::check::reserved_top_level_function_name(&n) {
            return Err(error(pos,"E_RESERVED","invalid closed loan binding"));
        }
        Ok(n)
    }
    p.word("fnc")?; let helper=name(p)?;
    p.expect(Tok::LParen,"'('")?;p.word("borrow")?;p.word("Array")?;
    p.expect(Tok::Lt,"'<'")?;p.word("int")?;p.expect(Tok::Gt,"'>'")?;
    let loan=name(p)?;p.expect(Tok::Comma,"','")?;p.word("int")?;let index=name(p)?;
    if helper==loan || helper==index || loan==index {
        return Err(error(p.pos(),"E_DUPLICATE","loan, helper and index bindings must differ"));
    }
    p.expect(Tok::RParen,"')'")?;if !p.eat(Tok::Colon){p.expect(Tok::Arrow,"return type")?;}
    p.word("int")?;p.expect(Tok::LBrace,"'{'")?;p.word("return")?;p.word(&loan)?;
    if p.eat(Tok::Dot){p.word("get")?;p.expect(Tok::LParen,"'('")?;p.word(&index)?;p.expect(Tok::RParen,"')'")?;}
    else {p.expect(Tok::LBracket,"'['")?;p.word(&index)?;p.expect(Tok::RBracket,"']'")?;}
    p.expect(Tok::Semi,"';'")?;p.expect(Tok::RBrace,"'}'")?;
    p.word("pub")?;p.word("fnc")?;p.word("main")?;
    p.expect(Tok::LParen,"'('")?;p.expect(Tok::RParen,"')'")?;
    if !p.eat(Tok::Colon){p.expect(Tok::Arrow,"return type")?;}
    p.word("int")?;p.expect(Tok::LBrace,"'{'")?;
    p.word("val")?;p.word("Array")?;p.expect(Tok::Lt,"'<'")?;p.word("int")?;
    p.expect(Tok::Gt,"'>'")?;let owner=name(p)?;
    if owner==helper {return Err(error(p.pos(),"E_DUPLICATE","owner shadows helper"));}
    p.expect(Tok::Assign,"'='")?;p.expect(Tok::LBracket,"'['")?;
    let mut values=Vec::new();
    if !p.eat(Tok::RBracket){
        loop{
            if values.len()>=MAX_SCALAR_CELLS {return Err(error(p.pos(),"E_SOURCE_LIMIT","scalar Array exceeds 32 cells"));}
            values.push(scalar_literal(p)?);
            if p.eat(Tok::RBracket){break;}
            p.expect(Tok::Comma,"','")?;if p.eat(Tok::RBracket){break;}
        }
    }
    p.expect(Tok::Semi,"';'")?;p.word("return")?;p.word(&helper)?;
    p.expect(Tok::LParen,"'('")?;p.word("rt")?;p.word("borrow")?;p.word(&owner)?;
    p.expect(Tok::Comma,"','")?;let arg=scalar_literal(p)?;
    p.expect(Tok::RParen,"')'")?;p.expect(Tok::Semi,"';'")?;
    p.expect(Tok::RBrace,"'}'")?;
    if *p.peek()!=Tok::Eof {return Err(unsupported(p.pos(),"additional source in closed loan profile"));}
    let len=values.len();
    let mut caller=vec![TStmt::Set(0,TE{e:TExpr::CollectionAlloc(((len+1)*8) as u32),ty:Type::Array(0)}),write(0,i64_const(len as i64))];
    for (i,v) in values.into_iter().enumerate(){caller.push(write(((i+1)*8) as u32,i64_const(v)));}
    caller.push(TStmt::Return(Some(TE{e:TExpr::Call(0,vec![loc(),i64_const(arg)]),ty:Type::Int})));
    // Params occupy slots 0 and 1.
    let callee=vec![scalar_dispatch(len,None),TStmt::Unreachable];
    Ok(TProgram{
        funcs:vec![
            TFunc{name:helper,params:vec![Type::Array(0),Type::Int],ret:Type::Int,locals:vec![],body:callee},
            TFunc{name:"main".into(),params:vec![],ret:Type::Int,locals:vec![Type::Array(0)],body:caller}
        ],main:1,generators:vec![],tasks:vec![],task_main:false,imports:vec![],
        data:vec![],heap:true,globals:vec![], state_records: Default::default(),actors:vec![],
        strings:false,guest_eh:false,raise_tag:false,catch_depth:false, arith_errors:None,
    })
}

// Closed fresh-owner return: no arguments, aliases, forwarding or escaping
// array result beyond main's local binding. Allocation remains the existing
// guest heap profile; this does not establish prompt reclamation or general
// move checking. The only transfer is the final return of the fresh owner.
fn owned_array_return_candidate(toks:&[Token])->bool{
    let w=|i:usize,s:&str|matches!(toks.get(i).map(|t|&t.tok),Some(Tok::Ident(n)) if n==s);
    let t=|i:usize,x:Tok|toks.get(i).is_some_and(|v|v.tok==x);
    w(0,"fnc") && t(2,Tok::LParen) && t(3,Tok::RParen)
        && (t(4,Tok::Colon)||t(4,Tok::Arrow)) && w(5,"Array")
        && t(6,Tok::Lt)&&w(7,"int")&&t(8,Tok::Gt)
}
fn owned_array_return(p:&mut Parser<'_>)->Result<TProgram,Diagnostic>{
    fn name(p:&mut Parser<'_>)->Result<String,Diagnostic>{
        let pos=p.pos();let n=p.ident()?;
        if n=="_"||n=="main"||crate::parser::is_reserved(&n)
            ||crate::check::reserved_top_level_function_name(&n){
            return Err(error(pos,"E_RESERVED","invalid closed owner binding"));
        }
        Ok(n)
    }
    fn array_type(p:&mut Parser<'_>)->Result<(),Diagnostic>{
        p.word("Array")?;p.expect(Tok::Lt,"'<'")?;p.word("int")?;p.expect(Tok::Gt,"'>'")
    }
    p.word("fnc")?;let helper=name(p)?;
    p.expect(Tok::LParen,"'('")?;p.expect(Tok::RParen,"')'")?;
    if !p.eat(Tok::Colon){p.expect(Tok::Arrow,"return type")?;}
    array_type(p)?;p.expect(Tok::LBrace,"'{'")?;
    p.word("val")?;array_type(p)?;let owner=name(p)?;
    if owner==helper{return Err(error(p.pos(),"E_DUPLICATE","owner shadows helper"));}
    p.expect(Tok::Assign,"'='")?;p.expect(Tok::LBracket,"'['")?;
    let mut values=Vec::new();
    if !p.eat(Tok::RBracket){
        loop{
            if values.len()>=MAX_SCALAR_CELLS{return Err(error(p.pos(),"E_SOURCE_LIMIT","scalar Array exceeds 32 cells"));}
            values.push(scalar_literal(p)?);
            if p.eat(Tok::RBracket){break;}
            p.expect(Tok::Comma,"','")?;if p.eat(Tok::RBracket){break;}
        }
    }
    p.expect(Tok::Semi,"';'")?;p.word("return")?;
    p.word("rt")?;p.word("take")?;p.word(&owner)?;
    p.expect(Tok::Semi,"';'")?;p.expect(Tok::RBrace,"'}'")?;
    let len=values.len();
    let mut callee=vec![TStmt::Set(0,TE{e:TExpr::CollectionAlloc(((len+1)*8) as u32),ty:Type::Array(0)}),write(0,i64_const(len as i64))];
    for(i,v)in values.into_iter().enumerate(){callee.push(write(((i+1)*8)as u32,i64_const(v)));}
    callee.push(TStmt::Return(Some(loc())));
    p.word("pub")?;p.word("fnc")?;p.word("main")?;
    p.expect(Tok::LParen,"'('")?;p.expect(Tok::RParen,"')'")?;
    if !p.eat(Tok::Colon){p.expect(Tok::Arrow,"return type")?;}
    p.word("int")?;p.expect(Tok::LBrace,"'{'")?;
    p.word("val")?;array_type(p)?;let received=name(p)?;
    if received==helper{return Err(error(p.pos(),"E_DUPLICATE","receiver shadows helper"));}
    p.expect(Tok::Assign,"'='")?;p.word(&helper)?;
    p.expect(Tok::LParen,"'('")?;p.expect(Tok::RParen,"')'")?;p.expect(Tok::Semi,"';'")?;
    let mut caller=vec![TStmt::Set(0,TE{e:TExpr::Call(0,vec![]),ty:Type::Array(0)})];
    let mut writes=0;
    while !matches!(p.peek(),Tok::Ident(n) if n=="return"){
        if writes==MAX_SCALAR_WRITES{return Err(error(p.pos(),"E_SOURCE_LIMIT","scalar Array exceeds 128 writes"));}
        p.word(&received)?;
        let offset=scalar_cell_offset(p,len)?;
        p.expect(Tok::Assign,"'='")?;let value=scalar_literal(p)?;
        p.expect(Tok::Semi,"';'")?;caller.push(write(offset,i64_const(value)));writes+=1;
    }
    p.word("return")?;p.word(&received)?;
    let offset=if p.eat(Tok::Dot){p.word("size")?;0}else{scalar_cell_offset(p,len)?};
    caller.push(TStmt::Return(Some(cell(offset))));
    p.expect(Tok::Semi,"';'")?;p.expect(Tok::RBrace,"'}'")?;
    if *p.peek()!=Tok::Eof{return Err(unsupported(p.pos(),"additional source in closed owner return"));}
    Ok(TProgram{
        funcs:vec![
            TFunc{name:helper,params:vec![],ret:Type::Array(0),locals:vec![Type::Array(0)],body:callee},
            TFunc{name:"main".into(),params:vec![],ret:Type::Int,locals:vec![Type::Array(0)],body:caller}
        ],main:1,generators:vec![],tasks:vec![],task_main:false,imports:vec![],data:vec![],
        heap:true,globals:vec![], state_records: Default::default(),actors:vec![],strings:false,guest_eh:false,raise_tag:false,catch_depth:false, arith_errors:None,
    })
}

/// If the source requests the strictly supported fixed-scalar struct+Array
/// profile, build and return its checked, typed program. All other sources
/// remain on the existing production parser and reject unsupported syntax.
pub fn try_lower(toks: &[Token]) -> Result<Option<TProgram>, Diagnostic> {
    if owned_array_return_candidate(toks) { return owned_array_return(&mut Parser::new(toks)).map(Some); }
    if borrowed_array_read_candidate(toks) { return borrowed_array_read(&mut Parser::new(toks)).map(Some); }
    if scalar_array_candidate(toks) {
        return build_scalar_array(&mut Parser::new(toks)).map(Some);
    }
    let has_struct = toks.windows(2).any(|pair|
        matches!((&pair[0].tok, &pair[1].tok),
            (Tok::Ident(a), Tok::Ident(b)) if a == "define" && b == "struct"));
    let has_array = toks.windows(2).any(|pair|
        matches!((&pair[0].tok, &pair[1].tok),
            (Tok::Ident(a), Tok::Lt) if a == "Array"));
    if !has_struct || !has_array { return Ok(None); }
    build(&mut Parser::new(toks)).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    const PROGRAM: &str = r#"
define struct Particle {
    x: int;
    y: int;
    velocity: int;
}
fnc main() -> int {
    val particles: Array<Particle, layout=soa> = [
        Particle(x=10, y=20, velocity=1),
        Particle(x=30, y=40, velocity=2)
    ];
    particles[0].x += 5;
    return particles.columns.x[0];
}
"#;

    fn compiler(src: &str) -> Result<Vec<u8>, Diagnostic> { crate::compile(src) }

    #[test]
    fn lowers_real_scalar_columns_to_existing_guest_wasm_emitter() {
        let wasm = compiler(PROGRAM).unwrap();
        assert_eq!(&wasm[..4], b"\0asm");
        assert!(wasm.len() > 40);
        let typed = try_lower(&crate::lexer::lex(PROGRAM).unwrap()).unwrap().unwrap();
        let TStmt::CollectionStore { offset: ox0, .. } = &typed.funcs[0].body[1] else { panic!("missing first field store") };
        let TStmt::CollectionStore { offset: oy0, .. } = &typed.funcs[0].body[2] else { panic!("missing second field store") };
        let TStmt::CollectionStore { offset: ox1, .. } = &typed.funcs[0].body[4] else { panic!("missing second-row field store") };
        assert_eq!((*ox0, *ox1, *oy0), (0, 8, 16)); // true column-major physical addresses
    }

    #[test]
    fn canonical_named_order_compiles_to_byte_identical_wasm() {
        let a = compiler(PROGRAM).unwrap();
        let b = compiler(&PROGRAM.replace("Array<Particle, layout=soa>",
            "Array<layout=soa, T=Particle>")).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn seeded_bundle_scope_and_initialization_are_checked() {
        let source = PROGRAM.replace("fnc main()", "type Base = <T=Particle,size=5,layout=soa>;\nfnc main()")
            .replace("Array<Particle, layout=soa>", "Array<infer X from Base>")
            .replace("    ];", "    ] with <size=infer>;");
        assert_eq!(compiler(&source).unwrap(), compiler(PROGRAM).unwrap());
        for replacement in ["infer Base from Base", "infer Particle from Base", "infer particles from Base",
            "infer bool from Base", "infer Option from Base", "infer Atomic from Base"] {
            assert_eq!(compiler(&source.replace("infer X from Base", replacement)).unwrap_err().code,
                if matches!(replacement, "infer Base from Base" | "infer Particle from Base" | "infer particles from Base") {
                    "E_GENERIC_DUP"
                } else { "E_GENERIC_NAME" });
        }
        assert_eq!(compiler(&source.replace(" with <size=infer>", "")).unwrap_err().code, "E_ARRAY_SIZE_MISMATCH");
        assert_eq!(compiler(&source.replace("size=infer", "size=2")).unwrap(), compiler(PROGRAM).unwrap());
        assert!(compiler(&source.replace("Particle(x=10, y=20, velocity=1)", "make {x=X.size,y=20,velocity=1}")).is_err());
    }

    #[test]
    fn seeded_aosoa_uses_canonical_parser_and_logical_size() {
        let source = PROGRAM.replace("fnc main()", "type Base = <T=Particle,size=5,layout=aosoa(2)>;\nfnc main()")
            .replace("Array<Particle, layout=soa>", "Array<infer X from Base>")
            .replace("    ];", "    ] with <size=infer>;");
        assert_eq!(compiler(&source).unwrap(), compiler(&PROGRAM.replace("layout=soa", "layout=aosoa(2)")).unwrap());
        for lanes in ["1", "4", "1024"] {
            assert!(compiler(&source.replace("aosoa(2)", &format!("aosoa({lanes})"))).is_ok());
        }
        for lanes in ["0", "3", "1025", "n", "-1"] {
            assert_eq!(compiler(&source.replace("aosoa(2)", &format!("aosoa({lanes})"))).unwrap_err().code, "E_LAYOUT_SIZE");
        }
        assert_eq!(compiler(&source.replace("columns.x[0]", "columns.x[2]")).unwrap_err().code, "E_LAYOUT_BOUNDS");
        assert_eq!(compiler(&source.replace(" with <size=infer>", "")).unwrap_err().code, "E_ARRAY_SIZE_MISMATCH");
    }

    #[test]
    fn contextual_make_uses_resolved_owner_and_preserves_layout() {
        let contextual = PROGRAM.replace("Particle(x=10, y=20, velocity=1)", "make {x=10, y=20, velocity=1}")
            .replace("Particle(x=30, y=40, velocity=2)", "make {velocity=2, x=30, y=40}");
        assert_eq!(compiler(&contextual).unwrap(), compiler(PROGRAM).unwrap());
        let typed = contextual.replace("make {", "make Particle {");
        assert_eq!(compiler(&typed).unwrap(), compiler(PROGRAM).unwrap());
        let fixed = contextual.replace("    ];", "    ] with <size=2>;");
        assert_eq!(compiler(&fixed).unwrap(), compiler(PROGRAM).unwrap());
        for invalid in [
            contextual.replace("make {", "new {"),
            contextual.replacen("make {", "new {", 1),
        ] {
            assert_eq!(compiler(&invalid).unwrap_err().code, "E_CONSTRUCTION_CATEGORY");
        }
        for invalid in [
            contextual.replace("make {x=10, y=20, velocity=1}", "make {x=10,x=20,velocity=1}"),
            contextual.replace("make {x=10, y=20, velocity=1}", "make {x=10,y=20}"),
            contextual.replace("make {x=10, y=20, velocity=1}", "make {x=10,y=20,unknown=1}"),
            contextual.replace("make {x=10, y=20, velocity=1}", "make Wrong {x=10,y=20,velocity=1}"),
            contextual.replace("make {x=10, y=20, velocity=1}", "make {x:10,y=20,velocity=1}"),
        ] {
            assert!(compiler(&invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn explicit_literal_size_matches_initialization_before_wasm_emission() {
        let original = compiler(PROGRAM).unwrap();
        let with_size = |clause: &str| PROGRAM.replace("    ];", &format!("    ] {clause};"));
        assert_eq!(compiler(&with_size("with <size=2>")).unwrap(), original);
        for size in [0, 1, 3, 1024] {
            assert_eq!(compiler(&with_size(&format!("with <size={size}>"))).unwrap_err().code,
                "E_ARRAY_SIZE_MISMATCH");
        }
        for size in [-1, 1025] {
            assert_eq!(compiler(&with_size(&format!("with <size={size}>"))).unwrap_err().code,
                "E_LAYOUT_SIZE");
        }
        for invalid in ["with <size=infer>", "with <size=2,size=2>", "with <size:2>", "with <unknown=2>"] {
            assert!(compiler(&with_size(invalid)).is_err(), "{invalid}");
        }
        // The spelling before atto-spec 2027-01-01-type-argument-clause.
        let old = compiler(&with_size("with {size=2}")).unwrap_err();
        assert!(old.message.contains("with <size=2>"), "{}", old.message);
    }

    #[test]
    fn rejection_is_fail_closed_and_emits_no_bytes() {
        for (replacement, code) in [
            ("Array<Particle, layout=wat>", "E_LAYOUT_VALUE"),
            ("Array<Particle, layout=aosoa(0)>", "E_LAYOUT_SIZE"),
            ("Array<Particle, layout=aosoa(n)>", "E_LAYOUT_SIZE"),
            ("Array<Particle, layout=soa, layout=aos>", "E_GENERIC_DUP"),
            ("Array<layout=soa, Particle>", "E_GENERIC_ORDER"),
            ("Array<Particle, layout=soa, nope=1>", "E_GENERIC_NAME"),
            ("Array<Wrong, layout=soa>", "E_UNKNOWN_TYPE"),
        ] {
            let bad = PROGRAM.replace("Array<Particle, layout=soa>", replacement);
            assert_eq!(compiler(&bad).unwrap_err().code, code, "{replacement}");
        }
        assert_eq!(compiler(&PROGRAM.replace("particles[0].x += 5", "particles[2].x += 5"))
            .unwrap_err().code, "E_LAYOUT_BOUNDS");
        assert_eq!(compiler(&PROGRAM.replace("return particles.columns.x[0]", "return particles.columns.x[2]"))
            .unwrap_err().code, "E_LAYOUT_BOUNDS");
        assert_eq!(compiler(&PROGRAM.replace("velocity: int;", "velocity: string;"))
            .unwrap_err().code, "E_UNSUPPORTED");
    }

    #[test]
    fn accepts_aosoa_tail_and_aos_using_same_typed_address_plan() {
        for layout in ["aos", "aosoa(16)"] {
            let wasm = compiler(&PROGRAM.replace("layout=soa", &format!("layout={layout}"))).unwrap();
            assert_eq!(&wasm[..4], b"\0asm");
        }
    }

    #[test]
    fn default_aos_has_same_specialization_as_explicit_aos() {
        let explicit = PROGRAM.replace("layout=soa", "layout=aos");
        let implicit = PROGRAM.replace("Array<Particle, layout=soa>", "Array<Particle>");
        assert_eq!(compiler(&explicit).unwrap(), compiler(&implicit).unwrap());
    }

    #[test]
    fn struct_brace_and_equals_initializers_have_equal_guest_meaning() {
        let braces = PROGRAM.replace("Particle(x=10, y=20, velocity=1)",
            "Particle{x: 10, y: 20, velocity: 1}")
            .replace("Particle(x=30, y=40, velocity=2)",
            "Particle{velocity: 2, x: 30, y: 40}");
        assert_eq!(compiler(PROGRAM).unwrap(), compiler(&braces).unwrap());
    }

    #[test]
    fn contextual_make_rows_compile_to_identical_wasm_for_each_layout() {
        let baseline = include_str!("../tests/fixtures/pass/collection-layout-aosoa-tail-5.atto");
        let parentheses = baseline.replace("Particle(", "make (");
        let braces = parentheses.replace("make (", "make {")
            .replace("velocity=100)", "velocity=100}")
            .replace("velocity=200)", "velocity=200}")
            .replace("velocity=300)", "velocity=300}")
            .replace("velocity=400)", "velocity=400}")
            .replace("velocity=500)", "velocity=500}");
        for layout in ["aos", "soa", "aosoa(4)", "aosoa(1)", "aosoa(8)"] {
            let expected = compiler(&baseline.replace("aosoa(4)", layout)).unwrap();
            assert_eq!(expected, compiler(&parentheses.replace("aosoa(4)", layout)).unwrap());
            assert_eq!(expected, compiler(&braces.replace("aosoa(4)", layout)).unwrap());
        }
        assert_eq!(compiler(baseline).unwrap(),
            compiler(&baseline.replace("Particle(x=5, y=50, velocity=500)",
                "make {velocity=500, x=5, y=50}")).unwrap());
    }

    #[test]
    fn contextual_make_rejects_invalid_fields_and_unverified_allocation() {
        for (row, code) in [
            ("make (x=10, x=20, velocity=1)", "E_STRUCT_FIELD"),
            ("make {x=10, unknown=20, velocity=1}", "E_STRUCT_FIELD"),
            ("make {x=10, y=20}", "E_STRUCT_FIELD"),
            ("make (x=10, y=20, velocity=1+2)", "E_LAYOUT_SYNTAX"),
            ("make Other(x=10, y=20, velocity=1)", "E_LAYOUT_SYNTAX"),
            ("new (x=10, y=20, velocity=1)", "E_CONSTRUCTION_CATEGORY"),
            ("new {x=10, y=20, velocity=1}", "E_CONSTRUCTION_CATEGORY"),
            ("make {x=10, y=20, velocity=9223372036854775808}", "E_INTEGER_RANGE"),
        ] {
            assert_eq!(compiler(&PROGRAM.replace("Particle(x=10, y=20, velocity=1)", row))
                .unwrap_err().code, code, "{row}");
        }
        assert_eq!(compiler(&PROGRAM.replace("Particle(", "make (")
            .replace("Array<Particle,", "Array<Other,")).unwrap_err().code, "E_UNKNOWN_TYPE");
        assert_eq!(compiler(&PROGRAM.replace("Particle(", "make (")
            .replace("layout=soa", "layout=aosoa(0)")).unwrap_err().code, "E_LAYOUT_SIZE");
        assert_eq!(compiler(&PROGRAM.replace("Particle(", "make (")
            .replace("columns.x[0]", "columns.x[2]")).unwrap_err().code, "E_LAYOUT_BOUNDS");
    }

    #[test]
    fn contextual_make_malformed_delimiter_fails_at_both_admission_layers() {
        let malformed = PROGRAM.replace("Particle(x=10, y=20, velocity=1)",
            "make {x=10, y=20, velocity=1)");
        // The whole-source preflight sees the unmatched brace before layout
        // admission; preserve that diagnostic rather than relaxing rejection.
        let diagnostic = compiler(&malformed).unwrap_err();
        assert_eq!(diagnostic.code, "E_EOF");
        assert!(diagnostic.pos.line > 0 && diagnostic.pos.col > 0);
        // When tested directly, the local layout parser independently rejects
        // the wrong closing delimiter before it can produce a typed program.
        let tokens = crate::lexer::lex(&malformed).unwrap();
        match try_lower(&tokens) {
            Err(e) => {
                assert_eq!(e.code, "E_LAYOUT_SYNTAX");
                assert!(e.pos.line > 0 && e.pos.col > 0);
            }
            Ok(_) => panic!("malformed contextual row reached layout lowering"),
        }
    }

    #[test]
    fn duplicate_or_unknown_struct_fields_are_compile_failures() {
        for change in [
            "Particle(x=10, x=20, velocity=1)",
            "Particle(x=10, unknown=20, velocity=1)",
            "Particle(x=10, y=20)",
        ] {
            assert_eq!(compiler(&PROGRAM.replace("Particle(x=10, y=20, velocity=1)", change))
                .unwrap_err().code, "E_STRUCT_FIELD");
        }
    }

    #[test]
    fn rejects_nested_expressions_or_unverified_borrow_paths() {
        // This grammar takes constants only. Field expressions belong to
        // layout_array_lower, which the full compiler tries next.
        let computed = PROGRAM.replace("Particle(x=10", "Particle(x=1+9");
        assert!(try_lower(&crate::lexer::lex(&computed).unwrap()).is_err());
        compiler(&computed).expect("field expressions are lowered outside this grammar");
        let bad = PROGRAM.replace("particles[0].x += 5;", "let unsafe_alias = particles.columns.x;");
        assert!(compiler(&bad).is_err());
    }
}
