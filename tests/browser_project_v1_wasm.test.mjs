// Real compiler Wasm -> real guest Wasm, not a JavaScript source evaluator.
import test from 'node:test';
import assert from 'node:assert/strict';
import {readFile, readdir} from 'node:fs/promises';
const path = process.env.ATTO_RUST_WASM_COMPILER;
assert.ok(path, 'provide exact candidate compiler Wasm');
const {instance} = await WebAssembly.instantiate(await readFile(path), {});
const api = instance.exports;
assert.equal(api.abi_version(), 2);
assert.equal(typeof api.compile_project_v1, 'function');
function pack(files, entry=0) {
  const header=Buffer.alloc(8); header.write('ATP1'); header.writeUInt16LE(files.length,4); header.writeUInt16LE(entry,6);
  return Buffer.concat([header,...files.flatMap(([name,src])=>{
    const p=Buffer.from(name),s=Buffer.from(src),h=Buffer.alloc(6);
    h.writeUInt16LE(p.length);h.writeUInt32LE(s.length,2);return [h,p,s];
  })]);
}
const main='use namespace demo; import * as math from "./math.atto"; import * as fee from "./fee.atto"; import * as tax from "./tax.atto"; import * as discount from "./discount.atto"; pub fnc main(): int { return math.double(20)+fee.amount()+tax.amount()-discount.amount(); }';
const files=[['main.atto',main],['math.atto','use namespace math; fnc twice(int x): int { return x+x; } pub fnc double(int x): int { return twice(x); }'],['fee.atto','use namespace fee; pub fnc amount(): int { return 3; }'],['tax.atto','use namespace tax; pub fnc amount(): int { return 1; }'],['discount.atto','use namespace discount; pub fnc amount(): int { return 2; }']];
function compile(bytes, invoke = api.compile_project_v1) {
  assert.ok(bytes.length<=api.input_capacity());
  new Uint8Array(api.memory.buffer,api.input_ptr(),bytes.length).set(bytes);
  const status=invoke(bytes.length);
  if(status!==0){assert.equal(api.result_length(),0);return null;}
  return new Uint8Array(api.memory.buffer,api.result_ptr(),api.result_length()).slice();
}
test('editable package manifest selects the source provider and retires invalid results', async () => {
  const invoke = api.compile_project_package_v1;
  assert.equal(typeof invoke, 'function');
  const project = pack([
    ['main.atto', "import namespace math from pkg 'demo'; pub fnc main(): int { return math.answer(); }"],
    ['math.atto', 'use namespace math; pub fnc answer(): int { return 42; }'],
    ['other.atto', 'use namespace math; pub fnc answer(): int { return 43; }'],
  ]);
  function runPackage(provider) {
    const manifest = Buffer.from(`[package]\nname = "demo"\nversion = "0.1.0"\n[namespaces]\nmath = "${provider}"\n`);
    const header = Buffer.alloc(6);
    header.write('ATM1');
    header.writeUInt16LE(manifest.length, 4);
    return compile(Buffer.concat([header, manifest, project]), invoke);
  }
  for (const [provider, value] of [['math.atto', 42n], ['other.atto', 43n]]) {
    const guest = await WebAssembly.instantiate(runPackage(provider), {});
    assert.equal(guest.instance.exports.main(), value);
    assert.deepEqual(WebAssembly.Module.imports(guest.module), []);
  }
  assert.equal(runPackage('missing.atto'), null);
  assert.equal(api.result_length(), 0);
  assert.equal(api.project_error_file_v1(), 0);
  // An error names the record it is in: 1 is the first one.
  const wrong = pack([
    ['main.atto', "import namespace math from pkg 'demo'; pub fnc main(): int { return math.answer(); }"],
    ['math.atto', 'use namespace math; pub fnc answer(): int { return oops; }'],
  ]);
  const manifest = Buffer.from('[package]\nname = "demo"\nversion = "0.1.0"\n[namespaces]\nmath = "math.atto"\n');
  const header = Buffer.alloc(6);
  header.write('ATM1');
  header.writeUInt16LE(manifest.length, 4);
  assert.equal(compile(Buffer.concat([header, manifest, wrong]), invoke), null);
  assert.equal(api.project_error_file_v1(), 2);
});

test('entry-owned records link in packages, and `internal` keeps them to the entry', async () => {
  const manifest = Buffer.from('[package]\nname = "demo"\nversion = "0.1.0"\n');
  const header = Buffer.alloc(6);
  header.write('ATM1');
  header.writeUInt16LE(manifest.length, 4);
  const packageBuild = (records, entry = 0) => compile(
    Buffer.concat([header, manifest, pack(records, entry)]), api.compile_project_package_v1);
  async function execute(bytes, value = 42n) {
    const diagnostics = new TextDecoder().decode(new Uint8Array(api.memory.buffer, api.error_ptr(), 512)).split('\0', 1)[0];
    assert.ok(bytes, diagnostics || 'compilation did not emit a guest');
    const {instance, module} = await WebAssembly.instantiate(bytes, {});
    assert.deepEqual(WebAssembly.Module.imports(module), []);
    assert.equal(instance.exports.main(), value);
  }

  const record = 'define record Reading as int value; end';
  await execute(packageBuild([['main.atto', record + ' pub fnc main(): int { let entry = Reading{value: 42}; return entry.value; }']]));
  const root = "import fnc amount from './provider.atto'; " + record +
    ' pub fnc main(): int { let entry = Reading{value: 40}; return entry.value + amount(); }';
  const records = [['main.atto', root], ['provider.atto', 'pub fnc amount(): int { return 2; }']];
  const expected = packageBuild(records);
  await execute(expected);
  assert.deepEqual(packageBuild([...records].reverse(), 1), expected);
  const capture = "import fnc amount from './provider.atto'; " + record +
    ' pub fnc main(): int { return 42; }';
  // Files of one folder share their names (atto-spec 2026-12-31-same-namespace-access).
  const user = ['provider.atto', 'pub fnc amount(Reading item): int { return item.value; }'];
  await execute(packageBuild([['main.atto', capture], user]));
  assert.equal(packageBuild([['main.atto', capture.replace('define record', 'internal define record')], user]), null);
  await execute(packageBuild(records));
});

test('constant and function import groups resolve one provider with checked visibility and kinds', async () => {
  const provider = 'use namespace config; define pub const int limit = 19; define const int offset = 3; pub fnc add(int n): int { return offset + n; }';
  const body = 'pub fnc main(): int { return increase(threshold) + 20; }';
  const clauses = [
    'import const (limit as threshold), fnc (add as increase) from "./config.atto";',
    'import [fnc add as increase, const limit as threshold] from "./config.atto";',
    'import fnc add as increase from "./config.atto"; import const limit as threshold from "./config.atto";',
  ];
  const manifest = Buffer.from('[package]\nname = "demo"\nversion = "0.1.0"\n');
  const header = Buffer.alloc(6);
  header.write('ATM1');
  header.writeUInt16LE(manifest.length, 4);
  const build = (root, source = provider) => {
    const project = pack([['main.atto', root], ['config.atto', source]]);
    return [compile(project), compile(Buffer.concat([header, manifest, project]), api.compile_project_package_v1)];
  };
  for (const clause of clauses) {
    for (const bytes of build(`${clause} ${body}`)) {
      assert.ok(bytes, clause);
      const {instance, module} = await WebAssembly.instantiate(bytes, {});
      assert.deepEqual(WebAssembly.Module.imports(module), []);
      assert.equal(instance.exports.main(), 42n);
    }
  }
  for (const clause of [
    clauses[0].replace('limit as threshold', 'offset as threshold'),
    clauses[0].replace('limit as threshold', 'add as threshold'),
    clauses[0].replace('add as increase', 'limit as increase'),
    clauses[2].replace('limit as threshold', 'limit as increase'),
    clauses[0].replace('./config.atto', '../config.atto'),
  ]) {
    assert.deepEqual(build(`${clause} ${body}`), [null, null], clause);
  }
  assert.deepEqual(build(`${clauses[0]} ${body}`, provider.replace('offset + n', 'threshold + n')), [null, null]);
});

