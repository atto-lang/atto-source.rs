//! Compile-time parameter attributes for the closed static callback profile.
//! Only scan declaration parameters. Statement-leading @ stays a const binding.
use super::*;
use crate::ast::{BinOp, Expr, ExprKind, Stmt, Type};
const LIMIT: usize = 8;
const BAD: &str = "E_CALLBACK_ANNOTATION";
const PROFILE: &str = "E_CALLBACK_PROFILE";

#[derive(Clone)]
struct Param {
    name: String,
    min: u64,
    max: u64,
    unary: bool,
    needs: Vec<usize>,
    after_init: Option<String>,
}
struct Policy {
    params: Vec<Param>,
    group: Vec<usize>,
}

struct Cursor<'a> {
    t: &'a [Token],
    i: usize,
}
impl Cursor<'_> {
    fn eat(&mut self, kind: Tok) -> bool {
        if self.t.get(self.i).is_some_and(|x| x.tok == kind) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn pos(&self) -> Pos {
        self.t
            .get(self.i)
            .unwrap_or_else(|| self.t.last().unwrap())
            .pos
    }
    fn expect(&mut self, kind: Tok) -> R<()> {
        if self.eat(kind.clone()) {
            Ok(())
        } else {
            Err(fail(self.pos(), BAD, format!("expected {kind:?}")))
        }
    }
    fn ident(&mut self) -> R<String> {
        if let Some(Token {
            tok: Tok::Ident(s), ..
        }) = self.t.get(self.i)
        {
            self.i += 1;
            Ok(s.clone())
        } else {
            Err(fail(self.pos(), BAD, "expected a name"))
        }
    }
    fn bound(&mut self) -> R<u64> {
        if let Some(Token {
            tok: Tok::Int(Some(n)),
            ..
        }) = self.t.get(self.i)
        {
            if *n <= u32::MAX as u64 {
                self.i += 1;
                return Ok(*n);
            }
        }
        Err(fail(
            self.pos(),
            BAD,
            "expected a nonnegative 32-bit invocation bound",
        ))
    }
}
fn parse(t: &[Token], f: &Func, group: Vec<String>) -> R<(Policy, usize)> {
    let mut c = Cursor {
        t,
        i: f.args_start + 1,
    };
    let mut params = Vec::<Param>::new();
    let mut edges = Vec::new();
    while c.i < f.args_end && (t[c.i].tok == Tok::At || is(t, c.i, "Fnc")) {
        let pos = c.pos();
        if params.len() == LIMIT {
            return Err(fail(pos, PROFILE, "at most eight callback parameters"));
        }
        let mut bounds = None;
        let mut after_init = None;
        let mut seen = BTreeSet::new();
        while c.eat(Tok::At) {
            let tag = c.ident()?;
            if !seen.insert(tag.clone()) {
                return Err(fail(pos, BAD, "duplicate callback annotation"));
            }
            let pair = match tag.as_str() {
                "once" => (1, 1),
                "optional" => (0, 1),
                "never" => (0, 0),
                "many" => (0, u64::MAX),
                "some" => (1, u64::MAX),
                "at_least" | "at_most" | "between" | "exactly" => {
                    c.expect(Tok::LParen)?;
                    let n = c.bound()?;
                    let b = match tag.as_str() {
                        "at_least" => (n, u64::MAX),
                        "at_most" => (0, n),
                        "between" => {
                            c.expect(Tok::Comma)?;
                            (n, c.bound()?)
                        }
                        _ if n > 0 => (n, n),
                        _ => return Err(fail(pos, BAD, "use @never for zero calls")),
                    };
                    c.expect(Tok::RParen)?;
                    b
                }
                "after_init" => {
                    c.expect(Tok::LParen)?;
                    let local = c.ident()?;
                    if local == "_" || crate::parser::is_reserved(&local) {
                        return Err(fail(pos, BAD, "expected a named val milestone"));
                    }
                    after_init = Some(local);
                    c.expect(Tok::RParen)?;
                    continue;
                }
                "after" | "before" => {
                    c.expect(Tok::LParen)?;
                    let other = c.ident()?;
                    c.expect(Tok::RParen)?;
                    edges.push((params.len(), other, tag == "before", pos));
                    continue;
                }
                // These are verified by direct-only, synchronous, leaf dispatch.
                "noescape" | "serial" | "nonreentrant" => continue,
                _ => {
                    return Err(fail(
                        pos,
                        BAD,
                        format!("unknown callback annotation @{tag}"),
                    ))
                }
            };
            if pair.0 > pair.1 || bounds.replace(pair).is_some() {
                return Err(fail(pos, BAD, "conflicting invocation bounds"));
            }
        }
        c.expect(Tok::Ident("Fnc".into()))?;
        let unary = c.eat(Tok::Lt);
        if unary {
            c.expect(Tok::Ident("int".into()))?;
            c.expect(Tok::Comma)?;
            c.expect(Tok::Ident("int".into()))?;
            c.expect(Tok::Gt)?;
        }
        let name = c.ident()?;
        if crate::parser::is_reserved(&name)
            || params.iter().any(|p| p.name == name)
            || name == f.name
        {
            return Err(fail(pos, BAD, "duplicate or reserved callback name"));
        }
        let (min, max) = bounds.unwrap_or((0, u64::MAX));
        params.push(Param {
            name,
            min,
            max,
            unary,
            needs: vec![],
            after_init,
        });
        if c.i == f.args_end {
            break;
        }
        c.expect(Tok::Comma)?;
        if c.i == f.args_end {
            return Err(fail(pos, BAD, "missing parameter after comma"));
        }
    }
    if params.is_empty() {
        return Err(fail(c.pos(), BAD, "expected leading callback parameters"));
    }
    for (i, other, before, pos) in edges {
        let j = params
            .iter()
            .position(|p| p.name == other)
            .ok_or_else(|| fail(pos, BAD, "unknown prerequisite"))?;
        let (a, b) = if before { (i, j) } else { (j, i) };
        if a == b {
            return Err(fail(pos, BAD, "self-dependent callback"));
        }
        params[b].needs.push(a);
    }
    let mut members = vec![];
    for name in group {
        let i = params
            .iter()
            .position(|p| p.name == name)
            .ok_or_else(|| fail(c.pos(), BAD, "unknown outcome"))?;
        if members.contains(&i) {
            return Err(fail(c.pos(), BAD, "duplicate outcome"));
        }
        members.push(i);
    }
    Ok((
        Policy {
            params,
            group: members,
        },
        c.i,
    ))
}

