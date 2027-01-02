pub fn emit(
    package: &str,
    symbol: &str,
    hash: &str,
    plan: Option<&str>,
) -> Result<Vec<u8>, String> {
    use cranelift::{
        codegen::{
            ir::{types, AbiParam},
            settings::{self, Configurable},
        },
        frontend::{FunctionBuilder, FunctionBuilderContext},
        module::{DataDescription, Linkage, Module},
        native,
        object::{ObjectBuilder, ObjectModule},
        prelude::InstBuilder,
    };
    let strings = [package, symbol, hash, plan.unwrap_or_default()];
    let (launcher, strings) = if plan.is_some() {
        ("atto_native_launch_session", &strings[..])
    } else {
        ("atto_native_launch_buffer", &strings[..3])
    };
    let mut flags = settings::builder();
    flags.set("is_pic", "true").map_err(|e| e.to_string())?;
    let isa = native::builder()
        .map_err(|e| e.to_string())?
        .finish(settings::Flags::new(flags))
        .map_err(|e| e.to_string())?;
    let builder = ObjectBuilder::new(
        isa,
        "atto-native",
        cranelift::module::default_libcall_names(),
    )
    .map_err(|e| e.to_string())?;
    let mut module = ObjectModule::new(builder);
    let ptr = module.target_config().pointer_type();
    let mut main = module.make_signature();
    main.params
        .extend([AbiParam::new(types::I32), AbiParam::new(ptr)]);
    main.returns.push(AbiParam::new(types::I32));
    let id = module
        .declare_function("main", Linkage::Export, &main)
        .map_err(|e| e.to_string())?;
    let mut sig = main.clone();
    sig.params
        .extend(strings.iter().map(|_| AbiParam::new(ptr)));
    let launch = module
        .declare_function(launcher, Linkage::Import, &sig)
        .map_err(|e| e.to_string())?;
    let mut ctx = module.make_context();
    ctx.func.signature = main;
    let mut frontend = FunctionBuilderContext::new();
    let mut b = FunctionBuilder::new(&mut ctx.func, &mut frontend);
    let entry = b.create_block();
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    b.seal_block(entry);
    let mut operands = b.block_params(entry).to_vec();
    for text in strings {
        let data = module
            .declare_anonymous_data(false, false)
            .map_err(|e| e.to_string())?;
        let mut desc = DataDescription::new();
        desc.define(format!("{text}\0").into_bytes().into_boxed_slice());
        module.define_data(data, &desc).map_err(|e| e.to_string())?;
        let addr = module.declare_data_in_func(data, b.func);
        operands.push(b.ins().symbol_value(ptr, addr));
    }
    let callee = module.declare_func_in_func(launch, b.func);
    let call = b.ins().call(callee, &operands);
    let result = b.inst_results(call)[0];
    b.ins().return_(&[result]);
    b.finalize(module.target_config());
    module
        .define_function(id, &mut ctx)
        .map_err(|e| e.to_string())?;
    module.finish().emit().map_err(|e| e.to_string())
}
