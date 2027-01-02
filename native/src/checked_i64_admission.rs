//! Bounded static signed-i64 admission. Unknown values remain runtime checked.
//! The caller first performs the existing bounded MIR/effect traversal.
//! Every eager initializer and argument is visited, including unused values.
//! Never use this analysis to remove or reorder operations.
use crate::{frontend::Expr, mir::Module};
use std::collections::HashMap;

const MAX_DEPTH: usize = 128;
const MAX_NODES: usize = 100_000;

fn checked(value: Option<i64>) -> Result<Option<i64>, String> {
    value
        .map(Some)
        .ok_or_else(|| "checked_overflow: statically proven signed i64 overflow".into())
}

fn not_run(arm: Result<Option<i64>, String>) -> Result<Option<i64>, String> {
    match arm {
        Err(error) if error.starts_with("checked_overflow:") => Ok(None),
        other => other,
    }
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
        Expr::Bool(v) => Ok(Some(i64::from(*v))),
        Expr::Equals(a, b) => {
            let left = eval(a, env, depth + 1, fuel)?;
            let right = eval(b, env, depth + 1, fuel)?;
            Ok(left.zip(right).map(|(x, y)| i64::from(x == y)))
        }
        Expr::Conditional {
            condition,
            when_true,
            when_false,
        } => {
            let test = eval(condition, env, depth + 1, fuel)?;
            let yes = eval(when_true, env, depth + 1, fuel);
            let no = eval(when_false, env, depth + 1, fuel);
            // Only the selected arm runs. An overflow in the other arm, or in
            // either arm of an unknown condition, is not a definite overflow.
            match test {
                Some(0) => not_run(yes).and(no),
                Some(_) => not_run(no).and(yes),
                None => {
                    let (yes, no) = (not_run(yes)?, not_run(no)?);
                    Ok(yes.filter(|_| yes == no))
                }
            }
        }
        Expr::Name(name) => env
            .get(name.as_str())
            .copied()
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

#[cfg(test)]
mod regression {
    use super::*;

    fn evaluate(expr: &Expr) -> Result<Option<i64>, String> {
        let env = HashMap::from([("unknown", None), ("known", Some(i64::MAX))]);
        let mut fuel = MAX_NODES;
        eval(expr, &env, 0, &mut fuel)
    }

    #[test]
    fn only_an_overflow_that_must_run_is_rejected() {
        let overflow = || {
            Box::new(Expr::Add(
                Box::new(Expr::Integer(i64::MAX)),
                Box::new(Expr::Integer(1)),
            ))
        };
        let pick = |condition: Expr, when_true: Box<Expr>, when_false: Box<Expr>| {
            evaluate(&Expr::Conditional {
                condition: Box::new(condition),
                when_true,
                when_false,
            })
        };
        let seven = || Box::new(Expr::Integer(7));
        let is_zero = || {
            Expr::Equals(
                Box::new(Expr::Name("unknown".into())),
                Box::new(Expr::Integer(0)),
            )
        };
        assert_eq!(pick(Expr::Bool(true), seven(), overflow()), Ok(Some(7)));
        assert_eq!(pick(Expr::Bool(false), overflow(), seven()), Ok(Some(7)));
        assert!(pick(Expr::Bool(true), overflow(), seven()).is_err());
        assert!(pick(Expr::Bool(false), seven(), overflow()).is_err());
        assert_eq!(pick(is_zero(), overflow(), seven()), Ok(None));
        assert_eq!(pick(is_zero(), seven(), seven()), Ok(Some(7)));
        assert_eq!(
            pick(is_zero(), seven(), Box::new(Expr::Integer(8))),
            Ok(None)
        );
        let missing = Box::new(Expr::Name("missing".into()));
        assert!(pick(Expr::Bool(true), seven(), missing).is_err());
    }

    #[test]
    fn arithmetic_boundaries_match_widened_mathematical_oracle() {
        let values = [
            i64::MIN,
            i64::MIN + 1,
            -3037000500,
            -2,
            -1,
            0,
            1,
            2,
            3037000500,
            i64::MAX - 1,
            i64::MAX,
        ];
        for a in values {
            let e = Expr::Negate(Box::new(Expr::Integer(a)));
            let expected = i64::try_from(-i128::from(a));
            match expected {
                Ok(v) => assert_eq!(evaluate(&e).unwrap(), Some(v)),
                Err(_) => assert!(evaluate(&e).unwrap_err().starts_with("checked_overflow:")),
            }
            for b in values {
                let x = Box::new(Expr::Integer(a));
                let y = Box::new(Expr::Integer(b));
                for (e, wide) in [
                    (
                        Expr::Add(x.clone(), y.clone()),
                        i128::from(a) + i128::from(b),
                    ),
                    (
                        Expr::Subtract(x.clone(), y.clone()),
                        i128::from(a) - i128::from(b),
                    ),
                    (
                        Expr::Multiply(x.clone(), y.clone()),
                        i128::from(a) * i128::from(b),
                    ),
                ] {
                    match i64::try_from(wide) {
                        Ok(v) => assert_eq!(evaluate(&e).unwrap(), Some(v), "{e:?}"),
                        Err(_) => assert!(
                            evaluate(&e).unwrap_err().starts_with("checked_overflow:"),
                            "{e:?}"
                        ),
                    }
                }
            }
        }
    }

    #[test]
    fn unknown_or_unused_result_never_hides_eager_overflow() {
        let overflow = Expr::Add(
            Box::new(Expr::Name("known".into())),
            Box::new(Expr::Integer(1)),
        );
        let unknown = Expr::Name("unknown".into());
        let zero = Expr::Integer(0);
        for e in [
            Expr::Multiply(Box::new(unknown.clone()), Box::new(overflow.clone())),
            Expr::Multiply(Box::new(overflow.clone()), Box::new(unknown.clone())),
            Expr::Multiply(Box::new(zero.clone()), Box::new(overflow.clone())),
            Expr::Multiply(Box::new(overflow.clone()), Box::new(zero)),
            Expr::Call {
                name: "opaque".into(),
                args: vec![unknown.clone(), overflow.clone()],
            },
            Expr::Call {
                name: "opaque".into(),
                args: vec![overflow, unknown.clone()],
            },
        ] {
            assert!(
                evaluate(&e).unwrap_err().starts_with("checked_overflow:"),
                "{e:?}"
            );
        }
        assert_eq!(
            evaluate(&Expr::Add(
                Box::new(unknown.clone()),
                Box::new(Expr::Integer(1))
            ))
            .unwrap(),
            None
        );
        assert_eq!(
            evaluate(&Expr::Call {
                name: "opaque".into(),
                args: vec![Expr::Integer(42)]
            })
            .unwrap(),
            None
        );
    }

    #[test]
    fn admission_budget_is_fail_closed() {
        let env = HashMap::new();
        let mut empty = 0;
        assert!(eval(&Expr::Integer(0), &env, 0, &mut empty)
            .unwrap_err()
            .starts_with("checked_i64_budget:"));
        let mut fuel = 1;
        assert_eq!(
            eval(&Expr::Integer(0), &env, MAX_DEPTH, &mut fuel).unwrap(),
            Some(0)
        );
        assert_eq!(fuel, 0);
        let mut fuel = 1;
        assert!(eval(&Expr::Integer(0), &env, MAX_DEPTH + 1, &mut fuel)
            .unwrap_err()
            .starts_with("checked_i64_budget:"));
    }
}
