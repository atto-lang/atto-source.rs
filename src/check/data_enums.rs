//! Enums whose variants have fields (atto-spec decisions/2026-12-31-plain-data-enums-in-actors.md
//! and 2027-01-01-enums-own-their-fields.md). Here every field is a value: a
//! scalar, a string or another enum. So the enum is a value too, and its
//! record never changes after it is built.

use std::cell::RefCell;
use std::rc::Rc;

use super::*;
use crate::ast::variant_parts;

/// How deep the fields of an enum may nest other enums.
const MAX_ENUM_DEPTH: usize = 16;
const MAX_ENUM_COPIES: usize = 1024;

/// One enum with its type arguments, such as `Poll<int>`.
pub(super) struct Instance {
    /// Index into `Program::enums`.
    pub decl: u32,
    args: Vec<Type>,
    pub name: String,
    /// The fields of every variant.
    pub fields: Vec<Vec<(String, Type)>>,
}

/// Every enum that needs a record. `Type::Data` is an index into `made`, so two
/// types are equal exactly when the enum and all type arguments are.
pub(super) struct EnumTable<'a> {
    pub decls: &'a [EnumDecl],
    pub uses: &'a [EnumType],
    made: RefCell<Vec<Rc<Instance>>>,
    /// The enums whose fields are being resolved.
    open: RefCell<Vec<(u32, Vec<Type>)>>,
}

impl<'a> EnumTable<'a> {
    pub fn new(decls: &'a [EnumDecl], uses: &'a [EnumType]) -> Self {
        EnumTable { decls, uses, made: RefCell::default(), open: RefCell::default() }
    }

    pub fn get(&self, i: u32) -> Rc<Instance> { self.made.borrow()[i as usize].clone() }

    /// Check every declaration, also one that the program does not use.
    pub fn check_declarations(&self, scope: &TypeScope) -> R<()> {
        for (e, decl) in self.decls.iter().enumerate().filter(|(_, decl)| decl.is_data()) {
            self.instance(e as u32, vec![Type::Int; decl.params.len()], decl.pos, scope)?;
            self.complete(e as u32, decl.params.iter().map(|p| p.2.is_none().then_some(Type::Int)).collect(), decl.pos, scope)?;
        }
        Ok(())
    }

    /// The type that `Program::enum_types[i]` stands for.
    pub fn written(&self, i: u32, params: &[(&str, Type)], scope: &TypeScope) -> R<Type> {
        let EnumType { name, args, pos } = &self.uses[i as usize];
        let e = self.find(name, *pos)?;
        self.named(e, args, params, *pos, scope)
    }

    pub fn named(&self, e: u32, args: &[(Option<String>, Type, Pos)], params: &[(&str, Type)], pos: Pos, scope: &TypeScope) -> R<Type> {
        let known = self.arguments(e, args, params, pos, scope)?;
        self.complete(e, known, pos, scope)
    }

    fn find(&self, name: &str, pos: Pos) -> R<u32> {
        self.decls.iter().position(|decl| decl.name == name).map(|e| e as u32)
            .ok_or_else(|| Diagnostic::new(pos, "E_UNBOUND", format!("unknown enum '{name}'")))
    }

    /// The written type arguments in the order of the parameters.
    fn arguments(&self, e: u32, args: &[(Option<String>, Type, Pos)], params: &[(&str, Type)], pos: Pos, scope: &TypeScope) -> R<Vec<Option<Type>>> {
        let decl = &self.decls[e as usize];
        let mut known = vec![None; decl.params.len()];
        for (i, (label, ty, at)) in args.iter().enumerate() {
            let slot = match label {
                None if i < known.len() => i,
                None => return Err(Diagnostic::new(pos, "E_ARITY", format!(
                    "{} has {} type parameter(s), found {} type argument(s)", decl.name, decl.params.len(), args.len()))),
                Some(label) => decl.params.iter().position(|p| p.0 == *label)
                    .ok_or_else(|| Diagnostic::new(*at, "E_UNBOUND", format!("{} has no type parameter '{label}'", decl.name)))?,
            };
            let ty = resolve_with(*ty, params, scope)?;
            if ty == Type::Void {
                return Err(type_err(*at, format!("void cannot be a type argument of {}", decl.name)));
            }
            if known[slot].replace(ty).is_some() {
                return Err(Diagnostic::new(*at, "E_DUPLICATE", format!("type parameter '{}' is given twice", decl.params[slot].0)));
            }
        }
        Ok(known)
    }

