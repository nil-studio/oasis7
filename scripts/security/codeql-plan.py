#!/usr/bin/env python3
"""Stdlib-only advisory routing. Run trusted base code/policy, never candidate imports."""
import argparse
import hashlib
import json
import pathlib
import posixpath
import re
import subprocess
import sys
import tomllib

UNITS = [('actions-repo', 'actions'), ('python-repo', 'python'),
         ('javascript-repo', 'javascript-typescript'), ('rust-repo', 'rust')]

# Exact engineering bundle consumed by the Rust validator and Python CI summary.
# This registers input ownership, not a scan exclusion or an enabled batch.
WASM_CANDIDATE_INPUTS = {
    'crates/oasis7_runtime/src/world/artifacts/builtin_wasm_candidate_baseline.v1.json',
    'crates/oasis7_runtime/src/world/artifacts/m1_builtin_modules.source-rule2-candidate.identity.json',
    'crates/oasis7_runtime/src/world/artifacts/m1_builtin_modules.source-rule2-candidate.sha256',
    'crates/oasis7_runtime/src/world/artifacts/m4_builtin_modules.source-rule2-candidate.identity.json',
    'crates/oasis7_runtime/src/world/artifacts/m4_builtin_modules.source-rule2-candidate.sha256',
    'crates/oasis7_runtime/src/world/artifacts/m5_builtin_modules.source-rule2-candidate.identity.json',
    'crates/oasis7_runtime/src/world/artifacts/m5_builtin_modules.source-rule2-candidate.sha256',
}


# Exact fixed SDK metadata read by the Python verifier. The JavaScript
# builder reads patch/provenance, but only writes the receipt; no batch grant.
CACHE_SDK_METADATA_INPUTS = {
    '.github/actions/cache-sdk/build-receipt.json': ('python-repo',),
    '.github/actions/cache-sdk/provenance.json': ('python-repo', 'javascript-repo'),
    '.github/actions/cache-sdk/sdk-patch.json': ('python-repo', 'javascript-repo'),
}


# Exact Worker fixtures consumed by both Rust and JavaScript tests.
# Neighboring JSON inputs remain unregistered and fail closed.
WORKERS_SHARED_TEST_INPUTS = {
    'crates/oasis7_dev_test_worker/tests/fixtures/account-site-rows.json',
    'crates/oasis7_dev_test_worker/tests/fixtures/policy.json',
    'crates/oasis7_dev_test_worker/tests/fixtures/policy-large-input.json',
    'crates/oasis7_dev_test_worker/tests/fixtures/policy-large-bindings.json',
}


# Exact non-executable GitHub issue forms/chooser metadata. This is not a
# directory or YAML exclusion; possible embedded/build consumers still apply.
ISSUE_METADATA_INPUTS = {
    '.github/ISSUE_TEMPLATE/code-development.yml',
    '.github/ISSUE_TEMPLATE/config.yml',
    '.github/ISSUE_TEMPLATE/decision.yml',
    '.github/ISSUE_TEMPLATE/defect.yml',
    '.github/ISSUE_TEMPLATE/document.yml',
    '.github/ISSUE_TEMPLATE/test.yml',
}

# Exact metadata and documentation inputs in fixed vendor patches. Neighboring or
# version-bumped paths remain unregistered and fail closed until reviewed.
PRISTINE_RING_DIRECTORY = 'vendor/ring-0.17.14'
PRISTINE_RING_COUNT = 391
PRISTINE_RING_TREE_SHA256 = '2effe890b0ab08b17f85a1fcbbf15c36eac539489036fbd92cdea8252028b3e9'
RING_LINUX_NAMESPACE_TREE_SHA256 = 'df06415bd91f7443e57394c7adac9e6a3e9e2fbb0c786ee5c2cae93d35ce4ebb'
RING_NAMESPACE_PROBE_INPUTS = {
    'scripts/fixtures/gateway-ring-namespace/probe-lock.toml.in',
    'scripts/fixtures/gateway-ring-namespace/probe-main.rs.in',
    'scripts/fixtures/gateway-ring-namespace/probe-manifest.toml.in',
}



VENDOR_RUST_METADATA_INPUTS = {
    'vendor/h2-0.4.15/.cargo_vcs_info.json',
    'vendor/h2-0.4.15/.github/FUNDING.yml',
    'vendor/h2-0.4.15/.github/workflows/CI.yml',
    'vendor/h2-0.4.15/.gitignore',
    'vendor/h2-0.4.15/CHANGELOG.md',
    'vendor/h2-0.4.15/CONTRIBUTING.md',
    'vendor/h2-0.4.15/Cargo.toml.orig',
    'vendor/h2-0.4.15/LICENSE',
    'vendor/h2-0.4.15/README.md',
    'vendor/rustls-0.23.46/.cargo_vcs_info.json',
    'vendor/rustls-0.23.46/.clippy.toml',
    'vendor/rustls-0.23.46/Cargo.toml.orig',
    'vendor/rustls-0.23.46/LICENSE-APACHE',
    'vendor/rustls-0.23.46/LICENSE-ISC',
    'vendor/rustls-0.23.46/LICENSE-MIT',
    'vendor/rustls-0.23.46/README.md',
    'vendor/snow-0.10.0/Cargo.toml.orig',
    'vendor/snow-0.10.0/LICENSE-APACHE',
    'vendor/snow-0.10.0/LICENSE-MIT',
    # Noise vectors are include_str! inputs to the Rust vector test binary.
    'vendor/snow-0.10.0/tests/vectors/cacophony.txt',
    'vendor/snow-0.10.0/tests/vectors/snow.txt',
    'vendor/snow-0.10.0/tests/vectors/snow-extended.txt',
    'vendor/eventsource-stream-0.2.3/Cargo.toml.orig',
    'vendor/if-watch-3.2.2/Cargo.toml.orig',
    'vendor/libp2p-quic-0.15.0/.gitignore',
    'vendor/libp2p-quic-0.15.0/LICENSE',
}

