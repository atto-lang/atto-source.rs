"""Qualify the actual compiled cleanup interleaving test against isolated emitter mutants."""
from pathlib import Path
import os
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parent.parent
EMITTER = Path("src/wasm/task_runtime.rs")
MARKER = "RUST_CLEANUP_INTERLEAVINGS_PASS histories=242 operations=1578 drops=844 completed=250"
MUTANTS = [
    ("fifo_cleanup", "for stmt in body.iter().rev() {", "for stmt in body.iter() {", "cleanup order or count"),
    ("skip_close_cleanup", "        task_defers(e, body, r.fp);\n        e.i32c(0); e.op(0x0F);",
     "        e.i32c(0); e.op(0x0F);", "cleanup order or count"),
    ("skip_return_cleanup", "                if cleanup { task_defers(e, body, r.fp); }",
     "                // mutant: omit normal-return cleanup", "cleanup order or count"),
    ("skip_close_scrub", "    e.open(0x04, 0x40, Frame::Other); task_panic(&mut e); e.close();\n"
     "    e.get(1); e.i64c(0); e.store_i64(16);\n    e.get(1); e.i64c(0); e.store_i64(24);\n",
     "    e.open(0x04, 0x40, Frame::Other); task_panic(&mut e); e.close();\n", "request/result not scrubbed"),
]

def require(condition, message):
    if not condition:
        raise RuntimeError(message)

def execute(checkout, target):
    env = dict(os.environ, CARGO_TARGET_DIR=str(target))
    return subprocess.run(
        ["cargo", "test", "--locked", "--test", "task_cleanup_interleavings", "--", "--nocapture"],
        cwd=checkout, env=env, capture_output=True, text=True, timeout=240)

def main():
    original = (ROOT / EMITTER).read_text(encoding="utf-8")
    with tempfile.TemporaryDirectory(prefix="atto-emission-mutants-") as directory:
        tmp = Path(directory)
        archive = tmp / "source.tar"
        with archive.open("wb") as output:
            subprocess.run(["git", "archive", "--format=tar", "HEAD"], cwd=ROOT, stdout=output, check=True, timeout=30)
        for name, old, new, diagnostic in [("baseline", "", "", "")] + MUTANTS:
            checkout = tmp / name
            checkout.mkdir()
            subprocess.run(["tar", "-xf", str(archive), "-C", str(checkout)], check=True, timeout=30)
            require((checkout / EMITTER).read_text(encoding="utf-8") == original, "archive differs from checked source")
            if name != "baseline":
                require(original.count(old) == 1, f"ambiguous anchor: {name}")
                (checkout / EMITTER).write_text(original.replace(old, new, 1), encoding="utf-8")
            result = execute(checkout, tmp / (name + "-target"))
            combined = result.stdout + result.stderr
            if name == "baseline":
                require(result.returncode == 0 and MARKER in combined, f"baseline failed:\n{combined}")
                print(MARKER)
            else:
                require(result.returncode != 0 and "actual cleanup refinement:" in combined
                        and diagnostic in combined and "1 failed" in combined and MARKER not in combined,
                        f"mutant did not compile and fail intended guest assertion: {name}\n{combined}")
                print(f"RUST_CLEANUP_EMITTER_MUTANT_REJECTED {name}")
    print("RUST_CLEANUP_EMITTER_MUTATION_PASS mutants=4")

if __name__ == "__main__":
    main()
