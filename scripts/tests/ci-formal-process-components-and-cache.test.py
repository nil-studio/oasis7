#!/usr/bin/env python3
"""Coverage, formal build components, unhashed library cache, and process regressions split from ci-formal-process.test.py (#10247)."""
import copy
from contextlib import ExitStack, redirect_stdout
from concurrent.futures import ThreadPoolExecutor
import hashlib
import importlib.util
import itertools
import io
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import tarfile
import threading
import time
import unittest
from unittest.mock import patch

_BASE_PATH = Path(__file__).with_name("ci-formal-process.test.py").resolve()
_base = sys.modules.get("ci_formal_process_active_base") or next(
    (m for m in list(sys.modules.values())
     if getattr(m, "__file__", None) and Path(m.__file__).resolve() == _BASE_PATH),
    None,
)
if _base is None:
    _BASE_SPEC = importlib.util.spec_from_file_location("ci_formal_process_test_base", _BASE_PATH)
    _base = importlib.util.module_from_spec(_BASE_SPEC)
    sys.modules["ci_formal_process_test_base"] = _base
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


class Coverage(unittest.TestCase):
    def setUp(self):
        self.config = json.loads((HERE / 'ci-formal-process-suites.json').read_text())
        self.binaries = {name: dict(tests=['formal::logic'], ignored_tests=[]) for name in self.config['environment_formal_batches']}
        for entries in self.config['suites'].values():
            for entry in entries:
                b = self.binaries[entry['binary']]
                b['tests'].append(entry['name'])
                b['ignored_tests'].append(entry['name'])
        for binary, names in self.config['auxiliary_entries'].items():
            self.binaries[binary]['tests'].extend(names)
        for binary, overrides in self.config.get('case_shards', {}).items():
            self.binaries[binary]['tests'].extend(name for name in overrides
                                                if name not in self.binaries[binary]['tests'])

    def test_inventory_and_auxiliaries_are_disjoint(self):
        suites = artifacts.resolve_suites(self.config, self.binaries)
        cases = [(e['binary'], e['name']) for entries in suites.values() for e in entries if 'binary' in e]
        self.assertEqual(len(cases), len(set(cases)))
        self.assertEqual(sum(e.get('ignored', False) for entries in suites.values() for e in entries), 29)
        self.assertEqual(sum('script' in e for entries in suites.values() for e in entries), 2)

    def test_formal_shell_cases_use_migrated_test_paths(self):
        scripts = self.config['shell_tests']['lifecycle-cli']
        self.assertEqual(set(scripts), {'local-node-lifecycle.test.sh',
                                       'legacy-observer-migration.test.sh'})
        entries = [dict(script=script, suite='lifecycle-cli') for script in scripts]
        manifest = dict(scope='formal', formal_execution_version=1, binaries={})
        with tempfile.TemporaryDirectory() as temporary, \
             patch.object(artifacts, 'load', return_value=(manifest, {})), \
             patch.object(artifacts, 'selected_entries', return_value=entries), \
             patch.object(artifacts, 'execute_inline_jobs') as pool:
            artifacts.execute(Path(temporary), None, Path(temporary) / 'results',
                              shard='lifecycle-cli')
        pool.assert_called_once()
        jobs = pool.call_args.args[0]
        self.assertEqual([job['name'] for job in jobs], scripts)
        for job, script in zip(jobs, scripts):
            path = HERE / 'tests' / script
            self.assertTrue(path.is_file(), path)
            self.assertEqual(job['command'], ['bash', str(path)])
            self.assertEqual(job['cwd'], HERE.parent)

    def test_rename_duplicate_and_new_unassigned_acceptance_fail(self):
        for mutation in ['rename', 'duplicate', 'missing']:
            config, binaries = copy.deepcopy(self.config), copy.deepcopy(self.binaries)
            entry = config['suites']['world-history'][0]
            if mutation == 'rename':
                entry['name'] += '_renamed'
            elif mutation == 'duplicate':
                config['suites']['runtime-protocol'].append(entry)
            else:
                binaries['runtime-tests']['ignored_tests'].append('new::protected_endpoint_children_new_acceptance')
            with self.assertRaises(ValueError):
                artifacts.resolve_suites(config, binaries)

    def test_initial_lost_reply_runs_unconditionally_under_trusted_parent(self):
        name = ('formal_live_runtime::tests::protected_process_tests::'
                'protected_endpoint_children_submit_qualify_restart_and_read_from_external_pin')
        suites = artifacts.resolve_suites(self.config, self.binaries)
        shards = artifacts.resolve_shards(self.config, suites)
        selected = [(shard, entry) for shard, entries in shards.items()
                    for entry in entries if entry.get('name') == name]
        self.assertEqual(len(selected), 1)
        shard, entry = selected[0]
        self.assertEqual(shard, 'runtime-protocol')
        self.assertEqual(entry['binary'], 'runtime-tests')
        self.assertTrue(entry['ignored'])
        self.assertIn('endpoint', self.config['binary_dependencies'][entry['binary']])
        source = (HERE.parent / 'crates/oasis7_chain_runtime/src/host/formal_live_protected_process_tests.rs').read_text()
        parent = re.search(r'fn protected_endpoint_children_submit_qualify_restart_and_read_from_external_pin\(\) \{(.*?)\n\}', source, re.S).group(1)
        self.assertRegex(parent, r'run_on_fixture_stack\(false\)\.unwrap\(\);\s*//[^\n]*\n\s*protected_initial_closure_lost_reply_recovers_original_with_new_coordinator_session\(\);')
        helper = 'protected_initial_closure_lost_reply_recovers_original_with_new_coordinator_session'
        self.assertNotIn(helper, [e.get('name', '').split('::')[-1] for values in suites.values() for e in values])
        self.assertIn('FixtureCase::InitialLostResponse', source)

    def test_physical_shards_preserve_every_logical_case_once(self):
        suites = artifacts.resolve_suites(self.config, self.binaries)
        shards = artifacts.resolve_shards(self.config, suites)
        expected = [(suite, json.dumps(entry, sort_keys=True))
                    for suite, entries in suites.items() for entry in entries]
        actual = [(entry['suite'], json.dumps({k: v for k, v in entry.items() if k != 'suite'}, sort_keys=True))
                  for entries in shards.values() for entry in entries]
        self.assertCountEqual(actual, expected)
        cold = next(entry for entry in shards['storage-recovery'] if 'cold_original_lookup' in entry.get('name', ''))
        operation = next(entry for entry in shards['lifecycle-cli'] if 'operation_cli_owner' in entry.get('name', ''))
        self.assertEqual(cold['suite'], 'healthy-set')
        self.assertEqual(operation['suite'], 'healthy-set')
        self.assertEqual(len(shards['world-history']), 1)
        changed = copy.deepcopy(self.config)
        changed['case_shards']['runtime-tests']['renamed_or_missing_case'] = 'healthy-set'
        with self.assertRaises(ValueError):
            artifacts.resolve_shards(changed, suites)

    def test_deferred_ordinary_cases_remain_exactly_once_in_complete_formal_inventory(self):
        scope = json.loads((HERE / 'ci-required-scope.json').read_text())
        deferred = scope['formal_deferred_ordinary_cases']
        self.assertEqual(scope['formal_full_profiles_only_version'], 1)
        self.assertEqual(set(deferred), {'runtime-tests'})
        self.assertEqual(len(deferred['runtime-tests']), 3)
        suites = artifacts.resolve_suites(self.config, self.binaries)
        shards = artifacts.resolve_shards(self.config, suites)
        for binary, names in deferred.items():
            for name in names:
                with self.subTest(binary=binary, name=name):
                    self.assertIn(name, self.binaries[binary]['tests'])
                    self.assertNotIn(name, self.binaries[binary]['ignored_tests'])
                    matches = [entry for entries in shards.values() for entry in entries
                               if entry.get('binary') == binary and entry.get('name') == name]
                    self.assertEqual(len(matches), 1)
                    self.assertFalse(matches[0]['ignored'])

    def test_trusted_formal_inventory_survives_candidate_removal_and_keeps_additions(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            authority, candidate = root / 'authority.json', root / 'candidate.json'
            authority.write_text(json.dumps(self.config))
            changed = copy.deepcopy(self.config)
            old = changed['suites']['world-history'].pop()
            for key in ('environment_formal_batches', 'shell_tests', 'binary_dependencies',
                        'script_dependencies', 'legacy_ignored_filters', 'auxiliary_entries'):
                changed[key] = {}
            candidate.write_text(json.dumps(changed))
            with patch.object(artifacts, 'CONFIG', candidate), patch.object(artifacts, 'FORMAL_AUTHORITY', authority):
                effective = artifacts.formal_configuration()
                self.assertEqual(effective, self.config)
                artifacts.resolve_suites(effective, self.binaries)
                missing = copy.deepcopy(self.binaries)
                missing[old['binary']]['ignored_tests'].remove(old['name'])
                with self.assertRaisesRegex(ValueError, 'missing ignored acceptance'):
                    artifacts.resolve_suites(effective, missing)
                added = dict(binary='runtime-tests', name='protected_endpoint_children_new_acceptance', ignored=True)
                changed['suites']['runtime-protocol'].append(added)
                candidate.write_text(json.dumps(changed))
                binaries = copy.deepcopy(self.binaries)
                binaries['runtime-tests']['tests'].append(added['name'])
                binaries['runtime-tests']['ignored_tests'].append(added['name'])
                suites = artifacts.resolve_suites(artifacts.formal_configuration(), binaries)
                self.assertIn(old, suites['world-history'])
                self.assertIn(added, suites['runtime-protocol'])
                self.assertEqual(sum(entry.get('ignored', False) for cases in suites.values() for entry in cases), 30)

    def test_candidate_cannot_relabel_formal_case_or_move_it_to_an_unplanned_shard(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            authority, candidate = root / 'authority.json', root / 'candidate.json'
            authority.write_text(json.dumps(self.config))
            changed = copy.deepcopy(self.config)
            entry = changed['suites']['world-history'].pop()
            changed['suites']['runtime-protocol'].append(entry)
            candidate.write_text(json.dumps(changed))
            with patch.object(artifacts, 'CONFIG', candidate), patch.object(artifacts, 'FORMAL_AUTHORITY', authority):
                with self.assertRaisesRegex(ValueError, 'trusted Formal case identity'):
                    artifacts.formal_configuration()
                changed = copy.deepcopy(self.config)
                changed['case_shards'].setdefault(entry['binary'], {})[entry['name']] = 'healthy-set'
                candidate.write_text(json.dumps(changed))
                selected = FastExecutionSelection().selection(suites=('world-history',))
                selected['formal_shards'] = ['world-history']
                with self.assertRaisesRegex(ValueError, 'outside the trusted plan'):
                    artifacts.formal_shards(selected)
                selected['formal_shards'].append('healthy-set')
                self.assertEqual(artifacts.formal_shards(selected), ['healthy-set'])

    def test_formal_bundle_rejects_another_authority_before_files_or_execution(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            authority, candidate = root / 'authority.json', root / 'candidate.json'
            authority.write_text(json.dumps(self.config))
            candidate.write_text(json.dumps(self.config))
            manifest = dict(tested_sha='tested', source_sha='source', producer_run_id='local',
                checkout=str(root), config_sha256=artifacts.digest(candidate), formal_authority_sha256='other',
                rust_toolchain=os.environ.get('RUST_TOOLCHAIN', 'local'),
                runner_image=os.environ.get('ImageOS', sys.platform))
            (root / 'manifest.json').write_text(json.dumps(manifest))
            with patch.object(artifacts, 'ROOT', root), patch.object(artifacts, 'CONFIG', candidate), \
                 patch.object(artifacts, 'FORMAL_AUTHORITY', authority), patch.object(artifacts, 'output', return_value='tested'), \
                 patch.dict(os.environ, SOURCE_SHA='source', GITHUB_RUN_ID='local'):
                with self.assertRaisesRegex(ValueError, 'Formal authority mismatch'):
                    artifacts.pack(root, root / 'unused.tar.gz', shard='world-history')
                with self.assertRaisesRegex(ValueError, 'formal_authority_sha256'):
                    artifacts.load(root, shard='world-history')

    def test_environment_batch_case_cannot_escape_the_trusted_physical_shards(self):
        config = copy.deepcopy(self.config)
        config['case_shards'].setdefault('runtime-tests', {})['formal::logic'] = 'healthy-set'
        selected = FastExecutionSelection().selection(suites=('runtime-protocol',))
        selected['formal_shards'] = ['runtime-protocol']
        manifest = dict(execution_plan=selected, suites=artifacts.resolve_suites(config, self.binaries))
        with self.assertRaisesRegex(ValueError, 'resolved Formal coverage'):
            artifacts.selected_entries(manifest, config, shard='runtime-protocol')

class FormalBuildComponents(unittest.TestCase):
    def test_components_preserve_each_original_compile_context_once(self):
        # The old umbrella emitted no Formal cases at retirement. The remaining
        # four compile contexts still execute once while Chain owns the harness.
        required = ['test_tier_required']
        formal = ['test_tier_required', 'ci_formal_required_features']
        original = [
            ('formal-required', ['test', '-p', 'oasis7_chain_runtime',
                '--lib', '--bins', '--features', ','.join(formal), '--no-run'], formal),
            ('runtime', ['build', '-p', 'oasis7_chain_runtime', '--bin', 'oasis7_chain_runtime',
                '--features', 'test_tier_required'], required),
            ('endpoint', ['build', '-p', 'oasis7_distfs', '--bin', 'oasis7_durability_endpoint', '--release'], []),
            ('distfs-tests', ['test', '-p', 'oasis7_distfs', '--lib', '--no-run'], []),
        ]
        self.assertEqual(artifacts.build_variants('formal'), original)
        debug = artifacts.build_variants('formal-debug')
        endpoint = artifacts.build_variants('formal-endpoint')
        self.assertEqual(debug, [original[0], original[1], original[3]])
        self.assertEqual(endpoint, [original[2]])
        self.assertCountEqual(debug + endpoint, original)
        self.assertEqual(len({name for name, _, _ in debug + endpoint}), 4)

    def test_formal_debug_profile_keeps_assertions_and_endpoint_release_contract(self):
        with patch.dict(os.environ, RUSTC_WRAPPER='must-not-wrap',
                        CARGO_PROFILE_DEV_OPT_LEVEL='2', CARGO_PROFILE_TEST_OPT_LEVEL='2',
                        CARGO_PROFILE_DEV_DEBUG_ASSERTIONS='false', CARGO_PROFILE_TEST_DEBUG_ASSERTIONS='false',
                        CARGO_PROFILE_DEV_OVERFLOW_CHECKS='false', CARGO_PROFILE_TEST_OVERFLOW_CHECKS='false'):
            for scope, level in (('formal', '0'), ('formal-debug', '0'),
                                 ('formal-endpoint', '0'), ('storage', '2')):
                with self.subTest(scope=scope):
                    environment = artifacts.build_environment(scope)
                    self.assertNotIn('RUSTC_WRAPPER', environment)
                    for profile in ('DEV', 'TEST'):
                        self.assertEqual(environment['CARGO_PROFILE_' + profile + '_OPT_LEVEL'], level)
                        self.assertEqual(environment['CARGO_PROFILE_' + profile + '_DEBUG_ASSERTIONS'], 'true')
                        self.assertEqual(environment['CARGO_PROFILE_' + profile + '_OVERFLOW_CHECKS'], 'true')
            self.assertEqual(artifacts.build_environment('ordinary')['CARGO_PROFILE_DEV_OPT_LEVEL'], '2')
        for scope, level in (('formal', '0'), ('formal-debug', '0'), ('storage', '2')):
            debug = dict(profile=dict(opt_level=level, debug_assertions=True, overflow_checks=True))
            artifacts.validate_profile('runtime-tests', debug, scope)
            for field, wrong in (('opt_level', '2' if level == '0' else '0'),
                                 ('debug_assertions', False), ('overflow_checks', False)):
                altered = copy.deepcopy(debug)
                altered['profile'][field] = wrong
                with self.subTest(scope=scope, field=field), self.assertRaises(ValueError):
                    artifacts.validate_profile('runtime-tests', altered, scope)
        endpoint = dict(target='oasis7_durability_endpoint', test=False,
                        original_executable='/checkout/target/release/oasis7_durability_endpoint',
                        profile=dict(opt_level='3', debug_assertions=False))
        artifacts.validate_profile('endpoint', endpoint, 'formal-endpoint')
        endpoint['profile']['opt_level'] = '2'
        with self.assertRaises(ValueError):
            artifacts.validate_profile('endpoint', endpoint, 'formal-endpoint')

class BuildDiagnostics(unittest.TestCase):
    def test_completed_unit_receipt_is_bounded_and_does_not_claim_active_stage(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            observation = artifacts.BuildObservation('required', root)
            observation.directory.mkdir()
            observation.last_unit_write -= 21
            observation.observe_unit(dict(reason='compiler-message', message='not a completed unit'))
            self.assertEqual(observation.report['completed_units'], 0)
            observation.observe_unit(dict(reason='compiler-artifact', target={
                'name': 'a' * 400, 'kind': ['lib']}, fresh=False,
                package_id='private-registry-secret', manifest_path='/private/path'))
            report = json.loads((observation.directory / 'build.json').read_text())
            self.assertEqual(report['completed_units'], 1)
            self.assertEqual(len(report['latest_completed_unit']['target_name']), 256)
            self.assertFalse(report['latest_completed_unit']['fresh'])
            self.assertEqual(report['status'], 'running')
            self.assertIsNone(report['cargo_exit_code'])
            self.assertNotIn('private', json.dumps(report))
            self.assertIn('observed_at', report['latest_completed_unit'])

    def test_only_current_timing_files_are_published_with_start_and_end_state(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            timings, diagnostics = root / 'timings', root / 'diagnostics'
            timings.mkdir()
            diagnostics.mkdir()
            stale = timings / 'cargo-timing-previous.html'
            stale.write_text('<html>stale previous command</html>')
            alias = timings / 'cargo-timing.html'
            alias.write_text('<html>old alias</html>')
            with artifacts.BuildObservation('current', diagnostics, timings) as observation:
                start = json.loads((diagnostics / 'current/build.json').read_text())
                self.assertEqual((start['status'], start['cargo_exit_code']), ('running', None))
                self.assertEqual(start['timings'], [])
                alias.write_text('<html>updated current command alias</html>')
                new = timings / 'cargo-timing-current.html'
                new.write_text('<html>current command</html>')
                # The real Cargo exit object is tested by the standalone Rust
                # fixtures; this case isolates changed-file collection.
                observation.process = type('CompletedCargo', (), {'returncode': 0})()
            report = json.loads((diagnostics / 'current/build.json').read_text())
            self.assertEqual((report['status'], report['cargo_exit_code']), ('success', 0))
            self.assertCountEqual(report['timings'], [alias.name, new.name])
            self.assertEqual((diagnostics / 'current' / alias.name).read_text(), alias.read_text())
            self.assertEqual((diagnostics / 'current' / new.name).read_text(), new.read_text())
            self.assertFalse((diagnostics / 'current' / stale.name).exists())

class ParallelFormalExecution(unittest.TestCase):
    def execute(self, root, entries, invoke, weights=None, cpus=4, version=1, shard='runtime-protocol', plan=None):
        config = dict(parallel_cases={'runtime-tests': weights or {}})
        manifest = dict(scope='formal', formal_execution_version=version, binaries={
            'runtime-tests': dict(path='bin/runtime-tests', cwd='.', test=True, ordinary=False)})
        with patch.object(artifacts, 'load', return_value=(manifest, {})), \
             patch.object(artifacts, 'formal_configuration', return_value=config), \
             patch.object(artifacts, 'selected_entries', return_value=entries), \
             patch.object(artifacts, 'native_cpu_budget', return_value=cpus), \
             patch('ci_process_runner.run', side_effect=invoke):
            artifacts.execute(root, 'ordinary', root / 'results.jsonl', shard=shard, plan=plan)

    @staticmethod
    def entry(name, ignored=False):
        return dict(binary='runtime-tests', name=name, ignored=ignored, suite='runtime-protocol')

    def test_weighted_exact_cases_overlap_and_unknown_case_runs_alone(self):
        entries = [self.entry(name) for name in ('light-a', 'light-b', 'unknown', 'light-c')]
        barrier = threading.Barrier(2)
        lock = threading.Lock()
        active, maximum, calls = {}, [0], []
        def invoke(command, cwd, env, suite, name, results, expected_count=None, **kwargs):
            weight = {'light-a': 2, 'light-b': 2, 'light-c': 1}.get(name, 4)
            self.assertEqual(command[1:], ['--exact', name, '--test-threads=1', '--nocapture'])
            self.assertEqual(expected_count, 1)
            self.assertEqual(kwargs.get('timeout_seconds'), artifacts.FORMAL_PROCESS_HARNESS_TIMEOUT_SECONDS)
            self.assertEqual(env['RUST_TEST_THREADS'], '1')
            with lock:
                active[name] = weight
                self.assertLessEqual(sum(active.values()), 4)
                if name == 'unknown':
                    self.assertEqual(list(active), ['unknown'])
                maximum[0] = max(maximum[0], len(active))
                calls.append(name)
            try:
                if name in ('light-a', 'light-b'):
                    barrier.wait(timeout=2)
                return parallel_native_receipt(suite, name, results, expected_count)
            finally:
                with lock:
                    del active[name]
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.execute(root, entries, invoke, {'light-a': 2, 'light-b': 2, 'light-c': 1})
            records = [json.loads(line) for line in (root / 'results.jsonl').read_text().splitlines()]
        self.assertEqual(maximum[0], 2)
        self.assertCountEqual(calls, [entry['name'] for entry in entries])
        self.assertEqual(len(records), 4)
        self.assertTrue(all(record['passed'] and record['shard'] == 'runtime-protocol' for record in records))

    def test_parallel_case_allowance_cannot_exceed_four_workers_or_cpu(self):
        for cpus, expected in ((1, 1), (2, 2), (8, 4)):
            entries = [self.entry('case-' + str(index)) for index in range(8)]
            barrier = threading.Barrier(expected)
            active, maximum, calls = [0], [0], []
            lock = threading.Lock()
            def invoke(command, cwd, env, suite, name, results, expected_count=None, **kwargs):
                with lock:
                    active[0] += 1
                    maximum[0] = max(maximum[0], active[0])
                    calls.append(name)
                try:
                    barrier.wait(timeout=2)
                    return parallel_native_receipt(suite, name, results, expected_count)
                finally:
                    with lock:
                        active[0] -= 1
            with self.subTest(cpus=cpus), tempfile.TemporaryDirectory() as temporary:
                self.execute(Path(temporary), entries, invoke, {entry['name']: 1 for entry in entries}, cpus)
            self.assertEqual(maximum[0], expected)
            self.assertCountEqual(calls, [entry['name'] for entry in entries])

    def test_formal_first_failure_cancels_active_and_never_launches_pending_case(self):
        entries = [self.entry(name) for name in ('failure', 'active', 'pending')]
        barrier = threading.Barrier(2)
        calls = []
        def invoke(command, cwd, env, suite, name, results, expected_count=None, **kwargs):
            calls.append(name)
            barrier.wait(timeout=2)
            if name == 'failure':
                return parallel_native_receipt(suite, name, results, expected_count,
                    passed=False, exit_code=7)
            self.assertTrue(kwargs['cancellation_event'].wait(timeout=2))
            return parallel_native_receipt(suite, name, results, expected_count,
                passed=False, cancelled=True, exit_code=-signal.SIGTERM)
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            with self.assertRaisesRegex(RuntimeError, 'formal failed'):
                self.execute(root, entries, invoke, {entry['name']: 1 for entry in entries}, cpus=2)
            records = [json.loads(line) for line in (root / 'results.jsonl').read_text().splitlines()]
        self.assertCountEqual(calls, ['failure', 'active'])
        self.assertEqual(len(records), 2)
        self.assertEqual(next(record for record in records if record['test_name'] == 'failure')['exit_code'], 7)
        self.assertTrue(all(record['shard'] == 'runtime-protocol' for record in records))

    def test_old_formal_bundle_keeps_original_serial_order_and_environment(self):
        entries = [self.entry('first', True), self.entry('second')]
        calls = []
        def invoke(command, cwd, env, suite, name, results, expected_count=None, **kwargs):
            self.assertNotIn('cancellation_event', kwargs)
            self.assertNotIn('RUST_TEST_THREADS', env)
            calls.append(name)
            return parallel_native_receipt(suite, name, results, expected_count)
        with tempfile.TemporaryDirectory() as temporary:
            self.execute(Path(temporary), entries, invoke, {'first': 1, 'second': 1}, version=None)
        self.assertEqual(calls, ['first', 'second'])

    def test_formal_shard_with_fast_plan_keeps_case_order_and_receipt_identity(self):
        # The CLI's default suite is ordinary even for a Formal shard. A fast
        # plan must not apply library priority or ordinary receipt semantics.
        calls = []
        def invoke(command, cwd, env, suite, name, results, expected_count=None, **kwargs):
            calls.append(name)
            self.assertEqual(env['RUST_TEST_THREADS'], '1')
            self.assertIn('cancellation_event', kwargs)
            return parallel_native_receipt(suite, name, results, expected_count)
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            self.execute(root, [self.entry('first', True), self.entry('second')], invoke,
                         {'first': 1, 'second': 1}, cpus=1,
                         plan=parallel_native_mixed_selection())
            records = [json.loads(line) for line in (root / 'results.jsonl').read_text().splitlines()]
        self.assertEqual(calls, ['first', 'second'])
        self.assertTrue(all(record['binary'] == 'runtime-tests'
                            and record['shard'] == 'runtime-protocol'
                            and record['suite'] == 'runtime-protocol'
                            and record['passed'] for record in records))

    def test_malformed_weight_fails_before_any_case_starts(self):
        for value in (0, -1, 3, True, '1', None):
            calls = []
            with self.subTest(weight=value), tempfile.TemporaryDirectory() as temporary:
                with self.assertRaises(ValueError):
                    self.execute(Path(temporary), [self.entry('first')], lambda *a, **k: calls.append(a), {'first': value})
            self.assertEqual(calls, [])

    def test_candidate_cannot_expand_or_reduce_a_trusted_case_weight(self):
        base = dict(schema_version=2, suites={}, environment_formal_batches={}, shell_tests={},
                    parallel_cases={'runtime-tests': {'known': 2}})
        candidate = copy.deepcopy(base)
        candidate['parallel_cases']['runtime-tests'] = {'known': 1, 'unreviewed': 1}
        with tempfile.TemporaryDirectory() as temporary:
            authority, source = Path(temporary) / 'base.json', Path(temporary) / 'candidate.json'
            authority.write_text(json.dumps(base))
            source.write_text(json.dumps(candidate))
            with patch.object(artifacts, 'CONFIG', source), patch.object(artifacts, 'FORMAL_AUTHORITY', authority):
                self.assertEqual(artifacts.formal_parallel_cases(artifacts.formal_configuration()),
                                 {('runtime-tests', 'known'): 2})
            with patch.object(artifacts, 'CONFIG', source), patch.object(artifacts, 'FORMAL_AUTHORITY', None):
                self.assertEqual(artifacts.formal_parallel_cases(artifacts.formal_configuration()),
                                 {('runtime-tests', 'known'): 1, ('runtime-tests', 'unreviewed'): 1})

    def test_missing_duplicate_wrong_or_unclean_receipt_stops_dispatch(self):
        for damage in ('missing', 'duplicate', 'identity', 'count', 'read-error', 'leak', 'late-exit-zero'):
            calls = []
            def invoke(command, cwd, env, suite, name, results, expected_count=None, **kwargs):
                calls.append(name)
                if damage == 'late-exit-zero':
                    raise SystemExit(0)
                result = parallel_native_receipt(suite, name, results, expected_count)
                if damage == 'missing':
                    results.unlink()
                elif damage == 'duplicate':
                    with results.open('a') as stream:
                        stream.write(json.dumps(result) + '\n')
                else:
                    field, value = {'identity': ('test_name', 'other'), 'count': ('expected_count', 0),
                                    'read-error': ('output_read_error', 'OSError'),
                                    'leak': ('leaked_processes', True)}[damage]
                    result[field] = value
                    results.write_text(json.dumps(result) + '\n')
                return result
            with self.subTest(damage=damage), tempfile.TemporaryDirectory() as temporary:
                with self.assertRaisesRegex(RuntimeError, 'formal failed'):
                    self.execute(Path(temporary), [self.entry('first'), self.entry('pending')], invoke, cpus=1)
            self.assertEqual(calls, ['first'])

    def test_later_failure_does_not_rewrite_a_completed_success(self):
        completed = threading.Event()
        def invoke(command, cwd, env, suite, name, results, expected_count=None, **kwargs):
            if name == 'success':
                result = parallel_native_receipt(suite, name, results, expected_count)
                completed.set()
                return result
            self.assertTrue(completed.wait(timeout=2))
            time.sleep(0.02)
            return parallel_native_receipt(suite, name, results, expected_count, passed=False, exit_code=7)
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            with self.assertRaisesRegex(RuntimeError, 'formal failed'):
                self.execute(root, [self.entry('success'), self.entry('failure')], invoke,
                             {'success': 1, 'failure': 1}, cpus=2)
            records = [json.loads(line) for line in (root / 'results.jsonl').read_text().splitlines()]
        self.assertTrue(next(record for record in records if record['test_name'] == 'success')['passed'])
        self.assertFalse(next(record for record in records if record['test_name'] == 'failure')['passed'])

class UnhashedLibraryCache(unittest.TestCase):
    """Model Cargo's path-library layout, including delayed fingerprints."""

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.base = Path(temporary.name)
        self.root = self.base / 'checkout'
        self.root.mkdir()
        self.target = self.root / 'target'
        self.cache = self.base / 'cache'
        self.manifest = self.root / 'Cargo.toml'
        self.manifest.write_text('[package]\nname="mixed-lib"\nversion="0.1.0"\n')
        self.fingerprint = 'debug/.fingerprint/mixed-lib-' + 'a' * 16
        self.filenames = ['debug/deps/libmixed_lib.so', 'debug/deps/libmixed_lib.rlib']
        for name in [*self.filenames, 'debug/deps/mixed_lib.d']:
            self.write(name)
        self.message = dict(reason='compiler-artifact', manifest_path=str(self.manifest),
            package_id='mixed-lib', filenames=[str(self.target / name) for name in self.filenames],
            target=dict(name='mixed_lib', kind=['cdylib', 'lib']),
            profile=dict(test=False), features=[], fresh=False)

    def write(self, name, text=None):
        path = self.target / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(name if text is None else text)
        return path

    def fingerprint_files(self, directory=None, features=()):
        directory = directory or self.fingerprint
        for name in ('lib-mixed_lib', 'dep-lib-mixed_lib', 'invoked.timestamp'):
            self.write(directory + '/' + name)
        self.write(directory + '/lib-mixed_lib.json', json.dumps(dict(features=json.dumps(list(features)))))

    def finish(self, state):
        artifacts.cache_finish(state)
        self.assertTrue(state['complete'])
        return artifacts.cache_stage(state, self.cache)

    def test_deferred_complete_units_roundtrip_for_both_selections(self):
        for selection in ('libraries', 'all'):
            with self.subTest(selection=selection):
                if (self.target / 'debug/.fingerprint').exists():
                    shutil.rmtree(self.target / 'debug/.fingerprint')
                state = artifacts.cache_begin(self.root, selection=selection)
                artifacts.cache_record(state, self.message)
                self.assertFalse(state['complete'])
                self.assertFalse(artifacts.cache_stage(state, self.cache)['save'])
                self.fingerprint_files()
                # A valid timestamp marker need not contain payload bytes.
                self.write(self.fingerprint + '/invoked.timestamp', '')
                report = self.finish(state)
                self.assertTrue(report['save'], report)
                manifest = json.loads((self.cache / 'manifest.json').read_text())
                self.assertTrue(set(self.filenames) <= set(manifest['files']))
                self.assertIn('debug/deps/mixed_lib.d', manifest['files'])
                self.assertIn(self.fingerprint, manifest['directories'])
                shutil.rmtree(self.target)
                restored = artifacts.cache_restore(self.root, self.cache)
                self.assertTrue(restored['restored'], restored)
                for name in self.filenames:
                    self.assertEqual((self.target / name).read_text(), name)

    def test_uplifted_library_preserves_proven_concrete_outputs(self):
        self.fingerprint_files()
        message = copy.deepcopy(self.message)
        public_names = []
        for name in self.filenames:
            public = self.target / 'debug' / Path(name).name
            os.link(self.target / name, public)
            public_names.append(str(public))
        message['filenames'] = public_names
        self.write('debug/libmixed_lib.d')
        state = artifacts.cache_begin(self.root)
        artifacts.cache_record(state, message)
        self.assertTrue(self.finish(state)['save'])
        manifest = json.loads((self.cache / 'manifest.json').read_text())
        for name in self.filenames:
            public = Path('debug') / Path(name).name
            self.assertIn(public.as_posix(), manifest['files'])
            self.assertTrue(os.path.samefile(self.cache / 'target' / name, self.cache / 'target' / public))
        self.assertIn('debug/libmixed_lib.d', manifest['files'])

    def test_hashed_check_and_test_units_do_not_own_unhashed_library(self):
        self.fingerprint_files()
        other = 'debug/.fingerprint/mixed-lib-' + 'b' * 16
        self.fingerprint_files(other)
        self.write('debug/deps/libmixed_lib-' + 'b' * 16 + '.rmeta')
        self.write('debug/.fingerprint/mixed-lib-' + 'c' * 16 + '/test-lib-mixed_lib')
        state = artifacts.cache_begin(self.root)
        artifacts.cache_record(state, self.message)
        self.assertTrue(self.finish(state)['save'])
        self.assertEqual(state['directories'], [self.fingerprint])
        self.assertFalse(any('b' * 16 in name for name in state['files']))

    def test_last_feature_variant_owns_the_shared_output_names(self):
        state = artifacts.cache_begin(self.root)
        first = dict(self.message, features=['alternate'])
        artifacts.cache_record(state, first)
        artifacts.cache_record(state, self.message)
        self.fingerprint_files()
        self.assertTrue(self.finish(state)['save'])
        self.assertEqual(len(state['unhashed_libraries']), 1)
        self.assertEqual(next(iter(state['unhashed_libraries'].values()))['features'], [])

    def test_ambiguous_fingerprint_is_not_selected_by_timestamp(self):
        self.fingerprint_files()
        self.fingerprint_files('debug/.fingerprint/mixed-lib-' + 'b' * 16)
        state = artifacts.cache_begin(self.root)
        artifacts.cache_record(state, self.message)
        with self.assertRaisesRegex(ValueError, 'unique unhashed.*mixed-lib/mixed_lib'):
            artifacts.cache_finish(state)
        self.assertFalse(state['complete'])
        self.assertEqual(state['files'], [])
        self.assertFalse(artifacts.cache_stage(state, self.cache)['save'])

    def test_missing_fingerprint_members_are_rejected(self):
        for name in ('lib-mixed_lib', 'lib-mixed_lib.json', 'dep-lib-mixed_lib', 'invoked.timestamp'):
            with self.subTest(missing=name):
                self.fingerprint_files()
                (self.target / self.fingerprint / name).unlink()
                state = artifacts.cache_begin(self.root)
                artifacts.cache_record(state, self.message)
                with self.assertRaises(ValueError):
                    artifacts.cache_finish(state)
                self.assertFalse(state['complete'])
                self.assertFalse(artifacts.cache_stage(state, self.cache)['save'])

    def test_missing_outputs_and_dep_info_are_rejected(self):
        self.fingerprint_files()
        for name in [*self.filenames, 'debug/deps/mixed_lib.d']:
            with self.subTest(missing=name):
                state = artifacts.cache_begin(self.root)
                artifacts.cache_record(state, self.message)
                (self.target / name).unlink()
                with self.assertRaisesRegex(ValueError, 'missing unhashed'):
                    artifacts.cache_finish(state)
                self.assertFalse(state['complete'])
                self.write(name)

    def test_fingerprint_features_and_json_must_match(self):
        for text in ('{', '{}', '[]', json.dumps(dict(features='["other"]'))):
            with self.subTest(metadata=text):
                self.fingerprint_files()
                self.write(self.fingerprint + '/lib-mixed_lib.json', text)
                state = artifacts.cache_begin(self.root)
                artifacts.cache_record(state, self.message)
                with self.assertRaises(ValueError):
                    artifacts.cache_finish(state)
                self.assertFalse(state['complete'])

    def test_symlinked_fingerprint_is_rejected(self):
        self.fingerprint_files()
        path = self.target / self.fingerprint
        moved = self.base / 'elsewhere'
        path.rename(moved)
        path.symlink_to(moved, target_is_directory=True)
        state = artifacts.cache_begin(self.root)
        artifacts.cache_record(state, self.message)
        with self.assertRaisesRegex(ValueError, 'symlink'):
            artifacts.cache_finish(state)
        self.assertFalse(state['complete'])

    def test_unbound_public_copy_is_not_treated_as_a_cargo_hardlink(self):
        self.fingerprint_files()
        public = self.write('debug/libmixed_lib.so', self.filenames[0])
        message = copy.deepcopy(self.message)
        message['filenames'][0] = str(public)
        state = artifacts.cache_begin(self.root)
        artifacts.cache_record(state, message)
        with self.assertRaisesRegex(ValueError, 'unbound unhashed'):
            artifacts.cache_finish(state)
        self.assertFalse(state['complete'])

    def test_different_package_cannot_claim_the_same_output_namespace(self):
        other = self.root / 'other/Cargo.toml'
        other.parent.mkdir()
        other.write_text('[package]\nname="another-package"\nversion="0.1.0"\n')
        state = artifacts.cache_begin(self.root)
        artifacts.cache_record(state, self.message)
        message = dict(self.message, manifest_path=str(other), package_id='another-package')
        with self.assertRaisesRegex(ValueError, 'output collision'):
            artifacts.cache_record(state, message)

    def test_unknown_unhashed_binary_still_fails(self):
        message = copy.deepcopy(self.message)
        message['target']['kind'] = ['bin']
        state = artifacts.cache_begin(self.root)
        with self.assertRaisesRegex(ValueError, 'unique local Cargo output unit'):
            artifacts.cache_record(state, message)

class WorkspaceInputPaths(unittest.TestCase):
    """Exercise input retiming through the real stage/restore boundary."""

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.base = Path(temporary.name).resolve()
        self.root = self.base / 'checkout'
        self.cache = self.base / 'cache'
        self.target = self.root / 'target'
        sources = {
            'Cargo.toml': '[workspace]\nmembers=["a", "b"]\n',
            'a/Cargo.toml': '[package]\nname="a"\nversion="0.1.0"\n',
            'a/src/lib.rs': 'pub fn value() {}\n',
            'a/build.rs': 'fn main() {}\n',
            'b/Cargo.toml': '[package]\nname="b"\nversion="0.1.0"\n',
            'b/src/lib.rs': 'pub fn other() {}\n',
            'doc/index.md': 'source input, not an ignored path\n',
            'assets/input.txt': 'original\n',
        }
        for name, text in sources.items():
            self.write(name, text)
        directory = 'debug/.fingerprint/a-' + 'a' * 16
        self.payload = ['debug/deps/liba-' + 'a' * 16 + '.rlib', directory + '/lib-a']
        for name in self.payload:
            self.write('target/' + name, 'complete fixture unit')
        state = artifacts.cache_begin(self.root)
        state['input_owners'] = {'a/Cargo.toml': ['a/build.rs'], 'b/Cargo.toml': []}
        state['files'] = self.payload
        state['directories'] = [directory]
        artifacts.cache_finish(state)
        self.assertTrue(artifacts.cache_stage(state, self.cache)['save'])
        self.manifest_path = self.cache / 'manifest.json'
        self.manifest = json.loads(self.manifest_path.read_text())
        shutil.rmtree(self.target)

    def write(self, name, text='new input'):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        return path

    def stamp(self, name):
        return (self.root / name).stat().st_mtime_ns

    def assert_restored(self):
        report = artifacts.cache_restore(self.root, self.cache)
        self.assertTrue(report['restored'], report)
        self.assertTrue(all((self.target / name).is_file() for name in self.payload))
        return report

    def assert_miss(self, pattern):
        before = artifacts._cache_inputs(self.root)
        report = artifacts.cache_restore(self.root, self.cache)
        self.assertFalse(report['restored'], report)
        self.assertRegex(report['reason'], pattern)
        self.assertFalse(self.target.exists())
        self.assertEqual(artifacts._cache_inputs(self.root), before)
        return report

    def test_unchanged_input_paths_preserve_exact_mtimes(self):
        report = self.assert_restored()
        self.assertEqual(report['refreshed_inputs'], 0)
        for name, metadata in self.manifest['inputs'].items():
            self.assertEqual(self.stamp(name), metadata['mtime_ns'])

    def test_added_source_promotes_owner_not_unrelated_package(self):
        added = self.write('a/src/new/mod.rs')
        os.utime(added, ns=(1, 1))
        report = self.assert_restored()
        self.assertEqual(report['input_path_changes']['added']['paths'], ['a/src/new/mod.rs'])
        self.assertEqual(report['refreshed_input_scopes'], ['a'])
        self.assertGreater(self.stamp('a/src/lib.rs'), self.manifest['inputs']['a/src/lib.rs']['mtime_ns'])
        self.assertGreater(self.stamp('a/src/new/mod.rs'), 1)
        self.assertEqual(self.stamp('b/src/lib.rs'), self.manifest['inputs']['b/src/lib.rs']['mtime_ns'])

    def test_removed_and_renamed_inputs_stay_absent(self):
        old = self.root / 'a/src/lib.rs'
        old.rename(old.with_name('renamed.rs'))
        report = self.assert_restored()
        self.assertFalse(old.exists())
        self.assertEqual(report['input_path_changes']['removed']['paths'], ['a/src/lib.rs'])
        self.assertEqual(report['input_path_changes']['added']['paths'], ['a/src/renamed.rs'])
        self.assertGreater(self.stamp('a/src/renamed.rs'), self.manifest['inputs']['a/src/lib.rs']['mtime_ns'])

    def test_document_addition_keeps_libraries_but_refreshes_observers(self):
        self.write('doc/new/index.md')
        report = self.assert_restored()
        self.assertEqual(report['refreshed_input_scopes'], ['doc'])
        for name in ('a/src/lib.rs', 'b/src/lib.rs'):
            self.assertEqual(self.stamp(name), self.manifest['inputs'][name]['mtime_ns'])
        for name in ('a/build.rs', 'doc/index.md'):
            self.assertGreater(self.stamp(name), self.manifest['inputs'][name]['mtime_ns'])
        self.assertEqual(report['refreshed_generator_inputs'], 1)

    def test_unowned_asset_removal_promotes_surviving_parent(self):
        (self.root / 'assets/input.txt').unlink()
        self.write('assets/replacement.txt')
        report = self.assert_restored()
        self.assertEqual(report['refreshed_input_scopes'], ['assets'])
        self.assertFalse((self.root / 'assets/input.txt').exists())
        self.assertEqual(self.stamp('b/src/lib.rs'), self.manifest['inputs']['b/src/lib.rs']['mtime_ns'])

    def test_new_top_level_tree_conservatively_promotes_checkout(self):
        self.write('unknown/first.txt')
        report = self.assert_restored()
        self.assertEqual(report['refreshed_input_scopes'], ['.'])
        self.assertGreater(self.stamp('b/src/lib.rs'), self.manifest['inputs']['b/src/lib.rs']['mtime_ns'])

    def test_legacy_snapshot_keeps_exact_path_support(self):
        del self.manifest['input_owners']
        self.manifest_path.write_text(json.dumps(self.manifest))
        self.assert_restored()
        shutil.rmtree(self.target)
        self.write('a/new.txt')
        report = self.assert_miss('ownership metadata')
        self.assertEqual(report['input_path_changes']['added']['paths'], ['a/new.txt'])

    def test_configuration_path_change_is_a_diagnosed_miss(self):
        self.write('.cargo/config.toml', '[build]\n')
        report = self.assert_miss('configuration paths changed')
        self.assertEqual(report['input_path_changes']['added']['paths'], ['.cargo/config.toml'])

    def test_removed_input_metadata_is_still_validated(self):
        (self.root / 'doc/index.md').unlink()
        self.manifest['inputs']['doc/index.md']['mtime_ns'] = 2 ** 63 - 1
        self.manifest_path.write_text(json.dumps(self.manifest))
        self.assert_miss('invalid cache timestamp')

    def test_removed_manifest_path_cannot_escape_source_root(self):
        self.manifest['inputs']['../escape'] = self.manifest['inputs'].pop('doc/index.md')
        self.manifest_path.write_text(json.dumps(self.manifest))
        self.assert_miss('invalid cache path')

    def test_git_and_target_cannot_be_forged_as_removed_inputs(self):
        for name in ('.git/config', 'target/source.rs'):
            with self.subTest(name=name):
                manifest = copy.deepcopy(self.manifest)
                manifest['inputs'][name] = manifest['inputs']['doc/index.md']
                self.manifest_path.write_text(json.dumps(manifest))
                self.assert_miss('invalid cache source input')

    def test_unrecorded_generator_and_bad_ownership_are_rejected(self):
        self.write('doc/new.md')
        for owners in ([], {}, {'a/Cargo.toml': ['not-observed.rs']}, {'a/Cargo.toml': ['../escape']}):
            with self.subTest(owners=owners):
                self.manifest['input_owners'] = owners
                self.manifest_path.write_text(json.dumps(self.manifest))
                self.assert_miss('metadata|unrecorded|invalid cache path')

    def test_input_diagnostics_are_bounded(self):
        for index in range(60):
            self.write(f'doc/{index:03d}.md')
        report = self.assert_restored()
        added = report['input_path_changes']['added']
        self.assertEqual(added['count'], 60)
        self.assertEqual(len(added['paths']), 50)
        self.assertTrue(added['truncated'])

    def test_retiming_failure_discards_restored_fingerprints(self):
        self.write('a/src/new.rs')
        original = os.utime
        def fail(path, *args, **kwargs):
            if Path(path) == self.root / 'a/src/lib.rs':
                raise OSError('retiming unavailable')
            return original(path, *args, **kwargs)
        with patch.object(artifacts.os, 'utime', side_effect=fail):
            report = artifacts.cache_restore(self.root, self.cache)
        self.assertFalse(report['restored'], report)
        self.assertIn('retiming unavailable', report['reason'])
        self.assertFalse(any((self.target / name).exists() for name in self.payload))

    def test_record_uses_cargo_manifest_and_generator_source(self):
        source = self.root / 'a/build.rs'
        executable = self.write('target/debug/build/a-' + 'a' * 16 + '/build-script-build')
        state = artifacts.cache_begin(self.root)
        artifacts.cache_record(state, dict(reason='compiler-artifact',
            manifest_path=str(self.root / 'a/Cargo.toml'), package_id='a',
            target=dict(name='build-script-build', kind=['custom-build'], src_path=str(source)),
            profile=dict(test=False), filenames=[str(executable)]))
        self.assertEqual(state['input_owners'], {'a/Cargo.toml': ['a/build.rs']})

class Process(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temp = tempfile.TemporaryDirectory()
        cls.root = Path(cls.temp.name)
        source = cls.root / 'fixture.rs'
        source.write_text('#[test] fn ordinary() {}\n#[test] #[ignore] fn acceptance() {}\n#[test] #[ignore] fn crash_child() {}\n')
        cls.binary = cls.root / 'fixture'
        compile_rust_fixture(source, cls.binary, test=True)

    @classmethod
    def tearDownClass(cls):
        cls.temp.cleanup()

    def execute(self, args, count=1, **kwargs):
        return run(args, self.root, os.environ, 'fixture', 'test', self.root / 'results.jsonl', expected_count=count, **kwargs)

    def prepare_target_workspace(self, root, source, integration=None, unrelated_source=None, worker=False):
        (root / 'Cargo.toml').write_text('[workspace]\nmembers=["codec","unrelated"]\nresolver="2"\n')
        for directory, package, text in (
            ('codec', 'oasis7_viewer_codec', source),
            ('unrelated', 'oasis7_runtime', unrelated_source if unrelated_source is not None
             else 'compile_error!("unselected package was compiled");'),
        ):
            member = root / directory
            (member / 'src').mkdir(parents=True)
            (member / 'Cargo.toml').write_text('[package]\nname="' + package +
                '"\nversion="0.1.0"\nedition="2021"\n[features]\ndefault=[]\ntest_tier_required=[]\n')
            (member / 'src/lib.rs').write_text(text)
        if integration is not None:
            (root / 'codec/tests').mkdir()
            (root / 'codec/tests/pr_fast.rs').write_text(integration)
            (root / 'codec/tests/heavy.rs').write_text('compile_error!("unselected integration was compiled");')
        if worker and sys.platform == 'linux' and hasattr(artifacts, 'RUNTIME_WORKER_VARIANT'):
            # Full Linux bundles must deliver a genuine Cargo-built companion,
            # even though this fixture's executed harnesses belong to codec.
            manifest = root / 'Cargo.toml'
            manifest.write_text(manifest.read_text().replace('"unrelated"]', '"unrelated","worker"]'))
            (root / 'worker/src').mkdir(parents=True)
            (root / 'worker/Cargo.toml').write_text(
                '[package]\nname="oasis7_wasm_executor"\nversion="0.1.0"\nedition="2021"\n'
                '[features]\nwasmtime=[]\n[[bin]]\nname="oasis7-wasm-worker"\npath="src/main.rs"\n')
            (root / 'worker/src/main.rs').write_text('fn main() {}\n')
        config = root / 'scripts/ci-formal-process-suites.json'
        config.parent.mkdir()
        config.write_text('{}')
        subprocess.run(['cargo', 'generate-lockfile', '--offline'], cwd=root, check=True,
                       stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        for command in (['git', 'init', '-q'], ['git', 'add', '.'],
                        ['git', '-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid',
                         'commit', '-qm', 'fixture']):
            subprocess.run(command, cwd=root, check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=root, text=True).strip()
        return config, sha

    def test_real_full_bundle_filters_only_the_native_supplement_variant(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            source = '''
fn witness(name: &str) {
    let owner = if cfg!(feature="default") { "original" } else { "supplement" };
    let path = std::path::PathBuf::from(std::env::var("FULL_PREFIX_WITNESS").unwrap()).join(format!("{owner}-{name}"));
    std::fs::OpenOptions::new().write(true).create_new(true).open(path).unwrap();
}
mod family {
    #[test] fn minimum() { super::witness("minimum"); }
    #[test] fn new_case() { super::witness("new_case"); }
    mod nested { #[test] fn new_case() { super::super::witness("nested_new_case"); } }
    #[cfg(not(feature="default"))] #[test] fn native_only() { super::witness("native_only"); }
}
#[test] fn outside_contract() {
    assert!(cfg!(feature="default"), "native supplement must retain its registered module contract");
    witness("outside_contract");
}
#[cfg(feature="default")] #[test] fn original_default() { witness("original_default"); }
#[cfg(feature="test_tier_full")] #[test] fn original_full() {
    witness("original_full");
    assert!(std::env::var_os("FULL_PREFIX_FAIL").is_none());
}
'''
            config, _ = self.prepare_target_workspace(root, source, worker=True)
            package = root / 'codec/Cargo.toml'
            package.write_text(package.read_text() + 'test_tier_full=["test_tier_required"]\n')
            subprocess.run(['git', 'add', 'codec/Cargo.toml'], cwd=root, check=True)
            subprocess.run(['git', '-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid',
                            'commit', '-qm', 'full feature fixture'], cwd=root, check=True, stdout=subprocess.PIPE)
            sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=root, text=True).strip()
            target = FastTargetInventory().target(target_kind='lib', target_name='oasis7_viewer_codec',
                cases=['family::minimum'], case_prefixes=['family::'])
            selected = FastTargetInventory().selection([target], full=True) | dict(
                ordinary_case_prefix_contract_version=1, test_policy_changed=True,
                architecture=dict(source=sha, tested=sha))
            with patch.object(artifacts, 'ROOT', root), patch.object(artifacts, 'CONFIG', config), \
                 patch.object(artifacts, 'required_packages', return_value=['oasis7_viewer_codec']), \
                 patch.dict(os.environ, SOURCE_SHA=sha):
                bundle, consumer = root / 'producer', root / 'consumer'
                artifacts.build(bundle, 'ordinary', plan=selected)
                manifest = json.loads((bundle / 'manifest.json').read_text())
                original = next(name for name, entry in manifest['binaries'].items() if entry['variant'] == 'required')
                supplement = next(name for name, entry in manifest['binaries'].items()
                                  if entry['variant'] == 'required-full-fast-0')
                self.assertEqual(len(manifest['binaries']), 2)
                self.assertEqual({(entry['package'], tuple(entry['target_kind']), entry['target'])
                                  for entry in manifest['binaries'].values()},
                                 {('oasis7_viewer_codec', ('lib',), 'oasis7_viewer_codec')})
                self.assertIn('original_full', manifest['binaries'][original]['tests'])
                self.assertIn('outside_contract', manifest['binaries'][supplement]['tests'])
                archive_path = root / 'ordinary.tar.gz'
                artifacts.pack(bundle, archive_path, suite='ordinary', plan=selected)
                with tarfile.open(archive_path) as archive:
                    archive.extractall(consumer, filter='data')
                expected = {'original-' + case for case in (
                    'minimum', 'new_case', 'nested_new_case', 'outside_contract', 'original_default', 'original_full')}
                expected |= {'supplement-' + case for case in ('minimum', 'new_case', 'nested_new_case', 'native_only')}
                for fail in (False, True):
                    witnesses = root / ('failed-witnesses' if fail else 'witnesses')
                    witnesses.mkdir()
                    results = root / ('failed-results.jsonl' if fail else 'results.jsonl')
                    environment = dict(FULL_PREFIX_WITNESS=str(witnesses))
                    if fail:
                        environment['FULL_PREFIX_FAIL'] = '1'
                    with self.subTest(fail=fail), patch.dict(os.environ, environment):
                        if fail:
                            with self.assertRaisesRegex(RuntimeError, 'ordinary failed'):
                                artifacts.execute(consumer, 'ordinary', results, plan=selected)
                        else:
                            artifacts.execute(consumer, 'ordinary', results, plan=selected)
                    records = {record['test_name']: record for record in map(json.loads, results.read_text().splitlines())}
                    self.assertEqual({name: record['expected_count'] for name, record in records.items()},
                                     {original: 6, supplement: 4})
                    self.assertEqual(records[original]['passed'], not fail)
                    self.assertTrue(records[supplement]['passed'])
                    self.assertEqual({path.name for path in witnesses.iterdir()}, expected)
                for damage in ('wrong-index', 'missing-supplement', 'missing-original', 'missing-minimum'):
                    changed = copy.deepcopy(manifest)
                    if damage == 'wrong-index':
                        changed['binaries'][supplement]['variant'] = 'required-full-fast-1'
                    elif damage == 'missing-supplement':
                        del changed['binaries'][supplement]
                    elif damage == 'missing-original':
                        del changed['binaries'][original]
                    else:
                        changed['binaries'][supplement]['tests'].remove('family::minimum')
                    with self.subTest(damage=damage), self.assertRaises(ValueError):
                        artifacts.validate_ordinary_selection(changed)

    def test_real_full_bundle_runs_default_and_no_default_variants_of_same_lib(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            config, sha = self.prepare_target_workspace(root,
                '#[test] fn common() {}\n'
                '#[cfg(feature="default")] #[test] fn original_default() {}\n'
                '#[cfg(not(feature="default"))] #[test] fn fast_only() {}\n'
                '#[cfg(not(feature="default"))] #[test] fn newly_added() {}\n', worker=True)
            target = FastTargetInventory().target(target_kind='lib', target_name='oasis7_viewer_codec', cases=['fast_only'])
            selected = FastTargetInventory().selection([target], full=True)
            selected.update(ordinary_artifact_partition_version=1,
                            ordinary_partitions=list(artifacts.ORDINARY_ARTIFACT_PARTITIONS))
            selected['architecture'] = dict(source=sha, tested=sha)
            # Restrict only the old package inventory to this real tiny workspace;
            # build, Cargo feature resolution, pack, download checks and run stay real.
            with patch.object(artifacts, 'ROOT', root), patch.object(artifacts, 'CONFIG', config), \
                 patch.object(artifacts, 'required_packages', return_value=['oasis7_viewer_codec']), \
                 patch.dict(os.environ, SOURCE_SHA=sha):
                bundle, consumer = root / 'producer', root / 'consumer'
                artifacts.build(bundle, 'ordinary', plan=selected)
                manifest = json.loads((bundle / 'manifest.json').read_text())
                if sys.platform == 'linux' and hasattr(artifacts, 'RUNTIME_WORKER_VARIANT'):
                    companion = manifest['worker_companion']
                    self.assertEqual(companion['package'], 'oasis7_wasm_executor')
                    self.assertEqual(companion['target'], 'oasis7-wasm-worker')
                    self.assertEqual(companion['requested_features'], ['wasmtime'])
                    self.assertTrue((bundle / companion['path']).is_file())
                self.assertEqual(len(manifest['binaries']), 2)
                self.assertEqual({entry['target'] for entry in manifest['binaries'].values()}, {'oasis7_viewer_codec'})
                self.assertEqual(sorted('default' in entry['features'] for entry in manifest['binaries'].values()), [False, True])
                archive_path = root / 'ordinary.tar.gz'
                artifacts.pack(bundle, archive_path, suite='ordinary', plan=selected)
                with tarfile.open(archive_path) as archive:
                    archive.extractall(consumer, filter='data')
                for partition in ('component-libs', None):
                    results = root / f'results-{partition}.jsonl'
                    artifacts.execute(consumer, 'ordinary', results, plan=selected, ordinary_partition=partition)
                    records = [json.loads(line) for line in results.read_text().splitlines()]
                    self.assertEqual(sorted(record['expected_count'] for record in records), [2, 3])
                    self.assertTrue(all(record['passed'] for record in records))
                original = json.loads((consumer / 'manifest.json').read_text())
                for logical in manifest['binaries']:
                    altered = copy.deepcopy(original)
                    altered['included_binaries'].remove(logical)
                    (consumer / 'manifest.json').write_text(json.dumps(altered))
                    with self.subTest(missing=logical), self.assertRaisesRegex(ValueError, 'executable closure'):
                        artifacts.load(consumer, suite='ordinary', plan=selected)
                (consumer / 'manifest.json').write_text(json.dumps(original))
                for logical, entry in manifest['binaries'].items():
                    path = consumer / entry['path']
                    data = path.read_bytes()
                    path.unlink()
                    try:
                        with self.subTest(missing_file=logical), self.assertRaisesRegex(ValueError, 'corrupt executable'):
                            artifacts.load(consumer, suite='ordinary', plan=selected)
                    finally:
                        path.write_bytes(data)
                        path.chmod(0o755)


for _cls_name in ("Coverage", "FormalBuildComponents", "BuildDiagnostics", "ParallelFormalExecution", "UnhashedLibraryCache", "WorkspaceInputPaths", "Process"):
    setattr(_base, _cls_name, globals()[_cls_name])


if __name__ == "__main__":
    unittest.main()
