// Exact binary size accounting and ABI/output comparison; no mock compiler.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {createHash} from 'node:crypto';
const [baseline,...candidates]=process.argv.slice(2);
assert.ok(baseline && candidates.length,'usage: node tests/browser-size-qualification.mjs FULL.wasm CANDIDATE.wasm ...');
const sha=b=>createHash('sha256').update(b).digest('hex');
const budget=1048576;
function inspect(path){
 const bytes=readFileSync(path);
 assert.ok(WebAssembly.validate(bytes),path+' invalid compiler Wasm');
 let i=8; const sections=[]; let codeBodies=0, codeBytes=0;
 function leb(end=bytes.length){
   let n=0;
   for(let k=0;k<5;k++){
     assert.ok(i<end,'truncated section integer');
     const b=bytes[i++]; n+=(b&127)*2**(7*k);
     if(!(b&128)){assert.ok(n<=0xffffffff);return n;}
   }
   throw Error('invalid section integer');
 }
 while(i<bytes.length){
   const start=i,id=bytes[i++],n=leb(),end=i+n;
   assert.ok(end<=bytes.length,'section exceeds module');
   let label=String(id);
   if(id===0){const len=leb(end); assert.ok(i+len<=end); label='custom:'+bytes.subarray(i,i+len).toString('utf8');}
   if(id===10){codeBodies=leb(end);for(let j=0;j<codeBodies;j++){const len=leb(end);assert.ok(i+len<=end);codeBytes+=len;i+=len;}assert.equal(i,end);}
   i=end;sections.push({id,label,bytes:end-start});
 }
 assert.equal(sections.reduce((a,s)=>a+s.bytes,8),bytes.length);
 const mod=new WebAssembly.Module(bytes);
 const imports=WebAssembly.Module.imports(mod);
 assert.deepEqual(imports,[],'compiler must stay import-free');
 const exports=WebAssembly.Module.exports(mod).sort((a,b)=>a.name.localeCompare(b.name));
 const e=new WebAssembly.Instance(mod,{}).exports;
 assert.equal(e.abi_version(),2);
 for(const name of ['compile','compile_strict_i64','compile_js','compile_index_facts_v1','compile_project_v1','input_ptr','input_capacity','result_ptr','result_length','error_ptr','error_line_number','error_column_number'])assert.equal(typeof e[name],'function',name);
 assert.ok(e.memory instanceof WebAssembly.Memory);
 return {e,metrics:{path,bytes:bytes.length,sha256:sha(bytes),sections,codeBodies,codeBytes,exports,budget,withinBudget:bytes.length<=budget}};
}
function call(e,mode,source,unit=''){
 const a=Buffer.isBuffer(source)?source:Buffer.from(source),b=Buffer.from(unit);
 assert.ok(a.length+b.length<=e.input_capacity());
 new Uint8Array(e.memory.buffer,e.input_ptr(),a.length+b.length).set(Buffer.concat([a,b]));
 const status=mode==='compile_index_facts_v1'?e[mode](a.length,b.length):e[mode](a.length);
 assert.ok(status===0||status===1);
 const bytes=Buffer.from(new Uint8Array(e.memory.buffer,e.result_ptr(),e.result_length()));
 const error=Buffer.from(new Uint8Array(e.memory.buffer,e.error_ptr(),512));
 const nul=error.indexOf(0);assert.ok(nul>=0);
 if(status===1){assert.equal(bytes.length,0);assert.match(error.subarray(0,nul).toString(),/E_[A-Z0-9_]+/);}
 return {status,bytes,error:error.subarray(0,nul),line:e.error_line_number(),col:e.error_column_number()};
}
const scalar='pub fnc main(): int { return 40 + 2; }';
const bad='pub fnc main(): int { return missing; }';
function project(files,entry=0){
 const header=Buffer.alloc(8);header.write('ATP1');header.writeUInt16LE(files.length,4);header.writeUInt16LE(entry,6);
 return Buffer.concat([header,...files.flatMap(([name,src])=>{
   const p=Buffer.from(name),b=Buffer.from(src),h=Buffer.alloc(6);
   h.writeUInt16LE(p.length);h.writeUInt32LE(b.length,2);return [h,p,b];
 })]);
}
const projectFiles=[
 ['main.atto','use namespace demo; import * as math from "./math.atto"; pub fnc main(): int { return math.double(21); }'],
 ['math.atto','use namespace math; pub fnc double(int x): int { return x+x; }'],
];
const cases=[
 ['compile_project_v1',project(projectFiles),'',0],
 ['compile_project_v1',project(projectFiles.slice(0,1)),'',1],
 ['compile_project_v1',project([...projectFiles,projectFiles[0]]),'',1],
 ['compile_project_v1',project(projectFiles),'',0],
 ['compile',scalar, '',0],
 ['compile',bad,'',1],
 ['compile',Buffer.from([0xff]),'',1],
 ['compile',readFileSync(new URL('./fixtures/pass/pointer-local-multiple.atto',import.meta.url)),'',0],
 ['compile',readFileSync(new URL('./fixtures/fail/pointer-local-multiple-alias.atto',import.meta.url)),'',1],
 ['compile_js',scalar,'',0],
 ['compile_js',bad,'',1],
 ['compile_index_facts_v1',scalar,'src/main.atto',0],
 ['compile_index_facts_v1',scalar,'../main.atto',1],
 ['compile_strict_i64',scalar,'',1],
 ['compile_strict_i64','type Bounded = int where self >= 1 and self <= 42; pub fnc main() -> int { let Bounded x=1; while x<42 { x=x+1; } return x; }','',0],
 ['compile_strict_i64','type Bounded = int where self >= 1 and self <= 42; pub fnc main() -> int { let int x=1; x=0; return 42/x; }','',1],
 ['compile',scalar,'',0],
];
const full=inspect(baseline);
console.log(JSON.stringify(full.metrics));
for(const file of candidates){
 const other=inspect(file);
 assert.deepEqual(other.metrics.exports,full.metrics.exports,'complete export ABI changed');
 assert.equal(other.e.input_capacity(),full.e.input_capacity());
 const seen={};
 for(const [mode,source,unit,expected] of cases){
   const a=call(full.e,mode,source,unit),b=call(other.e,mode,source,unit);
   if(expected!==null)assert.equal(a.status,expected,mode);
   assert.deepEqual(b,a,mode+' output/diagnostic changed');
   if(a.status===0&&(mode==='compile'||mode==='compile_strict_i64'||mode==='compile_project_v1'))assert.ok(WebAssembly.validate(a.bytes));
   if(a.status===0&&(mode==='compile_strict_i64'||mode==='compile_project_v1')){
     for(const result of [a,b]){
       const guest=new WebAssembly.Instance(new WebAssembly.Module(result.bytes),{}).exports;
       assert.equal(guest.main(),42n);assert.equal(guest.panic_code.value,0);
     }
   }
   seen[mode]=(seen[mode]||0)+1;
 }
 console.log(JSON.stringify({...other.metrics,deltaBytes:other.metrics.bytes-full.metrics.bytes,comparisons:seen}));
}
console.log('SIZE_EVIDENCE_ONLY: exact size and selected ABI comparisons; distribution gate remains independent.');
