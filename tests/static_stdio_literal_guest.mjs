// Real native attoc -> guest Wasm, with exact output and fail-closed tests.
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {mkdtempSync,writeFileSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
const dir=mkdtempSync(join(tmpdir(),'atto-static-stdio-'));
const compiler=process.env.ATTOC||'target/release/attoc';
const decode=new TextDecoder('utf-8',{fatal:true});
const compile=source=>{
  const f=join(dir,'case.atto');writeFileSync(f,source);
  return spawnSync(compiler,[f],{maxBuffer:2<<20});
};
const wrap=body=>'pub fnc main(): int { '+body+' return 7; }';
try {
  const body='stdio.print("a",42,true);stdio.println("a",42,true);stdio.log("a",42,true);stdio.print();stdio.print("");stdio.print("","");stdio.println();stdio.log();stdio.log("a","","b");stdio.log(-9223372036854775808,9223372036854775807);';
  const r=compile(wrap(body));assert.equal(r.status,0,r.stderr.toString());
  assert.ok(WebAssembly.validate(r.stdout));
  const mod=new WebAssembly.Module(r.stdout);
  assert.deepEqual(WebAssembly.Module.imports(mod).map(i=>i.module+'.'+i.name),['atto.print_str']);
  const records=[];let instance;
  instance=new WebAssembly.Instance(mod,{atto:{print_str(ptr,len){records.push(decode.decode(new Uint8Array(instance.exports.memory.buffer,ptr,len)))}}});
  assert.equal(instance.exports.main(),7n);
  assert.deepEqual(records,['a42true','a42true\n','a 42 true\n','\n','\n','a  b\n','-9223372036854775808 9223372036854775807\n']);
  for(const src of [wrap('stdio.log(1+2);'),wrap('stdio.log('+Array(33).fill('1').join(',')+');'),'pub pure fnc main(): int { stdio.log("a","b"); return 7; }']){
    const n=compile(src);assert.equal(n.status,1,n.stderr.toString());assert.equal(n.stdout.length,0);
  }
  console.log('PASS actual Wasm guest: 7 nonempty record calls; 3 empty prints suppressed, 3 negative programs');
} finally {rmSync(dir,{recursive:true,force:true});}
