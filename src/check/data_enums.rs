//! Enums whose variants have fields (atto-spec decisions/2026-12-31-plain-data-enums-in-actors.md
//! and 2027-01-01-enums-own-their-fields.md). Here every field is a value: a
//! scalar, a string or another enum. So the enum is a value too, and its
//! record never changes after it is built.

use super::*;
use crate::ast::variant_parts;

type Fields = Vec<Vec<Vec<(String, Type)>>>;

/// The fields of every variant of every enum, with their types resolved.
pub(super) fn resolve_fields(
    enums: &[EnumDecl], resolve: &dyn Fn(Type) -> R<Type>, name: &dyn Fn(Type) -> String,
) -> R<Fields> {
    let mut all = Vec::with_capacity(enums.len());
    for decl in enums {
        let mut variants = Vec::with_capacity(decl.fields.len());
        for (fields, (variant, _)) in decl.fields.iter().zip(&decl.variants) {
            let mut resolved = Vec::with_capacity(fields.len());
            for (field, ty, pos) in fields {
                let ty = resolve(*ty)?;
                if !matches!(ty, Type::Int | Type::Bool | Type::Float | Type::Str | Type::Enum(_) | Type::Data(_)) {
                    return Err(Diagnostic::new(*pos, "E_UNSUPPORTED_TYPE", format!(
                        "field '{field}' of {}.{variant} has type {}; a variant can hold int, bool, float, string or another enum in the browser compiler",
                        decl.name, name(ty))));
                }
                resolved.push((field.clone(), ty));
            }
            variants.push(resolved);
        }
        all.push(variants);
    }
    for (i, decl) in enums.iter().enumerate() {
        if contains(&all, i, i, &mut BTreeSet::new()) {
            return Err(Diagnostic::new(decl.pos, "E_UNSUPPORTED_TYPE", format!(
                "enum '{}' contains itself, which the browser compiler does not support yet", decl.name)));
        }
    }
    Ok(all)
}

/// Whether a value of enum `at` can hold one of enum `wanted`.
fn contains(all: &Fields, at: usize, wanted: usize, seen: &mut BTreeSet<usize>) -> bool {
    all[at].iter().flatten().any(|(_, ty)| match ty {
        Type::Data(next) => *next as usize == wanted
            || seen.insert(*next as usize) && contains(all, *next as usize, wanted, seen),
        _ => false,
    })
}