VENDOR_PROVENANCE_INPUTS = {
    'vendor/h2-0.4.15/local-patch-sha256.json',
    'vendor/h2-0.4.15/upstream-source-sha256.json',
    'vendor/rustls-0.23.46/local-patch-sha256.json',
    'vendor/rustls-0.23.46/upstream-source-sha256.json',
    'vendor/snow-0.10.0/upstream-source-sha256.json',
    'vendor/eventsource-stream-0.2.3/local-patch-sha256.json',
    'vendor/eventsource-stream-0.2.3/upstream-source-sha256.json',
    'vendor/if-watch-3.2.2/upstream-source-sha256.json',
    'vendor/libp2p-quic-0.15.0/local-patch-sha256.json',
    'vendor/libp2p-quic-0.15.0/upstream-source-sha256.json',
}

RUST_TEST_FIXTURE_PATH_RE = re.compile(
    r'^crates/([A-Za-z0-9_-]+)/'
    r'(?:fixtures|testdata|tests/fixtures|'
    r'src/(?:[A-Za-z0-9_.-]+/)*(?:fixtures|test_data|test_fixtures|serialization_fixtures))/'
    r'(?:[A-Za-z0-9_.-]+/)*[A-Za-z0-9_.-]+$'
)
RUST_TEST_FIXTURE_SUFFIXES = ('.json', '.cbor', '.zst', '.signing', '.bin')

STATIC_ASSET_PREFIXES = (
    'doc/',
    'site/',
    '.github/pr-assets/',
    'skills/',
    'tools/oasis7-command-center/',
    'crates/oasis7_viewer/',
    'crates/pixel_world_bridge/assets/',
)
STATIC_MEDIA_SUFFIXES = ('.svg', '.png', '.webp', '.ico', '.otf')

MANAGED_FIRST_PARTY_META_PREFIXES = (
    'crates/',
    'tools/',
    'scripts/',
    'doc/',
    'site/',
    'skills/',
    '.agents/',
)
MANAGED_IGNORE_OR_LICENSE_NAMES = frozenset({
    '.gitignore',
    'LICENSE',
    'COPYING',
    'UNLICENSE',
})
MANAGED_IGNORE_OR_LICENSE_PATHS = frozenset({
    '.gitignore',
    'LICENSE',
    'site/vendor/reveal.js/LICENSE',
    'skills/humanizer-zh/LICENSE',
    'tools/oasis7-command-center/.gitignore',
    'crates/oasis7_agent_api/protocol_codegen/.gitignore',
    'crates/oasis7_agent_api/protocol_conformance/.gitignore',
    'crates/oasis7_dev_test_worker/.gitignore',
    'crates/oasis7_viewer/.gitignore',
})


_PLAIN_LICENSE_RE = re.compile(r'^LICENSE-[A-Za-z0-9_+-]+(?:\.[0-9]+)*(?:\.(?:txt|md))?$')


def _is_managed_ignore_or_license(path, name):
    if path in MANAGED_IGNORE_OR_LICENSE_PATHS:
        return True
    if not (path == name or path.startswith(MANAGED_FIRST_PARTY_META_PREFIXES)):
        return False
    return name in MANAGED_IGNORE_OR_LICENSE_NAMES or _PLAIN_LICENSE_RE.fullmatch(name) is not None


def _qualified_pristine_ring_inputs(root, trees, cache):
    """Route only stock or namespace-qualified Ring inputs to the Rust package unit."""
    key = 'pristine_ring_inputs'
    if cache is not None and key in cache:
        return cache[key]
    qualified = set()
    prefix = PRISTINE_RING_DIRECTORY.encode() + b'/'
    for ref, _, _ in trees:
        tree = git(root, 'ls-tree', '-rz', ref, '--', PRISTINE_RING_DIRECTORY)
        if not tree:
            continue
        entries = {}
        for record in filter(None, tree.split(b'\0')):
            metadata, name = record.split(b'\t', 1)
            mode, kind, oid = metadata.split()
            if mode != b'100644' or kind != b'blob' or not name.startswith(prefix):
                raise ValueError(f'unqualified pristine Ring tree entry: {name!r}')
            entries[name] = oid
        if len(entries) != PRISTINE_RING_COUNT:
            raise ValueError('pristine Ring archive file count differs from the trusted pin')
        blobs = read_blobs(root, entries.values())
        fingerprint = hashlib.sha256()
        for name, oid in sorted(entries.items()):
            digest = hashlib.sha256(blobs[oid]).hexdigest().encode()
            fingerprint.update(name[len(prefix):] + b'\0' + digest + b'\n')
        if fingerprint.hexdigest() not in (PRISTINE_RING_TREE_SHA256, RING_LINUX_NAMESPACE_TREE_SHA256):
            raise ValueError('pristine Ring archive content differs from the trusted pin')
        qualified.update(name.decode() for name in entries)
    if cache is not None:
        cache[key] = qualified
    return qualified


