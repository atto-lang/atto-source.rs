#!/usr/bin/env python3
"""Check that the files copied from atto-source.cranelift differ only as recorded.

upstream-delta/manifest.json names the pinned commit and the Git blob of every
copied file. upstream-delta/*.patch holds the reviewed local differences.
Undoing the patch must give back the exact upstream blob, so an unrecorded
change in this copy fails without access to the other repository.

  check_upstream_delta.py                     check (offline)
  check_upstream_delta.py --record CHECKOUT   write the records again from the
                                              commit pinned in UPSTREAM.md
"""
import argparse
import difflib
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[3]
CRATE = ROOT / "frontend/nominal_shared"
DELTA = CRATE / "upstream-delta"
FRONTEND = ("nominal", "nominal_http", "nominal_nio", "nominal_cli",
            "nominal_actor", "nominal_generics", "nominal_enum", "nominal_error", "nominal_mail", "nominal_migration",
            "nominal_migration_test", "nominal_stream", "nominal_targets", "nominal_purity",
            "nominal_coverage", "nominal_inverted", "nominal_columns", "nominal_function", "nominal_held", "nominal_alias", "nominal_arrow", "nominal_double", "nominal_thread", "nominal_inference", "nominal_namespace", "nominal_export", "nominal_interface", "nominal_liveness", "nominal_const", "nominal_pair", "nominal_protocol",
            "nominal_messages", "nominal_messages_test", "nominal_extension", "nominal_names", "nominal_borrow_audit", "nominal_borrow_cells", "nominal_borrow_cleanup", "nominal_try", "nominal_started", "nominal_members", "nominal_waiting", "nominal_waits", "nominal_sort", "nominal_future", "nominal_tuple")
PLANNER = ("nominal_native", "nominal_http_native", "nominal_http_program",
           "nominal_cli_native", "nominal_actor_native",
           "nominal_actor_v2_native", "nominal_control_native", "nominal_mail_native", "nominal_mail_schema_native", "nominal_nio_native", "nominal_thread_native", "nominal_array_lifetime", "nominal_array_programs")
# local path -> path in atto-source.cranelift
COPIES = {f"frontend/nominal_shared/src/frontend/{n}.rs": f"src/frontend/{n}.rs" for n in FRONTEND}
COPIES |= {f"src/{n}.rs": f"src/{n}.rs" for n in PLANNER}
COPIES |= {
    "frontend/nominal_shared/src/frontend/quoted_source.rs": "src/quoted_source.rs",
    "frontend/nominal_shared/src/event_sourced_calls.rs": "src/event_sourced_calls.rs",
    "frontend/nominal_shared/src/module_link.rs": "src/module_link.rs",
    "frontend/nominal_shared/src/index_nominal_v1.rs": "src/index_nominal_v1.rs",
    "frontend/nominal_shared/src/sha256.rs": "src/sha256.rs",
    "frontend/nominal_shared/src/module_names.rs": "src/module_names.rs",
    "frontend/nominal_shared/src/shared_unit_table.rs": "src/shared_unit_table.rs",
    "frontend/nominal_shared/src/import_statement.rs": "src/import_statement.rs",
}


def blob_id(data):
    return hashlib.sha1(b"blob %d\0" % len(data) + data).hexdigest()


def pinned_commit():
    found = re.search(r"Pinned source commit: `([0-9a-f]{40})`", (CRATE / "UPSTREAM.md").read_text())
    if not found:
        raise SystemExit("UPSTREAM.md names no pinned source commit")
    return found.group(1)


def patch_path(local):
    return DELTA / (local.replace("/", "__") + ".patch")


def record(checkout):
    def git(*arguments):
        return subprocess.check_output(["git", "-C", str(checkout), *arguments])

    commit = pinned_commit()
    DELTA.mkdir(exist_ok=True)
    for old in DELTA.glob("*.patch"):
        old.unlink()
    files = {}
    for local, upstream in COPIES.items():
        source = git("show", f"{commit}:{upstream}")
        files[local] = {"upstream": upstream, "blob": blob_id(source)}
        lines = list(difflib.unified_diff(
            source.decode().splitlines(True), (ROOT / local).read_text().splitlines(True),
            f"a/{local}", f"b/{local}", n=1))
        if any(not line.endswith("\n") for line in lines):
            raise SystemExit(f"{local}: final newline required")
        if lines:
            patch_path(local).write_text("".join(lines))
    tree = git("rev-parse", commit + "^{tree}").decode().strip()
    (DELTA / "manifest.json").write_text(json.dumps(
        {"repository": "atto-lang/atto-source.cranelift", "commit": commit, "tree": tree, "files": files},
        indent=2) + "\n")


def restore(local, scratch):
    """Return the copied file with its recorded local differences undone."""
    target = Path(scratch) / local
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_bytes((ROOT / local).read_bytes())
    patch = patch_path(local)
    if patch.exists():
        done = subprocess.run(["git", "apply", "-R", "--unidiff-zero", "--whitespace=nowarn", str(patch)],
                              cwd=scratch, capture_output=True, text=True)
        if done.returncode:
            return None
    return target.read_bytes()


def check():
    manifest = json.loads((DELTA / "manifest.json").read_text())
    errors = []
    if manifest["commit"] != pinned_commit():
        errors.append("UPSTREAM.md and upstream-delta/manifest.json name different commits")
    documents = (CRATE / "UPSTREAM.md").read_text() + (CRATE / "LLVM_GRAPH.md").read_text()
    if f"`{manifest['commit']}` (tree\n`{manifest['tree']}`)" not in documents:
        errors.append("LLVM_GRAPH.md does not name the pinned commit and tree")
    if set(manifest["files"]) != set(COPIES):
        errors.append("manifest.json does not list exactly the copied files")
    expected = {patch_path(local) for local in COPIES}
    for patch in DELTA.glob("*.patch"):
        if patch not in expected:
            errors.append(f"{patch.name} belongs to no copied file")
    with tempfile.TemporaryDirectory() as scratch:
        # A repository of its own, so git apply never looks at an outer one.
        subprocess.run(["git", "init", "-q", scratch], check=True)
        for local, entry in manifest["files"].items():
            if f"`{entry['upstream']}` | `{entry['blob']}`" not in documents:
                errors.append(f"{local}: the provenance tables do not list blob {entry['blob']}")
            restored = restore(local, scratch)
            if restored is None or blob_id(restored) != entry["blob"]:
                errors.append(f"{local}: differs from atto-source.cranelift in a way that is not recorded")
    if errors:
        print("\n".join(errors), file=sys.stderr)
        print("Make the same change in atto-source.cranelift, or review it as a local difference "
              "and run this tool with --record.", file=sys.stderr)
        return 1
    print(f"CRANELIFT_COPIES_MATCH commit={manifest['commit']} files={len(manifest['files'])}")
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--record", metavar="CHECKOUT", type=Path)
    args = parser.parse_args()
    if args.record:
        record(args.record)
    return check()


if __name__ == "__main__":
    sys.exit(main())
