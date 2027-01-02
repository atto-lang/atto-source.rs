//! Function values: a named function or a lambda as a local, a parameter or a
//! result (atto-spec decision 2026-12-31-function-types-and-async).
//!
//! Every function type becomes a private enum. It has one variant for each
//! function that the program uses as a value of that type, so the set of
//! targets is closed. A call through a value becomes a call to a generated
//! function that matches on the variant and calls the target directly. There is
//! no function table, no run-time code and no allocation.
//!
//! An immutable lambda that is only called stays with `direct_lambda`, which
//! also supports captures.
use super::callable_ir::CallableSignature;
use super::lambda_types::declared_parameter_types;
use crate::ast::*;
use crate::file_constants;
use crate::diag::{Diagnostic, Pos};
use crate::parser::{APPLY_TUPLE_LITERAL_NAME, SIGNED_BARE_CALL};
use std::collections::{BTreeMap, BTreeSet};

type R<T> = Result<T, Diagnostic>;
/// Index of a function type in `Program::type_names`.
type Signature = u32;
const MAX_DEPTH: usize = 512;
const MISMATCH: &str = "expected a function of type";
const START: Pos = Pos { line: 1, col: 1 };

fn error(pos: Pos, code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(pos, code, message)
}

#[derive(Clone)]
struct Target {
    params: Vec<Type>,
    ret: Type,
    pure: bool,
    /// Why this function cannot be a value.
    refusal: Option<&'static str>,
}

/// The names that a piece of code can see.
#[derive(Default)]
struct Scope {
    frames: Vec<BTreeMap<String, Option<Signature>>>,
    /// Names of the code around a lambda. Using one is a capture.
    outer: BTreeSet<String>,
    result: Option<Signature>,
    /// Names used other than by calling them, and names that are called.
    values: BTreeSet<String>,
    called: BTreeSet<String>,
    /// Whether the code calls a method.
    methods: bool,
}

impl Scope {
    fn define(&mut self, name: &str, ty: Option<Signature>) {
        self.frames.last_mut().expect("open scope").insert(name.to_owned(), ty);
    }
    fn lookup(&self, name: &str) -> Option<Option<Signature>> {
        self.frames.iter().rev().find_map(|frame| frame.get(name).copied())
    }
}

struct Lower {
    type_names: Vec<(String, Pos)>,
    functions: BTreeMap<String, Vec<Target>>,
    /// Parameter and result types of methods and constructors, by name.
    methods: BTreeMap<String, Vec<(Vec<Type>, Type)>>,
    constructors: BTreeMap<String, Vec<Type>>,
    /// The functions used as a value, for each function type.
    members: BTreeMap<Signature, BTreeMap<String, (String, bool)>>,
    dispatched: BTreeSet<Signature>,
    generated: Vec<Func>,
    /// Linked file of the code being lowered; empty for the entry file.
    file: String,
    /// A lambda leaves its place, so its constants get their values here.
    constants: file_constants::Table,
    const_scope: file_constants::Scope,
    in_lambda: bool,
    lambdas: usize,
    depth: usize,
}

fn callable(ty: Type) -> Option<Signature> {
    match ty {
        Type::Callable(index) => Some(index),
        _ => None,
    }
}

fn dispatcher(signature: Signature) -> String {
    format!("$call_{signature}")
}

pub(super) fn is_dispatcher(name: &str) -> bool {
    name.starts_with("$call_")
}

pub(super) fn lower(input: &Program, starters: &super::task_desugar::Starters, constants: file_constants::Table) -> R<Program> {
    let mut program = input.clone();
    let mut functions = BTreeMap::<String, Vec<Target>>::new();
    for f in &program.funcs {
        let refusal = if starters.contains(&(f.name.clone(), f.params.len())) {
            Some("a function that starts a task")
        } else if f.is_suspending {
            Some("a suspending function")
        } else if f.is_generator {
            Some("a generator")
        } else if f.params.iter().any(|p| p.mutable || p.receives.is_some()) {
            Some("a function with a mut or rebind parameter")
        } else {
            None
        };
        functions.entry(f.name.clone()).or_default().push(Target {
            params: f.params.iter().map(|p| p.ty).collect(),
            ret: f.ret,
            pure: f.is_pure,
            refusal,
        });
    }
    let mut methods = BTreeMap::<String, Vec<(Vec<Type>, Type)>>::new();
    let all = program.classes.iter().flat_map(|c| &c.methods);
    for m in all.chain(program.actors.iter().flat_map(|a| &a.methods)) {
        let params = m.params.iter().map(|p| p.ty).collect();
        methods.entry(m.name.clone()).or_default().push((params, m.ret));
    }
    let constructors = program.classes.iter().filter_map(|c| {
        let params = c.ctor.as_ref()?.params.iter().map(|p| p.ty).collect();
        Some((c.name.clone(), params))
    });
    let mut lower = Lower {
        constructors: constructors.collect(),
        type_names: std::mem::take(&mut program.type_names),
        functions,
        methods,
        members: BTreeMap::new(),
        dispatched: BTreeSet::new(),
        generated: Vec::new(),
        file: String::new(),
        constants,
        const_scope: file_constants::Scope::File,
        in_lambda: false,
        lambdas: 0,
        depth: 0,
    };
    for f in &mut program.funcs {
        lower.file = crate::import_link::file_scope(&f.name).unwrap_or_default();
        lower.const_scope = file_constants::Scope::of(&f.name);
        lower.body(&mut f.params, &mut f.ret, &mut f.body, BTreeSet::new())?;
    }
    lower.file = String::new();
    for class in &mut program.classes {
        lower.const_scope = file_constants::Scope::of(&class.name);
        if let Some(ctor) = &mut class.ctor {
            lower.body(&mut ctor.params, &mut Type::Void, &mut ctor.body, BTreeSet::new())?;
        }
        for m in &mut class.methods {
            lower.const_scope = crate::file_constants::Scope::of(lower.constants.method_home(&class.name, m.pos));
            lower.body(&mut m.params, &mut m.ret, &mut m.body, BTreeSet::new())?;
        }
    }
    for actor in &mut program.actors {
        lower.const_scope = file_constants::Scope::of(&actor.name);
        if let Some(receive) = &mut actor.receive {
            let mut scope = Scope { frames: vec![BTreeMap::new()], ..Scope::default() };
            scope.define(&receive.mail, None);
            lower.surveyed(&mut receive.body, &mut scope)?;
        }
        for m in &mut actor.methods {
            lower.body(&mut m.params, &mut m.ret, &mut m.body, BTreeSet::new())?;
        }
    }
    lower.finish(&mut program)?;
    Ok(program)
}

