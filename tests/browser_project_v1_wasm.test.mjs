// Real compiler Wasm -> real guest Wasm, not a JavaScript source evaluator.
import test from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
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
});

test('hex literals, scalar generic defaults and entry-owned records execute across browser modes', async () => {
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

  const generic = 'fnc combine<A=int, B=A, C=bool>(A a, B b, C add): A { if add then return a + b; fi return a; }';
  const choose = 'fnc identity<T=int>(T value): T { return value; }';
  for (const root of [
    'pub fnc main(): int { return 0x2a; }',
    'pub fnc main(): int { return 0X2_0 + 0b1010; }',
    `${generic} pub fnc main(): int { return combine<C=bool>(40, 2, true); }`,
    `${generic} pub fnc main(): int { return combine<int, C=bool, B=int>(40, 2, true); }`,
    `${choose} pub fnc main(): int { val n = 0x2a; return identity(n); }`,
    `${choose} pub fnc main(): int { return identity(42); }`,
  ]) {
    const records = [['main.atto', root]];
    await execute(compile(Buffer.from(root), api.compile));
    await execute(compile(pack(records)));
    await execute(compile(pack(records), api.compile_project_transitive_v1));
    await execute(packageBuild(records));
  }
  const minimum = 'pub fnc main(): int { return -0x8000_0000_0000_0000; }';
  await execute(compile(Buffer.from(minimum), api.compile), -9223372036854775808n);
  for (const root of [
    'pub fnc main(): int { return 0x_; }',
    'pub fnc main(): int { return 0x2g; }',
    'pub fnc main(): int { return 0x8000_0000_0000_0000; }',
    'pub fnc main(): int { return -0x8000_0000_0000_0001; }',
    `${generic} pub fnc main(): int { return combine<A=int,A=int>(40, 2, true); }`,
    `${generic} pub fnc main(): int { return combine<A=int,int>(40, 2, true); }`,
    'fnc forward<A=B, B=int>(A value): A { return value; } pub fnc main(): int { return forward(42); }',
  ]) {
    assert.equal(compile(Buffer.from(root), api.compile), null, root);
    assert.equal(packageBuild([['main.atto', root]]), null, root);
  }

  const record = 'define record Reading as int value; end';
  const root = "import fnc amount from './provider.atto'; " + record +
    ' pub fnc main(): int { let entry = Reading{value: 40}; return entry.value + amount(); }';
  const records = [['main.atto', root], ['provider.atto', 'pub fnc amount(): int { return 2; }']];
  const expected = packageBuild(records);
  await execute(expected);
  assert.deepEqual(packageBuild([...records].reverse(), 1), expected);
  const capture = "import fnc amount from './provider.atto'; " + record +
    ' pub fnc main(): int { return 42; }';
  assert.equal(packageBuild([
    ['main.atto', capture], ['provider.atto', 'pub fnc amount(Reading item): int { return item.value; }'],
  ]), null);
  await execute(packageBuild(records));
});

