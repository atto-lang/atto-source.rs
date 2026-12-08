#!/usr/bin/env python3
"""Exercise the canonical corpus against the actual browser compiler CLI.
This is negative admission evidence, not executable GPU parity.
"""
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
CORPUS = ROOT / "contracts/v2/cpu-gpu-task-unsupported-v2.json"
BLOB = "067d557ac02b85a9f1ea44811bf106a1529926de"


def require(ok, reason):
    if not ok:
        raise RuntimeError(reason)


def unique(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, "duplicate corpus case")
        result[key] = value
    return result


def main():
    require(len(sys.argv) == 2, "usage: verify_browser_gpu_admission.py <attoc>")
    binary = Path(sys.argv[1]).resolve(strict=True)
    data = CORPUS.read_bytes()
    digest = hashlib.sha1(b"blob " + str(len(data)).encode() + b"\0" + data).hexdigest()
    require(digest == BLOB, "canonical corpus drift")
    cases = json.loads(data, object_pairs_hook=unique)
    require(len(cases) == 10, "expected ten cases")
    with tempfile.TemporaryDirectory() as folder:
        work = Path(folder)
        source = work / "main.atto"
        for mode, flags, suffix in (("wasm", [], ".wasm"), ("js", ["--emit=js"], ".mjs")):
            out = work / ("guest" + suffix)
            source.write_text("pub fnc main():int{return 42;}\n", encoding="utf-8")
            good = subprocess.run([str(binary), *flags, str(source), "-o", str(out)],
                                  capture_output=True, timeout=20)
            require(good.returncode == 0 and out.is_file() and out.stat().st_size > 0,
                    f"{mode}: scalar control failed: {good.stderr!r}")
            if mode == "wasm":
                require(out.read_bytes()[:8] == b"\x00asm\x01\x00\x00\x00", "invalid Wasm header")
            out.unlink()
            for case, program in cases.items():
                source.write_text(program, encoding="utf-8")
                result = subprocess.run([str(binary), *flags, str(source), "-o", str(out)],
                                        capture_output=True, timeout=20)
                require(result.returncode == 1, f"{mode}/{case}: expected compiler rejection, got {result.returncode}")
                require(not out.exists() and not result.stdout and bool(result.stderr),
                        f"{mode}/{case}: rejected source emitted output or lacked diagnostic")
                diagnostic = result.stderr.decode("utf-8", errors="strict")
                if case in {"cpu-sync-value", "gpu-sync-value", "gpu-cpu-gpu-nested", "empty-gpu-task-reject"}:
                    require("E_EXECUTION_DOMAIN_UNSUPPORTED" in diagnostic and
                            "no implicit CPU fallback" in diagnostic,
                            f"{mode}/{case}: unexpected diagnostic: {diagnostic}")
                else:
                    require("E_UNSUPPORTED_TYPE" in diagnostic or
                            "E_EXECUTION_DOMAIN_UNSUPPORTED" in diagnostic,
                            f"{mode}/{case}: unexpected diagnostic: {diagnostic}")
                print(f"BROWSER_GPU_V2_REJECT_NO_ARTIFACT|{mode}|{case}|{diagnostic.strip()}")
    print("BROWSER_GPU_V2_PASS cases=10 modes=2 rejections=20 scalar_controls=2 GPU_GUEST_NOT_EXECUTED")


if __name__ == "__main__":
    main()
