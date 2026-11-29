//! Real guest execution of the opt-in typed-emitter pilot. No source rewrites.
use atto_compiler::{check,lexer,parser,wasm};
use std::{io::Write,process::{Command,Stdio}};
fn run(bytes:&[u8],expected:i64,coverage:bool){
    let script=r#"
const fs=require('node:fs');
const [expected,mode]=process.argv.slice(1);
const module=new WebAssembly.Module(fs.readFileSync(0));
const e=new WebAssembly.Instance(module,{}).exports;
const getters=Object.keys(e).filter(k=>k.startsWith('__atto_cov_fn_'));
if (mode==='true') {
 if (getters.length!==2) throw Error('wrong counter inventory');
 if (WebAssembly.Module.customSections(module,'atto.coverage.functions.v1').length!==1) throw Error('missing map');
 for(const k of getters) if(typeof e[k]!=='function'||e[k]()!==0)throw Error('counter not private/zero');
} else if(getters.length||WebAssembly.Module.customSections(module,'atto.coverage.functions.v1').length)throw Error('coverage leaked into normal artifact');
for(let i=0;i<3;i++) if(e.main()!==BigInt(expected))throw Error('semantic divergence');
for(const k of getters) if(e[k]()!==3)throw Error('incorrect hit count: '+k);
if(e.panic_code.value!==0)throw Error('unexpected panic');
"#;
    let mut c=Command::new("node").arg("-e").arg(script).arg("--")
        .arg(expected.to_string()).arg(coverage.to_string())
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("Node required");
    c.stdin.take().unwrap().write_all(bytes).unwrap();
    let o=c.wait_with_output().unwrap();
    assert!(o.status.success(),"{}",String::from_utf8_lossy(&o.stderr));
}
#[test]
fn synchronous_functions_execute_with_static_counters_and_no_normal_probe_exports(){
    let source="fnc helper() -> int { return 42; } fnc main() -> int { return helper(); }";
    let p=parser::Parser::new(lexer::lex(source).unwrap()).parse_program().unwrap();
    let typed=check::check(&p).unwrap();
    let normal=wasm::emit(&typed);
    let cov=wasm::emit_function_coverage(&typed).unwrap();
    assert_eq!(normal,wasm::emit(&typed));
    assert_eq!(cov,wasm::emit_function_coverage(&typed).unwrap());
    run(&normal,42,false);run(&cov,42,true);
}
