// Compare the candidate with both consumer checkouts before promoting a release.
// Usage: node scripts/verify-browser-release.mjs compiler.wasm playground/public site/play/public
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {execFileSync} from 'node:child_process';
import {join} from 'node:path';
import {createHash} from 'node:crypto';

const [candidate, ...consumers] = process.argv.slice(2);
assert.ok(candidate && (consumers.length === 0 || consumers.length === 2),
  'supply a candidate alone for ABI checks or include both consumer directories');
const bytes = readFileSync(candidate);
const hash = b => createHash('sha256').update(b).digest('hex');
const module = new WebAssembly.Module(bytes);
assert.deepEqual(WebAssembly.Module.imports(module), []);
const api = new WebAssembly.Instance(module).exports;
for (const key of ['compile', 'compile_project_v1', 'compile_index_facts_v1', 'compile_js',
  'compile_project_transitive_v1', 'compile_project_package_v1', 'project_error_file_v1',
  'compile_strict_i64', 'input_ptr', 'input_capacity', 'result_ptr', 'result_length',
  'error_ptr', 'error_line_number', 'error_column_number']) {
  assert.equal(typeof api[key], 'function', 'lost compiler export ' + key);
}
assert.equal(api.abi_version(), 2);
function compile(source, status) {
  const input = Buffer.from(source);
  assert.ok(input.length <= api.input_capacity());
  new Uint8Array(api.memory.buffer, api.input_ptr(), input.length).set(input);
  assert.equal(api.compile(input.length), status);
  if (status) {
    assert.equal(api.result_length(), 0);
    assert.equal(api.result_ptr(), 0);
    assert.ok(api.error_ptr());
    return;
  }
  return new Uint8Array(api.memory.buffer, api.result_ptr(), api.result_length()).slice();
}
const source = 'pub fnc main(): int { return 40 + 2; }';
const guest = compile(source, 0);
assert.equal(new WebAssembly.Instance(new WebAssembly.Module(guest)).exports.main(), 42n);
compile('pub fnc main(): int { return missing_value; }', 1);
assert.deepEqual(compile(source, 0), guest);
console.log('Compiler ABI, guest execution, diagnostic reset and recovery passed', hash(bytes));
if (consumers.length) {
  const git = (...args) => execFileSync('git', args, {encoding:'utf8'}).trim();
  const head = git('rev-parse','HEAD');
  const tree = git('rev-parse','HEAD^{tree}');
  assert.equal(git('status','--porcelain'), '', 'expected clean compiler checkout');
  for (const dir of consumers) {
    const receipt = JSON.parse(readFileSync(join(dir,'atto_compiler.receipt.json'),'utf8'));
    for (const [key, value] of Object.entries({
      schema:'atto.browser.compiler.vendor.v1', source_repository:'atto-lang/atto-source.rs',
      source_head:head, source_tree:tree, target:'wasm32-unknown-unknown',
      compiler_abi:2, guest_abi:'atto.browser.guest.v2', project_abi:1,
      compiler_bytes:bytes.length, compiler_sha256:hash(bytes),
      toolchain:execFileSync('rustc',['+1.85.1','--version'],{encoding:'utf8'}).trim()
    })) assert.equal(receipt[key], value, dir + ' mismatched ' + key);
    assert.equal(hash(readFileSync(join(dir,'atto_compiler.wasm'))),hash(bytes),dir);
  }
  console.log('Both consumer pins match', head);
}
