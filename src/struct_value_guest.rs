//! Bounded executable attached-struct profile: distinct file-local nominal owners,
//! scalar fields and parameters, readonly returns and bounded mutable methods,
//! straight-line main. Values live in independent typed scalar locals.
//! Never use the identity-bearing class ABI or an interpreter.
use crate::{ast::*, parser::{Parser, StructWithTarget, MAX_PARAMS}, lexer::Token, Diagnostic, Pos};
use std::collections::{BTreeMap, BTreeSet};
use crate::parser::{attached_arguments, omitted_slots};
use crate::parser::attached_options::{Input, SlotDefaults};

type R<T> = Result<T, Diagnostic>;
type Slots = BTreeMap<String, String>;

// Bound compiler-generated AST growth before cloning constructor/mutator
// bodies at call sites. A small source must not amplify into unbounded
// compiler memory or work. The existing checker/emitter limits remain in force.
const MAX_STRUCT_EXPANSION_NODES: usize = 65_536;

fn expression_cost(e: &Expr) -> usize {
    let children = match &e.kind {
        ExprKind::Unary(_, a) => expression_cost(a),
        ExprKind::Binary(_, a, b) => expression_cost(a).saturating_add(expression_cost(b)),
        ExprKind::Ternary(a, b, c) => expression_cost(a).saturating_add(expression_cost(b))
            .saturating_add(expression_cost(c)),
        ExprKind::Member(base, _) => expression_cost(base),
        _ => 0,
    };
    1usize.saturating_add(children)
}

fn body_cost(body: &[Stmt]) -> usize {
    body.iter().fold(0usize, |sum, stmt| {
        let children = match stmt {
            Stmt::FieldAssign { target, value, .. } =>
                expression_cost(target).saturating_add(expression_cost(value)),
            Stmt::If { arms, otherwise, .. } => arms.iter().fold(
                otherwise.as_ref().map_or(0, |b| body_cost(b)), |n, (cond, b)|
                n.saturating_add(expression_cost(cond)).saturating_add(body_cost(b))),
            Stmt::Return(Some(e), _) => expression_cost(e),
            _ => 0,
        };
        sum.saturating_add(1).saturating_add(children)
    })
}

fn charge_expansion(used: &mut usize, extra: usize, pos: Pos) -> R<()> {
    let next = used.saturating_add(extra);
    if next > MAX_STRUCT_EXPANSION_NODES {
        return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "attached struct expansion node budget exceeded"));
    }
    *used = next;
    Ok(())
}

fn denied(pos: Pos, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(pos, "E_UNSUPPORTED", message)
}
fn variable(name: &str, pos: Pos) -> Expr {
    Expr { kind: ExprKind::Var(name.to_owned()), pos }
}
fn binding(name: String, ty: Type, init: Expr, pos: Pos) -> Stmt {
    Stmt::Bind { kind: BindKind::Val, name, ty: Some(ty), init, pos }
}
fn field_binding(name: String, ty: Type, init: Expr, pos: Pos, writable: bool) -> Stmt {
    Stmt::Bind { kind: if writable { BindKind::Let } else { BindKind::Val },
        name, ty: Some(ty), init, pos }
}
fn internal(kind: &str, index: usize, slot: usize) -> String {
    // '$' cannot appear in a source identifier, so source cannot capture or
    // call compiler-generated local and method symbols.
    format!("$struct_{kind}_{index}_{slot}")
}

// A constructor or method expression may only read a scalar parameter or
// a proved initialized self field. No self escape, dynamic call, ownership
// operation, allocation, closure, effect, unchecked projection or mutation.
fn member_expr(e: &Expr, params: &Slots, fields: &Slots) -> R<Expr> {
    let pos = e.pos;
    let kind = match &e.kind {
        ExprKind::Int(n) => ExprKind::Int(*n),
        ExprKind::Bool(b) => ExprKind::Bool(*b),
        ExprKind::Var(n) => return params.get(n).map(|s| variable(s, pos))
            .ok_or_else(|| denied(pos, "unbound scalar member parameter")),
        ExprKind::Member(base, name) if matches!(&base.kind, ExprKind::SelfRef) => {
            return fields.get(name).map(|s| variable(s, pos))
                .ok_or_else(|| denied(pos, "unknown or uninitialized struct field"));
        }
        ExprKind::Unary(op, a) => ExprKind::Unary(*op, Box::new(member_expr(a, params, fields)?)),
        ExprKind::Binary(op, a, b) => ExprKind::Binary(*op,
            Box::new(member_expr(a, params, fields)?), Box::new(member_expr(b, params, fields)?)),
        ExprKind::Ternary(c, a, b) => ExprKind::Ternary(
            Box::new(member_expr(c, params, fields)?), Box::new(member_expr(a, params, fields)?),
            Box::new(member_expr(b, params, fields)?)),
        // A parameter named Integer shadows the intrinsic.
        ExprKind::MethodCall(base, name, _) if e.integer_operation().is_some()
            && !params.contains_key("Integer") => {
            let (a, b) = e.integer_operation().unwrap();
            ExprKind::MethodCall(base.clone(), name.clone(),
                vec![member_expr(a, params, fields)?, member_expr(b, params, fields)?])
        }
        _ => return Err(denied(pos, "attached member requires a closed scalar expression")),
    };
    Ok(Expr { kind, pos })
}

// Scratch slots are compiler-private scalars, never published as a value
// before the parser's definite-initialization proof and this independent
// lowering check agree. Every branch runs normally; no initializer is
// duplicated or speculatively evaluated.
fn constructor_block(
    body: &[Stmt], params: &Slots, slots: &Slots, initialized: &mut Slots,
    out: &mut Vec<Stmt>, pos: Pos,
) -> R<()> {
    for stmt in body {
        match stmt {
            Stmt::FieldAssign { target, field, value, pos: at, .. }
                if matches!(&target.kind, ExprKind::SelfRef) => {
                let slot = slots.get(field).ok_or_else(|| denied(*at, "unknown constructor field"))?;
                if initialized.contains_key(field) {
                    return Err(denied(*at, "duplicate constructor initialization"));
                }
                let value = member_expr(value, params, initialized)?;
                out.push(Stmt::Assign { name: slot.clone(), value, pos: *at });
                initialized.insert(field.clone(), slot.clone());
            }
            Stmt::If { arms, otherwise, pos: at } => {
                let mut lowered = Vec::new();
                let mut joined = None;
                for (condition, branch) in arms {
                    let condition = member_expr(condition, params, initialized)?;
                    let mut state = initialized.clone();
                    let mut statements = Vec::new();
                    constructor_block(branch, params, slots, &mut state, &mut statements, *at)?;
                    if joined.as_ref().is_some_and(|prior| prior != &state) {
                        return Err(denied(*at, "constructor branch states differ"));
                    }
                    joined = Some(state);
                    lowered.push((condition, statements));
                }
                let mut state = initialized.clone();
                let other = if let Some(branch) = otherwise {
                    let mut statements = Vec::new();
                    constructor_block(branch, params, slots, &mut state, &mut statements, *at)?;
                    Some(statements)
                } else { None };
                if joined.as_ref().is_some_and(|prior| prior != &state) {
                    return Err(denied(*at, "constructor fallthrough states differ"));
                }
                *initialized = state;
                out.push(Stmt::If { arms: lowered, otherwise: other, pos: *at });
            }
            _ => return Err(denied(pos, "unsupported constructor control flow")),
        }
    }
    Ok(())
}

