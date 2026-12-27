#!/usr/bin/env bash
set -euo pipefail
test "$(git hash-object --no-filters tests/fixtures/time-index-aligned-layout-v1/kernels.atto)" = "7fbb2f1728102ffacfdd5c3dcfd354bf4f1e0226"
test "$(git hash-object --no-filters tests/fixtures/time-index-aligned-layout-v1/main-suffix.atto)" = "6bc33d5985b3438ec23cb2df837ea53c75d8f1bc"
work="$(mktemp -d)"
trap 'rm -rf -- "$work"' EXIT
cat tests/fixtures/time-index-aligned-layout-v1/kernels.atto tests/fixtures/time-index-aligned-layout-v1/main-suffix.atto > "$work/guest.atto"
cargo build --locked --bin attoc
target/debug/attoc "$work/guest.atto" -o "$work/guest.wasm"
node --input-type=module - "$work/guest.wasm" <<'JS'
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
const bytes=readFileSync(process.argv[2]);
assert.deepEqual([...bytes.subarray(0,8)],[0,97,115,109,1,0,0,0]);
const mod=await WebAssembly.compile(bytes),imports=Object.create(null);
for(const i of WebAssembly.Module.imports(mod)){
 assert.equal(i.kind,'function');(imports[i.module]??=Object.create(null))[i.name]=()=>{throw Error('unexpected host call')};
}
const instance=await WebAssembly.instantiate(mod,imports);
assert.equal(instance.exports.main(),100n);
if(instance.exports.panic_code)assert.equal(instance.exports.panic_code.value,0);
console.log('ATTO_ALIGNED_LAYOUT_GUEST_PASS cases=46 backend=rs-wasm');
JS
