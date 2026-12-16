// Focused canonical attoc CLI contract; native compiler emits real Wasm guests.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtempSync, readFileSync, writeFileSync, existsSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { spawnSync } from 'node:child_process';

const compiler = resolve(process.env.ATTOC ?? 'target/debug/attoc');
const llvm = process.env.ATTO_LLVM ? resolve(process.env.ATTO_LLVM) : null;
const cranelift = process.env.ATTO_CRANELIFT ? resolve(process.env.ATTO_CRANELIFT) : null;
const js = process.env.ATTO_JS ? resolve(process.env.ATTO_JS) : null;
const forge = process.env.ATTO_FORGE ? resolve(process.env.ATTO_FORGE) : null;
const javaCp = process.env.ATTO_JAVA_CP || null;
const javaExe = process.env.ATTO_JAVA_EXE || 'java';
const javaArgs = javaCp ? ['-Dfile.encoding=UTF-8', '-Dpolyglot.engine.WarnInterpreterOnly=false', '-cp', javaCp, 'dev.atto.lang.launcher.AttoMain'] : [];
const netRoot = process.env.ATTO_NET_ROOT ? resolve(process.env.ATTO_NET_ROOT) : null;
const scratch = mkdtempSync(join(tmpdir(), 'atto-cli-canonical-'));
const sha = bytes => createHash('sha256').update(bytes).digest('hex');
function run(args, executable = compiler) {
  const result = spawnSync(executable, args, { cwd: scratch, timeout: 30000, maxBuffer: 1 << 20 });
  assert.ifError(result.error);
  assert.equal(result.signal, null);
  assert.notEqual(result.status, null);
  return result;
}
try {
  const help = run(['--help']);
  assert.equal(help.status, 0);
  assert.match(help.stdout.toString(), /usage: attoc /);
  assert.equal(run([]).status, 2);
  const programs = [
    ['literal', '42', 42n],
    ['precedence', '2 + 3 * 4', 14n],
    ['grouping', '(2 + 3) * 4', 20n],
    ['subtraction', '50 - 8', 42n],
  ];
  const fullWidth = process.env.ATTO_I64_BOUNDARY === '1';
  if (fullWidth) programs.push(
    ['i64-max', '9223372036854775806 + 1', 9223372036854775807n],
    ['i64-min', '(0 - 9223372036854775807) - 1', -9223372036854775808n],
    ['above-js-safe', '9007199254740992 + 1', 9007199254740993n],
    ['wide-product', '3037000499 * 3037000499', 9223372030926249001n],
  );
  for (const [name, expression, expected] of programs) {
    const exitComparable = expected >= 0n && expected <= 255n;
    const source = join(scratch, name + ' é.atto');
    const output = join(scratch, name + '.wasm');
    const sourceText = 'pub fnc main(): int { return ' + expression + '; }\n';
    writeFileSync(source, sourceText);
    assert.equal(run(['--check', source]).status, 0);
    const first = run([source, '-o', output]);
    assert.equal(first.status, 0, first.stderr.toString());
    const bytes = readFileSync(output);
    assert.ok(WebAssembly.validate(bytes));
    const module = new WebAssembly.Module(bytes);
    assert.deepEqual(WebAssembly.Module.imports(module), []);
    const instance = new WebAssembly.Instance(module, {});
    assert.equal(instance.exports.main(), expected);
    assert.equal(instance.exports.panic_code.value, 0);
    rmSync(output);
    assert.equal(run([source, '-o', output]).status, 0);
    assert.deepEqual(readFileSync(output), bytes);
    if (llvm && exitComparable) {
      const native = join(scratch, name + '.native');
      const compiled = run([source, '-o', native], llvm);
      assert.equal(compiled.status, 0, compiled.stderr.toString());
      assert.equal(run([], native).status, Number(expected), 'native guest exit status');
      console.log(JSON.stringify({name, backend:'llvm', source_sha256:sha(Buffer.from(sourceText)),
        artifact_sha256:sha(readFileSync(native)), result:String(expected), guest_executed:true}));
    }
    if (cranelift) {
      const result = run(['run', source], cranelift);
      assert.equal(result.status, 0, result.stderr.toString());
      assert.equal(result.stdout.toString(), String(expected) + '\n');
      console.log(JSON.stringify({name, backend:'cranelift', source_sha256:sha(Buffer.from(sourceText)),
        result:String(expected), jit_execution:true}));
    }
    if (js) {
      const outputJs = join(scratch, name + '.mjs');
      const compiled = run([js, source, '--out=' + outputJs], process.execPath);
      assert.equal(compiled.status, 0, compiled.stderr.toString());
      const result = run(['--input-type=module', '-e',
        "import {pathToFileURL} from 'node:url'; const m=await import(pathToFileURL(process.argv[1])); console.log(String(m.main()));",
        outputJs], process.execPath);
      assert.equal(result.status, 0, result.stderr.toString());
      assert.equal(result.stdout.toString(), String(expected) + '\n');
      console.log(JSON.stringify({name, backend:'js', source_sha256:sha(Buffer.from(sourceText)),
        artifact_sha256:sha(readFileSync(outputJs)), result:String(expected), guest_executed:true}));
    }
    if (forge) {
      const asm = join(scratch, name + '.s');
      const driver = join(scratch, name + '-driver.c');
      const native = join(scratch, name + '-forge-native');
      const emitted = run(['emit-runtime-asm', 'x86_64', source], forge);
      assert.equal(emitted.status, 0, emitted.stderr.toString());
      assert.match(emitted.stdout.toString(), /oresforge_entry:/);
      assert.match(emitted.stdout.toString(), /\.Loresforge_overflow:/);
      writeFileSync(asm, emitted.stdout);
      writeFileSync(driver, '#include <stdint.h>\n#include <inttypes.h>\n#include <stdio.h>\nextern int64_t oresforge_entry(void);\nint main(void) { return printf("%" PRId64 "\\n", oresforge_entry()) < 0; }\n');
      const linked = run(['-std=c11', '-Wall', '-Wextra', '-Werror', driver, asm, '-o', native], process.env.CC || 'cc');
      assert.equal(linked.status, 0, linked.stderr.toString());
      const result = run([], native);
      assert.equal(result.status, 0, result.stderr.toString());
      assert.equal(result.stdout.toString(), String(expected) + '\n');
      console.log(JSON.stringify({name, backend:'forge', source_sha256:sha(Buffer.from(sourceText)),
        artifact_sha256:sha(readFileSync(native)), result:String(expected), guest_executed:true}));
    }
    if (javaCp && exitComparable) {
      assert.equal(run([...javaArgs, '--check', source], javaExe).status, 0);
      const result = run([...javaArgs, source], javaExe);
      assert.equal(result.status, Number(expected), result.stderr.toString());
      console.log(JSON.stringify({name, backend:'java', source_sha256:sha(Buffer.from(sourceText)),
        result:String(expected), jvm_guest_executed:true}));
    }
    if (!exitComparable) {
      if (llvm) console.log(JSON.stringify({name,backend:'llvm',status:'NOT_VERIFIED_FULL_I64',reason:'process exit is not a full-width result'}));
      if (javaCp) console.log(JSON.stringify({name,backend:'java',status:'NOT_VERIFIED_FULL_I64',reason:'process exit is not a full-width result'}));
    }
    if (netRoot) {
      const appRoot = 'artifacts/parity-' + name;
      const native = join(netRoot, appRoot, 'linux-x64', 'oreslang-app');
      assert.equal(existsSync(native), false, 'fresh native guest output required');
      const published = spawnSync('bash', [join(netRoot, 'scripts/publish-linux.sh'), source, appRoot], {
        cwd: netRoot, timeout: 300000, maxBuffer: 8 << 20,
        env: {...process.env, ORES_NET_ISOLATE_SMOKE:'0'},
      });
      assert.ifError(published.error);
      assert.equal(published.signal, null);
      assert.equal(published.status, 0, published.stderr.toString());
      assert.match(published.stdout.toString(), /LINUX_NET_NATIVE_AOT_COMPILER_AND_APP_PUBLISHED/);
      const result = run([], native);
      assert.equal(result.status, 0, result.stderr.toString());
      assert.equal(result.stdout.toString(), String(expected) + '\n');
      console.log(JSON.stringify({name, backend:'net', source_sha256:sha(Buffer.from(sourceText)),
        artifact_sha256:sha(readFileSync(native)), result:String(expected), native_aot_guest_executed:true}));
    }
    console.log(JSON.stringify({name, source_sha256:sha(Buffer.from(sourceText)),
      artifact_sha256:sha(bytes), result:String(expected), guest_executed:true}));
  }
  if (fullWidth) {
    // Actual generated Wasm guest: a compile failure is NOT a runtime trap receipt.
    for (const [name, expression] of [
      ['overflow-add', '9223372036854775807 + 1'],
      ['overflow-sub', '(0 - 9223372036854775807 - 1) - 1'],
      ['overflow-mul', '3037000500 * 3037000500'],
    ]) {
      const source = join(scratch, name + '.atto');
      const output = join(scratch, name + '.wasm');
      writeFileSync(source, 'pub fnc main(): int { return ' + expression + '; }');
      const result = run([source, '-o', output]);
      assert.equal(result.status, 0, result.stderr.toString());
      const bytes = readFileSync(output);
      assert.ok(WebAssembly.validate(bytes));
      const guest = new WebAssembly.Instance(new WebAssembly.Module(bytes), {});
      assert.throws(() => guest.exports.main(), WebAssembly.RuntimeError);
      assert.equal(guest.exports.panic_code.value, 1);
      console.log(JSON.stringify({name,backend:'rust-wasm',artifact_sha256:sha(bytes),status:'OVERFLOW_TRAP',panic_code:1}));
    }
    console.log('3/3 Rust/Wasm checked overflow runtime traps');
  }
  for (const [name, content] of [
    ['missing-return', 'pub fnc main(): int { return ; }'],
    ['unbound-name', 'pub fnc main(): int { return unknown_value; }'],
  ]) {
    const source = join(scratch, name + '.atto');
    const output = join(scratch, name + '.wasm');
    writeFileSync(source, content);
    assert.notEqual(run(['--check', source]).status, 0);
    assert.notEqual(run([source, '-o', output]).status, 0);
    assert.equal(existsSync(output), false);
    if (llvm) {
      const native = join(scratch, name + '.native');
      assert.notEqual(run([source, '-o', native], llvm).status, 0);
      assert.equal(existsSync(native), false);
    }
    if (cranelift) assert.notEqual(run(['check', source], cranelift).status, 0);
    if (js) {
      const outputJs = join(scratch, name + '.mjs');
      assert.notEqual(run([js, source, '--out=' + outputJs], process.execPath).status, 0);
      assert.equal(existsSync(outputJs), false);
    }
    if (forge) {
      const rejected = run(['emit-runtime-asm', 'x86_64', source], forge);
      assert.notEqual(rejected.status, 0);
      assert.equal(rejected.stdout.length, 0);
    }
    if (javaCp) assert.notEqual(run([...javaArgs, '--check', source], javaExe).status, 0);
    if (netRoot) {
      const net = join(netRoot, 'artifacts/compiler/linux-x64/oresnet');
      const artifact = join(scratch, name + '-net.dll');
      const rejected = run(['compile', source, '--out', artifact], net);
      assert.notEqual(rejected.status, 0);
      assert.equal(existsSync(artifact), false);
    }
  }
  if (netRoot) console.log(`${programs.length}/${programs.length} .NET native AOT guest results and 2/2 no-publication controls`);
  else console.log('NET_NOT_EXECUTED: ATTO_NET_ROOT not provided');
  if (forge) console.log(`${programs.length}/${programs.length} Forge linked native guest results and 2/2 emission refusal controls`);
  else console.log('FORGE_NOT_EXECUTED: ATTO_FORGE not provided');
  if (javaCp) console.log('4/4 Java JVM guest exit observations and 2/2 rejection controls');
  else console.log('JAVA_NOT_EXECUTED: ATTO_JAVA_CP not provided');
  if (cranelift) console.log(`${programs.length}/${programs.length} Cranelift JIT results and 2/2 rejection controls`);
  else console.log('CRANELIFT_NOT_EXECUTED: ATTO_CRANELIFT not provided');
  if (js) console.log(`${programs.length}/${programs.length} JS generated module results and 2/2 no-publication controls`);
  else console.log('JS_NOT_EXECUTED: ATTO_JS not provided');
  if (llvm) console.log('4/4 LLVM native guest results and 2/2 native no-publication controls');
  else console.log('LLVM_NOT_EXECUTED: ATTO_LLVM not provided');
  console.log(`${programs.length}/${programs.length} actual guest results, ${programs.length}/${programs.length} deterministic rebuilds, 2/2 malformed/unbound no-publication controls`);
} finally {
  rmSync(scratch, {recursive:true, force:true});
}