// Keep an independent interval for the group sum. Adding individual lower
// bounds after a branch would lose the correlation between alternative outcomes.
// The group occupies LIMIT. One additional bit per callback records
// successful completion of its own outer-scope initializer.
const READY: usize = LIMIT + 1;
const COUNT_SLOTS: usize = READY + LIMIT;
type Counts = [(u64, u64); COUNT_SLOTS];
fn join(a: Option<Counts>, b: Option<Counts>) -> Option<Counts> {
    match (a, b) {
        (Some(mut x), Some(y)) => {
            for (i, (lo, hi)) in x.iter_mut().enumerate() {
                *lo = (*lo).min(y[i].0);
                *hi = (*hi).max(y[i].1)
            }
            Some(x)
        }
        _ => a.or(b),
    }
}
// Across all nested loops in a template. Charge even empty bodies and
// zero-trip shape checks, and never reset the budget at a branch.
struct Work(usize);
impl Work {
    fn spend(&mut self, pos: Pos) -> R<()> {
        self.0 = self
            .0
            .checked_sub(1)
            .ok_or_else(|| fail(pos, PROFILE, "callback analysis work limit"))?;
        Ok(())
    }
}

enum Trips {
    Exact(usize),
    Dynamic,
}

// The admitted body cannot mutate the induction variable or bound.
fn trips(init: &Stmt, cond: &Expr, update: &Stmt) -> Option<Trips> {
    let Stmt::Bind {
        kind: crate::ast::BindKind::Let,
        name,
        ty: None | Some(Type::Int),
        init,
        ..
    } = init
    else {
        return None;
    };
    let ExprKind::Int(Some(start)) = init.kind else {
        return None;
    };
    let ExprKind::Binary(BinOp::Lt, lhs, rhs) = &cond.kind else {
        return None;
    };

    let Stmt::Assign {
        name: dst, value, ..
    } = update
    else {
        return None;
    };
    let ExprKind::Binary(BinOp::Add, var, step) = &value.kind else {
        return None;
    };
    let counter = |expr: &Expr| matches!(&expr.kind, ExprKind::Var(n) if n == name);
    if dst != name
        || !counter(lhs)
        || !counter(var)
        || !matches!(step.kind, ExprKind::Int(Some(1)))
        || start > i64::MAX as u64
    {
        return None;
    }
    match &rhs.kind {
        ExprKind::Int(Some(end)) if *end <= i64::MAX as u64 => {
            let count = end.saturating_sub(start);
            (count <= 64).then_some(Trips::Exact(count as usize))
        }
        ExprKind::Var(bound) if bound != name => Some(Trips::Dynamic),
        _ => None,
    }
}

