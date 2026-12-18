#!/usr/bin/env python3
"""Build once and run native test executables without Cargo on consumers."""
import argparse
from datetime import datetime, timezone
from concurrent.futures import FIRST_COMPLETED, ThreadPoolExecutor, wait
from contextlib import ExitStack, contextmanager
import errno
import gzip
import hashlib
import io
import json
import os
import platform
from pathlib import Path
import re
import shutil
import signal
import socket
import stat
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import tomllib
import urllib.error
import urllib.parse
import urllib.request

import shlex


def _load_scope_config(scope_config=None):
    config_path = Path(scope_config) if scope_config is not None else Path(__file__).resolve().parent / 'ci-required-scope.json'
    if not config_path.is_file():
        return {}
    loaded = json.loads(config_path.read_text(encoding='utf-8'))
    return loaded if isinstance(loaded, dict) else {}


def _load_scope_capabilities(scope_config=None):
    caps = _load_scope_config(scope_config).get('package_capabilities')
    return caps if isinstance(caps, dict) else {}


_DEFAULT_SCOPE_CONFIG = _load_scope_config()
_DEFAULT_CAPS = _DEFAULT_SCOPE_CONFIG.get('package_capabilities') if isinstance(_DEFAULT_SCOPE_CONFIG.get('package_capabilities'), dict) else {}
_BUILTIN_TEST_FIXTURE_OWNERS = frozenset(
    pkg for pkg, cap in _DEFAULT_CAPS.items()
    if isinstance(cap, dict) and 'builtin_test_modules' in (cap.get('host_docker_wasm_fixtures') or ())
)
_PREVIEW_PROVIDER_FIXTURE_OWNERS = frozenset(
    pkg for pkg, cap in _DEFAULT_CAPS.items()
    if isinstance(cap, dict) and 'provider_preview_wasm' in (cap.get('host_docker_wasm_fixtures') or ())
)
_DEFAULT_LOGICAL_ALIASES = {
    pkg: slh['logical_alias']
    for pkg, cap in _DEFAULT_CAPS.items()
    if isinstance(cap, dict) and isinstance(slh := cap.get('splittable_lib_harness'), dict)
    and isinstance(slh.get('logical_alias'), str)
}
_COMPACT_EXCLUDED_PACKAGES = frozenset(
    pkg for pkg, cap in _DEFAULT_CAPS.items()
    if isinstance(cap, dict) and cap.get('compact_non_runtime_excluded') is True
)
_UNIVERSAL_V2_ANCHORS = frozenset(
    pkg for pkg, cap in _DEFAULT_CAPS.items()
    if isinstance(cap, dict) and isinstance(slh := cap.get('splittable_lib_harness'), dict)
    and slh.get('universal_v2_anchor') is True
)
_SPLITTABLE_LIB_PACKAGES = frozenset(
    pkg for pkg, cap in _DEFAULT_CAPS.items()
    if isinstance(cap, dict) and isinstance(cap.get('splittable_lib_harness'), dict)
)
_PRIMARY_RUNTIME_PACKAGE = next(iter(sorted(_UNIVERSAL_V2_ANCHORS)), None)


class ProviderArtifact:
    subprocess = subprocess
    MODULE = 'module.runtime.local-test-provider'
    MANIFEST = 'crates/oasis7_builtin_wasm_modules/local_test_provider/Cargo.toml'
    TARGET = 'wasm32-unknown-unknown'
    DIRECTORY = 'preview-provider'
    VARIABLES = ('OASIS7_PREVIEW_TEST_PROVIDER_WASM', 'OASIS7_PREVIEW_TEST_PROVIDER_METADATA')


    @staticmethod
    def digest(path):
        return hashlib.sha256(path.read_bytes()).hexdigest()


    @staticmethod
    def checked(root, relative):
        if not isinstance(relative, str) or not relative or Path(relative).is_absolute() or any(p in ('', '.', '..') for p in relative.split('/')):
            raise ValueError('invalid provider artifact path')
        path = root / relative
        cursor = root
        for part in relative.split('/'):
            cursor /= part
            if cursor.is_symlink():
                raise ValueError('provider artifact symlink')
        if not path.is_file() or not path.resolve().is_relative_to(root.resolve()):
            raise ValueError('provider material missing or outside root')
        return path


    @staticmethod
    def verify_metadata(root, bundle, paths):
        subprocess.run([str(paths['checker']), '--verify-provider-artifact', str(root),
                        str(paths['wasm']), str(paths['metadata']), str(paths['receipt'])],
                       cwd=root, check=True, env=dict(os.environ, LD_LIBRARY_PATH=str(bundle / ProviderArtifact.DIRECTORY / 'lib') + os.pathsep + os.environ.get('LD_LIBRARY_PATH', '')))


    @staticmethod
    def tree_digest(root):
        hasher = hashlib.sha256(subprocess.check_output(['git', 'diff', '--binary', 'HEAD'], cwd=root))
        hasher.update(subprocess.check_output(['git', 'rev-parse', 'HEAD^{tree}'], cwd=root))
        for name in sorted(subprocess.check_output(['git', 'ls-files', '--others', '--exclude-standard', '-z'], cwd=root).decode().split('\0')):
            if name:
                hasher.update(name.encode() + b'\0')
                hasher.update(ProviderArtifact.checked(root, name).read_bytes())
        return hasher.hexdigest()


    @staticmethod
    def identity(root):
        tested = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=root, text=True).strip()
        return {'tested_sha': tested, 'source_sha': os.environ.get('SOURCE_SHA', tested), 'checkout_tree_sha256': ProviderArtifact.tree_digest(root)}


    @staticmethod
    def build_checker(root, bundle, relative_directory):
        directory = bundle / relative_directory
        directory.mkdir(parents=True, exist_ok=True)
        files = {}
        checker_spec = _load_scope_config().get('provider_artifact_checker') or _DEFAULT_SCOPE_CONFIG.get('provider_artifact_checker', {})
        checker_pkg = checker_spec.get('package')
        checker_bin = checker_spec.get('bin')
        checker_features = checker_spec.get('features') or ()
        if not isinstance(checker_pkg, str) or not checker_pkg or not isinstance(checker_bin, str) or not checker_bin:
            raise ValueError('missing provider_artifact_checker in ci-required-scope.json')
        cmd = ['cargo', 'build', '--locked', '-p', checker_pkg]
        if checker_features:
            cmd.extend(['--features', ','.join(checker_features)])
        cmd.extend(['--bin', checker_bin])
        subprocess.run(cmd, cwd=root, check=True, env={key: value for key, value in os.environ.items() if key != 'RUSTC_WRAPPER'})
        checker = checker_bin + ('.exe' if os.name == 'nt' else '')
        files['checker'] = f'{relative_directory}/{checker}'
        shutil.copy2(root / 'target/debug' / checker, bundle / files['checker'])
        libraries = []
        if sys.platform == 'linux':
            linked = subprocess.run(['ldd', str(bundle / files['checker'])], text=True, capture_output=True, check=True)
            for line in linked.stdout.splitlines():
                fields = line.split()
                if '=>' in fields and len(fields) > 2 and fields[2].startswith(str(root / 'target') + '/'):
                    library = Path(fields[2])
                    relative = f'{relative_directory}/lib/{library.name}'
                    (directory / 'lib').mkdir(exist_ok=True)
                    shutil.copy2(library, bundle / relative)
                    libraries.append({'path': relative, 'sha256': ProviderArtifact.digest(bundle / relative)})
        return files, libraries


    @staticmethod
    def _clean_nested_target(root, manifest_relative, existed_before):
        if existed_before:
            return
        nested_target = root / Path(manifest_relative).parent / 'target'
        if nested_target.is_symlink():
            nested_target.unlink()
        elif nested_target.exists():
            shutil.rmtree(nested_target)

    @staticmethod
    def build_checker_record(root, bundle, relative_directory):
        checker_files, libraries = ProviderArtifact.build_checker(root, bundle, relative_directory)
        return dict(
            files={key: {'path': name, 'sha256': ProviderArtifact.digest(ProviderArtifact.checked(bundle, name))}
                   for key, name in checker_files.items()},
            libraries=libraries,
        )

    @staticmethod
    def build_wasm_only(root, bundle, expected):
        directory = bundle / ProviderArtifact.DIRECTORY
        directory.mkdir(parents=True, exist_ok=False)
        before = ProviderArtifact.identity(root)
        if any(before[key] != expected[key] for key in ('tested_sha', 'source_sha')):
            raise ValueError('provider producer source differs from native identity')
        (root / 'target').mkdir(exist_ok=True)
        provider_target = root / Path(ProviderArtifact.MANIFEST).parent / 'target'
        nested_existed = provider_target.exists() or provider_target.is_symlink()
        try:
            with tempfile.TemporaryDirectory(prefix='ci-preview-provider-', dir=root / 'target') as temporary:
                subprocess.run(['bash', str(root / 'scripts/build-wasm-module.sh'), '--candidate-build',
                                '--manifest-path', ProviderArtifact.MANIFEST, '--out-dir', temporary,
                                '--module-id', ProviderArtifact.MODULE, '--profile', 'release'], cwd=root, check=True)
                for suffix in ('.wasm', '.metadata.json', '.build-receipt.json'):
                    shutil.copy2(Path(temporary) / (ProviderArtifact.MODULE + suffix), directory / (ProviderArtifact.MODULE + suffix))
        finally:
            ProviderArtifact._clean_nested_target(root, ProviderArtifact.MANIFEST, nested_existed)
        if ProviderArtifact.identity(root) != before:
            raise ValueError('provider source changed during official build')
        wasm_files = {
            kind: {
                'path': f'{ProviderArtifact.DIRECTORY}/{ProviderArtifact.MODULE}{suffix}',
                'sha256': ProviderArtifact.digest(ProviderArtifact.checked(bundle, f'{ProviderArtifact.DIRECTORY}/{ProviderArtifact.MODULE}{suffix}')),
            }
            for kind, suffix in (('wasm', '.wasm'), ('metadata', '.metadata.json'), ('receipt', '.build-receipt.json'))
        }
        return before, wasm_files

    @staticmethod
    def build(root, bundle, expected):
        before, wasm_files = ProviderArtifact.build_wasm_only(root, bundle, expected)
        checker = ProviderArtifact.build_checker_record(root, bundle, ProviderArtifact.DIRECTORY)
        if ProviderArtifact.identity(root) != before:
            raise ValueError('provider source changed during official build')
        files = dict(wasm_files, **checker['files'])
        record = dict(before, libraries=checker['libraries'], files=files)
        ProviderArtifact.validate(root, bundle, record, expected)
        return record


    @staticmethod
    def validate(root, bundle, record, expected):
        if not isinstance(record, dict) or any(record.get(key) != expected[key] for key in ('tested_sha', 'source_sha')):
            raise ValueError('provider tested/source identity mismatch')
        if record.get('checkout_tree_sha256') != ProviderArtifact.tree_digest(root):
            raise ValueError('provider checkout tree differs')
        if set(record.get('files', {})) != {'wasm', 'metadata', 'receipt', 'checker'}:
            raise ValueError('provider artifact pair incomplete')
        libraries = record.get('libraries')
        if not isinstance(libraries, list):
            raise ValueError('provider checker libraries missing')
        seen = set()
        for library in libraries:
            name = library.get('path', '')
            if not name.startswith(ProviderArtifact.DIRECTORY + '/lib/') or name in seen or ProviderArtifact.digest(ProviderArtifact.checked(bundle, name)) != library.get('sha256'):
                raise ValueError('provider checker library identity mismatch')
            seen.add(name)
        paths = {}
        for kind, suffix in (('wasm', '.wasm'), ('metadata', '.metadata.json'), ('receipt', '.build-receipt.json'), ('checker', '')):
            entry = record['files'][kind]
            name = ('sync_builtin_wasm_identity' + ('.exe' if os.name == 'nt' else '')) if kind == 'checker' else ProviderArtifact.MODULE + suffix
            if entry.get('path') != f'{ProviderArtifact.DIRECTORY}/{name}':
                raise ValueError('provider artifact role/path mismatch')
            paths[kind] = ProviderArtifact.checked(bundle, entry['path'])
            if ProviderArtifact.digest(paths[kind]) != entry['sha256']:
                raise ValueError('provider artifact hash mismatch')
        if not os.access(paths['checker'], os.X_OK):
            raise ValueError('provider checker is not executable')
        ProviderArtifact.verify_metadata(root, bundle, paths)
        return dict(zip(ProviderArtifact.VARIABLES, (str(paths[kind].resolve()) for kind in ('wasm', 'metadata'))))



class BuiltinTestArtifact(ProviderArtifact):
    DIRECTORY = 'builtin-test-resources'
    MODULES = {'m1.rule.transfer': 'm1_rule_transfer', 'm1.sensor.basic': 'm1_sensor_basic',
               'm1.mobility.basic': 'm1_mobility_basic', 'm1.memory.core': 'm1_memory_core',
               'm1.storage.cargo': 'm1_storage_cargo'}

    @staticmethod
    def required(manifest):
        plan = manifest.get('execution_plan')
        if isinstance(plan, dict) and 'ordinary_execution_contract' in plan:
            if 'builtin_test_modules' not in resolve_ordinary_execution_contract(plan)['required_host_docker_wasm_fixtures']:
                return False
        included = manifest.get('included_binaries', manifest.get('binaries', {}))
        return any(name in included and binary.get('package') in _BUILTIN_TEST_FIXTURE_OWNERS and binary.get('test')
                   and binary.get('target_kind', ['lib']) == ['lib']
                   and {'wasmtime', 'test_tier_full'} <= set(binary.get('features', []))
                   for name, binary in manifest.get('binaries', {}).items())

    @staticmethod
    def build_wasm_only(root, bundle, expected):
        directory = bundle / BuiltinTestArtifact.DIRECTORY
        directory.mkdir(parents=True, exist_ok=False)
        before = ProviderArtifact.identity(root)
        if any(before[key] != expected[key] for key in ('tested_sha', 'source_sha')):
            raise ValueError('builtin producer source differs from native identity')
        records = {}
        (root / 'target').mkdir(exist_ok=True)
        for module, crate in BuiltinTestArtifact.MODULES.items():
            manifest_rel = f'crates/oasis7_builtin_wasm_modules/{crate}/Cargo.toml'
            module_target = root / Path(manifest_rel).parent / 'target'
            nested_existed = module_target.exists() or module_target.is_symlink()
            try:
                with tempfile.TemporaryDirectory(prefix='ci-builtin-resources-', dir=root / 'target') as temporary:
                    subprocess.run(['bash', str(root / 'scripts/build-wasm-module.sh'), '--candidate-build',
                                    '--manifest-path', manifest_rel,
                                    '--out-dir', temporary, '--module-id', module, '--profile', 'release'],
                                   cwd=root, check=True)
                    for suffix in ('.wasm', '.metadata.json', '.build-receipt.json'):
                        shutil.copy2(Path(temporary) / (module + suffix), directory / (module + suffix))
            finally:
                ProviderArtifact._clean_nested_target(root, manifest_rel, nested_existed)
            records[module] = {kind: {'path': f'{BuiltinTestArtifact.DIRECTORY}/{module}{suffix}',
                                      'sha256': ProviderArtifact.digest(directory / (module + suffix))}
                               for kind, suffix in (('wasm', '.wasm'), ('metadata', '.metadata.json'),
                                                    ('receipt', '.build-receipt.json'))}
        if ProviderArtifact.identity(root) != before:
            raise ValueError('builtin source changed during canonical build')
        return before, records

    @staticmethod
    def build(root, bundle, expected):
        before, records = BuiltinTestArtifact.build_wasm_only(root, bundle, expected)
        # ProviderArtifact builds/copies the receipt checker and its dynamic libraries.
        checker = ProviderArtifact.build_checker_record(root, bundle, BuiltinTestArtifact.DIRECTORY)
        if ProviderArtifact.identity(root) != before:
            raise ValueError('builtin source changed during canonical build')
        record = dict(before, modules=records, checker=checker)
        BuiltinTestArtifact.validate(root, bundle, record, expected)
        return record

    @staticmethod
    def validate(root, bundle, record, expected):
        if (not isinstance(record, dict)
                or any(record.get(key) != expected[key] for key in ('tested_sha', 'source_sha'))
                or record.get('checkout_tree_sha256') != ProviderArtifact.tree_digest(root)
                or set(record.get('modules', {})) != set(BuiltinTestArtifact.MODULES)):
            raise ValueError('builtin source/inventory mismatch')
        checker_record = record['checker']
        if set(checker_record.get('files', {})) != {'checker'}:
            raise ValueError('builtin checker inventory mismatch')
        checker_name = 'sync_builtin_wasm_identity' + ('.exe' if os.name == 'nt' else '')
        if checker_record['files']['checker'].get('path') != f'{BuiltinTestArtifact.DIRECTORY}/{checker_name}':
            raise ValueError('builtin checker role/path mismatch')
        libraries = checker_record.get('libraries')
        if not isinstance(libraries, list):
            raise ValueError('builtin checker libraries missing')
        seen = set()
        for entry in libraries:
            name = entry.get('path', '')
            if not name.startswith(BuiltinTestArtifact.DIRECTORY + '/lib/') or name in seen:
                raise ValueError('builtin checker library role/path mismatch')
            seen.add(name)
        for entry in list(checker_record['files'].values()) + libraries:
            if ProviderArtifact.digest(ProviderArtifact.checked(bundle, entry['path'])) != entry['sha256']:
                raise ValueError('builtin checker hash/path mismatch')
        checker = bundle / checker_record['files']['checker']['path']
        if not os.access(checker, os.X_OK):
            raise ValueError('builtin checker not executable')
        for module, files in record['modules'].items():
            if set(files) != {'wasm', 'metadata', 'receipt'}:
                raise ValueError('builtin artifact incomplete')
            paths = []
            for kind, suffix in (('wasm', '.wasm'), ('metadata', '.metadata.json'), ('receipt', '.build-receipt.json')):
                entry = files[kind]
                if entry['path'] != f'{BuiltinTestArtifact.DIRECTORY}/{module}{suffix}':
                    raise ValueError('builtin role/path mismatch')
                path = ProviderArtifact.checked(bundle, entry['path'])
                if ProviderArtifact.digest(path) != entry['sha256']:
                    raise ValueError('builtin artifact hash mismatch')
                paths.append(str(path))
            subprocess.run([str(checker), '--verify-builtin-test-artifact', str(root), module, *paths],
                           cwd=root, check=True, env=dict(os.environ, LD_LIBRARY_PATH=str(bundle / BuiltinTestArtifact.DIRECTORY / 'lib') + os.pathsep + os.environ.get('LD_LIBRARY_PATH', '')))
        return record

    @staticmethod
    def files(record):
        return [entry for files in record['modules'].values() for entry in files.values()] + list(record['checker']['files'].values()) + record['checker']['libraries']

    @staticmethod
    def environment(root, bundle, record, expected):
        BuiltinTestArtifact.validate(root, bundle, record, expected)
        fetcher = bundle / 'builtin-test-fetcher'
        mapping = {module: str((bundle / files['wasm']['path']).resolve())
                   for module, files in record['modules'].items()}
        fetcher.write_text('#!/usr/bin/env python3\nimport hashlib,json,pathlib,sys\n' +
            'records=json.loads(' + repr(json.dumps(mapping)) + ')\n' +
            'module,expected,out=sys.argv[1:]\n' +
            'data=pathlib.Path(records[module]).read_bytes()\n' +
            'if hashlib.sha256(data).hexdigest()!=expected: raise SystemExit(1)\n' +
            'pathlib.Path(out).write_bytes(data)\n')
        fetcher.chmod(0o700)
        return {'OASIS7_BUILTIN_WASM_FETCHER': str(fetcher.resolve())}

provider_artifact = ProviderArtifact

def preview_provider_required(manifest):
    plan = manifest.get('execution_plan') or {}
    if isinstance(plan, dict) and 'ordinary_execution_contract' in plan:
        expanded = 'provider_preview_wasm' in resolve_ordinary_execution_contract(plan)['required_host_docker_wasm_fixtures']
    else:
        expanded = ((plan.get('test_policy_changed', False) and not _required_tier_only_policy_plan(plan))
                    or plan.get('scope') in ('full', 'explicit-full')
                    or plan.get('execution_profile') in ('periodic-full', 'candidate-full'))
    selection = manifest.get('selection')
    ordinary = selection == {'suite': 'ordinary'} or (selection is None and manifest.get('scope') == 'ordinary')
    provider_consumer = any(binary.get("package") in _PREVIEW_PROVIDER_FIXTURE_OWNERS
                            and binary.get("test")
                            and "test_tier_full" in binary.get("features", [])
                            for binary in manifest.get("binaries", {}).values())
    return bool(expanded and ordinary and provider_consumer)


ROOT = Path(__file__).resolve().parent.parent
ORDINARY_HOST_CHECKOUT = Path('/home/runner/work/oasis7/oasis7')
CONFIG = ROOT / 'scripts/ci-formal-process-suites.json'
FORMAL_AUTHORITY = None
SHARDS = ('runtime-protocol', 'world-history', 'healthy-set', 'storage-recovery', 'lifecycle-cli')
DEFAULT_SNAPSHOT_REGRESSIONS = (
    ('viewer-snapshot-tests', 'snapshot_progress::'),
)
PORTABLE_REQUIRED_PACKAGES = tuple(
    pkg for pkg, cap in _DEFAULT_CAPS.items()
    if isinstance(cap, dict) and cap.get('required_wasm_build') is True
)
FAST_PROFILES = frozenset(('pr-fast', 'main-fast', 'periodic-full', 'candidate-full'))
RUST_BASELINE_CHECKS = ('standalone_tool_lockfiles',)
ORDINARY_PARTITION_PACKAGES = frozenset(
    pkg for pkg, cap in _DEFAULT_CAPS.items()
    if isinstance(cap, dict) and cap.get('inline_dedicated_partition') is True
)
UNIT_TEST_CONTRACT_FIELDS = frozenset((
    'ordinary_unit_test_contract_version', 'ordinary_unit_test_sources',
    'ordinary_unit_test_proof_refs', 'ordinary_unit_test_excluded_groups',
    'ordinary_unit_test_excluded_targets',
))


ORDINARY_ARTIFACT_PARTITIONS = ('controls', 'runtime', 'component-libs', 'integrations-0', 'integrations-1')
TARGETED_ORDINARY_ARTIFACT_PARTITIONS = ('controls', 'native-0', 'native-1', 'native-2', 'native-3')
COMPACT_TARGETED_ORDINARY_ARTIFACT_PARTITIONS = ('controls', 'native-0', 'native-1')
COMPACT_ORDINARY_NON_RUNTIME_BUDGET_MS = 60000
ORDINARY_FULL_TIER_COST_VARIANT = 'required-full'
_TEST_POLICY_ONLY_EXCEPTION = 'test execution policy changed; full features and independent retirement review required'
_REQUIRED_TIER_POLICY_EXCEPTION = (
    'test execution policy changed; required tier locked and architecture profile compile retained'
)
_ALLOWED_UNCONDITIONAL_POLICY_EXCEPTIONS = frozenset((
    _TEST_POLICY_ONLY_EXCEPTION,
    _REQUIRED_TIER_POLICY_EXCEPTION,
))


def _valid_relative_rs_paths(paths):
    return (
        isinstance(paths, list)
        and bool(paths)
        and len(paths) == len(set(paths))
        and all(
            isinstance(p, str)
            and p.endswith('.rs')
            and p != 'build.rs'
            and not p.endswith('/build.rs')
            and not p.startswith('/')
            and '\\' not in p
            and not any(part in ('', '.', '..') for part in p.split('/'))
            for p in paths
        )
    )


def validate_ordinary_required_tier_lock_capability(plan):
    if not isinstance(plan, dict):
        return False
    if 'ordinary_required_tier_lock_version' not in plan:
        if 'test_tier_downgrade_paths' in plan:
            raise ValueError('invalid ordinary required tier lock capability')
        return False
    if (type(plan['ordinary_required_tier_lock_version']) is not int
            or plan['ordinary_required_tier_lock_version'] != 1
            or type(plan.get('fast_plan_version')) is not int or plan['fast_plan_version'] != 1
            or plan.get('execution_profile') not in ('pr-fast', 'main-fast')
            or plan.get('scope') not in ('targeted', 'full')):
        raise ValueError('invalid ordinary required tier lock capability')
    if 'test_tier_downgrade_paths' in plan:
        downgrades = plan.get('test_tier_downgrade_paths')
        policy_paths = plan.get('test_policy_paths')
        if (plan.get('test_policy_changed') is not True
                or not _valid_relative_rs_paths(downgrades)
                or downgrades != sorted(downgrades)
                or not isinstance(policy_paths, list)
                or not set(downgrades) <= set(policy_paths)):
            raise ValueError('invalid ordinary required tier lock capability')
    return True


def _locked_required_tier_plan(plan):
    try:
        return validate_ordinary_required_tier_lock_capability(plan)
    except ValueError:
        return False


def validate_unconditional_test_policy_capability(plan):
    if not isinstance(plan, dict) or 'ordinary_unconditional_test_policy_version' not in plan:
        return False
    policy_paths = plan.get('test_policy_paths')
    groups = plan.get('groups')
    exceptions = plan.get('fast_plan_exceptions')
    if (type(plan['ordinary_unconditional_test_policy_version']) is not int
            or plan['ordinary_unconditional_test_policy_version'] != 1
            or _load_scope_config().get('ordinary_unconditional_test_policy_version') != 1
            or type(plan.get('fast_plan_version')) is not int or plan['fast_plan_version'] != 1
            or plan.get('scope') != 'targeted'
            or plan.get('execution_profile') not in ('pr-fast', 'main-fast')
            or plan.get('test_policy_changed') is not True
            or 'test_tier_downgrade_paths' in plan
            or not isinstance(exceptions, list) or len(exceptions) != 1
            or exceptions[0] not in _ALLOWED_UNCONDITIONAL_POLICY_EXCEPTIONS
            or not isinstance(groups, (list, tuple)) or 'oasis7_required' not in groups
            or plan.get('ordinary_execution') == 'inline'
            or bool({'fast_execution_version', 'ordinary_partition_version',
                     'ordinary_fast_targets', 'ordinary_full_fast_targets'}.intersection(plan))
            or not _valid_relative_rs_paths(policy_paths)):
        raise ValueError('invalid ordinary unconditional test policy capability')
    return True


def _unconditional_test_policy_fast_plan(plan):
    try:
        return validate_unconditional_test_policy_capability(plan)
    except ValueError:
        return False


def _required_tier_only_policy_plan(plan):
    return _locked_required_tier_plan(plan) or _unconditional_test_policy_fast_plan(plan)


def _is_full_tier_ordinary_binary(binary, effective_plan=None):
    features = binary.get('features') if isinstance(binary, dict) else None
    if isinstance(features, (list, tuple, set, frozenset)):
        return 'test_tier_full' in features
    return bool(
        isinstance(effective_plan, dict)
        and effective_plan.get('test_policy_changed')
        and not _required_tier_only_policy_plan(effective_plan)
    )


def _ordinary_cost_variants(variant, *, full_tier=False):
    if variant == 'required' and full_tier:
        return (ORDINARY_FULL_TIER_COST_VARIANT, 'required')
    return (variant,)


ORDINARY_FAST_NATIVE_HARNESS_TIMEOUT_SECONDS = 600
ORDINARY_MEDIUM_PARTITION_HARNESS_TIMEOUT_SECONDS = 1500
FORMAL_PROCESS_HARNESS_TIMEOUT_SECONDS = 1500
DEFAULT_HARNESS_TIMEOUT_SECONDS = 2400


def ordinary_harness_timeout_seconds(plan, ordinary_partition, binary=None):
    if not isinstance(plan, dict) or plan.get('ordinary_execution') == 'inline':
        return DEFAULT_HARNESS_TIMEOUT_SECONDS
    if ordinary_partition in ('runtime', 'integrations-0'):
        return ORDINARY_MEDIUM_PARTITION_HARNESS_TIMEOUT_SECONDS
    if ordinary_partition in ('controls', 'integrations-1'):
        return ORDINARY_FAST_NATIVE_HARNESS_TIMEOUT_SECONDS
    contract = plan.get('ordinary_execution_contract')
    if (isinstance(ordinary_partition, str)
            and ordinary_partition in ('native-0', 'native-1', 'native-2', 'native-3')
            and (plan.get('test_policy_changed') is False or _required_tier_only_policy_plan(plan))
            and isinstance(contract, dict)
            and contract.get('deferred_host_docker_wasm_fixtures') == []
            and 'native-1' not in (contract.get('host_docker_partitions') or ())
            and (not isinstance(binary, dict)
                 or binary.get('target_kind') == ['test']
                 or not _is_full_tier_ordinary_binary(binary, plan))):
        return ORDINARY_FAST_NATIVE_HARNESS_TIMEOUT_SECONDS
    return DEFAULT_HARNESS_TIMEOUT_SECONDS


def targeted_ordinary_artifact_partitions(plan):
    if (isinstance(plan, dict)
            and plan.get('ordinary_dynamic_partition_version') == 1
            and plan.get('scope') == 'targeted'
            and (plan.get('test_policy_changed') is False or _required_tier_only_policy_plan(plan))
            and isinstance(plan.get('ordinary_harness_costs'), dict)
            and isinstance(plan.get('oasis7_required_packages'), list)):
        selected = set(plan['oasis7_required_packages'])
        if not ({'oasis7'} | _COMPACT_EXCLUDED_PACKAGES).intersection(selected):
            harnesses = plan['ordinary_harness_costs']['harnesses']
            batch_targets = {
                (row['package'], row['target_kind'], row['target_name'], row.get('variant'))
                for row in harnesses
                if row.get('variant') != ORDINARY_FULL_TIER_COST_VARIANT and row.get('mode') == 'batch'
            }
            non_runtime_ms = sum(
                row['elapsed_ms'] for row in harnesses
                if row['package'] in selected
                and row.get('variant') != ORDINARY_FULL_TIER_COST_VARIANT
                and not (row['package'] in _UNIVERSAL_V2_ANCHORS and row['target_kind'] == 'lib')
                and not (row.get('mode') != 'batch'
                         and (row['package'], row['target_kind'], row['target_name'], row.get('variant')) in batch_targets)
            )
            if non_runtime_ms <= COMPACT_ORDINARY_NON_RUNTIME_BUDGET_MS:
                return COMPACT_TARGETED_ORDINARY_ARTIFACT_PARTITIONS
    return TARGETED_ORDINARY_ARTIFACT_PARTITIONS


def fast_plan(plan):
    """Old trusted planners retain the complete previous execution inventory."""
    for capability in ('ordinary_case_prefix_contract_version',):
        if isinstance(plan, dict) and capability in plan and (
                type(plan[capability]) is not int or plan[capability] != 1
                or type(plan.get('fast_plan_version')) is not int or plan['fast_plan_version'] != 1):
            raise ValueError('invalid ordinary execution capability: ' + capability)
    validate_ordinary_required_tier_lock_capability(plan)
    validate_unconditional_test_policy_capability(plan)
    formal_full_only = isinstance(plan, dict) and 'formal_full_profiles_only_version' in plan
    if formal_full_only and (type(plan['formal_full_profiles_only_version']) is not int
                             or plan['formal_full_profiles_only_version'] != 1
                             or 'fast_plan_version' not in plan):
        raise ValueError('invalid Formal full-profile capability')
    if isinstance(plan, dict) and 'formal_deferred_ordinary_cases' in plan and not formal_full_only:
        raise ValueError('deferred ordinary Formal cases require a compatible capability')
    support_fields = {'ordinary_support_contract_version', 'ordinary_support_handoffs',
                      'ordinary_support_deferred'}
    support = isinstance(plan, dict) and bool(support_fields.intersection(plan))
    private_tests = isinstance(plan, dict) and bool(UNIT_TEST_CONTRACT_FIELDS.intersection(plan))
    risk_fields = {'risk_test_inventory_version', 'ordinary_risk_targets'}
    if isinstance(plan, dict) and risk_fields.intersection(plan):
        if (not risk_fields.issubset(plan) or 'fast_plan_version' not in plan
                or type(plan['risk_test_inventory_version']) is not int or plan['risk_test_inventory_version'] != 1
                or plan.get('execution_profile') not in ('pr-fast', 'main-fast')
                or 'oasis7_required' not in plan.get('groups', ())
                or 'ordinary_fast_targets' in plan or plan.get('ordinary_execution') == 'inline'):
            raise ValueError('invalid ordinary risk target capability')
    partitioned = isinstance(plan, dict) and bool(
        {'ordinary_partition_version', 'ordinary_artifact_partition_version', 'ordinary_partitions',
         'ordinary_artifact_delivery_version', 'ordinary_harness_costs',
         'ordinary_dynamic_partition_version', 'ordinary_universal_sharding_version',
         'ordinary_controls_in_rust_baseline_version', 'ordinary_wasm_group'}.intersection(plan))
    if (isinstance(plan, dict) and 'ordinary_clippy_group' in plan
            and 'fast_execution_version' not in plan
            and 'ordinary_controls_in_rust_baseline_version' not in plan):
        raise ValueError('ordinary Clippy handoff requires inline execution or baseline controls capability')
    distfs_clippy = isinstance(plan, dict) and bool(
        {'distfs_clippy_contract_version', 'distfs_clippy_group'}.intersection(plan))
    if distfs_clippy and 'fast_plan_version' not in plan:
        raise ValueError('DistFS Clippy handoff requires a compatible fast plan')
    if partitioned and 'fast_plan_version' not in plan:
        raise ValueError('ordinary partitions require a compatible fast plan')
    if support and 'fast_plan_version' not in plan:
        raise ValueError('support handoff requires a compatible fast plan')
    if private_tests and 'fast_plan_version' not in plan:
        raise ValueError('private unit-test contract requires a compatible fast plan')
    if (isinstance(plan, dict) and 'fast_execution_version' in plan
            and type(plan['fast_execution_version']) is not int):
        raise ValueError('invalid fast execution capability')
    if plan is None or (isinstance(plan, dict) and 'fast_plan_version' not in plan):
        if isinstance(plan, dict) and plan.get('fast_execution_version') == 1:
            raise ValueError('inline execution requires a compatible fast plan')
        return None
    if (not isinstance(plan, dict) or type(plan.get('fast_plan_version')) is not int
            or plan.get('fast_plan_version') != 1 or plan.get('execution_profile') not in FAST_PROFILES
            or plan.get('scope') not in ('targeted', 'full', 'explicit-full')
            or not isinstance(plan.get('groups'), list)
            or any(not isinstance(group, str) for group in plan['groups'])
            or len(plan['groups']) != len(set(plan['groups']))
            or type(plan.get('test_policy_changed', False)) is not bool):
        raise ValueError('unsupported fast execution plan')
    contract = resolve_ordinary_execution_contract(plan) if 'ordinary_execution_contract' in plan else None
    if contract is not None and contract['deferred_cases'] and not formal_full_only:
        raise ValueError('deferred ordinary Formal cases require a compatible capability')
    if formal_full_only:
        complete = plan['execution_profile'] in ('periodic-full', 'candidate-full')
        suites = plan_list(plan, 'formal_suites', SHARDS, nonempty=complete)
        shards = plan_list(plan, 'formal_shards', SHARDS, nonempty=complete)
        if (complete != (plan['scope'] == 'explicit-full')
                or complete != ('formal_process' in plan['groups'])
                or (complete and set(suites) != set(SHARDS))
                or (not complete and (suites or shards))):
            raise ValueError('Formal full-profile selection disagrees with execution profile')
        deferred = contract['deferred_cases'] if contract is not None else plan.get('formal_deferred_ordinary_cases', {})
        if (not isinstance(deferred, dict) or set(deferred) - {'runtime-tests'}
                or (complete and deferred)):
            raise ValueError('invalid deferred ordinary Formal inventory')
        for names in deferred.values():
            if (not isinstance(names, list) or not names
                    or any(not isinstance(name, str) or not re.fullmatch(r'\w+(?:::\w+)*', name)
                           for name in names) or len(names) != len(set(names))):
                raise ValueError('invalid deferred ordinary Formal case')
    if 'fast_execution_version' in plan:
        version = plan['fast_execution_version']
        if version == 1:
            if (plan.get('ordinary_execution') != 'inline'
                    or plan['execution_profile'] not in ('pr-fast', 'main-fast')
                    or plan['scope'] != 'targeted' or plan.get('test_policy_changed', False)
                    or 'oasis7_required' not in plan['groups']
                    or type(plan.get('fast_test_inventory_version')) is not int
                    or plan['fast_test_inventory_version'] != 1
                    or not isinstance(plan.get('ordinary_fast_targets'), list)
                    or not plan['ordinary_fast_targets']):
                raise ValueError('inline execution requires a bounded ordinary fast inventory')
            plan_list(plan, 'rust_baseline_checks', RUST_BASELINE_CHECKS, nonempty=False)
            clippy_group = plan.get('ordinary_clippy_group', 'oasis7_required')
            if clippy_group not in ('oasis7_required', 'rust_baseline'):
                raise ValueError('invalid ordinary Clippy group')
            if clippy_group == 'rust_baseline' and 'rust_baseline' not in plan['groups']:
                raise ValueError('ordinary Clippy owner is not a selected required group')
    if support:
        validate_support_handoff(plan)
    if private_tests:
        validate_private_unit_test_contract(plan)
    if partitioned:
        validate_ordinary_partitions(plan)
    if distfs_clippy:
        validate_distfs_clippy_handoff(plan)
    return plan


def validate_private_unit_test_contract(plan):
    """Consume a complete owner plan; malformed evidence cannot erase work."""
    targets = plan.get('ordinary_fast_targets')
    if (not UNIT_TEST_CONTRACT_FIELDS.issubset(plan)
            or type(plan.get('ordinary_unit_test_contract_version')) is not int
            or plan['ordinary_unit_test_contract_version'] != 1
            or plan.get('scope') != 'targeted'
            or plan.get('execution_profile') not in ('pr-fast', 'main-fast')
            or plan.get('test_policy_changed') is not False
            or plan.get('fast_plan_exceptions') != []
            or plan.get('fast_execution_version') != 1
            or plan.get('ordinary_execution') != 'inline'
            or plan.get('ordinary_clippy_group') != 'rust_baseline'
            or set(plan['groups']) != {'baseline', 'rust_baseline', 'oasis7_required'}
            or plan.get('formal_suites') != [] or plan.get('oasis7_required_wasm_packages') != []
            or not isinstance(targets, list) or len(targets) != 1
            or not isinstance(targets[0], dict) or targets[0].get('target_kind') != 'lib'):
        raise ValueError('invalid private unit-test execution contract')
    owner = targets[0].get('package')
    architecture = plan.get('architecture', {})
    inputs, refs = plan['ordinary_unit_test_sources'], plan['ordinary_unit_test_proof_refs']
    excluded, omitted = plan['ordinary_unit_test_excluded_groups'], plan['ordinary_unit_test_excluded_targets']
    identity = {key: targets[0].get(key) for key in ('package', 'target_kind', 'target_name')}
    if (not isinstance(owner, str) or not owner
            or plan.get('oasis7_required_packages') != [owner]
            or not isinstance(inputs, dict) or not inputs
            or any(not isinstance(path, str) or not path.endswith('.rs')
                   or Path(path).is_absolute() or '\\' in path
                   or any(part in ('', '.', '..') for part in path.split('/'))
                   or any(ord(character) < 32 for character in path)
                   or package != owner for path, package in inputs.items())
            or not isinstance(refs, list) or not refs
            or any(not isinstance(ref, str) or re.fullmatch('[0-9a-f]{40}', ref) is None for ref in refs)
            or len(refs) != len(set(refs))
            or not isinstance(architecture, dict)
            or not {plan.get('source_sha'), plan.get('tested_sha'), architecture.get('base')}.issubset(refs)
            or not isinstance(excluded, list)
            or any(group not in ('consensus', 'distfs', 'net', 'node') for group in excluded)
            or len(excluded) != len(set(excluded))
            or not isinstance(omitted, list)
            or any(not isinstance(target, dict) or set(target) != set(identity) or target == identity
                   or any(not isinstance(value, str) or not value for value in target.values())
                   or target['target_kind'] not in ('lib', 'test') for target in omitted)):
        raise ValueError('incomplete private unit-test source evidence')



def load_distfs_clippy_commands(scope_config=None):
    """Independently validate the exact, single-source DistFS lint argv."""
    path = Path(scope_config) if scope_config is not None else Path(__file__).resolve().parent / 'ci-required-scope.json'
    config = json.loads(path.read_text(encoding='utf-8'))
    groups, caps = config.get('package_groups'), config.get('package_capabilities')
    commands = config.get('distfs_clippy_commands')
    if (type(config.get('distfs_clippy_contract_version')) is not int
            or config['distfs_clippy_contract_version'] != 1
            or not isinstance(groups, dict) or not isinstance(caps, dict)
            or not isinstance(commands, list) or len(commands) != 2):
        raise ValueError('invalid DistFS Clippy command contract')
    members = [pkg for pkg, owners in groups.items()
               if isinstance(owners, list) and 'distfs' in owners]
    if any(not isinstance(pkg, str) or re.fullmatch(r'[a-zA-Z0-9_]+', pkg) is None
           or not isinstance(caps.get(pkg), dict)
           or type(caps[pkg].get('ordinary_package')) is not bool for pkg in members):
        raise ValueError('invalid DistFS Clippy command owners')
    endpoint_pkg = ((config.get('artifact_build_contracts') or {}).get('endpoint_binary') or {}).get('package')
    if endpoint_pkg is None:
        endpoints = [pkg for pkg in members if not caps[pkg]['ordinary_package']]
    else:
        endpoints = [pkg for pkg in members if pkg == endpoint_pkg and not caps[pkg]['ordinary_package']]
    libraries = sorted(pkg for pkg in members if pkg not in endpoints)
    if len(libraries) < 2 or len(endpoints) != 1:
        raise ValueError('incomplete DistFS Clippy command owners')
    expected_libraries = [arg for pkg in libraries for arg in ('-p', pkg)] + ['--lib']
    endpoint = commands[1]
    if (commands[0] != expected_libraries or not isinstance(endpoint, list) or len(endpoint) != 5
            or endpoint[:4] != ['-p', endpoints[0], '--lib', '--bin']
            or type(endpoint[4]) is not str or re.fullmatch(r'[a-zA-Z0-9_]+', endpoint[4]) is None
            or not (Path(__file__).resolve().parent.parent / 'crates' / endpoints[0] /
                    'src' / 'bin' / (endpoint[4] + '.rs')).is_file()):
        raise ValueError('incomplete or invalid DistFS Clippy commands')
    return [list(command) for command in commands]


def distfs_clippy_target_features_valid(target, featureless_identities):
    """Validate v1 feature arguments against the explicit target capability."""
    identity = tuple(target.get(field) for field in ('package', 'target_kind', 'target_name'))
    return (target.get('features') == ['test_tier_required']
            or (target.get('features') == [] and identity in featureless_identities))


def load_distfs_clippy_targets(scope_config=None, *, featureless_only=False):
    """Independently validate the policy data without importing trusted planner code."""
    path = Path(scope_config) if scope_config is not None else Path(__file__).resolve().parent / 'ci-required-scope.json'
    config = json.loads(path.read_text(encoding='utf-8'))
    if type(config.get('distfs_clippy_contract_version')) is not int or config['distfs_clippy_contract_version'] != 1:
        raise ValueError('invalid DistFS Clippy capability')
    keys = config.get('distfs_clippy_target_keys')
    inventory = config.get('ordinary_fast_targets')
    if (not isinstance(keys, list) or not keys
            or any(not isinstance(key, str) or not key for key in keys)
            or keys != sorted(set(keys)) or not isinstance(inventory, dict)):
        raise ValueError('invalid DistFS Clippy target keys')
    featureless_keys = config.get('distfs_clippy_featureless_target_keys', [])
    if (not isinstance(featureless_keys, list)
            or any(not isinstance(key, str) for key in featureless_keys)
            or featureless_keys != sorted(set(featureless_keys))
            or not set(featureless_keys) <= set(keys)):
        raise ValueError('invalid DistFS Clippy featureless target keys')
    identities, featureless_identities = set(), set()
    for key in keys:
        target = inventory.get(key)
        if (not isinstance(target, dict)
                or any(not isinstance(target.get(field), str) or not target[field]
                       for field in ('package', 'target_kind', 'target_name'))
                or target['target_kind'] not in ('lib', 'test')
                or target.get('default_features') is not False
                or (target.get('features') != ['test_tier_required']
                    and not (key in featureless_keys and target.get('features') == []))):
            raise ValueError('invalid DistFS Clippy target: ' + key)
        identity = (target['package'], target['target_kind'], target['target_name'])
        identities.add(identity)
        if key in featureless_keys:
            featureless_identities.add(identity)
    if len(identities) != len(keys):
        raise ValueError('duplicate DistFS Clippy target identity')
    return frozenset(featureless_identities if featureless_only else identities)


def validate_distfs_clippy_handoff(plan):
    """Only the complete native parent may move the two original lint calls."""
    architecture = plan.get('architecture')
    targets = plan.get('ordinary_fast_targets')
    distfs_targets = load_distfs_clippy_targets()
    featureless_identities = load_distfs_clippy_targets(featureless_only=True)
    expected_delegated = sorted(f'{p}:{k}:{n}' for p, k, n in distfs_targets)
    contract = resolve_ordinary_execution_contract(plan) if 'ordinary_execution_contract' in plan else None
    if (type(plan.get('distfs_clippy_contract_version')) is not int
            or plan['distfs_clippy_contract_version'] != 1
            or plan.get('distfs_clippy_group') != 'rust_baseline'
            or (contract is not None and contract['delegated_clippy'] != expected_delegated)
            or plan.get('fast_execution_version') != 1
            or plan.get('ordinary_execution') != 'inline'
            or plan.get('ordinary_clippy_group') != 'rust_baseline'
            or plan.get('ordinary_partition_version') != 1
            or ordinary_partitions_for_validation(plan) != sorted({pkg for pkg, _, _ in distfs_targets})
            or plan.get('scope') != 'targeted'
            or plan.get('execution_profile') not in ('pr-fast', 'main-fast')
            or plan.get('test_policy_changed') is not False
            or plan.get('fast_plan_exceptions') != []
            or plan.get('formal_suites') != []
            or plan.get('oasis7_required_wasm_packages') != []
            or not {'distfs', 'rust_baseline', 'oasis7_required'}.issubset(plan['groups'])
            or not isinstance(architecture, dict)
            or type(architecture.get('build_policy_version')) is not int
            or architecture.get('build_policy_version') != 1
            or architecture.get('build_policy') != 'ordinary-targets'
            or architecture.get('mode') != 'targeted'
            or not isinstance(architecture.get('consumer_groups'), dict)
            or not architecture['consumer_groups'].get('distfs')
            or not isinstance(targets, list) or len(targets) != len(distfs_targets)
            or any(not isinstance(target, dict) for target in targets)
            or any(not isinstance(target.get(field), str) for target in targets
                   for field in ('package', 'target_kind', 'target_name'))
            or {(target.get('package'), target.get('target_kind'), target.get('target_name'))
                 for target in targets} != distfs_targets
            or any(target.get('default_features') is not False
                   or not distfs_clippy_target_features_valid(target, featureless_identities) for target in targets)):
        raise ValueError('invalid complete native DistFS Clippy handoff')


def _ordinary_packages_support_universal_v2(plan):
    packages = plan.get('oasis7_required_packages')
    if not isinstance(packages, list) or not packages:
        return False
    selected = set(packages)
    if _UNIVERSAL_V2_ANCHORS.intersection(selected):
        return True
    harnesses = plan.get('ordinary_harness_costs', {}).get('harnesses', ())
    return sum(1 for row in harnesses if row['package'] in selected and row.get('variant') != ORDINARY_FULL_TIER_COST_VARIANT) >= 4


def _ordinary_runtime_full_requires_host_docker(plan):
    if (plan.get('test_policy_changed') is True
            and not _required_tier_only_policy_plan(plan)
            and isinstance(plan.get('oasis7_required_packages'), list)
            and bool(_BUILTIN_TEST_FIXTURE_OWNERS.intersection(plan['oasis7_required_packages']))):
        return True
    risk_targets = plan.get('ordinary_risk_targets')
    return isinstance(risk_targets, list) and any(
        isinstance(target, dict)
        and target.get('package') in _BUILTIN_TEST_FIXTURE_OWNERS
        and target.get('target_kind') == 'lib'
        for target in risk_targets
    )


def ordinary_partitions_for_validation(plan):
    if 'ordinary_execution_contract' in plan:
        return resolve_ordinary_execution_contract(plan)['partitions']
    return plan.get('ordinary_partitions')


def validate_ordinary_partitions(plan):
    """The trusted parent retains every target; only their physical owner changes."""
    # Match the trusted planner's bounded v1 policy-migration layout without
    # calling required_packages(), which re-enters fast_plan validation.
    contract = resolve_ordinary_execution_contract(plan) if 'ordinary_execution_contract' in plan else None
    policy_req = _load_scope_config().get('targeted_policy_required_packages') or _DEFAULT_SCOPE_CONFIG.get('targeted_policy_required_packages', {})
    host_pkgs = policy_req.get('runtime_host_packages', ())
    viewer_pkg = policy_req.get('viewer_runtime_package')
    targeted_policy = (
        plan.get('scope') == 'targeted'
        and plan.get('execution_profile') in ('pr-fast', 'main-fast')
        and plan.get('test_policy_changed') is True
        and not {'fast_execution_version', 'ordinary_partition_version',
                 'ordinary_fast_targets', 'ordinary_full_fast_targets'}.intersection(plan)
        and isinstance(plan.get('oasis7_required_packages'), list)
        and bool(host_pkgs) and bool(viewer_pkg)
        and any(pkg in plan['oasis7_required_packages'] for pkg in host_pkgs)
        and bool(_UNIVERSAL_V2_ANCHORS.intersection(plan['oasis7_required_packages']))
        and viewer_pkg in plan['oasis7_required_packages']
    )
    if 'ordinary_controls_in_rust_baseline_version' in plan or 'ordinary_wasm_group' in plan:
        if (type(plan.get('ordinary_controls_in_rust_baseline_version')) is not int
                or plan['ordinary_controls_in_rust_baseline_version'] != 1
                or plan.get('ordinary_artifact_partition_version') not in (1, 2)
                or 'fast_execution_version' in plan
                or plan.get('ordinary_execution') == 'inline'
                or plan.get('ordinary_clippy_group') != 'rust_baseline'
                or plan.get('ordinary_wasm_group') != 'rust_baseline'
                or not {'rust_baseline', 'oasis7_required'}.issubset(plan.get('groups', ()))):
            raise ValueError('invalid ordinary controls in rust-baseline capability')
    if 'ordinary_harness_costs' in plan:
        if plan.get('ordinary_artifact_partition_version') != 2:
            raise ValueError('ordinary harness costs require artifact v2')
        validate_ordinary_harness_costs(plan['ordinary_harness_costs'])
    if 'ordinary_dynamic_partition_version' in plan:
        if (type(plan['ordinary_dynamic_partition_version']) is not int
                or plan['ordinary_dynamic_partition_version'] != 1
                or plan.get('ordinary_artifact_partition_version') != 2
                or 'ordinary_harness_costs' not in plan):
            raise ValueError('invalid ordinary dynamic partition capability')
    universal_v2 = False
    if 'ordinary_universal_sharding_version' in plan:
        if (type(plan['ordinary_universal_sharding_version']) is not int
                or plan['ordinary_universal_sharding_version'] != 1
                or plan.get('ordinary_artifact_partition_version') != 2
                or plan.get('ordinary_artifact_delivery_version') != 2
                or 'ordinary_harness_costs' not in plan
                or plan.get('scope') not in ('targeted', 'full')
                or plan.get('execution_profile') not in ('pr-fast', 'main-fast')
                or type(plan.get('test_policy_changed')) is not bool
                or not _ordinary_packages_support_universal_v2(plan)):
            raise ValueError('invalid ordinary universal sharding capability')
        universal_v2 = True
    if contract is not None and contract['supports_universal_v2'] != universal_v2:
        raise ValueError('ordinary_execution_contract.supports_universal_v2 conflicts with plan capabilities')
    if 'ordinary_artifact_delivery_version' in plan:
        if (type(plan['ordinary_artifact_delivery_version']) is not int
                or plan['ordinary_artifact_delivery_version'] not in (1, 2)
                or type(plan.get('ordinary_artifact_partition_version')) is not int
                or plan['ordinary_artifact_partition_version'] != plan['ordinary_artifact_delivery_version']):
            raise ValueError('invalid ordinary artifact delivery capability')
    if 'ordinary_artifact_partition_version' in plan:
        version = plan['ordinary_artifact_partition_version']
        # For materialized plans validate the supported protocol layouts only;
        # the trusted producer decides whether compact scheduling is worthwhile.
        def layout(parts):
            return [part for part in parts if part != 'controls'
                    or plan.get('ordinary_controls_in_rust_baseline_version') != 1]
        if contract is not None:
            allowed = [layout(ORDINARY_ARTIFACT_PARTITIONS if version == 1
                              else TARGETED_ORDINARY_ARTIFACT_PARTITIONS)]
            if (version == 2 and plan.get('ordinary_dynamic_partition_version') == 1
                    and plan.get('scope') == 'targeted'
                    and (plan.get('test_policy_changed') is False or _required_tier_only_policy_plan(plan))):
                allowed.append(layout(COMPACT_TARGETED_ORDINARY_ARTIFACT_PARTITIONS))
            expected = contract['artifact_partitions']
            if expected not in allowed:
                raise ValueError('unsupported ordinary artifact partition layout')
        else:
            expected = layout(ORDINARY_ARTIFACT_PARTITIONS if version == 1
                              else targeted_ordinary_artifact_partitions(plan))
        if (type(version) is not int or version not in (1, 2)
                or 'ordinary_partition_version' in plan
                or 'fast_execution_version' in plan
                or plan.get('ordinary_execution') == 'inline'
                or 'oasis7_required' not in plan.get('groups', [])
                or ordinary_partitions_for_validation(plan) != expected
                or (version == 1 and plan.get('scope') not in ('full', 'explicit-full') and not targeted_policy)
                or (version == 2 and (
                    (plan.get('scope') != 'targeted' and not (
                        plan.get('scope') == 'full' and plan.get('ordinary_artifact_delivery_version') == 2))
                    or plan.get('execution_profile') not in ('pr-fast', 'main-fast')
                    or (plan.get('test_policy_changed') is not False and not universal_v2)
                    or 'ordinary_fast_targets' in plan or 'ordinary_full_fast_targets' in plan
                    or not isinstance(plan.get('oasis7_required_packages'), list)
                    or (not _UNIVERSAL_V2_ANCHORS.intersection(plan.get('oasis7_required_packages', [])) and not universal_v2)))):
            raise ValueError('invalid complete ordinary artifact partitions')
        return
    targets = plan.get('ordinary_fast_targets')
    if (type(plan.get('ordinary_partition_version')) is not int
            or plan['ordinary_partition_version'] != 1
            or plan.get('fast_execution_version') != 1
            or plan.get('ordinary_execution') != 'inline'
            or plan.get('ordinary_clippy_group') != 'rust_baseline'
            or plan.get('oasis7_required_wasm_packages') != []
            or not isinstance(targets, list) or not targets
            or any(not isinstance(target, dict) or not isinstance(target.get('package'), str)
                   or re.fullmatch(r'[A-Za-z_][A-Za-z0-9_-]*', target['package']) is None
                   for target in targets)):
        raise ValueError('invalid ordinary partition capability')
    packages = sorted({target['package'] for target in targets})
    if contract is not None:
        # Only the producer knows its capability registry; the executor proves
        # exact target ownership without consulting the candidate registry.
        allowed = [['all']] + ([packages] if len(packages) >= 2 else [])
    else:
        allowed = [packages if len(packages) >= 2 and set(packages) <= ORDINARY_PARTITION_PACKAGES else ['all']]
    if ordinary_partitions_for_validation(plan) not in allowed:
        raise ValueError('ordinary partitions must cover the complete parent target inventory exactly once')


def validate_ordinary_harness_costs(profile):
    """Validate hints, never execution authority; mirrored by the isolated planner."""
    if (not isinstance(profile, dict)
            or set(profile) != {'version', 'fallback_ms', 'evidence', 'harnesses'}
            or type(profile['version']) is not int or profile['version'] != 1
            or type(profile['fallback_ms']) is not int or not 0 < profile['fallback_ms'] <= 3600000):
        raise ValueError('invalid ordinary harness cost profile')
    evidence = profile['evidence']
    if (not isinstance(evidence, dict)
            or set(evidence) != {'run_id', 'run_attempt', 'source_sha', 'tested_sha', 'policy_sha'}
            or any(type(evidence[key]) is not int or evidence[key] < 1 for key in ('run_id', 'run_attempt'))
            or any(not isinstance(evidence[key], str) or not re.fullmatch('[0-9a-f]{40}', evidence[key])
                   for key in ('source_sha', 'tested_sha', 'policy_sha'))):
        raise ValueError('invalid ordinary harness cost evidence')
    rows, seen = profile['harnesses'], set()
    if not isinstance(rows, list) or not rows or len(rows) > 4096:
        raise ValueError('invalid ordinary harness cost inventory')
    for row in rows:
        if (not isinstance(row, dict)
                or set(row) != {'package', 'target_kind', 'target_name', 'variant', 'mode', 'selector', 'elapsed_ms'}
                or any(not isinstance(row[key], str) or not re.fullmatch('[A-Za-z0-9_-]+', row[key])
                       for key in ('package', 'target_name', 'variant'))
                or row['target_kind'] not in ('lib', 'bin', 'test')
                or row['mode'] not in ('batch', 'filter', 'exact')
                or not isinstance(row['selector'], str)
                or (row['selector'] != '' if row['mode'] == 'batch' else
                    not re.fullmatch(r'\w+(?:::\w+)*(?:::)?', row['selector']))
                or type(row['elapsed_ms']) is not int or not 0 < row['elapsed_ms'] <= 3600000):
            raise ValueError('invalid ordinary harness cost item')
        identity = tuple(row[key] for key in ('package', 'target_kind', 'target_name', 'variant', 'mode', 'selector'))
        if identity in seen:
            raise ValueError('duplicate ordinary harness cost identity')
        seen.add(identity)


def ordinary_partitions(plan=None):
    selected = fast_plan(plan)
    if selected is None:
        return ['all']
    if 'ordinary_execution_contract' in selected:
        return list(resolve_ordinary_execution_contract(selected)['partitions'])
    return list(selected.get('ordinary_partitions', ['all']))


def native_ordinary_partitions(plan=None):
    return [partition for partition in ordinary_partitions(plan) if partition != 'controls']


def ordinary_partition_targets(plan=None, partition=None):
    targets = ordinary_fast_targets(plan)
    if partition is None:
        return targets
    if partition not in ordinary_partitions(plan):
        raise ValueError('unknown ordinary partition for the complete parent plan')
    if plan is not None and plan.get('ordinary_artifact_partition_version') in (1, 2):
        raise ValueError('complete artifact partitions cannot rebuild or narrow Cargo targets')
    if partition == 'all':
        return targets
    selected = [target for target in targets if target['package'] == partition]
    if not selected:
        raise ValueError('ordinary partition has no complete targets')
    return selected


def validate_support_handoff(plan):
    """Moving support execution must retain its complete original lint calls."""
    if (type(plan.get('ordinary_support_contract_version')) is not int
            or plan['ordinary_support_contract_version'] != 1
            or plan.get('fast_execution_version') != 1
            or plan.get('ordinary_execution') != 'inline'
            or plan.get('ordinary_clippy_group') != 'rust_baseline'):
        raise ValueError('invalid ordinary support handoff capability or Clippy owner')
    fields = ('ordinary_support_handoffs', 'ordinary_support_deferred', 'workspace_support_profiles')
    for field in fields:
        values = plan.get(field)
        if (not isinstance(values, list)
                or (field == 'ordinary_support_handoffs' and not values)
                or any(not isinstance(name, str) or not re.fullmatch(r'[A-Za-z0-9_-]+', name) for name in values)
                or len(values) != len(set(values))):
            raise ValueError('invalid ordinary support profile inventory: ' + field)
    handoffs, deferred, remaining = (set(plan[field]) for field in fields)
    if (handoffs & deferred or (handoffs | deferred) & remaining
            or bool(remaining) != ('workspace_support' in plan['groups'])):
        raise ValueError('ordinary support profiles have overlapping or missing owners')
    targets = plan.get('ordinary_fast_targets')
    if not isinstance(targets, list) or any(not isinstance(target, dict) for target in targets):
        raise ValueError('support handoff is missing ordinary targets')
    for owner in handoffs:
        selected = [target for target in targets if target.get('package') == owner]
        if (not any(target.get('target_kind') == 'lib' for target in selected)
                or any(target.get('default_features') is not True or target.get('features') != []
                       for target in selected)):
            raise ValueError('support handoff requires the same complete default library')


def plan_list(plan, key, inventory, *, nonempty=True):
    value = plan.get(key)
    if (not isinstance(value, list) or (nonempty and not value)
            or any(not isinstance(item, str) for item in value)
            or len(value) != len(set(value)) or not set(value) <= set(inventory)):
        raise ValueError('invalid execution selection: ' + key)
    return value


def required_packages(plan=None):
    command = next(args for name, args, _ in build_variants('ordinary') if name == 'required')
    inventory = [command[index + 1] for index, value in enumerate(command) if value == '-p']
    plan = fast_plan(plan)
    if plan is None:
        return inventory
    if 'oasis7_required' not in plan.get('groups', []):
        raise ValueError('ordinary build is not selected by plan')
    if (plan.get('test_policy_changed')
            and (plan.get('scope') in ('full', 'explicit-full')
                 or plan['execution_profile'] in ('periodic-full', 'candidate-full'))):
        value = plan.get('oasis7_required_packages')
        if (not isinstance(value, list) or not value
                or any(not isinstance(item, str) or not item for item in value)
                or len(value) != len(set(value))):
            raise ValueError('invalid execution selection: oasis7_required_packages')
        return inventory
    if 'oasis7' not in inventory and isinstance(plan.get('oasis7_required_packages'), list) and 'oasis7' in plan['oasis7_required_packages']:
        if plan.get('scope') in ('full', 'explicit-full'):
            plan = dict(plan, oasis7_required_packages=[pkg for pkg in plan['oasis7_required_packages'] if pkg != 'oasis7'])
        elif plan.get('scope') == 'targeted' and ('fast_test_inventory_version' in plan or (plan.get('test_policy_changed') is True and 'ordinary_artifact_delivery_version' in plan)):
            inventory = [*inventory, 'oasis7']
    selected = plan_list(plan, 'oasis7_required_packages', inventory)
    if plan.get('scope') in ('full', 'explicit-full') or plan['execution_profile'] in ('periodic-full', 'candidate-full'):
        return inventory
    return selected


def resolve_ordinary_execution_contract(plan):
    """Verify the materialized contract; v2 also requires controlled production proof."""
    if not isinstance(plan, dict):
        raise ValueError('ordinary plan must be a JSON object')
    raw = plan.get('ordinary_execution_contract')
    if raw is None:
        raise ValueError('missing required ordinary_execution_contract v1 (S2 plans are unsupported in S5)')
    aliases = raw.get('logical_harness_aliases') if isinstance(raw, dict) else None
    if (not isinstance(raw, dict) or type(raw.get('version')) is not int or raw['version'] != (3 if 'ordinary_default_production_binary' in plan
                else 2 if 'ordinary_production_binary' in plan else 1)
            or raw.get('mode') not in ('inline', 'artifact-v1', 'artifact-v2')
            or type(raw.get('candidate_container_eligible')) is not bool
            or type(raw.get('supports_universal_v2')) is not bool
            or not isinstance(aliases, dict)
            or any(not isinstance(k, str) or not isinstance(v, str)
                   or re.fullmatch(r'[A-Za-z0-9_-]+', k) is None
                   or re.fullmatch(r'[A-Za-z0-9_-]+', v) is None
                   for k, v in aliases.items())
            or len(set(aliases.values())) != len(aliases)
            or any(not isinstance(raw.get(k), list) for k in (
                'artifact_partitions', 'partitions', 'required_wasm_packages',
                'required_host_docker_wasm_fixtures', 'delegated_clippy'))
            or any(not isinstance(item, str) or not item for k in (
                'artifact_partitions', 'partitions', 'required_wasm_packages',
                'required_host_docker_wasm_fixtures', 'delegated_clippy') for item in raw[k])
            or any(len(raw[k]) != len(set(raw[k])) for k in (
                'artifact_partitions', 'partitions', 'required_wasm_packages',
                'required_host_docker_wasm_fixtures', 'delegated_clippy'))
            or not raw['partitions']
            or any(fx not in ('builtin_test_modules', 'provider_preview_wasm')
                   for fx in raw['required_host_docker_wasm_fixtures'])
            or ('build_container_eligible' in raw and type(raw['build_container_eligible']) is not bool)
            or ('host_docker_partitions' in raw and (
                not isinstance(raw['host_docker_partitions'], list)
                or any(not isinstance(item, str) or not item for item in raw['host_docker_partitions'])
                or len(raw['host_docker_partitions']) != len(set(raw['host_docker_partitions']))
            ))
            or ('deferred_host_docker_wasm_fixtures' in raw and (
                not isinstance(raw['deferred_host_docker_wasm_fixtures'], list)
                or any(not isinstance(fx, str) or fx not in ('builtin_test_modules', 'provider_preview_wasm')
                       for fx in raw['deferred_host_docker_wasm_fixtures'])
                or len(raw['deferred_host_docker_wasm_fixtures']) != len(set(raw['deferred_host_docker_wasm_fixtures']))
                or not set(raw['deferred_host_docker_wasm_fixtures']) <= set(raw['required_host_docker_wasm_fixtures'])
            ))):
        raise ValueError('invalid or unsupported ordinary_execution_contract')
    deferred = raw.get('deferred_cases')
    if (not isinstance(deferred, dict) or set(deferred) - {'runtime-tests'}
            or any(not isinstance(names, list) or not names
                   or any(not isinstance(name, str) or not re.fullmatch(r'\w+(?:::\w+)*', name) for name in names)
                   or len(names) != len(set(names)) for names in deferred.values())):
        raise ValueError('invalid ordinary execution contract deferred cases')
    if 'formal_deferred_ordinary_cases' in plan and plan['formal_deferred_ordinary_cases'] != deferred:
        raise ValueError('ordinary_execution_contract.deferred_cases conflicts with top-level field')
    if 'ordinary_partitions' in plan and plan['ordinary_partitions'] != raw['partitions']:
        raise ValueError('ordinary_execution_contract.partitions conflicts with ordinary_partitions')
    if 'ordinary_artifact_partitions' in plan and plan['ordinary_artifact_partitions'] != raw['artifact_partitions']:
        raise ValueError('ordinary_execution_contract.artifact_partitions conflicts with top-level field')
    if 'oasis7_required_wasm_packages' in plan and sorted(plan['oasis7_required_wasm_packages']) != sorted(raw['required_wasm_packages']):
        raise ValueError('ordinary_execution_contract.required_wasm_packages conflicts with top-level field')
    if (plan.get('ordinary_execution') == 'inline') != (raw['mode'] == 'inline'):
        raise ValueError('ordinary_execution_contract.mode conflicts with ordinary_execution')
    version = plan.get('ordinary_artifact_partition_version')
    if version in (1, 2) and raw['mode'] != f'artifact-v{version}':
        raise ValueError('ordinary_execution_contract.mode conflicts with artifact partition version')
    return raw


def required_wasm_packages(plan=None):
    plan = fast_plan(plan)
    if plan is None:
        return list(PORTABLE_REQUIRED_PACKAGES)
    if 'ordinary_execution_contract' in plan:
        contract = resolve_ordinary_execution_contract(plan)
        if plan.get('scope') in ('full', 'explicit-full') or plan['execution_profile'] in ('periodic-full', 'candidate-full'):
            return list(contract['required_wasm_packages'])
        return list(contract['required_wasm_packages'])
    selected = plan_list(plan, 'oasis7_required_wasm_packages', PORTABLE_REQUIRED_PACKAGES, nonempty=False)
    if plan.get('scope') in ('full', 'explicit-full') or plan['execution_profile'] in ('periodic-full', 'candidate-full'):
        return list(PORTABLE_REQUIRED_PACKAGES)
    return selected


def _workspace_package_dirs():
    workspace = tomllib.loads((ROOT / 'Cargo.toml').read_text())['workspace']
    excluded = {directory for pattern in workspace.get('exclude', []) for directory in ROOT.glob(pattern)}
    dirs = {}
    for member in workspace['members']:
        for directory in ROOT.glob(member):
            if directory not in excluded and (directory / 'Cargo.toml').is_file():
                manifest = tomllib.loads((directory / 'Cargo.toml').read_text())
                rel = directory.relative_to(ROOT).as_posix()
                dirs['' if rel == '.' else rel] = manifest['package']['name']
    return dirs


def _policy_expanded_packages(plan, pkg_dirs=None):
    selected = fast_plan(plan)
    if (selected is None
            or not selected.get('test_policy_changed', False)
            or _required_tier_only_policy_plan(selected)):
        return frozenset()
    policy_paths = selected.get('test_policy_paths')
    if not isinstance(policy_paths, list) or not policy_paths:
        return None
    dirs = _workspace_package_dirs() if pkg_dirs is None else pkg_dirs
    ordered = sorted(dirs.items(), key=lambda item: len(item[0]), reverse=True)
    owners = set()
    for path in policy_paths:
        if not isinstance(path, str) or not path or path.startswith('/') or '\\' in path:
            return None
        if any(part in ('', '.', '..') for part in path.split('/')):
            return None
        matched = None
        for rel_dir, pkg in ordered:
            if rel_dir:
                if path == rel_dir or path.startswith(rel_dir + '/'):
                    matched = pkg
                    break
            elif path.startswith(('src/', 'tests/', 'examples/', 'benches/')):
                matched = pkg
                break
        if matched is None:
            return None
        owners.add(matched)
    return frozenset(owners)


def workspace_package_manifests():
    workspace = tomllib.loads((ROOT / 'Cargo.toml').read_text())['workspace']
    excluded = {directory for pattern in workspace.get('exclude', []) for directory in ROOT.glob(pattern)}
    manifests = {}
    for member in workspace['members']:
        for directory in ROOT.glob(member):
            if directory not in excluded:
                manifest = tomllib.loads((directory / 'Cargo.toml').read_text())
                manifests[manifest['package']['name']] = manifest
    return manifests


def support_declared_features(package, extra, wasm_sets):
    """Validate declared support feature combinations against the tested manifest."""
    if not extra and not wasm_sets:
        return [], []
    manifest = workspace_package_manifests().get(package)
    if manifest is None:
        raise ValueError('support profile has no workspace manifest: ' + package)
    available = manifest.get('features', {})
    def qualify(features):
        result = []
        for feature in features:
            if not isinstance(feature, str):
                raise ValueError('invalid support feature')
            name = feature.removeprefix(package + '/')
            if name not in available or not re.fullmatch(r'[\w.+-]+', name):
                raise ValueError(f'unknown or invalid support feature: {package}/{name}')
            qualified = package + '/' + name
            if qualified not in result:
                result.append(qualified)
        return result
    if not isinstance(extra, list) or not isinstance(wasm_sets, list) or any(
            not isinstance(combination, list) for combination in wasm_sets):
        raise ValueError('invalid support feature combinations')
    return qualify(extra), [qualify(combination) for combination in wasm_sets]


def package_features(packages, plan=None, *, include_full=False):
    """Activate only features actually owned by a selected Cargo package."""
    manifests = workspace_package_manifests()
    expanded_pkgs = None if include_full else _policy_expanded_packages(plan)
    features = []
    for package in packages:
        if package not in manifests:
            raise ValueError('selected package has no workspace manifest: ' + package)
        available = manifests[package].get('features', {})
        pkg_expanded = expanded_pkgs is None or package in expanded_pkgs
        # An edited full=>required feature edge cannot silently drop the
        # existing required integration tests during a policy transition.
        tiers = ('test_tier_required', 'test_tier_full') if pkg_expanded else ('test_tier_required',)
        features.extend(package + '/' + tier for tier in tiers if tier in available)
        if pkg_expanded:
            features.extend(package + '/' + feature for feature in ('wasmtime', 'viewer_live_integration') if feature in available)
    return features


def required_arguments(plan=None, phase='native'):
    if phase == 'distfs-industry':
        targets = ordinary_fast_targets(plan)
        industry = _load_scope_config().get('distfs_industry_target') or _DEFAULT_SCOPE_CONFIG.get('distfs_industry_target', {})
        industry_pkg = industry.get('package')
        industry_kind = industry.get('target_kind')
        industry_name = industry.get('target_name')
        selected = targets is None or any(
            target['package'] in ('oasis7', industry_pkg)
            and target['target_kind'] == industry_kind
            and target['target_name'] == industry_name
            for target in targets)
        return ['run' if selected else 'skip']
    if phase == 'distfs-clippy-group':
        selected = fast_plan(plan)
        if selected is not None and selected.get('distfs_clippy_contract_version') == 1:
            ordinary_fast_targets(selected)
            return [selected['distfs_clippy_group']]
        return ['distfs']
    if phase == 'clippy-group':
        selected = fast_plan(plan)
        if selected is not None:
            if selected.get('fast_execution_version') == 1:
                ordinary_fast_targets(selected)
                return [selected.get('ordinary_clippy_group', 'oasis7_required')]
            if selected.get('ordinary_controls_in_rust_baseline_version') == 1:
                return [selected['ordinary_clippy_group']]
        return ['oasis7_required']
    if phase == 'wasm-group':
        selected = fast_plan(plan)
        if selected is not None and selected.get('ordinary_controls_in_rust_baseline_version') == 1:
            return [selected['ordinary_wasm_group']]
        return ['oasis7_required']
    if phase == 'baseline-checks':
        selected = fast_plan(plan)
        if selected is not None and selected.get('fast_execution_version') == 1:
            ordinary_fast_targets(selected)
            return selected['rust_baseline_checks']
        return list(RUST_BASELINE_CHECKS)
    if phase == 'wasm':
        packages = required_wasm_packages(plan)
        return [value for package in packages for value in ('-p', package)] + (
            ['--lib', '--target', 'wasm32-unknown-unknown', '--locked'] if packages else [])
    packages = required_packages(plan)
    if phase == 'packages':
        return packages
    if phase != 'native':
        raise ValueError('unknown ordinary command phase')
    if fast_plan(plan) is None:
        command = next(args for name, args, _ in build_variants('ordinary') if name == 'required')
        return command[1:-1]
    args = [value for package in packages for value in ('-p', package)] + ['--tests']
    features = package_features(packages, plan)
    return args + (['--features', ','.join(features)] if features else [])


def target_inventory(plan, version_key, targets_key):
    if type(plan[version_key]) is not int or plan[version_key] != 1:
        raise ValueError('unsupported ordinary target inventory: ' + version_key)
    targets = plan.get(targets_key)
    if not isinstance(targets, list) or not targets:
        raise ValueError('missing ordinary target inventory: ' + targets_key)
    packages = set(required_packages(plan))
    identities = set()
    fields = {'package', 'target_kind', 'target_name', 'default_features', 'features', 'cases'}
    for target in targets:
        if (not isinstance(target, dict) or not fields <= set(target)
                or set(target) - fields - {'case_prefixes'}
                or not isinstance(target['package'], str) or target['package'] not in packages
                or target['target_kind'] not in ('lib', 'test')
                or not isinstance(target['target_name'], str)
                or re.fullmatch(r'[A-Za-z_][A-Za-z0-9_-]*', target['target_name']) is None
                or type(target['default_features']) is not bool):
            raise ValueError('invalid ordinary target identity')
        for key in ('features', 'cases'):
            values = target[key]
            if (not isinstance(values, list) or (key == 'cases' and not values)
                    or any(not isinstance(value, str) or not value or '\n' in value or '\r' in value for value in values)
                    or len(values) != len(set(values))
                    or (key == 'features' and any(re.fullmatch(r'[A-Za-z_][A-Za-z0-9_-]*', value) is None for value in values))):
                raise ValueError('invalid ordinary target ' + key)
        if 'case_prefixes' in target:
            prefixes = target['case_prefixes']
            if (targets_key == 'ordinary_risk_targets'
                    or type(plan.get('ordinary_case_prefix_contract_version')) is not int
                    or plan['ordinary_case_prefix_contract_version'] != 1
                    or not isinstance(prefixes, list) or not prefixes
                    or any(not isinstance(prefix, str)
                           or re.fullmatch(r'(?:[A-Za-z_][A-Za-z0-9_]*::)+', prefix) is None
                           for prefix in prefixes)
                    or len(prefixes) != len(set(prefixes))
                    or any(not any(case.startswith(prefix) for prefix in prefixes)
                           for case in target['cases'])):
                raise ValueError('invalid ordinary target case prefixes')
        if not target['default_features'] and 'default' in target['features']:
            raise ValueError('ordinary target explicitly enables disabled default features')
        identity = (target['package'], target['target_kind'], target['target_name'])
        if identity in identities:
            raise ValueError('duplicate ordinary target identity')
        identities.add(identity)
    return targets


def ordinary_fast_targets(plan=None):
    """A versioned target inventory narrows only an unambiguous fast plan."""
    plan = fast_plan(plan)
    if (plan is None or 'fast_test_inventory_version' not in plan
            or plan['scope'] != 'targeted'
            or plan['execution_profile'] not in ('pr-fast', 'main-fast')
            or plan.get('test_policy_changed', False)):
        return None
    return target_inventory(plan, 'fast_test_inventory_version', 'ordinary_fast_targets')


def ordinary_full_fast_targets(plan=None):
    """Full runs retain the original inventory and add exact fast feature variants."""
    plan = fast_plan(plan)
    if (plan is None or 'full_fast_test_inventory_version' not in plan
            or plan['execution_profile'] not in ('periodic-full', 'candidate-full')):
        return None
    return target_inventory(plan, 'full_fast_test_inventory_version', 'ordinary_full_fast_targets')


def target_native_arguments(target):
    args = ['-p', target['package']]
    args += ['--lib'] if target['target_kind'] == 'lib' else ['--test', target['target_name']]
    if not target['default_features']:
        args.append('--no-default-features')
    if target['features']:
        args += ['--features', ','.join(target['features'])]
    return args


def ordinary_risk_targets(plan=None):
    """Preserve full scale contracts for affected package-wide ordinary runs."""
    plan = fast_plan(plan)
    if plan is None or 'risk_test_inventory_version' not in plan:
        return []
    targets = target_inventory(plan, 'risk_test_inventory_version', 'ordinary_risk_targets')
    if any(target['target_kind'] != 'test' or target['default_features'] is not True
           or target['features'] != ['test_tier_full'] for target in targets):
        raise ValueError('risk targets require complete default-feature full integrations')
    return targets


def ordinary_risk_supplements(plan=None):
    targets = ordinary_risk_targets(plan)
    if not targets or plan is None or not plan.get('test_policy_changed'):
        return targets
    expanded_pkgs = _policy_expanded_packages(plan)
    if expanded_pkgs is None:
        return []
    return [target for target in targets if target['package'] not in expanded_pkgs]


def required_native_commands(plan=None):
    targets = ordinary_fast_targets(plan)
    if targets is not None:
        handoffs = set(plan.get('ordinary_support_handoffs', ()))
        support = handoffs | set(plan.get('ordinary_support_deferred', ()))
        commands = ([target_native_arguments(target) for target in targets if target['package'] not in handoffs]
                    + [['-p', package, '--all-targets'] for package in sorted(support)])
        if plan.get('distfs_clippy_contract_version') == 1:
            commands.extend(load_distfs_clippy_commands())
        return commands
    arguments = required_arguments(plan)
    native = [arguments]
    return native + [target_native_arguments(target)
        for target in [*(ordinary_full_fast_targets(plan) or []), *ordinary_risk_supplements(plan)]]


def target_build_key(target):
    return target['package'], target['default_features'], tuple(target['features'])


def target_build_variants(targets, prefix, combine=False):
    if not combine:
        return [(prefix + str(index), ['test', *target_native_arguments(target), '--no-run'], target['features'])
                for index, target in enumerate(targets or [])]
    # Never unify features across package roots. Only targets of the same
    # package with the exact same feature request share a Cargo invocation.
    groups = {}
    for index, target in enumerate(targets or []):
        groups.setdefault(target_build_key(target), []).append((index, target))
    variants = []
    for members in groups.values():
        index, first = members[0]
        args = ['test', '-p', first['package']]
        for _, target in members:
            args += ['--lib'] if target['target_kind'] == 'lib' else ['--test', target['target_name']]
        if not first['default_features']:
            args.append('--no-default-features')
        if first['features']:
            args += ['--features', ','.join(first['features'])]
        variants.append((prefix + str(index), args + ['--no-run'], first['features']))
    return variants


def batch_full_fast(variants, target_specs, *, packages=None):
    """Coalesce consecutive exact-config full-fast trios without side binaries.

    Cargo metadata is an additional conservative optimization proof, never
    authority to omit a target. Missing proof keeps the original invocations.
    """
    groups = {}
    for i, (name, args, features) in enumerate(variants):
        spec = target_specs.get(name)
        if (name.startswith('required-full-fast-') and spec is not None
                and spec['default_features'] is False
                and spec['features'] == features
                and args == ['test', *target_native_arguments(spec), '--no-run']):
            groups.setdefault(target_build_key(spec), []).append(i)
    candidates = {}
    for key, indices in groups.items():
        if len(indices) != 3 or indices != list(range(indices[0], indices[0] + 3)):
            continue
        members = {variants[i][0]: target_specs[variants[i][0]] for i in indices}
        targets = {(s['target_kind'], s['target_name']) for s in members.values()}
        if len(targets) == 3 and sorted(kind for kind, _ in targets) == ['lib', 'test', 'test']:
            candidates[indices[0]] = (key[0], members, targets)
    if not candidates:
        return variants, {}
    if packages is None:
        try:
            packages = json.loads(subprocess.run(
                ['cargo', 'metadata', '--locked', '--offline', '--no-deps', '--format-version=1'],
                cwd=ROOT, check=True, text=True, capture_output=True, timeout=30).stdout)['packages']
        except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError):
            return variants, {}
    if not isinstance(packages, list) or any(not isinstance(pkg, dict) for pkg in packages):
        return variants, {}
    result, batches = [], {}
    i = 0
    while i < len(variants):
        candidate = candidates.get(i)
        if candidate is not None:
            package, members, targets = candidate
            matches = [pkg for pkg in packages if pkg.get('name') == package]
            if len(matches) == 1 and isinstance(matches[0].get('targets'), list):
                declared = matches[0]['targets']
                # Build scripts are not delivered executable targets. Any other
                # target kind (including bin/example/bench) retains serial builds.
                if all(isinstance(t, dict) and t.get('kind') in (['lib'], ['test'], ['custom-build'])
                       and isinstance(t.get('name'), str) for t in declared):
                    identities = {(t['kind'][0], t['name']) for t in declared}
                    if targets <= identities and len(identities) == len(declared):
                        grouped = target_build_variants(list(members.values()),
                                                        'required-full-fast-', combine=True)
                        if len(grouped) != 1:
                            raise ValueError('inconsistent full-fast batch target keys')
                        first = next(iter(members))
                        _, args, features = grouped[0]
                        result.append((first, args, features))
                        batches[first] = members
                        i += 3
                        continue
        result.append(variants[i])
        i += 1
    return result, batches


def formal_suites(plan=None):
    plan = fast_plan(plan)
    if plan is None:
        return list(SHARDS)
    selected = plan_list(plan, 'formal_suites', SHARDS, nonempty=False)
    if bool(selected) != ('formal_process' in plan.get('groups', [])):
        raise ValueError('formal suite selection disagrees with selected groups')
    if (plan.get('formal_full_profiles_only_version') == 1
            and plan['execution_profile'] in ('pr-fast', 'main-fast')):
        return selected
    if plan.get('scope') in ('full', 'explicit-full') or plan['execution_profile'] in ('periodic-full', 'candidate-full'):
        if not selected:
            raise ValueError('complete profile is missing formal suites')
        return list(SHARDS)
    return selected


def formal_configuration():
    candidate = json.loads(CONFIG.read_text())
    if FORMAL_AUTHORITY is None:
        return candidate
    trusted = json.loads(FORMAL_AUTHORITY.read_text())
    if trusted.get('schema_version') != 2 or candidate.get('schema_version') != 2:
        raise ValueError('unsupported trusted Formal inventory schema')
    result = json.loads(json.dumps(trusted))
    # Concurrency is an allowance, not added coverage: candidate declarations
    # must not widen the BASE's exact case/resource policy.
    owners = {}
    for suite, entries in trusted['suites'].items():
        for entry in entries:
            owners[(entry['binary'], entry['name'])] = (suite, entry)
    candidate_cases = set()
    for suite, entries in candidate['suites'].items():
        if suite not in SHARDS:
            raise ValueError('unknown logical Formal suite: ' + suite)
        for entry in entries:
            key = (entry['binary'], entry['name'])
            if key in candidate_cases:
                raise ValueError('duplicate candidate Formal case: ' + str(key))
            candidate_cases.add(key)
            if key in owners:
                if owners[key] != (suite, entry):
                    raise ValueError('candidate changes a trusted Formal case identity: ' + str(key))
            else:
                result['suites'].setdefault(suite, []).append(entry)
                owners[key] = (suite, entry)
    # A candidate can add coverage and dependencies. Removing its local entry
    # cannot remove the trusted expected case, ignored filter, batch or script.
    for key in ('binary_dependencies', 'script_dependencies', 'shell_tests',
                'legacy_ignored_filters', 'auxiliary_entries'):
        for owner, entries in candidate.get(key, {}).items():
            result.setdefault(key, {}).setdefault(owner, [])
            result[key][owner] = list(dict.fromkeys([*result[key][owner], *entries]))
    for binary, suite in candidate['environment_formal_batches'].items():
        previous = result['environment_formal_batches'].get(binary)
        if previous is not None and previous != suite:
            raise ValueError('candidate changes a trusted Formal batch owner: ' + binary)
        result['environment_formal_batches'][binary] = suite
    # Placement may change for whole cases only. The trusted selected physical
    # shard set is checked below before building or packaging any executable.
    for binary, entries in candidate.get('case_shards', {}).items():
        result.setdefault('case_shards', {}).setdefault(binary, {}).update(entries)
    return result


def formal_authority_digest():
    return digest(FORMAL_AUTHORITY) if FORMAL_AUTHORITY is not None else None


def formal_shards(plan=None):
    selected = set(formal_suites(plan))
    config = formal_configuration()
    # Logical ownership stays independent from the placement of whole cases.
    suites = {suite: entries for suite, entries in config['suites'].items() if suite in selected}
    overrides = config.get('case_shards', {})
    shards = {overrides.get(entry['binary'], {}).get(entry['name'], suite)
              for suite, entries in suites.items() for entry in entries}
    shards.update(suite for suite, entries in config['shell_tests'].items() if suite in selected and entries)
    shards.update(suite for suite in config['environment_formal_batches'].values() if suite in selected)
    for binary, suite in config['environment_formal_batches'].items():
        if suite in selected:
            explicit = {entry.get('name') for entries in config['suites'].values()
                        for entry in entries if entry.get('binary') == binary}
            shards.update(shard for name, shard in overrides.get(binary, {}).items() if name not in explicit)
    if shards - set(SHARDS):
        raise ValueError('unknown physical Formal shard')
    if fast_plan(plan) is not None and 'formal_shards' in plan:
        expected = set(plan_list(plan, 'formal_shards', SHARDS, nonempty=False))
        if not shards <= expected:
            raise ValueError('Formal coverage requires a shard outside the trusted plan')
    return [shard for shard in SHARDS if shard in shards]


def validate_plan_identity(plan):
    plan = fast_plan(plan)
    if plan is None:
        return
    architecture = plan.get('architecture', {})
    if not isinstance(architecture, dict):
        raise ValueError('invalid execution architecture identity')
    expected = {'tested': output(['git', 'rev-parse', 'HEAD']),
                'source': os.environ.get('SOURCE_SHA', output(['git', 'rev-parse', 'HEAD']))}
    for key, actual in expected.items():
        claims = [container[field] for container, field in ((plan, key + '_sha'), (architecture, key))
                  if field in container]
        if not claims or any(claimed != actual for claimed in claims):
            raise ValueError('execution plan identity mismatch: ' + key)


def reuse_ordinary_viewer_snapshot(plan):
    # Without a saved ordinary plan or with an exact-target/explicit-full plan,
    # keep the original contract. This predicate must not consult the checkout.
    return (plan is not None
            and plan.get('execution_profile') in ('pr-fast', 'main-fast')
            and plan.get('scope') in ('targeted', 'full')
            and (not plan.get('test_policy_changed', False) or _required_tier_only_policy_plan(plan))
            and ordinary_fast_targets(plan) is None)

def load_ordinary_viewer_snapshot_minimum_cases():
    config = Path(__file__).with_name('ci-required-scope.json')
    names = json.loads(config.read_text(encoding='utf-8')).get('ordinary_viewer_snapshot_minimum_cases')
    if (not isinstance(names, list) or not names
            or any(not isinstance(name, str) or not re.fullmatch(r'[a-zA-Z0-9_]+(?:::[a-zA-Z0-9_]+)*', name) for name in names)
            or names != sorted(set(names))):
        raise ValueError('invalid ordinary Viewer snapshot minimum inventory')
    prefix = 'viewer::runtime_live::tests::snapshot_progress::'
    return {prefix + name for name in names}


def validate_reused_viewer_snapshot(manifest, package):
    owner = artifact_logical_name('required', package, {'name': package, 'kind': ['lib']},
                                  True, manifest.get('execution_plan'))
    binary = manifest['binaries'].get(owner, {})
    executed = set(binary.get('tests', ())) - set(binary.get('ignored_tests', ()))
    if ((binary.get('package'), binary.get('target'), binary.get('target_kind'), binary.get('variant'))
            != (package, package, ['lib'], 'required') or not binary.get('ordinary') or not binary.get('test')
            or binary.get('default_features') is not True
            or 'test_tier_required' not in binary.get('features', ())
            or 'test_tier_full' in binary.get('features', ())
            or not load_ordinary_viewer_snapshot_minimum_cases() <= executed):
        raise ValueError('missing matching required Viewer snapshot coverage')


def snapshot_regressions(manifest):
    plan = fast_plan(manifest.get('execution_plan'))
    if ordinary_fast_targets(plan) is not None:
        return ()
    if plan is None:
        return DEFAULT_SNAPSHOT_REGRESSIONS
    packages = set(required_packages(plan))
    owners = _load_scope_config().get('snapshot_regression_owners') or _DEFAULT_SCOPE_CONFIG.get('snapshot_regression_owners', {})
    selected = tuple((owner, pattern) for owner, pattern in DEFAULT_SNAPSHOT_REGRESSIONS if owners[owner] in packages)
    viewer = 'viewer-snapshot-tests'
    if (owners[viewer] in packages and manifest.get('scope') == 'ordinary' and reuse_ordinary_viewer_snapshot(plan)
            and viewer not in manifest.get('binaries', {})):
        validate_reused_viewer_snapshot(manifest, owners[viewer])
        return tuple((owner, pattern) for owner, pattern in selected if owner != viewer)
    return selected

def validate_target_inventory(targets, binaries):
    expected = {(target['package'], (target['target_kind'],), target['target_name']): target for target in targets}
    actual = set()
    for binary in binaries:
        identity = (binary.get('package'), tuple(binary.get('target_kind', [])), binary.get('target'))
        if identity not in expected or identity in actual or not binary.get('test'):
            raise ValueError('ordinary target inventory mismatch')
        target = expected[identity]
        actual.add(identity)
        if (binary.get('requested_features') != target['features']
                or binary.get('default_features') is not target['default_features']
                or not set(target['features']) <= set(binary.get('features', []))
                or (not target['default_features'] and 'default' in binary.get('features', []))):
            raise ValueError('ordinary target feature inventory mismatch')
        behavior = set(binary.get('tests', [])) - set(binary.get('ignored_tests', []))
        target_case_inventory(target, behavior)
    if actual != set(expected):
        raise ValueError('ordinary target inventory mismatch')


def target_case_inventory(target, behavior):
    """Keep every actual case in each registered module, including new tests."""
    if not set(target['cases']) <= behavior:
        raise ValueError('ordinary target minimum case inventory mismatch')
    prefixes = target.get('case_prefixes')
    if prefixes is None:
        return behavior
    if any(not any(case.startswith(prefix) for case in behavior) for prefix in prefixes):
        raise ValueError('ordinary target case prefix has no executable tests')
    selected = {case for case in behavior if any(case.startswith(prefix) for prefix in prefixes)}
    if not set(target['cases']) <= selected:
        raise ValueError('ordinary target minimum case is outside its prefixes')
    return selected


def production_build_environment(env):
    compiler = shutil.which('rustc')
    if compiler is None:
        raise ValueError('trusted PATH has no rustc')
    return dict(env, RUSTC=compiler, CARGO_BUILD_RUSTC=compiler,
                CARGO_ENCODED_RUSTFLAGS='', RUSTFLAGS='', RUSTC_WRAPPER='',
                RUSTC_WORKSPACE_WRAPPER='', CARGO_BUILD_RUSTC_WRAPPER='',
                CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER='')


def production_context():
    return dict(version=1, compiler_policy='trusted-path', encoded_rustflags='',
                rustc_wrapper='', rustc_workspace_wrapper='', root_build_cfgs=[])


def validate_production_context(entry):
    context = entry.get('production_context')
    if (not isinstance(context, dict) or type(context.get('version')) is not int
            or context != production_context()):
        raise ValueError('missing controlled production build cfg context')


def production_binary_contract(plan):
    if not isinstance(plan, dict) or 'ordinary_production_binary' not in plan:
        return None
    spec = plan['ordinary_production_binary']
    if (not isinstance(spec, dict)
            or set(spec) != {'version', 'package', 'binary', 'features', 'default_features'}
            or type(spec['version']) is not int or spec['version'] != 1
            or any(not isinstance(spec[key], str)
                   or re.fullmatch(r'[A-Za-z0-9_][A-Za-z0-9_-]*', spec[key]) is None
                   for key in ('package', 'binary'))
            or spec['features'] != ['test_tier_required'] or spec['default_features'] is not True
            or not isinstance(plan.get('ordinary_execution_contract'), dict)
            or type(plan['ordinary_execution_contract'].get('version')) is not int
            or plan['ordinary_execution_contract']['version'] != (
                3 if 'ordinary_default_production_binary' in plan else 2)
            or plan.get('ordinary_execution') == 'inline' or 'ordinary_fast_targets' in plan):
        raise ValueError('invalid scheduled production binary contract')
    return spec


def validate_production_binary(manifest):
    spec = production_binary_contract(manifest.get('execution_plan'))
    if spec is None or manifest.get('scope') not in ('ordinary', 'all'):
        return
    binary = manifest.get('binaries', {}).get('viewer', {})
    if (not isinstance(binary, dict) or not isinstance(binary.get('profile'), dict)
            or any(not isinstance(binary.get(key), list)
                   or any(not isinstance(value, str) for value in binary[key])
                   for key in ('features', 'requested_features'))):
        raise ValueError('invalid scheduled production binary artifact metadata')
    requested = {value.split('/', 1)[-1] for value in binary.get('requested_features', ())
                 if isinstance(value, str) and ('/' not in value or value.split('/', 1)[0] == spec['package'])}
    if (binary.get('package') != spec['package'] or binary.get('target') != spec['binary']
            or binary.get('target_kind') != ['bin'] or binary.get('test') is not False
            or binary.get('profile', {}).get('test') is not False
            or binary.get('default_features') is not True
            or not set(spec['features']) <= requested
            or not set(spec['features']) <= set(binary.get('features', ()))):
        raise ValueError('missing matching scheduled production binary artifact')
    validate_production_context(binary)


def default_production_binary_contract(plan):
    if not isinstance(plan, dict) or 'ordinary_default_production_binary' not in plan:
        return None
    spec = plan['ordinary_default_production_binary']
    if (not isinstance(spec, dict) or set(spec) != {'version', 'package', 'binary', 'features',
                                                  'enabled_features', 'default_features'}
            or type(spec['version']) is not int or spec['version'] != 1
            or spec['default_features'] is not True
            or any(not isinstance(spec[key], str) or re.fullmatch(r'[A-Za-z0-9_][A-Za-z0-9_-]*', spec[key]) is None
                   for key in ('package', 'binary'))
            or any(not isinstance(spec[key], list) or len(spec[key]) > 256
                   or any(not isinstance(value, str) or re.fullmatch(r'[A-Za-z0-9_][A-Za-z0-9_-]*', value) is None
                          for value in spec[key]) or spec[key] != sorted(set(spec[key]))
                   for key in ('features', 'enabled_features'))
            or not set(spec['features']) <= set(spec['enabled_features'])
            or set(spec['enabled_features']) & {'test_tier_required', 'test_tier_full'}
            or not isinstance(plan.get('ordinary_execution_contract'), dict)
            or type(plan['ordinary_execution_contract'].get('version')) is not int
            or plan['ordinary_execution_contract']['version'] != 3
            or plan.get('ordinary_execution') == 'inline' or 'ordinary_fast_targets' in plan):
        raise ValueError('invalid isolated default production binary contract')
    return spec


def validate_default_production_binary(manifest):
    spec = default_production_binary_contract(manifest.get('execution_plan'))
    if spec is None or manifest.get('scope') not in ('ordinary', 'all'):
        return
    entry = manifest.get('binaries', {}).get('default-production-viewer', {})
    if (not isinstance(entry, dict) or entry.get('package') != spec['package'] or entry.get('target') != spec['binary']
            or entry.get('target_kind') != ['bin'] or entry.get('test') is not False
            or not isinstance(entry.get('profile'), dict) or entry['profile'].get('test') is not False
            or entry.get('default_features') is not True
            or entry.get('variant') != 'default-production-viewer'
            or entry.get('requested_features') != spec['features']
            or entry.get('features') != spec['enabled_features']):
        raise ValueError('missing exact isolated default production binary artifact')
    validate_production_context(entry)


# Support selectors also import this module with deliberately partial scope
# fixtures. Declaration completeness belongs to actual worker-role use, not to
# unrelated feature/inventory helpers at import time.
_WORKER_DECLARATIONS = [(pkg, cap['test_worker_executable']) for pkg, cap in _DEFAULT_CAPS.items()
                        if isinstance(cap, dict) and 'test_worker_executable' in cap]
_WORKER_OWNER, _WORKER_SPEC = (_WORKER_DECLARATIONS[0]
    if len(_WORKER_DECLARATIONS) == 1 and isinstance(_WORKER_DECLARATIONS[0][1], dict)
    else (None, {}))
_WASM_WORKER_LOGICAL = _WORKER_SPEC.get('logical')
_WASM_WORKER_ENV = _WORKER_SPEC.get('env')


def require_worker_declaration():
    if len(_WORKER_DECLARATIONS) != 1:
        raise ValueError('expected exactly one declared test worker executable')
    spec = _WORKER_SPEC
    if (not isinstance(_WORKER_OWNER, str) or not _WORKER_OWNER
            or set(spec) != {'feature', 'package', 'bin', 'features', 'logical', 'env'}
            or any(not isinstance(spec[key], str) or not spec[key]
                   for key in ('feature', 'package', 'bin', 'logical', 'env'))
            or _DEFAULT_CAPS.get(_WORKER_OWNER, {}).get('ordinary_package') is not True
            or spec['package'] not in _DEFAULT_CAPS
            or spec['logical'] != f"required-executable-{spec['package']}-bin-{spec['bin']}"
            or not re.fullmatch(r'[A-Z][A-Z0-9_]*', spec['env'])
            or not isinstance(spec['features'], list) or not spec['features']
            or any(not isinstance(feature, str) or not re.fullmatch(r'[A-Za-z0-9_][A-Za-z0-9_+.-]*', feature)
                   for feature in [spec['feature'], *spec['features']])
            or spec['features'] != sorted(set(spec['features']))):
        raise ValueError('invalid declared test worker executable')


def runtime_worker_harness(binary):
    require_worker_declaration()
    return (binary.get('package') == _WORKER_OWNER
            and binary.get('target_kind') == ['lib'] and binary.get('test') is True
            and _WORKER_SPEC['feature'] in binary.get('features', binary.get('enabled_features', ())))


def native_worker_host():
    return sys.platform == 'linux' and os.uname().machine in ('x86_64', 'aarch64')


def linux_worker_target(triple):
    return isinstance(triple, str) and '-linux-' in triple and triple.split('-')[0] in ('x86_64', 'aarch64')


def worker_build_variant():
    require_worker_declaration()
    return (_WASM_WORKER_LOGICAL,
            ['build', '-p', _WORKER_SPEC['package'], '--bin', _WORKER_SPEC['bin'],
             '--features', ','.join(_WORKER_SPEC['features'])],
            list(_WORKER_SPEC['features']))


def prepare_test_worker(env_file, features, default_features=False):
    """Build the declared native test executable; never accept an inherited path."""
    require_worker_declaration()
    env_file = Path(env_file)
    if not env_file.is_absolute() or env_file.is_symlink():
        raise ValueError('worker environment file must be an absolute non-symlink path')
    # A failed invocation must not leave a previous successful export behind.
    env_file.unlink(missing_ok=True)
    lines = ['unset ' + _WASM_WORKER_ENV]
    requested = features.split(',') if features else []
    if any(not re.fullmatch(r'[A-Za-z0-9_][A-Za-z0-9_+./-]*', feature) for feature in requested):
        raise ValueError('invalid worker harness features')
    if default_features:
        owner_manifest = ROOT / 'crates' / _WORKER_OWNER / 'Cargo.toml'
        owner = tomllib.loads(owner_manifest.read_text())
        if owner.get('package', {}).get('name') != _WORKER_OWNER:
            raise ValueError('invalid worker harness owner manifest')
        definitions = owner.get('features', {})
        pending, seen = ['default'], set()
        while pending:
            feature = pending.pop()
            if feature in seen:
                continue
            seen.add(feature)
            requested.append(feature)
            children = definitions.get(feature, [])
            if not isinstance(children, list) or any(not isinstance(child, str) for child in children):
                raise ValueError('invalid worker harness default features')
            pending.extend(child for child in children if child in definitions)
    enabled = {_WORKER_SPEC['feature'], _WORKER_OWNER + '/' + _WORKER_SPEC['feature']}
    if native_worker_host() and enabled.intersection(requested):
        _, args, required = worker_build_variant()
        env = build_environment('all')
        env.pop(_WASM_WORKER_ENV, None)
        matches = []
        command = ['cargo', *args, '--locked', '--message-format=json-render-diagnostics']
        print('+ ' + shlex.join(command), file=sys.stderr, flush=True)
        with subprocess.Popen(command, stdout=subprocess.PIPE, text=True, env=env, cwd=ROOT) as process:
            for line in process.stdout:
                try:
                    artifact = json.loads(line)
                except ValueError:
                    continue
                if artifact.get('reason') == 'compiler-message':
                    print(artifact['message'].get('rendered', ''), end='', file=sys.stderr)
                if artifact.get('reason') != 'compiler-artifact' or not artifact.get('executable'):
                    continue
                target = artifact.get('target', {})
                if target.get('kind') != ['bin'] or target.get('name') != _WORKER_SPEC['bin']:
                    continue
                manifest = Path(artifact['manifest_path']).resolve()
                if (not manifest.is_relative_to(ROOT.resolve())
                        or tomllib.loads(manifest.read_text())['package']['name'] != _WORKER_SPEC['package']
                        or artifact.get('profile', {}).get('test') is not False
                        or not set(required).issubset(artifact.get('features', []))):
                    raise ValueError('invalid built test worker identity')
                matches.append(Path(artifact['executable']))
            if process.wait() != 0:
                raise RuntimeError('test worker build failed')
        if len(matches) != 1:
            raise ValueError('expected exactly one built test worker executable')
        executable = matches[0]
        if (not executable.is_absolute() or executable.is_symlink()
                or not executable.resolve().is_relative_to((ROOT / 'target').resolve())
                or not executable.is_file() or not os.access(executable, os.X_OK)):
            raise ValueError('missing or unsafe built test worker executable')
        # Capture and recheck the actual artifact, rather than guessing a target filename.
        sha = digest(executable)
        checked_file(ROOT / 'target', str(executable.resolve().relative_to((ROOT / 'target').resolve())), sha)
        lines.append('export ' + _WASM_WORKER_ENV + '=' + shlex.quote(str(executable.resolve())))
    env_file.write_text('\n'.join(lines) + '\n')


def validate_runtime_worker(manifest):
    require_worker_declaration()
    binaries = manifest['binaries']
    triple = manifest.get('target_triple', '')
    required = (linux_worker_target(triple)
                and any(runtime_worker_harness(binary) for binary in binaries.values()))
    worker = binaries.get(_WASM_WORKER_LOGICAL)
    if worker is None:
        if required:
            raise ValueError('missing Runtime test worker executable')
        return
    if ((worker.get('package'), worker.get('target_kind'), worker.get('target'))
            != (_WORKER_SPEC['package'], ['bin'], _WORKER_SPEC['bin'])
            or worker.get('test') is not False
            or not isinstance(worker.get('features'), list) or not set(_WORKER_SPEC['features']).issubset(worker['features'])
            or worker.get('requested_features') != _WORKER_SPEC['features']):
        raise ValueError('invalid Runtime test worker executable')


def validate_ordinary_required_tier_features(manifest, plan=None):
    if manifest.get('scope') != 'ordinary':
        return
    effective_plan = fast_plan(plan if plan is not None else manifest.get('execution_plan'))
    if not _locked_required_tier_plan(effective_plan):
        return
    for logical, binary in manifest.get('binaries', {}).items():
        if not isinstance(binary, dict):
            raise ValueError(f'invalid ordinary artifact binary entry: {logical}')
        variant = binary.get('variant')
        if isinstance(variant, str) and variant.startswith('required-risk-'):
            continue
        for field in ('features', 'requested_features'):
            values = binary.get(field)
            if not isinstance(values, list) or any(not isinstance(item, str) for item in values):
                raise ValueError(f'ordinary required-tier artifact missing {field}: {logical}')
            if any(item == 'test_tier_full' or item.endswith('/test_tier_full') for item in values):
                raise ValueError(f'ordinary required-tier artifact leaked test_tier_full in {field}: {logical}')


def validate_ordinary_selection(manifest):
    validate_runtime_worker(manifest)
    plan = fast_plan(manifest.get('execution_plan'))
    validate_production_binary(manifest)
    validate_default_production_binary(manifest)
    validate_ordinary_required_tier_features(manifest, plan)
    partition = manifest.get('ordinary_partition')
    if partition is not None and manifest.get('scope') != 'ordinary':
        raise ValueError('ordinary partition requires an ordinary bundle')
    if plan is None:
        if partition not in (None, 'all'):
            raise ValueError('ordinary partition requires a compatible parent plan')
        return
    risk = ordinary_risk_targets(plan)
    if risk and manifest.get('scope') == 'all':
        raise ValueError('ordinary risk contracts require an ordinary bundle')
    supplements = ordinary_full_fast_targets(plan)
    if manifest.get('scope') != 'ordinary' and not (manifest.get('scope') == 'all' and supplements is not None):
        return
    binaries = [entry for entry in manifest['binaries'].values() if entry.get('ordinary')]
    if risk:
        supplements_risk = ordinary_risk_supplements(plan)
        supplement_ids = {(t['package'], t['target_kind'], t['target_name']) for t in supplements_risk}
        expanded_risk = [t for t in risk if (t['package'], t['target_kind'], t['target_name']) not in supplement_ids]
        for target in expanded_risk:
            matches = [binary for binary in binaries if binary.get('variant') == 'required'
                       and (binary['package'], binary['target_kind'], binary['target']) ==
                           (target['package'], [target['target_kind']], target['target_name'])]
            if (len(matches) != 1 or not matches[0].get('test')
                    or matches[0].get('default_features') is not True
                    or 'test_tier_full' not in matches[0].get('features', ())
                    or target['package'] + '/test_tier_full' not in matches[0].get('requested_features', ())
                    or not set(target['cases']) <= (set(matches[0]['tests']) - set(matches[0]['ignored_tests']))):
                raise ValueError('expanded required artifact lacks full risk contract')
        if supplements_risk:
            validate_target_inventory(supplements_risk, [binary for binary in binaries
                                      if binary.get('variant', '').startswith('required-risk-')])
            # Full supplements cannot stand in for the original required build.
            binaries = [binary for binary in binaries if not binary.get('variant', '').startswith('required-risk-')]
    targets = ordinary_partition_targets(plan, partition)
    if targets is not None:
        validate_target_inventory(targets, binaries)
        if partition not in (None, 'all'):
            variants = {(target['package'], target['target_kind'], target['target_name']): 'required-fast-' + str(index)
                        for index, target in enumerate(ordinary_fast_targets(plan))}
            for binary in binaries:
                identity = (binary['package'], binary['target_kind'][0], binary['target'])
                if binary.get('variant') != variants[identity]:
                    raise ValueError('ordinary partition target variant mismatch')
        return
    if supplements is not None:
        supplementary_binaries = [entry for entry in binaries
                                  if entry.get('variant', '').startswith('required-full-fast-')]
        validate_target_inventory(supplements, supplementary_binaries)
        variants = {(target['package'], target['target_kind'], target['target_name']): 'required-full-fast-' + str(index)
                    for index, target in enumerate(supplements)}
        for binary in supplementary_binaries:
            identity = (binary['package'], binary['target_kind'][0], binary['target'])
            if binary.get('variant') != variants[identity]:
                raise ValueError('ordinary full supplement target variant mismatch')
        # Supplementary no-default-feature harnesses cannot replace any of the
        # original required packages, including the same package's default build.
        binaries = [entry for entry in binaries if not entry.get('variant', '').startswith('required-full-fast-')]
    expected = set(required_packages(plan))
    actual = {entry.get('package') for entry in binaries}
    if actual != expected:
        raise ValueError('ordinary test package inventory mismatch')
    if not any(set(entry['tests']) - set(entry['ignored_tests']) for entry in binaries):
        raise ValueError('selected ordinary packages have no executable behavior tests')


def output(command):
    return subprocess.check_output(command, text=True, cwd=ROOT).strip()


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def _digest_pairs(items):
    entries = list(items)
    if not entries:
        return {}
    workers = (1 if os.environ.get('OASIS7_LOCAL_CHECK') == '1' or len(entries) <= 8
               else min(4, max(1, os.cpu_count() or 1), len(entries)))
    if workers <= 1:
        return {key: digest(path) for key, path in entries}
    with ThreadPoolExecutor(max_workers=workers) as pool:
        futures = {key: pool.submit(digest, path) for key, path in entries}
        return {key: future.result() for key, future in futures.items()}


def inventory(path, ignored=False, env=None):
    command = [str(path), '--list', '--format', 'terse']
    if ignored:
        command.append('--ignored')
    text = subprocess.check_output(command, text=True, env=env, timeout=120)
    return sorted(line[:-6] for line in text.splitlines() if line.endswith(': test'))


def inventory_pairs(items, env=None):
    entries = list(items)
    if not entries:
        return {}
    workers = 1 if os.environ.get('OASIS7_LOCAL_CHECK') == '1' else min(4, max(1, os.cpu_count() or 1), len(entries))
    if workers <= 1:
        return {key: (inventory(path, env=env), inventory(path, True, env=env)) for key, path in entries}
    with ThreadPoolExecutor(max_workers=workers) as pool:
        futures = {key: pool.submit(lambda p=path: (inventory(p, env=env), inventory(p, True, env=env)))
                   for key, path in entries}
        return {key: future.result() for key, future in futures.items()}


def resolve_suites(config, binaries):
    suites = {name: list(entries) for name, entries in config['suites'].items()}
    assigned = set()
    for entries in suites.values():
        for entry in entries:
            key = (entry['binary'], entry['name'])
            binary = binaries[entry['binary']]
            if key in assigned or entry['name'] not in binary['ignored_tests']:
                raise ValueError(f'duplicate or missing ignored acceptance: {key}')
            assigned.add(key)
    for binary, names in config.get('auxiliary_entries', {}).items():
        for name in names:
            if name not in binaries[binary]['tests'] or (binary, name) in assigned:
                raise ValueError(f'missing or independently scheduled auxiliary: {binary}: {name}')
    for binary, filters in config['legacy_ignored_filters'].items():
        expected = {name for name in binaries[binary]['ignored_tests']
                    if any(part in name for part in filters)}
        actual = {name for owner, name in assigned if owner == binary}
        if expected != actual:
            raise ValueError(f'ignored coverage changed: {binary}: {expected ^ actual}')
    # Preserve every configured Formal command with its original binary environment.
    # These are deliberately retained until equivalence to ordinary tests is proven.
    for binary, suite in config['environment_formal_batches'].items():
        if binary not in binaries:
            raise ValueError(f'required Formal batch binary is missing: {binary}')
        ordinary = set(binaries[binary]['tests']) - set(binaries[binary]['ignored_tests'])
        for name in sorted(ordinary):
            if 'formal' in name:
                suites[suite].append(dict(binary=binary, name=name, ignored=False))
    for suite, scripts in config['shell_tests'].items():
        suites[suite].extend(dict(script=script) for script in scripts)
    return suites


def resolve_shards(config, suites):
    """Move whole cases; logical suite ownership and coverage remain unchanged."""
    overrides = {(binary, name): shard for binary, names in config.get('case_shards', {}).items()
                 for name, shard in names.items()}
    if set(overrides.values()) - set(SHARDS):
        raise ValueError('unknown physical shard')
    result = {name: [] for name in SHARDS}
    used, assigned = set(), set()
    for suite, entries in suites.items():
        for entry in entries:
            key = (entry.get('binary', 'script'), entry.get('name', entry.get('script')))
            if key in assigned:
                raise ValueError(f'case scheduled more than once: {key}')
            assigned.add(key)
            shard = overrides.get(key, suite)
            if key in overrides:
                used.add(key)
            if shard not in result:
                raise ValueError(f'unknown physical shard: {shard}')
            result[shard].append(dict(entry, suite=suite))
    if used != set(overrides):
        raise ValueError(f'shard override does not name an actual case: {set(overrides) - used}')
    return result


FORMAL_COMPONENTS = ('formal-debug', 'formal-endpoint')
STORAGE_COMPONENTS = {
    'storage-required': ('formal-required',),
    'storage-executables': ('runtime', 'endpoint'),
    'storage-tests': ('distfs-tests', 'storage-libs'),
}
BUILD_COMPONENTS = (*FORMAL_COMPONENTS, *STORAGE_COMPONENTS)
ORDINARY_CANDIDATE_SHARDS = ('runtime', 'workspace')
ORDINARY_CANDIDATE_SHARD_SCOPES = frozenset(
    'ordinary-candidate-' + shard for shard in ORDINARY_CANDIDATE_SHARDS
)


def load_oasis7_required_packages(scope_config=None):
    config_path = Path(scope_config) if scope_config is not None else Path(__file__).resolve().parent / 'ci-required-scope.json'
    data = json.loads(config_path.read_text(encoding='utf-8'))
    caps = data.get('package_capabilities')
    if isinstance(caps, dict):
        derived = [pkg for pkg, cap in caps.items() if isinstance(cap, dict) and cap.get('ordinary_package') is True]
        if 'oasis7_required_packages' in data:
            legacy = data.get('oasis7_required_packages')
            if (not isinstance(legacy, list) or not legacy
                    or any(not isinstance(pkg, str) or not pkg or any(ch.isspace() for ch in pkg) for pkg in legacy)
                    or len(legacy) != len(set(legacy)) or set(legacy) != set(derived)):
                raise ValueError('invalid oasis7_required_packages in ' + str(config_path))
            return list(legacy)
        packages = derived
    else:
        packages = data.get('oasis7_required_packages')
    if (not isinstance(packages, list) or not packages
            or any(not isinstance(pkg, str) or not pkg or any(ch.isspace() for ch in pkg) for pkg in packages)
            or len(packages) != len(set(packages))):
        raise ValueError('invalid oasis7_required_packages in ' + str(config_path))
    return list(packages)


def load_legacy_viewer_process_consumers(scope_config=None):
    """Legacy package-wide plans need a Viewer executable for configured consumers."""
    config_path = Path(scope_config) if scope_config is not None else Path(__file__).resolve().parent / 'ci-required-scope.json'
    packages = json.loads(config_path.read_text(encoding='utf-8')).get('legacy_viewer_process_consumers')
    if (not isinstance(packages, list) or not packages
            or any(not isinstance(pkg, str) or not re.fullmatch(r'[A-Za-z0-9_-]+', pkg) for pkg in packages)
            or packages != sorted(set(packages))):
        raise ValueError('invalid legacy_viewer_process_consumers in ' + str(config_path))
    return frozenset(packages)


def snapshot_assembly_features(package):
    """Default snapshot coverage may need assembly, never either test tier."""
    capability = _load_scope_capabilities().get(package, {})
    if not isinstance(capability, dict):
        raise ValueError('invalid snapshot assembly capability')
    features = capability.get('snapshot_assembly_features', [])
    if (not isinstance(features, list) or len(features) > 16
            or any(not isinstance(feature, str)
                   or not re.fullmatch(r'[A-Za-z0-9_][A-Za-z0-9_+.-]*', feature)
                   or feature in {'test_tier_required', 'test_tier_full'} for feature in features)
            or features != sorted(set(features))
            or (features and capability.get('ordinary_package') is not True)):
        raise ValueError('invalid snapshot assembly features')
    return features



def build_variants(scope, plan=None, ordinary_partition=None):
    if ordinary_partition is not None and scope != 'ordinary':
        raise ValueError('ordinary partition requires ordinary build scope')
    if scope == 'all' and ordinary_risk_targets(plan):
        raise ValueError('ordinary risk contracts require ordinary build scope')
    required_features = ['test_tier_required']
    required_pkgs = load_oasis7_required_packages()
    required_package_args = [arg for package in required_pkgs for arg in ('-p', package)]
    scope_cfg = _load_scope_config()
    build_contracts = scope_cfg.get('artifact_build_contracts') or _DEFAULT_SCOPE_CONFIG.get('artifact_build_contracts', {})
    snapshot_owners = scope_cfg.get('snapshot_regression_owners') or _DEFAULT_SCOPE_CONFIG.get('snapshot_regression_owners', {})
    viewer_spec = build_contracts.get('viewer_binary', {})
    production = production_binary_contract(plan)
    default_production = default_production_binary_contract(plan)
    default_variants = []
    if default_production is not None:
        spec = default_production
        command = ['build', '-p', spec['package'], '--bin', spec['binary']]
        if spec['features']:
            command += ['--features', ','.join(spec['features'])]
        default_variants = [('default-production-viewer', command, spec['features'])]
    if production is not None:
        viewer_spec = {'package': production['package'], 'bin': production['binary']}
    runtime_spec = build_contracts.get('runtime_binary', {})
    endpoint_spec = build_contracts.get('endpoint_binary', {})
    distfs_lib_pkg = build_contracts.get('distfs_lib_package')
    formal_req_pkg = build_contracts.get('formal_required_package')
    storage_lib_pkgs = build_contracts.get('storage_lib_packages', ())
    viewer_snapshot_pkg = snapshot_owners.get('viewer-snapshot-tests')
    # Full and legacy snapshot variants preserve the original default features.
    variants = [
        ('viewer', ['build', '-p', viewer_spec['package'], '--bin', viewer_spec['bin'], '--features', 'test_tier_required'], required_features),
        ('required', ['test', *required_package_args, '--tests', '--features', 'test_tier_required', '--no-run'], required_features),
        ('runtime', ['build', '-p', runtime_spec['package'], '--bin', runtime_spec['bin'], '--features', 'test_tier_required'], required_features),
        ('endpoint', ['build', '-p', endpoint_spec['package'], '--bin', endpoint_spec['bin'], '--release'], []),
        ('distfs-tests', ['test', '-p', distfs_lib_pkg, '--lib', '--no-run'], []),
        *( [('snapshot-tests', ['test', '-p', 'oasis7', '--lib', '--no-run'], [])] if 'oasis7' in required_pkgs else [] ),
        ('viewer-snapshot-tests', ['test', '-p', viewer_snapshot_pkg, '--lib',
            *(['--features', ','.join(assembly)] if (assembly := snapshot_assembly_features(viewer_snapshot_pkg)) else []),
            '--no-run'], assembly),
    ]
    if scope == 'all':
        return variants + default_variants + target_build_variants(ordinary_full_fast_targets(plan), 'required-full-fast-')
    if scope == 'ordinary':
        targets = ordinary_fast_targets(plan)
        selected_targets = ordinary_partition_targets(plan, ordinary_partition)
        if targets is not None:
            variants = target_build_variants(targets, 'required-fast-',
                                            combine=plan.get('fast_execution_version') == 1)
            return [(name, args, features) for name, args, features in variants
                    if targets[int(name.removeprefix('required-fast-'))] in selected_targets]
        if fast_plan(plan) is not None:
            packages = set(required_packages(plan))
            native_args = required_arguments(plan)
            features = native_args[native_args.index('--features') + 1].split(',') if '--features' in native_args else []
            selected = [('required', ['test', *native_args, '--no-run'], features)]
            if production is not None or packages & load_legacy_viewer_process_consumers():
                viewer_features = (production['features'] if production is not None
                                   else package_features([viewer_spec['package']], plan))
                selected.insert(0, ('viewer', ['build', '-p', viewer_spec['package'], '--bin', viewer_spec['bin'],
                                               '--features', ','.join(viewer_features)], viewer_features))
            owners = snapshot_owners
            selected.extend(v for v in variants if owners.get(v[0]) in packages
                            and (v[0] != 'viewer-snapshot-tests' or not reuse_ordinary_viewer_snapshot(plan)
                                 or owners[v[0]] + '/test_tier_required' not in features))
            return (selected + default_variants + target_build_variants(ordinary_full_fast_targets(plan), 'required-full-fast-')
                    + target_build_variants(ordinary_risk_supplements(plan), 'required-risk-'))
        return [v for v in variants if v[0] in ('viewer', 'required', 'snapshot-tests', 'viewer-snapshot-tests')] + default_variants
    if scope in ('formal', 'storage', *BUILD_COMPONENTS):
        # Keep both core libraries and the exact Chain binary harness. Chain
        # configuration library tests belong to the ordinary required variant;
        # integration tests, viewer executables and snapshot variants run elsewhere.
        # The CI-only marker reproduces shared dependency features from all
        # required roots without compiling their unrelated harnesses.
        features = ['test_tier_required', 'ci_formal_required_features']
        if scope == 'storage-required':
            features.append(f'{formal_req_pkg}/ci_storage_acceptance')
        roots = ['-p', 'oasis7'] if 'oasis7' in workspace_package_manifests() else []
        core = ('formal-required', ['test', *roots, '-p', formal_req_pkg,
                '--lib', '--bins', '--features', ','.join(features), '--no-run'], features)
        result = [core, *(v for v in variants if v[0] in ('runtime', 'endpoint', 'distfs-tests'))]
        if scope in FORMAL_COMPONENTS:
            return [variant for variant in result if (variant[0] == 'endpoint') == (scope == 'formal-endpoint')]
        if scope == 'storage' or scope in STORAGE_COMPONENTS:
            storage_args = [arg for pkg in storage_lib_pkgs for arg in ('-p', pkg)]
            result.append(('storage-libs', ['test', *storage_args, '--lib', '--no-run'], []))
        return [v for v in result if v[0] in STORAGE_COMPONENTS[scope]] if scope in STORAGE_COMPONENTS else result
    raise ValueError('unknown build scope: ' + scope)


_ISOLATED_ORDINARY_BUILD_PREFIX = 'required-isolated-'


def load_ordinary_artifact_isolated_packages(scope_config=None):
    config_path = Path(scope_config) if scope_config is not None else Path(__file__).with_name('ci-required-scope.json')
    packages = json.loads(config_path.read_text(encoding='utf-8')).get('ordinary_artifact_isolated_packages', [])
    if (not isinstance(packages, list) or any(not isinstance(package, str) for package in packages)
            or packages != sorted(set(packages))
            or packages and not set(packages) <= set(load_oasis7_required_packages(config_path))):
        raise ValueError('invalid ordinary_artifact_isolated_packages in ' + str(config_path))
    return frozenset(packages)


def isolate_ordinary_builds(variants, isolated_packages):
    """Split only the mixed-package producer; do not change the plan or artifact identities."""
    for variant, args, features in variants:
        packages = [args[i + 1] for i, arg in enumerate(args) if arg == '-p']
        isolated = [package for package in packages if package in isolated_packages]
        if variant != 'required' or len(packages) < 2 or not isolated:
            yield variant, args, features
            continue
        first_package = args.index('-p')
        end_packages = first_package + 2 * len(packages)
        suffix = args[end_packages:]
        shared = [package for package in packages if package not in isolated_packages]
        groups = [('required', shared)] if shared else []
        groups.extend((_ISOLATED_ORDINARY_BUILD_PREFIX + package, [package]) for package in isolated)
        manifests = workspace_package_manifests() if any('/' not in feature for feature in features) else {}
        for name, roots in groups:
            # Legacy unqualified tier flags apply only to split groups whose
            # packages declare them. Qualified flags stay with their owner.
            available = {feature for package in roots for feature in manifests.get(package, {}).get('features', ())}
            selected = [
                feature for feature in features
                if (feature in available if '/' not in feature else feature.split('/', 1)[0] in roots)
            ]
            options = list(suffix)
            if '--features' in options:
                index = options.index('--features')
                options[index:index + 2] = ['--features', ','.join(selected)] if selected else []
            yield name, [*args[:first_package], *(arg for package in roots for arg in ('-p', package)),
                         *options], selected


def batch_ordinary_viewer_build(variants):
    """Batch equivalent viewer/live executable build into the ordinary required build."""
    variants = list(variants)
    viewer_idx = next((i for i, v in enumerate(variants) if v[0] == 'viewer'), None)
    required_idx = next((i for i, v in enumerate(variants) if v[0] == 'required'), None)
    if viewer_idx is None or required_idx is None:
        return variants
    _, viewer_args, viewer_features = variants[viewer_idx]
    _, req_args, req_features = variants[required_idx]
    if (len(viewer_args) < 5 or viewer_args[0] != 'build' or viewer_args[1] != '-p' or viewer_args[3] != '--bin'
            or req_args[:1] != ['test'] or '--tests' not in req_args or '--no-run' not in req_args):
        return variants
    viewer_pkg, viewer_bin = viewer_args[2], viewer_args[4]
    req_packages = [req_args[i + 1] for i, arg in enumerate(req_args) if arg == '-p']
    if viewer_pkg not in req_packages:
        return variants
    req_viewer_features = {
        f.split('/', 1)[1] if '/' in f else f
        for f in req_features
        if '/' not in f or f.split('/', 1)[0] == viewer_pkg
    }
    if any('/' in f and f.split('/', 1)[0] != viewer_pkg for f in viewer_features):
        return variants
    norm_viewer_features = {f.split('/', 1)[1] if '/' in f else f for f in viewer_features}
    if req_viewer_features != norm_viewer_features:
        return variants
    batched_args = ['build', *[arg for arg in req_args[1:] if arg != '--no-run']]
    tests_idx = batched_args.index('--tests')
    batched_args[tests_idx + 1:tests_idx + 1] = ['--bin', viewer_bin]
    variants[required_idx] = ('required', batched_args, req_features)
    del variants[viewer_idx]
    return variants


def artifact_logical_name(variant, package, target, test, plan=None, *, viewer_batched=True):
    """Production callers bind the Viewer alias to an actual batch; keep the prior helper default for fixed policy tests."""
    name, kinds = target['name'], tuple(target['kind'])
    if variant == 'storage-libs':
        return 'storage-lib-' + name
    if variant.startswith(('required-full-fast-', 'required-risk-')):
        # Preserve both feature variants of a package/target in full bundles.
        return variant + '-' + artifact_logical_name('required', package, target, test, plan=plan, viewer_batched=False)
    if variant.startswith('required-fast-'):
        return artifact_logical_name('required', package, target, test, plan=plan, viewer_batched=False)
    if variant not in ('required', 'formal-required'):
        return variant
    if test:
        alias_map = {'oasis7': 'oasis7-lib-tests', **_DEFAULT_LOGICAL_ALIASES}
        if isinstance(plan, dict) and 'ordinary_execution_contract' in plan:
            alias_map.update(resolve_ordinary_execution_contract(plan)['logical_harness_aliases'])
        if kinds == ('lib',) and name == package and package in alias_map:
            return alias_map[package]
        return 'required-test-' + package + '-' + '-'.join(kinds) + '-' + name
    if (viewer_batched and variant == 'required'
            and kinds == ('bin',) and name == 'oasis7_local_server'):
        return 'viewer'
    return 'required-executable-' + package + '-' + '-'.join(kinds) + '-' + name


def build_environment(scope):
    if scope in STORAGE_COMPONENTS:
        scope = 'storage'
    env = dict(os.environ)
    env.pop('RUSTC_WRAPPER', None)
    if scope in ('formal', 'storage', *BUILD_COMPONENTS):
        # Formal keeps the original cheap debug profile. Optimizing its entire
        # dependency graph and large test harnesses greatly increases cold cost.
        # Storage retains its established profile; release endpoint is separate.
        for profile in ('DEV', 'TEST'):
            env[f'CARGO_PROFILE_{profile}_OPT_LEVEL'] = '2' if scope == 'storage' else '0'
            env[f'CARGO_PROFILE_{profile}_DEBUG_ASSERTIONS'] = 'true'
            env[f'CARGO_PROFILE_{profile}_OVERFLOW_CHECKS'] = 'true'
    return env


def is_featureless_ordinary_libtest(args, features, variant, packages):
    return (not features and re.fullmatch(r'required-fast-[0-9]+', variant or '') is not None
            and len(args) == 6 and args[0] == 'test'
            and args[1] in ('-p', '--package') and args[2] in packages
            and tuple(args[3:]) == ('--lib', '--no-default-features', '--no-run'))


def limit_ordinary_runtime_libtest_jobs(scope, args, features, env, *, variant=None):
    job = env.get('GITHUB_JOB')
    standard_candidate = (
        job in ('oasis7-test-build-candidate', 'oasis7-test-build-candidate-workspace')
        and env.get('ORDINARY_RUNTIME_LIBTEST_STANDARD_RUNNER') == 'true'
        and env.get('OASIS7_FORBID_ORDINARY_DOCKER_WASM') == '1'
    )
    standard_trusted = (
        job == 'oasis7-test-build-trusted'
        and env.get('GITHUB_REF') == 'refs/heads/main'
        and env.get('ImageOS') == 'ubuntu24'
        and env.get('ORDINARY_ARTIFACT_CHECKOUT') == str(ORDINARY_HOST_CHECKOUT)
        and env.get('ORDINARY_RUNTIME_LIBTEST_STANDARD_RUNNER') != 'false'
    )
    # Inline fast builds execute in the required job, outside the candidate builders.
    inline_runtime = (
        job == 'oasis7-required'
        and env.get('ORDINARY_PARTITION') == 'all'
        and env.get('ImageOS') == 'ubuntu24'
        and (variant or '').startswith('required-fast-')
        and _DEFAULT_SCOPE_CONFIG.get('ordinary_runtime_observer_package') in _variant_packages(args or [])
    )
    # The required job can run directly on the host. Only the reusable
    # candidate and trusted builders require the image marker.
    image_builder = env.get('ORDINARY_BUILD_IMAGE') and (standard_candidate or standard_trusted)
    if scope != 'ordinary' or not (image_builder or inline_runtime):
        return False
    if any(arg == '--jobs' or arg.startswith(('-j', '--jobs=')) for arg in args):
        return False
    if not args or not ('--tests' in args or '--all-targets' in args
                        or (args[0] == 'test' and '--lib' in args)):
        return False
    limited = _DEFAULT_SCOPE_CONFIG.get('ordinary_standard_candidate_single_job_libtest_packages', [])
    # The selected targets determine whether rustc builds a libtest. Tier
    # features and variant names vary across full, fast and batched plans.
    return any(flag in ('-p', '--package') and package in limited
               for flag, package in zip(args, args[1:]))


_STANDARD_CONTAINER_EVENT_PATH = Path('/github/workflow/event.json')
_RUNTIME_OBSERVER_POLICY_FILE = 'scripts/ci-test-artifacts.py'
_RUNTIME_OBSERVER_SCOPE_FILE = 'scripts/ci-required-scope.json'


def ordinary_runtime_observation_policy(scope, args, features, env, plan, variant):
    """Opt in on the exact already-selected standard PR candidate. This is diagnostic only."""
    limited = _DEFAULT_SCOPE_CONFIG.get('ordinary_standard_candidate_single_job_libtest_packages', [])
    observer = _DEFAULT_SCOPE_CONFIG.get("ordinary_runtime_observer_package")
    if (sys.platform != 'linux' or env.get('GITHUB_JOB') != 'oasis7-test-build-candidate'
            or env.get('GITHUB_EVENT_NAME') != 'pull_request'
            or not isinstance(plan, dict) or plan.get('execution_profile') != 'pr-fast'
            or type(plan.get('fast_plan_version')) is not int or plan['fast_plan_version'] != 1
            or not isinstance(limited, list) or not isinstance(observer, str) or observer not in limited
            or not is_featureless_ordinary_libtest(args, features, variant, (observer,))
            or not limit_ordinary_runtime_libtest_jobs(scope, args, features, env, variant=variant)):
        return None
    policy = env.get('UNIT_PROFILE_POLICY_SHA', '')
    source = env.get('SOURCE_SHA', '')
    repo = env.get('GITHUB_REPOSITORY', '')
    if (not repo or plan.get('policy_sha') != policy or plan.get('source_sha') != source
            or any(not isinstance(sha, str) or re.fullmatch(r'[0-9a-f]{40}', sha) is None
                   for sha in (policy, source, plan.get('tested_sha')))
            or env.get('GITHUB_EVENT_PATH') != str(_STANDARD_CONTAINER_EVENT_PATH)):
        return None
    try:
        # Only the fixed job-container mount, never a candidate-chosen path.
        flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
        with os.fdopen(os.open(_STANDARD_CONTAINER_EVENT_PATH, flags), 'rb') as event:
            info = os.fstat(event.fileno())
            if not stat.S_ISREG(info.st_mode) or not 0 < info.st_size <= 1024 * 1024:
                return None
            raw = event.read(1024 * 1024 + 1)
        if len(raw) != info.st_size:
            return None
        change = json.loads(raw)['pull_request']
        base, head = change['base'], change['head']
        if (base['ref'] != 'main' or base['sha'] != policy or head['sha'] != source
                or base['repo']['full_name'] != repo or head['repo']['full_name'] != repo):
            return None
        if Path(__file__).resolve() != ROOT.resolve() / _RUNTIME_OBSERVER_POLICY_FILE:
            return None
        # A pre-observer policy or candidate edit to the executor/selection
        # config may build normally, but must not opt into this observer.
        subprocess.run(['git', '--no-replace-objects', 'diff', '--quiet',
                        '--no-ext-diff', '--no-textconv', policy, '--',
                        _RUNTIME_OBSERVER_POLICY_FILE, _RUNTIME_OBSERVER_SCOPE_FILE],
                       cwd=ROOT, timeout=2, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)
    except (OSError, ValueError, KeyError, RuntimeError, TypeError, subprocess.SubprocessError):
        return None
    return policy


def optional_runtime_observation_dir(resources):
    try:
        private_temp = Path(tempfile.mkdtemp(prefix='o7-runtime-observer-'))
    except OSError:
        print('::warning::Optional Runtime memory diagnostics unavailable', flush=True)
        return None

    def discard():
        try:
            shutil.rmtree(private_temp)
        except OSError:
            # Optional report disposal cannot replace the real build result.
            pass

    resources.callback(discard)
    return private_temp / 'metrics'


def visible_build_memory(cgroup=Path('/sys/fs/cgroup')):
    """Report readable cgroup v2 counters without making diagnostics a build input."""
    result = {}
    for name in ('memory.current', 'memory.peak', 'memory.max'):
        try:
            value = (cgroup / name).read_text(encoding='ascii').strip()
            if name == 'memory.max' and value == 'max':
                result[name] = value
            else:
                counter = int(value)
                if counter >= 0:
                    result[name] = counter
        except (OSError, ValueError):
            continue
    try:
        events = (cgroup / 'memory.events').read_text(encoding='ascii').splitlines()
    except (OSError, ValueError):
        events = ()
    for event in events:
        fields = event.split()
        if len(fields) == 2 and fields[0] in ('max', 'oom', 'oom_kill', 'oom_group_kill'):
            try:
                counter = int(fields[1])
            except ValueError:
                continue
            if counter >= 0:
                result['memory.events.' + fields[0]] = counter
    # Invocation watermarks include restored workspace file cache. These
    # instantaneous counters are not per-compiler RSS or peaks.
    try:
        rows = (cgroup / 'memory.stat').read_text(encoding='ascii').splitlines()
    except (OSError, ValueError):
        rows = ()
    for row in rows:
        fields = row.split()
        if len(fields) != 2 or fields[0] not in (
                'anon', 'file', 'kernel', 'shmem', 'inactive_file', 'active_file',
                'slab_reclaimable', 'slab_unreclaimable'):
            continue
        try:
            counter = int(fields[1])
        except ValueError:
            continue
        if counter >= 0:
            result['memory.stat.' + fields[0]] = counter
    return result


_ORDINARY_RUNTIME_RUSTC_GATE = r"""#!/bin/bash
set -euo pipefail
compiler=${1:?missing Rust compiler}
shift
crate_name=
test_harness=false
for arg in "$@"; do
    case "$arg" in
        --crate-name) crate_name=pending ;;
        --crate-name=*) crate_name=${arg#*=} ;;
        --test) test_harness=true ;;
        *) if [[ "$crate_name" == pending ]]; then crate_name=$arg; fi ;;
    esac
done
lock_mode=-s
if [[ "$test_harness" == true && -n "${CARGO_PKG_NAME:-}" &&
      "$crate_name" == "${CARGO_PKG_NAME//-/_}" ]]; then
    case " ${OASIS7_ORDINARY_SERIAL_RUSTC_PACKAGES:?} " in
        *" $CARGO_PKG_NAME "*) lock_mode=-x ;;
    esac
fi
# Keep the turnstile while waiting for the compiler gate, so a waiting
# exclusive test cannot be starved by newly arriving shared compilers.
exec 8>>"${OASIS7_ORDINARY_RUSTC_GATE_DIR:?}/admit"
exec 9>>"$OASIS7_ORDINARY_RUSTC_GATE_DIR/compile"
flock -x 8
flock "$lock_mode" 9
flock -u 8
exec 8>&-
if [[ "$lock_mode" == -x ]]; then
    printf '.\n' >>"$OASIS7_ORDINARY_RUSTC_GATE_DIR/libtest-starts" || true
    # Diagnostic only; the existing exclusive lock establishes start order.
    # Do not record compiler arguments, paths or environment.
    printf '%s\n' "$CARGO_PKG_NAME" >>"$OASIS7_ORDINARY_RUSTC_GATE_DIR/libtest-owners" || true
fi
# Keep the compiler lock across exec, including the link it drives.
exec "$compiler" "$@"
"""


@contextmanager
def ordinary_memory_log(variant, env, policy):
    started = time.monotonic()
    fields = dict(variant=variant, compiler_scheduling=policy,
                  cargo_build_jobs=int(env['CARGO_BUILD_JOBS']) if env.get('CARGO_BUILD_JOBS', '').isdecimal() else None)

    def emit(phase, **extra):
        print('ordinary_runtime_libtest_memory=' + json.dumps(dict(
            **fields, phase=phase, visible_cgroup=visible_build_memory(), **extra)), flush=True)

    emit('before')
    result = {'exit_code': None}
    try:
        yield result
    finally:
        emit('after', elapsed_seconds=round(time.monotonic() - started, 3), **result)


def run_trusted_prewarm(variant, args, env, *, max_jobs=2):
    # Respect a serial or bounded caller, including relative or unknown Cargo job settings.
    bound = max_jobs if type(max_jobs) is int and max_jobs >= 1 else 1
    if 'CARGO_BUILD_JOBS' in env:
        requested = env['CARGO_BUILD_JOBS']
        jobs = str(min(bound, int(requested))) if requested.isdecimal() and int(requested) >= 1 else '1'
    else:
        jobs = str(bound)
    child_env = {**env, 'CARGO_BUILD_JOBS': jobs}
    command = ['cargo', *args, '--locked']
    print('+ ' + ' '.join(command), flush=True)
    with ordinary_memory_log(variant, child_env, 'trusted_prewarm') as result:
        process = subprocess.run(command, env=child_env, cwd=ROOT)
        result['exit_code'] = process.returncode
        process.check_returncode()


def _ordinary_workspace_prewarm_layout():
    ws_toml = ROOT / 'Cargo.toml'
    if not ws_toml.is_file():
        return {}
    try:
        parsed_root = tomllib.loads(ws_toml.read_text(encoding='utf-8'))
    except (OSError, ValueError):
        return {}
    ws = parsed_root.get('workspace')
    if not isinstance(ws, dict):
        return {}
    ws_deps = ws.get('dependencies') if isinstance(ws.get('dependencies'), dict) else {}
    excluded = {d.resolve() for pat in ws.get('exclude', ()) for d in ROOT.glob(pat)}
    layout = {}
    for member in ws.get('members', ()):
        for directory in ROOT.glob(member):
            manifest_path = directory / 'Cargo.toml'
            if directory.resolve() in excluded or not manifest_path.is_file():
                continue
            try:
                manifest = tomllib.loads(manifest_path.read_text(encoding='utf-8'))
            except (OSError, ValueError):
                continue
            package = manifest.get('package', {})
            pkg = package.get('name')
            if not isinstance(pkg, str) or not pkg:
                continue
            has_lib = ('lib' in manifest) or (
                package.get('autolib', True) is not False and (directory / 'src/lib.rs').is_file()
            )
            bins, testable_bins = [], []
            known_bin_names, known_bin_paths = set(), set()
            if isinstance(manifest.get('bin'), list):
                for entry in manifest['bin']:
                    if isinstance(entry, dict) and isinstance(entry.get('name'), str):
                        known_bin_names.add(entry['name'])
                        if isinstance(entry.get('path'), str):
                            known_bin_paths.add((directory / entry['path']).resolve())
                        req_f = entry.get('required-features', [])
                        if isinstance(req_f, list) and all(isinstance(x, str) for x in req_f):
                            bins.append((entry['name'], tuple(req_f)))
                            if entry.get('test', True) is not False:
                                testable_bins.append((entry['name'], tuple(req_f)))
            if package.get('autobins', True) is not False:
                main_rs = directory / 'src/main.rs'
                if (main_rs.is_file() and pkg not in known_bin_names
                        and main_rs.resolve() not in known_bin_paths):
                    bins.append((pkg, ()))
                    testable_bins.append((pkg, ()))
                bin_dir = directory / 'src/bin'
                if bin_dir.is_dir():
                    for path in sorted(bin_dir.glob('*.rs')):
                        if path.stem not in known_bin_names and path.resolve() not in known_bin_paths:
                            bins.append((path.stem, ()))
                            testable_bins.append((path.stem, ()))
                    for path in sorted(bin_dir.glob('*/main.rs')):
                        if path.parent.name not in known_bin_names and path.resolve() not in known_bin_paths:
                            bins.append((path.parent.name, ()))
                            testable_bins.append((path.parent.name, ()))
            tests, all_test_names = [], set()
            known_test_paths = set()
            if isinstance(manifest.get('test'), list):
                for entry in manifest['test']:
                    if isinstance(entry, dict) and isinstance(entry.get('name'), str):
                        all_test_names.add(entry['name'])
                        if isinstance(entry.get('path'), str):
                            known_test_paths.add((directory / entry['path']).resolve())
                        if entry.get('test', True) is False:
                            continue
                        req_f = entry.get('required-features', [])
                        if isinstance(req_f, list) and all(isinstance(x, str) for x in req_f):
                            tests.append((entry['name'], tuple(req_f)))
            if package.get('autotests', True) is not False:
                test_dir = directory / 'tests'
                if test_dir.is_dir():
                    for path in sorted(test_dir.glob('*.rs')):
                        if path.stem not in all_test_names and path.resolve() not in known_test_paths:
                            all_test_names.add(path.stem)
                            tests.append((path.stem, ()))
                    for path in sorted(test_dir.glob('*/main.rs')):
                        if path.parent.name not in all_test_names and path.resolve() not in known_test_paths:
                            all_test_names.add(path.parent.name)
                            tests.append((path.parent.name, ()))
            norm_deps, dev_deps = [], []

            def collect_deps(table, out):
                if not isinstance(table, dict):
                    return
                for alias, spec in table.items():
                    if isinstance(spec, dict):
                        is_ws = spec.get('workspace') is True and isinstance(ws_deps.get(alias), dict)
                        base = ws_deps[alias] if is_ws else {}
                        dep_name = spec.get('package', base.get('package', alias))
                        if is_ws:
                            base_df = bool(base.get('default-features', True))
                            uses_df = True if base_df else bool(spec.get('default-features', False))
                        else:
                            uses_df = bool(spec.get('default-features', True))
                        feats = tuple(sorted(set(base.get('features', ())) | set(spec.get('features', ()))))
                        out.append((alias, dep_name, bool(spec.get('optional', False)), uses_df, feats))
                    else:
                        out.append((alias, alias, False, True, ()))

            collect_deps(manifest.get('dependencies'), norm_deps)
            collect_deps(manifest.get('build-dependencies'), norm_deps)
            collect_deps(manifest.get('dev-dependencies'), dev_deps)
            for target_expr, target_tbl in (manifest.get('target') or {}).items():
                compact = target_expr.replace(' ', '')
                if 'wasm32' in compact and 'not(target_arch="wasm32")' not in compact:
                    continue
                if isinstance(target_tbl, dict):
                    collect_deps(target_tbl.get('dependencies'), norm_deps)
                    collect_deps(target_tbl.get('build-dependencies'), norm_deps)
                    collect_deps(target_tbl.get('dev-dependencies'), dev_deps)
            raw_features = manifest.get('features')
            features_map = (
                {k: [x for x in v if isinstance(x, str)]
                 for k, v in raw_features.items()
                 if isinstance(k, str) and isinstance(v, list)}
                if isinstance(raw_features, dict) else {}
            )
            explicit_dep_refs = {
                item for items in features_map.values() for item in items if item.startswith('dep:')
            }
            for alias, _, is_opt, _, _ in norm_deps:
                if is_opt and f'dep:{alias}' not in explicit_dep_refs and alias not in features_map:
                    features_map[alias] = [f'dep:{alias}']
            layout[pkg] = {
                'features': features_map,
                'has_lib': has_lib,
                'bins': bins,
                'all_bin_names': known_bin_names | {name for name, _ in bins},
                'testable_bins': testable_bins,
                'tests': tests,
                'all_test_names': all_test_names,
                'norm_deps': norm_deps,
                'dev_deps': dev_deps,
            }
    return layout


def _resolve_ordinary_norm_features(roots, req_features, no_default, layout, *, include_dev=False):
    active = {}
    root_set = set(roots)
    cli_pkg_features = {}
    cli_opt_aliases = {}
    for feat in req_features:
        if '/' not in feat:
            continue
        lhs, rhs = feat.split('/', 1)
        if lhs in root_set:
            if lhs in layout and rhs in layout[lhs]['features']:
                cli_pkg_features.setdefault(lhs, set()).add(rhs)
        else:
            for r in roots:
                if r not in layout:
                    continue
                for alias, dep_name, is_opt, _, _ in layout[r]['norm_deps'] + layout[r]['dev_deps']:
                    if alias == lhs and dep_name in layout and rhs in layout[dep_name]['features']:
                        cli_pkg_features.setdefault(dep_name, set()).add(rhs)
                        if is_opt:
                            cli_opt_aliases.setdefault(r, set()).add(alias)
                            if alias in layout[r]['features']:
                                cli_pkg_features.setdefault(r, set()).add(alias)

    def activate(pkg, seeds, enable_default):
        avail = layout[pkg]['features']
        current = active.get(pkg)
        changed = False
        if current is None:
            current = set()
            active[pkg] = current
            changed = True
        candidates = set(seeds) | cli_pkg_features.get(pkg, set())
        if enable_default and 'default' in avail:
            candidates.add('default')
        pending = [name for name in candidates if name in avail and name not in current]
        for name in pending:
            current.add(name)
            changed = True
        while pending:
            item_feat = pending.pop()
            for token in avail.get(item_feat, ()):
                if not token.startswith('dep:') and '/' not in token:
                    if token in avail and token not in current:
                        current.add(token)
                        pending.append(token)
                        changed = True
                elif '/' in token and not token.startswith('dep:'):
                    lhs = token.split('/', 1)[0]
                    if not lhs.endswith('?') and lhs in avail and lhs not in current:
                        current.add(lhs)
                        pending.append(lhs)
                        changed = True
        return changed

    for root_pkg in roots:
        unqual = [feat for feat in req_features if '/' not in feat and feat in layout[root_pkg]['features']]
        activate(root_pkg, unqual, not no_default)
    if include_dev:
        for root_pkg in roots:
            for _, dep_name, is_opt, uses_df, feats in layout[root_pkg]['dev_deps']:
                if not is_opt and dep_name in layout:
                    activate(dep_name, feats, uses_df)
    progressed = True
    while progressed:
        progressed = False
        for pkg, enabled in list(active.items()):
            avail = layout[pkg]['features']
            opt_enabled = set(cli_opt_aliases.get(pkg, ()))
            subfeats = {}
            for feat in enabled:
                for token in avail.get(feat, ()):
                    if token.startswith('dep:'):
                        opt_enabled.add(token.removeprefix('dep:'))
                    elif '/' in token:
                        lhs, rhs = token.split('/', 1)
                        weak = lhs.endswith('?')
                        alias = lhs[:-1] if weak else lhs
                        if not weak:
                            opt_enabled.add(alias)
                        subfeats.setdefault(alias, set()).add(rhs)
            for alias, dep_name, is_opt, uses_df, feats in layout[pkg]['norm_deps']:
                if is_opt and alias not in opt_enabled:
                    continue
                if dep_name not in layout:
                    continue
                if activate(dep_name, set(feats) | subfeats.get(alias, set()), uses_df):
                    progressed = True
    return active


def _parse_ordinary_tests_invocation(args):
    if not args or args[0] not in ('build', 'test') or '--tests' not in args:
        return None
    no_default = False
    roots, explicit_bins, req_features, other_flags = [], [], [], []
    idx = 1
    while idx < len(args):
        token = args[idx]
        if token in ('-p', '--package'):
            if idx + 1 >= len(args):
                return None
            pkg_val = args[idx + 1]
            if not pkg_val or '@' in pkg_val or ':' in pkg_val:
                return None
            if pkg_val not in roots:
                roots.append(pkg_val)
            idx += 2
        elif token.startswith('--package='):
            pkg_val = token.split('=', 1)[1]
            if not pkg_val or '@' in pkg_val or ':' in pkg_val:
                return None
            if pkg_val not in roots:
                roots.append(pkg_val)
            idx += 1
        elif token == '--bin':
            if idx + 1 >= len(args) or not args[idx + 1]:
                return None
            if args[idx + 1] not in explicit_bins:
                explicit_bins.append(args[idx + 1])
            idx += 2
        elif token.startswith('--bin='):
            bin_val = token.split('=', 1)[1]
            if not bin_val:
                return None
            if bin_val not in explicit_bins:
                explicit_bins.append(bin_val)
            idx += 1
        elif token in ('--features', '-F'):
            if idx + 1 >= len(args):
                return None
            for feat in re.split(r'[,\s]+', args[idx + 1].strip()):
                if feat and feat not in req_features:
                    req_features.append(feat)
            idx += 2
        elif token.startswith('--features='):
            for feat in re.split(r'[,\s]+', token.split('=', 1)[1].strip()):
                if feat and feat not in req_features:
                    req_features.append(feat)
            idx += 1
        elif token == '--no-default-features':
            no_default = True
            idx += 1
        elif token in ('--tests', '--no-run', '--lib'):
            idx += 1
        elif token in ('--locked', '--offline', '--frozen', '--release'):
            if token not in other_flags:
                other_flags.append(token)
            idx += 1
        elif token in ('--profile', '--target'):
            if idx + 1 >= len(args) or not args[idx + 1]:
                return None
            other_flags.extend((token, args[idx + 1]))
            idx += 2
        elif token.startswith(('--profile=', '--target=')):
            if not token.split('=', 1)[1]:
                return None
            other_flags.append(token)
            idx += 1
        else:
            return None
    if not roots:
        return None
    return roots, explicit_bins, req_features, no_default, other_flags


def ordinary_non_libtest_prewarm_args(args, *, layout=None):
    """Convert an ordinary --tests graph into an exact unified non-libtest cargo build."""
    parsed = _parse_ordinary_tests_invocation(args)
    if parsed is None:
        return None
    roots, explicit_bins, req_features, no_default, other_flags = parsed
    if layout is None:
        layout = _ordinary_workspace_prewarm_layout()
    if any(root_pkg not in layout for root_pkg in roots):
        return None
    active_norm = _resolve_ordinary_norm_features(roots, req_features, no_default, layout)
    need_lib = False
    selected_bins = list(explicit_bins)
    for root_pkg in roots:
        info = layout[root_pkg]
        enabled = active_norm[root_pkg]
        if info['has_lib']:
            need_lib = True
        elif not any(bin_name in selected_bins for bin_name, _ in info['bins']):
            for bin_name, required_f in info['bins']:
                if set(required_f) <= enabled:
                    selected_bins.append(bin_name)
                    break
    extra_pkgs, extra_feats = [], []
    extra_default = {}
    for root_pkg in roots:
        for _, dep_name, _, uses_df, feats in layout[root_pkg]['dev_deps']:
            dep_info = layout.get(dep_name)
            if dep_info is None:
                continue
            in_graph = dep_name in active_norm or dep_name in roots
            if not in_graph:
                if (dep_info['has_lib']
                        and not any(bin_name in selected_bins for bin_name, _ in dep_info['bins'])):
                    if dep_name not in extra_pkgs:
                        extra_pkgs.append(dep_name)
                    extra_default[dep_name] = extra_default.get(dep_name, False) or uses_df
                    in_graph = True
            if not in_graph:
                continue
            if uses_df and 'default' in dep_info['features']:
                qualified_df = f'{dep_name}/default'
                if qualified_df not in extra_feats:
                    extra_feats.append(qualified_df)
            for feat in feats:
                if feat in dep_info['features']:
                    qualified = f'{dep_name}/{feat}'
                    if qualified not in extra_feats:
                        extra_feats.append(qualified)
    if extra_pkgs:
        need_lib = True
    if not need_lib and not selected_bins:
        return None
    emit_no_default = no_default or any(not extra_default.get(pkg, False) for pkg in extra_pkgs)
    effective_features = []
    if emit_no_default and not no_default:
        for root_pkg in roots:
            if 'default' in layout[root_pkg]['features']:
                effective_features.append(f'{root_pkg}/default')
    qualify_unqualified = bool(extra_pkgs)
    for feat in req_features:
        if qualify_unqualified and '/' not in feat:
            for root_pkg in roots:
                if feat in layout[root_pkg]['features']:
                    qf = f'{root_pkg}/{feat}'
                    if qf not in effective_features:
                        effective_features.append(qf)
        elif feat not in effective_features:
            effective_features.append(feat)
    for feat in extra_feats:
        if feat not in effective_features:
            effective_features.append(feat)
    out = ['build']
    for pkg in [*roots, *extra_pkgs]:
        out.extend(('-p', pkg))
    if need_lib:
        out.append('--lib')
    for bin_name in selected_bins:
        out.extend(('--bin', bin_name))
    if emit_no_default:
        out.append('--no-default-features')
    if effective_features:
        out.extend(('--features', ','.join(effective_features)))
    out.extend(other_flags)
    return out


def _ordinary_candidate_runtime_package():
    pkg = _DEFAULT_SCOPE_CONFIG.get('ordinary_runtime_observer_package')
    if not isinstance(pkg, str) or not pkg:
        raise ValueError('missing ordinary_runtime_observer_package for candidate shard split')
    return pkg


def _variant_packages(args):
    return [pkg for flag, pkg in zip(args, args[1:]) if flag in ('-p', '--package')] + [
        token.split('=', 1)[1] for token in args if token.startswith('--package=')
    ]


def ordinary_non_runtime_target_libtest_prewarm_args(args, *, layout=None):
    """Prewarm unambiguous thin --bin / --test harnesses in parallel while keeping all -p roots unified."""
    limited = set(_DEFAULT_SCOPE_CONFIG.get('ordinary_standard_candidate_single_job_libtest_packages', ()))
    if not limited:
        return None
    parsed = _parse_ordinary_tests_invocation(args)
    if parsed is None:
        return None
    roots, _, req_features, no_default, other_flags = parsed
    if not any(pkg in limited for pkg in roots):
        return None
    if layout is None:
        layout = _ordinary_workspace_prewarm_layout()
    if any(root_pkg not in layout for root_pkg in roots):
        return None
    active_norm = _resolve_ordinary_norm_features(roots, req_features, no_default, layout)
    forbidden_bins = set()
    forbidden_tests = set()
    per_pkg_targets = []
    for pkg in roots:
        info = layout[pkg]
        enabled = active_norm[pkg]
        enabled_bins = [
            bin_name for bin_name, required_f in info.get('testable_bins', ())
            if set(required_f) <= enabled
        ]
        enabled_tests = [
            test_name for test_name, required_f in info.get('tests', ())
            if set(required_f) <= enabled
        ]
        forbidden_bins.update(set(info.get('all_bin_names', ())) - set(enabled_bins))
        forbidden_tests.update(set(info.get('all_test_names', ())) - set(enabled_tests))
        per_pkg_targets.append((enabled_bins, enabled_tests))
    target_bins, target_tests = [], []
    for enabled_bins, enabled_tests in per_pkg_targets:
        for bin_name in enabled_bins:
            if bin_name not in forbidden_bins and bin_name not in target_bins:
                target_bins.append(bin_name)
        for test_name in enabled_tests:
            if test_name not in forbidden_tests and test_name not in target_tests:
                target_tests.append(test_name)
    if not target_bins and not target_tests:
        return None
    out = ['test', '--no-run']
    for pkg in roots:
        out.extend(('-p', pkg))
    for bin_name in target_bins:
        out.extend(('--bin', bin_name))
    for test_name in target_tests:
        out.extend(('--test', test_name))
    if no_default:
        out.append('--no-default-features')
    if req_features:
        out.extend(('--features', ','.join(req_features)))
    out.extend(other_flags)
    return out


def _enabled_optional_dep_aliases(pkg, enabled_features, layout):
    avail = layout[pkg]['features']
    opt = set()
    for feat in enabled_features:
        for token in avail.get(feat, ()):
            if token.startswith('dep:'):
                opt.add(token.removeprefix('dep:'))
            elif '/' in token:
                lhs = token.split('/', 1)[0]
                if not lhs.endswith('?'):
                    opt.add(lhs)
    return opt


def _cargo_addressable_shard_qualifiers(shard_roots, cur_active, layout):
    """Map workspace package -> CLI --features LHS addressable from shard_roots without activating disabled optional deps."""
    root_set = set(shard_roots)
    qualifiers = {pkg: pkg for pkg in shard_roots if pkg in layout}
    alias_bindings = {}
    for root_pkg in shard_roots:
        if root_pkg not in layout:
            continue
        opt_enabled = _enabled_optional_dep_aliases(
            root_pkg, cur_active.get(root_pkg, set()), layout)
        for alias, dep_name, is_opt, _, _ in (
                layout[root_pkg]['norm_deps'] + layout[root_pkg]['dev_deps']):
            if alias in root_set:
                continue
            safe = (dep_name in layout) and (not is_opt or alias in opt_enabled)
            alias_bindings.setdefault(alias, []).append((dep_name, safe))
    for alias in sorted(alias_bindings):
        entries = alias_bindings[alias]
        targets = {dep_name for dep_name, _ in entries}
        if len(targets) == 1 and all(safe for _, safe in entries):
            qualifiers.setdefault(next(iter(targets)), alias)
    return qualifiers


def split_ordinary_candidate_variants(variants, candidate_shard, *, layout=None):
    """Partition ordinary build variants into disjoint runtime vs workspace candidate shards."""
    if candidate_shard not in ORDINARY_CANDIDATE_SHARDS:
        raise ValueError(f'unknown ordinary candidate shard: {candidate_shard!r}')
    rt_pkg = _ordinary_candidate_runtime_package()
    if layout is None:
        layout = _ordinary_workspace_prewarm_layout()
    selected = []
    for variant, args, features in variants:
        if variant == 'required':
            parsed = _parse_ordinary_tests_invocation(args)
            if parsed is None:
                raise ValueError('cannot shard unrecognized ordinary required invocation')
            roots, explicit_bins, req_features, no_default, other_flags = parsed
            if any(root_pkg not in layout for root_pkg in roots):
                raise ValueError('ordinary required invocation references unknown workspace package')
            for bin_name in explicit_bins:
                owners = [pkg for pkg in roots if any(bin_name == cand for cand, _ in layout[pkg]['bins'])]
                if len(owners) != 1:
                    raise ValueError(f'ordinary required invocation has unmapped or ambiguous binary: {bin_name}')
            shard_roots = ([pkg for pkg in roots if pkg == rt_pkg]
                           if candidate_shard == 'runtime'
                           else [pkg for pkg in roots if pkg != rt_pkg])
            if not shard_roots:
                continue
            active_full = _resolve_ordinary_norm_features(
                roots, req_features, no_default, layout, include_dev=True)
            base_active = _resolve_ordinary_norm_features(
                shard_roots, [], no_default, layout, include_dev=True)
            base_qual = _cargo_addressable_shard_qualifiers(shard_roots, base_active, layout)
            lhs_to_pkg = {alias: pkg for pkg, alias in base_qual.items()}
            shard_req = []
            for feat in req_features:
                if '/' in feat:
                    lhs, rhs = feat.split('/', 1)
                    target_pkg = lhs_to_pkg.get(lhs)
                    if (target_pkg is not None
                            and rhs in layout[target_pkg]['features']
                            and feat not in shard_req):
                        shard_req.append(feat)
                elif any(feat in layout[pkg]['features'] for pkg in shard_roots) and feat not in shard_req:
                    shard_req.append(feat)
            while True:
                cur_active = _resolve_ordinary_norm_features(
                    shard_roots, shard_req, no_default, layout, include_dev=True)
                qualifiers = _cargo_addressable_shard_qualifiers(shard_roots, cur_active, layout)
                ordered_pkgs = [pkg for pkg in shard_roots if pkg in cur_active] + [
                    pkg for pkg in sorted(cur_active) if pkg not in shard_roots
                ]
                added = False
                for pkg in ordered_pkgs:
                    lhs = qualifiers.get(pkg)
                    if lhs is None:
                        continue
                    missing = active_full.get(pkg, set()) - cur_active[pkg]
                    ordered_feats = (['default'] if 'default' in missing else []) + sorted(
                        f for f in missing if f != 'default'
                    )
                    for feat in ordered_feats:
                        if feat in layout[pkg]['features']:
                            qualified = f'{lhs}/{feat}'
                            if qualified not in shard_req:
                                shard_req.append(qualified)
                                added = True
                                break
                    if added:
                        break
                if not added:
                    break
            shard_bins = [
                bin_name for bin_name in explicit_bins
                if any(bin_name == cand for pkg in shard_roots for cand, _ in layout[pkg]['bins'])
            ]
            pkg_args = [tok for pkg in shard_roots for tok in ('-p', pkg)]
            feat_args = (['--no-default-features'] if no_default else []) + (
                ['--features', ','.join(shard_req)] if shard_req else []
            )
            if shard_bins:
                bin_args = [tok for bin_name in shard_bins for tok in ('--bin', bin_name)]
                shard_args = ['build', *pkg_args, '--tests', *bin_args, *feat_args, *other_flags]
            else:
                shard_args = ['test', *pkg_args, '--tests', *feat_args, '--no-run', *other_flags]
            selected.append((variant, shard_args, features))
        else:
            pkgs = _variant_packages(args)
            owns_rt_libtest = rt_pkg in pkgs and ('--lib' in args or '--tests' in args)
            owner_shard = 'runtime' if owns_rt_libtest else 'workspace'
            if candidate_shard == owner_shard:
                selected.append((variant, args, features))
    return selected


def warm_ordinary_dependencies(plan=None):
    """Build non-libtest unified dependency graphs for all ordinary variants."""
    validate_plan_identity(plan)
    layout = _ordinary_workspace_prewarm_layout()
    variants = list(isolate_ordinary_builds(build_variants('ordinary', plan),
                                            load_ordinary_artifact_isolated_packages()))
    if production_binary_contract(plan) is None:
        variants = batch_ordinary_viewer_build(variants)
    warm_steps = []
    for name, args, features in variants:
        if name == 'required' or name.startswith(_ISOLATED_ORDINARY_BUILD_PREFIX):
            warm = ordinary_non_libtest_prewarm_args(args, layout=layout)
            if warm:
                warm_steps.append((name, warm))
            if name == 'required' and len(_variant_packages(args)) > 1:
                for _, shard_args, _ in split_ordinary_candidate_variants(
                        [(name, args, features)], 'runtime', layout=layout):
                    rt_warm = ordinary_non_libtest_prewarm_args(shard_args, layout=layout)
                    if rt_warm and rt_warm != warm:
                        warm_steps.append(('required-candidate-runtime', rt_warm))
        elif name in ('viewer', 'default-production-viewer') and args[:1] == ['build']:
            warm_steps.append((name, list(args)))
        elif name in ('snapshot-tests', 'viewer-snapshot-tests') and args[:1] == ['test'] and '--lib' in args:
            warm_steps.append((name, ['build', *(tok for tok in args[1:] if tok != '--no-run')]))
    if not warm_steps:
        # A successful empty run would reserve the immutable dependency key.
        raise ValueError('ordinary dependency warmup requires a non-empty prewarm graph')
    if native_worker_host() and _WORKER_SPEC.get('package') in layout:
        worker_name, worker_args, _ = worker_build_variant()
        warm_steps.append((worker_name, worker_args))
    env = build_environment('ordinary')
    for name, warm_args in warm_steps:
        run_trusted_prewarm(name, warm_args, env, max_jobs=4)


def trusted_non_runtime_prewarm_args(args):
    """Strip single-job Runtime packages so multi-package trusted builds warm non-Runtime graphs in parallel."""
    limited = set(_DEFAULT_SCOPE_CONFIG.get('ordinary_standard_candidate_single_job_libtest_packages', ()))
    if not limited or not args or '--tests' not in args:
        return None
    excluded = {pkg for flag, pkg in zip(args, args[1:])
                if flag in ('-p', '--package') and pkg in limited}
    if not excluded:
        return None
    # Only the default viewer is batched into --tests. Keep its explicit
    # binary target on the full build when prewarming excludes the owner.
    viewer = _DEFAULT_SCOPE_CONFIG['artifact_build_contracts']['viewer_binary']
    kept, remaining = [], 0
    idx = 0
    while idx < len(args):
        token = args[idx]
        if token in ('-p', '--package') and idx + 1 < len(args):
            pkg = args[idx + 1]
            if pkg in excluded:
                idx += 2
                continue
            remaining += 1
            kept.extend((token, pkg))
            idx += 2
            continue
        if (token == '--bin' and viewer['package'] in excluded
                and idx + 1 < len(args) and args[idx + 1] == viewer['bin']):
            idx += 2
            continue
        if token == '--features' and idx + 1 < len(args):
            # Cargo rejects package-qualified features after their owner is removed.
            features = [f for f in args[idx + 1].split(',')
                        if not ('/' in f and f.split('/', 1)[0] in excluded)]
            if features:
                kept.extend((token, ','.join(features)))
            idx += 2
            continue
        kept.append(token)
        idx += 1
    return kept if remaining else None



def ordinary_runtime_compiler_environment(env, resources, *, args=None):
    """Bound one Cargo graph without changing its features or artifact selection."""
    serial = {**env, 'CARGO_BUILD_JOBS': '1'}
    if env.get('GITHUB_JOB') == 'oasis7-required':
        return serial, 'serial_inline_runtime_libtest'
    # Trusted cache writers must not inject a random temporary RUSTC_WRAPPER
    # path into build-script fingerprints (e.g. oasis7_chain_runtime/build.rs).
    if env.get('GITHUB_JOB') == 'oasis7-test-build-trusted':
        return serial, 'serial_trusted_cache_writer'
    # The exclusive rustc gate still allowed concurrent Cargo units to exhaust
    # Candidate memory. Bound the entire graph for the selected heavy variants.
    if env.get('GITHUB_JOB') == 'oasis7-test-build-candidate':
        return serial, 'serial_candidate_runtime_libtest'
    if env.get('GITHUB_JOB') == 'oasis7-test-build-candidate-workspace':
        rt_pkg = _DEFAULT_SCOPE_CONFIG.get('ordinary_runtime_observer_package')
        if args is None or (isinstance(rt_pkg, str) and rt_pkg in _variant_packages(args)):
            return serial, 'serial_candidate_runtime_libtest'
        raw_jobs = env.get('CARGO_BUILD_JOBS')
        if raw_jobs is not None:
            if not raw_jobs.isdecimal() or int(raw_jobs) <= 1:
                return serial, 'serial_candidate_runtime_libtest'
            jobs = str(min(2, int(raw_jobs)))
        else:
            jobs = '2'
        return {**env, 'CARGO_BUILD_JOBS': jobs}, 'bounded_candidate_workspace_libtest'
    # Never replace a configured workspace wrapper or increase an explicit
    # serial setting. Without local locking, retain #9001's serial behavior.
    if (sys.platform != 'linux' or env.get('CARGO_BUILD_JOBS') == '1'
            or env.get('RUSTC_WORKSPACE_WRAPPER') or shutil.which('flock') is None):
        return serial, 'serial_fallback'
    try:
        root = Path(resources.enter_context(tempfile.TemporaryDirectory(prefix='o7-rustc-gate-')))
        wrapper = root / 'rustc-gate'
        wrapper.write_text(_ORDINARY_RUNTIME_RUSTC_GATE, encoding='utf-8')
        wrapper.chmod(0o700)
    except OSError:
        return serial, 'serial_fallback'
    return {**env, 'CARGO_BUILD_JOBS': '2', 'RUSTC_WRAPPER': str(wrapper),
            'OASIS7_ORDINARY_RUSTC_GATE_DIR': str(root),
            'OASIS7_ORDINARY_SERIAL_RUSTC_PACKAGES': ' '.join(
                _DEFAULT_SCOPE_CONFIG['ordinary_standard_candidate_single_job_libtest_packages'])}, 'exclusive_runtime_libtest'


def ordinary_runtime_exclusive_starts(env, scheduling):
    if scheduling != 'exclusive_runtime_libtest':
        return None
    try:
        return (Path(env['OASIS7_ORDINARY_RUSTC_GATE_DIR']) / 'libtest-starts').stat().st_size // 2
    except FileNotFoundError:
        return 0  # A cache hit does not start rustc.
    except OSError:
        return None


def ordinary_runtime_exclusive_owners(env, scheduling, expected_starts):
    """Bounded diagnostic owner order; never a coverage or cache receipt."""
    if scheduling != 'exclusive_runtime_libtest' or expected_starts is None:
        return None
    if expected_starts == 0:
        return []
    if not 0 < expected_starts <= 64:
        return None
    try:
        path = Path(env['OASIS7_ORDINARY_RUSTC_GATE_DIR']) / 'libtest-owners'
        flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
        with os.fdopen(os.open(path, flags), 'rb') as stream:
            info = os.fstat(stream.fileno())
            if not stat.S_ISREG(info.st_mode) or not 0 < info.st_size <= 4096:
                return None
            raw = stream.read(4097)
            if len(raw) != info.st_size or not raw.endswith(b'\n'):
                return None
        names = raw.decode('ascii').splitlines()
        allowed = _DEFAULT_SCOPE_CONFIG.get('ordinary_standard_candidate_single_job_libtest_packages', ())
        if len(names) != expected_starts or any(name not in allowed for name in names):
            return None
        return names
    except (OSError, ValueError, KeyError, TypeError):
        return None


def compiler_environment(env):
    """Inputs shared by split producers; omit credentials and execution-only knobs."""
    flags = {'RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS', 'RUSTDOCFLAGS', 'CARGO_ENCODED_RUSTDOCFLAGS',
             'RUSTC', 'RUSTDOC', 'RUSTC_WRAPPER', 'RUSTC_WORKSPACE_WRAPPER', 'CARGO_INCREMENTAL',
             'CC', 'CXX', 'AR', 'CFLAGS', 'CXXFLAGS', 'CPPFLAGS', 'LDFLAGS', 'LIBRARY_PATH', 'CPATH'}
    prefixes = ('CARGO_PROFILE_', 'CARGO_TARGET_', 'CARGO_BUILD_', 'CC_', 'CXX_', 'AR_', 'PKG_CONFIG', 'OASIS7_WASM')
    return {key: value for key, value in sorted(env.items())
            if (key in flags or key.startswith(prefixes)) and key != 'CARGO_BUILD_JOBS'}


def build_cache_dependencies(scope):
    """Compile the producer's exact variants without copying/running a bundle."""
    env = build_environment(scope)
    for name, args, _ in build_variants(scope):
        command = ['cargo', *args, '--locked']
        print('cache_build_variant=' + name + ' command=' + ' '.join(command), flush=True)
        subprocess.run(command, env=env, cwd=ROOT, check=True)


def validate_profile(logical, binary, scope=None):
    if scope in STORAGE_COMPONENTS:
        scope = 'storage'
    if logical == 'endpoint':
        profile = binary['profile']
        if (binary['target'] != 'oasis7_durability_endpoint' or binary['test']
                or profile['opt_level'] != '3' or profile['debug_assertions']
                or Path(binary['original_executable']).parent.name != 'release'):
            raise ValueError('expected optimized release endpoint artifact')
    elif scope in ('formal', 'formal-debug', 'storage'):
        profile = binary.get('profile', {})
        expected_opt = '2' if scope == 'storage' else '0'
        if (profile.get('opt_level') != expected_opt or profile.get('debug_assertions') is not True
                or profile.get('overflow_checks') is not True):
            policy = 'optimized storage' if scope == 'storage' else 'unoptimized ' + scope
            raise ValueError('expected ' + policy + ' artifact with assertions and overflow checks')
    if logical in ('snapshot-tests', 'viewer-snapshot-tests'):
        leaked = {'test_tier_required', 'test_tier_full'}.intersection(binary.get('features') or ())
        if leaked:
            raise ValueError(f'{logical} must keep default-only features without {sorted(leaked)}')




class UnitTimingSample:
    """Bounded stable Cargo HTML evidence, separate from lightweight JSONL.

    This is diagnostic data, not a stable Cargo API. A missing or ambiguous
    report is explicitly unknown; it cannot authorize a build or cache write.
    """
    LIMIT = 2 * 1024 * 1024
    MAX_HTML = 8 * 1024 * 1024
    MAX_ROWS = 10000

    def __init__(self, root, directory):
        self.report = root / 'target/cargo-timings/cargo-timing.html'
        self.stream = (directory / 'timings.jsonl').open('x', encoding='utf-8')
        self.bytes = 0
        self.before = None
        self.failed = False
        self.samples = 0
        self.missing = 0

    def identity(self):
        try:
            if self.report.is_symlink():
                return None
            info = self.report.stat()
            if not stat.S_ISREG(info.st_mode):
                return None
            return info.st_dev, info.st_ino, info.st_mtime_ns, info.st_size
        except OSError:
            return None

    @classmethod
    def parse(cls, raw):
        # Decode only the JSON literal; never execute embedded JavaScript.
        if len(raw) > cls.MAX_HTML:
            raise ValueError('Cargo timing report exceeds limit')
        text = raw.decode('utf-8')
        markers = list(re.finditer(r'(?m)^\s*const UNIT_DATA\s*=\s*', text))
        if len(markers) != 1:
            raise ValueError('unknown Cargo timing HTML format')
        rows, consumed = json.JSONDecoder().raw_decode(text[markers[0].end():])
        if (not text[markers[0].end() + consumed:].lstrip().startswith(';')
                or not isinstance(rows, list) or len(rows) > cls.MAX_ROWS):
            raise ValueError('invalid Cargo timing data')
        result, ids = [], set()
        for row in rows:
            if not isinstance(row, dict):
                raise ValueError('invalid timing unit')
            index = row['i']
            if type(index) is not int or index < 0 or index in ids:
                raise ValueError('invalid timing unit index')
            ids.add(index)
            out = {'i': index}
            for key in ('name', 'version', 'mode', 'target'):
                value = row[key]
                if not isinstance(value, str) or len(value) > 256:
                    raise ValueError('invalid timing label')
                out[key] = value
            for key in ('start', 'duration'):
                value = row[key]
                if type(value) not in (int, float) or not 0 <= value <= 86400:
                    raise ValueError('invalid timing seconds')
                out[key + '_ms'] = round(value * 1000)
            # Cargo releases have used both names for these graph edges.
            for key in ('unlocked_units', 'unlocked_rmeta_units',
                        'unblocked_units', 'unblocked_rmeta_units'):
                if key in row:
                    values = row[key]
                    if (not isinstance(values, list) or len(values) > cls.MAX_ROWS
                            or any(type(v) is not int or v < 0 for v in values)):
                        raise ValueError('invalid timing graph edge')
                    out[key] = values
            if 'features' in row:
                values = row['features']
                if (not isinstance(values, list) or any(not isinstance(v, str) or len(v) > 256
                                                       for v in values)):
                    raise ValueError('invalid timing feature list')
                out['features'] = sorted(values)
            result.append(out)
        for row in result:
            for key in ('unlocked_units', 'unlocked_rmeta_units',
                        'unblocked_units', 'unblocked_rmeta_units'):
                if key in row and not set(row[key]) <= ids:
                    raise ValueError('unknown timing graph edge')
        return result

    def write(self, row):
        if self.failed:
            return
        try:
            encoded = json.dumps(row, sort_keys=True, ensure_ascii=True, separators=(',', ':')) + '\n'
            size = len(encoded.encode())
            if self.bytes + size > self.LIMIT - 1024:
                self.failed = True
                return
            self.stream.write(encoded)
            self.bytes += size
        except (OSError, ValueError, TypeError):
            self.failed = True

    def begin(self):
        self.before = self.identity()

    def end(self, invocation, exit_code):
        try:
            after = self.identity()
            if exit_code != 0 or after is None or after == self.before:
                raise ValueError('no new successful invocation timing report')
            with self.report.open('rb') as stream:
                raw = stream.read(self.MAX_HTML + 1)
            if self.identity() != after:
                raise ValueError('timing report changed during read')
            rows = self.parse(raw)
            self.write({'event': 'timing_sample', 'invocation': invocation,
                        'source': 'cargo-stable-html-unit-data', 'units': rows})
            if self.failed:
                self.missing += 1
            else:
                self.samples += 1
                print('unit_timing_sample=' + json.dumps(
                    {'invocation': invocation, 'timed_units': len(rows)}), flush=True)
        except (OSError, ValueError, TypeError, KeyError, RecursionError):
            self.missing += 1
            self.write({'event': 'timing_unknown', 'invocation': invocation})

    def close(self):
        try:
            self.stream.write(json.dumps({'event': 'timing_summary', 'samples': self.samples,
                                          'missing': self.missing, 'truncated': self.failed}) + '\n')
        finally:
            self.stream.close()


class UnitProfile:
    """Best-effort bounded observations; not a build or cache authority."""
    LIMIT = 10 * 1024 * 1024
    MAX_EVENTS = 20000

    @classmethod
    def open(cls, root, directory, plan, partition, *, timings=False):
        try:
            return cls(root, directory, plan, partition, timings=timings)
        except (OSError, ValueError, TypeError) as error:
            print(f'::warning::Unit profile unavailable: {type(error).__name__}', flush=True)
            return None

    def __init__(self, root, directory, plan, partition, *, timings=False):
        self.root = root.resolve()
        temp = Path(os.environ['RUNNER_TEMP']).resolve(strict=True) if os.environ.get('RUNNER_TEMP') else None
        path = Path(directory).absolute()
        if (temp is None or path.resolve() != path or path == temp
                or not path.is_relative_to(temp) or path.is_relative_to(self.root)):
            raise ValueError('unit profile must be within RUNNER_TEMP and outside checkout')
        path.mkdir(exist_ok=False)
        self.stream = (path / 'units.jsonl').open('x', encoding='utf-8')
        self.timing = None
        if timings:
            try:
                self.timing = UnitTimingSample(self.root, path)
                self.LIMIT -= UnitTimingSample.LIMIT
            except OSError:
                print('::warning::Unit timing sample unavailable', flush=True)
        self.bytes = self.events = self.dropped = self.index = 0
        self.current = None
        self.failed = False
        self.package_labels = {}
        self.host_triples = {}
        self.host_triple = self.explicit_target = None
        header = {'event': 'run', 'schema_version': 1, 'partition': partition,
                   **{k: (plan or {}).get(k) for k in ('source_sha', 'tested_sha', 'policy_sha')},
                   'run': os.environ.get('GITHUB_RUN_ID'), 'attempt': os.environ.get('GITHUB_RUN_ATTEMPT'),
                   'job': os.environ.get('GITHUB_JOB'), 'image': os.environ.get('ORDINARY_BUILD_IMAGE'),
                   'toolchain': os.environ.get('RUST_TOOLCHAIN')}
        self.emit(header)
        if self.timing is not None:
            self.timing.write(dict(header, event='timing_run'))

    def emit(self, row):
        try:
            line = json.dumps(row, sort_keys=True, ensure_ascii=True, separators=(',', ':')) + '\n'
            size = len(line.encode())
            if self.failed or self.events >= self.MAX_EVENTS or self.bytes + size > self.LIMIT - 4096:
                self.dropped += 1
                return
            self.stream.write(line)
            self.events += 1
            self.bytes += size
        except (OSError, TypeError, ValueError):
            self.failed = True
            self.dropped += 1

    def compiler_host(self, env):
        """Query the standard rustc, never an unverified compiler override."""
        if env is None:
            return None
        try:
            compiler = shutil.which('rustc', path=env.get('PATH'))
            if not compiler or any(env.get(key) not in (None, '', compiler)
                                   for key in ('RUSTC', 'CARGO_BUILD_RUSTC')):
                return None
            if any(env.get(key) for key in ('RUSTC_WRAPPER', 'RUSTC_WORKSPACE_WRAPPER',
                                           'CARGO_BUILD_RUSTC_WRAPPER', 'CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER')):
                return None
            key = (compiler, env.get('PATH'), env.get('RUSTUP_TOOLCHAIN'), env.get('RUSTUP_HOME'))
            if key not in self.host_triples:
                result = subprocess.run([compiler, '-vV'], cwd=self.root, env=env,
                                        capture_output=True, text=True, timeout=3, check=True)
                hosts = re.findall(r'^host: ([a-z0-9_]+(?:-[a-z0-9_]+){2,4})$', result.stdout, re.M)
                self.host_triples[key] = hosts[0] if len(hosts) == 1 else None
            return self.host_triples[key]
        except (OSError, ValueError, TypeError, subprocess.SubprocessError):
            return None

    def artifact_target_identity(self, filenames, kinds):
        """Infer physical compilation layout, not a full rustc Unit or dependency role."""
        host_kind = bool(set(kinds) & {'proc-macro', 'custom-build'})
        unknown = ('host' if host_kind else 'unknown', None, 'partial')
        if not self.host_triple or not filenames:
            return unknown
        layouts = set()
        try:
            target = self.root / 'target'
            if target.resolve(strict=True) != target:
                return unknown
            for filename in filenames:
                file = Path(filename)
                if not file.is_absolute() or file.resolve(strict=True) != file or not file.is_file():
                    return unknown
                parts = file.relative_to(target).parts
                if len(parts) >= 2 and parts[0] in ('debug', 'release'):
                    layouts.add(('host', self.host_triple))
                elif (len(parts) >= 3 and parts[0] == self.explicit_target
                      and self.explicit_target in (self.host_triple, 'wasm32-unknown-unknown')
                      and parts[1] in ('debug', 'release') and not host_kind):
                    layouts.add(('target', self.explicit_target))
                else:
                    return unknown
            if len(layouts) == 1:
                kind, triple = layouts.pop()
                return kind, triple, 'path_inferred'
        except (OSError, ValueError, TypeError):
            pass
        return unknown

    def begin(self, variant, command, *, warmup=False, env=None):
        self.host_triple = self.compiler_host(env)
        explicit = [command[i + 1] for i, token in enumerate(command[:-1]) if token == '--target']
        explicit += [token.partition('=')[2] for token in command if token.startswith('--target=')]
        if not explicit and env is not None and env.get('CARGO_BUILD_TARGET'):
            explicit = [env['CARGO_BUILD_TARGET']]
        self.explicit_target = explicit[0] if len(explicit) == 1 else None
        self.index += 1
        self.current = (self.index, time.monotonic())
        if self.timing is not None:
            self.timing.begin()
        self.emit({'event': 'invocation', 'id': self.index, 'variant': variant, 'warmup': warmup,
                   'command_sha256': hashlib.sha256(json.dumps(
                       [arg for arg in command if arg != '--timings']).encode()).hexdigest(),
                   'explicit_target': self.explicit_target if self.explicit_target in
                                      (self.host_triple, 'wasm32-unknown-unknown') else None,
                   'default_features': '--no-default-features' not in command})

    def package_label(self, package_id, manifest):
        """Cargo path IDs can omit the name: path+file:///...#0.1.0."""
        if package_id in self.package_labels:
            return self.package_labels[package_id]
        match = re.search(r'#([A-Za-z0-9_-]+@[A-Za-z0-9.+-]+)$', package_id)
        label = match[1] if match else None
        if label is None and package_id.startswith('path+file:'):
            version = package_id.rsplit('#', 1)[-1]
            try:
                # Only read a contained manifest; never infer from target
                # name or directory basename (which can differ from package).
                path = manifest.resolve(strict=True)
                if path == manifest and path.is_relative_to(self.root) and path.name == 'Cargo.toml':
                    package = tomllib.loads(path.read_text(encoding='utf-8'))['package']
                    name = package['name']
                    if (isinstance(name, str) and re.fullmatch(r'[A-Za-z0-9_-]+', name)
                            and re.fullmatch(r'\d+\.\d+\.\d+(?:[-+][A-Za-z0-9.+-]+)?', version)
                            and (package.get('version') == version
                                 or package.get('version') == {'workspace': True})):
                        label = name + '@' + version
            except (OSError, ValueError, KeyError, TypeError):
                pass
        if len(self.package_labels) < self.MAX_EVENTS:
            self.package_labels[package_id] = label
        return label

    def observe(self, artifact):
        if self.current is None or artifact.get('reason') != 'compiler-artifact':
            return
        try:
            target, profile = artifact['target'], artifact['profile']
            manifest = Path(artifact['manifest_path'])
            local = manifest.is_relative_to(self.root)
            package_id = str(artifact['package_id'])
            # No raw third-party URLs or absolute Cargo package paths.
            package = (manifest.relative_to(self.root).as_posix() if local else
                       hashlib.sha256(package_id.encode()).hexdigest())
            label = self.package_label(package_id, manifest)
            kinds = sorted(target['kind'])
            hashes, inodes = set(), set()
            size = 0
            for filename in artifact['filenames']:
                file = Path(filename)
                fingerprint = re.search(r'-([0-9a-f]{16})(?:\.|$)', file.name)
                if fingerprint:
                    hashes.add(fingerprint[1])
                if not file.is_relative_to(self.root / 'target') or file.is_symlink():
                    continue
                try:
                    info = file.stat()
                except OSError:
                    continue
                inode = (info.st_dev, info.st_ino)
                if stat.S_ISREG(info.st_mode) and inode not in inodes:
                    inodes.add(inode)
                    size += info.st_size
            compile_kind, target_triple, confidence = self.artifact_target_identity(artifact['filenames'], kinds)
            self.emit({'event': 'unit', 'invocation': self.current[0], 'package': package,
                       'package_label': label, 'local': local,
                       'target': target['name'], 'kind': kinds, 'crate_types': sorted(target.get('crate_types', [])),
                       'features': sorted(artifact['features']),
                       'profile': {key: profile.get(key) for key in
                                   ('test', 'opt_level', 'debuginfo', 'debug_assertions', 'overflow_checks')},
                       'fresh': artifact['fresh'] is True,
                       'compile_kind': compile_kind, 'target_triple': target_triple,
                       'fingerprint': next(iter(hashes)) if len(hashes) == 1 else None,
                       'artifact_bytes': size if inodes else None, 'duration_ms': None,
                       'timing_source': 'unknown', 'identity_confidence': confidence})
        except (OSError, ValueError, TypeError, KeyError, AttributeError):
            self.dropped += 1

    def end(self, code):
        if self.current is not None:
            if self.timing is not None:
                self.timing.end(self.current[0], code)
            self.emit({'event': 'invocation_end', 'id': self.current[0], 'exit_code': code,
                       'elapsed_ms': round((time.monotonic() - self.current[1]) * 1000)})
            self.current = None

    def close(self, success):
        try:
            self.end(None)
            self.stream.write(json.dumps({'event': 'summary', 'schema_version': 1,
                'build_success': success, 'complete': not self.failed and self.dropped == 0,
                'events': self.events, 'dropped': self.dropped,
                'duration_coverage': 'separate_sample' if self.timing is not None else 'not_measured'}, sort_keys=True) + '\n')
        except (OSError, ValueError, TypeError):
            print('::warning::Unit profile incomplete', flush=True)
        finally:
            try:
                if self.timing is not None:
                    self.timing.close()
            except OSError:
                print('::warning::Unit timing close failed', flush=True)
            try:
                self.stream.close()
            except OSError:
                print('::warning::Unit profile close failed', flush=True)


def committed_runtime_monitor(policy_sha, root):
    """Read the fixed monitor blob from the validated PR policy, never from the checkout."""
    if not isinstance(policy_sha, str) or re.fullmatch(r'[0-9a-f]{40}', policy_sha) is None:
        return None

    def git(*args):
        return subprocess.check_output(['git', '--no-replace-objects', *args], cwd=root,
                                       timeout=2, stderr=subprocess.DEVNULL)

    try:
        path = b'scripts/package-ecs-resource-monitor.py'
        entry = git('ls-tree', '-z', policy_sha + '^{tree}', '--', path.decode('ascii'))
        match = re.fullmatch(rb'100(?:644|755) blob ([a-f0-9]{40})\t' + re.escape(path) + rb'\x00', entry)
        if match is None:
            return None
        object_sha = match[1]
        size = int(git('cat-file', '-s', object_sha.decode('ascii')))
        if size <= 0 or size > 64 * 1024:
            return None
        body = git('cat-file', 'blob', object_sha.decode('ascii'))
        prefix = f'blob {size}\x00'.encode('ascii')
        if (len(body) != size or hashlib.sha1(prefix + body).hexdigest().encode('ascii') != object_sha
                or b'--aggregate-process-tree' not in body or b'\x00' in body):
            return None
        return body.decode('utf-8')
    except (OSError, ValueError, subprocess.SubprocessError):
        return None


class BuildObservation:
    """Optional diagnostics; never take over Cargo output or its exit result."""

    def __init__(self, variant, directory=None, timing_directory=None, *, runtime_policy_sha=None):
        self.variant = variant
        self.runtime_policy_sha = runtime_policy_sha
        self.policy_monitor = None
        self.directory = directory if runtime_policy_sha else directory / variant if directory else None
        self.timing_directory = None if runtime_policy_sha is not None else timing_directory
        self.process = self.observer = None
        self.before = {}
        self.started = time.monotonic()
        self.report = dict(variant=variant, status='running', cargo_exit_code=None, timings=[],
                           started_at=datetime.now(timezone.utc).isoformat(),
                           completed_units=0, latest_completed_unit=None)
        self.last_unit_write = self.started

    def warn(self, error):
        print(f'::warning::Build diagnostics for {self.variant}: {type(error).__name__}', flush=True)

    def timing_files(self):
        if self.timing_directory is None:
            return {}
        return {path: (path.stat().st_mtime_ns, path.stat().st_size)
                for path in self.timing_directory.glob('cargo-timing*.html')
                if path.is_file() and not path.is_symlink()}

    def write(self):
        if self.directory is not None:
            try:
                self.report['elapsed_seconds'] = round(time.monotonic() - self.started, 3)
                self.report['observed_at'] = datetime.now(timezone.utc).isoformat()
                temporary = self.directory / 'build.json.tmp'
                temporary.write_text(json.dumps(self.report, indent=2) + '\n')
                temporary.replace(self.directory / 'build.json')
            except OSError as error:
                self.warn(error)

    def __enter__(self):
        if self.directory is not None and self.runtime_policy_sha is not None:
            self.policy_monitor = committed_runtime_monitor(self.runtime_policy_sha, ROOT)
            if self.policy_monitor is None:
                print(f'::warning::Pinned Runtime monitor unavailable for {self.variant}', flush=True)
                self.directory = None
        if self.directory is not None:
            try:
                self.directory.mkdir(parents=True, exist_ok=False)
                self.before = self.timing_files()
            except OSError as error:
                self.warn(error)
                self.directory = None
            else:
                self.write()
                print('native_build_start=' + json.dumps(self.report), flush=True)
        return self

    def observe_unit(self, artifact):
        if self.directory is None or artifact.get('reason') != 'compiler-artifact':
            return
        self.report['completed_units'] += 1
        if self.runtime_policy_sha is None:
            target = artifact.get('target', {})
            self.report['latest_completed_unit'] = dict(
                observed_at=datetime.now(timezone.utc).isoformat(),
                target_name=str(target.get('name', ''))[:256],
                target_kind=[str(kind)[:64] for kind in target.get('kind', [])[:8]],
                fresh=artifact.get('fresh') is True)
        now = time.monotonic()
        if now - self.last_unit_write >= 20:
            self.write()
            self.last_unit_write = now

    def attach(self, process):
        self.process = process
        if self.directory is not None:
            try:
                if self.runtime_policy_sha is not None:
                    # Exec the verified policy bytes without an intervening mutable file.
                    command = [sys.executable, '-I', '-c', self.policy_monitor, '--aggregate-process-tree']
                else:
                    command = [sys.executable, str(Path(__file__).with_name('package-ecs-resource-monitor.py'))]
                command += ['--out', str(self.directory / 'resources.json'), '--pid', str(process.pid),
                            '--disk-path', str(ROOT), '--label', self.variant, '--heartbeat-seconds', '20']
                self.observer = subprocess.Popen(command, cwd=ROOT)
            except (OSError, ValueError) as error:
                self.warn(error)

    def __exit__(self, kind, value, traceback):
        if self.observer is not None:
            try:
                if self.observer.poll() is None:
                    self.observer.terminate()
                try:
                    self.observer.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    self.observer.kill()  # Only our observer, never the build.
                    self.observer.wait(timeout=3)
                if self.observer.returncode:
                    print(f'::warning::Build resource observer exited {self.observer.returncode}', flush=True)
            except (OSError, subprocess.SubprocessError) as error:
                self.warn(error)
        if self.directory is not None:
            try:
                for path, identity in self.timing_files().items():
                    if self.before.get(path) != identity:
                        shutil.copy2(path, self.directory / path.name)
                        self.report['timings'].append(path.name)
            except OSError as error:
                self.warn(error)
            self.report['cargo_exit_code'] = self.process.returncode if self.process else None
            self.report['status'] = 'success' if kind is None and self.report['cargo_exit_code'] == 0 else 'failure'
            if kind is not None:
                self.report['error_type'] = kind.__name__
            self.write()
            print('native_build_end=' + json.dumps(self.report), flush=True)
        return False


def strip_staged_elf_unneeded(path):
    """Drop non-alloc symbol/string/DWARF sections from staged Linux ELF copies while keeping target/ intact."""
    if sys.platform != 'linux':
        return
    with path.open('rb') as stream:
        if stream.read(4) != b'\x7fELF':
            return
    strip_bin = shutil.which('strip')
    if strip_bin is None:
        return
    subprocess.run([strip_bin, '--strip-unneeded', str(path)], check=True)


def _finalize_ordinary_wasm_fixtures(bundle, manifest, plan, *, scope, defer_host_docker_wasm_fixtures, cache_state=None):
    provider_required = scope in ('ordinary', 'all') and preview_provider_required(dict(manifest, selection={'suite': 'ordinary'}))
    builtin_required = BuiltinTestArtifact.required(manifest)
    if defer_host_docker_wasm_fixtures:
        if scope != 'ordinary' or not isinstance(plan, dict) or 'ordinary_execution_contract' not in plan:
            raise ValueError('--defer-host-docker-wasm-fixtures requires ordinary scope with ordinary_execution_contract')
        contract = resolve_ordinary_execution_contract(plan)
        declared_deferred = contract.get('deferred_host_docker_wasm_fixtures') or []
        needed_deferred = []
        if provider_required:
            needed_deferred.append('provider_preview_wasm')
        if builtin_required:
            needed_deferred.append('builtin_test_modules')
        if not set(needed_deferred) <= set(declared_deferred):
            raise ValueError('deferred_host_docker_wasm_fixtures does not cover required host-Docker WASM fixtures')
        if declared_deferred:
            before = ProviderArtifact.identity(ROOT)
            if any(before[key] != manifest[key] for key in ('tested_sha', 'source_sha')):
                raise ValueError('deferred fixture checker source differs from native identity')
            checkers = {}
            if provider_required:
                checkers['provider_preview_wasm'] = ProviderArtifact.build_checker_record(ROOT, bundle, ProviderArtifact.DIRECTORY)
            if builtin_required:
                checkers['builtin_test_modules'] = ProviderArtifact.build_checker_record(ROOT, bundle, BuiltinTestArtifact.DIRECTORY)
            if ProviderArtifact.identity(ROOT) != before:
                raise ValueError('checkout source changed during deferred fixture checker build')
            manifest['deferred_host_docker_wasm_fixtures'] = {
                'schema_version': 1,
                'tested_sha': before['tested_sha'],
                'source_sha': before['source_sha'],
                'checkout_tree_sha256': before['checkout_tree_sha256'],
                'fixtures': sorted(needed_deferred),
                'declared_fixtures': sorted(declared_deferred),
                'checkers': checkers,
            }
    else:
        if os.environ.get('OASIS7_FORBID_ORDINARY_DOCKER_WASM') == '1' and (provider_required or builtin_required):
            raise ValueError('candidate ordinary image forbids canonical Docker WASM builds')
        if cache_state is not None and not cache_state.get('error'):
            material_manifests = ([ProviderArtifact.MANIFEST] if provider_required else [])
            if builtin_required:
                material_manifests += [f'crates/oasis7_builtin_wasm_modules/{crate}/Cargo.toml'
                                       for crate in BuiltinTestArtifact.MODULES.values()]
            try:
                cache_register_canonical_targets(cache_state, material_manifests)
            except (OSError, ValueError) as error:
                cache_state['error'] = str(error)
        if provider_required:
            manifest['preview_provider'] = provider_artifact.build(ROOT, bundle, manifest)
        if builtin_required:
            manifest['builtin_test_resources'] = BuiltinTestArtifact.build(ROOT, bundle, manifest)


def build(bundle, scope='all', cache_state_path=None, plan=None, diagnostics_dir=None, ordinary_partition=None,
          *, defer_host_docker_wasm_fixtures=False, unit_profile=None, candidate_shard=None):
    validate_plan_identity(plan)
    if candidate_shard is not None:
        if candidate_shard not in ORDINARY_CANDIDATE_SHARDS:
            raise ValueError(f'unknown ordinary candidate shard: {candidate_shard!r}')
        if (scope != 'ordinary' or ordinary_partition is not None
                or defer_host_docker_wasm_fixtures or ordinary_fast_targets(plan) is not None):
            raise ValueError('ordinary candidate shard requires non-fast ordinary build without inline partition')
        if os.environ.get('GITHUB_JOB') == 'oasis7-test-build-trusted':
            raise ValueError('trusted cache writer cannot build a partial candidate shard')
    image = storage_build_image() if scope in STORAGE_COMPONENTS else None
    if ordinary_partition is not None:
        if scope != 'ordinary':
            raise ValueError('ordinary partition requires ordinary build scope')
        ordinary_partition_targets(plan, ordinary_partition)
    if scope != 'ordinary' and FORMAL_AUTHORITY is not None:
        formal_shards(plan)
    bundle.mkdir(parents=True, exist_ok=False)
    (bundle / 'bin').mkdir()
    (bundle / 'lib').mkdir()
    env = build_environment(scope)
    timing_directory = None
    if diagnostics_dir is not None:
        diagnostics_dir = Path(diagnostics_dir).resolve()
        try:
            diagnostics_dir.mkdir(parents=True, exist_ok=False)
        except OSError as error:
            print(f'::warning::Build diagnostics unavailable: {type(error).__name__}', flush=True)
            diagnostics_dir = None
        if diagnostics_dir is not None:
            try:
                metadata = json.loads(output(['cargo', 'metadata', '--locked', '--no-deps', '--format-version=1']))
                timing_directory = Path(metadata['target_directory']) / 'cargo-timings'
            except (OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
                print(f'::warning::Cargo timing directory unavailable: {type(error).__name__}', flush=True)
    cache_state = None
    if cache_state_path:
        selection = 'libraries' if scope == 'ordinary' else 'all'
        try:
            cache_state = cache_begin(ROOT, selection=selection)
        except (OSError, ValueError) as error:
            cache_state = dict(schema_version=CACHE_SCHEMA, checkout=str(ROOT),
                               target=str((ROOT / 'target').resolve()), selection=selection,
                               complete=False, error=str(error))
    binaries, timings = {}, []
    variants = (build_variants(scope, plan, ordinary_partition=ordinary_partition) if ordinary_partition is not None
                else build_variants(scope, plan) if plan is not None else build_variants(scope))
    viewer_batched = False
    if scope == 'ordinary':
        isolated = load_ordinary_artifact_isolated_packages()
        variants = list(isolate_ordinary_builds(variants, isolated))
        previous_variant_count = len(variants)
        if production_binary_contract(plan) is None:
            variants = batch_ordinary_viewer_build(variants)
        viewer_batched = len(variants) < previous_variant_count
    target_specs = {}
    if scope in ('ordinary', 'all'):
        for prefix, targets in (('required-fast-', ordinary_fast_targets(plan)),
                                ('required-full-fast-', ordinary_full_fast_targets(plan)),
                                ('required-risk-', ordinary_risk_supplements(plan))):
            target_specs.update({prefix + str(index): target for index, target in enumerate(targets or [])})
    full_fast_batches = {}
    if scope == 'ordinary':
        variants, full_fast_batches = batch_full_fast(variants, target_specs)
    if candidate_shard is not None:
        variants = split_ordinary_candidate_variants(variants, candidate_shard)
        if not variants:
            raise ValueError(f'ordinary candidate shard {candidate_shard!r} selected no build variants')
    # Keep each snapshot variant in its own Cargo invocation so dev-dependencies
    # (such as oasis7_viewer_runtime -> oasis7/test_tier_required) cannot unify
    # test_tier_required into the default-only oasis7 snapshot harness.
    worker_scheduled = False
    runtime_observed = False
    for variant, args, features in variants:
        if variant == 'viewer-snapshot-tests' and features:
            support_declared_features(args[args.index('-p') + 1], features, [])
        logical_variant = 'required' if variant.startswith(_ISOLATED_ORDINARY_BUILD_PREFIX) else variant
        members = {variant: target_specs[variant]} if variant in target_specs else {}
        if variant in full_fast_batches:
            members = full_fast_batches[variant]
        elif (members and scope == 'ordinary' and plan is not None
                and plan.get('fast_execution_version') == 1):
            key = target_build_key(target_specs[variant])
            members = {name: target for name, target in target_specs.items()
                       if name.startswith('required-fast-') and target_build_key(target) == key}
        controlled = ((variant == 'viewer' and production_binary_contract(plan) is not None)
                      or (variant == 'default-production-viewer'
                          and default_production_binary_contract(plan) is not None))
        variant_env = production_build_environment(env) if controlled else env
        limit_runtime_jobs = limit_ordinary_runtime_libtest_jobs(
            scope, args, features, env, variant=variant)
        build_cfgs, produced_ids = {}, {}
        started = time.monotonic()
        local_units = local_fresh = dependency_units = dependency_fresh = 0
        command = ['cargo', *args, '--locked', '--message-format=json-render-diagnostics']
        if diagnostics_dir is not None or (unit_profile is not None and unit_profile.timing is not None):
            command.append('--timings')
        print('+ ' + ' '.join(command), flush=True)
        with ExitStack() as resources:
            base_variant_env = variant_env
            if limit_runtime_jobs:
                variant_env, policy = ordinary_runtime_compiler_environment(variant_env, resources, args=args)
                if policy in ('serial_trusted_cache_writer', 'serial_candidate_runtime_libtest',
                              'bounded_candidate_workspace_libtest'):
                    prewarm_layout = _ordinary_workspace_prewarm_layout()
                    prewarm_args = ordinary_non_libtest_prewarm_args(args, layout=prewarm_layout)
                    if prewarm_args is not None:
                        run_trusted_prewarm(variant, prewarm_args, base_variant_env, max_jobs=4)
                    target_prewarm_args = ordinary_non_runtime_target_libtest_prewarm_args(
                        args, layout=prewarm_layout)
                    if target_prewarm_args is not None:
                        rt_pkg = _DEFAULT_SCOPE_CONFIG.get('ordinary_runtime_observer_package')
                        target_jobs = 3 if (isinstance(rt_pkg, str) and rt_pkg in _variant_packages(args)) else 4
                        run_trusted_prewarm(variant, target_prewarm_args, base_variant_env, max_jobs=target_jobs)
            else:
                policy = 'cargo_default'
            if scope == 'ordinary':
                memory_result = resources.enter_context(ordinary_memory_log(variant, variant_env, policy))
            if unit_profile is not None:
                unit_profile.begin(variant, command, env=variant_env)
            runtime_directory = None
            runtime_policy = (ordinary_runtime_observation_policy(scope, args, features, env, plan, variant)
                              if not runtime_observed and diagnostics_dir is None else None)
            if runtime_policy is not None:
                runtime_observed = True
                # Registered before the observer so it is reaped before disposal.
                runtime_directory = optional_runtime_observation_dir(resources)
            # Scoped resource reporting does not opt Cargo into timings or metadata.
            observation = resources.enter_context(BuildObservation(
                variant, diagnostics_dir or runtime_directory,
                None if runtime_directory is not None else timing_directory,
                runtime_policy_sha=runtime_policy if runtime_directory is not None else None))
            process = resources.enter_context(
                subprocess.Popen(command, stdout=subprocess.PIPE, text=True, env=variant_env, cwd=ROOT))
            observation.attach(process)
            for line in process.stdout:
                try:
                    artifact = json.loads(line)
                except ValueError:
                    continue
                observation.observe_unit(artifact)
                if unit_profile is not None:
                    unit_profile.observe(artifact)
                if controlled and artifact.get('reason') == 'build-script-executed':
                    if not isinstance(artifact.get('package_id'), str):
                        raise ValueError('invalid production build cfg package identity')
                    build_cfgs.setdefault(artifact['package_id'], []).append(artifact.get('cfgs'))
                if artifact.get('reason') == 'compiler-message':
                    print(artifact['message'].get('rendered', ''), end='', flush=True)
                if cache_state is not None and not cache_state.get('error'):
                    try:
                        cache_record(cache_state, artifact, ordinary_baseline=(scope == 'ordinary' and variant in
                            ('viewer', 'required', 'snapshot-tests', 'viewer-snapshot-tests')))
                    except (OSError, ValueError, KeyError, TypeError) as error:
                        cache_state['error'] = str(error)
                if artifact.get('reason') == 'compiler-artifact':
                    # Count unit observations in this invocation, not unique
                    # crates: features, targets and profiles can produce more.
                    if Path(artifact['manifest_path']).is_relative_to(ROOT):
                        local_units += 1
                        local_fresh += bool(artifact['fresh'])
                    else:
                        dependency_units += 1
                        dependency_fresh += bool(artifact['fresh'])
                executable = artifact.get('executable')
                if artifact.get('reason') != 'compiler-artifact' or not executable:
                    continue
                target = artifact['target']
                test = artifact['profile']['test']
                name = target['name']
                manifest = Path(artifact['manifest_path'])
                package = tomllib.loads(manifest.read_text())['package']['name']
                artifact_variant = logical_variant
                if variant in full_fast_batches and not test:
                    # Never silently collapse a per-ordinal side executable.
                    raise ValueError('unexpected non-test executable in full-fast batch')
                if members and test:
                    matching = [name for name, spec in members.items()
                                if (spec['package'], [spec['target_kind']], spec['target_name']) ==
                                   (package, target['kind'], target['name'])]
                    if len(matching) != 1:
                        raise ValueError('unexpected test target in Cargo build: ' + variant)
                    artifact_variant = matching[0]
                logical = artifact_logical_name(artifact_variant, package, target, test, plan=plan,
                                                viewer_batched=viewer_batched)
                if logical in binaries:
                    raise ValueError(f'duplicate executable: {logical}')
                if controlled:
                    produced_ids[logical] = artifact.get('package_id')
                source = Path(executable)
                destination = bundle / 'bin' / logical
                shutil.copy2(source, destination)
                if scope == 'ordinary':
                    strip_staged_elf_unneeded(destination)
                # Cargo uses the package directory as test cwd, and exposes its binaries.
                binaries[logical] = dict(path=str(destination.relative_to(bundle)), sha256=digest(destination),
                    profile=artifact['profile'], features=artifact['features'], requested_features=features,
                    default_features='--no-default-features' not in args,
                    test=test, package=package, target=name, target_kind=target['kind'],
                    original_executable=str(source), cwd=str(manifest.parent.relative_to(ROOT)),
                    ordinary=(logical_variant == 'required' or artifact_variant in target_specs) and test, variant=artifact_variant,
                    bytes=destination.stat().st_size, libraries=[])
                if artifact_variant in target_specs:
                    binaries[logical]['default_features'] = target_specs[artifact_variant]['default_features']
                validate_profile(logical, binaries[logical], scope)
                if sys.platform == 'linux':
                    linked = subprocess.run(['ldd', str(source)], text=True, capture_output=True)
                    for line in linked.stdout.splitlines():
                        fields = line.split()
                        if '=>' in fields and len(fields) > 2 and fields[2].startswith(str(ROOT / 'target') + '/'):
                            library = Path(fields[2])
                            shutil.copy2(library, bundle / 'lib' / library.name)
                            binaries[logical]['libraries'].append('lib/' + library.name)
            exit_code = process.wait()
            if scope == 'ordinary':
                starts = ordinary_runtime_exclusive_starts(variant_env, policy)
                memory_result.update(exit_code=exit_code, exclusive_compiler_starts=starts,
                                     exclusive_compiler_owners=ordinary_runtime_exclusive_owners(
                                         variant_env, policy, starts))
            if unit_profile is not None:
                unit_profile.end(exit_code)
            if exit_code != 0:
                raise RuntimeError(f'build failed: {variant}')
        if controlled:
            for logical, package_id in produced_ids.items():
                if not isinstance(package_id, str) or any(cfgs != [] for cfgs in build_cfgs.get(package_id, ())):
                    raise ValueError('unexpected production build cfg from root build script')
                binaries[logical]['production_context'] = production_context()
        timings.append(dict(variant=variant, elapsed_seconds=round(time.monotonic() - started, 3),
                            local_units=local_units, local_fresh=local_fresh, local_rebuilt=local_units - local_fresh,
                            dependency_units=dependency_units, dependency_fresh=dependency_fresh,
                            dependency_rebuilt=dependency_units - dependency_fresh))
        if len(members) > 1:
            timings[-1]['target_variants'] = list(members)
        print('native_build=' + json.dumps(timings[-1]), flush=True)
        # A dependency's library does not build its executable. Use actual
        # compiled features, including Cargo unification, rather than the plan.
        if (candidate_shard != 'workspace'
                and native_worker_host() and not worker_scheduled and _WASM_WORKER_LOGICAL not in binaries
                and any(runtime_worker_harness(binary) for binary in binaries.values())):
            variants.append(worker_build_variant())
            worker_scheduled = True
    manifest = dict(schema_version=2, scope=scope, tested_sha=output(['git', 'rev-parse', 'HEAD']),
        source_sha=os.environ.get('SOURCE_SHA', output(['git', 'rev-parse', 'HEAD'])),
        producer_run_id=os.environ.get('GITHUB_RUN_ID', 'local'),
        producer_attempt=os.environ.get('GITHUB_RUN_ATTEMPT', '1'),
        rust_toolchain=os.environ.get('RUST_TOOLCHAIN', 'local'),
        rustc_version=output(['rustc', '--version']),
        target_triple=output(['rustc', '-vV']).split('host: ')[1].splitlines()[0],
        runner_image=os.environ.get('ImageOS', sys.platform), checkout=str(ROOT), binaries=binaries,
        config_sha256=digest(CONFIG), build_timings=timings)
    if scope == 'ordinary' and os.environ.get('ORDINARY_BUILD_IMAGE'):
        manifest['image'] = ordinary_build_image()
    if fast_plan(plan) is not None:
        manifest['execution_plan'] = plan
    if ordinary_partition is not None:
        manifest['ordinary_partition'] = ordinary_partition
    if FORMAL_AUTHORITY is not None:
        manifest['formal_authority_sha256'] = formal_authority_digest()
    list_env = dict(env, LD_LIBRARY_PATH=str(bundle / 'lib') + os.pathsep + env.get('LD_LIBRARY_PATH', ''))
    listed = inventory_pairs(
        [(logical, bundle / binary['path']) for logical, binary in binaries.items() if binary['test']],
        env=list_env,
    )
    for logical, (tests, ignored_tests) in listed.items():
        binaries[logical]['tests'] = tests
        binaries[logical]['ignored_tests'] = ignored_tests
        binaries[logical]['test_list_sha256'] = hashlib.sha256(json.dumps(tests).encode()).hexdigest()
    if candidate_shard is not None:
        manifest['scope'] = 'ordinary-candidate-' + candidate_shard
        manifest['ordinary_candidate_shard_version'] = 1
        manifest['compiler_environment'] = compiler_environment(env)
        manifest['suites'] = {}
        manifest['libraries'] = {str(p.relative_to(bundle)): digest(p) for p in (bundle / 'lib').iterdir()}
        manifest['included_binaries'] = sorted(binaries)
        manifest['selection'] = None
    else:
        if scope == 'ordinary':
            annotate_ordinary_companion_executables(binaries)
        config = formal_configuration()
        component = scope in BUILD_COMPONENTS
        manifest['suites'] = resolve_suites(config, binaries) if scope != 'ordinary' and not component else {}
        if component:
            if scope in STORAGE_COMPONENTS:
                manifest['storage_component_version'] = 1
                manifest['image'] = image
            else:
                manifest['formal_component_version'] = 1
            manifest['compiler_environment'] = compiler_environment(env)
        elif scope == 'formal':
            manifest['formal_execution_version'] = 1
        if scope != 'ordinary' and not component:
            resolve_shards(config, manifest['suites'])
        manifest['libraries'] = {str(p.relative_to(bundle)): digest(p) for p in (bundle / 'lib').iterdir()}
        manifest['included_binaries'] = sorted(binaries)
        manifest['selection'] = None
        _finalize_ordinary_wasm_fixtures(
            bundle, manifest, plan, scope=scope,
            defer_host_docker_wasm_fixtures=defer_host_docker_wasm_fixtures, cache_state=cache_state)
        validate_ordinary_selection(manifest)
    (bundle / 'manifest.json').write_text(json.dumps(manifest, indent=2) + '\n')
    if cache_state is not None:
        if scope == 'ordinary' and candidate_shard is None:
            _warm_ordinary_targeted_cache(cache_state, env, variants, plan=plan,
                                          **({'unit_profile': unit_profile} if unit_profile is not None else {}))
        try:
            if not cache_state.get('error'):
                cache_finish(cache_state)
        except (OSError, ValueError) as error:
            cache_state['error'] = str(error)
        try:
            cache_state_path.parent.mkdir(parents=True, exist_ok=True)
            cache_state_path.write_text(json.dumps(cache_state, sort_keys=True) + '\n')
        except OSError as error:
            print('formal_workspace_cache=' + json.dumps(dict(save=False, reason=str(error))), flush=True)


def _warm_ordinary_targeted_cache(cache_state, env, variants, *, plan=None, unit_profile=None):
    """Warm narrow targeted feature units alongside full 28-package builds on trusted main."""
    if (cache_state is None or cache_state.get('error')
            or cache_state.get('selection') != 'libraries'
            or os.environ.get('GITHUB_ACTIONS') != 'true'
            or os.environ.get('GITHUB_REF') != 'refs/heads/main'
            or os.environ.get('GITHUB_JOB') != 'oasis7-test-build-trusted'):
        return
    chain_manifest = ROOT / 'crates/oasis7_chain_runtime/Cargo.toml'
    if not chain_manifest.is_file():
        return
    try:
        parsed = tomllib.loads(chain_manifest.read_text())
    except (OSError, ValueError):
        return
    if 'test_tier_required' not in parsed.get('features', {}):
        return
    runtime_pkg = _PRIMARY_RUNTIME_PACKAGE
    if not runtime_pkg:
        return
    if any(variant == 'required' and args == [
            'test', '-p', runtime_pkg, '--tests',
            '--features', f'{runtime_pkg}/test_tier_required', '--no-run']
           for variant, args, _ in variants):
        return
    lightest_test = ROOT / 'crates/oasis7_chain_runtime/tests/incremental_cognition_history_original.rs'
    selector = (['--test', 'incremental_cognition_history_original']
                if lightest_test.is_file() else ['--tests'])
    command = ['cargo', 'test', '-p', runtime_pkg, *selector,
               '--features', f'{runtime_pkg}/test_tier_required',
               '--no-run', '--locked', '--message-format=json-render-diagnostics']
    if unit_profile is not None and unit_profile.timing is not None:
        command.append('--timings')
    selected = fast_plan(plan)
    replace_expanded_baseline = bool(
        selected is not None
        and selected.get('test_policy_changed', False)
        and not _required_tier_only_policy_plan(selected)
    )
    warm_invocations = [('targeted-cache-warmup', command, '1')]
    rt_pkg = _DEFAULT_SCOPE_CONFIG.get('ordinary_runtime_observer_package')
    if (isinstance(rt_pkg, str) and rt_pkg and rt_pkg != runtime_pkg
            and (ROOT / 'crates' / rt_pkg / 'Cargo.toml').is_file()
            and any(v == 'required' and rt_pkg in _variant_packages(a) and len(_variant_packages(a)) > 1
                    for v, a, _ in variants)):
        try:
            source_variants = (
                [v for v in build_variants('ordinary') if v[0] == 'required']
                if replace_expanded_baseline
                else [v for v in variants if v[0] == 'required']
            )
            for _, shard_args, _ in split_ordinary_candidate_variants(source_variants, 'runtime'):
                rt_prewarm = ordinary_non_libtest_prewarm_args(shard_args)
                if rt_prewarm is not None:
                    rt_cmd = ['cargo', *rt_prewarm, '--locked', '--message-format=json-render-diagnostics']
                    if unit_profile is not None and unit_profile.timing is not None:
                        rt_cmd.append('--timings')
                    warm_invocations.append(('targeted-candidate-runtime-warmup', rt_cmd, '4'))
        except (OSError, ValueError, KeyError, TypeError):
            pass
    prior_baseline = list(cache_state.get('ordinary_baseline_units', ()))
    if replace_expanded_baseline:
        cache_state['ordinary_baseline_units'] = []
    started = time.monotonic()
    local_units = local_fresh = dependency_units = dependency_fresh = 0
    for warm_label, warm_cmd, warm_jobs in warm_invocations:
        if cache_state.get('error'):
            break
        print('+ ' + ' '.join(warm_cmd), flush=True)
        warm_env = {**env, 'CARGO_BUILD_JOBS': warm_jobs}
        if unit_profile is not None:
            unit_profile.begin(warm_label, warm_cmd, warmup=True, env=warm_env)
        try:
            with (ordinary_memory_log(warm_label, warm_env, 'serial_trusted_cache_writer') as memory,
                  subprocess.Popen(warm_cmd, stdout=subprocess.PIPE, text=True, env=warm_env, cwd=ROOT) as process):
                for line in process.stdout:
                    try:
                        artifact = json.loads(line)
                    except ValueError:
                        continue
                    if unit_profile is not None:
                        unit_profile.observe(artifact)
                    if artifact.get('reason') == 'compiler-message':
                        print(artifact['message'].get('rendered', ''), end='', flush=True)
                    if not cache_state.get('error'):
                        try:
                            cache_record(cache_state, artifact, ordinary_baseline=True)
                        except (OSError, ValueError, KeyError, TypeError) as error:
                            cache_state['error'] = str(error)
                    if artifact.get('reason') == 'compiler-artifact':
                        if Path(artifact['manifest_path']).is_relative_to(ROOT):
                            local_units += 1
                            local_fresh += bool(artifact['fresh'])
                        else:
                            dependency_units += 1
                            dependency_fresh += bool(artifact['fresh'])
                exit_code = process.wait()
                memory['exit_code'] = exit_code
                if unit_profile is not None:
                    unit_profile.end(exit_code)
                if exit_code != 0:
                    cache_state['error'] = 'ordinary targeted cache warmup failed'
        except (OSError, subprocess.SubprocessError) as error:
            if unit_profile is not None:
                unit_profile.end(None)
            cache_state['error'] = str(error)
    if replace_expanded_baseline and (cache_state.get('error') or not cache_state.get('ordinary_baseline_units')):
        cache_state['ordinary_baseline_units'] = prior_baseline
    print('ordinary_cache_warmup=' + json.dumps(dict(
        elapsed_seconds=round(time.monotonic() - started, 3),
        local_units=local_units, local_fresh=local_fresh, local_rebuilt=local_units - local_fresh,
        dependency_units=dependency_units, dependency_fresh=dependency_fresh,
        dependency_rebuilt=dependency_units - dependency_fresh,
        error=cache_state.get('error'))), flush=True)


def complete_bundle_scope(manifest):
    scope = manifest.get('scope')
    if scope is None and manifest.get('schema_version', 1) == 1:
        return  # Original manifests predate named scopes and execute serially.
    if scope in FORMAL_COMPONENTS:
        raise ValueError('partial Formal component must be validated and merged before consumption')
    if scope in STORAGE_COMPONENTS:
        raise ValueError('partial Storage component must be validated and merged before consumption')
    if scope in ORDINARY_CANDIDATE_SHARD_SCOPES:
        raise ValueError('partial ordinary candidate shard must be validated and merged before consumption')
    if scope not in ('all', 'ordinary', 'formal', 'storage'):
        raise ValueError('unknown native bundle scope')
    if 'formal_execution_version' in manifest and type(manifest['formal_execution_version']) is not int:
        raise ValueError('invalid Formal execution version')


def formal_component_targets(scope):
    """Resolve the actual checkout's complete lib/bin selectors without compiling."""
    metadata = json.loads(output(['cargo', 'metadata', '--locked', '--no-deps', '--format-version=1']))
    packages = {package['name']: package for package in metadata['packages']}
    expected = {}
    for variant, args, features in build_variants(scope):
        roots = [args[index + 1] for index, arg in enumerate(args) if arg == '-p']
        for root in roots:
            package = packages[root]
            available = package['features']
            enabled = {feature.removeprefix(root + '/') for feature in features} & set(available)
            if '--no-default-features' not in args and 'default' in available:
                enabled.add('default')
            pending = list(enabled)
            while pending:
                for feature in available[pending.pop()]:
                    if feature in available and feature not in enabled:
                        enabled.add(feature)
                        pending.append(feature)
            for target in package['targets']:
                kinds = target['kind']
                selected = ('--lib' in args and kinds == ['lib']) or (
                    kinds == ['bin'] and ('--bins' in args or (
                        '--bin' in args and args[args.index('--bin') + 1] == target['name'])))
                if not selected or not set(target.get('required-features', [])) <= enabled:
                    continue
                test = args[0] == 'test'
                logical = artifact_logical_name(variant, root, target, test, viewer_batched=False)
                if logical in expected:
                    raise ValueError('duplicate Formal component target: ' + logical)
                expected[logical] = dict(package=root, target=target['name'], target_kind=kinds,
                    variant=variant, test=test, ordinary=False, requested_features=features,
                    cwd=str(Path(package['manifest_path']).parent.relative_to(ROOT)),
                    enabled_features=sorted(enabled), available_features=set(available))
    if native_worker_host() and any(runtime_worker_harness(binary) for binary in expected.values()):
        package = packages[_WORKER_SPEC['package']]
        logical, _, features = worker_build_variant()
        expected[logical] = dict(package=package['name'], target=_WORKER_SPEC['bin'], target_kind=['bin'],
            variant=logical, test=False, ordinary=False, requested_features=features,
            cwd=str(Path(package['manifest_path']).parent.relative_to(ROOT)),
            enabled_features=features, available_features=set(package['features']))
    if not expected:
        raise ValueError('Formal component has no selected Cargo targets')
    return expected


def ordinary_image_preflight():
    """Keep compiled-in ordinary paths identical to the existing host consumers."""
    checkout = ORDINARY_HOST_CHECKOUT
    workspace = Path(os.environ.get('GITHUB_WORKSPACE', ''))
    if (os.environ.get('ORDINARY_ARTIFACT_CHECKOUT') != str(checkout)
            or ROOT != checkout or Path.cwd() != checkout):
        raise ValueError('ordinary image requires the actual canonical host checkout')
    if (not workspace.is_absolute() or workspace.resolve() != workspace
            or checkout.resolve() != checkout):
        raise ValueError('ordinary image checkout paths must not be symlinks')
    original, alias = workspace.stat(), checkout.stat()
    if (not stat.S_ISDIR(original.st_mode) or not stat.S_ISDIR(alias.st_mode)
            or (original.st_dev, original.st_ino) != (alias.st_dev, alias.st_ino)):
        raise ValueError('ordinary image alias must bind the same runner workspace directory')
    release = platform.freedesktop_os_release()
    if (os.environ.get('ImageOS') != 'ubuntu24' or release.get('ID') != 'ubuntu'
            or release.get('VERSION_ID') != '24.04'):
        raise ValueError('ordinary image requires the verified Ubuntu 24.04 runner identity')
    return dict(image=ordinary_build_image(), checkout=str(checkout), workspace=str(workspace),
                device=alias.st_dev, inode=alias.st_ino, same_directory=True,
                runner_image='ubuntu24', os_release={key: release[key] for key in ('ID', 'VERSION_ID')})


def ordinary_docker_preflight():
    """Check the runner's existing local daemon before compiling native units."""
    if (os.environ.get('DOCKER_HOST', '') not in ('', 'unix:///var/run/docker.sock')
            or os.environ.get('DOCKER_CONTEXT', '') not in ('', 'default')
            or os.environ.get('BUILDX_BUILDER', '') not in ('', 'default')):
        raise ValueError('ordinary canonical WASM requires the default local Docker context and builder')
    if not Path('/var/run/docker.sock').is_socket():
        raise ValueError('ordinary canonical WASM requires the runner-provided Docker socket')
    environment = {key: value for key, value in os.environ.items()
                   if not key.startswith(('ACTIONS_', 'INPUT_'))
                   and key not in ('GH_TOKEN', 'GITHUB_TOKEN', 'NODE_OPTIONS')}

    def checked(label, *arguments):
        try:
            return subprocess.check_output(['docker', *arguments], env=environment,
                text=True, stderr=subprocess.STDOUT, timeout=15).strip()
        except FileNotFoundError:
            raise ValueError('ordinary canonical WASM requires the Docker CLI') from None
        except (OSError, subprocess.SubprocessError):
            raise ValueError('ordinary canonical WASM Docker preflight failed: ' + label) from None

    server = checked('daemon info', 'info', '--format', '{{json .ServerVersion}}')
    try:
        server = json.loads(server)
    except ValueError:
        raise ValueError('ordinary Docker daemon version is invalid') from None
    if not isinstance(server, str) or not re.fullmatch(r'[0-9]+\.[0-9]+\.[0-9]+[-+.a-zA-Z0-9]*', server):
        raise ValueError('ordinary Docker daemon version is invalid')
    versions = checked('client/server API', 'version', '--format', '{{.Client.Version}} {{.Server.APIVersion}}').split()
    if (len(versions) != 2 or not re.fullmatch(r'[0-9]+\.[0-9]+\.[0-9]+[-+.a-zA-Z0-9]*', versions[0])
            or not re.fullmatch(r'[0-9]+\.[0-9]+', versions[1])):
        raise ValueError('ordinary Docker client/server API output is invalid')
    buildx = checked('Buildx client', 'buildx', 'version')
    match = re.match(r'github\.com/docker/buildx (v[0-9]+\.[0-9]+\.[0-9]+[-+.a-zA-Z0-9]*)(?:\s|$)', buildx)
    if match is None:
        raise ValueError('ordinary Docker Buildx version is invalid')
    if checked('default context', 'context', 'show') != 'default':
        raise ValueError('ordinary canonical WASM requires the default Docker context')
    # Pinned Buildx 0.29.1 has no inspect --format. Its normal output can also
    # report a node Error while returning zero, so validate both header and node.
    inspection = checked('default builder', 'buildx', 'inspect')
    header, separator, nodes = inspection.partition('\nNodes:\n')
    if (not separator or re.search(r'^\s*Error:', inspection, re.M)
            or re.findall(r'^Name:\s*(\S+)\s*$', header, re.M) != ['default']
            or re.findall(r'^Driver:\s*(\S+)\s*$', header, re.M) != ['docker']
            or re.findall(r'^\s*Status:\s*(\S+)\s*$', nodes, re.M) != ['running']):
        raise ValueError('ordinary canonical WASM requires the default docker builder driver')
    return dict(client_version=versions[0], server_version=server, server_api=versions[1],
                buildx_version=match[1], context='default', builder='default', driver='docker',
                builder_status='running')


def ordinary_candidate_image_eligible(plan):
    """Allow the non-root candidate image only when no Docker WASM build can be requested."""
    if not isinstance(plan, dict):
        return False
    if 'ordinary_execution_contract' in plan:
        return bool(resolve_ordinary_execution_contract(plan)['candidate_container_eligible'])
    if (type(plan.get('fast_plan_version')) is not int or plan['fast_plan_version'] != 1
            or plan.get('execution_profile') not in ('pr-fast', 'main-fast')
            or (plan.get('test_policy_changed') is not False and not _required_tier_only_policy_plan(plan))
            or 'ordinary_full_fast_targets' in plan):
        return False
    risk_targets = plan.get('ordinary_risk_targets')
    if risk_targets is None:
        return True
    if not isinstance(risk_targets, list):
        return False
    return all(
        isinstance(t, dict) and t.get('target_kind') == 'test'
        and (t.get('package') not in _PREVIEW_PROVIDER_FIXTURE_OWNERS or plan.get('scope') not in ('full', 'explicit-full'))
        for t in risk_targets
    )


def ordinary_build_image_eligible(plan):
    """Allow the non-root build image when no Docker build fixture is required."""
    if not isinstance(plan, dict):
        return False
    if 'ordinary_execution_contract' in plan:
        contract = resolve_ordinary_execution_contract(plan)
        if 'build_container_eligible' in contract:
            return bool(contract['build_container_eligible'])
    return ordinary_candidate_image_eligible(plan)


def ordinary_candidate_isolation_preflight(socket_path=Path('/var/run/docker.sock')):
    """Verify non-root UID/GID 1001 and kernel-enforced Docker socket denial."""
    ids = (os.getuid(), os.getgid(), os.geteuid(), os.getegid())
    groups = set(os.getgroups())
    if ids != (1001, 1001, 1001, 1001) or not groups <= {1001}:
        raise ValueError('candidate ordinary image requires unprivileged 1001:1001 identity without extra groups')
    if os.environ.get('DOCKER_HOST', '') != '':
        raise ValueError('candidate ordinary image forbids DOCKER_HOST')
    if os.access(socket_path, os.R_OK) or os.access(socket_path, os.W_OK):
        raise ValueError('candidate ordinary image must not access the Docker socket')
    exists = False
    try:
        socket_path.lstat()
        exists = True
    except FileNotFoundError:
        socket_state = 'absent'
    except PermissionError:
        socket_state = 'permission_denied'
    if exists:
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
            client.settimeout(2)
            try:
                client.connect(str(socket_path))
            except PermissionError:
                socket_state = 'permission_denied'
            except FileNotFoundError:
                socket_state = 'absent'
            except OSError as error:
                raise ValueError('unexpected candidate Docker socket error: ' + type(error).__name__) from None
            else:
                raise ValueError('candidate ordinary image must not connect to the Docker socket')
    return dict(uid=1001, gid=1001, groups=sorted(groups), docker_socket=socket_state)


def ordinary_build_image():
    image = os.environ.get('ORDINARY_BUILD_IMAGE', '')
    if not re.fullmatch(r'ghcr\.io/nil-studio/oasis7/(?:ci-rust-build|ci-rust-ordinary-builder)@sha256:[0-9a-f]{64}', image):
        raise ValueError('ordinary build requires a fixed Rust image digest')
    return image


def storage_build_image():
    image = os.environ.get('STORAGE_BUILD_IMAGE', '')
    if not re.fullmatch(r'ghcr\.io/nil-studio/oasis7/ci-rust-build@sha256:[0-9a-f]{64}', image):
        raise ValueError('storage build requires a fixed Rust image digest')
    return image


def merge_formal(debug, endpoint, bundle, plan=None):
    merge_components(dict(zip(FORMAL_COMPONENTS, (debug, endpoint))), bundle, 'formal', plan)


def merge_storage(sources, bundle):
    if set(sources) != set(STORAGE_COMPONENTS):
        raise ValueError('incomplete Storage component set')
    merge_components({name: sources[name] for name in STORAGE_COMPONENTS}, bundle, 'storage')


def merge_components(sources, bundle, output_scope, plan=None):
    """Join complete build roles only after validating every input artifact."""
    validate_plan_identity(plan)
    configuration = formal_configuration()
    tested = output(['git', 'rev-parse', 'HEAD'])
    identity = dict(schema_version=2, tested_sha=tested,
        source_sha=os.environ.get('SOURCE_SHA', tested), producer_run_id=os.environ.get('GITHUB_RUN_ID', 'local'),
        checkout=str(ROOT), config_sha256=digest(CONFIG), formal_authority_sha256=formal_authority_digest(),
        rust_toolchain=os.environ.get('RUST_TOOLCHAIN', 'local'), rustc_version=output(['rustc', '--version']),
        target_triple=output(['rustc', '-vV']).split('host: ')[1].splitlines()[0],
        runner_image=os.environ.get('ImageOS', sys.platform), execution_plan=fast_plan(plan),
        compiler_environment=compiler_environment(build_environment(output_scope)))
    component_version = output_scope + '_component_version'
    if output_scope == 'storage':
        identity['image'] = storage_build_image()
    current_attempt = os.environ.get('GITHUB_RUN_ATTEMPT', '1')
    if not re.fullmatch(r'[1-9][0-9]*', current_attempt):
        raise ValueError('invalid current producer attempt')
    binaries, libraries, components, timings, inputs, component_names = {}, {}, {}, {}, {}, {}
    for scope, source in sources.items():
        source = Path(source)
        manifest_path = ProviderArtifact.checked(source, 'manifest.json')
        manifest = json.loads(manifest_path.read_text())
        if (manifest.get('scope') != scope or type(manifest.get(component_version)) is not int
                or manifest[component_version] != 1 or manifest.get('selection') is not None
                or manifest.get('suites') != {}):
            raise ValueError('invalid Formal component role or completeness')
        for key, expected in identity.items():
            if manifest.get(key) != expected:
                raise ValueError('Formal component identity mismatch: ' + key)
        attempt = manifest.get('producer_attempt')
        if (not isinstance(attempt, str) or not re.fullmatch(r'[1-9][0-9]*', attempt)
                or int(attempt) > int(current_attempt)):
            raise ValueError('invalid or future Formal component attempt')
        expected = formal_component_targets(scope)
        component_names[scope] = list(expected)
        actual = manifest['binaries']
        if set(actual) != set(expected) or manifest.get('included_binaries') != sorted(expected):
            raise ValueError('incomplete or expanded Formal component target inventory')
        variants = [name for name, _, _ in build_variants(scope)]
        if _WASM_WORKER_LOGICAL in expected and _WASM_WORKER_LOGICAL not in variants:
            variants.append(_WASM_WORKER_LOGICAL)
        if [entry['variant'] for entry in manifest['build_timings']] != variants:
            raise ValueError('Formal component build contexts differ')
        for entry in manifest['build_timings']:
            if entry['variant'] in timings:
                raise ValueError('duplicate Formal component build context')
            timings[entry['variant']] = entry
        needed_libraries = set()
        for logical, spec in expected.items():
            entry = actual[logical]
            enabled, available = spec.pop('enabled_features'), spec.pop('available_features')
            if any(entry.get(key) != value for key, value in spec.items()):
                raise ValueError('Formal component target identity mismatch: ' + logical)
            features = entry.get('features')
            if (not isinstance(features, list) or any(not isinstance(feature, str) for feature in features)
                    or len(features) != len(set(features)) or not set(enabled) <= set(features)
                    or not set(features) <= available):
                raise ValueError('Formal component target features differ: ' + logical)
            if (logical in binaries or entry.get('path') != 'bin/' + logical
                    or entry['profile'].get('test') is not entry['test']
                    or not Path(entry['original_executable']).is_absolute()
                    or not Path(entry['original_executable']).resolve().is_relative_to((ROOT / 'target').resolve())):
                raise ValueError('duplicate or invalid Formal component executable: ' + logical)
            validate_profile(logical, entry, scope)
            path = ProviderArtifact.checked(source, entry['path'])
            if (digest(path) != entry['sha256'] or path.stat().st_size != entry['bytes']
                    or not os.access(path, os.X_OK)):
                raise ValueError('invalid Formal component executable bytes or mode')
            tests, ignored = entry.get('tests', []), entry.get('ignored_tests', [])
            if (not isinstance(tests, list) or any(not isinstance(name, str) or not name for name in tests)
                    or tests != sorted(set(tests)) or not isinstance(ignored, list)
                    or any(not isinstance(name, str) or not name for name in ignored)
                    or ignored != sorted(set(ignored)) or not set(ignored) <= set(tests)):
                raise ValueError('invalid Formal component case inventory')
            if entry['test'] and entry.get('test_list_sha256') != hashlib.sha256(json.dumps(tests).encode()).hexdigest():
                raise ValueError('Formal component test inventory digest mismatch')
            binaries[logical] = entry
            inputs[entry['path']] = (path, entry['sha256'])
            needed_libraries.update(entry['libraries'])
        if set(manifest['libraries']) != needed_libraries:
            raise ValueError('Formal component dynamic library closure mismatch')
        for name, sha in manifest['libraries'].items():
            if not name.startswith('lib/') or len(Path(name).parts) != 2:
                raise ValueError('invalid Formal component library path')
            path = ProviderArtifact.checked(source, name)
            if digest(path) != sha or (name in libraries and libraries[name] != sha):
                raise ValueError('invalid or conflicting Formal component library')
            libraries[name], inputs[name] = sha, (path, sha)
        components[scope] = dict(producer_attempt=attempt, manifest_sha256=digest(manifest_path))
    # Validate the entire minimum inventory before listing or copying any binary.
    suites = resolve_suites(configuration, binaries)
    resolve_shards(configuration, suites)
    for scope, source in sources.items():
        env = dict(os.environ, LD_LIBRARY_PATH=str(Path(source) / 'lib') + os.pathsep + os.environ.get('LD_LIBRARY_PATH', ''))
        listed = inventory_pairs(
            [(logical, inputs[binaries[logical]['path']][0])
             for logical in component_names[scope] if binaries[logical]['test']],
            env=env,
        )
        for logical, (tests, ignored_tests) in listed.items():
            entry = binaries[logical]
            if tests != entry['tests'] or ignored_tests != entry['ignored_tests']:
                raise ValueError('Formal component actual test inventory mismatch')
    merged_variants = [name for name, _, _ in build_variants(output_scope)]
    if _WASM_WORKER_LOGICAL in timings and _WASM_WORKER_LOGICAL not in merged_variants:
        merged_variants.append(_WASM_WORKER_LOGICAL)
    manifest = dict(identity, scope=output_scope, producer_attempt=current_attempt,
        components=components, binaries=binaries, libraries=libraries,
        suites=suites, included_binaries=sorted(binaries), selection=None,
        build_timings=[timings[name] for name in merged_variants])
    if output_scope == 'formal':
        manifest['formal_execution_version'] = 1
    # Partial and corrupt inputs leave no consumable output. Never share mutable
    # Cargo targets between the two producers or hardlink their input artifacts.
    for path, sha in inputs.values():
        if digest(path) != sha:
            raise ValueError('Formal component changed during validation')
    bundle.mkdir(parents=True, exist_ok=False)
    (bundle / 'bin').mkdir()
    (bundle / 'lib').mkdir()
    try:
        for name, (source, sha) in inputs.items():
            shutil.copy2(source, bundle / name)
            if digest(bundle / name) != sha:
                raise ValueError('Formal component changed during copy')
        (bundle / 'manifest.json').write_text(json.dumps(manifest, indent=2) + '\n')
    except BaseException:
        shutil.rmtree(bundle)
        raise
    print(output_scope + '_merge=' + json.dumps(dict(components=components, binaries=len(binaries),
                                           cases=sum(len(entries) for entries in suites.values()))), flush=True)


def selected_entries(manifest, config, suite=None, shard=None):
    if bool(suite) == bool(shard):
        raise ValueError('select exactly one logical suite or physical shard')
    plan = fast_plan(manifest.get('execution_plan'))
    selected = set(formal_suites(plan))
    resolved = resolve_shards(config, manifest['suites'])
    if plan is not None and 'formal_shards' in plan:
        expected = set(plan_list(plan, 'formal_shards', SHARDS, nonempty=False))
        actual = {name for name, entries in resolved.items() if any(entry['suite'] in selected for entry in entries)}
        if not actual <= expected:
            raise ValueError('resolved Formal coverage requires a shard outside the trusted plan')
    if shard:
        return [entry for entry in resolved[shard] if entry['suite'] in selected]
    if suite not in selected:
        raise ValueError('logical suite was not selected: ' + str(suite))
    return [dict(entry, suite=suite) for entry in manifest['suites'][suite]]


def _scan_rust_test_cargo_bin_exe_deps(root_rs):
    visited, used, uncertain = set(), set(), False
    base_dir = root_rs.resolve().parent
    stack = [root_rs.resolve()]
    while stack:
        path = stack.pop()
        if path in visited:
            continue
        if not path.is_file():
            uncertain = True
            continue
        visited.add(path)
        text = path.read_text(encoding='utf-8', errors='replace')
        for match in re.finditer(r'CARGO_BIN_EXE_([A-Za-z0-9_-]+)', text):
            used.add(match.group(1))
        if 'CARGO_BIN_EXE_' in re.sub(r'CARGO_BIN_EXE_[A-Za-z0-9_-]+', '', text):
            uncertain = True
        if re.search(r'\binclude!\s*\((?!\s*"[^"]+"\s*\))', text):
            uncertain = True
        for inc in re.finditer(r'\binclude!\s*\(\s*"([^"]+)"\s*\)', text):
            stack.append((path.parent / inc.group(1)).resolve())
        covered_mod_ends = set()
        for pmatch in re.finditer(
                r'#\[path\s*=\s*"([^"]+)"\s*\](?:\s*#\[[^\]]*\])*\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z0-9_]+)\s*;',
                text):
            rel = pmatch.group(1)
            covered_mod_ends.add(pmatch.end())
            cands = (path.parent / rel, path.with_suffix('') / rel, base_dir / rel)
            hits = [c.resolve() for c in cands if c.is_file()]
            if not hits:
                uncertain = True
            else:
                stack.extend(hits)
        for mmatch in re.finditer(r'\bmod\s+([A-Za-z0-9_]+)\s*;', text):
            if mmatch.end() in covered_mod_ends:
                continue
            mname = mmatch.group(1)
            stem_dir = path.with_suffix('')
            cands = (
                path.parent / f'{mname}.rs', path.parent / mname / 'mod.rs',
                stem_dir / f'{mname}.rs', stem_dir / mname / 'mod.rs',
                base_dir / f'{mname}.rs', base_dir / mname / 'mod.rs',
            )
            hits = [c.resolve() for c in cands if c.is_file()]
            if not hits:
                uncertain = True
            else:
                stack.extend(hits)
    return used, uncertain


def annotate_ordinary_companion_executables(binaries):
    """Record per-integration-test CARGO_BIN_EXE_* usage and mark unreferenced companion [[bin]]s."""
    companions_by_pkg, tests_by_pkg = {}, {}
    for logical, entry in binaries.items():
        pkg = entry.get('package')
        if not isinstance(pkg, str) or not pkg:
            continue
        # A batched local_server has a single logical name but also satisfies
        # host_api's compile-time CARGO_BIN_EXE_oasis7_local_server dependency.
        viewer_companion = (logical == 'viewer' and entry.get('target') == 'oasis7_local_server'
                            and entry.get('target_kind') == ['bin'])
        if ((logical.startswith('required-executable-') or viewer_companion)
                and logical != _WASM_WORKER_LOGICAL
                and not entry.get('test')):
            companions_by_pkg.setdefault(pkg, []).append((logical, entry))
        elif (entry.get('ordinary') and entry.get('test')
                and entry.get('target_kind') == ['test']
                and (set(entry.get('tests', ())) - set(entry.get('ignored_tests', ())))):
            tests_by_pkg.setdefault(pkg, []).append((logical, entry))
    required_companions = _load_scope_config().get('ordinary_required_companions', {})
    for pkg, tests in tests_by_pkg.items():
        available = {entry.get('target') for _, entry in companions_by_pkg.get(pkg, ())}
        for _, test in tests:
            required = required_companions.get(pkg, {}).get(test.get('target'), ())
            if missing := set(required) - available:
                raise ValueError(f"missing Cargo companion for {pkg}/{test['target']}: {', '.join(sorted(missing))}")
    for pkg, companions in companions_by_pkg.items():
        cwd_rel = companions[0][1].get('cwd')
        if not isinstance(cwd_rel, str):
            continue
        pkg_dir = ROOT / cwd_rel
        manifest_path = pkg_dir / 'Cargo.toml'
        if not manifest_path.is_file():
            continue
        try:
            manifest_data = tomllib.loads(manifest_path.read_text(encoding='utf-8'))
        except (OSError, ValueError):
            continue
        explicit_paths = {
            t['name']: pkg_dir / t['path']
            for t in manifest_data.get('test', ())
            if isinstance(t, dict) and isinstance(t.get('name'), str) and isinstance(t.get('path'), str)
        }
        comp_names = {entry.get('target') for _, entry in companions if isinstance(entry.get('target'), str)}
        pkg_used = set()
        pkg_uncertain = False
        for _, t_entry in tests_by_pkg.get(pkg, ()):
            tname = t_entry.get('target')
            if not isinstance(tname, str):
                pkg_uncertain = True
                continue
            root_rs = explicit_paths.get(tname)
            if root_rs is None:
                for cand in (pkg_dir / 'tests' / f'{tname}.rs', pkg_dir / 'tests' / tname / 'main.rs'):
                    if cand.is_file():
                        root_rs = cand
                        break
            if root_rs is None or not root_rs.is_file():
                pkg_uncertain = True
                continue
            used, uncertain = _scan_rust_test_cargo_bin_exe_deps(root_rs)
            if uncertain:
                pkg_uncertain = True
                t_entry['cargo_bin_exe_deps'] = sorted(comp_names)
            else:
                deps = sorted(comp_names & used)
                t_entry['cargo_bin_exe_deps'] = deps
                pkg_used.update(deps)
        if not pkg_uncertain:
            for _, comp_entry in companions:
                if comp_entry.get('target') not in pkg_used:
                    comp_entry['unused_companion_executable'] = True


def dependency_closure(manifest, config, suite=None, shard=None):
    binaries = manifest['binaries']
    if suite == 'ordinary':
        required = {name for name, binary in binaries.items()
                    if (binary.get('ordinary') and set(binary['tests']) - set(binary['ignored_tests']))
                    or name in ('viewer', 'snapshot-tests', 'viewer-snapshot-tests', 'default-production-viewer')
                    or (name.startswith('required-executable-') and not binary.get('unused_companion_executable'))}
        for owner, _ in snapshot_regressions(manifest):
            if owner not in required:
                raise ValueError('missing default-feature snapshot harness: ' + owner)
        if (fast_plan(manifest.get('execution_plan')) is not None
                and ordinary_fast_targets(manifest['execution_plan']) is None
                and set(required_packages(manifest['execution_plan'])) & load_legacy_viewer_process_consumers()
                and 'viewer' not in required):
            raise ValueError('missing selected Viewer process dependency')
        return required
    required = set()
    for entry in selected_entries(manifest, config, suite, shard):
        if 'script' in entry:
            try:
                required.update(config['script_dependencies'][entry['script']])
            except KeyError as error:
                raise ValueError('missing shell dependency declaration') from error
        else:
            required.add(entry['binary'])
    pending = list(required)
    while pending:
        name = pending.pop()
        if name not in binaries:
            raise ValueError('missing executable dependency: ' + name)
        if runtime_worker_harness(binaries[name]) and linux_worker_target(manifest.get('target_triple')):
            if _WASM_WORKER_LOGICAL not in required:
                required.add(_WASM_WORKER_LOGICAL)
                pending.append(_WASM_WORKER_LOGICAL)
        for dependency in config.get('binary_dependencies', {}).get(name, []):
            if dependency not in required:
                required.add(dependency)
                pending.append(dependency)
    return required


def checked_file(bundle, name, sha):
    path = bundle / name
    if not path.resolve().is_relative_to(bundle.resolve()) or not path.is_file() or digest(path) != sha:
        raise ValueError('missing, invalid or corrupt executable/library')
    return path


WASM_FIXTURES_MANIFEST = 'wasm-fixtures-manifest.json'
_DEFERRED_WASM_FIXTURE_DIRS = {
    'provider_preview_wasm': ProviderArtifact.DIRECTORY,
    'builtin_test_modules': BuiltinTestArtifact.DIRECTORY,
}


def validate_deferred_wasm_fixtures_record(manifest, record, *, bundle=None):
    """Validate deferred host-Docker WASM fixture metadata and return checker file pairs."""
    if (not isinstance(record, dict)
            or type(record.get('schema_version')) is not int or record['schema_version'] != 1
            or any(record.get(key) != manifest.get(key) for key in ('tested_sha', 'source_sha'))
            or not isinstance(record.get('checkout_tree_sha256'), str)
            or re.fullmatch('[0-9a-f]{64}', record['checkout_tree_sha256']) is None):
        raise ValueError('invalid deferred_host_docker_wasm_fixtures identity')
    fixtures = record.get('fixtures')
    declared = record.get('declared_fixtures')
    if (not isinstance(fixtures, list) or not isinstance(declared, list) or not declared
            or any(fx not in _DEFERRED_WASM_FIXTURE_DIRS for fx in fixtures)
            or any(fx not in _DEFERRED_WASM_FIXTURE_DIRS for fx in declared)
            or len(fixtures) != len(set(fixtures)) or len(declared) != len(set(declared))
            or not set(fixtures) <= set(declared)):
        raise ValueError('invalid deferred_host_docker_wasm_fixtures fixture list')
    expected_required = set()
    if preview_provider_required(manifest):
        expected_required.add('provider_preview_wasm')
    if BuiltinTestArtifact.required(manifest):
        expected_required.add('builtin_test_modules')
    if set(fixtures) != expected_required:
        raise ValueError('deferred_host_docker_wasm_fixtures mismatch with required fixtures')
    checkers = record.get('checkers')
    if not isinstance(checkers, dict) or set(checkers) != set(fixtures):
        raise ValueError('deferred_host_docker_wasm_fixtures checkers inventory mismatch')
    checker_name = 'sync_builtin_wasm_identity' + ('.exe' if os.name == 'nt' else '')
    file_pairs = []
    for fx in fixtures:
        rel_dir = _DEFERRED_WASM_FIXTURE_DIRS[fx]
        checker_rec = checkers[fx]
        if (not isinstance(checker_rec, dict)
                or not isinstance(checker_rec.get('files'), dict)
                or set(checker_rec['files']) != {'checker'}
                or not isinstance(checker_rec.get('libraries'), list)):
            raise ValueError('invalid deferred fixture checker record')
        entry = checker_rec['files']['checker']
        if (not isinstance(entry, dict)
                or entry.get('path') != f'{rel_dir}/{checker_name}'
                or not isinstance(entry.get('sha256'), str)
                or re.fullmatch('[0-9a-f]{64}', entry['sha256']) is None):
            raise ValueError('invalid deferred fixture checker path/hash')
        if bundle is not None:
            checker_path = ProviderArtifact.checked(bundle, entry['path'])
            if ProviderArtifact.digest(checker_path) != entry['sha256'] or not os.access(checker_path, os.X_OK):
                raise ValueError('deferred fixture checker missing, corrupt, or not executable')
        file_pairs.append((entry['path'], entry['sha256']))
        seen_libs = set()
        for lib in checker_rec['libraries']:
            name = lib.get('path', '') if isinstance(lib, dict) else ''
            sha = lib.get('sha256', '') if isinstance(lib, dict) else ''
            if (not name.startswith(rel_dir + '/lib/') or name in seen_libs
                    or not isinstance(sha, str) or re.fullmatch('[0-9a-f]{64}', sha) is None):
                raise ValueError('invalid deferred fixture checker library')
            if bundle is not None and ProviderArtifact.digest(ProviderArtifact.checked(bundle, name)) != sha:
                raise ValueError('deferred fixture checker library hash mismatch')
            seen_libs.add(name)
            file_pairs.append((name, sha))
    return file_pairs


def build_ordinary_wasm_fixtures(plan, output_path):
    """Build deferred host-Docker canonical WASM fixtures into a standalone tar.gz archive."""
    if os.environ.get('OASIS7_FORBID_ORDINARY_DOCKER_WASM') == '1':
        raise ValueError('build-ordinary-wasm-fixtures forbids OASIS7_FORBID_ORDINARY_DOCKER_WASM=1')
    validate_plan_identity(plan)
    contract = resolve_ordinary_execution_contract(plan)
    deferred = contract.get('deferred_host_docker_wasm_fixtures') or []
    if not deferred:
        raise ValueError('ordinary plan has no deferred_host_docker_wasm_fixtures to build')
    ordinary_docker_preflight()
    before = ProviderArtifact.identity(ROOT)
    with tempfile.TemporaryDirectory(prefix='ci-ordinary-wasm-fixtures-') as tmp_dir:
        staging = Path(tmp_dir)
        wasm_manifest = {
            'schema_version': 1,
            'tested_sha': before['tested_sha'],
            'source_sha': before['source_sha'],
            'checkout_tree_sha256': before['checkout_tree_sha256'],
            'fixtures': list(deferred),
        }
        archive_files = []
        if 'provider_preview_wasm' in deferred:
            _, provider_files = ProviderArtifact.build_wasm_only(ROOT, staging, before)
            wasm_manifest['preview_provider'] = {'files': provider_files}
            archive_files += [(entry['path'], entry['sha256']) for entry in provider_files.values()]
        if 'builtin_test_modules' in deferred:
            _, builtin_modules = BuiltinTestArtifact.build_wasm_only(ROOT, staging, before)
            wasm_manifest['builtin_test_resources'] = {'modules': builtin_modules}
            archive_files += [(entry['path'], entry['sha256'])
                              for files in builtin_modules.values() for entry in files.values()]
        if ProviderArtifact.identity(ROOT) != before:
            raise ValueError('checkout source changed during ordinary wasm fixture build')
        manifest_bytes = (json.dumps(wasm_manifest, indent=2) + '\n').encode()
        report = write_artifact_archive(staging, output_path, {WASM_FIXTURES_MANIFEST: manifest_bytes}, archive_files)
    report.update(fixtures=list(deferred), tested_sha=before['tested_sha'], source_sha=before['source_sha'])
    print('ordinary_wasm_fixtures=' + json.dumps(report), flush=True)
    return report


def packed_manifest(bundle, suite=None, shard=None, plan=None, *, allow_deferred_wasm_fixtures=False):
    """Retain the complete parent inventory while resolving its published closure."""
    manifest = json.loads((bundle / 'manifest.json').read_text())
    complete_bundle_scope(manifest)
    if manifest.get('ordinary_partition') not in (None, 'all'):
        raise ValueError('inline ordinary partitions cannot be published as complete bundles')
    if manifest.get('execution_plan') != fast_plan(plan):
        raise ValueError('artifact execution plan mismatch')
    if manifest.get('formal_authority_sha256') != formal_authority_digest():
        raise ValueError('artifact Formal authority mismatch')
    validate_ordinary_selection(manifest)
    config = formal_configuration()
    included = dependency_closure(manifest, config, suite, shard)
    if not included:
        raise ValueError('empty native artifact closure')
    manifest['included_binaries'] = sorted(included)
    manifest['selection'] = {'shard': shard} if shard else {'suite': suite}
    libraries = {name for logical in included for name in manifest['binaries'][logical].get('libraries', [])}
    manifest['libraries'] = {name: manifest['libraries'][name] for name in sorted(libraries)}
    files = [(manifest['binaries'][name]['path'], manifest['binaries'][name]['sha256']) for name in sorted(included)]
    files += list(manifest['libraries'].items())
    if 'deferred_host_docker_wasm_fixtures' in manifest:
        if not allow_deferred_wasm_fixtures:
            raise ValueError('monolithic pack refuses unmerged deferred_host_docker_wasm_fixtures')
        if 'preview_provider' in manifest or 'builtin_test_resources' in manifest:
            raise ValueError('manifest cannot combine deferred and materialized host-Docker WASM fixtures')
        files += validate_deferred_wasm_fixtures_record(
            manifest, manifest['deferred_host_docker_wasm_fixtures'], bundle=bundle,
        )
    else:
        if preview_provider_required(manifest):
            provider_artifact.validate(ROOT, bundle, manifest.get('preview_provider'), manifest)
            files += [(entry['path'], entry['sha256']) for entry in manifest['preview_provider']['files'].values()]
            files += [(entry['path'], entry['sha256']) for entry in manifest['preview_provider']['libraries']]
        else:
            manifest.pop('preview_provider', None)
        if BuiltinTestArtifact.required(manifest):
            BuiltinTestArtifact.validate(ROOT, bundle, manifest.get('builtin_test_resources'), manifest)
            files += [(entry['path'], entry['sha256']) for entry in BuiltinTestArtifact.files(manifest['builtin_test_resources'])]
        else:
            manifest.pop('builtin_test_resources', None)
    file_map = {}
    for name, sha in files:
        if name in file_map and file_map[name] != sha:
            raise ValueError('conflicting artifact file identities')
        file_map[name] = sha
    return manifest, list(file_map.items())


def write_artifact_archive(bundle, archive_path, metadata_files, files):
    """Each archive owns its hardlinks; metadata can never be a payload target."""
    if set(metadata_files).intersection(name for name, _ in files):
        raise ValueError('artifact payload overlaps metadata')
    checked = [(name, sha, checked_file(bundle, name, sha)) for name, sha in files]
    archive_path.parent.mkdir(parents=True, exist_ok=True)
    started = time.monotonic()
    # Low compression reduces network traffic without a new tool dependency.
    # Equal bytes use tar hardlink records, never hardlinks to the mutable Cargo target.
    with archive_path.open('wb') as destination, gzip.GzipFile(fileobj=destination, mode='wb', compresslevel=1, mtime=0) as compressed:
        with tarfile.open(fileobj=compressed, mode='w|', dereference=True) as archive:
            for name, data in metadata_files.items():
                metadata = tarfile.TarInfo(name)
                metadata.size, metadata.mode = len(data), 0o644
                archive.addfile(metadata, io.BytesIO(data))
            seen = {}
            for name, sha, path in checked:
                if not stat.S_ISREG(path.lstat().st_mode):
                    raise ValueError('artifact payload must be a regular file')
                metadata = archive.gettarinfo(str(path), arcname=name)
                identity = (sha, metadata.mode)
                if identity in seen:
                    metadata.type, metadata.linkname, metadata.size = tarfile.LNKTYPE, seen[identity], 0
                    archive.addfile(metadata)
                else:
                    seen[identity] = name
                    with path.open('rb') as stream:
                        archive.addfile(metadata, stream)
    return dict(raw_bytes=sum(map(len, metadata_files.values())) + sum(p.stat().st_size for _, _, p in checked),
                  compressed_bytes=archive_path.stat().st_size, elapsed_seconds=round(time.monotonic() - started, 3),
                  files=len(checked))


def artifact_binary_sizes(bundle, manifest, included):
    return [dict(name=name, bytes=manifest['binaries'][name].get('bytes', (bundle / manifest['binaries'][name]['path']).stat().st_size),
                                 sha256=manifest['binaries'][name]['sha256'],
                                 test_count=len(manifest['binaries'][name].get('tests', [])),
                                 ignored_count=len(manifest['binaries'][name].get('ignored_tests', []))) for name in sorted(included)]


def pack(bundle, archive_path, suite=None, shard=None, plan=None):
    """Publish one consumption closure; the producer's complete inventory remains auditable."""
    manifest, files = packed_manifest(bundle, suite, shard, plan)
    manifest_bytes = (json.dumps(manifest, indent=2) + '\n').encode()
    report = write_artifact_archive(bundle, archive_path, {'manifest.json': manifest_bytes}, files)
    report.update(selection=manifest['selection'],
                  binaries=artifact_binary_sizes(bundle, manifest, manifest['included_binaries']))
    archive_path.with_suffix('.size.json').write_text(json.dumps(report, indent=2) + '\n')
    print('native_artifact=' + json.dumps(report), flush=True)
    if os.environ.get('GITHUB_STEP_SUMMARY'):
        with Path(os.environ['GITHUB_STEP_SUMMARY']).open('a') as summary:
            summary.write(f"\n### Native artifact: {shard or suite}\n\nRaw bytes: {report['raw_bytes']}; compressed bytes: {report['compressed_bytes']}; packaging seconds: {report['elapsed_seconds']}.\n\n| Binary | Bytes | Tests | Ignored |\n| --- | ---: | ---: | ---: |\n")
            for entry in sorted(report['binaries'], key=lambda entry: -entry['bytes']):
                summary.write(f"| {entry['name']} | {entry['bytes']} | {entry['test_count']} | {entry['ignored_count']} |\n")
    return report


ORDINARY_DELIVERY_RECEIPTS = ('ordinary-delivery-common.json', 'ordinary-delivery-partition.json')


def ordinary_delivery_layout(manifest, plan, diagnostic=False):
    """Derive physical files from the unchanged complete ordinary parent."""
    fast_plan(plan)
    version = plan.get('ordinary_artifact_partition_version') if isinstance(plan, dict) else None
    if (version not in (1, 2) or (diagnostic and version != 1)
            or (not diagnostic and plan.get('ordinary_artifact_delivery_version') != version)
            or manifest.get('scope') != 'ordinary'
            or manifest.get('execution_plan') != plan
            or manifest.get('ordinary_partition') is not None
            or manifest.get('selection') != {'suite': 'ordinary'}):
        raise ValueError('ordinary delivery requires a complete authorized parent')
    validate_ordinary_selection(manifest)
    included = dependency_closure(manifest, formal_configuration(), 'ordinary')
    if manifest.get('included_binaries') != sorted(included):
        raise ValueError('ordinary delivery requires the complete parent closure')
    owners = native_ordinary_partitions(plan)
    layout, ownership, entries = {}, {}, []
    for partition in owners:
        selected = ordinary_artifact_entries(manifest, plan, partition)
        owned = {entry['binary'] for entry in selected}
        if not owned <= included:
            raise ValueError('ordinary delivery has missing harness owners')
        layout[partition] = owned
        for name in owned:
            ownership.setdefault(name, set()).add(partition)
        entries.extend(selected)
    shared = {name for name, partitions in ownership.items() if len(partitions) > 1}
    if version == 1:
        if shared:
            raise ValueError('ordinary delivery has duplicate harness owners')
        key = lambda entry: json.dumps(entry, sort_keys=True)
        if sorted(map(key, entries)) != sorted(map(key, ordinary_entries(manifest))):
            raise ValueError('ordinary delivery does not cover the complete execution inventory')
    else:
        runtime = {name for name in included if (
            manifest['binaries'][name].get('package'), manifest['binaries'][name].get('target'),
            manifest['binaries'][name].get('target_kind'), manifest['binaries'][name].get('variant')) == (
                _PRIMARY_RUNTIME_PACKAGE, _PRIMARY_RUNTIME_PACKAGE, ['lib'], 'required')}
        if plan.get('ordinary_universal_sharding_version') == 1:
            expanded = expand_ordinary_batches(ordinary_entries(manifest), manifest['binaries'])
            split_entries = targeted_ordinary_split_entries(manifest, plan, expanded, owners)
            environment = ordinary_environment_requirements(manifest, plan, expanded, owners)
            if environment is not None and any(
                    not assigned <= set(ordinary_environment_lanes(plan, owners, environment, name))
                    for name, assigned in ownership.items()):
                raise ValueError('ordinary delivery violates authorized environment lanes')
            split_owners = {entry['binary']: set(ordinary_environment_lanes(
                plan, owners, environment, entry['binary'])) for entry in split_entries}
            expected_shared = {name for name, eligible in split_owners.items() if len(eligible) > 1}
            if shared != expected_shared or any(ownership[name] != eligible
                                                for name, eligible in split_owners.items()):
                raise ValueError('universal ordinary delivery must share exactly the authorized complete batch targets across all owners')
            for name in shared:
                if manifest['binaries'][name].get('ordinary') is not True:
                    raise ValueError('universal ordinary delivery shared binary must be an ordinary test target')
        elif len(runtime) != 1 or shared != runtime or any(ownership[name] != set(owners) for name in shared):
            raise ValueError('ordinary delivery may share only the complete required runtime')

        def coverage(items):
            cases = []
            for entry in items:
                binary = manifest['binaries'][entry['binary']]
                names = set(binary['tests']) - set(binary['ignored_tests'])
                if entry.get('batch'):
                    names -= set(entry.get('skip', ())) | set(entry.get('skip_exact', ()))
                elif 'filter' in entry:
                    names = {name for name in names if entry['filter'] in name}
                else:
                    names &= {entry['name']}
                if not names or ('count' in entry and entry['count'] != len(names)):
                    raise ValueError('ordinary delivery has empty or inconsistent case inventory')
                cases.extend((entry['binary'], name) for name in names)
            if len(cases) != len(set(cases)):
                raise ValueError('ordinary delivery has duplicate case owners')
            return set(cases)

        if coverage(entries) != coverage(ordinary_entries(manifest)):
            raise ValueError('ordinary delivery does not cover the complete case inventory')
    unowned = sorted(included - set(ownership))
    if version == 1:
        common_companions = set(unowned)
    else:
        common_companions = set()
        for name in unowned:
            entry = manifest['binaries'][name]
            if name == _WASM_WORKER_LOGICAL:
                consumers = {
                    owner for owner in owners
                    if any(runtime_worker_harness(manifest['binaries'][b]) for b in layout[owner])
                }
            elif name.startswith('required-executable-') and isinstance(entry.get('package'), str):
                pkg, target_bin = entry['package'], entry.get('target')
                consumers = set()
                for owner in owners:
                    for b in layout[owner]:
                        b_entry = manifest['binaries'][b]
                        if b_entry.get('package') == pkg and b_entry.get('target_kind') == ['test']:
                            deps = b_entry.get('cargo_bin_exe_deps')
                            if not isinstance(deps, list) or target_bin in deps:
                                consumers.add(owner)
            else:
                consumers = set(owners)
            if len(consumers) == 1:
                layout[next(iter(consumers))].add(name)
            elif len(consumers) == 0 and name.startswith('required-executable-') and isinstance(entry.get('package'), str):
                lightest = min(owners, key=lambda o: (sum(manifest['binaries'][b].get('bytes', 0) for b in layout[o]), o))
                layout[lightest].add(name)
            else:
                common_companions.add(name)
    layout = {'common': sorted(common_companions | shared),
              **{owner: sorted(names - shared) for owner, names in layout.items()}}
    files, paths = {owner: {} for owner in layout}, set()
    for owner, names in layout.items():
        for name in names:
            binary = manifest['binaries'][name]
            path = binary['path']
            if path in paths:
                raise ValueError('ordinary delivery binary paths must have unique owners')
            paths.add(path)
            files[owner][path] = binary['sha256']
    resources = list(manifest['libraries'].items())
    if 'deferred_host_docker_wasm_fixtures' in manifest:
        if 'preview_provider' in manifest or 'builtin_test_resources' in manifest:
            raise ValueError('ordinary delivery cannot combine deferred and materialized WASM fixtures')
        resources += validate_deferred_wasm_fixtures_record(manifest, manifest['deferred_host_docker_wasm_fixtures'])
    else:
        if preview_provider_required(manifest):
            provider = manifest.get('preview_provider')
            if not isinstance(provider, dict):
                raise ValueError('ordinary delivery missing provider resources')
            resources += [(entry['path'], entry['sha256']) for entry in provider['files'].values()]
            resources += [(entry['path'], entry['sha256']) for entry in provider['libraries']]
        elif 'preview_provider' in manifest:
            raise ValueError('unexpected provider material outside expanded ordinary execution')
        if BuiltinTestArtifact.required(manifest):
            if not isinstance(manifest.get('builtin_test_resources'), dict):
                raise ValueError('ordinary delivery missing builtin resources')
            resources += [(entry['path'], entry['sha256'])
                          for entry in BuiltinTestArtifact.files(manifest['builtin_test_resources'])]
        elif 'builtin_test_resources' in manifest:
            raise ValueError('unexpected builtin test resources')
    for name, sha in resources:
        if name in paths or name in files['common'] and files['common'][name] != sha:
            raise ValueError('ordinary delivery resource path overlaps another role')
        files['common'][name] = sha
    for values in files.values():
        for name, sha in values.items():
            # Validate portable canonical names independently of the output root.
            path = Path(name)
            if (not isinstance(name, str) or not name or path.is_absolute()
                    or path.as_posix() != name or '..' in path.parts or '\\' in name
                    or name in ('manifest.json', *ORDINARY_DELIVERY_RECEIPTS)
                    or not isinstance(sha, str) or re.fullmatch('[0-9a-f]{64}', sha) is None):
                raise ValueError('invalid ordinary delivery file identity')
    return layout, files


def delivery_receipt(parent_bytes, owner, included, diagnostic=False):
    return dict(schema_version=1, diagnostic_only=diagnostic, partition=owner,
                parent_manifest_sha256=hashlib.sha256(parent_bytes).hexdigest(),
                included_binaries=included)


def check_delivery_receipt(receipt, parent_bytes, owner, included, diagnostic=False):
    if (not isinstance(receipt, dict) or type(receipt.get('schema_version')) is not int
            or type(receipt.get('diagnostic_only')) is not bool
            or receipt != delivery_receipt(parent_bytes, owner, included, diagnostic)):
        raise ValueError('ordinary delivery receipt identity or closure mismatch')


def pack_ordinary_delivery(bundle, directory, plan, *, diagnostic=False):
    manifest, original_files = packed_manifest(bundle, 'ordinary', plan=plan, allow_deferred_wasm_fixtures=True)
    layout, files = ordinary_delivery_layout(manifest, plan, diagnostic)
    if {name: sha for values in files.values() for name, sha in values.items()} != dict(original_files):
        raise ValueError('ordinary delivery changes the original file closure')
    parent = (json.dumps(manifest, indent=2) + '\n').encode()
    directory.mkdir(parents=True, exist_ok=True)

    def pack_one(owner):
        names = layout[owner]
        metadata = {'manifest.json': parent} if owner == 'common' else {}
        receipt_name = ORDINARY_DELIVERY_RECEIPTS[0 if owner == 'common' else 1]
        receipt = delivery_receipt(parent, owner, names, diagnostic)
        metadata[receipt_name] = (json.dumps(receipt, indent=2) + '\n').encode()
        row = write_artifact_archive(bundle, directory / (owner + '.tar.gz'), metadata,
                                     list(files[owner].items()))
        row.update(receipt, binaries=artifact_binary_sizes(bundle, manifest, names))
        return row

    workers = min(len(layout), max(1, native_cpu_budget()))
    if workers <= 1:
        reports = {owner: pack_one(owner) for owner in layout}
    else:
        with ThreadPoolExecutor(max_workers=workers) as pool:
            futures = {owner: pool.submit(pack_one, owner) for owner in layout}
            reports = {owner: futures[owner].result() for owner in layout}
    report = dict(schema_version=1, diagnostic_only=diagnostic,
                  parent_manifest_sha256=hashlib.sha256(parent).hexdigest(),
                  source_sha=manifest['source_sha'], tested_sha=manifest['tested_sha'],
                  producer_run_id=manifest['producer_run_id'], producer_attempt=manifest['producer_attempt'],
                  parent_binaries=len(manifest['included_binaries']),
                  execution_items=len(ordinary_entries(manifest)), archives=reports,
                  producer_compressed_bytes=sum(row['compressed_bytes'] for row in reports.values()),
                  consumer_compressed_bytes=sum(reports['common']['compressed_bytes'] + reports[owner]['compressed_bytes']
                                                for owner in native_ordinary_partitions(plan)))
    (directory / 'delivery.json').write_text(json.dumps(report, indent=2) + '\n')
    print('ordinary_artifact_delivery=' + json.dumps(report), flush=True)
    return report


def read_archive_metadata(archive, name):
    member = archive.next()
    if (member is None or member.name != name or not member.isfile()
            or member.size < 0 or member.size > 64 * 1024 ** 2):
        raise ValueError('missing or invalid ordinary delivery metadata: ' + name)
    raw = archive.extractfile(member).read()
    if len(raw) != member.size:
        raise ValueError('truncated ordinary delivery metadata')
    return raw


def extract_artifact_files(archive, bundle, expected):
    """Extract only this archive's role, with no overwrites or external links."""
    seen = {}
    while (member := archive.next()) is not None:
        name = member.name
        if name not in expected or name in seen or member.mode & ~0o777:
            raise ValueError('unexpected or duplicate ordinary delivery file')
        path = _cache_path(bundle, name)
        if path.exists():
            raise ValueError('ordinary delivery cannot overwrite a file')
        path.parent.mkdir(parents=True, exist_ok=True)
        if member.islnk():
            if (member.linkname not in seen or expected[name] != expected[member.linkname]
                    or member.mode != seen[member.linkname]):
                raise ValueError('ordinary delivery hardlink must belong to this archive')
            os.link(_cache_path(bundle, member.linkname), path)
        elif member.isfile():
            hasher = hashlib.sha256()
            with archive.extractfile(member) as source, path.open('xb') as destination:
                while chunk := source.read(1024 * 1024):
                    destination.write(chunk)
                    hasher.update(chunk)
            if hasher.hexdigest() != expected[name]:
                raise ValueError('ordinary delivery file hash mismatch')
            path.chmod(member.mode)
        else:
            raise ValueError('ordinary delivery refuses links and special files')
        seen[name] = member.mode
    if set(seen) != set(expected):
        raise ValueError('ordinary delivery is missing required files')


def _merge_deferred_wasm_fixtures(bundle, manifest, wasm_fixtures_archive):
    """Extract, verify, and merge deferred host-Docker WASM fixtures into an unpacked ordinary bundle."""
    deferred = manifest['deferred_host_docker_wasm_fixtures']
    validate_deferred_wasm_fixtures_record(manifest, deferred, bundle=bundle)
    checkout_tree = ProviderArtifact.tree_digest(ROOT)
    if deferred['checkout_tree_sha256'] != checkout_tree:
        raise ValueError('deferred wasm fixture checkout tree differs from consumer checkout')
    with tarfile.open(wasm_fixtures_archive, mode='r|gz') as archive:
        fx_raw = read_archive_metadata(archive, WASM_FIXTURES_MANIFEST)
        fx_manifest = json.loads(fx_raw)
        if (not isinstance(fx_manifest, dict)
                or type(fx_manifest.get('schema_version')) is not int or fx_manifest['schema_version'] != 1
                or any(fx_manifest.get(k) != manifest.get(k) for k in ('tested_sha', 'source_sha'))
                or fx_manifest.get('checkout_tree_sha256') != checkout_tree):
            raise ValueError('ordinary wasm fixtures manifest identity mismatch')
        fx_list = fx_manifest.get('fixtures')
        if (not isinstance(fx_list, list) or not fx_list
                or any(fx not in _DEFERRED_WASM_FIXTURE_DIRS for fx in fx_list)
                or len(fx_list) != len(set(fx_list))
                or not set(deferred['fixtures']) <= set(fx_list)):
            raise ValueError('ordinary wasm fixtures archive does not cover deferred fixtures')
        expected_fx_files = {}
        if 'provider_preview_wasm' in fx_list:
            provider_block = fx_manifest.get('preview_provider')
            if (not isinstance(provider_block, dict)
                    or not isinstance(provider_block.get('files'), dict)
                    or set(provider_block['files']) != {'wasm', 'metadata', 'receipt'}):
                raise ValueError('ordinary wasm fixtures archive missing provider files')
            for kind, suffix in (('wasm', '.wasm'), ('metadata', '.metadata.json'), ('receipt', '.build-receipt.json')):
                entry = provider_block['files'][kind]
                expected_path = f'{ProviderArtifact.DIRECTORY}/{ProviderArtifact.MODULE}{suffix}'
                if (not isinstance(entry, dict) or entry.get('path') != expected_path
                        or not isinstance(entry.get('sha256'), str)
                        or re.fullmatch('[0-9a-f]{64}', entry['sha256']) is None):
                    raise ValueError('invalid provider file record in wasm fixtures archive')
                expected_fx_files[expected_path] = entry['sha256']
        if 'builtin_test_modules' in fx_list:
            builtin_block = fx_manifest.get('builtin_test_resources')
            if (not isinstance(builtin_block, dict)
                    or not isinstance(builtin_block.get('modules'), dict)
                    or set(builtin_block['modules']) != set(BuiltinTestArtifact.MODULES)):
                raise ValueError('ordinary wasm fixtures archive missing builtin modules')
            for module, mod_files in builtin_block['modules'].items():
                if not isinstance(mod_files, dict) or set(mod_files) != {'wasm', 'metadata', 'receipt'}:
                    raise ValueError('invalid builtin module record in wasm fixtures archive')
                for kind, suffix in (('wasm', '.wasm'), ('metadata', '.metadata.json'), ('receipt', '.build-receipt.json')):
                    entry = mod_files[kind]
                    expected_path = f'{BuiltinTestArtifact.DIRECTORY}/{module}{suffix}'
                    if (not isinstance(entry, dict) or entry.get('path') != expected_path
                            or not isinstance(entry.get('sha256'), str)
                            or re.fullmatch('[0-9a-f]{64}', entry['sha256']) is None):
                        raise ValueError('invalid builtin file record in wasm fixtures archive')
                    expected_fx_files[expected_path] = entry['sha256']
        extract_artifact_files(archive, bundle, expected_fx_files)
    identity = {
        'tested_sha': manifest['tested_sha'],
        'source_sha': manifest['source_sha'],
        'checkout_tree_sha256': checkout_tree,
    }
    if 'provider_preview_wasm' in deferred['fixtures']:
        checker = deferred['checkers']['provider_preview_wasm']
        provider_record = dict(
            identity,
            libraries=checker['libraries'],
            files=dict(fx_manifest['preview_provider']['files'], **checker['files']),
        )
        ProviderArtifact.validate(ROOT, bundle, provider_record, manifest)
        manifest['preview_provider'] = provider_record
    if 'builtin_test_modules' in deferred['fixtures']:
        builtin_record = dict(
            identity,
            modules=fx_manifest['builtin_test_resources']['modules'],
            checker=deferred['checkers']['builtin_test_modules'],
        )
        BuiltinTestArtifact.validate(ROOT, bundle, builtin_record, manifest)
        manifest['builtin_test_resources'] = builtin_record
    manifest.pop('deferred_host_docker_wasm_fixtures')


def unpack_ordinary_delivery(common, payload, bundle, plan, partition, *, diagnostic=False,
                             wasm_fixtures_archive=None):
    started = time.monotonic()
    # Own a new directory. Failed validation never destroys a caller's existing bundle.
    bundle.mkdir(parents=True, exist_ok=False)
    try:
        with tarfile.open(common, mode='r|gz') as archive:
            raw = read_archive_metadata(archive, 'manifest.json')
            manifest = json.loads(raw)
            validate_artifact_manifest(manifest, 'ordinary', plan=plan)
            layout, files = ordinary_delivery_layout(manifest, plan, diagnostic)
            if partition not in native_ordinary_partitions(plan):
                raise ValueError('unknown ordinary delivery native partition')
            receipt = read_archive_metadata(archive, ORDINARY_DELIVERY_RECEIPTS[0])
            check_delivery_receipt(json.loads(receipt), raw, 'common', layout['common'], diagnostic)
            (bundle / 'manifest.json').write_bytes(raw)
            (bundle / ORDINARY_DELIVERY_RECEIPTS[0]).write_bytes(receipt)
            extract_artifact_files(archive, bundle, files['common'])
        with tarfile.open(payload, mode='r|gz') as archive:
            receipt = read_archive_metadata(archive, ORDINARY_DELIVERY_RECEIPTS[1])
            check_delivery_receipt(json.loads(receipt), raw, partition, layout[partition], diagnostic)
            (bundle / ORDINARY_DELIVERY_RECEIPTS[1]).write_bytes(receipt)
            extract_artifact_files(archive, bundle, files[partition])
        if 'deferred_host_docker_wasm_fixtures' in manifest:
            if wasm_fixtures_archive is None:
                raise ValueError('missing --wasm-fixtures-archive for deferred_host_docker_wasm_fixtures')
            _merge_deferred_wasm_fixtures(bundle, manifest, wasm_fixtures_archive)
            raw = (json.dumps(manifest, indent=2) + '\n').encode()
            (bundle / 'manifest.json').write_bytes(raw)
            for receipt_name, owner in zip(ORDINARY_DELIVERY_RECEIPTS, ('common', partition)):
                resealed = delivery_receipt(raw, owner, layout[owner], diagnostic)
                (bundle / receipt_name).write_bytes((json.dumps(resealed, indent=2) + '\n').encode())
        elif wasm_fixtures_archive is not None:
            raise ValueError('unexpected --wasm-fixtures-archive for manifest without deferred_host_docker_wasm_fixtures')
        report = dict(partition=partition, diagnostic_only=diagnostic,
                      parent_manifest_sha256=hashlib.sha256(raw).hexdigest(),
                      included_binaries=sorted(layout['common'] + layout[partition]),
                      elapsed_seconds=round(time.monotonic() - started, 3))
        print('ordinary_artifact_unpack=' + json.dumps(report), flush=True)
        return report
    except BaseException:
        shutil.rmtree(bundle)
        raise


def _validate_ordinary_candidate_shard_inventory(root_dir, shard_manifest, *, expected_scope):
    if (not isinstance(shard_manifest, dict)
            or shard_manifest.get('schema_version') != 2
            or shard_manifest.get('scope') != expected_scope
            or type(shard_manifest.get('ordinary_candidate_shard_version')) is not int
            or shard_manifest['ordinary_candidate_shard_version'] != 1
            or shard_manifest.get('selection') is not None
            or shard_manifest.get('suites') != {}
            or shard_manifest.get('ordinary_partition') is not None):
        raise ValueError(f'invalid ordinary candidate shard manifest for {expected_scope}')
    binaries = shard_manifest.get('binaries')
    if (not isinstance(binaries, dict) or not binaries
            or shard_manifest.get('included_binaries') != sorted(binaries)):
        raise ValueError(f'invalid or empty binary inventory in {expected_scope}')
    libraries = shard_manifest.get('libraries')
    if not isinstance(libraries, dict):
        raise ValueError(f'invalid library map in {expected_scope}')
    target_root = (ROOT / 'target').resolve()
    needed_libraries = set()
    files = []
    for logical in sorted(binaries):
        entry = binaries[logical]
        if (not isinstance(entry, dict)
                or not isinstance(logical, str) or not logical
                or '/' in logical or '\\' in logical or logical in ('.', '..')
                or entry.get('path') != 'bin/' + logical
                or not isinstance(entry.get('sha256'), str)
                or re.fullmatch('[0-9a-f]{64}', entry['sha256']) is None
                or not isinstance(entry.get('profile'), dict)
                or type(entry.get('test')) is not bool
                or entry['profile'].get('test') is not entry['test']
                or not isinstance(entry.get('original_executable'), str)
                or not Path(entry['original_executable']).is_absolute()
                or not Path(entry['original_executable']).resolve().is_relative_to(target_root)):
            raise ValueError(f'invalid ordinary candidate shard executable metadata: {logical}')
        validate_profile(logical, entry, 'ordinary')
        path = ProviderArtifact.checked(root_dir, entry['path'])
        if (digest(path) != entry['sha256']
                or path.stat().st_size != entry.get('bytes')
                or not os.access(path, os.X_OK)):
            raise ValueError(f'invalid ordinary candidate shard executable bytes or mode: {logical}')
        tests = entry.get('tests', [])
        ignored = entry.get('ignored_tests', [])
        if (not isinstance(tests, list)
                or any(not isinstance(name, str) or not name for name in tests)
                or tests != sorted(set(tests))
                or not isinstance(ignored, list)
                or any(not isinstance(name, str) or not name for name in ignored)
                or ignored != sorted(set(ignored))
                or not set(ignored) <= set(tests)):
            raise ValueError(f'invalid ordinary candidate shard case inventory: {logical}')
        if entry['test']:
            expected_list_sha = hashlib.sha256(json.dumps(tests).encode()).hexdigest()
            if entry.get('test_list_sha256') != expected_list_sha:
                raise ValueError(f'ordinary candidate shard test list digest mismatch: {logical}')
        entry_libs = entry.get('libraries')
        if not isinstance(entry_libs, list) or any(not isinstance(lib, str) for lib in entry_libs):
            raise ValueError(f'invalid ordinary candidate shard binary libraries: {logical}')
        needed_libraries.update(entry_libs)
        files.append((entry['path'], entry['sha256']))
    if not needed_libraries <= set(libraries):
        raise ValueError(f'missing dynamic library dependency in {expected_scope}')
    for lib_name in sorted(libraries):
        lib_sha = libraries[lib_name]
        if (not isinstance(lib_name, str)
                or not lib_name.startswith('lib/')
                or len(Path(lib_name).parts) != 2
                or Path(lib_name).as_posix() != lib_name
                or '..' in Path(lib_name).parts
                or not isinstance(lib_sha, str)
                or re.fullmatch('[0-9a-f]{64}', lib_sha) is None):
            raise ValueError(f'invalid ordinary candidate shard library entry: {lib_name!r}')
        lib_path = ProviderArtifact.checked(root_dir, lib_name)
        if digest(lib_path) != lib_sha:
            raise ValueError(f'ordinary candidate shard library digest mismatch: {lib_name}')
        files.append((lib_name, lib_sha))
    return files


_CANDIDATE_SHARD_SCOPES = {
    'ordinary-candidate-runtime': 'runtime',
    'ordinary-candidate-workspace': 'workspace',
}


def pack_ordinary_candidate_shard(bundle, archive_path, plan=None):
    """Package a verified partial candidate shard (runtime or workspace) for same-run merge."""
    validate_plan_identity(plan)
    manifest_path = ProviderArtifact.checked(bundle, 'manifest.json')
    manifest = json.loads(manifest_path.read_text())
    if manifest.get('execution_plan') != fast_plan(plan):
        raise ValueError('ordinary candidate shard execution plan mismatch')
    if manifest.get('formal_authority_sha256') != formal_authority_digest():
        raise ValueError('ordinary candidate shard Formal authority mismatch')
    scope = manifest.get('scope')
    if scope not in _CANDIDATE_SHARD_SCOPES:
        raise ValueError(f'invalid ordinary candidate shard manifest for {scope!r}')
    files = _validate_ordinary_candidate_shard_inventory(
        bundle, manifest, expected_scope=scope)
    manifest_bytes = (json.dumps(manifest, indent=2) + '\n').encode()
    report = write_artifact_archive(bundle, archive_path, {'manifest.json': manifest_bytes}, files)
    report.update(scope=scope, binaries=len(manifest['binaries']))
    print('ordinary_candidate_shard_pack=' + json.dumps(report), flush=True)
    return report


class _SameOriginRedirectHandler(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        orig = urllib.parse.urlsplit(req.full_url)
        target = urllib.parse.urlsplit(urllib.parse.urljoin(req.full_url, newurl))
        if (target.scheme, target.netloc) != (orig.scheme, orig.netloc):
            raise ValueError('refusing cross-origin GitHub API redirect')
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def wait_ordinary_candidate_shard(job_name, artifact_name=None, *, artifact_prefix=None,
                                  github_output=None, timeout_seconds=2700,
                                  poll_interval_seconds=10.0, env=None, opener=None,
                                  sleep_fn=time.sleep, monotonic_fn=time.monotonic):
    """Wait fail-closed for the parallel candidate shard job and resolve its run-bound artifact."""
    env = os.environ if env is None else env
    token = env.get('GITHUB_TOKEN') or env.get('GH_TOKEN') or ''
    if not token or any(ord(ch) < 33 or ord(ch) > 126 for ch in token):
        raise ValueError('missing or invalid GITHUB_TOKEN for candidate shard wait')
    api_url = (env.get('GITHUB_API_URL') or 'https://api.github.com').rstrip('/')
    parsed = urllib.parse.urlsplit(api_url)
    loopback_http = parsed.scheme == 'http' and parsed.hostname in ('127.0.0.1', 'localhost', '::1')
    if (not (parsed.scheme == 'https' or loopback_http)
            or not parsed.hostname or parsed.username or parsed.password
            or parsed.query or parsed.fragment):
        raise ValueError(f'invalid GITHUB_API_URL for candidate shard wait: {api_url!r}')
    repo = env.get('GITHUB_REPOSITORY', '')
    if not re.fullmatch(r'[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+', repo):
        raise ValueError('invalid GITHUB_REPOSITORY for candidate shard wait')
    run_id = env.get('GITHUB_RUN_ID', '')
    run_attempt = env.get('GITHUB_RUN_ATTEMPT', '1')
    if not re.fullmatch(r'[1-9][0-9]*', run_id) or not re.fullmatch(r'[1-9][0-9]*', run_attempt):
        raise ValueError('invalid GITHUB_RUN_ID or GITHUB_RUN_ATTEMPT for candidate shard wait')
    if not isinstance(job_name, str) or not re.fullmatch(r'[A-Za-z0-9_.-]+', job_name):
        raise ValueError('invalid candidate shard job or artifact name')
    if (artifact_name is None) == (artifact_prefix is None):
        raise ValueError('specify exactly one of artifact_name or artifact_prefix for candidate shard wait')
    target_spec = artifact_name if artifact_name is not None else artifact_prefix
    if not isinstance(target_spec, str) or not re.fullmatch(r'[A-Za-z0-9_.-]+', target_spec):
        raise ValueError('invalid candidate shard job or artifact name')
    if (isinstance(timeout_seconds, bool) or not isinstance(timeout_seconds, (int, float))
            or not 1 <= timeout_seconds <= 7200):
        raise ValueError('invalid candidate shard wait timeout_seconds')
    if (isinstance(poll_interval_seconds, bool) or not isinstance(poll_interval_seconds, (int, float))
            or not 0 <= poll_interval_seconds <= 120):
        raise ValueError('invalid candidate shard poll_interval_seconds')
    if opener is None:
        opener = urllib.request.build_opener(_SameOriginRedirectHandler())
    max_body = 8 * 1024 * 1024
    started = monotonic_fn()
    deadline = started + float(timeout_seconds)
    missing_grace_deadline = started + min(60.0, float(timeout_seconds))

    def api_get_json(endpoint):
        while True:
            req = urllib.request.Request(
                f'{api_url}{endpoint}',
                headers={
                    'Accept': 'application/vnd.github+json',
                    'Authorization': f'Bearer {token}',
                    'X-GitHub-Api-Version': '2022-11-28',
                    'User-Agent': 'oasis7-ci-candidate-shard-wait/1',
                },
            )
            try:
                with opener.open(req, timeout=30) as resp:
                    raw = resp.read(max_body + 1)
                if len(raw) > max_body:
                    raise ValueError('GitHub API response exceeds bounded size limit')
                payload = json.loads(raw.decode('utf-8'))
                if not isinstance(payload, dict):
                    raise ValueError('GitHub API response must be a JSON object')
                return payload
            except urllib.error.HTTPError as err:
                try:
                    err.close()
                except OSError:
                    pass
                if err.code in (429, 500, 502, 503, 504) and monotonic_fn() < deadline:
                    sleep_fn(min(max(0.0, deadline - monotonic_fn()), float(poll_interval_seconds)))
                    continue
                raise RuntimeError(f'GitHub API HTTP {err.code} while polling {endpoint}') from None
            except (urllib.error.URLError, TimeoutError) as err:
                if isinstance(getattr(err, 'reason', None), ValueError):
                    raise err.reason from None
                if monotonic_fn() < deadline:
                    sleep_fn(min(max(0.0, deadline - monotonic_fn()), float(poll_interval_seconds)))
                    continue
                raise RuntimeError(f'GitHub API network failure while polling {endpoint}: {type(err).__name__}') from None

    def list_attempt_jobs(attempt_num):
        rows = []
        for page in range(1, 21):
            data = api_get_json(
                f'/repos/{repo}/actions/runs/{run_id}/attempts/{attempt_num}/jobs?per_page=100&page={page}'
            )
            jobs_page = data.get('jobs')
            if not isinstance(jobs_page, list):
                raise ValueError('invalid jobs list in GitHub Actions attempt response')
            rows.extend(jobs_page)
            if len(jobs_page) < 100:
                break
        return rows

    def match_jobs(rows, attempt_label):
        found = [
            row for row in rows
            if isinstance(row, dict) and isinstance(row.get('name'), str)
            and (row['name'] == job_name or row['name'].endswith(' / ' + job_name))
        ]
        active = [row for row in found if row.get('conclusion') != 'skipped']
        candidates = active if active else found
        if len(candidates) > 1:
            raise ValueError(f'ambiguous candidate shard job match for {job_name!r} in attempt {attempt_label}')
        return candidates

    matched_job = None
    while True:
        matches = match_jobs(list_attempt_jobs(run_attempt), run_attempt)
        if not matches:
            now = monotonic_fn()
            if now >= missing_grace_deadline or now >= deadline:
                raise RuntimeError(
                    f'candidate shard job {job_name!r} not found in run {run_id} attempt {run_attempt}'
                )
        else:
            row = matches[0]
            if row.get('status') == 'completed':
                conclusion = row.get('conclusion')
                if conclusion != 'success':
                    raise RuntimeError(
                        f'candidate shard job {row["name"]!r} failed with conclusion={conclusion!r}'
                    )
                matched_job = row
                break
        now = monotonic_fn()
        if now >= deadline:
            raise TimeoutError(f'timed out waiting for candidate shard job {job_name!r}')
        sleep_fn(min(max(0.0, deadline - now), float(poll_interval_seconds)))

    origin_attempt = int(run_attempt)
    if (artifact_prefix is not None and origin_attempt > 1
            and isinstance(matched_job.get('started_at'), str) and matched_job['started_at']
            and isinstance(matched_job.get('completed_at'), str) and matched_job['completed_at']):
        # On selective `gh run rerun --failed`, GitHub Actions aliases a prior successful
        # sibling job into the new attempt without re-executing or re-uploading its artifact.
        # Walk backwards only while execution identity matches identically (`ci-full-result.py`).
        exec_keys = ('started_at', 'completed_at', 'runner_id', 'runner_name')
        for att in range(origin_attempt - 1, 0, -1):
            prior_matches = match_jobs(list_attempt_jobs(att), att)
            if not prior_matches:
                break
            prior = prior_matches[0]
            if (prior.get('status') == 'completed'
                    and prior.get('conclusion') == 'success'
                    and all(prior.get(k) == matched_job.get(k) for k in exec_keys)):
                origin_attempt = att
            else:
                break

    resolved_artifact = artifact_name if artifact_name is not None else f'{artifact_prefix}-{origin_attempt}'
    quoted_artifact = urllib.parse.quote(resolved_artifact, safe='')
    artifact_grace_deadline = min(deadline, monotonic_fn() + 30.0)
    matched_artifact = None
    while True:
        art_data = api_get_json(
            f'/repos/{repo}/actions/runs/{run_id}/artifacts?per_page=100&name={quoted_artifact}'
        )
        artifacts = art_data.get('artifacts')
        if not isinstance(artifacts, list):
            raise ValueError('invalid artifacts list in GitHub Actions run response')
        exact = [row for row in artifacts if isinstance(row, dict) and row.get('name') == resolved_artifact]
        live = [row for row in exact if row.get('expired') is False]
        if live:
            matched_artifact = live[0]
            break
        if exact and all(row.get('expired') is True for row in exact):
            raise RuntimeError(f'candidate shard artifact {resolved_artifact!r} is expired')
        now = monotonic_fn()
        if now >= artifact_grace_deadline:
            raise RuntimeError(
                f'candidate shard artifact {resolved_artifact!r} missing after job {matched_job["name"]!r} succeeded'
            )
        sleep_fn(min(max(0.0, artifact_grace_deadline - now), min(2.0, float(poll_interval_seconds))))

    if github_output is not None:
        with Path(github_output).open('a', encoding='utf-8') as out_stream:
            out_stream.write(f'artifact_name={resolved_artifact}\n')
            out_stream.write(f'producer_attempt={origin_attempt}\n')

    report = dict(
        job=matched_job['name'],
        job_id=matched_job.get('id'),
        artifact=resolved_artifact,
        artifact_id=matched_artifact.get('id'),
        producer_attempt=str(origin_attempt),
        size_in_bytes=matched_artifact.get('size_in_bytes'),
        elapsed_seconds=round(monotonic_fn() - started, 3),
    )
    print('ordinary_candidate_shard_wait=' + json.dumps(report), flush=True)
    return report


def merge_ordinary_candidate_shards(bundle, peer_archive, plan=None,
                                    *, defer_host_docker_wasm_fixtures=False,
                                    expected_peer_attempt=None,
                                    expected_workspace_attempt=None):
    """Validate and merge complementary runtime + workspace candidate shards into a complete ordinary bundle."""
    validate_plan_identity(plan)
    tested = output(['git', 'rev-parse', 'HEAD'])
    current_attempt = os.environ.get('GITHUB_RUN_ATTEMPT', '1')
    if not re.fullmatch(r'[1-9][0-9]*', current_attempt):
        raise ValueError('invalid current producer attempt')
    if (expected_peer_attempt is not None and expected_workspace_attempt is not None
            and expected_peer_attempt != expected_workspace_attempt):
        raise ValueError('conflicting expected peer producer attempt')
    peer_expected = (expected_peer_attempt if expected_peer_attempt is not None
                     else expected_workspace_attempt)
    if peer_expected is not None and (
            not isinstance(peer_expected, str)
            or not re.fullmatch(r'[1-9][0-9]*', peer_expected)
            or int(peer_expected) > int(current_attempt)):
        raise ValueError('invalid expected peer producer attempt')
    env = build_environment('ordinary')
    identity = dict(
        schema_version=2,
        tested_sha=tested,
        source_sha=os.environ.get('SOURCE_SHA', tested),
        producer_run_id=os.environ.get('GITHUB_RUN_ID', 'local'),
        checkout=str(ROOT),
        config_sha256=digest(CONFIG),
        formal_authority_sha256=formal_authority_digest(),
        rust_toolchain=os.environ.get('RUST_TOOLCHAIN', 'local'),
        rustc_version=output(['rustc', '--version']),
        target_triple=output(['rustc', '-vV']).split('host: ')[1].splitlines()[0],
        runner_image=os.environ.get('ImageOS', sys.platform),
        execution_plan=fast_plan(plan),
        compiler_environment=compiler_environment(env),
    )
    expected_image = ordinary_build_image() if os.environ.get('ORDINARY_BUILD_IMAGE') else None

    def check_shard_identity(label, shard_manifest):
        for key, expected_val in identity.items():
            if shard_manifest.get(key) != expected_val:
                raise ValueError(f'ordinary candidate {label} shard identity mismatch: {key}')
        if shard_manifest.get('image') != expected_image:
            raise ValueError(f'ordinary candidate {label} shard identity mismatch: image')

    local_manifest_path = ProviderArtifact.checked(bundle, 'manifest.json')
    local_manifest_sha = digest(local_manifest_path)
    local_manifest = json.loads(local_manifest_path.read_text())
    local_scope = local_manifest.get('scope')
    if local_scope not in _CANDIDATE_SHARD_SCOPES:
        raise ValueError(f'invalid ordinary candidate shard manifest for {local_scope!r}')
    local_label = _CANDIDATE_SHARD_SCOPES[local_scope]
    peer_scope = (
        'ordinary-candidate-workspace' if local_scope == 'ordinary-candidate-runtime'
        else 'ordinary-candidate-runtime'
    )
    peer_label = _CANDIDATE_SHARD_SCOPES[peer_scope]
    _validate_ordinary_candidate_shard_inventory(
        bundle, local_manifest, expected_scope=local_scope)
    check_shard_identity(local_label, local_manifest)
    if local_manifest.get('producer_attempt') != current_attempt:
        raise ValueError(f'ordinary candidate {local_label} shard identity mismatch: producer_attempt')

    bundle.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=f'ordinary-candidate-{peer_label}-', dir=bundle.parent) as peer_tmp:
        peer_staging = Path(peer_tmp)
        with tarfile.open(peer_archive, mode='r|gz') as archive:
            peer_raw = read_archive_metadata(archive, 'manifest.json')
            peer_manifest = json.loads(peer_raw)
            if (not isinstance(peer_manifest, dict)
                    or peer_manifest.get('scope') != peer_scope
                    or not isinstance(peer_manifest.get('binaries'), dict)
                    or not isinstance(peer_manifest.get('libraries'), dict)):
                raise ValueError(f'invalid {peer_label} candidate shard archive manifest')
            check_shard_identity(peer_label, peer_manifest)
            peer_attempt = peer_manifest.get('producer_attempt')
            if (not isinstance(peer_attempt, str)
                    or not re.fullmatch(r'[1-9][0-9]*', peer_attempt)
                    or int(peer_attempt) > int(current_attempt)
                    or (peer_expected is not None and peer_attempt != peer_expected)):
                raise ValueError(f'ordinary candidate {peer_label} shard identity mismatch: producer_attempt')
            expected_files = {}
            for logical, entry in peer_manifest['binaries'].items():
                if (not isinstance(logical, str) or not logical
                        or '/' in logical or '\\' in logical or logical in ('.', '..')
                        or not isinstance(entry, dict)
                        or entry.get('path') != 'bin/' + logical
                        or not isinstance(entry.get('sha256'), str)
                        or re.fullmatch('[0-9a-f]{64}', entry['sha256']) is None):
                    raise ValueError(f'invalid {peer_label} shard archive binary entry: {logical!r}')
                expected_files[entry['path']] = entry['sha256']
            for lib_name, lib_sha in peer_manifest['libraries'].items():
                if (not isinstance(lib_name, str) or not lib_name.startswith('lib/')
                        or len(Path(lib_name).parts) != 2 or Path(lib_name).as_posix() != lib_name
                        or '..' in Path(lib_name).parts
                        or not isinstance(lib_sha, str)
                        or re.fullmatch('[0-9a-f]{64}', lib_sha) is None
                        or lib_name in expected_files):
                    raise ValueError(f'invalid {peer_label} shard archive library entry: {lib_name!r}')
                expected_files[lib_name] = lib_sha
            extract_artifact_files(archive, peer_staging, expected_files)
        _validate_ordinary_candidate_shard_inventory(
            peer_staging, peer_manifest, expected_scope=peer_scope)
        overlap = set(local_manifest['binaries']) & set(peer_manifest['binaries'])
        if overlap:
            raise ValueError('duplicate ordinary candidate shard executable: ' + ', '.join(sorted(overlap)))
        for lib_name, lib_sha in peer_manifest['libraries'].items():
            if lib_name in local_manifest['libraries'] and local_manifest['libraries'][lib_name] != lib_sha:
                raise ValueError('conflicting ordinary candidate shard library: ' + lib_name)
        for entry in peer_manifest['binaries'].values():
            dest_check = bundle / entry['path']
            if dest_check.exists() or dest_check.is_symlink():
                raise ValueError(f'{peer_label} shard executable collides with existing file: ' + entry['path'])
        list_env = dict(
            env,
            LD_LIBRARY_PATH=(
                str(peer_staging / 'lib') + os.pathsep + str(bundle / 'lib')
                + os.pathsep + env.get('LD_LIBRARY_PATH', '')
            ),
        )
        listed = inventory_pairs(
            [(logical, peer_staging / entry['path'])
             for logical, entry in peer_manifest['binaries'].items() if entry['test']],
            env=list_env,
        )
        for logical, (tests, ignored_tests) in listed.items():
            entry = peer_manifest['binaries'][logical]
            if tests != entry['tests'] or ignored_tests != entry['ignored_tests']:
                raise ValueError(f'{peer_label} candidate shard actual test inventory mismatch: {logical}')

        # Invalidate partial manifest before mutating bundle so any failure stays non-consumable.
        local_manifest_path.unlink()
        try:
            (bundle / 'bin').mkdir(exist_ok=True)
            (bundle / 'lib').mkdir(exist_ok=True)
            for entry in peer_manifest['binaries'].values():
                src = peer_staging / entry['path']
                dst = bundle / entry['path']
                os.replace(src, dst)
                if digest(dst) != entry['sha256']:
                    raise ValueError(f'{peer_label} shard executable changed during merge')
            for lib_name, lib_sha in peer_manifest['libraries'].items():
                dst = bundle / lib_name
                if lib_name not in local_manifest['libraries']:
                    os.replace(peer_staging / lib_name, dst)
                if digest(dst) != lib_sha:
                    raise ValueError(f'{peer_label} shard library changed during merge')
            peer_manifest_sha = hashlib.sha256(peer_raw).hexdigest()
            if local_label == 'runtime':
                rt_manifest, rt_sha = local_manifest, local_manifest_sha
                ws_manifest, ws_sha = peer_manifest, peer_manifest_sha
            else:
                rt_manifest, rt_sha = peer_manifest, peer_manifest_sha
                ws_manifest, ws_sha = local_manifest, local_manifest_sha
            merged_binaries = {**rt_manifest['binaries'], **ws_manifest['binaries']}
            annotate_ordinary_companion_executables(merged_binaries)
            merged_libraries = {str(p.relative_to(bundle)): digest(p) for p in (bundle / 'lib').iterdir()}
            if merged_libraries != {**rt_manifest['libraries'], **ws_manifest['libraries']}:
                raise ValueError('merged ordinary candidate library directory mismatch')
            manifest = dict(local_manifest)
            manifest.pop('ordinary_candidate_shard_version', None)
            manifest.pop('compiler_environment', None)
            manifest['scope'] = 'ordinary'
            manifest['producer_attempt'] = current_attempt
            manifest['binaries'] = merged_binaries
            manifest['libraries'] = merged_libraries
            manifest['included_binaries'] = sorted(merged_binaries)
            manifest['suites'] = {}
            manifest['selection'] = None
            manifest['build_timings'] = [
                *rt_manifest.get('build_timings', ()),
                *ws_manifest.get('build_timings', ()),
            ]
            manifest['ordinary_candidate_shards'] = {
                'runtime': {
                    'producer_attempt': rt_manifest['producer_attempt'],
                    'manifest_sha256': rt_sha,
                    'binaries': len(rt_manifest['binaries']),
                },
                'workspace': {
                    'producer_attempt': ws_manifest['producer_attempt'],
                    'manifest_sha256': ws_sha,
                    'binaries': len(ws_manifest['binaries']),
                },
            }
            _finalize_ordinary_wasm_fixtures(
                bundle, manifest, plan, scope='ordinary',
                defer_host_docker_wasm_fixtures=defer_host_docker_wasm_fixtures)
            validate_ordinary_selection(manifest)
            tmp_manifest = bundle / '.manifest.json.merging'
            tmp_manifest.write_text(json.dumps(manifest, indent=2) + '\n')
            os.replace(tmp_manifest, local_manifest_path)
        except BaseException:
            for candidate in (bundle / '.manifest.json.merging', local_manifest_path):
                try:
                    candidate.unlink()
                except FileNotFoundError:
                    pass
            raise
    report = dict(
        shards=manifest['ordinary_candidate_shards'],
        binaries=len(merged_binaries),
        libraries=len(merged_libraries),
    )
    print('ordinary_candidate_merge=' + json.dumps(report), flush=True)
    return report


def cache_budget(target, maximum=8 * 1024 ** 3):
    # Read-only accounting. An oversized disposable cache must not fail tests
    # or delete Cargo fingerprints to force it under the limit.
    size = sum(path.stat().st_size for path in target.rglob('*') if path.is_file()) if target.is_dir() else 0
    return dict(raw_bytes=size, max_bytes=maximum, save=0 < size <= maximum)


CACHE_SCHEMA = 2
CACHE_LIBRARY_KINDS = frozenset(('lib', 'rlib', 'dylib', 'cdylib', 'staticlib', 'proc-macro'))


def _cache_path(root, name):
    path = Path(name)
    if (not isinstance(name, str) or not name or name == '.' or path.is_absolute()
            or path.as_posix() != name or '..' in path.parts or '\\' in name):
        raise ValueError('invalid cache path')
    current = root
    for part in path.parts:
        current = current / part
        if current.is_symlink():
            raise ValueError('cache paths must not contain symlinks')
    return current


def _cache_walk(root, excluded=(), excluded_paths=()):
    files, directories = {}, {}
    if root.is_symlink() or not root.is_dir():
        raise ValueError('cache tree must be an existing directory, not a symlink')
    def inaccessible(error):
        raise error
    for directory, names, entries in os.walk(root, followlinks=False, onerror=inaccessible):
        relative = Path(directory).relative_to(root)
        if relative == Path('.'):
            names[:] = [name for name in names if name not in excluded]
            entries = [name for name in entries if name not in excluded]
        for name in tuple(names):
            if (relative / name).as_posix() in excluded_paths:
                info = (Path(directory) / name).lstat()
                if not stat.S_ISDIR(info.st_mode):
                    raise ValueError('managed Cargo output must be a real directory')
                names.remove(name)
        for name in sorted(names + entries):
            path = Path(directory) / name
            info = path.lstat()
            key = path.relative_to(root).as_posix()
            if stat.S_ISREG(info.st_mode):
                files[key] = info
            elif stat.S_ISDIR(info.st_mode):
                directories[key] = info
            else:
                raise ValueError('cache tree contains a symlink or non-regular input: ' + key)
    return files, directories


def _cache_file(path, info=None):
    info = info or path.stat()
    return dict(bytes=info.st_size, mode=stat.S_IMODE(info.st_mode),
                mtime_ns=info.st_mtime_ns, sha256=digest(path))


def _cache_inputs(root, generated_targets=()):
    # Include ignored/untracked build inputs too. Never traverse Git internals
    # or the separately managed Cargo target (which may be a prepared symlink).
    files, _ = _cache_walk(root, excluded=('.git', 'target'), excluded_paths=generated_targets)
    digests = _digest_pairs((name, root / name) for name in files)
    return {name: dict(bytes=info.st_size, mode=stat.S_IMODE(info.st_mode),
                       mtime_ns=info.st_mtime_ns, sha256=digests[name])
            for name, info in files.items()}


def cache_begin(root, selection='all'):
    if selection not in ('all', 'libraries'):
        raise ValueError('unknown Cargo cache selection: ' + str(selection))
    root = root.resolve()
    return dict(schema_version=CACHE_SCHEMA, checkout=str(root),
                target=str((root / 'target').resolve()), inputs=_cache_inputs(root),
                selection=selection, packages={}, input_owners={}, files=[], directories=[], complete=False)


def _cache_canonical_manifests():
    return {ProviderArtifact.MANIFEST, *(
        f'crates/oasis7_builtin_wasm_modules/{crate}/Cargo.toml'
        for crate in BuiltinTestArtifact.MODULES.values())}


def _cache_generated_targets(state, *, fresh=False):
    """Validate only outputs born after the complete native input snapshot."""
    records = state.get('generated_cargo_targets', {})
    if not isinstance(records, dict) or not records.keys() <= _cache_canonical_manifests():
        raise ValueError('unknown canonical Cargo output declaration')
    root, result = Path(state['checkout']), set()
    for manifest, relative in records.items():
        if not isinstance(relative, str) or relative != (Path(manifest).parent / 'target').as_posix():
            raise ValueError('canonical Cargo output differs from its manifest')
        path = _cache_path(root, relative)
        source = _cache_path(root, manifest)
        if manifest not in state['inputs'] or not source.is_file():
            raise ValueError('canonical Cargo manifest was not captured')
        if path.exists() and not path.is_dir():
            raise ValueError('managed Cargo output must be a real directory')
        if any(Path(name).is_relative_to(relative) for name in state['inputs']):
            raise ValueError('canonical Cargo output contains a captured source input')
        if fresh and path.exists():
            raise ValueError('canonical Cargo output existed before registration')
        result.add(relative)
    return result


def cache_register_canonical_targets(state, manifests):
    """Keep the original material builders' separate Cargo outputs out of source inputs."""
    if not manifests:
        return
    if not set(manifests) <= _cache_canonical_manifests():
        raise ValueError('unknown canonical Cargo output declaration')
    if 'CARGO_TARGET_DIR' in os.environ:
        raise ValueError('canonical Cargo output requires the original default target')
    root = Path(state['checkout'])
    _cache_generated_targets(state)
    records = dict(state.get('generated_cargo_targets', {}))
    for manifest in manifests:
        records[manifest] = (Path(manifest).parent / 'target').as_posix()
    proposed = dict(state, generated_cargo_targets=records)
    _cache_generated_targets(proposed, fresh=True)
    for manifest in manifests:
        source = _cache_path(root, manifest)
        try:
            metadata = json.loads(subprocess.run(
                ['cargo', 'metadata', '--locked', '--offline', '--no-deps', '--format-version=1',
                 '--manifest-path', str(source)], cwd=root, check=True, text=True,
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=30,
                env={key: value for key, value in os.environ.items() if key != 'RUSTC_WRAPPER'}).stdout)
        except (OSError, subprocess.SubprocessError, ValueError) as error:
            raise ValueError('cannot verify canonical Cargo target metadata') from error
        expected = source.parent / 'target'
        if (not isinstance(metadata, dict) or metadata.get('workspace_root') != str(source.parent)
                or metadata.get('target_directory') != str(expected)):
            raise ValueError('canonical Cargo metadata has an unsupported output layout')
    _cache_generated_targets(proposed, fresh=True)
    state['generated_cargo_targets'] = records


def _cache_relative(state, path):
    path = Path(path)
    target = Path(state['target'])
    alias = Path(state['checkout']) / 'target'
    if path.is_relative_to(alias):
        path = target / path.relative_to(alias)
    name = path.relative_to(target).as_posix()
    _cache_path(target, name)
    return name


def _cache_defer_unhashed_library(state, message, package, filenames):
    """Local dylib/cdylib outputs do not carry Cargo's unit hash."""
    kinds = set(message['target']['kind'])
    if (message['profile']['test'] is not False or not kinds <= CACHE_LIBRARY_KINDS
            or not kinds.intersection(('dylib', 'cdylib'))):
        return False
    name = message['target']['name'].replace('-', '_')
    pattern = re.compile(r'(?:lib)?' + re.escape(name) + r'\.(?:rlib|rmeta|so|dylib|dll|dll\.lib|dll\.a|lib|a|pdb)')
    paths = [Path(filename) for filename in filenames]
    profiles = {p.parent.parent if p.parent.name == 'deps' else p.parent for p in paths}
    if len(profiles) != 1 or any(not pattern.fullmatch(p.name) for p in paths):
        raise ValueError('unsupported unhashed library output layout: ' + package + '/' + name)
    profile = profiles.pop()
    # Cargo replaces these outputs and their package-scoped fingerprint when
    # subsequent feature variants run. Retain the last observation, not a
    # union of incompatible versions of the same public filenames.
    key = (profile / name).as_posix()
    pending = state.setdefault('unhashed_libraries', {})
    entry = dict(package=package, name=name, profile=profile.as_posix(),
                 filenames=filenames, features=message['features'],
                 manifest_path=message['manifest_path'])
    if key in pending and (pending[key]['manifest_path'] != entry['manifest_path']
                           or pending[key]['package'] != package):
        raise ValueError('unhashed library output collision: ' + package + '/' + name)
    pending[key] = entry
    return True


def _cache_finish_unhashed_libraries(state):
    """Resolve complete fingerprints only after Cargo has finished writing them."""
    target = Path(state['target'])
    selected, directories = [], []
    for entry in state.get('unhashed_libraries', {}).values():
        package, name, profile = entry['package'], entry['name'], Path(entry['profile'])
        owner = package + '/' + name
        fingerprint_root = _cache_path(target, (profile / '.fingerprint').as_posix())
        marker = 'lib-' + name
        candidates = []
        for candidate in fingerprint_root.iterdir():
            if not re.fullmatch(re.escape(package) + r'-[0-9a-f]{16}', candidate.name):
                continue
            relative = candidate.relative_to(target).as_posix()
            candidate = _cache_path(target, relative)
            if not candidate.is_dir():
                continue
            # Test/build-script fingerprints are not this library's owner.
            if not _cache_path(target, relative + '/' + marker).exists():
                continue
            unit_hash = candidate.name.rsplit('-', 1)[-1]
            # Check-mode and other hashed library units can coexist in the
            # dependency cache. Their concrete outputs identify them, so they
            # must not be assigned to this unhashed artifact.
            deps = _cache_path(target, (profile / 'deps').as_posix())
            hashed = re.compile(r'(?:lib)?' + re.escape(name) + '-' + unit_hash + r'(?:\..+)?')
            if any(hashed.fullmatch(p.name) for p in deps.iterdir()):
                continue
            candidates.append(relative)
        if len(candidates) != 1:
            raise ValueError('cannot identify a unique unhashed Cargo library unit: ' + owner)
        directory = candidates[0]
        for suffix in (marker, marker + '.json', 'dep-' + marker, 'invoked.timestamp'):
            path = _cache_path(target, directory + '/' + suffix)
            if not path.is_file():
                raise ValueError('incomplete unhashed Cargo library fingerprint: ' + owner)
        metadata = json.loads(_cache_path(target, directory + '/' + marker + '.json').read_text())
        features = metadata.get('features') if isinstance(metadata, dict) else None
        if not isinstance(features, str) or json.loads(features) != entry['features']:
            raise ValueError('unhashed Cargo library features changed: ' + owner)
        for filename in entry['filenames']:
            output = _cache_path(target, filename)
            if not output.is_file():
                raise ValueError('missing unhashed Cargo library output: ' + filename)
            selected.append(filename)
            # JSON may report the uplifted path. Preserve the concrete deps
            # output as well, but only when Cargo's hard link proves ownership.
            concrete = profile / 'deps' / output.name
            if Path(filename) != concrete:
                path = _cache_path(target, concrete.as_posix())
                if not path.is_file() or not os.path.samefile(output, path):
                    raise ValueError('unbound unhashed Cargo library output: ' + filename)
                selected.append(concrete.as_posix())
            public_dep = output.with_suffix('.d')
            if output.parent.name != 'deps' and public_dep.exists():
                selected.append(_cache_relative(state, public_dep))
        dep_info = (profile / 'deps' / (name + '.d')).as_posix()
        if not _cache_path(target, dep_info).is_file():
            raise ValueError('missing unhashed Cargo library dep-info: ' + owner)
        selected.append(dep_info)
        directories.append(directory)
    # No partial set is committed if any pending unit failed validation.
    state['files'].extend(selected)
    state['directories'].extend(directories)


def cache_record(state, message, *, ordinary_baseline=False):
    """Select concrete Cargo units, including both build-script unit hashes."""
    reason = message.get('reason')
    target_root = Path(state['target'])
    if reason == 'compiler-artifact':
        manifest = Path(message['manifest_path'])
        root = Path(state['checkout'])
        if not manifest.is_relative_to(root):
            return
        manifest_name = manifest.relative_to(root).as_posix()
        manifest = _cache_path(root, manifest_name)
        generators = state.setdefault('input_owners', {}).setdefault(manifest_name, [])
        if set(message['target']['kind']).intersection(('custom-build', 'proc-macro')):
            source = Path(message['target']['src_path']).relative_to(root).as_posix()
            _cache_path(root, source)
            if source not in generators:
                generators.append(source)
        if state.get('selection', 'all') == 'libraries':
            kinds = set(message['target']['kind'])
            if ('custom-build' not in kinds and (message['profile']['test'] is not False
                    or not kinds or not kinds <= CACHE_LIBRARY_KINDS)):
                return
        manifest = _cache_path(root, manifest.relative_to(root).as_posix())
        package = tomllib.loads(manifest.read_text())['package']['name']
        state['packages'][message['package_id']] = package
        filenames = [_cache_relative(state, name) for name in message['filenames']]
        if not filenames:
            raise ValueError('local Cargo artifact has no files')
        target_name = message['target']['name'].replace('-', '_')
        if 'custom-build' in message['target']['kind']:
            directory = Path(filenames[0]).parent
            if directory.parent.name != 'build':
                raise ValueError('unsupported build-script layout')
            unit_hash = directory.name.rsplit('-', 1)[-1]
            profile = directory.parent.parent
            state['directories'].append(directory.as_posix())
        else:
            hashed = []
            pattern = re.compile(r'(?:lib)?' + re.escape(target_name) + r'-([0-9a-f]{16})(?:\.|$)')
            for name in filenames:
                path = Path(name)
                match = pattern.fullmatch(path.name) or pattern.match(path.name)
                if path.parent.name == 'deps' and match:
                    hashed.append((path.parent.parent, match.group(1)))
            if not hashed:
                # Cargo reports the public executable and can copy its deps
                # output on filesystems that cannot link it directly.
                public = target_root / filenames[0]
                profile = Path(filenames[0]).parent
                executable = message.get('executable')
                is_public_bin = (message['target']['kind'] == ['bin'] and executable
                                 and _cache_relative(state, executable) == filenames[0])
                copies = []
                for candidate in (target_root / profile / 'deps').glob(target_name + '-*'):
                    match = pattern.fullmatch(candidate.name)
                    if not match or candidate.is_symlink() or not candidate.is_file():
                        continue
                    unit = (profile, match.group(1))
                    if os.path.samefile(public, candidate):
                        hashed.append(unit)
                    elif (candidate.name == target_name + '-' + unit[1]
                          and is_public_bin
                          and candidate.stat().st_size == public.stat().st_size):
                        fingerprint = (profile / '.fingerprint' / (package + '-' + unit[1])
                                       / ('bin-' + target_name)).as_posix()
                        if _cache_path(target_root, fingerprint).is_file():
                            copies.append((unit, candidate))
                if not hashed and copies:
                    public_digest = digest(public)
                    hashed = [unit for unit, candidate in copies if digest(candidate) == public_digest]
            if not hashed and _cache_defer_unhashed_library(state, message, package, filenames):
                return
            if len(set(hashed)) != 1:
                raise ValueError('cannot identify a unique local Cargo output unit: ' + package + '/' + target_name)
            profile, unit_hash = hashed[0]
            for candidate in (target_root / profile / 'deps').iterdir():
                if any(candidate.name == prefix or candidate.name.startswith(prefix + '.')
                       for prefix in (target_name + '-' + unit_hash, 'lib' + target_name + '-' + unit_hash)):
                    state['files'].append(_cache_relative(state, candidate))
            for name in filenames:
                path = target_root / name
                if path.parent.name != 'deps' and path.with_suffix('.d').is_file():
                    state['files'].append(_cache_relative(state, path.with_suffix('.d')))
        if not re.fullmatch(r'[0-9a-f]{16}', unit_hash):
            raise ValueError('unsupported Cargo unit hash')
        state['files'].extend(filenames)
        fingerprint = (profile / '.fingerprint' / (package + '-' + unit_hash)).as_posix()
        state['directories'].append(fingerprint)
        if ordinary_baseline and state.get('selection') == 'libraries':
            state.setdefault('ordinary_baseline_units', []).append(fingerprint)
    elif reason == 'build-script-executed' and message['package_id'] in state['packages']:
        directory = Path(_cache_relative(state, message['out_dir'])).parent
        package = state['packages'][message['package_id']]
        if directory.parent.name != 'build' or not re.fullmatch(re.escape(package) + r'-[0-9a-f]{16}', directory.name):
            raise ValueError('unsupported build-script output layout')
        state['directories'] += [directory.as_posix(),
                                 (directory.parent.parent / '.fingerprint' / directory.name).as_posix()]


def cache_finish(state):
    state['complete'] = False
    if _cache_inputs(Path(state['checkout']), _cache_generated_targets(state)) != state['inputs']:
        raise ValueError('source inputs changed during the build')
    _cache_finish_unhashed_libraries(state)
    state['files'] = sorted(set(state['files']))
    state['directories'] = sorted(set(state['directories']))
    if 'ordinary_baseline_units' in state:
        state['ordinary_baseline_units'] = sorted(set(state['ordinary_baseline_units']))
    state['complete'] = True


def _cache_sizes(files):
    seen, unique, categories = set(), 0, {}
    for name, info in files.items():
        inode = (info.st_dev, info.st_ino)
        if inode not in seen:
            unique += info.st_size
            seen.add(inode)
        parts = Path(name).parts
        category = '/'.join(parts[:2]) if len(parts) > 2 else parts[0] + '/public'
        if len(parts) > 2 and parts[1] == 'deps':
            category += '/' + (Path(name).suffix.lstrip('.') or 'executable')
        categories[category] = categories.get(category, 0) + info.st_size
    return dict(raw_bytes=sum(info.st_size for info in files.values()), unique_bytes=unique,
                bytes_by_category=dict(sorted(categories.items())))


def _cache_copy(source, destination, files, directories, *, consume_source=False):
    """Copy complete units, preserving internal hard links and exact timestamps."""
    written, inodes = [], {}
    try:
        for name in directories:
            _cache_path(destination, name).mkdir(parents=True, exist_ok=True)
        for name, metadata in files.items():
            original, copied = _cache_path(source, name), _cache_path(destination, name)
            copied.parent.mkdir(parents=True, exist_ok=True)
            info = original.stat()
            inode = (info.st_dev, info.st_ino)
            written.append(copied)
            copied.unlink(missing_ok=True)
            if inode in inodes:
                os.link(inodes[inode], copied)
            else:
                if consume_source:
                    try:
                        os.replace(original, copied)
                    except OSError as error:
                        if error.errno != errno.EXDEV:
                            raise
                        shutil.copy2(original, copied)
                else:
                    shutil.copy2(original, copied)
                inodes[inode] = copied
            copied.chmod(metadata['mode'])
            os.utime(copied, ns=(metadata['mtime_ns'], metadata['mtime_ns']))
        for name in sorted(directories, key=lambda value: len(Path(value).parts), reverse=True):
            copied, metadata = _cache_path(destination, name), directories[name]
            copied.chmod(metadata['mode'])
            os.utime(copied, ns=(metadata['mtime_ns'], metadata['mtime_ns']))
    except OSError:
        # Any partial unit loses its restored fingerprint as well. A disposable
        # cache cannot leave a partially restored unit looking fresh to Cargo.
        try:
            for copied in written:
                copied.unlink(missing_ok=True)
        except OSError as error:
            raise RuntimeError('cannot discard a partial Cargo cache restore') from error
        raise


def _cache_location(cache, root, target):
    if cache.is_symlink():
        raise ValueError('cache staging directory is a symlink')
    cache = cache.resolve()
    if any(cache.is_relative_to(path) or path.is_relative_to(cache) for path in (root, target)):
        raise ValueError('cache staging must be outside checkout and target')
    return cache


def cache_stage(state, cache, maximum=8 * 1024 ** 3, measure_only=False):
    started = time.monotonic()
    report = dict(save=False, max_bytes=maximum, measure_only=measure_only)
    try:
        report['selection'] = state.get('selection', 'all')
        if report['selection'] not in ('all', 'libraries'):
            raise ValueError('unknown Cargo cache selection')
        root, target = Path(state['checkout']), Path(state['target'])
        cache = _cache_location(cache, root, target)
        all_files, _ = _cache_walk(target)
        target_sizes = _cache_sizes(all_files)
        report.update({'target_' + key: value for key, value in target_sizes.items()})
        if state['schema_version'] != CACHE_SCHEMA or not state.get('complete'):
            raise ValueError(state.get('error', 'incomplete Cargo cache state'))
        generated_targets = _cache_generated_targets(state)
        if not measure_only and _cache_inputs(root, generated_targets) != state['inputs']:
            raise ValueError('source inputs changed since the build')
        selected = set(state['files'])
        directories = {}
        for name in state['directories']:
            path = _cache_path(target, name)
            if not path.is_dir():
                raise ValueError('missing Cargo unit directory: ' + name)
            files, children = _cache_walk(path)
            selected.update((Path(name) / child).as_posix() for child in files)
            for child, info in {name: path.stat(), **{
                    (Path(name) / child).as_posix(): info for child, info in children.items()}}.items():
                directories[child] = dict(mode=stat.S_IMODE(info.st_mode), mtime_ns=info.st_mtime_ns)
        sizes = _cache_sizes({name: all_files[name] for name in sorted(selected)})
        report.update(sizes, local_packages=len(state['packages']), cargo_unit_directories=len(state['directories']),
                      file_count=len(selected), eligible=0 < sizes['raw_bytes'] <= maximum)
        if measure_only:
            # Readers report the real selection without hashing/copying payload,
            # changing source timestamps, or preparing an unwritable cache.
            return report
        if not report['eligible']:
            report['reason'] = 'workspace selection exceeds budget or is empty'
            return report
        selected_names = sorted(selected)
        staged_digests = _digest_pairs((name, _cache_path(target, name)) for name in selected_names)
        files = {name: dict(bytes=all_files[name].st_size, mode=stat.S_IMODE(all_files[name].st_mode),
                            mtime_ns=all_files[name].st_mtime_ns, sha256=staged_digests[name])
                 for name in selected_names}
        if max(item['mtime_ns'] for item in [*files.values(), *directories.values(), *state['inputs'].values()]) >= time.time_ns():
            raise ValueError('future cache timestamp')
        if cache.exists():
            shutil.rmtree(cache)
        cache.mkdir(parents=True)
        _cache_copy(target, cache / 'target', files, directories)
        if _cache_inputs(root, _cache_generated_targets(state)) != state['inputs']:
            raise ValueError('source inputs changed while staging')
        manifest = dict(schema_version=CACHE_SCHEMA, checkout=str(root), target=str(target),
                        inputs=state['inputs'], files=files, directories=directories,
                        input_owners=state.get('input_owners'))
        (cache / 'manifest.json').write_text(json.dumps(manifest, sort_keys=True) + '\n')
        report['save'] = True
    except (OSError, ValueError, KeyError, TypeError) as error:
        report['reason'] = str(error)
    finally:
        report['elapsed_seconds'] = round(time.monotonic() - started, 3)
    return report


def _cache_input_refresh(root, inputs, current, owners, report, unrelated_members=None):
    """Preserve unaffected mtimes; make path changes visible to Cargo itself."""
    for name in inputs:
        _cache_path(root, name)
        if Path(name).parts[0] in ('.git', 'target'):
            raise ValueError('invalid cache source input: ' + name)
    added, removed = set(current) - set(inputs), set(inputs) - set(current)
    report['input_path_changes'] = {
        key: dict(count=len(paths), paths=sorted(paths)[:50], truncated=len(paths) > 50)
        for key, paths in (('added', added), ('removed', removed))
    }
    if not added and not removed:
        return set(), set()
    # Old snapshots have no observed Cargo ownership. Keep their old closed
    # behavior on a path-set change, rather than guessing from directory names.
    if not isinstance(owners, dict) or not owners:
        raise ValueError('path changes require Cargo input ownership metadata')
    roots, generators = set(), set()
    for manifest, sources in owners.items():
        _cache_path(root, manifest)
        if (Path(manifest).name != 'Cargo.toml' or manifest not in inputs
                or manifest not in current or not isinstance(sources, list)):
            raise ValueError('invalid or changed Cargo input owner: ' + manifest)
        roots.add(Path(manifest).parent)
        for source in sources:
            _cache_path(root, source)
            if source not in inputs:
                raise ValueError('unrecorded Cargo generator input: ' + source)
            generators.add(source)
    delta = added | removed
    old_dirs = {parent for name in inputs for parent in Path(name).parents}
    new_dirs = {parent for name in current for parent in Path(name).parents}
    # Only a newly created, disjoint member tree outside the ordinary graph
    # can avoid dirtying its entire parent (often crates/). Keep scanning
    # every input and refreshing directory observers and generators below.
    new_members = set()
    if unrelated_members and any(Path(name).name == 'Cargo.toml' for name in added):
        for name in added & unrelated_members():
            directory = Path(name).parent
            if directory not in old_dirs and not any(directory.is_relative_to(owner) for owner in roots):
                new_members.add(directory)
    if any((Path(name).name == 'Cargo.toml' and Path(name).parent not in new_members)
           or Path(name).name in ('Cargo.lock', 'rust-toolchain', 'rust-toolchain.toml')
           or '.cargo' in Path(name).parts for name in delta):
        raise ValueError('Cargo configuration paths changed')
    roots.update(new_members)
    common_dirs = old_dirs & new_dirs
    scopes, directories = set(), set()
    for name in delta:
        path = Path(name)
        owners_for_path = [owner for owner in roots if path.is_relative_to(owner)]
        if owners_for_path:
            # Package-wide promotion also catches newly ambiguous Rust module
            # layouts and auto-discovered targets absent from old dep-info.
            scope = max(owners_for_path, key=lambda owner: len(owner.parts))
        else:
            # Retain every input, including documents and ignored files. A
            # previously observed sibling subtree is the conservative boundary
            # for an input outside Cargo packages; a new top-level tree widens
            # to the checkout root, never to an unproven exclusion list.
            scope = next(parent for parent in path.parents if parent in common_dirs)
        scopes.add(scope)
        directories.update(parent for parent in path.parents if parent in new_dirs)
    # Build scripts and proc macros can observe directory membership outside
    # their package. Recompile their observed entry sources on every path-set
    # change, leaving Cargo to propagate dirtiness to dependent units.
    refresh = {name for name in current if name in generators
               or any(Path(name).is_relative_to(scope) for scope in scopes)}
    report['refreshed_input_scopes'] = sorted(scope.as_posix() for scope in scopes)[:50]
    report['refreshed_input_scope_count'] = len(scopes)
    report['refreshed_generator_inputs'] = len(generators & set(current))
    return refresh, directories


def _stale_unhashed_library_fingerprints(target, files, unit_roots):
    """Find retired unhashed-library `.fingerprint/<pkg>-<hash>` directories left by dependency caches."""
    stale = []
    unit_root_set = set(unit_roots)
    for unit_dir in unit_roots:
        rel = Path(unit_dir)
        if rel.parent.name != '.fingerprint':
            continue
        match = re.fullmatch(r'(.+)-([0-9a-f]{16})', rel.name)
        if not match:
            continue
        package, active_hash = match.group(1), match.group(2)
        profile = rel.parent.parent
        prefix = unit_dir + '/lib-'
        lib_names = [
            name[len(prefix):]
            for name in files
            if name.startswith(prefix)
            and '/' not in name[len(prefix):]
            and not name.endswith('.json')
            and (profile / 'deps' / (name[len(prefix):] + '.d')).as_posix() in files
        ]
        if not lib_names:
            continue
        fp_root = _cache_path(target, rel.parent.as_posix())
        if not fp_root.exists():
            continue
        if not fp_root.is_dir():
            raise ValueError('cache overlaps a non-directory Cargo path: ' + rel.parent.as_posix())
        deps_root = _cache_path(target, (profile / 'deps').as_posix())
        if deps_root.exists() and not deps_root.is_dir():
            raise ValueError('cache overlaps a non-directory Cargo path: ' + (profile / 'deps').as_posix())
        deps_names = [p.name for p in deps_root.iterdir()] if deps_root.is_dir() else []
        for candidate in fp_root.iterdir():
            cand_rel = (rel.parent / candidate.name).as_posix()
            if cand_rel in unit_root_set or not re.fullmatch(re.escape(package) + r'-[0-9a-f]{16}', candidate.name):
                continue
            cand_path = _cache_path(target, cand_rel)
            if not cand_path.is_dir():
                continue
            cand_hash = candidate.name.rsplit('-', 1)[-1]
            if cand_hash == active_hash:
                continue
            for lib_name in lib_names:
                if not _cache_path(target, cand_rel + '/lib-' + lib_name).exists():
                    continue
                hashed_re = re.compile(r'(?:lib)?' + re.escape(lib_name) + '-' + cand_hash + r'(?:\..+)?')
                if not any(hashed_re.fullmatch(dep_name) for dep_name in deps_names):
                    _cache_walk(cand_path)
                    stale.append(cand_rel)
                    break
    return sorted(set(stale))


def cache_restore(root, cache, maximum=8 * 1024 ** 3, *, consume_source=False, unrelated_members=None):
    started = time.monotonic()
    report = dict(restored=False)
    written = False
    unit_roots = ()
    try:
        root = root.resolve()
        target = (root / 'target').resolve()
        cache = _cache_location(cache, root, target)
        manifest = json.loads(_cache_path(cache, 'manifest.json').read_text())
        if (manifest['schema_version'] != CACHE_SCHEMA or manifest['checkout'] != str(root)
                or manifest['target'] != str(target)):
            raise ValueError('cache checkout, target or schema mismatch')
        files, directories, inputs = manifest['files'], manifest['directories'], manifest['inputs']
        if not all(isinstance(value, dict) and value for value in (files, directories, inputs)):
            raise ValueError('cache manifest requires complete file, directory and source maps')
        actual, _ = _cache_walk(cache)
        if set(actual) != {'manifest.json', *('target/' + name for name in files)}:
            raise ValueError('cache payload is incomplete or has extra files')
        current = _cache_inputs(root)
        now = time.time_ns()
        for metadata in [*files.values(), *directories.values(), *inputs.values()]:
            if (not isinstance(metadata, dict) or type(metadata['mtime_ns']) is not int or not 0 < metadata['mtime_ns'] < now
                    or type(metadata['mode']) is not int or metadata['mode'] & ~0o777):
                raise ValueError('invalid cache timestamp or mode')
        for metadata in [*files.values(), *inputs.values()]:
            if (type(metadata['bytes']) is not int or metadata['bytes'] < 0
                    or not isinstance(metadata['sha256'], str) or not re.fullmatch('[0-9a-f]{64}', metadata['sha256'])):
                raise ValueError('invalid cache file length or checksum')
        unit_roots = tuple(sorted(
            name for name in directories
            if not any(parent.as_posix() in directories for parent in Path(name).parents if parent != Path('.'))
        ))
        for name in unit_roots:
            rel = Path(name)
            if rel.parent.name not in ('.fingerprint', 'build') or not re.fullmatch(r'.+-[0-9a-f]{16}', rel.name):
                raise ValueError('unsupported cache unit directory: ' + name)
        refresh, input_directories = _cache_input_refresh(
            root, inputs, current, manifest.get('input_owners'), report, unrelated_members)
        if not 0 < sum(item['bytes'] for item in files.values()) <= maximum:
            raise ValueError('cache payload exceeds budget or is empty')
        source_paths = {}
        for name, metadata in files.items():
            path = _cache_path(cache / 'target', name)
            info = path.stat()
            if info.st_size != metadata['bytes'] or stat.S_IMODE(info.st_mode) != metadata['mode']:
                raise ValueError('cache payload checksum, size or mode mismatch: ' + name)
            source_paths[name] = path
        payload_digests = _digest_pairs(source_paths.items())
        checked_parents = set()
        replaced_outputs = 0
        for name, metadata in files.items():
            if payload_digests[name] != metadata['sha256']:
                raise ValueError('cache payload checksum, size or mode mismatch: ' + name)
            for parent in Path(name).parents:
                if parent == Path('.') or parent.as_posix() in checked_parents:
                    continue
                checked_parents.add(parent.as_posix())
                parent_dest = _cache_path(target, parent.as_posix())
                if parent_dest.exists() and not parent_dest.is_dir():
                    raise ValueError('cache overlaps a non-directory Cargo path: ' + parent.as_posix())
            destination = _cache_path(target, name)
            if destination.exists():
                if not destination.is_file():
                    raise ValueError('cache overlaps a non-file Cargo output: ' + name)
                replaced_outputs += 1
        for name, metadata in directories.items():
            path = _cache_path(cache / 'target', name)
            if not path.is_dir() or stat.S_IMODE(path.stat().st_mode) != metadata['mode']:
                raise ValueError('missing cache unit directory or directory mode mismatch')
            for parent in Path(name).parents:
                if parent == Path('.') or parent.as_posix() in checked_parents:
                    continue
                checked_parents.add(parent.as_posix())
                parent_dest = _cache_path(target, parent.as_posix())
                if parent_dest.exists() and not parent_dest.is_dir():
                    raise ValueError('cache overlaps a non-directory Cargo path: ' + parent.as_posix())
            destination = _cache_path(target, name)
            if destination.exists() and not destination.is_dir():
                raise ValueError('cache overlaps a non-directory Cargo unit: ' + name)
        overlapping_unit_roots = []
        for name in unit_roots:
            destination = _cache_path(target, name)
            if destination.exists():
                _cache_walk(destination)
                overlapping_unit_roots.append(name)
        stale_unhashed_roots = _stale_unhashed_library_fingerprints(target, files, unit_roots)
        replaced_roots = tuple(Path(name) for name in (*overlapping_unit_roots, *stale_unhashed_roots))
        max_existing_target_mtime_ns = 0
        if target.exists():
            existing_target_files, _ = _cache_walk(target)
            max_existing_target_mtime_ns = max(
                (
                    info.st_mtime_ns
                    for rel, info in existing_target_files.items()
                    if rel not in files and not any(Path(rel).is_relative_to(root_rel) for root_rel in replaced_roots)
                ),
                default=0,
            )
            if max_existing_target_mtime_ns >= time.time_ns():
                raise ValueError('existing Cargo target contains future timestamp')
        min_ws_output_mtime_ns = min(item['mtime_ns'] for item in (*files.values(), *directories.values()))
        if max_existing_target_mtime_ns >= min_ws_output_mtime_ns:
            max_unchanged_input_mtime_ns = max(
                (
                    meta['mtime_ns']
                    for name in current
                    if name not in refresh
                    and (meta := inputs.get(name)) is not None
                    and all(current[name][key] == meta[key] for key in ('bytes', 'mode', 'sha256'))
                ),
                default=0,
            )
            unique_ws_mtimes = sorted({item['mtime_ns'] for item in (*files.values(), *directories.values())})
            base_ns = max(max_existing_target_mtime_ns, max_unchanged_input_mtime_ns) + 1_000
            remap = {old_ns: base_ns + idx * 1_000 for idx, old_ns in enumerate(unique_ws_mtimes)}
            max_rebased_ns = base_ns + len(unique_ws_mtimes) * 1_000
            restore_files = {name: {**meta, 'mtime_ns': remap[meta['mtime_ns']]} for name, meta in files.items()}
            restore_directories = {
                name: {**meta, 'mtime_ns': remap[meta['mtime_ns']]} for name, meta in directories.items()
            }
            rebased_outputs = len(restore_files)
        else:
            restore_files, restore_directories, max_rebased_ns, rebased_outputs = files, directories, 0, 0
        written = True
        for name in [*overlapping_unit_roots, *stale_unhashed_roots]:
            shutil.rmtree(_cache_path(target, name))
        _cache_copy(cache / 'target', target, restore_files, restore_directories, consume_source=consume_source)
        changed = matched = refreshed = 0
        # Validation rejects future metadata; this stamp is strictly newer than
        # every restored Cargo freshness reference, including build-script runs.
        stamp = time.time_ns()
        while stamp <= max_rebased_ns:
            time.sleep(0.001)
            stamp = time.time_ns()
        for name in current:
            metadata = inputs.get(name)
            same = metadata is not None and all(
                current[name][key] == metadata[key] for key in ('bytes', 'mode', 'sha256'))
            changed += not same
            matched += same
            dirty = not same or name in refresh
            refreshed += dirty
            path = _cache_path(root, name)
            value = stamp if dirty else metadata['mtime_ns']
            os.utime(path, ns=(value, value))
        # A removed input stays absent. Stamp surviving parent directories so
        # rerun-if-changed directory observers see removals as well as additions.
        for directory in input_directories:
            path = root if directory == Path('.') else _cache_path(root, directory.as_posix())
            if path.is_dir():
                os.utime(path, ns=(stamp, stamp))
        report.update(restored=True, changed_inputs=changed, matched_inputs=matched,
                      refreshed_inputs=refreshed, replaced_outputs=replaced_outputs,
                      replaced_unit_directories=len(overlapping_unit_roots) + len(stale_unhashed_roots),
                      rebased_outputs=rebased_outputs,
                      raw_bytes=sum(item['bytes'] for item in files.values()))
    except (OSError, ValueError, KeyError, TypeError) as error:
        if written:
            for name in files:
                try:
                    _cache_path(target, name).unlink(missing_ok=True)
                except (OSError, ValueError):
                    pass
            for name in unit_roots:
                try:
                    unit_dir = _cache_path(target, name)
                    if unit_dir.is_dir():
                        shutil.rmtree(unit_dir)
                except (OSError, ValueError):
                    pass
        report['reason'] = str(error)
    finally:
        report['elapsed_seconds'] = round(time.monotonic() - started, 3)
    return report


def validate_artifact_manifest(manifest, suite=None, shard=None, plan=None, ordinary_partition=None):
    validate_plan_identity(plan)
    complete_bundle_scope(manifest)
    if manifest.get('ordinary_partition') != ordinary_partition:
        raise ValueError('artifact ordinary partition mismatch')
    if ordinary_partition is not None:
        if suite != 'ordinary' or shard is not None or manifest.get('scope') != 'ordinary':
            raise ValueError('ordinary partition requires ordinary execution')
        ordinary_partition_targets(plan, ordinary_partition)
    if manifest.get('execution_plan') != fast_plan(plan):
        raise ValueError('artifact execution plan mismatch')
    if manifest.get('scope') in ('formal', 'storage') and (
            type(manifest.get('schema_version')) is not int or manifest['schema_version'] != 2):
        raise ValueError('expected schema 2 ' + manifest['scope'] + ' artifact')
    config = formal_configuration()
    expected = dict(tested_sha=output(['git', 'rev-parse', 'HEAD']),
                    source_sha=os.environ.get('SOURCE_SHA', output(['git', 'rev-parse', 'HEAD'])),
                    producer_run_id=os.environ.get('GITHUB_RUN_ID', 'local'), checkout=str(ROOT),
                    config_sha256=digest(CONFIG),
                    formal_authority_sha256=formal_authority_digest(),
                    rust_toolchain=os.environ.get('RUST_TOOLCHAIN', 'local'),
                    runner_image=os.environ.get('ImageOS', sys.platform))
    for key, value in expected.items():
        if manifest.get(key) != value:
            raise ValueError(f'artifact identity mismatch: {key}')
    # Reject foreign authority before inspecting any executable or worker role.
    validate_ordinary_selection(manifest)
    included = set(manifest.get('included_binaries', manifest['binaries']))
    if suite or shard:
        selection = {'shard': shard} if shard else {'suite': suite}
        if manifest.get('selection') not in (None, selection):
            raise ValueError('artifact selection mismatch')
        required = dependency_closure(manifest, config, suite, shard)
        if not required <= included or (manifest.get('selection') and required != included):
            raise ValueError('artifact executable closure mismatch')
        included = required
    return included


def restore_cargo_executables(bundle, selected):
    # env!(CARGO_BIN_EXE_*) embeds Cargo's original absolute path. Separate
    # Viewer builds can reuse that path with different features. PRE2 uses
    # the sealed bundle directly, so the integration harness owns the path.
    companions = {Path(entry['original_executable']) for name, entry in selected.items()
                  if name.startswith('required-executable-') and not entry['test']}
    for name, entry in selected.items():
        original = Path(entry['original_executable'])
        if name in ('viewer', 'default-production-viewer') and original in companions:
            continue
        if not entry['test'] and original.is_relative_to(ROOT / 'target'):
            original.parent.mkdir(parents=True, exist_ok=True)
            if not original.exists() or digest(original) != entry['sha256']:
                shutil.copy2(bundle / entry['path'], original)


def load(bundle, suite=None, shard=None, plan=None, ordinary_partition=None,
         ordinary_artifact_partition=None, *, diagnostic_delivery=False):
    require_worker_declaration()
    raw = (bundle / 'manifest.json').read_bytes()
    manifest = json.loads(raw)
    included = validate_artifact_manifest(manifest, suite, shard, plan, ordinary_partition)
    receipts = [bundle / name for name in ORDINARY_DELIVERY_RECEIPTS]
    if ordinary_artifact_partition is not None:
        if suite != 'ordinary' or shard is not None or ordinary_partition is not None:
            raise ValueError('artifact delivery requires its ordinary native owner')
        layout, _ = ordinary_delivery_layout(manifest, plan, diagnostic_delivery)
        if ordinary_artifact_partition not in layout or ordinary_artifact_partition == 'common':
            raise ValueError('unknown ordinary delivery partition')
        for path, owner in zip(receipts, ('common', ordinary_artifact_partition)):
            check_delivery_receipt(json.loads(path.read_bytes()), raw, owner, layout[owner], diagnostic_delivery)
        included = set(layout['common']) | set(layout[ordinary_artifact_partition])
    elif diagnostic_delivery or any(path.exists() for path in receipts):
        raise ValueError('ordinary delivery material requires an explicit native owner')
    selected = {name: manifest['binaries'][name] for name in sorted(included)}
    for name, entry in selected.items():
        path = checked_file(bundle, entry['path'], entry['sha256'])
        if not os.access(path, os.X_OK):
            raise ValueError('missing, invalid or corrupt executable')
        if manifest.get('schema_version') == 2:
            # Execution capability controls scheduling, never profile identity.
            # Original Formal bundles also used opt0; old opt2 must not be
            # accepted by stripping or changing the execution-version marker.
            validate_profile(name, entry, manifest.get('scope'))
    restore_cargo_executables(bundle, selected)
    for name, sha in manifest['libraries'].items():
        path = bundle / name
        if not path.resolve().is_relative_to(bundle.resolve()) or digest(path) != sha:
            raise ValueError('invalid dynamic library')
    env = dict(os.environ)
    env.pop(_WASM_WORKER_ENV, None)
    for variable in provider_artifact.VARIABLES:
        env.pop(variable, None)
    if 'deferred_host_docker_wasm_fixtures' in manifest:
        raise ValueError('cannot execute bundle with unmerged deferred_host_docker_wasm_fixtures')
    if preview_provider_required(manifest):
        env.update(provider_artifact.validate(ROOT, bundle, manifest.get('preview_provider'), manifest))
    elif 'preview_provider' in manifest:
        raise ValueError('unexpected provider material outside expanded ordinary execution')
    if BuiltinTestArtifact.required(manifest):
        env.update(BuiltinTestArtifact.environment(ROOT, bundle, manifest.get('builtin_test_resources'), manifest))
    elif 'builtin_test_resources' in manifest:
        raise ValueError('unexpected builtin test resources')
    env['LD_LIBRARY_PATH'] = str(bundle / 'lib') + os.pathsep + env.get('LD_LIBRARY_PATH', '')
    for variable, logical in {
        'PRE2_VIEWER_BINARY': 'viewer', 'OASIS7_CHAIN_RUNTIME_BIN': 'runtime',
        'OASIS7_FORMAL_ENDPOINT_TEST_BIN': 'endpoint',
        'OASIS7_NODE_LIFECYCLE_TEST_BIN': 'runtime-tests',
        'OASIS7_FORMAL_NODE_TEST_BIN': 'runtime',
        _WASM_WORKER_ENV: _WASM_WORKER_LOGICAL,
    }.items():
        if logical in selected:
            env[variable] = str(bundle / selected[logical]['path'])
    # Validate actual downloaded harnesses; the manifest alone is not coverage proof.
    listed = inventory_pairs(
        [(logical, bundle / binary['path']) for logical, binary in selected.items() if binary['test']],
        env=env,
    )
    for logical, (tests, ignored_tests) in listed.items():
        if tests != selected[logical]['tests'] or ignored_tests != selected[logical]['ignored_tests']:
            raise ValueError('downloaded test inventory mismatch')
    config = formal_configuration()
    if manifest.get('scope') != 'ordinary' and resolve_suites(config, manifest['binaries']) != manifest['suites']:
        raise ValueError('suite inventory mismatch')
    if manifest.get('scope') != 'ordinary' and manifest.get('schema_version') == 2:
        resolve_shards(config, manifest['suites'])
    return manifest, env


def native_cpu_budget():
    try:
        cpus = max(1, len(os.sched_getaffinity(0)))
    except (AttributeError, OSError):
        cpus = max(1, os.cpu_count() or 1)
    # Hosted Linux exposes its current container quota here. An unreadable or
    # unlimited quota retains affinity; a fractional CPU still needs one worker.
    try:
        fields = Path('/sys/fs/cgroup/cpu.max').read_text().split()
    except OSError:
        fields = None
    if fields is not None:
        try:
            quota, period = fields
            period = int(period)
            limit = None if quota == 'max' else int(quota)
            if period <= 0 or (limit is not None and limit <= 0):
                raise ValueError()
        except ValueError as error:
            raise ValueError('invalid visible CPU quota') from error
        return cpus if limit is None else min(cpus, max(1, limit // period))
    for directory in ('cpu', 'cpu,cpuacct'):
        root = Path('/sys/fs/cgroup') / directory
        try:
            quota = (root / 'cpu.cfs_quota_us').read_text()
            period = (root / 'cpu.cfs_period_us').read_text()
        except OSError:
            continue
        try:
            quota, period = int(quota), int(period)
            if period <= 0 or quota == 0 or quota < -1:
                raise ValueError()
        except ValueError as error:
            raise ValueError('invalid visible CPU quota') from error
        return cpus if quota == -1 else min(cpus, max(1, quota // period))
    return cpus


def formal_parallel_cases(config):
    """Only trusted exact identities can spend less than the whole CPU budget."""
    policy = config.get('parallel_cases', {})
    if not isinstance(policy, dict):
        raise ValueError('invalid Formal parallel case policy')
    result = {}
    for binary, cases in policy.items():
        if not isinstance(binary, str) or not binary or not isinstance(cases, dict):
            raise ValueError('invalid Formal parallel case owner')
        for name, weight in cases.items():
            if (not isinstance(name, str) or not name or any(character in name for character in '\r\n\0')
                    or type(weight) is not int or weight not in (1, 2)):
                raise ValueError('invalid Formal parallel case weight or identity')
            result[(binary, name)] = weight
    return result


def execute_inline_jobs(jobs, results, *, formal=False, shard=None, ordinary_partition=None, artifact_partition=False):
    """Run complete validated jobs, with one receipt and owner per child."""
    from ci_process_runner import run
    cpus = native_cpu_budget()
    workers = min(4 if formal else 2 if (ordinary_partition in (None, 'all') or artifact_partition) else 1, cpus, len(jobs))
    threads = 1 if formal else max(1, cpus // workers)
    # An existing lower limit remains useful; never multiply libtest's normal
    # CPU-sized pool by the number of concurrently running harnesses.
    for job in jobs:
        configured = job['env'].get('RUST_TEST_THREADS')
        if configured is not None:
            try:
                requested = int(configured)
            except ValueError as error:
                raise ValueError('invalid RUST_TEST_THREADS') from error
            if requested < 1:
                raise ValueError('invalid RUST_TEST_THREADS')
            threads = min(threads, requested)
    stop = threading.Event()
    interrupted = []
    handlers = {}
    failures, recorded = [], set()
    next_job = 0
    weights = [min(cpus, job.get('cpu_weight', cpus)) if formal else
               cpus if job.get('exclusive') else threads for job in jobs]
    if any(type(weight) is not int or weight < 1 for weight in weights):
        raise ValueError('invalid execution CPU weight')
    results.parent.mkdir(parents=True, exist_ok=True)
    label = 'formal' if formal else 'ordinary'
    prefix = 'formal_execution=' if formal else 'native_execution='
    print(prefix + json.dumps(dict(mode='bounded-cases' if formal else 'inline', partition=ordinary_partition, workers=workers,
          cpu_budget=cpus, test_threads=threads, selected=len(jobs), weights=weights)), flush=True)

    def interrupt(signum, frame):
        interrupted.append(signum)
        stop.set()

    def invoke(index, receipt):
        job = jobs[index]
        if stop.is_set():
            raise InterruptedError('cancelled before starting harness')
        env = dict(job['env'], RUST_TEST_THREADS=str(1 if job.get('exclusive') else threads))
        run_kwargs = dict(expected_count=job['count'], cancellation_event=stop)
        if 'timeout_seconds' in job:
            run_kwargs['timeout_seconds'] = job['timeout_seconds']
        result = run(job['command'], job['cwd'], env, job['suite'], job['name'],
                     receipt, **run_kwargs)
        if not result.get('passed'):
            stop.set()
        return result

    def collect(index, future, receipt):
        # A worker return or exit alone cannot stand in for completed execution.
        result = future.result()
        if receipt.stat().st_size > 1024 * 1024:
            raise ValueError('oversized harness result')
        lines = receipt.read_text().splitlines()
        if len(lines) != 1:
            raise ValueError('missing or duplicate harness result')
        record = json.loads(lines[0])
        job = jobs[index]
        if (record != result or record.get('suite') != job['suite']
                or record.get('test_name') != job['name']
                or (job['count'] is not None and type(record.get('expected_count')) is not int)
                or record['expected_count'] != job['count']
                or type(record.get('passed')) is not bool):
            raise ValueError('harness result identity mismatch')
        if record['passed'] and (record.get('exit_code') != 0 or record.get('count_ok') is not True
                or record.get('timeout') is not False or record.get('cancelled') is not False
                or record.get('cleanup_result') != 'clean' or record.get('leaked_processes') is not False
                or record.get('output_read_error') is not None or record.get('log_complete') is False):
            raise ValueError('harness result reports success without clean complete execution')
        if formal:
            record = dict(record, binary=job.get('binary'))
            if shard:
                record['shard'] = shard
        with results.open('a') as stream:
            stream.write(json.dumps(record) + '\n')
        recorded.add(index)
        if not record['passed']:
            failures.append(job['name'])
            stop.set()

    try:
        if threading.current_thread() is threading.main_thread():
            for signum in (signal.SIGTERM, signal.SIGINT):
                handlers[signum] = signal.signal(signum, interrupt)
        with tempfile.TemporaryDirectory(prefix='oasis7-ci-native-results-') as temporary:
            with ThreadPoolExecutor(max_workers=workers) as pool:
                pending = {}
                try:
                    while pending or (next_job < len(jobs) and not stop.is_set()):
                        while next_job < len(jobs) and len(pending) < workers and not stop.is_set():
                            used = sum(weights[index] for index, _ in pending.values())
                            if used + weights[next_job] > cpus:
                                break
                            receipt = Path(temporary) / (str(next_job) + '.jsonl')
                            pending[pool.submit(invoke, next_job, receipt)] = (next_job, receipt)
                            next_job += 1
                        if not pending:
                            break
                        done, _ = wait(pending, timeout=0.1, return_when=FIRST_COMPLETED)
                        for future in done:
                            index, receipt = pending.pop(future)
                            try:
                                collect(index, future, receipt)
                            except BaseException as error:
                                # SystemExit(0), a missing receipt, and a reader
                                # failure must all remain failed executions.
                                failures.append(jobs[index]['name'] + ': ' + type(error).__name__ + ': ' + str(error))
                                stop.set()
                finally:
                    # Unexpected supervisor errors must also stop active
                    # children before the pool waits for their cleanup.
                    stop.set()
    finally:
        for signum, handler in handlers.items():
            signal.signal(signum, handler)
    complete = recorded == set(range(len(jobs)))
    print(prefix + json.dumps(dict(mode='bounded-cases' if formal else 'inline', partition=ordinary_partition, selected=len(jobs),
          started=next_job, recorded=len(recorded), failures=failures,
          interrupted=interrupted, complete=complete)), flush=True)
    if failures or interrupted or not complete:
        raise RuntimeError(f'{label} failed; see {results}')


def ordinary_entries(manifest):
    plan = fast_plan(manifest.get('execution_plan'))
    deferred = (resolve_ordinary_execution_contract(plan)['deferred_cases']
                if plan and 'ordinary_execution_contract' in plan
                else plan.get('formal_deferred_ordinary_cases', {}) if plan else {})
    # Prefixes identify a particular feature variant. Full profiles keep every
    # original required case and add the fast variant's complete module contract.
    targets = ordinary_fast_targets(plan)
    prefix_targets = {(target['package'], target['target_kind'], target['target_name'], prefix + str(index)): target
                      for prefix, inventory in (('required-fast-', targets),
                                                ('required-full-fast-', ordinary_full_fast_targets(plan)))
                      for index, target in enumerate(inventory or []) if 'case_prefixes' in target}
    entries = []
    for name, binary in manifest['binaries'].items():
        if not binary['ordinary']:
            continue
        ordinary = set(binary['tests']) - set(binary['ignored_tests'])
        runtime_library = ((binary.get('package'), binary.get('target_kind'), binary.get('target')) ==
                           (_PRIMARY_RUNTIME_PACKAGE, ['lib'], _PRIMARY_RUNTIME_PACKAGE))
        deferred_cases = set(deferred.get(name, ()))
        if targets is not None and runtime_library:
            # A bounded fast build has a generated logical name, but it still
            # owns the canonical runtime library's full-profile-only cases.
            deferred_cases.update(deferred.get('runtime-tests', ()))
        excluded = ordinary.intersection(deferred_cases)
        if excluded and not runtime_library:
            raise ValueError('deferred Formal case has a different target identity')
        kinds = binary.get('target_kind', [])
        target = prefix_targets.get((binary.get('package'), kinds[0], binary.get('target'),
                                     binary.get('variant'))) if len(kinds) == 1 else None
        selected = target_case_inventory(target, ordinary - excluded) if target is not None else ordinary - excluded
        if ordinary - excluded:
            entry = dict(binary=name, batch=True)
            if excluded:
                entry['skip'] = sorted(excluded)
            remainder = ordinary - excluded - selected
            if remainder:
                entry['skip_exact'] = sorted(remainder)
            entries.append(entry)
    for owner, pattern in snapshot_regressions(manifest):
        if owner not in manifest['binaries']:
            raise ValueError('missing default-feature snapshot harness: ' + owner)
        binary = manifest['binaries'][owner]
        names = [name for name in binary['tests'] if pattern in name and name not in binary['ignored_tests']]
        if not names:
            raise ValueError('missing snapshot regression: ' + pattern)
        entries.append(dict(binary=owner, filter=pattern, count=len(names)))
    return entries


def ordinary_artifact_entries(manifest, plan, partition):
    fast_plan(plan)
    if plan.get('ordinary_artifact_partition_version') not in (1, 2) or partition not in ordinary_partitions(plan):
        raise ValueError('unknown complete ordinary artifact partition')
    if plan['ordinary_artifact_partition_version'] == 2:
        return targeted_ordinary_artifact_entries(manifest, partition, plan=plan)
    buckets = {name: [] for name in ORDINARY_ARTIFACT_PARTITIONS}
    entries = ordinary_entries(manifest)
    identities = [(entry['binary'], entry.get('filter')) for entry in entries]
    if len(identities) != len(set(identities)):
        raise ValueError('duplicate ordinary execution item')
    integration_index = 0
    for entry in sorted(entries, key=lambda item: (item['binary'], item.get('filter', ''))):
        binary = manifest['binaries'][entry['binary']]
        owner = 'integrations-' + str(integration_index % 2)
        if entry.get('batch') and binary['target_kind'] == ['lib']:
            owner = 'component-libs'
            if (binary.get('variant') == 'required'
                    and binary['package'] == binary['target'] == _PRIMARY_RUNTIME_PACKAGE):
                owner = 'runtime'
        else:
            integration_index += 1
        buckets[owner].append(entry)
    if sum(map(len, buckets.values())) != len(entries):
        raise ValueError('incomplete ordinary artifact partition inventory')
    return buckets[partition]


ORDINARY_EXCLUSIVE_RUNTIME_CASES = frozenset(
    'execution_bridge_real_tests::real_execution_bridge::driver::bft_execution::v2::'
    'formal_read::tests::header_certificate_v3_tests::node_execution_tests::'
    'node_network_tests::membership_cases::' + name
    for name in (
        'wire3_membership_actual_world_noise_follower_installs_at_h_plus_two',
        'wire3_membership_confirmation_proposal_timeout_recovers_after_original_governance_commit',
        'rotation_cases::bootstrap_rotation_live_cases::'
        'wire3_four_live_bootstrap_nodes_install_new_key_and_require_its_quorum_vote',
    )
)


def expand_ordinary_batches(entries, binaries, *, exclusive_cases=None,
                            package=_PRIMARY_RUNTIME_PACKAGE, exclusive_worker=True, costs=None, plan=None):
    """Isolate exact cases without changing coverage or partition ownership."""
    if exclusive_cases is None:
        exclusive_cases = ORDINARY_EXCLUSIVE_RUNTIME_CASES
    expanded = []
    for entry in entries:
        binary = binaries[entry['binary']]
        skipped = set(entry.get('skip', ())) | set(entry.get('skip_exact', ()))
        tests = set(binary['tests']) - set(binary['ignored_tests']) - skipped
        exclusive = sorted(tests & exclusive_cases) if (
            entry.get('batch') and binary.get('target_kind') == ['lib']
            and binary.get('package') == binary.get('target') == package) else []
        if not exclusive:
            expanded.append(entry)
            continue
        # Exact skips and exact singleton jobs partition this same validated
        # nonignored inventory, even when another test contains a whole name.
        estimates = {}
        if costs and 'estimated_ms' in entry:
            for variant in _ordinary_cost_variants(binary.get('variant'), full_tier=_is_full_tier_ordinary_binary(binary, plan)):
                for name in exclusive:
                    key = (package, 'lib', package, variant, 'exact', name)
                    if key in costs:
                        estimates.setdefault(name, costs[key])
        if tests - set(exclusive):
            if estimates:
                entry = dict(entry, estimated_ms=max(0, entry['estimated_ms'] - sum(estimates.values())))
            expanded.append(dict(entry, skip_exact=sorted(set(entry.get('skip_exact', ())) | set(exclusive)),
                                 count=len(tests) - len(exclusive)))
        for name in exclusive:
            single = dict(binary=entry['binary'], name=name, ignored=False, exclusive=exclusive_worker)
            if name in estimates:
                single['estimated_ms'] = estimates[name]
            expanded.append(single)
    return expanded


def targeted_ordinary_split_entries(manifest, effective_plan, entries, owners):
    """Use the same authorized shared harnesses for partitioning and delivery."""
    universal_sharding = (isinstance(effective_plan, dict)
                          and effective_plan.get('ordinary_universal_sharding_version') == 1)

    def behavior_count(entry):
        binary = manifest['binaries'][entry['binary']]
        return len(set(binary['tests']) - set(binary['ignored_tests'])
                   - set(entry.get('skip', ())) - set(entry.get('skip_exact', ())))

    runtime = [entry for entry in entries if entry.get('batch') and (
        manifest['binaries'][entry['binary']].get('package'),
        manifest['binaries'][entry['binary']].get('target'),
        manifest['binaries'][entry['binary']].get('target_kind'),
        manifest['binaries'][entry['binary']].get('variant')) == (
            _PRIMARY_RUNTIME_PACKAGE, _PRIMARY_RUNTIME_PACKAGE, ['lib'], 'required')]
    splittable_packages = set(_SPLITTABLE_LIB_PACKAGES)
    if universal_sharding and isinstance(effective_plan, dict) and 'ordinary_execution_contract' in effective_plan:
        splittable_packages.update(resolve_ordinary_execution_contract(effective_plan)['logical_harness_aliases'])
    parent = None
    split_entries = []
    if len(runtime) == 1:
        parent = runtime[0]
        split_entries.append(parent)
    elif len(runtime) > 1 or not universal_sharding:
        raise ValueError('targeted ordinary partitions require one complete runtime library')
    if universal_sharding:
        for entry in entries:
            if entry in split_entries or not entry.get('batch'):
                continue
            b = manifest['binaries'][entry['binary']]
            if (b.get('package') in splittable_packages and b.get('target_kind') == ['lib']
                    and b.get('variant') == 'required' and behavior_count(entry) >= len(owners)):
                split_entries.append(entry)
                if parent is None:
                    parent = entry
    if parent is None and len(entries) < len(owners):
        batch_candidates = [entry for entry in entries if entry.get('batch')]
        if not batch_candidates:
            raise ValueError('targeted ordinary partitions have fewer harnesses than shards and no batch target')
        parent = max(batch_candidates, key=lambda item: (behavior_count(item), item['binary']))
        split_entries.append(parent)
    return split_entries


def ordinary_environment_requirements(manifest, plan, entries, owners):
    """Match the trusted environment classification to actual Cargo harness identities."""
    if not isinstance(plan, dict) or 'ordinary_environment_placement' not in plan:
        return None
    raw = plan['ordinary_environment_placement']
    if (not isinstance(raw, dict) or set(raw) != {'version', 'targets'}
            or type(raw['version']) is not int or raw['version'] != 1
            or plan.get('scope') != 'targeted'
            or plan.get('execution_profile') not in ('pr-fast', 'main-fast')
            or plan.get('ordinary_universal_sharding_version') != 1
            or plan.get('ordinary_artifact_delivery_version') != 2
            or not isinstance(raw['targets'], list) or not raw['targets']):
        raise ValueError('invalid ordinary environment placement contract')
    contract = resolve_ordinary_execution_contract(plan)
    host_parts = set(contract.get('host_docker_partitions', ()))
    if not host_parts <= set(owners):
        raise ValueError('invalid environment host partitions')
    expected = {}
    for row in raw['targets']:
        if (not isinstance(row, dict)
                or set(row) != {'package', 'target_kind', 'target_name', 'variant',
                                'features', 'requires_host'}
                or any(not isinstance(row[key], str) or not row[key]
                       for key in ('package', 'target_kind', 'target_name', 'variant'))
                or not isinstance(row['features'], list)
                or any(not isinstance(feature, str) or not feature for feature in row['features'])
                or row['features'] != sorted(set(row['features']))
                or type(row['requires_host']) is not bool):
            raise ValueError('invalid environment target classification')
        ident = tuple(row[key] for key in ('package', 'target_kind', 'target_name', 'variant'))
        if ident in expected:
            raise ValueError('duplicate environment target classification')
        expected[ident] = row
    registered = plan.get('ordinary_host_docker_targets',
                          _DEFAULT_SCOPE_CONFIG.get('ordinary_host_docker_targets', ()))
    known_host = {(row['package'], row['target_kind'], row['target_name']) for row in registered}
    observed, requirements = set(), {}
    for name in sorted({entry['binary'] for entry in entries}):
        binary = manifest['binaries'][name]
        kinds, features = binary.get('target_kind'), binary.get('features')
        if (not isinstance(kinds, list) or len(kinds) != 1
                or not isinstance(features, list) or any(not isinstance(f, str) for f in features)):
            raise ValueError('unproven Cargo environment identity')
        ident = (binary.get('package'), kinds[0], binary.get('target'), binary.get('variant'))
        row = expected.get(ident)
        if row is None or ident in observed or sorted(features) != row['features']:
            raise ValueError('environment classification differs from Cargo artifact')
        caps = _DEFAULT_CAPS.get(ident[0], {})
        if ((ident[:3] in known_host
                or (caps.get('full_tier_requires_host_docker') is True
                    and 'test_tier_full' in features)) and not row['requires_host']):
            raise ValueError('environment classification contradicts known Docker requirement')
        observed.add(ident)
        requirements[name] = row['requires_host']
    if observed != set(expected) or (any(requirements.values()) and not host_parts):
        raise ValueError('incomplete or unplaceable environment inventory')
    return requirements


def ordinary_environment_lanes(plan, owners, requirements, name):
    if requirements is None:
        return tuple(owners)
    host = set(resolve_ordinary_execution_contract(plan).get('host_docker_partitions', ()))
    if requirements[name]:
        return tuple(owner for owner in owners if owner in host)
    return tuple(owner for owner in owners if owner not in host) or tuple(owners)


def targeted_ordinary_artifact_entries(manifest, partition, plan=None):
    """Partition real runtime cases or multi-harness packages, retaining every complete harness."""
    effective_plan = manifest.get('execution_plan') if plan is None else plan
    universal_sharding = (isinstance(effective_plan, dict)
                          and effective_plan.get('ordinary_universal_sharding_version') == 1)
    owners = tuple(native_ordinary_partitions(effective_plan))
    if owners not in (COMPACT_TARGETED_ORDINARY_ARTIFACT_PARTITIONS[1:], TARGETED_ORDINARY_ARTIFACT_PARTITIONS[1:]):
        raise ValueError('unsupported targeted ordinary native owners')
    entries = expand_ordinary_batches(ordinary_entries(manifest), manifest['binaries'])
    environment = ordinary_environment_requirements(manifest, effective_plan, entries, owners)

    def behavior_count(entry):
        target = manifest['binaries'][entry['binary']]
        tests = set(target['tests']) - set(target['ignored_tests'])
        if entry.get('batch'):
            return len(tests - set(entry.get('skip', ())) - set(entry.get('skip_exact', ())))
        if 'filter' in entry:
            return sum(entry['filter'] in name for name in tests)
        return 1

    split_entries = targeted_ordinary_split_entries(manifest, effective_plan, entries, owners)
    parent = split_entries[0] if split_entries else None

    profile = (effective_plan or {}).get('ordinary_harness_costs')
    if profile is None:
        profile = manifest.get('execution_plan', {}).get('ordinary_harness_costs')
    costs = {}
    if profile is not None:
        validate_ordinary_harness_costs(profile)
        costs = {tuple(row[key] for key in ('package', 'target_kind', 'target_name', 'variant', 'mode', 'selector')):
                 row['elapsed_ms'] for row in profile['harnesses']}

    cases = set()
    selected = {owner: set() for owner in owners}
    buckets = {owner: [] for owner in owners}
    loads = {owner: 0 for owner in owners}
    counts = {owner: 0 for owner in owners}

    split_ids = {id(e) for e in split_entries}
    remaining = [entry for entry in entries if id(entry) not in split_ids]
    identities = [(entry['binary'], entry.get('filter'), entry.get('name')) for entry in remaining]
    if len(identities) != len(set(identities)):
        raise ValueError('duplicate ordinary execution item')

    def cost_identity(entry, *, variant=None):
        target = manifest['binaries'][entry['binary']]
        return (target['package'], '-'.join(target['target_kind']), target['target'],
                target['variant'] if variant is None else variant,
                'batch' if entry.get('batch') else 'filter' if 'filter' in entry else 'exact',
                '' if entry.get('batch') else entry.get('filter', entry.get('name', '')))

    def matched_cost(entry):
        target = manifest['binaries'][entry['binary']]
        full_tier = _is_full_tier_ordinary_binary(target, effective_plan)
        for cand_var in _ordinary_cost_variants(target['variant'], full_tier=full_tier):
            ident = cost_identity(entry, variant=cand_var)
            if ident in costs:
                return costs[ident]
        return None

    def weight(entry):
        if profile is None:
            return behavior_count(entry)
        found = matched_cost(entry)
        return found if found is not None else profile['fallback_ms']

    # Only ownership and ordering change. Unknown items still execute completely
    # with a positive estimate; case counts and elapsed milliseconds never mix.
    host_docker_targets = (effective_plan.get('ordinary_host_docker_targets')
                           if isinstance(effective_plan, dict) and 'ordinary_host_docker_targets' in effective_plan
                           else None)
    if host_docker_targets is None:
        scope_file = ROOT / 'scripts/ci-required-scope.json'
        if scope_file.is_file():
            try:
                loaded_scope = json.loads(scope_file.read_text(encoding='utf-8'))
                if isinstance(loaded_scope, dict) and 'ordinary_host_docker_targets' in loaded_scope:
                    host_docker_targets = loaded_scope['ordinary_host_docker_targets']
            except (OSError, ValueError, TypeError):
                host_docker_targets = None
    if host_docker_targets is None:
        host_docker_targets = _DEFAULT_SCOPE_CONFIG.get('ordinary_host_docker_targets', ())
    host_docker_identities = {
        (row['package'], row['target_kind'], row['target_name'])
        for row in (host_docker_targets or ())
        if isinstance(row, dict) and isinstance(row.get('package'), str)
        and isinstance(row.get('target_kind'), str) and isinstance(row.get('target_name'), str)
    }
    pinned_owner = None
    if host_docker_identities:
        contract = (resolve_ordinary_execution_contract(effective_plan)
                    if isinstance(effective_plan, dict) and 'ordinary_execution_contract' in effective_plan
                    else {})
        host_parts = [p for p in (contract.get('host_docker_partitions') or ()) if p in owners]
        pinned_owner = host_parts[0] if host_parts else ('native-0' if 'native-0' in owners else owners[0])

    def is_host_docker_entry(entry):
        if environment is not None or not host_docker_identities:
            return False
        target = manifest['binaries'][entry['binary']]
        return (target.get('package'), '-'.join(target.get('target_kind') or ()), target.get('target')) in host_docker_identities

    ordered_remaining = sorted(remaining, key=lambda item: (
        -weight(item), item['binary'], item.get('filter', ''), item.get('name', '')))
    pinned_entries = [entry for entry in ordered_remaining if is_host_docker_entry(entry)]
    lpt_entries = [entry for entry in ordered_remaining if not is_host_docker_entry(entry)]
    # Pre-credit pinned host-Docker entries before splittable --lib placement so
    # cumulative LPT never stacks the heaviest --lib cases on top of pinned work.
    pinned_counts = []
    for entry in pinned_entries:
        count = behavior_count(entry)
        if count < 1:
            raise ValueError('empty ordinary execution item')
        pinned_counts.append((entry, count))
        loads[pinned_owner] += weight(entry)

    for split_entry in split_entries:
        binary = manifest['binaries'][split_entry['binary']]
        eligible = ordinary_environment_lanes(effective_plan, owners, environment, split_entry['binary'])
        if len(binary['tests']) != len(set(binary['tests'])):
            raise ValueError('duplicate runtime case inventory')
        skipped = set(split_entry.get('skip', ())) | set(split_entry.get('skip_exact', ()))
        entry_cases = set(binary['tests']) - set(binary['ignored_tests']) - skipped
        if len(entry_cases) < len(eligible):
            raise ValueError('targeted ordinary runtime partitions must each execute behavior tests')
        # Hash ordering avoids clustering names from one module deterministically.
        ordered = sorted(entry_cases, key=lambda name: (hashlib.sha256(name.encode()).digest(), name))
        full_tier = _is_full_tier_ordinary_binary(binary, effective_plan)
        cand_variants = _ordinary_cost_variants(binary['variant'], full_tier=full_tier)
        base_prefix = (binary['package'], '-'.join(binary['target_kind']), binary['target'])
        batch_ms = 0
        for cand_var in cand_variants:
            ident = (*base_prefix, cand_var, 'batch', '')
            if ident in costs:
                batch_ms = costs[ident]
                break
        exact_case_costs = {}
        filter_map = {}
        for cand_var in reversed(cand_variants):
            target_prefix = (*base_prefix, cand_var)
            for (pkg, kind, tgt, var, mode, selector), ms in costs.items():
                if (pkg, kind, tgt, var) != target_prefix:
                    continue
                if mode == 'exact':
                    exact_case_costs[selector] = ms
                elif mode == 'filter':
                    filter_map[selector] = ms
        filter_case_costs = sorted(filter_map.items(), key=lambda item: (-len(item[0]), item[0]))
        matched_filters = {}
        filter_counts = {}
        for case_name in ordered:
            if case_name in exact_case_costs:
                continue
            for prefix, ms in filter_case_costs:
                if case_name.startswith(prefix):
                    matched_filters[case_name] = (prefix, ms)
                    filter_counts[prefix] = filter_counts.get(prefix, 0) + 1
                    break

        def case_cost(case_name):
            if case_name in exact_case_costs:
                return exact_case_costs[case_name]
            matched = matched_filters.get(case_name)
            if matched is not None:
                prefix, ms = matched
                return max(1, ms // filter_counts[prefix])
            return 0

        case_weights = {name: case_cost(name) for name in ordered}
        measured_total = sum(case_weights.values())
        # The required batch baseline predates the isolated cognition cases.
        # Charge them only when present. Full-tier totals already include them.
        if not full_tier and binary['package'] == SLOW_RUNTIME_PACKAGE:
            batch_ms += sum(case_weights[name] for name in entry_cases & SLOW_RUNTIME_CASES)
        residual_total = max(0, batch_ms - measured_total) if profile is not None else 0
        has_case_costs = any(case_weights.values())
        if has_case_costs:
            # Place heaviest known cases first using cumulative shard loads across
            # pinned items and prior --lib targets so heavy cases never stack on native-0.
            owner_lists = {owner: [] for owner in eligible}
            owner_loads = {owner: 0 for owner in eligible}
            heavy = sorted((name for name in ordered if case_weights[name] > 0),
                           key=lambda name: (-case_weights[name], hashlib.sha256(name.encode()).digest(), name))
            light = [name for name in ordered if case_weights[name] == 0]
            for name in heavy:
                target_owner = min(eligible, key=lambda o: (loads[o] + owner_loads[o], len(owner_lists[o]), eligible.index(o)))
                owner_lists[target_owner].append(name)
                owner_loads[target_owner] += case_weights[name]
            # Include the residual share in placement, so a long singleton
            # does not also inherit an equal share of the unmeasured work.
            light_counts = dict.fromkeys(eligible, 0)
            def projected(owner):
                total = (loads[owner] + owner_loads[owner]) * len(light) + light_counts[owner] * residual_total
                return (total, len(owner_lists[owner]), eligible.index(owner))

            for name in light:
                target_owner = min(eligible, key=projected)
                owner_lists[target_owner].append(name)
                light_counts[target_owner] += 1
            while any(not owner_lists[o] for o in eligible):
                empty_owner = next(o for o in eligible if not owner_lists[o])
                donor = max(
                    (o for o in eligible if len(owner_lists[o]) > 1),
                    key=lambda o: (len(owner_lists[o]), -(loads[o] + owner_loads[o]), -eligible.index(o)),
                )
                moved = owner_lists[donor].pop()
                owner_lists[empty_owner].append(moved)
                owner_loads[donor] -= case_weights[moved]
                owner_loads[empty_owner] += case_weights[moved]
            entry_selected = {owner: set(owner_lists[owner]) for owner in eligible}
        else:
            owner_lists = {owner: ordered[index::len(eligible)] for index, owner in enumerate(eligible)}
            owner_loads = {owner: 0 for owner in eligible}
            entry_selected = {owner: set(owner_lists[owner]) for owner in eligible}
        if (set.union(*entry_selected.values()) != entry_cases
                or sum(map(len, entry_selected.values())) != len(entry_cases)
                or any(not names for names in entry_selected.values())):
            raise ValueError('incomplete or overlapping runtime case partitions')
        light_set = {name for name in ordered if case_weights[name] == 0}
        owner_residuals = {owner: 0 for owner in eligible}
        if residual_total > 0:
            denom = len(light_set) if light_set else len(entry_cases)
            cum_count = 0
            prev_share = 0
            for owner in eligible:
                cnt = len(entry_selected[owner] & light_set) if light_set else len(entry_selected[owner])
                cum_count += cnt
                next_share = round(residual_total * cum_count / denom)
                owner_residuals[owner] = next_share - prev_share
                prev_share = next_share
        sub_batch = universal_sharding and len(entry_cases) >= 2 * len(eligible)
        for index, owner in enumerate(eligible):
            names = entry_selected[owner]
            shard_res = owner_residuals[owner]
            if sub_batch and len(names) >= 2:
                owner_ordered = owner_lists[owner]
                if has_case_costs:
                    sub_lists = ([], [])
                    sub_loads = [0, 0]
                    sub_heavy = sorted((name for name in owner_ordered if case_weights[name] > 0),
                                       key=lambda name: (-case_weights[name], hashlib.sha256(name.encode()).digest(), name))
                    sub_light = [name for name in owner_ordered if case_weights[name] == 0]
                    for name in sub_heavy:
                        sub_idx = min((0, 1), key=lambda i: (sub_loads[i], len(sub_lists[i]), i))
                        sub_lists[sub_idx].append(name)
                        sub_loads[sub_idx] += case_weights[name]
                    for name in sub_light:
                        sub_idx = min((0, 1), key=lambda i: (len(sub_lists[i]), sub_loads[i], i))
                        sub_lists[sub_idx].append(name)
                    halves = (set(sub_lists[0]), set(sub_lists[1]))
                else:
                    sub_loads = [0, 0]
                    halves = (set(owner_ordered[0::2]), set(owner_ordered[1::2]))
                res0 = shard_res // 2
                sub_est = (sub_loads[0] + res0, sub_loads[1] + (shard_res - res0))
                buckets[owner].extend(
                    dict(split_entry, skip_exact=sorted(set(split_entry.get('skip_exact', ())) | (entry_cases - half)),
                         count=len(half), batch_label=f"{split_entry['binary']}[{sub_index}/2]",
                         estimated_ms=sub_est[sub_index])
                    for sub_index, half in enumerate(halves)
                )
            else:
                buckets[owner].append(
                    dict(split_entry, skip_exact=sorted(set(split_entry.get('skip_exact', ())) | (entry_cases - names)),
                         count=len(names), estimated_ms=owner_loads[owner] + shard_res)
                )
            if profile is not None:
                loads[owner] += owner_loads[owner] + shard_res
            elif split_entry is parent:
                loads[owner] += len(names)
            counts[owner] += len(names)
        if split_entry is parent:
            cases = entry_cases
            selected = {owner: entry_selected.get(owner, set()) for owner in owners}

    sliced_counts = {owner: len(buckets[owner]) for owner in owners}
    for entry, count in pinned_counts:
        buckets[pinned_owner].append(dict(entry, estimated_ms=weight(entry)) if profile is not None else entry)
        counts[pinned_owner] += count
    # Keep the existing executor LPT and constrain only the eligible lanes.
    # The trusted plan supplies classifications; the executor never imports the planner.
    for entry in lpt_entries:
        count = behavior_count(entry)
        if count < 1:
            raise ValueError('empty ordinary execution item')
        eligible = ordinary_environment_lanes(effective_plan, owners, environment, entry['binary'])
        if not eligible:
            raise ValueError('ordinary execution item has no eligible environment lane')
        item_weight = weight(entry)
        # For nearly tied lanes prefer fewer whole harnesses. Keep the
        # tolerance below one second so large items still follow LPT.
        floor = min(loads[name] for name in eligible)
        tied = [name for name in eligible if loads[name] - floor < 1000] if profile else []
        owner = min(tied or eligible, key=lambda name: (
            len(buckets[name]) - sliced_counts[name] if tied else 0, loads[name], name))
        buckets[owner].append(dict(entry, estimated_ms=item_weight) if profile is not None else entry)
        loads[owner] += item_weight
        counts[owner] += count
    if sum(len(buckets[owner]) - sliced_counts[owner] for owner in owners) != len(remaining):
        raise ValueError('incomplete ordinary harness partition inventory')
    if any(not buckets[owner] for owner in owners):
        raise ValueError('targeted ordinary partitions must each execute behavior tests')
    if partition == 'controls':
        return []
    if partition not in buckets:
        raise ValueError('unknown targeted ordinary artifact partition')
    complete_slice = buckets[partition][sliced_counts[partition]:]
    estimate = {} if profile is None else dict(
        harness_estimated_ms=loads[partition], cost_evidence=profile['evidence'],
        cost_matched=sum(matched_cost(entry) is not None for entry in complete_slice),
        cost_fallback=sum(matched_cost(entry) is None for entry in complete_slice))
    print('ordinary_partition_inventory=' + json.dumps(dict(
        partition=partition, runtime_binary=parent['binary'] if parent is not None else None,
        runtime_count=len(selected[partition]), runtime_total=len(cases),
        runtime_inventory_sha256=hashlib.sha256('\n'.join(sorted(cases)).encode()).hexdigest(),
        runtime_selected_sha256=hashlib.sha256('\n'.join(sorted(selected[partition])).encode()).hexdigest(),
        complete_harnesses=[entry['binary'] for entry in complete_slice],
        expected_count=counts[partition], **estimate)), flush=True)
    return buckets[partition]


def audit_ordinary_partition_balance(manifest, plan=None):
    """Replay targeted v2 partition placement and return monotonic balance metrics."""
    effective_plan = manifest.get('execution_plan') if plan is None else plan
    owners = tuple(native_ordinary_partitions(effective_plan))
    loads = {}
    complete_counts = {}
    for owner in owners:
        buf = io.StringIO()
        from contextlib import redirect_stdout
        with redirect_stdout(buf):
            targeted_ordinary_artifact_entries(manifest, owner, plan=effective_plan)
        inv_lines = [line for line in buf.getvalue().splitlines() if line.startswith('ordinary_partition_inventory=')]
        inv = json.loads(inv_lines[-1].split('=', 1)[1])
        loads[owner] = inv.get('harness_estimated_ms', 0)
        complete_counts[owner] = len(inv.get('complete_harnesses', ()))
    min_load = min(loads.values()) if loads else 0
    max_load = max(loads.values()) if loads else 0
    return {
        'owners': list(owners),
        'loads_ms': loads,
        'complete_harness_counts': complete_counts,
        'skew_ratio': (max_load / max(1, min_load)) if loads else 1.0,
        'starved_owners': [o for o, c in complete_counts.items() if sum(complete_counts.values()) >= 4 * len(owners) and c == 0],
    }


def _ordinary_bundle_cost_lookup(plan, manifest):
    source = plan if isinstance(plan, dict) else manifest.get('execution_plan')
    profile = source.get('ordinary_harness_costs') if isinstance(source, dict) else None
    if profile is None:
        scope_file = ROOT / 'scripts/ci-required-scope.json'
        if scope_file.is_file():
            try:
                loaded = json.loads(scope_file.read_text())
                profile = loaded.get('ordinary_harness_costs') if isinstance(loaded, dict) else None
            except (OSError, ValueError, TypeError):
                profile = None
    if profile is None:
        return {}
    try:
        validate_ordinary_harness_costs(profile)
    except ValueError:
        return {}
    return {tuple(row[key] for key in ('package', 'target_kind', 'target_name', 'variant', 'mode', 'selector')):
            row['elapsed_ms'] for row in profile['harnesses']}


def ordinary_v1_job_sort_key(job, binaries):
    entry = job['_entry']
    binary = binaries.get(job.get('binary'), {})
    elapsed_ms = 0
    if (binary.get('variant') == 'required' and binary.get('target_kind') == ['test']
            and entry.get('batch') and not entry.get('skip') and not entry.get('skip_exact')):
        hints = _DEFAULT_CAPS.get(binary.get('package'), {}).get('ordinary_v1_harness_costs', {})
        hint = hints.get(binary.get('target'), {}) if isinstance(hints, dict) else {}
        observed = hint.get('elapsed_ms') if isinstance(hint, dict) else None
        if type(observed) is int and 0 < observed <= 3600000:
            elapsed_ms = observed
    # Unknown or partial harnesses retain the original stable count fallback.
    return (-elapsed_ms, -(job['count'] or 0))


# Isolate slow cases only after partition ownership and inventory validation.
SLOW_RUNTIME_PACKAGE = _DEFAULT_SCOPE_CONFIG.get('ordinary_runtime_observer_package')
SLOW_RUNTIME_CASES = frozenset((
    'tests::agent_cognition_commit_marker_work::'
    'paid_cold_receipt_membership_uses_native_markers_and_exact_signed_pairs',
    'world::cognition_expiry::continuation_writes::tests::'
    'continuation_writer_matches_hot_and_rejects_a_late_unfunded_write',
    'world::cognition_expiry::fields::tests::'
    'paid_expiry_pair_handles_pending_noop_and_saturated_tick_bounds',
    'world::cognition_expiry::fields::tests::'
    'paid_expiry_pair_matches_native_and_cannot_seal_a_partial_prefix',
    'world::cognition_expiry::fields::tests::'
    'paid_expiry_pair_rejects_forged_clock_and_stale_journal_guards',
    'world::cognition_expiry::scheduler_writes::tests::'
    'scheduler_expiry_publishes_exact_native_mixed_bucket_and_legacy_images',
    'world::cognition_expiry::scheduler_writes::tests::'
    'scheduler_expiry_publishes_positional_legacy_root_replacement_image',
    'world::cognition_orchestration::persisted_wake_authority::paid::tests::'
    'native_persisted_authority_duplicate_and_malformed_binding_diagnostics',
    'world::cognition_orchestration::persisted_wake_authority::paid::tests::'
    'native_persisted_authority_in_flight_only_original',
    'world::cognition_orchestration::persisted_wake_authority::paid::tests::'
    'native_persisted_authority_positional_scheduler_original',
    'world::cognition_orchestration::persisted_wake_authority::paid::tests::'
    'native_persisted_authority_rejects_stale_cancelled_foreign_and_wrong_parent_bindings',
    'world::cognition_orchestration::persisted_wake_authority::paid::tests::'
    'native_persisted_authority_uses_latest_paid_sources_and_old_diagnostics',
    'world::cognition_orchestration::persisted_wake_authority::paid::tests::'
    'native_persisted_authority_validates_whole_proof_ledger_bindings',
))
SLOW_RUNTIME_TIMEOUT_SECONDS = 1200
SLOW_RUNTIME_SCHEDULING_FLOOR_MS = 85_000


def execute(bundle, suite, results, shard=None, plan=None, ordinary_partition=None, *, parallel_ordinary=False):
    from ci_process_runner import run
    # An omitted partition retains the local full-bundle execution path.
    # Explicit hosted consumers still require a known native partition.
    artifact_partition = bool(suite == 'ordinary' and not shard and plan
                              and plan.get('ordinary_artifact_partition_version') in (1, 2)
                              and ordinary_partition is not None)
    if artifact_partition and (suite != 'ordinary' or shard
                               or ordinary_partition not in native_ordinary_partitions(plan)):
        raise ValueError('complete ordinary execution requires its native artifact partition')
    if artifact_partition and plan.get('ordinary_artifact_delivery_version') in (1, 2):
        manifest, env = load(bundle, suite, plan=plan, ordinary_artifact_partition=ordinary_partition)
    elif ordinary_partition is not None and not artifact_partition:
        manifest, env = load(bundle, suite if not shard else None, shard, plan, ordinary_partition=ordinary_partition)
    else:
        manifest, env = load(bundle, suite if not shard else None, shard, plan)
    if suite == 'ordinary' and not shard:
        entries = (ordinary_artifact_entries(manifest, plan, ordinary_partition)
                   if artifact_partition else ordinary_entries(manifest))
        if not (artifact_partition and plan['ordinary_artifact_partition_version'] == 2):
            entries = expand_ordinary_batches(entries, manifest['binaries'])
        if artifact_partition and ordinary_partition.startswith('native-'):
            entries = expand_ordinary_batches(entries, manifest['binaries'],
                                              exclusive_cases=SLOW_RUNTIME_CASES, package=SLOW_RUNTIME_PACKAGE,
                                              exclusive_worker=False, costs=_ordinary_bundle_cost_lookup(plan, manifest),
                                              plan=plan)
        # Original ordinary environment did not contain formal-process child paths.
        for variable in list(env):
            if variable.startswith('OASIS7_FORMAL_') or variable in ('OASIS7_CHAIN_RUNTIME_BIN', 'OASIS7_NODE_LIFECYCLE_TEST_BIN'):
                env.pop(variable)
    else:
        entries = selected_entries(manifest, formal_configuration(), suite if not shard else None, shard)
    if not entries:
        raise ValueError('selected test execution is empty')
    formal = manifest.get('scope') == 'formal' and manifest.get('formal_execution_version') == 1
    resources = formal_parallel_cases(formal_configuration()) if formal else {}
    inline = (suite == 'ordinary' and not shard and fast_plan(plan) is not None
              and plan.get('fast_execution_version') == 1)
    if inline:
        # All manifests and actual inventories have passed load() validation.
        # Start complete component libraries before short integration harnesses
        # so the latter do not delay the longest runners. Keep each target and
        # the original relative order within both kinds.
        entries.sort(key=lambda entry: manifest['binaries'][entry['binary']]['target_kind'] != ['lib'])
    jobs = []
    for entry in entries:
        logical_suite = entry.get('suite', suite)
        if 'script' in entry:
            # Shell case identities remain basenames in the trusted suite inventory.
            command = ['bash', str(ROOT / 'scripts' / 'tests' / entry['script'])]
            cwd, count = ROOT, None
            name = entry['script']
        else:
            binary = manifest['binaries'][entry['binary']]
            command = [str(bundle / binary['path'])]
            name = entry.get('batch_label', entry.get('name', entry['binary']))
            if entry.get('batch'):
                excluded = sorted(set(entry.get('skip', [])) | set(entry.get('skip_exact', [])))
                count = len(set(binary['tests']) - set(binary['ignored_tests']) - set(excluded))
                if excluded:
                    command.append('--exact')
                    for case in excluded:
                        command += ['--skip', case]
                    if entry.get('skip'):
                        print('ordinary_formal_deferred=' + json.dumps(dict(binary=entry['binary'],
                              cases=entry['skip'], reason='complete profiles only')), flush=True)
            elif 'filter' in entry:
                command.append(entry['filter'])
                name, count = entry['filter'], entry['count']
            else:
                command += ['--exact', name]
                if entry['ignored']:
                    command.append('--ignored')
                count = 1
            if logical_suite != 'ordinary':
                command += ['--test-threads=1', '--nocapture']
            elif entry.get('exclusive'):
                command += ['--test-threads=1']
            cwd = ROOT / binary['cwd']
        test_env = dict(env, CARGO_MANIFEST_DIR=str(cwd))
        effective_plan = plan if isinstance(plan, dict) else manifest.get('execution_plan')
        if (
            suite == 'ordinary'
            and not shard
            and isinstance(effective_plan, dict)
            and isinstance(effective_plan.get('execution_profile'), str)
            and effective_plan['execution_profile']
        ):
            test_env.setdefault('OASIS7_CI_PROFILE', effective_plan['execution_profile'])
        binary_meta = manifest['binaries'][entry['binary']] if 'binary' in entry else None
        harness_timeout = (
            ordinary_harness_timeout_seconds(
                plan, ordinary_partition or manifest.get('ordinary_partition'), binary_meta
            )
            if suite == 'ordinary' and not shard
            else FORMAL_PROCESS_HARNESS_TIMEOUT_SECONDS
            if formal or shard
            else DEFAULT_HARNESS_TIMEOUT_SECONDS
        )
        if (artifact_partition and ordinary_partition.startswith('native-')
                and harness_timeout == ORDINARY_FAST_NATIVE_HARNESS_TIMEOUT_SECONDS
                and entry.get('name') in SLOW_RUNTIME_CASES and not entry.get('ignored')
                and binary_meta.get('package') == SLOW_RUNTIME_PACKAGE and binary_meta.get('target_kind') == ['lib']):
            harness_timeout = SLOW_RUNTIME_TIMEOUT_SECONDS
        job = dict(command=command, cwd=cwd, env=test_env, suite=logical_suite,
                   name=name, count=count, binary=entry.get('binary'), _entry=entry)
        if harness_timeout != DEFAULT_HARNESS_TIMEOUT_SECONDS:
            job['timeout_seconds'] = harness_timeout
        if entry.get('exclusive'):
            job['exclusive'] = True
        if (entry.get('binary'), name) in resources:
            job['cpu_weight'] = resources[(entry['binary'], name)]
        jobs.append(job)
    parallel_bundle_ordinary = bool(
        parallel_ordinary and suite == 'ordinary' and not shard
        and not artifact_partition and not inline
        and os.environ.get('OASIS7_LOCAL_CHECK') != '1'
        and all('script' not in entry for entry in entries)
    )
    parallel_artifact_partition = artifact_partition and (
        plan.get('ordinary_artifact_partition_version') == 2
        or ordinary_partition in ('component-libs', 'integrations-0', 'integrations-1')
    )
    job_estimates = {}
    if parallel_bundle_ordinary:
        costs = _ordinary_bundle_cost_lookup(plan, manifest)
        def _job_sort_key(item):
            entry = item['_entry']
            binary = manifest['binaries'][entry['binary']]
            kinds = binary.get('target_kind') or ()
            full_tier = _is_full_tier_ordinary_binary(binary, plan)
            est = 0
            for cand_var in _ordinary_cost_variants(binary.get('variant'), full_tier=full_tier):
                identity = (binary.get('package'), '-'.join(kinds), binary.get('target'), cand_var,
                            'batch' if entry.get('batch') else 'filter' if 'filter' in entry else 'exact',
                            '' if entry.get('batch') else entry.get('filter', entry.get('name', '')))
                if identity in costs:
                    est = costs[identity]
                    break
            return (-est, -(item['count'] or 0), item['name'])
        jobs.sort(key=_job_sort_key)
    elif parallel_artifact_partition and plan.get('ordinary_artifact_partition_version') in (1, 2):
        if plan.get('ordinary_universal_sharding_version') == 1:
            costs = _ordinary_bundle_cost_lookup(plan, manifest)
            def _v2_job_sort_key(item):
                entry = item['_entry']
                binary = manifest['binaries'][entry['binary']]
                if type(entry.get('estimated_ms')) is int and entry['estimated_ms'] >= 0:
                    est_ms = entry['estimated_ms']
                else:
                    kinds = binary.get('target_kind') or ()
                    full_tier = _is_full_tier_ordinary_binary(binary, plan)
                    est_ms = 0
                    for cand_var in _ordinary_cost_variants(binary.get('variant'), full_tier=full_tier):
                        identity = (binary.get('package'), '-'.join(kinds), binary.get('target'), cand_var,
                                    'batch' if entry.get('batch') else 'filter' if 'filter' in entry else 'exact',
                                    '' if entry.get('batch') else entry.get('filter', entry.get('name', '')))
                        if identity in costs:
                            est_ms = costs[identity]
                            break
                    runtime_slice_ms = (
                        (item['count'] or 0) * 800
                        if entry.get('batch') and (
                            binary.get('package'), binary.get('target'), kinds, binary.get('variant')) == (
                                _PRIMARY_RUNTIME_PACKAGE, _PRIMARY_RUNTIME_PACKAGE, ['lib'], 'required')
                        else 0
                    )
                    est_ms = max(est_ms, runtime_slice_ms)
                job_estimates[item['name']] = est_ms
                sort_ms = (
                    max(est_ms, SLOW_RUNTIME_SCHEDULING_FLOOR_MS)
                    if (not entry.get('batch') and entry.get('name') in SLOW_RUNTIME_CASES
                        and binary.get('package') == SLOW_RUNTIME_PACKAGE
                        and binary.get('target_kind') == ['lib'])
                    else est_ms
                )
                return (
                    bool(item.get('exclusive')),
                    -sort_ms,
                    -(item['count'] or 0),
                    item['name'],
                )
            jobs.sort(key=_v2_job_sort_key)
        elif plan.get('ordinary_artifact_partition_version') == 1:
            # A long single-case harness must not trail behind fast large suites.
            jobs.sort(key=lambda item: ordinary_v1_job_sort_key(item, manifest['binaries']))
        else:
            jobs.sort(key=lambda item: -(item['count'] or 0))
    for item in jobs:
        item.pop('_entry', None)
    if formal or inline or parallel_artifact_partition or parallel_bundle_ordinary:
        import math as _math
        import time as _time
        results_offset = results.stat().st_size if results.is_file() else 0
        t0 = _time.monotonic()
        execute_inline_jobs(jobs, results, formal=formal, shard=shard,
                            ordinary_partition=manifest.get('ordinary_partition'),
                            artifact_partition=(parallel_artifact_partition or parallel_bundle_ordinary))
        wall_ms = round((_time.monotonic() - t0) * 1000)
        if parallel_artifact_partition and plan and plan.get('ordinary_artifact_partition_version') == 2 and job_estimates and results.is_file():
            try:
                actual_slot_ms = 0
                drifted = []
                with results.open('rb') as stream:
                    stream.seek(results_offset)
                    new_lines = stream.read().decode('utf-8', errors='replace').splitlines()
                for raw_line in new_lines:
                    if not raw_line.strip():
                        continue
                    rec = json.loads(raw_line)
                    if not isinstance(rec, dict):
                        continue
                    raw_elapsed = rec.get('elapsed_seconds')
                    if not isinstance(raw_elapsed, (int, float)) or isinstance(raw_elapsed, bool) or not _math.isfinite(raw_elapsed) or raw_elapsed < 0:
                        continue
                    act_ms = round(float(raw_elapsed) * 1000)
                    actual_slot_ms += act_ms
                    tname = rec.get('test_name')
                    est_ms = job_estimates.get(tname, 0) if isinstance(tname, str) else 0
                    if est_ms > 0 and abs(act_ms - est_ms) >= 30000 and (act_ms >= 2 * est_ms or act_ms * 3 <= est_ms):
                        drifted.append(dict(test_name=tname, estimated_ms=est_ms, actual_ms=act_ms,
                                            ratio=round(act_ms / est_ms, 2)))
                drifted.sort(key=lambda d: -abs(d['actual_ms'] - d['estimated_ms']))
                est_slot_ms = sum(job_estimates.values())
                print('ordinary_partition_telemetry=' + json.dumps(dict(
                    partition=ordinary_partition or manifest.get('ordinary_partition'),
                    wall_clock_ms=wall_ms,
                    estimated_slot_ms=est_slot_ms,
                    actual_slot_ms=actual_slot_ms,
                    slot_ratio=round(actual_slot_ms / max(1, est_slot_ms), 2),
                    drifted_harnesses=drifted[:8],
                )), flush=True)
            except (OSError, ValueError, TypeError):
                pass
        return
    failed = False
    for job in jobs:
        command, cwd, test_env = job['command'], job['cwd'], job['env']
        logical_suite, name, count = job['suite'], job['name'], job['count']
        timeout_kwargs = ({'timeout_seconds': job['timeout_seconds']}
                          if 'timeout_seconds' in job else {})
        if shard:
            # The generic runner owns cleanup and all result checks. Keep shard
            # metadata in this execution entry point, after its complete result.
            with tempfile.TemporaryDirectory(prefix='oasis7-ci-result-') as temporary:
                result = run(command, cwd, test_env, logical_suite, name,
                             Path(temporary) / 'result.jsonl', expected_count=count,
                             **timeout_kwargs)
            result = dict(result, shard=shard)
            results.parent.mkdir(parents=True, exist_ok=True)
            with results.open('a') as stream:
                stream.write(json.dumps(result) + '\n')
        else:
            result = run(command, cwd, test_env, logical_suite, name, results,
                         expected_count=count, **timeout_kwargs)
        failed |= not result['passed']
        if result['cleanup_result'] != 'clean':
            break
    if failed:
        raise RuntimeError(f'{shard or suite} failed; see {results}')


def main():
    global ROOT, CONFIG, FORMAL_AUTHORITY
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('action', choices=[
        'prepare-test-worker', 'warm-ordinary-dependencies', 'ordinary-image-preflight',
        'prepare-provider', 'build', 'build-ordinary-wasm-fixtures',
        'pack-ordinary-candidate-shard', 'wait-ordinary-candidate-shard', 'merge-ordinary-candidate',
        'merge-formal', 'run', 'pack', 'unpack-ordinary', 'shards', 'required-args',
        'cache-build', 'cache-budget', 'cache-stage', 'cache-restore'])
    parser.add_argument('--worker-env-file', type=Path)
    parser.add_argument('--worker-features', default='')
    parser.add_argument('--worker-default-features', action='store_true')
    parser.add_argument('--repo-root', type=Path, default=ROOT)
    parser.add_argument('--bundle', type=Path)
    parser.add_argument('--scope', choices=['all', 'formal', 'ordinary', 'storage', *FORMAL_COMPONENTS], default='all')
    parser.add_argument('--candidate-shard', choices=ORDINARY_CANDIDATE_SHARDS,
                        help='build a verified partial candidate shard for parallel ordinary builds')
    parser.add_argument('--shard-job-name', help='sibling candidate shard job name to await')
    parser.add_argument('--shard-artifact-name', help='sibling candidate shard artifact name to verify')
    parser.add_argument('--shard-artifact-prefix',
                        help='sibling candidate shard artifact prefix (without -<attempt>) to resolve across selective reruns')
    parser.add_argument('--expected-peer-attempt',
                        help='verified peer shard producer attempt number resolved by wait-ordinary-candidate-shard')
    parser.add_argument('--expected-workspace-attempt',
                        help='backward-compatible alias for --expected-peer-attempt')
    parser.add_argument('--wait-timeout-seconds', type=int, default=2700,
                        help='bounded timeout when awaiting sibling candidate shard completion')
    parser.add_argument('--debug-bundle', type=Path)
    parser.add_argument('--endpoint-bundle', type=Path)
    parser.add_argument('--suite', default='ordinary')
    parser.add_argument('--shard', choices=SHARDS)
    parser.add_argument('--split-formal', action='store_true')
    parser.add_argument('--split-ordinary', action='store_true')
    parser.add_argument('--common-archive', type=Path)
    parser.add_argument('--partition-archive', type=Path)
    parser.add_argument('--wasm-fixtures-archive', type=Path)
    parser.add_argument('--input-archive', type=Path)
    parser.add_argument('--output', type=Path)
    parser.add_argument('--github-output', type=Path)
    parser.add_argument('--max-bytes', type=int, default=8 * 1024 ** 3)
    parser.add_argument('--cache', type=Path)
    parser.add_argument('--cache-state', type=Path)
    parser.add_argument('--unit-profile-dir', type=Path, help='bounded ordinary Unit JSONL outside checkout')
    parser.add_argument('--unit-profile-timings', action='store_true', help='sample existing Cargo invocations via stable timing HTML')
    parser.add_argument('--build-diagnostics', type=Path, help='new directory for per-Cargo timing and resource reports')
    parser.add_argument('--measure-only', action='store_true')
    parser.add_argument('--results', type=Path)
    parser.add_argument('--plan', type=Path, help='the same trusted selection used by producer and consumers')
    parser.add_argument('--ordinary-partition', help='exact execution owner declared by the complete trusted plan')
    parser.add_argument('--parallel-ordinary', action='store_true', help='run prebuilt ordinary bundle harnesses with bounded pool')
    parser.add_argument('--defer-host-docker-wasm-fixtures', action='store_true',
                        help='build checker only and defer host-Docker WASM fixtures to build-ordinary-wasm-fixtures')
    parser.add_argument('--forbid-docker', action='store_true', help='verify non-root 1001:1001 isolation and Docker socket denial')
    parser.add_argument('--expected-selection-sha256', help='expected SHA-256 of --plan for candidate image preflight')
    parser.add_argument('--formal-config', type=Path, help='trusted baseline Formal minimum inventory')
    parser.add_argument('--phase', choices=['native', 'native-commands', 'wasm', 'wasm-group', 'packages', 'baseline-checks', 'clippy-group', 'distfs-clippy-group', 'distfs-clippy-commands', 'distfs-industry', 'partition'], default='native')
    args = parser.parse_args()
    ROOT = args.repo_root.resolve()
    CONFIG = ROOT / 'scripts/ci-formal-process-suites.json'
    FORMAL_AUTHORITY = args.formal_config.resolve() if args.formal_config else None
    if args.action == 'prepare-test-worker':
        if args.worker_env_file is None:
            parser.error('prepare-test-worker requires --worker-env-file')
        prepare_test_worker(args.worker_env_file, args.worker_features, args.worker_default_features)
        return
    plan = json.loads(args.plan.read_text()) if args.plan else None
    if args.plan is not None:
        # S5's public consumer boundary: an explicit trusted plan is never a
        # request for legacy/canonical local execution. No plan remains local.
        resolve_ordinary_execution_contract(plan)
        if fast_plan(plan) is None:
            raise ValueError('explicit execution plan must be versioned')
    if args.unit_profile_timings and args.unit_profile_dir is None:
        parser.error('--unit-profile-timings requires --unit-profile-dir')
    if args.unit_profile_dir is not None and (args.action != 'build' or args.scope != 'ordinary'):
        parser.error('--unit-profile-dir requires ordinary build')
    if args.candidate_shard is not None and (args.action != 'build' or args.scope != 'ordinary'):
        parser.error('--candidate-shard requires build --scope ordinary')
    if args.parallel_ordinary and (args.action != 'run' or args.suite != 'ordinary' or args.shard is not None):
        parser.error('--parallel-ordinary requires run --suite ordinary without --shard')
    if args.defer_host_docker_wasm_fixtures and args.action not in ('build', 'merge-ordinary-candidate'):
        parser.error('--defer-host-docker-wasm-fixtures requires build or merge-ordinary-candidate')
    if args.defer_host_docker_wasm_fixtures and args.candidate_shard is not None:
        parser.error('--defer-host-docker-wasm-fixtures cannot be combined with --candidate-shard')
    if args.wasm_fixtures_archive is not None and args.action != 'unpack-ordinary':
        parser.error('--wasm-fixtures-archive requires unpack-ordinary')
    if (args.forbid_docker or args.expected_selection_sha256 is not None) and args.action != 'ordinary-image-preflight':
        parser.error('--forbid-docker and --expected-selection-sha256 require ordinary-image-preflight')
    if args.expected_selection_sha256 is not None and not args.forbid_docker:
        parser.error('--expected-selection-sha256 requires --forbid-docker')
    if (args.shard_job_name is not None or args.shard_artifact_name is not None
            or args.shard_artifact_prefix is not None) and args.action != 'wait-ordinary-candidate-shard':
        parser.error('--shard-job-name and --shard-artifact-* require wait-ordinary-candidate-shard')
    if (args.expected_peer_attempt is not None or args.expected_workspace_attempt is not None) and args.action != 'merge-ordinary-candidate':
        parser.error('--expected-peer-attempt and --expected-workspace-attempt require merge-ordinary-candidate')
    if args.action == 'wait-ordinary-candidate-shard':
        if not args.shard_job_name or (bool(args.shard_artifact_name) == bool(args.shard_artifact_prefix)):
            parser.error(
                'wait-ordinary-candidate-shard requires --shard-job-name and '
                'exactly one of --shard-artifact-name or --shard-artifact-prefix'
            )
        wait_ordinary_candidate_shard(
            args.shard_job_name, args.shard_artifact_name,
            artifact_prefix=args.shard_artifact_prefix,
            github_output=args.github_output,
            timeout_seconds=args.wait_timeout_seconds,
        )
        return
    if args.action == 'warm-ordinary-dependencies':
        if not args.plan:
            parser.error('warm-ordinary-dependencies requires --plan')
        warm_ordinary_dependencies(plan)
        return
    if args.action == 'ordinary-image-preflight':
        report = ordinary_image_preflight()
        if args.forbid_docker:
            if args.plan is None or not args.expected_selection_sha256:
                raise ValueError('candidate ordinary image preflight requires --plan and --expected-selection-sha256')
            if (not re.fullmatch('[0-9a-f]{64}', args.expected_selection_sha256)
                    or hashlib.sha256(args.plan.read_bytes()).hexdigest() != args.expected_selection_sha256):
                raise ValueError('candidate ordinary selection digest mismatch')
            validate_plan_identity(plan)
            if not ordinary_build_image_eligible(plan):
                raise ValueError('candidate ordinary plan is not eligible for Docker-less image execution')
            report['candidate_isolation'] = ordinary_candidate_isolation_preflight()
        else:
            report['docker'] = ordinary_docker_preflight()
        print(json.dumps(report, sort_keys=True))
        return
    if (args.ordinary_partition is not None and args.action not in ('build', 'run', 'unpack-ordinary')
            and not (args.action == 'required-args' and args.phase == 'partition')):
        parser.error('--ordinary-partition requires build, run, or partition validation')
    if args.action == 'shards':
        print(json.dumps(formal_shards(plan)))
        return
    if args.action == 'required-args':
        validate_plan_identity(plan)
        if args.phase == 'partition':
            if args.ordinary_partition is None:
                parser.error('partition validation requires --ordinary-partition')
            if plan is not None and plan.get('ordinary_artifact_partition_version') in (1, 2):
                if args.ordinary_partition not in ordinary_partitions(plan):
                    raise ValueError('unknown complete ordinary artifact partition')
            else:
                ordinary_partition_targets(plan, args.ordinary_partition)
        elif args.phase == 'native-commands':
            print(json.dumps(required_native_commands(plan)))
        elif args.phase == 'distfs-clippy-commands':
            # Closed whitespace-free argv, parsed by shell with read -a, never eval.
            print('\n'.join(' '.join(cmd) for cmd in load_distfs_clippy_commands()))
        else:
            print('\n'.join(required_arguments(plan, args.phase)))
        return
    if args.measure_only and args.action != 'cache-stage':
        parser.error('--measure-only requires cache-stage')
    if args.action == 'cache-build':
        build_cache_dependencies(args.scope)
        return
    if args.action in ('cache-budget', 'cache-stage', 'cache-restore'):
        if args.action == 'cache-budget':
            report = cache_budget(ROOT / 'target', args.max_bytes)
        else:
            if not args.cache:
                parser.error('cache-stage and cache-restore require --cache')
            if args.action == 'cache-restore':
                report = cache_restore(ROOT, args.cache, args.max_bytes)
            else:
                if not args.cache_state:
                    parser.error('cache-stage requires --cache-state')
                try:
                    state = json.loads(args.cache_state.read_text())
                    if state['checkout'] != str(ROOT) or state['target'] != str((ROOT / 'target').resolve()):
                        raise ValueError('cache build state belongs to a different checkout or target')
                    report = cache_stage(state, args.cache, args.max_bytes, args.measure_only)
                except (OSError, ValueError, KeyError, TypeError) as error:
                    report = dict(save=False, reason=str(error))
        print('formal_workspace_cache=' + json.dumps(report))
        if args.github_output:
            with args.github_output.open('a') as stream:
                stream.write('save=' + str(report.get('save', False)).lower() + '\n')
        if os.environ.get('GITHUB_STEP_SUMMARY'):
            with Path(os.environ['GITHUB_STEP_SUMMARY']).open('a') as stream:
                stream.write('\n### Formal workspace cache: ' + args.action + '\n\n```json\n' + json.dumps(report, indent=2) + '\n```\n')
        return
    if args.action == 'build-ordinary-wasm-fixtures':
        if not args.plan or not args.output:
            parser.error('build-ordinary-wasm-fixtures requires --plan and --output')
        build_ordinary_wasm_fixtures(plan, args.output)
        return
    if not args.bundle:
        parser.error('--bundle is required for build, merge-formal, run and pack')
    if args.action == 'prepare-provider':
        if not args.output:
            parser.error('prepare-provider requires --output for its environment file')
        bundle = args.bundle.resolve()
        bundle.mkdir(parents=True, exist_ok=True)
        record = ProviderArtifact.build(ROOT, bundle, ProviderArtifact.identity(ROOT))
        (bundle / 'preview-provider.json').write_text(json.dumps(record) + '\n')
        environment = ProviderArtifact.validate(ROOT, bundle, record, ProviderArtifact.identity(ROOT))
        args.output.write_text(''.join('export ' + key + '=' + shlex.quote(value) + '\n' for key, value in environment.items()))
        args.output.chmod(0o600)
    elif args.action == 'build':
        profile_partition = args.ordinary_partition or (
            f'candidate-{args.candidate_shard}' if args.candidate_shard else None
        )
        profile = (UnitProfile.open(ROOT, args.unit_profile_dir, plan, profile_partition,
                                    timings=args.unit_profile_timings)
                   if args.unit_profile_dir is not None else None)
        success = False
        try:
            build(args.bundle.resolve(), args.scope, args.cache_state, plan, args.build_diagnostics,
                  args.ordinary_partition, defer_host_docker_wasm_fixtures=args.defer_host_docker_wasm_fixtures,
                  candidate_shard=args.candidate_shard,
                  **({'unit_profile': profile} if profile is not None else {}))
            success = True
        finally:
            if profile is not None:
                profile.close(success)
    elif args.action == 'pack-ordinary-candidate-shard':
        if not args.output:
            parser.error('pack-ordinary-candidate-shard requires --output')
        pack_ordinary_candidate_shard(args.bundle.resolve(), args.output, plan)
    elif args.action == 'merge-ordinary-candidate':
        if not args.input_archive:
            parser.error('merge-ordinary-candidate requires --input-archive')
        merge_ordinary_candidate_shards(
            args.bundle.resolve(), args.input_archive, plan,
            defer_host_docker_wasm_fixtures=args.defer_host_docker_wasm_fixtures,
            expected_peer_attempt=args.expected_peer_attempt,
            expected_workspace_attempt=args.expected_workspace_attempt,
        )
    elif args.action == 'merge-formal':
        if not args.debug_bundle or not args.endpoint_bundle:
            parser.error('merge-formal requires --debug-bundle and --endpoint-bundle')
        merge_formal(args.debug_bundle.resolve(), args.endpoint_bundle.resolve(), args.bundle.resolve(), plan)
    elif args.action == 'pack':
        if not args.output:
            parser.error('pack requires --output')
        if args.split_ordinary:
            if args.split_formal or args.shard or args.suite != 'ordinary':
                parser.error('--split-ordinary requires only the ordinary suite')
            pack_ordinary_delivery(args.bundle.resolve(), args.output, plan)
        elif args.split_formal:
            for shard in formal_shards(plan):
                pack(args.bundle.resolve(), args.output / (shard + '.tar.gz'), shard=shard, plan=plan)
        else:
            pack(args.bundle.resolve(), args.output, None if args.shard else args.suite, args.shard, plan)
    elif args.action == 'unpack-ordinary':
        if not args.common_archive or not args.partition_archive or not args.ordinary_partition:
            parser.error('unpack-ordinary requires common/partition archives and a native owner')
        unpack_ordinary_delivery(args.common_archive, args.partition_archive, args.bundle.resolve(), plan,
                                 args.ordinary_partition, wasm_fixtures_archive=args.wasm_fixtures_archive)
    else:
        execute(args.bundle.resolve(), args.suite, args.results or ROOT / 'output/formal-process/results.jsonl',
                args.shard, plan, args.ordinary_partition, parallel_ordinary=args.parallel_ordinary)


if __name__ == '__main__':
    main()
