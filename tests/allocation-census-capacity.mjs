// Characterization of the current closed class bump allocator, not a future
// requirement that all Atto allocators retain objects. Actual guest execution.
import assert from "node:assert/strict";
import {createHash} from "node:crypto";
import {execFileSync} from "node:child_process";
import {mkdtempSync,readFileSync,writeFileSync,rmSync} from "node:fs";
import {join,resolve} from "node:path";
import {tmpdir} from "node:os";
const compiler=resolve(process.argv[2]??"target/debug/attoc");
const hash=bytes=>createHash("sha256").update(bytes).digest("hex");
const root=mkdtempSync(join(tmpdir(),"atto-alloc-capacity-"));
try {
 const src=join(root,"guest.atto"),wasm=join(root,"guest.wasm");
 function build(source){
  writeFileSync(src,source);
  const receipt=JSON.parse(execFileSync(compiler,["--allocation-census-v1",src],{encoding:"utf8",timeout:30000}));
  execFileSync(compiler,[src,"-o",wasm],{timeout:30000});
  const bytes=readFileSync(wasm);
  assert.equal(receipt.source_sha256,hash(Buffer.from(source)));
  assert.equal(receipt.guest_sha256,hash(bytes));
  assert.equal(receipt.scope,"straight-line-normal-completion");
  return {receipt,module:new WebAssembly.Module(bytes)};
 }
 const classSource="define class C as pub let int x = 21; end fnc make(): int { val c = new C(); return c.x; } pub fnc main(): int { return make()+make(); }";
 const {receipt,module}=build(classSource);
 assert.equal(receipt.allocated_bytes,16);
 assert.equal(receipt.occurrences.length,2);
 assert.deepEqual(receipt.occurrences.map(x=>x.bytes),[8,8]);
 const guest=new WebAssembly.Instance(module,{}).exports;
 assert.ok(guest.memory instanceof WebAssembly.Memory);
 const capacity=guest.memory.buffer.byteLength;
 assert.equal(capacity,16*65536);
 const view=new DataView(guest.memory.buffer);
 assert.equal(view.getBigInt64(0,true),0n);
 const iterations=capacity/16;
 for(let i=0;i<iterations;i++){
  assert.equal(guest.main(),42n);
  assert.equal(guest.panic_code.value,0);
  assert.equal(view.getBigInt64(i*16,true),21n);
  assert.equal(view.getBigInt64(i*16+8,true),21n);
  if(i+1<iterations)assert.equal(view.getBigInt64((i+1)*16,true),0n);
 }
 // The exact capacity is exhausted, not reclaimed. The rejected attempt
 // cannot change the existing object payload or grow the fixed memory.
 const before=hash(Buffer.from(guest.memory.buffer));
 for(let n=0;n<2;n++){
  assert.throws(()=>guest.main(),WebAssembly.RuntimeError);
  assert.equal(guest.panic_code.value,3);
  assert.equal(guest.memory.buffer.byteLength,capacity);
  assert.equal(hash(Buffer.from(guest.memory.buffer)),before);
 }
 const fresh=new WebAssembly.Instance(module,{}).exports;
 assert.equal(fresh.main(),42n);
 assert.equal(fresh.panic_code.value,0);
 // Zero-census scalar guest is physically memory-free in this profile.
 const scalar=build("fnc twice(int x): int { return x+x; } pub fnc main(): int { return twice(21); }");
 assert.equal(scalar.receipt.allocated_bytes,0);
 assert.equal(scalar.receipt.heap_enabled,false);
 const s=new WebAssembly.Instance(scalar.module,{}).exports;
 assert.equal(s.memory,undefined);
 for(let i=0;i<1024;i++)assert.equal(s.main(),42n);
 console.log("ALLOC_CAPACITY_PASS "+JSON.stringify({scope:"current_bump_allocator_characterization",source_sha256:receipt.source_sha256,guest_sha256:receipt.guest_sha256,bytes_per_call:16,capacity,successful_calls:iterations,observed_objects:iterations*2,exhaustion_traps:2,fresh_instance:1,scalar_calls:1024,reclamation:false}));
} finally {rmSync(root,{recursive:true,force:true});}