    /// Fill in defaults. A parameter without a type is an error.
    fn complete(&self, e: u32, known: Vec<Option<Type>>, pos: Pos, scope: &TypeScope) -> R<Type> {
        let decl = &self.decls[e as usize];
        let mut args: Vec<(&str, Type)> = Vec::with_capacity(known.len());
        for (ty, (param, _, default)) in known.into_iter().zip(&decl.params) {
            let ty = match (ty, default) {
                (Some(ty), _) => ty,
                (None, Some(default)) => resolve_with(*default, &args, scope)?,
                (None, None) => return Err(type_err(pos, format!("nothing says what {param} of {0} is; write {0}<{1}>", decl.name,
                    decl.params.iter().map(|p| p.0.as_str()).collect::<Vec<_>>().join(", ")))),
            };
            args.push((param, ty));
        }
        self.instance(e, args.into_iter().map(|(_, ty)| ty).collect(), pos, scope)
    }

    fn instance(&self, e: u32, args: Vec<Type>, pos: Pos, scope: &TypeScope) -> R<Type> {
        if let Some(i) = self.made.borrow().iter().position(|made| made.decl == e && made.args == args) {
            return Ok(Type::Data(i as u32));
        }
        let decl = &self.decls[e as usize];
        let text = |ty: Type| tn_plain(ty, scope.type_names, scope.classes, self, scope.actors);
        let name = if args.is_empty() { decl.name.clone() } else {
            format!("{}<{}>", decl.name, args.iter().map(|ty| text(*ty)).collect::<Vec<_>>().join(", "))
        };
        let key = (e, args);
        if self.open.borrow().contains(&key) {
            return Err(Diagnostic::new(decl.pos, "E_UNSUPPORTED_TYPE", format!(
                "enum '{}' contains itself, which the browser compiler does not support yet", decl.name)));
        }
        if self.open.borrow().len() >= MAX_ENUM_DEPTH || self.made.borrow().len() >= MAX_ENUM_COPIES {
            return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", format!("the type arguments of enum '{}' nest too deeply", decl.name)));
        }
        self.open.borrow_mut().push(key.clone());
        let params: Vec<(&str, Type)> = decl.params.iter().map(|p| p.0.as_str()).zip(key.1.iter().copied()).collect();
        let mut variants = Vec::with_capacity(decl.fields.len());
        for (fields, (variant, _)) in decl.fields.iter().zip(&decl.variants) {
            let mut resolved = Vec::with_capacity(fields.len());
            for (field, ty, at) in fields {
                let ty = resolve_with(*ty, &params, scope)?;
                if !is_value(ty) {
                    return Err(Diagnostic::new(*at, "E_UNSUPPORTED_TYPE", format!(
                        "field '{field}' of {name}.{variant} has type {}; a variant can hold int, bool, float, string or another enum in the browser compiler",
                        text(ty))));
                }
                resolved.push((field.clone(), ty));
            }
            variants.push(resolved);
        }
        self.open.borrow_mut().pop();
        let mut made = self.made.borrow_mut();
        made.push(Rc::new(Instance { decl: e, args: key.1, name, fields: variants }));
        Ok(Type::Data(made.len() as u32 - 1))
    }

