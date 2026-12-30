import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {compilerLoader} from '../browser/compiler-module.mjs';

const binary = await readFile(process.env.ATTO_RUST_WASM_COMPILER ??
  new URL('../target/wasm32-unknown-unknown/release/atto_compiler.wasm', import.meta.url));
const wasm = bytes => new Response(bytes, {headers: {'Content-Type': 'application/wasm'}});

test('concurrent requests share code, never mutable worker state', async t => {
  const fetch = t.mock.method(globalThis, 'fetch', async () => wasm(binary));
  const load = compilerLoader('/compiler');
  const [a,b] = await Promise.all([load(), load()]);
  assert.equal(a,b);
  assert.equal(await load(),a);
  assert.equal(fetch.mock.callCount(),1);
  const left = new WebAssembly.Instance(a).exports;
  const right = new WebAssembly.Instance(b).exports;
  const input = new Uint8Array(left.memory.buffer,left.input_ptr(),1);
  const other = new Uint8Array(right.memory.buffer,right.input_ptr(),1);
  input[0] = other[0] ^ 255;
  assert.notEqual(input[0], other[0]);
  assert.equal(left.compile(-1),1);
  assert.equal(right.error_line_number(),0);
});

test('a failed load can be retried after HTTP, invalid Wasm and ABI errors', async t => {
  const responses = [new Response(null,{status:503}), wasm(Uint8Array.of(0)),
    wasm(Uint8Array.of(0,97,115,109,1,0,0,0)), wasm(binary)];
  const fetch = t.mock.method(globalThis,'fetch',async () => responses.shift());
  const load = compilerLoader('/compiler');
  await assert.rejects(load(), /HTTP 503/);
  await assert.rejects(load(), WebAssembly.CompileError);
  await assert.rejects(load(), /invalid compiler ABI/);
  assert(await load() instanceof WebAssembly.Module);
  assert.equal(fetch.mock.callCount(),4);
});

test('a stalled download is aborted and evicted', async t => {
  const fetch = t.mock.method(globalThis,'fetch',(_, {signal}) => new Promise((_,reject) =>
    signal.addEventListener('abort', () => reject(signal.reason), {once:true})));
  const load = compilerLoader('/compiler',{timeoutMs:10});
  await assert.rejects(load(),{name:'AbortError'});
  await assert.rejects(load(),{name:'AbortError'});
  assert.equal(fetch.mock.callCount(),2);
});
