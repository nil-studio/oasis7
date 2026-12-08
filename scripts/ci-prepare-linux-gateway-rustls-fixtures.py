#!/usr/bin/env python3
"""Stage the exact vendored Rustls source and its pinned upstream test inputs."""

import argparse
import hashlib
import shutil
import subprocess
from pathlib import Path


REVISION = 'f04804fa13341a9b1dc02b5d1dd8a746f2c4b7fb'
ARCHIVE_SHA256 = '4cfdec250d939cd129036024cd62cc47143939a2ec596f9d6de1f69dd9cf9ae8'
VENDOR_DIRECTORY = Path('vendor/rustls-0.23.46')
FIXTURES = {
    'rustls/src/testdata': VENDOR_DIRECTORY / 'src/testdata',
    'test-ca': Path('vendor/test-ca'),
    'fuzz/corpus/message': Path('vendor/fuzz/corpus/message'),
}


def stage_candidate(stage: Path) -> None:
    repo_root = Path(__file__).resolve().parents[1]
    tree = subprocess.check_output(
        ['git', 'ls-tree', '-rz', '--full-tree', 'HEAD', '--', str(VENDOR_DIRECTORY), 'rust-toolchain.toml'],
        cwd=repo_root,
    )
    # Read the committed blobs directly. Git archive export attributes must
    # never substitute or omit a file whitelisted by the selector.
    for entry in tree.rstrip(b'\0').split(b'\0'):
        metadata, filename = entry.split(b'\t', 1)
        mode, kind, blob = metadata.decode('ascii').split()
        path = Path(filename.decode('utf-8'))
        if kind != 'blob' or mode not in ('100644', '100755') or '..' in path.parts or path.is_absolute():
            raise SystemExit(f'Invalid Rustls test source entry: {path}')
        destination = stage / path
        destination.parent.mkdir(parents=True, exist_ok=True)
        with destination.open('xb') as output:
            subprocess.run(['git', 'cat-file', 'blob', blob], cwd=repo_root, stdout=output, check=True)


def prepare(stage: Path) -> None:
    stage_candidate(stage)
    upstream_archive = stage / 'upstream.tar.gz'
    subprocess.run(
        [
            'curl', '--fail', '--silent', '--show-error', '--location', '--retry', '3',
            '--proto', '=https', '--proto-redir', '=https', '--max-time', '60',
            '--output', upstream_archive,
            f'https://codeload.github.com/rustls/rustls/tar.gz/{REVISION}',
        ],
        check=True,
    )
    with upstream_archive.open('rb') as archive:
        if hashlib.file_digest(archive, 'sha256').hexdigest() != ARCHIVE_SHA256:
            raise SystemExit('Rustls test fixture archive SHA-256 digest mismatch')

    prefix = f'rustls-{REVISION}'
    fixture_paths = [f'{prefix}/{name}' for name in FIXTURES]
    subprocess.run(['tar', '-xzf', upstream_archive, '-C', stage, *fixture_paths], check=True)
    for source, destination in FIXTURES.items():
        shutil.copytree(stage / prefix / source, stage / destination)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path, help='an empty private temporary directory')
    args = parser.parse_args()
    stage = args.stage.resolve(strict=True)
    if not stage.is_dir() or any(stage.iterdir()):
        parser.error('stage must be an empty private temporary directory')
    prepare(stage)