impl Lower {
    fn signature(&self, index: Signature, pos: Pos) -> R<CallableSignature> {
        CallableSignature::from_source_type(Type::Callable(index), &self.type_names, pos)
    }

    fn intern(&mut self, signature: &CallableSignature, pos: Pos) -> Signature {
        let text = signature.source_spelling();
        let found = self.type_names.iter().position(|(name, _)| *name == text);
        found.unwrap_or_else(|| {
            self.type_names.push((text, pos));
            self.type_names.len() - 1
        }) as u32
    }

    /// The enum that stands for a function type has the type's own spelling as
    /// its name. No source declaration can use that name.
    fn replace(&mut self, ty: &mut Type) {
        if let Some(index) = callable(*ty) {
            self.members.entry(index).or_default();
            *ty = Type::Named(index);
        }
    }

    fn body(&mut self, params: &mut [Param], ret: &mut Type, body: &mut [Stmt], outer: BTreeSet<String>) -> R<()> {
        let mut scope = Scope {
            frames: vec![BTreeMap::new()],
            outer,
            result: callable(*ret),
            ..Scope::default()
        };
        for p in params.iter_mut() {
            scope.define(&p.name, callable(p.ty));
            self.replace(&mut p.ty);
        }
        self.replace(ret);
        self.surveyed(body, &mut scope)
    }

    fn surveyed(&mut self, body: &mut [Stmt], scope: &mut Scope) -> R<()> {
        survey_body(&mut body.to_vec(), scope, 0)?;
        self.statements(body, scope, true)
    }

    fn block(&mut self, body: &mut [Stmt], scope: &mut Scope) -> R<()> {
        scope.frames.push(BTreeMap::new());
        let result = self.statements(body, scope, false);
        scope.frames.pop();
        result
    }

    fn statements(&mut self, body: &mut [Stmt], scope: &mut Scope, top: bool) -> R<()> {
        for statement in body {
            self.statement(statement, scope, top)?;
        }
        Ok(())
    }

    /// The type of a lambda that no context gives a type.
    fn lambda_type(&mut self, lambda: &Expr) -> R<Signature> {
        let ExprKind::Lambda { return_type, .. } = &lambda.kind else { unreachable!("checked lambda") };
        let params = declared_parameter_types(lambda)?.into_iter().collect::<Option<Vec<_>>>();
        let found = match (params, return_type) {
            (Some(params), Some(result)) => {
                CallableSignature::scalar(params, super::lambda_types::annotation(result, lambda.pos)?, lambda.pos)?
            }
            _ => CallableSignature::from_noncapturing(lambda, None, None)?,
        };
        Ok(self.intern(&found, lambda.pos))
    }

    /// Whether the body calls a declared function or a method and uses no local of the code
    /// around it. `direct_lambda` admits no calls in a body.
    fn calls_out(&self, lambda: &Expr, scope: &Scope) -> bool {
        let ExprKind::Lambda { params, .. } = &lambda.kind else { return false };
        let mut used = Scope::default();
        if survey(&mut lambda.clone(), &mut used, 0).is_err() {
            return false;
        }
        let local = |name: &String| !params.contains(name) && scope.lookup(name).is_some();
        !used.values.iter().chain(&used.called).any(local) 
            && (used.methods || used.called.iter().any(|name| self.functions.contains_key(name)))
    }

    /// Whether `direct_lambda` handles this binding: a lambda that is only
    /// called, or one that it refuses with a better message.
    fn stays_direct(&mut self, stmt: &Stmt, scope: &Scope, top: bool) -> bool {
        let Stmt::Bind { kind, name, ty, init, .. } = stmt else { return false };
        if ty.is_none() && self.lambda_type(init).is_err() {
            return true;
        }
        if scope.values.contains(name) || self.calls_out(init, scope) {
            return false;
        }
        if top && *kind != BindKind::Let && *kind != BindKind::LetMutOwner {
            return *kind == BindKind::Const || ty.is_none() || scope.called.contains(name);
        }
        false
    }

