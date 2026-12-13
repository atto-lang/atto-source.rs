//! Restricted, non-escaping immutable local Set<int> factory profile.
//! The original parsed arguments are evaluated by the ordinary typed guest
//! constructor, exactly once and in order. Duplicate membership/cardinality
//! are computed from real stored values at runtime, not by a host evaluator.
//! General collection types, aliases, mutation, export and actor transport
//! remain outside this profile and use the existing fail-closed checker.
use crate::ast::*;
use crate::diag::Pos;
use std::collections::{BTreeMap, BTreeSet};

const MAX_SLOTS: usize = 16;
const CLASS: &str = "__atto_local_set_v1";

fn expr(kind: ExprKind, pos: Pos) -> Expr { Expr { kind, pos } }
fn int(n: u64, pos: Pos) -> Expr { expr(ExprKind::Int(Some(n)), pos) }
fn var(n: &str, pos: Pos) -> Expr { expr(ExprKind::Var(n.into()), pos) }
fn binary(op: BinOp, a: Expr, b: Expr, pos: Pos) -> Expr {
    expr(ExprKind::Binary(op, Box::new(a), Box::new(b)), pos)
}
fn choose(c: Expr, a: Expr, b: Expr, pos: Pos) -> Expr {
    expr(ExprKind::Ternary(Box::new(c), Box::new(a), Box::new(b)), pos)
}
fn slot(i: usize, pos: Pos) -> Expr {
    expr(ExprKind::Member(Box::new(expr(ExprKind::SelfRef, pos)), format!("v{i}")), pos)
}
fn param(n: String, pos: Pos) -> Param {
    Param { name: n, pos, ty: Type::Int, mutable: false, omittable: false,
        none_default: None, omission_default: None }
}

// Closed scalar expressions only. A set may occur exclusively as a query
// receiver in the final result, never as a value, argument or field.
fn scalar(e: &Expr, locals: &BTreeSet<String>, owner: Option<&str>, queried: &mut bool) -> bool {
    match &e.kind {
        ExprKind::Int(_) | ExprKind::Bool(_) => true,
        ExprKind::Var(n) => locals.contains(n),
        ExprKind::Unary(_, a) => scalar(a, locals, owner, queried),
        ExprKind::Binary(_, a, b) => scalar(a, locals, owner, queried)
            && scalar(b, locals, owner, queried),
        ExprKind::Ternary(c, a, b) => scalar(c, locals, owner, queried)
            && scalar(a, locals, owner, queried) && scalar(b, locals, owner, queried),
        ExprKind::MethodCall(base, name, args)
            if matches!(&base.kind, ExprKind::Var(n) if Some(n.as_str()) == owner) =>
        {
            let valid = match name.as_str() {
                "len" => args.is_empty(),
                "contains" => args.len() == 1 && scalar(&args[0], locals, None, queried),
                _ => false,
            };
            if valid { *queried = true; }
            valid
        }
        _ => false,
    }
}

fn storage(n: usize, pos: Pos) -> ClassDecl {
    let mut fields = Vec::new();
    let mut params = Vec::new();
    let mut body = Vec::new();
    for i in 0..n {
        fields.push(Field { name: format!("v{i}"), pos, ty: Type::Int,
            visibility: FieldVisibility::Private, mode: FieldMode::Final,
            binding: FieldBinding::Final, referent_mutable: false, init: None });
        params.push(param(format!("p{i}"), pos));
        body.push(Stmt::FieldAssign { target: expr(ExprKind::SelfRef, pos),
            field: format!("v{i}"), value: var(&format!("p{i}"), pos), pos });
    }
    let mut count = int(0, pos);
    let mut contains = expr(ExprKind::Bool(false), pos);
    for i in 0..n {
        // Count a slot iff no earlier slot has the same scalar value.
        let mut unique = expr(ExprKind::Bool(true), pos);
        for j in 0..i {
            unique = choose(binary(BinOp::Eq, slot(i, pos), slot(j, pos), pos),
                expr(ExprKind::Bool(false), pos), unique, pos);
        }
        count = binary(BinOp::Add, count,
            choose(unique, int(1, pos), int(0, pos), pos), pos);
        contains = choose(binary(BinOp::Eq, slot(i, pos), var("needle", pos), pos),
            expr(ExprKind::Bool(true), pos), contains, pos);
    }
    ClassDecl { name: CLASS.into(), pos, public: false, state_container: false,
        fields, ctor: Some(Constructor { pos, params, body }),
        methods: vec![
            Method { name: "len".into(), pos, public: true, is_static: false, mutable_receiver: false,
                params: vec![], ret: Type::Int, body: vec![Stmt::Return(Some(count), pos)] },
            Method { name: "contains".into(), pos, public: true, is_static: false, mutable_receiver: false,
                params: vec![param("needle".into(), pos)], ret: Type::Bool,
                body: vec![Stmt::Return(Some(contains), pos)] },
        ] }
}

