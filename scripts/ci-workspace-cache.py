#!/usr/bin/env python3
"""Optional ordinary/Formal workspace cache with shared bounded admission.

Trace refs: O7-REQ-d9292810-5229-417f-9fc8-262ee04759c7.
Cargo and the existing test artifacts remain authoritative on every cache miss.
"""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import platform
import re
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


def load(name, filename):
    spec = importlib.util.spec_from_file_location(name, ROOT / 'scripts' / filename)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


units = load('workspace_units', 'ci-test-artifacts.py')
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
        repo_root = Path(__file__).resolve().parent.parent
        for ver in ('1.3.0', '1.2.0', '1.1.0'):
            cand = Path(f'/opt/oasis7-ci/{ver}/bin/oasis7-ci')
            if cand.is_file():
                cls._BIN_CACHE = cand
                return cand
        for prof in ('release', 'debug'):
            cand = repo_root / 'tools' / 'oasis7-ci' / 'target' / prof / 'oasis7-ci'
            if cand.is_file():
                cls._BIN_CACHE = cand
                return cand
        manifest = repo_root / 'tools' / 'oasis7-ci' / 'Cargo.toml'
        subprocess.run(
            ['cargo', 'build', '--manifest-path', str(manifest), '--locked', '--offline'],
            check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
        )
        cls._BIN_CACHE = repo_root / 'tools' / 'oasis7-ci' / 'target' / 'debug' / 'oasis7-ci'
        return cls._BIN_CACHE

    @classmethod
    def _invoke(cls, subcmd: str, *args: str, non_compact_pack: bool = False) -> dict:
        proc = subprocess.run(
            [str(cls._bin()), 'cache-archive', subcmd, *args],
            capture_output=True, text=True,
        )
        if proc.returncode != 0:
            msg = (proc.stderr or proc.stdout or f'cache-archive {subcmd} failed').strip()
            if msg.startswith('ci-cache-archive: '):
                msg = msg[len('ci-cache-archive: '):]
            if non_compact_pack and 'checksum or size changed while packing' in msg:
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
    def pack_archive(cls, staged: Path, destination: Path, max_bytes: int = 10 * 1024 ** 3, *, compact: bool = False) -> dict:
        extra = ('--compact',) if compact else ()
        return cls._invoke(
            'pack',
            '--staged', str(staged),
            '--archive', str(destination),
            '--max-bytes', str(int(max_bytes)),
            *extra,
            non_compact_pack=not compact,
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
    def upload_bound(cls, archive_path: Path, root: Path | None = None) -> dict:
        base = root if root is not None else ROOT
        return cls._invoke('upload-bound', '--archive', str(archive_path), '--root', str(base))


archive = _NativeCacheArchive()
ARCHIVE_NAME = archive.COMPACT_ARCHIVE_NAME
policy = load('workspace_policy', 'ci-cache-policy.py')
maintenance = load('workspace_maintenance', 'ci-cache-maintenance.py')


def temporary(path):
    return units._cache_location(path, ROOT, (ROOT / 'target').resolve())


def workspace_packages():
    return json.loads(subprocess.check_output(
        ['cargo', 'metadata', '--locked', '--no-deps', '--format-version=1'],
        cwd=ROOT, text=True))['packages']


def ordinary_members(packages, variants):
    """Return the conservative local dependency closure, or None for implicit selection."""
    by_name = {pkg.get('name'): pkg for pkg in packages}
    if None in by_name or len(by_name) != len(packages) or not variants:
        return None
    pending = []
    for _, args, _ in variants:
        roots = [value for flag, value in zip(args, args[1:]) if flag in ('-p', '--package')]
        if not roots or '--workspace' in args or '--all' in args or any(
                arg.startswith(('--package=', '-p')) and arg != '-p' for arg in args):
            return None
        if any(name not in by_name for name in roots):
            return None
        pending.extend(roots)
    # --no-deps reports renamed, optional, target, dev and build dependencies
    # under their original names. Follow local non-members (including patches)
    # via the lock graph, including registry paths back to local patches.
    # Name collisions conservatively widen the set.
    edges = {name: {dep['name'] for dep in pkg['dependencies']} for name, pkg in by_name.items()}
    with (ROOT / 'Cargo.lock').open('rb') as handle:
        for package in tomllib.load(handle)['package']:
            edges.setdefault(package['name'], set()).update(
                dep.split(' ', 1)[0] for dep in package.get('dependencies', []))
    selected = set()
    while pending:
        name = pending.pop()
        if name in selected:
            continue
        selected.add(name)
        pending.extend(dep for dep in edges[name] if dep in edges and dep not in selected)
    return {str(Path(by_name[name]['manifest_path']).relative_to(ROOT)) for name in selected & by_name.keys()}


def unrelated_ordinary_members():
    packages = workspace_packages()
    selected = ordinary_members(packages, units.build_variants('ordinary'))
    if selected is None:
        return set()
    return {str(Path(pkg['manifest_path']).relative_to(ROOT)) for pkg in packages} - selected


def fingerprint(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True).encode()).hexdigest()


