#!/usr/bin/env python3
"""Inspect declared boundaries and root-specific Cargo graphs; never edit locks.

Metadata supplies identities and declarations only. Cargo tree selects each
root's graph; cargo check cross-checks compilation units including host tools.
"""
import argparse
import fnmatch
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import posixpath
import re
import subprocess
import sys
import tomllib
import time

VERSION = 1
KINDS = {None: 'normal', 'build': 'build', 'dev': 'dev'}


class InspectionError(Exception):
    pass


def registry_retirement_supported(root, plan, architecture, members, tested_head):
    """Validate compatibility of the trusted planner's versioned retirement route.

    This is not an independent retirement proof. Unknown or inconsistent
    contracts must retain the full matrix, without ordinary-build deferrals.
    """
    if 'registry_retirement_version' not in architecture:
        return True
    qualification = plan.get('windows_qualification')
    inputs = architecture.get('packages')
    groups = plan.get('groups')
    if (type(architecture['registry_retirement_version']) is not int
            or architecture['registry_retirement_version'] != 1
            or type(architecture.get('version')) is not int or architecture['version'] != 1
            or architecture.get('mode') != 'targeted'
            or 'feature_policy_scope_version' in architecture
            or 'build_policy' in architecture or 'build_policy_version' in architecture
            or 'test_profile_tiering' in architecture or 'test_profile_tiering_version' in architecture
            or plan.get('scope') != 'targeted'
            or plan.get('execution_profile') not in ('pr-fast', 'main-fast')
            or not isinstance(qualification, dict)
            or type(qualification.get('version')) is not int
            or qualification != {'version': 1, 'mode': 'full', 'packages': []}
            or not isinstance(groups, list) or any(not isinstance(g, str) for g in groups)
            or not {'rust_baseline', 'cargo_tooling_contracts'}.issubset(groups)
            or not isinstance(inputs, list) or not inputs
            or any(not isinstance(p, str) for p in inputs)
            or len(inputs) != len(set(inputs))
            or not set(inputs).issubset({p['name'] for p in members})):
        return False
    for key in ('source', 'tested', 'policy'):
        value = plan.get(key + '_sha')
        if not isinstance(value, str) or not re.fullmatch(r'[0-9a-f]{40}', value):
            return False
    if (architecture.get('tested') != tested_head or plan['tested_sha'] != tested_head
            or architecture.get('source') != plan['source_sha']):
        return False
    path = 'scripts/ci-required-scope.json'
    field = 'architecture_registry_retirement_version'
    try:
        for ref in {plan['policy_sha'], tested_head}:
            entry = run(root, ['git', 'ls-tree', ref, '--', path]).strip()
            if not re.fullmatch(r'100644 blob [0-9a-f]{40}\t' + re.escape(path), entry):
                return False
            config = json.loads(run(root, ['git', 'show', f'{ref}:{path}']))
            if (not isinstance(config, dict) or type(config.get(field)) is not int
                    or config[field] != 1):
                return False
    except (InspectionError, OSError, ValueError, TypeError):
        return False
    return True


def feature_policy_scope_supported(root, plan, architecture, members, tested_head):
    """Validate compatibility of the trusted planner's versioned feature-policy scope route.

    Unknown, malformed, mixed-capability or un-deployed contracts must retain
    the complete architecture matrix without ordinary-build or tiering deferrals.
    """
    if 'feature_policy_scope_version' not in architecture:
        return True
    qualification = plan.get('windows_qualification')
    inputs = architecture.get('packages')
    groups = plan.get('groups')
    if (type(architecture['feature_policy_scope_version']) is not int
            or architecture['feature_policy_scope_version'] != 1
            or type(architecture.get('version')) is not int or architecture['version'] != 1
            or architecture.get('mode') != 'targeted'
            or 'registry_retirement_version' in architecture
            or 'build_policy' in architecture or 'build_policy_version' in architecture
            or 'test_profile_tiering' in architecture or 'test_profile_tiering_version' in architecture
            or plan.get('scope') != 'targeted'
            or plan.get('execution_profile') not in ('pr-fast', 'main-fast')
            or not isinstance(inputs, list) or not inputs
            or any(not isinstance(p, str) for p in inputs)
            or inputs != sorted(set(inputs))
            or not set(inputs).issubset({p['name'] for p in members})
            or not isinstance(qualification, dict)
            or type(qualification.get('version')) is not int
            or qualification != {'version': 1, 'mode': 'targeted', 'packages': inputs}
            or not isinstance(groups, list) or any(not isinstance(g, str) for g in groups)
            or not {'rust_baseline', 'cargo_tooling_contracts'}.issubset(groups)):
        return False
    for key in ('source', 'tested', 'policy'):
        value = plan.get(key + '_sha')
        if not isinstance(value, str) or not re.fullmatch(r'[0-9a-f]{40}', value):
            return False
    if (architecture.get('tested') != tested_head or plan['tested_sha'] != tested_head
            or architecture.get('source') != plan['source_sha']):
        return False
    path = 'scripts/ci-required-scope.json'
    field = 'architecture_feature_policy_scope_version'
    try:
        for ref in {plan['policy_sha'], tested_head}:
            entry = run(root, ['git', 'ls-tree', ref, '--', path]).strip()
            if not re.fullmatch(r'100644 blob [0-9a-f]{40}\t' + re.escape(path), entry):
                return False
            config = json.loads(run(root, ['git', 'show', f'{ref}:{path}']))
            if (not isinstance(config, dict) or type(config.get(field)) is not int
                    or config[field] != 1):
                return False
    except (InspectionError, OSError, ValueError, TypeError):
        return False
    return True


def _trusted_support_profiles(policy_config):
    caps = policy_config.get('package_capabilities')
    if isinstance(caps, dict):
        return {
            pkg for pkg, entry in caps.items()
            if isinstance(entry, dict) and isinstance(entry.get('support_profile'), dict)
        }
    raw_sup = policy_config.get('workspace_support_profiles')
    if isinstance(raw_sup, list) and all(isinstance(p, str) and p for p in raw_sup):
        return set(raw_sup)
    grp_map = policy_config.get('package_groups', {})
    if isinstance(grp_map, dict):
        return {
            pkg for pkg, grps in grp_map.items()
            if isinstance(grps, list) and 'workspace_support' in grps
        }
    return set()


def _is_ancestor(root, ancestor, descendant):
    env = dict(os.environ, CARGO_TERM_COLOR='never')
    env.pop('RUSTC_WRAPPER', None)
    res = subprocess.run(
        ['git', 'merge-base', '--is-ancestor', ancestor, descendant],
        cwd=root, env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    )
    if res.returncode == 0:
        return True
    if res.returncode == 1:
        return False
    raise InspectionError(f'git merge-base --is-ancestor failed: {res.stderr[-4000:]}')


def _diff_changed_paths(root, before, after):
    records = run(root, ['git', 'diff', '--name-status', '--find-renames', '-z', before, after]).split('\0')
    if records.pop() != '':
        raise ValueError('incomplete name-status diff')
    result = []
    while records:
        status = records.pop(0)
        count = 2 if status.startswith(('R', 'C')) else 1
        if len(records) < count:
            raise ValueError('incomplete rename record')
        for _ in range(count):
            result.append(records.pop(0))
    return result


_TEST_POLICY_ONLY_EXCEPTION = (
    'test execution policy changed; full features and independent retirement review required'
)
_REQUIRED_TIER_POLICY_EXCEPTION = (
    'test execution policy changed; required tier locked and architecture profile compile retained'
)
_ALLOWED_UNCONDITIONAL_POLICY_EXCEPTIONS = frozenset((
    _TEST_POLICY_ONLY_EXCEPTION,
    _REQUIRED_TIER_POLICY_EXCEPTION,
))


def _has_allowed_unconditional_policy_exception(selected):
    excs = selected.get('fast_plan_exceptions')
    return (
        'test_tier_downgrade_paths' not in selected
        and isinstance(excs, list)
        and len(excs) == 1
        and excs[0] in _ALLOWED_UNCONDITIONAL_POLICY_EXCEPTIONS
    )
_RUST_SOURCE_GRAPH_CACHE = {}


def _load_rust_source_graph(root):
    candidates = [
        Path(__file__).resolve().parent / 'ci_engine' / 'rust_source_graph.py',
        root / 'scripts' / 'ci_engine' / 'rust_source_graph.py',
    ]
    for candidate in candidates:
        if candidate.is_file():
            resolved = candidate.resolve()
            cached = _RUST_SOURCE_GRAPH_CACHE.get(resolved)
            if cached is None:
                spec = importlib.util.spec_from_file_location('architecture_rust_source_graph', resolved)
                module = importlib.util.module_from_spec(spec)
                spec.loader.exec_module(module)
                _RUST_SOURCE_GRAPH_CACHE[resolved] = module
                cached = module
            return cached
    raise InspectionError('missing scripts/ci_engine/rust_source_graph.py tokenizer')


def _validated_comparison_pairs(root, architecture, selected):
    base_raw = architecture.get('base')
    policy_raw = selected.get('policy_sha')
    source_raw = selected.get('source_sha')
    tested_raw = selected.get('tested_sha')
    for label, val in (('base', base_raw), ('policy', policy_raw), ('source', source_raw), ('tested', tested_raw)):
        if not isinstance(val, str) or not re.fullmatch(r'[0-9a-f]{40}|[0-9a-f]{64}', val):
            raise ValueError('invalid v5 commit identity: ' + label)
    base_oid = run(root, ['git', 'rev-parse', '--verify', base_raw + '^{commit}']).strip()
    policy_oid = run(root, ['git', 'rev-parse', '--verify', policy_raw + '^{commit}']).strip()
    source_oid = run(root, ['git', 'rev-parse', '--verify', source_raw + '^{commit}']).strip()
    tested_oid = run(root, ['git', 'rev-parse', '--verify', tested_raw + '^{commit}']).strip()
    if (base_oid, policy_oid, source_oid, tested_oid) != (base_raw, policy_raw, source_raw, tested_raw):
        raise ValueError('non-canonical v5 commit OID')
    if tested_oid != source_oid:
        parents = run(root, ['git', 'show', '-s', '--format=%P', tested_oid]).split()
        if len(parents) != 2 or parents[1] != source_oid:
            raise ValueError('tested commit is not a target/source merge')
        target = parents[0]
        if base_oid != policy_oid or not _is_ancestor(root, policy_oid, target):
            raise ValueError('v5 merge base/policy mismatch')
        forks = run(root, ['git', 'merge-base', '--all', target, source_oid]).split()
        if len(forks) != 1:
            raise ValueError('ambiguous v5 source/target merge base')
        pairs = [(forks[0], source_oid), (target, tested_oid)]
    else:
        if not _is_ancestor(root, base_oid, policy_oid) or not _is_ancestor(root, policy_oid, source_oid):
            raise ValueError('v5 base/policy/source ancestry mismatch')
        pairs = list(dict.fromkeys([(base_oid, source_oid), (policy_oid, source_oid)]))
    paths = []
    for before, after in pairs:
        paths.extend(_diff_changed_paths(root, before, after))
    return pairs, list(dict.fromkeys(paths))


def _v5_comparison_paths(root, architecture, selected):
    return _validated_comparison_pairs(root, architecture, selected)[1]


def _run_bytes(root, command, stdin_bytes=None):
    env = dict(os.environ, CARGO_TERM_COLOR='never')
    env.pop('RUSTC_WRAPPER', None)
    res = subprocess.run(
        command, cwd=root, env=env, input=stdin_bytes,
        stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    )
    if res.returncode:
        err = res.stderr.decode('utf-8', 'replace')[-4000:]
        raise ValueError(f'{command!r}: {err}')
    return res.stdout


def _batch_read_utf8_blobs(root, oid_list):
    if not oid_list:
        return {}
    unique = list(dict.fromkeys(oid_list))
    payload = ('\n'.join(unique) + '\n').encode('ascii')
    raw = _run_bytes(root, ['git', 'cat-file', '--batch'], stdin_bytes=payload)
    out = {}
    pos = 0
    n = len(raw)
    for expected_oid in unique:
        nl = raw.find(b'\n', pos)
        if nl < 0:
            raise ValueError('truncated git cat-file --batch header')
        hdr = raw[pos:nl].decode('ascii', 'replace').split()
        if len(hdr) != 3 or hdr[0] != expected_oid or hdr[1] != 'blob':
            raise ValueError('unexpected git cat-file --batch object: ' + ' '.join(hdr))
        size = int(hdr[2])
        body_start = nl + 1
        body_end = body_start + size
        if body_end + 1 > n or raw[body_end:body_end + 1] != b'\n':
            raise ValueError('corrupt git cat-file --batch frame')
        out[expected_oid] = raw[body_start:body_end].decode('utf-8')
        pos = body_end + 1
    return out


