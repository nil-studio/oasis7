#!/usr/bin/env python3
"""Optional ordinary/Formal workspace cache with shared bounded admission.

Trace refs: O7-REQ-d9292810-5229-417f-9fc8-262ee04759c7.
"""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import platform
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parent.parent
WORKFLOW = '.github/workflows/rust.yml'
FULL_WORKFLOW = '.github/workflows/rust-full.yml'
WORKFLOWS = (WORKFLOW, FULL_WORKFLOW)
WRITERS = {'ordinary': 'oasis7-test-build-trusted', 'formal': 'formal-test-build-trusted',
           'formal-debug': 'formal-debug-build-trusted', 'formal-endpoint': 'formal-endpoint-build-trusted'}
VERSIONS = {'ordinary': 'v2', 'formal': 'v3', 'formal-debug': 'v1', 'formal-endpoint': 'v1'}
ORDINARY_STABLE_IDENTITY = True
_PUSH_SELECTION_WAIT_SECONDS = (5, 10, 15, 15, 15)


def load(name, filename):
    spec = importlib.util.spec_from_file_location(name, ROOT / 'scripts' / filename)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


units = load('workspace_units', 'ci-test-artifacts.py')
policy = load('workspace_policy', 'ci-cache-policy.py')
maintenance = load('workspace_maintenance', 'ci-cache-maintenance.py')


class _NativeCacheArchive:
    ARCHIVE_NAME = 'workspace-units.tar.gz'
    COMPACT_ARCHIVE_NAME = 'workspace-units.tar.zst'
    MANIFEST_BYTES = 16 * 1024 * 1024
    MAX_FILES = 100_000

    @classmethod
    def _invoke(cls, subcmd: str, *args: str, non_compact_pack: bool = False) -> dict:
        proc = policy._SUBPROCESS_RUN([str(policy._oasis7_ci_bin()), 'cache-archive', subcmd, *args], capture_output=True, text=True)
        if proc.returncode != 0:
            msg = (proc.stderr or proc.stdout or f'cache-archive {subcmd} failed').strip().removeprefix('ci-cache-archive: ')
            raise OSError(msg) if non_compact_pack and 'checksum or size changed while packing' in msg else ValueError(msg)
        return json.loads(proc.stdout)

    @classmethod
    def archive_manifest(cls, raw_bytes: bytes, max_bytes: int = 12 * 1024 ** 3) -> dict:
        if len(raw_bytes) > cls.MANIFEST_BYTES:
            raise ValueError('cache manifest exceeds its byte limit')
        with tempfile.TemporaryDirectory(prefix='oasis7-manifest-chk-') as td:
            (Path(td) / 'manifest.json').write_bytes(raw_bytes)
            cls._invoke('validate-manifest', '--manifest', str(Path(td) / 'manifest.json'), '--max-bytes', str(int(max_bytes)))
        return json.loads(raw_bytes.decode('utf-8'))

    @classmethod
    def pack_archive(cls, staged: Path, destination: Path, max_bytes: int = 12 * 1024 ** 3, *, compact: bool = False) -> dict:
        return cls._invoke('pack', '--staged', str(staged), '--archive', str(destination), '--max-bytes', str(int(max_bytes)),
                           *(('--compact',) if compact else ()), non_compact_pack=not compact)

    @classmethod
    def unpack_archive(cls, archive_path: Path, destination: Path, max_bytes: int = 12 * 1024 ** 3) -> dict:
        return cls._invoke('unpack', '--archive', str(archive_path), '--destination', str(destination), '--max-bytes', str(int(max_bytes)))

    @classmethod
    def unpack_and_restore(cls, archive_path: Path, destination: Path, root: Path, max_bytes: int = 12 * 1024 ** 3,
                           *, consume_source: bool = False, unrelated_members=()) -> dict:
        cmd = [str(policy._oasis7_ci_bin()), 'cache-archive', 'unpack-restore',
               '--archive', str(archive_path), '--destination', str(destination),
               '--root', str(root), '--max-bytes', str(int(max_bytes)),
               *(['--consume-source'] if consume_source else []),
               *(tok for m in unrelated_members for tok in ('--unrelated-member', m))]
        proc = policy._SUBPROCESS_RUN(cmd, capture_output=True, text=True)
        text = (proc.stdout or '').strip()
        if text.startswith('{'):
            return json.loads(text)
        if proc.returncode != 0:
            msg = (proc.stderr or proc.stdout or 'cache-archive unpack-restore failed').strip().removeprefix('ci-cache-archive: ')
            raise ValueError(msg)
        raise ValueError('cache-archive unpack-restore produced invalid output')

    @classmethod
    def upload_bound(cls, archive_path: Path, root: Path | None = None) -> dict:
        return cls._invoke('upload-bound', '--archive', str(archive_path), '--root', str(root if root is not None else ROOT))


