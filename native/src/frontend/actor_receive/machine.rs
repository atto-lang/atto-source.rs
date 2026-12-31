//! Bounded straight-line continuation lowering. PC zero enters the receive.
//! A positive result parks and supplies the next PC. Zero publishes a reply.
//! Invalid PC and overflow leave the host's output word untouched.
use crate::{frontend::Expr, mir};
use cranelift::{
    codegen::{
        ir::{condcodes::IntCC, types, AbiParam, MemFlagsData},
        settings,
    },
    frontend::{FunctionBuilder, FunctionBuilderContext},
    module::{Linkage, Module},
    native,
    object::{ObjectBuilder, ObjectModule},
    prelude::InstBuilder,
};
use std::fmt::Write;

pub(super) struct Plan {
    serial: i64,
    delays: Vec<i64>,
    delta: i64,
    counter: bool,
}

impl Plan {
    pub(super) fn checked(module: &mir::Module, delays: Vec<i64>) -> Result<Self, String> {
        Self::validate(module, delays, false)
    }

    pub(super) fn counter(module: &mir::Module, delays: Vec<i64>) -> Result<Self, String> {
        Self::validate(module, delays, true)
    }

    fn validate(module: &mir::Module, delays: Vec<i64>, counter: bool) -> Result<Self, String> {
        let deny = || "E_ACTOR_UNVERIFIED_ACCESS".to_owned();
        let [mode, first, reply] = module.functions.as_slice() else {
            return Err(deny());
        };
        if !module.exports.is_empty()
            || module
                .functions
                .iter()
                .any(|f| !f.locals.is_empty() || !f.exported)
            || mode.symbol != "atto_actor_serial_v1"
            || !mode.params.is_empty()
            || first.symbol != "atto_actor_park_ns_v1"
            || !first.params.is_empty()
            || !(1..=32).contains(&delays.len())
            || delays
                .iter()
                .any(|d| !(1_000_000..=60_000_000_000).contains(d))
            || first.return_value != Expr::Integer(delays[0])
        {
            return Err(deny());
        }
        let Expr::Integer(serial @ (0 | 1)) = mode.return_value else {
            return Err(deny());
        };
        if counter {
            let update = Expr::Add(
                Box::new(Expr::Name("total".into())),
                Box::new(Expr::Name("payload".into())),
            );
            if reply.symbol != "atto_counter_update_v3"
                || reply.params != ["total", "payload"]
                || reply.return_value != update
            {
                return Err(deny());
            }
            return Ok(Self {
                serial,
                delays,
                delta: 0,
                counter: true,
            });
        }
        if reply.symbol != "atto_actor_reply_v1" || reply.params != ["payload"] {
            return Err(deny());
        }
        // Only local payload and constants can appear. No calls, state paths,
        // references or unknown nodes may be classified as empty state access.
        let payload = Expr::Name("payload".into());
        let delta = match &reply.return_value {
            e if *e == payload => 0,
            Expr::Add(a, b) | Expr::Subtract(a, b) if **a == payload => {
                let Expr::Integer(n) = **b else {
                    return Err(deny());
                };
                if n < 0 {
                    return Err(deny());
                }
                if matches!(reply.return_value, Expr::Subtract(..)) {
                    -n
                } else {
                    n
                }
            }
            _ => return Err(deny()),
        };
        Ok(Self {
            serial,
            delays,
            delta,
            counter: false,
        })
    }