test('package entry can combine builtin and local imports without sharing its builtin authority', async () => {
  const manifest = Buffer.from('[package]\nname = "demo"\nversion = "0.1.0"\n');
  const header = Buffer.alloc(6);
  header.write('ATM1');
  header.writeUInt16LE(manifest.length, 4);
  const build = (root, provider) => compile(Buffer.concat([
    header, manifest, pack([['main.atto', root], ['math.atto', provider]]),
  ]), api.compile_project_package_v1);
  const local = "import fnc (answer) from './math.atto';";
  const builtin = 'import core.num.{fnc clamp as bound};';
  const body = 'pub fnc main(): int { return bound(answer(), 0, 100); }';
  const publicProvider = 'pub fnc answer(): int { return 42; }';
  const shared = 'fnc answer(): int { return 42; }';
  for (const [root, provider] of [
    [`${builtin} ${local} ${body}`, publicProvider],
    [`${local} ${builtin} ${body}`, publicProvider],
    [`${local} import namespace num from core.num; pub fnc main(): int { return num.clamp(answer(), 0, 100); }`, publicProvider],
    // A file of the same folder may import a name without `pub`.
    [`${builtin} ${local} ${body}`, shared],
  ]) {
    const bytes = build(root, provider);
    assert.ok(bytes, root);
    const {instance, module} = await WebAssembly.instantiate(bytes, {});
    assert.deepEqual(WebAssembly.Module.imports(module), []);
    assert.equal(instance.exports.main(), 42n);
  }
  assert.equal(build(`${builtin} ${local} ${body}`,
    'pub fnc answer(): int { return num.clamp(42, 0, 100); }'), null);
  assert.equal(build(`${builtin} import fnc (answer as bound) from "./math.atto"; ${body}`, publicProvider), null);
  assert.equal(build(`${builtin} ${local} ${body}`, `internal ${shared}`), null);
});

test('five files compile and execute with deterministic output; failed request retires old artifact',async()=>{
  const bytes=compile(pack(files));assert.ok(bytes,'project compilation failed');
  assert.ok(WebAssembly.validate(bytes));
  const {instance:guest}=await WebAssembly.instantiate(bytes,{});
  assert.equal(guest.exports.main(),42n);
  assert.deepEqual(compile(pack(files)),bytes);
  assert.equal(compile(pack(files.slice(0,4))),null);
  assert.equal(compile(pack([...files,['main.atto',main]])),null);
  assert.equal(api.compile_project_v1(-1),1);
  assert.equal(api.result_length(),0);
  assert.deepEqual(compile(pack(files)),bytes);
});

test('optional diagnostic ordinal is request-local and resets across modes',()=>{
  assert.equal(typeof api.project_error_file_v1,'function');
  const broken=files.map(([p,s])=>[p,p==='math.atto'?'pub fnc double(int x): int { return @; }':s]);
  assert.equal(compile(pack(broken)),null);
  assert.equal(api.project_error_file_v1(),2);
  const reordered=[broken[1],broken[0],...broken.slice(2)];
  assert.equal(compile(pack(reordered,1)),null);
  assert.equal(api.project_error_file_v1(),1);
  assert.equal(compile(pack(files.slice(0,4))),null);
  assert.equal(api.project_error_file_v1(),1);
  const mismatch=files.map(([p,s])=>[p,p==='math.atto'?'pub fnc double(int x): int { return true; }':s]);
  assert.equal(compile(pack(mismatch)),null);
  assert.equal(api.project_error_file_v1(),2);
  assert.equal(compile(pack([mismatch[1],mismatch[0],...mismatch.slice(2)],1)),null);
  assert.equal(api.project_error_file_v1(),1);
  assert.equal(compile(Buffer.from('ATP1')),null);
  assert.equal(api.project_error_file_v1(),0);
  assert.equal(compile(pack(broken)),null);
  assert.equal(api.project_error_file_v1(),2);
  assert.ok(compile(pack(files)));
  assert.equal(api.project_error_file_v1(),0);
  assert.equal(compile(pack(broken)),null);
  assert.equal(api.compile(-1),1);
  assert.equal(api.project_error_file_v1(),0);
  assert.equal(api.result_length(),0);
});

test('root and dependencies with overlapping scalar return positions keep their identities',()=>{
  const rootMismatch=files.map(([p,s])=>[p,p==='main.atto'?s.replace(/return math\.double[^;]+;/,'return true;'):s]);
  assert.equal(compile(pack(rootMismatch)),null);
  assert.equal(api.project_error_file_v1(),1);
  const root='import * as a from "./a.atto"; import * as b from "./b.atto"; pub fnc main(): int { return a.value()+b.value(); }';
  const good='pub fnc value(): int { return 42; }';
  const bad='pub fnc value(): int { return true; }';
  assert.equal(compile(pack([['main.atto',root],['a.atto',good],['b.atto',bad]])),null);
  assert.equal(api.project_error_file_v1(),3);
  assert.equal(compile(pack([['b.atto','pub fnc value(): bool { return 42; }'],['main.atto',root],['a.atto',good]],1)),null);
  assert.equal(api.project_error_file_v1(),1);
});

test('verified direct scalar body diagnostics extend beyond returns',()=>{
  for(const source of ['pub fnc double(int x): int { return x + true; }',
    'pub fnc double(int x): int { val a: int = true; return x; }',
    'pub fnc double(int x): int { return missing; }']){
    const broken=files.map(([p,s])=>[p,p==='math.atto'?source:s]);
    assert.equal(compile(pack(broken)),null);
    assert.equal(api.project_error_file_v1(),2);
  }
});

test('nested verified scalar control flow keeps diagnostic file identity',()=>{
  for(const source of [
    'pub fnc double(int x): int { if true then return x + false; else return x; fi }',
    'pub fnc double(int x): int { while true do val y: int = false; done return x; }',
    'pub fnc double(int x): int { loop { val y: int = false; break; } return x; }'
  ]) {
    const broken=files.map(([p,s])=>[p,p==='math.atto'?source:s]);
    assert.equal(compile(pack(broken)),null);
    assert.equal(api.project_error_file_v1(),2);
    assert.equal(compile(pack([broken[1],broken[0],...broken.slice(2)],1)),null);
    assert.equal(api.project_error_file_v1(),1);
  }
});

test('qualified and sibling argument failures retain caller file identity',()=>{
  const root=files.map(([p,s])=>[p,p==='main.atto'?s.replace('math.double(20)','math.double(true)'):s]);
  assert.equal(compile(pack(root)),null);
  assert.equal(api.project_error_file_v1(),1);
  const sibling=files.map(([p,s])=>[p,p==='math.atto'?s.replace('return twice(x)','return twice(true)'):s]);
  assert.equal(compile(pack(sibling)),null);
  assert.equal(api.project_error_file_v1(),2);
});


