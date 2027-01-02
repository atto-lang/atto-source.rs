#!/usr/bin/env bash
set -euo pipefail
unset ATTO_WORKERS_MAX_CHILDREN
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cargo build --locked --bin oresc
compiler="${CARGO_TARGET_DIR:-target}/debug/oresc"
rustc --edition 2021 -D warnings --crate-type staticlib runtime/one_message.rs -o "$work/libone.a"
rustc --edition 2021 -D warnings tests/actor_receive/observe.rs -o "$work/observe"
ldflags=(-o "$work/run")
if [[ $(uname -s) == Linux ]]; then ldflags+=(-Wl,-z,text); fi
run() {
    "$compiler" --check "$1"
    "$compiler" "$1" "$work/guest.o"
    cc "${ldflags[@]}" "$work/guest.o" "$work/libone.a" -ldl -lpthread -lm
    timeout 10 "$work/observe" "$work/run" >"$work/output" 2>"$work/events"
    printf '%s' "$2" | cmp - "$work/output"
    if [[ ${4:-1} == 2 ]]; then
        printf 'ready %s\nready %s\nsent\nsent\noutput\ndone\ndone\n' "$3" "$3" | cmp - "$work/events"
    else
        printf 'ready %s\nsent\noutput\ndone\n' "$3" | cmp - "$work/events"
    fi
}
run tests/fixtures/siblings-lifecycle.atto 42 Concurrent 2
for mode in full-output full-trace blocking-output blocking-trace \
    writable-blocking-output writable-blocking-trace closed-output closed-trace unsupported; do
    timeout 10 "$work/observe" "$work/run" "$mode"
done
echo "PASS full and blocking socket refusal, trace loss and sibling retirement"
sed 's/define actor/define serial actor/;s/+ 7/+ 9/' tests/fixtures/siblings-lifecycle.atto > "$work/pair.atto"
run "$work/pair.atto" 46 Serial 2
base=tests/fixtures/ordinary-lifecycle.atto
run "$base" 42 Concurrent
run tests/fixtures/serial-lifecycle.atto 42 Serial
sed -e 's/A1/Echo/g;s/worker\([^s]\)/channel_a\1/g;s/reply/result_a/g;s/mail/msg/g' \
    -e 's/send(41)/send(3)/;s/+ 1/- 10/' "$base" >"$work/renamed.atto"
run "$work/renamed.atto" -7 Concurrent
sed 's/send(41)/send(0)/;s/ + 1//' "$base" >"$work/zero.atto"
run "$work/zero.atto" 0 Concurrent
if [[ -c /dev/full ]]; then
    timeout 10 "$work/observe" "$work/run" inherit-output >/dev/full
fi
for mutation in 's/ under workers//' 's/under workers/under unknown/' 's/under workers/under workers under workers/' \
    's/under workers/with { supervisor = workers; supervisor = workers; }/' 's/ActorMail<int>/ActorMail<bool>/' 's/mail.value/missing.value/' \
    's/spawn A1/spawn Other/' 's/worker.send/other.send/' 's/get_ready/get_done/' \
    's/self.end();//' 's/await worker.get_done();//' 's/val reply/val worker/' \
    's/send(41)/send(9223372036854775807)/' 's/send(41)/send(9223372036854775808)/' \
    's/worker.send(41);/worker.send(41); worker.send(42);/' 's/reply.value/worker.value/' \
    's/worker.outputs/unknown.outputs/' 's/worker/self/g' '$s/$/ garbage/'; do
    sed "$mutation" "$base" >"$work/invalid.atto"
    ! cmp -s "$base" "$work/invalid.atto"
    for mode in check object; do
        args=(--check "$work/invalid.atto")
        if [[ $mode == object ]]; then args=("$work/invalid.atto" "$work/invalid.o"); fi
        status=0
        "$compiler" "${args[@]}" 2>"$work/error" || status=$?
        test "$status" = 1
        grep -q E_ACTOR_APP "$work/error"
        test ! -e "$work/invalid.o"
    done
done
sed 's/ with { supervisor = workers; }//' tests/fixtures/serial-lifecycle.atto > "$work/bare.atto"
if "$compiler" "$work/bare.atto" "$work/invalid.o" 2>"$work/error"; then exit 1; fi
grep -q E_ACTOR_APP "$work/error"
test ! -e "$work/invalid.o"
for flag in --freestanding --hard-rt --strict-aot --release --checked-i64; do
    status=0
    "$compiler" "$flag" "$base" "$work/invalid.o" 2>"$work/error" || status=$?
    test "$status" = 1
    test ! -e "$work/invalid.o"
