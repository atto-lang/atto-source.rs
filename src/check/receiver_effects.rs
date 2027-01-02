//! Which class methods change their own object.
//!
//! atto-spec decisions/2026-12-31-method-receivers-and-field-writes.md, rules
//! 5 and 6: `self` is implicit, so the body decides whether a method changes
//! the object. The result only ever adds an obligation for the caller. It
//! never makes a field writable, and a receiver written `(self)` is a promise
//! that is checked here.

use std::collections::{BTreeMap, BTreeSet};
use super::task_desugar::any_method_expr;
use crate::ast::{Expr, ExprKind, Method, Program, Stmt};
use crate::diag::Diagnostic;

type R<T> = Result<T, Diagnostic>;
/// Class index and method index.
type Node = (usize, usize);

fn is_self(e: &Expr) -> bool {
    matches!(e.kind, ExprKind::SelfRef)
}

fn writes_a_field(method: &Method) -> bool {
    let mut found = false;
    super::task_desugar::visit_stmts(&method.body, &mut |s| {
        found |= matches!(s, Stmt::FieldAssign { target, .. } if is_self(target));
    });
    found
}

/// `self.name(args)` calls, as method slots.
fn self_calls(method: &Method) -> BTreeSet<(String, usize)> {
    let mut out = BTreeSet::new();
    any_method_expr(&method.body, &mut |e| {
        if let ExprKind::MethodCall(base, name, args) = &e.kind {
            if is_self(base) { out.insert((name.clone(), args.len())); }
        }
        false
    });
    out
}

/// Mark every method that changes its object. Runs before inheritance is
/// flattened, so overrides and interface contracts compare resolved receivers.
pub fn resolve(p: &mut Program) -> R<()> {
    infer(p)?;
    for rule in std::mem::take(&mut p.receiver_rules) {
        let Some(method) = p.classes.iter().find(|c| c.name == rule.class)
            .and_then(|c| c.methods.iter().find(|m| m.name == rule.method)) else { continue };
        if method.mutable_receiver == rule.mutable { continue; }
        let (own, required) = (format!("{}.{}", rule.class, rule.method), format!("{}.{}", rule.origin, rule.method));
        return Err(if !rule.interface {
            Diagnostic::new(method.pos, "E_OWNERSHIP", format!(
                "'{own}' changes the object, but it overrides '{required}', which declares a read-only receiver '(self)'"))
        } else {
            Diagnostic::new(method.pos, "E_INTERFACE", interface_mismatch(&own, &required, rule.mutable))
        });
    }
    Ok(())
}

/// Why a class method and the interface method it implements do not agree.
pub(super) fn interface_mismatch(own: &str, required: &str, mutable: bool) -> String {
    if mutable {
        format!("'{required}' may change its object, so '{own}' must be declared with (mut self) too")
    } else {
        format!("'{own}' changes the object, but '{required}' does not say (mut self)")
    }
}

fn infer(p: &mut Program) -> R<()> {
    if !p.classes.iter().any(|c| c.methods.iter().any(writes_a_field)) {
        return Ok(());
    }
    let by_name: BTreeMap<&str, usize> = p.classes.iter().enumerate()
        .map(|(i, c)| (c.name.as_str(), i)).collect();
    let parents: Vec<Vec<usize>> = p.classes.iter().map(|c| c.bases.iter()
        .filter_map(|(base, _)| by_name.get(base.as_str()).copied()).collect()).collect();
    // `related[i]` holds the class itself, its bases and its subclasses: a
    // self call can reach an inherited method or an override.
    let ancestors: Vec<BTreeSet<usize>> = (0..parents.len()).map(|start| {
        let (mut seen, mut todo) = (BTreeSet::new(), vec![start]);
        while let Some(at) = todo.pop() {
            if seen.insert(at) { todo.extend(&parents[at]); }
        }
        seen
    }).collect();
    let related: Vec<BTreeSet<usize>> = (0..parents.len()).map(|c| (0..parents.len())
        .filter(|other| ancestors[c].contains(other) || ancestors[*other].contains(&c)).collect()).collect();

    let mut slots: BTreeMap<(&str, usize), Vec<Node>> = BTreeMap::new();
    // Callee -> methods that must be marked once the callee is.
    let mut dependents: BTreeMap<Node, BTreeSet<Node>> = BTreeMap::new();
    let mut todo: Vec<Node> = Vec::new();
    for (c, class) in p.classes.iter().enumerate() {
        for (m, method) in class.methods.iter().enumerate().filter(|(_, m)| !m.is_static) {
            slots.entry((method.name.as_str(), method.params.len())).or_default().push((c, m));
            if !class.state_container && (method.mutable_receiver || writes_a_field(method)) {
                todo.push((c, m));
            }
        }
    }
    for (c, class) in p.classes.iter().enumerate() {
        for (m, method) in class.methods.iter().enumerate().filter(|(_, m)| !m.is_static) {
            for (name, arity) in self_calls(method) {
                for &target in slots.get(&(name.as_str(), arity)).into_iter().flatten()
                    .filter(|target| related[c].contains(&target.0)) {
                    dependents.entry(target).or_default().insert((c, m));
                }
            }
            // A call through the base class may run this override.
            for &base in slots[&(method.name.as_str(), method.params.len())].iter()
                .filter(|base| base.0 != c && ancestors[c].contains(&base.0)) {
                dependents.entry((c, m)).or_default().insert(base);
            }
        }
    }
    let mut writers = BTreeSet::new();
    while let Some(node) = todo.pop() {
        if writers.insert(node) {
            todo.extend(dependents.get(&node).into_iter().flatten());
        }
    }
    for (c, m) in writers {
        let method = &mut p.classes[c].methods[m];
        if method.readonly_receiver {
            return Err(Diagnostic::new(method.pos, "E_OWNERSHIP", format!(
                "'{}' declares a read-only receiver '(self)', but it or an override changes the object",
                method.name)));
        }
        method.mutable_receiver = true;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn family(base: &str, body: &str) -> R<Program> {
        let source = format!("define class Base as pub let int n = 0; pub hit{base}: int {{ return 1; }} \
            pub outer(): int {{ return self.hit(); }} end \
            define class Child extends Base as pub override hit(): int {{ {body} }} end \
            pub fnc main(): int {{ return 0; }}");
        let mut program = crate::parser::Parser::new(crate::lexer::lex(&source).unwrap()).parse_program().unwrap();
        resolve(&mut program).map(|()| program)
    }

    fn receivers(program: &Program) -> Vec<bool> {
        program.classes.iter().flat_map(|c| &c.methods).map(|m| m.mutable_receiver).collect()
    }

    // The compiler does not lower a base class that has fields and methods
    // yet, so these rules are checked on the parsed program.
    #[test]
    fn an_override_that_writes_counts_for_the_base_method_and_its_callers() {
        assert_eq!(receivers(&family("()", "self.n = 2; return self.n;").unwrap()), [true, true, true]);
        assert_eq!(receivers(&family("()", "return 2;").unwrap()), [false, false, false]);
    }

    #[test]
    fn an_override_of_a_readonly_method_may_not_write() {
        assert_eq!(family("(self)()", "self.n = 2; return self.n;").unwrap_err().code, "E_OWNERSHIP");
        assert!(family("(self)()", "return 2;").is_ok());
    }
}