    /// Whether every type parameter in the type of a declared field is known.
    fn settled(&self, field: Type, scope: &TypeScope, known: &[(&str, Option<Type>)]) -> bool {
        match field {
            Type::Named(i) => known.iter().all(|(param, ty)| *param != scope.type_names[i as usize].0 || ty.is_some()),
            Type::EnumOf(i) => self.uses[i as usize].args.iter().all(|arg| self.settled(arg.1, scope, known)),
            _ => true,
        }
    }

    /// Learn type parameters from the value of a field.
    fn learn(&self, field: Type, found: Type, scope: &TypeScope, known: &mut [(&str, Option<Type>)]) {
        match (field, found) {
            (Type::Named(i), _) => {
                let name = &scope.type_names[i as usize].0;
                if let Some((_, ty)) = known.iter_mut().find(|(param, ty)| param == name && ty.is_none()) { *ty = Some(found); }
            }
            (Type::EnumOf(i), Type::Data(d)) => {
                let (written, value) = (&self.uses[i as usize], self.get(d));
                let decl = &self.decls[value.decl as usize];
                if decl.name != written.name { return; }
                for (at, (label, ty, _)) in written.args.iter().enumerate() {
                    let slot = label.as_ref().map_or(Some(at), |label| decl.params.iter().position(|p| p.0 == *label));
                    if let Some(found) = slot.and_then(|slot| value.args.get(slot)) { self.learn(*ty, *found, scope, known); }
                }
            }
            _ => {}
        }
    }
}

