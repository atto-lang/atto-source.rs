// Identical portable scalar inference test for Rust/Wasm and LLVM AOT.
import assert from 'node:assert/strict';
import {mkdtempSync,writeFileSync,readFileSync,rmSync,realpathSync,existsSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {spawnSync} from 'node:child_process';
const [mode,exe,clang='clang']=process.argv.slice(2);
assert.ok(['wasm','llvm'].includes(mode)&&exe,'usage: frozen-weight-inference.mjs wasm|llvm compiler [clang]');
const compiler=realpathSync(exe);
const helpers=readFileSync(new URL('../fixtures/frozen-weight-inference-v1.atto',import.meta.url),'utf8');
// Independent exact integer expressions for the four ReLU regions.
function oracle(x,y){
 const a=3n*x+4n*y+1n, b=-2n*x+y+2n;
 if(a>0n&&b>0n)return [-8n*x+15n*y+15n,-13n*x+y+13n];
 if(a>0n)return [6n*x+8n*y+1n,-3n*x-4n*y+3n];
 if(b>0n)return [-14n*x+7n*y+13n,-10n*x+5n*y+14n];
 return [-1n,4n];
}
let bounded=0;const regions=new Set();
for(let x=-128n;x<=127n;x++)for(let y=-128n;y<=127n;y++){
 const u=3n*x+4n*y+1n,v=-2n*x+y+2n;
 const a=u>0n?u:0n,b=v>0n?v:0n;
 assert.deepEqual(oracle(x,y),[2n*a+7n*b-1n,4n-a+5n*b]);
 assert.ok(a<=890n&&b<=385n);
 regions.add(String(u>0n)+String(v>0n));bounded++;
}
assert.equal(bounded,65536);assert.equal(regions.size,4);
assert.deepEqual(oracle(2n,-1n),[5n,1n]);assert.deepEqual(oracle(0n,2n),[45n,15n]);
const values=[-128n,-127n,-64n,-2n,-1n,0n,1n,2n,63n,126n,127n];
const cases=values.flatMap(x=>values.map(y=>[x,y,oracle(x,y)]));
const dir=mkdtempSync(join(tmpdir(),'atto-frozen-inference-'));
let seq=0,executions=0;
function run(bin,args){
 const p=spawnSync(bin,args,{encoding:'utf8',timeout:60000,maxBuffer:4*1024*1024,stdio:['ignore','pipe','pipe']});
 assert.ifError(p.error);assert.equal(p.signal,null);assert.notEqual(p.status,null);return p;
}
function compile(source){
 const id=seq++,input=join(dir,'g'+id+'.atto'),out=join(dir,'g'+id+(mode==='wasm'?'.wasm':'.ll'));
 writeFileSync(input,source);
 const p=run(compiler,[input,'-o',out,...(mode==='llvm'?['--emit-llvm']:[])]);
 return {p,out};
}
function execute(source,expected){
 const {p,out}=compile(source);assert.equal(p.status,0,p.stderr);
 if(mode==='wasm'){
  const bytes=readFileSync(out);assert.ok(WebAssembly.validate(bytes));
  const mod=new WebAssembly.Module(bytes);assert.deepEqual(WebAssembly.Module.imports(mod),[]);
  const g=new WebAssembly.Instance(mod,{});assert.equal(g.exports.main(),BigInt(expected));assert.equal(g.exports.panic_code.value,0);
  executions++;
 }else{
  for(const opt of ['-O0','-O2']){
   const binary=out+opt;
   const cc=run(clang,['-Wno-override-module',opt,'-x','ir',out,'-o',binary]);assert.equal(cc.status,0,cc.stderr);
   const g=run(binary,[]);assert.equal(g.status,expected,g.stderr);assert.equal(g.stdout,'');executions++;
  }
 }
}
function source(batch,wrong=false){
 return helpers+'\npub fnc main():int {\n'+batch.map(([x,y,[a,b]],i)=>
 'if inference_first('+x+','+y+') neq '+(wrong&&i===0?a+1n:a)+' then return 17; fi\n'+
 'if inference_second('+x+','+y+') neq '+b+' then return 18; fi').join('\n')+'\nreturn 0;\n}\n';
}
try{
 execute(source([cases[0]],true),17);
 for(let i=0;i<cases.length;i+=8)execute(source(cases.slice(i,i+8)),0);
 execute('pub fnc main():int { const int w = 3; return w; }',3);
 const negative=compile('pub fnc main():int { const int w = 3; set w <- 4; return w; }');
 assert.notEqual(negative.p.status,0,'immutable weight write accepted');
 assert.ok(!existsSync(negative.out),'negative emitted guest');
 assert.equal(cases.length,121);
 assert.equal(executions,mode==='wasm'?18:36);
 console.log('ATTO_FROZEN_INFERENCE_PASS mode='+mode+' bounded_reference='+bounded+' guest_pairs='+cases.length+' executions='+executions+' negative=1 wrong_oracle=1');
}finally{rmSync(dir,{recursive:true,force:true});}
