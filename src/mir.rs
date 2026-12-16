//! Validated scalar MIR. This is intentionally an Oreslang IR, not Cranelift IR.
use crate::{
    frontend::{ExportDecl, Expr, Program},
    ref_layout::ManagedRefLayout,
};
use std::collections::HashMap;
use std::fmt;

#[derive(Clone, Debug)]
pub struct Module {
    pub functions: Vec<Function>,
    /// Qualified source export manifest. Kept even for package-only
    /// names that must never be marked as public native object symbols.
    pub exports: Vec<ExportDecl>,
    pub managed_refs: ManagedRefLayout,
}
#[derive(Clone, Debug)]
pub struct Function {
    pub symbol: String,
    pub exported: bool,
    pub params: Vec<String>,
    pub locals: Vec<(String, Expr)>,
    pub return_value: Expr,
}
#[derive(Debug, Clone)]
pub struct SemanticError {
    pub class: &'static str,
    pub message: String,
}
impl fmt::Display for SemanticError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.class, self.message)
    }
}
impl std::error::Error for SemanticError {}
fn failure(class: &'static str, message: impl Into<String>) -> SemanticError {
    SemanticError {
        class,
        message: message.into(),
    }
}
// A value is known only when every executed input to the expression is a
// statically known i64. This is a sound, intentionally incomplete admission
// check, NOT a substitute for checked runtime code generation.
fn validate_expr(
    expr: &Expr,
    variables: &HashMap<String, Option<i64>>,
    signatures: &HashMap<String, usize>,
) -> Result<Option<i64>, SemanticError> {
    match expr {
        Expr::Integer(value) => Ok(Some(*value)),
        Expr::Name(name) => variables.get(name).copied().ok_or_else(|| {
            failure("unknown_name", format!("undeclared scalar '{name}'"))
        }),
        Expr::Call { name, args } => {
            let Some(expected) = signatures.get(name) else {
                return Err(failure(
                    "unknown_name",
                    format!("unknown function '{name}'"),
                ));
            };
            if args.len() != *expected {
                return Err(failure(
                    "call_arity",
                    format!(
                        "{name}: expected {expected} parameters, received {}",
                        args.len()
                    ),
                ));
            }
            // Evaluate/validate ALL arguments even if the callee would ignore
            // them. Never treat a call as a compile-time pure constant.
            for arg in args {
                validate_expr(arg, variables, signatures)?;
            }
            Ok(None)
        }
        Expr::Add(a, b) => {
            checked_binary(a, b, variables, signatures, "addition", i64::checked_add)
        }
        Expr::Subtract(a, b) => {
            checked_binary(a, b, variables, signatures, "subtraction", i64::checked_sub)
        }
        Expr::Multiply(a, b) => {
            checked_binary(a, b, variables, signatures, "multiplication", i64::checked_mul)
        }
        Expr::Negate(expr) => match validate_expr(expr, variables, signatures)? {
            Some(value) => value.checked_neg().map(Some).ok_or_else(|| {
                failure("checked_overflow", "statically proven signed i64 negation overflow")
            }),
            None => Ok(None),
        },
    }
}

fn checked_binary(
    a: &Expr,
    b: &Expr,
    variables: &HashMap<String, Option<i64>>,
    signatures: &HashMap<String, usize>,
    operator: &'static str,
    operation: fn(i64, i64) -> Option<i64>,
) -> Result<Option<i64>, SemanticError> {
    // Validate each subtree BEFORE discarding a dynamic result: a nested
    // provable overflow is never made safe by a later multiplication by zero.
    let lhs = validate_expr(a, variables, signatures)?;
    let rhs = validate_expr(b, variables, signatures)?;
    match (lhs, rhs) {
        (Some(lhs), Some(rhs)) => operation(lhs, rhs).map(Some).ok_or_else(|| {
            failure(
                "checked_overflow",
                format!("statically proven signed i64 {operator} overflow"),
            )
        }),
        _ => Ok(None),
    }
}
// Reserve canonical future collection, Option and intrinsic loan identities.
// This scalar-only compiler must not emit a native object containing a user
// function that impersonates a compiler-owned generic type constructor.
// No collection/borrow semantics are implemented by this guard.
const RESERVED_COLLECTION_NAMES: [&str; 13] = [
    "Option", "Result", "Array", "FixedArray", "Vector", "List",
    "FixedList", "Slice", "Tuple", "Map", "Set", "ReadLoan", "WriteLoan",
];