test('opt-in transitive compiler emits and executes real diamond guest',async()=>{
  assert.equal(typeof api.compile_project_transitive_v1,'function');
  function transitive(files,entry=0){
    const bytes=pack(files,entry);
    new Uint8Array(api.memory.buffer,api.input_ptr(),bytes.length).set(bytes);
    if(api.compile_project_transitive_v1(bytes.length)!==0){
      assert.equal(api.result_length(),0);return null;
    }
    return new Uint8Array(api.memory.buffer,api.result_ptr(),api.result_length()).slice();
  }
  const root="import a from './a.atto'; import b from './b.atto'; pub fnc main(): int { return a()+b(); }";
  const a="import value from './shared.atto'; pub fnc a(): int { return value(); }";
  const b="import * as common from './shared.atto'; pub fnc b(): int { return common.value(); }";
  const shared="pub fnc value(): int { return 21; }";
  const project=[['main.atto',root],['a.atto',a],['b.atto',b],['shared.atto',shared]];
  const wasm=transitive(project);assert.ok(wasm);assert.ok(WebAssembly.validate(wasm));
  assert.equal((await WebAssembly.instantiate(wasm,{})).instance.exports.main(),42n);
  assert.deepEqual(transitive([project[3],project[1],project[2],project[0]],3),wasm);
  assert.equal(transitive(project.slice(0,3)),null);
  assert.equal(api.project_error_file_v1(),2);
  assert.equal(transitive([project[0],['a.atto',"import main from './main.atto'; pub fnc a(): int { return main(); }"],project[2],project[3]]),null);
  assert.equal(api.project_error_file_v1(),2);
  assert.equal(transitive([project[0],project[1],project[2],['shared.atto',"pub fnc value(): int { return true; }"]]),null);
  assert.equal(api.project_error_file_v1(),4);
  assert.equal(transitive([['main.atto',"import * as shared from './shared.atto'; pub fnc main(): int { return 42; }"],project[3]]),null);
  assert.equal(api.project_error_file_v1(),1);
  assert.deepEqual(transitive(project),wasm);
  assert.equal(api.project_error_file_v1(),0);
});


test('single explicit fnc selector executes; a missing class stays an error',async()=>{
  const dep='fnc hidden(int x): int { return x; } pub fnc double(int x): int { return x+x; }';
  const plain="import double as calc from './math.atto'; pub fnc main(): int { return calc(21); }";
  const typed="import fnc double as calc from './math.atto'; pub fnc main(): int { return calc(21); }";
  const grouped="import fnc [double as calc] from './math.atto'; pub fnc main(): int { return calc(21); }";
  const invoke=(fn,records,entry)=>{
    const bytes=pack(records,entry);
    new Uint8Array(api.memory.buffer,api.input_ptr(),bytes.length).set(bytes);
    const status=fn(bytes.length);
    if(status!==0){assert.equal(status,1);assert.equal(api.result_length(),0);return null;}
    return new Uint8Array(api.memory.buffer,api.result_ptr(),api.result_length()).slice();
  };
  let executions=0,denials=0;
  for(const fn of [api.compile_project_v1,api.compile_project_transitive_v1]){
    const expected=invoke(fn,[['main.atto',plain],['math.atto',dep]],0);assert.ok(expected);
    for(const root of [plain,typed,grouped])for(const reverse of [false,true]){
      const records=[['main.atto',root],['math.atto',dep]];
      if(reverse)records.reverse();
      const wasm=invoke(fn,records,reverse?1:0);
      assert.deepEqual(wasm,expected);
      const {instance}=await WebAssembly.instantiate(wasm,{});
      assert.equal(instance.exports.main(),42n);assert.equal(instance.exports.panic_code.value,0);executions++;
    }
    for(const [root,code] of [
      ["import fnc hidden from './math.atto'; pub fnc main(): int { return hidden(42); }",'E_PRIVATE'],
      ["import fnc missing from './math.atto'; pub fnc main(): int { return 42; }",'E_UNBOUND'],
      ["import class ReplayWindow from './math.atto'; pub fnc main(): int { return 42; }",fn===api.compile_project_v1?'E_UNSUPPORTED':'E_UNBOUND'],
      ["import fnc double from '../math.atto'; pub fnc main(): int { return double(21); }",'E_IMPORT_PATH']
    ])for(const reverse of [false,true]){
      const records=[['main.atto',root],['math.atto',dep]];if(reverse)records.reverse();
      assert.equal(invoke(fn,records,reverse?1:0),null);
      assert.equal(api.project_error_file_v1(),reverse?2:1);
      const message=new TextDecoder().decode(new Uint8Array(api.memory.buffer,api.error_ptr(),512)).split('\0')[0];
      assert.ok(message.includes(code),message);denials++;
      const recovered=invoke(fn,[['main.atto',typed],['math.atto',dep]],0);
      assert.deepEqual(recovered,expected);assert.equal(api.project_error_file_v1(),0);
      assert.equal((await WebAssembly.instantiate(recovered,{})).instance.exports.main(),42n);executions++;
    }
  }
  assert.deepEqual([executions,denials],[28,16]);
  console.log('SINGLE_TYPED_IMPORT_PASS executions='+executions+' denials='+denials+'');
});


const lastError = () => new TextDecoder().decode(new Uint8Array(api.memory.buffer, api.error_ptr(), 512)).split('\0', 1)[0];
const transitive = (records, entry = 0) => compile(pack(records, entry), api.compile_project_transitive_v1);
async function runProject(records, value, entry = 0) {
  const bytes = transitive(records, entry);
  assert.ok(bytes, lastError());
  assert.equal(api.project_error_file_v1(), 0);
  const {instance, module} = await WebAssembly.instantiate(bytes, {});
  assert.deepEqual(WebAssembly.Module.imports(module), []);
  assert.equal(instance.exports.main(), value);
  return bytes;
}

// The same programs that tests/enum_imports.mjs builds as packages.
test('a project imports enums from other files', async () => {
  const folder = new URL('fixtures/enum-imports-v1/', import.meta.url);
  const read = async (path) => [path, await readFile(new URL(path, folder), 'utf8')];
  const atto = async (path) => (await readdir(new URL(path, folder))).filter((name) => name.endsWith('.atto')).sort();
  const support = await Promise.all((await atto('support/')).map((name) => read(`support/${name}`)));
  const counts = {accept: 0, reject: 0};
  for (const name of await atto('./')) {
    const program = await read(name);
    const wanted = program[1].split('\n')[0].split(': ')[1];
    if (name.startsWith('accept-')) {
      const bytes = await runProject([program, ...support], BigInt(wanted));
      assert.deepEqual(transitive([...support, program], support.length), bytes, `${name}: the order of the files matters`);
      counts.accept += 1;
    } else {
      assert.equal(transitive([program, ...support]), null, name);
      assert.ok(lastError().includes(wanted), `${name}: ${lastError()}`);
      counts.reject += 1;
    }
  }
  assert.deepEqual(counts, {accept: 14, reject: 18});
});

test('a project shares constants between its files', async () => {
  const limits = ['limits.atto', `use namespace limits;
define const int base = 20;
define pub const int max as base * 2;
define pub const string unit = "m" + "s";`];
  const main = ['main.atto', `import const max, unit as of_time from "./limits.atto";
define const int extra = max / 20 > 1 ? 2 : 0;
fnc hidden(int max): int { return max; }
pub fnc main(): int { return (of_time eq "ms" ? max + extra : 0) + hidden(7) - 7; }`];
  await runProject([main, limits], 42n);
  const edit = ([path, source], from, to) => { assert.ok(source.includes(from), from); return [path, source.replace(from, to)]; };
  for (const [records, code, file] of [
    [[edit(main, 'const max', 'const base'), limits], 'E_PRIVATE', 1],
    [[main, edit(limits, 'base * 2', 'base * 9223372036854775807')], 'E_CONST_OVERFLOW', 2],
    [[main, edit(limits, 'int base = 20', 'int base = max')], 'E_CONST_CYCLE', 2],
  ]) {
    assert.equal(transitive(records), null);
    assert.ok(lastError().includes(code), lastError());
    assert.equal(api.project_error_file_v1(), file, lastError());
  }
});