/// Rewrite only one completely closed main: scalar declarations, one inferred
/// non-const factory, optional scalar query bindings, then a scalar return. Never
/// partially mutate an unsupported program. The normal checker and emitters
/// still own all type, ownership, heap and runtime validation.
pub(crate) fn lower(p: &mut Program) {
    if !p.classes.is_empty() || !p.enums.is_empty() || !p.actors.is_empty()
        || p.actor_interface.is_some() || !p.type_names.is_empty()
        || !p.array_types.is_empty() || p.funcs.len() != 1 { return; }
    let f = &mut p.funcs[0];
    if f.name != "main" || !f.params.is_empty() || f.ret != Type::Int
        || f.is_generator || f.is_pure || f.declared_effects.is_some() { return; }
    let Some((last, prefix)) = f.body.split_last() else { return; };
    let Stmt::Return(Some(result), _) = last else { return; };
    let mut locals = BTreeSet::new();
    let mut factory: Option<(usize, &str, usize, Pos)> = None;
    let mut queried = false;
    for (index, s) in prefix.iter().enumerate() {
        let Stmt::Bind { kind, name, ty, init, pos } = s else { return; };
        if name == "Set" || name == CLASS || locals.contains(name)
            || factory.is_some_and(|(_, owner, _, _)| owner == name) { return; }
        if let ExprKind::MethodCall(base, method, args) = &init.kind {
            if factory.is_none() && method == "of" && matches!(&base.kind, ExprKind::Var(n) if n == "Set")
                && *kind != BindKind::Const && ty.is_none()
                && (1..=MAX_SLOTS).contains(&args.len())
                && args.iter().all(|a| scalar(a, &locals, None, &mut queried))
            {
                factory = Some((index, name.as_str(), args.len(), *pos));
                continue;
            }
        }
        if ty.is_some_and(|t| t != Type::Int && t != Type::Bool)
            || !scalar(init, &locals, factory.map(|(_, owner, _, _)| owner), &mut queried) { return; }
        locals.insert(name.clone());
    }
    let Some((index, owner, count, pos)) = factory else { return; };
    if !scalar(result, &locals, Some(owner), &mut queried) || !queried { return; }
    let Stmt::Bind { init, .. } = &mut f.body[index] else { return; };
    let ExprKind::MethodCall(_, _, args) = &mut init.kind else { return; };
    init.kind = ExprKind::New(CLASS.into(), std::mem::take(args));
    p.classes.push(storage(count, pos));
}

// Bounded local Map<int,int> and Map<string,int> profiles. Only statically
// distinct keys are admitted until dynamic duplicate-key rejection is lowered.
// Values and lookup operands remain real runtime expressions.
const MAP_CLASS: &str = "__atto_local_map_v1";
const MAX_MAP_ENTRIES: usize = 8;
pub(crate) const INT_MAP_LITERAL: &str = "$local_int_map_literal";
pub(crate) const STRING_MAP_LITERAL: &str = "$local_string_map_literal";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Key<'a> {
    Int(i64),
    String(&'a str),
}

