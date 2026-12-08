#!/usr/bin/env bash
set -euo pipefail
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
rustc --edition=2021 --crate-name mailbox_guard --crate-type rlib -D warnings experiments/mailbox-writer-guard-v1.rs -o "$tmp/libmailbox_guard.rlib"
cat > "$tmp/positive.rs" <<'RS'
use mailbox_guard::{Queue, Drain};
fn main() {
    let q = Queue::new();
    let mut w = q.reserve(0).unwrap().begin().unwrap();
    w.write(7);
    assert!(w.finish());
    assert_eq!(q.drain(), Drain::Delivered(0, 7));
}
RS
rustc --edition=2021 --extern "mailbox_guard=$tmp/libmailbox_guard.rlib" "$tmp/positive.rs" -o "$tmp/positive"
"$tmp/positive"
reject() {
    local name="$1" code="$2"
    if rustc --edition=2021 --error-format=json --extern "mailbox_guard=$tmp/libmailbox_guard.rlib" "$tmp/$name.rs" -o "$tmp/$name" 2>"$tmp/$name.json"; then
        echo "unexpected compilation success: $name" >&2
        exit 1
    fi
    python3 - "$tmp/$name.json" "$code" <<'PY'
import json,sys
errors=[json.loads(line) for line in open(sys.argv[1]) if line.startswith("{")]
assert any(e.get("level")=="error" and (e.get("code") or {}).get("code")==sys.argv[2] for e in errors),errors
PY
    printf '%s: expected %s\n' "$name" "$code"
}
cat > "$tmp/reuse_reservation.rs" <<'RS'
use mailbox_guard::Queue;
fn main() {
    let q = Queue::new();
    let r = q.reserve(0).unwrap();
    let _w = r.begin();
    let _ = r.ticket();
}
RS
reject reuse_reservation E0382
cat > "$tmp/reuse_writer.rs" <<'RS'
use mailbox_guard::Queue;
fn main() {
    let q = Queue::new();
    let mut w = q.reserve(0).unwrap().begin().unwrap();
    w.write(7);
    let _ = w.finish();
    w.write(8);
}
RS
reject reuse_writer E0382
cat > "$tmp/escape_queue.rs" <<'RS'
use mailbox_guard::Queue;
fn main() {
    let w;
    {
        let q = Queue::new();
        w = q.reserve(0).unwrap().begin().unwrap();
    }
    drop(w);
}
RS
reject escape_queue E0597
cat > "$tmp/forge_ticket.rs" <<'RS'
use mailbox_guard::{Queue, Ticket};
fn main() {
    let q = Queue::new();
    let _t = Ticket { queue: &q, sequence: 0, owner: 0 };
}
RS
reject forge_ticket E0451
