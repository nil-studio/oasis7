#!/usr/bin/env python3
"""Verify and hydrate the canonical builtin WASM closure for the trusted full test job."""
import argparse
import hashlib
from importlib import import_module
from io import BytesIO
import json
import os
from pathlib import Path
import re
import subprocess
import tarfile
import tempfile

handoff = import_module('ci-trusted-full-provider')
baseline = import_module('package-release-runtime-sync-container')

SEAL = 'builtin-handoff.json'
MODE = 0o644
MAX_MODULE_BYTES = 16 * 1024 * 1024
MAX_MODULES = 37


def module_paths(source):
    approved = baseline.source_contract(source)['approved']
    if len(approved) != MAX_MODULES or any(
            not re.fullmatch(r'm[145]\.[a-z0-9._-]+', module) for module in approved):
        raise ValueError('invalid trusted builtin inventory')
    return {f'{module}.wasm': expected for module, expected in sorted(approved.items())}


def seal(expected, run, attempt, modules):
    return {
        'schema': 1, 'run_id': handoff.positive(run), 'producer_attempt': handoff.positive(attempt),
        'modules': modules, **expected,
    }


def build(root, source, run, attempt, archive):
    expected = handoff.identity(root, source)
    subprocess.run(['bash', 'scripts/package-runtime-sync-check.sh', source], cwd=root, check=True)
    report = handoff.load_json(root / '.tmp/release_gate_runtime_sync/current-source-freshness.json')
    metadata = Path(report['metadata_dir'])
    if (metadata.parent != root / '.tmp' or not metadata.name.startswith('runtime-sync-current.')
            or metadata.resolve(strict=True) != metadata or not metadata.is_dir()):
        raise ValueError('invalid builtin material output location')
    modules = module_paths(source)
    if (report.get('source') != source or report.get('purpose') != 'current-source-freshness'
            or report.get('native_candidate_checks') != ['m1', 'm4', 'm5']
            or report.get('approved_active_hashes_match') is not True
            or report.get('release_identity_generated') is not False
            or {name + '.wasm': value for name, value in report['module_hashes'].items()} != modules
            or handoff.identity(root, source) != expected):
        raise ValueError('builtin material does not establish the approved current source')
    payload = (json.dumps(seal(expected, run, attempt, modules), sort_keys=True) + '\n').encode()
    with archive.open('xb') as output, tarfile.open(fileobj=output, mode='w', format=tarfile.USTAR_FORMAT) as writer:
        member = tarfile.TarInfo(SEAL)
        member.mode = MODE
        member.size = len(payload)
        writer.addfile(member, BytesIO(payload))
        remaining = handoff.MAX_ARCHIVE_BYTES - 1024 * 1024
        for name, sha in modules.items():
            with handoff.verified_file(metadata / name, min(remaining, MAX_MODULE_BYTES)) as material:
                body = material.read(MAX_MODULE_BYTES + 1)
            if len(body) > min(remaining, MAX_MODULE_BYTES) or hashlib.sha256(body).hexdigest() != sha:
                raise ValueError(f'builtin material hash mismatch: {name}')
            member = tarfile.TarInfo(name)
            member.mode = MODE
            member.size = len(body)
            writer.addfile(member, BytesIO(body))
            remaining -= len(body)


def consume(root, archive, target, source, run, current_attempt, producer_attempt, artifact_id, sha):
    handoff.positive(artifact_id)
    if handoff.positive(producer_attempt) > handoff.positive(current_attempt):
        raise ValueError('builtin materials came from a future attempt')
    expected = handoff.identity(root, source)
    modules = module_paths(source)
    if any(path.is_symlink() for path in target.parents):
        raise ValueError('builtin import has a symlink ancestor')
    if target.name in ('', '..'):
        raise ValueError('invalid builtin staging path')
    try:
        target.mkdir(mode=0o700)
    except FileExistsError:
        if target.is_symlink() or not target.is_dir():
            raise ValueError('invalid builtin staging path')
        # A previous import may still be present. Never reuse or clean it.
        with tempfile.TemporaryDirectory(dir=target.parent, prefix=target.name + '-') as staging:
            hydrate(root, archive, Path(staging), sha, expected, run, producer_attempt, modules, source)
    else:
        # Keep the verified manifest at its original location on a cold import.
        hydrate(root, archive, target, sha, expected, run, producer_attempt, modules, source)


def hydrate(root, archive, target, sha, expected, run, producer_attempt, modules, source):
    modes = handoff.extract(archive, target, sha, max_members=MAX_MODULES + 1)
    if modes != dict.fromkeys([SEAL, *modules], MODE):
        raise ValueError('builtin material inventory or mode mismatch')
    if handoff.load_json(target / SEAL) != seal(expected, run, producer_attempt, modules):
        raise ValueError('builtin material source, tree, run, attempt or approved hash mismatch')
    for name, expected_sha in modules.items():
        with handoff.verified_file(target / name, MAX_MODULE_BYTES) as module:
            if hashlib.file_digest(module, 'sha256').hexdigest() != expected_sha:
                raise ValueError(f'builtin material hash mismatch: {name}')

    # Generate only the finite input list for the existing DistFS hydrator.
    # The checked-out historical and active release manifests remain unchanged.
    manifest = target / 'verified.sha256'
    with manifest.open('x', encoding='utf-8') as output:
        for name, expected_sha in modules.items():
            output.write(f'{name.removesuffix(".wasm")} {expected_sha}\n')
    distfs = root / '.distfs/builtin_wasm'
    if any(path.is_symlink() for path in (distfs, distfs.parent)):
        raise ValueError('builtin DistFS destination has a symlink component')
    distfs.parent.mkdir(exist_ok=True)
    distfs.mkdir()
    subprocess.run([
        'env', '-u', 'RUSTC_WRAPPER', 'cargo', 'run', '--quiet', '--locked',
        '-p', 'oasis7_wasm_materializer', '--bin', 'hydrate_builtin_wasm', '--',
        '--root', str(distfs), '--manifest', str(manifest), '--built-dir', str(target),
    ], cwd=root, check=True)
    print(f'verified_builtin_materials={len(modules)} source={source}', flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('operation', choices=('build', 'consume'))
    for field in ('root', 'archive'):
        parser.add_argument('--' + field, required=True, type=Path)
    for field in ('source', 'run-id', 'attempt'):
        parser.add_argument('--' + field, required=True)
    parser.add_argument('--target', type=Path)
    parser.add_argument('--producer-attempt')
    parser.add_argument('--artifact-id')
    parser.add_argument('--sha256')
    parser.add_argument('--candidate', action='store_true')
    args = parser.parse_args()
    if args.operation == 'build':
        build(args.root, args.source, args.run_id, args.attempt, args.archive)
        return
    if args.candidate:
        handoff.candidate_consumer(os.environ)
    else:
        handoff.trusted_consumer(os.environ, args.source)
    if ((os.getuid(), os.getgid()) != (1001, 1001) or args.run_id != os.environ.get('GITHUB_RUN_ID')
            or args.attempt != os.environ.get('GITHUB_RUN_ATTEMPT')):
        raise ValueError('builtin material consumer requires the current trusted Linux runner')
    consume(args.root, args.archive, args.target, args.source, args.run_id, args.attempt,
            args.producer_attempt, args.artifact_id, args.sha256)


if __name__ == '__main__':
    try:
        main()
    except (ValueError, OSError, subprocess.SubprocessError, tarfile.TarError, KeyError, TypeError) as error:
        raise SystemExit(f'Builtin handoff rejected: {error}') from error
