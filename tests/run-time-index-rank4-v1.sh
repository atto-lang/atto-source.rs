#!/usr/bin/env bash
set -euo pipefail
test "$(git hash-object --no-filters tests/fixtures/time-index-rank4-v1/kernels.atto)" = "ac647b29a84f60d2214ee0a51124b74013bb5f96"
test "$(git hash-object --no-filters tests/fixtures/time-index-rank4-v1/main-suffix.atto)" = "771d38c64ac3d959065bcb5b353d516371c51940"
work="$(mktemp -d)"
trap 'rm -rf -- "$work"' EXIT
cat tests/fixtures/time-index-rank4-v1/kernels.atto tests/fixtures/time-index-rank4-v1/main-suffix.atto > "$work/guest.atto"
cargo build --locked --bin attoc
# Qualify the typed transfer independently before the unchanged rank fixture.
cat > "$work/scalar-arrow.atto" <<'ATTO'
pub fnc main() -> int {
  let mut int x = 40;
  const int y = 1;
  set x <- x + y;
  set x <- x + 1;
  return x;
}
ATTO
target/debug/attoc "$work/scalar-arrow.atto" -o "$work/scalar-arrow.wasm"
node --input-type=module - "$work/scalar-arrow.wasm" <<'JS'
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
const m=await WebAssembly.compile(readFileSync(process.argv[2]));
const imports=Object.create(null);
for(const i of WebAssembly.Module.imports(m)){
  assert.equal(i.kind,'function');
  (imports[i.module]??=Object.create(null))[i.name]=()=>{throw Error('unexpected host call');};
}
const instance=await WebAssembly.instantiate(m,imports);
assert.equal(instance.exports.main(),42n);
JS
reject_arrow() {
  local code="$1" body="$2"
  printf 'pub fnc main() -> int { %s }\n' "$body" > "$work/negative.atto"
  rm -f "$work/negative.wasm"
  if target/debug/attoc "$work/negative.atto" -o "$work/negative.wasm" >"$work/negative.log" 2>&1; then
    echo "unexpected arrow admission: $body" >&2; exit 1
  fi
  cat "$work/negative.log"
  grep -F "$code" "$work/negative.log"
  test ! -s "$work/negative.wasm"
}
reject_arrow E_IMMUTABLE 'const int x = 1; set x <- x + 1; return x;'
reject_arrow E_OWNERSHIP 'let mut int x = 1; set x <- "bad"; return x;'
reject_arrow E_TYPE 'let mut int x = 1; set x <- true; return x;'
reject_arrow E_UNBOUND 'let mut int x = 1; set x <- missing; return x;'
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
console.log('ATTO_TIME_INDEX_GUEST_PASS cases=66 backend=rs-wasm');
JS