def _git_regular_utf8_at(root, rev, path):
    raw = _run_bytes(root, ['git', 'ls-tree', '-z', rev, '--', path])
    if not raw:
        return None, ''
    entries = [e for e in raw.split(b'\0') if e]
    if len(entries) != 1:
        raise ValueError('ambiguous git ls-tree entry for ' + path)
    meta, entry_path = entries[0].split(b'\t', 1)
    if entry_path.decode('utf-8') != path:
        raise ValueError('mismatched git ls-tree path for ' + path)
    mode, obj_type, oid = meta.decode('ascii').split(' ')
    if mode not in ('100644', '100755') or obj_type != 'blob':
        raise ValueError('non-regular git entry in test policy diff: ' + path)
    text = _batch_read_utf8_blobs(root, [oid])[oid]
    return mode, text


def _rev_workspace_index(root, rev, rev_cache):
    cached = rev_cache.get(rev)
    if cached is not None:
        return cached
    raw = _run_bytes(root, ['git', 'ls-tree', '-r', '-z', rev])
    entries = {}
    for rec in raw.split(b'\0'):
        if not rec:
            continue
        meta, p_bytes = rec.split(b'\t', 1)
        p_str = p_bytes.decode('utf-8')
        mode, obj_type, oid = meta.decode('ascii').split(' ')
        entries[p_str] = (mode, obj_type, oid)
    if 'Cargo.toml' not in entries:
        raise ValueError('missing root Cargo.toml at ' + rev)
    rmode, rtype, roid = entries['Cargo.toml']
    if rmode not in ('100644', '100755') or rtype != 'blob':
        raise ValueError('non-regular root Cargo.toml at ' + rev)
    root_toml = tomllib.loads(_batch_read_utf8_blobs(root, [roid])[roid])
    ws = root_toml.get('workspace')
    cand_manifest_dirs = [
        posixpath.dirname(p) for p in entries
        if p == 'Cargo.toml' or p.endswith('/Cargo.toml')
    ]
    member_dirs = []
    if isinstance(ws, dict) and isinstance(ws.get('members'), list):
        excludes = ws.get('exclude', []) if isinstance(ws.get('exclude'), list) else []
        for cdir in cand_manifest_dirs:
            if not cdir:
                continue
            if any(isinstance(pat, str) and fnmatch.fnmatchcase(cdir, pat.rstrip('/')) for pat in ws['members']):
                if not any(isinstance(ex, str) and fnmatch.fnmatchcase(cdir, ex.rstrip('/')) for ex in excludes):
                    member_dirs.append(cdir)
    if isinstance(root_toml.get('package'), dict):
        member_dirs.append('')
    member_dirs = sorted(set(member_dirs), key=len, reverse=True)
    manifest_oids = []
    for mdir in member_dirs:
        mpath = f'{mdir}/Cargo.toml' if mdir else 'Cargo.toml'
        mmode, mtype, moid = entries[mpath]
        if mmode not in ('100644', '100755') or mtype != 'blob':
            raise ValueError('non-regular member Cargo.toml: ' + mpath)
        manifest_oids.append(moid)
    blob_texts = _batch_read_utf8_blobs(root, manifest_oids)
    manifests_by_dir = {}
    for mdir in member_dirs:
        mpath = f'{mdir}/Cargo.toml' if mdir else 'Cargo.toml'
        manifests_by_dir[mdir] = tomllib.loads(blob_texts[entries[mpath][2]])
    all_cargo_dirs = sorted(
        {
            cdir
            for cdir in cand_manifest_dirs
            if cdir or isinstance(root_toml.get('package'), dict)
        },
        key=len,
        reverse=True,
    )
    cached = {
        'entries': entries,
        'all_cargo_dirs': all_cargo_dirs,
        'member_dirs': member_dirs,
        'manifests_by_dir': manifests_by_dir,
        'pkg_sources': {},
    }
    rev_cache[rev] = cached
    return cached


def _package_sources_for_path_at_rev(root, rev, path, rev_cache):
    idx = _rev_workspace_index(root, rev, rev_cache)
    deepest_dir = next(
        (cdir for cdir in idx['all_cargo_dirs'] if (path.startswith(cdir + '/') if cdir else True)),
        None,
    )
    if deepest_dir is None or deepest_dir not in idx['manifests_by_dir']:
        raise ValueError('changed Rust file does not belong to a workspace member: ' + path)
    owner_dir = deepest_dir
    if owner_dir not in idx['pkg_sources']:
        prefix = owner_dir + '/' if owner_dir else ''
        child_prefixes = tuple(
            cdir + '/'
            for cdir in idx['all_cargo_dirs']
            if cdir and cdir != owner_dir and (not owner_dir or cdir.startswith(owner_dir + '/'))
        )
        rs_paths = []
        rs_oids = []
        for ep, (emode, etype, eoid) in idx['entries'].items():
            if (not prefix or ep.startswith(prefix)) and not ep.startswith(child_prefixes) and ep.endswith('.rs'):
                if emode not in ('100644', '100755') or etype != 'blob':
                    raise ValueError('non-regular Rust source in package: ' + ep)
                rs_paths.append(ep)
                rs_oids.append(eoid)
        texts = _batch_read_utf8_blobs(root, rs_oids)
        idx['pkg_sources'][owner_dir] = {
            ep: texts[idx['entries'][ep][2]] for ep in rs_paths
        }
    return owner_dir, idx['manifests_by_dir'][owner_dir], idx['pkg_sources'][owner_dir]


def _verify_unconditional_test_policy_plan(root, architecture, selected):
    if (selected.get('test_policy_changed') is not True
            or not _has_allowed_unconditional_policy_exception(selected)):
        raise ValueError('unconditional test policy proof requires exact test_policy_changed exception')
    policy_paths = selected.get('test_policy_paths')
    if (not isinstance(policy_paths, list) or not policy_paths
            or len(policy_paths) != len(set(policy_paths))
            or any(not isinstance(p, str) or not p.endswith('.rs')
                   or p == 'build.rs' or p.endswith('/build.rs') for p in policy_paths)):
        raise ValueError('invalid test_policy_paths for unconditional test policy proof')
    pairs, changed = _validated_comparison_pairs(root, architecture, selected)
    if (not changed or not set(policy_paths) <= set(changed)
            or any(not p.endswith('.rs') or p == 'build.rs' or p.endswith('/build.rs') for p in changed)):
        raise ValueError('comparison paths violate unconditional Rust test policy constraints')
    rsg = _load_rust_source_graph(root)
    rev_cache = {}
    for before_oid, after_oid in pairs:
        for p in _diff_changed_paths(root, before_oid, after_oid):
            if not p.endswith('.rs') or p == 'build.rs' or p.endswith('/build.rs'):
                raise ValueError('non-Rust or build.rs change in test policy diff: ' + p)
            b_mode, b_text = _git_regular_utf8_at(root, before_oid, p)
            a_mode, a_text = _git_regular_utf8_at(root, after_oid, p)
            if b_mode is None and a_mode is None:
                raise ValueError('empty diff entry for ' + p)
            if not rsg.is_unconditional_test_only_rust_diff(b_text, a_text):
                raise ValueError('conditional compilation gate changed or encloses edit: ' + p)
            for rev_oid, rev_mode in ((before_oid, b_mode), (after_oid, a_mode)):
                if rev_mode is None:
                    continue
                owner_dir, owner_manifest, pkg_sources = _package_sources_for_path_at_rev(
                    root, rev_oid, p, rev_cache
                )
                if not rsg.package_rust_path_is_unconditional_or_cfg_test(
                    p, owner_dir, pkg_sources, owner_manifest
                ):
                    raise ValueError('changed test source lacks unconditional/#[cfg(test)] target route: ' + p)
    return changed


def _policy_arch_rule_roots(root, policy_sha):
    try:
        mode, raw = _git_regular_utf8_at(root, policy_sha, 'scripts/cargo-dev-architecture.json')
    except ValueError:
        return set()
    if mode is None:
        return set()
    doc = json.loads(raw)
    if not isinstance(doc, dict) or not isinstance(doc.get('rules'), list):
        raise ValueError('invalid policy_sha cargo-dev-architecture.json')
    return {
        identity['name']
        for rule in doc['rules']
        if isinstance(rule, dict) and isinstance(rule.get('roots'), list)
        for identity in rule['roots']
        if isinstance(identity, dict) and isinstance(identity.get('name'), str)
    }


