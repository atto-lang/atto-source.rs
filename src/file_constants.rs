//! `define [pub] const T name = value;` of a file, namespace or module
//! (atto-spec language/file-module-const-v1.md): the constants that are known
//! at compile time.
//!
//! A constant is a declaration. The checker finds it after the locals, so a
//! local or parameter of the same name hides it, and puts its value in place
//! of the name. Every constant is evaluated, also one that nothing uses.
//! Constants that read the environment at the start of a program are refused.
use std::cmp::Ordering;
use std::collections::BTreeMap;

use crate::ast::{BinOp, ConstDecl, Expr, ExprKind, Program, Type, UnOp};
use crate::diag::{Diagnostic, Pos};
use crate::module_lower::{member_name, member_owner};

type R<T> = Result<T, Diagnostic>;
/// How many constants one value may go through.
const MAX_CHAIN: usize = 128;
const MAX_TEXT: usize = 1 << 16;

fn err(pos: Pos, code: &'static str, message: impl Into<String>) -> Diagnostic { Diagnostic::new(pos, code, message) }

#[derive(Clone, Debug, PartialEq)]
enum Value { Int(i64), Bool(bool), Double(f64), Text(String) }

impl Value {
    fn ty(&self) -> Type {
        match self { Value::Int(_) => Type::Int, Value::Bool(_) => Type::Bool, Value::Double(_) => Type::Float, Value::Text(_) => Type::Str }
    }
    fn name(&self) -> &'static str { type_name(self.ty()).unwrap_or("value") }
    /// The literal that stands for this value at `pos`.
    fn literal(&self, pos: Pos) -> Expr {
        let kind = match self {
            Value::Int(n) if *n < 0 => {
                let size = n.unsigned_abs();
                let size = Expr { kind: ExprKind::Int((size <= i64::MAX as u64).then_some(size)), pos };
                ExprKind::Unary(UnOp::Neg, Box::new(size))
            }
            Value::Int(n) => ExprKind::Int(Some(*n as u64)),
            Value::Bool(b) => ExprKind::Bool(*b),
            Value::Double(x) => ExprKind::Float(x.to_bits()),
            Value::Text(text) => ExprKind::Str(text.clone()),
        };
        Expr { kind, pos }
    }
}

fn type_name(ty: Type) -> Option<&'static str> {
    Some(match ty { Type::Int => "int", Type::Bool => "bool", Type::Float => "double", Type::Str => "string", _ => return None })
}

/// Where a name is used: which constants it may mean without a qualifier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    File,
    /// Inside a module, or inside an imported file, which is one here.
    Module(String),
    /// A lambda that was lifted out of its function: `function_values` has put
    /// the constants in already, where the names around it were known.
    Lifted,
}

impl Scope {
    /// The scope of the code that belongs to this function or type.
    pub(crate) fn of(symbol: &str) -> Self {
        match member_owner(symbol) {
            Some(owner) => Scope::Module(owner.to_owned()),
            None if symbol.starts_with('$') => Scope::Lifted,
            None => Scope::File,
        }
    }
}

/// The constants of a program, by their linked names.
#[derive(Default)]
pub(crate) struct Table {
    values: BTreeMap<String, Value>,
    /// See `Program::inherited`.
    inherited: Vec<(Pos, String)>,
}

impl Table {
    pub(crate) fn read(p: &Program) -> R<Self> {
        let mut decls: BTreeMap<&str, &ConstDecl> = BTreeMap::new();
        let types = p.classes.iter().map(|c| &c.name).chain(p.enums.iter().map(|e| &e.name)).chain(p.actors.iter().map(|a| &a.name));
        let taken: std::collections::BTreeSet<&str> = p.funcs.iter().map(|f| &f.name).chain(types).map(String::as_str).collect();
        // Imported names come last: one of a file that became part of this same
        // unit, `limit = limit`, is the declaration that is here already.
        let (own, imported): (Vec<&ConstDecl>, Vec<&ConstDecl>) = p.consts.iter().partition(|c| c.ty.is_some());
        for c in own.into_iter().chain(imported) {
            if c.ty.is_none() && decls.contains_key(c.name.as_str())
                && matches!(&c.value.kind, ExprKind::Var(target) if here(&Scope::of(&c.name), target) == c.name) { continue; }
            if taken.contains(c.name.as_str()) || decls.insert(&c.name, c).is_some() {
                return Err(err(c.pos, "E_DUPLICATE", format!("'{}' is declared twice", crate::module_lower::written_name(&c.name))));
            }
        }
        let mut reader = Reader { decls, done: BTreeMap::new(), open: Vec::new() };
        for c in &p.consts { reader.constant(&c.name, c.pos)?; }
        Ok(Self { values: reader.done, inherited: p.inherited.clone() })
    }

