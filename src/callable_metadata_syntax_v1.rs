//! Literal-only metadata fragment parser using the compiler lexer.
//! Opt-in closed scalar source lowering is separately gated below.
use crate::callable_metadata_plan_v1::{build, Item, Slot, Type, CAP};
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{lex, Tok, Token};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Literal { Int(i64), Bool(bool), String(String) }
impl Literal {
    fn ty(&self) -> Type {
        match self { Self::Int(_) => Type::I64, Self::Bool(_) => Type::Boolean, Self::String(_) => Type::String }
    }
}
struct Field { name: String, ty: Type, default: Option<Literal> }
struct Supplied { name: String, value: Literal }
struct Parser { tokens: Vec<Token>, i: usize }
impl Parser {
    fn new(source: &str) -> Result<Self, Diagnostic> {
        if source.len() > 4096 { return Err(Diagnostic::new(Pos::default(), "E_METADATA_FRAGMENT", "fragment too long")); }
        Ok(Self { tokens: lex(source)?, i: 0 })
    }
    fn bad(&self) -> Diagnostic {
        Diagnostic::new(self.tokens.get(self.i).map(|t| t.pos).unwrap_or_default(), "E_METADATA_FRAGMENT", "invalid or unsupported metadata fragment")
    }
    fn peek(&self) -> Option<&Tok> { self.tokens.get(self.i).map(|t| &t.tok) }
    fn eat(&mut self, tok: &Tok) -> bool {
        if self.peek() == Some(tok) { self.i += 1; true } else { false }
    }
    fn need(&mut self, tok: &Tok) -> Result<(), Diagnostic> {
        if self.eat(tok) { Ok(()) } else { Err(self.bad()) }
    }
    fn name(&mut self) -> Result<String, Diagnostic> {
        if let Some(Tok::Ident(n)) = self.peek() {
            let name = n.clone();
            self.i += 1;
            Ok(name)
        } else { Err(self.bad()) }
    }
    fn literal(&mut self) -> Result<Literal, Diagnostic> {
        let negative = self.eat(&Tok::Minus);
        let result = match self.peek() {
            Some(Tok::Int(None)) if negative => Literal::Int(i64::MIN),
            Some(Tok::Int(Some(n))) if *n <= i64::MAX as u64 => Literal::Int(if negative { -(*n as i64) } else { *n as i64 }),
            Some(Tok::Ident(s)) if !negative && s == "true" => Literal::Bool(true),
            Some(Tok::Ident(s)) if !negative && s == "false" => Literal::Bool(false),
            Some(Tok::Str(s)) if !negative => Literal::String(s.clone()),
            _ => return Err(self.bad()),
        };
        self.i += 1;
        Ok(result)
    }
    fn schema(mut self) -> Result<Vec<Field>, Diagnostic> {
        self.need(&Tok::At)?;
        if self.name()? != "bind" { return Err(self.bad()); }
        self.need(&Tok::LParen)?;
        let mut fields = Vec::new();
        loop {
            if fields.len() == CAP { return Err(self.bad()); }
            let ty = match self.name()?.as_str() {
                "int" => Type::I64, "bool" => Type::Boolean, "string" => Type::String,
                _ => return Err(self.bad()),
            };
            let name = self.name()?;
            if crate::parser::is_reserved(&name) { return Err(self.bad()); }
            let default = if self.eat(&Tok::Question) {
                self.need(&Tok::Assign)?;
                let v = self.literal()?;
                if v.ty() != ty { return Err(self.bad()); }
                Some(v)
            } else { None };
            fields.push(Field { name, ty, default });
            if !self.eat(&Tok::Comma) { break; }
        }
        self.need(&Tok::RParen)?;
        self.need(&Tok::Eof)?;
        Ok(fields)
    }
    fn binding(mut self) -> Result<Vec<Supplied>, Diagnostic> {
        self.need(&Tok::ColonColon)?;
        if self.peek() != Some(&Tok::LParen) && self.name()? != "bind" { return Err(self.bad()); }
        self.need(&Tok::LParen)?;
        let mut items = Vec::new();
        if !self.eat(&Tok::RParen) {
            loop {
                if items.len() == CAP { return Err(self.bad()); }
                let name = self.name()?;
                self.need(&Tok::Assign)?;
                items.push(Supplied { name, value: self.literal()? });
                if !self.eat(&Tok::Comma) { break; }
            }
            self.need(&Tok::RParen)?;
        }
        self.need(&Tok::Eof)?;
        Ok(items)
    }
}