    pub(super) fn object(&self) -> Result<Vec<u8>, String> {
        let isa = native::builder()
            .map_err(|e| e.to_string())?
            .finish(settings::Flags::new(settings::builder()))
            .map_err(|e| e.to_string())?;
        let mut module = ObjectModule::new(
            ObjectBuilder::new(
                isa,
                "atto-receive",
                cranelift::module::default_libcall_names(),
            )
            .map_err(|e| e.to_string())?,
        );
        let config = module.isa().frontend_config();
        let functions = if self.counter {
            [
                ("atto_counter_serial_v3", Some(self.serial)),
                ("atto_counter_initial_v3", Some(0)),
                ("atto_counter_write_pc_v3", Some(self.delays.len() as i64)),
                ("atto_counter_step_v3", None),
            ]
        } else {
            [
                ("atto_actor_serial_v2", Some(self.serial)),
                ("atto_actor_reads_v2", Some(0)),
                ("atto_actor_writes_v2", Some(0)),
                ("atto_actor_step_v2", None),
            ]
        };
        for (name, constant) in functions {
            let mut ctx = module.make_context();
            let sig = &mut ctx.func.signature;
            sig.returns.push(AbiParam::new(types::I64));
            if constant.is_none() {
                if self.counter {
                    sig.params.push(AbiParam::new(types::I64));
                }
                for ty in [types::I64, types::I64, config.pointer_type()] {
                    sig.params.push(AbiParam::new(ty));
                }
            }
            let id = module
                .declare_function(name, Linkage::Export, sig)
                .map_err(|e| e.to_string())?;
            let mut bc = FunctionBuilderContext::new();
            let mut b = FunctionBuilder::new(&mut ctx.func, &mut bc);
            let entry = b.create_block();
            b.append_block_params_for_function_params(entry);
            b.switch_to_block(entry);
            b.seal_block(entry);
            if let Some(n) = constant {
                let v = b.ins().iconst(types::I64, n);
                b.ins().return_(&[v]);
            } else {
                let pc = b.block_params(entry)[0];
                let payload = b.block_params(entry)[1];
                let out = b.block_params(entry)[if self.counter { 3 } else { 2 }];
                for (i, &ns) in self.delays.iter().enumerate() {
                    let park = b.create_block();
                    let next = b.create_block();
                    let hit = b.ins().icmp_imm_s(IntCC::Equal, pc, i as i64);
                    b.ins().brif(hit, park, &[], next, &[]);
                    b.switch_to_block(park);
                    b.seal_block(park);
                    let delay = b.ins().iconst(types::I64, ns);
                    b.ins().store(MemFlagsData::new(), delay, out, 0);
                    let resume = b.ins().iconst(types::I64, i as i64 + 1);
                    b.ins().return_(&[resume]);
                    b.switch_to_block(next);
                    b.seal_block(next);
                }
                let finish = b.create_block();
                let invalid = b.create_block();
                let valid = b
                    .ins()
                    .icmp_imm_s(IntCC::Equal, pc, self.delays.len() as i64);
                b.ins().brif(valid, finish, &[], invalid, &[]);
                b.switch_to_block(invalid);
                b.seal_block(invalid);
                let err = b.ins().iconst(types::I64, -1);
                b.ins().return_(&[err]);
                b.switch_to_block(finish);
                b.seal_block(finish);
                let delta = if self.counter {
                    b.block_params(entry)[2] // current total supplied under the terminal loan
                } else {
                    b.ins().iconst(types::I64, self.delta)
                };
                let (value, overflow) = b.ins().sadd_overflow(payload, delta);
                let fail = b.create_block();
                let reply = b.create_block();
                b.ins().brif(overflow, fail, &[], reply, &[]);
                b.switch_to_block(fail);
                b.seal_block(fail);
                let err = b.ins().iconst(types::I64, -2);
                b.ins().return_(&[err]);
                b.switch_to_block(reply);
                b.seal_block(reply);
                b.ins().store(MemFlagsData::new(), value, out, 0);
                let done = b.ins().iconst(types::I64, 0);
                b.ins().return_(&[done]);
            }
            b.finalize(config);
            module
                .define_function(id, &mut ctx)
                .map_err(|e| e.to_string())?;
        }
        module.finish().emit().map_err(|e| e.to_string())
    }

    pub(super) fn llvm(&self) -> String {
        let mut ir = String::new();
        if self.counter {
            writeln!(
                ir,
                "define i64 @atto_counter_serial_v3() {{ ret i64 {} }}",
                self.serial
            )
            .unwrap();
            writeln!(ir, "define i64 @atto_counter_initial_v3() {{ ret i64 0 }}").unwrap();
            writeln!(
                ir,
                "define i64 @atto_counter_write_pc_v3() {{ ret i64 {} }}",
                self.delays.len()
            )
            .unwrap();
        } else {
            writeln!(
                ir,
                "define i64 @atto_actor_serial_v2() {{ ret i64 {} }}",
                self.serial
            )
            .unwrap();
            writeln!(ir, "define i64 @atto_actor_reads_v2() {{ ret i64 0 }}").unwrap();
            writeln!(ir, "define i64 @atto_actor_writes_v2() {{ ret i64 0 }}").unwrap();
        }
        ir.push_str("declare {i64,i1} @llvm.sadd.with.overflow.i64(i64,i64)\n");
        if self.counter {
            ir.push_str(
                "define i64 @atto_counter_step_v3(i64 %pc, i64 %payload, i64 %total, ptr %out) {\n",
            );
        } else {
            ir.push_str("define i64 @atto_actor_step_v2(i64 %pc, i64 %payload, ptr %out) {\n");
        }
        ir.push_str("entry:\n  switch i64 %pc, label %invalid [\n");
        for i in 0..self.delays.len() {
            writeln!(ir, "    i64 {i}, label %park{i}").unwrap();
        }
        writeln!(
            ir,
            "    i64 {}, label %finish\n  ]\ninvalid:\n  ret i64 -1",
            self.delays.len()
        )
        .unwrap();
        for (i, ns) in self.delays.iter().enumerate() {
            writeln!(
                ir,
                "park{i}:\n  store i64 {ns}, ptr %out, align 8\n  ret i64 {}",
                i + 1
            )
            .unwrap();
        }
        writeln!(
            ir,
            "finish:
  %sum = call {{i64,i1}} @llvm.sadd.with.overflow.i64(i64 %payload, i64 {})
  %overflow = extractvalue {{i64,i1}} %sum, 1
  br i1 %overflow, label %fail, label %reply
fail:
  ret i64 -2
reply:
  %value = extractvalue {{i64,i1}} %sum, 0
  store i64 %value, ptr %out, align 8
  ret i64 0
}}",
            if self.counter {
                "%total".into()
            } else {
                self.delta.to_string()
            }
        )
        .unwrap();
        ir
    }
}
