use atto_compiler::compile;
use std::io::Write;
use std::process::{Command,Stdio};

fn guest(index:i64,ops:&str)->String {
    format!("fnc index(): int {{ return {index}; }} pub fnc main(): void {{ let mut Array<int> values = new Array<int>(); val int chosen = index(); {ops} return; }}")
}
fn execute(source:&str,expected:&str,panic:i32) {
    let bytes=compile(source).unwrap_or_else(|e|panic!("{source}: {e:?}"));
    let script=r#"
const assert=require('node:assert/strict'), fs=require('node:fs');
const module_=new WebAssembly.Module(fs.readFileSync(0));
assert.equal(WebAssembly.Module.exports(module_).some(x=>x.kind==='memory'),false);
let out='';
const x=new WebAssembly.Instance(module_,{atto:{print_i64:n=>out+=n.toString(),print_newline:()=>out+='\n'}}).exports;
const panic=Number(process.argv[2]);
if(panic){assert.throws(()=>x.main(),WebAssembly.RuntimeError);}else{assert.equal(x.main(),0n);}
assert.equal(x.panic_code.value,panic);
assert.equal(out,process.argv[1]);
"#;
    let mut child=Command::new("node").args(["-e",script,expected,&panic.to_string()])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(&bytes).unwrap();
    let output=child.wait_with_output().unwrap();
    assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));
}
#[test]
fn empty_owned_array_guest_executes_add_get_set_size() {
    for index in 0..3{
        let ops="stdio.println(values.size); values.add(5); values.add(7); values.add(9); stdio.println(values.size); stdio.println(values.get(chosen)); values.set(chosen,42); stdio.println(values.get(chosen));";
        execute(&guest(index,ops),&format!("0\n3\n{}\n42\n",[5,7,9][index as usize]),0);
    }
    let ops=format!("{} stdio.println(values.size); stdio.println(values.get(15));","values.add(42);".repeat(16));
    execute(&guest(0,&ops),"16\n42\n",0);
}
#[test]
fn empty_and_out_of_bounds_access_trap_before_effect() {
    execute(&guest(0,"stdio.println(values.get(chosen));"),"",10);
    execute(&guest(-1,"values.add(1); values.set(chosen,42); stdio.println(values.size);"),"",10);
    execute(&guest(4294967296,"values.add(1); stdio.println(values.get(chosen));"),"",10);
    execute(&guest(1,"values.add(1); stdio.println(values.get(chosen));"),"",10);
}
#[test]
fn growth_and_branches_beyond_the_closed_profile_use_the_ordinary_path() {
    // The fixture scalar-array-straight-line-adds runs these two programs.
    for ops in [&"values.add(1);".repeat(17),"values.add(1); if true then values.add(2); fi"] {
        compile(&guest(0,ops)).unwrap_or_else(|e|panic!("{ops}: {e:?}"));
    }
}
#[test]
fn a_value_of_another_type_is_a_type_error() {
    for ops in ["values.add(true);","values.add(1); values.set(0,true);"] {
        assert_eq!(compile(&guest(0,ops)).unwrap_err().code,"E_TYPE","{ops}");
    }
    assert!(compile(&guest(0,"values.add(1);").replace("new Array<int>()","new Array<bool>()")).is_err());
}