/// Returns a separate typed context in declaration order. Not a callable or
/// a checked declaration witness. Rust lexer trivia is deliberately retained.
pub fn prepare(schema_text: &str, binding_text: &str, ordinary: &[&str]) -> Result<Vec<Literal>, Diagnostic> {
    let fields = Parser::new(schema_text)?.schema()?;
    let items = Parser::new(binding_text)?.binding()?;
    materialize(&fields, &items, ordinary)
}

fn materialize(fields: &[Field], items: &[Supplied], ordinary: &[&str]) -> Result<Vec<Literal>, Diagnostic> {
    let schema: Vec<_> = fields.iter().map(|f| Slot { name: &f.name, ty: f.ty, has_default: f.default.is_some() }).collect();
    let supplied: Vec<_> = items.iter().map(|i| Item { name: &i.name, ty: i.value.ty() }).collect();
    let plan = build(&schema, &supplied, ordinary).map_err(|e| Diagnostic::new(Pos::default(), "E_METADATA_FRAGMENT", format!("{e:?}")))?;
    let mut values: Vec<Option<Literal>> = vec![None; fields.len()];
    for (i, &slot) in plan.source_to_slot().iter().enumerate() { values[slot] = Some(items[i].value.clone()); }
    for (i, f) in fields.iter().enumerate() {
        if plan.default_mask() & (1u32 << i) != 0 { values[i] = f.default.clone(); }
    }
    values.into_iter().map(|v| v.ok_or_else(|| Diagnostic::new(Pos::default(), "E_METADATA_FRAGMENT", "unfilled slot"))).collect()
}

/// Maximum number of static wrappers in this explicitly selected profile.
/// Each source binding site gets a distinct specialization; no identity
/// coalescing or runtime capture representation is attempted.
pub const MAX_STATIC_WRAPPERS: usize = 8;

/// One annotated scalar function and one main returning a bounded expression
/// of immediately invoked static bindings, direct calls with closed defaults,
/// and reusable local const aliases.
/// No general macro syntax, first-class/escaping function values, methods,
/// variadics or dynamic metadata.
/// Unsupported inputs return an error rather than falling back.
pub fn compile_closed_scalar(source: &str) -> Result<Vec<u8>, Diagnostic> {
    let typed = check_closed_scalar(source)?;
    let bytes = crate::wasm::emit(&typed);
    if bytes.len() > crate::wasm::MAX_OUTPUT {
        return Err(Diagnostic::new(Pos::default(), "E_METADATA_CLOSED", "generated module exceeds output cap"));
    }
    Ok(bytes)
}


/// Diagnostic view of the same checked scalar program emitted by Wasm.
/// Counts guest allocations on normal completion; not host allocation data.
pub fn compile_closed_scalar_with_census(source: &str) -> Result<(Vec<u8>, crate::allocation_census::Census), Diagnostic> {
    let typed = check_closed_scalar(source)?;
    let census = crate::allocation_census::from_checked(&typed)?;
    let bytes = crate::wasm::emit(&typed);
    if bytes.len() > crate::wasm::MAX_OUTPUT {
        return Err(Diagnostic::new(Pos::default(), "E_METADATA_CLOSED", "generated module exceeds output cap"));
    }
    Ok((bytes, census))
}

/// Explicit experimental ESM target. Shares all metadata admission, alias
/// resolution, ordinary signature and typed call-order checks with Wasm.
/// This does not change default compile_js admission or promise zero JS GC.
pub fn compile_closed_scalar_js(source: &str) -> Result<String, Diagnostic> {
    let typed = crate::build_config::with_javascript(|| check_closed_scalar(source))?;
    crate::js_scalar::emit(&typed)
}