test('standard sleep spellings emit one bounded task timer and preserve effect checks', async () => {
  async function runPending(bytes, ms) {
    assert.ok(bytes);
    const {instance, module} = await WebAssembly.instantiate(bytes, {});
    assert.deepEqual(WebAssembly.Module.imports(module), []);
    const task = instance.exports;
    const handle = task.atto_task_main();
    assert.equal(task.atto_task_resume(handle, 0n), 5);
    assert.equal(task.atto_task_request(handle), ms);
    assert.equal(task.atto_task_resume(handle, 0n), 0);
    assert.equal(task.atto_task_result(handle), 42n);
    task.atto_task_close(handle);
  }
  const manifest = Buffer.from('[package]\nname = "demo"\nversion = "0.1.0"\n');
  const header = Buffer.alloc(6);
  header.write('ATM1');
  header.writeUInt16LE(manifest.length, 4);
  for (const [call, ms] of [['sleep(0ms)', 0n], ['time.sleep(1ms)', 1n], ['std.time.sleep(1s)', 1000n]]) {
    const root = `pub susp fnc main(): int { await ${call}; return 42; }`;
    const project = pack([['main.atto', root]]);
    await runPending(compile(Buffer.from(root), api.compile), ms);
    await runPending(compile(project), ms);
    await runPending(compile(Buffer.concat([header, manifest, project]), api.compile_project_package_v1), ms);
  }
  for (const root of [
    'pub fnc main(): int { await sleep(1ms); return 42; }',
    'pub susp fnc main(): int { await sleep(1); return 42; }',
    'pub susp fnc main(): int { val time = 1; await time.sleep(1ms); return 42; }',
    'pub susp fnc main(): int { await std.time.sleep(); return 42; }',
  ]) {
    assert.equal(compile(Buffer.from(root), api.compile), null, root);
  }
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

test('bounded local string-keyed map literals recall values and report missing keys', async () => {
  const manifest = Buffer.from('[package]\nname = "demo"\nversion = "0.1.0"\n');
  const header = Buffer.alloc(6);
  header.write('ATM1');
  header.writeUInt16LE(manifest.length, 4);
  const packageBuild = project => compile(Buffer.concat([header, manifest, project]), api.compile_project_package_v1);

  for (const root of [
    'pub fnc main(): int { val m: Map<string,int> = {"one" => 2, "answer" => 42}; return m.get_or("answer", 0); }',
    'pub fnc main(): int { val Map<string,int> m = {"answer" => 42}; val string key = "answer"; return m.get(key).expect("missing answer"); }',
    'pub fnc main(): int { val m: Map<string,int> = {}; return m.get("missing").is_none() ? 42 : 0; }',
    'pub fnc main(): int { val m = Map.of(Entry.of("answer", 42)); return m.contains_key("answer") ? m.get_or("answer", 0) : 0; }',
  ]) {
    const project = pack([['main.atto', root]]);
    for (const bytes of [
      compile(Buffer.from(root), api.compile), compile(project),
      compile(project, api.compile_project_transitive_v1), packageBuild(project),
    ]) {
      assert.ok(bytes, root);
      const {instance, module} = await WebAssembly.instantiate(bytes, {});
      assert.deepEqual(WebAssembly.Module.imports(module), []);
      assert.equal(instance.exports.main(), 42n);
    }
  }
  for (const root of [
    'pub fnc main(): int { val m: Map<string,int> = {"same" => 1, "same" => 42}; return m.len(); }',
    'pub fnc main(): int { val m: Map<string,int> = {1 => 42}; return m.len(); }',
    'pub fnc main(): int { val m: Map<string,int> = {"key" => 42}; return m.get_or(1, 0); }',
    'pub fnc main(): int { val m: Map<string,int> = {"key" => 42}; return m; }',
  ]) {
    assert.equal(compile(Buffer.from(root), api.compile), null, root);
    assert.equal(packageBuild(pack([['main.atto', root]])), null, root);
  }
});

test('persistent scalar maps replace and insert keys without mutating earlier values', async () => {
  const root = `pub fnc main(): int {
    val Map<string,int> original = {"a" => 20};
    val replaced: Map<string,int> = original.updated("a", 22);
    val added = replaced.updated("b", 2);
    val present = added.get("b").expect("missing");
    return original.get_or("a", 0) + replaced.get_or("a", 0) + present - added.len();
  }`;
  const manifest = Buffer.from('[package]\nname = "demo"\nversion = "0.1.0"\n');
  const header = Buffer.alloc(6);
  header.write('ATM1');
  header.writeUInt16LE(manifest.length, 4);
  const packageBuild = source => compile(Buffer.concat([
    header, manifest, pack([['main.atto', source]]),
  ]), api.compile_project_package_v1);
  for (const source of [root, root.replaceAll('string,int', 'int,int').replaceAll('"a"', '1').replaceAll('"b"', '2')]) {
    const project = pack([['main.atto', source]]);
    for (const bytes of [compile(Buffer.from(source), api.compile), compile(project),
      compile(project, api.compile_project_transitive_v1), packageBuild(source)]) {
      assert.ok(bytes, source);
      const {instance, module} = await WebAssembly.instantiate(bytes, {});
      assert.deepEqual(WebAssembly.Module.imports(module), []);
      assert.equal(instance.exports.main(), 42n);
    }
  }
  for (const bad of [
    root.replace('updated("b", 2)', 'updated(1, 2)'),
    root.replace('updated("b", 2)', 'updated("b", true)'),
    root.replace('replaced: Map<string,int>', 'replaced: Map<int,int>'),
    root.replace('original.updated("a", 22)', 'nonexistent("a", 22)'),
    root.replace('return original.get_or("a", 0) + replaced.get_or("a", 0) + present - added.len();', 'return original;'),
  ]) {
    assert.equal(compile(Buffer.from(bad), api.compile), null, bad);
    assert.equal(packageBuild(bad), null, bad);
  }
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
  for (const root of [
    `${builtin} ${local} ${body}`,
    `${local} ${builtin} ${body}`,
    `${local} import namespace num from core.num; pub fnc main(): int { return num.clamp(answer(), 0, 100); }`,
  ]) {
    const bytes = build(root, publicProvider);
    assert.ok(bytes, root);
    const {instance, module} = await WebAssembly.instantiate(bytes, {});
    assert.deepEqual(WebAssembly.Module.imports(module), []);
    assert.equal(instance.exports.main(), 42n);
  }
  assert.equal(build(`${builtin} ${local} ${body}`,
    'pub fnc answer(): int { return num.clamp(42, 0, 100); }'), null);
  assert.equal(build(`${builtin} import fnc (answer as bound) from "./math.atto"; ${body}`, publicProvider), null);
  assert.equal(build(`${builtin} ${local} ${body}`, 'fnc answer(): int { return 42; }'), null);
});

test('mutable scalar class methods require an exclusive caller and change the same instance', async () => {
  const constructor = 'define class Counter as pub let int value = 40; end';
  const method = 'pub mtd (mut self: Counter) add(int increment): int { self.value = self.value + increment; return self.value; }';
  const declarations = `${constructor} ${method}`;
  const root = `${declarations} pub fnc main(): int {
    let counter = new Counter();
    val first = counter.add(1);
    val second = counter.add(1);
    return first + second + counter.value - 83;
  }`;
  const manifest = Buffer.from('[package]\nname = "demo"\nversion = "0.1.0"\n');
  const header = Buffer.alloc(6);
  header.write('ATM1');
  header.writeUInt16LE(manifest.length, 4);
  const packageBuild = source => compile(Buffer.concat([
    header, manifest, pack([['main.atto', source]]),
  ]), api.compile_project_package_v1);
  for (const bytes of [compile(Buffer.from(root), api.compile), compile(pack([['main.atto', root]])), packageBuild(root)]) {
    assert.ok(bytes, 'mutable receiver compilation must emit a guest');
    const {instance, module} = await WebAssembly.instantiate(bytes, {});
    assert.deepEqual(WebAssembly.Module.imports(module), []);
    assert.equal(instance.exports.main(), 42n);
  }
  const forbidden = [
    root.replace('let counter', 'val counter'),
    root.replace('(mut self:', '(self:'),
    `${declarations} fnc hidden(Counter counter): int { return counter.add(2); } pub fnc main(): int { return 42; }`,
    `${declarations} pub fnc main(): int { let counter = new Counter(); val loan = borrow! counter; val n = counter.add(2); return loan.value + n; }`,
  ];
  for (const source of forbidden) {
    assert.equal(compile(Buffer.from(source), api.compile), null, source);
    assert.equal(packageBuild(source), null, source);
  }
});

test('local persistent vectors retain earlier values after update and append', async () => {
  const manifest = Buffer.from('[package]\nname = "demo"\nversion = "0.1.0"\n');
  const header = Buffer.alloc(6);
  header.write('ATM1');
  header.writeUInt16LE(manifest.length, 4);
  const packageBuild = records => compile(
    Buffer.concat([header, manifest, pack(records)]), api.compile_project_package_v1);
  const root = `pub fnc main(): int {
    const Vector<int> original = [20, 1];
    val changed: Vector<int> = original.updated(1, 22);
    val Vector<int> extended = changed.appended(original[1]);
    return original[0] + changed[1] + extended[2] - 1;
  }`;
  const records = [['main.atto', root]];
  for (const bytes of [
    compile(Buffer.from(root), api.compile), compile(pack(records)),
    compile(pack(records), api.compile_project_transitive_v1), packageBuild(records),
  ]) {
    assert.ok(bytes);
    const {instance, module} = await WebAssembly.instantiate(bytes, {});
    assert.deepEqual(WebAssembly.Module.imports(module), []);
    assert.equal(instance.exports.main(), 42n);
  }
  for (const bad of [
    root.replace('original.updated(1,', 'original.updated(2,'),
    root.replace('extended[2]', 'extended[3]'),
    root.replace('const Vector<int> original = [20, 1];', 'const Vector<int> original = [20, true];'),
    root.replace('val changed:', 'let changed:'),
    root.replace('return original[0] + changed[1] + extended[2] - 1;', 'return original;'),
  ]) {
    assert.equal(compile(Buffer.from(bad), api.compile), null, bad);
  }
});

test('a typed scalar lambda can be passed to a local forwarding function', async () => {
  const root = `fnc apply(fnc(int)->int transform, int value): int { return transform(value); }
    pub fnc main(): int { val double = |n| : int -> n * 2; return apply(double, 21); }`;
  const manifest = Buffer.from('[package]\nname = "demo"\nversion = "0.1.0"\n');
  const header = Buffer.alloc(6);
  header.write('ATM1');
  header.writeUInt16LE(manifest.length, 4);
  const packageBuild = source => compile(Buffer.concat([
    header, manifest, pack([['main.atto', source]]),
  ]), api.compile_project_package_v1);
  const project = pack([['main.atto', root]]);
  for (const bytes of [compile(Buffer.from(root), api.compile), compile(project),
    compile(project, api.compile_project_transitive_v1), packageBuild(root)]) {
    assert.ok(bytes);
    const {instance, module} = await WebAssembly.instantiate(bytes, {});
    assert.deepEqual(WebAssembly.Module.imports(module), []);
    assert.equal(instance.exports.main(), 42n);
  }
  for (const bad of [
    root.replace('apply(double, 21)', 'apply(double, true)'),
    root.replace('|n| : int -> n * 2', '|n| : bool -> n * 2'),
    root.replace('return apply(double, 21);', 'return double;'),
    root.replace('return transform(value);', 'return transform(value) + 1;'),
  ]) {
    assert.equal(compile(Buffer.from(bad), api.compile), null, bad);
    assert.equal(packageBuild(bad), null, bad);
  }
});

test('ordinary playground builds recover a typed error from a dynamic zero divisor', async () => {
  const handler = (kind, body, fallback) => `{
    try { return ${body}; }
    catch (err) { if err is type ${kind} { return ${fallback}; } else { throw err; } }
    finally {}
  }`;
  const ratio = 'fnc ratio(int numerator, int denominator): int { return numerator / denominator; }';
  const source = operand => `${ratio}
    fnc checked(int denominator): int ${handler('DivisionByZeroError', 'ratio(84, denominator)', 73)}
    pub fnc main(): int { return checked(${operand}); }`;
  const overflow = `${ratio}
    fnc checked(int n): int ${handler('DivisionByZeroError', 'ratio(n, -1)', 73)}
    pub fnc main(): int ${handler('ArithmeticOverflowError', 'checked(-9223372036854775808)', 27)}`;
  const unmatched = `${ratio}
    pub fnc main(): int ${handler('DivisionByZeroError', 'ratio(-9223372036854775808, -1)', 73)}`;
  const manifest = Buffer.from('[package]\nname = "demo"\nversion = "0.1.0"\n');
  const header = Buffer.alloc(6);
  header.write('ATM1');
  header.writeUInt16LE(manifest.length, 4);
  for (const [root, expected] of [[source(2), 42n], [source(0), 73n], [overflow, 27n], [unmatched, null]]) {
    const project = pack([['main.atto', root]]);
    for (const bytes of [compile(Buffer.from(root), api.compile), compile(project),
      compile(project, api.compile_project_transitive_v1),
      compile(Buffer.concat([header, manifest, project]), api.compile_project_package_v1)]) {
      assert.ok(bytes, root);
      const {instance, module} = await WebAssembly.instantiate(bytes, {});
      assert.deepEqual(WebAssembly.Module.imports(module), []);
      if (expected === null) {
        assert.throws(() => instance.exports.main(), WebAssembly.RuntimeError);
        assert.equal(instance.exports.panic_code.value, 1);
      } else {
        assert.equal(instance.exports.main(), expected);
        assert.equal(instance.exports.panic_code.value, 0);
      }
    }
  }
  for (const bad of [
    source(0).replace('throw err;', 'return 42;'),
    source(0).replace('throw err;', 'throw other;'),
    source(0).replace('finally {}', 'finally { return 42; }'),
    `import fnc ratio from './ratio.atto'; ${source(0)}`,
  ]) {
    assert.equal(compile(Buffer.from(bad), api.compile), null, bad);
    assert.equal(compile(pack([['main.atto', bad]])), null, bad);
  }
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


test('single explicit fnc selector executes; class selector remains unsupported',async()=>{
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
      ["import class ReplayWindow from './math.atto'; pub fnc main(): int { return 42; }",'E_UNSUPPORTED'],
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
  console.log('SINGLE_TYPED_IMPORT_PASS executions='+executions+' denials='+denials+' class_linking=NOT_IMPLEMENTED');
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
