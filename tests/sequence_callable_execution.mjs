// Compare both compiler builds, then execute the emitted guest with checked output.
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {mkdtemp,readFile,writeFile,rm,access} from 'node:fs/promises';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
const compiler=process.env.ATTOC;
const module=new WebAssembly.Module(await readFile(process.env.ATTO_COMPILER_WASM));
assert.deepEqual(WebAssembly.Module.imports(module),[]);
const api=new WebAssembly.Instance(module).exports;
const dir=await mkdtemp(join(tmpdir(),'atto-seq-'));
let count=0;
async function check(source,expected,stdout=''){
  const input=join(dir,String(++count)+'.atto'),out=input+'.wasm';
  await writeFile(input,source);
  const native=spawnSync(compiler,[input,'-o',out],{encoding:'utf8',timeout:20000});
  const bytes=Buffer.from(source);
  assert.ok(bytes.length<=api.input_capacity());
  new Uint8Array(api.memory.buffer,api.input_ptr(),bytes.length).set(bytes);
  const status=api.compile(bytes.length);
  const context=source.slice(0,200)+' '+native.stderr;
  assert.ifError(native.error);
  assert.equal(native.signal,null,context);
  if(typeof expected==='string'){
    assert.equal(native.status,1,context);
    assert.ok(native.stderr.includes(expected),context);
    assert.notEqual(status,0,context);
    assert.equal(api.result_length(),0);
    const memory=Buffer.from(api.memory.buffer);
    assert.ok(memory.toString('utf8',api.error_ptr(),memory.indexOf(0,api.error_ptr())).includes(expected),context);
    await assert.rejects(access(out),{code:'ENOENT'});
    return;
  }
  assert.equal(native.status,0,context);
  assert.equal(status,0,context);
  const wasm=await readFile(out);
  assert.deepEqual(wasm,Buffer.from(api.memory.buffer,api.result_ptr(),api.result_length()),context);
  let output='';
  const {instance}=await WebAssembly.instantiate(wasm,{atto:{
    print_i64(n){output+=String(n)},print_newline(){output+='\n'}
  }});
  assert.equal(instance.exports.main(),BigInt(expected),context);
  assert.equal(output,stdout,context);
  assert.equal(instance.exports.panic_code.value,0);
}
try{
  for(const [file,result,output] of [
    ['caret-sequence-call-arg',42],['caret-begin-sequence',42],['caret-sequence-nested',42],
    ['match-guard-block-caret',0,'2\n2\n'],['match-guard-block-return',0,'2\n2\n'],
    ['callable-explicit-end-return',8],['callable-double-colon-tail',10],
    ['167-callable-five-inline-method-forms',42],['173-erlang-class-mtd',25],
  ])await check(await readFile(new URL('./fixtures/pass/'+file+'.atto',import.meta.url),'utf8'),result,output);
  const pre='fnc sub(int a,int b):int{return a-b;} fnc inc(int a):int{return a+1;} pub fnc main():int{';
  for(const [body,want] of [
    ['return sub::do seq! (1, 50), (> 2, 8);',42],
    ['return sub::call begin let a=25, a*2 end, 8;',42],
    ['let int n=0; return sub(seq! (n+=1, n*50), seq! (n+=1, n*4));',42],
    ['const f=|int x| :int -> 1, x+1;return f(41);',42],
    ['const f=sub::partial::do $,8;return f(50);',42],
    ['const f=sub::curry::do $,$;const g=f(50);return g(8);',42],
    ['const f=sub::partial $,8;const g=f::compose inc;const h=g::and_then inc;return h(48);',42],
    ['return seq! (1,seq! (2,seq! (3,seq! (4,42))));','E_NESTING'],
    ['return seq! (1,,2);','E_SYNTAX'],
    ['return seq! (let int x=0,let int x=1,x);','E_DUPLICATE'],
    ['return seq! (1,2) + missing;','E_UNBOUND'],
    ['const f=sub::arity::ref;return 42;','E_VIRTUAL_REFERENCE'],
  ])await check(pre+body+'}',want);
  for(const [name,size] of [['scalar',16],['lexical',24],['ownership',28]]){
    const path=new URL(`./contracts/callable-${name}-captures-v1.json`,import.meta.url);
    const vectors=JSON.parse(await readFile(path,'utf8'));
    assert.equal(vectors.version,1);
    assert.equal(vectors.cases.length,size);
    assert.equal(new Set(vectors.cases.map(c=>c.id)).size,size);
    for(const c of vectors.cases){
      assert.notEqual(Object.hasOwn(c,'reject'),Object.hasOwn(c,'expectedReturn'));
      await check(c.source,c.reject ?? c.expectedReturn,c.stdout);
    }
  }
  for(const n of [2,5,10,32,64,65,100,1000]){
    let chain='const f0=inc::ref;';
    for(let i=1;i<n;i++)chain+='const f'+i+'=f'+(i-1)+'::and_then inc;';
    await check(pre+chain+'return f'+(n-1)+'(1);}',n<=64?n+1:'E_VIRTUAL_CALL');
  }
  console.log(count,'native and wasm32 callable sequence cases passed');
}finally{await rm(dir,{recursive:true,force:true})}
