#!/usr/bin/env bash
set -euo pipefail
test "$(git hash-object --no-filters tests/fixtures/time-index-tree-coordinates-v1/kernels.atto)" = "fd24ef5ea81229ce67bf9f57fea17d5910719c6d"
test "$(git hash-object --no-filters tests/fixtures/time-index-tree-coordinates-v1/main-suffix.atto)" = "eef7a99e12880b5b882ec51e1fbdbd41928cf859"
work="$(mktemp -d)"
trap 'rm -rf -- "$work"' EXIT
cat tests/fixtures/time-index-tree-coordinates-v1/kernels.atto tests/fixtures/time-index-tree-coordinates-v1/main-suffix.atto > "$work/guest.atto"
cargo build --locked --bin attoc
# Require two independently compiled faults to reach their first failing case.
sed 's/return Some(node + node + 1);/return Some(node + node + 0);/' "$work/guest.atto" > "$work/45.atto"
sed 's/if node <= 0 || node >= leaf_base/if node < 0 || node >= leaf_base/' "$work/guest.atto" > "$work/50.atto"
cmp -s "$work/guest.atto" "$work/45.atto" && exit 1
cmp -s "$work/guest.atto" "$work/50.atto" && exit 1
cp "$work/guest.atto" "$work/100.atto"
for expected in 100 45 50; do
target/debug/attoc "$work/$expected.atto" -o "$work/$expected.wasm"
node --input-type=module - "$work/$expected.wasm" "$expected" <<'JS'
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
const bytes=readFileSync(process.argv[2]);
assert.deepEqual([...bytes.subarray(0,8)],[0,97,115,109,1,0,0,0]);
const mod=await WebAssembly.compile(bytes),imports=Object.create(null);
for(const i of WebAssembly.Module.imports(mod)){
 assert.equal(i.kind,'function');(imports[i.module]??=Object.create(null))[i.name]=()=>{throw Error('unexpected host call')};
}
const instance=await WebAssembly.instantiate(mod,imports);
assert.equal(instance.exports.main(),BigInt(process.argv[3]));
if(instance.exports.panic_code)assert.equal(instance.exports.panic_code.value,0);
JS
done
echo 'ATTO_TREE_COORDINATE_GUEST_PASS cases=50 backend=rs-wasm controls=2'
