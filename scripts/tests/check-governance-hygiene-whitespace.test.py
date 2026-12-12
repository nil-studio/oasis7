#!/usr/bin/env python3
"""Exercise the same Git check on a pinned archive and ordinary changes."""

import hashlib
import importlib.util
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch


SCRIPTS = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location(
    "git_diff_whitespace", SCRIPTS / "check-governance-hygiene-whitespace.py",
)
assert SPEC and SPEC.loader
CHECKER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CHECKER)


class CommitWhitespaceTests(unittest.TestCase):
    def setUp(self) -> None:
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.git("init", "-q")
        self.git("config", "user.email", "test@example.com")
        self.git("config", "user.name", "Test")
        self.git("config", "core.autocrlf", "false")
        self.git("config", "core.whitespace", "blank-at-eol,blank-at-eof,space-before-tab")
        self.archive = self.root / CHECKER.RING_DIRECTORY
        self.original = {"asm/main.S": b".text\t\n", "native.h": b"#define N 1\n\n"}
        fingerprint = hashlib.sha256()
        for path, data in sorted(self.original.items()):
            digest = hashlib.sha256(data).hexdigest()
            fingerprint.update(f"{path}\0{digest}\n".encode())
        pin = json.dumps(
            {"archive_file_count": len(self.original), "archive_tree_sha256": fingerprint.hexdigest()},
        ).encode()
        self.pin = self.root / CHECKER.RING_PIN
        self.pin.parent.mkdir(parents=True)
        self.pin.write_bytes(pin)
        self.pin_patch = patch.object(CHECKER, "RING_PIN_SHA256", hashlib.sha256(pin).hexdigest())
        self.pin_patch.start()
        self.addCleanup(self.pin_patch.stop)
        self.git("add", "-A")
        self.git("commit", "-qm", "pin")
        self.base = self.git("rev-parse", "HEAD").decode().strip()
        for path, data in self.original.items():
            file = self.archive / path
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(data)

    def git(self, *args: str) -> bytes:
        return subprocess.check_output(["git", *args], cwd=self.root)

    def commit(self, message: str) -> str:
        self.git("add", "-A")
        self.git("commit", "-qm", message)
        return self.git("rev-parse", "HEAD").decode().strip()

    def test_exact_import_passes_but_later_archive_edit_fails(self) -> None:
        head = self.commit("original import")
        with self.assertRaises(subprocess.CalledProcessError):
            self.git("diff", "--check", self.base, head)
        self.assertEqual(CHECKER.check(self.root, self.base, head), 0)
        (self.archive / "asm/main.S").write_bytes(b".globl foo\t\n")
        edited = self.commit("later local edit")
        self.assertNotEqual(CHECKER.check(self.root, head, edited), 0)

    def test_exact_import_does_not_hide_first_party_whitespace(self) -> None:
        (self.root / "new.rs").write_bytes(b"const VALUE: usize = 42; \n")
        head = self.commit("archive and first-party edit")
        self.assertTrue(CHECKER.is_pristine_ring_import(self.root, self.base, head))
        self.assertNotEqual(CHECKER.check(self.root, self.base, head), 0)

    def test_authentication_refuses_mutation_omission_and_mode_change(self) -> None:
        path = self.archive / "native.h"
        path.write_bytes(b"#define N 2\n\n")
        changed = self.commit("changed upstream byte")
        self.assertFalse(CHECKER.is_pristine_ring_import(self.root, self.base, changed))
        self.assertNotEqual(CHECKER.check(self.root, self.base, changed), 0)
        path.unlink()
        partial = self.commit("omitted input")
        self.assertFalse(CHECKER.is_pristine_ring_import(self.root, self.base, partial))
        relative = path.relative_to(self.root).as_posix()
        blob = self.git("rev-parse", f"{changed}:{relative}").decode().strip()
        self.git("update-index", "--add", "--cacheinfo", f"120000,{blob},{relative}")
        self.git("commit", "-qm", "substituted symlink")
        substitute = self.git("rev-parse", "HEAD").decode().strip()
        self.assertFalse(CHECKER.is_pristine_ring_import(self.root, self.base, substitute))

    def test_candidate_cannot_replace_the_pin(self) -> None:
        self.pin.write_bytes(self.pin.read_bytes() + b"\n")
        head = self.commit("archive and replaced pin")
        self.assertFalse(CHECKER.is_pristine_ring_import(self.root, self.base, head))
        self.assertNotEqual(CHECKER.check(self.root, self.base, head), 0)


if __name__ == "__main__":
    unittest.main()
