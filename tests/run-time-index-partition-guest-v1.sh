#!/usr/bin/env bash
set -euo pipefail
test "$(git hash-object --no-filters tests/fixtures/time-index-partition-guest-v1/kernels.atto)" = "415451eaf15409a43d06e7150385ae6737ce6477"
test "$(git hash-object --no-filters tests/fixtures/time-index-partition-guest-v1/main-suffix.atto)" = "f773220ffc17dadf50eaffee23b32efb51a82471"
work="$(mktemp -d)"
trap 'rm -rf -- "$work"' EXIT
cat tests/fixtures/time-index-partition-guest-v1/kernels.atto tests/fixtures/time-index-partition-guest-v1/main-suffix.atto > "$work/guest.atto"
cargo build --locked --bin attoc
target/debug/attoc "$work/guest.atto" -o "$work/guest.wasm"
test -s "$work/guest.wasm"
node --input-type=module - "$work/guest.wasm" <<'JS'
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
const bytes=readFileSync(process.argv[2]);
assert.deepEqual([...bytes.subarray(0,8)],[0,97,115,109,1,0,0,0]);
const noHost=()=>{throw Error('unexpected host call');};
const mod=await WebAssembly.compile(bytes);
const imports=Object.create(null);
for(const i of WebAssembly.Module.imports(mod)){
  assert.equal(i.kind,'function');
  (imports[i.module]??=Object.create(null))[i.name]=noHost;
}
const instance=await WebAssembly.instantiate(mod,imports);
assert.equal(instance.exports.main(),100n);
if(instance.exports.panic_code)assert.equal(instance.exports.panic_code.value,0);
console.log('ATTO_TIME_INDEX_GUEST_PASS cases=45 backend=rs-wasm');
JS
