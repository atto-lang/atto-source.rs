import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {mkdtempSync,readFileSync,writeFileSync,existsSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import {createHash} from 'node:crypto';
const [compilerArg,fixturesArg]=process.argv.slice(2);assert.ok(compilerArg&&fixturesArg);
const compiler=resolve(compilerArg),fixtures=resolve(fixturesArg);
const tmp=mkdtempSync(join(tmpdir(),'atto-wasm-bool-')),input=join(tmp,'guest.atto'),out=join(tmp,'guest.wasm');
let guests=0,denials=0,pinned=0;
function source(a,op,index=0,kind='bool'){return 'fnc selector(): int {return '+index+';} pub fnc main(): void {val Array<'+kind+'> slots = ['+a.join(',')+']; val int index = selector(); '+op+' '+a.map((_,i)=>'stdio.println(slots['+i+']);').join(' ')+' return;}';}
function build(s){assert.ok(!existsSync(out));writeFileSync(input,s);const r=spawnSync(compiler,[input,'-o',out],{encoding:'utf8',timeout:30000});assert.ifError(r.error);assert.equal(r.signal,null);return r;}
function guest(s,expected,panic=0){
 const r=build(s);assert.equal(r.status,0,r.stderr);
 const b=readFileSync(out);assert.ok(WebAssembly.validate(b));const mod=new WebAssembly.Module(b);
 assert.deepEqual(WebAssembly.Module.imports(mod),[{module:'atto',name:'print_bool',kind:'function'},{module:'atto',name:'print_newline',kind:'function'}]);
 let stdout='';const inst=new WebAssembly.Instance(mod,{atto:{print_bool(v){assert.ok(v===0||v===1);stdout+=v?'true':'false';},print_newline(){stdout+='\n';}}});
 assert.equal(inst.exports.panic_code.value,0);
 if(panic)assert.throws(()=>inst.exports.main(),WebAssembly.RuntimeError);else inst.exports.main();
 assert.equal(inst.exports.panic_code.value,panic);assert.equal(stdout,expected);rmSync(out);guests++;
}
function reject(s){const r=build(s);assert.notEqual(r.status,0);assert.ok(!existsSync(out));denials++;}
function sorted(a,d=false){const ones=a.filter(Boolean).length,b=[...Array(a.length-ones).fill(false),...Array(ones).fill(true)];return d?b.reverse():b;}
const output=a=>a.join('\n')+'\n';
try{
 for(let n=1;n<=7;n++)for(let k=0;k<2**n;k++){
  const a=Array.from({length:n},(_,i)=>Boolean(k&(1<<i)));
  guest(source(a,'Boolean.sort(slots);'),output(sorted(a)));
  guest(source(a,'slots.sort_desc();'),output(sorted(a,true)));
 }
 const a=Array.from({length:16},(_,i)=>i%2===0);
 guest(source(a,'slots.sort();'),output(sorted(a)));
 for(let i=0;i<3;i++){const a=[true,false,true];a[i]=false;guest(source([true,false,true],'slots[index] = false; slots.sort(); slots.sort_desc();',i),output(sorted(a,true)));}
 for(const i of ['-1','3','9223372036854775807','-9223372036854775808'])guest(source([true,false,true],'slots[index] = false; slots.sort();',i),'',10);
 for(const op of ['Integer.sort(slots);','Boolean.sort(pair);','Boolean.sort(slots,slots);','slots.sort(index);','slots[index] = 0;','slots[index] = -1;','slots.sort_by(index);'])reject(source([true,false],op));
 reject(source([0,true],'slots.sort();'));reject(source([true,0],'slots.sort();',0,'int'));
 reject(source([true,false],'slots.sort();').replace('val Array<bool> slots = [true,false]','const slots = tuple(true,false)'));
 reject(source(Array(17).fill(false),'slots.sort();'));
 reject(source([true,false],'Boolean.sort(slots);').replaceAll(/\bindex\b/g,'Boolean'));
 for(const [id,sha,expected] of [
 ['bounded-bool-static-ascending','de5ab2d921a396c3aa39594dd2d538895c78b682','false\nfalse\ntrue\ntrue\n'],
 ['bounded-bool-instance-descending','5e876edd4d639229ffa351d1154f268a0856fef4','true\ntrue\nfalse\nfalse\n'],
 ['bounded-bool-immutable-tuple-reject','339496f8a78c3c19f243f1a53cdb0326f39d4134',null]]){
  const b=readFileSync(join(fixtures,id+'.atto'));assert.equal(createHash('sha1').update('blob '+b.length+'\0').update(b).digest('hex'),sha);
  if(expected===null)reject(b.toString('utf8'));else guest(b.toString('utf8'),expected);pinned++;
 }
 assert.deepEqual([guests,denials,pinned],[518,13,3]);
 console.log('WASM_BOOLEAN_SORT_PASS guest_runs='+guests+' rejects='+denials+' shared_fixtures='+pinned);
}finally{rmSync(tmp,{recursive:true,force:true});}