def ordinary_target_build_policy(root, plan, architecture, packages, members, *, clean=True, rule_roots=()):
    """Validate the BASE-owned contract before deferring any profile build."""
    if 'build_policy_version' not in architecture:
        return False
    version = architecture['build_policy_version']
    if type(version) is not int:
        raise InspectionError('invalid architecture build policy version')
    # Version 3 is reserved as the baseline unknown-version fallback sentinel.
    if version not in (1, 2, 4, 5, 6):
        return False
    if (architecture.get('build_policy') != 'ordinary-targets'
            or type(architecture.get('version')) is not int or architecture['version'] != 1
            or architecture.get('mode') != 'targeted'
            or 'feature_policy_scope_version' in architecture
            or (version in (5, 6) and ('registry_retirement_version' in architecture
                                       or 'test_profile_tiering' in architecture
                                       or 'test_profile_tiering_version' in architecture))):
        raise InspectionError('invalid ordinary-targets architecture policy')
    try:
        spec = importlib.util.spec_from_file_location('architecture_test_artifacts',
                                                      Path(__file__).with_name('ci-test-artifacts.py'))
        artifacts = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(artifacts)
        artifacts.ROOT = root
        selected = artifacts.fast_plan(plan)
        if selected is None:
            raise ValueError('ordinary-targets requires a valid fast plan')
        allow_v6_test_policy = (
            version == 6
            and selected.get('test_policy_changed') is True
            and _has_allowed_unconditional_policy_exception(selected)
        )
        required_empty = (
            ('fast_plan_exceptions', 'formal_suites', 'oasis7_required_wasm_packages')
            if version in (1, 2)
            else ('formal_suites',)
            if allow_v6_test_policy
            else ('fast_plan_exceptions', 'formal_suites')
        )
        if (selected.get('scope') != 'targeted'
                or selected.get('execution_profile') not in ('pr-fast', 'main-fast')
                or not {'baseline', 'rust_baseline', 'oasis7_required'}.issubset(selected['groups'])
                or len(selected['groups']) != len(set(selected['groups']))
                or (not allow_v6_test_policy and selected.get('test_policy_changed') is not False)
                or 'ordinary_full_fast_targets' in selected
                or any(selected.get(key) != [] for key in required_empty)):
            raise ValueError('ordinary-targets requires the complete bounded fast plan without extra matrices')
        for key in ('source', 'tested'):
            value = selected.get(key + '_sha')
            if not isinstance(value, str) or architecture.get(key) != value:
                raise ValueError('architecture and execution plan disagree on ' + key)
        artifacts.validate_plan_identity(selected)
        inputs = architecture.get('packages')
        if (not isinstance(inputs, list) or not inputs
                or any(not isinstance(package, str) or not package for package in inputs)
                or len(inputs) != len(set(inputs))):
            raise ValueError('ordinary fast target owners do not cover every direct architecture input')
        policy_config = None
        if version == 1:
            if (selected.get('fast_execution_version') != 1
                    or selected.get('ordinary_execution') != 'inline'):
                raise ValueError('ordinary-targets v1 requires inline fast execution')
            targets = artifacts.ordinary_fast_targets(selected)
            if not targets:
                raise ValueError('ordinary-targets requires a complete fast target inventory')
            covered_owners = {target['package'] for target in targets}
        else:
            policy = selected.get('policy_sha')
            if ('fast_execution_version' in selected
                    or selected.get('ordinary_execution') == 'inline'
                    or 'ordinary_fast_targets' in selected
                    or selected.get('ordinary_artifact_partition_version') not in (1, 2)
                    or selected.get('ordinary_controls_in_rust_baseline_version') != 1
                    or selected.get('ordinary_clippy_group') != 'rust_baseline'
                    or selected.get('ordinary_wasm_group') != 'rust_baseline'
                    or not isinstance(policy, str) or not re.fullmatch(r'[0-9a-f]{40}|[0-9a-f]{64}', policy)):
                raise ValueError('ordinary-targets v2 requires the complete artifact-mode fast plan')
            # Bind both capability and ordinary required package inventory to fixed BASE policy.
            policy_config = json.loads(run(root, ['git', 'show', policy + ':scripts/ci-required-scope.json']))
            if (not isinstance(policy_config, dict)
                    or policy_config.get('architecture_artifact_build_policy_version') != 1):
                raise ValueError('ordinary-targets v2 requires trusted policy capability')
            policy_required = policy_config.get('oasis7_required_packages')
            if (not isinstance(policy_required, list) or not policy_required
                    or any(not isinstance(pkg, str) or not pkg for pkg in policy_required)
                    or len(policy_required) != len(set(policy_required))):
                raise ValueError('invalid trusted oasis7_required_packages')
            tested_required = artifacts.load_oasis7_required_packages(root / 'scripts/ci-required-scope.json')
            required_list = artifacts.plan_list(
                selected,
                'oasis7_required_packages',
                sorted(set(policy_required).intersection(tested_required)),
            )
            covered_owners = set(required_list)
            if version in (4, 5, 6):
                wasm_packages = selected.get('oasis7_required_wasm_packages')
                policy_wasm = policy_config.get('oasis7_required_wasm_packages')
                trusted_wasm = (
                    set(policy_wasm).intersection(artifacts.PORTABLE_REQUIRED_PACKAGES)
                    if isinstance(policy_wasm, list)
                    and all(isinstance(pkg, str) and pkg for pkg in policy_wasm)
                    else None
                )
                if (trusted_wasm is None
                        or not isinstance(wasm_packages, list)
                        or any(not isinstance(pkg, str) or not pkg for pkg in wasm_packages)
                        or wasm_packages != sorted(set(wasm_packages))
                        or not set(wasm_packages) <= trusted_wasm):
                    raise ValueError('ordinary-targets v4/v5/v6 requires trusted portable WASM package coverage')
        unwatched_extra = set()
        active_extra = set()
        if version in (5, 6):
            trusted_support = _trusted_support_profiles(policy_config)
            direct_ordinary_inputs = set(inputs) & covered_owners
            extra_inputs = set(inputs) - covered_owners
            if not direct_ordinary_inputs or not direct_ordinary_inputs.isdisjoint(trusted_support):
                raise ValueError('ordinary fast target owners do not cover every direct ordinary architecture input')
            v56_pairs, v56_changed_paths = _validated_comparison_pairs(root, architecture, selected)
            if allow_v6_test_policy:
                _verify_unconditional_test_policy_plan(root, architecture, selected)
                expanded_owners = artifacts._policy_expanded_packages(selected)
                if expanded_owners is None or not expanded_owners <= direct_ordinary_inputs:
                    raise ValueError('ordinary-targets v6 test policy paths must map to covered ordinary inputs')
            member_dirs = {
                p['name']: Path(p['manifest_path']).resolve().parent.relative_to(root.resolve()).as_posix()
                for p in members
            }
            if version == 6:
                ord_member_dirs = [member_dirs[pkg] for pkg in direct_ordinary_inputs if pkg in member_dirs]
                if not ord_member_dirs or not all(
                    any((p.startswith(d + '/') if d and d != '.' else True) for d in ord_member_dirs)
                    for p in v56_changed_paths
                ):
                    raise ValueError('ordinary-targets v6 changed paths must belong to direct ordinary inputs')
                v6_rev_cache = {}
                for before_oid, after_oid in v56_pairs:
                    for p in _diff_changed_paths(root, before_oid, after_oid):
                        for rev_oid in (before_oid, after_oid):
                            idx = _rev_workspace_index(root, rev_oid, v6_rev_cache)
                            if p not in idx['entries']:
                                continue
                            deepest = next(
                                (cdir for cdir in idx['all_cargo_dirs'] if (p.startswith(cdir + '/') if cdir else True)),
                                None,
                            )
                            pkg_tbl = idx['manifests_by_dir'].get(deepest, {}).get('package', {}) if deepest is not None else {}
                            if (
                                deepest is None
                                or deepest not in idx['manifests_by_dir']
                                or not isinstance(pkg_tbl, dict)
                                or pkg_tbl.get('name') not in direct_ordinary_inputs
                            ):
                                raise ValueError('ordinary-targets v6 changed path falls outside direct ordinary workspace member: ' + p)
            non_cargo_map = policy_config.get('workspace_member_non_cargo_support_paths', {})
            support_path_map = policy_config.get('workspace_support_profile_paths', {})
            selected_support = selected.get('workspace_support_profiles')
            if 'workspace_support' in selected['groups']:
                if (not isinstance(selected_support, list) or not selected_support
                        or any(not isinstance(p, str) or not p for p in selected_support)
                        or len(selected_support) != len(set(selected_support))):
                    raise ValueError('invalid selected workspace_support_profiles')
                active_extra = extra_inputs & set(selected_support)
            unwatched_extra = extra_inputs - active_extra
            if version == 5 and unwatched_extra:
                raise ValueError('ordinary-targets v5 extra inputs require selected standalone support coverage')
            if extra_inputs:
                effective_roots = set(rule_roots) | _policy_arch_rule_roots(root, selected['policy_sha'])
                if (not extra_inputs <= trusted_support
                        or not extra_inputs.isdisjoint(trusted_wasm)
                        or not extra_inputs.isdisjoint(effective_roots)):
                    raise ValueError('ordinary-targets v5/v6 extra inputs require non-root standalone support coverage')
                for sp in unwatched_extra:
                    patterns = support_path_map.get(sp) if isinstance(support_path_map, dict) else None
                    if (not isinstance(patterns, list) or not patterns
                            or any(not isinstance(pat, str) or not pat for pat in patterns)
                            or any(fnmatch.fnmatchcase(p, pat) for p in v56_changed_paths for pat in patterns)):
                        raise ValueError('ordinary-targets v6 unwatched support reader requires non-matching audited support paths')
                if any(
                    p == member_dirs[pkg] or p.startswith(member_dirs[pkg] + '/')
                    for pkg in extra_inputs
                    if pkg in member_dirs
                    for p in v56_changed_paths
                ):
                    raise ValueError('ordinary-targets v5/v6 extra inputs cannot have direct package directory changes')
            if (any(fnmatch.fnmatchcase(p, pattern) for p in v56_changed_paths
                    for patterns in (non_cargo_map.values() if isinstance(non_cargo_map, dict) else ())
                    if isinstance(patterns, list) for pattern in patterns if isinstance(pattern, str))
                    or any(fnmatch.fnmatchcase(p, pattern) for p in v56_changed_paths
                           for sp, patterns in (support_path_map.items() if isinstance(support_path_map, dict) else ())
                           if sp not in active_extra and isinstance(patterns, list)
                           for pattern in patterns if isinstance(pattern, str))):
                raise ValueError('ordinary-targets v5/v6 excludes cross-package or non-Cargo support path contracts')
        else:
            trusted_support = set()
            direct_ordinary_inputs = set(inputs)
            extra_inputs = set()
            if not set(inputs) <= covered_owners:
                raise ValueError('ordinary fast target owners do not cover every direct architecture input')
        extra_groups = set(selected['groups']) - {'baseline', 'rust_baseline', 'oasis7_required'}
        allowed_extra = (
            {'consensus', 'distfs', 'net', 'node'}
            if version in (1, 2)
            else {'consensus', 'distfs', 'net', 'node', 'viewer_js_required',
                  'pixel_world_bridge', 'fleet_health'}
            if version == 4
            else {'consensus', 'distfs', 'net', 'node', 'viewer_js_required',
                  'pixel_world_bridge', 'fleet_health', 'workspace_support'}
        )
        if version == 4 and not selected['oasis7_required_wasm_packages'] and extra_groups <= {'consensus', 'distfs', 'net', 'node'}:
            raise ValueError('ordinary-targets v4 requires portable WASM or extended consumer groups')
        consumers = architecture.get('consumer_groups', {})
        if (not isinstance(consumers, dict) or set(consumers) != extra_groups
                or not extra_groups <= allowed_extra):
            raise ValueError('extra native groups require exact reverse-consumer evidence')
        if version in (4, 5, 6) or extra_groups:
            affected = selected.get('affected_packages')
            policy = selected.get('policy_sha')
            if (not isinstance(affected, list) or not affected
                    or any(not isinstance(name, str) or not name for name in affected)
                    or len(affected) != len(set(affected))
                    or not set(inputs) <= set(affected)
                    or not isinstance(policy, str) or not re.fullmatch(r'[0-9a-f]{40}|[0-9a-f]{64}', policy)):
                raise ValueError('invalid reverse-consumer package or policy identity')
            workspace_ids = {package['name']: package['id'] for package in members}
            if len(workspace_ids) != len(members) or not set(inputs) <= workspace_ids.keys():
                raise ValueError('direct inputs have no unique actual workspace identity')
            reverse = {package['id']: set() for package in packages}
            for package in packages:
                for dependency in package['_resolved_deps']:
                    reverse[dependency['pkg']].add(package['id'])
            if extra_inputs and any(reverse[workspace_ids[pkg]] for pkg in extra_inputs):
                raise ValueError('ordinary-targets v5/v6 inferred support input cannot have reverse consumers')
            closure = {workspace_ids[name] for name in direct_ordinary_inputs}
            pending = list(closure)
            while pending:
                for consumer in reverse[pending.pop()]:
                    if consumer not in closure:
                        closure.add(consumer)
                        pending.append(consumer)
            actual_consumers = {name for name, identity in workspace_ids.items()
                                if identity in closure and name not in direct_ordinary_inputs}
            if version in (4, 5, 6):
                if set(wasm_packages) != (set(affected) - extra_inputs).intersection(trusted_wasm):
                    raise ValueError('ordinary-targets v4/v5/v6 requires affected portable WASM alignment')
                if clean:
                    expected_wasm = {
                        name for name in trusted_wasm
                        if name in workspace_ids and workspace_ids[name] in closure
                    }
                    if set(wasm_packages) != expected_wasm:
                        raise ValueError('ordinary-targets v4/v5/v6 requires exact affected portable WASM package coverage')
            if extra_groups:
                # Read fixed BASE data, never the candidate's mutable scope file.
                if policy_config is None:
                    policy_config = json.loads(run(root, ['git', 'show', policy + ':scripts/ci-required-scope.json']))
                group_map = policy_config['package_groups']
                if not isinstance(group_map, dict):
                    raise ValueError('invalid trusted reverse-consumer group mapping')
                for group, names in consumers.items():
                    if version in (5, 6):
                        allowed_affected = (
                            (set(affected) - direct_ordinary_inputs - unwatched_extra)
                            if group == 'workspace_support'
                            else (set(affected) - extra_inputs)
                        )
                        allowed_clean = (
                            (actual_consumers | active_extra)
                            if group == 'workspace_support'
                            else (direct_ordinary_inputs | actual_consumers)
                        )
                    else:
                        allowed_affected = set(affected) - set(inputs)
                        allowed_clean = actual_consumers
                    if (not isinstance(names, list) or not names
                            or any(not isinstance(name, str) or not name for name in names)
                            or len(names) != len(set(names))
                            or not set(names) <= allowed_affected
                            or (clean and not set(names) <= allowed_clean)
                            or any(not isinstance(group_map.get(name), list)
                                   or group not in group_map[name] for name in names)):
                        raise ValueError('unproved native reverse-consumer group: ' + group)
                    if version in (5, 6) and group == 'workspace_support':
                        selected_support = selected.get('workspace_support_profiles')
                        if (not isinstance(selected_support, list)
                                or any(not isinstance(p, str) or not p for p in selected_support)
                                or len(selected_support) != len(set(selected_support))
                                or not (set(names) & trusted_support) <= set(selected_support)):
                            raise ValueError('ordinary-targets v5/v6 workspace_support consumers require selected support profiles')
    except (OSError, ValueError, KeyError, TypeError, AttributeError, subprocess.CalledProcessError) as error:
        raise InspectionError('invalid ordinary-targets execution plan: ' + str(error)) from error
    # A dirty dependency graph cannot prove the committed consumer relationship;
    # it also cannot defer anything. Preserve the full compilation fallback.
    return clean


def test_profile_tiering_policy(root, plan, architecture, members, *, clean=True):
    """Validate versioned targeted fast deferral of full-tier test profile builds."""
    if 'test_profile_tiering_version' not in architecture:
        if 'test_profile_tiering' in architecture:
            raise InspectionError('test_profile_tiering requires test_profile_tiering_version')
        return False
    version = architecture['test_profile_tiering_version']
    if type(version) is not int:
        raise InspectionError('invalid architecture test profile tiering version')
    if version not in (1, 2):
        return False
    if (architecture.get('test_profile_tiering') != 'defer-full-tests'
            or 'build_policy' in architecture or 'build_policy_version' in architecture
            or 'registry_retirement_version' in architecture
            or 'feature_policy_scope_version' in architecture
            or type(architecture.get('version')) is not int or architecture['version'] != 1
            or architecture.get('mode') != 'targeted'):
        raise InspectionError('invalid defer-full-tests architecture policy')
    try:
        spec = importlib.util.spec_from_file_location('architecture_test_artifacts',
                                                      Path(__file__).with_name('ci-test-artifacts.py'))
        artifacts = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(artifacts)
        artifacts.ROOT = root
        selected = artifacts.fast_plan(plan)
        if selected is None:
            raise ValueError('defer-full-tests requires a valid fast plan')
        allow_v2_test_policy = (
            version == 2
            and selected.get('test_policy_changed') is True
            and _has_allowed_unconditional_policy_exception(selected)
        )
        if (selected.get('scope') != 'targeted'
                or selected.get('execution_profile') not in ('pr-fast', 'main-fast')
                or 'rust_baseline' not in selected['groups']
                or len(selected['groups']) != len(set(selected['groups']))
                or (version == 1 and (selected.get('test_policy_changed') is not False
                                      or selected.get('fast_plan_exceptions') != []))
                or (version == 2 and not allow_v2_test_policy)
                or 'ordinary_full_fast_targets' in selected
                or selected.get('formal_suites') != []):
            raise ValueError('defer-full-tests requires a clean targeted fast plan without policy or manifest exceptions')
        for key in ('source', 'tested'):
            value = selected.get(key + '_sha')
            if not isinstance(value, str) or architecture.get(key) != value:
                raise ValueError('architecture and execution plan disagree on ' + key)
        artifacts.validate_plan_identity(selected)
        inputs = architecture.get('packages')
        member_names = {package['name'] for package in members}
        if (not isinstance(inputs, list) or not inputs
                or any(not isinstance(package, str) or not package for package in inputs)
                or len(inputs) != len(set(inputs))
                or not set(inputs) <= member_names):
            raise ValueError('defer-full-tests requires valid workspace architecture inputs')
        policy = selected.get('policy_sha')
        if not isinstance(policy, str) or not re.fullmatch(r'[0-9a-f]{40}|[0-9a-f]{64}', policy):
            raise ValueError('defer-full-tests requires pinned policy_sha')
        policy_config = json.loads(run(root, ['git', 'show', policy + ':scripts/ci-required-scope.json']))
        if (not isinstance(policy_config, dict)
                or policy_config.get('architecture_artifact_build_policy_version') != 1
                or policy_config.get('ordinary_artifact_partition_version') != 2
                or policy_config.get('ordinary_controls_in_rust_baseline_version') != 1):
            raise ValueError('defer-full-tests requires trusted policy capability')
        if allow_v2_test_policy:
            _verify_unconditional_test_policy_plan(root, architecture, selected)
    except (OSError, ValueError, KeyError, TypeError, AttributeError, subprocess.CalledProcessError) as error:
        raise InspectionError('invalid defer-full-tests execution plan: ' + str(error)) from error
    return clean


