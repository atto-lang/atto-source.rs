//! Bounded static signed-i64 admission. Unknown values remain runtime checked.
//! The caller first performs the existing bounded MIR/effect traversal.
//! Every eager initializer and argument is visited, including unused values.
//! Never use this analysis to remove or reorder operations.
use crate::{frontend::Expr, mir::Module};
use std::collections::HashMap;

const MAX_DEPTH: usize = 128;
const MAX_NODES: usize = 100_000;

fn checked(value: Option<i64>) -> Result<Option<i64>, String> {
    value.map(Some).ok_or_else(|| "checked_overflow: statically proven signed i64 overflow".into())
}

fn eval(
    expr: &Expr,
    env: &HashMap<&str, Option<i64>>,
    depth: usize,
    fuel: &mut usize,
) -> Result<Option<i64>, String> {
    if depth > MAX_DEPTH || *fuel == 0 {
        return Err("checked_i64_budget: static admission budget exceeded".into());
    }
    *fuel -= 1;
    match expr {
        Expr::Integer(v) => Ok(Some(*v)),
        Expr::Name(name) => env.get(name.as_str()).copied()
            .ok_or_else(|| "checked_i64_invalid: unresolved MIR name".into()),
        Expr::Call { args, .. } => {
            for arg in args {
                eval(arg, env, depth + 1, fuel)?;
            }
            // Do not assume purity or propagate constants across calls.
            Ok(None)
        }
        Expr::Negate(a) => match eval(a, env, depth + 1, fuel)? {
            Some(v) => checked(v.checked_neg()),
            None => Ok(None),
        },
        Expr::Add(a, b) | Expr::Subtract(a, b) | Expr::Multiply(a, b) => {
            let left = eval(a, env, depth + 1, fuel)?;
            let right = eval(b, env, depth + 1, fuel)?;
            match (left, right) {
                (Some(x), Some(y)) => checked(match expr {
                    Expr::Add(..) => x.checked_add(y),
                    Expr::Subtract(..) => x.checked_sub(y),
                    Expr::Multiply(..) => x.checked_mul(y),
                    _ => unreachable!(),
                }),
                _ => Ok(None),
            }
        }
    }
}

pub(crate) fn admit(module: &Module) -> Result<(), String> {
    let mut fuel = MAX_NODES;
    for function in &module.functions {
        let mut env = HashMap::new();
        for param in &function.params {
            if env.insert(param.as_str(), None).is_some() {
                return Err("checked_i64_invalid: duplicate MIR parameter".into());
            }
        }
        for (name, expr) in &function.locals {
            let value = eval(expr, &env, 0, &mut fuel)?;
            if env.insert(name.as_str(), value).is_some() {
                return Err("checked_i64_invalid: duplicate MIR local".into());
            }
        }
        eval(&function.return_value, &env, 0, &mut fuel)?;
    }
    Ok(())
}
