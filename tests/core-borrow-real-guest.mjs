// REAL Atto -> native attoc -> Wasm guest execution, not a host oracle.
// This intentionally fails if the backend lacks verified typed borrow checking.
// A script result is candidate CI evidence, not an independently attested PASS.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { sourceIntact, rejectedOutputClean } from './borrow-admission-output-v1.mjs';

const root = fileURLToPath(new URL('../', import.meta.url));
const compiler = resolve(process.env.ATTOC ?? resolve(root, 'target/debug/attoc'));
const sha256 = input => createHash('sha256').update(input).digest('hex');
const gitBlob = bytes => createHash('sha1')
  .update(Buffer.from('blob ' + bytes.length + '\0'))
  .update(bytes).digest('hex');

assert.ok(existsSync(compiler), 'real native attoc must be built before guest tests: ' + compiler);
const compilerStat = lstatSync(compiler);
assert.ok(compilerStat.isFile() && compilerStat.size > 1024,
  'refuse stub or missing compiler binary');
const compilerDigest = sha256(readFileSync(compiler));
function verifyCompilerIdentity() {
  const current = lstatSync(compiler);
  assert.ok(current.isFile() && current.dev === compilerStat.dev &&
    current.ino === compilerStat.ino && current.mode === compilerStat.mode &&
    sha256(readFileSync(compiler)) === compilerDigest, 'compiler identity changed');
}
const manifest = JSON.parse(readFileSync(
  resolve(root, 'tests/fixtures/core-borrow-v1/manifest.json'), 'utf8'));
assert.equal(manifest.schema, 'atto.core.borrow-checker-guest-candidate-v1');
assert.equal(manifest.cases.length, 6);
assert.equal(manifest.status, 'SOURCE_ONLY_NO_COMPILER_EXECUTION');
assert.equal(new Set(manifest.cases.map(f => f.path)).size, manifest.cases.length, 'duplicate fixture');