test('a project imports classes, structs and modules, and an error names its file', async () => {
  const shapes = ['shapes.atto', `use namespace shapes;
define pub class Counter as
  let int count;
  pub constructor(int count) { self.count = count; }
  pub add(mut self, int by): int { self.count = self.count + by; return self.count; }
end
define pub struct Point as
  int x;
  int y;
end
define class Hidden as end
pub fnc corner(): Point { return Point{x: 3, y: 4}; }`];
  const area = ['tools/area.atto', 'define pub module area as pub fnc size(int a, int b): int { return a * b; } end'];
  const main = ['main.atto', `import class Counter, type Point, fnc corner from "./shapes.atto";
import module area from "./tools/area.atto";
define enum Mode as Up Down end
pub fnc main(): int {
  let mut counter = new Counter(20);
  val Point p = corner();
  val own = Point{x: 2, y: 1};
  val mode = Mode.Up;
  return counter.add(area.size(p.x, p.y)) + (mode eq Mode.Up ? 10 : 0) + own.x - own.y - 1;
}`];
  const bytes = await runProject([main, shapes, area], 42n);
  assert.deepEqual(transitive([area, shapes, main], 2), bytes);
  // An entry with a type of its own may import plain functions.
  await runProject([['main.atto', 'import fnc half from "./half.atto";\ndefine class Box2 as pub let int n = 84; end\npub fnc main(): int { val b = new Box2(); return half(b.n); }'],
    ['half.atto', 'pub fnc half(int x): int { return 42 + (x - 84); }']], 42n);
  const edit = ([path, source], from, to) => { assert.ok(source.includes(from), from); return [path, source.replace(from, to)]; };
  for (const [records, code, file] of [
    [[edit(main, 'class Counter', 'class Hidden'), shapes, area], 'E_PRIVATE', 1],
    [[edit(main, 'class Counter', 'class Missing'), shapes, area], 'E_UNBOUND', 1],
    [[main, edit(shapes, 'self.count + by', 'self.count + oops'), area], 'E_UNBOUND', 2],
    [[main, shapes, edit(area, 'a * b', 'a * true')], 'E_TYPE', 3],
  ]) {
    assert.equal(transitive(records), null);
    assert.ok(lastError().includes(code), lastError());
    assert.equal(api.project_error_file_v1(), file, lastError());
  }
  assert.equal(transitive([main, shapes]), null);
  assert.ok(lastError().includes('E_IMPORT'), lastError());
  // A project of functions keeps its own linker and messages.
  assert.equal(transitive([['main.atto', 'import fnc half from "./half.atto"; pub fnc main(): int { return half(2); }']]), null);
  assert.ok(lastError().includes('project file not supplied'), lastError());
});

test('explicit local namespace imports execute identically to star aliases and retire rejected artifacts',async()=>{
  const dep='use namespace helpers; fnc hidden(int x): int { return x; } pub fnc double(int x): int { return x+x; }';
  const make=(clause,body='math.double(21)')=>clause+' pub fnc main(): int { return '+body+'; }';
  const roots=[
    make("import * as math from './math.atto';"),
    make("import namespace math from './math.atto';"),
    make("import namespace helpers as math from './math.atto';")
  ];
  let guests=0,denials=0;
  for(const invoke of [api.compile_project_v1,api.compile_project_transitive_v1]){
    assert.equal(typeof invoke,'function');
    const records=root=>[['main.atto',root],['math.atto',dep]];
    const expected=compile(pack(records(roots[0])),invoke);
    assert.ok(expected);
    for(const root of roots)for(const reverse of [false,true]){
      const files=records(root);if(reverse)files.reverse();
      const wasm=compile(pack(files,reverse?1:0),invoke);
      assert.deepEqual(wasm,expected);
      const {instance,module}=await WebAssembly.instantiate(wasm,{});
      assert.deepEqual(WebAssembly.Module.imports(module),[]);
      assert.equal(instance.exports.main(),42n);
      assert.equal(instance.exports.panic_code.value,0);
      guests++;
    }
    for(const [root,code] of [
      [make("import namespace math from './math.atto';",'math.hidden(42)'),'E_PRIVATE'],
      [make("import namespace math from './math.atto';",'math.absent(42)'),'E_UNBOUND'],
      [make("import namespace math from '../math.atto';",'42'),'E_IMPORT_PATH'],
      [make("import namespace math from './missing.atto';",'42'),'E_IMPORT'],
      [make("import namespace helpers as math from './math.atto'; import * as math from './math.atto';",'42'),'E_DUPLICATE']
    ])for(const reverse of [false,true]){
      const files=records(root);if(reverse)files.reverse();
      assert.equal(compile(pack(files,reverse?1:0),invoke),null);
      assert.equal(api.result_length(),0);
      const message=new TextDecoder().decode(new Uint8Array(api.memory.buffer,api.error_ptr(),512)).split('\0')[0];
      assert.ok(message.includes(code),message);denials++;
      const recovered=compile(pack(records(roots[1])),invoke);
      assert.deepEqual(recovered,expected);
      assert.equal(api.project_error_file_v1(),0);
      assert.equal((await WebAssembly.instantiate(recovered,{})).instance.exports.main(),42n);
      guests++;
    }
  }
  assert.deepEqual([guests,denials],[32,20]);
});


test('manifest browser compiler executes real module imports and module-owned nominal types', async()=>{
  const lib='export pub module Lib; define module Lib as pub define class Point as pub int x: 42; end pub fnc twice(int x): int { return x+x; } fnc hidden(): int { return 7; } end';
  const manifest=Buffer.from('[package]\nname = "demo"\nversion = "0.1.0"\n');
  const header=Buffer.alloc(6);header.write('ATM1');header.writeUInt16LE(manifest.length,4);
  const invoke=api.compile_project_package_v1;assert.equal(typeof invoke,'function');
  const build=(root,dep,reverse=false)=>{
    const records=[['src/main.atto',root],['src/lib.atto',dep],['src/unused.atto','@']];
    if(reverse)records.reverse();
    return compile(Buffer.concat([header,manifest,pack(records,reverse?2:0)]),invoke);
  };
  const roots=[
    "import module Lib from './lib.atto'; pub fnc main(): int { return Lib.twice(21); }",
    "import module Lib as L from './lib.atto'; pub fnc main(): int { return L.twice(21); }",
    "import module Lib from './lib.atto'; pub fnc main(): int { let p = new Lib.Point(); return p.x; }"
  ];
  const execute=async bytes=>{
    assert.ok(bytes);assert.ok(WebAssembly.validate(bytes));
    const {instance,module}=await WebAssembly.instantiate(bytes,{});
    assert.deepEqual(WebAssembly.Module.imports(module),[]);
    assert.equal(instance.exports.main(),42n);
    assert.equal(instance.exports.panic_code.value,0);
  };
  let guests=0,denials=0;
  for(const root of roots){
    const bytes=build(root,lib);
    await execute(bytes);guests++;
    const reordered=build(root,lib,true);
    assert.deepEqual(reordered,bytes);
    await execute(reordered);guests++;
  }
  for(const [root,provider] of [
    ["import module Lib from './lib.atto'; pub fnc main(): int { return Lib.hidden(); }",lib],
    ["import module Lib from './lib.atto'; pub fnc main(): int { return Lib.twice(true); }",lib],
    ["import module Lib from './missing.atto'; pub fnc main(): int { return 42; }",lib],
    ["import module Lib from './lib.atto'; pub fnc main(): int { return 42; }","pub fnc Lib(): int { return 42; }"],
    ["import module Lib from './lib.atto'; pub fnc main(): int { let p = new Lib.Point(); return p.x; }","export pub module Lib; define module Lib as define class Point as pub int x: 42; end end"],
    ["import class Point from './lib.atto'; pub fnc main(): int { return 42; }",lib]
  ])for(const reverse of [false,true]){
    assert.equal(build(root,provider,reverse),null);
    assert.equal(api.result_length(),0);denials++;
    await execute(build(roots[0],lib));guests++;
  }
  assert.deepEqual([guests,denials],[18,12]);
});


