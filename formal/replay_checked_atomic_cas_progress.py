"""Fail closed on every named solver obligation and witness."""
from pathlib import Path
import subprocess
import sys
model = Path(__file__).with_name("checked_atomic_cas_progress.smt2")
unsat = "partition retry_requires_interference retry_strict_rank_decrease remaining_nonnegative zero_budget_terminates_next_attempt no_interference_checked_success".split()
sat = "retry_witness aba_success_witness overflow_terminal_witness spurious_failure_breaks_rank_mutation".split()
expected = [item for name in unsat + sat for item in (name, "unsat" if name in unsat else "sat")]
p = subprocess.run(["z3", "-smt2", str(model)], capture_output=True, text=True, timeout=90, check=True)
if p.stderr or p.stdout.splitlines() != expected:
    print(p.stdout, p.stderr, file=sys.stderr)
    raise RuntimeError("unexpected proof transcript")
print(p.stdout, end="")
print("CHECKED_ATOMIC_CAS_PROGRESS_PASS 6 UNSAT 4 SAT")
