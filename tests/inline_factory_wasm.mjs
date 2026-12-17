import assert from 'node:assert/strict';
import {readFileSync,writeFileSync,mkdtempSync,rmSync} from 'node:fs';
import {execFileSync,spawnSync} from 'node:child_process';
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
 const n=execFileSync(native,[path],{maxBuffer:1024*1024,timeout:30000});assert.deepEqual(Buffer.from(b),n);
 const m=new WebAssembly.Module(b);assert.deepEqual(WebAssembly.Module.imports(m),[]);
 assert.ok(!WebAssembly.Module.exports(m).some(x=>x.kind==='memory'));
 let i=8;
 while(i<b.length){const id=b[i++];let len=0,shift=0,v;do{assert.ok(i<b.length&&shift<=28);v=b[i++];len+=(v&127)*2**shift;shift+=7;}while(v&128);assert.ok(len<=b.length-i);assert.notEqual(id,5,'guest linear memory section present');i+=len;}
 const g=new WebAssembly.Instance(m,{}).exports;
 if(expected==='trap'){assert.throws(()=>g.main(),WebAssembly.RuntimeError);assert.notEqual(g.panic_code.value,0);}
 else{for(let i=0;i<2;i++){assert.equal(g.main(),BigInt(expected));assert.equal(g.panic_code.value,0);}}
}
function requireDiagnostic(r,path){
 assert.ifError(r.error);assert.equal(r.signal,null);
 assert.equal(r.status,1,'native compiler did not return the documented diagnostic status');
 assert.equal(r.stdout.length,0,'native rejection published output');
 const diagnostic=r.stderr.toString('utf8');
 assert.ok(diagnostic.startsWith(path+': '),'diagnostic does not name the rejected source');
 const detail=diagnostic.slice(path.length+2);
 assert.match(detail,/^[1-9][0-9]*:[1-9][0-9]*: E_[A-Z][A-Z0-9_]*: \S[^\r\n]*\r?\n?$/,'missing structured source diagnostic');
 assert.ok(!diagnostic.includes('panicked at'),'internal panic is not a diagnostic denial');
}
function testDiagnosticControls(){
 const path='/tmp/closure-test/denied.atto';
 const baseline={error:undefined,signal:null,status:1,stdout:Buffer.alloc(0),stderr:Buffer.from(path+': 1:28: E_UNSUPPORTED: callable value type requires validated dispatch\n')};
 requireDiagnostic(baseline,path);
 const mutants=[
  {status:0},{status:101},{status:2},{signal:'SIGKILL',status:null},
  {error:new Error('timeout')},{stdout:Buffer.from('partial artifact')},
  {stdout:Buffer.from([0,97,115,109])},{stderr:Buffer.alloc(0)},
  {stderr:Buffer.from('unrelated failure')},
  {stderr:Buffer.from(path+': 1:28: E_UNSUPPORTED: panicked at internal error\n')},
  {stderr:Buffer.from('/tmp/other.atto: 1:28: E_UNSUPPORTED: invalid source\n')},
  {stderr:Buffer.from(path+': 0:28: E_UNSUPPORTED: invalid source\n')},
  {stderr:Buffer.from(path+': 1:28: unsupported: invalid source\n')},
  {stderr:Buffer.from(path+': 1:28: E_UNSUPPORTED: invalid source\nextra failure\n')}
 ];
 for(const mutant of mutants)assert.throws(()=>requireDiagnostic({...baseline,...mutant},path));
 console.log('RUST_CLOSURE_DENIAL_CONTROLS_PASS mutants='+mutants.length);
}
function deny(text){
 assert.equal(compile(text),null,'Wasm compiler unexpectedly admitted '+text);
 const path=join(work,'denied.atto');writeFileSync(path,text);
 const r=spawnSync(native,[path],{maxBuffer:1024*1024,timeout:30000});
 requireDiagnostic(r,path);
}
try{
 testDiagnosticControls();
 const f='fnc make_adder(int offset):fnc(int)->int{return |n|:int -> n+offset;}';
 run(f+'pub fnc main():int{val a=make_adder(1);val b=make_adder(10);return a(21)+b(10);}',42);
 run(f+'pub fnc main():int{val a=make_adder(1);return a(20)+a(20);}',42);
 run('fnc make_linear(int slope,int bias):fnc(int)->int{return |n|:int -> n*slope+bias;} pub fnc main():int{val f=make_linear(2,2);return f(20);}',42);
 run('fnc make_adder(int offset,int unused):fnc(int)->int{return |n|:int -> n+offset;} pub fnc main():int{val a=make_adder(1,9223372036854775807+1);return a(41);}','trap');
 // Distinct dynamic environments at one site, nested calls and shadowing.
 run(f+'pub fnc main():int{val a=make_adder(1);val b=make_adder(2);return a(b(39));}',42);
 run('fnc make_adder(int n,int offset):fnc(int)->int{return |n|:int -> n+offset;} pub fnc main():int{val f=make_adder(99,2);return f(40);}',42);
 run('fnc make_linear(int a,int b,int c):fnc(int)->int{return |n|:int -> n+a*3+b*2+c;} pub fnc main():int{val f=make_linear(2,3,4);return f(26);}',42);
 // Construction and invocation have different trap points. An unused
 // callback body must not execute; an unused factory argument still must.
 const dangerous='fnc make_adder(int x):fnc(int)->int{return |n|:int -> n+x;}';
 run(dangerous+'pub fnc main():int{val f=make_adder(9223372036854775807);return 42;}',42);
 run(dangerous+'pub fnc main():int{val f=make_adder(9223372036854775807+1);return 42;}','trap');
 run(dangerous+'pub fnc main():int{val f=make_adder(9223372036854775807);return f(1);}','trap');
 // Maximum eight independent bindings in the current restricted profile.
 const bindings=Array.from({length:8},(_,i)=>'val f'+i+'=make_adder('+i+');').join('');
 const calls=Array.from({length:8},(_,i)=>'f'+i+'(1)').join('+');
 run(f+'pub fnc main():int{'+bindings+'return '+calls+'+6;}',42);
 for(const text of [f+'pub fnc main():int{val a=make_adder(1);return a;}',f+'pub fnc main():int{val a=make_adder(true);return a(41);}',f+'pub fnc main():int{val a=make_adder(1);return a(41,1);}',f+'pub fnc main():int{val a=make_adder(1);val b=a;return a(41);}'])deny(text);
 deny(f+'pub fnc main():int{'+bindings+'val f8=make_adder(8);return f8(34);}');
 // Check shadowing, eager captures and an unused factory parameter that traps.
 run('fnc factory(int n,int bias):fnc(int)->int{return |n|:int -> n+bias;} pub fnc main():int{val a=factory(99,2);return a(40);}',42);
 run('fnc factory(int a,int b):fnc(int)->int{return |n|:int -> n+a+b;} pub fnc main():int{val f=factory(19+1,20);return f(2);}',42);
 run('fnc factory(int a,int b):fnc(int)->int{return |n|:int -> n+a+b;} pub fnc main():int{val f=factory(9223372036854775807+1,0);return f(0);}','trap');
 // Each capture and activation has a unique weight. Unlike the sum-only
 // oracle, every one-hot basis vector detects position permutations.
 let identityCases=0,zeroControls=0;
 for(let n=1;n<=7;n++)for(let k=1;k<=8;k++){
   const names=Array.from({length:n},(_,j)=>'p'+j);
   const weight=j=>String(1n<<BigInt(j));
   const factory='fnc make_weighted('+names.map(p=>'int '+p).join(',')+'):fnc(int)->int{return |x|:int -> x+'+names.map((p,j)=>p+'*'+weight(j)).join('+')+';}';
   const cells=Array.from({length:k},(_,i)=>Array.from({length:n},(_,j)=>i*7+j)).flat();
   for(const slot of [-1,...cells]){
     let source=factory+' pub fnc main():int{',calls=[];
     for(let i=0;i<k;i++){
       const args=names.map((_,j)=>slot===i*7+j?'1':'0');
       source+='val f'+i+'=make_weighted('+args.join(',')+');';
       calls.push('f'+i+'(0)*'+weight(i*7));
     }
     source+='return '+calls.join('+')+';}';
     run(source,slot<0?0n:1n<<BigInt(slot));
     identityCases++;if(slot<0)zeroControls++;
   }
 }
 assert.equal(identityCases,1064);assert.equal(zeroControls,56);
 console.log('RUST_CAPTURE_IDENTITY_PASS native_wasm_pairs=1064 zero_controls=56');
 console.log('CURRENT_RUST_INLINE_FACTORY_PASS native_wasm_pairs=14 denials_both_compilers=5 no_memory=14 traps=4');
}finally{rmSync(work,{recursive:true,force:true});}
