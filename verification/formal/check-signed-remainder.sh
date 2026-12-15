#!/usr/bin/env bash
# Abstract mathematical correction model, not production compiler refinement.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
printf '%s\n' unsat unsat unsat unsat sat sat > "$work/expected"
timeout 60 z3 "$root/signed-remainder-correction.smt2" > "$work/actual" 2> "$work/stderr"
test ! -s "$work/stderr"
diff -u "$work/expected" "$work/actual"
printf '%s\n' 'SIGNED_REMAINDER_MODEL_PASS obligations=4 controls=2'
