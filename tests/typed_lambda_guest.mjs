// Execute the actual compiler's Wasm output; do not simulate lambdas on the host.
import assert from 'node:assert/strict';
import { mkdtemp, writeFile, readFile, rm, access } from 'node:fs/promises';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
const attoc = process.env.ATTOC || fileURLToPath(new URL('../target/debug/attoc', import.meta.url));
const main = body => `pub fnc main(): int { ${body} }\n`;
const zero = ['-> 42','-> { return 42; }','|| { return 42; }','{ -> return 42; }','|| -> 42','-> <int> 42','-> (int) 42','-> int { return 42; }','-> <int> { return 42; }','-> (int) { return 42; }','-> (20 + 22)','-> (20) + 22'];
// Parameter types use the existing direct-call scalar inference profile.
const one = ['|x| : int -> x + 1','|x| => int -> x + 1','|x| -> <int> x + 1','|x| -> (int) x + 1','|x| -> int { return x + 1; }'];
const cases = [...zero.map(h => main('val f = '+h+'; return f();')), ...one.map(h => main('val f = '+h+'; return f(41);'))];
const negatives = [
  main('val f = -> 42; return f(1);'),
  main('val f = -> <bool> 42; return f();'),
  main('val f = -> (bool) 42; return f();'),
  main('val f = -> <int 42; return f();'),
  main('val f = -> (1 + 2) 42; return f();'),
  main('val f = || 42; return f();'),
  main('val f = |x| { return x; }; return f(42);'),
];
const dir = await mkdtemp(join(tmpdir(), 'atto-typed-lambda-'));
try {
  let index = 0;
  for (const source of cases) {
    const src = join(dir, index+'.atto'), out = join(dir, index++ + '.wasm');
    await writeFile(src,source);
    const run = spawnSync(attoc,[src,'-o',out],{encoding:'utf8',timeout:30000});
    assert.ifError(run.error);
    assert.equal(run.status,0,source+'\n'+run.stderr);
    const bytes = await readFile(out);
    assert.ok(WebAssembly.validate(bytes),source);
    const { instance } = await WebAssembly.instantiate(bytes,{atto:{}});
    assert.equal(instance.exports.main(),42n,source);
    assert.equal(instance.exports.panic_code.value,0,source);
    const again = out+'.again';
    const second = spawnSync(attoc,[src,'-o',again],{encoding:'utf8',timeout:30000});
    assert.ifError(second.error);
    assert.equal(second.status,0,source+'\n'+second.stderr);
    assert.deepEqual(await readFile(again),bytes,'nondeterministic emission');
  }
  for (const source of negatives) {
    const src = join(dir,index+'.atto'),out = join(dir,index++ + '.wasm');
    await writeFile(src,source);
    const run = spawnSync(attoc,[src,'-o',out],{encoding:'utf8',timeout:30000});
    assert.ifError(run.error);
    assert.ok(run.status !== null && run.status !== 0 && run.signal === null,source);
    await assert.rejects(access(out),{code:'ENOENT'},source);
  }
  console.log('PASS',cases.length,'actual Wasm lambda guests;',negatives.length,'no-artifact rejections');
} finally { await rm(dir,{recursive:true,force:true}); }
