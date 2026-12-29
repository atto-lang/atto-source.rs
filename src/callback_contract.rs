//! Opt-in contracts for immutable, directly invoked scalar lambdas in main.
//! Bounds are per activation. Exceptional paths do not satisfy a minimum.
//! Unsupported control flow is rejected, never approximated by counting sites.
use crate::{
    ast::*,
    diag::{Diagnostic, Pos},
};
type Result<T> = std::result::Result<T, Diagnostic>;

pub struct Contract<'a> {
    pub callback: &'a str,
    pub after: Option<&'a str>,
    pub min: usize,
    pub max: usize,
}

fn denied(p: Pos) -> Diagnostic {
    Diagnostic::new(
        p,
        "E_CALLBACK_PROFILE",
        "expected a closed main with direct scalar lambdas and explicit returns",
    )
}

/// No source syntax changes. Specialized paths that bypass the normal
/// checked-program handoff cannot return an artifact through this API.
pub fn compile(source: &str, contract: &Contract) -> Result<Vec<u8>> {
    if source.len() > crate::SOURCE_CAP || crate::library::expand(source)? != source {
        return Err(denied(Pos::default()));
    }
    let mut typed = None;
    let bytes = crate::compile_inner_mode_with_direct_declarations(
        source,
        None,
        false,
        crate::WasmOutput::Plain,
        Some(&mut typed),
        None,
        Some(contract),
    )?;
    typed.ok_or_else(|| denied(Pos::default()))?;
    Ok(bytes)
}

#[derive(Clone, Copy)]
struct State {
    lo: usize,
    hi: usize,
    ready: bool,
}

fn join(a: Option<State>, b: Option<State>) -> Option<State> {
    match (a, b) {
        (Some(x), Some(y)) => Some(State {
            lo: x.lo.min(y.lo),
            hi: x.hi.max(y.hi),
            ready: x.ready && y.ready,
        }),
        _ => a.or(b),
    }
}

impl Contract<'_> {
    pub(super) fn verify(&self, program: &Program) -> Result<()> {
        let [main] = program.funcs.as_slice() else {
            return Err(denied(Pos::default()));
        };
        if main.name != "main"
            || main.is_generator
            || main.is_suspending
            || !program.classes.is_empty()
            || !program.actors.is_empty()
            || !program.enums.is_empty()
            || program.actor_interface.is_some()
            || self.min > self.max
            || self.after == Some(self.callback)
        {
            return Err(denied(main.pos));
        }
        let mut names = Vec::new();
        let mut body = &main.body[..];
        while let Some((
            Stmt::Bind {
                name,
                init,
                kind: BindKind::Val | BindKind::Const,
                ..
            },
            rest,
        )) = body.split_first()
        {
            let ExprKind::Lambda {
                body: LambdaBody::Expression(expr),
                ..
            } = &init.kind
            else {
                break;
            };
            // A hidden path back into main or a sibling would invalidate the summary.
            self.expression(
                expr,
                &mut State {
                    lo: 0,
                    hi: 0,
                    ready: false,
                },
                false,
                0,
            )?;
            names.push(name.as_str());
            body = rest;
        }
        if !names.contains(&self.callback) || self.after.is_some_and(|n| !names.contains(&n)) {
            return Err(denied(main.pos));
        }
        let entry = State {
            lo: 0,
            hi: 0,
            ready: self.after.is_none(),
        };
        if self.block(body, entry, 0, main.pos)?.is_some() {
            return Err(denied(main.pos));
        }
        Ok(())
    }

    fn expression(&self, e: &Expr, s: &mut State, allow_calls: bool, depth: usize) -> Result<()> {
        if depth > 64 {
            return Err(denied(e.pos));
        }
        match &e.kind {
            ExprKind::Int(_) | ExprKind::Bool(_) | ExprKind::Var(_) => (),
            ExprKind::Unary(_, x) => self.expression(x, s, allow_calls, depth + 1)?,
            ExprKind::Binary(
                BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Eq | BinOp::Lt,
                a,
                b,
            ) => {
                self.expression(a, s, allow_calls, depth + 1)?;
                self.expression(b, s, allow_calls, depth + 1)?;
            }
            ExprKind::Call(name, args) if allow_calls => {
                for arg in args {
                    self.expression(arg, s, true, depth + 1)?;
                }
                if name == self.callback {
                    if !s.ready {
                        return Err(Diagnostic::new(
                            e.pos,
                            "E_CALLBACK_ORDER",
                            format!(
                                "{} requires prior success of {}",
                                name,
                                self.after.unwrap_or("")
                            ),
                        ));
                    }
                    if s.hi >= self.max {
                        return Err(Diagnostic::new(
                            e.pos,
                            "E_CALLBACK_MAX",
                            format!("{} may exceed {} calls", name, self.max),
                        ));
                    }
                    s.hi += 1;
                    s.lo += 1;
                } else if Some(name.as_str()) == self.after {
                    // Only the normal edge continues. No catches in this profile.
                    s.ready = true;
                } else {
                    return Err(denied(e.pos));
                }
            }
            _ => return Err(denied(e.pos)),
        }
        Ok(())
    }

    fn block(&self, body: &[Stmt], entry: State, depth: usize, pos: Pos) -> Result<Option<State>> {
        if depth > 48 {
            return Err(denied(pos));
        }
        let mut flow = Some(entry);
        for stmt in body {
            let Some(mut s) = flow else {
                return Err(denied(pos));
            };
            flow = match stmt {
                Stmt::Bind { init: e, name, .. }
                    if name != self.callback && Some(name.as_str()) != self.after =>
                {
                    self.expression(e, &mut s, true, 0)?;
                    Some(s)
                }
                Stmt::Expr(e) => {
                    self.expression(e, &mut s, true, 0)?;
                    Some(s)
                }
                Stmt::Return(Some(e), p) => {
                    self.expression(e, &mut s, true, 0)?;
                    if s.lo < self.min {
                        return Err(Diagnostic::new(
                            *p,
                            "E_CALLBACK_MIN",
                            format!(
                                "{} needs {} successful calls before return",
                                self.callback, self.min
                            ),
                        ));
                    }
                    None
                }
                Stmt::If {
                    arms,
                    otherwise,
                    pos: p,
                } => {
                    let mut exits = None;
                    for (cond, branch) in arms {
                        self.expression(cond, &mut s, true, 0)?;
                        exits = join(exits, self.block(branch, s, depth + 1, *p)?);
                    }
                    join(
                        exits,
                        match otherwise {
                            Some(other) => self.block(other, s, depth + 1, *p)?,
                            None => Some(s),
                        },
                    )
                }
                _ => return Err(denied(pos)),
            };
        }
        Ok(flow)
    }
}
