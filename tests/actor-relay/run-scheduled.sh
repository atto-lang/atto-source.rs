#!/usr/bin/env bash
# Linux, JDK 21 preview, Rust 1.85.1. From the Rust repository root:
# bash tests/actor-relay/run-scheduled.sh /absolute/path/to/atto-source.java
# Alternatively set ORES_RUNTIME_CP to trusted prebuilt runtime classes.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/classes"
rustc --edition=2021 -O --test "$here/scheduled.rs" -o "$work/tests"
"$work/tests" --include-ignored
rustc --edition=2021 -O --crate-type cdylib "$here/scheduled.rs" -o "$work/librelay.so"
compile=(java -m jdk.compiler/com.sun.tools.javac.Main --enable-preview -source 21 -d "$work/classes")
cp="$work/classes"
if [[ -n ${ORES_RUNTIME_CP:-} ]]; then
    cp="$cp:$ORES_RUNTIME_CP"
else
    root=${1:?pass a trusted atto-source.java checkout}
    rev=532e8a503ba3778078c792eaf290e0c963ea1b7e
    echo "Testing scheduler sources at $rev with ActorRuntime stand-ins"
    cat > "$work/ActorRuntime.java" <<'JAVA'
package dev.oreslang.runtime;
class ActorRuntime {
    static boolean inActorExecution() { return false; }
    static boolean inActorGroupMailmanExecution() { return false; }
    static class UntrustedActorQuotaExceededException extends RuntimeException {}
}
JAVA
    for name in runtime/{ActorReceiveAdmission,ActorTurnWatchdog,AsyncStdioLogs,Awaitable,ConcurrencyTestProbe,ExecutionContext,LocalityCarrierPool,LogicalStackOverflowException,LogicalStackQuota,MonotonicTimerDriver,OresFuture,OresScheduler,OresTimerWheel,OresTimers,PhaseLockedIntervalSchedule,ReceiveFrames,TaskCancellation,TaskCancellationBatch,TaskCancellationDispatch,TaskHandle,TaskOwnedLeases,TaskScope,TraceContext,UntrappableTaskFailure} interop/MixedInteropBridge; do
        git -C "$root" show "$rev:src/main/java/dev/oreslang/$name.java" > "$work/${name##*/}.java"
    done
    "${compile[@]}" "$work"/*.java
fi
"${compile[@]}" -cp "$cp" "$here/ScheduledRelay.java"
for mode in true false; do
    for size in 3 4097 104857600; do
        timeout 45 java --enable-preview --enable-native-access=ALL-UNNAMED -cp "$cp" \
            dev.oreslang.runtime.ScheduledRelay "$work/librelay.so" "$size" "$mode"
    done
done

# Set ATTOC to a compiler built from this branch for the compiled guest checks.
if [[ -n ${ATTOC:-} ]]; then
    "$ATTOC" "$here/../fixtures/actor-mail/relay.atto" -o "$work/relay.wasm"
    rustc --edition=2021 -O "$here/host.rs" -o "$work/host"
    "${compile[@]}" -cp "$cp" "$here/WasmRelay.java"
    for mode in true false; do
        for stop in -1 0 1 2; do
            timeout 60 java --enable-preview -cp "$cp" dev.oreslang.runtime.WasmRelay \
                "$work/host" "$here/guest.mjs" "$work/relay.wasm" "$mode" "$stop"
        done
    done
else
    echo "SKIP compiled Wasm relay (ATTOC unset)" >&2
fi
