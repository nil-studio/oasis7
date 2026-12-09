#!/usr/bin/env python3
"""Copy the committed original Ring sources and restore pinned test vectors."""

import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import tarfile


DIRECTORY = Path('vendor/ring-0.17.14')
PIN_PATH = Path('scripts/ci-ring-0.17.14-originals.json')
PIN_SHA256 = 'a5da5028b83f4e0d5c88403607c8329cc02ad55d1a07401d1a209a799754dc46'


def git(root, *args):
    return subprocess.check_output(['git', *args], cwd=root)


def stage_archive(root, stage, pin):
    inputs = {}
    tree = git(root, 'ls-tree', '-rz', 'HEAD', '--', str(DIRECTORY), 'rust-toolchain.toml')
    for record in filter(None, tree.split(b'\0')):
        meta, raw_name = record.split(b'\t', 1)
        mode, kind, oid = meta.decode('ascii').split()
        path = Path(raw_name.decode())
        if mode != '100644' or kind != 'blob' or '..' in path.parts or path.is_absolute():
            raise SystemExit(f'Unexpected committed Ring input: {path}')
        if path != Path('rust-toolchain.toml'):
            path.relative_to(DIRECTORY)
        data = git(root, 'cat-file', 'blob', oid)
        inputs[path] = hashlib.sha256(data).hexdigest()
        destination = stage / path
        destination.parent.mkdir(parents=True, exist_ok=True)
        with destination.open('xb') as output:
            output.write(data)
    fingerprint = hashlib.sha256()
    paths = inputs.keys() - {Path('rust-toolchain.toml')}
    for path in sorted(paths, key=lambda path: path.as_posix()):
        fingerprint.update(f'{path.relative_to(DIRECTORY).as_posix()}\0{inputs[path]}\n'.encode())
    if (Path('rust-toolchain.toml') not in inputs
            or len(paths) != pin['archive_file_count']
            or fingerprint.hexdigest() != pin['archive_tree_sha256']):
        raise SystemExit('Committed Ring archive differs from the authenticated original')
    return inputs


def stage_fixtures(archive, package, pin):
    prefix = f"ring-{pin['fixtures_git_revision']}/"
    needed = pin['fixtures_sha256'].copy()
    with tarfile.open(archive) as source:
        for entry in source:
            if not entry.name.startswith(prefix):
                continue
            name = entry.name[len(prefix):]
            if name not in pin['fixtures_sha256']:
                continue
            if name not in needed or not entry.isfile() or entry.size > 8 * 1024 * 1024:
                raise SystemExit(f'Unexpected Ring test vector: {entry.name}')
            data = source.extractfile(entry).read()
            if hashlib.sha256(data).hexdigest() != needed.pop(name):
                raise SystemExit(f'Ring test vector SHA-256 mismatch: {name}')
            path = package / name
            path.parent.mkdir(parents=True, exist_ok=True)
            with path.open('xb') as output:
                output.write(data)
    if needed:
        raise SystemExit(f'Missing pinned Ring test vectors: {sorted(needed)}')


def prepare(root, stage):
    raw = (root / PIN_PATH).read_bytes()
    if hashlib.sha256(raw).hexdigest() != PIN_SHA256:
        raise SystemExit('Trusted Ring inventory SHA-256 mismatch')
    pin = json.loads(raw)
    inputs = stage_archive(root, stage, pin)
    archive = stage / 'upstream-test-vectors.tar.gz'
    revision = pin['fixtures_git_revision']
    subprocess.run([
        'curl', '--fail', '--silent', '--show-error', '--location', '--retry', '3',
        '--proto', '=https', '--proto-redir', '=https', '--max-time', '60',
        '--max-filesize', str(32 * 1024 * 1024), '--output', archive,
        f'https://codeload.github.com/briansmith/ring/tar.gz/{revision}',
    ], check=True)
    with archive.open('rb') as source:
        if hashlib.file_digest(source, 'sha256').hexdigest() != pin['fixtures_archive_sha256']:
            raise SystemExit('Upstream Ring fixture archive SHA-256 mismatch')
    stage_fixtures(archive, stage / DIRECTORY, pin)
    archive.unlink()
    expected = inputs | {DIRECTORY / name: digest for name, digest in pin['fixtures_sha256'].items()}
    actual = {path.relative_to(stage) for path in stage.rglob('*') if not path.is_dir()}
    if actual != expected.keys():
        raise SystemExit('Staged Ring path inventory differs from the pinned inputs')
    for path, digest in expected.items():
        staged = stage / path
        if staged.is_symlink() or hashlib.sha256(staged.read_bytes()).hexdigest() != digest:
            raise SystemExit(f'Staged Ring input differs from the pinned content: {path}')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path, help='an empty private temporary directory')
    args = parser.parse_args()
    stage = args.stage.resolve(strict=True)
    if not stage.is_dir() or any(stage.iterdir()):
        parser.error('stage must be an empty private temporary directory')
    prepare(Path(__file__).resolve().parents[1], stage)
