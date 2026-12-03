// Compiler-generated Wasm, external signed input; backend-internal test ABI.
import assert from 'node:assert/strict';
import {readFileSync,existsSync,mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
const [compilerArg,fixtureArg]=process.argv.slice(2);
assert.ok(compilerArg&&fixtureArg);
const compiler=resolve(compilerArg),root=resolve(fixtureArg);
const manifest=JSON.parse(readFileSync(join(root,'manifest.json'),'utf8'));
const inputs=[...Array.from({length:41},(_,i)=>BigInt(i-20)),-9223372036854775808n,-4294967296n,-2147483649n,-256n,255n,256n,2147483648n,4294967296n,9223372036854775807n];
const dir=mkdtempSync(join(tmpdir(),'atto-sequence-runtime-'));
let accepted=0,rejected=0,artifacts=0;
try {
 for(const id of ['array-write-frame','tuple-dynamic-read']){
   const c=manifest.cases.find(x=>x.id===id);assert.ok(c);assert.equal(c.path,id+'.atto');
   const file=join(root,c.path),bytes=readFileSync(file);
   assert.equal(createHash('sha1').update('blob '+bytes.length+'\0').update(bytes).digest('hex'),c.blob);
   const out=join(dir,id+'.wasm');
   const b=spawnSync(compiler,[file,'-o',out],{encoding:'utf8',timeout:60000});
   assert.ifError(b.error);assert.equal(b.status,0,b.stderr);assert.ok(existsSync(out));
   const wasm=readFileSync(out);assert.ok(WebAssembly.validate(wasm));artifacts++;
   const module=new WebAssembly.Module(wasm);
   assert.deepEqual(WebAssembly.Module.imports(module),[
     {module:'atto',name:'print_i64',kind:'function'},
     {module:'atto',name:'print_newline',kind:'function'}
   ]);
   assert.deepEqual(WebAssembly.Module.exports(module).map(x=>[x.name,x.kind]),[
     ['main','function'],['__atto_sequence_run','function'],['panic_code','global']
   ]);
   for(const input of inputs){
     let stdout='';
     const instance=new WebAssembly.Instance(module,{atto:{print_i64(v){stdout+=String(v);},print_newline(){stdout+='\n';}}});
     assert.equal(instance.exports.panic_code.value,0);
     let expected=null;
     if(id==='array-write-frame'&&input>=0n&&input<3n){
       const cells=[11,22,33];cells[Number(input)]=42;
       expected=[cells[0],42,cells[2]].join('\n')+'\n';
     }
     if(id==='tuple-dynamic-read'&&input>=0n&&input<2n)expected=[11,42][Number(input)]+'\n';
     if(expected===null){
       assert.throws(()=>instance.exports.__atto_sequence_run(input),WebAssembly.RuntimeError);
       assert.equal(instance.exports.panic_code.value,10);assert.equal(stdout,'');rejected++;
     }else{
       instance.exports.__atto_sequence_run(input);
       assert.equal(instance.exports.panic_code.value,0);assert.equal(stdout,expected);accepted++;
     }
   }
   console.log(JSON.stringify({id,wasm_sha256:createHash('sha256').update(wasm).digest('hex'),inputs:inputs.length,imports:'output-only',exported_memory:false}));
 }
 assert.equal(artifacts,2);assert.equal(accepted,5);assert.equal(rejected,95);
 console.log('BOUNDED_SEQUENCE_WASM_EXTERNAL_PASS artifacts=2 executions=100 accepted=5 rejected=95');
}finally{rmSync(dir,{recursive:true,force:true});}