test('mixed local namespace and function selectors execute and reject atomically',async()=>{
  const provider='pub fnc double(int x): int { return x+x; } fnc hidden(int x): int { return x; }';
  const body=' pub fnc main(): int { return math.double(10)+calc(11); }';
  const headers=[
    "import * as math from './lib.atto'; import fnc double as calc from './lib.atto';",
    "import (namespace math, fnc double as calc) from './lib.atto';",
    "import [fnc double as calc, namespace math] from './lib.atto';",
    "import namespace math, fnc double as calc from './lib.atto';"
  ];
  let guests=0,denials=0;
  for(const invoke of [api.compile_project_v1,api.compile_project_transitive_v1]){
    const build=(root,reverse=false)=>{
      const records=[['main.atto',root],['lib.atto',provider]];
      if(reverse)records.reverse();
      return compile(pack(records,reverse?1:0),invoke);
    };
    const expected=build(headers[0]+body);assert.ok(expected);
    const execute=async bytes=>{
      assert.deepEqual(bytes,expected);
      const {instance,module}=await WebAssembly.instantiate(bytes,{});
      assert.deepEqual(WebAssembly.Module.imports(module),[]);
      assert.equal(instance.exports.main(),42n);
      assert.equal(instance.exports.panic_code.value,0);
      guests++;
    };
    for(const header of headers)for(const reverse of [false,true])await execute(build(header+body,reverse));
    for(const clause of [
      '(namespace math, fnc hidden as calc)',
      '(namespace math, fnc absent as calc)',
      '(namespace math, fnc double as math)',
      '(namespace math, class Point)',
      '(namespace math, module Lib)',
      '(namespace math, namespace other)',
      '(namespace math as dotted.alias, fnc double as calc)'
    ])for(const reverse of [false,true]){
      assert.equal(build("import "+clause+" from './lib.atto'; pub fnc main(): int { return 42; }",reverse),null);
      assert.equal(api.result_length(),0);denials++;
      await execute(build(headers[1]+body));
    }
  }
  assert.deepEqual([guests,denials],[44,28]);
});


test('manifest module aliases preserve distinct class identities in either import order', async()=>{
  const alpha='export pub module Alpha; define module Alpha as pub define class Point as pub int x: 42; end pub fnc origin(): Point { return new Point(); } end';
  const beta='export pub module Beta; define module Beta as pub define class Point as pub int x: 7; end pub fnc origin(): Point { return new Point(); } end';
  const manifest=Buffer.from('[package]\nname = "demo"\nversion = "0.1.0"\n');
  const h=Buffer.alloc(6);h.write('ATM1');h.writeUInt16LE(manifest.length,4);
  const build=(header,body,reverse)=>{
    const root=header+' pub fnc main(): int { '+body+' }';
    const files=[['src/main.atto',root],['src/alpha.atto',alpha],['src/beta.atto',beta]];
    if(reverse)files.reverse();
    return compile(Buffer.concat([h,manifest,pack(files,reverse?2:0)]),api.compile_project_package_v1);
  };
  const first="import module Alpha as Beta from './alpha.atto';";
  const second="import module Beta as Gamma from './beta.atto';";
  const body='let Beta.Point p = Beta.origin(); let Gamma.Point q = Gamma.origin(); return p.x+q.x;';
  let guests=0,denials=0;
  for(const header of [first+' '+second,second+' '+first])for(const reverse of [false,true]){
    const run=async()=>{
      const bytes=build(header,body,reverse);assert.ok(bytes);
      const {instance,module}=await WebAssembly.instantiate(bytes,{});
      assert.deepEqual(WebAssembly.Module.imports(module),[]);
      assert.equal(instance.exports.main(),49n);
      assert.equal(instance.exports.panic_code.value,0);guests++;
    };
    await run();
    assert.equal(build(header,'let Beta.Point p = Gamma.origin(); return p.x;',reverse),null);
    assert.equal(api.result_length(),0);denials++;
    await run();
  }
  assert.deepEqual([guests,denials],[8,4]);
});


test('editable manifest standalone class constructor selection executes and fails closed',async()=>{
  const provider='use namespace geometry; pub define class Point as pub int x: 42; end';
  const direct="use namespace demo; import class Point from './point.atto'; pub fnc main(): int { let p = new Point(); return p.x; }";
  const alias="use namespace demo; import class Point as P from './point.atto'; pub fnc main(): int { let p = new P(); return p.x; }";
  const manifest=Buffer.from('[package]\nname = "demo"\nversion = "0.1.0"\n');
  const h=Buffer.alloc(6);h.write('ATM1');h.writeUInt16LE(manifest.length,4);
  const build=(root,dep,reverse=false)=>{
    const records=[['src/main.atto',root],['src/point.atto',dep]];
    if(reverse)records.reverse();
    return compile(Buffer.concat([h,manifest,pack(records,reverse?1:0)]),api.compile_project_package_v1);
  };
  const expected=build(direct,provider);assert.ok(expected);
  let guests=0,denials=0;
  const execute=async bytes=>{
    assert.deepEqual(bytes,expected);
    const {instance,module}=await WebAssembly.instantiate(bytes,{});
    assert.deepEqual(WebAssembly.Module.imports(module),[]);
    assert.equal(instance.exports.main(),42n);
    assert.equal(instance.exports.panic_code.value,0);guests++;
  };
  for(const root of [direct,alias])for(const reverse of [false,true])await execute(build(root,provider,reverse));
  for(const [typed,aliased] of [
    [direct.replace('let p =','let Point p ='),alias.replace('let p =','let P p =')],
    [direct.replace('let p =','let p: Point ='),alias.replace('let p =','let p: P =')]
  ]){
    const canonical=build(typed,provider);assert.ok(canonical);
    for(const root of [typed,aliased])for(const reverse of [false,true]){
      const bytes=build(root,provider,reverse);
      assert.deepEqual(bytes,canonical);
      const {instance,module}=await WebAssembly.instantiate(bytes,{});
      assert.deepEqual(WebAssembly.Module.imports(module),[]);
      assert.equal(instance.exports.main(),42n);
      assert.equal(instance.exports.panic_code.value,0);guests++;
    }
  }
  for(const [root,dep] of [
    [direct,'define class Point as pub int x: 42; end'],
    [direct,'pub define class Other as pub int x: 42; end'],
    [direct,'pub fnc Point(): int { return 42; }'],
    [direct,'pub define class Point as int x: 42; end'],
    ["import class Point from './missing.atto'; pub fnc main(): int { return 0; }",provider],
    ["import class Point from '../..//point.atto'; pub fnc main(): int { return 0; }",provider],
    ["import class Point from './point.atto'; pub fnc main(): int { let Point p = 42; return 0; }",provider],
    ["import class Point from './point.atto'; pub fnc main(): int { let Point = 42; return 0; }",provider],
    ["import class Point from './point.atto'; pub fnc main(): int { let p = new Point(); return p.Point; }",provider],
    ["import class Point as P from './point.atto'; pub fnc main(): int { let p = new AttoLocalClassBridgeV1.Point(); return p.x; }",provider],
    ["import class Point from './point.atto'; import fnc other from './point.atto'; pub fnc main(): int { return 0; }",provider]
  ])for(const reverse of [false,true]){
    assert.equal(build(root,dep,reverse),null);assert.equal(api.result_length(),0);denials++;
    await execute(build(alias,provider));
  }
  assert.deepEqual([guests,denials],[34,22]);
});

