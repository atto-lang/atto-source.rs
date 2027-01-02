//! Scalar replacement for closed, immutable integer sequences, string-keyed
//! integer maps and literal integer sets. Only known-present lookups may unwrap.
//! Elements are ordinary checked scalar bindings. A persistent update
//! creates a fresh binding for the changed element and keeps the other
//! immutable bindings, so earlier sequence values remain available.
use crate::ast::{BindKind, Expr, ExprKind, LambdaBody, OwnershipOp, Program, Stmt, Type, UnOp};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const FIXED: &str = "$atto_local_fixed_array_binding";
pub(crate) const VECTOR: &str = "$atto_local_vector_binding";
pub(crate) const LIST: &str = "$atto_local_list_binding";
pub(crate) const MAP: &str = "$atto_local_string_int_map";
pub(crate) const ENTRIES: &str = "$atto_local_string_int_entries";
pub(crate) const SET: &str = "$atto_local_int_set";
pub(crate) const MAX_ELEMENTS: usize = 16;

pub(crate) fn is_marker(name: &str) -> bool {
    matches!(name, FIXED | VECTOR | LIST | MAP | SET | ENTRIES)
}

const MAX_BINDINGS: usize = 16;

fn static_index(expr: &Expr) -> Option<usize> {
    match expr.kind {
        ExprKind::Int(Some(index)) => usize::try_from(index).ok(),
        _ => None,
    }
}

pub(crate) fn is_local(previous: &[Stmt], base: &Expr) -> bool {
    let ExprKind::Var(owner) = &base.kind else { return false };
    previous
        .iter()
        .rev()
        .find_map(|stmt| match stmt {
            Stmt::Bind { name, init, .. } if name == owner => Some(matches!(
                &init.kind, ExprKind::Call(marker, _) if is_marker(marker)
            )),
            _ => None,
        })
        .unwrap_or(false)
}

pub(crate) fn constant_literal(value: &Expr) -> bool {
    matches!(&value.kind, ExprKind::Array(items) if items.iter().all(integer_literal))
}

fn integer_literal(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Int(Some(_)) => true,
        ExprKind::Unary(UnOp::Neg, value) => matches!(value.kind, ExprKind::Int(_)),
        _ => false,
    }
}

fn factory_call<'a>(expr: &'a Expr, class: &str) -> Option<&'a [Expr]> {
    let ExprKind::MethodCall(base, method, args) = &expr.kind else { return None };
    (method == "of" && matches!(&base.kind, ExprKind::Var(name) if name == class)).then_some(args)
}

struct Sequence {
    family: &'static str,
    rebindable: bool,
    elements: Vec<String>,
}

#[derive(Default)]
struct Scope {
    scalars: BTreeSet<String>,
    string_keys: BTreeMap<String, String>,
    maps: BTreeMap<String, BTreeMap<String, String>>,
    sets: BTreeMap<String, BTreeSet<u64>>,
    // Filtered vectors have runtime cardinality. Keep the mask separate
    // so that indexing cannot accidentally address unfiltered elements.
    filtered: BTreeMap<String, Vec<(String, String)>>,
    sequences: BTreeMap<String, Sequence>,
    body: Vec<Stmt>,
}

fn set_item(expr: &Expr) -> Option<u64> {
    match expr.kind {
        ExprKind::Int(Some(n)) if n <= i64::MAX as u64 => Some(n),
        _ => None,
    }
}

// Inline only pure, closed scalar expressions. The type checker still
// checks every result and the guest performs checked arithmetic.
fn apply(lambda: &Expr, args: &[&str], result: &str) -> Option<Expr> {
    let ExprKind::Lambda {
        params,
        parameter_types,
        return_type,
        body: LambdaBody::Expression(body),
    } = &lambda.kind
    else {
        return None;
    };
    if params.len() != args.len()
        || parameter_types.len() != args.len()
        || parameter_types.iter().flatten().any(|t| t != "int")
        || return_type.as_deref().is_some_and(|ty| ty != result)
        || params.iter().any(|name| name == "_")
        || params.iter().collect::<BTreeSet<_>>().len() != args.len()
    {
        return None;
    }
    fn substitute(e: &Expr, params: &[String], args: &[&str]) -> Option<Expr> {
        let sub = |child| substitute(child, params, args).map(Box::new);
        let kind = match &e.kind {
            ExprKind::Int(_) | ExprKind::Bool(_) => e.kind.clone(),
            ExprKind::Var(name) => ExprKind::Var(args[params.iter().position(|p| p == name)?].to_string()),
            ExprKind::Unary(op, a) => ExprKind::Unary(*op, sub(a)?),
            ExprKind::Binary(op, a, b) => ExprKind::Binary(*op, sub(a)?, sub(b)?),
            _ => return None,
        };
        Some(Expr { pos: e.pos, kind })
    }
    substitute(body, params, args)
}

