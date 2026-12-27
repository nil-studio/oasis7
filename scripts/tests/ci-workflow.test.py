#!/usr/bin/env python3
"""Regress the final DAG and execution boundaries, without Actions credentials."""
import ast
import hashlib
import json
import itertools
import os
import subprocess
import sys
import tempfile
import textwrap
from pathlib import Path
import re
import shlex
import shutil
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
RAW_WORKFLOW = (ROOT / '.github/workflows/rust.yml').read_text()
CONFIG = json.loads((ROOT / 'scripts/ci-required-scope.json').read_text())

def workflow_jobs(workflow):
    jobs = dict(re.findall(r'^  ([a-z][a-z0-9_-]*):\n(.*?)(?=^  [a-z][a-z0-9_-]*:|\Z)',
                          workflow.split('\njobs:\n', 1)[1], re.M | re.S))
    anchors = {}
    for job in jobs.values():
        match = re.search(r'^    steps: &([a-z0-9-]+)\n(.*)', job, re.M | re.S)
        if match:
            assert match[1] not in anchors, 'duplicate step sequence anchor'
            anchors[match[1]] = match[2]
    jobs = {name: re.sub(r'^    steps: &[a-z0-9-]+\n', '    steps:\n',
                        re.sub(r'^    steps: \*([a-z0-9-]+)\n',
                               lambda match: '    steps:\n' + anchors[match[1]], job, flags=re.M), flags=re.M)
            for name, job in jobs.items()}
    # Resolve individual step aliases as well as complete step sequences. Keep
    # the old observation alias opaque: contracts inspect that step separately.
    definitions = re.findall(
        r'^      - &([a-z0-9-]+)\n(.*?)(?=^      - |^\S|^  [a-z]|\Z)',
        workflow, re.M | re.S)
    step_anchors = dict(definitions)
    assert len(step_anchors) == len(definitions), 'duplicate step anchor'
    assert not set(step_anchors).intersection(anchors), 'ambiguous step anchor'
    known_steps = set(step_anchors)
    step_anchors.pop('engineering-job-observation', None)
    for name, body in step_anchors.items():
        assert body.startswith('        '), f'invalid step anchor {name}'
        step_anchors[name] = '      - ' + body.removeprefix('        ')
    for name, job in jobs.items():
        for alias in re.findall(r'^      - \*([a-z0-9-]+)\n', job, re.M):
            assert alias in known_steps, f'undefined step alias {alias}'
        job = re.sub(r'^      - &([a-z0-9-]+)\n(.*?)(?=^      - |\Z)',
                     lambda match: step_anchors.get(match[1], match[0]), job, flags=re.M | re.S)
        jobs[name] = re.sub(r'^      - \*([a-z0-9-]+)\n',
                           lambda match: step_anchors.get(match[1], match[0]), job, flags=re.M)
    for name, job in list(jobs.items()):
        m = re.search(r'^    uses:\s*\./(\.github/workflows/_reusable-rust-[^\s]+\.yml)\s*$', job, re.M)
        if m and (ROOT / m.group(1)).is_file():
            callee = workflow_jobs(workflow_contract_view((ROOT / m.group(1)).read_text()))
            inner = callee[name] if name in callee else next(iter(callee.values()))
            for k, v in re.findall(r'^      ([a-z0-9_]+):\s*\$\{\{\s*(.*?)\s*\}\}\s*$', job, re.M):
                inner = inner.replace('inputs.' + k, v)
            inner = re.sub(r'^    if:\s*inputs\.role == .*\n', '', inner, flags=re.M)
            jobs[name] = re.sub(r'^    uses:\s*\S+.*', '', job, flags=re.M | re.S).rstrip() + '\n' + inner
    return jobs

def workflow_contract_view(workflow):
    """Use each job's actual steps for both positive contracts and mutations."""
    header = workflow.split('\njobs:\n', 1)[0]
    return header + '\njobs:\n' + ''.join(
        '  ' + name + ':\n' + body.rstrip('\n') + '\n\n'
        for name, body in workflow_jobs(workflow).items())


WORKFLOW = workflow_contract_view(RAW_WORKFLOW)
JOBS = workflow_jobs(WORKFLOW)
def full_workflow(): p = ROOT / '.github/workflows/rust-full.yml'; return workflow_contract_view(p.read_text()) if p.is_file() else WORKFLOW
def full_jobs(): return workflow_jobs(full_workflow())

def workflow_step_script(job, name):
    step = next(step for step in re.findall(r'^      - .*?(?=^      - |\Z)', job, re.M | re.S)
                if 'name: ' + name + '\n' in step)
    if '        run: |\n' in step:
        return textwrap.dedent(step.split('        run: |\n', 1)[1])
    return step.split('        run: ', 1)[1].splitlines()[0] + '\n'

