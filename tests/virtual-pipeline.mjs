// Run with node tests/virtual-pipeline.mjs /path/to/attoc
import assert from 'node:assert/strict';
import {mkdtempSync, readFileSync, writeFileSync, rmSync, lstatSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {spawnSync} from 'node:child_process';

const compiler=resolve(process.argv[2]);
const declarations=`
fnc sub(int a,int b): int { return a-b; }
fnc twice(int x): int { return x*2; }
fnc nine(): int { return 9; }
`;
for(const [expr, expected] of [
  ['sub::do 26, 5 |> twice',42n],
  ['sub::call 26, 3 + 2 |> twice',42n],
  ['sub.! 26, 5 |> twice |> twice',84n],
  ['sub::call 26, (5 |> twice)',16n],
  ['sub::do 26, (5 |> twice) |> twice',32n],
  ['sub::do 26, 5 |> sub(4)',17n],
  ['nine::call! |> twice',18n],
  ['nine::do! |> twice',18n],
  ['sub(26,5) |> twice',42n],
  ['sub::do 26, 5 |> sub',null],
  ['sub::call 26, 5 |> twice, 3',null],
  ['nine::call |> twice',null]
]){
  const dir=mkdtempSync(join(tmpdir(),'virtual-pipeline-'));
  try {
    const input=join(dir,'input.atto'), output=join(dir,'guest.wasm');
    writeFileSync(input,declarations+'pub fnc main(): int { return '+expr+'; }');
    const r=spawnSync(compiler,[input,'-o',output],{encoding:'utf8',timeout:60000});
    if(r.error)throw r.error;
    assert.equal(r.status,expected===null?1:0,expr+' '+r.stderr);
    if(expected===null){
      assert.match(r.stderr,/E_[A-Z_]+:/);
      assert.equal(lstatSync(output,{throwIfNoEntry:false}),undefined);
    }else{
      const guest=new WebAssembly.Instance(new WebAssembly.Module(readFileSync(output))).exports;
      assert.equal(guest.main(),expected,expr);
      assert.equal(guest.panic_code.value,0);
    }
  }finally{rmSync(dir,{recursive:true,force:true});}
}
console.log('12 virtual pipeline cases passed');
