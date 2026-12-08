import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {mkdtempSync,readFileSync,writeFileSync,existsSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import {createHash} from 'node:crypto';
const [compilerArg,fixtureArg]=process.argv.slice(2);assert.ok(compilerArg&&fixtureArg);
const compiler=resolve(compilerArg),root=resolve(fixtureArg),tmp=mkdtempSync(join(tmpdir(),'atto-wasm-bool-'));
const input=join(tmp,'guest.atto'),out=join(tmp,'guest.wasm');
let runs=0,rejects=0,shared=0;
function source(a,op,index=0,kind='bool'){return 'fnc selector(): int {return '+index+';} pub fnc main(): void {val Array<'+kind+'> slots = ['+a.join(',')+']; val int index = selector(); '+op+' '+a.map((_,i)=>'stdio.println(slots['+i+']);').join(' ')+' return;}';}
function oracle(a,d=false){const n=a.filter(Boolean).length;const b=[...Array(a.length-n).fill(false),...Array(n).fill(true)];return (d?b.reverse():b).join('\n')+'\n';}
function build(src){writeFileSync(input,src);assert.ok(!existsSync(out));const r=spawnSync(compiler,[input,'-o',out],{encoding:'utf8',timeout:30000});assert.ifError(r.error);assert.equal(r.signal,null);return r;}
function guest(src,expected,panic=0){const r=build(src);assert.equal(r.status,0,r.stderr);const b=readFileSync(out);assert.ok(WebAssembly.validate(b));const m=new WebAssembly.Module(b);
 assert.deepEqual(WebAssembly.Module.imports(m),[{module:'atto',name:'print_bool',kind:'function'},{module:'atto',name:'print_newline',kind:'function'}]);
 let stdout='';const inst=new WebAssembly.Instance(m,{atto:{print_bool(v){assert.ok(v===0||v===1);stdout+=String(v===1);},print_newline(){stdout+='\n';}}});
 assert.equal(inst.exports.panic_code.value,0);
 if(panic)assert.throws(()=>inst.exports.main(),WebAssembly.RuntimeError);else inst.exports.main();
 assert.equal(inst.exports.panic_code.value,panic);assert.equal(stdout,expected);rmSync(out);runs++;}
function reject(src){const r=build(src);assert.notEqual(r.status,0);assert.ok(!existsSync(out));rejects++;}
try{
 for(let n=1;n<=8;n++)for(let k=0;k<2**n;k++){const a=Array.from({length:n},(_,i)=>Boolean(k&(1<<i)));guest(source(a,'Boolean.sort(slots);'),oracle(a));guest(source(a,'slots.sort_desc();'),oracle(a,true));}
 const a=Array.from({length:16},(_,i)=>i%2===0);guest(source(a,'slots.sort();'),oracle(a));
 for(const i of [0,1,2]){const a=[true,false,true],b=a.slice();b[i]=false;guest(source(a,'slots[index] = false; slots.sort(); slots.sort_desc();',i),oracle(b,true));}
 for(const i of ['-1','3','9223372036854775807','-9223372036854775808'])guest(source([true,false,true],'slots[index] = false; slots.sort();',i),'',10);
 for(const op of ['Integer.sort(slots);','Boolean.sort(pair);','Boolean.sort(slots,slots);','slots.sort(index);','slots[index] = 0;','slots[index] = -1;','slots.sort_by(index);'])reject(source([true,false],op));
 reject(source([0,true],'slots.sort();'));reject(source([true,0],'slots.sort();',0,'int'));reject(source([true,false],'slots.sort();').replace('val Array<bool> slots = [true,false]','const slots = tuple(true,false)'));reject(source(Array(17).fill(false),'slots.sort();'));
 for(const n of ['index','selector','slots'])reject(source([true,false],'Boolean.sort(slots);').replaceAll(new RegExp('\\b'+n+'\\b','g'),'Boolean'));
 for(const [id,sha,expected] of [['bounded-bool-static-ascending','de5ab2d921a396c3aa39594dd2d538895c78b682','false\nfalse\ntrue\ntrue\n'],['bounded-bool-instance-descending','5e876edd4d639229ffa351d1154f268a0856fef4','true\ntrue\nfalse\nfalse\n'],['bounded-bool-immutable-tuple-reject','339496f8a78c3c19f243f1a53cdb0326f39d4134',null]]){
 const b=readFileSync(join(root,id+'.atto'));assert.equal(createHash('sha1').update('blob '+b.length+'\0').update(b).digest('hex'),sha);if(expected===null)reject(b);else guest(b,expected);shared++;}
 assert.deepEqual([runs,rejects,shared],[1030,15,3]);console.log('WASM_BOOLEAN_SORT_PASS guest_runs='+runs+' rejects='+rejects+' shared_fixtures='+shared);
}finally{rmSync(tmp,{recursive:true,force:true});}
