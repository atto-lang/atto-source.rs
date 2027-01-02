//! Cranelift native-object backend. Oreslang semantic admission precedes this pass.
use crate::{frontend::Expr, mir::Module};
use cranelift::{
    codegen::{
        ir::{condcodes::IntCC, types, AbiParam, FuncRef, TrapCode, Value},
        settings,
    },
    frontend::{FunctionBuilder, FunctionBuilderContext},
    module::{FuncId, Linkage, Module as ClifModule},
    native,
    object::{ObjectBuilder, ObjectModule},
    prelude::InstBuilder,
};
use std::collections::HashMap;

// The baseline scalar compiler retains wrapping arithmetic until effect IR
// can encode conditional integer-overflow failure edges.
pub fn emit_object(program: &Module) -> Result<Vec<u8>, String> {
    emit_object_with_arithmetic_mode(program, ArithmeticMode::WrappingI64, None)
}

/// Opt-in native signed i64 overflow checks; no typed guest Error contract.
pub fn emit_object_checked_i64(program: &Module) -> Result<Vec<u8>, String> {
    emit_object_with_arithmetic_mode(program, ArithmeticMode::CheckedI64, None)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArithmeticMode {
    WrappingI64,
    CheckedI64,
    CheckedU64,
    CheckedI32,
}
impl ArithmeticMode {
    fn scalar_type(self) -> cranelift::codegen::ir::Type {
        if self == Self::CheckedI32 {
            types::I32
        } else {
            types::I64
        }
    }
    fn observer_entry(self) -> bool {
        matches!(self, Self::CheckedU64 | Self::CheckedI32)
    }
}
pub(crate) fn emit_i32_object(program: &crate::mir::SignedI32Module) -> Result<Vec<u8>, String> {
    emit_object_with_arithmetic_mode(program.inner(), ArithmeticMode::CheckedI32, None)
}

pub(crate) fn emit_unsigned_object(
    program: &crate::mir::UnsignedModule,
) -> Result<Vec<u8>, String> {
    emit_object_with_arithmetic_mode(program.inner(), ArithmeticMode::CheckedU64, None)
}

pub(crate) fn emit_guarded_i32_object(
    program: &crate::mir::GuardedI32Module,
) -> Result<Vec<u8>, String> {
    emit_object_with_arithmetic_mode(program.inner(), ArithmeticMode::CheckedI32, program.guard())
}
fn emit_object_with_arithmetic_mode(
    program: &Module,
    mode: ArithmeticMode,
    guard: Option<&crate::frontend::Guard>,
) -> Result<Vec<u8>, String> {
    emit(program, mode, guard, None)
}

pub(crate) fn emit_separate(
    program: &Module,
    boundary: &crate::separate::Boundary,
) -> Result<Vec<u8>, String> {
    emit(program, ArithmeticMode::CheckedI64, None, Some(boundary))
}

fn emit(
    program: &Module,
    mode: ArithmeticMode,
    guard: Option<&crate::frontend::Guard>,
    boundary: Option<&crate::separate::Boundary>,
) -> Result<Vec<u8>, String> {
    // Do not let callers constructing MIR directly turn package metadata
    // into a public native symbol or use the implicit main exception.
    for export in &program.exports {
        let function = program
            .functions
            .iter()
            .find(|f| f.symbol == export.name)
            .ok_or_else(|| format!("unresolved native export '{}'", export.name))?;
        if export.scope == crate::frontend::ExportScope::Package
            && (function.exported || function.symbol == "main")
        {
            return Err(format!(
                "package export '{}' cannot have public linkage",
                export.name
            ));
        }
    }
    let imports: &[(String, usize, String)] = match boundary {
        Some(
            crate::separate::Boundary::Consumer(imports)
            | crate::separate::Boundary::Producer(_, imports),
        ) => imports,
        None => &[],
    };
    verify_scalar_execution(program, imports)?;
    let mut flags = settings::builder();
    if boundary.is_some() {
        use settings::Configurable;
        flags.set("is_pic", "true").map_err(|e| e.to_string())?;
    }
    let isa = native::builder_with_options(boundary.is_none())
        .map_err(|e| e.to_string())?
        .finish(settings::Flags::new(flags))
        .map_err(|e| e.to_string())?;
    let obj_builder = ObjectBuilder::new(
        isa,
        "oreslang-module",
        cranelift::module::default_libcall_names(),
    )
    .map_err(|e| e.to_string())?;
    let mut module = ObjectModule::new(obj_builder);

    // Declare every function before compiling any bodies: forward calls work.
    let mut ids = std::collections::BTreeMap::<String, FuncId>::new();
    for (name, arity, link_name) in imports {
        let mut sig = module.make_signature();
        sig.params.resize(*arity, AbiParam::new(types::I64));
        sig.returns.push(AbiParam::new(types::I64));
        let id = module
            .declare_function(link_name, Linkage::Import, &sig)
            .map_err(|e| e.to_string())?;
        ids.insert(name.clone(), id);
    }
    for function in &program.functions {
        let mut signature = module.make_signature();
        for _ in &function.params {
            signature.params.push(AbiParam::new(mode.scalar_type()));
        }
        signature.returns.push(AbiParam::new(mode.scalar_type()));
        // Preserve source-level visibility in the native ABI: private helpers
        // remain callable internally, but cannot be linked from another object.
        // Keep the existing implicit executable entry-point ABI for "main",
        // which is also a root in the release tree-shaker.
        let linkage = if function.symbol == "main" || (!mode.observer_entry() && function.exported)
        {
            Linkage::Export
        } else {
            Linkage::Local
        };
        let qualified;
        let id = module
            .declare_function(
                if mode.observer_entry() && function.symbol == "main" {
                    "atto_guest_main"
                } else if let Some(crate::separate::Boundary::Producer(prefix, _)) =
                    boundary.filter(|_| function.exported)
                {
                    qualified =
                        crate::separate::symbol(prefix, &function.symbol, function.params.len());
                    &qualified
                } else {
                    &function.symbol
                },
                linkage,
                &signature,
            )
            .map_err(|e| e.to_string())?;
        ids.insert(function.symbol.clone(), id);
    }

    for function in &program.functions {
        let function_id = *ids
            .get(&function.symbol)
            .ok_or_else(|| format!("missing function: {}", function.symbol))?;
        let mut ctx = module.make_context();
        for _ in &function.params {
            ctx.func
                .signature
                .params
                .push(AbiParam::new(mode.scalar_type()));
        }
        ctx.func
            .signature
            .returns
            .push(AbiParam::new(mode.scalar_type()));
        let frontend_config = module.isa().frontend_config();
        let mut calls = HashMap::<String, FuncRef>::new();
        for (name, id) in &ids {
            let reference = module.declare_func_in_func(*id, &mut ctx.func);
            calls.insert(name.clone(), reference);
        }

        let mut fbctx = FunctionBuilderContext::new();
        {
            let mut builder = FunctionBuilder::new(&mut ctx.func, &mut fbctx);
            let entry = builder.create_block();
            builder.append_block_params_for_function_params(entry);
            builder.switch_to_block(entry);
            builder.seal_block(entry);
            let params = builder.block_params(entry).to_vec();
            let mut values = HashMap::new();
            for (name, value) in function.params.iter().zip(params) {
                values.insert(name.clone(), value);
            }
            for (name, expression) in &function.locals {
                let value = compile_expr(&mut builder, expression, &values, &calls, mode)?;
                values.insert(name.clone(), value);
            }
            let mut invert = guard.is_some_and(|g| g.invert_first);
            for (condition, yes_value) in guard.iter().flat_map(|g| &g.arms) {
                let yes = builder.create_block();
                let no = builder.create_block();
                // Invert only the first pair of destinations. Preserve short-circuit order.
                let (taken, skipped) = if invert { (no, yes) } else { (yes, no) };
                invert = false;
                compile_condition(&mut builder, condition, &values, &calls, taken, skipped)?;
                builder.switch_to_block(yes);
                builder.seal_block(yes);
                let result = compile_expr(&mut builder, yes_value, &values, &calls, mode)?;
                builder.ins().return_(&[result]);
                builder.switch_to_block(no);
                builder.seal_block(no);
            }
            let result = compile_expr(&mut builder, &function.return_value, &values, &calls, mode)?;
            builder.ins().return_(&[result]);
            // Ternary creates SSA CFG diamonds; seal after all edges exist.
            builder.seal_all_blocks();
            builder.finalize(frontend_config);
        }
        module
            .define_function(function_id, &mut ctx)
            .map_err(|e| e.to_string())?;
        module.clear_context(&mut ctx);
    }
    module.finish().emit().map_err(|e| e.to_string())
}
// Branches, not select: never evaluate a skipped condition operand or return
// expression. Each internal block has one predecessor; terminal blocks may
// have many and are sealed only after all condition edges are emitted.
fn compile_condition(
    builder: &mut FunctionBuilder<'_>,
    condition: &crate::frontend::Condition,
    vars: &HashMap<String, Value>,
    calls: &HashMap<String, FuncRef>,
    yes: cranelift::codegen::ir::Block,
    no: cranelift::codegen::ir::Block,
) -> Result<(), String> {
    use crate::frontend::{Compare, Condition};
    use cranelift::codegen::ir::condcodes::IntCC;
    match condition {
        Condition::Compare(op, a, b) => {
            let a = compile_expr(builder, a, vars, calls, ArithmeticMode::CheckedI32)?;
            let b = compile_expr(builder, b, vars, calls, ArithmeticMode::CheckedI32)?;
            let cc = match op {
                Compare::Lt => IntCC::SignedLessThan,
                Compare::Le => IntCC::SignedLessThanOrEqual,
                Compare::Gt => IntCC::SignedGreaterThan,
                Compare::Ge => IntCC::SignedGreaterThanOrEqual,
                Compare::Eq => IntCC::Equal,
                Compare::Ne => IntCC::NotEqual,
            };
            let test = builder.ins().icmp(cc, a, b);
            builder.ins().brif(test, yes, &[], no, &[]);
        }
        Condition::And(a, b) => {
            let rhs = builder.create_block();
            compile_condition(builder, a, vars, calls, rhs, no)?;
            builder.switch_to_block(rhs);
            builder.seal_block(rhs);
            compile_condition(builder, b, vars, calls, yes, no)?;
        }
        Condition::Or(a, b) => {
            let rhs = builder.create_block();
            compile_condition(builder, a, vars, calls, yes, rhs)?;
            builder.switch_to_block(rhs);
            builder.seal_block(rhs);
            compile_condition(builder, b, vars, calls, yes, no)?;
        }
        // Eager: either outcome of `a` still evaluates `b` exactly once. The
        // parser only nests to the left, so code size stays linear in a chain.
        Condition::Xor(a, b) => {
            let when_true = builder.create_block();
            let when_false = builder.create_block();
            compile_condition(builder, a, vars, calls, when_true, when_false)?;
            builder.switch_to_block(when_true);
            builder.seal_block(when_true);
            compile_condition(builder, b, vars, calls, no, yes)?;
            builder.switch_to_block(when_false);
            builder.seal_block(when_false);
            compile_condition(builder, b, vars, calls, yes, no)?;
        }
    }
    Ok(())
}
// Map the already type-checked scalar AST onto Cranelift storage types.
// All function/local/parameter boundaries still require signed i64.
fn expression_value_type(expr: &Expr, mode: ArithmeticMode) -> cranelift::codegen::ir::Type {
    match expr {
        Expr::Bool(_) | Expr::Equals(_, _) => types::I8,
        Expr::Conditional { when_true, .. } => expression_value_type(when_true, mode),
        _ => mode.scalar_type(),
    }
}

fn compile_expr(
    builder: &mut FunctionBuilder<'_>,
    expr: &Expr,
    vars: &HashMap<String, Value>,
    calls: &HashMap<String, FuncRef>,
    mode: ArithmeticMode,
) -> Result<Value, String> {
    match expr {
        Expr::Integer(value) => Ok(builder.ins().iconst(mode.scalar_type(), *value)),
        Expr::Bool(value) => Ok(builder.ins().iconst(types::I8, i64::from(*value))),
        Expr::Equals(a, b) => {
            let lhs = compile_expr(builder, a, vars, calls, mode)?;
            let rhs = compile_expr(builder, b, vars, calls, mode)?;
            Ok(builder.ins().icmp(IntCC::Equal, lhs, rhs))
        }
        Expr::Conditional {
            condition,
            when_true,
            when_false,
        } => {
            let test = compile_expr(builder, condition, vars, calls, mode)?;
            let yes_block = builder.create_block();
            let no_block = builder.create_block();
            let join_block = builder.create_block();
            let result_type = expression_value_type(when_true, mode);
            // Declare the SSA join parameter when the block is pristine,
            // before adding any predecessor jumps.
            let joined = builder.append_block_param(join_block, result_type);
            builder.ins().brif(test, yes_block, &[], no_block, &[]);

            builder.switch_to_block(yes_block);
            let yes = compile_expr(builder, when_true, vars, calls, mode)?;
            if builder.func.dfg.value_type(yes) != result_type {
                return Err("MIR true-arm type diverged at codegen".into());
            }
            builder.ins().jump(join_block, &[yes.into()]);

            builder.switch_to_block(no_block);
            let no = compile_expr(builder, when_false, vars, calls, mode)?;
            if builder.func.dfg.value_type(no) != result_type {
                return Err("MIR conditional branch types diverged at codegen".into());
            }
            builder.ins().jump(join_block, &[no.into()]);

            builder.switch_to_block(join_block);
            Ok(joined)
        }
        Expr::Name(name) => vars
            .get(name)
            .copied()
            .ok_or_else(|| format!("unvalidated scalar name: {name}")),
        Expr::Call { name, args } => {
            let callee = *calls
                .get(name)
                .ok_or_else(|| format!("unvalidated function call: {name}"))?;
            let mut operands = Vec::with_capacity(args.len());
            for arg in args {
                operands.push(compile_expr(builder, arg, vars, calls, mode)?);
            }
            let instruction = builder.ins().call(callee, &operands);
            Ok(builder.inst_results(instruction)[0])
        }
        Expr::Add(a, b) => {
            let lhs = compile_expr(builder, a, vars, calls, mode)?;
            let rhs = compile_expr(builder, b, vars, calls, mode)?;
            if mode != ArithmeticMode::WrappingI64 {
                let (value, overflow) = if mode == ArithmeticMode::CheckedU64 {
                    builder.ins().uadd_overflow(lhs, rhs)
                } else {
                    builder.ins().sadd_overflow(lhs, rhs)
                };
                builder.ins().trapnz(overflow, TrapCode::INTEGER_OVERFLOW);
                Ok(value)
            } else {
                Ok(builder.ins().iadd(lhs, rhs))
            }
        }
        Expr::Subtract(a, b) => {
            let lhs = compile_expr(builder, a, vars, calls, mode)?;
            let rhs = compile_expr(builder, b, vars, calls, mode)?;
            if mode != ArithmeticMode::WrappingI64 {
                let (value, overflow) = if mode == ArithmeticMode::CheckedU64 {
                    builder.ins().usub_overflow(lhs, rhs)
                } else {
                    builder.ins().ssub_overflow(lhs, rhs)
                };
                builder.ins().trapnz(overflow, TrapCode::INTEGER_OVERFLOW);
                Ok(value)
            } else {
                Ok(builder.ins().isub(lhs, rhs))
            }
        }
        Expr::Multiply(a, b) => {
            let lhs = compile_expr(builder, a, vars, calls, mode)?;
            let rhs = compile_expr(builder, b, vars, calls, mode)?;
            if mode != ArithmeticMode::WrappingI64 {
                let (value, overflow) = if mode == ArithmeticMode::CheckedU64 {
                    builder.ins().umul_overflow(lhs, rhs)
                } else {
                    builder.ins().smul_overflow(lhs, rhs)
                };
                builder.ins().trapnz(overflow, TrapCode::INTEGER_OVERFLOW);
                Ok(value)
            } else {
                Ok(builder.ins().imul(lhs, rhs))
            }
        }
        Expr::Negate(a) => {
            let value = compile_expr(builder, a, vars, calls, mode)?;
            if mode == ArithmeticMode::CheckedU64 {
                return Err("unsigned MIR must not contain signed negation".into());
            }
            if matches!(
                mode,
                ArithmeticMode::CheckedI64 | ArithmeticMode::CheckedI32
            ) {
                let zero = builder.ins().iconst(mode.scalar_type(), 0);
                let (result, overflow) = builder.ins().ssub_overflow(zero, value);
                builder.ins().trapnz(overflow, TrapCode::INTEGER_OVERFLOW);
                Ok(result)
            } else {
                Ok(builder.ins().ineg(value))
            }
        }
    }
}

/// All current object modes share this closed scalar language. Derive edges
/// from the actual retained expressions, including nested arguments. There
/// are no host imports or indirect calls. A new opcode needs an explicit rule.
/// Imported library functions are leaves: their ABI is synchronous, without
/// blocking or heap use. Guard-only expressions are validated call-free by
/// lower_guarded_i32.
fn verify_scalar_execution(
    program: &Module,
    imports: &[(String, usize, String)],
) -> Result<(), String> {
    use crate::execution_boundary_v1::{check_calls, Callable, Effect, Profile};
    if program.functions.is_empty() || program.functions.len() > 4096 {
        return Err("E_EXECUTION_GRAPH: invalid function count".into());
    }
    let mut ids = HashMap::new();
    for (id, f) in program.functions.iter().enumerate() {
        if f.symbol.is_empty() || ids.insert(f.symbol.as_str(), id).is_some() {
            return Err(format!(
                "E_EXECUTION_GRAPH: invalid or duplicate symbol '{}'",
                f.symbol
            ));
        }
    }
    let mut arities: Vec<_> = program.functions.iter().map(|f| f.params.len()).collect();
    for (name, arity, _) in imports {
        if name.is_empty() || ids.insert(name.as_str(), arities.len()).is_some() {
            return Err(format!(
                "E_EXECUTION_GRAPH: invalid or duplicate symbol '{name}'"
            ));
        }
        arities.push(*arity);
    }
    let mut budget = 100_000usize;
    let mut edges = vec![Vec::new(); ids.len()];
    for (id, f) in program.functions.iter().enumerate() {
        let mut pending = Vec::new();
        for root in f
            .locals
            .iter()
            .map(|(_, value)| value)
            .chain(std::iter::once(&f.return_value))
        {
            pending.push((root, 1usize));
            while let Some((expr, depth)) = pending.pop() {
                if depth > crate::frontend::MAX_EXPRESSION_DEPTH || budget == 0 {
                    return Err("E_EXECUTION_GRAPH: scalar effect budget exceeded".into());
                }
                budget -= 1;
                match expr {
                    Expr::Name(_) | Expr::Integer(_) | Expr::Bool(_) => {}
                    Expr::Negate(e) => pending.push((e, depth + 1)),
                    // Either arm may run, so both count.
                    Expr::Conditional {
                        condition,
                        when_true,
                        when_false,
                    } => {
                        pending
                            .extend([condition, when_true, when_false].map(|e| (&**e, depth + 1)));
                    }
                    Expr::Add(a, b)
                    | Expr::Subtract(a, b)
                    | Expr::Multiply(a, b)
                    | Expr::Equals(a, b) => {
                        pending.push((a, depth + 1));
                        pending.push((b, depth + 1));
                    }
                    Expr::Call { name, args } => {
                        let target = *ids.get(name.as_str()).ok_or_else(|| {
                            format!(
                                "E_EXECUTION_GRAPH: '{}' calls unresolved target '{name}'",
                                f.symbol
                            )
                        })?;
                        if args.len() != arities[target] {
                            return Err(format!(
                                "E_EXECUTION_GRAPH: wrong argument count for '{name}'"
                            ));
                        }
                        edges[id].push(target);
                        pending.extend(args.iter().map(|a| (a, depth + 1)));
                    }
                }
            }
        }
    }
    // All retained symbols (even unexported helpers) must be admissible.
    let roots: Vec<_> = (0..edges.len()).collect();
    edges.push(roots);
    let nodes: Vec<_> = edges
        .iter()
        .map(|callees| Callable {
            effects: &[Effect::Pure],
            callees,
        })
        .collect();
    check_calls(&nodes, ids.len(), Profile::Unsupported, false)
        .map_err(|why| format!("E_EXECUTION_GRAPH: {why:?}"))
}

#[cfg(test)]
mod execution_tests {
    use super::*;

    fn sample() -> Module {
        let src = "pub fnc main(): int { return helper(); } fnc helper(): int { return 42; }";
        crate::mir::lower(crate::frontend::parse(src).unwrap()).unwrap()
    }

    #[test]
    fn all_retained_bodies_checked_before_emission() {
        let mut m = sample();
        m.functions[0].return_value = Expr::Integer(42);
        m.functions[1].locals.push((
            "unused".into(),
            Expr::Call {
                name: "std.thread.spawn".into(),
                args: vec![],
            },
        ));
        for emit in [emit_object, emit_object_checked_i64] {
            let error = emit(&m).unwrap_err();
            assert!(error.contains("E_EXECUTION_GRAPH") && error.contains("std.thread.spawn"));
        }
    }

    #[test]
    fn direct_mir_cannot_spoof_call_shape_or_symbol_identity() {
        let mut m = sample();
        m.functions[1].params.push("x".into());
        assert!(emit_object(&m)
            .unwrap_err()
            .contains("wrong argument count"));
        m.functions[1].symbol = "main".into();
        assert!(emit_object(&m).unwrap_err().contains("duplicate symbol"));
    }

    #[test]
    fn imported_functions_are_known_by_name_and_argument_count() {
        let mut m = sample();
        m.functions[1].return_value = Expr::Call {
            name: "lib.twice".into(),
            args: vec![Expr::Integer(21)],
        };
        let import = |arity| [("lib.twice".to_string(), arity, "link".to_string())];
        verify_scalar_execution(&m, &import(1)).unwrap();
        assert!(verify_scalar_execution(&m, &import(2))
            .unwrap_err()
            .contains("wrong argument count"));
        assert!(verify_scalar_execution(&m, &[])
            .unwrap_err()
            .contains("unresolved target"));
    }

    #[test]
    fn both_conditional_arms_are_checked() {
        for arm in [0, 1] {
            let mut m = sample();
            let mut arms = [Expr::Integer(1), Expr::Integer(2)];
            arms[arm] = Expr::Call {
                name: "unknown".into(),
                args: vec![],
            };
            let [yes, no] = arms;
            m.functions[1].return_value = Expr::Conditional {
                condition: Box::new(Expr::Bool(true)),
                when_true: Box::new(yes),
                when_false: Box::new(no),
            };
            assert!(emit_object(&m).unwrap_err().contains("unknown"));
        }
    }

    #[test]
    fn recursive_scalar_graph_terminates_and_missing_nested_target_fails() {
        let mut m = sample();
        m.functions[1].return_value = Expr::Call {
            name: "main".into(),
            args: vec![],
        };
        verify_scalar_execution(&m, &[]).unwrap();
        m.functions[1].params.push("x".into());
        m.functions[0].return_value = Expr::Call {
            name: "helper".into(),
            args: vec![Expr::Call {
                name: "unknown".into(),
                args: vec![],
            }],
        };
        assert!(emit_object(&m).unwrap_err().contains("unknown"));
    }
}
