#!/usr/bin/env python3
"""Check exact named solver results; arithmetic proof only."""
import subprocess
from pathlib import Path

labels = [
    "admission-equivalence", "source-bound", "unit-bound",
    "combined-no-wrap", "negative-denial", "exact-capacity-witness",
    "missing-source-bound-mutation", "wrapping-sum-without-signed-check-mutation",
]
expected = [line for i, label in enumerate(labels)
            for line in (label, "unsat" if i < 5 else "sat")]
run = subprocess.run(["z3", "-smt2", str(Path(__file__).with_name("browser-input-range.smt2"))],
                     text=True, capture_output=True, check=True, timeout=30)
if run.stderr.strip() or run.stdout.splitlines() != expected:
    raise SystemExit(f"Unexpected proof transcript: {run.stdout!r} {run.stderr!r}")
print(run.stdout, end="")
print("BROWSER_INPUT_RANGE_ABSTRACT_PASS queries=8")
