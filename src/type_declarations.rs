//! Fail-closed, parse-only admission for type declarations.
//! This validates headers and local alias contracts. It intentionally does NOT
//! lower tagged unions, interfaces or traits to executable WebAssembly.
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{lex, Tok, Token};
use crate::parser::{is_reserved, MAX_FUNCS};
use std::collections::{BTreeMap, BTreeSet};

type R<T> = Result<T, Diagnostic>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypeDeclarationKind { Declare, Define }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TypeExpression {
    Name(String),
    Union(Vec<String>),
    Interface(String),
    Trait(String),
    // Transparent structural aliases, not nominal objects or layouts.
    Record(Vec<(String, String)>),
    Tuple(Vec<String>),
    Map(String, String),
}

#[derive(Clone, Debug)]
pub struct TypeDeclaration {
    pub name: String,
    pub kind: TypeDeclarationKind,
    pub expression: TypeExpression,
    pub pos: Pos,
}

struct Cursor<'a> { toks: &'a [Token], i: usize }
impl Cursor<'_> {
    fn tok(&self) -> &Tok { &self.toks[self.i.min(self.toks.len() - 1)].tok }
    fn pos(&self) -> Pos { self.toks[self.i.min(self.toks.len() - 1)].pos }
    fn word(&self) -> Option<&str> {
        match self.tok() { Tok::Ident(s) => Some(s), _ => None }
    }
    fn next(&mut self) { if self.i + 1 < self.toks.len() { self.i += 1; } }
    fn take(&mut self, tok: &Tok) -> bool {
        if self.tok() == tok { self.next(); true } else { false }
    }
    fn take_word(&mut self, word: &str) -> bool {
        if self.word() == Some(word) { self.next(); true } else { false }
    }
    fn err(&self, code: &'static str, message: impl Into<String>) -> Diagnostic {
        Diagnostic::new(self.pos(), code, message)
    }
    fn expect(&mut self, tok: &Tok, label: &str) -> R<()> {
        if self.take(tok) { Ok(()) } else { Err(self.err("E_SYNTAX", label)) }
    }
    fn expect_word(&mut self, word: &str) -> R<()> {
        if self.take_word(word) { Ok(()) }
        else { Err(self.err("E_SYNTAX", format!("expected '{word}'"))) }
    }
    fn name(&mut self, defining: bool) -> R<String> {
        let n = match self.tok() {
            Tok::Ident(s) => s.clone(),
            _ => return Err(self.err("E_SYNTAX", "expected a type identifier")),
        };
        if defining && (is_reserved(&n) ||
            matches!(n.as_str(), "declare" | "define" | "bool" | "boolean" | "int" |
                "float" | "f64" | "string" | "String" | "void" | "interface" | "trait")) {
            return Err(self.err("E_SYNTAX", format!("invalid type declaration name '{n}'")));
        }
        if !defining && (is_reserved(&n) &&
            !matches!(n.as_str(), "bool" | "boolean" | "int" | "float" | "f64" |
                "string" | "String" | "void")) {
            return Err(self.err("E_SYNTAX", format!("invalid type reference '{n}'")));
        }
        self.next();
        Ok(n)
    }
    fn record(&mut self) -> R<TypeExpression> {
        self.expect(&Tok::LBrace, "expected '{' after record alias name")?;
        let mut fields = BTreeMap::new();
        while !self.take(&Tok::RBrace) {
            if fields.len() >= 128 { return Err(self.err("E_SOURCE_LIMIT", "too many record fields")); }
            let ty = self.name(false)?;
            let field = self.name(true)?;
            self.expect(&Tok::Semi, "expected ';' after record field")?;
            if fields.insert(field, ty).is_some() {
                return Err(self.err("E_DUPLICATE", "duplicate record field"));
            }
        }
        Ok(TypeExpression::Record(fields.into_iter().collect()))
    }
    fn tuple(&mut self) -> R<TypeExpression> {
        self.expect(&Tok::LParen, "expected '(' after tuple alias name")?;
        let mut items = Vec::new();
        if self.take(&Tok::RParen) { return Ok(TypeExpression::Tuple(items)); }
        loop {
            if items.len() >= 128 { return Err(self.err("E_SOURCE_LIMIT", "too many tuple elements")); }
            items.push(self.name(false)?);
            if self.take(&Tok::RParen) { break; }
            self.expect(&Tok::Comma, "expected ',' or ')' in tuple type")?;
            // Permit a trailing comma in this explicitly typed declaration context.
            if self.take(&Tok::RParen) { break; }
        }
        Ok(TypeExpression::Tuple(items))
    }
    fn map(&mut self) -> R<TypeExpression> {
        self.expect(&Tok::Lt, "expected '<' for Map key/value types")?;
        let key = self.name(false)?;
        self.expect(&Tok::Comma, "expected ',' between Map key/value types")?;
        let value = self.name(false)?;
        self.expect(&Tok::Gt, "expected '>' after exactly two Map types")?;
        Ok(TypeExpression::Map(key, value))
    }
    fn expression(&mut self, kind: TypeDeclarationKind) -> R<TypeExpression> {
        // Keep the historical define-type separator and existing union grammar.
        // Map specialization is admitted only as a complete simple alias.
        if self.word() == Some("Map") &&
            matches!(self.toks.get(self.i + 1).map(|t| &t.tok), Some(Tok::Lt)) {
            self.next();
            return self.map();
        }
        let first = match self.word() {
            Some("interface") | Some("trait") => {
                if kind != TypeDeclarationKind::Define {
                    return Err(self.err("E_SYNTAX",
                        "inline nominal bodies require 'define type ... as'"));
                }
                let is_trait = self.take_word("trait");
                if !is_trait { self.expect_word("interface")?; }
                let nominal = self.name(true)?;
                self.expect(&Tok::LBrace, "expected '{' after inline nominal name")?;
                if !self.take(&Tok::RBrace) {
                    return Err(self.err("E_UNSUPPORTED",
                        "nonempty inline interface/trait bodies need verified member parsing"));
                }
                if is_trait { TypeExpression::Trait(nominal) }
                else { TypeExpression::Interface(nominal) }
            }
            _ => TypeExpression::Name(self.name(false)?),
        };
        if !self.take(&Tok::Pipe) { return Ok(first); }
        let mut arms = match first {
            TypeExpression::Name(n) => vec![n],
            _ => return Err(self.err("E_UNSUPPORTED",
                "union of inline nominal bodies is not supported by this preflight")),
        };
        loop {
            let n = self.name(false)?;
            if arms.contains(&n) {
                return Err(self.err("E_DUPLICATE",
                    format!("duplicate union member '{n}'")));
            }
            arms.push(n);
            if !self.take(&Tok::Pipe) { break; }
        }
        Ok(TypeExpression::Union(arms))
    }
}

fn normalized(e: &TypeExpression) -> String {
    match e {
        TypeExpression::Name(n) | TypeExpression::Interface(n) |
            TypeExpression::Trait(n) => format!("name:{n}"),
        TypeExpression::Union(items) => {
            let mut sorted = items.clone();
            sorted.sort();
            format!("union:{}", sorted.join("|"))
        }
        TypeExpression::Record(fields) => format!("record:{fields:?}"),
        TypeExpression::Tuple(items) => format!("tuple:{items:?}"),
        TypeExpression::Map(k, v) => format!("map:{k:?}:{v:?}"),
    }
}

