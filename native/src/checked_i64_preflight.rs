//! Opt-in preflight for statically known signed-i64 overflow.
//! Unknown inputs and calls retain runtime overflow checks. Never used by
//! default, unsigned, or i32 compilation profiles.
use crate::{frontend::Expr, mir::Module};
use std::collections::HashMap;

fn overflow(op: &str) -> String {
    format!("checked_overflow: statically proven signed i64 {op} overflow")
}

fn value<'a>(expr: &'a Expr, names: &HashMap<&'a str, Option<i64>>) -> Result<Option<i64>, String> {
    match expr {
        Expr::Integer(n) => Ok(Some(*n)),
        Expr::Name(name) => names.get(name.as_str()).copied().ok_or_else(|| {
            format!("unknown_name: missing validated scalar {name}")
        }),
        Expr::Call { args, .. } => {
            // Calls are opaque, but eager arguments cannot be skipped.
            for arg in args {
                value(arg, names)?;
            }
            Ok(None)
        }
        Expr::Negate(x) => match value(x, names)? {
            Some(x) => x.checked_neg().map(Some).ok_or_else(|| overflow("negation")),
            None => Ok(None),
        },
        Expr::Add(a, b) => binary(a, b, names, i64::checked_add, "addition"),
        Expr::Subtract(a, b) => binary(a, b, names, i64::checked_sub, "subtraction"),
        Expr::Multiply(a, b) => binary(a, b, names, i64::checked_mul, "multiplication"),
    }
}

fn binary<'a>(
    a: &'a Expr,
    b: &'a Expr,
    names: &HashMap<&'a str, Option<i64>>,
    op: fn(i64, i64) -> Option<i64>,
    label: &str,
) -> Result<Option<i64>, String> {
    let left = value(a, names)?;
    let right = value(b, names)?;
    match (left, right) {
        (Some(x), Some(y)) => op(x, y).map(Some).ok_or_else(|| overflow(label)),
        _ => Ok(None),
    }
}

pub(crate) fn admit(module: &Module) -> Result<(), String> {
    for function in &module.functions {
        let mut names: HashMap<&str, Option<i64>> =
            function.params.iter().map(|name| (name.as_str(), None)).collect();
        for (name, expr) in &function.locals {
            let known = value(expr, &names)?;
            names.insert(name.as_str(), known);
        }
        value(&function.return_value, &names)?;
    }
    Ok(())
}
