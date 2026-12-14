#!/usr/bin/env bash
set -euo pipefail
test "$(git hash-object tests/fixtures/philox-cursor-normal.atto)" = a194e722b14e6b7d738122571588a362b71823c4
test "$(git hash-object tests/fixtures/philox-cursor-carry.atto)" = bc3142fa5989e7ca29c817a82257bf95979f3a79
test "$(git hash-object tests/fixtures/philox-cursor-terminal.atto)" = 3cedcf82b02fd83858e8a5f4acc4521b997133a4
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
