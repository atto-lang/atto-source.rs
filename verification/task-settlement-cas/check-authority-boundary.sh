#!/usr/bin/env bash
# Compiler-enforced API constraints, not guest-language ownership evidence.
set -euo pipefail
cd "$(dirname "$0")"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
rustc --edition=2021 --crate-name task_gate --crate-type rlib src/lib.rs -o "$tmp/libtask_gate.rlib"
compile() { rustc --edition=2021 --extern "task_gate=$tmp/libtask_gate.rlib" "$1" -o "$tmp/check"; }
cat > "$tmp/positive.rs" <<'RS'
use task_gate::authority::Slot;
fn main() {
    let mut slot=Slot::new(1).unwrap();
    let wake=slot.start().unwrap().park().ok().unwrap();
    let duplicate=wake;
    assert!(wake.deliver()); assert!(!duplicate.deliver());
    assert!(slot.start().unwrap().complete());
    slot.claim_cleanup().unwrap().finish();
    assert!(slot.retire()); assert!(slot.reuse());
}
RS
compile "$tmp/positive.rs"
"$tmp/check"
deny() {
    local name="$1" expected="$2"
    cat > "$tmp/$name.rs"
    if compile "$tmp/$name.rs" > "$tmp/$name.log" 2>&1; then
        echo "unsafe authority program accepted: $name" >&2
        exit 1
    fi
    cat "$tmp/$name.log"
    grep -F "$expected" "$tmp/$name.log"
    echo "AUTHORITY_COMPILE_REJECT $name"
}
deny raw_gate 'error[E0603]' <<'RS'
use task_gate::Gate;
fn main() { let _=Gate::new(1); }
RS
deny forge_wake 'error[E0451]' <<'RS'
use task_gate::{Ticket,authority::{Slot,Wake}};
fn main() {
    let slot=Slot::new(1).unwrap();
    let _=Wake{slot:&slot,ticket:Ticket{generation:1,sequence:1}};
}
RS
deny duplicate_execution 'error[E0382]' <<'RS'
use task_gate::authority::Slot;
fn main() {
    let slot=Slot::new(1).unwrap();
    let exec=slot.start().unwrap();
    let copy=exec;
    let _=exec.complete();
    let _=copy.complete();
}
RS
deny duplicate_cleanup 'error[E0382]' <<'RS'
use task_gate::authority::Slot;
fn main() {
    let slot=Slot::new(1).unwrap();
    let cleanup=slot.claim_cleanup().unwrap();
    let copy=cleanup;
    cleanup.finish(); copy.finish();
}
RS
deny reuse_with_live_wake 'error[E0502]' <<'RS'
use task_gate::authority::Slot;
fn main() {
    let mut slot=Slot::new(1).unwrap();
    let wake=slot.start().unwrap().park().ok().unwrap();
    let _=slot.reuse();
    let _=wake.deliver();
}
RS
deny escaped_slot_authority 'error[E0515]' <<'RS'
use task_gate::authority::{Slot,Execution};
fn escape<'a>() -> Execution<'a> {
    let slot=Slot::new(1).unwrap();
    slot.start().unwrap()
}
fn main() {}
RS
deny forge_cleanup_wake 'error[E0451]' <<'RS'
use task_gate::authority::CleanupWake;
fn main(){let _=CleanupWake{context:1,generation:1,sequence:1};}
RS
echo 'TASK_AUTHORITY_TYPE_BOUNDARY_PASS accepted=1 denied=7'