archive = _NativeCacheArchive()
ARCHIVE_NAME = archive.COMPACT_ARCHIVE_NAME


def _invoke_ws(subcmd: str, args: list[str], *, td: Path) -> dict:
    overrides = {
        'cache_schema': units.CACHE_SCHEMA, 'workflows': list(WORKFLOWS),
        'dependency_reserve_workflows': [*WORKFLOWS, '.github/workflows/ordinary-cache.yml', '.github/workflows/rust-cache.yml'],
        'writers': dict(WRITERS), 'versions': {'ecs': 'v2', **VERSIONS},
        'active_writer_pipeline_jobs': [WRITERS['ordinary'], 'ordinary-dependency-warmup',
                                        'cache-bootstrap-maintenance', 'cache-maintenance', 'ordinary-cache-retry'],
    }
    return policy.invoke_workspace_cache(subcmd, args, td=td, policy_overrides=overrides)


def temporary(path):
    return units._cache_location(path, ROOT, (ROOT / 'target').resolve())


def workspace_packages():
    return json.loads(subprocess.check_output(
        ['cargo', 'metadata', '--locked', '--no-deps', '--format-version=1'], cwd=ROOT, text=True))['packages']


def ordinary_members(packages, variants):
    if not variants or any(not isinstance(p, dict) or not isinstance(p.get('name'), str)
                           or not isinstance(p.get('manifest_path'), str) for p in packages):
        return None
    with (ROOT / 'Cargo.lock').open('rb') as handle:
        lock_packages = tomllib.load(handle).get('package', [])
    with tempfile.TemporaryDirectory(prefix='oasis7-ws-members-') as td_str:
        td = Path(td_str)
        (td / 'input.json').write_text(json.dumps({
            'scope': 'formal', 'source_sha': '0' * 40, 'configuration': {}, 'repo_root': str(ROOT),
            'packages': list(packages), 'variants': [list(v) for v in variants], 'lock_packages': lock_packages,
        }), encoding='utf-8')
        selected = _invoke_ws('identity', ['--input', str(td / 'input.json')], td=td).get('ordinary_members')
    return set(selected) if selected is not None else None


def unrelated_ordinary_members():
    packages = workspace_packages()
    selected = ordinary_members(packages, units.build_variants('ordinary'))
    return set() if selected is None else {str(Path(p['manifest_path']).relative_to(ROOT)) for p in packages} - selected


def fingerprint(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True).encode()).hexdigest()


def _ws_identity(scope: str, source: str, configuration: dict) -> dict:
    with tempfile.TemporaryDirectory(prefix='oasis7-ws-id-') as td_str:
        td = Path(td_str)
        (td / 'input.json').write_text(json.dumps({'scope': scope, 'source_sha': source, 'configuration': configuration}), encoding='utf-8')
        return _invoke_ws('identity', ['--input', str(td / 'input.json')], td=td)


def ordinary_identity(configuration, source):
    return _ws_identity('ordinary', source, configuration)


