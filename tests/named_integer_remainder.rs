//! Source-level named integer remainder admission and real emitted Wasm/ESM regressions.
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn named_remainder_runtime() {
    let cases = [
        ("Integer.rem(-7, 3)", "-1", 0),
        ("Integer.mod(-7, -3)", "2", 0),
        ("Integer.rem(-9223372036854775808, -1)", "0", 0),
        ("Integer.mod(-1, -9223372036854775808)", "9223372036854775807", 0),
        ("Integer.rem(1, 0)", "", 2),
        ("Integer.mod(9223372036854775807 + 1, 0)", "", 1),
        ("Integer.rem(Integer.mod(-7, 3), 3)", "2", 0),
        ("Integer.rem(1, 0) + 1", "", 2),
        ("Integer.rem(-1, -9223372036854775808)", "-1", 0),
        ("Integer.mod(-9223372036854775808, -9223372036854775808)", "0", 0),
        ("Integer.mod(1, 9223372036854775807 + 1)", "", 1),
        ("Integer.rem(Integer.mod(1, 0), 9223372036854775807 + 1)", "", 2),
        ("Integer.mod(9223372036854775807 + 1, Integer.rem(1, 0))", "", 1),
        ("Integer.mod(Integer.rem(-7, 3), -3)", "2", 0),
    ];
    let runner = r#"
const fs=require('node:fs');
const bytes=fs.readFileSync(0);
if(!WebAssembly.validate(bytes))throw Error('invalid wasm');
const mod=new WebAssembly.Module(bytes);
if(WebAssembly.Module.imports(mod).length!==0)throw Error('unexpected imports');
const {main,panic_code}=new WebAssembly.Instance(mod,{}).exports;
if(panic_code.value!==0)throw Error('dirty initial panic');
let result,failed=false;
try{result=main()}catch(e){if(!(e instanceof WebAssembly.RuntimeError))throw e;failed=true}
const code=Number(process.argv[2]);
if(panic_code.value!==code||failed!==(code!==0))throw Error('wrong fault '+panic_code.value);
if(!failed&&(typeof result!=='bigint'||String(result)!==process.argv[1]))throw Error('wrong i64 result '+result);
"#;
    let js_runner = r#"
const fs=require('node:fs');
const source=fs.readFileSync(0);
(async()=>{
 const mod=await import('data:text/javascript;base64,'+source.toString('base64'));
 const {main,panic_code}=mod.instantiate({}).exports;
 if(panic_code.value!==0)throw Error('dirty initial panic');
 let result,failed=false;
 const code=Number(process.argv[2]);
 try{result=main()}catch(e){if(!(e instanceof Error)||e.message!=='E_PANIC:'+code)throw e;failed=true}
 if(panic_code.value!==code||failed!==(code!==0))throw Error('wrong fault '+panic_code.value);
 if(!failed&&(typeof result!=='bigint'||String(result)!==process.argv[1]))throw Error('wrong i64 result '+result);
})().catch(e=>{console.error(e);process.exitCode=1});
"#;
    for (expr, expected, panic) in cases {
        let source=format!("pub fnc main(): int {{ return {expr}; }}");
        let wasm=atto_compiler::compile(&source).unwrap_or_else(|e| panic!("{source}: {e}"));
        assert_eq!(wasm,atto_compiler::compile(&source).expect("deterministic compiler"));
        let mut child=Command::new("node").args(["-e",runner,"--",expected,&panic.to_string()])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("node");
        child.stdin.take().unwrap().write_all(&wasm).unwrap();
        let output=child.wait_with_output().unwrap();
        assert!(output.status.success(), "{source}: {}",String::from_utf8_lossy(&output.stderr));
        let js=atto_compiler::compile_js(&source).unwrap_or_else(|e| panic!("{source}: {e}"));
        assert_eq!(js,atto_compiler::compile_js(&source).expect("deterministic ESM compiler"));
        let mut child=Command::new("node").args(["-e",js_runner,"--",expected,&panic.to_string()])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("node");
        child.stdin.take().unwrap().write_all(js.as_bytes()).unwrap();
        let output=child.wait_with_output().unwrap();
        assert!(output.status.success(), "ESM {source}: {}",String::from_utf8_lossy(&output.stderr));
    }
}

#[test]
fn named_remainder_admission_fails_closed() {
    for source in [
        "pub fnc main(): int { return Integer.rem(true, 1); }",
        "pub fnc main(): int { return Integer.mod(1, true); }",
        "pub fnc main(): int { return Integer.rem(1); }",
        "pub fnc main(): int { return Integer.mod(1, 2, 3); }",
        "pub fnc main(): int { return Unknown.rem(1, 2); }",
        "pub fnc main(): int { return 7 % 3; }",
        "pub fnc main(): int { const Integer = 7; return Integer.rem(1, 2); }",
        "fnc Integer(): int { return 1; } pub fnc main(): int { return Integer.mod(1, 2); }",
    ] {
        assert!(atto_compiler::compile(source).is_err(), "invalid Wasm source admitted: {source}");
        assert!(atto_compiler::compile_js(source).is_err(), "invalid ESM source admitted: {source}");
    }
}
