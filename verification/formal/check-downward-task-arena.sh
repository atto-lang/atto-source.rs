#!/usr/bin/env bash
# Abstract geometry only; no compiler, allocator or guest refinement claim.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
printf '%s\n' unsat unsat unsat unsat sat sat > "$work/expected"
for model in downward-task-arena-separation downward-task-frame-geometry; do
  timeout 60 z3 "$root/$model.smt2" > "$work/actual" 2> "$work/stderr"
  test ! -s "$work/stderr"
  diff -u "$work/expected" "$work/actual"
  printf '%s: 4 UNSAT, 2 SAT\n' "$model"
done
printf '%s\n' 'DOWNWARD_TASK_ARENA_MODEL_PASS obligations=8 witnesses=4'