def project_selection(directory, plan=None):
    root = Path(directory)
    selection = root / 'selection.json'
    if plan is not None:
        selection.write_text(json.dumps(plan, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
    output = root / 'projection-output'
    output.unlink(missing_ok=True)
    result = subprocess.run(['bash', '-euo', 'pipefail', '-c',
        workflow_step_script(JOBS['select'], 'Publish workflow scheduling projection')],
        env=dict(os.environ, RUNNER_TEMP=str(root), GITHUB_OUTPUT=str(output)), text=True, capture_output=True)
    if result.returncode:
        raise AssertionError(result.stdout + result.stderr)
    return json.loads(dict(line.split('=', 1) for line in output.read_text().splitlines())['plan'])

def large_transport_plan():
    return dict(scope='targeted', execution_profile='pr-fast', fast_plan_version=1,
        fast_execution_version=1, ordinary_execution='artifact', ordinary_artifact_delivery_version=2,
        ordinary_artifact_partition_version=2, oasis7_required_packages=['oasis7_runtime'],
        custody_execution_version=1, custody_node_shards=[0, 1, 2, 3], python_control_contract_version=1,
        groups=['baseline', 'workspace_support'], source_sha='a' * 40, tested_sha='b' * 40,
        policy_sha='c' * 40, check_inventory_version=1, fast_plan_exceptions=['preserve every exception'],
        architecture=dict(version=1, mode='full', packages=[], base='c' * 40, source='a' * 40, tested='b' * 40),
        reasons=["quoted ' \" \\\n$(touch transport-must-not-execute)\nPY\n" * 4000])


TRUSTED_SOURCE_WRITERS = (
    'oasis7-test-build-trusted', 'formal-debug-build-trusted',
    'formal-endpoint-build-trusted', 'full-regression',
)

def validate_mold_checkout_reuse(tools, setup, source):
    def inputs(step):
        fields = re.findall(r'^          ([a-z][a-z-]*): (.*)$', step, re.M)
        assert len(fields) == len(dict(fields)), 'duplicate checkout input'
        return dict(fields)

    def guards(step):
        return re.findall(r'^        if: (.+)$', step, re.M)

    first, selected = inputs(tools), inputs(source)
    assert set(selected) <= {'ref', 'fetch-depth', 'persist-credentials'}
    assert selected.get('persist-credentials') == 'false'
    ref = selected['ref'].removeprefix('${{').removesuffix('}}').strip()
    assert ref in ('needs.select.outputs.tested_sha', 'github.sha')
    depth = selected.get('fetch-depth', '1')
    assert depth in ('0', '1')
    different = f"{ref} == '' || github.workflow_sha != {ref}"
    sparse = "${{ (" + different + ") && '.github/actions/setup-linux-mold' || '' }}"
    first_depth = (depth if depth == '1' else "${{ " +
                   f"{ref} != '' && github.workflow_sha == {ref} && '0' || '1'" + " }}")
    assert first == {'ref': '${{ github.workflow_sha }}', 'persist-credentials': 'false',
                     'fetch-depth': first_depth, 'sparse-checkout': sparse}
    platform = guards(tools)
    assert platform == guards(setup) and platform in ([], ["runner.os == 'Linux'"])
    fallback = ("runner.os != 'Linux' || " if platform else '') + different
    assert guards(source) == ["${{ " + fallback + " }}"], 'only the identical nonempty source may skip checkout'


_RUST_TARGET_COMPILE_ABIS = {
    'rust-build': '55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
    'rust-wasm-build': '7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163',
    'rust-package-runtime': 'e1e6bcfd2b463851b8ced9ac7862a0db2837216abc52221584c78c1c28637caa',
}


def rust_image_cache_namespace(name, job):
    if name not in ('node', 'consensus', 'distfs', 'rust-baseline', 'rust-architecture', 'pixel-world-bridge', 'net', 'scenario-regression', 'launcher-web', 'custody-native-contracts', 'custody-native', 'custody-wasm-production', 'workspace-support-other', 'cargo-tooling-contracts') or '    container:' not in job:
        return None
    if name == 'workspace-support-other' and (matrix := workspace_support_image_matrix(job)):
        return matrix
    target = {'net': 'rust-wasm-build', 'custody-wasm-production': 'rust-custody-wasm'}.get(name, 'rust-build')
    image = re.search(r'^    container:\n      image: ghcr\.io/nil-studio/oasis7/ci-' + target
                      + r'@sha256:([0-9a-f]{64})$', job, re.M)
    assert image, f'Rust cache readers require the pinned {target} image'
    assert '          save-if: false\n' in job, 'Rust image consumers may only read cache'
    prefix = 'ci-rust-build-components-' if name in ('node', 'consensus', 'distfs') else f'ci-{target}-'
    allowed_hexes = {image.group(1)} | ({_RUST_TARGET_COMPILE_ABIS[target]} if target in _RUST_TARGET_COMPILE_ABIS else set())
    for h in allowed_hexes:
        candidate_ns = prefix + h
        if f'shared-key: {candidate_ns}\n' in job:
            return candidate_ns
    return prefix + image.group(1)


def selected_source_steps(name):
    """Normalize only the equivalent first checkout of admitted main writers."""
    steps = JOBS[name].split('    steps:\n', 1)[1]
    checkouts = [step for step in re.findall(r'^      - .*?(?=^      - |\Z)', steps, re.M | re.S)
                 if re.search(r'^\s+(?:- )?uses: actions/checkout@', step, re.M)]
    if 'uses: ./.github/actions/setup-linux-mold' in steps:
        assert len(checkouts) == 2, 'workflow tools and one selected checkout are required'
        assert '          ref: ${{ github.workflow_sha }}\n' in checkouts[0], 'linker tools must use the workflow revision'
        if '          sparse-checkout: .github/actions/setup-linux-mold\n' not in checkouts[0]:
            setup = next(step for step in re.findall(r'^      - .*?(?=^      - |\Z)', steps, re.M | re.S)
                         if 'uses: ./.github/actions/setup-linux-mold' in step)
            validate_mold_checkout_reuse(checkouts[0], setup, checkouts[-1])
        else:
            assert not re.findall(r'^        if: .*workflow_sha', checkouts[-1], re.M), (
                'sparse mold checkout cannot replace the selected source')
    else:
        assert len(checkouts) == 1, 'one selected checkout is required'
    if name in TRUSTED_SOURCE_WRITERS:
        assert steps.startswith(checkouts[0]), 'writer checkout must be first'
    checkout = checkouts[-1]
    refs = re.findall(r'^          ref: (.*)$', checkout, re.M)
    tested = '${{ needs.select.outputs.tested_sha }}'
    allowed = (tested, '${{ github.sha }}') if name in TRUSTED_SOURCE_WRITERS else (tested,)
    assert len(refs) == 1 and refs[0] in allowed, 'checkout must use the selected or proven identical source'
    # Do not normalize any other checkout setting, later step, or candidate ref.
    if refs[0] == '${{ github.sha }}':
        for step in checkouts:
            steps = steps.replace(step, step.replace('github.sha', 'needs.select.outputs.tested_sha'), 1)
    return steps


def comparable_source_steps(name):
    steps = selected_source_steps(name)
    if (name not in ('oasis7-test-build-candidate', 'oasis7-test-build-trusted')
            or '    container:' not in JOBS['oasis7-test-build-trusted']):
        return steps
    # The image changes only environment/cache preparation. Preserve an exact
    # comparison of every workspace/artifact/delivery step after that boundary.
    boundary = '      - name: Identify ordinary workspace cache'
    assert steps.count(boundary) == 1, 'ordinary workspace boundary must be unique'
    prefix, steps = steps.split(boundary, 1)
    expected = [
        '- name: Check out workflow linker setup',
        '- name: Configure mold for Linux host linking',
        '- uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1',
        '- uses: actions/download-artifact@9000827ccba6bdab643e8b6fd33ac0654aef8333 # v8.0.2',
        '- name: Report ordinary workspace cache capacity',
        '- name: Reclaim unused candidate SDK capacity',
        '- name: Stabilize Rust cache toolchains',
        '- uses: Swatinem/rust-cache@d1527c8f67ef9af357290475d4af4b0fab8f12e0 # v2',
    ]
    if name == 'oasis7-test-build-trusted':
        expected.insert(1, '- name: Verify trusted ordinary image and source')
        expected.insert(-1, '- name: Install ordinary dependency cache admission')
    else:
        expected.insert(4, '- uses: actions/setup-python@6d4fd22b20465ccc0f7354476588e8df7c9ca0e0 # v7')
        if '    container:' in JOBS['oasis7-test-build-candidate']:
            expected.insert(5, '- name: Verify candidate ordinary image and source')
        expected.insert(-2, '- name: Install pinned Rust toolchains')
    actual = [step.splitlines()[0].strip()
              for step in re.findall(r'^      - .*?(?=^      - |\Z)', prefix, re.M | re.S)]
    assert actual == expected, 'ordinary environment prefix cannot hide other business steps'
    steps = boundary + steps
    assert steps.count('      - name: Install native libraries\n') == (name == 'oasis7-test-build-candidate')
    assert steps.count('      - name: Wait for candidate SDK reclamation\n') == 1

    return ''.join(step for step in re.findall(r'^      - .*?(?=^      - |\Z)', steps, re.M | re.S)
                   if not step.startswith(('      - name: Install native libraries\n',
                                           '      - name: Wait for candidate SDK reclamation\n')))


def effective_job_condition(condition, values, ancestor_results, *, cancelled=False):
    """Include Actions' implicit success() instead of evaluating only written YAML."""
    expression = condition.strip().removeprefix('>-').strip()
    if not re.search(r'\b(?:always|success|failure|cancelled)\s*\(', expression):
        expression = 'success() && (' + expression + ')'
    values = {
        'needs.fast-preflight.result': 'success',
        **values,
        'always()': True,
        'success()': not cancelled and all(result == 'success' for result in ancestor_results),
        'failure()': 'failure' in ancestor_results,
        'cancelled()': cancelled,
    }
    for token, value in sorted(values.items(), key=lambda item: -len(item[0])):
        expression = expression.replace(token, repr(value))
    expression = re.sub(r'!(?!=)', 'not ', expression.replace('&&', ' and ').replace('||', ' or '))
    return bool(eval(' '.join(expression.split()), {'__builtins__': {}},
                     {'contains': lambda collection, item: item in collection}))


def rust_cache_steps(job):
    return [step for step in re.findall(r'^      - .*?(?=^      - |\Z)', job, re.M | re.S)
            if 'uses: Swatinem/rust-cache@' in step]


def portable_cache_host_layout(job, kind):
    """Check the explicit mixed tool lane; official host cache steps stay exact."""
    if '    container:' in job.split('    steps:', 1)[0]:
        return portable_cache_container_layout(job, kind)
    if 'id: portable-cache-image' not in job:
        return job
    repo = {'browser': 'ci-runtime', 'worker': 'ci-rust-build'}[kind]
    assert re.search(r'^          image=ghcr\.io/nil-studio/oasis7/' + re.escape(repo) + r'@sha256:[0-9a-f]{64}$', job, re.M), f'portable cache host lane {kind} requires pinned {repo} digest'
    assert 'packages: read' in job and '    container:' not in job
    assert 'docker --config "$config" pull "$image"' in job
    assert 'test "$(id -u):$(id -g)" = 1001:1001' in job
    assert job.index('test "$(git rev-parse HEAD)"') < job.index('docker --config')
    assert 'actions/setup-python@' not in job and 'rustup toolchain install' not in job
    assert '--privileged' not in job and 'docker.sock' not in job
    expected = ('command python3 "$GITHUB_WORKSPACE/scripts/ci-portable-cache-container.py" '
                f'--kind {kind} -- "$@"')
    assert job.count(expected) == 1
    assert 'chmod 600 "$bootstrap"' in job
    assert 'BASH_ENV=%s' in job and '"$bootstrap" >> "$GITHUB_ENV"' in job
    return job


def worker_tool_cache_writer(job):
    """The optional tool seed is an exact, admitted main-only writer."""
    job = portable_cache_host_layout(job, 'worker')
    header = job.split('    steps:', 1)[0]
    for required in ('cache-mode: write', 'contents: read', 'actions: read',
                     "github.ref == 'refs/heads/main'", 'github.workflow_sha == github.sha',
                     "github.event_name == 'schedule'", "github.event_name == 'workflow_dispatch'",
                     "inputs.run_mode == 'full'"):
        assert required in header, 'Worker tool writer must remain a bounded trusted main job'
    timeout_match = re.search(r'^    timeout-minutes:\s*(\d+)\s*$', header, re.M)
    assert timeout_match and 0 < int(timeout_match.group(1)) <= 12, 'Worker tool writer must declare bounded timeout-minutes <= 12'
    assert 'actions: write' not in job and 'secrets.' not in job
    assert 'test "$(git rev-parse HEAD)" = "$GITHUB_SHA"' in job
    assert 'persist-credentials: false' in job
    steps = re.findall(r'^      - .*?(?=^      - |\Z)', job, re.M | re.S)
    restores = [s for s in steps if 'uses: actions/cache/restore@' in s]
    saves = [s for s in steps if 'uses: actions/cache/save@' in s]
    admissions = [s for s in steps if 'ci-worker-build.py admit-save' in s]
    assert len(restores) == len(saves) == len(admissions) == 1
    key = 'key: worker-build-cli-v1-${{ runner.os }}-${{ runner.arch }}-${{ env.RUST_TOOLCHAIN }}-0.7.5-${{ steps.worker-meta.outputs.definition_sha }}'
    for step in (*restores, *saves):
        assert key in step and 'path: ${{ steps.worker-meta.outputs.root }}' in step
        assert 'restore-keys:' not in step
    for required in ("success()", "steps.prepare-worker.outcome == 'success'",
                     "steps.worker-tool-cache.outputs.cache-hit != 'true'",
                     "steps.worker-tool-admission.outcome == 'success'",
                     "steps.worker-tool-admission.outputs.save == 'true'"):
        assert required in saves[0], 'Worker tool save requires successful preparation and capacity admission'
    assert 'id: worker-tool-admission' in admissions[0]
    assert 'GH_TOKEN: ${{ github.token }}' in admissions[0]
    assert '"$TOOL_CACHE_KEY"' in admissions[0] and '--github-output "$GITHUB_OUTPUT"' in admissions[0]
    assert job.count('GH_TOKEN:') == 1
    assert 'continue-on-error' not in job and 'ci-worker-build.py ensure' in job and 'ci-worker-build.py check' in job
    return admissions[0]


def browser_archive_cache_writer(job):
    """Browser downloads have one bounded, verified main writer."""
    job = portable_cache_host_layout(job, 'browser')
    header = job.split('    steps:', 1)[0]
    for required in ('cache-mode: write', 'contents: read', 'actions: read',
                     "github.ref == 'refs/heads/main'", 'github.workflow_sha == github.sha',
                     "github.event_name == 'schedule'", "github.event_name == 'workflow_dispatch'",
                     "inputs.run_mode == 'full'", 'runs-on: ubuntu-24.04'):
        assert required in header, 'browser cache requires the bounded trusted main writer'
    assert 'strategy:' not in header and 'matrix:' not in header
    timeout_match = re.search(r'^    timeout-minutes:\s*(\d+)\s*$', header, re.M)
    assert timeout_match and 0 < int(timeout_match.group(1)) <= 6, 'browser cache requires bounded timeout-minutes <= 6'
    assert 'actions: write' not in job and 'secrets.' not in job and 'continue-on-error' not in job
    assert 'test "$(git rev-parse HEAD)" = "$GITHUB_SHA"' in job
    assert 'persist-credentials: false' in job
    assert 'python3 scripts/ci-browser-deps.py metadata --browser agent --github-output "$GITHUB_OUTPUT"' in job
    steps = re.findall(r'^      - .*?(?=^      - |\Z)', job, re.M | re.S)
    restores = [step for step in steps if 'uses: actions/cache/restore@' in step]
    saves = [step for step in steps if 'uses: actions/cache/save@' in step]
    admissions = [step for step in steps if 'ci-browser-deps.py admit-save' in step]
    expected_components = (
        ('fonts-noto-cjk', 'fonts_noto_cjk', 'noto'),
        ('fonts-freefont-ttf', 'fonts_freefont_ttf', 'freefont'),
        ('chrome', 'chrome', 'chrome'),
    )
    assert len(restores) == len(saves) == len(admissions) == len(expected_components)
    for idx, (component, prefix, slug) in enumerate(expected_components):
        restore, save, admission = restores[idx], saves[idx], admissions[idx]
        for step in (restore, save):
            assert f'key: ${{{{ steps.browser-meta.outputs.{prefix}_key }}}}' in step
            assert f'path: ${{{{ steps.browser-meta.outputs.{prefix}_root }}}}' in step
            assert 'restore-keys:' not in step
        assert f'id: browser-archive-{slug}\n' in restore
        assert f'python3 scripts/ci-browser-deps.py fetch --component {component}\n' in job
        for required in ('success()', f"steps.prepare-browser-{slug}.outcome == 'success'",
                         f"steps.browser-archive-{slug}.outputs.cache-hit != 'true'",
                         f"steps.browser-admission-{slug}.outcome == 'success'",
                         f"steps.browser-admission-{slug}.outputs.save == 'true'"):
            assert required in save, 'browser cache requires verified preparation and capacity admission'
        assert f'id: browser-admission-{slug}\n' in admission
        assert f"if: steps.browser-archive-{slug}.outputs.cache-hit != 'true'\n" in admission
        assert f'BROWSER_CACHE_KEY: ${{{{ steps.browser-meta.outputs.{prefix}_key }}}}\n' in admission
        assert f'ci-browser-deps.py admit-save --component {component} --key "$BROWSER_CACHE_KEY" --github-output "$GITHUB_OUTPUT"' in admission
        assert 'GH_TOKEN: ${{ github.token }}' in admission and admission.count('GH_TOKEN:') == 1
        assert job.index(restore) < job.index(f'id: prepare-browser-{slug}\n') < job.index(admission) < job.index(save)
    assert job.count('GH_TOKEN:') == len(expected_components)
    return admissions


def job_if_truth_table(job):
    header = job.split('    steps:', 1)[0]
    matches = re.findall(r'^    if:[ \t]*(?:[>|]-?[ \t]*\n((?:      .+\n?)+)|([^\n]+))$', header, re.M)
    assert len(matches) == 1, 'job requires a single top-level if: guard'
    expr = ' '.join((matches[0][0] or matches[0][1]).split()).replace('&&', ' and ').replace('||', ' or ')
    def run(e, r, m, d):
        p = expr
        for k, v in (('github.event_name', e), ('github.ref', r), ('github.workflow_sha', 'a' if m else 'b'), ('github.sha', 'a'), ('inputs.run_mode', d)):
            p = p.replace(k, repr(v))
        return bool(eval(p, {'__builtins__': {}}, {}))
    return {(e, r, m, d): run(e, r, m, d) for e in ('schedule', 'workflow_dispatch', 'push', 'pull_request', 'workflow_run')
            for r in ('refs/heads/main', 'refs/heads/topic', 'refs/pull/1/merge', 'refs/tags/v1') for m in (False, True) for d in ('full', 'image-native', 'image-support', '')}


def image_cache_admission_layout(job, cache, save_condition):
    """Recognize the complete before/after layouts during container rollout."""
    steps = re.findall(r'^      - .*?(?=^      - |\Z)', job, re.M | re.S)
    installers = [step for step in steps if 'id: dependency-cache-tools\n' in step]
    assert len(installers) == 1
    installer = installers[0]
    assert job.index(installer) < job.index(cache)
    assert not re.search(r'^        (?:if|continue-on-error):', installer, re.M)
    path_adapter = '          PATH: ${{ steps.dependency-cache-tools.outputs.path }}\n'
    preload = '          NODE_OPTIONS: ${{ steps.dependency-cache-tools.outputs.node_options }}\n'
    interpreter = '          OASIS7_DEPENDENCY_CACHE_PYTHON: ${{ steps.dependency-cache-tools.outputs.python }}\n'
    guard = "steps.dependency-cache-tools.outputs.guard_ready == 'true'"
    conditions = (save_condition,) if isinstance(save_condition, str) else tuple(save_condition)
    if 'run: python3 scripts/ci-rust-cache-admission.py install-release\n' in installer:
        assert preload in cache and interpreter in cache and path_adapter not in cache
        assert '          cache-provider: github\n' in cache
        conditions = tuple(c.replace("job.status == 'success'", "job.status == 'success' && " + guard, 1) for c in conditions)
    else:
        assert 'run: python3 scripts/ci-rust-cache-admission.py install\n' in installer
        assert path_adapter in cache and preload not in cache and interpreter not in cache
    assert any('          save-if: ${{ ' + c + ' }}\n' in cache for c in conditions)


def viewer_image_digest(job):
    header = job.split('    steps:', 1)[0]
    if '    container:' not in header:
        return None
    match = re.search(
        r"(?m)^      image: \$\{\{ needs\.select\.outputs\.viewer_image_compatible == 'true' && "
        r"'ghcr\.io/nil-studio/oasis7/ci-rust-viewer@sha256:([0-9a-f]{64})' \|\| '' \}\}$", header)
    assert match, 'Viewer requires the pinned image with a host fallback'
    assert '      options: --user 1001:1001 --init\n' in header
    assert header.count('    env:\n') == 1
    assert ('    env:\n      VIEWER_IMAGE_COMPATIBLE: ${{ needs.select.outputs.viewer_image_compatible }}\n' in header)
    return match[1]


class Workflow(unittest.TestCase):


    def shared_cache_workflow(self):
        path = ROOT / '.github/workflows/rust-cache.yml'
        self.assertTrue(path.is_file(), 'dependency warming must have an independent workflow')
        workflow = path.read_text()
        jobs = workflow_jobs(workflow)
        web_cache_layout(workflow, (ROOT / '.github/workflows/release-packages.yml').read_text(),
                         (ROOT / 'scripts/ci-rust-cache-admission.py').read_text())
        return workflow, jobs.get('shared-native-cache')


    def run_selection(self, directory, *, event='schedule', legacy=False, candidate=False, source_ref='',
                      real_receipt=False, ref=None, policy_config=None, candidate_config=None, candidate_native=False):
        """Execute the real workflow shell against immutable local Git fixtures."""
        repo = Path(directory) / 'repo'; (repo / 'scripts').mkdir(parents=True)
        subprocess.run(['git', 'init', '-q', '-b', 'main', str(repo)], check=True)
        def git(*args): return subprocess.check_output(['git', '-C', str(repo), *args], text=True).strip()
        git('config', 'user.name', 'CI fixture'); git('config', 'user.email', 'fixture@example.invalid')
        for name in ('ci-required-scope.json', 'ci-ordinary-harness-costs.json', 'ci-formal-process-suites.json'):
            if (ROOT / 'scripts' / name).is_file(): (repo / 'scripts' / name).write_bytes((ROOT / 'scripts' / name).read_bytes())
        def copy_native_tree():
            for rel in ('ci/policy.toml', 'third_party/oasis7-ci', 'scripts/governance', 'rust-toolchain.toml'):
                src, dst = ROOT / rel, repo / rel; dst.parent.mkdir(parents=True, exist_ok=True)
                shutil.copytree(src, dst, dirs_exist_ok=True) if src.is_dir() else dst.write_bytes(src.read_bytes())
            (repo / 'Cargo.toml').write_text('[workspace]\nmembers = []\nresolver = "2"\n', encoding='utf-8'); (repo / 'Cargo.lock').write_text('version = 3\n', encoding='utf-8')
        if not legacy: copy_native_tree()
        else:
            for pf in ('gate_policy.py', 'full_result_policy.py', 'execute_lane_policy.py', 'workspace_cache_policy.py'):
                gp = ROOT / 'scripts/governance/ci_gate' / pf
                if gp.is_file(): (repo / 'scripts/governance/ci_gate').mkdir(parents=True, exist_ok=True); (repo / 'scripts/governance/ci_gate' / pf).write_bytes(gp.read_bytes())
        if policy_config is not None: (repo / 'scripts/ci-required-scope.json').write_text(json.dumps(policy_config))
        if real_receipt:
            import runpy
            policy_files = set(runpy.run_path(str(ROOT / 'scripts/ci-full-result.py'))['POLICY_FILES'])
            if CONFIG.get('custody_execution_version') == 1: policy_files.add('scripts/ci-custody-platform.py')
            if CONFIG.get('custody_compile_proof_version') == 1: policy_files.add('crates/oasis7_custody_worker/scripts/verify.sh')
            if 'scripts/ci-worker-build.py' in CONFIG.get('python_control_contracts', {}): policy_files.add('scripts/ci-worker-build.py')
            if 'scripts/ci-custody-workerd-capture.py' in CONFIG.get('python_control_contracts', {}):
                policy_files.update(('scripts/ci-custody-workerd-capture.py', 'scripts/ci-custody-workerd-gdb.py', 'scripts/ci-custody-workerd-gdb-contracts.py'))
            policy_files.update(test for entry in CONFIG.get('python_control_contracts', {}).values() for test in entry['tests'])
            policy_files.update(CONFIG.get('workflow_governance_python_tests', []))
            for path in policy_files:
                destination = repo / path; destination.parent.mkdir(parents=True, exist_ok=True); destination.write_bytes((ROOT / path).read_bytes())
        else: (repo / 'scripts/ci-full-result.py').write_text('# producer is not executed by selection\n')
        if legacy:
            (repo / 'scripts/plan-rust-required-scope.py').write_text('''import argparse,json,pathlib
p=argparse.ArgumentParser()
for key in ('base-ref','head-ref','test-ref','github-output','output'): p.add_argument('--'+key)
a=p.parse_args()
plan={'scope':'full','groups':json.loads(pathlib.Path(__file__).with_name('ci-required-scope.json').read_text())['groups'],'architecture':{'version':1,'mode':'full','packages':[],'base':a.base_ref,'source':a.head_ref,'tested':a.test_ref}}
pathlib.Path(a.output).write_text(json.dumps(plan)); pathlib.Path(a.github_output).open('a').write('plan='+json.dumps(plan)+'\\nfuture_contract=preserved\\n')
''')
        git('add', '.'); git('commit', '-qm', 'trusted policy'); policy = git('rev-parse', 'HEAD')
        git('remote', 'add', 'origin', str(repo)); git('checkout', '-qb', 'candidate')
        (repo / 'README.md').write_text('candidate behavior\n')
        if legacy:
            if candidate_native: copy_native_tree()
            (repo / 'scripts/plan-rust-required-scope.py').write_text("raise SystemExit('untrusted candidate planner executed')\n")
            (repo / 'scripts/ci-python-control-contracts.py').write_text("raise SystemExit('untrusted candidate control authority executed')\n")
        else:
            (repo / 'scripts/ci-full-result.py').write_text("raise SystemExit('untrusted candidate authority executed')\n")
            (repo / 'scripts/governance/ci_replay/live_shadow_plan.py').write_text("raise SystemExit('untrusted candidate planner executed')\n")
            (repo / 'scripts/governance/ci_gate/trusted_baseline_contracts.py').write_text("raise SystemExit('untrusted candidate control authority executed')\n")
        if candidate_config is not None: (repo / 'scripts/ci-required-scope.json').write_text(json.dumps(candidate_config))
        git('add', '.'); git('commit', '-qm', 'candidate'); source = git('rev-parse', 'HEAD')
        if not candidate and not source_ref: git('checkout', '-q', 'main'); source = policy
        requested = source if source_ref == 'candidate' else source_ref
        script = workflow_step_script(JOBS['select'], 'Select using trusted baseline Git data')
        output = Path(directory) / 'github-output'
        (Path(directory) / 'selection-outputs.txt').write_text('stale_output=must-not-survive\n')
        environment = dict(os.environ, EVENT_NAME=event, SOURCE_REF=requested,
            SOURCE_SHA=source if candidate else policy, BASE_SHA=policy, WORKFLOW_SHA=source if candidate else policy,
            GITHUB_SHA=source if candidate else policy, GITHUB_WORKSPACE=str(repo),
            GITHUB_REF=ref or ('refs/heads/candidate' if candidate and event != 'pull_request' else
                              'refs/pull/1/merge' if event == 'pull_request' else 'refs/heads/main'),
            RUNNER_TEMP=str(directory), GITHUB_OUTPUT=str(output),
            GITHUB_STEP_SUMMARY=str(Path(directory) / 'summary'))
        result = subprocess.run(['bash', '-c', script], cwd=repo, env=environment,
                                text=True, capture_output=True)
        values = dict(line.split('=', 1) for line in output.read_text().splitlines()) if output.exists() else {}
        self.assertNotIn('plan', values, 'the trusted planner must not expose the complete plan as an Actions output')
        self.assertNotIn('stale_output', values)
        plan = None
        if result.returncode == 0:
            plan = json.loads((Path(directory) / 'selection.json').read_text())
            values['plan'] = json.dumps(project_selection(directory), separators=(',', ':'))
        return result, values, plan, policy, source

    def test_required_gate_runs_real_json_cli_with_large_file_and_preserves_failure(self):
        gate = JOBS['required-gate']
        script = (workflow_step_script(gate, 'Validate complete selection handoff') + '\n'
                  + workflow_step_script(gate, 'Validate all expected results'))
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            authority = root / 'ci-authority'
            authority.mkdir()
            (authority / 'ci-required-scope.json').write_text(json.dumps(CONFIG))
            (authority / 'gate_policy.json').write_text(subprocess.check_output([sys.executable, '-I', str(ROOT / 'scripts/governance/ci_gate/gate_policy.py')], text=True))
            plan = large_transport_plan()
            projected = project_selection(root, plan)
            needs = {group.replace('_', '-'): {'result': 'success' if group in plan['groups'] else 'skipped'}
                     for group in CONFIG['groups']}
            needs['select'] = {'result': 'success', 'outputs': {'plan': json.dumps(projected)}}
            sys.path.insert(0, str(ROOT / 'scripts/governance')); from ci_launcher.oasis7_ci_launcher import resolve_or_bootstrap_binary
            ci_bin = os.environ.get('OASIS7_CI_BIN') or (str(resolve_or_bootstrap_binary(ROOT / 'third_party/oasis7-ci', prebuilt_bin_dir=Path('/opt/oasis7-ci') if Path('/opt/oasis7-ci').is_dir() else None).binary_path))
            environment = dict(os.environ, RUNNER_TEMP=directory, SOURCE_SHA=plan['source_sha'], OASIS7_CI_BIN=ci_bin,
                TESTED_SHA=plan['tested_sha'], POLICY_SHA=plan['policy_sha'], WORKFLOW_PLAN=json.dumps(projected), NEEDS=json.dumps(needs))
            def invoke(**changes):
                return subprocess.run(['bash', '-euo', 'pipefail', '-c', script], cwd=root,
                    env=environment | changes, text=True, capture_output=True)
            result = invoke()
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn('All selected CI groups succeeded.', result.stdout)
            self.assertLess(len(environment['NEEDS'].encode()), 16 * 1024)
            for result_name in ('failure', 'skipped', 'cancelled'):
                with self.subTest(result=result_name):
                    broken = needs | {'workspace-support': {'result': result_name}}
                    self.assertNotEqual(invoke(NEEDS=json.dumps(broken)).returncode, 0)
            self.assertNotEqual(invoke(NEEDS=json.dumps(needs | {'extra-job': {'result': 'failure'}})).returncode, 0)
            self.assertNotEqual(invoke(NEEDS='[]').returncode, 0)
            missing = project_selection(root, plan | {'groups': ['workspace_support']})
            self.assertNotEqual(invoke(WORKFLOW_PLAN=json.dumps(missing)).returncode, 0)
            self.assertFalse((root / 'transport-must-not-execute').exists())

    def test_old_policy_cannot_be_replaced_by_candidate_fast_policy(self):
        if 'plan-rust-required-scope.py' in JOBS['select']:
            with tempfile.TemporaryDirectory() as d:
                res, vals, plan, pol, _ = self.run_selection(d, event='pull_request', legacy=True, candidate=True)
                self.assertEqual(res.returncode, 0, res.stderr); self.assertNotIn('fast_plan_version', plan)
                self.assertEqual(set(plan['groups']), set(CONFIG['groups'])); self.assertEqual((vals['policy_sha'], vals['future_contract']), (pol, 'preserved'))
            with tempfile.TemporaryDirectory() as d:
                res, _, plan, _, _ = self.run_selection(d, legacy=True); self.assertNotEqual(res.returncode, 0); self.assertIsNone(plan)
            with tempfile.TemporaryDirectory() as d:
                res, vals, plan, _, _ = self.run_selection(d, event='workflow_dispatch', legacy=True, candidate=True)
                self.assertEqual(res.returncode, 0, res.stderr); self.assertTrue(plan['bootstrap_full']); self.assertNotIn('fast_plan_version', plan)
                self.assertEqual(set(plan['groups']), set(CONFIG['groups'])); self.assertEqual(vals['trusted_source'], 'false')
        else:
            for event in ('pull_request', 'workflow_dispatch'):
                with tempfile.TemporaryDirectory() as d:
                    res, _, plan, _, _ = self.run_selection(d, event=event, legacy=True, candidate=True, candidate_native=True)
                    self.assertNotEqual(res.returncode, 0); self.assertIsNone(plan)
            narrowed = dict(CONFIG, groups=['baseline'])
            with tempfile.TemporaryDirectory() as d:
                res, vals, plan, pol, _ = self.run_selection(d, event='pull_request', candidate=True, candidate_config=narrowed)
                self.assertEqual(res.returncode, 0, res.stderr); self.assertEqual((vals['policy_sha'], plan['policy_sha']), (pol, pol))
            with tempfile.TemporaryDirectory() as d:
                res, vals, plan, pol, _ = self.run_selection(d, event='workflow_dispatch', candidate=True, candidate_config=narrowed)
                self.assertEqual(res.returncode, 0, res.stderr); self.assertEqual((plan['scope'], vals['trusted_source']), ('explicit-full', 'false'))
                self.assertEqual(set(plan['groups']), set(CONFIG['groups'])); self.assertEqual(vals['policy_sha'], pol)

    def test_candidate_source_input_requires_trusted_main_dispatch(self):
        for event, candidate in (('schedule', False), ('workflow_dispatch', True)):
            with self.subTest(event=event), tempfile.TemporaryDirectory() as directory:
                result, values, plan, policy, source = self.run_selection(
                    directory, event=event, candidate=candidate, source_ref='candidate')
                self.assertNotEqual(result.returncode, 0)
                self.assertIsNone(plan)

    def test_explicit_full_gate_covers_every_group_and_records_only_success(self):
        retired_zombie_jobs = {
            'command-center', 'consensus', 'viewer-performance-report', 'pixel-world-bridge',
            'codex-agent-config-validation', 'compile-metrics', 'site-quality',
            'doc-checker-contracts', 'cargo-tooling-contracts', 'windows-rollout',
            'macos-package-contract', 'launcher-web', 'operational-contracts',
            'packaging-contracts', 'workspace-support',
        }
        gate = full_jobs()['explicit-full-gate']
        dependencies = re.search(r'    needs: \[(.*)\]', gate).group(1).split(', ')
        expected = {
            'select', 'oasis7-test-build-candidate', 'oasis7-test-build-trusted',
            'full-regression', 'candidate-full-regression', 'workspace-support-other',
            *(group.replace('_', '-') for group in CONFIG['groups']),
        } - {job for job in retired_zombie_jobs if job not in JOBS}
        if 'rust-architecture' in JOBS or '--rust-baseline-phase checks' in JOBS['rust-baseline']:
            self.assertIn('rust-architecture', JOBS)
            self.assertIn('--rust-baseline-phase checks', JOBS['rust-baseline'])
            self.assertIn('${{ steps.rust-architecture-handoff.outputs.legacy-needs }}', gate)
            receipt = next(step for step in re.findall(r'^      - .*?(?=^      - |\Z)', gate, re.M | re.S)
                           if 'name: Validate Rust architecture handoff\n' in step)
            self.assertNotRegex(receipt, r'(?m)^        (?:if|continue-on-error):')
            expected.add('rust-architecture')
        self.assertEqual(set(dependencies), expected)
        self.assertEqual(len(dependencies), len(set(dependencies)))
        self.assertIn('always()', gate)
        self.assertTrue("trusted_main('ci-required-result.py', ['--full'" in gate or 'verify-gate' in gate)
        self.assertTrue("trusted_main('ci-full-result.py', ['produce'" in gate or 'full-result produce' in gate)
        self.assertIn('name: ci-full-result-${{ github.run_id }}-${{ github.run_attempt }}', gate)
        self.assertNotIn('if: always()', gate.split("trusted_main('ci-full-result.py'" if "trusted_main('ci-full-result.py'" in gate else 'full-result produce', 1)[1])
        self.assertIn('if-no-files-found: error', gate)

    def test_full_gate_produces_verifiable_policy_bound_receipt_from_real_authority(self):
        import runpy
        helper = runpy.run_path(str(ROOT / 'scripts/ci-full-result.py'))
        gate = full_jobs()['explicit-full-gate']
        script = (workflow_step_script(gate, 'Validate complete selection handoff') + '\n'
                  + workflow_step_script(gate, 'Require complete full inventory and exact source'))
        for event, requested in (('schedule', ''), ('workflow_dispatch', 'candidate')):
            with self.subTest(event=event), tempfile.TemporaryDirectory() as directory:
                result, outputs, plan, policy, source = self.run_selection(
                    directory, event=event, source_ref=requested, real_receipt=True)
                self.assertEqual(result.returncode, 0, result.stderr)
                plan['reasons'] = ["quoted ' \" \\\n$(touch transport-must-not-execute)\nPY\n" * 4000]
                projected = project_selection(directory, plan)
                self.assertGreater((Path(directory) / 'selection.json').stat().st_size, 128 * 1024)
                repo = Path(directory) / 'repo'
                subprocess.run(['git', '-C', str(repo), 'checkout', '-q', policy], check=True)
                retired = ({group.replace('_', '-') for group in CONFIG.get('group_jobs', {})} if plan.get('contract_job_consolidation_version') in (1, 2, 3, 4, 5, 6) else set()) | ({'consensus', 'node'} if plan.get('native_domain_consolidation_version') == 1 else set()) | ({'workspace-support'} if plan.get('workspace_support_direct_gate_version') == 3 else set())
                needs = {group.replace('_', '-'): {'result': 'skipped' if group.replace('_', '-') in retired else 'success'}
                         for group in CONFIG['groups']}
                trusted = source == policy
                needs.update(select={'result': 'success', 'outputs': {'plan': json.dumps(projected)}}, **{
                    'oasis7-test-build-candidate': {'result': 'skipped' if trusted else 'success'},
                    'oasis7-test-build-trusted': {'result': 'success' if trusted else 'skipped'},
                    **({'workspace-support-other': {'result': 'success'}} if plan.get('workspace_support_direct_gate_version') == 3 else {}),
                })
                needs['full-regression'] = {'result': 'success' if trusted else 'skipped'}
                needs['candidate-full-regression'] = {'result': 'skipped' if trusted else 'success'}
                sys.path.insert(0, str(ROOT / 'scripts/governance')); from ci_launcher.oasis7_ci_launcher import resolve_or_bootstrap_binary
                ci_bin = os.environ.get('OASIS7_CI_BIN') or (str(resolve_or_bootstrap_binary(ROOT / 'third_party/oasis7-ci', prebuilt_bin_dir=Path('/opt/oasis7-ci') if Path('/opt/oasis7-ci').is_dir() else None).binary_path))
                environment = dict(os.environ, RUNNER_TEMP=directory, GITHUB_WORKSPACE=str(repo), OASIS7_CI_BIN=ci_bin,
                    GITHUB_REPOSITORY='fixture/oasis7', GITHUB_EVENT_NAME=event,
                    GITHUB_REF='refs/heads/main', GITHUB_SHA=policy, GITHUB_WORKFLOW_SHA=policy,
                    GITHUB_WORKFLOW_REF='fixture/oasis7/.github/workflows/rust.yml@refs/heads/main',
                    GITHUB_RUN_ID='123', GITHUB_RUN_ATTEMPT='2',
                    EVENT_NAME=event, REF='refs/heads/main', WORKFLOW_SHA=policy, SOURCE_SHA=source,
                    RUN_MODE='full' if event == 'workflow_dispatch' else '',
                    TESTED_SHA=source, POLICY_SHA=policy, WORKFLOW_PLAN=json.dumps(projected),
                    NEEDS=json.dumps(needs))
                result = subprocess.run(['bash', '-euo', 'pipefail', '-c', script],
                    cwd=repo, env=environment, text=True, capture_output=True)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                receipt_path = Path(directory) / 'full-result.json'
                receipt = json.loads(receipt_path.read_text())
                self.assertEqual(receipt['context']['run_attempt'], 2)
                self.assertEqual(receipt['plan']['source_sha'], source)
                self.assertEqual(receipt['plan']['policy_sha'], policy)
                self.assertEqual(receipt['plan'], plan)
                self.assertEqual(receipt['needs'], needs)
                self.assertFalse((repo / 'transport-must-not-execute').exists())
                digest = helper['definition_digest'](repo, policy)
                self.assertEqual(receipt['definition_sha256'], digest)
                run = dict(id=123, run_attempt=2, workflow_id=10, path='.github/workflows/rust.yml',
                           head_branch='main', head_sha=policy, event=event, status='completed', conclusion='success')
                jobs = [dict(id=1, name='explicit-full-gate', run_attempt=2, status='completed', conclusion='success')]
                verified = helper['verify_receipt'](receipt, run, jobs, source=source,
                    repository='fixture/oasis7', workflow_id=10, config=CONFIG, digest=digest)
                self.assertEqual(verified, receipt)
                # The same exact gate shell may never publish success after a
                # selected native platform group fails, skips or is cancelled.
                for result_name in ('failure', 'skipped', 'cancelled'):
                    receipt_path.unlink(missing_ok=True)
                    failed = dict(needs, **{'fleet-health': {'result': result_name}})
                    result = subprocess.run(['bash', '-euo', 'pipefail', '-c', script],
                        cwd=repo, env=dict(environment, NEEDS=json.dumps(failed)), text=True, capture_output=True)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertFalse(receipt_path.exists())
                for change in ({'groups': plan['groups'][1:]}, {'execution_profile': 'pr-fast'},
                               {'source_sha': '0' * 40}):
                    with self.subTest(invalid_plan=change):
                        changed_projection = project_selection(directory, plan | change)
                        result = subprocess.run(['bash', '-euo', 'pipefail', '-c', script],
                            cwd=repo, env=dict(environment, WORKFLOW_PLAN=json.dumps(changed_projection)),
                            text=True, capture_output=True)
                        self.assertNotEqual(result.returncode, 0)
                        self.assertFalse(receipt_path.exists())


    def test_preview_is_cold_read_only_and_independent_of_required_authority(self):
        preview_path = ROOT / '.github/workflows/pr-fast-preview.yml'
        if not preview_path.is_file():
            for key in ('pr-fast-preview-plan', 'pr-fast-preview', 'pr-governance-preview'):
                self.assertNotIn(key, JOBS)
            for gate in (JOBS['required-gate'], full_jobs()['explicit-full-gate']):
                self.assertNotIn('pr-fast-preview', gate)
            return
        preview_jobs = JOBS if 'pr-fast-preview-plan' in JOBS else workflow_jobs(workflow_contract_view(preview_path.read_text()))
        planner, preview = preview_jobs['pr-fast-preview-plan'], preview_jobs['pr-fast-preview']
        preview_cond = "!github.event.pull_request.draft && contains(github.event.pull_request.labels.*.name, 'ci-fast-preview')"
        self.assertTrue(
            f"if: github.event_name == 'pull_request' && github.event.action != 'labeled' && {preview_cond}" in planner
            or f"if: github.event_name == 'pull_request' && (github.event.action != 'labeled' || github.event.label.name == 'ci-fast-preview') && {preview_cond}" in planner)
        self.assertNotIn('needs: select', planner)
        for text in ('ci-fast-preview.py plan-matrix --base-ref "$BASE_SHA" --head-ref "$TESTED_SHA"',
                     'SOURCE_SHA: ${{ github.event.pull_request.head.sha }}', '--source-ref "$SOURCE_SHA"',
                     'artifact: pr-fast-preview-plan-${{ github.run_id }}-${{ github.run_attempt }}',
                     'matrix: ${{ steps.preview.outputs.matrix }}'):
            self.assertIn(text, planner)
        preview_workflow = preview_path.read_text()
        self.assertIn('types: [opened, synchronize, reopened, ready_for_review, labeled]', preview_workflow)
        for name, job in preview_jobs.items():
            with self.subTest(preview_workflow_job=name):
                self.assertIn('contents: read', job)
                self.assertIn('persist-credentials: false', job)
                for forbidden in ('contents: write', 'actions: write', 'cache-mode: write', 'continue-on-error:',
                                  'rust-cache@', 'actions/cache/', 'ci-full-result.py', 'ci-required-result.py'):
                    self.assertNotIn(forbidden, job)
        self.assertEqual(len(re.findall(r'^    name:', preview, re.M)), 1)
        for text in ('name: ${{ needs.pr-fast-preview-plan.outputs.artifact }}', "needs.pr-fast-preview-plan.result == 'success'",
                     "needs.pr-fast-preview-plan.outputs.enabled == 'true'", "github.event.action != 'opened'",
                     "contains(github.event.pull_request.labels.*.name, 'ci-fast-preview')",
                     'matrix: ${{ fromJSON(needs.pr-fast-preview-plan.outputs.matrix) }}', 'PREVIEW_SAMPLE: ${{ matrix.sample }}',
                     'PREVIEW_PARTITION: ${{ matrix.partition }}', 'name: pr-fast-preview (${{ matrix.sample }}, ${{ matrix.group }}, ${{ matrix.partition }})',
                     '--group "$PREVIEW_GROUP" --partition "$PREVIEW_PARTITION"', 'OASIS7_PRODUCT_DOC_BASE: ${{ matrix.synthetic_base_sha }}',
                     'name: pr-fast-preview-${{ matrix.sample }}-${{ matrix.group }}-${{ matrix.partition }}-',
                     "'partition': os.environ['PREVIEW_PARTITION']", 'fail-fast: false', 'ref: ${{ needs.pr-fast-preview-plan.outputs.tested_sha }}',
                     'ci-fast-preview.py restore --sample "$PREVIEW_SAMPLE"',
                     '--metadata "$RUNNER_TEMP/previews/$PREVIEW_SAMPLE/selection.json.metadata.json"',
                     '--plan "$RUNNER_TEMP/previews/$PREVIEW_SAMPLE/selection.json"',
                     'scripts/ci-tests.sh required --group "$PREVIEW_GROUP" "${plan_args[@]}"',
                     '--requirement scripts/doc-governance-requirements.txt', 'OASIS7_CI_PROFILE: pr-fast',
                     'set -euo pipefail', 'diagnostic_only'):
            self.assertIn(text, preview)
        compiler_name = ('Verify the preinstalled WASM C compiler'
                         if '    container:' in preview else 'Install WASM C compiler')
        compiler = next(step for step in re.findall(r'^      - .*?(?=^      - |\Z)', preview, re.M | re.S)
                        if f'name: {compiler_name}' in step)
        self.assertIn("if: matrix.group == 'net'", compiler)
        for command in ('clang --print-targets | grep -w wasm32', 'llvm-ar --version'):
            self.assertIn(command, compiler)
            self.assertIn(command, JOBS['net'])
        if '    container:' in preview:
            for pattern in (
                r"matrix\.group == 'baseline' && 'ghcr\.io/nil-studio/oasis7/ci-runtime@sha256:[0-9a-f]{64}'",
                r"matrix\.group == 'net' && 'ghcr\.io/nil-studio/oasis7/ci-rust-wasm-build@sha256:[0-9a-f]{64}'",
                r"\|\| 'ghcr\.io/nil-studio/oasis7/ci-rust-build@sha256:[0-9a-f]{64}'",
            ):
                self.assertRegex(preview, pattern)
            for text in ('cache-mode: none', 'packages: read', '--user 1001:1001 --init',
                         "if: matrix.group == 'rust_baseline'", 'tool: cargo-deny@0.19.9',
                         "'includes_container_initialization': False", "python3 -m venv"):
                self.assertIn(text, preview)
            for install in ('ci-apt-install.py', 'rustup toolchain install', 'actions/setup-python@'):
                self.assertNotIn(install, preview)
        else:
            self.assertIn('--hosted-dns-recovery -- clang llvm', compiler)
        for name, job in (('plan', planner), ('preview', preview)):
            with self.subTest(job=name):
                self.assertIn('contents: read', job)
                self.assertIn('persist-credentials: false', job)
                for forbidden in ('contents: write', 'actions: write', 'cache-mode: write', 'continue-on-error:',
                                  'rust-cache@', 'actions/cache/', 'ci-full-result.py', 'ci-required-result.py'):
                    self.assertNotIn(forbidden, job)
        self.assertNotIn('pr-fast-preview', JOBS['required-gate'])
        self.assertNotIn('pr-fast-preview', full_jobs()['explicit-full-gate'])
        for text in ('name: ${{ needs.select.outputs.selection_artifact }}', '--plan "$RUNNER_TEMP/selection.json"', 'SOURCE_SHA: ${{ needs.select.outputs.source_sha }}'):
            self.assertIn(text, JOBS['rust-baseline'])

    def test_manual_candidate_full_is_read_only_and_not_scheduled(self):
        candidate = full_jobs()['candidate-full-regression']
        self.assertIn("needs.select.outputs.trusted_source != 'true' && github.event_name == 'workflow_dispatch' && inputs.run_mode == 'full'", candidate)
        self.assertIn('cache-mode: read', candidate)
        self.assertNotIn('cache-mode: write', candidate)
        self.assertNotIn('trusted cache sentinel', candidate)
        self.assertNotIn('actions/cache/save@', candidate)
        self.assertIn('save-if: false', candidate)
        self.assertIn('actions/cache/restore@', candidate)
        self.assertIn('git rev-parse --verify', candidate)
        self.assertIn('SOURCE_SHA', candidate)
        self.assertIn('GITHUB_STEP_SUMMARY', candidate)
        self.assertIn('CI_VERBOSE=1 ./scripts/ci-tests.sh full', candidate)

    def test_trusted_writer_only_runs_on_protected_main(self):
        workflow, writer = self.shared_cache_workflow()
        on = re.search(r'^on:\n(.*?)(?=^[^\s#]|\Z)', workflow, re.M | re.S)[1]
        events = set(re.findall(r'^  ([a-z_]+):', on, re.M))
        self.assertTrue(events == {'schedule', 'workflow_dispatch'} or (events == {'push', 'schedule', 'workflow_dispatch'} and '    branches: ["main"]\n' in on))
        image_writer = workflow_jobs(workflow).get('rust-image-native-cache')
        modes = ['full']
        if image_writer:
            modes.append('image-native')
        # A support cache family is not a manual run mode. Bind the input
        # choice to an actual mode selector, not the matrix row's family name.
        if ('plan-image-component-cache' in workflow_jobs(workflow)
                or "inputs.run_mode == 'image-support'" in workflow_jobs(workflow).get('rust-image-component-cache', '')):
            modes.append('image-support')
        self.assertIn(f'options: [{", ".join(modes)}]', on)
        self.assertNotIn('source_ref', on)
        self.assertNotIn('workflow_run', on)
        if writer is None: return
        self.assertIn('cache-mode: write', writer)
        self.assertIn('test "$GITHUB_REF" = refs/heads/main', writer)
        self.assertNotIn('test "$ACTIONS_CACHE_MODE"', writer)
        for (event, ref, matching, mode), actual in job_if_truth_table(writer).items():
            with self.subTest(event=event, ref=ref, matching=matching, mode=mode):
                self.assertEqual(actual, ref == 'refs/heads/main' and matching and (event == 'schedule' or event == 'workflow_dispatch' and mode == 'full'))

    def test_shared_cache_checkout_verifies_actual_current_main_source(self):
        cache_workflow, writer = self.shared_cache_workflow()
        if writer is None:
            self.assertNotIn('ci-shared-native-trusted-v4', cache_workflow)
            self.assertNotIn('OASIS7_DEPENDENCY_CACHE_FAMILY: shared-native', cache_workflow)
            return
        self.assertIn('ref: ${{ github.sha }}', writer)
        self.assertEqual(len(re.findall(r'uses: actions/checkout@[0-9a-f]{40}\b', writer)), 1)
        self.assertIn('persist-credentials: false', writer)
        step = next(step for step in re.findall(r'^      - .*?(?=^      - |\Z)', writer, re.M | re.S)
                    if 'name: Verify current main cache source\n' in step)
        self.assertNotIn('if:', step)
        self.assertNotIn('continue-on-error:', step)
        self.assertLess(writer.index(step), writer.index('uses: Swatinem/rust-cache@'))
        script = textwrap.dedent(step.split('        run: |\n', 1)[1])
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            subprocess.run(['git', 'init', '-q', '-b', 'main', str(root)], check=True)
            subprocess.run(['git', '-C', str(root), '-c', 'user.name=CI fixture',
                            '-c', 'user.email=ci-fixture@example.invalid', 'commit', '-q',
                            '--allow-empty', '-m', 'current cache source'], check=True)
            sha = subprocess.check_output(['git', '-C', str(root), 'rev-parse', 'HEAD'], text=True).strip()
            for ref in ('refs/heads/main', 'refs/heads/topic', 'refs/pull/1/merge'):
                for event_matches in (False, True):
                    for workflow_matches in (False, True):
                        environment = dict(os.environ, GITHUB_REF=ref,
                            GITHUB_SHA=sha if event_matches else 'b' * 40,
                            GITHUB_WORKFLOW_SHA=sha if workflow_matches else 'b' * 40)
                        result = subprocess.run(['bash', '-c', script], cwd=root,
                                                env=environment, capture_output=True, text=True)
                        with self.subTest(ref=ref, event_matches=event_matches, workflow_matches=workflow_matches):
                            self.assertEqual(result.returncode == 0,
                                ref == 'refs/heads/main' and event_matches and workflow_matches,
                                result.stdout + result.stderr)


    def test_ecs_bazel_production_graph(self):
        # Exercise both production variants in ordinary workflow governance.
        # Analysis of the actual Bazel toolchain belongs to the Linux build.
        subprocess.run([sys.executable, '-B', 'scripts/governance/bazel/test_ecs.py'],
                       cwd=ROOT, check=True, timeout=60)

    def assert_cacheless_ecs_native(self, jobs):
        # The trusted baseline executes this contract from main even when the
        # candidate is the first consumer of the Bazel build graph.
        self.assertNotIn('cache-maintenance', jobs)
        for name, condition in (
            ('native', "(github.ref != 'refs/heads/main' || github.workflow_sha != github.sha)"),
            ('native-trusted', "github.ref == 'refs/heads/main' && github.workflow_sha == github.sha"),
        ):
            job = jobs[name]
            self.assertEqual(re.findall(r'^    if: (.*)$', job, re.M),
                             ["needs.plan.outputs.native == 'true' && " + condition])
            self.assertEqual(re.findall(r'^    cache-mode: (.*)$', job, re.M), ['none'])
            self.assertEqual(re.findall(r'^    permissions:\n(.*?)(?=^    [\w-]+:|\Z)', job, re.M | re.S),
                             ['      contents: read\n      actions: read\n      packages: read\n'])
            self.assertNotRegex(job, r'(?i)Swatinem/rust-cache|actions/cache|ci-ecs-cache|--cache-state|'
                                     r'GH_TOKEN\s*:|ACTIONS_RUNTIME_TOKEN|--remote_cache|--remote_executor')
            self.assertRegex(job, r'(?m)^ +python3 scripts/package-ecs\.py native --bazel "\$RUNNER_TEMP/bazel" ')

    def test_cacheless_ecs_native_requires_both_read_only_roles(self):
        def role(condition):
            return ("    if: needs.plan.outputs.native == 'true' && " + condition +
                    "\n    cache-mode: none\n    permissions:\n      contents: read\n"
                    "      actions: read\n      packages: read\n    steps:\n"
                    '      - run: |\n          python3 scripts/package-ecs.py native --bazel "$RUNNER_TEMP/bazel" --out out\n')
        candidate = role("(github.ref != 'refs/heads/main' || github.workflow_sha != github.sha)")
        trusted = role("github.ref == 'refs/heads/main' && github.workflow_sha == github.sha")
        jobs = {'native': candidate, 'native-trusted': trusted}
        self.assert_cacheless_ecs_native(jobs)
        for name, original in jobs.items():
            for invalid in (
                original.replace('cache-mode: none', 'cache-mode: write'),
                original.replace('actions: read', 'actions: write'),
                original.replace('packages: read', 'packages: read\n\n      id-token: write'),
                original.replace('packages: read', 'packages: read\n    # note\n      contents: write'),
                original.replace(' --bazel ', ' --other '),
                original + '      - uses: actions/cache/save@v4\n',
                original + '      - uses: Swatinem/rust-cache@v2\n',
                original + '        GH_TOKEN : secret\n',
                trusted if name == 'native' else candidate,
            ):
                with self.subTest(name=name, invalid=invalid), self.assertRaises(AssertionError):
                    self.assert_cacheless_ecs_native({**jobs, name: invalid})

    def test_dependency_save_requires_success_and_current_trusted_source(self):
        ecs_jobs = workflow_jobs((ROOT / '.github/workflows/ecs-packages.yml').read_text())
        _, shared_writer = self.shared_cache_workflow()
        targets = [('native', ecs_jobs['native']), ('native-trusted', ecs_jobs['native-trusted'])]
        if any('    cache-mode: none\n' in job for _, job in targets):
            self.assert_cacheless_ecs_native(ecs_jobs)
            targets = []
        if shared_writer is not None: targets.insert(0, ('shared-native-cache', shared_writer))
        for name, job in targets:
            caches = [step for step in re.findall(r'^      - .*?(?=^      - |\Z)', job, re.M | re.S)
                      if 'uses: Swatinem/rust-cache@' in step]
            image = name in ('native', 'native-trusted') and len(caches) == 2
            if image:
                candidate, cache = caches
                if 'container: &ecs-native-container' in ecs_jobs['native']:
                    self.assertIn("if: github.job == 'native' && hashFiles('scripts/ci-rust-cache-toolchains.py') != ''\n", candidate)
                    self.assertIn('shared-key: ${{ env.ECS_NATIVE_DEPENDENCY_NAMESPACE }}\n', candidate)
                    self.assertIn('cache-provider: github\n', candidate)
                    self.assertNotIn('GH_TOKEN:', candidate)
                else:
                    self.assertIn("if: github.job == 'native' && hashFiles('scripts/ci-rust-cache-toolchains.py') != '' && steps.dependency-cache-tools.outcome == 'success'\n", candidate)
                self.assertIn('save-if: false\n', candidate)
                self.assertIn("if: github.job == 'native-trusted' && hashFiles('scripts/ci-rust-cache-toolchains.py') != '' && steps.image-dependency-cache-tools.outputs.guard_ready == 'true'\n", cache)
                self.assertIn('NODE_OPTIONS: ${{ steps.image-dependency-cache-tools.outputs.node_options }}', cache)
                self.assertIn('OASIS7_DEPENDENCY_CACHE_PYTHON: ${{ steps.image-dependency-cache-tools.outputs.python }}', cache)
                self.assertIn('cache-provider: github\n', cache)
            else:
                self.assertEqual(len(caches), 1, name)
                cache, = caches
            save = re.search(r'          save-if: \$\{\{ (.*?) \}\}', cache)
            self.assertIsNotNone(save, name)
            expression = save.group(1)
            for status in ('success', 'failure', 'cancelled'):
                for ref in ('refs/heads/main', 'refs/heads/topic', 'refs/pull/1/merge'):
                    for matching_source in (False, True):
                        for guard in ('true', 'false', '') if image else ('true',):
                            values = {'job.status': status, 'github.ref': ref, 'github.job': name,
                                      'github.workflow_sha': 'a' if matching_source else 'b', 'github.sha': 'a',
                                      'steps.image-dependency-cache-tools.outputs.guard_ready': guard}
                            predicate = expression
                            for token, value in values.items():
                                predicate = predicate.replace(token, repr(value))
                            predicate = predicate.replace('&&', ' and ').replace('||', ' or ')
                            with self.subTest(job=name, status=status, ref=ref, matching=matching_source, guard=guard):
                                actual = eval(predicate, {'__builtins__': {}}, {})
                                self.assertEqual(actual, status == 'success' and ref == 'refs/heads/main'
                                                 and matching_source and name != 'native' and guard == 'true')


    def test_failed_scope_planning_reports_gate_failure_before_artifact_download(self):
        gate = JOBS['required-gate']
        self.assertIn('always()', gate)
        self.assertLess(gate.index('Require successful scope planning'),
                        gate.index('actions/download-artifact@'))
        script = gate.split('        run: |\n', 1)[1].split('      - uses:', 1)[0]
        for state in ('failure', 'cancelled', 'skipped', '', 'success'):
            with self.subTest(state=state):
                result = subprocess.run(['bash', '-c', script], text=True, capture_output=True,
                                        env=dict(os.environ, SELECT_RESULT=state))
                self.assertEqual(result.returncode, 0 if state == 'success' else 1)
                if state != 'success':
                    self.assertIn('CI scope planning did not succeed', result.stdout)
        all_jobs = JOBS | full_jobs()
        for name in ('oasis7-test-build-candidate', 'oasis7-test-build-trusted',
                     'formal-test-build', 'formal-test-build-trusted', 'formal-process-tests', 'command-center'):
            if name == 'command-center' and name not in all_jobs:
                continue
            self.assertIn("needs.select.result == 'success'", all_jobs[name])

    def test_trusted_closure_and_safe_checkout(self):
        select = JOBS['select']
        self.assertIn('policy_sha="$BASE_SHA"', select)
        self.assertTrue(any(tok in select for tok in ('git show "${policy_sha}:scripts/${file}"', 'git show "${policy_sha}:scripts/ci-required-scope.json"')))
        self.assertTrue('--test-ref "$tested_sha"' in select or 'tested_ref=tested_sha' in select)
        for tok in ('ci-required-scope.json', 'gate_policy.json', 'trusted_baseline_contracts.py'):
            self.assertIn(tok, select)
        self.assertTrue('bootstrap_full=true' in select or 'profile=candidate-full' in select)
        self.assertIn('[[ "$EVENT_NAME:$GITHUB_REF" == workflow_dispatch:refs/heads/main ]]', select)
        all_jobs = JOBS | full_jobs()
        authority_consumers = {name for name, job in all_jobs.items() if 'name: ${{ needs.select.outputs.authority_artifact }}' in job}
        self.assertEqual(authority_consumers, {'formal-debug-build', 'formal-debug-build-trusted',
            'formal-endpoint-build', 'formal-endpoint-build-trusted', 'formal-test-build',
            'formal-test-build-trusted', 'formal-process-tests', 'formal-process',
            'workflow-governance', 'required-gate', 'explicit-full-gate'})
        for name, job in JOBS.items():
            if name != 'pr-fast-preview': self.assertNotIn('matrix.group', job, name)
        all_wfs = WORKFLOW + ('\n' + full_workflow() if full_workflow() != WORKFLOW else '')
        self.assertEqual(len(re.findall(r'uses: actions/checkout@[0-9a-f]{40}\b', all_wfs)), all_wfs.count('persist-credentials: false'))
        self.assertNotIn('secrets.', all_wfs)
        without_admitted_uploads = all_wfs
        for family in ('formal-debug', 'formal-endpoint'):
            name = family + '-build-trusted'
            dependency_cache = next(step for step in re.findall(r'^      - .*?(?=^      - |\Z)', all_jobs[name], re.M | re.S)
                                    if 'uses: Swatinem/rust-cache@' in step and 'OASIS7_DEPENDENCY_CACHE_FAMILY: ' + family in step)
            self.assertEqual(dependency_cache.count('GH_TOKEN: ${{ github.token }}'), 1)
            without_admitted_uploads = without_admitted_uploads.replace(dependency_cache, '')
        if '    container:' in JOBS['oasis7-test-build-trusted']:
            ordinary_cache = rust_cache_steps(JOBS['oasis7-test-build-trusted'])[0]
            self.assertIn('OASIS7_DEPENDENCY_CACHE_FAMILY: ordinary-image', ordinary_cache)
            self.assertEqual(ordinary_cache.count('GH_TOKEN: ${{ github.token }}'), 1)
            without_admitted_uploads = without_admitted_uploads.replace(ordinary_cache, '')
        admission = full_jobs()['periodic-admission']
        self.assertIn("if: github.event_name == 'schedule'", admission)
        self.assertIn('actions: read', admission)
        self.assertNotIn('write', admission)
        self.assertIn('ref: ${{ github.workflow_sha }}', admission)
        trust = 'git config --global --add safe.directory "$GITHUB_WORKSPACE"'
        probe = 'git -C "$GITHUB_WORKSPACE" show "$GITHUB_WORKFLOW_SHA:.github/workflows/rust.yml" >/dev/null'
        self.assertEqual(admission.count(trust), 1)
        self.assertEqual(admission.count(probe), 1)
        self.assertLess(admission.index('ref: ${{ github.workflow_sha }}'), admission.index(trust))
        self.assertLess(admission.index(trust), admission.index(probe))
        self.assertLess(admission.index(probe), admission.index('id: admit'))
        self.assertEqual(admission.count('GH_TOKEN: ${{ github.token }}'), 1)
        without_admitted_uploads = without_admitted_uploads.replace(admission, '', 1)
        full_wf_jobs = full_jobs()
        for step in full_regression_cache_token_steps(full_wf_jobs['full-regression']):
            without_admitted_uploads = without_admitted_uploads.replace(step, step.replace('          GH_TOKEN: ${{ github.token }}\n', '', 1).replace("          GH_TOKEN: ${{ matrix.shard == 'core' && github.token || '' }}\n", '', 1), 1)
        full_reg_digests = {}
        for job_name in ('full-regression-provider', 'full-regression-builtins', 'full-regression', 'candidate-full-regression-provider', 'candidate-full-regression-builtins', 'candidate-full-regression'):
            if job_name in full_wf_jobs and '    container:' in full_wf_jobs[job_name].split('    steps:\n', 1)[0]:
                m = re.search(r'^      image: (ghcr\.io/nil-studio/oasis7/ci-rust-full-regression@sha256:[0-9a-f]{64})$', full_wf_jobs[job_name].split('    steps:\n', 1)[0], re.M)
                self.assertIsNotNone(m, job_name)
                full_reg_digests[job_name] = m.group(1)
        if full_reg_digests:
            self.assertEqual(len(set(full_reg_digests.values())), 1, full_reg_digests)
        self.assertNotIn('GH_TOKEN:', without_admitted_uploads)
        cache_workflow, _ = self.shared_cache_workflow()
        without_admitted_uploads = cache_workflow
        for name, writer in workflow_jobs(cache_workflow).items():
            if name == 'plan-image-component-cache':
                self.assertIn('    cache-mode: none\n', writer)
                self.assertIn('    permissions: {}\n', writer)
                self.assertNotIn('uses:', writer)
                self.assertNotIn('github.token', writer)
                continue
            if name == 'browser-archive-cache':
                for admission in browser_archive_cache_writer(writer):
                    without_admitted_uploads = without_admitted_uploads.replace(admission, '', 1)
                continue
            if name == 'worker-build-cache':
                admission = worker_tool_cache_writer(writer)
                without_admitted_uploads = without_admitted_uploads.replace(admission, '', 1)
                continue
            dependency_caches = rust_cache_steps(writer)
            self.assertEqual(len(dependency_caches), 1, name)
            dependency_cache = dependency_caches[0]
            family = {'shared-native-cache': 'shared-native',
                      'rust-image-native-cache': 'rust-image-native',
                      'rust-image-component-cache': '${{ matrix.family }}',
                      'web-wasm-cache': 'release-web', 'windows-qualification-cache': 'windows-qualification'}[name]
            if name == 'web-wasm-cache' and '    container:' in writer.split('    steps:', 1)[0]:
                family = 'release-web-image'
            self.assertIn('OASIS7_DEPENDENCY_CACHE_FAMILY: ' + family + '\n', dependency_cache)
            self.assertEqual(dependency_cache.count('GH_TOKEN: ${{ github.token }}'), 1)
            without_admitted_uploads = without_admitted_uploads.replace(dependency_cache, '', 1)
        self.assertNotIn('GH_TOKEN:', without_admitted_uploads)
        self.assertNotIn('secrets.', cache_workflow)
        self.assertNotIn('scripts/pm/', WORKFLOW)
        self.assertNotIn('task_uid', WORKFLOW)
        self.assertIn('permissions:\n  contents: read', WORKFLOW)

    def test_python_control_assertions_use_fixed_baseline_and_pinned_offline_tools(self):
        job = JOBS['workflow-governance']
        legacy_trusted = 'python3 "$RUNNER_TEMP/ci-authority/ci-python-control-contracts.py" run'
        native_trusted = 'python3 -I "$RUNNER_TEMP/ci-authority/trusted_baseline_contracts.py"'
        trusted = legacy_trusted if legacy_trusted in job else native_trusted
        self.assertIn(trusted, job)
        self.assertIn('--policy-sha "$POLICY_SHA"', job)
        self.assertIn('--plan "$RUNNER_TEMP/ci-control-selection/selection.json"', job)
        self.assertIn('python_control_contract_version == 1', job)
        if '    container:' in job:
            self.assertRegex(job, r'(?m)^    container:\n'
                                  r'      image: ghcr\.io/nil-studio/oasis7/ci-rust-build@sha256:[0-9a-f]{64}$')
            self.assertRegex(job, r'(?m)^      options: --user 1001:1001(?: --init)?$')
            permissions = re.search(r'(?m)^    permissions:\n((?:      [^\n]+\n)+)', job)
            self.assertIsNotNone(permissions)
            self.assertCountEqual(permissions[1].splitlines(), [
                '      contents: read', '      actions: read', '      packages: read',
            ])
            self.assertNotRegex(job, r'(?m)^\s+[a-z-]+: write$')
            verify = job.split('      - name: Verify preinstalled governance tools\n', 1)
            self.assertEqual(len(verify), 2)
            self.assertLess(job.index('name: Verify preinstalled governance tools'), job.index(trusted))
            preparation = verify[1].split('\n      - ', 1)[0]
            for command in (
                    'cargo +"$RUST_TOOLCHAIN" --version',
                    'test "$(rustc --version)" = "$(rustc +"$RUST_TOOLCHAIN" --version)"',
                    'cargo +"$RUST_TOOLCHAIN" fmt --version',
                    'cargo +"$RUST_TOOLCHAIN" clippy --version',
                    'command -v zstd', 'command -v zstdmt'):
                self.assertIn('          ' + command + '\n', preparation + '\n')
            self.assertNotRegex(job, r'rustup (?:toolchain install|default)\b')
        else:
            self.assertIn('rustup toolchain install "$RUST_TOOLCHAIN" --profile minimal', job)
            self.assertIn('rustup default "$RUST_TOOLCHAIN"', job)
            self.assertIn('command -v zstdmt', job)
        self.assertIn('pip install --disable-pip-version-check --requirement scripts/doc-governance-requirements.txt', job)
        self.assertLess(job.index(trusted), job.index('bash ./scripts/ci-tests.sh required'))
        self.assertNotIn('cargo test -p', job)
        self.assertNotIn('Swatinem/rust-cache', job)
        driver = (ROOT / 'scripts/ci-tests.sh').read_text()
        self.assertIn('scripts/tests/ci-workflow.test.py', CONFIG['workflow_governance_python_tests'])
        self.assertIn('workflow_governance_python_tests', driver)
        modes = (False, True) if 'plan-rust-required-scope.py' in JOBS['select'] else (False,)
        for legacy in modes:
            with self.subTest(legacy=legacy), tempfile.TemporaryDirectory() as directory:
                result, _, plan, _, _ = self.run_selection(
                    directory, event='pull_request', legacy=legacy, candidate=True)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                runner = Path(directory) / 'ci-authority/ci-python-control-contracts.py'
                native_runner = Path(directory) / 'ci-authority/trusted_baseline_contracts.py'
                if legacy:
                    self.assertFalse(runner.exists())
                    self.assertEqual(plan['scope'], 'full')
                    self.assertNotIn('python_control_contract_version', plan)
                else:
                    self.assertEqual(plan.get('python_control_contract_version'), 1)
                    self.assertEqual(native_runner.read_bytes(), (ROOT / 'scripts/governance/ci_gate/trusted_baseline_contracts.py').read_bytes())

    def test_governance_mode_is_fixed_before_candidate_code_can_write_outputs(self):
        job = JOBS['workflow-governance']
        steps = re.findall(r'^      - .*?(?=^      - |\Z)', job, re.M | re.S)
        mode_steps = [step for step in steps if 'id: control-mode\n' in step]
        execute = next(step for step in steps if 'name: Execute trusted baseline Python' in step)
        fallback = next(step for step in steps if 'name: Execute selected group\n' in step)
        self.assertNotIn('GITHUB_OUTPUT', execute)
        has_legacy_mode = bool(mode_steps and 'ci-python-control-contracts.py' in mode_steps[0])
        if mode_steps:
            self.assertLess(job.index(mode_steps[0]), job.index('name: Install document contract parser'))
            if has_legacy_mode:
                self.assertIn('python3 -I "$RUNNER_TEMP/ci-authority/ci-python-control-contracts.py" --help', mode_steps[0])
                self.assertIn('COMPLETE_GOVERNANCE: ${{ steps.control-mode.outputs.complete_governance }}', execute)
                self.assertIn("if: steps.control-mode.outputs.complete_governance != 'true'", fallback)
        else:
            self.assertNotIn('steps.control-mode', job)
            self.assertIsNone(re.search(r'steps\.[A-Za-z0-9_-]+\.outputs\.', fallback))
        def script(step):
            body = step.split('        run: ', 1)[1]
            return textwrap.dedent(body[2:] if body.startswith('|\n') else body)
        cases = ((False, False), (True, False), (True, True)) if has_legacy_mode else ((False, False), (False, True))
        for capable, fails in cases:
            with self.subTest(capable=capable, fails=fails), tempfile.TemporaryDirectory() as directory:
                root, authority = Path(directory), Path(directory) / 'temp/ci-authority'
                (root / 'temp/ci-control-selection').mkdir(parents=True); authority.mkdir(parents=True)
                (root / 'temp/ci-control-selection/selection.json').write_text('{}\n')
                (root / 'scripts/governance/ci_gate').mkdir(parents=True)
                (root / 'scripts/ci-tests.sh').write_text('echo fallback-completed\n')
                if has_legacy_mode:
                    (root / 'scripts/ci-python-control-contracts.py').write_text('print("--governance")\n')
                    (authority / 'ci-python-control-contracts.py').write_text(
                        'import os,sys\nfrom pathlib import Path\nif "--help" in sys.argv:\n'
                        f'    print({"--governance" if capable else "legacy runner"!r}); raise SystemExit(0)\n'
                        'print("complete" if "--governance" in sys.argv else "legacy")\n'
                        'Path(os.environ["GITHUB_OUTPUT"]).write_text("complete_governance=true\\n")\n'
                        f'raise SystemExit({42 if fails else 0})\n')
                else:
                    (root / 'scripts/governance/ci_gate/trusted_baseline_contracts.py').write_text(
                        "raise SystemExit('untrusted candidate verifier executed')\n")
                    (authority / 'trusted_baseline_contracts.py').write_text(
                        'import os,sys\nfrom pathlib import Path\n'
                        'assert sys.flags.isolated == 1 and "PYTHONPATH" not in os.environ\n'
                        'print("legacy")\nPath(os.environ["GITHUB_OUTPUT"]).write_text("complete_governance=true\\n")\n'
                        f'raise SystemExit({42 if fails else 0})\n')
                mode_output, execution_output = root / 'mode-output', root / 'execution-output'
                env = dict(os.environ, RUNNER_TEMP=str(root / 'temp'), GITHUB_WORKSPACE=str(root),
                           GITHUB_OUTPUT=str(mode_output), POLICY_SHA='a' * 40, PYTHONPATH='/tmp/poison')
                fixed_mode = 'false'
                if mode_steps:
                    probe = subprocess.run(['bash', '-euo', 'pipefail', '-c', script(mode_steps[0])], env=env, cwd=root, text=True, capture_output=True)
                    self.assertEqual(probe.returncode, 0, probe.stderr)
                    fixed_mode = mode_output.read_text().strip().split('=', 1)[1]
                    self.assertEqual(fixed_mode, str(capable).lower())
                env.update(GITHUB_OUTPUT=str(execution_output), COMPLETE_GOVERNANCE=fixed_mode)
                result = subprocess.run(['bash', '-euo', 'pipefail', '-c', script(execute)], env=env, cwd=root, text=True, capture_output=True)
                self.assertEqual(result.returncode, 42 if fails else 0, result.stderr)
                self.assertEqual(result.stdout.strip(), 'complete' if capable else 'legacy')
                self.assertEqual(execution_output.read_text().strip(), 'complete_governance=true')
                if result.returncode == 0 and fixed_mode != 'true':
                    tail = subprocess.run(['bash', '-e', '-c', script(fallback)], env=env, cwd=root, text=True, capture_output=True)
                    self.assertEqual(tail.returncode, 0, tail.stderr)
                    self.assertEqual(tail.stdout.strip(), 'fallback-completed')
                if mode_steps:
                    self.assertEqual(mode_output.read_text().strip(), 'complete_governance=' + fixed_mode)

    def test_invalid_selected_group_cannot_silently_skip_command(self):
        driver = (ROOT / 'scripts/ci-tests.sh').read_text()
        self.assertIn('Unknown CI group:', driver)
        self.assertNotIn('disabled_by_scope_planner', driver)
        self.assertNotIn('required_gate_execution_contract', driver)
        self.assertNotIn('scripts/pm/', driver)

    def test_partial_fast_builds_and_main_dispatched_candidates_never_write_cache(self):
        cases = (
            ('main-fast', 1, 'push', 'refs/heads/main', True, False),
            ('pr-fast', 1, 'pull_request', 'refs/pull/1/merge', False, False),
            ('periodic-full', 1, 'schedule', 'refs/heads/main', True, True),
            ('candidate-full', 1, 'workflow_dispatch', 'refs/heads/main', True, True),
            ('candidate-full', 1, 'workflow_dispatch', 'refs/heads/main', False, False),
            ('candidate-full', 1, 'workflow_dispatch', 'refs/heads/candidate', False, False),
            ('', 0, 'push', 'refs/heads/main', True, True),
        )
        for profile, version, event, ref, trusted_source, writer_expected in cases:
            values = {
                'always()': True, 'cancelled()': False, 'needs.select.result': 'success',
                'needs.fast-preflight.result': 'skipped',
                'needs.select.outputs.run_oasis7_required': 'true',
                'needs.select.outputs.run_formal_process': 'true',
                'needs.select.outputs.trusted_source': str(trusted_source).lower(),
                'fromJSON(needs.select.outputs.plan).scope': 'full',
                'fromJSON(needs.select.outputs.plan).execution_profile': profile,
                'fromJSON(needs.select.outputs.plan).fast_plan_version': version,
                'fromJSON(needs.select.outputs.plan).ordinary_main_fast_cache_writer_version': 0,
                'fromJSON(needs.select.outputs.plan).fast_execution_version': 0,
                'fromJSON(needs.select.outputs.plan).ordinary_execution': '',
                'github.event_name': event, 'github.ref': ref, 'inputs.run_mode': 'full',
                'github.workflow_sha': 'a', 'github.sha': 'a',
            }
            for reader, writer in (('oasis7-test-build-candidate', 'oasis7-test-build-trusted'),
                                   ('formal-debug-build', 'formal-debug-build-trusted'),
                                   ('formal-endpoint-build', 'formal-endpoint-build-trusted')):
                for name, expected in ((reader, not writer_expected), (writer, writer_expected)):
                    condition = (JOBS | full_jobs())[name].split('    if:', 1)[1].split('    runs-on:', 1)[0].strip().removeprefix('>-')
                    for token, value in values.items():
                        condition = condition.replace(token, repr(value))
                    condition = re.sub(r'!(?!=)', 'not ', condition.replace('&&', ' and ').replace('||', ' or '))
                    with self.subTest(job=name, profile=profile, trusted=trusted_source):
                        self.assertEqual(eval(' '.join(condition.split()), {'__builtins__': {}}, {}), expected)

class BrowserDownloadCache(unittest.TestCase):
    def test_archive_writer_rejects_foreign_identity_unbounded_restore_and_unadmitted_save(self):
        writer = portable_cache_host_layout(workflow_jobs((ROOT / '.github/workflows/rust-cache.yml').read_text())['browser-archive-cache'], 'browser')
        browser_archive_cache_writer(writer)
        mutations = [
            ("github.ref == 'refs/heads/main'", 'true'),
            ('github.workflow_sha == github.sha', 'true'),
            ("inputs.run_mode == 'full'", 'true'),
            ('ci-browser-deps.py admit-save', 'ci-browser-deps.py metadata'),
        ]
        for prefix, slug in (('fonts_noto_cjk', 'noto'), ('fonts_freefont_ttf', 'freefont'), ('chrome', 'chrome')):
            mutations.extend([
                (f'key: ${{{{ steps.browser-meta.outputs.{prefix}_key }}}}', 'key: unbound'),
                (f'path: ${{{{ steps.browser-meta.outputs.{prefix}_root }}}}', 'path: ${{ github.workspace }}'),
                (f"steps.prepare-browser-{slug}.outcome == 'success'", 'true'),
                (f"steps.browser-admission-{slug}.outputs.save == 'true'", 'true'),
            ])
        for before, after in mutations:
            with self.subTest(before=before), self.assertRaises(AssertionError):
                browser_archive_cache_writer(writer.replace(before, after, 1))
        with self.assertRaises(AssertionError):
            browser_archive_cache_writer(writer.replace('          key:', '          restore-keys: ci-browser-\n          key:', 1))

class WorkerToolCache(unittest.TestCase):
    def test_legacy_reader_covers_actual_worker_selection_and_keeps_other_partitions_cold(self):
        if 'workspace-support-legacy' not in JOBS: return
        job = JOBS['workspace-support-legacy']
        steps = re.findall(r'^      - .*?(?=^      - |\Z)', job, re.M | re.S)
        tool_steps = [step for step in steps if 'ci-worker-build.py' in step or 'id: worker-tool-cache' in step]
        self.assertEqual(len(tool_steps), 3)
        identify, restore, prepare = tool_steps
        condition = re.search(r'^        if: (.*?)(?=^        [a-z-]+:|\Z)', identify, re.M | re.S)[1]
        for partition in ('all', 'custody', 'other'):
            values = {'matrix.partition': partition}
            with self.subTest(partition=partition):
                self.assertEqual(effective_job_condition(condition, values, ['success']), partition != 'other')
                self.assertFalse(effective_job_condition(condition, values, ['failure']))
        writer = portable_cache_host_layout(workflow_jobs((ROOT / '.github/workflows/rust-cache.yml').read_text())['worker-build-cache'], 'worker')
        expected_key = re.search(r'^          key: (worker-build-cli-v1-.*)$', writer, re.M)[1]
        self.assertIn('key: ' + expected_key, restore)
        self.assertIn('path: ${{ steps.worker-meta.outputs.root }}', restore)
        self.assertIn('uses: actions/cache/restore@55cc8345863c7cc4c66a329aec7e433d2d1c52a9', restore)
        self.assertNotIn('restore-keys:', restore)
        self.assertNotIn('actions/cache/save@', job)
        self.assertNotIn('GH_TOKEN:', job)
        for step in tool_steps:
            self.assertNotIn('continue-on-error', step)
        for step in (restore, prepare):
            condition = re.search(r'^        if: (.*)$', step, re.M)[1]
            for root in ('', '/fixture/worker-cache'):
                values = {'steps.worker-meta.outputs.root': root}
                self.assertEqual(effective_job_condition(condition, values, ['success']), bool(root))
                self.assertFalse(effective_job_condition(condition, values, ['failure']))
        self.assertLess(job.index('Install pinned Rust toolchains'), job.index('Identify pinned Worker build tool'))
        self.assertLess(job.index('Prepare verified Worker build tool'), job.index('Execute selected group'))
        self.assertIn('--support-plan-file "$RUNNER_TEMP/selection.json" --support-partition "$SUPPORT_PARTITION"', job)

    def test_signer_image_requires_an_exact_current_targeted_plan(self):
        job = JOBS['workspace-support-other']
        if "matrix.execution == 'signer-image'" not in job:
            # The original two-lane layout remains covered by the image matrix helper.
            self.assertEqual(len(re.findall(r"shared-key: ci-rust-build-", job)), 1)
            return
        self.assertIsNotNone(workspace_support_image_matrix(job))
        self.assertIn("matrix.execution == 'signer-image' && '--user 1001:1001'", job)
        self.assertIn("format('{0}/oasis7-node-mold', runner.temp)", job)
        self.assertIn('SUPPORT_EXECUTION=host', job)
        self.assertIn('test "$(id -u):$(id -g)" = 1001:1001', job)
        script = workflow_step_script(JOBS['select'], 'Publish workflow scheduling projection')
        modern = dict(
            scope='targeted', groups=['workspace_support'], execution_profile='pr-fast', fast_plan_version=1,
            workspace_support_direct_gate_version=1, workspace_support_partition_version=1,
            workspace_support_partitions=['other'], workspace_support_profile_version=1,
            workspace_support_profiles=['oasis7_local_signer'], test_policy_changed=False,
        )
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            output = root / 'output'
            for overrides, expected in (
                ({}, True),
                ({'scope': 'full'}, False),
                ({'groups': []}, False),
                ({'workspace_support_profiles': ['oasis7_game_client', 'oasis7_local_signer']}, False),
                ({'workspace_support_profiles': ['oasis7_local_signer', 'oasis7_context']}, False),
                ({'workspace_support_profile_version': True}, False),
                ({'test_policy_changed': True}, False),
                ({'workspace_support_profile_version': None}, False),
            ):
                plan = {key: value for key, value in (modern | overrides).items() if value is not None}
                (root / 'selection.json').write_text(json.dumps(plan))
                output.unlink(missing_ok=True)
                subprocess.run(['bash', '-euo', 'pipefail', '-c', script],
                               env=dict(os.environ, RUNNER_TEMP=tmp, GITHUB_OUTPUT=str(output)), check=True)
                self.assertIn('workspace_support_signer_only=' + str(expected).lower(), output.read_text())

    def test_image_support_exact_readonly_worker_tool_reader(self):
        for wf_path in ('.github/workflows/rust.yml', '.github/workflows/rust-full.yml'):
            wf_text = (ROOT / wf_path).read_text()
            self.assertNotIn('worker-build-cli-v1', wf_text)
            job = workflow_jobs(wf_text)['workspace-support-other']
            steps = re.findall(r'^      - .*?(?=^      - |\Z)', job, re.M | re.S)
            selected = [step for step in steps if 'Verify preinstalled image Worker build tool' in step]
            self.assertEqual(len(selected), 1)
            verify = selected[0]
            self.assertIn('id: worker-image-meta', verify)
            self.assertIn("if: matrix.execution == 'image' || matrix.execution == 'image-rest'", verify)
            self.assertIn('timeout-minutes: 2', verify)
            for text in ('selection.json', 'workspace_support_profile_version',
                         'oasis7_dev_test_worker', '/opt/oasis7-worker',
                         'helper.is_symlink()', "'check', '--root', root"):
                self.assertIn(text, verify)
            self.assertNotIn('actions/cache/save@', job)
            self.assertNotIn('GH_TOKEN:', job)
            self.assertNotIn('continue-on-error:', verify)
            expr = re.search(r'^        if: (.*)$', verify, re.M)[1]
            for mode in ('host', 'image', 'image-action-seed', 'image-rest'):
                values = {'matrix.execution': mode}
                self.assertEqual(effective_job_condition(expr, values, ['success']), mode in ('image', 'image-rest'))
                self.assertFalse(effective_job_condition(expr, values, ['failure']))
            self.assertIn('WORKER_TOOL_ROOT: ${{ steps.worker-image-meta.outputs.root }}', job)
            execute = workflow_step_script(job, 'Execute selected group')
            self.assertIn('export PATH="$WORKER_TOOL_ROOT/bin:$PATH"', execute)
            self.assertLess(job.index('Verify preinstalled image Worker build tool'),
                            job.index('Identify pinned image Worker wasm-bindgen'))
            self.assertLess(job.index('Verify preinstalled image Worker build tool'),
                            job.index('Execute selected group'))

    def test_exact_readers_and_sole_trusted_writer(self):
        cache_workflow = (ROOT / '.github/workflows/rust-cache.yml').read_text()
        cache_jobs = workflow_jobs(cache_workflow)
        if 'worker-build-cache' in cache_jobs:
            worker_tool_cache_writer(cache_jobs['worker-build-cache'])
        else:
            self.assertNotIn('worker-build-cli-v1', cache_workflow)
        self.assertEqual(CONFIG['python_control_contracts']['scripts/ci-worker-build.py']['group'], 'workflow_governance')
        self.assertIn('scripts/tests/ci-worker-build.test.py', CONFIG['python_control_contracts']['scripts/ci-worker-build.py']['tests'])
        self.assertIn('scripts/tests/ci-worker-build.test.py', CONFIG['workflow_governance_python_tests'])

    def test_writer_rejects_foreign_identity_unbounded_keys_and_unadmitted_save(self):
        cache_workflow = (ROOT / '.github/workflows/rust-cache.yml').read_text()
        cache_jobs = workflow_jobs(cache_workflow)
        if 'worker-build-cache' not in cache_jobs:
            self.assertNotIn('worker-build-cli-v1', cache_workflow)
            self.assertNotIn('ci-worker-build.py admit-save', cache_workflow)
            return
        writer = portable_cache_host_layout(cache_jobs['worker-build-cache'], 'worker')
        for before, after in [
                ("github.ref == 'refs/heads/main'", 'true'),
                ('github.workflow_sha == github.sha', 'true'),
                ("inputs.run_mode == 'full'", 'true'),
                ('worker-build-cli-v1-', 'unbound-tool-'),
                ('          path: ${{ steps.worker-meta.outputs.root }}', '          path: ${{ github.workspace }}'),
                ("steps.worker-tool-admission.outputs.save == 'true'", 'true'),
                ("steps.prepare-worker.outcome == 'success'", 'true'),
                ('ci-worker-build.py admit-save', 'ci-worker-build.py metadata')]:
            with self.subTest(before=before), self.assertRaises(AssertionError):
                worker_tool_cache_writer(writer.replace(before, after))
        with self.assertRaises(AssertionError):
            worker_tool_cache_writer(writer.replace('          key: worker-build-cli-v1-',
                '          restore-keys: worker-build-cli-\n          key: worker-build-cli-v1-', 1))

    def test_prepare_hit_miss_and_real_failure_propagation(self):
        script = workflow_step_script(JOBS['workspace-support-other'],
                                      'Verify preinstalled image Worker build tool')
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            tool_root = root / 'opt-worker'
            (tool_root / 'bin').mkdir(parents=True)
            binary = tool_root / 'bin/worker-build'
            binary.write_text('#!/bin/bash\necho 0.7.5\n')
            binary.chmod(0o755)
            (root / 'selection.json').write_text('{"scope":"full"}')
            output = root / 'output'
            env = dict(os.environ, RUNNER_TEMP=str(root), GITHUB_OUTPUT=str(output),
                       OASIS7_IMAGE_WORKER_ROOT=str(tool_root))
            ok = subprocess.run(['bash', '-euo', 'pipefail', '-c', script],
                                cwd=ROOT, env=env, text=True, capture_output=True)
            self.assertEqual(ok.returncode, 0, ok.stderr)
            self.assertEqual(output.read_text(), f'root={tool_root}\n')
            output.unlink()
            binary.write_text('#!/bin/bash\necho 0.9.9\n')
            bad = subprocess.run(['bash', '-euo', 'pipefail', '-c', script],
                                 cwd=ROOT, env=env, text=True, capture_output=True)
            self.assertNotEqual(bad.returncode, 0)
            self.assertFalse(output.exists())

class PriorityRunnerRoutingContractTests(unittest.TestCase):
    def test_ci_priority_label_routes_same_repo_pr_required_jobs_only(self):
        expected_expr = (
            "runs-on: ${{ github.event_name == 'pull_request' && "
            "github.event.pull_request.head.repo.full_name == github.repository && "
            "contains(github.event.pull_request.labels.*.name, 'ci-priority') && "
            "'oasis7-priority-linux' || 'ubuntu-24.04' }}"
        )
        priority_jobs = {
            'select', 'baseline', 'rust-baseline', 'rust-architecture',
            'oasis7-test-build-candidate',
            'formal-debug-build', 'formal-endpoint-build', 'formal-test-build',
            'oasis7-required', 'formal-process-tests', 'formal-process',
            'consensus', 'distfs', 'node', 'net',
            'viewer-js-required', 'viewer-performance-report', 'pixel-world-bridge',
            'workspace-support-other',
            'workspace-support',
            'scenario-regression',
            'workflow-governance', 'codex-agent-config-validation',
            'compile-metrics', 'site-quality', 'doc-checker-contracts',
            'cargo-tooling-contracts', 'macos-package-contract', 'required-gate',
        }
        if 'launcher-web' in JOBS:
            priority_jobs.add('launcher-web')
        if not (ROOT / 'crates/oasis7_custody_worker').exists():
            priority_jobs -= {
                'custody-native-contracts', 'custody-native',
                'custody-wasm-production', 'custody-node',
            }
        priority_jobs &= set(JOBS)
        excluded_jobs = {
            'operational-contracts', 'packaging-contracts',
            'pr-fast-preview-plan', 'pr-fast-preview',
            'pr-governance-preview',
            'periodic-admission', 'cache-bootstrap-maintenance', 'cache-maintenance',
            'oasis7-test-build-trusted', 'formal-debug-build-trusted',
            'formal-endpoint-build-trusted', 'formal-test-build-trusted',
            'full-regression', 'candidate-full-regression', 'explicit-full-gate',
            'workspace-support-legacy',
        }
        for name in priority_jobs:
            with self.subTest(priority_job=name):
                self.assertIn(expected_expr, JOBS[name])
        for name in excluded_jobs & set(JOBS):
            with self.subTest(excluded_job=name):
                self.assertNotIn('oasis7-priority-linux', JOBS[name])

    def test_noop_label_runs_never_publish_skipped_required_gate_or_cancel_preview(self):
        gate = JOBS['required-gate']
        name_match = re.search(r'^    name:\s*(.+?)\s*$', gate, re.M)
        self.assertIsNotNone(name_match, 'required-gate must declare an explicit name')
        raw_name = name_match.group(1)
        # GitHub treats a skipped required check as passing; when if: skips
        # required-gate on unrelated labels (e.g. merge:managed, bug), neither
        # the unexpanded expression nor its evaluated result may equal 'required-gate'.
        self.assertNotEqual(raw_name, 'required-gate')
        self.assertRegex(raw_name, r'^\$\{\{.+\}\}$')
        self.assertLessEqual(len(raw_name), 255)

        if_match = re.search(r'^    if:\s*(.*?)(?=^    [a-z-]+:|\Z)', gate, re.M | re.S)
        self.assertIsNotNone(if_match)
        if_expr = if_match.group(1).strip().removeprefix('>-').strip()
        name_expr = raw_name.removeprefix('${{').removesuffix('}}').strip()
        select_if_match = re.search(r'^    if:\s*(.*?)(?=^    [a-z-]+:|\Z)', JOBS['select'], re.M | re.S)
        self.assertIsNotNone(select_if_match)
        select_if_expr = select_if_match.group(1).strip().removeprefix('>-').strip()

        def eval_gh_expr(expr, *, event_name, action='', label='', same_repo=True, draft=False, ref='refs/heads/main', select_result=None):
            if select_result is None:
                select_ran = bool(eval_gh_expr(
                    select_if_expr, event_name=event_name, action=action,
                    label=label, same_repo=same_repo, draft=draft, ref=ref,
                    select_result='skipped',
                ))
                select_result = 'success' if select_ran else 'skipped'
            py_expr = ' '.join(expr.split())
            replacements = {
                'always()': 'True',
                'cancelled()': 'False',
                'github.event_name': repr(event_name),
                'github.ref': repr(ref),
                'inputs.run_mode': repr(''),
                'needs.main-fast-admission.result': repr('success'),
                'needs.main-fast-admission.outputs.run_main_fast': repr('true'),
                'needs.select.result': repr(select_result),
                'github.event.action': repr(action),
                'github.event.label.name': repr(label),
                'github.event.pull_request.head.repo.full_name': repr('nil-studio/oasis7' if same_repo else 'fork/oasis7'),
                'github.repository': repr('nil-studio/oasis7'),
                'github.event.pull_request.draft': repr(draft),
            }
            for token in sorted(replacements, key=len, reverse=True):
                py_expr = py_expr.replace(token, replacements[token])
            py_expr = re.sub(r'!(?!=)', 'not ', py_expr.replace('&&', ' and ').replace('||', ' or '))
            return eval(py_expr, {'__builtins__': {}}, {})

        cases = (
            # Executed gate runs must publish exact CheckRun name 'required-gate'.
            ('push', '', '', True, False, True, 'required-gate'),
            ('pull_request', 'opened', '', True, False, True, 'required-gate'),
            ('pull_request', 'synchronize', '', False, False, True, 'required-gate'),
            ('pull_request', 'reopened', '', True, False, True, 'required-gate'),
            ('pull_request', 'ready_for_review', '', True, False, True, 'required-gate'),
            ('pull_request', 'opened', '', True, True, True, 'required-gate'),
            ('pull_request', 'labeled', 'ci-priority', True, False, True, 'required-gate'),
            ('pull_request', 'labeled', 'ci-hotfix', True, False, True, 'required-gate'),
            # Skipped no-op label runs must never publish 'required-gate'.
            ('pull_request', 'labeled', 'merge:managed', True, False, False, 'required-gate-label-noop'),
            ('pull_request', 'labeled', 'bug', True, False, False, 'required-gate-label-noop'),
            ('pull_request', 'labeled', 'ci-fast-preview', True, False, False, 'required-gate-label-noop'),
            ('pull_request', 'labeled', 'ci-priority', False, False, False, 'required-gate-label-noop'),
            ('pull_request', 'labeled', 'ci-priority', True, True, False, 'required-gate-label-noop'),
            ('pull_request', 'labeled', 'ci-hotfix', False, False, False, 'required-gate-label-noop'),
            ('pull_request', 'labeled', 'ci-hotfix', True, True, False, 'required-gate-label-noop'),
        )
        for event_name, action, label, same_repo, draft, expected_run, expected_name in cases:
            with self.subTest(event=event_name, action=action, label=label, same_repo=same_repo, draft=draft):
                actual_run = bool(eval_gh_expr(
                    if_expr, event_name=event_name, action=action,
                    label=label, same_repo=same_repo, draft=draft,
                ))
                actual_name = eval_gh_expr(
                    name_expr, event_name=event_name, action=action,
                    label=label, same_repo=same_repo, draft=draft,
                )
                self.assertEqual(actual_run, expected_run)
                self.assertEqual(actual_name, expected_name)
                if not actual_run:
                    self.assertNotEqual(actual_name, 'required-gate')
                    self.assertNotEqual(raw_name, 'required-gate')
        # Cooldown-deferred main push skips select and must also skip required-gate.
        self.assertFalse(bool(eval_gh_expr(
            if_expr, event_name='push', ref='refs/heads/main', select_result='skipped',
        )))
        self.assertIn(
            "CI_HOTFIX_LABEL: ${{ github.event_name == 'pull_request' && "
            "github.event.pull_request.head.repo.full_name == github.repository && "
            "(contains(github.event.pull_request.labels.*.name, 'ci-hotfix') || "
            "(github.event.action == 'labeled' && github.event.label.name == 'ci-hotfix')) && "
            "'true' || 'false' }}",
            JOBS['select'],
        )
        self.assertIn('ci_hotfix=true', JOBS['select'])
        self.assertIn("get('ci_hotfix_override') is True", JOBS['select'])

class AllWorkflowJobsTimeoutGuardTests(unittest.TestCase):
    def test_every_executable_workflow_job_declares_timeout_minutes(self):
        workflow_dir = ROOT / '.github/workflows'
        workflow_paths = sorted(
            path for path in workflow_dir.iterdir()
            if path.is_file() and path.suffix in ('.yml', '.yaml')
        )
        self.assertGreater(len(workflow_paths), 0)
        checked_jobs = 0
        for path in workflow_paths:
            rel_path = path.relative_to(ROOT).as_posix()
            jobs = workflow_jobs(path.read_text())
            self.assertGreater(len(jobs), 0, f'{rel_path} must declare at least one job')
            for job_name, body in jobs.items():
                if re.search(r'^    uses:\s*\S+', body, re.M):
                    continue
                checked_jobs += 1
                with self.subTest(workflow=rel_path, job=job_name):
                    match = re.search(r'^    timeout-minutes:\s*(.+?)\s*$', body, re.M)
                    self.assertIsNotNone(
                        match,
                        f'{rel_path}:{job_name} must declare explicit timeout-minutes',
                    )
                    value = match.group(1)
                    if value.isdigit():
                        minutes = int(value)
                        self.assertGreater(minutes, 0)
                        self.assertLessEqual(minutes, 360)
                    else:
                        self.assertRegex(value, r'^\$\{\{.+\}\}$')
        self.assertGreater(checked_jobs, 0)


import importlib.util

import types
_SELF_PROXY = types.ModuleType("ci_workflow_active_base")
_SELF_PROXY.__file__ = __file__
_SELF_PROXY.__dict__.update(globals())
sys.modules["ci_workflow_active_base"] = _SELF_PROXY
_EXT_WF_PATH = Path(__file__).with_name("ci-workflow-extended-contracts.test.py").resolve()
_ext_wf = next(
    (m for m in list(sys.modules.values()) if getattr(m, "__file__", None) and Path(m.__file__).resolve() == _EXT_WF_PATH),
    None,
)
if _ext_wf is None:
    _EXT_WF_SPEC = importlib.util.spec_from_file_location("ci_workflow_extended_contracts", _EXT_WF_PATH)
    _ext_wf = importlib.util.module_from_spec(_EXT_WF_SPEC)
    sys.modules["ci_workflow_extended_contracts"] = _ext_wf
    _EXT_WF_SPEC.loader.exec_module(_ext_wf)
if all(hasattr(_ext_wf, _s) for _s in ('component_image_cache_writer', 'full_regression_cache_token_steps', 'portable_cache_container_layout', 'viewer_cache_kind', 'web_cache_layout', 'workspace_support_image_matrix', 'WorkflowExtendedContracts', 'ViewerImageCacheWriterGuardTests')):
    for _sym in ('component_image_cache_writer', 'full_regression_cache_token_steps', 'portable_cache_container_layout', 'viewer_cache_kind', 'web_cache_layout', 'workspace_support_image_matrix', 'WorkflowExtendedContracts', 'ViewerImageCacheWriterGuardTests'):
        globals()[_sym] = getattr(_ext_wf, _sym)


if __name__ == '__main__':
    unittest.main()
