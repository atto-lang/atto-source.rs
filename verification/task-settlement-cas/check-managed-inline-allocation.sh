#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
for opt in 0 2; do
  rustc --edition=2021 --crate-name task_gate --crate-type rlib -C opt-level="$opt" src/lib.rs -o "$tmp/libtask_gate.rlib"
  rustc --edition=2021 -C opt-level="$opt" --extern "task_gate=$tmp/libtask_gate.rlib" managed_inline_allocation.rs -o "$tmp/probe"
  "$tmp/probe"
done