def _patched_rust_vendor_dirs(root, trees, cache=None):
    if cache is not None and 'patched_vendor_dirs' in cache:
        return cache['patched_vendor_dirs']
    manifest_oids = [blobs['Cargo.toml'] for _, _, blobs in trees if 'Cargo.toml' in blobs]
    fetched = read_blobs(root, manifest_oids)
    patched_dirs = set()
    for _, _, blobs in trees:
        oid = blobs.get('Cargo.toml')
        if oid is None or oid not in fetched:
            continue
        try:
            parsed = tomllib.loads(fetched[oid].decode('utf-8', 'strict'))
        except (UnicodeDecodeError, ValueError) as exc:
            raise ValueError('root Cargo.toml unreadable for vendor patch routing') from exc
        patch_tables = parsed.get('patch')
        if not isinstance(patch_tables, dict):
            continue
        for reg_table in patch_tables.values():
            if not isinstance(reg_table, dict):
                continue
            for spec in reg_table.values():
                if not isinstance(spec, dict) or not isinstance(spec.get('path'), str):
                    continue
                norm = posixpath.normpath(spec['path'].rstrip('/'))
                parts = norm.split('/')
                if (len(parts) == 2 and parts[0] == 'vendor'
                        and parts[1] not in ('', '.', '..')
                        and f'{norm}/Cargo.toml' in blobs):
                    patched_dirs.add(norm)
    frozen = frozenset(patched_dirs)
    if cache is not None:
        cache['patched_vendor_dirs'] = frozen
    return frozen


def _patched_vendor_units(root, path, trees, embedded, cache=None):
    if not path.startswith('vendor/'):
        return None
    parts = pathlib.PurePosixPath(path).parts
    if len(parts) < 3:
        return None
    vendor_dir = f'vendor/{parts[1]}'
    rel_parts = parts[2:]
    suffix = pathlib.PurePosixPath(path).suffix.lower()
    patched_dirs = _patched_rust_vendor_dirs(root, trees, cache)
    if vendor_dir in patched_dirs:
        if len(rel_parts) == 1:
            fname = rel_parts[0]
            if (fname in ('Cargo.toml.orig', '.gitignore', 'LICENSE', 'COPYING', 'UNLICENSE')
                    or _PLAIN_LICENSE_RE.fullmatch(fname) is not None):
                return ('rust-repo',)
            if fname in ('upstream-source-sha256.json', 'local-patch-sha256.json'):
                return ('python-repo', 'rust-repo')
        if suffix == '.txt':
            if path in embedded:
                return ('rust-repo',)
            raise ValueError('unregistered input: ' + path)
        if suffix in ('.md', '.rst', '.adoc'):
            return ()
        raise ValueError('unregistered input: ' + path)
    return None

MANAGED_ROOT_OR_CONFIG_INPUTS = {
    # Checked against the live Rust AST by action_seed_codegen --check.
    'tools/action_seed_codegen/source_declarations.tsv': ('rust-repo',),
    'tools/action_seed_codegen/module_output_wire_declarations.tsv': ('rust-repo',),
    'tools/action_seed_codegen/module_output_wire_contracts.txt': ('rust-repo',),
    'ci/policy.toml': ('actions-repo', 'python-repo', 'rust-repo'),
    'ci/workflows/rust-full.yml.tmpl': ('actions-repo', 'python-repo', 'rust-repo'),
    'ci/workflows/rust.yml.tmpl': ('actions-repo', 'python-repo', 'rust-repo'),
    'config/chain-pos-defaults.env': ('rust-repo', 'actions-repo'),
    'config.example.toml': ('python-repo',),
    'skills-lock.json': ('python-repo',),
    'crates/oasis7_game_client/tests/fixtures/dev_test_codex.config.toml': ('rust-repo',),
    'crates/oasis7_game_client_sdk/src/operation_lifecycle_vectors.json': ('rust-repo',),
    'crates/oasis7_formal_fixture_source/tests/fixtures/runtime_history/gen.bin': ('rust-repo',),
    'crates/oasis7_formal_protocol/tests/fixtures/runtime_history/some-zero.bin': ('rust-repo',),
    # Frozen historical guest and its provenance are exact validation inputs.
    'crates/oasis7_runtime/tests/fixtures/action_legacy_guest_v1/m1.rule.transfer.wasm': ('rust-repo',),
    'crates/oasis7_runtime/tests/fixtures/action_legacy_guest_v1/provenance.json': ('rust-repo', 'python-repo'),
    'crates/oasis7_runtime/tests/fixtures/action_legacy_guest_v1/wasm-fixtures-manifest.json': ('rust-repo', 'python-repo'),
    # Embedded by institution_migration_v1_report_tests.rs; unrelated Python
    # manifests share this basename, so register only this concrete Rust input.
    'crates/oasis7_runtime/tests/fixtures/world_runtime/institution-migration-v1/manifest.json': ('rust-repo',),
    'crates/oasis7_world_projection/fixtures/SOURCE': ('rust-repo',),
    'crates/oasis7_world_projection/fixtures/public.json': ('rust-repo',),
    'crates/oasis7_world_projection/fixtures/response.json': ('rust-repo',),
    'crates/oasis7_world_state/fixtures/SOURCE': ('rust-repo',),
    'crates/oasis7_world_state/fixtures/journal.json': ('rust-repo',),
    'crates/oasis7_world_state/fixtures/snapshot.json': ('rust-repo',),
    'crates/oasis7_world_state_records/src/events/domain_event/serialization_fixtures/provenance.json': ('rust-repo',),
    'crates/oasis7_world_state_records/src/events/domain_event_debug_baseline.json': ('rust-repo',),
    'crates/oasis7_world_state/src/state/world_state_deserialize_enriched_legacy_oracle.json': ('rust-repo',),
    'crates/oasis7_world_state/src/state/world_state_deserialize_enriched_sequence.cbor': ('rust-repo',),
    'crates/oasis7_world_state/src/state/world_state_deserialize_legacy_oracle.json': ('rust-repo',),
    'crates/oasis7_builtin_wasm_modules/_templates/module_observe.json': ('rust-repo', 'python-repo', 'actions-repo'),
    'crates/oasis7_builtin_wasm_modules/m1_rule_move/observability/module_observe.json': ('rust-repo', 'python-repo', 'actions-repo'),
}

