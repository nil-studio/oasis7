#!/usr/bin/env python3
"""Select which standalone vendored crate qualifications must run in rust_baseline.

Fail-closed: any missing/unverified plan, non-pr-fast execution profile, full
scope, local check, invalid git/event state, or shared toolchain/manifest edit
runs all three standalone qualifications (rustls, ring, h2).
"""
from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys

ALL_TARGETS = ('rustls', 'ring', 'h2')
SHA_RE = re.compile(r'[0-9a-f]{40}\Z')

SHARED_EXACT_PATHS = frozenset((
    'Cargo.toml',
    'Cargo.lock',
    'rust-toolchain.toml',
    '.cargo/config',
    '.cargo/config.toml',
    'scripts/ci-tests.sh',
    'scripts/ci-vendored-qualification-scope.py',
    '.github/workflows/rust.yml',
    '.github/workflows/rust-full.yml',
    'ci/workflows/rust.yml.tmpl',
    'ci/workflows/rust-full.yml.tmpl',
))

TARGET_PREFIXES = {
    'rustls': (
        'vendor/rustls-0.23.46/',
        'scripts/ci-prepare-linux-gateway-rustls-fixtures.py',
        'scripts/ci-rustls-0.23.46-',
    ),
    'ring': (
        'vendor/ring-0.17.14/',
        'scripts/ci-prepare-linux-gateway-ring-fixtures.py',
        'scripts/ci-ring-0.17.14-',
        'scripts/fixtures/gateway-ring-namespace/',
    ),
    'h2': (
        'vendor/h2-0.4.15/',
        'scripts/ci-prepare-linux-gateway-h2-fixtures.py',
        'scripts/ci-h2-0.4.15-',
    ),
}


def normalize_repo_path(path: str) -> str | None:
    if not isinstance(path, str) or any(0xDC80 <= ord(ch) <= 0xDCFF for ch in path):
        return None
    normalized = path.replace('\\', '/')
    if normalized.startswith('/') or '//' in normalized:
        return None
    while normalized.startswith('./'):
        normalized = normalized[2:]
    normalized = normalized.rstrip('/')
    if (
        not normalized
        or normalized in ('.', '..')
        or '/./' in f'/{normalized}/'
        or '/../' in f'/{normalized}/'
    ):
        return None
    return normalized


def select_targets_for_paths(plan: dict, changed_paths: list[str] | set[str]) -> tuple[str, ...]:
    if not isinstance(plan, dict):
        return ALL_TARGETS
    if plan.get('scope') != 'targeted':
        return ALL_TARGETS
    if plan.get('execution_profile') != 'pr-fast':
        return ALL_TARGETS
    if plan.get('test_policy_changed') is not False:
        return ALL_TARGETS
    if not changed_paths:
        return ALL_TARGETS

    selected: list[str] = []
    for raw_path in changed_paths:
        path = normalize_repo_path(raw_path)
        if path is None or path in SHARED_EXACT_PATHS:
            return ALL_TARGETS
        for target, prefixes in TARGET_PREFIXES.items():
            if target not in selected and any(
                path == prefix.rstrip('/') or path.startswith(prefix)
                for prefix in prefixes
            ):
                selected.append(target)
    return tuple(t for t in ALL_TARGETS if t in selected)


def _git_out(repo_root: Path, args: list[str]) -> bytes:
    return subprocess.check_output(['git', '-C', str(repo_root), *args], stderr=subprocess.DEVNULL)


def _is_ancestor(repo_root: Path, older: str, newer: str) -> bool:
    return (
        subprocess.run(
            ['git', '-C', str(repo_root), 'merge-base', '--is-ancestor', older, newer],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        ).returncode
        == 0
    )


def resolve_targets(plan_file: str | None, repo_root: Path, env: dict[str, str] | None = None) -> tuple[str, ...]:
    environ = os.environ if env is None else env
    if environ.get('OASIS7_LOCAL_CHECK') == '1':
        return ALL_TARGETS
    if environ.get('GITHUB_ACTIONS') != 'true' or environ.get('GITHUB_EVENT_NAME') != 'pull_request':
        return ALL_TARGETS
    if not plan_file:
        return ALL_TARGETS
    try:
        plan = json.loads(Path(plan_file).read_text(encoding='utf-8'))
    except (OSError, ValueError):
        return ALL_TARGETS
    if (
        not isinstance(plan, dict)
        or plan.get('scope') != 'targeted'
        or plan.get('execution_profile') != 'pr-fast'
        or plan.get('test_policy_changed') is not False
    ):
        return ALL_TARGETS

    base_ref = (environ.get('OASIS7_PRODUCT_DOC_BASE') or '').strip().lower()
    head_ref = (environ.get('OASIS7_PRODUCT_DOC_HEAD') or '').strip().lower()
    if not (SHA_RE.fullmatch(base_ref) and SHA_RE.fullmatch(head_ref)):
        return ALL_TARGETS

    event_path = environ.get('GITHUB_EVENT_PATH', '')
    if not event_path or not Path(event_path).is_file():
        return ALL_TARGETS
    try:
        event = json.loads(Path(event_path).read_text(encoding='utf-8'))
    except (OSError, ValueError):
        return ALL_TARGETS
    if not isinstance(event, dict):
        return ALL_TARGETS
    pr = event.get('pull_request')
    if not isinstance(pr, dict) or not isinstance(pr.get('head'), dict) or not isinstance(pr.get('base'), dict):
        return ALL_TARGETS
    pr_base = str(pr['base'].get('sha', '')).lower()
    source_ref = str(pr['head'].get('sha', '')).lower()
    if not (SHA_RE.fullmatch(pr_base) and SHA_RE.fullmatch(source_ref)):
        return ALL_TARGETS

    try:
        actual_head = _git_out(repo_root, ['rev-parse', '--verify', 'HEAD^{commit}']).decode('utf-8', errors='replace').strip().lower()
        if actual_head != head_ref:
            return ALL_TARGETS
        parents = _git_out(repo_root, ['show', '-s', '--format=%P', head_ref]).decode('utf-8', errors='replace').lower().split()
        if len(parents) != 2 or parents[1] != source_ref:
            return ALL_TARGETS
        target_ref = parents[0]
        if not (_is_ancestor(repo_root, base_ref, target_ref) and _is_ancestor(repo_root, pr_base, target_ref)):
            return ALL_TARGETS
        bases = _git_out(repo_root, ['merge-base', '--all', target_ref, source_ref]).decode('utf-8', errors='replace').lower().split()
        if len(bases) != 1 or not SHA_RE.fullmatch(bases[0]):
            return ALL_TARGETS
        source_base = bases[0]
        changed: set[str] = set()
        for query in (
            ['diff', '--name-only', '--no-renames', '-z', source_base, source_ref, '--'],
            ['diff', '--name-only', '--no-renames', '-z', target_ref, head_ref, '--'],
        ):
            raw_out = _git_out(repo_root, query)
            for entry in raw_out.split(b'\0'):
                if entry:
                    changed.add(entry.decode('utf-8', errors='surrogateescape'))
    except (OSError, subprocess.SubprocessError):
        return ALL_TARGETS

    return select_targets_for_paths(plan, changed)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description='Resolve required standalone vendored crate qualifications.')
    parser.add_argument('--plan-file', default='')
    parser.add_argument('--repo-root', required=True)
    args = parser.parse_args(argv)
    targets = resolve_targets(args.plan_file or None, Path(args.repo_root))
    print(' '.join(targets))
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
