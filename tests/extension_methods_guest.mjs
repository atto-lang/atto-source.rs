// Compiles every accepted extension-method fixture with the real attoc and
// runs it as a Wasm guest and as a JavaScript guest.
// usage: node tests/extension_methods_guest.mjs [attoc]
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const here = fileURLToPath(new URL('.', import.meta.url));
const attoc = process.argv[2] || process.env.ATTOC || join(here, '../target/debug/attoc');
const dir = join(here, 'fixtures/extension-methods-v1');
const out = mkdtempSync(join(tmpdir(), 'atto-extension-'));

// Both kinds of guest print a string as a pointer and length in their memory.
function host(memory) {
  let text = '';
  const write = (value) => { text += value; };
  return {
    imports: { print_i64: write, print_bool: (v) => write(v ? 'true' : 'false'), print_newline: () => write('\n'),
      print_str: (at, length) => write(Buffer.from(memory(), at, length).toString('utf8')) },
    text: () => text,
  };
}

try {
  const names = readdirSync(dir).sort();
  const accepted = names.filter((name) => name.startsWith('accept-'));
  const rejected = names.filter((name) => name.startsWith('reject-'));
  assert.deepEqual([accepted.length, rejected.length], [11, 35]);

  let jsGuests = 0;
  for (const name of accepted) {
    const path = join(dir, name);
    const source = readFileSync(path, 'utf8');
    const exit = BigInt(source.match(/^\/\/ expect-exit: (.+)$/m)[1]);
    const stdout = [...source.matchAll(/^\/\/ expect-stdout: (.+)$/gm)].map((m) => `${m[1]}\n`).join('');

    const wasm = join(out, `${name}.wasm`);
    execFileSync(attoc, [path, '-o', wasm], { timeout: 30_000 });
    const module = new WebAssembly.Module(readFileSync(wasm));
    let instance;
    const wasmHost = host(() => instance.exports.memory.buffer);
    const env = {};
    for (const { module: space, name: item } of WebAssembly.Module.imports(module)) {
      assert.ok(item in wasmHost.imports, `${name}: unexpected import ${item}`);
      (env[space] ??= {})[item] = wasmHost.imports[item];
    }
    instance = new WebAssembly.Instance(module, env);
    assert.equal(instance.exports.main(), exit, `${name}: wasm result`);
    assert.equal(wasmHost.text(), stdout, `${name}: wasm stdout`);

    // The JavaScript target admits a smaller profile; it must refuse the
    // rest explicitly and agree with Wasm on everything it does compile.
    const js = join(out, `${name}.mjs`);
    const built = spawnSync(attoc, ['--emit=js', path, '-o', js], { encoding: 'utf8', timeout: 30_000 });
    if (built.status === 0) {
      let guest;
      const jsHost = host(() => guest.memory.buffer);
      const { instantiate } = await import(pathToFileURL(js));
      guest = instantiate(jsHost.imports).exports;
      assert.equal(guest.main(), exit, `${name}: js result`);
      assert.equal(jsHost.text(), stdout, `${name}: js stdout`);
      jsGuests += 1;
    } else {
      assert.match(built.stderr, /E_JS_UNSUPPORTED/, `${name}: ${built.stderr}`);
    }
    console.log(`ok ${name}`);
  }

  for (const name of rejected) {
    const artifact = join(out, `${name}.wasm`);
    const run = spawnSync(attoc, [join(dir, name), '-o', artifact], { encoding: 'utf8', timeout: 30_000 });
    assert.notEqual(run.status, 0, `${name}: must be rejected`);
    assert.ok(!existsSync(artifact), `${name}: must not leave an artifact`);
  }
  assert.ok(jsGuests >= 5, `only ${jsGuests} JavaScript guests ran`);
  console.log(`extension methods: ${accepted.length} Wasm and ${jsGuests} JavaScript guests ran, ${rejected.length} programs rejected`);
} finally {
  rmSync(out, { recursive: true, force: true });
}