    /// Each form that nests or keeps values has a method of its own, as in
    /// `expr_inner`. This frame stays small then, and statements can nest deeply.
    fn statement(&mut self, stmt: &mut Stmt, scope: &mut Scope, top: bool) -> R<()> {
        match stmt {
            Stmt::Bind { .. } => self.bind(stmt, scope, top),
            Stmt::Assign { name, value, pos } => self.assign(name, value, *pos, scope),
            Stmt::FieldAssign { target, value, .. } => self.both(target, value, scope),
            Stmt::Return(Some(value), _) => self.value(value, scope.result, scope),
            Stmt::Expr(e) | Stmt::Throw(e, _) | Stmt::Raise(e, _) | Stmt::Yield(e, _) | Stmt::YieldFrom(e, _) => {
                self.value(e, None, scope)
            }
            Stmt::Return(None, _) | Stmt::Break(_) | Stmt::Continue(_) => Ok(()),
            Stmt::StateWrite { body, .. } | Stmt::Block(body) | Stmt::Loop { body, .. } => self.block(body, scope),
            Stmt::UsingTelemetry { alias, body, .. } => self.binding_block(&[alias], body, scope),
            Stmt::Try { .. } => self.try_statement(stmt, scope),
            Stmt::Defer { params, body, args, .. } => self.cleanup(params, &[], body, args, scope),
            Stmt::Recover { params, err, cursor, body, args, .. } => self.cleanup(params, &[err, cursor], body, args, scope),
            Stmt::If { arms, otherwise, .. } => self.conditional(arms, otherwise.as_deref_mut(), scope),
            Stmt::While { cond, body, .. } => self.guarded(cond, body, scope),
            Stmt::For { .. } => self.for_loop(stmt, scope),
            Stmt::ForIn { name, source, body, .. } => self.for_in(name, source, body, scope),
            Stmt::Match { subject, arms, .. } => self.match_statement(subject, arms, scope),
        }
    }

    fn value(&mut self, e: &mut Expr, expected: Option<Signature>, scope: &mut Scope) -> R<()> {
        self.expr(e, expected, scope).map(|_| ())
    }

    fn both(&mut self, first: &mut Expr, second: &mut Expr, scope: &mut Scope) -> R<()> {
        self.value(first, None, scope)?;
        self.value(second, None, scope)
    }

    fn bind(&mut self, stmt: &mut Stmt, scope: &mut Scope, top: bool) -> R<()> {
        let is_lambda = matches!(stmt, Stmt::Bind { init, .. } if matches!(init.kind, ExprKind::Lambda { .. }));
        if let Stmt::Bind { init, .. } = stmt { if is_lambda { self.fill_lambda(init, scope); } }
        let direct = is_lambda && self.stays_direct(stmt, scope, top);
        let Stmt::Bind { kind, name, ty, init, .. } = stmt else { unreachable!("checked binding") };
        if direct {
            scope.define(name, None);
            return Ok(());
        }
        let mut expected = ty.and_then(callable);
        if is_lambda && expected.is_none() && ty.is_none() {
            expected = Some(self.lambda_type(init)?);
        }
        let found = self.expr(init, expected, scope)?;
        if let Some(ty) = ty {
            self.replace(ty);
        }
        let bound = expected.or(found);
        if bound.is_some() && *kind == BindKind::Const {
            *kind = BindKind::Val;
        }
        scope.define(name, bound);
        Ok(())
    }

    fn assign(&mut self, name: &str, value: &mut Expr, pos: Pos, scope: &mut Scope) -> R<()> {
        let expected = self.local(name, scope, pos)?.flatten();
        self.value(value, expected, scope)
    }

    fn try_statement(&mut self, stmt: &mut Stmt, scope: &mut Scope) -> R<()> {
        let Stmt::Try { body, catch, finally, .. } = stmt else { unreachable!("checked try") };
        self.block(body, scope)?;
        if let Some((name, handler)) = catch {
            self.binding_block(&[name], handler, scope)?;
        }
        finally.as_mut().map_or(Ok(()), |cleanup| self.block(cleanup, scope))
    }

    fn conditional(&mut self, arms: &mut [(Expr, Vec<Stmt>)], otherwise: Option<&mut [Stmt]>, scope: &mut Scope) -> R<()> {
        for (cond, body) in arms {
            self.guarded(cond, body, scope)?;
        }
        otherwise.map_or(Ok(()), |body| self.block(body, scope))
    }

    fn guarded(&mut self, cond: &mut Expr, body: &mut [Stmt], scope: &mut Scope) -> R<()> {
        self.value(cond, None, scope)?;
        self.block(body, scope)
    }

    fn for_loop(&mut self, stmt: &mut Stmt, scope: &mut Scope) -> R<()> {
        let Stmt::For { init, cond, update, body, .. } = stmt else { unreachable!("checked loop") };
        scope.frames.push(BTreeMap::new());
        if let Some(init) = init {
            self.statement(init, scope, false)?;
        }
        if let Some(cond) = cond {
            self.value(cond, None, scope)?;
        }
        if let Some(update) = update {
            self.statement(update, scope, false)?;
        }
        self.block(body, scope)?;
        scope.frames.pop();
        Ok(())
    }

    fn for_in(&mut self, name: &String, source: &mut Expr, body: &mut [Stmt], scope: &mut Scope) -> R<()> {
        self.value(source, None, scope)?;
        self.binding_block(&[name], body, scope)
    }

    fn match_statement(&mut self, subject: &mut Expr, arms: &mut [MatchArm], scope: &mut Scope) -> R<()> {
        self.value(subject, None, scope)?;
        for arm in arms {
            scope.frames.push(BTreeMap::new());
            for name in arm.pattern.names() {
                scope.define(name, None);
            }
            if let Some(guard) = &mut arm.guard {
                self.value(guard, None, scope)?;
            }
            self.block(&mut arm.body, scope)?;
            scope.frames.pop();
        }
        Ok(())
    }

