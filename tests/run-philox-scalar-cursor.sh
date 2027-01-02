#!/usr/bin/env bash
set -euo pipefail
test "$(git hash-object tests/fixtures/philox-cursor-normal.atto)" = 99365a82ad13e3887480d13b82c7241cc83ecdeb
test "$(git hash-object tests/fixtures/philox-cursor-carry.atto)" = 623d6148bd54c2d8e0169faa3da259be08b41135
test "$(git hash-object tests/fixtures/philox-cursor-terminal.atto)" = 8ff098f80af2e6bfa0356db49e8824c60e3cc786
work="$(mktemp -d "${RUNNER_TEMP:-/tmp}/philox-cursor.XXXXXXXX")"
trap 'rm -rf -- "$work"' EXIT
cargo build --locked --bin attoc
for scenario in normal carry terminal; do
  target/debug/attoc "tests/fixtures/philox-cursor-$scenario.atto" > "$work/$scenario.wasm"
  timeout 30s node tests/run-rng-literal-divisor.mjs "$work/$scenario.wasm"
  echo "PHILOX_SCALAR_CURSOR_PASS scenario=$scenario"
done
git diff --exit-code HEAD --
echo PHILOX_SCALAR_CURSOR_ALL_PASS words=23 sequences=3