impl FnCx<'_> {
    /// The enum and the variant that a pattern names.
    pub(super) fn variant_of(&self, pattern: &Pattern, subject: Type, pos: Pos) -> R<(String, String)> {
        let (Type::Enum(e) | Type::Data(e)) = subject else {
            let name = match pattern {
                Pattern::Variant(owner, variant) | Pattern::Fields { owner: Some(owner), variant, .. } => format!("{owner}.{variant}"),
                Pattern::Fields { variant, .. } => variant.clone(),
                _ => "this pattern".into(),
            };
            return Err(type_err(pos, format!("{name} is a variant of an enum, but the subject has type {}", self.tn(subject))));
        };
        let own = &self.g.enums[e as usize].name;
        Ok(match pattern {
            Pattern::Variant(owner, variant) => (owner.clone(), variant.clone()),
            Pattern::Fields { owner, variant, names } => {
                if let (false, Some((name, at))) = (self.g.enums[e as usize].has_fields(), names.first()) {
                    return Err(Diagnostic::new(*at, "E_UNBOUND", format!("{own}.{variant} has no field '{name}'")));
                }
                (owner.clone().unwrap_or_else(|| own.clone()), variant.clone())
            }
            _ => unreachable!("only variant patterns name a variant"),
        })
    }

    /// The tag that a pattern tests, and the fields that it binds.
    #[allow(clippy::type_complexity)]
    pub(super) fn variant_fields<'p>(&self, pattern: &'p Pattern, subject: Type, pos: Pos) -> R<(i64, Vec<(&'p str, Type, u32)>)> {
        let (owner, variant) = self.variant_of(pattern, subject, pos)?;
        let Type::Data(e) = subject else { unreachable!("checked by the caller") };
        let (found, tag) = self.find_variant(&owner, &variant, pos)?;
        if found != e {
            return Err(type_err(pos, format!("pattern {owner}.{variant} has type {owner} but the subject has type {}", self.tn(subject))));
        }
        let mut bound: Vec<(&str, Type, u32)> = Vec::new();
        if let Pattern::Fields { names, .. } = pattern {
            for (name, at) in names {
                if bound.iter().any(|(other, ..)| other == name) {
                    return Err(Diagnostic::new(*at, "E_DUPLICATE", format!("field '{name}' is named twice in this pattern")));
                }
                let (index, ty) = self.variant_field(e, tag, name, *at)?;
                bound.push((name, ty, index));
            }
        }
        Ok((tag as i64, bound))
    }

    fn find_variant(&self, owner: &str, variant: &str, pos: Pos) -> R<(u32, usize)> {
        let Some(e) = self.g.enum_(owner) else {
            return Err(Diagnostic::new(pos, "E_UNBOUND", format!("unknown enum '{owner}'")));
        };
        match self.g.enums[e as usize].variants.iter().position(|(name, _)| name == variant) {
            Some(tag) => Ok((e, tag)),
            None => Err(Diagnostic::new(pos, "E_UNBOUND", format!("enum '{owner}' has no variant '{variant}'"))),
        }
    }

    fn variant_field(&self, e: u32, tag: usize, name: &str, pos: Pos) -> R<(u32, Type)> {
        let fields = &self.g.variant_fields[e as usize][tag];
        match fields.iter().position(|(field, _)| field == name) {
            Some(index) => Ok((index as u32, fields[index].1)),
            None => {
                let decl = &self.g.enums[e as usize];
                Err(Diagnostic::new(pos, "E_UNBOUND", format!("{}.{} has no field '{name}'", decl.name, decl.variants[tag].0)))
            }
        }
    }

    /// `Level.Low`, where another variant of `Level` has fields.
    pub(super) fn plain_variant(&mut self, e: u32, tag: usize, pos: Pos) -> R<TE> {
        let missing: Vec<&str> = self.g.variant_fields[e as usize][tag].iter().map(|(name, _)| name.as_str()).collect();
        if !missing.is_empty() {
            let decl = &self.g.enums[e as usize];
            return Err(Diagnostic::new(pos, "E_ARITY", format!(
                "{}.{} needs its fields: {}", decl.name, decl.variants[tag].0, missing.join(", "))));
        }
        self.data_new(e, tag, Vec::new(), pos)
    }

    /// `Level.High { by: 2 }`. The values are evaluated in the order as written.
    pub(super) fn new_variant(&mut self, name: &str, args: &[Expr], pos: Pos) -> R<TE> {
        let (owner, variant, labels) = variant_parts(name).expect("checked by the caller");
        let (e, tag) = self.find_variant(owner, variant, pos)?;
        if let Some(me) = self.actor_name() {
            return Err(isolation(pos, me, "sibling enum", owner));
        }
        let mut values: Vec<(u32, TE)> = Vec::with_capacity(args.len());
        for (label, arg) in labels.iter().zip(args) {
            let (index, want) = self.variant_field(e, tag, label, arg.pos)?;
            if values.iter().any(|(other, _)| *other == index) {
                return Err(Diagnostic::new(arg.pos, "E_DUPLICATE", format!("field '{label}' is given twice")));
            }
            let value = self.consume_expected(arg, want)?;
            let value = if want == Type::Float && value.ty == Type::Int {
                TE { e: TExpr::IntToFloat(Box::new(value)), ty: Type::Float }
            } else { value };
            if value.ty != want {
                return Err(type_err(arg.pos, format!(
                    "field '{label}' of {owner}.{variant} must be {}, found {}", self.tn(want), self.tn(value.ty))));
            }
            values.push((index, value));
        }
        let missing: Vec<&str> = self.g.variant_fields[e as usize][tag].iter().enumerate()
            .filter(|(i, _)| !values.iter().any(|(index, _)| *index as usize == *i))
            .map(|(_, (name, _))| name.as_str()).collect();
        if !missing.is_empty() {
            return Err(Diagnostic::new(pos, "E_ARITY", format!("{owner}.{variant} needs its fields: {}", missing.join(", "))));
        }
        if !self.g.enums[e as usize].has_fields() {
            return self.enum_value(owner, variant, pos, pos);
        }
        self.data_new(e, tag, values, pos)
    }

    fn data_new(&mut self, e: u32, tag: usize, values: Vec<(u32, TE)>, pos: Pos) -> R<TE> {
        let ty = Type::Data(e);
        let size = 8 + 8 * self.g.variant_fields[e as usize][tag].len() as u32;
        let tmp = self.temp(ty, pos)?;
        Ok(TE { e: TExpr::DataNew { tag: tag as u32, size, values, tmp }, ty })
    }

    /// `a eq b`: the same variant, and every field is equal.
    pub(super) fn data_equal(&mut self, a: TE, b: TE, pos: Pos) -> R<TE> {
        let ty = a.ty;
        let Type::Data(e) = ty else { unreachable!("checked by the caller") };
        let (left, right) = (self.temp(ty, pos)?, self.temp(ty, pos)?);
        let read = |slot| Box::new(TE { e: TExpr::Local(slot), ty });
        let is = |slot, tag: usize| TE { e: TExpr::AdtIs { obj: read(slot), tag: tag as u32 }, ty: Type::Bool };
        let choose = |c, yes, no| TE { e: TExpr::Ternary(Box::new(c), Box::new(yes), Box::new(no)), ty: Type::Bool };
        let no = || TE { e: TExpr::Bool(false), ty: Type::Bool };
        let mut equal = no();
        for (tag, fields) in self.g.variant_fields[e as usize].clone().iter().enumerate().rev() {
            let mut same = TE { e: TExpr::Bool(true), ty: Type::Bool };
            for (index, (_, field)) in fields.iter().enumerate().rev() {
                let part = |slot| TE { e: TExpr::DataField(read(slot), index as u32), ty: *field };
                let test = self.binary_values(BinOp::Eq, part(left), part(right), pos)?;
                same = choose(test, same, no());
            }
            equal = choose(is(left, tag), choose(is(right, tag), same, no()), equal);
        }
        let steps = vec![TStmt::Set(left, a), TStmt::Set(right, b)];
        Ok(TE { e: TExpr::Sequence(steps, Box::new(equal)), ty: Type::Bool })
    }
}
