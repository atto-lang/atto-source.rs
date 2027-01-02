"""Execute the same exported cases as the JVM. Hosted ABI, not actor recovery."""
import ctypes as C
from pathlib import Path
import subprocess
import sys
import tempfile

compiler, batch = map(Path, sys.argv[1:])
calls = programs = 0
with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    for line in (batch / "cases.tsv").read_text().splitlines():
        name, mode, *pairs = line.split("\t")
        if mode != "probe":
            continue
        ir = root / f"test{programs}.ll"
        subprocess.run([compiler, batch / name, "-o", ir, "--emit-llvm"], check=True, timeout=30)
        for opt in ("-O0", "-O2"):
            image = root / f"case{programs}{opt}.so"
            subprocess.run(["clang", "-Wno-override-module", "-shared", "-fPIC", opt,
                            ir, "-o", image], check=True, timeout=30)
            run = C.CDLL(str(image)).atto_fp64_probe
            run.argtypes = [C.c_int64, C.POINTER(C.c_int64)]
            run.restype = C.c_int64
            for pair in pairs:
                index, expected = pair.split(":")
                status = C.c_int64(-1)
                got = run(int(index), C.byref(status))
                want = (1, 0) if expected == "bounds" else (0, int(expected))
                if (status.value, got) != want:
                    raise AssertionError((name, opt, pair, status.value, got))
                calls += 1
        programs += 1
if (programs, calls) != (18, 1962):
    raise AssertionError((programs, calls))
print("FP64_LLVM_INDEX_PASS programs=18 calls=1962")