def ordinary_identity(configuration, source):
    # Version the format explicitly. Logging, admission and compression tuning
    # do not affect Cargo units. Bump this when changing restore semantics.
    configuration['restore_contract'] = 2
    build = {name: configuration.pop(name) for name in
             ('member_manifests', 'variants', 'dependency_graph') if name in configuration}
    variants = []
    for name, args, features in build['variants']:
        args = list(args)
        indices = [i + 1 for i, arg in enumerate(args[:-1]) if arg == '-p']
        for i, package in zip(indices, sorted(args[i] for i in indices)):
            args[i] = package
        for i, flag in enumerate(args[:-1]):
            if flag == '--features':
                args[i + 1] = ','.join(sorted(set(args[i + 1].replace(',', ' ').split())))
        variants.append((name, args, sorted(features)))
    build['variants'] = variants
    if 'root_manifest' in configuration:
        root = configuration['root_manifest']
        # Cargo metadata already expands inherited dependencies for selected members.
        root.get('workspace', {}).pop('dependencies', None)
    components = {tier: {k: fingerprint(v) for k, v in fields.items()}
                  for tier, fields in [('compat', configuration), ('build', build)]}
    compat = f"ordinary-workspace-{VERSIONS['ordinary']}-" + fingerprint(components['compat']) + '-'
    prefix = compat + fingerprint(components['build']) + '-'
    return dict(key=prefix + source, prefix=prefix, compat_prefix=compat, components=components)


def identity(scope):
    packages = workspace_packages()
    variants = units.build_variants(scope)
    files = {'Cargo.toml'}
    member_manifests = sorted(str(Path(pkg['manifest_path']).relative_to(ROOT)) for pkg in packages)
    selected = ordinary_members(packages, variants) if scope == 'ordinary' else None
    if selected is not None:
        # Explicit package selection supersedes member discovery. Preserve resolver,
        # patches and profiles. Shared dependencies are expanded by metadata.
        member_manifests = sorted(selected)
        files.remove('Cargo.toml')
    if scope != 'ordinary':
        files.update(('scripts/ci-workspace-cache.py', 'scripts/ci-rust-cache-toolchains.py'))
        if (ROOT / 'scripts/ci-cache-archive.py').is_file():
            files.add('scripts/ci-cache-archive.py')
        files.update(('Cargo.lock', 'scripts/ci-test-artifacts.py', 'scripts/ci-formal-process-suites.json'))
        files.update(member_manifests)
    files.update(str(path.relative_to(ROOT)) for path in (ROOT / '.cargo').rglob('*') if path.is_file())
    files.update(name for name in ('rust-toolchain', 'rust-toolchain.toml') if (ROOT / name).is_file())
    env = units.build_environment(scope)
    wasm = env.get('OASIS7_WASM_TOOLCHAIN')
    configuration = dict(scope=scope, selection='libraries' if scope == 'ordinary' else 'all',
        cache_schema=units.CACHE_SCHEMA,
        member_manifests=member_manifests,
        platform=dict(os=platform.system(), arch=platform.machine(), image=env.get('ImageOS')),
        rustc=subprocess.check_output(['rustc', '-vV'], cwd=ROOT, text=True),
        cargo=subprocess.check_output(['cargo', '-V'], cwd=ROOT, text=True),
        wasm_rustc=subprocess.check_output(['rustc', '+' + wasm, '-vV'], cwd=ROOT, text=True) if wasm else None,
        variants=variants,
        environment={key: value for key, value in env.items()
                     if (key.startswith(('CARGO_', 'RUST', 'OASIS7_WASM', 'CC_', 'CXX_', 'AR_', 'PKG_CONFIG'))
                         or key in ('CC', 'CXX', 'AR', 'CFLAGS', 'CXXFLAGS', 'CPPFLAGS',
                                    'LDFLAGS', 'LIBRARY_PATH', 'CPATH'))
                     and key not in ('CARGO_BUILD_JOBS', 'CARGO_TERM_COLOR', 'CARGO_NET_RETRY')},
        files={name: units.digest(ROOT / name) for name in sorted(files)})
    if selected is not None:
        manifest = tomllib.loads((ROOT / 'Cargo.toml').read_text(encoding='utf-8'))
        manifest.get('workspace', {}).pop('members', None)
        configuration['root_manifest'] = manifest
        configuration['dependency_graph'] = {
            pkg['name']: sorted(json.dumps({k: dep.get(k) for k in
                ('name', 'rename', 'req', 'kind', 'target', 'optional', 'uses_default_features', 'source')}
                | {'features': sorted(dep.get('features', []))}, sort_keys=True) for dep in pkg['dependencies'])
            for pkg in packages if str(Path(pkg['manifest_path']).relative_to(ROOT)) in selected}
    if scope == 'ordinary' and os.environ.get('ORDINARY_BUILD_IMAGE'):
        configuration['image'] = units.ordinary_build_image()
    source = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()
    if not re.fullmatch('[0-9a-f]{40}', source):
        raise ValueError('workspace source is not a complete Git commit')
    if scope == 'ordinary':
        return ordinary_identity(configuration, source)
    digest = fingerprint(configuration)
    prefix = f'{scope}-workspace-{VERSIONS[scope]}-{digest}-'
    return dict(prefix=prefix, key=prefix + source)


