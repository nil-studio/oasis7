#!/usr/bin/env python3
"""Select ordinary CI groups from Git data. No network, task state or candidate code execution."""
import argparse
from bisect import bisect_right
from contextvars import ContextVar
from difflib import SequenceMatcher
import fnmatch
import hashlib
import importlib.util
import json
import os
import posixpath
import re
import subprocess
import sys
try:
    import tomllib
except ModuleNotFoundError:
    raise SystemExit("Python 3.11 or newer is required; use scripts/plan-rust-required-scope.sh to discover it")
from pathlib import Path
from types import MappingProxyType

_CACHED_CI_ENGINE = None


def _load_sibling_ci_engine():
    """Bind sibling ci_engine by explicit non-symlink path without searching sys.path."""
    global _CACHED_CI_ENGINE
    if _CACHED_CI_ENGINE is not None:
        return _CACHED_CI_ENGINE
    self_path = Path(__file__)
    if self_path.is_symlink() or self_path.parent.is_symlink():
        raise ValueError('refusing symlinked planner or authority directory')
    engine_dir = self_path.parent / 'ci_engine'
    if not engine_dir.exists() and not engine_dir.is_symlink():
        raise ValueError(f'missing sibling ci_engine directory: {engine_dir}')
    if engine_dir.is_symlink() or not engine_dir.is_dir():
        raise ValueError('refusing symlinked or invalid sibling ci_engine directory')
    for dirpath, dirnames, filenames in os.walk(engine_dir, followlinks=False):
        cur = Path(dirpath)
        if cur.is_symlink() or any((cur / name).is_symlink() for name in (*dirnames, *filenames)):
            raise ValueError(f'refusing symlink inside sibling ci_engine: {cur}')
    init_file = engine_dir / '__init__.py'
    if not init_file.is_file():
        raise ValueError(f'sibling ci_engine missing __init__.py: {engine_dir}')
    pkg_name = '_oasis7_sibling_ci_engine'
    spec = importlib.util.spec_from_file_location(
        pkg_name, init_file, submodule_search_locations=[str(engine_dir.resolve())])
    module = importlib.util.module_from_spec(spec)
    sys.modules[pkg_name] = module
    spec.loader.exec_module(module)
    _CACHED_CI_ENGINE = module
    return module

def _load_default_scope_config():
    scope_path = Path(__file__).with_name('ci-required-scope.json')
    if scope_path.is_file() and not scope_path.is_symlink():
        try:
            loaded = json.loads(scope_path.read_text(encoding='utf-8'))
            if isinstance(loaded, dict):
                return loaded
        except (OSError, ValueError, UnicodeError):
            pass
    return {}


def _load_default_capabilities():
    caps = _DEFAULT_SCOPE_CONFIG.get('package_capabilities')
    return caps if isinstance(caps, dict) else None


def _caps_of(config):
    return config['package_capabilities'] if isinstance(config, dict) and isinstance(config.get('package_capabilities'), dict) else None


def _effective_caps(config):
    caps = _caps_of(config)
    return _DEFAULT_CAPS if caps is None else caps


def _ordinary_packages(config):
    caps = _caps_of(config)
    return list(_load_sibling_ci_engine().derive_ordinary_packages(caps)) if caps is not None else list((config or {}).get('oasis7_required_packages', ()))


def _required_wasm_packages(config):
    caps = _caps_of(config)
    return list(_load_sibling_ci_engine().derive_required_wasm_packages(caps)) if caps is not None else list((config or {}).get('oasis7_required_wasm_packages', ()))


def _support_profiles(config):
    caps = _caps_of(config)
    if caps is not None:
        return tuple(sorted(_load_sibling_ci_engine().derive_support_profiles(caps)))
    if SUPPORT_PROFILES:
        return SUPPORT_PROFILES
    ord_set = set((config or {}).get('oasis7_required_packages', ()))
    return tuple(sorted(p for p, gs in (config or {}).get('package_groups', {}).items()
                        if isinstance(gs, list) and 'workspace_support' in gs and p not in ord_set))


def _support_host_profiles(config):
    caps = _effective_caps(config)
    return _load_sibling_ci_engine().derive_support_host_profiles(caps) if caps is not None else WORKSPACE_SUPPORT_HOST_PROFILES


def _inline_partition_packages(config):
    caps = _caps_of(config)
    return _load_sibling_ci_engine().derive_inline_dedicated_packages(caps) if caps is not None else ORDINARY_PARTITION_PACKAGES


def _group_libraries(config):
    caps = _caps_of(config)
    return _load_sibling_ci_engine().derive_group_library_map(caps) if caps is not None else ORDINARY_GROUP_LIBRARIES


_DEFAULT_SCOPE_CONFIG = _load_default_scope_config()
_DEFAULT_CAPS = _load_default_capabilities()
_PIXEL_PLATFORM_PACKAGE = _DEFAULT_SCOPE_CONFIG.get('pixel_platform_package')
_ARTIFACT_CONSUMER_EXTRA_GROUPS = frozenset(_DEFAULT_SCOPE_CONFIG.get('artifact_consumer_extra_groups', ()))
_TARGETED_POLICY_REQUIRED_PACKAGES = _DEFAULT_SCOPE_CONFIG.get('targeted_policy_required_packages', {})

PLATFORM_GROUPS = ('windows_rollout', 'macos_package_contract', 'fleet_health')
EXECUTION_PROFILES = ('pr-fast', 'main-fast', 'periodic-full', 'candidate-full')
FAST_PLAN_VERSION = 1
LOCAL_INPUTS_VERSION = 1
_LOCAL_INPUT_TREES = ContextVar('local_input_trees', default=frozenset())
FAST_TEST_INVENTORY_VERSION = 1
FAST_EXECUTION_VERSION = 1
# These independent groups execute complete default-feature lib tests and
# Clippy in ci-tests.sh. Their targets are proof inputs, never duplicate builds
# in the ordinary inventory.
ORDINARY_GROUP_LIBRARIES = _load_sibling_ci_engine().derive_group_library_map(_DEFAULT_CAPS or {})
ORDINARY_MAIN_FAST_CACHE_WRITER_VERSION = 1
ORDINARY_PARTITION_VERSION = 1
ORDINARY_PARTITION_PACKAGES = _load_sibling_ci_engine().derive_inline_dedicated_packages(_DEFAULT_CAPS or {})
DISTFS_CLIPPY_CONTRACT_VERSION = 1
ARCHITECTURE_BUILD_POLICY_VERSION = 1
ARCHITECTURE_ARTIFACT_BUILD_POLICY_VERSION = 1
CHECK_INVENTORY_VERSION = 1
PYTHON_CONTROL_CONTRACT_VERSION = 1
ADDITIVE_GOVERNANCE_REGISTRATION_VERSION = 1
ORDINARY_DYNAMIC_PARTITION_VERSION = 1
ORDINARY_UNIVERSAL_SHARDING_VERSION = 1
ORDINARY_UNCONDITIONAL_TEST_POLICY_VERSION = 1
ORDINARY_REQUIRED_TIER_LOCK_VERSION = 1
_LEGACY_TEST_POLICY_EXCEPTION = (
    'test execution policy changed; full features and independent retirement review required'
)
REQUIRED_TIER_POLICY_EXCEPTION = (
    'test execution policy changed; required tier locked and architecture profile compile retained'
)
REQUIRED_TIER_DOWNGRADE_EXCEPTION = (
    'test execution policy downgraded required test to full tier; required tier locked, '
    'architecture full-tier compile check and independent retirement review required'
)
_STANDALONE_NON_ROOT_WORKSPACE_PREFIXES = (
    'tools/oasis7-ci/',
    'third_party/oasis7-ci/',
    'tools/oasis7-command-center/',
)
CONTRACT_JOB_CONSOLIDATION_VERSION = 5
CONTRACT_JOB_CONSOLIDATION_VERSIONS = (1, 2, 3, 4, 5, 6)
ORDINARY_SCOPE_CONFIG_SLICE_VERSION = 2
ORDINARY_SCOPE_CONFIG_SLICE_VERSIONS = (1, 2)
STANDALONE_CARGO_MANIFEST_SCOPE_VERSION = 1
WORKSPACE_MEMBER_CARGO_MANIFEST_SCOPE_VERSION = 3
WORKSPACE_MEMBER_CARGO_MANIFEST_SCOPE_VERSIONS = (1, 2, 3)
SCOPED_MEMBER_TARGET_CFGS = frozenset((
    'cfg(not(target_arch = "wasm32"))',
    'cfg(target_arch = "wasm32")',
    'cfg(unix)',
    'cfg(target_os = "linux")',
    'wasm32-unknown-unknown',
))
ORDINARY_CONTROLS_IN_RUST_BASELINE_VERSION = 1
SCOPED_PRODUCTION_CFG_VERSION = 1
MAIN_FAST_COALESCE_CONCURRENCY_VERSION = 1
WORKSPACE_SUPPORT_DIRECT_GATE_VERSION = 2
WORKSPACE_SUPPORT_DIRECT_GATE_VERSIONS = (1, 2, 3)
FLEET_HEALTH_SUBCONTRACTS_VERSION = 1
COMMAND_CENTER_OFFLINE_VERSION = 1
NATIVE_DOMAIN_CONSOLIDATION_VERSION = 1
FLEET_HEALTH_OSES = ('ubuntu-24.04', 'windows-2022', 'macos-15')
FLEET_HEALTH_CHECKS = ('fleet_script', 'hosted_access', 'macos_signer', 'host_cleanup')
FLEET_HEALTH_CHECK_OSES = {
    'fleet_script': FLEET_HEALTH_OSES,
    'hosted_access': FLEET_HEALTH_OSES,
    'macos_signer': ('macos-15',),
    'host_cleanup': ('ubuntu-24.04', 'macos-15'),
}
FLEET_HEALTH_PATH_SUBCONTRACTS = {
    'fleet_script': (
        'scripts/p2p-public-testnet-fleet-health*',
        'scripts/public-testnet-validator-triad-inventory.v1.json',
        'doc/p2p/blockchain/public-testnet-governed-bootstrap.runbook.md',
        'doc/testing/evidence/public-testnet-five-node-inventory-2026-06-23.md',
        'doc/testing/evidence/public-testnet-governed-bootstrap-validator-triad-registry-2026-09-15.json',
        'doc/testing/evidence/public-testnet-governed-bootstrap-validator-triad-bootstrap-peers-2026-09-15.txt',
    ),
    'macos_signer': (
        'scripts/ci-local-signer-tests.py',
        'scripts/local-signer/**',
        'crates/oasis7_local_signer/**',
        'crates/oasis7_signer_protocol/**',
        'crates/oasis7_context/**',
        'crates/oasis7_secure_envelope/**',
    ),
    'host_cleanup': (
        'scripts/resource-cleanup*',
        'scripts/new-task-worktree*',
    ),
}
FLEET_HEALTH_SIGNER_PACKAGES = frozenset(
    _DEFAULT_SCOPE_CONFIG.get('fleet_health_subcontract_packages', {}).get('macos_signer', ())
)
ORDINARY_SCOPE_SLICE_KEYS = frozenset((
    'ordinary_harness_costs',
    'ordinary_fast_targets',
    'ordinary_fast_rules',
    'ordinary_fast_component_rules',
    'ordinary_unit_test_targets',
    'ordinary_scale_contract',
    'formal_deferred_ordinary_cases',
))
FORBIDDEN_SCOPED_CONTROL_PATHS = frozenset((
    '.github/workflows/rust.yml',
    '.github/workflows/rust-full.yml',
    'scripts/ci-tests.sh',
    'scripts/ci-workspace-rustfmt.py',
    'scripts/ci-required-scope.json',
    'scripts/ci-formal-process-suites.json',
    'scripts/plan-rust-required-scope.sh',
))
FORBIDDEN_SCOPED_CONTROL_PREFIXES = (
    '.github/actions/setup-linux-mold/',
    '.github/actions/cache-permission-probe/',
)
ADDITIVE_GOVERNANCE_ALLOWED_GITHUB_PREFIXES = (
    '.github/workflows/codeql',
    '.github/ISSUE_TEMPLATE/',
    '.github/pull_request_template.md',
    '.github/instructions/',
)
FORMAL_SUITES = ('runtime-protocol', 'world-history', 'healthy-set', 'storage-recovery', 'lifecycle-cli')
SUPPORT_PROFILES = tuple(sorted(_load_sibling_ci_engine().derive_support_profiles(_DEFAULT_CAPS or {})))
# The distfs group runs these lib harnesses and the registered industry
# integration target with Cargo defaults on Ubuntu.
# This proves native target predicates only, never expanded feature activation.
# The net and node groups run their libs with Cargo defaults on Ubuntu.
# Keep synchronized with run_oasis7_distfs_tests/run_oasis7_net_tests/
# run_oasis7_node_tests and their
# rust.yml runners; this does not authorize package bins or optional features.
NATIVE_DEFAULT_TEST_PACKAGES = frozenset(
    _DEFAULT_SCOPE_CONFIG.get('native_default_test_packages', ())
)
CONTROL = ('Cargo.toml', 'Cargo.lock', '**/Cargo.toml', '**/Cargo.lock', '**/build.rs',
           '.cargo/**', 'rust-toolchain*', '.github/**', 'scripts/ci-*', 'scripts/build-*', '**/world/artifacts/**',
           'scripts/check-local.py', 'scripts/ci_engine/**', 'scripts/run-ci-authority-python.py',
           'scripts/plan-rust-required-scope*', 'scripts/ci_process_runner.py')

# Valid scoped Python test controls, not blanket/full-scope CONTROL triggers.
# Every destination is already registered in trusted policy (#7704/#7711).
SCOPED_PYTHON_TEST_DESTINATIONS = frozenset((
           'scripts/tests/ci-apt-dns.test.py',
           'scripts/tests/ci-apt-install.test.py',
           'scripts/ci-bin-ownership.test.py',
           'scripts/tests/ci-bin-ownership.test.py',
           'scripts/pr-review-threads.test.py',
           'scripts/tests/pr-review-threads.test.py',
           'scripts/tests/ci-browser-deps.test.py',
           'scripts/tests/ci-browser-offline-apt.test.py',
           'scripts/tests/ci-cache-archive.test.py',
           'scripts/tests/ci-cache-maintenance.test.py',
           'scripts/tests/ci-cache-policy.test.py',
           'scripts/tests/ci-cache-sdk.test.py',
           'scripts/tests/ci-contract-jobs.test.py',
           'scripts/tests/ci-python-control-contracts.test.py',
           'scripts/ci-ecs-cache.test.py',
           'scripts/tests/ci-ecs-cache.test.py',
           'scripts/tests/ci-engine-unit.test.py',
           'scripts/tests/ci-formal-process-build-bundles.test.py',
           'scripts/tests/ci-formal-process-distfs-and-private.test.py',
           'scripts/tests/ci-formal-process-ordinary-and-harnesses.test.py',
           'scripts/tests/ci-formal-process-ordinary-delivery.test.py',
           'scripts/tests/ci-formal-process-outputs-and-backpressure.test.py',
           'scripts/tests/ci-formal-process-parallel-native.test.py',
           'scripts/tests/ci-formal-process-partitions.test.py',
           'scripts/tests/ci-formal-process-process-part1.test.py',
           'scripts/tests/ci-formal-process-process-part2.test.py',
           'scripts/tests/ci-formal-process-real-components.test.py',
           'scripts/tests/ci-formal-process-targeted-artifact-process.test.py',
           'scripts/tests/ci-formal-process-workspace-cache.test.py',
           'scripts/tests/ci-formal-process.test.py',
           'scripts/tests/ci-full-result.test.py',
           'scripts/tests/ci-hosted-login-package.test.py',
           'scripts/tests/ci-image-cache.test.py',
           'scripts/tests/ci-linux-mold.test.py',
           'scripts/tests/ci-local-check-plan.test.py',
           'scripts/tests/ci-local-check.test.py',
           'scripts/tests/ci-local-signer-tests.test.py',
           'scripts/tests/ci-portable-cache-archive.test.py',
           'scripts/tests/ci-portable-cache-container-contract.test.py',
           'scripts/tests/ci-portable-cache-job.test.py',
           'scripts/tests/ci-postgres.test.py',
           'scripts/tests/ci-release-web-image.test.py',
           'scripts/tests/ci-required-result.test.py',
           'scripts/ci-rust-cache-admission.test.py',
           'scripts/tests/ci-rust-cache-admission.test.py',
           'scripts/tests/ci-rust-cache-build.test.py',
           'scripts/tests/ci-rust-cache-toolchains.test.py',
           'scripts/tests/ci-storage-acceptance.test.py',
           'scripts/tests/ci-storage-network.test.py',
           'scripts/tests/ci-support-profiles.test.py',
           'scripts/tests/ci-tool-cache.test.py',
           'scripts/tests/ci-trusted-full-provider.test.py',
           'scripts/tests/ci-worker-build.test.py',
           'scripts/tests/ci-workflow-cache-and-local-check.test.py',
           'scripts/tests/ci-workflow-core-part1.test.py',
           'scripts/tests/ci-workflow-core-part10.test.py',
           'scripts/tests/ci-workflow-core-part11.test.py',
           'scripts/tests/ci-workflow-core-part12.test.py',
           'scripts/tests/ci-workflow-core-part13.test.py',
           'scripts/tests/ci-workflow-core-part14.test.py',
           'scripts/tests/ci-workflow-core-part2.test.py',
           'scripts/tests/ci-workflow-core-part3.test.py',
           'scripts/tests/ci-workflow-core-part4.test.py',
           'scripts/tests/ci-workflow-core-part5.test.py',
           'scripts/tests/ci-workflow-core-part6.test.py',
           'scripts/tests/ci-workflow-core-part7.test.py',
           'scripts/tests/ci-workflow-core-part8.test.py',
           'scripts/tests/ci-workflow-core-part9.test.py',
           'scripts/tests/ci-workflow-delivery-and-capacity.test.py',
           'scripts/tests/ci-workflow-guards-and-timeouts.test.py',
           'scripts/tests/ci-workflow-package-runtime-container.test.py',
           'scripts/ci-workflow.test.py',
           'scripts/tests/ci-workflow.test.py',
           'scripts/tests/ci-workspace-cache.test.py',
           'scripts/tests/plan-rust-required-scope-cargo-and-cfg-misc.test.py',
           'scripts/tests/plan-rust-required-scope-custody-and-additive.test.py',
           'scripts/tests/plan-rust-required-scope-member-cargo-and-mounts.test.py',
           'scripts/tests/plan-rust-required-scope-native-contracts.test.py',
           'scripts/tests/plan-rust-required-scope-native-root-and-ordinary-proof.test.py',
           'scripts/tests/plan-rust-required-scope-private-and-expanded-native.test.py',
           'scripts/tests/plan-rust-required-scope-retired-and-viewer.test.py',
           'scripts/tests/plan-rust-required-scope-selection-part1.test.py',
           'scripts/tests/plan-rust-required-scope-selection-part2.test.py',
           'scripts/tests/plan-rust-required-scope-selection-part3.test.py',
           'scripts/tests/plan-rust-required-scope-selection-part4.test.py',
           'scripts/tests/plan-rust-required-scope-selection-part5.test.py',
           'scripts/tests/plan-rust-required-scope-selection-part6.test.py',
           'scripts/tests/plan-rust-required-scope-slice-and-cfg.test.py',
           'scripts/tests/plan-rust-required-scope-targeted-plans.test.py',
           'scripts/tests/plan-rust-required-scope-worker-local.test.py',
           'scripts/plan-rust-required-scope.test.py',
           'scripts/tests/plan-rust-required-scope.test.py',
           'scripts/tests/pr-review-threads.test.py',
))


class UnknownInputsError(ValueError):
    """Unregistered paths are a policy gap, not a request for broader tests."""

    def __init__(self, paths):
        super().__init__('unknown CI inputs: ' + json.dumps(sorted(set(paths)))
                         + '; register ownership and validation in the trusted baseline '
                         + 'before introducing these paths')


class TestPolicyError(ValueError):
    """An ignored test needs a trusted real execution path, not just a new tag."""


class ScopedVendorTopologyError(TestPolicyError):
    """An invalid scoped Cargo route must fail closed, even during a full run."""


def git(*args, repo=None):
    return subprocess.check_output(['git', *(['-C', str(repo)] if repo is not None else []), *args],
                                   stderr=subprocess.DEVNULL)


def changed_paths(base, head):
    """Both rename/copy endpoints; Git NUL records preserve whitespace and punctuation."""
    records = git('diff', '--name-status', '--find-renames', '-z', base, head).split(b'\0')
    if records.pop() != b'':
        raise ValueError('incomplete name-status diff')
    result = []
    while records:
        status = records.pop(0).decode('ascii')
        count = 2 if status.startswith(('R', 'C')) else 1
        if len(records) < count:
            raise ValueError('incomplete rename record')
        for _ in range(count):
            result.append(records.pop(0).decode('utf-8', 'surrogateescape'))
    return list(dict.fromkeys(result))


def additive_governance_registration(config, comparisons, paths, *, repo=None):
    """Prove one additive diagnostic registration using immutable Git inputs.

    This is deliberately not a shell parser or a general ci-tests.sh exception.
    The trusted policy must opt in, every old literal invocation must survive in
    order, and the complete script outside the one fixed function is identical.
    The caller must retain Cargo ownership/embedded-consumer and other full
    fallbacks; this proof never removes a selected Rust consumer.
    """
    driver = 'scripts/ci-tests.sh'
    version = config.get('additive_governance_registration_version')
    if (driver not in paths or type(version) is not int
            or version != ADDITIVE_GOVERNANCE_REGISTRATION_VERSION):
        return None
    marker = 'run_workflow_governance_operational_contract_tests() {\n'
    command = re.compile(r'  run python3 \./(scripts/security/'
                         r'(?:[A-Za-z0-9_-]+\.test|test_[A-Za-z0-9_]+)\.py)\n')

    def read_git(*args):
        return subprocess.check_output(['git', *(['-C', str(repo)] if repo is not None else []),
                                        *args], stderr=subprocess.DEVNULL)

    def regular_blob(ref, path):
        record = read_git('ls-tree', '-z', ref, '--', path).split(b'\0')
        if len(record) != 2 or record[1] != b'':
            raise ValueError('registration requires one tracked regular file')
        metadata, name = record[0].split(b'\t', 1)
        mode, kind, oid = metadata.decode('ascii').split()
        if name.decode('utf-8') != path or kind != 'blob' or mode not in ('100644', '100755'):
            raise ValueError('registration requires a tracked regular file')
        return mode, oid

    def driver_parts(ref):
        mode, oid = regular_blob(ref, driver)
        if int(read_git('cat-file', '-s', oid)) > 256 * 1024:
            raise ValueError('unbounded diagnostic registration script')
        text = read_git('cat-file', 'blob', oid).decode('utf-8')
        if text.count(marker) != 1:
            raise ValueError('ambiguous diagnostic registration function')
        before, rest = text.split(marker)
        if before and not before.endswith('\n'):
            raise ValueError('registration function must start on its own line')
        body, after = rest.split('\n}\n', 1)
        lines = (body + '\n').splitlines(keepends=True)
        if (not lines or any(command.fullmatch(line) is None for line in lines)
                or len(lines) != len(set(lines))):
            raise ValueError('registration body must contain unique literal test invocations')
        return mode, before, lines, after

    def mapped_groups(path):
        scoped = config.get('scoped_control_paths', {}).get(path)
        # Keep mixtures with other drivers/planners full even when that Python
        # control has its own contract. Only already-scoped diagnostic workflows
        # may accompany this one shell registration exception.
        if (any(fnmatch.fnmatchcase(path, pattern) for pattern in CONTROL)
                and (scoped is None or not path.startswith(ADDITIVE_GOVERNANCE_ALLOWED_GITHUB_PREFIXES))):
            return None
        selected = set(scoped or ())
        matched = scoped is not None
        for rule in config['rules']:
            if (any(fnmatch.fnmatchcase(path, pattern) for pattern in rule['match'])
                    and not any(fnmatch.fnmatchcase(path, pattern) for pattern in rule.get('exclude', []))):
                if rule.get('full', False):
                    return None
                matched = True
                selected.update(rule.get('groups', ()))
        selected.update(python_control_inputs(config).get(path, {}))
        if any(fnmatch.fnmatchcase(path, pattern)
               for pattern in _all_support_profile_path_patterns(config)):
            return None
        if not matched or selected - {'baseline', 'workflow_governance'}:
            return None
        return selected

    try:
        if any(mapped_groups(path) is None for path in paths if path != driver):
            return None
        additions = set()
        if not comparisons:
            return None
        for before, after in comparisons:
            old_mode, old_prefix, old, old_suffix = driver_parts(before)
            new_mode, new_prefix, new, new_suffix = driver_parts(after)
            if (old_mode, old_prefix, old_suffix) != (new_mode, new_prefix, new_suffix):
                return None
            # A subsequence preserves every existing registration and its order.
            pending = iter(old)
            expected = next(pending, None)
            for line in new:
                if line == expected:
                    expected = next(pending, None)
            if expected is not None:
                return None
            for line in new:
                if line not in old:
                    target = command.fullmatch(line).group(1)
                    regular_blob(after, target)
                    if mapped_groups(target) != {'workflow_governance'}:
                        return None
                    additions.add(target)
        return sorted(additions) or None
    except (OSError, subprocess.CalledProcessError, ValueError, KeyError, TypeError, UnicodeError):
        return None


def _strict_json_object(raw):
    def unique_pairs(items):
        obj = {}
        for key, value in items:
            if key in obj:
                raise ValueError(f'duplicate JSON key: {key}')
            obj[key] = value
        return obj

    parsed = json.loads(raw.decode('utf-8'), object_pairs_hook=unique_pairs)
    if not isinstance(parsed, dict):
        raise ValueError('scope configuration must be a JSON object')
    return parsed


def _git_regular_blob_bytes(ref, path, *, max_bytes=4 * 1024 * 1024, repo=None):
    record = git('ls-tree', '-z', ref, '--', path, repo=repo).split(b'\0')
    if len(record) == 1 and record[0] == b'':
        return None
    if len(record) != 2 or record[1] != b'':
        raise ValueError(f'expected at most one tracked entry for {path}')
    metadata, name = record[0].split(b'\t', 1)
    mode, kind, oid = metadata.decode('ascii').split()
    if name.decode('utf-8', 'surrogateescape') != path or kind != 'blob' or mode not in ('100644', '100755'):
        raise ValueError(f'non-regular Git entry for {path}')
    if int(git('cat-file', '-s', oid, repo=repo)) > max_bytes:
        raise ValueError(f'oversized Git blob for {path}')
    return git('cat-file', 'blob', oid, repo=repo)



def feature_policy_shadow_reason(paths, comparisons, policy_ref):
    """Observe bounded registry transitions without changing selection."""
    registry = 'scripts/cargo-dev-architecture.json'
    if registry not in paths:
        return None
    unsupported = 'feature registry delta shadow: unsupported; routing unchanged'
    try:
        if not comparisons or not policy_ref:
            return unsupported
        trusted = _git_regular_blob_bytes(policy_ref, registry)
        pairs = [(_git_regular_blob_bytes(before, registry),
                  _git_regular_blob_bytes(after, registry))
                 for before, after in comparisons]
        delta = _load_sibling_ci_engine().classify_feature_policy_delta(trusted, pairs)
        if delta is None:
            return unsupported
        retired, consumed = delta
        return (f'feature registry delta shadow: retired={len(retired)} '
                f'consumed={len(consumed)}; routing unchanged')
    except (OSError, subprocess.CalledProcessError, ValueError, KeyError, TypeError):
        return unsupported


def feature_registry_manifest_retirement(paths, comparisons, policy_ref, member_manifests, graphs):
    """Prove the narrow declaration delta, not Cargo resolution or test coverage."""
    registry = 'scripts/cargo-dev-architecture.json'
    manifest_paths = set(member_manifests)
    if (not comparisons or not policy_ref or not manifest_paths or not graphs
            or set(paths) != manifest_paths | {registry}
            or any(not path.endswith('/Cargo.toml') for path in manifest_paths)):
        return None
    try:
        trusted = _git_regular_blob_bytes(policy_ref, registry)
        members = {name: posixpath.join(directory, 'Cargo.toml')
                   for name, (directory, _) in graphs[0][0].items() if directory}
        if any({name: posixpath.join(directory, 'Cargo.toml')
                for name, (directory, _) in graph[0].items() if directory} != members
               for graph in graphs):
            return None
        owners = set()
        for before, after in comparisons:
            old_registry = _git_regular_blob_bytes(before, registry)
            new_registry = _git_regular_blob_bytes(after, registry)
            changed = {}
            for path in manifest_paths:
                old = _git_regular_blob_bytes(before, path)
                new = _git_regular_blob_bytes(after, path)
                if old is None or new is None:
                    return None
                if old != new:
                    changed[path] = (tomllib.loads(old.decode('utf-8')),
                                     tomllib.loads(new.decode('utf-8')))
            if old_registry == new_registry:
                if changed:
                    return None
                continue
            delta = _load_sibling_ci_engine().classify_feature_policy_delta(
                trusted, [(old_registry, new_registry)])
            if delta is None or delta[1]:
                return None  # consumption and other fact types need separate proof
            touched = set()
            for fact in delta[0]:
                if fact[0] != 'internal-dependency-feature' or fact[5:7] != ('dev', '<unconditional>'):
                    return None
                _, owner, path, target, target_path, _, _, alias, feature = fact
                if (members.get(owner) != path or members.get(target) != target_path
                        or path not in changed or owner not in member_manifests[path][1]):
                    return None
                old, new = changed[path]
                dep = old['dev-dependencies'][alias]
                new_dep = new['dev-dependencies'][alias]
                if (not isinstance(dep, dict) or not isinstance(new_dep, dict)
                        or set(dep) - {'path', 'package', 'default-features', 'features'}
                        or not isinstance(dep.get('path'), str) or posixpath.isabs(dep['path'])
                        or posixpath.join(posixpath.normpath(posixpath.join(
                            posixpath.dirname(path), dep['path'])), 'Cargo.toml') != target_path
                        or dep.get('package', alias) != target):
                    return None
                features = dep.get('features')
                if (not isinstance(features, list) or any(not isinstance(v, str) for v in features)
                        or len(features) != len(set(features)) or feature not in features):
                    return None
                features.remove(feature)
                if not features and 'features' not in new_dep:
                    del dep['features']
                touched.add(path)
                owners.add(owner)
            if touched != set(changed):
                return None
            for old, new in changed.values():
                if json.dumps(old, sort_keys=True, allow_nan=False) != json.dumps(new, sort_keys=True, allow_nan=False):
                    return None
        return frozenset(owners) if owners else None
    except (OSError, subprocess.CalledProcessError, ValueError, KeyError, TypeError, UnicodeError):
        return None


def route_feature_registry_retirement(config, plan, owners, affected, graphs, comparisons, source_inputs):
    """Versioned, conservative architecture-only routing for exact dev request retirement.

    All graph/declaration checks still run. Every old or new reverse consumer
    retains its build profiles, even when an activation vanished from the
    tested graph. This does not assert feature equivalence for any such root.
    """
    field = 'architecture_registry_retirement_version'
    architecture = plan.get('architecture', {})
    if (type(config.get(field)) is not int or config[field] != 1
            or not owners or not graphs or not comparisons
            or plan.get('scope') != 'targeted' or architecture.get('mode') != 'full'
            or plan.get('windows_qualification') != {'version': 1, 'mode': 'full', 'packages': []}
            or not {'rust_baseline', 'cargo_tooling_contracts'}.issubset(plan.get('groups', ()))
            or 'build_policy' in architecture or 'build_policy_version' in architecture):
        return
    try:
        # The policy and tested tree must both advertise the deployed contract.
        # A candidate declaration cannot authorize its own first use.
        for ref in (plan['policy_sha'], plan['tested_sha']):
            source = _strict_json_object(_git_regular_blob_bytes(ref, 'scripts/ci-required-scope.json'))
            if type(source.get(field)) is not int or source[field] != 1:
                return
        for before, after in comparisons:
            root = _git_regular_blob_bytes(before, 'Cargo.toml')
            lock = _git_regular_blob_bytes(before, 'Cargo.lock')
            if (root is None or lock is None
                    or root != _git_regular_blob_bytes(after, 'Cargo.toml')
                    or lock != _git_regular_blob_bytes(after, 'Cargo.lock')
                    or tomllib.loads(root.decode('utf-8')).get('workspace', {}).get('resolver') not in ('2', '3')):
                return
        seeds = set(owners) | set(affected) | set(architecture['packages'])
        # _select moves Rust blobs into source_inputs before routing. Use the
        # union so an implicit build entry in either tree remains conservative.
        if not source_inputs or any(resolve_commit(ref) not in source_inputs
                                    for pair in comparisons for ref in pair):
            return
        source_paths = set().union(*(info['sources'] for info in source_inputs.values()))
        reverse = {}
        for manifests, graph_reverse, embedded in graphs:
            if embedded.get('__unresolved_embed__') or not seeds.issubset(manifests):
                return
            # Arbitrary build/proc-macro host readers are not proved isolated
            # by a Cargo feature declaration; keep those roots and consumers.
            possible_build_paths = source_paths | embedded.get('__symlink_sources__', set())
            for package, (directory, manifest) in manifests.items():
                build = manifest['package'].get('build')
                lib = manifest.get('lib', {})
                if ((build is not False and (build is not None or
                        posixpath.join(directory, 'build.rs') in possible_build_paths))
                        or lib.get('proc-macro') is True or lib.get('proc_macro') is True
                        or 'proc-macro' in lib.get('crate-type', ())
                        or 'proc-macro' in lib.get('crate_type', ())):
                    seeds.add(package)
            for package, consumers in graph_reverse.items():
                reverse.setdefault(package, set()).update(consumers)
        if not seeds.issubset(reverse):
            return
        inputs = reverse_consumers(seeds, reverse)
        # No provable reduction: retain the original full matrix.
        if not inputs or inputs == set(reverse):
            return
    except (OSError, subprocess.CalledProcessError, ValueError, KeyError, TypeError, UnicodeError):
        return
    architecture.update(mode='targeted', packages=sorted(inputs), registry_retirement_version=1)
    plan['reasons'].append('exact registry retirement; architecture builds retain old/new reverse and host consumers')


def _extract_member_internal_feature_facts(pkg_name, directory, manifest_path, doc, ws_deps, by_dir):
    """Project exact internal feature facts for a single workspace member manifest."""
    facts = set()
    fmap = doc.get('features', {})
    if not isinstance(fmap, dict):
        return None
    for fname, tokens in fmap.items():
        if (not isinstance(fname, str) or not fname or not isinstance(tokens, list)
                or any(not isinstance(tok, str) or not tok for tok in tokens)):
            return None
        facts.add(('feature', pkg_name, manifest_path, fname))
        for tok in tokens:
            facts.add(('feature-token', pkg_name, manifest_path, fname, tok))
    tables = [
        ('normal', '<unconditional>', doc.get('dependencies', {})),
        ('dev', '<unconditional>', doc.get('dev-dependencies', {})),
        ('build', '<unconditional>', doc.get('build-dependencies', {})),
    ]
    target_map = doc.get('target')
    if isinstance(target_map, dict):
        for cfg_key, cfg_tbl in target_map.items():
            if not isinstance(cfg_key, str) or not isinstance(cfg_tbl, dict):
                return None
            tables.append(('normal', cfg_key, cfg_tbl.get('dependencies', {})))
            tables.append(('dev', cfg_key, cfg_tbl.get('dev-dependencies', {})))
            tables.append(('build', cfg_key, cfg_tbl.get('build-dependencies', {})))
    elif target_map is not None:
        return None
    for kind, target_cfg, tbl in tables:
        if tbl is None:
            continue
        if not isinstance(tbl, dict):
            return None
        for alias, spec in tbl.items():
            if not isinstance(alias, str) or not alias:
                return None
            if isinstance(spec, str):
                continue
            if not isinstance(spec, dict):
                return None
            if ('default_features' in spec
                    or any(k in spec for k in ('git', 'registry', 'registry-index'))
                    or ('workspace' in spec and spec.get('workspace') is not True)):
                return None
            if spec.get('workspace') is True:
                if 'package' in spec or 'path' in spec:
                    return None
                wspec = ws_deps.get(alias)
                if not isinstance(wspec, dict) or 'path' not in wspec:
                    continue
                if ('default_features' in wspec
                        or any(k in wspec for k in ('git', 'registry', 'registry-index'))):
                    return None
                expected_pkg = wspec.get('package', alias)
                if not isinstance(expected_pkg, str) or not expected_pkg:
                    return None
                wpath = wspec['path']
                if not isinstance(wpath, str) or not wpath or posixpath.isabs(wpath) or '\\' in wpath:
                    return None
                rel_dir = posixpath.normpath(wpath)
                wdef = wspec.get('default-features', True)
                if type(wdef) is not bool:
                    return None
                if 'default-features' in spec:
                    sdef = spec['default-features']
                    if type(sdef) is not bool or (wdef is True and sdef is False):
                        return None
                    uses_default = wdef or sdef
                else:
                    uses_default = wdef
                wfeats = wspec.get('features', [])
                sfeats = spec.get('features', [])
                if (not isinstance(wfeats, list) or not isinstance(sfeats, list)
                        or any(not isinstance(v, str) or not v for v in (*wfeats, *sfeats))):
                    return None
                feats = list(dict.fromkeys([*wfeats, *sfeats]))
            elif 'path' in spec:
                expected_pkg = spec.get('package', alias)
                if not isinstance(expected_pkg, str) or not expected_pkg:
                    return None
                spath = spec['path']
                if not isinstance(spath, str) or not spath or posixpath.isabs(spath) or '\\' in spath:
                    return None
                rel_dir = posixpath.normpath(posixpath.join(directory, spath))
                sdef = spec.get('default-features', True)
                if type(sdef) is not bool:
                    return None
                uses_default = sdef
                sfeats = spec.get('features', [])
                if not isinstance(sfeats, list) or any(not isinstance(v, str) or not v for v in sfeats):
                    return None
                feats = list(dict.fromkeys(sfeats))
            else:
                continue
            dep_member = by_dir.get(rel_dir)
            if dep_member is None:
                continue
            if dep_member[0] != expected_pkg:
                return None
            opt = spec.get('optional', False)
            if type(opt) is not bool:
                return None
            edge = (pkg_name, manifest_path, dep_member[0], dep_member[1], kind, target_cfg, alias)
            if opt:
                facts.add(('internal-optional', *edge))
            if not uses_default:
                facts.add(('internal-no-default', *edge))
            for feat in feats:
                facts.add(('internal-dependency-feature', *edge, feat))
    return facts


def route_feature_policy_scope(config, plan, paths, affected, graphs, graph_refs,
                               comparisons, source_inputs, member_manifests, *,
                               additions=(), snapshot=None):
    """Versioned routing for exact retired/pre-approved consumed feature_policy transitions.

    Preserves full `--check-feature-policy`, all architecture graph/source rules,
    every old or new reverse consumer of touched packages, proc-macro crates and
    unreviewed/modified build.rs crates, while exempting SHA-256-verified
    unchanged reviewed external-pin build.rs scripts and materializing the
    matching independent Windows qualification package closure.
    """
    field = 'architecture_feature_policy_scope_version'
    registry = 'scripts/cargo-dev-architecture.json'
    architecture = plan.get('architecture', {})
    unique_refs = list(dict.fromkeys(graph_refs or ()))
    if (type(config.get(field)) is not int or config[field] != 1
            or additions or snapshot is not None
            or not graphs or not comparisons or len(graphs) != len(unique_refs)
            or not paths or registry not in paths
            or plan.get('local_inputs') is not None
            or plan.get('scope') != 'targeted'
            or plan.get('execution_profile') not in ('pr-fast', 'main-fast')
            or architecture.get('mode') != 'full'
            or plan.get('windows_qualification') != {'version': 1, 'mode': 'full', 'packages': []}
            or not {'rust_baseline', 'cargo_tooling_contracts'}.issubset(plan.get('groups', ()))
            or any(key in architecture for key in (
                'build_policy', 'build_policy_version',
                'test_profile_tiering', 'test_profile_tiering_version',
                'registry_retirement_version', 'feature_policy_scope_version'))):
        return False
    try:
        for ref in (plan['policy_sha'], plan['tested_sha']):
            deployed = _strict_json_object(_git_regular_blob_bytes(ref, 'scripts/ci-required-scope.json'))
            if type(deployed.get(field)) is not int or deployed[field] != 1:
                return False
        members_by_name = {
            name: (directory, posixpath.join(directory, 'Cargo.toml'))
            for name, (directory, _) in graphs[0][0].items() if directory
        }
        if not members_by_name:
            return False
        for manifests, _, embedded in graphs:
            if {name: (directory, posixpath.join(directory, 'Cargo.toml'))
                    for name, (directory, _) in manifests.items() if directory} != members_by_name:
                return False
            if (embedded.get('__symlink_sources__')
                    or registry in embedded.get('__rust_data_readers__', {})
                    or registry in embedded.get('__private_test_data_readers__', {})):
                return False
        by_dir = {directory: (name, mpath) for name, (directory, mpath) in members_by_name.items()}
        python_inputs = python_control_inputs(config)
        scoped_controls = config.get('scoped_control_paths', {})
        for path in paths:
            if path == registry or path in member_manifests:
                continue
            if (not path.endswith('.rs')
                    or posixpath.basename(path) == 'build.rs'
                    or path in scoped_controls
                    or path in python_inputs
                    or _matching_non_cargo_support_profiles(config, path)
                    or any(fnmatch.fnmatchcase(path, pat) for pat in CONTROL)):
                return False
            for manifests, _, embedded in graphs:
                member_dirs = {directory for directory, _ in manifests.values() if directory}
                all_cdirs = sorted(
                    {
                        d for d in (*member_dirs, *embedded.get('__all_cargo_manifest_dirs__', ()))
                        if isinstance(d, str) and d
                    },
                    key=len,
                    reverse=True,
                )
                deepest = next((d for d in all_cdirs if path.startswith(d + '/')), None)
                if deepest is None or deepest not in member_dirs:
                    return False
        if not source_inputs or any(resolve_commit(ref) not in source_inputs
                                    for pair in comparisons for ref in pair):
            return False
        trusted_registry = _git_regular_blob_bytes(plan['policy_sha'], registry)
        if trusted_registry is None:
            return False
        member_manifest_files = sorted(p for p in member_manifests if p != 'Cargo.lock')
        all_reg_pairs = []
        fact_owners = set()
        saw_registry_delta = False
        engine = _load_sibling_ci_engine()
        for before, after in comparisons:
            root_before = _git_regular_blob_bytes(before, 'Cargo.toml')
            root_after = _git_regular_blob_bytes(after, 'Cargo.toml')
            lock_before = _git_regular_blob_bytes(before, 'Cargo.lock')
            lock_after = _git_regular_blob_bytes(after, 'Cargo.lock')
            if (root_before is None or lock_before is None or lock_after is None
                    or root_before != root_after):
                return False
            if lock_before != lock_after and 'Cargo.lock' not in member_manifests:
                return False
            root_doc = tomllib.loads(root_before.decode('utf-8'))
            ws_table = root_doc.get('workspace')
            if not isinstance(ws_table, dict) or ws_table.get('resolver') not in ('2', '3'):
                return False
            ws_deps = ws_table.get('dependencies', {})
            if not isinstance(ws_deps, dict):
                return False
            old_reg = _git_regular_blob_bytes(before, registry)
            new_reg = _git_regular_blob_bytes(after, registry)
            if old_reg is None or new_reg is None:
                return False
            all_reg_pairs.append((old_reg, new_reg))
            before_facts, after_facts = set(), set()
            for mpath in member_manifest_files:
                directory = posixpath.dirname(mpath)
                owner_info = by_dir.get(directory)
                if owner_info is None or owner_info[0] not in member_manifests[mpath][1]:
                    return False
                old_m = _git_regular_blob_bytes(before, mpath)
                new_m = _git_regular_blob_bytes(after, mpath)
                if old_m is None or new_m is None:
                    return False
                bf = _extract_member_internal_feature_facts(
                    owner_info[0], directory, mpath, tomllib.loads(old_m.decode('utf-8')), ws_deps, by_dir)
                af = _extract_member_internal_feature_facts(
                    owner_info[0], directory, mpath, tomllib.loads(new_m.decode('utf-8')), ws_deps, by_dir)
                if bf is None or af is None:
                    return False
                before_facts |= bf
                after_facts |= af
            actual_removed = before_facts - after_facts
            actual_added = after_facts - before_facts
            if old_reg == new_reg:
                if actual_removed or actual_added:
                    return False
                continue
            saw_registry_delta = True
            pair_delta = engine.classify_feature_policy_delta(trusted_registry, [(old_reg, new_reg)])
            if pair_delta is None:
                return False
            pair_retired, pair_consumed = set(pair_delta[0]), set(pair_delta[1])
            for fact in (pair_retired | pair_consumed):
                if (fact[0] not in ('internal-no-default', 'internal-dependency-feature')
                        or fact[5] not in ('normal', 'dev')):
                    return False
                owner, owner_path, target_pkg, target_path = fact[1], fact[2], fact[3], fact[4]
                if (members_by_name.get(owner) != (posixpath.dirname(owner_path), owner_path)
                        or members_by_name.get(target_pkg) != (posixpath.dirname(target_path), target_path)
                        or owner_path not in member_manifests
                        or owner not in member_manifests[owner_path][1]):
                    return False
                fact_owners.add(owner)
            if actual_removed != pair_retired or actual_added != pair_consumed:
                return False
        if not saw_registry_delta or engine.classify_feature_policy_delta(trusted_registry, all_reg_pairs) is None:
            return False

        exempt_build_packages = set()
        ws_manifest_ver = config.get('workspace_member_cargo_manifest_scope_version')
        if type(ws_manifest_ver) is int and ws_manifest_ver >= 3:
            native_lock_producers = {
                entry['package']
                for entry in config.get('generated_inputs', ())
                if isinstance(entry, dict) and isinstance(entry.get('package'), str)
                and 'native-Cargo.lock' in entry.get('outputs', ())
            }
            lock_changed = 'Cargo.lock' in paths
            all_refs = list(dict.fromkeys([
                *(resolve_commit(r) for r in unique_refs),
                *(resolve_commit(rev) for pair in comparisons for rev in pair),
            ]))
            unresolved_owners = set().union(*(
                set(embedded.get('__unresolved_embed__', ()))
                | set(embedded.get('__unresolved_rust_include_owners__', ()))
                | set(embedded.get('__unresolved_rust_data_readers__', ()))
                for _, _, embedded in graphs
            ))
            for entry in config.get('reviewed_member_build_scripts', ()):
                if not (isinstance(entry, dict)
                        and isinstance(entry.get('package'), str)
                        and isinstance(entry.get('script'), str)
                        and isinstance(entry.get('sha256'), str)):
                    continue
                pkg, rel_build, expected_sha = entry['package'], entry['script'], entry['sha256']
                member_loc = members_by_name.get(pkg)
                if member_loc is None or pkg in unresolved_owners:
                    continue
                pkg_dir, pkg_manifest = member_loc
                if (rel_build != posixpath.join(pkg_dir, 'build.rs')
                        or rel_build in paths
                        or pkg_manifest in paths
                        or (lock_changed and pkg in native_lock_producers)):
                    continue
                if any(manifests[pkg][1]['package'].get('build') is not None
                       for manifests, _, _ in graphs if pkg in manifests):
                    continue
                if all((blob := _git_regular_blob_bytes(ref, rel_build)) is not None
                       and hashlib.sha256(blob).hexdigest() == expected_sha
                       for ref in all_refs):
                    exempt_build_packages.add(pkg)

        seeds = set(fact_owners) | set(affected) | set(architecture.get('packages', ()))
        source_paths = set().union(*(info['sources'] for info in source_inputs.values()))
        reverse = {}
        for manifests, graph_reverse, embedded in graphs:
            if embedded.get('__unresolved_embed__') or not seeds.issubset(manifests):
                return False
            possible_build_paths = source_paths | embedded.get('__symlink_sources__', set())
            for package, (directory, manifest) in manifests.items():
                build = manifest['package'].get('build')
                lib = manifest.get('lib', {})
                is_proc_macro = (
                    lib.get('proc-macro') is True or lib.get('proc_macro') is True
                    or 'proc-macro' in lib.get('crate-type', ())
                    or 'proc-macro' in lib.get('crate_type', ())
                )
                has_build_script = (
                    build is not False
                    and (build is not None or posixpath.join(directory, 'build.rs') in possible_build_paths)
                )
                if is_proc_macro or (has_build_script and package not in exempt_build_packages):
                    seeds.add(package)
            for package, consumers in graph_reverse.items():
                reverse.setdefault(package, set()).update(consumers)
        if not seeds or not seeds.issubset(reverse):
            return False
        inputs = reverse_consumers(seeds, reverse)
        if not inputs or inputs == set(reverse):
            return False
    except (OSError, subprocess.CalledProcessError, ValueError, KeyError, TypeError, UnicodeError):
        return False
    scoped_packages = sorted(inputs)
    architecture.update(mode='targeted', packages=scoped_packages, feature_policy_scope_version=1)
    plan['windows_qualification'] = {'version': 1, 'mode': 'targeted', 'packages': scoped_packages}
    plan['reasons'].append(
        'scoped feature policy transition; architecture and Windows contracts retain '
        'old/new reverse and unreviewed host consumers'
    )
    return True


def _tracked_tree_paths(ref, *, repo=None):
    raw = git('ls-tree', '-r', '--name-only', '-z', ref, repo=repo)
    return tuple(entry.decode('utf-8', 'surrogateescape') for entry in raw.split(b'\0') if entry)


def _rule_matches_path(rule, path):
    return (any(fnmatch.fnmatchcase(path, pattern) for pattern in rule['match'])
            and not any(fnmatch.fnmatchcase(path, pattern) for pattern in rule.get('exclude', ())))


def _rule_non_match_signature(rule):
    return json.dumps({key: value for key, value in rule.items() if key != 'match'}, sort_keys=True)


def _controlled_rules_diff(old_rules, new_rules, before, after, tree_cache, *, repo=None):
    """Validate order-preserving rule additions, match extensions, and after-tree 0-hit retirements.

    Returns `(added_groups, candidate_added_rules)` or `None` when the rules edit
    reorders retained rules/patterns, alters non-match fields, or retires any
    rule/pattern that still matches a tracked path in `after`.
    """
    old_exact = [json.dumps(rule, sort_keys=True) for rule in old_rules]
    new_exact = [json.dumps(rule, sort_keys=True) for rule in new_rules]
    if len(old_exact) != len(set(old_exact)) or len(new_exact) != len(set(new_exact)):
        return None
    m, n = len(old_rules), len(new_rules)
    dp = [[0] * (n + 1) for _ in range(m + 1)]

    def after_tracked():
        if after not in tree_cache:
            tree_cache[after] = _tracked_tree_paths(after, repo=repo)
        return tree_cache[after]

    def can_pair(old_rule, new_rule):
        if old_rule == new_rule:
            return True
        if _rule_non_match_signature(old_rule) != _rule_non_match_signature(new_rule):
            return False
        if new_rule.get('full', False) or not new_rule.get('groups'):
            return False
        old_match = old_rule.get('match', ())
        new_match = new_rule.get('match', ())
        if len(old_match) != len(set(old_match)) or len(new_match) != len(set(new_match)):
            return False
        new_set = set(new_match)
        retained_old = [pat for pat in old_match if pat in new_set]
        it = iter(new_match)
        if not all(any(item == pat for item in it) for pat in retained_old):
            return False
        retired_patterns = tuple(pat for pat in old_match if pat not in new_set)
        if retired_patterns:
            exclude = old_rule.get('exclude', ())
            retired_rule = {'match': retired_patterns, 'exclude': exclude}
            if any(_rule_matches_path(retired_rule, tracked) for tracked in after_tracked()):
                return False
        return True

    for i in range(m - 1, -1, -1):
        for j in range(n - 1, -1, -1):
            best = dp[i + 1][j] if dp[i + 1][j] >= dp[i][j + 1] else dp[i][j + 1]
            if can_pair(old_rules[i], new_rules[j]):
                cand = 1 + dp[i + 1][j + 1]
                if cand > best:
                    best = cand
            dp[i][j] = best

    paired_old = set()
    paired_new = {}
    i = j = 0
    while i < m and j < n:
        if can_pair(old_rules[i], new_rules[j]) and dp[i][j] == 1 + dp[i + 1][j + 1]:
            paired_old.add(i)
            paired_new[j] = i
            i += 1
            j += 1
        elif dp[i + 1][j] >= dp[i][j + 1]:
            i += 1
        else:
            j += 1

    added_groups = set()
    removed = [old_rules[idx] for idx in range(m) if idx not in paired_old]
    if removed:
        tracked_after = after_tracked()
        for rule in removed:
            if rule.get('full', False):
                return None
            if any(_rule_matches_path(rule, tracked) for tracked in tracked_after):
                return None

    candidate_rules = []
    for j_idx, new_rule in enumerate(new_rules):
        if j_idx not in paired_new:
            if new_rule.get('full', False) or not new_rule.get('groups'):
                return None
            added_groups.update(new_rule['groups'])
            candidate_rules.append({
                'match': tuple(new_rule['match']),
                'exclude': tuple(new_rule.get('exclude', ())),
                'groups': tuple(new_rule['groups']),
                'reason': new_rule['reason'],
            })
        else:
            old_rule = old_rules[paired_new[j_idx]]
            if old_rule != new_rule:
                old_set = set(old_rule['match'])
                new_set = set(new_rule['match'])
                extra_patterns = tuple(p for p in new_rule['match'] if p not in old_set)
                retired_patterns = tuple(p for p in old_rule['match'] if p not in new_set)
                if not extra_patterns and not retired_patterns:
                    return None
                if extra_patterns:
                    added_groups.update(new_rule['groups'])
                    candidate_rules.append({
                        'match': extra_patterns,
                        'exclude': tuple(new_rule.get('exclude', ())),
                        'groups': tuple(new_rule['groups']),
                        'reason': new_rule['reason'],
                    })
    return added_groups, candidate_rules


GOVERNANCE_SPLIT_CONFIG_KEYS = frozenset((
    'scoped_control_paths',
    'workflow_governance_python_tests',
    'python_control_contracts',
))
GOVERNANCE_SPLIT_TEST_RE = re.compile(
    r'scripts/(?:tests/)?(?:ci-|build-|plan-rust-required-scope)[A-Za-z0-9._-]*\.test\.py'
)
EVOLVING_GOVERNANCE_SPLIT_PARENTS = frozenset((
    'scripts/tests/ci-workflow-core-part14.test.py',
    'scripts/plan-rust-required-scope.test.py',
    'scripts/ci-bin-ownership.test.py',
    'scripts/ci-cache-maintenance.test.py',
    'scripts/ci-cache-policy.test.py',
    'scripts/tests/ci-contract-jobs.test.py',
    'scripts/tests/ci-engine-unit.test.py',
    'scripts/tests/ci-formal-process.test.py',
    'scripts/tests/ci-full-result.test.py',
    'scripts/tests/ci-local-check.test.py',
    'scripts/tests/ci-portable-cache-container-contract.test.py',
    'scripts/ci-release-web-image.test.py',
    'scripts/tests/ci-required-result.test.py',
    'scripts/ci-rust-cache-admission.test.py',
    'scripts/tests/ci-storage-acceptance.test.py',
    'scripts/tests/ci-support-profiles.test.py',
    'scripts/ci-workflow.test.py',
    'scripts/tests/ci-workspace-cache.test.py',
))


def _sibling_python_impl_candidates(path):
    candidates = []
    paths = (path, 'scripts/' + path.removeprefix('scripts/tests/')) if path.startswith('scripts/tests/') else (path,)
    for p in paths:
        stem = p.removesuffix('.test.py')
        parent_dir, _, name = stem.rpartition('/')
        prefix = (parent_dir + '/') if parent_dir else ''
        candidates.extend((stem + '.py', prefix + name.replace('-', '_') + '.py'))
    return tuple(dict.fromkeys(candidates))


def _is_evolving_governance_split_source(path, old_cfg, new_cfg, before, after, *, repo=None):
    canonical = ('scripts/' + path.removeprefix('scripts/tests/')) if path.startswith('scripts/tests/') else path
    if path in EVOLVING_GOVERNANCE_SPLIT_PARENTS or canonical in EVOLVING_GOVERNANCE_SPLIT_PARENTS:
        return True
    if not path.endswith('.test.py'):
        return False
    old_pcc = old_cfg.get('python_control_contracts', {})
    new_pcc = new_cfg.get('python_control_contracts', {})
    old_scp = old_cfg.get('scoped_control_paths', {})
    new_scp = new_cfg.get('scoped_control_paths', {})
    for own_impl in _sibling_python_impl_candidates(path):
        if (own_impl in old_pcc or own_impl in new_pcc
                or own_impl in old_scp or own_impl in new_scp
                or bool(git('ls-tree', '-z', before, '--', own_impl, repo=repo))
                or bool(git('ls-tree', '-z', after, '--', own_impl, repo=repo))):
            return False
    for parent in EVOLVING_GOVERNANCE_SPLIT_PARENTS:
        parent_canonical = ('scripts/' + parent.removeprefix('scripts/tests/')) if parent.startswith('scripts/tests/') else parent
        if (path.startswith(parent.removesuffix('.test.py') + '-')
                or canonical.startswith(parent_canonical.removesuffix('.test.py') + '-')):
            return True
    return False


def _is_order_preserving_subsequence(old_seq, new_seq):
    pending = iter(old_seq)
    expected = next(pending, None)
    if expected is None:
        return True
    for item in new_seq:
        if item == expected:
            expected = next(pending, None)
            if expected is None:
                return True
    return False


def _controlled_governance_test_split_diff(old_cfg, new_cfg, before, after, paths, *, repo=None):
    """Validate strictly additive governance Python test split registrations."""
    old_scp = old_cfg.get('scoped_control_paths')
    new_scp = new_cfg.get('scoped_control_paths')
    old_wgpt = old_cfg.get('workflow_governance_python_tests')
    new_wgpt = new_cfg.get('workflow_governance_python_tests')
    old_pcc = old_cfg.get('python_control_contracts')
    new_pcc = new_cfg.get('python_control_contracts')
    if (not isinstance(old_scp, dict) or not isinstance(new_scp, dict)
            or not isinstance(old_wgpt, list) or not isinstance(new_wgpt, list)
            or not isinstance(old_pcc, dict) or not isinstance(new_pcc, dict)):
        return None
    for existing_path, existing_groups in old_scp.items():
        if existing_path not in new_scp or new_scp[existing_path] != existing_groups:
            return None
    added_tests = sorted(set(new_scp) - set(old_scp))
    if not added_tests:
        return None
    added_set = set(added_tests)
    for other_path in set(paths) - {'scripts/ci-required-scope.json'} - added_set:
        if other_path.endswith('.test.py') and not _is_evolving_governance_split_source(
            other_path, old_cfg, new_cfg, before, after, repo=repo
        ):
            return None
    for test_path in added_tests:
        if (GOVERNANCE_SPLIT_TEST_RE.fullmatch(test_path) is None
                or not any(fnmatch.fnmatchcase(test_path, pattern) for pattern in CONTROL)
                or test_path in FORBIDDEN_SCOPED_CONTROL_PATHS
                or new_scp[test_path] != ['workflow_governance']
                or _git_regular_blob_bytes(before, test_path, repo=repo) is not None
                or _git_regular_blob_bytes(after, test_path, repo=repo) is None):
            return None
    if (len(new_wgpt) != len(set(new_wgpt))
            or not _is_order_preserving_subsequence(old_wgpt, new_wgpt)
            or (set(new_wgpt) - set(old_wgpt)) != added_set):
        return None
    for existing_key, old_contract in old_pcc.items():
        if existing_key not in new_pcc:
            return None
        new_contract = new_pcc[existing_key]
        if new_contract.get('group') != old_contract.get('group'):
            return None
        old_tests = old_contract.get('tests', ())
        new_tests = new_contract.get('tests', ())
        if (len(new_tests) != len(set(new_tests))
                or not _is_order_preserving_subsequence(old_tests, new_tests)):
            return None
        extra_tests = set(new_tests) - set(old_tests)
        if extra_tests and (new_contract.get('group') != 'workflow_governance'
                            or not (extra_tests <= added_set)):
            return None
    if (set(new_pcc) - set(old_pcc)) != added_set:
        return None
    for test_path in added_tests:
        if new_pcc.get(test_path) != {'group': 'workflow_governance', 'tests': [test_path]}:
            return None
    return frozenset(added_tests)


def scoped_scope_config_groups(config, comparisons, paths, *, repo=None, allow_driver_cochange=False):
    """Validate controlled ci-required-scope.json edits and extract verified candidate rules."""
    target = 'scripts/ci-required-scope.json'
    version = config.get('ordinary_scope_config_slice_version')
    if (target not in paths or (not allow_driver_cochange and 'scripts/ci-tests.sh' in paths)
            or not comparisons
            or type(version) is not int or version not in ORDINARY_SCOPE_CONFIG_SLICE_VERSIONS):
        return None
    allowed_keys = ORDINARY_SCOPE_SLICE_KEYS | (
        ({'rules'} | GOVERNANCE_SPLIT_CONFIG_KEYS) if version == 2 else set()
    )
    try:
        changed_keys = set()
        added_rule_groups = set()
        per_comparison_rules = []
        per_comparison_gov_tests = []
        tree_cache = {}
        for before, after in comparisons:
            old_raw = _git_regular_blob_bytes(before, target, repo=repo)
            new_raw = _git_regular_blob_bytes(after, target, repo=repo)
            if old_raw is None or new_raw is None:
                return None
            old_cfg = validate_config(_strict_json_object(old_raw))
            new_cfg = validate_config(_strict_json_object(new_raw))
            if set(old_cfg['groups']) != set(config['groups']):
                return None
            if set(new_cfg['groups']) != set(config['groups']):
                return None
            pair_changed = {
                key for key in set(old_cfg) | set(new_cfg)
                if old_cfg.get(key) != new_cfg.get(key)
            }
            changed_keys.update(pair_changed)
            if 'rules' in pair_changed:
                if version != 2:
                    return None
                diff_res = _controlled_rules_diff(
                    old_cfg['rules'], new_cfg['rules'], before, after, tree_cache, repo=repo)
                if diff_res is None:
                    return None
                pair_groups, pair_rules = diff_res
                added_rule_groups.update(pair_groups)
                per_comparison_rules.append(pair_rules)
            else:
                per_comparison_rules.append([])
            if pair_changed & GOVERNANCE_SPLIT_CONFIG_KEYS:
                if version != 2:
                    return None
                gov_tests = _controlled_governance_test_split_diff(
                    old_cfg, new_cfg, before, after, paths, repo=repo)
                if gov_tests is None:
                    return None
                per_comparison_gov_tests.append(gov_tests)
            else:
                per_comparison_gov_tests.append(frozenset())
        if not changed_keys or not changed_keys <= allowed_keys:
            return None
        common_rule_keys = None
        rule_by_key = {}
        for pair_rules in per_comparison_rules:
            keys = set()
            for r in pair_rules:
                k = json.dumps(r, sort_keys=True)
                keys.add(k)
                rule_by_key[k] = r
            common_rule_keys = keys if common_rule_keys is None else (common_rule_keys & keys)
        verified_candidate_rules = [rule_by_key[k] for k in sorted(common_rule_keys or ())]
        verified_candidate_gov_tests = (
            frozenset.intersection(*per_comparison_gov_tests)
            if per_comparison_gov_tests else frozenset()
        )
        slice_keys_changed = changed_keys & ORDINARY_SCOPE_SLICE_KEYS
        selected = {'workflow_governance', *added_rule_groups}
        widens_policy = False
        if slice_keys_changed:
            selected.update(('rust_baseline', 'oasis7_required'))
            widens_policy = bool(slice_keys_changed - {'ordinary_harness_costs'})
            if widens_policy:
                selected.update(('consensus', 'node', 'distfs'))
        return selected, widens_policy, verified_candidate_rules, verified_candidate_gov_tests
    except (OSError, subprocess.CalledProcessError, ValueError, KeyError, TypeError, UnicodeError):
        return None


def extract_candidate_added_rules(config, comparisons, paths, *, repo=None):
    """Extract verified candidate rules from controlled `rules` edits even when scope falls back to full."""
    target = 'scripts/ci-required-scope.json'
    version = config.get('ordinary_scope_config_slice_version')
    if target not in paths or not comparisons or version != 2:
        return ()
    try:
        per_comparison_rules = []
        tree_cache = {}
        for before, after in comparisons:
            old_raw = _git_regular_blob_bytes(before, target, repo=repo)
            new_raw = _git_regular_blob_bytes(after, target, repo=repo)
            if old_raw is None or new_raw is None:
                return ()
            old_cfg = validate_config(_strict_json_object(old_raw))
            new_cfg = validate_config(_strict_json_object(new_raw))
            if old_cfg.get('rules') != new_cfg.get('rules'):
                diff_res = _controlled_rules_diff(
                    old_cfg['rules'], new_cfg['rules'], before, after, tree_cache, repo=repo)
                if diff_res is None:
                    return ()
                per_comparison_rules.append(diff_res[1])
            else:
                per_comparison_rules.append([])
        common_rule_keys = None
        rule_by_key = {}
        for pair_rules in per_comparison_rules:
            keys = set()
            for r in pair_rules:
                k = json.dumps(r, sort_keys=True)
                keys.add(k)
                rule_by_key[k] = r
            common_rule_keys = keys if common_rule_keys is None else (common_rule_keys & keys)
        return tuple(rule_by_key[k] for k in sorted(common_rule_keys or ()))
    except (OSError, subprocess.CalledProcessError, ValueError, KeyError, TypeError, UnicodeError):
        return ()


_ALLOWED_STANDALONE_WORKSPACE_EXCLUDES = frozenset({'tools/oasis7-ci', 'third_party/oasis7-ci'})


def _strict_toml_equal(left, right):
    if type(left) is not type(right):
        return False
    if isinstance(left, dict):
        return (left.keys() == right.keys()
                and all(_strict_toml_equal(left[key], right[key]) for key in left))
    if isinstance(left, list):
        return (len(left) == len(right)
                and all(_strict_toml_equal(a, b) for a, b in zip(left, right)))
    return left == right


def _is_scoped_root_cargo_exclude_addition(comparisons, root_dirs, *, repo=None):
    if not comparisons or any(
        d == item or d.startswith(item + '/') or item.startswith(d + '/')
        for d in root_dirs if d
        for item in _ALLOWED_STANDALONE_WORKSPACE_EXCLUDES
    ):
        return False
    saw_addition = False
    for before, after in comparisons:
        old_raw = _git_regular_blob_bytes(before, 'Cargo.toml', repo=repo)
        new_raw = _git_regular_blob_bytes(after, 'Cargo.toml', repo=repo)
        if old_raw is None or new_raw is None:
            return False
        if old_raw == new_raw:
            continue
        old_toml = tomllib.loads(old_raw.decode('utf-8'))
        new_toml = tomllib.loads(new_raw.decode('utf-8'))
        old_ws = old_toml.get('workspace')
        new_ws = new_toml.get('workspace')
        if not isinstance(old_ws, dict) or not isinstance(new_ws, dict) or 'exclude' not in new_ws:
            return False
        old_exclude = old_ws.get('exclude', [])
        new_exclude = new_ws['exclude']
        if (not isinstance(old_exclude, list) or not isinstance(new_exclude, list)
                or not all(type(item) is str for item in old_exclude)
                or not all(type(item) is str for item in new_exclude)
                or len(old_exclude) != len(set(old_exclude))
                or len(new_exclude) != len(set(new_exclude))):
            return False
        old_set = set(old_exclude)
        new_set = set(new_exclude)
        if not old_set.issubset(new_set):
            return False
        added = new_set - old_set
        if not added or not added.issubset(_ALLOWED_STANDALONE_WORKSPACE_EXCLUDES):
            return False
        old_rest = dict(old_toml, workspace={k: v for k, v in old_ws.items() if k != 'exclude'})
        new_rest = dict(new_toml, workspace={k: v for k, v in new_ws.items() if k != 'exclude'})
        if not _strict_toml_equal(old_rest, new_rest):
            return False
        saw_addition = True
    return saw_addition


def _classify_standalone_cargo_path(path, config=None):
    if (not isinstance(path, str) or posixpath.normpath(path) != path
            or path.startswith('/') or '..' in path.split('/')
            or any(ch in path for ch in ('\\', '*', '?', '[', ']'))):
        return None
    scopes = (config.get('standalone_cargo_manifest_scopes') if isinstance(config, dict) else None) or _DEFAULT_SCOPE_CONFIG.get('standalone_cargo_manifest_scopes', {})
    parts = path.split('/')
    if parts[-1] not in ('Cargo.toml', 'Cargo.lock'):
        return None
    if len(parts) == 4 and parts[:2] == ['crates', 'oasis7_builtin_wasm_modules'] and parts[2] and parts[2] != '_templates':
        groups = {'rust_baseline', 'cargo_tooling_contracts', 'distfs', 'oasis7_required', 'workspace_support'}
        if parts[2] == 'm1_power_storage':
            groups.add('launcher_web')
        return groups, set(scopes.get('builtin_wasm_module_packages', ()))
    if path in {
        'tools/oasis7-command-center/Cargo.toml',
        'tools/oasis7-command-center/Cargo.lock',
        'tools/oasis7-command-center/core/Cargo.toml',
        'tools/oasis7-command-center/src-tauri/Cargo.toml',
    }:
        return {'rust_baseline', 'cargo_tooling_contracts'}, set()
    if path in {
        'tools/oasis7-ci/Cargo.toml',
        'tools/oasis7-ci/Cargo.lock',
        'third_party/oasis7-ci/Cargo.toml',
        'third_party/oasis7-ci/Cargo.lock',
    } or (
        len(parts) == 5
        and path.startswith('third_party/oasis7-ci/vendor/')
        and parts[3]
        and parts[4] == 'Cargo.toml'
    ):
        return {'rust_baseline', 'cargo_tooling_contracts', 'workflow_governance'}, set()
    if path in {
        'tools/wasm_build_suite/templates/minimal_module/Cargo.toml',
        'tools/wasm_build_suite/templates/minimal_module/Cargo.lock',
    }:
        return {'rust_baseline', 'cargo_tooling_contracts', 'workspace_support'}, set(scopes.get('minimal_module_template_packages', ()))
    return None


def standalone_cargo_manifest_selection(config, graphs, graph_refs, comparisons, paths, *, repo=None):
    """Scope non-root-workspace standalone manifests/lockfiles only after proving root isolation."""
    version = config.get('standalone_cargo_manifest_scope_version')
    unique_refs = list(dict.fromkeys(graph_refs))
    if (not comparisons or not graphs or len(graphs) != len(unique_refs)
            or type(version) is not int or version != STANDALONE_CARGO_MANIFEST_SCOPE_VERSION):
        return {}
    classified = {}
    for path in paths:
        if posixpath.basename(path) in ('Cargo.toml', 'Cargo.lock'):
            entry = _classify_standalone_cargo_path(path, config)
            if entry is not None:
                classified[path] = entry
    has_root_manifest = 'Cargo.toml' in paths
    if not classified and not has_root_manifest:
        return {}
    try:
        root_dirs = {directory for manifests, _, _ in graphs for directory, _ in manifests.values()}
        for ref in unique_refs:
            raw_root = _git_regular_blob_bytes(ref, 'Cargo.toml', repo=repo)
            if raw_root is None:
                return {}
            root_toml = tomllib.loads(raw_root.decode('utf-8'))
            workspace = root_toml.get('workspace', {})
            for dep in workspace.get('dependencies', {}).values():
                if isinstance(dep, dict) and isinstance(dep.get('path'), str):
                    root_dirs.add(posixpath.normpath(dep['path']))
            for registry in root_toml.get('patch', {}).values():
                if isinstance(registry, dict):
                    for dep in registry.values():
                        if isinstance(dep, dict) and isinstance(dep.get('path'), str):
                            root_dirs.add(posixpath.normpath(dep['path']))
        if has_root_manifest:
            if not _is_scoped_root_cargo_exclude_addition(comparisons, root_dirs, repo=repo):
                return {}
            classified['Cargo.toml'] = (
                {'rust_baseline', 'cargo_tooling_contracts', 'workflow_governance'},
                set(),
            )
        for path in classified:
            if path == 'Cargo.toml':
                continue
            directory = posixpath.dirname(path)
            if directory in root_dirs:
                return {}
            for before, after in comparisons:
                for rev in (before, after):
                    raw = _git_regular_blob_bytes(rev, path, repo=repo)
                    if raw is None:
                        continue
                    parsed = tomllib.loads(raw.decode('utf-8'))
                    if path.endswith('Cargo.toml') and 'patch' in parsed:
                        return {}
        return classified
    except (OSError, subprocess.CalledProcessError, ValueError, KeyError, TypeError, UnicodeError):
        return {}


def _strip_member_normal_dev_deps(manifest, *, allow_scoped_target_deps=False):
    stripped = {key: value for key, value in manifest.items() if key not in ('dependencies', 'dev-dependencies')}
    if allow_scoped_target_deps and 'target' in stripped and isinstance(stripped['target'], dict):
        rem_target = {}
        for cfg_key, cfg_table in stripped['target'].items():
            if cfg_key in SCOPED_MEMBER_TARGET_CFGS and isinstance(cfg_table, dict):
                rem_cfg = {key: value for key, value in cfg_table.items()
                           if key not in ('dependencies', 'dev-dependencies')}
                if rem_cfg:
                    rem_target[cfg_key] = rem_cfg
            else:
                rem_target[cfg_key] = cfg_table
        if rem_target or any(cfg_key not in SCOPED_MEMBER_TARGET_CFGS for cfg_key in stripped['target']):
            stripped['target'] = rem_target
        else:
            stripped.pop('target', None)
    return stripped


def _optional_member_deps(manifest, *, allow_scoped_target_deps=False):
    deps = manifest.get('dependencies')
    optional = (
        {('', key): value for key, value in deps.items()
         if isinstance(value, dict) and value.get('optional') is True}
        if isinstance(deps, dict) else {}
    )
    if allow_scoped_target_deps and isinstance(manifest.get('target'), dict):
        for cfg_key, cfg_table in manifest['target'].items():
            if cfg_key not in SCOPED_MEMBER_TARGET_CFGS or not isinstance(cfg_table, dict):
                continue
            target_deps = cfg_table.get('dependencies')
            if isinstance(target_deps, dict):
                for key, value in target_deps.items():
                    if isinstance(value, dict) and value.get('optional') is True:
                        optional[(cfg_key, key)] = value
    return optional


def _validate_dep_table(table, kind, directory, by_directory, workspace_dep_keys):
    if table is None:
        return True
    if not isinstance(table, dict):
        return False
    for alias, spec in table.items():
        if not isinstance(alias, str) or not alias:
            return False
        if isinstance(spec, str):
            continue
        if not isinstance(spec, dict):
            return False
        if 'optional' in spec and (type(spec['optional']) is not bool
                                   or (kind == 'dev-dependencies' and spec['optional'])):
            return False
        if any(key in spec for key in ('git', 'registry', 'registry-index')):
            return False
        if spec.get('workspace') is True:
            if alias not in workspace_dep_keys or 'path' in spec:
                return False
            continue
        if 'path' in spec:
            raw_path = spec['path']
            if not isinstance(raw_path, str) or not raw_path or posixpath.isabs(raw_path) or '\\' in raw_path:
                return False
            target_dir = posixpath.normpath(posixpath.join(directory, raw_path))
            target_pkg = by_directory.get(target_dir)
            if target_pkg is None or spec.get('package', target_pkg) != target_pkg:
                return False
    return True


def _validate_member_dep_specs(manifest, directory, by_directory, workspace_dep_keys, *,
                               allow_scoped_target_deps=False):
    for kind in ('dependencies', 'dev-dependencies'):
        if not _validate_dep_table(manifest.get(kind), kind, directory, by_directory, workspace_dep_keys):
            return False
    if allow_scoped_target_deps and 'target' in manifest:
        target_tables = manifest['target']
        if not isinstance(target_tables, dict):
            return False
        for cfg_key, cfg_table in target_tables.items():
            if not isinstance(cfg_key, str) or not isinstance(cfg_table, dict):
                return False
            if cfg_key not in SCOPED_MEMBER_TARGET_CFGS:
                continue
            for kind in ('dependencies', 'dev-dependencies'):
                if not _validate_dep_table(cfg_table.get(kind), kind, directory, by_directory, workspace_dep_keys):
                    return False
    return True


def workspace_member_cargo_manifest_selection(config, graphs, graph_refs, comparisons, paths,
                                              standalone_manifests=None, *, repo=None):
    """Scope root-workspace member normal/dev dependency-edge and matching lockfile updates."""
    version = config.get('workspace_member_cargo_manifest_scope_version')
    unique_refs = list(dict.fromkeys(graph_refs))
    standalone = standalone_manifests or {}
    if (not comparisons or not graphs or len(graphs) != len(unique_refs)
            or type(version) is not int or version not in WORKSPACE_MEMBER_CARGO_MANIFEST_SCOPE_VERSIONS):
        return {}
    allow_scoped_target_deps = version >= 2
    allow_reviewed_build_scripts = version >= 3
    reviewed_build_scripts = (
        {entry['package']: (entry['script'], entry['sha256'])
         for entry in config.get('reviewed_member_build_scripts', ())
         if isinstance(entry, dict)
         and isinstance(entry.get('package'), str)
         and isinstance(entry.get('script'), str)
         and isinstance(entry.get('sha256'), str)}
        if allow_reviewed_build_scripts else {}
    )
    cargo_paths = [path for path in paths
                   if posixpath.basename(path) in ('Cargo.toml', 'Cargo.lock') and path not in standalone]
    if not cargo_paths:
        return {}
    if 'Cargo.toml' in cargo_paths or any(path.endswith('Cargo.lock') and path != 'Cargo.lock' for path in cargo_paths):
        return {}
    member_manifest_paths = [path for path in cargo_paths if path.endswith('Cargo.toml')]
    has_root_lock = 'Cargo.lock' in cargo_paths
    if not member_manifest_paths:
        return {}
    try:
        all_refs = list(dict.fromkeys([*unique_refs, *(rev for pair in comparisons for rev in pair)]))
        root_blobs = {}
        for ref in all_refs:
            raw_root = _git_regular_blob_bytes(ref, 'Cargo.toml', repo=repo)
            if raw_root is None:
                return {}
            root_blobs[ref] = raw_root
        for before, after in comparisons:
            if root_blobs[before] != root_blobs[after]:
                return {}
        workspace_dep_keys_by_ref = {
            ref: set(tomllib.loads(raw.decode('utf-8')).get('workspace', {}).get('dependencies', {}))
            for ref, raw in root_blobs.items()
        }
        member_dirs = {name: directory for name, (directory, _) in graphs[0][0].items() if directory}
        if not member_dirs:
            return {}
        for manifests, _, _ in graphs[1:]:
            if {name: directory for name, (directory, _) in manifests.items() if directory} != member_dirs:
                return {}
        by_directory = {directory: name for name, directory in member_dirs.items()}
        host_inputs = set().union(*(embedded.get('__host_execution_inputs__', ()) for _, _, embedded in graphs))
        changed_members = set()
        for mpath in member_manifest_paths:
            directory = posixpath.dirname(mpath)
            pkg_name = by_directory.get(directory)
            if pkg_name is None or pkg_name in host_inputs:
                return {}
            parsed_by_ref = {}
            for ref in all_refs:
                raw = _git_regular_blob_bytes(ref, mpath, repo=repo)
                if raw is None:
                    return {}
                parsed = tomllib.loads(raw.decode('utf-8'))
                if any(key in parsed for key in ('workspace', 'patch', 'profile', 'replace')):
                    return {}
                pkg_table = parsed.get('package')
                if not isinstance(pkg_table, dict) or pkg_table.get('name') != pkg_name:
                    return {}
                build_cfg = pkg_table.get('build')
                if build_cfg is not False:
                    if build_cfg is None:
                        rel_build = posixpath.join(directory, 'build.rs')
                        build_blob = _git_regular_blob_bytes(ref, rel_build, repo=repo)
                        has_build = build_blob is not None
                    elif (isinstance(build_cfg, str) and build_cfg
                          and not posixpath.isabs(build_cfg) and '\\' not in build_cfg):
                        rel_build = posixpath.normpath(posixpath.join(directory, build_cfg))
                        if not (directory and rel_build.startswith(directory + '/')):
                            return {}
                        build_blob = _git_regular_blob_bytes(ref, rel_build, repo=repo)
                        if build_blob is None:
                            return {}
                        has_build = True
                    else:
                        return {}
                    if has_build:
                        reviewed = reviewed_build_scripts.get(pkg_name)
                        if (reviewed is None or rel_build != reviewed[0]
                                or rel_build in paths
                                or hashlib.sha256(build_blob).hexdigest() != reviewed[1]):
                            return {}
                lib_cfg = parsed.get('lib', {})
                if (isinstance(lib_cfg, dict) and (
                        lib_cfg.get('proc-macro') is True or lib_cfg.get('proc_macro') is True
                        or 'proc-macro' in lib_cfg.get('crate-type', ())
                        or 'proc-macro' in lib_cfg.get('crate_type', ()))):
                    return {}
                if not _validate_member_dep_specs(
                        parsed, directory, by_directory, workspace_dep_keys_by_ref[ref],
                        allow_scoped_target_deps=allow_scoped_target_deps):
                    return {}
                parsed_by_ref[ref] = parsed
            for before, after in comparisons:
                if (_strip_member_normal_dev_deps(parsed_by_ref[before],
                                                  allow_scoped_target_deps=allow_scoped_target_deps)
                        != _strip_member_normal_dev_deps(parsed_by_ref[after],
                                                         allow_scoped_target_deps=allow_scoped_target_deps)
                        or _optional_member_deps(parsed_by_ref[before],
                                                 allow_scoped_target_deps=allow_scoped_target_deps)
                        != _optional_member_deps(parsed_by_ref[after],
                                                 allow_scoped_target_deps=allow_scoped_target_deps)):
                    return {}
            changed_members.add(pkg_name)

        def split_lock_packages(lock_data):
            packages = lock_data.get('package')
            if not isinstance(packages, list):
                return None
            external, members = [], {}
            for entry in packages:
                if not isinstance(entry, dict) or not isinstance(entry.get('name'), str):
                    return None
                is_ws = (entry['name'] in member_dirs
                         and 'source' not in entry and 'checksum' not in entry and 'replace' not in entry)
                if is_ws:
                    if entry['name'] in members:
                        return None
                    members[entry['name']] = entry
                else:
                    external.append(entry)
            return external, members

        for before, after in comparisons:
            raw_before = _git_regular_blob_bytes(before, 'Cargo.lock', repo=repo)
            raw_after = _git_regular_blob_bytes(after, 'Cargo.lock', repo=repo)
            if raw_before == raw_after:
                continue
            if raw_before is None or raw_after is None:
                return {}
            lock_before = tomllib.loads(raw_before.decode('utf-8'))
            lock_after = tomllib.loads(raw_after.decode('utf-8'))
            if ({k: v for k, v in lock_before.items() if k != 'package'}
                    != {k: v for k, v in lock_after.items() if k != 'package'}):
                return {}
            split_before = split_lock_packages(lock_before)
            split_after = split_lock_packages(lock_after)
            if split_before is None or split_after is None:
                return {}
            ext_before, ws_before = split_before
            ext_after, ws_after = split_after
            if ext_before != ext_after or set(ws_before) != set(ws_after):
                return {}
            for name in ws_before:
                if ({k: v for k, v in ws_before[name].items() if k != 'dependencies'}
                        != {k: v for k, v in ws_after[name].items() if k != 'dependencies'}):
                    return {}
                if ws_before[name].get('dependencies', []) != ws_after[name].get('dependencies', []):
                    if name not in changed_members:
                        return {}

        groups = {'rust_baseline', 'cargo_tooling_contracts'}
        result = {mpath: (set(groups), {by_directory[posixpath.dirname(mpath)]})
                  for mpath in member_manifest_paths}
        if has_root_lock:
            lock_owners = set(changed_members)
            for entry in config.get('generated_inputs', ()):
                if (isinstance(entry, dict) and entry.get('package') in member_dirs
                        and 'native-Cargo.lock' in entry.get('outputs', ())):
                    lock_owners.add(entry['package'])
            result['Cargo.lock'] = (set(groups), lock_owners)
        return result
    except (OSError, subprocess.CalledProcessError, ValueError, KeyError, TypeError, UnicodeError):
        return {}


def _scoped_lock_exempt_embedded_owners(config, graphs, graph_refs, comparisons, paths,
                                        member_manifests, *, repo=None):
    """Reviewed external-pin build.rs scripts do not consume internal member lock edges."""
    if 'Cargo.lock' not in member_manifests or not comparisons or not graphs:
        return frozenset()
    version = config.get('workspace_member_cargo_manifest_scope_version')
    if type(version) is not int or version < 3:
        return frozenset()
    _, lock_owners = member_manifests['Cargo.lock']
    native_lock_producers = {
        entry['package']
        for entry in config.get('generated_inputs', ())
        if isinstance(entry, dict) and isinstance(entry.get('package'), str)
        and 'native-Cargo.lock' in entry.get('outputs', ())
    }
    reviewed = {
        entry['package']: (entry['script'], entry['sha256'])
        for entry in config.get('reviewed_member_build_scripts', ())
        if isinstance(entry, dict)
        and isinstance(entry.get('package'), str)
        and isinstance(entry.get('script'), str)
        and isinstance(entry.get('sha256'), str)
    }
    if not reviewed:
        return frozenset()
    try:
        all_refs = list(dict.fromkeys([*graph_refs, *(rev for pair in comparisons for rev in pair)]))
        verified_scripts = {}
        for pkg, (rel_build, expected_sha) in reviewed.items():
            if pkg in lock_owners or pkg in native_lock_producers or rel_build in paths:
                continue
            ok = True
            for ref in all_refs:
                blob = _git_regular_blob_bytes(ref, rel_build, repo=repo)
                if blob is None or hashlib.sha256(blob).hexdigest() != expected_sha:
                    ok = False
                    break
            if ok:
                verified_scripts[pkg] = rel_build
        if not verified_scripts:
            return frozenset()
        exempt = set(verified_scripts)
        for manifests, _, embedded in graphs:
            if 'Cargo.lock' in embedded.get('__rust_include_targets__', set()):
                return frozenset()
            unresolved = (set(embedded.get('__unresolved_embed__', ()))
                          | set(embedded.get('__unresolved_rust_include_owners__', ())))
            exempt -= unresolved
            data_readers = embedded.get('__rust_data_readers__', {}).get('Cargo.lock', set())
            include_data_readers = embedded.get('__private_test_data_readers__', {}).get('Cargo.lock', set())
            lib_readers = embedded.get('__library_readers__', {})
            for pkg in list(exempt):
                if pkg not in manifests:
                    continue
                pkg_dir = manifests[pkg][0]
                rel_build = verified_scripts[pkg]
                pkg_readers = {
                    rpath for rpath in data_readers
                    if (pkg_dir and rpath.startswith(pkg_dir + '/'))
                    or (not pkg_dir and rpath.startswith(('src/', 'tests/', 'examples/', 'benches/')))
                    or any((not d or rpath.startswith(d + '/')) and pkg in readers
                           for d, readers in lib_readers.items())
                }
                if not pkg_readers or pkg_readers != {rel_build} or (pkg_readers & include_data_readers):
                    exempt.discard(pkg)
        return frozenset(exempt)
    except (OSError, subprocess.CalledProcessError, ValueError, KeyError, TypeError, UnicodeError):
        return frozenset()


def independent_target_input(path, directory, manifest):
    """These Cargo target roots do not form part of the package library."""
    relative = posixpath.relpath(path, directory or '.')
    roots = ('src/bin/', 'tests/', 'examples/', 'benches/')
    if not relative.startswith(roots):
        return False
    library = manifest.get('lib', {}).get('path', 'src/lib.rs')
    return not library.startswith(roots)


def integration_test_targets(sources, directory, manifest):
    """Resolve executable identities, separately from possible Cargo consumers.

    Explicit names/paths override only the matching automatic targets. Unknown
    or ambiguous declarations cannot witness execution; all_cargo_target_roots
    independently retains their possible consumers.
    """
    package, declarations = manifest.get('package', {}), manifest.get('test', [])
    edition = package.get('edition', '2015')
    if edition not in ('2015', '2018', '2021', '2024') or not isinstance(declarations, list):
        return {}
    automatic = package.get('autotests', edition != '2015' or not any(
        kind in manifest for kind in ('lib', 'bin', 'test', 'example', 'bench')))
    if type(automatic) is not bool:
        return {}
    inferred = {}
    prefix = directory + '/' if directory else ''
    for path in sources:
        if not path.startswith(prefix):
            continue
        match = re.fullmatch(r'tests/([^/.][^/]*)(?:\.rs|/main\.rs)', path[len(prefix):])
        if match:
            inferred.setdefault(match[1], []).append(path)
    resolved, explicit_paths = {}, set()
    for declaration in declarations:
        if not isinstance(declaration, dict):
            return {}
        name = declaration.get('name')
        required = declaration.get('required-features', [])
        if (not isinstance(name, str) or not name or name in resolved
                or any(type(declaration.get(key, True)) is not bool for key in ('test', 'harness'))
                or not isinstance(required, list) or any(not isinstance(value, str) for value in required)):
            return {}
        if 'path' in declaration:
            path = declaration['path']
            if not isinstance(path, str) or not path or posixpath.isabs(path) or '\\' in path:
                return {}
            root = posixpath.normpath(posixpath.join(directory, path))
        else:
            candidates = inferred.get(name, [])
            if len(candidates) != 1:
                return {}
            root = candidates[0]
        if root not in sources:
            return {}
        resolved[name] = root, declaration
        explicit_paths.add(root)
    if automatic:
        for name, candidates in inferred.items():
            if name in resolved:
                continue
            candidates = [path for path in candidates if path not in explicit_paths]
            if len(candidates) > 1:
                return {}
            if candidates:
                resolved[name] = candidates[0], {}
    return resolved


def known_test_target_root(path, directory, manifest, integration_targets):
    """Only standalone Cargo roots can prove that no external mod cfg applies."""
    relative = posixpath.relpath(path, directory or '.')
    package, library = manifest.get('package', {}), manifest.get('lib', {})
    if (('lib' in manifest or package.get('autolib', True)) and library.get('test', True)
            and library.get('harness', True)
            and relative == posixpath.normpath(library.get('path', 'src/lib.rs'))):
        return True
    if any(path == root and declaration.get('test', True) and declaration.get('harness', True)
           and not declaration.get('required-features') for root, declaration in integration_targets.values()):
        return True
    for kind in ('bin',):
        targets = manifest.get(kind, [])
        if any(target.get('path') and relative == posixpath.normpath(target['path'])
               and target.get('test', True) and target.get('harness', True)
               and not target.get('required-features') for target in targets):
            return True
        # Explicit declarations can override automatic target test settings.
        if targets or not package.get('auto' + kind + 's', True):
            continue
        pattern = r'src/(?:main\.rs|bin/[^/.][^/]*(?:\.rs|/main\.rs))'
        if re.fullmatch(pattern, relative):
            return True
    return False


def production_target_roots(sources, directories, manifests):
    """Actual lib/bin roots, independently of test harness and feature settings."""
    roots, explicit = set(), set()
    for package, manifest in manifests.items():
        if package not in directories:
            continue
        directory = directories[package]
        metadata = manifest.get('package', {})
        if 'lib' in manifest or metadata.get('autolib', True):
            root = posixpath.normpath(posixpath.join(directory,
                                     manifest.get('lib', {}).get('path', 'src/lib.rs')))
            roots.add(root)
            if 'path' in manifest.get('lib', {}):
                explicit.add(root)
        for target in manifest.get('bin', []):
            candidates = ([target['path']] if 'path' in target else
                          ['src/main.rs', 'src/bin/' + target['name'] + '.rs',
                           'src/bin/' + target['name'] + '/main.rs'])
            roots.update(posixpath.normpath(posixpath.join(directory, candidate)) for candidate in candidates)
            if 'path' in target:
                explicit.add(posixpath.normpath(posixpath.join(directory, target['path'])))
        if metadata.get('autobins', True):
            prefix = directory + '/' if directory else ''
            roots.update(candidate for candidate in sources if candidate.startswith(prefix) and re.fullmatch(
                r'src/(?:main\.rs|bin/[^/.][^/]*(?:\.rs|/main\.rs))', candidate[len(prefix):]))
    # An explicit non-.rs or otherwise unparsed root is still a possible
    # production reader. Its absence must not prove portable exclusion.
    return roots.intersection(sources) | explicit


def build_script_roots(sources, directories, manifests):
    roots = set()
    for package, manifest in manifests.items():
        if package not in directories:
            continue
        build = manifest.get('package', {}).get('build', 'build.rs')
        if build is False:
            continue
        root = posixpath.normpath(posixpath.join(directories[package],
                                 build if isinstance(build, str) else 'build.rs'))
        if root in sources or isinstance(manifest.get('package', {}).get('build'), str):
            roots.add(root)
    return roots


def all_cargo_target_roots(sources, directories, manifests):
    """Possible Cargo roots, including targets outside the selected test driver.

    Disabled harnesses and required features cannot make an alternate consumer
    disappear. Explicit custom/non-Rust paths remain roots even when unreadable.
    """
    roots = {}
    for package, manifest in manifests.items():
        directory = directories[package]

        def register(relative, kind, name, explicit=False):
            path = posixpath.normpath(posixpath.join(directory, relative))
            if explicit or path in sources:
                roots.setdefault(path, set()).add((package, kind, name))

        metadata = manifest.get('package', {})
        library = manifest.get('lib', {})
        if 'lib' in manifest or metadata.get('autolib', True):
            register(library.get('path', 'src/lib.rs'), 'lib',
                     library.get('name', package.replace('-', '_')), 'path' in library)
        for kind, folder, auto in (('bin', 'src/bin', 'autobins'), ('test', 'tests', 'autotests'),
                                   ('example', 'examples', 'autoexamples'), ('bench', 'benches', 'autobenches')):
            for item in manifest.get(kind, []):
                name = item['name']
                if 'path' in item:
                    register(item['path'], kind, name, True)
                else:
                    for candidate in (folder + '/' + name + '.rs', folder + '/' + name + '/main.rs'):
                        register(candidate, kind, name)
                    if kind == 'bin':
                        register('src/main.rs', kind, name)
            if metadata.get(auto, True):
                prefix = directory + '/' if directory else ''
                for path in sources:
                    if not path.startswith(prefix):
                        continue
                    relative = path[len(prefix):]
                    match = re.fullmatch(re.escape(folder) + r'/([^/.][^/]*)(?:\.rs|/main\.rs)', relative)
                    if match:
                        register(relative, kind, match[1])
                if kind == 'bin':
                    register('src/main.rs', kind, package)
    return roots


def scheduled_viewer_production_binary(config, inputs):
    """Resolve a trusted logical build name through this immutable Cargo tree.

    The plan forces this exact production build and its artifact verification;
    a candidate capability declaration alone is never compilation evidence.
    """
    name = config.get('artifact_build_contracts', {}).get('viewer_binary', {}).get('bin')
    if not isinstance(name, str) or not re.fullmatch(r'[A-Za-z0-9_][A-Za-z0-9_-]*', name):
        return None
    owners = [(package, target) for package, manifest in inputs.get('manifests', {}).items()
              for target in manifest.get('bin', []) if target.get('name') == name]
    if len(owners) != 1:
        return None
    package, target = owners[0]
    manifest = inputs['manifests'][package]
    directory = inputs.get('directories', {}).get(package)
    path = target.get('path')
    required = target.get('required-features', [])
    if (directory is None or not isinstance(path, str) or posixpath.isabs(path)
            or posixpath.normpath(path) != path or '..' in path.split('/')
            or posixpath.join(directory, path) not in inputs.get('sources', {})
            or 'test_tier_required' not in manifest.get('features', {})
            or not isinstance(required, list) or any(not isinstance(value, str) for value in required)
            or not set(required) <= default_feature_closure(manifest, initial=['default', 'test_tier_required'])):
        return None
    return dict(version=1, package=package, binary=name,
                features=['test_tier_required'], default_features=True)


def scheduled_viewer_default_production_binary(config, inputs):
    # Resolve the same trusted logical name, without borrowing a required build.
    name = config.get('artifact_build_contracts', {}).get('viewer_binary', {}).get('bin')
    owners = [(package, target) for package, manifest in inputs.get('manifests', {}).items()
              for target in manifest.get('bin', []) if target.get('name') == name]
    if not isinstance(name, str) or not re.fullmatch(r'[A-Za-z0-9_][A-Za-z0-9_-]*', name) or len(owners) != 1:
        return None
    package, target = owners[0]
    manifest = inputs['manifests'][package]
    path, directory = target.get('path'), inputs.get('directories', {}).get(package)
    features = target.get('required-features', [])
    if (not isinstance(path, str) or directory is None or posixpath.isabs(path)
            or posixpath.normpath(path) != path or '..' in path.split('/')
            or posixpath.join(directory, path) not in inputs.get('sources', {})
            or not isinstance(features, list) or any(not isinstance(value, str)
                or not re.fullmatch(r'[A-Za-z0-9_][A-Za-z0-9_-]*', value) for value in features)
            or not set(features) <= set(manifest.get('features', {}))
            or set(features) & {'test_tier_required', 'test_tier_full'}):
        return None
    enabled = default_feature_closure(manifest, initial=['default', *features])
    if enabled & {'test_tier_required', 'test_tier_full'}:
        return None
    return dict(version=1, package=package, binary=name, features=sorted(set(features)),
                enabled_features=sorted(enabled), default_features=True)


def default_feature_closure(manifest, *, initial=None):
    features = manifest.get('features', {})
    enabled, pending = set(), (list(initial) if initial is not None else
                               ['default'] if 'default' in features else [])
    while pending:
        name = pending.pop()
        if name in enabled or name not in features:
            continue
        enabled.add(name)
        values = features[name]
        if not isinstance(values, list) or any(not isinstance(value, str) for value in values):
            raise ValueError('invalid Cargo default feature closure')
        pending.extend(value for value in values if value in features)
    return enabled


def rust_literal_path(value):
    """Decode exact unescaped/raw path literals via sibling ci_engine."""
    return _load_sibling_ci_engine().rust_literal_path(value)


def rust_source_inputs(source, return_tokens=False, with_module_paths=False, with_module_safety=False):
    """Read literal tokens and real include calls via sibling ci_engine."""
    return _load_sibling_ci_engine().scan_rust_source_inputs(
        source, return_tokens=return_tokens, with_module_paths=with_module_paths, with_module_safety=with_module_safety)


class GitSourceCache:
    """One selection's immutable blob bytes and context-free Rust input scans.

    Paths, modes, manifests, generated-output permissions and consumer edges are
    still interpreted separately for every Git tree. No ref name or worktree
    content is a cache key, and no state survives a select() invocation.
    """

    def __init__(self, *, repo=None, private_test_contract=False):
        self.repo = repo
        self.private_test_contract = private_test_contract
        self.blobs = {}
        self.rust_inputs = {}
        self.opaque_modules = {}
        self.private_data_literals = {}

    def load(self, oids):
        missing = list(dict.fromkeys(oid for oid in oids if oid not in self.blobs))
        if not missing:
            return
        data = subprocess.check_output(['git', *(['-C', str(self.repo)] if self.repo is not None else []),
                                        'cat-file', '--batch'],
                                       input=b''.join(oid + b'\n' for oid in missing))
        fetched, offset = {}, 0
        for oid in missing:
            end = data.find(b'\n', offset)
            fields = data[offset:end].split() if end >= offset else []
            if (len(fields) != 3 or fields[:2] != [oid, b'blob']
                    or not fields[2].isdigit()):
                raise ValueError('invalid Git blob batch header')
            size = int(fields[2])
            start, offset = end + 1, end + 1 + size
            if data[offset:offset + 1] != b'\n':
                raise ValueError('incomplete Git blob batch body')
            fetched[oid] = data[start:offset]
            offset += 1
        if offset != len(data):
            raise ValueError('unexpected trailing Git blob batch data')
        self.blobs.update(fetched)

    def inputs(self, oid):
        if oid not in self.rust_inputs:
            details = rust_source_inputs(self.blobs[oid].decode('utf-8', 'replace'),
                                         with_module_paths=True, with_module_safety=self.private_test_contract)
            literals, calls, uncertain = details[:3]
            opaque, data_literals = details[3:] if self.private_test_contract else (False, ())
            self.rust_inputs[oid] = (tuple(literals),
                                    tuple(MappingProxyType(call) for call in calls), uncertain)
            self.opaque_modules[oid] = opaque
            self.private_data_literals[oid] = data_literals
        return self.rust_inputs[oid]


def cargo_graph(ref, generated_inputs=(), *, source_cache=None, policy_ref=None, repo=None, vendor_only=False):
    """Resolve workspace path edges including dev/build/target and renamed dependencies.

    Optional dependencies are included conservatively, so no feature combination is lost.
    Unsupported/ambiguous workspace relationships widen selection rather than reject work.
    """
    ls_paths = ('--', 'Cargo.toml', 'vendor') if vendor_only else ()
    records = git('ls-tree', '-r', '-z', ref, *ls_paths, repo=repo).split(b'\0')
    entries = []
    blob_modes = {}
    tracked_paths = set()
    symlink_paths = set()
    for record in records:
        if not record:
            continue
        identity, path = record.split(b'\t', 1)
        mode, kind, oid = identity.split()
        tracked_paths.add(path.decode('utf-8', 'surrogateescape'))
        if mode == b'120000':
            symlink_paths.add(path.decode('utf-8', 'surrogateescape'))
        if kind == b'blob' and (path.endswith(b'Cargo.toml') or path.endswith(b'.rs')):
            entries.append((oid, path.decode('utf-8', 'surrogateescape')))
            blob_modes[path.decode('utf-8', 'surrogateescape')] = mode
    source_cache = source_cache if source_cache is not None else GitSourceCache(repo=repo)
    source_cache.load(oid for oid, _ in entries)
    blob_oids = {path: oid for oid, path in entries}
    blobs = {path: source_cache.blobs[oid] for oid, path in entries}
    paths = list(blobs)
    root = tomllib.loads(blobs['Cargo.toml'].decode())
    workspace = root.get('workspace', {})
    members = workspace.get('members', [])
    excludes = workspace.get('exclude', [])
    if any(path == _PRISTINE_RING or path.startswith(_PRISTINE_RING + '/') for path in tracked_paths):
        _verify_pristine_ring(ref, root, policy_ref or ref, source_cache)
    manifests = {}
    for path in paths:
        if not path.endswith('Cargo.toml'):
            continue
        if vendor_only and path == 'Cargo.toml':
            continue
        directory = posixpath.dirname(path)
        if directory == _SCOPED_RUSTLS:
            # Keep the real WorldService edge in the graph without declaring
            # this deliberately excluded standalone crate a workspace member.
            if directory not in {posixpath.normpath(entry) for entry in excludes}:
                raise ScopedVendorTopologyError('scoped Rustls is not excluded from the Cargo workspace')
            _scoped_rustls_consumer(ref, root, policy_ref or ref, repo=repo)
            _verify_scoped_rustls_file_inventory(ref, policy_ref or ref, source_cache)
        elif directory == _SCOPED_H2:
            if directory not in {posixpath.normpath(entry) for entry in excludes}:
                raise ScopedVendorTopologyError('scoped h2 is not excluded from the Cargo workspace')
            _verify_scoped_h2(ref, root, policy_ref or ref, source_cache)
        elif path != 'Cargo.toml' and (not any(fnmatch.fnmatchcase(directory, m.rstrip('/')) for m in members)
                                    or any(fnmatch.fnmatchcase(directory, e.rstrip('/')) for e in excludes)):
            continue
        manifest = tomllib.loads(blobs[path].decode())
        package = manifest.get('package')
        if directory == _SCOPED_RUSTLS and (not package or package.get('name') != 'rustls'
                                            or package.get('version') != '0.23.46'):
            raise ScopedVendorTopologyError('scoped Rustls manifest identity mismatch')
        if not package:
            continue
        if package.get('edition') == {'workspace': True}:
            # Resolve against this Git tree, never the mutable checkout or a
            # guessed modern edition. A missing inheritance value widens scope.
            package['edition'] = workspace.get('package', {}).get('edition')
            if package['edition'] not in ('2015', '2018', '2021', '2024'):
                raise ValueError('unknown inherited package edition')
        name = package['name']
        if name in manifests:
            raise ValueError('duplicate package name')
        manifests[name] = (directory, manifest)
    if not manifests and not vendor_only:
        raise ValueError('no workspace packages')
    # Trust only reviewed, self-contained producers whose repository inputs are
    # covered by CONTROL. Check the actual build entry and bytes at every ref;
    # a stale file left behind after switching generators is not authoritative.
    generated_outputs, trusted_producers = {}, set()
    for entry in generated_inputs:
        if entry['package'] not in manifests:
            continue
        directory, manifest = manifests[entry['package']]
        build = manifest['package'].get('build', 'build.rs')
        if not isinstance(build, str) or not build:
            continue
        producer = posixpath.normpath(posixpath.join(directory, build))
        if (producer != entry['producer']
                or (directory and not producer.startswith(directory + '/'))
                or not any(fnmatch.fnmatchcase(producer, pattern) for pattern in CONTROL)):
            continue
        contents = blobs.get(producer)
        if (contents is None or blob_modes.get(producer) not in (b'100644', b'100755')
                or hashlib.sha256(contents).hexdigest() != entry['producer_sha256']):
            continue
        generated_outputs[entry['package']] = set(entry['outputs'])
        trusted_producers.add(producer)
    by_directory = {directory: name for name, (directory, _) in manifests.items()}
    reverse = {name: set() for name in manifests}
    dependency_edges = set()
    host_execution_targets = {name for name, (_, manifest) in manifests.items()
                              if manifest.get('lib', {}).get('proc-macro') is True
                              or manifest.get('lib', {}).get('proc_macro') is True
                              or 'proc-macro' in manifest.get('lib', {}).get('crate-type', [])
                              or 'proc-macro' in manifest.get('lib', {}).get('crate_type', [])}
    workspace_dependencies = workspace.get('dependencies', {})
    for name, (directory, manifest) in manifests.items():
        tables = [manifest, *manifest.get('target', {}).values()]
        for table in tables:
            for kind in ('dependencies', 'dev-dependencies', 'build-dependencies'):
                for alias, dependency in table.get(kind, {}).items():
                    if not isinstance(dependency, dict):
                        continue
                    inherited = dependency.get('workspace') is True
                    if inherited:
                        if alias not in workspace_dependencies:
                            raise ValueError('missing inherited dependency')
                        dependency = workspace_dependencies[alias]
                    if not isinstance(dependency, dict) or 'path' not in dependency:
                        continue
                    target_directory = posixpath.normpath(posixpath.join('' if inherited else directory, dependency['path']))
                    target = by_directory.get(target_directory)
                    if target is None:
                        # External local packages may be shared generators/consumers.
                        raise ValueError('path dependency outside resolved workspace')
                    if dependency.get('package', target) != target:
                        raise ValueError('path dependency identity mismatch')
                    reverse[target].add(name)
                    dependency_edges.add((target, name, {'dependencies': 'normal',
                                                        'dev-dependencies': 'dev',
                                                        'build-dependencies': 'build'}[kind]))
                    if kind == 'build-dependencies':
                        host_execution_targets.add(target)
    # A library may explicitly import a nominally independent target source.
    # Widen the whole referenced directory, including implicit child modules.
    library_directories = set()
    library_readers = {}
    source_inputs = {}

    def inputs(path):
        if path not in source_inputs:
            try:
                source_inputs[path] = source_cache.inputs(blob_oids[path])
            except ValueError as error:
                raise ValueError(f'{path}: {error}') from error
        return source_inputs[path]

    source_owners = {path: {n for n, (d, _) in manifests.items()
                          if d and path.startswith(d + '/')}
                     for path in paths if path.endswith('.rs')}
    while True:
        before = (set(library_directories), {d: frozenset(readers) for d, readers in library_readers.items()})
        for path, owners in source_owners.items():
            source = blobs[path].decode('utf-8', 'replace')
            owners = owners | {reader for d, readers in library_readers.items()
                               if (not d or path.startswith(d + '/')) for reader in readers}
            library_owners = {n for n in owners
                              if not independent_target_input(path, *manifests[n])
                              or any(not d or path.startswith(d + '/') for d in library_directories)}
            if not library_owners:
                continue
            literals, includes = inputs(path)[:2]
            for token in literals:
                for owner in library_owners:
                    directory = manifests[owner][0]
                    for root in ('', directory, posixpath.dirname(path)):
                        candidate = posixpath.normpath(posixpath.join(root, token.lstrip('/')))
                        if candidate in source_owners:
                            parent = posixpath.dirname(candidate)
                            library_directories.add(parent)
                            library_readers.setdefault(parent, set()).update(library_owners)
            if re.search(r'\bmod\s+bin\s*[;{]', source):
                for owner in library_owners:
                    library_directories.add(manifests[owner][0] + '/src/bin')
            # A computed include/path can reach any target source. Keep all edges.
            if (any(call['kind'] not in ('literal', 'manifest') for call in includes)
                    or re.search(r'#\[(?:path|cfg_attr\([^;\n]*,\s*path)\s*=\s*(?![\s"])[A-Za-z_]', source)):
                for owner in library_owners:
                    library_directories.add(manifests[owner][0])
        if (library_directories, {d: frozenset(readers) for d, readers in library_readers.items()}) == before:
            break
    leaf_inputs = {path for path, owners in source_owners.items() if owners
                   and all(independent_target_input(path, *manifests[n]) for n in owners)
                   and not any(not d or path.startswith(d + '/') for d in library_directories)}
    # Embedded inputs retain whether their reader is a library or a leaf target.
    embedded = {}
    library_embeds = {}
    data_readers, private_data_readers, unresolved_data_readers = {}, {}, set()
    included_sources, unresolved_source_owners, uncertain_includes = set(), set(), set()

    for path in paths:
        owners = [n for n, (d, _) in manifests.items()
                  if (d and path.startswith(d + '/')) or (not d and path.startswith(('src/', 'tests/', 'examples/', 'benches/')))]
        owners = sorted(set(owners) | {reader for directory, readers in library_readers.items()
                                       if (not directory or path.startswith(directory + '/')) for reader in readers})
        if not path.endswith('.rs') or not owners:
            continue
        literals, includes = inputs(path)[:2]
        library_owners = set(owners) if path not in leaf_inputs else set()
        for call in includes:
            if call['macro'] == 'include':
                if call['kind'] == 'literal':
                    included_sources.add(posixpath.normpath(posixpath.join(posixpath.dirname(path), call['path'])))
                else:
                    unresolved_source_owners.update(owners)
                    if call['kind'] == 'unknown':
                        uncertain_includes.add(path)
                continue
            if call['kind'] == 'literal':
                candidate = posixpath.normpath(posixpath.join(posixpath.dirname(path), call['path']))
                embedded.setdefault(candidate, set()).update(owners)
                library_embeds.setdefault(candidate, set()).update(library_owners)
                data_readers.setdefault(candidate, set()).add(path)
                private_data_readers.setdefault(candidate, set()).add(path)
            elif call['kind'] == 'manifest':
                for owner in owners:
                    directory = manifests[owner][0]
                    candidate = posixpath.normpath(directory + '/' + call['path'].lstrip('/'))
                    embedded.setdefault(candidate, set()).add(owner)
                    if owner in library_owners:
                        library_embeds.setdefault(candidate, set()).add(owner)
                    data_readers.setdefault(candidate, set()).add(path)
                    private_data_readers.setdefault(candidate, set()).add(path)
            else:
                for owner in owners:
                    # Each reader has its own OUT_DIR; one registration cannot
                    # exempt another owner or cancel a different unknown call.
                    known = (call['kind'] == 'generated'
                             and call['path'].startswith('/')
                             and call['path'][1:] in generated_outputs.get(owner, set()))
                    if not known:
                        unresolved_data_readers.add(path)
                        embedded.setdefault('__unresolved_embed__', set()).add(owner)
                        expression = ' '.join(call['expression'].split())[:160]
                        embedded.setdefault('__unresolved_embed_sources__', set()).add(
                            f"{path}:{call['line']} ({owner}): {expression}")
        # Tests often read fixtures through manifest-relative or repo-relative literals.
        for token in literals:
            if '/' not in token or '\\' in token or len(token) > 512:
                continue
            for owner in owners:
                directory = manifests[owner][0]
                for root in ('', directory, posixpath.dirname(path)):
                    candidate = posixpath.normpath(posixpath.join(root, token.lstrip('/')))
                    if candidate in tracked_paths:
                        embedded.setdefault(candidate, set()).add(owner)
                        if owner in library_owners:
                            library_embeds.setdefault(candidate, set()).add(owner)
                        data_readers.setdefault(candidate, set()).add(path)
        # The private-test contract distinguishes actual source mounts from
        # data, while retaining short relative filenames the legacy broad
        # dependency scanner does not classify. Never change its old inventory.
        for token in source_cache.private_data_literals[blob_oids[path]]:
            if not token.endswith('.rs') or '\\' in token or len(token) > 512:
                continue
            for owner in owners:
                for root in ('', manifests[owner][0], posixpath.dirname(path)):
                    candidate = posixpath.normpath(posixpath.join(root, token.lstrip('/')))
                    if candidate in tracked_paths:
                        private_data_readers.setdefault(candidate, set()).add(path)
    embedded['__leaf_inputs__'] = leaf_inputs
    embedded['__library_directories__'] = library_directories
    embedded['__library_readers__'] = library_readers
    embedded['__library_embeds__'] = library_embeds
    # A native-only library can still run on the host as a code generator for
    # a portable consumer. Proc macros also execute on the host through normal
    # dependency edges. Preserve both kinds of transitive generator provenance.
    embedded['__host_execution_inputs__'] = ({package for package in manifests
        if reverse_consumers({package}, reverse) & host_execution_targets} if host_execution_targets else set())
    embedded['__rust_data_readers__'] = data_readers
    embedded['__private_test_data_readers__'] = private_data_readers
    embedded['__unresolved_rust_data_readers__'] = unresolved_data_readers
    # Reuse the exact Git blobs for bounded module-context proofs in fast mode.
    embedded['__rust_sources__'] = {path: content for path, content in blobs.items() if path.endswith('.rs')}
    embedded['__rust_include_targets__'] = included_sources
    embedded['__unresolved_rust_include_owners__'] = unresolved_source_owners
    embedded['__uncertain_module_sources__'] = {path for path, details in source_inputs.items() if details[2]} | uncertain_includes
    embedded['__opaque_test_module_sources__'] = {
        path for path in source_inputs if source_cache.opaque_modules[blob_oids[path]]}
    embedded['__trusted_generated_producers__'] = trusted_producers
    embedded['__symlink_sources__'] = symlink_paths
    embedded['__private_test_input_inventory__'] = source_cache.private_test_contract
    embedded['__all_cargo_manifest_dirs__'] = {posixpath.dirname(path) for path in paths if path.endswith('Cargo.toml')}
    embedded['__dependency_kind_edges__'] = frozenset(dependency_edges)
    return manifests, reverse, embedded


def reverse_consumers(changed, reverse):
    result = set(changed)
    pending = list(changed)
    while pending:
        for consumer in reverse[pending.pop()]:
            if consumer not in result:
                result.add(consumer)
                pending.append(consumer)
    return result



def dependency_kind_shadow_reason(graphs, roots_by_graph):
    """Compare declaration-only hypothetical closures; never authorize narrowing."""
    conservative, hypothetical = set(), set()
    for index, (_, reverse, embedded) in enumerate(graphs):
        roots = roots_by_graph.get(index, ())
        if not roots:
            continue
        edges = embedded.get('__dependency_kind_edges__')
        if edges is None:
            return None
        # Deliberately hypothetical: Cargo invocations, feature unification and
        # non-Cargo inputs have not established any actual terminal-edge proof.
        full, production, tests = _load_sibling_ci_engine().dependency_impact_candidates(
            roots, edges, proven_terminal_dev={edge for edge in edges if edge[2] == 'dev'})
        if full != reverse_consumers(roots, reverse):
            return None
        conservative.update(full)
        hypothetical.update(production | tests)
    difference = conservative - hypothetical
    if difference:
        return (f'dependency kind shadow: hypothetical terminal dev edges would remove '
                f'{len(difference)} of {len(conservative)} reverse consumers; routing unchanged')
    return None


def postgres_test_contract(config):
    """A reviewed real-service runner, never a short-name ignore allowlist."""
    contract = config.get('postgres_test_contract')
    if contract is None:
        return None
    keys = {'version', 'group', 'runner', 'server_version_num', 'module', 'source', 'target', 'case'}
    if not isinstance(contract, dict) or set(contract) not in (keys, keys | {'handoff'}):
        raise ValueError('invalid PostgreSQL test contract')
    target = contract['target']
    if (type(contract['version']) is not int or contract['version'] != 1
            or contract['group'] != 'distfs' or contract['group'] not in config['groups']
            or contract['runner'] != 'scripts/ci-postgres.py'
            or type(contract['server_version_num']) is not int
            or not 170000 <= contract['server_version_num'] < 180000
            or not isinstance(target, dict)
            or set(target) != {'package', 'target_kind', 'target_name', 'default_features', 'features'}
            or target['target_kind'] != 'lib' or target['default_features'] is not True
            or target['features'] != []
            or any(not isinstance(target[key], str)
                   or not re.fullmatch(r'[A-Za-z_][A-Za-z_0-9-]*', target[key])
                   for key in ('package', 'target_name'))
            or 'distfs' not in config['package_groups'].get(target['package'], ())
            or not isinstance(contract['case'], str)
            or not re.fullmatch(r'[A-Za-z_][A-Za-z_0-9]*(?:::[A-Za-z_][A-Za-z_0-9]*)+', contract['case'])):
        raise ValueError('invalid PostgreSQL runner target or case')
    for key in ('module', 'source'):
        path = contract[key]
        if (not isinstance(path, str) or not path.endswith('.rs') or path.startswith('/')
                or posixpath.normpath(path) != path or '..' in path.split('/')
                or any(char in path for char in '\\*?[]\x00')):
            raise ValueError('invalid PostgreSQL source proof path')
    handoff = contract.get('handoff')
    if handoff is not None:
        if (not isinstance(handoff, dict) or set(handoff) != {'package', 'target_name', 'module', 'source'}
                or any(not isinstance(handoff[key], str)
                       or not re.fullmatch(r'[A-Za-z_][A-Za-z_0-9-]*', handoff[key])
                       for key in ('package', 'target_name'))
                or handoff['package'] == target['package']):
            raise ValueError('invalid PostgreSQL handoff contract')
        for key in ('module', 'source'):
            path = handoff[key]
            if (not isinstance(path, str) or not path.endswith('.rs') or path.startswith('/')
                    or posixpath.normpath(path) != path or '..' in path.split('/')
                    or any(char in path for char in '\\*?[]\x00')):
                raise ValueError('invalid PostgreSQL handoff source proof path')
        if (handoff['source'] != handoff['module'][:-3] + '/tests.rs'
                or handoff['module'] == contract['module']
                or handoff['source'] == contract['source']):
            raise ValueError('invalid PostgreSQL handoff source proof path')
    return contract


def postgres_execution_proof(config, plan):
    contract = postgres_test_contract(config)
    if contract is None:
        return
    refs = sorted({plan['architecture']['base'],
                   *(plan[key] for key in ('source_sha', 'tested_sha', 'policy_sha'))})
    paths = [contract[key] for key in ('module', 'source')]
    present = {ref: bool(git('ls-tree', '--name-only', ref, '--', *paths)) for ref in refs}
    handoff = contract.get('handoff')
    handoff_paths = [handoff['module'], handoff['source']] if handoff is not None else []
    handoff_present = ({ref: bool(git('ls-tree', '--name-only', ref, '--', *handoff_paths)) for ref in refs}
                       if handoff is not None else {ref: False for ref in refs})
    source, tested, policy = (plan[key] for key in ('source_sha', 'tested_sha', 'policy_sha'))
    # A fixed historical full run cannot contain tests introduced afterwards.
    # A new deletion or an unrelated branch cannot use this compatibility path.
    historical = (plan.get('execution_profile') in ('periodic-full', 'candidate-full')
                  and source == tested and source != policy
                  and not present[source] and not handoff_present[source]
                  and git('merge-base', source, policy).decode().strip() == source)
    base_contract = {key: value for key, value in contract.items() if key != 'handoff'}
    if handoff is not None and handoff_present[tested] and not present[tested]:
        effective = dict(
            base_contract,
            module=handoff['module'],
            source=handoff['source'],
            target=dict(contract['target'], package=handoff['package'], target_name=handoff['target_name']),
        )
    else:
        effective = base_contract
    plan['postgres_test_contract'] = dict(
        effective,
        required=(any(present.values()) or any(handoff_present.values())) and not historical,
        proof_refs=refs,
    )


def distfs_clippy_target_features_valid(target, featureless_identities):
    """Validate v1 feature arguments against the explicit target capability."""
    identity = tuple(target.get(field) for field in ('package', 'target_kind', 'target_name'))
    return (target.get('features') == ['test_tier_required']
            or (target.get('features') == [] and identity in featureless_identities))


def distfs_clippy_targets(config, *, featureless_only=False):
    """Resolve the trusted handoff proof from the canonical fast target inventory."""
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



def validate_distfs_clippy_commands(config):
    """Validate the exact trusted argv without depending on the checkout shape.

    CI plan selection also runs in minimal synthetic checkouts, which contain
    the policy but not production crate sources. The endpoint identity is
    intentionally fixed here; the candidate executor independently checks the
    real binary source when it consumes the contract.
    """
    commands = config.get('distfs_clippy_commands')
    groups, caps = config.get('package_groups'), config.get('package_capabilities')
    if (type(config.get('distfs_clippy_contract_version')) is not int
            or config['distfs_clippy_contract_version'] != DISTFS_CLIPPY_CONTRACT_VERSION
            or not isinstance(groups, dict) or not isinstance(caps, dict)
            or not isinstance(commands, list) or len(commands) != 2):
        raise ValueError('invalid DistFS Clippy command contract')
    members = [pkg for pkg, owners in groups.items()
               if isinstance(owners, list) and 'distfs' in owners]
    if any(not isinstance(caps.get(pkg), dict)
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
    expected = [arg for pkg in libraries for arg in ('-p', pkg)] + ['--lib']
    endpoint = commands[1]
    if (commands[0] != expected or not isinstance(endpoint, list) or len(endpoint) != 5
            or endpoint[:4] != ['-p', endpoints[0], '--lib', '--bin']
            or type(endpoint[4]) is not str
            or re.fullmatch(r'[a-zA-Z0-9_]+', endpoint[4]) is None
            or endpoint[4] != 'oasis7_durability_endpoint'):
        raise ValueError('invalid DistFS Clippy command argv')


def ordinary_host_docker_targets(config):
    """Trusted exact required integration dependencies; never a test exclusion list."""
    targets = config.get('ordinary_host_docker_targets', [])
    if not isinstance(targets, list):
        raise ValueError('ordinary_host_docker_targets must be a list')
    caps = config.get('package_capabilities')
    ordinary = ({package for package, cap in caps.items()
                 if isinstance(cap, dict) and cap.get('ordinary_package') is True}
                if isinstance(caps, dict) else set(config.get('oasis7_required_packages', ())))
    seen = set()
    for target in targets:
        if (not isinstance(target, dict)
                or set(target) != {'package', 'target_kind', 'target_name'}
                or not isinstance(target['package'], str) or target['package'] not in ordinary
                or target['target_kind'] != 'test'
                or not isinstance(target['target_name'], str)
                or re.fullmatch(r'[A-Za-z_][A-Za-z0-9_-]*', target['target_name']) is None):
            raise ValueError('invalid ordinary host Docker target')
        identity = target['package'], target['target_kind'], target['target_name']
        if identity in seen:
            raise ValueError('duplicate ordinary host Docker target')
        seen.add(identity)
    return targets


def ordinary_selects_host_docker_target(config, plan):
    dependencies = ordinary_host_docker_targets(config)
    packages = set(plan.get('oasis7_required_packages') or ())

    def matches(target, dependency):
        if not isinstance(target, dict):
            return dependency['package'] in packages
        if target.get('package') != dependency['package']:
            return False
        # An incomplete inventory cannot authorize moving work into a no-daemon image.
        return (target.get('target_kind') in (None, 'test')
                and (not target.get('target_name')
                     or target['target_name'] == dependency['target_name']))

    bounded = (type(plan.get('fast_test_inventory_version')) is int
               and plan['fast_test_inventory_version'] == 1
               and plan.get('scope') == 'targeted'
               and plan.get('execution_profile') in ('pr-fast', 'main-fast')
               and plan.get('test_policy_changed') is False)
    fast = plan.get('ordinary_fast_targets')
    for dependency in dependencies:
        # Supplements may add work; they never narrow the original package build.
        for key in ('ordinary_risk_targets', 'ordinary_full_fast_targets'):
            rows = plan.get(key, [])
            if not isinstance(rows, list):
                if dependency['package'] in packages:
                    return True
            elif any(matches(target, dependency) for target in rows):
                return True
        if dependency['package'] in set(plan.get('ordinary_support_handoffs') or ()) | set(plan.get('ordinary_support_deferred') or ()):
            return True  # These owners run --all-targets even beside a bounded inventory.
        if bounded and isinstance(fast, list) and fast:
            if any(matches(target, dependency) for target in fast):
                return True
        elif dependency['package'] in packages:
            return True
    return False


def _is_cargo_build_input_pattern(pattern):
    parts = [part for part in pattern.split('/') if part]
    if not parts:
        return True
    base = parts[-1]
    if base in ('Cargo.toml', 'Cargo.lock', 'build.rs') or base.endswith('.rs'):
        return True
    if 'src' in parts or 'tests' in parts or 'benches' in parts or 'examples' in parts:
        return True
    return False


def _matching_non_cargo_support_profiles(config, path):
    matched = []
    for support_profile, patterns in config.get('workspace_member_non_cargo_support_paths', {}).items():
        if any(fnmatch.fnmatchcase(path, pattern) for pattern in patterns):
            matched.append(support_profile)
    return sorted(matched)


def _all_support_profile_path_patterns(config):
    for key in ('workspace_support_profile_paths', 'workspace_member_non_cargo_support_paths'):
        for patterns in config.get(key, {}).values():
            for pattern in patterns:
                yield pattern


def validate_config(config):
    ordinary_host_docker_targets(config)
    postgres_test_contract(config)
    groups = config['groups']
    if (not isinstance(groups, list) or len(groups) != len(set(groups))
            or not {'baseline', 'rust_baseline', *PLATFORM_GROUPS}.issubset(groups)):
        raise ValueError('invalid group inventory')
    if set(config['resources']) != set(groups):
        raise ValueError('missing resource mapping')
    scoped = config.get('scoped_control_paths', {})
    if not isinstance(scoped, dict):
        raise ValueError('invalid scoped control inventory')
    for path, selected in scoped.items():
        scripts_control = (isinstance(path, str) and path.startswith('scripts/')
                           and (path in SCOPED_PYTHON_TEST_DESTINATIONS
                                or any(fnmatch.fnmatchcase(path, pattern) for pattern in CONTROL)))
        if (not isinstance(path, str) or not (path.startswith('.github/') or scripts_control)
                or path in FORBIDDEN_SCOPED_CONTROL_PATHS
                or path.startswith(FORBIDDEN_SCOPED_CONTROL_PREFIXES)
                or path.endswith('/') or posixpath.normpath(path) != path
                or any(character in path for character in ('\\', '*', '?', '[', ']'))
                or '..' in path.split('/') or any(ord(character) < 32 for character in path)
                or not isinstance(selected, list) or (scripts_control and not selected)
                or any(not isinstance(group, str) or group not in groups for group in selected)
                or len(selected) != len(set(selected))):
            raise ValueError('invalid scoped control path or groups')
    validate_python_control_contracts(config)
    if 'package_capabilities' in config or 'package_capabilities_version' in config:
        if type(config.get('package_capabilities_version')) is not int or config['package_capabilities_version'] != 1:
            raise ValueError('invalid package_capabilities_version')
        engine = _load_sibling_ci_engine()
        engine.validate_package_capabilities_static(
            config.get('package_capabilities'),
            package_groups=config.get('package_groups'),
            known_groups=set(groups),
        )
    for selected in config['package_groups'].values():
        if not selected or not set(selected).issubset(groups):
            raise ValueError('invalid package groups')
    for rule in config['rules']:
        if not rule.get('match') or not set(rule.get('groups', [])).issubset(groups):
            raise ValueError('invalid directory mapping')
        excluded = rule.get('exclude', [])
        if not isinstance(excluded, list) or any(not isinstance(pattern, str) or not pattern for pattern in excluded):
            raise ValueError('invalid directory exclusions')
    profile_paths = config.get('workspace_support_profile_paths', {})
    if not isinstance(profile_paths, dict) or (profile_paths and 'workspace_support' not in groups):
        raise ValueError('invalid workspace support profile paths')
    allowed_support = set(_support_profiles(config))
    for profile, patterns in profile_paths.items():
        if profile not in allowed_support or not isinstance(patterns, list) or not patterns:
            raise ValueError('invalid workspace support profile mapping')
        if any(
                not isinstance(pattern, str) or not pattern
                or posixpath.isabs(pattern) or posixpath.normpath(pattern) != pattern
                or '\\' in pattern or '..' in pattern.split('/')
                for pattern in patterns):
            raise ValueError('invalid workspace support profile path')
        if len(patterns) != len(set(patterns)):
            raise ValueError('duplicate workspace support profile path')
    non_cargo_profile_paths = config.get('workspace_member_non_cargo_support_paths', {})
    if not isinstance(non_cargo_profile_paths, dict) or (
            non_cargo_profile_paths and 'workspace_support' not in groups):
        raise ValueError('invalid workspace member non-Cargo support profile paths')
    for profile, patterns in non_cargo_profile_paths.items():
        if profile not in allowed_support or not isinstance(patterns, list) or not patterns:
            raise ValueError('invalid workspace member non-Cargo support profile mapping')
        if any(
                not isinstance(pattern, str) or not pattern
                or posixpath.isabs(pattern) or posixpath.normpath(pattern) != pattern
                or '\\' in pattern or '..' in pattern.split('/')
                or _is_cargo_build_input_pattern(pattern)
                for pattern in patterns):
            raise ValueError('invalid workspace member non-Cargo support profile path')
        if len(patterns) != len(set(patterns)):
            raise ValueError('duplicate workspace member non-Cargo support profile path')
    generated = config.get('generated_inputs', [])
    if not isinstance(generated, list):
        raise ValueError('invalid generated input inventory')
    packages = set()
    for entry in generated:
        if (not isinstance(entry, dict)
                or set(entry) != {'package', 'producer', 'producer_sha256', 'outputs'}):
            raise ValueError('invalid generated input registration')
        package, producer = entry['package'], entry['producer']
        digest, outputs = entry['producer_sha256'], entry['outputs']
        if (not isinstance(package, str) or not package or package in packages
                or not isinstance(producer, str) or not producer
                or posixpath.isabs(producer) or posixpath.normpath(producer) != producer
                or '\\' in producer or '..' in producer.split('/')
                or not isinstance(digest, str) or not re.fullmatch(r'[0-9a-f]{64}', digest)
                or not isinstance(outputs, list) or not outputs
                or any(not isinstance(name, str) or name in ('.', '..')
                       or not re.fullmatch(r'[A-Za-z0-9_.-]+', name) for name in outputs)
                or len(outputs) != len(set(outputs))):
            raise ValueError('invalid generated input identity')
        packages.add(package)
    reviewed_build = config.get('reviewed_member_build_scripts', [])
    if not isinstance(reviewed_build, list):
        raise ValueError('invalid reviewed member build script inventory')
    reviewed_build_packages = set()
    for entry in reviewed_build:
        if (not isinstance(entry, dict)
                or set(entry) != {'package', 'script', 'sha256'}):
            raise ValueError('invalid reviewed member build script registration')
        package, script, digest = entry['package'], entry['script'], entry['sha256']
        if (not isinstance(package, str) or not package or package in reviewed_build_packages
                or not isinstance(script, str) or not script or not script.endswith('.rs')
                or posixpath.isabs(script) or posixpath.normpath(script) != script
                or '\\' in script or '..' in script.split('/')
                or not isinstance(digest, str) or not re.fullmatch(r'[0-9a-f]{64}', digest)):
            raise ValueError('invalid reviewed member build script identity')
        reviewed_build_packages.add(package)
    if 'formal_full_profiles_only_version' in config:
        if (type(config['formal_full_profiles_only_version']) is not int
                or config['formal_full_profiles_only_version'] != 1
                or config.get('fast_scope_version') != FAST_PLAN_VERSION
                or 'formal_process' not in groups):
            raise ValueError('invalid Formal full-profile capability or inventory')
    if 'formal_deferred_ordinary_cases' in config:
        deferred = config['formal_deferred_ordinary_cases']
        if (config.get('formal_full_profiles_only_version') != 1 or not isinstance(deferred, dict)
                or set(deferred) - {'runtime-tests'}):
            raise ValueError('invalid deferred ordinary Formal inventory')
        for names in deferred.values():
            if (not isinstance(names, list) or not names
                    or any(not isinstance(name, str) or not re.fullmatch(r'\w+(?:::\w+)*', name)
                           for name in names) or len(names) != len(set(names))):
                raise ValueError('invalid deferred ordinary Formal case')
    if 'fast_scope_version' in config:
        if config['fast_scope_version'] != FAST_PLAN_VERSION:
            raise ValueError('unknown fast scope version')
        has_caps = _caps_of(config) is not None
        for key in ('oasis7_required_packages', 'oasis7_required_wasm_packages'):
            if has_caps and key not in config:
                continue
            inventory = config.get(key)
            if (not isinstance(inventory, list) or not inventory
                    or any(not isinstance(name, str) or not re.fullmatch(r'[A-Za-z0-9_-]+', name)
                           for name in inventory)
                    or len(inventory) != len(set(inventory))):
                raise ValueError('invalid ' + key)
        if has_caps and not _ordinary_packages(config):
            raise ValueError('package_capabilities must declare at least one ordinary_package')
        risk_rules = config.get('formal_risk_rules')
        if not isinstance(risk_rules, list):
            raise ValueError('missing formal risk rules')
        for rule in risk_rules:
            if (not isinstance(rule, dict) or not isinstance(rule.get('match'), list)
                    or not rule['match'] or not isinstance(rule.get('suites'), list)
                    or not set(rule['suites']).issubset(FORMAL_SUITES)
                    or len(rule['suites']) != len(set(rule['suites']))
                    or not isinstance(rule.get('reason'), str) or not rule['reason']):
                raise ValueError('invalid formal risk rule')
            for pattern in rule['match']:
                if (not isinstance(pattern, str) or not pattern or posixpath.isabs(pattern)
                        or '..' in pattern.split('/') or '\\' in pattern):
                    raise ValueError('invalid formal risk path')
        fast_paths = config.get('command_center_fast_paths', [])
        if (not isinstance(fast_paths, list) or any(
                not isinstance(pattern, str) or not pattern.startswith('tools/oasis7-command-center/')
                or '..' in pattern.split('/') or '\\' in pattern for pattern in fast_paths)):
            raise ValueError('invalid command center fast paths')
    if 'architecture_build_policy_version' in config:
        version = config['architecture_build_policy_version']
        if (type(version) is not int or version == ARCHITECTURE_BUILD_POLICY_VERSION
                and config.get('fast_execution_version') != FAST_EXECUTION_VERSION):
            raise ValueError('invalid architecture build policy capability')
    if 'architecture_artifact_build_policy_version' in config:
        version = config['architecture_artifact_build_policy_version']
        if (type(version) is not int or version != ARCHITECTURE_ARTIFACT_BUILD_POLICY_VERSION
                or config.get('fast_scope_version') != FAST_PLAN_VERSION):
            raise ValueError('invalid architecture artifact build policy capability')
    if 'workspace_support_partition_version' in config:
        if (type(config['workspace_support_partition_version']) is not int
                or config['workspace_support_partition_version'] != 1
                or config.get('fast_scope_version') != FAST_PLAN_VERSION):
            raise ValueError('invalid workspace support partition capability')
    retired_custody_outputs = (
        'custody_execution_version', 'custody_compile_proof_version',
        'custody_policy_tests_version', 'custody_node_shards_version',
    )
    if any(name in config for name in retired_custody_outputs):
        raise ValueError('retired custody Worker scheduling is not a current policy capability')
    if 'ordinary_artifact_partition_version' in config:
        if (type(config['ordinary_artifact_partition_version']) is not int
                or config['ordinary_artifact_partition_version'] not in (1, 2)
                or config.get('fast_scope_version') != FAST_PLAN_VERSION):
            raise ValueError('invalid ordinary artifact partition capability')
    if 'ordinary_dynamic_partition_version' in config:
        if (type(config['ordinary_dynamic_partition_version']) is not int
                or config['ordinary_dynamic_partition_version'] != ORDINARY_DYNAMIC_PARTITION_VERSION):
            raise ValueError('invalid ordinary dynamic partition capability')
    if 'ordinary_universal_sharding_version' in config:
        if (type(config['ordinary_universal_sharding_version']) is not int
                or config['ordinary_universal_sharding_version'] != ORDINARY_UNIVERSAL_SHARDING_VERSION
                or config.get('fast_scope_version') != FAST_PLAN_VERSION):
            raise ValueError('invalid ordinary universal sharding capability')
    if 'ordinary_unconditional_test_policy_version' in config:
        if (type(config['ordinary_unconditional_test_policy_version']) is not int
                or config['ordinary_unconditional_test_policy_version'] != ORDINARY_UNCONDITIONAL_TEST_POLICY_VERSION
                or config.get('fast_scope_version') != FAST_PLAN_VERSION):
            raise ValueError('invalid ordinary unconditional test policy capability')
    if 'ordinary_required_tier_lock_version' in config:
        if (type(config['ordinary_required_tier_lock_version']) is not int
                or config['ordinary_required_tier_lock_version'] != ORDINARY_REQUIRED_TIER_LOCK_VERSION
                or config.get('fast_scope_version') != FAST_PLAN_VERSION):
            raise ValueError('invalid ordinary required tier lock capability')
    if 'contract_job_consolidation_version' in config or 'group_jobs' in config:
        overrides = config.get('group_jobs')
        if (type(config.get('contract_job_consolidation_version')) is not int
                or config['contract_job_consolidation_version'] not in CONTRACT_JOB_CONSOLIDATION_VERSIONS
                or config.get('fast_scope_version') != FAST_PLAN_VERSION
                or not isinstance(overrides, dict) or not overrides):
            raise ValueError('invalid contract job consolidation capability')
        default_jobs = {group.replace('_', '-') for group in config['groups']}
        for group, job in overrides.items():
            if (group not in config['groups'] or not isinstance(job, str)
                    or job not in default_jobs or job == group.replace('_', '-')):
                raise ValueError('invalid consolidated group job mapping')
    if 'command_center_offline_version' in config:
        if (type(config['command_center_offline_version']) is not int
                or config['command_center_offline_version'] != COMMAND_CENTER_OFFLINE_VERSION
                or config.get('fast_scope_version') != FAST_PLAN_VERSION
                or config.get('contract_job_consolidation_version') not in (5, 6)
                or config.get('group_jobs', {}).get('command_center') != 'baseline'):
            raise ValueError('invalid command center offline capability')
    if 'native_domain_consolidation_version' in config:
        if (type(config['native_domain_consolidation_version']) is not int
                or config['native_domain_consolidation_version'] != NATIVE_DOMAIN_CONSOLIDATION_VERSION):
            raise ValueError('invalid native domain consolidation capability')
    if 'ordinary_scope_config_slice_version' in config:
        if (type(config['ordinary_scope_config_slice_version']) is not int
                or config['ordinary_scope_config_slice_version'] not in ORDINARY_SCOPE_CONFIG_SLICE_VERSIONS
                or config.get('fast_scope_version') != FAST_PLAN_VERSION):
            raise ValueError('invalid ordinary scope config slice capability')
    if 'standalone_cargo_manifest_scope_version' in config:
        if (type(config['standalone_cargo_manifest_scope_version']) is not int
                or config['standalone_cargo_manifest_scope_version'] != STANDALONE_CARGO_MANIFEST_SCOPE_VERSION
                or config.get('fast_scope_version') != FAST_PLAN_VERSION):
            raise ValueError('invalid standalone Cargo manifest scope capability')
    if 'workspace_member_cargo_manifest_scope_version' in config:
        if (type(config['workspace_member_cargo_manifest_scope_version']) is not int
                or config['workspace_member_cargo_manifest_scope_version'] not in WORKSPACE_MEMBER_CARGO_MANIFEST_SCOPE_VERSIONS
                or config.get('fast_scope_version') != FAST_PLAN_VERSION):
            raise ValueError('invalid workspace member Cargo manifest scope capability')
    if 'ordinary_controls_in_rust_baseline_version' in config:
        if (type(config['ordinary_controls_in_rust_baseline_version']) is not int
                or config['ordinary_controls_in_rust_baseline_version'] != ORDINARY_CONTROLS_IN_RUST_BASELINE_VERSION
                or config.get('fast_scope_version') != FAST_PLAN_VERSION):
            raise ValueError('invalid ordinary controls in rust-baseline capability')
    if 'scoped_production_cfg_version' in config:
        if (type(config['scoped_production_cfg_version']) is not int
                or config['scoped_production_cfg_version'] != SCOPED_PRODUCTION_CFG_VERSION
                or config.get('fast_scope_version') != FAST_PLAN_VERSION):
            raise ValueError('invalid scoped production cfg capability')
    if 'main_fast_coalesce_concurrency_version' in config:
        if (type(config['main_fast_coalesce_concurrency_version']) is not int
                or config['main_fast_coalesce_concurrency_version'] != MAIN_FAST_COALESCE_CONCURRENCY_VERSION):
            raise ValueError('invalid main-fast coalesce concurrency capability')
    if 'workspace_support_direct_gate_version' in config:
        if (type(config['workspace_support_direct_gate_version']) is not int
                or config['workspace_support_direct_gate_version'] not in WORKSPACE_SUPPORT_DIRECT_GATE_VERSIONS
                or type(config.get('workspace_support_partition_version')) is not int
                or config['workspace_support_partition_version'] != 1
                or config.get('fast_scope_version') != FAST_PLAN_VERSION):
            raise ValueError('invalid direct workspace support gate capability')
    if 'auxiliary_workflow_consolidation_version' in config:
        if (type(config['auxiliary_workflow_consolidation_version']) is not int
                or config['auxiliary_workflow_consolidation_version'] != 1):
            raise ValueError('invalid auxiliary workflow consolidation capability')
    if 'fleet_health_subcontracts_version' in config:
        if (type(config['fleet_health_subcontracts_version']) is not int
                or config['fleet_health_subcontracts_version'] != FLEET_HEALTH_SUBCONTRACTS_VERSION
                or 'fleet_health' not in groups):
            raise ValueError('invalid fleet-health subcontracts capability')
    if 'ordinary_harness_costs' in config:
        if config.get('ordinary_artifact_partition_version') not in (1, 2):
            raise ValueError('ordinary harness costs require artifact partitions')
        validate_ordinary_harness_costs(config['ordinary_harness_costs'])
    if 'ordinary_artifact_delivery_version' in config:
        if (type(config['ordinary_artifact_delivery_version']) is not int
                or config['ordinary_artifact_delivery_version'] not in (1, 2)
                or type(config.get('ordinary_artifact_partition_version')) is not int
                or config['ordinary_artifact_partition_version'] not in (1, 2)):
            raise ValueError('invalid ordinary artifact delivery capability')
    if 'ordinary_main_fast_cache_writer_version' in config:
        version = config['ordinary_main_fast_cache_writer_version']
        if type(version) is not int or version != ORDINARY_MAIN_FAST_CACHE_WRITER_VERSION:
            raise ValueError('invalid ordinary main-fast cache writer capability')
    if 'ordinary_partition_version' in config:
        if (type(config['ordinary_partition_version']) is not int
                or config['ordinary_partition_version'] != ORDINARY_PARTITION_VERSION
                or config.get('fast_execution_version') != FAST_EXECUTION_VERSION):
            raise ValueError('invalid ordinary partition capability')
    if 'distfs_clippy_contract_version' in config:
        if (type(config['distfs_clippy_contract_version']) is not int
                or config['distfs_clippy_contract_version'] != DISTFS_CLIPPY_CONTRACT_VERSION
                or config.get('fast_execution_version') != FAST_EXECUTION_VERSION
                or config.get('ordinary_partition_version') != ORDINARY_PARTITION_VERSION
                or config.get('architecture_build_policy_version') != ARCHITECTURE_BUILD_POLICY_VERSION):
            raise ValueError('invalid DistFS Clippy capability')
        distfs_clippy_targets(config)
    elif {'distfs_clippy_target_keys', 'distfs_clippy_featureless_target_keys'}.intersection(config):
        raise ValueError('DistFS Clippy target keys require the versioned capability')
    if 'distfs_clippy_commands' in config:
        validate_distfs_clippy_commands(config)
    validate_fast_test_inventory(config)
    if 'ordinary_scale_contract' in config:
        contract = config['ordinary_scale_contract']
        if (not isinstance(contract, dict) or set(contract) != {'version', 'targets', 'isolated_sources', 'anchors'}
                or type(contract['version']) is not int or contract['version'] != 1
                or not isinstance(contract['targets'], list) or not contract['targets']):
            raise ValueError('invalid ordinary scale contract')
        # Reuse the existing exact target schema; this inventory only adds tests.
        targets = {f'scale-{index}': target for index, target in enumerate(contract['targets'])}
        validate_fast_test_inventory(dict(fast_scope_version=FAST_PLAN_VERSION,
            fast_test_inventory_version=FAST_TEST_INVENTORY_VERSION,
            oasis7_required_packages=_ordinary_packages(config), ordinary_fast_targets=targets,
            ordinary_fast_rules=[dict(paths=['crates/oasis7/tests/scale.rs'], targets=list(targets), reason='scale')]))
        if any(target['target_kind'] != 'test' or target['default_features'] is not True
               or target['features'] != ['test_tier_full'] for target in targets.values()):
            raise ValueError('scale contract requires complete default full integrations')
        for field in ('isolated_sources', 'anchors'):
            values = contract[field]
            if (not isinstance(values, dict) or any(not isinstance(path, str)
                    or not path.startswith('crates/') or not path.endswith('.rs')
                    or posixpath.normpath(path) != path or '..' in path.split('/')
                    or any(c in path for c in ('\\', '*', '?', '[', ']'))
                    or not isinstance(digest, str) or not re.fullmatch('[0-9a-f]{64}', digest)
                    for path, digest in values.items())):
                raise ValueError('invalid scale isolation boundary')
        if bool(contract['isolated_sources']) != bool(contract['anchors']):
            raise ValueError('scale isolation requires audited module anchors')
    validate_fast_support_contracts(config)
    unit_fields = {'ordinary_unit_test_contract_version', 'ordinary_unit_test_targets'}
    if unit_fields.intersection(config):
        targets = config.get('ordinary_unit_test_targets')
        if (not unit_fields.issubset(config)
                or type(config['ordinary_unit_test_contract_version']) is not int
                or config['ordinary_unit_test_contract_version'] != 1
                or config.get('fast_execution_version') != FAST_EXECUTION_VERSION
                or not isinstance(targets, list) or not targets
                or any(not isinstance(key, str) or key not in config['ordinary_fast_targets']
                       or config['ordinary_fast_targets'][key]['target_kind'] != 'lib'
                       or not any(key in rule['targets'] for rule in config['ordinary_fast_component_rules'])
                       for key in targets)
                or len(targets) != len(set(targets))):
            raise ValueError('invalid private unit-test source contract')
    return config


def validate_ordinary_harness_costs(profile):
    """Validate hints, never execution authority; mirrored by the artifact consumer."""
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


def exact_python_script(path):
    return (isinstance(path, str) and path.startswith('scripts/') and path.endswith('.py')
            and posixpath.normpath(path) == path and '..' not in path.split('/')
            and not any(character in path for character in ('\\', '*', '?', '[', ']'))
            and not any(ord(character) < 32 for character in path))


def validate_python_control_contracts(config):
    scoped = config.get('scoped_control_paths', {})
    python_paths = {path for path in scoped if path.endswith('.py')}
    fields = {'python_control_contract_version', 'python_control_contracts'}
    if not python_paths and not fields.intersection(config):
        return
    contracts = config.get('python_control_contracts')
    version = config.get('python_control_contract_version')
    if (type(version) is not int or version != PYTHON_CONTROL_CONTRACT_VERSION
            or 'workflow_governance' not in config['groups']
            or not isinstance(contracts, dict) or not contracts or set(contracts) != python_paths):
        raise ValueError('invalid Python control contract capability or inventory')
    for path, contract in contracts.items():
        if (not exact_python_script(path) or not isinstance(contract, dict)
                or set(contract) != {'group', 'tests'}
                or not isinstance(contract['group'], str)
                or contract['group'] not in scoped[path]
                or not isinstance(contract['tests'], list) or not contract['tests']
                or any(not exact_python_script(test) or not test.endswith('.test.py')
                       for test in contract['tests'])
                or len(set(contract['tests'])) != len(contract['tests'])):
            raise ValueError('invalid Python control contract path, group or tests')


def python_control_inputs(config):
    """A minimum test must protect its own edits as well as its source edits."""
    inputs = {}
    if config.get('python_control_contract_version') != PYTHON_CONTROL_CONTRACT_VERSION:
        return inputs
    for path, contract in config['python_control_contracts'].items():
        for entry in [path, *contract['tests']]:
            inputs.setdefault(entry, {}).setdefault(contract['group'], set()).update(contract['tests'])
    return inputs


def python_control_plan(config, paths=None):
    """Only the supplied trusted inventory can select immutable control tests."""
    inputs = python_control_inputs(config)
    if not inputs:
        return {}
    contracts = config['python_control_contracts']
    selected = sorted(contracts if paths is None else set(paths).intersection(inputs))
    tests = {}
    for path in selected:
        for group, contract_tests in inputs[path].items():
            tests.setdefault(group, set()).update(contract_tests)
    return {'python_control_contract_version': PYTHON_CONTROL_CONTRACT_VERSION,
            'python_control_paths': selected,
            'python_control_tests': {group: sorted(paths) for group, paths in sorted(tests.items())}}


def valid_fast_declaration(item):
    if not isinstance(item, str):
        return False
    item = item.strip()
    for gate in ('#[cfg(not(target_arch = "wasm32"))]', '#[cfg(test)]'):
        if item.startswith(gate):
            item = item[len(gate):].strip()
            break
    identifier = r'[A-Za-z_][A-Za-z0-9_]*'
    module = r'(?:pub(?:\(super\))?\s+)?mod\s+' + identifier + r'\s*;'
    names = identifier + r'(?:\s*,\s*' + identifier + r')*\s*,?'
    export = (r'pub\s+use\s+(?:' + identifier + r'::)+'
              r'(?:' + identifier + r'|\{\s*' + names + r'\s*\})\s*;')
    return re.fullmatch(module + '|' + export, item) is not None


def validate_fast_test_inventory(config):
    """Only an explicit trusted inventory may replace package-wide tests."""
    fields = {'fast_test_inventory_version', 'ordinary_fast_targets', 'ordinary_fast_rules'}
    if not (fields | {'fast_execution_version', 'ordinary_fast_component_rules',
                     'ordinary_case_prefix_contract_version',
                     'ordinary_fast_group_contract_version', 'ordinary_fast_group_contracts'}).intersection(config):
        return
    if (not fields.issubset(config)
            or type(config['fast_test_inventory_version']) is not int
            or config['fast_test_inventory_version'] != FAST_TEST_INVENTORY_VERSION
            or config.get('fast_scope_version') != FAST_PLAN_VERSION):
        raise ValueError('invalid fast test inventory version')
    targets = config['ordinary_fast_targets']
    rules = config['ordinary_fast_rules']
    if not isinstance(targets, dict) or not targets or not isinstance(rules, list) or not rules:
        raise ValueError('invalid fast test targets or rules')
    prefix_capability = config.get('ordinary_case_prefix_contract_version')
    if (prefix_capability is not None
            and (type(prefix_capability) is not int or prefix_capability != 1)):
        raise ValueError('invalid ordinary case prefix capability')
    ordinary_pkgs = set(_ordinary_packages(config))
    identities = set()
    for key, target in targets.items():
        if (not isinstance(key, str) or not re.fullmatch(r'[a-z0-9_-]+', key)
                or not isinstance(target, dict)
                or set(target) - {'package', 'target_kind', 'target_name', 'default_features', 'features', 'cases', 'case_prefixes'}
                or not {'package', 'target_kind', 'target_name', 'default_features', 'features', 'cases'}.issubset(target)):
            raise ValueError('invalid fast test target')
        if (target['package'] not in ordinary_pkgs
                or target['target_kind'] not in ('lib', 'test')
                or not isinstance(target['target_name'], str)
                or not re.fullmatch(r'[A-Za-z_][A-Za-z0-9_-]*', target['target_name'])
                or type(target['default_features']) is not bool):
            raise ValueError('invalid fast test target identity')
        identity = (target['package'], target['target_kind'], target['target_name'])
        if identity in identities:
            raise ValueError('duplicate fast test target identity')
        identities.add(identity)
        for field in ('features', 'cases'):
            values = target[field]
            if (not isinstance(values, list) or (field == 'cases' and not values)
                    or any(not isinstance(value, str) or not value or value.startswith('-')
                           or any(character.isspace() for character in value) for value in values)
                    or len(values) != len(set(values))):
                raise ValueError('invalid fast test ' + field)
        if (any(not re.fullmatch(r'[A-Za-z_][A-Za-z0-9_-]*', feature) for feature in target['features'])
                or not target['default_features'] and 'default' in target['features']):
            raise ValueError('invalid fast test features')
        if 'case_prefixes' in target:
            prefixes = target['case_prefixes']
            if (prefix_capability != 1 or not isinstance(prefixes, list) or not prefixes
                    or any(not isinstance(prefix, str)
                           or re.fullmatch(r'(?:[A-Za-z_][A-Za-z0-9_]*::)+', prefix) is None
                           for prefix in prefixes)
                    or len(prefixes) != len(set(prefixes))
                    or any(not any(case.startswith(prefix) for prefix in prefixes) for case in target['cases'])):
                raise ValueError('invalid fast test case prefixes')
    seen_paths = set()
    for rule in rules:
        if (not isinstance(rule, dict) or set(rule) - {'paths', 'targets', 'reason', 'added_declarations', 'static_module_additions'}
                or not {'paths', 'targets', 'reason'}.issubset(rule)
                or not isinstance(rule['paths'], list) or not rule['paths']
                or not isinstance(rule['targets'], list) or not rule['targets']
                or any(not isinstance(key, str) or key not in targets for key in rule['targets'])
                or len(rule['targets']) != len(set(rule['targets']))
                or not isinstance(rule['reason'], str) or not rule['reason']):
            raise ValueError('invalid fast test coverage rule')
        for path in rule['paths']:
            if (not isinstance(path, str) or not path.endswith('.rs')
                    or posixpath.isabs(path) or posixpath.normpath(path) != path
                    or '..' in path.split('/') or any(c in path for c in ('\\', '*', '?', '[', ']'))
                    or any(ord(c) < 32 for c in path) or path in seen_paths):
                raise ValueError('invalid or duplicate fast test input path')
            seen_paths.add(path)
        declarations = rule.get('added_declarations')
        if declarations is not None and (
                not isinstance(declarations, list) or not declarations
                or any(not valid_fast_declaration(item) for item in declarations)
                or len(declarations) != len(set(declarations))):
            raise ValueError('invalid fast test declaration additions')
        if 'static_module_additions' in rule and (
                rule['static_module_additions'] is not True
                or config.get('fast_execution_version') != FAST_EXECUTION_VERSION
                or not any(targets[key]['target_kind'] == 'lib' and 'case_prefixes' not in targets[key]
                           for key in rule['targets'])):
            raise ValueError('static module additions require a complete component library target')
    contracts = config.get('ordinary_fast_group_contracts')
    if 'ordinary_fast_group_contract_version' in config or contracts is not None:
        group_libs = _group_libraries(config)
        version = config.get('ordinary_fast_group_contract_version')
        if (type(version) is not int or version != 1
                or not isinstance(contracts, dict) or not contracts
                or set(contracts) - set(group_libs)):
            raise ValueError('invalid ordinary retained group contract')
        for group, paths in contracts.items():
            package = group_libs[group]
            if (group not in config.get('groups', ())
                    or group not in config.get('package_groups', {}).get(package, ())
                    or not isinstance(paths, list) or not paths
                    or any(not isinstance(path, str) or path not in seen_paths
                           or not path.startswith('crates/' + package + '/src/') for path in paths)
                    or len(paths) != len(set(paths))):
                raise ValueError('invalid ordinary retained group paths')
    component_rules = config.get('ordinary_fast_component_rules')
    if 'fast_execution_version' not in config:
        if component_rules is not None:
            raise ValueError('component rules require trusted fast execution capability')
        return
    if (type(config['fast_execution_version']) is not int
            or config['fast_execution_version'] != FAST_EXECUTION_VERSION
            or not isinstance(component_rules, list) or not component_rules):
        raise ValueError('invalid fast execution capability')
    for rule in component_rules:
        if (not isinstance(rule, dict) or set(rule) != {'match', 'exclude', 'targets', 'reason'}
                or not isinstance(rule['match'], list) or not rule['match']
                or not isinstance(rule['exclude'], list)
                or not isinstance(rule['targets'], list) or not rule['targets']
                or any(not isinstance(key, str) or key not in targets for key in rule['targets'])
                or len(rule['targets']) != len(set(rule['targets']))
                or not isinstance(rule['reason'], str) or not rule['reason']):
            raise ValueError('invalid fast component rule')
        for pattern in rule['match'] + rule['exclude']:
            if (not isinstance(pattern, str) or not pattern or posixpath.isabs(pattern)
                    or posixpath.normpath(pattern) != pattern or '..' in pattern.split('/')
                    or '\\' in pattern or any(ord(character) < 32 for character in pattern)):
                raise ValueError('invalid fast component pattern')


def only_registered_declarations_added(path, comparisons, declarations):
    """Permit additive wiring, never removal/replacement of consumer APIs."""
    alternatives = [re.escape(re.sub(r'\s+', '', item)) for item in declarations]
    allowed = re.compile('(?:' + '|'.join(alternatives) + ')+')
    for before, after in comparisons:
        patch = git('diff', '--no-ext-diff', '--unified=0', before, after, '--', path).decode()
        added = []
        for line in patch.splitlines():
            if line.startswith(('---', '+++')):
                continue
            if line.startswith('-') and line[1:].strip():
                return False
            if line.startswith('+'):
                added.append(line[1:])
        text = re.sub(r'\s+', '', '\n'.join(added))
        if text and allowed.fullmatch(text) is None:
            return False
    return True


def added_static_module_sources(path, comparisons, *, native_root=False):
    """Return newly wired regular sources, or None for any wider token change.

    The native mode is only used after proving an actual selected Cargo lib
    root. It requires an exact exclusion gate on every new module; the existing
    static_module_additions contract continues to allow no attributes at all.
    """
    added_sources = set()
    native_gate = ('#', '[', 'cfg', '(', 'not', '(', 'target_arch', '=', '"wasm32"', ')', ')', ']')
    for before, after in comparisons:
        patch = git('diff', '--no-ext-diff', '--unified=0', before, after, '--', path).decode()
        added_lines, line = set(), 0
        for change in patch.splitlines():
            if change.startswith(('---', '+++')):
                continue
            hunk = re.match(r'@@ -\d+(?:,\d+)? \+(\d+)(?:,\d+)? @@', change)
            if hunk:
                line = int(hunk[1])
            elif change.startswith('-') and change[1:].strip():
                return None
            elif change.startswith('+'):
                added_lines.add(line)
                line += 1
            elif change.startswith(' '):
                line += 1
        try:
            source = git('show', after + ':' + path).decode()
            tokens, closing = rust_source_inputs(source, return_tokens=True)
            previous, _ = rust_source_inputs(git('show', before + ':' + path).decode(), return_tokens=True)
        except (subprocess.CalledProcessError, UnicodeDecodeError, ValueError):
            return None
        starts = [0, *(match.end() for match in re.finditer('\n', source))]
        additions = {index for index, (_, _, position) in enumerate(tokens)
                     if bisect_right(starts, position) in added_lines}
        inserted = set(additions)
        modules, index = [], 0
        while index < len(tokens):
            cursor = index
            # An existing attribute must not become attached to the new item.
            boundary = index == 0 or tokens[index - 1][1] in (';', '}')
            if native_root:
                boundary &= tuple(value for _, value, _ in tokens[cursor:cursor + len(native_gate)]) == native_gate
                cursor += len(native_gate)
            if boundary and cursor < len(tokens) and tokens[cursor][1] == 'pub':
                cursor += 1
                if cursor + 2 < len(tokens) and tokens[cursor][1] == '(':
                    if (tokens[cursor + 1][1] not in ('crate', 'self', 'super')
                            or tokens[cursor + 2][1] != ')'):
                        boundary = False
                    cursor += 3
            if (boundary and cursor + 2 < len(tokens) and tokens[cursor][1] == 'mod'
                    and tokens[cursor + 1][0] == 'identifier' and tokens[cursor + 2][1] == ';'
                    and set(range(index, cursor + 3)).issubset(additions)):
                modules.append(tokens[cursor + 1][1].removeprefix('r#'))
                additions.difference_update(range(index, cursor + 3))
                index = cursor + 3
            else:
                # Skip complete nested bodies, attributes and macro arguments.
                index = closing.get(index, index) + 1
        if (additions or [(kind, value) for index, (kind, value, _) in enumerate(tokens) if index not in inserted]
                != [(kind, value) for kind, value, _ in previous]):
            return None
        directory = (posixpath.dirname(path) if native_root or posixpath.basename(path) in ('lib.rs', 'main.rs', 'mod.rs')
                     else path.removesuffix('.rs'))
        for name in modules:
            candidates = [directory + '/' + name + '.rs', directory + '/' + name + '/mod.rs']
            if git('ls-tree', '-z', before, '--', *candidates):
                return None  # Mounting old untested source needs the original expanded checks.
            entries = [entry for entry in git('ls-tree', '-z', after, '--', *candidates).split(b'\0') if entry]
            if len(entries) != 1 or entries[0].split(b'\t', 1)[0].split()[:2] != [b'100644', b'blob']:
                return None
            added_sources.add(entries[0].split(b'\t', 1)[1].decode())
    return added_sources


def only_static_modules_added(path, comparisons):
    """Permit new root-level modules whose regular source is new in each diff."""
    return added_static_module_sources(path, comparisons) is not None


def validate_fast_support_contracts(config):
    fields = {'ordinary_support_contract_version', 'ordinary_fast_support_contracts'}
    if not fields.intersection(config):
        return
    contracts = config.get('ordinary_fast_support_contracts')
    if (type(config.get('ordinary_support_contract_version')) is not int
            or config['ordinary_support_contract_version'] != 1
            or config.get('fast_execution_version') != FAST_EXECUTION_VERSION
            or not isinstance(contracts, list) or not contracts):
        raise ValueError('invalid ordinary support contract capability')
    mappings = {path: rule for rule in config['ordinary_fast_rules'] for path in rule['paths']}
    allowed_support = set(_support_profiles(config))
    owners = set()
    for contract in contracts:
        if not isinstance(contract, dict) or set(contract) != {
                'package', 'source', 'entry', 'callers', 'tests', 'deferred_consumers'}:
            raise ValueError('invalid ordinary support contract')
        owner = contract['package']
        if (not isinstance(owner, str) or owner not in allowed_support or owner in owners
                or 'workspace_support' not in config['package_groups'].get(owner, ())
                or not isinstance(contract['source'], str)
                or not re.fullmatch(re.escape('crates/' + owner + '/src/') + r'[a-z_]+\.rs', contract['source'])
                or not isinstance(contract['entry'], str)
                or not re.fullmatch(r'[a-z_][a-z0-9_]*', contract['entry'])):
            raise ValueError('invalid ordinary support adapter identity')
        owners.add(owner)
        callers = contract['callers']
        if (not isinstance(callers, dict) or set(callers) != {
                f'crates/{owner}/src/commands.rs', f'crates/{owner}/src/bin/{owner}.rs'}
                or any(not isinstance(value, str) or not re.fullmatch(r'[0-9a-f]{64}', value)
                       for value in callers.values())):
            raise ValueError('support adapter requires reviewed dispatch and executable callers')
        tests, consumers = contract['tests'], contract['deferred_consumers']
        if (not isinstance(tests, list) or not tests
                or any(not isinstance(path, str) or not re.fullmatch(
                    re.escape('crates/' + owner + '/tests/') + r'[a-z_]+\.rs', path) for path in tests)
                or len(tests) != len(set(tests))
                or not isinstance(consumers, list)
                or any(not isinstance(name, str) or name not in allowed_support or name == owner
                       or 'workspace_support' not in config['package_groups'].get(name, ()) for name in consumers)
                or len(consumers) != len(set(consumers))):
            raise ValueError('invalid ordinary support input or consumer inventory')
        for path in [contract['source'], *tests]:
            rule = mappings.get(path)
            if rule is None or 'added_declarations' in rule or rule.get('static_module_additions'):
                raise ValueError('support adapter requires an exact ordinary target contract')
            targets = [config['ordinary_fast_targets'][key] for key in rule['targets']]
            if (any(target['package'] != owner or target['default_features'] is not True
                    or target['features'] for target in targets)
                    or not any(target['target_kind'] == 'lib' for target in targets)
                    or not {posixpath.basename(test)[:-3] for test in tests} <= {
                        target['target_name'] for target in targets if target['target_kind'] == 'test'}):
                raise ValueError('support adapter must retain its default library and complete CLI targets')


def private_adapter_boundary(contract, comparisons, source_inputs):
    """Only the body of the audited private entry may change.

    Rust impls inside a function still affect the crate. Unknown macros, new
    items, attributes and unsafe/linkage cannot borrow this leaf's contract.
    This deliberately bounded proof does not attempt general Rust semantics.
    """
    path, entry = contract['source'], contract['entry']
    parent = posixpath.dirname(path) + '/lib.rs'
    module = posixpath.basename(path)[:-3]
    parsed_cache = {}

    def parsed_source(contents):
        if contents not in parsed_cache:
            tokens, closing = rust_source_inputs(contents.decode(), return_tokens=True)
            values = [value.removeprefix('r#') if kind == 'identifier' else value
                      for kind, value, _ in tokens]
            parsed_cache[contents] = tokens, closing, values
        return parsed_cache[contents]

    def macro_scopes(tokens, closing, values):
        ranges = []
        for index, value in enumerate(values[:-1]):
            if value != '!':
                continue
            opening = index + 1
            name = values[index - 1] if index else ''
            if name == 'macro_rules':
                opening += 1
            if opening < len(tokens) and values[opening] in ('(', '[', '{'):
                ranges.append((name, opening, closing.get(opening, len(tokens))))
        return ranges

    def boundary(ref):
        inputs = source_inputs.get(resolve_commit(ref), {})
        sources = inputs.get('sources', {})
        if (not sources or inputs.get('uncertain_modules')
                or any(caller not in sources or hashlib.sha256(sources[caller]).hexdigest() != digest
                       for caller, digest in contract['callers'].items())):
            return None
        owner = contract['package']
        consumers = reverse_consumers({owner}, inputs.get('reverse', {})) | {owner}
        if consumers.intersection(inputs.get('unresolved_includes', ())):
            return None
        local_macros = {package for package, manifest in inputs.get('manifests', {}).items()
                        if manifest.get('lib', {}).get('proc-macro') is True}
        if consumers.intersection(reverse_consumers(local_macros, inputs.get('reverse', {}))):
            return None  # Unreviewed local token generators can synthesize hidden callers.
        directories = [inputs['directories'][package] + '/' for package in consumers
                       if package in inputs.get('directories', {})]
        workspace_directories = [directory + '/' for directory in inputs.get('directories', {}).values() if directory]
        included = set(inputs.get('includes', ()))
        assertions = {'assert', 'assert_eq', 'assert_ne', 'debug_assert', 'debug_assert_eq', 'debug_assert_ne'}
        # Reject new wrappers, re-exports and aliased imports in any real reverse
        # consumer, including ones already present in the target branch history.
        # The only audited public dispatch and executable stay byte-pinned until
        # their topology is explicitly reviewed and re-enrolled in trusted data.
        private_references = {}
        for candidate, contents in sources.items():
            if not any(candidate.startswith(directory) for directory in workspace_directories) and candidate not in included:
                continue
            # Ordinary local assertions below are known expression macros, not
            # arbitrary module forwarding. A local override invalidates that proof.
            if b'macro_use' in contents or b'assert' in contents or b'macro_rules' in contents:
                assertion_tokens, assertion_closing, assertion_values = parsed_source(contents)
                scopes = macro_scopes(assertion_tokens, assertion_closing, assertion_values)
                in_use = False
                for index, value in enumerate(assertion_values):
                    if value == 'use':
                        in_use = True
                    elif value == ';':
                        in_use = False
                    if (value == 'macro_use' or (in_use and value in assertions)
                            or (assertion_values[index:index + 2] == ['macro_rules', '!']
                                and (index + 2 >= len(assertion_values)
                                     or assertion_tokens[index + 2][0] != 'identifier'
                                     or assertion_values[index + 2] in assertions))
                            or (value in assertions and assertion_values[index + 1:index + 2] != ['!']
                                and any(name not in assertions and start < index < end
                                        for name, start, end in scopes))):
                        return None
            if module.encode() not in contents and b'commands' not in contents:
                continue
            parsed, closing, candidate_values = parsed_source(contents)
            count = candidate_values.count(module)
            if count:
                private_references[candidate] = count
            if candidate in contract['callers']:
                continue
            macro_ranges = macro_scopes(parsed, closing, candidate_values)
            local_commands = any(candidate_values[index:index + 2] == ['mod', 'commands']
                                 for index in range(len(candidate_values) - 2))
            reverse_consumer = any(candidate.startswith(directory) for directory in directories)
            in_use = False
            for index, value in enumerate(candidate_values):
                if value == 'use':
                    in_use = True
                elif value == ';':
                    in_use = False
                qualified = (candidate_values[index + 1:index + 3] == [':', ':']
                             or candidate_values[max(0, index - 2):index] == [':', ':'])
                # A macro crate need not depend on the crate named by its
                # expansion. Inspect every workspace source, while recognizing
                # unrelated, explicitly local commands modules outside consumers.
                unrelated_local = (not reverse_consumer and local_commands
                                   and candidate_values[index + 1:index + 3] == [':', ':']
                                   and index + 3 < len(parsed) and parsed[index + 3][0] == 'identifier'
                                   and candidate_values[index + 3:index + 4] != ['run']
                                   and candidate_values[max(0, index - 2):index] != [':', ':'])
                enclosing = [name for name, start, end in macro_ranges if start < index < end]
                # Standard assertions consume expressions (including indexed
                # values and struct fields), never a bare module parameter.
                # Qualified module calls are still rejected independently.
                assertion_value = enclosing and all(name in assertions for name in enclosing)
                if value == 'commands' and (in_use or (qualified and not unrelated_local)
                                             or (enclosing and not assertion_value)):
                    return None
        dispatch = f'crates/{owner}/src/commands.rs'
        if private_references != {parent: 1, dispatch: 1}:
            return None
        tokens, closing, values = parsed_source(sources[path])
        if (set(values).intersection({'#', 'impl', 'trait', 'mod', 'extern', 'unsafe',
                                     'macro_rules', 'macro', 'static', 'const', 'union'})
                or any(value == '!' and values[index + 1] in ('(', '[', '{')
                       for index, value in enumerate(values[:-1]))):
            return None
        functions = [i for i, value in enumerate(values) if value == 'fn']
        if len(functions) != 1:
            return None
        index = functions[0]
        if values[index - 4:index + 2] != ['pub', '(', 'crate', ')', 'fn', entry]:
            return None
        imports = values[:index - 4]
        while imports:
            if imports[0] != 'use' or ';' not in imports:
                return None
            imports = imports[imports.index(';') + 1:]
        opening = values.index('{', index)
        if closing.get(opening) != len(values) - 1:
            return None
        _, _, parent_values = parsed_source(sources[parent])
        mounts = [i for i in range(len(parent_values) - 2)
                  if parent_values[i:i + 3] == ['mod', module, ';']]
        if len(mounts) != 1 or parent_values[mounts[0] - 7:mounts[0]] != [
                '#', '[', 'cfg', '(', 'unix', ')', ']']:
            return None
        return values[:opening + 1]

    try:
        for before, after in comparisons:
            original, candidate = boundary(before), boundary(after)
            if original is None or original != candidate:
                return False
    except (ValueError, KeyError, UnicodeError, subprocess.CalledProcessError):
        return False
    return True


def ordinary_fast_selection(config, paths, path_affected, path_rules, selected_core, comparisons, source_inputs=None):
    """Every affected native/Formal input needs a bounded, trusted contract."""
    if config.get('fast_test_inventory_version') != FAST_TEST_INVENTORY_VERSION:
        return None
    mappings = {path: rule for rule in config['ordinary_fast_rules'] for path in rule['paths']}
    component_rules = (config.get('ordinary_fast_component_rules', [])
                       if config.get('fast_execution_version') == FAST_EXECUTION_VERSION else [])
    support = config.get('ordinary_fast_support_contracts', [])
    support_owners = {contract['package'] for contract in support}
    for contract in support:
        if (set(paths).intersection([contract['source'], *contract['tests']])
                and not private_adapter_boundary(contract, comparisons, source_inputs or {})):
            return None
    selected, covered, reasons, path_features = set(), set(), [], {}
    for path in paths:
        groups = set(path_rules.get(path, ()))
        groups.update(group for package in path_affected.get(path, ())
                      for group in config['package_groups'].get(package, ()))
        if (not groups.intersection({'oasis7_required', 'formal_process'})
                and not support_owners.intersection(path_affected.get(path, ()))):
            continue
        rule = mappings.get(path)
        wiring = rule is not None and ('added_declarations' in rule or rule.get('static_module_additions'))
        if wiring:
            registered = ('added_declarations' in rule
                          and only_registered_declarations_added(path, comparisons, rule['added_declarations']))
            static = rule.get('static_module_additions') and only_static_modules_added(path, comparisons)
            if not registered and not static:
                return None  # A wider component cannot bypass an API-wiring contract.
        matches = ([rule] if rule is not None else []) + [candidate for candidate in component_rules
                   if path.endswith('.rs')
                   and any(fnmatch.fnmatchcase(path, pattern) for pattern in candidate['match'])
                   and not any(fnmatch.fnmatchcase(path, pattern) for pattern in candidate['exclude'])]
        if not matches:
            return None
        path_targets = {key for candidate in matches for key in candidate['targets']}
        selected.update(path_targets)
        covered.add(path)
        # Exact additive wiring does not edit unrelated gated bodies elsewhere
        # in a root file. Keep its existing declaration-only proof intact.
        if not wiring:
            path_features[path] = set.intersection(*(set(config['ordinary_fast_targets'][key]['features'])
                                                    for key in path_targets))
        reasons.extend('fast target contract ' + candidate['reason'] + ': ' + path for candidate in matches)
    if not selected:
        return None
    targets = [config['ordinary_fast_targets'][key] for key in sorted(selected)]
    if not {target['package'] for target in targets}.issubset(selected_core):
        return None
    return targets, covered, reasons, path_features


def ordinary_group_proof_targets(config, paths, groups):
    """Witness exact inputs with the existing complete independent lib drivers.

    Matching a reverse consumer never proves that its dependency's own tests
    execute. Each retained group supplies its real default-feature Cargo root;
    changed_test_policy checks source reachability in every compared tree.
    """
    if config.get('ordinary_fast_group_contract_version') != 1:
        return {}, []
    retained = {group: sorted(set(paths).intersection(registered))
                for group, registered in config['ordinary_fast_group_contracts'].items()
                if set(paths).intersection(registered)}
    if not set(retained).issubset(groups):
        return retained, []
    group_libs = _group_libraries(config)
    return retained, [dict(package=group_libs[group], target_kind='lib',
                          target_name=group_libs[group], default_features=True,
                          features=[], cases=[])
                      for group in sorted(retained)]


def resolve_commit(ref):
    # Only the validated, invocation-scoped local snapshot may use tree identity.
    # Every normal caller and the policy/base still require real commits.
    if ref in _LOCAL_INPUT_TREES.get():
        return ref
    return git('rev-parse', '--verify', ref + '^{commit}').decode().strip()


def formal_shards(suites, inventory):
    """Logical suites keep all their cases even when balancing moved a case."""
    if not suites:
        return []
    if inventory is None:
        return sorted(FORMAL_SUITES)
    if not isinstance(inventory, dict) or set(inventory.get('suites', {})) != set(FORMAL_SUITES):
        raise ValueError('invalid trusted formal suite inventory')
    overrides = inventory.get('case_shards', {})
    result = set(suites)
    for suite in suites:
        for entry in inventory['suites'][suite]:
            shard = overrides.get(entry.get('binary'), {}).get(entry.get('name'), suite)
            if shard not in FORMAL_SUITES:
                raise ValueError('unknown trusted formal shard')
            result.add(shard)
    for binary, suite in inventory.get('environment_formal_batches', {}).items():
        if suite in suites:
            explicit = {entry.get('name') for entries in inventory['suites'].values()
                        for entry in entries if entry.get('binary') == binary}
            destinations = {shard for name, shard in overrides.get(binary, {}).items() if name not in explicit}
            if destinations - set(FORMAL_SUITES):
                raise ValueError('unknown trusted formal shard')
            result.update(destinations)
    return sorted(result)


# Successful wasm compile profiles already executed by main30ff verify.sh.
# Each tuple is a separate --no-default-features invocation, never a union.
WORKER_WASM_COMPILE_FEATURES = (
    ('identity',), ('owner',), ('executor',), ('recovery-fence',),
    ('owner', 'approval-harness'), ('identity', 'native-runtime-harness'),
)


WORKER_SIGNER_FEATURE = 'execution-signer-harness'
WORKER_SIGNER_GUARD_MESSAGE = 'execution-signer-harness requires executor and is not a deployment profile'


def local_feature_closure(manifest, initial, *, include_dev=False, allow_enabled_optional=False):
    """Reuse the existing local fixed point, without injecting defaults.

    Dependency forwarding cannot be guessed into a local cfg proof. A known
    non-optional dependency's foreign feature has no local feature edge. Selected
    native targets may additionally prove a unique optional dependency already
    enabled by an explicit dep: edge in this same local closure. Weak/implicit
    activation and ambiguous declarations remain rejected; Worker stays strict.
    """
    features = manifest.get('features', {})
    if not isinstance(features, dict) or any(name not in features for name in initial):
        raise TestPolicyError('Cargo profile feature is not declared')
    try:
        enabled = default_feature_closure(manifest, initial=initial)
    except (ValueError, TypeError):
        raise TestPolicyError('invalid Cargo local feature closure') from None
    dependencies, declaration_counts = {}, {}
    tables = [manifest]
    targets = manifest.get('target', {})
    if not isinstance(targets, dict):
        raise TestPolicyError('unknown Cargo target dependency closure')
    tables.extend(targets.values())
    for table in tables:
        if not isinstance(table, dict):
            raise TestPolicyError('unknown Cargo dependency closure')
        # Build edges do not supply local cfg features. Test targets can also
        # forward features to dev dependencies; production Worker profiles cannot.
        for kind in (('dependencies', 'dev-dependencies') if include_dev else ('dependencies',)):
            entries = table.get(kind, {})
            if not isinstance(entries, dict):
                raise TestPolicyError('unknown Cargo dependency closure')
            for name, declaration in entries.items():
                if not isinstance(declaration, (str, dict)):
                    raise TestPolicyError('unknown Cargo dependency declaration')
                optional = isinstance(declaration, dict) and declaration.get('optional', False)
                if type(optional) is not bool:
                    raise TestPolicyError('unknown Cargo dependency optionality')
                dependencies.setdefault(name, set()).add(optional)
                declaration_counts[name] = declaration_counts.get(name, 0) + 1
    activated = {edge[4:] for name in enabled for edge in features[name] if edge.startswith('dep:')}
    for name in enabled:
        for edge in features[name]:
            if edge in features:
                continue
            if edge.startswith('dep:'):
                if dependencies.get(edge[4:]) != {True}:
                    raise TestPolicyError('unmodeled Cargo namespaced dependency feature')
                continue  # dep: enables the dependency, not a local feature.
            if '/' in edge:
                dependency, foreign = edge.split('/', 1)
                explicit_optional = (allow_enabled_optional and dependency in activated
                                     and dependencies.get(dependency) == {True}
                                     and declaration_counts.get(dependency) == 1)
                if (not foreign or '/' in foreign or dependency.endswith('?')
                        or (dependencies.get(dependency) != {False} and not explicit_optional)):
                    raise TestPolicyError('unmodeled Cargo optional dependency feature forwarding')
                continue  # Proved dependency forwarding adds no local cfg edge.
            raise TestPolicyError('unmodeled Cargo implicit local feature')
    return enabled


def worker_local_feature_closure(manifest, initial):
    return local_feature_closure(manifest, initial)


def worker_signer_profile_enabled(manifest):
    features = manifest.get('features', {})
    if WORKER_SIGNER_FEATURE not in features:
        return False
    defaults = (worker_local_feature_closure(manifest, ('default',))
                if 'default' in features else set())
    if features[WORKER_SIGNER_FEATURE] != [] or WORKER_SIGNER_FEATURE in defaults:
        raise TestPolicyError('Worker signer compile feature must be empty and default-off')
    if any(WORKER_SIGNER_FEATURE in worker_local_feature_closure(manifest, profile)
           for profile in WORKER_WASM_COMPILE_FEATURES):
        raise TestPolicyError('Worker signer compile feature requires explicit opt-in')
    return True


def worker_wasm_compile_features(manifest):
    profiles = list(WORKER_WASM_COMPILE_FEATURES)
    if worker_signer_profile_enabled(manifest):
        profiles.append(('executor', WORKER_SIGNER_FEATURE))
    return profiles


def worker_wasm_compile_checks(manifest):
    def command(features):
        return ['env', '-u', 'RUSTC_WRAPPER', 'cargo', 'check', '-p',
                'oasis7_custody_worker', '--target', 'wasm32-unknown-unknown',
                '--no-default-features', '--features', ','.join(features), '--locked']
    checks = [(command(features), None) for features in worker_wasm_compile_features(manifest)]
    if worker_signer_profile_enabled(manifest):
        checks.extend((command((role, WORKER_SIGNER_FEATURE)), WORKER_SIGNER_GUARD_MESSAGE)
                      for role in ('identity', 'owner', 'recovery-fence'))
    return checks


def run_worker_wasm_compile_checks(manifest, runner=subprocess.run):
    for profile in worker_wasm_compile_features(manifest):
        worker_local_feature_closure(manifest, profile)
    for command, expected_error in worker_wasm_compile_checks(manifest):
        print('+ ' + ' '.join(command), flush=True)
        if expected_error is None:
            runner(command, check=True)
        else:
            result = runner(command, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            print(result.stdout, end='')
            if result.returncode == 0 or expected_error not in result.stdout:
                raise ValueError('Worker signer negative compile contract failed')


def worker_exact_signer_guard(source, attribute, owner):
    # Only this literal compile_error receives failed-build evidence. Nothing
    # behind a rejected profile is treated as compiled production Rust.
    if owner[0] != 'unresolved':
        return False
    guard = ('#[cfg(all(feature="execution-signer-harness",not(feature="executor")))] '
             'compile_error!("' + WORKER_SIGNER_GUARD_MESSAGE + '");')
    expected = [token[1] for token in rust_source_inputs(guard, return_tokens=True)[0]]
    values = [token[1] for token in rust_source_inputs(source, return_tokens=True)[0]]
    canonical_attribute = tuple(expected[2:expected.index(']')])
    if attribute != canonical_attribute:
        return False
    occurrences = [i for i in range(len(values))
                   if tuple(values[i:i + len(attribute)]) == attribute]
    if len(occurrences) != 1:
        return False
    # The current attribute starts after exactly '# ['. Bind the complete item
    # at that position; a legitimate guard elsewhere is never evidence here.
    start = occurrences[0] - 2
    return start >= 0 and values[start:start + len(expected)] == expected


_HEX64_RE = re.compile(r'^[0-9a-f]{64}$')

_PRISTINE_RING = 'vendor/ring-0.17.14'
_PRISTINE_RING_PIN = 'scripts/ci-ring-0.17.14-originals.json'
_PRISTINE_RING_PIN_SHA256 = 'a5da5028b83f4e0d5c88403607c8329cc02ad55d1a07401d1a209a799754dc46'
_PRISTINE_RING_NAMESPACE_PIN = 'scripts/ci-ring-0.17.14-linux-namespace.json'
_PRISTINE_RING_NAMESPACE_PIN_SHA256 = '70ad3dce771db7fdf2b442c95a065b62eba48a5418fed93bc6d90f7946571d78'
_PRISTINE_RING_FIXTURES = 'scripts/ci-prepare-linux-gateway-ring-fixtures.py'
_PRISTINE_RING_FIXTURES_SHA256 = '89d376ad2e7ad40760ba26d82370365bedaba7c30ff938fe997486c4b71e1e4b'
_PRISTINE_RING_DRIVER = """  if [[ "${tier:-}" == required && "${group:-}" == rust_baseline && "$(uname -s)" == Linux && -f "$repo_root/vendor/ring-0.17.14/Cargo.toml" ]]; then
    (
      unset GITHUB_TOKEN GH_TOKEN RING_PREGENERATE_ASM RUSTC_WRAPPER
      cd "$repo_root"
      stage=$(mktemp -d)
      trap 'rm -rf -- "$stage"' EXIT
      python3 -I ./scripts/ci-prepare-linux-gateway-ring-fixtures.py "$stage"
      export CARGO_TARGET_DIR="$stage/target"
      cd "$stage"
      cargo fetch --locked --manifest-path ./vendor/ring-0.17.14/Cargo.toml
      cargo test --locked --manifest-path ./vendor/ring-0.17.14/Cargo.toml --lib --release
      cargo build --locked --release --manifest-path ./vendor/ring-0.17.14/Cargo.toml --lib
      if [[ -f ./dual-link/Cargo.toml ]]; then
        cargo fetch --locked --manifest-path ./dual-link/Cargo.toml
        cargo run --locked --offline --release --manifest-path ./dual-link/Cargo.toml
        binary="$CARGO_TARGET_DIR/release/gateway-ring-dual-link-proof"
        readelf -h "$binary"
        nm --defined-only "$binary" > "$stage/ring-symbols"
        grep -E '[[:space:]][tT][[:space:]]ring_core_0_17_14__bn_mul_mont_nohw$' "$stage/ring-symbols"
        grep -E '[[:space:]][tT][[:space:]]oasis7_ring_rsa_core_0_17_14__bn_mul_mont_nohw$' "$stage/ring-symbols"
      fi
    )
  fi
"""

_SCOPED_H2 = 'vendor/h2-0.4.15'
_SCOPED_H2_PIN = 'scripts/ci-h2-0.4.15-originals.json'
_SCOPED_H2_PIN_SHA256 = '2554e7c99c20254480beeaa3249f9be8b053a6cc2798979f35dfd4316d37c443'
_SCOPED_H2_FIXTURES = 'scripts/ci-prepare-linux-gateway-h2-fixtures.py'
_SCOPED_H2_FIXTURES_SHA256 = '1e65f2c410bdcc4ec7cddb50cd69b9c619b11e9114a74dcd821f6630216a0493'
_SCOPED_H2_DRIVER = """  if [[ "${tier:-}" == required && "${group:-}" == rust_baseline && "$(uname -s)" == Linux && -f "$repo_root/vendor/h2-0.4.15/Cargo.toml" ]]; then
    (
      unset GITHUB_TOKEN GH_TOKEN
      cd "$repo_root"
      stage=$(mktemp -d)
      trap 'rm -rf -- "$stage"' EXIT
      python3 -I ./scripts/ci-prepare-linux-gateway-h2-fixtures.py "$stage"
      export CARGO_TARGET_DIR="$repo_root/target/h2-0.4.15-qualification"
      cd "$stage"
      env -u RUSTC_WRAPPER cargo test --locked --manifest-path ./vendor/h2-0.4.15/Cargo.toml --no-default-features --lib
      env -u RUSTC_WRAPPER cargo build --locked --release --manifest-path ./vendor/h2-0.4.15/Cargo.toml --no-default-features --lib
    )
  fi
  if [[ "${rust_baseline_phase:-all}" == all ]]; then
"""
_SCOPED_H2_DEPENDENCY = {
    'package': 'h2',
    'path': '../../vendor/h2-0.4.15',
    'default-features': False,
}
_SCOPED_RUSTLS = 'vendor/rustls-0.23.46'
_SCOPED_RUSTLS_PIN = 'scripts/ci-rustls-0.23.46-originals.json'
_SCOPED_RUSTLS_PIN_SHA256 = 'f62044d70464bcdf7e1a4283e9f1736d95dd22a20176c2242140f77207bcd1cf'
_SCOPED_RUSTLS_CRATE_SHA256 = '48e13bd8c0e9365c43cfa5c9e8f9ad49d3c8444926c9aac819e0e4dc503c8fdf'
# Canonical JSON of the audited workspace [profile] table. There are no
# release or Rustls/dependency overrides in this snapshot: packaging and ecs
# inherit release with the same cfg-relevant settings, and the named dev
# overrides are for packages outside the staged Rustls dependency graph.
_SCOPED_RUSTLS_WORKSPACE_PROFILES_SHA256 = '40c9c9af01bbb4adfba5e86b380d51d60d3c9db7d73ff877bbc44c1f18674adc'
# The baseline jobs run these repository inputs before the pinned driver.
_SCOPED_RUSTLS_WORKFLOW_INPUTS = (
    '.github/workflows/rust.yml',
    '.github/workflows/rust-full.yml',
    '.github/actions/setup-linux-mold',
    '.cargo',
    'rust-toolchain',
    'rust-toolchain.toml',
    'scripts/ci-rust-cache-toolchains.py',
    'scripts/ci-workspace-rustfmt.py',
    'scripts/find-python-with-module.sh',
    'scripts/viewer-dependency-preflight.sh',
    'scripts/ci-test-artifacts.py',
    'scripts/ci-required-scope.json',
)
_SCOPED_RUSTLS_FIXTURES = 'scripts/ci-prepare-linux-gateway-rustls-fixtures.py'
_SCOPED_RUSTLS_FIXTURES_SHA256 = '3ebf06994b4cdc20298c59a432d31a0bd869771ef586698ec58197603e99fce0'
_SCOPED_VENDOR_TARGET = 'cfg(target_os = "linux")'
_SCOPED_RUSTLS_ALIAS = 'bounded_rustls'
_SCOPED_RUSTLS_DEPENDENCY = {
    'package': 'rustls',
    'path': '../../vendor/rustls-0.23.46',
    'default-features': False,
    'features': ['std', 'ring'],
}
_SCOPED_RUSTLS_ENTRY = '  run_cargo fetch --locked\n'
_SCOPED_RUSTLS_UNIT_FEATURES = ('std', 'ring', 'tls12')
_SCOPED_RUSTLS_RELEASE_FEATURES = ('std', 'ring')
_SCOPED_RUSTLS_DEV_CHECK_FEATURES = (_SCOPED_RUSTLS_RELEASE_FEATURES, ())
_SCOPED_RUSTLS_DRIVER = (
    'if [[ "${tier:-}" == required && "${group:-}" == rust_baseline && "$(uname -s)" == Linux '
    '&& -f "$repo_root/vendor/rustls-0.23.46/Cargo.toml" ]]; then\n'
    '  (\n'
    '    unset GITHUB_TOKEN GH_TOKEN\n'
    '    cd "$repo_root"\n'
    '    stage=$(mktemp -d)\n'
    '    trap \'rm -rf -- "$stage"\' EXIT\n'
    f'    python3 -I ./{_SCOPED_RUSTLS_FIXTURES} "$stage"\n'
    '    export CARGO_TARGET_DIR="$repo_root/target/rustls-0.23.46-qualification"\n'
    '    cd "$stage"\n'
    '    env -u RUSTC_WRAPPER cargo test --locked --manifest-path ./vendor/rustls-0.23.46/Cargo.toml '
    f'--no-default-features --features {",".join(_SCOPED_RUSTLS_UNIT_FEATURES)} --lib\n'
    '    env -u RUSTC_WRAPPER cargo build --locked --release --manifest-path ./vendor/rustls-0.23.46/Cargo.toml '
    f'--no-default-features --features {",".join(_SCOPED_RUSTLS_RELEASE_FEATURES)} --lib\n'
    '  )\n'
    'fi\n'
)
_SCOPED_RUSTLS_CHECKS_DRIVER = _SCOPED_RUSTLS_DRIVER.replace(
    '  )\n', ''.join(
        '    env -u RUSTC_WRAPPER cargo check --locked --manifest-path ./vendor/rustls-0.23.46/Cargo.toml '
        '--no-default-features' + (' --features ' + ','.join(features) if features else '') + ' --lib\n'
        for features in _SCOPED_RUSTLS_DEV_CHECK_FEATURES) + '  )\n')


def _is_shell_ident(name):
    return bool(name) and (name[0].isalpha() or name[0] == '_') and all(ch.isalnum() or ch == '_' for ch in name)


def _is_env_assignment(token):
    name, sep, _ = token.partition('=')
    return sep == '=' and _is_shell_ident(name)


def _ends_with_shell_continuation(line):
    in_sq = False
    in_dq = False
    i, n = 0, len(line)
    while i < n:
        ch = line[i]
        if in_sq:
            if ch == "'":
                in_sq = False
            i += 1
            continue
        if in_dq:
            if ch == '\\':
                if i + 1 == n:
                    return True
                i += 2
                continue
            if ch == '"':
                in_dq = False
            i += 1
            continue
        if ch == '#' and (i == 0 or line[i - 1] in (' ', '\t')):
            return False
        if ch == '\\':
            if i + 1 == n:
                return True
            i += 2
            continue
        if ch == "'":
            in_sq = True
        elif ch == '"':
            in_dq = True
        i += 1
    return False


def _find_heredocs(line):
    specs = []
    in_sq = False
    i, n = 0, len(line)
    while i < n:
        ch = line[i]
        if in_sq:
            if ch == "'":
                in_sq = False
            i += 1
            continue
        if ch == '\\':
            i += 2
            continue
        if ch == "'":
            in_sq = True
            i += 1
            continue
        if ch == '#' and (i == 0 or line[i - 1] in (' ', '\t')):
            break
        if ch == '<' and i + 1 < n and line[i + 1] == '<':
            if (i > 0 and line[i - 1] == '<') or (i + 2 < n and line[i + 2] == '<'):
                i += 1
                continue
            j = i + 2
            strip_tabs = j < n and line[j] == '-'
            if strip_tabs:
                j += 1
            while j < n and line[j] in (' ', '\t'):
                j += 1
            delim = []
            while j < n and line[j] not in (' ', '\t', ';', '&', '|', '<', '>', ')'):
                if line[j] in ("'", '"'):
                    quote = line[j]
                    end = line.find(quote, j + 1)
                    if end == -1:
                        return specs
                    delim.append(line[j + 1:end])
                    j = end + 1
                elif line[j] == '\\' and j + 1 < n:
                    delim.append(line[j + 1])
                    j += 2
                else:
                    delim.append(line[j])
                    j += 1
            if delim:
                specs.append((''.join(delim), strip_tabs))
            i = j
            continue
        i += 1
    return specs


def _tokenize_simple_shell_command(line):
    tokens = []
    i, n = 0, len(line)
    while i < n:
        while i < n and line[i] in (' ', '\t'):
            i += 1
        if i >= n or line[i] == '#':
            break
        buf = []
        while i < n and line[i] not in (' ', '\t'):
            ch = line[i]
            if ch in (';', '&', '|', '<', '>', '(', ')', '`'):
                return None
            if ch == '$' and i + 1 < n and line[i + 1] == '(':
                return None
            if ch == "'":
                end = line.find("'", i + 1)
                if end == -1:
                    return None
                buf.append(line[i + 1:end])
                i = end + 1
            elif ch == '"':
                i += 1
                while i < n and line[i] != '"':
                    if line[i] == '`' or (line[i] == '$' and i + 1 < n and line[i + 1] == '('):
                        return None
                    if line[i] == '\\' and i + 1 < n and line[i + 1] in ('"', '\\', '$', '`'):
                        buf.append(line[i + 1])
                        i += 2
                    else:
                        buf.append(line[i])
                        i += 1
                if i >= n:
                    return None
                i += 1
            elif ch == '\\':
                if i + 1 >= n:
                    return None
                buf.append(line[i + 1])
                i += 2
            else:
                buf.append(ch)
                i += 1
        tokens.append(''.join(buf))
    return tokens


def _driver_executes_vendor_manifest_tests(driver_text, vendor_prefix):
    expected_manifest = f'{vendor_prefix}/Cargo.toml'
    allowed_manifests = {expected_manifest, f'./{expected_manifest}'}
    raw_lines = driver_text.splitlines()
    pending_heredocs = []
    line_idx = 0
    while line_idx < len(raw_lines):
        line = raw_lines[line_idx].rstrip('\r')
        line_idx += 1
        if pending_heredocs:
            delim, strip_tabs = pending_heredocs[0]
            if (line.lstrip('\t') if strip_tabs else line) == delim:
                pending_heredocs.pop(0)
            continue
        while _ends_with_shell_continuation(line) and line_idx < len(raw_lines):
            nxt = raw_lines[line_idx].rstrip('\r')
            line_idx += 1
            line = line[:-1] + ' ' + nxt
        pending_heredocs.extend(_find_heredocs(line))
        if pending_heredocs or expected_manifest not in line:
            continue
        tokens = _tokenize_simple_shell_command(line)
        if not tokens:
            continue
        idx, count = 0, len(tokens)
        valid_prefix = True
        while idx < count:
            tok = tokens[idx]
            if tok == 'run' or _is_env_assignment(tok):
                idx += 1
            elif tok == 'env':
                idx += 1
                while idx < count:
                    cur = tokens[idx]
                    if cur == '-u':
                        if idx + 1 >= count or not _is_shell_ident(tokens[idx + 1]):
                            valid_prefix = False
                            break
                        idx += 2
                    elif cur.startswith('-u') and _is_shell_ident(cur[2:]):
                        idx += 1
                    elif _is_env_assignment(cur):
                        idx += 1
                    else:
                        break
                if not valid_prefix:
                    break
            else:
                break
        if not valid_prefix or idx + 1 >= count:
            continue
        if tokens[idx] not in ('cargo', 'run_cargo') or tokens[idx + 1] != 'test':
            continue
        args = tokens[idx + 2:]
        if (any('$' in arg or '`' in arg for arg in args)
                or '--no-run' in args
                or '--list' in args
                or any(arg.startswith('--no-run=') for arg in args)):
            continue
        cargo_args = args[:args.index('--')] if '--' in args else args
        has_manifest = False
        arg_idx = 0
        while arg_idx < len(cargo_args):
            arg = cargo_args[arg_idx]
            if arg == '--manifest-path':
                if arg_idx + 1 >= len(cargo_args) or cargo_args[arg_idx + 1] not in allowed_manifests:
                    has_manifest = False
                    break
                has_manifest = True
                arg_idx += 2
            elif arg.startswith('--manifest-path='):
                if arg.split('=', 1)[1] not in allowed_manifests:
                    has_manifest = False
                    break
                has_manifest = True
                arg_idx += 1
            else:
                arg_idx += 1
        if has_manifest:
            return True
    return False


def _scoped_vendor_consumer(source, root_manifest, policy_ref, *,
                            package, directory, alias, dependency, label, repo=None):
    """Require the single consumer declared in trusted CI policy."""
    try:
        raw = _git_regular_blob_bytes(policy_ref, 'scripts/ci-required-scope.json', repo=repo)
        consumer = _strict_json_object(raw).get(f'scoped_{package}_consumer') if raw is not None else None
    except (OSError, subprocess.CalledProcessError, ValueError, UnicodeError) as error:
        raise ScopedVendorTopologyError(f'invalid trusted scoped {label} consumer declaration') from error
    if (not isinstance(consumer, dict) or set(consumer) != {'manifest', 'package'}
            or not all(isinstance(value, str) and value for value in consumer.values())):
        raise ScopedVendorTopologyError(f'missing trusted scoped {label} consumer declaration')

    matches = _scoped_vendor_path_consumers(source, root_manifest, package, directory, label, repo=repo)
    if matches != [(consumer['manifest'], consumer['package'], _SCOPED_VENDOR_TARGET,
                    'dependencies', alias, dependency)]:
        raise ScopedVendorTopologyError(f'scoped {label} requires the sole Linux WorldService path dependency')


def _scoped_vendor_path_consumers(source, root_manifest, package, directory, label, *, repo=None):
    packages = (package,) if isinstance(package, str) else package
    if root_manifest.get('replace'):
        raise ScopedVendorTopologyError(f'scoped {label} cannot coexist with root Cargo replacements')
    for registry in root_manifest.get('patch', {}).values():
        for name, spec in registry.items():
            dep_path = spec.get('path') if isinstance(spec, dict) else None
            if (name in packages or (isinstance(spec, dict) and spec.get('package') in packages)
                    or (isinstance(dep_path, str) and posixpath.normpath(dep_path) == directory)):
                raise ScopedVendorTopologyError(f'scoped {label} cannot override the root registry package')

    # TOML may encode a path using Unicode escapes. Enumerate manifests by
    # their committed paths and compare decoded dependencies, never raw text.
    manifests = []
    for record in git('ls-tree', '-r', '-z', source, repo=repo).split(b'\0'):
        identity, _, raw_path = record.partition(b'\t')
        if raw_path.rsplit(b'/', 1)[-1] != b'Cargo.toml':
            continue
        path = raw_path.decode('utf-8', 'surrogateescape')
        mode, kind, oid = identity.split()
        if kind != b'blob' or mode not in (b'100644', b'100755'):
            raise ScopedVendorTopologyError(f'non-regular scoped {label} consumer manifest: {path}')
        manifests.append((path, oid))
    source_cache = GitSourceCache(repo=repo)
    source_cache.load(oid for _, oid in manifests)

    matches = []
    for path, oid in manifests:
        try:
            manifest = tomllib.loads(source_cache.blobs[oid].decode())
        except (ValueError, UnicodeError) as error:
            raise ScopedVendorTopologyError(f'invalid scoped {label} consumer manifest: {path}') from error
        tables = [(None, manifest), ('workspace', manifest.get('workspace', {}))]
        tables.extend(manifest.get('target', {}).items())
        for target, table in tables:
            for kind in ('dependencies', 'dev-dependencies', 'build-dependencies'):
                for name, spec in table.get(kind, {}).items():
                    dep_path = spec.get('path') if isinstance(spec, dict) else None
                    if not isinstance(dep_path, str):
                        continue
                    normalized = posixpath.normpath(posixpath.join(posixpath.dirname(path), dep_path))
                    if normalized == directory or spec.get('package', name) in packages:
                        matches.append((path, manifest.get('package', {}).get('name'),
                                        target, kind, name, spec))
    return matches


def _scoped_rustls_consumer(source, root_manifest, policy_ref, *, repo=None):
    return _scoped_vendor_consumer(
        source, root_manifest, policy_ref, package='rustls', directory=_SCOPED_RUSTLS,
        alias=_SCOPED_RUSTLS_ALIAS, dependency=_SCOPED_RUSTLS_DEPENDENCY, label='Rustls', repo=repo)


def _pristine_ring_namespace(policy_ref, *, repo=None):
    pin = _git_regular_blob_bytes(policy_ref, _PRISTINE_RING_NAMESPACE_PIN, repo=repo)
    if pin is None or hashlib.sha256(pin).hexdigest() != _PRISTINE_RING_NAMESPACE_PIN_SHA256:
        raise ScopedVendorTopologyError('missing or drifted trusted Ring namespace pin')
    return _strict_json_object(pin)


def _verify_pristine_ring(source, root_manifest, policy_ref, source_cache):
    repo = source_cache.repo
    try:
        pin = _git_regular_blob_bytes(policy_ref, _PRISTINE_RING_PIN, repo=repo)
        if pin is None or hashlib.sha256(pin).hexdigest() != _PRISTINE_RING_PIN_SHA256:
            raise ScopedVendorTopologyError('missing or drifted trusted Ring archive pin')
        expected = _strict_json_object(pin)
        workspace = root_manifest['workspace']
        if (_PRISTINE_RING not in {posixpath.normpath(item) for item in workspace.get('exclude', ())}
                or any(fnmatch.fnmatchcase(_PRISTINE_RING, member.rstrip('/'))
                       for member in workspace.get('members', ()))):
            raise ScopedVendorTopologyError('pristine Ring must be an excluded standalone package')
        if _scoped_vendor_path_consumers(source, root_manifest, ('ring', 'oasis7_ring_rsa'),
                                         _PRISTINE_RING, 'Ring', repo=repo):
            raise ScopedVendorTopologyError('pristine Ring cannot have a workspace path consumer')
        config_root = git('ls-tree', '-z', source, '--', '.cargo', repo=repo)
        if config_root and not config_root.startswith(b'040000 tree '):
            raise ScopedVendorTopologyError('pristine Ring requires a regular repository Cargo config directory')
        for path in ('.cargo/config', '.cargo/config.toml'):
            entry = git('ls-tree', '-z', source, '--', path, repo=repo)
            if not entry:
                continue
            if not entry.startswith((b'100644 blob ', b'100755 blob ')):
                raise ScopedVendorTopologyError('pristine Ring requires regular repository Cargo config files')
            raw = _git_regular_blob_bytes(source, path, repo=repo)
            config = tomllib.loads(raw.decode())
            if (config.get('paths') or config.get('patch') or 'include' in config
                    or config.get('source', {}).get('crates-io')
                    or config.get('registries', {}).get('crates-io', {}).get('index')):
                raise ScopedVendorTopologyError('pristine Ring cannot coexist with Cargo config overrides')
        lock = _git_regular_blob_bytes(source, 'Cargo.lock', repo=repo)
        packages = tomllib.loads((lock or b'').decode())['package']
        ring_entries = [entry for entry in packages if entry.get('name') == 'ring']
        original = [entry for entry in ring_entries if entry.get('version') == '0.17.14']
        if (len(original) != 1 or any('source' not in entry for entry in ring_entries)
                or any(entry.get('name') == 'oasis7_ring_rsa' for entry in packages)
                or original[0].get('source') != 'registry+https://github.com/rust-lang/crates.io-index'
                or original[0].get('checksum') != expected['crate_archive_sha256']):
            raise ScopedVendorTopologyError('pristine Ring requires the original Registry lock source')
        inventory = {}
        prefix = _PRISTINE_RING.encode() + b'/'
        tree = git('ls-tree', '-rz', source, '--', _PRISTINE_RING, repo=repo)
        for record in filter(None, tree.split(b'\0')):
            metadata, path = record.split(b'\t', 1)
            mode, kind, oid = metadata.split()
            if mode != b'100644' or kind != b'blob' or not path.startswith(prefix):
                raise ScopedVendorTopologyError(f'unqualified pristine Ring tree entry: {path!r}')
            inventory[path[len(prefix):]] = oid
        if len(inventory) != expected['archive_file_count']:
            raise ScopedVendorTopologyError('pristine Ring archive file count differs from the trusted pin')
        source_cache.load(inventory.values())
        fingerprint = hashlib.sha256()
        for name, oid in sorted(inventory.items()):
            digest = hashlib.sha256(source_cache.blobs[oid]).hexdigest().encode()
            fingerprint.update(name + b'\0' + digest + b'\n')
        digest = fingerprint.hexdigest()
        variant = 'stock'
        if digest != expected['archive_tree_sha256']:
            namespace = _pristine_ring_namespace(policy_ref, repo=repo)
            if digest != namespace['namespaced_tree_sha256']:
                raise ScopedVendorTopologyError('pristine Ring archive content differs from the trusted pin')
            variant = 'namespaced'
        return variant, {_PRISTINE_RING + '/' + name.decode() for name in inventory if name.endswith(b'.rs')}
    except ScopedVendorTopologyError:
        raise
    except (OSError, subprocess.CalledProcessError, KeyError, ValueError, TypeError, AttributeError) as error:
        raise ScopedVendorTopologyError('cannot verify the pristine Ring archive and lock') from error


def _require_pristine_ring_harness(source, policy_ref, *, repo=None, historical_step=False):
    path = 'scripts/ci-tests.sh'
    trusted = _git_regular_blob_bytes(policy_ref, path, repo=repo)
    driver = _git_regular_blob_bytes(source, path, repo=repo)
    mode = git('ls-tree', '-z', source, '--', path, repo=repo)
    preparer = _git_regular_blob_bytes(source, _PRISTINE_RING_FIXTURES, repo=repo)
    pin = _git_regular_blob_bytes(source, _PRISTINE_RING_PIN, repo=repo)
    trusted_pin = _git_regular_blob_bytes(policy_ref, _PRISTINE_RING_PIN, repo=repo)
    pin_ok = (pin is not None and trusted_pin == pin
              and hashlib.sha256(pin).hexdigest() == _PRISTINE_RING_PIN_SHA256)
    if historical_step:
        driver_ok = trusted is not None and _driver_executes_vendor_manifest_tests(
            trusted.decode('utf-8', 'replace'), _PRISTINE_RING)
        preparer_ok = preparer is not None and preparer == _git_regular_blob_bytes(
            policy_ref, _PRISTINE_RING_FIXTURES, repo=repo)
    else:
        driver_ok = trusted is not None and trusted.count(_PRISTINE_RING_DRIVER.encode()) == 1
        preparer_ok = preparer is not None and hashlib.sha256(preparer).hexdigest() == _PRISTINE_RING_FIXTURES_SHA256
    if (trusted is None or driver != trusted
            or not mode.startswith(b'100755 blob ')
            or not driver_ok
            or not _scoped_rustls_workflow_inputs_match(policy_ref, source, repo=repo)
            or not preparer_ok
            or not pin_ok):
        raise ScopedVendorTopologyError('pristine Ring requires the trusted native test and release harness')


def _require_pristine_ring_namespace_inputs(source, namespace, *, repo=None):
    _pristine_ring_namespace(source, repo=repo)
    for path, expected in namespace['probe_inputs'].items():
        mode = git('ls-tree', '-z', source, '--', path, repo=repo)
        blob = _git_regular_blob_bytes(source, path, repo=repo)
        if (not mode.startswith(b'100644 blob ') or blob is None
                or hashlib.sha256(blob).hexdigest() != expected['sha256']):
            raise ScopedVendorTopologyError(f'pristine Ring namespace probe input differs from the pin: {path}')


def _verify_ring_transition(base, source, policy_ref, source_cache, *, historical_step=False):
    repo = source_cache.repo
    changed = set(filter(None, git('diff', '--name-only', '--no-renames', '-z',
                                   base, source, '--', _PRISTINE_RING, repo=repo).split(b'\0')))
    if not changed:
        return

    def variant(ref):
        if not git('ls-tree', '-z', ref, '--', _PRISTINE_RING, repo=repo):
            return None
        raw = _git_regular_blob_bytes(ref, 'Cargo.toml', repo=repo)
        if raw is None:
            raise ScopedVendorTopologyError('pristine Ring requires a regular workspace manifest')
        return _verify_pristine_ring(ref, tomllib.loads(raw.decode()), policy_ref, source_cache)[0]

    before, after = variant(base), variant(source)
    if (before, after) == (None, 'stock'):
        _require_pristine_ring_harness(source, policy_ref, repo=repo, historical_step=historical_step)
        return
    if (before, after) != ('stock', 'namespaced'):
        raise ScopedVendorTopologyError('Ring archive must import stock and can only transition from stock to its Linux namespace')
    namespace = _pristine_ring_namespace(policy_ref, repo=repo)
    expected = {_PRISTINE_RING.encode() + b'/' + path.encode() for path in namespace['package_overrides']}
    if changed != expected:
        raise ScopedVendorTopologyError('pristine Ring namespace transition must change exactly four pinned packaging files')
    for ref, form in ((base, 'stock'), (source, 'namespaced')):
        for path, overrides in namespace['package_overrides'].items():
            blob = _git_regular_blob_bytes(ref, f'{_PRISTINE_RING}/{path}', repo=repo)
            if blob is None or hashlib.sha256(blob).hexdigest() != overrides[form + '_sha256']:
                raise ScopedVendorTopologyError(f'pristine Ring {form} packaging input differs from the pin: {path}')
    # Historical replay is available for original imports only. Qualification
    # of the namespaced package always requires the exact dual-link driver.
    _require_pristine_ring_harness(source, policy_ref, repo=repo)
    _require_pristine_ring_namespace_inputs(source, namespace, repo=repo)


def _verify_scoped_h2(source, root_manifest, policy_ref, source_cache, *, importing=False):
    """Verify the immutable h2 inputs, committed source inventory and Cargo binding."""
    repo = source_cache.repo
    _scoped_vendor_consumer(
        source, root_manifest, policy_ref, package='h2', directory=_SCOPED_H2,
        alias='bounded_h2', dependency=_SCOPED_H2_DEPENDENCY, label='h2', repo=repo)
    try:
        raw = _git_regular_blob_bytes(policy_ref, _SCOPED_H2_PIN, repo=repo)
        if raw is None or hashlib.sha256(raw).hexdigest() != _SCOPED_H2_PIN_SHA256:
            raise ScopedVendorTopologyError('missing or drifted trusted h2 archive inventory')
        pin = _strict_json_object(raw)
        expected = pin['files_sha256']
        provenance_path = 'upstream-source-sha256.json'
        patches_path = 'local-patch-sha256.json'
        found = {}
        for entry in filter(None, git('ls-tree', '-r', '-z', source, '--', _SCOPED_H2,
                                      repo=repo).split(b'\0')):
            metadata, path = entry.split(b'\t', 1)
            mode, kind, oid = metadata.split()
            relative = path.decode().removeprefix(_SCOPED_H2 + '/')
            if mode != b'100644' or kind != b'blob':
                raise ScopedVendorTopologyError(f'unqualified h2 tree entry: {relative}')
            found[relative] = oid
        records = {provenance_path}
        if patches_path in found:
            if importing:
                raise ScopedVendorTopologyError('scoped h2 requires a pristine import before source edits')
            records.add(patches_path)
        if not records <= found.keys():
            raise ScopedVendorTopologyError('scoped h2 requires the exact pristine archive files and provenance')
        source_cache.load(found.values())
        provenance = _strict_json_object(source_cache.blobs[found[provenance_path]])
        unchanged = provenance.get('unchanged_files_sha256')
        patched = (_strict_json_object(source_cache.blobs[found[patches_path]])
                   if patches_path in found else {})
        if not isinstance(unchanged, dict) or provenance != {
            'crate': 'h2',
            'version': '0.4.15',
            'source': 'registry+https://github.com/rust-lang/crates.io-index',
            'crate_archive_sha256': pin['crate_archive_sha256'],
            'upstream_git_revision': pin['upstream_git_revision'],
            'unchanged_files_sha256': unchanged,
        }:
            raise ScopedVendorTopologyError('scoped h2 provenance differs from the trusted pin')

        def patchable(name):
            return name.startswith('src/') and name.endswith('.rs')

        if (not unchanged.keys().isdisjoint(patched)
                or found.keys() != unchanged.keys() | patched.keys() | records
                or any(not patchable(path) or expected.get(path) == digest
                       for path, digest in patched.items())
                or any(path not in unchanged for path in expected if not patchable(path))
                or 'src/lib.rs' not in found
                or (patches_path not in found and unchanged != expected)):
            raise ScopedVendorTopologyError('scoped h2 requires the exact pristine archive files and qualified source inventory')
        for path, digest in unchanged.items():
            if expected.get(path) != digest:
                raise ScopedVendorTopologyError(f'scoped h2 input differs from the trusted pin: {path}')
        for path, digest in (unchanged | patched).items():
            if hashlib.sha256(source_cache.blobs[found[path]]).hexdigest() != digest:
                raise ScopedVendorTopologyError(f'scoped h2 input differs from the trusted pin or local inventory: {path}')
        lock = _git_regular_blob_bytes(source, 'Cargo.lock', repo=repo)
        packages = tomllib.loads(lock.decode())['package']
        h2_entries = [entry for entry in packages if entry.get('name') == 'h2']
        path_entries = [entry for entry in h2_entries if 'source' not in entry]
        if (len(path_entries) != 1 or path_entries[0].get('version') != '0.4.15'
                or 'checksum' in path_entries[0]):
            raise ScopedVendorTopologyError('scoped h2 lock lacks the exact local source')
        if importing and not any(entry.get('version') == '0.4.15'
                                 and entry.get('source') == provenance['source']
                                 and entry.get('checksum') == pin['crate_archive_sha256']
                                 for entry in h2_entries):
            raise ScopedVendorTopologyError('scoped h2 import must preserve the exact registry source')
    except ScopedVendorTopologyError:
        raise
    except (OSError, subprocess.CalledProcessError, KeyError, ValueError, TypeError, AttributeError) as error:
        raise ScopedVendorTopologyError('cannot verify the exact pristine h2 archive and lock') from error


def _require_scoped_h2_harness(base, source, policy_ref, *, repo=None, historical_step=False):
    for ref in (base, source):
        _require_scoped_rustls_workspace_profiles(ref, repo=repo, label='h2')
    if not _scoped_rustls_workflow_inputs_match(policy_ref, source, repo=repo):
        raise ScopedVendorTopologyError('scoped h2 baseline workflow inputs differ from trusted policy')
    driver_path = 'scripts/ci-tests.sh'
    trusted = _git_regular_blob_bytes(policy_ref, driver_path, repo=repo)
    driver = _git_regular_blob_bytes(source, driver_path, repo=repo)
    mode = git('ls-tree', '-z', source, '--', driver_path, repo=repo)
    preparer = _git_regular_blob_bytes(source, _SCOPED_H2_FIXTURES, repo=repo)
    pin = _git_regular_blob_bytes(source, _SCOPED_H2_PIN, repo=repo)
    trusted_pin = _git_regular_blob_bytes(policy_ref, _SCOPED_H2_PIN, repo=repo)
    pin_ok = (pin is not None and trusted_pin == pin
              and hashlib.sha256(pin).hexdigest() == _SCOPED_H2_PIN_SHA256)
    if historical_step:
        driver_ok = trusted is not None and _driver_executes_vendor_manifest_tests(
            trusted.decode('utf-8', 'replace'), _SCOPED_H2)
        preparer_ok = preparer is not None and preparer == _git_regular_blob_bytes(
            policy_ref, _SCOPED_H2_FIXTURES, repo=repo)
    else:
        driver_ok = trusted is not None and trusted.count(_SCOPED_H2_DRIVER.encode()) == 1
        preparer_ok = preparer is not None and hashlib.sha256(preparer).hexdigest() == _SCOPED_H2_FIXTURES_SHA256
    if (trusted is None or driver != trusted
            or not mode.startswith(b'100755 blob ')
            or not driver_ok
            or not preparer_ok
            or not pin_ok):
        raise ScopedVendorTopologyError('scoped h2 requires the trusted baseline driver and pinned fixture preparer')


def _scoped_h2_patch_profiles(base, policy_ref, source, *, historical_step=False):
    manifest = f'{_SCOPED_H2}/Cargo.toml'
    manifests = [_git_regular_blob_bytes(ref, manifest) for ref in (base, source)]
    if any(blob is None for blob in manifests):
        return ()
    pin = _git_regular_blob_bytes(policy_ref, _SCOPED_H2_PIN)
    if pin is None or hashlib.sha256(pin).hexdigest() != _SCOPED_H2_PIN_SHA256:
        return ()
    expected = _strict_json_object(pin)['files_sha256']['Cargo.toml']
    if any(hashlib.sha256(blob).hexdigest() != expected for blob in manifests):
        return ()
    _require_scoped_h2_harness(base, source, policy_ref, historical_step=historical_step)
    # The pinned Linux driver executes the default-off library unit harness
    # and builds the same library without tests in the release context.
    return ((True, ()), (False, ()))


def _driver_executes_scoped_rustls_tests(policy_ref, candidate_driver, *, require_dev_checks=False, repo=None):
    """Attest the complete trusted driver with only the Rustls test block added."""
    policy_driver_raw = _git_regular_blob_bytes(policy_ref, 'scripts/ci-tests.sh', repo=repo)
    if policy_driver_raw is None:
        return False
    expected = policy_driver_raw.decode('utf-8')
    anchor = _SCOPED_RUSTLS_ENTRY
    if expected.count(anchor) != 1:
        return False
    blocks = tuple(
        ''.join('  ' + line for line in block.splitlines(keepends=True))
        for block in (_SCOPED_RUSTLS_CHECKS_DRIVER, _SCOPED_RUSTLS_DRIVER)
    )
    for block in blocks:
        expected = expected.replace(anchor + block, anchor)
    accepted = blocks[:1] if require_dev_checks else blocks
    # The trusted Rust baseline validates the execution plan and fetches the
    # locked workspace before running the exact isolated qualification.
    return (any(candidate_driver == expected.replace(anchor, anchor + block) for block in accepted)
            and _driver_executes_vendor_manifest_tests(candidate_driver, _SCOPED_RUSTLS))


def _scoped_rustls_workflow_inputs_match(policy_ref, source, *, repo=None):
    # The tested checkout executes these inputs before invoking ci-tests.sh.
    # Compare the complete entries, including subtree hashes and file modes.
    args = ('--', *_SCOPED_RUSTLS_WORKFLOW_INPUTS)
    return git('ls-tree', '-z', policy_ref, *args, repo=repo) == git(
        'ls-tree', '-z', source, *args, repo=repo)



def _require_scoped_rustls_workspace_profiles(ref, *, repo=None, label='Rustls'):
    # An excluded standalone Cargo manifest does not inherit consumer
    # profiles. Check against the audited policy even if the override is
    # already present in the base, and cover package overrides and inheritance.
    try:
        raw = _git_regular_blob_bytes(ref, 'Cargo.toml', repo=repo)
        profiles = tomllib.loads(raw.decode()).get('profile', {}) if raw is not None else {}
        encoded = json.dumps(profiles, sort_keys=True, separators=(',', ':'), allow_nan=False).encode()
        if hashlib.sha256(encoded).hexdigest() != _SCOPED_RUSTLS_WORKSPACE_PROFILES_SHA256:
            raise ScopedVendorTopologyError(f'scoped {label} workspace profiles differ from the audited release profile')

        config_root = git('ls-tree', '-z', ref, '--', '.cargo', repo=repo)
        if config_root and not config_root.startswith(b'040000 tree '):
            raise ScopedVendorTopologyError(f'scoped {label} requires a regular repository Cargo config directory')
        for path in ('.cargo/config', '.cargo/config.toml'):
            entry = git('ls-tree', '-z', ref, '--', path, repo=repo)
            if not entry:
                continue
            if not entry.startswith((b'100644 blob ', b'100755 blob ')):
                raise ScopedVendorTopologyError(f'scoped {label} requires regular repository Cargo config files')
            raw = _git_regular_blob_bytes(ref, path, repo=repo)
            if raw is None:
                continue
            config = tomllib.loads(raw.decode())
            env_names = config.get('env', {})
            if ('profile' in config or 'include' in config
                    or any(name.startswith('CARGO_PROFILE_') for name in env_names)):
                raise ScopedVendorTopologyError(f'scoped {label} cannot qualify a Cargo profile override in {path}')
            if (config.get('paths') or config.get('patch')
                    or config.get('source', {}).get('crates-io')
                    or config.get('registries', {}).get('crates-io', {}).get('index')):
                raise ScopedVendorTopologyError(f'scoped {label} cannot qualify a Cargo source override in {path}')
            # Even without a profile table, -C options can alter release cfg
            # values. The baseline has no repository-level Rust flag override.
            if ('rustflags' in config.get('build', {})
                    or any('rustflags' in table for table in config.get('target', {}).values())
                    or any(name in {'RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS', 'CARGO_BUILD_RUSTFLAGS'}
                           or (name.startswith('CARGO_TARGET_') and name.endswith('_RUSTFLAGS'))
                           for name in env_names)):
                raise ScopedVendorTopologyError(f'scoped {label} cannot qualify a Cargo rustflags override in {path}')
    except ScopedVendorTopologyError:
        raise
    except (OSError, subprocess.CalledProcessError, ValueError, TypeError, UnicodeError) as error:
        raise ScopedVendorTopologyError(f'unable to verify scoped {label} workspace profiles') from error


def _scoped_rustls_fixtures_are_pinned(ref, *, repo=None):
    preparer = _git_regular_blob_bytes(ref, _SCOPED_RUSTLS_FIXTURES, repo=repo)
    return preparer is not None and hashlib.sha256(preparer).hexdigest() == _SCOPED_RUSTLS_FIXTURES_SHA256


def _verify_scoped_rustls_file_inventory(source, policy_ref, source_cache):
    # The selector proves Rust source under src/ only. Keep every other
    # upstream blob fixed and disallow extra compile/data inputs outside it.
    try:
        pin = _git_regular_blob_bytes(policy_ref, _SCOPED_RUSTLS_PIN, repo=source_cache.repo)
        if pin is None or hashlib.sha256(pin).hexdigest() != _SCOPED_RUSTLS_PIN_SHA256:
            raise ScopedVendorTopologyError('missing or drifted trusted Rustls archive inventory')
        inventory = _strict_json_object(pin)
        files = inventory.get('files_sha256')
    except ScopedVendorTopologyError:
        raise
    except (OSError, subprocess.CalledProcessError, ValueError, UnicodeError) as error:
        raise ScopedVendorTopologyError('invalid trusted Rustls archive inventory') from error
    if (not isinstance(files, dict)
            or inventory.get('crate_archive_sha256') != _SCOPED_RUSTLS_CRATE_SHA256):
        raise ScopedVendorTopologyError('missing trusted Rustls archive inventory')

    def patchable(path):
        return path.startswith('src/') and path.endswith('.rs') and path != 'src/test_macros.rs'

    provenance = {'upstream-source-sha256.json', 'local-patch-sha256.json'}
    fixed = {path: digest for path, digest in files.items() if not patchable(path)}
    found = {}
    prefix = _SCOPED_RUSTLS + '/'
    listing = git('ls-tree', '-r', '-z', source, '--', _SCOPED_RUSTLS, repo=source_cache.repo)
    for record in filter(None, listing.split(b'\0')):
        entry, raw_path = record.split(b'\t', 1)
        mode, kind, oid = entry.split()
        path = raw_path.decode('utf-8', 'surrogateescape').removeprefix(prefix)
        if mode != b'100644' or kind != b'blob' or (
                path not in provenance and path not in fixed and not patchable(path)):
            raise ScopedVendorTopologyError(f'unqualified file in scoped Rustls inventory: {path}')
        if path in fixed:
            found[path] = oid
    if set(found) != set(fixed):
        raise ScopedVendorTopologyError('scoped Rustls archive inventory lost a fixed file')
    source_cache.load(found.values())
    for path, oid in found.items():
        if hashlib.sha256(source_cache.blobs[oid]).hexdigest() != fixed[path]:
            raise ScopedVendorTopologyError(f'scoped Rustls archive input differs from the trusted pin: {path}')


def _scoped_rustls_patch_profiles(base, policy_ref, source, *, historical_step=False):
    """Return executed test/check tuples for an already-imported vendor crate."""
    if historical_step:
        trusted_prep = _git_regular_blob_bytes(policy_ref, _SCOPED_RUSTLS_FIXTURES)
        if not trusted_prep or any(_git_regular_blob_bytes(ref, _SCOPED_RUSTLS_FIXTURES) != trusted_prep
                                   for ref in (base, source)):
            return ()
    elif not (_scoped_rustls_fixtures_are_pinned(base) and _scoped_rustls_fixtures_are_pinned(source)):
        return ()
    if not _scoped_rustls_workflow_inputs_match(policy_ref, source):
        return ()
    for ref in (base, source):
        _require_scoped_rustls_workspace_profiles(ref)
        if not git('ls-tree', '-z', ref, '--', 'scripts/ci-tests.sh').startswith(b'100755 blob '):
            return ()
    base_driver = _git_regular_blob_bytes(base, 'scripts/ci-tests.sh')
    driver = _git_regular_blob_bytes(source, 'scripts/ci-tests.sh')
    if any(not blob or not _driver_executes_scoped_rustls_tests(policy_ref, blob.decode())
           for blob in (base_driver, driver)):
        return ()
    pin = _git_regular_blob_bytes(policy_ref, _SCOPED_RUSTLS_PIN)
    if not pin or hashlib.sha256(pin).hexdigest() != _SCOPED_RUSTLS_PIN_SHA256:
        return ()
    inventory = _strict_json_object(pin)
    files = inventory.get('files_sha256')
    if (not isinstance(files, dict)
            or inventory.get('crate_archive_sha256') != _SCOPED_RUSTLS_CRATE_SHA256):
        return ()
    for path in ('Cargo.toml', 'Cargo.lock', 'build.rs', 'src/test_macros.rs'):
        blob = _git_regular_blob_bytes(source, f'{_SCOPED_RUSTLS}/{path}')
        if blob is None or hashlib.sha256(blob).hexdigest() != files.get(path):
            return ()
    profiles = [(True, _SCOPED_RUSTLS_UNIT_FEATURES), (False, _SCOPED_RUSTLS_RELEASE_FEATURES)]
    if _driver_executes_scoped_rustls_tests(policy_ref, driver.decode(), require_dev_checks=True):
        profiles.extend((False, features) for features in _SCOPED_RUSTLS_DEV_CHECK_FEATURES
                        if features != _SCOPED_RUSTLS_RELEASE_FEATURES)
    return profiles


def _scoped_rustls_pinned_sources(policy_ref, source, manifest_raw, provenance, unchanged, patched, *, repo=None):
    try:
        raw = _git_regular_blob_bytes(policy_ref, _SCOPED_RUSTLS_PIN, repo=repo)
        if raw is None or hashlib.sha256(raw).hexdigest() != _SCOPED_RUSTLS_PIN_SHA256:
            raise TestPolicyError('missing or drifted trusted Rustls archive inventory')
        inventory = _strict_json_object(raw)
    except TestPolicyError:
        raise
    except (OSError, subprocess.CalledProcessError, ValueError, UnicodeError) as error:
        raise TestPolicyError('invalid trusted Rustls archive inventory') from error

    files = inventory.get('files_sha256')
    if (not isinstance(files, dict)
            or inventory.get('crate_archive_sha256') != _SCOPED_RUSTLS_CRATE_SHA256
            or provenance['crate_archive_sha256'] != _SCOPED_RUSTLS_CRATE_SHA256
            or hashlib.sha256(manifest_raw).hexdigest() != files.get('Cargo.toml')):
        raise TestPolicyError('scoped Rustls archive or Cargo manifest differs from the trusted pin')
    pinned_rs = {path for path in files if path.endswith('.rs')}
    candidate_rs = {path for path in unchanged.keys() | patched.keys() if path.endswith('.rs')}
    if candidate_rs != pinned_rs:
        raise TestPolicyError('scoped Rustls Rust source inventory differs from the trusted pin')
    for rel, digest in unchanged.items():
        if digest != files.get(rel):
            raise TestPolicyError(f'scoped Rustls upstream checksum differs from the trusted pin: {rel}')
    # These inputs participate in the locked standalone build before Rust
    # compilation, so alterations cannot supply proof for the imported tree.
    for path in ('build.rs', 'Cargo.lock'):
        blob = _git_regular_blob_bytes(source, f'{_SCOPED_RUSTLS}/{path}', repo=repo)
        if blob is None or hashlib.sha256(blob).hexdigest() != files.get(path):
            raise TestPolicyError(f'scoped Rustls {path} differs from the trusted pin')


def patched_vendor_bootstrap_sources(base, source, paths, *, policy_ref=None, scoped_rustls=False,
                                     repo=None, historical_step=False):
    """Admit unchanged upstream `.rs` files for newly introduced `[patch]` vendor crates.

    Requires an explicit root `[patch.*]` or the trusted scoped vendor
    contract and a `[workspace].exclude` binding,
    regular `100644`-only vendor tree entries, matching `upstream-source-sha256.json`
    (and optional disjoint `local-patch-sha256.json`) covering every `.rs` file, and
    an executable `100755` `scripts/ci-tests.sh` wiring a real (non-`--no-run`)
    `--manifest-path` `cargo test` command. Locally patched `.rs` files and
    subsequent edits to existing vendor directories continue through full
    `changed_test_policy` analysis.
    """
    by_dir = {}
    for path in paths:
        if not isinstance(path, str) or posixpath.normpath(path) != path or not path.endswith('.rs'):
            continue
        parts = path.split('/')
        if len(parts) >= 3 and parts[0] == 'vendor' and parts[1] not in ('', '.', '..'):
            by_dir.setdefault(parts[1], []).append(path)
    if not by_dir:
        return set()
    try:
        new_dirs = {
            dir_name: dir_paths
            for dir_name, dir_paths in sorted(by_dir.items())
            if not git('ls-tree', '-z', base, '--', f'vendor/{dir_name}', repo=repo)
        }
    except (OSError, subprocess.CalledProcessError) as error:
        raise TestPolicyError('unable to inspect base Git tree during vendor bootstrap check') from error
    if not new_dirs:
        return set()
    try:
        root_raw = _git_regular_blob_bytes(source, 'Cargo.toml', repo=repo)
    except (OSError, subprocess.CalledProcessError, ValueError):
        return set()
    if root_raw is None:
        return set()
    try:
        root_toml = tomllib.loads(root_raw.decode('utf-8'))
    except (UnicodeDecodeError, ValueError) as error:
        raise TestPolicyError('unparseable root Cargo.toml during vendor bootstrap check') from error
    workspace_table = root_toml.get('workspace')
    raw_exclude = workspace_table.get('exclude') if isinstance(workspace_table, dict) else None
    if raw_exclude is not None and (
        not isinstance(raw_exclude, list)
        or any(not isinstance(item, str) or not item.strip() for item in raw_exclude)
    ):
        raise TestPolicyError('invalid root Cargo.toml [workspace].exclude during vendor bootstrap check')
    ws_exclude = {posixpath.normpath(item.rstrip('/')) for item in (raw_exclude or ())}
    patched_by_dir = {}
    patch_tables = root_toml.get('patch')
    if isinstance(patch_tables, dict):
        for reg_table in patch_tables.values():
            if not isinstance(reg_table, dict):
                continue
            for dep_key, spec in reg_table.items():
                if not isinstance(spec, dict) or not isinstance(spec.get('path'), str):
                    continue
                norm = posixpath.normpath(spec['path'].rstrip('/'))
                sp = norm.split('/')
                if len(sp) == 2 and sp[0] == 'vendor' and sp[1] not in ('', '.', '..'):
                    pkg_name = spec.get('package') if isinstance(spec.get('package'), str) else dep_key
                    if sp[1] in patched_by_dir and patched_by_dir[sp[1]] != pkg_name:
                        raise TestPolicyError(f'conflicting [patch] package bindings for vendor/{sp[1]}')
                    patched_by_dir[sp[1]] = pkg_name
    admitted = set()
    ring_paths = new_dirs.pop(posixpath.basename(_PRISTINE_RING), ())
    if ring_paths:
        policy = policy_ref or base
        variant, original = _verify_pristine_ring(source, root_toml, policy, GitSourceCache(repo=repo))
        if variant != 'stock':
            raise ScopedVendorTopologyError('Ring archive must import stock before its Linux namespace')
        _require_pristine_ring_harness(source, policy, repo=repo, historical_step=historical_step)
        admitted.update(original.intersection(ring_paths))
    scoped_dir = posixpath.basename(_SCOPED_RUSTLS)
    if scoped_dir in new_dirs:
        if scoped_dir in patched_by_dir:
            raise TestPolicyError('scoped Rustls cannot be a root Cargo patch')
        if scoped_rustls:
            _scoped_rustls_consumer(source, root_toml, policy_ref or base, repo=repo)
            patched_by_dir[scoped_dir] = 'rustls'
    h2_dir = posixpath.basename(_SCOPED_H2)
    if h2_dir in new_dirs:
        if h2_dir in patched_by_dir:
            raise ScopedVendorTopologyError('scoped h2 cannot be a root Cargo patch')
        policy = policy_ref or base
        _verify_scoped_h2(source, root_toml, policy, GitSourceCache(repo=repo), importing=True)
        _require_scoped_h2_harness(base, source, policy, repo=repo, historical_step=historical_step)
        patched_by_dir[h2_dir] = 'h2'
    bound_dirs = {d: ps for d, ps in new_dirs.items() if d in patched_by_dir}
    if not bound_dirs:
        return admitted

    try:
        driver_ls = git('ls-tree', '-z', source, '--', 'scripts/ci-tests.sh', repo=repo)
    except (OSError, subprocess.CalledProcessError) as error:
        raise TestPolicyError('unable to inspect scripts/ci-tests.sh during vendor bootstrap check') from error
    if not driver_ls.startswith(b'100755 blob '):
        raise TestPolicyError('patched vendor bootstrap requires executable 100755 scripts/ci-tests.sh')
    try:
        driver_raw = _git_regular_blob_bytes(source, 'scripts/ci-tests.sh', repo=repo)
        driver_text = (driver_raw or b'').decode('utf-8')
    except (OSError, subprocess.CalledProcessError, ValueError, UnicodeDecodeError) as error:
        raise TestPolicyError('unreadable scripts/ci-tests.sh during vendor bootstrap check') from error

    for dir_name, dir_paths in sorted(bound_dirs.items()):
        vendor_prefix = f'vendor/{dir_name}'
        if vendor_prefix not in ws_exclude:
            raise TestPolicyError(f'patched vendor crate {vendor_prefix} must be listed in root Cargo.toml [workspace].exclude')
        try:
            ls_raw = git('ls-tree', '-rz', source, '--', vendor_prefix, repo=repo)
        except (OSError, subprocess.CalledProcessError) as error:
            raise TestPolicyError(f'unable to read Git tree for {vendor_prefix}') from error
        if not ls_raw:
            raise TestPolicyError(f'missing patched vendor tree: {vendor_prefix}')
        tree_entries = set()
        for record in ls_raw.split(b'\0'):
            if not record:
                continue
            if b'\t' not in record:
                raise TestPolicyError(f'malformed Git tree entry under {vendor_prefix}')
            meta, raw_name = record.split(b'\t', 1)
            fields = meta.decode('ascii', 'replace').split()
            entry_path = raw_name.decode('utf-8', 'surrogateescape')
            if len(fields) != 3 or fields[0] != '100644' or fields[1] != 'blob' or not entry_path.startswith(vendor_prefix + '/'):
                raise TestPolicyError(f'patched vendor tree requires regular 100644 blobs only: {entry_path}')
            tree_entries.add(entry_path.removeprefix(vendor_prefix + '/'))
        try:
            manifest_raw = _git_regular_blob_bytes(source, f'{vendor_prefix}/Cargo.toml', repo=repo)
            manifest = tomllib.loads((manifest_raw or b'').decode('utf-8')) if manifest_raw is not None else None
        except (OSError, subprocess.CalledProcessError, ValueError, UnicodeDecodeError) as error:
            raise TestPolicyError(f'invalid manifest in patched vendor crate {vendor_prefix}') from error
        pkg_meta = (manifest or {}).get('package') if isinstance(manifest, dict) else None
        expected_pkg = patched_by_dir[dir_name]
        if (not isinstance(pkg_meta, dict)
                or pkg_meta.get('name') != expected_pkg
                or not isinstance(pkg_meta.get('version'), str)
                or not pkg_meta['version']):
            raise TestPolicyError(f'patched vendor manifest package identity mismatch in {vendor_prefix}/Cargo.toml')
        try:
            prov_raw = _git_regular_blob_bytes(source, f'{vendor_prefix}/upstream-source-sha256.json', repo=repo)
            if prov_raw is None:
                raise TestPolicyError(f'missing {vendor_prefix}/upstream-source-sha256.json')
            prov = _strict_json_object(prov_raw)
            local_raw = _git_regular_blob_bytes(source, f'{vendor_prefix}/local-patch-sha256.json', repo=repo)
            patched_map = _strict_json_object(local_raw) if local_raw is not None else {}
        except TestPolicyError:
            raise
        except (OSError, subprocess.CalledProcessError, ValueError, UnicodeError) as error:
            raise TestPolicyError(f'invalid SHA-256 provenance JSON in {vendor_prefix}') from error

        unchanged_map = (
            prov.get('unchanged_files_sha256')
            if 'unchanged_files_sha256' in prov
            else prov.get('unchanged_source_sha256')
        )
        if (prov.get('crate') != expected_pkg
                or prov.get('version') != pkg_meta['version']
                or not isinstance(prov.get('crate_archive_sha256'), str)
                or _HEX64_RE.fullmatch(prov['crate_archive_sha256']) is None
                or not isinstance(unchanged_map, dict)
                or not unchanged_map
                or not isinstance(patched_map, dict)
                or not set(unchanged_map).isdisjoint(patched_map)):
            raise TestPolicyError(f'incomplete or conflicting provenance metadata in {vendor_prefix}')

        combined = {**unchanged_map, **patched_map}
        for rel, expected_digest in sorted(combined.items()):
            if (not isinstance(rel, str)
                    or not rel
                    or rel.startswith('/')
                    or posixpath.normpath(rel) != rel
                    or '..' in rel.split('/')
                    or rel not in tree_entries
                    or not isinstance(expected_digest, str)
                    or _HEX64_RE.fullmatch(expected_digest) is None):
                raise TestPolicyError(f'invalid provenance entry {rel!r} in {vendor_prefix}')
            try:
                blob = _git_regular_blob_bytes(
                    source, f'{vendor_prefix}/{rel}', max_bytes=16 * 1024 * 1024, repo=repo
                )
            except (OSError, subprocess.CalledProcessError, ValueError) as error:
                raise TestPolicyError(f'unreadable provenance file {vendor_prefix}/{rel}') from error
            if blob is None or hashlib.sha256(blob).hexdigest() != expected_digest:
                raise TestPolicyError(f'SHA-256 mismatch for {vendor_prefix}/{rel}')

        rs_in_tree = {rel for rel in tree_entries if rel.endswith('.rs')}
        if not rs_in_tree.issubset(combined):
            missing_rs = sorted(rs_in_tree - set(combined))
            raise TestPolicyError(f'unaccounted Rust source(s) in {vendor_prefix}: {missing_rs}')

        if vendor_prefix == _SCOPED_RUSTLS:
            _verify_scoped_rustls_file_inventory(source, policy_ref or base, GitSourceCache(repo=repo))
            _scoped_rustls_pinned_sources(policy_ref or base, source, manifest_raw, prov,
                                         unchanged_map, patched_map, repo=repo)
            for ref in (base, source):
                _require_scoped_rustls_workspace_profiles(ref, repo=repo)
            if not _scoped_rustls_workflow_inputs_match(policy_ref or base, source, repo=repo):
                raise TestPolicyError('scoped Rustls baseline workflow inputs differ from trusted policy')
            executes_tests = _driver_executes_scoped_rustls_tests(policy_ref or base, driver_text, repo=repo)
            if not executes_tests:
                raise TestPolicyError('scoped Rustls tests are absent from the Linux Rust baseline driver')
            if historical_step:
                trusted_prep = _git_regular_blob_bytes(policy_ref or base, _SCOPED_RUSTLS_FIXTURES, repo=repo)
                prep_ok = (
                    (trusted_prep is not None
                     and _git_regular_blob_bytes(source, _SCOPED_RUSTLS_FIXTURES, repo=repo) == trusted_prep)
                    or _scoped_rustls_fixtures_are_pinned(source, repo=repo)
                )
            else:
                prep_ok = _scoped_rustls_fixtures_are_pinned(source, repo=repo)
            if not prep_ok:
                raise TestPolicyError('scoped Rustls fixture preparer differs from the trusted pin')
        else:
            executes_tests = _driver_executes_vendor_manifest_tests(driver_text, vendor_prefix)
        if executes_tests:
            dir_path_set = set(dir_paths)
            admitted.update(
                f'{vendor_prefix}/{rel}'
                for rel in unchanged_map
                if rel.endswith('.rs') and f'{vendor_prefix}/{rel}' in dir_path_set
            )
    return admitted



def changed_test_policy(base, source, paths, feature_owners, feature_packages, available_features,
                        ordinary_roots=(), source_inputs=None, narrow_features_by_path=None,
                        narrow_unavailable=None, selected_targets=None, required_source_paths=(),
                        portable_paths=None, worker_wasm_compile=False, native_root_deltas=None,
                        pixel_platform_driver=False, unit_test_targets=(), unit_test_sources=None,
                        required_group_source_targets=None, registered_ignored=None,
                        no_default_compile_packages=(), production_binary=None,
                        production_proof_paths=None, default_production_binary=None,
                        default_production_proof_paths=None, default_lib_compile_packages=(),
                        scoped_vendor_policy_ref=None, previous_source_inputs=None,
                        scoped_vendor_removed_profiles=None, historical_vendor_step=False,
                        *, required_unproven_unavailable=None, downgrade_paths=None):
    """Detect selection-affecting edits without executing candidate Rust.

    Full-feature execution preserves a required->full move. Semantic retirement
    of a removed/renamed case remains part of independent review; this is not a
    Rust parser or a claim that a replacement proves the old behavior.
    """
    rust_paths = [path for path in paths if path.endswith('.rs')]
    if not rust_paths:
        return [], False, []
    policy_paths = []
    production_cfg_paths = []
    enabled_features = {'test_tier_required', 'test_tier_full', 'wasmtime', 'viewer_live_integration'}

    def applies_to(owner, test_owner):
        return owner == test_owner or (owner[0] in ('mod', 'module') and
               (not owner[1] or test_owner[1].startswith(owner[1] + '::')))

    def builtin_attribute(values, names):
        # A qualified proc attribute may deliberately share a builtin's first
        # segment (for example doc::case). Only an unqualified name is inert.
        return (bool(values) and values[0] in names
                and (len(values) == 1 or values[1] in ('(', '=')))

    def cfg_attr_payload(values):
        if len(values) < 5 or values[:2] != ('cfg_attr', '(') or values[-1] != ')':
            return None
        nesting = 0
        for offset, value in enumerate(values[2:-1], 2):
            if value == ',' and nesting == 0:
                return values[offset + 1:-1] if offset > 2 else None
            nesting += (value == '(') - (value == ')')
        return None

    def conditional_metadata(values):
        payload = cfg_attr_payload(values)
        if not payload:
            return False
        parts, start, nesting = [], 0, 0
        for offset, value in enumerate(payload):
            if value == ',' and nesting == 0:
                parts.append(payload[start:offset])
                start = offset + 1
            nesting += (value == '(') - (value == ')')
        if start < len(payload):
            parts.append(payload[start:])
        # Qualified/procedural and nested execution attributes remain unknown.
        return (nesting == 0 and bool(parts) and all(builtin_attribute(
            part, ('allow', 'warn', 'deny', 'forbid', 'expect', 'doc')) for part in parts))

    def ordinary_attribute(values, native_linux=False):
        return (values == ('test',)
                or enabled_gate(values, native_linux, set())
                or (len(values) == 3 and values[:2] == ('path', '=')
                    and rust_literal_path(values[2]) is not None)
                or (values[:4] == ('tokio', ':', ':', 'test')
                    and (len(values) == 4 or (values[4:5] == ('(',) and values[-1] == ')')))
                or builtin_attribute(values, ('allow', 'warn', 'deny', 'forbid', 'expect', 'doc', 'should_panic')))

    bracket_index_cache = {}
    _lexical_engine = _load_sibling_ci_engine()

    def bracket_ancestors_of(tokens, closing):
        return _lexical_engine.make_bracket_ancestor_lookup(tokens, closing, bracket_index_cache)

    def attributes(source, native_linux=False, pretokenized=None):
        tokens, closing = pretokenized if pretokenized is not None else rust_source_inputs(source, return_tokens=True)
        ancestors_of = bracket_ancestors_of(tokens, closing)
        selection, ignored, test_owners = set(), set(), set()
        annotations, lexical_annotations = set(), []
        lex = _lexical_engine.index_rust_lexical_scopes(tokens, closing, ancestors_of)
        modules, module_braces, module_path = lex['modules'], lex['module_braces'], lex['module_path']
        item_owners, ordinary_context = lex['item_owners'], lex['ordinary_context']
        function_bodies = lex['function_bodies']
        function_starts, function_body_by_left = lex['function_starts'], lex['function_body_by_left']
        statement_owners, statement_context = lex['statement_owners'], lex['statement_context']
        declaration_start, direct_declaration = lex['declaration_start'], lex['direct_declaration']
        stable_functions = lex['stable_functions']
        macro_ranges, macro_openings = lex['macro_ranges'], lex['macro_openings']

        # Direct method-call statements have a smaller complete lexical owner
        # than the whole method body. Keep an unchanged cfg hook stable when a
        # sibling business statement changes length, including in generic/trait
        # impls. This grants no execution proof to new/changed gates. Initializers,
        # nested blocks/items, macro input and ambiguous signatures retain the
        # conservative owners above.
        def complete_header(start, end):
            depth = 0
            for index in range(start, end):
                value = tokens[index][1]
                if value in ('{', '}', '!', '#'):
                    return False
                if value == '<':
                    depth += 1
                elif value == '>' and tokens[index - 1][1] != '-':
                    depth -= 1
                    if depth < 0:
                        return False
            return depth == 0

        def transparent_attributes(start, end):
            # A proc-macro attribute may rewrite sibling source into new gates.
            # Only cfg and inert builtins can preserve a statement identity;
            # cfg_attr stays conservative because its payload may be a macro.
            for index in range(start, end):
                if tokens[index][1] != '#':
                    continue
                opening = index + 1 + (tokens[index + 1][1] == '!')
                if (opening not in closing or tokens[opening][1] != '['
                        or not builtin_attribute(tuple(value.removeprefix('r#') if kind == 'identifier' else value
                                                       for kind, value, _ in tokens[opening + 1:closing[opening]]),
                                                 ('cfg', 'test', 'path', 'allow', 'warn', 'deny', 'forbid',
                                                  'expect', 'doc', 'inline', 'cold'))):
                    return False
            return True

        def transparent_inner_attributes(left, right):
            cursor = left + 1
            while cursor + 2 < right and [value for _, value, _ in tokens[cursor:cursor + 3]] == ['#', '!', '[']:
                cursor = closing[cursor + 2] + 1
            return transparent_attributes(left + 1, cursor)

        file_transparent_inner = transparent_inner_attributes(-1, len(tokens))
        method_impls, method_impl_occurrences = {}, {}
        for start, owner in item_owners.items():
            if owner[0] != 'impl':
                continue
            declaration = declaration_start(start)
            if (not direct_declaration(declaration)
                    or not transparent_attributes(declaration, start)
                    or not file_transparent_inner
                    or any(left not in module_braces for left in ancestors_of(start))):
                continue
            end = start + 1
            while end < len(tokens) and tokens[end][1] not in ('{', ';'):
                end = closing[end] + 1 if end in closing else end + 1
            if end not in closing or not complete_header(start, end):
                continue
            modules_here = tuple(item_owners[left - 2] for left, right, _ in modules
                                 if left < start < right)
            if any(not transparent_attributes(declaration_start(left - 2), left - 2)
                   or not transparent_inner_attributes(left, right)
                   for left, right, _ in modules if left < start < right):
                continue
            context = modules_here, tuple(value for _, value, _ in tokens[declaration:end])
            occurrence = method_impl_occurrences.get(context, 0)
            method_impl_occurrences[context] = occurrence + 1
            method_impls[end] = context, occurrence

        def path_call_end(start, right):
            cursor = start
            if [value for _, value, _ in tokens[cursor:cursor + 2]] == [':', ':']:
                cursor += 2
            while True:
                if cursor >= right or tokens[cursor][0] != 'identifier':
                    return None
                cursor += 1
                if [value for _, value, _ in tokens[cursor:cursor + 2]] != [':', ':']:
                    break
                cursor += 2
            if cursor not in closing or tokens[cursor][1] != '(':
                return None
            end = closing[cursor]
            if any(value in ('{', '}', '!', '#', 'fn', 'const')
                   for _, value, _ in tokens[cursor + 1:end]):
                return None
            end += 1
            if end < right and tokens[end][1] == '?':
                end += 1
            return end if end < right and tokens[end][1] == ';' else None

        method_occurrences = {}
        for left, right, _ in function_bodies:
            start = function_starts[left]
            declaration = declaration_start(start)
            parents = [opening for opening in ancestors_of(start)
                       if right < closing[opening] and opening not in module_braces]
            if (len(parents) != 1 or parents[0] not in method_impls
                    or tokens[start + 1][0] != 'identifier'
                    or not direct_declaration(declaration)
                    or not transparent_attributes(declaration, start)
                    or not transparent_inner_attributes(parents[0], closing[parents[0]])
                    or not transparent_inner_attributes(left, right)
                    or not complete_header(start, left)):
                continue
            context = method_impls[parents[0]], tuple(value for _, value, _ in tokens[declaration:left])
            occurrence = method_occurrences.get(context, 0)
            method_occurrences[context] = occurrence + 1
            calls, cursor = {}, left + 1
            while cursor < right:
                statement = cursor
                while (cursor + 1 in closing and tokens[cursor][1] == '#'
                       and tokens[cursor + 1][1] == '['):
                    cursor = closing[cursor + 1] + 1
                end = path_call_end(cursor, right)
                if end is not None and transparent_attributes(statement, cursor):
                    # Count bare calls too: moving a cfg between two identical
                    # calls must not cancel in the attribute set comparison.
                    call = tuple(value for _, value, _ in tokens[cursor:end + 1])
                    call_occurrence = calls.get(call, 0)
                    calls[call] = call_occurrence + 1
                    identity = hashlib.sha256(json.dumps(
                        (context, occurrence, [value for _, value, _ in tokens[statement:end + 1]]),
                        ensure_ascii=True, separators=(',', ':')).encode()).hexdigest()
                    statement_owners[cursor] = 'method_call', identity, call_occurrence
                    cursor = end + 1
                    continue
                # Only start a new candidate at a direct statement boundary.
                # Skip complete token trees so nested owners never acquire a
                # method-level identity.
                while cursor < right:
                    value = tokens[cursor][1]
                    cursor = closing[cursor] + 1 if cursor in closing else cursor + 1
                    if value in (';', '{'):
                        break

        type_bodies, type_occurrences = {}, {}
        for item_start, owner in item_owners.items():
            if owner[0] not in ('struct', 'enum'):
                continue
            cursor = item_start + 2
            while cursor < len(tokens) and tokens[cursor][1] not in ('{', ';'):
                if cursor in closing and tokens[cursor][1] in ('(', '['):
                    cursor = closing[cursor] + 1
                else:
                    cursor += 1
            if cursor not in closing or tokens[cursor][1] != '{':
                continue
            left, right = cursor, closing[cursor]
            if any(right < closing[opening] and tokens[opening][1] == '{' and opening not in module_braces
                   for opening in ancestors_of(item_start)):
                continue
            decl = declaration_start(item_start)
            modules_here = tuple(item_owners[opening - 2] for opening, stop, _ in modules
                                 if opening < decl < stop)
            context = (modules_here, owner[0], tuple(value for _, value, _ in tokens[decl:left]))
            occ = type_occurrences.get(context, 0)
            type_occurrences[context] = occ + 1
            identity = hashlib.sha256(json.dumps(
                (context, occ, [value for _, value, _ in tokens[left:right + 1]]),
                ensure_ascii=True, separators=(',', ':')).encode()).hexdigest()
            type_bodies[left] = (decl, right, identity)

        def enclosing_function_owner(index, fallback):
            ancestors = ancestors_of(index)
            if any(b in macro_openings for b in ancestors):
                return fallback
            innermost = next((b for b in ancestors if b in function_body_by_left or b in type_bodies), None)
            if innermost is None:
                return fallback
            if innermost in type_bodies:
                start, right, identity = type_bodies[innermost]
                if any(innermost < b and closing[b] < right and tokens[b][1] == '{' for b in ancestors):
                    return fallback
                return 'type_body', identity, index - start
            scope = stable_functions.get(innermost)
            if scope is None:
                return fallback
            start, _, identity = scope
            return 'body', identity, index - start

        for index, (_, token, _) in enumerate(tokens):
            inner = index + 1 < len(tokens) and tokens[index + 1][1] == '!'
            opening = index + 2 if inner else index + 1
            if token != '#' or opening not in closing or tokens[opening][1] != '[':
                continue
            end = closing[opening]
            values = tuple(value.removeprefix('r#') if kind == 'identifier' else value
                           for kind, value, _ in tokens[opening + 1:end])
            if not values:
                continue
            cursor = end + 1
            while cursor < len(tokens) and cursor not in item_owners and tokens[cursor][1] not in ('{', '}', ';'):
                if tokens[cursor][1] == '#' and cursor + 1 in closing:
                    cursor = closing[cursor + 1] + 1
                    continue
                cursor += 1
            owner = (('module', '::'.join(module_path(index)), 0) if inner else
                     item_owners.get(cursor, ('unresolved', '::'.join(module_path(index)), cursor)))
            if owner[0] == 'unresolved':
                target = end + 1
                while target < len(tokens) and tokens[target][1] == '#' and target + 1 in closing:
                    target = closing[target + 1] + 1
                owner = statement_owners.get(target, enclosing_function_owner(index, owner))
            annotations.add((values, owner))
            lexical_annotations.append((values, owner, index, cursor, inner))
            if values[0] not in ('cfg', 'cfg_attr', 'ignore') and 'test' not in values:
                continue
            if values[0] == 'cfg_attr':
                # Lint/derive attributes do not select test execution. A nested
                # cfg/cfg_attr/test/ignore payload does and needs proof below.
                payload = cfg_attr_payload(values)
                if payload is not None and not set(payload) & {'cfg', 'cfg_attr', 'test', 'ignore'}:
                    continue
            selection.add((values, owner))
            if values[0] not in ('cfg', 'cfg_attr') and 'test' in values:
                test_owners.add(owner)
            if values[0] == 'ignore':
                ignored.add(owner)
        attrs_by_target = {}
        module_attrs = []
        for attribute, target in annotations:
            attrs_by_target.setdefault(target, []).append(attribute)
            if target[0] in ('mod', 'module'):
                module_attrs.append((attribute, target))
        ordinary_items = {
            owner for owner in ordinary_context
            if all(ordinary_attribute(attribute, native_linux)
                   for attribute in attrs_by_target.get(owner, ()))
            and all(ordinary_attribute(attribute, native_linux)
                    for attribute, target in module_attrs
                    if target != owner and (not target[1] or owner[1].startswith(target[1] + '::')))
        }

        def test_region_fingerprint():
            # A filtered harness cannot witness arbitrary edits to tests in a
            # production file. Compare complete test/helper regions, retaining
            # their lexical parents. Ordinary sibling function bodies are not
            # part of this fingerprint; an unchanged crash hook therefore does
            # not pull its entire production method into the test region.
            marked = {owner for values, owner in selection
                      if 'test' in values or any('test_tier_' in value for value in values)}
            positions = {index for index, owner in item_owners.items() if owner in marked}
            # Include inline module helpers/fixtures, not just #[test] bodies.
            marked.update(item_owners[left - 2] for left, right, _ in modules
                          if any(left < position < right for position in positions))
            regions = set()
            # Any macro can export another test-generating macro, even from an
            # ordinary function body. Preserve every complete invocation and
            # its function/impl/module headers and binding declarations. This
            # token projection keeps ordering and duplicate calls, never token
            # offsets or a whitelist of supposedly harmless macro names.
            macro_definitions = {index for index, (_, value, _) in enumerate(tokens[:-1])
                                 if value.removeprefix('r#') == 'macro_rules' and tokens[index + 1][1] == '!'}
            macro_def_list = sorted(macro_definitions)
            item_owner_list = sorted(item_owners)
            macro_inputs = []
            for opening, stop in sorted(macro_ranges):
                if (opening > 1 and tokens[opening - 1][1] == '!'
                        and tokens[opening - 2][0] == 'identifier'
                        and tokens[opening - 2][1] not in ('if', 'while', 'match', 'return', 'break', 'yield')):
                    start = opening - 2
                elif opening > 2 and opening - 3 in macro_definitions:
                    start = opening - 3
                else:
                    continue  # Inner attributes and boolean negation are not calls.
                while start >= 2 and [value for _, value, _ in tokens[start - 2:start]] == [':', ':']:
                    start -= 2
                    if start and tokens[start - 1][0] == 'identifier':
                        start -= 1
                    else:
                        break
                if start and tokens[start - 1][1] == '$':
                    start -= 1  # Preserve $crate in a containing macro's input.
                macro_inputs.append((start, stop))
            macro_inputs.sort()
            macro_input_starts = [s for s, _ in macro_inputs]
            opaque_items = (bool(macro_definitions)
                            or bool(macro_inputs)
                            or any(values[0] != 'cfg' and not ordinary_attribute(values, native_linux)
                                   and not any(b in function_body_by_left for b in ancestors_of(index))
                                   for values, _, index, _, _ in lexical_annotations))
            if opaque_items:
                ordinary_tokens = set()
                for left, right, _ in function_bodies:
                    start = function_starts[left]
                    declaration = declaration_start(start)
                    parents = [opening for opening in ancestors_of(start)
                               if right < closing[opening] and opening not in module_braces]
                    call_idx = bisect_right(macro_input_starts, left)
                    calls = []
                    while call_idx < len(macro_inputs) and macro_inputs[call_idx][0] < right:
                        if macro_inputs[call_idx][1] < right:
                            calls.append(macro_inputs[call_idx])
                        call_idx += 1
                    md_idx = bisect_right(macro_def_list, left)
                    has_macro_def = md_idx < len(macro_def_list) and macro_def_list[md_idx] < right
                    io_idx = bisect_right(item_owner_list, left)
                    has_local_item = io_idx < len(item_owner_list) and item_owner_list[io_idx] < right
                    if (len(parents) > 1 or parents and parents[0] not in method_impls
                            or not direct_declaration(declaration) or not complete_header(start, left)
                            or not transparent_attributes(declaration, start)
                            or not file_transparent_inner
                            or any(b in macro_openings for b in ancestors_of(start))
                            or has_macro_def
                            # Local aliases/items can change an unchanged
                            # invocation's binding or expansion context.
                            or calls and (has_local_item
                                          or any(value == 'extern' for _, value, _ in tokens[left + 1:right]))
                            or any(not transparent_attributes(declaration_start(opening - 2), opening - 2)
                                   or not transparent_inner_attributes(opening, stop)
                                   for opening, stop, _ in modules if opening < start < stop)):
                        continue
                    if calls:
                        body = set(range(left + 1, right))
                        for opening, stop in calls:
                            body.difference_update(range(opening, stop + 1))
                        ordinary_tokens.update(body)
                    else:
                        ordinary_tokens.update(range(declaration, right + 1))
                regions.add(('opaque_items', tuple(value for index, (_, value, _) in enumerate(tokens)
                                                   if index not in ordinary_tokens)))
            for owner in marked:
                if owner[0] in ('method_call', 'statement', 'body'):
                    regions.add((owner, tuple(sorted(values for values, target in selection if target == owner))))
                    continue
                if owner[0] == 'module':
                    regions.add((owner, tuple(value for _, value, _ in tokens)))
                    continue
                candidates = [index for index, target in item_owners.items() if target == owner]
                if not candidates and owner[0] == 'unresolved':
                    indices = [index for _, target, index, _, _ in lexical_annotations if target == owner]
                    bodies = set()
                    for index in indices:
                        ancestors = ancestors_of(index)
                        innermost = next((b for b in ancestors if b in function_body_by_left), None)
                        if innermost is None or any(b in macro_openings for b in ancestors):
                            return None
                        bodies.add(function_body_by_left[innermost])
                    if len(bodies) != 1:
                        return None
                    # Unknown nested statement/field ownership can only prove
                    # an unchanged complete function, never a sibling body edit.
                    left, _, owner = bodies.pop()
                    candidates = [function_starts[left]]
                if len(candidates) != 1:
                    return None
                start = candidates[0]
                declaration = declaration_start(start)
                if not transparent_attributes(declaration, start):
                    return None
                parents = [left for left in ancestors_of(start)
                           if tokens[left][1] == '{' and left not in module_braces]
                if len(parents) > 1 or parents and parents[0] not in method_impls:
                    return None
                if owner[0] == 'fn':
                    bodies = [(left, right) for left, right, target in function_bodies
                              if target == owner and function_starts[left] == start]
                    if len(bodies) != 1 or not complete_header(start, bodies[0][0]):
                        return None
                    end = bodies[0][1]
                elif owner[0] == 'mod' and tokens[start + 2][1] in ('{', ';'):
                    end = closing.get(start + 2, start + 2)
                else:
                    return None  # Fields, macro owners and other opaque regions.
                context = tuple(item_owners[left - 2] for left, right, _ in modules if left < start < right)
                context = context, method_impls.get(parents[0]) if parents else None
                regions.add(((owner, context), tuple(value for _, value, _ in tokens[declaration:end + 1])))
            return frozenset(regions)

        test_regions = (test_region_fingerprint()
                        if any('case_prefixes' in target for target in selected_targets or ()) else None)
        return (selection, ignored, test_owners, set(item_owners.values()),
                test_owners & ordinary_items, ordinary_items, annotations,
                tokens, closing, item_owners, modules, ordinary_context, lexical_annotations, statement_context,
                test_regions)

    def lexical_attributes(info, position):
        # Keep stable named/occurrence owners for edit comparison. Compilation
        # additionally needs the actual module instance, not a same-name prefix.
        tokens, closing, modules = info[7], info[8], info[10]
        ancestors_of = bracket_ancestors_of(tokens, closing)
        scoped = []
        for attribute, owner, index, target, inner in info[12]:
            if inner:
                brace = next((left for left in ancestors_of(index) if tokens[left][1] == '{'), None)
                left, right = (brace, closing[brace]) if brace is not None else (-1, len(tokens))
                applies = left < position < right
            else:
                applies = target == position or any(
                    left == target + 2 and left < position < right
                    for left, right, _ in modules)
            if applies:
                scoped.append((attribute, owner))
        return scoped

    def test_related(item, test_owners, path):
        attribute, owner = item
        if attribute[0] not in ('cfg', 'cfg_attr'):
            return True
        if any('test_tier_' in token for token in attribute):
            return True
        if owner in test_owners:
            return True
        if owner[0] in ('mod', 'module') and any(
                not owner[1] or test_owner[1].startswith(owner[1] + '::') for test_owner in test_owners):
            return True
        short_name = owner[1].rsplit('::', 1)[-1]
        return (('test' in attribute and owner[0] != 'fn')
                or '/tests/' in path or path.endswith(('_tests.rs', '/tests.rs'))
                or (owner[0] == 'mod'
                    and (short_name == 'tests' or short_name.startswith('test_') or short_name.endswith('_tests'))))

    def gate_value(attribute, native_linux, enabled=None, wasm_compile=False, test_build=True,
                   closed_features=None):
        if conditional_metadata(attribute):
            return True  # A conditional lint/doc attribute never selects execution.
        # Accept only a known expression that is actually true in the expanded
        # driver feature and native target combination. Mentioning an allowed
        # feature is insufficient: all(feature="test_tier_full", any()) is false.
        if len(attribute) < 4 or attribute[0:2] != ('cfg', '(') or attribute[-1] != ')':
            return None
        values = attribute[2:-1]
        actual_features = enabled_features if enabled is None else enabled

        def expression(cursor):
            if cursor >= len(values):
                raise ValueError('missing cfg predicate')
            value = values[cursor]
            if value == 'test':
                return test_build and not wasm_compile, cursor + 1
            if wasm_compile and value in ('unix', 'windows'):
                return False, cursor + 1
            if native_linux and value in ('unix', 'windows'):
                return value == 'unix', cursor + 1
            if value == 'feature' and values[cursor + 1:cursor + 2] == ('=',):
                if cursor + 2 >= len(values):
                    raise ValueError('missing cfg feature')
                name = values[cursor + 2].strip('"')
                if closed_features is not None and name in closed_features:
                    return name in actual_features, cursor + 3
                if wasm_compile and name in available_features.get('oasis7_custody_worker', ()):
                    return name in actual_features, cursor + 3
                return (True if name in actual_features else None), cursor + 3
            native_values = {'target_os': 'linux', 'target_family': 'unix',
                             'target_arch': 'x86_64', 'target_pointer_width': '64',
                             'target_endian': 'little', 'target_env': 'gnu'}
            if wasm_compile:
                native_values = {'target_os': 'unknown', 'target_family': 'wasm',
                                 'target_arch': 'wasm32', 'target_pointer_width': '32',
                                 'target_endian': 'little', 'target_env': ''}
            if (native_linux or wasm_compile) and value in native_values and values[cursor + 1:cursor + 2] == ('=',):
                if cursor + 2 >= len(values):
                    raise ValueError('missing target cfg value')
                return values[cursor + 2].strip('"') == native_values[value], cursor + 3
            if value not in ('all', 'any', 'not') or values[cursor + 1:cursor + 2] != ('(',):
                raise ValueError('unsupported cfg predicate')
            cursor += 2
            predicates = []
            while cursor < len(values) and values[cursor] != ')':
                result, cursor = expression(cursor)
                predicates.append(result)
                if cursor < len(values) and values[cursor] == ',':
                    cursor += 1
                elif cursor >= len(values) or values[cursor] != ')':
                    raise ValueError('invalid cfg expression')
            if cursor >= len(values):
                raise ValueError('unclosed cfg expression')
            if value == 'not':
                if len(predicates) != 1:
                    raise ValueError('invalid negated cfg expression')
                return (None if predicates[0] is None else not predicates[0]), cursor + 1
            if value == 'all':
                result = False if False in predicates else (None if None in predicates else True)
            else:
                result = True if True in predicates else (None if None in predicates else False)
            return result, cursor + 1

        try:
            enabled, end = expression(0)
            return enabled if end == len(values) else None
        except ValueError:
            return None

    def enabled_gate(attribute, native_linux, enabled=None):
        return gate_value(attribute, native_linux, enabled) is True

    has_source_graph = source_inputs is not None
    source_inputs = source_inputs or {}
    ref_sources = source_inputs.get('ref_sources')

    def source_at(ref, path):
        if ref_sources is not None and ref in ref_sources and path in ref_sources[ref]:
            return ref_sources[ref][path]
        try:
            return git('show', f'{ref}:{path}').decode('utf-8', 'replace')
        except subprocess.CalledProcessError:
            return ''  # Both rename endpoints and additions/deletions are present.
    sources = source_inputs.get('sources', {})
    directories = source_inputs.get('directories', {})
    scoped_vendors = {
        'rustls': (_SCOPED_RUSTLS, 'Rustls', _scoped_rustls_patch_profiles),
        'h2': (_SCOPED_H2, 'h2', _scoped_h2_patch_profiles),
    }
    scoped_vendor_profiles = {} if scoped_vendor_removed_profiles is None else scoped_vendor_removed_profiles
    if scoped_vendor_removed_profiles is None and scoped_vendor_policy_ref:
        for package, (directory, _, proof) in scoped_vendors.items():
            if (f'{directory}/src/lib.rs' in sources
                    and directories.get(package) == directory
                    and any(path.startswith(directory + '/src/') for path in rust_paths)):
                profiles = proof(base, scoped_vendor_policy_ref, source,
                                 historical_step=historical_vendor_step)
                if profiles:
                    scoped_vendor_profiles[package] = profiles
    production_roots = production_target_roots(sources, directories, source_inputs.get('manifests', {}))
    host_roots = build_script_roots(sources, directories, source_inputs.get('manifests', {}))
    integration_targets = {package: integration_test_targets(sources, directories[package], manifest)
                           for package, manifest in source_inputs.get('manifests', {}).items()}
    parsed_sources, parent_cache, context_cache, reference_cache = {}, {}, {}, {}
    ordinary_structure_cache, inherited_cache, inline_reference_cache = {}, {}, {}
    qualified_reference_cache = {}
    unit_cargo_roots = {}

    def selected_attribute(attribute, native, features):
        # A selection predicate must be true under this one actual tuple. The
        # ordinary attribute helper is only a classifier for other attributes.
        return (enabled_gate(attribute, native, features) if attribute[0] in ('cfg', 'cfg_attr')
                else ordinary_attribute(attribute, native))

    source_owners_cache, candidate_cache = {}, {}
    uncertain_module_set = set(source_inputs.get('uncertain_modules', ()))

    def source_owners(path):
        owners = source_owners_cache.get(path)
        if owners is None:
            owners = frozenset(name for name, directory in directories.items()
                               if path.startswith(directory + '/') or not directory)
            source_owners_cache[path] = owners
        return owners

    def scoped_vendor_owner(path):
        for package in scoped_vendor_profiles:
            directory, _, _ = scoped_vendors[package]
            if path.startswith(directory + '/src/') and source_owners(path) == {package}:
                return package
        return None

    def scoped_vendor_builtin(path, attribute):
        package = scoped_vendor_owner(path)
        if package is None:
            return False
        if attribute == ('macro_use',):
            return True  # Rust's module macro import does not alter its path.
        if package != 'rustls':
            return False
        if attribute == ('no_std',):
            return path == f'{_SCOPED_RUSTLS}/src/lib.rs'
        # These Rustls crate features change accepted syntax, not module or
        # harness selection. Keep this vocabulary closed to the pinned root.
        return attribute in {
            ('cfg_attr', '(', predicate, ',', 'feature', '(', feature, ')', ')')
            for predicate, feature in (
                ('rustls_docsrs', 'doc_cfg'), ('coverage_nightly', 'coverage_attribute'),
                ('read_buf', 'read_buf'), ('read_buf', 'core_io'),
                ('read_buf', 'core_io_borrowed_buf'), ('bench', 'test'))}

    tokenized_sources = {}

    def parsed(path, native):
        key = path, native
        if key not in parsed_sources:
            text = sources[path].decode('utf-8', 'replace')
            tok = tokenized_sources.get(path)
            if tok is None:
                tok = rust_source_inputs(text, return_tokens=True)
                tokenized_sources[path] = tok
            parsed_sources[key] = attributes(text, native, tok)
        return parsed_sources[key]

    comment_or_ws_bytes = rb'(?:\s|/\*[\s\S]*?\*/|//[^\n]*\n)'
    non_plain_path_or_include_re = re.compile(
        rb'#' + comment_or_ws_bytes + rb'*\[\s*(?:r#)?cfg_attr\b[\s\S]*?\bpath\b'
        rb'|#' + comment_or_ws_bytes + rb'*\[\s*(?:r#)?path\b(?!\s*=\s*"[^"\\\r\n]+"\s*\])'
        rb'|#' + comment_or_ws_bytes + rb'*\[\s*(?:r#)?path\b[\s\S]*?\bmod' + comment_or_ws_bytes + rb'+[A-Za-z0-9_#]+' + comment_or_ws_bytes + rb'*\{'
        rb'|(?<![A-Za-z0-9_])include' + comment_or_ws_bytes + rb'*!'
    )

    non_plain_reference_cache = {}

    def has_non_plain_reference(path, contents):
        # This predicate is independent of the child path. Reuse its result
        # across parent searches without changing the conservative regex proof.
        if path not in non_plain_reference_cache:
            non_plain_reference_cache[path] = bool(non_plain_path_or_include_re.search(contents))
        return non_plain_reference_cache[path]

    def candidate_parents(path):
        cached = candidate_cache.get(path)
        if cached is not None:
            return cached
        owners = source_owners(path)
        stem = (posixpath.basename(posixpath.dirname(path)) if path.endswith('/mod.rs')
                else posixpath.basename(path).removesuffix('.rs'))
        stem_bytes = stem.encode()
        mod_decl = re.compile(
            rb'(?<![A-Za-z0-9_])mod' + comment_or_ws_bytes + rb'+(?:r#)?'
            + re.escape(stem_bytes)
            + rb'(?![A-Za-z0-9_])'
        )
        base_bytes = posixpath.basename(path).encode()
        cached = [candidate for candidate, contents in sources.items()
                  if candidate in uncertain_module_set
                  or ((source_owners(candidate) == owners or base_bytes in contents or b'#' in contents or b'include' in contents)
                      and (base_bytes in contents
                           or (stem_bytes in contents and mod_decl.search(contents))
                           or ((b'#' in contents or b'include' in contents)
                               and has_non_plain_reference(candidate, contents))))]
        candidate_cache[path] = cached
        return cached

    def parents(path, native, selected_features=None, selected_root=None):
        """Find every literal mod/include reference without expanding macros.

        Only same-package, unambiguous static references can prove ordinary
        execution. The file's own inner attributes are checked by its caller.
        """
        key = path, native, selected_features, selected_root
        if key in parent_cache:
            return parent_cache[key]
        owners = source_owners(path)
        candidates = candidate_parents(path)
        references, provenance, inline_flags, qualified = [], [], [], []
        for parent in candidates:
            info = parsed(parent, native)
            annotations, tokens, closing, items, modules, context = info[6:12]
            directory = posixpath.dirname(parent)
            # A file can be a standalone Cargo root and also an imported mod.
            # Only the root of this selected route gets crate-root semantics;
            # another target's root must retain its ordinary module directory.
            root_context = (parent == selected_root if selected_root is not None else
                            parent in ordinary_roots or parent in production_roots or parent in host_roots
                            or parent in unit_cargo_roots
                            or posixpath.basename(parent) in ('lib.rs', 'main.rs'))
            module_directory = (directory if root_context or posixpath.basename(parent) in ('lib.rs', 'main.rs', 'mod.rs')
                                or parent in source_inputs.get('includes', ())
                                else parent.removesuffix('.rs'))
            for index, owner in items.items():
                kind = tokens[index][1]
                if not (kind == 'mod' and index + 2 < len(tokens) and tokens[index + 2][1] == ';') and kind != 'include':
                    continue
                inline = tuple(name for start, end, name in modules if start < index < end)
                scoped = lexical_attributes(info, index)
                attributes_here = [attribute for attribute, _ in scoped]
                known = owner in context and (selected_features is not None or source_owners(parent) == owners)
                opaque = any(
                    attribute[0] not in ('cfg', 'cfg_attr', 'path') and not ordinary_attribute(attribute, native)
                    and not scoped_vendor_builtin(parent, attribute)
                    for attribute in attributes_here)
                targets, resolved = [], True
                if kind == 'mod' and tokens[index + 2][1] == ';':
                    name = tokens[index + 1][1].removeprefix('r#')
                    inherited_path = any(attribute[0] in ('path', 'cfg_attr') and 'path' in attribute
                                         for attribute, target in scoped
                                         if target != owner)
                    path_attrs = [attribute for attribute, target in annotations
                                  if target == owner and attribute[0] == 'path']
                    conditional_paths = [attribute for attribute, target in annotations
                                         if target == owner and attribute[0] == 'cfg_attr' and 'path' in attribute]
                    if conditional_paths:
                        # Neither an alternate path nor its inherited cfg may
                        # be inferred from whichever filename happens to exist.
                        targets.append(path)
                        resolved = False
                        known = False
                        opaque = True
                    if path_attrs:
                        literal_target = (rust_literal_path(path_attrs[0][2])
                                          if len(path_attrs) == 1 and len(path_attrs[0]) == 3 else None)
                        if literal_target is not None and not inline and not inherited_path:
                            targets.append(posixpath.normpath(posixpath.join(directory, literal_target)))
                        elif literal_target is not None and not inherited_path:
                            inline_base_dirs = {module_directory, directory}
                            if (posixpath.basename(parent) != 'mod.rs'
                                    and parent not in source_inputs.get('includes', ())
                                    and (not root_context
                                         or (selected_root is None and bool(candidate_parents(parent))))):
                                inline_base_dirs.add(parent.removesuffix('.rs'))
                            inline_candidates = {
                                posixpath.normpath(posixpath.join(base_dir, *inline, literal_target))
                                for base_dir in inline_base_dirs
                            }
                            targets.extend(sorted(inline_candidates))
                            resolved &= len(inline_candidates) == 1
                            known &= len(inline_candidates) == 1
                        else:
                            # A possible nonliteral parent cannot disappear
                            # just because another parent is easy to resolve.
                            targets.append(path)
                            resolved = False
                            known = False
                            # Escaped literal/inline placement remains expanded-only;
                            # the complete inherited gate chain is still checked.
                            opaque |= not (len(path_attrs) == 1 and len(path_attrs[0]) == 3
                                           and path_attrs[0][2].startswith(('"', 'r')))
                    else:
                        prefix = posixpath.join(module_directory, *inline, name)
                        targets.extend(target for target in (prefix + '.rs', prefix + '/mod.rs') if target in sources)
                        resolved &= len(targets) == 1
                        known &= len(targets) == 1
                        # `mod r#mod;` can load an ordinary file named mod.rs;
                        # it is not the directory-style name/mod.rs branch.
                        if selected_root is not None and name == 'mod' and path == prefix + '.rs':
                            known = False
                        opaque |= len(targets) != 1 and not inherited_path
                    if inherited_path:
                        targets.append(path)
                        resolved = False
                        known = False
                elif kind == 'include':
                    if selected_features is None:
                        known &= not inline
                    end = closing.get(index + 2)
                    values = [value for _, value, _ in tokens[index + 3:end]] if end is not None else []
                    if values and values[-1] == ',':
                        values.pop()
                    if len(values) == 1 and rust_literal_path(values[0]) is not None:
                        value = rust_literal_path(values[0])
                        targets.append(posixpath.normpath(posixpath.join(directory, value)))
                        if selected_features is None:
                            known &= '/' not in value and '\\' not in value
                    else:
                        targets.append(path)
                        resolved = False
                        known = False
                        opaque = True
                if path in targets and not (parent == path and not known and not opaque):
                    references.append((parent, kind, known and all(
                        (selected_attribute(attribute, native, selected_features) if selected_features is not None
                         else ordinary_attribute(attribute, native))
                        for attribute in attributes_here), attributes_here))
                    inline_flags.append(bool(inline))
                    qualified.append(owner[1] if kind == 'mod' else None)
                    provenance.append((parent, known, opaque, resolved, tuple(
                        attribute for attribute in attributes_here if attribute[0] in ('cfg', 'cfg_attr'))))
        reference_cache[key] = provenance
        inline_reference_cache[key] = tuple(inline_flags)
        qualified_reference_cache[key] = tuple(qualified)
        parent_cache[key] = references
        return references

    def ordinary_source_structure(path, native, visiting=frozenset()):
        key = path, native
        if key in ordinary_structure_cache:
            return ordinary_structure_cache[key]
        if path in visiting:
            return False
        if source_inputs.get('uncertain_modules'):
            return False
        if path not in sources:
            return path in ordinary_roots
        if source_owners(path) & set(source_inputs.get('unresolved_includes', ())):
            return False
        references = parents(path, native)
        # Mixing include! with an external mod changes the implicit directory
        # for nested modules; no one convenient context can authorise the other.
        mixed = len({kind for _, kind, _, _ in references}) > 1
        enabled = bool(path in ordinary_roots or references) and not mixed
        enabled &= all(known and resolved and not opaque
                       and ordinary_source_structure(parent, native, visiting | {path})
                       for parent, known, opaque, resolved, _ in reference_cache[(path, native, None, None)])
        ordinary_structure_cache[key] = enabled
        return enabled

    def inherited_paths(path, native, visiting=frozenset(), roots=None, *, selected_features=None, selected_root=None):
        # AND within a concrete Cargo-root path, never across alternative mounts.
        # Opaque references/cycles cannot be hidden by a second convenient path.
        if path in visiting:
            return [((), False, True, frozenset())]
        cache_key = None
        if not visiting:
            cache_key = (
                path,
                native,
                None if roots is None else frozenset(roots),
                None if selected_features is None else frozenset(selected_features),
                selected_root,
            )
            if cache_key in inherited_cache:
                return inherited_cache[cache_key]
        result = []
        if path in (ordinary_roots if roots is None else roots):
            result.append(((), True, False, frozenset(source_owners(path))))
        if path not in sources:
            if cache_key is not None:
                inherited_cache[cache_key] = result
            return result
        parents(path, native, selected_features, selected_root)
        for parent, known, opaque, resolved, gates in reference_cache[(path, native, selected_features, selected_root)]:
            if parent in visiting and not resolved:
                continue
            for previous, proven, uncertain, packages in inherited_paths(
                    parent, native, visiting | {path}, roots,
                    selected_features=selected_features, selected_root=selected_root):
                result.append((previous + gates, proven and known, uncertain or opaque, packages))
        if cache_key is not None:
            inherited_cache[cache_key] = result
        return result

    compilation_roots = all_cargo_target_roots(sources, directories, source_inputs.get('manifests', {}))
    compilation_owner_cache = {}

    def compilation_packages(path, native, visiting=frozenset()):
        # Feature attributes on the shared source also apply to foreign Cargo
        # mounts outside the selected driver. Retain these possible compilers,
        # but never directory/text readers or a fabricated execution root.
        if not has_source_graph:
            # The lexical-policy API accepts explicit owner evidence without
            # a Cargo graph. select() always supplies the graph, where inferred
            # data readers must be kept separate from compilation owners.
            return frozenset(feature_owners.get(path, ()))
        if path in visiting:
            raise TestPolicyError('unproved feature compilation owner (cyclic module path): ' + path)
        key = path, native
        if key not in compilation_owner_cache:
            packages = {entry[0] for entry in compilation_roots.get(path, ())}
            parents(path, native)
            for parent, _, opaque, resolved, _ in reference_cache[(path, native, None, None)]:
                if opaque or not resolved:
                    raise TestPolicyError('unproved feature compilation owner: ' + path)
                packages.update(compilation_packages(parent, native, visiting | {path}))
            compilation_owner_cache[key] = frozenset(packages)
        return compilation_owner_cache[key]

    def scoped_vendor_gate_proves(path, attribute, owner, *, test_only=False):
        info = parsed(path, True)
        positions = [(index, index if inner else target)
                     for gate, recipient, index, target, inner in info[12]
                     if gate == attribute and recipient == owner]
        return scoped_vendor_positions_prove(path, positions, attribute, owner, test_only=test_only)

    def scoped_vendor_macro_definitions(source_text, info):
        tokens, closing = info[7:9]
        definitions = []
        attributes_ending = {end: start - 1 for start, end in closing.items()
                             if start > 0 and tokens[start][1] == '[' and tokens[start - 1][1] == '#'}
        for index, (kind, value, _) in enumerate(tokens):
            if kind != 'identifier':
                continue
            keyword = value.removeprefix('r#')
            if keyword == 'macro_rules' and index + 3 in closing and tokens[index + 1][1] == '!':
                name, body = index + 2, index + 3
            elif keyword == 'macro' and index + 2 < len(tokens):
                name, body = index + 1, index + 2
                if tokens[body][1] == '(' and body in closing:
                    body = closing[body] + 1
            else:
                continue
            if tokens[name][0] == 'identifier' and body in closing:
                start = index
                while start - 1 in attributes_ending:
                    start = attributes_ending[start - 1]
                _, last, end = tokens[closing[body]]
                definitions.append(source_text[tokens[start][2]:end + len(last)])
        return definitions

    scoped_vendor_core_paths = {}

    def scoped_vendor_core_path_is_unambiguous(package):
        if package not in scoped_vendor_core_paths:
            scoped_vendor_core_paths[package] = True
            for other, raw in sources.items():
                if scoped_vendor_owner(other) != package or b'extern' not in raw or b'core' not in raw:
                    continue
                other_tokens, _ = rust_source_inputs(raw.decode('utf-8', 'replace'), return_tokens=True)
                names = tuple(value.removeprefix('r#') for _, value, _ in other_tokens)
                if any(names[index:index + 3] == ('extern', 'crate', 'core')
                       or (names[index:index + 2] == ('extern', 'crate')
                           and names[index + 3:index + 5] == ('as', 'core'))
                       for index in range(len(names))):
                    scoped_vendor_core_paths[package] = False
                    break
        return scoped_vendor_core_paths[package]

    def scoped_vendor_unproved_invocations(package, source_text, info):
        tokens, closing = info[7:9]
        values = tuple(value for _, value, _ in tokens)
        edition = source_inputs['manifests'][package]['package'].get('edition')
        invocations = []
        for opening in sorted(closing):
            name = opening - 2
            if name < 0 or values[opening - 1] != '!' or tokens[name][0] != 'identifier':
                continue
            # These keywords can immediately precede a negated expression.
            if values[name] in {'if', 'while', 'match', 'in', 'return', 'break', 'yield'}:
                continue
            start = name
            while start >= 2 and values[start - 2:start] == (':', ':'):
                start -= 2
                if start and tokens[start - 1][0] == 'identifier':
                    start -= 1
                else:
                    break
            # Require a standalone absolute core path at a normal expression
            # boundary. These macros type-check their arguments. Unknown
            # nested invocations are still checked.
            if (edition == '2021' and values[start:name] == (':', ':', 'core', ':', ':')
                    and (not start or values[start - 1] in {'{', '}', '(', '[', ';', ',', '='})
                    and values[name] in {'assert', 'assert_eq', 'assert_ne', 'matches'}):
                continue
            invocations.append(source_text[tokens[start][2]:tokens[closing[opening]][2] + 1])
        return invocations

    def scoped_vendor_body_proves(path, before, after, original_text, candidate_text, *, original=False):
        package = scoped_vendor_owner(path)
        _, label, _ = scoped_vendors[package]
        # A compiled definition is no evidence that its expansion ran in any
        # attested profile. Compare whole definitions before aligning bodies;
        # repeated tokens elsewhere cannot hide an altered matcher or arm.
        if (scoped_vendor_macro_definitions(original_text, before)
                != scoped_vendor_macro_definitions(candidate_text, after)):
            raise TestPolicyError(f'scoped {label} macro definition lacks a proven expansion route: ' + path)
        if not scoped_vendor_core_path_is_unambiguous(package):
            raise TestPolicyError(f'scoped {label} core macro path has an unproved extern crate binding: ' + path)
        # Invocation text can be discarded by expansion, even in a compiled
        # item. Compare exact spans in both trees before aligning Rust tokens.
        if (scoped_vendor_unproved_invocations(package, original_text, before)
                != scoped_vendor_unproved_invocations(package, candidate_text, after)):
            raise TestPolicyError(f'scoped {label} macro invocation lacks a proven expansion route: ' + path)
        def signatures(info):
            tokens = info[7]
            # Single-character punctuation tokens carry Rust's adjacency
            # semantics in their source offsets. For example, & & and &&
            # cannot share an unchanged token sequence.
            return tuple((kind, value, index + 1 < len(tokens)
                          and offset + len(value) == tokens[index + 1][2])
                         for index, (kind, value, offset) in enumerate(tokens))

        previous, current = signatures(before), signatures(after)
        positions = []
        for change, old_start, old_end, start, end in SequenceMatcher(None, previous, current).get_opcodes():
            if change != 'equal':
                interval = range(old_start, old_end) if original else range(start, end)
                positions.extend((index, index) for index in interval)
        return not positions or scoped_vendor_positions_prove(path, positions)

    def scoped_vendor_positions_prove(path, positions, attribute=None, owner=None, *, test_only=False):
        package = scoped_vendor_owner(path)
        if (package is None
                or path in source_inputs.get('symlink_sources', ())
                or package in source_inputs.get('unresolved_includes', ())
                or compilation_packages(path, True) != {package}):
            return False
        directory, _, _ = scoped_vendors[package]
        routes = inherited_paths(path, True, roots={f'{directory}/src/lib.rs'})
        if not routes or any(not known or opaque or packages != {package}
                             for _, known, opaque, packages in routes):
            return False

        info = parsed(path, True)
        tokens, closing, items, _, context = info[7:12]
        ancestors = bracket_ancestors_of(tokens, closing)
        lex = _lexical_engine.index_rust_lexical_scopes(tokens, closing, ancestors)
        closed = source_inputs['manifests'][package]['features']
        gate_ends = {}

        def outer_gate_end(existing):
            if existing in gate_ends:
                return gate_ends[existing]
            start = closing[existing + 1] + 1
            while start + 1 in closing and tokens[start][1] == '#':
                start = closing[start + 1] + 1
            cursor = start
            while cursor < len(tokens):
                value = tokens[cursor][1]
                if value in (';', '}'):
                    break
                if value == '{' and cursor in closing:
                    end = closing[cursor]
                    following = tokens[end + 1][1] if end + 1 < len(tokens) else ''
                    if tokens[start][1] != 'let' and following not in {
                        'else', '{', '(', '[', '.', '?', '+', '-', '*', '/', '%', '^', '&', '|',
                        '<', '>', '=', ':', 'as', 'in', 'where',
                    }:
                        cursor = end
                        break
                cursor = closing[cursor] + 1 if cursor in closing else cursor + 1
            gate_ends[existing] = cursor
            return cursor

        provider_gate = ('macro_rules_attribute', ':', ':', 'apply', '(', 'test_for_each_provider', ')')
        def allows(gate, test_build, features):
            if gate == provider_gate:
                return package == 'rustls' and test_build and 'ring' in features
            if gate == ('test',):
                return test_build
            if gate[0] == 'cfg':
                return gate_value(gate, True, features, test_build=test_build,
                                  closed_features=closed) is True
            return (scoped_vendor_builtin(path, gate) or conditional_metadata(gate)
                    or ordinary_attribute(gate, True)
                    or builtin_attribute(gate, ('inline', 'derive', 'non_exhaustive', 'must_use', 'repr')))

        checked_provider = False
        proven_gate_sets = {}
        for index, position in positions:
            if attribute is not None and any(opening in lex['macro_openings'] for opening in ancestors(index)):
                return False
            if test_only and (owner[0] != 'fn' or items.get(position) != owner or owner not in context):
                return False
            local = {gate for gate, _ in lexical_attributes(info, position)}
            if attribute is not None:
                local.add(attribute)
            for gate, _, existing, _, inner in info[12]:
                if not inner and existing <= min(index, position) and position <= outer_gate_end(existing):
                    local.add(gate)
            if provider_gate in local and not checked_provider:
                # The exact upstream macro is pinned by the profile contract.
                # No scoped source may refer to its name outside the approved
                # application or redefine/import it under the same name.
                annotation = re.compile(rb'(?<![\w])macro_rules_attribute\s*::\s*apply\s*\(\s*test_for_each_provider\s*\)')
                if any(b'test_for_each_provider' in annotation.sub(b'', data)
                       for other, data in sources.items()
                       if other.startswith(_SCOPED_RUSTLS + '/src/')
                       and other != f'{_SCOPED_RUSTLS}/src/test_macros.rs'):
                    return False
                checked_provider = True
            gate_set = frozenset(local)
            if gate_set not in proven_gate_sets:
                proven_gate_sets[gate_set] = any(
                    (not test_only or test_build)
                    and any(all(allows(gate, test_build, features) for gate in (*local, *gates))
                            for gates, _, _, _ in routes)
                    for test_build, features in scoped_vendor_profiles[package])
            if not proven_gate_sets[gate_set]:
                return False
        return bool(positions)

    def ordinary_source_context(path, native):
        key = path, native
        if key in context_cache:
            return context_cache[key]
        context_cache[key] = False
        # Keep every reference closed and unambiguous before evaluating cfgs.
        # A convenient executable route cannot hide a different unknown owner,
        # include context, disabled harness or unresolved/cyclic mount.
        if not ordinary_source_structure(path, native):
            return False
        defaults = source_inputs.get('default_features', {})
        executable = False
        for gates, proven, opaque, packages in inherited_paths(path, native):
            features = set.intersection(*(set(defaults.get(package, ())) for package in packages)) if packages else set()
            values = [gate_value(gate, native, features) for gate in gates]
            if not proven or opaque or any(value is None for value in values):
                return False
            # A production-only mount is a false alternative in a test build,
            # not a condition on a separate real test mount. Unknown or expanded
            # features above still prevent the ordinary-addition exemption.
            executable |= all(values)
        context_cache[key] = executable
        return executable

    def inherited_gates(path, native, visiting=frozenset()):
        # Without an explicit selected Cargo root, retain the original
        # conservative ancestor check rather than inventing a route witness.
        if path in visiting or path not in sources:
            return set()
        result = set()
        for parent, _, _, annotations in parents(path, native):
            result.update(attribute for attribute in annotations if attribute[0] in ('cfg', 'cfg_attr'))
            result.update(inherited_gates(parent, native, visiting | {path}))
        return result

    def selected_target_features(target):
        manifest = source_inputs.get('manifests', {}).get(target['package'])
        if not isinstance(manifest, dict):
            return None
        initial = list(target['features'])
        if target['default_features'] and 'default' in manifest.get('features', {}):
            initial.append('default')
        try:
            return frozenset(local_feature_closure(manifest, initial, include_dev=True, allow_enabled_optional=True))
        except TestPolicyError:
            return None

    def selected_target_root(target):
        package = target['package']
        manifest = source_inputs.get('manifests', {}).get(package)
        directory = directories.get(package)
        if not isinstance(manifest, dict) or directory is None:
            return None
        name = target['target_name']
        if target['target_kind'] == 'lib':
            declaration = manifest.get('lib', {})
            if (declaration.get('name', package.replace('-', '_')) != name
                    or ('lib' not in manifest and not manifest.get('package', {}).get('autolib', True))):
                return None
            path = declaration.get('path', 'src/lib.rs')
            root = posixpath.normpath(posixpath.join(directory, path))
        else:
            match = integration_targets.get(package, {}).get(name)
            if match is None:
                return None
            root, declaration = match
        features = selected_target_features(target)
        if (root not in sources or features is None
                or not declaration.get('test', True) or not declaration.get('harness', True)
                or not set(declaration.get('required-features', ())).issubset(features)):
            return None
        return root

    selected_context_cache = {}

    def selected_source_context(path, target, visiting=frozenset(), *, directory_context=False):
        """One proven route to the selected target is sufficient for shared tests.

        This proof is used only after every affected input has matched trusted
        fast rules. It does not change the legacy all-parent ownership proof.
        """
        root = selected_target_root(target)
        features = selected_target_features(target)
        key = path, root, features, directory_context
        if key in selected_context_cache:
            return selected_context_cache[key]
        if (root is None or features is None or path in visiting or path not in sources
                or source_inputs.get('uncertain_modules')
                or source_owners(path) & set(source_inputs.get('unresolved_includes', ()))):
            return False
        annotations = parsed(path, True)[6]
        inner = [attribute for attribute, owner in annotations if owner == ('module', '', 0)]
        if any(not selected_attribute(attribute, True, features) for attribute in inner):
            return False
        if path == root:
            selected_context_cache[key] = True
            return True
        result = False
        sibling_directory = (posixpath.basename(path) in ('lib.rs', 'main.rs', 'mod.rs')
                             or path in source_inputs.get('includes', ()))
        refs = parents(path, True, features, root)
        inline_flags = inline_reference_cache.get((path, True, features, root), ())
        for idx, (parent, kind, known, annotations) in enumerate(refs):
            is_inline = inline_flags[idx] if idx < len(inline_flags) else False
            literal_path = any(attribute[:2] == ('path', '=') and len(attribute) == 3
                               and rust_literal_path(attribute[2]) is not None for attribute in annotations)
            # Proving this file's body needs no inference about its children.
            # An implicit child — or a literal #[path] inside an inline mod —
            # also needs the directory assumption to agree with this mount:
            # #[path]/include use siblings, plain .rs mods use their stem.
            directory_matches = (not directory_context
                or (kind == 'include' and sibling_directory)
                or (kind == 'mod' and (posixpath.basename(path) == 'mod.rs'
                                      or literal_path == sibling_directory)))
            if (known and directory_matches and selected_source_context(
                    parent, target, visiting | {path},
                    directory_context=kind == 'mod' and (not literal_path or is_inline))):
                result = True
                break
        selected_context_cache[key] = result
        return result

    def qualified_source_names(path, target, visiting=frozenset()):
        root, features = selected_target_root(target), selected_target_features(target)
        if path in visiting or root is None or features is None:
            return set()
        if path == root:
            return {''}
        references = parents(path, True, features, root)
        names = qualified_reference_cache[(path, True, features, root)]
        result = set()
        for (parent, kind, known, _), name in zip(references, names):
            if kind != 'mod' or not known or name is None:
                return set()  # No include/macro/opaque alias may borrow a name.
            result.update('::'.join(filter(None, (prefix, name)))
                          for prefix in qualified_source_names(parent, target, visiting | {path}))
        return result

    def registered_ignored_owner(path, owner):
        entry = registered_ignored
        if entry is None or owner[0] != 'fn' or owner[2] != 0:
            return False
        candidates = [(entry['source'], entry['target'])]
        handoff = entry.get('handoff')
        if handoff is not None:
            candidates.append((
                handoff['source'],
                dict(entry['target'], package=handoff['package'], target_name=handoff['target_name']),
            ))
        matched_target = None
        for expected_source, target in candidates:
            if (path == expected_source
                    and source_owners(path) == {target['package']}
                    and selected_inherited_context(path, target)):
                matched_target = target
                break
        if matched_target is None:
            return False
        info, features = parsed(path, True), selected_target_features(matched_target)
        if owner not in info[2] or any(
                not enabled_gate(attribute, True, features)
                for attribute, enclosing in info[6] if applies_to(enclosing, owner)
                and attribute[0] in ('cfg', 'cfg_attr')):
            return False
        names = qualified_source_names(path, matched_target)
        return len(names) == 1 and '::'.join((*names, owner[1])) == entry['case']

    def selected_inherited_context(path, target):
        # The production and test mounts of a shared source are alternative
        # routes, not predicates on one combined route. Evaluate each ancestor
        # conjunction with this exact Cargo root and feature tuple. Unknown,
        # opaque and unresolved alternatives still cannot borrow a good path.
        if not selected_source_context(path, target):
            return False
        root, features = selected_target_root(target), selected_target_features(target)
        paths = inherited_paths(path, True, roots={root}, selected_features=features, selected_root=root)
        executable = False
        for gates, proven, opaque, _ in paths:
            values = [gate_value(gate, True, features) for gate in gates]
            if not proven or opaque or any(value is None for value in values):
                return False
            executable |= all(values)
        return executable

    def private_unit_test_source(path, target, cargo_roots):
        """Witness the registered private-source contract, never arbitrary I/O.

        All static mounts close to one complete library harness. Known data
        readers, opaque modules and unreviewed local host generators veto the
        optimization, even when a second convenient test route exists.
        """
        root = selected_target_root(target)
        owner = target['package']
        if (source_inputs.get('private_test_input_inventory') is not True
                or not {'private_test_data_readers', 'opaque_test_modules', 'trusted_generated_producers', 'symlink_sources'}.issubset(source_inputs)
                or root is None or path == root or source_owners(path) != {owner}
                or not selected_source_context(path, target)
                or not ordinary_source_structure(path, True)
                or source_inputs.get('opaque_test_modules')
                or source_inputs.get('symlink_sources')
                or source_inputs.get('private_test_data_readers', {}).get(path)
                or source_inputs.get('unresolved_data_readers')
                or source_inputs.get('host_execution_inputs')
                or not host_roots.issubset(source_inputs.get('trusted_generated_producers', ()))
                or (set(cargo_roots) | host_roots) - sources.keys()):
            return False
        expected = {(owner, 'lib', target['target_name'])}
        test_gate = ('cfg', '(', 'test', ')')
        features = selected_target_features(target)

        def routes(current, visiting=frozenset()):
            if (current in visiting or current not in sources
                    or source_owners(current) != {owner}
                    or current in host_roots):
                return None
            if current in cargo_roots and (current != root or cargo_roots[current] != expected):
                return None
            annotations = parsed(current, True)[6]
            inner = tuple(attribute for attribute, context in annotations
                          if context == ('module', '', 0) and attribute[0] in ('cfg', 'cfg_attr'))
            if current == root:
                # A Cargo root imported by another source has another context.
                return [inner] if not parents(current, True) else None
            references = parents(current, True)
            if not references or len({kind for _, kind, _, _ in references}) != 1:
                return None
            result = []
            for parent, known, opaque, resolved, gates in reference_cache[(current, True, None, None)]:
                if not known or opaque or not resolved:
                    return None
                previous = routes(parent, visiting | {current})
                if not previous:
                    return None
                result.extend(chain + gates + inner for chain in previous)
            return result

        chains = routes(path)
        if not chains or any(test_gate not in chain for chain in chains):
            return False
        values = [[gate_value(gate, True, features) for gate in chain] for chain in chains]
        return all(None not in route for route in values) and any(all(route) for route in values)

    def native_only_source(path, *, native_root_delta=False):
        """Prove every production mount is absent from a non-test WASM build.

        A reverse dependency alone is neither proof of portability nor proof of
        native-only ownership. Keep portable checks for unknown cfgs, alternate
        mounts, includes and cycles. Only literal, already resolved exclusion
        gates establish this optimization. A candidate annotation alone cannot
        authorize deferral: production cfg edits expand the plan below, and a
        native root delta requires a separate additive module/source proof.
        """
        if (path not in sources or source_inputs.get('uncertain_modules')
                or (production_roots | host_roots) - sources.keys()
                or source_owners(path) & set(source_inputs.get('unresolved_includes', ()))
                or (source_owners(path) | set(feature_owners.get(path, ())))
                & set(source_inputs.get('host_execution_inputs', ()))):
            return False
        excluded = {
            ('cfg', '(', 'not', '(', 'target_arch', '=', '"wasm32"', ')', ')'),
            ('cfg', '(', 'test', ')'),
            ('cfg', '(', 'unix', ')'),  # False for the fixed wasm32-unknown-unknown target.
        }

        def excluded_mounts(current, visiting=frozenset()):
            if (current in visiting or current not in sources
                    or source_owners(current) & set(source_inputs.get('unresolved_includes', ()))
                    or source_owners(current) & set(source_inputs.get('host_execution_inputs', ()))):
                return False
            # A build script is a host executable, including when it imports
            # another target's native module directly instead of through Cargo.
            if inherited_paths(current, True, roots=host_roots):
                return False
            routes = inherited_paths(current, True, roots=production_roots)
            # An independent integration target is absent from production builds.
            # This is separate from, and cannot replace, executable source proof.
            absent = (all(proven and not opaque and not packages & set(source_inputs.get('host_execution_inputs', ()))
                          and ((native_root_delta and current == path) or any(gate in excluded for gate in gates))
                          for gates, proven, opaque, packages in routes) if routes else
                      current in ordinary_roots and current not in production_roots)
            # include_str!/include_bytes! are dependency edges only. They never
            # authorize Rust execution, but portable readers prohibit deferral.
            return absent and all(excluded_mounts(reader, visiting | {current})
                                  for reader in source_inputs.get('data_readers', {}).get(current, ()))

        return excluded_mounts(path) and all(excluded_mounts(reader)
                                            for reader in source_inputs.get('unresolved_data_readers', ()))

    def native_only_root_additions(path):
        # A portable lib root can change only its native module wiring. Prove
        # the actual delta and the new sources, without treating the whole root
        # as excluded or trusting a path/name convention. Alternate code mounts
        # remain conservative; data/host readers are checked by the same proof
        # as ordinary native-only sources, including readers of the root text.
        targets = [target for target in selected_targets or ()
                   if target['target_kind'] == 'lib' and selected_target_root(target) == path
                   and selected_source_context(path, target)]
        if not targets or parents(path, True):
            return False
        modules = added_static_module_sources(path, [(base, source)], native_root=True)
        if not modules or not modules.issubset(required_source_paths):
            return False
        return (all(any(selected_source_context(module, target) for target in targets)
                    and native_only_source(module) for module in modules)
                and native_only_source(path, native_root_delta=True))

    def inherited_execution(path, native):
        combinations = []
        paths = inherited_paths(path, native)
        defaults = source_inputs.get('default_features', {})
        for gates, proven, opaque, packages in paths:
            if opaque:
                raise TestPolicyError('changed cfg is outside the validated test feature combinations (unresolved or cyclic module path): ' + path)
            ordinary = set.intersection(*(set(defaults.get(package, ())) for package in packages)) if packages else set()
            expanded = ordinary | enabled_features
            def conjunction(features):
                values = [gate_value(gate, native, features) for gate in gates]
                return False if False in values else (None if None in values else True)
            # A declared but unexecuted feature/unknown predicate is not a
            # disabled alternative. It must retain the existing policy error.
            if any(gate_value(gate, native, ordinary) is None
                   and gate_value(gate, native, expanded) is None for gate in gates):
                raise TestPolicyError('changed cfg is outside the validated test feature combinations: ' + path)
            ordinary_value, expanded_value = conjunction(ordinary), conjunction(expanded)
            if ordinary_value is not True and expanded_value is not True:
                if proven and ordinary_value is False and expanded_value is False:
                    continue
                raise TestPolicyError('changed cfg is outside the validated test feature combinations: ' + path)
            combinations.append((gates, proven, ordinary, expanded, packages))
        if paths and not combinations:
            raise TestPolicyError('changed cfg is outside the validated test feature combinations: ' + path)
        return combinations

    def native_context(path):
        # Directory/data readers widen affected tests, but do not compile this
        # module. Their driver features cannot erase its actual owner's native
        # context (or grant execution to a file that is only read as data).
        owners = source_owners(path) if has_source_graph else feature_owners.get(path, set())
        if has_source_graph and not owners:
            # Shared modules can live outside every package directory. Only
            # actual Rust mounts, never data readers, supply their Cargo owner.
            try:
                owners = compilation_packages(path, True)
            except TestPolicyError:
                return False  # No proven native context; execution stays closed.
        if path in ordinary_roots or owners and owners.issubset(feature_packages):
            return True
        # A package-level default driver covers only its executed target trees,
        # not arbitrary bins/targets. Prove the literal module path to a known
        # root under native predicates before granting target knowledge.
        return bool(owners and owners.issubset(feature_packages | NATIVE_DEFAULT_TEST_PACKAGES)
                    and ordinary_source_context(path, True))

    def compilation_local_gates(path, attribute, owner, strict_metadata=False):
        info = parsed(path, True)
        positions = [index if inner else target
                     for gate, target_owner, index, target, inner in info[12]
                     if gate == attribute and target_owner == owner]
        module_braces = {left for left, _, _ in info[10]}
        if (not positions or (owner[0] != 'module' and owner not in info[11])
                or any(left < position < right and info[7][left][1] == '{'
                       and left not in module_braces
                       for position in positions for left, right in info[8].items())):
            return None  # Nested fn/impl/trait/macro scopes have no compile proof.
        if strict_metadata and any(not (gate[0] == 'cfg' or conditional_metadata(gate)
                                       or ordinary_attribute(gate, True))
                                   for position in positions
                                   for gate, _ in lexical_attributes(info, position)):
            return None
        return [[gate for gate, target in lexical_attributes(info, position)
                               if (gate, target) in info[0] and gate[0] in ('cfg', 'cfg_attr')]
                              for position in positions]

    def worker_compilation_proves(path, attribute, owner, test_owners):
        # A successful compile is evidence only for production Rust. It cannot
        # execute #[test], an ignored case, or a native/opaque module route.
        package = 'oasis7_custody_worker'
        if (not worker_wasm_compile or source_owners(path) != {package}
                or attribute[0] != 'cfg' or owner[0] == 'unresolved'
                or any(applies_to(owner, test) for test in test_owners)):
            return False
        # Every applicable selection gate belongs to one concrete item. Include
        # unchanged local attributes, inline ancestors and file-inner gates;
        # separate successful tuples cannot witness their conjunction. The
        # selection parser excludes cfg_attr payloads that are only lint/derive.
        local_combinations = compilation_local_gates(path, attribute, owner)
        if local_combinations is None:
            return False
        routes = inherited_paths(path, True, roots=production_roots)
        manifest = source_inputs.get('manifests', {}).get(package, {})
        for local_gates in local_combinations:
            witnessed = False
            for features in worker_wasm_compile_features(manifest):
                if not set(features).issubset(available_features.get(package, ())):
                    continue
                enabled = worker_local_feature_closure(manifest, features)
                if any(gate_value(gate, False, enabled, True) is not True
                       for gate in local_gates):
                    continue
                if any(proven and not opaque and packages == {package}
                       and all(gate_value(gate, False, enabled, True) is True
                               for gate in gates)
                       for gates, proven, opaque, packages in routes):
                    witnessed = True
                    break
            if not witnessed:
                return False
        return True

    production_walks = {}
    def production_reaches(path, package, features, closed_features=()):
        key = package, frozenset(features), frozenset(closed_features)
        if key not in production_walks:
            manifest, directory = source_inputs['manifests'][package], directories[package]
            roots = [posixpath.join(directory, target['path']) for target in manifest.get('bin', [])
                     if target.get('name') == (production_binary or default_production_binary)['binary'] and 'path' in target]
            if 'lib' in manifest or manifest.get('package', {}).get('autolib', True):
                roots.append(posixpath.join(directory, manifest.get('lib', {}).get('path', 'src/lib.rs')))
            production_walks[key] = ([(root, posixpath.dirname(root)) for root in roots], set(), set())
        pending, visited, reachable = production_walks[key]
        def compiled(gates):
            return all(gate_value(gate, True, features, test_build=False, closed_features=closed_features) is True
                       if gate[0] == 'cfg' else conditional_metadata(gate)
                       or gate[0] == 'path' or ordinary_attribute(gate, True) for gate in gates)
        while path not in reachable and pending:
            current, module_dir = pending.pop()
            if ((current, module_dir) in visited or current not in sources
                    or current in source_inputs.get('symlink_sources', ())
                    or source_owners(current) != {package}):
                continue
            visited.add((current, module_dir))
            info = parsed(current, True)
            tokens, closing, items, modules, context = info[7:12]
            reachable.add(current)
            directory = posixpath.dirname(current)
            for index, owner in items.items():
                if owner not in context or any(left < index < right for left, right, _ in modules):
                    continue
                attrs = [gate for gate, _ in lexical_attributes(info, index)]
                if not compiled(attrs):
                    continue
                kind = tokens[index][1]
                if kind == 'mod' and index + 2 < len(tokens) and tokens[index + 2][1] == ';':
                    paths = [gate for gate in attrs if gate[0] == 'path']
                    if paths:
                        literal = rust_literal_path(paths[0][2]) if len(paths) == 1 and len(paths[0]) == 3 else None
                        if literal is not None:
                            target = posixpath.normpath(posixpath.join(directory, literal))
                            pending.append((target, posixpath.dirname(target)))
                    else:
                        name = tokens[index + 1][1].removeprefix('r#')
                        prefix = posixpath.join(module_dir, name)
                        targets = [target for target in (prefix + '.rs', prefix + '/mod.rs') if target in sources]
                        if len(targets) == 1 and name != 'mod':
                            pending.append((targets[0], prefix))
                elif kind == 'include' and module_dir == directory:
                    end = closing.get(index + 2)
                    values = [value for _, value, _ in tokens[index + 3:end]] if end is not None else []
                    if values and values[-1] == ',':
                        values.pop()
                    literal = rust_literal_path(values[0]) if len(values) == 1 else None
                    if literal is not None and '/' not in literal and '\\' not in literal:
                        pending.append((posixpath.join(directory, literal), directory))
        return path in reachable

    def scheduled_production_proves(path, attribute, owner, test_owners):
        if (not production_binary or attribute[0] != 'cfg' or owner[0] not in ('fn', 'impl')
                or any(applies_to(owner, test) or test[1].startswith(owner[1] + '::')
                       for test in test_owners)
                or '/tests/' in path or path.endswith(('_tests.rs', '/tests.rs'))):
            return False
        package = production_binary['package']
        if source_owners(path) != {package}:
            return False
        manifest = source_inputs.get('manifests', {}).get(package, {})
        features = default_feature_closure(manifest, initial=['default', *production_binary['features']])
        local = compilation_local_gates(path, attribute, owner, strict_metadata=True)
        # All lexical gates must hold in the same production tuple. Missing
        # features remain unknown because dependency unification can add them.
        if local is None or any(gate_value(gate, True, features, test_build=False) is not True
                                for gates in local for gate in gates):
            return False
        if not production_reaches(path, package, features):
            return False
        if production_proof_paths is not None:
            production_proof_paths.add(path)
        return True

    def default_production_proves(path, attribute, owner, test_owners):
        spec = default_production_binary
        if (not spec or attribute[0] != 'cfg' or owner[0] == 'unresolved'
                or '/tests/' in path or path.endswith(('_tests.rs', '/tests.rs'))
                or source_owners(path) != {spec['package']}):
            return False
        info = parsed(path, True)
        if owner[0] in ('fn', 'impl') and owner not in info[11]:
            return False
        positions = [index if inner else target for gate, target_owner, index, target, inner in info[12]
                     if gate == attribute and target_owner == owner]
        tokens, closing = info[7:9]
        ancestors = bracket_ancestors_of(tokens, closing)
        lex = _lexical_engine.index_rust_lexical_scopes(tokens, closing, ancestors)
        features = set(spec['enabled_features'])
        closed = set(source_inputs['manifests'][spec['package']].get('features', {}))
        for position in positions:
            local = list(lexical_attributes(info, position))
            enclosing = [body for body in lex['function_bodies'] if body[0] < position < body[1]]
            if enclosing:
                if len(enclosing) != 1 or enclosing[0][0] not in lex['stable_functions']:
                    return False
                left, right, function = enclosing[0]
                if function in test_owners or any(op in lex['macro_openings'] for op in ancestors(position)):
                    return False
                # Include gates on the actual function/impl and all containing
                # statements. Bounded token spans skip complete nested groups.
                for gate, target_owner, index, target, inner in info[12]:
                    if inner or target > position:
                        continue
                    target = closing[index + 1] + 1
                    while target + 1 in closing and tokens[target][1] == '#':
                        target = closing[target + 1] + 1
                    end, cursor = target, target
                    while cursor < len(tokens):
                        value = tokens[cursor][1]
                        if value in (';', '}'):
                            end = cursor
                            break
                        if cursor in closing:
                            end = closing[cursor]
                            if value == '{' and tokens[target][1] != 'let':
                                # Else branches are part of the same if expression.
                                following = end + 1
                                # This may be a block-valued header or a chained
                                # block expression, rather than the statement end.
                                if (left < target and end < position and following < len(tokens)
                                        and (tokens[following][1] in {
                                        '{', '(', '[', '.', '?', '+', '-', '*', '/', '%', '^', '&', '|',
                                        '<', '>', '=', ':', 'as', 'in', 'if'} or (tokens[following][1] == '!'
                                        and following + 1 < len(tokens) and tokens[following + 1][1] == '='))):
                                    if (tokens[following][1] == 'if' and tokens[target][1]
                                            in ('if', 'while', 'for', 'match', '{', 'unsafe', 'async', 'loop')):
                                        break  # A completed block statement may precede a separate if.
                                    return False
                                if following >= len(tokens) or tokens[following][1] != 'else':
                                    break
                            cursor = end + 1
                        else:
                            cursor += 1
                    if target <= position <= end:
                        local.append((gate, target_owner))
            elif owner not in info[11] or owner[0] not in ('fn', 'impl', 'struct', 'enum', 'const', 'static', 'type'):
                return False
            if any(applies_to(target, test) for _, target in local for test in test_owners):
                return False
            if any(not (gate[0] == 'cfg' or conditional_metadata(gate) or ordinary_attribute(gate, True)
                        or builtin_attribute(gate, ('inline',)))
                   or gate[0] == 'cfg' and gate_value(gate, True, features, test_build=False,
                                                    closed_features=closed) is not True
                   for gate, _ in local):
                return False
        if not positions or not production_reaches(path, spec['package'], features, closed):
            return False
        if default_production_proof_paths is not None:
            default_production_proof_paths.add(path)
        return True

    def native_lib_complement_proves(path, attribute, owner, test_owners):
        # A full independent native library driver witnesses both tuples:
        # cargo clippy -p <package> --lib (production) and cargo test
        # -p <package> --lib (test). Only an exact pair of direct function-tail
        # expression blocks can use this proof; it never authorizes a test gate.
        not_test = ('cfg', '(', 'not', '(', 'test', ')', ')')
        is_test = ('cfg', '(', 'test', ')')
        owners = source_owners(path)
        if (attribute != not_test or len(owners) != 1 or path not in sources
                or '/tests/' in path or path.endswith(('_tests.rs', '/tests.rs'))):
            return False
        package = next(iter(owners))
        if (package not in default_lib_compile_packages
                or source_inputs.get('uncertain_modules')
                or path in source_inputs.get('symlink_sources', ())
                or owners & set(source_inputs.get('unresolved_includes', ()))
                or owners & set(source_inputs.get('host_execution_inputs', ()))):
            return False
        target = dict(package=package, target_kind='lib', target_name=package.replace('-', '_'),
                      default_features=True, features=[])
        root = selected_target_root(target)
        test_features = selected_target_features(target)
        prod_features = source_inputs.get('default_features', {}).get(package)
        if (root is None or test_features is None or prod_features is None
                or not ordinary_source_structure(path, True)
                or not selected_source_context(path, target)):
            return False

        def enabled_in_both(gate):
            return (gate_value(gate, True, test_features) is True
                    and gate_value(gate, True, prod_features, test_build=False) is True)

        # All proven routes must be known and executable in both tuples.
        # A convenient library mount cannot hide a different opaque route.
        routes = inherited_paths(path, True, roots={root})
        if (not routes or any(not proven or opaque or packages != {package}
                              or not all(enabled_in_both(gate) for gate in gates)
                              for gates, proven, opaque, packages in routes)):
            return False
        info = parsed(path, True)
        tokens, closing = info[7:9]
        ancestors = bracket_ancestors_of(tokens, closing)
        lex = _lexical_engine.index_rust_lexical_scopes(tokens, closing, ancestors)
        values = [value for _, value, _ in tokens]
        positions = [index for gate, target_owner, index, _, inner in info[12]
                     if gate == attribute and target_owner == owner and not inner]
        if not positions:
            return False
        for position in positions:
            bodies = [(left, right, fn) for left, right, fn in lex['function_bodies']
                      if left < position < right]
            if len(bodies) != 1:
                return False
            left, right, fn = bodies[0]
            if (left not in lex['stable_functions'] or fn in test_owners
                    or any(op in lex['macro_openings'] for op in ancestors(position))):
                return False
            # Check the real containing function, module and impl attributes.
            starts = [lex['function_starts'][left]]
            for start, item in info[9].items():
                if item[0] != 'impl':
                    continue
                end = start + 1
                while end < len(tokens) and values[end] not in ('{', ';'):
                    end = closing[end] + 1 if end in closing else end + 1
                if end in closing and end < left < closing[end]:
                    starts.append(start)
            local = [gate for start in starts for gate, _ in lexical_attributes(info, start)]
            if any((gate[0] in ('cfg', 'cfg_attr') and not enabled_in_both(gate))
                   or (gate[0] not in ('cfg', 'cfg_attr')
                       and not builtin_attribute(gate, ('allow', 'warn', 'deny', 'forbid',
                                                       'expect', 'doc', 'inline', 'cold')))
                   for gate in local):
                return False
            cursor, branches = left + 1, {}
            while cursor < right:
                if values[cursor:cursor + 2] != ['#', '['] or cursor + 1 not in closing:
                    return False
                end = closing[cursor + 1]
                gate = tuple(values[cursor + 2:end])
                block = end + 1
                if (gate not in (is_test, not_test) or gate in branches
                        or block not in closing or values[block] != '{'):
                    return False
                stop = closing[block]
                # No nested attributes, items, macro expansion or nested
                # blocks can borrow this simple expression-pair proof.
                if stop >= right or set(values[block + 1:stop]) & {
                        '#', '!', '{', '}', 'fn', 'mod', 'include', 'macro_rules'}:
                    return False
                branches[gate] = cursor
                cursor = stop + 1
            if (cursor != right or set(branches) != {is_test, not_test}
                    or branches[not_test] != position):
                return False
        return True

    def no_default_production_proves(path, attribute, owner, test_owners):
        owners = source_owners(path)
        if len(owners) != 1:
            return False
        package = next(iter(owners))
        if (package not in no_default_compile_packages
                or attribute[0] != 'cfg'
                or owner[0] == 'unresolved'
                or any(applies_to(owner, test) for test in test_owners)
                or ('test' in attribute and owner[0] != 'fn')
                or '/tests/' in path or path.endswith(('_tests.rs', '/tests.rs'))):
            return False
        routes = inherited_paths(path, True, roots=production_roots)
        if not routes:
            return False
        closed = available_features.get(package, set())
        default_feats = set(source_inputs.get('default_features', {}).get(package, ()))
        for features in (set(), default_feats):
            if gate_value(attribute, True, features, test_build=False, closed_features=closed) is not True:
                continue
            if any(proven and not opaque and packages == {package}
                   and all(gate_value(gate, True, features, test_build=False, closed_features=closed) is True
                           for gate in gates)
                   for gates, proven, opaque, packages in routes):
                return True
        return False

    def production_import_proves(path, attribute, owner):
        # Only a direct sibling-module alias, mounted in both real Cargo
        # contexts, may use the production (test=false) compilation tuple.
        # This never witnesses a fn/mod test execution gate.
        if owner[0] != "use" or attribute[0] != "cfg" or "feature" in attribute:
            return False
        info = parsed(path, True)
        tokens, closing, items = info[7], info[8], info[9]
        starts = [index for index, item in items.items() if item == owner]
        if len(starts) != 1:
            return False
        start = starts[0]
        if any(left < start < right and tokens[left][1] == "{" for left, right in closing.items()):
            return False
        declaration = [value for _, value, _ in tokens[start:start + 8]]
        if (len(declaration) != 8 or declaration[:4] != ["use", "super", ":", ":"]
                or declaration[5] != "as" or declaration[7] != ";"
                or tokens[start + 4][0] != "identifier" or tokens[start + 6][0] != "identifier"):
            return False
        if gate_value(attribute, True, set(), test_build=False) is not True or gate_value(attribute, True, set()) is not False:
            return False
        local = [gate for gate, _ in lexical_attributes(info, start)]
        if any(gate[0] == "cfg_attr" or (gate[0] == "cfg" and (
                "feature" in gate or gate_value(gate, True, set(), test_build=False) is not True))
                or (gate[0] not in ("cfg", "cfg_attr") and not ordinary_attribute(gate, True))
                for gate in local):
            return False
        def tuple_features(packages, test_build):
            defaults = source_inputs.get("default_features", {})
            features = set.intersection(*(set(defaults.get(package, ())) for package in packages)) if packages else set()
            declared = set.intersection(*(set(available_features.get(package, ())) for package in packages)) if packages else set()
            if test_build and packages and packages.issubset(feature_packages):
                features |= enabled_features & declared
            return features
        def compile_route(roots, test_build):
            routes = inherited_paths(path, True, roots=roots)
            if not routes:
                return False
            values = []
            for gates, proven, opaque, packages in routes:
                features = tuple_features(packages, test_build)
                current = [gate_value(gate, True, features, test_build=test_build) for gate in gates]
                if not proven or opaque or any(value is None for value in current):
                    return False
                values.append(all(current))
            # Alternative literal mounts may be disabled in this tuple; one
            # actual route must execute, and no unresolved route is hidden.
            return any(values)
        if not compile_route(ordinary_roots, True) or not compile_route(production_roots, False):
            return False
        parents(path, True)  # Populate literal provenance, independently of cfg truth.
        provenance = reference_cache[(path, True, None, None)]
        if any(not known or opaque or not resolved for _, known, opaque, resolved, _ in provenance):
            return False
        references = sorted({parent for parent, _, _, _, gates in provenance
                             if all(gate_value(gate, True, tuple_features(source_owners(parent), False), test_build=False) is True for gate in gates)})
        if not references:
            return False
        # The imported sibling must have a literal declaration and actual source;
        # an unresolved import cannot become a compiler-coverage exemption.
        name = declaration[4]
        for parent in references:
            parent_info = parsed(parent, True)
            matches = []
            for index, item in parent_info[9].items():
                if item[0] != "mod" or parent_info[7][index + 1][1] != name:
                    continue
                if any(left < index < right and parent_info[7][left][1] == "{" for left, right in parent_info[8].items()):
                    continue
                gates = [gate for gate, _ in lexical_attributes(parent_info, index) if gate[0] in ("cfg", "cfg_attr")]
                if any(gate_value(gate, True, tuple_features(source_owners(parent), False), test_build=False) is not True for gate in gates):
                    continue
                if parent_info[7][index + 2][1] == "{":
                    matches.append(True)
                else:
                    paths = [gate for gate, target in parent_info[6] if target == item and gate[0] == "path"]
                    if paths and not (len(paths) == 1 and len(paths[0]) == 3 and rust_literal_path(paths[0][2]) is not None):
                        continue
                    directory = posixpath.dirname(parent) if parent in production_roots or posixpath.basename(parent) in ("mod.rs", "main.rs", "lib.rs") else parent.removesuffix(".rs")
                    candidates = ([posixpath.normpath(posixpath.join(posixpath.dirname(parent), rust_literal_path(paths[0][2])))]
                        if len(paths) == 1 and len(paths[0]) == 3 and rust_literal_path(paths[0][2]) is not None
                        else [posixpath.join(directory,name + ".rs"),posixpath.join(directory,name,"mod.rs")])
                    matches.append(sum(candidate in sources for candidate in candidates) == 1)
            if matches != [True]:
                return False
        return True

    def new_pixel_platform_statement(path, attribute, owner, old_items, test_owners):
        # The trusted pixel group executes default-feature native lib tests AND
        # a wasm32 production check. This witnesses only new direct free-function
        # statements, never a test or a change to an existing function's gates.
        package = pixel_platform_driver if isinstance(pixel_platform_driver, str) else _PIXEL_PLATFORM_PACKAGE
        predicates = {
            ('cfg', '(', 'target_arch', '=', '"wasm32"', ')'),
            ('cfg', '(', 'not', '(', 'target_arch', '=', '"wasm32"', ')', ')'),
        }
        if (not pixel_platform_driver or source_owners(path) != {package}
                or attribute not in predicates or not ordinary_source_structure(path, True)):
            return False
        info = parsed(path, True)
        context = info[13].get(owner)
        if context is None:
            return False
        function, function_start, position = context
        if function in old_items or function in test_owners:
            return False
        local = set(lexical_attributes(info, function_start) + lexical_attributes(info, position))
        local.update(item for item in info[6] if item[1] == owner)
        if any(gate[0] == 'cfg_attr' or (gate[0] != 'cfg' and not ordinary_attribute(gate, True))
               for gate, _ in local):
            return False
        gates_here = [gate for gate, _ in local if gate[0] == 'cfg']
        features = set(source_inputs.get('default_features', {}).get(package, ()))
        routes = inherited_paths(path, True)
        witnessed = False
        for gates, proven, opaque, packages in routes:
            if not proven or opaque or packages != {package}:
                return False
            for wasm in (False, True):
                values = [gate_value(gate, not wasm, features, wasm, test_build=not wasm)
                          for gate in (*gates, *gates_here)]
                if any(value is None for value in values):
                    return False
                witnessed |= all(values)
        return witnessed

    if scoped_vendor_removed_profiles is not None:
        for path in rust_paths:
            before, after = source_at(source, path), source_at(base, path)
            if before != after and not scoped_vendor_body_proves(
                    path, attributes(before, True), attributes(after, True), before, after, original=True):
                _, label, _ = scoped_vendors[scoped_vendor_owner(path)]
                raise TestPolicyError(f'removed scoped {label} code lacks a proven original execution tuple: ' + path)
        return [], False, []

    if scoped_vendor_profiles:
        scoped_paths = [path for path in rust_paths if scoped_vendor_owner(path) is not None]
        # The trusted candidate commands remain the same, but removed code
        # must use the original source tree and its own module mounting graph.
        changed_test_policy(source, base, scoped_paths, {}, (), {},
                            source_inputs=previous_source_inputs,
                            scoped_vendor_removed_profiles=scoped_vendor_profiles)

    if unit_test_sources is not None and unit_test_targets:
        cargo_roots = all_cargo_target_roots(sources, directories, source_inputs.get('manifests', {}))
        unit_cargo_roots = cargo_roots
        for path in rust_paths:
            owners = [target['package'] for target in unit_test_targets
                      if private_unit_test_source(path, target, cargo_roots)]
            if len(owners) == 1:
                unit_test_sources[path] = owners[0]

    bootstrap = patched_vendor_bootstrap_sources(
        base, source, rust_paths, policy_ref=scoped_vendor_policy_ref,
        scoped_rustls=scoped_vendor_policy_ref is not None,
        historical_step=historical_vendor_step)
    analyses = []
    for path in rust_paths:
        if path in bootstrap:
            production_cfg_paths.append(path)
            continue
        before, after = source_at(base, path), source_at(source, path)
        if before != after:
            if scoped_vendor_policy_ref:
                for package, (directory, label, _) in scoped_vendors.items():
                    if path.startswith(directory + '/src/') and scoped_vendor_owner(path) != package:
                        raise TestPolicyError(
                            f'scoped {label} patch requires the prior pristine import and Linux harness: ' + path)
            native = native_context(path)
            analyses.append((path, attributes(before, native), attributes(after, native)))
    # Keep both rename endpoints and removals in the review evidence. A new
    # marker is exempt only when this change contains no retiring test owner.
    has_removed_tests = any(before[2] - after[2] for _, before, after in analyses)

    def _package_required_tier_features(package):
        defaults = set(source_inputs.get('default_features', {}).get(package, ()))
        if 'test_tier_required' in available_features.get(package, ()):
            manifest = source_inputs.get('manifests', {}).get(package)
            if isinstance(manifest, dict):
                initial = []
                if 'default' in manifest.get('features', {}):
                    initial.append('default')
                initial.append('test_tier_required')
                try:
                    return frozenset(local_feature_closure(
                        manifest, initial, include_dev=True, allow_enabled_optional=True))
                except TestPolicyError:
                    pass
            return frozenset(defaults | {'test_tier_required'})
        return frozenset(defaults)

    def _proven_under_package_required_tier(target_path, native_flag, after_attr_set, test_owner_set, before_attr_set):
        if not ordinary_source_structure(target_path, native_flag):
            return False
        routes = inherited_paths(target_path, native_flag)
        if not routes:
            return False
        route_ok = False
        route_feature_sets = []
        for route_gates, proven, opaque, packages in routes:
            if not proven or opaque or not packages:
                return False
            feats = set.intersection(*(set(_package_required_tier_features(pkg)) for pkg in packages))
            vals = [gate_value(g, native_flag, feats) for g in route_gates]
            if any(v is None for v in vals):
                return False
            if all(vals):
                route_ok = True
                route_feature_sets.append(feats)
        if not route_ok:
            return False
        local_gates = {
            attribute
            for attribute, owner in after_attr_set
            if attribute[0] in ('cfg', 'cfg_attr')
            and not (
                (attribute, owner) in (after_attr_set - before_attr_set)
                and not test_related((attribute, owner), test_owner_set, target_path)
                and 'feature' not in attribute
            )
        }
        return any(all(enabled_gate(attribute, True, feats) for attribute in local_gates)
                   for feats in route_feature_sets)

    def _gate_requires_full_tier(attribute, native_flag, req_features):
        if attribute[0] not in ('cfg', 'cfg_attr'):
            return False
        if not any(tok.strip('"') == 'test_tier_full' for tok in attribute):
            return False
        return (not enabled_gate(attribute, native_flag, req_features)
                and enabled_gate(attribute, native_flag, set(req_features) | {'test_tier_full'}))

    removed_required_paths = set()
    added_full_paths = set()
    for path, before, after in analyses:
        before_attrs, old_ignored, old_test_owners, old_items, _ = before[:5]
        after_attrs, new_ignored, new_test_owners, _, ordinary_owners = after[:5]
        test_owners = old_test_owners | new_test_owners
        changes = before_attrs ^ after_attrs
        native = native_context(path)
        ordinary_source = ordinary_source_context(path, native)
        group_target = (required_group_source_targets or {}).get(path)
        # Retained independent groups must witness their own default-feature
        # source route. A consumer importing the file with extra features does
        # not establish that the retained group's tests execute.
        source_targets = [group_target] if group_target is not None else selected_targets
        if path in required_source_paths:
            selected_source = bool(source_targets) and any(
                selected_source_context(path, target) for target in source_targets)
            if not selected_source and narrow_unavailable is not None:
                narrow_unavailable.add(path)
            if portable_paths is not None and not (selected_source and native_only_source(path)):
                if selected_source and native_only_root_additions(path):
                    if native_root_deltas is not None:
                        native_root_deltas.add(path)
                else:
                    portable_paths.add(path)
        # Unchanged full/WASM gates still matter when the enclosed body changes.
        # Attribute diffs alone cannot prove that a narrower driver runs it.
        if narrow_unavailable is not None and path in (narrow_features_by_path or {}):
            gates = {
                attribute
                for attribute, owner in after_attrs
                if attribute[0] in ('cfg', 'cfg_attr')
                and not (
                    (attribute, owner) in (after_attrs - before_attrs)
                    and not test_related((attribute, owner), test_owners, path)
                    and 'feature' not in attribute
                )
            }
            if source_targets:
                feature_sets = [selected_target_features(target) for target in source_targets
                                if selected_inherited_context(path, target)]
            else:
                gates.update(inherited_gates(path, True))
                feature_sets = [narrow_features_by_path[path]]
            if not any(features is not None and all(enabled_gate(attribute, True, features) for attribute in gates)
                       for features in feature_sets):
                narrow_unavailable.add(path)
        filtered_targets = any('case_prefixes' in target for target in source_targets or ())
        if source_targets and (path in (narrow_features_by_path or {}) or filtered_targets or group_target is not None):
            # A legacy root is not evidence that the chosen small target runs a
            # new case. Only an unfiltered target can prove ordinary additions;
            # filtered targets still prove production reachability above.
            ordinary_source = any('case_prefixes' not in target and selected_source_context(path, target)
                                  for target in source_targets)
            if (filtered_targets and not ordinary_source and narrow_unavailable is not None
                    and (before[14] is None or after[14] is None or before[14] != after[14])):
                narrow_unavailable.add(path)
        if (required_unproven_unavailable is not None
                and narrow_unavailable is not None
                and path in narrow_unavailable):
            if _proven_under_package_required_tier(path, native, after_attrs, test_owners, before_attrs):
                ordinary_source = True
            else:
                required_unproven_unavailable.add(path)
        if downgrade_paths is not None:
            owners_here = source_owners(path) if has_source_graph else frozenset(feature_owners.get(path, ()))
            req_feats_here = (
                set.intersection(*(set(_package_required_tier_features(pkg)) for pkg in owners_here))
                if owners_here else {'test_tier_required'}
            )
            for common_owner in old_test_owners & new_test_owners:
                was_full = any(_gate_requires_full_tier(attr, native, req_feats_here)
                               for attr, ao in before_attrs if applies_to(ao, common_owner))
                now_full = any(_gate_requires_full_tier(attr, native, req_feats_here)
                               for attr, ao in after_attrs if applies_to(ao, common_owner))
                if not was_full and now_full:
                    downgrade_paths.add(path)
            for removed_owner in old_test_owners - new_test_owners:
                was_full = any(_gate_requires_full_tier(attr, native, req_feats_here)
                               for attr, ao in before_attrs if applies_to(ao, removed_owner))
                if not was_full:
                    removed_required_paths.add(path)
            for added_owner in new_test_owners - old_test_owners:
                now_full = any(_gate_requires_full_tier(attr, native, req_feats_here)
                               for attr, ao in after_attrs if applies_to(ao, added_owner))
                if now_full:
                    added_full_paths.add(path)
            for attr, ao in after_attrs - before_attrs:
                if ao[0] in ('mod', 'module') and _gate_requires_full_tier(attr, native, req_feats_here):
                    added_full_paths.add(path)
                    if ao in old_items:
                        was_mod_full = any(_gate_requires_full_tier(old_attr, native, req_feats_here)
                                           for old_attr, old_ao in before_attrs if old_ao == ao)
                        if not was_mod_full:
                            downgrade_paths.add(path)
        new_ordinary = ordinary_owners - old_items if ordinary_source and not has_removed_tests else set()
        benign_additions = {item for item in after_attrs - before_attrs if item[1] in new_ordinary}
        production_additions = {item for item in after_attrs - before_attrs
                                if not has_removed_tests and new_pixel_platform_statement(
                                    path, *item, old_items, test_owners)}
        for attribute, owner in after_attrs - before_attrs:
            if (ordinary_source and not has_removed_tests
                    and ordinary_attribute(attribute, native)
                    and ((owner in after[5] and owner not in old_items)
                         or (owner == ('module', '', 0) and not source_at(base, path)))):
                benign_additions.add((attribute, owner))
        changes -= benign_additions | production_additions
        test_changes = {item for item in changes if test_related(item, test_owners, path)}
        added_attrs = {item for item in after_attrs - before_attrs if test_related(item, test_owners, path)}
        added_attrs.update(item for item in benign_additions if item[0][0] in ('cfg', 'cfg_attr'))
        # A new case inherits unchanged module/file gates too. They must be
        # executable under the same expanded combination as a newly added gate.
        added_attrs.update((attribute, owner) for attribute, owner in after_attrs
                           if attribute[0] in ('cfg', 'cfg_attr')
                           and any(applies_to(owner, test) for test in new_test_owners - old_test_owners))
        new_cases = new_test_owners - old_test_owners
        scoped_vendor = scoped_vendor_owner(path)
        if scoped_vendor is not None:
            _, label, _ = scoped_vendors[scoped_vendor]
            # Ordinary mod routes are handled by the ownership graph. Do not
            # allow a new explicit mount or source include to escape its input set.
            mounts = [
                {(attr, owner) for attr, owner, *_ in parsed_source[12]
                 if attr[0] == 'path' or (attr[0] == 'cfg_attr' and 'path' in attr)}
                for parsed_source in (before, after)
            ]
            if mounts[0] != mounts[1]:
                raise TestPolicyError(f'scoped {label} explicit module mount changed: ' + path)
            if any(kind == 'identifier' and value.removeprefix('r#') == 'include'
                   for kind, value, _ in after[7]):
                raise TestPolicyError(f'scoped {label} source include is unproved: ' + path)
            if not scoped_vendor_body_proves(path, before, after, source_at(base, path), source_at(source, path)):
                raise TestPolicyError(f'scoped {label} body lacks a proven execution tuple: ' + path)
            added_attrs.update((attribute, owner) for attribute, owner in after_attrs - before_attrs
                               if attribute[0] in ('cfg', 'cfg_attr'))
            for case in new_cases:
                if not scoped_vendor_gate_proves(path, ('test',), case, test_only=True):
                    raise TestPolicyError(f'scoped {label} test lacks a proven unit harness route: '
                                          + path + '::' + case[1])
        inherited = inherited_execution(path, native) if new_cases and scoped_vendor is None else []
        inherited_defaults = set.intersection(*(entry[2] for entry in inherited)) if inherited else set()
        inherited_expanded = inherited_defaults | enabled_features
        # Default features come from the executing packages' Cargo manifests,
        # not a new allowed-feature name or whichever path happened to pass.
        for gates, _, ordinary_features, expanded_features, executing_packages in inherited:
            for attribute in gates:
                features = {attribute[index + 2].strip('"') for index, value in enumerate(attribute[:-2])
                            if value == 'feature' and attribute[index + 1] == '='}
                if features and (not executing_packages or any(
                        not features.issubset(available_features.get(package, set())) for package in executing_packages)):
                    raise TestPolicyError('changed cfg is outside the validated test feature combinations (feature not declared by its executing package): ' + path)
                mapped = bool(executing_packages) and executing_packages.issubset(feature_packages)
                if (not enabled_gate(attribute, native, ordinary_features)
                        and not enabled_gate(attribute, mapped, expanded_features)):
                    raise TestPolicyError('changed cfg is outside the validated test feature combinations: ' + path)
                if attribute[0] == 'cfg_attr' and 'ignore' in attribute:
                    raise TestPolicyError('new ignored test lacks a trusted execution mapping: ' + path)
        if test_changes:
            policy_paths.append(path)
        if changes - test_changes:
            production_cfg_paths.append(path)
        conditional_ignore = any('ignore' in attribute and attribute[0] == 'cfg_attr'
                                 for attribute, _ in added_attrs)
        newly_ignored = new_ignored - old_ignored
        # A short function name does not establish a Cargo binary + qualified
        # case identity. Existing registered ignored cases are unchanged here;
        # a new ignore needs a separately provable runner mapping.
        if conditional_ignore or any(not registered_ignored_owner(path, owner) for owner in newly_ignored):
            raise TestPolicyError('new ignored test lacks a trusted execution mapping: ' + path
                                  + '; keep it executable or register its actual ignored-test runner')
        for attribute, owner in added_attrs:
            if scoped_vendor is not None and attribute[0] in ('cfg', 'cfg_attr'):
                if not scoped_vendor_gate_proves(path, attribute, owner):
                    raise TestPolicyError(f'scoped {label} cfg lacks a proven execution tuple: '
                                          + path + ' (' + ''.join(attribute) + ')')
                continue
            if (scheduled_production_proves(path, attribute, owner, test_owners)
                    or default_production_proves(path, attribute, owner, test_owners)):
                production_cfg_paths.append(path)
                continue
            if production_import_proves(path, attribute, owner):
                production_cfg_paths.append(path)
                continue
            worker = 'oasis7_custody_worker'
            manifest = source_inputs.get('manifests', {}).get(worker, {})
            worker_root = posixpath.join(directories.get(worker, ''), 'src/lib.rs')
            if (worker_wasm_compile and path == worker_root
                    and source_owners(path) == {worker}
                    and worker_signer_profile_enabled(manifest)
                    and worker_exact_signer_guard(source_at(source, path), attribute, owner)):
                production_cfg_paths.append(path)
                continue
            if worker_compilation_proves(path, attribute, owner, test_owners):
                production_cfg_paths.append(path)
                continue
            if (not has_removed_tests
                    and native_lib_complement_proves(path, attribute, owner, test_owners)):
                production_cfg_paths.append(path)
                continue
            if no_default_production_proves(path, attribute, owner, test_owners):
                production_cfg_paths.append(path)
                continue
            if attribute[0] not in ('cfg', 'cfg_attr'):
                continue
            if not inherited and any(applies_to(owner, test) for test in test_owners):
                inherited = inherited_execution(path, native)
                inherited_defaults = set.intersection(*(entry[2] for entry in inherited)) if inherited else set()
                inherited_expanded = inherited_defaults | enabled_features
            features = {attribute[index + 2].strip('"') for index, value in enumerate(attribute[:-2])
                        if value == 'feature' and attribute[index + 1] == '='}
            executing_packages = (compilation_packages(path, native) if features else
                                  frozenset(package for entry in inherited for package in entry[4]))
            mapped_native_driver = bool(executing_packages) and executing_packages.issubset(feature_packages)
            ordinary_gate = enabled_gate(attribute, native, inherited_defaults)
            if features and (not executing_packages or any(
                    not features.issubset(available_features.get(package, set()))
                    for package in executing_packages)):
                if not ordinary_gate and not mapped_native_driver:
                    raise TestPolicyError('changed test feature has no expanded-feature driver for its package: ' + path)
                raise TestPolicyError('changed cfg is outside the validated test feature combinations (feature not declared by its executing package): ' + path)
            if features and has_source_graph:
                for package in executing_packages:
                    defaults = set(source_inputs.get('default_features', {}).get(package, ()))
                    if not enabled_gate(attribute, native, defaults):
                        if package not in feature_packages:
                            raise TestPolicyError('changed test feature has no expanded-feature driver for its package: ' + path)
                        if not enabled_gate(attribute, native, defaults | enabled_features):
                            raise TestPolicyError('changed cfg is outside the validated test feature combinations: ' + path)
            if not ordinary_gate and features and not has_source_graph and not mapped_native_driver:
                raise TestPolicyError('changed test feature has no expanded-feature driver for its package: ' + path)
            if not ordinary_gate and not enabled_gate(attribute, native, inherited_expanded):
                raise TestPolicyError('changed cfg is outside the validated test feature combinations: ' + path)
    if downgrade_paths is not None and removed_required_paths and added_full_paths:
        downgrade_paths.update(removed_required_paths | added_full_paths)
    return sorted(policy_paths), False, sorted(production_cfg_paths)


ORDINARY_ARTIFACT_PARTITIONS = ['controls', 'runtime', 'component-libs', 'integrations-0', 'integrations-1']
TARGETED_ORDINARY_ARTIFACT_PARTITIONS = ['controls', 'native-0', 'native-1', 'native-2', 'native-3']
COMPACT_TARGETED_ORDINARY_ARTIFACT_PARTITIONS = ['controls', 'native-0', 'native-1']
COMPACT_ORDINARY_NON_RUNTIME_BUDGET_MS = 60000


def _has_unconditional_ordinary_test_policy(plan):
    return (
        isinstance(plan, dict)
        and type(plan.get('ordinary_unconditional_test_policy_version')) is int
        and plan['ordinary_unconditional_test_policy_version'] == ORDINARY_UNCONDITIONAL_TEST_POLICY_VERSION
        and plan.get('scope') == 'targeted'
        and plan.get('execution_profile') in ('pr-fast', 'main-fast')
        and plan.get('test_policy_changed') is True
    )


def _has_ordinary_required_tier_lock(plan):
    return (
        isinstance(plan, dict)
        and type(plan.get('ordinary_required_tier_lock_version')) is int
        and plan['ordinary_required_tier_lock_version'] == ORDINARY_REQUIRED_TIER_LOCK_VERSION
        and plan.get('execution_profile') in ('pr-fast', 'main-fast')
    )


def _policy_stays_in_required_tier(plan):
    return _has_ordinary_required_tier_lock(plan) or _has_unconditional_ordinary_test_policy(plan)


def targeted_ordinary_artifact_partitions(plan, config=None):
    dynamic = (plan.get('ordinary_dynamic_partition_version') == ORDINARY_DYNAMIC_PARTITION_VERSION
               and plan.get('scope') == 'targeted'
               and (plan.get('test_policy_changed') is False or _policy_stays_in_required_tier(plan))
               and isinstance(plan.get('ordinary_harness_costs'), dict)
               and isinstance(plan.get('oasis7_required_packages'), list))
    caps = _effective_caps(config)
    if not dynamic or caps is None:
        return list(TARGETED_ORDINARY_ARTIFACT_PARTITIONS)
    engine = _load_sibling_ci_engine()
    compact_excl = engine.derive_compact_excluded_packages(caps) | frozenset({'oasis7'})
    anchors = engine.derive_universal_v2_anchors(caps)
    return list(engine.compute_artifact_partitions(
        plan['oasis7_required_packages'], compact_excluded_packages=compact_excl, anchor_packages=anchors,
        harnesses=plan['ordinary_harness_costs'].get('harnesses', ()), dynamic_enabled=True,
        compact_budget_ms=COMPACT_ORDINARY_NON_RUNTIME_BUDGET_MS,
    ))


def _ordinary_packages_support_universal_v2(config, packages):
    caps = _effective_caps(config)
    if caps is None:
        return False
    engine = _load_sibling_ci_engine()
    return engine.supports_universal_v2(
        set(packages), anchor_packages=engine.derive_universal_v2_anchors(caps),
        harnesses=config.get('ordinary_harness_costs', {}).get('harnesses', ()),
    )


def _ordinary_runtime_full_requires_host_docker(plan, config=None):
    caps = _effective_caps(config)
    risk_targets = plan.get('ordinary_risk_targets')
    effective_policy_full = (
        plan.get('test_policy_changed') is True
        and not _policy_stays_in_required_tier(plan)
    )
    if caps is None:
        return bool(
            (effective_policy_full and plan.get('oasis7_required_packages'))
            or (isinstance(risk_targets, list) and any(
                isinstance(target, dict) and target.get('target_kind') == 'lib' for target in risk_targets))
        )
    docker_pkgs = _load_sibling_ci_engine().derive_fixture_owner_packages(caps, 'builtin_test_modules')
    if (effective_policy_full
            and isinstance(plan.get('oasis7_required_packages'), list)
            and bool(docker_pkgs.intersection(plan['oasis7_required_packages']))):
        return True
    return isinstance(risk_targets, list) and any(
        isinstance(target, dict)
        and target.get('package') in docker_pkgs
        and target.get('target_kind') == 'lib'
        for target in risk_targets
    )


SCALE_EXPRESSION_MACROS = frozenset(('format', 'vec', 'assert', 'assert_eq', 'assert_ne', 'matches', 'panic'))


def scale_source_boundary(source):
    """Fingerprint audited topology, preserving macro inputs and opaque bodies.

    Only ordinary named function bodies at file/impl scope may vary. Nested
    items, attributes, unsafe/linkage and const evaluation remain byte-token
    pinned. This is deliberately narrower than a general Rust source parser.
    """
    tokens, closing = rust_source_inputs(source, return_tokens=True)
    values = [value.removeprefix('r#') if kind == 'identifier' else value for kind, value, _ in tokens]
    forbidden = {'fn', 'impl', 'trait', 'mod', 'struct', 'enum', 'union', 'use', 'extern',
                 'unsafe', 'static', 'const', 'macro_rules', 'macro', '#', '$'}
    macros = []
    for index, value in enumerate(values[:-1]):
        if value == '!' and values[index + 1] in ('(', '[', '{'):
            if not index or values[index - 1] not in SCALE_EXPRESSION_MACROS:
                return None
            start = index - 1
            while start >= 3 and values[start - 2:start] == [':', ':']:
                start -= 3
            macros.append((start, closing[index + 1], values[start:closing[index + 1] + 1]))
    erased = {}

    def scan(start, end):
        cursor, item_start = start, start
        while cursor < end:
            value = values[cursor]
            if value == 'fn' and cursor + 1 < end and tokens[cursor + 1][0] == 'identifier':
                body = cursor + 2
                while body < end and values[body] not in ('{', ';'):
                    body = closing[body] + 1 if values[body] in ('(', '[') else body + 1
                if body < end and values[body] == '{':
                    stop = closing[body]
                    header = values[item_start:body]
                    content = values[body + 1:stop]
                    if (not {'const', 'unsafe', 'extern', 'where'}.intersection(header)
                            and not forbidden.intersection(content)):
                        erased[body] = (stop, ['body', [call for left, right, call in macros
                                                      if body < left < right < stop]])
                    cursor, item_start = stop + 1, stop + 1
                    continue
            if value == '{':
                stop = closing[cursor]
                if values[item_start:cursor] and values[item_start] == 'impl':
                    scan(cursor + 1, stop)
                cursor, item_start = stop + 1, stop + 1
                continue
            if value in ('(', '['):
                cursor = closing[cursor] + 1
                continue
            if value == ';':
                item_start = cursor + 1
            cursor += 1

    scan(0, len(tokens))
    skeleton, cursor = [], 0
    while cursor < len(values):
        if cursor in erased:
            stop, marker = erased[cursor]
            skeleton.append(marker)
            cursor = stop + 1
        else:
            skeleton.append(values[cursor])
            cursor += 1
    return hashlib.sha256(json.dumps(skeleton, separators=(',', ':')).encode()).hexdigest()


def scale_isolation_proven(contract, paths, comparisons, source_inputs):
    if not paths or not set(paths) <= set(contract['isolated_sources']):
        return False
    try:
        for ref in {ref for pair in comparisons for ref in pair}:
            inputs = source_inputs.get(resolve_commit(ref), {})
            sources = inputs.get('sources', {})
            if inputs.get('uncertain_modules') or not sources:
                return False
            reader_fields = {'includes', 'data_readers', 'unresolved_data_readers', 'unresolved_includes'}
            isolated = set(contract['isolated_sources'])
            if (not reader_fields.issubset(inputs) or isolated.intersection(inputs['includes'])
                    or any(inputs['data_readers'].get(path) for path in isolated)
                    or inputs['unresolved_data_readers'] or inputs['unresolved_includes']):
                return False  # A source body can also be another target's input data.
            if any(path not in sources or hashlib.sha256(sources[path]).hexdigest() != digest
                   for path, digest in contract['anchors'].items()):
                return False
            if any(path not in sources or scale_source_boundary(sources[path].decode()) != digest
                   for path, digest in contract['isolated_sources'].items()):
                return False
            # A same-crate shadow/import can turn an expression macro into an
            # item generator. The audited module anchors pin parent imports;
            # reject additional macro definitions/imports throughout that crate.
            directories = {path.split('/src/')[0] + '/' for path in contract['isolated_sources']}
            for path, source in sources.items():
                if not any(path.startswith(directory) for directory in directories):
                    continue
                if not any(word in source for word in (b'macro_rules', b'macro_use', b'use')):
                    continue
                tokens, _ = rust_source_inputs(source.decode(), return_tokens=True)
                values = [value.removeprefix('r#') if kind == 'identifier' else value for kind, value, _ in tokens]
                in_use = False
                for index, value in enumerate(values):
                    if value == 'use':
                        in_use = True
                    elif value == ';':
                        in_use = False
                    if (value == 'macro_use' or in_use and value in SCALE_EXPRESSION_MACROS
                            or values[index:index + 2] == ['macro_rules', '!']
                            and index + 2 < len(values) and values[index + 2] in SCALE_EXPRESSION_MACROS):
                        return False
        return True
    except (ValueError, UnicodeError, KeyError, TypeError):
        return False


def _scale_cfg_inactive(tokens, start, end, *, test_build):
    """Return True only when a #[cfg(...)] attribute is provably false on Linux."""
    inner = [tokens[i][1] for i in range(start, end)]
    if inner[:1] != ['cfg'] or len(inner) < 4 or inner[1] != '(' or inner[-1] != ')':
        return False
    expr = inner[2:-1]

    def eval_expr(pos):
        if pos >= len(expr):
            return None, pos
        tok = expr[pos]
        if tok == 'test':
            return test_build, pos + 1
        if tok in ('unix',):
            return True, pos + 1
        if tok in ('windows',):
            return False, pos + 1
        if tok == 'not' and pos + 1 < len(expr) and expr[pos + 1] == '(':
            val, nxt = eval_expr(pos + 2)
            if nxt < len(expr) and expr[nxt] == ')':
                return (None if val is None else not val), nxt + 1
            return None, len(expr)
        if tok in ('all', 'any') and pos + 1 < len(expr) and expr[pos + 1] == '(':
            items = []
            cur = pos + 2
            while cur < len(expr) and expr[cur] != ')':
                val, cur = eval_expr(cur)
                items.append(val)
                if cur < len(expr) and expr[cur] == ',':
                    cur += 1
            if cur >= len(expr) or expr[cur] != ')':
                return None, len(expr)
            if tok == 'all':
                if False in items:
                    return False, cur + 1
                return (True if all(v is True for v in items) else None), cur + 1
            if True in items:
                return True, cur + 1
            return (False if all(v is False for v in items) else None), cur + 1
        if (pos + 2 < len(expr) and expr[pos + 1] == '=' and tok in ('target_arch', 'target_os')):
            lit = expr[pos + 2]
            if lit.startswith('"') and lit.endswith('"'):
                val = lit[1:-1]
                if tok == 'target_arch':
                    return (val != 'wasm32' and None if val != 'wasm32' else False), pos + 3
                return (True if val == 'linux' else False), pos + 3
        # Unknown predicate (e.g. feature = "..."): skip balanced parens/tokens.
        depth = 0
        cur = pos
        while cur < len(expr):
            if expr[cur] == '(':
                depth += 1
            elif expr[cur] == ')':
                if depth == 0:
                    break
                depth -= 1
            elif expr[cur] == ',' and depth == 0:
                break
            cur += 1
        return None, cur

    val, _ = eval_expr(0)
    return val is False


def _scale_module_edges(source_text, target_basename, target_stem):
    """Return (safe, edges) for mod declarations in source_text that could mount target."""
    tokens, closing = rust_source_inputs(source_text, return_tokens=True)
    values = [v.removeprefix('r#') if k == 'identifier' else v for k, v, _ in tokens]
    # Check inner #![cfg(...)] attributes at module top.
    inner_cfgs = []
    idx = 0
    while idx + 2 < len(values) and values[idx] == '#' and values[idx + 1] == '!' and values[idx + 2] == '[':
        end = closing[idx + 2]
        inner_cfgs.append((idx + 3, end))
        idx = end + 1

    edges = []

    def scan(start, end, inherited_cfgs):
        pending_attrs = []
        cur = start
        while cur < end:
            val = values[cur]
            if val == '#' and cur + 1 < end and values[cur + 1] == '[':
                stop = closing[cur + 1]
                pending_attrs.append((cur + 2, stop))
                cur = stop + 1
                continue
            if val in ('pub', 'crate', 'super', 'in', 'unsafe', 'async', 'const', 'extern', 'default'):
                cur += 1
                continue
            if val == '(' and cur in closing:
                cur = closing[cur] + 1
                continue
            if val == 'include' and cur + 1 < end and values[cur + 1] == '!':
                return False
            if val == 'macro_rules' and cur + 1 < end and values[cur + 1] == '!':
                return False
            if any(values[s:s + 1] == ['macro_use'] for s, _ in pending_attrs):
                return False
            if val == 'mod' and cur + 2 < end:
                mod_name = values[cur + 1]
                if values[cur + 2] == ';':
                    cfgs = inherited_cfgs + inner_cfgs + pending_attrs
                    path_match = False
                    for s, e in pending_attrs:
                        if values[s:s + 2] == ['cfg_attr', '(']:
                            if 'path' in values[s:e]:
                                return False
                        elif values[s:s + 2] == ['path', '='] and s + 2 < e:
                            lit = values[s + 2]
                            if not (lit.startswith('"') and lit.endswith('"')):
                                return False
                            if posixpath.basename(lit[1:-1]) == target_basename:
                                path_match = True
                    if path_match or mod_name == target_stem:
                        edges.append(cfgs)
                    pending_attrs = []
                    cur += 3
                    continue
                if values[cur + 2] == '{' and cur + 2 in closing:
                    stop = closing[cur + 2]
                    if not scan(cur + 3, stop, inherited_cfgs + pending_attrs):
                        return False
                    pending_attrs = []
                    cur = stop + 1
                    continue
            if val == '{' and cur in closing:
                pending_attrs = []
                cur = closing[cur] + 1
                continue
            if val == ';':
                pending_attrs = []
            cur += 1
        return True

    if not scan(0, len(values), []):
        return False, ()
    return True, (tokens, inner_cfgs, edges)


def _scale_path_unrelated_in_ref(path, targets, inputs):
    sources = inputs.get('sources', {})
    directories = inputs.get('directories', {})
    manifests = inputs.get('manifests', {})
    if (not sources or inputs.get('uncertain_modules') or inputs.get('unresolved_includes')
            or inputs.get('unresolved_data_readers') or inputs.get('opaque_test_modules')
            or inputs.get('symlink_sources')):
        return False
    if path not in sources:
        return True
    if path in inputs.get('includes', ()) or inputs.get('data_readers', {}).get(path):
        return False
    pkg_owners = [pkg for pkg, d in directories.items() if d and path.startswith(d + '/')]
    if len(pkg_owners) != 1:
        return False
    pkg = pkg_owners[0]
    if any(set(readers) - {pkg} for d, readers in inputs.get('library_readers', {}).items()
           if not d or path.startswith(d + '/')):
        return False
    if path in build_script_roots(sources, directories, manifests):
        return False
    manifest = manifests.get(pkg, {})
    directory = directories[pkg]
    lib_root = None
    if 'lib' in manifest or manifest.get('package', {}).get('autolib', True):
        lib_root = posixpath.normpath(posixpath.join(directory, manifest.get('lib', {}).get('path', 'src/lib.rs')))
    target_roots = set()
    integ = integration_test_targets(sources, directory, manifest)
    for target in targets:
        if target['package'] != pkg:
            continue
        if target['target_kind'] == 'lib':
            if lib_root:
                target_roots.add(lib_root)
        elif target['target_name'] in integ:
            target_roots.add(integ[target['target_name']][0])
        else:
            return False
    if path == lib_root or path in target_roots:
        return False
    pkg_prefix = directory + '/'
    pkg_sources = [p for p in sources if p.startswith(pkg_prefix) and p.endswith('.rs')]
    # Trace backwards from (current_path, allow_test_build).
    queue = [(path, False), *((path, True) for _ in (1,) if target_roots)]
    seen = set(queue)
    while queue:
        cur, test_build = queue.pop()
        if (not test_build and cur == lib_root) or (test_build and cur in target_roots):
            return False
        cur_text = sources[cur].decode('utf-8', 'replace')
        cur_tokens, cur_closing = rust_source_inputs(cur_text, return_tokens=True)
        cur_vals = [v.removeprefix('r#') if k == 'identifier' else v for k, v, _ in cur_tokens]
        idx = 0
        cur_inactive = False
        while idx + 2 < len(cur_vals) and cur_vals[idx] == '#' and cur_vals[idx + 1] == '!' and cur_vals[idx + 2] == '[':
            end = cur_closing[idx + 2]
            if _scale_cfg_inactive(cur_tokens, idx + 3, end, test_build=test_build):
                cur_inactive = True
                break
            idx = end + 1
        if cur_inactive:
            continue
        cur_base = posixpath.basename(cur)
        cur_stem = posixpath.basename(posixpath.dirname(cur)) if cur_base == 'mod.rs' else cur_base.removesuffix('.rs')
        for parent in pkg_sources:
            if parent == cur:
                continue
            parent_text = sources[parent].decode('utf-8', 'replace')
            if cur_stem not in parent_text and cur_base not in parent_text:
                if 'include!' not in parent_text and 'cfg_attr' not in parent_text:
                    continue
            safe, parsed = _scale_module_edges(parent_text, cur_base, cur_stem)
            if not safe:
                return False
            ptokens, _, edges = parsed
            for cfgs in edges:
                if any(_scale_cfg_inactive(ptokens, s, e, test_build=test_build) for s, e in cfgs):
                    continue
                nxt = (parent, test_build)
                if nxt not in seen:
                    seen.add(nxt)
                    queue.append(nxt)
    return True


def scale_path_unrelated_to_targets(path, targets, comparisons, source_inputs):
    if not path.endswith('.rs') or not source_inputs:
        return False
    try:
        refs = [source_inputs.get(resolve_commit(ref), {}) for ref in {r for pair in comparisons for r in pair}]
        if not refs or not any(path in ref.get('sources', {}) for ref in refs):
            return False
        return all(_scale_path_unrelated_in_ref(path, targets, ref) for ref in refs)
    except (ValueError, UnicodeError, KeyError, TypeError, OSError, subprocess.SubprocessError):
        return False


def add_ordinary_scale_contract(config, plan, paths, path_affected, comparisons, source_inputs):
    contract = config.get('ordinary_scale_contract')
    if (contract is None or 'oasis7_required' not in plan['groups']
            or 'ordinary_fast_targets' in plan):
        return  # Existing exact fast targets did not run these integrations.
    targets = [target for target in contract['targets'] if target['package'] in plan['oasis7_required_packages']]
    if not targets:
        return
    owners = {target['package'] for target in targets}
    relevant = [path for path in paths if owners.intersection(path_affected.get(path, ()))]
    if (plan['scope'] == 'targeted'
            and ((not plan['test_policy_changed'] and not plan.get('fast_plan_exceptions'))
                 or (_has_unconditional_ordinary_test_policy(plan)
                     and plan.get('fast_plan_exceptions') in (
                         [_LEGACY_TEST_POLICY_EXCEPTION],
                         [REQUIRED_TIER_POLICY_EXCEPTION],
                     )))):
        effective_relevant = [
            path for path in relevant
            if not scale_path_unrelated_to_targets(path, targets, comparisons, source_inputs)
        ]
        if not effective_relevant:
            plan['reasons'].append('provably unrelated target/test-only changes keep scale matrices in full')
            return
        if scale_isolation_proven(contract, effective_relevant, comparisons, source_inputs):
            plan['reasons'].append('audited isolated function-body changes retain required cross-chunk contracts; scale matrices stay in full')
            return
    plan.update(risk_test_inventory_version=1, ordinary_risk_targets=targets)
    plan['reasons'].append('affected package-wide tests retain full scale contracts with exact targets and minimum cases')


def _ordinary_host_docker_wasm_fixture_needs(config, plan):
    """Return (needs_builtin, needs_preview) for policy/risk host-Docker WASM fixtures."""
    engine = _load_sibling_ci_engine()
    caps = _caps_of(config)
    risk_targets = plan.get('ordinary_risk_targets')
    if caps is None:
        policy_changed = (plan.get('test_policy_changed') is not False
                          and not _policy_stays_in_required_tier(plan))
        has_risk = risk_targets is not None
        return (policy_changed or has_risk, policy_changed or has_risk)
    builtin_owners = engine.derive_fixture_owner_packages(caps, 'builtin_test_modules')
    preview_owners = engine.derive_fixture_owner_packages(caps, 'provider_preview_wasm')
    selected_ord_set = set(plan.get('oasis7_required_packages') or ())
    if plan.get('test_policy_changed') is False or _policy_stays_in_required_tier(plan):
        policy_needs_builtin = False
        policy_needs_preview = False
    elif plan.get('test_policy_changed') is True:
        policy_needs_builtin = bool(builtin_owners & selected_ord_set)
        policy_needs_preview = bool(preview_owners & selected_ord_set)
    else:
        policy_needs_builtin = True
        policy_needs_preview = True
    if risk_targets is None:
        risk_needs_builtin = False
        risk_needs_preview = False
    elif not isinstance(risk_targets, list):
        risk_needs_builtin = True
        risk_needs_preview = True
    else:
        risk_needs_builtin = any(
            not isinstance(t, dict) or t.get('target_kind') != 'test'
            for t in risk_targets
        )
        risk_needs_preview = any(
            not isinstance(t, dict)
            or t.get('target_kind') != 'test'
            or t.get('package') in preview_owners
            for t in risk_targets
        )
    return (policy_needs_builtin or risk_needs_builtin,
            policy_needs_preview or risk_needs_preview)


def complete_ordinary_partitions(config, plan):
    if (type(config.get('contract_job_consolidation_version')) is int
            and config['contract_job_consolidation_version'] in CONTRACT_JOB_CONSOLIDATION_VERSIONS
            and plan.get('fast_plan_version') == FAST_PLAN_VERSION):
        plan['contract_job_consolidation_version'] = config['contract_job_consolidation_version']
        if config.get('command_center_offline_version') == COMMAND_CENTER_OFFLINE_VERSION:
            plan['command_center_offline_version'] = COMMAND_CENTER_OFFLINE_VERSION
    if (config.get('native_domain_consolidation_version') == NATIVE_DOMAIN_CONSOLIDATION_VERSION
            and plan.get('fast_plan_version') == FAST_PLAN_VERSION):
        plan['native_domain_consolidation_version'] = NATIVE_DOMAIN_CONSOLIDATION_VERSION
    # The unchanged producer already supplies both default snapshots and the
    # runtime/component libraries. Actual nonempty inventories remain checked
    # at build and consumption; smaller policy migrations keep the all owner.
    policy_req = config.get('targeted_policy_required_packages') or _TARGETED_POLICY_REQUIRED_PACKAGES
    host_pkgs = policy_req.get('runtime_host_packages', ())
    anchor_pkgs = policy_req.get('anchor_packages', ())
    viewer_pkg = policy_req.get('viewer_runtime_package')
    targeted_policy = (
        plan['scope'] == 'targeted'
        and plan.get('execution_profile') in ('pr-fast', 'main-fast')
        and plan.get('test_policy_changed') is True
        and not {'fast_execution_version', 'ordinary_partition_version',
                 'ordinary_fast_targets', 'ordinary_full_fast_targets'}.intersection(plan)
        and isinstance(plan.get('oasis7_required_packages'), list)
        and bool(host_pkgs) and bool(anchor_pkgs) and bool(viewer_pkg)
        and any(pkg in plan['oasis7_required_packages'] for pkg in host_pkgs)
        and all(package in plan['oasis7_required_packages'] for package in (*anchor_pkgs, viewer_pkg))
    )
    universal_v2 = (
        config.get('ordinary_universal_sharding_version') == ORDINARY_UNIVERSAL_SHARDING_VERSION
        and config.get('ordinary_artifact_delivery_version') == 2
        and 'ordinary_harness_costs' in config
        and plan['scope'] in ('targeted', 'full')
        and plan.get('execution_profile') in ('pr-fast', 'main-fast')
        and type(plan.get('test_policy_changed')) is bool
        and 'ordinary_fast_targets' not in plan
        and 'ordinary_full_fast_targets' not in plan
        and isinstance(plan.get('oasis7_required_packages'), list)
        and _ordinary_packages_support_universal_v2(config, set(plan['oasis7_required_packages']))
        and tested_source_supports_capability(
            plan, 'ordinary_universal_sharding_version', ORDINARY_UNIVERSAL_SHARDING_VERSION)
    )
    caps = _effective_caps(config)
    v2_anchors = (_load_sibling_ci_engine().derive_universal_v2_anchors(caps)
                  if caps is not None else frozenset())
    if (config.get('ordinary_artifact_partition_version') in (1, 2)
        and 'oasis7_required' in plan['groups']
        and plan.get('ordinary_execution') != 'inline'):
        if (config.get('ordinary_artifact_partition_version') == 2
                and ((
                    (plan['scope'] == 'targeted' or (
                        plan['scope'] == 'full' and config.get('ordinary_artifact_delivery_version') == 2))
                    and plan.get('execution_profile') in ('pr-fast', 'main-fast')
                    and plan.get('test_policy_changed') is False
                    and 'ordinary_fast_targets' not in plan and 'ordinary_full_fast_targets' not in plan
                    and bool(v2_anchors.intersection(plan.get('oasis7_required_packages', ())))
                ) or universal_v2)):
            # The original producer and every target/feature remain unchanged.
            plan['ordinary_artifact_partition_version'] = 2
            if 'ordinary_harness_costs' in config:
                plan['ordinary_harness_costs'] = config['ordinary_harness_costs']
            if universal_v2:
                plan['ordinary_universal_sharding_version'] = ORDINARY_UNIVERSAL_SHARDING_VERSION
            if (config.get('ordinary_dynamic_partition_version') == ORDINARY_DYNAMIC_PARTITION_VERSION
                    and plan['scope'] == 'targeted'
                    and (plan.get('test_policy_changed') is False or _policy_stays_in_required_tier(plan))
                    and 'ordinary_harness_costs' in plan
                    and tested_source_supports_capability(plan, 'ordinary_dynamic_partition_version',
                                                          ORDINARY_DYNAMIC_PARTITION_VERSION)):
                candidate_partitions = targeted_ordinary_artifact_partitions(
                    plan | {'ordinary_dynamic_partition_version': ORDINARY_DYNAMIC_PARTITION_VERSION}, config)
                if candidate_partitions != list(TARGETED_ORDINARY_ARTIFACT_PARTITIONS):
                    plan['ordinary_dynamic_partition_version'] = ORDINARY_DYNAMIC_PARTITION_VERSION
            plan['ordinary_partitions'] = targeted_ordinary_artifact_partitions(plan, config)
        elif plan['scope'] in ('full', 'explicit-full') or targeted_policy:
            plan.update(ordinary_artifact_partition_version=1,
                        ordinary_partitions=list(ORDINARY_ARTIFACT_PARTITIONS))
    if (config.get('ordinary_artifact_delivery_version') in (1, 2)
            and plan.get('ordinary_artifact_partition_version') == 1):
        plan['ordinary_artifact_delivery_version'] = 1
    elif (config.get('ordinary_artifact_delivery_version') == 2
            and plan.get('ordinary_artifact_partition_version') == 2):
        plan['ordinary_artifact_delivery_version'] = 2
    if (type(config.get('ordinary_main_fast_cache_writer_version')) is int
            and config['ordinary_main_fast_cache_writer_version'] == ORDINARY_MAIN_FAST_CACHE_WRITER_VERSION
            and plan.get('execution_profile') == 'main-fast' and plan['scope'] == 'full'
            and plan.get('test_policy_changed') is False
            and not any(_ordinary_host_docker_wasm_fixture_needs(config, plan))
            and 'oasis7_required' in plan['groups']
            and plan.get('ordinary_artifact_partition_version') in (1, 2)
            and 'fast_execution_version' not in plan and plan.get('ordinary_execution') != 'inline'):
        # This opts the complete producer into cache admission, never into a
        # different build or test selection. Event/source trust stays in the DAG.
        # Plans with test_policy_changed or fixture-requiring ordinary_risk_targets
        # need host-Docker WASM fixtures, which only the candidate build + deferred
        # fixture job can satisfy (oasis7-test-build-trusted runs without Docker).
        plan['ordinary_main_fast_cache_writer_version'] = ORDINARY_MAIN_FAST_CACHE_WRITER_VERSION
    if config.get('workspace_support_partition_version') == 1 and 'workspace_support' in plan['groups']:
        plan.update(workspace_support_partition_version=1,
                    workspace_support_partitions=support_partitions(plan['workspace_support_profiles']))
        direct_ver = config.get('workspace_support_direct_gate_version')
        profile = plan.get('execution_profile')
        if (type(direct_ver) is int
                and direct_ver in WORKSPACE_SUPPORT_DIRECT_GATE_VERSIONS
                and plan.get('fast_plan_version') == FAST_PLAN_VERSION
                and plan.get('workspace_support_partitions') == ['other']):
            fast_eligible = (
                profile in ('pr-fast', 'main-fast')
                and (not workspace_support_requires_host(plan, config)
                     or workspace_support_selects_signer_image(plan, config))
            )
            v3_eligible = profile in ('pr-fast', 'main-fast', 'periodic-full', 'candidate-full')
            if (direct_ver == 3
                    and v3_eligible
                    and tested_source_supports_capability(plan, 'workspace_support_direct_gate_version', 3)):
                plan['workspace_support_direct_gate_version'] = 3
            elif fast_eligible:
                if direct_ver >= 2 and tested_source_supports_capability(plan, 'workspace_support_direct_gate_version', 2):
                    plan['workspace_support_direct_gate_version'] = 2
                elif tested_source_supports_capability(plan, 'workspace_support_direct_gate_version', 1):
                    plan['workspace_support_direct_gate_version'] = 1
    if (type(config.get('ordinary_controls_in_rust_baseline_version')) is int
            and config['ordinary_controls_in_rust_baseline_version'] == ORDINARY_CONTROLS_IN_RUST_BASELINE_VERSION
            and plan.get('fast_plan_version') == FAST_PLAN_VERSION
            and plan.get('ordinary_artifact_partition_version') in (1, 2)
            and 'fast_execution_version' not in plan
            and plan.get('ordinary_execution') != 'inline'
            and {'rust_baseline', 'oasis7_required'}.issubset(plan.get('groups', ()))
            and tested_source_supports_capability(plan, 'ordinary_controls_in_rust_baseline_version',
                                                  ORDINARY_CONTROLS_IN_RUST_BASELINE_VERSION)):
        plan.update(
            ordinary_controls_in_rust_baseline_version=ORDINARY_CONTROLS_IN_RUST_BASELINE_VERSION,
            ordinary_clippy_group='rust_baseline',
            ordinary_wasm_group='rust_baseline',
            ordinary_partitions=[partition for partition in plan['ordinary_partitions']
                                 if partition != 'controls'],
        )


def _tested_supports_optional_repo_capability(plan, field, expected_version):
    tested, policy = plan.get('tested_sha'), plan.get('policy_sha')
    if not tested or not policy or tested == policy:
        return True
    try:
        policy_tracked = bool(git('ls-tree', policy, '--', 'scripts/ci-required-scope.json').strip())
        tested_tracked = bool(git('ls-tree', tested, '--', 'scripts/ci-required-scope.json').strip())
    except subprocess.CalledProcessError:
        policy_tracked = True
        tested_tracked = True
    if not policy_tracked and not tested_tracked:
        return True
    return tested_source_supports_capability(plan, field, expected_version)


def tested_source_supports_capability(plan, field, expected_version):
    tested, policy = plan.get('tested_sha'), plan.get('policy_sha')
    if not tested or not policy or tested == policy:
        return True
    try:
        source_config = json.loads(git('show', f'{tested}:scripts/ci-required-scope.json'))
    except (subprocess.CalledProcessError, ValueError, UnicodeError) as error:
        raise ValueError(f'cannot read tested protocol configuration for {field}') from error
    if not isinstance(source_config, dict):
        raise ValueError(f'invalid tested protocol configuration for {field}')
    if field not in source_config:
        return False
    actual = source_config[field]
    if type(actual) is not int or actual < 1:
        raise ValueError(f'invalid tested capability: {field}')
    if actual < expected_version:
        return False
    if actual != expected_version and not (
            field == 'workspace_support_direct_gate_version'
            and actual in WORKSPACE_SUPPORT_DIRECT_GATE_VERSIONS):
        raise ValueError(f'invalid tested capability: {field}')
    return True


WORKSPACE_SUPPORT_HOST_PROFILES = _load_sibling_ci_engine().derive_support_host_profiles(_DEFAULT_CAPS or {})


def workspace_support_requires_host(plan, config=None):
    """Keep non-root native contracts and the full-profile fallback."""
    if plan.get('scope') == 'full' or plan.get('unregistered_candidate_packages'):
        return True
    contract = plan.get('workspace_support_execution_contract')
    if isinstance(contract, dict) and isinstance(contract.get('host_profiles'), list):
        return bool(contract['host_profiles'])
    if _effective_caps(config) is None:
        return bool(plan.get('workspace_support_profiles'))
    return bool(_support_host_profiles(config).intersection(plan.get('workspace_support_profiles', ())))


def workspace_support_selects_signer_image(plan, config=None):
    """Replace the host provisioner only for the supported signer profile combinations."""
    profile_sets = (
        (config.get('workspace_support_signer_image_profile_sets') if isinstance(config, dict) else None)
        or _DEFAULT_SCOPE_CONFIG.get('workspace_support_signer_image_profile_sets', ())
    )
    return (plan.get('scope') == 'targeted'
            and plan.get('test_policy_changed') is False
            and type(plan.get('workspace_support_profile_version')) is int
            and plan['workspace_support_profile_version'] == 1
            and plan.get('workspace_support_profiles') in tuple(profile_sets))


def support_partitions(profiles):
    return ['other'] if profiles else []


def fleet_health_subcontracts(config, chosen, affected, path_rules, *, full=False, additions=()):
    """Select exact fleet-health host OSes and subcontracts; unmapped or full inputs keep the full matrix."""
    if config.get('fleet_health_subcontracts_version') != FLEET_HEALTH_SUBCONTRACTS_VERSION:
        return {}
    consolidated_rollout = (
        config.get('contract_job_consolidation_version') in CONTRACT_JOB_CONSOLIDATION_VERSIONS
        and config.get('group_jobs', {}).get('windows_rollout') == 'fleet-health'
        and 'windows_rollout' in chosen
    )
    subcontract_pkgs = config.get('fleet_health_subcontract_packages') or _DEFAULT_SCOPE_CONFIG.get('fleet_health_subcontract_packages', {})
    hosted_pkgs = set(subcontract_pkgs.get('hosted_access', ()))
    signer_pkgs = set(subcontract_pkgs.get('macos_signer', ())) or set(FLEET_HEALTH_SIGNER_PACKAGES)
    checks = set()
    unmapped = False
    if 'fleet_health' in chosen:
        if hosted_pkgs.intersection(affected):
            checks.add('hosted_access')
        if signer_pkgs.intersection(affected):
            checks.add('macos_signer')
        if any('fleet_health' in config['package_groups'].get(package, ())
               and package not in hosted_pkgs for package in affected):
            unmapped = True
        for path, rule_groups in path_rules.items():
            if 'fleet_health' not in rule_groups:
                continue
            path_checks = {
                check for check, patterns in FLEET_HEALTH_PATH_SUBCONTRACTS.items()
                if any(fnmatch.fnmatchcase(path, pattern) for pattern in patterns)
            }
            if path_checks:
                checks.update(path_checks)
            else:
                unmapped = True
        if full or 'fleet_health' in additions or unmapped or not checks:
            checks = set(FLEET_HEALTH_CHECKS)
    oses = {os_name for check in checks for os_name in FLEET_HEALTH_CHECK_OSES[check]}
    if consolidated_rollout:
        oses.add('windows-2022')
    return {
        'fleet_health_subcontracts_version': FLEET_HEALTH_SUBCONTRACTS_VERSION,
        'fleet_health_checks': [check for check in FLEET_HEALTH_CHECKS if check in checks],
        'fleet_health_oses': [os_name for os_name in FLEET_HEALTH_OSES if os_name in oses],
    }


def _policy_path_owner_packages(paths, known_packages, feature_owners=None):
    if not isinstance(paths, list) or not paths:
        return None
    owners = set()
    for path in paths:
        if not isinstance(path, str) or not path or path.startswith('/') or '\\' in path:
            return None
        parts = path.split('/')
        if any(part in ('', '.', '..') for part in parts):
            return None
        if feature_owners is not None:
            found = set(feature_owners.get(path) or ())
            if not found:
                return None
            owners.update(found)
        elif len(parts) >= 2 and parts[0] in ('crates', 'tools') and parts[1] in known_packages:
            owners.add(parts[1])
        elif parts[0] in ('src', 'tests', 'examples', 'benches') and 'oasis7' in known_packages:
            owners.add('oasis7')
        else:
            return None
    return owners


def materialize_execution_contracts(config, plan, *, policy_owner_packages=None):
    """Materialize ordinary & workspace_support execution contracts via sibling ci_engine."""
    engine = _load_sibling_ci_engine()
    caps = _caps_of(config)
    risk_targets = plan.get('ordinary_risk_targets')
    unregistered_added = bool(plan.get('unregistered_candidate_packages'))
    host_docker_target = ordinary_selects_host_docker_target(config, plan)
    if caps is not None:
        builtin_owners = engine.derive_fixture_owner_packages(caps, 'builtin_test_modules')
        preview_owners = engine.derive_fixture_owner_packages(caps, 'provider_preview_wasm')
        selected_ord_set = set(plan.get('oasis7_required_packages') or ())
        if plan.get('test_policy_changed') is False or _policy_stays_in_required_tier(plan):
            policy_needs_builtin = False
            policy_needs_preview = False
            policy_needs_docker_fixture = False
        elif plan.get('test_policy_changed') is True:
            # Workspace cargo build unifies <pkg>/test_tier_full transitively across
            # selected packages (e.g. oasis7_chain_runtime/client_cli/world_service/
            # ops_tools/provider_tools -> oasis7_runtime/test_tier_full). Fail closed
            # to every fixture owner present in selected_ord_set so Stage 3 never
            # under-declares deferred_host_docker_wasm_fixtures.
            policy_needs_builtin = bool(builtin_owners & selected_ord_set)
            policy_needs_preview = bool(preview_owners & selected_ord_set)
            policy_needs_docker_fixture = policy_needs_builtin or policy_needs_preview
        else:
            policy_needs_builtin = True
            policy_needs_preview = True
            policy_needs_docker_fixture = True
        if risk_targets is None:
            risk_needs_builtin = False
            risk_needs_preview = False
        elif not isinstance(risk_targets, list):
            risk_needs_builtin = True
            risk_needs_preview = True
        else:
            risk_needs_builtin = any(
                not isinstance(t, dict) or t.get('target_kind') != 'test'
                for t in risk_targets
            )
            risk_needs_preview = any(
                not isinstance(t, dict)
                or t.get('target_kind') != 'test'
                or t.get('package') in preview_owners
                for t in risk_targets
            )
        risk_needs_docker_fixture = risk_needs_builtin or risk_needs_preview
        base_fast_eligible = (
            not unregistered_added
            and type(plan.get('fast_plan_version')) is int and plan['fast_plan_version'] == 1
            and plan.get('execution_profile') in ('pr-fast', 'main-fast')
            and plan.get('scope') != 'explicit-full'
            and 'ordinary_full_fast_targets' not in plan
        )
        inline_build_eligible = (
            base_fast_eligible
            and not policy_needs_docker_fixture
            and not risk_needs_docker_fixture
        )
        can_defer_docker_fixtures = (
            base_fast_eligible
            and plan.get('ordinary_execution') != 'inline'
            and plan.get('ordinary_artifact_delivery_version') in (1, 2)
        )
        build_eligible = inline_build_eligible or can_defer_docker_fixtures
        engine_eligible = inline_build_eligible and not host_docker_target
        if 'oasis7_required_packages' in config and set(engine.derive_ordinary_packages(caps)) != set(config['oasis7_required_packages']):
            raise ValueError('package_capabilities ordinary_package mismatch with oasis7_required_packages')
        if 'oasis7_required_wasm_packages' in config and set(engine.derive_required_wasm_packages(caps)) != set(config['oasis7_required_wasm_packages']):
            raise ValueError('package_capabilities required_wasm_build mismatch with oasis7_required_wasm_packages')
        support_map = engine.derive_support_profiles(caps)
        dedicated_inline = engine.derive_inline_dedicated_packages(caps)
        logical_aliases = engine.derive_logical_harness_aliases(caps)
    else:
        policy_needs_builtin = False
        policy_needs_preview = False
        risk_needs_builtin = False
        risk_needs_preview = False
        build_eligible = (
            not unregistered_added
            and type(plan.get('fast_plan_version')) is int and plan['fast_plan_version'] == 1
            and plan.get('execution_profile') in ('pr-fast', 'main-fast')
            and (plan.get('test_policy_changed') is False or _policy_stays_in_required_tier(plan))
            and plan.get('scope') != 'explicit-full'
            and 'ordinary_full_fast_targets' not in plan
            and risk_targets is None
        )
        inline_build_eligible = build_eligible
        engine_eligible = build_eligible and not host_docker_target
        eff_caps = _effective_caps(config)
        sup_profiles = _support_profiles(config)
        host_set = (_support_host_profiles(config) if eff_caps is not None
                    else frozenset(sup_profiles) | frozenset(plan.get('workspace_support_profiles', ())))
        support_map = {p: {'package': p, 'profile_id': p, 'partition': 'other',
                           'requires_host_runner': p in host_set,
                           'extra_features': [], 'wasm_compile_feature_sets': []}
                       for p in sup_profiles}
        dedicated_inline = _inline_partition_packages(config)
        logical_aliases = {}

    mode = ('inline' if plan.get('ordinary_execution') == 'inline'
            else ('artifact-v2' if plan.get('ordinary_artifact_partition_version') == 2 else 'artifact-v1'))
    supports_v2 = bool(plan.get('ordinary_universal_sharding_version') == 1
                       and plan.get('ordinary_artifact_partition_version') == 2)
    selected_ord = sorted(plan.get('oasis7_required_packages', ()))
    if 'ordinary_partitions' in plan:
        partitions = list(plan['ordinary_partitions'])
        if caps is not None and mode == 'inline':
            fast_pkgs = [t['package'] for t in plan.get('ordinary_fast_targets', ()) if isinstance(t, dict) and 'package' in t]
            if list(engine.compute_inline_partitions(fast_pkgs, dedicated_inline)) != partitions:
                raise ValueError('ordinary inline partitions mismatch between engine and legacy reference')
    else:
        partitions = ['all']
    if 'ordinary_artifact_partition_version' in plan and 'ordinary_partitions' in plan:
        # Reuse the trusted scheduler decision, not a second budget calculation.
        art_partitions = list(partitions)
    elif 'ordinary_artifact_partitions' in plan:
        art_partitions = list(plan['ordinary_artifact_partitions'])
    elif selected_ord and mode in ('artifact-v1', 'artifact-v2'):
        eff_plan = (plan | {'ordinary_harness_costs': config['ordinary_harness_costs']}
                    if 'ordinary_harness_costs' not in plan and isinstance(config.get('ordinary_harness_costs'), dict)
                    else plan)
        base_parts = ORDINARY_ARTIFACT_PARTITIONS if mode == 'artifact-v1' else targeted_ordinary_artifact_partitions(eff_plan, config)
        art_partitions = [p for p in base_parts if p != 'controls' or plan.get('ordinary_controls_in_rust_baseline_version') != 1]
    else:
        art_partitions = []
    native_art_partitions = [p for p in art_partitions if p.startswith('native-')]
    # Stage 3 stays containerized via deferred WASM fixtures (build_eligible=True),
    # while Stage 4 shards need host Docker whenever inline_build_eligible is False
    # because sharded oasis7_runtime --lib test_tier_full tests materialize builtin
    # WASM modules beyond the 5 prebuilt builtin_test_modules via
    # build-builtin-wasm-modules.sh --mode canonical-docker.
    if not inline_build_eligible:
        host_docker_partitions = native_art_partitions
    elif host_docker_target and native_art_partitions:
        host_docker_partitions = ['native-0' if 'native-0' in native_art_partitions else native_art_partitions[0]]
    else:
        host_docker_partitions = []
    req_fixtures = sorted({
        fx for pkg in selected_ord
        for fx in ((caps or {}).get(pkg, {}).get('host_docker_wasm_fixtures') or ())
    }) if (not engine_eligible or plan.get('scope') in ('full', 'explicit-full')
           or (plan.get('test_policy_changed') and not _policy_stays_in_required_tier(plan))) else []
    if caps is not None and build_eligible and not inline_build_eligible:
        needed_deferred = set()
        if policy_needs_builtin or risk_needs_builtin:
            needed_deferred.add('builtin_test_modules')
        if policy_needs_preview or risk_needs_preview:
            needed_deferred.add('provider_preview_wasm')
        deferred_fixtures = sorted(needed_deferred & set(req_fixtures))
    else:
        deferred_fixtures = []
    delegated_clippy = (
        sorted(f'{p}:{k}:{n}' for p, k, n in distfs_clippy_targets(config))
        if plan.get('distfs_clippy_group') == 'rust_baseline' else []
    )
    plan['ordinary_execution_contract'] = {
        'version': (3 if 'ordinary_default_production_binary' in plan
                    else 2 if 'ordinary_production_binary' in plan else 1),
        'mode': mode, 'supports_universal_v2': supports_v2,
        'candidate_container_eligible': engine_eligible,
        'build_container_eligible': build_eligible,
        'host_docker_partitions': host_docker_partitions,
        'selected_packages': selected_ord,
        'artifact_partitions': art_partitions,
        'partitions': partitions, 'logical_harness_aliases': logical_aliases,
        'required_wasm_packages': sorted(plan.get('oasis7_required_wasm_packages', ())),
        'required_host_docker_wasm_fixtures': req_fixtures,
        'deferred_host_docker_wasm_fixtures': deferred_fixtures,
        'deferred_cases': dict(sorted((plan.get('formal_deferred_ordinary_cases') or {}).items())),
        'delegated_clippy': delegated_clippy,
    }

    selected_support = sorted(plan.get('workspace_support_profiles', ()))
    if selected_support and set(selected_support) <= set(support_map):
        sp_part = engine.compute_support_partitions(selected_support, support_map)
    else:
        host_set = (_support_host_profiles(config) if _effective_caps(config) is not None
                    else frozenset(selected_support))
        sp_part = {
            'partitions': {'custody': [], 'other': list(selected_support)},
            'host_profiles': [p for p in selected_support if p in host_set],
            'image_profiles': [p for p in selected_support if p not in host_set],
        }
    plan['workspace_support_execution_contract'] = {
        'version': 1, 'selected_profiles': selected_support,
        'partitions': sp_part['partitions'], 'host_profiles': sp_part['host_profiles'],
        'image_profiles': sp_part['image_profiles'],
        'expanded_targets_by_profile': {p: [] for p in selected_support},
        'complete_features_by_profile': {p: list(support_map[p]['extra_features']) for p in selected_support if p in support_map},
        'wasm_compile_checks': {p: list(support_map[p]['wasm_compile_feature_sets'])
                                for p in selected_support if p in support_map and support_map[p]['wasm_compile_feature_sets']},
    }
    return plan


def full_plan(config, profile, source_head, test_head=None, policy_ref=None, formal_inventory=None):
    """Expand the trusted full inventory, independently of a commit diff."""
    validate_config(config)
    if profile not in ('periodic-full', 'candidate-full'):
        raise ValueError('not a full execution profile')
    if config.get('fast_scope_version') != FAST_PLAN_VERSION:
        raise ValueError('full profiles require a trusted versioned inventory')
    source = resolve_commit(source_head)
    tested = resolve_commit(test_head or source_head)
    policy = resolve_commit(policy_ref or source_head)
    groups = sorted(config['groups'])
    suites = list(FORMAL_SUITES) if 'formal_process' in groups else []
    plan = {
        'scope': 'explicit-full', 'groups': groups,
        'resources': sorted({resource for group in groups for resource in config['resources'][group]}),
        'architecture': {'version': 1, 'mode': 'full', 'packages': [],
                         'base': policy, 'source': source, 'tested': tested},
        'workspace_support_profile_version': 1, 'workspace_support_profiles': sorted(_support_profiles(config)),
        'execution_profile': profile, 'fast_plan_version': FAST_PLAN_VERSION,
        'check_inventory_version': CHECK_INVENTORY_VERSION,
        'source_sha': source, 'tested_sha': tested, 'policy_sha': policy,
        'oasis7_required_packages': sorted(_ordinary_packages(config)),
        'oasis7_required_wasm_packages': sorted(_required_wasm_packages(config)),
        'formal_suites': sorted(suites), 'formal_shards': formal_shards(suites, formal_inventory),
        'command_center_package': True, 'test_policy_changed': False, 'test_policy_paths': [],
        'fast_plan_exceptions': [], 'reasons': ['complete trusted inventory; no changed-files filter'],
    }
    if config.get('fast_test_inventory_version') == FAST_TEST_INVENTORY_VERSION:
        plan['full_fast_test_inventory_version'] = FAST_TEST_INVENTORY_VERSION
        plan['ordinary_full_fast_targets'] = [config['ordinary_fast_targets'][key]
                                               for key in sorted(config['ordinary_fast_targets'])]
        if config.get('ordinary_case_prefix_contract_version') == 1:
            plan['ordinary_case_prefix_contract_version'] = 1
    plan.update(python_control_plan(config))
    plan.update(fleet_health_subcontracts(config, set(groups), set(), {}, full=True))
    if config.get('formal_full_profiles_only_version') == 1:
        plan['formal_full_profiles_only_version'] = 1
        plan['formal_deferred_ordinary_cases'] = {}
    complete_ordinary_partitions(config, plan)
    postgres_execution_proof(config, plan)
    return materialize_execution_contracts(config, plan)


def _record_ref_graph_inputs(config, ref_oid, graph, sources, ord_pkg_set,
                             feature_manifests, test_target_roots, source_inputs):
    feature_manifests[ref_oid] = {
        package: manifest.get('features', {})
        for package, (_, manifest) in graph[0].items()}
    integration_targets = {package: integration_test_targets(sources, directory, manifest)
                           for package, (directory, manifest) in graph[0].items()}
    industry_target = config.get('distfs_industry_target') or _DEFAULT_SCOPE_CONFIG.get('distfs_industry_target', {})
    industry_pkg = industry_target.get('package')
    industry_name = industry_target.get('target_name')
    pixel_pkg = config.get('pixel_platform_package') or _PIXEL_PLATFORM_PACKAGE
    native_default_pkgs = (
        set(config.get('native_default_test_packages', ())) or set(NATIVE_DEFAULT_TEST_PACKAGES)
    )
    test_target_roots[ref_oid] = {
        path for path in sources for package, (directory, manifest) in graph[0].items()
        if known_test_target_root(path, directory, manifest, integration_targets[package])
        and (package in ord_pkg_set
             or (industry_pkg and package == industry_pkg
                 and 'distfs' in config['package_groups'].get(package, ()) and any(
                 name == industry_name and path == root
                 and posixpath.relpath(path, directory or '.') == f'tests/{industry_name}.rs'
                 and declaration.get('test', True) and declaration.get('harness', True)
                 and not declaration.get('required-features')
                 for name, (root, declaration) in integration_targets[package].items()))
             or (set(config['package_groups'].get(package, ()))
                 & ({'consensus', 'distfs', 'node', 'net'}
                    | ({pixel_pkg} if pixel_pkg and package == pixel_pkg else set()))
                 and posixpath.relpath(path, directory or '.')
                 == manifest.get('lib', {}).get('path', 'src/lib.rs')))}
    source_inputs[ref_oid] = {
        'sources': sources,
        'reverse': graph[1],
        'directories': {package: directory for package, (directory, _) in graph[0].items()},
        'manifests': {package: manifest for package, (_, manifest) in graph[0].items()},
        'default_features': {package: default_feature_closure(manifest)
                             for package, (_, manifest) in graph[0].items()
                             if package in ord_pkg_set
                             or package in native_default_pkgs
                             or (pixel_pkg and package == pixel_pkg)},
        'library_readers': graph[2].get('__library_readers__', {}),
        'includes': graph[2].get('__rust_include_targets__', ()),
        'unresolved_includes': graph[2].get('__unresolved_rust_include_owners__', ()),
        'uncertain_modules': graph[2].get('__uncertain_module_sources__', ()),
        'data_readers': graph[2].get('__rust_data_readers__', {}),
        'private_test_data_readers': graph[2].get('__private_test_data_readers__', {}),
        'unresolved_data_readers': graph[2].get('__unresolved_rust_data_readers__', ()),
        'host_execution_inputs': graph[2].get('__host_execution_inputs__', ()),
        'opaque_test_modules': graph[2].get('__opaque_test_module_sources__', ()),
        'trusted_generated_producers': graph[2].get('__trusted_generated_producers__', ()),
        'symlink_sources': graph[2].get('__symlink_sources__', ()),
        'private_test_input_inventory': graph[2].get('__private_test_input_inventory__', False),
        'all_cargo_dirs': graph[2].get('__all_cargo_manifest_dirs__', ()),
    }


def _widened_main_fast_vendor_steps(base, policy_ref, source, tested, *, max_commits=256, repo=None):
    if _LOCAL_INPUT_TREES.get() or policy_ref is None:
        return None
    try:
        base_oid = resolve_commit(base)
        policy_oid = resolve_commit(policy_ref)
        source_oid = resolve_commit(source)
        tested_oid = resolve_commit(tested or source)
    except (OSError, subprocess.CalledProcessError, ValueError):
        return None
    if tested_oid != source_oid or base_oid == policy_oid or base_oid == source_oid:
        return None
    try:
        first_parents = git(
            'rev-list', '--first-parent', f'--max-count={max_commits + 1}', source_oid, repo=repo
        ).decode('ascii', 'replace').splitlines()
    except (OSError, subprocess.CalledProcessError):
        return None
    if not first_parents or first_parents[0] != source_oid or base_oid not in first_parents[1:]:
        return None
    chain = list(reversed(first_parents[:first_parents.index(base_oid) + 1]))
    if policy_oid not in chain[1:]:
        return None
    policy_idx = chain.index(policy_oid)
    try:
        probe = subprocess.run(
            ['git', *(['-C', str(repo)] if repo is not None else []),
             'cat-file', '--batch-check=%(objecttype) %(objectname)'],
            input=''.join(f'{oid}:vendor\n' for oid in chain).encode('ascii'),
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, check=True,
        ).stdout.decode('ascii', 'replace').splitlines()
    except (OSError, subprocess.CalledProcessError):
        return None
    if len(probe) != len(chain):
        return None
    vendor_trees = [None if line.endswith(' missing') else line for line in probe]
    steps = []
    # Only merged historical steps in base..policy_ref are split at their C^1 anchor.
    for idx in range(1, policy_idx + 1):
        if vendor_trees[idx - 1] != vendor_trees[idx]:
            prev_oid, curr_oid = chain[idx - 1], chain[idx]
            steps.append((prev_oid, curr_oid, prev_oid, True))
    # Never split commits past policy_ref: evaluate policy_ref..source as one atomic untrusted range.
    if policy_idx < len(chain) - 1 and any(tree != vendor_trees[policy_idx] for tree in vendor_trees[policy_idx + 1:]):
        steps.append((policy_oid, source_oid, policy_oid, False))
    return base_oid, policy_oid, source_oid, steps


def _manifest_targets_reference_vendor(manifest, *, is_root=False):
    if not isinstance(manifest, dict):
        return True
    if is_root:
        members = manifest.get('workspace', {}).get('members', ())
        if not isinstance(members, list) or any(
                not isinstance(m, str) or 'vendor' in m.replace('\\', '/').split('/')
                for m in members):
            return True
    pkg = manifest.get('package')
    if isinstance(pkg, dict) and isinstance(pkg.get('build'), str):
        if 'vendor' in pkg['build'].replace('\\', '/').split('/'):
            return True
    lib = manifest.get('lib')
    if isinstance(lib, dict) and isinstance(lib.get('path'), str):
        if 'vendor' in lib['path'].replace('\\', '/').split('/'):
            return True
    for section in ('bin', 'test', 'example', 'bench'):
        entries = manifest.get(section, ())
        if isinstance(entries, list):
            for entry in entries:
                if isinstance(entry, dict) and isinstance(entry.get('path'), str):
                    if 'vendor' in entry['path'].replace('\\', '/').split('/'):
                        return True
    return False


def _rs_blob_may_mount_vendor(raw, *, check_intermediate_uncertainty=False):
    if b'vendor/' in raw or b'vendor\\' in raw:
        return True
    needs_parse = (
        ((b'path' in raw or b'include' in raw) and (b'\\x' in raw or b'\\u' in raw))
        or (check_intermediate_uncertainty and (b'include!' in raw or b'include !' in raw))
    )
    if not needs_parse:
        return False
    try:
        literals, calls, uncertain = rust_source_inputs(raw.decode('utf-8'), with_module_paths=True)[:3]
    except (UnicodeDecodeError, ValueError):
        return True
    if check_intermediate_uncertainty and uncertain:
        return True
    if any('vendor/' in lit or 'vendor\\' in lit for lit in literals):
        return True
    for call in calls:
        call_path = call.get('path') or ''
        if 'vendor/' in call_path or 'vendor\\' in call_path:
            return True
        if check_intermediate_uncertainty and call.get('macro') == 'include' and call.get('kind') == 'unknown':
            return True
    return False


def _can_use_isolated_vendor_step_graphs(base_oid, source_oid, full_source_inputs, *, repo=None):
    if not full_source_inputs or base_oid not in full_source_inputs or source_oid not in full_source_inputs:
        return False
    for oid in (base_oid, source_oid):
        info = full_source_inputs[oid]
        if (info.get('uncertain_modules')
                or info.get('symlink_sources')
                or '' in info.get('directories', {}).values()
                or any(p == 'vendor' or p.startswith('vendor/') for p in info.get('includes', ()))):
            return False
        dirs = info.get('directories', {})
        for pkg, manifest in info.get('manifests', {}).items():
            pkg_dir = dirs.get(pkg, '')
            if not pkg_dir.startswith('vendor/') and _manifest_targets_reference_vendor(manifest):
                return False
        for path, raw in info.get('sources', {}).items():
            if not path.startswith('vendor/') and _rs_blob_may_mount_vendor(raw):
                return False
    try:
        raw_log = git(
            'log', '--first-parent', '--raw', '--no-abbrev', '-z', '--format=',
            f'{base_oid}..{source_oid}', '--', '*.rs', 'Cargo.toml', '*/Cargo.toml',
            ':(exclude)vendor/**', repo=repo,
        )
        tokens = raw_log.split(b'\0')
        rs_oids, toml_oids = set(), set()
        idx = 0
        while idx < len(tokens):
            token = tokens[idx]
            idx += 1
            if not token:
                continue
            if not token.startswith(b':'):
                return False
            parts = token[1:].split()
            if len(parts) != 5:
                return False
            old_mode, new_mode, old_oid, new_oid, status = parts
            if old_mode == b'120000' or new_mode == b'120000':
                return False
            if idx >= len(tokens):
                return False
            path1 = tokens[idx].decode('utf-8', 'surrogateescape')
            idx += 1
            path2 = path1
            if status.startswith((b'R', b'C')):
                if idx >= len(tokens):
                    return False
                path2 = tokens[idx].decode('utf-8', 'surrogateescape')
                idx += 1
            for oid, p in ((old_oid, path1), (new_oid, path2)):
                if set(oid) == {ord('0')}:
                    continue
                if p == 'Cargo.toml' or p.endswith('/Cargo.toml'):
                    toml_oids.add((oid, p == 'Cargo.toml'))
                else:
                    rs_oids.add(oid)
        cache = GitSourceCache(repo=repo)
        cache.load(rs_oids | {oid for oid, _ in toml_oids})
        for oid in rs_oids:
            if _rs_blob_may_mount_vendor(cache.blobs[oid], check_intermediate_uncertainty=True):
                return False
        for oid, is_root in toml_oids:
            manifest = tomllib.loads(cache.blobs[oid].decode('utf-8'))
            if _manifest_targets_reference_vendor(manifest, is_root=is_root):
                return False
    except (OSError, subprocess.CalledProcessError, UnicodeDecodeError, ValueError, KeyError, TypeError):
        return False
    return True


def _final_scoped_rustls_profiles(source_oid, *, repo=None):
    _require_scoped_rustls_workspace_profiles(source_oid, repo=repo)
    if not _scoped_rustls_fixtures_are_pinned(source_oid, repo=repo):
        return ()
    if not git('ls-tree', '-z', source_oid, '--', 'scripts/ci-tests.sh', repo=repo).startswith(b'100755 blob '):
        return ()
    driver_raw = _git_regular_blob_bytes(source_oid, 'scripts/ci-tests.sh', repo=repo)
    if not driver_raw:
        return ()
    driver_text = driver_raw.decode('utf-8')
    if (driver_text.count(_SCOPED_RUSTLS_ENTRY) != 1
            or not _driver_executes_vendor_manifest_tests(driver_text, _SCOPED_RUSTLS)):
        return ()
    checks_block = ''.join('  ' + line for line in _SCOPED_RUSTLS_CHECKS_DRIVER.splitlines(keepends=True))
    base_block = ''.join('  ' + line for line in _SCOPED_RUSTLS_DRIVER.splitlines(keepends=True))
    has_checks = driver_text.count(checks_block) == 1 and driver_text.count(base_block) == 0
    has_base = driver_text.count(base_block) == 1 and driver_text.count(checks_block) == 0
    if not (has_checks or has_base):
        return ()
    active_block = checks_block if has_checks else base_block
    if driver_text.find(active_block) < driver_text.find(_SCOPED_RUSTLS_ENTRY):
        return ()
    pin = _git_regular_blob_bytes(source_oid, _SCOPED_RUSTLS_PIN, repo=repo)
    if not pin or hashlib.sha256(pin).hexdigest() != _SCOPED_RUSTLS_PIN_SHA256:
        return ()
    inventory = _strict_json_object(pin)
    files = inventory.get('files_sha256')
    if not isinstance(files, dict) or inventory.get('crate_archive_sha256') != _SCOPED_RUSTLS_CRATE_SHA256:
        return ()
    for path in ('Cargo.toml', 'Cargo.lock', 'build.rs', 'src/test_macros.rs'):
        blob = _git_regular_blob_bytes(source_oid, f'{_SCOPED_RUSTLS}/{path}', repo=repo)
        if blob is None or hashlib.sha256(blob).hexdigest() != files.get(path):
            return ()
    profiles = [(True, _SCOPED_RUSTLS_UNIT_FEATURES), (False, _SCOPED_RUSTLS_RELEASE_FEATURES)]
    if has_checks:
        profiles.extend((False, features) for features in _SCOPED_RUSTLS_DEV_CHECK_FEATURES
                        if features != _SCOPED_RUSTLS_RELEASE_FEATURES)
    return profiles


def _verify_main_fast_final_vendor_harnesses(source_oid, touched_vendor_paths,
                                             bootstrapped_patch_dirs, required_rustls_profiles,
                                             *, has_scoped_vendor_groups):
    touched_scoped = any(
        p == prefix or p.startswith(prefix + '/')
        for p in touched_vendor_paths
        for prefix in (_SCOPED_RUSTLS, _SCOPED_H2, _PRISTINE_RING)
    )
    if touched_scoped and not has_scoped_vendor_groups:
        raise ScopedVendorTopologyError('scoped vendor changes require rust_baseline and oasis7_required selection')
    if (any(p == _SCOPED_RUSTLS or p.startswith(_SCOPED_RUSTLS + '/') for p in touched_vendor_paths)
            and _git_regular_blob_bytes(source_oid, f'{_SCOPED_RUSTLS}/Cargo.toml') is not None):
        final_profiles = _final_scoped_rustls_profiles(source_oid)
        if not final_profiles or not set(required_rustls_profiles).issubset(final_profiles):
            sample = next((p for p in touched_vendor_paths if p.startswith(_SCOPED_RUSTLS + '/src/')),
                          f'{_SCOPED_RUSTLS}/src/lib.rs')
            raise TestPolicyError('scoped Rustls patch requires the prior pristine import and Linux harness: ' + sample)
    if (any(p == _SCOPED_H2 or p.startswith(_SCOPED_H2 + '/') for p in touched_vendor_paths)
            and _git_regular_blob_bytes(source_oid, f'{_SCOPED_H2}/Cargo.toml') is not None):
        _require_scoped_rustls_workspace_profiles(source_oid, label='h2')
        driver_mode = git('ls-tree', '-z', source_oid, '--', 'scripts/ci-tests.sh')
        driver_raw = _git_regular_blob_bytes(source_oid, 'scripts/ci-tests.sh')
        preparer = _git_regular_blob_bytes(source_oid, _SCOPED_H2_FIXTURES)
        pin = _git_regular_blob_bytes(source_oid, _SCOPED_H2_PIN)
        manifest = _git_regular_blob_bytes(source_oid, f'{_SCOPED_H2}/Cargo.toml')
        if (not driver_mode.startswith(b'100755 blob ')
                or driver_raw is None
                or driver_raw.count(_SCOPED_H2_DRIVER.encode()) != 1
                or not _driver_executes_vendor_manifest_tests(driver_raw.decode('utf-8'), _SCOPED_H2)
                or preparer is None or hashlib.sha256(preparer).hexdigest() != _SCOPED_H2_FIXTURES_SHA256
                or pin is None or hashlib.sha256(pin).hexdigest() != _SCOPED_H2_PIN_SHA256):
            raise ScopedVendorTopologyError('scoped h2 requires the trusted baseline driver and pinned fixture preparer')
        expected_manifest = _strict_json_object(pin)['files_sha256']['Cargo.toml']
        if manifest is None or hashlib.sha256(manifest).hexdigest() != expected_manifest:
            sample = next((p for p in touched_vendor_paths if p.startswith(_SCOPED_H2 + '/src/')),
                          f'{_SCOPED_H2}/src/lib.rs')
            raise TestPolicyError('scoped h2 patch requires the prior pristine import and Linux harness: ' + sample)
    if (any(p == _PRISTINE_RING or p.startswith(_PRISTINE_RING + '/') for p in touched_vendor_paths)
            and _git_regular_blob_bytes(source_oid, f'{_PRISTINE_RING}/Cargo.toml') is not None):
        driver_mode = git('ls-tree', '-z', source_oid, '--', 'scripts/ci-tests.sh')
        driver_raw = _git_regular_blob_bytes(source_oid, 'scripts/ci-tests.sh')
        preparer = _git_regular_blob_bytes(source_oid, _PRISTINE_RING_FIXTURES)
        pin = _git_regular_blob_bytes(source_oid, _PRISTINE_RING_PIN)
        if (not driver_mode.startswith(b'100755 blob ')
                or driver_raw is None
                or driver_raw.count(_PRISTINE_RING_DRIVER.encode()) != 1
                or not _driver_executes_vendor_manifest_tests(driver_raw.decode('utf-8'), _PRISTINE_RING)
                or preparer is None or hashlib.sha256(preparer).hexdigest() != _PRISTINE_RING_FIXTURES_SHA256
                or pin is None or hashlib.sha256(pin).hexdigest() != _PRISTINE_RING_PIN_SHA256):
            raise ScopedVendorTopologyError('pristine Ring requires the trusted native test and release harness')
        manifest = _git_regular_blob_bytes(source_oid, f'{_PRISTINE_RING}/Cargo.toml')
        if tomllib.loads(manifest.decode())['package']['name'] == 'oasis7_ring_rsa':
            _require_pristine_ring_namespace_inputs(source_oid, _pristine_ring_namespace(source_oid))
    if bootstrapped_patch_dirs:
        driver_ls = git('ls-tree', '-z', source_oid, '--', 'scripts/ci-tests.sh')
        driver_raw = _git_regular_blob_bytes(source_oid, 'scripts/ci-tests.sh')
        if not driver_ls.startswith(b'100755 blob ') or driver_raw is None:
            raise TestPolicyError('patched vendor bootstrap requires executable 100755 scripts/ci-tests.sh')
        driver_text = driver_raw.decode('utf-8')
        for dir_name in sorted(bootstrapped_patch_dirs):
            vendor_prefix = f'vendor/{dir_name}'
            if (_git_regular_blob_bytes(source_oid, f'{vendor_prefix}/Cargo.toml') is not None
                    and not _driver_executes_vendor_manifest_tests(driver_text, vendor_prefix)):
                raise TestPolicyError(f'patched vendor tests absent from scripts/ci-tests.sh: {vendor_prefix}')


def fast_plan(config, plan, base, source, tested, paths, affected, path_affected,
              path_rules, additions, profile, formal_inventory=None, policy_ref=None,
              comparisons=None, feature_owners=None, feature_manifests=None, test_target_roots=None,
              source_inputs=None, *, scope_config_policy_changed=False, member_manifest_paths=()):
    if config.get('fast_scope_version') != FAST_PLAN_VERSION:
        # The version capability comes from BASE. Candidate metadata cannot opt in.
        raise ValueError('fast profiles require trusted baseline fast_scope_version')
    chosen = set(plan['groups'])
    conservative = plan['scope'] == 'full'
    exceptions = []
    policy_paths, ignored_risk, production_cfg_paths = set(), False, set()
    if scope_config_policy_changed and not conservative:
        policy_paths.add('scripts/ci-required-scope.json')
    if member_manifest_paths and not conservative:
        exceptions.append('workspace member Cargo manifest/lockfile changed; '
                          'full package and architecture profile coverage retained')
    ord_pkgs = set(_ordinary_packages(config))
    wasm_pkgs = set(_required_wasm_packages(config))
    sup_pkgs = set(_support_profiles(config))
    group_libs = _group_libraries(config)
    selected_core = affected & ord_pkgs
    native_fast_candidate = None
    support_owners = {contract['package'] for contract in config.get('ordinary_fast_support_contracts', [])}
    if (not conservative and not member_manifest_paths and selected_core
            and ('oasis7_required' in chosen or support_owners.intersection(affected))
            and 'oasis7_required' not in additions
            and not any('oasis7_required' in groups for groups in path_rules.values())):
        native_fast_candidate = ordinary_fast_selection(
            config, paths, path_affected, path_rules, selected_core, comparisons or [(base, source)], source_inputs)
    retained_groups, group_proof_targets = ordinary_group_proof_targets(config, paths, chosen)
    if retained_groups and not group_proof_targets:
        native_fast_candidate = None
    proof_targets = ([*native_fast_candidate[0], *group_proof_targets]
                     if native_fast_candidate is not None else None)
    group_source_targets = {path: target
                            for group, inputs in retained_groups.items()
                            for target in group_proof_targets
                            if target['package'] == group_libs[group]
                            for path in inputs}
    narrow_features_by_path, narrow_unavailable = {}, set()
    execution_capable = config.get('fast_execution_version') == FAST_EXECUTION_VERSION
    portable_paths, native_root_comparisons = set(), []
    if native_fast_candidate is not None:
        if config.get('fast_test_inventory_version') == FAST_TEST_INVENTORY_VERSION:
            for rule in config['ordinary_fast_rules']:
                if 'added_declarations' not in rule and not rule.get('static_module_additions'):
                    features = set.intersection(*(set(config['ordinary_fast_targets'][key]['features'])
                                                  for key in rule['targets']))
                    narrow_features_by_path.update((path, features) for path in rule['paths'])
        narrow_features_by_path.update(native_fast_candidate[3])
    eff_caps = _effective_caps(config) or {}
    no_default_compile_packages = {
        pkg for pkg, entry in eff_caps.items()
        if isinstance(entry, dict) and entry.get('no_default_features_production_check')
        and (conservative
             or (entry.get('support_profile') is not None
                 and pkg in plan.get('workspace_support_profiles', ()))
             or (entry.get('support_profile') is None
                 and entry.get('ordinary_package')
                 and 'oasis7_required' in chosen))
    }
    effective_comparisons = comparisons or [(base, source)]
    widened_vendor_info = (
        _widened_main_fast_vendor_steps(base, policy_ref, source, tested)
        if (profile == 'main-fast'
            and len(effective_comparisons) == 1
            and any(p.startswith('vendor/') for p in paths))
        else None
    )
    has_scoped_vendor_groups = {'rust_baseline', 'oasis7_required'}.issubset(chosen)
    default_lib_pkgs = {
        package for group, package in group_libs.items()
        if group in chosen and group in config['package_groups'].get(package, ())
        and package in config.get('native_default_test_packages', ())
    }
    pixel_driver_value = (
        pixel_pkg if (pixel_pkg := config.get('pixel_platform_package') or _PIXEL_PLATFORM_PACKAGE)
        and pixel_pkg in chosen
        and pixel_pkg in config['package_groups'].get(pixel_pkg, ()) else False
    )
    registered_ignored_value = postgres_test_contract(config) if 'distfs' in chosen else None
    comparison_paths = paths
    if widened_vendor_info and widened_vendor_info[3]:
        base_oid, policy_oid, source_oid, widened_vendor_steps = widened_vendor_info
        policy_delta_paths = changed_paths(policy_oid, source_oid) if policy_oid != source_oid else []
        active_vendor_top_dirs = {
            p.split('/')[1] for p in (*paths, *policy_delta_paths)
            if p.startswith('vendor/') and len(p.split('/')) >= 2 and p.split('/')[1] not in ('', '.', '..')
        }
        use_vendor_only = _can_use_isolated_vendor_step_graphs(base_oid, source_oid, source_inputs)
        step_feature_manifests = {} if use_vendor_only else dict(feature_manifests or {})
        step_test_target_roots = {} if use_vendor_only else dict(test_target_roots or {})
        step_source_inputs = {} if use_vendor_only else dict(source_inputs or {})
        step_cache = GitSourceCache()
        touched_vendor_paths = [
            p for p in paths
            if p.startswith('vendor/') and len(p.split('/')) >= 2 and p.split('/')[1] in active_vendor_top_dirs
        ]
        bootstrapped_patch_dirs = set()
        required_rustls_profiles = set()

        def ensure_step_graph(oid, ref_policy):
            nonlocal conservative, native_fast_candidate, chosen, has_scoped_vendor_groups
            if oid in step_source_inputs:
                return
            try:
                step_graph = cargo_graph(
                    oid, config.get('generated_inputs', []),
                    source_cache=step_cache, policy_ref=ref_policy, vendor_only=use_vendor_only,
                )
                step_sources = step_graph[2].pop('__rust_sources__', {})
                if step_graph[2].get('__uncertain_module_sources__'):
                    conservative = True
                    native_fast_candidate = None
                    chosen = set(config['groups'])
                    has_scoped_vendor_groups = {'rust_baseline', 'oasis7_required'}.issubset(chosen)
                    plan['scope'] = 'full'
                    plan['architecture']['mode'] = 'full'
                    plan['workspace_support_profiles'] = sorted(sup_pkgs)
                    plan['reasons'].extend('uncertain Rust module input: ' + p
                                           for p in sorted(step_graph[2]['__uncertain_module_sources__']))
                _record_ref_graph_inputs(
                    config, oid, step_graph, step_sources, ord_pkgs,
                    step_feature_manifests, step_test_target_roots, step_source_inputs,
                )
            except ScopedVendorTopologyError:
                raise
            except (OSError, subprocess.CalledProcessError, ValueError, KeyError, TypeError) as error:
                conservative = True
                native_fast_candidate = None
                chosen = set(config['groups'])
                has_scoped_vendor_groups = {'rust_baseline', 'oasis7_required'}.issubset(chosen)
                plan['scope'] = 'full'
                plan['architecture']['mode'] = 'full'
                plan['workspace_support_profiles'] = sorted(sup_pkgs)
                plan['reasons'].append('uncertain Git/dependency inputs: ' + str(error))

        for prev_oid, curr_oid, step_policy, is_historical_step in widened_vendor_steps:
            step_vendor_paths = [
                p for p in changed_paths(prev_oid, curr_oid)
                if p.startswith('vendor/') and len(p.split('/')) >= 2 and p.split('/')[1] in active_vendor_top_dirs
            ]
            if not step_vendor_paths:
                continue
            touched_vendor_paths.extend(step_vendor_paths)
            ensure_step_graph(curr_oid, step_policy)
            step_rs_dirs = {
                p.split('/')[1] for p in step_vendor_paths
                if p.endswith('.rs') and len(p.split('/')) >= 3
            }
            if not step_rs_dirs:
                continue
            for dir_name in sorted(step_rs_dirs):
                vendor_prefix = f'vendor/{dir_name}'
                if (vendor_prefix not in (_SCOPED_RUSTLS, _SCOPED_H2, _PRISTINE_RING)
                        and not git('ls-tree', '-z', prev_oid, '--', vendor_prefix)
                        and git('ls-tree', '-z', curr_oid, '--', vendor_prefix)):
                    bootstrapped_patch_dirs.add(dir_name)
            ensure_step_graph(prev_oid, prev_oid)
            if any(p.startswith(_SCOPED_RUSTLS + '/src/') and p.endswith('.rs') for p in step_vendor_paths):
                if git('ls-tree', '-z', prev_oid, '--', _SCOPED_RUSTLS):
                    required_rustls_profiles.update(
                        _scoped_rustls_patch_profiles(prev_oid, step_policy, curr_oid,
                                                      historical_step=is_historical_step)
                    )
                else:
                    required_rustls_profiles.update((
                        (True, _SCOPED_RUSTLS_UNIT_FEATURES),
                        (False, _SCOPED_RUSTLS_RELEASE_FEATURES),
                    ))
            step_policy_paths, step_ignored, step_prod_cfg = changed_test_policy(
                prev_oid, curr_oid, step_vendor_paths, feature_owners or {},
                ord_pkgs | sup_pkgs,
                step_feature_manifests.get(curr_oid, {}),
                step_test_target_roots.get(curr_oid, set()),
                step_source_inputs.get(curr_oid, {}),
                narrow_features_by_path, narrow_unavailable,
                proof_targets,
                (),
                None,
                worker_wasm_compile=(conservative or 'oasis7_custody_worker'
                                     in plan.get('workspace_support_profiles', ())),
                native_root_deltas=None,
                pixel_platform_driver=pixel_driver_value,
                required_group_source_targets=group_source_targets,
                registered_ignored=registered_ignored_value,
                no_default_compile_packages=no_default_compile_packages,
                scoped_vendor_policy_ref=(step_policy if has_scoped_vendor_groups else None),
                previous_source_inputs=step_source_inputs.get(prev_oid, {}),
                default_lib_compile_packages=default_lib_pkgs,
                historical_vendor_step=is_historical_step,
            )
            policy_paths.update(step_policy_paths)
            ignored_risk |= step_ignored
            production_cfg_paths.update(step_prod_cfg)
        _verify_main_fast_final_vendor_harnesses(
            source_oid, touched_vendor_paths, bootstrapped_patch_dirs, required_rustls_profiles,
            has_scoped_vendor_groups=has_scoped_vendor_groups,
        )
        comparison_paths = [
            p for p in paths
            if not (p.startswith('vendor/') and len(p.split('/')) >= 2 and p.split('/')[1] in active_vendor_top_dirs)
        ]

    resolved_identity = {
        'source_sha': resolve_commit(source),
        'tested_sha': resolve_commit(tested or source),
        'policy_sha': resolve_commit(policy_ref or base),
    }
    lock_required_tier_active = (
        config.get('ordinary_required_tier_lock_version') == ORDINARY_REQUIRED_TIER_LOCK_VERSION
        and profile in ('pr-fast', 'main-fast')
        and _tested_supports_optional_repo_capability(
            resolved_identity,
            'ordinary_required_tier_lock_version',
            ORDINARY_REQUIRED_TIER_LOCK_VERSION,
        )
    )
    if lock_required_tier_active:
        comparison_paths = [
            p for p in comparison_paths
            if not (p.startswith(_STANDALONE_NON_ROOT_WORKSPACE_PREFIXES) and not path_affected.get(p))
        ]
    required_unproven_unavailable = set()
    downgrade_paths = set()
    for before, after in effective_comparisons:
        comparison_native_roots = set()
        production_proof_paths, default_production_proof_paths = set(), set()
        default_production_binary = (scheduled_viewer_default_production_binary(
            config, (source_inputs or {}).get(resolve_commit(after), {}))
            if 'oasis7_required' in chosen else None)
        production_binary = (scheduled_viewer_production_binary(
            config, (source_inputs or {}).get(resolve_commit(after), {}))
            if 'oasis7_required' in chosen else None)
        changed_policy, changed_ignored, production_cfg = changed_test_policy(
            before, after, comparison_paths, feature_owners or {},
            ord_pkgs | sup_pkgs,
            (feature_manifests or {}).get(resolve_commit(after), {}),
            (test_target_roots or {}).get(resolve_commit(after), set()),
            (source_inputs or {}).get(resolve_commit(after), {}),
            narrow_features_by_path, narrow_unavailable,
            proof_targets,
            native_fast_candidate[1] if execution_capable and native_fast_candidate else (),
            portable_paths if execution_capable else None,
            worker_wasm_compile=(conservative or 'oasis7_custody_worker'
                                 in plan.get('workspace_support_profiles', ())),
            native_root_deltas=comparison_native_roots,
            pixel_platform_driver=pixel_driver_value,
            required_group_source_targets=group_source_targets,
            registered_ignored=registered_ignored_value,
            no_default_compile_packages=no_default_compile_packages,
            production_binary=production_binary, production_proof_paths=production_proof_paths,
            default_production_binary=default_production_binary,
            default_production_proof_paths=default_production_proof_paths,
            scoped_vendor_policy_ref=(policy_ref or base
                                      if has_scoped_vendor_groups else None),
            previous_source_inputs=(source_inputs or {}).get(resolve_commit(before), {}),
            # Only registered independent groups with complete default lib
            # tests AND production Clippy supply this proof.
            default_lib_compile_packages=default_lib_pkgs,
            required_unproven_unavailable=required_unproven_unavailable if lock_required_tier_active else None,
            downgrade_paths=downgrade_paths if lock_required_tier_active else None)
        if production_proof_paths:
            previous = plan.setdefault('ordinary_production_binary', production_binary)
            if previous != production_binary:
                raise TestPolicyError('source/tested production build tuples differ')
        if default_production_proof_paths:
            previous = plan.setdefault('ordinary_default_production_binary', default_production_binary)
            if previous != default_production_binary:
                raise TestPolicyError('source/tested default production build tuples differ')
        native_root_comparisons.append(comparison_native_roots)
        policy_paths.update(changed_policy)
        ignored_risk |= changed_ignored
        production_cfg_paths.update(production_cfg)
    # A successful source diff cannot erase an unproved tested-merge diff,
    # including an empty delta after a merge resolution restores the old tree.
    native_root_deltas = set().union(*native_root_comparisons)
    for proven in native_root_comparisons:
        portable_paths.update(native_root_deltas - proven)
    policy_paths = sorted(policy_paths)
    def _direct_workspace_member_source(path):
        if not path_affected.get(path) or not source_inputs:
            return False
        seen = False
        for info in source_inputs.values():
            if path not in info.get('sources', {}):
                continue
            seen = True
            member_dirs = set(info.get('directories', {}).values())
            all_cargo_dirs = set(info.get('all_cargo_dirs', ()))
            ancestor = posixpath.dirname(path)
            while True:
                if ancestor:
                    if ancestor in member_dirs:
                        break
                    if ancestor in all_cargo_dirs:
                        return False
                    parent = posixpath.dirname(ancestor)
                    ancestor = '' if parent == ancestor else parent
                else:
                    if '' in member_dirs and path.startswith(('src/', 'tests/', 'examples/', 'benches/')):
                        break
                    return False
        return seen

    scoped_production_cfg = False
    if production_cfg_paths:
        if (config.get('scoped_production_cfg_version') == SCOPED_PRODUCTION_CFG_VERSION
                and not conservative and affected
                and all(_direct_workspace_member_source(path) for path in production_cfg_paths)):
            scoped_production_cfg = True
            exceptions.append('production cfg changed; full package, architecture profile, '
                              'and affected platform coverage retained')
            plan['reasons'].extend('production cfg changed; scoped package and platform coverage: ' + path
                                   for path in sorted(production_cfg_paths))
        else:
            # Production platform/feature edits are not test retirement. Preserve
            # the old necessary groups and platform jobs instead of rejecting code.
            conservative = True
            native_fast_candidate = None
            chosen = set(config['groups'])
            plan['scope'] = 'full'
            plan['architecture']['mode'] = 'full'
            plan['workspace_support_profiles'] = sorted(sup_pkgs)
            plan['reasons'].extend('production cfg changed; conservative platform coverage: ' + path
                                   for path in sorted(production_cfg_paths))
    if narrow_unavailable and native_fast_candidate is not None:
        plan['reasons'].extend('changed source is not proven executable by the selected fast target/features; expanded coverage: ' + path
                               for path in sorted(narrow_unavailable))
        if lock_required_tier_active:
            policy_paths = sorted(set(policy_paths) | required_unproven_unavailable)
        else:
            policy_paths = sorted(set(policy_paths) | narrow_unavailable)
    if conservative:
        exceptions.append('shared control or uncertain impact; original necessary groups retained')
    if lock_required_tier_active:
        plan['ordinary_required_tier_lock_version'] = ORDINARY_REQUIRED_TIER_LOCK_VERSION
    if policy_paths:
        if lock_required_tier_active and downgrade_paths:
            plan['test_tier_downgrade_paths'] = sorted(downgrade_paths)
            exceptions.append(REQUIRED_TIER_DOWNGRADE_EXCEPTION)
            plan['reasons'].extend('test tier downgraded from required to full: ' + path
                                   for path in sorted(downgrade_paths))
        elif lock_required_tier_active:
            exceptions.append(REQUIRED_TIER_POLICY_EXCEPTION)
        else:
            exceptions.append(_LEGACY_TEST_POLICY_EXCEPTION)
        plan['reasons'].extend('test execution policy changed: ' + path for path in policy_paths)
    if (native_fast_candidate is not None and execution_capable and not conservative
            and not policy_paths and not narrow_unavailable and not ignored_risk):
        # Independent integration inputs may originally select only support.
        # Promotion follows the same source/target/policy proof as library edits.
        chosen.update(('rust_baseline', 'oasis7_required'))
    core_inventory = ord_pkgs
    selected_core = affected & core_inventory
    core_fallback = (conservative or 'oasis7_required' in additions
                     or any('oasis7_required' in groups for groups in path_rules.values())
                     or not selected_core)
    if 'oasis7_required' not in chosen:
        selected_core, wasm = set(), set()
    elif core_fallback:
        selected_core, wasm = set(core_inventory), set(wasm_pkgs)
    else:
        wasm = affected & wasm_pkgs
    if (caps := _caps_of(config)) is not None and source_inputs:
        base_m = set((source_inputs.get(resolve_commit(base)) or {}).get('manifests') or ())
        pol_m = set((source_inputs.get(resolve_commit(policy_ref)) or {}).get('manifests') or ()) if policy_ref else set()
        test_m = set((source_inputs.get(resolve_commit(tested or source)) or {}).get('manifests') or ())
        prior_m = base_m | pol_m
        if prior_m and test_m:
            delta = _load_sibling_ci_engine().reconcile_cross_version_members(caps, test_m)
            removed_cand = set(delta['removed']) & prior_m
            added_cand = set(delta['added']) - prior_m
            if removed_cand:
                selected_core -= removed_cand
                wasm -= removed_cand
                if plan.get('workspace_support_profiles'):
                    plan['workspace_support_profiles'] = [p for p in plan['workspace_support_profiles'] if p not in removed_cand]
                    if not plan['workspace_support_profiles']:
                        chosen.discard('workspace_support')
            if added_cand:
                plan['unregistered_candidate_packages'] = sorted(added_cand)

    native_fast = (native_fast_candidate
                   if not core_fallback and not policy_paths and not narrow_unavailable and not ignored_risk
                   else None)
    if native_fast is not None:
        plan['fast_test_inventory_version'] = FAST_TEST_INVENTORY_VERSION
        plan['ordinary_fast_targets'] = native_fast[0]
        plan['reasons'].extend(native_fast[2])
        if config.get('ordinary_case_prefix_contract_version') == 1:
            plan['ordinary_case_prefix_contract_version'] = 1
        if retained_groups:
            plan.update(ordinary_fast_group_contract_version=1,
                        ordinary_fast_retained_groups=sorted(retained_groups))
            plan['reasons'].extend('complete default-feature lib tests and Clippy retained in '
                                   + group + ': ' + ', '.join(inputs)
                                   for group, inputs in sorted(retained_groups.items()))

    if native_fast is not None and execution_capable:
        plan['fast_execution_version'] = FAST_EXECUTION_VERSION
        plan['ordinary_execution'] = 'inline'
        if {'rust_baseline', 'oasis7_required'}.issubset(chosen):
            plan['ordinary_clippy_group'] = 'rust_baseline'
        baseline_checks = []
        if any(path.startswith(('tools/', 'crates/oasis7_builtin_wasm_modules/'))
               or path.startswith('scripts/check-standalone-tool-lockfiles') for path in paths):
            baseline_checks.append('standalone_tool_lockfiles')
        plan['rust_baseline_checks'] = baseline_checks
        native_paths = native_fast[1] - portable_paths
        plan['reasons'].extend('new native-only library module wiring; existing portable tokens unchanged: ' + path
                               for path in sorted(native_root_deltas & native_paths))
        portable_consumers = {package for path in paths if path not in native_paths
                              for package in path_affected.get(path, ())}
        deferred_wasm = wasm - portable_consumers
        wasm -= deferred_wasm
        if deferred_wasm:
            plan['reasons'].append('all changed production input deltas are native/test-only; portable checks stay in full: '
                                   + ', '.join(sorted(deferred_wasm)))
        launcher_paths = {path for path in paths if 'launcher_web' in path_rules.get(path, ()) or any(
            'launcher_web' in config['package_groups'].get(package, ())
            for package in path_affected.get(path, ()))}
        if ('launcher_web' in chosen and 'launcher_web' not in additions and launcher_paths
                and launcher_paths.issubset(native_paths)
                and not any('launcher_web' in groups for groups in path_rules.values())):
            chosen.remove('launcher_web')
            plan['reasons'].append('all launcher consumer inputs are proven native/test-only; web packaging stays in full')

    suites = set()
    if 'formal_process' in chosen:
        if conservative or scoped_production_cfg or 'formal_process' in additions or ignored_risk:
            suites.update(FORMAL_SUITES)
        else:
            for path in paths:
                path_groups = set(path_rules.get(path, ()))
                path_groups.update(group for package in path_affected.get(path, ())
                                   for group in config['package_groups'].get(package, ()))
                if 'formal_process' not in path_groups:
                    continue
                matches = [rule for rule in config['formal_risk_rules']
                           if any(fnmatch.fnmatchcase(path, pattern) for pattern in rule['match'])]
                if not matches and native_fast is not None and path in native_fast[1]:
                    plan['reasons'].append('bounded native contract; complete process regression stays in full: ' + path)
                    continue
                if not matches:
                    suites.update(FORMAL_SUITES)
                    plan['reasons'].append('no trusted narrow Formal mapping: ' + path)
                for rule in matches:
                    suites.update(rule['suites'])
                    plan['reasons'].append('Formal risk ' + rule['reason'] + ': ' + path)
            if not paths:
                suites.update(FORMAL_SUITES)
        if not suites:
            chosen.remove('formal_process')
            plan['reasons'].append('Formal infrastructure unchanged; affected behavior stays in ordinary tests')
        else:
            exceptions.append('necessary Formal risk suites: ' + ', '.join(sorted(suites)))

    # Narrow only the entire change, never subtract one good input from the
    # obligations of a mixed production/risk/explicit change. The broad Cargo
    # affected set remains evidence; every compared tree must witness one owner.
    unit_groups = {'baseline', 'rust_baseline', 'oasis7_required'}
    if (config.get('ordinary_unit_test_contract_version') == 1
            and native_fast is not None and execution_capable and not exceptions and not additions
            and not retained_groups
            and paths and set(paths).issubset(native_fast[1] - portable_paths)
            and not any(path_rules.values())
            and chosen <= unit_groups | {'consensus', 'distfs', 'net', 'node'}
            and not any(fnmatch.fnmatchcase(path, pattern) for path in paths
                        for pattern in _all_support_profile_path_patterns(config))):
        targets = [config['ordinary_fast_targets'][key] for key in config['ordinary_unit_test_targets']
                   if config['ordinary_fast_targets'][key] in native_fast[0]]
        refs = {resolve_commit(ref) for pair in comparisons or [(base, source)] for ref in pair}
        refs.update(resolve_commit(ref) for ref in (base, source, tested or source))
        proofs = []
        for ref in sorted(refs):
            evidence = {}
            changed_test_policy(
                ref, ref, paths, feature_owners or {}, ord_pkgs,
                (feature_manifests or {}).get(ref, {}), (test_target_roots or {}).get(ref, set()),
                (source_inputs or {}).get(ref, {}), unit_test_targets=targets, unit_test_sources=evidence)
            proofs.append(evidence)
        if (proofs and all(set(proof) == set(paths) and proof == proofs[0] for proof in proofs)
                and len(set(proofs[0].values())) == 1):
            owner = next(iter(proofs[0].values()))
            selected = [target for target in targets if target['package'] == owner]
            if len(selected) == 1 and set(plan['architecture']['packages']) == {owner}:
                plan.update(ordinary_unit_test_contract_version=1,
                            ordinary_unit_test_sources=proofs[0],
                            ordinary_unit_test_proof_refs=sorted(refs),
                            ordinary_unit_test_excluded_groups=sorted(chosen - unit_groups),
                            ordinary_unit_test_excluded_targets=[
                                {key: target[key] for key in ('package', 'target_kind', 'target_name')}
                                for target in plan['ordinary_fast_targets'] if target != selected[0]],
                            ordinary_fast_targets=selected)
                chosen = set(unit_groups)
                selected_core, wasm = {owner}, set()
                plan['reasons'].append('trusted private unit-test source contract: complete ' + owner
                                       + ' library and strict Clippy; all compared trees exclude other consumers')

    center_paths = [path for path in paths if
                    'command_center' in path_rules.get(path, ()) or any(
                        'command_center' in config['package_groups'].get(package, ())
                        for package in path_affected.get(path, ()))]
    center_package = ('command_center' in chosen and (
        conservative or scoped_production_cfg or bool(member_manifest_paths)
        or 'command_center' in additions or not center_paths
        or any(not any(fnmatch.fnmatchcase(path, pattern)
                       for pattern in config.get('command_center_fast_paths', [])) for path in center_paths)))
    if (native_fast is not None and execution_capable and not exceptions and not additions
            and 'workspace_support' in chosen
            and not any('workspace_support' in groups for groups in path_rules.values())
            and not any(fnmatch.fnmatchcase(path, pattern) for path in paths
                        for pattern in _all_support_profile_path_patterns(config))):
        profiles = set(plan['workspace_support_profiles'])
        handoffs, deferred = set(), set()
        native_paths = native_fast[1] - portable_paths
        for contract in config.get('ordinary_fast_support_contracts', []):
            owner = contract['package']
            owner_inputs = {path for path in paths if owner in path_affected.get(path, ())}
            covered = native_paths.intersection([contract['source'], *contract['tests']])
            if owner not in profiles or not owner_inputs or not owner_inputs.issubset(covered):
                continue
            handoffs.add(owner)
            for consumer in profiles.intersection(contract['deferred_consumers']):
                inputs = {path for path in paths if consumer in path_affected.get(path, ())}
                if inputs and inputs.issubset(covered):
                    deferred.add(consumer)
        if handoffs:
            plan.update(ordinary_support_contract_version=1,
                        ordinary_support_handoffs=sorted(handoffs), ordinary_support_deferred=sorted(deferred),
                        workspace_support_profiles=sorted(profiles - handoffs - deferred))
            plan['reasons'].append('private native adapter contract: inline library/CLI tests for '
                                   + ', '.join(sorted(handoffs)) + '; full consumer regression deferred for '
                                   + ', '.join(sorted(deferred)) + '; all original all-targets Clippy retained in rust_baseline')
            if not plan['workspace_support_profiles']:
                chosen.remove('workspace_support')
    plan.update(groups=sorted(chosen),
                resources=sorted({resource for group in chosen for resource in config['resources'][group]}),
                execution_profile=profile, fast_plan_version=FAST_PLAN_VERSION,
                check_inventory_version=CHECK_INVENTORY_VERSION,
                source_sha=resolve_commit(source), tested_sha=resolve_commit(tested or source),
                policy_sha=resolve_commit(policy_ref or base),
                affected_packages=sorted(affected),
                oasis7_required_packages=sorted(selected_core), oasis7_required_wasm_packages=sorted(wasm),
                formal_suites=sorted(suites), formal_shards=formal_shards(suites, formal_inventory),
                command_center_package=center_package,
                test_policy_changed=bool(policy_paths), test_policy_paths=policy_paths,
                fast_plan_exceptions=exceptions)
    if native_fast is not None and not set(retained_groups).issubset(chosen):
        raise ValueError('ordinary consumer plan lost a required independent group')
    # Architecture graphs remain complete. Only a final, exception-free ordinary
    # plan may defer their extra profile builds to full; a mixed support input
    # cannot borrow an unrelated component's fast target contract.
    architecture = plan['architecture']
    inputs = set(architecture['packages'])
    owners = {target['package'] for target in plan.get('ordinary_fast_targets', ())}
    required_groups = {'baseline', 'rust_baseline', 'oasis7_required'}
    extra_groups = set(plan['groups']) - required_groups
    consumer_groups = {group: sorted(package for package in affected - inputs
                                    if group in config['package_groups'].get(package, ()))
                       for group in sorted(extra_groups)}
    # Native reverse-consumer jobs retain their complete existing checks. A
    # direct path contract or an explicit request is a separate input, not proof
    # that an extra group only exercises an already-covered component change.
    native_consumers = (extra_groups <= {'consensus', 'distfs', 'net', 'node'}
                        and all(consumer_groups.values())
                        and not any(extra_groups.intersection(groups) for groups in path_rules.values()))
    if (config.get('architecture_build_policy_version') == ARCHITECTURE_BUILD_POLICY_VERSION
            and plan.get('fast_execution_version') == FAST_EXECUTION_VERSION
            and plan.get('ordinary_execution') == 'inline' and plan['scope'] == 'targeted'
            and architecture['mode'] == 'targeted' and not additions
            and required_groups.issubset(plan['groups']) and native_consumers
            and not plan['test_policy_changed'] and not plan['fast_plan_exceptions']
            and not plan['formal_suites'] and not plan['oasis7_required_wasm_packages']
            and not any(fnmatch.fnmatchcase(path, pattern) for path in paths for pattern in CONTROL)
            and inputs and inputs.issubset(owners)):
        architecture.update(build_policy_version=ARCHITECTURE_BUILD_POLICY_VERSION,
                            build_policy='ordinary-targets')
        if consumer_groups:
            architecture['consumer_groups'] = consumer_groups
        plan['reasons'].append('all architecture inputs have mandatory fast targets; '
                               'extra profile compilation stays in full, all dependency graphs remain required')
    inline_pkgs = _inline_partition_packages(config)
    if (config.get('ordinary_partition_version') == ORDINARY_PARTITION_VERSION
            and plan.get('fast_execution_version') == FAST_EXECUTION_VERSION
            and plan.get('ordinary_execution') == 'inline'
            and plan.get('ordinary_clippy_group') == 'rust_baseline'
            and plan['scope'] == 'targeted' and not plan['test_policy_changed']
            and not plan['oasis7_required_wasm_packages']):
        packages = sorted({target['package'] for target in plan['ordinary_fast_targets']})
        plan.update(ordinary_partition_version=ORDINARY_PARTITION_VERSION,
                    ordinary_partitions=packages if len(packages) >= 2 and set(packages) <= inline_pkgs else ['all'])
    distfs_targets = (distfs_clippy_targets(config)
                      if config.get('distfs_clippy_contract_version') == DISTFS_CLIPPY_CONTRACT_VERSION else frozenset())
    if (distfs_targets
            and plan.get('ordinary_partitions') == sorted({pkg for pkg, _, _ in distfs_targets})
            and architecture.get('build_policy') == 'ordinary-targets'
            and {'distfs', 'rust_baseline', 'oasis7_required'}.issubset(plan['groups'])
            and not plan['fast_plan_exceptions'] and not plan['formal_suites']
            and {(target['package'], target['target_kind'], target['target_name'])
                 for target in plan['ordinary_fast_targets']} == distfs_targets
            and all(target['default_features'] is False and distfs_clippy_target_features_valid(
                        target, distfs_clippy_targets(config, featureless_only=True))
                    for target in plan['ordinary_fast_targets'])):
        plan.update(distfs_clippy_contract_version=DISTFS_CLIPPY_CONTRACT_VERSION,
                    distfs_clippy_group='rust_baseline')
        plan['reasons'].append('complete DistFS/CAS/Formal strict Clippy stays required in rust_baseline; '
                               'all original DistFS group test targets remain serial')
    if config.get('formal_full_profiles_only_version') == 1:
        # Apply the deferral after inline ordinary coverage, Clippy and v1
        # architecture decisions so removing a Formal risk never narrows inline
        # single-target plans. Artifact-mode v2 plans compile and lint all
        # targets of all affected ordinary packages in oasis7-test-build and
        # rust-baseline regardless of Formal deferral.
        chosen.discard('formal_process')
        plan.update(formal_full_profiles_only_version=1,
                    formal_deferred_ordinary_cases=config.get('formal_deferred_ordinary_cases', {}),
                    groups=sorted(chosen),
                    resources=sorted({resource for group in chosen for resource in config['resources'][group]}),
                    formal_suites=[], formal_shards=[],
                    fast_plan_exceptions=[reason for reason in exceptions
                                          if not reason.startswith('necessary Formal risk suites: ')])
        plan['reasons'].append('heavy Formal process tests run only in complete profiles: '
                               'periodic-full and candidate-full')
    required_ord = set(plan.get('oasis7_required_packages', ()))
    direct_ordinary_inputs = inputs & required_ord
    extra_inputs = inputs - required_ord
    test_policy_only_exc = 'test execution policy changed; full features and independent retirement review required'
    clean_no_test_policy = not plan['test_policy_changed'] and not plan['fast_plan_exceptions']
    base_fast_source_guards = (
        plan['scope'] == 'targeted'
        and plan.get('execution_profile') in ('pr-fast', 'main-fast')
        and paths and not additions and not conservative
        and not scoped_production_cfg and not member_manifest_paths
        and not plan['formal_suites']
        and 'ordinary_full_fast_targets' not in plan
        and not any(path in ('Cargo.toml', 'Cargo.lock', 'build.rs')
                    or path.endswith(('/Cargo.toml', '/Cargo.lock', '/build.rs')) for path in paths)
        and not any(fnmatch.fnmatchcase(path, pattern) for path in paths for pattern in CONTROL)
    )
    base_arch_fast_guards = (
        config.get('architecture_artifact_build_policy_version') == ARCHITECTURE_ARTIFACT_BUILD_POLICY_VERSION
        and 'build_policy' not in architecture and 'build_policy_version' not in architecture
        and 'test_profile_tiering' not in architecture and 'test_profile_tiering_version' not in architecture
        and 'registry_retirement_version' not in architecture
        and 'feature_policy_scope_version' not in architecture
        and architecture['mode'] == 'targeted'
        and base_fast_source_guards
    )
    arch_pairs_ok = False
    arch_proof_pairs = list(comparisons or [(base, source)])
    arch_all_paths = list(paths)
    arch_source_inputs = dict(source_inputs or {})
    if base_fast_source_guards and (base_arch_fast_guards or not clean_no_test_policy):
        arch_pairs_ok = True
        if not _LOCAL_INPUT_TREES.get():
            try:
                b_oid = resolve_commit(base)
                p_oid = plan['policy_sha']
                s_oid = plan['source_sha']
                t_oid = plan['tested_sha']
                if t_oid != s_oid:
                    if b_oid != p_oid:
                        arch_pairs_ok = False
                else:
                    anc_bp = subprocess.run(
                        ['git', 'merge-base', '--is-ancestor', b_oid, p_oid],
                        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                    ).returncode == 0
                    anc_ps = subprocess.run(
                        ['git', 'merge-base', '--is-ancestor', p_oid, s_oid],
                        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                    ).returncode == 0
                    if not (anc_bp and anc_ps):
                        arch_pairs_ok = False
                    else:
                        arch_proof_pairs = list(dict.fromkeys([(b_oid, s_oid), (p_oid, s_oid)]))
                        if p_oid != b_oid:
                            arch_all_paths = list(dict.fromkeys([*paths, *changed_paths(p_oid, s_oid)]))
                            if source_inputs and p_oid not in arch_source_inputs:
                                p_graph = cargo_graph(p_oid, config.get('generated_inputs', []))
                                p_sources = p_graph[2].pop('__rust_sources__', {})
                                if p_graph[2].get('__uncertain_module_sources__'):
                                    arch_pairs_ok = False
                                arch_source_inputs[p_oid] = {
                                    'sources': p_sources,
                                    'reverse': p_graph[1],
                                    'directories': {pkg: d for pkg, (d, _) in p_graph[0].items()},
                                    'manifests': {pkg: m for pkg, (_, m) in p_graph[0].items()},
                                    'symlink_sources': p_graph[2].get('__symlink_sources__', ()),
                                    'all_cargo_dirs': p_graph[2].get('__all_cargo_manifest_dirs__', ()),
                                }
            except (OSError, subprocess.CalledProcessError, ValueError, KeyError, TypeError):
                arch_pairs_ok = False
    fast_source_paths_clean = (
        base_fast_source_guards
        and arch_pairs_ok
        and bool(arch_all_paths)
        and not any(path in ('Cargo.toml', 'Cargo.lock', 'build.rs')
                    or path.endswith(('/Cargo.toml', '/Cargo.lock', '/build.rs')) for path in arch_all_paths)
        and not any(fnmatch.fnmatchcase(path, pattern) for path in arch_all_paths for pattern in CONTROL)
    )
    arch_paths_clean = base_arch_fast_guards and fast_source_paths_clean

    def _paths_strictly_in_direct_ordinary(info_dict, check_paths):
        dirs_map = info_dict.get('directories', {})
        has_root_pkg = '' in dirs_map.values()
        all_cdirs = sorted(
            {
                d
                for d in (*dirs_map.values(), *info_dict.get('all_cargo_dirs', ()))
                if isinstance(d, str) and (d or has_root_pkg)
            },
            key=len,
            reverse=True,
        )
        ord_dir_set = {
            dirs_map[pkg]
            for pkg in direct_ordinary_inputs
            if isinstance(dirs_map.get(pkg), str) and (dirs_map[pkg] or has_root_pkg)
        }
        if not ord_dir_set:
            return False
        for cp in check_paths:
            deepest = next((d for d in all_cdirs if (cp.startswith(d + '/') if d else True)), None)
            if deepest is None or deepest not in ord_dir_set:
                return False
        return True

    uncond_test_policy = False
    if (not clean_no_test_policy
            and fast_source_paths_clean
            and not scope_config_policy_changed
            and plan.get('test_policy_changed') is True
            and not plan.get('test_tier_downgrade_paths')
            and plan.get('fast_plan_exceptions') in ([test_policy_only_exc], [REQUIRED_TIER_POLICY_EXCEPTION])
            and isinstance(plan.get('test_policy_paths'), list)
            and bool(plan['test_policy_paths'])
            and set(plan['test_policy_paths']) <= set(arch_all_paths)
            and all(isinstance(p, str) and p.endswith('.rs')
                    and p != 'build.rs' and not p.endswith('/build.rs') for p in arch_all_paths)
            and bool(arch_source_inputs)):
        try:
            engine = _load_sibling_ci_engine()
            uncond_ok = bool(arch_proof_pairs)
            for before_ref, after_ref in arch_proof_pairs:
                if not uncond_ok:
                    break
                before_oid, after_oid = resolve_commit(before_ref), resolve_commit(after_ref)
                b_info = arch_source_inputs.get(before_oid)
                a_info = arch_source_inputs.get(after_oid)
                if not isinstance(b_info, dict) or not isinstance(a_info, dict):
                    uncond_ok = False
                    break
                for p in changed_paths(before_oid, after_oid):
                    if (p not in arch_all_paths or not p.endswith('.rs')
                            or p == 'build.rs' or p.endswith('/build.rs')):
                        uncond_ok = False
                        break
                    b_bytes = _git_regular_blob_bytes(before_oid, p)
                    a_bytes = _git_regular_blob_bytes(after_oid, p)
                    if b_bytes is None and a_bytes is None:
                        uncond_ok = False
                        break
                    if b_bytes is None and git('ls-tree', before_oid, '--', p).strip():
                        uncond_ok = False
                        break
                    if a_bytes is None and git('ls-tree', after_oid, '--', p).strip():
                        uncond_ok = False
                        break
                    b_text = '' if b_bytes is None else b_bytes.decode('utf-8')
                    a_text = '' if a_bytes is None else a_bytes.decode('utf-8')
                    if not engine.is_unconditional_test_only_rust_diff(b_text, a_text):
                        uncond_ok = False
                        break
                    for rev_bytes, info in ((b_bytes, b_info), (a_bytes, a_info)):
                        if rev_bytes is None:
                            continue
                        dirs_map = info.get('directories', {})
                        manifests_map = info.get('manifests', {})
                        sources_map = info.get('sources', {})
                        symlinks = set(info.get('symlink_sources', ()))
                        has_root_pkg = '' in dirs_map.values()
                        all_cdirs = sorted(
                            {
                                d
                                for d in (*dirs_map.values(), *info.get('all_cargo_dirs', ()))
                                if isinstance(d, str) and (d or has_root_pkg)
                            },
                            key=len,
                            reverse=True,
                        )
                        dir_to_pkg = {d: pkg for pkg, d in dirs_map.items() if isinstance(d, str)}
                        deepest_dir = next(
                            (d for d in all_cdirs if (p.startswith(d + '/') if d else True)),
                            None,
                        )
                        if deepest_dir is None or deepest_dir not in dir_to_pkg:
                            uncond_ok = False
                            break
                        owner_pkg, owner_dir = dir_to_pkg[deepest_dir], deepest_dir
                        if owner_pkg not in manifests_map:
                            uncond_ok = False
                            break
                        pkg_prefix = owner_dir + '/' if owner_dir else ''
                        child_prefixes = tuple(
                            d + '/'
                            for d in all_cdirs
                            if d and d != owner_dir and (not owner_dir or d.startswith(owner_dir + '/'))
                        )
                        pkg_sources = {}
                        for sp, sb in sources_map.items():
                            if (not pkg_prefix or sp.startswith(pkg_prefix)) and not sp.startswith(child_prefixes):
                                if sp in symlinks:
                                    uncond_ok = False
                                    break
                                pkg_sources[sp] = sb.decode('utf-8')
                        if not uncond_ok or not engine.package_rust_path_is_unconditional_or_cfg_test(
                            p, owner_dir, pkg_sources, manifests_map[owner_pkg]
                        ):
                            uncond_ok = False
                            break
                    if not uncond_ok:
                        break
            uncond_test_policy = uncond_ok
        except (OSError, subprocess.CalledProcessError, ValueError, UnicodeError, KeyError, TypeError):
            uncond_test_policy = False
    if (config.get('ordinary_unconditional_test_policy_version') == ORDINARY_UNCONDITIONAL_TEST_POLICY_VERSION
            and uncond_test_policy
            and 'oasis7_required' in plan['groups']
            and plan.get('ordinary_execution') != 'inline'
            and not {'fast_execution_version', 'ordinary_partition_version',
                     'ordinary_fast_targets', 'ordinary_full_fast_targets'}.intersection(plan)
            and bool(direct_ordinary_inputs)
            and bool(arch_source_inputs)
            and all(_paths_strictly_in_direct_ordinary(info, arch_all_paths)
                    for info in arch_source_inputs.values())
            and tested_source_supports_capability(
                plan, 'ordinary_unconditional_test_policy_version',
                ORDINARY_UNCONDITIONAL_TEST_POLICY_VERSION)):
        plan['ordinary_unconditional_test_policy_version'] = ORDINARY_UNCONDITIONAL_TEST_POLICY_VERSION
        plan['reasons'].append('proven unconditional/#[cfg(test)] ordinary test edits retain container image, '
                               'test_tier_required features, and Viewer snapshot reuse')
    add_ordinary_scale_contract(config, plan, paths, path_affected, comparisons or [(base, source)], source_inputs or {})
    plan['reasons'] = list(dict.fromkeys(plan['reasons']))
    complete_ordinary_partitions(config, plan)
    actual_extra_groups = set(plan['groups']) - required_groups
    actual_consumer_groups = {
        group: sorted(package for package in affected - inputs
                      if group in config['package_groups'].get(package, ()))
        for group in sorted(actual_extra_groups)
    }
    artifact_consumer_extra_groups = (
        set(config.get('artifact_consumer_extra_groups', ())) or set(_ARTIFACT_CONSUMER_EXTRA_GROUPS)
    )
    actual_native_consumers = (
        actual_extra_groups <= {'consensus', 'distfs', 'net', 'node'}
        and all(actual_consumer_groups.values())
        and not any(actual_extra_groups.intersection(groups) for groups in path_rules.values())
    )
    actual_artifact_consumers = (
        actual_extra_groups <= artifact_consumer_extra_groups
        and all(actual_consumer_groups.values())
        and not any(actual_extra_groups.intersection(groups) for groups in path_rules.values())
    )
    wasm_packages = plan.get('oasis7_required_wasm_packages')
    policy_wasm_set = wasm_pkgs
    expected_closure_wasm = set(inputs) & policy_wasm_set
    for info in (source_inputs or {}).values():
        present_inputs = inputs.intersection(info.get('manifests', ()))
        if present_inputs:
            expected_closure_wasm.update(
                reverse_consumers(present_inputs, info.get('reverse', {})) & policy_wasm_set
            )
    portable_wasm_covered = (
        isinstance(wasm_packages, list)
        and wasm_packages == sorted(set(wasm_packages))
        and set(wasm_packages) <= policy_wasm_set
    )
    is_v2_native_only = actual_native_consumers and not wasm_packages
    common_arch_fast_guards = base_arch_fast_guards and clean_no_test_policy
    base_ordinary_artifact_guards = (
        base_arch_fast_guards
        and 'fast_execution_version' not in plan and plan.get('ordinary_execution') != 'inline'
        and 'ordinary_fast_targets' not in plan
        and plan.get('ordinary_artifact_partition_version') in (1, 2)
        and plan.get('ordinary_controls_in_rust_baseline_version') == ORDINARY_CONTROLS_IN_RUST_BASELINE_VERSION
        and plan.get('ordinary_clippy_group') == 'rust_baseline'
        and plan.get('ordinary_wasm_group') == 'rust_baseline'
        and required_groups.issubset(plan['groups'])
        and portable_wasm_covered
    )
    common_ordinary_artifact_guards = base_ordinary_artifact_guards and clean_no_test_policy
    if (common_ordinary_artifact_guards
            and actual_artifact_consumers
            and (is_v2_native_only or set(wasm_packages) == expected_closure_wasm)
            and not any(fnmatch.fnmatchcase(path, pattern) for path in paths
                        for pattern in _all_support_profile_path_patterns(config))
            and inputs and inputs.issubset(required_ord)
            and tested_source_supports_capability(plan, 'architecture_artifact_build_policy_version',
                                                  ARCHITECTURE_ARTIFACT_BUILD_POLICY_VERSION)):
        # Version 3 is reserved as the baseline unknown-version fallback sentinel.
        policy_version = 2 if is_v2_native_only else 4
        architecture.update(build_policy_version=policy_version, build_policy='ordinary-targets')
        if actual_consumer_groups:
            architecture['consumer_groups'] = actual_consumer_groups
        plan['reasons'].append('all architecture inputs have mandatory ordinary artifact and strict Clippy coverage; '
                               'extra profile compilation stays in full, all dependency graphs remain required')
        plan['reasons'] = list(dict.fromkeys(plan['reasons']))
    elif (base_ordinary_artifact_guards
          and arch_paths_clean
          and (clean_no_test_policy or uncond_test_policy)
          and direct_ordinary_inputs
          and direct_ordinary_inputs.isdisjoint(set(_support_profiles(config)))):
        selected_sup_set = (
            set(plan.get('workspace_support_profiles', ()))
            if 'workspace_support' in plan['groups']
            else set()
        )
        active_extra = extra_inputs & selected_sup_set
        unwatched_extra = extra_inputs - active_extra
        sup_path_cfg = config.get('workspace_support_profile_paths', {})
        v56_extra_inputs_ok = True
        if extra_inputs:
            v56_extra_inputs_ok = (
                bool(arch_source_inputs)
                and extra_inputs <= set(_support_profiles(config))
                and extra_inputs.isdisjoint(policy_wasm_set)
                and all(
                    isinstance(sup_path_cfg.get(sp), list)
                    and bool(sup_path_cfg[sp])
                    and all(isinstance(pat, str) and pat for pat in sup_path_cfg[sp])
                    and not any(fnmatch.fnmatchcase(path, pat) for path in arch_all_paths for pat in sup_path_cfg[sp])
                    for sp in unwatched_extra
                )
            )
            if v56_extra_inputs_ok:
                try:
                    for arch_ref in {plan['policy_sha'], plan['tested_sha']}:
                        raw_arch = _git_regular_blob_bytes(arch_ref, 'scripts/cargo-dev-architecture.json')
                        if raw_arch is None:
                            continue
                        arch_doc = json.loads(raw_arch.decode('utf-8'))
                        if not isinstance(arch_doc, dict) or not isinstance(arch_doc.get('rules'), list):
                            v56_extra_inputs_ok = False
                            break
                        arch_roots = {
                            identity['name']
                            for rule in arch_doc['rules']
                            if isinstance(rule, dict) and isinstance(rule.get('roots'), list)
                            for identity in rule['roots']
                            if isinstance(identity, dict) and isinstance(identity.get('name'), str)
                        }
                        if not extra_inputs.isdisjoint(arch_roots):
                            v56_extra_inputs_ok = False
                            break
                except (OSError, subprocess.CalledProcessError, ValueError, UnicodeError, TypeError):
                    v56_extra_inputs_ok = False
            for info in arch_source_inputs.values():
                if not v56_extra_inputs_ok:
                    break
                manifests_map = info.get('manifests', {})
                dirs_map = info.get('directories', {})
                rev_map = info.get('reverse', {})
                present_extra = extra_inputs & set(manifests_map)
                if any(rev_map.get(pkg) for pkg in present_extra):
                    v56_extra_inputs_ok = False
                    break
                if not _paths_strictly_in_direct_ordinary(info, arch_all_paths):
                    v56_extra_inputs_ok = False
                    break
                for pkg in present_extra:
                    pkg_dir = dirs_map.get(pkg)
                    if (not isinstance(pkg_dir, str) or not pkg_dir
                            or any(path == pkg_dir or path.startswith(pkg_dir + '/') for path in arch_all_paths)):
                        v56_extra_inputs_ok = False
                        break
        elif uncond_test_policy or unwatched_extra:
            # Ensure every changed file sits strictly inside direct_ordinary_inputs across all compared trees.
            v56_extra_inputs_ok = bool(arch_source_inputs) and all(
                _paths_strictly_in_direct_ordinary(info, arch_all_paths)
                for info in arch_source_inputs.values()
            )
        v56_support_paths_ok = (
            not any(fnmatch.fnmatchcase(path, pattern) for path in arch_all_paths
                    for patterns in config.get('workspace_member_non_cargo_support_paths', {}).values()
                    for pattern in patterns)
            and not any(fnmatch.fnmatchcase(path, pattern) for path in arch_all_paths
                        for sp, patterns in sup_path_cfg.items()
                        if sp not in active_extra
                        for pattern in patterns)
        )
        expected_v56_wasm = set(direct_ordinary_inputs) & policy_wasm_set
        for info in arch_source_inputs.values():
            present_ord = direct_ordinary_inputs.intersection(info.get('manifests', ()))
            if present_ord:
                expected_v56_wasm.update(
                    reverse_consumers(present_ord, info.get('reverse', {})) & policy_wasm_set
                )
        v56_allowed_extra = artifact_consumer_extra_groups | {'workspace_support'}
        v56_consumer_groups = {
            group: sorted(
                package
                for package in ((affected - direct_ordinary_inputs - unwatched_extra)
                                if group == 'workspace_support'
                                else (affected - extra_inputs))
                if group in config['package_groups'].get(package, ())
            )
            for group in sorted(actual_extra_groups)
        }
        v56_consumers_ok = (
            actual_extra_groups <= v56_allowed_extra
            and all(v56_consumer_groups.values())
            and not any(actual_extra_groups.intersection(groups) for groups in path_rules.values())
        )
        if (v56_extra_inputs_ok
                and v56_support_paths_ok
                and v56_consumers_ok
                and set(wasm_packages) == expected_v56_wasm
                and tested_source_supports_capability(plan, 'architecture_artifact_build_policy_version',
                                                      ARCHITECTURE_ARTIFACT_BUILD_POLICY_VERSION)):
            bp_ver = 5 if (clean_no_test_policy and not unwatched_extra) else 6
            architecture.update(build_policy_version=bp_ver, build_policy='ordinary-targets')
            if v56_consumer_groups:
                architecture['consumer_groups'] = v56_consumer_groups
            plan['reasons'].append('all direct ordinary architecture inputs have mandatory artifact/Clippy coverage '
                                   'and inferred standalone support readers remain audited; '
                                   'extra profile compilation stays in full, all dependency graphs remain required')
            plan['reasons'] = list(dict.fromkeys(plan['reasons']))
    if ('build_policy' not in architecture and 'build_policy_version' not in architecture
            and arch_paths_clean
            and (clean_no_test_policy or uncond_test_policy)
            and config.get('ordinary_artifact_partition_version') == 2
            and config.get('ordinary_controls_in_rust_baseline_version') == ORDINARY_CONTROLS_IN_RUST_BASELINE_VERSION
            and inputs
            and 'rust_baseline' in plan['groups']
            and tested_source_supports_capability(plan, 'architecture_artifact_build_policy_version',
                                                  ARCHITECTURE_ARTIFACT_BUILD_POLICY_VERSION)):
        tpt_ver = 1 if clean_no_test_policy else 2
        architecture.update(test_profile_tiering_version=tpt_ver, test_profile_tiering='defer-full-tests')
        plan['reasons'].append('targeted fast source plan retains all architecture dependency graphs and '
                               'production/required-test profile checks; full-tier test profile checks defer to full')
        plan['reasons'] = list(dict.fromkeys(plan['reasons']))
    plan.update(fleet_health_subcontracts(config, chosen, affected, path_rules,
                                          full=conservative, additions=additions))
    postgres_execution_proof(config, plan)
    policy_owner_packages = (_policy_path_owner_packages(policy_paths, set(eff_caps), feature_owners)
                             if policy_paths else None)
    return materialize_execution_contracts(config, plan, policy_owner_packages=policy_owner_packages)


def validate_local_inputs(base, source_head, test_head, local_inputs):
    """Validate captured trees before selection's conservative error fallback.

    The caller owns the temporary object store and captures file bytes. This
    adapter reads those immutable objects without writing an index or commit.
    Changes are provenance, never a caller-controlled replacement for Git diff.
    """
    fields = {'schema_version', 'source_sha', 'index_tree', 'worktree_tree', 'changes'}
    if (not isinstance(local_inputs, dict) or set(local_inputs) != fields
            or type(local_inputs['schema_version']) is not int
            or local_inputs['schema_version'] != LOCAL_INPUTS_VERSION):
        raise ValueError('invalid local input snapshot schema')
    for field in ('source_sha', 'index_tree', 'worktree_tree'):
        if (not isinstance(local_inputs[field], str)
                or re.fullmatch(r'[0-9a-f]{40}', local_inputs[field]) is None):
            raise ValueError('invalid local input snapshot identity: ' + field)
    try:
        source = resolve_commit(source_head)
        if source != local_inputs['source_sha'] or source != resolve_commit('HEAD'):
            raise ValueError('local input source must match the current real HEAD')
        if test_head is not None and resolve_commit(test_head) != source:
            raise ValueError('local input snapshots do not accept a tested merge')
        # The base is always a commit, even if a caller reuses a tree's OID.
        base = resolve_commit(base)
        for field in ('index_tree', 'worktree_tree'):
            if git('cat-file', '-t', local_inputs[field]).strip() != b'tree':
                raise ValueError('local input snapshot is not a tree: ' + field)
        comparisons = [(base, source), (source, local_inputs['index_tree']),
                       (local_inputs['index_tree'], local_inputs['worktree_tree'])]
        compared_paths = [changed_paths(before, after) for before, after in comparisons]
    except (OSError, subprocess.CalledProcessError) as error:
        raise ValueError('cannot read immutable local input snapshot') from error

    def valid_path(path):
        return (isinstance(path, str) and bool(path) and not posixpath.isabs(path)
                and '\0' not in path and posixpath.normpath(path) == path
                and not any(part in ('.', '..', '.git') for part in path.split('/')))

    changes = local_inputs['changes']
    origins = {'committed', 'staged', 'unstaged', 'untracked', 'referenced'}
    by_origin = {origin: set() for origin in origins}
    recorded_paths = []
    if not isinstance(changes, list):
        raise ValueError('local input changes must be an array')
    for change in changes:
        if (not isinstance(change, dict)
                or not {'origin', 'status', 'path'} <= set(change)
                or set(change) - {'origin', 'status', 'path', 'old_path'}
                or not isinstance(change['origin'], str) or change['origin'] not in origins
                or not isinstance(change['status'], str)
                or re.fullmatch(r'[AMDT]|[RC](?:[0-9]{1,3})?|\?\??', change['status']) is None
                or not valid_path(change['path'])
                or ('old_path' in change and not valid_path(change['old_path']))
                or (change['status'].startswith(('R', 'C')) and 'old_path' not in change)):
            raise ValueError('invalid local input change record')
        endpoints = [change['path'], *([change['old_path']] if 'old_path' in change else [])]
        by_origin[change['origin']].update(endpoints)
        recorded_paths.extend(endpoints)
    for paths, allowed in zip(compared_paths, ({'committed'}, {'staged'},
                                              {'unstaged', 'untracked', 'referenced'})):
        missing = set(paths) - set().union(*(by_origin[origin] for origin in allowed))
        if missing:
            raise ValueError('local input provenance omits Git diff paths: ' + json.dumps(sorted(missing)))
    return dict(local_inputs, comparisons=comparisons,
                compared_paths=list(dict.fromkeys(path for paths in compared_paths for path in paths)),
                paths=list(dict.fromkeys([*(path for paths in compared_paths for path in paths),
                                         *recorded_paths])))


def select(config, base, source_head, test_head=None, additions=(), profile=None,
           formal_inventory=None, policy_ref=None, local_inputs=None, *, ci_hotfix=False):
    if ci_hotfix:
        if profile != 'pr-fast':
            raise ValueError('--ci-hotfix requires --profile pr-fast')
        if local_inputs is not None or additions:
            raise ValueError('--ci-hotfix does not accept local input snapshots or additional group requests')
    if local_inputs is None:
        return _select(config, base, source_head, test_head, additions, profile,
                       formal_inventory, policy_ref, ci_hotfix=ci_hotfix)
    snapshot = validate_local_inputs(base, source_head, test_head, local_inputs)
    if policy_ref is not None:
        try:
            policy_ref = resolve_commit(policy_ref)
        except (OSError, subprocess.CalledProcessError) as error:
            raise ValueError('local input policy must be a real commit') from error
    token = _LOCAL_INPUT_TREES.set(frozenset((snapshot['index_tree'], snapshot['worktree_tree'])))
    try:
        plan = _select(config, snapshot['comparisons'][0][0], snapshot['worktree_tree'], None, additions, profile,
                       formal_inventory, policy_ref, snapshot)
    finally:
        _LOCAL_INPUT_TREES.reset(token)
    # The driver still executes the current worktree of this real source commit;
    # tree identities are separate evidence, never fictitious source commits.
    source = snapshot['source_sha']
    plan['architecture'].update(source=source, tested=source)
    if profile is not None:
        plan.update(source_sha=source, tested_sha=source)
    plan['local_inputs'] = {key: value for key, value in snapshot.items() if key != 'paths'}
    plan['reasons'].append('immutable local input union: committed, staged, unstaged, untracked and referenced paths')
    return plan


def _select(config, base, source_head, test_head=None, additions=(), profile=None,
            formal_inventory=None, policy_ref=None, snapshot=None, *, ci_hotfix=False):
    validate_config(config)
    ord_pkg_set = set(_ordinary_packages(config))
    sup_profiles = _support_profiles(config)
    python_inputs = python_control_inputs(config)
    groups = set(config['groups'])
    chosen = {'baseline'}
    reasons = ['baseline always runs']
    paths = []
    affected = set()
    architecture_inputs = set()
    unknown_paths = []
    full = False
    support_rule = False
    path_support_profiles = set()
    path_affected = {}
    path_rules = {}
    feature_owners = {}
    feature_manifests = {}
    test_target_roots = {}
    source_inputs = {}
    policy_comparisons = snapshot['comparisons'] if snapshot is not None else [(base, source_head)]
    scope_config_slice = None
    member_manifests = {}
    observe_dependency_kinds = False
    dependency_shadow_roots = {}
    try:
        # Push/source-only checks retain the event range. For PR merge checks,
        # exclude target history already present in the actual first parent.
        graph_refs = ([base, snapshot['source_sha'], snapshot['index_tree'], snapshot['worktree_tree']]
                      if snapshot is not None else [base, source_head, test_head or source_head])
        paths = snapshot['paths'] if snapshot is not None else changed_paths(base, source_head)
        try:
            if test_head and test_head != source_head:
                source_oid = git('rev-parse', source_head + '^{commit}').decode().strip()
                base_oid = git('rev-parse', base + '^{commit}').decode().strip()
                parents = git('show', '-s', '--format=%P', test_head).decode().split()
                if len(parents) != 2 or parents[1] != source_oid:
                    raise ValueError('tested commit is not a target/source merge')
                target = parents[0]
                if git('merge-base', base_oid, target).decode().strip() != base_oid:
                    raise ValueError('event base is not an ancestor of tested target')
                forks = git('merge-base', '--all', target, source_oid).decode().split()
                if len(forks) != 1:
                    raise ValueError('ambiguous source/target merge base')
                source_base = forks[0]
                paths = list(dict.fromkeys(changed_paths(source_base, source_oid)
                                           + changed_paths(target, test_head)))
                policy_comparisons = [(source_base, source_oid), (target, test_head)]
                graph_refs.extend([source_base, target])
        except (OSError, subprocess.CalledProcessError, ValueError, KeyError, TypeError) as error:
            full = True
            reasons.append('uncertain tested merge inputs: ' + str(error))
        graphs = []
        private_rules = [rule for rule in config.get('ordinary_fast_component_rules', ())
                         if set(rule['targets']).intersection(config.get('ordinary_unit_test_targets', ()))]
        private_scan = (profile in ('pr-fast', 'main-fast') and not full and not additions
                        and config.get('ordinary_unit_test_contract_version') == 1 and bool(paths)
                        and all(path.endswith('.rs') and any(
                            any(fnmatch.fnmatchcase(path, pattern) for pattern in rule['match'])
                            and not any(fnmatch.fnmatchcase(path, pattern) for pattern in rule['exclude'])
                            for rule in private_rules) for path in paths))
        source_cache = GitSourceCache(private_test_contract=private_scan)
        if any(path == _PRISTINE_RING or path.startswith(_PRISTINE_RING + '/') for path in paths):
            widened_ring = (
                _widened_main_fast_vendor_steps(base, policy_ref, source_head, test_head)
                if profile == 'main-fast' and len(policy_comparisons) == 1 else None
            )
            if widened_ring and widened_ring[3]:
                for previous, candidate, step_policy, historical in widened_ring[3]:
                    _verify_ring_transition(previous, candidate, step_policy, source_cache,
                                            historical_step=historical)
            else:
                for previous, candidate in policy_comparisons:
                    _verify_ring_transition(previous, candidate, policy_ref or base, source_cache)
        for ref in dict.fromkeys(graph_refs):
            try:
                graph = cargo_graph(ref, config.get('generated_inputs', []), source_cache=source_cache,
                                    policy_ref=policy_ref or base)
                graphs.append(graph)
                sources = graph[2].pop('__rust_sources__', {})
                if profile is not None:
                    if graph[2].get('__uncertain_module_sources__'):
                        full = True
                        reasons.extend('uncertain Rust module input: ' + path
                                       for path in sorted(graph[2]['__uncertain_module_sources__']))
                    _record_ref_graph_inputs(
                        config, resolve_commit(ref), graph, sources, ord_pkg_set,
                        feature_manifests, test_target_roots, source_inputs,
                    )
            except ScopedVendorTopologyError:
                raise
            except (OSError, subprocess.CalledProcessError, ValueError, KeyError, TypeError) as error:
                # Keep usable graphs to establish ownership even when another
                # registered input cannot be parsed. Uncertainty is not registration.
                full = True
                reasons.append('uncertain Git/dependency inputs: ' + str(error))
        reported_embeds = False
        governance_registrations = additive_governance_registration(config, policy_comparisons, paths)
        if profile in ('pr-fast', 'main-fast') and not full:
            scope_config_slice = scoped_scope_config_groups(config, policy_comparisons, paths)
            standalone_manifests = standalone_cargo_manifest_selection(
                config, graphs, graph_refs, policy_comparisons, paths)
            member_manifests = workspace_member_cargo_manifest_selection(
                config, graphs, graph_refs, policy_comparisons, paths, standalone_manifests)
            scoped_lock_exempt_embeds = _scoped_lock_exempt_embedded_owners(
                config, graphs, graph_refs, policy_comparisons, paths, member_manifests)
        else:
            scope_config_slice = None
            standalone_manifests = {}
            member_manifests = {}
            scoped_lock_exempt_embeds = frozenset()
        candidate_added_rules = (
            scope_config_slice[2] if scope_config_slice is not None
            else (extract_candidate_added_rules(config, policy_comparisons, paths)
                  if profile in ('pr-fast', 'main-fast') else ())
        )
        candidate_added_gov_tests = (
            scope_config_slice[3] if scope_config_slice is not None else frozenset()
        )
        dependency_shadow_roots = {}
        observe_dependency_kinds = (profile in ('pr-fast', 'main-fast') and not full and not additions
                                    and bool(paths) and all(path.endswith('.rs') for path in paths))
        for path in paths:
            path_affected[path] = set()
            path_rules[path] = set()
            feature_owners[path] = set()
            controlled = any(fnmatch.fnmatchcase(path, pattern) for pattern in CONTROL)
            scoped_groups = config.get('scoped_control_paths', {}).get(path)
            if scoped_groups is not None:
                chosen.update(scoped_groups)
                path_rules[path].update(scoped_groups)
                support_rule |= 'workspace_support' in scoped_groups
                reasons.append('scoped CI control changed: ' + path)
            elif path == 'scripts/ci-tests.sh' and governance_registrations:
                chosen.add('workflow_governance')
                path_rules[path].add('workflow_governance')
                reasons.append('proved additive diagnostic test registration: '
                               + ', '.join(governance_registrations))
            elif path == 'scripts/ci-required-scope.json' and scope_config_slice is not None:
                chosen.update(scope_config_slice[0])
                path_rules[path].update(scope_config_slice[0])
                support_rule |= 'workspace_support' in scope_config_slice[0]
                reasons.append('scoped ordinary CI configuration slice changed: ' + path)
            elif path in candidate_added_gov_tests and scope_config_slice is not None:
                chosen.add('workflow_governance')
                path_rules[path].add('workflow_governance')
                reasons.append('same-PR controlled governance test registration: ' + path)
            elif path in standalone_manifests:
                manifest_groups, manifest_profiles = standalone_manifests[path]
                chosen.update(manifest_groups)
                path_rules[path].update(manifest_groups)
                path_support_profiles.update(manifest_profiles)
                reasons.append('scoped standalone Cargo manifest/lockfile changed: ' + path)
            elif path in member_manifests:
                manifest_groups, manifest_owners = member_manifests[path]
                chosen.update(manifest_groups)
                path_rules[path].update(manifest_owners and manifest_groups or manifest_groups)
                for manifests, reverse, _ in graphs:
                    present_owners = manifest_owners.intersection(manifests)
                    if present_owners:
                        architecture_inputs.update(present_owners)
                        affected.update(present_owners)
                        affected.update(reverse_consumers(present_owners, reverse))
                        path_affected[path].update(present_owners)
                        path_affected[path].update(reverse_consumers(present_owners, reverse))
                reasons.append('scoped workspace member Cargo manifest/lockfile changed: ' + path)
            elif controlled:
                full = True
                reasons.append('shared build or CI control changed: ' + path)
            contract_groups = python_inputs.get(path, {})
            if contract_groups:
                chosen.update(contract_groups)
                path_rules[path].update(contract_groups)
                support_rule |= 'workspace_support' in contract_groups
                reasons.append('trusted Python control contract input changed: ' + path)
            matched = controlled or bool(contract_groups)
            non_cargo_support_profiles = _matching_non_cargo_support_profiles(config, path)
            exempt_embeds = scoped_lock_exempt_embeds if path == 'Cargo.lock' else frozenset()
            for graph_index, (manifests, reverse, embedded) in enumerate(graphs):
                direct = {name for name, (directory, _) in manifests.items()
                          if directory and path.startswith(directory + '/')}
                owners = set() if non_cargo_support_profiles else set(direct)
                owners.update(set(embedded.get(path, ())) - exempt_embeds)
                registered_owners = set(owners)
                imported_readers = {reader for directory, readers in embedded.get('__library_readers__', {}).items()
                                    if (not directory or path.startswith(directory + '/')) for reader in readers}
                owners.update(imported_readers)
                if owners:
                    feature_owners[path].update(owners)
                    # Inferred directory readers widen tests; they do not register new inputs.
                    matched |= bool(registered_owners)
                    leaf = all(independent_target_input(path, *manifests[n]) for n in owners) and not any(
                        (not d or path.startswith(d + '/')) for d in embedded.get('__library_directories__', ()))
                    # An external fixture has no direct source owner; its readers
                    # determine whether reverse consumers are affected.
                    direct_for_library = set() if non_cargo_support_profiles else direct
                    library_owners = (
                        (set() if leaf else direct_for_library)
                        | imported_readers
                        | (set(embedded.get('__library_embeds__', {}).get(path, set())) - exempt_embeds)
                    )
                    architecture_inputs.update(owners)
                    if observe_dependency_kinds and library_owners:
                        dependency_shadow_roots.setdefault(graph_index, set()).update(library_owners)
                    affected.update(owners)
                    affected.update(reverse_consumers(library_owners, reverse))
                    path_affected[path].update(owners)
                    path_affected[path].update(reverse_consumers(library_owners, reverse))
            for rule in config['rules']:
                if (any(fnmatch.fnmatchcase(path, pattern) for pattern in rule['match'])
                        and not any(fnmatch.fnmatchcase(path, pattern) for pattern in rule.get('exclude', []))):
                    matched = True
                    chosen.update(rule.get('groups', []))
                    path_rules[path].update(rule.get('groups', []))
                    support_rule |= 'workspace_support' in rule.get('groups', [])
                    full |= rule.get('full', False)
                    reasons.append(rule['reason'] + ': ' + path)
            if not matched and candidate_added_rules:
                try:
                    is_newly_added = bool(policy_comparisons) and all(
                        _git_regular_blob_bytes(before, path) is None
                        and _git_regular_blob_bytes(after, path) is not None
                        for before, after in policy_comparisons
                    )
                except (OSError, subprocess.CalledProcessError, ValueError, UnicodeError):
                    is_newly_added = False
                if is_newly_added:
                    for rule in candidate_added_rules:
                        if _rule_matches_path(rule, path):
                            matched = True
                            chosen.update(rule['groups'])
                            chosen.add('workflow_governance')
                            path_rules[path].update(rule['groups'])
                            support_rule |= 'workspace_support' in rule['groups']
                            reasons.append('same-PR controlled rule registration (' + rule['reason'] + '): ' + path)
            # Add an audited cross-package test consumer without flattening the
            # support group. This does not register ownership for unknown paths.
            if not (path == 'Cargo.toml' and path in standalone_manifests):
                for support_profile, patterns in config.get('workspace_support_profile_paths', {}).items():
                    if any(fnmatch.fnmatchcase(path, pattern) for pattern in patterns):
                        chosen.add('workspace_support')
                        path_support_profiles.add(support_profile)
                        reasons.append('workspace support profile consumer ' + support_profile + ': ' + path)
            for support_profile in non_cargo_support_profiles:
                matched = True
                chosen.add('workspace_support')
                path_support_profiles.add(support_profile)
                reasons.append('workspace member non-Cargo support profile consumer ' + support_profile + ': ' + path)
            if any(embedded.get('__unresolved_embed__') for _, _, embedded in graphs) and not any(
                    directory and path.startswith(directory + '/') for manifests, _, _ in graphs
                    for directory, _ in manifests.values()):
                full = True
                reasons.append('unresolved embedded consumer input: ' + path)
                if not reported_embeds:
                    reasons.extend('unresolved Rust embed: ' + detail for detail in sorted({
                        detail for _, _, embedded in graphs
                        for detail in embedded.get('__unresolved_embed_sources__', ())}))
                    reported_embeds = True
            if not matched:
                unknown_paths.append(path)
        for package in sorted(affected):
            mapped = config['package_groups'].get(package)
            if not mapped:
                full = True
                reasons.append('unmapped consumer: ' + package)
            else:
                chosen.update(mapped)
        if affected:
            chosen.add('rust_baseline')
            reasons.append('changed packages and reverse consumers: ' + ', '.join(sorted(affected)))
        if governance_registrations and (affected or chosen - {'baseline', 'workflow_governance'}):
            full = True
            reasons.append('diagnostic registration mixed with product or other validation inputs')
    except ScopedVendorTopologyError:
        raise
    except (OSError, subprocess.CalledProcessError, ValueError, KeyError, TypeError) as error:
        full = True
        reasons.append('uncertain Git/dependency inputs: ' + str(error))
    if unknown_paths and profile == 'main-fast' and snapshot is None and policy_ref is not None:
        try:
            base_oid = resolve_commit(base)
            policy_oid = resolve_commit(policy_ref)
            source_oid = resolve_commit(source_head)
            test_oid = resolve_commit(test_head or source_head)
            if base_oid != policy_oid and subprocess.run(
                ['git', 'merge-base', '--is-ancestor', base_oid, policy_oid],
                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            ).returncode == 0:
                cfg_cache = {}

                def load_hist_cfg(rev):
                    if rev not in cfg_cache:
                        raw = _git_regular_blob_bytes(rev, 'scripts/ci-required-scope.json')
                        try:
                            cfg_cache[rev] = _strict_json_object(raw) if raw is not None else None
                        except (ValueError, UnicodeError):
                            cfg_cache[rev] = None
                    return cfg_cache[rev]

                remaining_unknown = []
                for path in unknown_paths:
                    if (not git('--literal-pathspecs', 'ls-tree', base_oid, '--', path).strip()
                            or any(git('--literal-pathspecs', 'ls-tree', rev, '--', path).strip()
                                   for rev in {policy_oid, source_oid, test_oid})):
                        remaining_unknown.append(path)
                        continue
                    deletions = git(
                        '--literal-pathspecs', 'log', '--first-parent', '--no-renames',
                        '--diff-filter=D', '--format=%H', f'{base_oid}..{policy_oid}', '--', path,
                    ).decode('utf-8', 'replace').splitlines()
                    if not deletions:
                        remaining_unknown.append(path)
                        continue
                    all_authorized = True
                    hist_groups = set()
                    hist_full = False
                    hist_support_profiles = set()
                    for del_oid in deletions:
                        auth_oid = resolve_commit(f'{del_oid}^1')
                        if subprocess.run(
                            ['git', 'merge-base', '--is-ancestor', base_oid, auth_oid],
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                        ).returncode != 0:
                            all_authorized = False
                            break
                        hist_cfg = load_hist_cfg(auth_oid)
                        if hist_cfg is None:
                            all_authorized = False
                            break
                        hist_control = hist_cfg.get('control_paths', ())
                        hist_scoped = hist_cfg.get('scoped_control_paths', {})
                        hist_py = (python_control_inputs(hist_cfg)
                                   if isinstance(hist_cfg.get('python_control_contracts'), dict) else {})
                        hist_rules = hist_cfg.get('rules', ())
                        hist_support = hist_cfg.get('workspace_support_profile_paths', {})
                        matched_hist = False
                        if (isinstance(hist_control, list)
                                and any(isinstance(p, str) and fnmatch.fnmatchcase(path, p) for p in hist_control)):
                            matched_hist = True
                            hist_full = True
                        if isinstance(hist_scoped, dict) and isinstance(hist_scoped.get(path), list):
                            matched_hist = True
                            hist_groups.update(hist_scoped[path])
                        if path in hist_py:
                            matched_hist = True
                            hist_groups.update(hist_py[path])
                        if isinstance(hist_rules, list):
                            for rule in hist_rules:
                                if (isinstance(rule, dict)
                                        and isinstance(rule.get('match'), list)
                                        and any(isinstance(p, str) and fnmatch.fnmatchcase(path, p) for p in rule['match'])
                                        and not any(isinstance(p, str) and fnmatch.fnmatchcase(path, p)
                                                    for p in rule.get('exclude', ()))):
                                    matched_hist = True
                                    hist_groups.update(rule.get('groups', ()))
                                    hist_full |= bool(rule.get('full', False))
                        if not matched_hist:
                            all_authorized = False
                            break
                        if isinstance(hist_support, dict):
                            hist_sup_set = set(_support_profiles(hist_cfg)) | set(sup_profiles)
                            for support_profile, patterns in hist_support.items():
                                if (support_profile in hist_sup_set and isinstance(patterns, list)
                                        and any(isinstance(p, str) and fnmatch.fnmatchcase(path, p) for p in patterns)):
                                    hist_groups.add('workspace_support')
                                    hist_support_profiles.add(support_profile)
                    if not all_authorized:
                        remaining_unknown.append(path)
                        continue
                    path_support_profiles.update(hist_support_profiles)
                    if (hist_full
                            or any(not isinstance(g, str) or g not in groups for g in hist_groups)):
                        full = True
                        reasons.append('historical retired path group fallback in main-fast range: ' + path)
                    else:
                        chosen.update(hist_groups)
                        path_rules[path].update(hist_groups)
                        support_rule |= 'workspace_support' in hist_groups
                        reasons.append('bridged historical retired path in main-fast range: ' + path)
                unknown_paths = remaining_unknown
        except (OSError, subprocess.CalledProcessError, ValueError, KeyError, TypeError, UnicodeError):
            pass
    if unknown_paths:
        raise UnknownInputsError(unknown_paths)
    if not full and observe_dependency_kinds:
        kind_shadow = dependency_kind_shadow_reason(graphs, dependency_shadow_roots)
        if kind_shadow is not None:
            reasons.append(kind_shadow)
    shadow_reason = feature_policy_shadow_reason(paths, policy_comparisons, policy_ref or base)
    if shadow_reason is not None:
        reasons.append(shadow_reason)
    retirement_owners = None
    if profile in ('pr-fast', 'main-fast') and not full and not additions and snapshot is None:
        retirement_owners = feature_registry_manifest_retirement(
            paths, policy_comparisons, policy_ref or base, member_manifests, graphs)
        if retirement_owners:
            reasons.append(f'feature registry manifest retirement proof shadow: '
                           f'owners={len(retirement_owners)}; routing unchanged')
    python_controls = python_control_plan(config, paths)
    if python_controls.get('python_control_paths'):
        chosen.add('workflow_governance')
        reasons.append('trusted Python control contracts run in workflow_governance')
    if ci_hotfix:
        full = False
        affected = set()
        architecture_inputs = set()
        support_rule = False
        path_support_profiles = set()
        path_affected = {path: set() for path in paths}
        path_rules = {path: set() for path in paths}
        feature_owners = {path: set() for path in paths}
        scope_config_slice = None
        member_manifests = {}
        retirement_owners = None
        chosen = {'baseline', 'workflow_governance'}
        python_control_set = set(python_controls.get('python_control_paths', ()))
        for owner, spec in config.get('python_control_contracts', {}).items():
            if owner in python_control_set or python_control_set.intersection(spec.get('tests', ())):
                if isinstance(spec, dict) and spec.get('group') in groups:
                    chosen.add(spec['group'])
        reasons.append('authorized ci-hotfix fast lane: narrowed to control-plane baseline and workflow_governance')
    if full:
        chosen = set(groups)
        reasons.append('ordinary required fallback')
    if 'packaging_contracts' in chosen:
        chosen.add('macos_package_contract')
    if not set(additions).issubset(groups):
        raise ValueError('additional request names unknown group')
    chosen.update(additions)
    if 'packaging_contracts' in chosen:
        chosen.add('macos_package_contract')
    resources = sorted({resource for group in chosen for resource in config['resources'][group]})
    support_profiles = []
    if 'workspace_support' in chosen:
        support_profiles = sorted(set(affected).intersection(sup_profiles) | path_support_profiles)
        # Non-package rules and explicit group requests retain the complete group.
        # Control/uncertain inputs must never narrow the old command inventory.
        unmapped_support = any(
            'workspace_support' in config['package_groups'].get(package, [])
            and package not in sup_profiles for package in affected)
        if full or support_rule or unmapped_support or not support_profiles or 'workspace_support' in additions:
            support_profiles = sorted(sup_profiles)
    plan = {'groups': sorted(chosen), 'resources': resources,
            'architecture': {'version': 1, 'mode': 'full' if (not ci_hotfix and (full or additions or any(
                fnmatch.fnmatchcase(path, 'scripts/cargo-dev*') for path in paths))) else 'targeted',
                'packages': sorted(architecture_inputs), 'base': base, 'source': source_head,
                'tested': test_head or source_head},
            'workspace_support_profiles': support_profiles,
            'workspace_support_profile_version': 1,
            'reasons': list(dict.fromkeys(reasons)), 'scope': 'full' if full else 'targeted'}
    plan.update(python_controls)
    plan.update(fleet_health_subcontracts(config, chosen, affected, path_rules,
                                          full=full, additions=additions))
    if profile is not None:
        if profile not in ('pr-fast', 'main-fast'):
            raise ValueError('select requires a fast execution profile')
        plan = fast_plan(config, plan, base, source_head, test_head, [] if ci_hotfix else paths, affected,
                         path_affected, path_rules, additions, profile, formal_inventory, policy_ref,
                         policy_comparisons, feature_owners, feature_manifests, test_target_roots, source_inputs,
                         scope_config_policy_changed=bool(scope_config_slice and scope_config_slice[1]),
                         member_manifest_paths=sorted(member_manifests))
        plan['windows_qualification'] = windows_qualification_contract(plan)
        if ci_hotfix:
            plan['ci_hotfix_override'] = True
        elif not route_feature_policy_scope(
            config, plan, paths, affected, graphs, graph_refs,
            policy_comparisons, source_inputs, member_manifests,
            additions=additions, snapshot=snapshot,
        ):
            route_feature_registry_retirement(
                config, plan, retirement_owners, affected, graphs,
                policy_comparisons, source_inputs,
            )
    return plan


def explain_plan_fallbacks(plan):
    scope = plan.get('scope')
    if scope == 'explicit-full':
        tier = 'explicit-full'
    elif scope == 'full':
        tier = 'scope-full'
    elif plan.get('ordinary_execution') == 'inline':
        tier = 'targeted-inline'
    elif plan.get('ordinary_artifact_partition_version') == 2:
        tier = 'targeted-artifact-v2-container'
    elif 'oasis7_required' in plan.get('groups', ()):
        tier = 'targeted-artifact-v1-host'
    else:
        tier = 'targeted-non-ordinary'
    test_policy_changed = bool(plan.get('test_policy_changed'))
    exceptions = list(plan.get('fast_plan_exceptions', ()))
    risk_targets = plan.get('ordinary_risk_targets')
    result = {
        'execution_tier': tier,
        'is_fallback': (
            tier in ('scope-full', 'targeted-artifact-v1-host')
            or test_policy_changed
            or bool(exceptions)
            or bool(risk_targets)
        ),
        'scope': scope,
        'test_policy_changed': test_policy_changed,
        'test_policy_paths': list(plan.get('test_policy_paths', ())),
        'ordinary_risk_targets': risk_targets,
        'fast_plan_exceptions': exceptions,
        'groups': list(plan.get('groups', ())),
        'ordinary_partitions': plan.get('ordinary_partitions'),
        'architecture_build_policy': plan.get('architecture', {}).get('build_policy', 'matrix'),
        'reasons': list(plan.get('reasons', ())),
    }
    return result



def windows_qualification_contract(plan):
    """Snapshot the legacy platform inputs independently of architecture builds.

    This first wire version preserves the old routing exactly. A later policy
    can narrow architecture builds without weakening Windows qualification.
    """
    architecture = plan.get('architecture')
    packages = architecture.get('packages') if isinstance(architecture, dict) else None
    known = (plan.get('scope') == 'targeted' and isinstance(architecture, dict)
             and type(architecture.get('version')) is int and architecture['version'] == 1
             and architecture.get('mode') == 'targeted' and isinstance(packages, list)
             and all(isinstance(p, str) and p for p in packages)
             and len(packages) == len(set(packages)))
    return {'version': 1, 'mode': 'targeted' if known else 'full',
            'packages': sorted(packages) if known else []}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base-ref')
    parser.add_argument('--head-ref', required=True, help='source HEAD')
    parser.add_argument('--test-ref', help='actual tested merge/tree commit')
    parser.add_argument('--profile', choices=EXECUTION_PROFILES)
    parser.add_argument('--policy-ref', help='fixed trusted workflow/policy commit')
    parser.add_argument('--local-inputs', help='versioned immutable local snapshot JSON; changed-files profiles only')
    parser.add_argument('--formal-config', default=str(Path(__file__).with_name('ci-formal-process-suites.json')))
    parser.add_argument('--config', default=str(Path(__file__).with_name('ci-required-scope.json')))
    parser.add_argument('--add-group', action='append', default=[])
    parser.add_argument('--ci-hotfix', action='store_true',
                        help='authorized PR control-plane fast lane')
    parser.add_argument('--github-output')
    parser.add_argument('--output')
    parser.add_argument('--explain-fallbacks', action='store_true',
                        help='write structured fallback diagnostics JSON to stderr')
    args = parser.parse_args()
    config = json.loads(Path(args.config).read_text())
    try:
        local_inputs = json.loads(Path(args.local_inputs).read_text()) if args.local_inputs else None
        if args.local_inputs and local_inputs is None:
            raise ValueError('invalid local input snapshot schema')
        formal_inventory = (json.loads(Path(args.formal_config).read_text())
                            if args.profile and Path(args.formal_config).is_file() else None)
        if args.profile in ('periodic-full', 'candidate-full'):
            if local_inputs is not None:
                raise ValueError('full inventory does not accept local input snapshots')
            if args.add_group:
                raise ValueError('full inventory does not accept additional group requests')
            if args.ci_hotfix:
                raise ValueError('full inventory does not accept --ci-hotfix')
            plan = full_plan(config, args.profile, args.head_ref, args.test_ref,
                             args.policy_ref or args.base_ref, formal_inventory)
        else:
            if not args.base_ref:
                raise ValueError('--base-ref is required for changed-files planning')
            plan = select(config, args.base_ref, args.head_ref, args.test_ref, args.add_group,
                          args.profile, formal_inventory, args.policy_ref, local_inputs,
                          ci_hotfix=args.ci_hotfix)
    except (UnknownInputsError, TestPolicyError, ValueError, OSError) as error:
        parser.exit(2, f"CI scope planning failed: {error}\n")
    encoded = json.dumps(plan, ensure_ascii=True, separators=(',', ':'))
    if args.output:
        Path(args.output).write_text(encoded + '\n')
    if args.github_output:
        with Path(args.github_output).open('a') as output:
            output.write('plan=' + encoded + '\n')
            for group in config['groups']:
                output.write(f'run_{group}=' + str(group in plan['groups']).lower() + '\n')
            # This job is independently routed; all legacy workload obligations
            # stay selected until a replacement proves profile coverage.
            architecture = plan['scope'] in ('full', 'explicit-full') or 'rust_baseline' in plan['groups']
            output.write('run_rust_architecture=' + str(architecture).lower() + '\n')
            if args.profile:
                output.write('ordinary_partitions=' + json.dumps(plan.get('ordinary_partitions', ['all']), separators=(',', ':')) + '\n')
                output.write('workspace_support_partitions=' + json.dumps(plan.get('workspace_support_partitions', ['all']), separators=(',', ':')) + '\n')
                output.write('workspace_support_host=' + str(workspace_support_requires_host(plan, config)).lower() + '\n')
                output.write('formal_shards=' + json.dumps(plan['formal_shards'], separators=(',', ':')) + '\n')
                output.write('command_center_package=' + str(plan['command_center_package']).lower() + '\n')
    if args.explain_fallbacks:
        sys.stderr.write(json.dumps(explain_plan_fallbacks(plan), indent=2, ensure_ascii=False) + '\n')
    print(encoded)


if __name__ == '__main__':
    main()
