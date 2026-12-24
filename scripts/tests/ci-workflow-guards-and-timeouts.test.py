#!/usr/bin/env python3
"""Self-contained workflow guard and timeout contract tests."""
from pathlib import Path
import json
import itertools
import ast
import hashlib
import os
import sys
import textwrap
import re
import runpy
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]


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
    return jobs


JOBS = workflow_jobs((ROOT / '.github/workflows/rust.yml').read_text())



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


class RulePlanShortTests(unittest.TestCase):
    def test_short_probe_is_opt_in_and_keeps_measurement_isolated(self):
        raw = (ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text()
        job = workflow_jobs(raw)['rule-plan-short']
        guard, steps = job.split('    steps:', 1)
        self.assertIn("github.event_name == 'workflow_dispatch' && inputs.rule_plan_short", guard)
        self.assertIn("github.event.action == 'ready_for_review'", guard)
        self.assertIn("github.event.pull_request.head.repo.full_name == github.repository", guard)
        self.assertIn("contains(github.event.pull_request.body, '[run-rule-plan-short]')", guard)
        self.assertIn("persist-credentials: false", steps)
        self.assertIn("github.event.pull_request.head.sha || github.sha", steps)
        self.assertIn("--steady-ticks 16 --long-steady-ticks 64", steps)
        measure = steps.index('Measure only the benchmark process tree')
        self.assertLess(steps.rindex('cargo build'), measure)
        self.assertLess(measure, steps.index('sudo systemd-run', measure))
        self.assertLess(steps.index('sudo systemd-run'), steps.index('summarize-rule-plan-bench'))
        self.assertIn('OASIS7_WORKER_CGROUP_PEAK_PATH=', steps)
        self.assertIn('if: always()', steps)

    def load_probe(self, job, step='Verify build-pinned AOT coverage', marker='env, ref = cases'):
        code = textwrap.dedent(job.split(step)[1].split("python3 - <<'PY'")[1].split('          PY')[0])
        compile(code, step, "exec")
        scope = {}
        exec(code.split(marker)[0], scope)
        return scope

    def test_serial_worker_profile_requires_nested_times_and_complete_coverage(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        self.assertIn("contains(github.event.pull_request.body, '[profile-rule-plan-worker]')", job)
        self.assertIn('if [[ "$NATIVE_TAIL" == true || "$COMPARE_REQUESTED" == true ]]', job)
        self.assertIn('--features wasmtime --example rule_plan_profile_worker', job)
        self.assertIn('--features wasmtime --bin oasis7-wasm-worker', job)
        self.assertIn('sha256sum "$worker" target/release/', job)
        self.assertIn('OASIS7_WASM_WORKER_TEST_BIN=$PWD/$BENCH_WORKER', job)
        self.assertEqual(job.count('--setenv=OASIS7_BENCH_CHILD_TRACE=1'), 3)
        check = self.load_probe(job, 'Check serial worker intervals', 'worker = Path(')["check_tick"]
        child = dict(read_ns=1, decode_ns=1, engine_ns=1, vm_ns=6, compile_ns=4,
                     instantiate_ns=1, entry_ns=1, output_ns=1, request_ns=1, spawn_ns=2,
                     exit_wait_ns=8, verify_ns=1)
        tick = dict(calls=1, prepare_ns=3, wait_and_verify_ns=9, serial_stages=[child])
        check(tick, True)
        check(dict(tick, serial_stages=[]), False)
        with self.assertRaises(SystemExit):
            check(tick, False)
        for bad in (dict(tick, calls=2), dict(tick, wait_and_verify_ns=10),
                    dict(tick, serial_stages=[dict(child, compile_ns=5)]),
                    dict(tick, serial_stages=[dict(child, read_ns=2)])):
            with self.assertRaises(SystemExit):
                check(bad, True)

    def test_aot_requires_a_build_pin_and_exactly_one_path_per_call(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        self.assertIn("contains(github.event.pull_request.body, '[compare-rule-plan-aot]')", job)
        self.assertIn('if [[ "$AOT_WORKER" == true && "$PROFILE_WORKER" == true ]]', job)
        self.assertLess(job.index('--prepare-wear'), job.index('OASIS7_BENCH_BUILD_PIN="$pin"'))
        self.assertLess(job.index('build pin mismatch'), job.index('sudo systemd-run'))
        self.assertNotIn('--setenv=OASIS7_BENCH_BUILD_', job)
        self.assertIn('if [[ "${name#floor-}" == candidate* ]]; then opts+=("$warm")', job)
        check = self.load_probe(job)["check_calls"]
        def tick(load, compile_time):
            return dict(calls=1, spawns=1, serial_stages=[dict(
                compile_ns=compile_time, load_ns=load, engine_ns=5, vm_ns=6, instantiate_ns=1, entry_ns=1)])
        self.assertEqual(check(tick(0, 4), False), 1)
        self.assertEqual(check(tick(5, 0), True), 1)
        for bad in (tick(6, 0), tick(1, 1), tick(0, 0), tick(0, 1), dict(tick(1, 0), spawns=0)):
            with self.assertRaises(ValueError):
                check(bad, True)
        with self.assertRaises(ValueError):
            check(tick(1, 0), False)

    def test_artifact_counts_and_nested_intervals_fail_closed(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        check = self.load_probe(job)["check_artifact"]
        tick = dict(batches=2, artifact_fields=2, artifact_bytes=8, artifact_work_calls=88,
                    artifact_reserves=10, preparation_work_calls=100, preparation_reserves=15,
                    envelope_ns=6, template_artifact_ns=5, request_sizing_ns=10, request_artifact_ns=9)
        check(tick, "two batches", 1)
        check(dict(tick, batches=0, artifact_fields=0, artifact_bytes=0, artifact_work_calls=0,
                   artifact_reserves=0, request_sizing_ns=0, request_artifact_ns=0), "template only", 1)
        for bad in (dict(artifact_fields=1), dict(artifact_reserves=9), dict(artifact_work_calls=89),
                    dict(artifact_work_calls=68), dict(artifact_work_calls=108, preparation_work_calls=120),
                    dict(preparation_work_calls=87), dict(preparation_reserves=9), dict(artifact_fields=2.0),
                    dict(request_artifact_ns=0), dict(request_artifact_ns=11),
                    dict(template_artifact_ns=0), dict(template_artifact_ns=7),
                    dict(template_artifact_ns=0, envelope_ns=0)):
            with self.assertRaises(ValueError):
                check(dict(tick, **bad), "bad artifact sample", 1)

    def test_catalog_counts_only_usage_workers_and_fails_closed(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        self.assertIn("contains(github.event.pull_request.body, '[compare-rule-plan-catalog]')", job)
        self.assertLess(job.index('--prepare-catalog'), job.index('OASIS7_BENCH_CATALOG_PINS='))
        self.assertNotIn('--setenv=OASIS7_BENCH_CATALOG_PINS', job)
        self.assertIn('--verify-catalog', job)
        scope = self.load_probe(job)
        check = scope['check_graph']
        from collections import Counter
        host = Counter(runner_ns=10, prepare_call_ns=6, request_sizing_ns=4, block_ns=7, backoff_ns=5, schedule_ns=18)
        worker = dict(prepare_ns=3, wait_and_verify_ns=50)
        parts = scope["partition"](host, worker, 20, True, 0)
        self.assertEqual((parts["poll"], parts["outside"], parts["runner_other"]), (2, 2, 1))
        for bad in (dict(request_sizing_ns=7), dict(backoff_ns=8), dict(schedule_ns=16), dict(plan_ns=3)):
            with self.assertRaises(ValueError):
                scope["partition"](Counter({**host, **bad}), worker, 20, True, 0)
        stage = dict(load_ns=1, compile_ns=0, engine_ns=2, vm_ns=2, instantiate_ns=1, entry_ns=1)
        t = dict(calls=5, spawns=5, request_bytes=5, response_bytes=2, parallel_stages=[stage]*4)
        row = dict(scenario_id='case', mode='wasm_parallel_4mod', steady_state_ticks=1,
                   workload_shape='diamond', state_progression='fixed', node_count=4, group_count=1,
                   row_count=256, batch_rows=256, subscriber_fanout=1, samples_ns=[25],
                   worker_ticks=[t], worker_calls=5, worker_spawns=5, parallel_worker_spawns=4,
                   request_wire_bytes=5, response_wire_bytes=2)
        self.assertEqual(check(row, row, True, True)['parallel'], 4)
        for bad in (dict(t, parallel_stages=[]), dict(t, parallel_stages=[stage]*5),
                    dict(t, response_bytes=3), dict(t, serial_stages=[stage]),
                    dict(t, parallel_stages=[dict(stage, load_ns=0, compile_ns=1)]*4)):
            with self.assertRaises(ValueError):
                check(dict(row, worker_ticks=[bad]), row, True, True)
        with self.assertRaises(ValueError):
            check(row, row, False, True)
        self.assertEqual(scope['metrics']([dict(samples_ns=list(range(1,33)), total_wall_ns=528)])['p95_ns'], 31)

    def test_zero_floor_only_changes_the_disposable_host_in_a_balanced_matrix(self):
        job = workflow_jobs((ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text())['rule-plan-short']
        self.assertIn("contains(github.event.pull_request.body, '[compare-rule-plan-host]')", job)
        self.assertIn('if [[ "$HOST_FLOOR" == true && "$AOT_WORKER" != true ]]', job)
        self.assertIn("if: env.HOST_FLOOR == 'true'", job)
        self.assertIn('git checkout-index --all --prefix="$probe/"', job)
        self.assertIn('if [[ "$name" == floor-* ]]; then binary="$floor"; fi', job)
        self.assertIn('sha256sum -c "$out/floor-sources.sha256"', job)
        self.assertIn('sha256sum -c "$out/floor.sha256"', job)
        step = job.split('Build the disposable read-only floor probe')[1]
        code = textwrap.dedent(step.split("""python3 - "$probe/$src" <<'PY'""")[1].split('          PY')[0])
        with tempfile.TemporaryDirectory() as tmp:
            copy = Path(tmp) / 'memory_budget.rs'
            source = ROOT / 'crates/oasis7_proto/src/memory_budget.rs'
            original = source.read_bytes() if source.is_file() else b'drift'
            copy.write_bytes(original)
            command = [sys.executable, '-c', code, str(copy)]
            # A later unrelated budget edit must disable only this opt-in experiment.
            if hashlib.sha256(original).hexdigest() in code:
                self.assertEqual(subprocess.run(command, capture_output=True).returncode, 0)
                self.assertIn(b'if used > admission_limit', copy.read_bytes())
                self.assertNotIn(b'fetch_sub(0, Ordering::AcqRel)', copy.read_bytes())
            self.assertNotEqual(subprocess.run(command, capture_output=True).returncode, 0)
        block = job[job.index('            warm='):].split('            sha256sum -c "$out/binaries.sha256"')[0]
        mock = """
            set -eu
            candidate=original
            RUNNER_TEMP=/tmp
            out=unused
            measure() { echo "$1" "$2" "${@:5}"; }
            sha256sum() { :; }
        """
        for enabled in ('true', 'false'):
            result = subprocess.run(['bash', '-c', mock + block], text=True, capture_output=True,
                                    env={**os.environ, 'HOST_FLOOR': enabled, 'CATALOG': 'false'}, check=True)
            arms = ['base', 'floor-base', 'candidate', 'floor-candidate'] if enabled == 'true' else ['base', 'candidate']
            order = [a+'1' for a in arms] + [a+'2' for a in reversed(arms)]
            plain = [line.split() for line in result.stdout.splitlines() if 'NO_HOST_TRACE' in line]
            self.assertEqual([row[0] for row in plain], order)
            for name, binary, *flags in plain:
                self.assertEqual(binary == 'original', not name.startswith('floor-'))
                self.assertEqual('--setenv=OASIS7_BENCH_WEAR_AOT=1' in flags, 'candidate' in name)

        for sizing, charge in [('false','false'), ('true','false'), ('false','true')]:
            env = {**os.environ, 'HOST_FLOOR': 'false', 'CATALOG': 'true', 'SIZING': sizing, 'CHARGE': charge}
            result = subprocess.run(['bash', '-c', mock + block], text=True, capture_output=True, env=env, check=True)
            lines = result.stdout.splitlines()
            self.assertEqual([line.split()[0] for line in lines], ['base','base1','candidate1','candidate2','base2','candidate'])
            for i, line in enumerate(lines):
                arm = 'aot' if 'true' in (sizing, charge) or 'candidate' in line else 'jit'
                self.assertEqual([a for a in line.split() if 'CATALOG_ARM=' in a], ['--setenv=OASIS7_BENCH_CATALOG_ARM='+arm])
                self.assertEqual('CHILD_TRACE=1' in line, i in (0, 5))

    def test_rule_plan_control_requires_extra_opt_in_and_uses_the_same_worker(self):
        raw = (ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text()
        job = workflow_jobs(raw)['rule-plan-short']
        opt_in = "github.event_name == 'pull_request' && contains(github.event.pull_request.body, '[compare-rule-plan-base]')"
        self.assertEqual(job.count(opt_in), 2)
        self.assertIn("      - crates/oasis7_runtime/src/world/paid_rule_plan_evidence.rs", raw)
        self.assertIn("git checkout-index --all", job)
        self.assertIn('test "$(git -C rule-plan-base rev-parse HEAD)" = "$BASE_SHA"', job)
        self.assertIn('if [[ "$COMPARE" == true ]]', job)
        self.assertIn('base1 candidate1 candidate2 base2', job)
        self.assertIn('--setenv=OASIS7_BENCH_NO_HOST_TRACE=1', job)
        setup, measure = job.split('Measure only the benchmark process tree')
        self.assertEqual(setup.count('OASIS7_WASM_WORKER_TEST_BIN=$PWD/$worker'), 1)
        self.assertEqual(measure.count('OASIS7_WASM_WORKER_TEST_BIN='), 1)
        self.assertIn('assert len(a["evidence_digest"]) == 32', job)
        self.assertIn('assert "host_ticks" not in s', job)

    def test_matched_report_uses_raw_probe_off_ticks_and_wall_time(self):
        raw = (ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text()
        step = workflow_jobs(raw)['rule-plan-short'].split('Compare complete serial samples')[1]
        code = textwrap.dedent(step.split("python3 - <<'PY'\n")[1].split('\n          PY')[0])
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            summary = root / 'step.md'

            def run(host='false'):
                return subprocess.run([sys.executable, '-c', code], cwd=root, capture_output=True,
                                      env={**os.environ, 'HOST_FLOOR': host, 'GITHUB_STEP_SUMMARY': str(summary)}, text=True)

            for name in ('base', 'measurements', 'base1', 'base2', 'candidate1', 'candidate2'):
                cases = []
                candidate = name.startswith('candidate')
                for rows in (None, 0, 1, 255, 256, 257, 512, 4096):
                    for mode in ('native_v0', 'wasm_1mod'):
                        advancing = rows is None
                        prefix = 'advancing_64t_' if advancing else ''
                        count = 64 if advancing else 16
                        size = 256 if advancing else rows
                        s = dict(scenario_id=f'{prefix}f8_factory_wear_r{size}_{mode}',
                                 workload_shape='factory_wear_v1_f8_candidate',
                                 row_count=size, batch_rows=256, steady_state_ticks=count,
                                 samples_ns=[105_000_000 if candidate else 100_000_000] * count,
                                 cold_start_ns=110 if candidate else 100, total_wall_ns=count * 200_000_000,
                                 rss=dict(exact_tree_peak=True, cgroup_memory_peak_bytes=1000),
                                 worker_ticks=[dict(calls=0, spawns=0, request_bytes=0, response_bytes=0)] * count,
                                 state_root_after=[0]*32, fuel_used_total=0, request_wire_bytes=0,
                                 response_wire_bytes=0, worker_calls=0, worker_spawns=0, pending_fifo_backlog_after=0)
                        if name in ('base', 'measurements'):
                            s['host_ticks'] = [dict(prefix_root=[1], evidence_digest=[1]*32)] * count
                        if advancing:
                            values = [95_000_000 if candidate else 100_000_000] * count
                            if name == 'candidate2' and mode == 'wasm_1mod':
                                values[-3:] = [180_000_000] * 3
                                s['total_wall_ns'] *= 2
                            s['wear_progress'] = dict(requested_ticks=count, first_tick=0, last_tick=count,
                                                      first_height=0, last_height=count*2, active_rows=[8]*count,
                                                      route=mode, end_to_end_ns=values)
                        if name == 'candidate1' and rows == 257 and mode == 'native_v0':
                            # Rank 31 of 32 sees the second-largest sample, not the mean of two maxima.
                            s['samples_ns'][-2:] = [106_000_000, 180_000_000]
                            s['cold_start_ns'] = 111
                        cases.append(s)
                cases.extend(dict(scenario_id=str(i), workload_shape='other') for i in range(66-len(cases)))
                path = root / f'{name}.json'
                path.write_text(json.dumps(dict(environment={}, scenarios=cases)))
            result = run()
            self.assertEqual(result.returncode, 0, result.stderr)
            report = (root / 'paired.md').read_text()
            self.assertEqual(summary.read_text(), report)
            self.assertIn('advancing 256 wasm_1mod | 128 | 100.000 → 95.000 | -5.00%', report)
            self.assertIn('100.000 → 180.000 | 5.000 → 3.333', report)
            self.assertIn('fixed 257 native_v0 | 32 | 100.000 → 106.000', report)
            self.assertIn('fixed 257 native_v0 p95 regression', report)
            self.assertIn('fixed 257 native_v0 cold start regression', report)
            self.assertIn('wasm_1mod p99 regression', report)
            self.assertIn('wasm_1mod throughput fell', report)
            self.assertEqual(result.stdout.count('::warning::'), 4)
            self.assertNotEqual(run('true').returncode, 0)
            for source in ('base', 'measurements', 'base1', 'base2', 'candidate1', 'candidate2'):
                target = 'aot' if source == 'measurements' else source
                (root / f'floor-{target}.json').write_bytes((root / f'{source}.json').read_bytes())
            paired = run('true')
            self.assertEqual(paired.returncode, 0, paired.stderr)
            full = (root / 'paired.md').read_text()
            self.assertEqual(full.count('original → read-only zero floor'), 2)
            self.assertIn('advancing 256 wasm_1mod | 128 | 95.000 → 95.000', full)
            drift = root / 'floor-aot.json'
            data = json.loads(drift.read_text())
            data['scenarios'][1]['host_ticks'][0]['evidence_digest'][0] = 0
            drift.write_text(json.dumps(data))
            self.assertNotEqual(run('true').returncode, 0)
            # One reversed pair still needs a warning even when the pooled p95 meets the target.
            cases[1]['wear_progress']['end_to_end_ns'][-4] = 180_000_000
            path.write_text(json.dumps(dict(environment={}, scenarios=cases)))
            changed = run()
            self.assertEqual(changed.returncode, 0, changed.stderr)
            self.assertIn('both pairs faster', changed.stdout)
            cases[0]['wear_progress']['end_to_end_ns'].pop()
            path.write_text(json.dumps(dict(environment={}, scenarios=cases)))
            self.assertNotEqual(run().returncode, 0)

    def test_native_tail_is_opt_in_balanced_and_rejects_incomplete_samples(self):
        raw = (ROOT / '.github/workflows/wasm-determinism-gate.yml').read_text()
        job = workflow_jobs(raw)['rule-plan-short']
        self.assertIn("contains(github.event.pull_request.body, '[native-tail-10431]')", job)
        self.assertIn('6a5821fc3dfac9e037892301b695306f831ffebb', job)
        self.assertIn('test "$COMPARE" == true', job)
        self.assertIn('sequence=ABBA', job)
        self.assertIn('sequence=BAAB', job)
        self.assertIn("contains(github.event.pull_request.body, '[native-floor-tail]')", job)
        self.assertIn("if: env.NATIVE_TAIL != 'true' && env.FLOOR_TAIL != 'true'", job)
        self.assertIn("if: env.HOST_FLOOR == 'true' || env.FLOOR_TAIL == 'true'", job)
        self.assertIn('Use [native-floor-tail] only with [run-rule-plan-short]', job)
        start = job.index('          if [[ "$NATIVE_TAIL" == true || "$FLOOR_TAIL" == true ]]')
        script = job[start:job.index('            exit 0', start)] + '          fi'
        mock = """
            set -eu
            candidate=original
            out=unused
            RUNNER_TEMP=/tmp
            measure() { echo "$1" "$2" "${args[@]}" "${@:5}"; }
            sha256sum() { :; }
        """
        runs = subprocess.run(['bash', '-c', mock+script], text=True, check=True, capture_output=True,
                              env={**os.environ, 'NATIVE_TAIL':'false', 'FLOOR_TAIL':'true'})
        lines = runs.stdout.splitlines()
        self.assertEqual(len(lines), 48)
        for index, line in enumerate(lines):
            name, binary, option, block, flag, ticks, *extra = line.split()
            trace = 'off' if index < 24 else 'on'
            arm = ('BAAB' if index // 4 % 2 else 'ABBA')[index % 4]
            self.assertEqual(name, f'{trace}-{index//4%6}-{index%4}-{arm}')
            self.assertEqual(binary == 'original', arm == 'A')
            self.assertEqual((option, block, flag, ticks), ('--native-floor-order', str(index//4%6), '--steady-ticks', '96'))
            self.assertEqual(bool(extra), trace == 'off')
        step = job.split('Report NativeV0 tail')[1]
        code = textwrap.dedent(step.split("python3 - <<'PY'\n")[1].split('\n          PY')[0])
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            summary = root / 'step.md'
            def run(floor='false'):
                return subprocess.run([sys.executable, '-c', code], cwd=root, capture_output=True,
                                      env={**os.environ, 'FLOOR_TAIL':floor, 'GITHUB_STEP_SUMMARY': str(summary)}, text=True)

            (root / 'binaries.sha256').write_text('worker  bench')
            for trace in ('off', 'on'):
                for block, order in enumerate(((255,256,257), (257,256,255), (256,257,255),
                                               (255,257,256), (257,255,256), (256,255,257))):
                    for pos, arm in enumerate('BAAB' if block % 2 else 'ABBA'):
                        results = []
                        for rows in order:
                            dt = (106 if rows == 256 else 105) if arm == 'B' else 100
                            s = dict(scenario_id=f'f8_factory_wear_r{rows}_native_v0',
                                     state_progression='fixed_snapshot_shadow_tick', mode='native_v0',
                                     row_count=rows, batch_rows=256, steady_state_ticks=96,
                                     samples_ns=[dt*1000000]*96, state_root_after=str(rows),
                                     worker_calls=0, worker_spawns=0, pending_fifo_backlog_before=1,
                                     pending_fifo_backlog_after=0, rss=dict(exact_tree_peak=True,
                                                                           cgroup_memory_peak_bytes=100))
                            if trace == 'on':
                                s['host_ticks'] = [dict(prefix_root=str(rows), fifo_ns=1, settle_ns=2, output_ns=3)]*96
                            results.append(dict(scenario=s, thread_cpu_ns=[99000000]*96,
                                                before_fifo_ns=[1]*96 if trace == 'on' else []))
                        path = root / f'{trace}-{block}-{pos}-{arm}.json'
                        data = dict(schema='oasis7.rule_plan.native_tail.v1', worker_sha256='worker',
                                    artifact_digests={'wear':'abc'}, results=results)
                        path.write_text(json.dumps(data))
            result = run()
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout.count('::warning::'), 1)
            self.assertIn('256', result.stdout)
            self.assertIn('100.000 → 106.000', summary.read_text())
            self.assertEqual((root / 'native-tail.md').read_text(), summary.read_text())
            results[0]['thread_cpu_ns'].pop()
            path.write_text(json.dumps(data))
            self.assertNotEqual(run().returncode, 0)
            results[0]['thread_cpu_ns'].append(1)
            results[0]['scenario']['state_root_after'] = 'wrong'
            path.write_text(json.dumps(data))
            self.assertNotEqual(run().returncode, 0)
            for path in root.glob('*.json'):
                data = json.loads(path.read_text())
                data['schema'] = 'oasis7.rule_plan.native_floor_tail.v1'
                for result in data['results']:
                    result['thread_events'] = [[0,1,2,0]]*96
                    scenario = result['scenario']
                    rows = 4096 if scenario['row_count'] == 255 else scenario['row_count']
                    scenario.update(row_count=rows, state_root_after=str(rows),
                                    scenario_id=f'f8_factory_wear_r{rows}_native_v0')
                    for tick in scenario.get('host_ticks', []):
                        tick['prefix_root'] = str(rows)
                path.write_text(json.dumps(data))
            self.assertEqual(run('true').returncode, 0)
            self.assertIn('4096', (root/'native-tail.md').read_text())
            for bad in ([[0]*4]*95, [[0]*3]*96, [[0,0,-1,0]]*96):
                data['results'][0]['thread_events'] = bad
                path.write_text(json.dumps(data))
                self.assertNotEqual(run('true').returncode, 0)



class StablePrJobTimeoutContractTests(unittest.TestCase):
    PACKAGING_WORKFLOWS = frozenset({
        '.github/workflows/_reusable-package-web-dist.yml',
        '.github/workflows/_reusable-package-native.yml',
        '.github/workflows/testnet-packages.yml',
        '.github/workflows/release-packages.yml',
    })

    def test_stable_pr_jobs_declare_bounded_timeout_minutes(self):
        expected_limits = {
            '.github/workflows/_reusable-rust-ordinary-builds.yml': {
                'oasis7-test-build-candidate': 55,
                'oasis7-test-build-candidate-workspace': 55,
                'oasis7-wasm-fixtures-candidate': 10,
                'ordinary-dependency-warmup': 30,
                'oasis7-test-build-trusted': 90,
            },
            '.github/workflows/_reusable-rust-formal-debug-builds.yml': {
                'formal-debug-build': 25,
                'formal-debug-build-trusted': 25,
            },
            '.github/workflows/rust-full.yml': {
                'periodic-admission': 3,
                'select': 5,
                'baseline': 10,
                'fast-preflight': 5,
                'rust-baseline': 24,
                'rust-architecture': 36,
                'ordinary-cache-retry': 10,
                'cache-bootstrap-maintenance': 5,
                'oasis7-test-build-candidate': 55,
                'oasis7-test-build-trusted': 90,
                'formal-debug-build': 25,
                'formal-debug-build-trusted': 25,
                'formal-endpoint-build': 24,
                'formal-endpoint-build-trusted': 24,
                'formal-test-build': 12,
                'formal-test-build-trusted': 12,
                'cache-maintenance': 5,
                'oasis7-required': 50,
                'formal-process-tests': 30,
                'formal-process': 5,
                'distfs': 16,
                'node': 10,
                'net': 10,
                'viewer-js-required': 20,
                'workspace-support-other': 60,
                'scenario-regression': 12,
                'workflow-governance': 14,
                'fleet-health': 8,
                'full-regression-provider': 12,
                'full-regression-builtins': 35,
                'full-regression': 210,
                'candidate-full-regression-provider': 12,
                'candidate-full-regression-builtins': 35,
                'candidate-full-regression': 210,
                'explicit-full-gate': 5,
            },
            '.github/workflows/rust.yml': {
                'main-fast-admission': 3,
                'select': 5,
                'baseline': 10,
                'fast-preflight': 5,
                'rust-baseline': 18,
                'rust-architecture': 32,
                'ordinary-cache-retry': 10,
                'cache-bootstrap-maintenance': 5,
                'oasis7-test-build-candidate': 55,
                'oasis7-test-build-trusted': 90,
                'formal-debug-build': 25,
                'formal-debug-build-trusted': 25,
                'formal-endpoint-build': 24,
                'formal-endpoint-build-trusted': 24,
                'formal-test-build': 12,
                'formal-test-build-trusted': 12,
                'cache-maintenance': 5,
                'oasis7-required': 70,
                'formal-process-tests': 30,
                'formal-process': 5,
                'distfs': 16,
                'node': 10,
                'net': 10,
                'viewer-js-required': 20,
                'workspace-support-other': 60,
                'scenario-regression': 12,
                'workflow-governance': 14,
                'fleet-health': 8,
                'windows-local-wal': 15,
                'windows-client-libraries': 30,
                'required-gate': 5,
            },
            '.github/workflows/pr-boundary-gate.yml': {
                'boundary-check': 3,
            },
            '.github/workflows/codeql.yml': {
                'plan': 5,
                'analyze': 90,
            },
            '.github/workflows/wasm-determinism-gate.yml': {
                'plan-wasm-determinism-scope': 5,
                'collect-wasm-summaries': 22,
                'rule-plan-short': 120,
            },
            '.github/workflows/daily-github-release.yml': {
                'create-release': 5,
            },
            '.github/workflows/pages.yml': {
                'deploy': 5,
            },
            '.github/workflows/ecs-packages.yml': {
                'plan': 5,
                'web': 18,
                'native': 135,
                'native-trusted': 135,
                'cache-maintenance': 5,
                'package': 20,
                'await-preview-full': 190,
                'publish-preview': 10,
            },
            '.github/workflows/hosted-login-linux-build.yml': {
                'build-linux-x86-64': 30,
                'build-viewer': 25,
                'assemble': 5,
                'warm-linux-release-deps': 75,
            },
            '.github/workflows/ci-base-images.yml': {
                'build': 25,
                'publish': 10,
            },
            '.github/workflows/storage-acceptance.yml': {
                'diagnostics-probe-admission': 2,
                'diagnostics-probe': 5,
                'build-components': 125,
                'build': 10,
                'verify': 130,
                'capacity-long': 360,
                'full-node-long': 360,
                'summary': 5,
            },
            '.github/workflows/_reusable-ordinary-cache-retry.yml': {'ordinary-cache-retry': 10},
            '.github/workflows/ordinary-cache.yml': {'oasis7-test-build-trusted': 90, 'alert': 3,
                                                     'ordinary-cache-retry': 10, 'cache-maintenance': 5},
            '.github/workflows/rust-cache.yml': {
                'browser-archive-cache': 4,
                'rust-image-native-cache': 16,
                'rust-image-component-cache': 26,
                'web-wasm-cache': 15,
                'windows-qualification-cache': 18,
            },
            '.github/workflows/rust-label-noop-cleanup.yml': {
                'delete-skipped-label-noop': 2,
            },
        }
        all_workflows = {
            p.relative_to(ROOT).as_posix()
            for p in (ROOT / '.github/workflows').iterdir()
            if p.is_file() and p.suffix in ('.yml', '.yaml')
        }
        self.assertEqual(
            all_workflows - self.PACKAGING_WORKFLOWS,
            set(expected_limits.keys()),
            'Every non-packaging workflow must be registered in StablePrJobTimeoutContractTests',
        )
        resolved_actuals = {}
        for rel_path, limits in expected_limits.items():
            wf_text = (ROOT / rel_path).read_text()
            jobs = workflow_jobs(wf_text)
            self.assertEqual(set(jobs.keys()), set(limits.keys()), rel_path)
            resolved_actuals[rel_path] = {}
            for job_name, max_minutes in limits.items():
                with self.subTest(workflow=rel_path, job=job_name):
                    uses_match = re.search(r'^    uses:\s*(\./\.github/workflows/_reusable-[^\s]+\.yml)\s*$', jobs[job_name], re.M)
                    if uses_match:
                        callee_rel = uses_match.group(1).removeprefix('./')
                        self.assertTrue((ROOT / callee_rel).is_file())
                        continue
                    if job_name == 'workspace-support-other':
                        contexts = workspace_support_timeout_cases(jobs[job_name])
                        self.assertLessEqual(max(contexts.values()), max_minutes)
                        for step in re.findall(r'^        timeout-minutes:\s*(\d+)\s*$', jobs[job_name], re.M):
                            self.assertLess(int(step), min(contexts.values()))
                        resolved_actuals[rel_path][job_name] = contexts
                        continue
                    if job_name == 'oasis7-required':
                        expr_match = re.search(r'^    timeout-minutes:\s*(\$\{\{.+?\}\})\s*$', jobs[job_name], re.M)
                        self.assertIsNotNone(expr_match, f'{rel_path}:{job_name} must declare expression timeout-minutes')
                        stripped_expr = re.sub(r"'[^']*'", "''", expr_match.group(1))
                        branches = [int(v) for v in re.findall(r'(?:&&|\|\|)\s*(\d+)\b', stripped_expr)]
                        self.assertGreaterEqual(len(branches), 2)
                        self.assertGreater(min(branches), 0)
                        self.assertLessEqual(max(branches), max_minutes)
                        for step in re.findall(r'^        timeout-minutes:\s*(\d+)\s*$', jobs[job_name], re.M):
                            self.assertLess(int(step), min(branches))
                        resolved_actuals[rel_path][job_name] = max(branches)
                        continue
                    if rel_path == '.github/workflows/codeql.yml' and job_name == 'analyze':
                        self.assertIn('    timeout-minutes: ${{ matrix.timeout_minutes }}\n', jobs[job_name])
                        fn_block = wf_text.split('def timeout_minutes(language):\n', 1)[1].split('checkout =', 1)[0]
                        branches = [int(v) for v in re.findall(r'\b(\d+)\b', fn_block)]
                        self.assertEqual(sorted(branches), [12, 45, 90])
                        self.assertLessEqual(max(branches), max_minutes)
                        for step in re.findall(r'^        timeout-minutes:\s*(\d+)\s*$', jobs[job_name], re.M):
                            self.assertLess(int(step), min(branches))
                        resolved_actuals[rel_path][job_name] = max(branches)
                        continue
                    match = re.search(r'^    timeout-minutes:\s*(\d+)\s*$', jobs[job_name], re.M)
                    self.assertIsNotNone(match, f'{rel_path}:{job_name} must declare explicit timeout-minutes')
                    actual = int(match.group(1))
                    self.assertGreater(actual, 0)
                    self.assertLessEqual(actual, max_minutes)
                    for step_timeout in re.findall(r'^        timeout-minutes:\s*(\d+)\s*$', jobs[job_name], re.M):
                        self.assertLess(int(step_timeout), actual,
                                        f'{rel_path}:{job_name} step timeout must be strictly less than job timeout')
                    resolved_actuals[rel_path][job_name] = actual
        pr_actuals = resolved_actuals.get('.github/workflows/rust.yml', {})
        full_actuals = resolved_actuals.get('.github/workflows/rust-full.yml', {})
        for shared_job in sorted(set(pr_actuals).intersection(full_actuals)):
            with self.subTest(shared_job=shared_job):
                if shared_job == 'oasis7-required':
                    # WorkflowCorePart11 compares shared lanes individually. The standard
                    # inline PR Runtime exception has no rust-full workflow counterpart.
                    continue
                if shared_job == 'workspace-support-other':
                    self.assertEqual(set(full_actuals[shared_job]), set(pr_actuals[shared_job]))
                    for context in pr_actuals[shared_job]:
                        self.assertGreaterEqual(full_actuals[shared_job][context], pr_actuals[shared_job][context])
                    continue
                self.assertGreaterEqual(
                    full_actuals[shared_job], pr_actuals[shared_job],
                    f'rust-full.yml:{shared_job} runs the full superset and must not have a tighter timeout than rust.yml',
                )

    def test_support_budget_rejects_reversed_scope_and_expanded_host_or_signer(self):
        for path in ('.github/workflows/rust.yml', '.github/workflows/rust-full.yml'):
            job = workflow_jobs((ROOT / path).read_text())['workspace-support-other']
            budgets = workspace_support_timeout_cases(job)
            driver = ast.parse((ROOT / 'tools/action_seed_codegen/check-json-features.py').read_text())
            limits = [kw.value.value for n in ast.walk(driver) if isinstance(n, ast.Call)
                      for kw in n.keywords if kw.arg == 'timeout_seconds' and isinstance(kw.value, ast.Constant)]
            self.assertEqual(limits, [600])
            self.assertLess(limits[0], min(budgets.values()) * 60)
            for old, new in (("(matrix.execution == 'image' || matrix.execution == 'image-rest')", "matrix.execution == 'host'"),
                             ("(matrix.execution == 'image' || matrix.execution == 'image-rest')", "matrix.execution != 'host'"),
                             ("matrix.execution == 'image-rest'", "matrix.execution == 'image-action-seed'"),
                             ("scope == 'full'", "scope == 'targeted'"),
                             ('test_policy_changed == true', 'test_policy_changed == false'),
                             ('&& 60 || 35', '&& 35 || 60'), ('&& 60 || 35', '&& 61 || 35')):
                with self.subTest(path=path, mutation=(old, new)):
                    self.assertIn(old, job)
                    with self.assertRaises(AssertionError):
                        workspace_support_timeout_cases(job.replace(old, new))


class ReleasePackagingJobTimeoutContractTests(unittest.TestCase):
    def test_release_packaging_workflows_declare_bounded_timeout_minutes_for_all_jobs(self):
        expected_limits = {
            '.github/workflows/_reusable-package-web-dist.yml': {
                'build-web-dist': 25,
            },
            '.github/workflows/_reusable-package-native.yml': {
                'package-native': 180,
                'package-native-trusted': 180,
            },
            '.github/workflows/testnet-packages.yml': {
                'plan': 5,
                'build-web-dist': 25,
                'package-native': 180,
                'package-native-trusted': 180,
                'package-installers': 90,
            },
            '.github/workflows/release-packages.yml': {
                'cache-bootstrap-maintenance': 5,
                'cache-maintenance': 5,
                'plan': 5,
                'release_gate_runtime_core': 40,
                'release_gate_runtime_support': 25,
                'release_gate_runtime_sync': 35,
                'release_gate_web': 25,
                'release_gate_soak': 25,
                'release_gate': 5,
                'build-web-dist': 20,
                'package-native': 180,
                'publish-release': 10,
                'package-index': 5,
            },
        }
        self.assertEqual(set(expected_limits.keys()), StablePrJobTimeoutContractTests.PACKAGING_WORKFLOWS)
        for rel_path, limits in expected_limits.items():
            jobs = workflow_jobs((ROOT / rel_path).read_text())
            self.assertEqual(set(jobs.keys()), set(limits.keys()), rel_path)
            for job_name, max_minutes in limits.items():
                with self.subTest(workflow=rel_path, job=job_name):
                    uses_match = re.search(r'^    uses:\s*(\./\.github/workflows/_reusable-[^\s]+\.yml)\s*$', jobs[job_name], re.M)
                    if uses_match:
                        self.assertTrue((ROOT / uses_match.group(1).removeprefix('./')).is_file())
                        continue
                    match = re.search(r'^    timeout-minutes:\s*(\d+)\s*$', jobs[job_name], re.M)
                    self.assertIsNotNone(match, f'{rel_path}:{job_name} must declare explicit timeout-minutes')
                    actual = int(match.group(1))
                    self.assertGreater(actual, 0)
                    self.assertLessEqual(actual, max_minutes)
                    for step_timeout in re.findall(r'^        timeout-minutes:\s*(\d+)\s*$', jobs[job_name], re.M):
                        self.assertLess(int(step_timeout), actual,
                                        f'{rel_path}:{job_name} step timeout must be strictly less than job timeout')

    def test_reusable_workflow_call_with_never_references_runner_context(self):
        for wf_path in sorted((ROOT / '.github/workflows').glob('*.yml')):
            for job_name, job_body in workflow_jobs(wf_path.read_text()).items():
                with_match = re.search(r'^    with:\s*(?:&\S+)?\n(.*?)(?=^    \S|\Z)', job_body, re.M | re.S)
                if with_match:
                    self.assertNotIn('runner.', with_match.group(1),
                                     f'{wf_path.name}:{job_name} with: must not reference runner.* context')


class DependabotCoverageGuardTests(unittest.TestCase):
    EXCLUDED_NPM_DIRECTORIES = {
        '/.github/actions/cache-sdk': 'vendored fixed actions/cache 55cc SDK closure; update patch/provenance together',
        '/tools/oasis7-command-center/ui': 'paused desktop command center prototype UI; excluded from automated npm churn',
    }
    EXCLUDED_CARGO_DIRECTORIES = {
        '/tools/oasis7-ci': 'zero-dependency standalone pure-std CI foundation workspace (#8985)',
        '/tools/oasis7-command-center': 'paused desktop command center prototype workspace; excluded from automated Cargo churn',
        '/tools/action_seed_codegen/tests/fixtures/json_features': 'pinned codegen compatibility fixture; locked to tested feature matrix',
        **({
            '/third_party/oasis7-ci': 'frozen versioned CI foundation source release (#8835)',
        } if (ROOT / 'third_party/oasis7-ci/Cargo.toml').is_file() else {}),
        **({
            f'/{p.parent.relative_to(ROOT).as_posix()}': 'vendored offline anchor crate for frozen third_party/oasis7-ci (#8835)'
            for p in sorted((ROOT / 'third_party/oasis7-ci/vendor').glob('*/Cargo.toml'))
        } if (ROOT / 'third_party/oasis7-ci/vendor').is_dir() else {}),
        '/tools/wasm_build_suite/templates/minimal_module': 'zero-dependency minimal template',
        '/vendor/if-watch-3.2.2': 'vendored crate patched by root Cargo.toml',
        '/vendor/libp2p-quic-0.15.0': 'vendored crate patched by root Cargo.toml',
        '/vendor/snow-0.10.0': 'vendored crate patched by root Cargo.toml',
        **({
            '/vendor/rustls-0.23.46': 'archive-pinned Linux WorldService source; update checksum and provenance together',
        } if (ROOT / 'vendor/rustls-0.23.46/Cargo.toml').is_file() else {}),
        **({
            '/vendor/h2-0.4.15': 'archive-pinned Linux WorldService source; update checksum and provenance together',
        } if (ROOT / 'vendor/h2-0.4.15/Cargo.toml').is_file() else {}),
        **({
            '/vendor/ring-0.17.14': 'excluded pristine Ring archive; small trusted import keeps Registry updates independent',
        } if (ROOT / 'vendor/ring-0.17.14/Cargo.toml').is_file() else {}),
    }
    EXCLUDED_DOCKER_DIRECTORIES = {
        '/docker/ci-base': 'UBUNTU_BASE ARG is workflow-supplied with no Dockerfile default',
    }

    @staticmethod
    def _parse_dependabot_directories(text):
        updates = {}
        current_ecosystem = None
        in_directories = False
        for raw_line in text.splitlines():
            stripped = raw_line.split('#', 1)[0].rstrip()
            if not stripped.strip():
                continue
            eco_match = re.match(r'^  -\s+package-ecosystem:\s*["\']?([^"\'\s]+)["\']?\s*$', stripped)
            if eco_match:
                current_ecosystem = eco_match.group(1)
                updates.setdefault(current_ecosystem, [])
                in_directories = False
                continue
            if current_ecosystem is None:
                continue
            dir_match = re.match(r'^    directory:\s*["\']?([^"\'\s]+)["\']?\s*$', stripped)
            if dir_match:
                updates[current_ecosystem].append(dir_match.group(1))
                in_directories = False
                continue
            if re.match(r'^    directories:\s*$', stripped):
                in_directories = True
                continue
            if in_directories:
                item_match = re.match(r'^      -\s*["\']?([^"\'\s]+)["\']?\s*$', stripped)
                if item_match:
                    updates[current_ecosystem].append(item_match.group(1))
                    continue
                if re.match(r'^    \S', stripped):
                    in_directories = False
        return updates

    @staticmethod
    def _tracked_manifest_directories(filename_pattern):
        output = subprocess.check_output(['git', '-C', str(ROOT), 'ls-files', '-z'])
        dirs = set()
        for raw_path in output.decode('utf-8').split('\0'):
            if not raw_path:
                continue
            name = raw_path.rsplit('/', 1)[-1]
            if not re.fullmatch(filename_pattern, name):
                continue
            parent = raw_path.rsplit('/', 1)[0] if '/' in raw_path else ''
            dirs.add('/' if not parent else '/' + parent)
        return dirs

    @staticmethod
    def _matches_any(directory, patterns):
        import fnmatch
        return any(fnmatch.fnmatchcase(directory, pattern) for pattern in patterns)

    @staticmethod
    def _cargo_workspace_member_directories(workspace_dir):
        import fnmatch
        import tomllib
        manifest = ROOT / (workspace_dir.lstrip('/') + '/Cargo.toml' if workspace_dir != '/' else 'Cargo.toml')
        data = tomllib.loads(manifest.read_text(encoding='utf-8'))
        workspace = data.get('workspace')
        if not isinstance(workspace, dict):
            return set()
        members = workspace.get('members') or []
        base = '' if workspace_dir == '/' else workspace_dir.lstrip('/')
        member_dirs = set()
        for member in members:
            rel = f'{base}/{member}' if base else member
            if any(ch in rel for ch in '*?['):
                for candidate in DependabotCoverageGuardTests._tracked_manifest_directories(r'Cargo\.toml'):
                    if fnmatch.fnmatchcase(candidate.lstrip('/'), rel):
                        member_dirs.add(candidate)
            else:
                member_dirs.add('/' + rel.strip('/'))
        return member_dirs

    def _assert_ecosystem_coverage(self, ecosystem, manifest_dirs, configured_patterns, excluded):
        import fnmatch
        self.assertGreater(len(configured_patterns), 0, f'{ecosystem} must declare at least one directory')

        for pattern in configured_patterns:
            matched = [d for d in manifest_dirs if fnmatch.fnmatchcase(d, pattern)]
            self.assertGreater(
                len(matched),
                0,
                f'.github/dependabot.yml {ecosystem} entry {pattern!r} does not match any tracked manifest',
            )

        excluded_set = set(excluded)
        stale_exclusions = sorted(excluded_set - manifest_dirs)
        self.assertEqual(
            stale_exclusions,
            [],
            f'Stale {ecosystem} exclusion allowlist entries: {stale_exclusions}',
        )

        overlapping = sorted(d for d in excluded_set if self._matches_any(d, configured_patterns))
        self.assertEqual(
            overlapping,
            [],
            f'{ecosystem} directories are both covered by dependabot.yml and excluded: {overlapping}',
        )

        uncovered = sorted(
            d for d in manifest_dirs
            if d not in excluded_set and not self._matches_any(d, configured_patterns)
        )
        self.assertEqual(
            uncovered,
            [],
            f'Uncovered {ecosystem} manifest directories (add to .github/dependabot.yml or explicit exclusion allowlist): {uncovered}',
        )

    def test_dependabot_covers_all_non_excluded_manifests(self):
        dependabot_path = ROOT / '.github/dependabot.yml'
        updates = self._parse_dependabot_directories(dependabot_path.read_text(encoding='utf-8'))

        self.assertIn('/', updates.get('github-actions', []), 'github-actions must cover /')

        npm_dirs = self._tracked_manifest_directories(r'package\.json')
        self._assert_ecosystem_coverage(
            'npm',
            npm_dirs,
            updates.get('npm', []),
            self.EXCLUDED_NPM_DIRECTORIES,
        )

        all_cargo_dirs = self._tracked_manifest_directories(r'Cargo\.toml')
        cargo_patterns = updates.get('cargo', [])
        covered_cargo_roots = {d for d in all_cargo_dirs if self._matches_any(d, cargo_patterns)}
        excluded_cargo_roots = set(self.EXCLUDED_CARGO_DIRECTORIES) & all_cargo_dirs
        workspace_members = set()
        for ws_root in covered_cargo_roots | excluded_cargo_roots:
            workspace_members.update(self._cargo_workspace_member_directories(ws_root))
        standalone_cargo_dirs = all_cargo_dirs - workspace_members

        redundant_member_patterns = sorted(
            p for p in cargo_patterns
            if p in workspace_members
        )
        self.assertEqual(
            redundant_member_patterns,
            [],
            f'Redundant cargo entries already covered by a parent workspace: {redundant_member_patterns}',
        )
        self._assert_ecosystem_coverage(
            'cargo',
            standalone_cargo_dirs,
            cargo_patterns,
            self.EXCLUDED_CARGO_DIRECTORIES,
        )

        docker_dirs = self._tracked_manifest_directories(r'Dockerfile(\.[^/]+)?')
        self._assert_ecosystem_coverage(
            'docker',
            docker_dirs,
            updates.get('docker', []),
            self.EXCLUDED_DOCKER_DIRECTORIES,
        )

    def test_zero_dependency_cargo_exclusions_declare_zero_external_dependencies(self):
        import tomllib

        zero_dep_dirs = (
            '/tools/oasis7-ci',
            '/tools/wasm_build_suite/templates/minimal_module',
        )
        for rel_dir in zero_dep_dirs:
            with self.subTest(directory=rel_dir):
                self.assertIn(rel_dir, self.EXCLUDED_CARGO_DIRECTORIES)
                manifest_path = ROOT / rel_dir.lstrip('/') / 'Cargo.toml'
                self.assertTrue(manifest_path.is_file(), f'missing Cargo.toml for {rel_dir}')
                manifest = tomllib.loads(manifest_path.read_text(encoding='utf-8'))
                guidance = (
                    f'{rel_dir} is excluded from .github/dependabot.yml only while it remains '
                    f'zero-dependency; add {rel_dir!r} to .github/dependabot.yml cargo directories '
                    f'if external dependencies are introduced'
                )
                for section in ('dependencies', 'dev-dependencies', 'build-dependencies'):
                    self.assertEqual(manifest.get(section) or {}, {}, f'{section} not empty: {guidance}')
                ws_tbl = manifest.get('workspace')
                if isinstance(ws_tbl, dict):
                    self.assertEqual(ws_tbl.get('dependencies') or {}, {}, f'workspace.dependencies not empty: {guidance}')
                target_tbl = manifest.get('target')
                if isinstance(target_tbl, dict):
                    for cfg_name, cfg_tbl in sorted(target_tbl.items()):
                        if isinstance(cfg_tbl, dict):
                            for section in ('dependencies', 'dev-dependencies', 'build-dependencies'):
                                self.assertEqual(
                                    cfg_tbl.get(section) or {},
                                    {},
                                    f'target.{cfg_name}.{section} not empty: {guidance}',
                                )

        lock_path = ROOT / 'tools/oasis7-ci/Cargo.lock'
        self.assertTrue(lock_path.is_file(), 'missing tools/oasis7-ci/Cargo.lock')
        lock_data = tomllib.loads(lock_path.read_text(encoding='utf-8'))
        packages = lock_data.get('package')
        self.assertIsInstance(packages, list)
        self.assertEqual(
            len(packages),
            1,
            'tools/oasis7-ci/Cargo.lock has external crate packages; add "/tools/oasis7-ci" to .github/dependabot.yml',
        )
        self.assertEqual(packages[0].get('name'), 'oasis7-ci')
        self.assertEqual(
            packages[0].get('dependencies') or [],
            [],
            'oasis7-ci declared dependencies in Cargo.lock; add "/tools/oasis7-ci" to .github/dependabot.yml',
        )


class FleetHealthSubcontractsExecutionTests(unittest.TestCase):
    @staticmethod
    def _step_conditions(job):
        steps = re.findall(r'^      - .*?(?=^      - |\Z)', job, re.M | re.S)
        result = {}
        for step in steps:
            name_match = re.search(r'^      - name: (.+)$', step, re.M)
            if not name_match:
                continue
            cond_match = re.search(r'^        if: (.*?)(?=^        [a-z-]+:|\Z)', step, re.M | re.S)
            if cond_match:
                result[name_match.group(1)] = cond_match.group(1)
        return result

    @staticmethod
    def _eval_matrix_os(expr, values):
        body = expr.strip().removeprefix('${{').removesuffix('}}').strip()
        full_oses = ['ubuntu-24.04', 'windows-2022', 'macos-15']
        pr_oses = ['ubuntu-24.04', 'windows-2022']
        win_only = ['windows-2022']
        mapping = {
            'fromJSON(\'["ubuntu-24.04","windows-2022","macos-15"]\')': full_oses,
            'fromJSON(\'["ubuntu-24.04","windows-2022"]\')': pr_oses,
            'fromJSON(\'["windows-2022"]\')': win_only,
            **values,
        }
        for token, val in sorted(mapping.items(), key=lambda item: -len(item[0])):
            body = body.replace(token, repr(val))
        # Evaluate GitHub Actions && / || short-circuit value semantics via Python and/or
        body = re.sub(r'!(?!=)', 'not ', body.replace('&&', ' and ').replace('||', ' or '))
        return eval(
            ' '.join(body.split()),
            {'__builtins__': {}},
            {'join': lambda items, sep=',': sep.join(items or ())},
        )

    def test_fleet_health_matrix_and_subcontract_steps_slice_and_fallback_safely(self):
        fleet = JOBS['fleet-health']
        matrix_expr = re.search(r'^\s+os: (\$\{\{.*\}\})$', fleet, re.M).group(1)
        self.assertNotIn('macos-15', matrix_expr)
        full_fleet = workflow_jobs((ROOT / '.github/workflows/rust-full.yml').read_text())['fleet-health']
        full_matrix_expr = re.search(r'^\s+os: (\$\{\{.*\}\})$', full_fleet, re.M).group(1)
        self.assertIn('["ubuntu-24.04","windows-2022","macos-15"]', full_matrix_expr)
        self.assertIn('--require-darwin', full_fleet)
        conds = self._step_conditions(fleet)

        def base_vals(*, scope='targeted', ver=1, checks=(), oses=(), run_fleet='true', run_win='false'):
            filtered_oses = [item for item in oses if item != 'macos-15']
            if ver == 1 and scope not in ('full', 'explicit-full') and oses and not filtered_oses:
                filtered_oses = ['ubuntu-24.04']
            elif ver != 1 or scope in ('full', 'explicit-full') or not oses:
                filtered_oses = []
            return {
                'needs.select.outputs.run_fleet_health': run_fleet,
                'needs.select.outputs.run_windows_rollout': run_win,
                'needs.select.outputs.fleet_health_oses': json.dumps(filtered_oses, separators=(',', ':')),
                'fromJSON(needs.select.outputs.fleet_health_oses)': filtered_oses,
                'fromJSON(needs.select.outputs.plan).scope': scope,
                'fromJSON(needs.select.outputs.plan).contract_job_consolidation_version': 5,
                'fromJSON(needs.select.outputs.plan).fleet_health_subcontracts_version': ver,
                'fromJSON(needs.select.outputs.plan).fleet_health_checks': list(checks),
                'fromJSON(needs.select.outputs.plan).fleet_health_oses': list(oses),
            }

        # 1) Targeted subcontract matrix.os slicing + full/legacy/empty fallbacks (PR drops macos-15; full retains 3-OS)
        self.assertEqual(
            self._eval_matrix_os(matrix_expr, base_vals(checks=['host_cleanup'], oses=['ubuntu-24.04', 'macos-15'])),
            ['ubuntu-24.04'],
        )
        self.assertEqual(
            self._eval_matrix_os(matrix_expr, base_vals(checks=['macos_signer'], oses=['macos-15'])),
            ['ubuntu-24.04'],
        )
        self.assertEqual(
            self._eval_matrix_os(matrix_expr, base_vals(run_fleet='false', run_win='true', checks=[], oses=['windows-2022'])),
            ['windows-2022'],
        )
        for full_scope in ('full', 'explicit-full'):
            self.assertEqual(
                self._eval_matrix_os(matrix_expr, base_vals(scope=full_scope, checks=['macos_signer'], oses=['macos-15'])),
                ['ubuntu-24.04', 'windows-2022'],
            )
            self.assertEqual(
                self._eval_matrix_os(full_matrix_expr, base_vals(scope=full_scope, checks=['macos_signer'], oses=['macos-15'])),
                ['ubuntu-24.04', 'windows-2022', 'macos-15'],
            )
        self.assertEqual(
            self._eval_matrix_os(matrix_expr, base_vals(ver=None, checks=[], oses=[])),
            ['ubuntu-24.04', 'windows-2022'],
        )
        self.assertEqual(
            self._eval_matrix_os(matrix_expr, base_vals(run_fleet='false', run_win='false', checks=[], oses=[])),
            ['windows-2022'],
        )

        # 2) Step gating across subcontracts: host_cleanup skips Rust on Linux & macOS
        cleanup_vals = base_vals(checks=['host_cleanup'], oses=['ubuntu-24.04', 'macos-15'])
        for runner_os in ('Linux', 'macOS'):
            vals = cleanup_vals | {'runner.os': runner_os}
            self.assertFalse(effective_job_condition(conds['Execute selected group'], vals, ('success',)))
            self.assertFalse(effective_job_condition(conds['Prepare native filesystem contract Rust toolchain'], vals, ('success',)))
            self.assertFalse(effective_job_condition(conds['Verify hosted access cross-process ownership on native host'], vals, ('success',)))
            self.assertFalse(effective_job_condition(conds['Verify private context filesystem and caller on macOS'], vals, ('success',)))
            self.assertFalse(effective_job_condition(conds['Verify local signer contracts on macOS'], vals, ('success',)))
            self.assertTrue(effective_job_condition(conds['Verify cleanup on native host'], vals, ('success',)))
            self.assertEqual(
                effective_job_condition(conds['Ensure Linux process inspection dependency'], vals, ('success',)),
                runner_os == 'Linux',
            )

        # 3) Mixed macos_signer + host_cleanup installs Rust ONLY on macOS, not Linux
        mixed_vals = base_vals(checks=['macos_signer', 'host_cleanup'], oses=['ubuntu-24.04', 'macos-15'])
        self.assertFalse(effective_job_condition(
            conds['Prepare native filesystem contract Rust toolchain'],
            mixed_vals | {'runner.os': 'Linux'}, ('success',),
        ))
        self.assertTrue(effective_job_condition(
            conds['Prepare native filesystem contract Rust toolchain'],
            mixed_vals | {'runner.os': 'macOS'}, ('success',),
        ))
        self.assertTrue(effective_job_condition(
            conds['Verify local signer contracts on macOS'],
            mixed_vals | {'runner.os': 'macOS'}, ('success',),
        ))

        # 4) fleet_script runs Python collector without Rust toolchain on all 3 OSes; windows_rollout-only runs only Windows rollout
        win_rollout_vals = base_vals(run_fleet='false', run_win='true', checks=[], oses=['windows-2022']) | {'runner.os': 'Windows'}
        self.assertTrue(effective_job_condition(conds['Execute consolidated Windows rollout contract'], win_rollout_vals, ('success',)))
        self.assertFalse(effective_job_condition(conds['Execute selected group'], win_rollout_vals, ('success',)))
        self.assertFalse(effective_job_condition(conds['Prepare native filesystem contract Rust toolchain'], win_rollout_vals, ('success',)))
        self.assertFalse(effective_job_condition(conds['Verify hosted access cross-process ownership on native host'], win_rollout_vals, ('success',)))

        fleet_script_vals = base_vals(checks=['fleet_script'], oses=['ubuntu-24.04', 'windows-2022', 'macos-15'])
        for runner_os in ('Linux', 'Windows', 'macOS'):
            vals = fleet_script_vals | {'runner.os': runner_os}
            self.assertTrue(effective_job_condition(conds['Execute selected group'], vals, ('success',)))
            self.assertFalse(effective_job_condition(conds['Prepare native filesystem contract Rust toolchain'], vals, ('success',)))
            self.assertFalse(effective_job_condition(conds['Verify hosted access cross-process ownership on native host'], vals, ('success',)))
            self.assertFalse(effective_job_condition(conds['Verify cleanup on native host'], vals, ('success',)))

        # 5) Legacy BASE (ver=None) and full/explicit-full run all platform-appropriate steps
        for fallback_vals in (
            base_vals(ver=None, checks=[], oses=[]),
            base_vals(scope='full', checks=[], oses=[]),
            base_vals(scope='explicit-full', checks=[], oses=[]),
        ):
            for runner_os in ('Linux', 'Windows', 'macOS'):
                vals = fallback_vals | {'runner.os': runner_os}
                self.assertTrue(effective_job_condition(conds['Execute selected group'], vals, ('success',)))
                self.assertTrue(effective_job_condition(conds['Prepare native filesystem contract Rust toolchain'], vals, ('success',)))
                self.assertTrue(effective_job_condition(conds['Verify hosted access cross-process ownership on native host'], vals, ('success',)))
                self.assertEqual(
                    effective_job_condition(conds['Verify local signer contracts on macOS'], vals, ('success',)),
                    runner_os == 'macOS',
                )
                self.assertEqual(
                    effective_job_condition(conds['Verify cleanup on native host'], vals, ('success',)),
                    runner_os != 'Windows',
                )


MAX_PYTHON_TEST_SCRIPT_LINES = 2500


def _is_python_test_script(path: Path) -> bool:
    name = path.name
    return name.endswith('.test.py') or (name.startswith('test_') and name.endswith('.py'))


def find_oversized_python_test_scripts(
    scripts_dir: Path,
    *,
    max_lines: int = MAX_PYTHON_TEST_SCRIPT_LINES,
) -> tuple[int, list[tuple[str, int]]]:
    """Scan scripts_dir recursively and return (scanned_count, [(rel_path, line_count), ...])."""
    scanned = 0
    violations: list[tuple[str, int]] = []
    for path in sorted(scripts_dir.rglob('*.py')):
        if '__pycache__' in path.parts or not path.is_file():
            continue
        if not _is_python_test_script(path):
            continue
        scanned += 1
        line_count = len(path.read_text(encoding='utf-8').splitlines())
        if line_count > max_lines:
            rel = path.relative_to(scripts_dir).as_posix()
            violations.append((rel, line_count))
    return scanned, violations


class PythonTestScriptLineCapGuardTests(unittest.TestCase):
    """Fail-closed ceiling preventing oversized monolithic Python test scripts (Refs #7068)."""

    def test_all_scripts_python_test_files_stay_within_line_cap(self):
        scanned, violations = find_oversized_python_test_scripts(ROOT / 'scripts')
        self.assertGreaterEqual(
            scanned,
            50,
            f'expected >= 50 Python test scripts under scripts/, got {scanned}',
        )
        self.assertEqual(
            violations,
            [],
            'Oversized Python test scripts exceed the '
            f'{MAX_PYTHON_TEST_SCRIPT_LINES}-line cap (split into modular subsuites; see #7068):\n'
            + '\n'.join(
                f'  scripts/{rel}: {count} lines (limit <= {MAX_PYTHON_TEST_SCRIPT_LINES})'
                for rel, count in violations
            ),
        )

    def test_line_cap_guard_accepts_files_at_exact_limit_and_ignores_non_test_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'ok.test.py').write_text('x = 1\n' * MAX_PYTHON_TEST_SCRIPT_LINES, encoding='utf-8')
            nested = root / 'security'
            nested.mkdir()
            (nested / 'test_ok.py').write_text('x = 1\n' * MAX_PYTHON_TEST_SCRIPT_LINES, encoding='utf-8')
            (root / 'helper_not_a_test.py').write_text(
                'x = 1\n' * (MAX_PYTHON_TEST_SCRIPT_LINES + 500),
                encoding='utf-8',
            )
            scanned, violations = find_oversized_python_test_scripts(root)
            self.assertEqual(scanned, 2)
            self.assertEqual(violations, [])

    def test_line_cap_guard_rejects_oversized_top_level_and_nested_test_scripts(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'oversized.test.py').write_text(
                'x = 1\n' * (MAX_PYTHON_TEST_SCRIPT_LINES + 1),
                encoding='utf-8',
            )
            nested = root / 'security'
            nested.mkdir()
            (nested / 'test_nested_oversized.py').write_text(
                'x = 1\n' * (MAX_PYTHON_TEST_SCRIPT_LINES + 42),
                encoding='utf-8',
            )
            scanned, violations = find_oversized_python_test_scripts(root)
            self.assertEqual(scanned, 2)
            self.assertEqual(
                violations,
                [
                    ('oversized.test.py', MAX_PYTHON_TEST_SCRIPT_LINES + 1),
                    ('security/test_nested_oversized.py', MAX_PYTHON_TEST_SCRIPT_LINES + 42),
                ],
            )



class WindowsWalContract(unittest.TestCase):
    def setUp(self):
        self.raw = (ROOT / '.github/workflows/rust.yml').read_text()
        self.package = re.search(r'WAL_PACKAGE: ([a-z0-9_]+)', self.raw)[1]
        self.cas = re.search(r'CAS_PACKAGE: ([a-z0-9_]+)', self.raw)[1]
        self.private_fs = re.search(r'PRIVATE_FS_PACKAGE: ([a-z0-9_]+)', self.raw)[1]

    def code(self, marker, end):
        return textwrap.dedent(self.raw.split(marker, 1)[1].split(end, 1)[0])

    def select(self, plan, cas=False, private_fs=False, changed_files=None):
        code = self.code("python3 - <<'PY_WINDOWS_WAL'\n", '          PY_WINDOWS_WAL')
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'selection.json').write_text(json.dumps(plan))
            if changed_files is not None:
                (root / 'changed-files.txt').write_text('\n'.join(changed_files) + ('\n' if changed_files else ''))
            output = root / 'output'
            subprocess.run([sys.executable, '-c', code], check=True, env={
                **os.environ, 'RUNNER_TEMP': directory, 'GITHUB_OUTPUT': str(output),
                'WAL_PACKAGE': self.package, 'CAS_PACKAGE': self.cas, 'PRIVATE_FS_PACKAGE': self.private_fs,
            })
            outputs = dict(line.split('=', 1) for line in output.read_text().splitlines())
            self.assertEqual(set(outputs), {'selected', 'package', 'cas-selected', 'cas-package', 'private-fs-selected', 'private-fs-package'})
            self.assertEqual(outputs['cas-package'], self.cas)
            self.assertEqual(outputs['package'], self.package)
            self.assertIn(outputs['selected'], ('true', 'false'))
            return outputs['private-fs-selected' if private_fs else 'cas-selected' if cas else 'selected'] == 'true'

    def test_selection_is_conservative_and_does_not_rely_on_new_policy_fields(self):
        def plan(packages, profile='pr-fast'):
            return dict(scope='targeted', execution_profile=profile,
                        architecture=dict(version=1, mode='targeted', packages=packages))
        for value in ({}, [], dict(scope='full'), dict(scope='explicit-full'),
                      plan(None), plan([self.package]), plan(['x', 'x']), plan([{}])):
            with self.subTest(value=value):
                self.assertTrue(self.select(value))
        self.assertFalse(self.select(plan([])))
        self.assertFalse(self.select(plan(['unrelated'])))
        bad = plan([])
        bad['architecture']['version'] = True
        self.assertTrue(self.select(bad))
        # Narrowed pr-fast selection: unrelated runtime edits skip; WAL/Windows/lock/FS/CAS/build-config trigger
        self.assertFalse(self.select(plan([self.package]), changed_files=['crates/oasis7_runtime/src/domains/monetary/settlement.rs']))
        for relevant in (
            'crates/oasis7_runtime/src/stage_s1/anchored_writer.rs',
            'crates/oasis7_runtime/src/tests/stage_s1_recovery.rs',
            'crates/oasis7_runtime/src/lib.rs',
            'crates/oasis7_runtime/Cargo.toml',
            'crates/oasis7_cas/src/lib.rs',
            'crates/oasis7_proto/src/orthogonal_intent/mod.rs',
            'crates/oasis7_proto/Cargo.toml',
            'Cargo.lock',
            '.github/workflows/rust.yml',
            'crates/oasis7_runtime/src/process_lock.rs',
        ):
            with self.subTest(relevant=relevant):
                self.assertTrue(self.select(plan([self.package]), changed_files=[relevant]))
        # Fail closed on non-pr-fast, unavailable marker, or empty changed-files.txt
        self.assertTrue(self.select(plan([self.package], profile='main-fast'),
                                    changed_files=['crates/oasis7_runtime/src/domains/monetary/settlement.rs']))
        self.assertTrue(self.select(plan([self.package]), changed_files=['# unavailable']))
        self.assertTrue(self.select(plan([self.package]), changed_files=[]))

    def test_independent_windows_contract_preserves_native_routes(self):
        legacy = dict(scope='targeted', execution_profile='pr-fast',
                      architecture=dict(version=1, mode='targeted', packages=[]))
        for packages in ([], [self.package], [self.cas], [self.private_fs]):
            old = dict(legacy, architecture=dict(version=1, mode='targeted', packages=packages))
            explicit = dict(old, windows_qualification=dict(version=1, mode='targeted', packages=packages))
            for cas, private_fs in ((False, False), (True, False), (False, True)):
                self.assertEqual(self.select(old, cas=cas, private_fs=private_fs),
                                 self.select(explicit, cas=cas, private_fs=private_fs))
        full_arch = dict(legacy, architecture=dict(version=1, mode='full', packages=[]))
        targeted = dict(version=1, mode='targeted', packages=[])
        self.assertFalse(self.select(dict(full_arch, windows_qualification=targeted)))
        scoped_fp = dict(
            legacy,
            architecture=dict(version=1, mode='targeted', packages=['unrelated'], feature_policy_scope_version=1),
            windows_qualification=dict(version=1, mode='targeted', packages=['unrelated']),
        )
        self.assertFalse(self.select(scoped_fp, changed_files=['crates/oasis7_chain_runtime/Cargo.toml']))
        for invalid in (None, {}, dict(targeted, version=2), dict(targeted, version=True),
                        dict(targeted, packages=['x', 'x']), dict(targeted, extra=True),
                        dict(targeted, mode='full')):
            value = dict(legacy, windows_qualification=invalid)
            self.assertTrue(self.select(value))
            self.assertTrue(self.select(value, cas=True))
            self.assertTrue(self.select(value, private_fs=True))
        self.assertTrue(self.select(dict(legacy, scope='full', windows_qualification=targeted)))
        # New architecture-only narrowing cannot authorize any Windows skip,
        # including when the independent snapshot is absent or malformed.
        for version in (1, 2, True, None):
            retirement = dict(legacy, architecture=dict(legacy['architecture'],
                                                        registry_retirement_version=version))
            for qualification in (retirement, dict(retirement, windows_qualification=None),
                                  dict(retirement, windows_qualification=targeted),
                                  dict(retirement, windows_qualification=dict(targeted, mode='full'))):
                with self.subTest(retirement=version, qualification=qualification):
                    for cas, private_fs in ((False, False), (True, False), (False, True)):
                        self.assertTrue(self.select(qualification, cas=cas, private_fs=private_fs))


    def test_selection_artifact_stages_single_directory_without_multiline_path(self):
        select_job = workflow_jobs(self.raw)['select']
        upload_block = select_job.split(
            'name: ${{ steps.selection-artifacts.outputs.selection_artifact }}\n', 1
        )[1].split('      - ', 1)[0]
        self.assertIn('path: ${{ runner.temp }}/ci-selection\n', upload_block)
        self.assertNotIn('path: |', upload_block)
        self.assertIn('if-no-files-found: error', upload_block)

        step = select_job.split('      - id: selection-artifacts\n', 1)[1].split('      - uses:', 1)[0]
        script = textwrap.dedent(step.split('        run: |\n', 1)[1])
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            output = root / 'github_output'
            # Without selection.json, ci-selection staging dir is not created (upload-artifact fails closed)
            res = subprocess.run(
                ['bash', '-euo', 'pipefail', '-c', script],
                env={**os.environ, 'RUNNER_TEMP': directory, 'GITHUB_RUN_ID': '42',
                     'GITHUB_RUN_ATTEMPT': '1', 'GITHUB_OUTPUT': str(output)},
                cwd=ROOT, text=True, capture_output=True,
            )
            self.assertEqual(res.returncode, 0, res.stderr)
            self.assertFalse((root / 'ci-selection').exists())

            # With selection.json present, both selection.json and changed-files.txt are staged in ci-selection/
            plan_payload = '{"scope":"targeted"}\n'
            (root / 'selection.json').write_text(plan_payload)
            res = subprocess.run(
                ['bash', '-euo', 'pipefail', '-c', script],
                env={**os.environ, 'RUNNER_TEMP': directory, 'GITHUB_RUN_ID': '42',
                     'GITHUB_RUN_ATTEMPT': '1', 'GITHUB_OUTPUT': str(output)},
                cwd=ROOT, text=True, capture_output=True,
            )
            self.assertEqual(res.returncode, 0, res.stderr)
            staged = root / 'ci-selection'
            self.assertEqual((staged / 'selection.json').read_text(), plan_payload)
            self.assertEqual((staged / 'changed-files.txt').read_text(), '# unavailable\n')
            self.assertEqual((root / 'changed-files.txt').read_text(), '# unavailable\n')
            self.assertEqual((root / 'selection.json').read_text(), plan_payload)
            self.assertIn('SOURCE_SHA: ${{ steps.select.outputs.source_sha }}', step)

            # Real Git repo: verify dual-leg PR merge-commit isolation vs target-only main advances
            repo = root / 'repo'
            repo.mkdir()
            git_env = {**os.environ, 'GIT_AUTHOR_NAME': 't', 'GIT_AUTHOR_EMAIL': 't@e',
                       'GIT_COMMITTER_NAME': 't', 'GIT_COMMITTER_EMAIL': 't@e'}
            subprocess.run(['git', 'init', '-q'], cwd=repo, env=git_env, check=True)
            for seed_rel in (
                'Cargo.toml',
                'crates/oasis7_client_api/src/lib.rs',
                'crates/oasis7_world_service/src/consensus_action_payload.rs',
                'crates/oasis7_world_service/src/client_session.rs',
            ):
                p = repo / seed_rel
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text('// base\n')
            subprocess.run(['git', 'add', '.'], cwd=repo, env=git_env, check=True)
            subprocess.run(['git', 'commit', '-qm', 'base'], cwd=repo, env=git_env, check=True)
            base_sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=repo, text=True).strip()

            # PR branch only modifies an irrelevant backend file in oasis7_world_service
            subprocess.run(['git', 'checkout', '-qb', 'pr-branch', base_sha], cwd=repo, env=git_env, check=True)
            (repo / 'crates/oasis7_world_service/src/consensus_action_payload.rs').write_text('// pr edit\n')
            subprocess.run(['git', 'add', 'crates/oasis7_world_service/src/consensus_action_payload.rs'],
                           cwd=repo, env=git_env, check=True)
            subprocess.run(['git', 'commit', '-qm', 'pr backend change'], cwd=repo, env=git_env, check=True)
            source_sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=repo, text=True).strip()

            # Meanwhile main advances after base_sha touching Cargo.toml and oasis7_client_api
            subprocess.run(['git', 'checkout', '-qb', 'main-branch', base_sha], cwd=repo, env=git_env, check=True)
            (repo / 'Cargo.toml').write_text('# main advanced\n')
            (repo / 'crates/oasis7_client_api/src/lib.rs').write_text('// main client advance\n')
            subprocess.run(['git', 'add', 'Cargo.toml', 'crates/oasis7_client_api/src/lib.rs'],
                           cwd=repo, env=git_env, check=True)
            subprocess.run(['git', 'commit', '-qm', 'main advance'], cwd=repo, env=git_env, check=True)
            target_sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=repo, text=True).strip()

            # GitHub auto-merge commit of source_sha onto target_sha
            subprocess.run(['git', 'merge', '--no-ff', '-qm', 'gh merge', source_sha],
                           cwd=repo, env=git_env, check=True)
            merge_sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=repo, text=True).strip()

            def run_artifacts(range_oid, source_oid, tested_oid):
                res_inner = subprocess.run(
                    ['bash', '-euo', 'pipefail', '-c', script],
                    env={**os.environ, 'RUNNER_TEMP': directory, 'GITHUB_RUN_ID': '42',
                         'GITHUB_RUN_ATTEMPT': '2', 'GITHUB_OUTPUT': str(output),
                         'RANGE_BASE': range_oid, 'SOURCE_SHA': source_oid, 'TESTED_SHA': tested_oid},
                    cwd=repo, text=True, capture_output=True,
                )
                self.assertEqual(res_inner.returncode, 0, res_inner.stderr)
                return (root / 'changed-files.txt').read_text()

            # Clean PR merge commit excludes main-only Cargo.toml & oasis7_client_api advances
            self.assertEqual(
                run_artifacts(base_sha, source_sha, merge_sha),
                'crates/oasis7_world_service/src/consensus_action_payload.rs\n',
            )
            # Verify &select-windows-client evaluates selected=false on this isolated changed-files.txt
            client_code = self.code("python3 - <<'PY_WINDOWS_CLIENT_SELECT'\n", '          PY_WINDOWS_CLIENT_SELECT')
            win_plan = dict(
                scope='targeted', execution_profile='pr-fast',
                windows_qualification=dict(version=1, mode='targeted', packages=['oasis7_world_service']),
            )
            (root / 'selection.json').write_text(json.dumps(win_plan))
            win_out = root / 'win_client_out'
            win_out.unlink(missing_ok=True)
            exec(client_code, dict(json=json, os=os, re=re, Path=Path), None) if False else None
            res_win = subprocess.run(
                [sys.executable, '-c', client_code],
                env={**os.environ, 'RUNNER_TEMP': directory, 'GITHUB_OUTPUT': str(win_out)},
                cwd=repo, text=True, capture_output=True,
            )
            self.assertEqual(res_win.returncode, 0, res_win.stderr)
            self.assertEqual(win_out.read_text(), 'selected=false\n')

            # Merge-resolution edit on target_sha..tested_sha IS retained and triggers Windows client selection
            subprocess.run(['git', 'checkout', '-q', target_sha], cwd=repo, env=git_env, check=True)
            subprocess.run(['git', 'merge', '--no-ff', '--no-commit', '-q', source_sha],
                           cwd=repo, env=git_env, check=True)
            (repo / 'crates/oasis7_world_service/src/client_session.rs').write_text('// merge conflict edit\n')
            subprocess.run(['git', 'add', 'crates/oasis7_world_service/src/client_session.rs'],
                           cwd=repo, env=git_env, check=True)
            subprocess.run(['git', 'commit', '-qm', 'merge resolution edit'], cwd=repo, env=git_env, check=True)
            resolution_merge_sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=repo, text=True).strip()
            self.assertEqual(
                run_artifacts(base_sha, source_sha, resolution_merge_sha),
                'crates/oasis7_world_service/src/client_session.rs\n'
                'crates/oasis7_world_service/src/consensus_action_payload.rs\n',
            )
            win_out.unlink(missing_ok=True)
            subprocess.run(
                [sys.executable, '-c', client_code],
                env={**os.environ, 'RUNNER_TEMP': directory, 'GITHUB_OUTPUT': str(win_out)},
                cwd=repo, text=True, capture_output=True, check=True,
            )
            self.assertEqual(win_out.read_text(), 'selected=true\n')

            # Direct single-leg (source_sha == tested_sha) and --no-renames preservation
            subprocess.run(['git', 'checkout', '-qb', 'rename-branch', base_sha], cwd=repo, env=git_env, check=True)
            subprocess.run([
                'git', 'mv',
                'crates/oasis7_world_service/src/client_session.rs',
                'crates/oasis7_world_service/src/server_session.rs',
            ], cwd=repo, env=git_env, check=True)
            subprocess.run(['git', 'commit', '-qm', 'rename client file'], cwd=repo, env=git_env, check=True)
            rename_sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=repo, text=True).strip()
            self.assertEqual(
                run_artifacts(base_sha, rename_sha, rename_sha),
                'crates/oasis7_world_service/src/client_session.rs\n'
                'crates/oasis7_world_service/src/server_session.rs\n',
            )

            # Fail-closed cases: missing SOURCE_SHA, swapped parents, non-ancestor RANGE_BASE, '#' path prefix
            self.assertEqual(run_artifacts(base_sha, '', merge_sha), '# unavailable\n')
            self.assertEqual(run_artifacts(base_sha, target_sha, merge_sha), '# unavailable\n')
            self.assertEqual(run_artifacts(source_sha, source_sha, merge_sha), '# unavailable\n')
            subprocess.run(['git', 'checkout', '-qb', 'hash-branch', base_sha], cwd=repo, env=git_env, check=True)
            (repo / '#sneaky.rs').write_text('// bad\n')
            subprocess.run(['git', 'add', '#sneaky.rs'], cwd=repo, env=git_env, check=True)
            subprocess.run(['git', 'commit', '-qm', 'hash prefix file'], cwd=repo, env=git_env, check=True)
            hash_sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=repo, text=True).strip()
            self.assertEqual(run_artifacts(base_sha, hash_sha, hash_sha), '# unavailable\n')

    def gate(self, needs, selected='true', cas_selected='false', private_fs_selected='false'):
        from types import SimpleNamespace
        code = self.code('          # windows-wal-gate/v1\n', '          # windows-wal-gate-end')
        exec(code, dict(needs=needs, re=re, os=SimpleNamespace(environ={
            'WAL_SELECTED': selected, 'WAL_PACKAGE': self.package,
            'CAS_SELECTED': cas_selected, 'CAS_PACKAGE': self.cas,
            'PRIVATE_FS_SELECTED': private_fs_selected, 'PRIVATE_FS_PACKAGE': self.private_fs,
        })))

    def test_gate_rejects_wrong_result_identity_empty_cases_and_missing_job(self):
        good = {'select': {'outputs': {'run_windows_wal': 'true',
                'windows_wal_package': self.package, 'tested_sha': 'a' * 40,
                'run_windows_cas': 'false', 'windows_cas_package': self.cas, 'run_windows_private_fs': 'false', 'windows_private_fs_package': self.private_fs}},
                'windows-local-wal': {'result': 'success', 'outputs': {
                    'tested-sha': 'a' * 40, 'cases': '4', 'runtime-result': 'success', 'cas-result': 'skipped', 'private-fs-result': 'skipped'}},
                'unrelated-failure': {'result': 'failure'}}
        remaining = json.loads(json.dumps(good))
        self.gate(remaining)
        self.assertEqual(set(remaining), {'select', 'unrelated-failure'})
        for damage in range(8):
            needs = json.loads(json.dumps(good))
            native = needs['windows-local-wal']
            if damage < 3:
                native['result'] = ['skipped', 'cancelled', 'failure'][damage]
            elif damage == 3:
                native['outputs']['tested-sha'] = 'b' * 40
            elif damage == 4:
                native['outputs']['cases'] = '0'
            elif damage == 5:
                needs.pop('windows-local-wal')
            elif damage == 6:
                needs['select']['outputs']['run_windows_wal'] = 'false'
            else:
                needs['select']['outputs']['windows_wal_package'] = 'different'
            with self.subTest(damage=damage), self.assertRaises((ValueError, KeyError)):
                self.gate(needs)
        unselected = json.loads(json.dumps(good))
        unselected['select']['outputs']['run_windows_wal'] = 'false'
        unselected['windows-local-wal'] = {'result': 'skipped'}
        self.gate(unselected, 'false')
        unselected['windows-local-wal'] = {'result': 'success'}
        with self.assertRaises(ValueError):
            self.gate(unselected, 'false')

    def test_native_job_uses_selected_sha_and_real_nonzero_cases(self):
        jobs = workflow_jobs(self.raw)
        native = jobs['windows-local-wal']
        self.assertIn('runs-on: windows-2022', native)
        self.assertIn('needs: [select, fast-preflight]', native)
        self.assertNotRegex(native, r"CARGO_BUILD_JOBS\s*:\s*['\"]?2['\"]?")
        self.assertIn('Swatinem/rust-cache@d1527c8f67ef9af357290475d4af4b0fab8f12e0', native)
        self.assertIn('save-if: false', native)
        self.assertNotIn('GH_TOKEN:', native)
        condition = re.search(r'^    if: (.*)$', native, re.M)[1]
        evaluate = runpy.run_path(str(ROOT / 'scripts/tests/ci-workflow-core-part11.test.py'))['effective_job_condition']
        values = {'needs.select.result': 'success', 'needs.fast-preflight.result': 'success',
                  'needs.select.outputs.run_windows_wal': 'true',
                  'needs.select.outputs.run_windows_cas': 'false', 'needs.select.outputs.run_windows_private_fs': 'false'}
        self.assertTrue(evaluate(condition, values, ['skipped', 'success']))
        self.assertTrue(evaluate(condition, dict(values, **{'needs.fast-preflight.result': 'skipped'}), ['skipped', 'success']))
        for override, cancelled in (({'needs.select.result': 'failure'}, False),
                                    ({'needs.fast-preflight.result': 'failure'}, False),
                                    ({'needs.select.outputs.run_windows_wal': 'false'}, False), ({}, True)):
            self.assertFalse(evaluate(condition, dict(values, **override), ['skipped', 'success'], cancelled=cancelled))
        legacy = condition.removeprefix('always() && !cancelled() && ')
        self.assertFalse(evaluate(legacy, values, ['skipped', 'success']))
        self.assertEqual(native.count('test "$(git rev-parse HEAD)" = "$TESTED_SHA"'), 6)
        self.assertIn("if: needs.select.outputs.run_windows_wal == 'true'", native)
        self.assertIn("if: needs.select.outputs.run_windows_cas == 'true'", native)
        self.assertTrue(evaluate(condition, dict(values, **{'needs.select.outputs.run_windows_wal': 'false',
            'needs.select.outputs.run_windows_cas': 'true'}), ['skipped', 'success']))
        self.assertIn('cargo test "${args[@]}" "$filter" -- --test-threads=1', native)
        self.assertIn('if not cases or any(', native)
        self.assertIn('if len(process_cases) < 3:', native)
        self.assertIn('filter=stage_s1', native)
        self.assertIn('int(results[0]) != len(names)', native)
        self.assertIn('windows-local-wal', jobs['required-gate'].split('    steps:', 1)[0])
        for wf_name, wf_jobs in (('rust.yml', jobs), ('rust-full.yml', workflow_jobs((ROOT / '.github/workflows/rust-full.yml').read_text()))):
            for job_name in ('net', 'distfs', 'workspace-support-other'):
                self.assertIn('OASIS7_CI_PROFILE: ${{ fromJSON(needs.select.outputs.plan).execution_profile }}',
                              wf_jobs[job_name], f'{wf_name}:{job_name} must plumb OASIS7_CI_PROFILE')
            self.assertIn('OASIS7_CI_SCOPE: ${{ fromJSON(needs.select.outputs.plan).scope }}',
                          wf_jobs['workspace-support-other'], f'{wf_name}:workspace-support-other must plumb OASIS7_CI_SCOPE')
        cas_step = native.split('      - name: Execute existing CAS contracts on Windows', 1)[1].split('      - name: Execute complete private namespace', 1)[0]
        self.assertEqual(cas_step.count('test "$(git rev-parse HEAD)" = "$TESTED_SHA"'), 2)
        self.assertIn('args=(-p "$CAS_PACKAGE" --no-default-features --locked)', cas_step)
        for command in ('--lib -- --list', '--lib -- --test-threads=1',
                        '--test bao_stream_tests -- --list',
                        '--test bao_stream_tests -- --test-threads=1',
                        '--test verified_scope_platform_contract -- --list',
                        '--test verified_scope_platform_contract -- --test-threads=1',
                        'cargo clippy "${args[@]}" --lib --tests --no-deps -- -D warnings'):
            self.assertIn(command, cas_step)


    def test_native_case_qualifier_rejects_empty_or_unexecuted_cases(self):
        code = self.code("python3 - <<'PY_WINDOWS_CASES'\n", '          PY_WINDOWS_CASES')
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            names = ['stage_s1::anchored_writer::windows_process_tests::' + name
                     for name in ('parent_a', 'parent_b', 'parent_c', 'writer_child')]
            (root / 'wal-list.txt').write_text(''.join(name + ': test\n' for name in names))
            env = {**os.environ, 'RUNNER_TEMP': directory,
                   'GITHUB_OUTPUT': str(root / 'output'), 'TESTED_SHA': 'a' * 40}
            good = ''.join('test ' + name + ' ... ok\n' for name in names)
            good += 'test result: ok. 4 passed; 0 failed;\n'
            for log, expected in ((good, 0), ('test result: ok. 0 passed; 0 failed;\n', 1),
                                  (good.replace('parent_b ... ok', 'parent_b ... ignored'), 1)):
                (root / 'wal-test.txt').write_text(log)
                result = subprocess.run([sys.executable, '-c', code], env=env,
                                        stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                self.assertEqual(result.returncode == 0, expected == 0)
            # Other Runtime cases cannot substitute for the third process parent.
            replacement = names[2].replace('windows_process_tests', 'codec_tests')
            (root / 'wal-list.txt').write_text(''.join(name + ': test\n' for name in names).replace(names[2], replacement))
            (root / 'wal-test.txt').write_text(good.replace(names[2], replacement))
            result = subprocess.run([sys.executable, '-c', code], env=env,
                                    stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            self.assertNotEqual(result.returncode, 0)


    def test_private_namespace_selection_and_gate_require_its_own_receipt(self):
        plan = dict(scope='targeted', architecture=dict(version=1, mode='targeted', packages=[self.private_fs]))
        self.assertTrue(self.select(plan, private_fs=True))
        self.assertFalse(self.select(plan))
        self.assertFalse(self.select(plan, cas=True))
        for value in ({}, [], dict(scope='full'), dict(scope='explicit-full')):
            self.assertTrue(self.select(value, private_fs=True))
        good = {'select': {'outputs': {'run_windows_wal': 'false', 'windows_wal_package': self.package,
                'run_windows_cas': 'false', 'windows_cas_package': self.cas,
                'run_windows_private_fs': 'true', 'windows_private_fs_package': self.private_fs, 'tested_sha': 'a' * 40}},
                'windows-local-wal': {'result': 'success', 'outputs': {'runtime-result': 'skipped',
                    'cas-result': 'skipped', 'private-fs-result': 'success', 'private-fs-tested-sha': 'a' * 40, 'private-fs-cases': '6'}}}
        self.gate(json.loads(json.dumps(good)), 'false', 'false', 'true')
        for damage in range(12):
            value = json.loads(json.dumps(good)); outputs = value['windows-local-wal']['outputs']
            if damage < 3:
                value['windows-local-wal']['result'] = ('failure', 'skipped', 'cancelled')[damage]
            elif damage == 3:
                outputs['private-fs-tested-sha'] = 'c' * 40
            elif damage in (4, 5, 6):
                outputs['private-fs-cases'] = ('0', '5', '06')[damage - 4]
            elif damage == 7:
                outputs['private-fs-result'] = 'skipped'
            elif damage == 8:
                value['select']['outputs']['windows_private_fs_package'] = self.cas
            elif damage == 9:
                value['select']['outputs'].pop('run_windows_private_fs')
            elif damage == 10:
                outputs['private-fs-tested-sha'] = '0'
            else:
                outputs['cases'] = '100'
            with self.subTest(damage=damage), self.assertRaises((ValueError, KeyError)):
                self.gate(value, 'false', 'false', 'true')

    def test_private_namespace_qualifier_requires_all_three_real_parents(self):
        code = self.code("python3 - <<'PY_WINDOWS_PRIVATE_FS_CASES'\n", '          PY_WINDOWS_PRIVATE_FS_CASES')
        methods = re.findall(r'#\[test\]\s+fn (\w+)', (ROOT / 'crates/oasis7_private_fs/src/namespace_tests.rs').read_text())
        names = ['namespace_tests::' + name for name in methods] + ['tests::legacy_a', 'tests::legacy_b']
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            env = dict(os.environ, RUNNER_TEMP=directory, GITHUB_OUTPUT=str(root / 'output'), TESTED_SHA='a' * 40)
            for damage in range(7):
                inventory = names.copy()
                log = ''.join('test ' + name + ' ... ok\n' for name in names) + 'test result: ok. 6 passed; 0 failed;\n'
                if damage == 1: inventory = []
                elif damage == 2: inventory[0] = 'unrelated'
                elif damage == 3: inventory[-1] = inventory[0]
                elif damage == 4: log = log.replace(' ... ok', ' ... ignored', 1)
                elif damage == 5: log = log.replace('6 passed', '0 passed')
                elif damage == 6: log += 'test result: ok. 6 passed; 0 failed;\n'
                (root / 'private-fs-list.txt').write_text(''.join(name + ': test\n' for name in inventory))
                (root / 'private-fs-test.txt').write_text(log)
                result = subprocess.run([sys.executable, '-c', code], env=env, capture_output=True)
                self.assertEqual(result.returncode == 0, damage == 0, result.stderr)

    def test_cas_selection_and_gate_cannot_be_satisfied_by_runtime(self):
        def plan(packages):
            return dict(scope='targeted', architecture=dict(version=1, mode='targeted', packages=packages))
        for packages, runtime, cas in (([], False, False), ([self.package], True, False),
                                      ([self.cas], False, True), ([self.package, self.cas], True, True)):
            self.assertEqual(self.select(plan(packages)), runtime)
            self.assertEqual(self.select(plan(packages), True), cas)
        for value in ({}, [], dict(scope='full'), plan([self.cas, self.cas]), plan([True])):
            self.assertTrue(self.select(value, True))
        good = {'select': {'outputs': {'run_windows_wal': 'false', 'windows_wal_package': self.package,
                'run_windows_cas': 'true', 'windows_cas_package': self.cas, 'run_windows_private_fs': 'false', 'windows_private_fs_package': self.private_fs, 'tested_sha': 'a' * 40}},
                'windows-local-wal': {'result': 'success', 'outputs': {
                    'cas-tested-sha': 'a' * 40, 'cas-cases': '31', 'runtime-result': 'skipped', 'cas-result': 'success', 'private-fs-result': 'skipped'}}}
        self.gate(json.loads(json.dumps(good)), 'false', 'true')
        for damage in range(14):
            needs = json.loads(json.dumps(good))
            native = needs['windows-local-wal']
            if damage < 3:
                native['result'] = ['skipped', 'failure', 'cancelled'][damage]
            elif damage == 3:
                native['outputs']['cas-tested-sha'] = 'b' * 40
            elif damage in (4, 5):
                native['outputs']['cas-cases'] = ['0', '7'][damage - 4]
            elif damage == 6:
                needs['select']['outputs']['run_windows_cas'] = 'false'
            elif damage == 7:
                needs['select']['outputs']['windows_cas_package'] = self.package
            elif damage == 8:
                native['outputs'] = {'tested-sha': 'a' * 40, 'cases': '100'}
            elif damage == 9:
                needs.pop('windows-local-wal')
            elif damage == 10:
                native['outputs']['cas-result'] = 'skipped'
            elif damage == 11:
                native['outputs']['runtime-result'] = 'success'
            elif damage == 12:
                native['outputs']['cases'] = '100'
            else:
                native['outputs']['cas-cases'] = '08'
            with self.subTest(damage=damage), self.assertRaises((ValueError, KeyError)):
                self.gate(needs, 'false', 'true')
        both = json.loads(json.dumps(good))
        for count in range(20, 31):
            needs = json.loads(json.dumps(good))
            needs['windows-local-wal']['outputs']['cas-cases'] = str(count)
            with self.subTest(stale_inventory=count), self.assertRaises(ValueError):
                self.gate(needs, 'false', 'true')
        both['select']['outputs']['run_windows_wal'] = 'true'
        with self.assertRaises(ValueError):
            self.gate(json.loads(json.dumps(both)), 'true', 'true')
        both['windows-local-wal']['outputs'].update({'tested-sha': 'a' * 40, 'cases': '4', 'runtime-result': 'success'})
        self.gate(both, 'true', 'true')

    def test_cas_qualifier_requires_every_real_codec_and_platform_case(self):
        reader = (ROOT / 'crates/oasis7_cas/src/verified_read.rs').read_text()
        self.assertIn('#[cfg(all(test, any(unix, windows)))]\n#[path = "verified_read_tests.rs"]', reader)
        code = self.code("python3 - <<'PY_WINDOWS_CAS_CASES'\n", '          PY_WINDOWS_CAS_CASES')
        source = (ROOT / 'crates/oasis7_cas/src/local_blob_codec.rs').read_text()
        methods = re.findall(r'#\[test\]\s+fn (\w+)', source)
        self.assertEqual(len(methods), 7)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            env = dict(os.environ, RUNNER_TEMP=directory, GITHUB_OUTPUT=str(root / 'output'), TESTED_SHA='a' * 40)
            names = ['local_blob_codec::' + name for name in methods]
            scope = ['public_scope_platform_contract']
            parents = re.findall(r'#\[test\]\s+fn (windows_cas_\w+)', (ROOT / 'crates/oasis7_cas/src/windows_process_tests.rs').read_text())
            self.assertEqual(len(parents), 3)
            names += ['windows_process_tests::' + name for name in parents]
            readers = re.findall(r'#\[test\]\s+fn (\w+)', (ROOT / 'crates/oasis7_cas/src/verified_read_tests.rs').read_text())
            self.assertEqual(len(readers), 11)
            names += ['verified_retention::read::tests::' + name for name in readers]
            bao = re.findall(r'#\[test\]\s+fn (\w+)', (ROOT / 'crates/oasis7_cas/tests/bao_stream_tests.rs').read_text())
            self.assertEqual(len(bao), 11)
            managed_bao = ('public_string_publish_rejects_managed_scopes_before_finish_or_namespace_changes',
                           'public_string_existing_pin_rejects_managed_scopes_before_decode_or_io')
            self.assertTrue(set(managed_bao) <= set(bao))
            def write(suite, values):
                (root / f'cas-{suite}-list.txt').write_text(''.join(name + ': test\n' for name in values))
                (root / f'cas-{suite}-test.txt').write_text(''.join('test ' + name + ' ... ok\n' for name in values)
                    + f'test result: ok. {len(values)} passed; 0 failed;\n')
            for damage in range(15):
                write('codec', names); write('scope', scope); write('bao', bao)
                if damage == 1:
                    write('codec', [])
                elif damage == 2:
                    write('scope', [])
                elif damage == 3:
                    write('codec', [*names[:-1], names[0]])
                elif damage == 4:
                    write('codec', [*names[:-1], 'different'])
                elif damage == 5:
                    write('scope', ['unrelated'])
                elif damage == 6:
                    file = root / 'cas-codec-test.txt'; file.write_text(file.read_text().replace(' ... ok', ' ... ignored', 1))
                elif damage == 7:
                    file = root / 'cas-scope-test.txt'; file.write_text(file.read_text().replace(' ... ok', ' ... FAILED'))
                elif damage == 8:
                    file = root / 'cas-codec-test.txt'; file.write_text(file.read_text() + file.read_text())
                elif damage == 9:
                    file = root / 'cas-scope-test.txt'; file.write_text(file.read_text().replace('1 passed', '0 passed'))
                elif damage == 10:
                    write('bao', [])
                elif damage == 11:
                    write('codec', [name for name in names if name != 'windows_process_tests::' + parents[-1]] + ['unrelated_parent'])
                elif damage == 12:
                    write('codec', names[:-1] + ['unrelated_reader'])
                elif damage in (13, 14):
                    write('bao', ['unrelated_bao' if name == managed_bao[damage - 13] else name for name in bao])
                result = subprocess.run([sys.executable, '-c', code], env=env, capture_output=True, text=True)
                with self.subTest(damage=damage):
                    self.assertEqual(result.returncode == 0, damage == 0, result.stderr)
                if damage == 0:
                    self.assertEqual((root / 'output').read_text(), 'tested-sha=' + 'a' * 40 + '\ncases=33\n')
                    (root / 'output').unlink()
                else:
                    self.assertFalse((root / 'output').exists())

class WindowsClientQualification(unittest.TestCase):
    packages = ('oasis7_client_storage', 'oasis7_game_client_formal', 'oasis7_game_client', 'oasis7_client_cli')

    def setUp(self):
        self.raw = (ROOT / '.github/workflows/rust.yml').read_text()

    def code(self, marker, end):
        return textwrap.dedent(self.raw.split(marker, 1)[1].split(end, 1)[0])

    def select(self, plan_payload, changed_files=None):
        code = self.code("python3 - <<'PY_WINDOWS_CLIENT_SELECT'\n", '          PY_WINDOWS_CLIENT_SELECT')
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'selection.json').write_text(json.dumps(plan_payload))
            if changed_files is not None:
                (root / 'changed-files.txt').write_text(''.join(line + '\n' for line in changed_files))
            output = root / 'output'
            subprocess.run([sys.executable, '-c', code], check=True, env={
                **os.environ, 'RUNNER_TEMP': directory, 'GITHUB_OUTPUT': str(output)})
            result = dict(line.split('=', 1) for line in output.read_text().splitlines())
            self.assertEqual(set(result), {'selected'})
            self.assertIn(result['selected'], ('true', 'false'))
            return result['selected'] == 'true'

    def test_selection_uses_complete_architecture_packages_and_fails_closed(self):
        def plan(packages, profile='pr-fast', **extra):
            return dict(scope='targeted', execution_profile=profile,
                        architecture=dict(version=1, mode='targeted', packages=packages), **extra)
        for value, expected in (({}, True), (dict(scope='full'), True), (plan(None), True),
                                (plan([]), False), (plan(['other']), False),
                                (plan(['oasis7_viewer']), False),
                                (plan([self.packages[0]]), True), (plan([self.packages[1]]), True),
                                (plan([self.packages[2]]), True), (plan([self.packages[3]]), True),
                                (plan(['oasis7_private_fs']), True),
                                (plan(['oasis7_domain_types']), True),
                                (plan(['oasis7_proto']), True),
                                (plan(['oasis7_client_api']), True),
                                (plan(['oasis7_world_service']), True),
                                (plan(['x', 'x']), True), (plan([{}]), True),
                                (plan([]) | {'architecture': {'version': True}}, True)):
            with self.subTest(value=value):
                self.assertEqual(self.select(value), expected)
        # Direct Windows client dependency closure always selects regardless of changed-files.txt
        for direct_pkg, direct_path in (
            ('oasis7_client_storage', 'crates/oasis7_client_storage/src/lib.rs'),
            ('oasis7_game_client_formal', 'crates/oasis7_game_client_formal/src/lib.rs'),
            ('oasis7_game_client', 'crates/oasis7_game_client/src/lib.rs'),
            ('oasis7_client_cli', 'crates/oasis7_client_cli/tests/orthogonal_native_sender.rs'),
            ('oasis7_private_fs', 'crates/oasis7_private_fs/src/lib.rs'),
            ('oasis7_domain_types', 'crates/oasis7_domain_types/src/lib.rs'),
            ('oasis7_proto', 'crates/oasis7_proto/src/lib.rs'),
            ('oasis7_client_api', 'crates/oasis7_client_api/src/lib.rs'),
            ('oasis7_formal_bft', 'crates/oasis7_formal_bft/src/lib.rs'),
            ('oasis7_formal_execution', 'crates/oasis7_formal_execution/src/lib.rs'),
            ('oasis7_formal_incremental', 'crates/oasis7_formal_incremental/src/lib.rs'),
            ('oasis7_formal_protocol', 'crates/oasis7_formal_protocol/src/lib.rs'),
        ):
            with self.subTest(direct_pkg=direct_pkg):
                self.assertTrue(self.select(plan([direct_pkg]), changed_files=[direct_path]))
        # Narrowed pr-fast selection on closure extras: server-only edits skip; client/private_goal_store/cfg/Cargo.toml edits trigger
        for owner, unrelated in (
            ('oasis7_world_service', 'crates/oasis7_world_service/src/formal_bft_read_service.rs'),
            ('oasis7_world_service', 'crates/oasis7_world_service/src/membership.rs'),
            ('oasis7_world_service', 'crates/oasis7_world_service/src/task_factory_quote.rs'),
            ('oasis7_runtime', 'crates/oasis7_runtime/src/domains/monetary/settlement.rs'),
            ('oasis7_world_state', 'crates/oasis7_world_state/src/domains/supply.rs'),
            ('oasis7_simulator', 'crates/oasis7_simulator/src/lib.rs'),
        ):
            with self.subTest(owner=owner, unrelated=unrelated):
                self.assertFalse(self.select(plan([owner]), changed_files=[unrelated]))
        for owner, relevant in (
            ('oasis7_world_service', 'crates/oasis7_world_service/src/lib.rs'),
            ('oasis7_world_service', 'crates/oasis7_world_service/src/private_goal_store.rs'),
            ('oasis7_world_service', 'crates/oasis7_world_service/src/private_goal_store/client_state.rs'),
            ('oasis7_world_service', 'crates/oasis7_world_service/src/private_task_context.rs'),
            ('oasis7_world_service', 'crates/oasis7_world_service/src/client.rs'),
            ('oasis7_world_service', 'crates/oasis7_world_service/src/game_client_conformance.rs'),
            ('oasis7_world_service_orthogonal_blob', 'crates/oasis7_world_service_orthogonal_blob/src/orthogonal_blob.rs'),
            ('oasis7_world_service', 'crates/oasis7_world_service/Cargo.toml'),
            ('oasis7_runtime', 'crates/oasis7_runtime/src/windows_client_lock.rs'),
            ('oasis7_runtime', 'crates/oasis7_runtime/Cargo.toml'),
        ):
            with self.subTest(owner=owner, relevant=relevant):
                self.assertTrue(self.select(plan([owner]), changed_files=[relevant]))
        # Production cfg changes in closure extras fail closed even on server-only filenames
        self.assertTrue(self.select(
            plan(['oasis7_runtime'], fast_plan_exceptions=[
                'production cfg changed; full package, architecture profile, and affected platform coverage retained']),
            changed_files=['crates/oasis7_runtime/src/domains/monetary/settlement.rs'],
        ))
        self.assertTrue(self.select(
            plan(['oasis7_world_service'], reasons=[
                'production cfg changed; scoped package and platform coverage: crates/oasis7_world_service/src/membership.rs']),
            changed_files=['crates/oasis7_world_service/src/membership.rs'],
        ))
        self.assertFalse(self.select(plan(['oasis7_chain_runtime']),
                                     changed_files=['crates/oasis7_chain_runtime/Cargo.toml']))
        self.assertFalse(self.select(plan(['oasis7_executable_image']),
                                     changed_files=['crates/oasis7_executable_image/Cargo.toml']))
        # Fail closed on non-pr-fast, unavailable marker, or empty changed-files.txt
        self.assertTrue(self.select(plan(['oasis7_world_service'], profile='main-fast'),
                                    changed_files=['crates/oasis7_world_service/src/membership.rs']))
        self.assertTrue(self.select(plan(['oasis7_runtime'], profile='main-fast'),
                                    changed_files=['crates/oasis7_runtime/src/domains/monetary/settlement.rs']))
        self.assertTrue(self.select(plan(['oasis7_world_service']), changed_files=['# unavailable']))
        self.assertTrue(self.select(plan(['oasis7_world_service']), changed_files=[]))
        # Reverse dev-dep client crates (oasis7_client_cli, oasis7_formal_bft, oasis7_formal_protocol)
        # pulled into packages alongside closure_extra_packages must not short-circuit pr-fast path filtering.
        for pkgs, unrelated in (
            (['oasis7_legacy_viewer_host', 'oasis7_client_cli'],
             'crates/oasis7_legacy_viewer_host/src/viewer/runtime_live/chain_link.rs'),
            (['oasis7_runtime', 'oasis7_world_service', 'oasis7_client_cli'],
             'crates/oasis7_runtime/src/world/economy.rs'),
            (['oasis7_cas', 'oasis7_formal_bft', 'oasis7_formal_protocol', 'oasis7_client_cli'],
             'crates/oasis7_cas/src/store.rs'),
        ):
            with self.subTest(reverse_dev_dep_skip=pkgs, unrelated=unrelated):
                self.assertFalse(self.select(plan(pkgs), changed_files=[unrelated]))
                self.assertTrue(self.select(plan(pkgs, profile='main-fast'), changed_files=[unrelated]))
                self.assertTrue(self.select(plan(pkgs), changed_files=[]))
                self.assertTrue(self.select(plan(pkgs), changed_files=['# unavailable']))
                self.assertTrue(self.select(
                    plan(pkgs, fast_plan_exceptions=[
                        'production cfg changed; full package, architecture profile, and affected platform coverage retained']),
                    changed_files=[unrelated],
                ))
        # Mixed edits touching both a closure extra crate and a reverse dev-dep client crate must still trigger.
        for pkgs, relevant in (
            (['oasis7_runtime', 'oasis7_client_cli'],
             ['crates/oasis7_runtime/src/world/economy.rs', 'crates/oasis7_client_cli/src/bin/oasis7_pure_api_client/cli.rs']),
            (['oasis7_cas', 'oasis7_formal_bft'],
             ['crates/oasis7_cas/src/store.rs', 'crates/oasis7_formal_bft/src/lib.rs']),
            (['oasis7_cas', 'oasis7_formal_protocol'],
             ['crates/oasis7_cas/src/store.rs', 'crates/oasis7_formal_protocol/src/lib.rs']),
            (['oasis7_runtime', 'oasis7_game_client', 'oasis7_client_cli'],
             ['crates/oasis7_runtime/src/world/economy.rs']),
        ):
            with self.subTest(reverse_dev_dep_trigger=pkgs, relevant=relevant):
                self.assertTrue(self.select(plan(pkgs), changed_files=relevant))

    def test_windows_client_package_inventory_covers_actual_workspace_cargo_closure(self):
        code = self.code("python3 - <<'PY_WINDOWS_CLIENT_SELECT'\n", '          PY_WINDOWS_CLIENT_SELECT')
        tree = ast.parse(code)
        sets = {
            node.targets[0].id: set(ast.literal_eval(node.value))
            for node in tree.body
            if isinstance(node, ast.Assign)
            and len(node.targets) == 1
            and isinstance(node.targets[0], ast.Name)
            and node.targets[0].id in ('direct_client_packages', 'closure_extra_packages')
        }
        registered = sets['direct_client_packages'] | sets['closure_extra_packages']
        self.assertTrue(sets['direct_client_packages'].isdisjoint(sets['closure_extra_packages']))
        self.assertNotIn('oasis7_chain_runtime', registered)
        self.assertNotIn('oasis7_executable_image', registered)

        metadata = json.loads(subprocess.check_output(
            ['cargo', 'metadata', '--offline', '--locked', '--no-deps', '--format-version', '1'],
            cwd=ROOT, text=True,
        ))
        ws_ids = set(metadata['workspace_members'])
        members = {pkg['name']: pkg for pkg in metadata['packages'] if pkg['id'] in ws_ids}
        by_dir = {Path(pkg['manifest_path']).resolve().parent: pkg['name'] for pkg in members.values()}

        win_kv = {
            'target_os': {'windows'},
            'target_family': {'windows'},
            'target_arch': {'x86_64'},
            'target_env': {'msvc'},
            'target_vendor': {'pc'},
            'target_endian': {'little'},
            'target_pointer_width': {'64'},
        }
        win_flags = {'windows': True, 'unix': False}

        def split_cfg_args(body):
            parts, depth, in_str, esc, start = [], 0, False, False, 0
            for idx, ch in enumerate(body):
                if in_str:
                    if esc:
                        esc = False
                    elif ch == '\\':
                        esc = True
                    elif ch == '"':
                        in_str = False
                    continue
                if ch == '"':
                    in_str = True
                elif ch == '(':
                    depth += 1
                elif ch == ')':
                    depth -= 1
                    self.assertGreaterEqual(depth, 0, body)
                elif ch == ',' and depth == 0:
                    parts.append(body[start:idx].strip())
                    start = idx + 1
            self.assertEqual(depth, 0, body)
            self.assertFalse(in_str, body)
            tail = body[start:].strip()
            if tail:
                parts.append(tail)
            return parts

        def eval_cfg_inner(expr):
            expr = expr.strip()
            for op in ('all', 'any', 'not'):
                if expr.startswith(op + '(') and expr.endswith(')'):
                    inner = expr[len(op) + 1:-1]
                    args = split_cfg_args(inner)
                    if op == 'not':
                        self.assertEqual(len(args), 1, expr)
                        return not eval_cfg_inner(args[0])
                    if op == 'all':
                        return all(eval_cfg_inner(a) for a in args)
                    return any(eval_cfg_inner(a) for a in args)
            if '=' in expr:
                key, raw_val = (part.strip() for part in expr.split('=', 1))
                self.assertIn(key, win_kv, f'unrecognized cfg key in {expr!r}')
                val = ast.literal_eval(raw_val)
                self.assertIsInstance(val, str, expr)
                return val in win_kv[key]
            self.assertIn(expr, win_flags, f'unrecognized cfg predicate in {expr!r}')
            return win_flags[expr]

        def matches_windows_target(target_expr):
            if target_expr is None or target_expr == 'x86_64-pc-windows-msvc':
                return True
            if target_expr.startswith('cfg(') and target_expr.endswith(')'):
                return eval_cfg_inner(target_expr[4:-1])
            self.assertRegex(target_expr, r'^[a-z0-9_]+-[a-z0-9_-]+$', target_expr)
            return False

        # Sanity-check cfg evaluator on negated predicates before evaluating workspace metadata.
        self.assertTrue(matches_windows_target('cfg(not(unix))'))
        self.assertFalse(matches_windows_target('cfg(unix)'))
        self.assertTrue(matches_windows_target('cfg(any(unix, windows))'))
        self.assertTrue(matches_windows_target('cfg(not(target_arch = "wasm32"))'))
        self.assertFalse(matches_windows_target('cfg(target_arch = "wasm32")'))

        def resolve_windows_closure(seed_specs):
            reqs = {pkg: [use_def, set()] for pkg, use_def, _ in seed_specs}
            dev_roots = {pkg for pkg, _, inc_dev in seed_specs if inc_dev}
            while True:
                prev = {p: (d, frozenset(f)) for p, (d, f) in reqs.items()}
                for pkg in list(reqs):
                    use_def, feats = reqs[pkg]
                    meta_pkg = members[pkg]
                    fmap = meta_pkg['features']
                    rf = set(feats) | ({'default'} if use_def and 'default' in fmap else set())
                    fq, dep_act, sub_f = list(rf), set(), {}
                    while fq:
                        f = fq.pop()
                        for token in fmap.get(f, ()):
                            if token.startswith('dep:'):
                                dep_act.add(token[4:])
                            elif '/' in token:
                                alias, sub = token.split('/', 1)
                                weak = alias.endswith('?')
                                alias = alias.rstrip('?')
                                if not weak:
                                    dep_act.add(alias)
                                sub_f.setdefault(alias, []).append((weak, sub))
                            else:
                                if token not in rf:
                                    rf.add(token)
                                    fq.append(token)
                                dep_act.add(token)
                        dep_act.add(f)
                    for dep in meta_pkg['dependencies']:
                        dep_path = dep.get('path')
                        if dep_path is None:
                            continue
                        tpkg = by_dir.get(Path(dep_path).resolve())
                        if tpkg is None:
                            continue
                        if dep.get('kind') == 'dev' and pkg not in dev_roots:
                            continue
                        if not matches_windows_target(dep.get('target')):
                            continue
                        alias = dep.get('rename') or dep['name']
                        opt = dep['optional'] is True
                        if opt and alias not in dep_act:
                            continue
                        d_def = dep['uses_default_features'] is True
                        d_feats = set(dep['features'])
                        for weak, sf in sub_f.get(alias, ()):
                            if not weak or (not opt or alias in dep_act):
                                d_feats.add(sf)
                        entry = reqs.setdefault(tpkg, [False, set()])
                        entry[0] = entry[0] or d_def
                        entry[1] |= d_feats
                if {p: (d, frozenset(f)) for p, (d, f) in reqs.items()} == prev:
                    break
            return set(reqs)

        direct_closure = resolve_windows_closure([
            (pkg, True, False) for pkg in self.packages
        ])
        full_closure = resolve_windows_closure([
            ('oasis7_world_service', False, False),
            *((pkg, True, True) for pkg in self.packages),
        ])
        self.assertTrue(direct_closure.issubset(sets['direct_client_packages']),
                        sorted(direct_closure - sets['direct_client_packages']))
        self.assertTrue(full_closure.issubset(registered), sorted(full_closure - registered))
        self.assertNotIn('oasis7_chain_runtime', full_closure)
        self.assertNotIn('oasis7_executable_image', full_closure)

    def test_independent_windows_contract_preserves_client_route(self):
        for packages in ([], ['other'], list(self.packages), ['oasis7_world_service']):
            legacy = dict(scope='targeted', execution_profile='pr-fast',
                          architecture=dict(version=1, mode='targeted', packages=packages))
            explicit = dict(legacy, windows_qualification=dict(version=1, mode='targeted', packages=packages))
            self.assertEqual(self.select(legacy), self.select(explicit))
        legacy = dict(scope='targeted', execution_profile='pr-fast',
                      architecture=dict(version=1, mode='targeted', packages=[]))
        full_arch = dict(legacy, architecture=dict(version=1, mode='full', packages=[]))
        targeted = dict(version=1, mode='targeted', packages=[])
        self.assertFalse(self.select(dict(full_arch, windows_qualification=targeted)))
        scoped_chain = dict(
            legacy,
            architecture=dict(version=1, mode='targeted', packages=['oasis7_chain_runtime'],
                              feature_policy_scope_version=1),
            windows_qualification=dict(version=1, mode='targeted', packages=['oasis7_chain_runtime']),
        )
        self.assertFalse(self.select(scoped_chain, changed_files=['crates/oasis7_chain_runtime/Cargo.toml']))
        for invalid in (None, {}, dict(targeted, version=2), dict(targeted, version=True),
                        dict(targeted, packages=[{}]), dict(targeted, extra=True),
                        dict(targeted, mode='full')):
            self.assertTrue(self.select(dict(legacy, windows_qualification=invalid)))
        self.assertTrue(self.select(dict(legacy, scope='full', windows_qualification=targeted)))
        for version in (1, 2, True, None):
            retirement = dict(legacy, architecture=dict(legacy['architecture'],
                                                        registry_retirement_version=version))
            for qualification in (retirement, dict(retirement, windows_qualification=None),
                                  dict(retirement, windows_qualification=targeted),
                                  dict(retirement, windows_qualification=dict(targeted, mode='full'))):
                with self.subTest(retirement=version, qualification=qualification):
                    self.assertTrue(self.select(qualification))


    def test_gate_checks_both_real_libraries_before_removing_only_its_job(self):
        from types import SimpleNamespace
        code = self.code('          # windows-client-gate/v1\n', '          # windows-client-gate-end')
        cases = {package: {'count': 200, 'sha256': 'c' * 64} for package in self.packages}
        good = {'select': {'outputs': {'run_windows_client': 'true', 'tested_sha': 'a' * 40}},
                'windows-client-libraries': {'result': 'success', 'outputs': {
                    'tested-sha': 'a' * 40, 'cases': json.dumps(cases)}},
                'unrelated-failure': {'result': 'failure'}}
        for damage in (None, 'route', 'missing', 'sha', 'missing-package', 'extra-package',
                       'zero', 'short-cli', 'short-formal', 'short-game', 'bool', 'digest', 'failure', 'skip', 'cancel'):
            needs = json.loads(json.dumps(good))
            report = json.loads(needs['windows-client-libraries']['outputs']['cases'])
            if damage == 'route':
                needs['select']['outputs']['run_windows_client'] = 'false'
            elif damage == 'missing':
                del needs['windows-client-libraries']
            elif damage == 'sha':
                needs['windows-client-libraries']['outputs']['tested-sha'] = 'b' * 40
            elif damage in ('missing-package', 'extra-package'):
                if damage == 'missing-package':
                    del report[self.packages[1]]
                else:
                    report['other'] = {'count': 1, 'sha256': 'c' * 64}
            elif damage in ('zero', 'bool', 'digest'):
                report[self.packages[0]]['sha256' if damage == 'digest' else 'count'] = {
                    'zero': 0, 'bool': True, 'digest': 'unknown'}[damage]
            elif damage == 'short-cli':
                report['oasis7_client_cli']['count'] = 3
            elif damage == 'short-formal':
                report['oasis7_game_client_formal']['count'] = 58
            elif damage == 'short-game':
                report['oasis7_game_client']['count'] = 119
            elif damage in ('failure', 'skip', 'cancel'):
                needs['windows-client-libraries']['result'] = {
                    'failure': 'failure', 'skip': 'skipped', 'cancel': 'cancelled'}[damage]
            if 'windows-client-libraries' in needs:
                needs['windows-client-libraries']['outputs']['cases'] = json.dumps(report)
            namespace = dict(needs=needs, re=re, json=json,
                             os=SimpleNamespace(environ={'CLIENT_SELECTED': 'true'}))
            with self.subTest(damage=damage):
                if damage is None:
                    exec(code, namespace)
                    self.assertEqual(set(needs), {'select', 'unrelated-failure'})
                else:
                    with self.assertRaises((ValueError, KeyError)):
                        exec(code, namespace)
        for status in ('skipped', 'success'):
            needs = {'select': {'outputs': {'run_windows_client': 'false'}},
                     'windows-client-libraries': {'result': status}}
            namespace = dict(needs=needs, re=re, json=json,
                             os=SimpleNamespace(environ={'CLIENT_SELECTED': 'false'}))
            if status == 'skipped':
                exec(code, namespace)
                self.assertEqual(set(needs), {'select'})
            else:
                with self.assertRaises(ValueError):
                    exec(code, namespace)

    def test_exact_discovery_and_output_must_include_existing_core_and_deadline_cases(self):
        code = self.code("python3 - <<'PY_WINDOWS_CLIENT_CASES'\n", '          PY_WINDOWS_CLIENT_CASES')
        source = (ROOT / 'crates/oasis7_client_storage/src/orthogonal_outbox_tests.rs').read_text()
        core_prefix = 'operation_store::orthogonal_outbox::tests::'
        core = [core_prefix + name for name in re.findall(r'#\[test\]\s+fn (\w+)\(', source)]
        required_core = core_prefix + 'new_epoch_enqueue_waits_for_exact_older_original_proof'
        # A discovered case outside the named minimum must still run.
        additional_core = core_prefix + 'additional_discovered_case'
        core.append(additional_core)
        deadline_prefix = 'request_deadline::tests::'
        deadline = [deadline_prefix + name for name in (
            'nested_scopes_take_minimum_restore_and_unwind', 'new_thread_requires_explicit_scope',
            'manual_clock_is_scoped_restored_and_only_shared_explicitly')]
        required_deadline = deadline_prefix + 'nested_scopes_take_minimum_restore_and_unwind'
        native_source = (ROOT / 'crates/oasis7_client_storage/src/orthogonal_outbox_native_tests.rs').read_text()
        native = ['operation_store::orthogonal_outbox::tests::native::' + name
                  for name in re.findall(r'#\[test\]\s+fn (\w+)\(', native_source)]
        core += native + ['operation_store::tests::client_original_operation_survives_restart_conflict_and_corruption']
        core += ['private_storage::platform_contract_tests::' + name for name in (
            'real_secret_acl_rejects_foreign_read_and_missing_owner_rights_without_healing',
            'real_marker_links_aliases_and_missing_state_never_create_a_new_namespace')]
        core += ['private_storage::name_tests::records_are_single_relative_names',
                 'private_storage::record_tests::encrypted_records_preserve_namespace_key_and_authenticated_context']
        core += [
            'private_key_file::tests::exact_private_key_read_rejects_missing_lengths_and_links_without_creating_paths',
            'private_storage::platform::tests::windows_operator_key_uses_existing_secret_namespace_and_rejects_acl_or_aliases',
        ]
        sdk_source = (ROOT / 'crates/oasis7_game_client/src/orthogonal_native_client_tests.rs').read_text()
        sdk = ['orthogonal_native_client::tests::' + name
               for name in re.findall(r'#\[test\]\s+fn (\w+)\(', sdk_source)]
        deadline += sdk + ['device_client::outcomes::tests::' + name for name in (
            'unresolved_or_rejected_original_prefix_cannot_create_retirement_outcome',
            'competing_original_action_blocks_retirement_without_network_or_new_outcome',
            'existing_outcome_cannot_be_replaced_with_a_different_reason',
            'lifecycle_termination_rechecks_the_immutable_initial_run_fence_before_creating_an_outcome',
            'operation_storage_obeys_the_existing_platform_contract')]
        deadline += ['feedback::tests::persisted_acceptance_retains_original_ack_across_restart_and_identity_conflicts']
        poll = []
        for filename, prefix, count in (
            ('device_client_poll_tests.rs', 'device_client::polling::tests::', 13),
            ('device_client_lifecycle_tests.rs', 'device_client::polling::tests::lifecycle::', 5),
            ('device_client_stale_rejection_tests.rs', 'device_client::stale_rejection::tests::', 5),
        ):
            body = (ROOT / 'crates/oasis7_game_client/src' / filename).read_text()
            body = re.sub(r'#\[cfg\(unix\)\]\s*#\[test\]\s*fn \w+\(', 'fn excluded(', body)
            names = [prefix + name for name in re.findall(r'#\[test\]\s+fn (\w+)\(', body)]
            self.assertEqual(len(names), count)
            poll += names
        deadline += poll
        build = 'device_client::client_build::tests::corrupt_original_cache_blocks_build_and_quote_before_any_network_read'
        deadline.append(build)
        formal = [
            'transport_error_tests::private_send_errors_preserve_timeout_classification_and_keep_peer_close_non_timeout',
            'verified_world_view::tests::absent_scope_preserves_original_view_cbor_signing_bytes',
        ]
        cli_source = (ROOT / 'crates/oasis7_client_cli/tests/orthogonal_native_sender.rs').read_text()
        cli = re.findall(r'#\[test\]\s+fn (\w+)\(', cli_source)
        self.assertEqual(len(cli), 4)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            output = root / 'output'
            for damage in (None, 'empty', 'missing-core', 'missing-formal', 'missing-deadline', 'missing-native', 'missing-sdk',
                           'missing-poll', 'missing-build', 'missing-cli', 'duplicate', 'unexecuted',
                           'unexecuted-extra', 'no-result', 'ignored', 'filtered', 'wrong-count'):
                for package, original in zip(self.packages, (core, formal, deadline, cli)):
                    names = list(original)
                    if damage == 'missing-native' and package == 'oasis7_client_storage':
                        names.remove(native[0])
                    if damage == 'missing-formal' and package == 'oasis7_game_client_formal':
                        names.remove(formal[0])
                    if damage == 'missing-sdk' and package == 'oasis7_game_client':
                        names.remove(sdk[0])
                    if damage == 'missing-poll' and package == 'oasis7_game_client':
                        names.remove(poll[0])
                    if damage == 'missing-cli' and package == 'oasis7_client_cli':
                        names.remove(cli[0])
                    if damage == 'missing-build' and package == 'oasis7_game_client':
                        names.remove(build)
                    if damage == 'missing-core' and package == 'oasis7_client_storage':
                        names.remove(required_core)
                    if damage == 'missing-deadline' and package == 'oasis7_game_client':
                        names.remove(required_deadline)
                    if damage == 'empty':
                        names = []
                    listed = names + names[:1] if damage == 'duplicate' else names
                    (root / f'{package}-list.txt').write_text(''.join(n + ': test\n' for n in listed))
                    log = ''.join('test ' + name + ' ... ok\n' for name in names
                                  if damage != 'unexecuted-extra' or name != additional_core)
                    if damage == 'unexecuted' and names:
                        log = log.replace(names[0] + ' ... ok', names[0] + ' ... FAILED')
                    if damage != 'no-result':
                        log += (f'test result: ok. {len(names) + (damage == "wrong-count")} passed; 0 failed; '
                                f'{int(damage == "ignored")} ignored; 0 measured; {int(damage == "filtered")} filtered out;\n')
                    (root / f'{package}-test.txt').write_text(log)
                result = subprocess.run([sys.executable, '-c', code], env={
                    **os.environ, 'RUNNER_TEMP': directory, 'GITHUB_OUTPUT': str(output),
                    'TESTED_SHA': 'a' * 40}, text=True, capture_output=True)
                with self.subTest(damage=damage):
                    self.assertEqual(result.returncode == 0, damage is None, result.stderr)
                    if damage is None:
                        outputs = dict(line.split('=', 1) for line in output.read_text().splitlines())
                        self.assertEqual(outputs['tested-sha'], 'a' * 40)
                        report = json.loads(outputs['cases'])
                        self.assertEqual(report, {package: {
                            'count': len(names),
                            'sha256': hashlib.sha256('\n'.join(sorted(names)).encode()).hexdigest(),
                        } for package, names in zip(self.packages, (core, formal, deadline, cli))})
                        output.unlink()
                    else:
                        self.assertFalse(output.exists())

    def test_job_uses_its_own_windows_route_and_complete_library_commands(self):
        jobs = workflow_jobs(self.raw)
        native = jobs['windows-client-libraries']
        self.assertIn('runs-on: windows-2022', native)
        self.assertIn('needs: [select, fast-preflight]', native)
        self.assertNotRegex(native, r"CARGO_BUILD_JOBS\s*:\s*['\"]?2['\"]?")
        self.assertIn('Swatinem/rust-cache@d1527c8f67ef9af357290475d4af4b0fab8f12e0', native)
        self.assertIn('save-if: false', native)
        self.assertIn('shared-key: ci-rust-windows-qualification-v1', native)
        self.assertNotIn('GH_TOKEN:', native)
        condition = re.search(r'^    if: (.*)$', native, re.M)[1]
        evaluate = runpy.run_path(str(ROOT / 'scripts/tests/ci-workflow-core-part11.test.py'))['effective_job_condition']
        values = {'needs.select.result': 'success', 'needs.fast-preflight.result': 'success',
                  'needs.select.outputs.run_windows_client': 'true'}
        self.assertTrue(evaluate(condition, values, ['skipped', 'success']))
        self.assertTrue(evaluate(condition, dict(values, **{'needs.fast-preflight.result': 'skipped'}), ['skipped', 'success']))
        for override, cancelled in (({'needs.select.result': 'failure'}, False),
                                    ({'needs.fast-preflight.result': 'failure'}, False),
                                    ({'needs.select.outputs.run_windows_client': 'false'}, False), ({}, True)):
            self.assertFalse(evaluate(condition, dict(values, **override), ['skipped', 'success'], cancelled=cancelled))
        self.assertEqual(native.count('test "$(git rev-parse HEAD)" = "$TESTED_SHA"'), 2)
        self.assertIn('cargo test "${args[@]}" -- --list', native)
        self.assertIn('cargo test "${args[@]}" -- --test-threads=1', native)
        self.assertIn(
            'cargo clippy -p oasis7_client_storage -p oasis7_game_client_formal -p oasis7_game_client --lib --tests --locked --no-deps -- -D warnings',
            native,
        )
        self.assertIn(
            'cargo clippy -p oasis7_client_cli --test orthogonal_native_sender --bin oasis7_pure_api_client --locked --no-deps -- -D warnings',
            native,
        )
        self.assertIn('args=(-p "$package" --lib --locked)', native)
        self.assertIn('args=(-p "$package" --test orthogonal_native_sender --locked)', native)
        self.assertIn('cargo check -p oasis7_world_service --no-default-features --lib --locked', native)
        self.assertNotIn('stage_s1', native)
        self.assertIn('windows-client-libraries', jobs['required-gate'].split('    steps:', 1)[0])

    def test_real_test_command_preserves_stdout_cases_and_retains_stderr(self):
        native = workflow_jobs(self.raw)['windows-client-libraries']
        command = textwrap.dedent(native.split('# windows-client-capture/v1\n', 1)[1]
                                  .split('# windows-client-capture-end', 1)[0])
        for status in (0, 7):
            with self.subTest(status=status), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                executable = root / 'cargo'
                executable.write_text('#!/usr/bin/env bash\nprintf "test observed ... "\n'
                                      'printf "timing-diagnostic\\n" >&2\nprintf "ok\\n"\n'
                                      'exit "$TEST_STATUS"\n')
                executable.chmod(0o700)
                result = subprocess.run(['bash', '-euo', 'pipefail', '-c', 'args=(); ' + command],
                    env={**os.environ, 'PATH': directory + os.pathsep + os.environ['PATH'],
                         'RUNNER_TEMP': directory, 'package': 'oasis7_game_client',
                         'TEST_STATUS': str(status)}, text=True, capture_output=True)
                self.assertEqual(result.returncode, status, result.stderr)
                self.assertEqual((root / 'oasis7_game_client-test.txt').read_text(),
                                 'test observed ... ok\n')
                self.assertIn('timing-diagnostic',
                              (root / 'oasis7_game_client-stderr.txt').read_text())

    def test_real_workspace_reverse_closure_server_edits_do_not_short_circuit_windows_pr_fast(self):
        """Guard against future dev-dependency edges silently re-enabling false Windows wakeups on server PRs."""
        code = self.code("python3 - <<'PY_WINDOWS_CLIENT_SELECT'\n", '          PY_WINDOWS_CLIENT_SELECT')
        tree = ast.parse(code)
        sets = {
            node.targets[0].id: set(ast.literal_eval(node.value))
            for node in tree.body
            if isinstance(node, ast.Assign)
            and len(node.targets) == 1
            and isinstance(node.targets[0], ast.Name)
            and node.targets[0].id in ('direct_client_packages', 'closure_extra_packages', 'reverse_dev_dep_client_packages')
        }
        self.assertTrue(sets['reverse_dev_dep_client_packages'].issubset(sets['direct_client_packages']))

        metadata = json.loads(subprocess.check_output(
            ['cargo', 'metadata', '--offline', '--locked', '--no-deps', '--format-version', '1'],
            cwd=ROOT, text=True,
        ))
        ws_ids = set(metadata['workspace_members'])
        members = {pkg['name']: pkg for pkg in metadata['packages'] if pkg['id'] in ws_ids}
        by_dir = {Path(pkg['manifest_path']).resolve().parent: pkg['name'] for pkg in members.values()}

        normal_rev = {name: set() for name in members}
        dev_rev = {name: set() for name in members}
        for pkg_name, pkg in members.items():
            for dep in pkg['dependencies']:
                dep_path = dep.get('path')
                if dep_path is None:
                    continue
                target_pkg = by_dir.get(Path(dep_path).resolve())
                if target_pkg is None:
                    continue
                if dep.get('kind') == 'dev':
                    dev_rev[target_pkg].add(pkg_name)
                else:
                    normal_rev[target_pkg].add(pkg_name)

        def real_reverse_closure(seed):
            normal_closure = {seed}
            queue = [seed]
            while queue:
                cur = queue.pop()
                for parent in normal_rev[cur]:
                    if parent not in normal_closure:
                        normal_closure.add(parent)
                        queue.append(parent)
            total = set(normal_closure)
            for node in list(normal_closure):
                total |= dev_rev[node]
            return sorted(total)

        for server_crate, server_file in (
            ('oasis7_runtime', 'crates/oasis7_runtime/src/world/economy.rs'),
            ('oasis7_legacy_viewer_host', 'crates/oasis7_legacy_viewer_host/src/viewer/runtime_live/chain_link.rs'),
            ('oasis7_world_service', 'crates/oasis7_world_service/src/membership.rs'),
            ('oasis7_cas', 'crates/oasis7_cas/src/store.rs'),
        ):
            rev_pkgs = real_reverse_closure(server_crate)
            plan_payload = dict(
                scope='targeted',
                execution_profile='pr-fast',
                architecture=dict(version=1, mode='targeted', packages=rev_pkgs),
                windows_qualification=dict(version=1, mode='targeted', packages=rev_pkgs),
            )
            with self.subTest(server_crate=server_crate, rev_count=len(rev_pkgs)):
                self.assertFalse(
                    self.select(plan_payload, changed_files=[server_file]),
                    f'Pure server edit in {server_crate} falsely triggered Windows client qualification via reverse closure: {rev_pkgs}',
                )
                # Direct edit to any reverse_dev_dep_client_packages crate must still trigger.
                for client_pkg in sorted(sets['reverse_dev_dep_client_packages']):
                    self.assertTrue(
                        self.select(plan_payload, changed_files=[server_file, f'crates/{client_pkg}/src/lib.rs']),
                        f'Direct edit to {client_pkg} alongside {server_crate} must still trigger Windows client qualification',
                    )


class RustLabelNoopCleanupWorkflowContractTests(unittest.TestCase):
    def test_cleanup_workflow_stays_default_branch_zero_checkout_and_least_privilege(self):
        wf = (ROOT / '.github/workflows/rust-label-noop-cleanup.yml').read_text(encoding='utf-8')
        self.assertIn('workflows: ["Rust"]', wf)
        self.assertIn('types: [completed]', wf)
        self.assertIn('cache-mode: none', wf)
        self.assertNotIn('pull_request_target', wf)
        self.assertNotIn('actions/checkout', wf)
        self.assertNotIn('actions/download-artifact', wf)
        job = workflow_jobs(wf)['delete-skipped-label-noop']
        self.assertIn("github.event.workflow_run.event == 'pull_request'", job)
        self.assertIn("github.event.workflow_run.conclusion == 'skipped'", job)
        self.assertIn('runs-on: ubuntu-24.04', job)
        self.assertIn('    permissions:\n      actions: write\n', job)
        run_block = job.split('        run: |\n', 1)[1]
        self.assertNotIn('${{', run_block, 'run script must pass all Actions expressions strictly via env:')


if __name__ == '__main__':
    unittest.main()