const allowedAttoImports = Object.freeze([
  'print_i64', 'print_bool', 'print_f64', 'print_str', 'print_newline',
  'actor_spawn', 'actor_send', 'state_register', 'state_enter', 'state_leave',
]);
const denyHostEffect = () => { throw Error('unexpected host effect from ownership guest'); };
const imports = { atto: Object.fromEntries(allowedAttoImports.map(name => [name, denyHostEffect])) };
const runCompiler = (input, output) => spawnSync(compiler, [input, '-o', output], {
  cwd: root, shell: false, encoding: 'utf8', timeout: 30_000, maxBuffer: 1 << 20,
});
const temp = mkdtempSync(join(tmpdir(), 'atto-core-borrow-real-'));
let passed = 0, rejected = 0;
const receipts = [];
try {
  for (const [index, fixture] of manifest.cases.entries()) {
    // Identity/fixture integrity failures are global, not recoverable case gaps.
    verifyCompilerIdentity();
    assert.match(fixture.path, /^tests\/fixtures\/core-borrow-v1\/(pass|fail)\/[a-z-]+\.atto$/);
    assert.equal(fixture.status, 'NOT_EXECUTED', 'manifest must not inject a PASS receipt');
    const original = resolve(root, fixture.path);
    const bytes = readFileSync(original);
    assert.equal(gitBlob(bytes), fixture.git_blob_sha, 'fixture blob identity changed');
    const dir = join(temp, String(index));
    mkdirSync(dir);
    const source = join(dir, 'input.atto');
    const output = join(dir, 'guest.wasm');
    writeFileSync(source, bytes, {flag: 'wx'});
    const directoryIdentity = lstatSync(dir), sourceIdentity = lstatSync(source);
    const intact = () => sourceIntact(dir, source, bytes, directoryIdentity, sourceIdentity);
    verifyCompilerIdentity();
    assert.equal(existsSync(output), false, 'guest artifact preexists');
    try {
      const result = runCompiler(source, output);
      assert.equal(result.error, undefined, fixture.path + ': compiler process error');
      assert.equal(result.signal, null, fixture.path + ': compiler killed/timed out');
      verifyCompilerIdentity();
      assert.ok(intact(), fixture.path + ': compiler altered input identity or bytes');
      assert.equal(gitBlob(readFileSync(original)), fixture.git_blob_sha, 'original fixture changed');
      if (fixture.expected === 'EXECUTE_GUEST_EXIT_42') {
        assert.equal(result.status, 0, fixture.path + ': compilation failed: ' + result.stderr);
        assert.equal(existsSync(output), true, fixture.path + ': compiled artifact missing');
        const artifact = lstatSync(output);
        assert.ok(artifact.isFile() && artifact.nlink === 1, 'guest must be a regular unaliased artifact');
        assert.deepEqual(readdirSync(dir).sort(), ['guest.wasm', 'input.atto'], 'unexpected case output');
        const wasm = readFileSync(output);
        assert.ok(WebAssembly.validate(wasm), fixture.path + ': invalid Wasm');
        const mod = new WebAssembly.Module(wasm);
        for (const item of WebAssembly.Module.imports(mod)) {
          assert.equal(item.module, 'atto', 'unapproved host import module');
          assert.ok(Object.hasOwn(imports.atto, item.name),
            fixture.path + ': unapproved host import ' + item.name);
        }
        const instance = new WebAssembly.Instance(mod, imports);
        assert.equal(typeof instance.exports.main, 'function', 'missing compiled guest main');
        assert.equal(instance.exports.main(), 42n, fixture.path + ': incorrect actual guest exit');
        assert.equal(instance.exports.panic_code?.value, 0, fixture.path + ': unexpected guest panic');
        assert.ok(intact(), fixture.path + ': execution changed staged source');
        verifyCompilerIdentity();
        receipts.push({case: fixture.path, kind: 'COMPILED_WASM_GUEST_CANDIDATE',
          source_git_blob_sha: fixture.git_blob_sha, wasm_sha256: sha256(wasm),
          guest_exit: 42, panic_code: 0, executed: true});
        passed++;
      } else {
        assert.equal(fixture.expected, 'REJECT_BEFORE_CODEGEN');
        assert.match(fixture.expected_error, /^E_[A-Z_]+$/);
        assert.equal(result.status, 1, fixture.path + ': invalid program not rejected');
        assert.ok(rejectedOutputClean(dir, source, bytes, directoryIdentity, sourceIdentity),
          fixture.path + ': invalid source changed input or left case-local output');
        assert.match(result.stderr, new RegExp('\\b' + fixture.expected_error + '\\b'),
          fixture.path + ': wrong compiler diagnostic: ' + result.stderr);
        assert.doesNotMatch(result.stderr, /\bE_(SYNTAX|UNSUPPORTED|UNKNOWN_NAME|UNKNOWN_TYPE)\b/,
          fixture.path + ': parser/unsupported fallback masquerades as borrow proof');
        receipts.push({case: fixture.path, kind: 'COMPILER_TYPED_NEGATIVE_CANDIDATE',
          source_git_blob_sha: fixture.git_blob_sha, diagnostic: fixture.expected_error,
          artifact_absent: true, executed: true});
        rejected++;
      }
    } catch (error) {
      // Preserve every semantic failure, but never continue with a modified compiler or input.
      verifyCompilerIdentity();
      assert.ok(intact(), fixture.path + ': input identity or bytes changed');
      assert.equal(gitBlob(readFileSync(original)), fixture.git_blob_sha, 'original fixture changed');
      receipts.push({case: fixture.path, kind: 'QUALIFICATION_FAILED',
        source_git_blob_sha: fixture.git_blob_sha, detail: String(error.message ?? error).slice(0, 4096),
        executed: false});
    }
  }
  const complete = passed === 2 && rejected === 4 && receipts.length === manifest.cases.length;
  console.log(JSON.stringify({schema: 'atto.core.borrow.real-guest-candidate-v1',
    status: complete ? 'CANDIDATE_EXTERNAL_PROVENANCE_REQUIRED' : 'QUALIFICATION_INCOMPLETE',
    compiler_binary_sha256: compilerDigest, compiler_source_head_claim:
      process.env.ATTO_COMPILER_SOURCE_SHA ?? null,
    positive_guest_count: passed, typed_negative_count: rejected,
    failed_count: receipts.filter(r => r.kind === 'QUALIFICATION_FAILED').length,
    cases: receipts}, null, 2));
  assert.ok(complete, 'CORE_BORROW_GUEST_QUALIFICATION_INCOMPLETE');
} finally {
  rmSync(temp, {recursive: true, force: true});
}
