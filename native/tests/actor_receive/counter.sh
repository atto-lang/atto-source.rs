#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cargo build --locked --bin oresc
compiler="${CARGO_TARGET_DIR:-target}/debug/oresc"
sed 's/^define actor /define serial actor /' tests/fixtures/receive_counter.atto > "$work/serial.atto"
for mode in 0 1; do
    source=tests/fixtures/receive_counter.atto
    if [[ "$mode" == 1 ]]; then source="$work/serial.atto"; fi
    "$compiler" --actor-counter-v3 "$source" "$work/cranelift.o"
    "$compiler" --actor-counter-llvm-v3 "$source" "$work/component.ll"
    clang -O2 -c "$work/component.ll" -o "$work/llvm.o"
    for backend in cranelift llvm; do
        rustc --edition=2021 -D warnings -O tests/actor_receive/counter.rs \
          -C "link-arg=$work/$backend.o" -o "$work/$backend"
        timeout 60 "$work/$backend" "$mode" | tee "$work/$backend.log"
    done
    cmp "$work/cranelift.log" "$work/llvm.log"
    for producer in cranelift llvm; do
        consumer=llvm
        if [[ "$producer" == llvm ]]; then consumer=cranelift; fi
        dir="$work/$mode-$producer"
        mkdir "$dir"
        timeout 10 "$work/$producer" "$mode" seed "$dir"
        cp "$dir/live" "$dir/original"
        rc=0
        timeout 10 "$work/$producer" "$mode" interrupt "$dir" || rc=$?
        test "$rc" = 86
        cmp "$dir/live" "$dir/original"
        printf '%b' "\\x0$((1-mode))" | dd of="$dir/live" bs=1 seek=8 conv=notrunc status=none
        timeout 10 "$work/$consumer" "$mode" reject "$dir"
        cp "$dir/original" "$dir/live"
        test -s "$dir/pending"
        truncate -s 16 "$dir/live"
        timeout 10 "$work/$consumer" "$mode" reject "$dir"
        cp "$dir/original" "$dir/live"
        timeout 10 "$work/$consumer" "$mode" restore "$dir"
        timeout 10 "$work/$producer" "$mode" verify "$dir"
        timeout 10 "$work/$consumer" "$mode" reject "$dir"
    done
    cmp "$work/$mode-cranelift/live" "$work/$mode-llvm/live"
done
