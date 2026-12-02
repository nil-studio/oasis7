#!/usr/bin/env python3
"""Self-contained core workflow mold setup, checkout normalization, writer identity, and governance preview contract tests (part 8)."""
import itertools
import os
from pathlib import Path
import re
import subprocess
import tempfile
import textwrap
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
RAW_WORKFLOW = (ROOT / '.github/workflows/rust.yml').read_text()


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
FULL_RAW_WORKFLOW = (ROOT / ".github/workflows/rust-full.yml").read_text() if (ROOT / ".github/workflows/rust-full.yml").is_file() else RAW_WORKFLOW
FULL_WORKFLOW = workflow_contract_view(FULL_RAW_WORKFLOW)
FULL_JOBS = workflow_jobs(FULL_WORKFLOW)
JOBS = FULL_JOBS | workflow_jobs(WORKFLOW)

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
                                           '      - name: Wait for candidate SDK reclamation\n',
                                           '      - name: Stage bounded ordinary workspace units\n',
                                           '      - name: Save bounded trusted ordinary workspace cache\n',
                                           '      - name: Confirm ordinary workspace cache\n')))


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


def validate_mold_identity_order(steps, *, trusted_image=False, portable_worker=False, release_web=False):
    action = 'uses: ./.github/actions/setup-linux-mold'
    if portable_worker:
        assert action not in steps
        action = 'run: python3 .github/actions/setup-linux-mold/setup.py --install-dir /opt/oasis7-mold/3.0.0-v1\n'
        assert steps.count(action) == 1
        guard = 'run: python3 scripts/ci-portable-cache-job.py worker\n'
        assert steps.count(guard) == 1
        assert steps.index('uses: actions/checkout@') < steps.index(guard) < steps.index(action)
    if release_web:
        assert action not in steps
        action = 'run: python3 .github/actions/setup-linux-mold/setup.py --install-dir "$RUNNER_TEMP/release-web-mold"\n'
        guard = ('run: python3 scripts/ci-release-web-image.py --preflight --image-source '
                 'd5319297d754a9c7d4de347a2ce8e1a20ba43591 --source "$GITHUB_SHA"\n')
        assert steps.count(guard) == 1
        assert steps.count(action) == 1
        assert steps.index('uses: actions/checkout@') < steps.index(guard) < steps.index(action)
    assert steps.count(action) == 1
    assert steps.index('uses: actions/checkout@') < steps.index(action)
    preflight = '          python3 scripts/ci-test-artifacts.py ordinary-image-preflight\n'
    exempt = None
    if trusted_image:
        assert steps.count(preflight) == 1
        exempt = steps.index(preflight) + preflight.index('ci-test-artifacts.py')
    for boundary in re.finditer(
            r'Swatinem/rust-cache@|actions/cache(?:/restore)?@|'
            r'ci-workspace-cache\.py|ci-ecs-cache\.py|ci-test-artifacts\.py|'
            r'portable-cache-transport|ci-worker-build\.py', steps):
        # This exact command checks cwd/source/OS, without deriving a cache or
        # artifact identity. Every actual identity operation still follows mold.
        if boundary.start() != exempt:
            assert steps.index(action) < boundary.start()


