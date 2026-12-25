#!/usr/bin/env python3
"""Optional fixed-profile ECS workspace cache; cache failures never skip Cargo.

Trace refs: O7-REQ-d9292810-5229-417f-9fc8-262ee04759c7.
"""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parent.parent
WORKFLOW = '.github/workflows/ecs-packages.yml'
ECS_CORE_PACKAGES = (
    'oasis7_chain_runtime',
    'oasis7_launcher_backend',
    'oasis7_legacy_viewer_host',
    'oasis7_game_client',
)


def load(name, filename):
    spec = importlib.util.spec_from_file_location(name, ROOT / 'scripts' / filename)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


units = load('ecs_units', 'ci-test-artifacts.py')
policy = load('ecs_policy', 'ci-cache-policy.py')
class _NativeCacheArchive:
    ARCHIVE_NAME = 'workspace-units.tar.gz'
    COMPACT_ARCHIVE_NAME = 'workspace-units.tar.zst'
    MANIFEST_BYTES = 16 * 1024 * 1024
    MAX_FILES = 100_000
    _BIN_CACHE = None

    @classmethod
    def _bin(cls) -> Path:
        env_bin = os.environ.get('OASIS7_CI_BIN')
        if env_bin and Path(env_bin).is_file():
            return Path(env_bin)
        if cls._BIN_CACHE is not None and cls._BIN_CACHE.is_file():
            return cls._BIN_CACHE
        import importlib.util
        repo_root = Path(__file__).resolve().parent.parent
        spec = importlib.util.spec_from_file_location('_oasis7_bin_resolver', repo_root / 'scripts/governance/ci_gate/binary_resolver.py')
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        cls._BIN_CACHE = mod.resolve_policy_oasis7_ci_bin(repo_root)
        return cls._BIN_CACHE

    @classmethod
    def _invoke(cls, subcmd: str, *args: str, pack_op: bool = False) -> dict:
        proc = subprocess.run(
            [str(cls._bin()), 'cache-archive', subcmd, *args],
            capture_output=True, text=True,
        )
        if proc.returncode != 0:
            msg = (proc.stderr or proc.stdout or f'cache-archive {subcmd} failed').strip()
            if msg.startswith('ci-cache-archive: '):
                msg = msg[len('ci-cache-archive: '):]
            if pack_op and ('checksum or size changed while packing' in msg
                            or 'compact archive source differs from its staged metadata' in msg):
                raise OSError(msg)
            raise ValueError(msg)
        return json.loads(proc.stdout)

    @classmethod
    def archive_manifest(cls, raw_bytes: bytes, max_bytes: int = 10 * 1024 ** 3) -> dict:
        if len(raw_bytes) > cls.MANIFEST_BYTES:
            raise ValueError('cache manifest exceeds its byte limit')
        with tempfile.TemporaryDirectory(prefix='oasis7-manifest-chk-') as td:
            mp = Path(td) / 'manifest.json'
            mp.write_bytes(raw_bytes)
            cls._invoke('validate-manifest', '--manifest', str(mp), '--max-bytes', str(int(max_bytes)))
        return json.loads(raw_bytes.decode('utf-8'))

    @classmethod
    def pack_archive(cls, staged: Path, destination: Path, max_bytes: int = 10 * 1024 ** 3, *, compact: bool = True) -> dict:
        extra = ('--compact',) if compact else ()
        return cls._invoke(
            'pack',
            '--staged', str(staged),
            '--archive', str(destination),
            '--max-bytes', str(int(max_bytes)),
            *extra,
            pack_op=True,
        )

    @classmethod
    def unpack_archive(cls, archive_path: Path, destination: Path, max_bytes: int = 10 * 1024 ** 3) -> dict:
        return cls._invoke(
            'unpack',
            '--archive', str(archive_path),
            '--destination', str(destination),
            '--max-bytes', str(int(max_bytes)),
        )

    @classmethod
    def unpack_and_restore(cls, archive_path: Path, destination: Path, root: Path, max_bytes: int = 10 * 1024 ** 3,
                           *, consume_source: bool = False, unrelated_members=()) -> dict:
        cmd = [
            str(cls._bin()), 'cache-archive', 'unpack-restore',
            '--archive', str(archive_path),
            '--destination', str(destination),
            '--root', str(root),
            '--max-bytes', str(int(max_bytes)),
            *(['--consume-source'] if consume_source else []),
            *(tok for m in unrelated_members for tok in ('--unrelated-member', m)),
        ]
        proc = subprocess.run(cmd, capture_output=True, text=True)
        text = (proc.stdout or '').strip()
        if text.startswith('{'):
            return json.loads(text)
        if proc.returncode != 0:
            msg = (proc.stderr or proc.stdout or 'cache-archive unpack-restore failed').strip().removeprefix('ci-cache-archive: ')
            raise ValueError(msg)
        raise ValueError('cache-archive unpack-restore produced invalid output')

    @classmethod
    def upload_bound(cls, archive_path: Path, root: Path | None = None) -> dict:
        base = root if root is not None else ROOT
        return cls._invoke('upload-bound', '--archive', str(archive_path), '--root', str(base))


