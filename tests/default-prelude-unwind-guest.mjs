import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {mkdtemp,writeFile,readFile,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
const dir=await mkdtemp(join(tmpdir(),'atto-default-unwind-'));
const source=`
fnc f(x: int? ?? 42): int {
  defer (|int v| -> _ -> { stdio.println(v); })(7);
  match x over
    on None -> { return 0; }
    on Some(n) -> { return n; }
  end
}
fnc g(x?: int? ?? 42 ??= None): int {
  recover (|int v| -> |err, cursor| -> { stdio.println(v); return v; })(42);
  defer { stdio.println(8); };
  match x over
    on None -> { return 20; }
    on Some(n) -> { stdio.println(n); raise Error("recover"); }
  end
}
pub fnc main(): int {
  stdio.println(f(None));
  stdio.println(f(Some(5)));
  stdio.println(g());
  stdio.println(g(None));
  return g(Some(9));
}`;
try {
 const input=join(dir,'guest.atto'), output=join(dir,'guest.wasm');
 await writeFile(input,source);
 const r=spawnSync(process.env.ATTOC??'target/debug/attoc',[input,'-o',output],{encoding:'utf8',timeout:30000});
 assert.equal(r.status,0,r.stderr);
 const bytes=await readFile(output);
 assert(WebAssembly.validate(bytes));
 const mod=new WebAssembly.Module(bytes);
 let stdout='';
 const instance=new WebAssembly.Instance(mod,{atto:{
  print_i64:v=>{stdout+=String(v);},print_newline:()=>{stdout+='\n';},
 }});
 for(let i=0;i<3;i++){
  stdout='';
  assert.equal(instance.exports.main(),42n);
  assert.equal(instance.exports.panic_code.value,0);
  assert.equal(stdout,'7\n42\n7\n5\n8\n20\n42\n8\n42\n42\n9\n8\n42\n');
 }
 console.log('DEFAULT_PRELUDE_UNWIND_PASS calls=3');
}finally{await rm(dir,{recursive:true,force:true});}
