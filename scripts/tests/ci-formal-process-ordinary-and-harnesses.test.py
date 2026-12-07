#!/usr/bin/env python3
"""Ordinary case prefixes and support handoff selection regressions split from ci-formal-process.test.py."""
import copy
import importlib.util
import json
import os
from pathlib import Path
import re
import subprocess
import tarfile
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(HERE))


def module(name):
    spec = importlib.util.spec_from_file_location(name.replace('-', '_'), HERE / (name + '.py'))
    result = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(result)
    return result


artifacts = module('ci-test-artifacts')
from ci_process_runner import run


def compile_rust_fixture(source, executable, *, test=False, env=None):
    environment = os.environ if env is None else env
    command = ['rustc', *(['--test'] if test else []), str(source), '-o', str(executable)]
    linker = None
    if sys.platform == 'linux':
        version = subprocess.check_output(['rustc', '-vV'], text=True, env=environment)
        host = next(line[6:] for line in version.splitlines() if line.startswith('host: '))
        linker = environment.get('CARGO_TARGET_' + host.upper().replace('-', '_') + '_LINKER')
        if linker:
            # Direct rustc invocations do not read Cargo's target linker setting.
            command += ['-C', 'linker=' + linker]
    subprocess.run(command, check=True, env=environment)
    if linker and Path(linker).name == 'oasis7-mold-gcc':
        comment = subprocess.check_output(
            ['readelf', '-p', '.comment', str(executable)], text=True, env=environment)
        if not re.search(r'\bmold 3\.0\.0(?:\s|$)', comment):
            raise AssertionError('native Rust fixture was not linked by the pinned mold')


def fast_execution_selection(packages=('oasis7_viewer_codec',), suites=()):
    return dict(fast_plan_version=1, execution_profile='pr-fast', scope='targeted',
                groups=['baseline', 'oasis7_required'] + (['formal_process'] if suites else []),
                oasis7_required_packages=list(packages),
                oasis7_required_wasm_packages=[p for p in packages if p in artifacts.PORTABLE_REQUIRED_PACKAGES],
                formal_suites=list(suites), test_policy_changed=False,
                architecture=dict(source='source', tested='tested'))


def risk_target_selection():
    target = dict(package='oasis7_viewer_codec', target_kind='test', target_name='scale',
                  default_features=True, features=['test_tier_full'], cases=['full_scale'])
    return fast_execution_selection(('oasis7_viewer_codec',)) | dict(
        risk_test_inventory_version=1, ordinary_risk_targets=[target])


def fast_target(**changes):
    return dict(package='oasis7_viewer_codec', target_kind='test', target_name='pr_fast',
                default_features=False, features=['test_tier_required'], cases=['required::round_trip']) | changes


def fast_target_selection(targets=None, full=False):
    selected = fast_execution_selection(('oasis7_viewer_codec', 'oasis7_runtime'))
    key = 'ordinary_full_fast_targets' if full else 'ordinary_fast_targets'
    selected['full_fast_test_inventory_version' if full else 'fast_test_inventory_version'] = 1
    selected[key] = [fast_target()] if targets is None else targets
    if full:
        selected.update(execution_profile='periodic-full', scope='explicit-full')
    return selected


def fast_target_binary(target=None, variant='required-fast-0'):
    target = target or fast_target()
    return dict(ordinary=True, test=True, package=target['package'], target=target['target_name'],
                target_kind=[target['target_kind']], default_features=target['default_features'],
                requested_features=target['features'], features=target['features'],
                tests=target['cases'] + ['new_regression'], ignored_tests=[], variant=variant)


def inline_execution_selection(checks=None):
    return fast_target_selection() | {
        'fast_execution_version': 1, 'ordinary_execution': 'inline',
        'rust_baseline_checks': [] if checks is None else checks,
    }