impl Key<'_> {
    fn ty(self) -> Type {
        match self { Self::Int(_) => Type::Int, Self::String(_) => Type::Str }
    }
}

fn static_key(expr: &Expr) -> Option<Key<'_>> {
    if let ExprKind::Str(value) = &expr.kind {
        return Some(Key::String(value));
    }
    int_key(expr).map(Key::Int)
}

fn int_key(e: &Expr) -> Option<i64> {
    match &e.kind {
        ExprKind::Int(Some(n)) => i64::try_from(*n).ok(),
        ExprKind::Unary(UnOp::Neg, inner) => match &inner.kind {
            ExprKind::Int(Some(n)) => i64::try_from(*n).ok()?.checked_neg(),
            ExprKind::Int(None) => Some(i64::MIN),
            _ => None,
        },
        _ => None,
    }
}

fn map_args(args: &[Expr], locals: &BTreeSet<String>) -> Option<Vec<Expr>> {
    if !(1..=MAX_MAP_ENTRIES).contains(&args.len()) { return None; }
    let mut flat = Vec::new();
    for entry in args {
        let ExprKind::MethodCall(base, method, pair) = &entry.kind else { return None; };
        if method != "of" || !matches!(&base.kind, ExprKind::Var(n) if n == "Entry")
            || pair.len() != 2 || !scalar(&pair[1], locals, None, &mut false) { return None; }
        flat.extend(pair.iter().cloned());
    }
    Some(flat)
}

fn map_key_type(entries: &[Expr], expected: Option<Type>) -> Option<Type> {
    let mut key_type = expected;
    let mut keys = BTreeSet::new();
    for pair in entries.chunks_exact(2) {
        let key = static_key(&pair[0])?;
        let ty = key.ty();
        if key_type.is_some_and(|previous| previous != ty) || !keys.insert(key) {
            return None;
        }
        key_type = Some(ty);
    }
    key_type
}

#[derive(Default)]
struct MapQueries {
    any: bool,
    option_lookup: bool,
}

fn map_scalar(e: &Expr, locals: &BTreeSet<String>, maps: &BTreeMap<String, LocalMap>, queries: &mut MapQueries) -> bool {
    match &e.kind {
        ExprKind::Str(_) => true,
        ExprKind::Unary(_, a) => map_scalar(a, locals, maps, queries),
        ExprKind::Binary(_, a, b) => map_scalar(a, locals, maps, queries)
            && map_scalar(b, locals, maps, queries),
        ExprKind::Ternary(c, a, b) => map_scalar(c, locals, maps, queries)
            && map_scalar(a, locals, maps, queries) && map_scalar(b, locals, maps, queries),
        ExprKind::MethodCall(base, name, args)
            if matches!(&base.kind, ExprKind::Var(n) if maps.contains_key(n)) =>
        {
            let valid = match name.as_str() {
                "len" => args.is_empty(),
                "contains_key" | "get" => args.len() == 1,
                "get_or" => args.len() == 2,
                _ => false,
            } && args.iter().enumerate().all(|(i,a)| {
                (i == 0 && matches!(&a.kind, ExprKind::Str(_))) || scalar(a, locals, None, &mut queries.any)
            });
            if valid {
                queries.any = true;
                queries.option_lookup |= name == "get";
            }
            valid
        }
        ExprKind::MethodCall(base, name, args) if matches!(name.as_str(), "expect" | "is_some" | "is_none") =>
            map_scalar(base, locals, maps, queries)
                && args.iter().all(|a| map_scalar(a, locals, maps, queries)),
        _ => scalar(e, locals, None, &mut queries.any),
    }
}