def current_key(scope, key):
    return policy.is_current_key(key) and policy.family_for_key(key) == scope


def supported_key(scope, key):
    return current_key(scope, key) or (scope == 'ordinary' and policy.family_for_key(key) == scope
                                       and key.startswith('ordinary-workspace-v1-'))


def trusted_writer(scope, key, *, retry=False):
    repository, sha = os.environ.get('GITHUB_REPOSITORY', ''), os.environ.get('GITHUB_SHA', '')
    event = os.environ.get('GITHUB_EVENT_NAME', '')
    allowed_workflow_refs = {f'{repository}/{wf}@refs/heads/main' for wf in WORKFLOWS}
    if scope == 'ordinary' and event in ('push', 'schedule'):
        allowed_workflow_refs.add(f'{repository}/.github/workflows/ordinary-cache.yml@refs/heads/main')
    if (os.environ.get('GITHUB_ACTIONS') != 'true' or os.environ.get('GITHUB_REF') != 'refs/heads/main'
            or os.environ.get('GITHUB_JOB') != ('ordinary-cache-retry' if retry else WRITERS[scope])
            or event not in ('push', 'schedule', 'workflow_dispatch')
            or os.environ.get('GITHUB_WORKFLOW_SHA') != sha or not re.fullmatch('[0-9a-f]{40}', sha)
            or os.environ.get('GITHUB_WORKFLOW_REF') not in allowed_workflow_refs
            or not supported_key(scope, key) or not key.endswith('-' + sha)
            or os.environ.get('ACTIONS_CACHE_MODE', 'write') not in ('write', 'write-only')):
        raise ValueError('workspace staging requires the matching current trusted main Rust writer')
    if event == 'workflow_dispatch':
        try:
            payload = json.loads(Path(os.environ.get('GITHUB_EVENT_PATH', '')).read_text())
            full = payload.get('inputs', {}).get('run_mode') == 'full'
        except (OSError, ValueError, AttributeError):
            full = False
        if not full:
            raise ValueError('manual workspace staging requires run_mode=full')


def api_client():
    return maintenance.GitHubApi(os.environ.get('GITHUB_REPOSITORY'), os.environ.get('CACHE_INVENTORY_TOKEN'))


def read_state(args):
    state = json.loads(temporary(args.state).read_text())
    if (state.get('checkout') != str(ROOT) or state.get('target') != str((ROOT / 'target').resolve())
            or state.get('selection', 'all') != ('libraries' if args.scope == 'ordinary' else 'all')):
        raise ValueError('workspace state has a different checkout, target or unit selection')
    return state


