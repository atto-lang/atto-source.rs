#!/usr/bin/env bash
# Launch only test-owned child processes. The supervisor forces one exit
# after its durable handoff and before either successor starts activation.
set -euo pipefail
a=$1
b=$2
root=$(mktemp -d)
declare -a pids=()
cleanup() {
    for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null || true; done
    wait || true
    cat "$root"/*.log || true
    rm -rf "$root"
}
trap cleanup EXIT
if [[ $(ulimit -Sn) != unlimited ]] && (( $(ulimit -Sn) < 4096 )); then ulimit -Sn 4096; fi
for i in 0 1 2; do
    bin=$a
    if [[ $i == 1 ]]; then bin=$b; fi
    "$bin" "$root" cluster "$i" >"$root/$i.log" 2>&1 &
    pids[i]=$!
done
for ((attempt=0; attempt<6000; attempt++)); do
    if [[ -f "$root/published-0" ]]; then break; fi
    for pid in "${pids[@]}"; do kill -0 "$pid"; done
    sleep 0.05
done
test -f "$root/published-0"
kill -KILL "${pids[0]}"
code=0
wait "${pids[0]}" || code=$?
unset 'pids[0]'
test "$code" = 137
touch "$root/killed-0"
for i in 1 2; do
    wait "${pids[i]}"
    unset 'pids[i]'
done
for i in 0 1 2; do
    n=3333
    if [[ $i == 0 ]]; then n=3334; fi
    grep -q "^METRIC $i parked actors=$n " "$root/$i.log"
    grep -q "^METRIC $i verified actors=$n " "$root/1.log" "$root/2.log"
done
echo 'PASS 10000 originals, 10000 forks, 3 processes, 1 forced exit, 20000 committed inputs'