archive_codec = _NativeCacheArchive()
STAGING_BYTES = policy.FAMILIES['ecs']['staging_bytes']
FAMILY_BYTES = policy.FAMILIES['ecs']['max_bytes']
GENERATIONS = policy.FAMILIES['ecs']['keep_generations']
ECS_KEY = policy.FAMILIES['ecs']['managed_pattern']
ARCHIVE_NAME = archive_codec.COMPACT_ARCHIVE_NAME
MANIFEST_BYTES = archive_codec.MANIFEST_BYTES
MAX_FILES = archive_codec.MAX_FILES


def temporary(path):
    path = path.resolve()
    target = (ROOT / 'target').resolve()
    if any(path.is_relative_to(base) or base.is_relative_to(path) for base in (ROOT, target)):
        raise ValueError('ECS cache state and reports must be outside checkout and target')
    return path


def _no_symlink_walk(base: Path, raw_path: str) -> Path | None:
    raw = Path(raw_path)
    if raw.is_absolute():
        cur = Path(raw.anchor)
        parts = raw.parts[1:]
    else:
        cur = base
        parts = raw.parts
    for part in parts:
        if part in ('', '.'):
            continue
        nxt = cur / part
        if part != '..' and nxt.is_symlink():
            return None
        cur = nxt
    if cur.is_symlink():
        return None
    return cur


def _is_closed_file_only_custom_build(root: Path, target_root: Path, inputs: dict, manifest_name: str, exec_dirs) -> bool:
    """Return True iff every executed build-script unit watched only captured regular files."""
    if not exec_dirs:
        return False
    try:
        manifest_dir = units._cache_path(root, manifest_name).parent
    except ValueError:
        return False
    for dir_rel in exec_dirs:
        try:
            output_path = units._cache_path(target_root, dir_rel + '/output')
        except ValueError:
            return False
        if not output_path.is_file():
            return False
        try:
            lines = [ln.removesuffix('\r') for ln in output_path.read_text(encoding='utf-8').split('\n')]
        except (OSError, UnicodeDecodeError):
            return False
        rerun_paths = []
        for line in lines:
            if line.startswith('cargo:rerun-if-changed='):
                rerun_paths.append(line[len('cargo:rerun-if-changed='):])
            elif line.startswith('cargo::rerun-if-changed='):
                rerun_paths.append(line[len('cargo::rerun-if-changed='):])
        if not rerun_paths:
            return False
        for raw_p in rerun_paths:
            if not raw_p or '\x00' in raw_p:
                return False
            cand = _no_symlink_walk(manifest_dir, raw_p)
            if cand is None:
                return False
            resolved = cand.resolve()
            if not resolved.is_relative_to(root):
                return False
            rel = resolved.relative_to(root).as_posix()
            if rel not in inputs:
                return False
            try:
                verified = units._cache_path(root, rel)
            except ValueError:
                return False
            if not verified.is_file():
                return False
    return True


