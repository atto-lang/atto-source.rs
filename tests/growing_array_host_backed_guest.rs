use atto_compiler::{compile_growing_array_host_backed_v1 as compile,compile_growing_array_heap32_v1 as old};
use std::{io::Write,process::{Command,Stdio}};
#[test]
fn emitted_guest_uses_exact_host_page_and_preserves_private_profile(){
 let source="fnc index():int{return 0;} pub fnc main():void{let mut Array<int> v = new Array<int>(); val int chosen=index(); v.add(5); v.add(7); v.set(0,-9223372036854775808); v.add(9); stdio.println(v.get(chosen)); stdio.println(v.get(1)); return;}";
 let bytes=compile(source).unwrap();let prior=old(source).unwrap();
 let js=r#"
const assert=require('node:assert/strict'),fs=require('node:fs');
const input=fs.readFileSync(0),n=input.readUInt32LE(0),mod=new WebAssembly.Module(input.subarray(4,4+n)),old=new WebAssembly.Module(input.subarray(4+n));
assert.deepEqual(WebAssembly.Module.imports(mod).map(x=>[x.module,x.name,x.kind]),[['atto','print_i64','function'],['atto','print_newline','function'],['atto','sequence_heap32_budget','global'],['atto','sequence_heap32_memory','memory']]);
assert.equal(WebAssembly.Module.imports(old).filter(x=>x.kind==='memory').length,0);
assert.deepEqual(WebAssembly.Module.exports(mod).map(x=>[x.name,x.kind]),[['main','function'],['__atto_sequence_run','function']]);
let runs=0;
for(const budget of [8,23,24,55,56,248])for(const index of [-1n,0n,1n,4294967296n]){
 const memory=new WebAssembly.Memory({initial:1,maximum:1}),view=new Uint8Array(memory.buffer);
 let out=[],observed=false;
 const x=new WebAssembly.Instance(mod,{atto:{sequence_heap32_budget:budget,sequence_heap32_memory:memory,print_i64(v){out.push(v);observed ||= view.some(b=>b!==0)},print_newline(){}}}).exports;
 for(let repeat=0;repeat<2;repeat++){
  const status=x.__atto_sequence_run(index);
  const want=budget<56?12:(index<0n||index>=3n)?10:0;
  assert.equal(status,want);assert.deepEqual(out,want===0?[index===0n?-9223372036854775808n:7n,7n]:[]);
  if(want===0)assert(observed);
  assert(view.every(b=>b===0),'guest failed to scrub actual imported page');
  out=[];observed=false;runs++;
 }
}
assert.throws(()=>new WebAssembly.Instance(mod,{atto:{sequence_heap32_budget:56,print_i64(){},print_newline(){}}}));
console.log('HOST_BACKED_GUEST_PASS runs='+runs);
"#;
 let mut child=Command::new("node").args(["-e",js]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
 {let mut input=child.stdin.take().unwrap();input.write_all(&(bytes.len() as u32).to_le_bytes()).unwrap();input.write_all(&bytes).unwrap();input.write_all(&prior).unwrap();}
 let result=child.wait_with_output().unwrap();assert!(result.status.success(),"{}",String::from_utf8_lossy(&result.stderr));
 assert_eq!(String::from_utf8(result.stdout).unwrap().trim(),"HOST_BACKED_GUEST_PASS runs=48");
 println!("HOST_BACKED_GUEST_PASS runs=48");
}
