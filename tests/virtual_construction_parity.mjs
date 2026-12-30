// ATTOC=./target/debug/attoc node tests/virtual_construction_parity.mjs <fixture-directory>
// atto-platform-conformance/fixtures/virtual-construction-v1
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {mkdtempSync,readFileSync,writeFileSync,rmSync,lstatSync,symlinkSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {pathToFileURL} from 'node:url';
const suites = [
  ['named-overloads-v1','6c4fb9f00e52b7322347efbadab8e489c51938b5957e0065bffa341a137def38',26,20],
  ['option-overloads-v1','90b92b44b17f5f00af1b1f35134c09004c5c25fb9ccf62ef2dac68cf90e0809e',17,7],
  ['generic-overloads-v1','c9f64440298c42154bc3e0ed5a88e01b589abfa898658b167f32b1c9b7e74ac9',7,6],
  ['empty-shapes-v1','1b50aa41d42b6918147d11c55dd2ccb123725a8e02cd733dfaaa1ac581c81d35',8,9],
  ['owner-attachments-v1','0fa040f4dd8ef00b28292557a0313c773bcf7b66d77e1eb2546f4987ff64ebb9',9,6],
];
const diagnostics = {
  'inconsistent labels':'E_ARGUMENT_LABEL', 'unknown label':'E_ARGUMENT_LABEL',
  'positional after named':'E_SYNTAX', 'duplicate argument':'E_DUPLICATE',
  'uninferable type parameter':'E_TYPE', 'binding nominal identity':'E_TYPE',
  'overlapping generic signature':'E_DUPLICATE',
  'missing argument':'E_ARITY', 'field count':'E_ARITY', 'field owner':'E_TYPE',
  'argument type':'E_TYPE', 'duplicate constructor':'E_DUPLICATE',
  'missing initialization':'E_STRUCT_INIT', 'duplicate initialization':'E_STRUCT_INIT',
  'unknown member owner':'E_TYPE', 'ambiguous overload':'E_AMBIGUOUS',
};
const dir=mkdtempSync(join(tmpdir(),'atto-parity-'));
try {
  for (const [suite,hash,positive,negative] of suites) {
    const data=readFileSync(join(process.argv[2],suite+'.json'));
    assert.equal(createHash('sha256').update(data).digest('hex'),hash);
    const {cases}=JSON.parse(data);
    assert.equal(cases.length,positive+negative);
    assert.equal(cases.filter(t=>t.expect==='return').length,positive);
    for (const t of cases) {
      const input=join(dir,t.id+'.atto');
      writeFileSync(input,t.source,{flag:'wx'});
      for (const js of [false,true]) {
        const output=input+(js?'.mjs':'.wasm');
        const r=spawnSync(process.env.ATTOC||'./target/debug/attoc',
          [...(js?['--emit=js']:[]),input,'-o',output],{encoding:'utf8',timeout:30000});
        assert.ifError(r.error);
        assert.equal(r.signal,null);
        const context=t.id+' '+output+' '+r.stderr;
        if (t.expect==='reject') {
          assert.equal(r.status,1,context);
          assert.ok(Object.hasOwn(diagnostics,t.reason));
          assert.equal(r.stderr.match(/\bE_[A-Z_]+\b/)?.[0],diagnostics[t.reason],context);
          assert.throws(()=>lstatSync(output),{code:'ENOENT'});
        } else {
          assert.equal(t.expect,'return');
          assert.equal(r.status,0,context);
          const guest=js?(await import(pathToFileURL(output).href)).instantiate({}).exports:
            new WebAssembly.Instance(new WebAssembly.Module(readFileSync(output))).exports;
          assert.equal(guest.main(),BigInt(t.result),context);
        }
      }
    }
    console.log(suite,positive,'returns and',negative,'diagnostics per target');
  }
  const input=join(dir,'publish.atto');
  writeFileSync(input,'define struct A {} fnc main():int{const A a=A::make{};return 42;}');
  const existing=join(dir,'existing.mjs'), link=join(dir,'link.mjs');
  writeFileSync(existing,'export function instantiate(atto={}){\n// user code\n}');
  const original=readFileSync(existing);
  symlinkSync(existing,link);
  for(const output of [existing,link]){
    const result=spawnSync(process.env.ATTOC||'./target/debug/attoc',
      ['--emit=js',input,'-o',output],{encoding:'utf8',timeout:30000});
    assert.ifError(result.error);
    assert.equal(result.status,2);
    assert.match(result.stderr,/E_ARTIFACT_PUBLICATION/);
    assert.deepEqual(readFileSync(existing),original);
    assert.ok(lstatSync(link).isSymbolicLink());
  }
} finally { rmSync(dir,{recursive:true,force:true}); }