MANAGED_SCRIPTS_STRUCTURED_INPUTS = {
    # The packaging workflow calls a Python driver to generate the Rust
    # production graph. Keep this list exact so new rules require review.
    **{f'scripts/governance/bazel/{name}': ('actions-repo', 'python-repo', 'rust-repo')
       for name in ('.bazelversion', 'BUILD.bazel', 'MODULE.bazel', 'MODULE.bazel.lock', 'ecs.bzl', 'libsqlite3-sys.patch')},
    'scripts/ecs-preview-compatibility.example.json': ('actions-repo', 'python-repo'),
    'scripts/ecs-preview-config.example.json': ('actions-repo', 'python-repo'),
    'scripts/fixtures/oasis7-governance-root.v1.json': ('actions-repo', 'python-repo'),
    'scripts/public-testnet-validator-triad-inventory.v1.json': ('actions-repo', 'python-repo'),
    'scripts/check-rust-hygiene-tier-full-ledger.json': ('actions-repo', 'python-repo'),
    'scripts/rust-duplicate-dependency-baseline.json': ('actions-repo', 'python-repo'),
    'scripts/tests/fixtures/engineering-telemetry/input.json': ('python-repo',),
    'scripts/governance/ci_replay/curated_corpus.json': ('python-repo',),
    'scripts/p2p-public-testnet-triad-sequencer.service': ('actions-repo',),
    'scripts/provider-remote-https/oasis7-remote-provider-bridge.service': ('actions-repo',),
    'scripts/public-testnet-faucet/oasis7-public-testnet-faucet.service': ('actions-repo',),
    'scripts/provider-remote-https/t2t.oasis7.tech.nginx.conf': ('actions-repo',),
    'scripts/public-testnet-faucet/public-testnet-faucet.env.example': ('actions-repo',),
    'scripts/windows-release-installer.nsi': ('actions-repo',),
    'scripts/service-readback': ('actions-repo',),
}


def _cross_language_corpus(root, trees, exclusions, cache):
    if cache is not None and 'corpus' in cache:
        return cache['corpus']
    py_exts = ('.py', '.pyi')
    js_exts = ('.js', '.jsx', '.ts', '.tsx', '.mjs', '.cjs')
    py_oids = []
    js_oids = []
    for _, files, blobs in trees:
        for src in files:
            if src.startswith(tuple(exclusions)) or src.startswith('scripts/security/'):
                continue
            suf = pathlib.PurePosixPath(src).suffix.lower()
            oid = blobs.get(src)
            if oid is None:
                continue
            if suf in py_exts:
                py_oids.append(oid)
            elif suf in js_exts:
                js_oids.append(oid)
    fetched = read_blobs(root, py_oids + js_oids)
    py_texts = [fetched[oid].decode('utf-8', 'replace') for oid in py_oids if oid in fetched]
    js_texts = [fetched[oid].decode('utf-8', 'replace') for oid in js_oids if oid in fetched]
    corpus = (py_texts, js_texts)
    if cache is not None:
        cache['corpus'] = corpus
    return corpus


def _cross_language_units(root, basename, trees, exclusions, cache=None):
    py_texts, js_texts = _cross_language_corpus(root, trees, exclusions, cache)
    units = []
    if any(basename in txt for txt in py_texts):
        units.append('python-repo')
    if any(basename in txt for txt in js_texts):
        units.append('javascript-repo')
    return tuple(units)


def is_pure_rust_crate_test_fixture(root, path, all_files, hybrid_crates, trees, exclusions, *, cross_lang_cache=None):
    """Admit static test data in pure-Rust crate fixture directories; fail closed on hybrid or cross-language fixtures."""
    pure_path = pathlib.PurePosixPath(path)
    if pure_path.suffix not in RUST_TEST_FIXTURE_SUFFIXES:
        return False
    match = RUST_TEST_FIXTURE_PATH_RE.match(path)
    if match is None:
        return False
    crate = match.group(1)
    if f'crates/{crate}/Cargo.toml' not in all_files or crate in hybrid_crates:
        return False
    return not _cross_language_units(root, pure_path.name, trees, exclusions, cross_lang_cache)


def batch_modes(raw):
    def unique(pairs):
        result = {}
        for key, value in pairs:
            if key in result:
                raise ValueError("duplicate batch key")
            result[key] = value
        return result
    value = json.loads(raw or "{}", object_pairs_hook=unique)
    allowed = {unit + "/" + profile for unit, _ in UNITS for profile in ("default", "extended")}
    if not isinstance(value, dict) or any(key not in allowed or mode not in ("baseline", "observe")
                                        or (key.endswith("/extended") and mode == "observe")
                                        for key, mode in value.items()):
        raise ValueError("invalid CodeQL batch modes")
    return value


def git(root, *args):
    result = subprocess.run(['git', '-C', str(root), *args], capture_output=True)
    if result.returncode:
        raise ValueError('Git input unreadable: ' + result.stderr.decode('utf-8', 'replace').strip())
    return result.stdout


def paths(data):
    values = data.decode('utf-8', 'strict').split('\0')
    result = [v for v in values if v]
    for path in result:
        if path.startswith('/') or '..' in pathlib.PurePosixPath(path).parts:
            raise ValueError('unsafe repository path')
    return result


def inventory(root, oid, *, with_blobs=False):
    entries = git(root, 'ls-tree', '-rz', oid).split(b'\0')
    files, symlinks, blobs = [], set(), {}
    for entry in entries:
        if not entry:
            continue
        meta, name = entry.split(b'\t', 1)
        path = paths(name)[0]
        files.append(path)
        if meta.startswith(b'120000 '):
            symlinks.add(path)
        elif with_blobs:
            parts = meta.split()
            if len(parts) == 3 and parts[1] == b'blob':
                blobs[path] = parts[2]
    return (files, symlinks, blobs) if with_blobs else (files, symlinks)


