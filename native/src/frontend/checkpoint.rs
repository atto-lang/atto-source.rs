//! Closed durable Counter ABI. No dynamic calls, references, or state loans
//! survive the critical region. PC 1 consumes the invocation-owned result,
//! never a fresh read of shared state. Only the supervisor may resume it.
use super::{canonical, without_block_comments, Kind, MAX_SOURCE_BYTES};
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
use logos::Logos;

enum Update {
    Add,
    Sub,
}

fn checked(source: &str) -> Result<Update, String> {
    let deny = "E_CHECKPOINT_PROFILE";
    if source.len() > MAX_SOURCE_BYTES || source.bytes().any(|b| matches!(b, 0 | 27 | 127)) {
        return Err(deny.into());
    }
    let text = without_block_comments(source).map_err(|e| e.to_string())?;
    let mut words = Kind::lexer(&text)
        .spanned()
        .map(|(_, span)| canonical(&text[span]));
    let mut take = |expected: &str| -> Result<(), String> {
        for w in expected.split_ascii_whitespace() {
            if words.next() != Some(w) {
                return Err(format!("{deny} expected {w}"));
            }
        }
        Ok(())
    };
    take("define durable actor Counter as state { let int count : 0 ; }")?;
    take("suspends receive ( ActorMail < int > mail ) : void {")
        .map_err(|_| "E_CHECKPOINT_REQUIRES_SUSPENDS")?;
    take("let value = self . handle_state ( critical - write | s | -> { s . count = s . count")?;
    let op = match words.next() {
        Some("+") => Update::Add,
        Some("-") => Update::Sub,
        _ => return Err(deny.into()),
    };
    let tail = "mail . value ; return s . count ; } ) ; checkpoint ! self ; self . send ( value ) ; return ; } end";
    if !words.eq(tail.split_ascii_whitespace()) {
        return Err("E_CHECKPOINT_UNVERIFIED_BOUNDARY".into());
    }
    Ok(op)
}

/// 1 requests a checkpoint, 0 delivers a reply, negative results leave out untouched.
pub fn compile(source: &str, llvm: bool) -> Result<Vec<u8>, String> {
    let update = checked(source)?;
    if llvm {
        let op = match update {
            Update::Add => "sadd",
            Update::Sub => "ssub",
        };
        return Ok(format!(
            r#"declare {{ i64, i1 }} @llvm.{op}.with.overflow.i64(i64, i64)
define i64 @atto_checkpoint_step(i64 %pc, i64 %state, i64 %mail, ptr %out) {{
entry:
  switch i64 %pc, label %invalid [ i64 0, label %apply i64 1, label %resume ]
apply:
  %pair = call {{ i64, i1 }} @llvm.{op}.with.overflow.i64(i64 %state, i64 %mail)
  %overflow = extractvalue {{ i64, i1 }} %pair, 1
  br i1 %overflow, label %failed, label %park
park:
  %next = extractvalue {{ i64, i1 }} %pair, 0
  store i64 %next, ptr %out, align 1
  ret i64 1
resume:
  store i64 %state, ptr %out, align 1
  ret i64 0
failed:
  ret i64 -2
invalid:
  ret i64 -1
}}
"#
        )
        .into_bytes());
    }
    let isa = native::builder()
        .map_err(|e| e.to_string())?
        .finish(settings::Flags::new(settings::builder()))
        .map_err(|e| e.to_string())?;
    let mut module = ObjectModule::new(
        ObjectBuilder::new(
            isa,
            "atto-checkpoint",
            cranelift::module::default_libcall_names(),
        )
        .map_err(|e| e.to_string())?,
    );
    let config = module.isa().frontend_config();
    let mut ctx = module.make_context();
    for ty in [types::I64, types::I64, types::I64, config.pointer_type()] {
        ctx.func.signature.params.push(AbiParam::new(ty));
    }
    ctx.func.signature.returns.push(AbiParam::new(types::I64));
    let id = module
        .declare_function("atto_checkpoint_step", Linkage::Export, &ctx.func.signature)
        .map_err(|e| e.to_string())?;
    let mut bc = FunctionBuilderContext::new();
    let mut b = FunctionBuilder::new(&mut ctx.func, &mut bc);
    let [entry, apply, check, resume, invalid, failed, park] =
        std::array::from_fn(|_| b.create_block());
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    let (pc, state, mail, out) = (
        b.block_params(entry)[0],
        b.block_params(entry)[1],
        b.block_params(entry)[2],
        b.block_params(entry)[3],
    );
    let first = b.ins().icmp_imm_s(IntCC::Equal, pc, 0);
    b.ins().brif(first, apply, &[], check, &[]);
    b.switch_to_block(check);
    let valid = b.ins().icmp_imm_s(IntCC::Equal, pc, 1);
    b.ins().brif(valid, resume, &[], invalid, &[]);
    b.switch_to_block(apply);
    let (next, overflow) = match update {
        Update::Add => b.ins().sadd_overflow(state, mail),
        Update::Sub => b.ins().ssub_overflow(state, mail),
    };
    b.ins().brif(overflow, failed, &[], park, &[]);
    for (block, status, value) in [
        (park, 1, Some(next)),
        (resume, 0, Some(state)),
        (invalid, -1, None),
        (failed, -2, None),
    ] {
        b.switch_to_block(block);
        if let Some(v) = value {
            b.ins().store(MemFlagsData::new(), v, out, 0);
        }
        let code = b.ins().iconst(types::I64, status);
        b.ins().return_(&[code]);
    }
    b.seal_all_blocks();
    b.finalize(config);
    module
        .define_function(id, &mut ctx)
        .map_err(|e| e.to_string())?;
    module.finish().emit().map_err(|e| e.to_string())
}
