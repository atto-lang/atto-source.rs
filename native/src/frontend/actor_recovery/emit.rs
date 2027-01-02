//! Each checked await returns to the dispatcher, even when the value is ready.
//! No failed update is stored through the host output pointer.
use super::{Action, Clause, Program};
use cranelift::{
    codegen::{ir::MemFlagsData, settings},
    frontend::Switch,
    module::{Linkage, Module},
    object::{ObjectBuilder, ObjectModule},
    prelude::*,
};

fn result(b: &mut FunctionBuilder, code: i64) {
    let tag = b.ins().iconst(types::I64, code);
    b.ins().return_(&[tag]);
}

fn publish(b: &mut FunctionBuilder, out: Value, state: Value, next: i64, delay: i64, tag: i64) {
    let pc = b.ins().iconst(types::I64, next);
    let millis = b.ins().iconst(types::I64, delay);
    for (offset, value) in [(0, state), (8, pc), (16, millis)] {
        b.ins().store(MemFlagsData::new(), value, out, offset);
    }
    result(b, tag);
}

fn receive(b: &mut FunctionBuilder, program: &Program, entry: Block) {
    let pc = b.block_params(entry)[0];
    let mail = b.block_params(entry)[1];
    let state = b.block_params(entry)[2];
    let out = b.block_params(entry)[3];
    let dispatch = b.create_block();
    b.switch_to_block(entry);
    b.ins().jump(dispatch, &[]);
    let invalid = b.create_block();
    let overflow = b.create_block();
    let mut labels = vec![b.create_block()];
    b.switch_to_block(labels[0]);
    for clause in &program.clauses {
        let next = b.create_block();
        match clause {
            Clause::Print => {
                // Top-level reads are outside write scopes and never commit a turn.
                publish(b, out, state, labels.len() as i64, 0, 2);
                labels.push(next);
            }
            Clause::When(key, actions) => {
                let yes = b.create_block();
                let matched = b.ins().icmp_imm_s(IntCC::Equal, mail, *key);
                b.ins().brif(matched, yes, &[], next, &[]);
                b.switch_to_block(yes);
                let mut candidate = state;
                for action in actions {
                    match action {
                        Action::Add(n) => {
                            let delta = b.ins().iconst(types::I64, *n);
                            let (sum, failed) = b.ins().sadd_overflow(candidate, delta);
                            let proceed = b.create_block();
                            b.ins().brif(failed, overflow, &[], proceed, &[]);
                            b.switch_to_block(proceed);
                            candidate = sum;
                        }
                        Action::Await(ms) => {
                            publish(b, out, candidate, labels.len() as i64, *ms, 1);
                            let resume = b.create_block();
                            labels.push(resume);
                            b.switch_to_block(resume);
                            let matched = b.ins().icmp_imm_s(IntCC::Equal, mail, *key);
                            let proceed = b.create_block();
                            b.ins().brif(matched, proceed, &[], invalid, &[]);
                            b.switch_to_block(proceed);
                            candidate = state;
                        }
                        Action::Throw(reason) => {
                            let encoded = b.ins().iconst(types::I64, *reason);
                            b.ins().store(MemFlagsData::new(), encoded, out, 16);
                            result(b, -3);
                        }
                        Action::Return => publish(b, out, candidate, 0, 0, 0),
                    }
                }
            }
        }
        b.switch_to_block(next);
    }
    publish(b, out, state, 0, 0, 0);
    b.switch_to_block(invalid);
    result(b, -1);
    b.switch_to_block(overflow);
    result(b, -2);
    b.switch_to_block(dispatch);
    let mut targets = Switch::new();
    for (index, block) in labels.into_iter().enumerate() {
        targets.set_entry(index as u128, block);
    }
    targets.emit(b, pc, invalid);
}

pub(super) fn object(program: Program) -> Result<Vec<u8>, String> {
    let isa = cranelift::native::builder()
        .map_err(|e| e.to_string())?
        .finish(settings::Flags::new(settings::builder()))
        .map_err(|e| e.to_string())?;
    let mut module = ObjectModule::new(
        ObjectBuilder::new(
            isa,
            "actor-recovery",
            cranelift::module::default_libcall_names(),
        )
        .map_err(|e| e.to_string())?,
    );
    let config = module.target_config();
    for step in [false, true] {
        let mut ctx = module.make_context();
        let sig = &mut ctx.func.signature;
        sig.params.push(AbiParam::new(types::I64));
        let name = if step {
            sig.params.extend([AbiParam::new(types::I64); 2]);
            sig.params.push(AbiParam::new(config.pointer_type()));
            "atto_recovery_step_v1"
        } else {
            "atto_recovery_input_v1"
        };
        sig.returns.push(AbiParam::new(types::I64));
        let id = module
            .declare_function(name, Linkage::Export, sig)
            .map_err(|e| e.to_string())?;
        let mut fc = FunctionBuilderContext::new();
        let mut b = FunctionBuilder::new(&mut ctx.func, &mut fc);
        let entry = b.create_block();
        b.append_block_params_for_function_params(entry);
        if step {
            receive(&mut b, &program, entry);
        } else {
            b.switch_to_block(entry);
            let index = b.block_params(entry)[0];
            let mut value = b.ins().iconst(types::I64, -1);
            for (i, n) in std::iter::once(&program.initial)
                .chain(&program.messages)
                .enumerate()
            {
                let matched = b.ins().icmp_imm_s(IntCC::Equal, index, i as i64);
                let item = b.ins().iconst(types::I64, *n);
                value = b.ins().select(matched, item, value);
            }
            b.ins().return_(&[value]);
        }
        b.seal_all_blocks();
        b.finalize(config);
        module
            .define_function(id, &mut ctx)
            .map_err(|e| e.to_string())?;
    }
    module.finish().emit().map_err(|e| e.to_string())
}