    fn binding_block(&mut self, names: &[&String], body: &mut [Stmt], scope: &mut Scope) -> R<()> {
        scope.frames.push(BTreeMap::new());
        for name in names {
            scope.define(name, None);
        }
        let result = self.block(body, scope);
        scope.frames.pop();
        result
    }

    fn cleanup(
        &mut self, params: &mut [(String, Type, Pos)], names: &[&String], body: &mut [Stmt], args: &mut [Expr], scope: &mut Scope,
    ) -> R<()> {
        let types: Vec<Type> = params.iter().map(|p| p.1).collect();
        self.arguments("the cleanup", args, Some(&types), scope)?;
        scope.frames.push(BTreeMap::new());
        for (name, ty, _) in params {
            scope.define(name, callable(*ty));
            self.replace(ty);
        }
        let result = self.binding_block(names, body, scope);
        scope.frames.pop();
        result
    }

    /// The type of a local name. The outer `None` means that it is not local.
    fn local(&self, name: &str, scope: &Scope, pos: Pos) -> R<Option<Option<Signature>>> {
        let found = scope.lookup(name);
        if found.is_none() && scope.outer.contains(name) {
            return Err(error(pos, "E_CAPTURE", format!("a lambda that is used as a value cannot use '{name}' of the code around it")));
        }
        Ok(found)
    }

    fn arguments(&mut self, callee: &str, args: &mut [Expr], types: Option<&[Type]>, scope: &mut Scope) -> R<()> {
        for (i, arg) in args.iter_mut().enumerate() {
            let expected = types.and_then(|t| t.get(i)).copied().and_then(callable);
            let pos = arg.pos;
            self.expr(arg, expected, scope).map_err(|mut d| {
                if d.pos == pos && d.message.starts_with(MISMATCH) {
                    d.message = format!("argument {} of '{callee}': {}", i + 1, d.message);
                }
                d
            })?;
        }
        Ok(())
    }

    /// Rewrites one expression. The answer is its function type, if it has one.
    fn expr(&mut self, e: &mut Expr, expected: Option<Signature>, scope: &mut Scope) -> R<Option<Signature>> {
        if self.depth >= MAX_DEPTH {
            return Err(error(e.pos, "E_NESTING", "function value nesting limit exceeded"));
        }
        self.depth += 1;
        let found = self.expr_inner(e, expected, scope);
        self.depth -= 1;
        let found = found?;
        if let (Some(found), Some(want)) = (found, expected) {
            if found != want {
                let name = |index: Signature| self.type_names[index as usize].0.clone();
                return Err(error(e.pos, "E_TYPE", format!("{MISMATCH} {}, found {}", name(want), name(found))));
            }
        }
        Ok(found)
    }

    /// Each form has a method of its own, which keeps this frame small: long
    /// chains of operators nest deeply.
    fn expr_inner(&mut self, e: &mut Expr, expected: Option<Signature>, scope: &mut Scope) -> R<Option<Signature>> {
        match &e.kind {
            ExprKind::Var(_) => self.name(e, expected, scope),
            ExprKind::Call(..) => self.named_call(e, scope),
            ExprKind::MethodCall(..) => self.method_call(e, scope),
            ExprKind::Ascribe(..) => self.ascription(e, scope),
            ExprKind::Ownership(..) => self.ownership(e, expected, scope),
            ExprKind::Lambda { .. } => self.lambda(e, expected, scope),
            ExprKind::New(..) | ExprKind::SpawnTask { .. } => self.construction(e, scope),
            ExprKind::Sequence(..) => self.sequence(e, expected, scope),
            ExprKind::Ternary(..) => self.ternary(e, expected, scope),
            ExprKind::Binary(..) => self.operators(e, scope),
            _ => self.operands(e, scope),
        }
    }

    fn operands(&mut self, e: &mut Expr, scope: &mut Scope) -> R<Option<Signature>> {
        for child in children(&mut e.kind) {
            self.expr(child, None, scope)?;
        }
        Ok(None)
    }

    /// `a + b + c` nests in its left operand, so this walks that side in a loop.
    fn operators(&mut self, e: &mut Expr, scope: &mut Scope) -> R<Option<Signature>> {
        let pos = e.pos;
        let mut first = e;
        let mut rest = Vec::new();
        while matches!(first.kind, ExprKind::Binary(..)) {
            let ExprKind::Binary(_, left, right) = &mut first.kind else { unreachable!("checked operator") };
            rest.push(right.as_mut());
            first = left.as_mut();
        }
        rest.push(first);
        for operand in rest.into_iter().rev() {
            // The spec gives functions no equality, and no other operator either.
            if self.expr(operand, None, scope)?.is_some() {
                return Err(error(pos, "E_TYPE", "a function value is not an operand; call it"));
            }
        }
        Ok(None)
    }

    fn ternary(&mut self, e: &mut Expr, expected: Option<Signature>, scope: &mut Scope) -> R<Option<Signature>> {
        let ExprKind::Ternary(cond, yes, no) = &mut e.kind else { unreachable!("checked conditional") };
        self.expr(cond, None, scope)?;
        let first = self.expr(yes, expected, scope)?;
        let second = self.expr(no, expected.or(first), scope)?;
        Ok(first.or(second))
    }