impl Policy {
    fn expr(&self, e: &Expr, s: &mut Counts, depth: usize, work: &mut Work) -> R<()> {
        work.spend(e.pos)?;
        if depth > 64 {
            return Err(fail(e.pos, PROFILE, "callback expression nesting limit"));
        }
        match &e.kind {
            ExprKind::Int(_) | ExprKind::Bool(_) | ExprKind::Var(_) => (),
            ExprKind::Unary(_, x) => self.expr(x, s, depth + 1, work)?,
            ExprKind::Binary(
                BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Eq | BinOp::Lt,
                a,
                b,
            ) => {
                self.expr(a, s, depth + 1, work)?;
                self.expr(b, s, depth + 1, work)?;
            }
            ExprKind::Call(name, args) => {
                let i = self
                    .params
                    .iter()
                    .position(|p| p.name == *name)
                    .ok_or_else(|| {
                        fail(e.pos, PROFILE, "only direct callback calls are admitted")
                    })?;
                for arg in args {
                    self.expr(arg, s, depth + 1, work)?
                }
                let p = &self.params[i];
                if let Some(local) = &p.after_init {
                    if s[READY + i].0 == 0 {
                        return Err(fail(
                            e.pos,
                            "E_CALLBACK_ORDER",
                            format!("{name} requires prior initialization of {local}"),
                        ));
                    }
                }
                for j in &p.needs {
                    if s[*j].0 == 0 {
                        return Err(fail(
                            e.pos,
                            "E_CALLBACK_ORDER",
                            format!("{name} requires prior success of {}", self.params[*j].name),
                        ));
                    }
                }
                if p.max != u64::MAX && s[i].1 >= p.max {
                    return Err(fail(
                        e.pos,
                        "E_CALLBACK_MAX",
                        format!("{name} exceeds {} calls", p.max),
                    ));
                }
                if self.group.contains(&i) {
                    if s[LIMIT].1 > 0 {
                        return Err(fail(
                            e.pos,
                            "E_CALLBACK_GROUP",
                            "multiple terminal outcomes",
                        ));
                    }
                    s[LIMIT] = (1, 1);
                }
                s[i].0 += 1;
                s[i].1 = s[i].1.saturating_add(1);
            }
            _ => return Err(fail(e.pos, PROFILE, "unverified callback expression")),
        }
        Ok(())
    }
    fn exit(&self, s: Counts, pos: Pos) -> R<()> {
        for (p, (lo, _)) in self.params.iter().zip(s) {
            if lo < p.min {
                return Err(fail(
                    pos,
                    "E_CALLBACK_MIN",
                    format!("{} needs {} successful calls", p.name, p.min),
                ));
            }
        }
        if !self.group.is_empty() && s[LIMIT].0 != 1 {
            return Err(fail(pos, "E_CALLBACK_GROUP", "missing terminal outcome"));
        }
        Ok(())
    }
    fn block(
        &self,
        body: &[Stmt],
        entry: Counts,
        pos: Pos,
        depth: usize,
        work: &mut Work,
    ) -> R<Option<Counts>> {
        work.spend(pos)?;
        if depth > 48 {
            return Err(fail(pos, PROFILE, "callback nesting limit"));
        }
        if depth == 0 {
            for p in &self.params {
                if let Some(local) = &p.after_init {
                    let mut defs = body
                        .iter()
                        .filter(|stmt| matches!(stmt, Stmt::Bind { name, .. } if name == local));
                    if !matches!(
                        defs.next(),
                        Some(Stmt::Bind {
                            kind: crate::ast::BindKind::Val,
                            ..
                        })
                    ) || defs.next().is_some()
                    {
                        return Err(fail(
                            pos,
                            BAD,
                            format!("expected one outer val named {local}"),
                        ));
                    }
                }
            }
        }
        let mut flow = Some(entry);
        for stmt in body {
            let Some(mut s) = flow else {
                return Err(fail(pos, PROFILE, "unreachable callback statement"));
            };
            flow = match stmt {
                Stmt::Bind { init: e, .. } | Stmt::Expr(e) => {
                    self.expr(e, &mut s, 0, work)?;
                    // A call inside the initializer still sees the old state.
                    if let Stmt::Bind { name, .. } = stmt {
                        if depth == 0 {
                            for (i, p) in self.params.iter().enumerate() {
                                if p.after_init.as_ref() == Some(name) {
                                    s[READY + i] = (1, 1);
                                }
                            }
                        }
                    }
                    Some(s)
                }
                Stmt::Return(e, p) => {
                    if let Some(e) = e {
                        self.expr(e, &mut s, 0, work)?
                    }
                    self.exit(s, *p)?;
                    None
                }
                Stmt::If {
                    arms,
                    otherwise,
                    pos,
                } => {
                    let mut exits = None;
                    for (cond, branch) in arms {
                        self.expr(cond, &mut s, 0, work)?;
                        exits = join(exits, self.block(branch, s, *pos, depth + 1, work)?);
                    }
                    join(
                        exits,
                        match otherwise {
                            Some(other) => self.block(other, s, *pos, depth + 1, work)?,
                            None => Some(s),
                        },
                    )
                }
                Stmt::For {
                    init: Some(init),
                    cond: Some(cond),
                    update: Some(update),
                    body,
                    pos,
                } if !self.params.is_empty() => {
                    let count = trips(init, cond, update).ok_or_else(|| fail(*pos, PROFILE,
                        "expected a unit increment and variable bound or at most 64 literal iterations"))?;
                    match count {
                        Trips::Dynamic => {
                            // The first entry may also be the exit (zero iterations).
                            // Only normal continuations can reach a subsequent call.
                            let mut head = s;
                            if let Some(back) = self.block(body, s, *pos, depth + 1, work)? {
                                for (slot, after) in head.iter_mut().zip(back) {
                                    if after.1 > slot.1 {
                                        slot.1 = u64::MAX;
                                    }
                                }
                                // Re-check the body at the widened head. This detects
                                // a finite budget spent on any repeatable path, even
                                // if the next iteration returns before its update.
                                if head != s {
                                    if let Some(next) =
                                        self.block(body, head, *pos, depth + 1, work)?
                                    {
                                        if join(Some(head), Some(next)) != Some(head) {
                                            return Err(fail(
                                                *pos,
                                                PROFILE,
                                                "loop invariant did not stabilize",
                                            ));
                                        }
                                    }
                                }
                            }
                            Some(head)
                        }
                        Trips::Exact(0) => {
                            // Validate the unreachable syntax without spending permissions
                            // or satisfying any minimum on the actual continuation.
                            let mut shape = Policy {
                                params: self.params.clone(),
                                group: vec![],
                            };
                            for p in &mut shape.params {
                                p.min = 0;
                                p.max = u64::MAX;
                                p.needs.clear();
                                p.after_init = None;
                            }
                            shape.block(body, s, *pos, depth + 1, work)?;
                            Some(s)
                        }
                        Trips::Exact(count) => {
                            let mut next = Some(s);
                            for _ in 0..count {
                                let Some(entry) = next else { break };
                                // Return edges are checked in block and never feed the back edge.
                                next = self.block(body, entry, *pos, depth + 1, work)?;
                            }
                            next
                        }
                    }
                }
                _ => return Err(fail(pos, PROFILE, "unverified callback control flow")),
            };
        }
        Ok(flow)
    }
}