impl Scope {
    fn temporary(&mut self, init: Expr, ty: Type) -> String {
        let name = format!("$atto_sequence_step_{}", self.body.len());
        self.body.push(Stmt::Bind {
            kind: BindKind::Val,
            name: name.clone(),
            ty: Some(ty),
            pos: init.pos,
            init,
        });
        name
    }

    fn reduce(&mut self, owner: &Expr, args: &[Expr]) -> Option<Expr> {
        let ExprKind::Var(name) = &owner.kind else { return None };
        let [initial, lambda] = args else { return None };
        let values: Vec<_> = if let Some(masked) = self.filtered.get(name) {
            masked.iter().map(|(v, m)| (v.clone(), Some(m.clone()))).collect()
        } else {
            let seq = self.sequences.get(name)?;
            if seq.family != VECTOR {
                return None;
            }
            seq.elements.iter().map(|v| (v.clone(), None)).collect()
        };
        // Without an element the lambda body would escape type checking.
        if values.is_empty() {
            return None;
        }
        let mut acc = self.new_element(initial, false)?;
        let var = |n: String| Expr {
            kind: ExprKind::Var(n),
            pos: lambda.pos,
        };
        for (value, mask) in values {
            let update = apply(lambda, &[&acc, &value], "int")?;
            let next = if let Some(mask) = mask {
                Expr {
                    pos: lambda.pos,
                    kind: ExprKind::Ternary(Box::new(var(mask)), Box::new(update), Box::new(var(acc))),
                }
            } else {
                update
            };
            acc = self.temporary(next, Type::Int);
        }
        Some(var(acc))
    }

    fn string_key<'a>(&'a self, key: &'a Expr) -> Option<&'a str> {
        match &key.kind {
            ExprKind::Str(text) => Some(text),
            ExprKind::Var(name) => self.string_keys.get(name).map(String::as_str),
            _ => None,
        }
    }

    fn map_value(&mut self, value: &Expr) -> Option<BTreeMap<String, String>> {
        match &value.kind {
            ExprKind::Call(marker, items) if marker == ENTRIES => {
                let mut result = BTreeMap::new();
                for pair in items.chunks_exact(2) {
                    let key = self.string_key(&pair[0])?.to_owned();
                    if result.insert(key, self.new_element(&pair[1], false)?).is_some() {
                        return None;
                    }
                }
                Some(result)
            }
            ExprKind::MethodCall(_, method, _) if method == "of" => {
                let entries = factory_call(value, "Map")?;
                if entries.is_empty() || entries.len() > MAX_ELEMENTS || self.bound("Entry") {
                    return None;
                }
                let mut result = BTreeMap::new();
                for entry in entries {
                    let [key, item] = factory_call(entry, "Entry")? else { return None };
                    let key = self.string_key(key)?.to_owned();
                    if result.insert(key, self.new_element(item, false)?).is_some() { return None; }
                }
                Some(result)
            }
            ExprKind::MethodCall(owner, method, args) if method == "updated" => {
                let ExprKind::Var(name) = &owner.kind else { return None };
                let [key, item] = args.as_slice() else { return None };
                let key = self.string_key(key)?.to_owned();
                let mut updated = self.maps.get(name)?.clone();
                updated.insert(key, self.new_element(item, false)?);
                (updated.len() <= MAX_ELEMENTS).then_some(updated)
            }
            _ => None,
        }
    }

