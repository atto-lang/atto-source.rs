#!/usr/bin/env bash
# Adapter for atto-platform-conformance fixtures/supervised-actor-v1/check.sh
set -euo pipefail
test "$#" -eq 1
input=$(realpath "$1")
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
"${ORESC:?set ORESC to the absolute oresc path}" "$input" "$tmp/guest.o"
rustc --edition 2021 -D warnings --crate-type staticlib runtime/one_message.rs -o "$tmp/libone.a"
cc -Wl,-z,text "$tmp/guest.o" "$tmp/libone.a" -ldl -lpthread -lm -o "$tmp/guest"
ATTO_TRACE_ONE=1 "$tmp/guest"