// Validate leaf targets separately. No calls, escaping values, concurrency,
// or callback dispatch from a target are admitted in this profile.
fn parsed(tokens: &[Token], eof: &Token) -> R<crate::ast::Func> {
    let mut src = tokens.to_vec();
    src.push(eof.clone());
    let mut p = crate::parser::Parser::new(src).parse_program()?;
    if p.funcs.len() != 1 {
        return Err(fail(tokens[0].pos, PROFILE, "expected one function"));
    }
    Ok(p.funcs.remove(0))
}
fn validate_leaf(t: &[Token], f: &Func, unary: bool) -> R<()> {
    let p = parsed(&t[f.start..f.end], t.last().unwrap())?;
    if f.routine
        || p.is_generator
        || p.is_suspending
        || !(scalar_fnc(t, f)
            || (!unary && p.params.is_empty() && matches!(p.ret, Type::Void | Type::Int)))
    {
        return Err(fail(
            p.pos,
            "E_CALLBACK_TYPE",
            "expected a synchronous scalar callback",
        ));
    }
    Policy {
        params: vec![],
        group: vec![],
    }
    .block(&p.body, [(0, 0); COUNT_SLOTS], p.pos, 0, &mut Work(100_000))?;
    Ok(())
}
// Local lambdas are visible only in main, after their declaration. Each
// specialization refers to a compiler-owned private leaf. No closure handles
// or runtime capture storage are needed for immutable integer literals.
struct Local {
    end: usize,
    target: String,
    unary: bool,
    code: Vec<Token>,
}

fn locals(
    t: &[Token],
    known: &BTreeMap<String, Func>,
    template: &str,
    arity: usize,
) -> R<BTreeMap<String, Local>> {
    let mut found = BTreeMap::new();
    let Some(main) = known.get("main") else {
        return Ok(found);
    };
    if t[main.body_start].tok != Tok::LBrace || main.args_end != main.args_start + 1 {
        return Ok(found);
    }
    // Leave unrelated local lambdas to ordinary direct-lambda lowering.
    let mut candidates = BTreeSet::new();
    for site in main.body_start + 1..main.body_end {
        if !is(t, site, template) || t[site + 1].tok != Tok::LParen {
            continue;
        }
        let mut c = Cursor { t, i: site + 2 };
        for _ in 0..arity {
            let Ok(name) = c.ident() else { break };
            candidates.insert(name);
            if c.eat(Tok::ColonColon) {
                c.expect(Tok::Ident("ref".into()))?;
            }
            if !c.eat(Tok::Comma) {
                break;
            }
        }
    }
    let mut values = BTreeMap::new();
    let mut loans = BTreeSet::new();
    let mut i = main.body_start + 1;
    while i + 4 < main.body_end {
        // This pass runs before binding validation. Avoid reporting an
        // unknown callback when the capture declaration itself is invalid.
        if t[i].tok == Tok::At && t[i + 2].tok == Tok::Assign {
            if let Tok::Ident(name) = &t[i + 1].tok {
                return Err(fail(
                    t[i].pos,
                    "E_CONST_SIGIL_TYPE",
                    format!("'@{name}' requires an explicit type; use 'int @{name}' for an integer or 'const {name}' for inference"),
                ));
            }
        }
        // Leave object construction and shared loans intact for the ordinary
        // checker. A later callback may consume a scalar argument read from a
        // loan, but may never lift the loan into its synthesized leaf.
        if i + 7 < main.body_end
            && (is(t, i, "let") || is(t, i, "val"))
            && matches!(t[i + 1].tok, Tok::Ident(_))
            && t[i + 2].tok == Tok::Assign
            && is(t, i + 3, "new")
            && matches!(t[i + 4].tok, Tok::Ident(_))
            && t[i + 5].tok == Tok::LParen
            && t[i + 6].tok == Tok::RParen
            && t[i + 7].tok == Tok::Semi
        {
            if let Tok::Ident(owner) = &t[i + 1].tok {
                values.remove(owner);
            }
            i += 8;
            continue;
        }
        if i + 6 < main.body_end
            && is(t, i, "val")
            && t[i + 2].tok == Tok::Assign
            && is(t, i + 3, "borrow")
            && t[i + 4].tok == Tok::Bang
            && matches!(t[i + 5].tok, Tok::Ident(_))
            && t[i + 6].tok == Tok::Semi
        {
            let Tok::Ident(loan) = &t[i + 1].tok else {
                break;
            };
            values.remove(loan);
            loans.insert(loan.clone());
            i += 7;
            continue;
        }
        // Keep declarations in main for the normal binder and type checker.
        // Only snapshot integer literals. Never infer a type for bare @name.
        if i + 5 < main.body_end
            && is(t, i, "int")
            && t[i + 1].tok == Tok::At
            && t[i + 3].tok == Tok::Assign
            && matches!(t[i + 4].tok, Tok::Int(Some(_)))
            && t[i + 5].tok == Tok::Semi
        {
            let Tok::Ident(name) = &t[i + 2].tok else {
                break;
            };
            values.insert(name.clone(), t[i + 4].clone());
            i += 6;
            continue;
        }
        if !is(t, i, "val") && !is(t, i, "const") {
            break;
        }
        let Tok::Ident(name) = &t[i + 1].tok else {
            break;
        };
        if t[i + 2].tok != Tok::Assign {
            break;
        }
        if matches!(t[i + 3].tok, Tok::Int(Some(_))) && t[i + 4].tok == Tok::Semi {
            values.insert(name.clone(), t[i + 3].clone());
            i += 5;
            continue;
        }
        if !is(t, i, "val") || t[i + 3].tok != Tok::Pipe {
            break;
        }
        if !candidates.contains(name) {
            // Skip a simple unrelated expression lambda without consuming a
            // nested scope. Leave its tokens for ordinary lambda lowering.
            let mut end = i + 4;
            while end < main.body_end
                && !matches!(t[end].tok, Tok::Semi | Tok::LBrace | Tok::RBrace)
            {
                end += 1
            }
            if end >= main.body_end || t[end].tok != Tok::Semi {
                break;
            }
            i = end + 1;
            continue;
        }
        let pos = t[i + 1].pos;
        if found.len() >= LIMIT
            || known.contains_key(name)
            || values.contains_key(name)
            || found.contains_key(name)
            || crate::parser::is_reserved(name)
        {
            return Err(fail(
                pos,
                PROFILE,
                "ambiguous local callback or too many callbacks",
            ));
        }
        let mut c = Cursor { t, i: i + 4 };
        let param = if c.eat(Tok::Pipe) {
            None
        } else {
            if is(t, c.i, "int") {
                c.i += 1
            }
            let n = c.ident()?;
            c.expect(Tok::Pipe)?;
            Some(n)
        };
        if c.eat(Tok::Colon) {
            c.expect(Tok::Ident("int".into()))?
        }
        c.expect(Tok::Arrow)?;
        let target = format!("{PREFIX}local_{}", found.len());
        let id = |n: &str| Tok::Ident(n.into());
        let mut header = vec![id("fnc"), id(&target), Tok::LParen];
        if let Some(n) = &param {
            header.extend([id("int"), id(n)])
        }
        header.extend([
            Tok::RParen,
            Tok::Colon,
            id("int"),
            Tok::LBrace,
            id("return"),
        ]);
        let mut code: Vec<_> = header.into_iter().map(|tok| Token { tok, pos }).collect();
        while c.i < main.body_end && t[c.i].tok != Tok::Semi {
            let mut tok = t[c.i].clone();
            match &tok.tok {
                Tok::Ident(n) if Some(n) == param.as_ref() => (),
                Tok::Ident(n) if loans.contains(n) => {
                    return Err(fail(tok.pos, "E_BORROW",
                        "cannot capture a borrowed local in a lifted callback; pass a scalar argument instead"));
                }
                Tok::Ident(n) => {
                    let value = values.get(n).ok_or_else(|| {
                        fail(
                            tok.pos,
                            "E_CALLBACK_CAPTURE",
                            "expected a preceding immutable integer literal capture",
                        )
                    })?;
                    tok.tok = value.tok.clone();
                }
                Tok::Int(Some(_))
                | Tok::Plus
                | Tok::Minus
                | Tok::Star
                | Tok::LParen
                | Tok::RParen => (),
                _ => return Err(fail(tok.pos, PROFILE, "unsupported callback body")),
            }
            code.push(tok);
            c.i += 1;
        }
        c.expect(Tok::Semi)?;
        code.extend([
            Token {
                tok: Tok::Semi,
                pos,
            },
            Token {
                tok: Tok::RBrace,
                pos,
            },
        ]);
        // Validate original lambda grammar as well as the specialized leaf.
        let original = &t[i + 3..c.i - 1];
        let mut expr = original.to_vec();
        expr.push(t.last().unwrap().clone());
        let parsed = crate::parser::Parser::new(expr).parse_expr()?;
        if !matches!(parsed.kind, ExprKind::Lambda { .. }) {
            return Err(fail(pos, PROFILE, "expected a scalar lambda"));
        }
        found.insert(
            name.clone(),
            Local {
                end: c.i,
                target,
                unary: param.is_some(),
                code,
            },
        );
        i = c.i;
    }
    Ok(found)
}

