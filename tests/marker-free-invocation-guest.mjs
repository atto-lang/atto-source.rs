import assert from 'node:assert/strict';
import {mkdtemp,writeFile,readFile,rm,access} from 'node:fs/promises';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
const compiler=process.env.ATTOC;
assert.ok(compiler,'explicit compiler path required');
const dir=await mkdtemp(join(tmpdir(),'marker-free-call-'));
const prefix='fnc combine(int a, int b): int { return a*10+b; } pub fnc main(): int { ';
const source=body=>prefix+body+' }\n';
async function compile(body,id) {
 const src=join(dir,id+'.atto'),out=join(dir,id+'.wasm');
 await writeFile(src,source(body));
 const r=spawnSync(compiler,[src,'-o',out],{encoding:'utf8',timeout:30000});
 assert.equal(r.error,undefined);
 assert.equal(r.signal,null);
 return {r,out};
}
async function positive(body,id) {
 const {r,out}=await compile(body,id);
 assert.equal(r.status,0,r.stderr);
 const bytes=await readFile(out);
 assert.ok(WebAssembly.validate(bytes));
 const mod=await WebAssembly.compile(bytes);
 assert.deepEqual(WebAssembly.Module.imports(mod),[]);
 const instance=await WebAssembly.instantiate(mod,{});
 assert.equal(instance.exports.main(),42n,body);
 assert.equal(instance.exports.panic_code.value,0);
 return bytes;
}
const pairs=[
 ['return combine(4,2);','return combine 4,2;'],
 ['return combine(4,2);','return combine\n4,\n2;'],
 ['return combine(4,2);','return (combine 4,2);'],
 ['return combine(4,1)+1;','return (combine 4,1)+1;'],
 ['const x = combine(4,2); return x;','const x = combine 4,2; return x;'],
 ['return combine(4,2);','return combine /* ; */ 4,2;'],
 ['return combine(4,2);','return combine 4, /* ; */ 2;']
];
const negatives=[
 ['return combine 4,2','E_SYNTAX'],
 ['return combine 4,2 /* ; */','E_SYNTAX'],
 ['return combine 4,2\nreturn 0;','E_SYNTAX'],
 ['return combine 4,,2;','E_SYNTAX']
];
try {
 for(const [i,[ordinary,bare]] of pairs.entries()){
  const expected=await positive(ordinary,'control'+i);
  const actual=await positive(bare,'candidate'+i);
  assert.deepEqual(actual,expected,'non-equivalent guest bytes: '+bare);
 }
 for(const [i,[body,diagnostic]] of negatives.entries()){
  const {r,out}=await compile(body,'negative'+i);
  assert.equal(r.status,1,r.stderr);
  assert.ok(r.stderr.includes(diagnostic),r.stderr);
  await assert.rejects(access(out),e=>e.code==='ENOENT');
 }
 console.log('MARKER_FREE_GUEST_PASS pairs='+pairs.length+' negatives='+negatives.length);
} finally {await rm(dir,{recursive:true,force:true});}
