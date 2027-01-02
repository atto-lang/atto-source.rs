import assert from 'node:assert/strict';
import {writeFileSync,readFileSync,rmSync,existsSync} from 'node:fs';
import {join,resolve} from 'node:path';
import {spawnSync} from 'node:child_process';

// Compile through the ordinary CLI, with no test-only exports or imports.
export function compileWasm(dir,source,reject){
  const input=join(dir,'program.atto'),out=join(dir,'program.wasm');
  writeFileSync(input,source);
  rmSync(out,{force:true});
  const result=spawnSync(resolve(process.env.ATTOC||'target/debug/attoc'),
    [input,'-o',out],{encoding:'utf8',timeout:30000});
  assert.ifError(result.error);
  assert.equal(result.signal,null);
  if(reject){
    assert.notEqual(result.status,0);
    assert.match(result.stderr,reject);
    assert.ok(!existsSync(out));
    return;
  }
  assert.equal(result.status,0,result.stderr);
  const mod=new WebAssembly.Module(readFileSync(out));
  assert.deepEqual(WebAssembly.Module.imports(mod),[]);
  return new WebAssembly.Instance(mod,{}).exports;
}
