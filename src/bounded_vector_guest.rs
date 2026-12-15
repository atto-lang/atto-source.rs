//! Scalar replacement for closed, immutable local Vector<int> values.
//! Elements are ordinary checked scalar bindings. A persistent update
//! creates a fresh binding for the changed element and keeps the other
//! immutable bindings, so earlier vector values remain available.
use crate::ast::{BindKind, Expr, ExprKind, Program, Stmt, Type, UnOp};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const BINDING: &str = "$atto_local_vector_binding";
pub(crate) const INDEX: &str = "$atto_local_vector_index";
const MAX_ELEMENTS: usize = 16;
const MAX_BINDINGS: usize = 16;

fn static_index(expr: &Expr) -> Option<usize> {
    match expr.kind {
        ExprKind::Int(Some(index)) => usize::try_from(index).ok(),
        _ => None,
    }
}

fn integer_literal(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Int(Some(_)) => true,
        ExprKind::Unary(UnOp::Neg, value) => matches!(value.kind, ExprKind::Int(_)),
        _ => false,
    }
}

#[derive(Default)]
struct VectorScope {
    scalars: BTreeSet<String>,
    vectors: BTreeMap<String, Vec<String>>,
    body: Vec<Stmt>,
}

impl VectorScope {
    fn scalar(&self, source: &Expr) -> Option<Expr> {
        let rewrite = |expr| self.scalar(expr).map(Box::new);
        let kind = match &source.kind {
            ExprKind::Int(_) | ExprKind::Bool(_) => source.kind.clone(),
            ExprKind::Var(name) if self.scalars.contains(name) => source.kind.clone(),
            ExprKind::Unary(op, value) => ExprKind::Unary(*op, rewrite(value)?),
            ExprKind::Binary(op, left, right) => ExprKind::Binary(*op, rewrite(left)?, rewrite(right)?),
            ExprKind::Ternary(condition, yes, no) => {
                ExprKind::Ternary(rewrite(condition)?, rewrite(yes)?, rewrite(no)?)
            }
            ExprKind::Call(name, args) if name == INDEX => {
                let [base, index] = args.as_slice() else { return None };
                let ExprKind::Var(owner) = &base.kind else { return None };
                ExprKind::Var(self.vectors.get(owner)?.get(static_index(index)?)?.clone())
            }
            _ => return None,
        };
        Some(Expr { kind, pos: source.pos })
    }

    fn new_element(&mut self, value: &Expr, constant: bool) -> Option<String> {
        if constant && !integer_literal(value) { return None; }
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

    fn vector(&mut self, expr: &Expr, constant: bool) -> Option<Vec<String>> {
        match &expr.kind {
            ExprKind::Array(items) if items.len() <= MAX_ELEMENTS => {
                items.iter().map(|value| self.new_element(value, constant)).collect()
            }
            ExprKind::MethodCall(base, method, args) if !constant => {
                let ExprKind::Var(name) = &base.kind else { return None };
                let mut elements = self.vectors.get(name)?.clone();
                match (method.as_str(), args.as_slice()) {
                    ("updated", [index, value]) => {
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

    fn binding(&mut self, stmt: &Stmt) -> Option<()> {
        let Stmt::Bind { kind, name, ty, init, pos } = stmt else { return None };
        if self.scalars.contains(name) || self.vectors.contains_key(name) || name == "Vector" {
            return None;
        }
        if let ExprKind::Call(marker, args) = &init.kind {
            if marker == BINDING {
                if *kind == BindKind::Let || self.vectors.len() >= MAX_BINDINGS { return None; }
                let [value] = args.as_slice() else { return None };
                let elements = self.vector(value, *kind == BindKind::Const)?;
                self.vectors.insert(name.clone(), elements);
                return Some(());
            }
        }
        let init = self.scalar(init)?;
        self.scalars.insert(name.clone());
        self.body.push(Stmt::Bind { kind: *kind, name: name.clone(), ty: *ty, init, pos: *pos });
        Some(())
    }
}

pub(crate) fn lower(program: &mut Program) {
    if !program.classes.is_empty() || !program.enums.is_empty() || !program.actors.is_empty()
        || program.actor_interface.is_some() || program.funcs.len() != 1 { return; }
    let main = &mut program.funcs[0];
    if main.name != "main" || !main.params.is_empty() || main.ret != Type::Int
        || main.is_generator || main.is_suspending { return; }
    let Some((Stmt::Return(Some(result), pos), bindings)) = main.body.split_last() else { return };
    if !bindings.iter().any(|stmt| matches!(stmt, Stmt::Bind { init, .. }
        if matches!(&init.kind, ExprKind::Call(marker, _) if marker == BINDING))) {
        return;
    }
    let mut scope = VectorScope::default();
    for stmt in bindings {
        if scope.binding(stmt).is_none() { return; }
    }
    let Some(result) = scope.scalar(result) else { return };
    scope.body.push(Stmt::Return(Some(result), *pos));
    main.body = scope.body;
}
