#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
rustc --edition=2021 -D warnings verification/ordered_compile.rs -o "$out/compiler"
"$out/compiler" > "$out/guest.rs"
ORDERED_GUEST="$out/guest.rs" rustc --edition=2021 -D warnings -O verification/ordered_host.rs -o "$out/host"
"$out/host"