fn mutating_statements(m: &Method, fields: &Slots, params: &Slots) -> R<Vec<Stmt>> {
    let mut out = Vec::new();
    for (index, stmt) in m.body.iter().enumerate() {
        match stmt {
            Stmt::FieldAssign { target, field, value, pos, .. }
                if matches!(&target.kind, ExprKind::SelfRef) => {
                let local = fields.get(field).ok_or_else(|| denied(*pos, "unknown mutable receiver field"))?;
                out.push(Stmt::Assign { name: local.clone(), value: member_expr(value, params, fields)?, pos: *pos });
            }
            Stmt::Return(None, _) if index + 1 == m.body.len() => {}
            _ => return Err(denied(m.pos, "mutable method requires closed scalar self assignments and optional final void return")),
        }
    }
    Ok(out)
}


type LeafPlan = Vec<(String, Type)>;

// Logical scalar slots only. No physical memory ABI is claimed.
fn nominal_owner(ty: Type, names: &[(String, Pos)], decls: &[StructWithTarget], pos: Pos) -> R<usize> {
    let Type::Named(index) = ty else { return Err(denied(pos, "expected nominal field type")); };
    let (name, _) = names.get(index as usize).ok_or_else(|| denied(pos, "unknown nominal type index"))?;
    decls.iter().position(|d| &d.name == name)
        .ok_or_else(|| Diagnostic::new(pos, "E_TYPE", "unknown attached nominal type"))
}
fn layout_for(owner: usize, decls: &[StructWithTarget], names: &[(String, Pos)],
    visiting: &mut [bool], cache: &mut [Option<LeafPlan>]) -> R<LeafPlan> {
    let d = &decls[owner];
    if visiting[owner] {
        return Err(Diagnostic::new(d.pos, "E_STRUCT_LAYOUT_CYCLE", "recursive by-value nominal layout"));
    }
    if let Some(plan) = &cache[owner] { return Ok(plan.clone()); }
    visiting[owner] = true;
    let mut plan = Vec::new();
    for (field, ty) in &d.fields {
        if matches!(ty, Type::Int | Type::Bool) {
            plan.push((field.clone(), *ty));
        } else {
            let child = nominal_owner(*ty, names, decls, d.pos)?;
            let leaves = layout_for(child, decls, names, visiting, cache)?;
            for (name, leaf) in leaves {
                plan.push((format!("{field}.{name}"), leaf));
            }
        }
        if plan.len() > MAX_PARAMS {
            return Err(Diagnostic::new(d.pos, "E_SOURCE_LIMIT", "nested nominal scalar slot budget exceeded"));
        }
    }
    visiting[owner] = false;
    cache[owner] = Some(plan.clone());
    Ok(plan)
}

// A projection path is built only from typed AST member nodes, not source rewriting.
fn projection(e: &Expr) -> Option<(Expr, String)> {
    match &e.kind {
        ExprKind::SelfRef | ExprKind::Var(_) => Some((e.clone(), String::new())),
        ExprKind::Member(base, field) => {
            let (root, path) = projection(base)?;
            Some((root, if path.is_empty() { field.clone() } else { format!("{path}.{field}") }))
        }
        _ => None,
    }
}
fn flatten_expr(e: &Expr) -> R<Expr> {
    let pos = e.pos;
    let kind = match &e.kind {
        ExprKind::Member(_, _) => {
            let (root, path) = projection(e).ok_or_else(|| denied(pos, "invalid nested projection"))?;
            match root.kind {
                ExprKind::SelfRef => ExprKind::Member(Box::new(root), path),
                ExprKind::Var(name) => ExprKind::Var(format!("{name}.{path}")),
                _ => return Err(denied(pos, "invalid nested projection root")),
            }
        }
        ExprKind::Unary(op, a) => ExprKind::Unary(*op, Box::new(flatten_expr(a)?)),
        ExprKind::Binary(op, a, b) => ExprKind::Binary(*op, Box::new(flatten_expr(a)?), Box::new(flatten_expr(b)?)),
        ExprKind::Ternary(c, a, b) => ExprKind::Ternary(Box::new(flatten_expr(c)?), Box::new(flatten_expr(a)?), Box::new(flatten_expr(b)?)),
        ExprKind::Int(_) | ExprKind::Bool(_) | ExprKind::Var(_) => e.kind.clone(),
        _ => return Err(denied(pos, "nested member expression must be a closed scalar expression")),
    };
    Ok(Expr { kind, pos })
}

