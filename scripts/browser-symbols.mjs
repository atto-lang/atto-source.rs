// Accept names only from a matching diagnostic build. Never ship that build.
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';

function reader(bytes) {
  let pos = 0;
  function take(size) {
    assert(size <= bytes.length - pos, 'truncated Wasm section');
    const start = pos;
    pos += size;
    return bytes.subarray(start, pos);
  }
  function u32() {
    let n = 0;
    for (let shift = 0; shift <= 28; shift += 7) {
      const byte = take(1)[0];
      n += (byte & 127) * 2 ** shift;
      if (byte < 128 && n <= 0xffffffff) return n;
    }
    throw new Error('invalid unsigned LEB128 length');
  }
  return {take, u32, done: () => pos === bytes.length};
}

export function coreDigest(bytes) {
  const r = reader(bytes);
  const digest = createHash('sha256').update(r.take(8));
  while (!r.done()) {
    const id = r.take(1);
    const payload = r.take(r.u32());
    if (id[0] === 0) continue;
    const size = Buffer.alloc(4);
    size.writeUInt32LE(payload.length);
    digest.update(id).update(size).update(payload);
  }
  return digest.digest('hex');
}

export function matchingNames(release, named, count) {
  const module = new WebAssembly.Module(named);
  assert.equal(coreDigest(release), coreDigest(named), 'compiler sections differ');
  const sections = WebAssembly.Module.customSections(module, 'name');
  assert.equal(sections.length, 1, 'expected one Wasm name section');
  const r = reader(Buffer.from(sections[0]));
  const names = new Map();
  const utf8 = new TextDecoder('utf-8', {fatal: true});
  while (!r.done()) {
    const id = r.take(1)[0];
    const data = reader(r.take(r.u32()));
    if (id !== 1) continue;
    const n = data.u32();
    for (let i = 0; i < n; i++) {
      const index = data.u32();
      assert(index < count && !names.has(index), 'invalid function index');
      names.set(index, utf8.decode(data.take(data.u32())));
    }
    assert(data.done(), 'trailing bytes in function names');
  }
  assert(names.size > 0, 'no function names');
  return names;
}