class WorkflowCorePart8(unittest.TestCase):
    def test_linux_mold_precedes_cache_identity_in_builders_warmers_and_formal_merger(self):
        # Missing one producer/merger or a warmer silently changes the cache or
        # Formal component identity even if the ordinary build itself succeeds.
        required = {
            'rust.yml': (
                'pr-governance-preview', 'packaging-contracts',
                'oasis7-test-build-candidate', 'oasis7-test-build-trusted',
                'formal-debug-build', 'formal-debug-build-trusted',
                'formal-endpoint-build', 'formal-endpoint-build-trusted',
                'formal-test-build', 'oasis7-required', 'viewer-js-required',
                'viewer-performance-report', 'launcher-web',
                'doc-checker-contracts',
            ),
            'rust-full.yml': (
                'oasis7-test-build-candidate', 'oasis7-test-build-trusted',
                'formal-debug-build', 'formal-debug-build-trusted',
                'formal-endpoint-build', 'formal-endpoint-build-trusted',
                'formal-test-build',
            ),
            'rust-cache.yml': ('worker-build-cache', 'shared-native-cache', 'web-wasm-cache',
                               'rust-image-native-cache', 'rust-image-component-cache'),
            'ecs-packages.yml': ('web', 'native', 'native-trusted'),
            'ecs-build-metrics.yml': ('build-metrics',),
            'native-cache-diagnostic.yml': ('diagnose',),
            'storage-acceptance.yml': ('build',),
        }
        action = 'uses: ./.github/actions/setup-linux-mold'
        for filename, names in required.items():
            wf_path = ROOT / '.github/workflows' / filename
            if filename in ('native-cache-diagnostic.yml', 'rust-full.yml') and not wf_path.is_file():
                continue
            jobs = workflow_jobs(wf_path.read_text())
            for name in names:
                if filename == 'rust.yml' and name in ('viewer-performance-report', 'doc-checker-contracts', 'launcher-web', 'packaging-contracts') and name not in jobs:
                    continue
                with self.subTest(workflow=filename, job=name):
                    steps = jobs[name].split('    steps:', 1)[1]
                    validate_mold_identity_order(steps, trusted_image=(
                        filename in ('rust.yml', 'rust-full.yml') and name == 'oasis7-test-build-trusted'
                        and '    container:' in jobs[name]), portable_worker=(
                        filename == 'rust-cache.yml' and name == 'worker-build-cache'
                        and '    container:' in jobs[name]), release_web=(
                        filename == 'rust-cache.yml' and name == 'web-wasm-cache'
                        and '      image: ghcr.io/nil-studio/oasis7/ci-rust-release-web@sha256:f47cf4a0ce572de9b871475aed4e38c35fc7e6e128dda93a7d96e50480e03c59\n' in jobs[name]))
                    if filename == 'rust-cache.yml' and name == 'web-wasm-cache' and '    container:' in jobs[name]:
                        mold = next(part for part in re.findall(r'^      - .*?(?=^      - |\Z)', steps, re.M | re.S)
                                    if 'setup-linux-mold/setup.py' in part)
                        guard = next(part for part in re.findall(r'^      - .*?(?=^      - |\Z)', steps, re.M | re.S)
                                     if 'ci-release-web-image.py --preflight' in part)
                        for broken in (steps.replace(mold, '') + mold,
                                       steps.replace(guard, '') + guard,
                                       steps.replace('ci-release-web-image.py --preflight', 'ci-release-web-image.py --lookup')):
                            with self.assertRaises(AssertionError):
                                validate_mold_identity_order(broken, release_web=True)

    def test_portable_worker_requires_the_exact_direct_mold_before_archive_identity(self):
        job = workflow_jobs((ROOT / '.github/workflows/rust-cache.yml').read_text())['worker-build-cache']
        steps = job.split('    steps:', 1)[1]
        validate_mold_identity_order(steps, portable_worker=True)
        action = 'run: python3 .github/actions/setup-linux-mold/setup.py --install-dir /opt/oasis7-mold/3.0.0-v1'
        for changed in (steps.replace(action, action + '-foreign'),
                        steps.replace('ci-portable-cache-job.py worker', 'ci-portable-cache-job.py browser'),
                        steps.replace(action, 'echo removed') + '\n' + action,
                        steps + '\nuses: ./.github/actions/setup-linux-mold'):
            with self.subTest(steps=changed), self.assertRaises(AssertionError):
                validate_mold_identity_order(changed, portable_worker=True)

    def test_mold_identity_order_only_exempts_exact_trusted_image_preflight(self):
        steps = ('uses: actions/checkout@pin\n'
                 '          python3 scripts/ci-test-artifacts.py ordinary-image-preflight\n'
                 'uses: ./.github/actions/setup-linux-mold\n'
                 'python3 scripts/ci-workspace-cache.py identify\n'
                 'python3 scripts/ci-test-artifacts.py build\n')
        validate_mold_identity_order(steps, trusted_image=True)
        for broken, trusted in (
                (steps, False),
                (steps.replace('ordinary-image-preflight', 'build'), True),
                (steps.replace('python3 scripts/ci-workspace-cache.py identify\n', '')
                 .replace('uses: ./.github/actions/setup-linux-mold\n',
                          'python3 scripts/ci-workspace-cache.py identify\n'
                          'uses: ./.github/actions/setup-linux-mold\n'), True),
                (steps.replace('uses: ./.github/actions/setup-linux-mold\n', '')
                 + 'uses: ./.github/actions/setup-linux-mold\n', True)):
            with self.subTest(trusted=trusted, steps=broken), self.assertRaises(AssertionError):
                validate_mold_identity_order(broken, trusted_image=trusted)

    def test_mold_checkout_reuse_rejects_skipping_a_different_source(self):
        ref = 'needs.select.outputs.tested_sha'
        tools = ("          ref: ${{ github.workflow_sha }}\n"
                 "          persist-credentials: false\n"
                 "          fetch-depth: 1\n"
                 "          sparse-checkout: ${{ (" + ref + " == '' || github.workflow_sha != " + ref
                 + ") && '.github/actions/setup-linux-mold' || '' }}\n")
        source = ("        if: ${{ " + ref + " == '' || github.workflow_sha != " + ref + " }}\n"
                  "          ref: ${{ " + ref + " }}\n"
                  "          persist-credentials: false\n")
        validate_mold_checkout_reuse(tools, '', source)
        with self.assertRaises(AssertionError):
            validate_mold_checkout_reuse(tools, '', source.replace('workflow_sha !=', 'workflow_sha =='))

    def assert_release_web_linker_checkout(self, steps, setup):
        tools_indices = [i for i, step in enumerate(steps)
                         if 'uses: actions/checkout@' in step
                         and 'ref: ${{ github.workflow_sha }}' in step]
        source_indices = [i for i, step in enumerate(steps)
                          if 'uses: actions/checkout@' in step
                          and 'ref: ${{ needs.plan.outputs.checkoutSha }}' in step]
        self.assertEqual(len(tools_indices), 1)
        self.assertEqual(len(source_indices), 1)
        tools_index, source_index = tools_indices[0], source_indices[0]
        tools, source = steps[tools_index], steps[source_index]
        self.assertLess(tools_index, setup)
        self.assertLess(setup, source_index)
        self.assertEqual(re.search(r'^        if: (.+)$', steps[setup], re.M)[1],
                         "env.RELEASE_WEB_IMAGE_COMPATIBLE != 'true'")
        self.assertIn("fetch-depth: ${{ env.RELEASE_WEB_IMAGE_COMPATIBLE == 'true' && '0' || '1' }}", tools)
        self.assertIn("sparse-checkout: ${{ env.RELEASE_WEB_IMAGE_COMPATIBLE != 'true' && '.github/actions/setup-linux-mold' || '' }}", tools)
        self.assertNotIn('sparse-checkout-cone-mode: false', tools)
        self.assertIn('persist-credentials: false', tools)
        self.assertIn('persist-credentials: false', source)
        self.assertNotIn('sparse-checkout:', source)
        preflight = next(i for i, step in enumerate(steps)
                         if 'name: Verify the fixed Release Web image from trusted workflow tools\n' in step)
        self.assertLess(tools_index, preflight)
        self.assertLess(preflight, setup)
        self.assertEqual(re.search(r'^        if: (.+)$', steps[preflight], re.M)[1],
                         "env.RELEASE_WEB_IMAGE_COMPATIBLE == 'true'")
        direct_indices = [i for i, step in enumerate(steps)
                          if 'setup-linux-mold/setup.py' in step]
        self.assertEqual(len(direct_indices), 1)
        direct = direct_indices[0]
        self.assertEqual(re.search(r'^        if: (.+)$', steps[direct], re.M)[1],
                         "env.RELEASE_WEB_IMAGE_COMPATIBLE == 'true'")
        self.assertIn('run: python3 .github/actions/setup-linux-mold/setup.py --install-dir "$RUNNER_TEMP/release-web-mold"\n', steps[direct])
        self.assertLess(preflight, direct)
        self.assertLess(direct, source_index)
        self.assertIn('--source "$EXPECTED_WORKFLOW_SHA"', steps[preflight])
        self.assertIn('EXPECTED_WORKFLOW_SHA: ${{ github.workflow_sha }}', steps[preflight])
        self.assertIn('test "$(git rev-parse HEAD)" = "$EXPECTED_SHA"', steps[source_index + 1])

    def assert_runtime_sync_linker_checkout(self, steps, setup):
        tools_indices = [i for i, step in enumerate(steps)
                         if 'uses: actions/checkout@' in step
                         and 'ref: ${{ github.workflow_sha }}' in step]
        self.assertEqual(len(tools_indices), 1)
        self.assertLess(tools_indices[0], setup)
        self.assertIn('persist-credentials: false', steps[tools_indices[0]])
        source_indices = [i for i, step in enumerate(steps)
                          if 'uses: actions/checkout@' in step
                          and 'ref: ${{ needs.plan.outputs.checkoutSha }}' in step]
        saved_indices = [i for i, step in enumerate(steps)
                         if 'name: Save executing workflow tools before the planned source checkout\n' in step]
        direct_indices = [i for i, step in enumerate(steps)
                          if 'setup-linux-mold/setup.py' in step]
        self.assertEqual(len(source_indices), 1)
        self.assertEqual(len(saved_indices), 1)
        self.assertEqual([i for i, step in enumerate(steps) if 'uses: actions/checkout@' in step],
                         tools_indices + source_indices)
        self.assertEqual(direct_indices, saved_indices)
        source_index, saved_index = source_indices[0], saved_indices[0]
        self.assertLess(setup, saved_index)
        self.assertLess(saved_index, source_index)
        self.assertIn('if: ${{ !job.container.id }}\n', steps[setup])
        saved, source = steps[saved_index], steps[source_index]
        self.assertIn("RUNTIME_SYNC_CONTAINER: ${{ job.container.id != '' }}\n", saved)
        self.assertEqual(saved.count('if [[ "$RUNTIME_SYNC_CONTAINER" == true ]]; then'), 2)
        self.assertIn('python3 .github/actions/setup-linux-mold/setup.py\n', saved)
        for name in ('package-release-runtime-sync-container.py', 'ci-test-artifacts.py',
                     'package-runtime-sync-check.sh'):
            self.assertIn('git show "${GITHUB_WORKFLOW_SHA}:scripts/' + name + '"', saved)
        self.assertIn('persist-credentials: false', source)
        self.assertNotIn('sparse-checkout:', source)
        self.assertNotIn('sparse-checkout-cone-mode: false', source)
        self.assertIn('test "$(git rev-parse HEAD)" = "$EXPECTED_SHA"', steps[source_index + 1])
        self.assertIn('EXPECTED_SHA: ${{ needs.plan.outputs.checkoutSha }}', steps[source_index + 1])

    def assert_package_runtime_linker_checkout(self, steps, setup):
        tools = [i for i, step in enumerate(steps) if 'uses: actions/checkout@' in step
                 and 'ref: ${{ github.workflow_sha }}' in step]
        source = [i for i, step in enumerate(steps) if 'uses: actions/checkout@' in step
                  and 'ref: ${{ needs.plan.outputs.checkoutSha }}' in step]
        saved = [i for i, step in enumerate(steps)
                 if 'name: Freeze the qualified package container controls\n' in step]
        self.assertEqual((len(tools), len(source), len(saved)), (1, 1, 1))
        self.assertEqual([i for i, step in enumerate(steps) if 'uses: actions/checkout@' in step], tools + source)
        self.assertLess(tools[0], setup)
        self.assertLess(setup, saved[0])
        self.assertLess(saved[0], source[0])
        self.assertIn('sparse-checkout: .github/actions/setup-linux-mold\n', steps[tools[0]])
        for index in (tools[0], source[0]):
            self.assertIn('persist-credentials: false', steps[index])
            self.assertNotIn('sparse-checkout-cone-mode: false', steps[index])
        self.assertNotIn('sparse-checkout:', steps[source[0]])
        self.assertIn('if: ${{ !job.container.id }}\n', steps[setup])
        control = steps[saved[0]]
        self.assertIn('if: job.container.id\n', control)
        self.assertIn('tools=/opt/oasis7-package-gate\n', control)
        self.assertIn('mkdir -m 700 "$tools"', control)
        self.assertIn('for name in package-release-runtime-container.py ci-test-artifacts.py ci-run-isolated-game-client-fixture.py; do', control)
        self.assertIn('git show "${GITHUB_WORKFLOW_SHA}:scripts/$name"', control)
        self.assertEqual([i for i, step in enumerate(steps) if 'setup-linux-mold/setup.py' in step], saved)
        self.assertIn('test "$(git rev-parse HEAD)" = "$EXPECTED_SHA"', steps[source[0] + 1])
        self.assertIn('EXPECTED_SHA: ${{ needs.plan.outputs.checkoutSha }}', steps[source[0] + 1])

    def test_historical_source_builds_load_mold_from_the_workflow_revision(self):
        # A historical product checkout may predate the local action entirely.
        for filename in ('rust.yml', 'release-packages.yml', 'testnet-packages.yml'):
            jobs = workflow_jobs((ROOT / '.github/workflows' / filename).read_text())
            for name, job in jobs.items():
                if 'uses: ./.github/actions/setup-linux-mold' not in job:
                    continue
                with self.subTest(workflow=filename, job=name):
                    steps = re.findall(r'^      - .*?(?=^      - |\Z)', job, re.M | re.S)
                    setup = next(i for i, step in enumerate(steps)
                                 if 'uses: ./.github/actions/setup-linux-mold' in step)
                    if (filename == 'release-packages.yml'
                            and name in ('release_gate_runtime_core', 'release_gate_runtime_support')
                            and '    container:' in job):
                        self.assert_package_runtime_linker_checkout(steps, setup)
                        source = next(step for step in steps if 'uses: actions/checkout@' in step
                                      and 'ref: ${{ needs.plan.outputs.checkoutSha }}' in step)
                        saved = next(step for step in steps if 'name: Freeze the qualified package container controls' in step)
                        for broken in (
                                [step for step in steps if step != source],
                                [step.replace('ref: ${{ needs.plan.outputs.checkoutSha }}', 'ref: ${{ github.sha }}')
                                 if step == source else step for step in steps],
                                [step for step in steps if step != saved] + [saved],
                                [step.replace('if: job.container.id\n', 'if: true\n') if step == saved else step for step in steps],
                                [step.replace('tools=/opt/oasis7-package-gate', 'tools=$RUNNER_TEMP/control')
                                 if step == saved else step for step in steps]):
                            with self.assertRaises(AssertionError):
                                self.assert_package_runtime_linker_checkout(broken, setup)
                        continue
                    if (filename == 'release-packages.yml'
                            and name == 'release_gate_web' and '    container:' in job):
                        self.assert_release_web_linker_checkout(steps, setup)
                        direct = next(step for step in steps if 'setup-linux-mold/setup.py' in step)
                        moved = [step for step in steps if step != direct] + [direct]
                        widened = [step.replace("env.RELEASE_WEB_IMAGE_COMPATIBLE == 'true'",
                                                "env.RELEASE_WEB_IMAGE_COMPATIBLE != 'true'")
                                   if step == direct else step for step in steps]
                        for broken in (moved, widened):
                            with self.assertRaises(AssertionError):
                                self.assert_release_web_linker_checkout(broken, setup)
                        continue
                    tools_index = setup - 1
                    if (filename == 'rust.yml' and name == 'oasis7-test-build-trusted'
                            and '    container:' in job):
                        self.assertIn('name: Verify trusted ordinary image and source', steps[tools_index])
                        self.assertIn('test "$(git rev-parse HEAD)" = "$GITHUB_SHA"', steps[tools_index])
                        tools_index -= 1
                    tools = steps[tools_index]
                    self.assertIn('uses: actions/checkout@', tools)
                    self.assertIn('ref: ${{ github.workflow_sha }}', tools)
                    if (filename == 'release-packages.yml'
                            and name == 'release_gate_runtime_sync' and '    container:' in job):
                        self.assertIn('sparse-checkout: .github/actions/setup-linux-mold\n', tools)
                        self.assertNotIn('sparse-checkout-cone-mode: false', tools)
                        self.assert_runtime_sync_linker_checkout(steps, setup)
                        source = next(step for step in steps if 'uses: actions/checkout@' in step
                                      and 'ref: ${{ needs.plan.outputs.checkoutSha }}' in step)
                        saved = next(step for step in steps if 'name: Save executing workflow tools' in step)
                        for broken in (
                                [step for step in steps if step != source],
                                [step.replace('ref: ${{ needs.plan.outputs.checkoutSha }}',
                                              'ref: ${{ github.sha }}') if step == source else step for step in steps],
                                [step for step in steps if step != saved] + [saved],
                                [step.replace('if [[ "$RUNTIME_SYNC_CONTAINER" == true ]]; then',
                                              'if [[ "$RUNTIME_SYNC_CONTAINER" != true ]]; then')
                                 if step == saved else step for step in steps]):
                            with self.assertRaises(AssertionError):
                                self.assert_runtime_sync_linker_checkout(broken, setup)
                        continue
                    source_index = setup + 1
                    if (filename == 'rust.yml'
                            and 'sparse-checkout: .github/actions/setup-linux-mold\n' not in tools):
                        validate_mold_checkout_reuse(tools, steps[setup], steps[source_index])
                    else:
                        self.assertIn('sparse-checkout: .github/actions/setup-linux-mold\n', tools)
                    self.assertNotIn('sparse-checkout-cone-mode: false', tools)
                    # Release Web packaging stages one immutable workflow
                    # helper before checking out an (optionally historical) product tag.
                    if filename in ('release-packages.yml', '_reusable-package-web-dist.yml') and name == 'build-web-dist':
                        stage = steps[source_index]
                        self.assertIn("name: Stage the executing workflow's Web dist builder", stage)
                        self.assertIn('WORKFLOW_TOOLS_SHA: ${{ github.workflow_sha }}', stage)
                        self.assertIn('test "$(git rev-parse HEAD)" = "$WORKFLOW_TOOLS_SHA"', stage)
                        self.assertIn('git show HEAD:scripts/package-build-web-dists.sh > "$helper"', stage)
                        self.assertIn('test -s "$helper"', stage)
                        self.assertIn('chmod 700 "$helper"', stage)
                        self.assertIn('git config --global --add safe.directory "$GITHUB_WORKSPACE"', stage)
                        self.assertLess(source_index, len(steps) - 1)
                        source_index += 1
                    self.assertIn('uses: actions/checkout@', steps[source_index])
                    if filename in ('release-packages.yml', '_reusable-package-web-dist.yml') and name == 'build-web-dist':
                        self.assertIn('persist-credentials: false', steps[source_index])
                    self.assertNotIn('sparse-checkout:', steps[source_index])
                    if 'runs-on: ${{ matrix.' in job:
                        self.assertIn("if: runner.os == 'Linux'", steps[setup - 1])
                        self.assertIn("if: runner.os == 'Linux'", steps[setup])

    def test_real_git_restores_business_files_after_sparse_linker_tools(self):
        tools = re.search(r'^      - name: Check out workflow linker setup\n.*?(?=^      - |\Z)',
                          JOBS['pr-governance-preview'], re.M | re.S).group()
        pattern = re.search(r'^          sparse-checkout: (.+)$', tools, re.M)[1]
        # The historical-source branch still checks out only the action directory.
        if pattern.startswith('${{'):
            self.assertIn("&& '.github/actions/setup-linux-mold' || ''", pattern)
            pattern = '.github/actions/setup-linux-mold'
        cone = 'sparse-checkout-cone-mode: false' not in tools
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / 'source'
            source.mkdir()

            def git(cwd, *args):
                return subprocess.run(['git', *args], cwd=cwd, text=True,
                                      capture_output=True, check=True).stdout.strip()

            git(source, 'init', '-q', '--initial-branch=main')
            git(source, 'config', 'user.name', 'CI fixture')
            git(source, 'config', 'user.email', 'fixture@example.invalid')
            git(source, 'config', 'commit.gpgSign', 'false')
            (source / 'scripts').mkdir()
            (source / 'scripts/ci-tests.sh').write_text('echo historical-source\n')
            (source / 'Cargo.toml').write_text('[workspace]\n')
            git(source, 'add', '.')
            git(source, 'commit', '-qm', 'Business source before linker action')
            historical = git(source, 'rev-parse', 'HEAD')
            action = source / '.github/actions/setup-linux-mold'
            action.mkdir(parents=True)
            (action / 'action.yml').write_text('name: fixture\n')
            (source / 'scripts/ci-tests.sh').write_text('echo current-source\n')
            git(source, 'add', '.')
            git(source, 'commit', '-qm', 'Add workflow linker tools')
            current = git(source, 'rev-parse', 'HEAD')
            for label, revision in (('current', current), ('historical', historical)):
                with self.subTest(source=label):
                    checkout = root / label
                    git(root, 'clone', '-q', '--no-checkout', str(source), str(checkout))
                    if cone:
                        git(checkout, 'sparse-checkout', 'set', pattern)
                    else:
                        git(checkout, 'config', 'core.sparseCheckout', 'true')
                        (checkout / '.git/info/sparse-checkout').write_text(pattern + '\n')
                    git(checkout, 'checkout', '--force', current)
                    self.assertTrue((checkout / '.github/actions/setup-linux-mold/action.yml').is_file())
                    self.assertFalse((checkout / 'scripts/ci-tests.sh').exists())
                    # Exact sparse-disable sequence in the pinned checkout action:
                    # non-cone common config can become active again after unset.
                    git(checkout, 'sparse-checkout', 'disable')
                    git(checkout, 'config', '--local', '--unset-all', 'extensions.worktreeConfig')
                    git(checkout, 'checkout', '--force', revision)
                    self.assertEqual((checkout / 'scripts/ci-tests.sh').read_text(), f'echo {label}-source\n')
                    self.assertTrue((checkout / 'Cargo.toml').is_file())
                    self.assertEqual(git(checkout, 'rev-parse', 'HEAD'), revision)
                    self.assertEqual(git(checkout, 'status', '--porcelain'), '')
                    self.assertEqual((checkout / '.github/actions/setup-linux-mold/action.yml').exists(),
                                     label == 'current')

    def test_step_aliases_preserve_order_and_reject_unknown_or_duplicate_definitions(self):
        workflow = '''jobs:
  reader:
    steps:
      - &prepare
        name: Prepare
        run: prepare
      - &validate
        run: validate
  writer:
    steps:
      - *prepare
      - *validate
'''
        jobs = workflow_jobs('\n' + workflow)
        self.assertEqual(jobs['reader'], jobs['writer'])
        self.assertIn('      - name: Prepare\n        run: prepare\n      - run: validate\n', jobs['writer'])
        reordered = workflow.replace('      - *prepare\n      - *validate', '      - *validate\n      - *prepare')
        self.assertNotEqual(workflow_jobs('\n' + reordered)['writer'], jobs['reader'])
        for broken in (workflow.replace('*prepare', '*missing'),
                       workflow.replace('&validate', '&prepare'),
                       workflow.replace('        run: validate\n', '')):
            with self.subTest(workflow=broken), self.assertRaises(AssertionError):
                workflow_jobs('\n' + broken)

    def test_selected_checkout_normalizes_only_the_trusted_writer_ref(self):
        reader, writer = 'oasis7-test-build-candidate', 'oasis7-test-build-trusted'
        original = JOBS[writer]
        direct = original.replace('ref: ${{ needs.select.outputs.tested_sha }}', 'ref: ${{ github.sha }}', 1)
        with patch.dict(JOBS, {writer: direct}):
            self.assertEqual(comparable_source_steps(writer).strip(), comparable_source_steps(reader).strip())
        for ref in ('${{ inputs.ref }}', '${{ needs.other.outputs.tested_sha }}',
                    '${{ github.sha || inputs.ref }}'):
            with patch.dict(JOBS, {writer: direct.replace('${{ github.sha }}', ref, 1)}):
                with self.subTest(ref=ref), self.assertRaises(AssertionError):
                    selected_source_steps(writer)
        with patch.dict(JOBS, {reader: JOBS[reader].replace('ref: ${{ needs.select.outputs.tested_sha }}',
                                                        'ref: ${{ github.sha }}', 1)}):
            with self.assertRaises(AssertionError):
                selected_source_steps(reader)
        extra_checkout = ('      - name: Another checkout\n'
                          '        uses: actions/checkout@v4\n'
                          '        with:\n          ref: ${{ inputs.ref }}\n')
        with patch.dict(JOBS, {writer: direct + extra_checkout}):
            with self.assertRaises(AssertionError):
                selected_source_steps(writer)
        for changed in (direct.replace('persist-credentials: false', 'persist-credentials: true', 1),
                        direct.replace('          fetch-depth: 0', '          path: another', 1),
                        direct.replace('          fetch-depth: 0', '          repository: another/repo', 1),
                        direct.replace('run: python3 scripts/ci-workspace-cache.py identity', 'run: false #', 1)):
            with patch.dict(JOBS, {writer: changed}):
                if 'sparse-checkout: ${{' in direct and 'run: false #' not in changed:
                    with self.assertRaises(AssertionError):
                        selected_source_steps(writer)
                else:
                    self.assertNotEqual(comparable_source_steps(writer).strip(), comparable_source_steps(reader).strip())

    def test_writer_identity_is_bound_by_the_real_selector_and_job_conditions(self):
        selection = re.search(r'^          trusted_source=false\n.*?^          fi\n',
                              JOBS['select'], re.M | re.S).group()
        script = textwrap.dedent(selection) + 'printf "%s" "$trusted_source"\n'
        for ref, workflow_sha, source_sha in itertools.product(
                ('refs/heads/main', 'refs/heads/candidate', 'refs/pull/1/merge'), ('a', 'b'), ('a', 'b')):
            result = subprocess.run(['bash', '-euo', 'pipefail', '-c', script],
                                    env=dict(os.environ, GITHUB_REF=ref, WORKFLOW_SHA=workflow_sha,
                                             GITHUB_SHA='a', source_sha=source_sha),
                                    text=True, capture_output=True, check=True)
            trusted = ref == 'refs/heads/main' and workflow_sha == source_sha == 'a'
            self.assertEqual(result.stdout, str(trusted).lower())
            for event, mode in (('push', ''), ('schedule', ''), ('workflow_dispatch', 'full'),
                                ('workflow_dispatch', 'required'), ('pull_request', '')):
                values = {
                    'needs.select.result': 'success',
                    'needs.select.outputs.source_sha': source_sha,
                    'needs.select.outputs.run_oasis7_required': 'true',
                    'needs.select.outputs.run_formal_process': 'true',
                    'needs.select.outputs.trusted_source': result.stdout,
                    'fromJSON(needs.select.outputs.plan).scope': 'full',
                    'fromJSON(needs.select.outputs.plan).execution_profile': 'periodic-full',
                    'fromJSON(needs.select.outputs.plan).fast_plan_version': 0,
                    'fromJSON(needs.select.outputs.plan).ordinary_main_fast_cache_writer_version': 0,
                    'fromJSON(needs.select.outputs.plan).fast_execution_version': 0,
                    'fromJSON(needs.select.outputs.plan).ordinary_execution': '',
                    'github.event_name': event, 'github.ref': ref, 'inputs.run_mode': mode,
                    'github.workflow_sha': workflow_sha, 'github.sha': 'a',
                }
                for name in TRUSTED_SOURCE_WRITERS:
                    condition = JOBS[name].split('    if:', 1)[1].split('    runs-on:', 1)[0]
                    allowed_event = (event == 'schedule' or (event == 'workflow_dispatch' and mode == 'full')
                                     or (event == 'push' and name != 'full-regression'))
                    with self.subTest(job=name, ref=ref, event=event, workflow=workflow_sha, source=source_sha):
                        if name == 'full-regression' and 'full-regression-provider' in JOBS:
                            for upstream in ('success', 'failure', 'cancelled', 'skipped', ''):
                                dependencies = values | {'needs.full-regression-provider.result': upstream}
                                self.assertEqual(effective_job_condition(
                                    condition, dependencies | {'needs.full-regression-builtins.result': 'success'},
                                    ['success', upstream]), trusted and allowed_event and upstream == 'success')
                                if 'full-regression-builtins' in JOBS:
                                    for builtin in ('failure', 'cancelled', 'skipped', ''):
                                        self.assertFalse(effective_job_condition(
                                            condition, dependencies | {'needs.full-regression-builtins.result': builtin},
                                            ['success', upstream, builtin]))
                        else:
                            self.assertEqual(effective_job_condition(condition, values, ['success']),
                                             trusted and allowed_event)
                for name in ('full-regression-provider', 'full-regression-builtins'):
                    if name not in JOBS:
                        continue
                    producer = JOBS[name].split('    if:', 1)[1].split('    runs-on:', 1)[0]
                    self.assertEqual(effective_job_condition(producer, values, ['success']),
                                     trusted and (event == 'schedule' or
                                                  (event == 'workflow_dispatch' and mode == 'full')))

    def test_governance_preview_is_complete_read_only_and_has_no_gate_authority(self):
        job = JOBS['pr-governance-preview']
        for required in (
                'needs: select',
                "github.event_name == 'pull_request'",
                "contains(github.event.pull_request.labels.*.name, 'ci-fast-preview')",
                'contents: read', 'persist-credentials: false', 'fetch-depth: 0',
                'ref: ${{ needs.select.outputs.tested_sha }}',
                'python3 scripts/ci-governance-preview.py',
                '--base-sha "$BASE_SHA"', '--source-sha "$ACTUAL_SOURCE_SHA"',
                '--tested-sha "$TESTED_SHA"',
                'BASE_SHA: ${{ github.event.pull_request.base.sha }}',
                'ACTUAL_SOURCE_SHA: ${{ needs.select.outputs.source_sha }}',
                'TESTED_SHA: ${{ needs.select.outputs.tested_sha }}',
                'name: governance-preview-${{ github.run_id }}-${{ github.run_attempt }}',
                'if: always()'):
            self.assertIn(required, job)
        condition = re.search(r'^    if: >-\n(.*?)^    runs-on:', job, re.M | re.S)[1]
        values = {'github.event_name': 'pull_request', 'needs.select.result': 'success',
                  'github.event.action': 'labeled', 'github.event.label.name': 'ci-fast-preview',
                  'github.event.pull_request.draft': False,
                  "contains(github.event.pull_request.labels.*.name, 'ci-fast-preview')": True}
        # select admits PRs after its periodic-only ancestor is skipped.
        ancestors = ['skipped', 'success']
        self.assertTrue(effective_job_condition(condition, values, ancestors))
        self.assertFalse(effective_job_condition(condition, values, ancestors, cancelled=True))
        for outcome in ('failure', 'cancelled', 'skipped'):
            self.assertFalse(effective_job_condition(condition, dict(values, **{'needs.select.result': outcome}), ancestors))
        self.assertFalse(effective_job_condition(condition, dict(values, **{'github.event.pull_request.draft': True}), ancestors))
        self.assertNotIn('continue-on-error', job)
        self.assertNotRegex(job, r'(?m)^\s+[a-z-]+:\s+write\s*$')
        self.assertNotIn('uses: actions/cache', job)
        self.assertNotIn('uses: Swatinem/rust-cache', job)
        self.assertNotIn('full-result', job)
        for gate in ('required-gate', 'explicit-full-gate'):
            self.assertNotIn('pr-governance-preview', JOBS[gate])
            self.assertNotIn('governance-preview-', JOBS[gate])


if __name__ == '__main__':
    unittest.main()
