#!/usr/bin/env python3
"""Extended workflow cache, container layout, and image writer contract regressions split from ci-workflow.test.py (#10247)."""
import copy
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import stat
import subprocess
import sys
import tempfile
import textwrap
import unittest

_BASE_PATH = Path(__file__).with_name("ci-workflow.test.py").resolve()
_base = sys.modules.get("ci_workflow_active_base") or next(
    (m for m in list(sys.modules.values())
     if getattr(m, "__file__", None) and Path(m.__file__).resolve() == _BASE_PATH),
    None,
)
if _base is None:
    _BASE_SPEC = importlib.util.spec_from_file_location("ci_workflow_test_base", _BASE_PATH)
    _base = importlib.util.module_from_spec(_BASE_SPEC)
    sys.modules["ci_workflow_test_base"] = _base
    _BASE_SPEC.loader.exec_module(_base)

for _k, _v in list(_base.__dict__.items()):
    if not _k.startswith("__"):
        globals().setdefault(_k, _v)


def load_tests(loader, tests, pattern):
    suite = unittest.TestSuite()
    for _cls in list(globals().values()):
        if isinstance(_cls, type) and issubclass(_cls, unittest.TestCase) and _cls is not unittest.TestCase and _cls.__module__ == __name__:
            suite.addTests(loader.loadTestsFromTestCase(_cls))
    return suite


def workspace_support_image_matrix(job):
    pair = "matrix.execution == 'signer-context-image'" in job
    protocol = "matrix.execution == 'signer-protocol-image'" in job
    split_seed = "matrix.execution == 'image-action-seed'" in job
    assert not protocol or pair
    container_job = job
    if pair:
        image_condition = ("(matrix.execution == 'signer-context-image' || matrix.execution == 'signer-protocol-image')"
                           if protocol else "matrix.execution == 'signer-context-image'")
        pair_match = re.search(re.escape(image_condition + " && '") + r"ghcr\.io/nil-studio/oasis7/ci-rust-build@sha256:[0-9a-f]{64}' \|\| ", job)
        assert pair_match
        container_job = job.replace(pair_match[0], '', 1)
    image_cond_re = (r"\(matrix\.execution == 'image' \|\| matrix\.execution == 'image-action-seed' \|\| matrix\.execution == 'image-rest'\)"
                     if split_seed else r"matrix\.execution == 'image'")
    container = re.search(
        r"^    container:\n      image: \$\{\{ (?:matrix\.execution == 'signer-image' && "
        r"'ghcr\.io/nil-studio/oasis7/ci-rust-build@sha256:([0-9a-f]{64})' \|\| )?" + image_cond_re + r" && "
        r"'ghcr\.io/nil-studio/oasis7/(ci-rust-(?:build|package-runtime))@sha256:([0-9a-f]{64})' \|\| '' \}\}$",
        container_job, re.M)
    if not container:
        return None
    expected_matrix = "        execution: ${{ fromJSON(needs.select.outputs.workspace_support_host != 'false' && '[\"host\",\"image\"]' || '[\"image\"]') }}\n"
    if split_seed:
        expected_matrix = expected_matrix.replace('fromJSON(', "fromJSON(needs.select.outputs.workspace_support_split_action_seed == 'true' && (needs.select.outputs.workspace_support_host != 'false' && '[\"host\",\"image-action-seed\",\"image-rest\"]' || '[\"image-action-seed\",\"image-rest\"]') || ")
    if container[1]:
        expected_matrix = expected_matrix.replace('fromJSON(', "fromJSON(needs.select.outputs.workspace_support_signer_only == 'true' && '[\"signer-image\"]' || ")
    if pair:
        assert container[1]
        expected_matrix = expected_matrix.replace('fromJSON(', "fromJSON(needs.select.outputs.workspace_support_signer_context == 'true' && '[\"signer-context-image\"]' || ")
    if protocol:
        expected_matrix = expected_matrix.replace('fromJSON(', "fromJSON(needs.select.outputs.workspace_support_signer_protocol == 'true' && '[\"signer-protocol-image\"]' || ")
    assert expected_matrix in job and '      fail-fast: false\n' in job
    assert '--support-execution "$SUPPORT_EXECUTION"' in job and '          SUPPORT_EXECUTION: ${{ matrix.execution }}\n' in job
    steps = re.findall(r'^      - .*?(?=^      - |\Z)', job, re.M | re.S)
    apt = [step for step in steps if 'scripts/ci-apt-install.py' in step]
    assert len(apt) == 1 and "        if: matrix.execution == 'host'\n" in apt[0]
    caches = [step for step in steps if 'Swatinem/rust-cache@' in step]
    _abi_map = {
        'ci-rust-build': '55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-package-runtime': 'e1e6bcfd2b463851b8ced9ac7862a0db2837216abc52221584c78c1c28637caa',
    }
    keys = {'host': 'ci-shared-native-trusted-v4',
            'image': (f'{container[2]}-{container[3]}', f'{container[2]}-{_abi_map[container[2]]}')}
    if container[1]:
        keys['signer-image'] = (
            'ci-rust-build-' + container[1],
            'ci-rust-build-components-' + container[1],
            'ci-rust-build-' + _abi_map['ci-rust-build'],
            'ci-rust-build-components-' + _abi_map['ci-rust-build'],
        )
    assert len(caches) == len(keys)
    matched_image_key = None
    for mode, key in keys.items():
        expected_if = ("        if: matrix.execution == 'image' || matrix.execution == 'image-action-seed' || matrix.execution == 'image-rest'\n"
                       if (mode == 'image' and split_seed) else f"        if: matrix.execution == '{mode}'\n")
        matching = [step for step in caches if expected_if in step]
        assert len(matching) == 1
        allowed = key if isinstance(key, tuple) else (key,)
        hit = next((k for k in allowed if f'          shared-key: {k}\n' in matching[0]), None)
        assert hit is not None
        if mode == 'image':
            matched_image_key = hit
        assert '          save-if: false\n' in matching[0] and '          add-rust-environment-hash-key: true\n' in matching[0]
    return matched_image_key

def portable_cache_container_layout(job, kind):
    """Validate the finite container ABI before reusing the original save guards."""
    repo = {'browser': 'ci-runtime', 'worker': 'ci-rust-build'}[kind]
    image_match = re.search(r'^      image: (ghcr\.io/nil-studio/oasis7/' + re.escape(repo) + r'@sha256:[0-9a-f]{64})$', job.split('    steps:', 1)[0], re.M)
    assert image_match, f'portable cache {kind} requires pinned {repo} digest'
    container = ('    container:\n      image: ' + image_match.group(1) +
                 '\n      credentials:\n        username: ${{ github.actor }}\n        password: ${{ github.token }}\n'
                 '      options: --user 1001:1001 --init' +
                 (' --tmpfs /opt/oasis7-mold:uid=1001,gid=1001,mode=0755,exec' if kind == 'worker' else '') +
                 '\n      volumes:\n        - ${{ github.workspace }}:/home/runner/work/oasis7/oasis7\n'
                 '        - /home/runner/work/_temp:/home/runner/work/_temp\n' +
                 ('        - /home/runner/work/_temp:/home/runner/.cache/oasis7/worker-build\n' if kind == 'worker' else '') +
                 '    defaults:\n      run:\n        shell: bash\n        working-directory: /home/runner/work/oasis7/oasis7\n' +
                 ('    env:\n      HOME: /home/runner/work/_temp/portable-worker-home\n'
                  '      CARGO_HOME: /home/runner/work/_temp/portable-worker-home/.cargo\n' if kind == 'worker' else ''))
    assert job.count(container) == 1, 'portable cache requires exact finite mounts/image/UID/cwd'
    header = job.split('    steps:', 1)[0].replace(container, '')
    assert not re.search(r'^    (container|defaults|env):', header, re.M)
    assert all(value not in job for value in ('BASH_ENV', 'id: portable-cache-image', 'scripts/ci-portable-cache-container.py',
                                              'actions/setup-python@', 'rustup toolchain install', 'GITHUB_WORKSPACE='))
    guard = ('      - name: Verify canonical portable cache container\n'
             '        run: python3 scripts/ci-portable-cache-job.py ' + kind + '\n')
    assert job.count(guard) == 1
    checkouts = re.findall(r'^      - uses: actions/checkout@[^\n]+\n', job, re.M)
    assert len(checkouts) == 1 and job.index(checkouts[0]) < job.index(guard)
    first_tool = 'run: python3 scripts/ci-' + ('worker-build' if kind == 'worker' else 'browser-deps') + '.py '
    assert job.index(guard) < job.index(first_tool), 'portable preflight must precede tool I/O'
    if kind == 'worker':
        assert job.index(guard) < job.index('      - name: Configure original pinned mold without writing its auxiliary cache\n')
    job = job.replace(container, '').replace(guard, '')
    if kind == 'worker':
        mold = ('      - name: Configure original pinned mold without writing its auxiliary cache\n'
                '        run: python3 .github/actions/setup-linux-mold/setup.py --install-dir /opt/oasis7-mold/3.0.0-v1\n')
        assert job.count(mold) == 1 and 'uses: ./.github/actions/setup-linux-mold' not in job
        assert job.index(mold) < job.index(first_tool), 'pinned mold must precede Worker preparation'
        commands, flag, count = ('metadata', 'check', 'ensure', 'admit-save'), '--root /home/runner/.cache/oasis7/worker-build/0.7.5', 4
        components = [('worker-build', 'worker-tool-admission', '${{ steps.worker-meta.outputs.root }}',
                       'worker-build-cli-v1-${{ runner.os }}-${{ runner.arch }}-${{ env.RUST_TOOLCHAIN }}-0.7.5-${{ steps.worker-meta.outputs.definition_sha }}')]
    else:
        commands, flag, count = ('metadata', 'fetch', 'admit-save'), '--cache-base /home/runner/work/_temp/oasis7-browser-archives', 7
        components = [(component, 'browser-admission-' + slug, '${{ steps.browser-meta.outputs.' + prefix + '_root }}',
                       '${{ steps.browser-meta.outputs.' + prefix + '_key }}')
                      for component, prefix, slug in [('fonts-noto-cjk', 'fonts_noto_cjk', 'noto'),
                                                     ('fonts-freefont-ttf', 'fonts_freefont_ttf', 'freefont'), ('chrome', 'chrome', 'chrome')]]
    assert job.count(flag) == count
    helper = 'worker-build' if kind == 'worker' else 'browser-deps'
    command_pattern = r'scripts/ci-' + helper + r'\.py (?:' + '|'.join(commands) + r')[^\n]* ' + re.escape(flag) + r'$'
    assert len(re.findall(command_pattern, job, re.M)) == count
    for command in commands:
        if command != 'admit-save':
            pattern = r'(scripts/ci-' + helper + r'\.py ' + command + r'[^\n]*) ' + re.escape(flag) + r'$'
            job = re.sub(pattern, r'\1', job, flags=re.M)
    steps = re.findall(r'^      - .*?(?=^      - |\Z)', job, re.M | re.S)
    finite = [step for step in steps if 'uses: ./.github/actions/portable-cache-transport' in step]
    expected = [(operation, *component) for component in components for operation in ('restore', 'save')]
    assert len(finite) == len(expected), 'portable cache requires one exact restore/save pair per component'
    for step, (operation, component, admission, root, key) in zip(finite, expected):
        prefix, suffix = step.split('        uses:', 1)
        assert '        env:' not in prefix and '        run:' not in prefix
        original = (' ./.github/actions/portable-cache-transport\n        with:\n'
                    f'          operation: {operation}\n          contract: {"worker-build" if kind == "worker" else "browser-archive"}\n'
                    f'          component: {component}\n          key: {key}\n')
        if operation == 'save':
            original += ('          admitted: ${{ steps.' + admission + '.outputs.save }}\n'
                         '          upload-bound: ${{ steps.' + admission + '.outputs.upload_bound_bytes }}\n')
        assert suffix.rstrip('\n') == original.rstrip('\n'), 'portable cache finite input contract differs'
        replacement = (f' actions/cache/{operation}@55cc8345863c7cc4c66a329aec7e433d2d1c52a9 # v6.1.0\n'
                       f'        with:\n          path: {root}\n          key: {key}\n')
        job = job.replace(step, prefix + '        uses:' + replacement, 1)
    return job

