//! Checked scalar HIR -> acyclic CFG safety-contract adapter.
//! Only the admitted scalar subset is complete. Unsupported calls must never
//! quietly become no-op effects. The frontend cannot yet emit actor/Task MIR.
use crate::{frontend::Expr, mir::Module};
use serde_json::{json, Value};

const MAX_FLOW_OPERATIONS: usize = 100_000;
const MAX_FLOW_OUTPUT_BYTES: usize = 1_048_576;

fn charge(used: &mut usize, cost: usize) -> Result<(), String> {
    let next = used
        .checked_add(cost)
        .ok_or("scalar flow operation budget exceeded")?;
    if next > MAX_FLOW_OPERATIONS {
        return Err("scalar flow operation budget exceeded".into());
    }
    *used = next;
    Ok(())
}

// Preserve the v1 event ordering and its separate read/compute charges.
fn emit_expr(root: &Expr, events: &mut Vec<Value>, used: &mut usize) -> Result<(), String> {
    let mut pending = vec![(root, false)];
    while let Some((expr, emit)) = pending.pop() {
        if emit {
            charge(used, 1)?;
            events.push(json!({"kind":"compute","units":1}));
            continue;
        }
        match expr {
            Expr::Integer(_) => {
                charge(used, 1)?;
                events.push(json!({"kind":"compute","units":1}));
            }
            Expr::Name(name) => {
                charge(used, 2)?;
                events.push(json!({"kind":"read","place":name}));
                events.push(json!({"kind":"compute","units":1}));
            }
            Expr::Negate(value) => {
                pending.push((expr, true));
                pending.push((value, false));
            }
            Expr::Add(a, b) | Expr::Subtract(a, b) | Expr::Multiply(a, b) => {
                pending.push((expr, true));
                pending.push((b, false));
                pending.push((a, false));
            }
            Expr::Bool(_) | Expr::Equals(_, _) | Expr::Conditional { .. } => {
                return Err("scalar-flow linear envelope cannot model conditional branches".into());
            }
            Expr::Call { name, .. } => {
                return Err(format!(
                    "unsupported CFG interprocedural effect summary: {name}"
                ));
            }
        }
    }
    Ok(())
}

