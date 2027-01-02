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
ldflags=(-o "$tmp/guest")
if [[ $(uname -s) == Linux ]]; then ldflags+=(-Wl,-z,text); fi
cc "${ldflags[@]}" "$tmp/guest.o" "$tmp/libone.a" -ldl -lpthread -lm
rustc --edition 2021 -D warnings tests/actor_receive/observe.rs -o "$tmp/observe"
"$tmp/observe" "$tmp/guest"