fn flatten_declarations(source: &[StructWithTarget], names: &[(String, Pos)]) -> R<Vec<StructWithTarget>> {
    let mut visiting = vec![false; source.len()];
    let mut cache = vec![None; source.len()];
    let plans = (0..source.len()).map(|i| layout_for(i, source, names, &mut visiting, &mut cache))
        .collect::<R<Vec<_>>>()?;
    let mut result = source.to_vec();
    for (owner, d) in result.iter_mut().enumerate() {
        let original = &source[owner];
        d.fields = plans[owner].clone();
        for ((_, ctor), defaults) in d.constructors.iter_mut().zip(&d.ctor_defaults) {
            let nested = original.fields.iter().any(|(_, t)| matches!(t, Type::Named(_)))
                || ctor.params.iter().any(|p| matches!(p.ty, Type::Named(_)));
            if !nested { continue; }
            let orig_params = ctor.params.clone();
            let mut flat_params = Vec::new();
            for p in &orig_params {
                if p.mutable || p.receives.is_some() { return Err(denied(p.pos, "mutable constructor parameter outside nested value profile")); }
                if matches!(p.ty, Type::Int | Type::Bool) { flat_params.push(p.clone()); }
                else {
                    let child = nominal_owner(p.ty, names, source, p.pos)?;
                    for (leaf, ty) in &plans[child] {
                        flat_params.push(Param { omittable: false, name: format!("{}.{leaf}", p.name), ty: *ty, mutable: false, none_default: None, receives: None, omission_default: None, pos: p.pos });
                    }
                }
                if flat_params.len() > MAX_PARAMS { return Err(denied(p.pos, "nested constructor scalar parameter budget exceeded")); }
            }
            // A fieldless product has no scalar leaves. Check whole-field
            // assignment before flattening so its initialization cannot vanish.
            let mut assigned = BTreeSet::new();
            let mut body = Vec::new();
            for stmt in &ctor.body {
                let Stmt::FieldAssign { target, field, value, arrow, pos } = stmt else {
                    return Err(denied(ctor.pos, "nested constructor requires straight-line whole-field initialization"));
                };
                if !matches!(&target.kind, ExprKind::SelfRef) { return Err(denied(*pos, "nested constructor must initialize whole fields")); }
                if !assigned.insert(field) {
                    return Err(Diagnostic::new(*pos, "E_STRUCT_INIT", "duplicate whole-field initialization"));
                }
                let (_, ty) = original.fields.iter().find(|(n, _)| n == field)
                    .ok_or_else(|| Diagnostic::new(*pos, "E_STRUCT_INIT", "unknown struct field"))?;
                if matches!(ty, Type::Int | Type::Bool) {
                    body.push(Stmt::FieldAssign { target: target.clone(), field: field.clone(), value: flatten_expr(value)?, arrow: *arrow, pos: *pos });
                } else {
                    let ExprKind::Var(param) = &value.kind else { return Err(denied(*pos, "nested field requires an exact nominal constructor parameter")); };
                    let p = orig_params.iter().find(|p| &p.name == param).ok_or_else(|| denied(*pos, "unknown nested constructor parameter"))?;
                    let child = nominal_owner(*ty, names, source, *pos)?;
                    if nominal_owner(p.ty, names, source, *pos)? != child {
                        return Err(Diagnostic::new(*pos, "E_TYPE", "nested field nominal identity mismatch"));
                    }
                    for (leaf, _) in &plans[child] {
                        body.push(Stmt::FieldAssign { target: target.clone(), field: format!("{field}.{leaf}"),
                            value: variable(&format!("{param}.{leaf}"), value.pos), arrow: *arrow, pos: *pos });
                    }
                }
            }
            if assigned.len() != original.fields.len() {
                return Err(Diagnostic::new(ctor.pos, "E_STRUCT_INIT", "missing whole-field initialization"));
            }
            // Keep logical Option indices stable across nominal expansion.
            // Tags are appended after every product leaf in both proof and emission.
            let physical = defaults.physical(&flat_params, ctor.pos)?;
            Parser::prove_struct_constructor(&d.fields, &physical, &body, ctor.pos)?;
            ctor.params = flat_params;
            ctor.body = body;
        }
        if original.fields.iter().any(|(_, t)| matches!(t, Type::Named(_))) {
            for m in &mut d.methods {
                let mut body = Vec::new();
                for stmt in &m.body {
                    body.push(match stmt {
                        Stmt::Return(Some(e), at) => Stmt::Return(Some(flatten_expr(e)?), *at),
                        Stmt::Return(None, at) => Stmt::Return(None, *at),
                        Stmt::FieldAssign { target, field, value, arrow, pos } => {
                            let (root, path) = projection(target).ok_or_else(|| denied(*pos, "invalid nested mutable projection"))?;
                            if !matches!(&root.kind, ExprKind::SelfRef) { return Err(denied(*pos, "nested writes require self")); }
                            let field = if path.is_empty() { field.clone() } else { format!("{path}.{field}") };
                            Stmt::FieldAssign { target: root, field, value: flatten_expr(value)?, arrow: *arrow, pos: *pos }
                        }
                        _ => return Err(denied(m.pos, "nested method requires closed scalar reads or writes")),
                    });
                }
                m.body = body;
            }
        }
        for ((_, c), defaults) in d.constructors.iter_mut().zip(&d.ctor_defaults) {
            if defaults.has_options() { c.params = defaults.physical(&c.params, c.pos)?; }
        }
    }
    Ok(result)
}

struct MethodEntry {
    function: String,
    arity: usize,
    parameter_types: Vec<Type>,
    defaults: SlotDefaults,
    result: Type,
    mutable_index: Option<usize>,
}
struct LocalValue {
    owner: usize,
    fields: Vec<String>,
    writable: bool,
}
struct MainLower<'a> {
    // Key by resolved function identity and the lexical-to-formal permutation.
    // Values are always evaluated by the caller, never captured by an adapter.
    adapters: std::cell::RefCell<BTreeMap<(String, Vec<usize>), Func>>,
    decls: &'a [StructWithTarget],
    source_decls: &'a [StructWithTarget],
    methods: &'a BTreeMap<(usize, String, usize), Vec<MethodEntry>>,
    type_names: &'a [(String, Pos)],
    writable_bindings: &'a [Pos],
    names: BTreeSet<String>,
    scalars: BTreeMap<String, Type>,
    values: BTreeMap<String, LocalValue>,
    next: usize,
    expansion_nodes: usize,
}

