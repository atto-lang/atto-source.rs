//! Closed, checked struct IR -> ordinary native scalar MIR input.
//! Boolean slots have 0/1 representation only after type checking. Guards
//! use lazy conditionals so a non-selected constructor arm cannot trap.
use crate::frontend::{Expr as E, Function, Local, Program};
use atto_compiler::ast::{BinOp, Type};
use atto_compiler::check::{TExpr, TFunc, TProgram, TStmt, TE};

type Result<T> = std::result::Result<T, String>;

fn unsupported(reason: &str) -> String {
    format!("E_NATIVE_STRUCT: {reason}")
}
fn name(index: u32, main: u32) -> String {
    if index == main {
        "main".into()
    } else {
        format!("atto_struct_{index}")
    }
}
fn choose(test: E, yes: E, no: E) -> E {
    E::Conditional {
        condition: Box::new(test),
        when_true: Box::new(yes),
        when_false: Box::new(no),
    }
}
fn truth(v: E) -> E {
    E::Equals(Box::new(v), Box::new(E::Integer(1)))
}
fn boolean(test: E) -> E {
    choose(test, E::Integer(1), E::Integer(0))
}

struct Builder {
    main: u32,
    slots: Vec<Option<String>>,
    locals: Vec<Local>,
}
impl Builder {
    fn expr(&self, value: &TE, depth: usize) -> Result<E> {
        if depth > 64 || !matches!(value.ty, Type::Int | Type::Bool) {
            return Err(unsupported("expression depth or type"));
        }
        let child = |e: &TE| self.expr(e, depth + 1);
        let boxed = |e: &TE| child(e).map(Box::new);
        Ok(match &value.e {
            TExpr::I64(n) => E::Integer(*n),
            TExpr::Bool(b) => E::Integer(i64::from(*b)),
            TExpr::Local(slot) => E::Name(
                self.slots
                    .get(*slot as usize)
                    .and_then(Clone::clone)
                    .ok_or_else(|| unsupported("uninitialized local"))?,
            ),
            TExpr::Neg(e) => E::Negate(boxed(e)?),
            TExpr::Not(e) => boolean(E::Equals(boxed(e)?, Box::new(E::Integer(0)))),
            TExpr::Bin(op, a, b) => {
                let (a, b) = (boxed(a)?, boxed(b)?);
                match op {
                    BinOp::Add => E::Add(a, b),
                    BinOp::Sub => E::Subtract(a, b),
                    BinOp::Mul => E::Multiply(a, b),
                    BinOp::Eq => boolean(E::Equals(a, b)),
                    BinOp::Ne => choose(E::Equals(a, b), E::Integer(0), E::Integer(1)),
                    // Both inputs to the source boolean operators are eager.
                    BinOp::And => E::Multiply(a, b),
                    BinOp::Or => choose(
                        E::Equals(Box::new(E::Add(a, b)), Box::new(E::Integer(0))),
                        E::Integer(0),
                        E::Integer(1),
                    ),
                    _ => return Err(unsupported("operator")),
                }
            }
            TExpr::Ternary(c, a, b) => choose(truth(child(c)?), child(a)?, child(b)?),
            TExpr::Call(i, args) => E::Call {
                name: name(*i, self.main),
                args: args.iter().map(child).collect::<Result<Vec<_>>>()?,
            },
            _ => return Err(unsupported("expression")),
        })
    }

    fn bind(&mut self, value: E) -> Result<String> {
        if self.locals.len() >= 4096 {
            return Err(unsupported("local budget"));
        }
        let name = format!("s{}", self.locals.len());
        self.locals.push(Local {
            name: name.clone(),
            value,
        });
        Ok(name)
    }
    fn statements(&mut self, body: &[TStmt], guard: Option<&str>, depth: usize) -> Result<()> {
        if depth > 24 {
            return Err(unsupported("branch depth"));
        }
        for stmt in body {
            match stmt {
                TStmt::Set(i, e) => {
                    let mut v = self.expr(e, 0)?;
                    let slot = *i as usize;
                    let old = self
                        .slots
                        .get(slot)
                        .ok_or_else(|| unsupported("invalid local"))?;
                    if let Some(condition) = guard {
                        let prior = old
                            .clone()
                            .ok_or_else(|| unsupported("uninitialized branch target"))?;
                        v = choose(truth(E::Name(condition.into())), v, E::Name(prior));
                    }
                    let next = self.bind(v)?;
                    self.slots[slot] = Some(next);
                }
                TStmt::Block(block) => self.statements(block, guard, depth + 1)?,
                TStmt::If(arms, other) => {
                    let [(test, yes)] = arms.as_slice() else {
                        return Err(unsupported("multiple guards"));
                    };
                    // Snapshot before either arm writes a local used in the condition.
                    let mut test = self.expr(test, 0)?;
                    if let Some(outer) = guard {
                        test = choose(truth(E::Name(outer.into())), test, E::Integer(0));
                    }
                    let first = self.bind(test)?;
                    self.statements(yes, Some(&first), depth + 1)?;
                    if let Some(no) = other {
                        let outer = guard.map(|n| E::Name(n.into())).unwrap_or(E::Integer(1));
                        let second =
                            self.bind(E::Subtract(Box::new(outer), Box::new(E::Name(first))))?;
                        self.statements(no, Some(&second), depth + 1)?;
                    }
                }
                _ => return Err(unsupported("statement")),
            }
        }
        Ok(())
    }
    fn function(f: &TFunc, index: u32, main: u32) -> Result<Function> {
        if !matches!(f.ret, Type::Int | Type::Bool)
            || f.params
                .iter()
                .chain(&f.locals)
                .any(|t| !matches!(t, Type::Int | Type::Bool))
        {
            return Err(unsupported("non-scalar signature"));
        }
        let params: Vec<_> = (0..f.params.len()).map(|i| format!("p{i}")).collect();
        let mut slots: Vec<_> = params.iter().cloned().map(Some).collect();
        slots.resize(slots.len() + f.locals.len(), None);
        let mut b = Builder {
            main,
            slots,
            locals: vec![],
        };
        let Some((TStmt::Return(Some(value)), body)) = f.body.split_last() else {
            return Err(unsupported("expected terminal scalar return"));
        };
        b.statements(body, None, 0)?;
        let expression = b.expr(value, 0)?;
        Ok(Function {
            name: name(index, main),
            exported: false,
            params,
            locals: b.locals,
            expression,
        })
    }
}

pub(super) fn adapt(p: &TProgram) -> Result<Program> {
    if !p.imports.is_empty()
        || !p.globals.is_empty()
        || !p.tasks.is_empty()
        || !p.generators.is_empty()
        || p.task_main
        || p.guest_eh
        || p.raise_tag
        || p.heap
        || p.strings
        || !p.actors.is_empty()
    {
        return Err(unsupported("closed scalar functions required"));
    }
    let entry = p
        .funcs
        .get(p.main as usize)
        .ok_or_else(|| unsupported("missing entry"))?;
    if !entry.params.is_empty() || entry.ret != Type::Int {
        return Err(unsupported("entry signature"));
    }
    let functions = p
        .funcs
        .iter()
        .enumerate()
        .map(|(i, f)| Builder::function(f, i as u32, p.main))
        .collect::<Result<_>>()?;
    Ok(Program {
        functions,
        exports: vec![],
    })
}