def _new_custom_build_tracker() -> dict:
    return {'custom_builds': {}, 'proc_macros': {}, 'executed_dirs': {}}


def _record_custom_build_message(root: Path, target_root: Path, state: dict, tracker: dict, message: dict) -> None:
    reason = message.get('reason')
    if reason == 'compiler-artifact':
        manifest = Path(message.get('manifest_path', ''))
        if not manifest.is_relative_to(root):
            return
        target = message.get('target') or {}
        kinds_set = set(target.get('kind') or ())
        if not kinds_set.intersection(('custom-build', 'proc-macro')):
            return
        src = Path(target.get('src_path', ''))
        if not src.is_relative_to(root):
            return
        manifest_name = manifest.relative_to(root).as_posix()
        source = src.relative_to(root).as_posix()
        if 'proc-macro' in kinds_set:
            pm = tracker['proc_macros'].setdefault(manifest_name, [])
            if source not in pm:
                pm.append(source)
        if 'custom-build' in kinds_set:
            pkg_id = message.get('package_id')
            if isinstance(pkg_id, str):
                cb = tracker['custom_builds'].setdefault(pkg_id, [])
                pair = [manifest_name, source]
                if pair not in cb:
                    cb.append(pair)
    elif reason == 'build-script-executed':
        pkg_id = message.get('package_id')
        if not isinstance(pkg_id, str) or pkg_id not in (state.get('packages') or {}):
            return
        out_dir = Path(message.get('out_dir', ''))
        if out_dir.name == 'out' and out_dir.parent.is_relative_to(target_root):
            dir_posix = out_dir.parent.relative_to(target_root).as_posix()
            exec_dirs = tracker['executed_dirs'].setdefault(pkg_id, [])
            if dir_posix not in exec_dirs:
                exec_dirs.append(dir_posix)


def _prune_closed_custom_build_observers(root: Path, state: dict, tracker: dict) -> None:
    if not tracker['custom_builds'] or not isinstance(state.get('input_owners'), dict):
        return
    target_root = Path(state['target'])
    inputs = state.get('inputs') or {}
    for pkg_id, pairs in tracker['custom_builds'].items():
        exec_dirs = tracker['executed_dirs'].get(pkg_id, ())
        for manifest_name, source in pairs:
            if source in tracker['proc_macros'].get(manifest_name, ()):
                continue
            if _is_closed_file_only_custom_build(root, target_root, inputs, manifest_name, exec_dirs):
                owners = state['input_owners'].get(manifest_name)
                if isinstance(owners, list) and source in owners:
                    owners.remove(source)


def build(command, env, state_path):
    state_path = temporary(state_path)
    started = time.monotonic()
    state = None
    tracker = _new_custom_build_tracker()
    try:
        state = units.cache_begin(ROOT)
    except (OSError, ValueError) as error:
        print('ECS cache recording unavailable: ' + str(error), flush=True)
    target_root = Path(state['target']) if state is not None and 'target' in state else (ROOT / 'target').resolve()
    local = []
    with subprocess.Popen([*command, '--message-format=json-render-diagnostics'], cwd=ROOT,
                          env=env, stdout=subprocess.PIPE, text=True) as process:
        for line in process.stdout:
            try:
                message = json.loads(line)
            except ValueError:
                print(line, end='', flush=True)
                continue
            if message.get('reason') == 'compiler-message':
                print(message['message'].get('rendered', ''), end='', flush=True)
            if (message.get('reason') == 'compiler-artifact'
                    and Path(message['manifest_path']).is_relative_to(ROOT)):
                local.append({key: message.get(key) for key in
                              ('package_id', 'target', 'profile', 'features', 'fresh')})
            if state is not None:
                try:
                    units.cache_record(state, message)
                    _record_custom_build_message(ROOT, target_root, state, tracker, message)
                except (OSError, ValueError, KeyError, TypeError) as error:
                    state['error'] = str(error)
        status = process.wait()
    if status:
        raise subprocess.CalledProcessError(status, command)
    if state is not None and not state.get('error'):
        try:
            units.cache_finish(state)
            _prune_closed_custom_build_observers(ROOT, state, tracker)
        except (OSError, ValueError) as error:
            state['error'] = str(error)
    try:
        state_path.parent.mkdir(parents=True, exist_ok=True)
        state_path.write_text(json.dumps(state or {}, sort_keys=True) + '\n')
        state_path.with_name('ecs-units.json').write_text(json.dumps(dict(
            elapsed_seconds=time.monotonic() - started, units=local,
            fresh=sum(bool(unit['fresh']) for unit in local), rebuilt=sum(not unit['fresh'] for unit in local)), indent=2) + '\n')
    except OSError as error:
        print('ECS cache report unavailable: ' + str(error), flush=True)