// Every spec v2 local import kind, alone and combined, through the one
// editable-manifest lane the /play/create workbench compiles with.
test('editable manifest links and executes every local import kind together',async()=>{
  const math='use namespace math; fnc twice(int x): int { return x + x; } pub fnc double(int x): int { return twice(x); } pub fnc one(): int { return 1; }';
  const lib='export pub module Lib; define module Lib as pub define class Point as pub int x: 40; end fnc base(): int { return 21; } pub fnc twice(int x): int { return x + x; } pub fnc answer(): int { return twice(base()); } end';
  const shapes='use namespace shapes; pub define class Point as pub int x: 40; end';
  const grouped = `use namespace grouped;
    pub define class A as pub int x: 10; end
    pub define class B as pub int y: 19; end
    pub fnc four(): int { return 4; }
    pub fnc nine(): int { return 9; }
    fnc hidden(): int { return 99; }`;
  const manifest=Buffer.from('[package]\nname = "demo"\nversion = "0.1.0"\n');
  const h=Buffer.alloc(6);h.write('ATM1');h.writeUInt16LE(manifest.length,4);
  const providers={'math.atto':math,'lib.atto':lib,'shapes.atto':shapes,'grouped.atto':grouped};
  const build=(root,keep,reverse=false)=>{
    const records=[['main.atto','use namespace demo; '+root],...keep.map(p=>[p,providers[p]])];
    if(reverse)records.reverse();
    return compile(Buffer.concat([h,manifest,pack(records,reverse?records.length-1:0)]),api.compile_project_package_v1);
  };
  const run=async bytes=>{
    assert.ok(bytes);assert.ok(WebAssembly.validate(bytes));
    const {instance,module}=await WebAssembly.instantiate(bytes,{});
    assert.deepEqual(WebAssembly.Module.imports(module),[]);
    assert.equal(instance.exports.main(),42n);
  };
  const M=['math.atto'],L=['lib.atto'],S=['shapes.atto'],G=['grouped.atto'];
  const groupedMain = 'pub fnc main(): int { let a = new A(); let b = new B(); return a.x + b.y + four() + nine(); }';
  const cases=[
    ["import * as m from './math.atto'; pub fnc main(): int { return m.double(21); }",M],
    ["import namespace math from './math.atto'; pub fnc main(): int { return math.double(21); }",M],
    ["import namespace math as m from './math.atto'; pub fnc main(): int { return m.double(21); }",M],
    ["import math from './math.atto'; pub fnc main(): int { return math.double(21); }",M],
    ["import math as m from './math.atto'; pub fnc main(): int { return m.double(21); }",M],
    ["import fnc double from './math.atto'; pub fnc main(): int { return double(21); }",M],
    ["import fnc double as d, one from './math.atto'; pub fnc main(): int { return d(20) + one() + one(); }",M],
    ["import fnc [double as d, one] from './math.atto'; pub fnc main(): int { return d(20) + one() + one(); }",M],
    ["import namespace math, fnc one from './math.atto'; pub fnc main(): int { return math.double(20) + one() + one(); }",M],
    ["import module Lib from './lib.atto'; pub fnc main(): int { return Lib.twice(21); }",L],
    ["import module Lib as L from './lib.atto'; pub fnc main(): int { return L.answer(); }",L],
    ["import module Lib from './lib.atto'; pub fnc main(): int { let p = new Lib.Point(); return p.x + 2; }",L],
    ["import class Point from './shapes.atto'; pub fnc main(): int { let p = new Point(); return p.x + 2; }",S],
    ["import class Point as P from './shapes.atto'; fnc get(P p): int { return p.x; } pub fnc main(): int { let p: P = new P(); return get(p) + 2; }",S],
    [`import class (A, B), fnc (four, nine) from './grouped.atto'; ${groupedMain}`,G],
    [`import (class A, B), [fnc four, nine] from './grouped.atto'; ${groupedMain}`,G],
    [`import [class [A as First, B], fnc (four as get, nine),] from './grouped.atto'; ${groupedMain.replace('new A()', 'new First()').replace('four()', 'get()')}`,G],
    ["import module Lib as L from './lib.atto'; import namespace math from './math.atto'; import fnc one from './math.atto'; import class Point from './shapes.atto'; pub fnc main(): int { let p = new Point(); return p.x - L.twice(1) + math.double(1) + one() + one(); }",[...L,...M,...S]],
  ];
  let guests=0,denials=0;
  for(const [root,keep] of cases){
    const bytes=build(root,keep);
    await run(bytes);guests++;
    const reordered=build(root,keep,true);
    assert.deepEqual(reordered,bytes,root);
    await run(reordered);guests++;
  }
  for(const [root,keep] of [
    ["import fnc twice from './math.atto'; pub fnc main(): int { return twice(21); }",M],
    ["import fnc missing from './math.atto'; pub fnc main(): int { return 42; }",M],
    ["import class double from './math.atto'; pub fnc main(): int { return 42; }",M],
    ["import namespace math from './math.atto'; pub fnc main(): int { return math.twice(21); }",M],
    ["import fnc one from '../math.atto'; pub fnc main(): int { return 42; }",M],
    ["import class Point, fnc one, module x, y from './math.atto'; pub fnc main(): int { return 42; }",M],
    [`import class (A, B) fnc (four, nine) from './grouped.atto'; ${groupedMain}`,G],
    [`import class (A, B), fnc (four, nine, hidden) from './grouped.atto'; ${groupedMain}`,G],
    [`import class (A, B), fnc (four, nine, missing) from './grouped.atto'; ${groupedMain}`,G],
    [`import class (A, B, nine as WrongKind), fnc (four, nine) from './grouped.atto'; ${groupedMain}`,G],
    [`import class (A, B), fnc (four, nine as A) from './grouped.atto'; ${groupedMain}`,G],
    ["import module Lib from './lib.atto'; pub fnc main(): int { return Lib.base(); }",L],
  ]){
    assert.equal(build(root,keep),null,root);assert.equal(api.result_length(),0);denials++;
    await run(build(cases[0][0],M));
  }
  assert.deepEqual([guests,denials],[36,12]);
});