def component_image_cache_writer(job, families, readers=JOBS, planner=None):
    """Bind each complete writer row to the actual reader cache environment."""
    header, steps = job.split('    steps:', 1)
    for required in ('cache-mode: write', 'contents: read', 'actions: read', 'packages: read',
                     "github.ref == 'refs/heads/main' && github.workflow_sha == github.sha",
                     "github.event_name == 'schedule'", "github.event_name == 'workflow_dispatch'",
                     "inputs.run_mode == 'full'", "inputs.run_mode == 'image-native'",
                     'fail-fast: false', 'max-parallel: 1', 'runs-on: ubuntu-24.04',
                     'image: ${{ matrix.image }}', 'options: ${{ matrix.options }}'):
        assert required in header, 'component image writer needs its complete trusted main layout'
    timeout_match = re.search(r'^    timeout-minutes:\s*(\d+)\s*$', header, re.M)
    assert timeout_match and 0 < int(timeout_match.group(1)) <= 35, 'component image writer needs bounded timeout-minutes <= 35'
    if planner is None:
        json_blocks = re.findall(r"fromJSON\('(\[.*?\])'\)", header, re.DOTALL)
        if json_blocks:
            assert len(json_blocks) in (2, 3) and "inputs.run_mode == 'image-support' &&" in header
            support_records = json.loads(' '.join(json_blocks[0].split()))
            records = json.loads(' '.join(json_blocks[-1].split()))
            assert support_records == [row for row in records if row.get('profile') == 'support']
            if len(json_blocks) == 3:
                assert "inputs.run_mode == 'image-viewer' &&" in header
                viewer_records = json.loads(' '.join(json_blocks[1].split()))
                assert viewer_records == [row for row in records if row.get('profile') == 'viewer']
            rows = {row['profile']: {key: value for key, value in row.items() if key != 'profile'}
                    for row in records}
        else:
            records = re.findall(r'^          - profile: ([a-z]+)\n((?:^            .+\n)+)', header, re.M)
            rows = {profile: dict((key, value.strip("'")) for key, value in re.findall(
                r'^            ([a-z-]+): (.*)$', body, re.M)) for profile, body in records}
    else:
        assert 'needs: plan-image-component-cache' in header
        assert 'include: ${{ fromJSON(needs.plan-image-component-cache.outputs.rows) }}' in header
        assert 'cache-mode: none' in planner and 'permissions: {}' in planner
        records = json.loads(planner.split("<<'JSON'\n", 1)[1].split('          JSON\n', 1)[0])
        rows = {row['profile']: {key: value for key, value in row.items() if key != 'profile'}
                for row in records}
    expected = {'native': (('consensus', 'distfs'), 'rust-image-components'), 'net': (('net',), 'rust-image-net')}
    if 'node' in rows:
        expected['node'] = (('node',), 'rust-image-components')
    for prof, readers_names, fam in (
        ('tooling', ('cargo-tooling-contracts',), 'rust-image-tooling'),
        ('launcher', ('launcher-web',), 'rust-image-launcher'),
        ('support', ('workspace-support-other',), 'rust-image-support'),
        ('viewer', ('viewer-js-required', 'viewer-performance-report'), 'rust-image-viewer'),
    ):
        if prof in rows or fam in families:
            expected[prof] = (readers_names, fam)
    assert len(records) == len(rows) == len(expected) and set(rows) == set(expected)
    for profile, (names, family) in expected.items():
        row = rows[profile]
        assert set(row) == {'family', 'image', 'namespace', 'options', 'mold-dir'}
        assert row['family'] == family
        assert families.get(family) == (row['namespace'], '.github/workflows/rust-cache.yml',
                                        'rust-image-component-cache')
        for name in names:
            if name not in readers:
                continue
            reader = readers[name]
            expected_image_re = (
                r'ghcr.io/nil-studio/oasis7/ci-rust-viewer@sha256:[0-9a-f]{64}' if profile == 'viewer'
                else r'ghcr.io/nil-studio/oasis7/ci-rust-package-runtime@sha256:[0-9a-f]{64}' if profile == 'support'
                else r'ghcr.io/nil-studio/oasis7/ci-rust-(?:wasm-)?build@sha256:[0-9a-f]{64}'
            )
            assert re.fullmatch(expected_image_re, row['image'])
            _profile_abi_ns = {
                'viewer': ('ci-rust-viewer-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64',),
                'support': ('ci-rust-package-runtime-e1e6bcfd2b463851b8ced9ac7862a0db2837216abc52221584c78c1c28637caa',),
                'net': ('ci-rust-wasm-build-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163',),
                'native': (
                    'ci-rust-build-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
                    'ci-rust-build-components-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
                ),
                'node': (
                    'ci-rust-build-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
                    'ci-rust-build-components-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
                ),
            }.get(profile, ())
            base_ns = row['image'].rsplit('/', 1)[1].replace('@sha256:', '-')
            allowed_row_ns = (
                (base_ns, base_ns.replace('ci-rust-build-', 'ci-rust-build-components-', 1), *_profile_abi_ns)
                if family == 'rust-image-components'
                else (base_ns, *_profile_abi_ns)
            )
            assert row['namespace'] in allowed_row_ns
            allowed_reader_ns = {row['namespace'], *_profile_abi_ns}
            if name in ('viewer-js-required', 'viewer-performance-report'):
                assert ("needs.select.outputs.viewer_image_compatible == 'true' && '"
                        + row['image'] + "' || ''") in reader
                assert row['options'] == '--user 1001:1001 --init'
                assert '      options: --user 1001:1001 --init\n' in reader
                assert row['mold-dir'] == 'oasis7-viewer-mold'
                assert ("needs.select.outputs.viewer_image_compatible == 'true' && "
                        "format('{0}/" + row['mold-dir'] + "', runner.temp) || ''") in reader
                caches = rust_cache_steps(reader)
                assert len(caches) == 1
                assert any(
                    ("env.VIEWER_IMAGE_COMPATIBLE == 'true' && '"
                     + ns + "' || 'release-packages-web-wasm-trusted-v3'") in caches[0]
                    for ns in allowed_reader_ns
                )
                assert 'save-if: false\n' in caches[0]
                assert 'add-rust-environment-hash-key: true' in caches[0]
                assert 'env-vars: CARGO CC CFLAGS CXX CMAKE RUST\n' in caches[0]
                assert not re.search(
                    r'^          (?:key|prefix-key|workspaces|cache-directories|cache-targets):',
                    caches[0],
                    re.M,
                )
                continue
            if name == 'workspace-support-other':
                assert workspace_support_image_matrix(reader) in allowed_reader_ns
                assert row['options'] == row['mold-dir'] == ''
                if "matrix.execution == 'signer-image'" in reader:
                    node = rows.get('node') or rows['native']
                    signer_opts = node['options'] if 'node' in rows else '--user 1001:1001'
                    signer_mold = node['mold-dir'] if 'node' in rows else 'oasis7-node-mold'
                    assert "matrix.execution == 'signer-image' && '" + node['image'] + "'" in reader
                    options_prefix = ''
                    mold_prefix = ''
                    if "matrix.execution == 'signer-context-image'" in reader:
                        options_prefix = "matrix.execution == 'signer-context-image' && '" + signer_opts + "' || "
                        mold_prefix = ("matrix.execution == 'signer-context-image' && "
                                       "format('{0}/oasis7-signer-context-mold', runner.temp) || ")
                    if "matrix.execution == 'signer-protocol-image'" in reader:
                        options_prefix = ("(matrix.execution == 'signer-context-image' || "
                                          "matrix.execution == 'signer-protocol-image') && '" + signer_opts + "' || ")
                        mold_prefix = ("matrix.execution == 'signer-protocol-image' && "
                                       "format('{0}/oasis7-signer-protocol-mold', runner.temp) || " + mold_prefix)
                    assert ("      options: ${{ " + options_prefix + "matrix.execution == 'signer-image' && '" +
                            signer_opts + "' || '' }}\n") in reader
                    assert ("          install-dir: ${{ " + mold_prefix +
                            "matrix.execution == 'signer-image' && format('{0}/" + signer_mold +
                            "', runner.temp) || '' }}\n") in reader
                    signer = [step for step in rust_cache_steps(reader)
                              if "        if: matrix.execution == 'signer-image'\n" in step]
                    allowed_signer_ns = {
                        node['namespace'],
                        'ci-rust-build-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
                        'ci-rust-build-components-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
                    }
                    assert len(signer) == 1 and any('shared-key: ' + ns + '\n' in signer[0] for ns in allowed_signer_ns)
                    assert 'env-vars: CARGO CC CFLAGS CXX CMAKE RUST OASIS7_WASM' in signer[0]
                    assert not re.search(r'^          (?:key|prefix-key|workspaces|cache-directories|cache-targets):', signer[0], re.M)
                else:
                    assert not re.search(r'^      options:', reader, re.M)
                    assert 'uses: ./.github/actions/setup-linux-mold\n      - ' in reader
                continue
            assert 'image: ' + row['image'] + '\n' in reader
            caches = rust_cache_steps(reader)
            assert len(caches) == 1 and any('shared-key: ' + ns + '\n' in caches[0] for ns in allowed_reader_ns)
            assert 'save-if: false\n' in caches[0]
            assert 'add-rust-environment-hash-key: true' in caches[0]
            assert 'env-vars: CARGO CC CFLAGS CXX CMAKE RUST OASIS7_WASM' in caches[0]
            assert not re.search(r'^          (?:key|prefix-key|workspaces|cache-directories|cache-targets):', caches[0], re.M)
            options = re.search(r'^      options: (.+)$', reader, re.M)
            assert row['options'] == (options[1] if options else '')
            mold = re.search(r'^          install-dir: \$\{\{ runner.temp \}\}/([^\n]+)$', reader, re.M)
            assert row['mold-dir'] == (mold[1] if mold else '')
    assert "install-dir: ${{ matrix.mold-dir != '' && format('{0}/{1}', runner.temp, matrix.mold-dir) || '' }}" in steps
    for required in ('ref: ${{ github.sha }}', 'persist-credentials: false',
                     'test "$GITHUB_REF" = refs/heads/main', 'test "$GITHUB_WORKFLOW_SHA" = "$GITHUB_SHA"',
                     'test "$(git rev-parse HEAD)" = "$GITHUB_SHA"',
                     'python3 scripts/ci-rust-cache-toolchains.py "$RUST_TOOLCHAIN" "$OASIS7_WASM_TOOLCHAIN"',
                     "if: steps.image-cache.outputs.cache-hit != 'true'",
                     'IMAGE_CACHE_PROFILE: ${{ matrix.profile }}',
                     'python3 scripts/ci-image-cache.py --profile "$IMAGE_CACHE_PROFILE"'):
        assert required in steps
    assert 'continue-on-error' not in job and 'actions: write' not in job and 'secrets.' not in job
    caches = rust_cache_steps(job)
    assert len(caches) == 1
    cache = caches[0]
    expected_env_vars = (
        "env-vars: ${{ matrix.profile == 'viewer' && 'CARGO CC CFLAGS CXX CMAKE RUST' || 'CARGO CC CFLAGS CXX CMAKE RUST OASIS7_WASM' }}"
        if 'viewer' in rows
        else 'env-vars: CARGO CC CFLAGS CXX CMAKE RUST OASIS7_WASM'
    )
    for required in ('Swatinem/rust-cache@d1527c8f67ef9af357290475d4af4b0fab8f12e0',
                     'OASIS7_DEPENDENCY_CACHE_FAMILY: ${{ matrix.family }}',
                     'OASIS7_DEPENDENCY_CACHE_BUDGET_BYTES: ${{ env.CI_CACHE_REPOSITORY_BUDGET_BYTES }}',
                     'shared-key: ${{ matrix.namespace }}', 'add-rust-environment-hash-key: true',
                     expected_env_vars,
                     'cache-on-failure: false'):
        assert required in cache
    assert not re.search(r'^          (?:key|prefix-key|workspaces|cache-directories|cache-targets|restore-keys):', cache, re.M)
    image_cache_admission_layout(job, cache,
        "job.status == 'success' && github.ref == 'refs/heads/main' && github.workflow_sha == github.sha")
    assert steps.index('Verify current main cache source') < steps.index('ci-rust-cache-admission.py install')
    assert steps.index('setup-linux-mold') < steps.index('Stabilize Rust cache toolchains') < steps.index(cache)
    assert steps.index(cache) < steps.index('Warm the exact component dependency contexts')
    return rows

