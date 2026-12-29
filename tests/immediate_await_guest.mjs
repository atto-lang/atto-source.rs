// Real compiler -> Wasm -> guest execution, not just parser acceptance.
import assert from 'node:assert/strict';
import { mkdtemp, writeFile, readFile, rm, stat } from 'node:fs/promises';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
const attoc = process.env.ATTOC || 'target/debug/attoc';
const root = await mkdtemp(join(tmpdir(), 'atto-await-'));
const header = 'fnc identity(int n): int { return n; }\n';
const cases = [
  ['return 42 |> await;', 42n],
  ['return 42 |> await |> identity;', 42n],
  ['return await 42;', 42n],
  ['val x = 3; return await x;', 3n],
  ['val x = true; return await x;', null],
  ['return identity(await 42);', 42n],
  ['return identity(41) + 1 |> await |> identity;', 42n],
  ['return 42 |> await |> await;', 42n],
  ['return true |> await;', null],
  ['return 42 |> await(7);', null],
  ['return 42 |> await<int>;', null],
  ['return await true;', null],
  ['return 42 |> std.await;', null],
];
try {
  for (const [i, [body, expected]] of cases.entries()) {
    const src = join(root, i + '.atto'), bin = join(root, i + '.wasm');
    await writeFile(src, header + 'pub susp fnc main(): int { ' + body + ' }\n');
    const r = spawnSync(attoc, [src, '-o', bin], {encoding:'utf8', timeout:30000});
    assert.ifError(r.error);
    if (expected === null) {
      assert.notEqual(r.status, 0, body);
      await assert.rejects(stat(bin), {code:'ENOENT'});
      continue;
    }
    assert.equal(r.status, 0, body + ': ' + r.stderr);
    const bytes = await readFile(bin);
    assert.ok(WebAssembly.validate(bytes), body);
    const {instance} = await WebAssembly.instantiate(bytes, {atto:{}});
    const api = instance.exports;
    const handle = api.atto_task_main();
    // The recovered task ABI deliberately cooperates once at every
    // explicit ready-int await (task_abi_v1 checks [6,6,6,0]).
    // This historical guest corpus checks exact per-case traces, not
    // arbitrary retries or an unbounded loop that could hide livelock.
    const cooperativeTurns = [1,1,1,1,null,1,1,2,null,null,null,null,null][i];
    assert.ok(Number.isInteger(cooperativeTurns) && cooperativeTurns >= 1, body);
    for (let turn = 0; turn < cooperativeTurns; turn++) {
      assert.equal(api.atto_task_resume(handle, 0n), 6, body);
    }
    assert.equal(api.atto_task_resume(handle, 0n), 0, body);
    assert.equal(api.atto_task_result(handle), expected, body);
    api.atto_task_close(handle);
    assert.equal(instance.exports.panic_code.value, 0, body);
  }
  // Every previously valid explicit await must fail in an unmarked caller,
  // even in an unreachable branch; ordinary int code remains executable.
  let effectNegatives = 0;
  for (const [i, [body, expected]] of cases.entries()) {
    if (expected === null) continue;
    const src = join(root, 'unmarked-' + i + '.atto'), bin = join(root, 'unmarked-' + i + '.wasm');
    await writeFile(src, header + 'pub fnc main(): int { ' + body + ' }\n');
    const r = spawnSync(attoc, [src, '-o', bin], {encoding:'utf8', timeout:30000});
    assert.ifError(r.error); assert.equal(r.signal, null);
    assert.equal(r.status, 1, body + ': ' + r.stderr);
    assert.match(r.stderr, /\bE_(?:SUSPEND|EFFECT)\b/);
    await assert.rejects(stat(bin), {code:'ENOENT'});
    effectNegatives++;
  }
  const dead = join(root, 'unmarked-dead.atto'), deadBin = join(root, 'unmarked-dead.wasm');
  await writeFile(dead, 'pub fnc main(): int { if false { return await 41; } return 42; }\n');
  const rejected = spawnSync(attoc, [dead, '-o', deadBin], {encoding:'utf8', timeout:30000});
  assert.ifError(rejected.error); assert.equal(rejected.signal, null);
  assert.equal(rejected.status, 1); assert.match(rejected.stderr, /\bE_(?:SUSPEND|EFFECT)\b/);
  await assert.rejects(stat(deadBin), {code:'ENOENT'});
  const plain = join(root, 'plain.atto'), plainBin = join(root, 'plain.wasm');
  await writeFile(plain, header + 'pub fnc main(): int { return identity(42); }\n');
  const ordinary = spawnSync(attoc, [plain, '-o', plainBin], {encoding:'utf8', timeout:30000});
  assert.ifError(ordinary.error); assert.equal(ordinary.signal, null);
  assert.equal(ordinary.status, 0, ordinary.stderr);
  const {instance: plainGuest} = await WebAssembly.instantiate(await readFile(plainBin), {});
  assert.equal(plainGuest.exports.main(), 42n);
  console.log('PASS ' + cases.length + ' marked immediate await guest/rejection cases; ' +
    (effectNegatives + 1) + ' unmarked negative cases; 1 ordinary main control');
} finally { await rm(root, {recursive:true,force:true}); }