    /// The literal that `name` stands for at `pos`, if it is a constant there.
    pub(crate) fn literal(&self, scope: &Scope, name: &str, pos: Pos) -> Option<Expr> {
        if self.values.is_empty() { return None; }
        if *scope == Scope::Lifted && member_owner(name).is_none() { return None; }
        let found = resolve(|name| self.values.contains_key(name), scope, name)?;
        Some(self.values[&found].literal(pos))
    }

    /// The type that the method of `class` whose name is at `pos` was written
    /// in: an inherited one still means the names of that type's file.
    pub(crate) fn method_home<'a>(&'a self, class: &'a str, pos: Pos) -> &'a str {
        let from = self.inherited.iter().find(|(at, _)| (at.line, at.col) == (pos.line, pos.col));
        from.map_or(class, |(_, from)| from)
    }

    /// The same program with constants in the initializers of fields, where no
    /// local can hide them.
    pub(crate) fn in_fields(&self, p: &Program) -> Program {
        let mut p = p.clone();
        for class in &mut p.classes {
            let scope = Scope::of(&class.name);
            for init in class.fields.iter_mut().filter_map(|f| f.init.as_mut()) { self.replace(init, &scope); }
        }
        for actor in &mut p.actors {
            let scope = Scope::of(&actor.name);
            for init in actor.fields.iter_mut().filter_map(|f| f.init.as_mut()) { self.replace(init, &scope); }
        }
        p
    }

    fn replace(&self, e: &mut Expr, scope: &Scope) {
        match &mut e.kind {
            ExprKind::Var(name) => if let Some(literal) = self.literal(scope, name, e.pos) { *e = literal; },
            ExprKind::Unary(_, a) | ExprKind::Ascribe(a, _, _) => self.replace(a, scope),
            ExprKind::Binary(_, a, b) => { self.replace(a, scope); self.replace(b, scope); }
            ExprKind::Ternary(c, a, b) => for e in [c, a, b] { self.replace(e, scope); },
            _ => {}
        }
    }
}

/// The linked name of something called `name` that belongs to `scope` itself.
fn here(scope: &Scope, name: &str) -> String {
    match scope { Scope::Module(owner) if member_owner(name).is_none() => member_name(owner, name), _ => name.to_owned() }
}

/// The linked name that `name` means in `scope`.
fn resolve(known: impl Fn(&str) -> bool, scope: &Scope, name: &str) -> Option<String> {
    let found = Some(here(scope, name)).filter(|name| known(name));
    // A module also sees the constants of its file. An imported file is a
    // module here, and does not see those of the program's file.
    let imported = matches!(scope, Scope::Module(owner) if owner.starts_with(crate::linker::MODULE_ID));
    found.or_else(|| Some(name.to_owned()).filter(|name| !imported && known(name)))
}

struct Reader<'a> {
    decls: BTreeMap<&'a str, &'a ConstDecl>,
    done: BTreeMap<String, Value>,
    /// Constants whose value is being read.
    open: Vec<&'a str>,
}