impl FnCx<'_> {
    fn with_scope<T>(&self, run: impl FnOnce(&TypeScope) -> T) -> T {
        let classes: Vec<String> = self.g.classes.iter().map(|c| c.name.clone()).collect();
        let actors: Vec<String> = self.g.actors.iter().map(|a| a.name.clone()).collect();
        run(&TypeScope { type_names: self.g.type_names, classes: &classes, enums: self.g.data, actors: &actors })
    }

    /// An owned value where `want` is expected. Only a variant and a ternary of
    /// variants need to know that; every other value has a type of its own.
    pub(super) fn consume_as(&mut self, e: &Expr, want: Type) -> R<TE> {
        let open = match &e.kind {
            ExprKind::New(name, _) => variant_parts(name).is_some(),
            ExprKind::Member(base, _) => matches!(&base.kind, ExprKind::Var(name) if self.lookup(name).is_none() && self.g.enum_(name).is_some()),
            ExprKind::Ternary(..) => true,
            _ => false,
        };
        self.expected_data = Some(want).filter(|want| open && matches!(want, Type::Data(_)));
        let value = self.consume(e);
        self.expected_data = None;
        value
    }

    /// The enum and the variant that a pattern names. The enum may have type arguments.
    pub(super) fn variant_of(&self, pattern: &Pattern, subject: Type, pos: Pos) -> R<(String, String)> {
        let e = match subject {
            Type::Enum(e) => e,
            Type::Data(d) => self.g.data.get(d).decl,
            _ => {
                let name = match pattern {
                    Pattern::Variant(owner, variant) | Pattern::Fields { owner: Some(owner), variant, .. } => format!("{}.{variant}", split(owner).0),
                    Pattern::Fields { variant, .. } => variant.clone(),
                    _ => "this pattern".into(),
                };
                return Err(type_err(pos, format!("{name} is a variant of an enum, but the subject has type {}", self.tn(subject))));
            }
        };
        let decl = &self.g.enums[e as usize];
        Ok(match pattern {
            Pattern::Variant(owner, variant) => (owner.clone(), variant.clone()),
            Pattern::Fields { owner, variant, names } => {
                if let (false, Some((name, at))) = (decl.is_data(), names.first()) {
                    return Err(Diagnostic::new(*at, "E_UNBOUND", format!("{}.{variant} has no field '{name}'", decl.name)));
                }
                (owner.clone().unwrap_or_else(|| decl.name.clone()), variant.clone())
            }
            _ => unreachable!("only variant patterns name a variant"),
        })
    }

    /// The tag that a pattern tests, and the fields that it binds.
    #[allow(clippy::type_complexity)]
    pub(super) fn variant_fields<'p>(&self, pattern: &'p Pattern, subject: Type, pos: Pos) -> R<(i64, Vec<(&'p str, Type, u32)>)> {
        let (owner, variant) = self.variant_of(pattern, subject, pos)?;
        let Type::Data(d) = subject else { unreachable!("checked by the caller") };
        let (owner, written) = split(&owner);
        let (found, tag) = self.find_variant(owner, &variant, pos)?;
        let named = match written {
            Some(written) => self.with_scope(|scope| self.g.data.written(written, &[], scope))?,
            None if found == self.g.data.get(d).decl => subject,
            None => Type::Enum(found),
        };
        if named != subject {
            return Err(type_err(pos, format!("pattern {owner}.{variant} has type {} but the subject has type {}", self.tn(named), self.tn(subject))));
        }
        let mut bound: Vec<(&str, Type, u32)> = Vec::new();
        if let Pattern::Fields { names, .. } = pattern {
            for (name, at) in names {
                if bound.iter().any(|(other, ..)| other == name) {
                    return Err(Diagnostic::new(*at, "E_DUPLICATE", format!("field '{name}' is named twice in this pattern")));
                }
                let index = self.variant_field(found, tag, name, *at)?;
                bound.push((name, self.g.data.get(d).fields[tag][index].1, index as u32));
            }
        }
        Ok((tag as i64, bound))
    }

    fn find_variant(&self, owner: &str, variant: &str, pos: Pos) -> R<(u32, usize)> {
        let e = self.g.data.find(owner, pos)?;
        match self.g.enums[e as usize].variants.iter().position(|(name, _)| name == variant) {
            Some(tag) => Ok((e, tag)),
            None => Err(Diagnostic::new(pos, "E_UNBOUND", format!("enum '{owner}' has no variant '{variant}'"))),
        }
    }

    fn variant_field(&self, e: u32, tag: usize, name: &str, pos: Pos) -> R<usize> {
        let decl = &self.g.enums[e as usize];
        decl.fields[tag].iter().position(|(field, ..)| field == name).ok_or_else(||
            Diagnostic::new(pos, "E_UNBOUND", format!("{}.{} has no field '{name}'", decl.name, decl.variants[tag].0)))
    }

    /// `Level.High { by: 2 }`. The values are evaluated in the order as written.
    /// Type arguments come from the source, then from the expected type, then
    /// from the fields, then from defaults
    /// (atto-spec decisions/2027-01-01-generic-enum-variants.md).
    pub(super) fn new_variant(&mut self, name: &str, args: &[Expr], pos: Pos) -> R<TE> {
        let expected = self.expected_data.take();
        let (owner, variant, labels) = variant_parts(name).expect("checked by the caller");
        let (owner, written) = split(owner);
        let (e, tag) = self.find_variant(owner, variant, pos)?;
        if let Some(me) = self.actor_name() {
            return Err(isolation(pos, me, "sibling enum", owner));
        }
        let g = self.g;
        let decl = &g.enums[e as usize];
        let mut known: Vec<(&str, Option<Type>)> = decl.params.iter().map(|p| (p.0.as_str(), None)).collect();
        if let Some(written) = written {
            let given = self.with_scope(|scope| g.data.arguments(e, &g.data.uses[written as usize].args, &[], pos, scope))?;
            for (slot, ty) in known.iter_mut().zip(given) { slot.1 = ty; }
        }
        if let Some(Type::Data(want)) = expected {
            let want = g.data.get(want);
            if want.decl == e {
                for (slot, ty) in known.iter_mut().zip(&want.args) { slot.1 = slot.1.or(Some(*ty)); }
            }
        }
        let mut values: Vec<(u32, TE)> = Vec::with_capacity(args.len());
        for (label, arg) in labels.iter().zip(args) {
            let index = self.variant_field(e, tag, label, arg.pos)?;
            if values.iter().any(|(other, _)| *other as usize == index) {
                return Err(Diagnostic::new(arg.pos, "E_DUPLICATE", format!("field '{label}' is given twice")));
            }
            let declared = decl.fields[tag][index].1;
            let want = self.with_scope(|scope| g.data.settled(declared, scope, &known).then(|| {
                let params: Vec<(&str, Type)> = known.iter().filter_map(|(param, ty)| ty.map(|ty| (*param, ty))).collect();
                resolve_with(declared, &params, scope)
            })).transpose()?;
            let value = match want {
                Some(want) => self.consume_expected(arg, want)?,
                None => self.consume(arg)?,
            };
            let value = if want == Some(Type::Float) && value.ty == Type::Int {
                TE { e: TExpr::IntToFloat(Box::new(value)), ty: Type::Float }
            } else { value };
            match want {
                Some(want) if value.ty != want => return Err(type_err(arg.pos, format!(
                    "field '{label}' of {owner}.{variant} must be {}, found {}", self.tn(want), self.tn(value.ty)))),
                Some(_) => {}
                None => self.with_scope(|scope| g.data.learn(declared, value.ty, scope, &mut known)),
            }
            values.push((index as u32, value));
        }
        let missing: Vec<&str> = decl.fields[tag].iter().enumerate()
            .filter(|(i, _)| !values.iter().any(|(index, _)| *index as usize == *i))
            .map(|(_, (name, ..))| name.as_str()).collect();
        if !missing.is_empty() {
            return Err(Diagnostic::new(pos, "E_ARITY", format!("{owner}.{variant} needs its fields: {}", missing.join(", "))));
        }
        if !decl.is_data() {
            return self.enum_value(owner, variant, pos, pos);
        }
        let ty = self.with_scope(|scope| g.data.complete(e, known.into_iter().map(|(_, ty)| ty).collect(), pos, scope))?;
        let Type::Data(d) = ty else { unreachable!("an enum with a record") };
        // A field whose type was learned later in the list has to fit as well.
        for (index, value) in &values {
            let (field, want) = &g.data.get(d).fields[tag][*index as usize];
            if value.ty != *want {
                return Err(type_err(pos, format!("field '{field}' of {owner}.{variant} must be {}, found {}", self.tn(*want), self.tn(value.ty))));
            }
        }
        let size = 8 + 8 * decl.fields[tag].len() as u32;
        let tmp = self.temp(ty, pos)?;
        Ok(TE { e: TExpr::DataNew { tag: tag as u32, size, values, tmp }, ty })
    }

    /// `a eq b`: the same variant, and every field is equal.
    pub(super) fn data_equal(&mut self, a: TE, b: TE, pos: Pos) -> R<TE> {
        let ty = a.ty;
        let Type::Data(d) = ty else { unreachable!("checked by the caller") };
        let (left, right) = (self.temp(ty, pos)?, self.temp(ty, pos)?);
        let read = |slot| Box::new(TE { e: TExpr::Local(slot), ty });
        let is = |slot, tag: usize| TE { e: TExpr::AdtIs { obj: read(slot), tag: tag as u32 }, ty: Type::Bool };
        let choose = |c, yes, no| TE { e: TExpr::Ternary(Box::new(c), Box::new(yes), Box::new(no)), ty: Type::Bool };
        let no = || TE { e: TExpr::Bool(false), ty: Type::Bool };
        let mut equal = no();
        for (tag, fields) in self.g.data.get(d).fields.iter().enumerate().rev() {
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

/// `Poll#3` is `Poll` with the type arguments `Program::enum_types[3]`.
fn split(owner: &str) -> (&str, Option<u32>) {
    match owner.split_once('#') {
        Some((name, i)) => (name, i.parse().ok()),
        None => (owner, None),
    }
}
