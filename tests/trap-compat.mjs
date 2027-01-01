// Compatibility characterization only: not canonical Result recovery evidence.
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {mkdtempSync,readFileSync,writeFileSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {spawnSync} from 'node:child_process';
import {cases,verifyGuest} from './dynamic-mul.mjs';
const hash=x=>createHash('sha256').update(x).digest('hex');
// `trap` also catches a checked overflow (atto-spec language/checked-i64-arithmetic-v1.md), so those rows return 17.
const rows=cases.map(c=>({...c,expected:c.expected??"17",source:c.source.replace(/return multiply\(([^;]*)\);/, 'val Option<int> r = trap multiply($1); match r over on Some(v) -> { return v; } on None -> { return 17; } end return 19;')}));
rows.push({source:'fnc fail():int { throw Error("ordinary"); } pub fnc main():int { val Option<int> r = trap fail(); match r over on Some(v) -> { return v; } on None -> { return 42; } end return 19; }',expected:'42'});
assert.equal(rows.length,170);
assert.equal(new Set(rows.map(c=>hash(c.source))).size,170);
assert.equal(rows.filter(c=>c.expected==="17").length,70);
assert.ok(rows.every(c=>c.source.includes('val Option<int> r = trap')));
function main(){
  if(process.argv.length===3&&process.argv[2]==='--inventory'){
    console.log('COMPAT_PLAN_ONLY cases=170 successful=100 caught_overflows=70 canonical_result=NOT_QUALIFIED');return;
  }
  assert.equal(process.argv.length,3,'expected source-built attoc path');
  const compiler=resolve(process.argv[2]),pin=hash(readFileSync(compiler));
  const work=mkdtempSync(join(tmpdir(),'atto-trap-compat-'));
  try{
    const results=[];
    for(const [i,row] of rows.entries()){
      const input=join(work,`${i}.atto`),output=join(work,`${i}.wasm`);
      writeFileSync(input,row.source,{flag:'wx'});
      const built=spawnSync(compiler,[input,'-o',output],{encoding:'utf8',timeout:30000,maxBuffer:1048576});
      assert.ifError(built.error);assert.equal(built.signal,null);assert.equal(built.status,0,built.stderr);assert.equal(built.stderr,'');
      const bytes=readFileSync(output);
      assert.ok(bytes.length>=8&&bytes.length<=1048576,'guest byte budget');
      verifyGuest(bytes,row.expected);
      results.push({source_sha256:hash(row.source),wasm_sha256:hash(bytes),expected:row.expected});
    }
    assert.equal(hash(readFileSync(compiler)),pin);
    console.log(JSON.stringify({compiler_sha256:pin,results,canonical_result:'NOT_QUALIFIED'}));
    console.log('RUST_LEGACY_TRAP_CHARACTERIZED cases=170 successful=100 caught_overflows=70 canonical_result=NOT_QUALIFIED');
  }finally{rmSync(work,{recursive:true,force:true});}
}
if(process.argv[1]&&resolve(process.argv[1])===fileURLToPath(import.meta.url))main();
