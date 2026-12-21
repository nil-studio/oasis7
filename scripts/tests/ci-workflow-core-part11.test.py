#!/usr/bin/env python3
"""Self-contained core workflow ordinary delivery, governance report, heavy PR timeout, draft PR fail-closed gate, and fast-preflight/main-fast admission contract tests (part 11)."""
import importlib.util
import ast
import itertools
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import textwrap
import unittest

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
FULL_RAW_WORKFLOW = (ROOT / ".github/workflows/rust-full.yml").read_text() if (ROOT / ".github/workflows/rust-full.yml").is_file() else RAW_WORKFLOW
FULL_WORKFLOW = workflow_contract_view(FULL_RAW_WORKFLOW)
FULL_JOBS = workflow_jobs(FULL_WORKFLOW)
JOBS = FULL_JOBS | workflow_jobs(WORKFLOW)


def workflow_step_script(job, name):
    step = next(step for step in re.findall(r'^      - .*?(?=^      - |\Z)', job, re.M | re.S)
                if 'name: ' + name + '\n' in step)
    if '        run: |\n' in step:
        return textwrap.dedent(step.split('        run: |\n', 1)[1])
    return step.split('        run: ', 1)[1].splitlines()[0] + '\n'



def workspace_support_timeout_cases(job):
    """Evaluate only this job's finite budget over actual YAML and all lanes."""
    match = re.search(r'^    timeout-minutes: (\$\{\{.+?\}\})\s*$', job, re.M)
    assert match, 'support budget must declare its bounded expression'
    values = {}
    for execution, scope, changed in itertools.product(
            ('image', 'image-rest', 'image-action-seed', 'host', 'signer-image', 'signer-context-image', 'signer-protocol-image'),
            ('targeted', 'full', 'explicit-full', None), (True, False, None)):
        expr = match[1][3:-2].strip()
        for token, value in {
            'matrix.execution': execution,
            'fromJSON(needs.select.outputs.plan).scope': scope,
            'fromJSON(needs.select.outputs.plan).test_policy_changed': changed,
        }.items():
            expr = expr.replace(token, repr(value))
        expr = re.sub(r'\btrue\b', 'True', expr.replace('&&', ' and ').replace('||', ' or '))
        expr = re.sub(r'\bfalse\b', 'False', expr)
        tree = ast.parse(expr, mode='eval')
        assert all(isinstance(n, (ast.Expression, ast.BoolOp, ast.And, ast.Or,
                                  ast.Compare, ast.Eq, ast.NotEq, ast.Constant)) for n in ast.walk(tree))
        actual = eval(compile(tree, '<support-timeout>', 'eval'), {'__builtins__': {}}, {})
        expected = 60 if execution in ('image', 'image-rest') and (scope in ('full', 'explicit-full') or changed is True) else 35
        assert type(actual) is int and actual == expected, (execution, scope, changed, actual)
        values[(execution, scope, changed)] = actual
    return values

