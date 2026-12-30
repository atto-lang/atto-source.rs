// Profile a trusted, import-free compiler artifact after ABI verification.
import {matchingNames} from './browser-symbols.mjs';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {createHash} from 'node:crypto';
import {brotliCompressSync, gzipSync, constants} from 'node:zlib';

const bytes = readFileSync(process.argv[2]);
const module = new WebAssembly.Module(bytes);
assert.deepEqual(WebAssembly.Module.imports(module), []);
const sections = {};
const functions = [];
let pos = 8;
function u32() {
  let value = 0;
  for (let shift = 0; shift <= 28 && pos < bytes.length; shift += 7) {
    const b = bytes[pos++];
    value += (b & 127) * 2 ** shift;
    if (!(b & 128)) return value;
  }
  throw new Error('invalid Wasm section length');
}
while (pos < bytes.length) {
  const start = pos;
  const id = bytes[pos++];
  const length = u32();
  const end = pos + length;
  const name = ['custom','type','import','function','table','memory','global','export',
    'start','element','code','data','dataCount','tag'][id] ?? String(id);
  sections[name] = (sections[name] ?? 0) + end - start;
  if (id === 10) {
    const count = u32();
    for (let index = 0; index < count; index++) {
      const bodyBytes = u32();
      functions.push({index, bodyBytes});
      pos += bodyBytes;
    }
    assert.equal(pos, end);
  }
  pos = end;
}
assert.equal(8 + Object.values(sections).reduce((a,b) => a+b, 0), bytes.length);
if (process.argv[3] || WebAssembly.Module.customSections(module, 'name').length) {
  const named = process.argv[3] ? readFileSync(process.argv[3]) : bytes;
  const names = matchingNames(bytes, named, functions.length);
  for (const fn of functions) fn.name = names.get(fn.index);
}
console.log(JSON.stringify({
  sha256: createHash('sha256').update(bytes).digest('hex'),
  rawBytes: bytes.length,
  gzip9Bytes: gzipSync(bytes, {level: 9}).length,
  brotli11Bytes: brotliCompressSync(bytes, {params: {[constants.BROTLI_PARAM_QUALITY]: 11}}).length,
  sectionBytes: sections,
  functionCount: functions.length,
  largestBodies: functions.sort((a,b) => b.bodyBytes - a.bodyBytes).slice(0, 10),
}));