def read_blobs(root, blob_oids):
    unique = list(dict.fromkeys(blob_oids))
    if not unique:
        return {}
    proc = subprocess.run(['git', '-C', str(root), 'cat-file', '--batch'],
                          input=b''.join(oid + b'\n' for oid in unique), capture_output=True)
    if proc.returncode != 0:
        raise ValueError('embedded input blob batch unreadable')
    data = proc.stdout
    fetched, offset = {}, 0
    for oid in unique:
        end = data.find(b'\n', offset)
        fields = data[offset:end].split() if end >= offset else []
        if len(fields) != 3 or fields[:2] != [oid, b'blob'] or not fields[2].isdigit():
            raise ValueError('invalid embedded input blob header')
        size = int(fields[2])
        start, offset = end + 1, end + 1 + size
        if data[offset:offset + 1] != b'\n':
            raise ValueError('incomplete embedded input blob body')
        fetched[oid] = data[start:offset]
        offset += 1
    if offset != len(data):
        raise ValueError('unexpected trailing embedded input blob data')
    return fetched


def changes(root, base, head):
    tokens = paths(git(root, 'diff', '--name-status', '-z', '--find-renames', base, head, '--'))
    result = []
    index = 0
    while index < len(tokens):
        status = tokens[index]
        count = 2 if status[0] in 'RC' else 1
        if status[0] not in 'AMDTURC' or index + count >= len(tokens):
            raise ValueError('incomplete Git diff')
        result.extend(tokens[index + 1:index + count + 1])
        index += count + 1
    return sorted(set(result))


