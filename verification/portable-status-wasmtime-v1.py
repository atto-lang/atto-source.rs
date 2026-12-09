#!/usr/bin/env python3
"""Replay the exact compiler-produced Wasm files already exercised by Node."""
import hashlib
import importlib.metadata
import json
import pathlib
import sys
import wasmtime

def require(condition, message):
    if not condition:
        raise ValueError(message)

def main():
    manifest = pathlib.Path(sys.argv[1]).resolve(strict=True)
    rows = json.loads(manifest.read_text(encoding="utf-8"))
    require(len(rows) == 24, "expected 24 distinct modules")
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
        require([str(t) for t in function.type(store).results] == ["i32", "i64"], "result signature")
        for case in row["cases"]:
            args = [int(x) for x in case["args"]]
            require(len(args) in (0, 2), "argument arity")
            status, value = case["expected"]
            expected = [status, int(value)]
            result = function(store, *args)
            require(result == expected, f"{path.name}: {args}: {result} != {expected}")
            count += 1
    require(count == 1244, f"observation count {count}")
    print("WASMTIME_PY_VERSION " + importlib.metadata.version("wasmtime"))
    print("RUST_PORTABLE_STATUS_WASMTIME_PASS modules=24 observations=1244")

if __name__ == "__main__":
    main()