pub fn lower(program: Program) -> Result<Module, SemanticError> {
    lower_with_ref_layout(program, ManagedRefLayout::default())
}

pub fn lower_with_ref_layout(
    program: Program,
    managed_refs: ManagedRefLayout,
) -> Result<Module, SemanticError> {
    let mut signatures = HashMap::new();
    for function in &program.functions {
        if RESERVED_COLLECTION_NAMES.contains(&function.name.as_str()) {
            return Err(failure("reserved_collection_name",
                format!("'{}' is reserved for a canonical collection, Option or intrinsic loan type", function.name)));
        }
        if signatures
            .insert(function.name.clone(), function.params.len())
            .is_some()
        {
            return Err(failure(
                "duplicate_declaration",
                format!("duplicate function '{}'", function.name),
            ));
        }
    }
    let mut functions = Vec::with_capacity(program.functions.len());
    for function in program.functions {
        let mut vars: HashMap<String, Option<i64>> = HashMap::new();
        for param in &function.params {
            if vars.insert(param.clone(), None).is_some() {
                return Err(failure(
                    "duplicate_declaration",
                    format!("duplicate parameter '{param}'"),
                ));
            }
        }
        let mut locals = Vec::new();
        for local in function.locals {
            let constant = validate_expr(&local.value, &vars, &signatures)?;
            if vars.insert(local.name.clone(), constant).is_some() {
                return Err(failure(
                    "duplicate_declaration",
                    format!("duplicate local '{}'", local.name),
                ));
            }
            locals.push((local.name, local.value));
        }
        validate_expr(&function.expression, &vars, &signatures)?;
        functions.push(Function {
            symbol: function.name,
            exported: function.exported,
            params: function.params,
            locals,
            return_value: function.expression,
        });
    }
    Ok(Module {
        functions,
        exports: program.exports,
        managed_refs,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    fn check(source: &str) -> Result<Module, SemanticError> {
        lower(crate::frontend::parse(source).unwrap())
    }
    #[test]
    fn checked_constant_rebinding_forwardport_preserves_admission() {
        for source in [
            "fnc f(): int { return 9223372036854775807 + 1; }",
            "fnc f(): int { const a: int = 9223372036854775807; return a + 1; }",
            "fnc f(): int { return (-9223372036854775807 - 1) - 1; }",
            "fnc f(): int { return 9223372036854775807 * 2; }",
            "fnc f(): int { return -(-9223372036854775807 - 1); }",
            "fnc f(): int { const a: int = 9223372036854775807 + 1; return 0; }",
            "fnc f(int x): int { return x * (9223372036854775807 + 1); }",
            "fnc ignore(int x): int { return 0; } fnc f(): int { return ignore(9223372036854775807 + 1); }",
        ] {
            assert_eq!(check(source).unwrap_err().class, "checked_overflow", "{source}");
        }
        check("fnc f(int x): int { return x + 1; }").unwrap();
        check("fnc f(): int { return 9223372036854775807 - 1; }").unwrap();
    }

    // Independent wide-integer oracle, directly exercising the real MIR
    // validator without depending on literal spelling or parser normalization.
    #[test]
    fn checked_i64_wide_oracle_and_unknown_operand_order() {
        let values = [
            i64::MIN, i64::MIN + 1, -(1_i64 << 62), -3037000500,
            -3037000499, -2, -1, 0, 1, 2, 3037000499, 3037000500,
            1_i64 << 62, i64::MAX - 1, i64::MAX,
        ];
        let signatures = HashMap::from([("callee".to_owned(), 1_usize)]);
        let mut vars = HashMap::from([("dynamic".to_owned(), None)]);
        fn oracle(result: i128) -> Result<Option<i64>, &'static str> {
            i64::try_from(result).map(Some).map_err(|_| "checked_overflow")
        }
        for a in values {
            vars.insert("a".to_owned(), Some(a));
            let negate = Expr::Negate(Box::new(Expr::Name("a".into())));
            assert_eq!(
                validate_expr(&negate, &vars, &signatures).map_err(|e| e.class),
                oracle(-i128::from(a))
            );
            for b in values {
                vars.insert("b".to_owned(), Some(b));
                let x = i128::from(a);
                let y = i128::from(b);
                let pair = || (Box::new(Expr::Name("a".into())), Box::new(Expr::Name("b".into())));
                let (l, r) = pair();
                let add = Expr::Add(l, r);
                let (l, r) = pair();
                let sub = Expr::Subtract(l, r);
                let (l, r) = pair();
                let mul = Expr::Multiply(l, r);
                for (expr, wide) in [(add, x + y), (sub, x - y), (mul, x * y)] {
                    let expected = oracle(wide);
                    assert_eq!(validate_expr(&expr, &vars, &signatures).map_err(|e| e.class), expected);
                    // A dynamic operand or opaque call cannot hide a known
                    // overflow in an eagerly evaluated nested operand.
                    let left = Expr::Multiply(Box::new(Expr::Name("dynamic".into())), Box::new(expr.clone()));
                    let right = Expr::Multiply(Box::new(expr.clone()), Box::new(Expr::Name("dynamic".into())));
                    let call = Expr::Call { name: "callee".into(), args: vec![expr] };
                    for wrapped in [left, right, call] {
                        assert_eq!(
                            validate_expr(&wrapped, &vars, &signatures).map_err(|e| e.class),
                            expected.map(|_| None)
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn checked_forwardport_retains_current_export_and_reserved_names() {
        let source = "export pub[pkg] fnc helper; fnc helper(): int { return 42; }";
        let program = crate::frontend::parse(source).unwrap();
        let expected = program.exports.clone();
        assert_eq!(expected.len(), 1);
        let module = lower(program).unwrap();
        assert_eq!(module.exports, expected);
        assert!(!module.functions[0].exported);
        for name in RESERVED_COLLECTION_NAMES {
            let mut p = crate::frontend::parse("fnc helper(): int { return 42; }").unwrap();
            p.functions[0].name = name.to_owned();
            assert_eq!(lower(p).unwrap_err().class, "reserved_collection_name");
        }
    }

    #[test]
    fn managed_reference_layout_is_preserved_in_mir() {
        let program = crate::frontend::parse("pub fnc main(): int { return 42; }").unwrap();
        let module =
            lower_with_ref_layout(program, ManagedRefLayout::native()).expect("valid scalar MIR");
        assert_eq!(module.managed_refs, ManagedRefLayout::native());
    }

    #[test]
    fn duplicate_function_rejected() {
        assert_eq!(
            check("fnc f(): int { return 1; } fnc f(): int { return 2; }")
                .unwrap_err()
                .class,
            "duplicate_declaration"
        );
    }
    #[test]
    fn forward_call_admitted() {
        check("pub fnc main(): int { return times(7,6); } fnc times(int a,int b): int { return a*b; }").unwrap();
    }
    #[test]
    fn unknown_name_rejected() {
        assert_eq!(
            check("pub fnc main(): int { return neverDeclared; }")
                .unwrap_err()
                .class,
            "unknown_name"
        );
    }
    #[test]
    fn call_arity_rejected() {
        assert_eq!(
            check(
                "fnc add(int a,int b): int { return a+b; } pub fnc main(): int { return add(1); }"
            )
            .unwrap_err()
            .class,
            "call_arity"
        );
    }
    #[test]
    fn shadowed_local_rejected() {
        assert_eq!(
            check("fnc f(int a): int { const a: int = 3; return a; }")
                .unwrap_err()
                .class,
            "duplicate_declaration"
        );
    }
    #[test]
    fn local_binding_order_enforced() {
        assert_eq!(
            check("fnc f(): int { const a: int = b; return a; }")
                .unwrap_err()
                .class,
            "unknown_name"
        );
    }
}