    fn name(&mut self, e: &mut Expr, expected: Option<Signature>, scope: &Scope) -> R<Option<Signature>> {
        let ExprKind::Var(name) = &e.kind else { unreachable!("checked name") };
        if let Some(found) = self.local(name, scope, e.pos)? {
            return Ok(found);
        }
        if !self.functions.contains_key(name.as_str()) {
            if let Some(literal) = self.constants.literal(&self.const_scope, name, e.pos).filter(|_| self.in_lambda) { *e = literal; }
            return Ok(None);
        }
        let (index, variant) = self.named(name, expected, e.pos)?;
        *e = self.member(index, variant, e.pos);
        Ok(Some(index))
    }

    fn named_call(&mut self, e: &mut Expr, scope: &mut Scope) -> R<Option<Signature>> {
        let pos = e.pos;
        let ExprKind::Call(name, args) = &mut e.kind else { unreachable!("checked call") };
        if let Some(Some(index)) = self.local(name, scope, pos)? {
            let value = Expr { kind: ExprKind::Var(name.clone()), pos };
            let args = std::mem::take(args);
            return self.call(e, index, value, args, scope);
        }
        let target = match scope.lookup(name) {
            Some(_) => None,
            None => self.functions.get(name.as_str()).and_then(|all| {
                let exact = all.iter().find(|t| t.params.len() == args.len());
                exact.or_else(|| all.iter().find(|t| t.params.len() > args.len())).cloned()
            }),
        };
        self.arguments(name, args, target.as_ref().map(|t| t.params.as_slice()), scope)?;
        Ok(target.and_then(|t| callable(t.ret)))
    }

    fn method_call(&mut self, e: &mut Expr, scope: &mut Scope) -> R<Option<Signature>> {
        let pos = e.pos;
        let ExprKind::MethodCall(receiver, member, args) = &mut e.kind else { unreachable!("checked method call") };
        let calls = matches!(member.as_str(), "call" | "$atto_bare_call") || member == SIGNED_BARE_CALL;
        // `name.call(..)` of a declared function is already a direct call.
        let named = matches!(&receiver.kind, ExprKind::Var(n) if scope.lookup(n).is_none() && !scope.outer.contains(n));
        let found = if named { None } else { self.expr(receiver, None, scope)? };
        if let Some(index) = found {
            let mut args = std::mem::take(args);
            if member == SIGNED_BARE_CALL && !args.is_empty() {
                args.remove(0);
            }
            if member == "apply" {
                let [Expr { kind: ExprKind::Call(marker, items), .. }] = args.as_mut_slice() else {
                    return Err(error(pos, "E_ARITY", "apply expects one tuple of arguments"));
                };
                if marker != APPLY_TUPLE_LITERAL_NAME {
                    return Err(error(pos, "E_UNSUPPORTED", "apply on a function value needs a tuple literal"));
                }
                args = std::mem::take(items);
            } else if !calls {
                return Err(error(pos, "E_UNSUPPORTED", format!("a function value has no member '{member}'")));
            }
            let value = take(receiver);
            return self.call(e, index, value, args, scope);
        }
        let known = self.methods.get(member.as_str()).map(|all| {
            all.iter().filter(|(params, _)| params.len() == args.len()).cloned().collect::<Vec<_>>()
        });
        // The receiver's class is not known here. Use the types only if every
        // method of that name has the same ones.
        let known = known.filter(|all| all.windows(2).all(|two| two[0] == two[1])).and_then(|mut all| all.pop());
        self.arguments(member, args, known.as_ref().map(|(params, _)| params.as_slice()), scope)?;
        Ok(known.and_then(|(_, ret)| callable(ret)))
    }

    fn construction(&mut self, e: &mut Expr, scope: &mut Scope) -> R<Option<Signature>> {
        let (name, args, params) = match &mut e.kind {
            ExprKind::New(class, args) => {
                let params = self.constructors.get(class.as_str()).cloned();
                (class, args, params)
            }
            ExprKind::SpawnTask { func, args, .. } => {
                let params = self.functions.get(func.as_str()).and_then(|all| all.first()).map(|t| t.params.clone());
                (func, args, params)
            }
            _ => unreachable!("checked construction"),
        };
        self.arguments(name, args, params.as_deref(), scope)?;
        Ok(None)
    }

    fn ascription(&mut self, e: &mut Expr, scope: &mut Scope) -> R<Option<Signature>> {
        let ExprKind::Ascribe(value, ty, _) = &mut e.kind else { unreachable!("checked ascription") };
        let wanted = callable(*ty);
        self.expr(value, wanted, scope)?;
        if wanted.is_some() {
            *e = take(value);
        }
        Ok(wanted)
    }

    /// A function value is a plain copy, so a loan or a copy of it is the value
    /// itself.
    fn ownership(&mut self, e: &mut Expr, expected: Option<Signature>, scope: &mut Scope) -> R<Option<Signature>> {
        let ExprKind::Ownership(op, _, value) = &mut e.kind else { unreachable!("checked ownership") };
        let found = self.expr(value, expected, scope)?;
        if found.is_some() && matches!(op, OwnershipOp::Borrow | OwnershipOp::Copy | OwnershipOp::DeepCopy) {
            *e = take(value);
        }
        Ok(found)
    }

    fn lambda(&mut self, e: &mut Expr, expected: Option<Signature>, scope: &Scope) -> R<Option<Signature>> {
        if let Some(index) = expected {
            let variant = self.lift(e, index, scope)?;
            *e = self.member(index, variant, e.pos);
        }
        Ok(expected)
    }

