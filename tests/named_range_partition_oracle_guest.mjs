// Shared signed-i64 corpus: seven cuts, six arm orders, eleven subjects.
// Expected results are direct comparisons, not interval normalization.
import assert from 'node:assert/strict';
import {mkdtemp, readFile, writeFile, rm} from 'node:fs/promises';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {join} from 'node:path';

const MIN = -(1n << 63n), MAX = (1n << 63n) - 1n;
const cuts = [MIN+1n,-4294967297n,-1n,0n,1n,4294967297n,MAX-1n];
const subjects = [MIN,MIN+1n,-4294967297n,-4294967296n,-1n,0n,1n,4294967296n,4294967297n,MAX-1n,MAX];
const orders = [[0,1,2],[0,2,1],[1,0,2],[1,2,0],[2,0,1],[2,1,0]];
const ops = ['Below','Exactly','Above'];
const decl = 'define enum P as Below(int limit) -> on < limit Exactly(int x) -> on x Above(int limit) -> on > limit end ';
const classify = (x, cut) => x < cut ? 0n : x === cut ? 1n : 2n;
function guest(cut, order, values) {
  const arms = order.map(i => `P.${ops[i]}(${cut}) -> ${i}`).join(', ');
  const terms = values.map((x,i) => `(classify(${x}) * ${3n**BigInt(i)})`);
  const source = decl + `fnc classify(int x): int { return match<int> x over ${arms} end; } pub fnc main(): int { return ${terms.join(' + ')}; }`;
  const expected = values.reduce((sum,x,i) => sum + classify(x,cut)*3n**BigInt(i),0n);
  return {source, expected};
}
function run(command, args, expectedStatus, label) {
  const result = spawnSync(command,args,{encoding:'utf8',timeout:30000,maxBuffer:4*1024*1024});
  assert.ifError(result.error);
  assert.equal(result.signal,null,label);
  assert.equal(result.status,expectedStatus,`${label}: ${result.stderr}`);
  return result;
}

const attoc = process.env.ATTOC || 'target/release/attoc';
const trap = () => { throw Error('unexpected host call'); };
const imports = {atto:{print_i64:trap,print_bool:trap,print_str:trap,print_newline:trap,print_f64:trap,actor_spawn:trap,actor_send:trap}};
const dir = await mkdtemp(join(tmpdir(),'atto-named-range-'));
let checks=0, programs=0;
try {
  for (const cut of cuts) for (const order of orders) {
    const {source,expected}=guest(cut,order,subjects);
    const input=join(dir,programs+'.atto'), output=join(dir,programs+'.wasm');
    await writeFile(input,source);
    run(attoc,[input,'-o',output],0,source);
    const bytes=await readFile(output);
    assert.ok(WebAssembly.validate(bytes),source);
    const instance=new WebAssembly.Instance(new WebAssembly.Module(bytes),imports);
    assert.equal(instance.exports.main(),expected,source);
    assert.equal(instance.exports.panic_code.value,0,source);
    programs++; checks+=subjects.length;
  }
  assert.equal(programs,42); assert.equal(checks,462);
  console.log('NAMED_RANGE_WASM_GUEST_PASS programs=42 comparisons=462');
} finally { await rm(dir,{recursive:true,force:true}); }
