#!/usr/bin/env python3
"""Self-contained core workflow selection, projection, shared-cache, and platform-gate contract tests (part 13)."""
import hashlib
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


def project_selection(directory, plan=None, select_job=None):
    root = Path(directory)
    selection = root / 'selection.json'
    if plan is not None:
        selection.write_text(json.dumps(plan, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
    output = root / 'projection-output'
    output.unlink(missing_ok=True)
    result = subprocess.run(['bash', '-euo', 'pipefail', '-c',
        workflow_step_script(select_job or JOBS['select'], 'Publish workflow scheduling projection')],
        env=dict(os.environ, RUNNER_TEMP=str(root), GITHUB_OUTPUT=str(output)), text=True, capture_output=True)
    if result.returncode:
        raise AssertionError(result.stdout + result.stderr)
    return json.loads(dict(line.split('=', 1) for line in output.read_text().splitlines())['plan'])


def large_transport_plan():
    return dict(scope='targeted', test_policy_changed=False, execution_profile='pr-fast', fast_plan_version=1,
        fast_execution_version=1, ordinary_execution='artifact', ordinary_artifact_delivery_version=1,
        ordinary_artifact_partition_version=1, oasis7_required_packages=['oasis7_runtime'],
        custody_execution_version=1, custody_node_shards=[0, 1, 2, 3], python_control_contract_version=1,
        groups=['baseline', 'workspace_support'], source_sha='a' * 40, tested_sha='b' * 40,
        policy_sha='c' * 40, check_inventory_version=1, fast_plan_exceptions=['preserve every exception'],
        architecture=dict(version=1, mode='full', packages=[], base='c' * 40, source='a' * 40, tested='b' * 40),
        reasons=["quoted ' \" \\\n$(touch transport-must-not-execute)\nPY\n" * 4000])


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


class WorkflowCorePart13(unittest.TestCase):
    def test_current_merge_classification(self):
        from unittest.mock import patch
        gate = JOBS['required-gate']
        token = '          MERGE_GRAPH_TOKEN: ${{ github.token }}'
        self.assertEqual(RAW_WORKFLOW.count('MERGE_GRAPH_TOKEN:'), 1)
        self.assertIn(token, gate)
        self.assertNotIn(': write', gate.split('    steps:', 1)[0])
        script = workflow_step_script(gate, 'Check current PR merge job classification')
        code = script.split("<<'PY'\n", 1)[1].rsplit('\nPY', 1)[0]
        self.assertNotIn("git/ref/pull/", code)
        scope = {"__name__": "fixture"}
        exec(code, scope)
        waiter = (ROOT / 'scripts/governance/wait-pr-ci.py').read_text()
        scope['classify'](RAW_WORKFLOW, waiter)
        with self.assertRaisesRegex(SystemExit, 'ordinary-cache-retry'):
            scope['classify'](RAW_WORKFLOW, waiter.replace(', "ordinary-cache-retry"', ''))
        with self.assertRaisesRegex(SystemExit, 'workflow-governance'):
            scope['classify'](RAW_WORKFLOW.replace(', workflow-governance, fleet-health', ', fleet-health'), waiter)

        with self.assertRaisesRegex(SystemExit, 'display mismatch'):
            scope['classify'](RAW_WORKFLOW.replace('Windows client library qualification', 'Renamed'), waiter)

        with tempfile.TemporaryDirectory() as directory, patch('time.sleep'):
            root = Path(directory)
            def git(*args):
                return subprocess.check_output(['git', *args], cwd=root, text=True).strip()

            git('init', '-q', '-b', 'main')
            git('config', 'user.name', 'fixture')
            git('config', 'user.email', 'fixture@example.invalid')
            git('config', 'uploadpack.allowFilter', 'true')
            workflow = root / '.github/workflows/rust.yml'
            registry = root / 'scripts/governance/wait-pr-ci.py'
            for path, content in [(workflow, RAW_WORKFLOW), (registry, waiter)]:
                path.parent.mkdir(parents=True)
                path.write_text(content)
            git('add', '.')
            git('commit', '-qm', 'base')
            git('switch', '-qc', 'topic')
            workflow.write_text('# PR change\n' + RAW_WORKFLOW)
            git('commit', '-qam', 'PR')
            head = git('rev-parse', 'HEAD')
            ref = 'refs/pull/42/head'
            git('update-ref', ref, head)
            git('switch', '-q', 'main')
            git('commit', '--allow-empty', '-qm', 'unrelated main advance')
            check = scope['check_merge']
            original = subprocess.check_output
            probes = []
            def advance_once(args, **kwargs):
                if args[:2] == ['git', 'ls-remote']:
                    probes.append(args)
                    if len(probes) == 1:
                        raise subprocess.TimeoutExpired(args, 45)
                    if len(probes) == 2:
                        git('commit', '--allow-empty', '-qm', 'advance while checking')
                return original(args, **kwargs)

            with patch.object(subprocess, 'check_output', side_effect=advance_once):
                check(root.as_uri(), ref, head)
            self.assertEqual(len(probes), 3)
            with self.assertRaisesRegex(SystemExit, 'PR head changed'):
                check(root.as_uri(), ref, 'a' * 40)
            registry.write_text(waiter.replace(', "ordinary-cache-retry"', ''))
            git('commit', '-qam', 'main changes classification')
            with self.assertRaisesRegex(SystemExit, 'ordinary-cache-retry'):
                check(root.as_uri(), ref, head)
            workflow.write_text('# conflicting main change\n' + RAW_WORKFLOW)
            git('commit', '-qam', 'main conflicts with PR')
            with self.assertRaisesRegex(SystemExit, 'PR conflicts'):
                check(root.as_uri(), ref, head)

    def shared_cache_workflow(self):
        path = ROOT / '.github/workflows/rust-cache.yml'
        self.assertTrue(path.is_file(), 'dependency warming must have an independent workflow')
        workflow = path.read_text()
        return workflow, workflow_jobs(workflow).get('shared-native-cache')

    def run_selection(self, directory, *, event='schedule', candidate=False, source_ref='',
                      ref=None, policy_config=None, candidate_config=None, omit_engine=False):
        """Execute the real workflow shell against immutable local Git fixtures."""
        repo = Path(directory) / 'repo'
        repo.mkdir()
        subprocess.run(['git', 'init', '-q', '-b', 'main', str(repo)], check=True)
        def git(*args):
            return subprocess.check_output(['git', '-C', str(repo), *args], text=True).strip()
        git('config', 'user.name', 'CI fixture')
        git('config', 'user.email', 'fixture@example.invalid')
        (repo / 'scripts').mkdir()
        for name in ('ci-required-scope.json', 'ci-ordinary-harness-costs.json', 'ci-formal-process-suites.json'):
            if (ROOT / 'scripts' / name).is_file():
                (repo / 'scripts' / name).write_bytes((ROOT / 'scripts' / name).read_bytes())
        if not omit_engine:
            import shutil
            for rel in ('ci/policy.toml', 'third_party/oasis7-ci', 'scripts/governance', 'rust-toolchain.toml'):
                src, dst = ROOT / rel, repo / rel
                dst.parent.mkdir(parents=True, exist_ok=True)
                shutil.copytree(src, dst, dirs_exist_ok=True) if src.is_dir() else dst.write_bytes(src.read_bytes())
            (repo / 'Cargo.toml').write_text('[workspace]\nmembers = ["crates/oasis7_world_state"]\nresolver = "2"\n', encoding='utf-8')
            (repo / 'Cargo.lock').write_text('version = 3\n', encoding='utf-8')
            (repo / 'crates/oasis7_world_state/src').mkdir(parents=True)
            (repo / 'crates/oasis7_world_state/Cargo.toml').write_text(
                '[package]\nname = "oasis7_world_state"\nversion = "0.1.0"\nedition = "2024"\n'
                '[package.metadata.ci]\nschema_version = 1\nring = "L0"\n'
                'required_lanes = ["oasis7-required", "clippy-strict", "unit-tests"]\n', encoding='utf-8')
            (repo / 'crates/oasis7_world_state/src/lib.rs').write_text('pub fn v() -> u8 { 0 }\n', encoding='utf-8')
        if policy_config is not None:
            (repo / 'scripts/ci-required-scope.json').write_text(json.dumps(policy_config))
        (repo / 'scripts/ci-full-result.py').write_text('# producer is not executed by selection\n'); (repo / 'scripts/ci-tests.sh').write_text('echo trusted\n')
        git('add', '.')
        git('commit', '-qm', 'trusted policy')
        policy = git('rev-parse', 'HEAD')
        git('remote', 'add', 'origin', str(repo))
        git('checkout', '-qb', 'candidate')
        (repo / 'README.md').write_text('candidate behavior\n')
        if (ROOT / 'scripts/plan-rust-required-scope.py').is_file(): (repo / 'scripts/plan-rust-required-scope.py').write_text("raise SystemExit('untrusted candidate planner executed')\n"); (repo / 'scripts/ci-python-control-contracts.py').write_text("raise SystemExit('untrusted candidate control authority executed')\n")
        else: (repo / 'scripts/ci-tests.sh').write_text('echo untrusted candidate driver executed; exit 1\n')
        if candidate_config is not None:
            (repo / 'scripts/ci-required-scope.json').write_text(json.dumps(candidate_config))
        git('add', '.')
        git('commit', '-qm', 'candidate')
        source = git('rev-parse', 'HEAD')
        if not candidate and not source_ref:
            git('checkout', '-q', 'main')
            source = policy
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

    def test_candidate_dispatch_rejects_current_policy_missing_sibling_engine(self):
        with tempfile.TemporaryDirectory() as directory:
            result, values, plan, _, _ = self.run_selection(
                directory, event='workflow_dispatch', candidate=True, omit_engine=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertTrue('missing sibling ci_engine' in result.stderr or ('missing' in result.stderr and 'ci/policy.toml' in result.stderr), result.stderr)
            self.assertFalse(values)
            self.assertIsNone(plan)
            self.assertFalse((Path(directory) / 'selection.json').exists())

    def test_component_image_writer_runs_only_for_current_main_cache_events(self):
        workflow, _ = self.shared_cache_workflow()
        job = workflow_jobs(workflow)['rust-image-component-cache']
        supports_image_support = ('plan-image-component-cache' in workflow_jobs(workflow)
                                  or 'image-support' in workflow.split('jobs:', 1)[0])
        expression = ' '.join(job.split('    if:', 1)[1].split('    strategy:', 1)[0]
                              .strip().removeprefix('>-').split())
        for event, ref, matching, mode, repository in itertools.product(
                ('schedule', 'workflow_dispatch', 'pull_request', 'push', 'workflow_run'),
                ('refs/heads/main', 'refs/heads/topic', 'refs/pull/1/merge', 'refs/tags/v1'),
                (True, False), ('full', 'image-native', 'image-support', 'pr-fast', ''), ('nil-studio/oasis7', 'fork/oasis7')):
            values = {'github.event_name': event, 'github.ref': ref, 'github.workflow_sha': 'a',
                      'github.sha': 'a' if matching else 'b', 'inputs.run_mode': mode, 'github.repository': repository}
            predicate = expression
            for token, value in values.items():
                predicate = predicate.replace(token, repr(value))
            with self.subTest(event=event, ref=ref, matching=matching, mode=mode):
                self.assertEqual(eval(predicate.replace('&&', ' and ').replace('||', ' or '), {'__builtins__': {}}, {}),
                    ref == 'refs/heads/main' and matching and (event in ('push', 'schedule')
                    or event == 'workflow_dispatch' and (mode in ('full', 'image-native')
                        or mode == 'image-support' and repository == 'nil-studio/oasis7' and supports_image_support)))

    def test_component_cache_planner_runs_the_complete_or_support_only_matrix(self):
        workflow, _ = self.shared_cache_workflow()
        jobs = workflow_jobs(workflow)
        planner = jobs.get('plan-image-component-cache')
        writer = jobs['rust-image-component-cache']
        if planner is None:
            if 'fromJSON(' in writer:
                self.assertIn('image-support', workflow.split('jobs:', 1)[0])
                include_expr = writer.split('        include:', 1)[1].split('\n    runs-on:', 1)[0]
                include_expr = ' '.join(include_expr.strip().removeprefix('>-').split())
                self.assertTrue(include_expr.startswith('${{') and include_expr.endswith('}}'))
                inner = include_expr[3:-2].strip()
                full_rows = None
                for mode in ('', 'full', 'image-native', 'image-support'):
                    expr = inner.replace('inputs.run_mode', repr(mode)).replace('&&', ' and ').replace('||', ' or ')
                    rows = eval(expr, {'__builtins__': {}}, {'fromJSON': json.loads})
                    profiles = [row['profile'] for row in rows]
                    if mode == 'image-support':
                        self.assertEqual(profiles, ['support'])
                        self.assertEqual(rows, [row for row in full_rows if row['profile'] == 'support'])
                    else:
                        self.assertEqual(profiles, ['native', 'node', 'net', 'tooling', 'support'])
                        full_rows = rows
                return
            self.assertNotIn('image-support', workflow.split('jobs:', 1)[0])
            self.assertIn('matrix:\n        include:\n', writer)
            self.assertEqual(re.findall(r'^          - profile: ([a-z]+)$', writer, re.M),
                             ['native', 'net', 'support'])
            return
        predicate = lambda job: ' '.join(job.split('    if: >-\n', 1)[1].split('\n    ', 1)[0].split())
        self.assertEqual(predicate(planner), predicate(writer))
        script = textwrap.dedent(planner.split('        run: |\n', 1)[1]).strip()
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / 'output'
            for mode in ('', 'full', 'image-native', 'image-support'):
                output.write_text('')
                subprocess.run(['bash', '-e', '-c', script], check=True,
                               env=os.environ | {'MODE': mode, 'GITHUB_OUTPUT': str(output)})
                rows = json.loads(output.read_text().removeprefix('rows='))
                profiles = [row['profile'] for row in rows]
                if mode == 'image-support':
                    self.assertEqual(profiles, ['support'])
                    self.assertEqual(rows, [row for row in full_rows if row['profile'] == 'support'])
                else:
                    self.assertEqual(profiles, ['native', 'node', 'net', 'launcher', 'tooling', 'support'])
                    full_rows = rows

    def test_support_timeout_uses_the_real_projected_policy_boolean_and_bound_handoff(self):
        for workflow in (RAW_WORKFLOW, FULL_RAW_WORKFLOW):
            jobs = workflow_jobs(workflow_contract_view(workflow))
            gate = jobs.get('required-gate', jobs.get('explicit-full-gate'))
            guard = workflow_step_script(gate, 'Validate complete selection handoff')
            timeout = re.search(r'^    timeout-minutes: (.+)$', jobs['workspace-support-other'], re.M)[1]
            condition, heavy, ordinary = re.fullmatch(
                r"\$\{\{\s*(.*?)\s*&& (\d+) \|\| (\d+)\s*\}\}", timeout).groups()
            with tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                def invoke(projected, plan):
                    return subprocess.run(['bash', '-euo', 'pipefail', '-c', guard],
                        env=dict(os.environ, RUNNER_TEMP=directory,
                                 SOURCE_SHA=plan['source_sha'], TESTED_SHA=plan['tested_sha'],
                                 POLICY_SHA=plan['policy_sha'], WORKFLOW_PLAN=json.dumps(projected)),
                        text=True, capture_output=True)
                for policy in (True, False, 'absent'):
                    plan = large_transport_plan()
                    if policy == 'absent': plan.pop('test_policy_changed')
                    else: plan['test_policy_changed'] = policy
                    projected = project_selection(root, plan, jobs['select'])
                    self.assertEqual(projected.get('test_policy_changed'), plan.get('test_policy_changed'))
                    self.assertEqual('test_policy_changed' in projected, 'test_policy_changed' in plan)
                    self.assertEqual(invoke(projected, plan).returncode, 0)
                    for lane in ('image', 'image-rest', 'image-action-seed', 'host', 'signer-image'):
                        values = {'matrix.execution': lane,
                                  'fromJSON(needs.select.outputs.plan).scope': projected['scope'],
                                  'fromJSON(needs.select.outputs.plan).test_policy_changed': projected.get('test_policy_changed'),
                                  'true': True}
                        actual = int(heavy) if effective_job_condition(condition, values, []) else int(ordinary)
                        self.assertEqual(actual, 60 if lane in ('image', 'image-rest') and policy is True else 35)
                    changed = dict(projected)
                    if policy == 'absent': changed['test_policy_changed'] = False
                    else: changed['test_policy_changed'] = not policy
                    self.assertNotEqual(invoke(changed, plan).returncode, 0)
                    if policy != 'absent':
                        self.assertNotEqual(invoke({k: v for k, v in projected.items() if k != 'test_policy_changed'}, plan).returncode, 0)
                    for identity in ('source_sha', 'tested_sha', 'policy_sha'):
                        self.assertNotEqual(invoke(projected | {identity: '0' * 40}, plan).returncode, 0)
                    raw = (root / 'selection.json').read_bytes()
                    (root / 'selection.json').write_bytes(raw + b' ')
                    self.assertNotEqual(invoke(projected, plan).returncode, 0)
                for invalid in (1, 'true', None):
                    plan = large_transport_plan() | {'test_policy_changed': invalid}
                    with self.assertRaises(AssertionError):
                        project_selection(root, plan, jobs['select'])
                    valid = project_selection(root, large_transport_plan(), jobs['select'])
                    raw = json.dumps(plan).encode()
                    (root / 'selection.json').write_bytes(raw)
                    invalid_projection = valid | {'test_policy_changed': invalid,
                        'selection_sha256': hashlib.sha256(raw).hexdigest()}
                    self.assertNotEqual(invoke(invalid_projection, plan).returncode, 0)

    def test_large_workflow_projection_preserves_fields_and_binds_complete_file_and_identity(self):
        fields = {'scope', 'test_policy_changed', 'execution_profile', 'fast_plan_version', 'fast_execution_version',
                  'ordinary_execution', 'ordinary_artifact_delivery_version', 'ordinary_artifact_partition_version',
                  'oasis7_required_packages', 'custody_execution_version', 'custody_node_shards',
                  'python_control_contract_version', 'groups', 'source_sha', 'tested_sha', 'policy_sha',
                  'check_inventory_version', 'fast_plan_exceptions'}
        consumers = set(re.findall(r'fromJSON\(needs\.select\.outputs\.plan\)\.([A-Za-z0-9_]+)', RAW_WORKFLOW))
        fleet_subcontract_fields = {'fleet_health_subcontracts_version', 'fleet_health_oses', 'fleet_health_checks'}
        self.assertLessEqual(consumers, fields | fleet_subcontract_fields | {
            'ordinary_dynamic_partition_version', 'ordinary_controls_in_rust_baseline_version',
            'ordinary_main_fast_cache_writer_version',
            'contract_job_consolidation_version', 'command_center_offline_version',
            'native_domain_consolidation_version', 'workspace_support_direct_gate_version',
            'custody_compile_proof_version', 'custody_policy_tests_version', 'selection_sha256'})
        self.assertIn('plan: ${{ steps.workflow-plan.outputs.plan }}', JOBS['select'])
        guard = workflow_step_script(JOBS['required-gate'], 'Validate complete selection handoff')
        self.assertEqual(guard, workflow_step_script(JOBS['explicit-full-gate'], 'Validate complete selection handoff'))
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            plan = large_transport_plan()
            projected = project_selection(root, plan)
            raw = (root / 'selection.json').read_bytes()
            self.assertGreater(len(raw), 128 * 1024)
            self.assertLess(len(json.dumps(projected).encode()), 16 * 1024)
            self.assertEqual(set(projected), fields | {'workflow_projection_version', 'selection_sha256'})
            self.assertEqual({key: projected[key] for key in fields}, {key: plan[key] for key in fields})
            self.assertEqual(project_selection(root), projected)
            self.assertEqual((root / 'selection.json').read_bytes(), raw)
            environment = dict(os.environ, RUNNER_TEMP=directory, SOURCE_SHA=plan['source_sha'],
                               TESTED_SHA=plan['tested_sha'], POLICY_SHA=plan['policy_sha'])
            def invoke(value):
                return subprocess.run(['bash', '-euo', 'pipefail', '-c', guard], cwd=root,
                    env=dict(environment, WORKFLOW_PLAN=json.dumps(value)), text=True, capture_output=True)
            result = invoke(projected)
            self.assertEqual(result.returncode, 0, result.stderr)
            if fleet_subcontract_fields.intersection(consumers):
                fleet_extra = {
                    'fleet_health_subcontracts_version': 1,
                    'fleet_health_checks': ['macos_signer'],
                    'fleet_health_oses': ['macos-15'],
                }
                fleet_projected = project_selection(root, plan | fleet_extra)
                for key, expected_val in fleet_extra.items():
                    self.assertEqual(fleet_projected.get(key), expected_val)
                fleet_result = invoke(fleet_projected)
                self.assertEqual(fleet_result.returncode, 0, fleet_result.stderr)
                self.assertNotEqual(invoke(fleet_projected | {'fleet_health_oses': ['windows-2022']}).returncode, 0)
                project_selection(root, plan)
            for key in fields:
                for broken in ({k: v for k, v in projected.items() if k != key},
                               projected | {key: {'changed': True}}):
                    with self.subTest(field=key, missing=key not in broken):
                        self.assertNotEqual(invoke(broken).returncode, 0)
            for change in ({'workflow_projection_version': True}, {'selection_sha256': '0' * 64},
                           {'unknown_projection_field': 1}, {'fast_plan_version': True}):
                self.assertNotEqual(invoke(projected | change).returncode, 0)
            (root / 'selection.json').write_bytes(raw + b' ')
            self.assertNotEqual(invoke(projected).returncode, 0)
            for key in ('source_sha', 'tested_sha', 'policy_sha'):
                with self.subTest(identity=key):
                    changed = project_selection(root, plan | {key: '0' * 40})
                    self.assertNotEqual(invoke(changed).returncode, 0)
            legacy = {key: plan[key] for key in ('scope', 'groups', 'architecture', 'reasons')}
            old = project_selection(root, legacy)
            result = invoke(old)
            self.assertEqual(result.returncode, 0, result.stderr)
            for change in ({'base': '0' * 40}, {'source': None}, {'tested': '0' * 40}):
                changed = project_selection(root, legacy | {'architecture': legacy['architecture'] | change})
                self.assertNotEqual(invoke(changed).returncode, 0)
            changed = project_selection(root, {key: value for key, value in legacy.items() if key != 'architecture'})
            self.assertNotEqual(invoke(changed).returncode, 0)
            (root / 'selection.json').unlink()
            self.assertNotEqual(invoke(projected).returncode, 0)
            self.assertFalse((root / 'transport-must-not-execute').exists())

    def test_manual_and_scheduled_selection_expands_complete_fixed_inventory(self):
        for event in ('workflow_dispatch', 'schedule'):
            with self.subTest(event=event), tempfile.TemporaryDirectory() as directory:
                result, values, plan, policy, source = self.run_selection(directory, event=event)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(set(plan['groups']), set(CONFIG['groups']))
                self.assertEqual(plan['scope'], 'explicit-full')
                self.assertEqual(plan['source_sha'], source)
                self.assertEqual(plan['tested_sha'], source)
                self.assertEqual(plan['policy_sha'], policy)
                self.assertEqual(values['trusted_source'], 'true')
                for group in CONFIG['groups']:
                    self.assertEqual(values['run_' + group], 'true')
        with tempfile.TemporaryDirectory() as directory:
            result, values, plan, policy, source = self.run_selection(directory, event='workflow_dispatch', source_ref='candidate')
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertNotEqual(source, policy)
            self.assertEqual(plan['source_sha'], source)
            self.assertEqual(plan['policy_sha'], policy)
            self.assertEqual(values['trusted_source'], 'false')

    def test_selection_artifacts_preserve_the_select_attempt_on_failed_job_reruns(self):
        job = JOBS['select']
        step = job.split('      - id: selection-artifacts\n', 1)[1].split('      - uses:', 1)[0]
        script = textwrap.dedent(step.split('        run: |\n', 1)[1])
        attempts = []
        with tempfile.TemporaryDirectory() as directory:
            for attempt in (1, 2):
                output = Path(directory) / str(attempt)
                result = subprocess.run(['bash', '-euo', 'pipefail', '-c', script],
                    env=dict(os.environ, GITHUB_RUN_ID='123', GITHUB_RUN_ATTEMPT=str(attempt),
                             GITHUB_OUTPUT=str(output)), text=True, capture_output=True)
                self.assertEqual(result.returncode, 0, result.stderr)
                names = dict(line.split('=', 1) for line in output.read_text().splitlines())
                self.assertEqual(names, {'selection_artifact': f'ci-selection-123-{attempt}',
                                         'authority_artifact': f'ci-authority-123-{attempt}'})
                attempts.append(names)
        self.assertNotEqual(attempts[0], attempts[1])
        for kind in ('selection', 'authority'):
            output = kind + '_artifact'
            self.assertIn(f'{output}: ${{{{ steps.selection-artifacts.outputs.{output} }}}}', job)
            self.assertIn(f'name: ${{{{ steps.selection-artifacts.outputs.{output} }}}}', job)
            consumers = [body for name, body in JOBS.items() if name != 'select'
                         and f'needs.select.outputs.{output}' in body]
            self.assertTrue(consumers)
            for body in consumers:
                self.assertIn(f'name: ${{{{ needs.select.outputs.{output} }}}}', body)
                self.assertNotIn(f'name: ci-{kind}-${{{{ github.run_id }}}}', body)

    def test_shared_cache_workflow_is_independent_of_full_validation(self):
        workflow, writer = self.shared_cache_workflow()
        self.assertNotIn('shared-native-cache', JOBS)
        if writer is not None:
            self.assertNotIn('needs:', writer.split('    steps:', 1)[0])
            writer_timeout = re.search(r'^    timeout-minutes:\s*(\d+)\s*$', writer.split('    steps:', 1)[0], re.M)
            self.assertIsNotNone(writer_timeout)
            self.assertGreater(int(writer_timeout.group(1)), 0)
            self.assertLessEqual(int(writer_timeout.group(1)), 150)
            self.assertIn('permissions:\n      contents: read\n      actions: read', writer)
        else:
            for job_name, job_body in workflow_jobs(workflow).items():
                self.assertNotIn('needs:', job_body.split('    steps:', 1)[0], job_name)
                job_timeout = re.search(r'^    timeout-minutes:\s*(\d+)\s*$', job_body.split('    steps:', 1)[0], re.M)
                self.assertIsNotNone(job_timeout, job_name)
                self.assertGreater(int(job_timeout.group(1)), 0, job_name)
                self.assertLessEqual(int(job_timeout.group(1)), 150, job_name)
                self.assertIn('actions: read', job_body, job_name)
        self.assertIn('group: ci-shared-native-cache-main', workflow)
        self.assertIn('cancel-in-progress: false', workflow)
        self.assertNotIn('ci-shared-native-cache-main', WORKFLOW)
        self.assertNotIn('actions: write', workflow)
        for forbidden in ('ci-full-result.py', 'ci-required-result.py',
                          'actions/upload-artifact@', 'actions/download-artifact@',
                          'full-extended', 'OASIS7_CI_TEST_BUNDLE'):
            self.assertNotIn(forbidden, workflow)
        for name in ('required-gate', 'explicit-full-gate'):
            self.assertNotIn('shared-native-cache', JOBS[name])
            self.assertNotIn('rust-cache.yml', JOBS[name])
        for name in ('full-regression', 'candidate-full-regression'):
            job = JOBS[name]
            self.assertIn('timeout-minutes: 210', job)
            entrypoint = './scripts/ci-tests.sh full-extended'
            if name == 'full-regression' and 'scripts/ci-trusted-full-regression.py full "$SOURCE_SHA"' in job:
                self.assertIn("['./scripts/ci-tests.sh', 'full-extended']",
                              (ROOT / 'scripts/ci-trusted-full-regression.py').read_text())
                entrypoint = 'scripts/ci-trusted-full-regression.py full "$SOURCE_SHA"'
            self.assertIn(entrypoint, job)
            self.assertNotIn('cache-native', job)
            self.assertNotIn('dependency-cache-tools', job)
            cache = next(step for step in re.findall(r'^      - .*?(?=^      - |\Z)', job, re.M | re.S)
                         if 'uses: Swatinem/rust-cache@' in step)
            if name == 'candidate-full-regression':
                self.assertIn('save-if: false', cache)
                self.assertNotIn('GH_TOKEN:', cache)
            else:
                self.assertIn("GH_TOKEN: ${{ matrix.shard == 'core' && github.token || '' }}", cache)
                self.assertIn("job.status == 'success' && matrix.shard == 'core'", cache)
                self.assertIn("needs.select.outputs.source_sha == github.sha", cache)
                self.assertIn("OASIS7_DEPENDENCY_CACHE_FAMILY: full-regression", cache)
                self.assertIn("NODE_OPTIONS: ${{ steps.full-cache-tools.outputs.node_options }}", cache)
            full = next(step for step in re.findall(r'^      - .*?(?=^      - |\Z)', job, re.M | re.S)
                        if entrypoint in step)
            self.assertNotIn('if:', full)
            self.assertNotIn('continue-on-error:', full)

    def test_dependency_admission_is_local_to_the_two_cache_actions(self):
        admission = (ROOT / 'scripts/ci-rust-cache-admission.py').read_text()
        revision = re.search(r"^ACTION_REVISION = '([0-9a-f]{40})'$", admission, re.M)
        self.assertIsNotNone(revision)
        # Tar-before-reserve behavior was verified on this exact upstream
        # package. A pin upgrade must review/update the guard and this contract.
        self.assertEqual(revision[1], 'd1527c8f67ef9af357290475d4af4b0fab8f12e0')
        ecs_text = (ROOT / '.github/workflows/ecs-packages.yml').read_text()
        ecs_jobs = workflow_jobs(ecs_text)
        cache_workflow, shared_writer = self.shared_cache_workflow()
        dual_ecs = 'OASIS7_DEPENDENCY_CACHE_FAMILY: ecs-image\n' in ecs_jobs['native-trusted']
        lanes = [(shared_writer, 'shared-native', 'CI_CACHE_REPOSITORY_BUDGET_BYTES')] if shared_writer is not None else []
        candidate = ecs_jobs['native']
        if 'container: &ecs-native-container' in candidate:
            self.assertIn('cache-mode: read', candidate)
            restore, = [step for step in re.findall(r'^      - .*?(?=^      - |\Z)', candidate, re.M | re.S)
                        if 'uses: Swatinem/rust-cache@' in step and "if: github.job == 'native' &&" in step]
            self.assertIn('uses: Swatinem/rust-cache@' + revision[1], restore)
            self.assertIn('save-if: false', restore)
            self.assertIn('cache-on-failure: false', restore)
            self.assertNotIn('GH_TOKEN:', restore)
        else:
            lanes.append((candidate, 'ecs', 'ECS_CACHE_REPOSITORY_BUDGET_BYTES'))
        if not dual_ecs:
            lanes.append((ecs_jobs['native-trusted'], 'ecs', 'ECS_CACHE_REPOSITORY_BUDGET_BYTES'))
        else:
            steps = re.findall(r'^      - .*?(?=^      - |\Z)', ecs_jobs['native-trusted'], re.M | re.S)
            install, = [step for step in steps if 'id: image-dependency-cache-tools\n' in step]
            _, image = [step for step in steps if 'uses: Swatinem/rust-cache@' in step]
            self.assertIn("if: github.job == 'native-trusted'\n", install)
            self.assertIn('continue-on-error: true', install)
            self.assertIn('run: /usr/bin/python3 scripts/ci-rust-cache-admission.py install-release\n', install)
            self.assertNotIn('GITHUB_PATH', install)
            self.assertIn('uses: Swatinem/rust-cache@' + revision[1] + ' # v2', image)
            self.assertLess(steps.index(install), steps.index(image))
            self.assertIn('OASIS7_DEPENDENCY_CACHE_BUDGET_BYTES: ${{ env.ECS_CACHE_REPOSITORY_BUDGET_BYTES }}', image)
            self.assertIn('GH_TOKEN: ${{ github.token }}', image)
            self.assertIn('cache-on-failure: false', image)
            self.assertNotIn('lookup-only:', image)
            for step in steps:
                if step != image:
                    self.assertNotIn('steps.image-dependency-cache-tools.outputs.node_options', step)
                    self.assertNotIn('steps.image-dependency-cache-tools.outputs.python', step)
        for job, family, budget in lanes:
            with self.subTest(family=family, trusted='cache-mode: write' in job):
                steps = re.findall(r'^      - .*?(?=^      - |\Z)', job, re.M | re.S)
                installs = [step for step in steps if 'id: dependency-cache-tools\n' in step]
                self.assertEqual(len(installs), 1)
                install = installs[0]
                self.assertIn('continue-on-error: true', install)
                self.assertIn('run: python3 scripts/ci-rust-cache-admission.py install', install)
                self.assertNotIn('GITHUB_PATH', install)
                cache = next(step for step in steps if 'uses: Swatinem/rust-cache@' in step)
                self.assertIn('uses: Swatinem/rust-cache@' + revision[1] + ' # v2', cache)
                self.assertLess(steps.index(install), steps.index(cache))
                self.assertIn("steps.dependency-cache-tools.outcome == 'success'", cache)
                self.assertIn('PATH: ${{ steps.dependency-cache-tools.outputs.path }}', cache)
                self.assertIn('OASIS7_DEPENDENCY_CACHE_FAMILY: ' + family, cache)
                self.assertIn('OASIS7_DEPENDENCY_CACHE_BUDGET_BYTES: ${{ env.' + budget + ' }}', cache)
                self.assertIn('GH_TOKEN: ${{ github.token }}', cache)
                self.assertIn('cache-on-failure: false', cache)
                self.assertNotIn('lookup-only:', cache)
                condition = re.search(r'^        if: (.*)$', cache, re.M).group(1)
                for outcome in ('success', 'failure', 'skipped', 'cancelled'):
                    for has_toolchains in (False, True):
                        for skip in ('false', 'true'):
                            predicate = condition.replace('steps.dependency-cache-tools.outcome', repr(outcome))
                            predicate = predicate.replace('steps.cache-idempotency.outputs.skip', repr(skip))
                            if dual_ecs and family == 'ecs':
                                predicate = predicate.replace('github.job', repr('native'))
                            predicate = predicate.replace("hashFiles('scripts/ci-rust-cache-toolchains.py')",
                                                          repr('hash' if has_toolchains else ''))
                            allowed = eval(predicate.replace('&&', ' and '), {'__builtins__': {}}, {})
                            expected_skip = (skip != 'true') if 'steps.cache-idempotency.outputs.skip' in condition else True
                            self.assertEqual(allowed, expected_skip and outcome == 'success' and (family != 'ecs' or has_toolchains))
                for step in steps:
                    if step != cache:
                        self.assertNotIn('steps.dependency-cache-tools.outputs.path', step)
                        if not (dual_ecs and family == 'ecs' and 'OASIS7_DEPENDENCY_CACHE_FAMILY: ecs-image\n' in step):
                            self.assertNotIn('OASIS7_DEPENDENCY_CACHE_', step)
                self.assertNotIn('steps.dependency-cache-tools.outputs.path', job.split('    steps:', 1)[0])
        if shared_writer is not None:
            self.assertIn('permissions:\n      contents: read\n      actions: read', shared_writer)
        # Native uses one optional installer. The migrated Web lane also has
        # its optional Node installer and restore/save action, checked below.
        migrated = 'web-wasm-cache' in workflow_jobs(cache_workflow)
        expected_continue = (3 if shared_writer is not None else 2) if migrated else (1 if shared_writer is not None else 0)
        self.assertEqual(cache_workflow.count('continue-on-error:'), expected_continue)
        self.assertNotIn('dependency-cache-tools', JOBS['full-regression'])
        self.assertNotIn('dependency-cache-tools', JOBS['candidate-full-regression'])
        self.assertNotIn('dependency-cache-tools', ecs_jobs['web'])
        governance = (ROOT / 'scripts/ci-tests.sh').read_text().split(
            'run_workflow_governance_baseline_contract_tests() {', 1)[1].split('\n}', 1)[0]
        self.assertEqual(CONFIG['workflow_governance_python_tests'].count('scripts/tests/ci-rust-cache-admission.test.py'), 1)

    def test_dependency_save_inputs_reject_step_only_status_functions(self):
        # GitHub permits status functions in step `if`, not action inputs.
        # The `job` context is available in `with`, so save-if uses job.status.
        ecs_jobs = workflow_jobs((ROOT / '.github/workflows/ecs-packages.yml').read_text())
        _, shared_writer = self.shared_cache_workflow()
        targets = [('native', ecs_jobs['native']), ('native-trusted', ecs_jobs['native-trusted'])]
        if shared_writer is not None:
            targets.insert(0, ('shared-native-cache', shared_writer))
        for name, job in targets:
            caches = [step for step in re.findall(r'^      - .*?(?=^      - |\Z)', job, re.M | re.S)
                      if 'uses: Swatinem/rust-cache@' in step]
            if name in ('native', 'native-trusted') and len(caches) == 2:
                host, image = caches
                self.assertIn('save-if: false\n', host)
                caches = [image]
            self.assertEqual(len(caches), 1, name)
            save = re.search(r'          save-if: \$\{\{ (.*?) \}\}', caches[0])
            self.assertIsNotNone(save, name)
            with self.subTest(job=name):
                self.assertNotRegex(save.group(1), r'(?i)\b(?:always|cancelled|failure|success)\s*\(')

    def test_shared_cache_is_populated_completely_before_successful_save(self):
        _, writer = self.shared_cache_workflow()
        if writer is not None:
            steps = re.findall(r'^      - .*?(?=^      - |\Z)', writer, re.M | re.S)
            cache = next(step for step in steps if 'uses: Swatinem/rust-cache@' in step)
            self.assertIn('id: native-cache', cache)
            self.assertIn('cache-on-failure: false', cache)
            self.assertNotIn('save-if: false', cache)
            completion = next(step for step in steps if 'name: Complete shared native cache\n' in step)
            self.assertIn('./scripts/ci-tests.sh cache-native', completion)
            self.assertNotIn('continue-on-error', completion)
            self.assertLess(steps.index(cache), steps.index(completion))
            condition = re.search(r'^        if: (.*)$', completion, re.M)[1]
            for skip in ('false', 'true'):
                for hit in ('true', 'false', '', 'unknown'):
                    with self.subTest(skip=skip, cache_hit=hit):
                        expression = condition.replace('steps.native-cache.outputs.cache-hit', repr(hit)).replace(
                            'steps.cache-idempotency.outputs.skip', repr(skip)).replace('&&', ' and ')
                        self.assertEqual(eval(expression, {'__builtins__': {}}, {}), skip != 'true' and hit != 'true')
            self.assertNotIn('full-extended', writer)
        for name, job in JOBS.items():
            if 'shared-key: ci-shared-native-trusted-v4' in job:
                self.assertIn('save-if: false', job, name)
                # Full validation still writes tool caches; the ordinary producer
                # writes its workspace snapshot, not shared dependencies.
                if name not in ('full-regression', 'oasis7-test-build-trusted'):
                    self.assertNotIn('cache-mode: write', job, name)

    def test_shared_cache_normalization_runs_after_install_before_restore(self):
        _, shared_writer = self.shared_cache_workflow()
        targets = list(JOBS.items())
        if shared_writer is not None:
            targets.append(('shared-native-cache', shared_writer))
        for name, job in targets:
            if re.search(r'shared-key: (?:ci-shared-native-trusted-v4|ci-formal-(?:debug|endpoint)-deps-trusted-v1)\n', job):
                if 'runs-on: windows-2022\n' in job:
                    # ci-rust-cache-toolchains.py enforces RUNNER_OS == 'Linux'; Windows jobs
                    # install the pinned toolchain before read-only rust-cache without invoking it.
                    self.assertIn('rustup default "$RUST_TOOLCHAIN"', job, name)
                    self.assertLess(job.index('rustup default "$RUST_TOOLCHAIN"'),
                                    job.index('uses: Swatinem/rust-cache@'), name)
                    self.assertNotIn('ci-rust-cache-toolchains.py', job, name)
                    continue
                prepare = job.index('python3 scripts/ci-rust-cache-toolchains.py')
                self.assertIn('"$RUST_TOOLCHAIN" "$OASIS7_WASM_TOOLCHAIN"', job, name)
                self.assertLess(job.index('rustup default'), prepare, name)
                self.assertLess(prepare, job.index('uses: Swatinem/rust-cache@'), name)

    def test_platform_product_jobs_still_gate(self):
        if 'windows-rollout' in JOBS:
            self.assertIn('runs-on: windows-2022', JOBS['windows-rollout'])
            self.assertIn('p2p-public-testnet-package-rollout.test.sh', JOBS['windows-rollout'])
        self.assertIn('testnet-packages-macos-arm64-contract.test.sh', JOBS['baseline'])
        if 'macos-package-contract' in JOBS:
            self.assertIn('testnet-packages-macos-arm64-contract.test.sh', JOBS['macos-package-contract'])
        self.assertIn('p2p-public-testnet-fleet-health.test.py', JOBS['fleet-health'])
        self.assertIn('p2p-public-testnet-package-rollout.test.sh', JOBS['fleet-health'])
        self.assertIn('fromJSON(\'["ubuntu-24.04","windows-2022"]\')', JOBS['fleet-health'])
        self.assertIn('fromJSON(\'["ubuntu-24.04","windows-2022","macos-15"]\')', workflow_jobs(FULL_WORKFLOW)['fleet-health'])
        self.assertIn('--host-smoke', JOBS['fleet-health'])
        self.assertEqual(
            WORKFLOW.count('testnet-packages-macos-arm64-contract.test.sh'),
            2 if 'macos-package-contract' in JOBS else 1,
        )
        if 'scripts/ci-trusted-full-regression.py full "$SOURCE_SHA"' in JOBS['full-regression']:
            self.assertIn("['./scripts/ci-tests.sh', 'full-extended']",
                          (ROOT / 'scripts/ci-trusted-full-regression.py').read_text())
        else:
            self.assertIn('./scripts/ci-tests.sh full', JOBS['full-regression'])
        if 'viewer-performance-report' in JOBS:
            report = JOBS['viewer-performance-report']
            self.assertIn('rustup default', report)
            self.assertIn('rustup target add wasm32-unknown-unknown', report)
            self.assertIn('path: output/ci/viewer-performance/**', report)
        driver = (ROOT / 'scripts/ci-tests.sh').read_text()
        self.assertIn('viewer-performance-report-only-contract.test.sh', driver)
        full = driver.split('run_full_required_superset() {', 1)[1].split('\n}', 1)[0]
        self.assertIn('testnet-packages-macos-arm64-contract.test.sh', full)

    def test_main_push_cache_capability_flows_from_trusted_selection_to_the_dag(self):
        field = 'ordinary_main_fast_cache_writer_version'
        jobs = ('oasis7-test-build-candidate', 'oasis7-test-build-trusted',
                'cache-bootstrap-maintenance', 'cache-maintenance')
        conditions = {name: re.search(r'^    if: (.*?)(?=^    [a-z-]+:|\Z)',
                                      JOBS[name], re.M | re.S)[1] for name in jobs}
        for enabled in (False, True):
            config = {key: value for key, value in CONFIG.items() if key != field}
            if enabled:
                config[field] = 1
            with self.subTest(enabled=enabled), tempfile.TemporaryDirectory() as directory:
                result, outputs, plan, policy, source = self.run_selection(
                    directory, event='push', candidate=True, ref='refs/heads/main', policy_config=config)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertEqual((plan['scope'], plan['execution_profile']), ('full', 'main-fast'))
                self.assertEqual((plan['policy_sha'], plan['source_sha'], plan['tested_sha']),
                                 (policy, source, source))
                self.assertNotEqual(policy, source)
                self.assertEqual(plan.get(field), 1 if enabled else None)
                self.assertEqual(outputs['trusted_source'], 'true')
                projected = json.loads(outputs['plan'])
                self.assertEqual(projected.get(field), plan.get(field))
                values = {'needs.select.result': 'success', 'github.event_name': 'push',
                          'github.ref': 'refs/heads/main', 'github.sha': source,
                          'github.workflow_sha': source, 'inputs.run_mode': '',
                          'needs.oasis7-test-build-trusted.result': 'success' if enabled else 'skipped',
                          'needs.formal-debug-build-trusted.result': 'skipped',
                          'needs.formal-endpoint-build-trusted.result': 'skipped'}
                values.update({f'needs.select.outputs.{key}': value for key, value in outputs.items()})
                for name in re.findall(r'fromJSON\(needs\.select\.outputs\.plan\)\.([A-Za-z0-9_]+)',
                                       '\n'.join(conditions.values())):
                    values[f'fromJSON(needs.select.outputs.plan).{name}'] = projected.get(name)
                for name, condition in conditions.items():
                    self.assertEqual(effective_job_condition(condition, values, ['skipped', 'success']),
                                     not enabled if name == 'oasis7-test-build-candidate' else enabled, name)
                for maintenance in ('success', 'failure', 'skipped'):
                    self.assertEqual(effective_job_condition(conditions['oasis7-test-build-trusted'], values,
                                                            ['success', maintenance]), enabled)


class RustArchitectureSplitTests(unittest.TestCase):
    def test_split_jobs_share_the_selected_route_and_compiler_inputs(self):
        baseline, architecture = (JOBS[name] for name in ('rust-baseline', 'rust-architecture'))
        for key in ('needs', 'runs-on', 'container'):
            pattern = rf'^    {key}:.*?(?=^    [a-z-]+:|\Z)'
            self.assertEqual(re.search(pattern, baseline, re.M | re.S)[0],
                             re.search(pattern, architecture, re.M | re.S)[0])
        baseline_timeout = int(re.search(r'^    timeout-minutes:\s*(\d+)\s*$', baseline, re.M).group(1))
        architecture_timeout = int(re.search(r'^    timeout-minutes:\s*(\d+)\s*$', architecture, re.M).group(1))
        self.assertGreater(baseline_timeout, 0)
        self.assertLessEqual(baseline_timeout, architecture_timeout)
        perm_pattern = r'^    permissions:.*?(?=^    [a-z-]+:|\Z)'
        self.assertEqual(
            re.search(perm_pattern, baseline, re.M | re.S)[0],
            '    permissions:\n      contents: read\n      issues: read\n      packages: read\n',
        )
        self.assertEqual(
            re.search(perm_pattern, architecture, re.M | re.S)[0],
            '    permissions:\n      contents: read\n      packages: read\n',
        )
        self.assertIn("needs.select.outputs.run_rust_architecture == 'true'", architecture)
        self.assertIn("needs.select.outputs.run_rust_architecture == ''", architecture)
        self.assertIn("needs.select.outputs.run_rust_baseline == 'true'", architecture)
        self.assertNotIn('run_rust_architecture', baseline)
        name = 'Record Rust architecture execution context'
        self.assertEqual(workflow_step_script(baseline, name), workflow_step_script(architecture, name))
        self.assertIn('--rust-baseline-phase checks', baseline)
        self.assertIn('ci-rust-build-ea3230f21b80423264efc189265f2e1c020aa5606f952463410c489dad858fe1',
                      architecture)
        self.assertIn('save-if: false', architecture)
        script = workflow_step_script(architecture, 'Execute selected architecture profiles')
        self.assertIn('cargo fetch --locked', script)
        self.assertTrue('cargo-dev-architecture.py --plan-file "$RUNNER_TEMP/selection.json"' in script or 'check-graph' in script)
        self.assertNotIn('--graphs-only', script)

    def test_driver_still_runs_combined_baseline_without_explicit_split(self):
        script = r"""
source "$1"
run() { printf 'run %s\n' "$*"; }
run_cargo() { printf 'cargo %s\n' "$*"; }
run_rustsec_advisory_check() { echo advisories; }
run_oasis7_required_clippy_for_group() { echo "clippy $1"; }
run_standalone_tool_lockfiles_checks() { echo lockfiles; }
tier=full
ci_python=python3; driver_dir=./scripts; repo_root=.
OASIS7_SKIP_RUSTFMT=0
run_rust_baseline
rust_baseline_phase=checks
run_rust_baseline
"""
        result = subprocess.run(['bash', '-euo', 'pipefail', '-c', script,
                                 'baseline', str(ROOT / 'scripts/ci-tests.sh')],
                                text=True, capture_output=True, check=True)
        lines = result.stdout.splitlines()
        arch_lines = [line for line in lines if 'cargo-dev-architecture.py' in line or 'check-graph' in line]
        self.assertEqual(len(arch_lines), 1)
        remaining = [line for line in lines if line not in arch_lines]
        half = len(remaining) // 2
        self.assertEqual(remaining[:half], remaining[half:])
        self.assertIn('clippy rust_baseline', remaining[:half])
        self.assertIn('run python3 -I ./scripts/ci-workspace-rustfmt.py --repo-root .', remaining[:half])
        result = subprocess.run(['bash', str(ROOT / 'scripts/ci-tests.sh'),
                                 'required', '--group', 'rust_baseline', '--rust-baseline-phase', 'checks'],
                                text=True, capture_output=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('--rust-baseline-phase requires required --group rust_baseline --plan', result.stderr)

    def test_architecture_job_only_emits_receipt_for_complete_report(self):
        script = workflow_step_script(JOBS['rust-architecture'], 'Execute selected architecture profiles')
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / 'python3').symlink_to(sys.executable)
            cargo = root / 'cargo'
            cargo.write_text('#!/bin/sh\n[ "$*" = "fetch --locked" ]\n')
            cargo.chmod(0o755)
            (root / 'scripts/governance/ci_architecture').mkdir(parents=True)
            (root / 'scripts/cargo-dev-architecture.json').write_text('{}', encoding='utf-8')
            (root / 'scripts/governance/ci_architecture/supplement_policy.py').write_text('{}', encoding='utf-8')
            oasis7_stub = root / 'oasis7-ci'
            oasis7_stub.write_text(
                '#!/usr/bin/env python3\nimport os, sys\n'
                'assert "check-graph" in sys.argv and "--plan-file" in sys.argv and "--json" in sys.argv\n'
                'print(os.environ["ARCHITECTURE_FIXTURE"])\n', encoding='utf-8')
            oasis7_stub.chmod(0o755)
            plan = b'{"architecture":{"mode":"full"}}'
            (root / 'selection.json').write_bytes(plan)
            context = dict(tree='c' * 40, plan=hashlib.sha256(plan).hexdigest())
            evidence = dict(source_sha='a' * 40, tested_head='b' * 40, tested_tree=context['tree'],
                            tracked_changes=False, selection={'mode': 'full'})
            timings = dict(graph_profiles=79, build_profiles=79, deferred_build_profiles=0)
            report = dict(evidence=evidence, timings=timings, results=[{'status': 'pass'}])
            out = root / 'output'
            for fixture, accepted in (
                    (report, True),
                    (report | {'results': [{'status': 'covered_by_same_run'}],
                               'timings': timings | {'build_profiles': 78, 'deduplicated_build_profiles': 1}}, True),
                    (report | {'timings': timings | {'build_profiles': 78}}, False),
                    (report | {'timings': timings | {'build_profiles': 78, 'deduplicated_build_profiles': 0}}, False),
                    (report | {'evidence': evidence | {'selection': {'mode': 'targeted'}}}, False),
                    (report | {'evidence': evidence | {'tested_tree': 'e' * 40}}, False),
                    (report | {'results': [{'status': 'coverage_gap'}]}, False)):
                out.unlink(missing_ok=True)
                result = subprocess.run(['bash', '-c', script], cwd=root,
                    env=dict(os.environ, PATH=str(root) + os.pathsep + os.environ['PATH'],
                             RUNNER_TEMP=str(root), GITHUB_OUTPUT=str(out), SOURCE_SHA='a' * 40,
                             TESTED_SHA='b' * 40, ARCHITECTURE_CONTEXT=json.dumps(context),
                             OASIS7_CI_BIN=str(oasis7_stub), POLICY_SHA='d' * 40,
                             ARCHITECTURE_FIXTURE=json.dumps(fixture)), text=True, capture_output=True)
                self.assertEqual(result.returncode == 0, accepted, result.stderr)
                self.assertEqual(out.exists(), accepted)

    def test_gate_checks_required_context_before_legacy_needs_validator(self):
        name = 'Validate Rust architecture handoff'
        script = workflow_step_script(JOBS['required-gate'], name)
        native = re.search(r'^# windows-wal-gate/v1\n(.*?)^# windows-wal-gate-end\n', script, re.M | re.S)
        self.assertIsNotNone(native)
        prefix = native[1]
        script = script[:native.start()] + script[native.end():]
        client = re.search(r'^# windows-client-gate/v1\n(.*?)^# windows-client-gate-end\n', script, re.M | re.S)
        self.assertIsNotNone(client)
        script = script[:client.start()] + script[client.end():]
        from types import SimpleNamespace
        package = re.search(r'WAL_PACKAGE: ([a-z0-9_]+)', RAW_WORKFLOW)[1]
        private_fs_package = re.search(r'PRIVATE_FS_PACKAGE: ([a-z0-9_]+)', RAW_WORKFLOW)[1]
        for selected, status, accepted in (('true', 'success', True), ('false', 'skipped', True),
                                          ('true', 'failure', False), ('true', 'cancelled', False),
                                          ('true', 'skipped', False), ('false', 'success', False)):
            for damage in (None, 'route', 'package', 'sha', 'malformed-sha', 'count', 'missing') if selected == 'true' and status == 'success' else (None,):
                with self.subTest(selected=selected, status=status, damage=damage):
                    needs = {'select': {'outputs': {'run_windows_wal': selected,
                             'windows_wal_package': package, 'tested_sha': 'b' * 40,
                             'run_windows_cas': 'false', 'windows_cas_package': 'oasis7_cas', 'run_windows_private_fs': 'false', 'windows_private_fs_package': private_fs_package}},
                             'windows-local-wal': {'result': status, 'outputs': {'tested-sha': 'b' * 40, 'cases': '6',
                             'runtime-result': 'success', 'cas-result': 'skipped', 'private-fs-result': 'skipped'}},
                             'unrelated': {'result': 'failure'}}
                    if damage in ('route', 'package'):
                        needs['select']['outputs']['run_windows_wal' if damage == 'route' else 'windows_wal_package'] = 'wrong'
                    elif damage in ('sha', 'malformed-sha', 'count'):
                        needs['windows-local-wal']['outputs']['cases' if damage == 'count' else 'tested-sha'] = 'c' * 40 if damage == 'sha' else '0'
                    elif damage == 'missing':
                        del needs['windows-local-wal']
                    namespace = dict(needs=needs, re=re, os=SimpleNamespace(environ={'WAL_SELECTED': selected, 'WAL_PACKAGE': package,
                        'CAS_SELECTED': 'false', 'CAS_PACKAGE': 'oasis7_cas', 'PRIVATE_FS_SELECTED': 'false', 'PRIVATE_FS_PACKAGE': private_fs_package}))
                    if accepted and damage is None:
                        exec(prefix, namespace)
                        self.assertEqual(set(needs), {'select', 'unrelated'})
                    else:
                        with self.assertRaises((ValueError, KeyError)):
                            exec(prefix, namespace)
        for gate in ('required-gate', 'explicit-full-gate'):
            expected = workflow_step_script(JOBS[gate], name)
            if gate == 'required-gate':
                self.assertEqual(expected.count(native[0]), 1)
                expected = expected.replace(native[0], '', 1)
                self.assertEqual(expected.count(client[0]), 1)
                expected = expected.replace(client[0], '', 1)
            self.assertEqual(expected, script)
            self.assertIn('NEEDS: ${{ steps.rust-architecture-handoff.outputs.legacy-needs }}', JOBS[gate])
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / 'python3').symlink_to(sys.executable)
            output = root / 'output'
            for scope, groups in (('full', ['baseline']), ('explicit-full', ['baseline', 'rust_baseline']),
                                  ('targeted', ['baseline', 'rust_baseline']),
                                  ('targeted', ['baseline'])):
                selected = scope in ('full', 'explicit-full') or 'rust_baseline' in groups
                plan = json.dumps(dict(scope=scope, groups=groups)).encode()
                (root / 'selection.json').write_bytes(plan)
                context = dict(schema=1, run='416', attempt='1', source='a' * 40, tested='b' * 40,
                               tree='c' * 40, plan=hashlib.sha256(plan).hexdigest(), environment='d' * 64)
                result = 'success' if selected else 'skipped'
                base = {'select': {'outputs': {'source_sha': context['source'],
                                               'tested_sha': context['tested']}},
                        'rust-baseline': {'result': result, 'outputs': {'architecture-context': json.dumps(context)}},
                        'rust-architecture': {'result': result, 'outputs': {
                            'architecture-context': json.dumps(context),
                            'architecture-report': 'e' * 64, 'architecture-tree': context['tree'],
                        }}}
                variants = [('valid', {}, None, True)]
                if selected:
                    variants += [
                        ('failed', {}, 'failure', False),
                        ('cancelled', {}, 'cancelled', False),
                        ('skipped', {}, 'skipped', False),
                        ('wrong-revision', {'tested': 'f' * 40}, None, False),
                        ('wrong-source', {'source': 'f' * 40}, None, False),
                        ('wrong-run', {'run': '415'}, None, False),
                        ('future-attempt', {'attempt': '3'}, None, False),
                        ('wrong-tree', {'tree': 'f' * 40}, None, False),
                        ('wrong-plan', {'plan': 'f' * 64}, None, False),
                        ('wrong-env', {'environment': 'f' * 64}, None, False),
                        ('missing-report', {}, None, False),
                        ('missing-job', {}, None, False),
                    ]
                else:
                    variants += [('unexpected-run', {}, 'success', False)]
                variants += [('route-proven', {}, None, True), ('route-conflict', {}, None, False)]
                for case, overrides, status, accepted in variants:
                    with self.subTest(scope=scope, groups=groups, case=case):
                        output.unlink(missing_ok=True)
                        needs = json.loads(json.dumps(base))
                        if case.startswith('route-'):
                            flag = selected if case == 'route-proven' else not selected
                            needs['select']['outputs']['run_rust_architecture'] = str(flag).lower()
                        job = needs['rust-architecture']
                        job['outputs']['architecture-context'] = json.dumps(context | overrides)
                        if status is not None:
                            job['result'] = status
                        if case == 'missing-report':
                            del job['outputs']['architecture-report']
                        if case == 'missing-job':
                            del needs['rust-architecture']
                        result = subprocess.run(['bash', '-euo', 'pipefail', '-c', script],
                            env=dict(os.environ, PATH=str(root) + os.pathsep + os.environ['PATH'],
                                     RUNNER_TEMP=str(root), GITHUB_RUN_ID='416',
                                     GITHUB_RUN_ATTEMPT='2', NEEDS=json.dumps(needs), GITHUB_OUTPUT=str(output)),
                            text=True, capture_output=True)
                        self.assertEqual(result.returncode == 0, accepted, result.stderr)
                        self.assertEqual(output.exists(), accepted)
                        if accepted:
                            downstream = json.loads(output.read_text().removeprefix('legacy-needs='))
                            self.assertEqual(downstream, {key: value for key, value in needs.items()
                                                          if key != 'rust-architecture'})


if __name__ == '__main__':
    unittest.main()