def identity(scope):
    packages, variants = workspace_packages(), units.build_variants(scope)
    files = {'Cargo.toml'}
    member_manifests = sorted(str(Path(pkg['manifest_path']).relative_to(ROOT)) for pkg in packages)
    selected = ordinary_members(packages, variants) if scope == 'ordinary' else None
    if selected is not None:
        member_manifests = sorted(selected)
        files.remove('Cargo.toml')
    if scope != 'ordinary':
        files.update(('Cargo.lock', 'scripts/ci-workspace-cache.py', 'scripts/ci-rust-cache-toolchains.py',
                      'scripts/ci-test-artifacts.py', 'scripts/ci-formal-process-suites.json', *member_manifests))
    files.update(str(p.relative_to(ROOT)) for p in (ROOT / '.cargo').rglob('*') if p.is_file())
    files.update(n for n in ('rust-toolchain', 'rust-toolchain.toml') if (ROOT / n).is_file())
    env = units.build_environment(scope)
    wasm = env.get('OASIS7_WASM_TOOLCHAIN')
    configuration = dict(
        scope=scope, selection='libraries' if scope == 'ordinary' else 'all',
        cache_schema=units.CACHE_SCHEMA, member_manifests=member_manifests,
        platform=dict(os=platform.system(), arch=platform.machine(), image=env.get('ImageOS')),
        rustc=subprocess.check_output(['rustc', '-vV'], cwd=ROOT, text=True),
        cargo=subprocess.check_output(['cargo', '-V'], cwd=ROOT, text=True),
        wasm_rustc=subprocess.check_output(['rustc', '+' + wasm, '-vV'], cwd=ROOT, text=True) if wasm else None,
        variants=variants,
        environment={k: v for k, v in env.items()
                     if (k.startswith(('CARGO_', 'RUST', 'OASIS7_WASM', 'CC_', 'CXX_', 'AR_', 'PKG_CONFIG'))
                         or k in ('CC', 'CXX', 'AR', 'CFLAGS', 'CXXFLAGS', 'CPPFLAGS', 'LDFLAGS', 'LIBRARY_PATH', 'CPATH'))
                     and k not in ('CARGO_BUILD_JOBS', 'CARGO_TERM_COLOR', 'CARGO_NET_RETRY')},
        files={name: units.digest(ROOT / name) for name in sorted(files)},
    )
    if selected is not None:
        manifest = tomllib.loads((ROOT / 'Cargo.toml').read_text(encoding='utf-8'))
        manifest.get('workspace', {}).pop('members', None)
        configuration['root_manifest'] = manifest
        dep_keys = ('name', 'rename', 'req', 'kind', 'target', 'optional', 'uses_default_features', 'source')
        configuration['dependency_graph'] = {
            pkg['name']: sorted(json.dumps({k: dep.get(k) for k in dep_keys} | {'features': sorted(dep.get('features', []))},
                                           sort_keys=True) for dep in pkg['dependencies'])
            for pkg in packages if str(Path(pkg['manifest_path']).relative_to(ROOT)) in selected}
    if scope == 'ordinary' and os.environ.get('ORDINARY_BUILD_IMAGE'):
        configuration['image'] = units.ordinary_build_image()
    source = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()
    return _ws_identity(scope, source, configuration)


def current_key(scope, key):
    return policy.is_current_key(key) and policy.family_for_key(key) == scope


def supported_key(scope, key):
    return current_key(scope, key) or (scope == 'ordinary' and policy.family_for_key(key) == scope
                                       and key.startswith('ordinary-workspace-v1-'))


def trusted_writer(scope, key, *, retry=False):
    with tempfile.TemporaryDirectory(prefix='oasis7-ws-writer-') as td_str:
        td = Path(td_str)
        (td / 'env.json').write_text(json.dumps({k: v for k, v in os.environ.items() if isinstance(v, str)}), encoding='utf-8')
        args = ['--scope', str(scope), '--key', str(key), '--env-file', str(td / 'env.json'), *(['--retry'] if retry else [])]
        if os.environ.get('GITHUB_EVENT_NAME') == 'workflow_dispatch':
            try:
                ev_doc = json.loads(Path(os.environ.get('GITHUB_EVENT_PATH', '')).read_text(encoding='utf-8'))
                (td / 'event.json').write_text(json.dumps(ev_doc), encoding='utf-8')
                args.extend(['--event-file', str(td / 'event.json')])
            except (OSError, ValueError):
                pass
        _invoke_ws('trusted-writer', args, td=td)