impl MainLower<'_> {
    // Resolve overloads by exact static scalar types; this is not a
    // coercion or evaluation pass. The ordinary typed compiler still
    // independently validates every emitted expression and argument.
    fn option_input<'e>(&self, arg: &'e Expr) -> (Input, Option<&'e Expr>) {
        match &arg.kind {
            ExprKind::Var(n) if n == "None" && !self.scalars.contains_key(n) && !self.values.contains_key(n)
                => (Input::None, None),
            ExprKind::Call(n, args) if n == "Some" && args.len() == 1
                && !self.scalars.contains_key(n) && !self.values.contains_key(n)
                => (Input::Some, Some(&args[0])),
            _ => (Input::Plain, Some(arg)),
        }
    }

    fn select_method(&self, owner: usize, name: &str, source: &[Expr], pos: Pos) -> R<(&MethodEntry, Vec<Expr>, Vec<usize>)> {
        let family = self.decls[owner].methods.iter().filter(|m| m.name == name).map(|m| m.params.as_slice());
        let (mut slots, values) = attached_arguments(source, family, pos,
            |n| self.scalars.contains_key(n) || self.values.contains_key(n))?;
        let mut inputs = Vec::new();
        let mut args = Vec::new();
        for value in values {
            let (input, payload) = self.option_input(value);
            inputs.push(input);
            args.push(match payload {
                Some(e) => self.expr(e)?,
                None => Expr { kind: ExprKind::Bool(false), pos: value.pos },
            });
        }
        let types = args.iter().map(|arg| self.scalar_type(arg)).collect::<R<Vec<_>>>()?;
        let mut arity = false;
        let candidates = self.methods.range((owner, name.to_owned(), source.len())..=(owner, name.to_owned(), MAX_PARAMS))
            .flat_map(|(_, entries)| entries).filter_map(|entry| {
                let missing = omitted_slots(&slots, entry.parameter_types.len(), &entry.defaults)?;
                arity = true;
                slots.iter().zip(&types).zip(&inputs).all(|((&i, ty), &input)|
                    entry.defaults.accepts(i, entry.parameter_types[i], *ty, input))
                    .then_some(((entry, missing), types.len() == entry.parameter_types.len()))
            });
        let (entry, missing) = crate::parser::attached_overload(candidates, pos, "method")?
            .ok_or_else(|| Diagnostic::new(pos, if arity { "E_TYPE" } else { "E_ARITY" },
                if arity { "method argument type mismatch" } else { "missing argument or invalid method arity" }))?;
        for slot in missing {
            args.push(entry.defaults.values.get(&slot).ok_or_else(|| denied(pos, "missing method default"))?.clone());
            slots.push(slot);
        }
        let flags = entry.defaults.materialize(&slots, &inputs, pos, |i, e| args[i] = e)?;
        slots.extend(args.len()..args.len() + flags.len());
        args.extend(flags);
        Ok((entry, args, slots))
    }

    // An expression cannot hoist arguments across a conditional or another
    // effect. Call a private adapter in source order, and permute only the
    // already-evaluated scalar parameters in its body.
    fn method_target(&self, owner: usize, entry: &MethodEntry, slots: &[usize], pos: Pos) -> R<String> {
        if slots.iter().copied().eq(0..slots.len()) { return Ok(entry.function.clone()); }
        let fields = &self.decls[owner].fields;
        let mut adapters = self.adapters.borrow_mut();
        let key = (entry.function.clone(), slots.to_vec());
        if let Some(existing) = adapters.get(&key) {
            return Ok(existing.name.clone());
        }
        if adapters.len() >= 64 {
            return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "named method adapter budget"));
        }
        let idx = adapters.len();
        let name = internal("adapter", idx, 0);
        let mut params = Vec::new();
        let mut actual = Vec::new();
        let order = (0..fields.len()).chain(slots.iter().map(|i| i + fields.len()));
        for slot in order {
            let ty = if slot < fields.len() {
                fields[slot].1
            } else if slot < entry.arity {
                // Trailing slots are compiler-private presence and omission bits.
                entry.parameter_types.get(slot - fields.len()).copied().unwrap_or(Type::Bool)
            } else {
                return Err(denied(pos, "invalid method adapter slot"));
            };
            params.push(Param { name: internal("slot", idx, slot), ty, mutable: false,
                none_default: None, receives: None, omission_default: None, omittable: false, pos });
        }
        for slot in 0..entry.arity { actual.push(variable(&internal("slot", idx, slot), pos)); }
        let call = Expr { kind: ExprKind::Call(entry.function.clone(), actual), pos };
        adapters.insert(key, Func { name: name.clone(), pos, is_generator: false, is_suspending: false, is_pure: false, declared_effects: None, params,
            ret: entry.result, body: vec![Stmt::Return(Some(call), pos)] });
        Ok(name)
    }

    fn scalar_type(&self, e: &Expr) -> R<Type> {
        let invalid = || Diagnostic::new(e.pos, "E_TYPE", "expected a well-typed scalar argument");
        match &e.kind {
            ExprKind::Int(_) => Ok(Type::Int),
            ExprKind::Bool(_) => Ok(Type::Bool),
            ExprKind::Var(n) => self.scalars.get(n).copied().ok_or_else(invalid),
            ExprKind::Unary(op, a) => match (op, self.scalar_type(a)?) {
                (UnOp::Neg | UnOp::Plus | UnOp::BitNot, Type::Int) => Ok(Type::Int),
                (UnOp::Not, Type::Bool) => Ok(Type::Bool),
                _ => Err(invalid()),
            },
            ExprKind::Binary(op, a, b) => {
                let (a, b) = (self.scalar_type(a)?, self.scalar_type(b)?);
                match (op, a, b) {
                    (BinOp::Div, Type::Int, Type::Int) => Ok(Type::Float),
                    (BinOp::Add | BinOp::Sub | BinOp::Mul |
                     BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor |
                     BinOp::Shl | BinOp::LShr | BinOp::AShr, Type::Int, Type::Int) => Ok(Type::Int),
                    (BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge, Type::Int, Type::Int) => Ok(Type::Bool),
                    (BinOp::Eq | BinOp::Ne, Type::Int, Type::Int) |
                    (BinOp::Eq | BinOp::Ne | BinOp::And | BinOp::Or, Type::Bool, Type::Bool) => Ok(Type::Bool),
                    _ => Err(invalid()),
                }
            }
            ExprKind::Ternary(cond, yes, no) => {
                let (c, y, n) = (self.scalar_type(cond)?, self.scalar_type(yes)?, self.scalar_type(no)?);
                if c == Type::Bool && y == n { Ok(y) } else { Err(invalid()) }
            }
            ExprKind::MethodCall(..) => match e.integer_operation() {
                Some((a, b)) if self.scalar_type(a)? == Type::Int && self.scalar_type(b)? == Type::Int => Ok(Type::Int),
                _ => Err(invalid()),
            },
            ExprKind::Call(name, _) => self.methods.values().flatten()
                .find(|entry| &entry.function == name).map(|entry| entry.result)
                .ok_or_else(invalid),
            _ => Err(invalid()),
        }
    }

    fn expr(&self, e: &Expr) -> R<Expr> {
        let pos = e.pos;
        let kind = match &e.kind {
            ExprKind::Int(n) => ExprKind::Int(*n),
            ExprKind::Bool(b) => ExprKind::Bool(*b),
            ExprKind::Var(n) if self.scalars.contains_key(n) => ExprKind::Var(n.clone()),
            ExprKind::Member(_, _) => {
                let (root, field) = projection(e)
                    .ok_or_else(|| denied(pos, "invalid scalar projection"))?;
                let ExprKind::Var(local) = &root.kind else {
                    return Err(denied(pos, "field read requires a named local struct"));
                };
                let value = self.values.get(local).ok_or_else(||
                    Diagnostic::new(pos, "E_TYPE", "unknown struct receiver"))?;
                let slot = self.decls[value.owner].fields.iter().position(|(n, _)| n == &field)
                    .and_then(|i| value.fields.get(i))
                    .ok_or_else(|| Diagnostic::new(pos, "E_TYPE", "unknown scalar field"))?;
                ExprKind::Var(slot.clone())
            }
            ExprKind::Unary(op, a) => ExprKind::Unary(*op, Box::new(self.expr(a)?)),
            ExprKind::Binary(op, a, b) => ExprKind::Binary(*op, Box::new(self.expr(a)?),
                Box::new(self.expr(b)?)),
            ExprKind::Ternary(c, a, b) => ExprKind::Ternary(Box::new(self.expr(c)?),
                Box::new(self.expr(a)?), Box::new(self.expr(b)?)),
            // A local value named Integer shadows the intrinsic.
            ExprKind::MethodCall(base, name, _) if e.integer_operation().is_some()
                && !self.values.contains_key("Integer") => {
                let (a, b) = e.integer_operation().unwrap();
                ExprKind::MethodCall(base.clone(), name.clone(), vec![self.expr(a)?, self.expr(b)?])
            }
            ExprKind::MethodCall(base, name, args) => {
                let ExprKind::Var(owner) = &base.kind else {
                    return Err(denied(pos, "attached method requires a named initialized local struct"));
                };
                let value = self.values.get(owner).ok_or_else(||
                    denied(pos, "method receiver is not a local value of the declared nominal struct"))?;
                let (method, lowered, slots) = self.select_method(value.owner, name, args, pos)?;
                if value.fields.len() + lowered.len() != method.arity {
                    return Err(denied(pos, "ambiguous or invalid flattened method signature"));
                }
                if method.mutable_index.is_some() {
                    return Err(denied(pos, "mutable struct method is a standalone void statement"));
                }
                let mut actual: Vec<_> = value.fields.iter().map(|s| variable(s, pos)).collect();
                actual.extend(lowered);
                ExprKind::Call(self.method_target(value.owner, method, &slots, pos)?, actual)
            }
            _ => return Err(denied(pos, "scalar struct profile does not admit this expression or value escape")),
        };
        Ok(Expr { kind, pos })
    }

    fn construct(&mut self, owner: usize, name: &str, args: &[Expr], pos: Pos, out: &mut Vec<Stmt>) -> R<()> {
        let decl = &self.decls[owner];
        let writable = self.writable_bindings.contains(&pos);
        // Select by original nominal identities before expanding any scalar slots.
        let original = &self.source_decls[owner];
        let (mut slots, values) = attached_arguments(args,
            original.constructors.iter().map(|(_, c)| c.params.as_slice()), pos,
            |n| self.scalars.contains_key(n) || self.values.contains_key(n))?;
        let mut actual = Vec::new();
        let mut inputs = Vec::new();
        for arg in values {
            let (input, payload) = self.option_input(arg);
            inputs.push(input);
            if input != Input::Plain {
                let e = match payload {
                    Some(e) => self.expr(e)?,
                    None => Expr { kind: ExprKind::Bool(false), pos: arg.pos },
                };
                actual.push((None, Some(self.scalar_type(&e)?), vec![e]));
                continue;
            }
            if let ExprKind::Call(callee, items) = &arg.kind {
                if let Some(n) = callee.strip_prefix(crate::parser::STRUCT_SHAPE_PREFIX) {
                    let child = self.source_decls.iter().position(|d| d.name == n)
                        .ok_or_else(|| Diagnostic::new(arg.pos, "E_TYPE", "unknown shape argument owner"))?;
                    actual.push((Some(child), None, self.shape_leaves(child, items, arg.pos)?));
                    continue;
                }
            }
            if let ExprKind::Var(n) = &arg.kind {
                if let Some(v) = self.values.get(n) {
                    actual.push((Some(v.owner), None, v.fields.iter().map(|f| variable(f, arg.pos)).collect::<Vec<_>>()));
                    continue;
                }
            }
            let e = self.expr(arg)?;
            let ty = self.scalar_type(&e)?;
            actual.push((None, Some(ty), vec![e]));
        }
        let mut candidates = Vec::new();
        let mut same_arity = false;
        for (i, (_, c)) in original.constructors.iter().enumerate() {
            if c.params.len() < args.len() { continue; }
            let Some(missing) = omitted_slots(&slots, c.params.len(), &original.ctor_defaults[i]) else { continue; };
            same_arity = true;
            let mut compatible = true;
            for ((&slot, (owner, ty, _)), &input) in slots.iter().zip(&actual).zip(&inputs) {
                let p = &c.params[slot];
                compatible &= match p.ty {
                    Type::Named(_) => *owner == Some(nominal_owner(p.ty, self.type_names, self.source_decls, p.pos)?),
                    _ => owner.is_none() && ty.is_some_and(|t|
                        original.ctor_defaults[i].accepts(slot, p.ty, t, input)),
                };
            }
            if compatible { candidates.push(((i, missing), c.params.len() == actual.len())); }
        }
        let Some((selected, missing)) = crate::parser::attached_overload(candidates, pos, "constructor")? else {
            return Err(Diagnostic::new(pos, if same_arity { "E_TYPE" } else { "E_ARITY" },
                if same_arity { "constructor argument type mismatch" } else { "missing argument or invalid constructor arity" }));
        };
        let delegation = original.delegation_plan()?;
        let mut ctor = &decl.constructors[selected].1;
        let defaults = &original.ctor_defaults[selected];
        for slot in missing {
            slots.push(slot);
            actual.push((None, Some(original.constructors[selected].1.params[slot].ty), vec![defaults.values.get(&slot).ok_or_else(|| denied(pos, "missing constructor default"))?.clone()]));
        }
        let flags = defaults.materialize(&slots, &inputs, pos, |i, e| actual[i].2 = vec![e])?;
        for flag in flags {
            slots.push(actual.len());
            actual.push((None, Some(Type::Bool), vec![flag]));
        }
        // Resolve original nominal slots before flattening, then preserve the
        // lexical order of whole products and their internal scalar leaves.
        let mut widths = vec![0; slots.len()];
        for (&slot, (_, _, leaves)) in slots.iter().zip(&actual) { widths[slot] = leaves.len(); }
        let mut lowered = Vec::new();
        for (slot, (_, _, leaves)) in slots.into_iter().zip(actual) {
            let offset = widths[..slot].iter().sum::<usize>();
            lowered.extend((offset..).zip(leaves));
        }
        if lowered.len() != ctor.params.len() { return Err(denied(pos, "invalid flattened constructor argument plan")); }
        charge_expansion(&mut self.expansion_nodes, body_cost(&ctor.body)
            .saturating_add(4 * (decl.fields.len() + lowered.len())), pos)?;
        if ctor.params.iter().any(|p| p.mutable) {
            return Err(denied(pos, "mutable constructor parameter outside scalar profile"));
        }
        let id = self.next;
        self.next += 1;
        let mut params = Slots::new();
        let mut initialized = Slots::new();
        // Every argument is evaluated exactly once, in source order, before
        // any constructor field initializer. Ordinary typed checker checks
        // all conversions and the checked arithmetic/trap semantics.
        for (i, arg) in lowered {
            let param = &ctor.params[i];
            let local = internal("arg", id, i);
            let at = arg.pos;
            out.push(binding(local.clone(), param.ty, arg, at));
            params.insert(param.name.clone(), local);
        }
        // Independent pre-emission graph check. All delegated arguments are
        // materialized into private typed locals before the next frame.
        if let Some((edges, ranks)) = delegation {
            let path = crate::constructor_delegation_rank::checked_path(&edges, &ranks, selected)
                .map_err(|_| denied(pos, "invalid delegation rank certificate"))?;
            let mut index = selected;
            for target in path.skip(1) {
                let args = decl.delegations[index].as_ref()
                    .ok_or_else(|| denied(pos, "missing delegation arguments"))?;
                let next = &decl.constructors[target].1;
                let (resolved, bindings) = original.delegation_edge(index, args)?;
                if resolved != target || bindings.len() != next.params.len() {
                    return Err(denied(pos, "invalid expanded delegation edge"));
                }
                charge_expansion(&mut self.expansion_nodes,
                    bindings.iter().fold(0usize, |n, (_, a)| n.saturating_add(expression_cost(a)).saturating_add(4)), pos)?;
                let frame = self.next;
                self.next += 1;
                let mut next_params = Slots::new();
                for (i, arg) in bindings {
                    let formal = next.params.get(i).ok_or_else(|| denied(pos, "invalid delegation slot"))?;
                    let value = member_expr(&arg, &params, &Slots::new())?;
                    let local = internal("delegate", frame, i);
                    out.push(binding(local.clone(), formal.ty, value, arg.pos));
                    next_params.insert(formal.name.clone(), local);
                }
                params = next_params;
                index = target;
                ctor = next;
            }
            if ranks[index] != 0 || decl.delegations[index].is_some() {
                return Err(denied(pos, "invalid delegation terminal"));
            }
            // A directly selected terminal was already charged above.
            if index != selected {
                charge_expansion(&mut self.expansion_nodes, body_cost(&ctor.body), pos)?;
            }
        }
        if ctor.body.iter().any(|stmt| matches!(stmt, Stmt::If { .. })) {
            let mut slots = Slots::new();
            for (i, (field, ty)) in decl.fields.iter().enumerate() {
                let local = internal("scratch", id, i);
                // Explicit private scratch initialization is required by
                // the ordinary scalar checker. It is not a source struct
                // default: the proof forbids reading it until assigned.
                let kind = match ty {
                    Type::Int => ExprKind::Int(Some(0)),
                    Type::Bool => ExprKind::Bool(false),
                    _ => return Err(denied(pos, "non-scalar constructor scratch")),
                };
                out.push(Stmt::Bind { kind: BindKind::Let, name: local.clone(),
                    ty: Some(*ty), init: Expr { kind, pos }, pos });
                slots.insert(field.clone(), local);
            }
            constructor_block(&ctor.body, &params, &slots, &mut initialized, out, pos)?;
            if initialized.len() != decl.fields.len() {
                return Err(denied(pos, "constructor fallthrough leaves a field uninitialized"));
            }
            let mut fields = Vec::new();
            for (i, (field, ty)) in decl.fields.iter().enumerate() {
                let scratch = initialized.get(field).ok_or_else(|| denied(pos, "missing constructor field"))?;
                let local = internal("field", id, i);
                out.push(field_binding(local.clone(), *ty, variable(scratch, pos), pos, writable));
                fields.push(local);
            }
            self.values.insert(name.to_owned(), LocalValue { owner, fields, writable });
            return Ok(());
        }
        for stmt in &ctor.body {
            let Stmt::FieldAssign { target, field, value, pos: at, .. } = stmt else {
                return Err(denied(pos, "constructor is not a proved straight-line scalar initializer"));
            };
            if !matches!(&target.kind, ExprKind::SelfRef) || initialized.contains_key(field) {
                return Err(denied(*at, "invalid constructor field write"));
            }
            let (i, (_, ty)) = decl.fields.iter().enumerate().find(|(_, (n, _))| n == field)
                .ok_or_else(|| denied(*at, "unknown constructor field"))?;
            let local = internal("field", id, i);
            let init = member_expr(value, &params, &initialized)?;
            out.push(field_binding(local.clone(), *ty, init, *at, writable));
            initialized.insert(field.clone(), local);
        }
        let fields = decl.fields.iter().map(|(n, _)| initialized.get(n).cloned()
            .ok_or_else(|| denied(pos, "constructor leaves uninitialized field"))).collect::<R<Vec<_>>>()?;
        self.values.insert(name.to_owned(), LocalValue { owner, fields, writable });
        Ok(())
    }

    // Braces select declaration-order fields exclusively. Never retry a failed
    // constructor call as direct field initialization, or the reverse.
    // Recurse only along verified, acyclic by-value layout edges. Check nominal
    // identity before flattening so same-layout siblings cannot substitute.
    fn shape_leaves(&self, owner: usize, args: &[Expr], pos: Pos) -> R<Vec<Expr>> {
        let decl = &self.source_decls[owner];
        if args.len() != decl.fields.len() {
            return Err(Diagnostic::new(pos, "E_ARITY", "positional field count mismatch"));
        }
        let mut leaves = Vec::with_capacity(self.decls[owner].fields.len());
        for ((_, ty), arg) in decl.fields.iter().zip(args) {
            if matches!(ty, Type::Named(_)) {
                let child = nominal_owner(*ty, self.type_names, self.source_decls, arg.pos)?;
                let mismatch = || Diagnostic::new(arg.pos, "E_TYPE", "positional field requires exact nominal owner");
                match &arg.kind {
                    ExprKind::Var(local) => {
                        let value = self.values.get(local).filter(|v| v.owner == child).ok_or_else(mismatch)?;
                        leaves.extend(value.fields.iter().map(|slot| variable(slot, arg.pos)));
                    }
                    ExprKind::Call(callee, fields) if callee.strip_prefix(crate::parser::STRUCT_SHAPE_PREFIX)
                        == Some(self.source_decls[child].name.as_str()) => {
                        leaves.extend(self.shape_leaves(child, fields, arg.pos)?);
                    }
                    _ => return Err(mismatch()),
                }
                continue;
            }
            let expr = self.expr(arg)?;
            if self.scalar_type(&expr)? != *ty {
                return Err(Diagnostic::new(arg.pos, "E_TYPE", "positional field type mismatch"));
            }
            leaves.push(expr);
        }
        if leaves.len() != self.decls[owner].fields.len() {
            return Err(denied(pos, "inconsistent positional layout"));
        }
        Ok(leaves)
    }

    fn shape(&mut self, owner: usize, name: &str, args: &[Expr], pos: Pos, out: &mut Vec<Stmt>) -> R<()> {
        let leaves = self.shape_leaves(owner, args, pos)?;
        charge_expansion(&mut self.expansion_nodes, 4 * leaves.len(), pos)?;
        let writable = self.writable_bindings.contains(&pos);
        let mut fields = Vec::new();
        for (i, (expr, (_, ty))) in leaves.into_iter().zip(&self.decls[owner].fields).enumerate() {
            let slot = internal("shape", self.next, i);
            let at = expr.pos;
            out.push(field_binding(slot.clone(), *ty, expr, at, writable));
            fields.push(slot);
        }
        self.next += 1;
        self.values.insert(name.to_owned(), LocalValue { owner, fields, writable });
        Ok(())
    }

    fn register_fields(&mut self, name: &str) {
        let value = &self.values[name];
        for (slot, (_, ty)) in value.fields.iter().zip(&self.decls[value.owner].fields) {
            self.scalars.insert(slot.clone(), *ty);
        }
    }

    fn validate_value_binding(&self, owner: usize, ty: Option<Type>, kind: BindKind, pos: Pos, explicit: bool) -> R<()> {
        if kind == BindKind::Const && !explicit {
            return Err(denied(pos, "runtime struct value is not a compile-time const"));
        }
        if let Some(t) = ty {
            let matches_owner = match t {
                Type::Named(index) => self.type_names.get(index as usize)
                    .is_some_and(|(name, _)| name == &self.decls[owner].name),
                _ => false,
            };
            if !matches_owner {
                return Err(Diagnostic::new(pos, "E_TYPE", "struct binding annotation must name its exact nominal owner"));
            }
        }
        Ok(())
    }

    // Flat scalar values are copied into distinct immutable locals, never
    // aliased or passed through the identity-bearing class copy machinery.
    fn copy_value(&mut self, name: &str, source: &str, pos: Pos, out: &mut Vec<Stmt>) -> R<()> {
        let writable = self.writable_bindings.contains(&pos);
        let value = self.values.get(source).ok_or_else(|| denied(pos, "copy requires a local scalar struct"))?;
        let owner = value.owner;
        let decl = &self.decls[owner];
        charge_expansion(&mut self.expansion_nodes, 4 * decl.fields.len(), pos)?;
        if value.fields.len() != decl.fields.len() {
            return Err(denied(pos, "invalid struct field plan"));
        }
        let id = self.next;
        self.next += 1;
        let mut fields = Vec::with_capacity(value.fields.len());
        for (i, (old, (_, ty))) in value.fields.iter().zip(&decl.fields).enumerate() {
            let local = internal("copy", id, i);
            out.push(field_binding(local.clone(), *ty, variable(old, pos), pos, writable));
            fields.push(local);
        }
        self.values.insert(name.to_owned(), LocalValue { owner, fields, writable });
        Ok(())
    }

    // This bounded profile never stores a loan or passes a struct value
    // to a callback: a direct named receiver has exactly one owner. Take
    // scalar argument snapshots before writes, then execute its closed body
    // in order against only that receiver's independent storage.
    fn mutate(&mut self, base: &Expr, name: &str, args: &[Expr], pos: Pos, out: &mut Vec<Stmt>) -> R<()> {
        let ExprKind::Var(owner) = &base.kind else {
            return Err(denied(pos, "mutable receiver must be a named local struct"));
        };
        let value = self.values.get(owner).ok_or_else(|| denied(pos, "unknown struct receiver"))?;
        if !value.writable {
            return Err(Diagnostic::new(pos, "E_BORROW_MUT_REQUIRED", format!(
                "'{owner}' is read-only and '{name}' changes it; write 'let mut {owner}', or 'val {owner}' if the name keeps this value")));
        }
        let decl = &self.decls[value.owner];
        let fields: Slots = decl.fields.iter().zip(&value.fields)
            .map(|((name, _), local)| (name.clone(), local.clone())).collect();
        let (entry, lowered, slots) = self.select_method(value.owner, name, args, pos)?;
        let index = entry.mutable_index.ok_or_else(|| denied(pos, "readonly value method is not a mutable statement"))?;
        let m = &decl.methods[index];
        let physical = entry.defaults.physical(&m.params, pos)?;
        charge_expansion(&mut self.expansion_nodes, body_cost(&m.body)
            .saturating_add(4 * lowered.len()), pos)?;
        let id = self.next;
        self.next += 1;
        // Bind in source order against the same expanded signature used by
        // the proof function. Presence and omission bits follow payloads.
        if physical.len() != slots.len() || slots.len() != lowered.len() {
            return Err(denied(pos, "invalid expanded mutable method arity"));
        }
        let mut params = Slots::new();
        for (i, arg) in slots.into_iter().zip(lowered) {
            let p = physical.get(i).ok_or_else(|| denied(pos, "invalid mutable argument slot"))?;
            let local = internal("mut_arg", id, i);
            let at = arg.pos;
            out.push(binding(local.clone(), p.ty, arg, at));
            params.insert(p.name.clone(), local);
        }
        out.extend(mutating_statements(m, &fields, &params)?);
        Ok(())
    }

    fn body(&mut self, body: &[Stmt]) -> R<Vec<Stmt>> {
        let mut out = Vec::new();
        for stmt in body {
            match stmt {
                Stmt::Bind { kind, name, ty, init, pos } => {
                    if self.decls.iter().any(|decl| &decl.name == name) || !self.names.insert(name.clone()) {
                        return Err(Diagnostic::new(*pos, "E_DUPLICATE", "duplicate local or nominal owner shadow"));
                    }
                    if let ExprKind::Call(callee, args) = &init.kind {
                        let shape = callee.strip_prefix(crate::parser::STRUCT_SHAPE_PREFIX);
                        let explicit = shape.or_else(|| callee.strip_prefix(crate::parser::STRUCT_MAKE_PREFIX));
                        if let Some(owner) = self.decls.iter().position(|decl| decl.name == explicit.unwrap_or(callee)) {
                            self.validate_value_binding(owner, *ty, *kind, *pos, explicit.is_some())?;
                            if shape.is_some() {
                                self.shape(owner, name, args, *pos, &mut out)?;
                            } else {
                                self.construct(owner, name, args, *pos, &mut out)?;
                            }
                            self.register_fields(name);
                            continue;
                        }
                    }
                    let copy_source = match &init.kind {
                        ExprKind::Var(source) if self.values.contains_key(source) => Some(source.as_str()),
                        ExprKind::Ownership(OwnershipOp::Copy, false, inner) => match &inner.kind {
                            ExprKind::Var(source) if self.values.contains_key(source) => Some(source.as_str()),
                            _ => None,
                        },
                        _ => None,
                    };
                    if let Some(source) = copy_source {
                        self.validate_value_binding(self.values[source].owner, *ty, *kind, *pos, true)?;
                        self.copy_value(name, source, *pos, &mut out)?;
                        self.register_fields(name);
                        continue;
                    }
                    if ty.is_some_and(|t| !matches!(t, Type::Int | Type::Bool)) {
                        return Err(denied(*pos, "non-scalar local type"));
                    }
                    let init = self.expr(init)?;
                    let inferred = self.scalar_type(&init)?;
                    if ty.is_some_and(|t| t != inferred) {
                        return Err(Diagnostic::new(*pos, "E_TYPE", "scalar binding annotation mismatch"));
                    }
                    out.push(Stmt::Bind { kind: *kind, name: name.clone(), ty: *ty, init, pos: *pos });
                    self.scalars.insert(name.clone(), inferred);
                }
                Stmt::Expr(Expr { kind: ExprKind::Call(name, args), pos })
                    if name == "stdio.println" && args.len() == 1 && !self.names.contains("stdio") => {
                    out.push(Stmt::Expr(Expr { kind: ExprKind::Call(name.clone(), vec![self.expr(&args[0])?]),
                        pos: *pos }));
                }
                Stmt::Expr(Expr { kind: ExprKind::MethodCall(base, name, args), pos }) =>
                    self.mutate(base, name, args, *pos, &mut out)?,
                Stmt::Return(Some(e), pos) => out.push(Stmt::Return(Some(self.expr(e)?), *pos)),
                _ => return Err(denied(self.decls[0].pos, "only immutable scalar/struct local construction, scalar println and return are admitted")),
            }
        }
        if self.values.is_empty() {
            return Err(denied(self.decls[0].pos, "scalar struct guest requires a local constructor invocation"));
        }
        Ok(out)
    }
}