// Compare the actual checked scalar tree with the parsed source tree. Only
// representable literal negation may fold; preserve all checked binary nodes,
// operand order, variable slots, and call arguments. A new checker rewrite
// needs an explicit refinement rule rather than an implicit shape match.
fn matches_scalar_tree(a: &crate::ast::Expr, t: &crate::check::TE, locals: &[&str],
    funcs: &[crate::check::TFunc], depth: usize) -> bool {
    use crate::ast::{BinOp, ExprKind, Type, UnOp};
    use crate::check::TExpr;
    if depth == 0 || t.ty != Type::Int { return false; }
    fn signed(e: &crate::ast::Expr, depth: usize) -> Option<i64> {
        if depth == 0 { return None; }
        match &e.kind {
            ExprKind::Int(Some(n)) => i64::try_from(*n).ok(),
            ExprKind::Unary(UnOp::Neg, x) if matches!(&x.kind, ExprKind::Int(None)) => Some(i64::MIN),
            ExprKind::Unary(UnOp::Neg, x) => signed(x, depth-1)?.checked_neg(),
            _ => None,
        }
    }
    match (&a.kind, &t.e) {
        (_, TExpr::I64(v)) => signed(a, depth) == Some(*v),
        (ExprKind::Var(n), TExpr::Local(i)) => locals.get(*i as usize).is_some_and(|s| *s == n),
        (ExprKind::Unary(UnOp::Neg, a), TExpr::Neg(t)) =>
            matches_scalar_tree(a,t,locals,funcs,depth-1),
        (ExprKind::Binary(op, al, ar), TExpr::Bin(typed_op, tl, tr))
            if op == typed_op && matches!(op,BinOp::Add|BinOp::Sub|BinOp::Mul) =>
            matches_scalar_tree(al,tl,locals,funcs,depth-1) && matches_scalar_tree(ar,tr,locals,funcs,depth-1),
        (ExprKind::Call(n, aa), TExpr::Call(i, ta)) =>
            funcs.get(*i as usize).is_some_and(|f| &f.name == n)
            && aa.len() == ta.len()
            && aa.iter().zip(ta).all(|(a,t)| matches_scalar_tree(a,t,locals,funcs,depth-1)),
        _ => false,
    }
}

