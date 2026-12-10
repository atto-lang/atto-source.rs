#!/usr/bin/env python3
"""Sync pinned Atto library sources or check a compiler checkout offline."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess


LOCK = Path("vendor/atto-stdlib/lock.json")
UPSTREAM_COPIES = LOCK.parent / "upstream"
MODULE_END = b"end\n"
GIT_HASH = re.compile(r"[0-9a-f]{40}")
SOURCE_PATH = re.compile(r"stdlib/(core|alloc|std)/([a-z][a-z0-9_]{0,63})\.atto")


def git(repository, *args):
    return subprocess.check_output(["git", "-C", str(repository), *args])


def sha256(contents):
    return hashlib.sha256(contents).hexdigest()


def local_path(root, path):
    candidate = root / path
    if candidate.resolve() != candidate:
        raise ValueError(f"shared library path must be a local path without symlinks: {path}")
    return candidate


def source_bytes(path, contents):
    source = contents.decode("utf-8")
    if source.startswith("\ufeff") or "\r" in source or "\0" in source or not source.endswith("\n"):
        raise ValueError(f"expected UTF-8 source with LF newlines: {path}")
    return contents


def compose(root, unit, source, canonical_source):
    extension_path = unit.get("extension")
    if extension_path is None:
        return canonical_source, None
    layer, name = SOURCE_PATH.fullmatch(source).groups()
    if extension_path != (LOCK.parent / "extensions" / layer / (name + ".atto.inc")).as_posix():
        raise ValueError(f"invalid extension path for {source}: {extension_path}")
    if not canonical_source.endswith(b"\n" + MODULE_END):
        raise ValueError(f"{source}: module extension requires a final standalone end")
    extension = source_bytes(extension_path, local_path(root, extension_path).read_bytes())
    return canonical_source[:-len(MODULE_END)] + extension + MODULE_END, sha256(extension)


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate lock field: {key}")
        result[key] = value
    return result


def load_lock(root):
    lock = json.loads(local_path(root, LOCK).read_bytes(), object_pairs_hook=unique_object)
    if not isinstance(lock, dict) or set(lock) != {"version", "upstream", "units"}:
        raise ValueError("invalid shared stdlib lock")
    if type(lock["version"]) is not int or lock["version"] != 1 or not isinstance(lock["units"], list) or not lock["units"]:
        raise ValueError("expected a nonempty version 1 shared stdlib lock")
    return lock


def upstream_pin(lock, upstream, revision):
    if revision is not None:
        commit = git(upstream, "rev-parse", "--verify", "--end-of-options", revision + "^{commit}").decode().strip()
        tree = git(upstream, "rev-parse", "--verify", commit + "^{tree}").decode().strip()
        return {"commit": commit, "tree": tree}
    pin = lock["upstream"]
    if not isinstance(pin, dict) or set(pin) != {"commit", "tree"} or not all(
        isinstance(value, str) and GIT_HASH.fullmatch(value) for value in pin.values()
    ):
        raise ValueError("shared stdlib requires full upstream commit and tree hashes")
    if upstream is not None:
        commit = git(upstream, "rev-parse", "--verify", pin["commit"] + "^{commit}").decode().strip()
        if commit != pin["commit"]:
            raise ValueError("shared stdlib pin must identify a commit")
        tree = git(upstream, "rev-parse", "--verify", commit + "^{tree}").decode().strip()
        if tree != pin["tree"]:
            raise ValueError("shared stdlib upstream tree differs from the lock")
    return pin


def read_upstream_source(upstream, commit, source):
    entry = git(upstream, "ls-tree", "-z", commit, "--", source)
    metadata, separator, name = entry.rstrip(b"\0").partition(b"\t")
    fields = metadata.split()
    if not separator or name != source.encode("ascii") or len(fields) != 3 or fields[:2] != [b"100644", b"blob"]:
        raise ValueError(f"upstream library source must be a regular non-executable Git blob: {source}")
    return git(upstream, "cat-file", "blob", fields[2].decode("ascii"))


def process(root, upstream=None, revision=None):
    lock = load_lock(root)
    pin = upstream_pin(lock, upstream, revision)
    files = {}
    records = []
    outputs = set()
    sources = set()
    for unit in lock["units"]:
        if not isinstance(unit, dict) or not {"source", "output"} <= unit.keys():
            raise ValueError("invalid shared stdlib unit")
        allowed = {"source", "output", "extension", "source_sha256", "output_sha256", "extension_sha256", "variant_reason"}
        if unit.keys() - allowed:
            raise ValueError("unknown shared stdlib unit field")
        source, output = unit["source"], unit["output"]
        if not isinstance(source, str) or not SOURCE_PATH.fullmatch(source):
            raise ValueError(f"invalid upstream source path: {source}")
        if source in sources:
            raise ValueError(f"duplicate canonical module: {source}")
        sources.add(source)
        if output not in {source, source.replace("stdlib/", "library/", 1)} or output in outputs:
            raise ValueError(f"invalid or duplicate compiler source path: {output}")
        outputs.add(output)
        copy_path = local_path(root, UPSTREAM_COPIES / source)
        original = copy_path.read_bytes() if upstream is None else read_upstream_source(upstream, pin["commit"], source)
        canonical_source = source_bytes(source, original)
        output_path = local_path(root, output)
        record = {"source": source, "output": output, "source_sha256": sha256(canonical_source)}
        if "variant_reason" in unit:
            reason = unit["variant_reason"]
            if not isinstance(reason, str) or not reason.strip() or "extension" in unit:
                raise ValueError(f"{source}: a local variant needs a reason and has no extension")
            effective_source = source_bytes(output, output_path.read_bytes())
            record["variant_reason"] = reason
        else:
            if "extension" in unit and not isinstance(unit["extension"], str):
                raise ValueError(f"{source}: extension must be a path")
            effective_source, extension_hash = compose(root, unit, source, canonical_source)
            if extension_hash is not None:
                record.update(extension=unit["extension"], extension_sha256=extension_hash)
        record["output_sha256"] = sha256(effective_source)
        records.append(record)
        files[copy_path] = canonical_source
        files[output_path] = effective_source

    expected = {"version": 1, "upstream": pin, "units": records}
    if revision is None:
        if lock != expected:
            raise ValueError("shared stdlib lock does not match its inputs")
        for path, contents in files.items():
            if path.read_bytes() != contents:
                raise ValueError(f"shared library source is out of date: {path.relative_to(root)}")
    else:
        for path, contents in files.items():
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(contents)
        local_path(root, LOCK).write_text(json.dumps(expected, indent=2) + "\n", encoding="utf-8")

    print(f"ATTO_SHARED_STDLIB upstream_commit={pin['commit']} upstream_tree={pin['tree']}")
    for record in records:
        print(f"{record['output']} source_sha256={record['source_sha256']} output_sha256={record['output_sha256']}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compiler", type=Path, default=Path.cwd())
    commands = parser.add_subparsers(dest="command", required=True)
    sync = commands.add_parser("sync", help="copy from an explicit upstream Git commit or ref")
    sync.add_argument("--upstream", type=Path, required=True)
    sync.add_argument("--revision", required=True)
    check = commands.add_parser("check", help="compare the lock, vendored inputs and compiler sources")
    check.add_argument("--upstream", type=Path, help="also compare the pinned commit in this Git checkout")
    args = parser.parse_args()
    try:
        process(args.compiler.resolve(), args.upstream, getattr(args, "revision", None))
    except (OSError, ValueError, KeyError, TypeError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"shared stdlib: {error}\n")


if __name__ == "__main__":
    main()
