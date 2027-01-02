#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cargo build --locked --bin oresc
compiler="${CARGO_TARGET_DIR:-target}/debug/oresc"
fixture=tests/fixtures/checkpoint_counter.atto
rustc --edition=2021 --crate-name codec --crate-type lib qualification/checkpoint_codec.rs -o "$work/libcodec.rlib"
for mutation in 's/suspends //' 's/checkpoint!/migrate!/' 's/self;/other;/' 's/return s.count;/checkpoint! self; return s.count;/' 's/critical-write/critical-read/' 's/checkpoint! self;//' 's/mail.value/mail.value + 1/' 's/return;/return; unexpected;/' ; do
    sed "$mutation" "$fixture" > "$work/bad.atto"
    for flag in --checkpoint-v1 --checkpoint-llvm-v1; do
        if "$compiler" "$flag" "$work/bad.atto" "$work/bad.o" 2>"$work/err"; then exit 1; fi
        grep -q E_CHECKPOINT "$work/err"
        test ! -e "$work/bad.o"
    done
done
reject() {
    if timeout 15 "$@" > "$work/rejected" 2>"$work/error"; then exit 1; else test "$?" = 1; fi
    test ! -s "$work/rejected"
    grep -q 'InvalidData\|unconfirmed checkpoint' "$work/error"
}
for sign in plus minus; do
    input="$work/$sign.atto"
    if [[ $sign = plus ]]; then cp "$fixture" "$input"; else sed 's/+ mail.value/- mail.value/' "$fixture" > "$input"; fi
    "$compiler" --checkpoint-v1 "$input" "$work/cranelift.o"
    "$compiler" --checkpoint-llvm-v1 "$input" "$work/actor.ll"
    clang -O2 -c "$work/actor.ll" -o "$work/llvm.o"
    for backend in cranelift llvm; do
        bin="$work/$sign-$backend"
        rustc --edition=2021 -D warnings tests/actor_receive/checkpoint.rs --extern codec="$work/libcodec.rlib" -C "link-arg=$work/$backend.o" -o "$bin"
        dir=$bin.data
        mkdir "$dir"
        timeout 15 "$bin" "$dir" nio
        timeout 15 "$bin" "$dir" seed > "$bin.log" && exit 1 || test "$?" = 73
        test ! -s "$bin.log"
        reject "$bin" "$dir" seed
        timeout 15 "$bin" "$dir" resume >> "$bin.log"
        timeout 15 "$bin" "$dir" verify >> "$bin.log"
        cat "$bin.log"
        mkdir "$dir/bad"
        cp "$dir/11-1-1.snapshot" "$dir/bad/11-2-2.snapshot"
        reject "$bin" "$dir/bad" verify
        printf x > "$dir/bad/11-1-1.snapshot"
        reject "$bin" "$dir/bad" resume
    done
    cmp "$work/$sign-cranelift.log" "$work/$sign-llvm.log"
    "$work/$sign-llvm" "$work/$sign-cranelift.data" verify
    "$work/$sign-cranelift" "$work/$sign-llvm.data" verify
done
reject "$work/minus-llvm" "$work/plus-cranelift.data" resume

# Commit one turn per process and alternate code generators on every restart.
a="$work/plus-cranelift"
b="$work/plus-llvm"
root="$work/inbox"
mkdir "$root"
batch() { timeout 15 "$1" "$root" batch "${@:2}"; }
check() {
    local expected=$1
    shift
    local actual
    actual=$(batch "$@")
    test "$actual" = "$expected"
}
reject "$a" "$root" batch 0 turn 2:7
reject "$a" "$root" batch 0 turn 1:7 2:3 2:4
reject "$a" "$root" batch 0 turn 1:7 2:3 3:5 4:1 5:2 6:3 7:4 8:5 9:6
batch "$a" 0 crash 1:7 2:3 2:3 3:5 4:1 5:2 6:3 7:4 8:5 > "$work/lost" && exit 1 || test "$?" = 73
test ! -s "$work/lost"
check 'cached 7' "$b" 1 retry 1 7
check 'pending' "$b" 1 retry 2 3
reject "$a" "$root" batch 1 retry 1 99
reject "$b" "$root" batch 1 turn 2:99
reject "$b" "$root" batch 1 turn 10:1
reject "$work/minus-llvm" "$root" batch 1 turn
check '' "$b" 1 cancel
test ! -e "$root/17-2-2.snapshot"
check 'committed 2 10' "$b" 1 turn 9:6
reject "$a" "$root" batch 1 turn
check 'committed 3 15' "$a" latest turn
check 'committed 4 16' "$b" latest turn
check 'committed 5 18' "$a" latest turn
check 'committed 6 21' "$b" latest turn
check 'committed 7 25' "$a" latest turn
check 'committed 8 30' "$b" latest turn
check 'cached 7' "$a" 8 retry 1 7
check 'committed 9 36' "$a" latest turn
reject "$b" "$root" batch 9 retry 1 7
check 'cached 10' "$b" 9 retry 2 3
check 'cached 36' "$b" 9 retry 9 6
reject "$a" "$root" batch 9 turn
reject "$b" "$root" batch 9 turn 10:9223372036854775807
test ! -e "$root/17-10-10.snapshot"
check 'committed 10 32' "$b" latest turn 10:-4
check 'cached 32' "$a" 10 retry 10 -4
printf 'PASS ordered mailbox, 10 commits, 2 emitters, final count 32\n'
reject "$a" "$root" batch 9 retry 9 6
mv "$root/17-1-1.snapshot" "$work/held"
reject "$b" "$root" batch latest retry 10 -4
mv "$work/held" "$root/17-1-1.snapshot"
touch "$root/.17-11-11.pending"
reject "$a" "$root" batch latest retry 10 -4
rm "$root/.17-11-11.pending"
check 'cached 32' "$b" latest retry 10 -4
printf x > "$root/17-10-10.snapshot"
reject "$a" "$root" batch latest retry 9 6
printf 'PASS latest lookup rejects stale, missing, pending and corrupt snapshots\n'

