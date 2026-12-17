#!/usr/bin/env python3
"""Ordinary case prefixes and support handoff selection regressions split from ci-formal-process.test.py."""
import copy
from contextlib import ExitStack, redirect_stdout
import io
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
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


class OrdinaryRuntimeLibtestBuildTests(unittest.TestCase):
    standard_candidate = {
        'GITHUB_JOB': 'oasis7-test-build-candidate',
        'ORDINARY_RUNTIME_LIBTEST_STANDARD_RUNNER': 'true',
        'ORDINARY_BUILD_IMAGE': 'sha256:ordinary-image',
        'OASIS7_FORBID_ORDINARY_DOCKER_WASM': '1',
    }
    standard_trusted = {
        'GITHUB_JOB': 'oasis7-test-build-trusted',
        'GITHUB_REF': 'refs/heads/main',
        'ImageOS': 'ubuntu24',
        'ORDINARY_ARTIFACT_CHECKOUT': '/home/runner/work/oasis7/oasis7',
        'ORDINARY_BUILD_IMAGE': 'sha256:ordinary-image',
    }

    def test_exact_fast_runtime_bundle_keeps_live_harness_and_original_plan(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            (root / 'src').mkdir()
            (root / 'Cargo.toml').write_text('[package]\nname="oasis7_runtime"\nversion="0.1.0"\nedition="2021"\n')
            (root / 'src/lib.rs').write_text('#[test] fn selected_case() {}\n#[test] fn additional_original_case() {}\n')
            (root / '.gitignore').write_text('target/\nbundle/\nconsumer/\n*.tar.gz\n')
            (root / 'scripts').mkdir()
            config = root / 'scripts/ci-formal-process-suites.json'
            config.write_text('{}')
            subprocess.run(['cargo', 'generate-lockfile', '--offline'], cwd=root, check=True)
            for command in (['git', 'init', '-q'], ['git', 'add', '.'],
                            ['git', '-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid',
                             'commit', '-qm', 'fixture']):
                subprocess.run(command, cwd=root, check=True)
            sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=root, text=True).strip()
            target = fast_target(package='oasis7_runtime', target_kind='lib', target_name='oasis7_runtime',
                                 features=[], cases=['selected_case'])
            selected = inline_execution_selection() | dict(
                ordinary_fast_targets=[target], ordinary_partitions=['all'], ordinary_partition_version=1,
                ordinary_clippy_group='rust_baseline', groups=['baseline', 'rust_baseline', 'oasis7_required'],
                oasis7_required_packages=['oasis7_runtime'], oasis7_required_wasm_packages=[],
                source_sha=sha, tested_sha=sha, policy_sha=sha, architecture=dict(source=sha, tested=sha))
            bundle, archive, consumer = root / 'bundle', root / 'native-tests.tar.gz', root / 'consumer'
            with patch.object(artifacts, 'ROOT', root), patch.object(artifacts, 'CONFIG', config), \
                 patch.dict(os.environ, SOURCE_SHA=sha, GITHUB_RUN_ID='12345'):
                artifacts.build(bundle, 'ordinary', plan=selected)
                artifacts.pack(bundle, archive, suite='ordinary', plan=selected)
                consumer.mkdir()
                with tarfile.open(archive) as compressed:
                    compressed.extractall(consumer, filter='data')
                artifacts.execute(bundle, 'ordinary', root / 'direct.jsonl', plan=selected)
                blocked = root / 'no-compiler'
                blocked.mkdir()
                for name in ('cargo', 'rustc', 'rustup'):
                    executable = blocked / name
                    executable.write_text('#!/bin/sh\nexit 91\n')
                    executable.chmod(0o755)
                with patch.dict(os.environ, PATH=str(blocked) + os.pathsep + os.environ['PATH']):
                    artifacts.execute(consumer, 'ordinary', root / 'downloaded.jsonl', plan=selected)
                receipts = [json.loads((root / f'{kind}.jsonl').read_text())
                            for kind in ('direct', 'downloaded')]
                self.assertTrue(all(r['passed'] and r['count_ok'] and r['expected_count'] == 2 for r in receipts))
                self.assertEqual(receipts[0]['test_name'], receipts[1]['test_name'])
                for field in ('source_sha', 'tested_sha', 'policy_sha'):
                    with self.subTest(field=field), self.assertRaisesRegex(ValueError, 'identity|execution plan'):
                        artifacts.load(consumer, 'ordinary', plan=selected | {field: 'f' * 40})
                with self.assertRaisesRegex(ValueError, 'execution plan'):
                    artifacts.load(consumer, 'ordinary', plan=selected | {
                        'ordinary_fast_targets': [target | {'cases': ['additional_original_case']}]})
                with patch.dict(os.environ, GITHUB_RUN_ID='54321'), \
                     self.assertRaisesRegex(ValueError, 'artifact identity mismatch: producer_run_id'):
                    artifacts.load(consumer, 'ordinary', plan=selected)
                manifest = json.loads((consumer / 'manifest.json').read_text())
                executable, = manifest['included_binaries']
                with (consumer / manifest['binaries'][executable]['path']).open('ab') as file:
                    file.write(b'corrupt-download')
                with self.assertRaisesRegex(ValueError, 'sha256|corrupt|invalid|digest'):
                    artifacts.load(consumer, 'ordinary', plan=selected)

    def test_heavy_libtest_limit_follows_targets_not_tier_features(self):
        required = ['oasis7_runtime/test_tier_required']
        runtime = ['-p', 'oasis7_runtime']
        batch = ['build', '-p', 'oasis7_node', *runtime, '--package', 'oasis7_chain_runtime', '--tests', '--bin', 'oasis7_viewer_live']
        select = artifacts.limit_ordinary_runtime_libtest_jobs
        for args, features in (
            (batch, required),
            (batch, ['oasis7_node/test_tier_required']),
            (batch, ['oasis7_runtime/test_tier_full']),
            (['test', *runtime, '--lib', '--no-run'], ['test_tier_required']),
            (['test', *runtime, '--test', 'pr_fast_runtime', '--lib', '--no-run'], required),
        ):
            self.assertTrue(select('ordinary', args, features, self.standard_candidate))
        for args, features in (
            (['test', *runtime, '--test', 'incremental_full_scales', '--no-run'], required),
            (['build', *runtime, '--lib'], required),
            (['test', '-p', 'oasis7_node', '--tests'], required),
            ([*batch, '-j', '4'], required),
            ([*batch, '-j4'], required),
            ([*batch, '--jobs', '4'], required),
            ([*batch, '--jobs=4'], required),
        ):
            self.assertFalse(select('ordinary', args, features, self.standard_candidate))
        for key, value in (
            ('GITHUB_JOB', 'oasis7-test-build-trusted'),
            ('ORDINARY_RUNTIME_LIBTEST_STANDARD_RUNNER', 'false'),
            ('ORDINARY_BUILD_IMAGE', ''),
            ('OASIS7_FORBID_ORDINARY_DOCKER_WASM', '0'),
        ):
            self.assertFalse(select('ordinary', batch, required, self.standard_candidate | {key: value}))
        self.assertFalse(select('formal', batch, required, self.standard_candidate))
        self.assertTrue(select('ordinary', batch, required, self.standard_trusted))
        for key, value in (
            ('GITHUB_REF', 'refs/pull/1/merge'),
            ('ImageOS', 'ubuntu22'),
            ('ORDINARY_ARTIFACT_CHECKOUT', '/tmp/other'),
            ('ORDINARY_BUILD_IMAGE', ''),
            ('ORDINARY_RUNTIME_LIBTEST_STANDARD_RUNNER', 'false'),
        ):
            self.assertFalse(select('ordinary', batch, required, self.standard_trusted | {key: value}))
        with ExitStack() as resources:
            trusted_env, trusted_policy = artifacts.ordinary_runtime_compiler_environment(
                self.standard_trusted | {'CARGO_BUILD_JOBS': '4'}, resources)
            self.assertEqual(trusted_policy, 'serial_trusted_cache_writer')
            self.assertEqual(trusted_env['CARGO_BUILD_JOBS'], '1')
            self.assertNotIn('RUSTC_WRAPPER', trusted_env)
        self.assertEqual(
            artifacts.trusted_non_runtime_prewarm_args(batch),
            ['build', '-p', 'oasis7_node', '--tests'],
        )
        self.assertIsNone(
            artifacts.trusted_non_runtime_prewarm_args(['test', '-p', 'oasis7_runtime', '--tests', '--no-run'])
        )
        self.assertNotIn('--features', artifacts.trusted_non_runtime_prewarm_args(
            [*batch, '--features', ','.join(required)]))
        required = [*required, 'oasis7_chain_runtime/test_tier_required', 'oasis7_node/keep', 'shared']
        for role_env, expected_policy in (
            (self.standard_trusted, 'serial_trusted_cache_writer'),
            (self.standard_candidate, 'serial_candidate_runtime_libtest'),
        ):
            with self.subTest(policy=expected_policy), tempfile.TemporaryDirectory() as work, \
                 patch.dict(os.environ, role_env | {'CARGO_BUILD_JOBS': '4'}), \
                 patch.object(artifacts, 'build_variants', return_value=[('required', [*batch, '--features', ','.join(required)], required)]), \
                 patch.object(artifacts.subprocess, 'run', return_value=subprocess.CompletedProcess(['cargo'], 0)) as run_prewarm, \
                 patch.object(artifacts.subprocess, 'Popen') as popen, \
                 redirect_stdout(io.StringIO()):
                child = popen.return_value.__enter__.return_value
                child.stdout = ()
                child.wait.return_value = 73
                child.returncode = 73
                with self.assertRaisesRegex(RuntimeError, 'build failed: required'):
                    artifacts.build(Path(work) / 'bundle', 'ordinary')
                self.assertEqual(run_prewarm.call_count, 2)
                prewarm_cmd = run_prewarm.call_args_list[0].args[0]
                target_prewarm_cmd = run_prewarm.call_args_list[1].args[0]
                self.assertEqual(prewarm_cmd[:2], ['cargo', 'build'])
                self.assertIn('oasis7_runtime', prewarm_cmd)
                self.assertIn('oasis7_node', prewarm_cmd)
                self.assertIn('--lib', prewarm_cmd)
                self.assertNotIn('--tests', prewarm_cmd)
                self.assertEqual(target_prewarm_cmd[:3], ['cargo', 'test', '--no-run'])
                self.assertNotIn('--lib', target_prewarm_cmd)
                self.assertNotIn('--tests', target_prewarm_cmd)
                self.assertIn('pr_fast_runtime', target_prewarm_cmd)
                self.assertEqual(popen.call_args.args[0][1:1 + len(batch)], batch)
                self.assertIn(','.join(required), popen.call_args.args[0])
                self.assertEqual([c.kwargs['env']['CARGO_BUILD_JOBS'] for c in run_prewarm.call_args_list], ['4', '3'])
                for c in run_prewarm.call_args_list:
                    self.assertNotIn('RUSTC_WRAPPER', c.kwargs['env'])
                self.assertEqual(popen.call_args.kwargs['env']['CARGO_BUILD_JOBS'], '1')

    def test_trusted_prewarm_batched_viewer_with_real_cargo(self):
        owner, other = 'oasis7_chain_runtime', 'oasis7_node'
        binary = 'oasis7_viewer_live'
        features = [pkg + '/test_tier_required' for pkg in (owner, other)]
        variants = artifacts.batch_ordinary_viewer_build([
            ('viewer', ['build', '-p', owner, '--bin', binary], ['test_tier_required']),
            ('required', ['test', '-p', owner, '-p', other, '--tests', '--no-run',
                          '--features', ','.join(features)], features),
        ])
        (_, full, _), = variants
        warm = artifacts.trusted_non_runtime_prewarm_args(full)
        self.assertEqual(warm, ['build', '-p', other, '--tests', '--features', features[1]])
        retained = ['build', '-p', 'oasis7_runtime', '-p', other, '--tests', '--bin', 'other_bin']
        self.assertIn('other_bin', artifacts.trusted_non_runtime_prewarm_args(retained))
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            (root / 'Cargo.toml').write_text(
                '[workspace]\nresolver="2"\n'
                f'members=["ext_dep", "dev_helper", "cli_only", "{owner}", "{other}"]\n')
            (root / 'ext_dep/src').mkdir(parents=True)
            (root / 'ext_dep/Cargo.toml').write_text(
                '[package]\nname="ext_dep"\nversion="0.1.0"\nedition="2021"\n'
                '[features]\nowner_req=[]\ndev_hook=[]\nowner_only_dev=[]\ncli_feat=[]\nheavy_default=[]\n')
            (root / 'ext_dep/src/lib.rs').write_text('pub fn e() {}\n')
            (root / 'dev_helper/src/bin').mkdir(parents=True)
            (root / 'dev_helper/Cargo.toml').write_text(
                '[package]\nname="dev_helper"\nversion="0.1.0"\nedition="2021"\n'
                '[features]\ndefault=["ext_dep/heavy_default"]\nhelper_hook=["ext_dep/dev_hook"]\n'
                'owner_dev=["ext_dep/owner_only_dev"]\n'
                '[dependencies]\next_dep={path="../ext_dep"}\n')
            (root / 'dev_helper/src/lib.rs').write_text('pub fn h() { ext_dep::e(); }\n')
            (root / 'dev_helper/src/bin/helper_unused_bin.rs').write_text('fn main() { dev_helper::h(); }\n')
            (root / 'cli_only/src/bin').mkdir(parents=True)
            (root / 'cli_only/Cargo.toml').write_text(
                '[package]\nname="cli_only"\nversion="0.1.0"\nedition="2021"\n'
                '[features]\ngated_integ=[]\n'
                '[[test]]\nname="gated_collision"\npath="tests/gated_collision.rs"\nrequired-features=["gated_integ"]\n'
                '[dependencies]\next_dep={path="../ext_dep", features=["cli_feat"]}\n'
                '[dev-dependencies]\ndev_helper={path="../dev_helper", default-features=false, features=["helper_hook"]}\n')
            (root / 'cli_only/src/bin/cli_tool.rs').write_text('fn main() { ext_dep::e(); }\n')
            (root / 'cli_only/tests').mkdir(parents=True)
            (root / 'cli_only/tests/gated_collision.rs').write_text('#[test] fn g() {}\n')
            for pkg in (owner, other):
                src = root / pkg / 'src'
                src.mkdir(parents=True)
                extra_toml = (
                    '[dependencies]\next_dep={path="../ext_dep"}\n'
                    '[dev-dependencies]\ndev_helper={path="../dev_helper", default-features=false, features=["helper_hook", "owner_dev"]}\n'
                    if pkg == owner else
                    '[dependencies]\next_dep={path="../ext_dep"}\n'
                )
                feat_rhs = '["ext_dep/owner_req"]' if pkg == owner else '[]'
                (src.parent / 'Cargo.toml').write_text(
                    f'[package]\nname="{pkg}"\nversion="0.1.0"\nedition="2021"\n'
                    f'[features]\ndefault=[]\ntest_tier_required={feat_rhs}\n' + extra_toml)
                (src / 'lib.rs').write_text('pub fn f() { ext_dep::e(); }\n')
            (root / owner / 'src/bin').mkdir()
            (root / owner / 'src/bin' / (binary + '.rs')).write_text(f'fn main() {{ {owner}::f(); }}\n')
            (root / owner / 'src/bin/unused_extra.rs').write_text('fn main() {}\n')
            subprocess.run(['cargo', 'generate-lockfile', '--offline'], cwd=root, check=True)
            full_with_cli = ['build', '-p', owner, '-p', other, '-p', 'cli_only',
                             '--tests', '--bin', binary, '--features', ','.join(features)]
            cli_standalone = ['test', '-p', 'cli_only', '--tests', '--no-run']
            with patch.object(artifacts, 'ROOT', root):
                unified_warm = artifacts.ordinary_non_libtest_prewarm_args(full_with_cli)
                cli_warm = artifacts.ordinary_non_libtest_prewarm_args(cli_standalone)
                for rejected in (
                    ['test', '-p', owner, '--tests', '--test', 'integ'],
                    ['test', '-p', owner, '--tests', '--bench', 'b'],
                    ['test', '-p', owner, '--tests', '--all-features'],
                    ['test', '-p', f'{owner}@0.1.0', '--tests'],
                    ['test', '-p', 'unmapped_pkg', '--tests'],
                    ['test', '-p', owner, '--tests', '--unknown-flag'],
                ):
                    self.assertIsNone(artifacts.ordinary_non_libtest_prewarm_args(rejected), rejected)
            self.assertIsNotNone(unified_warm)
            self.assertNotIn('--tests', unified_warm)
            self.assertIn(owner, unified_warm)
            self.assertIn('dev_helper', unified_warm)
            self.assertIn('cli_tool', unified_warm)
            self.assertIn('--no-default-features', unified_warm)
            self.assertIsNotNone(cli_warm)
            self.assertIn('--lib', cli_warm)
            self.assertIn('cli_tool', cli_warm)
            self.assertIn('--no-default-features', cli_warm)
            for warm_cmd, test_cmd in ((cli_warm, cli_standalone), (unified_warm, full_with_cli)):
                warm_proc = subprocess.run(
                    ['cargo', *warm_cmd, '--locked', '--offline', '--message-format=json'],
                    cwd=root, check=True, text=True, capture_output=True)
                warm_msgs = [
                    m for line in warm_proc.stdout.splitlines()
                    if (m := json.loads(line)).get('reason') == 'compiler-artifact'
                ]
                warm_units = [(m['target']['name'], m['profile']['test']) for m in warm_msgs]
                self.assertTrue(all(is_test is False for _, is_test in warm_units), warm_units)
                self.assertNotIn(('unused_extra', False), warm_units)
                self.assertNotIn(('helper_unused_bin', False), warm_units)
                ext_features = next(m['features'] for m in warm_msgs if m['target']['name'] == 'ext_dep')
                self.assertNotIn('heavy_default', ext_features)
                full_proc = subprocess.run(
                    ['cargo', *test_cmd, '--locked', '--offline', '--message-format=json'],
                    cwd=root, check=True, text=True, capture_output=True)
                non_test_after = [
                    (m['target']['name'], m['fresh'])
                    for line in full_proc.stdout.splitlines()
                    if (m := json.loads(line)).get('reason') == 'compiler-artifact'
                    and m['profile']['test'] is False
                ]
                self.assertTrue(non_test_after)
                self.assertTrue(all(fresh is True for _, fresh in non_test_after), non_test_after)
            # Also verify parallel thin --bin / --test harness prewarming preserves unified
            # features (including owner-only dev-dependencies), includes thin integration/bin
            # harnesses even on heavy packages (and single-heavy roots), strictly skips heavy
            # [lib] libtests and cross-package unmet-required-feature collisions, and leaves
            # prewarmed harnesses fresh=True.
            (root / owner / 'tests').mkdir()
            (root / owner / 'tests/rt_heavy_integ.rs').write_text('#[test] fn r() {}\n')
            (root / owner / 'tests/shared_collision.rs').write_text('#[test] fn c() {}\n')
            (root / other / 'tests').mkdir()
            (root / other / 'tests/other_integ.rs').write_text('#[test] fn o() {}\n')
            (root / other / 'tests/shared_collision.rs').write_text('#[test] fn c() {}\n')
            (root / other / 'tests/gated_collision.rs').write_text('#[test] fn g() {}\n')
            (root / 'cli_only/tests/cli_integ.rs').write_text('#[test] fn cl() {}\n')
            shutil.rmtree(root / 'target')
            with patch.object(artifacts, 'ROOT', root):
                lib_warm = artifacts.ordinary_non_libtest_prewarm_args(full_with_cli)
                target_warm = artifacts.ordinary_non_runtime_target_libtest_prewarm_args(full_with_cli)
                single_heavy_warm = artifacts.ordinary_non_runtime_target_libtest_prewarm_args(
                    ['test', '-p', owner, '--tests', '--no-run'])
                self.assertIsNone(artifacts.ordinary_non_runtime_target_libtest_prewarm_args(
                    ['test', '-p', other, '--tests', '--no-run']))
            self.assertIsNotNone(single_heavy_warm)
            self.assertIn('rt_heavy_integ', single_heavy_warm)
            self.assertNotIn('--lib', single_heavy_warm)
            self.assertNotIn('--tests', single_heavy_warm)
            self.assertIsNotNone(target_warm)
            self.assertEqual(target_warm[:2], ['test', '--no-run'])
            self.assertIn(owner, target_warm)
            self.assertIn('cli_tool', target_warm)
            self.assertIn('other_integ', target_warm)
            self.assertIn('cli_integ', target_warm)
            self.assertIn(binary, target_warm)
            self.assertIn('rt_heavy_integ', target_warm)
            self.assertIn('shared_collision', target_warm)
            self.assertNotIn('gated_collision', target_warm)
            subprocess.run(['cargo', *lib_warm, '--locked', '--offline'], cwd=root, check=True)
            t_proc = subprocess.run(
                ['cargo', *target_warm, '--locked', '--offline', '--message-format=json'],
                cwd=root, check=True, text=True, capture_output=True)
            t_msgs = [
                m for line in t_proc.stdout.splitlines()
                if (m := json.loads(line)).get('reason') == 'compiler-artifact'
            ]
            self.assertFalse(any(
                m['profile']['test'] and m['target']['kind'] == ['lib']
                for m in t_msgs
            ), t_msgs)
            ext_t_feats = next(m['features'] for m in t_msgs if m['target']['name'] == 'ext_dep')
            self.assertIn('owner_only_dev', ext_t_feats)
            final_proc = subprocess.run(
                ['cargo', *full_with_cli, '--locked', '--offline', '--message-format=json'],
                cwd=root, check=True, text=True, capture_output=True)
            final_test_fresh = {
                (m['target']['name'], tuple(m['target']['kind']), Path(m['manifest_path']).parent.name): m['fresh']
                for line in final_proc.stdout.splitlines()
                if (m := json.loads(line)).get('reason') == 'compiler-artifact'
                and m['profile']['test'] is True
            }
            for prewarmed_key in (
                ('cli_tool', ('bin',), 'cli_only'),
                (binary, ('bin',), owner),
                ('rt_heavy_integ', ('test',), owner),
                ('other_integ', ('test',), other),
                ('cli_integ', ('test',), 'cli_only'),
            ):
                self.assertIs(final_test_fresh.get(prewarmed_key), True, final_test_fresh)

    def test_chain_runtime_and_failed_trusted_prewarm(self):
        args = ['build', '-p', 'oasis7_chain_runtime', '--tests']
        for env in (self.standard_candidate, self.standard_trusted):
            self.assertTrue(artifacts.limit_ordinary_runtime_libtest_jobs(
                'ordinary', args, ['oasis7_chain_runtime/test_tier_required'], env))
        self.assertIsNone(artifacts.trusted_non_runtime_prewarm_args(args))
        unified_single = artifacts.ordinary_non_libtest_prewarm_args(args)
        self.assertIsNotNone(unified_single)
        self.assertIn('oasis7_chain_runtime', unified_single)
        self.assertNotIn('--tests', unified_single)
        for env, max_jobs, jobs in (
            ({}, 2, '2'),
            ({}, 4, '4'),
            ({}, 0, '1'),
            ({}, True, '1'),
            ({'CARGO_BUILD_JOBS': '2'}, 4, '2'),
            ({'CARGO_BUILD_JOBS': '1'}, 4, '1'),
            ({'CARGO_BUILD_JOBS': 'auto'}, 4, '1'),
        ):
            with redirect_stdout(io.StringIO()) as out, patch.object(
                    artifacts, 'visible_build_memory', side_effect=[{'oom_kill': 0}, {'oom_kill': 1}]), patch.object(
                    artifacts.subprocess, 'run', return_value=subprocess.CompletedProcess(['cargo'], 101)) as run:
                with self.assertRaises(subprocess.CalledProcessError):
                    artifacts.run_trusted_prewarm('required', ['build'], env, max_jobs=max_jobs)
            self.assertEqual(run.call_args.kwargs['env']['CARGO_BUILD_JOBS'], jobs)
            rows = [json.loads(line.split('=', 1)[1]) for line in out.getvalue().splitlines()
                    if line.startswith('ordinary_runtime_libtest_memory=')]
            self.assertEqual([row['phase'] for row in rows], ['before', 'after'])
            self.assertEqual(rows[1]['exit_code'], 101)
            self.assertEqual(rows[1]['visible_cgroup']['oom_kill'], 1)

    def test_full_mixed_libtest_and_fast_targets_are_bounded(self):
        mixed = ['test', '-p', 'oasis7_runtime', '--test', 'pr_fast_runtime',
                 '--test', 'pr_fast_incremental', '--lib', '--no-default-features', '--no-run']
        for env in (self.standard_candidate, self.standard_trusted):
            for variant in ('required-fast-0', 'required-full-fast-8', 'required-risk-0'):
                for args in (mixed, mixed[:3] + mixed[7:]):
                    self.assertTrue(artifacts.limit_ordinary_runtime_libtest_jobs(
                        'ordinary', args, [], env, variant=variant))
                self.assertFalse(artifacts.limit_ordinary_runtime_libtest_jobs(
                    'ordinary', mixed[:7] + mixed[8:], [], env, variant=variant))

    def test_dependency_job_reuses_required_graph_without_heavy_targets(self):
        args = ['test', '-p', 'oasis7_runtime', '-p', 'oasis7_node', '--tests',
                '--features', 'oasis7_runtime/test_tier_required', '--no-run']
        isolated_args = ['test', '-p', 'oasis7_launcher_backend', '--tests',
                         '--features', 'oasis7_launcher_backend/test_tier_required', '--no-run']
        snap_args = ['test', '-p', 'oasis7_legacy_viewer_host', '--lib', '--no-run']
        with patch.object(artifacts, 'validate_plan_identity') as validate, \
             patch.object(artifacts, 'build_variants', return_value=[
                 ('required', args, ['oasis7_runtime/test_tier_required']),
                 ('required-isolated-oasis7_launcher_backend', isolated_args,
                  ['oasis7_launcher_backend/test_tier_required']),
                 ('viewer-snapshot-tests', snap_args, []),
                 ('required-full-fast-8', ['test', '--lib'], [])]) as variants, \
             patch.object(artifacts, 'load_ordinary_artifact_isolated_packages', return_value=[]), \
             patch.object(artifacts, 'native_worker_host', return_value=True), \
             patch.object(artifacts, 'run_trusted_prewarm') as warm:
            artifacts.warm_ordinary_dependencies({})
            validate.assert_called_once_with({})
            called_variants = [c.args[0] for c in warm.call_args_list]
            self.assertIn('required', called_variants)
            self.assertIn('required-isolated-oasis7_launcher_backend', called_variants)
            self.assertIn('viewer-snapshot-tests', called_variants)
            self.assertIn(artifacts._WASM_WORKER_LOGICAL, called_variants)
            for call in warm.call_args_list:
                self.assertNotIn('--tests', call.args[1])
                self.assertNotIn('--no-run', call.args[1])
                self.assertEqual(call.args[1][0], 'build')
            req_warm_args = next(c.args[1] for c in warm.call_args_list if c.args[0] == 'required')
            self.assertIn('oasis7_runtime', req_warm_args)
            self.assertIn('oasis7_node', req_warm_args)
            variants.return_value = []
            warm.reset_mock()
            with self.assertRaisesRegex(ValueError, 'non-empty'):
                artifacts.warm_ordinary_dependencies({})
            warm.assert_not_called()

    def test_build_applies_limit_to_actual_spawn_and_records_original_exit(self):
        required = ['oasis7_runtime/test_tier_required']
        for variant, extra_pkgs, selector, features, expected_jobs, expected_prewarm_jobs in (
            ('required', [], ['--tests'], required, '1', ['4', '3']),
            ('required', ['-p', 'oasis7_ops_tools'], ['--tests'], required, '1', ['4', '3']),
            ('required', [], ['--tests', '-j2'], required, '4', []),
            ('required', [], ['--test', 'incremental_full_scales'], required, '4', []),
            ('required-fast-0', [], ['--lib', '--no-default-features'], [], '1', []),
            ('required-full-fast-8', [], ['--test', 'pr_fast_runtime', '--test', 'pr_fast_incremental',
                                          '--lib', '--no-default-features'], [], '1', []),
        ):
            args = ['test', '-p', 'oasis7_runtime', *extra_pkgs, *selector]
            if features:
                args += ['--features', ','.join(features)]
            args += ['--no-run']
            environment = self.standard_candidate | {'CARGO_BUILD_JOBS': '4', 'RUSTC_WORKSPACE_WRAPPER': ''}
            out = io.StringIO()
            with self.subTest(variant=variant, extra_pkgs=extra_pkgs, selector=selector), tempfile.TemporaryDirectory() as work, \
                 patch.dict(os.environ, environment), \
                 patch.object(artifacts, 'build_variants', return_value=[(variant, args, features)]), \
                 patch.object(artifacts, 'visible_build_memory', return_value={'memory.events.oom_kill': 2, 'memory.peak': 12345}), \
                 patch.object(artifacts.sys, 'platform', 'linux'), \
                 patch.object(artifacts.shutil, 'which', return_value='/usr/bin/flock'), \
                 patch.object(artifacts.subprocess, 'run', return_value=subprocess.CompletedProcess(['cargo'], 0)) as run_prewarm, \
                 patch.object(artifacts.subprocess, 'Popen') as popen, redirect_stdout(out):
                child = popen.return_value.__enter__.return_value
                child.stdout = ()
                child.wait.return_value = 73
                child.returncode = 73
                with self.assertRaisesRegex(RuntimeError, f'build failed: {variant}'):
                    artifacts.build(Path(work) / 'bundle', 'ordinary')
                self.assertEqual([c.kwargs['env']['CARGO_BUILD_JOBS'] for c in run_prewarm.call_args_list],
                                 expected_prewarm_jobs)
                if expected_prewarm_jobs:
                    self.assertNotIn('--tests', run_prewarm.call_args_list[0].args[0])
                if len(expected_prewarm_jobs) == 2:
                    self.assertEqual(run_prewarm.call_args_list[1].args[0][:3], ['cargo', 'test', '--no-run'])
                    self.assertNotIn('--tests', run_prewarm.call_args_list[1].args[0])
                self.assertEqual(popen.call_args.args[0], [
                    'cargo', *args, '--locked', '--message-format=json-render-diagnostics'])
                child_env = popen.call_args.kwargs['env']
                self.assertEqual(child_env['CARGO_BUILD_JOBS'], expected_jobs)
                self.assertNotIn('RUSTC_WRAPPER', child_env)
                ordinary_env = {key: value for key, value in child_env.items() if key != 'RUSTC_WRAPPER'}
                self.assertEqual(artifacts.compiler_environment(ordinary_env),
                                 artifacts.compiler_environment(artifacts.build_environment('ordinary')))
            receipts = [json.loads(line.split('=', 1)[1]) for line in out.getvalue().splitlines()
                        if line.startswith('ordinary_runtime_libtest_memory=')]
            if expected_jobs == '1':
                serial_receipts = [row for row in receipts if row['compiler_scheduling'] == 'serial_candidate_runtime_libtest']
                self.assertEqual([row['phase'] for row in serial_receipts], ['before', 'after'])
                if expected_prewarm_jobs:
                    prewarm_receipts = [row for row in receipts if row['compiler_scheduling'] == 'trusted_prewarm']
                    self.assertEqual([row['phase'] for row in prewarm_receipts],
                                     ['before', 'after'] * len(expected_prewarm_jobs))
                self.assertEqual(serial_receipts[0]['visible_cgroup'], {'memory.events.oom_kill': 2, 'memory.peak': 12345})
                self.assertEqual(serial_receipts[1]['exit_code'], 73)
                self.assertIsNone(serial_receipts[1]['exclusive_compiler_starts'])
                self.assertIsNone(serial_receipts[1]['exclusive_compiler_owners'])
                self.assertGreaterEqual(serial_receipts[1]['elapsed_seconds'], 0)
            else:
                self.assertEqual([row['phase'] for row in receipts], ['before', 'after'])
                self.assertEqual(receipts[-1]['compiler_scheduling'], 'cargo_default')
                self.assertEqual(receipts[-1]['exit_code'], 73)

    def test_runtime_observer_requires_exact_standalone_command_same_repo_and_policy(self):
        pick = artifacts.ordinary_runtime_observation_policy
        args = ['test', '-p', 'oasis7_runtime', '--lib', '--no-default-features', '--no-run']
        with tempfile.TemporaryDirectory() as work:
            root = Path(work).resolve()
            executor = root / 'scripts' / 'ci-test-artifacts.py'
            scope = executor.with_name('ci-required-scope.json')
            executor.parent.mkdir()
            executor.write_text('# policy fixture')
            scope.write_text('{}')
            for command in (['git', 'init', '-q'], ['git', 'add', 'scripts'],
                            ['git', '-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid',
                             'commit', '-qm', 'policy fixture']):
                subprocess.run(command, cwd=root, check=True)
            policy = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=root, text=True).strip()
            repo, source = 'fixture/observed-repo', 'b' * 40
            plan = dict(execution_profile='pr-fast', fast_plan_version=1, source_sha=source,
                        tested_sha='c' * 40, policy_sha=policy)
            policy_event = root / 'event.json'
            env = self.standard_candidate | dict(GITHUB_EVENT_NAME='pull_request',
                        GITHUB_EVENT_PATH=str(policy_event), GITHUB_REPOSITORY=repo,
                        UNIT_PROFILE_POLICY_SHA=policy, SOURCE_SHA=source)
            change = dict(base=dict(ref='main', sha=policy, repo=dict(full_name=repo)),
                          head=dict(sha=source, repo=dict(full_name=repo)))
            def write_event(pr):
                policy_event.write_text(json.dumps(dict(pull_request=pr)))
            write_event(change)
            with patch.object(artifacts.sys, 'platform', 'linux'), patch.object(artifacts, 'ROOT', root), \
                 patch.object(artifacts, '__file__', str(executor)), \
                 patch.object(artifacts, '_STANDARD_CONTAINER_EVENT_PATH', policy_event):
                self.assertEqual(pick('ordinary', args, [], env, plan, 'required-fast-0'), policy)
                for c, a, f, e, d, v in (
                    ('formal', args, [], env, plan, 'required-fast-0'),
                    ('ordinary', args, ['test_tier_full'], env, plan, 'required-fast-0'),
                    ('ordinary', args + ['--jobs', '1'], [], env, plan, 'required-fast-0'),
                    ('ordinary', args, [], env | {'GITHUB_JOB': 'oasis7-test-build-trusted'}, plan, 'required-fast-0'),
                    ('ordinary', args, [], env | {'ORDINARY_RUNTIME_LIBTEST_STANDARD_RUNNER': 'false'}, plan, 'required-fast-0'),
                    ('ordinary', args, [], env | {'GITHUB_EVENT_NAME': 'workflow_dispatch'}, plan, 'required-fast-0'),
                    ('ordinary', args, [], env, plan | {'execution_profile': 'candidate-full'}, 'required-fast-0'),
                    ('ordinary', args, [], env, plan | {'execution_profile': 'main-fast'}, 'required-fast-0'),
                    ('ordinary', args, [], env, plan | {'fast_plan_version': True}, 'required-fast-0'),
                    ('ordinary', args, [], env, plan | {'tested_sha': None}, 'required-fast-0'),
                    ('ordinary', args, [], env, plan, 'required-full-fast-0'),
                    ('ordinary', args, [], env | {'GITHUB_EVENT_PATH': './event.json'}, plan, 'required-fast-0'),
                    ('ordinary', args, [], env | {'SOURCE_SHA': 'd' * 40}, plan, 'required-fast-0'),
                    ('ordinary', args, [], env, plan, '../required-fast-0'),
                ):
                    self.assertIsNone(pick(c, a, f, e, d, v))
                for affected, key, value in (
                        ('head', 'repo', {'full_name': 'fixture/fork'}),
                        ('head', 'sha', 'd' * 40),
                        ('base', 'repo', {'full_name': 'fixture/other-repo'}),
                        ('base', 'ref', 'not-main'),
                        ('base', 'sha', 'e' * 40)):
                    write_event(change | {affected: change[affected] | {key: value}})
                    self.assertIsNone(pick('ordinary', args, [], env, plan, 'required-fast-0'))
                write_event(change)
                for path in (executor, scope):
                    original = path.read_bytes()
                    path.write_text('candidate changes checked-out authority')
                    self.assertIsNone(pick('ordinary', args, [], env, plan, 'required-fast-0'))
                    path.write_bytes(original)
                with patch.dict(artifacts._DEFAULT_SCOPE_CONFIG,
                                ordinary_standard_candidate_single_job_libtest_packages=['oasis7_chain_runtime','foreign']):
                    self.assertIsNone(pick('ordinary', args, [], env, plan, 'required-fast-0'))
                real_event = policy_event.rename(root / 'elsewhere.json')
                policy_event.symlink_to(real_event)
                self.assertIsNone(pick('ordinary', args, [], env, plan, 'required-fast-0'))
                policy_event.unlink()
                policy_event.write_bytes(b' ' * (1024 * 1024 + 1))
                self.assertIsNone(pick('ordinary', args, [], env, plan, 'required-fast-0'))

    def test_runtime_monitor_reads_trusted_git_blob_not_the_candidate_sibling(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            source = root / 'scripts' / 'package-ecs-resource-monitor.py'
            source.parent.mkdir()
            subprocess.run(['git','init','-q'],cwd=root,check=True)
            def commit(source_bytes):
                source.write_bytes(source_bytes)
                subprocess.run(['git','add','scripts'],cwd=root,check=True)
                subprocess.run(['git','-c','user.name=Fixture','-c','user.email=fixture@example.invalid',
                                'commit','-qm','fixture'],cwd=root,check=True)
                return subprocess.check_output(['git','rev-parse','HEAD'],cwd=root,text=True).strip()
            legacy = commit(b'# no protocol here\n')
            trusted_body = b'# --aggregate-process-tree\nprint("trusted aggregate")\n'
            policy = commit(trusted_body)
            poisoned = commit(b'# --aggregate-process-tree\x00\n')
            huge = commit(b'# --aggregate-process-tree\n' + b'x' * 65536)
            source.unlink()
            source.symlink_to('policy-from-candidate')
            subprocess.run(['git','add','scripts'],cwd=root,check=True)
            subprocess.run(['git','-c','user.name=Fixture','-c','user.email=fixture@example.invalid',
                            'commit','-qm','symlink'],cwd=root,check=True)
            symlink = subprocess.check_output(['git','rev-parse','HEAD'],cwd=root,text=True).strip()
            self.assertEqual(artifacts.committed_runtime_monitor(policy, root), trusted_body.decode('ascii'))
            for ref in (legacy, poisoned, huge, symlink, 'HEAD', 'b' * 40):
                self.assertIsNone(artifacts.committed_runtime_monitor(ref, root))

    def test_runtime_observer_does_not_scan_or_copy_sampled_unit_timing_html(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            sampled_html = root / 'cargo-timings'
            sampled_html.mkdir()
            generated_html = sampled_html / 'cargo-timing-current.html'
            generated_html.write_text('initial profile')
            with patch.object(artifacts, 'committed_runtime_monitor', return_value='trusted'), \
                 patch.object(Path, 'glob', side_effect=AssertionError('Runtime observer scanned timing files')), \
                 patch.object(artifacts.shutil, 'copy2', side_effect=AssertionError('Runtime observer copied timing HTML')), \
                 artifacts.BuildObservation('required-fast-0', root / 'targeted', sampled_html, runtime_policy_sha='a' * 40) as observation:
                generated_html.write_text('updated ordinary unit timing')
                self.assertIsNone(observation.timing_directory)
            evidence = json.loads((root / 'targeted' / 'build.json').read_text())
            self.assertEqual(evidence['timings'], [])
            self.assertFalse((root / 'targeted' / generated_html.name).exists())
            with artifacts.BuildObservation('required', root / 'explicit', sampled_html):
                generated_html.write_text('updated explicit diagnostic timing')
            self.assertEqual((root / 'explicit' / 'required' / generated_html.name).read_bytes(),
                             generated_html.read_bytes())

    def test_runtime_observer_unavailable_preserves_build_command_failure_and_unit_timings(self):
        variant = 'required-fast-0'
        args = ['test', '-p', 'oasis7_runtime', '--lib', '--no-default-features', '--no-run']
        chosen_policy = 'a' * 40
        plan = dict(execution_profile='pr-fast', policy_sha=chosen_policy)
        for policy, body in ((None, None), (chosen_policy, None), (chosen_policy, 'trusted')):
            enabled = policy is not None and body is not None
            with self.subTest(policy=policy, available=body is not None), tempfile.TemporaryDirectory() as work:
                temp = Path(work).resolve()
                env = self.standard_candidate | {'CARGO_BUILD_JOBS': '1'}
                out = io.StringIO()
                with patch.dict(os.environ, env), patch.object(artifacts.sys, 'platform', 'linux'), \
                     patch.object(artifacts, 'build_variants', return_value=[(variant, args, [])]), \
                     patch.object(artifacts, 'ordinary_runtime_observation_policy', return_value=policy), \
                     patch.object(artifacts, 'committed_runtime_monitor', return_value=body) as load, \
                     patch.object(artifacts.subprocess, 'Popen') as popen, \
                     patch.object(artifacts, 'UnitProfile', autospec=True) as profiles, redirect_stdout(out):
                    profile = profiles.return_value
                    profile.timing = object()
                    child = popen.return_value.__enter__.return_value
                    child.stdout = ()
                    child.wait.return_value = child.returncode = 73
                    child.pid = 123
                    popen.side_effect = [popen.return_value, FileNotFoundError('observer unavailable')]
                    with self.assertRaisesRegex(RuntimeError, 'build failed: required-fast-0'):
                        artifacts.build(temp / 'bundle', 'ordinary', plan=plan, unit_profile=profile)
                    self.assertEqual(popen.call_args_list[0].args[0],
                                     ['cargo', *args, '--locked', '--message-format=json-render-diagnostics', '--timings'])
                    self.assertEqual(popen.call_args_list[0].kwargs['env']['CARGO_BUILD_JOBS'], '1')
                    profile.end.assert_called_once_with(73)
                    self.assertEqual(popen.call_count, 2 if enabled else 1)
                    self.assertEqual(load.call_count, int(policy == chosen_policy))
                    reports = [json.loads(line.split('=', 1)[1]) for line in out.getvalue().splitlines()
                               if line.startswith('native_build_end=')]
                    if enabled:
                        call = popen.call_args.args[0]
                        self.assertEqual(call[:5], [sys.executable, '-I', '-c', 'trusted', '--aggregate-process-tree'])
                        self.assertFalse(Path(call[call.index('--out') + 1]).parent.exists())
                        evidence, = reports
                        self.assertEqual((evidence['status'], evidence['cargo_exit_code']), ('failure', 73))
                        self.assertEqual(evidence['timings'], [])
                    else:
                        self.assertFalse(reports)

    def test_runtime_observer_cleanup_failure_preserves_success_and_failure(self):
        args = ['test', '-p', 'oasis7_runtime', '--lib', '--no-default-features', '--no-run']
        variant, policy = 'required-fast-0', 'a' * 40
        for cargo_exit in (0, 73):
            with self.subTest(cargo_exit=cargo_exit), tempfile.TemporaryDirectory() as work:
                root = Path(work)
                scratch = root / 'observer'
                scratch.mkdir()
                bundle = root / 'bundle'
                env = self.standard_candidate | {'CARGO_BUILD_JOBS': '1',
                    'ORDINARY_BUILD_IMAGE': 'ghcr.io/nil-studio/oasis7/ci-rust-ordinary-builder@sha256:' + 'a' * 64}
                out = io.StringIO()
                with patch.dict(os.environ, env), patch.object(artifacts.sys, 'platform', 'linux'), \
                     patch.object(artifacts, 'build_variants', return_value=[(variant, args, [])]), \
                     patch.object(artifacts, 'ordinary_runtime_observation_policy', return_value=policy), \
                     patch.object(artifacts, 'committed_runtime_monitor', return_value='trusted'), \
                     patch.object(artifacts.tempfile, 'mkdtemp', return_value=str(scratch)), \
                     patch.object(artifacts.subprocess, 'Popen') as spawn, \
                     patch.object(artifacts, 'output', side_effect=lambda args: 'host: fixture' if '-vV' in args else 'a' * 40), \
                     patch.object(artifacts, 'formal_configuration', return_value={}), redirect_stdout(out):
                    cargo_wrapper, observer = spawn.return_value, spawn.return_value.observer
                    cargo = cargo_wrapper.__enter__.return_value
                    cargo.stdout = ()
                    cargo.wait.return_value = cargo.returncode = cargo_exit
                    cargo.pid = 123
                    observer.poll.return_value = None
                    observer.returncode = 0
                    spawn.side_effect = [cargo_wrapper, observer]
                    def fail_cleanup(path, *_args, **_kwargs):
                        self.assertEqual(Path(path), scratch)
                        observer.terminate.assert_called_once()
                        observer.wait.assert_called_once_with(timeout=3)
                        self.assertTrue((scratch / 'metrics' / 'build.json').is_file())
                        raise PermissionError('simulated cleanup failure')
                    with patch.object(artifacts.shutil, 'rmtree', side_effect=fail_cleanup) as discard:
                        if cargo_exit:
                            with self.assertRaisesRegex(RuntimeError, 'build failed: required-fast-0'):
                                artifacts.build(bundle, 'ordinary')
                            self.assertFalse((bundle / 'manifest.json').exists())
                        else:
                            artifacts.build(bundle, 'ordinary')
                            self.assertEqual(json.loads((bundle / 'manifest.json').read_text())['scope'], 'ordinary')
                        discard.assert_called_once_with(scratch)
                status = json.loads((scratch / 'metrics' / 'build.json').read_text())
                self.assertEqual(status['cargo_exit_code'], cargo_exit)
                self.assertEqual(status['status'], 'failure' if cargo_exit else 'success')

    def test_runtime_compiler_keeps_serial_fallback(self):
        with ExitStack() as resources, patch.object(artifacts.shutil, 'which', return_value=None):
            env, scheduling = artifacts.ordinary_runtime_compiler_environment(
                {}, resources)
        self.assertEqual(scheduling, 'serial_fallback')
        self.assertEqual(env, {'CARGO_BUILD_JOBS': '1'})

    @unittest.skipUnless(sys.platform == 'linux' and shutil.which('flock'), 'requires Linux flock')
    def test_runtime_library_tests_drain_compilers_without_serializing_normal_units(self):
        import fcntl

        with tempfile.TemporaryDirectory() as work, ExitStack() as resources:
            root = Path(work)
            fake_rustc = root / 'fake-rustc.py'
            fake_rustc.write_text(
                'import os, time\nfrom pathlib import Path\n'
                'p = Path(os.environ["PROBE"])\n'
                'p.with_suffix(".started").touch()\n'
                'deadline = time.monotonic() + 15\n'
                'while not p.with_suffix(".release").exists():\n'
                '    if time.monotonic() >= deadline: raise SystemExit(98)\n'
                '    time.sleep(0.01)\n'
                'raise SystemExit(int(os.environ.get("PROBE_EXIT", "0")))\n',
                encoding='utf-8')
            env, scheduling = artifacts.ordinary_runtime_compiler_environment(
                dict(os.environ, CARGO_BUILD_JOBS='2', RUSTC_WORKSPACE_WRAPPER=''), resources)
            jobs = {}

            def start(name, package, crate, *args, exit_code=0):
                jobs[name] = subprocess.Popen(
                    [env['RUSTC_WRAPPER'], sys.executable, str(fake_rustc), '--crate-name', crate, *args],
                    env=env | {'CARGO_PKG_NAME': package, 'PROBE': str(root / name),
                               'PROBE_EXIT': str(exit_code)})

            def wait_for(predicate):
                deadline = time.monotonic() + 8
                while not predicate():
                    self.assertLess(time.monotonic(), deadline, 'compiler gate did not advance')
                    self.assertTrue(all(job.poll() is None or job.poll() in (0, 23)
                                        for job in jobs.values()))
                    time.sleep(0.01)

            def started(name):
                return (root / (name + '.started')).exists()

            def release(name):
                (root / (name + '.release')).touch()

            def turnstile_closed():
                with (Path(env['OASIS7_ORDINARY_RUSTC_GATE_DIR']) / 'admit').open('rb') as stream:
                    try:
                        fcntl.flock(stream, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    except BlockingIOError:
                        return True
                    return False

            try:
                # The Runtime library itself and a different integration
                # harness must still be able to compile together.
                start('runtime', 'oasis7_runtime', 'oasis7_runtime')
                start('integration', 'oasis7_runtime', 'pr_fast_runtime', '--test')
                wait_for(lambda: started('runtime') and started('integration'))
                start('heavy', 'oasis7_runtime', 'oasis7_runtime', '--test', exit_code=23)
                wait_for(turnstile_closed)
                start('later', 'oasis7_chain_runtime', 'oasis7_chain_runtime', '--test')
                self.assertFalse(started('heavy'))
                release('runtime')
                self.assertEqual(jobs['runtime'].wait(timeout=5), 0)
                self.assertFalse(started('heavy'))
                release('integration')
                wait_for(lambda: started('heavy'))
                self.assertFalse(started('later'))
                release('heavy')
                self.assertEqual(jobs['heavy'].wait(timeout=5), 23)
                wait_for(lambda: started('later'))
                release('later')
                self.assertEqual(jobs['later'].wait(timeout=5), 0)
                self.assertEqual(artifacts.ordinary_runtime_exclusive_starts(env, scheduling), 2)
                self.assertEqual(artifacts.ordinary_runtime_exclusive_owners(env, scheduling, 2),
                                 ['oasis7_runtime', 'oasis7_chain_runtime'])
            finally:
                for name in jobs:
                    release(name)
                for job in jobs.values():
                    if job.poll() is None:
                        job.kill()
                    job.wait(timeout=5)

    @unittest.skipUnless(sys.platform == 'linux' and shutil.which('flock'), 'requires Linux flock')
    def test_real_cargo_graph_preserves_artifact_targets_and_marks_only_runtime_libtest(self):
        with tempfile.TemporaryDirectory() as work, ExitStack() as resources:
            root = Path(work)
            (root / 'src').mkdir()
            (root / 'tests').mkdir()
            (root / 'Cargo.toml').write_text(
                '[package]\nname="oasis7_runtime"\nversion="0.1.0"\nedition="2021"\n'
                '[features]\ntest_tier_required=[]\n', encoding='utf-8')
            (root / 'src/lib.rs').write_text(
                '#[test] fn lib_case() { assert!(cfg!(feature = "test_tier_required")); }\n',
                encoding='utf-8')
            (root / 'tests/integration.rs').write_text('#[test] fn integration_case() {}\n', encoding='utf-8')
            plain = dict(os.environ, CARGO_BUILD_JOBS='1', RUSTC_WORKSPACE_WRAPPER='')
            plain.pop('RUSTC_WRAPPER', None)
            env, scheduling = artifacts.ordinary_runtime_compiler_environment(
                plain | {'CARGO_BUILD_JOBS': '2'}, resources)
            subprocess.run(['cargo', 'generate-lockfile', '--offline'], cwd=root, check=True, env=plain)
            args = ['cargo', 'build', '--tests', '--features', 'test_tier_required', '--locked',
                    '--offline', '--message-format=json']

            def build(environment, target):
                log = subprocess.check_output(args, cwd=root, text=True,
                                              env=environment | {'CARGO_TARGET_DIR': str(root / target)})
                return [json.loads(line) for line in log.splitlines()
                        if json.loads(line).get('reason') == 'compiler-artifact']

            baseline = build(plain, 'baseline')
            isolated = build(env, 'isolated')
            self.assertEqual(artifacts.ordinary_runtime_exclusive_starts(env, scheduling), 1)
            identity = lambda rows: sorted(
                (r['target']['name'], r['target']['kind'], r['features'], r['profile']['test'])
                for r in rows)
            self.assertEqual(identity(baseline), identity(isolated))
            executables = [r['executable'] for r in isolated if r['executable'] and r['profile']['test']]
            self.assertEqual(len(executables), 2)
            for executable in executables:
                subprocess.run([executable], cwd=root, check=True)
            warm = build(plain, 'isolated')
            self.assertTrue(all(r['fresh'] for r in warm))
            self.assertEqual(identity(isolated), identity(warm))

    def test_exclusive_owner_diagnostics_reject_incomplete_unknown_and_oversized_records(self):
        with tempfile.TemporaryDirectory() as work:
            env = {'OASIS7_ORDINARY_RUSTC_GATE_DIR': work}
            policy = 'exclusive_runtime_libtest'
            path = Path(work) / 'libtest-owners'
            pick = artifacts.ordinary_runtime_exclusive_owners
            self.assertEqual(pick(env, policy, 0), [])
            self.assertIsNone(pick(env, policy, 1))
            for raw in (b'oasis7_runtime', b'unknown\n', b'oasis7_runtime\n' * 300, b'\xff\n'):
                path.write_bytes(raw)
                self.assertIsNone(pick(env, policy, 1))
            path.write_bytes(b'oasis7_runtime\noasis7_chain_runtime\n')
            self.assertIsNone(pick(env, policy, 1))
            self.assertIsNone(pick(env, 'serial_fallback', 2))
            self.assertEqual(pick(env, policy, 2), ['oasis7_runtime', 'oasis7_chain_runtime'])
            path.unlink()
            target = Path(work) / 'outside-record'
            target.write_bytes(b'oasis7_runtime\n')
            path.symlink_to(target)
            self.assertIsNone(pick(env, policy, 1))

    def test_visible_build_memory_stat_is_independent_of_events(self):
        with tempfile.TemporaryDirectory() as work:
            cgroup = Path(work)
            (cgroup / 'memory.stat').write_text(
                'anon 4096\nfile 8192\ninactive_file 1024\nactive_file -1\n'
                'kernel invalid\nshmem 256\nunknown 99\n')
            self.assertEqual(artifacts.visible_build_memory(cgroup), {
                'memory.stat.anon': 4096, 'memory.stat.file': 8192,
                'memory.stat.inactive_file': 1024, 'memory.stat.shmem': 256,
            })

    def test_visible_build_memory_skips_missing_or_unreadable_fields(self):
        with tempfile.TemporaryDirectory() as work:
            cgroup = Path(work)
            self.assertEqual(artifacts.visible_build_memory(cgroup), {})
            (cgroup / 'memory.max').write_text('max\n')
            (cgroup / 'memory.current').write_text('1024\n')
            (cgroup / 'memory.peak').write_bytes(b'\xff')
            (cgroup / 'memory.events').write_text('oom 3\noom_kill 2\noom_group_kill invalid\nunknown 15\n')
            self.assertEqual(artifacts.visible_build_memory(cgroup), {
                'memory.max': 'max', 'memory.current': 1024,
                'memory.events.oom': 3, 'memory.events.oom_kill': 2,
            })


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
                trusted = artifacts.build_environment('ordinary') | OrdinaryRuntimeLibtestBuildTests.standard_trusted
                with patch.object(artifacts, 'build_environment', return_value=trusted), \
                     redirect_stdout(io.StringIO()) as log:
                    artifacts.build(batched, 'ordinary', plan=plan)
                rows = [json.loads(line.split('=', 1)[1]) for line in log.getvalue().splitlines()
                        if line.startswith('ordinary_runtime_libtest_memory=')]
                mixed = [row for row in rows if row['variant'] == 'required-full-fast-0']
                self.assertEqual([row['phase'] for row in mixed], ['before', 'after'])
                self.assertEqual(mixed[-1]['cargo_build_jobs'], 1)
                self.assertEqual(mixed[-1]['exit_code'], 0)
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


class OrdinaryCandidateShardingAndSlowTailTests(unittest.TestCase):
    def test_inline_runtime_fast_libtest_bounds_cargo_without_changing_other_builds(self):
        env = {'GITHUB_JOB': 'oasis7-required', 'ORDINARY_PARTITION': 'all',
               'ImageOS': 'ubuntu24', 'ORDINARY_BUILD_IMAGE': 'sha256:ordinary-image'}
        args = ['test', '-p', 'oasis7_runtime', '--lib', '--no-default-features', '--no-run']

        def limited(command=args, context=env, variant='required-fast-0'):
            return artifacts.limit_ordinary_runtime_libtest_jobs(
                'ordinary', command, [], context, variant=variant)

        self.assertTrue(limited())
        with ExitStack() as stack:
            bounded, policy = artifacts.ordinary_runtime_compiler_environment(env, stack, args=args)
        self.assertEqual(policy, 'serial_inline_runtime_libtest')
        self.assertEqual(bounded, {**env, 'CARGO_BUILD_JOBS': '1'})
        self.assertNotIn('CARGO_BUILD_JOBS', env)
        self.assertFalse(limited(args + ['--jobs=2']))
        self.assertFalse(limited(['test', '-p', 'oasis7_chain_runtime', '--lib']))
        self.assertFalse(limited(context={**env, 'ORDINARY_PARTITION': 'native-0'}))
        self.assertFalse(limited(variant='required'))

        for package, jobs, image in [
            ('oasis7_runtime', '1', True), ('oasis7_runtime', '1', False),
            ('oasis7_chain_runtime', '4', True), ('oasis7_chain_runtime', '4', False),
        ]:
            with self.subTest(package=package, image=image):
                target = fast_target(package=package, target_kind='lib', target_name=package,
                                     features=[], cases=['world::tests::example'])
                plan = fast_target_selection([target])
                plan['oasis7_required_packages'] = [package]
                plan['oasis7_required_wasm_packages'] = []
                # Exercise the real inventory, partition and variant selection through Cargo dispatch.
                with tempfile.TemporaryDirectory() as work, \
                     patch.dict(os.environ, env | {'CARGO_BUILD_JOBS': '4', 'SOURCE_SHA': 'source'}), \
                     patch.object(artifacts, 'output', return_value='tested'), \
                     patch.object(artifacts.subprocess, 'run') as prewarm, \
                     patch.object(artifacts.subprocess, 'Popen') as popen, redirect_stdout(io.StringIO()):
                    if not image:
                        os.environ.pop('ORDINARY_BUILD_IMAGE', None)
                    # ci-tests.sh omits --ordinary-partition for the all partition.
                    child = popen.return_value.__enter__.return_value
                    child.stdout = ()
                    child.wait.return_value = child.returncode = 73
                    with self.assertRaisesRegex(RuntimeError, 'build failed: required-fast-0'):
                        artifacts.build(Path(work) / 'bundle', 'ordinary', plan=plan)
                    prewarm.assert_not_called()
                    popen.assert_called_once()
                    self.assertEqual(popen.call_args.kwargs['env']['CARGO_BUILD_JOBS'], jobs)
                    self.assertEqual(os.environ['CARGO_BUILD_JOBS'], '4')
                    self.assertIn('--no-default-features', popen.call_args.args[0])
                    self.assertIn(package, popen.call_args.args[0])

    def test_workspace_candidate_compiler_environment_bounds_non_runtime_to_two_jobs(self):
        rt_pkg = artifacts._DEFAULT_SCOPE_CONFIG['ordinary_runtime_observer_package']
        chain_pkg = artifacts._PRIMARY_RUNTIME_PACKAGE
        ws_env = {
            'GITHUB_JOB': 'oasis7-test-build-candidate-workspace',
            'ORDINARY_RUNTIME_LIBTEST_STANDARD_RUNNER': 'true',
            'ORDINARY_BUILD_IMAGE': 'sha256:ordinary-image',
            'OASIS7_FORBID_ORDINARY_DOCKER_WASM': '1',
        }
        self.assertTrue(artifacts.limit_ordinary_runtime_libtest_jobs(
            'ordinary', ['test', '-p', chain_pkg, '--tests', '--no-run'],
            [f'{chain_pkg}/test_tier_required'], ws_env))
        with ExitStack() as stack:
            bounded, policy = artifacts.ordinary_runtime_compiler_environment(
                ws_env, stack, args=['test', '-p', chain_pkg, '--tests', '--no-run'])
            self.assertEqual(policy, 'bounded_candidate_workspace_libtest')
            self.assertEqual(bounded['CARGO_BUILD_JOBS'], '2')
            self.assertNotIn('RUSTC_WRAPPER', bounded)

            capped, policy = artifacts.ordinary_runtime_compiler_environment(
                {**ws_env, 'CARGO_BUILD_JOBS': '1'}, stack,
                args=['test', '-p', chain_pkg, '--tests', '--no-run'])
            self.assertEqual(policy, 'serial_candidate_runtime_libtest')
            self.assertEqual(capped['CARGO_BUILD_JOBS'], '1')

            rt_serial, policy = artifacts.ordinary_runtime_compiler_environment(
                ws_env, stack, args=['test', '-p', rt_pkg, '--tests', '--no-run'])
            self.assertEqual(policy, 'serial_candidate_runtime_libtest')
            self.assertEqual(rt_serial['CARGO_BUILD_JOBS'], '1')

            omitted_serial, policy = artifacts.ordinary_runtime_compiler_environment(ws_env, stack)
            self.assertEqual(policy, 'serial_candidate_runtime_libtest')
            self.assertEqual(omitted_serial['CARGO_BUILD_JOBS'], '1')

    def test_candidate_shards_build_pack_merge_parity_and_fail_closed_guards(self):
        rt_pkg = artifacts._DEFAULT_SCOPE_CONFIG['ordinary_runtime_observer_package']
        chain_pkg = artifacts._PRIMARY_RUNTIME_PACKAGE
        viewer_spec = artifacts._DEFAULT_SCOPE_CONFIG['artifact_build_contracts']['viewer_binary']
        viewer_pkg, viewer_bin = viewer_spec['package'], viewer_spec['bin']
        with tempfile.TemporaryDirectory(prefix='o7-cand-shard-') as tmp:
            root = Path(tmp).resolve()
            pkgs = sorted({rt_pkg, chain_pkg, viewer_pkg, 'shared_inc'})
            (root / 'Cargo.toml').write_text(
                '[workspace]\nresolver = "2"\nmembers = ['
                + ', '.join(f'"{p}"' for p in pkgs)
                + ']\n'
            )
            (root / 'shared_inc/src').mkdir(parents=True)
            (root / 'shared_inc/Cargo.toml').write_text(
                '[package]\nname = "shared_inc"\nversion = "0.1.0"\nedition = "2021"\n'
                '[features]\ndefault = []\ntest_support = []\n'
            )
            (root / 'shared_inc/src/lib.rs').write_text(
                '#[cfg(feature = "test_support")]\npub fn helper() -> u32 { 7 }\n'
                'pub fn base() -> u32 { 1 }\n'
            )
            (root / rt_pkg / 'src').mkdir(parents=True)
            (root / rt_pkg / 'tests').mkdir(parents=True)
            (root / rt_pkg / 'Cargo.toml').write_text(
                f'[package]\nname = "{rt_pkg}"\nversion = "0.1.0"\nedition = "2021"\n'
                '[dependencies]\nshared_inc = { path = "../shared_inc" }\n'
                '[features]\ndefault = []\ntest_support = ["shared_inc/test_support"]\ntest_tier_required = []\n'
            )
            (root / rt_pkg / 'src/lib.rs').write_text(
                'pub fn rt_val() -> u32 { shared_inc::base() }\n'
                '#[cfg(feature = "test_support")]\npub fn rt_test_helper() -> u32 { shared_inc::helper() }\n'
                '#[cfg(test)]\nmod tests {\n'
                '    #[test]\n    fn rt_unit() {\n'
                '        assert_eq!(super::rt_val(), 1);\n'
                '        #[cfg(feature = "test_support")]\n'
                '        assert_eq!(super::rt_test_helper(), 7);\n'
                '    }\n}\n'
            )
            (root / rt_pkg / 'tests/rt_integ.rs').write_text(
                f'#[test]\nfn rt_integ_case() {{ assert_eq!({rt_pkg}::rt_val(), 1); }}\n'
            )
            if chain_pkg != viewer_pkg:
                (root / chain_pkg / 'src').mkdir(parents=True)
                (root / chain_pkg / 'Cargo.toml').write_text(
                    f'[package]\nname = "{chain_pkg}"\nversion = "0.1.0"\nedition = "2021"\n'
                    f'[dependencies]\n{rt_pkg} = {{ path = "../{rt_pkg}" }}\n'
                    f'[dev-dependencies]\n{rt_pkg} = {{ path = "../{rt_pkg}", features = ["test_support"] }}\n'
                    '[features]\ndefault = []\ntest_tier_required = []\n'
                )
                (root / chain_pkg / 'src/lib.rs').write_text(
                    '#[cfg(test)]\nmod tests {\n'
                    f'    #[test]\n    fn chain_unit_a() {{ assert_eq!({rt_pkg}::rt_test_helper(), 7); }}\n'
                    f'    #[test]\n    fn chain_unit_b() {{ assert_eq!({rt_pkg}::rt_val(), 1); }}\n'
                    '}\n'
                )
            (root / viewer_pkg / 'src/bin').mkdir(parents=True, exist_ok=True)
            viewer_deps = (
                f'[dependencies]\n{rt_pkg} = {{ path = "../{rt_pkg}" }}\n'
                f'[dev-dependencies]\n{rt_pkg} = {{ path = "../{rt_pkg}", features = ["test_support"] }}\n'
            )
            (root / viewer_pkg / 'Cargo.toml').write_text(
                f'[package]\nname = "{viewer_pkg}"\nversion = "0.1.0"\nedition = "2021"\n'
                + viewer_deps
                + '[features]\ndefault = []\ntest_tier_required = []\n'
            )
            (root / viewer_pkg / 'src/lib.rs').write_text(
                '#[cfg(test)]\nmod tests {\n'
                f'    #[test]\n    fn viewer_unit() {{ assert_eq!({rt_pkg}::rt_test_helper(), 7); }}\n'
                f'    #[test]\n    fn viewer_unit_b() {{ assert_eq!({rt_pkg}::rt_val(), 1); }}\n'
                '}\n'
            )
            (root / viewer_pkg / 'src/bin' / f'{viewer_bin}.rs').write_text('fn main() {}\n')

            subprocess.run(['git', 'init', '-q'], cwd=root, check=True)
            subprocess.run(['git', 'config', 'user.email', 'ci@example.com'], cwd=root, check=True)
            subprocess.run(['git', 'config', 'user.name', 'CI'], cwd=root, check=True)
            config = root / 'ci-formal-process-suites.json'
            config.write_text(json.dumps({'version': 1, 'shards': {}, 'suites': {}, 'binary_dependencies': {}, 'script_dependencies': {}}))
            subprocess.run(['cargo', 'generate-lockfile', '--offline'], cwd=root, check=True)
            subprocess.run(['git', 'add', '.'], cwd=root, check=True)
            subprocess.run(['git', 'commit', '-qm', 'fixture'], cwd=root, check=True)
            sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=root, text=True).strip()

            req_pkgs = sorted({rt_pkg, chain_pkg, viewer_pkg})
            req_feats = [f'{p}/test_tier_required' for p in req_pkgs]
            costs = {
                'version': 1,
                'fallback_ms': 5000,
                'evidence': {
                    'run_id': 1, 'run_attempt': 1,
                    'source_sha': sha, 'tested_sha': sha, 'policy_sha': sha,
                },
                'harnesses': [
                    {
                        'package': rt_pkg, 'target_kind': 'lib', 'target_name': rt_pkg,
                        'variant': 'required', 'mode': 'batch', 'selector': '', 'elapsed_ms': 10000,
                    },
                ],
            }
            plan = {
                'fast_plan_version': 1,
                'execution_profile': 'pr-fast',
                'scope': 'targeted',
                'test_policy_changed': False,
                'groups': ['oasis7_required'],
                'oasis7_required_packages': req_pkgs,
                'oasis7_required_wasm_packages': [],
                'ordinary_artifact_partition_version': 2,
                'ordinary_artifact_delivery_version': 2,
                'ordinary_dynamic_partition_version': 1,
                'ordinary_universal_sharding_version': 1,
                'ordinary_partitions': ['controls', 'native-0', 'native-1'],
                'ordinary_harness_costs': costs,
                'architecture': {'source': sha, 'tested': sha},
            }
            req_args = [
                *(tok for p in req_pkgs for tok in ('-p', p)),
                '--tests', '--features', ','.join(req_feats),
            ]
            env_vars = {
                'SOURCE_SHA': sha,
                'GITHUB_RUN_ID': '9494',
                'GITHUB_RUN_ATTEMPT': '1',
                'RUST_TOOLCHAIN': '1.96.0',
                'ImageOS': 'ubuntu24',
            }
            with patch.object(artifacts, 'ROOT', root), \
                 patch.object(artifacts, 'CONFIG', config), \
                 patch.object(artifacts, 'required_packages', return_value=req_pkgs), \
                 patch.object(artifacts, 'required_arguments', return_value=req_args), \
                 patch.object(artifacts, 'load_ordinary_artifact_isolated_packages', return_value=frozenset()), \
                 patch.object(artifacts, 'load_legacy_viewer_process_consumers', return_value=frozenset({viewer_pkg})), \
                 patch.object(artifacts, 'package_features', return_value=[f'{viewer_pkg}/test_tier_required']), \
                 patch.object(artifacts, 'preview_provider_required', return_value=False), \
                 patch.object(artifacts.BuiltinTestArtifact, 'required', return_value=False), \
                 patch.dict(os.environ, env_vars, clear=False):
                unsplit_bundle = root / 'bundle-unsplit'
                rt_bundle = root / 'bundle-rt'
                ws_bundle = root / 'bundle-ws'
                rt_archive = root / 'rt-shard.tar.gz'
                ws_archive = root / 'ws-shard.tar.gz'

                artifacts.build(unsplit_bundle, 'ordinary', plan=plan)
                artifacts.build(rt_bundle, 'ordinary', plan=plan, candidate_shard='runtime')
                artifacts.build(ws_bundle, 'ordinary', plan=plan, candidate_shard='workspace')

                # Partial candidate shards must fail closed if consumed directly before merge.
                for partial in (rt_bundle, ws_bundle):
                    with self.assertRaisesRegex(ValueError, 'partial ordinary candidate shard'):
                        artifacts.pack(partial, root / 'illegal.tar.gz', suite='ordinary', plan=plan)
                    with self.assertRaisesRegex(ValueError, 'partial ordinary candidate shard'):
                        artifacts.load(partial, 'ordinary', plan=plan)

                # Trusted cache writer must never build a partial candidate shard.
                with patch.dict(os.environ, GITHUB_JOB='oasis7-test-build-trusted'):
                    with self.assertRaisesRegex(ValueError, 'trusted cache writer cannot build a partial candidate shard'):
                        artifacts.build(root / 'illegal-trusted', 'ordinary', plan=plan, candidate_shard='runtime')

                # Complete ordinary bundle cannot be packed as a partial candidate shard archive.
                with self.assertRaisesRegex(ValueError, 'invalid ordinary candidate shard manifest'):
                    artifacts.pack_ordinary_candidate_shard(unsplit_bundle, root / 'illegal-shard.tar.gz', plan=plan)

                artifacts.pack_ordinary_candidate_shard(rt_bundle, rt_archive, plan=plan)
                artifacts.pack_ordinary_candidate_shard(ws_bundle, ws_archive, plan=plan)

                # Merging same-scope shard into itself (runtime -> runtime or workspace -> workspace) must fail closed.
                same_scope_ws = root / 'bundle-ws-same-scope'
                shutil.copytree(ws_bundle, same_scope_ws)
                with self.assertRaisesRegex(ValueError, 'invalid runtime candidate shard archive manifest'):
                    artifacts.merge_ordinary_candidate_shards(same_scope_ws, ws_archive, plan=plan)

                # Empty expected_peer_attempt (e.g. unbound env var fallback) must fail closed.
                empty_attempt_ws = root / 'bundle-ws-empty-attempt'
                shutil.copytree(ws_bundle, empty_attempt_ws)
                with self.assertRaisesRegex(ValueError, 'invalid expected peer producer attempt'):
                    artifacts.merge_ordinary_candidate_shards(
                        empty_attempt_ws, rt_archive, plan=plan, expected_peer_attempt='')

                # Identity mismatch (e.g. different run_id or compiler_environment) must fail closed without corrupting input archive.
                bad_ws_copy = root / 'bundle-ws-bad-id'
                shutil.copytree(ws_bundle, bad_ws_copy)
                with patch.dict(os.environ, GITHUB_RUN_ID='9999'):
                    with self.assertRaisesRegex(ValueError, 'identity mismatch: producer_run_id'):
                        artifacts.merge_ordinary_candidate_shards(bad_ws_copy, rt_archive, plan=plan)

                bad_rt_env = root / 'bundle-rt-bad-env'
                shutil.copytree(rt_bundle, bad_rt_env)
                with patch.dict(os.environ, RUSTFLAGS='-C debuginfo=2'):
                    with self.assertRaisesRegex(ValueError, 'identity mismatch: compiler_environment'):
                        artifacts.merge_ordinary_candidate_shards(bad_rt_env, ws_archive, plan=plan)

                # Tampered binary bytes in shard archive must fail closed and leave no consumable manifest.json.
                tampered_rt = root / 'bundle-rt-tampered'
                shutil.copytree(rt_bundle, tampered_rt)
                first_rt_bin = next((tampered_rt / 'bin').iterdir())
                first_rt_bin.write_bytes(first_rt_bin.read_bytes() + b'\x00')
                with self.assertRaisesRegex(ValueError, 'executable bytes or mode|missing, invalid or corrupt'):
                    artifacts.pack_ordinary_candidate_shard(tampered_rt, root / 'tampered.tar.gz', plan=plan)

                # Nested or path-traversal logical binary names must fail closed.
                nested_ws = root / 'bundle-ws-nested'
                shutil.copytree(ws_bundle, nested_ws)
                nested_manifest_path = nested_ws / 'manifest.json'
                nested_manifest = json.loads(nested_manifest_path.read_text())
                orig_key, orig_val = next(iter(nested_manifest['binaries'].items()))
                (nested_ws / 'bin/sub').mkdir(parents=True, exist_ok=True)
                shutil.copy2(nested_ws / orig_val['path'], nested_ws / 'bin/sub/evil')
                bad_entry = dict(orig_val, path='bin/sub/evil')
                nested_manifest['binaries'] = {'sub/evil': bad_entry}
                nested_manifest['included_binaries'] = ['sub/evil']
                nested_manifest_path.write_text(json.dumps(nested_manifest))
                with self.assertRaisesRegex(ValueError, 'invalid ordinary candidate shard executable metadata'):
                    artifacts.pack_ordinary_candidate_shard(nested_ws, root / 'nested.tar.gz', plan=plan)

                # Selective rerun (`GITHUB_RUN_ATTEMPT=2` workspace shard + inherited Attempt 1 runtime shard archive):
                rerun_ws = root / 'bundle-ws-attempt2'
                with patch.dict(os.environ, GITHUB_RUN_ATTEMPT='2'):
                    artifacts.build(rerun_ws, 'ordinary', plan=plan, candidate_shard='workspace')
                    mismatch_ws = root / 'bundle-ws-attempt2-mismatch'
                    shutil.copytree(rerun_ws, mismatch_ws)
                    with self.assertRaisesRegex(ValueError, 'runtime shard identity mismatch: producer_attempt'):
                        artifacts.merge_ordinary_candidate_shards(
                            mismatch_ws, rt_archive, plan=plan, expected_peer_attempt='2')
                    artifacts.merge_ordinary_candidate_shards(
                        rerun_ws, rt_archive, plan=plan, expected_peer_attempt='1')
                    rerun_merged = json.loads((rerun_ws / 'manifest.json').read_text())
                    self.assertEqual(rerun_merged['producer_attempt'], '2')
                    self.assertEqual(rerun_merged['ordinary_candidate_shards']['runtime']['producer_attempt'], '1')
                    self.assertEqual(rerun_merged['ordinary_candidate_shards']['workspace']['producer_attempt'], '2')

                # Future peer shard attempt (`producer_attempt=2` when `GITHUB_RUN_ATTEMPT=1`) must fail closed.
                rt_attempt2 = root / 'bundle-rt-attempt2'
                rt_archive2 = root / 'rt-shard-attempt2.tar.gz'
                with patch.dict(os.environ, GITHUB_RUN_ATTEMPT='2'):
                    artifacts.build(rt_attempt2, 'ordinary', plan=plan, candidate_shard='runtime')
                    artifacts.pack_ordinary_candidate_shard(rt_attempt2, rt_archive2, plan=plan)
                future_ws = root / 'bundle-ws-future-check'
                shutil.copytree(ws_bundle, future_ws)
                with self.assertRaisesRegex(ValueError, 'runtime shard identity mismatch: producer_attempt'):
                    artifacts.merge_ordinary_candidate_shards(future_ws, rt_archive2, plan=plan)

                # Valid merge in BOTH directions (runtime -> workspace primary AND workspace -> runtime symmetric)
                # produces exact binary, feature (including lifted dev-dep test_support!), and test inventory parity.
                artifacts.merge_ordinary_candidate_shards(ws_bundle, rt_archive, plan=plan, expected_peer_attempt='1')
                artifacts.merge_ordinary_candidate_shards(rt_bundle, ws_archive, plan=plan, expected_workspace_attempt='1')
                unsplit_manifest = json.loads((unsplit_bundle / 'manifest.json').read_text())
                ws_merged_manifest = json.loads((ws_bundle / 'manifest.json').read_text())
                rt_merged_manifest = json.loads((rt_bundle / 'manifest.json').read_text())
                for merged_manifest in (ws_merged_manifest, rt_merged_manifest):
                    self.assertEqual(merged_manifest['scope'], 'ordinary')
                    self.assertNotIn('ordinary_candidate_shard_version', merged_manifest)
                    self.assertIn('ordinary_candidate_shards', merged_manifest)
                self.assertEqual(
                    ws_merged_manifest['ordinary_candidate_shards'],
                    rt_merged_manifest['ordinary_candidate_shards'],
                )
                fields = (
                    'package', 'target_kind', 'target', 'variant', 'features',
                    'requested_features', 'default_features', 'test', 'ordinary',
                    'tests', 'ignored_tests', 'test_list_sha256',
                )
                def snap(m):
                    return {k: {f: v.get(f) for f in fields} for k, v in m['binaries'].items()}
                self.assertEqual(snap(ws_merged_manifest), snap(unsplit_manifest))
                self.assertEqual(snap(rt_merged_manifest), snap(unsplit_manifest))

                # Primary runtime -> workspace merged bundle packs and executes across split ordinary partitions cleanly.
                delivery_dir = root / 'delivery'
                artifacts.pack_ordinary_delivery(ws_bundle, delivery_dir, plan)
                for part in ('native-0', 'native-1'):
                    unpacked = root / f'unpacked-{part}'
                    artifacts.unpack_ordinary_delivery(
                        delivery_dir / 'common.tar.gz',
                        delivery_dir / f'{part}.tar.gz',
                        unpacked, plan, part,
                    )
                    res_file = root / f'results-{part}.jsonl'
                    artifacts.execute(unpacked, 'ordinary', res_file, plan=plan, ordinary_partition=part)
                    rows = [json.loads(line) for line in res_file.read_text().splitlines()]
                    self.assertTrue(rows)
                    self.assertTrue(all(r['passed'] for r in rows))

    def test_candidate_shard_split_addresses_transitive_features_only_through_cargo_roots_and_direct_deps(self):
        rt_pkg = artifacts._DEFAULT_SCOPE_CONFIG['ordinary_runtime_observer_package']
        with tempfile.TemporaryDirectory(prefix='o7-cand-trans-') as tmp:
            root = Path(tmp).resolve()
            pkgs = [rt_pkg, 'host_pkg', 'wasm_exec', 'world_inc', 'opt_side']
            (root / 'Cargo.toml').write_text(
                '[workspace]\nresolver = "2"\nmembers = ['
                + ', '.join(f'"{p}"' for p in pkgs)
                + ']\n'
            )
            for p in pkgs:
                (root / p / 'src').mkdir(parents=True)
            (root / 'wasm_exec/Cargo.toml').write_text(
                '[package]\nname = "wasm_exec"\nversion = "0.1.0"\nedition = "2021"\n'
                '[features]\nwasmtime = []\n'
            )
            (root / 'wasm_exec/src/lib.rs').write_text(
                '#[cfg(feature = "wasmtime")]\npub fn engine_ready() -> bool { true }\n'
                '#[cfg(not(feature = "wasmtime"))]\npub fn engine_ready() -> bool { false }\n'
            )
            (root / 'world_inc/Cargo.toml').write_text(
                '[package]\nname = "world_inc"\nversion = "0.1.0"\nedition = "2021"\n'
                '[features]\ntest-support = []\n'
            )
            (root / 'world_inc/src/lib.rs').write_text(
                'pub fn inc_base() -> u32 { 3 }\n'
                '#[cfg(feature = "test-support")]\npub fn inc_test_only() -> u32 { 9 }\n'
            )
            (root / 'opt_side/Cargo.toml').write_text(
                '[package]\nname = "opt_side"\nversion = "0.1.0"\nedition = "2021"\n'
                '[features]\nside_feat = []\n'
            )
            (root / 'opt_side/src/lib.rs').write_text('')
            (root / rt_pkg / 'Cargo.toml').write_text(
                f'[package]\nname = "{rt_pkg}"\nversion = "0.1.0"\nedition = "2021"\n'
                '[dependencies]\n'
                'wasm_exec = { path = "../wasm_exec" }\n'
                'world_inc = { path = "../world_inc" }\n'
                'opt_side = { path = "../opt_side" }\n'
                '[dev-dependencies]\n'
                'world_inc = { path = "../world_inc", features = ["test-support"] }\n'
                'opt_side = { path = "../opt_side", features = ["side_feat"] }\n'
                '[features]\n'
                'default = ["wasmtime"]\n'
                'wasmtime = ["wasm_exec/wasmtime"]\n'
                'test_tier_required = []\n'
                'test-support = []\n'
            )
            (root / rt_pkg / 'src/lib.rs').write_text(
                'pub fn rt_engine() -> bool { wasm_exec::engine_ready() }\n'
                '#[test]\nfn rt_uses_dev_inc() { assert_eq!(world_inc::inc_test_only(), 9); }\n'
            )
            # host_pkg depends on rt_pkg with default-features = false (and has an unactivated optional dep on opt_side),
            # and does NOT directly depend on wasm_exec or world_inc.
            (root / 'host_pkg/Cargo.toml').write_text(
                '[package]\nname = "host_pkg"\nversion = "0.1.0"\nedition = "2021"\n'
                '[dependencies]\n'
                f'{rt_pkg} = {{ path = "../{rt_pkg}", default-features = false }}\n'
                'opt_side = { path = "../opt_side", optional = true }\n'
                '[dev-dependencies]\n'
                f'{rt_pkg} = {{ path = "../{rt_pkg}", default-features = false, features = ["test-support"] }}\n'
                '[features]\n'
                'test_tier_required = []\n'
            )
            (root / 'host_pkg/src/lib.rs').write_text(
                '#[cfg(feature = "opt_side")]\ncompile_error!("must not activate disabled optional dep opt_side!");\n'
                f'#[test]\nfn host_sees_unified_wasmtime() {{ assert!({rt_pkg}::rt_engine()); }}\n'
            )
            subprocess.run(['cargo', 'generate-lockfile', '--offline'], cwd=root, check=True)
            with patch.object(artifacts, 'ROOT', root):
                layout = artifacts._ordinary_workspace_prewarm_layout()
                feats = [f'{rt_pkg}/test_tier_required', 'host_pkg/test_tier_required']
                raw_args = ['test', '-p', rt_pkg, '-p', 'host_pkg', '--tests', '--features', ','.join(feats), '--no-run']
                ws_variants = artifacts.split_ordinary_candidate_variants(
                    [('required', raw_args, feats)], 'workspace', layout=layout)
                self.assertEqual(len(ws_variants), 1)
                _, ws_args, _ = ws_variants[0]
                feat_csv = ws_args[ws_args.index('--features') + 1]
                ws_feats = feat_csv.split(',')
                self.assertIn(f'{rt_pkg}/default', ws_feats)
                self.assertNotIn('wasm_exec/wasmtime', ws_feats)
                self.assertNotIn('world_inc/test-support', ws_feats)
                self.assertNotIn('opt_side/side_feat', ws_feats)
                # Real Cargo 1.96 must accept and execute the workspace shard command AND pass host_sees_unified_wasmtime!
                subprocess.run(['cargo', *ws_args, '--offline'], cwd=root, check=True, capture_output=True)
                test_run = subprocess.run(
                    ['cargo', *(t for t in ws_args if t != '--no-run'), '--offline'],
                    cwd=root, check=True, capture_output=True, text=True,
                )
                self.assertIn('host_sees_unified_wasmtime ... ok', test_run.stdout)

    def test_wait_ordinary_candidate_shard_polls_and_enforces_security_invariants(self):
        base_env = {
            'GITHUB_TOKEN': 'ghs_test_token_123',
            'GITHUB_API_URL': 'http://127.0.0.1:18494',
            'GITHUB_REPOSITORY': 'nil-studio/oasis7',
            'GITHUB_RUN_ID': '49400',
            'GITHUB_RUN_ATTEMPT': '1',
        }
        # Reject non-HTTPS non-loopback API URLs and missing tokens.
        with self.assertRaisesRegex(ValueError, 'invalid GITHUB_API_URL'):
            artifacts.wait_ordinary_candidate_shard(
                'oasis7-test-build-candidate-workspace', 'art-1',
                env={**base_env, 'GITHUB_API_URL': 'http://api.github.com'},
            )
        with self.assertRaisesRegex(ValueError, 'missing or invalid GITHUB_TOKEN'):
            artifacts.wait_ordinary_candidate_shard(
                'oasis7-test-build-candidate-workspace', 'art-1',
                env={**base_env, 'GITHUB_TOKEN': ''},
            )

        class FakeResponse:
            def __init__(self, payload):
                self._raw = json.dumps(payload).encode('utf-8')
            def read(self, limit=-1):
                return self._raw[:limit] if limit >= 0 else self._raw
            def __enter__(self):
                return self
            def __exit__(self, *args):
                return False

        class SequenceOpener:
            def __init__(self, steps):
                self.steps = list(steps)
                self.urls = []
            def open(self, req, timeout=30):
                self.urls.append(req.full_url)
                item = self.steps.pop(0)
                if isinstance(item, BaseException):
                    raise item
                return FakeResponse(item)

        clock = [100.0]
        def fake_mono():
            return clock[0]
        def fake_sleep(dt):
            clock[0] += max(0.01, float(dt))

        # 1) Pending -> completed success + live artifact -> returns verified report.
        ok_opener = SequenceOpener([
            {'jobs': [{'id': 11, 'name': 'oasis7-test-build-candidate / oasis7-test-build-candidate-workspace',
                       'status': 'in_progress', 'conclusion': None}]},
            {'jobs': [{'id': 11, 'name': 'oasis7-test-build-candidate / oasis7-test-build-candidate-workspace',
                       'status': 'completed', 'conclusion': 'success'}]},
            {'artifacts': [{'id': 77, 'name': 'ordinary-candidate-workspace-sha-49400-1',
                            'expired': False, 'size_in_bytes': 12345}]},
        ])
        report = artifacts.wait_ordinary_candidate_shard(
            'oasis7-test-build-candidate-workspace',
            'ordinary-candidate-workspace-sha-49400-1',
            timeout_seconds=120, poll_interval_seconds=1.0,
            env=base_env, opener=ok_opener, sleep_fn=fake_sleep, monotonic_fn=fake_mono,
        )
        self.assertEqual(report['job_id'], 11)
        self.assertEqual(report['artifact_id'], 77)

        # 2) Sibling job failure fails closed immediately without waiting for timeout.
        fail_opener = SequenceOpener([
            {'jobs': [{'id': 12, 'name': 'oasis7-test-build-candidate / oasis7-test-build-candidate-workspace',
                       'status': 'completed', 'conclusion': 'failure'}]},
        ])
        with self.assertRaisesRegex(RuntimeError, "failed with conclusion='failure'"):
            artifacts.wait_ordinary_candidate_shard(
                'oasis7-test-build-candidate-workspace', 'art-1',
                timeout_seconds=120, poll_interval_seconds=1.0,
                env=base_env, opener=fail_opener, sleep_fn=fake_sleep, monotonic_fn=fake_mono,
            )

        # 3) Ambiguous active job match fails closed, whereas a skipped duplicate caller row is ignored.
        ambig_opener = SequenceOpener([
            {'jobs': [
                {'id': 1, 'name': 'oasis7-test-build-candidate-workspace', 'status': 'completed', 'conclusion': 'success'},
                {'id': 2, 'name': 'caller / oasis7-test-build-candidate-workspace', 'status': 'completed', 'conclusion': 'success'},
            ]},
        ])
        with self.assertRaisesRegex(ValueError, 'ambiguous candidate shard job match'):
            artifacts.wait_ordinary_candidate_shard(
                'oasis7-test-build-candidate-workspace', 'art-1',
                timeout_seconds=120, poll_interval_seconds=1.0,
                env=base_env, opener=ambig_opener, sleep_fn=fake_sleep, monotonic_fn=fake_mono,
            )
        skipped_sibling_opener = SequenceOpener([
            {'jobs': [
                {'id': 31, 'name': 'oasis7-test-build-trusted / oasis7-test-build-candidate',
                 'status': 'completed', 'conclusion': 'skipped'},
                {'id': 32, 'name': 'oasis7-test-build-candidate / oasis7-test-build-candidate',
                 'status': 'completed', 'conclusion': 'success'},
            ]},
            {'artifacts': [{'id': 91, 'name': 'ordinary-candidate-runtime-sha-49400-1',
                            'expired': False, 'size_in_bytes': 4321}]},
        ])
        skipped_report = artifacts.wait_ordinary_candidate_shard(
            'oasis7-test-build-candidate',
            'ordinary-candidate-runtime-sha-49400-1',
            timeout_seconds=120, poll_interval_seconds=1.0,
            env=base_env, opener=skipped_sibling_opener, sleep_fn=fake_sleep, monotonic_fn=fake_mono,
        )
        self.assertEqual(skipped_report['job_id'], 32)
        self.assertEqual(skipped_report['artifact_id'], 91)

        # 4) Expired artifact fails closed.
        exp_opener = SequenceOpener([
            {'jobs': [{'id': 13, 'name': 'oasis7-test-build-candidate-workspace',
                       'status': 'completed', 'conclusion': 'success'}]},
            {'artifacts': [{'id': 88, 'name': 'art-1', 'expired': True}]},
        ])
        with self.assertRaisesRegex(RuntimeError, 'is expired'):
            artifacts.wait_ordinary_candidate_shard(
                'oasis7-test-build-candidate-workspace', 'art-1',
                timeout_seconds=120, poll_interval_seconds=1.0,
                env=base_env, opener=exp_opener, sleep_fn=fake_sleep, monotonic_fn=fake_mono,
            )

        # 5) _SameOriginRedirectHandler refuses cross-origin redirect before forwarding Authorization.
        handler = artifacts._SameOriginRedirectHandler()
        orig_req = artifacts.urllib.request.Request(
            'https://api.github.com/repos/nil-studio/oasis7/actions/runs/1/jobs',
            headers={'Authorization': 'Bearer secret'},
        )
        with self.assertRaisesRegex(ValueError, 'refusing cross-origin GitHub API redirect'):
            handler.redirect_request(orig_req, None, 302, 'Found', {}, 'https://evil.example/leak')

        # 6) Selective rerun (`GITHUB_RUN_ATTEMPT=3` inheriting Attempt 1 execution) resolves `...-1` and writes GITHUB_OUTPUT.
        inherited_job = {
            'name': 'oasis7-test-build-candidate / oasis7-test-build-candidate-workspace',
            'status': 'completed', 'conclusion': 'success',
            'started_at': '2026-12-15T01:00:00Z', 'completed_at': '2026-12-15T01:09:00Z',
            'runner_id': 501, 'runner_name': 'actions-runner-501',
        }
        rerun_opener = SequenceOpener([
            {'jobs': [{**inherited_job, 'id': 303}]},  # attempt 3 alias
            {'jobs': [{**inherited_job, 'id': 202}]},  # attempt 2 alias
            {'jobs': [{**inherited_job, 'id': 101}]},  # attempt 1 producer
            {'artifacts': [{'id': 901, 'name': 'ordinary-candidate-workspace-sha-49400-1',
                            'expired': False, 'size_in_bytes': 54321}]},
        ])
        with tempfile.TemporaryDirectory() as out_tmp:
            gh_out = Path(out_tmp) / 'github_output.txt'
            inh_report = artifacts.wait_ordinary_candidate_shard(
                'oasis7-test-build-candidate-workspace',
                artifact_prefix='ordinary-candidate-workspace-sha-49400',
                github_output=gh_out,
                timeout_seconds=120, poll_interval_seconds=1.0,
                env={**base_env, 'GITHUB_RUN_ATTEMPT': '3'},
                opener=rerun_opener, sleep_fn=fake_sleep, monotonic_fn=fake_mono,
            )
            self.assertEqual(inh_report['artifact'], 'ordinary-candidate-workspace-sha-49400-1')
            self.assertEqual(inh_report['producer_attempt'], '1')
            self.assertEqual(
                gh_out.read_text(),
                'artifact_name=ordinary-candidate-workspace-sha-49400-1\nproducer_attempt=1\n',
            )

        # 7) Full rerun (`GITHUB_RUN_ATTEMPT=2` with distinct timestamps) never falls back to stale `...-1`.
        full_rerun_opener = SequenceOpener([
            {'jobs': [{
                'id': 222, 'name': 'oasis7-test-build-candidate-workspace',
                'status': 'completed', 'conclusion': 'success',
                'started_at': '2026-12-15T02:00:00Z', 'completed_at': '2026-12-15T02:09:00Z',
                'runner_id': 502, 'runner_name': 'actions-runner-502',
            }]},
            {'jobs': [{**inherited_job, 'id': 101}]},  # attempt 1 had different timestamps
        ] + [{'artifacts': []} for _ in range(40)])
        with self.assertRaisesRegex(RuntimeError, "artifact 'ordinary-candidate-workspace-sha-49400-2' missing"):
            artifacts.wait_ordinary_candidate_shard(
                'oasis7-test-build-candidate-workspace',
                artifact_prefix='ordinary-candidate-workspace-sha-49400',
                timeout_seconds=120, poll_interval_seconds=5.0,
                env={**base_env, 'GITHUB_RUN_ATTEMPT': '2'},
                opener=full_rerun_opener, sleep_fn=fake_sleep, monotonic_fn=fake_mono,
            )

    def test_slow_runtime_cases_sort_ahead_of_fast_harnesses_without_polluting_drift_estimates(self):
        slow_case = next(iter(sorted(artifacts.SLOW_RUNTIME_CASES)))
        rt_pkg = artifacts.SLOW_RUNTIME_PACKAGE
        sha = 'a' * 40
        with tempfile.TemporaryDirectory(prefix='o7-slow-order-') as tmp:
            root = Path(tmp).resolve()
            bundle = root / 'bundle'
            (bundle / 'bin').mkdir(parents=True)
            (bundle / 'lib').mkdir(parents=True)
            for name in ('rt-lib', 'fast-integ'):
                exe = bundle / 'bin' / name
                exe.write_text('#!/bin/sh\nexit 0\n')
                exe.chmod(0o755)
            plan = {
                'fast_plan_version': 1,
                'execution_profile': 'pr-fast',
                'scope': 'targeted',
                'test_policy_changed': False,
                'groups': ['oasis7_required'],
                'oasis7_required_packages': sorted({rt_pkg, artifacts._PRIMARY_RUNTIME_PACKAGE}),
                'oasis7_required_wasm_packages': [],
                'ordinary_artifact_partition_version': 2,
                'ordinary_artifact_delivery_version': 2,
                'ordinary_dynamic_partition_version': 1,
                'ordinary_universal_sharding_version': 1,
                'ordinary_partitions': ['controls', 'native-0', 'native-1'],
                'ordinary_harness_costs': {
                    'version': 1,
                    'fallback_ms': 5000,
                    'evidence': {
                        'run_id': 1, 'run_attempt': 1,
                        'source_sha': sha, 'tested_sha': sha, 'policy_sha': sha,
                    },
                    'harnesses': [
                        {
                            'package': rt_pkg, 'target_kind': 'test', 'target_name': 'fast_integ',
                            'variant': 'required', 'mode': 'batch', 'selector': '', 'elapsed_ms': 15000,
                        },
                    ],
                },
            }
            manifest = {
                'schema_version': 2,
                'scope': 'ordinary',
                'execution_plan': plan,
                'binaries': {
                    'rt-lib': {
                        'path': 'bin/rt-lib', 'sha256': artifacts.digest(bundle / 'bin/rt-lib'),
                        'package': rt_pkg, 'target': rt_pkg, 'target_kind': ['lib'],
                        'variant': 'required', 'test': True, 'ordinary': True,
                        'features': ['test_tier_required'], 'requested_features': ['test_tier_required'],
                        'default_features': True, 'cwd': '.', 'libraries': [],
                        'tests': ['fast_unit_case', slow_case], 'ignored_tests': [],
                    },
                    'fast-integ': {
                        'path': 'bin/fast-integ', 'sha256': artifacts.digest(bundle / 'bin/fast-integ'),
                        'package': rt_pkg, 'target': 'fast_integ', 'target_kind': ['test'],
                        'variant': 'required', 'test': True, 'ordinary': True,
                        'features': ['test_tier_required'], 'requested_features': ['test_tier_required'],
                        'default_features': True, 'cwd': '.', 'libraries': [],
                        'tests': ['integ_a', 'integ_b'], 'ignored_tests': [],
                    },
                },
                'libraries': {},
                'included_binaries': ['fast-integ', 'rt-lib'],
                'selection': {'suite': 'ordinary'},
            }
            captured_jobs = []
            def capture_inline(jobs, results, **kwargs):
                captured_jobs.extend(jobs)
                with results.open('w') as f:
                    for j in jobs:
                        f.write(json.dumps({'test_name': j['name'], 'passed': True, 'elapsed_seconds': 0.1,
                                            'cleanup_result': 'clean'}) + '\n')

            entries = [
                {'binary': 'fast-integ', 'batch': True, 'estimated_ms': 15000},
                {'binary': 'rt-lib', 'batch': True, 'estimated_ms': 5000},
            ]
            with patch.object(artifacts, 'ROOT', root), \
                 patch.object(artifacts, 'load', return_value=(manifest, {})), \
                 patch.object(artifacts, 'ordinary_artifact_entries', return_value=entries), \
                 patch.object(artifacts, 'execute_inline_jobs', side_effect=capture_inline), \
                 redirect_stdout(io.StringIO()) as out:
                artifacts.execute(bundle, 'ordinary', root / 'res.jsonl', plan=plan, ordinary_partition='native-0')
            self.assertEqual([j['name'] for j in captured_jobs], [slow_case, 'fast-integ', 'rt-lib'])
            telemetry = next(
                json.loads(line.split('=', 1)[1])
                for line in out.getvalue().splitlines()
                if line.startswith('ordinary_partition_telemetry=')
            )
            # Raw estimated_slot_ms stays 15000 + 5000 + 0 = 20000 (not inflated by the 85000 scheduling floor).
            self.assertEqual(telemetry['estimated_slot_ms'], 20000)


if __name__ == '__main__':
    unittest.main()
