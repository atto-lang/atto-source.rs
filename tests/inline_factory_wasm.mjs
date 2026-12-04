import assert from 'node:assert/strict';
import {readFileSync,writeFileSync,mkdtempSync,rmSync} from 'node:fs';
import {execFileSync} from 'node:child_process';
import {join,resolve} from 'node:path';
import {tmpdir} from 'node:os';
const src=resolve(process.argv[2]);
const native=join(src,'target/release/attoc'),compiler=readFileSync(join(src,'target/wasm32-unknown-unknown/release/atto_compiler.wasm'));
const mod=new WebAssembly.Module(compiler);assert.deepEqual(WebAssembly.Module.imports(mod),[]);
const api=new WebAssembly.Instance(mod,{}).exports;
assert.equal(api.abi_version(),2);
const work=mkdtempSync(join(tmpdir(),'inline-factory-'));
function compile(text){
 const bytes=new TextEncoder().encode(text);
 assert.ok(bytes.length<=api.input_capacity());
 new Uint8Array(api.memory.buffer,api.input_ptr(),bytes.length).set(bytes);
 const status=api.compile(bytes.length);
 if(status){assert.equal(api.result_length(),0);return null;}
 const guest=new Uint8Array(api.memory.buffer,api.result_ptr(),api.result_length()).slice();
 assert.ok(WebAssembly.validate(guest));
 return guest;
}
function run(text,expected){
 const b=compile(text);assert.ok(b,'compiler rejected '+text);
 const path=join(work,'guest.atto');writeFileSync(path,text);
 const n=execFileSync(native,[path],{maxBuffer:1024*1024});assert.deepEqual(Buffer.from(b),n);
 const m=new WebAssembly.Module(b);assert.deepEqual(WebAssembly.Module.imports(m),[]);
 assert.ok(!WebAssembly.Module.exports(m).some(x=>x.kind==='memory'));
 let i=8;
 while(i<b.length){const id=b[i++];let len=0,shift=0,v;do{assert.ok(i<b.length&&shift<=28);v=b[i++];len+=(v&127)*2**shift;shift+=7;}while(v&128);assert.ok(len<=b.length-i);assert.notEqual(id,5,'guest linear memory section present');i+=len;}
 const g=new WebAssembly.Instance(m,{}).exports;
 if(expected==='trap'){assert.throws(()=>g.main(),WebAssembly.RuntimeError);assert.notEqual(g.panic_code.value,0);}
 else{assert.equal(g.main(),BigInt(expected));assert.equal(g.panic_code.value,0);}
}
try{
 const f='fnc make_adder(int offset):fnc(int)->int{return |n|:int -> n+offset;}';
 run(f+'pub fnc main():int{val a=make_adder(1);val b=make_adder(10);return a(21)+b(10);}',42);
 run(f+'pub fnc main():int{val a=make_adder(1);return a(20)+a(20);}',42);
 run('fnc make_linear(int slope,int bias):fnc(int)->int{return |n|:int -> n*slope+bias;} pub fnc main():int{val f=make_linear(2,2);return f(20);}',42);
 run('fnc make_adder(int offset,int unused):fnc(int)->int{return |n|:int -> n+offset;} pub fnc main():int{val a=make_adder(1,9223372036854775807+1);return a(41);}','trap');
 for(const text of [f+'pub fnc main():int{val a=make_adder(1);return a;}',f+'pub fnc main():int{val a=make_adder(true);return a(41);}',f+'pub fnc main():int{val a=make_adder(1);return a(41,1);}',f+'pub fnc main():int{val a=make_adder(1);val b=a;return a(41);}'])assert.equal(compile(text),null);
 // Check shadowing, eager captures and an unused factory parameter that traps.
 run('fnc factory(int n,int bias):fnc(int)->int{return |n|:int -> n+bias;} pub fnc main():int{val a=factory(99,2);return a(40);}',42);
 run('fnc factory(int a,int b):fnc(int)->int{return |n|:int -> n+a+b;} pub fnc main():int{val f=factory(19+1,20);return f(2);}',42);
 run('fnc factory(int a,int b):fnc(int)->int{return |n|:int -> n+a+b;} pub fnc main():int{val f=factory(9223372036854775807+1,0);return f(0);}','trap');
 console.log('CURRENT_RUST_INLINE_FACTORY_PASS native_wasm_pairs=7 denials=4 no_memory=7 overflow=2');
}finally{rmSync(work,{recursive:true,force:true});}