pub(crate) fn lower(tokens: Vec<Token>) -> R<Program> {
    let source_nodes = tokens.len();
    let mut parser = Parser::new(tokens);
    let source_decls = parser.parse_struct_value_targets()?;
    let (mut program, writable_bindings) = parser.parse_struct_value_program()?;
    let decls = flatten_declarations(&source_decls, &program.type_names)?;
    if !program.classes.is_empty() || !program.enums.is_empty() || !program.actors.is_empty()
        || program.actor_interface.is_some() || !program.array_types.is_empty()
        || program.funcs.len() != 1 {
        return Err(denied(decls[0].pos, "scalar struct guest requires exactly one standalone main and file-local nominal owners"));
    }
    let main = &program.funcs[0];
    if main.name != "main" || !main.params.is_empty() || main.ret != Type::Int
        || main.is_generator || main.is_pure || main.declared_effects.is_some() {
        return Err(denied(main.pos, "scalar struct guest requires plain main(): int"));
    }
    let mut methods = BTreeMap::new();
    let mut lowered = Vec::new();
    let mut proofs = BTreeSet::new();
    for (owner, decl) in decls.iter().enumerate() {
        if decl.methods.len().saturating_add(lowered.len()) > 64 || decl.fields.len() > MAX_PARAMS
            || decl.constructors.iter().any(|(_, c)| c.params.iter().any(|p| p.mutable)) {
            return Err(denied(decl.pos, "scalar struct guest declaration exceeds bounded profile or has mutable constructor parameters"));
        }
        for (method_index, m) in decl.methods.iter().enumerate() {
        let i = lowered.len();
        let is_mutable = decl.mutable_methods.contains(&method_index);
        if m.is_static || m.params.iter().any(|p| p.mutable || p.receives.is_some()) || (is_mutable != (m.ret == Type::Void))
            || decl.fields.len() + m.params.len() > MAX_PARAMS {
            return Err(denied(m.pos, "attached method outside scalar readonly profile"));
        }
        let mut params = Slots::new();
        let mut fields = Slots::new();
        let mut flat = Vec::new();
        for (j, (name, ty)) in decl.fields.iter().enumerate() {
            let local = internal("receiver", i, j);
            fields.insert(name.clone(), local.clone());
            flat.push(Param { omittable: false, name: local, ty: *ty, mutable: false, none_default: None, receives: None, omission_default: None, pos: m.pos });
        }
        let physical = decl.method_defaults[method_index].physical(&m.params, m.pos)?;
        if physical.len() + decl.fields.len() > MAX_PARAMS {
            return Err(denied(m.pos, "expanded method parameter limit"));
        }
        for (j, p) in physical.iter().enumerate() {
            let local = internal("param", i, j);
            params.insert(p.name.clone(), local.clone());
            flat.push(Param { omittable: false, name: local, ty: p.ty, mutable: false, none_default: None, receives: None, omission_default: None, pos: p.pos });
        }
        let function = internal("method", i, 0);
        let entry = MethodEntry { function: function.clone(), arity: flat.len(),
            parameter_types: m.params.iter().map(|p| p.ty).collect(), result: m.ret,
            defaults: decl.method_defaults[method_index].clone(),
            mutable_index: is_mutable.then_some(method_index) };
        let overloads = methods.entry((owner, m.name.clone(), m.params.len())).or_insert_with(Vec::new);
        if overloads.iter().any(|prior: &MethodEntry| prior.parameter_types == entry.parameter_types && prior.defaults.same_shape(&entry.defaults)) {
            return Err(denied(m.pos, "duplicate exact attached method parameter signature"));
        }
        overloads.push(entry);
        if is_mutable {
            proofs.insert(function.clone());
            // Validate even an unused method with the ordinary checker.
            // Its private proof function writes only local scalar scratch
            // copies, and is removed from the emitted program below.
            let mut scratch = Slots::new();
            let mut body = Vec::new();
            for (j, (name, ty)) in decl.fields.iter().enumerate() {
                let original = fields.get(name).ok_or_else(|| denied(m.pos, "missing receiver slot"))?;
                let local = internal("mut_proof", i, j);
                body.push(field_binding(local.clone(), *ty, variable(original, m.pos), m.pos, true));
                scratch.insert(name.clone(), local);
            }
            body.extend(mutating_statements(m, &scratch, &params)?);
            body.push(Stmt::Return(None, m.pos));
            lowered.push(Func { name: function, pos: m.pos, is_generator: false, is_suspending: false, is_pure: false, declared_effects: None, params: flat, ret: Type::Void, body });
        } else {
            let [Stmt::Return(Some(e), ret_pos)] = m.body.as_slice() else {
                return Err(denied(m.pos, "readonly method requires exactly one scalar return expression"));
            };
            lowered.push(Func { name: function, pos: m.pos, is_generator: false, is_suspending: false, is_pure: false, declared_effects: None, params: flat, ret: m.ret,
                body: vec![Stmt::Return(Some(member_expr(e, &params, &fields)?), *ret_pos)] });
        }
    }
    }
    let mut lower = MainLower { adapters: Default::default(), decls: &decls, source_decls: &source_decls, methods: &methods, type_names: &program.type_names, writable_bindings: &writable_bindings, names: BTreeSet::new(),
        scalars: BTreeMap::new(), values: BTreeMap::new(), next: 0, expansion_nodes: source_nodes };
    program.funcs[0].body = lower.body(&program.funcs[0].body)?;
    program.funcs.extend(lowered);
    program.funcs.extend(lower.adapters.into_inner().into_values());
    // The proof functions allow the real typed checker to validate all
    // mutating bodies, including unused declarations. They are deliberately
    // not part of the actual emitted guest, and cannot be called from source.
    if !proofs.is_empty() {
        crate::check::check(&program)?;
        program.funcs.retain(|f| !proofs.contains(&f.name));
    }
    Ok(program)
}