impl Reader<'_> {
    /// `name` is a linked name that `decls` holds.
    fn constant(&mut self, name: &str, used: Pos) -> R<Value> {
        if let Some(value) = self.done.get(name) { return Ok(value.clone()); }
        let Some((&name, &decl)) = self.decls.get_key_value(name) else {
            return Err(Diagnostic::unresolved_value(used, name));
        };
        let written = || crate::module_lower::written_name(name);
        if self.open.contains(&name) {
            return Err(err(used, "E_CONST_CYCLE", format!("the value of constant '{}' depends on itself", written())));
        }
        if self.open.len() >= MAX_CHAIN {
            return Err(err(used, "E_SOURCE_LIMIT", format!("a constant depends on more than {MAX_CHAIN} others in a row")));
        }
        self.open.push(name);
        let value = match (&decl.ty, &decl.value.kind) {
            (None, ExprKind::Var(target)) => {
                // The linker checked the import. The target may also be in the
                // program's file, which other code of this file does not see.
                let target = resolve(|known| known != name && self.decls.contains_key(known), &Scope::of(name), target)
                    .unwrap_or_else(|| target.clone());
                self.constant(&target, decl.pos)?
            }
            _ => self.value(&decl.value, &Scope::of(name))?,
        };
        self.open.pop();
        if let Some(ty) = decl.ty.filter(|ty| *ty != value.ty()) {
            return Err(err(decl.value.pos, "E_CONST_TYPE", format!(
                "constant '{}' has type {} but its value has type {}", written(), type_name(ty).unwrap_or("?"), value.name())));
        }
        self.done.insert(name.to_owned(), value.clone());
        Ok(value)
    }

    fn value(&mut self, e: &Expr, scope: &Scope) -> R<Value> {
        Ok(match &e.kind {
            ExprKind::Int(Some(n)) if *n <= i64::MAX as u64 => Value::Int(*n as i64),
            ExprKind::Int(_) => return Err(overflow(e.pos)),
            ExprKind::Bool(b) => Value::Bool(*b),
            ExprKind::Float(bits) => Value::Double(f64::from_bits(*bits)),
            ExprKind::Str(text) => Value::Text(text.clone()),
            ExprKind::Var(name) => {
                match resolve(|name| self.decls.contains_key(name), scope, name) {
                    Some(found) => self.constant(&found, e.pos)?,
                    None => return Err(Diagnostic::unresolved_value(e.pos, name)),
                }
            }
            ExprKind::Unary(op, inner) => {
                if let (UnOp::Neg, ExprKind::Int(None)) = (op, &inner.kind) { return Ok(Value::Int(i64::MIN)); }
                match (op, self.value(inner, scope)?) {
                    (UnOp::Neg, Value::Int(n)) => Value::Int(n.checked_neg().ok_or_else(|| overflow(e.pos))?),
                    (UnOp::Neg, Value::Double(x)) => Value::Double(-x),
                    (UnOp::Plus, v @ (Value::Int(_) | Value::Double(_))) => v,
                    (UnOp::Not, Value::Bool(b)) => Value::Bool(!b),
                    (UnOp::BitNot, Value::Int(n)) => Value::Int(!n),
                    (op, v) => return Err(err(e.pos, "E_TYPE", format!("unary '{}' does not take a {}",
                        match op { UnOp::Neg => "-", UnOp::Plus => "+", UnOp::Not => "!", UnOp::BitNot => "~" }, v.name()))),
                }
            }
            ExprKind::Binary(..) => {
                // A long sum leans to the left: walk down without recursion.
                let (mut left, mut rest) = (e, Vec::new());
                while let ExprKind::Binary(op, a, b) = &left.kind { rest.push((*op, &**b, left.pos)); left = a; }
                let mut value = self.value(left, scope)?;
                for (op, right, pos) in rest.into_iter().rev() {
                    let right = self.value(right, scope)?;
                    value = binary(op, value, right, pos)?;
                }
                value
            }
            ExprKind::Ternary(condition, yes, no) => {
                let Value::Bool(chosen) = self.value(condition, scope)? else {
                    return Err(err(condition.pos, "E_TYPE", "a condition needs a bool"));
                };
                let (taken, other) = if chosen { (yes, no) } else { (no, yes) };
                let value = self.value(taken, scope)?;
                // Only the chosen side has a value, but both must be constant.
                match self.value(other, scope) {
                    Ok(other) if other.ty() != value.ty() =>
                        return Err(err(e.pos, "E_TYPE", format!("the two values have different types, {} and {}", value.name(), other.name()))),
                    Err(d) if d.code != "E_CONST_OVERFLOW" => return Err(d),
                    _ => value,
                }
            }
            ExprKind::Ascribe(inner, ty, _) => {
                let value = self.value(inner, scope)?;
                if value.ty() != *ty { return Err(err(e.pos, "E_CONST", "a constant cannot convert its value to another type")); }
                value
            }
            ExprKind::Call(name, args) if matches!(name.as_str(), "And" | "Or" | "Xor") && args.len() == 2 => {
                let (a, b) = (self.value(&args[0], scope)?, self.value(&args[1], scope)?);
                binary(match name.as_str() { "And" => BinOp::And, "Or" => BinOp::Or, _ => BinOp::Xor }, a, b, e.pos)?
            }
            ExprKind::MethodCall(base, name, _) if name == "read_env" && environment(base) => return Err(err(e.pos, "E_UNSUPPORTED",
                "constants that read the environment are not supported by the browser compiler yet")),
            _ => return Err(err(e.pos, "E_CONST", "the value of a constant must be known at compile time")),
        })
    }
}

/// `os` or `std.env`.
fn environment(base: &Expr) -> bool {
    match &base.kind {
        ExprKind::Var(name) => name == "os",
        ExprKind::Member(std, env) => env == "env" && matches!(&std.kind, ExprKind::Var(name) if name == "std"),
        _ => false,
    }
}

fn overflow(pos: Pos) -> Diagnostic {
    err(pos, "E_CONST_OVERFLOW", "signed 64-bit arithmetic overflow in a compile-time constant")
}