def _classify_path(
    root,
    path,
    all_files,
    hybrid_crates,
    trees,
    exclusions,
    embedded,
    dynamic_includes,
    build_scripts,
    action_consumers,
    add,
    all_units,
    *,
    cross_lang_cache=None,
):
    name = pathlib.PurePosixPath(path).name
    suffix = pathlib.PurePosixPath(path).suffix.lower()
    if path.startswith(tuple(exclusions)):
        return
    if path.startswith('scripts/security/') or path == '.github/workflows/codeql.yml':
        all_units('scan configuration: ' + path)
    elif name == '.gitattributes':
        all_units('Git checkout attributes: ' + path)
    elif path == '.gitmodules':
        all_units('Git submodule manifest: ' + path)
    elif path == PRISTINE_RING_DIRECTORY or path.startswith(PRISTINE_RING_DIRECTORY + '/'):
        if path not in _qualified_pristine_ring_inputs(root, trees, cross_lang_cache):
            raise ValueError('unregistered pristine Ring input: ' + path)
        add('rust-repo', path)
    elif path in VENDOR_RUST_METADATA_INPUTS:
        # Metadata travels with these fixed Rust dependencies; do not treat
        # neighboring unclassified files as registered or excluded.
        add('rust-repo', path)
    elif path in VENDOR_PROVENANCE_INPUTS:
        # Consumed by scripts/tests/libp2p-security-source.test.py and paired with
        # the fixed Rust vendor packages; neighboring files stay closed.
        add('python-repo', path)
        add('rust-repo', path)
    elif suffix == '.rs' or name in ('Cargo.toml', 'Cargo.lock', 'rust-toolchain', 'rust-toolchain.toml') or path.startswith('.cargo/'):
        add('rust-repo', path)
    elif suffix in ('.py', '.pyi') or name in ('pyproject.toml', 'requirements.txt', 'Pipfile', 'Pipfile.lock', 'poetry.lock', 'uv.lock', 'setup.cfg', 'setup.py'):
        add('python-repo', path)
    elif path in (
        'crates/oasis7_viewer/viewer_base.css',
        'crates/oasis7_viewer/viewer_base_tokens.css',
        'crates/oasis7_viewer/viewer_base_visual_fixtures.css',
        'crates/oasis7_viewer/viewer_base_shell_surfaces.css',
        'crates/oasis7_viewer/viewer_base_cards.css',
        'crates/oasis7_viewer/viewer_base_layout.css',
        'crates/oasis7_viewer/viewer_base_stage_controls.css',
        'crates/oasis7_viewer/viewer_base_components.css',
        'crates/oasis7_viewer/viewer_base_overlays.css',
        'crates/oasis7_viewer/viewer_terminal_shell.css',
        'crates/oasis7_viewer/viewer_terminal_shell_base.css',
        'crates/oasis7_viewer/viewer_terminal_shell_panels.css',
        'crates/oasis7_viewer/software_safe_src/local_gateway.css',
    ):
        # Exact Viewer HTML/build/test inputs; other CSS stays unregistered.
        # Possible Rust consumers are still added below.
        add('javascript-repo', path)
    elif path.startswith(('site/', 'doc/', 'tools/oasis7-command-center/')) and suffix == '.css':
        add('javascript-repo', path)
    elif path.startswith('site/') and suffix == '.xml':
        add('javascript-repo', path)
    elif suffix in ('.js', '.jsx', '.ts', '.tsx', '.mjs', '.cjs', '.html', '.htm', '.vue', '.svelte', '.hbs', '.ejs') or name in ('package.json', 'package-lock.json', 'yarn.lock', 'pnpm-lock.yaml', 'tsconfig.json'):
        add('javascript-repo', path)
    elif path.startswith('.github/workflows/') or name in ('action.yml', 'action.yaml'):
        add('actions-repo', path)
    elif path in RING_NAMESPACE_PROBE_INPUTS:
        add('actions-repo', path)
        add('rust-repo', path)
    elif path in ('scripts/ci-required-scope.json', 'scripts/ci-ordinary-harness-costs.json',
                  'scripts/cargo-dev-architecture.json',
                  'scripts/ci-h2-0.4.15-originals.json', 'scripts/ci-rustls-0.23.46-originals.json',
                  'scripts/ci-ring-0.17.14-originals.json', 'scripts/ci-ring-0.17.14-linux-namespace.json'):
        # Fixed CI policies consumed by the Python planning/architecture
        # tools and rust.yml's selection or execution. This is not a blanket
        # JSON registration; possible Rust consumers are still added below.
        add('actions-repo', path)
        add('python-repo', path)
    elif path == 'scripts/provider-remote-https/remote-provider-bridge.env.example':
        # Exact deployment template for shell launch and Python provider routing.
        # Neighboring opaque inputs remain fail-closed; Rust consumers are checked below.
        add('actions-repo', path)
        add('python-repo', path)
    elif path == 'scripts/ci-formal-process-suites.json':
        # The Formal planner and artifact verifier consume this inventory.
        add('python-repo', path)
    elif path in CACHE_SDK_METADATA_INPUTS:
        for unit in CACHE_SDK_METADATA_INPUTS[path]:
            add(unit, path)
    elif path == 'deny.toml':
        # Exact cargo-deny policy consumed by CI shell/Actions, not Rust source.
        # Preserve possible embedded/build consumers below and batch limits.
        add('actions-repo', path)
    elif path in ('.dockerignore', 'docker/wasm-builder/Dockerfile'):
        # Fixed canonical builder inputs consumed by Actions, Python context
        # contracts and Rust producer recipes. Keep the consumer union below.
        add('actions-repo', path)
        add('python-repo', path)
        add('rust-repo', path)
    elif path in ('docker/ci-base/Dockerfile', 'docker/ci-base/build.sh',
                  'docker/ci-base/runtime-packages.txt', 'docker/ci-base/build-packages.txt'):
        add('actions-repo', path)
    elif path in ('docker/ci-base/ecs-oss/Dockerfile', 'docker/ci-base/ecs-oss/build.sh',
                  'docker/ci-base/package-runtime/Dockerfile', 'docker/ci-base/package-runtime/build.sh',
                  'docker/ci-base/workspace-support-fixture/Dockerfile',
                  'docker/ci-base/workspace-support-fixture/build.sh'):
        add('actions-repo', path)
    elif path in ('docker/ci-base/ecs-oss/artifacts.json', 'docker/ci-base/package-runtime/artifacts.json'):
        # Exact lock consumed by the leaf build and its Python downloader
        # and capability smoke. Adjacent JSON stays unregistered.
        add('actions-repo', path)
        add('python-repo', path)
    elif path == '.github/dependabot.yml':
        # GitHub dependency-update data, also parsed by the Python coverage
        # guard. It is not executable Actions YAML.
        add('python-repo', path)
    elif path in ISSUE_METADATA_INPUTS:
        # GitHub renders these as form data or static service templates, not executable Actions YAML.
        pass
    elif path in WASM_CANDIDATE_INPUTS:
        add('python-repo', path)
        add('rust-repo', path)
    elif path in (
        'crates/oasis7_runtime/src/world/artifacts/m1_builtin_modules.identity.json',
        'crates/oasis7_runtime/src/world/artifacts/m1_storage_power_v0_2_0.identity.json',
        'crates/oasis7_runtime/src/world/artifacts/m4_builtin_modules.identity.json',
        'crates/oasis7_runtime/src/world/artifacts/m5_builtin_modules.identity.json',
    ) or (path.startswith('crates/oasis7_runtime/src/world/artifacts/') and suffix == '.sha256'):
        add('python-repo', path)
        add('rust-repo', path)
    elif path.startswith('crates/oasis7_simulator/scenarios/') and suffix == '.json':
        add('rust-repo', path)
    elif path == 'tools/scenario_test_runner/scenarios/triad_p2p.yaml':
        # Exact data fixture read by the Rust scenario runner, not Actions YAML.
        add('rust-repo', path)
    elif path in WORKERS_SHARED_TEST_INPUTS:
        add('javascript-repo', path)
        add('rust-repo', path)
    elif path in (
        'crates/oasis7_dev_test_worker/wrangler.toml',
        'crates/oasis7_dev_test_worker/wrangler.gateway.example.toml',
    ):
        # Exact deployment inputs for the JS ingress and Rust Wasm/DO class.
        # Other TOML remains unregistered; this does not enable any batch.
        add('javascript-repo', path)
        add('rust-repo', path)
    elif path in MANAGED_ROOT_OR_CONFIG_INPUTS:
        for unit in MANAGED_ROOT_OR_CONFIG_INPUTS[path]:
            add(unit, path)
    elif path in MANAGED_SCRIPTS_STRUCTURED_INPUTS:
        for unit in MANAGED_SCRIPTS_STRUCTURED_INPUTS[path]:
            add(unit, path)
    elif path.startswith('scripts/tests/fixtures/') and suffix in ('.json', '.ndjson', '.yaml', '.yml', '.toml'):
        add('actions-repo', path)
        add('python-repo', path)
        for unit in _cross_language_units(root, name, trees, exclusions, cross_lang_cache):
            add(unit, path)
    elif path.startswith(STATIC_ASSET_PREFIXES) and suffix in STATIC_MEDIA_SUFFIXES:
        pass
    elif (
        path.startswith('doc/')
        and not path.startswith('doc/.governance/')
        and path != 'doc/testing/evidence/inventory.json'
        and suffix in ('.json', '.tsv', '.jsonl')
    ):
        add('python-repo', path)
    elif path.startswith('.codex/') and suffix == '.toml':
        add('python-repo', path)
    elif path.startswith('skills/') and suffix in ('.yaml', '.json'):
        add('python-repo', path)
    elif path.startswith('.agents/') and suffix == '.json':
        add('python-repo', path)
    elif path.startswith('tools/oasis7-command-center/') and suffix == '.json':
        add('javascript-repo', path)
        add('rust-repo', path)
    elif path.startswith('crates/oasis7_agent_api/') and suffix in ('.json', '.cbor') and (
        path.startswith('crates/oasis7_agent_api/protocol_codegen/')
        or path.startswith('crates/oasis7_agent_api/protocol_conformance/fixtures/')
        or path.startswith('crates/oasis7_agent_api/src/world_action/test_data/')
        or path.startswith('crates/oasis7_agent_api/tests/fixtures/')
        or path == 'crates/oasis7_agent_api/src/game/read_bootstrap.openapi.json'
        or path == 'crates/oasis7_agent_api/src/test_data/starter_oc_receipts_v1.json'
    ):
        add('rust-repo', path)
        for unit in _cross_language_units(root, name, trees, exclusions, cross_lang_cache):
            add(unit, path)
        if path.startswith(('crates/oasis7_agent_api/protocol_codegen/', 'crates/oasis7_agent_api/protocol_conformance/')):
            add('python-repo', path)
            add('javascript-repo', path)
    elif path.startswith('fixtures/') and suffix in ('.json', '.ndjson'):
        add('rust-repo', path)
        add('actions-repo', path)
        for unit in _cross_language_units(root, name, trees, exclusions, cross_lang_cache):
            add(unit, path)
    elif is_pure_rust_crate_test_fixture(
        root, path, all_files, hybrid_crates, trees, exclusions, cross_lang_cache=cross_lang_cache
    ):
        add('rust-repo', path)
    elif _is_managed_ignore_or_license(path, name):
        pass
    elif path == 'vendor/actions-cache-explicit-context/licenses.txt':
        pass
    elif (vendor_units := _patched_vendor_units(root, path, trees, embedded, cross_lang_cache)) is not None:
        for unit in vendor_units:
            add(unit, path)
    elif path.startswith(('vendor/', 'vendor-')):
        raise ValueError('unregistered input: ' + path)
    elif suffix not in ('.md', '.rst', '.txt', '.adoc', '.sh'):
        raise ValueError('unregistered input: ' + path)
    # build.rs can read arbitrary repository data or invoke generators. No
    # suffix proves non-consumption, including documents and scripts. Keep
    # old-side consumers when the build script itself has been removed.
    if path in embedded or dynamic_includes or build_scripts:
        add('rust-repo', 'embedded or possible build input: ' + path)
    # Shell is not a CodeQL language. A script can still change a workflow
    # boundary; dynamic commands prevent a complete literal consumer graph.
    # With any old/new workflow or local action, conservatively select Actions.
    if suffix == '.sh' and action_consumers:
        add('actions-repo', 'workflow or possible action input: ' + path)