def _workspace_packages():
    return json.loads(subprocess.check_output(
        ['cargo', 'metadata', '--locked', '--no-deps', '--format-version=1'], cwd=ROOT, text=True))['packages']


def ecs_closure_members(packages):
    """Resolve the local normal/build dependency closure of the four ECS core packages."""
    by_name = {
        pkg['name']: pkg
        for pkg in packages
        if isinstance(pkg, dict) and isinstance(pkg.get('name'), str) and isinstance(pkg.get('manifest_path'), str)
    }
    if not set(ECS_CORE_PACKAGES).issubset(by_name):
        return {str(Path(pkg['manifest_path']).relative_to(ROOT)) for pkg in packages if isinstance(pkg, dict) and 'manifest_path' in pkg}
    visited = set()
    stack = list(ECS_CORE_PACKAGES)
    while stack:
        current = stack.pop()
        if current in visited:
            continue
        visited.add(current)
        for dep in by_name[current].get('dependencies', ()):
            if isinstance(dep, dict) and dep.get('kind') in (None, 'build') and dep.get('name') in by_name:
                stack.append(dep['name'])
    return {str(Path(by_name[name]['manifest_path']).relative_to(ROOT)) for name in visited}


def unrelated_ecs_members():
    packages = _workspace_packages()
    selected = ecs_closure_members(packages)
    all_manifests = {str(Path(p['manifest_path']).relative_to(ROOT)) for p in packages if isinstance(p, dict) and 'manifest_path' in p}
    return all_manifests - selected