done
echo "PASS one-message actor lifecycle, output failure, binding and profile negatives"
# Capacity boundary and checked overflow on the last sibling.
chain() {
    local size=$1 initial=$2
    sed '/val worker =/,$d' "$base"
    for ((i=1;i<=size;i++)); do
        echo "val w$i = spawn A1() under workers; await w$i.get_ready();"
    done
    for ((i=1;i<=size;i++)); do
        echo "w$i.send($initial); val r$i = (await w$i.outputs.next()).value.unwrap();"
        initial="r$i.value"
    done
    echo "stdio.stdout.write(r$size.value);"
    for ((i=1;i<=size;i++)); do echo "await w$i.get_done();"; done
    echo 'return; }'
}
chain 8 9223372036854775799 >"$work/eight.atto"
ORESC=$(realpath "$compiler") timeout 30 runtime/run.sh "$work/eight.atto" > "$work/out" 2> "$work/events"
printf '9223372036854775807' | cmp - "$work/out"
for event in ready sent done; do test "$(grep -c "^$event" "$work/events")" = 8; done
for spec in '8 9223372036854775800' '9 0'; do
    read -r size input <<<"$spec"
    chain "$size" "$input" > "$work/bad.atto"
    status=0
    "$compiler" "$work/bad.atto" "$work/invalid.o" 2>"$work/error" || status=$?
    test "$status" = 1
    grep -q E_ACTOR_APP "$work/error"
    test ! -e "$work/invalid.o"
done
echo 'PASS bounded supervised siblings and late overflow'

# Reuse each compiled object across budgets. Denial must precede readiness.
for source in tests/fixtures/siblings-lifecycle.atto "$work/pair.atto" "$work/eight.atto"; do
    "$compiler" "$source" "$work/limited.o"
    cc "${ldflags[@]}" "$work/limited.o" "$work/libone.a" -ldl -lpthread -lm
    limit=2
    if [[ $source == "$work/eight.atto" ]]; then limit=8; fi
    for cap in "$((limit-1))" 0 9 bad ''; do
        status=0
        ATTO_WORKERS_MAX_CHILDREN="$cap" timeout 10 "$work/observe" "$work/run" >"$work/out" 2>"$work/events" || status=$?
        test "$status" = 1
        test ! -s "$work/out"
        expected=E_SPAWN_POLICY
        if [[ $cap == "$((limit-1))" ]]; then expected=E_SPAWN_QUOTA; fi
        printf '%s\n' "$expected" | cmp - "$work/events"
    done
    for cap in "$((limit-1))" bad; do
        for mode in full-trace blocking-trace writable-blocking-trace closed-trace; do
            ATTO_WORKERS_MAX_CHILDREN="$cap" timeout 10 "$work/observe" "$work/run" "deny-$mode"
        done
    done
    ATTO_WORKERS_MAX_CHILDREN="$limit" timeout 10 "$work/observe" "$work/run" >"$work/out" 2>"$work/events"
    test "$(grep -c '^done$' "$work/events")" = "$limit"
done
echo 'PASS compiled quota boundaries, malformed host policy and stalled diagnostics'

# The checked counter retains one reservation while reusing the frame slot.
counter=tests/fixtures/counter-lifecycle.atto
run_counter() {
    "$compiler" --check "$1"
    "$compiler" "$1" "$work/counter.o"
    cc "${ldflags[@]}" "$work/counter.o" "$work/libone.a" -ldl -lpthread -lm
    ATTO_WORKERS_MAX_CHILDREN=1 timeout 10 "$work/observe" "$work/run" >"$work/out" 2>"$work/events"
    printf '%s' "$2" | cmp - "$work/out"
    {
        echo 'ready Serial'
        for ((i=0;i<$3;i++)); do echo sent; echo output; done
        echo done
    } | cmp - "$work/events"
}
run_counter "$counter" 742 2
for mode in full-output full-trace blocking-output blocking-trace \
    writable-blocking-output writable-blocking-trace closed-output closed-trace; do
    timeout 10 "$work/observe" "$work/run" "counter-$mode"
done
counter_source() {
    sed '/worker.send(4)/,$d;s/under workers/with { supervisor = workers; }/' "$counter"
    for ((i=1;i<=$1;i++)); do
        echo "worker.send(1); val r$i = (await worker.outputs.next()).value.unwrap(); stdio.stdout.write(r$i.value);"
    done
    echo 'stop! worker; await worker.get_done(); return; }'
}
counter_source 64 >"$work/64.atto"
run_counter "$work/64.atto" "$(seq 4 67 | tr -d '\n')" 64
counter_source 65 >"$work/65.atto"
status=0
"$compiler" "$work/65.atto" "$work/no.o" 2>"$work/error" || status=$?
test "$status" = 1
grep -q E_TURN_LIMIT "$work/error"
test ! -e "$work/no.o"
echo 'PASS serial counter, stalled and closed sockets, 64 turns and 65-turn rejection'

sed 's/val worker /val stop /;s/worker[.]/stop./g;s/stop! worker/stop! stop/' "$counter" >"$work/named.atto"
run_counter "$work/named.atto" 742 2
for bad in 'stop worker' 'stop!worker' 'stop ! worker'; do
    sed "s/stop! worker/$bad/" "$counter" >"$work/bad-stop.atto"
    status=0
    "$compiler" "$work/bad-stop.atto" "$work/bad-stop.o" 2>"$work/error" || status=$?
    test "$status" = 1
    test ! -e "$work/bad-stop.o"
    grep -q E_ACTOR_APP "$work/error"
done
