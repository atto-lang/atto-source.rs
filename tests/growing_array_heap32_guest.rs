use atto_compiler::compile_growing_array_heap32_v1 as compile;
use std::io::Write;
use std::process::{Command,Stdio};

fn source(ops:&str)->String{
    format!("fnc index():int{{return 0;}} pub fnc main():void{{let mut Array<int> v = new Array<int>(); val int chosen=index(); {ops} return;}}")
}
fn run(ops:&str,js:&str){
    let bytes=compile(&source(ops)).unwrap();
    let prefix=r#"
const assert=require('node:assert/strict'),fs=require('node:fs');
const mod=new WebAssembly.Module(fs.readFileSync(0));
assert.deepEqual(WebAssembly.Module.exports(mod).map(x=>[x.name,x.kind]),[['main','function'],['__atto_sequence_run','function']]);
function instance(budget,callback){
 let out='', reentries=[], x;
 x=new WebAssembly.Instance(mod,{atto:{sequence_heap32_budget:budget,print_i64:n=>{out+=n.toString();if(callback)callback(x,reentries)},print_newline:()=>out+='\n'}}).exports;
 return {x,reentries,output:()=>out,clear:()=>out=''};
}
"#;
    let mut child=Command::new("node").args(["-e",&format!("{prefix}\n{js}")]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(&bytes).unwrap();
    let out=child.wait_with_output().unwrap();
    assert!(out.status.success(),"{}",String::from_utf8_lossy(&out.stderr));
}
#[test]
fn budget_and_capacity_guest_differential(){
    let ops=(0..16).map(|i|format!("v.add({}); stdio.println(v.size);",i*17)).collect::<Vec<_>>().join(" ");
    run(&ops,r#"
for(let budget=-1;budget<=249;budget++){
 const h=instance(budget);let expected='',cap=1,used=8,n=0,status=0;
 if(budget<8||budget>248)status=12;
 else for(;n<16;n++){if(n===cap){if(used+cap*16>budget){status=12;break}used+=cap*16;cap*=2}expected+=(n+1)+'\n'}
 for(let repeat=0;repeat<2;repeat++){assert.equal(h.x.main(),status);assert.equal(h.output(),expected);h.clear()}
}
console.log('GROWING_WASM_BUDGET_PASS 502');
"#);
}
#[test]
fn relocation_preserves_payload_and_full_width_bounds(){
    run("v.add(5); v.add(7); v.set(0,-9223372036854775808); v.add(9); stdio.println(v.get(chosen)); stdio.println(v.get(1)); stdio.println(v.get(2));",r#"
const h=instance(56);
for(let i=0;i<2;i++){assert.equal(h.x.main(),0);assert.equal(h.output(),'-9223372036854775808\n7\n9\n');h.clear()}
for(const index of [-1n,3n,4294967296n,9223372036854775807n,-9223372036854775808n]){
 assert.equal(h.x.__atto_sequence_run(index),10);assert.equal(h.output(),'');
}
assert.equal(h.x.main(),0);assert.equal(h.output(),'-9223372036854775808\n7\n9\n');
"#);
    run("stdio.println(v.get(chosen));",r#"const h=instance(8);assert.equal(h.x.main(),10);assert.equal(h.output(),'');assert.equal(h.x.main(),10);"#);
}
#[test]
fn reentry_and_throwing_host_fail_closed(){
    run("v.add(42); stdio.println(v.get(chosen));",r#"
const h=instance(8,(x,r)=>r.push(x.main(),x.__atto_sequence_run(0n)));
assert.equal(h.x.main(),0);assert.equal(h.output(),'42\n');assert.deepEqual(h.reentries,[12,12]);
const poison=instance(8,()=>{throw Error('host callback')});
assert.throws(()=>poison.x.main(),/host callback/);
assert.equal(poison.x.main(),12);assert.equal(poison.output(),'42');
"#);
    run(&"v.add(1);".repeat(17),r#"const h=instance(248);assert.equal(h.x.main(),12);assert.equal(h.x.main(),12);assert.equal(h.output(),'');"#);
}
#[test]
fn deny_aliases_and_unsupported_shapes(){
    for ops in ["v.add(true);","let mut Array<int> alias=v;","v.add(1); if true then v.add(2); fi","v.set(0,true);"]{
        assert!(compile(&source(ops)).is_err(),"{ops}");
    }
}