// Resolve only fixed reference declarations at the start of the template.
// The map holds original parameter slots, never new counters. All remaining
// uses must be direct calls, so no reference can escape this activation.
fn alias_prefix(
    t: &[Token],
    f: &Func,
    rest: usize,
    policy: &Policy,
    known: &BTreeMap<String, Func>,
) -> R<(usize, BTreeMap<String, usize>)> {
    let mut aliases = BTreeMap::new();
    let mut i = f.body_start + 1;
    while i + 6 < f.body_end
        && is(t, i, "val")
        && t[i + 2].tok == Tok::Assign
        && t[i + 4].tok == Tok::ColonColon
        && is(t, i + 5, "ref")
        && t[i + 6].tok == Tok::Semi
    {
        let (Tok::Ident(name), Tok::Ident(source)) = (&t[i + 1].tok, &t[i + 3].tok) else {
            break;
        };
        let slot = policy
            .params
            .iter()
            .position(|p| p.name == *source)
            .or_else(|| aliases.get(source).copied())
            .ok_or_else(|| {
                fail(
                    t[i + 3].pos,
                    PROFILE,
                    "expected a callback parameter or earlier alias",
                )
            })?;
        if aliases.len() >= LIMIT
            || name == "_"
            || crate::parser::is_reserved(name)
            || known.contains_key(name)
            || aliases.contains_key(name)
            || policy.params.iter().any(|p| p.name == *name)
            || (rest..f.body_start).any(|k| is(t, k, name))
        {
            return Err(fail(
                t[i + 1].pos,
                PROFILE,
                "ambiguous or excessive callback alias",
            ));
        }
        aliases.insert(name.clone(), slot);
        i += 7;
    }
    Ok((i, aliases))
}

// Straight-line scalar work may trap, but cannot reenter or catch a failed
// call. Every normal return still passes through the same callback slots.
struct TemplateInfo<'a> {
    f: &'a Func,
    start: usize,
    policy: Policy,
    scalar: String,
    rest: usize,
}

// A forwarding helper with arithmetic must survive specialization. Keep
// its original checked operations and positions, removing only the callback
// formals and actuals. Direct tail relays still need no generated function.
struct Adapter {
    name: String,
    code: Vec<Token>,
    call: usize,
}

type Routes<'a> = BTreeMap<usize, Vec<&'a Adapter>>;

fn scalar_op(t: &[Token], at: usize) -> bool {
    matches!(
        t.get(at).map(|x| &x.tok),
        Some(Tok::Plus | Tok::Minus | Tok::Star)
    ) && matches!(t.get(at + 1).map(|x| &x.tok), Some(Tok::Int(Some(n))) if *n <= i64::MAX as u64)
}