def _covered_v2_policy_ordinary_owners(root, plan, *, clean=True):
    """Return ordinary packages whose test_tier_full target builds already run in oasis7_required."""
    if not clean or not isinstance(plan, dict):
        return set()
    try:
        spec = importlib.util.spec_from_file_location('architecture_test_artifacts',
                                                      Path(__file__).with_name('ci-test-artifacts.py'))
        artifacts = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(artifacts)
        artifacts.ROOT = root
        selected = artifacts.fast_plan(plan)
        if (selected is None
                or 'oasis7_required' not in selected.get('groups', ())
                or selected.get('ordinary_artifact_partition_version') not in (1, 2)
                or artifacts.ordinary_fast_targets(selected) is not None):
            return set()
        req_pkgs = set(artifacts.required_packages(selected))
        expanded = artifacts._policy_expanded_packages(selected)
        return req_pkgs if expanded is None else (req_pkgs & set(expanded))
    except (OSError, ValueError, KeyError, TypeError, AttributeError):
        return set()


def covered_ordinary_build_identities(root, plan, host, *, clean=True):
    """Return exact (package, target, default_features, features, mode) tuples compiled in this run."""
    if not clean or not isinstance(plan, dict):
        return set()
    try:
        spec = importlib.util.spec_from_file_location('architecture_test_artifacts',
                                                      Path(__file__).with_name('ci-test-artifacts.py'))
        artifacts = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(artifacts)
        artifacts.ROOT = root
        selected = artifacts.fast_plan(plan)
        if (selected is None
                or selected.get('execution_profile') not in ('pr-fast', 'main-fast')
                or selected.get('scope') not in ('targeted', 'full')):
            return set()
        artifacts.validate_plan_identity(selected)
        covered = set()
        groups = set(selected.get('groups') or ())
        manifests = artifacts.workspace_package_manifests()
        if ('oasis7_required' in groups
                and selected.get('ordinary_artifact_partition_version') in (1, 2)
                and artifacts.ordinary_fast_targets(selected) is None):
            for pkg in artifacts.required_packages(selected):
                if pkg not in manifests:
                    continue
                features = tuple(sorted(
                    feature.split('/', 1)[1]
                    for feature in artifacts.package_features([pkg], selected)
                ))
                covered.add((pkg, host, True, features, 'test'))
        if (selected.get('ordinary_clippy_group') == 'rust_baseline'
                and 'rust_baseline' in groups
                and 'oasis7_required' in groups
                and artifacts.ordinary_fast_targets(selected) is None):
            for pkg in artifacts.required_packages(selected):
                if pkg not in manifests:
                    continue
                features = tuple(sorted(
                    feature.split('/', 1)[1]
                    for feature in artifacts.package_features([pkg], selected)
                ))
                covered.add((pkg, host, True, features, 'test'))
        if (selected.get('ordinary_wasm_group') == 'rust_baseline'
                and 'rust_baseline' in groups):
            for pkg in (selected.get('oasis7_required_wasm_packages') or ()):
                covered.add((pkg, 'wasm32-unknown-unknown', True, (), 'production'))
        return covered
    except (OSError, ValueError, KeyError, TypeError, AttributeError):
        return set()