    fn set_value(&self, value: &Expr) -> Option<BTreeSet<u64>> {
        let ExprKind::MethodCall(owner, method, args) = &value.kind else {
            return None;
        };
        let ExprKind::Var(name) = &owner.kind else { return None };
        match (method.as_str(), args.as_slice()) {
            ("of", items) if name == "Set" && items.len() <= MAX_ELEMENTS => items.iter().map(set_item).collect(),
            ("inserted", [item]) => {
                let mut updated = self.sets.get(name)?.clone();
                updated.insert(set_item(item)?);
                (updated.len() <= MAX_ELEMENTS).then_some(updated)
            }
            _ => None,
        }
    }

    // Borrow the existing element names. Each range is relative to its
    // immediate parent, so a nested read cannot select a sibling element.
    fn sequence_window(&self, source: &Expr) -> Option<&[String]> {
        let (parent, start, end) = match &source.kind {
            ExprKind::Var(name) => return Some(&self.sequences.get(name)?.elements),
            ExprKind::Slice { base, start, end, step: None } => (base, start.as_deref(), end.as_deref()),
            ExprKind::MethodCall(base, method, args) if method == "slice" => {
                let [lo, hi] = args.as_slice() else { return None };
                (base, Some(lo), Some(hi))
            }
            _ => return None,
        };
        let values = self.sequence_window(parent)?;
        let bound = |expr: &Expr| match &expr.kind {
            ExprKind::Unary(UnOp::Neg, magnitude) => match static_index(magnitude)? {
                0 => Some(0),
                n => values.len().checked_sub(n),
            },
            _ => static_index(expr).filter(|&i| i <= values.len()),
        };
        let lo = start.map_or(Some(0), bound)?;
        let hi = end.map_or(Some(values.len()), bound)?;
        values.get(lo..hi.max(lo))
    }

    fn scalar(&self, source: &Expr) -> Option<Expr> {
        let rewrite = |expr| self.scalar(expr).map(Box::new);
        let kind = match &source.kind {
            ExprKind::Int(_) | ExprKind::Bool(_) => source.kind.clone(),
            ExprKind::Var(name) if self.scalars.contains(name) => source.kind.clone(),
            ExprKind::Unary(op, value) => ExprKind::Unary(*op, rewrite(value)?),
            ExprKind::Binary(op, left, right) => ExprKind::Binary(*op, rewrite(left)?, rewrite(right)?),
            ExprKind::Ternary(condition, yes, no) => ExprKind::Ternary(rewrite(condition)?, rewrite(yes)?, rewrite(no)?),
            ExprKind::MethodCall(base, method, args) if matches!(method.as_str(), "unwrap" | "expect" | "is_some" | "is_none") => {
                let ExprKind::MethodCall(owner, lookup, keys) = &base.kind else { return None };
                let ExprKind::Var(name) = &owner.kind else { return None };
                let [key] = keys.as_slice() else { return None };
                if lookup != "get" { return None; }
                let value = self.maps.get(name)?.get(self.string_key(key)?);
                match (method.as_str(), args.as_slice()) {
                    ("unwrap", []) | ("expect", [Expr { kind: ExprKind::Str(_), .. }]) => ExprKind::Var(value?.clone()),
                    ("is_some", []) => ExprKind::Bool(value.is_some()),
                    ("is_none", []) => ExprKind::Bool(value.is_none()),
                    _ => return None,
                }
            }
            ExprKind::MethodCall(base, method, args) if args.is_empty() && method == "len"
                && !matches!(base.kind, ExprKind::Var(_)) => {
                ExprKind::Int(Some(self.sequence_window(base)?.len() as u64))
            }
            ExprKind::MethodCall(base, method, args) => {
                let ExprKind::Var(name) = &base.kind else { return None };
                match (method.as_str(), args.as_slice()) {
                    ("len", []) => {
                        let n = self
                            .sets
                            .get(name)
                            .map(BTreeSet::len)
                            .or_else(|| self.maps.get(name).map(BTreeMap::len))
                            .or_else(|| self.sequences.get(name).map(|s| s.elements.len()))?;
                        ExprKind::Int(Some(n as u64))
                    }
                    ("contains_key", [key]) => ExprKind::Bool(self.maps.get(name)?.contains_key(self.string_key(key)?)),
                    ("get_or", [key, fallback]) if integer_literal(fallback) || matches!(fallback.kind, ExprKind::Var(_)) => {
                        // Only total defaults can be skipped. Keep both arms so even
                        // an unused default must type-check against the int value.
                        let value = self.maps.get(name)?.get(self.string_key(key)?);
                        let expr = |kind| Box::new(Expr { kind, pos: source.pos });
                        let hit = value.cloned().map(ExprKind::Var).unwrap_or(ExprKind::Int(Some(0)));
                        ExprKind::Ternary(expr(ExprKind::Bool(value.is_some())), expr(hit), rewrite(fallback)?)
                    }
                    ("contains", [item]) => ExprKind::Bool(self.sets.get(name)?.contains(&set_item(item)?)),
                    _ => return None,
                }
            }
            ExprKind::Index(base, index) => {
                ExprKind::Var(self.sequence_window(base)?.get(static_index(index)?)?.clone())
            }
            _ => return None,
        };
        Some(Expr { kind, pos: source.pos })
    }

