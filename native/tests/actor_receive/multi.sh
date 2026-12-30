#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cargo build --locked --bin oresc
compiler="${CARGO_TARGET_DIR:-target}/debug/oresc"
sed 's/^define actor /define serial actor /' tests/fixtures/receive_multi.atto > "$work/serial.atto"
run_pair() {
    local input=$1
    "$compiler" --actor-receive-v2 "$input" "$work/cranelift.o"
    "$compiler" --actor-receive-llvm-v2 "$input" "$work/component.ll"
    clang -O2 -c "$work/component.ll" -o "$work/llvm.o"
    for backend in cranelift llvm; do
        rustc --edition=2021 -D warnings -O tests/actor_receive/multi.rs \
          -C "link-arg=$work/$backend.o" -o "$work/$backend"
        timeout 60 "$work/$backend" "$2" "$3" "$4" | tee "$work/$backend.log"
    done
    cmp "$work/cranelift.log" "$work/llvm.log"
}
run_pair tests/fixtures/receive_multi.atto Concurrent 3000000,1000000,3000000 7
run_pair "$work/serial.atto" Serial 3000000,1000000,3000000 7
run_pair tests/fixtures/receive_serial.atto Serial 2000000 -3