def run(root, command):
    env = dict(os.environ, CARGO_TERM_COLOR='never')
    env.pop('RUSTC_WRAPPER', None)
    result = subprocess.run(command, cwd=root, env=env, text=True,
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if result.returncode:
        raise InspectionError(f'{command!r}: {result.stderr[-12000:]}')
    return result.stdout


def matches(condition, package):
    return all(package.get(k) == v for k, v in condition.items())


def validate(config):
    allowed_top = {'revision', 'rules', 'feature_policy', 'source_rules'}
    if (not {'revision', 'rules'} <= set(config)
            or set(config) - allowed_top
            or config['revision'] != VERSION or not config['rules']):
        raise InspectionError('invalid rule document')
    if 'feature_policy' in config:
        feature_policy_entries(config['feature_policy'])
    seen = set()
    if 'source_rules' in config:
        if not isinstance(config['source_rules'], list):
            raise InspectionError('source_rules must be a list')
        src_required = {'key', 'upstream', 'owner', 'level', 'file'}
        src_optional = {
            'function_prefixes', 'functions', 'allowed_macros', 'forbidden_paths',
            'forbidden_calls', 'forbidden_methods', 'forbidden_macros',
            'allowed_entries', 'exceptions',
        }
        for srule in config['source_rules']:
            if (not isinstance(srule, dict)
                    or not src_required <= srule.keys()
                    or set(srule) - (src_required | src_optional)):
                raise InspectionError('invalid source rule fields')
            if (not isinstance(srule['key'], str) or not srule['key'].strip()
                    or srule['key'] in seen):
                raise InspectionError('duplicate or invalid source rule key')
            seen.add(srule['key'])
            if not isinstance(srule['upstream'], str) or srule['upstream'].count('#') != 1:
                raise InspectionError('source rule upstream must include path#anchor')
            if srule['level'] not in ('error', 'warning'):
                raise InspectionError('invalid source rule level')
            if not isinstance(srule['file'], str) or not srule['file'].strip():
                raise InspectionError('invalid source rule file')
            if not (srule.get('functions') or srule.get('function_prefixes')):
                raise InspectionError('source rule must register functions or function_prefixes')
            for list_field in src_optional:
                if list_field in srule and not isinstance(srule[list_field], list):
                    raise InspectionError(f'source rule field must be a list: {list_field}')
    for rule in config['rules']:
        required = {'key', 'upstream', 'roots', 'forbidden', 'kinds',
                    'declaration_kinds', 'profiles', 'required_profiles', 'allows', 'exceptions'}
        if set(rule) - (required | {'empty_default', 'forbidden_feature_tokens', 'test_edges', 'test_kinds'}) or not required <= rule.keys():
            raise InspectionError('invalid rule fields')
        if rule['key'] in seen or not rule['roots']:
            raise InspectionError('duplicate key or missing roots')
        seen.add(rule['key'])
        if not rule['upstream'].count('#') == 1:
            raise InspectionError('upstream must include path#anchor')
        for identity in rule['roots'] + rule['forbidden']:
            if not isinstance(identity, dict) or 'name' not in identity or set(identity) - {'name', 'version', 'source'}:
                raise InspectionError('invalid package identity')
        for kinds in (rule['kinds'], rule['declaration_kinds']):
            if not isinstance(kinds, list) or not set(kinds) <= {'normal', 'build', 'dev'}:
                raise InspectionError('invalid edge kinds')
        if set(rule.get('test_kinds', ['normal', 'build', 'dev'])) not in ({'normal', 'build'}, {'normal', 'build', 'dev'}):
            raise InspectionError('invalid test closure kinds')
        if set(rule['kinds']) != {'normal', 'build'}:
            raise InspectionError('production graph must contain exactly normal/build kinds')
        if (not isinstance(rule['required_profiles'], list) or not rule['required_profiles'] or
                len(set(rule['required_profiles'])) != len(rule['required_profiles'])):
            raise InspectionError('invalid required profile registry')
        # No blanket or implicit exceptions. Stable allowed relationships are
        # documentation, not bypasses of forbidden closure traversal.
        if rule['exceptions']:
            raise InspectionError('migration exceptions are not supported in revision 1')
        for allow in rule.get('test_edges', []):
            if set(allow) != {'root', 'dependency', 'kind', 'target', 'profiles', 'cfg', 'default_features', 'features', 'purpose', 'upstream'}:
                raise InspectionError('invalid test edge allowance')
            if (not allow['purpose'] or '#' not in allow['upstream'] or
                    type(allow['default_features']) is not bool or not isinstance(allow['features'], list)):
                raise InspectionError('imprecise test edge allowance')
            if (allow['kind'] != 'dev' or not allow['target'] or allow['target'] == 'all' or
                    not allow['profiles'] or not set(allow['profiles']) <= {p['id'] for p in rule['profiles']}):
                raise InspectionError('test edge allowance requires exact dev kind/target/profiles')
            for identity in (allow['root'], allow['dependency']):
                if not {'name', 'source'} <= identity.keys() or set(identity) - {'name', 'source', 'version'}:
                    raise InspectionError('test allowance requires precise package source identity')
        ids = set()
        for profile in rule['profiles']:
            if set(profile) != {'id', 'target', 'default_features', 'features', 'mode'}:
                raise InspectionError('invalid profile fields')
            if profile['id'] in ids or profile['target'] == 'all' or profile['mode'] not in ('production', 'test'):
                raise InspectionError('invalid or duplicate profile')
            if type(profile['default_features']) is not bool or not isinstance(profile['features'], list):
                raise InspectionError('invalid feature selection')
            ids.add(profile['id'])


def location(package, dependency):
    """Cargo has already normalized workspace inheritance and package= aliases."""
    kind = KINDS[dependency['kind']]
    table = {'normal': 'dependencies', 'build': 'build-dependencies', 'dev': 'dev-dependencies'}[kind]
    if dependency['target']:
        table = f'target.{dependency["target"]}.{table}'
    alias = dependency.get('rename') or dependency['name']
    return {'manifest': package['manifest_path'], 'table': table, 'alias': alias,
            'kind': kind, 'cfg': dependency['target'], 'optional': dependency['optional'],
            'default_features': dependency['uses_default_features'], 'features': dependency['features']}


def declared_identity(dep, packages):
    # Resolve version requirements through Cargo's actual resolve nodes when
    # available. Inactive optional/platform edges still have normalized source,
    # package name and requirement, and must not disappear from this view.
    candidates = [p for p in packages if p['name'] == dep['name']]
    if dep.get('path'):
        candidates = [p for p in candidates if Path(p['manifest_path']).parent == Path(dep['path'])]
    elif dep['source']:
        candidates = [p for p in candidates if p['source'] and p['source'].split('#')[0] == dep['source'].split('#')[0]]
    return candidates


def resolved_declaration(parent, dep, packages):
    alias = (dep.get('rename') or dep['name']).replace('-', '_')
    ids = {edge['pkg'] for edge in parent['_resolved_deps']
           if edge['name'].replace('-', '_') == alias
           and any(k['kind'] == dep['kind'] and k['target'] == dep['target'] for k in edge['dep_kinds'])}
    return [p for p in declared_identity(dep, packages) if p['id'] in ids]


def tree_nodes(output, packages):
    """Depth output preserves a witness path even when Cargo deduplicates leaves."""
    stack = []
    nodes = []
    for line in output.splitlines():
        match = re.fullmatch(r'(\d+)([^ ]+) v([^ |]+)(.*?)\|(.*)', line)
        if not match:
            raise InspectionError(f'unrecognized cargo tree output: {line!r}')
        depth, name, version, suffix, features = match.groups()
        candidates = [p for p in packages if p['name'] == name and p['version'] == version]
        if ' (' in suffix:
            path = suffix.split(' (', 1)[1].split(')', 1)[0]
            if path.startswith('/') or re.match(r'^[A-Za-z]:', path):
                candidates = [p for p in candidates if str(Path(p['manifest_path']).parent) == path]
            elif path.startswith(('http', 'git')):
                candidates = [p for p in candidates if p['source'] and path.split('#')[0] in p['source']]
        elif len(candidates) > 1:
            # Cargo omits the default crates.io source from {p}; local and
            # non-default sources are printed next to their version.
            candidates = [p for p in candidates if p['source'] in {
                'registry+https://github.com/rust-lang/crates.io-index',
                'sparse+https://index.crates.io/',
            }]
        if len(candidates) != 1:
            raise InspectionError(f'ambiguous or absent Cargo identity: {line}')
        depth = int(depth)
        if depth > len(stack):
            raise InspectionError('invalid Cargo depth')
        package = candidates[0]
        stack = stack[:depth] + [package]
        nodes.append((package, list(stack), features.replace(' (*)', '').split(',')))
    if not nodes:
        raise InspectionError('empty Cargo graph')
    return nodes


def expanded_paths(nodes, skip_first):
    """Revisit Cargo's (*) nodes via their expanded adjacency, not by display path.

    Features are part of the node key so separate host/target feature units are
    not collapsed just because they share a package identity.
    """
    stack, graph, identities = [], {}, {}
    for package, path, features in nodes:
        depth = len(path) - 1
        key = (package['id'], tuple(sorted(features)))
        identities[key] = package
        if depth:
            graph.setdefault(stack[depth - 1], set()).add(key)
        stack = stack[:depth] + [key]
    start = (nodes[0][0]['id'], tuple(sorted(nodes[0][2])))
    queue = [(start, [identities[start]])]
    seen = {start}
    while queue:
        node, path = queue.pop(0)
        yield identities[node], path, list(node[1])
        for child in sorted(graph.get(node, ())):
            if node == start and skip_first(identities[child]):
                continue
            if child not in seen:
                seen.add(child)
                queue.append((child, path + [identities[child]]))


def witness(path, host, target):
    result = []
    platform = target
    for parent, child in zip(path, path[1:]):
        edges = [location(parent, d) for d in parent['dependencies']
                 if d['name'] == child['name'] and child in declared_identity(d, [child])]
        if not edges:
            raise InspectionError(f'cannot locate edge {parent["id"]} -> {child["id"]}')
        proc_macro = any('proc-macro' in t['kind'] for t in child['targets'])
        for edge in edges:
            edge['compile_platform'] = host if edge['kind'] == 'build' or proc_macro else platform
        platforms = {e['compile_platform'] for e in edges}
        if len(platforms) != 1:
            # A display node can represent both units; keep both declarations
            # rather than silently assigning a target runtime meaning to host code.
            platform = f'host={host};target={target}'
        else:
            platform = platforms.pop()
        result.append({'from': parent['id'], 'to': child['id'], 'declarations': edges,
                       'proc_macro': proc_macro})
    return result


def allowed_test_path(rule, profile, path):
    if profile['mode'] != 'test' or len(path) < 2:
        return False
    for allow in rule.get('test_edges', []):
        if profile['id'] not in allow['profiles'] or profile['target'] != allow['target']:
            continue
        if not matches(allow['root'], path[0]) or not matches(allow['dependency'], path[1]):
            continue
        for dep in path[0]['dependencies']:
            if (dep['name'] == path[1]['name'] and dep['kind'] == 'dev'
                    and dep['target'] == allow['cfg']
                    and dep['uses_default_features'] == allow['default_features']
                    and sorted(dep['features']) == sorted(allow['features'])):
                # If the same package is also a production dependency, the
                # separate production profiles still reject its closure.
                return True
    return False


def inspect(root, config, builds=True, selected=None, plan=None):
    validate(config)
    lock = root / 'Cargo.lock'
    if not lock.is_file():
        raise InspectionError('missing Cargo.lock')
    toolchain = run(root, ['rustc', '-vV'])
    host = next(line.split(': ', 1)[1] for line in toolchain.splitlines() if line.startswith('host: '))
    commands = []
    metadata_cmd = ['cargo', 'metadata', '--offline', '--locked', '--all-features', '--format-version', '1']
    commands.append(metadata_cmd)
    metadata = json.loads(run(root, metadata_cmd))
    packages = metadata['packages']
    resolve = {n['id']: n['deps'] for n in metadata['resolve']['nodes']}
    for package in packages:
        package['_resolved_deps'] = resolve.get(package['id'], [])
    members = [p for p in packages if p['id'] in metadata['workspace_members']]
    tested_head = run(root, ['git', 'rev-parse', 'HEAD']).strip()
    event = {}
    if (os.environ.get('GITHUB_EVENT_PATH') and os.environ.get('GITHUB_WORKSPACE')
            and root == Path(os.environ['GITHUB_WORKSPACE']).resolve()):
        event = json.loads(Path(os.environ['GITHUB_EVENT_PATH']).read_text(encoding='utf-8'))
    pull_request = event.get('pull_request', {})
    evidence = {'source_sha': os.environ.get('SOURCE_SHA', pull_request.get('head', {}).get('sha', tested_head)),
                'tested_head': tested_head,
                'tested_tree': run(root, ['git', 'rev-parse', 'HEAD^{tree}']).strip(),
                'base_sha': pull_request.get('base', {}).get('sha'),
                'tracked_changes': bool(run(root, ['git', 'status', '--porcelain', '--untracked-files=no']).strip()),
                'lock_sha256': hashlib.sha256(lock.read_bytes()).hexdigest(),
                'tool_version': VERSION, 'rule_revision': config['revision'],
                'rules_sha256': hashlib.sha256(json.dumps(config, sort_keys=True).encode()).hexdigest(),
                'toolchain': toolchain, 'host': host}
    architecture = (plan or {}).get('architecture', {})
    if not isinstance(architecture, dict):
        raise InspectionError('invalid architecture plan')
    retirement_supported = registry_retirement_supported(root, plan, architecture, members, tested_head)
    feature_scope_supported = feature_policy_scope_supported(root, plan, architecture, members, tested_head)
    scope_supported = retirement_supported and feature_scope_supported
    rule_roots = {identity['name'] for rule in config['rules'] for identity in rule['roots']}
    ordinary_targets = scope_supported and ordinary_target_build_policy(
        root, plan, architecture, packages, members, clean=not evidence['tracked_changes'],
        rule_roots=rule_roots)
    defer_full_tests = scope_supported and test_profile_tiering_policy(
        root, plan, architecture, members, clean=not evidence['tracked_changes'])
    targeted = scope_supported and architecture.get('version') == 1 and architecture.get('mode') == 'targeted'
    if targeted:
        if (not isinstance(architecture.get('packages'), list) or
                any(not isinstance(p, str) for p in architecture['packages'])):
            raise InspectionError('invalid trusted architecture inputs')
        # The plan is produced by the trusted BASE planner, never candidate rules.
        # A plan for another checkout must not narrow compilation.
        for key, ref in [('tested', 'HEAD')]:
            if run(root, ['git', 'rev-parse', architecture[key] + '^{commit}']).strip() != run(root, ['git', 'rev-parse', ref]).strip():
                raise InspectionError('trusted architecture plan does not match tested HEAD')
        if evidence['tracked_changes']:
            targeted = False  # worktree experiments cannot borrow committed-input scope
    inputs = set(architecture.get('packages', [])) if targeted else set()
    ordinary_targets = ordinary_targets and targeted
    defer_full_tests = defer_full_tests and targeted and not ordinary_targets
    tiering_version = architecture.get('test_profile_tiering_version') if defer_full_tests else None
    covered_v2_policy_owners = (
        _covered_v2_policy_ordinary_owners(root, plan, clean=not evidence['tracked_changes'])
        if tiering_version == 2
        else set()
    )
    evidence['selection'] = {'mode': 'targeted' if targeted else 'full',
                             'inputs': sorted(inputs), 'plan': architecture,
                             'build_policy': 'ordinary-targets' if ordinary_targets else 'profile-matrix',
                             'test_profile_tiering': 'defer-full-tests' if defer_full_tests else 'complete',
                             'reason': ('trusted input/profile graph intersection' if targeted else
                                        'unsupported feature policy scope contract' if not feature_scope_supported else
                                        'unsupported registry retirement contract' if not retirement_supported else
                                        'full or no compatible trusted plan')}
    covered_builds = (set() if ordinary_targets or not scope_supported
                      else covered_ordinary_build_identities(root, plan, host, clean=not evidence['tracked_changes']))
    timings = {'graph_seconds': 0.0, 'build_seconds': 0.0, 'graph_profiles': 0, 'build_profiles': 0,
               'deferred_build_profiles': 0, 'deduplicated_build_profiles': 0}
    results = []
    completed_checks = {}
    for rule in config['rules']:
        upstream_path, anchor = rule['upstream'].split('#')
        upstream = (root / upstream_path).read_text(encoding='utf-8')
        anchors = [re.sub(r'[^\w\- ]', '', line.lstrip('# ').strip()).lower().replace(' ', '-')
                   for line in upstream.splitlines() if line.startswith('#')]
        if anchor not in upstream and anchor not in anchors:
            raise InspectionError(f'missing upstream: {rule["upstream"]}')
        for identity in rule['roots']:
            roots = [p for p in members if matches(identity, p)]
            if len(roots) != 1:
                raise InspectionError(f'root identity missing/ambiguous: {identity}')
            package = roots[0]
            context = {'rule': rule['key'], 'root': package['id'], 'upstream': rule['upstream'],
                       'allows': rule['allows'], 'exceptions': rule['exceptions'],
                       'declaration_kinds': rule['declaration_kinds']}
            missing_profiles = set(rule['required_profiles']) - {p['id'] for p in rule['profiles']}
            for profile_id in sorted(missing_profiles):
                results.append(dict(context, status='coverage_gap', reason='required profile not registered',
                                    profile_id=profile_id))
            for dep in package['dependencies']:
                if KINDS[dep['kind']] not in rule['declaration_kinds']:
                    continue
                for forbidden in rule['forbidden']:
                    if dep['name'] != forbidden['name']:
                        continue
                    candidates = resolved_declaration(package, dep, packages)
                    if not candidates and len(forbidden) > 1:
                        raise InspectionError(f'cannot resolve constrained declaration: {dep}')
                    if (len(forbidden) == 1 or any(matches(forbidden, p) for p in candidates)):
                        results.append(dict(context, status='violation', view='declaration',
                                            forbidden=forbidden, edge=location(package, dep)))
            manifest = tomllib.loads(Path(package['manifest_path']).read_text(encoding='utf-8'))
            if rule.get('empty_default') and manifest.get('features', {}).get('default', []):
                results.append(dict(context, status='violation', view='features', edge='features.default'))
            for key, values in manifest.get('features', {}).items():
                for value in values:
                    feature_name = value.rsplit('/', 1)[-1].removeprefix('dep:')
                    if feature_name in rule.get('forbidden_feature_tokens', []):
                        results.append(dict(context, status='violation', view='features', edge=f'features.{key}', value=value))
            for profile in rule['profiles']:
                scope = dict(context, profile=profile, target=host if profile['target'] == 'host' else profile['target'])
                if selected and profile['id'] not in selected:
                    results.append(dict(scope, status='coverage_gap', reason='required profile not selected'))
                    continue
                features = profile['features']
                missing = set(features) - package['features'].keys()
                if missing:
                    results.append(dict(scope, status='coverage_gap', reason=f'unregistered features: {sorted(missing)}'))
                    continue
                flags = ['--offline', '--locked', '--package', package['name'], '--target', scope['target']]
                if not profile['default_features']:
                    flags += ['--no-default-features']
                if features:
                    flags += ['--features', ','.join(features)]
                kinds = list(rule['kinds'])
                if profile['mode'] == 'test' and 'dev' not in kinds:
                    kinds.append('dev')
                command = ['cargo', 'tree', *flags, '--edges', ','.join(kinds), '--prefix', 'depth',
                           '--format', '{p}|{f}', '--charset', 'ascii']
                commands.append(command)
                print(f'{rule["key"]}/{package["name"]}/{profile["id"]}: graph {scope["target"]}', file=sys.stderr)
                try:
                    started = time.monotonic()
                    nodes = tree_nodes(run(root, command), packages)
                    production_children = set()
                    closure_nodes = nodes
                    if profile['mode'] == 'test':
                        production_command = list(command)
                        production_command[production_command.index('--edges') + 1] = 'normal,build'
                        commands.append(production_command)
                        production_nodes = tree_nodes(run(root, production_command), packages)
                        production_children = {p['id'] for p, path, _ in production_nodes if len(path) == 2}
                        if 'dev' not in rule.get('test_kinds', ['normal', 'build', 'dev']):
                            closure_nodes = production_nodes
                    def skip_first(child):
                        return (child['id'] not in production_children and
                                allowed_test_path(rule, profile, [package, child]))
                    profile_start = len(results)
                    for dep, path, enabled in expanded_paths(closure_nodes, skip_first):
                        if any(matches(f, dep) for f in rule['forbidden']):
                            results.append(dict(scope, status='violation', view='closure',
                                                forbidden=dep['id'], enabled_features=enabled,
                                                path=[p['id'] for p in path], edges=witness(path, host, scope['target']), command=command))
                    timings['graph_seconds'] += time.monotonic() - started
                    timings['graph_profiles'] += 1
                    graph_ok = len(results) == profile_start
                    affected = sorted({p['name'] for p, _, _ in nodes if p['source'] is None} & inputs)
                    required = not targeted or bool(affected)
                    results.append(dict(scope, status='pass' if graph_ok else 'violation', view='closure',
                                        build_required=required, changed_inputs=affected))
                    build_command = ['cargo', 'check', *flags, '--tests' if profile['mode'] == 'test' else '--lib']
                    # The launcher is binary-only.
                    if profile['mode'] == 'production' and not any('lib' in t['kind'] for t in package['targets']):
                        build_command[-1] = '--bins'
                    if not builds:
                        results.append(dict(scope, status='coverage_gap', reason='graph inspected; target build not executed'))
                    elif not required:
                        results.append(dict(scope, status='not_required', view='build', reason='no changed input in profile graph'))
                    elif ordinary_targets:
                        if (architecture.get('build_policy_version') in (5, 6)
                                and not (set(affected) <= set((plan or {}).get('oasis7_required_packages', ())))):
                            raise InspectionError('uncovered support input reached architecture profile graph')
                        timings['deferred_build_profiles'] += 1
                        results.append(dict(scope, status='deferred_to_full', view='build',
                                            reason='validated ordinary fast targets cover every direct input; extra profile compilation remains in full',
                                            build_policy='ordinary-targets',
                                            deferred_command=build_command,
                                            required_groups=['rust_baseline', 'oasis7_required'],
                                            deferred_profiles=['periodic-full', 'candidate-full']))
                    elif (package['name'], scope['target'], profile['default_features'], tuple(sorted(features)), profile['mode']) in covered_builds:
                        timings['deduplicated_build_profiles'] += 1
                        results.append(dict(scope, status='covered_by_same_run', view='build',
                                            reason='exact (package, target, default_features, features, mode) covered by same-run candidate/baseline build',
                                            build_policy='covered-build-dedup',
                                            deferred_command=build_command,
                                            required_groups=['rust_baseline', 'oasis7_required']))
                    elif (tuple(build_command) in completed_checks
                          and not evidence['tracked_changes']
                          and run(root, ['git', 'rev-parse', 'HEAD']).strip() == tested_head
                          and not run(root, ['git', 'status', '--porcelain', '--untracked-files=no']).strip()):
                        timings['deduplicated_build_profiles'] += 1
                        results.append(dict(scope, status='covered_by_same_run', view='build',
                                            reason='identical Cargo check already succeeded in this architecture inspection',
                                            build_policy='architecture-exact-command-dedup',
                                            deferred_command=build_command,
                                            covered_by=completed_checks[tuple(build_command)]))
                    elif (defer_full_tests and profile['mode'] == 'test'
                          and (('test_tier_full' in features
                                and (tiering_version == 1
                                     or package['name'] not in inputs
                                     or package['name'] in covered_v2_policy_owners))
                               or ('test-support' in features and package['name'] not in inputs))):
                        timings['deferred_build_profiles'] += 1
                        results.append(dict(scope, status='deferred_to_full', view='build',
                                            reason='targeted fast source plan retains dependency graph and production/required-test checks; full-tier test profile build runs in full',
                                            build_policy='defer-full-tests',
                                            deferred_command=build_command,
                                            required_groups=['rust_baseline'],
                                            deferred_profiles=['periodic-full', 'candidate-full']))
                    else:
                        command = build_command
                        commands.append(command)
                        print(f'{rule["key"]}/{package["name"]}/{profile["id"]}: target build ({affected or "full"})', file=sys.stderr)
                        started = time.monotonic()
                        try:
                            run(root, command)
                            completed_checks[tuple(command)] = dict(rule=rule['key'], root=package['id'],
                                                                    profile=profile['id'])
                        finally:
                            timings['build_seconds'] += time.monotonic() - started
                            timings['build_profiles'] += 1
                        results.append(dict(scope, status='pass', view='build', command=command,
                                            reason='full matrix' if not targeted else 'changed inputs: ' + ', '.join(affected)))
                except InspectionError as error:
                    results.append(dict(scope, status='inspection_error', reason=str(error), command=command))
    results.extend(inspect_source_rules(root, config))
    results.extend(inspect_runtime_seed_rule(root))
    results.extend(inspect_l0_feature_unification_rule(root, host, members))
    return {'evidence': evidence, 'timings': timings, 'commands': commands, 'results': results}


def _load_rust_tokenizer(root):
    return _load_rust_source_graph(root).tokenize_rust_source


def _is_cfg_test_attr(attr_tokens):
    vals = [(k, v.removeprefix('r#') if k == 'identifier' else v) for k, v, _ in attr_tokens]
    return vals == [('identifier', 'cfg'), ('delim', '('), ('identifier', 'test'), ('delim', ')')]


def _extract_top_level_functions(tokens, closing):
    """Extract non-test top-level Rust functions with exact body token ranges."""
    functions = []
    pending_cfg_test = False
    i, n = 0, len(tokens)
    while i < n:
        kind, val, _ = tokens[i]
        if kind == 'punct' and val == '#' and i + 1 < n:
            open_idx = i + (2 if tokens[i + 1][1] == '!' else 1)
            if open_idx < n and tokens[open_idx][1] == '[':
                if open_idx not in closing:
                    raise InspectionError('unclosed Rust attribute delimiter')
                end_idx = closing[open_idx]
                if open_idx == i + 1 and _is_cfg_test_attr(tokens[open_idx + 1 : end_idx]):
                    pending_cfg_test = True
                i = end_idx + 1
                continue
        if kind == 'identifier' and val == 'fn' and i + 1 < n and tokens[i + 1][0] == 'identifier':
            fn_name = tokens[i + 1][1].removeprefix('r#')
            fn_line = tokens[i + 1][2]
            j = i + 2
            brace_idx = None
            while j < n:
                jk, jv, _ = tokens[j]
                if jk == 'delim' and jv in ('(', '['):
                    if j not in closing:
                        raise InspectionError(f'unclosed delimiter in signature of {fn_name}')
                    j = closing[j] + 1
                    continue
                if jk == 'delim' and jv == '{':
                    brace_idx = j
                    break
                if jk == 'punct' and jv == ';':
                    break
                j += 1
            if brace_idx is not None:
                if brace_idx not in closing:
                    raise InspectionError(f'unclosed function body for {fn_name}')
                body_end = closing[brace_idx]
                if not pending_cfg_test:
                    functions.append((fn_name, fn_line, brace_idx, body_end))
                pending_cfg_test = False
                i = body_end + 1
                continue
            pending_cfg_test = False
            i = j + 1
            continue
        if kind == 'delim' and val == '{':
            if i not in closing:
                raise InspectionError('unclosed top-level block delimiter')
            pending_cfg_test = False
            i = closing[i] + 1
            continue
        if kind == 'punct' and val == ';':
            pending_cfg_test = False
        i += 1
    return functions


_NON_MACRO_PREFIX_KEYWORDS = frozenset({
    'if', 'return', 'while', 'match', 'in', 'break', 'yield', 'else', 'as',
})


def _scan_function_body(body_tokens, rule):
    """Scan a tokenized function body for forbidden syntax and unsupported macros."""
    forbidden_paths = [tuple(p) for p in rule.get('forbidden_paths', [])]
    forbidden_calls = set(rule.get('forbidden_calls', []))
    forbidden_methods = set(rule.get('forbidden_methods', []))
    forbidden_macros = set(rule.get('forbidden_macros', []))
    allowed_macros = set(rule.get('allowed_macros', []))

    findings = []
    gaps = []
    n = len(body_tokens)
    for idx, (kind, val, line) in enumerate(body_tokens):
        if kind != 'identifier':
            continue
        ident = val.removeprefix('r#')
        if (ident not in _NON_MACRO_PREFIX_KEYWORDS
                and idx + 2 < n
                and body_tokens[idx + 1][0] == 'punct' and body_tokens[idx + 1][1] == '!'
                and body_tokens[idx + 2][0] == 'delim' and body_tokens[idx + 2][1] in ('(', '[', '{')):
            if ident in forbidden_macros:
                findings.append({'construct': f'{ident}!', 'line': line, 'reason': 'forbidden macro'})
            elif ident not in allowed_macros:
                gaps.append({'construct': f'{ident}!', 'line': line,
                             'reason': 'unsupported macro expansion in registered boundary'})
            continue
        for seq in forbidden_paths:
            if ident != seq[0]:
                continue
            matched = True
            cursor = idx
            for seg in seq[1:]:
                if (cursor + 2 >= n
                        or body_tokens[cursor + 1][0] != 'punct' or body_tokens[cursor + 1][1] != '::'
                        or body_tokens[cursor + 2][0] != 'identifier'
                        or body_tokens[cursor + 2][1].removeprefix('r#') != seg):
                    matched = False
                    break
                cursor += 2
            if matched:
                findings.append({'construct': '::'.join(seq), 'line': line, 'reason': 'forbidden path'})
        if ident in forbidden_calls:
            findings.append({'construct': ident, 'line': line, 'reason': 'forbidden call'})
        if (ident in forbidden_methods
                and idx > 0 and body_tokens[idx - 1][0] == 'punct' and body_tokens[idx - 1][1] == '.'
                and idx + 1 < n and body_tokens[idx + 1][0] == 'delim' and body_tokens[idx + 1][1] == '('):
            findings.append({'construct': f'.{ident}()', 'line': line, 'reason': 'forbidden method call'})
        if (ident == 'ToString' and 'to_string' in forbidden_methods
                and idx + 2 < n
                and body_tokens[idx + 1][0] == 'punct' and body_tokens[idx + 1][1] == '::'
                and body_tokens[idx + 2][0] == 'identifier'
                and body_tokens[idx + 2][1].removeprefix('r#') == 'to_string'):
            findings.append({'construct': 'ToString::to_string', 'line': line, 'reason': 'forbidden method call'})
    return findings, gaps


# #8337: only reviewed roots may mention this bare construction seam. Keep
# this registry at root-call granularity, never at Action variant granularity.
_RUNTIME_SEED_NAMES = frozenset({
    'trusted_runtime_envelope_seed_v1', 'read_runtime_envelope_in_frame_v1',
    'runtime_envelope_strict_impl_v1',
})
_RUNTIME_SEED_REFERENCES = {
    'crates/oasis7_client_api/src/consensus_action_wire.rs': (
        (None, 'mod runtime_envelope_strict_impl_v1;'),
        (None, 'pub use runtime_envelope_strict_impl_v1::decode_strict_runtime_envelope_v1;'),
        (None, '''pub mod trusted_runtime_envelope_seed_v1 {
            pub use super::runtime_envelope_strict_impl_v1::read_runtime_envelope_in_frame_v1;
        }'''),
    ),
    'crates/oasis7_client_api/src/consensus_action_wire_strict.rs': (
        (None, 'pub fn read_runtime_envelope_in_frame_v1('),
        ('decode_strict_runtime_envelope_v1', '''decode_budgeted_cbor_root(
            bytes, memory, work, cancelled, maximum, read_runtime_envelope_in_frame_v1,
        )'''),
    ),
    'crates/oasis7_client_api/src/consensus_action_wire_cleanup.rs': (
        (None, '''use super::{
            ConsensusActionPayloadBody, ConsensusActionPayloadEnvelope, IgnoredSidePayloadV1,
            runtime_envelope_strict_impl_v1::read_runtime_envelope_in_frame_v1,
        };'''),
        ('native_catalog_root', 'let runtime = read_runtime_envelope_in_frame_v1(frame, span)?;'),
    ),
    'crates/oasis7_world_service/src/consensus_action_payload_strict.rs': (
        (None, '''use oasis7_client_api::consensus_action_wire::{
            ConsensusActionPayloadBody as SharedBody,
            trusted_runtime_envelope_seed_v1::read_runtime_envelope_in_frame_v1,
        };'''),
        ('runtime_root', 'let runtime = read_runtime_envelope_in_frame_v1(frame, span)?;'),
    ),
}


def inspect_runtime_seed_references(sources, tokenize):
    """Reject additional references, including aliases and explicit/glob exports.

    The bare seed lives in a dedicated module: any import of that module
    (including a glob or rename) must mention its restricted identifier.
    This is a repository source rule, not a Rust allocator sandbox or a proof
    about arbitrary external proc-macro expansions.
    """
    context = dict(rule='trusted-runtime-envelope-seed', view='source_rule', level='error',
                   upstream='doc/world-runtime/design-architecture-and-migration.md#runtime-action-schema-and-execution')
    findings = []
    active = False
    observed = set()
    for path, source in sources:
        if not any(name in source for name in _RUNTIME_SEED_NAMES):
            continue
        tokens, closing = tokenize(source)
        values = [v.removeprefix('r#') if k == 'identifier' else v for k, v, _ in tokens]
        refs = {i for i, (k, v, _) in enumerate(tokens)
                if k == 'identifier' and v.removeprefix('r#') in _RUNTIME_SEED_NAMES}
        if not refs:
            continue
        active = True
        permitted = set()
        entries = _RUNTIME_SEED_REFERENCES.get(path, ())
        functions = _extract_top_level_functions(tokens, closing) if entries else []
        for index, (function, fragment) in enumerate(entries):
            pattern, _ = tokenize(fragment)
            wanted = [v for _, v, _ in pattern]
            matches = []
            for i in range(len(values) - len(wanted) + 1):
                if values[i:i + len(wanted)] != wanted:
                    continue
                if function is not None and not any(
                        name == function and start < i and i + len(wanted) <= end
                        for name, _, start, end in functions):
                    continue
                matches.append(i)
            if len(matches) != 1:
                findings.append(dict(context, status='violation', file=path,
                                     reason=f'expected exactly one reviewed reference: {fragment.strip()}'))
                continue
            start = matches[0]
            permitted.update(refs.intersection(range(start, start + len(wanted))))
            observed.add((path, index))
        for i in sorted(refs - permitted):
            findings.append(dict(context, status='violation', file=path, line=tokens[i][2],
                                 construct=values[i], reason='unreviewed trusted seed reference'))
    if not active:
        return []
    for path, entries in _RUNTIME_SEED_REFERENCES.items():
        for index, _ in enumerate(entries):
            if (path, index) not in observed:
                findings.append(dict(context, status='violation', file=path,
                                     reason='missing reviewed runtime seed reference'))
    return findings or [dict(context, status='pass', checked_references=len(observed))]


def inspect_runtime_seed_rule(root):
    # Read the candidate checkout, not just changed paths. Git's tracked and
    # non-ignored source inventory also includes new files in local checks.
    paths = sorted(set(run(root, ['git', 'ls-files', '-z', '--cached', '--others',
                                  '--exclude-standard', '--', '*.rs']).split('\0')) - {''})
    def sources():
        for path in paths:
            candidate = root / path
            if candidate.is_file():
                yield path, candidate.read_text(encoding='utf-8')
    return inspect_runtime_seed_references(sources(), _load_rust_tokenizer(root))


L0_FEATURE_FLOOR_REQUIRED_MEMBERS = (
    'oasis7_proto',
    'oasis7_world_state',
    'oasis7_client_api',
    'oasis7_launcher_backend',
)
L0_FEATURE_FLOOR_ROOTS = (
    ('oasis7_world_state', ['-p', 'oasis7_world_state']),
    ('oasis7_client_api --no-default-features', ['-p', 'oasis7_client_api', '--no-default-features']),
    ('oasis7_launcher_backend', ['-p', 'oasis7_launcher_backend']),
)
L0_WASM_FORBIDDEN_CRATES = frozenset({
    'getrandom',
    'libc',
    'tracing',
    'tokio',
    'reqwest',
    'wasmtime',
})


def _parse_cargo_tree_features(output):
    """Parse `cargo tree --prefix none -f "{p}|{f}"` output into {pkg_spec: {feature_tuple, ...}}."""
    resolved = {}
    for raw in output.splitlines():
        line = raw.strip()
        if line.endswith(' (*)'):
            line = line[:-4].strip()
        if '|' not in line:
            continue
        pkg, feats = line.rsplit('|', 1)
        pkg = pkg.replace(' (proc-macro)', '').strip()
        if not pkg:
            continue
        fset = tuple(sorted(f.strip() for f in feats.split(',') if f.strip()))
        resolved.setdefault(pkg, set()).add(fset)
    return resolved


def evaluate_l0_feature_unification(proto_closures, root_maps, wasm_closure):
    """Verify L0 oasis7_proto transitive deps keep identical feature sets across representative roots and stay WASM-clean."""
    context = {
        'rule': 'l0-third-party-feature-unification-floor',
        'view': 'source_rule',
        'level': 'error',
        'upstream': 'doc/engineering/rust-governance/rust-engineering-contracts.design.md#third-party-feature-unification-floor',
    }
    findings = []
    baseline_name = L0_FEATURE_FLOOR_ROOTS[0][0]
    compared_counts = {}
    for edge_kind in ('normal', 'build'):
        closure = sorted(set(proto_closures.get(edge_kind, ())))
        if not closure:
            findings.append(dict(
                context,
                status='inspection_error',
                edge_kind=edge_kind,
                reason=f'empty oasis7_proto {edge_kind} transitive closure; cannot verify feature unification',
            ))
            compared_counts[edge_kind] = 0
            continue
        by_root = root_maps.get(edge_kind, {})
        baseline = by_root.get(baseline_name, {})
        compared = 0
        for pkg in closure:
            if pkg not in baseline:
                findings.append(dict(
                    context,
                    status='inspection_error',
                    edge_kind=edge_kind,
                    root_variant=baseline_name,
                    package=pkg,
                    reason=f'expected L0 {edge_kind} crate `{pkg}` missing from baseline root `{baseline_name}`',
                ))
                continue
            pkg_compared = False
            for root_name, _ in L0_FEATURE_FLOOR_ROOTS[1:]:
                observed = by_root.get(root_name, {})
                if pkg not in observed:
                    findings.append(dict(
                        context,
                        status='inspection_error',
                        edge_kind=edge_kind,
                        root_variant=root_name,
                        package=pkg,
                        reason=f'expected L0 {edge_kind} crate `{pkg}` missing from root `{root_name}`',
                    ))
                    continue
                pkg_compared = True
                if baseline[pkg] != observed[pkg]:
                    findings.append(dict(
                        context,
                        status='violation',
                        edge_kind=edge_kind,
                        root_variant=root_name,
                        package=pkg,
                        baseline_features=[list(f) for f in sorted(baseline[pkg])],
                        observed_features=[list(f) for f in sorted(observed[pkg])],
                        reason=(
                            f'L0 {edge_kind} transitive dependency `{pkg}` resolved to different feature sets '
                            f'between `{baseline_name}` and `{root_name}`'
                        ),
                    ))
            if pkg_compared:
                compared += 1
        compared_counts[edge_kind] = compared
    for pkg in sorted(wasm_closure):
        crate_name = pkg.split(' ', 1)[0]
        if crate_name in L0_WASM_FORBIDDEN_CRATES:
            findings.append(dict(
                context,
                status='violation',
                edge_kind='wasm32-normal',
                package=pkg,
                reason=f'forbidden native/heavy crate `{crate_name}` leaked into oasis7_proto wasm32-unknown-unknown closure',
            ))
    if findings:
        return findings
    return [dict(
        context,
        status='pass',
        checked_normal_crates=compared_counts['normal'],
        checked_build_crates=compared_counts['build'],
        checked_roots=len(L0_FEATURE_FLOOR_ROOTS),
    )]


def inspect_l0_feature_unification_rule(root, host, members=None):
    """Run real Cargo tree resolution across representative roots to guard L0 third-party feature floors (#8828)."""
    if members is not None:
        member_names = {pkg['name'] for pkg in (members.values() if isinstance(members, dict) else members)}
        if any(name not in member_names for name in L0_FEATURE_FLOOR_REQUIRED_MEMBERS):
            return []
    context = {
        'rule': 'l0-third-party-feature-unification-floor',
        'view': 'source_rule',
        'level': 'error',
        'upstream': 'doc/engineering/rust-governance/rust-engineering-contracts.design.md#third-party-feature-unification-floor',
    }
    def query(extra_args, edges, target):
        command = [
            'cargo', 'tree', '--locked', '--offline',
            '--target', target, '-e', edges,
            '--prefix', 'none', '-f', '{p}|{f}',
            *extra_args,
        ]
        return _parse_cargo_tree_features(run(root, command))

    try:
        proto_normal = set(query(['-p', 'oasis7_proto'], 'normal', host))
        proto_normal_build = set(query(['-p', 'oasis7_proto'], 'normal,build', host))
        proto_closures = {
            'normal': proto_normal,
            'build': proto_normal_build - proto_normal,
        }
        root_maps = {
            'normal': {name: query(args, 'normal', host) for name, args in L0_FEATURE_FLOOR_ROOTS},
            'build': {name: query(args, 'normal,build', host) for name, args in L0_FEATURE_FLOOR_ROOTS},
        }
        wasm_closure = set(query(['-p', 'oasis7_proto'], 'normal', 'wasm32-unknown-unknown'))
    except InspectionError as error:
        return [dict(context, status='inspection_error', reason=str(error))]
    return evaluate_l0_feature_unification(proto_closures, root_maps, wasm_closure)


def inspect_source_rules(root, config):
    """Evaluate registered lexical source-level rules separately from Cargo graphs."""
    source_rules = config.get('source_rules') or []
    if not source_rules:
        return []
    tokenize = _load_rust_tokenizer(root)
    results = []
    for rule in source_rules:
        upstream_path, anchor = rule['upstream'].split('#')
        upstream_file = root / upstream_path
        if not upstream_file.is_file():
            raise InspectionError(f'missing upstream: {rule["upstream"]}')
        upstream_text = upstream_file.read_text(encoding='utf-8')
        anchors = [re.sub(r'[^\w\- ]', '', line.lstrip('# ').strip()).lower().replace(' ', '-')
                   for line in upstream_text.splitlines() if line.startswith('#')]
        if anchor not in upstream_text and anchor not in anchors:
            raise InspectionError(f'missing upstream: {rule["upstream"]}')
        level = rule.get('level', 'error')
        if level not in ('error', 'warning'):
            raise InspectionError(f'invalid source rule level: {level}')
        context = {
            'rule': rule['key'],
            'view': 'source_rule',
            'file': rule['file'],
            'upstream': rule['upstream'],
            'owner': rule.get('owner', ''),
            'level': level,
            'allowed_entries': rule.get('allowed_entries', []),
            'exceptions': rule.get('exceptions', []),
        }
        target_path = root / rule['file']
        if not target_path.is_file():
            results.append(dict(context, status='inspection_error', reason='registered source file not found'))
            continue
        try:
            text = target_path.read_text(encoding='utf-8')
            tokens, closing = tokenize(text)
            extracted = _extract_top_level_functions(tokens, closing)
        except (OSError, UnicodeError, InspectionError) as error:
            results.append(dict(context, status='inspection_error', reason=str(error)))
            continue
        prefixes = tuple(rule.get('function_prefixes', []))
        exact_names = set(rule.get('functions', []))
        matched_funcs = [entry for entry in extracted
                         if entry[0] in exact_names or any(entry[0].startswith(p) for p in prefixes)]
        seen_names = {}
        duplicates = []
        for fn_name, fn_line, _, _ in matched_funcs:
            if fn_name in seen_names:
                duplicates.append(fn_name)
            seen_names[fn_name] = fn_line
        if duplicates:
            results.append(dict(context, status='inspection_error',
                                reason='duplicate registered function definitions: ' + ', '.join(sorted(set(duplicates)))))
            continue
        missing_exact = sorted(exact_names - set(seen_names))
        missing_prefixes = [p for p in prefixes if not any(name.startswith(p) for name in seen_names)]
        if missing_exact or missing_prefixes:
            reasons = []
            if missing_exact:
                reasons.append('missing functions: ' + ', '.join(missing_exact))
            if missing_prefixes:
                reasons.append('no functions matched prefixes: ' + ', '.join(missing_prefixes))
            results.append(dict(context, status='inspection_error', reason='; '.join(reasons)))
            continue
        rule_start = len(results)
        for fn_name, fn_line, brace_idx, body_end in matched_funcs:
            body = tokens[brace_idx + 1 : body_end]
            findings, gaps = _scan_function_body(body, rule)
            for finding in findings:
                results.append(dict(
                    context,
                    status='violation' if level == 'error' else 'warning',
                    function=fn_name,
                    function_line=fn_line,
                    line=finding['line'],
                    construct=finding['construct'],
                    reason=finding['reason'],
                ))
            for gap in gaps:
                results.append(dict(
                    context,
                    status='coverage_gap',
                    function=fn_name,
                    function_line=fn_line,
                    line=gap['line'],
                    construct=gap['construct'],
                    reason=gap['reason'],
                ))
        if len(results) == rule_start:
            results.append(dict(
                context,
                status='pass',
                checked_functions=sorted(seen_names),
            ))
    return results



FEATURE_INVENTORY_REVISION = 1
FEATURE_FACT_LENGTHS = {
    'feature': 4, 'feature-token': 5,
    'internal-optional': 8, 'internal-no-default': 8,
    'internal-dependency-feature': 9,
}


def _feature_facts(document):
    """Validate exact facts; there is no glob or implicit exception matching."""
    if (not isinstance(document, dict)
            or set(document) != {'revision', 'facts'}
            or type(document['revision']) is not int
            or document['revision'] != FEATURE_INVENTORY_REVISION
            or not isinstance(document['facts'], list)):
        raise InspectionError('invalid feature inventory document')
    facts = set()
    for row in document['facts']:
        if (not isinstance(row, list) or not row
                or any(not isinstance(value, str) or not value or value == '*'
                       for value in row)
                or FEATURE_FACT_LENGTHS.get(row[0]) != len(row)):
            raise InspectionError('invalid exact feature inventory fact')
        fact = tuple(row)
        if fact in facts:
            raise InspectionError('duplicate feature inventory fact')
        facts.add(fact)
    return facts


def feature_inventory(root, metadata):
    """Project Cargo's normalized declarations, not a resolved compilation graph.

    Record only effective member declarations and internal path dependency
    restrictions. Package IDs contain checkout-specific paths; use the member
    name and relative manifest instead, so equivalent checkouts compare.
    Cargo metadata expands workspace inheritance, aliases and implicit features.
    """
    root = root.resolve()
    member_ids = metadata['workspace_members']
    packages = metadata['packages']
    if (not isinstance(member_ids, list) or not member_ids
            or any(not isinstance(value, str) for value in member_ids)
            or len(set(member_ids)) != len(member_ids)):
        raise InspectionError('invalid workspace member inventory')
    members = [p for p in packages if p['id'] in set(member_ids)]
    if (len(members) != len(member_ids)
            or {p['id'] for p in members} != set(member_ids)):
        raise InspectionError('missing or ambiguous workspace member identity')
    by_dir = {}
    identities = {}
    for package in members:
        manifest = Path(package['manifest_path']).resolve()
        if manifest.name != 'Cargo.toml' or not manifest.is_relative_to(root):
            raise InspectionError('workspace member manifest outside checkout')
        identity = (package['name'], manifest.relative_to(root).as_posix())
        if manifest.parent in by_dir or identity in identities.values():
            raise InspectionError('ambiguous workspace member manifest')
        identities[package['id']] = identity
        by_dir[manifest.parent] = identity

    facts = set()
    for package in members:
        owner = identities[package['id']]
        for name, tokens in package['features'].items():
            if (not isinstance(tokens, list)
                    or any(not isinstance(token, str) or not token for token in tokens)):
                raise InspectionError('invalid Cargo feature declaration')
            facts.add(('feature', *owner, name))
            facts.update(('feature-token', *owner, name, token) for token in tokens)
        for dep in package['dependencies']:
            # Name alone cannot distinguish a registry package from a member.
            # Cargo reports the actual path after resolving workspace=true.
            path = dep.get('path')
            if path is None:
                continue
            dependency = by_dir.get(Path(path).resolve())
            if dependency is None:
                continue  # an excluded/non-member path dependency
            if dep['name'] != dependency[0]:
                raise InspectionError('internal dependency path/name mismatch')
            kind = KINDS.get(dep['kind'])
            if (kind is None or type(dep['optional']) is not bool
                    or type(dep['uses_default_features']) is not bool
                    or not isinstance(dep['features'], list)
                    or any(not isinstance(token, str) or not token for token in dep['features'])):
                raise InspectionError('invalid normalized internal dependency')
            target = dep['target'] if dep['target'] is not None else '<unconditional>'
            edge = (*owner, *dependency, kind, target, dep.get('rename') or dep['name'])
            if dep['optional']:
                facts.add(('internal-optional', *edge))
            if not dep['uses_default_features']:
                facts.add(('internal-no-default', *edge))
            facts.update(('internal-dependency-feature', *edge, token)
                         for token in dep['features'])
    document = {'revision': FEATURE_INVENTORY_REVISION,
                'facts': [list(row) for row in sorted(facts)]}
    _feature_facts(document)
    return document


def compare_feature_inventories(baseline, candidate):
    """Compute exact additions/removals; removals never authorize additions.

    The caller must provide a trusted, separately selected baseline. This
    diagnostic helper does not grant authorization or read candidate approvals.
    The future gate must bind its baseline to the trusted policy SHA.
    """
    old = _feature_facts(baseline)
    new = _feature_facts(candidate)
    return {'revision': FEATURE_INVENTORY_REVISION,
            'added': [list(row) for row in sorted(new - old)],
            'removed': [list(row) for row in sorted(old - new)]}


def inspect_feature_inventory(root):
    command = ['cargo', 'metadata', '--offline', '--locked', '--no-deps',
               '--format-version', '1']
    return feature_inventory(root, json.loads(run(root, command)))



FEATURE_POLICY_REVISION = 1


def feature_policy_entries(document):
    """Exact policy entries, independent of the candidate's approval claims.

    Active entries must correspond to real inventory facts. Pending entries
    authorize a future exact fact only once their policy is trusted.
    """
    if (not isinstance(document, dict)
            or set(document) != {'revision', 'entries'}
            or type(document['revision']) is not int
            or document['revision'] != FEATURE_POLICY_REVISION
            or not isinstance(document['entries'], list)):
        raise InspectionError('invalid feature policy document')
    entries = {}
    for entry in document['entries']:
        if (not isinstance(entry, dict)
                or set(entry) != {'fact', 'state', 'reason', 'owner_role', 'issue', 'exit_condition'}
                or entry['state'] not in ('active', 'pending')
                or type(entry['issue']) is not int or entry['issue'] <= 0
                or any(not isinstance(entry[key], str) or not entry[key].strip()
                       for key in ('reason', 'owner_role', 'exit_condition'))):
            raise InspectionError('invalid feature policy entry')
        fact = next(iter(_feature_facts(
            {'revision': FEATURE_INVENTORY_REVISION, 'facts': [entry['fact']]})))
        if any('*' in value for value in fact):
            raise InspectionError('feature policy entries must not contain wildcards')
        for index in (2,) if fact[0] in ('feature', 'feature-token') else (2, 4):
            path = Path(fact[index])
            if (path.is_absolute() or path.name != 'Cargo.toml'
                    or '..' in path.parts or '\\' in fact[index]
                    or path.as_posix() != fact[index]):
                raise InspectionError('invalid feature policy manifest identity')
        if fact in entries:
            raise InspectionError('duplicate feature policy entry')
        entries[fact] = entry
    return entries


def _feature_policy_sets(entries):
    return ({fact for fact, entry in entries.items() if entry['state'] == 'active'},
            {fact for fact, entry in entries.items() if entry['state'] == 'pending'})


def evaluate_feature_policy(baseline, candidate, trusted_policy, candidate_policy):
    """Compare separately acquired facts and policy documents.

    Only the independently supplied trusted policy can authorize additions.
    This pure evaluator is not a CI trust anchor: a caller must load the
    baseline and policy from the selected trusted commit, never candidate
    input, and bind candidate facts to the tested checkout.
    """
    old, new = _feature_facts(baseline), _feature_facts(candidate)
    trusted = feature_policy_entries(trusted_policy)
    proposed = feature_policy_entries(candidate_policy)
    active, pending = _feature_policy_sets(trusted)
    new_active, new_pending = _feature_policy_sets(proposed)
    if active != old:
        raise InspectionError('trusted feature policy active entries differ from trusted inventory')
    added, removed = new - old, old - new
    unauthorized = added - pending
    # Pending approvals are deliberately absent from the actual manifest
    # inventory. Establish them in a policy-only transition first.
    introduced_pending = new_pending - pending
    rearmed = introduced_pending & active
    mixed_approval = introduced_pending if added or removed else set()
    changed_approval = {
        fact for fact in added & pending & new_active
        if any(trusted[fact][key] != proposed[fact][key]
               for key in ('reason', 'owner_role', 'issue', 'exit_condition'))
    }
    violations = {
        'unauthorized_additions': unauthorized,
        'missing_active_entries': new - new_active,
        'stale_active_entries': new_active - new,
        'pending_present_in_inventory': new_pending & new,
        'rearmed_retired_entries': rearmed,
        'approval_and_manifest_change': mixed_approval,
        'changed_approval_on_consumption': changed_approval,
    }
    return {
        'revision': FEATURE_POLICY_REVISION,
        'added': [list(fact) for fact in sorted(added)],
        'removed': [list(fact) for fact in sorted(removed)],
        'consumed_pending': [list(fact) for fact in sorted(added & pending & new_active)],
        'introduced_pending': [list(fact) for fact in sorted(introduced_pending)],
        'violations': {name: [list(fact) for fact in sorted(facts)]
                       for name, facts in violations.items()},
        'accepted': not any(violations.values()),
    }



def _committed_feature_policy(root, revision):
    path = 'scripts/cargo-dev-architecture.json'
    entry = run(root, ['git', 'ls-tree', revision, '--', path]).strip()
    if not re.fullmatch(r'100644 blob [0-9a-f]{40}\t' + re.escape(path), entry):
        raise InspectionError('feature policy is not a regular committed file')
    config = json.loads(run(root, ['git', 'show', revision + ':' + path]))
    return config.get('feature_policy')


def check_feature_policy(root, plan, expected_policy, expected_tested):
    """Read authorization from the selected commit, not candidate files."""
    if (not isinstance(plan, dict)
            or any(not isinstance(value, str) or not re.fullmatch('[0-9a-f]{40}', value)
                   for value in (expected_policy, expected_tested))
            or plan.get('policy_sha') != expected_policy
            or plan.get('tested_sha') != expected_tested
            or run(root, ['git', 'rev-parse', 'HEAD']).strip() != expected_tested
            or run(root, ['git', 'status', '--porcelain', '--untracked-files=no']).strip()):
        raise InspectionError('feature policy selection or checkout identity mismatch')
    trusted = _committed_feature_policy(root, expected_policy)
    proposed = _committed_feature_policy(root, expected_tested)
    if proposed is None:
        raise InspectionError('candidate lacks feature policy registry')
    actual = inspect_feature_inventory(root)
    proposed_entries = feature_policy_entries(proposed)
    if trusted is None:
        # First deployment only: old policy lacks a registry. No manifest or
        # Cargo configuration change can ride along with seed initialization.
        changed = run(root, ['git', 'diff', '--name-only', '-z', '--no-renames',
                             expected_policy, expected_tested]).split('\0')
        if any(Path(path).name in ('Cargo.toml', 'Cargo.lock', 'rust-toolchain', 'rust-toolchain.toml')
               or '.cargo' in Path(path).parts for path in changed if path):
            raise InspectionError('feature policy bootstrap must not change Cargo inputs')
        active, pending = _feature_policy_sets(proposed_entries)
        if pending or active != _feature_facts(actual):
            raise InspectionError('feature policy bootstrap must exactly describe observed legacy facts')
        return {'revision': FEATURE_POLICY_REVISION, 'accepted': True, 'bootstrap': True,
                'active_entries': len(active), 'policy_sha': expected_policy, 'tested_sha': expected_tested}
    entries = feature_policy_entries(trusted)
    # The active inventory was initially verified by bootstrap and every
    # subsequent accepted transition; no candidate approval can change it.
    active, pending = _feature_policy_sets(entries)
    baseline = {'revision': FEATURE_INVENTORY_REVISION,
                'facts': [list(fact) for fact in sorted(active)]}
    result = evaluate_feature_policy(baseline, actual, trusted, proposed)
    result.update(policy_sha=expected_policy, tested_sha=expected_tested, bootstrap=False)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--repo-root', type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument('--rules', type=Path, default=Path(__file__).with_suffix('.json'))
    parser.add_argument('--graphs-only', action='store_true', help='diagnostic mode; leaves build coverage gaps')
    parser.add_argument('--profile', action='append', help='diagnostic subset; omitted profiles are coverage gaps')
    plans = parser.add_mutually_exclusive_group()
    plans.add_argument('--plan', help='JSON plan from trusted BASE selector; absent/old plan builds full matrix')
    plans.add_argument('--plan-file', type=Path, help='complete trusted selection JSON file')
    feature_modes = parser.add_mutually_exclusive_group()
    feature_modes.add_argument('--feature-inventory', action='store_true',
                               help='diagnostic: print normalized workspace feature facts')
    feature_modes.add_argument('--compare-feature-inventory', type=Path,
                               help='diagnostic: compare with a separately selected baseline JSON')
    feature_modes.add_argument('--check-feature-policy', action='store_true',
                               help='validate tested inventory against the selected trusted policy')
    args = parser.parse_args()
    try:
        if args.check_feature_policy:
            if args.plan_file is None or args.plan is not None or args.profile or args.graphs_only:
                raise InspectionError('feature policy gate requires the trusted selection file')
            result = check_feature_policy(args.repo_root.resolve(),
                json.loads(args.plan_file.read_text(encoding='utf-8')),
                os.environ.get('POLICY_SHA'), os.environ.get('TESTED_SHA'))
            print(json.dumps(result, sort_keys=True))
            return int(not result['accepted'])
        if args.feature_inventory or args.compare_feature_inventory is not None:
            if args.plan is not None or args.plan_file is not None or args.profile or args.graphs_only:
                raise InspectionError('feature inventory mode cannot inspect architecture profiles')
            candidate = inspect_feature_inventory(args.repo_root.resolve())
            if args.feature_inventory:
                print(json.dumps(candidate, indent=2))
                return 0
            baseline = json.loads(args.compare_feature_inventory.read_text(encoding='utf-8'))
            delta = compare_feature_inventories(baseline, candidate)
            print(json.dumps(delta, indent=2))
            return int(bool(delta['added']))
        config = json.loads(args.rules.read_text(encoding='utf-8'))
        plan = (json.loads(args.plan_file.read_text(encoding='utf-8')) if args.plan_file is not None
                else json.loads(args.plan) if args.plan is not None else None)
        if (args.plan_file is not None or args.plan is not None) and not isinstance(plan, dict):
            raise InspectionError('trusted selection plan must be an object')
        report = inspect(args.repo_root.resolve(), config, not args.graphs_only, args.profile, plan)
    except (InspectionError, OSError, ValueError, KeyError, TypeError, AttributeError, StopIteration) as error:
        report = {'results': [{'status': 'inspection_error', 'reason': str(error)}]}
    print(json.dumps(report, indent=2))
    return int(any(r['status'] not in ('pass', 'not_required', 'deferred_to_full', 'covered_by_same_run', 'warning') for r in report['results']))


if __name__ == '__main__':
    sys.exit(main())
