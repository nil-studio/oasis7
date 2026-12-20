#!/usr/bin/env python3
"""Capacity policy shared by trusted workspace-cache producers.

Trace refs: O7-REQ-d9292810-5229-417f-9fc8-262ee04759c7.
"""
import importlib.util
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

MAIN_REF = 'refs/heads/main'
DEPENDENCY_ROTATION_HEADROOM_BYTES = 5 * 1024 ** 3 // 2
FORMAL_V2 = r'formal-workspace-v2-ubuntu24-(?:X64|ARM64)-\d+\.\d+\.\d+-nightly-\d{4}-\d{2}-\d{2}-[0-9a-f]{64}-[0-9a-f]{40}'
SOURCE_SUFFIX = r'[0-9a-f]{64}-[0-9a-f]{40}'
FAMILIES = {
    'formal': {'current_pattern': re.compile(r'formal-workspace-v3-' + SOURCE_SUFFIX + r'\Z', re.ASCII),
               'managed_pattern': re.compile(r'(?:' + FORMAL_V2 + r'|formal-workspace-v3-' + SOURCE_SUFFIX + r')\Z', re.ASCII),
               'max_upload_bytes': 1024 ** 3, 'staging_bytes': 8 * 1024 ** 3, 'keep_generations': 2},
    'formal-debug': {'current_pattern': re.compile(r'formal-debug-workspace-v1-' + SOURCE_SUFFIX + r'\Z', re.ASCII),
                     'managed_pattern': re.compile(r'formal-debug-workspace-v1-' + SOURCE_SUFFIX + r'\Z', re.ASCII),
                     'max_upload_bytes': 768 * 1024 ** 2, 'staging_bytes': 6 * 1024 ** 3, 'keep_generations': 2},
    'formal-endpoint': {'current_pattern': re.compile(r'formal-endpoint-workspace-v1-' + SOURCE_SUFFIX + r'\Z', re.ASCII),
                        'managed_pattern': re.compile(r'formal-endpoint-workspace-v1-' + SOURCE_SUFFIX + r'\Z', re.ASCII),
                        'max_upload_bytes': 256 * 1024 ** 2, 'staging_bytes': 2 * 1024 ** 3, 'keep_generations': 2},
    'ordinary': {'current_pattern': re.compile(r'ordinary-workspace-v2-[0-9a-f]{64}-' + SOURCE_SUFFIX + r'\Z', re.ASCII),
                 'managed_pattern': re.compile(r'ordinary-workspace-(?:v1-|v2-[0-9a-f]{64}-)' + SOURCE_SUFFIX + r'\Z', re.ASCII),
                 'max_upload_bytes': 5 * 1024 ** 3 // 4, 'staging_bytes': 8 * 1024 ** 3, 'keep_generations': 2},
    'ecs': {'current_pattern': re.compile(r'ecs-workspace-v2-' + SOURCE_SUFFIX + r'\Z', re.ASCII),
            'managed_pattern': re.compile(r'ecs-workspace-v[12]-' + SOURCE_SUFFIX + r'\Z', re.ASCII),
            'max_upload_bytes': 3 * 1024 ** 3 // 2, 'staging_bytes': 6 * 1024 ** 3, 'keep_generations': 2},
}
for _spec in FAMILIES.values():
    _spec['max_bytes'] = _spec['keep_generations'] * _spec['max_upload_bytes']
    _spec['rotation_bytes'] = (_spec['keep_generations'] + 1) * _spec['max_upload_bytes']
FAMILIES['ecs']['migration_bytes'] = 4 * FAMILIES['ecs']['max_upload_bytes']

_REPO_ROOT = Path(__file__).resolve().parent.parent
_SUBPROCESS_RUN = subprocess.run
_BIN_CACHE = Path(os.environ['OASIS7_CI_BIN']) if os.environ.get('OASIS7_CI_BIN') and Path(os.environ['OASIS7_CI_BIN']).is_file() else None
_POL_SPEC = importlib.util.spec_from_file_location('_ws_cache_pol', _REPO_ROOT / 'scripts/governance/ci_gate/workspace_cache_policy.py')
_POL_MOD = importlib.util.module_from_spec(_POL_SPEC)
_POL_SPEC.loader.exec_module(_POL_MOD)


def _oasis7_ci_bin() -> Path:
    global _BIN_CACHE
    env_bin = os.environ.get('OASIS7_CI_BIN')
    if env_bin and Path(env_bin).is_file():
        return Path(env_bin)
    if _BIN_CACHE is not None and _BIN_CACHE.is_file():
        return _BIN_CACHE
    for cand in (*(Path(f'/opt/oasis7-ci/{v}/bin/oasis7-ci') for v in ('1.5.0', '1.4.0', '1.3.0')),
                 _REPO_ROOT / 'tools/oasis7-ci/target/release/oasis7-ci',
                 _REPO_ROOT / 'tools/oasis7-ci/target/debug/oasis7-ci'):
        if cand.is_file():
            _BIN_CACHE = cand
            return cand
    _SUBPROCESS_RUN(['cargo', 'build', '--manifest-path', str(_REPO_ROOT / 'tools/oasis7-ci/Cargo.toml'),
                     '--target-dir', str(_REPO_ROOT / 'tools/oasis7-ci/target'),
                     '--locked', '--offline'], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    _BIN_CACHE = _REPO_ROOT / 'tools/oasis7-ci/target/debug/oasis7-ci'
    return _BIN_CACHE


def invoke_workspace_cache(subcmd: str, args: list[str], *, td: Path, policy_overrides: dict | None = None) -> dict:
    families = {
        name: {'max_upload_bytes': s['max_upload_bytes'], 'staging_bytes': s['staging_bytes'], 'keep_generations': s['keep_generations'],
               **({'migration_generations': s['migration_bytes'] // s['max_upload_bytes']} if 'migration_bytes' in s else {})}
        for name, s in FAMILIES.items()
    }
    doc = dict(_POL_MOD.WORKSPACE_CACHE_POLICY, main_ref=MAIN_REF, families=families,
               dependency_rotation_headroom_bytes=DEPENDENCY_ROTATION_HEADROOM_BYTES, **(policy_overrides or {}))
    pol_p = td / 'policy.json'
    pol_p.write_text(json.dumps(doc), encoding='utf-8')
    proc = _SUBPROCESS_RUN([str(_oasis7_ci_bin()), 'workspace-cache', subcmd, '--policy', str(pol_p), *args], capture_output=True, text=True)
    if proc.returncode != 0:
        raise ValueError((proc.stderr or proc.stdout or f'workspace-cache {subcmd} failed').strip().removeprefix('ci-workspace-cache: '))
    return json.loads(proc.stdout)


def ordinary_slot(limit):
    return min(FAMILIES['ordinary']['max_upload_bytes'], limit // 10)


def family_for_key(key):
    return next((name for name, spec in FAMILIES.items() if isinstance(key, str) and spec['managed_pattern'].fullmatch(key)), None)


def is_current_key(key):
    name = family_for_key(key)
    return bool(name and FAMILIES[name]['current_pattern'].fullmatch(key))


def quota_bytes(value):
    limit = value.get('max_cache_size_gb') if isinstance(value, dict) else None
    if type(limit) is not int or limit <= 0:
        raise ValueError('repository cache quota unavailable or invalid')
    return limit * 1000 ** 3


def configured_budget(value):
    if value in (None, ''):
        return None
    if not isinstance(value, str) or not re.fullmatch(r'[1-9][0-9]{0,18}', value, re.ASCII):
        raise ValueError('configured repository budget must be positive decimal bytes')
    return int(value)


def capacity_context(maintenance, api, budget, report):
    if budget is not None and (type(budget) is not int or budget <= 0):
        raise ValueError('configured repository budget must be positive bytes')
    report.pop('quota_api_diagnostics', None)
    report.update(configured_repository_budget_bytes=budget, live_repository_limit_bytes=None,
                  effective_repository_budget_bytes=None, capacity_basis=None, inventory_complete=False,
                  observed_cache_count=None, observed_repository_bytes=None, available_repository_bytes=None)
    entries = maintenance.validate_inventory(api.list_caches())
    report.update(inventory_complete=True, observed_cache_count=len(entries),
                  observed_repository_bytes=sum(entry['size_in_bytes'] for entry in entries))
    try:
        live = quota_bytes(api.request('GET', '/actions/cache/storage-limit'))
    except maintenance.MaintenanceApiError as error:
        report['quota_api_diagnostics'] = error.diagnostics
        if (budget is None or error.status != 403 or error.rate_limited
                or error.diagnostics['category'] not in ('integration_access', 'personal_token_access')):
            raise
        effective, basis = budget, 'verified_configured_budget'
    else:
        report['live_repository_limit_bytes'] = live
        effective = min(live, budget) if budget is not None else live
        basis = 'live_quota_and_configured_budget' if budget is not None else 'live_quota'
    report.update(effective_repository_budget_bytes=effective, capacity_basis=basis,
                  available_repository_bytes=max(0, effective - report['observed_repository_bytes']))
    return entries


def _eval_policy(entries, key, upload_bytes, limit_bytes, reserved_repository_bytes, *, save_only):
    if not isinstance(key, str) or type(upload_bytes) is not int or type(reserved_repository_bytes) is not int:
        raise ValueError('invalid workspace cache policy arguments')
    lim_arg = str(limit_bytes) if type(limit_bytes) is int else 'none'
    with tempfile.TemporaryDirectory(prefix='oasis7-cache-pol-') as td_str:
        td = Path(td_str)
        (td / 'entries.json').write_text(json.dumps(list(entries)), encoding='utf-8')
        args = ['--entries-file', str(td / 'entries.json'), '--key', key, '--upload-bytes', str(upload_bytes),
                '--limit-bytes', lim_arg, '--reserved-bytes', str(reserved_repository_bytes), *(['--save-only'] if save_only else [])]
        res = invoke_workspace_cache('writer-policy', args, td=td)
    if type(limit_bytes) is not int:
        res['effective_repository_budget_bytes'] = limit_bytes
    return res


def save_policy(entries, key, upload_bytes, repository_limit_bytes, *, reserved_repository_bytes=0):
    return _eval_policy(entries, key, upload_bytes, repository_limit_bytes, reserved_repository_bytes, save_only=True)


def writer_policy(entries, key, upload_bytes, limit, *, reserved_repository_bytes=0):
    return _eval_policy(entries, key, upload_bytes, limit, reserved_repository_bytes, save_only=False)