test('persistent integer sequences keep prior snapshots and distinguish List from Vector', async () => {
  const guests = [
    ['val Map<string,int> original = {"a" => 1}; val Map<string,int> next = original.updated("b",42); val Set<int> s = Set.of(1,2); val Set<int> t = s.inserted(3); return next.get("b").unwrap();', 42n],
    ['val Map<string,int> m = {"x" => 6}; val Map<string,int> n = m.updated("x",7); return m.get("x").unwrap() * n.get("x").unwrap();', 42n],
    ['val Set<int> s = Set.of(1,1,2); val Set<int> t = s.inserted(3); val Set<int> u = t.inserted(3); return s.len()*100 + t.len()*10 + u.len();', 233n],
    ['val Vector<int> a = [1,2,3,4]; val Vector<int> b = a.map(|x| -> x * 2); val Vector<int> c = b.filter(|x| -> x > 4); val total = c.reduce(0, |acc,v| -> acc + v); return total;', 14n],
    ['val Vector<int> a = [1,2,3]; val Vector<int> b = a.filter(|x| -> x == 2); val total = b.reduce(0, |acc,v| -> acc + 10 * v); return total + a[2];', 23n],
    ['val Vector<int> a = [9223372036854775807]; val Vector<int> b = a.filter(|x| -> x < 0); val total = b.reduce(1, |acc,v| -> acc + v); return total;', 1n],
    ['const Vector<int> empty = []; val Vector<int> next = empty.appended(42); return next[0];', 42n],
    ['const Vector<int> seed = [1,2]; val Vector<int> next = seed.appended(3); let Vector<int> current = next; set current <- current.updated(0,9); return seed[0]+current[0];', 10n],
    ['val Vector<int> original = [10,20,30]; val changed: Vector<int> = original.updated(1,42); return original[1]+changed[1];', 62n],
    ['val List<int> original = [2,3]; val List<int> prefixed = original.prepended(1); val List<int> empty = []; return prefixed[0]+original[0];', 3n],
    ['let Vector<int> a = [4,8]; val Vector<int> old = a; set a <- a.updated(0,a[1]); return old[0]+a[0];', 12n],
    ['val Vector<int> _items = [42]; return _items[0];', 42n],
  ];
  const rejected = [
    'val Vector<int> _ = [42]; return _[0];',
    'val Map<string,int> m = {"x" => 1}; return m.get("absent").unwrap();',
    'val Map<string,int> m = {"x" => 1, "x" => 2}; return m.len();',
    'val Map<string,int> m = {"x" => true}; return m.len();',
    'val Set<int> s = Set.of(1,2); val Set<int> t = s.inserted(false); return t.len();',
    'val Set<int> s = Set.of(1,2); val Vector<int> t = s; return t[0];',
    'val Vector<int> a = [1]; val Vector<int> b = a.map(|x| -> x > 0); return b[0];',
    'val Vector<int> a = [1]; val Vector<int> b = a.filter(|x| -> x + 1); return 0;',
    'val Vector<int> a = [1]; val Vector<int> b = a.filter(|x| -> x > 0); return b[0];',
    'val Vector<int> a = [1]; val total = a.reduce(0, |x| -> x + 1); return total;',
    'val Vector<int> a = [1]; val Vector<int> b = a.map(|x| -> unknown + 1); return b[0];',
    'val Vector<int> a = []; return a[0];',
    'val Vector<int> a = [1]; return a[1];',
    'val Vector<int> a = [1]; val i = 0; return a[i];',
    'let Vector<int> a = [1]; val Vector<int> b = [2]; set a <- b; return a[0];',
    'val Vector<int> a = [1]; set a <- a.updated(0,2); return a[0];',
    'let Vector<int> a = [1]; a[0] = 2; return a[0];',
    'val Vector<int> a = [1]; val Vector<int> b = a.updated(1,3); return a[0];',
    'const Vector<int> a = [true]; return 1;',
    'val n = 42; const Vector<int> a = [n]; return a[0];',
    'val List<int> a = [1]; val Vector<int> b = a; return b[0];',
    'let Vector<int> a = [1]; val List<int> b = [2]; set a <- b; return a[0];',
    'val Vector<int> a = [1]; val Vector<int> b = a.prepended(2); return b[0];',
    'val List<int> a = [1]; return a;',
    'val Vector<int> a = [' + Array(17).fill(0).join(',') + ']; return a[0];',
  ];
  for (const build of [
    src => compile(Buffer.from(src), api.compile),
    src => compile(pack([['main.atto', src]])),
    src => compile(pack([['main.atto', src]]), api.compile_project_transitive_v1),
  ]) {
    for (const body of rejected) assert.equal(build('pub fnc main(): int {' + body + '}'), null, body);
    for (const [body, expected] of guests) {
      const bytes = build('pub fnc main(): int {' + body + '}');
      assert.ok(bytes, body);
      const {instance, module} = await WebAssembly.instantiate(bytes, {});
      assert.deepEqual(WebAssembly.Module.imports(module), []);
      assert.equal(instance.exports.main(), expected, body);
    }
  }
});

// Keep the source identical across the editor, project and manifest entry points.
function* browserBuilds(source) {
  const project = pack([['main.atto', source]]);
  const manifest = Buffer.from('[package]\nname = "demo"\nversion = "0.1.0"\n');
  const header = Buffer.alloc(6);
  header.write('ATM1');
  header.writeUInt16LE(manifest.length, 4);
  yield ['single', compile(Buffer.from(source), api.compile)];
  yield ['direct', compile(project)];
  yield ['transitive', compile(project, api.compile_project_transitive_v1)];
  yield ['package', compile(Buffer.concat([header, manifest, project]), api.compile_project_package_v1)];
}

async function* browserGuests(source) {
  for (const [mode, bytes] of browserBuilds(source)) {
    if (!bytes) {
      const message = new TextDecoder().decode(new Uint8Array(api.memory.buffer, api.error_ptr(), 512)).split('\0', 1)[0];
      assert.fail(`${mode} rejected ${source} with ${message}`);
    }
    const {instance, module} = await WebAssembly.instantiate(bytes, {});
    assert.deepEqual(WebAssembly.Module.imports(module), []);
    yield instance.exports;
  }
}

async function expectResult(source, value = 42n) {
  for await (const guest of browserGuests(source)) assert.equal(guest.main(), value, source);
}

function expectRejected(source) {
  for (const [mode, bytes] of browserBuilds(source)) assert.equal(bytes, null, `${mode} accepted ${source}`);
}

test('hexadecimal integers share signed boundaries and work with defaulted scalar calls', async () => {
  const identity = 'fnc answer<T=int>(T n): T { return n; }';
  await expectResult(`${identity} pub fnc main(): int { val n = 0x2a; return answer(n); }`);
  await expectResult('pub fnc main(): int { return 0X2_0 + 0b1010; }');
  await expectResult('pub fnc main(): int { return -0x8000_0000_0000_0000; }', -9223372036854775808n);
  await expectResult('pub fnc main(): int { return 0x7fff_ffff_ffff_ffff; }', 9223372036854775807n);
  for (const literal of ['0x', '0x_', '0x2g', '0x8000_0000_0000_0000', '-0x8000_0000_0000_0001']) {
    expectRejected(`pub fnc main(): int { return ${literal}; }`);
  }
  expectRejected(`${identity} pub fnc main(): int { val n = true; return answer(n); }`);
  expectRejected(`${identity} pub fnc main(): int { val n = 42; return answer<_>(n); }`);
});

