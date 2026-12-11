// Actual compiler-to-Wasm qualification, not host GC or native AOT proof.
import assert from 'node:assert/strict';
import {mkdtemp, readFile, writeFile, rm, stat} from 'node:fs/promises';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
const compiler = process.env.ATTOC || 'target/debug/attoc';
const min = -(1n << 63n), max = (1n << 63n) - 1n;
const offsets = [0n, 1n, 7n, 31n, 63n, 64n, 95n, 127n];
const groups = [-130n, -64n, -1n, 0n, 61n, 127n, min, max-127n]
  .map(lo => offsets.map(d => lo+d));
groups.push([min, -128n, -64n, 0n, 64n, 128n, 256n, max]); // sparse fallback
const dir = await mkdtemp(join(tmpdir(),'atto-mask-guest-'));
let positive=0, negative=0;
try {
  function source(labels, x, form, priority=false) {
    const predicate=priority?'case v >= 0: return 23; ':'';
    const body=predicate+'case '+labels.join(', ')+': return 42; default: return 17;';
    const stmt=form?'switch v over { '+body+' }':'do switch v over '+body+' end;';
    return '@noalloc\n@nocopy\nfnc classify(int v):int { '+stmt+' } pub fnc main():int { return classify('+x+'); }';
  }
  async function execute(src, expected) {
    const input=join(dir,'input.atto'), output=join(dir,'output.wasm');
    await rm(output,{force:true}); await writeFile(input,src);
    const built=spawnSync(compiler,[input,'-o',output],{encoding:'utf8',timeout:30000});
    assert.ifError(built.error); assert.equal(built.signal,null);
    if(expected===null) {
      assert.equal(built.status,1,built.stderr);
      await assert.rejects(stat(output),{code:'ENOENT'});
      negative++; return;
    }
    assert.equal(built.status,0,built.stderr);
    const bytes=await readFile(output);
    assert.ok(WebAssembly.validate(bytes));
    let p=8;
    while(p<bytes.length) {
      const id=bytes[p++]; assert([0,1,3,6,7,10].includes(id),'unexpected section '+id);
      let size=0,shift=0,b;
      do { assert(p<bytes.length&&shift<=28); b=bytes[p++];size+=(b&127)*2**shift;shift+=7; } while(b&128);
      assert(size<=bytes.length-p);p+=size;
    }
    assert.equal(p,bytes.length);
    const mod=new WebAssembly.Module(bytes);
    assert.deepEqual(WebAssembly.Module.imports(mod),[]);
    assert(!WebAssembly.Module.exports(mod).some(e=>e.kind==='memory'||e.kind==='table'));
    const guest=new WebAssembly.Instance(mod,{});
    assert.equal(guest.exports.main(),expected,src);
    assert.equal(guest.exports.panic_code.value,0);
    positive++;
  }
  for(const [i,labels] of groups.entries()) {
    const lo=labels[0],hi=labels.at(-1);
    const probes=[...new Set([...labels,lo+2n,lo+62n,lo+65n,lo-1n,hi+1n,lo-128n,hi+128n,min,max])]
      .filter(x=>x>=min&&x<=max);
    for(const x of probes) await execute(source(labels,x,i%2),labels.includes(x)?42n:17n);
  }
  await execute(source(groups[4],61n,0,true),23n);
  await execute(source(groups[0],-130n,1,true),42n);
  await execute(source([...groups[3],groups[3][0]],0n,0),null);
  await execute(source([...groups[3],max+1n],0n,1),null);
  assert.equal(positive,143); assert.equal(negative,2);
  console.log('NOALLOC_MASK_GUEST_PASS positive='+positive+' negative='+negative);
}finally{await rm(dir,{recursive:true,force:true});}