fn verify(headers: &[TypeDeclaration]) -> R<()> {
    let mut slots: BTreeMap<&str, (Option<&TypeDeclaration>, Option<&TypeDeclaration>)> =
        BTreeMap::new();
    let mut nominals = BTreeMap::<&str, (&str, &'static str)>::new();
    for h in headers {
        let slot = slots.entry(&h.name).or_default();
        let selected = match h.kind {
            TypeDeclarationKind::Declare => &mut slot.0,
            TypeDeclarationKind::Define => &mut slot.1,
        };
        if selected.is_some() {
            return Err(Diagnostic::new(h.pos, "E_DUPLICATE",
                format!("duplicate {:?} type '{}'", h.kind, h.name)));
        }
        *selected = Some(h);
        let (nominal, kind) = match &h.expression {
            TypeExpression::Interface(n) => (n.as_str(), "interface"),
            TypeExpression::Trait(n) => (n.as_str(), "trait"),
            _ => continue,
        };
        if let Some((prev, _)) = nominals.insert(nominal, (&h.name, kind)) {
            return Err(Diagnostic::new(h.pos, "E_DUPLICATE",
                format!("nominal type '{nominal}' is already defined by '{prev}'")));
        }
    }
    for (name, (decl, def)) in &slots {
        if let (Some(d), Some(f)) = (decl, def) {
            if normalized(&d.expression) != normalized(&f.expression) {
                return Err(Diagnostic::new(f.pos, "E_SIGNATURE",
                    format!("definition of '{name}' does not match its declaration")));
            }
        }
    }
    for (nominal, (owner, _)) in &nominals {
        if *nominal != *owner && slots.contains_key(nominal) {
            return Err(Diagnostic::new(Pos::default(), "E_DUPLICATE",
                format!("inline nominal '{nominal}' conflicts with a type alias")));
        }
    }
    // Check all local alias dependencies, including references inside unions.
    // Nominal definitions terminate the graph; unknown imported/forward names
    // are intentionally left unresolved for the later linker.
    let mut aliases: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (name, (decl, def)) in &slots {
        let expr = def.or(*decl).expect("type group has a declaration");
        let edges = match &expr.expression {
            TypeExpression::Name(n) => vec![n.as_str()],
            TypeExpression::Union(items) => items.iter().map(String::as_str).collect(),
            TypeExpression::Interface(_) | TypeExpression::Trait(_) => Vec::new(),
            TypeExpression::Record(fields) => fields.iter().map(|(_, ty)| ty.as_str()).collect(),
            TypeExpression::Tuple(items) => items.iter().map(String::as_str).collect(),
            TypeExpression::Map(k, v) => vec![k.as_str(), v.as_str()],
        };
        aliases.insert(name, edges);
    }
    // Iterative DFS avoids recursion and remains bounded by MAX_FUNCS and
    // the lexer token budget, even with adversarial deep alias chains.
    for root in aliases.keys() {
        let mut visited = BTreeSet::new();
        let mut pending = vec![*root];
        while let Some(at) = pending.pop() {
            if !visited.insert(at) { continue; }
            if let Some(edges) = aliases.get(at) {
                for next in edges {
                    if next == root {
                        return Err(Diagnostic::new(Pos::default(), "E_TYPE_CYCLE",
                            format!("cyclic type alias involving '{root}'")));
                    }
                    if aliases.contains_key(next) {
                        pending.push(next);
                    }
                }
            }
        }
    }
    Ok(())
}

/// Detect a file-scope type declaration without being fooled by braced bodies.
pub fn contains_type_declaration(toks: &[Token]) -> bool {
    // Restrict newly admitted contextual kinds to the leading file-only
    // preflight. Do not intercept contextual words in ordinary expressions,
    // member access, comments, strings or end-delimited callable bodies.
    if matches!(toks.first().map(|t| &t.tok), Some(Tok::Ident(w)) if w == "define") {
        // The existing executable Record profile uses "define record R as ... end"
        // and is handled by shape_lower, later in the ordinary compile pipeline.
        // Do not divert that profile into the new type-only preflight.
        match (toks.get(1).map(|t| &t.tok), toks.get(3).map(|t| &t.tok)) {
            (Some(Tok::Ident(kind)), Some(Tok::LBrace)) if kind == "record" => return true,
            (Some(Tok::Ident(kind)), _) if matches!(kind.as_str(), "tuple" | "map") => return true,
            _ => {}
        }
    }
    let mut braces = 0usize;
    for (i, token) in toks.iter().enumerate() {
        match &token.tok {
            Tok::LBrace => braces = braces.saturating_add(1),
            Tok::RBrace => braces = braces.saturating_sub(1),
            Tok::Ident(s) if braces == 0 && (s == "define" || s == "declare") => {
                if matches!(toks.get(i + 1).map(|t| &t.tok),
                    Some(Tok::Ident(next)) if next == "type") {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// Type-only source preflight. Valid syntax is NOT proof of runtime support.
pub fn parse_source(source: &str) -> R<Vec<TypeDeclaration>> {
    if source.len() > crate::SOURCE_CAP {
        return Err(Diagnostic::new(Pos::default(), "E_SOURCE_LIMIT",
            "type declaration source exceeds compiler source limit"));
    }
    let toks = lex(source)?;
    parse_tokens(&toks)
}

pub fn parse_tokens(toks: &[Token]) -> R<Vec<TypeDeclaration>> {
    if toks.is_empty() {
        return Err(Diagnostic::new(Pos::default(), "E_EOF", "empty token stream"));
    }
    // Cursor::next deliberately stops at the last token. A caller-supplied
    // stream without a unique terminal EOF must not cause a stalled parser
    // or conceal trailing tokens after an early EOF.
    if toks.last().map(|t| &t.tok) != Some(&Tok::Eof)
        || toks[..toks.len() - 1].iter().any(|t| t.tok == Tok::Eof) {
        return Err(Diagnostic::new(Pos::default(), "E_EOF", "expected exactly one final EOF token"));
    }
    let mut c = Cursor { toks, i: 0 };
    let mut headers = Vec::new();
    while *c.tok() != Tok::Eof {
        if headers.len() >= MAX_FUNCS {
            return Err(c.err("E_SOURCE_LIMIT", "too many type declarations"));
        }
        let pos = c.pos();
        let kind = if c.take_word("define") {
            TypeDeclarationKind::Define
        } else if c.take_word("declare") {
            TypeDeclarationKind::Declare
        } else {
            return Err(c.err("E_SYNTAX",
                "type preflight requires only type or structural alias declarations"));
        };
        let alias_kind = if kind == TypeDeclarationKind::Define {
            match c.word() {
                Some("record") => "record",
                Some("tuple") => "tuple",
                Some("map") => "map",
                _ => "type",
            }
        } else { "type" };
        c.expect_word(alias_kind)?;
        let name = c.name(true)?;
        if alias_kind != "type" && matches!(name.as_str(), "Map" | "Tuple" | "Record" | "Array" | "List" | "Set" | "Vector" | "Pair" | "Entry" | "Option" | "Result") {
            return Err(c.err("E_SYNTAX", "structural alias cannot redefine a builtin aggregate"));
        }
        let expression = match alias_kind {
            "record" => c.record()?,
            "tuple" => c.tuple()?,
            "map" => c.map()?,
            _ => {
                match kind {
                    TypeDeclarationKind::Define => c.expect_word("as")?,
                    TypeDeclarationKind::Declare => c.expect(&Tok::Assign,
                        "declare type requires '=' and not 'as'")?,
                }
                c.expression(kind)?
            }
        };
        let braced = matches!(&expression, TypeExpression::Interface(_) | TypeExpression::Trait(_) | TypeExpression::Record(_));
        if !c.take(&Tok::Semi) && *c.tok() != Tok::Eof &&
            !(braced && matches!(c.word(), Some("define" | "declare"))) {
            return Err(c.err("E_SYNTAX",
                "expected ';' between unbraced type declarations"));
        }
        headers.push(TypeDeclaration { name, kind, expression, pos });
    }
    if headers.is_empty() {
        return Err(Diagnostic::new(Pos::default(), "E_SYNTAX",
            "expected at least one type declaration"));
    }
    verify(&headers)?;
    Ok(headers)
}

/** File-local structural identity only. IDs are arena-local, never ABI IDs.
 * This closed slice does not infer visibility, ownership, union equivalence,
 * imported identities, layout, key admissibility or executable semantics.
 */
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ResolvedShape {
    Scalar(String),
    Nominal { kind: &'static str, name: String },
    Record(Vec<(String, usize)>),
    Tuple(Vec<usize>),
    Map(usize, usize),
}

#[derive(Debug)]
pub struct ClosedShapes {
    pub symbols: BTreeMap<String, usize>,
    pub nodes: Vec<ResolvedShape>,
}

fn intern_shape(
    shape: ResolvedShape,
    index: &mut BTreeMap<ResolvedShape, usize>,
    nodes: &mut Vec<ResolvedShape>,
) -> usize {
    if let Some(&id) = index.get(&shape) { return id; }
    let id = nodes.len();
    index.insert(shape.clone(), id);
    nodes.push(shape);
    id
}

fn ready_shape(e: &TypeExpression, symbols: &BTreeMap<String, usize>) -> Option<ResolvedShape> {
    let get = |n: &String| symbols.get(n).copied();
    match e {
        TypeExpression::Record(fields) => Some(ResolvedShape::Record(
            fields.iter().map(|(name, ty)| Some((name.clone(), get(ty)?)))
                .collect::<Option<Vec<_>>>()?)),
        TypeExpression::Tuple(items) => Some(ResolvedShape::Tuple(
            items.iter().map(get).collect::<Option<Vec<_>>>()?)),
        TypeExpression::Map(k, v) => Some(ResolvedShape::Map(get(k)?, get(v)?)),
        _ => None,
    }
}

/// Opt-in closed-source resolution, after the historical syntax preflight.
/// All composite nodes contain only child IDs: repeated references cannot
/// expand exponentially. Unresolved/external references and union resolution
/// are unsupported; historical preflight continues to permit external names.
pub fn resolve_closed_source(source: &str) -> R<ClosedShapes> {
    let headers = parse_source(source)?;
    let mut selected = BTreeMap::<&str, &TypeDeclaration>::new();
    for h in &headers {
        if h.kind == TypeDeclarationKind::Define || !selected.contains_key(h.name.as_str()) {
            selected.insert(h.name.as_str(), h);
        }
    }
    let mut symbols = BTreeMap::new();
    let mut nodes = Vec::new();
    let mut index = BTreeMap::new();
    // Deliberately narrow scalar profile. Do not infer equivalence of
    // historical spelling aliases or admit void as an aggregate value.
    for scalar in ["bool", "int", "float", "string"] {
        let id = intern_shape(ResolvedShape::Scalar(scalar.into()), &mut index, &mut nodes);
        symbols.insert(scalar.to_owned(), id);
    }
    let reserved_aggregate = |n: &str| matches!(n,
        "Map" | "Record" | "Tuple" | "Array" | "List" | "Set" | "Vector" |
        "Pair" | "Entry" | "Option" | "Result" | "Unit");
    for (&name, h) in &selected {
        if symbols.contains_key(name) || reserved_aggregate(name) {
            return Err(Diagnostic::new(h.pos, "E_SYNTAX", "cannot shadow a built-in shape"));
        }
        match &h.expression {
            TypeExpression::Interface(n) | TypeExpression::Trait(n) => {
                if symbols.contains_key(n) || reserved_aggregate(n) {
                    return Err(Diagnostic::new(h.pos, "E_SYNTAX", "nominal shadows a built-in shape"));
                }
                let kind = if matches!(&h.expression, TypeExpression::Interface(_)) { "interface" } else { "trait" };
                let id = intern_shape(ResolvedShape::Nominal { kind, name: n.clone() }, &mut index, &mut nodes);
                symbols.insert(n.clone(), id);
                symbols.insert(name.to_owned(), id);
            }
            TypeExpression::Union(_) => return Err(Diagnostic::new(h.pos, "E_UNSUPPORTED",
                "union identity is outside the closed structural profile")),
            _ => {}
        }
    }
    let mut pending: Vec<&TypeDeclaration> = selected.values().copied()
        .filter(|h| !symbols.contains_key(&h.name)).collect();
    while !pending.is_empty() {
        let before = pending.len();
        let mut remaining = Vec::new();
        for h in pending {
            let id = match &h.expression {
                TypeExpression::Name(n) => symbols.get(n).copied(),
                e => ready_shape(e, &symbols).map(|shape| intern_shape(shape, &mut index, &mut nodes)),
            };
            if let Some(id) = id {
                symbols.insert(h.name.clone(), id);
            } else {
                remaining.push(h);
            }
        }
        if remaining.len() == before {
            return Err(Diagnostic::new(remaining[0].pos, "E_UNSUPPORTED",
                "closed structural resolution requires known local or supported scalar types"));
        }
        pending = remaining;
    }
    Ok(ClosedShapes { symbols, nodes })
}

fn sum_scalar_leaves<'a>(
    children: impl IntoIterator<Item = &'a usize>,
    prior: &[Result<u64, &'static str>],
    limit: u64,
) -> Result<u64, &'static str> {
    let mut total = 0u64;
    for &child in children {
        // Every DAG edge must point to an earlier node. No recursion, and
        // count each occurrence: shared type identity is NOT shared storage.
        let count = (*prior.get(child).ok_or("E_UNSUPPORTED")?)?;
        total = total.checked_add(count).filter(|&n| n <= limit)
            .ok_or("E_SOURCE_LIMIT")?;
    }
    Ok(total)
}

impl ClosedShapes {
    /// Abstract scalar-slot expansion cost, NOT a physical byte layout.
    /// Only bool/int/float and their closed record/tuple products qualify.
    /// String, Map and nominal contracts have no scalar-slot lowering here.
    /// Evaluate one node once; even enormous repeated products use bounded
    /// metadata space. Empty products consume zero scalar leaves.
    pub fn scalar_leaf_count(&self, root: usize, limit: u64) -> R<u64> {
        if root >= self.nodes.len() {
            return Err(Diagnostic::new(Pos::default(), "E_UNSUPPORTED", "unknown shape root"));
        }
        let mut counts = Vec::with_capacity(root + 1);
        for node in &self.nodes[..=root] {
            let result = match node {
                ResolvedShape::Scalar(n) if matches!(n.as_str(), "bool" | "int" | "float") => {
                    if limit >= 1 { Ok(1) } else { Err("E_SOURCE_LIMIT") }
                }
                ResolvedShape::Record(fields) => sum_scalar_leaves(fields.iter().map(|(_, id)| id), &counts, limit),
                ResolvedShape::Tuple(items) => sum_scalar_leaves(items.iter(), &counts, limit),
                _ => Err("E_UNSUPPORTED"),
            };
            counts.push(result);
        }
        counts[root].map_err(|code| Diagnostic::new(Pos::default(), code,
            "shape has unsupported scalar leaves or exceeds the expansion budget"))
    }
}

/** Candidate ScalarAbiV1 layout metadata; not a guest ABI or allocation proof.
 * Widths agree with the staged flat scalar plan in #280. Each offset belongs
 * to an immediate child occurrence, never an expanded transitive field list.
 */
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CandidateScalarLayout {
    pub bytes: u64,
    pub alignment: u64,
    pub offsets: Vec<u64>,
}

fn candidate_align(value: u64, alignment: u64, cap: u64) -> Result<u64, &'static str> {
    if !matches!(alignment, 1 | 8) { return Err("E_UNSUPPORTED"); }
    let padding = (alignment - value % alignment) % alignment;
    value.checked_add(padding).filter(|&n| n <= cap).ok_or("E_LAYOUT_OVERFLOW")
}

fn product_layout<'a>(
    children: impl IntoIterator<Item = &'a usize>,
    prior: &[Result<CandidateScalarLayout, &'static str>],
    cap: u64,
) -> Result<CandidateScalarLayout, &'static str> {
    let mut cursor = 0u64;
    let mut alignment = 1u64;
    let mut offsets = Vec::new();
    for &child in children {
        if offsets.len() == 128 { return Err("E_SOURCE_LIMIT"); }
        let layout = prior.get(child).ok_or("E_UNSUPPORTED")?
            .as_ref().map_err(|&code| code)?;
        let start = candidate_align(cursor, layout.alignment, cap)?;
        cursor = start.checked_add(layout.bytes).filter(|&n| n <= cap)
            .ok_or("E_LAYOUT_OVERFLOW")?;
        alignment = alignment.max(layout.alignment);
        offsets.push(start);
    }
    Ok(CandidateScalarLayout { bytes: candidate_align(cursor, alignment, cap)?,
        alignment, offsets })
}

impl ClosedShapes {
    /// Opt-in metadata for closed bool/int/float products. No String, Map,
    /// nominal, imported, or ownership-bearing representations are inferred.
    /// The caller chooses a byte cap; no host pointer arithmetic or guest
    /// allocation occurs. Record slots follow canonical names, Tuple slots
    /// follow source type order, and empty products have size 0 / align 1.
    pub fn candidate_scalar_layout(&self, root: usize, cap: u64) -> R<CandidateScalarLayout> {
        self.candidate_layout_table(root, cap)?.pop().expect("checked nonempty root").map_err(|code|
            Diagnostic::new(Pos::default(), code, "candidate scalar layout unsupported or over budget"))
    }

    fn candidate_layout_table(&self, root: usize, cap: u64)
        -> R<Vec<Result<CandidateScalarLayout, &'static str>>> {
        if root >= self.nodes.len() {
            return Err(Diagnostic::new(Pos::default(), "E_UNSUPPORTED", "unknown shape root"));
        }
        if root > MAX_FUNCS.saturating_mul(2).saturating_add(4) {
            return Err(Diagnostic::new(Pos::default(), "E_SOURCE_LIMIT", "too many shape nodes"));
        }
        let mut plans = Vec::with_capacity(root + 1);
        for node in &self.nodes[..=root] {
            let result = match node {
                ResolvedShape::Scalar(n) if matches!(n.as_str(), "bool" | "int" | "float") => {
                    let bytes = if n == "bool" { 1 } else { 8 };
                    if bytes <= cap {
                        Ok(CandidateScalarLayout { bytes, alignment: bytes, offsets: Vec::new() })
                    } else { Err("E_LAYOUT_OVERFLOW") }
                }
                ResolvedShape::Record(fields) => {
                    if !fields.windows(2).all(|w| w[0].0 < w[1].0) {
                        Err("E_UNSUPPORTED")
                    } else {
                        product_layout(fields.iter().map(|(_, id)| id), &plans, cap)
                    }
                }
                ResolvedShape::Tuple(items) => product_layout(items.iter(), &plans, cap),
                _ => Err("E_UNSUPPORTED"),
            };
            plans.push(result);
        }
        Ok(plans)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeProjection<'a> {
    Field(&'a str),
    Element(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CandidateProjection {
    pub shape: usize,
    pub offset: u64,
    pub bytes: u64,
    pub alignment: u64,
}

impl ClosedShapes {
    /// Checked relative projection within one candidate layout. Metadata only:
    /// no address, permission, dereference, or guest code is produced.
    /// Empty products may lie at the end of their parent, but confer no
    /// storage authority. Build each layout once, and visit only the path.
    pub fn candidate_project(&self, root: usize, path: &[ShapeProjection<'_>], cap: u64)
        -> R<CandidateProjection> {
        let bad = |code: &'static str| Diagnostic::new(Pos::default(), code,
            "candidate projection invalid or outside layout");
        if path.len() > 128 { return Err(bad("E_SOURCE_LIMIT")); }
        let plans = self.candidate_layout_table(root, cap)?;
        let lookup = |id: usize| plans.get(id).ok_or("E_UNSUPPORTED")
            .and_then(|p| p.as_ref().map_err(|&code| code));
        let root_plan = lookup(root).map_err(&bad)?;
        let mut shape = root;
        let mut offset = 0u64;
        for step in path {
            let parent = lookup(shape).map_err(&bad)?;
            let (slot, child) = match (&self.nodes[shape], step) {
                (ResolvedShape::Record(fields), ShapeProjection::Field(name)) => {
                    let slot = fields.binary_search_by(|(n, _)| n.as_str().cmp(*name))
                        .map_err(|_| bad("E_NO_FIELD"))?;
                    (slot, fields[slot].1)
                }
                (ResolvedShape::Tuple(items), ShapeProjection::Element(slot)) => {
                    (*slot, *items.get(*slot).ok_or_else(|| bad("E_NO_FIELD"))?)
                }
                _ => return Err(bad("E_UNSUPPORTED")),
            };
            if child >= shape { return Err(bad("E_UNSUPPORTED")); }
            let next = lookup(child).map_err(&bad)?;
            let relative = *parent.offsets.get(slot).ok_or_else(|| bad("E_UNSUPPORTED"))?;
            if relative % next.alignment != 0 || parent.alignment % next.alignment != 0 ||
                relative.checked_add(next.bytes).filter(|&end| end <= parent.bytes).is_none() {
                return Err(bad("E_LAYOUT_OVERFLOW"));
            }
            offset = offset.checked_add(relative).ok_or_else(|| bad("E_LAYOUT_OVERFLOW"))?;
            if offset % next.alignment != 0 ||
                offset.checked_add(next.bytes).filter(|&end| end <= root_plan.bytes).is_none() {
                return Err(bad("E_LAYOUT_OVERFLOW"));
            }
            shape = child;
        }
        let last = lookup(shape).map_err(&bad)?;
        Ok(CandidateProjection { shape, offset, bytes: last.bytes, alignment: last.alignment })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandidateScalarKind { Bool, Int, Float }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CandidateScalarSlot {
    pub kind: CandidateScalarKind,
    pub offset: u64,
    pub bytes: u64,
}

/// Compiler-owned plan only, not a value, address or ownership grant.
/// Separate leaf and traversal credits: a DAG can share metadata but a
/// lowering plan must count each nonempty occurrence. Zero-byte products
/// are validated by layout planning and skipped without expanding their DAG.
impl ClosedShapes {
    pub fn candidate_scalar_slots(&self, root: usize, byte_cap: u64,
        leaf_cap: usize, work_cap: usize) -> R<Vec<CandidateScalarSlot>> {
        let bad = |code: &'static str| Diagnostic::new(Pos::default(), code,
            "candidate scalar slot expansion rejected");
        const MAX_PLAN_WORK: usize = 65_536;
        if leaf_cap > MAX_PLAN_WORK || work_cap > MAX_PLAN_WORK {
            return Err(bad("E_SOURCE_LIMIT"));
        }
        let plans = self.candidate_layout_table(root, byte_cap)?;
        let lookup = |id: usize| plans.get(id).ok_or("E_UNSUPPORTED")
            .and_then(|p| p.as_ref().map_err(|&code| code));
        let total = lookup(root).map_err(&bad)?.bytes;
        if total == 0 { return Ok(Vec::new()); }
        let leaves = self.scalar_leaf_count(root, leaf_cap as u64)?;
        let mut slots = Vec::with_capacity(leaves as usize);
        let mut credit = work_cap.checked_sub(1).ok_or_else(|| bad("E_SOURCE_LIMIT"))?;
        let mut pending = vec![(root, 0u64)];
        let mut previous_end = 0u64;
        while let Some((id, base)) = pending.pop() {
            let p = lookup(id).map_err(&bad)?;
            let end = base.checked_add(p.bytes).filter(|&n| n <= total)
                .ok_or_else(|| bad("E_LAYOUT_OVERFLOW"))?;
            if base % p.alignment != 0 { return Err(bad("E_LAYOUT_OVERFLOW")); }
            let kind = match &self.nodes[id] {
                ResolvedShape::Scalar(n) => Some(match n.as_str() {
                    "bool" => CandidateScalarKind::Bool,
                    "int" => CandidateScalarKind::Int,
                    "float" => CandidateScalarKind::Float,
                    _ => return Err(bad("E_UNSUPPORTED")),
                }),
                _ => None,
            };
            if let Some(kind) = kind {
                if slots.len() >= leaf_cap || base < previous_end || p.bytes == 0 {
                    return Err(bad("E_LAYOUT_OVERFLOW"));
                }
                slots.push(CandidateScalarSlot { kind, offset: base, bytes: p.bytes });
                previous_end = end;
                continue;
            }
            let child_at = |i: usize| match &self.nodes[id] {
                ResolvedShape::Record(fields) => fields.get(i).map(|(_, c)| *c),
                ResolvedShape::Tuple(items) => items.get(i).copied(),
                _ => None,
            };
            for (i, &relative) in p.offsets.iter().enumerate().rev() {
                let child = child_at(i).filter(|&c| c < id)
                    .ok_or_else(|| bad("E_UNSUPPORTED"))?;
                let cp = lookup(child).map_err(&bad)?;
                if relative % cp.alignment != 0 ||
                    relative.checked_add(cp.bytes).filter(|&e| e <= p.bytes).is_none() {
                    return Err(bad("E_LAYOUT_OVERFLOW"));
                }
                if cp.bytes == 0 { continue; }
                // Charge before scheduling, including repeated nonempty IDs.
                credit = credit.checked_sub(1).ok_or_else(|| bad("E_SOURCE_LIMIT"))?;
                let absolute = base.checked_add(relative).ok_or_else(|| bad("E_LAYOUT_OVERFLOW"))?;
                pending.push((child, absolute));
            }
        }
        if slots.len() as u64 != leaves { return Err(bad("E_UNSUPPORTED")); }
        Ok(slots)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandidateScalarOp {
    Init { slot: usize, kind: CandidateScalarKind },
    Load { slot: usize, kind: CandidateScalarKind },
    Seal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandidateScalarInstruction {
    Init { slot: usize, storage: CandidateScalarSlot },
    Load { slot: usize, storage: CandidateScalarSlot },
    Seal,
}

/// A checked straight-line construction/read plan. No actual values,
/// addresses, ownership grants, effects, control flow or guest instructions.
/// The slot table is derived from the admitted shape, never caller-supplied.
impl ClosedShapes {
    pub fn candidate_scalar_program(&self, root: usize, byte_cap: u64,
        leaf_cap: usize, work_cap: usize, ops: &[CandidateScalarOp])
        -> R<Vec<CandidateScalarInstruction>> {
        let bad = |code: &'static str| Diagnostic::new(Pos::default(), code,
            "candidate scalar construction plan rejected");
        if ops.len() > 65_536 { return Err(bad("E_SOURCE_LIMIT")); }
        let slots = self.candidate_scalar_slots(root, byte_cap, leaf_cap, work_cap)?;
        let mut initialized = vec![false; slots.len()];
        let mut remaining = slots.len();
        let mut sealed = false;
        let mut instructions = Vec::with_capacity(ops.len());
        for &op in ops {
            let instruction = match op {
                CandidateScalarOp::Init { slot, kind } => {
                    let storage = *slots.get(slot).ok_or_else(|| bad("E_NO_FIELD"))?;
                    if storage.kind != kind { return Err(bad("E_TYPE")); }
                    if sealed || initialized[slot] { return Err(bad("E_DUPLICATE")); }
                    initialized[slot] = true;
                    remaining -= 1;
                    CandidateScalarInstruction::Init { slot, storage }
                }
                CandidateScalarOp::Load { slot, kind } => {
                    let storage = *slots.get(slot).ok_or_else(|| bad("E_NO_FIELD"))?;
                    if storage.kind != kind { return Err(bad("E_TYPE")); }
                    if !initialized[slot] { return Err(bad("E_UNINITIALIZED")); }
                    CandidateScalarInstruction::Load { slot, storage }
                }
                CandidateScalarOp::Seal => {
                    if sealed { return Err(bad("E_DUPLICATE")); }
                    if remaining != 0 { return Err(bad("E_UNINITIALIZED")); }
                    sealed = true;
                    CandidateScalarInstruction::Seal
                }
            };
            // Preserve supplied initializer/evaluation order, not physical order.
            instructions.push(instruction);
        }
        if !sealed { return Err(bad("E_UNINITIALIZED")); }
        Ok(instructions)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandidateTerminator {
    Return,
    Goto(usize),
    Branch { yes: usize, no: usize },
}

#[derive(Clone, Debug)]
pub struct CandidateBlock {
    pub ops: Vec<CandidateScalarOp>,
    pub terminator: CandidateTerminator,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CandidateCheckedBlock {
    pub instructions: Vec<CandidateScalarInstruction>,
    pub terminator: CandidateTerminator,
}

#[derive(Clone, PartialEq, Eq)]
struct CandidateInitFacts {
    must: Vec<bool>,
    may: Vec<bool>,
    must_seal: bool,
    may_seal: bool,
}

impl CandidateInitFacts {
    fn merge(&mut self, other: &Self) {
        for (a,b) in self.must.iter_mut().zip(&other.must) { *a &= *b; }
        for (a,b) in self.may.iter_mut().zip(&other.may) { *a |= *b; }
        self.must_seal &= other.must_seal;
        self.may_seal |= other.may_seal;
    }
}

impl ClosedShapes {
    /// Candidate acyclic control-flow plan, not emitted instructions.
    /// Blocks are topologically ordered; every block must be reachable.
    /// All branch edges are considered feasible (no predicate analysis).
    /// A load needs must-init; an init needs not-may-init and not-may-seal.
    /// Each return requires must-seal. Loops and exceptional exits reject.
    pub fn candidate_scalar_cfg(&self, root: usize, byte_cap: u64,
        leaf_cap: usize, work_cap: usize, blocks: &[CandidateBlock])
        -> R<Vec<CandidateCheckedBlock>> {
        let bad = |code: &'static str| Diagnostic::new(Pos::default(), code,
            "candidate scalar CFG rejected");
        const MAX_BLOCKS: usize = 256;
        const MAX_OPS: usize = 65_536;
        const MAX_FACT_CELLS: usize = 262_144;
        if blocks.is_empty() || blocks.len() > MAX_BLOCKS { return Err(bad("E_SOURCE_LIMIT")); }
        let mut op_count = 0usize;
        for (i, block) in blocks.iter().enumerate() {
            op_count = op_count.checked_add(block.ops.len()).filter(|&n| n <= MAX_OPS)
                .ok_or_else(|| bad("E_SOURCE_LIMIT"))?;
            let valid = |target: usize| target > i && target < blocks.len();
            match block.terminator {
                CandidateTerminator::Return => {}
                CandidateTerminator::Goto(t) if valid(t) => {}
                CandidateTerminator::Branch { yes, no } if yes != no && valid(yes) && valid(no) => {}
                _ => return Err(bad("E_UNSUPPORTED")),
            }
        }
        let slots = self.candidate_scalar_slots(root,byte_cap,leaf_cap,work_cap)?;
        if blocks.len().checked_mul(slots.len()).filter(|&n| n <= MAX_FACT_CELLS).is_none() {
            return Err(bad("E_SOURCE_LIMIT"));
        }
        let mut incoming = vec![None;blocks.len()];
        incoming[0] = Some(CandidateInitFacts {
            must:vec![false;slots.len()],may:vec![false;slots.len()],
            must_seal:false,may_seal:false,
        });
        let mut output = Vec::with_capacity(blocks.len());
        for (i, block) in blocks.iter().enumerate() {
            let mut facts = incoming[i].take().ok_or_else(|| bad("E_UNSUPPORTED"))?;
            let mut instructions = Vec::with_capacity(block.ops.len());
            for &op in &block.ops {
                let instruction = match op {
                    CandidateScalarOp::Init { slot, kind } => {
                        let storage = *slots.get(slot).ok_or_else(|| bad("E_NO_FIELD"))?;
                        if kind != storage.kind { return Err(bad("E_TYPE")); }
                        if facts.may[slot] || facts.may_seal { return Err(bad("E_DUPLICATE")); }
                        facts.must[slot] = true;
                        facts.may[slot] = true;
                        CandidateScalarInstruction::Init {slot,storage}
                    }
                    CandidateScalarOp::Load { slot, kind } => {
                        let storage = *slots.get(slot).ok_or_else(|| bad("E_NO_FIELD"))?;
                        if kind != storage.kind { return Err(bad("E_TYPE")); }
                        if !facts.must[slot] { return Err(bad("E_UNINITIALIZED")); }
                        CandidateScalarInstruction::Load {slot,storage}
                    }
                    CandidateScalarOp::Seal => {
                        if facts.may_seal { return Err(bad("E_DUPLICATE")); }
                        if !facts.must.iter().all(|&v| v) { return Err(bad("E_UNINITIALIZED")); }
                        facts.must_seal = true;
                        facts.may_seal = true;
                        CandidateScalarInstruction::Seal
                    }
                };
                instructions.push(instruction);
            }
            let mut propagate = |target: usize| {
                match &mut incoming[target] {
                    Some(prior) => prior.merge(&facts),
                    cell @ None => *cell = Some(facts.clone()),
                }
            };
            match block.terminator {
                CandidateTerminator::Return => {
                    if !facts.must_seal { return Err(bad("E_UNINITIALIZED")); }
                }
                CandidateTerminator::Goto(t) => propagate(t),
                CandidateTerminator::Branch {yes,no} => { propagate(yes); propagate(no); }
            }
            output.push(CandidateCheckedBlock {instructions,terminator:block.terminator});
        }
        Ok(output)
    }
}

impl ClosedShapes {
    /// Bounded, conservative fixed point for cyclic candidate CFGs.
    /// All edges feasible. Gen-only transfer computes potential initialization
    /// before checking admission; invalid operations cannot yield output.
    /// No reset, move, exception, termination or executable lowering claim.
    pub fn candidate_scalar_loop_cfg(&self, root: usize, byte_cap: u64,
        leaf_cap: usize, work_cap: usize, blocks: &[CandidateBlock])
        -> R<Vec<CandidateCheckedBlock>> {
        let bad = |code: &'static str| Diagnostic::new(Pos::default(), code,
            "candidate cyclic scalar CFG rejected");
        const MAX_FACT_CELLS: usize = 262_144;
        let n = blocks.len();
        if n == 0 || n > 256 { return Err(bad("E_SOURCE_LIMIT")); }
        let mut total_ops = 0usize;
        let mut successors = Vec::with_capacity(n);
        for block in blocks {
            total_ops = total_ops.checked_add(block.ops.len()).filter(|&v| v <= 65_536)
                .ok_or_else(|| bad("E_SOURCE_LIMIT"))?;
            let edges = match block.terminator {
                CandidateTerminator::Return => vec![],
                CandidateTerminator::Goto(t) if t < n => vec![t],
                CandidateTerminator::Branch {yes,no} if yes < n && no < n && yes != no => vec![yes,no],
                _ => return Err(bad("E_UNSUPPORTED")),
            };
            successors.push(edges);
        }
        let slots = self.candidate_scalar_slots(root,byte_cap,leaf_cap,work_cap)?;
        let width = slots.len()+1;
        if n.checked_mul(width).filter(|&v| v <= MAX_FACT_CELLS).is_none() {
            return Err(bad("E_SOURCE_LIMIT"));
        }
        let empty = CandidateInitFacts { must:vec![false;slots.len()],may:vec![false;slots.len()],
            must_seal:false,may_seal:false };
        // Summarize gen sets once. Type/range checks precede all propagation.
        let mut gen = Vec::with_capacity(n);
        for block in blocks {
            let mut g = empty.clone();
            for &op in &block.ops {
                match op {
                    CandidateScalarOp::Init{slot,kind} | CandidateScalarOp::Load{slot,kind} => {
                        let s = slots.get(slot).ok_or_else(||bad("E_NO_FIELD"))?;
                        if s.kind != kind {return Err(bad("E_TYPE"));}
                        if matches!(op,CandidateScalarOp::Init{..}) {g.may[slot]=true;g.must[slot]=true;}
                    }
                    CandidateScalarOp::Seal => {g.may_seal=true;g.must_seal=true;}
                }
            }
            gen.push(g);
        }
        let mut incoming = vec![None;n];
        incoming[0] = Some(empty);
        let mut queue = std::collections::VecDeque::from([0usize]);
        let mut queued = vec![false;n];
        queued[0]=true;
        // Bound actual propagation work independently from lattice storage.
        // A conservative charge covers cloning, gen union and <=2 joins.
        let mut credit = 8_388_608usize;
        while let Some(i) = queue.pop_front() {
            queued[i]=false;
            credit = credit.checked_sub(16*width).ok_or_else(||bad("E_SOURCE_LIMIT"))?;
            let mut out = incoming[i].as_ref().ok_or_else(||bad("E_UNSUPPORTED"))?.clone();
            for j in 0..slots.len() {
                out.must[j] |= gen[i].must[j];
                out.may[j] |= gen[i].may[j];
            }
            out.must_seal |= gen[i].must_seal;
            out.may_seal |= gen[i].may_seal;
            for &target in &successors[i] {
                let changed = match &mut incoming[target] {
                    Some(prior) => {
                        let old = prior.clone();
                        prior.merge(&out);
                        *prior != old
                    }
                    cell @ None => {*cell=Some(out.clone());true}
                };
                // Entry retains the empty path because it was seeded before any backedge.
                if changed && !queued[target] {queued[target]=true;queue.push_back(target);}
            }
        }
        if !blocks.iter().any(|b| matches!(b.terminator,CandidateTerminator::Return)) {
            return Err(bad("E_UNSUPPORTED"));
        }
        let mut output = Vec::with_capacity(n);
        for (i,block) in blocks.iter().enumerate() {
            let mut facts = incoming[i].take().ok_or_else(||bad("E_UNSUPPORTED"))?;
            let mut instructions = Vec::with_capacity(block.ops.len());
            for &op in &block.ops {
                let instruction = match op {
                    CandidateScalarOp::Init{slot,kind:_} => {
                        if facts.may[slot] || facts.may_seal {return Err(bad("E_DUPLICATE"));}
                        facts.must[slot]=true;facts.may[slot]=true;
                        CandidateScalarInstruction::Init{slot,storage:slots[slot]}
                    }
                    CandidateScalarOp::Load{slot,kind:_} => {
                        if !facts.must[slot] {return Err(bad("E_UNINITIALIZED"));}
                        CandidateScalarInstruction::Load{slot,storage:slots[slot]}
                    }
                    CandidateScalarOp::Seal => {
                        if facts.may_seal {return Err(bad("E_DUPLICATE"));}
                        if !facts.must.iter().all(|&v|v) {return Err(bad("E_UNINITIALIZED"));}
                        facts.must_seal=true;facts.may_seal=true;
                        CandidateScalarInstruction::Seal
                    }
                };
                instructions.push(instruction);
            }
            if matches!(block.terminator,CandidateTerminator::Return) && !facts.must_seal {
                return Err(bad("E_UNINITIALIZED"));
            }
            output.push(CandidateCheckedBlock{instructions,terminator:block.terminator});
        }
        Ok(output)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CandidateSsaPhi {
    pub result: u32,
    pub kind: CandidateScalarKind,
    pub incoming: Vec<(usize,u32)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandidateSsaExpr {
    Bool(bool),
    Int(i64),
    FloatBits(u64),
    Copy { source: u32, kind: CandidateScalarKind },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CandidateSsaDef {
    pub result: u32,
    pub expr: CandidateSsaExpr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandidateSsaExit {
    Return(u32),
    Goto(usize),
    Branch { condition: u32, yes: usize, no: usize },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CandidateSsaBlock {
    pub phis: Vec<CandidateSsaPhi>,
    pub defs: Vec<CandidateSsaDef>,
    pub exit: CandidateSsaExit,
}

/// Verify a separate bounded pure scalar SSA candidate, not executable IR.
/// Phi operands are uses at predecessor exits, not at the phi destination.
/// No aggregate storage, ownership, effect, liveness or guest emission claim.
pub fn verify_candidate_ssa(blocks: &[CandidateSsaBlock], return_kind: CandidateScalarKind) -> R<()> {
    let bad = |code: &'static str| Diagnostic::new(Pos::default(), code,
        "candidate scalar SSA verification rejected");
    let n=blocks.len();
    if n==0 || n>128 {return Err(bad("E_SOURCE_LIMIT"));}
    let mut edges=Vec::with_capacity(n);
    let mut preds=vec![BTreeSet::<usize>::new();n];
    let mut budget=65_536usize;
    for (i,b) in blocks.iter().enumerate() {
        budget=budget.checked_sub(b.phis.len()).and_then(|v|v.checked_sub(b.defs.len()))
            .ok_or_else(||bad("E_SOURCE_LIMIT"))?;
        for p in &b.phis {
            budget=budget.checked_sub(p.incoming.len()).ok_or_else(||bad("E_SOURCE_LIMIT"))?;
        }
        let next=match b.exit {
            CandidateSsaExit::Return(_)=>vec![],
            CandidateSsaExit::Goto(t) if t<n && t!=0=>vec![t],
            CandidateSsaExit::Branch{yes,no,..} if yes<n && no<n && yes!=no && yes!=0 && no!=0=>vec![yes,no],
            _=>return Err(bad("E_UNSUPPORTED")),
        };
        for &t in &next {preds[t].insert(i);}
        edges.push(next);
    }
    if !blocks.iter().any(|b|matches!(b.exit,CandidateSsaExit::Return(_))) {
        return Err(bad("E_UNSUPPORTED"));
    }
    // Independent graph-cut definition of dominance. At most 129 traversals
    // of a 128-node graph with <= 2 outgoing edges per node.
    let reachable_without=|cut:Option<usize>| {
        let mut seen=vec![false;n];
        let mut stack=vec![0usize];
        while let Some(i)=stack.pop() {
            if Some(i)==cut || seen[i] {continue;}
            seen[i]=true;
            stack.extend(edges[i].iter().copied());
        }
        seen
    };
    if reachable_without(None).iter().any(|&v|!v) {return Err(bad("E_UNSUPPORTED"));}
    let dominates=(0..n).map(|d|reachable_without(Some(d)).into_iter()
        .map(|v|!v).collect::<Vec<_>>()).collect::<Vec<_>>();
    // Position 0 denotes a phi, positions 1.. are ordinary definitions.
    // Global uniqueness applies to every SSA result, including phi results.
    let mut defs=BTreeMap::<u32,(usize,usize,CandidateScalarKind)>::new();
    for (i,b) in blocks.iter().enumerate() {
        if i==0 && !b.phis.is_empty() {return Err(bad("E_UNSUPPORTED"));}
        for p in &b.phis {
            if defs.insert(p.result,(i,0,p.kind)).is_some() {return Err(bad("E_DUPLICATE"));}
        }
        for (j,d) in b.defs.iter().enumerate() {
            let kind=match d.expr {
                CandidateSsaExpr::Bool(_)=>CandidateScalarKind::Bool,
                CandidateSsaExpr::Int(_)=>CandidateScalarKind::Int,
                CandidateSsaExpr::FloatBits(_)=>CandidateScalarKind::Float,
                CandidateSsaExpr::Copy{kind,..}=>kind,
            };
            if defs.insert(d.result,(i,j+1,kind)).is_some() {return Err(bad("E_DUPLICATE"));}
        }
    }
    let check=|value:u32,kind:CandidateScalarKind,at:usize,pos:usize| -> R<()> {
        let &(origin,ord,ty)=defs.get(&value).ok_or_else(||bad("E_UNINITIALIZED"))?;
        if ty!=kind {return Err(bad("E_TYPE"));}
        if !dominates[origin][at] || (origin==at && ord>=pos) {
            return Err(bad("E_UNINITIALIZED"));
        }
        Ok(())
    };
    for (i,b) in blocks.iter().enumerate() {
        for p in &b.phis {
            let mut covered=BTreeSet::new();
            for &(pred,value) in &p.incoming {
                if !preds[i].contains(&pred) || !covered.insert(pred) {
                    return Err(bad("E_UNSUPPORTED"));
                }
                check(value,p.kind,pred,blocks[pred].defs.len()+1)?;
            }
            if covered!=preds[i] {return Err(bad("E_UNSUPPORTED"));}
        }
        for (j,d) in b.defs.iter().enumerate() {
            if let CandidateSsaExpr::Copy{source,kind}=d.expr {
                check(source,kind,i,j+1)?;
            }
        }
        let end=b.defs.len()+1;
        match b.exit {
            CandidateSsaExit::Return(v)=>check(v,return_kind,i,end)?,
            CandidateSsaExit::Branch{condition,..}=>check(condition,CandidateScalarKind::Bool,i,end)?,
            CandidateSsaExit::Goto(_)=>{}
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CandidateParallelCopy {
    pub destination: u32,
    pub source: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandidateCopySource {
    Location(u32),
    Scratch(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandidateCopyStep {
    Save { scratch: usize, source: u32, kind: CandidateScalarKind },
    Write { destination: u32, source: CandidateCopySource, kind: CandidateScalarKind },
}

/// Pure scalar parallel-copy metadata for a single selected CFG edge.
/// Location IDs describe disjoint, initialized, scalar cells in this abstract
/// model; no aliasing, pointer, physical register, ownership or runtime
/// allocation proof is inferred. Scratch IDs are a separate namespace.
/// All necessary snapshots precede every write. Identities still undergo
/// type and uniqueness checks before elimination.
pub fn candidate_parallel_copy(
    locations: &BTreeMap<u32,CandidateScalarKind>,
    copies: &[CandidateParallelCopy],
    scratch_cap: usize,
) -> R<Vec<CandidateCopyStep>> {
    let bad = |code: &'static str| Diagnostic::new(Pos::default(),code,
        "candidate parallel copy rejected");
    if locations.len()>65_536 || copies.len()>65_536 || scratch_cap>65_536 {
        return Err(bad("E_SOURCE_LIMIT"));
    }
    let mut destinations=BTreeSet::new();
    let mut writes=BTreeSet::new();
    for c in copies {
        let dest=locations.get(&c.destination).ok_or_else(||bad("E_NO_FIELD"))?;
        let src=locations.get(&c.source).ok_or_else(||bad("E_NO_FIELD"))?;
        if dest!=src {return Err(bad("E_TYPE"));}
        if !destinations.insert(c.destination) {return Err(bad("E_DUPLICATE"));}
        if c.destination!=c.source {writes.insert(c.destination);}
    }
    let mut snapshots=BTreeMap::new();
    for c in copies {
        if c.destination!=c.source && writes.contains(&c.source) &&
            !snapshots.contains_key(&c.source) {
            if snapshots.len()==scratch_cap {return Err(bad("E_SOURCE_LIMIT"));}
            let index=snapshots.len();
            snapshots.insert(c.source,index);
        }
    }
    let mut steps=Vec::with_capacity(snapshots.len()+writes.len());
    for (&source,&scratch) in &snapshots {
        steps.push(CandidateCopyStep::Save{scratch,source,kind:locations[&source]});
    }
    for c in copies {
        if c.destination==c.source {continue;}
        let source=match snapshots.get(&c.source) {
            Some(&id)=>CandidateCopySource::Scratch(id),
            None=>CandidateCopySource::Location(c.source),
        };
        steps.push(CandidateCopyStep::Write{destination:c.destination,source,
            kind:locations[&c.destination]});
    }
    Ok(steps)
}

/** Dependency-aware alternative to the conservative snapshot oracle.
 * Every location is a distinct initialized scalar cell. Acyclic dependencies
 * drain without scratch; each residual cycle reuses one abstract scratch
 * cell, whose kind may change only after the preceding cycle closes.
 * No physical-register, alias, ownership, or emitted-instruction claim.
 */
pub fn candidate_parallel_copy_optimized(
    locations: &BTreeMap<u32,CandidateScalarKind>,
    copies: &[CandidateParallelCopy],
    scratch_cap: usize,
) -> R<Vec<CandidateCopyStep>> {
    let bad=|code: &'static str|Diagnostic::new(Pos::default(),code,"optimized candidate parallel copy rejected");
    if locations.len()>65_536 || copies.len()>65_536 || scratch_cap>65_536 {
        return Err(bad("E_SOURCE_LIMIT"));
    }
    let mut seen=BTreeSet::new();
    let mut pending=BTreeMap::<u32,u32>::new();
    let mut uses=BTreeMap::<u32,usize>::new();
    for c in copies {
        let dst=locations.get(&c.destination).ok_or_else(||bad("E_NO_FIELD"))?;
        let src=locations.get(&c.source).ok_or_else(||bad("E_NO_FIELD"))?;
        if dst!=src {return Err(bad("E_TYPE"));}
        if !seen.insert(c.destination) {return Err(bad("E_DUPLICATE"));}
        if c.destination!=c.source {
            pending.insert(c.destination,c.source);
            *uses.entry(c.source).or_default()+=1;
        }
    }
    let mut ready=pending.keys().filter(|d|uses.get(*d).copied().unwrap_or(0)==0)
        .copied().collect::<BTreeSet<_>>();
    let mut steps=Vec::with_capacity(pending.len());
    while !pending.is_empty() {
        if let Some(d)=ready.iter().next().copied() {
            ready.remove(&d);
            let s=pending.remove(&d).ok_or_else(||bad("E_UNSUPPORTED"))?;
            steps.push(CandidateCopyStep::Write{destination:d,source:CandidateCopySource::Location(s),kind:locations[&d]});
            let count=uses.get_mut(&s).ok_or_else(||bad("E_UNSUPPORTED"))?;
            *count=count.checked_sub(1).ok_or_else(||bad("E_UNSUPPORTED"))?;
            if *count==0 && pending.contains_key(&s) {ready.insert(s);}
            continue;
        }
        // With no ready destination, every pending destination has >=1
        // incoming use. There are exactly as many pending edges as
        // destinations, so the residual graph consists only of disjoint
        // cycles, with no outside source or fanout. Rotate one full cycle.
        if scratch_cap==0 {return Err(bad("E_SOURCE_LIMIT"));}
        let pivot=*pending.keys().next().ok_or_else(||bad("E_UNSUPPORTED"))?;
        let kind=locations[&pivot];
        steps.push(CandidateCopyStep::Save{scratch:0,source:pivot,kind});
        let mut d=pivot;
        loop {
            let s=pending.remove(&d).ok_or_else(||bad("E_UNSUPPORTED"))?;
            if locations[&d]!=kind {return Err(bad("E_TYPE"));}
            let count=uses.get_mut(&s).ok_or_else(||bad("E_UNSUPPORTED"))?;
            if *count!=1 {return Err(bad("E_UNSUPPORTED"));}
            *count=0;
            let closes=s==pivot;
            steps.push(CandidateCopyStep::Write{destination:d,
                source:if closes {CandidateCopySource::Scratch(0)} else {CandidateCopySource::Location(s)},kind});
            if closes {break;}
            d=s;
        }
    }
    Ok(steps)
}

#[derive(Clone, Debug)]
pub struct CandidatePhiLoweredBlock {
    pub defs: Vec<CandidateSsaDef>,
    pub copies: Vec<CandidateCopyStep>,
    pub exit: CandidateSsaExit,
    /// Original edge for a synthetic block; None for original blocks.
    pub split_edge: Option<(usize,usize)>,
}

/// Connect verified pure scalar SSA to edge-specific abstract copy schedules.
/// Original SSA IDs become distinct virtual locations. Only actual sources
/// must be initialized; the SSA verifier establishes their availability.
/// Destinations may be fresh. Never run copies before a conditional branch:
/// its condition may be a loop-carried value overwritten by that edge.
/// No register coalescing, physical allocation, aggregate authority or guest
/// emission is performed. Original block IDs are retained.
pub fn candidate_lower_phi_edges(
    blocks: &[CandidateSsaBlock], return_kind: CandidateScalarKind, scratch_cap: usize
) -> R<Vec<CandidatePhiLoweredBlock>> {
    let bad=|code: &'static str|Diagnostic::new(Pos::default(),code,"candidate phi edge lowering rejected");
    if scratch_cap>65_536 {return Err(bad("E_SOURCE_LIMIT"));}
    verify_candidate_ssa(blocks,return_kind)?;
    let mut locations=BTreeMap::new();
    let mut bundles=BTreeMap::<(usize,usize),Vec<CandidateParallelCopy>>::new();
    for (target,b) in blocks.iter().enumerate() {
        for phi in &b.phis {
            locations.insert(phi.result,phi.kind);
            for &(pred,source) in &phi.incoming {
                bundles.entry((pred,target)).or_default().push(
                    CandidateParallelCopy{destination:phi.result,source});
            }
        }
        for d in &b.defs {
            let kind=match d.expr {
                CandidateSsaExpr::Bool(_)=>CandidateScalarKind::Bool,
                CandidateSsaExpr::Int(_)=>CandidateScalarKind::Int,
                CandidateSsaExpr::FloatBits(_)=>CandidateScalarKind::Float,
                CandidateSsaExpr::Copy{kind,..}=>kind,
            };
            locations.insert(d.result,kind);
        }
    }
    let n=blocks.len();
    let mut output=blocks.iter().map(|b|CandidatePhiLoweredBlock{
        defs:b.defs.clone(),copies:vec![],exit:b.exit,split_edge:None
    }).collect::<Vec<_>>();
    let mut step_credit=131_072usize;
    for ((pred,target),bundle) in bundles {
        let steps=candidate_parallel_copy_optimized(&locations,&bundle,scratch_cap)?;
        step_credit=step_credit.checked_sub(steps.len()).ok_or_else(||bad("E_SOURCE_LIMIT"))?;
        if steps.is_empty() {continue;}
        match blocks[pred].exit {
            CandidateSsaExit::Goto(t) if t==target => {
                output[pred].copies=steps;
            }
            CandidateSsaExit::Branch{yes,no,..} if yes==target || no==target => {
                // Split all nonempty conditional-edge bundles, including
                // noncritical edges. Never execute copies on an untaken edge.
                let id=output.len();
                if id>=3*n {return Err(bad("E_SOURCE_LIMIT"));}
                let new_exit=match output[pred].exit {
                    CandidateSsaExit::Branch{condition,yes,no} => CandidateSsaExit::Branch{
                        condition,yes:if yes==target{id}else{yes},no:if no==target{id}else{no}},
                    _=>return Err(bad("E_UNSUPPORTED")),
                };
                output[pred].exit=new_exit;
                output.push(CandidatePhiLoweredBlock{defs:vec![],copies:steps,
                    exit:CandidateSsaExit::Goto(target),split_edge:Some((pred,target))});
            }
            _=>return Err(bad("E_UNSUPPORTED")),
        }
    }
    Ok(output)
}

mod ssa_liveness;
pub use ssa_liveness::{candidate_ssa_liveness, CandidateSsaLiveness};

mod ssa_allocation;
pub use ssa_allocation::{CandidateCell, CandidateInterference, CandidateAllocation, candidate_ssa_interference, candidate_allocate_ssa, candidate_allocate_ssa_reusing_spills, verify_candidate_allocation};

mod ssa_assigned_copy;
pub use ssa_assigned_copy::{CandidateAssignedCopy, CandidateAssignedEdge, candidate_schedule_assigned_edges, verify_candidate_assigned_edges};

mod ssa_stack_frame;
pub use ssa_stack_frame::{CandidateSpillSlot, CandidateStackFrame, candidate_stack_frame, verify_candidate_stack_frame};

mod ssa_typed_transfer;
pub use ssa_typed_transfer::{CandidateTransferPlace, CandidateTransferOpcode, CandidateTransferInst, CandidateTransferEdge, candidate_lower_typed_edges, verify_candidate_typed_edges};

mod ssa_target_register;
pub use ssa_target_register::{CandidateTarget, CandidateRegRoot, CandidateRegView, CandidateRegister, CandidateRegisterProfile, CandidateTargetPlace, CandidateTargetTransfer, CandidateTargetInst, CandidateTargetEdge, candidate_register_alias, verify_candidate_register_profile, candidate_target_edges};

mod ssa_target_assembly;
pub use ssa_target_assembly::{CandidateAssemblyEdge, candidate_assembly_edges};

mod ssa_leaf_function;
pub use ssa_leaf_function::{CandidateLeafFunction, candidate_leaf_function, candidate_leaf_function_reusing_spills, candidate_leaf_function_mixed, candidate_leaf_function_mixed_direct, candidate_leaf_function_mixed_constants, candidate_leaf_function_mixed_phi_constants, candidate_prune_scalar_cfg, candidate_leaf_function_mixed_pruned, candidate_eliminate_dead_scalar_defs, candidate_leaf_function_mixed_dead_defs, candidate_propagate_scalar_copies, candidate_leaf_function_mixed_copy_propagation, candidate_optimize_scalar_fixed_point, candidate_leaf_function_mixed_fixed_point};

#[cfg(test)]
mod ssa_leaf_differential;
