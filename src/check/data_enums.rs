//! Enums whose variants have fields (atto-spec decisions/2026-12-31-plain-data-enums-in-actors.md
//! and 2027-01-01-enums-own-their-fields.md). A record never changes after it
//! is built.
//!
//! When every field is a value (a scalar, a string or an enum of values), the
//! enum is a value too: `Type::Data`. Any other enum owns something, so it has
//! one owner. Each of those gets a private class without members, like arrays,
//! and then the rules for objects decide about loans, moves and loops.

use std::borrow::Cow;
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

use super::*;
use crate::ast::variant_parts;

/// How deep the fields of an enum may nest other enums.
const MAX_ENUM_DEPTH: usize = 16;
const MAX_ENUM_COPIES: usize = 1024;
/// Start of the class name of an enum that owns something. No source can spell it.
const OWNING: &str = "enum ";
/// Not errors: start again, with what is known now.
const FOUND_CYCLE: &str = "E_ENUM_CYCLE";
const FOUND_OWNER: &str = "E_ENUM_OWNER";

/// One enum with its type arguments, such as `Poll<int>`.
pub(super) struct Instance {
    /// Index into `Program::enums`.
    pub decl: u32,
    args: Vec<Type>,
    pub name: String,
    fields: OnceCell<Vec<Vec<(String, Type)>>>,
}

impl Instance {
    /// The fields of every variant.
    pub fn fields(&self) -> &[Vec<(String, Type)>] { self.fields.get().expect("a resolved enum") }
}

/// The name of a class as an error shows it.
pub(super) fn shown(class: &str) -> &str { class.strip_prefix(OWNING).unwrap_or(class) }
pub(super) fn is_owning_class(class: &str) -> bool { class.starts_with(OWNING) }

/// Every enum that needs a record. `Type::Data` is an index into `made`, so two
/// types are equal exactly when the enum and all type arguments are.
pub(super) struct EnumTable<'a> {
    pub decls: &'a [EnumDecl],
    pub uses: &'a [EnumType],
    made: RefCell<Vec<Rc<Instance>>>,
    /// Indices into `made` of the enums that own something. Number `i` has the
    /// class `first_class + i`.
    owning: RefCell<Vec<usize>>,
    first_class: usize,
    /// How many of those classes the program being checked declares.
    declared: Cell<usize>,
    /// Enums that were found inside themselves, which makes them owners.
    cycles: RefCell<Vec<(u32, Vec<Type>)>>,
    /// The enums whose fields are being resolved.
    open: RefCell<Vec<(u32, Vec<Type>)>>,
}

impl<'a> EnumTable<'a> {
    pub fn new(p: &'a Program) -> Self {
        EnumTable {
            decls: &p.enums, uses: &p.enum_types, first_class: p.classes.len(), declared: Cell::new(usize::MAX),
            made: RefCell::default(), owning: RefCell::default(), cycles: RefCell::default(), open: RefCell::default(),
        }
    }

    pub fn get(&self, i: u32) -> Rc<Instance> { self.made.borrow()[i as usize].clone() }

    /// The enum that a type is, when a value of it is a record.
    pub fn of(&self, ty: Type) -> Option<Rc<Instance>> {
        match ty {
            Type::Data(i) => Some(self.get(i)),
            Type::Class(c) => self.owning.borrow().get((c as usize).checked_sub(self.first_class)?).map(|&i| self.get(i as u32)),
            _ => None,
        }
    }