    fn new_element(&mut self, value: &Expr, constant: bool) -> Option<String> {
        if constant && !integer_literal(value) {
            return None;
        }
        let checked = self.scalar(value)?;
        let name = format!("$atto_vector_element_{}", self.body.len());
        self.body.push(Stmt::Bind {
            kind: if constant { BindKind::Const } else { BindKind::Val },
            name: name.clone(),
            ty: Some(Type::Int),
            init: checked,
            pos: value.pos,
        });
        Some(name)
    }

    fn sequence(&mut self, expr: &Expr, family: &str, constant: bool) -> Option<Vec<String>> {
        match &expr.kind {
            ExprKind::Array(items) if items.len() <= MAX_ELEMENTS => items.iter().map(|value| self.new_element(value, constant)).collect(),
            ExprKind::Var(name) if !constant => {
                let source = self.sequences.get(name)?;
                (source.family == family).then(|| source.elements.clone())
            }
            ExprKind::MethodCall(base, method, args) if !constant => {
                let ExprKind::Var(name) = &base.kind else { return None };
                let source = self.sequences.get(name)?;
                if family != source.family {
                    return None;
                }
                let mut elements = source.elements.clone();
                match (method.as_str(), args.as_slice()) {
                    ("map", [lambda]) if family == VECTOR && !elements.is_empty() => {
                        for element in &mut elements {
                            *element = self.temporary(apply(lambda, &[element], "int")?, Type::Int);
                        }
                    }
                    ("prepended", [value]) if family == LIST && elements.len() < MAX_ELEMENTS => {
                        elements.insert(0, self.new_element(value, false)?);
                    }
                    ("updated", [index, value]) if family == VECTOR => {
                        *elements.get_mut(static_index(index)?)? = self.new_element(value, false)?;
                    }
                    ("appended", [value]) if elements.len() < MAX_ELEMENTS => {
                        elements.push(self.new_element(value, false)?);
                    }
                    _ => return None,
                }
                Some(elements)
            }
            _ => None,
        }
    }

    fn bound(&self, name: &str) -> bool {
        self.scalars.contains(name)
            || self.sequences.contains_key(name)
            || self.sets.contains_key(name)
            || self.maps.contains_key(name)
            || self.filtered.contains_key(name)
            || self.string_keys.contains_key(name)
    }

    fn at_limit(&self) -> bool {
        self.sequences.len() + self.maps.len() + self.sets.len() + self.filtered.len() >= MAX_BINDINGS
    }

