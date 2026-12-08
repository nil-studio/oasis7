#!/usr/bin/env python3
"""Check every root Cargo workspace member, without traversing path dependencies."""

import argparse
import json
import os
from pathlib import Path
import subprocess


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--repo-root', type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument('--toolchain')
    args = parser.parse_args()
    repo = args.repo_root.resolve()
    cargo = ['cargo', *([f'+{args.toolchain}'] if args.toolchain else [])]
    manifest = ['--manifest-path', str(repo / 'Cargo.toml')]
    env = dict(os.environ)
    env.pop('RUSTC_WRAPPER', None)
    metadata = subprocess.run(
        [*cargo, 'metadata', *manifest, '--no-deps', '--format-version', '1', '--locked'],
        cwd=repo, env=env, stdout=subprocess.PIPE, text=True, check=False,
    )
    if metadata.returncode:
        return metadata.returncode

    workspace = json.loads(metadata.stdout)
    packages = {package['id']: package['name'] for package in workspace['packages']}
    members = sorted(packages[member] for member in workspace['workspace_members'])
    if not members:
        parser.error('Cargo did not report any workspace members')
    fmt = [*cargo, 'fmt', *manifest]
    for member in members:
        fmt.extend(('--package', member))
    return subprocess.run([*fmt, '--', '--check'], cwd=repo, env=env, check=False).returncode


if __name__ == '__main__':
    raise SystemExit(main())
