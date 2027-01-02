//! Arrays of `int`, `float`, `bool` and `string` in ordinary code.
//!
//! An array is an object of a class that `crate::scalar_array` declares. This
//! file gives that class its method bodies and checks the array syntax.
//!
//! Every owned array has exactly one name. `consume` refuses an array value
//! that might have a second one, so a caller may change what a call returns.
use super::*;
use crate::scalar_array::{self, CAPACITY, DATA, SIZE};

const FIRST_CAPACITY: i64 = 4;

fn int(n: i64) -> TE { TE { e: TExpr::I64(n), ty: Type::Int } }
fn local(slot: u32, ty: Type) -> TE { TE { e: TExpr::Local(slot), ty } }
fn field(array: &TE, offset: u32) -> TE {
    TE { e: TExpr::FieldGet { obj: Box::new(array.clone()), offset }, ty: Type::Int }
}
fn set_field(array: &TE, offset: u32, value: TE) -> TStmt {
    TStmt::FieldSet { obj: array.clone(), offset, ty: Type::Int, value }
}
/// The element at a local index. Traps when the index is not in the array.
fn cell(array: u32, index: u32, element: Type) -> TE {
    TE { e: TExpr::ArrayCell { array, index, store: None }, ty: element }
}
fn store(array: u32, index: u32, value: TE) -> TStmt {
    TStmt::Expr(TE { e: TExpr::ArrayCell { array, index, store: Some(Box::new(value)) }, ty: Type::Void })
}
/// Address of new cells that start with the elements of `from`.
fn storage(from: u32, cells: TE, tmp: u32, grow: bool) -> TE {
    TE { e: TExpr::ArrayStorage { from, cells: Box::new(cells), tmp, grow }, ty: Type::Int }
}

/// The array types that the literals of a program may need, as
/// `Program::scalar_arrays` bits. Every type, when an element says nothing.
pub(super) fn literal_types(p: &Program) -> u8 {
    if !p.has_array_literal { return 0; }
    let mut types = 0;
    let mut scan = |body: &[Stmt]| task_desugar::walk_exprs_mut(&mut body.to_vec(), &mut |e| match &mut e.kind {
        // The operands of a Boolean fold are not an array.
        ExprKind::Call(name, args) if matches!(name.as_str(), "And" | "Or" | "Xor")
            && matches!(args.as_slice(), [Expr { kind: ExprKind::Array(_), .. }]) => args.clear(),
        ExprKind::Array(items) => {
            let bit = |element| scalar_array::class_of(element).expect("element type").1;
            types |= match items.first().map(|i| &i.kind) {
                Some(ExprKind::Int(_)) => bit("int"),
                Some(ExprKind::Float(_)) => bit("float"),
                Some(ExprKind::Bool(_)) => bit("bool"),
                Some(ExprKind::Str(_)) => bit("string"),
                // Its declared type is named in the source.
                None => 0,
                Some(_) => scalar_array::ALL,
            };
        }
        _ => {}
    });
    // The walk above skips the header of a counting loop.
    let mut scan = |body: &[Stmt]| {
        scan(body);
        task_desugar::visit_stmts(body, &mut |s| if let Stmt::For { init, update, .. } = s {
            for part in [init, update].into_iter().flatten() { scan(std::slice::from_ref(part)); }
        });
    };
    for f in &p.funcs { scan(&f.body); }
    let methods = p.classes.iter().flat_map(|c| &c.methods).chain(p.actors.iter().flat_map(|a| &a.methods));
    for m in methods { scan(&m.body); }
    for k in p.classes.iter().filter_map(|c| c.ctor.as_ref()) { scan(&k.body); }
    for r in p.actors.iter().filter_map(|a| a.receive.as_ref()) { scan(&r.body); }
    types
}

pub(super) fn is_array(g: &Globals, ty: Type) -> Option<Type> {
    let Type::Class(c) = ty else { return None };
    scalar_array::element(&g.classes.get(c as usize)?.name)
}

