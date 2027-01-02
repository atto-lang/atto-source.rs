#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
cargo run --locked --quiet --example ordered_compile > "$out/guest.rs"
ORDERED_GUEST="$out/guest.rs" rustc --edition=2021 -D warnings -O verification/ordered_host.rs -o "$out/host"
"$out/host"