    /// Put the constants into a lambda before its type is worked out. Later
    /// steps, `direct_lambda` too, read every name that is left as a capture.
    fn fill_lambda(&self, lambda: &mut Expr, scope: &Scope) {
        let ExprKind::Lambda { params, body, .. } = &mut lambda.kind else { return };
        let mut own: BTreeSet<String> = params.iter().cloned().collect();
        match body {
            LambdaBody::Expression(value) => self.put_constants(value, &own, scope, 0),
            LambdaBody::Statement(statement) => self.put_constants_in(std::slice::from_mut(statement), &mut own, scope, 0),
            LambdaBody::Block(body) => self.put_constants_in(body, &mut own, scope, 0),
        }
    }

    /// The statements that `lambda_types` admits. A name that one of them
    /// declares hides a constant from there on.
    fn put_constants_in(&self, body: &mut [Stmt], own: &mut BTreeSet<String>, scope: &Scope, depth: usize) {
        if depth >= MAX_DEPTH { return; }
        for statement in body {
            match statement {
                Stmt::Bind { name, init, .. } => {
                    self.put_constants(init, own, scope, depth);
                    own.insert(name.clone());
                }
                Stmt::Assign { value: e, .. } | Stmt::Expr(e) | Stmt::Return(Some(e), _) => self.put_constants(e, own, scope, depth),
                Stmt::Block(body) => self.put_constants_in(body, &mut own.clone(), scope, depth + 1),
                Stmt::If { arms, otherwise, .. } => {
                    for (condition, body) in arms {
                        self.put_constants(condition, own, scope, depth);
                        self.put_constants_in(body, &mut own.clone(), scope, depth + 1);
                    }
                    if let Some(body) = otherwise { self.put_constants_in(body, &mut own.clone(), scope, depth + 1); }
                }
                _ => {}
            }
        }
    }

    fn put_constants(&self, e: &mut Expr, own: &BTreeSet<String>, scope: &Scope, depth: usize) {
        if depth >= MAX_DEPTH || matches!(e.kind, ExprKind::Sequence(..)) { return; }
        if let ExprKind::Var(name) = &e.kind {
            if own.contains(name) || scope.outer.contains(name) || scope.lookup(name).is_some() { return; }
            if let Some(literal) = self.constants.literal(&self.const_scope, name, e.pos) { *e = literal; }
            return;
        }
        for child in children(&mut e.kind) { self.put_constants(child, own, scope, depth + 1); }
    }

    fn sequence(&mut self, e: &mut Expr, expected: Option<Signature>, scope: &mut Scope) -> R<Option<Signature>> {
        let ExprKind::Sequence(steps, tail) = &mut e.kind else { unreachable!("checked sequence") };
        scope.frames.push(BTreeMap::new());
        self.statements(steps, scope, false)?;
        let found = self.expr(tail, expected, scope)?;
        scope.frames.pop();
        Ok(found)
    }

    fn member(&self, index: Signature, variant: String, pos: Pos) -> Expr {
        let base = Expr { kind: ExprKind::Var(self.type_names[index as usize].0.clone()), pos };
        Expr { kind: ExprKind::Member(Box::new(base), variant), pos }
    }

    /// Uses the declared function `name` as a value.
    fn named(&mut self, name: &str, expected: Option<Signature>, pos: Pos) -> R<(Signature, String)> {
        let all = self.functions[name].clone();
        let wanted = expected.map(|index| self.signature(index, pos)).transpose()?;
        let chosen = match &wanted {
            Some(want) if all.len() > 1 => all.iter().find(|t| t.params == want.params && t.ret == want.result),
            _ if all.len() > 1 => None,
            _ => all.first(),
        };
        let Some(target) = chosen else {
            return Err(error(pos, "E_TYPE", format!("no single declaration of '{name}' fits; give the value a function type")));
        };
        if let Some(reason) = target.refusal {
            return Err(error(pos, "E_UNSUPPORTED", format!("{reason} cannot be used as a value: '{name}'")));
        }
        let signature = CallableSignature::scalar(target.params.clone(), target.ret, pos)?;
        let index = self.intern(&signature, pos);
        let variant = format!("{name}/{}", target.params.len());
        self.members.entry(index).or_default().insert(variant.clone(), (name.to_owned(), target.pure));
        Ok((index, variant))
    }

    /// Turns a lambda without captures into a private function.
    fn lift(&mut self, lambda: &mut Expr, index: Signature, scope: &Scope) -> R<String> {
        let want = self.signature(index, lambda.pos)?;
        let pos = lambda.pos;
        let declared = declared_parameter_types(lambda)?;
        let ExprKind::Lambda { params, return_type, body, .. } = &mut lambda.kind else { unreachable!("checked lambda") };
        if params.len() != want.params.len() {
            return Err(error(pos, "E_ARITY", format!("expected a lambda with {} parameters, found {}", want.params.len(), params.len())));
        }
        for (name, (found, wanted)) in params.iter().zip(declared.iter().zip(&want.params)) {
            if found.is_some_and(|found| found != *wanted) {
                return Err(error(pos, "E_TYPE", format!("lambda parameter '{name}' must have type {}", wanted.name())));
            }
        }
        if let Some(text) = return_type {
            let found = super::lambda_types::annotation(text, pos)?;
            if found != want.result {
                return Err(error(pos, "E_TYPE", format!("the lambda gives {}, expected {}", found.name(), want.result.name())));
            }
        }
        let mut body = match std::mem::replace(body, LambdaBody::Block(Vec::new())) {
            LambdaBody::Expression(value) if want.result == Type::Void => vec![Stmt::Expr(*value)],
            LambdaBody::Expression(value) => {
                let at = value.pos;
                vec![Stmt::Return(Some(*value), at)]
            }
            LambdaBody::Statement(statement) => vec![*statement],
            LambdaBody::Block(body) => body,
        };
        let mut params: Vec<Param> = params.iter().zip(&want.params).map(|(name, ty)| parameter(name.clone(), *ty, pos)).collect();
        let mut outer = scope.outer.clone();
        outer.extend(scope.frames.iter().flat_map(|frame| frame.keys().cloned()));
        // The name keeps the file, because extension methods are active per file.
        let mut name = format!("{}{}", crate::import_link::LIFTED, self.lambdas);
        if !self.file.is_empty() {
            name = crate::module_lower::member_name(&self.file, &name);
        }
        self.lambdas += 1;
        let mut ret = want.result;
        let around = std::mem::replace(&mut self.in_lambda, true);
        self.body(&mut params, &mut ret, &mut body, outer)?;
        self.in_lambda = around;
        self.generated.push(function(name.clone(), params, ret, body, false, pos));
        self.members.entry(index).or_default().insert(name.clone(), (name.clone(), false));
        Ok(name)
    }

