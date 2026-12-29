#!/usr/bin/env bash
set -euo pipefail
model=verification/formal/import-union-closure.smt2
test "$(git hash-object "$model")" = b5a30c32f3c9992bf9a55666f500d86122a73b61
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
check() {
  local name=$1 file=$2; shift 2
  timeout 60s z3 -smt2 "$file" > "$work/$name.out" 2> "$work/$name.err"
  test ! -s "$work/$name.err"
  printf '%s\n' "$@" > "$work/$name.expected"
  diff -u "$work/$name.expected" "$work/$name.out"
  echo "IMPORT_UNION_PROOF_PASS $name"
}
mutate() {
  local name=$1 replacement=$2; shift 2
  awk -v new="$replacement" '
    $0=="(define-fun affected () (_ BitVec 4) (closure union-g seed))" {
      count++; print "(define-fun affected () (_ BitVec 4) " new ")"; next
    }
    {print}
    END {if(count!=1) exit 2}
  ' "$model" > "$work/$name.smt2"
  check "$name" "$work/$name.smt2" "$@"
}
check baseline "$model" unsat unsat unsat unsat unsat unsat unsat unsat sat sat sat sat
mutate old-only '(closure old seed)' unsat sat unsat unsat sat sat unsat unsat unsat sat sat sat
mutate new-only '(closure new seed)' unsat sat unsat sat unsat sat unsat unsat unsat unsat unsat sat
mutate one-hop '(step union-g seed)' unsat sat unsat sat sat sat unsat unsat unsat sat sat sat
mutate drop-seed '(closure union-g #x0)' sat unsat unsat unsat unsat sat sat unsat unsat unsat unsat sat
mutate all-dirty '#xf' unsat unsat sat unsat unsat unsat sat sat sat unsat unsat unsat
echo IMPORT_UNION_PROOF_PASS_8_UNSAT_4_SAT_5_MUTANTS