def identity():
    # Cargo source contents, Cargo.lock and member manifests are validated and
    # retimed by unpack-restore; keep the restore prefix scoped to the ECS
    # compile configuration and local dependency closure.
    packages = _workspace_packages()
    by_name = {
        pkg['name']: pkg
        for pkg in packages
        if isinstance(pkg, dict) and isinstance(pkg.get('name'), str) and isinstance(pkg.get('manifest_path'), str)
    }
    has_full_ecs_closure = set(ECS_CORE_PACKAGES).issubset(by_name)
    selected = ecs_closure_members(packages)
    root_manifest_path = ROOT / 'Cargo.toml'
    root_raw = root_manifest_path.read_text(encoding='utf-8')
    try:
        root_manifest = tomllib.loads(root_raw)
        if has_full_ecs_closure and isinstance(root_manifest.get('workspace'), dict):
            root_manifest['workspace'].pop('members', None)
    except tomllib.TOMLDecodeError:
        root_manifest = {'raw_sha256': units.digest(root_manifest_path)}
    files = {'scripts/ci-ecs-cache.py', 'scripts/package-ecs.py'}
    if not has_full_ecs_closure:
        files.update(selected)
        for fallback_file in ('Cargo.lock', 'scripts/ci-test-artifacts.py'):
            if (ROOT / fallback_file).is_file():
                files.add(fallback_file)
    if (ROOT / 'scripts/ci-cache-archive.py').is_file():
        files.add('scripts/ci-cache-archive.py')
    if (ROOT / '.cargo').is_dir():
        files.update(str(path.relative_to(ROOT)) for path in (ROOT / '.cargo').rglob('*') if path.is_file())
    files.update(name for name in ('rust-toolchain', 'rust-toolchain.toml') if (ROOT / name).is_file())
    dep_keys = ('name', 'rename', 'req', 'kind', 'target', 'optional', 'uses_default_features', 'source')
    dependency_graph = {}
    for pkg in packages:
        rel_manifest = str(Path(pkg['manifest_path']).relative_to(ROOT))
        if rel_manifest not in selected:
            continue
        pkg_name = pkg.get('name', rel_manifest)
        deps = [
            json.dumps({k: dep.get(k) for k in dep_keys} | {'features': sorted(dep.get('features', ()))}, sort_keys=True)
            for dep in pkg.get('dependencies', ())
            if isinstance(dep, dict) and dep.get('kind') in (None, 'build')
        ]
        features_tbl = {k: sorted(v) for k, v in sorted((pkg.get('features') or {}).items())} if isinstance(pkg.get('features'), dict) else {}
        dependency_graph[pkg_name] = {'deps': sorted(deps), 'features': features_tbl}
    configuration = dict(rustc=subprocess.check_output(['rustc', '-vV'], text=True),
                         cargo=subprocess.check_output(['cargo', '-V'], text=True),
                         profile='ecs', features='default', target='native',
                         cache_schema=units.CACHE_SCHEMA,
                         archive_format='compact-zstd-v1',
                         member_manifests=sorted(selected),
                         root_manifest=root_manifest,
                         dependency_graph=dependency_graph,
                         environment={key: value for key, value in os.environ.items()
                                      if (key.startswith(('CARGO_', 'RUST', 'CC_', 'CXX_', 'AR_', 'PKG_CONFIG'))
                                          or key in ('CC', 'CXX', 'AR', 'CFLAGS', 'CXXFLAGS', 'CPPFLAGS',
                                                     'LDFLAGS', 'LIBRARY_PATH', 'CPATH'))
                                      and key not in ('CARGO_BUILD_JOBS', 'CARGO_TERM_COLOR', 'CARGO_NET_RETRY')},
                         files={name: units.digest(ROOT / name) for name in sorted(files)})
    digest = hashlib.sha256(json.dumps(configuration, sort_keys=True).encode()).hexdigest()
    prefix = 'ecs-workspace-v2-' + digest + '-'
    source = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()
    return dict(prefix=prefix, key=prefix + source)


def save_allowed(entries, key, upload_bytes, repository_limit_bytes=None):
    return save_policy(entries, key, upload_bytes, repository_limit_bytes)['capacity_allowed']


quota_bytes = policy.quota_bytes
configured_budget = policy.configured_budget
capacity_context = policy.capacity_context
save_policy = policy.save_policy


def api_client():
    maintenance = load('ecs_maintenance', 'ci-cache-maintenance.py')
    return maintenance, maintenance.GitHubApi(os.environ.get('GITHUB_REPOSITORY'), os.environ.get('GH_TOKEN'))


def archive_manifest(metadata):
    return archive_codec.archive_manifest(metadata, max_bytes=STAGING_BYTES)


def pack_archive(staged, destination, *, compact=False):
    return archive_codec.pack_archive(staged, destination, max_bytes=STAGING_BYTES, compact=compact)


def unpack_archive(archive, destination):
    return archive_codec.unpack_archive(archive, destination, max_bytes=STAGING_BYTES)


def upload_bound(archive):
    return archive_codec.upload_bound(archive, root=ROOT)