    fn call(&mut self, e: &mut Expr, index: Signature, value: Expr, mut args: Vec<Expr>, scope: &mut Scope) -> R<Option<Signature>> {
        let want = self.signature(index, e.pos)?;
        if args.len() != want.params.len() {
            return Err(error(e.pos, "E_ARITY", format!("the function value expects {} arguments, got {}", want.params.len(), args.len())));
        }
        self.arguments("the function value", &mut args, None, scope)?;
        args.insert(0, value);
        self.members.entry(index).or_default();
        self.dispatched.insert(index);
        e.kind = ExprKind::Call(dispatcher(index), args);
        Ok(None)
    }

    /// Adds the enums, the dispatchers and the lifted lambdas.
    fn finish(mut self, program: &mut Program) -> R<()> {
        for (&index, members) in &self.members {
            let (name, pos) = self.type_names[index as usize].clone();
            if members.len() > crate::parser::MAX_MEMBERS {
                return Err(error(pos, "E_SOURCE_LIMIT", format!("more than {} values of type {name}", crate::parser::MAX_MEMBERS)));
            }
            // Without a value the type cannot be made, but an enum is never empty.
            let none = BTreeMap::from([("$none".to_owned(), (String::new(), false))]);
            let members = if members.is_empty() { &none } else { members };
            if self.dispatched.contains(&index) {
                let want = self.signature(index, pos)?;
                let params: Vec<Param> = std::iter::once(Type::Named(index))
                    .chain(want.params.iter().copied())
                    .enumerate()
                    .map(|(i, ty)| parameter(format!("argument {i}"), ty, pos))
                    .collect();
                let args: Vec<Expr> = params[1..].iter().map(|p| Expr { kind: ExprKind::Var(p.name.clone()), pos }).collect();
                let arms = members.iter().map(|(variant, (target, _))| MatchArm {
                    pattern: Pattern::Variant(name.clone(), variant.clone()),
                    guard: None,
                    body: arm_body(target, &args, want.result, pos),
                    pos,
                });
                let subject = Expr { kind: ExprKind::Var(params[0].name.clone()), pos };
                let body = vec![Stmt::Match { subject, arms: arms.collect(), pos }];
                let pure = members.values().all(|(_, pure)| *pure);
                self.generated.push(function(dispatcher(index), params, want.result, body, pure, pos));
            }
            let variants = members.keys().map(|variant| (variant.clone(), pos)).collect();
            program.enums.push(EnumDecl { name, pos, params: Vec::new(), fields: vec![Vec::new(); members.len()], variants });
        }
        program.type_names = self.type_names;
        if program.funcs.len().saturating_add(self.generated.len()) > crate::parser::MAX_FUNCS {
            return Err(error(START, "E_SOURCE_LIMIT", "function values exceed the module function budget"));
        }
        program.funcs.append(&mut self.generated);
        Ok(())
    }
}

fn take(value: &mut Expr) -> Expr {
    let pos = value.pos;
    std::mem::replace(value, Expr { kind: ExprKind::SelfRef, pos })
}

fn arm_body(target: &str, args: &[Expr], result: Type, pos: Pos) -> Vec<Stmt> {
    if target.is_empty() {
        let kind = match result {
            Type::Void => return vec![Stmt::Return(None, pos)],
            Type::Bool => ExprKind::Bool(false),
            Type::Float => ExprKind::Float(0),
            Type::Str => ExprKind::Str(String::new()),
            _ => ExprKind::Int(Some(0)),
        };
        return vec![Stmt::Return(Some(Expr { kind, pos }), pos)];
    }
    let call = Expr { kind: ExprKind::Call(target.to_owned(), args.to_vec()), pos };
    match result {
        Type::Void => vec![Stmt::Expr(call), Stmt::Return(None, pos)],
        _ => vec![Stmt::Return(Some(call), pos)],
    }
}

fn parameter(name: String, ty: Type, pos: Pos) -> Param {
    Param { receives: None, omittable: false, none_default: None, omission_default: None, name, ty, mutable: false, pos }
}

fn function(name: String, params: Vec<Param>, ret: Type, body: Vec<Stmt>, is_pure: bool, pos: Pos) -> Func {
    Func { name, pos, is_generator: false, is_suspending: false, is_pure, declared_effects: None, params, ret, body }
}