def web_cache_layout(cache_workflow, release_workflow, admission_source):
    """Accept only the complete old or new sole-writer wiring during migration."""
    assignments = [node for node in ast.parse(admission_source).body
                   if isinstance(node, ast.Assign)
                   and any(isinstance(target, ast.Name) and target.id == 'FAMILIES'
                           for target in node.targets)]
    assert len(assignments) == 1, 'one literal admission family registry required'
    families = ast.literal_eval(assignments[0].value)
    namespace = 'release-packages-web-wasm-trusted-v3'
    old = (namespace, '.github/workflows/release-packages.yml', 'build-web-dist')
    new = (namespace, '.github/workflows/rust-cache.yml', 'web-wasm-cache')
    registered = families.get('release-web')
    assert registered in (old, new), 'unknown Web writer identity'
    assert [name for name, identity in families.items() if identity[0] == namespace] == ['release-web']
    migrated = registered == new
    cache_jobs, release_jobs = workflow_jobs(cache_workflow), workflow_jobs(release_workflow)
    tool_jobs = {'worker-build-cache'} if 'worker-build-cache' in cache_jobs else set()
    if tool_jobs:
        worker_tool_cache_writer(cache_jobs['worker-build-cache'])
    if 'browser-archive-cache' in cache_jobs:
        browser_archive_cache_writer(cache_jobs['browser-archive-cache'])
        tool_jobs.add('browser-archive-cache')
    image_writer = 'rust-image-native-cache'
    if image_writer in cache_jobs:
        job = cache_jobs[image_writer]
        digest = re.search(r'^      image: ghcr\.io/nil-studio/oasis7/ci-rust-build@sha256:([0-9a-f]{64})$', job, re.M)
        assert digest, 'image cache writer requires the published Rust digest'
        allowed_native_ns = (
            'ci-rust-build-' + digest[1],
            'ci-rust-build-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        )
        reg_native = families.get('rust-image-native')
        assert reg_native in {(ns, '.github/workflows/rust-cache.yml', image_writer) for ns in allowed_native_ns}
        assert 'shared-key: ' + reg_native[0] + '\n' in job
        table = job_if_truth_table(job)
        dispatch_only = {k: k[1] == 'refs/heads/main' and k[2] and k[0] == 'workflow_dispatch' and k[3] == 'image-native' for k in table}
        assert table in (dispatch_only, {k: k[1] == 'refs/heads/main' and k[2] and (k[0] == 'schedule' or (k[0] == 'workflow_dispatch' and k[3] in ('full', 'image-native'))) for k in table}, {k: k[1] == 'refs/heads/main' and k[2] and (k[0] in ('push', 'schedule') or (k[0] == 'workflow_dispatch' and k[3] in ('full', 'image-native'))) for k in table}), 'rust-image-native-cache if: must match trusted main policy'
        assert 'OASIS7_DEPENDENCY_CACHE_FAMILY: rust-image-native\n' in job
        caches = rust_cache_steps(job)
        assert len(caches) == 1
        base_save = "job.status == 'success' && github.ref == 'refs/heads/main' && github.workflow_sha == github.sha"
        image_cache_admission_layout(job, caches[0], base_save + " && inputs.run_mode == 'image-native'" if table == dispatch_only else base_save)
        tool_jobs.add(image_writer)
    else:
        assert 'rust-image-native' not in families
    component_writer = 'rust-image-component-cache'
    if component_writer in cache_jobs:
        component_image_cache_writer(cache_jobs[component_writer], families,
                                     planner=cache_jobs.get('plan-image-component-cache'))
        tool_jobs.add(component_writer)
    else:
        assert not {'rust-image-components', 'rust-image-net', 'rust-image-launcher',
                    'rust-image-tooling', 'rust-image-support', 'rust-image-viewer'}.intersection(families)
    base_jobs = {'web-wasm-cache'} if migrated else set()
    if 'shared-native-cache' in cache_jobs or 'ci-shared-native-trusted-v4' in cache_workflow:
        base_jobs.add('shared-native-cache')
    assert set(cache_jobs) == (base_jobs | tool_jobs | ({'plan-image-component-cache'} if 'plan-image-component-cache' in cache_jobs else set()) | ({'windows-qualification-cache'} if 'windows-qualification-cache' in cache_jobs else set())), 'incomplete cache producer layout'
    family = 'release-web'
    producer = cache_jobs.get('web-wasm-cache', '')
    if '    container:' in producer.split('    steps:', 1)[0]:
        header = producer.split('    steps:', 1)[0]
        images = re.findall(r'^      image: (.+)$', header, re.M)
        assert len(images) == 1 and re.fullmatch(r'ghcr\.io/nil-studio/oasis7/ci-rust-release-web@sha256:[0-9a-f]{64}', images[0]), 'unknown Web image writer'
        image = images[0]
        assert '      options: --user 1001:1001 --init\n' in header
        assert 'volumes:' not in header and '--privileged' not in header
        family = 'release-web-image'
        abi_match = re.search(r'^      RUST_RELEASE_WEB_COMPILE_ABI: sha256:([0-9a-f]{64})$', header, re.M)
        if abi_match:
            assert '      OASIS7_RELEASE_WEB_IMAGE: ' + image + '\n' in header
            assert 'RUST_RELEASE_WEB_IMAGE:' not in header
            namespace = 'ci-rust-release-web-' + abi_match.group(1)
        else:
            assert '      RUST_RELEASE_WEB_IMAGE: ' + image + '\n' in header
            namespace = 'ci-rust-release-web-' + image.split('@sha256:', 1)[1]
        registered = (namespace, '.github/workflows/rust-cache.yml', 'web-wasm-cache')
        assert families.get(family) == registered, 'Web image registry must match the exact image namespace'
        assert [name for name, identity in families.items() if identity[0] == namespace] == [family]
        if 'release_gate_web' in release_jobs and '    container:' in release_jobs['release_gate_web'].split('    steps:', 1)[0]:
            gate_web = release_jobs['release_gate_web']
            assert "'" + image + "'" in gate_web, 'release_gate_web container image must match web-wasm-cache writer digest'
            if abi_match:
                assert 'OASIS7_RELEASE_WEB_IMAGE: ' + image + '\n' in gate_web, 'release_gate_web env image must match writer digest'
                assert 'RUST_RELEASE_WEB_COMPILE_ABI: sha256:' + abi_match.group(1) + '\n' in gate_web
                assert 'RUST_RELEASE_WEB_IMAGE:' not in gate_web
            else:
                assert 'RUST_RELEASE_WEB_IMAGE: ' + image + '\n' in gate_web, 'release_gate_web env image must match writer digest'
            assert 'shared-key: ' + namespace + '\n' in gate_web, 'release_gate_web shared-key must match writer namespace'
    active = []
    for path, workflow, jobs in (('.github/workflows/rust-cache.yml', cache_workflow, cache_jobs),
                                 ('.github/workflows/release-packages.yml', release_workflow, release_jobs)):
        for name, job in jobs.items():
            for step in rust_cache_steps(job):
                keys = re.findall(r'^          shared-key: (.+)$', step, re.M)
                if not set(keys).intersection((namespace, 'release-packages-web-wasm-trusted-v3')):
                    continue
                assert len(keys) == 1, 'one Web namespace per cache step required'
                saves = re.findall(r'^          save-if: (.+)$', step, re.M)
                assert len(saves) == 1, 'one explicit Web save policy required'
                header = job.split('    steps:', 1)[0]
                if saves[0] != 'false':
                    active.append((keys[0], path, name))
                    assert 'cache-mode: read' not in header
                    assert ('cache-mode: write' in header or re.search(r'^cache-mode: write$',
                            workflow.split('\njobs:\n', 1)[0], re.M))
                    assert 'OASIS7_DEPENDENCY_CACHE_FAMILY: ' + family + '\n' in step
                else:
                    assert 'cache-mode: write' not in header
    assert active == [registered], 'Web cache must have exactly the registered sole writer'
    if migrated:
        reader = release_jobs['build-web-dist']
        if (m := re.search(r'^    uses:\s*(\./\.github/workflows/_reusable-[^\s]+\.yml)\s*$', reader, re.M)):
            reader = workflow_jobs((ROOT / m.group(1)[2:]).read_text())['build-web-dist']
        assert '    cache-mode: read\n' in reader.split('    steps:', 1)[0] and len(rust_cache_steps(reader)) == 1
        assert 'save-if: false\n' in rust_cache_steps(reader)[0] and 'dependency-cache-tools' not in reader and 'OASIS7_DEPENDENCY_CACHE_' not in reader
    return migrated

def viewer_cache_kind(job):
    """The two Viewer lanes may move as a complete known cache configuration."""
    steps = rust_cache_steps(job)
    assert len(steps) == 1
    cache = steps[0]
    assert 'uses: Swatinem/rust-cache@d1527c8f67ef9af357290475d4af4b0fab8f12e0 # v2\n' in cache
    entries = re.findall(r'^          ([\w-]+): (.+)$', cache, re.M)
    inputs = dict(entries)
    assert len(inputs) == len(entries), 'duplicate cache input'
    common = {'save-if': 'false', 'add-rust-environment-hash-key': 'true', 'cache-on-failure': 'false'}
    native = common | {'shared-key': 'ci-shared-native-trusted-v4',
                       'env-vars': 'CARGO CC CFLAGS CXX CMAKE RUST OASIS7_WASM'}
    web = common | {'shared-key': 'release-packages-web-wasm-trusted-v3',
                    'env-vars': 'CARGO CC CFLAGS CXX CMAKE RUST'}
    if digest := viewer_image_digest(job):
        allowed_keys = {
            "${{ env.VIEWER_IMAGE_COMPATIBLE == 'true' && 'ci-rust-viewer-" + h
            + "' || 'release-packages-web-wasm-trusted-v3' }}"
            for h in (digest, '8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64')
        }
        assert inputs.get('shared-key') in allowed_keys, 'Viewer image and host cache identities must stay isolated'
        inputs['shared-key'] = web['shared-key']
    assert inputs in (native, web), 'unknown or incomplete Viewer cache configuration'
    assert 'cache-mode: write' not in job
    assert ('    env:' not in job.split('    steps:', 1)[0] or digest) and '        env:' not in cache
    assert 'GH_TOKEN:' not in cache and 'OASIS7_DEPENDENCY_CACHE_' not in cache
    prepare = next(step for step in re.findall(r'^      - .*?(?=^      - |\Z)', job, re.M | re.S)
                   if 'python3 scripts/ci-rust-cache-toolchains.py' in step)
    expected = '"$RUST_TOOLCHAIN"' + (' "$OASIS7_WASM_TOOLCHAIN"' if inputs == native else '')
    assert re.search(r'^        run: python3 scripts/ci-rust-cache-toolchains.py ' +
                     re.escape(expected) + r'$', prepare, re.M)
    assert 'continue-on-error:' not in prepare
    prepare_if = re.search(r'^        if: .*?(?=^        [a-z-]+:|\Z)', prepare, re.M | re.S)
    cache_if = re.search(r'^        if: .*?(?=^        [a-z-]+:|\Z)', cache, re.M | re.S)
    if digest:
        host_only = "env.VIEWER_IMAGE_COMPATIBLE != 'true'"
        if cache_if:
            original = cache_if.group(0).removeprefix('        if: >-\n').strip()
            expected = "        if: >-\n          " + host_only + " &&\n          (" + original + ")"
        else:
            expected = '        if: ' + host_only
        assert prepare_if and prepare_if.group(0).strip() == expected.strip()
    else:
        assert (prepare_if.group(0) if prepare_if else None) == (cache_if.group(0) if cache_if else None)
    assert job.index('rustup default') < job.index(prepare) < job.index(cache)
    before_cache = job[:job.index(cache)]
    assert 'rustup target add wasm32-unknown-unknown' in before_cache
    if inputs == web:
        assert 'OASIS7_WASM' not in before_cache and 'nightly' not in before_cache
        assert re.findall(r'^          rustup toolchain install (\S+)', before_cache, re.M) == ['"$RUST_TOOLCHAIN"']
    else:
        assert 'rustup toolchain install "$OASIS7_WASM_TOOLCHAIN"' in before_cache
    return 'native' if inputs == native else 'web'

def full_regression_cache_token_steps(job):
    token = '          GH_TOKEN: ${{ github.token }}\n'
    action = '        uses: ./.github/actions/full-regression-cache\n'
    if 'GH_TOKEN:' not in job:
        return []
    header, steps = job.split('    steps:\n', 1)
    assert re.search(r'^      image: ghcr\.io/nil-studio/oasis7/ci-rust-full-regression@sha256:[0-9a-f]{64}$', header, re.M) and '        --user 1001:1001 --init\n' in header
    assert not any(option in header for option in ('--privileged', '--group-add', 'docker.sock'))
    assert re.search(r'^    permissions:\n      contents: read\n      actions: read\n      packages: read\n(?=    [a-z])', header, re.M)
    assert '    cache-mode: write\n' in header and '    timeout-minutes: 210\n' in header
    builtin_dependency = 'full-regression-builtins' in header
    needs = 'select, full-regression-provider' + (', full-regression-builtins' if builtin_dependency else '')
    assert f'    needs: [{needs}]\n' in header
    builtin_condition = "needs.full-regression-builtins.result == 'success' && " if builtin_dependency else ''
    condition = header.split('    if: >-\n', 1)[1].split('    runs-on:', 1)[0]
    assert ' '.join(condition.split()) == (
        "always() && !cancelled() && needs.select.result == 'success' && "
        "needs.full-regression-provider.result == 'success' && " + builtin_condition +
        "github.workflow_sha == github.sha && "
        "needs.select.outputs.trusted_source == 'true' && github.ref == 'refs/heads/main' && "
        "(github.event_name == 'schedule' || (github.event_name == 'workflow_dispatch' && inputs.run_mode == 'full'))"
    )
    exact_roles = [
        ('Restore the locked npm downloads', 'restore', 'npm'),
        ('Save prepared wasm-bindgen tool cache', 'save', 'wasm-bindgen'),
        ('Cache pinned Trunk release archive', 'restore', 'trunk'),
        ('Save trusted cache sentinel', 'save', 'sentinel'),
    ]
    found, dependency = [], []
    for step in re.findall(r'^      - .*?(?=^      - |\Z)', steps, re.M | re.S):
        if 'GH_TOKEN:' not in step:
            continue
        if 'id: full-dependencies' in step:
            installer = '      - name: Install Full dependency admission\n'
            assert not dependency and steps.count(installer) == 1
            img_dig = re.search(r'^      image: ghcr\.io/nil-studio/oasis7/ci-rust-full-regression@sha256:([0-9a-f]{64})$', header, re.M)[1]
            block = steps[steps.index(installer):steps.index(step) + len(step)]
            allowed_full_hexes = (img_dig, '7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163')
            key_line = next(
                (f'          shared-key: ci-rust-full-regression-{h}-native-v1\n' for h in allowed_full_hexes
                 if f'          shared-key: ci-rust-full-regression-{h}-native-v1\n' in block),
                None,
            )
            assert key_line is not None and block.count('shared-key:') == 1
            canon = block.replace(key_line, '          shared-key: ci-rust-full-regression-d673f5ff6fe58b0b5a6c838ba2d08925167457585bfe9299bf55228e6be738df-native-v1\n', 1)
            assert hashlib.sha256(canon.encode()).hexdigest() == '8df12c28a539f9c19a5a692dccb2c1c1e521b52b47fb428e0f2cffa35e3398d2'
            assert "        shard:\n          - core\n          - support\n          - wasmtime\n" in header and "      OASIS7_FULL_SHARD: ${{ matrix.shard }}\n" in header
            dependency.append(step)
            continue
        assert step.count('GH_TOKEN:') == step.count(token) == 1 and step.count(action) == 1
        assert action + '        env:\n' + token + '        with:\n' in step
        name = re.findall(r'^      - name: (.+)$', step, re.M)
        operation = re.findall(r'^          operation: (.+)$', step, re.M)
        role = re.findall(r'^          role: (.+)$', step, re.M)
        assert len(name) == len(operation) == len(role) == 1
        found.append(((name[0], operation[0], role[0]), step))
    assert [entry for entry, _ in found] == exact_roles
    assert job.count('GH_TOKEN:') == len(exact_roles) + len(dependency)
    return [step for _, step in found] + dependency


class WorkflowExtendedContracts(unittest.TestCase):
    shared_cache_workflow = _base.Workflow.shared_cache_workflow
    run_selection = _base.Workflow.run_selection

    def test_full_cache_admission_tokens_are_limited_to_original_roles(self):
        header = """    cache-mode: write
    permissions:
      contents: read
      actions: read
      packages: read
    needs: [select, full-regression-provider]
    if: >-
      always() && !cancelled() && needs.select.result == 'success' &&
      needs.full-regression-provider.result == 'success' && github.workflow_sha == github.sha &&
      needs.select.outputs.trusted_source == 'true' && github.ref == 'refs/heads/main' && (github.event_name == 'schedule' || (github.event_name == 'workflow_dispatch' && inputs.run_mode == 'full'))
    runs-on: ubuntu-24.04
    timeout-minutes: 210
    container:
      image: ghcr.io/nil-studio/oasis7/ci-rust-full-regression@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
      options: >-
        --user 1001:1001 --init
    steps:
"""
        steps = []
        for name, op, role in (
            ('Restore the locked npm downloads', 'restore', 'npm'),
            ('Save prepared wasm-bindgen tool cache', 'save', 'wasm-bindgen'),
            ('Cache pinned Trunk release archive', 'restore', 'trunk'),
            ('Save trusted cache sentinel', 'save', 'sentinel'),
        ):
            steps.append(f'      - name: {name}\n        uses: ./.github/actions/full-regression-cache\n'
                         '        env:\n          GH_TOKEN: ${{ github.token }}\n        with:\n'
                         f'          operation: {op}\n          role: {role}\n')
        accepted = header + ''.join(steps)
        self.assertEqual(full_regression_cache_token_steps(accepted), steps)
        self.assertEqual(full_regression_cache_token_steps('    steps:\n'), [])
        for changed in (
            accepted.replace('actions: read', 'actions: write'),
            accepted.replace('ci-rust-full-regression@sha256:', 'ci-rust-build@sha256:'),
            accepted.replace('@sha256:' + 'a' * 64, ':latest'),
            accepted.replace('@sha256:' + 'a' * 64, '@sha256:short'),
            accepted.replace('1001:1001', '0:0'),
            accepted.replace('--init\n', '--init\n        --privileged\n'),
            accepted.replace("github.ref == 'refs/heads/main'", "github.ref == 'refs/heads/other'"),
            accepted.replace('role: npm', 'role: unknown'),
            accepted.replace('operation: save', 'operation: restore'),
            accepted.replace('        with:', '          GH_TOKEN: other\n        with:', 1),
            accepted + steps[0].replace('Restore the locked npm downloads', 'Restore dependencies'),
            accepted + steps[0].replace('./.github/actions/full-regression-cache', 'Swatinem/rust-cache@fake'),
        ):
            with self.assertRaises(AssertionError):
                full_regression_cache_token_steps(changed)

    def test_trusted_regression_image_refuses_candidate_sources_and_foreign_docker(self):
        import runpy
        Launcher = runpy.run_path(str(ROOT / 'scripts/ci-trusted-full-regression.py'))
        source = 'a' * 40
        trusted = {
            'GITHUB_REPOSITORY': 'nil-studio/oasis7', 'GITHUB_REF': 'refs/heads/main',
            'GITHUB_WORKFLOW_REF': 'nil-studio/oasis7/.github/workflows/rust.yml@refs/heads/main',
            'GITHUB_SHA': source, 'GITHUB_WORKFLOW_SHA': source, 'GITHUB_JOB': 'full-regression',
            'GITHUB_ACTIONS': 'true', 'RUNNER_ENVIRONMENT': 'github-hosted',
            'RUNNER_OS': 'Linux', 'RUNNER_ARCH': 'X64', 'GITHUB_EVENT_NAME': 'schedule',
            'GITHUB_WORKSPACE': '/home/runner/work/oasis7/oasis7', 'RUNNER_TEMP': '/home/runner/work/_temp',
        }
        with patch('os.getuid', return_value=1001), patch('os.getgid', return_value=1001):
            Launcher['trusted_main'](trusted, source)
            for key, value in (
                    ('GITHUB_REF', 'refs/heads/candidate'), ('GITHUB_SHA', 'b' * 40),
                    ('GITHUB_WORKFLOW_SHA', 'b' * 40), ('GITHUB_JOB', 'candidate-full-regression'),
                    ('GITHUB_REPOSITORY', 'foreign/oasis7'), ('GITHUB_EVENT_NAME', 'pull_request'),
                    ('DOCKER_HOST', 'tcp://remote.example:2375')):
                with self.subTest(key=key), self.assertRaisesRegex(ValueError, 'exact hosted main|unexpected trusted full trigger'):
                    Launcher['trusted_main'](dict(trusted, **{key: value}), source)

    def test_trusted_regression_image_prepares_owned_cargo_bind_points(self):
        import runpy
        launcher = runpy.run_path(str(ROOT / 'scripts/ci-trusted-full-regression.py'))
        command = launcher['image_command']
        revision = 'a' * 40
        policy_keys = ('CARGO_INCREMENTAL', 'CARGO_PROFILE_DEV_DEBUG', 'CARGO_PROFILE_TEST_DEBUG',
                       'CARGO_TERM_COLOR', 'CARGO_NET_RETRY', 'CARGO_REGISTRIES_CRATES_IO_PROTOCOL')
        workflow_env = RAW_WORKFLOW.split('\njobs:\n', 1)[0]
        policy = {key: re.search(rf'^  {key}: (.+)$', workflow_env, re.M)[1].strip('"')
                  for key in policy_keys}
        secrets = dict(GH_TOKEN='fixture-secret', ACTIONS_RUNTIME_TOKEN='fixture-runtime-token',
                       CARGO_REGISTRIES_CRATES_IO_TOKEN='fixture-registry-token')
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            paths = {name: root / name for name in ('scratch', 'workspace', 'mold', 'cargo')}
            for path in paths.values():
                path.mkdir()
            with patch.dict(command.__globals__, {'ROOT': paths['workspace'], 'MOLD': paths['mold'],
                                                   'HOST_CARGO': paths['cargo'], 'head': lambda _: revision}), \
                    patch('shutil.which', return_value=None):
                argv = command('governance', revision, paths['scratch'], 'owned-full-regression',
                               {**policy, **secrets,
                                'OASIS7_PRODUCT_DOC_HEAD': revision, 'OASIS7_PRODUCT_DOC_BASE': 'b' * 40})
            forwarded = dict(argv[index + 1].split('=', 1)
                             for index, entry in enumerate(argv) if entry == '--env')
            self.assertEqual({key: forwarded.get(key) for key in policy}, policy)
            self.assertTrue(forwarded.keys().isdisjoint(secrets))
            self.assertEqual(forwarded['CARGO_HOME'], str(paths['scratch'] / 'cargo'))
            for relative in ('cargo', 'cargo/registry', 'cargo/git'):
                target = paths['scratch'] / relative
                self.assertEqual(target.stat().st_uid, os.getuid())
                self.assertEqual(target.stat().st_mode & 0o777, 0o700)
            for name in ('registry', 'git'):
                self.assertIn(f'type=bind,source={paths["cargo"] / name},target={paths["scratch"] / "cargo" / name}', argv)
            self.assertNotIn('--group-add', argv)
            self.assertNotIn('/var/run/docker.sock', ' '.join(argv))

    def test_component_image_writer_matches_reader_contexts_and_rejects_partial_wiring(self):
        workflow, _ = self.shared_cache_workflow()
        jobs = workflow_jobs(workflow)
        job, planner = jobs['rust-image-component-cache'], jobs.get('plan-image-component-cache')
        source = ast.parse((ROOT / 'scripts/ci-rust-cache-admission.py').read_text())
        families = ast.literal_eval(next(node.value for node in source.body
            if isinstance(node, ast.Assign) and any(isinstance(target, ast.Name)
                and target.id == 'FAMILIES' for target in node.targets)))
        expected_profiles = {'native', 'net'}
        image_families = {'rust-image-components', 'rust-image-net'}
        if 'rust-image-launcher' in families and 'launcher-web' in JOBS:
            expected_profiles.add('launcher')
            image_families.add('rust-image-launcher')
        if 'rust-image-support' in families:
            expected_profiles.add('support')
            image_families.add('rust-image-support')
        if 'rust-image-viewer' in families:
            expected_profiles.add('viewer')
            image_families.add('rust-image-viewer')
        self.assertEqual(set(component_image_cache_writer(job, families, planner=planner)), expected_profiles)
        # These global values enter the upstream Rust environment hash. The
        # matrix must not create a different identity before any Cargo runs.
        def cache_environment(text):
            header = text.split('\njobs:\n', 1)[0]
            return dict(re.findall(r'^  ((?:CARGO|RUST|OASIS7_WASM)[A-Z0-9_]*): (.+)$', header, re.M))
        self.assertEqual(cache_environment(workflow), cache_environment(RAW_WORKFLOW))
        current_env_vars_line = (
            "env-vars: ${{ matrix.profile == 'viewer' && 'CARGO CC CFLAGS CXX CMAKE RUST' || 'CARGO CC CFLAGS CXX CMAKE RUST OASIS7_WASM' }}"
            if 'rust-image-viewer' in families
            else 'env-vars: CARGO CC CFLAGS CXX CMAKE RUST OASIS7_WASM'
        )
        mutations = (
            job.replace('max-parallel: 1', 'max-parallel: 5', 1),
            job.replace('add-rust-environment-hash-key: true', 'add-rust-environment-hash-key: false', 1),
            job.replace('cache-on-failure: false', 'cache-on-failure: true', 1),
            job.replace('shared-key: ${{ matrix.namespace }}', 'shared-key: ci-shared-native-trusted-v4', 1),
            job.replace(current_env_vars_line, 'env-vars: CARGO', 1),
            job.replace('cache-on-failure: false', 'cache-on-failure: false\n          workspaces: . -> other-target', 1),
            job.replace('OASIS7_DEPENDENCY_CACHE_BUDGET_BYTES: ${{ env.CI_CACHE_REPOSITORY_BUDGET_BYTES }}',
                        'OASIS7_DEPENDENCY_CACHE_BUDGET_BYTES: 999999999999', 1),
            job.replace('python3 scripts/ci-rust-cache-admission.py install', 'true', 1),
            job.replace('ci-image-cache.py --profile "$IMAGE_CACHE_PROFILE"', 'ci-image-cache.py --profile native', 1),
            job.replace("job.status == 'success'", "job.status != 'cancelled'", 1),
            job.replace('persist-credentials: false', 'persist-credentials: true', 1),
        )
        for changed in mutations:
            with self.subTest(change=changed), self.assertRaises(AssertionError):
                component_image_cache_writer(changed, families, planner=planner)
        row_mutations = (
            ('profile: net', 'profile: native', '"profile":"net"', '"profile":"native"',
             '"profile": "net"', '"profile": "native"'),
            ('mold-dir: oasis7-net-mold', 'mold-dir: oasis7-other-mold',
             '"mold-dir":"oasis7-net-mold"', '"mold-dir":"oasis7-other-mold"',
             '"mold-dir": "oasis7-net-mold"', '"mold-dir": "oasis7-other-mold"'),
            ('options: --user 1001:1001', "options: ''",
             '"options":"--user 1001:1001"', '"options":""',
             '"options": "--user 1001:1001"', '"options": ""'),
            ('family: rust-image-net', 'family: rust-image-components',
             '"family":"rust-image-net"', '"family":"rust-image-components"',
             '"family": "rust-image-net"', '"family": "rust-image-components"'),
        )
        for old_static, new_static, old_inline, new_inline, old_planned, new_planned in row_mutations:
            with self.subTest(original=old_static), self.assertRaises(AssertionError):
                if planner is None:
                    mutated = (job.replace(old_inline, new_inline, 1)
                               if 'fromJSON(' in job else job.replace(old_static, new_static, 1))
                    component_image_cache_writer(mutated, families)
                else:
                    component_image_cache_writer(job, families,
                                                 planner=planner.replace(old_planned, new_planned, 1))
        for family in sorted(image_families):
            with self.subTest(missing=family), self.assertRaises(AssertionError):
                component_image_cache_writer(job, {key: value for key, value in families.items() if key != family}, planner=planner)
        changed_reader = dict(JOBS, net=JOBS['net'].replace('oasis7-net-mold', 'different-net-mold'))
        with self.assertRaises(AssertionError):
            component_image_cache_writer(job, families, changed_reader, planner=planner)

    def test_container_image_writer_post_guard_requires_the_complete_transition(self):
        workflow, _ = self.shared_cache_workflow()
        jobs = workflow_jobs(workflow)
        for name in ('rust-image-native-cache', 'rust-image-component-cache'):
            job = jobs[name]
            save = re.search(r'^          save-if: (.+)$', job, re.M)[1]
            save = save.removeprefix('${{ ').removesuffix(' }}')
            guard = "steps.dependency-cache-tools.outputs.guard_ready == 'true'"
            save = save.replace(" && " + guard, "")
            guarded = job.replace('ci-rust-cache-admission.py install\n', 'ci-rust-cache-admission.py install-release\n')
            guarded = guarded.replace('          PATH: ${{ steps.dependency-cache-tools.outputs.path }}\n',
                '          NODE_OPTIONS: ${{ steps.dependency-cache-tools.outputs.node_options }}\n'
                '          OASIS7_DEPENDENCY_CACHE_PYTHON: ${{ steps.dependency-cache-tools.outputs.python }}\n')
            guarded = guarded.replace('          save-if: ${{ ' + save + ' }}\n',
                '          cache-provider: github\n'
                '          save-if: ${{ ' + save.replace("job.status == 'success'",
                                                       "job.status == 'success' && " + guard, 1) + ' }}\n')
            image_cache_admission_layout(guarded, rust_cache_steps(guarded)[0], save)
            for absent in ('NODE_OPTIONS', 'OASIS7_DEPENDENCY_CACHE_PYTHON', 'cache-provider'):
                changed = re.sub(r'^          ' + absent + r': .+\n', '', guarded, flags=re.M)
                self.assertNotEqual(changed, guarded)
                with self.subTest(name=name, absent=absent), self.assertRaises(AssertionError):
                    image_cache_admission_layout(changed, rust_cache_steps(changed)[0], save)
            changed = guarded.replace(' && ' + guard, '')
            with self.subTest(name=name, absent='guard_ready'), self.assertRaises(AssertionError):
                image_cache_admission_layout(changed, rust_cache_steps(changed)[0], save)

    def test_web_cache_migration_rejects_partial_or_multiple_writers(self):
        namespace = 'release-packages-web-wasm-trusted-v3'
        old_identity = (namespace, '.github/workflows/release-packages.yml', 'build-web-dist')
        new_identity = (namespace, '.github/workflows/rust-cache.yml', 'web-wasm-cache')
        # Small wiring fixtures exercise the layout decision; the actual
        # producer's trust, environment and complete build are checked below.
        native = 'name: fixture\ncache-mode: read\njobs:\n  shared-native-cache:\n    steps: []\n'
        web_step = ('      - uses: Swatinem/rust-cache@pinned\n'
                    '        env:\n          OASIS7_DEPENDENCY_CACHE_FAMILY: release-web\n'
                    '        with:\n          shared-key: ' + namespace + '\n'
                    "          save-if: ${{ job.status == 'success' }}\n")
        old_release = ('name: fixture\ncache-mode: write\njobs:\n  build-web-dist:\n'
                       '    steps:\n' + web_step)
        new_cache = native + '  web-wasm-cache:\n    cache-mode: write\n    steps:\n' + web_step
        new_release = ('name: fixture\ncache-mode: write\njobs:\n  build-web-dist:\n'
                       '    cache-mode: read\n    steps:\n' + web_step.replace(
                           '        env:\n          OASIS7_DEPENDENCY_CACHE_FAMILY: release-web\n', '').replace(
                           "save-if: ${{ job.status == 'success' }}", 'save-if: false'))
        def source(identity):
            return 'FAMILIES = ' + repr({'release-web': identity})
        self.assertFalse(web_cache_layout(native, old_release, source(old_identity)))
        self.assertTrue(web_cache_layout(new_cache, new_release, source(new_identity)))
        image = 'ghcr.io/nil-studio/oasis7/ci-rust-release-web@sha256:' + '1' * 64
        image_namespace = 'ci-rust-release-web-' + image.split('@sha256:', 1)[1]
        image_identity = (image_namespace, new_identity[1], new_identity[2])
        image_registry = 'FAMILIES = ' + repr({'release-web': new_identity, 'release-web-image': image_identity})
        image_cache = new_cache.replace('    cache-mode: write\n', '    cache-mode: write\n    container:\n      image: ' + image + '\n      options: --user 1001:1001 --init\n    env:\n      RUST_RELEASE_WEB_IMAGE: ' + image + '\n').replace(
            'OASIS7_DEPENDENCY_CACHE_FAMILY: release-web\n', 'OASIS7_DEPENDENCY_CACHE_FAMILY: release-web-image\n').replace(
            'shared-key: ' + namespace, 'shared-key: ' + image_namespace)
        self.assertTrue(web_cache_layout(image_cache, new_release, image_registry))
        for bad_cache, bad_registry in (
                (image_cache.replace(image, image.replace('ci-rust-release-web@', 'ci-rust-viewer@')), image_registry),
                (image_cache.replace(image, 'ghcr.io/nil-studio/oasis7/ci-rust-release-web:latest'), image_registry),
                (image_cache.replace(image_namespace, namespace), image_registry),
                (image_cache, source(new_identity)),
                (image_cache + '  extra-writer:\n    steps:\n' + web_step, image_registry)):
            with self.assertRaises(AssertionError):
                web_cache_layout(bad_cache, new_release, bad_registry)
        for cache, release, registry in (
            (new_cache, old_release, source(new_identity)),
            (native, new_release, source(old_identity)),
            (new_cache, new_release, source(old_identity)),
            (native, old_release, source(new_identity)),
            (new_cache, new_release.replace('    cache-mode: read\n', ''), source(new_identity)),
            (new_cache.replace('    cache-mode: write\n', '    cache-mode: read\n'), new_release, source(new_identity)),
            (new_cache, new_release, source((namespace, '.github/workflows/unknown.yml', 'web-wasm-cache'))),
            (new_cache, new_release, 'FAMILIES = ' + repr({'release-web': new_identity, 'extra': new_identity})),
        ):
            with self.subTest(cache=cache, release=release, registry=registry):
                with self.assertRaises(AssertionError):
                    web_cache_layout(cache, release, registry)

    def test_workspace_caches_have_exclusive_trust_and_shared_admission(self):
        for scope, reader_name, writer_name in (
                ('ordinary', 'oasis7-test-build-candidate', 'oasis7-test-build-trusted'),
                ('formal-debug', 'formal-debug-build', 'formal-debug-build-trusted'),
                ('formal-endpoint', 'formal-endpoint-build', 'formal-endpoint-build-trusted')):
            all_jobs = JOBS | full_jobs()
            reader, writer = all_jobs[reader_name], all_jobs[writer_name]
            self.assertIn('cache-mode: read', reader)
            self.assertNotIn('cache-mode: write', reader)
            self.assertIn('cache-mode: write', writer)
            for text in ('refs/heads/main', "github.workflow_sha == github.sha", "github.event_name == 'push'",
                         "github.event_name == 'schedule'", "github.event_name == 'workflow_dispatch'",
                         "inputs.run_mode == 'full'"):
                self.assertIn(text, writer.split('    steps:', 1)[0])
                self.assertIn(text, reader.split('    steps:', 1)[0])
            self.assertIn('!(', reader.split('    steps:', 1)[0])
            if scope.startswith('formal-') and ('RUST_FORMAL_BUILD_IMAGE:' in writer or 'OASIS7_FORMAL_BUILD_IMAGE:' in writer):
                boundary = f'      - name: Identify {scope} workspace cache'
                self.assertEqual(reader.count(boundary), 1)
                self.assertEqual(writer.count(boundary), 1)
                legacy = reader.split(boundary)[1]
                image = writer.split(boundary)[1]
                self.assertNotIn('Install native libraries', legacy)
                self.assertEqual(legacy.strip(), image.strip())
                self.assertNotIn('RUST_FORMAL_BUILD_IMAGE:', reader)
                self.assertNotIn('OASIS7_FORMAL_BUILD_IMAGE:', reader)
                self.assertNotIn('RUST_FORMAL_COMPILE_ABI:', reader.split('    steps:', 1)[0])
                if 'FORMAL_CANDIDATE_IMAGE:' in reader:
                    self.assertTrue('RUST_FORMAL_BUILD_IMAGE=%s' in reader or 'OASIS7_FORMAL_BUILD_IMAGE=%s' in reader)
                self.assertIn('Verify the trusted Formal image and workspace', writer)
            else:
                self.assertEqual(comparable_source_steps(reader_name).strip(), comparable_source_steps(writer_name).strip())
            for job in (reader, writer):
                self.assertIn('actions: read', job)
                self.assertNotIn('actions: write', job)
                for mode in ('identity', 'preflight', 'measure', 'restore', 'stage', 'observe-save'):
                    self.assertTrue(f'ci-workspace-cache.py {mode} --scope {scope}' in job or f'workspace-cache {mode} --scope {scope}' in job)
                self.assertIn('actions/cache/restore@55cc8345863c7cc4c66a329aec7e433d2d1c52a9', job)
                self.assertIn('actions/cache/save@55cc8345863c7cc4c66a329aec7e433d2d1c52a9', job)
                self.assertIn(f"steps.{scope}-cache-stage.outputs.save == 'true'", job)
                self.assertIn(f'path: ${{{{ runner.temp }}}}/{scope}-workspace-cache/workspace-units.tar.zst', job)
                self.assertIn(f'--cache-state "$RUNNER_TEMP/{scope}-cache-state.json"', job)
                self.assertLess(job.index('Swatinem/rust-cache@'), job.index(f'ci-workspace-cache.py restore --scope {scope}' if f'ci-workspace-cache.py restore --scope {scope}' in job else f'workspace-cache restore --scope {scope}'))
                staging = job.split(f'- name: Stage bounded {scope} workspace units', 1)[1].split('- name:', 1)[0]
                self.assertIn(f"github.job == '{writer_name}'", staging)
                self.assertIn(f"steps.{scope}-workspace-cache.outputs.cache-hit != 'true'", staging)
                observation = job.split(f'- name: Confirm {scope} workspace cache', 1)[1].split('- name:', 1)[0]
                self.assertIn(f"steps.{scope}-cache-save.outcome == 'success'", observation)
                self.assertIn(f"steps.{scope}-workspace-cache.outputs.cache-hit == 'true'", observation)
                self.assertIn('CACHE_INVENTORY_TOKEN: ${{ github.token }}', observation)
            self.assertIn(f'cache_key: ${{{{ steps.{scope}-cache-identity.outputs.key }}}}', writer)
            self.assertIn(f'cache_confirmed: ${{{{ steps.{scope}-cache-observe.outputs.saved_confirmed }}}}', writer)
        matrix = JOBS['formal-process-tests']
        self.assertIn('always()', matrix)
        for name in ('formal-test-build', 'formal-test-build-trusted'):
            self.assertIn(f"needs.{name}.result == 'success'", matrix)
            self.assertIn(f"needs.{name}.result == 'skipped'", matrix)

    def test_readers_share_compatible_trusted_writer_identity(self):
        cache_workflow, writer = self.shared_cache_workflow()
        if writer is not None:
            self.assertIn('cache-mode: write', writer)
            self.assertIn('shared-key: ci-shared-native-trusted-v4', writer)
            self.assertIn('env-vars: CARGO CC CFLAGS CXX CMAKE RUST OASIS7_WASM', writer)
        environments = []
        for text in (WORKFLOW, cache_workflow):
            block = re.search(r'^env:\n(.*?)(?=^[^\s#]|\Z)', text, re.M | re.S)[1]
            environments.append(dict(re.findall(
                r'^  ((?:CARGO|RUST|OASIS7_WASM)[A-Z0-9_]*): (.+)$', block, re.M)))
        self.assertEqual(environments[0], environments[1],
                         'shared dependency contexts require the same pinned compiler and Cargo/WASM environment')
        for name, job in JOBS.items():
            if 'save-if: false' in job and 'Swatinem/rust-cache@' in job:
                if name in ('viewer-js-required', 'viewer-performance-report'):
                    viewer_cache_kind(job)
                    continue
                if name in ('oasis7-test-build-candidate', 'oasis7-required') and '    container:' in job and 'ci-ordinary-image-' in job:
                    tdig = re.search(r'^      image: ghcr\.io/nil-studio/oasis7/ci-rust-ordinary-builder@sha256:([0-9a-f]{64})$', JOBS['oasis7-test-build-trusted'], re.M)
                    self.assertIsNotNone(tdig)
                    allowed_ord_hexes = (tdig[1], '55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e')
                    self.assertTrue(
                        any(
                            f"shared-key: ${{{{ job.container.id && 'ci-ordinary-image-{h}' || 'ci-shared-native-trusted-v4' }}}}\n" in job
                            for h in allowed_ord_hexes
                        ),
                        name,
                    )
                    self.assertIn('env-vars: CARGO CC CFLAGS CXX CMAKE RUST OASIS7_WASM', job, name)
                    continue
                if name == 'full-regression' and ('scripts/ci-trusted-full-regression.py full "$SOURCE_SHA"' in job
                                                  or 'full-regression-provider' in JOBS):
                    image = re.search(r'(?m)^(?:          image=|      image: )ghcr[.]io/nil-studio/oasis7/ci-rust-full-regression@sha256:([0-9a-f]{64})$', job)
                    self.assertIsNotNone(image)
                    keys = re.findall(r'(?m)^          shared-key: ([^\n]+)$', job)
                    allowed_full_keys = (
                        [f'ci-rust-full-regression-{image[1]}-native-v1'],
                        ['ci-rust-full-regression-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163-native-v1'],
                    )
                    self.assertIn(keys, allowed_full_keys)
                    self.assertIn('save-if: false\n', job)
                    self.assertIn('env-vars: CARGO CC CFLAGS CXX CMAKE RUST OASIS7_WASM', job)
                    continue
                if name in ('windows-local-wal', 'windows-client-libraries'):
                    self.assertTrue(any(f'shared-key: {k}\n' in job for k in ('ci-rust-windows-qualification-v1', 'ci-rust-windows-local-wal-v1', 'ci-shared-native-trusted-v4')), name); continue
                component = re.fullmatch(r'formal-(debug|endpoint)-build(?:-trusted)?', name)
                allowed_namespaces = {f'ci-formal-{component[1]}-deps-trusted-v1' if component else 'ci-shared-native-trusted-v4'}
                if component and ('RUST_FORMAL_BUILD_IMAGE:' in job or 'OASIS7_FORMAL_BUILD_IMAGE:' in job or 'FORMAL_CANDIDATE_IMAGE:' in job):
                    image = re.search(r'(?m)^      image: &formal-trusted-image ghcr[.]io/nil-studio/oasis7/ci-rust-build@sha256:([a-f0-9]{64})$',
                                      JOBS['formal-debug-build-trusted'])
                    self.assertIsNotNone(image)
                    if not name.endswith('-trusted'):
                        self.assertIn('FORMAL_CANDIDATE_IMAGE: *formal-candidate-image', job)
                    allowed_namespaces = {
                        f'ci-formal-{component[1]}-deps-image-{image[1]}',
                        f'ci-formal-{component[1]}-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
                    }
                ns_override = rust_image_cache_namespace(name, job)
                expected_set = {ns_override} if ns_override else allowed_namespaces
                self.assertTrue(any(f'shared-key: {ns}\n' in job for ns in expected_set), name)
                self.assertIn('env-vars: CARGO CC CFLAGS CXX CMAKE RUST OASIS7_WASM', job, name)
        self.assertNotIn('ordinary-required-v2', WORKFLOW)

    def test_download_caches_follow_actual_worksets(self):
        all_jobs = JOBS | full_jobs()
        node_jobs={name for name,job in all_jobs.items() if 'uses: actions/setup-node@' in job}
        expected = {'viewer-js-required','viewer-performance-report','site-quality',
                    'workspace-support-other','full-regression','candidate-full-regression'}
        expected = {name for name in expected if name in all_jobs or name not in ('viewer-performance-report', 'site-quality')}
        if 'workspace-support-legacy' in all_jobs: expected.add('workspace-support-legacy')
        for job_name, extra in (('full-regression', ('role: npm', "lock-digest: ${{ hashFiles('crates/oasis7_viewer/package-lock.json') }}")),
                                ('candidate-full-regression', ())):
            if f'{job_name}-provider' in all_jobs:
                expected.remove(job_name)
                for marker in extra + ('test "$(npm config get cache)" = /home/runner/.npm', 'npm ci --prefix crates/oasis7_viewer'):
                    self.assertIn(marker, all_jobs[job_name])
        self.assertEqual(node_jobs, expected)
        if 'launcher-web' in all_jobs: self.assertNotIn('oasis7_viewer', all_jobs['launcher-web'])
        if 'site-quality' in all_jobs: self.assertIn("node-version: '26'", all_jobs['site-quality'])
        for name in node_jobs - {'site-quality','workspace-support-legacy','workspace-support-other'}:
            self.assertIn('cache: npm',all_jobs[name])
            self.assertIn('cache-dependency-path: crates/oasis7_viewer/package-lock.json',all_jobs[name])
            if name == 'full-regression' and 'scripts/ci-trusted-full-regression.py npm' in all_jobs[name]:
                self.assertIn("['npm', 'ci', '--prefix', 'crates/oasis7_viewer']",
                              (ROOT / 'scripts/ci-trusted-full-regression.py').read_text())
            else:
                self.assertIn('npm ci --prefix crates/oasis7_viewer', all_jobs[name])
        for name,job in JOBS.items():
            if 'Swatinem/rust-cache@' in job and name in {g.replace('_', '-') for g in CONFIG['groups']}:
                if name in ('viewer-js-required', 'viewer-performance-report'):
                    viewer_cache_kind(job)
                elif name == 'oasis7-required' and 'ci-ordinary-image-' in job:
                    tdig = re.search(r'^      image: ghcr\.io/nil-studio/oasis7/ci-rust-ordinary-builder@sha256:([0-9a-f]{64})$', JOBS['oasis7-test-build-trusted'], re.M)
                    self.assertTrue(tdig and any(
                        f"shared-key: ${{{{ job.container.id && 'ci-ordinary-image-{cand}' || 'ci-shared-native-trusted-v4' }}}}\n" in job
                        for cand in (tdig[1], '55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e')
                    ))
                    self.assertIn('env-vars: CARGO CC CFLAGS CXX CMAKE RUST OASIS7_WASM', job)
                else:
                    namespace = rust_image_cache_namespace(name, job) or 'ci-shared-native-trusted-v4'
                    self.assertIn('shared-key: ' + namespace + '\n', job)
                    self.assertIn('env-vars: CARGO CC CFLAGS CXX CMAKE RUST OASIS7_WASM',job)
                self.assertIn('add-rust-environment-hash-key: true',job)
                preparation = ('name: Verify the preinstalled Rust toolchains'
                               if rust_image_cache_namespace(name, job) else 'rustup default')
                self.assertLess(job.index(preparation), job.index('uses: Swatinem/rust-cache@d1527c8f67ef9af357290475d4af4b0fab8f12e0 # v2'))
        for name in (n for n in ('launcher-web', 'full-regression') if n in JOBS):
            job=JOBS[name]
            if name == 'full-regression' and 'full-regression-provider' in JOBS:
                step = job.split('      - name: Cache pinned Trunk release archive', 1)[1].split('      - ', 1)[0]
                for token in ('uses: ./.github/actions/full-regression-cache', 'operation: restore', 'role: trunk',
                              'raw-path: runner-temp:ci-tools/trunk-x86_64-unknown-linux-gnu.tar.gz'):
                    self.assertIn(token, step)
            else:
                self.assertIn('uses: actions/cache@55cc8345863c7cc4c66a329aec7e433d2d1c52a9',job)
            self.assertIn("hashFiles('scripts/install-ci-trunk.sh')",job)
            self.assertNotIn('cargo install trunk',job)
            self.assertNotIn('restore-keys:',job)
            self.assertLess(job.index('Cache pinned Trunk release archive'),job.index('bash scripts/install-ci-trunk.sh'))
            invocation='Execute selected group' if name=='launcher-web' else 'Run full test tier'
            self.assertLess(job.index('bash scripts/install-ci-trunk.sh'),job.index(invocation))


class ViewerImageCacheWriterGuardTests(unittest.TestCase):
    def test_component_image_cache_writer_accepts_optional_viewer_profile_and_rejects_mismatch(self):
        cache_jobs = workflow_jobs((ROOT / '.github/workflows/rust-cache.yml').read_text())
        admission_source = (ROOT / 'scripts/ci-rust-cache-admission.py').read_text()
        assignments = [
            node for node in ast.parse(admission_source).body
            if isinstance(node, ast.Assign)
            and any(isinstance(t, ast.Name) and t.id == 'FAMILIES' for t in node.targets)
        ]
        families = dict(ast.literal_eval(assignments[0].value))
        base_job = cache_jobs['rust-image-component-cache']
        rows = component_image_cache_writer(base_job, families)
        self.assertIn('viewer', rows)

        # Mismatched options or dropping $OASIS7_WASM_TOOLCHAIN stabilization must fail closed.
        for bad_job in (base_job.replace('--user 1001:1001 --init', ''),
                        base_job.replace('"$RUST_TOOLCHAIN" "$OASIS7_WASM_TOOLCHAIN"', '"$RUST_TOOLCHAIN"')):
            with self.assertRaises(AssertionError):
                component_image_cache_writer(bad_job, families)


for _sym in ('component_image_cache_writer', 'full_regression_cache_token_steps', 'portable_cache_container_layout', 'viewer_cache_kind', 'web_cache_layout', 'workspace_support_image_matrix', 'WorkflowExtendedContracts', 'ViewerImageCacheWriterGuardTests'):
    setattr(_base, _sym, globals()[_sym])


if __name__ == "__main__":
    unittest.main()
