#!/usr/bin/env bash
# Optional experiment. Never replace the release compiler or change the size gate.
set -euo pipefail
cd "$(dirname "$0")/.."
opt="${WASM_OPT:-wasm-opt}"
[[ "$("$opt" --version)" =~ ^wasm-opt\ version\ 123($|[[:space:]]) ]] || {
  echo "Expected Binaryen wasm-opt 123" >&2
  exit 1
}
base="${ATTO_RUST_WASM_COMPILER:-$PWD/target/wasm32-unknown-unknown/release/atto_compiler.wasm}"
export ATTO_RUST_NATIVE_CLI="${ATTO_RUST_NATIVE_CLI:-$PWD/target/release/attoc}"
test -x "$ATTO_RUST_NATIVE_CLI"
node scripts/verify-browser-release.mjs "$base"
mkdir -p target
dir=$(mktemp -d "$PWD/target/browser-comparison.XXXXXXXX")
export ATTO_RUST_WASM_COMPILER="$dir/candidate.wasm"
echo "Candidate: $ATTO_RUST_WASM_COMPILER"
"$opt" "$base" --enable-mutable-globals --enable-sign-ext --enable-reference-types \
  --enable-multivalue --enable-nontrapping-float-to-int --enable-bulk-memory \
  --duplicate-function-elimination --merge-similar-functions --code-folding --vacuum \
  -o "$ATTO_RUST_WASM_COMPILER"
node scripts/verify-browser-release.mjs "$ATTO_RUST_WASM_COMPILER"
node --input-type=module - "$base" "$ATTO_RUST_WASM_COMPILER" <<'JS'
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
const exportsOf = path => WebAssembly.Module.exports(new WebAssembly.Module(readFileSync(path)))
  .sort((a,b) => a.name.localeCompare(b.name));
assert.deepEqual(exportsOf(process.argv[2]), exportsOf(process.argv[3]));
JS
node --test tests/rust_browser_compiler_e2e.mjs tests/browser_project_v1_wasm.test.mjs
ATTOC="$ATTO_RUST_NATIVE_CLI" node tests/testing-scalar-browser-compiler.mjs
node tests/explicit-scalar-set-guest.mjs
node --test tests/browser-compiler-loader.test.mjs
node tests/browser-e2e.mjs
node scripts/profile-browser-compiler.mjs "$base" | tee "$dir/base.json"
node scripts/profile-browser-compiler.mjs "$ATTO_RUST_WASM_COMPILER" | tee "$dir/candidate.json"