/// The direct operands of an expression, without statements inside it.
fn children(kind: &mut ExprKind) -> Vec<&mut Expr> {
    match kind {
        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Str(_) | ExprKind::Var(_) | ExprKind::SelfRef
        | ExprKind::StateRead(_) | ExprKind::Spawn(..) | ExprKind::Duration(_) | ExprKind::Lambda { .. } | ExprKind::Task { .. }
        | ExprKind::SuspLambda { .. } => vec![],
        ExprKind::Unary(_, x) | ExprKind::Trap(x) | ExprKind::Ownership(_, _, x) | ExprKind::Ascribe(x, _, _) | ExprKind::Propagate(x)
        | ExprKind::Member(x, _) | ExprKind::Spread(x) | ExprKind::Await(x) | ExprKind::Sequence(_, x) => vec![x],
        ExprKind::Binary(_, x, y) | ExprKind::Index(x, y) => vec![x, y],
        ExprKind::Ternary(x, y, z) => vec![x, y, z],
        ExprKind::Call(_, args) | ExprKind::New(_, args) | ExprKind::Array(args) | ExprKind::SpawnTask { args, .. } => args.iter_mut().collect(),
        ExprKind::MethodCall(x, _, args) => std::iter::once(x.as_mut()).chain(args).collect(),
        ExprKind::Slice { base, start, end, step } => {
            std::iter::once(base.as_mut()).chain([start, end, step].into_iter().flatten().map(|x| x.as_mut())).collect()
        }
    }
}

/// Notes which names are used as values and which are called.
fn survey_body(body: &mut [Stmt], scope: &mut Scope, depth: usize) -> R<()> {
    for stmt in body {
        if depth >= MAX_DEPTH {
            return Err(error(START, "E_NESTING", "function value nesting limit exceeded"));
        }
        let depth = depth + 1;
        match stmt {
            Stmt::Bind { init: e, .. } | Stmt::Assign { value: e, .. } | Stmt::Expr(e) | Stmt::Throw(e, _) | Stmt::Raise(e, _)
            | Stmt::Yield(e, _) | Stmt::YieldFrom(e, _) | Stmt::Return(Some(e), _) => survey(e, scope, depth)?,
            Stmt::FieldAssign { target, value, .. } => {
                survey(target, scope, depth)?;
                survey(value, scope, depth)?;
            }
            Stmt::Return(None, _) | Stmt::Break(_) | Stmt::Continue(_) => {}
            Stmt::StateWrite { body, .. } | Stmt::Block(body) | Stmt::Loop { body, .. } | Stmt::UsingTelemetry { body, .. } => {
                survey_body(body, scope, depth)?;
            }
            Stmt::Try { body, catch, finally, .. } => {
                survey_body(body, scope, depth)?;
                for body in catch.iter_mut().map(|c| &mut c.1).chain(finally) {
                    survey_body(body, scope, depth)?;
                }
            }
            Stmt::Defer { body, args, .. } | Stmt::Recover { body, args, .. } => {
                for arg in args {
                    survey(arg, scope, depth)?;
                }
                survey_body(body, scope, depth)?;
            }
            Stmt::If { arms, otherwise, .. } => {
                for (cond, body) in arms {
                    survey(cond, scope, depth)?;
                    survey_body(body, scope, depth)?;
                }
                if let Some(body) = otherwise {
                    survey_body(body, scope, depth)?;
                }
            }
            Stmt::While { cond: e, body, .. } | Stmt::ForIn { source: e, body, .. } => {
                survey(e, scope, depth)?;
                survey_body(body, scope, depth)?;
            }
            Stmt::For { init, cond, update, body, .. } => {
                for stmt in [init, update].into_iter().flatten() {
                    survey_body(std::slice::from_mut(stmt.as_mut()), scope, depth)?;
                }
                if let Some(cond) = cond {
                    survey(cond, scope, depth)?;
                }
                survey_body(body, scope, depth)?;
            }
            Stmt::Match { subject, arms, .. } => {
                survey(subject, scope, depth)?;
                for arm in arms {
                    if let Some(guard) = &mut arm.guard {
                        survey(guard, scope, depth)?;
                    }
                    survey_body(&mut arm.body, scope, depth)?;
                }
            }
        }
    }
    Ok(())
}

fn survey(e: &mut Expr, scope: &mut Scope, depth: usize) -> R<()> {
    if depth >= MAX_DEPTH {
        return Err(error(e.pos, "E_NESTING", "function value nesting limit exceeded"));
    }
    match &mut e.kind {
        ExprKind::Var(name) => {
            scope.values.insert(name.clone());
        }
        ExprKind::Call(name, _) => {
            scope.called.insert(name.clone());
        }
        ExprKind::MethodCall(receiver, _, args) => {
            scope.methods = true;
            if let ExprKind::Var(name) = &receiver.kind {
                scope.called.insert(name.clone());
                for arg in args {
                    survey(arg, scope, depth + 1)?;
                }
                return Ok(());
            }
        }
        ExprKind::Sequence(steps, _) => survey_body(steps, scope, depth + 1)?,
        ExprKind::Lambda { body, .. } => match body {
            LambdaBody::Expression(e) => survey(e, scope, depth + 1)?,
            LambdaBody::Statement(s) => survey_body(std::slice::from_mut(s.as_mut()), scope, depth + 1)?,
            LambdaBody::Block(body) => survey_body(body, scope, depth + 1)?,
        },
        _ => {}
    }
    for child in children(&mut e.kind) {
        survey(child, scope, depth + 1)?;
    }
    Ok(())
}
