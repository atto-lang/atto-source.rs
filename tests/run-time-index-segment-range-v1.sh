#!/usr/bin/env bash
set -euo pipefail
test "$(git hash-object --no-filters tests/fixtures/time-index-segment-range-v1/kernels.atto)" = "bc335807a9f8101c10a7f1f283eac12c0dbfc52a"
test "$(git hash-object --no-filters tests/fixtures/time-index-segment-range-v1/main-suffix.atto)" = "935dda4ea7ecc601a834d95d1e1ba45222416a28"
work="$(mktemp -d)"
trap 'rm -rf -- "$work"' EXIT
cat tests/fixtures/time-index-segment-range-v1/kernels.atto tests/fixtures/time-index-segment-range-v1/main-suffix.atto > "$work/guest.atto"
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
console.log('ATTO_SEGMENT_RANGE_GUEST_PASS cases=60 backend=rs-wasm');
JS
