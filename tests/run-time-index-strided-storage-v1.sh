#!/usr/bin/env bash
set -euo pipefail
test "$(git hash-object --no-filters tests/fixtures/time-index-strided-storage-v1/kernels.atto)" = "897392d6e2d98c78edea6d42a770c8436478c5da"
test "$(git hash-object --no-filters tests/fixtures/time-index-strided-storage-v1/main-suffix.atto)" = "08a5dc18387cd5a19ad8df1add6842c02c832846"
work="$(mktemp -d)"
trap 'rm -rf -- "$work"' EXIT
cat tests/fixtures/time-index-strided-storage-v1/kernels.atto tests/fixtures/time-index-strided-storage-v1/main-suffix.atto > "$work/guest.atto"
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
console.log('ATTO_STRIDED_STORAGE_GUEST_PASS cases=44 backend=rs-wasm');
JS
