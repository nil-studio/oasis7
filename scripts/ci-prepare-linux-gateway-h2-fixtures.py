#!/usr/bin/env python3
"""Stage pinned h2 inputs, committed source changes, and upstream HPACK fixtures."""

import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import tarfile


DIRECTORY = Path('vendor/h2-0.4.15')
PIN_PATH = Path('scripts/ci-h2-0.4.15-originals.json')
PIN_SHA256 = '2554e7c99c20254480beeaa3249f9be8b053a6cc2798979f35dfd4316d37c443'
PROVENANCE = 'upstream-source-sha256.json'
PATCHES = 'local-patch-sha256.json'


def digest(path: Path) -> str:
    with path.open('rb') as source:
        return hashlib.file_digest(source, 'sha256').hexdigest()


def patchable(path: Path) -> bool:
    return len(path.parts) > 1 and path.parts[0] == 'src' and path.suffix == '.rs'


def strict_object(path: Path) -> dict:
    def unique(pairs):
        result = {}
        for key, value in pairs:
            if key in result:
                raise SystemExit(f'Duplicate h2 inventory key in {path}: {key}')
            result[key] = value
        return result

    value = json.loads(path.read_bytes(), object_pairs_hook=unique)
    if not isinstance(value, dict):
        raise SystemExit(f'Invalid h2 inventory: {path}')
    return value


def stage_candidate(root: Path, stage: Path, pin: dict) -> dict[Path, str]:
    def git(*args):
        return subprocess.check_output(['git', *args], cwd=root)

    toolchain = Path('rust-toolchain.toml')
    tree = git('ls-tree', '-rz', '--full-tree', 'HEAD', '--', str(DIRECTORY), str(toolchain))
    original = pin['files_sha256']
    committed = {}
    actual = {}
    for entry in filter(None, tree.split(b'\0')):
        metadata, raw_path = entry.split(b'\t', 1)
        mode, kind, blob = metadata.decode('ascii').split()
        path = Path(raw_path.decode())
        if (mode != '100644' or kind != 'blob' or path.is_absolute() or '..' in path.parts):
            raise SystemExit(f'Unexpected committed h2 input: {path}')
        if path != toolchain:
            relative = path.relative_to(DIRECTORY)
            name = relative.as_posix()
            if name not in original and name not in (PROVENANCE, PATCHES) and not patchable(relative):
                raise SystemExit(f'Unexpected committed h2 input: {path}')
        contents = git('cat-file', 'blob', blob)
        sha256 = hashlib.sha256(contents).hexdigest()
        destination = stage / path
        destination.parent.mkdir(parents=True, exist_ok=True)
        with destination.open('xb') as output:
            output.write(contents)
        committed[path] = sha256
        if path != toolchain:
            actual[name] = sha256
    if toolchain not in committed or PROVENANCE not in actual or 'src/lib.rs' not in actual:
        raise SystemExit('Committed h2 tree is missing required inputs')
    records = {PROVENANCE}
    if PATCHES in actual:
        records.add(PATCHES)
    provenance = strict_object(stage / DIRECTORY / PROVENANCE)
    unchanged = provenance.get('unchanged_files_sha256')
    patched = strict_object(stage / DIRECTORY / PATCHES) if PATCHES in actual else {}
    if not isinstance(unchanged, dict) or provenance != {
        'crate': pin['crate'],
        'version': pin['version'],
        'source': 'registry+https://github.com/rust-lang/crates.io-index',
        'crate_archive_sha256': pin['crate_archive_sha256'],
        'upstream_git_revision': pin['upstream_git_revision'],
        'unchanged_files_sha256': unchanged,
    }:
        raise SystemExit('Committed h2 provenance does not match the trusted inventory')
    if (not unchanged.keys().isdisjoint(patched)
            or actual.keys() != unchanged.keys() | patched.keys() | records
            or (PATCHES not in actual and unchanged != original)
            or any(not patchable(Path(name)) or original.get(name) == sha256
                   for name, sha256 in patched.items())
            or any(name not in unchanged for name in original if not patchable(Path(name)))):
        raise SystemExit('Committed h2 input inventory is incomplete or contains unqualified files')
    for name, sha256 in unchanged.items():
        if original.get(name) != sha256 or actual[name] != sha256:
            raise SystemExit(f'Committed h2 input differs from upstream: {DIRECTORY / name}')
    for name, sha256 in patched.items():
        if actual[name] != sha256:
            raise SystemExit(f'Committed h2 source differs from its local inventory: {DIRECTORY / name}')
    return committed


def stage_fixtures(stage: Path, pin: dict) -> None:
    revision = pin['upstream_git_revision']
    archive = stage / 'upstream.tar.gz'
    subprocess.run([
        'curl', '--fail', '--silent', '--show-error', '--location', '--retry', '3',
        '--proto', '=https', '--proto-redir', '=https', '--max-time', '60',
        '--output', archive,
        f'https://codeload.github.com/hyperium/h2/tar.gz/{revision}',
    ], check=True)
    if digest(archive) != pin['fixture_archive_sha256']:
        raise SystemExit('Upstream h2 fixture archive SHA-256 mismatch')

    prefix = f'h2-{revision}/fixtures/hpack/'
    fixture_dir = stage / DIRECTORY / 'fixtures/hpack'
    with tarfile.open(archive) as source:
        for entry in source:
            if not entry.name.startswith(prefix) or entry.isdir():
                continue
            relative = Path(entry.name.removeprefix(prefix))
            if not entry.isfile() or relative.is_absolute() or '..' in relative.parts:
                raise SystemExit(f'Unsafe h2 fixture entry: {entry.name}')
            if relative.suffix == '.rs':
                raise SystemExit(f'h2 fixture cannot introduce Rust source: {entry.name}')
            destination = fixture_dir / relative
            destination.parent.mkdir(parents=True, exist_ok=True)
            with destination.open('xb') as output, source.extractfile(entry) as fixture:
                output.write(fixture.read())
    if sum(1 for _ in fixture_dir.rglob('*.json')) != 414:
        raise SystemExit('Incomplete upstream h2 fixture inventory')


def prepare(stage: Path) -> None:
    root = Path(__file__).resolve().parents[1]
    raw = (root / PIN_PATH).read_bytes()
    if hashlib.sha256(raw).hexdigest() != PIN_SHA256:
        raise SystemExit('Trusted h2 inventory SHA-256 mismatch')
    pin = json.loads(raw)
    committed = stage_candidate(root, stage, pin)
    stage_fixtures(stage, pin)
    for path, expected in committed.items():
        staged = stage / path
        if staged.is_symlink() or digest(staged) != expected:
            raise SystemExit(f'Staged h2 input differs from its Git blob: {path}')
    sources = {path.relative_to(stage) for path in (stage / DIRECTORY).rglob('*.rs')}
    if sources != {path for path in committed if path.suffix == '.rs'}:
        raise SystemExit('Staged h2 source inventory differs from its Git tree')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path, help='an empty private temporary directory')
    args = parser.parse_args()
    stage = args.stage.resolve(strict=True)
    if not stage.is_dir() or any(stage.iterdir()):
        parser.error('stage must be an empty private temporary directory')
    prepare(stage)