def api_client():
    return maintenance.GitHubApi(os.environ.get('GITHUB_REPOSITORY'), os.environ.get('CACHE_INVENTORY_TOKEN'))


def read_state(args):
    state = json.loads(temporary(args.state).read_text())
    if (state.get('checkout') != str(ROOT) or state.get('target') != str((ROOT / 'target').resolve())
            or state.get('selection', 'all') != ('libraries' if args.scope == 'ordinary' else 'all')):
        raise ValueError('workspace state has a different checkout, target or unit selection')
    return state


def bounded_library_state(state, maximum, report):
    if not isinstance(state, dict) or type(maximum) is not int:
        raise ValueError('bounded selection requires a complete library state and positive budget')
    with tempfile.TemporaryDirectory(prefix='oasis7-ws-bounded-') as td_str:
        td = Path(td_str)
        (td / 'state.json').write_text(json.dumps(state), encoding='utf-8')
        res = _invoke_ws('bounded-select', ['--state-file', str(td / 'state.json'), '--maximum-bytes', str(maximum)], td=td)
    report.update(res['report'])
    return res['state']


def measure_cache(args, report, *, state=None):
    state = read_state(args) if state is None else state
    budget = policy.FAMILIES[args.scope]['staging_bytes']
    report.update(units.cache_stage(state, temporary(args.cache), budget, measure_only=True), save=False)
    report['full_selection_raw_bytes'] = report.get('raw_bytes')
    ord_budget = policy.FAMILIES['ordinary']['staging_bytes']
    if args.scope == 'ordinary' and ((report.get('eligible') and 'ordinary_baseline_units' in state)
                                     or report.get('raw_bytes', 0) > ord_budget):
        state = bounded_library_state(state, ord_budget, report)
        report.update(units.cache_stage(state, temporary(args.cache), ord_budget, measure_only=True), save=False)
    return state


def dependency_reserve(api, entries, pending, report):
    runs_with_jobs = []
    try:
        for run in api.list_active_runs():
            if run.get('head_branch') != 'main' or run['path'] not in (
                    *WORKFLOWS, '.github/workflows/ordinary-cache.yml', '.github/workflows/rust-cache.yml'):
                continue
            jobs = []
            for page in range(1, 11):
                data = api.request('GET', f"/actions/runs/{run['id']}/jobs?per_page=100&page={page}")
                jobs.extend(data['jobs'])
                if page * 100 >= data['total_count']:
                    break
            else:
                raise ValueError('truncated dependency writer list')
            runs_with_jobs.append(dict(run, jobs=jobs))
    except (ValueError, KeyError, TypeError, OSError):
        report['dependency_reserve_basis'] = 'writer inventory unavailable'
        return policy.DEPENDENCY_ROTATION_HEADROOM_BYTES
    with tempfile.TemporaryDirectory(prefix='oasis7-ws-reserve-') as td_str:
        td = Path(td_str)
        (td / 'entries.json').write_text(json.dumps(list(entries)), encoding='utf-8')
        (td / 'runs.json').write_text(json.dumps(runs_with_jobs), encoding='utf-8')
        cur_id = os.getenv('GITHUB_RUN_ID')
        args = ['--entries-file', str(td / 'entries.json'), '--runs-file', str(td / 'runs.json'),
                '--rust-image-namespace', maintenance.RUST_IMAGE_DEPENDENCY_NAMESPACE,
                *(['--pending'] if pending else []), *(['--current-run-id', cur_id] if cur_id else [])]
        res = _invoke_ws('dependency-reserve', args, td=td)
    report['pending_dependency_prefixes'] = res['pending_dependency_prefixes']
    return res['reserved_repository_bytes']


