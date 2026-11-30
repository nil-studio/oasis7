#!/usr/bin/env python3
"""Exercise distribution integrity and the bounded source extraction boundary."""
import gzip
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location('package_prepare', HERE / 'prepare.py')
prepare = importlib.util.module_from_spec(spec)
spec.loader.exec_module(prepare)


def pin(name, data):
    return dict(filename=name, size=len(data), sha256=hashlib.sha256(data).hexdigest())


class Prepare(unittest.TestCase):
    def test_manifest_rejects_changed_inventory_url_version_and_bounds(self):
        rows = prepare.records()
        for change in ('duplicate', 'version', 'url', 'size', 'sha256'):
            invalid = json.loads(json.dumps(rows))
            if change == 'duplicate':
                invalid[1] = invalid[0]
            else:
                invalid[0][change] = dict(version='latest', url='https://example.com/a.whl',
                                          size=True, sha256='x' * 64)[change]
            with tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary).resolve()
                (root / 'artifacts.json').write_text(json.dumps(invalid))
                with patch.object(prepare, '__file__', str(root / 'prepare.py')):
                    with self.assertRaises(ValueError):
                        prepare.records()

    def test_regular_download_hash_and_size_are_required(self):
        data = b'exact verified bytes'
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            (root / 'file').write_bytes(data)
            row = pin('file', data)
            self.assertEqual(prepare.verified(root, row), data)
            for altered in (dict(row, size=len(data) - 1), dict(row, sha256='0' * 64)):
                with self.assertRaises(ValueError):
                    prepare.verified(root, altered)
            (root / 'alias').symlink_to(root / 'file')
            with self.assertRaises(OSError):
                prepare.verified(root, dict(row, filename='alias'))
            os.mkfifo(root / 'fifo')
            with self.assertRaises(ValueError):
                prepare.verified(root, dict(row, filename='fifo'))

    def test_corrupt_wheel_cannot_start_installer(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            row = pin('fixture.whl', b'correct')
            (root / 'fixture.whl').write_bytes(b'incorrect')
            with patch.object(prepare, 'records', return_value=[row]), patch.object(prepare.subprocess, 'run') as run:
                with self.assertRaises(ValueError):
                    prepare.install_python(root, root / 'venv')
                run.assert_not_called()

    def test_installer_never_resolves_or_uses_indexes(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            row = dict(pin('fixture.whl', b'correct'), package='fixture', version='1.0.0')
            (root / 'fixture.whl').write_bytes(b'correct')
            with patch.object(prepare, 'records', return_value=[row]), patch.object(prepare.subprocess, 'run') as run:
                prepare.install_python(root, root / 'venv')
            command = run.call_args_list[1].args[0]
            for value in ('--isolated', '--no-index', '--no-deps', '--require-hashes'):
                self.assertIn(value, command)
            self.assertEqual((root / 'python-requirements.lock').read_text(),
                             'fixture==1.0.0 --hash=sha256:' + row['sha256'] + '\n')

    def archive(self, *, bad=None):
        stream = io.BytesIO()
        files = {
            'Cargo.toml': '[package]\nname="worker-build"\nversion="0.7.5"\n',
            'Cargo.lock': 'version=3\n[[package]]\nname="worker-build"\nversion="0.7.5"\n',
            'src/main.rs': 'fn main() {}\n',
        }
        if bad == 'registry':
            files['Cargo.lock'] += ('[[package]]\nname="bad"\nversion="1.0.0"\n'
                                    'source="git+https://example.invalid/bad"\n')
        if bad == 'package':
            files['Cargo.toml'] = files['Cargo.toml'].replace('worker-build', 'other')
        with tarfile.open(fileobj=stream, mode='w:gz') as archive:
            for name, body in files.items():
                data = body.encode(); member = tarfile.TarInfo('worker-build-0.7.5/' + name)
                member.size = len(data); archive.addfile(member, io.BytesIO(data))
            if bad in ('symlink', 'escape', 'duplicate', 'pax'):
                member = tarfile.TarInfo('worker-build-0.7.5/' + ('../outside' if bad == 'escape' else 'other'))
                if bad == 'duplicate':
                    member.name = 'worker-build-0.7.5/Cargo.toml'
                if bad == 'symlink':
                    member.type = tarfile.SYMTYPE; member.linkname = '/tmp/outside'
                if bad == 'pax':
                    member.pax_headers = {'comment': 'unreviewed extension'}
                archive.addfile(member, io.BytesIO())
        return stream.getvalue()

    def test_real_source_archive_is_extracted_only_after_validation(self):
        for bad in (None, 'registry', 'package', 'symlink', 'escape', 'duplicate', 'pax'):
            with self.subTest(bad=bad), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary).resolve(); data = self.archive(bad=bad)
                row = pin('worker-build-0.7.5.crate', data)
                (root / row['filename']).write_bytes(data)
                with patch.object(prepare, 'records', return_value=[row]):
                    if bad:
                        with self.assertRaises(ValueError):
                            prepare.extract_worker(root, root / 'output')
                        self.assertFalse((root / 'output').exists())
                    else:
                        prepare.extract_worker(root, root / 'output')
                        self.assertEqual((root / 'output/src/main.rs').read_text(), 'fn main() {}\n')

    def test_compressed_source_expansion_is_bounded(self):
        data = gzip.compress(b'x' * (2 * 1024 * 1024 + 1))
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve(); row = pin('worker-build-0.7.5.crate', data)
            (root / row['filename']).write_bytes(data)
            with patch.object(prepare, 'records', return_value=[row]), self.assertRaisesRegex(ValueError, 'expansion'):
                prepare.extract_worker(root, root / 'output')
            self.assertFalse((root / 'output').exists())


if __name__ == '__main__':
    unittest.main()