test('bounded string-keyed maps distinguish presence, absence and proved lookups', async () => {
  const root = body => `pub fnc main(): int { val m: Map<string,int> = {"answer" => 42}; ${body} }`;
  await expectResult('pub fnc main(): int { val m = Map.of(Entry.of("answer", 42)); return m.get_or("answer", 0); }');
  expectRejected('pub fnc main(): int { val Entry = 2; val m = Map.of(Entry.of("answer", 42)); return m.get_or("answer", 0); }');
  await expectResult(root('val string key = "answer"; return m.get(key).expect("missing");'));
  await expectResult(root('return m.get("other").is_none() ? m.get_or("other", 42) : 0;'));
  await expectResult(root('return m.contains_key("answer") && m.get("answer").is_some() ? m.get_or("answer", 0) : 0;'));
  for (const body of [
    'return m.get("other").expect("missing");',
    'return m.get("answer").expect(1);',
    'return m.get_or(1, 0);',
    'val bad = true; return m.get_or("answer", bad);',
    'return m.get_or("answer", unknown);',
    'return m;',
  ]) expectRejected(root(body));
});

test('map replacement and insertion preserve every prior snapshot', async () => {
  const root = `pub fnc main(): int {
    val Map<string,int> original = {"a" => 20};
    val changed: Map<string,int> = original.updated("a", 22);
    val added = changed.updated("b", 2);
    return original.get_or("a", 0) + changed.get_or("a", 0) + added.get_or("b", 0) - added.len();
  }`;
  await expectResult(root);
  for (const bad of [
    root.replace('updated("b", 2)', 'updated(1, 2)'),
    root.replace('updated("b", 2)', 'updated("b", true)'),
    root.replace('changed: Map<string,int>', 'changed: Map<int,int>'),
    root.replaceAll('added', '_'),
    root.replace('{"a" => 20}', '{' + Array.from({length: 16}, (_, i) => `"k${i}" => 1`).join(',') + '}'),
  ]) expectRejected(bad);
});

test('mutable scalar class methods require an exclusive caller and change the same instance', async () => {
  const constructor = 'define class Counter as pub let int value = 40; end';
  const method = 'pub mtd (mut self: Counter) add(int increment): int { self.value = self.value + increment; return self.value; }';
  const declarations = `${constructor} ${method}`;
  const root = `${declarations} pub fnc main(): int {
    let mut counter = new Counter();
    val first = counter.add(1);
    val second = counter.add(1);
    return first + second + counter.value - 83;
  }`;
  await expectResult(root);
  // `val` is `const mut`: its object may change. That of a `const` may not.
  await expectResult(root.replace('let mut counter', 'val counter'));
  const readonly = root.replace('let mut counter', 'let counter');
  if (process.env.ATTO_LEGACY_LOCAL_PERMISSIONS === '1') await expectResult(readonly);
  else expectRejected(readonly);
  const forbidden = [
    root.replace('let mut counter', 'const counter'),
    root.replace('let int value', 'val int value'),
    root.replace('self.value = self.value + increment;', 'set self <- new Counter();'),
    root.replace('(mut self:', '(self:'),
    `${declarations} fnc hidden(Counter counter): int { return counter.add(2); } pub fnc main(): int { return 42; }`,
    `${declarations} pub fnc main(): int { let mut counter = new Counter(); val loan = borrow! counter; val n = counter.add(2); return loan.value + n; }`,
  ];
  for (const source of forbidden) expectRejected(source);
});

test('a typed scalar lambda can be passed to a local forwarding function', async () => {
  const root = `fnc apply(fnc(int)->int transform, int value): int { return transform(value); }
    pub fnc main(): int { val double = |n| : int -> n * 2; return apply(double, 21); }`;
  await expectResult(root);
  await expectResult(root.replace('fnc(int)->int', 'fnc(bool)->int').replace('int value', 'bool value')
    .replace('n * 2', 'n ? 42 : 0').replace('apply(double, 21)', 'apply(double, true)'));
  for (const bad of [
    root.replace('apply(double, 21)', 'apply(double, true)'),
    root.replace('fnc(int)->int', 'fnc(bool)->int'),
    root.replaceAll('double', '_'),
    root.replace('int value', 'int transform').replace('transform(value)', 'transform(transform)'),
    root.replace('|n| : int -> n * 2', '|n| : bool -> n * 2'),
    root.replace('return apply(double, 21);', 'return double;'),
    root.replace('return transform(value);', 'return transform(value) + 1;'),
  ]) expectRejected(bad);
});

test('standard sleep spellings emit one bounded task timer and preserve effect checks', async () => {
  for (const [call, ms] of [['sleep(0ms)', 0n], ['time.sleep(1ms)', 1n], ['std.time.sleep(1s)', 1000n]]) {
    const root = `pub susp fnc main(): int { await ${call}; return 42; }`;
    for await (const task of browserGuests(root)) {
      const handle = task.atto_task_main();
      assert.equal(task.atto_task_resume(handle, 0n), 5);
      assert.equal(task.atto_task_request(handle), ms);
      assert.equal(task.atto_task_resume(handle, 0n), 0);
      assert.equal(task.atto_task_result(handle), 42n);
      task.atto_task_close(handle);
    }
  }
  for (const root of [
    'pub fnc main(): int { await sleep(1ms); return 42; }',
    'pub susp fnc main(): int { await sleep(1); return 42; }',
    'pub susp fnc main(): int { val time = 1; await time.sleep(1ms); return 42; }',
    'pub susp fnc main(): int { await std.time.sleep(); return 42; }',
  ]) expectRejected(root);
  const shadow = 'susp fnc sleep(int value): int { return value; } pub susp fnc main(): int { return await sleep(42); }';
  const {instance} = await WebAssembly.instantiate(compile(Buffer.from(shadow), api.compile), {});
  const task = instance.exports;
  const root = task.atto_task_main();
  assert.equal(task.atto_task_resume(root, 0n), 1);
  const child = task.atto_task_request(root);
  assert.equal(task.atto_task_resume(child, 0n), 0);
  const value = task.atto_task_result(child);
  assert.equal(task.atto_task_resume(root, value), 0);
  assert.equal(task.atto_task_result(root), 42n);
  task.atto_task_close(child);
  task.atto_task_close(root);
});

test('ordinary playground builds recover a typed error from a dynamic zero divisor', async () => {
  const handler = (kind, body, fallback) => `{
    try { return ${body}; }
    catch (err) { if err is type ${kind} { return ${fallback}; } else { throw err; } }
    finally {}
  }`;
  const ratio = 'fnc ratio(int numerator, int denominator): int { return Integer.div_trunc(numerator, denominator); }';
  const source = operand => `${ratio}
    fnc checked(int denominator): int ${handler('DivisionByZeroError', 'ratio(84, denominator)', 73)}
    pub fnc main(): int { return checked(${operand}); }`;
  const overflow = `${ratio}
    fnc checked(int n): int ${handler('DivisionByZeroError', 'ratio(n, -1)', 73)}
    pub fnc main(): int ${handler('ArithmeticOverflowError', 'checked(-9223372036854775808)', 27)}`;
  const unmatched = `${ratio}
    pub fnc main(): int ${handler('DivisionByZeroError', 'ratio(-9223372036854775808, -1)', 73)}`;
  for (const [root, expected] of [[source(2), 42n], [source(0), 73n], [overflow, 27n], [unmatched, null]]) {
    for await (const guest of browserGuests(root)) {
      if (expected === null) {
        assert.throws(() => guest.main(), WebAssembly.RuntimeError);
        assert.equal(guest.panic_code.value, 1);
      } else {
        assert.equal(guest.main(), expected);
        assert.equal(guest.panic_code.value, 0);
      }
    }
  }
  for (const bad of [
    source(0).replace('throw err;', 'return 42;'),
    source(0).replaceAll('err', '_'),
    source(0).replace('throw err;', 'throw other;'),
    source(0).replace('finally {}', 'finally { return 42; }'),
    `import fnc ratio from './ratio.atto'; ${source(0)}`,
  ]) expectRejected(bad);
});
