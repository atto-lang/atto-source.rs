#!/usr/bin/env bash
# Bound the number of linked test executables per Cargo invocation and keep
# testing after a failing batch. Run in a clean CI checkout with Rust 1.85.1.
set -euo pipefail
cd "$(dirname "$0")/.."
export RUSTUP_TOOLCHAIN=1.85.1 CARGO_INCREMENTAL=0
node scripts/verify-browser-cargo-tests.mjs
export LC_ALL=C
files=(tests/*.rs)
failed=0
for ((i=0; i<${#files[@]}; i+=25)); do
  args=()
  for file in "${files[@]:i:25}"; do
    name=${file##*/}
    args+=(--test "${name%.rs}")
  done
  echo "Testing batch $((i/25+1)) of $(((${#files[@]}+24)/25))"
  if ! cargo test --locked --offline --no-fail-fast "${args[@]}"; then
    failed=$((failed+1))
  fi
done
echo "Failed batches: $failed"
exit "$failed"
