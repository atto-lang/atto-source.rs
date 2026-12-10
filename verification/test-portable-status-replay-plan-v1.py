#!/usr/bin/env python3
"""Source-free regression of the replay evidence contract, not Wasm execution."""
import pathlib
import runpy

ROOT = pathlib.Path(__file__).resolve().parent
model = runpy.run_path(str(ROOT / "portable-status-wasmtime-v1.py"))
plan = model["expected_plan"](ROOT / "foreign-source/portable-checked-scalar-v1.tsv")
validate = model["validate_plan"]
rows = [{"source": source, "cases": cases} for source, cases in plan.items()]
validate(rows, plan)
mutants = 0


def deny(candidate):
    global mutants
    try:
        validate(candidate, plan)
    except ValueError:
        mutants += 1
    else:
        raise AssertionError("mutated replay plan accepted")


for i, row in enumerate(rows):
    cases = row["cases"]
    for j, case in enumerate(cases):
        for k in (0, 1):
            altered = case["expected"].copy()
            altered[k] = (altered[k] + 1) % 3 if k == 0 else str(int(altered[k]) + 1)
            mutated = cases.copy()
            mutated[j] = {**case, "expected": altered}
            candidate = rows.copy()
            candidate[i] = {**row, "cases": mutated}
            deny(candidate)
        if case["args"]:
            mutated = cases.copy()
            mutated[j] = {**case, "args": [str(int(case["args"][0]) ^ 1), case["args"][1]]}
            candidate = rows.copy()
            candidate[i] = {**row, "cases": mutated}
            deny(candidate)
    candidate = rows.copy()
    candidate[i] = {**row, "source": rows[(i + 1) % len(rows)]["source"]}
    deny(candidate)
    candidate = rows.copy()
    candidate[i] = {**row, "cases": cases[:-1]}
    deny(candidate)
    candidate = rows.copy()
    candidate[i] = {**row, "cases": cases + [cases[0]]}
    deny(candidate)
assert mutants == 3756, mutants
print("PORTABLE_REPLAY_PLAN_PASS modules=24 observations=1244 mutants=3756")
