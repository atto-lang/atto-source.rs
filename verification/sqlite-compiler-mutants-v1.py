"""Compiled negative controls for the exact restricted SQLite compiler profile."""
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

root = Path(sys.argv[1]).resolve()
source = (root / "src/sqlite_mutation_guest_v1.rs").read_text()
mutants = [
    ("grant-and-instead-of-or", "if !disk||!fs_write", "if !disk&&!fs_write", "capability_matrix"),
    ("duplicate-bindings-allowed", "||self.bindings.contains_key(&n)", "", "immutable_bindings"),
    ("empty-required-string", "(!nonempty||!s.is_empty())", "(nonempty||!s.is_empty())", "fail_closed"),
    ("revision-overflow-boundary", "*n<i64::MAX as u64", "*n<=i64::MAX as u64", "immutable_bindings"),
]
driver = """#![allow(dead_code)]
#[path="diag.rs"] mod diag;
#[path="lexer.rs"] mod lexer;
#[path="sqlite_mutation_guest_v1.rs"] mod sqlite_mutation_guest_v1;
"""
with tempfile.TemporaryDirectory(prefix="atto-sqlite-compiler-mutants-") as tmp:
    directory = Path(tmp)
    for name in ("lexer.rs", "diag.rs"):
        shutil.copyfile(root / "src" / name, directory / name)
    (directory / "driver.rs").write_text(driver)
    def run(code, target):
        (directory / "sqlite_mutation_guest_v1.rs").write_text(code)
        exe = directory / "check"
        subprocess.run(["rustc", "--edition=2021", "-D", "warnings", "--test",
                        str(directory / "driver.rs"), "-o", str(exe)], check=True, timeout=60)
        return subprocess.run([str(exe), target, "--nocapture"], text=True,
                              capture_output=True, timeout=15)
    control = run(source, "sqlite_mutation_guest_v1::tests::")
    assert control.returncode == 0 and "4 passed" in control.stdout, (control.stdout, control.stderr)
    print("PASS unmodified compiler-profile control")
    for name, before, after, test in mutants:
        assert source.count(before) == 1, (name, source.count(before))
        result = run(source.replace(before, after, 1), "sqlite_mutation_guest_v1::tests::" + test)
        assert result.returncode == 101 and "1 failed" in result.stdout and "panicked at" in result.stderr, (name, result.stdout, result.stderr)
        print("REJECT", name)
print(f"PASS compiler mutation sensitivity: {len(mutants)}/{len(mutants)} strictly compiled mutants rejected")