/// Emit the analyzer's CFG-envelope v1, with a caller-specified budget in
/// abstract operations (NOT real time, nanoseconds, scheduler ticks or WCET).
///
/// This producer deliberately refuses calls and all expressions outside the
/// currently statically checked scalar AST. It does not infer actor safety from
/// Cranelift code or attest that future syntax is modeled.
pub fn export_scalar_flow(module: &Module, max_uninterrupted_units: u64) -> Result<Value, String> {
    crate::cfg::validate(module)?;
    let mut used = 0usize;
    let mut functions = Vec::with_capacity(module.functions.len());
    for function in &module.functions {
        let mut ops = Vec::new();
        for param in &function.params {
            charge(&mut used, 1)?;
            ops.push(json!({"kind":"declare","place":param,"domain":"local"}));
        }
        for (name, value) in &function.locals {
            emit_expr(value, &mut ops, &mut used)?;
            charge(&mut used, 1)?;
            ops.push(json!({"kind":"declare","place":name,"domain":"local"}));
        }
        emit_expr(&function.return_value, &mut ops, &mut used)?;
        functions.push(json!({
            "name":function.symbol,
            "entry":"entry",
            "max_uninterrupted_units":max_uninterrupted_units,
            "blocks":[{
                "id":"entry","ops":ops,
                "terminator":{"kind":"return"}
            }]
        }));
    }
    let manifest = json!({"schema_version":1,"effects_complete":true,"functions":functions});
    if serde_json::to_vec(&manifest)
        .map_err(|e| e.to_string())?
        .len()
        > MAX_FLOW_OUTPUT_BYTES
    {
        return Err("scalar flow manifest exceeds analyzer input size budget".into());
    }
    Ok(manifest)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn lower(source: &str) -> Module {
        crate::mir::lower(crate::frontend::parse(source).unwrap()).unwrap()
    }
    #[test]
    fn tracks_local_ownership_and_reads() {
        let module = lower("fnc f(int x): int { const local: int = x+1; return local*2; }");
        let result = export_scalar_flow(&module, 6).unwrap();
        let operations = result["functions"][0]["blocks"][0]["ops"]
            .as_array()
            .unwrap();
        assert_eq!(
            operations[0],
            json!({"kind":"declare","place":"x","domain":"local"})
        );
        assert!(operations
            .iter()
            .any(|op| op == &json!({"kind":"read","place":"local"})));
        assert_eq!(
            operations
                .iter()
                .filter(|op| op["kind"] == "compute")
                .count(),
            6
        );
        assert_eq!(result["effects_complete"], true);
    }
    #[test]
    fn refuses_calls_until_interprocedural_summaries_exist() {
        let module = lower(
            "pub fnc main(): int { return add(40,2); } fnc add(int a,int b): int { return a+b; }",
        );
        assert!(export_scalar_flow(&module, 50).unwrap_err().contains("add"));
    }
    #[test]
    fn rejects_unvalidated_public_mir() {
        let mut module = lower("fnc f(int a): int { return a; }");
        module.functions[0].return_value = Expr::Name("ghost".into());
        assert!(export_scalar_flow(&module, 10)
            .unwrap_err()
            .contains("undeclared"));
        module.functions[0].return_value = Expr::Name("a".into());
        module.functions[0].params.push("a".into());
        assert!(export_scalar_flow(&module, 10).is_err());
        module.functions.clear();
        assert!(export_scalar_flow(&module, 10).is_err());
    }
    #[test]
    fn left_to_right_reads_and_compute_order_are_preserved() {
        let module = lower("fnc f(int a, int b): int { return a - b; }");
        let v = export_scalar_flow(&module, 10).unwrap();
        let ops = v["functions"][0]["blocks"][0]["ops"].as_array().unwrap();
        assert_eq!(
            &ops[2..],
            &[
                json!({"kind":"read","place":"a"}),
                json!({"kind":"compute","units":1}),
                json!({"kind":"read","place":"b"}),
                json!({"kind":"compute","units":1}),
                json!({"kind":"compute","units":1}),
            ]
        );
    }
    #[test]
    fn deep_scalar_expression_is_iterative_and_bounded() {
        let mut module = lower("fnc f(): int { return 1; }");
        for _ in 0..4095 {
            let old = std::mem::replace(&mut module.functions[0].return_value, Expr::Integer(0));
            module.functions[0].return_value = Expr::Negate(Box::new(old));
        }
        let v = export_scalar_flow(&module, 4096).unwrap();
        assert_eq!(
            v["functions"][0]["blocks"][0]["ops"]
                .as_array()
                .unwrap()
                .len(),
            4096
        );
        let old = std::mem::replace(&mut module.functions[0].return_value, Expr::Integer(0));
        module.functions[0].return_value = Expr::Negate(Box::new(old));
        assert!(export_scalar_flow(&module, 4097)
            .unwrap_err()
            .contains("node budget"));
        // Destroy the deep input iteratively, too; its ownership is caller-side.
        let mut expr = std::mem::replace(&mut module.functions[0].return_value, Expr::Integer(0));
        while let Expr::Negate(inner) = expr {
            expr = *inner;
        }
    }
    #[test]
    fn operation_charge_is_atomic_on_denial() {
        let mut used = MAX_FLOW_OPERATIONS - 1;
        assert!(charge(&mut used, 2).is_err());
        assert_eq!(used, MAX_FLOW_OPERATIONS - 1);
        charge(&mut used, 1).unwrap();
        assert!(charge(&mut used, 1).is_err());
        assert_eq!(used, MAX_FLOW_OPERATIONS);
        let mut impossible = usize::MAX;
        assert!(charge(&mut impossible, 1).is_err());
        assert_eq!(impossible, usize::MAX);
    }
    #[test]
    fn exported_cfg_has_explicit_return() {
        let module = lower("fnc f(): int { return 42; }");
        let result = export_scalar_flow(&module, 1).unwrap();
        assert_eq!(
            result["functions"][0]["blocks"][0]["terminator"],
            json!({"kind":"return"})
        );
    }
}
