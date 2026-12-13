// Structural guest-allocation gate, not a physical engine-stack/GC claim.
import assert from 'node:assert/strict';
import {mkdtemp, readFile, writeFile, rm} from 'node:fs/promises';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
const header=[0,97,115,109,1,0,0,0];
function verify(bytes) {
  assert(WebAssembly.validate(bytes),'invalid Wasm');
  let p=8;
  const seen=new Set();
  while(p<bytes.length) {
    const id=bytes[p++];
    assert([0,1,3,6,7,10,13].includes(id),'forbidden section '+id);
    if(id!==0){assert(!seen.has(id),'duplicate section');seen.add(id);}
    let size=0,b=0;
    for(let i=0;i<5;i++) {
      assert(p<bytes.length,'truncated size');b=bytes[p++];
      assert(i!==4||b<=15,'size overflow');size+=(b&127)*2**(7*i);
      if(!(b&128))break;
    }
    assert(!(b&128)&&size<=bytes.length-p,'invalid section extent');p+=size;
  }
  const mod=new WebAssembly.Module(bytes);
  assert.deepEqual(WebAssembly.Module.imports(mod),[]);
  assert(!WebAssembly.Module.exports(mod).some(e=>e.kind==='memory'||e.kind==='table'));
  return mod;
}
// Independent valid-module controls: hidden memory/table/imports are disallowed
// even when they are not exported or used by main. Custom section payloads
// are not parsed as instructions or sections.
function controls(){
  verify(Uint8Array.from(header));
  verify(Uint8Array.from([...header,0,3,0,5,4]));
  const forbidden=[
    [5,3,1,0,1], // internal memory
    [4,4,1,0x70,0,1], // internal table
    [2,8,1,1,120,1,121,2,0,1], // imported memory
  ];
  for(const section of forbidden){
    const b=Uint8Array.from([...header,...section]);
    assert(WebAssembly.validate(b),'negative control must itself be valid');
    assert.throws(()=>verify(b),/forbidden section/);
  }
  assert.throws(()=>verify(Uint8Array.from([...header,5,128])),/invalid Wasm/);
  console.log('MEMORYLESS_GATE_SELFTEST positive=2 negative=4');
}
controls();
if(!process.argv.includes('--self-test')) {
  const compiler=process.env.ATTOC||'target/debug/attoc';
  const dir=await mkdtemp(join(tmpdir(),'atto-cleanup-memoryless-'));
  try {
    const cases=[
      ['plain','pub fnc main(): int { defer { let int ignored = 7; }; return 42; }',42n],
      ['captured','pub fnc main(): int { defer (|int v| -> || -> { let int ignored = v; })(7); return 42; }',42n],
      ['nested','fnc f(int x): int { defer (|int v| -> || -> { let int ignored = v; })(x); return x; } pub fnc main(): int { defer { let int ignored = 5; }; return f(42); }',42n],
      ['early','fnc f(bool early): int { defer { let int ignored = 1; }; if early then return 42; fi defer { let int ignored = 2; }; return 7; } pub fnc main(): int { return f(true); }',42n],
    ];
    for(const [name,src,expected] of cases){
      const input=join(dir,name+'.atto'),output=join(dir,name+'.wasm');
      await writeFile(input,src);
      const built=spawnSync(compiler,[input,'-o',output],{encoding:'utf8',timeout:30000});
      assert.ifError(built.error);assert.equal(built.signal,null);assert.equal(built.status,0,built.stderr);
      const mod=verify(await readFile(output));
      const guest=new WebAssembly.Instance(mod,{});
      for(let i=0;i<3;i++){assert.equal(guest.exports.main(),expected,name);assert.equal(guest.exports.panic_code.value,0,name);}
      console.log('PASS memoryless cleanup guest:',name);
    }
  }finally{await rm(dir,{recursive:true,force:true});}
}