def effective_job_condition(condition, values, ancestor_results, *, cancelled=False):
    """Include Actions' implicit success() instead of evaluating only written YAML."""
    expression = condition.strip().removeprefix('>-').strip()
    if not re.search(r'\b(?:always|success|failure|cancelled)\s*\(', expression):
        expression = 'success() && (' + expression + ')'
    values = {
        'needs.fast-preflight.result': 'success',
        'needs.select.outputs.ordinary_runtime_fast_bundle_v1': 'false',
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


INLINE_RUNTIME_PR_TIMEOUT_CONTEXT = {
    'fromJSON(needs.select.outputs.plan).oasis7_required_packages': [],
    'github.event_name': 'pull_request',
    'github.event.pull_request.head.repo.full_name': 'nil-studio/oasis7',
    'github.repository': 'nil-studio/oasis7',
    'github.event.pull_request.labels.*.name': [],
    'fromJSON(needs.select.outputs.plan).execution_profile': 'pr-fast',
    'fromJSON(needs.select.outputs.plan).scope': 'targeted',
    'fromJSON(needs.select.outputs.plan).fast_execution_version': 1,
    'fromJSON(needs.select.outputs.plan).ordinary_execution': 'inline',
    'needs.select.outputs.ordinary_runtime_lib_selected': 'true',
    'fromJSON(needs.select.outputs.plan).test_policy_changed': False,
    'fromJSON(needs.select.outputs.ordinary_host_docker_partitions)': [],
    'needs.select.outputs.ordinary_deferred_wasm_fixtures': '[]',
    'matrix.partition': 'all',
}


class WorkflowCorePart11(unittest.TestCase):
    def steps(self, name):
        return re.findall(r'^      - .*?(?=^      - |\Z)', JOBS[name], re.M | re.S)

    def condition(self, step):
        return re.search(r'^        if: (.*?)(?=^        \w|\Z)', step, re.M | re.S)[1]

    def test_native_consumers_download_exactly_their_closure_and_controls_download_none(self):
        steps = [step for step in self.steps('oasis7-required')
                 if 'name: native-tests-' in step or 'name: Unpack ' in step]
        self.assertEqual(len(steps), 5)
        for delivery, inline, owner in itertools.product((None, 1, 2), (False, True),
                ('controls', 'runtime', 'component-libs', 'integrations-0', 'integrations-1', 'all', 'native-0', 'native-1', 'native-2', 'native-3')):
            if delivery is not None and (inline or owner == 'all'
                    or delivery == 1 and owner.startswith('native-')
                    or delivery == 2 and owner not in ('controls', 'native-0', 'native-1', 'native-2', 'native-3')):
                continue  # Independently rejected by the plan consumer.
            values = {'fromJSON(needs.select.outputs.plan).ordinary_artifact_delivery_version': delivery,
                      'fromJSON(needs.select.outputs.plan).fast_execution_version': 1 if inline else None,
                      'fromJSON(needs.select.outputs.plan).ordinary_execution': 'inline' if inline else None,
                      'matrix.partition': owner}
            active = [step for step in steps if effective_job_condition(self.condition(step), values, [])]
            with self.subTest(delivery=delivery, inline=inline, owner=owner):
                self.assertEqual(len(active), 0 if inline or delivery is not None and owner == 'controls'
                                 else 3 if delivery is not None else 2)
                if delivery is not None and owner != 'controls':
                    self.assertIn('name: native-tests-common-${{ github.sha }}', ''.join(active))
                    self.assertIn('name: native-tests-${{ matrix.partition }}-${{ github.sha }}', ''.join(active))
                    self.assertIn('ci-test-artifacts.py unpack-ordinary --plan "$RUNNER_TEMP/selection.json"', ''.join(active))
                for step in steps:
                    self.assertFalse(effective_job_condition(self.condition(step), values, ['failure']))

    def test_producer_keeps_one_build_fails_closed_and_publishes_all_five_packages(self):
        steps = self.steps('oasis7-test-build-candidate')
        build = next(step for step in steps if 'name: Build ordinary test artifacts' in step)
        script = textwrap.dedent(build.split('        run: |\n', 1)[1])
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            stub = ('python3() { printf "%s\\n" "$*" >> "$CALLS"; '
                    'if [[ "$2" == "$FAIL_ACTION" ]]; then return 17; fi; };\n')
            for version, failed in itertools.product(('0', '1', '2'), ('', 'build', 'pack')):
                calls = root / 'calls'
                calls.unlink(missing_ok=True)
                result = subprocess.run(['bash', '-c', stub + script], text=True, capture_output=True,
                    env=dict(os.environ, RUNNER_TEMP=str(root), ORDINARY_DELIVERY_VERSION=version,
                             CALLS=str(calls), FAIL_ACTION=failed))
                with self.subTest(version=version, failed=failed):
                    self.assertEqual(result.returncode, 17 if failed else 0, result.stderr)
                    lines = calls.read_text().splitlines()
                    self.assertEqual(len(lines), 1 if failed == 'build' else 2)
                    self.assertIn('build --scope ordinary --plan', lines[0])
                    if len(lines) == 2:
                        self.assertEqual('--split-ordinary' in lines[1], version in ('1', '2'))
        uploads = [step for step in steps if 'uses: actions/upload-artifact@' in step and 'name: native-tests-' in step]
        self.assertEqual(len(uploads), 6)
        for version, compact, baseline_controls in (
                (None, False, None), (1, False, None), (1, False, 1),
                (2, False, None), (2, False, 1), (2, True, None), (2, True, 1)):
            native_owners = (
                [] if version is None
                else ['runtime', 'component-libs', 'integrations-0', 'integrations-1'] if version == 1
                else ['native-0', 'native-1'] if compact
                else ['native-0', 'native-1', 'native-2', 'native-3']
            )
            owners = (['all'] if version is None
                      else native_owners if baseline_controls == 1
                      else ['controls', *native_owners])
            partition_values = {
                'steps.ordinary-build.outputs.sharded_runtime': '',
                'fromJSON(needs.select.outputs.plan).ordinary_artifact_delivery_version': version,
                'fromJSON(needs.select.outputs.plan).ordinary_controls_in_rust_baseline_version': baseline_controls,
                'fromJSON(needs.select.outputs.ordinary_partitions)[0]': owners[0] if len(owners) > 0 else None,
                'fromJSON(needs.select.outputs.ordinary_partitions)[1]': owners[1] if len(owners) > 1 else None,
                'fromJSON(needs.select.outputs.ordinary_partitions)[2]': owners[2] if len(owners) > 2 else None,
                'fromJSON(needs.select.outputs.ordinary_partitions)[3]': owners[3] if len(owners) > 3 else None,
                'fromJSON(needs.select.outputs.ordinary_partitions)[4]': owners[4] if len(owners) > 4 else None,
            }
            selected = [step for step in uploads if effective_job_condition(self.condition(step), partition_values, [])]
            self.assertEqual(len(selected), 1 if version is None else 1 + len(native_owners))
            if version in (1, 2):
                sharded_values = partition_values | {'steps.ordinary-build.outputs.sharded_runtime': 'true'}
                self.assertEqual(
                    [step for step in uploads if effective_job_condition(self.condition(step), sharded_values, [])],
                    [],
                )
            for step in selected:
                for required in ('compression-level: 0', 'overwrite: true', 'if-no-files-found: error'):
                    self.assertIn(required, step)
            if version is not None:
                resolved = '\n'.join(selected)
                for index, owner in enumerate(native_owners):
                    expression = (
                        '${{ fromJSON(needs.select.outputs.plan).ordinary_controls_in_rust_baseline_version == 1 && '
                        f'fromJSON(needs.select.outputs.ordinary_partitions)[{index}] || '
                        f'fromJSON(needs.select.outputs.ordinary_partitions)[{index + 1}] }}}}'
                    )
                    self.assertEqual(resolved.count(expression), 2)
                    resolved = resolved.replace(expression, owner)
                self.assertEqual(set(re.findall(r'/ordinary-archives/(.*)\.tar\.gz', resolved)),
                                 {'common', *native_owners})
                self.assertEqual(set(re.findall(r'name: native-tests-(.*)-\$\{\{ github.sha \}\}', resolved)),
                                 {'common', *native_owners})

    def test_retired_ordinary_delivery_preview_is_absent(self):
        self.assertNotIn('pr-ordinary-delivery-preview', JOBS)
        self.assertNotIn('pr-ordinary-delivery-preview', WORKFLOW)

    def test_governance_report_uses_real_entry_point(self):
        result = subprocess.run(
            ['bash', str(ROOT / 'scripts/tests/ci-rust-governance-report.test.sh')],
            cwd=ROOT, capture_output=True, text=True, timeout=30,
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_ci_tests_warning_zero_contract(self):
        result = subprocess.run(
            ['bash', str(ROOT / 'scripts/tests/ci-tests-warning-zero-contract.test.sh')],
            cwd=ROOT, capture_output=True, text=True, timeout=30,
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def ordinary_timeout_minutes(self, raw_expr, bindings):
        expr = raw_expr.strip()
        self.assertTrue(expr.startswith('${{') and expr.endswith('}}'), raw_expr)
        expr = expr[3:-2].strip()
        expr = re.sub(r"fromJSON\('([^']+)'\)", lambda m: repr(json.loads(m.group(1))), expr)
        for token, value in sorted(bindings.items(), key=lambda item: -len(item[0])):
            expr = expr.replace(token, repr(value))
        expr = re.sub(r'\btrue\b', 'True', expr.replace('&&', ' and ').replace('||', ' or '))
        expr = re.sub(r'\bfalse\b', 'False', expr)
        expr = re.sub(r'!(?!=)', 'not ', expr)
        tree = ast.parse(expr, mode='eval')
        self.assertTrue(all(isinstance(n, (
            ast.Expression, ast.BoolOp, ast.And, ast.Or, ast.UnaryOp, ast.Not,
            ast.Compare, ast.Eq, ast.NotEq, ast.Call, ast.Name, ast.Load,
            ast.Constant, ast.List,
        )) for n in ast.walk(tree)), expr)
        actual = eval(compile(tree, '<oasis7-required-timeout>', 'eval'),
                      {'__builtins__': {}}, {'contains': lambda col, item: item in col})
        self.assertIs(type(actual), int)
        self.assertGreater(actual, 0)
        return actual

    def test_heavy_pr_jobs_declare_bounded_fallback_timeout_minutes(self):
        expected_limits = {
            '.github/workflows/rust.yml': {
                'oasis7-test-build-candidate': 55,
                'oasis7-test-build-trusted': 90,
                'formal-debug-build': 25,
                'formal-debug-build-trusted': 25,
                'formal-endpoint-build': 24,
                'formal-endpoint-build-trusted': 24,
                'formal-test-build': 12,
                'formal-test-build-trusted': 12,
                'formal-process-tests': 30,
                'workspace-support-other': 60,
            },
            '.github/workflows/rust-full.yml': {
                'oasis7-test-build-candidate': 55,
                'oasis7-test-build-trusted': 90,
                'formal-debug-build': 25,
                'formal-debug-build-trusted': 25,
                'workspace-support-other': 60,
                'formal-endpoint-build': 24,
                'formal-endpoint-build-trusted': 24,
                'formal-test-build': 12,
                'formal-test-build-trusted': 12,
                'formal-process-tests': 30,
            },
            '.github/workflows/wasm-determinism-gate.yml': {
                'collect-wasm-summaries': 22,
            },
        }
        for rel_path, limits in expected_limits.items():
            if rel_path == '.github/workflows/rust-full.yml' and not (ROOT / rel_path).is_file():
                continue
            jobs = workflow_jobs((ROOT / rel_path).read_text())
            for job_name, max_minutes in limits.items():
                with self.subTest(workflow=rel_path, job=job_name):
                    self.assertIn(job_name, jobs)
                    if job_name == 'workspace-support-other':
                        budgets = workspace_support_timeout_cases(jobs[job_name])
                        self.assertLessEqual(max(budgets.values()), max_minutes)
                        for step in re.findall(r'^        timeout-minutes:\s*(\d+)\s*$', jobs[job_name], re.M):
                            self.assertLess(int(step), min(budgets.values()))
                        continue
                    match = re.search(r'^    timeout-minutes:\s*(\d+)\s*$', jobs[job_name], re.M)
                    self.assertIsNotNone(match, f'{rel_path}:{job_name} must declare explicit timeout-minutes')
                    actual = int(match.group(1))
                    self.assertGreater(actual, 0)
                    self.assertLessEqual(actual, max_minutes)

        evaluated_by_wf = {}
        for rel_path, has_host_docker in (
            ('.github/workflows/rust.yml', True),
            ('.github/workflows/rust-full.yml', False),
        ):
            if not (ROOT / rel_path).is_file():
                continue
            wf_text = (ROOT / rel_path).read_text()
            required_job = workflow_jobs(wf_text)['oasis7-required']
            expr_match = re.search(r'^    timeout-minutes:\s*(\$\{\{.+?\}\})\s*$', required_job, re.M)
            self.assertIsNotNone(expr_match, f'{rel_path}:oasis7-required must declare partition-bounded timeout-minutes')
            if not has_host_docker:
                self.assertNotIn('ordinary_host_docker_partitions', expr_match.group(1))
            static_steps = [int(s) for s in re.findall(r'^        timeout-minutes:\s*(\d+)\s*$', required_job, re.M)]
            self.assertTrue(static_steps, f'{rel_path}:oasis7-required must keep bounded setup step timeout')
            plain = required_job.split('      - name: Execute selected group\n', 1)[1].split('      - name:', 1)[0]
            plain_expr = re.search(r'^        timeout-minutes: (\$\{\{.+?\}\})', plain, re.M)[1]
            host_cases = ([], ['native-0'], ['native-0', 'native-1', 'native-2', 'native-3']) if has_host_docker else ([],)
            policy_cases = (False, True, None)
            deferred_cases = ('[]', '["builtin_test_modules"]') if has_host_docker else ('[]',)
            wf_cases = {}
            for execution, owner, host_parts, policy_changed, deferred in itertools.product(
                (None, 'inline'),
                ('controls', 'all', 'runtime', 'component-libs', 'integrations-0', 'integrations-1',
                 'native-0', 'native-1', 'native-2', 'native-3'),
                host_cases,
                policy_cases,
                deferred_cases,
            ):
                values = {
                    **INLINE_RUNTIME_PR_TIMEOUT_CONTEXT,
                    'github.event_name': 'push',
                    'fromJSON(needs.select.outputs.plan).ordinary_execution': execution,
                    'fromJSON(needs.select.outputs.plan).test_policy_changed': policy_changed,
                    'needs.select.outputs.ordinary_deferred_wasm_fixtures': deferred,
                    'matrix.partition': owner,
                    'fromJSON(needs.select.outputs.ordinary_host_docker_partitions)': host_parts,
                }
                actual = self.ordinary_timeout_minutes(expr_match.group(1), values)
                self.assertEqual(self.ordinary_timeout_minutes(plain_expr, values), actual - 3)
                if owner.startswith('native-'):
                    runtime_values = {**values, 'fromJSON(needs.select.outputs.plan).oasis7_required_packages': ['oasis7_runtime']}
                    self.assertEqual(self.ordinary_timeout_minutes(expr_match.group(1), runtime_values), 50)
                    self.assertEqual(self.ordinary_timeout_minutes(plain_expr, runtime_values), 47)
                cold_native_fallback = (
                    owner in ('native-0', 'native-1', 'native-2', 'native-3')
                    and (policy_changed is not False
                         or (has_host_docker and (deferred != '[]' or 'native-1' in host_parts)))
                )
                if execution == 'inline' or owner in ('all', 'component-libs') or cold_native_fallback:
                    expected = 50
                elif owner in ('runtime', 'integrations-0'):
                    expected = 30
                elif has_host_docker and owner in host_parts:
                    expected = 20
                else:
                    expected = 16
                with self.subTest(workflow=rel_path, execution=execution, owner=owner,
                                  host_parts=host_parts, policy_changed=policy_changed, deferred=deferred):
                    self.assertEqual(actual, expected)
                    for step_minutes in static_steps:
                        self.assertLess(step_minutes, actual)
                if not host_parts and deferred == '[]':
                    wf_cases[(execution, owner, policy_changed)] = actual
            evaluated_by_wf[rel_path] = wf_cases
        if '.github/workflows/rust.yml' in evaluated_by_wf and '.github/workflows/rust-full.yml' in evaluated_by_wf:
            for ctx, pr_minutes in evaluated_by_wf['.github/workflows/rust.yml'].items():
                self.assertGreaterEqual(evaluated_by_wf['.github/workflows/rust-full.yml'][ctx], pr_minutes, ctx)

    def test_only_standard_inline_runtime_pr_has_cold_start_job_headroom(self):
        job = workflow_jobs((ROOT / '.github/workflows/rust.yml').read_text())['oasis7-required']
        plain = next(step for step in re.findall(r'^      - .*?(?=^      - |\Z)', job, re.M | re.S)
                     if 'name: Execute selected group\n' in step)
        self.assertIn('timeout-minutes:', plain)
        expr = re.search(r'^    timeout-minutes:\s*(\$\{\{.+?\}\})\s*$', job, re.M)[1]

        def budget(overrides):
            bindings = {**INLINE_RUNTIME_PR_TIMEOUT_CONTEXT, **overrides}
            return self.ordinary_timeout_minutes(expr, bindings)

        for owner in ('all', 'oasis7_runtime'):
            partition = {'matrix.partition': owner}
            with self.subTest(owner=owner):
                self.assertEqual(budget(partition), 70)
                self.assertEqual(budget({
                    **partition,
                    'github.event.pull_request.head.repo.full_name': 'contributor/oasis7',
                    'github.event.pull_request.labels.*.name': ['ci-priority'],
                }), 70)
            for field, value in (
                ('github.event_name', 'push'),
                ('github.event.pull_request.labels.*.name', ['ci-priority']),
                ('fromJSON(needs.select.outputs.plan).execution_profile', 'candidate-full'),
                ('fromJSON(needs.select.outputs.plan).scope', 'full'),
                ('fromJSON(needs.select.outputs.plan).fast_execution_version', None),
                ('fromJSON(needs.select.outputs.plan).ordinary_execution', 'artifact'),
                ('needs.select.outputs.ordinary_runtime_lib_selected', 'false'),
                ('fromJSON(needs.select.outputs.ordinary_host_docker_partitions)', [owner]),
            ):
                with self.subTest(owner=owner, field=field, value=value):
                    expected = 16 if owner == 'oasis7_runtime' and value == 'artifact' else 50
                    self.assertEqual(budget({**partition, field: value}), expected)
        for owner in ('runtime', 'oasis7_world_state', 'native-0'):
            with self.subTest(owner=owner):
                self.assertEqual(budget({'matrix.partition': owner}), 50)

    def test_cold_runtime_headroom_selects_the_actual_trusted_lib_not_reverse_owners(self):
        select = workflow_jobs((ROOT / '.github/workflows/rust.yml').read_text())['select']
        output_binding = 'ordinary_runtime_lib_selected: ' + '$' + '{{ steps.workflow-plan.outputs.ordinary_runtime_lib_selected }}'
        self.assertIn(output_binding, select)
        project = workflow_step_script(select, 'Publish workflow scheduling projection')
        inventory = json.loads((ROOT / 'scripts/ci-required-scope.json').read_text())['ordinary_fast_targets']
        runtime_lib = inventory['runtime-lib']
        integration = dict(package='oasis7_runtime', target_kind='test', target_name='incremental_full_scales')
        runner_token = 'needs.select.outputs.ordinary_runtime_lib_selected'
        cases = (
            ([runtime_lib], True),
            ([runtime_lib, inventory['world-reducers'], inventory['world-state-lib']], True),
            ([inventory['world-state-lib']], False),
            ([integration], False),
            ([runtime_lib | {'target_kind': 'test'}], False),
            ([runtime_lib | {'package': 'another_package'}], False),
            ([], False),
            (None, False),
        )
        job = workflow_jobs((ROOT / '.github/workflows/rust.yml').read_text())['oasis7-required']
        expr = re.search(r'^    timeout-minutes:\s*(\$\{\{.+?\}\})\s*$', job, re.M)[1]
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            output = root / 'outputs'
            for targets, selected in cases:
                with self.subTest(targets=[t['target_name'] for t in targets or []]):
                    owners = ['oasis7_runtime', 'oasis7_world_state']
                    plan = dict(
                        execution_profile='pr-fast', scope='targeted', fast_execution_version=1,
                        ordinary_execution='inline', ordinary_partitions=owners, test_policy_changed=False,
                        oasis7_required_wasm_packages=[], oasis7_required_packages=owners,
                        ordinary_execution_contract=dict(
                            mode='inline', candidate_container_eligible=True, build_container_eligible=True,
                            host_docker_partitions=[], deferred_host_docker_wasm_fixtures=[],
                        ),
                    )
                    if targets is not None:
                        plan['ordinary_fast_targets'] = targets
                    (root / 'selection.json').write_text(json.dumps(plan))
                    output.unlink(missing_ok=True)
                    result = subprocess.run(['bash', '-euo', 'pipefail', '-c', project],
                                            env=dict(os.environ, RUNNER_TEMP=directory, GITHUB_OUTPUT=str(output), STANDARD_PR_RUNNER='true'),
                                            text=True, capture_output=True)
                    self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                    values = dict(row.split('=', 1) for row in output.read_text().splitlines())
                    self.assertNotIn('ordinary_fast_targets', json.loads(values['plan']))
                    self.assertEqual(values['ordinary_runtime_fast_bundle_v1'], 'false')
                    for owner in owners:
                        with self.subTest(owner=owner):
                            actual = self.ordinary_timeout_minutes(expr, {
                                **INLINE_RUNTIME_PR_TIMEOUT_CONTEXT,
                                'matrix.partition': owner,
                                'fromJSON(needs.select.outputs.ordinary_host_docker_partitions)':
                                    json.loads(values['ordinary_host_docker_partitions']),
                                runner_token: values['ordinary_runtime_lib_selected'],
                            })
                            self.assertEqual(actual, 70 if selected and owner == 'oasis7_runtime' else 50)

    def test_runtime_fast_bundle_requires_the_complete_standard_pr_shape(self):
        select = JOBS['select']
        project = workflow_step_script(select, 'Publish workflow scheduling projection')
        inventory = json.loads((ROOT / 'scripts/ci-required-scope.json').read_text())['ordinary_fast_targets']
        runtime = inventory['runtime-lib']
        contract = dict(mode='inline', candidate_container_eligible=True, build_container_eligible=True,
                        host_docker_partitions=[], deferred_host_docker_wasm_fixtures=[])
        plan = dict(execution_profile='pr-fast', scope='targeted', fast_execution_version=1,
                    ordinary_execution='inline', ordinary_fast_targets=[runtime],
                    ordinary_partitions=['all'], test_policy_changed=False,
                    oasis7_required_wasm_packages=[], ordinary_execution_contract=contract)
        cases = (
            (True, {}, True),
            (False, {}, False),
            (True, {'execution_profile': 'main-fast'}, False),
            (True, {'scope': 'full'}, False),
            (True, {'fast_execution_version': True}, False),
            (True, {'ordinary_partitions': ['oasis7_runtime']}, False),
            (True, {'ordinary_fast_targets': [runtime, inventory['world-state-lib']]}, False),
            (True, {'ordinary_fast_targets': [runtime | {'target_kind': 'test'}]}, False),
            (True, {'ordinary_fast_targets': [inventory['world-state-lib']],
                    'oasis7_required_packages': ['oasis7_runtime', 'oasis7_world_state']}, False),
            (True, {'test_policy_changed': True}, False),
            (True, {'oasis7_required_wasm_packages': ['oasis7_world_state']}, False),
            (True, {'ordinary_artifact_delivery_version': 1}, False),
            (True, {'ordinary_execution_contract': None}, False),
            *[(True, {'ordinary_execution_contract': contract | change}, False) for change in (
                {'host_docker_partitions': ['all']}, {'deferred_host_docker_wasm_fixtures': ['builtin']},
                {'candidate_container_eligible': False}, {'build_container_eligible': False},
                {'mode': 'artifact-v2'})],
        )
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            output = root / 'outputs'
            for standard, overrides, expected in cases:
                with self.subTest(standard=standard, overrides=overrides):
                    raw = json.dumps(plan | overrides).encode()
                    (root / 'selection.json').write_bytes(raw)
                    output.unlink(missing_ok=True)
                    result = subprocess.run(['bash', '-euo', 'pipefail', '-c', project],
                        env=dict(os.environ, RUNNER_TEMP=temporary, GITHUB_OUTPUT=str(output),
                                 STANDARD_PR_RUNNER=str(standard).lower()), text=True, capture_output=True)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    values = dict(line.split('=', 1) for line in output.read_text().splitlines())
                    self.assertEqual(values['ordinary_runtime_fast_bundle_v1'], str(expected).lower())
                    self.assertNotIn('ordinary_runtime_fast_bundle_v1', json.loads(values['plan']))
                    self.assertEqual((root / 'selection.json').read_bytes(), raw)

    def test_runtime_fast_bundle_uses_only_successful_candidate_and_no_inline_fallback(self):
        def condition(job):
            return re.search(r'^    if: (.*?)(?=^    [a-z-]+:|\Z)', JOBS[job], re.M | re.S)[1]

        route = 'needs.select.outputs.ordinary_runtime_fast_bundle_v1'
        values = {**INLINE_RUNTIME_PR_TIMEOUT_CONTEXT, 'github.ref': 'refs/pull/12/merge',
                  'github.workflow_sha': 'workflow', 'github.sha': 'merge', 'inputs.run_mode': '',
                  'needs.select.result': 'success', 'needs.select.outputs.trusted_source': 'false',
                  'needs.select.outputs.run_oasis7_required': 'true',
                  'fromJSON(needs.select.outputs.plan).ordinary_main_fast_cache_writer_version': None,
                  'fromJSON(needs.select.outputs.plan).fast_plan_version': 1, route: 'true'}
        candidate = condition('oasis7-test-build-candidate')
        trusted = condition('oasis7-test-build-trusted')
        consumer = condition('oasis7-required')
        self.assertTrue(effective_job_condition(candidate, values, []))
        self.assertFalse(effective_job_condition(trusted, values, []))
        self.assertFalse(effective_job_condition(candidate, values | {route: 'false'}, []))
        preflight_failed = values | {'needs.fast-preflight.result': 'failure'}
        self.assertFalse(effective_job_condition(candidate, preflight_failed, []))
        for cand, main in itertools.product(('success', 'skipped', 'failure', 'cancelled'), repeat=2):
            outcomes = {'needs.oasis7-test-build-candidate.result': cand,
                        'needs.oasis7-test-build-trusted.result': main}
            with self.subTest(candidate=cand, trusted=main):
                self.assertEqual(effective_job_condition(consumer, values | outcomes, []),
                                 (cand, main) == ('success', 'skipped'))
                self.assertFalse(effective_job_condition(consumer, preflight_failed | outcomes, []))
                self.assertEqual(effective_job_condition(consumer, values | outcomes | {route: 'false'}, []),
                                 (cand, main) == ('skipped', 'skipped'))
        delivery = values | {'fromJSON(needs.select.outputs.plan).ordinary_artifact_delivery_version': None}
        steps = [step for step in self.steps('oasis7-required') if
                 'name: native-tests-${{ github.sha }}' in step or 'name: Unpack native executables' in step]
        self.assertEqual(len(steps), 2)
        for step in steps:
            self.assertTrue(effective_job_condition(self.condition(step), delivery, []))
            self.assertFalse(effective_job_condition(self.condition(step), delivery, ['failure']))
        command = next(step for step in self.steps('oasis7-required') if 'name: Execute selected group\n' in step)
        self.assertIn("|| " + route + " == 'true') && format('{0}/native-tests', runner.temp)", command)

    def test_host_ordinary_step_has_one_execution_and_bounds_only_its_new_phase(self):
        spec = importlib.util.spec_from_file_location('ci_test_artifacts_timeout_check', ROOT / 'scripts/ci-test-artifacts.py')
        artifacts = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(artifacts)
        job = workflow_jobs((ROOT / '.github/workflows/rust.yml').read_text())['oasis7-required']
        job_expr = re.search(r'^    timeout-minutes:\s*(\$\{\{.+?\}\})\s*$', job, re.M)[1]
        names = ('Execute selected group', 'Execute selected host-Docker group')
        steps = {name: next(step for step in re.findall(r'^      - .*?(?=^      - |\Z)', job, re.M | re.S)
                            if 'name: ' + name + '\n' in step) for name in names}
        self.assertIn('timeout-minutes:', steps[names[0]])
        step_expr = re.search(r'^        timeout-minutes:\s*(\$\{\{.+?\}\})\s*$', steps[names[1]], re.M)[1]
        run = next(node for node in ast.parse((ROOT / 'scripts/ci_process_runner.py').read_text()).body
                   if isinstance(node, ast.FunctionDef) and node.name == 'run')
        defaults = dict(zip([arg.arg for arg in run.args.args][-len(run.args.defaults):], run.args.defaults))
        default_runner_seconds = ast.literal_eval(defaults['timeout_seconds'])
        self.assertEqual(default_runner_seconds, artifacts.DEFAULT_HARNESS_TIMEOUT_SECONDS)
        self.assertEqual(artifacts.ORDINARY_FAST_NATIVE_HARNESS_TIMEOUT_SECONDS, 600)
        self.assertEqual(artifacts.ORDINARY_MEDIUM_PARTITION_HARNESS_TIMEOUT_SECONDS, 1500)
        self.assertEqual(artifacts.FORMAL_PROCESS_HARNESS_TIMEOUT_SECONDS, 1500)
        for wf_rel in ('.github/workflows/rust.yml', '.github/workflows/rust-full.yml'):
            formal_job = workflow_jobs((ROOT / wf_rel).read_text())['formal-process-tests']
            formal_minutes = int(re.search(r'^    timeout-minutes:\s*(\d+)\s*$', formal_job, re.M).group(1))
            self.assertLess(artifacts.FORMAL_PROCESS_HARNESS_TIMEOUT_SECONDS, formal_minutes * 60)

        for execution, host_parts, policy_changed, deferred, owner in itertools.product(
            ('artifact', 'inline'),
            ([], ['native-0'], ['native-0', 'native-1', 'native-2', 'native-3']),
            (False, True, None),
            ('[]', '["builtin_test_modules"]'),
            ('controls', 'all', 'runtime', 'component-libs', 'integrations-0', 'integrations-1',
             'native-0', 'native-1', 'native-2', 'native-3'),
        ):
            plan = {
                'ordinary_execution': execution,
                'test_policy_changed': policy_changed,
                'ordinary_execution_contract': {
                    'host_docker_partitions': host_parts,
                    'deferred_host_docker_wasm_fixtures': json.loads(deferred),
                },
            }
            bindings = {
                **INLINE_RUNTIME_PR_TIMEOUT_CONTEXT,
                'fromJSON(needs.select.outputs.plan).ordinary_execution': execution,
                'fromJSON(needs.select.outputs.plan).test_policy_changed': policy_changed,
                'needs.select.outputs.ordinary_deferred_wasm_fixtures': deferred,
                'fromJSON(needs.select.outputs.ordinary_host_docker_partitions)': host_parts,
                'matrix.partition': owner,
            }
            inner_seconds = artifacts.ordinary_harness_timeout_seconds(plan, owner, {'features': ['test_tier_required']})
            job_minutes = self.ordinary_timeout_minutes(job_expr, bindings)
            with self.subTest(execution=execution, host_parts=host_parts,
                              policy_changed=policy_changed, deferred=deferred, owner=owner):
                self.assertLess(inner_seconds, (job_minutes - 3) * 60)
                if owner.startswith('native-'):
                    self.assertLess(artifacts.SLOW_RUNTIME_TIMEOUT_SECONDS, 47 * 60)
                if owner in host_parts:
                    runtime = {**bindings, 'fromJSON(needs.select.outputs.plan).oasis7_required_packages': ['oasis7_runtime']}
                    self.assertEqual(self.ordinary_timeout_minutes(step_expr, runtime), 47)
                    self.assertEqual(artifacts.SLOW_RUNTIME_TIMEOUT_SECONDS, 1200)
                    step_minutes = self.ordinary_timeout_minutes(step_expr, bindings)
                    cold = (
                        execution == 'inline'
                        or policy_changed is not False
                        or deferred != '[]'
                        or 'native-1' in host_parts
                    )
                    self.assertEqual(step_minutes, 47 if cold else 15)
                    self.assertEqual(inner_seconds, 2400 if cold else 600)
                    self.assertLess(inner_seconds, step_minutes * 60)
                    self.assertLess(step_minutes, job_minutes)
        # Full-tier runtime lib binary keeps 2400s fallback even if metadata claims fast flags,
        # while fast-admitted integration test targets (e.g. incremental_full_scales) stay within 600s.
        fast_plan_sample = {
            'ordinary_execution': 'artifact',
            'test_policy_changed': False,
            'ordinary_execution_contract': {
                'host_docker_partitions': ['native-0'],
                'deferred_host_docker_wasm_fixtures': [],
            },
        }
        self.assertEqual(
            artifacts.ordinary_harness_timeout_seconds(
                fast_plan_sample, 'native-0',
                {'target': 'oasis7_runtime', 'target_kind': ['lib'], 'features': ['test_tier_full']}
            ),
            2400,
        )
        self.assertEqual(
            artifacts.ordinary_harness_timeout_seconds(
                fast_plan_sample, 'native-1',
                {'target': 'incremental_full_scales', 'target_kind': ['test'], 'features': ['test_tier_full']}
            ),
            600,
        )
        self.assertEqual(workflow_step_script(job, names[0]), workflow_step_script(job, names[1]))
        environments = [steps[name].split('        env:\n')[1].split('        run: ')[0] for name in names]
        self.assertEqual(environments[0], environments[1])
        for parts, owner in itertools.product(([], ['native-0'], ['native-0', 'native-1', 'native-2', 'native-3']),
                                             ('controls', 'native-0', 'native-1', 'native-2', 'native-3')):
            values = {'fromJSON(needs.select.outputs.ordinary_host_docker_partitions)': parts,
                      'matrix.partition': owner}
            conditions = [steps[name].split('        if: >-\n')[1].splitlines()[0].strip() for name in names]
            with self.subTest(parts=parts, owner=owner):
                selected = [effective_job_condition(condition, values, []) for condition in conditions]
                self.assertEqual(selected, [owner not in parts, owner in parts])
                self.assertEqual(sum(selected), 1)
                self.assertFalse(any(effective_job_condition(condition, values, ['failure']) for condition in conditions))

    def test_draft_pr_fail_closed_gate_and_main_fast_cancelled_push_range_recovery(self):
        pr_header = RAW_WORKFLOW.split('  pull_request:\n', 1)[1].split('  schedule:\n', 1)[0]
        self.assertIn('types: [opened, synchronize, reopened, ready_for_review, converted_to_draft, labeled]', pr_header)
        concurrency = RAW_WORKFLOW.split('concurrency:\n', 1)[1].split('permissions:\n', 1)[0]
        self.assertIn(
            "(github.event_name == 'pull_request' && github.event.action == 'labeled' && "
            "((github.event.label.name != 'ci-priority' && github.event.label.name != 'ci-hotfix') || "
            "github.event.pull_request.head.repo.full_name != github.repository || "
            "github.event.pull_request.draft)) && format('pr-label-noop-{0}', github.run_id)",
            concurrency,
        )
        self.assertEqual(CONFIG.get('main_fast_range_recovery_version'), 1)
        self.assertEqual(CONFIG.get('main_fast_coalesce_concurrency_version'), 1)
        self.assertEqual(CONFIG.get('draft_pr_heavy_ci_skip_version'), 1)
        self.assertEqual(CONFIG.get('auxiliary_workflow_consolidation_version'), 1)
        self.assertEqual(CONFIG.get('workspace_member_cargo_manifest_scope_version'), 3)
        self.assertEqual(CONFIG.get('ordinary_controls_in_rust_baseline_version'), 1)
        self.assertEqual(CONFIG.get('contract_job_consolidation_version'), 6)
        self.assertEqual(CONFIG.get('workspace_support_direct_gate_version'), 3)
        self.assertEqual(CONFIG.get('ordinary_scope_config_slice_version'), 2)
        self.assertEqual(CONFIG.get('scoped_production_cfg_version'), 1)

        gate = JOBS['required-gate']
        self.assertIn(
            "if: >-\n"
            "      always() && ((github.event_name == 'push' &&\n"
            "        (github.ref != 'refs/heads/main' || needs.select.result != 'skipped')) ||\n"
            "      (github.event_name == 'pull_request' &&\n"
            "       (github.event.action != 'labeled' || needs.select.result != 'skipped')))",
            gate,
        )
        self.assertIn(
            "(github.event.action != 'labeled' ||\n"
            "         ((github.event.label.name == 'ci-priority' ||\n"
            "           github.event.label.name == 'ci-hotfix') &&\n"
            "          github.event.pull_request.head.repo.full_name == github.repository))",
            JOBS['select'],
        )
        self.assertIn(
            "IS_DRAFT_PR: ${{ github.event_name == 'pull_request' && github.event.pull_request.draft && 'true' || 'false' }}",
            gate,
        )
        gate_step = workflow_step_script(gate, 'Require successful scope planning')
        for select_result in ('skipped', 'success', 'failure'):
            draft_res = subprocess.run(
                ['bash', '-euo', 'pipefail', '-c', gate_step],
                env=dict(os.environ, IS_DRAFT_PR='true', SELECT_RESULT=select_result),
                text=True, capture_output=True,
            )
            self.assertEqual(draft_res.returncode, 1, draft_res.stdout + draft_res.stderr)
            self.assertIn('::notice::Draft PR skipped main CI jobs', draft_res.stdout + draft_res.stderr)
        ready_ok = subprocess.run(
            ['bash', '-euo', 'pipefail', '-c', gate_step],
            env=dict(os.environ, IS_DRAFT_PR='false', SELECT_RESULT='success'),
            text=True, capture_output=True,
        )
        self.assertEqual(ready_ok.returncode, 0, ready_ok.stdout + ready_ok.stderr)
        for bad_select in ('skipped', 'failure', 'cancelled'):
            ready_fail = subprocess.run(
                ['bash', '-euo', 'pipefail', '-c', gate_step],
                env=dict(os.environ, IS_DRAFT_PR='false', SELECT_RESULT=bad_select),
                text=True, capture_output=True,
            )
            self.assertNotEqual(ready_fail.returncode, 0)
            self.assertIn('CI scope planning did not succeed', ready_fail.stdout + ready_fail.stderr)
        draft_step_guard = 'if: github.event_name != \'pull_request\' || !github.event.pull_request.draft'
        for downstream_marker in (
            'name: ${{ needs.select.outputs.authority_artifact }}',
            'name: ${{ needs.select.outputs.selection_artifact }}',
            'name: Verify preinstalled Python',
            'name: Validate complete selection handoff',
            'name: Validate Rust architecture handoff',
            'name: Validate all expected results',
        ):
            self.assertIn(downstream_marker, gate)
        self.assertGreaterEqual(gate.count(draft_step_guard), 6)
        self.assertIn(draft_step_guard, JOBS['select'])
        # JOBS expands step aliases; check the actual executable steps in both jobs.
        for job_name in ('select', 'required-gate'):
            steps = re.findall(r'^      - .*?(?=^      - |\Z)', JOBS[job_name], re.M | re.S)
            for name in ('Select Windows Runtime and CAS contracts independently',
                         'Select Windows client libraries independently'):
                with self.subTest(job=job_name, step=name):
                    matches = [step for step in steps if f'name: {name}\n' in step]
                    self.assertEqual(len(matches), 1)
                    self.assertIn(draft_step_guard, matches[0])

        select_job = JOBS['select']
        self.assertIn('permissions:\n      contents: read\n      actions: read', select_job)
        self.assertIn(
            "MAIN_FAST_BASE_TOKEN: ${{ github.event_name == 'push' && github.ref == 'refs/heads/main' && github.token || '' }}",
            select_job,
        )
        with tempfile.TemporaryDirectory() as directory:
            repo = Path(directory) / 'repo'
            repo.mkdir()
            def git(*args):
                return subprocess.check_output(['git', '-C', str(repo), *args], text=True).strip()
            git('init', '-q', '-b', 'main')
            git('config', 'user.name', 'Fixture')
            git('config', 'user.email', 'fixture@example.invalid')
            import shutil
            (repo / 'scripts').mkdir()
            for name in ('ci-required-scope.json', 'ci-ordinary-harness-costs.json', 'ci-formal-process-suites.json'):
                if (ROOT / 'scripts' / name).is_file():
                    (repo / 'scripts' / name).write_bytes((ROOT / 'scripts' / name).read_bytes())
            for rel in ('ci/policy.toml', 'third_party/oasis7-ci', 'scripts/governance', 'rust-toolchain.toml'):
                src, dst = ROOT / rel, repo / rel
                dst.parent.mkdir(parents=True, exist_ok=True)
                shutil.copytree(src, dst, dirs_exist_ok=True) if src.is_dir() else dst.write_bytes(src.read_bytes())
            (repo / 'Cargo.toml').write_text('[workspace]\nmembers = ["crates/oasis7_world_state"]\nresolver = "2"\n', encoding='utf-8')
            (repo / 'Cargo.lock').write_text('version = 3\n', encoding='utf-8')
            (repo / 'crates/oasis7_world_state/src').mkdir(parents=True)
            (repo / 'crates/oasis7_world_state/tests').mkdir(parents=True)
            (repo / 'crates/oasis7_world_state/Cargo.toml').write_text(
                '[package]\nname = "oasis7_world_state"\nversion = "0.1.0"\nedition = "2024"\n'
                '[package.metadata.ci]\nschema_version = 1\nring = "L0"\n'
                'required_lanes = ["oasis7-required", "clippy-strict", "unit-tests"]\n', encoding='utf-8')
            (repo / 'crates/oasis7_world_state/src/lib.rs').write_text('pub fn v() -> u8 { 0 }\n', encoding='utf-8')
            (repo / 'crates/oasis7_world_state/tests/smoke.rs').write_text('#[test] fn smoke() { assert_eq!(oasis7_world_state::v(), 0); }\n', encoding='utf-8')
            (repo / 'scripts/ci-full-result.py').write_text('''import argparse, os, subprocess
p = argparse.ArgumentParser()
sub = p.add_subparsers(dest='command', required=True)
r = sub.add_parser('resolve-main-fast-base')
for k in ('repo-root', 'before', 'head'):
    r.add_argument('--' + k, required=True)
a = p.parse_args()
assert os.environ.get('MAIN_FAST_BASE_TOKEN') == 'push-read-token'
print(subprocess.check_output(['git', '-C', a.repo_root, 'rev-parse', f'{a.before}~1'], text=True).strip())
''', encoding='utf-8')
            (repo / 'README.md').write_text('m0\n', encoding='utf-8')
            git('add', '.')
            git('commit', '-qm', 'm0')
            m0 = git('rev-parse', 'HEAD')
            # m1 changes crates/oasis7_world_state/src/lib.rs in the cancelled push.
            (repo / 'crates/oasis7_world_state/src/lib.rs').write_text('pub fn v() -> u8 { 1 }\n', encoding='utf-8')
            git('add', '.')
            git('commit', '-qm', 'm1')
            m1 = git('rev-parse', 'HEAD')
            # m2 only touches README.md; without range recovery m1..m2 would miss the crate change!
            (repo / 'README.md').write_text('m2 doc-only\n', encoding='utf-8')
            git('add', '.')
            git('commit', '-qm', 'm2')
            m2 = git('rev-parse', 'HEAD')

            script = workflow_step_script(select_job, 'Select using trusted baseline Git data')
            out_file = Path(directory) / 'github-output'
            env = dict(
                os.environ, EVENT_NAME='push', SOURCE_REF='', SOURCE_SHA=m2, BASE_SHA=m1,
                WORKFLOW_SHA=m2, GITHUB_SHA=m2, GITHUB_REF='refs/heads/main',
                GITHUB_WORKSPACE=str(repo), GITHUB_REPOSITORY='nil-studio/oasis7',
                MAIN_FAST_BASE_TOKEN='push-read-token',
                RUNNER_TEMP=str(directory), GITHUB_OUTPUT=str(out_file),
                GITHUB_STEP_SUMMARY=str(Path(directory) / 'summary'),
            )
            res = subprocess.run(['bash', '-c', script], cwd=repo, env=env, text=True, capture_output=True)
            self.assertEqual(res.returncode, 0, res.stdout + res.stderr)
            outputs = dict(line.split('=', 1) for line in out_file.read_text().splitlines())
            self.assertEqual(outputs['policy_sha'], m1)
            self.assertEqual(outputs['range_base'], m0)
            self.assertEqual(outputs['run_oasis7_required'], 'true')
            plan = json.loads((Path(directory) / 'selection.json').read_text())
            self.assertEqual((plan['policy_sha'], plan['source_sha'], plan['tested_sha']), (m1, m2, m2))
            self.assertIn('oasis7_required', plan['groups'])

    def test_fast_preflight_and_main_fast_admission_contracts(self):
        admission = JOBS['main-fast-admission']
        self.assertIn("if: github.event_name == 'push' && github.ref == 'refs/heads/main'", admission)
        self.assertIn('fetch-depth: 0', admission)
        self.assertTrue('scripts/ci-full-result.py admit-main-fast --head "$GITHUB_SHA"' in admission or 'full-result admit-main-fast' in admission)
        self.assertIn('ci-main-fast-deferred-${{ github.run_id }}-${{ github.run_attempt }}', admission)
        self.assertIn('ci-main-fast-admission-${{ github.run_id }}-${{ github.run_attempt }}', admission)

        preflight = JOBS['fast-preflight']
        self.assertIn('needs: select', preflight)
        self.assertIn("github.event_name == 'pull_request'", preflight)
        fmt = 'python3 -I ./scripts/ci-workspace-rustfmt.py --toolchain "$RUST_TOOLCHAIN"'
        self.assertIn(fmt, preflight)
        self.assertIn(fmt, workflow_jobs((ROOT / '.github/workflows/rust-full.yml').read_text())['fast-preflight'])
        self.assertNotIn('fast-preflight', JOBS['required-gate'].split('    steps:', 1)[0])
        self.assertEqual(
            re.search(r'^\s+image:\s*(\S+)\s*$', preflight, re.M).group(1),
            re.search(r'^\s+image:\s*(\S+)\s*$', JOBS['rust-baseline'], re.M).group(1),
            'fast-preflight and rust-baseline must share the same container image when skipping duplicate rustfmt',
        )

        for heavy in ('rust-baseline', 'oasis7-test-build-candidate', 'workspace-support-other',
                      'distfs', 'node', 'net', 'scenario-regression', 'fleet-health',
                      'viewer-js-required', 'windows-local-wal', 'windows-client-libraries',
                      'formal-debug-build', 'formal-endpoint-build'):
            job = JOBS[heavy]
            self.assertIn('needs: [select, fast-preflight]', job)
            self.assertIn("(needs.fast-preflight.result == 'success' || needs.fast-preflight.result == 'skipped')", job)
            cond = re.search(r'^    if: (.*?)(?=^    [a-z-]+:|\Z)', job, re.M | re.S).group(1)
            base_vals = {
                'needs.select.result': 'success',
                'needs.select.outputs.run_rust_baseline': 'true',
                'needs.select.outputs.run_oasis7_required': 'true',
                'needs.select.outputs.run_distfs': 'true',
                'needs.select.outputs.run_node': 'true',
                'needs.select.outputs.run_consensus': 'false',
                'needs.select.outputs.run_net': 'true',
                'needs.select.outputs.run_launcher_web': 'true',
                'needs.select.outputs.run_scenario_regression': 'true',
                'needs.select.outputs.run_pixel_world_bridge': 'false',
                'needs.select.outputs.run_cargo_tooling_contracts': 'false',
                'needs.select.outputs.run_fleet_health': 'true',
                'needs.select.outputs.run_windows_rollout': 'false',
                'needs.select.outputs.run_viewer_js_required': 'true',
                'needs.select.outputs.run_viewer_performance_report': 'false',
                'needs.select.outputs.run_site_quality': 'false',
                'needs.select.outputs.run_windows_wal': 'true',
                'needs.select.outputs.run_windows_cas': 'false',
                'needs.select.outputs.run_windows_client': 'true',
                'needs.select.outputs.run_formal_process': 'true',
                'needs.select.outputs.trusted_source': 'false',
                'needs.select.outputs.workspace_support_partitions': ['other'],
                'fromJSON(needs.select.outputs.workspace_support_partitions)': ['other'],
                'fromJSON(needs.select.outputs.plan).scope': 'targeted',
                'fromJSON(needs.select.outputs.plan).execution_profile': 'pr-fast',
                'fromJSON(needs.select.outputs.plan).fast_plan_version': 1,
                'fromJSON(needs.select.outputs.plan).fast_execution_version': 0,
                'fromJSON(needs.select.outputs.plan).ordinary_execution': '',
                'fromJSON(needs.select.outputs.plan).ordinary_main_fast_cache_writer_version': 0,
                'fromJSON(needs.select.outputs.plan).custody_execution_version': 1,
                'fromJSON(needs.select.outputs.plan).workspace_support_direct_gate_version': 2,
                'fromJSON(needs.select.outputs.plan).contract_job_consolidation_version': 5,
                'fromJSON(needs.select.outputs.plan).native_domain_consolidation_version': 0,
                'github.event_name': 'pull_request',
                'github.ref': 'refs/pull/1/merge',
                'github.workflow_sha': 'a',
                'github.sha': 'b',
                'inputs.run_mode': '',
            }
            self.assertFalse(effective_job_condition(
                cond, dict(base_vals, **{'needs.fast-preflight.result': 'failure'}), ('success', 'failure'),
            ), f'{heavy} must skip when fast-preflight fails')
            self.assertTrue(effective_job_condition(
                cond, dict(base_vals, **{'needs.fast-preflight.result': 'success'}), ('success', 'success'),
            ), f'{heavy} must run when fast-preflight succeeds')
            self.assertTrue(effective_job_condition(
                cond, dict(base_vals, **{'needs.fast-preflight.result': 'skipped'}), ('success', 'skipped'),
            ), f'{heavy} must run when fast-preflight is skipped')
        formal_merge = JOBS['formal-test-build']
        self.assertIn('needs: [select, fast-preflight, formal-debug-build, formal-debug-build-trusted, formal-endpoint-build, formal-endpoint-build-trusted]', formal_merge)
        self.assertIn("(needs.fast-preflight.result == 'success' || needs.fast-preflight.result == 'skipped')", formal_merge)

        for host_job, overrides in (
            ('node', {'needs.select.outputs.run_node': 'false', 'needs.select.outputs.run_consensus': 'true'}),
            ('scenario-regression', {
                'needs.select.outputs.run_scenario_regression': 'false',
                'needs.select.outputs.run_pixel_world_bridge': 'true',
            }),
            ('scenario-regression', {
                'needs.select.outputs.run_scenario_regression': 'false',
                'needs.select.outputs.run_cargo_tooling_contracts': 'true',
            }),
        ):
            cond = re.search(r'^    if: (.*?)(?=^    [a-z-]+:|\Z)', JOBS[host_job], re.M | re.S).group(1)
            vals = dict(base_vals, **overrides)
            self.assertFalse(effective_job_condition(
                cond, dict(vals, **{'needs.fast-preflight.result': 'failure'}), ('success', 'failure'),
            ), f'{host_job} consolidated trigger must skip when fast-preflight fails')
            self.assertTrue(effective_job_condition(
                cond, dict(vals, **{'needs.fast-preflight.result': 'success'}), ('success', 'success'),
            ), f'{host_job} consolidated trigger must run when fast-preflight succeeds')
            self.assertTrue(effective_job_condition(
                cond, dict(vals, **{'needs.fast-preflight.result': 'skipped'}), ('success', 'skipped'),
            ), f'{host_job} consolidated trigger must run when fast-preflight is skipped')

        sys.path.insert(0, str(ROOT / 'scripts/governance'))
        from ci_gate.full_result_policy import load_native_legacy_shim
        required_result = load_native_legacy_shim('ci-required-result')
        plan = {'scope': 'targeted', 'contract_job_consolidation_version': 5, 'groups': ['baseline']}
        group_jobs = required_result.configured_group_jobs(CONFIG, plan)
        retired_jobs = required_result.retired_group_jobs(CONFIG, plan)
        for selected_group in ('rust_baseline', 'distfs', 'node', 'consensus', 'net',
                               'launcher_web', 'scenario_regression', 'pixel_world_bridge',
                               'cargo_tooling_contracts'):
            plan_with_group = dict(plan, groups=['baseline', selected_group])
            needs = {'select': {'result': 'success'}}
            for grp, job_name in group_jobs.items():
                needs[job_name] = {'result': 'skipped'}
            needs['baseline'] = {'result': 'success'}
            for rj in retired_jobs:
                needs[rj] = {'result': 'skipped'}
            with self.subTest(skipped_group=selected_group), self.assertRaisesRegex(
                ValueError, rf'{selected_group}: unexpected result (?:\'skipped\'|Some\("skipped"\))',
            ):
                required_result.validate(plan_with_group, needs, group_jobs, retired_jobs=retired_jobs, config_doc=CONFIG)

        inline_job = JOBS['oasis7-required']
        self.assertIn('needs: [select, fast-preflight, oasis7-test-build-candidate, oasis7-test-build-trusted]', inline_job)
        inline_cond = re.search(r'^    if: (.*?)(?=^    [a-z-]+:|\Z)', inline_job, re.M | re.S).group(1)
        inline_vals = {
            'needs.select.result': 'success',
            'needs.select.outputs.run_oasis7_required': 'true',
            'needs.oasis7-test-build-candidate.result': 'skipped',
            'needs.oasis7-test-build-trusted.result': 'skipped',
            'fromJSON(needs.select.outputs.plan).scope': 'targeted',
            'fromJSON(needs.select.outputs.plan).fast_execution_version': 1,
            'fromJSON(needs.select.outputs.plan).ordinary_execution': 'inline',
        }
        self.assertFalse(effective_job_condition(
            inline_cond, dict(inline_vals, **{'needs.fast-preflight.result': 'failure'}),
            ('success', 'failure', 'skipped', 'skipped'),
        ), 'inline oasis7-required must skip when fast-preflight fails')
        self.assertTrue(effective_job_condition(
            inline_cond, dict(inline_vals, **{'needs.fast-preflight.result': 'success'}),
            ('success', 'success', 'skipped', 'skipped'),
        ), 'inline oasis7-required must run when fast-preflight succeeds')
        self.assertTrue(effective_job_condition(
            inline_cond, dict(inline_vals, **{'needs.fast-preflight.result': 'skipped'}),
            ('success', 'skipped', 'skipped', 'skipped'),
        ), 'inline oasis7-required must run when fast-preflight is skipped')

        skip_fmt_match = re.search(
            r'OASIS7_SKIP_RUSTFMT:\s*\$\{\{\s*(.+?)\s*\}\}',
            JOBS['rust-baseline'],
        )
        self.assertIsNotNone(skip_fmt_match, 'rust-baseline must wire OASIS7_SKIP_RUSTFMT')
        skip_expr_raw = skip_fmt_match.group(1)
        for event_name, preflight_res, scope, expected_flag in (
            ('pull_request', 'success', 'targeted', '1'),
            ('pull_request', 'skipped', 'targeted', '0'),
            ('pull_request', 'success', 'full', '0'),
            ('push', 'skipped', 'targeted', '0'),
            ('schedule', 'skipped', 'explicit-full', '0'),
            ('workflow_dispatch', 'skipped', 'explicit-full', '0'),
        ):
            py_expr = skip_expr_raw
            for token, val in {
                'github.event_name': repr(event_name),
                'needs.fast-preflight.result': repr(preflight_res),
                'fromJSON(needs.select.outputs.plan).scope': repr(scope),
            }.items():
                py_expr = py_expr.replace(token, val)
            py_expr = py_expr.replace('&&', ' and ').replace('||', ' or ').replace('!=', ' != ').replace('==', ' == ')
            with self.subTest(event_name=event_name, preflight=preflight_res, scope=scope):
                self.assertEqual(eval(py_expr, {'__builtins__': {}}, {}), expected_flag)

        driver = (ROOT / 'scripts/ci-tests.sh').read_text()
        body = dict(re.findall(r'^(\w+)\(\) \{\n(.*?)^\}', driver, re.M | re.S))['run_rust_baseline']
        script = (
            'set -euo pipefail\ntier=required; required_plan=""\n'
            'ci_python=python3; driver_dir=/fixture/scripts; repo_root=/fixture\n'
            'run() { printf "run:%s\\n" "$*"; }\n'
            'run_cargo() { printf "cargo:%s\\n" "$*"; }\n'
            'run_rustsec_advisory_check() { echo advisories; }\n'
            'run_oasis7_required_clippy_for_group() { echo clippy; }\n'
            'run_standalone_tool_lockfiles_checks() { echo lockfiles; }\n'
            'run_rust_baseline() {\n' + body + '}\nrun_rust_baseline\n'
        )
        for env_override, expect_fmt in (
            ({}, True),
            ({'OASIS7_SKIP_RUSTFMT': '0'}, True),
            ({'OASIS7_SKIP_RUSTFMT': '1'}, False),
        ):
            env = dict(os.environ)
            env.pop('OASIS7_SKIP_RUSTFMT', None)
            env.update(env_override)
            res = subprocess.run(['bash', '-c', script], text=True, capture_output=True, env=env, check=True)
            lines = res.stdout.splitlines()
            self.assertEqual(
                'run:python3 -I /fixture/scripts/ci-workspace-rustfmt.py --repo-root /fixture' in lines,
                expect_fmt,
                (env_override, lines),
            )
            self.assertIn('cargo:fetch --locked', lines)
            self.assertIn('advisories', lines)
            self.assertIn('clippy', lines)

    def test_workspace_format_covers_nondefault_members_and_ignores_excluded_path_dependencies(self):
        toolchain = re.search(r'^  RUST_TOOLCHAIN: (\S+)$', RAW_WORKFLOW, re.M).group(1)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'Cargo.toml').write_text(
                '[workspace]\nmembers = ["first", "second"]\ndefault-members = ["first"]\n'
                'exclude = ["external"]\nresolver = "2"\n'
            )
            for package in ('first', 'second', 'external'):
                path = root / package
                (path / 'src').mkdir(parents=True)
                manifest = f'[package]\nname = "{package}"\nversion = "0.1.0"\nedition = "2021"\n'
                if package == 'first':
                    manifest += '[dependencies]\nexternal = { path = "../external" }\n'
                (path / 'Cargo.toml').write_text(manifest)
                (path / 'src/lib.rs').write_text('pub fn fixture() {}\n')
            second = root / 'second/src/lib.rs'
            excluded = root / 'external/src/lib.rs'
            unformatted = 'pub fn fixture( ) { }\n'
            second.write_text(unformatted)
            excluded.write_text(unformatted)
            subprocess.run(['cargo', f'+{toolchain}', 'generate-lockfile', '--offline'], cwd=root, check=True,
                           capture_output=True)
            command = [sys.executable, '-I', str(ROOT / 'scripts/ci-workspace-rustfmt.py'),
                       '--repo-root', str(root), '--toolchain', toolchain]
            first_check = subprocess.run(command, text=True, capture_output=True)
            self.assertEqual(first_check.returncode, 1, first_check.stdout + first_check.stderr)
            self.assertIn(str(second), first_check.stdout)
            self.assertNotIn(str(excluded), first_check.stdout)
            second.write_text('pub fn fixture() {}\n')
            final_check = subprocess.run(command, text=True, capture_output=True)
            self.assertEqual(final_check.returncode, 0, final_check.stdout + final_check.stderr)
            self.assertEqual(excluded.read_text(), unformatted)


if __name__ == '__main__':
    unittest.main()
