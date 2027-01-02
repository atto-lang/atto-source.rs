// Real source -> compiler CLI -> Wasm. No host evaluation of the result.
import assert from 'node:assert/strict';
import {mkdtempSync, writeFileSync, readFileSync, rmSync, existsSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {spawnSync} from 'node:child_process';
const compiler=resolve(process.env.ATTOC || 'target/debug/attoc');
const dir=mkdtempSync(join(tmpdir(),'atto-select-default-'));
// Historical lexical select is now a rejection, not a guest positive.
const positive=[
  "pub fnc main(): int { return 42; }",
  "pub fnc main(): int { val n: int = 40; return n + 2; }"
];
const negative=[
  "pub fnc main(): int { do select { default: -> { return 42; } } return 99; }",
  "pub fnc main(): int { do select first over default: { return 42; } end return 99; }",
  "pub fnc main(): int { let n: int = 40; do select fair { default: { set n <- n + 2; } } return n; }",
  "pub fnc main(): int { do select random over default: { do select { default: { return 42; } } } end return 99; }",
  "pub fnc main(): int { let n: int = 0; loop { do select { default: { set n <- n + 1; if n < 42 then continue; fi break; } } } return n; }",
  "pub fnc main(): int { do select {} return 0; }",
  "pub fnc main(): int { return select(3) { default: -> { return 42; } }; }",
  "pub fnc main(): int { return select<int>(3) over default: -> { return 42; } end; }",
  "pub fnc main(): int { return await select<int>(3) { default: -> { return 42; } }; }",
  "pub fnc main(): int { return nb select(3) over default: -> { return 42; } end; }",
  "pub fnc main(): int { do select(3) { default: {} } return 0; }",
  "pub fnc main(): int { return try select(0) { default: -> { return 42; } }; }",
  "pub fnc main(): int { do select over end return 0; }",
  "pub fnc main(): int { do select { default: -> -> {} } return 0; }",
  "pub fnc main(): int { do select over default: => {} end return 0; }",
  "pub fnc main(): int { do select { default: {} default: {} } return 0; }",
  "pub fnc main(): int { do select { when readch ch: val v {} } return 0; }",
  "pub fnc main(): int { do select { default: {} when readch ch: val v {} } return 0; }",
  "pub fnc main(): int { do nb select { default: {} } return 0; }",
  "pub fnc main(): int { nb select { default: {} } return 0; }",
  "pub fnc main(): int { select { default: {} } return 0; }",
  "pub fnc main(): int { val x = select { default: { return 42; } }; return x; }",
  "pub fnc main(): int { do select<int> over default: {} end return 0; }",
  "pub fnc main(): int { do select { default: { val hidden = 42; } } return hidden; }",
  "pub fnc main(): int { do select { default: { return true; } } return 0; }",
  "pub fnc main(): int { do select { default: { break; } } return 0; }"
];
function compile(source) {
  const input=join(dir,'source.atto'),output=join(dir,'guest.wasm');
  rmSync(output,{force:true});writeFileSync(input,source);
  const r=spawnSync(compiler,[input,'-o',output],{encoding:'utf8',timeout:30000});
  assert.ifError(r.error);assert.equal(r.signal,null);
  return {r,output};
}
try {
  for(const source of positive) {
    const {r,output}=compile(source);
    assert.equal(r.status,0,source+' '+r.stderr);
    const bytes=readFileSync(output),mod=new WebAssembly.Module(bytes);
    const imports=WebAssembly.Module.imports(mod);
    const host={atto:{print_i64(){throw Error('unexpected output')},print_bool(){throw Error('unexpected output')},print_str(){throw Error('unexpected output')},print_newline(){throw Error('unexpected output')},print_f64(){throw Error('unexpected output')}}};
    for(const imp of imports){assert.equal(imp.module,'atto');assert.equal(imp.kind,'function');assert.ok(Object.hasOwn(host.atto,imp.name));}
    const {exports:e}=new WebAssembly.Instance(mod,host);
    assert.equal(e.main(),42n,source);
    if(e.panic_code)assert.equal(e.panic_code.value,0);
  }
  for(const source of negative) {
    const {r,output}=compile(source);
    assert.equal(r.status,1,source+' '+r.stderr);
    assert.ok(!existsSync(output),'rejected source emitted guest: '+source);
  }
  assert.equal(positive.length,2);assert.equal(negative.length,26);
  console.log('SELECT_MIGRATION_REAL_WASM_PASS scalar_controls=2 rejects=26');
} finally {rmSync(dir,{recursive:true,force:true});}
