// Proposed explicit-await admission migration (atto-spec #431).
// Real compiler -> Wasm -> guest execution, not parser-only evidence.
import assert from 'node:assert/strict';
import { mkdtemp, writeFile, readFile, rm, stat } from 'node:fs/promises';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
const attoc = process.env.ATTOC || 'target/debug/attoc';
const root = await mkdtemp(join(tmpdir(), 'atto-await-'));
const header = 'fnc identity(int n): int { return n; }\n';
const unmarked = [
  'return 42 |> await;',
  'return 42 |> await |> identity;',
  'return await 42;',
  'return identity(await 42);',
  'return identity(41) + 1 |> await |> identity;',
  'return 42 |> await |> await;',
  'if false { return await 42; } return 42;',
  'await 42; return 42;',
];
const malformed = [
  'return true |> await;',
  'return 42 |> await(7);',
  'return 42 |> await<int>;',
  'return await true;',
  'return 42 |> std.await;',
];
const cases = [
  ...unmarked.map(body=>({marker:'',body,diagnostic:/\\bE_SUSPEND\\b/})),
  ...malformed.map(body=>({marker:'susp ',body,diagnostic:null})),
  ...malformed.map(body=>({marker:'',body,diagnostic:null})),
  ...['susp','suspends','⧖','∂'].flatMap(marker=>[
    {marker:marker+' ',body:'return await 42;',result:42n},
    {marker:marker+' ',body:'return 42 |> await;',result:42n},
    {marker:marker+' ',body:'return (40 + 2) |> await;',result:42n},
  ]),
];
let positives=0,negatives=0;
try {
  for (const [i,c] of cases.entries()) {
    const src=join(root,i+'.atto'),bin=join(root,i+'.wasm');
    await writeFile(src,header+'pub '+c.marker+'fnc main(): int { '+c.body+' }\n');
    const r=spawnSync(attoc,[src,'-o',bin],{encoding:'utf8',timeout:30000});
    assert.ifError(r.error);
    assert.equal(r.signal,null,c.body);
    if(c.result===undefined){
      assert.equal(r.status,1,c.marker+c.body+' : '+r.stderr);
      if(c.diagnostic)assert.match(r.stderr,c.diagnostic,c.body);
      await assert.rejects(stat(bin),{code:'ENOENT'});
      assert.equal(r.stdout,'','rejected source streamed an artifact');
      negatives++;
      continue;
    }
    assert.equal(r.status,0,c.marker+c.body+' : '+r.stderr);
    const bytes=await readFile(bin);
    assert.ok(WebAssembly.validate(bytes));
    const module=new WebAssembly.Module(bytes);
    assert.deepEqual(WebAssembly.Module.imports(module),[]);
    const {exports:api}=new WebAssembly.Instance(module,{});
    assert.equal(WebAssembly.Module.customSections(module,'atto.task.v1').length,1);
    const h=api.atto_task_main();
    assert.equal(typeof h,'bigint');
    assert.notEqual(h,0n);
    assert.equal(api.atto_task_resume(h,0n),0,'ready value must not publish pending request');
    assert.equal(api.atto_task_result(h),c.result);
    api.atto_task_close(h);
    assert.equal(api.panic_code.value,0);
    positives++;
  }
  assert.equal(positives,12);
  assert.equal(negatives,18);
  console.log('EXPLICIT_READY_AWAIT_PASS positive='+positives+' negative='+negatives);
} finally { await rm(root,{recursive:true,force:true}); }
