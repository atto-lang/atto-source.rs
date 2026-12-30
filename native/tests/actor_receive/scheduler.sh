#!/usr/bin/env bash
# Pass the trusted compiled Java runtime classpath (including dependencies).
set -euo pipefail
cd "$(dirname "$0")/../.."
: "${ORES_CLASSPATH:?set the absolute Java runtime classpath from atto-source.java PR 3980}"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cargo build --locked --bin oresc
compiler="${CARGO_TARGET_DIR:-target}/debug/oresc"
java -m jdk.compiler/com.sun.tools.javac.Main "$@" -cp "$ORES_CLASSPATH" -d "$work" tests/actor_receive/NativeReceiveProbe.java
sed 's/^define actor /define serial actor /' tests/fixtures/receive_multi.atto > "$work/serial.atto"
for mode in 0 1; do
    source=tests/fixtures/receive_multi.atto
    if [[ "$mode" == 1 ]]; then source="$work/serial.atto"; fi
    "$compiler" --actor-receive-v2 "$source" "$work/cranelift.o"
    "$compiler" --actor-receive-llvm-v2 "$source" "$work/component.ll"
    clang -O2 -c "$work/component.ll" -o "$work/llvm.o"
    for backend in cranelift llvm; do
        cc -shared -Wl,-z,defs -o "$work/$backend.so" "$work/$backend.o"
        echo "$backend"
        timeout 60 java --enable-preview --enable-native-access=ALL-UNNAMED \
            -cp "$work:$ORES_CLASSPATH" dev.oreslang.runtime.NativeReceiveProbe "$work/$backend.so" "$mode"
    done
done
