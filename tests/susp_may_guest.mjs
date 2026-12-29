// Strict source-to-Wasm candidate; not a general suspension-event or zero-GC proof.
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {readFileSync, writeFileSync, mkdtempSync, existsSync, rmSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {join, resolve} from 'node:path';
import {tmpdir} from 'node:os';
import {fileURLToPath} from 'node:url';
const fixtures=fileURLToPath(new URL('./susp-may/v1/',import.meta.url));
const m=JSON.parse(readFileSync(join(fixtures,'manifest.json'),'utf8'));
const expected=['short','long','hourglass','partial'].flatMap(x=>['no_await','skipped_await','unmarked_call'].map(y=>x+'_'+y));
assert.equal(m.schema,'atto.rust.susp-may-fixture-pin.v1');
assert.deepEqual(m.cases.map(c=>c.id),expected);
const attoc=resolve(process.env.ATTOC||'target/release/attoc');
const work=mkdtempSync(join(tmpdir(),'atto-may-susp-'));
const failures=[];
let pos=0,neg=0;
try {
 for(const c of m.cases){
  try {
   const source=join(fixtures,c.id+'.atto'),out=join(work,c.id+'.wasm');
   const data=readFileSync(source);
   const blob=createHash('sha1').update('blob '+data.length+'\0').update(data).digest('hex');
   assert.equal(blob,c.blob,'immutable fixture bytes');
   assert.equal(c.kind,c.id.endsWith('_unmarked_call')?'fail':'pass');
   const run=spawnSync(attoc,[source,'-o',out],{encoding:'utf8',timeout:30000,maxBuffer:1<<20});
   assert.ifError(run.error);
   assert.equal(run.signal,null);
   if(c.kind==='fail'){
    assert.equal(run.status,1,run.stderr);
    assert.match(run.stderr,/\bE_(?:SUSPEND|EFFECT)\b/,'expected effect diagnostic');
    assert.equal(existsSync(out),false,'negative emitted guest');
    assert.equal(run.stdout,'','negative streamed guest');
    neg++;
   }else{
    assert.equal(run.status,0,run.stderr);
    const bytes=readFileSync(out);
    assert.ok(WebAssembly.validate(bytes));
    const module=new WebAssembly.Module(bytes);
    assert.deepEqual(WebAssembly.Module.imports(module),[],'closed immediate execution profile');
    const guest=new WebAssembly.Instance(module,{});
    // A susp main intentionally exports atto.task.v1 instead of scalar main.
    // These particular fixtures must finish in the initial turn: no host
    // timer, dependency, cooperative yield or other request is allowed.
    const sections=WebAssembly.Module.customSections(module,'atto.task.v1');
    assert.equal(sections.length,1,'missing or duplicated task ABI marker');
    assert.deepEqual([...new Uint8Array(sections[0])],[1]);
    assert.equal(guest.exports.main,undefined,'unexpected scalar entry point in task module');
    for(const name of ['main','resume','request','result','close']){
      assert.equal(typeof guest.exports['atto_task_'+name],'function',
        'missing task export '+name+'; exports='+JSON.stringify(WebAssembly.Module.exports(module)));
    }
    assert.ok(guest.exports.panic_code instanceof WebAssembly.Global,'documented panic_code global missing');
    const handle=guest.exports.atto_task_main();
    assert.equal(typeof handle,'bigint');
    assert.notEqual(handle,0n);
    assert.equal(guest.exports.atto_task_resume(handle,0n),0,'fixture must finish without a suspension request');
    assert.equal(guest.exports.atto_task_result(handle),42n);
    guest.exports.atto_task_close(handle);
    assert.equal(guest.exports.panic_code.value,0);
    const repeat=join(work,c.id+'-repeat.wasm');
    const again=spawnSync(attoc,[source,'-o',repeat],{encoding:'utf8',timeout:30000,maxBuffer:1<<20});
    assert.ifError(again.error);assert.equal(again.status,0,again.stderr);
    assert.deepEqual(readFileSync(repeat),bytes,'deterministic guest bytes');
    pos++;
   }
   console.log('SUSP_MAY_CASE',c.id,'PASS',blob);
  }catch(e){failures.push(c.id);console.error('SUSP_MAY_CASE',c.id,'FAIL',String(e));}
 }
 console.log('SUSP_MAY_RESULT positive='+pos+' negative='+neg+' failures='+failures.length+' scope=closed_task_abi_result_and_effect_diagnostics external_request=ZERO_FOR_PASS event_count=NOT_OBSERVED allocation=NOT_OBSERVED');
 assert.deepEqual(failures,[]);
 assert.equal(pos,8);assert.equal(neg,4);
 // Independent executed fast-path witness, not a replacement for pinned fixtures.
 const immediate=join(work,'ready-int.atto'), immediateOut=join(work,'ready-int.wasm');
 writeFileSync(immediate,'pub susp fnc main(): int { return await (40 + 2); }\n');
 const ready=spawnSync(attoc,[immediate,'-o',immediateOut],{encoding:'utf8',timeout:30000,maxBuffer:1<<20});
 assert.ifError(ready.error);assert.equal(ready.signal,null);assert.equal(ready.status,0,ready.stderr);
 const readyModule=new WebAssembly.Module(readFileSync(immediateOut));
 assert.deepEqual(WebAssembly.Module.imports(readyModule),[]);
 const api=new WebAssembly.Instance(readyModule,{}).exports;
 const h=api.atto_task_main();
 // COOPERATE is an explicit local turn, not a host I/O request.
 assert.equal(api.atto_task_resume(h,0n),6,'ready-int await cooperates exactly once');
 assert.equal(api.atto_task_resume(h,0n),0,'ready-int await finishes on the next turn without host suspension');
 assert.equal(api.atto_task_result(h),42n);
 api.atto_task_close(h);
 assert.equal(api.panic_code.value,0);
 const unmarked=join(work,'unmarked-ready-int.atto'), unmarkedOut=join(work,'unmarked-ready-int.wasm');
 writeFileSync(unmarked,'pub fnc main(): int { return await 42; }\n');
 const reject=spawnSync(attoc,[unmarked,'-o',unmarkedOut],{encoding:'utf8',timeout:30000,maxBuffer:1<<20});
 assert.ifError(reject.error);assert.equal(reject.signal,null);assert.equal(reject.status,1,reject.stderr);
 assert.match(reject.stderr,/\bE_(?:SUSPEND|EFFECT)\b/);
 assert.equal(existsSync(unmarkedOut),false);
 console.log('SUSP_MAY_READY_INT PASS result=42 cooperative_turns=1 external_request=0 unmarked_rejected=1');

 // A braced inner statement must not steal the enclosing keyword conditional's fi.
 const nested=join(work,'nested-braces.atto'), nestedOut=join(work,'nested-braces.wasm');
 writeFileSync(nested,'pub susp fnc main(): int { if true do if false { return await 41; } fi return 42; }\n');
 const nestedBuild=spawnSync(attoc,[nested,'-o',nestedOut],{encoding:'utf8',timeout:30000,maxBuffer:1<<20});
 assert.ifError(nestedBuild.error);assert.equal(nestedBuild.signal,null);assert.equal(nestedBuild.status,0,nestedBuild.stderr);
 const nestedModule=new WebAssembly.Module(readFileSync(nestedOut));
 assert.deepEqual(WebAssembly.Module.imports(nestedModule),[]);
 const nestedApi=new WebAssembly.Instance(nestedModule,{}).exports;
 const nestedHandle=nestedApi.atto_task_main();
 assert.equal(nestedApi.atto_task_resume(nestedHandle,0n),0);
 assert.equal(nestedApi.atto_task_result(nestedHandle),42n);
 nestedApi.atto_task_close(nestedHandle);
 assert.equal(nestedApi.panic_code.value,0);
 // Missing fi remains an error for a keyword-delimited conditional.
 const missing=join(work,'missing-fi.atto'), missingOut=join(work,'missing-fi.wasm');
 writeFileSync(missing,'pub susp fnc main(): int { if false do return await 41; return 42; }\n');
 const missingBuild=spawnSync(attoc,[missing,'-o',missingOut],{encoding:'utf8',timeout:30000,maxBuffer:1<<20});
 assert.ifError(missingBuild.error);assert.equal(missingBuild.signal,null);assert.equal(missingBuild.status,1,missingBuild.stderr);
 assert.match(missingBuild.stderr,/\bE_(?:FI|SYNTAX|EOF)\b/);
 assert.equal(existsSync(missingOut),false);
 console.log('SUSP_MAY_BRACE_DELIMITERS PASS nested=1 missing_fi=1');

 // Paired witnesses for the pipeline form and normalized prefix aliases.
 for(const [i,marker] of ['susp','suspends','⧖','∂'].entries()){
  const source=join(work,'pipe-'+i+'.atto'), out=join(work,'pipe-'+i+'.wasm');
  writeFileSync(source,'pub '+marker+' fnc main(): int { return (40 + 2) |> await; }\n');
  const run=spawnSync(attoc,[source,'-o',out],{encoding:'utf8',timeout:30000,maxBuffer:1<<20});
  assert.ifError(run.error);assert.equal(run.signal,null);assert.equal(run.status,0,run.stderr);
  const bytes=readFileSync(out);
  assert.ok(WebAssembly.validate(bytes));
  const module=new WebAssembly.Module(bytes);
  const sections=WebAssembly.Module.customSections(module,'atto.task.v1');
  assert.equal(sections.length,1);
  assert.deepEqual([...new Uint8Array(sections[0])],[1]);
  assert.deepEqual(WebAssembly.Module.imports(module),[]);
  const api=new WebAssembly.Instance(module,{}).exports;
  assert.equal(api.main,undefined);
  const handle=api.atto_task_main();
  assert.equal(typeof handle,'bigint');
  assert.notEqual(handle,0n);
  assert.equal(api.atto_task_resume(handle,0n),6,'ready pipeline await cooperates exactly once');
  assert.equal(api.atto_task_resume(handle,0n),0,'ready pipeline await then finishes');
  assert.equal(api.atto_task_result(handle),42n);
  api.atto_task_close(handle);
  assert.equal(api.panic_code.value,0);
 }
 for(const [i,sourceText] of [
  'pub fnc main(): int { return 42 |> await; }',
  'pub fnc main(): int { return (await 42) + 0; }'
 ].entries()){
  const source=join(work,'uncolored-'+i+'.atto'), out=join(work,'uncolored-'+i+'.wasm');
  writeFileSync(source,sourceText+'\n');
  const run=spawnSync(attoc,[source,'-o',out],{encoding:'utf8',timeout:30000,maxBuffer:1<<20});
  assert.ifError(run.error);assert.equal(run.signal,null);assert.equal(run.status,1,run.stderr);
  assert.match(run.stderr,/\bE_(?:SUSPEND|EFFECT)\b/);
  assert.equal(existsSync(out),false);
  assert.equal(run.stdout,'');
 }
 console.log('SUSP_MAY_PIPELINE PASS alias_controls=4 uncolored_controls=2');

}finally{rmSync(work,{recursive:true,force:true});}
