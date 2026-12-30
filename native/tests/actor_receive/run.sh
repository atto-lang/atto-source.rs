#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cargo build --locked --bin oresc
compiler="${CARGO_TARGET_DIR:-target}/debug/oresc"
run_component() {
    local name=$1
    "$compiler" --actor-receive-v1 "tests/fixtures/receive_$name.atto" "$work/$name.o"
    rustc --edition=2021 -D warnings -O tests/actor_receive/driver.rs \
        -C "link-arg=$work/$name.o" -o "$work/$name"
    timeout 60 "$work/$name" "$2" "$3" "$4"
}
run_component concurrent Concurrent 1000000 7
run_component serial Serial 2000000 -3
# Change only the scheduling qualifier, leaving the payload and delay unchanged.
sed 's/^define serial actor /define actor /' tests/fixtures/receive_serial.atto > "$work/changed.atto"
"$compiler" --actor-receive-v1 "$work/changed.atto" "$work/changed.o"
rustc --edition=2021 -D warnings -O tests/actor_receive/driver.rs \
    -C "link-arg=$work/changed.o" -o "$work/changed"
timeout 60 "$work/changed" Concurrent 2000000 -3
sed 's/mail.value/self.balance/' tests/fixtures/receive_serial.atto > "$work/invalid.atto"
if "$compiler" --actor-receive-v1 "$work/invalid.atto" "$work/invalid.o" 2>"$work/diagnostic"; then
    echo "unexpected acceptance of unverified state access" >&2
    exit 1
fi
grep -F 'E_ACTOR_RECEIVE_V1' "$work/diagnostic"
test ! -e "$work/invalid.o"