fn forward(
    t: &[Token],
    known: &BTreeMap<String, Func>,
    selected: Vec<(&Func, usize, Vec<String>)>,
) -> R<Option<Vec<Token>>> {
    let mut templates = BTreeMap::new();
    for (f, start, group) in selected {
        let (policy, rest) = parse(t, f, group)?;
        let mut c = Cursor { t, i: rest };
        c.expect(Tok::Ident("int".into()))?;
        let scalar = c.ident()?;
        if c.i != f.args_end
            || policy.params.iter().any(|p| !p.unary || p.name == scalar)
            || crate::parser::is_reserved(&scalar)
            || scalar == "_"
            || crate::parser::is_reserved(&f.name)
            || f.name == "_"
            || known.contains_key(&scalar)
            || policy
                .params
                .iter()
                .any(|p| p.name == "_" || known.contains_key(&p.name))
        {
            return Err(fail(
                t[start].pos,
                PROFILE,
                "expected distinct unary callbacks and one int parameter",
            ));
        }
        c.expect(Tok::RParen)?;
        c.expect(Tok::Colon)?;
        c.expect(Tok::Ident("int".into()))?;
        if c.i != f.body_start {
            return Err(fail(c.pos(), PROFILE, "expected synchronous int return"));
        }
        templates.insert(
            f.name.clone(),
            TemplateInfo {
                f,
                start,
                policy,
                scalar,
                rest,
            },
        );
    }
    let mut adapters = BTreeMap::new();
    let mut removed = BTreeMap::new();
    let mut edges = BTreeMap::new();
    for (name, src) in &templates {
        let mut c = Cursor {
            t,
            i: src.f.body_start + 1,
        };
        // Optional "val y = x OP literal;" before the delegated call.
        // If this is the concrete implementation, its ordinary verifier
        // owns the entire body, including any leading local declarations.
        let first = c.i;
        let prepared = if first + 7 < src.f.body_end
            && is(t, first, "val")
            && t[first + 2].tok == Tok::Assign
            && is(t, first + 3, &src.scalar)
            && scalar_op(t, first + 4)
            && t[first + 6].tok == Tok::Semi
        {
            c.i += 1;
            let local = c.ident()?;
            c.i = first + 7;
            Some(local)
        } else {
            None
        };
        if !c.eat(Tok::Ident("return".into())) {
            continue;
        }
        let Ok(target) = c.ident() else { continue };
        let Some(dst) = templates.get(&target) else {
            continue;
        };
        let pos = t[src.start].pos;
        let callee = c.i - 1;
        if let Some(local) = &prepared {
            if local == "_"
                || local == &src.scalar
                || crate::parser::is_reserved(local)
                || known.contains_key(local)
                || src.policy.params.iter().any(|p| p.name == *local)
            {
                return Err(fail(t[first + 1].pos, PROFILE, "invalid forwarding local"));
            }
        }
        c.expect(Tok::LParen)?;
        for p in &src.policy.params {
            c.expect(Tok::Ident(p.name.clone()))?;
            if c.eat(Tok::ColonColon) {
                c.expect(Tok::Ident("ref".into()))?;
            }
            c.expect(Tok::Comma)?;
        }
        let argument = c.i;
        c.expect(Tok::Ident(prepared.as_ref().unwrap_or(&src.scalar).clone()))?;
        c.expect(Tok::RParen)?;
        let suffix = scalar_op(t, c.i);
        if suffix {
            c.i += 2;
        }
        c.expect(Tok::Semi)?;
        if prepared.is_some() || suffix {
            let mut code = t[src.f.start..=src.f.args_start].to_vec();
            code.extend_from_slice(&t[src.rest..callee]);
            let call = code.len();
            code.extend_from_slice(&t[callee..callee + 2]);
            code.extend_from_slice(&t[argument..src.f.end]);
            adapters.insert(
                name.clone(),
                Adapter {
                    name: name.clone(),
                    code,
                    call,
                },
            );
        }
        if c.i != src.f.body_end {
            return Err(fail(
                c.pos(),
                PROFILE,
                "forwarding requires a single delegated return",
            ));
        }
        if src.policy.params.len() != dst.policy.params.len()
            || (!src.policy.group.is_empty()
                && (src.policy.group.len() != dst.policy.group.len()
                    || !src
                        .policy
                        .group
                        .iter()
                        .all(|i| dst.policy.group.contains(i))))
        {
            return Err(fail(
                pos,
                PROFILE,
                "incompatible forwarded callback roles or outcome group",
            ));
        }
        for (outer, inner) in src.policy.params.iter().zip(&dst.policy.params) {
            // Each helper owns its milestone. Delegation occurs only
            // after its checked preparation has completed successfully.
            if outer.after_init.is_some() && outer.after_init != prepared {
                return Err(fail(pos, BAD, "missing forwarding val milestone"));
            }
            if inner.min < outer.min || inner.max > outer.max {
                return Err(fail(
                    pos,
                    BAD,
                    format!(
                        "{target} cannot guarantee the invocation bounds of {}",
                        outer.name
                    ),
                ));
            }
            if !outer.needs.iter().all(|i| inner.needs.contains(i)) {
                return Err(fail(
                    pos,
                    "E_CALLBACK_ORDER",
                    format!(
                        "{target} does not guarantee the order required by {}",
                        outer.name
                    ),
                ));
            }
        }
        edges.insert(name.clone(), target);
        removed.insert(src.start, src.f.end);
    }
    // Every wrapper must reach the same independently verified body.
    let mut root = None;
    for name in templates.keys() {
        let mut node = name;
        let mut seen = BTreeSet::new();
        while let Some(next) = edges.get(node) {
            if !seen.insert(node) {
                return Err(fail(
                    t[templates[node].start].pos,
                    PROFILE,
                    "recursive callback forwarding",
                ));
            }
            node = next;
        }
        if root.replace(node).is_some_and(|r| r != node) {
            return Err(fail(
                t[templates[name].start].pos,
                PROFILE,
                "expected one concrete callback implementation",
            ));
        }
    }
    let root = root.expect("multiple templates");
    let mut routes = Routes::new();
    let mut out = Vec::with_capacity(t.len());
    let mut i = 0;
    while i < t.len() {
        if let Some(end) = removed.get(&i) {
            i = *end;
            continue;
        }
        let mut token = t[i].clone();
        if matches!(&token.tok,Tok::Ident(n) if edges.contains_key(n)) {
            if !known
                .get("main")
                .is_some_and(|m| m.body_start < i && i < m.body_end)
                || !t.get(i + 1).is_some_and(|x| x.tok == Tok::LParen)
                || i > 0 && t[i - 1].tok == Tok::Dot
            {
                return Err(fail(
                    token.pos,
                    PROFILE,
                    "forwarder must be called directly from main",
                ));
            }
            if let Tok::Ident(mut node) = token.tok {
                let mut chain = Vec::new();
                while let Some(next) = edges.get(&node) {
                    if let Some(adapter) = adapters.get(&node) {
                        chain.push(adapter);
                    }
                    node = next.clone();
                }
                if !chain.is_empty() {
                    routes.insert(out.len(), chain);
                }
            }
            token.tok = Tok::Ident(root.clone());
        }
        out.push(token);
        i += 1;
    }
    // Re-index after removal. Exactly one annotated implementation remains.
    let functions = funcs(&out)?;
    lower_routed(&out, &functions, &routes)
}

