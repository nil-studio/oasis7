#!/usr/bin/env python3
"""Real, offline Cargo fixtures for architecture profile tiering (v5/v6 and defer-full-tests v1/v2)."""
import copy
import importlib.util
import json
import os
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

TESTS_DIR = Path(__file__).resolve().parent
HERE = TESTS_DIR.parent

if '_cargo_dev_arch_base_tests' in sys.modules:
    _base = sys.modules['_cargo_dev_arch_base_tests']
else:
    _base_spec = importlib.util.spec_from_file_location(
        '_cargo_dev_arch_base_tests', TESTS_DIR / 'cargo-dev-architecture.test.py'
    )
    _base = importlib.util.module_from_spec(_base_spec)
    sys.modules['_cargo_dev_arch_base_tests'] = _base
    _base_spec.loader.exec_module(_base)

checker = _base.checker


class ArchitectureTieringTests(unittest.TestCase):
    write = _base.CargoBoundaries.write
    package = _base.CargoBoundaries.package
    command = _base.CargoBoundaries.command
    setUp = _base.OrdinaryTargetBuildPolicy.setUp
    commit = _base.OrdinaryTargetBuildPolicy.commit
    plan = _base.OrdinaryTargetBuildPolicy.plan
    inspect = _base.OrdinaryTargetBuildPolicy.inspect
    cli = _base.OrdinaryTargetBuildPolicy.cli

    def test_artifact_mode_v5_accepts_standalone_support_reader_and_rejects_misuse(self):
        self.write(
            'Cargo.toml',
            '[workspace]\nresolver="2"\nmembers=["root","middle","forbidden","other","tools/action_seed_codegen"]\n'
            '[workspace.dependencies]\nrenamed={package="forbidden",path="forbidden"}\n',
        )
        self.write(
            'other/Cargo.toml',
            '[package]\nname="oasis7_viewer_runtime"\nversion="0.1.0"\nedition="2024"\n'
            '[dependencies]\nruntime={package="oasis7_runtime",path="../middle"}\n',
        )
        self.write('other/src/lib.rs', '')
        self.write(
            'tools/action_seed_codegen/Cargo.toml',
            '[package]\nname="action_seed_codegen"\nversion="0.1.0"\nedition="2024"\n',
        )
        self.write('tools/action_seed_codegen/src/lib.rs', 'pub fn codegen_check() -> bool { true }\n')
        scope_policy = {
            'architecture_artifact_build_policy_version': 1,
            'oasis7_required_packages': ['oasis7_runtime', 'oasis7_chain_runtime', 'oasis7_viewer_runtime'],
            'oasis7_required_wasm_packages': ['oasis7_viewer_runtime'],
            'workspace_support_profiles': ['action_seed_codegen'],
            'package_groups': {
                'root': ['node', 'workspace_support'],
                'action_seed_codegen': ['workspace_support'],
            },
        }
        self.write('scripts/ci-required-scope.json', json.dumps(scope_policy))
        self.command('git', 'add', 'scripts/ci-required-scope.json', 'tools/action_seed_codegen')
        self.commit()
        base_sha = self.sha

        self.write('middle/src/lib.rs', 'pub fn changed_ordinary() -> u8 { 2 }\n')
        self.write('root/src/lib.rs', 'compile_error!("upper consumer deferred in v5");\n')
        self.commit()

        v5 = dict(
            fast_plan_version=1,
            execution_profile='pr-fast',
            scope='targeted',
            ordinary_artifact_partition_version=2,
            ordinary_artifact_delivery_version=2,
            ordinary_controls_in_rust_baseline_version=1,
            ordinary_clippy_group='rust_baseline',
            ordinary_wasm_group='rust_baseline',
            ordinary_partitions=['native-0', 'native-1', 'native-2', 'native-3'],
            groups=['baseline', 'rust_baseline', 'oasis7_required', 'node', 'workspace_support'],
            workspace_support_profiles=['action_seed_codegen'],
            affected_packages=['action_seed_codegen', 'oasis7_runtime', 'oasis7_viewer_runtime', 'root'],
            source_sha=self.sha,
            tested_sha=self.sha,
            policy_sha=base_sha,
            test_policy_changed=False,
            fast_plan_exceptions=[],
            formal_suites=[],
            risk_test_inventory_version=1,
            ordinary_risk_targets=[dict(
                package='oasis7_runtime',
                target_kind='test',
                target_name='incremental_full_scales',
                default_features=True,
                features=['test_tier_full'],
                cases=['scale_case'],
            )],
            oasis7_required_wasm_packages=['oasis7_viewer_runtime'],
            oasis7_required_packages=['oasis7_runtime', 'oasis7_chain_runtime', 'oasis7_viewer_runtime'],
            architecture=dict(
                version=1,
                mode='targeted',
                packages=['action_seed_codegen', 'oasis7_runtime'],
                base=base_sha,
                source=self.sha,
                tested=self.sha,
                build_policy_version=5,
                build_policy='ordinary-targets',
                consumer_groups={
                    'node': ['root'],
                    'workspace_support': ['action_seed_codegen', 'root'],
                },
            ),
        )
        report = self.inspect(v5)
        self.assertEqual(report['evidence']['selection']['build_policy'], 'ordinary-targets')
        self.assertEqual(report['evidence']['selection']['test_profile_tiering'], 'complete')
        self.assertEqual(report['timings']['graph_profiles'], 5)
        self.assertEqual(report['timings']['build_profiles'], 0)
        self.assertEqual(report['timings']['deferred_build_profiles'], 5)
        self.assertEqual(self.cli(v5).returncode, 0)

        for bad in (
            {'workspace_support_profiles': []},
            {
                'groups': ['baseline', 'rust_baseline', 'oasis7_required', 'node'],
                'architecture': dict(v5['architecture'], consumer_groups={'node': ['root']}),
            },
            {
                'architecture': dict(
                    v5['architecture'],
                    consumer_groups={'node': ['action_seed_codegen'], 'workspace_support': ['action_seed_codegen']},
                ),
            },
            {
                'architecture': dict(
                    v5['architecture'],
                    test_profile_tiering_version=1,
                    test_profile_tiering='defer-full-tests',
                ),
            },
            {
                'groups': [*v5['groups'], 'scenario_regression'],
                'architecture': dict(
                    v5['architecture'],
                    consumer_groups=v5['architecture']['consumer_groups'] | {'scenario_regression': ['root']},
                ),
            },
        ):
            with self.subTest(bad=bad), self.assertRaises(checker.InspectionError):
                self.inspect(v5 | bad)

        retired_v5 = v5 | {'architecture': dict(v5['architecture'], registry_retirement_version=1)}
        retired_v5_report = self.inspect(retired_v5)
        self.assertEqual(retired_v5_report['evidence']['selection']['mode'], 'full')
        self.assertEqual(retired_v5_report['timings']['deferred_build_profiles'], 0)
        self.assertNotEqual(self.cli(retired_v5).returncode, 0)

        # Reject if the inferred support reader is an architecture rule root.
        root_rule = dict(
            key='support-root',
            upstream='owner.md#fixture',
            roots=[dict(name='action_seed_codegen', source=None)],
            forbidden=[dict(name='forbidden', source=None)],
            kinds=['normal', 'build'],
            declaration_kinds=['normal', 'build', 'dev'],
            allows=[],
            exceptions=[],
            profiles=[dict(id='native', target='host', default_features=False, features=[], mode='production')],
            required_profiles=['native'],
        )
        self.config['rules'].append(root_rule)
        try:
            with self.assertRaisesRegex(checker.InspectionError, 'standalone support coverage'):
                self.inspect(v5)
        finally:
            self.config['rules'].pop()

        # Reject if direct ordinary input itself is registered as a support profile in BASE policy.
        support_ord_policy = dict(scope_policy, workspace_support_profiles=['action_seed_codegen', 'oasis7_runtime'])
        self.write('scripts/ci-required-scope.json', json.dumps(support_ord_policy))
        self.command('git', 'add', 'scripts/ci-required-scope.json')
        self.commit()
        bad_policy_plan = copy.deepcopy(v5)
        bad_policy_plan.update(source_sha=self.sha, tested_sha=self.sha, policy_sha=self.sha)
        bad_policy_plan['architecture'].update(base=self.sha, source=self.sha, tested=self.sha)
        with self.assertRaisesRegex(checker.InspectionError, 'direct ordinary architecture input'):
            self.inspect(bad_policy_plan)

        # Restore policy, then reject if the inferred support package directory was directly modified.
        self.write('scripts/ci-required-scope.json', json.dumps(scope_policy))
        self.command('git', 'add', 'scripts/ci-required-scope.json')
        self.commit()
        clean_base = self.sha
        self.write('tools/action_seed_codegen/src/lib.rs', 'pub fn codegen_check() -> bool { false }\n')
        self.command('git', 'add', 'tools/action_seed_codegen')
        self.commit()
        edited_support_sha = self.sha
        direct_edit_plan = copy.deepcopy(v5)
        direct_edit_plan.update(source_sha=edited_support_sha, tested_sha=edited_support_sha, policy_sha=clean_base)
        direct_edit_plan['architecture'].update(base=clean_base, source=edited_support_sha, tested=edited_support_sha)
        with self.assertRaisesRegex(checker.InspectionError, 'direct package directory changes'):
            self.inspect(direct_edit_plan)

        # Advancing architecture.base to source_sha cannot bypass policy_sha ancestry check.
        tampered_base_plan = copy.deepcopy(direct_edit_plan)
        tampered_base_plan['architecture']['base'] = edited_support_sha
        with self.assertRaisesRegex(checker.InspectionError, 'ancestry mismatch'):
            self.inspect(tampered_base_plan)

        # Rolling architecture.base back to an older ancestor cannot hide a revert since policy_sha.
        self.write('tools/action_seed_codegen/src/lib.rs', 'pub fn codegen_check() -> bool { true }\n')
        self.command('git', 'add', 'tools/action_seed_codegen')
        self.commit()
        reverted_sha = self.sha
        revert_hide_plan = copy.deepcopy(v5)
        revert_hide_plan.update(source_sha=reverted_sha, tested_sha=reverted_sha, policy_sha=edited_support_sha)
        revert_hide_plan['architecture'].update(base=clean_base, source=reverted_sha, tested=reverted_sha)
        with self.assertRaisesRegex(checker.InspectionError, 'direct package directory changes'):
            self.inspect(revert_hide_plan)

        # Legitimate 2-parent PR merge commit succeeds when main (not the PR) edited action_seed_codegen after fork.
        fork_base = self.sha
        self.write('middle/src/lib.rs', 'pub fn changed_ordinary() -> u8 { 99 }\n')
        self.commit()
        pr_source = self.sha
        self.command('git', 'checkout', '-q', fork_base)
        self.write('tools/action_seed_codegen/src/lib.rs', 'pub fn main_only_change() -> bool { true }\n')
        self.command('git', 'add', 'tools/action_seed_codegen')
        self.commit()
        main_target = self.sha
        self.command(
            'git', '-c', 'user.email=fixture@example.invalid', '-c', 'user.name=Fixture',
            'merge', '--no-ff', '-qm', 'simulated GitHub PR merge', pr_source,
        )
        self.sha = self.command('git', 'rev-parse', 'HEAD').strip()
        pr_merge_plan = copy.deepcopy(v5)
        pr_merge_plan.update(source_sha=pr_source, tested_sha=self.sha, policy_sha=main_target)
        pr_merge_plan['architecture'].update(base=main_target, source=pr_source, tested=self.sha)
        with patch.dict(os.environ, SOURCE_SHA=pr_source):
            merge_report = checker.inspect(self.root, self.config, plan=pr_merge_plan)
        self.assertEqual(merge_report['timings']['build_profiles'], 0)
        self.assertEqual(merge_report['timings']['deferred_build_profiles'], 5)

        # Reject if the inferred support reader has any reverse Cargo consumer (with clean support directory).
        clean_after_merge = self.sha
        self.package(
            'root',
            self.consumer_manifest.replace(
                '[dependencies]\n',
                '[dependencies]\naction_seed_codegen={path="../tools/action_seed_codegen"}\n',
                1,
            ),
        )
        self.commit()
        consumer_plan = copy.deepcopy(v5)
        consumer_plan.update(source_sha=self.sha, tested_sha=self.sha, policy_sha=clean_after_merge)
        consumer_plan['architecture'].update(base=clean_after_merge, source=self.sha, tested=self.sha)
        with self.assertRaisesRegex(checker.InspectionError, 'reverse consumers'):
            self.inspect(consumer_plan)

    def test_artifact_mode_v6_accepts_unwatched_support_reader_and_unconditional_test_policy(self):
        self.write(
            'Cargo.toml',
            '[workspace]\nresolver="2"\nmembers=["root","middle","forbidden","other","tools/action_seed_codegen"]\n'
            '[workspace.dependencies]\nrenamed={package="forbidden",path="forbidden"}\n',
        )
        self.write(
            'middle/Cargo.toml',
            '[package]\nname="oasis7_runtime"\nversion="0.1.0"\nedition="2024"\n'
            '[features]\ndefault=[]\ntest_tier_required=[]\ntest_tier_full=["test_tier_required"]\n',
        )
        self.write(
            'middle/src/lib.rs',
            'pub mod watched;\n'
            '#[cfg(test)]\n#[path = "sub_tests.rs"]\nmod tests;\n'
            '#[cfg(all(test, feature = "test_tier_full"))]\n#[path = "full_only_tests.rs"]\nmod full_tests;\n'
            '#[cfg(feature = "test_tier_full")]\npub fn gated_helper() -> u8 { 1 }\n',
        )
        self.write('middle/src/watched.rs', 'pub fn schema_v() -> u8 { 1 }\n')
        self.write('middle/src/sub_tests.rs', '#[test]\nfn base_case() { assert_eq!(1, 1); }\n')
        self.write('middle/src/full_only_tests.rs', '#[test]\nfn full_case() { assert_eq!(2, 2); }\n')
        self.write(
            'other/Cargo.toml',
            '[package]\nname="oasis7_viewer_runtime"\nversion="0.1.0"\nedition="2024"\n'
            '[dependencies]\nruntime={package="oasis7_runtime",path="../middle"}\n',
        )
        self.write('other/src/lib.rs', '')
        self.write(
            'tools/action_seed_codegen/Cargo.toml',
            '[package]\nname="action_seed_codegen"\nversion="0.1.0"\nedition="2024"\n',
        )
        self.write('tools/action_seed_codegen/src/lib.rs', 'pub fn codegen_check() -> bool { true }\n')
        self.write('root/src/lib.rs', 'compile_error!("upper consumer deferred in v6");\n')
        scope_policy = {
            'architecture_artifact_build_policy_version': 1,
            'oasis7_required_packages': ['oasis7_runtime', 'oasis7_chain_runtime', 'oasis7_viewer_runtime'],
            'oasis7_required_wasm_packages': ['oasis7_viewer_runtime'],
            'workspace_support_profiles': ['action_seed_codegen'],
            'workspace_support_profile_paths': {
                'action_seed_codegen': ['middle/src/watched.rs', 'tools/action_seed_codegen/**'],
            },
            'package_groups': {
                'root': ['node'],
                'action_seed_codegen': ['workspace_support'],
            },
        }
        self.write('scripts/ci-required-scope.json', json.dumps(scope_policy))
        self.command('git', 'add', 'scripts/ci-required-scope.json', 'tools/action_seed_codegen', 'middle')
        self.commit()
        base_sha = self.sha

        # 1. Unconditional #[derive] + #[test] edit in middle/src/sub_tests.rs with unwatched action_seed_codegen reader -> v6 passes!
        self.write(
            'middle/src/sub_tests.rs',
            '#[test]\nfn base_case() { assert_eq!(1, 1); }\n'
            '#[derive(Debug, PartialEq, Eq)]\nstruct Witness { v: u8 }\n'
            '#[test]\nfn new_unconditional_case() { assert_eq!(Witness { v: 3 }, Witness { v: 3 }); }\n',
        )
        self.commit()
        uncond_sha = self.sha
        exc_msg = 'test execution policy changed; full features and independent retirement review required'
        real_harness_costs = json.loads(
            (HERE / 'ci-required-scope.json').read_text(encoding='utf-8')
        )['ordinary_harness_costs']
        v6_plan = dict(
            fast_plan_version=1,
            execution_profile='pr-fast',
            scope='targeted',
            ordinary_artifact_partition_version=2,
            ordinary_artifact_delivery_version=2,
            ordinary_universal_sharding_version=1,
            ordinary_harness_costs=real_harness_costs,
            ordinary_controls_in_rust_baseline_version=1,
            ordinary_clippy_group='rust_baseline',
            ordinary_wasm_group='rust_baseline',
            ordinary_partitions=['native-0', 'native-1', 'native-2', 'native-3'],
            groups=['baseline', 'rust_baseline', 'oasis7_required', 'node'],
            affected_packages=['action_seed_codegen', 'oasis7_runtime', 'oasis7_viewer_runtime', 'root'],
            source_sha=uncond_sha,
            tested_sha=uncond_sha,
            policy_sha=base_sha,
            test_policy_changed=True,
            test_policy_paths=['middle/src/sub_tests.rs'],
            fast_plan_exceptions=[exc_msg],
            formal_suites=[],
            oasis7_required_wasm_packages=['oasis7_viewer_runtime'],
            oasis7_required_packages=['oasis7_runtime', 'oasis7_chain_runtime', 'oasis7_viewer_runtime'],
            architecture=dict(
                version=1,
                mode='targeted',
                packages=['action_seed_codegen', 'oasis7_runtime'],
                base=base_sha,
                source=uncond_sha,
                tested=uncond_sha,
                build_policy_version=6,
                build_policy='ordinary-targets',
                consumer_groups={'node': ['root']},
            ),
        )
        report = self.inspect(v6_plan)
        self.assertEqual(report['evidence']['selection']['build_policy'], 'ordinary-targets')
        self.assertEqual(report['timings']['graph_profiles'], 5)
        self.assertEqual(report['timings']['build_profiles'], 0)
        self.assertEqual(report['timings']['deferred_build_profiles'], 5)
        self.assertEqual(self.cli(v6_plan).returncode, 0)

        # Unknown future build_policy_version=7 falls back to profile-matrix without InspectionError.
        v7_fallback = self.inspect(
            v6_plan | {'architecture': dict(v6_plan['architecture'], build_policy_version=7)}
        )
        self.assertEqual(v7_fallback['evidence']['selection']['build_policy'], 'profile-matrix')
        self.assertEqual(v7_fallback['timings']['deferred_build_profiles'], 0)

        # 2. Watched file edited without selecting workspace_support -> rejected fail-closed.
        self.command('git', 'checkout', '-q', base_sha)
        self.write('middle/src/watched.rs', 'pub fn schema_v() -> u8 { 2 }\n')
        self.commit()
        watched_sha = self.sha
        bad_unwatched = copy.deepcopy(v6_plan)
        bad_unwatched.update(
            source_sha=watched_sha, tested_sha=watched_sha,
            test_policy_changed=False, test_policy_paths=[], fast_plan_exceptions=[],
        )
        bad_unwatched['architecture'].update(source=watched_sha, tested=watched_sha)
        with self.assertRaisesRegex(checker.InspectionError, 'unwatched support reader'):
            self.inspect(bad_unwatched)

        # 3. Adding #[cfg(feature = "test_tier_full")] test in sub_tests.rs -> rejected fail-closed.
        self.command('git', 'checkout', '-q', base_sha)
        self.write(
            'middle/src/sub_tests.rs',
            '#[test]\nfn base_case() { assert_eq!(1, 1); }\n'
            '#[cfg(feature = "test_tier_full")]\n#[test]\nfn added_full_gate() {}\n',
        )
        self.commit()
        bad_cfg_plan = copy.deepcopy(v6_plan)
        bad_cfg_plan.update(source_sha=self.sha, tested_sha=self.sha)
        bad_cfg_plan['architecture'].update(source=self.sha, tested=self.sha)
        with self.assertRaisesRegex(checker.InspectionError, 'conditional compilation gate'):
            self.inspect(bad_cfg_plan)

        # 4. Editing body inside existing #[cfg(feature = "test_tier_full")] item -> rejected fail-closed.
        self.command('git', 'checkout', '-q', base_sha)
        self.write(
            'middle/src/lib.rs',
            'pub mod watched;\n'
            '#[cfg(test)]\n#[path = "sub_tests.rs"]\nmod tests;\n'
            '#[cfg(all(test, feature = "test_tier_full"))]\n#[path = "full_only_tests.rs"]\nmod full_tests;\n'
            '#[cfg(feature = "test_tier_full")]\npub fn gated_helper() -> u8 { 99 }\n',
        )
        self.commit()
        enclosed_plan = copy.deepcopy(v6_plan)
        enclosed_plan.update(source_sha=self.sha, tested_sha=self.sha, test_policy_paths=['middle/src/lib.rs'])
        enclosed_plan['architecture'].update(source=self.sha, tested=self.sha)
        with self.assertRaisesRegex(checker.InspectionError, 'conditional compilation gate'):
            self.inspect(enclosed_plan)

        # 5. Editing submodule mounted behind #[cfg(all(test, feature = "test_tier_full"))] -> rejected fail-closed.
        self.command('git', 'checkout', '-q', base_sha)
        self.write(
            'middle/src/full_only_tests.rs',
            '#[test]\nfn full_case() { assert_eq!(2, 2); }\n#[test]\nfn second_full_case() {}\n',
        )
        self.commit()
        bad_route_plan = copy.deepcopy(v6_plan)
        bad_route_plan.update(
            source_sha=self.sha, tested_sha=self.sha, test_policy_paths=['middle/src/full_only_tests.rs']
        )
        bad_route_plan['architecture'].update(source=self.sha, tested=self.sha)
        with self.assertRaisesRegex(checker.InspectionError, 'target route'):
            self.inspect(bad_route_plan)

    def test_profile_tiering_defers_only_full_and_non_input_test_support_builds(self):
        self.package(
            'root',
            '[dependencies]\nruntime={package="oasis7_runtime",path="../middle"}\n'
            '[features]\ndefault=[]\nfull=[]\ntest_tier_required=[]\ntest_tier_full=["test_tier_required"]\n'
            'test-support=[]\n',
        )
        self.rule['profiles'] = [
            dict(id='native', target='host', default_features=False, features=[], mode='production'),
            dict(id='full_prod', target='host', default_features=True, features=['full'], mode='production'),
            dict(id='test_required', target='host', default_features=False, features=['test_tier_required'], mode='test'),
            dict(id='test_full', target='host', default_features=True, features=['test_tier_full'], mode='test'),
            dict(id='test_support', target='host', default_features=False, features=['test-support'], mode='test'),
        ]
        self.rule['required_profiles'] = [p['id'] for p in self.rule['profiles']]
        self.write(
            'root/src/lib.rs',
            'pub fn prod_ok() -> u8 { 1 }\n'
            '#[cfg(all(test, feature = "test_tier_full"))] compile_error!("deferred full test sentinel");\n'
            '#[cfg(all(test, feature = "test-support"))] compile_error!("conditional test-support sentinel");\n',
        )
        self.write('scripts/ci-required-scope.json', json.dumps({
            'architecture_artifact_build_policy_version': 1,
            'ordinary_artifact_partition_version': 2,
            'ordinary_controls_in_rust_baseline_version': 1,
            'oasis7_required_packages': ['oasis7_runtime'],
        }))
        self.command('git', 'add', 'scripts/ci-required-scope.json')
        self.commit()

        plan = dict(
            fast_plan_version=1,
            execution_profile='pr-fast',
            scope='targeted',
            groups=['baseline', 'rust_baseline', 'workspace_support'],
            workspace_support_profiles=['oasis7_runtime'],
            affected_packages=['oasis7_runtime', 'root'],
            oasis7_required_packages=[],
            oasis7_required_wasm_packages=[],
            source_sha=self.sha,
            tested_sha=self.sha,
            policy_sha=self.sha,
            test_policy_changed=False,
            fast_plan_exceptions=[],
            formal_suites=[],
            architecture=dict(
                version=1,
                mode='targeted',
                packages=['oasis7_runtime'],
                base=self.sha,
                source=self.sha,
                tested=self.sha,
                test_profile_tiering_version=1,
                test_profile_tiering='defer-full-tests',
            ),
        )
        # Non-input downstream root: production + test_required compile; test_full and test_support defer.
        report = self.inspect(plan)
        self.assertEqual(report['evidence']['selection']['build_policy'], 'profile-matrix')
        self.assertEqual(report['evidence']['selection']['test_profile_tiering'], 'defer-full-tests')
        self.assertEqual(report['timings']['graph_profiles'], 5)
        self.assertEqual(report['timings']['build_profiles'], 3)
        self.assertEqual(report['timings']['deferred_build_profiles'], 2)
        builds = {row['profile']['id']: row for row in report['results'] if row.get('view') == 'build'}
        self.assertEqual(builds['native']['status'], 'pass')
        self.assertEqual(builds['full_prod']['status'], 'pass')
        self.assertEqual(builds['test_required']['status'], 'pass')
        self.assertEqual(builds['test_full']['status'], 'deferred_to_full')
        self.assertEqual(builds['test_support']['status'], 'deferred_to_full')
        self.assertEqual(builds['test_full']['build_policy'], 'defer-full-tests')
        self.assertEqual(self.cli(plan).returncode, 0)

        # Direct input root: test_support on root MUST compile and catch its compile_error!, while test_full defers under v1.
        direct_root_plan = copy.deepcopy(plan)
        direct_root_plan['architecture']['packages'] = ['root']
        direct_fail = self.inspect(direct_root_plan)
        self.assertTrue(any(
            row['status'] == 'inspection_error' and 'conditional test-support sentinel' in row['reason']
            for row in direct_fail['results']
        ))
        self.write(
            'root/src/lib.rs',
            'pub fn prod_ok() -> u8 { 1 }\n'
            '#[cfg(all(test, feature = "test_tier_full"))] compile_error!("deferred full test sentinel");\n',
        )
        self.commit()
        for target_plan in (plan, direct_root_plan):
            target_plan.update(source_sha=self.sha, tested_sha=self.sha, policy_sha=self.sha)
            target_plan['architecture'].update(base=self.sha, source=self.sha, tested=self.sha)
        direct_ok = self.inspect(direct_root_plan)
        self.assertEqual(direct_ok['timings']['build_profiles'], 4)
        self.assertEqual(direct_ok['timings']['deferred_build_profiles'], 1)
        direct_builds = {row['profile']['id']: row for row in direct_ok['results'] if row.get('view') == 'build'}
        self.assertEqual(direct_builds['test_support']['status'], 'pass')
        self.assertEqual(direct_builds['test_full']['status'], 'deferred_to_full')

        # Unknown future integer version (3) and incompatible registry_retirement_version fall back to full matrix.
        for fallback_arch in (
            dict(plan['architecture'], test_profile_tiering_version=3),
            dict(plan['architecture'], registry_retirement_version=1),
        ):
            fallback = self.inspect(plan | {'architecture': fallback_arch})
            self.assertEqual(fallback['evidence']['selection']['test_profile_tiering'], 'complete')
            self.assertEqual(fallback['timings']['deferred_build_profiles'], 0)
            self.assertTrue(any(
                row['status'] == 'inspection_error' and 'deferred full test sentinel' in row['reason']
                for row in fallback['results']
            ))

        # Fail-closed validation on tampered / incompatible plans.
        for bad in (
            {'test_policy_changed': True},
            {'fast_plan_exceptions': ['manifest changed']},
            {'formal_suites': ['world-history']},
            {'scope': 'full'},
            {'execution_profile': 'periodic-full'},
            {'groups': ['baseline']},
            {'architecture': {k: v for k, v in plan['architecture'].items() if k != 'test_profile_tiering_version'}},
            {'architecture': dict(plan['architecture'], test_profile_tiering_version=True)},
            {'architecture': dict(plan['architecture'], test_profile_tiering='ordinary-targets')},
            {'architecture': dict(plan['architecture'], build_policy='ordinary-targets')},
            {'architecture': dict(plan['architecture'], packages=[])},
        ):
            with self.subTest(bad=bad), self.assertRaises(checker.InspectionError):
                self.inspect(plan | bad)

        # v2 tiering: unconditional test addition in upstream support package defers downstream root test_full & test_support,
        # while a direct non-ordinary root edit under v2 retains root's own test_full check fail-closed!
        base_v2 = self.sha
        self.write(
            'middle/src/lib.rs',
            '#[cfg(test)] mod tests {\n'
            '    #[test] fn fast_contract() { assert_eq!(2 + 2, 4); }\n'
            '    #[test] fn added_unconditional_support_test() { assert_eq!(3 + 3, 6); }\n'
            '}\n',
        )
        self.commit()
        exc_msg = 'test execution policy changed; full features and independent retirement review required'
        v2_tier_plan = dict(
            plan,
            source_sha=self.sha,
            tested_sha=self.sha,
            policy_sha=base_v2,
            test_policy_changed=True,
            test_policy_paths=['middle/src/lib.rs'],
            fast_plan_exceptions=[exc_msg],
            architecture=dict(
                version=1,
                mode='targeted',
                packages=['oasis7_runtime'],
                base=base_v2,
                source=self.sha,
                tested=self.sha,
                test_profile_tiering_version=2,
                test_profile_tiering='defer-full-tests',
            ),
        )
        v2_report = self.inspect(v2_tier_plan)
        self.assertEqual(v2_report['evidence']['selection']['test_profile_tiering'], 'defer-full-tests')
        self.assertEqual(v2_report['timings']['build_profiles'], 3)
        self.assertEqual(v2_report['timings']['deferred_build_profiles'], 2)

        locked_exc = 'test execution policy changed; required tier locked and architecture profile compile retained'
        v2_locked_ok = self.inspect(dict(v2_tier_plan, ordinary_required_tier_lock_version=1,
                                         fast_plan_exceptions=[locked_exc]))
        self.assertEqual(v2_locked_ok['evidence']['selection']['test_profile_tiering'], 'defer-full-tests')
        with self.assertRaises(checker.InspectionError):
            self.inspect(dict(v2_tier_plan, ordinary_required_tier_lock_version=1,
                              fast_plan_exceptions=[locked_exc],
                              test_tier_downgrade_paths=['middle/src/lib.rs']))

        # Direct edit on non-ordinary root under v2 keeps root's own test_full check active (catches sentinel!).
        self.command('git', 'checkout', '-q', base_v2)
        self.write(
            'root/src/lib.rs',
            'pub fn prod_ok() -> u8 { 1 }\n'
            '#[cfg(all(test, feature = "test_tier_full"))] compile_error!("deferred full test sentinel");\n'
            '#[cfg(test)] mod t { #[test] fn added_root_test() {} }\n',
        )
        self.commit()
        v2_direct_non_ord = copy.deepcopy(v2_tier_plan)
        v2_direct_non_ord.update(
            source_sha=self.sha, tested_sha=self.sha, test_policy_paths=['root/src/lib.rs']
        )
        v2_direct_non_ord['architecture'].update(packages=['root'], source=self.sha, tested=self.sha)
        v2_direct_report = self.inspect(v2_direct_non_ord)
        self.assertTrue(any(
            row['status'] == 'inspection_error' and 'deferred full test sentinel' in row['reason']
            for row in v2_direct_report['results']
        ))

    def test_deduplicates_only_exact_covered_builds_and_preserves_non_default_cfg_rs_only_changes(self):
        self.write(
            'middle/Cargo.toml',
            '[package]\nname="oasis7_runtime"\nversion="0.1.0"\nedition="2024"\n'
            '[features]\ndefault=["wasmtime"]\nwasmtime=[]\ntest_tier_required=[]\ntest_tier_full=[]\n'
            '[dependencies]\n',
        )
        self.write(
            'middle/src/lib.rs',
            '#[cfg(not(feature = "wasmtime"))]\npub fn non_default_cfg() -> u8 { 1 }\n'
            '#[cfg(feature = "wasmtime")]\npub fn default_cfg() -> u8 { 1 }\n'
            '#[cfg(all(feature = "test_tier_full", not(feature = "test_tier_required")))]\n'
            'pub fn full_only_cfg() -> u8 { 1 }\n',
        )
        self.write('scripts/ci-required-scope.json', json.dumps({'oasis7_required_packages': ['oasis7_runtime']}))
        self.command('git', 'add', 'scripts/ci-required-scope.json')
        self.rule['roots'] = [dict(name='oasis7_runtime', source=None)]
        self.rule['profiles'] = [
            dict(id='native', target='host', default_features=True, features=[], mode='production'),
            dict(id='lightweight', target='host', default_features=False, features=[], mode='production'),
            dict(id='test_tier_required', target='host', default_features=True, features=['test_tier_required'], mode='test'),
            dict(id='test_tier_full', target='host', default_features=True, features=['test_tier_full'], mode='test'),
        ]
        self.rule['required_profiles'] = ['native', 'lightweight', 'test_tier_required', 'test_tier_full']
        self.commit()
        plan = dict(
            fast_plan_version=1,
            execution_profile='pr-fast',
            scope='full',
            ordinary_artifact_partition_version=1,
            ordinary_artifact_delivery_version=1,
            ordinary_controls_in_rust_baseline_version=1,
            ordinary_clippy_group='rust_baseline',
            ordinary_wasm_group='rust_baseline',
            ordinary_partitions=['runtime', 'component-libs', 'integrations-0', 'integrations-1'],
            groups=['baseline', 'rust_baseline', 'oasis7_required'],
            affected_packages=['oasis7_runtime'],
            oasis7_required_packages=['oasis7_runtime'],
            oasis7_required_wasm_packages=[],
            source_sha=self.sha,
            tested_sha=self.sha,
            policy_sha=self.sha,
            test_policy_changed=False,
            fast_plan_exceptions=[],
            formal_suites=[],
            architecture=dict(
                version=1,
                mode='targeted',
                packages=['oasis7_runtime'],
                base=self.sha,
                source=self.sha,
                tested=self.sha,
            ),
        )
        report = self.inspect(plan)
        by_profile = {row['profile']['id']: row for row in report['results'] if row.get('view') == 'build'}
        self.assertEqual(by_profile['test_tier_required']['status'], 'covered_by_same_run')
        self.assertEqual(by_profile['test_tier_full']['status'], 'pass')
        self.assertEqual(by_profile['lightweight']['status'], 'pass')
        self.assertEqual(by_profile['native']['status'], 'pass')
        self.assertEqual(report['timings']['deduplicated_build_profiles'], 1)
        self.assertEqual(report['timings']['build_profiles'], 3)
        self.assertEqual(self.cli(plan).returncode, 0)

        expanded_plan = dict(plan, test_policy_changed=True)
        expanded_report = self.inspect(expanded_plan)
        expanded_by_profile = {row['profile']['id']: row for row in expanded_report['results'] if row.get('view') == 'build'}
        self.assertEqual(expanded_by_profile['test_tier_full']['status'], 'pass')
        self.assertEqual(expanded_by_profile['test_tier_required']['status'], 'pass')
        self.assertEqual(expanded_by_profile['lightweight']['status'], 'pass')
        self.assertEqual(expanded_by_profile['native']['status'], 'pass')
        self.assertEqual(expanded_report['timings']['deduplicated_build_profiles'], 0)
        self.assertEqual(expanded_report['timings']['build_profiles'], 4)
        self.assertEqual(self.cli(expanded_plan).returncode, 0)

        self.write(
            'middle/src/lib.rs',
            '#[cfg(not(feature = "wasmtime"))]\npub fn non_default_cfg() -> u8 { broken_symbol }\n'
            '#[cfg(feature = "wasmtime")]\npub fn default_cfg() -> u8 { 1 }\n'
            '#[cfg(all(feature = "test_tier_full", not(feature = "test_tier_required")))]\n'
            'pub fn full_only_cfg() -> u8 { broken_full_only_symbol }\n',
        )
        self.commit()
        expanded_plan['source_sha'] = expanded_plan['tested_sha'] = expanded_plan['architecture']['source'] = expanded_plan['architecture']['tested'] = self.sha
        failing = self.inspect(expanded_plan)
        failing_profiles = {row['profile']['id'] for row in failing['results'] if row['status'] == 'inspection_error'}
        self.assertIn('lightweight', failing_profiles)
        self.assertIn('test_tier_full', failing_profiles)

    def test_full_tier_deferral_requires_known_versioned_contract(self):
        self.write(
            'middle/Cargo.toml',
            '[package]\nname="oasis7_runtime"\nversion="0.1.0"\nedition="2024"\n'
            '[features]\ndefault=["wasmtime"]\nwasmtime=[]\ntest_tier_required=[]\ntest_tier_full=[]\n'
            '[dependencies]\n',
        )
        self.write(
            'middle/src/lib.rs',
            '#[cfg(not(feature = "wasmtime"))]\npub fn non_default_cfg() -> u8 { 1 }\n'
            '#[cfg(feature = "wasmtime")]\npub fn default_cfg() -> u8 { 1 }\n'
            '#[cfg(all(feature = "test_tier_full", not(feature = "test_tier_required")))]\n'
            'pub fn full_only_cfg() -> u8 { 1 }\n',
        )
        self.write('scripts/ci-required-scope.json',
                   json.dumps({'oasis7_required_packages': ['oasis7_runtime', 'oasis7_chain_runtime'],
                               'architecture_artifact_build_policy_version': 1,
                               'ordinary_artifact_partition_version': 2,
                               'ordinary_controls_in_rust_baseline_version': 1}))
        self.command('git', 'add', 'scripts/ci-required-scope.json')
        self.rule['roots'] = [dict(name='oasis7_runtime', source=None)]
        self.rule['profiles'] = [
            dict(id='native', target='host', default_features=True, features=[], mode='production'),
            dict(id='lightweight', target='host', default_features=False, features=[], mode='production'),
            dict(id='test_tier_required', target='host', default_features=True, features=['test_tier_required'], mode='test'),
            dict(id='test_tier_full', target='host', default_features=True, features=['test_tier_full'], mode='test'),
        ]
        self.rule['required_profiles'] = ['native', 'lightweight', 'test_tier_required', 'test_tier_full']
        self.commit()
        targeted_plan = dict(
            fast_plan_version=1,
            execution_profile='pr-fast',
            scope='targeted',
            ordinary_artifact_partition_version=2,
            ordinary_artifact_delivery_version=2,
            ordinary_controls_in_rust_baseline_version=1,
            ordinary_clippy_group='rust_baseline',
            ordinary_wasm_group='rust_baseline',
            ordinary_partitions=['native-0', 'native-1', 'native-2', 'native-3'],
            groups=['baseline', 'rust_baseline', 'oasis7_required'],
            affected_packages=['oasis7_runtime'],
            oasis7_required_packages=['oasis7_runtime', 'oasis7_chain_runtime'],
            oasis7_required_wasm_packages=[],
            source_sha=self.sha,
            tested_sha=self.sha,
            policy_sha=self.sha,
            test_policy_changed=False,
            fast_plan_exceptions=[],
            formal_suites=[],
            architecture=dict(
                version=1,
                mode='targeted',
                packages=['oasis7_runtime'],
                base=self.sha,
                source=self.sha,
                tested=self.sha,
                test_profile_tiering_version=1,
                test_profile_tiering='defer-full-tests',
            ),
        )
        report = self.inspect(targeted_plan)
        self.assertEqual(report['evidence']['selection']['build_policy'], 'profile-matrix')
        by_build = {row['profile']['id']: row for row in report['results'] if row.get('view') == 'build'}
        by_graph = {row['profile']['id']: row for row in report['results'] if row.get('view') == 'closure'}
        self.assertEqual(by_graph['test_tier_full']['status'], 'pass')
        self.assertEqual(by_build['test_tier_required']['status'], 'covered_by_same_run')
        self.assertEqual(by_build['test_tier_full']['status'], 'deferred_to_full')
        self.assertEqual(by_build['test_tier_full']['build_policy'], 'defer-full-tests')
        self.assertEqual(by_build['lightweight']['status'], 'pass')
        self.assertEqual(by_build['native']['status'], 'pass')
        self.assertEqual(report['timings']['deduplicated_build_profiles'], 1)
        self.assertEqual(report['timings']['deferred_build_profiles'], 1)
        self.assertEqual(report['timings']['build_profiles'], 2)
        self.assertEqual(self.cli(targeted_plan).returncode, 0)

        for version in (None, 3):
            with self.subTest(version=version):
                fallback = copy.deepcopy(targeted_plan)
                if version is None:
                    fallback['architecture'].pop('test_profile_tiering_version')
                    fallback['architecture'].pop('test_profile_tiering')
                else:
                    fallback['architecture']['test_profile_tiering_version'] = version
                report = self.inspect(fallback)
                builds = {row['profile']['id']: row for row in report['results']
                          if row.get('view') == 'build'}
                self.assertEqual(builds['test_tier_full']['status'], 'pass')
                self.assertEqual(report['timings']['deferred_build_profiles'], 0)
                self.assertEqual(report['evidence']['selection']['test_profile_tiering'], 'complete')

        self.rule['profiles'][-1]['mode'] = 'production'
        production = self.inspect(targeted_plan)
        builds = {row['profile']['id']: row for row in production['results']
                  if row.get('view') == 'build'}
        self.assertEqual(builds['test_tier_full']['status'], 'pass')
        self.assertEqual(production['timings']['deferred_build_profiles'], 0)

    def test_unconditional_rust_diff_and_module_route_reject_adversarial_bypasses(self):
        import sys
        scripts_dir = Path(__file__).resolve().parents[1]
        if str(scripts_dir) not in sys.path:
            sys.path.insert(0, str(scripts_dir))
        from ci_engine.rust_source_graph import (
            is_unconditional_test_only_rust_diff,
            package_rust_path_is_unconditional_or_cfg_test,
        )

        # Positive baseline: unconditional #[derive] + #[test] with fn-body macros (assert_eq!, vec!)
        # while a gated generic/const/impl item elsewhere in the file remains untouched.
        clean_before = (
            '#[cfg(not(feature = "test_tier_full"))]\n'
            'fn gated_generic<A, B>(a: A, _b: B) -> A where A: Clone, B: Copy { a }\n'
            '#[cfg(feature = "test_tier_full")]\n'
            'pub const GATED: Option<Result<u8, u16>> = Some(Ok(1));\n'
            '#[cfg(test)]\nmod tests {\n    #[test]\n    fn old_case() { assert_eq!(vec![1], vec![1]); }\n}\n'
        )
        clean_after = clean_before.replace(
            'fn old_case() { assert_eq!(vec![1], vec![1]); }',
            '#[derive(Debug, PartialEq, Eq)] struct W(u8);\n    #[test]\n    fn new_case() { assert_eq!(vec![W(1)], vec![W(1)]); }',
        )
        self.assertTrue(is_unconditional_test_only_rust_diff(clean_before, clean_after))

        # B1.1: Editing inside a gated generic fn / where-clause item must be rejected.
        self.assertFalse(
            is_unconditional_test_only_rust_diff(
                clean_before,
                clean_before.replace('{ a }', '{ a.clone() }'),
            )
        )
        # B1.2: Editing inside a gated const item with multi-param generics or braced expressions must be rejected.
        self.assertFalse(
            is_unconditional_test_only_rust_diff(
                clean_before,
                clean_before.replace('Some(Ok(1))', 'Some(Ok(2))'),
            )
        )
        const_expr_before = '#[cfg(feature = "test_tier_full")] const X: u8 = { 1 } + { 2 };\n#[test] fn t() {}\n'
        self.assertFalse(
            is_unconditional_test_only_rust_diff(
                const_expr_before,
                const_expr_before.replace('{ 2 }', '{ 9 }'),
            )
        )
        # B1.3: Editing inside a gated impl with const-generic '{ 1 + 1 }' or fn-body gated if-let with '{ Some(1) }'.
        impl_cg_before = (
            'struct Foo<const N: usize>;\n'
            '#[cfg(not(feature = "test_tier_full"))]\n'
            'impl Foo<{ 1 + 1 }> { fn h() -> u8 { 1 } }\n'
        )
        self.assertFalse(
            is_unconditional_test_only_rust_diff(
                impl_cg_before,
                impl_cg_before.replace('{ 1 }', '{ 2 }'),
            )
        )
        fn_stmt_before = (
            'fn run() -> u8 {\n'
            '    #[cfg(not(feature = "test_tier_full"))]\n'
            '    if let Some(v) = { Some(1) } { return v; }\n'
            '    0\n'
            '}\n'
        )
        self.assertFalse(
            is_unconditional_test_only_rust_diff(
                fn_stmt_before,
                fn_stmt_before.replace('return v;', 'return v + 1;'),
            )
        )

        # B2.1: std::cfg_select! / cfg_if! must be rejected.
        self.assertFalse(
            is_unconditional_test_only_rust_diff(
                '#[test] fn base() {}\n',
                '#[test] fn base() {}\ncfg_select! { feature = "test_tier_full" => { #[test] fn f() {} } _ => {} }\n',
            )
        )
        # B2.2: Item-scope macro invocations or macros containing #[test] attributes must be rejected.
        self.assertFalse(
            is_unconditional_test_only_rust_diff(
                '#[test] fn base() {}\n',
                '#[test] fn base() {}\ngated_test!(sneaky_full_case);\n',
            )
        )
        self.assertFalse(
            is_unconditional_test_only_rust_diff(
                'my_suite! { #[test] fn a() {} }\n',
                'my_suite! { #[test] fn a() {} #[test] fn b() {} }\n',
            )
        )
        # B2.3: Mutating arguments inside an existing include*!(...) invocation must be rejected.
        self.assertFalse(
            is_unconditional_test_only_rust_diff(
                'fn load() -> &\'static str { include_str!("a.txt") }\n',
                'fn load() -> &\'static str { include_str!("b.txt") }\n',
            )
        )

        # B3.1: Cargo example/bench targets and test=false / harness=false targets are NOT compiled by --tests.
        manifest_base = {'package': {'name': 'demo', 'version': '0.1.0'}}
        self.assertTrue(
            package_rust_path_is_unconditional_or_cfg_test(
                'crates/demo/tests/it.rs',
                'crates/demo',
                {'crates/demo/src/lib.rs': '', 'crates/demo/tests/it.rs': '#[test] fn ok() {}\n'},
                manifest_base,
            )
        )
        for bad_target in ('crates/demo/examples/ex.rs', 'crates/demo/benches/bm.rs'):
            self.assertFalse(
                package_rust_path_is_unconditional_or_cfg_test(
                    bad_target,
                    'crates/demo',
                    {'crates/demo/src/lib.rs': '', bad_target: '#[test] fn uncompiled() {}\n'},
                    manifest_base,
                )
            )
        self.assertFalse(
            package_rust_path_is_unconditional_or_cfg_test(
                'crates/demo/tests/no_harness.rs',
                'crates/demo',
                {'crates/demo/src/lib.rs': '', 'crates/demo/tests/no_harness.rs': 'fn main() {}\n'},
                {'package': {'name': 'demo'}, 'test': [{'name': 'no_harness', 'harness': False}]},
            )
        )
        self.assertFalse(
            package_rust_path_is_unconditional_or_cfg_test(
                'crates/demo/src/lib.rs',
                'crates/demo',
                {'crates/demo/src/lib.rs': '#[test] fn skipped() {}\n'},
                {'package': {'name': 'demo'}, 'lib': {'test': False}},
            )
        )

        # B3.2 & B3.3: mod inside cfg_if! / const block, #[cfg_attr(..., path = ...)] dual mount,
        # #[path = "..."] inline mod, and non-OUT_DIR include!(concat!(...)) must fail-closed.
        self.assertFalse(
            package_rust_path_is_unconditional_or_cfg_test(
                'crates/demo/src/full_sub.rs',
                'crates/demo',
                {
                    'crates/demo/src/lib.rs': 'cfg_if::cfg_if! { if #[cfg(feature = "test_tier_full")] { mod full_sub; } }\n',
                    'crates/demo/src/full_sub.rs': '#[test] fn t() {}\n',
                },
                manifest_base,
            )
        )
        self.assertFalse(
            package_rust_path_is_unconditional_or_cfg_test(
                'crates/demo/src/full_sub.rs',
                'crates/demo',
                {
                    'crates/demo/src/lib.rs': '#[cfg(feature = "test_tier_full")] const _: () = { mod full_sub; };\n',
                    'crates/demo/src/full_sub.rs': '#[test] fn t() {}\n',
                },
                manifest_base,
            )
        )
        self.assertFalse(
            package_rust_path_is_unconditional_or_cfg_test(
                'crates/demo/src/sub.rs',
                'crates/demo',
                {
                    'crates/demo/src/lib.rs': (
                        '#[cfg(test)] mod sub;\n'
                        '#[cfg(feature = "test_tier_full")] #[cfg_attr(feature = "test_tier_full", path = "sub.rs")] mod alt;\n'
                    ),
                    'crates/demo/src/sub.rs': '#[test] fn t() {}\n',
                },
                manifest_base,
            )
        )
        self.assertFalse(
            package_rust_path_is_unconditional_or_cfg_test(
                'crates/demo/src/sub.rs',
                'crates/demo',
                {
                    'crates/demo/src/lib.rs': (
                        '#[cfg(test)] mod sub;\n'
                        '#[cfg(feature = "test_tier_full")] #[path = "."] mod inline_full { mod sub; }\n'
                    ),
                    'crates/demo/src/sub.rs': '#[test] fn t() {}\n',
                },
                manifest_base,
            )
        )
        self.assertFalse(
            package_rust_path_is_unconditional_or_cfg_test(
                'crates/demo/src/sub.rs',
                'crates/demo',
                {
                    'crates/demo/src/lib.rs': (
                        '#[cfg(test)] mod sub;\n'
                        '#[cfg(feature = "test_tier_full")] fn inc() { include!(concat!("sub", ".rs")); }\n'
                    ),
                    'crates/demo/src/sub.rs': '#[test] fn t() {}\n',
                },
                manifest_base,
            )
        )
        # Generated OUT_DIR include!(concat!(env!("OUT_DIR"), "/gen.rs")) remains permitted on sibling modules.
        self.assertTrue(
            package_rust_path_is_unconditional_or_cfg_test(
                'crates/demo/src/sub.rs',
                'crates/demo',
                {
                    'crates/demo/src/lib.rs': (
                        'include!(concat!(env!("OUT_DIR"), "/generated.rs"));\n'
                        '#[cfg(test)] mod sub;\n'
                    ),
                    'crates/demo/src/sub.rs': '#[test] fn t() {}\n',
                },
                manifest_base,
            )
        )


if __name__ == '__main__':
    unittest.main()