def plan(args):
    batches = batch_modes(getattr(args, 'batch_modes', '{}'))
    scope = getattr(args, 'maintenance_scope', 'all')
    if scope not in ('all', 'non-rust', 'rust') or (args.event == 'pull_request' and scope != 'all'):
        raise ValueError('invalid maintenance scope for event')
    root = pathlib.Path(args.repo_root).resolve()
    raw = pathlib.Path(args.policy).read_bytes()
    policy = json.loads(raw)
    if policy.get('schema') != 'oasis7-codeql-policy/v1' or policy.get('units') != [dict(unit=u, language=l) for u, l in UNITS]:
        raise ValueError('invalid fixed-unit policy')
    # Exclusions are fixed: a candidate policy must not silently widen them.
    exclusions = ['third_party/', 'target/', 'node_modules/', 'dist/', '.pm/']
    if policy.get('excluded_prefixes') != exclusions:
        raise ValueError('unapproved exclusion policy')
    ids = {}
    for key, ref in [('event_base', args.base), ('source_head', args.head), ('checkout', args.checkout or 'HEAD')]:
        if ref.startswith('-'):
            raise ValueError('invalid Git identity')
        ids[key] = git(root, 'rev-parse', '--verify', ref + '^{commit}').decode().strip()
    ids['merge_base'] = git(root, 'merge-base', ids['event_base'], ids['source_head']).decode().strip()
    base_files, base_links, base_blobs = inventory(root, ids['merge_base'], with_blobs=True)
    if ids['merge_base'] == ids['source_head']:
        head_files, head_links, head_blobs = base_files, base_links, base_blobs
    else:
        head_files, head_links, head_blobs = inventory(root, ids['source_head'], with_blobs=True)
    changed = changes(root, ids['merge_base'], ids['source_head'])
    if set(changed) & (base_links | head_links):
        raise ValueError('changed symbolic link requires explicit coverage review')
    manifests = {side: [p for p in files if pathlib.PurePosixPath(p).name == 'Cargo.toml' and not p.startswith('third_party/')]
                 for side, files in [('base', base_files), ('head', head_files)]}
    reasons = {u: [] for u, _ in UNITS}
    fallbacks = []
    def add(unit, reason):
        reasons[unit].append(reason)
    def all_units(reason):
        fallbacks.append(reason)
        for unit in reasons:
            add(unit, reason)
    # Literal includes are resolved relative to the source file. Dynamic generation
    # cannot be proven from text, so any build.rs conservatively links data inputs.
    embedded = set()
    build_scripts = False
    dynamic_includes = False
    action_consumers = any(p.startswith('.github/workflows/') or pathlib.PurePosixPath(p).name in ('action.yml', 'action.yaml')
                           for p in base_files + head_files if not p.startswith(tuple(exclusions)))
    trees = [(ids['merge_base'], base_files, base_blobs)]
    if ids['source_head'] != ids['merge_base']:
        trees.append((ids['source_head'], head_files, head_blobs))
    matched_sources = []
    for oid, files, blobs in trees:
        build_scripts |= any(pathlib.PurePosixPath(p).name == 'build.rs' and not p.startswith('third_party/') for p in files)
        matches = subprocess.run(['git', '-C', str(root), 'grep', '-I', '-l', '-z', '-E',
                                  'include_(str|bytes)!', oid, '--', '*.rs'], capture_output=True)
        if matches.returncode not in (0, 1):
            raise ValueError('embedded input inventory unreadable')
        for entry in paths(matches.stdout):
            source = entry.split(':', 1)[1]
            if source.startswith('third_party/'):
                continue
            blob_oid = blobs.get(source)
            if blob_oid is None:
                raise ValueError('embedded input blob missing from tree inventory')
            matched_sources.append((source, blob_oid))
    blob_contents = read_blobs(root, [blob_oid for _, blob_oid in matched_sources])
    for source, blob_oid in matched_sources:
        content = blob_contents[blob_oid].decode('utf-8', 'strict')
        literal_matches = list(re.finditer(r'include_(?:str|bytes)!\s*\(\s*"([^"\n]+)"', content))
        dynamic_includes |= len(literal_matches) < len(re.findall(r'include_(?:str|bytes)!', content))
        for match in literal_matches:
            embedded.add(posixpath.normpath(str(pathlib.PurePosixPath(source).parent / match[1])))
    all_files = set(base_files) | set(head_files)
    hybrid_crates = {
        pathlib.PurePosixPath(p).parts[1]
        for p in all_files
        if p.startswith('crates/') and len(pathlib.PurePosixPath(p).parts) >= 3
        and pathlib.PurePosixPath(p).name in ('package.json', 'wrangler.toml')
    }
    cross_lang_cache = {}
    for path in changed:
        _classify_path(
            root, path, all_files, hybrid_crates, trees, exclusions,
            embedded, dynamic_includes, build_scripts, action_consumers,
            add, all_units, cross_lang_cache=cross_lang_cache,
        )
    if args.full:
        all_units('full maintenance scan')


    enabled = args.mode != 'off'
    if args.event != 'pull_request':
        default_oid = git(root, 'rev-parse', '--verify', args.default_branch + '^{commit}').decode().strip()
        if enabled and (ids['source_head'] != default_oid or ids['checkout'] != default_oid):
            raise ValueError('maintenance requires trusted default branch checkout')
    elif args.mode == 'baseline':
        enabled = False
    candidates = [u for u, _ in UNITS if reasons[u]]
    selected, not_selected = [], {}
    for unit, _ in UNITS:
        mode = batches.get(unit + "/" + args.profile)
        if not enabled:
            not_selected[unit] = "global_or_event_disabled"
        elif unit not in candidates:
            not_selected[unit] = "not_affected"
        elif mode is None:
            not_selected[unit] = "batch_disabled"
        elif args.event == "pull_request" and (args.profile != "default" or mode != "observe"):
            not_selected[unit] = "pr_baseline_only"
        elif (scope == 'rust' and unit != 'rust-repo') or (scope == 'non-rust' and unit == 'rust-repo'):
            not_selected[unit] = 'maintenance_scope'
        else:
            selected.append(unit)
    matrix = []
    for index, (unit, language) in enumerate(UNITS):
        if unit in selected:
            matrix.append(dict(unit=unit, language=language, category=f'oasis7/{unit}/{args.profile}',
                               slot=(index + args.pr_number) % args.max_slots, build_mode='none',
                               queries='' if args.profile == 'default' else 'security-extended',
                               timeout_minutes=120 if language == 'rust' and args.profile == 'default' and args.event != 'pull_request'
                               else (45 if language == 'rust' else 12)))
    return dict(schema='oasis7-codeql-plan/v1', status='disabled' if not enabled or (candidates and not selected) else ('selected' if selected else 'not_applicable'),
                profile=args.profile, maintenance_scope=scope, identity=ids, policy=dict(path=str(args.policy), sha256=hashlib.sha256(raw).hexdigest()),
                completeness=dict(complete=True, diff_paths=changed, manifest_inventory=manifests),
                candidate_units=candidates, batch_modes=batches, not_selected_reasons=not_selected,
                selected_units=selected, has_units=bool(selected), reasons={u: sorted(set(v)) for u, v in reasons.items()},
                fallback_reasons=sorted(set(fallbacks)), expected_coverage=policy['coverage_note'], matrix=dict(include=matrix))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ('repo-root', 'base', 'head', 'policy', 'output'):
        parser.add_argument('--' + arg, required=True)
    parser.add_argument('--checkout')
    parser.add_argument('--batch-modes', default='{}')
    parser.add_argument('--profile', choices=['default', 'extended'], default='default')
    parser.add_argument('--mode', choices=['off', 'baseline', 'observe'], default='off')
    parser.add_argument('--event', choices=['pull_request', 'schedule', 'workflow_dispatch'], default='pull_request')
    parser.add_argument('--maintenance-scope', choices=['all', 'non-rust', 'rust'], default='all')
    parser.add_argument('--default-branch', default='main')
    parser.add_argument('--full', action='store_true')
    parser.add_argument('--pr-number', type=int, default=0)
    parser.add_argument('--max-slots', type=int, choices=[1, 2], default=2)
    args = parser.parse_args()
    try:
        result = plan(args)
        pathlib.Path(args.output).write_text(json.dumps(result, indent=2) + '\n')
    except (ValueError, OSError, UnicodeError, json.JSONDecodeError) as exc:
        print('CodeQL planner error: ' + str(exc), file=sys.stderr)
        return 1
    return 0


if __name__ == '__main__':
    sys.exit(main())
