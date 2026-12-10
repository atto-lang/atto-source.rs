#!/usr/bin/env python3
"""Replay digest-bound compiler artifacts with independently checked coverage."""
import ast
import hashlib
import importlib.metadata
import itertools
import json
import pathlib
import sys

LO, HI = -(1 << 63), (1 << 63) - 1
VALUES = [LO, LO+1, -4294967296, -65536, -42, -1, 0, 1, 42, 65536, 4294967296, HI-1, HI]
DYNAMIC = ["a+b", "a-b", "a*b", "a/b", "(a/b)+(b/a)", "(a+1)/(b-b)", "(a/(b-b))+(a+1)", "-a"]
FIXTURE_BLOB = "cd60ed4370d096056fc44a1dd85a972782dc9caf"


def require(condition, message):
    if not condition:
        raise ValueError(message)


class Failure(Exception):
    def __init__(self, status):
        self.status = status


def checked(n):
    if not LO <= n <= HI:
        raise Failure(1)
    return n


def evaluate(node, env):
    if isinstance(node, ast.Constant) and type(node.value) is int:
        return checked(node.value)
    if isinstance(node, ast.Name) and node.id in env:
        return env[node.id]
    if isinstance(node, ast.UnaryOp) and isinstance(node.op, ast.USub):
        return checked(-evaluate(node.operand, env))
    if isinstance(node, ast.BinOp):
        a = evaluate(node.left, env)
        b = evaluate(node.right, env)
        if isinstance(node.op, ast.Add):
            return checked(a + b)
        if isinstance(node.op, ast.Sub):
            return checked(a - b)
        if isinstance(node.op, ast.Mult):
            return checked(a * b)
        if isinstance(node.op, ast.Div):
            if b == 0:
                raise Failure(2)
            q = abs(a) // abs(b)
            return checked(-q if (a < 0) != (b < 0) else q)
    raise ValueError("unsupported oracle expression")


def oracle(expression, args):
    try:
        return [0, str(evaluate(ast.parse(expression, mode="eval").body, dict(zip("ab", args))))]
    except Failure as exc:
        return [exc.status, "0"]


def expected_plan(fixture):
    raw = fixture.read_bytes()
    blob = hashlib.sha1(b"blob " + str(len(raw)).encode("ascii") + b"\0" + raw).hexdigest()
    require(blob == FIXTURE_BLOB, "canonical fixture identity")
    lines = raw.decode("utf-8").splitlines()
    require(len(lines) == 19, "fixture count")
    plan = {}
    for line in lines[3:]:
        _, expr, status, value = line.split("\t")
        source = f"pub fnc main(): int {{ return {expr}; }}"
        expected = [int(status), value if value != "-" else "0"]
        require(oracle(expr, []) == expected, "fixture oracle disagreement")
        plan[source] = [{"args": [], "expected": expected} for _ in range(3)]
    for expr in DYNAMIC:
        source = f"pub fnc main(int a, int b): int {{ return {expr}; }}"
        args = [(a, 0) for a in VALUES] if expr == "-a" else itertools.product(VALUES, repeat=2)
        plan[source] = [{"args": list(map(str, pair)), "expected": oracle(expr, pair)} for pair in args]
    require(len(plan) == 24 and sum(map(len, plan.values())) == 1244, "plan count")
    return plan


def validate_plan(rows, plan):
    require(isinstance(rows, list) and len(rows) == len(plan), "module count")
    seen = set()
    for row in rows:
        source = row["source"]
        require(source in plan and source not in seen, "missing or duplicate source identity")
        require(row["cases"] == plan[source], "observation coverage or expected value mismatch")
        seen.add(source)
    require(seen == set(plan), "missing source")


def main():
    import wasmtime
    manifest = pathlib.Path(sys.argv[1]).resolve(strict=True)
    rows = json.loads(manifest.read_text(encoding="utf-8"))
    plan = expected_plan(pathlib.Path(__file__).with_name("foreign-source") / "portable-checked-scalar-v1.tsv")
    validate_plan(rows, plan)
    engine = wasmtime.Engine()
    seen = set()
    count = 0
    for row in rows:
        path = pathlib.Path(row["file"]).resolve(strict=True)
        require(path.parent == manifest.parent and path.suffix == ".wasm", "module path")
        require(path not in seen, "duplicate module")
        seen.add(path)
        payload = path.read_bytes()
        require(hashlib.sha256(payload).hexdigest() == row["sha256"], "module identity")
        module = wasmtime.Module(engine, payload)
        require(len(module.imports) == 0, "unexpected imports")
        require([e.name for e in module.exports] == ["atto_portable_status_v1"], "export shape")
        store = wasmtime.Store(engine)
        instance = wasmtime.Instance(store, module, [])
        function = instance.exports(store)["atto_portable_status_v1"]
        signature = function.type(store)
        arity = len(row["cases"][0]["args"])
        require([str(t) for t in signature.params] == ["i64"] * arity, "parameter signature")
        require([str(t) for t in signature.results] == ["i32", "i64"], "result signature")
        for case in row["cases"]:
            args = [int(x) for x in case["args"]]
            status, value = case["expected"]
            expected = [status, int(value)]
            result = function(store, *args)
            require(list(result) == expected, f"{path.name}: {args}: {result} != {expected}")
            count += 1
    require(count == 1244, f"observation count {count}")
    print("WASMTIME_PY_VERSION " + importlib.metadata.version("wasmtime"))
    print("RUST_PORTABLE_STATUS_WASMTIME_PASS modules=24 observations=1244")

if __name__ == "__main__":
    main()