def bounded_library_state(state, maximum, report):
    """Retain whole recorded units, never an arbitrary prefix of their files.

    When recorded, the ordinary baseline is the only optional unit set:
    full-fast variants do not consume spare budget. Order eligible units by
    oldest first (foundation dependencies), then size and stable paths. Legacy
    captures without baseline metadata retain oldest-first across all units. This is a packing heuristic, not an
    assertion about compilation savings. Generators, unhashed outputs and
    cross-unit hard links stay together.
    """
    if (state.get('schema_version') != units.CACHE_SCHEMA or state.get('complete') is not True
            or state.get('selection') != 'libraries' or type(maximum) is not int or maximum <= 0):
        raise ValueError('bounded selection requires a complete library state and positive budget')
    target = Path(state['target'])
    files, directories = set(state['files']), set(state['directories'])
    fingerprints, builds = {}, set()
    for name in directories:
        path = Path(name)
        units._cache_path(target, name)
        match = re.fullmatch(r'(.+)-([0-9a-f]{16})', path.name)
        if not match or path.parent.name not in ('.fingerprint', 'build'):
            raise ValueError('unsupported bounded Cargo unit directory: ' + name)
        unit = (path.parent.parent.as_posix(), match[2])
        if path.parent.name == 'build':
            builds.add(name)
        elif unit in fingerprints:
            raise ValueError('ambiguous bounded Cargo unit hash: ' + name)
        else:
            fingerprints[unit] = name
    baseline = state.get('ordinary_baseline_units', [])
    if (not isinstance(baseline, list) or any(not isinstance(name, str) for name in baseline)
            or len(baseline) != len(set(baseline)) or not set(baseline) <= set(fingerprints.values())):
        raise ValueError('ordinary baseline must name unique recorded Cargo fingerprints')
    baseline = set(baseline)
    # The existing recorder has already resolved the unique unhashed library
    # fingerprint. Pin every observed unit of that package rather than guessing
    # which public filename belongs to which feature variant.
    unhashed, pinned_packages = set(), set()
    for entry in state.get('unhashed_libraries', {}).values():
        profile = Path(entry['profile'])
        pinned_packages.add((profile.as_posix(), entry['package']))
        for filename in entry['filenames']:
            output = Path(filename)
            unhashed.update((filename, (profile / 'deps' / output.name).as_posix()))
            if output.parent.name != 'deps':
                unhashed.add(output.with_suffix('.d').as_posix())
        unhashed.add((profile / 'deps' / (entry['name'] + '.d')).as_posix())
    groups = {name: dict(files=set(), directories={name}) for name in fingerprints.values()}
    support = dict(files=set(), directories=set(builds))
    build_units = {(Path(name).parent.parent.as_posix(), Path(name).name) for name in builds}
    pinned = set()
    for unit, name in fingerprints.items():
        package = Path(name).name.rsplit('-', 1)[0]
        if (unit[0], package) in pinned_packages or (unit[0], Path(name).name) in build_units:
            pinned.add(name)
    # Public library aliases have no hash. Bind them through the same inode
    # as a recorded deps output, then attach only their recorded dep-info.
    public_owners, recorded_inodes = {}, {}
    for name in files:
        path = Path(name)
        info = units._cache_path(target, name).stat()
        match = re.fullmatch(r'.+-([0-9a-f]{16})(?:\..+)?', path.name)
        unit = (path.parent.parent.as_posix(), match[1]) if match else None
        if path.parent.name == 'deps' and unit in fingerprints:
            key = (path.parent.parent.as_posix(), info.st_dev, info.st_ino)
            recorded_inodes.setdefault(key, set()).add(fingerprints[unit])
    for name in files:
        path = Path(name)
        if path.parent.name == 'deps' or path.suffix == '.d' or name in unhashed:
            continue
        info = units._cache_path(target, name).stat()
        owners = recorded_inodes.get((path.parent.as_posix(), info.st_dev, info.st_ino), set()).copy()
        if len(owners) > 1:
            raise ValueError('ambiguous bounded public Cargo output: ' + name)
        if owners:
            owner = owners.pop()
            public_owners[name] = owner
            dep_info = path.with_suffix('.d').as_posix()
            if dep_info in files:
                previous = public_owners.setdefault(dep_info, owner)
                if previous != owner:
                    raise ValueError('ambiguous bounded public Cargo dep-info: ' + dep_info)
    for name in files:
        path = Path(name)
        units._cache_path(target, name)
        if any(path.is_relative_to(Path(directory)) for directory in builds) or name in unhashed:
            support['files'].add(name)
            continue
        if name in public_owners:
            groups[public_owners[name]]['files'].add(name)
            continue
        match = re.fullmatch(r'.+-([0-9a-f]{16})(?:\..+)?', path.name)
        unit = (path.parent.parent.as_posix(), match[1]) if match else None
        if path.parent.name != 'deps' or unit not in fingerprints:
            raise ValueError('unbound bounded Cargo output: ' + name)
        groups[fingerprints[unit]]['files'].add(name)
    # An unassigned fingerprint is allowed only for a pinned generator or
    # unhashed library, not as a fabricated complete unit without outputs.
    if any(not group['files'] and name not in pinned for name, group in groups.items()):
        raise ValueError('bounded Cargo fingerprint has no recorded output')
    groups['support'] = support
    pinned.add('support')
    inodes = {}
    for name, group in groups.items():
        selected = {file: units._cache_path(target, file).stat() for file in group['files']}
        for directory in group['directories']:
            path = units._cache_path(target, directory)
            children, _ = units._cache_walk(path)
            selected.update({(Path(directory) / child).as_posix(): info for child, info in children.items()})
        group['bytes'] = sum(info.st_size for info in selected.values())
        group['stamp'] = max((info.st_mtime_ns for info in selected.values()), default=0)
        for info in selected.values():
            inodes.setdefault((info.st_dev, info.st_ino), set()).add(name)
    # Do not break aliases crossing two otherwise separate fingerprint units.
    for owners in inodes.values():
        if len(owners) > 1:
            pinned.update(owners)
    retained = set(pinned)
    used = sum(groups[name]['bytes'] for name in retained)
    if used > maximum:
        raise ValueError('mandatory Cargo support units exceed bounded staging budget')
    has_baseline = 'ordinary_baseline_units' in state
    ordered = sorted(
        (baseline if has_baseline else set(groups)) - pinned,
        key=lambda name: (groups[name]['stamp'], groups[name]['bytes'], name),
    )
    for name in ordered:
        if used + groups[name]['bytes'] <= maximum:
            retained.add(name)
            used += groups[name]['bytes']
    chosen_files = sorted({file for name in retained for file in groups[name]['files']})
    chosen_dirs = sorted({directory for name in retained for directory in groups[name]['directories']})
    if not chosen_files or not chosen_dirs:
        raise ValueError('no complete Cargo library unit fits bounded staging budget')
    omitted = sorted(set(groups) - retained)
    omitted_baseline = sorted(baseline - retained)
    selection_policy = ('whole-units-ordinary-baseline-only-v3' if has_baseline
                        else 'whole-units-oldest-v2')
    report.update(selection_policy=selection_policy, selection_budget_bytes=maximum,
                  selection_candidate_bytes=sum(group['bytes'] for group in groups.values()),
                  selection_retained_bytes=used, retained_unit_groups=len(retained - {'support'}),
                  omitted_unit_groups=len(omitted), omitted_unit_samples=omitted[:50],
                  omitted_unit_samples_truncated=len(omitted) > 50,
                  ordinary_baseline_unit_groups=len(baseline),
                  ordinary_baseline_bytes=sum(groups[name]['bytes'] for name in baseline),
                  retained_ordinary_baseline_unit_groups=len(baseline & retained),
                  retained_ordinary_baseline_bytes=sum(groups[name]['bytes'] for name in baseline & retained),
                  omitted_ordinary_baseline_unit_groups=len(omitted_baseline),
                  omitted_ordinary_baseline_unit_samples=omitted_baseline[:50],
                  omitted_ordinary_baseline_unit_samples_truncated=len(omitted_baseline) > 50)
    # Preserve the complete input snapshot and ownership map. An omitted unit
    # has no restored fingerprint; Cargo remains responsible for rebuilding it
    # and propagating its invalidation to all dependent units.
    chosen = dict(state, files=chosen_files, directories=chosen_dirs)
    if 'ordinary_baseline_units' in state:
        chosen['ordinary_baseline_units'] = sorted(baseline & retained)
    return chosen