    fn binding(&mut self, stmt: &Stmt) -> Option<()> {
        if let Stmt::Assign { name, value, .. } = stmt {
            let previous = self.sequences.get(name)?;
            if !previous.rebindable {
                return None;
            }
            // Resolve the entire RHS against the old version before rebinding.
            let family = previous.family;
            // Only a persistent operation on a closed sequence constructs
            // a replacement here. An arrow from a named owner still fails.
            let value = match &value.kind {
                ExprKind::Ownership(OwnershipOp::BindingTransfer, false, rhs)
                    if matches!(rhs.kind, ExprKind::MethodCall(..)) => rhs.as_ref(),
                _ => value,
            };
            let elements = self.sequence(value, family, false)?;
            self.sequences.get_mut(name)?.elements = elements;
            return Some(());
        }
        let Stmt::Bind { kind, name, ty, init, pos } = stmt else {
            return None;
        };
        if self.bound(name)
            || matches!(name.as_str(), "_" | "Vector" | "List" | "Map" | "Set")
        {
            return None;
        }
        if *kind == BindKind::Val {
            if let ExprKind::Str(text) = &init.kind {
                self.string_keys.insert(name.clone(), text.clone());
                self.body.push(stmt.clone());
                return Some(());
            }
            let update = matches!(&init.kind, ExprKind::MethodCall(owner, op, _)
                if op == "updated" && matches!(&owner.kind, ExprKind::Var(n) if self.maps.contains_key(n)));
            if ty.is_none() && (update || factory_call(init, "Map").is_some()) {
                if self.at_limit() { return None; }
                let map = self.map_value(init)?;
                self.maps.insert(name.clone(), map);
                return Some(());
            }
        }
        if let ExprKind::Call(marker, args) = &init.kind {
            if is_marker(marker) {
                if self.at_limit() {
                    return None;
                }
                let [value] = args.as_slice() else { return None };
                if marker == MAP {
                    let map = self.map_value(value)?;
                    self.maps.insert(name.clone(), map);
                    return Some(());
                }
                if marker == SET {
                    let set = self.set_value(value)?;
                    self.sets.insert(name.clone(), set);
                    return Some(());
                }
                if let ExprKind::MethodCall(base, method, args) = &value.kind {
                    if method == "filter" && marker == VECTOR && *kind == BindKind::Val {
                        let ExprKind::Var(owner) = &base.kind else { return None };
                        let seq = self.sequences.get(owner)?;
                        let [lambda] = args.as_slice() else { return None };
                        if seq.family != VECTOR || seq.elements.is_empty() {
                            return None;
                        }
                        let mut masked = Vec::new();
                        for element in seq.elements.clone() {
                            let keep = self.temporary(apply(lambda, &[&element], "bool")?, Type::Bool);
                            masked.push((element, keep));
                        }
                        self.filtered.insert(name.clone(), masked);
                        return Some(());
                    }
                }
                let family = match marker.as_str() { VECTOR => VECTOR, FIXED => FIXED, _ => LIST };
                let elements = self.sequence(value, family, *kind == BindKind::Const)?;
                self.sequences.insert(
                    name.clone(),
                    Sequence {
                        family,
                        elements,
                        rebindable: kind.can_rebind(),
                    },
                );
                return Some(());
            }
        }
        let init = match &init.kind {
            ExprKind::MethodCall(owner, method, args) if method == "reduce" && *kind != BindKind::Const => self.reduce(owner, args)?,
            _ => self.scalar(init)?,
        };
        self.scalars.insert(name.clone());
        self.body.push(Stmt::Bind {
            kind: *kind,
            name: name.clone(),
            ty: *ty,
            init,
            pos: *pos,
        });
        Some(())
    }
}

pub(crate) fn lower(program: &mut Program) {
    if !program.classes.is_empty()
        || !program.enums.is_empty()
        || !program.actors.is_empty()
        || program.actor_interface.is_some()
        || program.funcs.len() != 1
    {
        return;
    }
    let main = &mut program.funcs[0];
    if main.name != "main" || !main.params.is_empty() || main.ret != Type::Int || main.is_generator || main.is_suspending {
        return;
    }
    let Some((Stmt::Return(Some(result), pos), bindings)) = main.body.split_last() else {
        return;
    };
    if !bindings.iter().any(|stmt| {
        matches!(stmt, Stmt::Bind { init, .. }
        if matches!(&init.kind, ExprKind::Call(marker, _) if is_marker(marker)) || factory_call(init, "Map").is_some())
    }) {
        return;
    }
    let mut scope = Scope::default();
    for stmt in bindings {
        if scope.binding(stmt).is_none() {
            return;
        }
    }
    let Some(result) = scope.scalar(result) else { return };
    scope.body.push(Stmt::Return(Some(result), *pos));
    main.body = scope.body;
}