pub(super) fn lower(t: &[Token], known: &BTreeMap<String, Func>) -> R<Option<Vec<Token>>> {
    lower_routed(t, known, &Routes::new())
}

fn lower_routed(
    t: &[Token],
    known: &BTreeMap<String, Func>,
    routes: &Routes<'_>,
) -> R<Option<Vec<Token>>> {
    // Restrict recognition to parameter headers and an immediately preceding
    // declaration group. In particular, never treat a local @once as metadata.
    let mut selected = Vec::new();
    for f in known.values() {
        let annotated = t[f.args_start + 1..f.args_end]
            .iter()
            .any(|x| x.tok == Tok::At);
        let mut start = if f.start > 0 && is(t, f.start - 1, "define") {
            f.start - 1
        } else {
            f.start
        };
        let mut group = vec![];
        if start >= 6 && t[start - 1].tok == Tok::RParen {
            let mut j = start - 1;
            while j > 0 && (matches!(t[j - 1].tok, Tok::Ident(_) | Tok::Comma)) {
                j -= 1
            }
            if j >= 3
                && t[j - 1].tok == Tok::LParen
                && is(t, j - 2, "exactly_one_of")
                && t[j - 3].tok == Tok::At
            {
                start = j - 3;
                let mut c = Cursor { t, i: j };
                loop {
                    group.push(c.ident()?);
                    if !c.eat(Tok::Comma) {
                        break;
                    }
                }
                c.expect(Tok::RParen)?;
                if group.len() < 2 {
                    return Err(fail(c.pos(), BAD, "expected distinct terminal outcomes"));
                }
            }
        }
        if !annotated && group.is_empty() {
            continue;
        }
        let mut depth = 0usize;
        for x in &t[..start] {
            match x.tok {
                Tok::LBrace => depth += 1,
                Tok::RBrace => {
                    depth = depth
                        .checked_sub(1)
                        .ok_or_else(|| fail(x.pos, PROFILE, "unbalanced template scope"))?
                }
                _ => (),
            }
        }
        if depth != 0
            || selected.len() >= LIMIT
            || f.routine
            || f.name == "main"
            || (start > 0 && t[start - 1].tok != Tok::RBrace)
            || t[f.body_start].tok != Tok::LBrace
        {
            return Err(fail(
                t[start].pos,
                PROFILE,
                "expected one private braced callback function",
            ));
        }
        selected.push((f, start, group));
    }
    if selected.len() > 1 {
        return forward(t, known, selected);
    }
    let Some((f, start, group)) = selected.pop() else {
        return Ok(None);
    };
    let (policy, rest) = parse(t, f, group)?;
    let pos = t[f.start].pos;
    // Drop the callback formals only in this private working copy. Normalize
    // zero-argument bang calls before parsing the declaration with the real AST.
    let mut decl = t[f.start..=f.args_start].to_vec();
    let (body, aliases) = alias_prefix(t, f, rest, &policy, known)?;
    let mut sites = Vec::new();
    let mut j = rest;
    while j < f.end {
        if j == f.body_start + 1 {
            j = body;
        }
        let mut token = t[j].clone();
        let slot = match &token.tok {
            Tok::Ident(name) => aliases
                .get(name)
                .copied()
                .or_else(|| policy.params.iter().position(|p| p.name == *name)),
            _ => None,
        };
        if let Some(i) = slot {
            token.tok = Tok::Ident(policy.params[i].name.clone());
            if j <= f.body_start
                || !matches!(t.get(j + 1).map(|x| &x.tok), Some(Tok::Bang | Tok::LParen))
            {
                return Err(fail(
                    token.pos,
                    PROFILE,
                    "callback must be directly invoked",
                ));
            }
            sites.push((decl.len(), i));
            if t[j + 1].tok == Tok::Bang {
                decl.push(token);
                for tok in [Tok::LParen, Tok::RParen] {
                    decl.push(Token {
                        tok,
                        pos: t[j + 1].pos,
                    })
                }
                j += 2;
                continue;
            }
        }
        decl.push(token);
        j += 1;
    }
    let ast = parsed(&decl, t.last().unwrap())?;
    if let Some(s) = policy.block(&ast.body, [(0, 0); COUNT_SLOTS], pos, 0, &mut Work(100_000))? {
        policy.exit(s, t[f.body_end].pos)?
    }
    let locals = locals(t, known, &f.name, policy.params.len())?;
    let mut used = BTreeSet::new();
    let scalar = rest != f.args_end;
    let mut out = Vec::new();
    let mut variants = BTreeMap::<Vec<String>, String>::new();
    let mut wrappers = BTreeMap::new();
    let mut generated = Vec::new();
    let mut validated = BTreeSet::new();
    let mut i = 0;
    while i < t.len() - 1 {
        if i == start {
            i = f.end;
            continue;
        }
        if is(t, i, "val") {
            if let Some(Token {
                tok: Tok::Ident(n), ..
            }) = t.get(i + 1)
            {
                if let Some(local) = locals.get(n) {
                    if t[i + 1].pos == local.code[0].pos {
                        i = local.end;
                        continue;
                    }
                }
            }
        }
        if !is(t, i, &f.name) {
            if known
                .get("main")
                .is_some_and(|m| i > m.body_start && i < m.body_end)
                && matches!(&t[i].tok,Tok::Ident(n) if locals.contains_key(n))
            {
                return Err(fail(
                    t[i].pos,
                    PROFILE,
                    "local callback cannot escape its argument site",
                ));
            }
            out.push(t[i].clone());
            i += 1;
            continue;
        }
        let mut c = Cursor { t, i: i + 1 };
        c.expect(Tok::LParen)?;
        let mut args = vec![];
        for p in &policy.params {
            if !args.is_empty() {
                c.expect(Tok::Comma)?
            }
            let target = c.ident()?;
            if c.eat(Tok::ColonColon) {
                c.expect(Tok::Ident("ref".into()))?;
            }
            if let Some(local) = locals.get(&target) {
                if i < local.end
                    || i >= known["main"].body_end
                    || (p.unary && !local.unary)
                    || args.contains(&local.target)
                {
                    return Err(fail(
                        t[i].pos,
                        PROFILE,
                        "invalid local callback scope, signature or alias",
                    ));
                }
                used.insert(target);
                args.push(local.target.clone());
                continue;
            }
            let leaf = known
                .get(&target)
                .filter(|x| x.name != f.name && x.name != "main")
                .ok_or_else(|| fail(t[i].pos, "E_CALLBACK_TYPE", "expected a named callback"))?;
            if validated.insert((target.clone(), p.unary)) {
                validate_leaf(t, leaf, p.unary)?
            }
            if args.contains(&target) {
                return Err(fail(
                    t[i].pos,
                    PROFILE,
                    "aliased callback roles need a shared budget",
                ));
            }
            args.push(target);
        }
        if scalar {
            c.expect(Tok::Comma)?
        } else if !t.get(c.i).is_some_and(|x| x.tok == Tok::RParen) {
            return Err(fail(t[i].pos, "E_ARITY", "unexpected argument"));
        }
        let index = variants.len();
        let internal = variants
            .entry(args)
            .or_insert_with(|| format!("{PREFIX}annotated_{index}"));
        let mut destination = internal.clone();
        if let Some(chain) = routes.get(&i) {
            // Build from the implementation out. The callee specialization
            // is part of the key so two distinct targets never share a body.
            for adapter in chain.iter().rev() {
                let key = (adapter.name.clone(), destination.clone());
                let index = wrappers.len();
                if index >= MAX_SPECIALIZATIONS && !wrappers.contains_key(&key) {
                    return Err(fail(t[i].pos, PROFILE, "too many callback adapters"));
                }
                let entry = wrappers.entry(key).or_insert_with(|| {
                    let name = format!("{PREFIX}adapter_{index}");
                    let mut code = adapter.code.clone();
                    code[1].tok = Tok::Ident(name.clone());
                    code[adapter.call].tok = Tok::Ident(destination.clone());
                    generated.extend(code);
                    name
                });
                destination = entry.clone();
            }
        }
        out.push(Token {
            tok: Tok::Ident(destination),
            pos: t[i].pos,
        });
        out.push(t[i + 1].clone());
        i = c.i;
    }
    if used.len() != locals.len() {
        return Err(fail(
            pos,
            PROFILE,
            "local callback must be used only as a direct callback argument",
        ));
    }
    for local in locals.into_values() {
        out.extend(local.code)
    }
    out.extend(generated);
    if variants.is_empty()
        || variants.len() > MAX_SPECIALIZATIONS
        || out.len() + variants.len() * decl.len() + 1 > crate::lexer::MAX_TOKENS
    {
        return Err(fail(
            pos,
            PROFILE,
            "missing or excessive callback specialization",
        ));
    }
    // Outside the specialization, target names must resolve unambiguously to
    // top-level functions. Argument references have already been consumed.
    let targets: BTreeSet<_> = validated.iter().map(|(name, _)| name.as_str()).collect();
    for (i, token) in out.iter().enumerate() {
        if let Tok::Ident(name) = &token.tok {
            if targets.contains(name.as_str())
                && !out.get(i + 1).is_some_and(|x| x.tok == Tok::LParen)
            {
                return Err(fail(
                    token.pos,
                    PROFILE,
                    "shadowed or escaping callback target",
                ));
            }
        }
    }
    for tok in &decl {
        if let Tok::Ident(name) = &tok.tok {
            if targets.contains(name.as_str()) && !policy.params.iter().any(|p| p.name == *name) {
                return Err(fail(
                    tok.pos,
                    PROFILE,
                    "callback target collides with template binding",
                ));
            }
        }
    }
    // Name substitution must not capture a local or redirect the callback.
    for (args, name) in variants {
        let mut copy = decl.clone();
        copy[1].tok = Tok::Ident(name);
        for (at, slot) in &sites {
            copy[*at].tok = Tok::Ident(args[*slot].clone())
        }
        out.extend(copy);
    }
    out.push(t.last().unwrap().clone());
    Ok(Some(out))
}
