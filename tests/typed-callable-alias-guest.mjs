import assert from 'node:assert/strict';
import {mkdtemp, readFile, rm, access, writeFile} from 'node:fs/promises';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';

const compiler = process.env.ATTOC || fileURLToPath(new URL('../target/debug/attoc', import.meta.url));
const fixtures = [
  "fixtures/pass/const-callable-second-name.atto",
  "fixtures/fail/181-const-callable-arity.atto",
  "fixtures/fail/182-lambda-duplicate-param.atto",
  "fixtures/fail/183-lambda-void-return-value.atto",
  "fixtures/fail/184-lambda-void-parameter.atto",
  "fixtures/fail/185-lambda-legacy-result-missing-block.atto",
  "fixtures/pass/180-const-callable-global-structural.atto",
  "fixtures/pass/181-const-callable-local-static.atto",
  "fixtures/pass/182-lambda-type-first-infer.atto",
  "fixtures/pass/183-lambda-name-first-infer.atto",
  "fixtures/pass/184-lambda-name-first-arrow-void.atto",
  "fixtures/pass/185-lambda-name-first-colon-void.atto"
];
const dir = await mkdtemp(join(tmpdir(), 'atto-alias-'));
let count = 0;
async function check(source, expected) {
  const input = join(dir, ++count + '.atto');
  const output = input + '.wasm';
  await writeFile(input, source);
  const result = spawnSync(compiler, [input, '-o', output], {encoding:'utf8', timeout:20000});
  assert.ifError(result.error);
  assert.equal(result.signal, null);
  const message = source + '\n' + result.stderr;
  if (typeof expected === 'string') {
    assert.equal(result.status, 1, message);
    assert.ok(result.stderr.includes(expected), message);
    await assert.rejects(access(output), {code:'ENOENT'});
    return;
  }
  assert.equal(result.status, 0, message);
  const {instance, module} = await WebAssembly.instantiate(await readFile(output), {});
  assert.deepEqual(WebAssembly.Module.imports(module), []);
  assert.equal(Number(instance.exports.main()), expected, message);
  assert.equal(instance.exports.panic_code.value, 0);
}

try {
  for (const path of fixtures) {
    const source = await readFile(new URL(path, import.meta.url), 'utf8');
    const [, kind, value] = source.match(/^\/\/ expect-(error|exit): (\w+)/);
    assert.equal(kind, path.includes('/fail/') ? 'error' : 'exit');
    await check(source, kind === 'error' ? value : Number(value));
  }
  const prefix = 'type Binary=(int,int)=>int; type Alias=Binary; const Alias sub=|int a,int b| :int -> a-b; ';
  for (const expr of ['sub(50,8)', 'sub::do 50,8', 'sub::call 50,8']) {
    await check(prefix + 'pub fnc main():int{return ' + expr + ';}', 42);
  }
  const pipeline = prefix + 'fnc twice(int x):int{return x*2;} pub fnc main():int{';
  for (const [body, expected] of [
    ['const f=sub::partial $,8;return f(50);', 42],
    ['const f=sub::partial::do $,8;return f(50);', 42],
    ['const f=sub::curry $, $;const g=f(50);return g(8);', 42],
    ['const f=sub::curry::do $,$;const g=f(50);return g(8);', 42],
    ['const f=sub::partial $,8;const g=f::and_then twice;return g(29);', 42],
    ['const f=sub::partial $,8;const g=f::compose::do twice;return g(25);', 42],
    ['const f=sub::partial $,8;const g=f::compose::do twice;const h=g::and_then twice;return h(15);', 44],
    ['const f=sub::arity::ref;return 42;', 'E_VIRTUAL_REFERENCE'],
    ['return sub::arity;', 'E_VIRTUAL_CALL'],
    ['return sub::do!;', 'E_ARITY'],
  ]) await check(pipeline + body + '}', expected);
  console.log('Passed', count, 'typed callable cases');
} finally {
  await rm(dir, {recursive:true, force:true});
}