def trusted_writer(key):
    repository, sha = os.environ.get('GITHUB_REPOSITORY', ''), os.environ.get('GITHUB_SHA', '')
    if (os.environ.get('GITHUB_ACTIONS') != 'true' or os.environ.get('GITHUB_REF') != 'refs/heads/main'
            or os.environ.get('GITHUB_JOB') != 'native-trusted'
            or os.environ.get('GITHUB_EVENT_NAME') != 'workflow_dispatch'
            or os.environ.get('GITHUB_WORKFLOW_SHA') != sha or not re.fullmatch('[0-9a-f]{40}', sha)
            or os.environ.get('GITHUB_WORKFLOW_REF') != f'{repository}/{WORKFLOW}@refs/heads/main'
            or not key.endswith('-' + sha)
            or os.environ.get('ACTIONS_CACHE_MODE', 'write') not in ('write', 'write-only')):
        raise ValueError('ECS workspace staging requires the current trusted main native writer')


def stage_cache(args, budget, report):
    key = identity()['key']
    preview = bool(getattr(args, 'preview', False))
    report['preview'] = preview
    if not preview:
        trusted_writer(key)
    cache = units._cache_location(args.cache, ROOT, (ROOT / 'target').resolve())
    cache.mkdir(parents=True, exist_ok=True)
    if any(path.name != ARCHIVE_NAME or not path.is_file() or path.is_symlink() for path in cache.iterdir()):
        raise ValueError('ECS archive directory contains unexpected files')
    archive = cache / ARCHIVE_NAME
    archive.unlink(missing_ok=True)
    state = json.loads(temporary(args.state).read_text())
    if state.get('checkout') != str(ROOT) or state.get('target') != str((ROOT / 'target').resolve()):
        raise ValueError('ECS cache state belongs to a different checkout or target')
    report.update(units.cache_stage(state, cache, STAGING_BYTES, measure_only=True), save=False)
    if not report.get('eligible'):
        return
    if not preview:
        maintenance, api = api_client()
        capacity_context(maintenance, api, budget, report)
    with tempfile.TemporaryDirectory(prefix='ecs-units-', dir=cache.parent) as directory:
        staged = Path(directory) / 'units'
        result = units.cache_stage(state, staged, STAGING_BYTES)
        report.update(result, save=False)
        if not result.get('save'):
            return
        report.update(pack_archive(staged, archive, compact=True))
    report.update(upload_bound(archive))
    # Copying and compression can be significant. Do not reuse the preflight
    # inventory or its capacity observation as a reservation for this save.
    maintenance, api = api_client()
    entries = capacity_context(maintenance, api, budget, report)
    report.update(policy.writer_policy(entries, key, report['upload_bound_bytes'],
                              report['effective_repository_budget_bytes']))
    if units._cache_inputs(ROOT) != state['inputs']:
        raise ValueError('source inputs changed while packing the ECS cache')
    report['would_save'] = report['capacity_allowed']
    report['save'] = report['capacity_allowed'] and not preview
    if not report['save'] and not preview:
        archive.unlink(missing_ok=True)