def measure_cache(args, report, *, state=None):
    if state is None:
        state = read_state(args)
    report.update(units.cache_stage(state, temporary(args.cache),
                  policy.FAMILIES[args.scope]['staging_bytes'], measure_only=True), save=False)
    report['full_selection_raw_bytes'] = report.get('raw_bytes')
    if (args.scope == 'ordinary'
            and ((report.get('eligible') and 'ordinary_baseline_units' in state)
                 or report.get('raw_bytes', 0) > policy.FAMILIES['ordinary']['staging_bytes'])):
        state = bounded_library_state(state, policy.FAMILIES['ordinary']['staging_bytes'], report)
        report.update(units.cache_stage(state, temporary(args.cache),
                      policy.FAMILIES['ordinary']['staging_bytes'], measure_only=True), save=False)
    return state


def dependency_reserve(api, entries, pending, report):
    """Estimate unfinished main writers from their most recent nonempty archive."""
    ceiling = policy.DEPENDENCY_ROTATION_HEADROOM_BYTES
    prefixes = ['ci-ordinary-image-'] if pending else []
    writers = {
        'rust-image-native-cache': maintenance.RUST_IMAGE_DEPENDENCY_NAMESPACE,
        'ordinary-dependency-warmup': 'ci-ordinary-image-',
        'web-wasm-cache': 'ci-rust-release-web-',
        'windows-qualification-cache': 'ci-rust-windows-',
        'formal-debug-build-trusted': 'ci-formal-debug-',
        'formal-endpoint-build-trusted': 'ci-formal-endpoint-',
    }
    try:
        for run in api.list_active_runs():
            if run.get('head_branch') != 'main' or run['path'] not in (*WORKFLOWS, '.github/workflows/rust-cache.yml'):
                continue
            for page in range(1, 11):
                data = api.request('GET', f"/actions/runs/{run['id']}/jobs?per_page=100&page={page}")
                for job in data['jobs']:
                    name = job['name'].split(' / ')[-1].split(' (')[0]
                    if job['status'] == 'completed':
                        continue
                    if name == 'rust-image-component-cache':
                        profile = job['name'].partition(' (')[2].split(',')[0].rstrip(')')
                        prefixes.append({'native': 'ci-rust-build-components-', 'net': 'ci-rust-wasm-build-',
                                         'support': 'ci-rust-package-runtime-'}.get(profile, 'unknown-component'))
                    elif name in writers:
                        prefixes.append(writers[name])
                    elif name == WRITERS['ordinary'] and str(run['id']) != os.getenv('GITHUB_RUN_ID'):
                        prefixes.append('ci-ordinary-image-')
                if page * 100 >= data['total_count']:
                    break
            else:
                raise ValueError('truncated dependency writer list')
    except (ValueError, KeyError, TypeError, OSError):
        report['dependency_reserve_basis'] = 'writer inventory unavailable'
        return ceiling
    report['pending_dependency_prefixes'] = prefixes
    newest = sorted(entries, key=lambda item: item['created_at'], reverse=True)
    return min(ceiling, sum(next((item['size_in_bytes'] for item in newest
                                 if item['ref'] == policy.MAIN_REF and item['size_in_bytes'] > 0
                                 and item['key'].startswith('v0-rust-' + prefix)), ceiling)
                            for prefix in prefixes))


