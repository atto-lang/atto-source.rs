//! Arrays of `int`, `float`, `bool` and `string` in ordinary code.
//!
//! An array is an object of a class that `crate::scalar_array` declares. This
//! file gives that class its method bodies and checks the array syntax.
//!
//! Every owned array has exactly one name. `consume` refuses an array value
//! that might have a second one, so a caller may change what a call returns.
use super::*;
use crate::scalar_array::{self, CAPACITY, DATA, SIZE};

#[derive(Clone, Copy)]
pub(super) struct Window {
    owner: u32,
    ty: Type,
    start: u32,
    len: u32,
}

fn arith(op: BinOp, a: TE, b: TE) -> TE {
    TE { e: TExpr::Bin(op, Box::new(a), Box::new(b)), ty: Type::Int }
}
fn cmp(op: BinOp, a: TE, b: TE) -> TE {
    TE { e: TExpr::Bin(op, Box::new(a), Box::new(b)), ty: Type::Bool }
}
fn bounds_check(bad: TE) -> TStmt { TStmt::If(vec![(bad, vec![TStmt::Panic(10)])], None) }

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

    /// The tuple lowering pass generates e0..eN fields in declaration order.
    /// Only project named tuples, so no effectful receiver can be lost or repeated.
    pub(super) fn tuple_window(&self, base: &Expr) -> Option<(usize, usize)> {
        let (parent, low, high) = match &base.kind {
            ExprKind::Var(name) => {
                let local = self.lookup(name)?;
                let Type::Class(c) = local.ty else { return None };
                let class = &self.g.classes[c as usize];
                if local.mail.is_some() || !class.name.starts_with("__atto_tuple_private_") { return None; }
                return Some((0, class.fields.len()));
            }
            ExprKind::Slice { base, start, end, step: None } => (base, start.as_deref(), end.as_deref()),
            ExprKind::MethodCall(parent, name, args) if name == "slice" => {
                let [lo, hi] = args.as_slice() else { return None };
                (parent, Some(lo), Some(hi))
            }
            _ => return None,
        };
        let (offset, count) = self.tuple_window(parent)?;
        let bound = |e: &Expr| match &e.kind {
            ExprKind::Int(Some(n)) => usize::try_from(*n).ok().filter(|&n| n <= count),
            ExprKind::Unary(UnOp::Neg, value) => match value.kind {
                ExprKind::Int(Some(0)) => Some(0),
                ExprKind::Int(Some(n)) => count.checked_sub(usize::try_from(n).ok()?),
                _ => None,
            },
            _ => None,
        };
        let lo = low.map_or(Some(0), bound)?;
        let hi = high.map_or(Some(count), bound)?;
        Some((offset + lo, hi.saturating_sub(lo)))
    }

    pub(super) fn tuple_read(&mut self, base: &Expr, index: Option<&Expr>, pos: Pos) -> R<TE> {
        let (offset, count) = self.tuple_window(base).expect("checked tuple");
        let mut root = base;
        while let ExprKind::Slice { base: parent, .. } | ExprKind::MethodCall(parent, _, _) = &root.kind {
            root = parent;
        }
        let value = self.value(root)?;
        let Some(index) = index else { return Ok(int(count as i64)) };
        let ExprKind::Int(Some(i)) = index.kind else {
            return Err(type_err(pos, "tuple projection requires a constant index"));
        };
        if i >= count as u64 {
            return Err(Diagnostic::new(pos, "E_LAYOUT_BOUNDS", "tuple index outside view"));
        }
        self.member_on(value, &format!("e{}", offset + i as usize), pos)
    }

    pub(super) fn named_array(&self, e: &Expr) -> bool {
        matches!(&e.kind, ExprKind::Var(n) if self.lookup(n)
            .is_some_and(|l| l.mail.is_none() && is_array(self.g, l.ty).is_some()))
    }

    fn stored_window(&self, e: &Expr) -> Option<(u32, Window)> {
        let ExprKind::Var(name) = &e.kind else { return None };
        let slot = self.lookup(name)?.slot;
        self.windows.get(&slot).map(|w| (slot, *w))
    }

    pub(super) fn array_window(&self, e: &Expr) -> bool {
        match &e.kind {
            ExprKind::Slice { .. } => true,
            ExprKind::Var(_) => self.stored_window(e).is_some(),
            ExprKind::MethodCall(base, name, _) if matches!(name.as_str(), "slice" | "slice_mut") =>
                self.named_array(base) || matches!(base.kind, ExprKind::Slice { .. }),
            _ => false,
        }
    }

    fn window_operand(&mut self, expr: &Expr, owner: u32, steps: &mut Vec<TStmt>) -> R<TE> {
        self.hold(owner, false);
        let checked = self.value(expr);
        self.release();
        let value = checked?;
        if value.ty != Type::Int { return Err(type_err(expr.pos, "slice bounds must be int")); }
        let slot = self.temp(Type::Int, expr.pos)?;
        steps.push(TStmt::Set(slot, value));
        Ok(local(slot, Type::Int))
    }

    // Normalize each subrange against its parent. Keep only the original
    // storage slot, absolute start and width, with no guest array allocation.
    fn window(&mut self, expr: &Expr, steps: &mut Vec<TStmt>) -> R<Window> {
        let mut ranges = Vec::new();
        let mut base = expr;
        loop {
            match &base.kind {
                ExprKind::Slice { base: parent, start, end, step: None } => {
                    ranges.push((start.as_deref(), end.as_deref()));
                    base = parent;
                }
                ExprKind::MethodCall(parent, name, args) if matches!(name.as_str(), "slice" | "slice_mut") => {
                    let [lo, hi] = args.as_slice() else {
                        return Err(type_err(base.pos, "slice requires two bounds"));
                    };
                    ranges.push((Some(lo), Some(hi)));
                    base = parent;
                }
                ExprKind::Slice { .. } => return Err(Diagnostic::new(base.pos, "E_UNSUPPORTED",
                    "strided array slices need a strided view")),
                _ => break,
            }
        }
        let pos = expr.pos;
        if let ExprKind::MethodCall(_, name, _) = &expr.kind {
            if name == "slice_mut" {
                let ExprKind::Var(n) = &base.kind else { return Err(type_err(pos, "slice_mut requires an owner")); };
                let owner = self.lookup(n).ok_or_else(|| type_err(pos, "missing slice owner"))?;
                if !owner.permissions.can_write_referent() || self.borrowed_slots.contains(&owner.slot)
                    || self.loans.values().any(|l| l.owner == owner.slot) || ranges.len() != 1 {
                    return Err(Diagnostic::new(pos, "E_BORROW", "slice_mut requires exclusive access"));
                }
            }
        }
        let mut view = if let Some((slot, w)) = self.stored_window(base) {
            if self.loans.get(&slot).is_some_and(|l| l.mutable) && !ranges.is_empty() {
                return Err(Diagnostic::new(pos, "E_BORROW", "cannot reborrow an exclusive slice"));
            }
            if !self.loans.contains_key(&slot) || self.moved.contains_key(&w.owner) {
                return Err(Diagnostic::new(pos, "E_BORROW", "expired array view"));
            }
            w
        } else {
            let Some(array) = self.lent_array(base)? else {
                return Err(type_err(pos, "a slice requires a named scalar array"));
            };
            let TExpr::Local(owner) = array.e else {
                return Err(type_err(pos, "slice receiver must be an array local"));
            };
            let start = self.temp(Type::Int, pos)?;
            let len = self.temp(Type::Int, pos)?;
            steps.push(TStmt::Set(start, int(0)));
            steps.push(TStmt::Set(len, field(&array, SIZE)));
            Window { owner, ty: array.ty, start, len }
        };
        let choose = |test, a, b| TE { e: TExpr::Ternary(Box::new(test), Box::new(a), Box::new(b)), ty: Type::Int };
        for (start, end) in ranges.into_iter().rev() {
            let size = local(view.len, Type::Int);
            let mut endpoint = |bound: &Expr| -> R<TE> {
                let x = self.window_operand(bound, view.owner, steps)?;
                let slot = self.temp(Type::Int, pos)?;
                let n = local(slot, Type::Int);
                steps.push(TStmt::Set(slot, choose(cmp(BinOp::Lt, x.clone(), int(0)),
                    arith(BinOp::Add, size.clone(), x.clone()), x)));
                steps.push(bounds_check(cmp(BinOp::Lt, n.clone(), int(0))));
                steps.push(bounds_check(cmp(BinOp::Gt, n.clone(), size.clone())));
                Ok(n)
            };
            let lo = start.map(&mut endpoint).transpose()?.unwrap_or_else(|| int(0));
            let hi = end.map(&mut endpoint).transpose()?.unwrap_or(size);
            let origin = arith(BinOp::Add, local(view.start, Type::Int), lo.clone());
            let width = choose(cmp(BinOp::Gt, hi.clone(), lo.clone()),
                arith(BinOp::Sub, hi, lo), int(0));
            view.start = self.temp(Type::Int, pos)?;
            view.len = self.temp(Type::Int, pos)?;
            steps.push(TStmt::Set(view.start, origin));
            steps.push(TStmt::Set(view.len, width));
        }
        Ok(view)
    }

    pub(super) fn bind_window(&mut self, name: &str, source: &Expr, pos: Pos) -> R<TStmt> {
        let mut steps = Vec::new();
        let view = self.window(source, &mut steps)?;
        if self.stored_window(source).is_some_and(|(slot,_)| self.loans.get(&slot).is_some_and(|l| l.mutable)) {
            return Err(Diagnostic::new(pos, "E_BORROW", "cannot alias an exclusive slice"));
        }
        let mutable = matches!(&source.kind, ExprKind::MethodCall(_,m,_) if m == "slice_mut");
        let slot = self.declare(name, view.ty, false, pos)?;
        self.loans.insert(slot, ScopedLoan { owner: view.owner, field: None, mutable });
        self.borrowed_slots.insert(slot);
        self.windows.insert(slot, view);
        Ok(TStmt::Block(steps))
    }

    pub(super) fn window_option(&mut self, slice: &Expr, index: Option<&Expr>, last: bool, pos: Pos) -> R<TE> {
        let mut steps = Vec::new();
        let w = self.window(slice, &mut steps)?;
        let element = is_array(self.g, w.ty).expect("array");
        let ty = match element {
            Type::Int => Type::OptionInt,
            Type::Str => Type::OptionStr,
            _ => return Err(type_err(pos, "the element has no supported Option representation")),
        };
        let width = local(w.len, Type::Int);
        let i = if let Some(e) = index {
            self.window_operand(e, w.owner, &mut steps)?
        } else if last {
            arith(BinOp::Sub, width.clone(), int(1))
        } else { int(0) };
        let absolute = self.temp(Type::Int, pos)?;
        let tmp = self.temp(ty, pos)?;
        let output = self.temp(ty, pos)?;
        let none = TStmt::Set(output, TE { ty, e: TExpr::AdtNew { tag: 0, payload: None, tmp } });
        let some = TE { ty, e: TExpr::AdtNew {
            tag: 1, payload: Some(Box::new(cell(w.owner, absolute, element))), tmp,
        }};
        steps.push(TStmt::If(vec![
            (cmp(BinOp::Lt, i.clone(), int(0)), vec![none.clone()]),
            (cmp(BinOp::Ge, i.clone(), width), vec![none]),
        ], Some(vec![
            TStmt::Set(absolute, arith(BinOp::Add, local(w.start, Type::Int), i)),
            TStmt::Set(output, some),
        ])));
        Ok(TE { ty, e: TExpr::Sequence(steps, Box::new(local(output, ty))) })
    }

    pub(super) fn window_store(&mut self, slice: &Expr, index: &Expr, value: &Expr, pos: Pos) -> R<TE> {
        let Some((slot, w)) = self.stored_window(slice) else {
            return Err(Diagnostic::new(pos, "E_BORROW", "write through a named exclusive slice"));
        };
        if !self.loans.get(&slot).is_some_and(|l| l.mutable && l.owner == w.owner) {
            return Err(Diagnostic::new(pos, "E_BORROW", "cannot write through a read-only slice"));
        }
        let mut steps = Vec::new();
        let i = self.window_operand(index, w.owner, &mut steps)?;
        steps.push(bounds_check(cmp(BinOp::Lt, i.clone(), int(0))));
        steps.push(bounds_check(cmp(BinOp::Ge, i.clone(), local(w.len, Type::Int))));
        let absolute = self.temp(Type::Int, pos)?;
        steps.push(TStmt::Set(absolute, arith(BinOp::Add, local(w.start, Type::Int), i)));
        let value = self.value(value)?;
        if Some(value.ty) != is_array(self.g, w.ty) {
            return Err(type_err(pos, "wrong slice element type"));
        }
        let write = TE { ty: Type::Void, e: TExpr::ArrayCell {
            array: w.owner, index: absolute, store: Some(Box::new(value)),
        }};
        Ok(TE { ty: Type::Void, e: TExpr::Sequence(steps, Box::new(write)) })
    }

    pub(super) fn copy_window(&mut self, source: &Expr, pos: Pos) -> R<TE> {
        let mut steps = Vec::new();
        let w = self.window(source, &mut steps)?;
        let Type::Class(c) = w.ty else { unreachable!() };
        let element = is_array(self.g, w.ty).expect("array");
        let new = self.new_array(&self.g.classes[c as usize].name.clone(), pos)?;
        let slot = self.temp(w.ty, pos)?;
        let tmp = self.temp(w.ty, pos)?;
        let array = local(slot, w.ty);
        let add = self.g.classes[c as usize].methods.iter().find(|m| m.name == "add").expect("array method").idx;
        let i = self.temp(Type::Int, pos)?;
        let size = local(w.len, Type::Int);
        let start = local(w.start, Type::Int);
        steps.push(TStmt::Set(slot, new));
        steps.push(set_field(&array, DATA, storage(slot, size.clone(), tmp, false)));
        steps.push(set_field(&array, CAPACITY, size.clone()));
        steps.push(TStmt::Set(i, start.clone()));
        steps.push(TStmt::Loop {
            cond: Some(cmp(BinOp::Lt, local(i, Type::Int), arith(BinOp::Add, start, size))),
            body: vec![TStmt::Expr(TE { ty: Type::Void, e: TExpr::Call(add,
                vec![array.clone(), cell(w.owner, i, element)]) })],
            update: vec![TStmt::Set(i, arith(BinOp::Add, local(i, Type::Int), int(1)))],
        });
        self.fresh_class_roots.insert(slot);
        self.moved.insert(slot, Some(pos));
        Ok(TE { ty: w.ty, e: TExpr::Sequence(steps, Box::new(array)) })
    }

    pub(super) fn window_empty(&mut self, slice: &Expr, pos: Pos) -> R<TE> {
        Ok(cmp(BinOp::Eq, self.slice_read(slice, None, pos)?, int(0)))
    }

    pub(super) fn slice_read(&mut self, slice: &Expr, index: Option<&Expr>, pos: Pos) -> R<TE> {
        let mut steps = Vec::new();
        let view = self.window(slice, &mut steps)?;
        let width = local(view.len, Type::Int);
        let result = if let Some(index) = index {
            let i = self.window_operand(index, view.owner, &mut steps)?;
            steps.push(bounds_check(cmp(BinOp::Lt, i.clone(), int(0))));
            steps.push(bounds_check(cmp(BinOp::Ge, i.clone(), width)));
            let absolute = self.temp(Type::Int, pos)?;
            steps.push(TStmt::Set(absolute, arith(BinOp::Add, local(view.start, Type::Int), i)));
            cell(view.owner, absolute, is_array(self.g, view.ty).expect("array"))
        } else { width };
        Ok(TE { ty: result.ty, e: TExpr::Sequence(steps, Box::new(result)) })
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

    pub(super) fn window_loop(&mut self, name: &str, source: &Expr, body: &[Stmt], pos: Pos) -> R<TStmt> {
        let mut out = Vec::new();
        let w = self.window(source, &mut out)?;
        let array = local(w.owner, w.ty);
        let element = is_array(self.g, w.ty).expect("array");
        let end = arith(BinOp::Add, local(w.start, Type::Int), local(w.len, Type::Int));
        out.push(self.array_loop(name, source, (array, element, true), body, pos,
            Some((local(w.start, Type::Int), end)))?);
        Ok(TStmt::Block(out))
    }

    /// `for x in a`. The array is lent to the loop, so the body cannot change
    /// it. An array without a name belongs to the loop.
    pub(super) fn array_loop(&mut self, name: &str, source: &Expr, (array, element, named): (TE, Type, bool),
                             body: &[Stmt], pos: Pos, range: Option<(TE, TE)>) -> R<TStmt> {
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
        let (start, end) = range.unwrap_or_else(|| (int(0), field(&local(slot, ty), SIZE)));
        out.push(TStmt::Set(index, start));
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
            cond: Some(step(BinOp::Lt, end, Type::Bool)),
            body: checked?,
            update: vec![TStmt::Set(index, step(BinOp::Add, int(1), Type::Int))],
        });
        Ok(TStmt::Block(out))
    }
}