def restore_cache(args, report):
    report.update(restored=False, requested_key=args.requested_key, matched_key=args.matched_key,
                  action_cache_hit={'true': True, 'false': False, '': None}.get(args.cache_hit))
    if args.requested_key is not None or args.matched_key is not None:
        if (not ECS_KEY.fullmatch(args.requested_key or '') or not ECS_KEY.fullmatch(args.matched_key or '')
                or not args.requested_key.startswith('ecs-workspace-v2-')
                or args.requested_key.rsplit('-', 1)[0] != args.matched_key.rsplit('-', 1)[0]):
            raise ValueError('ECS cache miss or incompatible action matched key')
    cache = units._cache_location(args.cache, ROOT, (ROOT / 'target').resolve())
    if not cache.is_dir() or set(path.name for path in cache.iterdir()) != {ARCHIVE_NAME}:
        raise ValueError('ECS cache archive is missing or contains extra files')
    archive_path = cache / ARCHIVE_NAME
    with archive_path.open('rb') as handle:
        is_zstd = handle.read(4) == b'\x28\xb5\x2f\xfd'
    with tempfile.TemporaryDirectory(prefix='ecs-restore-', dir=cache.parent) as directory:
        drop_fn = getattr(units, 'drop_vfs_page_cache', None)
        if is_zstd:
            outcome = archive_codec.unpack_and_restore(
                archive_path, Path(directory), ROOT, max_bytes=STAGING_BYTES, consume_source=True,
            )
            if callable(drop_fn):
                outcome['archive_page_cache_drop'] = drop_fn([archive_path], min_bytes=0)
            if not outcome.get('restored') and outcome.get('reason') == 'Cargo configuration paths changed':
                outcome.update(units.cache_restore(
                    ROOT, Path(directory), STAGING_BYTES, consume_source=True,
                    unrelated_members=unrelated_ecs_members,
                ))
        else:
            outcome = unpack_archive(archive_path, Path(directory))
            if callable(drop_fn):
                outcome['archive_page_cache_drop'] = drop_fn([archive_path], min_bytes=0)
            outcome.update(units.cache_restore(
                ROOT, Path(directory), STAGING_BYTES, consume_source=True,
                unrelated_members=unrelated_ecs_members,
            ))
        if callable(drop_fn) and outcome.get('restored'):
            outcome['page_cache_drop'] = drop_fn([(ROOT / 'target').resolve()])
    report.update(outcome)


def observe_save(key, report):
    report.update(saved_confirmed=False, requested_key=key)
    if not ECS_KEY.fullmatch(key or '') or not key.startswith('ecs-workspace-v2-'):
        raise ValueError('ECS cache key is outside the current managed schema')
    maintenance, api = api_client()
    entries = maintenance.validate_inventory(api.list_caches())
    matches = [entry for entry in entries if entry['key'] == key and entry['ref'] == 'refs/heads/main']
    report.update(inventory_complete=True, matching_entries=len(matches))
    if len(matches) != 1 or matches[0]['size_in_bytes'] <= 0:
        report['reason'] = 'saved cache is missing, empty or has ambiguous versions'
        return
    entry = matches[0]
    report.update(saved_confirmed=True, cache_id=entry['id'], cache_version=entry['version'],
                  remote_compressed_bytes=entry['size_in_bytes'], created_at=entry['created_at'])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('identity', 'preflight', 'restore', 'stage', 'observe-save'))
    parser.add_argument('--cache', type=Path)
    parser.add_argument('--state', type=Path)
    parser.add_argument('--report', type=Path)
    parser.add_argument('--repository-budget-bytes', default=os.environ.get('ECS_CACHE_REPOSITORY_BUDGET_BYTES'))
    parser.add_argument('--requested-key')
    parser.add_argument('--matched-key')
    parser.add_argument('--cache-hit', default='')
    parser.add_argument('--key')
    parser.add_argument('--preview', action='store_true', help='measure complete local staging; never permit remote save')
    args = parser.parse_args()
    started = time.monotonic()
    report = dict(mode=args.mode, save=False)
    try:
        if args.mode == 'identity':
            report.update(identity())
        elif args.mode == 'preflight':
            maintenance, api = api_client()
            capacity_context(maintenance, api, configured_budget(args.repository_budget_bytes), report)
        elif args.mode == 'restore':
            restore_cache(args, report)
        elif args.mode == 'observe-save':
            observe_save(args.key, report)
        elif args.mode == 'stage':
            stage_cache(args, configured_budget(args.repository_budget_bytes), report)
    except (OSError, ValueError, KeyError, TypeError, EOFError, tarfile.TarError, subprocess.SubprocessError) as error:
        print('ECS cache unavailable; full build remains enabled: ' + str(error))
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
                for key, value in report.items():
                    if key in ('save', 'prefix', 'key', 'saved_confirmed', 'upload_bound_bytes'):
                        stream.write(f'{key}={str(value).lower() if isinstance(value, bool) else value}\n')
        except OSError:
            report['output_write_failed'] = True
    print(json.dumps(report, sort_keys=True))
    return 0


if __name__ == '__main__':
    raise SystemExit(main())