#!/usr/bin/env python3
"""Apply Git's committed whitespace check with authenticated Ring import handling."""

import argparse
import hashlib
import json
from pathlib import Path
import subprocess


RING_DIRECTORY = "vendor/ring-0.17.14"
RING_PIN = "scripts/ci-ring-0.17.14-originals.json"
RING_PIN_SHA256 = "a5da5028b83f4e0d5c88403607c8329cc02ad55d1a07401d1a209a799754dc46"


def git(root: Path, *args: str) -> bytes:
    return subprocess.check_output(["git", *args], cwd=root)


def is_pristine_ring_import(root: Path, base: str, head: str) -> bool:
    if git(root, "ls-tree", base, "--", RING_DIRECTORY):
        return False
    tree = git(root, "ls-tree", "-rz", head, "--", RING_DIRECTORY)
    if not tree:
        return False
    raw_pin = git(root, "show", f"{head}:{RING_PIN}")
    if hashlib.sha256(raw_pin).hexdigest() != RING_PIN_SHA256:
        return False
    pin = json.loads(raw_pin)
    records = tree.rstrip(b"\0").split(b"\0")
    if len(records) != pin["archive_file_count"]:
        return False
    prefix = RING_DIRECTORY.encode() + b"/"
    fingerprint = hashlib.sha256()
    entries = [record.split(b"\t", 1) for record in records]
    for metadata, path in sorted(entries, key=lambda entry: entry[1]):
        mode, kind, oid = metadata.split()
        if mode != b"100644" or kind != b"blob" or not path.startswith(prefix):
            return False
        digest = hashlib.sha256(git(root, "cat-file", "blob", oid.decode("ascii")))
        fingerprint.update(path.removeprefix(prefix) + b"\0" + digest.hexdigest().encode() + b"\n")
    return fingerprint.hexdigest() == pin["archive_tree_sha256"]


def check(root: Path, base_ref: str, head_ref: str) -> int:
    base, head = (
        git(root, "rev-parse", "--verify", "--end-of-options", f"{ref}^{{commit}}").decode().strip()
        for ref in (base_ref, head_ref)
    )
    pathspec = []
    if is_pristine_ring_import(root, base, head):
        pathspec = ["--", f":(top,literal,exclude){RING_DIRECTORY}"]
    return subprocess.run(
        ["git", "diff", "--check", base, head, *pathspec], cwd=root, check=False,
    ).returncode


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base")
    parser.add_argument("head")
    args = parser.parse_args()
    return check(Path.cwd(), args.base, args.head)


if __name__ == "__main__":
    raise SystemExit(main())