/// The body of a method that `scalar_array::install` declared.
pub(super) fn method(class: &str, me: Type, m: &MethodInfo) -> TFunc {
    let element = scalar_array::element(class).expect("array class");
    let array = local(0, me);
    let (locals, body) = match m.name.as_str() {
        "get" => (vec![], vec![TStmt::Return(Some(cell(0, 1, element)))]),
        // `None` instead of a trap when the index is not in the array.
        "get_copy" => {
            let option = |tag, payload, tmp| TStmt::Return(Some(TE { e: TExpr::AdtNew { tag, payload, tmp }, ty: m.ret }));
            let test = |op, b| TE { e: TExpr::Bin(op, Box::new(local(1, Type::Int)), Box::new(b)), ty: Type::Bool };
            (vec![m.ret, m.ret], vec![
                TStmt::If(vec![
                    (test(BinOp::Lt, int(0)), vec![option(0, None, 2)]),
                    (test(BinOp::Lt, field(&array, SIZE)), vec![option(1, Some(Box::new(cell(0, 1, element))), 3)]),
                ], None),
                option(0, None, 2),
            ])
        }
        "set" => (vec![], vec![store(0, 1, local(2, element))]),
        "add" => {
            let (index, room, tmp) = (2, 3, 4);
            let bin = |op, a, b, ty| TE { e: TExpr::Bin(op, Box::new(a), Box::new(b)), ty };
            let capacity = || field(&array, CAPACITY);
            let grow = vec![
                TStmt::Set(room, TE { e: TExpr::Ternary(
                    Box::new(bin(BinOp::Eq, capacity(), int(0), Type::Bool)),
                    Box::new(int(FIRST_CAPACITY)),
                    Box::new(bin(BinOp::Mul, capacity(), int(2), Type::Int)),
                ), ty: Type::Int }),
                set_field(&array, DATA, storage(0, local(room, Type::Int), tmp, true)),
                set_field(&array, CAPACITY, local(room, Type::Int)),
            ];
            (vec![Type::Int, Type::Int, me], vec![
                TStmt::Set(index, field(&array, SIZE)),
                TStmt::If(vec![(bin(BinOp::Eq, local(index, Type::Int), capacity(), Type::Bool), grow)], None),
                set_field(&array, SIZE, bin(BinOp::Add, local(index, Type::Int), int(1), Type::Int)),
                store(0, index, local(1, element)),
            ])
        }
        other => unreachable!("array method {other}"),
    };
    let mut params = vec![me];
    params.extend(m.params.iter().copied());
    TFunc { name: format!("{class}.{}", m.name), params, ret: m.ret, locals, body }
}

/// `copy!` and `copy!!`. The elements are values, so both copy all of them.
pub(super) fn copier(class: &str, name: &str, me: Type) -> TFunc {
    let (source, made) = (local(0, me), local(1, me));
    TFunc {
        name: format!("{class}.{name}$generated"),
        params: vec![me], ret: me, locals: vec![me, me],
        body: vec![
            TStmt::Set(1, TE { e: TExpr::Alloc(3 * FIELD_BYTES), ty: me }),
            set_field(&made, DATA, storage(0, field(&source, SIZE), 2, false)),
            set_field(&made, CAPACITY, field(&source, SIZE)),
            set_field(&made, SIZE, field(&source, SIZE)),
            TStmt::Return(Some(made)),
        ],
    }
}