def admit_ordinary(payload, key, budget, report, pending):
    api = api_client()
    entries = policy.capacity_context(maintenance, api, budget, report)
    reserved = dependency_reserve(api, entries, pending, report)
    report.update(policy.writer_policy(entries, key, report['upload_bound_bytes'],
                                     report['effective_repository_budget_bytes'],
                                     reserved_repository_bytes=reserved))
    if (report.get('reason') in ('dependency rotation headroom', 'repository cache capacity gap',
                                 'ordinary main family rotation budget')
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
    # Legacy callers without a dependency signal keep the conservative reserve.
    dynamic = args.scope == 'ordinary' and 'ORDINARY_DEPENDENCY_PENDING' in os.environ
    reserved = (policy.DEPENDENCY_ROTATION_HEADROOM_BYTES
                if os.environ.get('GITHUB_EVENT_NAME') in ('schedule', 'workflow_dispatch') else 0)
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
    # At most three local packs. A capacity handoff never repeats a remote write.
    # Raw bytes do not predict compression. A measured upload miss narrows the
    # ordinary unit selection and is checked again by the same archive bounds.
    for attempt in range(3 if args.scope == 'ordinary' else 1):
        with tempfile.TemporaryDirectory(prefix='workspace-stage-', dir=cache.parent) as directory:
            staged = Path(directory) / 'units'
            result = units.cache_stage(state, staged, maximum)
            report.update(result, save=False)
            if not result.get('save'):
                return
            if requested.get('components'):
                path = staged / 'manifest.json'
                manifest = json.loads(path.read_text())
                manifest['components'] = requested['components']
                path.write_text(json.dumps(manifest, sort_keys=True) + '\n')
            report.update(archive.pack_archive(staged, payload, maximum, compact=True))
        report.update(archive.upload_bound(payload, root=ROOT))
        bound = report['upload_bound_bytes']
        limit = policy.FAMILIES[args.scope]['max_upload_bytes']
        report['pack_attempts'].append(dict(raw_bytes=report['raw_bytes'], upload_bound_bytes=bound))
        if bound <= limit or args.scope != 'ordinary' or attempt == 2:
            break
        selection_maximum = min(selection_maximum - 1, report['raw_bytes'] * limit * 9 // (bound * 10))
        payload.unlink(missing_ok=True)
        state = bounded_library_state(captured, selection_maximum, report)
    # The preflight observation is not a reservation; staging can take minutes.
    if units._cache_inputs(ROOT) != state['inputs']:
        raise ValueError('source inputs changed while packing the workspace cache')
    if dynamic:
        admit_ordinary(payload, key, budget, report, os.environ['ORDINARY_DEPENDENCY_PENDING'] != 'false')
    else:
        entries = policy.capacity_context(maintenance, api_client(), budget, report)
        report.update(policy.writer_policy(entries, key, report['upload_bound_bytes'],
                                         report['effective_repository_budget_bytes'],
                                         reserved_repository_bytes=reserved))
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
    maximum = policy.FAMILIES[args.scope]['staging_bytes']
    cache = temporary(args.cache)
    if not cache.is_dir() or set(path.name for path in cache.iterdir()) != {ARCHIVE_NAME}:
        raise ValueError('workspace cache archive is missing or contains extra files')
    with tempfile.TemporaryDirectory(prefix='workspace-restore-', dir=cache.parent) as directory:
        report.update(archive.unpack_archive(cache / ARCHIVE_NAME, Path(directory), maximum))
        if args.scope == 'ordinary' and (Path(directory) / 'manifest.json').is_file():
            previous = json.loads((Path(directory) / 'manifest.json').read_text()).get('components')
            if previous is not None:
                if (not isinstance(previous, dict)
                        or any(not isinstance(previous.get(tier), dict) for tier in ('compat', 'build'))
                        or args.matched_key.split('-')[-3:-1] !=
                        [fingerprint(previous['compat']), fingerprint(previous['build'])]):
                    raise ValueError('workspace component digests disagree with matched key')
                current = identity('ordinary')['components']
                report['changed_components'] = sorted(
                    f'{tier}.{field}' for tier, fields in current.items()
                    for field, digest in fields.items() if previous.get(tier, {}).get(field) != digest)
        report.update(units.cache_restore(ROOT, Path(directory), maximum, consume_source=True,
            unrelated_members=unrelated_ordinary_members if args.scope == 'ordinary' else None))


_PUSH_SELECTION_WAIT_SECONDS = (5, 10, 15, 15, 15)
_PRE_WRITER_JOBS = frozenset(('periodic-admission', 'main-fast-admission', 'select'))
_ACTIVE_WRITER_PIPELINE_JOBS = frozenset((
    WRITERS['ordinary'],
    'ordinary-dependency-warmup',
    'cache-bootstrap-maintenance',
    'cache-maintenance',
    'ordinary-cache-retry',
))
_FORMAL_TRUSTED_WRITER_JOBS = frozenset(('formal-debug-build-trusted', 'formal-endpoint-build-trusted'))


def _ordinary_prefix_present(entries, requested):
    return any(
        entry['ref'] == 'refs/heads/main' and entry['size_in_bytes'] > 0
        and current_key('ordinary', entry['key']) and entry['key'].startswith(requested['prefix'])
        for entry in entries
    )


def _is_api_budget_exhausted(error):
    return (isinstance(error, maintenance.MaintenanceError)
            and str(error) == 'cache API request/time budget exhausted')


def _inspect_active_ordinary_writer(api, run_id):
    writer_conclusions = set()
    maintenance_conclusions = set()
    retry_completed = False
    formal_writers_active = False
    pending_selection = False
    total_jobs = 0
    page = 1
    while page <= 10:
        data = api.request('GET', f'/actions/runs/{run_id}/jobs?per_page=100&page={page}')
        if (not isinstance(data, dict) or not isinstance(data.get('jobs'), list)
                or type(data.get('total_count')) is not int):
            raise ValueError('invalid active writer jobs response')
        jobs = data['jobs']
        total_jobs += len(jobs)
        for job in jobs:
            if not isinstance(job, dict) or not isinstance(job.get('name'), str):
                raise ValueError('invalid active writer job entry')
            leaf = job['name'].split(' / ')[-1]
            if leaf in _ACTIVE_WRITER_PIPELINE_JOBS:
                if job.get('status') != 'completed':
                    return 'active_writer', False
                if leaf == WRITERS['ordinary']:
                    writer_conclusions.add(job.get('conclusion'))
                elif leaf == 'cache-maintenance':
                    maintenance_conclusions.add(job.get('conclusion'))
                elif leaf == 'ordinary-cache-retry':
                    retry_completed = True
            elif leaf in _FORMAL_TRUSTED_WRITER_JOBS and job.get('status') != 'completed':
                formal_writers_active = True
            elif leaf in _PRE_WRITER_JOBS and job.get('status') != 'completed':
                pending_selection = True
        if page * 100 >= data['total_count']:
            break
        page += 1
    else:
        raise ValueError('active writer jobs exceed pagination budget')
    if 'success' in writer_conclusions:
        if retry_completed:
            return 'settled_no_writer', True
        if maintenance_conclusions and 'success' not in maintenance_conclusions:
            return 'settled_no_writer', True
        # Hold while formal writers / cache-maintenance / ordinary-cache-retry handoff is still in flight.
        _ = formal_writers_active
        return 'active_writer', True
    if writer_conclusions:
        return 'settled_no_writer', False
    if total_jobs == 0 or pending_selection:
        return 'pending_selection', False
    return 'settled_no_writer', False


def production_decision(api, requested):
    entries = maintenance.validate_inventory(api.list_caches())
    if _ordinary_prefix_present(entries, requested):
        return 'present'
    active_runs = api.list_active_runs()
    recheck_inventory = False
    is_push = os.environ.get('GITHUB_EVENT_NAME') == 'push'
    try:
        for run in active_runs:
            if (run['path'] in WORKFLOWS and run['head_sha'] == requested['key'][-40:]
                    and run.get('head_branch') == 'main' and run.get('event') in ('push', 'schedule', 'workflow_dispatch')):
                state, writer_succeeded = _inspect_active_ordinary_writer(api, run['id'])
                recheck_inventory = recheck_inventory or writer_succeeded
                if state == 'active_writer':
                    return 'deferred'
                if state == 'pending_selection' and is_push:
                    # Push may race selection; wait within the API budget until
                    # selection either launches or skips the trusted writer.
                    for delay in _PUSH_SELECTION_WAIT_SECONDS:
                        deadline = getattr(api, 'deadline', None)
                        used_requests = getattr(api, 'requests', None)
                        if (isinstance(deadline, (int, float))
                                and deadline - time.monotonic() <= delay + 30):
                            return 'deferred'
                        if (isinstance(used_requests, int)
                                and used_requests + 15 >= maintenance.MAX_REQUESTS):
                            return 'deferred'
                        time.sleep(delay)
                        recheck_inventory = True
                        run_state = api.request('GET', f"/actions/runs/{run['id']}")
                        if not isinstance(run_state, dict):
                            raise ValueError('invalid active workflow run response')
                        if run_state.get('status') == 'completed':
                            break
                        state, writer_succeeded = _inspect_active_ordinary_writer(api, run['id'])
                        recheck_inventory = recheck_inventory or writer_succeeded
                        if state == 'active_writer':
                            return 'deferred'
                        if state == 'settled_no_writer':
                            break
                    else:
                        return 'deferred'
        if (recheck_inventory
                and _ordinary_prefix_present(maintenance.validate_inventory(api.list_caches()), requested)):
            return 'present'
    except maintenance.MaintenanceError as error:
        if _is_api_budget_exhausted(error):
            return 'deferred'
        raise
    return 'produce'


def observe_save(scope, key, report):
    report.update(saved_confirmed=False, requested_key=key)
    if not current_key(scope, key):
        raise ValueError('workspace key is outside the current family schema')
    entries = maintenance.validate_inventory(api_client().list_caches())
    matches = [entry for entry in entries if entry['key'] == key and entry['ref'] == 'refs/heads/main']
    report.update(inventory_complete=True, matching_entries=len(matches))
    if len(matches) != 1 or matches[0]['size_in_bytes'] <= 0:
        report['reason'] = 'saved cache is missing, empty or has ambiguous versions'
        return
    entry = matches[0]
    report.update(saved_confirmed=True, cache_id=entry['id'], cache_version=entry['version'],
                  remote_compressed_bytes=entry['size_in_bytes'], created_at=entry['created_at'])


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('identity', 'retry', 'probe', 'preflight', 'measure', 'restore', 'stage', 'observe-save'))
    parser.add_argument('--scope', choices=tuple(WRITERS), required=True)
    parser.add_argument('--cache', type=Path)
    parser.add_argument('--state', type=Path)
    parser.add_argument('--report', type=Path)
    parser.add_argument('--repository-budget-bytes', default=os.environ.get('CI_CACHE_REPOSITORY_BUDGET_BYTES'))
    parser.add_argument('--requested-key')
    parser.add_argument('--matched-key')
    parser.add_argument('--cache-hit', default='')
    parser.add_argument('--key')
    args = parser.parse_args(argv)
    started = time.monotonic()
    report = dict(mode=args.mode, scope=args.scope, save=False)
    try:
        if args.mode == 'identity':
            report.update(identity(args.scope))
        elif args.mode == 'retry':
            retry_cache(args, policy.configured_budget(args.repository_budget_bytes), report)
        elif args.mode == 'probe':
            requested = identity('ordinary')
            report.update(requested)
            report['decision'] = production_decision(api_client(), requested)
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
                for key, value in report.items():
                    if key in ('save', 'retry_digest', 'decision', 'prefix', 'compat_prefix', 'key', 'saved_confirmed', 'upload_bound_bytes'):
                        stream.write(f'{key}={str(value).lower() if isinstance(value, bool) else value}\n')
        except OSError:
            report['output_write_failed'] = True
    omitted_baseline = report.get('omitted_ordinary_baseline_unit_groups', 0)
    if omitted_baseline:
        prefix = '::warning::' if os.environ.get('GITHUB_ACTIONS') == 'true' else 'Warning: '
        print(
            f"{prefix}ordinary workspace cache omitted {omitted_baseline} baseline unit group(s) "
            f"(baseline={report.get('ordinary_baseline_bytes')} B, "
            f"budget={report.get('selection_budget_bytes')} B)"
        )
    print(json.dumps(report, sort_keys=True))
    return int(args.mode == 'probe' and not report.get('decision'))


if __name__ == '__main__':
    raise SystemExit(main())
