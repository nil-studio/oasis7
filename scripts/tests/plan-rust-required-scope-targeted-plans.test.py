#!/usr/bin/env python3
import contextlib
import copy
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('selector', HERE / 'plan-rust-required-scope.py')
selector = importlib.util.module_from_spec(spec)
spec.loader.exec_module(selector)


class _ScopeFixtureBase(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.previous = Path.cwd()
        os.chdir(self.temp.name)
        self.git('init', '-q')
        self.git('config', 'user.email', 'ci@example.invalid')
        self.git('config', 'user.name', 'CI fixture')
        self.write('Cargo.toml', '[workspace]\nmembers=["crates/*"]\n[workspace.dependencies]\ncore={path="crates/core"}\n')
        for package in ['core', 'consumer', 'other']:
            manifest = f'[package]\nname="{package}"\nversion="0.1.0"\n'
            if package == 'consumer':
                manifest += '[target.\'cfg(unix)\'.dev-dependencies]\ncore={workspace=true,optional=true}\n'
            manifest += '[features]\ntest_tier_required=[]\ntest_tier_full=["test_tier_required"]\n'
            self.write(f'crates/{package}/Cargo.toml', manifest)
            self.write(f'crates/{package}/src/lib.rs', '')
        self.write('doc/readme.md', 'ordinary doc')
        # Plans that grant an optional execution protocol also inspect its
        # declaration in this immutable tested source, independently of policy.
        self.write('scripts/ci-required-scope.json', (HERE / 'ci-required-scope.json').read_text())
        self.base = self.commit()
        groups = ['baseline', 'rust_baseline', 'core', 'consumer', 'other', *selector.PLATFORM_GROUPS]
        self.config = {'groups': groups, 'resources': {g: [] for g in groups},
                       'package_groups': {p: [p] for p in ['core', 'consumer', 'other']},
                       'rules': [{'match': ['doc/**'], 'groups': [], 'reason': 'doc'}]}

    def tearDown(self):
        os.chdir(self.previous)
        self.temp.cleanup()

    def git(self, *args):
        return subprocess.check_output(['git', *args], stderr=subprocess.DEVNULL).decode().strip()

    def write(self, path, content):
        Path(path).parent.mkdir(parents=True, exist_ok=True)
        Path(path).write_text(content)

    def commit(self):
        self.git('add', '-A')
        self.git('commit', '-qm', 'fixture')
        return self.git('rev-parse', 'HEAD')

    def fast_config(self):
        config = json.loads(json.dumps(self.config))
        for group in ('oasis7_required', 'formal_process', 'command_center'):
            config['groups'].append(group)
            config['resources'][group] = []
        config.update(
            fast_scope_version=1,
            oasis7_required_packages=['core', 'consumer', 'other'],
            oasis7_required_wasm_packages=['core', 'other'],
            formal_risk_rules=[
                {'match': ['crates/core/src/**', 'crates/core/tests/**'], 'suites': [],
                 'reason': 'core behavior has ordinary contracts'},
                {'match': ['crates/core/src/history.rs'], 'suites': ['world-history'],
                 'reason': 'retained history'}],
            command_center_fast_paths=['tools/oasis7-command-center/ui/src/**'])
        config['package_groups'] = {name: ['oasis7_required', 'formal_process']
                                    for name in ('core', 'consumer', 'other')}
        config['rules'].append({'match': ['tools/oasis7-command-center/**'],
                                'groups': ['command_center'], 'reason': 'desktop'})
        return config


class ScaleRiskGitPlans(_ScopeFixtureBase):
    source = 'crates/core/src/feedback.rs'
    anchor = 'crates/core/src/lib.rs'

    def setUp(self):
        super().setUp()
        self.config = self.fast_config()
        self.body = 'pub fn feedback() -> u8 { 1 }\n'
        self.root = 'mod feedback; pub fn core() -> u8 { 1 }\n'
        self.target = dict(package='core', target_kind='test', target_name='scale', default_features=True,
                           features=['test_tier_full'], cases=['full_scale'])
        self.config['ordinary_scale_contract'] = dict(version=1, targets=[self.target],
            isolated_sources={self.source: selector.scale_source_boundary(self.body)},
            anchors={self.anchor: hashlib.sha256(self.root.encode()).hexdigest()})
        self.write(self.source, self.body)
        self.write(self.anchor, self.root)
        self.write('crates/core/tests/scale.rs',
                   '#[cfg(feature="test_tier_full")] #[test] fn full_scale() { assert!(true); }\n')
        self.write('scripts/ci-required-scope.json', json.dumps(self.config))
        self.base = self.commit()

    def select(self, source, tested=None, config=None):
        return selector.select(self.config if config is None else config, self.base, source,
                               tested, profile='pr-fast', policy_ref=self.base)

    def test_actual_body_change_keeps_required_packages_and_defers_only_scale_matrix(self):
        self.write(self.source, self.body.replace('1', '2'))
        head = self.commit()
        selected = self.select(head)
        old = copy.deepcopy(self.config)
        old.pop('ordinary_scale_contract')
        legacy = self.select(head, config=old)
        self.assertEqual(selected['scope'], 'targeted')
        self.assertIs(selected['test_policy_changed'], False)
        self.assertEqual(selected['oasis7_required_packages'], ['consumer', 'core'])
        self.assertEqual(selected['oasis7_required_packages'], legacy['oasis7_required_packages'])
        self.assertNotIn('ordinary_risk_targets', selected)
        self.assertTrue(any('isolated function-body' in reason for reason in selected['reasons']))

    def test_topology_tests_manifests_and_mixed_core_inputs_retain_full_cases(self):
        for path, contents in (
                (self.source, self.body + 'pub fn helper() {}\n'),
                (self.anchor, self.root.replace('1', '2')),
                ('crates/core/Cargo.toml', Path('crates/core/Cargo.toml').read_text() + '\n# changed\n'),
                ('crates/core/tests/scale.rs',
                 '#[cfg(feature="test_tier_full")] #[test] fn full_scale() { assert!(false); }\n')):
            with self.subTest(path=path):
                self.git('checkout', '-q', self.base)
                self.write(self.source, self.body.replace('1', '2'))
                self.write(path, contents)
                selected = self.select(self.commit())
                self.assertEqual(selected['ordinary_risk_targets'], [self.target])
                self.assertEqual(selected['risk_test_inventory_version'], 1)

    def test_merge_difference_and_legacy_policy_cannot_borrow_candidate_exemption(self):
        self.write(self.source, self.body.replace('1', '2'))
        source = self.commit()
        self.git('checkout', '-q', self.base)
        self.write(self.anchor, self.root + 'pub fn new_core_input() {}\n')
        self.commit()
        self.git('merge', '--no-ff', '-qm', 'tested merge', source)
        tested = self.git('rev-parse', 'HEAD')
        self.assertEqual(self.select(source, tested)['ordinary_risk_targets'], [self.target])
        old = copy.deepcopy(self.config)
        old.pop('ordinary_scale_contract')
        self.assertNotIn('ordinary_risk_targets', self.select(source, tested, old))
        for profile in ('periodic-full', 'candidate-full'):
            with self.subTest(profile=profile):
                complete = selector.full_plan(self.config, profile, source, policy_ref=self.base)
                self.assertNotIn('ordinary_risk_targets', complete)

    def test_body_also_read_as_consumer_data_retains_full_scale_contract(self):
        self.write('crates/consumer/src/lib.rs',
                   'pub const INPUT: &str = include_str!("../../core/src/feedback.rs");\n')
        self.base = self.commit()
        self.write(self.source, self.body.replace('1', '2'))
        selected = self.select(self.commit())
        self.assertEqual(selected['ordinary_risk_targets'], [self.target])

    def test_unrelated_integration_test_and_cfg_test_modules_exempt_scale_contract(self):
        self.write(self.anchor, self.root + '#[cfg(test)]\n#[path = "unit_tests.rs"]\nmod unit_tests;\n')
        self.write('crates/core/src/unit_tests.rs', '#[test] fn unit_one() { assert!(true); }\n')
        self.write('crates/core/tests/other.rs', '#[test] fn other_case() { assert!(true); }\n')
        self.base = self.commit()
        for path, contents in (
                ('crates/core/tests/other.rs', '#[test] fn other_case() { assert_eq!(1, 1); }\n'),
                ('crates/core/src/unit_tests.rs', '#[test] fn unit_one() { assert_eq!(1, 1); }\n')):
            with self.subTest(path=path):
                self.git('checkout', '-q', self.base)
                self.write(path, contents)
                selected = self.select(self.commit())
                self.assertEqual(selected['scope'], 'targeted')
                self.assertNotIn('ordinary_risk_targets', selected)
                self.assertTrue(any('provably unrelated' in r for r in selected['reasons']))

    def test_deferred_formal_risk_suites_do_not_block_scale_contract_exemptions(self):
        self.config['formal_full_profiles_only_version'] = 1
        self.config['formal_risk_rules'] = [
            {'match': ['crates/core/src/**', 'crates/core/tests/**'], 'suites': ['world-history'],
             'reason': 'deferred formal risk suite'}]
        self.write('crates/core/tests/other.rs', '#[test] fn other_case() { assert!(true); }\n')
        self.write('scripts/ci-required-scope.json', json.dumps(self.config))
        self.base = self.commit()
        for path, contents, expected_reason in (
                ('crates/core/tests/other.rs', '#[test] fn other_case() { assert_eq!(1, 1); }\n',
                 'provably unrelated'),
                (self.source, self.body.replace('1', '2'), 'isolated function-body')):
            with self.subTest(path=path):
                self.git('checkout', '-q', self.base)
                self.write(path, contents)
                selected = self.select(self.commit())
                self.assertEqual(selected['scope'], 'targeted')
                self.assertEqual(selected['fast_plan_exceptions'], [])
                self.assertEqual(selected['formal_suites'], [])
                self.assertNotIn('ordinary_risk_targets', selected)
                self.assertTrue(any(expected_reason in r for r in selected['reasons']))

    def test_scale_support_fixture_and_unknown_cfg_retain_scale_contract(self):
        self.write('crates/core/tests/scale.rs',
                   '#[path = "support/scale_fixture.rs"]\nmod fixture;\n'
                   '#[cfg(feature="test_tier_full")] #[test] fn full_scale() { fixture::ok(); }\n')
        self.write('crates/core/tests/support/scale_fixture.rs', 'pub fn ok() {}\n')
        self.write(self.anchor, self.root + '#[cfg(feature = "extra")]\nmod opt_mod;\n')
        self.write('crates/core/src/opt_mod.rs', 'pub fn opt() -> u8 { 1 }\n')
        self.base = self.commit()
        for path, contents in (
                ('crates/core/tests/support/scale_fixture.rs', 'pub fn ok() { assert!(true); }\n'),
                ('crates/core/src/opt_mod.rs', 'pub fn opt() -> u8 { 2 }\n')):
            with self.subTest(path=path):
                self.git('checkout', '-q', self.base)
                self.write(path, contents)
                selected = self.select(self.commit())
                self.assertEqual(selected['ordinary_risk_targets'], [self.target])

    def test_dependency_cfg_test_module_exempts_consumer_scale_contract_while_lib_retains(self):
        consumer_target = dict(package='consumer', target_kind='test', target_name='scale',
                               default_features=True, features=['test_tier_full'], cases=['full_scale'])
        self.config['ordinary_scale_contract']['targets'] = [consumer_target]
        self.write('crates/consumer/tests/scale.rs',
                   '#[cfg(feature="test_tier_full")] #[test] fn full_scale() { assert!(true); }\n')
        self.write(self.anchor,
                   self.root + 'mod helper;\n#[cfg(test)]\n#[path = "unit_tests.rs"]\nmod unit_tests;\n')
        self.write('crates/core/src/helper.rs', 'pub fn h() -> u8 { 1 }\n')
        self.write('crates/core/src/unit_tests.rs', '#[test] fn u() { assert!(true); }\n')
        self.write('scripts/ci-required-scope.json', json.dumps(self.config))
        self.base = self.commit()

        self.write('crates/core/src/unit_tests.rs', '#[test] fn u() { assert_eq!(2, 2); }\n')
        exempt = self.select(self.commit())
        self.assertNotIn('ordinary_risk_targets', exempt)

        self.git('checkout', '-q', self.base)
        self.write('crates/core/src/helper.rs', 'pub fn h() -> u8 { 2 }\n')
        retained = self.select(self.commit())
        self.assertEqual(retained['ordinary_risk_targets'], [consumer_target])


class DependencyKindBatchProofTests(_ScopeFixtureBase):
    def test_dev_only_edge_can_change_normal_consumer_in_actual_cargo_batch(self):
        # A dev-only edge is not proof of independent production units. Under
        # resolver 2, tests of consumer activate core's normal dependency
        # features, which unify with the normal library used by other.
        self.write('.gitignore', 'target/\nCargo.lock\n')
        self.write('Cargo.toml', '[workspace]\nresolver="2"\nmembers=["crates/*"]\n')
        manifest = '[package]\nname="{name}"\nversion="0.1.0"\nedition="2021"\n'
        shared = manifest.format(name='shared') + '[features]\nextra=[]\n'
        core = manifest.format(name='core') + '[dependencies]\nshared={path="../shared"'
        self.write('crates/shared/Cargo.toml', shared)
        self.write('crates/shared/src/lib.rs',
                   'pub fn value() -> u8 { if cfg!(feature="extra") { 1 } else { 0 } }\n')
        self.write('crates/core/Cargo.toml', core + '}\n')
        self.write('crates/core/src/lib.rs', 'pub fn value() -> u8 { shared::value() }\n')
        self.write('crates/consumer/Cargo.toml', manifest.format(name='consumer') +
                   '[dependencies]\nshared={path="../shared"}\n'
                   '[dev-dependencies]\ndev_probe={package="core",path="../core"}\n')
        self.write('crates/consumer/src/lib.rs', 'pub fn value() -> u8 { shared::value() }\n')
        self.write('crates/consumer/tests/dev.rs',
                   '#[test] fn dev_case() { assert_eq!(dev_probe::value(), consumer::value() + '
                   'std::env::var("EXPECTED_OFFSET").unwrap().parse::<u8>().unwrap()); }\n')
        self.write('crates/other/Cargo.toml', manifest.format(name='other') +
                   '[dependencies]\nconsumer={path="../consumer"}\n')
        self.write('crates/other/src/lib.rs', 'pub fn value() -> u8 { consumer::value() }\n')
        self.write('crates/other/tests/observed.rs',
                   '#[test] fn observed() { assert_eq!(other::value(), '
                   'std::env::var("EXPECTED_SHARED").unwrap().parse::<u8>().unwrap()); }\n')
        base = self.commit()
        def execute(roots, expected, *, batch, offset=0):
            env = dict(os.environ, EXPECTED_SHARED=str(expected), EXPECTED_OFFSET=str(offset),
                       CARGO_TARGET_DIR=str(Path.cwd() / 'target'))
            env.pop('RUSTC_WRAPPER', None)
            result = subprocess.run(['cargo', 'test', '--offline', '--message-format=json', *roots],
                                    env=env, text=True, capture_output=True, timeout=60)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn('observed ... ok', result.stdout)
            if batch:
                self.assertIn('dev_case ... ok', result.stdout)
            # Actual compiled normal library feature sets, not cargo metadata's
            # workspace-wide feature union. Fresh and cached artifacts both count.
            units = {}
            for line in result.stdout.splitlines():
                if not line.startswith('{'):
                    continue
                message = json.loads(line)
                if (message.get('reason') == 'compiler-artifact'
                        and message['target']['kind'] == ['lib'] and not message['profile']['test']):
                    units.setdefault(message['target']['name'], set()).add(tuple(sorted(message['features'])))
            for name in ('shared', 'consumer', 'other'):
                self.assertTrue(units.get(name), (name, units))
            self.assertEqual(units['shared'], {('extra',) if expected else ()})
            return {name: units[name] for name in ('shared', 'consumer', 'other')}

        batch = ['-p', 'consumer', '-p', 'other', '--tests']
        original_units = execute(batch, 0, batch=True)
        # A dev dependency body change can stay local: the real changed
        # behavior reaches its test harness, but downstream features/behavior do not change.
        self.write('crates/core/src/lib.rs', 'pub fn value() -> u8 { shared::value() + 7 }\n')
        source_only = self.commit()
        self.assertEqual(execute(batch, 0, batch=True, offset=7), original_units)
        self.write('crates/core/Cargo.toml', core + ',features=["extra"]}\n')
        candidate = self.commit()
        for tree in (base, source_only, candidate):
            self.assertIn(('core', 'consumer', 'dev'), selector.cargo_graph(tree)[2]['__dependency_kind_edges__'])
        self.assertEqual(execute(['-p', 'other', '--test', 'observed'], 0, batch=False), original_units)
        combined_units = execute(batch, 1, batch=True, offset=7)
        self.assertNotEqual(combined_units, original_units)


    def test_dev_only_graph_does_not_prove_cross_package_input_independence(self):
        # The production library reads a dev dependency's file directly.
        # A source-only edit leaves manifests/features/API unchanged, yet its
        # downstream behavior changes even in a separate Cargo invocation.
        self.write('.gitignore', 'target/\nCargo.lock\n')
        self.write('Cargo.toml', '[workspace]\nresolver="2"\nmembers=["crates/*"]\n')
        manifest = '[package]\nname="{name}"\nversion="0.1.0"\nedition="2021"\n'
        self.write('crates/core/Cargo.toml', manifest.format(name='core'))
        self.write('crates/core/src/lib.rs',
                   'pub fn value() -> &\'static str { include_str!("shared.txt") }\n')
        input_path = 'crates/core/src/shared.txt'
        self.write(input_path, 'good')
        self.write('crates/consumer/Cargo.toml', manifest.format(name='consumer') +
                   '[dev-dependencies]\ncore={path="../core"}\n')
        self.write('crates/consumer/src/lib.rs',
                   'pub fn value() -> &\'static str { include_str!("../../core/src/shared.txt") }\n')
        self.write('crates/consumer/tests/dev.rs',
                   '#[test] fn dev_case() { assert_eq!(core::value(), consumer::value()); }\n')
        self.write('crates/other/Cargo.toml', manifest.format(name='other') +
                   '[dependencies]\nconsumer={path="../consumer"}\n')
        self.write('crates/other/src/lib.rs', 'pub fn value() -> &\'static str { consumer::value() }\n')
        self.write('crates/other/tests/observed.rs',
                   '#[test] fn observed() { assert_eq!(other::value(), "good"); }\n')
        base = self.commit()

        env = dict(os.environ, CARGO_TARGET_DIR=str(Path.cwd() / 'target'))
        env.pop('RUSTC_WRAPPER', None)
        def run(*args):
            return subprocess.run(['cargo', *args, '--offline'], env=env,
                                  text=True, capture_output=True, timeout=60)

        def success(*args, named_test=None):
            result = run(*args)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            if named_test:
                self.assertIn(named_test + ' ... ok', result.stdout)

        success('test', '-p', 'other', '--test', 'observed', named_test='observed')
        self.write(input_path, 'bad')
        candidate = self.commit()
        self.assertEqual(self.git('diff', '--name-only', base, candidate), input_path)
        for tree in (base, candidate):
            edges = selector.cargo_graph(tree)[2]['__dependency_kind_edges__']
            self.assertEqual({kind for dep, consumer, kind in edges
                              if (dep, consumer) == ('core', 'consumer')}, {'dev'})
            self.assertIn(('consumer', 'other', 'normal'), edges)

        success('test', '-p', 'consumer', '--test', 'dev', named_test='dev_case')
        success('check', '-p', 'other', '--tests')
        result = run('test', '-p', 'other', '--test', 'observed')
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn('observed ... FAILED', result.stdout)
        self.assertIn('assertion', result.stdout + result.stderr)

class TargetedRuntimePartitionPlans(_ScopeFixtureBase):
    source = 'crates/oasis7_chain_runtime/src/host/node_lifecycle/formal_full_sync.rs'

    def setUp(self):
        super().setUp()
        self.config = json.loads((HERE / 'ci-required-scope.json').read_text())
        self.write('crates/oasis7_chain_runtime/Cargo.toml',
                   '[package]\nname="oasis7_chain_runtime"\nversion="0.1.0"\n'
                   '[features]\ndefault=["wasmtime","node-libp2p"]\nwasmtime=[]\nnode-libp2p=[]\n'
                   'test_tier_required=[]\ntest_tier_full=["test_tier_required"]\n')
        self.write('crates/oasis7_chain_runtime/src/lib.rs',
                   '#[path="host/node_lifecycle/formal_full_sync.rs"] mod formal_full_sync;\n')
        self.write(self.source, 'pub fn target_cut() -> u64 { 1 }\n')
        self.write('scripts/ci-required-scope.json', json.dumps(self.config))
        self.base = self.commit()

    def test_targeted_chain_runtime_retains_original_plan_and_all_build_inputs(self):
        self.write(self.source, 'pub fn target_cut() -> u64 { 2 }\n')
        head = self.commit()
        for profile in ('pr-fast', 'main-fast'):
            with self.subTest(profile=profile):
                current = selector.select(self.config, self.base, head, profile=profile)
                legacy = selector.select(self.config | {'ordinary_artifact_partition_version': 1},
                                         self.base, head, profile=profile)
                self.assertEqual(current['scope'], 'targeted')
                self.assertEqual(current['ordinary_artifact_partition_version'], 2)
                self.assertEqual(current['ordinary_dynamic_partition_version'], 1)
                self.assertEqual(current['ordinary_universal_sharding_version'], 1)
                self.assertEqual(current['ordinary_controls_in_rust_baseline_version'], 1)
                self.assertEqual(current['ordinary_clippy_group'], 'rust_baseline')
                self.assertEqual(current['ordinary_wasm_group'], 'rust_baseline')
                self.assertEqual(current['ordinary_partitions'],
                                 ['native-0', 'native-1'])
                self.assertEqual(current['oasis7_required_packages'], ['oasis7_chain_runtime'])
                self.assertIs(current['test_policy_changed'], False)
                self.assertNotIn('ordinary_fast_targets', current)
                self.assertNotIn('fast_execution_version', current)
                self.assertEqual(current['architecture']['build_policy_version'], 2)
                self.assertEqual(current['architecture']['build_policy'], 'ordinary-targets')
                self.assertNotIn('build_policy', legacy['architecture'])
                arch_reason = ('all architecture inputs have mandatory ordinary artifact and strict Clippy coverage; '
                               'extra profile compilation stays in full, all dependency graphs remain required')
                self.assertIn(arch_reason, current['reasons'])
                comparable_current = {
                    key: value for key, value in current.items()
                    if key not in ('ordinary_artifact_partition_version', 'ordinary_partitions',
                                   'ordinary_dynamic_partition_version', 'ordinary_universal_sharding_version',
                                   'ordinary_controls_in_rust_baseline_version',
                                   'ordinary_clippy_group', 'ordinary_wasm_group',
                                   'ordinary_harness_costs', 'ordinary_artifact_delivery_version',
                                   'ordinary_execution_contract')
                }
                comparable_current['architecture'] = {
                    key: value for key, value in current['architecture'].items()
                    if key not in ('build_policy_version', 'build_policy')
                }
                comparable_current['reasons'] = [r for r in current['reasons'] if r != arch_reason]
                self.assertEqual(comparable_current, {k: v for k, v in legacy.items() if k != 'ordinary_execution_contract'})
                heavy_plan = dict(current)
                heavy_plan.pop('ordinary_dynamic_partition_version', None)
                heavy_plan['oasis7_required_packages'] = ['oasis7', 'oasis7_chain_runtime']
                selector.complete_ordinary_partitions(self.config, heavy_plan)
                self.assertNotIn('ordinary_dynamic_partition_version', heavy_plan)
                self.assertEqual(heavy_plan['ordinary_partitions'],
                                 ['native-0', 'native-1', 'native-2', 'native-3'])
                legacy_controls = dict(heavy_plan)
                for key in ('ordinary_controls_in_rust_baseline_version', 'ordinary_clippy_group', 'ordinary_wasm_group'):
                    legacy_controls.pop(key, None)
                selector.complete_ordinary_partitions(
                    {k: v for k, v in self.config.items() if k != 'ordinary_controls_in_rust_baseline_version'},
                    legacy_controls,
                )
                self.assertEqual(legacy_controls['ordinary_partitions'],
                                 ['controls', 'native-0', 'native-1', 'native-2', 'native-3'])

    def test_full_fast_uses_case_partitions_without_changing_the_original_selected_checks(self):
        self.write('Cargo.toml', Path('Cargo.toml').read_text() + '\n# shared control input\n')
        head = self.commit()
        current_config = self.config | {'ordinary_artifact_delivery_version': 2}
        old_config = self.config | {'ordinary_artifact_delivery_version': 1}
        physical = {'ordinary_artifact_partition_version', 'ordinary_partitions',
                    'ordinary_artifact_delivery_version', 'ordinary_harness_costs',
                    'ordinary_universal_sharding_version', 'ordinary_execution_contract'}
        for profile in ('pr-fast', 'main-fast'):
            with self.subTest(profile=profile):
                current = selector.select(current_config, self.base, head, profile=profile)
                legacy = selector.select(old_config, self.base, head, profile=profile)
                self.assertEqual(current['scope'], 'full')
                self.assertIs(current['test_policy_changed'], False)
                self.assertEqual(current['ordinary_artifact_partition_version'], 2)
                self.assertEqual(current['ordinary_artifact_delivery_version'], 2)
                self.assertEqual(current['ordinary_universal_sharding_version'], 1)
                self.assertEqual(current['ordinary_partitions'],
                                 ['native-0', 'native-1', 'native-2', 'native-3'])
                self.assertEqual((legacy['ordinary_artifact_partition_version'],
                                  legacy['ordinary_artifact_delivery_version']), (1, 1))
                self.assertEqual({key: value for key, value in current.items() if key not in physical},
                                 {key: value for key, value in legacy.items() if key not in physical})
                self.assertTrue(current['ordinary_risk_targets'])
                self.assertEqual(current['ordinary_risk_targets'],
                                 current_config['ordinary_scale_contract']['targets'])
                self.assertEqual(sum(len(target['cases']) for target in current['ordinary_risk_targets']), 9)

    def test_main_fast_cache_capability_preserves_complete_v1_v2_and_expanded_builds(self):
        field = 'ordinary_main_fast_cache_writer_version'
        self.write('Cargo.toml', Path('Cargo.toml').read_text() + '\n# shared control input\n')
        for expanded in (False, True):
            if expanded:
                self.write(self.source, 'pub fn target_cut() -> u64 { 2 }\n'
                           '#[cfg(feature="test_tier_full")] #[test] fn added_full_case() {}\n')
            head = self.commit()
            for delivery in (1, 2):
                enabled = self.config | {field: 1, 'ordinary_artifact_delivery_version': delivery}
                disabled = {key: value for key, value in enabled.items() if key != field}
                with self.subTest(expanded=expanded, delivery=delivery):
                    plan = selector.select(enabled, self.base, head, profile='main-fast')
                    self.assertEqual(plan['scope'], 'full')
                    self.assertIs(plan['test_policy_changed'], expanded)
                    self.assertEqual(plan['ordinary_artifact_partition_version'],
                                     1 if delivery == 1 else 2)
                    self.assertEqual(plan['oasis7_required_packages'], sorted(enabled['oasis7_required_packages']))
                    self.assertNotIn('fast_execution_version', plan)
                    if expanded:
                        self.assertNotIn(field, plan)
                    else:
                        self.assertEqual(plan.pop(field), 1)
                    self.assertEqual(plan, selector.select(disabled, self.base, head, profile='main-fast'))
                    self.assertNotIn(field, selector.select(enabled, self.base, head, profile='pr-fast'))
            for profile in ('periodic-full', 'candidate-full'):
                self.assertNotIn(field, selector.full_plan(self.config | {field: 1}, profile, head))

    def test_main_fast_cache_capability_cannot_self_enrol_or_cover_partial_plans(self):
        field = 'ordinary_main_fast_cache_writer_version'
        old = {key: value for key, value in self.config.items() if key != field}
        self.write('scripts/ci-required-scope.json', json.dumps(old))
        self.base = self.commit()
        enabled = old | {field: 1}
        self.write(self.source, 'pub fn target_cut() -> u64 { 2 }\n')
        targeted = self.commit()
        self.assertNotIn(field, selector.select(enabled, self.base, targeted, profile='main-fast'))
        self.write('scripts/ci-required-scope.json', json.dumps(enabled))
        candidate = self.commit()
        legacy = selector.select(old, self.base, candidate, profile='main-fast')
        self.assertEqual(legacy['scope'], 'full')
        self.assertNotIn(field, legacy)
        self.assertEqual(selector.select(enabled, self.base, candidate, profile='main-fast')[field], 1)
        without_partitions = {key: value for key, value in enabled.items() if key not in (
            'ordinary_artifact_partition_version', 'ordinary_artifact_delivery_version', 'ordinary_harness_costs')}
        self.assertNotIn(field, selector.select(without_partitions, self.base, candidate, profile='main-fast'))
        inline = dict(scope='full', groups=['oasis7_required'], execution_profile='main-fast',
                      ordinary_execution='inline', fast_execution_version=1)
        selector.complete_ordinary_partitions(enabled, inline)
        self.assertNotIn(field, inline)

    def test_main_fast_cache_capability_accepts_only_the_known_integer_version(self):
        field = 'ordinary_main_fast_cache_writer_version'
        selector.validate_config({key: value for key, value in self.config.items() if key != field})
        selector.validate_config(self.config | {field: 1})
        for invalid in (0, 2, True, False, 1.0, '1', None):
            with self.subTest(version=invalid), self.assertRaisesRegex(ValueError, 'main-fast cache writer'):
                selector.validate_config(self.config | {field: invalid})

    def test_cost_hints_require_trusted_configuration_and_only_fast_v2_consumes_them(self):
        self.write(self.source, 'pub fn target_cut() -> u64 { 2 }\n')
        head = self.commit()
        old = dict(self.config)
        profile = old.pop('ordinary_harness_costs')
        for execution in ('pr-fast', 'main-fast'):
            current = selector.select(self.config, self.base, head, profile=execution)
            legacy = selector.select(old, self.base, head, profile=execution)
            self.assertEqual(current.pop('ordinary_harness_costs'), profile)
            self.assertEqual(current.pop('ordinary_dynamic_partition_version'), 1)
            self.assertEqual(current.pop('ordinary_universal_sharding_version'), 1)
            self.assertEqual(current['ordinary_partitions'], ['native-0', 'native-1'])
            self.assertEqual(legacy['ordinary_partitions'],
                             ['native-0', 'native-1', 'native-2', 'native-3'])
            current['ordinary_partitions'] = legacy['ordinary_partitions']
            self.assertEqual({k: v for k, v in current.items() if k != 'ordinary_execution_contract'},
                             {k: v for k, v in legacy.items() if k != 'ordinary_execution_contract'})
        for execution in ('periodic-full', 'candidate-full'):
            self.assertNotIn('ordinary_harness_costs', selector.full_plan(self.config, execution, head))
        self.write('Cargo.toml', Path('Cargo.toml').read_text() + '\n# shared control\n')
        head = self.commit()
        self.assertEqual(selector.select(self.config, self.base, head, profile='pr-fast')['ordinary_harness_costs'], profile)
        self.assertNotIn('ordinary_harness_costs', selector.select(
            self.config | {'ordinary_artifact_delivery_version': 1}, self.base, head, profile='pr-fast'))
        row = profile['harnesses'][0]
        for change in ({'version': True}, {'fallback_ms': 0}, {'harnesses': [row, row]},
                       {'evidence': {}}, {'harnesses': [row | {'elapsed_ms': float('nan')}]},
                       {'harnesses': [row | {'mode': 'skip'}]}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                selector.validate_config(self.config | {'ordinary_harness_costs': profile | change})

    def test_repo_ordinary_harness_costs_have_no_dead_targets_and_cover_heavy_integrations(self):
        repo_root = HERE.parent
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        selector.validate_ordinary_harness_costs(config['ordinary_harness_costs'])
        capabilities = config['package_capabilities']
        root_manifest = tomllib.loads((repo_root / 'Cargo.toml').read_text())
        workspace_targets = set()
        for member in root_manifest.get('workspace', {}).get('members', []):
            member_dir = repo_root / member
            manifest = tomllib.loads((member_dir / 'Cargo.toml').read_text())
            pkg_meta = manifest.get('package', {})
            pkg_name = pkg_meta.get('name')
            if not pkg_name:
                continue
            default_lib_name = pkg_name.replace('-', '_')
            lib_section = manifest.get('lib')
            if isinstance(lib_section, dict):
                workspace_targets.add((pkg_name, 'lib', lib_section.get('name', default_lib_name)))
            elif (member_dir / 'src' / 'lib.rs').exists():
                workspace_targets.add((pkg_name, 'lib', default_lib_name))
            declared_bins = set()
            for bin_section in manifest.get('bin', []):
                if isinstance(bin_section, dict) and bin_section.get('name'):
                    workspace_targets.add((pkg_name, 'bin', bin_section['name']))
                    declared_bins.add(bin_section['name'])
            if pkg_meta.get('autobins', True):
                if (member_dir / 'src' / 'main.rs').exists() and pkg_name not in declared_bins:
                    workspace_targets.add((pkg_name, 'bin', pkg_name))
                bin_dir = member_dir / 'src' / 'bin'
                if bin_dir.is_dir():
                    for entry in bin_dir.iterdir():
                        if entry.is_file() and entry.suffix == '.rs':
                            workspace_targets.add((pkg_name, 'bin', entry.stem))
                        elif entry.is_dir() and (entry / 'main.rs').exists():
                            workspace_targets.add((pkg_name, 'bin', entry.name))
            for test_section in manifest.get('test', []):
                if isinstance(test_section, dict) and test_section.get('name'):
                    workspace_targets.add((pkg_name, 'test', test_section['name']))
            if pkg_meta.get('autotests', True):
                tests_dir = member_dir / 'tests'
                if tests_dir.is_dir():
                    for entry in tests_dir.iterdir():
                        if entry.is_file() and entry.suffix == '.rs':
                            workspace_targets.add((pkg_name, 'test', entry.stem))
                        elif entry.is_dir() and (entry / 'main.rs').exists():
                            workspace_targets.add((pkg_name, 'test', entry.name))

        harnesses = config['ordinary_harness_costs']['harnesses']
        non_ordinary = [
            row['package']
            for row in harnesses
            if not capabilities.get(row['package'], {}).get('ordinary_package', False)
        ]
        self.assertEqual(non_ordinary, [], f'non-ordinary packages in ordinary_harness_costs: {non_ordinary}')
        dead = [
            (row['package'], row['target_kind'], row['target_name'])
            for row in harnesses
            if (row['package'], row['target_kind'], row['target_name']) not in workspace_targets
        ]
        self.assertEqual(dead, [], f'dead ordinary_harness_costs entries: {dead}')
        covered = {(row['package'], row['target_kind'], row['target_name'], row['variant']) for row in harnesses}
        for required_heavy in (
            ('oasis7_runtime', 'test', 'pr_fast_incremental', 'required'),
            ('oasis7_chain_runtime', 'test', 'host_api', 'required'),
            ('oasis7_world_incremental', 'test', 'incremental_world_suite', 'required'),
            ('oasis7_node', 'lib', 'oasis7_node', 'required'),
            ('oasis7_world_incremental', 'test', 'crisis_current', 'required'),
            ('oasis7_consensus', 'lib', 'oasis7_consensus', 'required'),
            ('oasis7_legacy_viewer_host', 'lib', 'oasis7_legacy_viewer_host', 'viewer-snapshot-tests'),
        ):
            self.assertIn(required_heavy, covered)

    def test_repo_ordinary_harness_costs_enforce_tier_hygiene_and_live_selectors(self):
        rsg_spec = importlib.util.spec_from_file_location('rust_source_graph', HERE / 'ci_engine' / 'rust_source_graph.py')
        rsg = importlib.util.module_from_spec(rsg_spec)
        rsg_spec.loader.exec_module(rsg)
        _unquote_rust_string, eval_cfg_expr, tokenize_rust_source = (
            rsg._unquote_rust_string, rsg.eval_cfg_expr, rsg.tokenize_rust_source,
        )

        def resolve_crate_features(feat_table, roots):
            active = set(roots)
            stack = list(roots)
            while stack:
                feat = stack.pop()
                for dep_feat in feat_table.get(feat, ()):
                    if isinstance(dep_feat, str) and '/' not in dep_feat and not dep_feat.startswith('dep:'):
                        if dep_feat not in active:
                            active.add(dep_feat)
                            stack.append(dep_feat)
            return frozenset(active - {'default'})

        tok_cache = {}
        def get_tokens(path):
            if path not in tok_cache:
                tok_cache[path] = tokenize_rust_source(path.read_text(encoding='utf-8'))
            return tok_cache[path]

        def scan_rust_tree(root_file):
            mods = []
            fns = []
            visited = set()

            def collect_inner_cfgs(tokens, closing, start_idx, end_idx):
                inner = []
                idx = start_idx
                while idx < end_idx:
                    val = tokens[idx][1]
                    if val == '#' and idx + 2 < end_idx and tokens[idx + 1][1] == '!':
                        open_b = idx + 2
                        if open_b in closing and tokens[open_b][1] == '[':
                            close_b = closing[open_b]
                            attr = tokens[open_b + 1 : close_b]
                            if attr and attr[0][1].removeprefix('r#') == 'cfg' and len(attr) >= 3 and attr[1][1] == '(' and attr[-1][1] == ')':
                                inner.append(attr[2:-1])
                            idx = close_b + 1
                            continue
                    if val in ('{', '(', '[') and idx in closing:
                        idx = closing[idx] + 1
                        continue
                    idx += 1
                return inner

            def walk_tokens(tokens, closing, start_idx, end_idx, prefix, inherited_cfgs, cur_dir, file_dir):
                block_cfgs = list(inherited_cfgs) + collect_inner_cfgs(tokens, closing, start_idx, end_idx)
                if prefix:
                    mods.append((prefix, block_cfgs))
                pending_cfgs = []
                pending_path = None
                idx = start_idx
                while idx < end_idx:
                    kind, val, _ = tokens[idx]
                    if val == '#' and idx + 1 < end_idx:
                        is_inner = tokens[idx + 1][1] == '!'
                        open_b = idx + (2 if is_inner else 1)
                        if open_b in closing and tokens[open_b][1] == '[':
                            close_b = closing[open_b]
                            attr = tokens[open_b + 1 : close_b]
                            if not is_inner and attr:
                                head = attr[0][1].removeprefix('r#')
                                if head == 'cfg' and len(attr) >= 3 and attr[1][1] == '(' and attr[-1][1] == ')':
                                    pending_cfgs.append(attr[2:-1])
                                elif head == 'path' and len(attr) == 3 and attr[1][1] == '=' and attr[2][0] == 'string':
                                    pending_path = _unquote_rust_string(attr[2][1])
                            idx = close_b + 1
                            continue
                    if kind == 'identifier' and val == 'pub':
                        idx += 1
                        if idx < end_idx and tokens[idx][1] == '(' and idx in closing:
                            idx = closing[idx] + 1
                        continue
                    if kind == 'identifier' and val in ('async', 'unsafe', 'const', 'default'):
                        idx += 1
                        continue
                    if kind == 'identifier' and val == 'extern':
                        idx += 1
                        if idx < end_idx and tokens[idx][0] == 'string':
                            idx += 1
                        continue
                    if kind == 'identifier' and val == 'mod' and idx + 1 < end_idx and tokens[idx + 1][0] == 'identifier':
                        mname = tokens[idx + 1][1].removeprefix('r#')
                        nxt = tokens[idx + 2][1] if idx + 2 < end_idx else ''
                        item_cfgs = block_cfgs + pending_cfgs
                        child_prefix = prefix + (mname,)
                        if nxt == '{' and (idx + 2) in closing:
                            close_brace = closing[idx + 2]
                            sub_dir = (cur_dir / pending_path) if pending_path else (cur_dir / mname)
                            walk_tokens(tokens, closing, idx + 3, close_brace, child_prefix, item_cfgs, sub_dir, file_dir)
                            pending_cfgs, pending_path = [], None
                            idx = close_brace + 1
                            continue
                        if nxt == ';':
                            if pending_path:
                                cands = [cur_dir / pending_path, file_dir / pending_path]
                            else:
                                cands = [cur_dir / f'{mname}.rs', cur_dir / mname / 'mod.rs']
                            for cand in cands:
                                if cand.is_file():
                                    resolved = cand.resolve()
                                    sub_dir = (
                                        resolved.parent
                                        if (pending_path or resolved.name == 'mod.rs')
                                        else (resolved.parent / mname)
                                    )
                                    walk_file(resolved, child_prefix, item_cfgs, sub_dir)
                                    break
                            pending_cfgs, pending_path = [], None
                            idx += 3
                            continue
                    if kind == 'identifier' and val == 'include' and idx + 2 < end_idx and tokens[idx + 1][1] == '!' and (idx + 2) in closing:
                        close_inc = closing[idx + 2]
                        inner = tokens[idx + 3 : close_inc]
                        if len(inner) == 1 and inner[0][0] == 'string':
                            inc_rel = _unquote_rust_string(inner[0][1])
                            if inc_rel:
                                inc_cand = (file_dir / inc_rel).resolve()
                                if inc_cand.is_file():
                                    walk_file(inc_cand, prefix, block_cfgs + pending_cfgs, cur_dir)
                        pending_cfgs, pending_path = [], None
                        idx = close_inc + 1
                        continue
                    if kind == 'identifier' and val == 'fn' and idx + 1 < end_idx and tokens[idx + 1][0] == 'identifier':
                        fname = tokens[idx + 1][1].removeprefix('r#')
                        fns.append((prefix + (fname,), fname, block_cfgs + pending_cfgs))
                        j = idx + 2
                        while j < end_idx and tokens[j][1] not in ('{', ';'):
                            j = (closing[j] + 1) if (j in closing and tokens[j][1] in '([') else (j + 1)
                        idx = (closing[j] + 1) if (j < end_idx and tokens[j][1] == '{' and j in closing) else (j + 1)
                        pending_cfgs, pending_path = [], None
                        continue
                    if val in ('{', '(', '[') and idx in closing:
                        pending_cfgs, pending_path = [], None
                        idx = closing[idx] + 1
                        continue
                    if val == ';':
                        pending_cfgs, pending_path = [], None
                    idx += 1

            def walk_file(file_path, prefix, inherited_cfgs, cur_dir):
                visit_key = (file_path, prefix)
                if visit_key in visited or not file_path.is_file():
                    return
                visited.add(visit_key)
                tokens, closing = get_tokens(file_path)
                walk_tokens(tokens, closing, 0, len(tokens), prefix, inherited_cfgs, cur_dir, file_path.parent)

            resolved_root = root_file.resolve()
            walk_file(resolved_root, (), (), resolved_root.parent)
            return mods, fns

        native_archs = frozenset({'x86_64'})
        def evaluate_selector(mods, fns, req_feats, full_feats, mode, sel):
            def disabled_in_required(cfg_list):
                return any(
                    eval_cfg_expr(expr, target_archs=native_archs, features=req_feats, test=True) is False
                    and eval_cfg_expr(expr, target_archs=native_archs, features=full_feats, test=True) is not False
                    for expr in cfg_list
                )

            parts = tuple(s for s in (sel.split('::') if mode == 'exact' else sel.rstrip(':').split('::')) if s)
            if not parts:
                return False, False
            if mode == 'exact':
                matches = [cfgs for path, _, cfgs in fns if path == parts or path[-len(parts):] == parts]
            else:
                n = len(parts)
                matches = [cfgs for path, cfgs in mods if path == parts or path[-n:] == parts]
                matches += [
                    cfgs for path, _, cfgs in fns
                    if any(path[k : k + n] == parts for k in range(max(0, len(path) - n + 1)))
                ]
            return bool(matches), (bool(matches) and all(disabled_in_required(cfgs) for cfgs in matches))

        # Self-test scanner on tricky Rust idioms (dual-tier any, cfg_attr, multiline cfg, #![cfg], pub(crate) mod, mod tests).
        with tempfile.TemporaryDirectory() as tmp:
            troot = Path(tmp)
            (troot / 'lib.rs').write_text(
                '#[cfg(any(test, feature = "test_tier_required", feature = "test_tier_full"))]\n'
                'pub(crate) mod dual_mod {\n'
                '    #[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]\n'
                '    #[test]\n'
                '    pub async fn dual_case() {}\n'
                '}\n'
                '#[cfg(\n    all(\n        test,\n        feature = "test_tier_full",\n    )\n)]\n'
                '// comment between cfg and mod\n'
                'mod tests {\n'
                '    #[test]\n'
                '    pub(super) fn multiline_full_case() {}\n'
                '}\n'
                'pub(crate) mod inner_full;\n',
                encoding='utf-8',
            )
            (troot / 'inner_full.rs').write_text(
                '#![cfg(feature = "test_tier_full")]\n'
                '#[test]\n'
                'fn inner_gated_case() {}\n',
                encoding='utf-8',
            )
            s_mods, s_fns = scan_rust_tree(troot / 'lib.rs')
            s_req = frozenset({'test_tier_required'})
            s_full = frozenset({'test_tier_required', 'test_tier_full'})
            self.assertEqual(evaluate_selector(s_mods, s_fns, s_req, s_full, 'exact', 'dual_mod::dual_case'), (True, False))
            self.assertEqual(evaluate_selector(s_mods, s_fns, s_req, s_full, 'filter', 'dual_mod::'), (True, False))
            self.assertEqual(evaluate_selector(s_mods, s_fns, s_req, s_full, 'exact', 'tests::multiline_full_case'), (True, True))
            self.assertEqual(evaluate_selector(s_mods, s_fns, s_req, s_full, 'filter', 'tests::'), (True, True))
            self.assertEqual(evaluate_selector(s_mods, s_fns, s_req, s_full, 'exact', 'inner_full::inner_gated_case'), (True, True))
            self.assertEqual(evaluate_selector(s_mods, s_fns, s_req, s_full, 'filter', 'inner_full::'), (True, True))

        repo_root = HERE.parent
        config = json.loads((HERE / 'ci-required-scope.json').read_text(encoding='utf-8'))
        harnesses = config['ordinary_harness_costs']['harnesses']
        scale_count = len(config.get('ordinary_scale_contract', {}).get('targets', ()))
        allowed_variants = (
            {'required', 'required-full', 'viewer-snapshot-tests'}
            | {f'required-risk-{idx}' for idx in range(scale_count)}
        )
        root_manifest = tomllib.loads((repo_root / 'Cargo.toml').read_text(encoding='utf-8'))
        member_manifests = {}
        member_dirs = {}
        full_only_tests = set()
        for member in root_manifest.get('workspace', {}).get('members', []):
            member_dir = repo_root / member
            manifest = tomllib.loads((member_dir / 'Cargo.toml').read_text(encoding='utf-8'))
            pkg_name = manifest.get('package', {}).get('name')
            if not pkg_name:
                continue
            member_dirs[pkg_name] = member_dir
            member_manifests[pkg_name] = manifest
            for test_sec in manifest.get('test', []):
                if (isinstance(test_sec, dict) and test_sec.get('name')
                        and 'test_tier_full' in (test_sec.get('required-features') or ())):
                    full_only_tests.add((pkg_name, 'test', test_sec['name']))

        target_scan_cache = {}
        def get_target_scan(pkg, kind, tname):
            key = (pkg, kind, tname)
            if key not in target_scan_cache:
                mdir = member_dirs[pkg]
                manifest = member_manifests[pkg]
                feat_table = manifest.get('features', {})
                req_feats = resolve_crate_features(feat_table, ('default', 'test_tier_required'))
                full_feats = resolve_crate_features(feat_table, ('default', 'test_tier_required', 'test_tier_full'))
                root_file = None
                if kind == 'lib':
                    lib_rel = (manifest.get('lib') or {}).get('path', 'src/lib.rs')
                    cand = mdir / lib_rel
                    root_file = cand if cand.is_file() else None
                elif kind == 'test':
                    explicit = next(
                        (t.get('path') for t in manifest.get('test', ()) if isinstance(t, dict) and t.get('name') == tname and t.get('path')),
                        None,
                    )
                    for cand in ([mdir / explicit] if explicit else [mdir / 'tests' / f'{tname}.rs', mdir / 'tests' / tname / 'main.rs']):
                        if cand.is_file():
                            root_file = cand
                            break
                mods, fns = scan_rust_tree(root_file) if root_file is not None else ([], [])
                target_scan_cache[key] = (mods, fns, req_feats, full_feats)
            return target_scan_cache[key]

        lib_required_batches = {
            (r['package'], r['target_name']): r['elapsed_ms']
            for r in harnesses
            if r['target_kind'] == 'lib' and r['variant'] == 'required' and r['mode'] == 'batch'
        }
        violations = []
        for row in harnesses:
            pkg, kind, name, variant, mode, sel, ms = (
                row['package'], row['target_kind'], row['target_name'],
                row['variant'], row['mode'], row['selector'], row['elapsed_ms'],
            )
            if variant not in allowed_variants:
                violations.append(f'unknown cost variant {variant!r} on {pkg}:{kind}:{name}')
            if variant == 'required' and (pkg, kind, name) in full_only_tests:
                violations.append(f'{pkg}:{name} requires test_tier_full in Cargo.toml; use variant="required-full"')
            if mode in ('exact', 'filter'):
                mods, fns, req_feats, full_feats = get_target_scan(pkg, kind, name)
                exists, full_only = evaluate_selector(mods, fns, req_feats, full_feats, mode, sel)
                if not exists:
                    violations.append(f'dead {mode} selector {sel!r} in {pkg}:{kind}:{name}')
                elif variant == 'required' and full_only:
                    violations.append(f'test_tier_full-gated {mode} selector {sel!r} in {pkg} registered under variant="required"')
                if variant == 'required' and kind == 'lib':
                    parent_ms = lib_required_batches.get((pkg, name))
                    if parent_ms is None:
                        violations.append(f'{pkg}:{name} has required {mode} hint without parent required batch row')
                    elif ms > parent_ms:
                        violations.append(f'{pkg}:{name} required {mode} {sel!r} ({ms}ms) exceeds parent batch ({parent_ms}ms)')
                    if ms > 300_000:
                        violations.append(f'{pkg}:{name} required {mode} {sel!r} ({ms}ms) exceeds 300s pr-fast ceiling')
        self.assertEqual(violations, [], '\n'.join(violations))

    def test_old_baseline_cannot_be_enrolled_by_candidate_configuration(self):
        self.write(self.source, 'pub fn target_cut() -> u64 { 2 }\n')
        head = self.commit()
        self.write('scripts/ci-required-scope.json', json.dumps(self.config) + '\n')
        candidate_head = self.commit()
        for version in (None, 1):
            old = copy.deepcopy(self.config)
            if version is None:
                old.pop('ordinary_artifact_partition_version')
                old.pop('ordinary_artifact_delivery_version', None)
                old.pop('ordinary_harness_costs', None)
            else:
                old['ordinary_artifact_partition_version'] = version
            with self.subTest(version=version):
                selected = selector.select(old, self.base, head, profile='pr-fast')
                self.assertNotIn('ordinary_partitions', selected)
                candidate = selector.select(old, self.base, candidate_head, profile='pr-fast')
                self.assertNotEqual(candidate.get('ordinary_artifact_partition_version'), 2)

    def test_full_profiles_and_policy_changes_keep_the_existing_complete_path(self):
        self.write(self.source, 'pub fn target_cut() -> u64 { 2 }\n'
                   '#[cfg(feature="test_tier_full")] #[test] fn added_full_case() {}\n')
        head = self.commit()
        legacy_cfg = {k: v for k, v in self.config.items() if k != 'ordinary_universal_sharding_version'}
        legacy_changed = selector.select(legacy_cfg, self.base, head, profile='pr-fast')
        self.assertIs(legacy_changed['test_policy_changed'], True)
        self.assertNotEqual(legacy_changed.get('ordinary_artifact_partition_version'), 2)
        self.assertNotEqual(legacy_changed.get('ordinary_artifact_delivery_version'), 2)
        changed = selector.select(self.config, self.base, head, profile='pr-fast')
        self.assertIs(changed['test_policy_changed'], True)
        self.assertEqual(changed['ordinary_required_tier_lock_version'], 1)
        self.assertEqual(changed['ordinary_universal_sharding_version'], 1)
        self.assertEqual(changed['ordinary_dynamic_partition_version'], 1)
        self.assertEqual(changed['ordinary_artifact_partition_version'], 2)
        self.assertEqual(changed['ordinary_artifact_delivery_version'], 2)
        self.assertEqual(changed['ordinary_partitions'], ['native-0', 'native-1'])
        self.assertNotIn('build_policy', changed['architecture'])
        unlocked_cfg = {k: v for k, v in self.config.items() if k != 'ordinary_required_tier_lock_version'}
        unlocked_changed = selector.select(unlocked_cfg, self.base, head, profile='pr-fast')
        self.assertEqual(unlocked_changed['ordinary_partitions'], ['native-0', 'native-1', 'native-2', 'native-3'])
        self.assertNotIn('ordinary_dynamic_partition_version', unlocked_changed)
        for profile in ('periodic-full', 'candidate-full'):
            with self.subTest(profile=profile):
                complete = selector.full_plan(self.config, profile, head)
                self.assertEqual(complete['ordinary_artifact_partition_version'], 1)
                self.assertEqual(complete['ordinary_artifact_delivery_version'], 1)
                self.assertNotIn('ordinary_universal_sharding_version', complete)
                self.assertEqual(complete['ordinary_partitions'],
                                 ['runtime', 'component-libs', 'integrations-0', 'integrations-1'])

    def test_targeted_policy_change_partitions_preserve_the_complete_original_plan(self):
        for package in ('oasis7_runtime_host', 'oasis7_viewer_runtime'):
            self.write(f'crates/{package}/Cargo.toml',
                       f'[package]\nname="{package}"\nversion="0.1.0"\n'
                       '[dependencies]\noasis7_chain_runtime={path="../oasis7_chain_runtime"}\n'
                       '[features]\ntest_tier_required=[]\ntest_tier_full=["test_tier_required"]\n')
            self.write(f'crates/{package}/src/lib.rs', '')
        self.base = self.commit()
        self.write(self.source, 'pub fn target_cut() -> u64 { 2 }\n'
                   '#[cfg(feature="test_tier_full")] #[test] fn added_full_case() {}\n')
        head = self.commit()
        physical = {'ordinary_artifact_partition_version', 'ordinary_partitions',
                    'ordinary_artifact_delivery_version', 'ordinary_harness_costs',
                    'ordinary_universal_sharding_version', 'ordinary_dynamic_partition_version',
                    'ordinary_controls_in_rust_baseline_version',
                    'ordinary_clippy_group', 'ordinary_wasm_group'}
        legacy_config = {key: value for key, value in self.config.items() if key not in physical}
        v1_policy_config = {key: value for key, value in self.config.items()
                            if key != 'ordinary_universal_sharding_version'}
        for profile in ('pr-fast', 'main-fast'):
            with self.subTest(profile=profile):
                selected = selector.select(self.config, self.base, head, profile=profile)
                v1_selected = selector.select(v1_policy_config, self.base, head, profile=profile)
                legacy = selector.select(legacy_config, self.base, head, profile=profile)
                self.assertEqual(selected['scope'], 'targeted')
                self.assertIs(selected['test_policy_changed'], True)
                self.assertEqual(selected['ordinary_required_tier_lock_version'], 1)
                self.assertEqual(selected['oasis7_required_packages'],
                                 ['oasis7_chain_runtime', 'oasis7_runtime_host', 'oasis7_viewer_runtime'])
                self.assertEqual(selected['ordinary_universal_sharding_version'], 1)
                self.assertEqual(selected['ordinary_dynamic_partition_version'], 1)
                self.assertEqual(selected['ordinary_artifact_partition_version'], 2)
                self.assertEqual(selected['ordinary_artifact_delivery_version'], 2)
                self.assertEqual(selected['ordinary_partitions'],
                                 ['native-0', 'native-1'])
                self.assertEqual(v1_selected['ordinary_artifact_partition_version'], 1)
                self.assertEqual(v1_selected['ordinary_artifact_delivery_version'], 1)
                self.assertEqual(v1_selected['ordinary_partitions'],
                                 ['runtime', 'component-libs', 'integrations-0', 'integrations-1'])
                self.assertNotIn('ordinary_partitions', legacy)
                self.assertEqual({key: value for key, value in selected.items() if key not in physical and key != 'ordinary_execution_contract'},
                                 {key: value for key, value in legacy.items() if key != 'ordinary_execution_contract'})
                output = Path('github-output-' + profile)
                with patch.object(sys, 'argv', ['planner', '--base-ref', self.base, '--head-ref', head,
                        '--profile', profile, '--config', str(HERE / 'ci-required-scope.json'),
                        '--formal-config', str(Path.cwd() / 'absent-formal.json'), '--github-output', str(output)]), \
                     contextlib.redirect_stdout(io.StringIO()):
                    selector.main()
                projected = dict(line.split('=', 1) for line in output.read_text().splitlines())
                self.assertEqual(json.loads(projected['plan']), selected)
                self.assertEqual(json.loads(projected['ordinary_partitions']), selected['ordinary_partitions'])
                self.assertEqual(projected['run_oasis7_required'], 'true')

    def test_policy_partition_admission_requires_the_complete_layout_and_execution_contract(self):
        original = dict(scope='targeted', groups=['oasis7_required'], execution_profile='pr-fast',
                        test_policy_changed=True,
                        oasis7_required_packages=['oasis7', 'oasis7_chain_runtime'])
        legacy_cfg = {k: v for k, v in self.config.items() if k != 'ordinary_universal_sharding_version'}
        changes = [
            ('oasis7_required_packages', [package for package in original['oasis7_required_packages']
                                         if package != missing])
            for missing in original['oasis7_required_packages']
        ] + [
            ('oasis7_required_packages', None), ('oasis7_required_packages', 'oasis7'),
            ('ordinary_execution', 'inline'), ('fast_execution_version', 1),
            ('ordinary_partition_version', 1), ('ordinary_fast_targets', []),
            ('ordinary_full_fast_targets', []), ('groups', ['baseline']),
            ('execution_profile', 'candidate-full'), ('execution_profile', 'periodic-full'),
            *[('test_policy_changed', value) for value in (None, 1, 0, '', [], {}, 'true')],
        ]
        for key, value in changes:
            with self.subTest(key=key, value=value):
                selected = original | {key: value}
                selector.complete_ordinary_partitions(legacy_cfg, selected)
                self.assertNotIn('ordinary_artifact_partition_version', selected)
                self.assertNotIn('ordinary_artifact_delivery_version', selected)
        for version in (1, 2):
            selected = copy.deepcopy(original)
            selector.complete_ordinary_partitions(legacy_cfg | {'ordinary_artifact_partition_version': version}, selected)
            self.assertEqual(selected['ordinary_artifact_partition_version'], 1)
            self.assertEqual(selected['ordinary_artifact_delivery_version'], 1)
        selected_v2 = copy.deepcopy(original)
        selector.complete_ordinary_partitions(self.config, selected_v2)
        self.assertEqual(selected_v2['ordinary_universal_sharding_version'], 1)
        self.assertEqual(selected_v2['ordinary_artifact_partition_version'], 2)
        self.assertEqual(selected_v2['ordinary_artifact_delivery_version'], 2)
        old = {key: value for key, value in self.config.items() if key not in (
            'ordinary_artifact_partition_version', 'ordinary_artifact_delivery_version',
            'ordinary_harness_costs', 'ordinary_universal_sharding_version')}
        selected = copy.deepcopy(original)
        selector.complete_ordinary_partitions(old, selected)
        self.assertEqual(selected, original)

    def test_only_eligible_noninline_chain_runtime_with_explicit_unchanged_policy_is_partitioned(self):
        original = dict(scope='targeted', groups=['oasis7_required'], execution_profile='pr-fast',
                        test_policy_changed=False, oasis7_required_packages=['oasis7_chain_runtime'])
        legacy_cfg = {k: v for k, v in self.config.items() if k != 'ordinary_universal_sharding_version'}
        for key, value in [
            ('ordinary_execution', 'inline'), ('oasis7_required_packages', ['oasis7_runtime']),
            ('groups', ['baseline']), ('execution_profile', 'candidate-full'),
            *[('test_policy_changed', item) for item in (None, True, 0, '', [], {}, 'false')],
        ]:
            with self.subTest(key=key, value=value):
                selected = original | {key: value}
                selector.complete_ordinary_partitions(legacy_cfg, selected)
                self.assertNotIn('ordinary_artifact_partition_version', selected)
        # Under universal sharding, multi-harness packages (>=4 costed harnesses) and boolean test_policy_changed
        # enroll into v2, while single-harness non-chain_runtime packages and non-boolean policy values remain excluded.
        for packages, expected_partitions in (
                (['oasis7_runtime'], ['controls', 'native-0', 'native-1', 'native-2', 'native-3']),
                (['oasis7_world_state'], ['controls', 'native-0', 'native-1', 'native-2', 'native-3']),
                (['oasis7_game_client'], ['controls', 'native-0', 'native-1', 'native-2', 'native-3']),
                (['oasis7_ops_tools'], ['controls', 'native-0', 'native-1']),
        ):
            selected = original | {'oasis7_required_packages': packages}
            selector.complete_ordinary_partitions(self.config, selected)
            self.assertEqual(selected['ordinary_universal_sharding_version'], 1)
            self.assertEqual(selected['ordinary_artifact_partition_version'], 2)
            self.assertEqual(selected['ordinary_partitions'], expected_partitions)
        single_leaf = original | {'oasis7_required_packages': ['oasis7_cas']}
        selector.complete_ordinary_partitions(self.config, single_leaf)
        self.assertNotIn('ordinary_artifact_partition_version', single_leaf)
        for bad_policy in (None, 0, 1, '', [], {}, 'false'):
            invalid_policy = original | {'test_policy_changed': bad_policy}
            selector.complete_ordinary_partitions(self.config, invalid_policy)
            self.assertNotIn('ordinary_artifact_partition_version', invalid_policy)
        for version in (None, False, True, 0, 3, '2'):
            with self.subTest(version=version), self.assertRaisesRegex(ValueError, 'ordinary artifact'):
                selector.validate_config(self.config | {'ordinary_artifact_partition_version': version})
        for invalid in (None, False, True, 0, 2, '1', 1.0):
            with self.subTest(universal=invalid), self.assertRaisesRegex(ValueError, 'ordinary universal sharding'):
                selector.validate_config(self.config | {'ordinary_universal_sharding_version': invalid})
        selector.validate_config(self.config | {'ordinary_artifact_partition_version': 1})
        selector.validate_config(self.config)

    def test_delivery_versions_preserve_old_authority_and_complete_profiles(self):
        self.write(self.source, 'pub fn target_cut() -> u64 { 2 }\n')
        head = self.commit()
        old = dict(self.config)
        old.pop('ordinary_artifact_delivery_version')
        for profile in ('periodic-full', 'candidate-full'):
            current = selector.full_plan(self.config, profile, head)
            legacy = selector.full_plan(old, profile, head)
            self.assertEqual(current.pop('ordinary_artifact_delivery_version'), 1)
            self.assertEqual(current, legacy)
        for profile in ('pr-fast', 'main-fast'):
            current = selector.select(self.config, self.base, head, profile=profile)
            self.assertEqual(current.pop('ordinary_artifact_delivery_version'), 2)
            self.assertEqual(current.pop('ordinary_universal_sharding_version'), 1)
            for legacy_config in (old, self.config | {'ordinary_artifact_delivery_version': 1}):
                legacy = selector.select(legacy_config, self.base, head, profile=profile)
                self.assertEqual(legacy['ordinary_artifact_partition_version'], 2)
                self.assertNotIn('ordinary_artifact_delivery_version', legacy)
                self.assertNotIn('ordinary_universal_sharding_version', legacy)
                self.assertEqual({k: v for k, v in current.items() if k != 'ordinary_execution_contract'},
                                 {k: v for k, v in legacy.items() if k != 'ordinary_execution_contract'})
        # A candidate with delivery=2 cannot enroll the old BASE in either the
        # new full/fast partition or the new transport, even on a policy fallback.
        self.write('scripts/ci-required-scope.json', json.dumps(self.config) + '\n')
        self.write(self.source, 'pub fn target_cut() -> u64 { 2 }\n'
                   '#[cfg(feature="test_tier_full")] #[test] fn added_full_case() {}\n')
        migration = self.commit()
        for config in (old, self.config | {'ordinary_artifact_delivery_version': 1}, self.config):
            current = selector.select(config, self.base, migration, profile='pr-fast')
            self.assertIs(current['test_policy_changed'], True)
            expected_v = 2 if config is self.config else 1
            self.assertEqual(current['ordinary_artifact_partition_version'], expected_v)
            self.assertEqual(current.get('ordinary_artifact_delivery_version'),
                             None if config is old else expected_v)
        for version in (True, False, None, 0, 3, '1'):
            with self.subTest(version=version), self.assertRaises(ValueError):
                selector.validate_config(self.config | {'ordinary_artifact_delivery_version': version})
        for partition_version in (1, 2):
            for delivery_version in (1, 2):
                selector.validate_config(self.config | {'ordinary_artifact_partition_version': partition_version,
                                                       'ordinary_artifact_delivery_version': delivery_version})

    def test_full_fast_keeps_v1_when_any_existing_case_partition_condition_is_missing(self):
        original = dict(scope='full', groups=['oasis7_required'], execution_profile='pr-fast',
                        test_policy_changed=False, oasis7_required_packages=['oasis7_chain_runtime'])
        for key, value in [('scope', 'explicit-full'), ('execution_profile', 'periodic-full'),
                           ('execution_profile', 'candidate-full'),
                           ('test_policy_changed', None), ('ordinary_fast_targets', []),
                           ('ordinary_full_fast_targets', []), ('oasis7_required_packages', ['oasis7_cas'])]:
            with self.subTest(key=key, value=value):
                selected = original | {key: value}
                selector.complete_ordinary_partitions(self.config, selected)
                self.assertEqual(selected['ordinary_artifact_partition_version'], 1)
                self.assertEqual(selected['ordinary_artifact_delivery_version'], 1)
                self.assertNotIn('ordinary_harness_costs', selected)

    def test_architecture_artifact_build_policy_v2_excludes_manifests_cfg_and_historical_sources(self):
        # Historical tested_sha lacking architecture_artifact_build_policy_version withholds v2.
        historical_cfg = {k: v for k, v in self.config.items() if k != 'architecture_artifact_build_policy_version'}
        self.write('scripts/ci-required-scope.json', json.dumps(historical_cfg))
        historical_base = self.commit()
        self.write(self.source, 'pub fn target_cut() -> u64 { 2 }\n')
        historical_tested = self.commit()
        self.write('scripts/ci-required-scope.json', json.dumps(self.config))
        new_policy = self.commit()
        mixed = selector.select(
            self.config,
            historical_base,
            historical_tested,
            historical_tested,
            profile='pr-fast',
            policy_ref=new_policy,
        )
        self.assertEqual(mixed['scope'], 'targeted')
        self.assertNotIn('build_policy', mixed['architecture'])

        # Candidate cannot self-enrol when BASE policy lacks architecture_artifact_build_policy_version.
        self.assertNotIn(
            'build_policy',
            selector.select(historical_cfg, historical_base, new_policy, profile='pr-fast')['architecture'],
        )

        # Manifest edits and scoped production #[cfg(...)] changes retain extra architecture profile checks.
        self.git('checkout', '-q', self.base)
        self.write('crates/oasis7_chain_runtime/Cargo.toml',
                   Path('crates/oasis7_chain_runtime/Cargo.toml').read_text() + '\n# manifest comment\n')
        manifest_head = self.commit()
        self.assertNotIn(
            'build_policy',
            selector.select(self.config, self.base, manifest_head, profile='pr-fast')['architecture'],
        )

        self.git('checkout', '-q', self.base)
        self.write(self.source, '#[cfg(unix)]\npub fn target_cut() -> u64 { 3 }\n')
        cfg_head = self.commit()
        cfg_plan = selector.select(self.config, self.base, cfg_head, profile='pr-fast')
        self.assertEqual(cfg_plan['scope'], 'targeted')
        self.assertNotIn('build_policy', cfg_plan['architecture'])

    def test_universal_sharding_withheld_for_historical_tested_source_and_candidate_self_enrol(self):
        historical_cfg = {k: v for k, v in self.config.items() if k != 'ordinary_universal_sharding_version'}
        self.write('scripts/ci-required-scope.json', json.dumps(historical_cfg))
        historical_base = self.commit()
        self.write(self.source, 'pub fn target_cut() -> u64 { 2 }\n'
                   '#[cfg(feature="test_tier_full")] #[test] fn added_full_case() {}\n')
        historical_tested = self.commit()
        self.write('scripts/ci-required-scope.json', json.dumps(self.config))
        new_policy = self.commit()
        mixed = selector.select(
            self.config,
            historical_base,
            historical_tested,
            historical_tested,
            profile='pr-fast',
            policy_ref=new_policy,
        )
        self.assertIs(mixed['test_policy_changed'], True)
        self.assertNotIn('ordinary_universal_sharding_version', mixed)
        self.assertNotIn('ordinary_artifact_partition_version', mixed)

        # Candidate cannot self-enrol when BASE policy lacks ordinary_universal_sharding_version.
        candidate_attempt = selector.select(historical_cfg, historical_base, new_policy, profile='pr-fast')
        self.assertNotIn('ordinary_universal_sharding_version', candidate_attempt)

    def test_runtime_full_wasm_plans_keep_stage4_v2_decoupled_from_producer_docker(self):
        runtime_policy_plan = dict(
            scope='targeted',
            groups=['oasis7_required'],
            execution_profile='pr-fast',
            test_policy_changed=True,
            oasis7_required_packages=['oasis7', 'oasis7_chain_runtime', 'oasis7_runtime', 'oasis7_viewer_runtime'],
        )
        selector.complete_ordinary_partitions(self.config, runtime_policy_plan)
        self.assertEqual(runtime_policy_plan['ordinary_universal_sharding_version'], 1)
        self.assertEqual(runtime_policy_plan['ordinary_artifact_partition_version'], 2)
        self.assertEqual(runtime_policy_plan['ordinary_artifact_delivery_version'], 2)

        non_runtime_policy_plan = dict(
            scope='targeted',
            groups=['oasis7_required'],
            execution_profile='pr-fast',
            test_policy_changed=True,
            oasis7_required_packages=['oasis7', 'oasis7_chain_runtime', 'oasis7_viewer_runtime'],
        )
        selector.complete_ordinary_partitions(self.config, non_runtime_policy_plan)
        self.assertEqual(non_runtime_policy_plan['ordinary_universal_sharding_version'], 1)
        self.assertEqual(non_runtime_policy_plan['ordinary_artifact_partition_version'], 2)
        self.assertEqual(non_runtime_policy_plan['ordinary_artifact_delivery_version'], 2)

        runtime_lib_risk_plan = dict(
            scope='targeted',
            groups=['oasis7_required'],
            execution_profile='pr-fast',
            test_policy_changed=False,
            oasis7_required_packages=['oasis7_chain_runtime', 'oasis7_runtime'],
            ordinary_risk_targets=[dict(
                package='oasis7_runtime', target_kind='lib', target_name='oasis7_runtime',
                default_features=True, features=['test_tier_full'], cases=['wasm_case'],
            )],
        )
        selector.complete_ordinary_partitions(self.config, runtime_lib_risk_plan)
        self.assertEqual(runtime_lib_risk_plan['ordinary_universal_sharding_version'], 1)
        self.assertEqual(runtime_lib_risk_plan['ordinary_artifact_partition_version'], 2)
        self.assertEqual(runtime_lib_risk_plan['ordinary_artifact_delivery_version'], 2)

        runtime_test_risk_plan = dict(
            runtime_lib_risk_plan,
            ordinary_risk_targets=[dict(
                package='oasis7_runtime', target_kind='test', target_name='incremental_full_scales',
                default_features=True, features=['test_tier_full'], cases=['scale_case'],
            )],
        )
        selector.complete_ordinary_partitions(self.config, runtime_test_risk_plan)
        self.assertEqual(runtime_test_risk_plan['ordinary_artifact_partition_version'], 2)
        self.assertEqual(runtime_test_risk_plan['ordinary_artifact_delivery_version'], 2)

    def test_leaf_production_cfg_preserves_native_fast_targets_without_policy_fallback(self):
        fast_cfg = copy.deepcopy(self.config)
        rt_key = next(k for k, v in fast_cfg['ordinary_fast_targets'].items()
                      if v['package'] == 'oasis7_chain_runtime' and v['target_kind'] == 'lib')
        fast_cfg['ordinary_fast_rules'] = [*fast_cfg['ordinary_fast_rules'],
                                           dict(paths=[self.source], targets=[rt_key], reason='chain runtime fast')]
        self.write(self.source, 'pub fn target_cut() -> u64 { 1 }\n#[cfg(target_os = "windows")] pub fn win() {}\n')
        head = self.commit()
        plan = selector.select(fast_cfg, self.base, head, profile='pr-fast')
        self.assertEqual(plan['scope'], 'targeted')
        self.assertIs(plan['test_policy_changed'], False)
        self.assertTrue(plan.get('ordinary_fast_targets'))
        self.assertTrue(any('production cfg changed' in r for r in plan['reasons']))
        # Probe 1A: unchanged test_tier_full body edit + production cfg must still trigger policy fallback.
        self.write(self.source, 'pub fn target_cut() -> u64 { 1 }\n#[cfg(feature = "test_tier_full")] #[test] fn full_only() { assert_eq!(1, 1); }\n')
        base_1a = self.commit()
        self.write(self.source, 'pub fn target_cut() -> u64 { 1 }\n#[cfg(feature = "test_tier_full")] #[test] fn full_only() { assert_eq!(1, 2); }\n#[cfg(target_os = "windows")] pub fn win() {}\n')
        plan_1a = selector.select(fast_cfg, base_1a, self.commit(), profile='pr-fast')
        self.assertIs(plan_1a['test_policy_changed'], True)
        self.assertFalse(plan_1a.get('ordinary_fast_targets'))
        # Probe 1E: case_prefixes non-prefixed required test body edit + production cfg drops narrow
        # ordinary_fast_targets (expanding to package-level required --tests) without flipping
        # test_policy_changed=True under ordinary_required_tier_lock_version=1 (legacy config still flips).
        filtered_cfg = copy.deepcopy(fast_cfg)
        filtered_cfg['ordinary_fast_targets'][rt_key].update(
            case_prefixes=['scoped::'], cases=['scoped::case_a'])
        self.write(self.source, 'pub fn target_cut() -> u64 { 1 }\n#[test] fn unrelated_prefix() { assert_eq!(1, 1); }\n')
        base_1e = self.commit()
        self.write(self.source, 'pub fn target_cut() -> u64 { 1 }\n#[test] fn unrelated_prefix() { assert_eq!(1, 2); }\n#[cfg(target_os = "windows")] pub fn win() {}\n')
        head_1e = self.commit()
        plan_1e = selector.select(filtered_cfg, base_1e, head_1e, profile='pr-fast')
        self.assertIs(plan_1e['test_policy_changed'], False)
        self.assertFalse(plan_1e.get('ordinary_fast_targets'))
        legacy_filtered_cfg = {k: v for k, v in filtered_cfg.items() if k != 'ordinary_required_tier_lock_version'}
        legacy_1e = selector.select(legacy_filtered_cfg, base_1e, head_1e, profile='pr-fast')
        self.assertIs(legacy_1e['test_policy_changed'], True)
        self.assertFalse(legacy_1e.get('ordinary_fast_targets'))

    def test_architecture_artifact_build_policy_v4_covers_portable_wasm_and_extended_consumers(self):
        self.write('crates/oasis7_viewer_runtime/Cargo.toml',
                   '[package]\nname="oasis7_viewer_runtime"\nversion="0.1.0"\n'
                   '[dependencies]\noasis7_chain_runtime={path="../oasis7_chain_runtime"}\n'
                   '[features]\ntest_tier_required=[]\ntest_tier_full=["test_tier_required"]\n')
        self.write('crates/oasis7_viewer_runtime/src/lib.rs', '')
        self.write('crates/oasis7_viewer/Cargo.toml',
                   '[package]\nname="oasis7_viewer"\nversion="0.1.0"\n'
                   '[dependencies]\noasis7_viewer_runtime={path="../oasis7_viewer_runtime"}\n')
        self.write('crates/oasis7_viewer/src/lib.rs', '')
        self.base = self.commit()
        self.write(self.source, 'pub fn target_cut() -> u64 { 2 }\n')
        head = self.commit()
        selected = selector.select(self.config, self.base, head, profile='pr-fast')
        self.assertEqual(selected['scope'], 'targeted')
        self.assertEqual(selected['oasis7_required_wasm_packages'], ['oasis7_viewer_runtime'])
        self.assertIn('viewer_js_required', selected['groups'])
        self.assertEqual(selected['architecture']['build_policy_version'], 4)
        self.assertEqual(selected['architecture']['build_policy'], 'ordinary-targets')
        self.assertEqual(
            selected['architecture']['consumer_groups']['viewer_js_required'],
            ['oasis7_viewer'],
        )


if __name__ == '__main__':
    unittest.main()