def admit_ordinary(payload, key, budget, report, pending):
    api = api_client()
    entries = policy.capacity_context(maintenance, api, budget, report)
    reserved = dependency_reserve(api, entries, pending, report)
    report.update(policy.writer_policy(entries, key, report['upload_bound_bytes'],
                                       report['effective_repository_budget_bytes'], reserved_repository_bytes=reserved))
    if (report.get('reason') in ('dependency rotation headroom', 'repository cache capacity gap', 'ordinary main family rotation budget')
            and report['upload_bound_bytes'] <= policy.FAMILIES['ordinary']['max_upload_bytes']
            and not any(e['ref'] == policy.MAIN_REF and e['key'] == key for e in entries)):
        report['retry_digest'] = units.digest(payload)


def retry_cache(args, budget, report):
    if not current_key('ordinary', args.key):
        raise ValueError('retry requires current ordinary schema')
    trusted_writer('ordinary', args.key, retry=True)
    folder = temporary(args.cache)
    payload = folder / ARCHIVE_NAME
    if (set(folder.iterdir()) != {payload} or payload.is_symlink() or not payload.is_file()
            or payload.stat().st_size > policy.FAMILIES['ordinary']['max_upload_bytes']
            or units.digest(payload) != os.environ.get('EXPECTED_DIGEST')):
        raise ValueError('retry archive does not match the trusted build output')
    report.update(archive.upload_bound(payload, root=ROOT))
    admit_ordinary(payload, args.key, budget, report, False)
    report.pop('retry_digest', None)
    report['save'] = report['capacity_allowed']


