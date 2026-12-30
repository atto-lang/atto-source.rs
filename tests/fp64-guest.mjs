import assert from 'node:assert/strict';
import {appendFileSync,writeFileSync,readFileSync,rmSync,existsSync} from 'node:fs';
import {pathToFileURL} from 'node:url';
import {join,resolve} from 'node:path';
import {spawnSync} from 'node:child_process';
const batch=process.env.ATTO_FP64_EXPORT;
assert.ok([batch,process.env.ATTO_JS,process.env.ATTO_LLVM].filter(Boolean).length<=1);
let seq=0;
export const backend=batch?'EXPORT':process.env.ATTO_JS?'JS':process.env.ATTO_LLVM?'LLVM':'WASM';
const js=backend==='JS'?await import(pathToFileURL(resolve(process.env.ATTO_JS)).href):null;
const native=backend==='LLVM';
const compiler=resolve(process.env.ATTO_LLVM||process.env.ATTOC||'target/debug/attoc');
export function runGuest(dir,source,expected,diagnostic){
 if(batch){
   const file=process.pid+'-'+seq++ +'.atto';
   writeFileSync(join(batch,file),source,{flag:'wx'});
   appendFileSync(join(batch,'cases.tsv'),file+'\t'+(diagnostic??expected)+'\n');
   return;
 }
 if(js){
   if(diagnostic){
     assert.throws(()=>js.compileBoundedFP64(source),e=>e instanceof SyntaxError&&e.message.includes(diagnostic));
     return;
   }
   const code=js.compileBoundedFP64(source);
   assert.match(code,/new Float64Array/);
   const file=join(dir,'guest.mjs');
   writeFileSync(file,code+'\nconsole.log(String(main()));\n');
   const result=spawnSync(process.execPath,[file],{encoding:'utf8',timeout:5000});
   assert.ifError(result.error);assert.equal(result.status,0,result.stderr);
   assert.equal(result.stdout,String(expected)+'\n');
   return;
 }
 const input=join(dir,'guest.atto'),out=join(dir,native?'guest.ll':'guest.wasm');
 writeFileSync(input,source);rmSync(out,{force:true});
 const p=spawnSync(compiler,[input,'-o',out,...(native?['--emit-llvm']:[])],{encoding:'utf8',timeout:30000});
 assert.ifError(p.error);assert.equal(p.signal,null);
 if(diagnostic){
   assert.notEqual(p.status,0,p.stderr);assert.ok(p.stderr.includes(diagnostic),p.stderr);
   assert.ok(!existsSync(out));return;
 }
 assert.equal(p.status,0,p.stderr);
 if(native){
   const ir=readFileSync(out,'utf8');
   assert.match(ir,/alloca \[\d+ x double\]/);
   assert.doesNotMatch(ir,/\bfast\b/);
   for(const opt of ['-O0','-O2']){
     const exe=join(dir,'native');
     rmSync(exe,{force:true});
     const cc=spawnSync('clang',[opt,'-Wno-override-module',out,'-o',exe],{encoding:'utf8',timeout:30000});
     assert.ifError(cc.error);assert.equal(cc.status,0,cc.stderr);
     const result=spawnSync(exe,[],{encoding:'utf8',timeout:5000});
     assert.ifError(result.error);assert.equal(result.signal,null);
     assert.equal(result.status,expected,result.stderr);
   }
   return;
 }
 const bytes=readFileSync(out);assert.ok(WebAssembly.validate(bytes));
 const mod=new WebAssembly.Module(bytes);assert.deepEqual(WebAssembly.Module.imports(mod),[]);
 const guest=new WebAssembly.Instance(mod,{});assert.equal(guest.exports.main(),BigInt(expected));
 if(guest.exports.panic_code)assert.equal(guest.exports.panic_code.value,0);
}