class OrdinaryCasePrefixes(unittest.TestCase):
    def selection(self, *, full=False):
        target = fast_target(cases=['required::round_trip'],
                             case_prefixes=['required::', 'recovery::'])
        return fast_target_selection([target], full=full) | {
            'ordinary_case_prefix_contract_version': 1,
        }

    def manifest(self, *, full=False):
        selected = self.selection(full=full)
        target = selected['ordinary_full_fast_targets' if full else 'ordinary_fast_targets'][0]
        binary = fast_target_binary(target, 'required-full-fast-0' if full else 'required-fast-0')
        binary['tests'] = ['required::round_trip', 'required::new_regression', 'required::nested::reject',
                           'recovery::resume', 'required_neighbor::unrelated', 'outside::unrelated',
                           'required::ignored_child']
        binary['ignored_tests'] = ['required::ignored_child']
        return dict(scope='ordinary', execution_plan=selected, binaries={'fixture': binary})

    def test_prefixes_require_the_versioned_complete_schema(self):
        valid = self.selection()
        self.assertEqual(artifacts.required_native_commands(valid),
                         artifacts.required_native_commands(fast_target_selection()))
        for value in (None, True, 0, 2, '1'):
            invalid = copy.deepcopy(valid)
            if value is None:
                del invalid['ordinary_case_prefix_contract_version']
            else:
                invalid['ordinary_case_prefix_contract_version'] = value
            with self.subTest(capability=value), self.assertRaises(ValueError):
                artifacts.build_variants('ordinary', invalid)
        for prefixes in ([], '', [''], ['required'], ['required:'], ['required::::'],
                         ['required::*'], ['1required::'], ['required::\n'], ['required::', 'required::'],
                         ['required::', None], ['outside::']):
            invalid = copy.deepcopy(valid)
            invalid['ordinary_fast_targets'][0]['case_prefixes'] = prefixes
            with self.subTest(prefixes=prefixes), self.assertRaises(ValueError):
                artifacts.build_variants('ordinary', invalid)
        invalid = copy.deepcopy(valid)
        invalid['ordinary_fast_targets'][0]['unknown_selector'] = ['required::']
        with self.assertRaisesRegex(ValueError, 'target identity'):
            artifacts.build_variants('ordinary', invalid)
        risk = risk_target_selection() | {'ordinary_case_prefix_contract_version': 1}
        risk['ordinary_risk_targets'][0].update(cases=['scale::one'], case_prefixes=['scale::'])
        with self.assertRaisesRegex(ValueError, 'case prefixes'):
            artifacts.ordinary_risk_targets(risk)

    def test_actual_inventory_includes_new_and_nested_cases_but_not_neighbor_modules(self):
        manifest = self.manifest()
        artifacts.validate_ordinary_selection(manifest)
        self.assertEqual(artifacts.ordinary_entries(manifest), [dict(binary='fixture', batch=True,
                         skip_exact=['outside::unrelated', 'required_neighbor::unrelated'])])
        for mode in ('missing-minimum', 'ignored-minimum', 'empty-prefix', 'ignored-prefix', 'all-empty'):
            changed = copy.deepcopy(manifest)
            binary = changed['binaries']['fixture']
            if mode == 'missing-minimum':
                binary['tests'].remove('required::round_trip')
            elif mode == 'ignored-minimum':
                binary['ignored_tests'].append('required::round_trip')
            elif mode == 'empty-prefix':
                binary['tests'].remove('recovery::resume')
            elif mode == 'ignored-prefix':
                binary['ignored_tests'].append('recovery::resume')
            else:
                binary['tests'] = []
            with self.subTest(mode=mode), self.assertRaises(ValueError):
                artifacts.validate_ordinary_selection(changed)
            with self.subTest(mode=mode, execution=True), self.assertRaises(ValueError):
                artifacts.ordinary_entries(changed)

    def test_full_supplement_prefixes_cannot_filter_original_or_other_variants(self):
        manifest = self.manifest(full=True)
        target = manifest['execution_plan']['ordinary_full_fast_targets'][0]
        artifacts.validate_target_inventory([target], [manifest['binaries']['fixture']])
        manifest['binaries']['original'] = dict(manifest['binaries']['fixture'], variant='required')
        manifest['binaries']['other-variant'] = dict(manifest['binaries']['fixture'], variant='required-full-fast-1')
        for profile in ('periodic-full', 'candidate-full'):
            manifest['execution_plan']['execution_profile'] = profile
            with self.subTest(profile=profile), patch.object(artifacts, 'snapshot_regressions', return_value=()):
                self.assertEqual(artifacts.ordinary_entries(manifest), [dict(binary='fixture', batch=True,
                    skip_exact=['outside::unrelated', 'required_neighbor::unrelated']),
                    dict(binary='original', batch=True), dict(binary='other-variant', batch=True)])
        for changes in ({'scope': 'full'}, {'test_policy_changed': True}):
            manifest = self.manifest()
            manifest['execution_plan'].update(changes)
            with self.subTest(fallback=changes), patch.object(artifacts, 'snapshot_regressions', return_value=()):
                self.assertEqual(artifacts.ordinary_entries(manifest), [dict(binary='fixture', batch=True)])

    def test_generated_chain_library_names_preserve_deferred_formal_cases(self):
        target = fast_target(package='oasis7_chain_runtime', target_kind='lib',
            target_name='oasis7_chain_runtime', cases=['header::required'], case_prefixes=['header::'])
        selected = fast_execution_selection(('oasis7_chain_runtime',)) | dict(
            ordinary_case_prefix_contract_version=1, fast_test_inventory_version=1, ordinary_fast_targets=[target],
            formal_full_profiles_only_version=1, formal_shards=[],
            formal_deferred_ordinary_cases={'runtime-tests': ['header::four_node']})
        binary = fast_target_binary(target)
        binary['tests'] = ['header::required', 'header::four_node', 'header::four_node_neighbor', 'outside::unrelated']
        manifest = dict(scope='ordinary', execution_plan=selected, binaries={'generated': binary})
        artifacts.validate_ordinary_selection(manifest)
        expected = [dict(binary='generated', batch=True,
                         skip=['header::four_node'], skip_exact=['outside::unrelated'])]
        self.assertEqual(artifacts.ordinary_entries(manifest), expected)
        materialized = copy.deepcopy(manifest)
        contract = dict(version=1, mode='artifact-v1', supports_universal_v2=False,
                        candidate_container_eligible=True, artifact_partitions=[], partitions=['all'],
                        logical_harness_aliases={}, selected_packages=selected['oasis7_required_packages'],
                        required_wasm_packages=selected['oasis7_required_wasm_packages'],
                        required_host_docker_wasm_fixtures=[], delegated_clippy=[],
                        deferred_cases={'runtime-tests': ['header::four_node']})
        materialized['execution_plan']['ordinary_execution_contract'] = contract
        self.assertEqual(artifacts.ordinary_entries(materialized), expected)
        del materialized['execution_plan']['formal_deferred_ordinary_cases']
        self.assertEqual(artifacts.ordinary_entries(materialized), expected)
        materialized['execution_plan']['formal_deferred_ordinary_cases'] = {}
        with self.assertRaisesRegex(ValueError, 'deferred_cases conflicts'):
            artifacts.ordinary_entries(materialized)
        for changes in ({'package': 'oasis7'}, {'target_kind': ['test']}, {'target': 'different'}):
            wrong = copy.deepcopy(manifest)
            wrong['binaries']['generated'].update(changes)
            with self.subTest(identity=changes):
                self.assertEqual(artifacts.ordinary_entries(wrong), [dict(binary='generated', batch=True)])
                with self.assertRaises(ValueError):
                    artifacts.validate_ordinary_selection(wrong)
        minimum = copy.deepcopy(manifest)
        minimum['execution_plan']['ordinary_fast_targets'][0]['cases'].append('header::four_node')
        with self.assertRaisesRegex(ValueError, 'minimum case inventory'):
            artifacts.ordinary_entries(minimum)
        full = copy.deepcopy(manifest)
        full['execution_plan'] = fast_target_selection([target], full=True) | dict(
            ordinary_case_prefix_contract_version=1, formal_full_profiles_only_version=1,
            formal_suites=list(artifacts.SHARDS), formal_shards=list(artifacts.SHARDS),
            formal_deferred_ordinary_cases={}, groups=['baseline', 'oasis7_required', 'formal_process'])
        full['binaries']['generated']['variant'] = 'required'
        with patch.object(artifacts, 'snapshot_regressions', return_value=()):
            self.assertEqual(artifacts.ordinary_entries(full), [dict(binary='generated', batch=True)])

    def test_real_prefix_execution_and_full_keep_their_exclusive_case_coverage(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source, executable = root / 'fixture.rs', root / 'fixture'
            source.write_text('''
mod required {
    #[test] fn keep() {}
    #[test] fn heavy() {}
}
mod outside {
    #[test] fn unrelated() { assert!(std::env::var_os("PREFIX_EXCLUSIVE_FULL").is_some()); }
    #[test] fn heavy() { assert!(std::env::var_os("PREFIX_EXCLUSIVE_FULL").is_some()); }
}
''')
            compile_rust_fixture(source, executable, test=True)
            for full in (False, True):
                target = fast_target(package='oasis7_chain_runtime', target_kind='lib',
                    target_name='oasis7_chain_runtime', cases=['required::keep'], case_prefixes=['required::'])
                selected = fast_target_selection([target], full=full) | {
                    'ordinary_case_prefix_contract_version': 1,
                    'oasis7_required_packages': ['oasis7_chain_runtime'],
                    'oasis7_required_wasm_packages': [],
                }
                binary = fast_target_binary(target, 'required' if full else 'required-fast-0')
                binary.update(path=executable.name, cwd='.', tests=artifacts.inventory(executable), ignored_tests=[])
                manifest = dict(scope='ordinary', execution_plan=selected, binaries={'generated': binary})
                environment = dict(os.environ)
                if full:
                    environment['PREFIX_EXCLUSIVE_FULL'] = '1'
                results = root / ('full.jsonl' if full else 'fast.jsonl')
                with self.subTest(full=full), patch.object(artifacts, 'ROOT', root), \
                     patch.object(artifacts, 'load', return_value=(manifest, environment)), \
                     patch.object(artifacts, 'snapshot_regressions', return_value=()), \
                     patch.object(artifacts, 'ORDINARY_EXCLUSIVE_RUNTIME_CASES',
                                  frozenset(('required::heavy', 'outside::heavy'))):
                    entries = artifacts.expand_ordinary_batches(artifacts.ordinary_entries(manifest), manifest['binaries'])
                    self.assertEqual(artifacts.expand_ordinary_batches(entries, manifest['binaries']), entries)
                    artifacts.execute(root, 'ordinary', results, plan=selected)
                records = [json.loads(line) for line in results.read_text().splitlines()]
                self.assertTrue(all(record['passed'] for record in records))
                self.assertEqual(sum(record['expected_count'] for record in records), 4 if full else 2)
                self.assertEqual({record['test_name'] for record in records},
                    {'generated', 'required::heavy', 'outside::heavy'} if full else {'generated', 'required::heavy'})

    def test_real_libtest_execution_failure_zero_match_and_cancellation_are_not_green(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source, binary = root / 'fixture.rs', root / 'fixture'
            source.write_text('''
mod required {
    #[test] fn round_trip() { assert!(std::env::var_os("PREFIX_FAIL").is_none()); }
    #[test] fn new_regression() {}
    mod nested { #[test] fn reject() {} }
    #[test] #[ignore] fn ignored_child() { panic!("ignored child must remain ignored"); }
}
mod recovery { #[test] fn resume() {} }
mod required_neighbor { #[test] fn unrelated() { assert!(std::env::var_os("PREFIX_FULL").is_some()); } }
mod outside { #[test] fn unrelated() { assert!(std::env::var_os("PREFIX_FULL").is_some()); } }
''')
            compile_rust_fixture(source, binary, test=True)
            manifest = self.manifest()
            entry = manifest['binaries']['fixture']
            entry.update(path='fixture', cwd='.', tests=artifacts.inventory(binary),
                         ignored_tests=artifacts.inventory(binary, True))
            selected = manifest['execution_plan']
            artifacts.validate_ordinary_selection(manifest)
            for mode in ('success', 'failure', 'cancelled', 'full', 'zero-match'):
                results = root / (mode + '.jsonl')
                environment = dict(os.environ)
                current = copy.deepcopy(manifest)
                if mode == 'failure':
                    environment['PREFIX_FAIL'] = '1'
                if mode == 'full':
                    environment['PREFIX_FULL'] = '1'
                    current['execution_plan'] = self.selection(full=True)
                    current['binaries']['fixture']['variant'] = 'required'
                if mode == 'zero-match':
                    source.write_text('')
                    compile_rust_fixture(source, binary, test=True)
                cancellation = threading.Event()
                if mode == 'cancelled':
                    cancellation.set()
                def observed_run(*args, **kwargs):
                    return run(*args, **kwargs, cancellation_event=cancellation)
                with self.subTest(mode=mode), patch.object(artifacts, 'ROOT', root), \
                     patch.object(artifacts, 'load', return_value=(current, environment)), \
                     patch.object(artifacts, 'snapshot_regressions', return_value=()), \
                     patch('ci_process_runner.run', side_effect=observed_run):
                    if mode in ('success', 'full'):
                        artifacts.execute(root, 'ordinary', results, plan=current['execution_plan'])
                    elif mode == 'cancelled':
                        with self.assertRaisesRegex(InterruptedError, 'cancelled before starting child'):
                            artifacts.execute(root, 'ordinary', results, plan=selected)
                    else:
                        with self.assertRaisesRegex(RuntimeError, 'ordinary failed'):
                            artifacts.execute(root, 'ordinary', results, plan=selected)
                if mode == 'cancelled':
                    self.assertFalse(results.exists(), 'cancellation must not produce a success receipt')
                    continue
                record = json.loads(results.read_text().splitlines()[0])
                self.assertEqual(record['expected_count'], 6 if mode == 'full' else 4)
                self.assertEqual(record['passed'], mode in ('success', 'full'))


class SupportHandoffSelection(unittest.TestCase):
    def selection(self):
        owner = 'oasis7_game_client'
        return inline_execution_selection() | {
            'groups': ['baseline', 'rust_baseline', 'oasis7_required'],
            'ordinary_clippy_group': 'rust_baseline',
            'ordinary_support_contract_version': 1,
            'ordinary_support_handoffs': [owner],
            'ordinary_support_deferred': ['oasis7_agent_harness', 'oasis7_model_provider'],
            'oasis7_required_packages': [owner],
            'workspace_support_profiles': [],
            'ordinary_fast_targets': [fast_target(
                package=owner, target_kind='lib', target_name=owner, default_features=True, features=[]),
                fast_target(package=owner, target_name='dev_test_cli',
                            default_features=True, features=[])]}

    def test_every_original_support_clippy_survives_without_duplicate_owner_lint(self):
        selected = self.selection()
        self.assertEqual(artifacts.required_native_commands(selected), [
            ['-p', 'oasis7_agent_harness', '--all-targets'],
            ['-p', 'oasis7_game_client', '--all-targets'],
            ['-p', 'oasis7_model_provider', '--all-targets']])
        # Tests retain precise targets; all-targets is a lint obligation only.
        variants = artifacts.build_variants('ordinary', selected)
        self.assertEqual(len(variants), 1)
        self.assertIn('--lib', variants[0][1])
        self.assertIn('dev_test_cli', variants[0][1])
        self.assertNotIn('--all-targets', variants[0][1])

    def test_handoff_requires_complete_same_default_library_and_unique_baseline_owner(self):
        for field, value in (
            ('ordinary_support_contract_version', True),
            ('ordinary_support_contract_version', 2),
            ('ordinary_support_handoffs', []),
            ('ordinary_support_handoffs', ['oasis7_model_provider']),
            ('ordinary_support_deferred', ['oasis7_game_client']),
            ('ordinary_clippy_group', 'oasis7_required'),
            ('workspace_support_profiles', ['oasis7_model_provider']),
            ('ordinary_execution', 'artifact'),
        ):
            with self.subTest(field=field, value=value), self.assertRaises(ValueError):
                artifacts.required_native_commands(self.selection() | {field: value})
        for changes in ({'default_features': False}, {'features': ['new-feature']},
                        {'target_kind': 'test'}):
            selected = self.selection()
            selected['ordinary_fast_targets'][0].update(changes)
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                artifacts.required_native_commands(selected)
        for field in ('ordinary_support_contract_version', 'ordinary_support_deferred'):
            selected = self.selection()
            del selected[field]
            with self.subTest(missing=field), self.assertRaises(ValueError):
                artifacts.required_native_commands(selected)


class OrdinaryBootstrapCpuIsolation(unittest.TestCase):
    def test_actual_four_live_bootstrap_rotation_owns_the_inline_cpu_budget(self):
        case = (
            'execution_bridge_real_tests::real_execution_bridge::driver::bft_execution::v2::'
            'formal_read::tests::header_certificate_v3_tests::node_execution_tests::'
            'node_network_tests::membership_cases::rotation_cases::bootstrap_rotation_live_cases::'
            'wire3_four_live_bootstrap_nodes_install_new_key_and_require_its_quorum_vote'
        )
        fixtures = module('tests/ci-formal-process.test')
        selected = fixtures.InlineExecutionSelection().selection()
        manifest = fixtures.complete_partition_manifest(selected)
        self.assertEqual(artifacts._PRIMARY_RUNTIME_PACKAGE, 'oasis7_chain_runtime')
        binary = manifest['binaries']['runtime-tests']
        binary['tests'] = ['budgeted_original_retry', 'budgeted_seventeen_cycles', case]
        binary['ignored_tests'] = []
        entries = artifacts.expand_ordinary_batches(
            artifacts.ordinary_entries(manifest), manifest['binaries'])
        exclusive = [entry for entry in entries if entry.get('exclusive')]
        self.assertEqual([entry['name'] for entry in exclusive], [case])
        residual = next(entry for entry in entries
                        if entry['binary'] == 'runtime-tests' and entry.get('batch'))
        self.assertEqual(residual['skip_exact'], [case])
        self.assertEqual(residual['count'], 2)
        active, called = set(), []
        lock = threading.Lock()

        def invoke(command, cwd, env, suite, name, results, expected_count=None, **kwargs):
            with lock:
                if name == case:
                    self.assertFalse(active)
                    self.assertEqual(env['RUST_TEST_THREADS'], '1')
                    self.assertEqual(command[1:], ['--exact', case, '--test-threads=1'])
                    self.assertEqual(expected_count, 1)
                elif name == 'runtime-tests':
                    self.assertEqual(command[1:], ['--exact', '--skip', case])
                    self.assertEqual(expected_count, 2)
                self.assertNotIn(case, active)
                active.add(name)
                called.append(name)
            try:
                time.sleep(0.01)
                return fixtures.parallel_native_receipt(suite, name, results, expected_count)
            finally:
                with lock:
                    active.remove(name)

        with tempfile.TemporaryDirectory() as temporary, \
             patch.object(artifacts, 'load', return_value=(manifest, {})), \
             patch.object(artifacts, 'native_cpu_budget', return_value=4), \
             patch('ci_process_runner.run', side_effect=invoke):
            artifacts.execute(Path(temporary), 'ordinary', Path(temporary) / 'result', plan=selected)
        self.assertEqual(called.count(case), 1)
        self.assertEqual(called.count('runtime-tests'), 1)


class OrdinaryUnitProfileTests(unittest.TestCase):
    def test_unit_observation_is_bounded_and_not_deep_timing(self):
        with tempfile.TemporaryDirectory() as temporary:
            base = Path(temporary)
            root, temp = base / 'checkout', base / 'runner'
            (root / 'target/debug/deps').mkdir(parents=True)
            temp.mkdir()
            file = root / 'target/debug/deps/libcore-0123456789abcdef.rlib'
            file.write_bytes(b'unit')
            event = {'reason': 'compiler-artifact', 'package_id': 'path+file:///private#core@1.0.0',
                     'manifest_path': str(root / 'crates/core/Cargo.toml'),
                     'target': {'name': 'core', 'kind': ['lib'], 'crate_types': ['lib']},
                     'profile': {'test': False, 'opt_level': '0'}, 'features': ['schema'],
                     'fresh': False, 'filenames': [str(file)]}
            with patch.dict(os.environ, {'RUNNER_TEMP': str(temp)}):
                observer = artifacts.UnitProfile.open(root, temp / 'profile', {}, None)
                self.assertIsNotNone(observer)
                observer.begin('required', ['cargo', 'test'])
                observer.observe(event)
                observer.end(0)
                observer.begin('warmup', ['cargo', 'test'], warmup=True)
                observer.observe(dict(event, features=[], fresh=True))
                observer.end(0)
                observer.close(True)
            raw = (temp / 'profile/units.jsonl').read_text()
            self.assertNotIn('/private', raw)
            self.assertNotIn(str(root), raw)
            records = [json.loads(line) for line in raw.splitlines()]
            units = [row for row in records if row.get('event') == 'unit']
            self.assertEqual(len(units), 2)
            self.assertEqual(units[0]['fingerprint'], '0123456789abcdef')
            self.assertEqual(units[0]['artifact_bytes'], 4)
            self.assertIsNone(units[0]['duration_ms'])
            self.assertTrue(records[-1]['complete'])


    def test_target_identity_uses_observed_layout_and_rejects_conflicts(self):
        with tempfile.TemporaryDirectory() as temporary:
            base = Path(temporary)
            root, temp = base / 'checkout', base / 'runner'
            temp.mkdir()
            paths = [root / 'target/debug/deps/libcore-0123456789abcdef.rlib',
                     root / 'target/wasm32-unknown-unknown/debug/deps/libcore-abcdef0123456789.rlib',
                     root / 'other/debug/deps/libcore-0123456789abcdef.rlib']
            for file in paths:
                file.parent.mkdir(parents=True, exist_ok=True)
                file.write_bytes(b'unit')
            alias = paths[0].with_name('alias.rlib')
            alias.symlink_to(paths[0])
            host = 'x86_64-unknown-linux-gnu'
            env = {'PATH': '/trusted/bin', 'RUSTUP_TOOLCHAIN': '1.96.0'}
            with patch.dict(os.environ, {'RUNNER_TEMP': str(temp)}):
                observer = artifacts.UnitProfile.open(root, temp / 'profile', {}, None)
                try:
                    with patch.object(artifacts.shutil, 'which', return_value='/trusted/bin/rustc'), \
                            patch.object(artifacts.subprocess, 'run') as probe:
                        probe.return_value.stdout = 'rustc 1.96.0\nhost: ' + host + '\n'
                        observer.begin('native', ['cargo', 'test'], env=env)
                        self.assertEqual(observer.artifact_target_identity([str(paths[0])], ['lib']),
                                         ('host', host, 'path_inferred'))
                        observer.end(0)
                        observer.begin('cross', ['cargo', 'test', '--target=wasm32-unknown-unknown'], env=env)
                        self.assertEqual(observer.artifact_target_identity([str(paths[1])], ['lib']),
                                         ('target', 'wasm32-unknown-unknown', 'path_inferred'))
                        self.assertEqual(observer.artifact_target_identity([str(paths[0])], ['proc-macro']),
                                         ('host', host, 'path_inferred'))
                        for files in ([paths[0], paths[1]], [paths[2]], [alias]):
                            self.assertEqual(observer.artifact_target_identity(list(map(str, files)), ['lib']),
                                             ('unknown', None, 'partial'))
                        self.assertEqual(observer.artifact_target_identity([str(paths[1])], ['proc-macro']),
                                         ('host', None, 'partial'))
                        observer.end(0)
                        observer.begin('override', ['cargo', 'test'], env=dict(env, RUSTC='/unverified'))
                        self.assertEqual(observer.artifact_target_identity([str(paths[0])], ['lib']),
                                         ('unknown', None, 'partial'))
                        self.assertEqual(probe.call_count, 1)
                finally:
                    observer.close(True)

    def test_cargo_path_id_without_package_name_uses_manifest_not_target(self):
        with tempfile.TemporaryDirectory() as temporary:
            base = Path(temporary)
            root, temp = base / 'checkout', base / 'runner'
            manifest = root / 'crates/not_the_package_name/Cargo.toml'
            manifest.parent.mkdir(parents=True)
            manifest.write_text('[package]\nname = "real_package"\nversion = "0.1.0"\n')
            temp.mkdir()
            with patch.dict(os.environ, {'RUNNER_TEMP': str(temp)}):
                observer = artifacts.UnitProfile.open(root, temp / 'profile', {}, None)
                try:
                    identity = manifest.parent.as_uri().replace('file:', 'path+file:', 1) + '#0.1.0'
                    self.assertEqual(observer.package_label(identity, manifest), 'real_package@0.1.0')
                    self.assertIsNone(observer.package_label(identity.replace('#0.1.0', '#2.0.0'), manifest))
                    self.assertEqual(observer.package_label('registry+https://example.invalid/#dep@1.2.3', manifest),
                                     'dep@1.2.3')
                finally:
                    observer.close(True)

    def test_rejects_checkout_symlink_and_records_truncation(self):
        with tempfile.TemporaryDirectory() as temporary:
            base = Path(temporary)
            root, temp = base / 'checkout', base / 'runner'
            root.mkdir()
            temp.mkdir()
            (temp / 'link').symlink_to(root, target_is_directory=True)
            with patch.dict(os.environ, {'RUNNER_TEMP': str(temp)}):
                self.assertIsNone(artifacts.UnitProfile.open(root, root / 'profile', {}, None))
                self.assertIsNone(artifacts.UnitProfile.open(root, temp / 'link/profile', {}, None))
                observer = artifacts.UnitProfile.open(root, temp / 'profile', {}, None)
                self.assertIsNotNone(observer)
                observer.MAX_EVENTS = 1
                observer.begin('required', ['cargo', 'test'])
                observer.close(False)
            rows = [json.loads(line) for line in (temp / 'profile/units.jsonl').read_text().splitlines()]
            self.assertFalse(rows[-1]['complete'])
            self.assertGreater(rows[-1]['dropped'], 0)
            self.assertFalse(rows[-1]['build_success'])



class UnitTimingSampleTests(unittest.TestCase):
    def test_json_literal_only_and_invalid_graph(self):
        rows = [{'i': 0, 'name': 'sample', 'version': '0.1.0', 'mode': 'todo',
                 'target': '', 'start': 0.2, 'duration': 1.5, 'unlocked_units': [1]},
                {'i': 1, 'name': 'other', 'version': '0.1.0', 'mode': 'todo',
                 'target': '', 'start': 1.7, 'duration': 0.1}]
        raw = ('<script>\nconst UNIT_DATA = ' + json.dumps(rows) + ';\n'
               'throw new Error("not executed");\n</script>').encode()
        parsed = artifacts.UnitTimingSample.parse(raw)
        self.assertEqual(parsed[0]['duration_ms'], 1500)
        self.assertEqual(parsed[0]['unlocked_units'], [1])
        rows[0]['unlocked_units'] = [99]
        with self.assertRaises(ValueError):
            artifacts.UnitTimingSample.parse(('const UNIT_DATA = ' + json.dumps(rows) + ';').encode())

    def test_actual_stable_cargo_timings_are_read_once_per_invocation(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / 'checkout'
            out = Path(tmp) / 'diagnostics'
            (root / 'src').mkdir(parents=True)
            out.mkdir()
            (root / 'Cargo.toml').write_text(
                '[package]\nname = "sample"\nversion = "0.1.0"\nedition = "2021"\n')
            (root / 'src/lib.rs').write_text('pub fn sample() -> u32 { 1 }\n')
            env = dict(os.environ, CARGO_TARGET_DIR=str(root / 'target'))
            env.pop('RUSTC_WRAPPER', None)
            observer = artifacts.UnitTimingSample(root, out)
            try:
                observer.begin()
                subprocess.run(['cargo', 'build', '--offline', '--timings'],
                               cwd=root, env=env, check=True, capture_output=True)
                observer.end(1, 0)
                observer.begin()
                observer.end(2, 0)  # no new report; cannot reuse previous invocation
            finally:
                observer.close()
            rows = [json.loads(line) for line in (out / 'timings.jsonl').read_text().splitlines()]
            self.assertEqual(rows[0]['event'], 'timing_sample')
            self.assertTrue(any(row['name'] == 'sample' for row in rows[0]['units']))
            self.assertEqual(rows[1], {'event': 'timing_unknown', 'invocation': 2})
            self.assertEqual(rows[2]['samples'], 1)


class TemporaryFormalChainFixtureProbe(unittest.TestCase):
    """One-shot #8456 D2: actual Chain fixture consumers."""

    def test_chain_real_fixture_consumers_without_formal_feature(self):
        root = HERE.parent
        env = dict(os.environ, CARGO_NET_RETRY='0', CARGO_HTTP_TIMEOUT='20',
                   CARGO_TERM_COLOR='never')
        env.pop('RUSTC_WRAPPER', None)
        sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'],
                                      cwd=root, text=True).strip()
        with tempfile.TemporaryDirectory(prefix='o7-formal-fixture-source-') as temp:
            work = Path(temp) / 'checkout'
            subprocess.run(['git', 'worktree', 'add', '--detach', '--quiet',
                            str(work), sha], cwd=root, check=True, timeout=90)
            try:
                env['CARGO_TARGET_DIR'] = str(Path(temp) / 'target')
                def replace(path, old, new):
                    data = path.read_text()
                    self.assertEqual(data.count(old), 1, str(path))
                    path.write_text(data.replace(old, new))

                formal = work / 'crates/oasis7_formal_protocol'
                consensus = work / 'crates/oasis7_consensus'
                source_name = 'oasis7_formal_fixture_source_probe'
                support_name = 'oasis7_formal_fixture_support_probe'
                source = work / 'crates' / source_name
                support = work / 'crates' / support_name
                for package in (source, support):
                    (package / 'src').mkdir(parents=True)
                fixture = formal / 'src/controlled_authority/formal/test_fixtures.rs'
                incremental = fixture.with_name('test_fixtures_incremental.rs')
                original = fixture.read_text()
                extra = incremental.read_text()
                anchor = '#[path = "test_fixtures_incremental.rs"]\npub mod incremental;'
                self.assertEqual(original.count(anchor), 1)
                # Move both existing fixture bodies into a single item macro.
                # No persistent duplicate or cross-crate include; expansion resolves
                # crate paths in the receiving owner (unit-test or external crate).
                body = original.replace(anchor, 'pub mod incremental {\n' + extra + '\n}')
                self.assertNotIn(chr(36), body)
                (source / 'src/lib.rs').write_text(
                    '#[macro_export]\nmacro_rules! define_fixtures {\n'
                    '    () => {\n' + body + '\n    };\n}\n')
                fixture.write_text(source_name + '::define_fixtures!();\n')
                incremental.unlink()
                (source / 'Cargo.toml').write_text(
                    '[package]\nname = "' + source_name + '"\n'
                    'version = "0.1.0"\nedition = "2024"\npublish = false\n')
                (support / 'Cargo.toml').write_text(
                    '[package]\nname = "' + support_name + '"\n'
                    'version = "0.1.0"\nedition = "2024"\npublish = false\n'
                    '[dependencies]\n'
                    'oasis7_formal_protocol = { path = "../oasis7_formal_protocol" }\n'
                    'oasis7_proto = { path = "../oasis7_proto" }\n'
                    + source_name + ' = { path = "../' + source_name + '" }\n'
                    'blake3 = "1"\nhex = "0.4"\ned25519-dalek = "3"\nserde_json = "1"\n')
                (support / 'src/lib.rs').write_text(
                    'use oasis7_formal_protocol::{controlled_authority, incremental_execution, '
                    'incremental_history, incremental_state, native_environment};\n'
                    'pub mod fixtures {\n    ' + source_name + '::define_fixtures!();\n}\n')
                replace(work / 'Cargo.toml', '    "crates/oasis7_formal_protocol",\n',
                        '    "crates/oasis7_formal_protocol",\n'
                        '    "crates/' + source_name + '",\n'
                        '    "crates/' + support_name + '",\n')
                # A test-only module is not a production macro entry point.
                # This narrow experiment intentionally does not migrate other
                # consumers yet; it cannot be merged or used as whole-workspace proof.
                replace(formal / 'src/controlled_authority/formal/mod.rs',
                        '#[cfg(any(test, feature = "test-support"))]\npub mod test_fixtures;',
                        '#[cfg(test)]\npub mod test_fixtures;')
                replace(formal / 'Cargo.toml', '[dev-dependencies]\n',
                        '[dev-dependencies]\n'
                        + source_name + ' = { path = "../' + source_name + '" }\n')
                replace(consensus / 'Cargo.toml',
                        'oasis7_formal_protocol = { version = "0.1.0", path = "../oasis7_formal_protocol", features = ["test-support"] }',
                        support_name + ' = { path = "../' + support_name + '" }')
                for relative in ('src/tendermint_v3/tests.rs',
                                 'src/authority_commit_verifier_tests.rs'):
                    test = consensus / relative
                    replace(test, 'VerifiedFormalReadAnchorV1, test_fixtures as fixtures,',
                            'VerifiedFormalReadAnchorV1,')
                    replace(test, 'use oasis7_formal_protocol::{',
                            'use ' + support_name + '::fixtures;\nuse oasis7_formal_protocol::{')
                world = work / 'crates/oasis7_world_state'
                runtime = work / 'crates/oasis7_runtime'
                # Keep one original frozen binary resource. Its original digest
                # is still asserted by the existing World State compatibility test.
                resource = formal / 'tests/fixtures/runtime_history/gen.bin'
                (source / 'fixtures').mkdir()
                resource.rename(source / 'fixtures/gen.bin')
                with (source / 'src/lib.rs').open('a') as handle:
                    handle.write('\npub const FROZEN_GEN_RUNTIME_HISTORY_V1: &[u8; 492] = '
                                 'include_bytes!("../fixtures/gen.bin");\n')
                replace(formal / 'src/incremental_runtime_history_manifest.rs',
                        '#[cfg(any(test, feature = "test-support"))]\n'
                        'pub const FROZEN_GEN_RUNTIME_HISTORY_V1: &[u8; RUNTIME_HISTORY_MANIFEST_BYTES_V1] =\n'
                        '    include_bytes!("../tests/fixtures/runtime_history/gen.bin");',
                        '#[cfg(test)]\n'
                        'pub use ' + source_name + '::FROZEN_GEN_RUNTIME_HISTORY_V1;')
                with (support / 'src/lib.rs').open('a') as handle:
                    handle.write('\npub use ' + source_name + '::FROZEN_GEN_RUNTIME_HISTORY_V1;\n')
                replace(world / 'Cargo.toml',
                        'oasis7_formal_protocol = { path = "../oasis7_formal_protocol" }\n',
                        'oasis7_formal_protocol = { path = "../oasis7_formal_protocol" }\n'
                        + support_name + ' = { path = "../' + support_name + '", optional = true }\n')
                replace(world / 'Cargo.toml',
                        'test-support = ["oasis7_formal_protocol/test-support"]',
                        'test-support = ["dep:' + support_name + '"]')
                replace(world / 'Cargo.toml',
                        'oasis7_formal_protocol = { path = "../oasis7_formal_protocol", features = ["test-support"] }',
                        support_name + ' = { path = "../' + support_name + '" }')
                replace(runtime / 'Cargo.toml',
                        '[target.\'cfg(not(target_arch = "wasm32"))\'.dev-dependencies]\n',
                        '[target.\'cfg(not(target_arch = "wasm32"))\'.dev-dependencies]\n'
                        + support_name + ' = { path = "../' + support_name + '" }\n')
                test = world / 'src/incremental_domain_event_proof_fixtures.rs'
                replace(test,
                        '        formal::{\n            self,\n'
                        '            test_fixtures::{self as fixture, incremental},\n        },',
                        '        formal,')
                replace(test, 'use oasis7_formal_protocol::{',
                        'use ' + support_name + '::fixtures::{self as fixture, incremental};\n'
                        'use oasis7_formal_protocol::{')
                replace(world / 'src/incremental_runtime_history_manifest.rs',
                        'protocol::FROZEN_GEN_RUNTIME_HISTORY_V1',
                        support_name + '::FROZEN_GEN_RUNTIME_HISTORY_V1')
                test = runtime / 'src/world/incremental_agent_event_original_fact_tests.rs'
                replace(test,
                        '        formal::{\n            self,\n'
                        '            test_fixtures::{self as signing, incremental as fixture},\n        },',
                        '        formal,')
                replace(test, 'use oasis7_formal_protocol::{',
                        'use ' + support_name + '::fixtures::{self as signing, incremental as fixture};\n'
                        'use oasis7_formal_protocol::{')
                distfs = work / 'crates/oasis7_distfs'
                replace(distfs / 'Cargo.toml',
                        'oasis7_formal_protocol = { path = "../oasis7_formal_protocol", features = ["test-support"] }',
                        support_name + ' = { path = "../' + support_name + '" }')
                prefix = 'oasis7_formal_protocol::controlled_authority::formal::test_fixtures::'
                new_prefix = support_name + '::fixtures::'
                paths = subprocess.check_output(
                    ['git', 'grep', '-l', 'test_fixtures', '--', 'crates/oasis7_distfs'],
                    cwd=work, text=True).splitlines()
                self.assertEqual(len(paths), 13, paths)
                for relative in paths:
                    file = work / relative
                    text = file.read_text()
                    text = text.replace(prefix, new_prefix)
                    # Move actual grouped imports out of the production owner;
                    # keep all non-fixture members in their original use trees.
                    replacements = (
                        ('        test_fixtures::incremental::{core_objects, setup},\n', '',
                         'use ' + new_prefix + 'incremental::{core_objects, setup};\n'),
                        ('        VerifiedFormalReadAnchorV1, test_fixtures as fixtures, verify_formal_qualified,',
                         '        VerifiedFormalReadAnchorV1, verify_formal_qualified,',
                         'use ' + support_name + '::fixtures;\n'),
                        ('    test_fixtures::incremental as iws,\n', '',
                         'use ' + new_prefix + 'incremental as iws;\n'),
                        ('    test_fixtures::{h, initial},\n', '',
                         'use ' + new_prefix + '{h, initial};\n'),
                        ('    test_fixtures::{h, initial, key, public},\n', '',
                         'use ' + new_prefix + '{h, initial, key, public};\n'),
                    )
                    for old, new, declaration in replacements:
                        if old in text:
                            self.assertEqual(text.count(old), 1, relative)
                            text = text.replace(old, new)
                            anchor = 'use oasis7_formal_protocol::'
                            pos = text.index(anchor)
                            text = text[:pos] + declaration + text[pos:]
                    text = text.replace(
                        '            test_fixtures::{proof, recovery_fixture_with_profile, verified_recovery},\n',
                        '')
                    if file.name == 'endpoint_recovery_original.rs':
                        anchor = '        use oasis7_formal_protocol::controlled_authority::formal::{\n'
                        pos = text.index(anchor, text.index('fn original_qualified_cut_requires_the_independent_proof_pin'))
                        text = (text[:pos] + '        use ' + new_prefix
                                + '{proof, recovery_fixture_with_profile, verified_recovery};\n' + text[pos:])
                    if file.name == 'endpoint_incremental_tests.rs':
                        text = text.replace(
                            '    use oasis7_formal_protocol::controlled_authority::formal::{\n'
                            '        self as formal, test_fixtures as signed_fixture,\n    };',
                            '    use oasis7_formal_protocol::controlled_authority::formal;\n'
                            '    use ' + support_name + '::fixtures as signed_fixture;')
                        text = text.replace(
                            '    use oasis7_formal_protocol::incremental_runtime_history_manifest::{\n'
                            '        FROZEN_GEN_RUNTIME_HISTORY_V1, RuntimeHistoryManifestV1,\n    };',
                            '    use oasis7_formal_protocol::incremental_runtime_history_manifest::RuntimeHistoryManifestV1;\n'
                            '    use ' + support_name + '::FROZEN_GEN_RUNTIME_HISTORY_V1;')
                    # Fully qualified nested use-tree branches cannot be imported
                    # under a different root. Lift the exact branches as items.
                    for old, new in (
                        ('        controlled_authority::formal::test_fixtures::{\n'
                         '            self as fixture, incremental::setup_with_memory,\n        },\n',
                         '    use ' + new_prefix + '{self as fixture, incremental::setup_with_memory};\n'),
                    ):
                        # The earlier fully-qualified replacement does not match
                        # a branch without the crate root.
                        if old in text:
                            text = text.replace(old, '')
                            pos = text.index('    use oasis7_formal_protocol::{')
                            text = text[:pos] + new + text[pos:]
                    branches = (
                        ('    controlled_authority::formal::test_fixtures::incremental::setup_with_native,\n',
                         'use ' + new_prefix + 'incremental::setup_with_native;\n'),
                        ('    controlled_authority::formal::test_fixtures::incremental::{genesis_config, setup_with_state},\n',
                         'use ' + new_prefix + 'incremental::{genesis_config, setup_with_state};\n'),
                        ('    controlled_authority::formal::test_fixtures::incremental::{\n'
                         '        genesis_config, native_fixture, setup_with_execution_artifacts,\n    },\n',
                         'use ' + new_prefix + 'incremental::{genesis_config, native_fixture, setup_with_execution_artifacts};\n'),
                    )
                    for old, declaration in branches:
                        if old in text:
                            text = text.replace(old, '')
                            pos = text.index('use oasis7_formal_protocol::{')
                            text = text[:pos] + declaration + text[pos:]
                    self.assertNotIn('test_fixtures', text, relative)
                    file.write_text(text)
                print('formal_distfs_migrated=' + json.dumps(paths), flush=True)
                # Reuse exactly the #8528 test-only helper retirement in
                # this disposable tree; do not wait for its formal integration.
                stats = distfs / 'src/controlled_authority/replicated_protocol'
                stats_module = stats / 'mod.rs'
                marker = '#[cfg(test)]\nfn record_object_bytes(record: &ClosedRecord) -> usize'
                if marker not in stats_module.read_text():
                    replace(stats_module, 'use serde::{Deserialize, Serialize};\n',
                            'use serde::{Deserialize, Serialize};\n\n'
                            + marker + ' {\n'
                            '    record.objects.iter().map(|o| o.bytes.len()).sum()\n}\n')
                    for name, old, new in (
                        ('endpoint.rs', 'input.body.predecessor_record.byte_len()',
                         'record_object_bytes(&input.body.predecessor_record)'),
                        ('endpoint.rs', 'e.proposal.body.record.byte_len()',
                         'record_object_bytes(&e.proposal.body.record)'),
                        ('endpoint.rs', 'p.proposal.body.record.byte_len()',
                         'record_object_bytes(&p.proposal.body.record)'),
                        ('archive_tests.rs', 'history[4].proposal.body.record.byte_len()',
                         'record_object_bytes(&history[4].proposal.body.record)'),
                        ('journal_tests.rs', 'e.proposal.body.record.byte_len()',
                         'record_object_bytes(&e.proposal.body.record)'),
                    ):
                        replace(stats / name, old, new)
                for name in ('endpoint.rs', 'archive_tests.rs', 'journal_tests.rs'):
                    self.assertNotRegex((stats / name).read_text(), r'(?:record|predecessor_record)\.byte_len\(\)')
                print('formal_distfs_stats_helper=localized', flush=True)
                chain = work / 'crates/oasis7_chain_runtime'
                replace(chain / 'Cargo.toml',
                        'oasis7_formal_protocol = { path = "../oasis7_formal_protocol", features = ["test-support"] }',
                        support_name + ' = { path = "../' + support_name + '" }')
                chain_paths = subprocess.check_output(
                    ['git', 'grep', '-l', 'test_fixtures', '--', 'crates/oasis7_chain_runtime'],
                    cwd=work, text=True).splitlines()
                self.assertEqual(len(chain_paths), 4, chain_paths)
                for relative in chain_paths:
                    file = work / relative
                    text = file.read_text()
                    if file.name == 'formal_writer_saved_candidate_tests.rs':
                        replace(file,
                                '    use oasis7_formal_protocol::controlled_authority::formal::{\n'
                                '        InitialActivationTrustV1, test_fixtures as protocol_fixtures,\n    };',
                                '    use oasis7_formal_protocol::controlled_authority::formal::InitialActivationTrustV1;\n'
                                '    use ' + support_name + '::fixtures as protocol_fixtures;')
                    else:
                        if file.name == 'cognition_history_normal_accept.rs':
                            old = '        formal::{self, test_fixtures as fixture},'
                            declaration = 'use ' + support_name + '::fixtures as fixture;\n'
                        else:
                            old = ('        formal::{\n            self,\n'
                                   '            test_fixtures::{self as fixture, incremental},\n        },')
                            declaration = 'use ' + support_name + '::fixtures::{self as fixture, incremental};\n'
                        replace(file, old, '        formal,')
                        replace(file, 'use oasis7_formal_protocol::{',
                                declaration + 'use oasis7_formal_protocol::{')
                    self.assertNotIn('test_fixtures', file.read_text(), relative)
                print('formal_chain_migrated=' + json.dumps(chain_paths), flush=True)
                lock = work / 'Cargo.lock'
                data = lock.read_text()
                def add_dep(data, package, dep):
                    start = data.index('name = "' + package + '"\n')
                    end = data.index('\n[[package]]', start)
                    block = data[start:end]
                    self.assertNotIn(' "' + dep + '",', block)
                    key = ' "oasis7_formal_protocol",\n' if package == 'oasis7_consensus' else ' "oasis7_cas",\n'
                    self.assertEqual(block.count(key), 1)
                    return data[:start] + block.replace(key, key + ' "' + dep + '",\n') + data[end:]
                data = add_dep(data, 'oasis7_consensus', support_name)
                data = add_dep(data, 'oasis7_formal_protocol', source_name)
                for package in ('oasis7_world_state', 'oasis7_runtime', 'oasis7_distfs', 'oasis7_chain_runtime'):
                    start = data.index('name = "' + package + '"\n')
                    end = data.index('\n[[package]]', start)
                    block = data[start:end]
                    anchor = ' "oasis7_formal_protocol",\n'
                    self.assertEqual(block.count(anchor), 1)
                    block = block.replace(anchor, ' "' + support_name + '",\n' + anchor)
                    data = data[:start] + block + data[end:]
                # Cargo lock entries are kept in lexical package order; no re-resolution.
                anchor = '[[package]]\nname = "oasis7_formal_protocol"\n'
                self.assertEqual(data.count(anchor), 1)
                deps = ['blake3', 'ed25519-dalek', 'hex', source_name,
                        'oasis7_formal_protocol', 'oasis7_proto', 'serde_json']
                data = data.replace(anchor,
                    '[[package]]\nname = "' + source_name + '"\nversion = "0.1.0"\n\n'
                    '[[package]]\nname = "' + support_name + '"\nversion = "0.1.0"\n'
                    'dependencies = [\n' + ''.join(' "' + dep + '",\n' for dep in deps)
                    + ']\n\n' + anchor)
                # Keep consensus lock dependency list in lexical order.
                data = data.replace(' "oasis7_formal_protocol",\n "' + support_name + '",\n',
                                    ' "' + support_name + '",\n "oasis7_formal_protocol",\n')
                lock.write_text(data)
                resolve = subprocess.run(
                    ['cargo', 'tree', '--locked', '-p', 'oasis7_chain_runtime', '-p', 'action_seed_codegen', '--offline'],
                    cwd=work, env=env, capture_output=True, text=True, timeout=45)
                if resolve.returncode:
                    resolve = subprocess.run(
                        ['cargo', 'tree', '--locked', '-p', 'oasis7_chain_runtime', '-p', 'action_seed_codegen'],
                        cwd=work, env=env, capture_output=True, text=True, timeout=120)
                self.assertEqual(resolve.returncode, 0, resolve.stderr[-3000:])

                with self.subTest(owner='codegen'):
                    result = subprocess.run(
                        ['cargo', 'run', '-p', 'action_seed_codegen', '--locked', '--offline',
                         '--', '--check'], cwd=work, env=env, capture_output=True,
                        text=True, timeout=180)
                    print('formal_chain_codegen=' + json.dumps(dict(
                        returncode=result.returncode, stderr=result.stderr[-5000:])), flush=True)
                    self.assertEqual(result.returncode, 0, result.stderr[-5000:])
                def compile_and_execute(features, targets, expected):
                    command = ['cargo', 'test', '-p', 'oasis7_chain_runtime', '--locked',
                               '--offline', '--no-default-features', '--features', features,
                               *targets, '--no-run', '--message-format=json-render-diagnostics']
                    try:
                        result = subprocess.run(command, cwd=work, env=env,
                                                capture_output=True, text=True, timeout=540)
                    except subprocess.TimeoutExpired as error:
                        out = error.stdout or b''
                        err = error.stderr or b''
                        if isinstance(out, bytes):
                            out = out.decode(errors='replace')
                        if isinstance(err, bytes):
                            err = err.decode(errors='replace')
                        print('formal_chain_timeout=' + json.dumps(dict(
                            command=command, stderr_tail=err[-5000:],
                            artifact_events=sum('compiler-artifact' in x for x in out.splitlines()))),
                            flush=True)
                        raise
                    units, binaries, errors = [], {}, []
                    for line in result.stdout.splitlines():
                        try:
                            event = json.loads(line)
                        except ValueError:
                            continue
                        if event.get('reason') == 'compiler-message':
                            msg = event.get('message', {})
                            if msg.get('level') == 'error':
                                errors.append(msg.get('rendered') or msg.get('message'))
                        if event.get('reason') != 'compiler-artifact':
                            continue
                        owner = Path(event.get('manifest_path', '')).parent.name
                        target = event['target']
                        if owner in ('oasis7_formal_protocol', 'oasis7_world_state',
                                     'oasis7_runtime', 'oasis7_chain_runtime',
                                     source_name, support_name):
                            units.append(dict(owner=owner, target=target['name'],
                                              kind=target['kind'],
                                              test=event.get('profile', {}).get('test'),
                                              features=event.get('features'), fresh=event.get('fresh')))
                        if owner == 'oasis7_chain_runtime' and event.get('executable') \
                                and event.get('profile', {}).get('test'):
                            identity = (target['name'], tuple(target['kind']))
                            if identity in expected:
                                self.assertNotIn(identity, binaries)
                                binaries[identity] = event['executable']
                    print('formal_chain_build=' + json.dumps(dict(
                        sha=sha, command=command, returncode=result.returncode,
                        units=units, targets=sorted([str(k) for k in binaries]),
                        errors=errors[-8:], stderr_tail=result.stderr[-5000:])), flush=True)
                    self.assertEqual(result.returncode, 0,
                                     '\n'.join(errors[-8:]) + result.stderr[-5000:])
                    libs = [u for u in units if u['owner'] == 'oasis7_formal_protocol'
                            and not u['test']]
                    self.assertTrue(libs, units)
                    self.assertTrue(all(u['features'] == [] for u in libs), units)
                    self.assertEqual(set(binaries), set(expected))
                    for identity, selectors in expected.items():
                        binary = binaries[identity]
                        listing = subprocess.run([binary, '--list'], cwd=work, env=env,
                                                 capture_output=True, text=True, timeout=60)
                        self.assertEqual(listing.returncode, 0, listing.stderr)
                        inventory = sorted(line.removesuffix(': test')
                                           for line in listing.stdout.splitlines()
                                           if line.endswith(': test'))
                        print('formal_chain_inventory=' + json.dumps(dict(
                            target=identity, features=features, inventory=inventory)), flush=True)
                        for selector in selectors:
                            matches = [case for case in inventory if selector in case]
                            self.assertTrue(matches, (selector, identity, inventory))
                            for case in matches:
                                executed = subprocess.run(
                                    [binary, case, '--exact', '--test-threads=2'],
                                    cwd=work, env=env, capture_output=True, text=True, timeout=120)
                                print('formal_chain_test=' + json.dumps(dict(
                                    target=identity, selector=case, returncode=executed.returncode,
                                    output=executed.stdout.splitlines(), stderr=executed.stderr[-4000:])),
                                    flush=True)
                                self.assertEqual(executed.returncode, 0, executed.stderr[-4000:])
                                self.assertRegex(executed.stdout, r'1 passed; 0 failed; 0 ignored')

                # normal_accept is a support module, not a test module.
                # Its accept_normal_history is called by the real normal
                # continuation reached in signed_modes(0..6), so retain the
                # four actual integration test IDs rather than invent a selector.
                # Host is genuinely cfg(node-libp2p), not merely test_tier_full.
                # Compile both actual targets with that feature so the recovery
                # test is present. Explicit target kind prevents wrong-harness reuse.
                with self.subTest(owner='chain'):
                    compile_and_execute(
                        'node-libp2p,test_tier_full',
                        ['--lib', '--test', 'incremental_cognition_history_original'],
                        {('oasis7_chain_runtime', ('lib',)):
                            ('recovery_commit_adapter_uses_original_authority_from_successor_anchor',),
                         ('incremental_cognition_history_original', ('test',)):
                            ('signed::actual_signed_views_require_unique_result_and_cold_normal_continuation',
                             'signed::authenticated_index_point_joins_actual_original_and_accepted_result',
                             'v2_signed::accepted_v2_retains_cache_references_through_cold_normal_continuation',
                             'v2_signed::unrelated_accepted_predecessor_cannot_inherit_empty_lifecycle')})
            finally:
                subprocess.run(['git', 'worktree', 'remove', '--force', str(work)],
                               cwd=root, check=True, timeout=90)


class SameConfigFingerprintReportTests(unittest.TestCase):
    def setUp(self):
        spec = importlib.util.spec_from_file_location(
            'cargo_unit_report', HERE / 'governance/cargo-unit-report.py')
        self.report = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.report)

    def fixture(self):
        header = dict(event='run', schema_version=1, source_sha='a' * 40,
                      tested_sha='a' * 40, policy_sha='a' * 40, run='123',
                      attempt='1', job='producer', partition=None, image='fixture',
                      toolchain='1.96.0')
        unit = dict(event='unit', package='crates/core/Cargo.toml', package_label='core@0.1.0',
                    target='core', kind=['lib'], crate_types=['lib'], profile={'test': False},
                    features=['support'], local=True, fresh=False, compile_kind='host',
                    target_triple='host-triple', fingerprint='0123456789abcdef')
        rows, timings = [header], [dict(header, event='timing_run')]
        for i, variant, fp, fresh, warmup in (
                (1, 'required', '0123456789abcdef', False, False),
                (2, 'snapshot', '1234567890abcdef', False, False),
                (3, 'supplement', '1234567890abcdef', True, False),
                (4, 'warmup', 'abcdef0123456789', False, True)):
            rows += [dict(event='invocation', id=i, variant=variant, warmup=warmup),
                     dict(unit, invocation=i, fingerprint=fp, fresh=fresh),
                     dict(event='invocation_end', id=i, exit_code=0)]
            if not fresh:
                timings.append(dict(event='timing_sample', invocation=i,
                    source='cargo-stable-html-unit-data', units=[dict(i=0, name='core',
                        version='0.1.0', mode='todo', target='', duration_ms=100*i)]))
            else:
                timings.append(dict(event='timing_unknown', invocation=i))
        rows.append(dict(event='summary', complete=True, dropped=0,
                         build_success=True, events=len(rows)))
        timings.append(dict(event='timing_summary', samples=3, missing=1, truncated=False))
        return rows, timings

    def test_same_features_different_fingerprint_costs_exclude_warmup(self):
        rows, timings = self.fixture()
        evidence = self.report.analyze(rows, timing_rows=timings)['same_config_fingerprint_evidence']
        self.assertEqual(evidence['count'], 1)
        candidate = evidence['candidates'][0]
        self.assertEqual(candidate['features'], ['support'])
        self.assertEqual(candidate['fingerprint_count'], 2)
        self.assertEqual(candidate['rebuilt_fingerprint_count'], 2)
        self.assertEqual((candidate['observations'], candidate['fresh'], candidate['rebuilt']), (3, 1, 2))
        self.assertEqual(candidate['measured_duration_ms_sum'], 300)
        self.assertEqual(candidate['measured_rebuilt'], 2)
        self.assertEqual(candidate['unknown_rebuilt'], 0)
        self.assertEqual(candidate['fingerprints'][0]['fingerprint'], '1234567890abcdef')
        self.assertIsNone(candidate['dependency_closure_equivalent'])
        self.assertFalse(evidence['duration_sum_is_wall_clock'])
        self.assertFalse(evidence['complete_resolver_equivalence_proven'])
        no_timing = self.report.analyze(rows)['same_config_fingerprint_evidence']['candidates'][0]
        self.assertIsNone(no_timing['measured_duration_ms_sum'])
        self.assertEqual(no_timing['unknown_rebuilt'], 2)
        # Ambiguous matching is unknown, not a zero-cost rebuild.
        timings[2]['units'].append(dict(timings[2]['units'][0], i=1))
        partial = self.report.analyze(rows, timing_rows=timings)['same_config_fingerprint_evidence']['candidates'][0]
        self.assertEqual((partial['measured_duration_ms_sum'], partial['unknown_rebuilt']), (100, 1))

    def test_different_layout_features_unknown_and_unsuccessful_are_not_candidates(self):
        for field, value in (('features', []), ('compile_kind', 'target'),
                             ('compile_kind', 'unknown'), ('target_triple', None),
                             ('target_triple', 'different'), ('crate_types', ['rlib']),
                             ('profile', {'test': True}), ('profile', {'test': False, 'opt_level': '2'}),
                             ('local', False), ('fingerprint', None),
                             ('fingerprint', '0123456789abcdef')):
            rows, _ = self.fixture()
            for index in (5, 8):
                rows[index][field] = value
            with self.subTest(field=field, value=value):
                self.assertEqual(self.report.analyze(rows)['same_config_fingerprint_evidence']['count'], 0)
        rows, _ = self.fixture()
        for index in (4, 7):
            rows[index]['variant'] = 'required'
        self.assertEqual(self.report.analyze(rows)['same_config_fingerprint_evidence']['count'], 0)
        for footer in ({'dropped': 1}, {'build_success': False}):
            rows, _ = self.fixture()
            rows[-1].update(footer)
            self.assertEqual(self.report.analyze(rows)['same_config_fingerprint_evidence']['status'],
                             'run_not_successful')


class FullFastBatchTests(unittest.TestCase):
    def trio(self):
        return [fast_target(package='oasis7_runtime', target_name=name, cases=['common'])
                for name in ('pr_fast_runtime', 'pr_fast_incremental')] + [
                    fast_target(package='oasis7_runtime', target_kind='lib',
                                target_name='oasis7_runtime', cases=['fast_only'])]

    def variants(self, targets, prefix='required-full-fast-'):
        variants = artifacts.target_build_variants(targets, prefix)
        return variants, {v[0]: spec for v, spec in zip(variants, targets)}

    def test_exact_trio_preserves_ordinals_and_falls_back_without_metadata_proof(self):
        trio = self.trio()
        targets = [fast_target(target_name='other'), *trio, fast_target(target_name='last')]
        serial, specs = self.variants(targets)
        metadata = [{'name': trio[0]['package'], 'targets': [
            {'kind': [spec['target_kind']], 'name': spec['target_name']} for spec in trio]}]
        batched, members = artifacts.batch_full_fast(serial, specs, packages=metadata)
        self.assertEqual([v[0] for v in batched],
                         ['required-full-fast-0', 'required-full-fast-1', 'required-full-fast-4'])
        self.assertEqual(batched[1][1],
            ['test', '-p', 'oasis7_runtime', '--test', 'pr_fast_runtime', '--test',
             'pr_fast_incremental', '--lib', '--no-default-features', '--features',
             'test_tier_required', '--no-run'])
        self.assertEqual(list(members['required-full-fast-1']), list(specs)[1:4])
        for unproved in ([], metadata * 2, [{'name': trio[0]['package'], 'targets': []}],
                         [{'name': trio[0]['package'], 'targets': metadata[0]['targets'] + [
                             {'kind': ['bin'], 'name': 'side'}]}]):
            self.assertEqual(artifacts.batch_full_fast(serial, specs, packages=unproved), (serial, {}))
        for changed in ([trio[0], trio[1] | {'features': []}, trio[2]],
                        [*trio[:2], trio[2] | {'default_features': True}],
                        [trio[0], fast_target(target_name='other'), *trio[1:]],
                        trio[:2], [trio[0], trio[0], trio[2]]):
            variants, inventory = self.variants(changed)
            self.assertEqual(artifacts.batch_full_fast(variants, inventory, packages=metadata), (variants, {}))
        variants, inventory = self.variants(trio, 'required-risk-')
        self.assertEqual(artifacts.batch_full_fast(variants, inventory, packages=metadata), (variants, {}))
        with patch.object(artifacts.subprocess, 'run', side_effect=subprocess.TimeoutExpired('cargo', 30)):
            self.assertEqual(artifacts.batch_full_fast(serial, specs), (serial, {}))

    def test_real_cargo_serial_and_batch_keep_full_harness_inventory(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            member = root / 'runtime'
            (member / 'src').mkdir(parents=True)
            (member / 'tests').mkdir()
            (root / 'Cargo.toml').write_text('[workspace]\nmembers=["runtime"]\nresolver="2"\n')
            (member / 'Cargo.toml').write_text(
                '[package]\nname="oasis7_runtime"\nversion="0.1.0"\nedition="2021"\n'
                '[features]\ndefault=[]\ntest_tier_required=[]\n')
            (member / 'src/lib.rs').write_text(
                '#[test] fn common() {}\n'
                '#[cfg(feature="default")] #[test] fn original_only() {}\n'
                '#[cfg(not(feature="default"))] #[test] fn fast_only() {}\n'
                '#[test] #[ignore] fn ignored() {}\n')
            (member / 'build.rs').write_text('fn main() {}\n')
            for spec in self.trio()[:2]:
                (member / 'tests' / (spec['target_name'] + '.rs')).write_text(
                    '#[test] fn common() {}\n#[test] fn additional() {}\n')
            config = root / 'scripts/ci-formal-process-suites.json'
            config.parent.mkdir()
            config.write_text('{}')
            subprocess.run(['cargo', 'generate-lockfile', '--offline'], cwd=root, check=True)
            for command in (['git', 'init', '-q'], ['git', 'add', '.'],
                            ['git', '-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid',
                             'commit', '-qm', 'fixture']):
                subprocess.run(command, cwd=root, check=True, capture_output=True)
            sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=root, text=True).strip()
            plan = fast_target_selection(self.trio(), full=True)
            plan.update(oasis7_required_packages=['oasis7_runtime'], oasis7_required_wasm_packages=[],
                        architecture=dict(source=sha, tested=sha))
            with patch.object(artifacts, 'ROOT', root), patch.object(artifacts, 'CONFIG', config), \
                 patch.object(artifacts, 'required_packages', return_value=['oasis7_runtime']), \
                 patch.dict(os.environ, SOURCE_SHA=sha):
                serial, batched = root / 'serial', root / 'batched'
                with patch.object(artifacts, 'batch_full_fast', side_effect=lambda v, s: (v, {})):
                    artifacts.build(serial, 'ordinary', plan=plan)
                artifacts.build(batched, 'ordinary', plan=plan)
                before, after = [json.loads((bundle / 'manifest.json').read_text())
                                 for bundle in (serial, batched)]
                fields = ('package', 'target_kind', 'target', 'variant', 'features',
                          'requested_features', 'default_features', 'test', 'ordinary',
                          'tests', 'ignored_tests', 'test_list_sha256')
                def inventory(manifest):
                    return {name: {key: item.get(key) for key in fields}
                            for name, item in manifest['binaries'].items()}
                self.assertEqual(inventory(before), inventory(after))
                self.assertEqual(len([v for v in before['build_timings']
                                      if v['variant'].startswith('required-full-fast-')]), 3)
                combined = [v for v in after['build_timings']
                            if v['variant'].startswith('required-full-fast-')]
                self.assertEqual(len(combined), 1)
                self.assertEqual(combined[0]['target_variants'],
                                 ['required-full-fast-0', 'required-full-fast-1', 'required-full-fast-2'])
                archive_path = root / 'ordinary.tar.gz'
                consumer = root / 'consumer'
                artifacts.pack(batched, archive_path, suite='ordinary', plan=plan)
                with tarfile.open(archive_path) as archive:
                    archive.extractall(consumer, filter='data')
                results = root / 'results.jsonl'
                artifacts.execute(consumer, 'ordinary', results, plan=plan)
                records = [json.loads(line) for line in results.read_text().splitlines()]
                self.assertTrue(records)
                self.assertTrue(all(record['passed'] for record in records))


if __name__ == '__main__':
    unittest.main()