    /// Find the enums that the source writes, then run `check` with a class for
    /// each one that owns something. An inferred `Poll.Ready { value: new T() }`
    /// can show up later; then `check` runs again.
    pub fn with_classes<T>(p: &Program, mut check: impl FnMut(&Program, &EnumTable) -> R<T>) -> R<T> {
        let table = EnumTable::new(p);
        if !p.enums.iter().any(EnumDecl::is_data) { return check(p, &table); }
        let classes: Vec<String> = p.classes.iter().map(|c| c.name.clone()).collect();
        let actors: Vec<String> = p.actors.iter().map(|a| a.name.clone()).collect();
        table.check_declarations(&TypeScope { type_names: &p.type_names, classes: &classes, enums: &table, actors: &actors })?;
        loop {
            let owners = table.owning.borrow().len();
            table.declared.set(owners);
            let mut program = Cow::Borrowed(p);
            for &i in table.owning.borrow().iter() {
                let made = table.get(i as u32);
                program.to_mut().classes.push(ClassDecl {
                    bases: Vec::new(), implements: Vec::new(), name: format!("{OWNING}{}", made.name),
                    pos: table.decls[made.decl as usize].pos, public: false, state_container: false,
                    fields: Vec::new(), ctor: None, methods: Vec::new(),
                });
            }
            let result = check(&program, &table);
            if table.owning.borrow().len() == owners { return result; }
        }
    }

    /// Check every declaration, also one that the program does not use.
    pub fn check_declarations(&self, scope: &TypeScope) -> R<()> {
        for (e, decl) in self.decls.iter().enumerate().filter(|(_, decl)| decl.is_data()) {
            self.instance(e as u32, vec![Type::Int; decl.params.len()], decl.pos, scope)?;
            self.complete(e as u32, decl.params.iter().map(|p| p.2.is_none().then_some(Type::Int)).collect(), decl.pos, scope)?;
        }
        // Every written type that no type parameter stands in. Errors in them are
        // reported where they are used.
        for (i, _) in self.uses.iter().enumerate() {
            let _ = self.written(i as u32, &[], scope);
            self.open.borrow_mut().clear();
        }
        self.check_possible()
    }

    /// An enum needs a variant that can be built without another value of it.
    fn check_possible(&self) -> R<()> {
        let made = self.made.borrow().clone();
        let mut possible = vec![false; made.len()];
        let index = |ty: Type| self.of(ty).and_then(|one| made.iter().position(|other| Rc::ptr_eq(other, &one)));
        loop {
            let found = made.iter().enumerate().position(|(i, one)| !possible[i] && one.fields.get().is_none_or(|variants|
                variants.iter().any(|fields| fields.iter().all(|(_, ty)| index(*ty).is_none_or(|at| possible[at])))));
            match found { Some(i) => possible[i] = true, None => break }
        }
        match possible.iter().position(|possible| !possible) {
            None => Ok(()),
            Some(i) => {
                let decl = &self.decls[made[i].decl as usize];
                Err(type_err(decl.pos, format!("no value of enum '{}' can exist: every variant needs another one first", decl.name)))
            }
        }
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
        let outermost = self.open.borrow().is_empty();
        loop {
            match self.resolve_instance(e, args.clone(), pos, scope) {
                Err(again) if outermost && again.code == FOUND_CYCLE => self.open.borrow_mut().clear(),
                result => return result,
            }
        }
    }

    /// The type of `made[i]`.
    fn type_of(&self, i: usize) -> R<Type> {
        match self.owning.borrow().iter().position(|&owner| owner == i) {
            None => Ok(Type::Data(i as u32)),
            Some(n) if n < self.declared.get() => Ok(Type::Class((self.first_class + n) as u32)),
            Some(_) => Err(Diagnostic::new(Pos::default(), FOUND_OWNER, "an enum that owns something, found while checking")),
        }
    }