fn check_closed_scalar(source: &str) -> Result<crate::check::TProgram, Diagnostic> {
    use crate::ast::{self, BindKind, Expr, ExprKind, Stmt, UnOp};
    use crate::check::{TE, TExpr, TStmt};
    const PREFIX: &str = "__atto_metadata_wrapper_v1_";
    let bad = || Diagnostic::new(Pos::default(), "E_METADATA_CLOSED", "unsupported closed scalar metadata program");
    if source.len() > 4096 { return Err(bad()); }
    let tokens = lex(source)?;
    // Reserve the entire generated namespace for this closed unit. No source
    // spelling (including a parameter or field) can collide with a wrapper.
    if tokens.iter().any(|t| matches!(&t.tok, Tok::Ident(s) if s.starts_with(PREFIX))) {
        return Err(bad());
    }
    let token = |i: usize| tokens.get(i).map(|t| &t.tok);
    let word = |i: usize| match token(i) { Some(Tok::Ident(s)) => Some(s.as_str()), _ => None };
    if token(0) != Some(&Tok::At) || word(1) != Some("bind") || token(2) != Some(&Tok::LParen) {
        return Err(bad());
    }
    let schema_end = tokens.iter().position(|t| t.tok == Tok::RParen).ok_or_else(bad)?;
    let fragment = |start: usize, end: usize| {
        let mut out = tokens[start..end].to_vec();
        out.push(Token { tok: Tok::Eof, pos: tokens[end - 1].pos });
        Parser { tokens: out, i: 0 }
    };
    let fields = fragment(0, schema_end + 1).schema()?;
    if word(schema_end + 1) != Some("fnc") { return Err(bad()); }
    let target = word(schema_end + 2).ok_or_else(bad)?.to_owned();
    if target == "main" || crate::check::reserved_top_level_function_name(&target) { return Err(bad()); }

    struct Site {
        pos: Pos, items: Vec<Supplied>, used: bool,
        // Name and exact declaration position of an optional local const alias.
        alias: Option<(String, Pos)>, declared: bool,
    }
    let mut sites = Vec::new();
    let mut ordinary: Vec<Token> = Vec::new();
    let mut i = schema_end + 1;
    while i < tokens.len() {
        match token(i) {
            Some(Tok::At) => return Err(bad()),
            Some(Tok::ColonColon) => {
                if sites.len() == MAX_STATIC_WRAPPERS || i == 0 || word(i - 1) != Some(target.as_str()) {
                    return Err(bad());
                }
                let end = (i + 1..tokens.len()).find(|&j| token(j) == Some(&Tok::RParen)).ok_or_else(bad)?;
                let items = fragment(i, end + 1).binding()?;
                let alias = if token(end + 1) == Some(&Tok::Semi) {
                    if i < 4 || word(i - 4) != Some("const") || token(i - 2) != Some(&Tok::Assign) {
                        return Err(bad());
                    }
                    let name = word(i - 3).ok_or_else(bad)?;
                    if name == target || name == "main" || crate::parser::is_reserved(name)
                        || crate::check::reserved_top_level_function_name(name)
                        || sites.iter().any(|s: &Site| s.alias.as_ref().is_some_and(|(n, _)| n == name)) {
                        return Err(bad());
                    }
                    // Retain a position-bound, ordinary parseable declaration
                    // marker. It can only be removed from the main prefix after
                    // the production parser verifies the exact statement shape.
                    let last: &mut Token = ordinary.last_mut().ok_or_else(bad)?;
                    if last.pos != tokens[i - 1].pos || last.tok != Tok::Ident(target.clone()) {
                        return Err(bad());
                    }
                    last.tok = Tok::Int(Some(0));
                    Some((name.to_owned(), tokens[i - 4].pos))
                } else if token(end + 1) == Some(&Tok::LParen) {
                    None
                } else { return Err(bad()); };
                sites.push(Site { pos: tokens[i - 1].pos, items, used: false, alias, declared: false });
                i = end + 1;
            }
            _ => { ordinary.push(tokens[i].clone()); i += 1; }
        }
    }
    let mut p = crate::parser::Parser::new(ordinary).parse_program()?;
    if p.funcs.len() != 2 || !p.classes.is_empty() || !p.enums.is_empty() || !p.actors.is_empty()
        || p.actor_interface.is_some() || !p.type_names.is_empty() || !p.array_types.is_empty() {
        return Err(bad());
    }
    if p.funcs[0].name != target || p.funcs[1].name != "main" || !p.funcs[1].params.is_empty()
        || p.funcs.iter().any(|f| f.ret != ast::Type::Int || f.is_generator || f.is_suspending
            || f.declared_effects.is_some() || f.params.iter().any(|a| a.ty != ast::Type::Int
                || a.mutable || a.omittable || a.none_default.is_some() || a.omission_default.is_some())) {
        return Err(bad());
    }
    if p.funcs[0].params.len() > CAP || fields.iter().any(|f| f.ty != Type::I64) { return Err(bad()); }
    let template = p.funcs[0].clone();
    let names: Vec<_> = template.params.iter().map(|a| a.name.as_str()).collect();
    let argc = names.len();
    fn scalar(e: &Expr, allowed: &[&str], budget: usize) -> bool {
        if budget == 0 { return false; }
        match &e.kind {
            ExprKind::Int(Some(n)) => *n <= i64::MAX as u64,
            ExprKind::Var(n) => allowed.contains(&n.as_str()),
            ExprKind::Unary(UnOp::Neg, v) => matches!(&v.kind, ExprKind::Int(None))
                || scalar(v, allowed, budget - 1),
            ExprKind::Binary(ast::BinOp::Add | ast::BinOp::Sub | ast::BinOp::Mul, l, r) =>
                scalar(l, allowed, budget - 1) && scalar(r, allowed, budget - 1),
            _ => false,
        }
    }
    let mut allowed = names.clone();
    allowed.extend(fields.iter().map(|f| f.name.as_str()));
    match template.body.as_slice() {
        [Stmt::Return(Some(e), _)] if scalar(e, &allowed, 32) => (),
        _ => return Err(bad()),
    }
    let wrapper_name = |i| format!("{PREFIX}{i}");
    // A const binding is admitted only as a complete declaration in main's
    // straight-line prefix. Ordinary declaration markers are never erased.
    let main_body = &mut p.funcs[1].body;
    let prefix_len = main_body.len().checked_sub(1).ok_or_else(bad)?;
    for stmt in &main_body[..prefix_len] {
        let Stmt::Bind { kind: BindKind::Const, name, ty: None, init, pos } = stmt else { return Err(bad()); };
        let Some(site) = sites.iter_mut().find(|s| !s.declared
            && s.alias.as_ref().is_some_and(|(n, p)| n == name && p == pos)
            && s.pos == init.pos && matches!(&init.kind, ExprKind::Int(Some(0)))) else { return Err(bad()); };
        if allowed.contains(&name.as_str()) { return Err(bad()); }
        site.declared = true;
    }
    if sites.iter().any(|s| s.alias.is_some() && !s.declared) { return Err(bad()); }
    let ret = main_body.pop().ok_or_else(bad)?;
    main_body.clear();
    main_body.push(ret);
    // Restrict alias references to literal source call sites, not synthetic
    // calls from pipeline desugaring or a value use of an alias.
    let direct_calls: Vec<_> = tokens.windows(2).filter_map(|w| {
        match (&w[0].tok, &w[1].tok) {
            (Tok::Ident(n), Tok::LParen) => Some((n.as_str(), w[0].pos)),
            _ => None,
        }
    }).collect();
    // A site can only authorize an actual matching AST call in main, once.
    // All ordinary arguments are checked and left in their original AST slots.
    #[allow(clippy::too_many_arguments)]
    fn rewrite(e: &mut Expr, target: &str, sites: &mut Vec<Site>, argc: usize,
        names: &impl Fn(usize) -> String, order: &mut Vec<usize>, direct_calls: &[(&str, Pos)], depth: usize) -> bool {
        if depth == 0 { return false; }
        match &mut e.kind {
            ExprKind::Call(name, args) if args.len() == argc
                && args.iter().all(|a| scalar(a, &[], 32)) => {
                let j = if name.as_str() == target {
                    if let Some(j) = sites.iter().position(|s| s.alias.is_none() && !s.used && s.pos == e.pos) {
                        Some(j)
                    } else if direct_calls.iter().any(|(n, p)| *n == target && *p == e.pos) {
                        // Direct invocation may use only complete closed defaults.
                        // Treat each lexical call as a bounded empty binding site;
                        // materialize below rejects any missing required slot.
                        if sites.len() == MAX_STATIC_WRAPPERS { return false; }
                        sites.push(Site { pos: e.pos, items: Vec::new(), used: false,
                            alias: None, declared: false });
                        Some(sites.len() - 1)
                    } else { None }
                } else if direct_calls.iter().any(|(n, p)| *n == name.as_str() && *p == e.pos) {
                    sites.iter().position(|s| s.declared && s.alias.as_ref().is_some_and(|(n, _)| n == name.as_str()))
                } else { None };
                let Some(j) = j else { return false; };
                if order.len() == 32 { return false; }
                sites[j].used = true;
                order.push(j);
                *name = names(j);
                true
            }
            ExprKind::Int(Some(n)) => *n <= i64::MAX as u64,
            ExprKind::Unary(UnOp::Neg, v) => matches!(&v.kind, ExprKind::Int(None))
                || rewrite(v, target, sites, argc, names, order, direct_calls, depth - 1),
            ExprKind::Binary(ast::BinOp::Add | ast::BinOp::Sub | ast::BinOp::Mul, l, r) =>
                rewrite(l, target, sites, argc, names, order, direct_calls, depth - 1)
                && rewrite(r, target, sites, argc, names, order, direct_calls, depth - 1),
            _ => false,
        }
    }
    let mut order = Vec::new();
    match p.funcs[1].body.as_mut_slice() {
        [Stmt::Return(Some(e), _)] => {
            if !rewrite(e, &target, &mut sites, argc, &wrapper_name, &mut order, &direct_calls, 32) { return Err(bad()); }
        }
        _ => return Err(bad()),
    }
    if sites.is_empty() || sites.iter().any(|s| !s.used) { return Err(bad()); }

    // Generate one private wrapper AST per static binding site. The source
    // template is never emitted unconfigured. Cloned parameter declarations
    // keep the exact original ordinary invocation shape.
    let mut wrappers = Vec::with_capacity(sites.len() + 1);
    let mut expected_contexts = Vec::with_capacity(sites.len());
    for (j, site) in sites.iter().enumerate() {
        let values = materialize(&fields, &site.items, &names)?;
        let mut wrapper = template.clone();
        wrapper.name = wrapper_name(j);
        let pos = wrapper.pos;
        let mut bindings = Vec::with_capacity(fields.len());
        let mut expected_context = Vec::with_capacity(fields.len());
        for (field, value) in fields.iter().zip(values) {
            let Literal::Int(v) = value else { return Err(bad()); };
            expected_context.push(v);
            let atom = Expr { kind: ExprKind::Int(if v == i64::MIN { None } else { Some(v.unsigned_abs()) }), pos };
            let init = if v < 0 { Expr { kind: ExprKind::Unary(UnOp::Neg, Box::new(atom)), pos } } else { atom };
            bindings.push(Stmt::Bind { kind: BindKind::Val, name: field.name.clone(), ty: Some(ast::Type::Int), init, pos });
        }
        bindings.append(&mut wrapper.body);
        wrapper.body = bindings;
        wrappers.push(wrapper);
        expected_contexts.push(expected_context);
    }
    wrappers.push(p.funcs.pop().ok_or_else(bad)?);
    p.funcs = wrappers;
    let typed = crate::check::check(&p)?;
    if typed.heap || typed.strings || typed.task_main || typed.guest_eh || typed.raise_tag || typed.catch_depth
        || !typed.imports.is_empty() || !typed.globals.is_empty() || !typed.actors.is_empty()
        || !typed.generators.is_empty() || !typed.tasks.is_empty() || !typed.data.is_empty()
        || typed.funcs.len() != sites.len() + 1 {
        return Err(bad());
    }
    // Verify each checked wrapper's initialization witness independently of
    // the AST generation: exactly the declared metadata locals, in schema
    // order, with the admitted constant values. No writes to ordinary slots.
    fn literal_value(e: &TE) -> Option<i64> {
        if e.ty != ast::Type::Int { return None; }
        match &e.e {
            TExpr::I64(v) => Some(*v),
            TExpr::Neg(v) if v.ty == ast::Type::Int => {
                match &v.e { TExpr::I64(n) => n.checked_neg(), _ => None }
            }
            _ => None,
        }
    }
    fn wrapper_expr(e: &TE, total: usize, depth: usize) -> bool {
        if depth == 0 || e.ty != ast::Type::Int { return false; }
        match &e.e {
            TExpr::I64(_) => true,
            TExpr::Local(i) => (*i as usize) < total,
            TExpr::Neg(v) => wrapper_expr(v, total, depth - 1),
            TExpr::Bin(ast::BinOp::Add | ast::BinOp::Sub | ast::BinOp::Mul, l, r) =>
                wrapper_expr(l, total, depth - 1) && wrapper_expr(r, total, depth - 1),
            _ => false,
        }
    }
    let mut indices = Vec::with_capacity(sites.len());
    for (j, expected) in expected_contexts.iter().enumerate() {
        let k = typed.funcs.iter().position(|f| f.name == wrapper_name(j)).ok_or_else(bad)?;
        if typed.funcs[k].params != vec![ast::Type::Int; argc] || typed.funcs[k].ret != ast::Type::Int { return Err(bad()); }
        let wrapper = &typed.funcs[k];
        if wrapper.locals != vec![ast::Type::Int; expected.len()]
            || wrapper.body.len() != expected.len() + 1 { return Err(bad()); }
        for (slot, (stmt, value)) in wrapper.body.iter().zip(expected).enumerate() {
            match stmt {
                TStmt::Set(i, expr) if *i as usize == argc + slot
                    && literal_value(expr) == Some(*value) => (),
                _ => return Err(bad()),
            }
        }
        match wrapper.body.last() {
            Some(TStmt::Return(Some(expr))) if wrapper_expr(expr, argc + expected.len(), 32) => {
                let [Stmt::Return(Some(original), _)] = template.body.as_slice() else { return Err(bad()); };
                if !matches_scalar_tree(original, expr, &allowed, &[], 32) { return Err(bad()); }
            },
            _ => return Err(bad()),
        }
        indices.push(k);
    }
    let main = typed.funcs.get(typed.main as usize).ok_or_else(bad)?;
    if main.name != "main" || !main.params.is_empty() { return Err(bad()); }
    fn typed_calls(e: &TE, indices: &[usize], argc: usize, order: &mut Vec<usize>, depth: usize) -> bool {
        if depth == 0 || e.ty != ast::Type::Int { return false; }
        match &e.e {
            TExpr::I64(_) => true,
            TExpr::Neg(v) => typed_calls(v, indices, argc, order, depth - 1),
            TExpr::Bin(ast::BinOp::Add | ast::BinOp::Sub | ast::BinOp::Mul, l, r) =>
                typed_calls(l, indices, argc, order, depth - 1) && typed_calls(r, indices, argc, order, depth - 1),
            TExpr::Call(i, args) if args.len() == argc => {
                let Some(j) = indices.iter().position(|k| *k == *i as usize) else { return false; };
                // Arguments may contain checked arithmetic, never another call.
                let mut inner = Vec::new();
                if !args.iter().all(|a| typed_calls(a, &[], argc, &mut inner, depth - 1)) { return false; }
                order.push(j);
                true
            }
            _ => false,
        }
    }
    let mut actual = Vec::new();
    match main.body.as_slice() {
        [TStmt::Return(Some(te))] if typed_calls(te, &indices, argc, &mut actual, 32) => (),
        _ => return Err(bad()),
    }
    if actual != order { return Err(bad()); }
    let [Stmt::Return(Some(source_main), _)] = p.funcs.last().ok_or_else(bad)?.body.as_slice() else { return Err(bad()); };
    let [TStmt::Return(Some(checked_main))] = main.body.as_slice() else { return Err(bad()); };
    if !matches_scalar_tree(source_main, checked_main, &[], &typed.funcs, 32) { return Err(bad()); }
    crate::actor_stack_bound::verify(&typed)?;
    // Check the entire reachable checked scalar program, not just its
    // module resource flags. An unknown allocation/effect node fails closed.
    let census = crate::allocation_census::from_checked(&typed)?;
    if census.heap_enabled || census.bytes != 0 || !census.allocations.is_empty() {
        return Err(bad());
    }
    Ok(typed)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn structural_witness_rejects_changed_slots_and_operands() {
        use crate::ast::{BinOp, Expr, ExprKind, Type};
        use crate::check::{TE,TExpr};
        let var=|n:&str| Expr{kind:ExprKind::Var(n.into()),pos:Pos::default()};
        let src=Expr{kind:ExprKind::Binary(BinOp::Sub,Box::new(var("x")),Box::new(var("bias"))),pos:Pos::default()};
        let local=|i| Box::new(TE{e:TExpr::Local(i),ty:Type::Int});
        let typed=|op,a,b| TE{e:TExpr::Bin(op,local(a),local(b)),ty:Type::Int};
        let slots=["x","bias"];
        assert!(matches_scalar_tree(&src,&typed(BinOp::Sub,0,1),&slots,&[],32));
        for invalid in [typed(BinOp::Sub,1,0),typed(BinOp::Add,0,1),typed(BinOp::Sub,0,0),typed(BinOp::Sub,0,2)] {
            assert!(!matches_scalar_tree(&src,&invalid,&slots,&[],32));
        }
    }
    #[test]
    fn fragments() {
        let schema = "@bind(int count ?= 9, bool active ?= true, string label ?= \"base\")";
        let want = vec![Literal::Int(42), Literal::Bool(false), Literal::String("base".into())];
        for text in ["::(count=42,active=false)", "::bind(active=false,count=42)"] {
            assert_eq!(prepare(schema, text, &["args"]).unwrap(), want);
        }
        for text in ["::(count=1,count=2)", "::(args=1)", "::(self=1)", "::(count=true)", "::(count=9223372036854775808)", "::(count=1+2)", "::(count:1)", "::(count=1,)", "::(count=1)(2)", "::binding(count=1)"] {
            assert!(prepare(schema, text, &["args"]).is_err(), "{text}");
        }
        assert!(prepare("@bind(int args ?= 0)", "::()", &["args"]).is_err());
        assert!(prepare("@bind(int count)", "::()", &["args"]).is_err());
        assert_eq!(prepare("@bind(int count)", "::(count=-9223372036854775808)", &[]).unwrap(), vec![Literal::Int(i64::MIN)]);
        assert_eq!(prepare("@bind(int count ?= -9223372036854775808)", "::()", &[]).unwrap(), vec![Literal::Int(i64::MIN)]);
        assert!(prepare("@bind(int count)", "::(count=9223372036854775808)", &[]).is_err());
        assert!(prepare("@bind(int return ?= 1)", "::()", &[]).is_err());
    }
}