fn map_storage(n: usize, key_type: Type, option_lookup: bool, pos: Pos) -> ClassDecl {
    let mut c = storage(n * 2, pos);
    c.name = MAP_CLASS.into();
    for field in c.fields.iter_mut().step_by(2) { field.ty = key_type; }
    if let Some(constructor) = c.ctor.as_mut() {
        for key in constructor.params.iter_mut().step_by(2) { key.ty = key_type; }
    }
    let needle = Param { ty: key_type, ..param("needle".into(), pos) };
    let mut contains = expr(ExprKind::Bool(false), pos);
    let mut lookup = var("fallback", pos);
    let mut found = Vec::new();
    for i in 0..n {
        let test = binary(BinOp::Eq, slot(2*i, pos), var("needle", pos), pos);
        if option_lookup {
            let some = expr(ExprKind::Call("Some".into(), vec![slot(2*i+1, pos)]), pos);
            found.push((test.clone(), vec![Stmt::Return(Some(some), pos)]));
        }
        contains = choose(test.clone(), expr(ExprKind::Bool(true), pos), contains, pos);
        lookup = choose(test, slot(2*i+1, pos), lookup, pos);
    }
    c.methods = vec![
        Method { name: "len".into(), pos, public: true, is_static: false, mutable_receiver: false,
            params: vec![], ret: Type::Int, body: vec![Stmt::Return(Some(int(n as u64, pos)), pos)] },
        Method { name: "contains_key".into(), pos, public: true, is_static: false, mutable_receiver: false,
            params: vec![needle.clone()], ret: Type::Bool,
            body: vec![Stmt::Return(Some(contains), pos)] },
        Method { name: "get_or".into(), pos, public: true, is_static: false, mutable_receiver: false,
            params: vec![needle.clone(), param("fallback".into(), pos)], ret: Type::Int,
            body: vec![Stmt::Return(Some(lookup), pos)] },
    ];
    if option_lookup {
        let none = vec![Stmt::Return(Some(var("None", pos)), pos)];
        let body = if found.is_empty() { none } else {
            vec![Stmt::If { arms: found, otherwise: Some(none), pos }]
        };
        c.methods.push(Method { name: "get".into(), pos, public: true, is_static: false, mutable_receiver: false,
            params: vec![needle], ret: Type::OptionInt, body });
    }
    c
}

#[derive(Clone)]
struct LocalMap {
    key_type: Type,
    entries: Vec<(Expr, Expr)>,
}

fn map_initializer(init: &Expr) -> (Option<Type>, &Expr) {
    if let ExprKind::Call(marker, args) = &init.kind {
        let expected = match marker.as_str() {
            INT_MAP_LITERAL => Some(Type::Int),
            STRING_MAP_LITERAL => Some(Type::Str),
            _ => None,
        };
        if let (Some(key), [value]) = (expected, args.as_slice()) {
            return (Some(key), value);
        }
        return (expected, init);
    }
    (None, init)
}

impl LocalMap {
    fn new(init: &Expr, expected: Option<Type>, locals: &BTreeSet<String>) -> Option<Self> {
        let entries = match &init.kind {
            ExprKind::MethodCall(base, method, args)
                if method == "of" && matches!(&base.kind, ExprKind::Var(n) if n == "Map") =>
            {
                map_args(args, locals)?
            }
            ExprKind::Call(marker, args) if matches!(marker.as_str(), INT_MAP_LITERAL | STRING_MAP_LITERAL)
                && args.len() <= MAX_MAP_ENTRIES * 2
                && args.len() % 2 == 0
                && args.chunks_exact(2).all(|pair| scalar(&pair[1], locals, None, &mut false)) =>
            {
                args.clone()
            }
            _ => return None,
        };
        let key_type = map_key_type(&entries, expected)?;
        let entries = entries.chunks_exact(2).map(|pair| (pair[0].clone(), pair[1].clone())).collect();
        Some(Self { key_type, entries })
    }

    fn updated(&self, key: &Expr, value: &Expr, locals: &BTreeSet<String>) -> Option<Self> {
        let needle = static_key(key)?;
        if needle.ty() != self.key_type
            || !scalar(value, locals, None, &mut false) { return None; }
        let mut map = self.clone();
        if let Some((_, previous)) = map.entries.iter_mut().find(|(key, _)| static_key(key) == Some(needle)) {
            *previous = value.clone();
        } else {
            if map.entries.len() >= MAX_MAP_ENTRIES { return None; }
            map.entries.push((key.clone(), value.clone()));
        }
        Some(map)
    }