def stage_cache(args, budget, report):
    requested = identity(args.scope)
    key = requested['key']
    trusted_writer(args.scope, key)
    dynamic = args.scope == 'ordinary' and 'ORDINARY_DEPENDENCY_PENDING' in os.environ
    reserved = policy.DEPENDENCY_ROTATION_HEADROOM_BYTES if os.environ.get('GITHUB_EVENT_NAME') in ('schedule', 'workflow_dispatch') else 0
    report['reserved_repository_bytes'] = reserved
    maximum = policy.FAMILIES[args.scope]['staging_bytes']
    cache = temporary(args.cache)
    captured = read_state(args)
    state = measure_cache(args, report, state=captured)
    if not report.get('eligible'):
        report.setdefault('reason', 'workspace selection exceeds staging budget or is empty')
        return
    policy.capacity_context(maintenance, api_client(), budget, report)
    if not dynamic and not report['available_repository_bytes']:
        report.update(save=False, reason='repository cache capacity gap')
        return
    cache.mkdir(parents=True, exist_ok=True)
    if any(path.name != ARCHIVE_NAME or not path.is_file() or path.is_symlink() for path in cache.iterdir()):
        raise ValueError('workspace archive directory contains unexpected files')
    payload = cache / ARCHIVE_NAME
    payload.unlink(missing_ok=True)
    report['pack_attempts'] = []
    selection_maximum = maximum
    for attempt in range(3 if args.scope == 'ordinary' else 1):
        with tempfile.TemporaryDirectory(prefix='workspace-stage-', dir=cache.parent) as directory:
            staged = Path(directory) / 'units'
            result = units.cache_stage(state, staged, maximum)
            report.update(result, save=False)
            if not result.get('save'):
                return
            if requested.get('components'):
                mpath = staged / 'manifest.json'
                manifest = json.loads(mpath.read_text())
                manifest['components'] = requested['components']
                mpath.write_text(json.dumps(manifest, sort_keys=True) + '\n')
            report.update(archive.pack_archive(staged, payload, maximum, compact=True))
        report.update(archive.upload_bound(payload, root=ROOT))
        bound, limit = report['upload_bound_bytes'], policy.FAMILIES[args.scope]['max_upload_bytes']
        report['pack_attempts'].append(dict(raw_bytes=report['raw_bytes'], upload_bound_bytes=bound))
        if bound <= limit or args.scope != 'ordinary' or attempt == 2:
            break
        selection_maximum = min(selection_maximum - 1, report['raw_bytes'] * limit * 9 // (bound * 10))
        payload.unlink(missing_ok=True)
        state = bounded_library_state(captured, selection_maximum, report)
    if units._cache_inputs(ROOT) != state['inputs']:
        raise ValueError('source inputs changed while packing the workspace cache')
    if dynamic:
        admit_ordinary(payload, key, budget, report, os.environ['ORDINARY_DEPENDENCY_PENDING'] != 'false')
    else:
        entries = policy.capacity_context(maintenance, api_client(), budget, report)
        report.update(policy.writer_policy(entries, key, report['upload_bound_bytes'],
                                           report['effective_repository_budget_bytes'], reserved_repository_bytes=reserved))
    report['save'] = report['capacity_allowed']
    if not report['save'] and not report.get('retry_digest'):
        payload.unlink(missing_ok=True)


def restore_cache(args, report):
    report.update(restored=False, requested_key=args.requested_key, matched_key=args.matched_key,
                  action_cache_hit={'true': True, 'false': False, '': None}.get(args.cache_hit))
    depth = 2 if args.scope == 'ordinary' and current_key('ordinary', args.requested_key) else 1
    if (not supported_key(args.scope, args.requested_key) or not supported_key(args.scope, args.matched_key)
            or args.requested_key.rsplit('-', depth)[0] != args.matched_key.rsplit('-', depth)[0]):
        raise ValueError('workspace cache miss or incompatible action matched key')
    report['tier'] = ('exact' if args.requested_key == args.matched_key else
                      'build' if args.requested_key[:-40] == args.matched_key[:-40] else 'compat')
    maximum, cache = policy.FAMILIES[args.scope]['staging_bytes'], temporary(args.cache)
    if not cache.is_dir() or set(path.name for path in cache.iterdir()) != {ARCHIVE_NAME}:
        raise ValueError('workspace cache archive is missing or contains extra files')
    with tempfile.TemporaryDirectory(prefix='workspace-restore-', dir=cache.parent) as directory:
        drop_fn = getattr(units, 'drop_vfs_page_cache', None)
        used_fused = False
        try:
            report.update(archive.unpack_and_restore(cache / ARCHIVE_NAME, Path(directory), ROOT, maximum, consume_source=True))
            used_fused = True
        except ValueError as err:
            msg = str(err)
            if ('unpack-restore' in msg and ('unknown argument' in msg or 'unknown cache-archive subcommand' in msg)):
                report.update(archive.unpack_archive(cache / ARCHIVE_NAME, Path(directory), maximum))
            else:
                raise
        if callable(drop_fn):
            report['archive_page_cache_drop'] = drop_fn([cache / ARCHIVE_NAME], min_bytes=0)
        if args.scope == 'ordinary' and (Path(directory) / 'manifest.json').is_file():
            previous = json.loads((Path(directory) / 'manifest.json').read_text()).get('components')
            if previous is not None:
                if (not isinstance(previous, dict) or any(not isinstance(previous.get(t), dict) for t in ('compat', 'build'))
                        or args.matched_key.split('-')[-3:-1] != [fingerprint(previous['compat']), fingerprint(previous['build'])]):
                    raise ValueError('workspace component digests disagree with matched key')
                current = identity('ordinary')['components']
                report['changed_components'] = sorted(f'{t}.{f}' for t, fs in current.items()
                                                      for f, d in fs.items() if previous.get(t, {}).get(f) != d)
        if not used_fused:
            report.update(units.cache_restore(ROOT, Path(directory), maximum, consume_source=True,
                                              unrelated_members=unrelated_ordinary_members if args.scope == 'ordinary' else None))
        elif (not report.get('restored') and report.get('reason') == 'Cargo configuration paths changed'
              and args.scope == 'ordinary'):
            report.update(units.cache_restore(ROOT, Path(directory), maximum, consume_source=True,
                                              unrelated_members=unrelated_ordinary_members))
        if callable(drop_fn) and report.get('restored'):
            report['page_cache_drop'] = drop_fn([(ROOT / 'target').resolve()])


def _fetch_run_jobs(api, run_id) -> list[dict]:
    jobs = []
    for page in range(1, 11):
        data = api.request('GET', f'/actions/runs/{run_id}/jobs?per_page=100&page={page}')
        if not isinstance(data, dict) or not isinstance(data.get('jobs'), list) or type(data.get('total_count')) is not int:
            raise ValueError('invalid active writer jobs response')
        for job in data['jobs']:
            if not isinstance(job, dict) or not isinstance(job.get('name'), str):
                raise ValueError('invalid active writer job entry')
            jobs.append(job)
        if page * 100 >= data['total_count']:
            return jobs
    raise ValueError('active writer jobs exceed pagination budget')


def _eval_prod_decision(entries, runs, requested, *, is_push: bool) -> str:
    with tempfile.TemporaryDirectory(prefix='oasis7-ws-prod-') as td_str:
        td = Path(td_str)
        (td / 'entries.json').write_text(json.dumps(list(entries)), encoding='utf-8')
        (td / 'runs.json').write_text(json.dumps(runs), encoding='utf-8')
        args = ['--entries-file', str(td / 'entries.json'), '--runs-file', str(td / 'runs.json'),
                '--prefix', requested['prefix'], '--key', requested['key'], *(['--is-push'] if is_push else [])]
        return _invoke_ws('production-decision', args, td=td)['decision']


def production_decision(api, requested):
    entries = maintenance.validate_inventory(api.list_caches())
    if _eval_prod_decision(entries, [], requested, is_push=False) == 'present':
        return 'present'
    active_runs, recheck_inventory, is_push = api.list_active_runs(), False, os.environ.get('GITHUB_EVENT_NAME') == 'push'
    try:
        for run in active_runs:
            if (run['path'] in WORKFLOWS and run['head_sha'] == requested['key'][-40:]
                    and run.get('head_branch') == 'main' and run.get('event') in ('push', 'schedule', 'workflow_dispatch')):
                jobs = _fetch_run_jobs(api, run['id'])
                recheck_inventory = recheck_inventory or any(
                    j['name'].split(' / ')[-1] == WRITERS['ordinary']
                    and j.get('status') == 'completed' and j.get('conclusion') == 'success' for j in jobs)
                run_rec = [dict(run, jobs=jobs)]
                if _eval_prod_decision([], run_rec, requested, is_push=False) == 'deferred':
                    return 'deferred'
                if is_push and _eval_prod_decision([], run_rec, requested, is_push=True) == 'deferred':
                    for delay in _PUSH_SELECTION_WAIT_SECONDS:
                        deadline, used = getattr(api, 'deadline', None), getattr(api, 'requests', None)
                        if (isinstance(deadline, (int, float)) and deadline - time.monotonic() <= delay + 30) or (
                                isinstance(used, int) and used + 15 >= maintenance.MAX_REQUESTS):
                            return 'deferred'
                        time.sleep(delay)
                        recheck_inventory = True
                        run_state = api.request('GET', f"/actions/runs/{run['id']}")
                        if not isinstance(run_state, dict):
                            raise ValueError('invalid active workflow run response')
                        if run_state.get('status') == 'completed':
                            break
                        run_rec = [dict(run, jobs=_fetch_run_jobs(api, run['id']))]
                        if _eval_prod_decision([], run_rec, requested, is_push=False) == 'deferred':
                            return 'deferred'
                        if _eval_prod_decision([], run_rec, requested, is_push=True) == 'produce':
                            break
                    else:
                        return 'deferred'
        if recheck_inventory and _eval_prod_decision(
                maintenance.validate_inventory(api.list_caches()), [], requested, is_push=False) == 'present':
            return 'present'
    except maintenance.MaintenanceError as error:
        if str(error) == 'cache API request/time budget exhausted':
            return 'deferred'
        raise
    return 'produce'


def observe_save(scope, key, report):
    report.update(saved_confirmed=False, requested_key=key)
    if not current_key(scope, key):
        raise ValueError('workspace key is outside the current family schema')
    entries = maintenance.validate_inventory(api_client().list_caches())
    with tempfile.TemporaryDirectory(prefix='oasis7-ws-obs-') as td_str:
        td = Path(td_str)
        (td / 'entries.json').write_text(json.dumps(list(entries)), encoding='utf-8')
        report.update(_invoke_ws('observe-save', ['--scope', scope, '--key', key, '--entries-file', str(td / 'entries.json')], td=td))


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('identity', 'retry', 'probe', 'preflight', 'measure', 'restore', 'stage', 'observe-save'))
    parser.add_argument('--scope', choices=tuple(WRITERS), required=True)
    for flag in ('--cache', '--state', '--report'):
        parser.add_argument(flag, type=Path)
    parser.add_argument('--repository-budget-bytes', default=os.environ.get('CI_CACHE_REPOSITORY_BUDGET_BYTES'))
    for flag in ('--requested-key', '--matched-key', '--key'):
        parser.add_argument(flag)
    parser.add_argument('--cache-hit', default='')
    args = parser.parse_args(argv)
    started, report = time.monotonic(), dict(mode=args.mode, scope=args.scope, save=False)
    try:
        if args.mode == 'identity':
            report.update(identity(args.scope))
        elif args.mode == 'retry':
            retry_cache(args, policy.configured_budget(args.repository_budget_bytes), report)
        elif args.mode == 'probe':
            requested = identity('ordinary')
            report.update(requested, decision=production_decision(api_client(), requested))
        elif args.mode == 'preflight':
            policy.capacity_context(maintenance, api_client(), policy.configured_budget(args.repository_budget_bytes), report)
        elif args.mode == 'measure':
            measure_cache(args, report)
        elif args.mode == 'restore':
            if args.scope == 'ordinary' and not current_key('ordinary', args.requested_key):
                raise ValueError('ordinary workflow requires current schema')
            restore_cache(args, report)
        elif args.mode == 'stage':
            stage_cache(args, policy.configured_budget(args.repository_budget_bytes), report)
        elif args.mode == 'observe-save':
            observe_save(args.scope, args.key, report)
            if (os.environ.get('GITHUB_JOB') == 'ordinary-cache-retry'
                    or os.environ.get('GITHUB_WORKFLOW_REF', '').endswith('/ordinary-cache.yml@refs/heads/main')):
                for delay in (5, 15):
                    if report['saved_confirmed']:
                        break
                    time.sleep(delay)
                    report.pop('reason', None)
                    observe_save(args.scope, args.key, report)
    except (OSError, ValueError, KeyError, TypeError, EOFError, tarfile.TarError, subprocess.SubprocessError) as error:
        print('Workspace cache unavailable; full build remains enabled: ' + str(error))
        report.update(save=False, reason=str(error))
        if hasattr(error, 'diagnostics'):
            report['api_diagnostics'] = error.diagnostics
    report['operation_seconds'] = round(time.monotonic() - started, 3)
    if args.report:
        try:
            temporary(args.report).write_text(json.dumps(report, indent=2) + '\n')
        except (OSError, ValueError):
            report['report_write_failed'] = True
    if os.environ.get('GITHUB_OUTPUT'):
        try:
            with open(os.environ['GITHUB_OUTPUT'], 'a') as stream:
                for k, v in report.items():
                    if k in ('save', 'retry_digest', 'decision', 'prefix', 'compat_prefix', 'key', 'saved_confirmed', 'upload_bound_bytes'):
                        stream.write(f'{k}={str(v).lower() if isinstance(v, bool) else v}\n')
        except OSError:
            report['output_write_failed'] = True
    omitted_baseline = report.get('omitted_ordinary_baseline_unit_groups', 0)
    if omitted_baseline:
        pfx = '::warning::' if os.environ.get('GITHUB_ACTIONS') == 'true' else 'Warning: '
        print(f"{pfx}ordinary workspace cache omitted {omitted_baseline} baseline unit group(s) "
              f"(baseline={report.get('ordinary_baseline_bytes')} B, budget={report.get('selection_budget_bytes')} B)")
    print(json.dumps(report, sort_keys=True))
    return int(args.mode == 'probe' and not report.get('decision'))


if __name__ == '__main__':
    raise SystemExit(main())
