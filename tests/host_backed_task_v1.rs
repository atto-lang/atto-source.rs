use atto_compiler::{compile,compile_host_backed_task_v1};
use std::{io::Write,process::{Command,Stdio}};
#[test]
fn real_imported_task_frame_and_legacy_profile(){
 let s="pub susp fnc main(): int { val n = 40; await sleeper(1ms); return n + 2; }";
 let b=compile_host_backed_task_v1(s).unwrap();
 assert_eq!(b,compile_host_backed_task_v1(s).unwrap());
 assert_ne!(b,compile(s).unwrap());
 let driver=r#"
const a=require('node:assert/strict'),m=new WebAssembly.Module(require('node:fs').readFileSync(0));
a.deepEqual(WebAssembly.Module.imports(m),[{module:'atto',name:'task_backing_memory',kind:'memory'}]);
a(!WebAssembly.Module.exports(m).some(x=>x.name==='memory'));
a.deepEqual([...new Uint8Array(WebAssembly.Module.customSections(m,'atto.task.host_backing.v1')[0])],[1]);
for(let i=0;i<128;i++){
 const memory=new WebAssembly.Memory({initial:16,maximum:16});
 const x=new WebAssembly.Instance(m,{atto:{task_backing_memory:memory}}).exports;
 const h=x.atto_task_main();a.equal(x.atto_task_resume(h,0n),5);a.equal(x.atto_task_request(h),1n);
 const p=Number(h&0xffffffffn),v=new DataView(memory.buffer);
 a.equal(v.getBigInt64(p+40,true),40n);
 if(i%2){a.equal(x.atto_task_resume(h,0n),0);a.equal(x.atto_task_result(h),42n);}
 x.atto_task_close(h);
 a(new Uint8Array(memory.buffer,p+40,512).every(x=>x===0));
}
a.throws(()=>new WebAssembly.Instance(m,{atto:{task_backing_memory:new WebAssembly.Memory({initial:15,maximum:16})}}),WebAssembly.LinkError);
a.throws(()=>new WebAssembly.Instance(m,{atto:{task_backing_memory:new WebAssembly.Memory({initial:16,maximum:17})}}),WebAssembly.LinkError);
console.log('REAL_HOST_TASK_FRAME_PASS histories=128');
"#;
 let mut c=Command::new("node").args(["-e",driver]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
 c.stdin.take().unwrap().write_all(&b).unwrap();
 let o=c.wait_with_output().unwrap();assert!(o.status.success(),"{}",String::from_utf8_lossy(&o.stderr));println!("{}",String::from_utf8_lossy(&o.stdout));
}
#[test]
fn closed_profile_rejects_other_lanes(){
 for s in ["pub fnc main(): int { return 42; }",
 "pub susp fnc main(): int { stdio.println(42); await sleeper(1ms); return 42; }",
 "susp fnc child(): int { await sleeper(1ms); return 42; } pub susp fnc main(): int { return await child(); }",
 "pub susp fnc main(): int { val t = task { return 42; }; return await t; }"]{
  assert!(compile_host_backed_task_v1(s).is_err(),"{s}");
 }
}