    fn resolve_instance(&self, e: u32, args: Vec<Type>, pos: Pos, scope: &TypeScope) -> R<Type> {
        let key = (e, args);
        let known = self.made.borrow().iter().position(|made| made.decl == e && made.args == key.1);
        if known.is_some_and(|i| self.made.borrow()[i].fields.get().is_some()) { return self.type_of(known.unwrap_or_default()); }
        let decl = &self.decls[e as usize];
        let cyclic = self.cycles.borrow().contains(&key);
        if self.open.borrow().contains(&key) {
            if cyclic { return self.type_of(known.expect("made before its fields")); }
            self.cycles.borrow_mut().push(key);
            return Err(Diagnostic::new(decl.pos, FOUND_CYCLE, "an enum that contains itself"));
        }
        if self.open.borrow().len() >= MAX_ENUM_DEPTH || self.made.borrow().len() >= MAX_ENUM_COPIES {
            return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", format!("the type arguments of enum '{}' nest too deeply", decl.name)));
        }
        let text = |ty: Type| tn_plain(ty, scope.type_names, scope.classes, self, scope.actors);
        let name = if key.1.is_empty() { decl.name.clone() } else {
            format!("{}<{}>", decl.name, key.1.iter().map(|ty| text(*ty)).collect::<Vec<_>>().join(", "))
        };
        let add = |owns: bool| {
            let mut made = self.made.borrow_mut();
            made.push(Rc::new(Instance { decl: e, args: key.1.clone(), name: name.clone(), fields: OnceCell::new() }));
            if owns { self.owning.borrow_mut().push(made.len() - 1); }
            made.len() - 1
        };
        // The fields of a cyclic enum refer to it, so it needs its type first.
        let early = cyclic.then(|| known.unwrap_or_else(|| add(true)));
        self.open.borrow_mut().push(key.clone());
        let params: Vec<(&str, Type)> = decl.params.iter().map(|p| p.0.as_str()).zip(key.1.iter().copied()).collect();
        let (mut variants, mut owns) = (Vec::with_capacity(decl.fields.len()), cyclic);
        for (fields, (variant, _)) in decl.fields.iter().zip(&decl.variants) {
            let mut resolved = Vec::with_capacity(fields.len());
            for (field, ty, at) in fields {
                let ty = resolve_with(*ty, &params, scope)?;
                // A pair and a tuple are values behind a private class.
                let object = matches!(ty, Type::Class(c) if scope.classes.get(c as usize).is_none_or(|class|
                    crate::scalar_array::element(class).is_some() || !crate::module_lower::own_name(class).starts_with("__atto") && crate::pair_value::value(class).is_none()));
                if !is_value(ty) && !object {
                    return Err(Diagnostic::new(*at, "E_UNSUPPORTED_TYPE", format!(
                        "field '{field}' of {name}.{variant} has type {}; in the browser compiler a variant can hold int, bool, float, string, an object, an array of them or another enum",
                        text(ty))));
                }
                owns |= object;
                resolved.push((field.clone(), ty));
            }
            variants.push(resolved);
        }
        self.open.borrow_mut().pop();
        let i = early.unwrap_or_else(|| add(owns));
        assert!(self.get(i as u32).fields.set(variants).is_ok(), "fields are resolved once");
        self.type_of(i)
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
            (Type::EnumOf(i), _) => {
                let (written, Some(value)) = (&self.uses[i as usize], self.of(found)) else { return };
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
        self.expected_data = Some(want).filter(|want| open && self.g.data.of(*want).is_some());
        let value = self.consume(e);
        self.expected_data = None;
        value
    }

    /// The enum and the variant that a pattern names. The enum may have type arguments.
    pub(super) fn variant_of(&self, pattern: &Pattern, subject: Type, pos: Pos) -> R<(String, String)> {
        let e = match subject {
            Type::Enum(e) => e,
            _ if self.g.data.of(subject).is_some() => self.g.data.of(subject).expect("just checked").decl,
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
        let made = self.g.data.of(subject).expect("checked by the caller");
        let (owner, written) = split(&owner);
        let (found, tag) = self.find_variant(owner, &variant, pos)?;
        let named = match written {
            Some(written) => self.with_scope(|scope| self.g.data.written(written, &[], scope))?,
            None if found == made.decl => subject,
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
                bound.push((name, made.fields()[tag][index].1, index as u32));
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
        let returned = std::mem::take(&mut self.returned_variant);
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
        if let Some(want) = expected.and_then(|want| g.data.of(want)) {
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
            self.returned_variant = returned && matches!(arg.kind, ExprKind::New(..));
            let value = match want {
                Some(want) => self.consume_expected(arg, want),
                None => self.consume(arg),
            };
            self.returned_variant = false;
            let value = value?;
            if matches!(value.ty, Type::Class(_)) { self.owned_field(label, arg, &value, returned)?; }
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
        let made = g.data.of(ty).expect("an enum with a record");
        // A field whose type was learned later in the list has to fit as well.
        for (index, value) in &values {
            let (field, want) = &made.fields()[tag][*index as usize];
            if value.ty != *want {
                return Err(type_err(pos, format!("field '{field}' of {owner}.{variant} must be {}, found {}", self.tn(*want), self.tn(value.ty))));
            }
        }
        let size = 8 + 8 * decl.fields[tag].len() as u32;
        let tmp = self.temp(ty, pos)?;
        Ok(TE { e: TExpr::DataNew { tag: tag as u32, size, values, tmp }, ty })
    }

    /// A field that is not a value needs an owner that is given up in the source.
    fn owned_field(&self, label: &str, arg: &Expr, value: &TE, returned: bool) -> R<()> {
        let Type::Class(class) = value.ty else { return Ok(()) };
        let class = &self.g.classes[class as usize];
        if class.state_container || self.suspending {
            return Err(Diagnostic::new(arg.pos, "E_UNSUPPORTED", format!("field '{label}' cannot hold this object in the browser compiler yet")));
        }
        match &arg.kind {
            ExprKind::Var(name) if !returned => Err(Diagnostic::new(arg.pos, "E_OWNERSHIP", format!(
                "field '{label}' takes its value; write take! {name} or copy! {name}"))),
            ExprKind::Var(_) | ExprKind::New(..) | ExprKind::Array(_) | ExprKind::Call(..) | ExprKind::MethodCall(..)
            | ExprKind::Ownership(OwnershipOp::Take | OwnershipOp::Copy | OwnershipOp::DeepCopy, ..) => Ok(()),
            ExprKind::Member(..) if matches!(value.e, TExpr::DataNew { .. }) => Ok(()),
            _ => Err(Diagnostic::new(arg.pos, "E_OWNERSHIP", format!(
                "field '{label}' takes its value; give it a new object, or take! or copy! a local"))),
        }
    }

    /// Who lends the fields that the arms of a match read. `None`: the match
    /// takes the value, so the arms own what they bind.
    pub(super) fn match_lender(&self, subject: &Expr, value: &TE) -> R<Option<u32>> {
        match (&subject.kind, &value.e) {
            _ if self.suspending => Err(Diagnostic::new(subject.pos, "E_UNSUPPORTED",
                "a suspending function cannot match an enum that owns something in the browser compiler yet")),
            (ExprKind::Var(_), TExpr::Local(slot)) => Ok(Some(*slot)),
            (ExprKind::Ownership(OwnershipOp::Take, ..) | ExprKind::Call(..) | ExprKind::MethodCall(..) | ExprKind::New(..), _) => Ok(None),
            _ => Err(Diagnostic::new(subject.pos, "E_UNSUPPORTED",
                "an enum that owns something can be matched as a local, with take!, or as the result of a call")),
        }
    }

    /// `slot` is a name in an arm of a match, for something that is not a value.
    pub(super) fn bind_owned_field(&mut self, slot: u32, lender: Option<u32>) {
        if let Some(tr) = self.trace.as_mut() { tr.unavailable("fields of an enum are not represented in L3"); }
        if let Some(r) = self.loan_census.as_mut() { r.valid = false; }
        let Some(owner) = lender else {
            self.fresh_class_roots.insert(slot);
            return;
        };
        // The field lives as long as the enum, and as long as whoever lent that.
        let roots: Vec<u32> = self.loans.of(owner).map(|loan| loan.owner).collect();
        self.loans.insert(slot, ScopedLoan { owner, field: None, mutable: false });
        for root in roots { self.loans.add(slot, ScopedLoan { owner: root, field: None, mutable: false }); }
        self.borrowed_slots.insert(slot);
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
        for (tag, fields) in self.g.data.get(d).fields().iter().enumerate().rev() {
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
