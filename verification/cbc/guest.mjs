import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
const corpus=JSON.parse(readFileSync(new URL('./cases.json',import.meta.url),'utf8'));
assert.equal(corpus.commit,'dc8b73ea4c743b82ed24a3ef81463263653b3fb6');
const expected=new Map([
  ['nominal-user-id',42n],['closed-port-boundaries',42n],['dynamic-port-try-from',42n],
  ['nominal-mix','E_NEWTYPE_MISMATCH'],['raw-base-assignment','E_NEWTYPE_CONSTRUCTION'],
  ['invalid-port-zero','E_RANGE_INVALID'],['empty-range','E_RANGE_INVALID'],
  ['unproven-predicate','E_RANGE_UNPROVEN']
]);
async function check(input,want) {
  const r=spawnSync(process.argv[2],[],{input,timeout:10000});
  assert.ifError(r.error);
  if(typeof want==='string'){
    assert.equal(r.status,2);
    assert.equal(r.stdout.length,0);
    assert.equal(r.stderr.toString().split(' ')[0],want);
    return;
  }
  assert.equal(r.status,0,r.stderr.toString());
  const {instance}=await WebAssembly.instantiate(r.stdout,{});
  assert.equal(instance.exports.main(),want);
  assert.equal(instance.exports.panic_code.value,0);
}
for(const c of corpus.cases) {
  assert.ok(expected.has(c.id));
  await check(c.source,expected.get(c.id));
  expected.delete(c.id);
  console.log('PASS',c.id);
}
assert.equal(expected.size,0);
for(const n of [-1,0,1,42,65535,65536]) {
  await check(`define newtype Port(i64) where value gte 1 and value lte 65535; end
    fnc main() -> i64 {
      return match Port.try_from(${n}) over on Ok(p) -> p.to_base(), on Err(_) -> -1, end;
    }`,n>0 && n<=65535?BigInt(n):-1n);
  console.log('PASS dynamic',n);
}
for(const id of ['bool','u64','string','f64','i32','String','Option','Array','Pointer','Arc','Mutex']) {
  await check(`define newtype ${id}(i64); fnc main() -> i64 {
      val ${id} x = ${id}.from_const(7); return x.to_base(); }`,'E_SYNTAX');
  console.log('PASS reserved',id);
}
await check('define newtype ArrayId(i64); fnc main() -> i64 { val ArrayId x = ArrayId.from_const(7); return x.to_base(); }',7n);
console.log('PASS distinct ArrayId');
for(const [expr,want] of [
  ['20 - 5 - 3',12n],['20 - (5 - 3)',18n],['3 + 4 * 5',23n],
  [Array(250).fill('1').join(' + '),250n]
]) await check('pub fnc main(): int { return '+expr+'; }',want);
console.log('PASS grouping, precedence and long operator chain');
