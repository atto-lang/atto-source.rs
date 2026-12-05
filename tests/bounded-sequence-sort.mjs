import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {mkdtempSync,readFileSync,writeFileSync,existsSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import {createHash} from 'node:crypto';
const [compilerArg,fixtureArg]=process.argv.slice(2);
assert.ok(compilerArg&&fixtureArg);
const compiler=resolve(compilerArg),fixtures=resolve(fixtureArg);
const tmp=mkdtempSync(join(tmpdir(),'atto-wasm-sort-'));
const input=join(tmp,'guest.atto'),out=join(tmp,'guest.wasm');
let count=0,rejected=0,pinned=0;
function source(xs,op,extra='',decl='val Array<int> slots',selector='0'){
 const seq=decl.startsWith('val')?'['+xs.join(',')+']':'tuple('+xs.join(',')+')';
 return `fnc selector(): int {return ${selector};} pub fnc main(): void {${decl} = ${seq}; val int index = selector(); ${extra}${op} ${xs.map((_,i)=>`stdio.println(slots[${i}]);`).join(' ')} return;}`;
}
function oracle(xs,desc){return xs.slice().sort((a,b)=>a===b?0:(a<b?-1:1)*(desc?-1:1)).map(String).join('\n')+'\n';}
function build(src){
 writeFileSync(input,src);assert.ok(!existsSync(out));
 const r=spawnSync(compiler,[input,'-o',out],{encoding:'utf8',timeout:30000});assert.ifError(r.error);assert.equal(r.signal,null);return r;
}
function guest(src,expected,panic=0){
 const r=build(src);assert.equal(r.status,0,r.stderr);
 const bytes=readFileSync(out);assert.ok(WebAssembly.validate(bytes));
 const module=new WebAssembly.Module(bytes);
 const imports=WebAssembly.Module.imports(module);
 assert.deepEqual(imports,[{module:'atto',name:'print_i64',kind:'function'},{module:'atto',name:'print_newline',kind:'function'}]);
 let stdout='';
 const inst=new WebAssembly.Instance(module,{atto:{print_i64(v){stdout+=String(v);},print_newline(){stdout+='\n';}}});
 assert.equal(inst.exports.panic_code.value,0);
 if(panic){assert.throws(()=>inst.exports.main(),WebAssembly.RuntimeError);}
 else{inst.exports.main();}
 assert.equal(inst.exports.panic_code.value,panic);assert.equal(stdout,expected);
 rmSync(out);count++;
}
function reject(src){const r=build(src);assert.notEqual(r.status,0);assert.ok(!existsSync(out));rejected++;}
try{
 for(let n=1,p=3;n<=5;n++,p*=3)for(let c=0;c<p;c++){
  let k=c;const xs=[];for(let j=0;j<n;j++){xs.push(BigInt(k%3-1));k=Math.floor(k/3);}
  guest(source(xs,'Integer.sort(slots);'),oracle(xs,false));
  guest(source(xs,'slots.sort_desc();'),oracle(xs,true));
 }
 const xs=[9223372036854775807n,-9223372036854775808n,0n,-1n,2n,1n,4n,3n,6n,5n,8n,7n,10n,9n,-9n,0n];
 guest(source(xs,'slots.sort();'),oracle(xs,false));
 for(const i of [0,1,2]){const a=[3n,1n,2n];const upd=a.slice();upd[i]=-7n;guest(source(a,'Integer.sort(slots); slots.sort_desc();','slots[index] = -7; ','val Array<int> slots',String(i)),oracle(upd,true));}
 for(const i of ['-1','3','9223372036854775807','-9223372036854775808'])guest(source([3n,1n,2n],'slots.sort();','slots[index] = -7; ','val Array<int> slots',i),'',10);
 guest(source([3n,1n,2n],''),'3\n1\n2\n');
 guest(source([3n,1n,2n],'','','const slots'),'3\n1\n2\n');
 for(const op of ['Integer.sort(pair);','Integer.sort(slots,slots);','Integer.sort();','Integer.sort_desc(slots);','Boolean.sort(slots);','slots.sort(index);','slots.sort_by(index);','slots.sort_desc(index);','slots.sort;','slots.sort(); slots.unknown();'])reject(source([3n,1n],op));
 for(const op of ['Integer.sort(slots);','slots.sort();','slots.sort_desc();'])reject(source([3n,1n],op,'','const slots'));
 reject(source([3n,1n],'slots.sort();','','val Array<bool> slots'));
 reject(source([3n,1n],'Integer.sort(slots);').replaceAll(/\bindex\b/g,'Integer'));
 for(const [id,sha,expected] of [
 ['bounded-i64-static-ascending','511767f5b6be97278ffe634f4be7a478d93347a2','-1\n-1\n0\n2\n3\n'],
 ['bounded-i64-generic-descending','fb47cbdb4eabdf5c0238419b797eedcc74355b77','3\n2\n0\n-1\n-1\n'],
 ['bounded-i64-immutable-tuple-reject','23b7bde38805261606e69a43999acc639b24b2e8',null]]){
  const bytes=readFileSync(join(fixtures,id+'.atto'));assert.equal(createHash('sha1').update('blob '+bytes.length+'\0').update(bytes).digest('hex'),sha);
  if(expected===null)reject(bytes.toString('utf8'));else guest(bytes.toString('utf8'),expected);pinned++;
 }
 assert.equal(count,738);assert.equal(rejected,16);assert.equal(pinned,3);
 console.log(`WASM_SORT_GUEST_PASS guest_runs=${count} compile_rejects=${rejected} shared_fixtures=${pinned}`);
}finally{rmSync(tmp,{recursive:true,force:true});}
