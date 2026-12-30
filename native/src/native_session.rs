// The native session profile is explicitly enabled by the trusted host.
// No project manifest selects a compiler executable or authorizes a worker.
use std::{ffi::OsString, path::Path, process::Command};

const DENIED: &str = "E_NATIVE_DENIED";
const INVALID: &str = "E_NATIVE_SOURCE";

fn checked(args: &[OsString]) -> Result<(String, String), &'static str> {
    let [flag, profile, package, symbol, digest, file] = args else {
        return Err(DENIED);
    };
    let digest = digest.to_str().ok_or(DENIED)?;
    if flag != "--native-session-v1"
        || profile != "regular"
        || package != "archive_store"
        || symbol != "session_blocking"
        || digest.len() != 64
        || !digest.bytes().all(|c| matches!(c,b'0'..=b'9'|b'a'..=b'f'))
        || !Path::new(file).is_absolute()
        || !file.to_str().is_some_and(|s| s.ends_with(".atto"))
    {
        return Err(DENIED);
    }
    let checker = std::env::var_os("ATTO_SESSION_CHECKER").ok_or(DENIED)?;
    if !Path::new(&checker).is_absolute() {
        return Err(DENIED);
    }
    let out = Command::new(checker)
        .env_clear()
        .args(args)
        .output()
        .map_err(|_| INVALID)?;
    if !out.status.success() || !out.stderr.is_empty() {
        return Err(INVALID);
    }
    let bytes = out.stdout.strip_suffix(b"\n").ok_or(INVALID)?;
    if !valid_plan(bytes) {
        return Err(INVALID);
    }
    Ok((
        digest.to_owned(),
        String::from_utf8(bytes.to_vec()).map_err(|_| INVALID)?,
    ))
}

fn valid_plan(bytes: &[u8]) -> bool {
    if !(6..=195).contains(&bytes.len()) || bytes.len() % 3 != 0 {
        return false;
    }
    let mut live = false;
    for (i, step) in bytes.chunks_exact(3).enumerate() {
        if !step[1].is_ascii_digit() || !step[2].is_ascii_digit() {
            return false;
        }
        let index = usize::from((step[1] - b'0') * 10 + step[2] - b'0');
        match step[0] {
            b'a' if index == 0 => (),
            b'p' if !live && index == 0 => live = true,
            b'c' if live && index == 0 => live = false,
            b's' if !live => return false,
            b's' | b'v' | b'r' if index < i && matches!(bytes[3 * index], b'a' | b's' | b'v') => {
                if step[0] == b'r' {
                    return (i + 1) * 3 == bytes.len();
                }
            }
            _ => return false,
        }
    }
    false
}

#[test]
fn checked_plan_boundaries() {
    for valid in ["a00r00", "p00a00s01c00r02", "a00v00r01"] {
        assert!(valid_plan(valid.as_bytes()));
    }
    for invalid in [
        "",
        "r00",
        "a00s00r01",
        "p00a00s00r02",
        "p00p00a00r02",
        "a00r00r00",
        "a00c00r00",
        "a01r00",
        "a00r01",
        "a00r0x",
        "a00r00\n",
    ] {
        assert!(!valid_plan(invalid.as_bytes()), "{invalid}");
    }
    assert!(valid_plan(format!("{}r63", "a00".repeat(64)).as_bytes()));
    assert!(!valid_plan(format!("{}r64", "a00".repeat(65)).as_bytes()));
}

// The host ABI uses argc, argv and four immutable C strings. All data is
// module-local. Only the launcher is imported by the generated object.
pub fn emit(args: &[OsString]) -> Result<Vec<u8>, String> {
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
    let (digest, plan) = checked(args)?;
    let mut flags = settings::builder();
    flags.set("is_pic", "true").map_err(|e| e.to_string())?;
    let isa = native::builder()
        .map_err(|e| e.to_string())?
        .finish(settings::Flags::new(flags))
        .map_err(|e| e.to_string())?;
    let builder = ObjectBuilder::new(
        isa,
        "archive-session",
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
    sig.params.extend([AbiParam::new(ptr); 4]);
    let launch = module
        .declare_function("atto_native_launch_session", Linkage::Import, &sig)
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
    for text in ["archive_store", "session_blocking", &digest, &plan] {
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