    fn materialize(&mut self, body: &mut Vec<Stmt>) -> Vec<Expr> {
        let mut args = Vec::new();
        for (key, value) in &mut self.entries {
            // The original scalar expression is evaluated once even when
            // multiple persistent maps retain its immutable slot.
            if !matches!(&value.kind, ExprKind::Var(n) if n.starts_with("$atto_map_slot_")) {
                let name = format!("$atto_map_slot_{}", body.len());
                let pos = value.pos;
                let init = std::mem::replace(value, var(&name, pos));
                body.push(Stmt::Bind {
                    kind: BindKind::Val, name, ty: Some(Type::Int), init, pos,
                });
            }
            args.extend([key.clone(), value.clone()]);
        }
        args
    }
}

/// Only immutable collection operations and scalar queries in a closed main.
/// The checked program retains an independent immutable value for each binding.
pub(crate) fn lower_map(p: &mut Program) {
    if !p.classes.is_empty() || !p.enums.is_empty() || !p.actors.is_empty()
        || p.actor_interface.is_some() || !p.type_names.is_empty()
        || !p.array_types.is_empty() || p.funcs.len() != 1 { return; }
    let f = &mut p.funcs[0];
    if f.name != "main" || !f.params.is_empty() || f.ret != Type::Int
        || f.is_generator || f.is_pure || f.declared_effects.is_some() { return; }
    let Some((Stmt::Return(Some(result), _), prefix)) = f.body.split_last() else { return; };
    let mut locals = BTreeSet::new();
    let mut maps = BTreeMap::<String, LocalMap>::new();
    let mut shapes = BTreeMap::new();
    let mut body = Vec::new();
    let mut queries = MapQueries::default();
    for s in prefix {
        let Stmt::Bind { kind, name, ty, init, pos } = s else { return; };
        if matches!(name.as_str(), "Map" | "Entry" | MAP_CLASS | CLASS)
            || locals.contains(name) || maps.contains_key(name) { return; }
        let (expected, value) = map_initializer(init);
        let map = match &value.kind {
            ExprKind::MethodCall(base, method, args) if method == "updated" => {
                let (ExprKind::Var(owner), [key, value]) = (&base.kind, args.as_slice()) else { return; };
                let Some(map) = maps.get(owner) else { return; };
                map.updated(key, value, &locals)
            }
            _ => LocalMap::new(value, expected, &locals),
        };
        if let Some(mut map) = map {
            if *kind == BindKind::Const || ty.is_some() || maps.len() >= MAX_MAP_ENTRIES
                || expected.is_some_and(|key| key != map.key_type) { return; }
            let shape = (map.entries.len(), map.key_type == Type::Str);
            let class = shapes.entry(shape).or_insert_with(|| {
                format!("{MAP_CLASS}${}_{}", shape.0, u8::from(shape.1))
            }).clone();
            let args = map.materialize(&mut body);
            let init = expr(ExprKind::New(class, args), init.pos);
            body.push(Stmt::Bind { kind: *kind, name: name.clone(), ty: None, init, pos: *pos });
            maps.insert(name.clone(), map);
            continue;
        }
        if expected.is_some() || ty.is_some_and(|t| !matches!(t, Type::Int | Type::Bool | Type::Str | Type::OptionInt))
            || !map_scalar(init, &locals, &maps, &mut queries) { return; }
        locals.insert(name.clone());
        body.push(s.clone());
    }
    if maps.is_empty() || !map_scalar(result, &locals, &maps, &mut queries) || !queries.any { return; }
    body.push(f.body.last().unwrap().clone());
    let pos = f.pos;
    f.body = body;
    for ((size, strings), name) in shapes {
        let key_type = if strings { Type::Str } else { Type::Int };
        let mut class = map_storage(size, key_type, queries.option_lookup, pos);
        class.name = name;
        p.classes.push(class);
    }
}