# A trusted supervisor supplies numeric owner and expected revision.
life="$work/life"
mkdir -p "$life"/{41,42}
call() { timeout 15 "$1" "$life" life "${@:2}"; }
expect_life() {
    local expected=$1 out
    shift
    out=$(call "$@")
    test "$out" = "$expected"
}
deny_life() { reject "$1" "$life" life "${@:2}"; }
call "$a" 41 5 0 create
expect_life 7 "$a" 41 5 1 turn 1:7 2:9
call "$a" 41 5 2 hibernate
expect_life '7 1 1 true' "$b" 41 5 3 inspect
deny_life "$b" 41 5 3 hibernate
call "$a" 41 5 3 fork 42 8
deny_life "$a" 41 5 3 fork 42 8
expect_life '7 0 0 true' "$b" 42 8 1 inspect
expect_life 10 "$b" 42 8 1 turn 1:3
expect_life '7 1 1 true' "$b" 41 5 3 inspect
call "$a" 41 5 3 handoff 6
deny_life "$a" 41 5 4 turn
deny_life "$b" 41 6 3 turn
expect_life '7 1 1 true' "$b" 41 6 4 inspect
expect_life 16 "$b" 41 6 4 turn
expect_life '16 2 0 false' "$a" 41 6 5 inspect
expect_life '10 1 0 false' "$a" 42 8 2 inspect
# Two independently compiled processes contend for the same revision.
call "$a" 41 6 5 turn 3:4 > "$work/left" 2>"$work/left-err" & left=$!
call "$b" 41 6 5 turn 3:4 > "$work/right" 2>"$work/right-err" & right=$!
l=0; r=0
wait "$left" || l=$?
wait "$right" || r=$?
test "$((l+r))" = 1
test "$(cat "$work/left" "$work/right")" = 20
grep -Eq 'WouldBlock|InvalidData' "$work/left-err" "$work/right-err"
expect_life '20 3 0 false' "$a" 41 6 6 inspect
call "$b" 41 6 6 handoff 5
deny_life "$a" 41 5 3 turn
expect_life '20 3 0 false' "$b" 41 5 7 inspect
printf 'PASS local hibernation, independent fork, supervised handoff and contention\n'

# Each live actor keeps a distinct journal descriptor until its turn retires.
if [[ $(ulimit -Sn) != unlimited ]] && (( $(ulimit -Sn) < 2048 )); then ulimit -Sn 2048; fi
mkdir "$work/fleet"
timeout 240 "$a" "$work/fleet" fleet start
timeout 240 "$b" "$work/fleet" fleet resume
if [[ $(uname -s) == Linux ]]; then
    if [[ $(rustc --print cfg) == *'target_env="gnu"'* ]]; then
        # Reuse the last emitted counter object (subtraction). Keep the
        # counting allocator out of the normal binaries and crash checks.
        rustc --edition=2021 -D warnings --cfg fleet_memory tests/actor_receive/checkpoint.rs \
            --extern codec="$work/libcodec.rlib" -C "link-arg=$work/cranelift.o" -o "$work/memory"
        mkdir "$work/retention"
        timeout 300 "$work/memory" "$work/retention" fleet-memory
    fi
    timeout 600 bash tests/actor_receive/cluster.sh "$a" "$b"
fi