fn binary(op: BinOp, a: Value, b: Value, pos: Pos) -> R<Value> {
    use Value::{Bool, Double, Int, Text};
    let int = |value: Option<i64>| value.map(Int).ok_or_else(|| overflow(pos));
    let ordered = |order: Option<Ordering>| Bool(match op {
        BinOp::Eq => order == Some(Ordering::Equal),
        BinOp::Ne => order != Some(Ordering::Equal),
        BinOp::Lt => order == Some(Ordering::Less),
        BinOp::Le => matches!(order, Some(Ordering::Less | Ordering::Equal)),
        BinOp::Gt => order == Some(Ordering::Greater),
        _ => matches!(order, Some(Ordering::Greater | Ordering::Equal)),
    });
    let compares = matches!(op, BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge);
    Ok(match (a, b) {
        (Int(a), Int(b)) if compares => ordered(Some(a.cmp(&b))),
        (Double(a), Double(b)) if compares => ordered(a.partial_cmp(&b)),
        (Int(a), Double(b)) if compares => ordered(compare(a, b)),
        (Double(a), Int(b)) if compares => ordered(compare(b, a).map(Ordering::reverse)),
        (Text(a), Text(b)) if matches!(op, BinOp::Eq | BinOp::Ne) => ordered(Some(a.cmp(&b))),
        (Bool(a), Bool(b)) => match op {
            BinOp::Eq => Bool(a == b),
            BinOp::Ne | BinOp::Xor | BinOp::BitXor => Bool(a != b),
            BinOp::And => Bool(a && b),
            BinOp::Or => Bool(a || b),
            _ => return Err(mismatch(op, &Bool(a), &Bool(b), pos)),
        },
        (Int(a), Int(b)) => match op {
            BinOp::Add => int(a.checked_add(b))?,
            BinOp::Sub => int(a.checked_sub(b))?,
            BinOp::Mul => int(a.checked_mul(b))?,
            // `/` is a double, also of two ints.
            BinOp::Div => Double(a as f64 / b as f64),
            BinOp::BitAnd => Int(a & b),
            BinOp::BitOr => Int(a | b),
            BinOp::BitXor => Int(a ^ b),
            BinOp::Shl | BinOp::LShr | BinOp::AShr => {
                if !(0..64).contains(&b) { return Err(err(pos, "E_SHIFT_DISTANCE", "shift distance must be in 0..63")); }
                Int(match op { BinOp::Shl => a << b, BinOp::AShr => a >> b, _ => ((a as u64) >> b) as i64 })
            }
            _ => return Err(mismatch(op, &Int(a), &Int(b), pos)),
        },
        (Text(a), Text(b)) if op == BinOp::Add => {
            if a.len() + b.len() > MAX_TEXT { return Err(err(pos, "E_SOURCE_LIMIT", "a constant string is too long")); }
            Text(a + &b)
        }
        (a, b) => {
            let number = |v: &Value| match v { Int(n) => Some(*n as f64), Double(x) => Some(*x), _ => None };
            let (Some(x), Some(y)) = (number(&a), number(&b)) else { return Err(mismatch(op, &a, &b, pos)) };
            Double(match op {
                BinOp::Add => x + y,
                BinOp::Sub => x - y,
                BinOp::Mul => x * y,
                BinOp::Div => x / y,
                _ => return Err(mismatch(op, &a, &b, pos)),
            })
        }
    })
}

fn mismatch(op: BinOp, a: &Value, b: &Value, pos: Pos) -> Diagnostic {
    err(pos, "E_TYPE", format!("'{}' does not take {} and {} in a constant", op.symbol(), a.name(), b.name()))
}

/// An int beside a double, without rounding the int.
fn compare(a: i64, b: f64) -> Option<Ordering> {
    const LIMIT: f64 = 9_223_372_036_854_775_808.0; // 2^63
    if b.is_nan() { return None; }
    if b >= LIMIT { return Some(Ordering::Less); }
    if b < -LIMIT { return Some(Ordering::Greater); }
    Some(a.cmp(&(b.trunc() as i64)).then(0.0.partial_cmp(&b.fract())?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_int_beside_a_double_is_not_rounded() {
        assert_eq!(compare(9_007_199_254_740_993, 9_007_199_254_740_992.0), Some(Ordering::Greater));
        assert_eq!(compare(i64::MAX, 9_223_372_036_854_775_808.0), Some(Ordering::Less));
        assert_eq!(compare(i64::MIN, -9_223_372_036_854_775_808.0), Some(Ordering::Equal));
        assert_eq!(compare(-1, -1.5), Some(Ordering::Greater));
        assert_eq!(compare(1, 1.5), Some(Ordering::Less));
        assert_eq!(compare(0, f64::NAN), None);
    }

    #[test]
    fn every_int_has_a_literal() {
        let pos = Pos::default();
        for n in [0, 1, -1, i64::MAX, i64::MIN] {
            let mut reader = Reader { decls: BTreeMap::new(), done: BTreeMap::new(), open: Vec::new() };
            assert_eq!(reader.value(&Value::Int(n).literal(pos), &Scope::File).unwrap(), Value::Int(n));
        }
    }
}
