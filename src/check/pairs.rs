//! Making a `Pair<V>`. `crate::pair_value` declares the classes.

use super::*;
use crate::pair_value::{self, ANY, KEY, VALUE};

/// The value type, if this is a pair.
pub(super) fn is_pair(g: &Globals, ty: Type) -> Option<Type> {
    let Type::Class(c) = ty else { return None };
    pair_value::value(&g.classes.get(c as usize)?.name)
}

/// `first` and `second` are the names that earlier compilers used.
pub(super) fn member(g: &Globals, ty: Type, name: &str) -> Option<&'static str> {
    is_pair(g, ty)?;
    match name { "first" => Some(KEY), "second" => Some(VALUE), _ => None }
}

impl FnCx<'_> {
    /// `key := value`, `Pair.of(key, value)` and `Pair.of<V>(key, value)`.
    /// Key and value evaluate from left to right, each exactly once.
    pub(super) fn new_pair(&mut self, class: &str, args: &[Expr], pos: Pos) -> R<TE> {
        if matches!(self.owner, Owner::FieldInit { .. }) {
            return Err(Diagnostic::new(pos, "E_UNSUPPORTED", "a pair in a field initializer"));
        }
        let [key, value] = args else {
            return Err(Diagnostic::new(pos, "E_ARITY", format!("Pair.of expects a key and a value, got {} argument(s)", args.len())));
        };
        let k = self.consume(key)?;
        if k.ty != Type::Str {
            return Err(type_err(key.pos, format!("the key of a pair is a string, found {}", self.tn(k.ty))));
        }
        self.type_name_is_no_value(value)?;
        let want = pair_value::value(class);
        let v = match want {
            Some(ty) => self.consume_expected(value, ty)?,
            None => self.consume(value)?,
        };
        if let Some(want) = want.filter(|want| *want != v.ty) {
            return Err(type_err(value.pos, format!("this pair holds {} values, found {}", self.tn(want), self.tn(v.ty))));
        }
        let Some(c) = pair_value::class_for(v.ty).and_then(|name| self.g.class(name)) else {
            return Err(Diagnostic::new(value.pos, "E_UNSUPPORTED", format!(
                "a pair of {} is not supported yet; the value can be int, float, bool or string", self.tn(v.ty))));
        };
        debug_assert!(class == ANY || want.is_some());
        Ok(TE { e: TExpr::Call(self.g.classes[c as usize].new_idx, vec![k, v]), ty: Type::Class(c) })
    }

    /// A `const` pair needs a key and a value that the compiler knows, or
    /// another `const` pair.
    pub(super) fn const_pair(&self, init: &Expr, v: &TE) -> R<()> {
        let known = match &v.e {
            TExpr::Local(slot) => self.const_pairs.contains(slot),
            TExpr::Call(index, parts) if self.g.classes.iter().any(|c| c.new_idx == *index) =>
                parts.iter().try_fold(true, |all, part| Ok::<_, Diagnostic>(all && self.constant_part(part, init.pos)?))?,
            _ => false,
        };
        if known { return Ok(()); }
        Err(Diagnostic::new(init.pos, "E_PAIR_CONSTEXPR",
            "a const pair needs a value that is known at compile time; use val for a value computed at run time"))
    }

    fn constant_part(&self, part: &TE, pos: Pos) -> R<bool> {
        Ok(match &part.e {
            TExpr::I64(_) | TExpr::F64(_) | TExpr::Bool(_) | TExpr::StrConst(..) => true,
            _ => part.ty == Type::Int && checked_const_i64::evaluate(part, &self.const_scalars, pos)?.is_some(),
        })
    }
}
