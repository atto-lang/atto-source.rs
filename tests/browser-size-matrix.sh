#!/usr/bin/env bash
# Non-release attribution: collect every variant result without masking failure.
set -euo pipefail
if (( $# != 2 )); then
  echo 'usage: browser-size-matrix.sh SIZE_DIRECTORY NATIVE_CLI' >&2
  exit 2
fi
size_dir=$1
export ATTO_RUST_NATIVE_CLI=$2
failed=0
for name in full probe compact combined full-oz probe-oz compact-oz combined-oz; do
  export ATTO_RUST_WASM_COMPILER="$size_dir/$name.wasm"
  export ATTO_COMPILER_WASM="$ATTO_RUST_WASM_COMPILER"
  if [[ ! -s "$ATTO_RUST_WASM_COMPILER" ]]; then
    printf 'BROWSER_SIZE_MATRIX variant=%s status=MISSING_ARTIFACT\n' "$name"
    failed=1
    continue
  fi
  if node --test tests/rust_browser_compiler_e2e.mjs tests/pointer_local_double_wasm.test.mjs tests/browser/checked-scalar-esm.test.mjs tests/browser_project_v1_wasm.test.mjs; then
    guest=0
  else
    guest=$?
  fi
  if node tests/browser-index-facts-v1.mjs "$ATTO_RUST_WASM_COMPILER" "$ATTO_RUST_NATIVE_CLI"; then
    index=0
  else
    index=$?
  fi
  printf 'BROWSER_SIZE_MATRIX variant=%s guest_exit=%s index_exit=%s\n' "$name" "$guest" "$index"
  if (( guest != 0 || index != 0 )); then failed=1; fi
done
exit "$failed"
