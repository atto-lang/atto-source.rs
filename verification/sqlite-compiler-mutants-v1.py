"""Compiled negative controls for the exact restricted SQLite compiler profile."""
from pathlib import Path
import tarfile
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
with tempfile.TemporaryDirectory(prefix="atto-sqlite-compiler-mutants-") as tmp:
    directory = Path(tmp)
    # Exercise the production crate, not a synthetic crate root: diag.rs now
    # depends on library, sha256, LSP and other crate-level interfaces.
    archive = directory / "source.tar"
    checkout = directory / "checkout"
    checkout.mkdir()
    subprocess.run(["git", "-C", str(root), "archive", "--format=tar",
                    "-o", str(archive), "HEAD"], check=True, timeout=60)
    with tarfile.open(archive) as tar:
        tar.extractall(checkout, filter="data")
    module = checkout / "src/sqlite_mutation_guest_v1.rs"
    assert module.read_text() == source, "working source differs from archived HEAD"

    def run(code, target):
        module.write_text(code)
        # A compiler error is NOT a successful mutant kill. The caller also
        # requires the selected Rust test to run and fail by assertion.
        return subprocess.run(
            ["cargo", "test", "--lib", target, "--", "--nocapture"],
            cwd=checkout, text=True, capture_output=True, timeout=180)
    control = run(source, "sqlite_mutation_guest_v1::tests::")
    assert control.returncode == 0 and "4 passed" in control.stdout, (control.stdout, control.stderr)
    print("PASS unmodified compiler-profile control")
    for name, before, after, test in mutants:
        assert source.count(before) == 1, (name, source.count(before))
        result = run(source.replace(before, after, 1), "sqlite_mutation_guest_v1::tests::" + test)
        assert result.returncode == 101 and "1 failed" in result.stdout and "panicked at" in result.stderr, (name, result.stdout, result.stderr)
        print("REJECT", name)
print(f"PASS compiler mutation sensitivity: {len(mutants)}/{len(mutants)} strictly compiled mutants rejected")
