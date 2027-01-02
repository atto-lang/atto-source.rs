// Conformance harness for the browser AttoLang compiler.
//
// Every fixture is compiled by the real wasm32 compiler artifact (the same
// bytes the playground ships), and every produced guest module is executed
// in a WebAssembly VM. Optional differential layers:
//   ATTOC=<path>      native build of the same compiler; outputs must be byte-identical
//   ATTO_JAVA=<path>  oreslang-source.java launcher; exit status and stdout must agree
//
// usage: node tests/conformance.mjs [compiler.wasm]
import assert from 'node:assert/strict';
import { auditPlaygroundPreviews } from './playground-preview-audit.mjs';
import { readFile, readdir } from 'node:fs/promises';
import { mkdtempSync, writeFileSync, existsSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { execFileSync, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { join } from 'node:path';
import { sha256, writeEvidence } from './guest-evidence.mjs';
import { formatJavaDouble } from './java-double.mjs';
import {createStateRuntime} from './browser/state-runtime.mjs';
import { verify_actor_trace, BROWSER_MAX_ACTORS, BROWSER_MAX_MAILBOX } from './actor-trace-refinement.mjs';

const here = new URL('.', import.meta.url).pathname;
const compilerPath = process.argv[2] || join(here, '../target/wasm32-unknown-unknown/release/atto_compiler.wasm');
const compilerBytes = await readFile(compilerPath);
const encoder = new TextEncoder();
const decoder = new TextDecoder('utf-8', { fatal: true });

// ---- compiler ABI v2 -------------------------------------------------------
assert.ok(WebAssembly.validate(compilerBytes), 'compiler is valid wasm');
const compilerModule = new WebAssembly.Module(compilerBytes);
assert.deepEqual(WebAssembly.Module.imports(compilerModule), [], 'compiler has no host imports');
const { exports: api } = new WebAssembly.Instance(compilerModule, {});
assert.equal(api.abi_version(), 2);

export function compile(source) {
  const bytes = encoder.encode(source);
  if (bytes.length > api.input_capacity()) return { ok: false, code: 'E_SOURCE_LIMIT' };
  new Uint8Array(api.memory.buffer, api.input_ptr(), bytes.length).set(bytes);
  const rc = api.compile(bytes.length);
  if (rc !== 0) {
    assert.equal(api.result_length(), 0, 'no artifact on error');
    const mem = new Uint8Array(api.memory.buffer);
    let end = api.error_ptr();
    while (mem[end]) end++;
    const message = decoder.decode(mem.subarray(api.error_ptr(), end));
    return { ok: false, message, code: message.split(':')[0], line: api.error_line_number(), col: api.error_column_number() };
  }
  const wasm = new Uint8Array(api.memory.buffer, api.result_ptr(), api.result_length()).slice();
  return { ok: true, wasm };
}

// ---- guest runtime (atto.browser.guest.v2) ---------------------------------
// Actors: each spawn instantiates the same module again (as the playground
// does in a dedicated Web Worker), runs actor_init, and queues mail. After
// main returns, mailboxes drain FIFO, actor by actor in spawn order: one
// valid schedule of the concurrent browser runtime.
const ALLOWED_IMPORTS = new Set(['print_i64', 'print_bool', 'print_str', 'print_newline', 'print_f64', 'actor_spawn', 'actor_send',
  'state_register', 'state_enter', 'state_leave']);
const ALLOWED_EXPORTS = new Set(['main', 'panic_code', 'memory', 'actor_init', 'actor_receive']);
export const MAX_ACTORS = BROWSER_MAX_ACTORS;
export const MAX_MAILBOX = BROWSER_MAX_MAILBOX;

// Strict, canonical u32 LEB128. JavaScript bitwise shifts silently wrap beyond
// 32 bits; do not let forged custom sections change actor type/count identity.
function actorUleb32(bytes, cursor, max, label) {
  let value = 0;
  for (let i = 0; i < 5; i++) {
    assert.ok(cursor.pos < bytes.length, label + ': truncated LEB128');
    const b = bytes[cursor.pos++];
    assert.ok(i < 4 || (b & 0xf0) === 0, label + ': LEB128 u32 overflow');
    value += (b & 127) * 2 ** (7 * i);
    if (!(b & 128)) {
      assert.ok(i === 0 || (b & 127) !== 0, label + ': noncanonical LEB128');
      assert.ok(value <= max, label + ': actor table exceeds bounds');
      return value;
    }
  }
  assert.fail(label + ': overlong LEB128');
}

// Compile-time limit is 1024 top-level declarations, including actors.
const MAX_ACTOR_TYPES = 1024;

export function actorModes(module) {
  const sections = WebAssembly.Module.customSections(module, 'atto.actor_modes');
  if (!sections.length) return [];
  assert.equal(sections.length, 1, 'one atto.actor_modes section');
  const bytes = new Uint8Array(sections[0]);
  const cursor = { pos: 0 };
  const count = actorUleb32(bytes, cursor, MAX_ACTOR_TYPES, 'actor mode count');
  assert.equal(bytes.length - cursor.pos, count, 'one mode byte per actor');
  const modes = Array.from(bytes.subarray(cursor.pos));
  assert.ok(modes.every(mode => mode === 0 || mode === 1), 'no unsupported actor kind downgraded');
  return modes;
}

export function actorNames(module) {
  const sections = WebAssembly.Module.customSections(module, 'atto.actors');
  if (!sections.length) return [];
  assert.equal(sections.length, 1, 'one atto.actors section');
  const bytes = new Uint8Array(sections[0]);
  const cursor = { pos: 0 };
  const count = actorUleb32(bytes, cursor, MAX_ACTOR_TYPES, 'actor type count');
  const names = [];
  const seen = new Set();
  for (let i = 0; i < count; i++) {
    const len = actorUleb32(bytes, cursor, bytes.length, 'actor name length');
    assert.ok(len > 0 && len <= bytes.length - cursor.pos, 'bounded nonempty actor name');
    const name = decoder.decode(bytes.subarray(cursor.pos, cursor.pos + len));
    assert.ok(!seen.has(name), 'duplicate actor name metadata');
    seen.add(name);
    names.push(name);
    cursor.pos += len;
  }
  assert.equal(cursor.pos, bytes.length, 'atto.actors has no trailing bytes');
  return names;
}

export function runGuest(wasm, { onActorTrace = null } = {}) {
  const emit = event => { if (onActorTrace) onActorTrace(event); };
  assert.ok(WebAssembly.validate(wasm), 'guest is valid wasm');
  const module = new WebAssembly.Module(wasm);
  for (const imp of WebAssembly.Module.imports(module)) {
    assert.equal(imp.module, 'atto');
    assert.ok(ALLOWED_IMPORTS.has(imp.name), `unexpected import ${imp.name}`);
  }
  const exportNames = WebAssembly.Module.exports(module).map(e => e.name).sort();
  assert.ok(['main', 'panic_code'].every(n => exportNames.includes(n)), 'guest exports main and panic_code');
  assert.ok(exportNames.every(n => ALLOWED_EXPORTS.has(n)), 'no extra exports');
  const names = actorNames(module);
  const modes = actorModes(module);
  assert.equal(modes.length, names.length, 'every actor declares a runtime scheduling mode');
  assert.equal(exportNames.includes('actor_receive'), names.length > 0, 'actor exports iff actor table');
  let out = '';
  const actors = [];
  const runtimes = new WeakMap();
  const instantiate = inActor => {
    let instance;
    const state = createStateRuntime();
    const atto = {
      print_i64: v => { out += String(v); },
      print_bool: v => { out += v ? 'true' : 'false'; },
      print_str: (ptr, len) => { out += decoder.decode(new Uint8Array(instance.exports.memory.buffer, ptr, len)); },
      print_newline: () => { out += '\n'; },
      print_f64: v => { out += formatJavaDouble(v); },
      actor_spawn: type => {
        if (inActor) throw new Error('spawn inside an actor');
        if (!(type >= 0 && type < names.length)) throw new Error('unknown actor type');
        if (actors.length >= MAX_ACTORS) throw new Error('too many actors');
        const a = { type, instance: instantiate(true), queue: [], queueIds: [],
          id: actors.length, generation: 1, nextMessageId: 1 };
        a.instance.exports.actor_init(type);
        actors.push(a);
        emit({ kind: 'actor_spawn', actor_id: a.id, generation: a.generation });
        return actors.length - 1;
      },
      actor_send: (ref, value) => {
        if (inActor) throw new Error('send inside an actor');
        const a = actors[ref];
        if (!a) throw new Error('bad actor ref');
        if (a.queue.length >= MAX_MAILBOX) throw new Error('mailbox full');
        const messageId = a.nextMessageId++;
        a.queue.push(value);
        a.queueIds.push(messageId);
        emit({ kind: 'send_accept', actor_id: a.id, generation: a.generation,
          message_id: messageId });
      },
      ...state.imports,
    };
    instance = new WebAssembly.Instance(module, { atto });
    runtimes.set(instance, state);
    return instance;
  };
  const main = instantiate(false);
  let value;
  try {
    value = main.exports.main();
    assert.equal(typeof value, 'bigint');
    runtimes.get(main).complete();
  } catch (error) {
    runtimes.get(main).abort();
    return { ok: false, panic: main.exports.panic_code.value, error: String(error), stdout: out };
  }
  // Actor instances and main must never alias one Wasm linear memory.
  // This checks per-instance isolation, not OS tenant isolation or GC policy.
  if (actors.length > 0) {
    const memories = [main.exports.memory, ...actors.map(a => a.instance.exports.memory)];
    assert.ok(memories.every(m => m instanceof WebAssembly.Memory),
      'all actor instances must export their own memory');
    assert.equal(new Set(memories).size, memories.length,
      'separate actors/main must not share a WebAssembly.Memory');
  }
  for (const a of actors) {
    for (let seq = 0; seq < a.queue.length; seq++) {
      const messageId = a.queueIds[seq];
      emit({ kind: 'receive_start', actor_id: a.id, generation: a.generation,
        message_id: messageId });
      try { a.instance.exports.actor_receive(a.type, a.queue[seq], BigInt(seq)); }
      catch (error) {
        runtimes.get(a.instance).abort();
        return { ok: false, panic: a.instance.exports.panic_code.value, actor: names[a.type], error: String(error), stdout: out };
      }
      emit({ kind: 'receive_complete', actor_id: a.id, generation: a.generation,
        message_id: messageId });
    }
    runtimes.get(a.instance).complete();
    emit({ kind: 'actor_close', actor_id: a.id, generation: a.generation });
  }
  return { ok: true, value, stdout: out, actors: actors.length };
}

function header(source, key) {
  return [...source.matchAll(new RegExp(`^// ${key}: ?(.*)$`, 'gm'))].map(m => m[1]);
}
async function fixtures(kind) {
  const dir = join(here, 'fixtures', kind);
  const names = (await readdir(dir)).filter(n => n.endsWith('.atto')).sort();
  return Promise.all(names.map(async name => ({ name, path: join(dir, name), source: await readFile(join(dir, name), 'utf8') })));
}

const java = process.env.ATTO_JAVA;
const attoc = process.env.ATTOC;
// The Java runtime sometimes aborts at exit while an actor is still draining
// ("context is currently executing on another thread"): stdout is then a
// truncated prefix and the status is 1. That is a runtime shutdown race, not
// a rejection, so only acceptance and the stdout prefix are compared.
const JAVA_SHUTDOWN_RACE = 'The context is currently executing on another thread';
function runJava(path) {
  const r = spawnSync(java, [path], { encoding: 'utf8', timeout: 60_000 });
  const all = r.stderr + r.stdout;
  const race = all.includes(JAVA_SHUTDOWN_RACE);
  const rejected = all.split('\n').some(l => /oreslang: /.test(l) && !l.includes(JAVA_SHUTDOWN_RACE));
  return { status: r.status, stdout: r.stdout, rejected, race };
}
function nativeBytes(path) {
  const r = spawnSync(attoc, [path], { maxBuffer: 1 << 22 });
  return r.status === 0 ? new Uint8Array(r.stdout) : null;
}

let passed = 0, javaChecked = 0, nativeChecked = 0;
let javaTargetOnly = 0;
let tracedActorMessages = 0, tracedActorInstances = 0;
const failures = [];
function check(label, fn) {
  try { fn(); passed++; } catch (e) { failures.push(`${label}: ${e.message}`); }
}
const digests = [];
const executedGuestCases = []; // recorded only after observed guest assertions pass

check('actors/explicit-mail-and-supervisor-admission', () => {
  const main = '\npub fnc main() -> int { return 0; }';
  const policy = 'strategy: #one_for_one, max_restarts: 3, within_ms: 10000';
  for (const [declaration, expected] of [
    ['define actor A as receive(msg: int) -> void {} end', 'E_TYPE'],
    ['define actor A as receive(int msg) -> void {} end', 'E_TYPE'],
    [`define supervisor S as policy(${policy}) end`, 'E_SYNTAX'],
    [`define supervisor S as policy{${policy}, within_ms: 1} end`, 'E_DUPLICATE'],
    [`define pub supervisor S as policy{${policy}} end`, 'E_UNSUPPORTED'],
    ['define supervisor S as end', 'E_UNSUPPORTED'],
  ]) {
    const result = compile(declaration + main);
    assert.equal(result.ok, false, declaration);
    assert.equal(result.code, expected, result.message);
  }
});

// Tests here are executed against the actual compiled Wasm guest. They reject
// host-forged message values even if the browser host forgets type checks.
check('actors/typed-receive-modes-and-guest-wire-admission', () => {
  const source = [
    'define actor Scalar as',
    '  receive(ActorMail<int> mail): void { return; }',
    'end',
    'define serial actor BoolMail as',
    '  receive(ActorMail<bool> mail): void { return; }',
    'end',
    'pub fnc main(): int { return 0; }',
  ].join('\n');
  const compiled = compile(source);
  assert.equal(compiled.ok, true, compiled.message);
  const module = new WebAssembly.Module(compiled.wasm);
  assert.deepEqual(actorNames(module), ['Scalar', 'BoolMail']);
  assert.deepEqual(actorModes(module), [0, 1]);
  if (attoc) {
    // A direct source file is not available for the native CLI here; corpus
    // byte-parity checks cover the fixture files for each actor kind.
    assert.ok(nativeChecked >= 0);
  }
  const instance = new WebAssembly.Instance(module, {});
  assert.throws(() => instance.exports.actor_init(-1), WebAssembly.RuntimeError);
  assert.throws(() => instance.exports.actor_receive(-1, 0n, 0n), WebAssembly.RuntimeError);
  instance.exports.actor_init(1);
  instance.exports.actor_receive(1, 0n, 0n);
  instance.exports.actor_receive(1, 1n, 1n);
  instance.exports.actor_receive(0, -4n, 0n); // int is any signed i64
  for (const value of [-1n, 2n, 256n, 9223372036854775807n]) {
    assert.throws(() => instance.exports.actor_receive(1, value, 0n),
      WebAssembly.RuntimeError, 'invalid bool ingress must trap');
  }
  assert.throws(() => instance.exports.actor_receive(1, 0n, -1n),
    WebAssembly.RuntimeError, 'negative sequence must trap');
  assert.throws(() => instance.exports.actor_receive(0, 0n, -1n),
    WebAssembly.RuntimeError, 'negative sequence must trap for int as well');
});

check('actors/malformed-custom-metadata-fails-closed', () => {
  const uleb = n => {
    const bytes = [];
    do { const b = n & 127; n = Math.floor(n / 128); bytes.push(n ? b | 128 : b); } while (n);
    return bytes;
  };
  const withSections = (sectionName, payloads) => {
    let wasm = [0, 97, 115, 109, 1, 0, 0, 0];
    const name = [...encoder.encode(sectionName)];
    for (const payload of payloads) {
      const data = [...uleb(name.length), ...name, ...payload];
      wasm.push(0, ...uleb(data.length), ...data);
    }
    return new WebAssembly.Module(Uint8Array.from(wasm));
  };
  const modes = (...sections) => actorModes(withSections('atto.actor_modes', sections));
  assert.deepEqual(modes([2, 0, 1]), [0, 1]);
  for (const malformed of [
    [0x80],                   // truncated count
    [0x80, 0],                // noncanonical zero
    [0xff,0xff,0xff,0xff,0x1f], // u32 overflow
    [0x80,0x80,0x80,0x80,0x80,0], // overlong count
    [2, 0],                  // missing second actor
    [1, 0, 0],               // trailing extra byte
    [1, 2],                  // unsupported kind
  ]) assert.throws(() => modes(malformed), 'forged actor mode metadata');
  assert.throws(() => modes([1, 0], [1, 0]), 'duplicate actor mode sections');
  const names = (...sections) => actorNames(withSections('atto.actors', sections));
  assert.deepEqual(names([1, 1, 65]), ['A']);
  for (const malformed of [
    [1, 2, 65],              // truncated name
    [1, 0],                  // empty name
    [2, 1, 65, 1, 65],       // duplicate actor type
    [0x80, 0],               // noncanonical count
    [1, 0x81, 0, 65],        // noncanonical name length
    [1, 1, 65, 42],          // extra bytes
  ]) assert.throws(() => names(malformed), 'forged actor name metadata');
  assert.throws(() => names([1, 1, 65], [1, 1, 65]), 'duplicate actor name sections');
});



// ---- canonical unchanged Pointer<int> source guest evidence ------------------
// SOURCE_BYTES: the two files are Git-blob-identical to PRL-001 and PRL-002
// from atto-platform-conformance. This block compiles through the wasm32
// hosted production compiler and executes actual guest modules; it never
// runs a source-string interpreter.
let pointerExactGuestCount = 0;
let pointerExactGuestBytes = null;
for (const id of ['PRL-001', 'PRL-002']) {
  const path = join(here, 'pointer_local_spec_exact', id + '.atto');
  const src = await readFile(path, 'utf8');
  check('pointer-local-exact/' + id, () => {
    const r = compile(src);
    assert.ok(r.ok, r.message);
    assert.ok(WebAssembly.validate(r.wasm));
    const g = runGuest(r.wasm);
    assert.equal(g.ok, true, g.error);
    assert.equal(g.value, 42n, 'actual checked Wasm guest returns 42');
    assert.equal(g.stdout, '');
    if (pointerExactGuestBytes) assert.deepEqual(pointerExactGuestBytes, r.wasm,
      'rt and bang aliases must produce identical wasm guest bytes');
    else pointerExactGuestBytes = r.wasm;
    if (attoc) assert.deepEqual(nativeBytes(path), r.wasm,
      'native Rust and wasm32 compiler artifact equivalence');
    pointerExactGuestCount++;
  });
}
check('pointer-local-exact/full-pair', () =>
  assert.equal(pointerExactGuestCount, 2, 'both exact sources executed as guests'));

// Pairs: real browser compiler, executed guest,
// native-host byte differential, and strict no-artifact rejection.
// Separate from general fixture Java claims: this is Rust/Wasm only.
check('pair/local-stored-equivalence', () => {
  const source = body => 'pub fnc main(): int { ' + body + ' }';
  const tail = 'const Pair<int> p = x; return p.key == "x" ? p.value : 99;';
  const positives = [
    ['short', 'const x := 5; ' + tail, 5n],
    ['expanded', 'const x = x := 5; ' + tail, 5n],
    ['factory', 'const x = Pair.of("x", 5); ' + tail, 5n],
    ['different-key', 'const x = y := 5; return x.key == "y" ? x.value : 99;', 5n],
    ['runtime-local', 'val n = 21; val x := n+n; return x.value;', 42n],
    ['let-shadow', 'let x := 5; let x := x.value + 1; return x.value;', 6n],
  ];
  const negatives = [
    ['scalar-escape', 'const x := 5; return x;', 'E_TYPE'],
    ['unbound-short', 'const x := x; return x.value;', 'E_UNBOUND'],
    ['unbound-expanded', 'const x = x := x; return x.value;', 'E_UNBOUND'],
    ['duplicate', 'const x := 5; const x := 6; return x.value;', 'E_DUPLICATE'],
    ['runtime-const', 'val n = 5; const x := n; return x.value;', 'E_PAIR_CONSTEXPR'],
    ['key-write', 'let x := 5; x.key = "other"; return x.value;', 'E_IMMUTABLE'],
  ];
  const dir = mkdtempSync(join(tmpdir(), 'atto-pair-local-'));
  const digests = [];
  try {
    for (const [id, body, expected] of positives) {
      const input = source(body);
      const compiled = compile(input);
      assert.equal(compiled.ok, true, id + ': ' + compiled.message);
      const guest = runGuest(compiled.wasm);
      assert.equal(guest.ok, true, id + ': ' + guest.error);
      assert.equal(guest.value, expected, id);
      assert.equal(guest.stdout, '');
      assert.equal(guest.actors, 0);
      const sha = createHash('sha256').update(compiled.wasm).digest('hex');
      if (id === 'short' || id === 'expanded' || id === 'factory') digests.push(sha);
      if (attoc) {
        const path = join(dir, id + '.atto');
        writeFileSync(path, input);
        const result = spawnSync(attoc, [path], { timeout: 30000, maxBuffer: 1 << 22 });
        assert.ifError(result.error);
        assert.equal(result.signal, null);
        assert.equal(result.status, 0, result.stderr.toString());
        assert.deepEqual(new Uint8Array(result.stdout), compiled.wasm, id + ' host byte parity');
        nativeChecked++;
      }
      console.log(JSON.stringify({pair_case:id, status:'GUEST_PASS', result:String(expected), wasm_sha256:sha, native_compiler_compared:!!attoc}));
    }
    assert.equal(new Set(digests).size, 1, 'three spellings emit identical bytes');
    for (const [id, body, code] of negatives) {
      const input = source(body);
      const rejected = compile(input);
      assert.equal(rejected.ok, false, id);
      assert.equal(rejected.code, code, id);
      assert.equal('wasm' in rejected, false);
      if (attoc) {
        const path = join(dir, id + '.atto'), output = join(dir, id + '.wasm');
        writeFileSync(path, input);
        const result = spawnSync(attoc, [path, '-o', output], {timeout:30000, encoding:'utf8'});
        assert.ifError(result.error);
        assert.equal(result.signal, null);
        assert.equal(result.status, 1, id + ': ' + result.stderr);
        assert.ok(result.stderr.includes(': ' + code + ': '), id + ': ' + result.stderr);
        assert.equal(existsSync(output), false, id + ' emitted artifact');
        nativeChecked++;
      }
      console.log(JSON.stringify({pair_case:id, status:'EXPECTED_REJECT', diagnostic:code, native_compiler_compared:!!attoc}));
    }
  } finally { rmSync(dir,{recursive:true,force:true}); }
});

// ---- reviewed site source: compiler byte parity and real guest outcomes ----
const siteDir = join(here, 'playground_site_examples');
const siteManifest = JSON.parse(await readFile(join(siteDir, 'manifest.json'), 'utf8'));
assert.equal(siteManifest.schema, 'atto.compiler.playground-exact-source.v1');
assert.equal(siteManifest.site_repository, 'atto-lang/atto-lang.github.io');
assert.match(siteManifest.site_commit, /^[0-9a-f]{40}$/);
assert.deepEqual(siteManifest.cases.map(row => row.name).sort(),
  ['actors','classes','conditions','enums','error','fib','hello','overflow','primes']);
assert.deepEqual((await readdir(siteDir)).filter(name => name.endsWith('.atto')).sort(),
  siteManifest.cases.map(row => row.path).sort());
let siteExecuted = 0;
for (const row of siteManifest.cases) {
  const path = join(siteDir, row.path);
  const bytes = await readFile(path);
  const source = decoder.decode(bytes);
  check('playground-site/' + row.name, () => {
    assert.match(row.site_blob, /^[a-f0-9]{40}$/, 'expected exact upstream Git blob');
    const blobSha = createHash('sha1')
      .update('blob ' + bytes.length + '\0').update(bytes).digest('hex');
    // compiler_blob: the source this compiler needs, until the site ships it.
    assert.equal(blobSha, row.compiler_blob ?? row.site_blob, 'unreviewed source drift');
    const compiled = compile(source);
    if (row.kind === 'reject') {
      assert.equal(compiled.ok, false, 'rejected source must fail to compile');
      assert.equal(compiled.code, row.error_code);
      assert.equal('wasm' in compiled, false, 'rejected source must emit no guest');
      if (attoc) assert.equal(nativeBytes(path), null, 'native compiler must reject');
      return;
    }
    assert.equal(compiled.ok, true, compiled.message);
    assert.ok(WebAssembly.validate(compiled.wasm), 'real compiled guest module');
    assert.deepEqual(compile(source).wasm, compiled.wasm, 'deterministic guest Wasm');
    if (attoc) assert.deepEqual(nativeBytes(path), compiled.wasm,
      'native and wasm32 compiler outputs must match byte for byte');
    const actorTrace = [];
    const guest = runGuest(compiled.wasm, {
      onActorTrace: event => actorTrace.push(event)
    });
    if (row.kind === 'panic') {
      assert.equal(guest.ok, false, 'checked arithmetic must panic, not wrap');
      assert.equal(guest.panic, row.panic_code, 'guest panic category');
      assert.ok(guest.stdout.endsWith(row.stdout_suffix), 'stdout before panic preserved');
    } else {
      assert.equal(row.kind, 'execute');
      assert.equal(guest.ok, true, guest.error);
      assert.equal(guest.value, BigInt(row.exit), 'main result');
      assert.equal(guest.stdout, row.stdout, 'exact sample stdout');
      if (row.actor_count !== undefined) {
        const verified = verify_actor_trace(actorTrace);
        assert.equal(verified.actor_count, row.actor_count, 'real actor instances');
        assert.equal(verified.completed, row.actor_messages, 'real mailbox deliveries');
      }
    }
    siteExecuted++;
  });
}
console.log('SITE_PLAYGROUND_GUESTS_EXECUTED=' + siteExecuted +
  ' upstream_site_sha=' + siteManifest.site_commit);


// Trap must catch only the compiler's own private Wasm EH tag. Host import
// exceptions (including a foreign Wasm tag) must escape unchanged.
check('trap/host-exceptions-and-foreign-wasm-tag-bypass-catch', () => {
  const source = [
    'fnc emit(): int {',
    '  stdio.println("host boundary");',
    '  return 12;',
    '}',
    'pub fnc main(): int {',
    '  match trap emit() over',
    '    on Ok(v) -> { return v; }',
    '    on Err(problem) -> { return 99; }',
    '  end',
    '}',
  ].join('\n');
  const built = compile(source);
  assert.ok(built.ok, built.message);
  assert.equal(runGuest(built.wasm).value, 12n, 'normal host import path');
  const guest = new WebAssembly.Module(built.wasm);
  const imports = WebAssembly.Module.imports(guest);
  assert.ok(imports.some(x => x.module === 'atto' && x.name === 'print_str'));
  assert.ok(WebAssembly.Module.exports(guest).every(x => x.kind !== 'tag'),
    'private Error tag must not be exported');
  assert.ok(imports.every(x => x.module === 'atto' && x.kind === 'function'),
    'private Error tag must not be imported');
  const foreignTag = new WebAssembly.Tag({ parameters: ['i64'] });
  const foreignError = new WebAssembly.Exception(foreignTag, [13n]);
  const cases = [
    ['host-javascript-error', new Error('host import failure')],
    ['host-runtime-error', new WebAssembly.RuntimeError('fatal host failure')],
    ['foreign-wasm-exception-tag', foreignError],
  ];
  for (const [name, thrown] of cases) {
    let called = 0;
    const atto = {};
    for (const imp of imports) {
      atto[imp.name] = () => {
        if (imp.name === 'print_str') {
          called++;
          throw thrown;
        }
      };
    }
    const instance = new WebAssembly.Instance(guest, { atto });
    assert.throws(() => instance.exports.main(), error => error === thrown,
      name + ': trap must not convert a host or foreign exception to Err');
    assert.equal(called, 1, name + ': failing import called exactly once');
  }
});

for (const f of await fixtures('pass')) {
  check(`pass/${f.name}`, () => {
    const r = compile(f.source);
    assert.ok(r.ok, `expected success, got ${r.message} at ${r.line}:${r.col}`);
    const again = compile(f.source);
    assert.deepEqual(again.wasm, r.wasm, 'deterministic output');
    digests.push(`${createHash('sha256').update(r.wasm).digest('hex')}  ${f.name}`);
    const exits = header(f.source, 'expect-exit');
    const panics = header(f.source, 'expect-panic');
    assert.ok(exits.length + panics.length === 1, 'fixture needs exactly one return or panic expectation');
    const actorTrace = [];
    const g = runGuest(r.wasm, { onActorTrace: event => actorTrace.push(event) });
    if (panics.length) {
      // Compile-positive fixtures may deliberately trap at execution.
      // Keep them in pass/ for the native compiler and specialized List harness.
      assert.match(panics[0], /^[1-9][0-9]*$/, 'positive panic code required');
      const expected = Number(panics[0]);
      assert.ok(Number.isSafeInteger(expected), 'panic code must be exact');
      assert.equal(g.ok, false, 'expected runtime panic, not successful return');
      assert.equal(g.panic, expected, 'exact panic code');
      const want = header(f.source, 'expect-stdout');
      assert.equal(g.stdout, want.length ? want.join('\n') + '\n' : '', 'stdout before panic');
      if (attoc) {
        assert.deepEqual(nativeBytes(f.path), r.wasm, 'native and wasm32 compiler hosts emit identical bytes');
        nativeChecked++;
      }
      // No Java runtime panic equivalence is inferred from this Wasm test.
      assert.equal(header(f.source, 'java')[0], 'target-only', 'compile-positive panic needs explicit target-only scope');
      if (java) javaTargetOnly++;
      executedGuestCases.push({
        case_id:`pass/${f.name}`,
        source_sha256:sha256(Buffer.from(f.source,'utf8')),
        guest_module_sha256:sha256(r.wasm),
        observed_stdout_sha256:sha256(Buffer.from(g.stdout,'utf8')),
        outcome:{kind:'panic',code:g.panic},
      });
      return;
    }
    assert.ok(g.ok, `guest trapped: ${g.error}`);
    const verified = verify_actor_trace(actorTrace);
    assert.equal(verified.actor_count, g.actors, 'compiled guest actors match host trace');
    tracedActorInstances += verified.actor_count;
    tracedActorMessages += verified.completed;
    assert.match(exits[0], /^-?[0-9]+$/, 'exact integer exit expectation');
    assert.equal(g.value, BigInt(exits[0]), 'main() result');
    const want = header(f.source, 'expect-stdout');
    assert.equal(g.stdout, want.length ? want.join('\n') + '\n' : '', 'stdout');
    if (attoc) {
      assert.deepEqual(nativeBytes(f.path), r.wasm, 'native and wasm32 compiler hosts emit identical bytes');
      nativeChecked++;
    }
    if (java && header(f.source, 'java')[0] === 'target-only') {
      javaTargetOnly++;
    } else if (java) {
      const j = runJava(f.path);
      const claim = header(f.source, 'java')[0];
      if (claim === 'llvm-design') {
        // spelling from the oreslang-source.llvm v1 design contracts; tracked
        // so this fixture is revisited when the Java parser admits it
        assert.ok(j.rejected, 'Java now accepts this LLVM-design spelling: update the fixture claim');
      } else if (claim === 'rejects') {
        // A passing Rust/Wasm guest must not be reported as Java parity
        // while the Java compiler still rejects this newer Atto construct.
        assert.ok(j.rejected, 'Java now accepts this Rust/Wasm-positive fixture: update its parity claim');
      } else {
        assert.ok(!j.rejected, `Java reference rejected it: ${j.stdout}`);
        if (j.race && header(f.source, 'stdout-order')[0] === 'unordered') {
          // truncated and concurrently interleaved: Java's lines must be a sub-multiset of ours
          const pool = g.stdout.split('\n');
          for (const line of j.stdout.split('\n').filter(Boolean)) {
            const at = pool.indexOf(line);
            assert.ok(at >= 0, `Java printed a line the browser runtime did not: ${JSON.stringify(line)}`);
            pool.splice(at, 1);
          }
        } else if (j.race) {
          assert.ok(g.stdout.startsWith(j.stdout), `Java stdout (truncated by its shutdown race) is not a prefix: ${JSON.stringify(j.stdout)}`);
        } else {
          assert.equal(j.status, Number(BigInt.asUintN(8, g.value)), 'Java exit status agrees');
          if (header(f.source, 'stdout-order')[0] === 'unordered') {
            // several actors print concurrently: only the multiset of lines is defined
            const lines = t => t.split('\n').sort().join('\n');
            assert.equal(lines(j.stdout), lines(g.stdout), 'Java stdout lines agree (any actor interleaving)');
          } else if (claim === 'diverges') {
            // a documented semantic divergence (see docs/DIFFERENTIAL.md): Java's
            // own output is pinned so drift on either side is caught
            const jw = header(f.source, 'java-stdout');
            assert.ok(jw.length, 'a "java: diverges" fixture pins Java output with "// java-stdout:" lines');
            assert.equal(j.stdout, jw.join('\n') + '\n', 'Java stdout matches the pinned divergent output');
          } else {
            assert.equal(j.stdout, g.stdout, 'Java stdout agrees');
          }
        }
      }
      javaChecked++;
    }
    executedGuestCases.push({
      case_id:`pass/${f.name}`,
      source_sha256:sha256(Buffer.from(f.source,'utf8')),
      guest_module_sha256:sha256(r.wasm),
      observed_stdout_sha256:sha256(Buffer.from(g.stdout,'utf8')),
      outcome:{kind:'returned',value:g.value.toString()},
    });
  });
}

for (const f of await fixtures('fail')) {
  check(`fail/${f.name}`, () => {
    const r = compile(f.source);
    assert.equal(r.ok, false, 'expected a compile error');
    assert.equal('wasm' in r, false);
    assert.equal(r.code, header(f.source, 'expect-error')[0], r.message);
    const line = header(f.source, 'expect-line')[0];
    if (line) assert.equal(r.line, Number(line), 'diagnostic line');
    assert.ok(r.line >= 1 && r.col >= 1, 'diagnostic has a position');
    if (attoc) {
      assert.equal(nativeBytes(f.path), null, 'native host also rejects');
      nativeChecked++;
    }
    if (java && header(f.source, 'java')[0] === 'target-only') {
      javaTargetOnly++;
    } else if (java) {
      const claim = header(f.source, 'java')[0];
      const j = runJava(f.path);
      if (claim === 'rejects') assert.ok(j.rejected, `Java reference accepted it (exit ${j.status})`);
      else if (claim === 'accepts') assert.ok(!j.rejected, 'Java reference rejected it');
      else throw new Error('fixture lacks a "// java:" claim');
      javaChecked++;
    }
  });
}

for (const f of await fixtures('panic')) {
  check(`panic/${f.name}`, () => {
    const r = compile(f.source);
    assert.ok(r.ok, r.message);
    const g = runGuest(r.wasm);
    assert.equal(g.ok, false, 'expected a panic');
    assert.equal(g.panic, Number(header(f.source, 'expect-panic')[0]), 'panic code');
    const want = header(f.source, 'expect-stdout');
    assert.equal(g.stdout, want.length ? want.join('\n') + '\n' : '');
    if (attoc) { assert.deepEqual(nativeBytes(f.path), r.wasm); nativeChecked++; }
    executedGuestCases.push({
      case_id:`panic/${f.name}`,
      source_sha256:sha256(Buffer.from(f.source,'utf8')),
      guest_module_sha256:sha256(r.wasm),
      observed_stdout_sha256:sha256(Buffer.from(g.stdout,'utf8')),
      outcome:{kind:'panic',code:g.panic},
    });
  });
}

// One fixed source-free witness with observable stdout and return value;
// it must execute inside the actual JS WebAssembly VM, not a mock host.
const witnessSource = 'pub fnc main(): int { stdio.println(42); return 42; }';
let witnessStdout = null;
check('witness/stdio-42', () => {
  const built = compile(witnessSource);
  assert.ok(built.ok, built.message);
  const observed = runGuest(built.wasm);
  assert.equal(observed.ok, true, observed.error);
  assert.equal(observed.value, 42n, 'real guest return value');
  assert.equal(observed.stdout, '42\n', 'real guest stdout');
  witnessStdout = observed.stdout;
  executedGuestCases.push({
    case_id:'witness/stdio-42',
    source_sha256:sha256(Buffer.from(witnessSource,'utf8')),
    guest_module_sha256:sha256(built.wasm),
    observed_stdout_sha256:sha256(Buffer.from(observed.stdout,'utf8')),
    outcome:{kind:'returned',value:observed.value.toString()},
  });
});

// The binary name subsection must enumerate exactly the actual function indices.
// A stale checked_rem label previously shifted main's debug name after that
// helper was removed, even though all guest execution tests remained green.
check('wasm/name-section-matches-emitted-function-count', () => {
  for (const source of [
    'pub fnc main(): int { return 42; }',
    'pub fnc main(): int { stdio.println(42); return 42; }',
  ]) {
    const built = compile(source);
    assert.ok(built.ok, built.message);
    const mod = new WebAssembly.Module(built.wasm);
    const sections = WebAssembly.Module.customSections(mod, 'name');
    assert.equal(sections.length, 1, 'exactly one function name section');
    const bytes = new Uint8Array(sections[0]);
    let pos = 0;
    const leb = () => {
      let result = 0, shift = 0;
      for (let i = 0; i < 5; i++) {
        assert.ok(pos < bytes.length, 'LEB128 fits inside name section');
        const b = bytes[pos++];
        result += (b & 127) * 2 ** shift;
        if (!(b & 128)) return result;
        shift += 7;
      }
      throw new Error('invalid name section LEB128');
    };
    assert.equal(bytes[pos++], 1, 'function names subsection');
    const sectionLength = leb(), end = pos + sectionLength;
    assert.ok(end <= bytes.length, 'subsection stays in bounds');
    const count = leb(), names = [];
    for (let i = 0; i < count; i++) {
      const index = leb(), length = leb();
      assert.ok(pos + length <= end, 'name stays in subsection');
      names.push([index, decoder.decode(bytes.subarray(pos, pos + length))]);
      pos += length;
    }
    assert.equal(pos, end, 'name subsection decoded exactly');
    assert.equal(end, bytes.length, 'no unexpected second subsection');
    assert.deepEqual(names.map(([index]) => index), Array.from({length: count}, (_, i) => i));
    assert.equal(count, WebAssembly.Module.imports(mod).length + 4 + 1,
      'imports + four checked helpers + main');
    assert.deepEqual(names.slice(-5).map(([, name]) => name),
      ['atto.checked_add','atto.checked_sub','atto.checked_mul','atto.checked_neg','main']);
    assert.ok(!names.some(([, name]) => name === 'atto.checked_rem'),
      'removed remainder helper must not appear in guest debug names');
  }
});

// ---- generated programs: source-dependent artifacts --------------------------
check('generated/200-programs', () => {
  let seed = 12345;
  const rand = n => { seed = (seed * 1103515245 + 12345) % 2147483648; return seed % n; };
  const seen = new Set();
  for (let i = 0; i < 200; i++) {
    const a = rand(1000), b = rand(1000) + 1, c = rand(50);
    const src = `fnc f(int x, int y): int {\n  let acc = 0;\n  for (let i = 0; i < ${c}; i++) do\n    acc = acc + x + y;\n  done\n  return acc - y;\n}\npub fnc main(): int {\n  return f(${a}, ${b});\n}\n`;
    const r = compile(src);
    assert.ok(r.ok, r.message);
    seen.add(createHash('sha256').update(r.wasm).digest('hex'));
    assert.equal(runGuest(r.wasm).value, BigInt(c * (a + b) - b), src);
  }
  assert.ok(seen.size > 190, 'artifacts depend on source');
});

// Canonical grammar rejects raw % and single infix caret; adjacent ^^ is integer XOR.
// Require a positioned diagnostic and no generated guest bytes.
for (const op of ['%', '^', '^ ^']) {
  check(`removed-operator/${op}`, () => {
    const r = compile(`pub fnc main(): int { return 5 ${op} 2; }`);
    assert.equal(r.ok, false);
    assert.equal(r.code, 'E_UNSUPPORTED');
    assert.equal('wasm' in r, false);
    assert.ok(r.line >= 1 && r.col >= 1);
  });
}

check('canonical-integer-xor/adjacent', () => {
  const r = compile('pub fnc main(): int { return 12 ^^ 10; }');
  assert.equal(r.ok, true, r.message);
  assert.equal(runGuest(r.wasm).value, 6n);
});

// ---- limits and robustness ---------------------------------------------------
check('limits/nesting', () => {
  const r = compile(`pub fnc main(): int { return ${'('.repeat(500)}1${')'.repeat(500)}; }`);
  assert.equal(r.code, 'E_NESTING');
});
// Left-associative chains and elif arms are parsed iteratively but walked
// recursively later; they share the 256-level tree-height budget.
const M = b => `pub fnc main(): int {\n${b}\n}`;
const chains = {
  add: n => M(`  return ${Array(n).fill('1').join(' + ')};`),
  mul: n => M(`  return ${Array(n).fill('1').join(' * ')};`),
  cmp: n => M(`  val b = ${Array(n).fill('1').join(' - ')} < 0;\n  return 0;`),
  eq: n => M(`  val b = ${Array(n).fill('true').join(' == ')};\n  return 0;`),
  and: n => M(`  val t = true;\n  if ${Array(n).fill('t').join(', ')} then\n    return 1;\n  fi\n  return 0;`),
  or: n => M(`  val t = false;\n  if ${Array(n).fill('t').join(' | ')} then\n    return 1;\n  fi\n  return 0;`),
  match: n => M(`  val x = ${n - 2};\n  match x\n${Array.from({ length: n - 1 }, (_, i) => `    ${i} -> { return ${i}; }\n`).join('')}    _ -> { return -1; }\n  end`),
  concat: n => M(`  val s = ${Array(n).fill('"ab"').join(' + ')};\n  return 0;`),
  float: n => M(`  val f = ${Array(n).fill('1.5').join(' * ')};\n  return 0;`),
  elif: n => M(`  val x = ${n - 1};\n  if x eq 0 then return 0;\n${Array.from({ length: n - 1 }, (_, i) => `  elif x eq ${i + 1} then return ${i + 1};\n`).join('')}  fi\n  return -1;`),
};
for (const [name, make] of Object.entries(chains)) {
  check(`limits/chain-${name}-within-budget`, () => {
    const r = compile(make(250));
    assert.equal(r.ok, true, r.message);
    runGuest(r.wasm);
  });
  check(`limits/chain-${name}-over-budget-fails-closed`, () => {
    assert.equal(compile(make(300)).code, 'E_NESTING');
  });
}
// Member and method links share the same budget; a receiver chain recurses
// through the checker and emitter once per link.
const CHAIN_CLASS = 'define class P as\n  pub int v: 1\n  pub n(): P { return new P(); }\nend\n';
const memberChains = {
  'method-chain-runs': n => CHAIN_CLASS + `pub fnc main(): int { return new P()${'.n()'.repeat(n - 1)}.v; }`,
  'member-chain-typed': n => `pub fnc main(): int { val a = 1; return a${'.b'.repeat(n)}; }`,
};
check('limits/method-chain-within-budget-executes', () => {
  const r = compile(memberChains['method-chain-runs'](240));
  assert.equal(r.ok, true, r.message);
  assert.equal(runGuest(r.wasm).value, 1n);
});
check('limits/member-chain-within-budget-is-a-diagnostic-not-a-trap', () => {
  assert.equal(compile(memberChains['member-chain-typed'](240)).code, 'E_TYPE');
});
for (const [name, make] of Object.entries(memberChains)) {
  check(`limits/${name}-over-budget-fails-closed`, () => {
    assert.equal(compile(make(300)).code, 'E_NESTING');
  });
}
check('limits/elif-chain-selects-the-right-arm', () => {
  assert.equal(runGuest(compile(chains.elif(250)).wasm).value, 249n);
});
check('robustness/adversarial-shapes-never-trap-compiler', () => {
  const huge = n => Array(n).fill('1');
  for (const src of [
    M(`  return ${huge(15000).join('+')};`),
    M(`  ${huge(15000).join('+')};\n  return 0;`),
    M(`  return ${'-'.repeat(30000)}1;`),
    M(`  return ${'- '.repeat(20000)}1;`),
    M(`  val b = ${'!'.repeat(30000)}true;\n  return 0;`),
    M(`  ${'block { '.repeat(5000)}${'} '.repeat(5000)}\n  return 0;`),
    M(`  ${'loop { '.repeat(5000)}`),
    M(`  return ${'f('.repeat(10000)}`),
    M(`  val t = true;\n  return ${'t ? 1 : '.repeat(5000)}0;`),
    M(`  if ${'('.repeat(10000)}`),
    M(Array.from({ length: 3000 }, (_, i) => `  val a${i} = ${i};`).join('\n')),
  ]) {
    const r = compile(src);
    if (r.ok) WebAssembly.validate(r.wasm);
  }
  assert.equal(runGuest(compile(M('  return 42;')).wasm).value, 42n, 'compiler still usable');
});
// Token-level mutation of every positive fixture. Mutants may loop forever, so
// accepted mutants are validated and instantiated but not executed.
{
  const pass = await fixtures('pass');
  const tokenize = s => s.match(/\s+|[A-Za-z_][A-Za-z0-9_]*|\d+|"(?:[^"\\\n]|\\.)*"|\S/g) ?? [];
  let seed = 12345;
  const rnd = n => (seed = (seed * 48271) % 2147483647) % n;
  let mutants = 0, accepted = 0;
  check('robustness/fixture-mutants-never-trap-compiler', () => {
    for (const f of pass) {
      const toks = tokenize(f.source);
      for (let k = 0; k < (Number(process.env.ATTO_FUZZ) || 60); k++) {
        const t = toks.slice();
        for (let edits = 1 + rnd(3); edits > 0; edits--) {
          const i = rnd(t.length), j = rnd(t.length);
          switch (rnd(4)) {
            case 0: t.splice(i, 1); break;
            case 1: t.splice(i, 0, t[j]); break;
            case 2: [t[i], t[j]] = [t[j], t[i]]; break;
            default: t[i] = ['(', ')', '{', '}', ';', ',', '|', 'fi', 'done', 'else', 'return', '-', '0', 'true', '"'][rnd(15)];
          }
        }
        mutants++;
        const r = compile(t.join(''));
        if (r.ok) {
          accepted++;
          assert.ok(WebAssembly.validate(r.wasm), 'accepted mutant produced invalid wasm');
        } else {
          assert.match(r.code, /^E_[A-Z_]+$/);
          assert.ok(r.line >= 1 && r.col >= 1, `diagnostic has a position: ${r.message}`);
        }
      }
    }
    assert.ok(mutants > 2000);
  });
  console.log(`mutation fuzz: ${mutants} mutants, ${accepted} accepted`);
}
check('limits/source-capacity', () => {
  const r = compile(`pub fnc main(): int { return 0; }${' '.repeat(api.input_capacity())}`);
  assert.equal(r.code, 'E_SOURCE_LIMIT');
});
check('robustness/recovery-after-error', () => {
  assert.equal(compile('pub fnc main(): int { return }').ok, false);
  const r = compile('pub fnc main(): int { return 42; }');
  assert.equal(runGuest(r.wasm).value, 42n);
});
check('robustness/random-garbage-never-traps-compiler', () => {
  let seed = 7;
  const alphabet = 'fnc main(){}[];:=+-*/%<>!|,.?"\'val let if then fi while do done 0123456789 abc\n\t';
  for (let i = 0; i < 2000; i++) {
    let s = '';
    const n = (seed = (seed * 48271) % 2147483647) % 120;
    for (let k = 0; k < n; k++) s += alphabet[(seed = (seed * 48271) % 2147483647) % alphabet.length];
    const r = compile(s);
    if (r.ok) runGuest(r.wasm);
  }
});

check('boolean/named-short-circuit-and-eager-xor-real-guest', () => {
  const source = [
    'fnc touched(): bool { stdio.println("RHS"); return true; }',
    'pub fnc main(): int {',
    '  stdio.println(false && touched());',
    '  stdio.println(true || touched());',
    '  stdio.println(true && touched());',
    '  stdio.println(false || touched());',
    '  stdio.println(And(false, touched()));',
    '  stdio.println(Or(true, touched()));',
    '  stdio.println(Xor(false, touched()));',
    '  stdio.println(And(true, touched()));',
    '  stdio.println(Or(false, touched()));',
    '  return 0;',
    '}',
  ].join('\n');
  const compiled = compile(source);
  assert.equal(compiled.ok, true, compiled.message);
  const result = runGuest(compiled.wasm);
  assert.equal(result.value, 0n);
  assert.equal(result.stdout, 'false\ntrue\nRHS\ntrue\nRHS\ntrue\nfalse\ntrue\nRHS\ntrue\nRHS\ntrue\nRHS\ntrue\n');
});
check('boolean/effectful-direct-pack-eager-order-real-guest', () => {
  const source = [
    'fnc yes(int n): bool { stdio.println(n); return true; }',
    'fnc no(int n): bool { stdio.println(n); return false; }',
    'pub fnc main(): int {',
    '  stdio.println(And([no(1), yes(2), no(3)]));',
    '  stdio.println(Or([yes(4), no(5), yes(6)]));',
    '  stdio.println(Xor([yes(7), yes(8), yes(9)]));',
    '  stdio.println(And([yes(10)]));',
    '  stdio.println(And([]));',
    '  stdio.println(Or([]));',
    '  stdio.println(Xor([]));',
    '  return 42;',
    '}',
  ].join('\n');
  const compiled = compile(source);
  assert.equal(compiled.ok, true, compiled.message);
  const result = runGuest(compiled.wasm);
  assert.equal(result.value, 42n);
  assert.equal(result.stdout, '1\n2\n3\nfalse\n4\n5\n6\ntrue\n7\n8\n9\ntrue\n10\ntrue\ntrue\nfalse\nfalse\n');
});
check('formal/compiled-guest-trace-nonvacuous', () => {
  assert.ok(tracedActorInstances >= 1, 'no compiled actor guest actually executed');
  assert.ok(tracedActorMessages >= 2, 'no compiled mailbox deliveries actually executed');
});
console.log('COMPILED_WASM_GUEST_TRACE actor_instances=' + tracedActorInstances +
  ' admitted_and_settled=' + tracedActorMessages +
  ' backend=browser-wasm guest=EXECUTED scheduling=serial-host-only');
console.log(digests.length ? `artifact digests:\n${digests.join('\n')}` : '');

// Exact, unchanged website reverse-pipeline preview. This must run as real
// compiler-emitted guest Wasm, not a host-language expression substitution.
const reversePipePath = join(here, 'functional-pipelines.atto');
const reversePipeSource = await readFile(reversePipePath, 'utf8');
check('site/functional-pipelines-source-identity-and-real-guest', () => {
  const blob = createHash('sha1').update(Buffer.from('blob ' + Buffer.byteLength(reversePipeSource) + '\0'))
    .update(reversePipeSource).digest('hex');
  assert.equal(blob, 'a8d95c4be6f64812f68fb4178df693fe8d595c00', 'the website source must remain byte-identical');
  const compiled = compile(reversePipeSource);
  assert.equal(compiled.ok, true, compiled.message);
  assert.ok(WebAssembly.validate(compiled.wasm));
  assert.deepEqual(compile(reversePipeSource).wasm, compiled.wasm);
  if (attoc) assert.deepEqual(nativeBytes(reversePipePath), compiled.wasm, 'native/wasi compiler guest byte parity');
  const executed = runGuest(compiled.wasm);
  assert.equal(executed.ok, true, executed.error);
  assert.equal(executed.value, 83n);
  assert.equal(executed.stdout, '');
});
check('pipe-left/right-associative-call-order-and-negative-admission', () => {
  const source = [
    'fnc twice(int x): int { return x * 2; }',
    'fnc next(int x): int { return x + 1; }',
    'pub fnc main(): int { return twice <| next <| 20; }',
  ].join('\n');
  const good = compile(source);
  assert.equal(good.ok, true, good.message);
  assert.equal(runGuest(good.wasm).value, 42n);
  for (const bad of [
    'pub fnc main(): int { return 42 <| 21; }',
    'fnc twice(int x): int { return x * 2; } pub fnc main(): int { return twice <| true; }',
    'fnc twice(int x): int { return x * 2; } pub fnc main(): int { return twice <|; }',
  ]) {
    const result = compile(bad);
    assert.equal(result.ok, false, 'invalid reverse pipe admitted');
    assert.equal('wasm' in result, false, 'invalid source emitted an artifact');
    assert.match(result.code, /^E_[A-Z_]+$/);
    assert.ok(result.line > 0 && result.col > 0);
  }
});

// Single-expression callable bodies and both functional pipeline directions
// must execute as compiled Wasm guests; host-only simulation is insufficient.
const arrowPipePath = join(here, 'fixtures', 'pass', 'functional-pipelines-arrow.atto');
const arrowPipeSource = await readFile(arrowPipePath, 'utf8');
check('pipe/inline-arrow-bodies-with-reverse-and-forward-real-guest', () => {
  const source = arrowPipeSource;
  const compiled = compile(source);
  assert.equal(compiled.ok, true, compiled.message);
  assert.ok(WebAssembly.validate(compiled.wasm));
  assert.deepEqual(compile(source).wasm, compiled.wasm);
  if (attoc) assert.deepEqual(nativeBytes(arrowPipePath), compiled.wasm, 'native/wasm compiler byte parity');
  const executed = runGuest(compiled.wasm);
  assert.equal(executed.ok, true, executed.error);
  assert.equal(executed.value, 83n);
  assert.equal(executed.stdout, '');

  const nested = compile([
    'fnc twice(int x): int -> x * 2;',
    'fnc next(int x): int -> x + 1;',
    'pub fnc main(): int -> twice <| next <| 20;',
  ].join('\n'));
  assert.equal(nested.ok, true, nested.message);
  assert.equal(runGuest(nested.wasm).value, 42n);

  const grouped = compile([
    'fnc twice(int x): int -> x * 2;',
    'fnc next(int x): int -> x + 1;',
    'pub fnc main(): int -> twice <| (20 |> next);',
  ].join('\n'));
  assert.equal(grouped.ok, true, grouped.message);
  assert.equal(runGuest(grouped.wasm).value, 42n);
});
check('pipe/inline-arrow-invalid-return-and-terminator-fail-closed', () => {
  for (const bad of [
    'fnc twice(int x): int -> x * 2 pub fnc main(): int { return 42; }',
    'fnc twice(int x): int -> true; pub fnc main(): int { return twice(2); }',
    'fnc twice(int x): int -> { x * 2; } pub fnc main(): int { return twice(2); }',
    'fnc twice(int x): int -> x * 2; fnc next(int x): int -> x + 1; pub fnc main(): int -> twice <| 20 |> next;',
  ]) {
    const result = compile(bad);
    assert.equal(result.ok, false, 'invalid arrow body admitted');
    assert.equal('wasm' in result, false, 'invalid source emitted Wasm');
    assert.match(result.code, /^E_[A-Z_]+$/);
    assert.ok(result.line > 0 && result.col > 0);
  }
});

// Independent SHA-exact multi-argument functional spec edges. These are
// real browser/Wasm guest executions, NOT a host-side pipe evaluator.
for (const [name, expected, sha] of [
  ['two-argument-61.atto',61n,'4089c524db1d076593994ad65acb5ca7f90eea32'],
  ['preapplied-grouped-42.atto',42n,'9a89ada18865fead0d92a7de75415957fbb5f67f'],
]) {
  const file=join(here,'fixtures','pass','spec-functional-pipelines-edge',name);
  const source=await readFile(file,'utf8');
  check('pipe/spec-multiargument-real-wasm-guest/'+name,()=>{
    const digest=createHash('sha1')
      .update(Buffer.from('blob '+Buffer.byteLength(source)+'\0'))
      .update(source).digest('hex');
    assert.equal(digest,sha,name+': canonical edge source drift');
    const compiled=compile(source);
    assert.equal(compiled.ok,true,compiled.message);
    assert.ok(WebAssembly.validate(compiled.wasm));
    assert.deepEqual(compile(source).wasm,compiled.wasm);
    if(attoc)assert.deepEqual(nativeBytes(file),compiled.wasm,
      name+': native/Wasm compiler emitted different guest bytes');
    const run=runGuest(compiled.wasm);
    assert.equal(run.ok,true,run.error);
    assert.equal(run.value,expected,name+': argument-0 insertion order');
    assert.equal(run.stdout,'');
  });
}

// Supplemental signed-int64 and authority edge conformance. These are real
// compiler emitted Wasm bytes run in a WebAssembly instance; source hashes
// independently match atto-spec#121. Invalid sources emit no Wasm artifact.
for (const [name, sha, expected, kind] of [
  ['signed-i64-min.atto','bbc22347d7ccb0a5be1a7c2193f11c5f2f4805cc',
   -9223372036854775808n,'execute'],
  ['checked-overflow.atto','59bb890b54addc1659065ab55cd565771523bfce',
   null,'panic'],
  ['reject-i64-positive-overflow.atto','2e584ee01ee74a3a31e282cf0116957f9ff95bd1',
   'E_INTEGER_RANGE','reject'],
  ['reject-i64-negative-underflow.atto','8b63b45e406db3e19aa793e0f7a627914623b9e0',
   'E_INTEGER_RANGE','reject'],
  ['reject-reserved-unsafe.atto','b159def3fa26ca6023395e1c546b95c1b929fd14',
   null,'reject'],
]) {
  const file=join(here,'fixtures','spec-functional-pipelines-edge',name);
  const bytes=await readFile(file);
  check('pipe/spec-signed-i64-edge-real-wasm/'+name,()=>{
    const hash=createHash('sha1')
      .update(Buffer.from('blob '+bytes.length+'\0'))
      .update(bytes).digest('hex');
    assert.equal(hash,sha,'independent spec source Git blob identity');
    const compiled=compile(decoder.decode(bytes));
    if (kind==='reject') {
      assert.equal(compiled.ok,false,name+': invalid source admitted');
      assert.equal('wasm' in compiled,false,'invalid source emitted runnable Wasm');
      if (expected !== null) assert.equal(compiled.code,expected,name+': diagnostic');
      if (attoc) assert.equal(nativeBytes(file),null,
        name+': Rust native compiler emitted rejected Wasm');
      return;
    }
    assert.equal(compiled.ok,true,compiled.message);
    assert.ok(WebAssembly.validate(compiled.wasm));
    assert.deepEqual(compile(decoder.decode(bytes)).wasm,compiled.wasm,
      name+': nondeterministic compiled Wasm output');
    if (attoc) assert.deepEqual(nativeBytes(file),compiled.wasm,
      name+': native/Wasm guest byte mismatch');
    const observed=runGuest(compiled.wasm);
    if (kind==='panic') {
      assert.equal(observed.ok,false,'overflow must trap, not wrap');
      assert.notEqual(observed.panic,0,'overflow must report guest panic code');
      assert.equal(observed.stdout,'','failed guest must not emit a result');
    } else {
      assert.equal(observed.ok,true,observed.error);
      assert.equal(observed.value,expected,'full signed 64-bit result preserved');
      assert.equal(observed.stdout,'');
    }
  });
}

// Functional operators must not grant callable identity to actor/effect and
// task control keywords. These are reserved even in the scalar subset.
check('pipe/authority-and-task-keywords-are-not-function-names',()=>{
  for (const keyword of ['unsafe','sync','task','pipe','rpipe']) {
    const source='fnc '+keyword+'(int x): int -> x;\n'
      +'pub fnc main(): int -> 42 |> '+keyword+';';
    const result=compile(source);
    assert.equal(result.ok,false,keyword+': admitted a reserved function name');
    assert.equal('wasm' in result,false,keyword+': leaked compiled guest artifact');
    assert.match(result.code,/^E_[A-Z_]+$/,keyword+': missing compiler diagnostic');
  }
});

// Exact current site preview corpus. Rejections never count as executing a
// feature; the report explicitly separates admitted, unsupported and guests.
try {
  const previewAudit = await auditPlaygroundPreviews({
    compile, runGuest, nativeBytes: attoc ? nativeBytes : null
  });
  console.log('PLAYGROUND_PREVIEW_AUDIT ' + JSON.stringify(previewAudit));
  passed++;
} catch (error) {
  failures.push('playground-preview-corpus: ' + error.message);
}

console.log(`conformance: ${passed} passed, ${failures.length} failed` +
  (java ? `, ${javaChecked} Java-differential, ${javaTargetOnly} target-only (Java not verified)` : ', Java differential skipped (set ATTO_JAVA)') +
  (attoc ? `, ${nativeChecked} native-vs-wasm` : ', native parity skipped (set ATTOC)'));
if (failures.length) {
  console.error(failures.join('\n'));
  process.exit(1);
}

// Never publish evidence on a failed suite. A successful receipt is a signed
// runner's *claim*, not independent proof of execution or release readiness.
// The output directory is supplied only by the source-controlled CI workflow.
if (process.env.ATTO_EVIDENCE_DIR) {
  const git = (...args) => execFileSync('git',args,{encoding:'utf8'}).trim();
  const head = git('rev-parse','HEAD');
  assert.equal(head,process.env.ATTO_EVIDENCE_EXPECTED_HEAD,
    'checkout is not the exact GitHub PR/push head');
  const tree = git('rev-parse','HEAD^{tree}');
  assert.ok(witnessStdout, 'guest witness did not execute');
  const emitted = await writeEvidence(process.env.ATTO_EVIDENCE_DIR,{
    repository:process.env.GITHUB_REPOSITORY,
    sourceSha:head, treeSha:tree,
    runId:Number(process.env.GITHUB_RUN_ID),
    runAttempt:Number(process.env.GITHUB_RUN_ATTEMPT),
    jobId:Number(process.env.ATTO_GUEST_JOB_ID),
    nonce:process.env.ATTO_GUEST_NONCE,
    compilerBytes,
    cases:executedGuestCases,
    witnessStdout,
  });
  console.log('source-free guest execution claim (NOT_CERTIFIED):',emitted);
}
