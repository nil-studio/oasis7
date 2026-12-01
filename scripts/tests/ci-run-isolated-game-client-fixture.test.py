#!/usr/bin/env python3
"""Contract tests for the isolated Linux support artifact handoff."""

import hashlib
import importlib.util
import io
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest

SPEC = importlib.util.spec_from_file_location('support_image', Path(__file__).resolve().parents[1] / 'ci-run-isolated-game-client-fixture.py')
SUPPORT = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(SUPPORT)


class IsolatedGameClientFixture(unittest.TestCase):
    def test_staging_checks_image_executable_and_intermediate_directories(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            target = root / 'target'
            debug = target / 'debug'
            debug.mkdir(parents=True)
            binary = debug / SUPPORT.ELF
            expected = b'\x7fELF\x02\x01\x01' + bytes(9) + b'\x03\x00\x3e\x00' + bytes(64)
            binary.write_bytes(expected)
            binary.chmod(0o755)
            with tempfile.TemporaryFile() as staged:
                digest, size = SUPPORT.copy_executable(root, staged, owner=os.getuid())
                self.assertEqual((digest, size), (hashlib.sha256(expected).hexdigest(), len(expected)))
                self.assertEqual(staged.read(), expected)
            with tempfile.TemporaryFile() as staged, self.assertRaises(ValueError):
                SUPPORT.copy_executable(root, staged, owner=os.getuid() + 1)
            binary.chmod(0o775)
            with tempfile.TemporaryFile() as staged, self.assertRaises(ValueError):
                SUPPORT.copy_executable(root, staged, owner=os.getuid())
            binary.chmod(0o755)
            binary.write_bytes(b'not ELF')
            with tempfile.TemporaryFile() as staged, self.assertRaisesRegex(ValueError, 'x86-64'):
                SUPPORT.copy_executable(root, staged, owner=os.getuid())
            debug.rename(target / 'inside')
            debug.symlink_to(target / 'inside')
            with tempfile.TemporaryFile() as staged, self.assertRaises(OSError):
                SUPPORT.copy_executable(root, staged, owner=os.getuid())

    def test_fixed_child_has_no_host_mounts_or_environment(self):
        command = SUPPORT.fixture_command('example', '1' * 64, '2' * 64)
        self.assertIn('--network=none', command)
        self.assertIn('--read-only', command)
        self.assertIn('--security-opt=no-new-privileges', command)
        self.assertIn('--cap-drop=ALL', command)
        self.assertEqual({item for item in command if item.startswith('--cap-add=')},
                         {'--cap-add=SETUID', '--cap-add=SETGID', '--cap-add=KILL'})
        self.assertFalse(any(item.startswith(('--mount', '--volume', '--env', '--privileged')) for item in command))
        self.assertIn("'--signal=TERM', '--kill-after=5s', '60s'", SUPPORT.RECEIVE)

    def test_real_stream_receiver_validates_exact_members_before_exec(self):
        original = [('fixture.py', b'fixture'), (SUPPORT.ELF, b'ELF fixture')]
        expected = [hashlib.sha256(contents).hexdigest() for _, contents in original]
        # Replace only execv at the process boundary. The receiver still runs
        # from stdin with its actual stream parsing and byte checks.
        driver = """import os, sys
def check_exec(executable, argv):
    assert executable == '/usr/bin/timeout'
    assert argv[:4] == ['timeout','--signal=TERM','--kill-after=5s','60s']
    print('original fixture invoked')
os.execv = check_exec
program = sys.argv.pop(1)
exec(program)
"""
        for pairs, success in (
                (original, True), (original[:1], False), (list(reversed(original)), False),
                (original + [('extra', b'data')], False),
                ([('fixture.py', b'corrupt'), original[1]], False),
                ([('../fixture.py', original[0][1]), original[1]], False)):
            with self.subTest(pairs=pairs):
                data = io.BytesIO()
                with tarfile.open(fileobj=data, mode='w') as archive:
                    for name, content in pairs:
                        entry = tarfile.TarInfo(name)
                        entry.size = len(content)
                        archive.addfile(entry, io.BytesIO(content))
                result = subprocess.run([sys.executable, '-I', '-c', driver, SUPPORT.RECEIVE, *expected],
                                        input=data.getvalue(), capture_output=True)
                self.assertEqual(result.returncode == 0, success, result.stderr)
                self.assertEqual(b'original fixture invoked' in result.stdout, success)


if __name__ == '__main__':
    unittest.main()