impl FnCx<'_> {
    /// Whether no other name can reach this array. True for a new array, for
    /// any call result, and for a local that was just moved.
    pub(super) fn fresh_array(&self, v: &TE) -> bool {
        is_array(self.g, v.ty).is_some() && self.single_name(v)
    }

    fn single_name(&self, v: &TE) -> bool {
        match &v.e {
            TExpr::Call(..) => true,
            TExpr::Local(_) => self.sole_owner(v),
            TExpr::Sequence(_, tail) => self.single_name(tail),
            TExpr::Ternary(_, a, b) => self.single_name(a) && self.single_name(b),
            _ => false,
        }
    }

    pub(super) fn owned_array(&self, v: &TE, pos: Pos) -> R<()> {
        if is_array(self.g, v.ty).is_some() && !self.single_name(v) {
            return Err(Diagnostic::new(pos, "E_OWNERSHIP",
                "this array would get a second name; move it with take!, or copy it with copy!!"));
        }
        Ok(())
    }

    fn array_class(&self, element: Type) -> Option<u32> {
        self.g.class(scalar_array::class_for(element)?)
    }

    /// `new Array<int>()`. Arrays are not declared in the source, so the
    /// isolation rule for classes beside an actor does not apply.
    pub(super) fn new_array(&mut self, class: &str, pos: Pos) -> R<TE> {
        if matches!(self.owner, Owner::FieldInit { .. }) {
            return Err(Diagnostic::new(pos, "E_UNSUPPORTED", "'new' in a field initializer"));
        }
        let c = self.g.class(class).expect("the parser records every array type");
        if let Some(tr) = self.trace.as_mut() { tr.unavailable("array storage is not represented in L3"); }
        Ok(TE { e: TExpr::Call(self.g.classes[c as usize].new_idx, Vec::new()), ty: Type::Class(c) })
    }

    /// `[a, b, c]`. Elements evaluate from left to right, each exactly once.
    pub(super) fn array_literal(&mut self, items: &[Expr], want: Option<Type>, pos: Pos) -> R<TE> {
        let mut values = Vec::with_capacity(items.len());
        let mut element = want.and_then(|ty| is_array(self.g, ty));
        for item in items {
            self.type_name_is_no_value(item)?;
            let v = self.consume(item)?;
            let element = *element.get_or_insert(v.ty);
            if v.ty != element {
                return Err(type_err(item.pos, format!(
                    "this array holds {} values, found {}", self.tn(element), self.tn(v.ty))));
            }
            values.push(v);
        }
        let Some(element) = element else {
            return Err(type_err(pos, "an empty array needs its type, as in 'let Array<int> a = [];'"));
        };
        let Some(c) = self.array_class(element) else {
            return Err(Diagnostic::new(pos, "E_UNSUPPORTED", format!(
                "an array of {} is not supported yet; elements can be int, float, bool or string", self.tn(element))));
        };
        let me = Type::Class(c);
        let new = self.new_array(&self.g.classes[c as usize].name.clone(), pos)?;
        if values.is_empty() { return Ok(new); }
        let count = values.len() as i64;
        let (slot, tmp) = (self.temp(me, pos)?, self.temp(me, pos)?);
        let array = local(slot, me);
        let add = self.g.classes[c as usize].methods.iter().find(|m| m.name == "add").expect("array method").idx;
        let mut steps = vec![
            TStmt::Set(slot, new),
            set_field(&array, DATA, storage(slot, int(count), tmp, false)),
            set_field(&array, CAPACITY, int(count)),
        ];
        steps.extend(values.into_iter().map(|v| TStmt::Expr(TE {
            e: TExpr::Call(add, vec![array.clone(), v]), ty: Type::Void,
        })));
        // The temporary has no name, and the literal gives its value away.
        self.fresh_class_roots.insert(slot);
        self.moved.insert(slot, Some(pos));
        Ok(TE { e: TExpr::Sequence(steps, Box::new(array)), ty: me })
    }

    pub(super) fn type_name_is_no_value(&self, item: &Expr) -> R<()> {
        if let ExprKind::Var(name) = &item.kind {
            if self.lookup(name).is_none() && !self.g.names.contains_key(name)
                && (self.g.class(name).is_some() || self.g.enum_(name).is_some() || self.g.actor(name).is_some()) {
                return Err(Diagnostic::new(item.pos, "E_TYPE_NOT_VALUE",
                    format!("the type name '{name}' is not a value")));
            }
        }
        Ok(())
    }

    /// `a[i]`, and `a[i] = v` when `value` is there.
    pub(super) fn array_element(&mut self, base: &Expr, args: &[Expr], pos: Pos) -> R<TE> {
        let array = self.value(base)?;
        if self.g.is_tuple(array.ty) {
            let name = self.tn(array.ty);
            let [index] = args else {
                return Err(Diagnostic::new(pos, "E_IMMUTABLE", format!("the elements of {name} cannot be changed")));
            };
            let ExprKind::Int(Some(index)) = index.kind else {
                return Err(Diagnostic::new(index.pos, "E_TUPLE_INDEX",
                    format!("the index of {name} must be a number such as 0, because its elements can have different types")));
            };
            return self.tuple_element(array, index, pos);
        }
        let (Type::Class(c), Some(_)) = (array.ty, is_array(self.g, array.ty)) else {
            return Err(if args.len() == 2 {
                Diagnostic::new(pos, "E_ASSIGN_TARGET", format!(
                    "only elements of an array can be assigned, and this is {}", self.tn(array.ty)))
            } else {
                Diagnostic::new(pos, "E_UNSUPPORTED", format!(
                    "{} has no elements to index in the browser compiler", self.tn(array.ty)))
            });
        };
        self.instance_call(array, c, if args.len() == 2 { "set" } else { "get" }, args, pos)
    }

    /// `t.1`, also written `t[1]`. The elements can have different types, so
    /// the index has to be a number in the program text.
    pub(super) fn tuple_element(&self, tuple: TE, index: u64, pos: Pos) -> R<TE> {
        let Type::Class(c) = tuple.ty else { unreachable!("a tuple is stored in a class") };
        let fields = &self.g.classes[c as usize].fields;
        let Some(f) = usize::try_from(index).ok().and_then(|i| fields.get(i)) else {
            return Err(Diagnostic::new(pos, "E_TUPLE_INDEX",
                format!("{} has {} elements, so it has no element {index}", self.tn(tuple.ty), fields.len())));
        };
        Ok(TE { ty: f.ty, e: TExpr::FieldGet { offset: f.slot, obj: Box::new(tuple) } })
    }

    /// The array that `for x in a` or `for x in borrow! a` reads in place.
    pub(super) fn lent_array(&mut self, source: &Expr) -> R<Option<TE>> {
        let place = match &source.kind {
            ExprKind::Ownership(OwnershipOp::Borrow, false, inner) => &**inner,
            _ => source,
        };
        let ExprKind::Var(name) = &place.kind else { return Ok(None) };
        if !self.lookup(name).is_some_and(|l| l.mail.is_none() && is_array(self.g, l.ty).is_some()) {
            return Ok(None);
        }
        let array = self.value(place)?;
        if matches!(array.e, TExpr::Local(slot) if self.loans.values().any(|l| l.owner == slot && l.mutable)) {
            return Err(Diagnostic::new(source.pos, "E_BORROW", "this array is lent for writing"));
        }
        Ok(Some(array))
    }

    /// `for x in a`. The array is lent to the loop, so the body cannot change
    /// it. An array without a name belongs to the loop.
    pub(super) fn array_loop(&mut self, name: &str, source: &Expr, (array, element, named): (TE, Type, bool),
                             body: &[Stmt], pos: Pos) -> R<TStmt> {
        if let Some(tr) = self.trace.as_mut() { tr.unavailable("loop over an array"); }
        self.check_cooperative_loop_loan(pos)?;
        let (mut out, ty) = (Vec::new(), array.ty);
        let slot = match array.e {
            TExpr::Local(slot) if named => slot,
            _ => {
                let slot = self.temp(ty, pos)?;
                out.push(TStmt::Set(slot, array));
                slot
            }
        };
        let index = self.temp(Type::Int, pos)?;
        out.push(TStmt::Set(index, int(0)));
        let step = |op, b, ty| TE { e: TExpr::Bin(op, Box::new(local(index, Type::Int)), Box::new(b)), ty };
        self.scopes.push(Vec::new());
        self.hold(slot, false);
        let checked = (|| {
            let item = self.declare(name, element, false, pos)?;
            let guard = self.ix_guard("for-in", Some(source), pos, 0, &[]);
            let before = self.enter_loop(body);
            let (mut body, ()) = self.looped(body, true, before, pos, |_| Ok(()))?;
            self.ix_unguard(guard);
            body.insert(0, TStmt::Set(item, cell(slot, index, element)));
            Ok(body)
        })();
        self.release();
        self.pop_scope();
        out.push(TStmt::Loop {
            cond: Some(step(BinOp::Lt, field(&local(slot, ty), SIZE), Type::Bool)),
            body: checked?,
            update: vec![TStmt::Set(index, step(BinOp::Add, int(1), Type::Int))],
        });
        Ok(TStmt::Block(out))
    }
}
