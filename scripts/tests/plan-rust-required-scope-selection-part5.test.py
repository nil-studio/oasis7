#!/usr/bin/env python3
import contextlib
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('selector', HERE / 'plan-rust-required-scope.py')
selector = importlib.util.module_from_spec(spec)
spec.loader.exec_module(selector)


class SelectionPart5(unittest.TestCase):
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

    def test_additions_only_expand_and_groups_only(self):
        self.write('doc/readme.md', 'changed')
        head = self.commit()
        plan = selector.select(self.config, self.base, head, additions=['other'])
        self.assertEqual(set(plan['groups']), {'baseline', 'other'})
        self.assertNotIn('matrices', plan)
        with self.assertRaises(ValueError):
            selector.select(self.config, self.base, head, additions=['unknown'])

    def test_github_output_contains_plan_and_flags_without_matrix_outputs(self):
        self.write('doc/readme.md', 'changed')
        head = self.commit()
        Path('config.json').write_text(json.dumps(self.config))
        arguments = ['selector', '--base-ref', self.base, '--head-ref', head,
                     '--config', 'config.json', '--github-output', 'outputs.txt']
        with patch.object(sys, 'argv', arguments), contextlib.redirect_stdout(io.StringIO()):
            selector.main()
        outputs = dict(line.split('=', 1) for line in Path('outputs.txt').read_text().splitlines())
        plan = json.loads(outputs['plan'])
        self.assertEqual(set(plan), {'groups', 'resources', 'reasons', 'scope', 'architecture',
                                    'workspace_support_profiles', 'workspace_support_profile_version'})
        self.assertEqual(outputs['run_baseline'], 'true')
        self.assertEqual(outputs['run_other'], 'false')
        self.assertFalse(any(name.startswith('matrix') for name in outputs))

    def test_real_tool_rules_select_only_related_groups(self):
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        cases = {
            'resource-cleanup-executor.py': {'baseline', 'workflow_governance', 'fleet_health'},
            'new-task-worktree.sh': {'baseline', 'cargo_tooling_contracts', 'fleet_health'},
            'worktree-gc-report.sh': {'baseline', 'workflow_governance'},
            'pr-review-thread-closeout.py': {'baseline', 'workflow_governance'},
            'cargo-dev.sh': {'baseline', 'cargo_tooling_contracts'},
        }
        for filename, expected in cases.items():
            with self.subTest(filename=filename):
                self.write('scripts/' + filename, 'fixture')
                head = self.commit()
                plan = selector.select(config, self.base, head)
                self.assertEqual(set(plan['groups']), expected)
                self.assertEqual(plan['scope'], 'targeted')
                self.base = head


    def test_local_signer_precise_consumers(self):
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        common = {'baseline', 'packaging_contracts', 'macos_package_contract', 'fleet_health'}
        cases = {
            'scripts/local-signer/tests/test_future.py': common,
            'doc/p2p/blockchain/local-file-signing-backend.runbook.md': {'baseline', 'packaging_contracts', 'macos_package_contract'},
            **{'scripts/local-signer/' + name: common | {'workspace_support'}
               for name in ['installer.py', 'macos_host.py', 'install-release.py', 'package-release.py']},
        }
        for path, expected in cases.items():
            with self.subTest(path=path):
                self.write(path, 'fixture')
                head = self.commit()
                plan = selector.select(config, self.base, head)
                self.assertEqual(set(plan['groups']), expected)
                self.assertEqual(plan['scope'], 'targeted')
                self.base = head
        self.write('scripts/local-signer/new-production.py', 'fixture')
        with self.assertRaisesRegex(ValueError, 'scripts/local-signer/new-production.py'):
            selector.select(config, self.base, self.commit())

    def test_local_signer_deletion_and_rename(self):
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        self.write('scripts/local-signer/installer.py', 'unique production fixture')
        self.base = self.commit()
        Path('scripts/local-signer/tests').mkdir()
        self.git('mv', 'scripts/local-signer/installer.py', 'scripts/local-signer/tests/test_moved.py')
        head = self.commit()
        self.assertEqual(set(selector.select(config, self.base, head)['groups']),
                         {'baseline', 'packaging_contracts', 'macos_package_contract', 'fleet_health', 'workspace_support'})
        self.base = head
        Path('scripts/local-signer/tests/test_moved.py').unlink()
        self.assertEqual(set(selector.select(config, self.base, self.commit())['groups']),
                         {'baseline', 'packaging_contracts', 'macos_package_contract', 'fleet_health'})

    def test_local_signer_crate_keeps_reverse_consumers(self):
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        self.write('crates/oasis7_local_signer/Cargo.toml', '[package]\nname="oasis7_local_signer"\nversion="0.1.0"\n')
        self.write('crates/oasis7_local_signer/src/lib.rs', '')
        self.write('crates/consumer/Cargo.toml', '[package]\nname="consumer"\nversion="0.1.0"\n[dependencies]\noasis7_local_signer={path="../oasis7_local_signer"}\n')
        config['package_groups']['consumer'] = ['node']
        self.base = self.commit()
        self.write('crates/oasis7_local_signer/src/lib.rs', '// changed')
        plan = selector.select(config, self.base, self.commit())
        self.assertEqual(plan['scope'], 'targeted')
        self.assertTrue({'workspace_support', 'node', 'rust_baseline', 'packaging_contracts',
                         'macos_package_contract', 'fleet_health'}.issubset(plan['groups']))

    def test_local_signer_combination_and_security_overlay(self):
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        for path in ['scripts/local-signer/installer.py', 'scripts/local-signer/tests/test_fixture.py',
                     'doc/p2p/blockchain/local-file-signing-backend.runbook.md', 'scripts/security/fixture.py']:
            self.write(path, 'fixture')
        self.assertEqual(set(selector.select(config, self.base, self.commit())['groups']),
                         {'baseline', 'packaging_contracts', 'macos_package_contract', 'fleet_health',
                          'workspace_support', 'workflow_governance'})

    def test_custody_inputs_select_worker_platform_proof_and_core_consumers(self):
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        core = 'oasis7_custody_core'
        self.write(f'crates/{core}/Cargo.toml', f'[package]\nname="{core}"\nversion="0.1.0"\n')
        base = self.commit()
        graph = ({core: (f'crates/{core}', {})}, {core: set()}, {})
        cases = [(core, 'src/lib.rs'), (core, 'schema/custody.schema.json')]
        with patch.object(selector, 'cargo_graph', return_value=graph):
            for package, path in cases:
                with self.subTest(package=package, path=path):
                    self.write(f'crates/{package}/{path}', '// changed')
                    head = self.commit()
                    plan = selector.select(config, base, head)
                    self.assertEqual(plan['scope'], 'targeted')
                    self.assertEqual(set(plan['groups']),
                                     {'baseline', 'rust_baseline', 'oasis7_required'})
                    self.assertEqual(plan['workspace_support_profiles'], [])
                    self.assertIn(core, plan['architecture']['packages'])
                    base = head

    def test_native_custody_inputs_add_only_actual_worker_platform_profile(self):
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        backend, worker = 'oasis7_launcher_backend', 'oasis7_custody_worker'
        self.assertNotIn(worker, config['workspace_support_profile_paths'])
        for package in (backend, worker):
            self.write(f'crates/{package}/Cargo.toml',
                       f'[package]\nname="{package}"\nversion="0.1.0"\n')
        base = self.commit()
        graph = ({p: (f'crates/{p}', {}) for p in (backend, worker)},
                 {backend: set(), worker: set()}, {})
        paths = [
            'crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher/hosted_identity/service.rs',
            'crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher/hosted_identity/world.rs',
        ]
        with patch.object(selector, 'cargo_graph', return_value=graph):
            for path in paths:
                with self.subTest(path=path):
                    self.write(path, '// authority input only')
                    head = self.commit()
                    plan = selector.select(config, base, head)
                    self.assertEqual(plan['scope'], 'targeted')
                    self.assertNotIn(worker, plan['workspace_support_profiles'])
                    self.assertNotIn('workspace_support', plan['groups'])
                    self.assertIn(backend, plan['architecture']['packages'])
                    base = head

    @staticmethod
    def owner_setup_inputs():
        return [
            'crates/oasis7_agent_api/src/game/goal.rs',
            'crates/oasis7_agent_api/src/game/task.rs',
            'crates/oasis7_agent_api/src/game/goal_prepare.rs',
            'crates/oasis7_agent_api/src/game/goal_publish.rs',
            'crates/oasis7_agent_api/src/game/executor.rs',
            'crates/oasis7_client_api/src/world_service/entry_control.rs',
            'crates/oasis7_client_api/src/world_service/private_goal_read.rs',
            'crates/oasis7_client_api/src/world_service/owner_setup_observation.rs',
            'crates/oasis7_client_api/src/world_service_wire.rs',
            'crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher/hosted_identity/entry_owner_control.rs',
            'crates/oasis7_chain_runtime/src/host/world_service_private_goal.rs',
        ]

    def test_owner_setup_inputs_select_worker_profile_with_real_package_ownership(self):
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        worker = 'oasis7_custody_worker'
        self.assertNotIn(worker, config['workspace_support_profile_paths'])
        paths = self.owner_setup_inputs()
        packages = {path.split('/')[1] for path in paths} | {worker}
        for package in packages:
            self.write(f'crates/{package}/Cargo.toml', f'[package]\nname="{package}"\nversion="0.1.0"\n')
        base = self.commit()
        graph = ({p: (f'crates/{p}', {}) for p in packages}, {p: set() for p in packages}, {})
        with patch.object(selector, 'cargo_graph', return_value=graph):
            for path in paths:
                with self.subTest(path=path):
                    self.write(path, '// fixed owner setup protocol input')
                    head = self.commit()
                    plan = selector.select(config, base, head)
                    self.assertEqual(plan['scope'], 'targeted')
                    self.assertNotIn(worker, plan['workspace_support_profiles'])
                    self.assertIn(path.split('/')[1], plan['architecture']['packages'])
                    base = head
            self.git('mv', paths[0], paths[0] + '.retired')
            head = self.commit()
            self.assertNotIn(worker, selector.select(config, base, head)['workspace_support_profiles'])
            base = head
            Path(paths[1]).unlink()
            self.assertNotIn(worker, selector.select(config, base, self.commit())['workspace_support_profiles'])

    def test_participant_sdk_and_world_inputs_add_actual_worker_platform_profile(self):
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        worker = 'oasis7_custody_worker'
        self.assertNotIn(worker, config['workspace_support_profile_paths'])
        packages = ('oasis7_client_api', 'oasis7_chain_runtime', worker)
        for package in packages:
            self.write(f'crates/{package}/Cargo.toml',
                       f'[package]\nname="{package}"\nversion="0.1.0"\n')
        base = self.commit()
        graph = ({p: (f'crates/{p}', {}) for p in packages},
                 {p: set() for p in packages}, {})
        paths = [
            'crates/oasis7_client_api/src/world_service/participant_entry.rs',
            'crates/oasis7_chain_runtime/src/host/world_service_session.rs',
        ]
        with patch.object(selector, 'cargo_graph', return_value=graph):
            for path in paths:
                with self.subTest(path=path):
                    self.write(path, '// participant canonical protocol input')
                    head = self.commit()
                    plan = selector.select(config, base, head)
                    self.assertEqual(plan['scope'], 'targeted')
                    self.assertNotIn(worker, plan['workspace_support_profiles'])
                    self.assertIn(path.split('/')[1], plan['architecture']['packages'])
                    base = head

    def test_current_policy_rejects_retired_worker_scheduling(self):
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        selector.validate_config(config)
        for key, version in (('custody_execution_version', 1), ('custody_compile_proof_version', 1),
                             ('custody_policy_tests_version', 1), ('custody_node_shards_version', 2)):
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, 'retired custody Worker'):
                selector.validate_config(config | {key: version})

    def test_domain_types_selects_its_own_support_profile(self):
        package = 'oasis7_domain_types'
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        manifest = f'[package]\nname="{package}"\nversion="0.1.0"\n'
        self.write(f'crates/{package}/Cargo.toml', manifest)
        self.write(f'crates/{package}/src/lib.rs', 'pub fn marker() {}\n')
        base = self.commit()
        self.write(f'crates/{package}/src/lib.rs', 'pub fn changed() {}\n')
        head = self.commit()

        plan = selector.select(config, base, head)
        self.assertEqual(plan['workspace_support_profiles'], ['action_seed_codegen', package])
        self.assertEqual(selector.support_partitions(plan['workspace_support_profiles']), ['other'])
        full = selector.full_plan(config, 'candidate-full', head)
        self.assertIn(package, full['workspace_support_profiles'])
        self.write('doc/readme.md', 'unrelated documentation\n')
        docs = selector.select(config, head, self.commit())
        self.assertNotIn(package, docs['workspace_support_profiles'])

    def test_private_fs_selects_targeted_workspace_support_profile(self):
        package = 'oasis7_private_fs'
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        self.assertEqual(config['package_groups'].get(package), ['workspace_support'])
        manifest = f'[package]\nname="{package}"\nversion="0.1.0"\n'
        self.write(f'crates/{package}/Cargo.toml', manifest)
        self.write(f'crates/{package}/src/lib.rs', 'pub fn marker() {}\n')
        base = self.commit()
        self.write(f'crates/{package}/src/lib.rs', 'pub fn changed() {}\n')
        head = self.commit()

        plan = selector.select(config, base, head)
        self.assertEqual(plan['scope'], 'targeted')
        self.assertIn('workspace_support', plan['groups'])
        self.assertEqual(plan['workspace_support_profiles'], [package])
        self.assertEqual(selector.support_partitions(plan['workspace_support_profiles']), ['other'])
        full = selector.full_plan(config, 'candidate-full', head)
        self.assertIn(package, full['workspace_support_profiles'])
        self.write('doc/readme.md', 'unrelated documentation\n')
        docs = selector.select(config, head, self.commit())
        self.assertNotIn(package, docs['workspace_support_profiles'])

    def test_profile_path_mapping_is_additive_and_does_not_bypass_full_or_ownership(self):
        config = json.loads(json.dumps(self.config))
        config['groups'].append('workspace_support')
        config['resources']['workspace_support'] = []
        profile = selector.SUPPORT_PROFILES[0]
        config['workspace_support_profile_paths'] = {profile: ['crates/core/src/lib.rs', 'unknown/input.rs']}
        self.write('crates/core/src/lib.rs', '// consumer input')
        head = self.commit()
        selected = selector.select(config, self.base, head)
        self.assertEqual(selected['workspace_support_profiles'], [profile])
        self.assertEqual(set(selector.select(config, self.base, head, additions=['workspace_support'])['workspace_support_profiles']), set(selector.SUPPORT_PROFILES))
        config['rules'].append({'match': ['crates/core/src/lib.rs'], 'groups': ['workspace_support'], 'reason': 'legacy group'})
        self.assertEqual(set(selector.select(config, self.base, head)['workspace_support_profiles']), set(selector.SUPPORT_PROFILES))
        self.write('Cargo.lock', '# shared control')
        self.assertEqual(set(selector.select(config, self.base, self.commit())['workspace_support_profiles']), set(selector.SUPPORT_PROFILES))
        self.write('unknown/input.rs', '// no owner')
        with self.assertRaises(selector.UnknownInputsError):
            selector.select(config, self.base, self.commit())

    def test_action_oracle_fixture_only_selects_agent_api(self):
        # Load the actual checked-in policy, not a synthesized path mapping.
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        path = 'fixtures/action_serde_v2/world_rule_direct.json'
        base = self.base
        for content in ('{"fixture":1}', '{"fixture":2}', None):
            with self.subTest(content=content):
                if content is None:
                    Path(path).unlink()
                else:
                    self.write(path, content)
                head = self.commit()
                plan = selector.select(config, base, head)
                self.assertEqual(plan['scope'], 'targeted')
                self.assertEqual(plan['workspace_support_profiles'], ['oasis7_agent_api'])
                self.assertEqual(set(plan['groups']), {'baseline', 'workspace_support'})
                base = head
        self.write('fixtures/action_serde_v2_neighbor/unknown.json', '{}')
        with self.assertRaises(selector.UnknownInputsError):
            selector.select(config, base, self.commit())

    def test_profile_path_mapping_rejects_unknown_profiles_and_malformed_paths(self):
        for mapping in [[], {'unknown-profile': ['crates/core/src/lib.rs']},
                        {selector.SUPPORT_PROFILES[0]: []},
                        *[{selector.SUPPORT_PROFILES[0]: [path]} for path in
                          ['', '/tmp/source.rs', '../source.rs', 'crates/../source.rs', 'crates\\source.rs', './source.rs', {}, None]],
                        {selector.SUPPORT_PROFILES[0]: ['source.rs', 'source.rs']}]:
            with self.subTest(mapping=mapping):
                config = json.loads(json.dumps(self.config))
                config['groups'].append('workspace_support')
                config['resources']['workspace_support'] = []
                config['workspace_support_profile_paths'] = mapping
                with self.assertRaises(ValueError):
                    selector.validate_config(config)

    def test_agent_api_and_harness_route_through_support_and_oasis7_consumers(self):
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        packages = ('oasis7_agent_api', 'oasis7_agent_harness', 'oasis7_world_service', 'oasis7_chain_runtime')
        for package in packages:
            self.write(f'crates/{package}/Cargo.toml',
                       f'[package]\nname="{package}"\nversion="0.1.0"\n')
            self.write(f'crates/{package}/src/lib.rs', '')
        base = self.commit()
        manifests = {name: (f'crates/{name}', {}) for name in packages}
        reverse = {
            'oasis7_agent_api': {'oasis7_agent_harness', 'oasis7_world_service'},
            'oasis7_agent_harness': {'oasis7_world_service'},
            'oasis7_world_service': {'oasis7_chain_runtime'}, 'oasis7_chain_runtime': set(),
        }
        graph = (manifests, reverse, {})
        expected = {'baseline', 'rust_baseline', 'workspace_support',
                    'oasis7_required', 'formal_process'}
        with patch.object(selector, 'cargo_graph', return_value=graph):
            for package in ('oasis7_agent_api', 'oasis7_agent_harness'):
                with self.subTest(package=package):
                    self.write(f'crates/{package}/src/lib.rs', '// changed')
                    plan = selector.select(config, base, self.commit())
                    self.assertEqual(plan['scope'], 'targeted')
                    expected_profiles = {'oasis7_agent_harness'}
                    if package == 'oasis7_agent_api':
                        expected_profiles.update(('oasis7_agent_api', 'action_seed_codegen'))
                    self.assertEqual(set(plan['workspace_support_profiles']), expected_profiles)
                    self.assertEqual(set(plan['groups']), expected)
                    base = self.git('rev-parse', 'HEAD')

    def test_bootstrap_codegen_inputs_use_existing_cargo_owner(self):
        # These paths are already owned in the trusted baseline; no candidate
        # path rule or full-scope override is needed for first introduction.
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        self.write('crates/oasis7_agent_api/Cargo.toml',
                   '[package]\nname="oasis7_agent_api"\nversion="0.1.0"\n')
        base = self.commit()
        graph = ({'oasis7_agent_api': ('crates/oasis7_agent_api', {})},
                 {'oasis7_agent_api': set()}, {})
        inputs = (
            'src/game/read_bootstrap.openapi.json',
            'protocol_codegen/generate.py', 'protocol_codegen/profile.json', 'protocol_codegen/toolchain.lock.json',
            'protocol_codegen/test_generate.py',
            'protocol_codegen/generated/types.ts',
            'protocol_codegen/generated/schema.json',
            'protocol_codegen/generated/manifest.json',
            'protocol_conformance/package.json',
            'protocol_conformance/package-lock.json',
            'protocol_conformance/tsconfig.json',
            'protocol_conformance/consumer.ts', 'protocol_conformance/check-generated.mjs',
        )
        with patch.object(selector, 'cargo_graph', return_value=graph):
            for path in inputs:
                with self.subTest(path=path):
                    self.write('crates/oasis7_agent_api/' + path, 'fixture')
                    head = self.commit()
                    plan = selector.select(config, base, head)
                    self.assertEqual(plan['scope'], 'targeted')
                    self.assertIn('workspace_support', plan['groups'])
                    self.assertIn('oasis7_agent_api', plan['workspace_support_profiles'])
                    base = head

    def test_workspace_member_non_cargo_support_paths_avoid_rust_package_fanout(self):
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        for package in ('oasis7_agent_api', 'oasis7_dev_test_worker', 'oasis7_runtime'):
            self.write(f'crates/{package}/Cargo.toml',
                       f'[package]\nname="{package}"\nversion="0.1.0"\n')
        base = self.commit()
        graph = (
            {
                'oasis7_agent_api': ('crates/oasis7_agent_api', {}),
                'oasis7_dev_test_worker': ('crates/oasis7_dev_test_worker', {}),
                'oasis7_runtime': ('crates/oasis7_runtime', {}),
            },
            {
                'oasis7_agent_api': {'oasis7_runtime'},
                'oasis7_dev_test_worker': set(),
                'oasis7_runtime': set(),
            },
            {},
        )
        with patch.object(selector, 'cargo_graph', return_value=graph):
            # Positive: protocol_conformance npm manifests only select baseline + workspace_support(oasis7_agent_api).
            self.write('crates/oasis7_agent_api/protocol_conformance/package.json', '{"name":"conformance"}\n')
            self.write('crates/oasis7_agent_api/protocol_conformance/package-lock.json', '{"lockfileVersion":3}\n')
            head = self.commit()
            plan = selector.select(config, base, head)
            self.assertEqual(plan['scope'], 'targeted')
            self.assertEqual(plan['groups'], ['baseline', 'workspace_support'])
            self.assertEqual(plan['workspace_support_profiles'], ['oasis7_agent_api'])
            self.assertEqual(plan['architecture']['packages'], [])
            base = head

            # Positive: oasis7_dev_test_worker npm manifests only select baseline + workspace_support(oasis7_dev_test_worker).
            self.write('crates/oasis7_dev_test_worker/package.json', '{"name":"worker"}\n')
            self.write('crates/oasis7_dev_test_worker/package-lock.json', '{"lockfileVersion":3}\n')
            head = self.commit()
            plan = selector.select(config, base, head)
            self.assertEqual(plan['scope'], 'targeted')
            self.assertEqual(plan['groups'], ['baseline', 'workspace_support'])
            self.assertEqual(plan['workspace_support_profiles'], ['oasis7_dev_test_worker'])
            self.assertEqual(plan['architecture']['packages'], [])
            base = head

            # Negative: Rust source in oasis7_agent_api keeps full Rust package & reverse-consumer selection.
            self.write('crates/oasis7_agent_api/src/lib.rs', '// changed\n')
            head = self.commit()
            plan = selector.select(config, base, head)
            self.assertEqual(plan['scope'], 'targeted')
            self.assertIn('rust_baseline', plan['groups'])
            self.assertIn('oasis7_required', plan['groups'])
            self.assertIn('oasis7_agent_api', plan['architecture']['packages'])
            self.assertIn('action_seed_codegen', plan['workspace_support_profiles'])
            base = head

            # Negative: Cargo.toml in oasis7_agent_api still triggers Rust package selection.
            self.write('crates/oasis7_agent_api/Cargo.toml',
                       '[package]\nname="oasis7_agent_api"\nversion="0.1.1"\n')
            head = self.commit()
            plan = selector.select(config, base, head)
            self.assertIn('rust_baseline', plan['groups'])
            self.assertIn('oasis7_required', plan['groups'])
            self.assertIn('oasis7_agent_api', plan['architecture']['packages'])
            base = head

            # Negative: Rust source in oasis7_dev_test_worker still triggers rust_baseline + architecture.
            self.write('crates/oasis7_dev_test_worker/src/lib.rs', '// changed\n')
            head = self.commit()
            plan = selector.select(config, base, head)
            self.assertEqual(plan['scope'], 'targeted')
            self.assertIn('rust_baseline', plan['groups'])
            self.assertIn('oasis7_dev_test_worker', plan['architecture']['packages'])
            base = head

            # Unregistered path still raises UnknownInputsError.
            self.write('unregistered/non_cargo.json', '{}\n')
            head = self.commit()
            with self.assertRaises(selector.UnknownInputsError):
                selector.select(config, base, head)
            base = head

        # Fail-closed: if a Rust crate embeds a non-Cargo support file, it still pulls in the Rust reader.
        embedded_graph = (
            graph[0],
            graph[1],
            {'crates/oasis7_agent_api/protocol_conformance/package.json': {'oasis7_agent_api'}},
        )
        with patch.object(selector, 'cargo_graph', return_value=embedded_graph):
            self.write('crates/oasis7_agent_api/protocol_conformance/package.json', '{"name":"embedded"}\n')
            head = self.commit()
            plan = selector.select(config, base, head)
            self.assertIn('rust_baseline', plan['groups'])
            self.assertIn('oasis7_agent_api', plan['architecture']['packages'])
            base = head

        # Config validation rejects Rust/Cargo build patterns in workspace_member_non_cargo_support_paths.
        for bad_pattern in (
            'crates/oasis7_agent_api/Cargo.toml',
            'crates/oasis7_agent_api/src/**',
            'crates/oasis7_agent_api/build.rs',
            'crates/oasis7_agent_api/protocol_conformance/helper.rs',
        ):
            with self.subTest(bad_pattern=bad_pattern):
                bad_cfg = json.loads(json.dumps(config))
                bad_cfg['workspace_member_non_cargo_support_paths'] = {'oasis7_agent_api': [bad_pattern]}
                with self.assertRaises(ValueError):
                    selector.validate_config(bad_cfg)

    def test_bootstrap_handler_and_fixtures_select_ts_conformance(self):
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        packages = ('oasis7_game_client', 'oasis7_agent_api')
        for package in packages:
            self.write(f'crates/{package}/Cargo.toml',
                       f'[package]\nname="{package}"\nversion="0.1.0"\n')
        base = self.commit()
        graph = ({name: (f'crates/{name}', {}) for name in packages},
                 {name: set() for name in packages}, {})
        with patch.object(selector, 'cargo_graph', return_value=graph):
            for path in (
                'crates/oasis7_game_client/src/game_read_api.rs',
                'crates/oasis7_game_client/src/game_read_api_tests.rs',
                'crates/oasis7_game_client/src/game_read_api_protocol_fixtures_tests.rs',
                'crates/oasis7_agent_api/tests/fixtures/signed_read_bootstrap.json',
            ):
                self.write(path, 'fixture')
                head = self.commit()
                plan = selector.select(config, base, head)
                self.assertIn('workspace_support', plan['groups'])
                self.assertIn('oasis7_agent_api', plan['workspace_support_profiles'])
                self.assertIn('oasis7_game_client', plan['workspace_support_profiles'])
                base = head

    def test_game_client_routes_through_support_and_server_consumer(self):
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        packages = ('oasis7_client_api', 'oasis7_game_client', 'oasis7_world_service', 'oasis7_chain_runtime')
        for package in packages:
            self.write(f'crates/{package}/Cargo.toml',
                       f'[package]\nname="{package}"\nversion="0.1.0"\n')
            self.write(f'crates/{package}/src/lib.rs', '')
        base = self.commit()
        manifests = {name: (f'crates/{name}', {}) for name in packages}
        graph = (manifests, {
            'oasis7_client_api': {'oasis7_game_client', 'oasis7_world_service'},
            'oasis7_game_client': {'oasis7_world_service'}, 'oasis7_world_service': {'oasis7_chain_runtime'}, 'oasis7_chain_runtime': set(),
        }, {})
        with patch.object(selector, 'cargo_graph', return_value=graph):
            for package in ('oasis7_client_api', 'oasis7_game_client'):
                with self.subTest(package=package):
                    self.write(f'crates/{package}/src/lib.rs', '// changed')
                    plan = selector.select(config, base, self.commit())
                    self.assertEqual(plan['scope'], 'targeted')
                    # Client API is a direct generator input; Game Client
                    # changes alone must not select the upstream seed profile.
                    expected_profiles = {'oasis7_game_client'}
                    if package == 'oasis7_client_api':
                        expected_profiles.update({'oasis7_client_api', 'action_seed_codegen'})
                    self.assertEqual(set(plan['workspace_support_profiles']), expected_profiles)
                    self.assertEqual(set(plan['groups']), {'baseline', 'rust_baseline',
                                     'workspace_support', 'oasis7_required', 'formal_process'})
                    base = self.git('rev-parse', 'HEAD')

    def test_provider_tests_are_local_and_library_changes_reach_server_consumers(self):
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        packages = ('oasis7_agent_harness', 'oasis7_model_provider', 'oasis7_world_service', 'oasis7_chain_runtime')
        for package in packages:
            self.write(f'crates/{package}/Cargo.toml',
                       f'[package]\nname="{package}"\nversion="0.1.0"\n')
            self.write(f'crates/{package}/src/lib.rs', '')
            self.write(f'crates/{package}/tests/transport.rs', '')
        base = self.commit()
        manifests = {name: (f'crates/{name}', {}) for name in packages}
        graph = (manifests, {
            'oasis7_agent_harness': {'oasis7_model_provider', 'oasis7_world_service'},
            'oasis7_model_provider': {'oasis7_world_service'}, 'oasis7_world_service': {'oasis7_chain_runtime'}, 'oasis7_chain_runtime': set(),
        }, {})
        with patch.object(selector, 'cargo_graph', return_value=graph):
            for package, path in [('oasis7_model_provider', 'tests/transport.rs'),
                                  ('oasis7_agent_harness', 'src/lib.rs')]:
                with self.subTest(package=package):
                    self.write(f'crates/{package}/{path}', '// changed')
                    plan = selector.select(config, base, self.commit())
                    self.assertEqual(plan['scope'], 'targeted')
                    expected_profiles = {'oasis7_model_provider'}
                    if package == 'oasis7_agent_harness':
                        expected_profiles.add('oasis7_agent_harness')
                    self.assertEqual(set(plan['workspace_support_profiles']), expected_profiles)
                    expected = {'baseline', 'rust_baseline', 'workspace_support'}
                    if package == 'oasis7_agent_harness':
                        expected.update({'oasis7_required', 'formal_process'})
                    self.assertEqual(set(plan['groups']), expected)
                    base = self.git('rev-parse', 'HEAD')

    def test_deleted_agent_harness_source_uses_base_consumer_graph(self):
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        packages = ('oasis7_agent_api', 'oasis7_agent_harness', 'oasis7_world_service', 'oasis7_chain_runtime')
        for package in packages:
            self.write(f'crates/{package}/Cargo.toml',
                       f'[package]\nname="{package}"\nversion="0.1.0"\n')
            self.write(f'crates/{package}/src/lib.rs', '')
        base = self.commit()
        old_manifests = {name: (f'crates/{name}', {}) for name in packages}
        old_reverse = {
            'oasis7_agent_api': {'oasis7_agent_harness', 'oasis7_world_service'},
            'oasis7_agent_harness': {'oasis7_world_service'},
            'oasis7_world_service': {'oasis7_chain_runtime'}, 'oasis7_chain_runtime': set(),
        }
        new_manifests = {'oasis7_world_service': ('crates/oasis7_world_service', {}), 'oasis7_chain_runtime': ('crates/oasis7_chain_runtime', {})}
        new_reverse = {'oasis7_world_service': {'oasis7_chain_runtime'}, 'oasis7_chain_runtime': set()}
        Path('crates/oasis7_agent_harness/src/lib.rs').unlink()
        head = self.commit()

        def graph_for(ref, generated_inputs=(), *, source_cache=None, policy_ref=None):
            return ((old_manifests, old_reverse, {}) if ref == base
                    else (new_manifests, new_reverse, {}))

        with patch.object(selector, 'cargo_graph', side_effect=graph_for):
            plan = selector.select(config, base, head)
        self.assertEqual(plan['scope'], 'targeted')
        self.assertEqual(set(plan['groups']), {'baseline', 'rust_baseline', 'workspace_support',
                                               'oasis7_required', 'formal_process'})

    def test_patched_vendor_bootstrap_requires_manifest_provenance_and_executable_driver(self):
        v_dir = 'vendor/demo-crypto-0.2.0'
        upstream_rs = '#![cfg(feature = "vector-tests")]\n#[test]\nfn upstream_vec() {}\n'
        patched_rs = 'pub fn adapter() -> u8 { 1 }\n'
        root_cargo = (
            '[workspace]\nmembers=["crates/*"]\nexclude=["vendor/demo-crypto-0.2.0"]\n'
            '[workspace.dependencies]\ncore={path="crates/core"}\n'
            '[patch.crates-io]\ndemo-crypto={path="vendor/demo-crypto-0.2.0"}\n'
        )
        vendor_cargo = '[package]\nname="demo-crypto"\nversion="0.2.0"\n[features]\nvector-tests=[]\n'
        driver_sh = (
            '#!/usr/bin/env bash\n'
            'run_cargo test --locked --manifest-path ./vendor/demo-crypto-0.2.0/Cargo.toml \\\n'
            '  --features vector-tests --lib --tests\n'
        )

        def write_valid_bootstrap():
            self.write('Cargo.toml', root_cargo)
            self.write(f'{v_dir}/Cargo.toml', vendor_cargo)
            self.write(f'{v_dir}/src/lib.rs', patched_rs)
            self.write(f'{v_dir}/tests/vectors.rs', upstream_rs)
            self.write(
                f'{v_dir}/upstream-source-sha256.json',
                json.dumps({
                    'crate': 'demo-crypto',
                    'version': '0.2.0',
                    'crate_archive_sha256': '5' * 64,
                    'unchanged_files_sha256': {
                        'tests/vectors.rs': hashlib.sha256(upstream_rs.encode()).hexdigest(),
                    },
                }),
            )
            self.write(
                f'{v_dir}/local-patch-sha256.json',
                json.dumps({
                    'src/lib.rs': hashlib.sha256(patched_rs.encode()).hexdigest(),
                }),
            )
            self.write('scripts/ci-tests.sh', driver_sh)
            Path('scripts/ci-tests.sh').chmod(0o755)
            scope_cfg = json.loads((HERE / 'ci-required-scope.json').read_text())
            scope_cfg['rules'].insert(
                0,
                {'match': [f'{v_dir}/**'], 'groups': ['rust_baseline', 'oasis7_required'], 'reason': 'demo_crypto_patch'},
            )
            self.write('scripts/ci-required-scope.json', json.dumps(scope_cfg))
            return scope_cfg

        # 1. Valid same-PR [patch] vendor bootstrap passes pr-fast without a prerequisite PR.
        base = self.base
        base_cfg = json.loads((HERE / 'ci-required-scope.json').read_text())
        for pkg in ('core', 'consumer', 'other'):
            base_cfg['package_groups'][pkg] = ['oasis7_required']
        merged_cfg = write_valid_bootstrap()
        for pkg in ('core', 'consumer', 'other'):
            merged_cfg['package_groups'][pkg] = ['oasis7_required']
        good_head = self.commit()
        self.assertEqual(
            selector.patched_vendor_bootstrap_sources(base, good_head, [f'{v_dir}/src/lib.rs', f'{v_dir}/tests/vectors.rs']),
            {f'{v_dir}/tests/vectors.rs'},
        )
        plan = selector.select(base_cfg, base, good_head, profile='pr-fast')
        self.assertEqual(plan['scope'], 'full')

        # 2. Subsequent edits once vendor_dir exists in base use ordinary test-policy analysis.
        self.write(f'{v_dir}/tests/vectors.rs', upstream_rs + '#[cfg(feature = "vector-tests")]\n#[test]\nfn extra() {}\n')
        followup_head = self.commit()
        self.assertEqual(
            selector.patched_vendor_bootstrap_sources(good_head, followup_head, [f'{v_dir}/tests/vectors.rs']),
            set(),
        )
        with self.assertRaisesRegex(selector.TestPolicyError, 'no expanded-feature driver'):
            selector.select(merged_cfg, good_head, followup_head, profile='pr-fast')

        # 3. Candidate local-patch files are never exempted from test-policy checks.
        self.git('reset', '--hard', base)
        write_valid_bootstrap()
        bad_patch = '#[cfg(feature = "vector-tests")]\n#[test]\nfn unmapped_local_patch_test() {}\n'
        self.write(f'{v_dir}/src/lib.rs', bad_patch)
        self.write(
            f'{v_dir}/local-patch-sha256.json',
            json.dumps({'src/lib.rs': hashlib.sha256(bad_patch.encode()).hexdigest()}),
        )
        bad_patch_head = self.commit()
        with self.assertRaisesRegex(selector.TestPolicyError, 'no expanded-feature driver'):
            selector.select(base_cfg, base, bad_patch_head, profile='pr-fast')

        # 4. Tampered digest, non-executable driver, missing workspace.exclude, or symlink fail closed.
        for label, mutate in (
            ('digest_mismatch', lambda: self.write(f'{v_dir}/tests/vectors.rs', upstream_rs + '// drift\n')),
            ('non_exec_driver', lambda: Path('scripts/ci-tests.sh').chmod(0o644)),
            ('missing_ws_exclude', lambda: self.write('Cargo.toml', root_cargo.replace('exclude=["vendor/demo-crypto-0.2.0"]\n', ''))),
            ('symlink_in_vendor', lambda: Path(f'{v_dir}/link.rs').symlink_to('src/lib.rs')),
        ):
            with self.subTest(case=label):
                self.git('reset', '--hard', base)
                write_valid_bootstrap()
                mutate()
                bad_head = self.commit()
                with self.assertRaises(selector.TestPolicyError):
                    selector.patched_vendor_bootstrap_sources(base, bad_head, [f'{v_dir}/tests/vectors.rs'])

        # 5. Compile-only (--no-run / --list / dynamic "${avx_run[@]}"), echoed, heredoc, chained, or overridden --manifest-path drivers withhold bootstrap exemption.
        for label, bad_driver in (
            ('compile_only_no_run', '#!/usr/bin/env bash\nrun_cargo test --manifest-path ./vendor/demo-crypto-0.2.0/Cargo.toml --no-run\n'),
            ('dynamic_flag_array', '#!/usr/bin/env bash\nrun env -u RUSTC_WRAPPER RUSTFLAGS="$avx_flags" cargo test --manifest-path ./vendor/demo-crypto-0.2.0/Cargo.toml "${avx_run[@]}"\n'),
            ('list_only_harness', '#!/usr/bin/env bash\nrun_cargo test --manifest-path ./vendor/demo-crypto-0.2.0/Cargo.toml -- --list\n'),
            ('manifest_after_double_dash', '#!/usr/bin/env bash\nrun_cargo test -p core -- --manifest-path ./vendor/demo-crypto-0.2.0/Cargo.toml\n'),
            ('overridden_manifest_path', '#!/usr/bin/env bash\nrun_cargo test --manifest-path ./vendor/demo-crypto-0.2.0/Cargo.toml --manifest-path ./crates/core/Cargo.toml\n'),
            ('echoed_not_executed', '#!/usr/bin/env bash\necho "cargo test --manifest-path ./vendor/demo-crypto-0.2.0/Cargo.toml"\n'),
            ('quoted_semicolon_arg', '#!/usr/bin/env bash\necho ";" cargo test --manifest-path ./vendor/demo-crypto-0.2.0/Cargo.toml\n'),
            ('conditional_short_circuit', '#!/usr/bin/env bash\nfalse && run_cargo test --manifest-path ./vendor/demo-crypto-0.2.0/Cargo.toml\n'),
            ('heredoc_not_executed', "#!/usr/bin/env bash\ncat <<'EOF'\nrun_cargo test --manifest-path ./vendor/demo-crypto-0.2.0/Cargo.toml\nEOF\n"),
            ('omitted_manifest_driver', '#!/usr/bin/env bash\nrun_cargo test -p core --lib\n'),
        ):
            with self.subTest(case=label):
                self.git('reset', '--hard', base)
                write_valid_bootstrap()
                self.write('scripts/ci-tests.sh', bad_driver)
                Path('scripts/ci-tests.sh').chmod(0o755)
                no_driver_head = self.commit()
                self.assertEqual(
                    selector.patched_vendor_bootstrap_sources(base, no_driver_head, [f'{v_dir}/tests/vectors.rs']),
                    set(),
                )
                with self.assertRaisesRegex(selector.TestPolicyError, 'no expanded-feature driver'):
                    selector.select(base_cfg, base, no_driver_head, profile='pr-fast')

        # 6. Linear-time parser handles pathological repeated env assignments (ReDoS guard) and real env wrappers.
        long_env = 'run env -u RUSTC_WRAPPER ' + ('A="" ' * 1000)
        self.assertFalse(
            selector._driver_executes_vendor_manifest_tests(
                f'{long_env}echo ./vendor/demo-crypto-0.2.0/Cargo.toml\n',
                v_dir,
            )
        )
        self.assertTrue(
            selector._driver_executes_vendor_manifest_tests(
                f'{long_env}cargo test --locked --manifest-path ./vendor/demo-crypto-0.2.0/Cargo.toml --lib\n',
                v_dir,
            )
        )

        # 7. Normalized `./vendor/.../` in [workspace].exclude is accepted; unbound vendor returns empty set.
        self.git('reset', '--hard', base)
        write_valid_bootstrap()
        self.write(
            'Cargo.toml',
            root_cargo.replace('exclude=["vendor/demo-crypto-0.2.0"]', 'exclude=["./vendor/demo-crypto-0.2.0/"]'),
        )
        norm_head = self.commit()
        self.assertEqual(
            selector.patched_vendor_bootstrap_sources(base, norm_head, [f'{v_dir}/tests/vectors.rs']),
            {f'{v_dir}/tests/vectors.rs'},
        )
        self.assertEqual(
            selector.patched_vendor_bootstrap_sources(base, good_head, ['vendor/demo-crypto-0.3.0/tests/vectors.rs']),
            set(),
        )

        # 8. Widened main-fast: (a) existing [patch] vendor crate without a ci-tests.sh --manifest-path entry
        #    making a production #[cfg] edit does not false-positive as a newly bootstrapped crate;
        #    (b) a newly bootstrapped [patch] crate with 100% locally patched .rs files still fails closed
        #    if a later commit removes its cargo test --manifest-path from scripts/ci-tests.sh.
        self.git('reset', '--hard', good_head)
        self.write('scripts/ci-tests.sh', '#!/usr/bin/env bash\nexit 0\n')
        Path('scripts/ci-tests.sh').chmod(0o755)
        preexisting_base = self.commit()
        cfg_edit_rs = '#[cfg(target_os = "linux")]\npub fn linux_fast() -> u8 { 1 }\n' + patched_rs
        self.write(f'{v_dir}/src/lib.rs', cfg_edit_rs)
        self.write(
            f'{v_dir}/local-patch-sha256.json',
            json.dumps({'src/lib.rs': hashlib.sha256(cfg_edit_rs.encode()).hexdigest()}),
        )
        cfg_step = self.commit()
        self.write('crates/core/src/lib.rs', 'pub fn core_touch() {}\n')
        after_cfg_step = self.commit()
        preexisting_plan = selector.select(
            merged_cfg, preexisting_base, after_cfg_step, profile='main-fast', policy_ref=cfg_step)
        self.assertEqual(preexisting_plan['scope'], 'full')

        self.git('reset', '--hard', base)
        write_valid_bootstrap()
        Path(f'{v_dir}/tests/vectors.rs').unlink()
        self.write(
            f'{v_dir}/upstream-source-sha256.json',
            json.dumps({
                'crate': 'demo-crypto',
                'version': '0.2.0',
                'crate_archive_sha256': '5' * 64,
                'unchanged_files_sha256': {
                    'Cargo.toml': hashlib.sha256(vendor_cargo.encode()).hexdigest(),
                },
            }),
        )
        all_patched_bootstrap = self.commit()
        self.write('scripts/ci-tests.sh', '#!/usr/bin/env bash\nexit 0\n')
        Path('scripts/ci-tests.sh').chmod(0o755)
        stripped_patch_driver = self.commit()
        self.write('crates/core/src/lib.rs', 'pub fn after_strip() {}\n')
        after_stripped_patch = self.commit()
        with self.assertRaisesRegex(selector.TestPolicyError, 'patched vendor tests absent from scripts/ci-tests.sh'):
            selector.select(
                merged_cfg, base, after_stripped_patch, profile='main-fast', policy_ref=stripped_patch_driver)


    def test_scoped_h2_bootstrap_requires_pristine_bytes_and_trusted_execution(self):
        directory = 'vendor/h2-0.4.15'
        vendor_source = f'{directory}/src/lib.rs'
        consumer = 'crates/oasis7_world_service/Cargo.toml'
        preparer_path = 'scripts/ci-prepare-linux-gateway-h2-fixtures.py'
        preparer = '# trusted stage helper\n'
        registry = 'registry+https://github.com/rust-lang/crates.io-index'
        archive = 'a' * 64
        archived = {
            'Cargo.toml': ('[package]\nname="h2"\nversion="0.4.15"\nedition="2021"\n'
                           '[features]\nunstable=[]\n'),
            'Cargo.lock': 'version = 4\n',
            '.gitignore': 'target\nCargo.lock\nh2spec\n',
            'src/lib.rs': (
                'macro_rules! dormant { ($($arg:tt)*) => {} }\n'
                'pub fn always_compiled() { dormant!("old"); }\n'
                '#[cfg(feature = "unstable")]\npub fn hidden() -> u8 { 1 }\n'
                'macro_rules! joint { ($left:tt >> $right:tt) => {} }\n'
                '#[cfg(feature = "unstable")]\npub fn hidden_logic(a: bool, b: bool) -> bool { a && b }\n'
                '#[cfg(test)]\nmod tests { #[test] fn original() {} }\n'
            ),
            'LICENSE': 'original license\n',
        }
        pin = {
            'crate': 'h2', 'version': '0.4.15', 'crate_archive_sha256': archive,
            'upstream_git_revision': 'e' * 40, 'fixture_archive_sha256': 'f' * 64,
            'files_sha256': {name: hashlib.sha256(contents.encode()).hexdigest()
                             for name, contents in archived.items()},
        }
        raw_pin = json.dumps(pin)
        for name, raw in {
            '_SCOPED_H2_FIXTURES_SHA256': preparer,
            '_SCOPED_H2_PIN_SHA256': raw_pin,
            '_SCOPED_RUSTLS_WORKSPACE_PROFILES_SHA256': '{}',
        }.items():
            pinned = patch.object(selector, name, hashlib.sha256(raw.encode()).hexdigest())
            pinned.start()
            self.addCleanup(pinned.stop)
        self.write('scripts/ci-h2-0.4.15-originals.json', raw_pin)
        self.write(preparer_path, preparer)
        driver = (HERE / 'ci-tests.sh').read_text()
        self.write('scripts/ci-tests.sh', driver)
        Path('scripts/ci-tests.sh').chmod(0o755)
        policy = self.commit()

        root_manifest = (
            '[workspace]\nmembers=["crates/*"]\nexclude=["vendor/h2-0.4.15"]\n'
            '[workspace.dependencies]\ncore={path="crates/core"}\n'
        )
        self.write('Cargo.toml', root_manifest)
        consumer_manifest = (
            '[package]\nname="oasis7_world_service"\nversion="0.1.0"\n'
            '[target.\'cfg(target_os = "linux")\'.dependencies]\n'
            'bounded_h2 = { package="h2", path="../../vendor/h2-0.4.15", default-features=false }\n'
        )
        self.write(consumer, consumer_manifest)
        self.write('crates/oasis7_world_service/src/lib.rs', '')
        lock = (
            'version = 4\n\n[[package]]\nname="h2"\nversion="0.4.15"\n'
            f'\n[[package]]\nname="h2"\nversion="0.4.15"\nsource="{registry}"\nchecksum="{archive}"\n'
        )
        self.write('Cargo.lock', lock)
        for name, contents in archived.items():
            self.write(f'{directory}/{name}', contents)
        self.git('add', '-f', f'{directory}/Cargo.lock')
        provenance = {
            'crate': 'h2', 'version': '0.4.15', 'crate_archive_sha256': archive,
            'source': registry, 'upstream_git_revision': pin['upstream_git_revision'],
            'unchanged_files_sha256': pin['files_sha256'],
        }
        self.write(f'{directory}/upstream-source-sha256.json', json.dumps(provenance))
        good = self.commit()

        def bootstrap(head):
            return selector.patched_vendor_bootstrap_sources(
                policy, head, [vendor_source], policy_ref=policy)

        self.assertEqual(bootstrap(good), {vendor_source})
        self.assertEqual(selector.cargo_graph(good, policy_ref=policy)[1]['h2'], {'oasis7_world_service'})
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        plan = selector.select(config, policy, good, profile='pr-fast')
        self.assertTrue({'rust_baseline', 'oasis7_required'}.issubset(plan['groups']))

        for target, replacement, expected in (
            (vendor_source, 'pub fn changed() {}', 'differs from the trusted pin'),
            (f'{directory}/.gitignore', 'target\n/Cargo.lock\nh2spec\n', 'differs from the trusted pin'),
            (f'{directory}/Cargo.lock', 'version = 3\n', 'differs from the trusted pin'),
            (f'{directory}/.cargo/config.toml', '[build]\nrustflags=["--cfg", "private"]', 'exact pristine archive'),
            (preparer_path, '# changed fixture helper\n', 'trusted baseline driver'),
            ('scripts/ci-tests.sh', driver.replace('cargo build --locked --release --manifest-path ./vendor/h2',
                                                    'echo ignored --manifest-path ./vendor/h2'),
             'trusted baseline driver'),
            ('Cargo.toml', root_manifest + '[patch.crates-io]\nh2={path="vendor/h2-0.4.15"}\n',
             'cannot be a root Cargo patch'),
            (consumer, consumer_manifest.replace('target_os = "linux"', 'target_os = "windows"'),
             'sole Linux WorldService'),
            ('crates/other/Cargo.toml', '[package]\nname="other"\nversion="0.1.0"\n'
                                       '[dependencies]\ncopy={package="h2",path="../../vendor/h2-0.4.15"}\n',
             'sole Linux WorldService'),
            ('Cargo.lock', lock[:lock.rindex('[[package]]')], 'preserve the exact registry source'),
        ):
            with self.subTest(path=target):
                self.git('reset', '--hard', good)
                self.write(target, replacement)
                with self.assertRaisesRegex(selector.ScopedVendorTopologyError, expected):
                    bootstrap(self.commit())

        self.git('reset', '--hard', good)
        self.write(vendor_source, 'pub fn later_patch() {}')
        with self.assertRaisesRegex(selector.ScopedVendorTopologyError, 'differs from the trusted pin'):
            selector.cargo_graph(self.commit(), policy_ref=policy)

        def patch_sources(patches):
            self.git('reset', '--hard', good)
            digests = {}
            unchanged = dict(pin['files_sha256'])
            for path, contents in patches.items():
                unchanged.pop(path, None)
                self.write(f'{directory}/{path}', contents)
                digests[path] = hashlib.sha256(contents.encode()).hexdigest()
            self.write(f'{directory}/upstream-source-sha256.json', json.dumps({
                **provenance, 'unchanged_files_sha256': unchanged,
            }))
            self.write(f'{directory}/local-patch-sha256.json', json.dumps(digests))
            return self.commit()

        ordinary = patch_sources({
            'src/lib.rs': archived['src/lib.rs'] + 'mod paid;\n',
            'src/paid.rs': (
                'pub fn bounded() -> usize { 42 }\n'
                '#[cfg(test)] mod tests {\n'
                '    #[test] fn reachable() { ::core::assert_eq!(super::bounded(), 42); }\n}\n'
            ),
        })
        with self.assertRaisesRegex(selector.ScopedVendorTopologyError, 'pristine import before source edits'):
            bootstrap(ordinary)
        followup = selector.select(config, good, ordinary, profile='pr-fast', policy_ref=policy)
        self.assertTrue({'rust_baseline', 'oasis7_required'}.issubset(followup['groups']))

        for edited, expected in (
            (archived['src/lib.rs'].replace('hidden() -> u8 { 1 }', 'hidden() -> u8 { 2 }'),
             'proven (original )?execution tuple'),
            (archived['src/lib.rs'].replace('dormant!("old")', 'dormant!("new")'),
             'macro invocation lacks a proven expansion'),
            (archived['src/lib.rs'].replace('=> {}', '=> { () }', 1),
             'macro definition lacks a proven expansion'),
            (archived['src/lib.rs'].replace('a && b', 'a & &b'),
             'proven original execution tuple'),
            (archived['src/lib.rs'].replace(' >> ', ' > > '),
             'macro definition lacks a proven expansion'),
            (archived['src/lib.rs'] + '#[cfg(feature = "unstable")] pub fn dead() {}\n',
             'proven (original )?execution tuple'),
        ):
            with self.subTest(source=edited):
                changed = patch_sources({'src/lib.rs': edited})
                with self.assertRaisesRegex(selector.TestPolicyError, expected):
                    selector.select(config, good, changed, profile='pr-fast', policy_ref=policy)

        self.git('reset', '--hard', ordinary)
        self.write(preparer_path, '# different candidate h2 fixture helper\n')
        with self.assertRaisesRegex(selector.ScopedVendorTopologyError, 'trusted baseline driver'):
            selector.select(config, good, self.commit(), profile='pr-fast', policy_ref=policy)

        # Widened main-fast range spanning pristine import -> source patch -> outer ci-tests.sh evolution -> ordinary commit.
        with self.assertRaisesRegex(selector.ScopedVendorTopologyError, 'pristine import before source edits'):
            selector.select(config, policy, ordinary, profile='pr-fast', policy_ref=good)
        widened_patch = selector.select(config, policy, ordinary, profile='main-fast', policy_ref=good)
        self.assertEqual(widened_patch['scope'], 'full')
        self.assertTrue({'rust_baseline', 'oasis7_required'}.issubset(widened_patch['groups']))

        self.git('reset', '--hard', ordinary)
        self.write('scripts/ci-tests.sh', driver + '\nextra_ci_helper() {\n  :\n}\n')
        Path('scripts/ci-tests.sh').chmod(0o755)
        driver_chore = self.commit()
        widened_chore = selector.select(config, policy, driver_chore, profile='main-fast', policy_ref=ordinary)
        self.assertEqual(widened_chore['scope'], 'full')
        self.assertTrue({'rust_baseline', 'oasis7_required'}.issubset(widened_chore['groups']))

        self.write('crates/oasis7_world_service/src/lib.rs', 'pub fn service_ready() -> bool { true }\n')
        ordinary_followup = self.commit()
        widened_followup = selector.select(
            config, policy, ordinary_followup, profile='main-fast', policy_ref=driver_chore)
        self.assertEqual(widened_followup['scope'], 'full')
        self.assertTrue({'rust_baseline', 'oasis7_required'}.issubset(widened_followup['groups']))

        # Intermediate Chore commit upgrading the pinned fixture preparer after pristine import (#8780 -> #8782 -> #8852).
        upgraded_preparer = '# upgraded trusted stage helper\n'
        self.write(preparer_path, upgraded_preparer)
        preparer_upgrade = self.commit()
        self.write('crates/oasis7_world_service/src/lib.rs', 'pub fn after_preparer_upgrade() -> bool { true }\n')
        after_preparer_upgrade = self.commit()
        with patch.object(selector, '_SCOPED_H2_FIXTURES_SHA256',
                          hashlib.sha256(upgraded_preparer.encode()).hexdigest()):
            upgraded_plan = selector.select(
                config, policy, after_preparer_upgrade, profile='main-fast', policy_ref=preparer_upgrade)
            self.assertEqual(upgraded_plan['scope'], 'full')
            self.assertTrue({'rust_baseline', 'oasis7_required'}.issubset(upgraded_plan['groups']))

        # Fail-closed: removing the h2 driver block in a later commit before main-fast runs must still be rejected.
        self.git('reset', '--hard', ordinary)
        self.write('scripts/ci-tests.sh', driver.replace(selector._SCOPED_H2_DRIVER, ''))
        Path('scripts/ci-tests.sh').chmod(0o755)
        dropped_driver = self.commit()
        self.write('crates/oasis7_world_service/src/lib.rs', 'pub fn after_drop() {}\n')
        after_dropped_driver = self.commit()
        with self.assertRaisesRegex(selector.ScopedVendorTopologyError, 'trusted baseline driver'):
            selector.select(config, policy, after_dropped_driver, profile='main-fast', policy_ref=dropped_driver)

        # Fail-closed: multi-commit push past policy_ref (base < policy_ref < C1 < C2) cannot split policy_ref..source
        # to combine pristine import + source edits or vendor patch + CI input tampering in one push.
        with self.assertRaisesRegex(selector.ScopedVendorTopologyError, 'pristine import before source edits'):
            selector.select(config, self.base, ordinary, profile='main-fast', policy_ref=policy)
        self.git('reset', '--hard', ordinary)
        self.write('scripts/ci-tests.sh', driver + '\nuntrusted_same_push_edit() {\n  :\n}\n')
        Path('scripts/ci-tests.sh').chmod(0o755)
        same_push_driver_edit = self.commit()
        with self.assertRaisesRegex(selector.ScopedVendorTopologyError, 'trusted baseline driver'):
            selector.select(config, policy, same_push_driver_edit, profile='main-fast', policy_ref=good)

        # Fail-closed: later commits adding .cargo source overrides or chmod 0644 on ci-tests.sh are rejected at source.
        self.git('reset', '--hard', ordinary)
        self.write('.cargo/config.toml', '[source.crates-io]\nreplace-with = "vendored"\n')
        cargo_source_override = self.commit()
        self.write('crates/oasis7_world_service/src/lib.rs', 'pub fn after_cargo_override() {}\n')
        after_cargo_override = self.commit()
        with self.assertRaisesRegex(selector.ScopedVendorTopologyError, 'Cargo source override'):
            selector.select(config, policy, after_cargo_override, profile='main-fast', policy_ref=cargo_source_override)

        self.git('reset', '--hard', ordinary)
        Path('scripts/ci-tests.sh').chmod(0o644)
        self.git('add', 'scripts/ci-tests.sh')
        non_exec_h2 = self.commit()
        self.write('crates/oasis7_world_service/src/lib.rs', 'pub fn after_chmod() {}\n')
        after_non_exec_h2 = self.commit()
        with self.assertRaisesRegex(selector.ScopedVendorTopologyError, 'trusted baseline driver'):
            selector.select(config, policy, after_non_exec_h2, profile='main-fast', policy_ref=non_exec_h2)

        # Fail-closed: foreign workspace crate mounting a vendor/*.rs file via #[path] forces full graph & rejects
        # a subsequent vendor patch under dual crate ownership.
        self.git('reset', '--hard', ordinary)
        self.write(
            'crates/oasis7_world_service/src/lib.rs',
            '#[cfg(feature = "never_enabled")]\n#[path = "../../../vendor/h2-0.4.15/src/paid.rs"]\nmod hijacked;\n',
        )
        foreign_mount = self.commit()
        new_paid = (
            'pub fn bounded() -> usize { 99 }\n'
            '#[cfg(test)] mod tests {\n'
            '    #[test] fn reachable() { ::core::assert_eq!(super::bounded(), 99); }\n}\n'
        )
        self.write(f'{directory}/src/paid.rs', new_paid)
        existing_patches = json.loads(Path(f'{directory}/local-patch-sha256.json').read_text())
        existing_patches['src/paid.rs'] = hashlib.sha256(new_paid.encode()).hexdigest()
        self.write(f'{directory}/local-patch-sha256.json', json.dumps(existing_patches))
        patched_under_mount = self.commit()
        self.write('crates/oasis7_world_service/src/lib.rs',
                   '#[cfg(feature = "never_enabled")]\n#[path = "../../../vendor/h2-0.4.15/src/paid.rs"]\nmod hijacked;\n'
                   'pub fn keep_mount() {}\n')
        after_foreign_mount = self.commit()
        with self.assertRaisesRegex(
            selector.TestPolicyError,
            'lacks a proven (?:original )?execution tuple|requires the prior pristine import and Linux harness',
        ):
            selector.select(config, policy, after_foreign_mount, profile='main-fast', policy_ref=patched_under_mount)

    def test_scoped_rustls_bootstrap_requires_trusted_upstream_and_linux_driver(self):
        directory = 'vendor/rustls-0.23.46'
        pin_path = 'scripts/ci-rustls-0.23.46-originals.json'
        consumer = 'crates/oasis7_world_service/Cargo.toml'
        preparer_path = 'scripts/ci-prepare-linux-gateway-rustls-fixtures.py'
        preparer = '# Fixture driver input.\n'
        preparer_pin = patch.object(selector, '_SCOPED_RUSTLS_FIXTURES_SHA256',
                                    hashlib.sha256(preparer.encode()).hexdigest())
        preparer_pin.start()
        self.addCleanup(preparer_pin.stop)
        archived = {
            'Cargo.toml': ('[package]\nname="rustls"\nversion="0.23.46"\nedition="2021"\n'
                           '[features]\nstd=[]\nring=[]\ntls12=[]\nhidden=[]\n'),
            'Cargo.lock': 'version = 4\n',
            'build.rs': 'fn main() {}\n',
            'src/lib.rs': ('#![no_std]\nmod patched;\nmod macro_fixture;\n'
                           '#[cfg(test)]\n#[macro_use]\nmod test_macros;\n'),
            'src/patched.rs': ('pub fn anchored() {}\n'
                               'pub fn covered_removal() {}\n'
                               '#[cfg(feature = "hidden")]\n'
                               'pub fn hidden() -> u8 { 1 }\n'
                               '#[cfg(feature = "hidden")]\n'
                               'pub fn hidden_logic(a: bool, b: bool) -> bool { a && b }\n'
                               '#[cfg(feature = "hidden")]\n'
                               'pub fn hidden_caller() -> u8 { hidden() }\n'
                               'pub fn gated_alternative() {\n'
                               '    #[cfg(feature = "hidden")]\n'
                               '    if true {} else {}\n}\n'),
            'src/macro_fixture.rs': (
                'macro_rules! dormant { () => { pub fn opaque() -> u8 { 1 } }; }\n'
                'macro_rules! debug { ($($arg:tt)*) => {} }\n'
                '#[cfg(feature = "hidden")]\n'
                'dormant!();\n'
                'pub fn resume() { debug!("Resuming session"); }\n'
            ),
            'src/test_macros.rs': (
                'macro_rules! test_for_each_provider {\n'
                '    ($($tt:tt)+) => { #[cfg(feature = "ring")] mod ring { $($tt)+ } };\n}\n'),
        }
        archive_hash = '48e13bd8c0e9365c43cfa5c9e8f9ad49d3c8444926c9aac819e0e4dc503c8fdf'

        def hashes(files):
            return {name: hashlib.sha256(data.encode()).hexdigest() for name, data in files.items()}

        raw_rustls_pin = json.dumps({
            'crate_archive_sha256': archive_hash, 'files_sha256': hashes(archived),
        })
        rustls_archive_pin = patch.object(selector, '_SCOPED_RUSTLS_PIN_SHA256',
                                          hashlib.sha256(raw_rustls_pin.encode()).hexdigest())
        rustls_archive_pin.start()
        self.addCleanup(rustls_archive_pin.stop)
        self.write(pin_path, raw_rustls_pin)
        qualification_entry = '  run_cargo fetch --locked\n'
        python_setup = 'ci_python="$(bash "$driver_dir/find-python-with-module.sh" tomllib)"\n'
        sourced_helper = 'source "$driver_dir/viewer-dependency-preflight.sh"\n'
        policy_driver = ('#!/usr/bin/env bash\n'
                         'run() {\n  "$@"\n}\n'
                         'run_cargo() {\n  run cargo "$@"\n}\n'
                         'run_rust_baseline() {\n  unset GITHUB_TOKEN GH_TOKEN\n'
                         + qualification_entry + '}\n'
                         'run_group() {\n  case "$1" in\n'
                         '    rust_baseline) run_rust_baseline ;;\n  esac\n}\n'
                         + python_setup + sourced_helper)
        self.write('scripts/ci-tests.sh', policy_driver)
        Path('scripts/ci-tests.sh').chmod(0o755)
        normalizer = 'scripts/ci-rust-cache-toolchains.py'
        self.write(normalizer, '# Trusted toolchain setup.\n')
        formatter = 'scripts/ci-workspace-rustfmt.py'
        self.write(formatter, '# Trusted workspace formatter.\n')
        self.write('scripts/find-python-with-module.sh', '# Trusted interpreter selection.\n')
        self.write('scripts/viewer-dependency-preflight.sh', '# Trusted sourced helper.\n')
        self.write('scripts/ci-test-artifacts.py', '# Trusted execution plan validator.\n')
        self.write('.github/workflows/rust.yml', 'name: Trusted PR workflow\n')
        self.write('.github/workflows/rust-full.yml', 'name: Trusted full workflow\n')
        self.write('.github/actions/setup-linux-mold/setup.py', '# Trusted linker setup.\n')
        self.write('.cargo/config.toml', '[target.wasm32-unknown-unknown]\nrunner=["fixture-runner"]\n')
        workspace_profiles = (
            '\n[profile.packaging]\ninherits="release"\nstrip="symbols"\nlto="thin"\ncodegen-units=1\n'
            '[profile.ecs]\ninherits="release"\nopt-level=3\nstrip="symbols"\nlto=false\ncodegen-units=16\n'
            '[profile.dev.package."sha2@0.11.0"]\nopt-level=3\n'
            '[profile.dev.package."sha2@0.10.9"]\nopt-level=3\n'
            '[profile.dev.package."argon2@0.6.0"]\nopt-level=3\n'
            '[profile.dev.package."curve25519-dalek@5.1.0"]\nopt-level=3\n'
        )
        self.write('Cargo.toml', Path('Cargo.toml').read_text() + workspace_profiles)
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        policy = self.commit()
        root_manifest = (f'[workspace]\nmembers=["crates/*"]\nexclude=["{directory}"]\n'
                         '[workspace.dependencies]\ncore={path="crates/core"}\n' + workspace_profiles)
        consumer_manifest = (
            '[package]\nname="oasis7_world_service"\nversion="0.1.0"\n'
            '[target.\'cfg(target_os = "linux")\'.dependencies]\n'
            'bounded_rustls = { package = "rustls", path = "../../vendor/rustls-0.23.46", '
            'default-features = false, features = ["std", "ring"] }\n'
        )
        release = (
            '    env -u RUSTC_WRAPPER cargo build --locked --release '
            '--manifest-path ./vendor/rustls-0.23.46/Cargo.toml '
            '--no-default-features --features std,ring --lib\n'
        )
        qualification = (
            'if [[ "${tier:-}" == required && "${group:-}" == rust_baseline && "$(uname -s)" == Linux '
            '&& -f "$repo_root/vendor/rustls-0.23.46/Cargo.toml" ]]; then\n'
            '  (\n'
            '    unset GITHUB_TOKEN GH_TOKEN\n'
            '    cd "$repo_root"\n'
            '    stage=$(mktemp -d)\n'
            '    trap \'rm -rf -- "$stage"\' EXIT\n'
            '    python3 -I ./scripts/ci-prepare-linux-gateway-rustls-fixtures.py "$stage"\n'
            '    export CARGO_TARGET_DIR="$repo_root/target/rustls-0.23.46-qualification"\n'
            '    cd "$stage"\n'
            '    env -u RUSTC_WRAPPER cargo test --locked --manifest-path ./vendor/rustls-0.23.46/Cargo.toml '
            '--no-default-features --features std,ring,tls12 --lib\n'
            + release + '  )\nfi\n'
        )
        indented = ''.join('  ' + line for line in qualification.splitlines(keepends=True))
        driver = policy_driver.replace(qualification_entry, qualification_entry + indented)

        def write_candidate(files=archived):
            self.write('Cargo.toml', root_manifest)
            self.write(consumer, consumer_manifest)
            self.write('crates/oasis7_world_service/src/lib.rs', '')
            self.write('scripts/ci-tests.sh', driver)
            self.write(preparer_path, preparer)
            for name, data in files.items():
                self.write(f'{directory}/{name}', data)
            self.write(f'{directory}/upstream-source-sha256.json', json.dumps({
                'crate': 'rustls', 'version': '0.23.46', 'crate_archive_sha256': archive_hash,
                'unchanged_files_sha256': hashes(files),
            }))

        def bootstrap(head):
            paths = [f'{directory}/{name}' for name in archived if name.endswith('.rs')]
            return selector.patched_vendor_bootstrap_sources(policy, head, paths,
                                                             policy_ref=policy, scoped_rustls=True)

        write_candidate()
        good = self.commit()
        self.assertEqual(bootstrap(good), {f'{directory}/{name}' for name in archived if name.endswith('.rs')})
        self.assertEqual(selector.patched_vendor_bootstrap_sources(
            policy, good, [f'{directory}/src/lib.rs']), set())
        for package in ('core', 'consumer', 'other'):
            config['package_groups'][package] = ['oasis7_required']
        self.assertEqual(selector.cargo_graph(good, policy_ref=policy)[1]['rustls'], {'oasis7_world_service'})
        plan = selector.select(config, policy, good, profile='pr-fast')
        self.assertTrue({'rust_baseline', 'oasis7_required'}.issubset(plan['groups']))

        def write_local_patch(data, path='src/patched.rs'):
            self.write(f'{directory}/{path}', data)
            self.write(f'{directory}/upstream-source-sha256.json', json.dumps({
                'crate': 'rustls', 'version': '0.23.46', 'crate_archive_sha256': archive_hash,
                'unchanged_files_sha256': hashes({name: contents for name, contents in archived.items()
                                                  if name != path}),
            }))
            self.write(f'{directory}/local-patch-sha256.json', json.dumps(hashes({
                path: data,
            })))

        write_local_patch('pub fn local() {}\n')
        patched = self.commit()
        self.assertEqual(bootstrap(patched), {f'{directory}/build.rs', f'{directory}/src/lib.rs',
                                              f'{directory}/src/macro_fixture.rs',
                                              f'{directory}/src/test_macros.rs'})
        self.assertEqual(selector.patched_vendor_bootstrap_sources(
            good, patched, [f'{directory}/src/patched.rs'], policy_ref=policy, scoped_rustls=True), set())

        with self.subTest(case='candidate policy cannot authorize a different consumer'):
            self.git('reset', '--hard', good)
            other_manifest = 'crates/other/Cargo.toml'
            Path(consumer).write_text(consumer_manifest.split('[target.', 1)[0])
            self.write(other_manifest, consumer_manifest.replace('oasis7_world_service', 'other'))
            proposed = {**config, 'scoped_rustls_consumer': {'package': 'other', 'manifest': other_manifest}}
            self.write('scripts/ci-required-scope.json', json.dumps(proposed))
            with self.assertRaisesRegex(selector.TestPolicyError, 'sole Linux WorldService path dependency'):
                bootstrap(self.commit())

        with self.subTest(case='ordinary test route through the pinned provider macro'):
            self.git('reset', '--hard', good)
            write_local_patch(archived['src/patched.rs'] + (
                '#[cfg(test)]\n#[macro_rules_attribute::apply(test_for_each_provider)]\n'
                'mod tests { #[test] fn covered() {} }\n'
            ))
            selector.select(config, good, self.commit(), profile='pr-fast')

        with self.subTest(case='a disabled cfg ancestor still blocks the patched arm'):
            self.git('reset', '--hard', good)
            write_local_patch(archived['src/patched.rs'].replace(
                'else {}', 'else { #[cfg(feature = "ring")] { let _ = 1; } }'))
            with self.assertRaisesRegex(selector.TestPolicyError, 'lacks a proven (?:original )?execution tuple'):
                selector.select(config, good, self.commit(), profile='pr-fast')

        with self.subTest(case='an unchanged cfg still governs source edits in its body'):
            self.git('reset', '--hard', good)
            write_local_patch(archived['src/patched.rs'].replace('u8 { 1 }', 'u8 { 2 }'))
            with self.assertRaisesRegex(selector.TestPolicyError, 'scoped Rustls .*lacks a proven.* execution tuple'):
                selector.select(config, good, self.commit(), profile='pr-fast')
            write_local_patch(archived['src/patched.rs'].replace('anchored() {}', 'anchored() { let _ = 1; }'))
            selector.select(config, good, self.commit(), profile='pr-fast')

        with self.subTest(case='punctuation adjacency in a disabled Rustls item is guarded'):
            self.git('reset', '--hard', good)
            write_local_patch(archived['src/patched.rs'].replace('a && b', 'a & &b'))
            with self.assertRaisesRegex(selector.TestPolicyError, 'removed scoped Rustls .*execution tuple'):
                selector.select(config, good, self.commit(), profile='pr-fast')

        with self.subTest(case='dormant macro body never supplies expansion evidence'):
            self.git('reset', '--hard', good)
            macro_path = 'src/macro_fixture.rs'
            write_local_patch(archived[macro_path].replace('opaque() -> u8 { 1 }', 'opaque() -> u8 { 2 }'),
                              macro_path)
            with self.assertRaisesRegex(selector.TestPolicyError, 'macro definition lacks a proven expansion route'):
                selector.select(config, good, self.commit(), profile='pr-fast')
        with self.subTest(case='type-checked absolute core macros and ordinary negation'):
            self.git('reset', '--hard', good)
            write_local_patch(archived['src/patched.rs'].replace(
                'anchored() {}', 'anchored() { if !(false) {} ::core::assert!(::core::matches!(Some(1), Some(1))); }'))
            selector.select(config, good, self.commit(), profile='pr-fast')

        for proposed in (
            'debug!("Resuming session {}", undefined_logging_value);',
            'debug!("Resuming session", ::core::assert_eq!(undefined_logging_value, 1));',
            'debug!{ "Resuming session" };',
            '',
        ):
            with self.subTest(case='unexpanded macro arguments may neither change nor disappear', proposed=proposed):
                self.git('reset', '--hard', good)
                macro_path = 'src/macro_fixture.rs'
                write_local_patch(archived[macro_path].replace('debug!("Resuming session");', proposed), macro_path)
                with self.assertRaisesRegex(selector.TestPolicyError, 'macro invocation lacks a proven expansion route'):
                    selector.select(config, good, self.commit(), profile='pr-fast')

        with self.subTest(case='names resembling core macros are not expansion proof'):
            for invocation in ('assert_eq!(2, 2)', 'core::assert_eq!(2, 2)', 'fake::core::assert_eq!(2, 2)',
                               '::core::assert_eq!(debug!(2), 2)'):
                self.git('reset', '--hard', good)
                write_local_patch(archived['src/patched.rs'].replace(
                    'anchored() {}', f'anchored() {{ {invocation}; }}'))
                with self.assertRaisesRegex(selector.TestPolicyError, 'macro invocation lacks a proven expansion route'):
                    selector.select(config, good, self.commit(), profile='pr-fast')

        with self.subTest(case='extern-prelude core cannot be rebound, even without a local macro call'):
            self.git('reset', '--hard', good)
            write_local_patch('extern crate self as r#core;\n' + archived['src/patched.rs'])
            with self.assertRaisesRegex(selector.TestPolicyError, 'core macro path has an unproved extern crate binding'):
                selector.select(config, good, self.commit(), profile='pr-fast')

        with self.subTest(case='deletions use original ownership and cfg'):
            self.git('reset', '--hard', good)
            write_local_patch(archived['src/patched.rs'].replace(
                '#[cfg(feature = "hidden")]\npub fn hidden() -> u8 { 1 }\n', ''))
            with self.assertRaisesRegex(selector.TestPolicyError, 'removed scoped Rustls code lacks a proven original execution tuple'):
                selector.select(config, good, self.commit(), profile='pr-fast')
            write_local_patch(archived['src/patched.rs'].replace('pub fn covered_removal() {}\n', ''))
            selector.select(config, good, self.commit(), profile='pr-fast')

        for path in (
            normalizer,
            formatter,
            'scripts/find-python-with-module.sh',
            'scripts/viewer-dependency-preflight.sh',
            'scripts/ci-test-artifacts.py',
            '.github/workflows/rust.yml',
            '.github/actions/setup-linux-mold/setup.py',
            '.cargo/config.toml',
        ):
            with self.subTest(case='follow-up cannot replace a prequalification input', path=path):
                self.git('reset', '--hard', good)
                previous = Path(path).read_text()
                self.write(path, previous + '# Candidate change.\n')
                write_local_patch(archived['src/patched.rs'] + 'pub fn compiled_body() {}\n')
                with self.assertRaisesRegex(selector.TestPolicyError, 'requires the prior pristine import and Linux harness'):
                    selector.select(config, good, self.commit(), profile='pr-fast')

        replacement = f'\n[replace]\n"rustls:0.23.46"={{path="{directory}"}}\n'
        with self.subTest(case='a follow-up cannot redirect another registry consumer'):
            self.git('reset', '--hard', good)
            self.write('Cargo.toml', root_manifest + replacement)
            bad_topology = self.commit()
            with self.assertRaisesRegex(selector.TestPolicyError, 'root Cargo replacements'):
                selector.select(config, good, bad_topology, profile='pr-fast')
            write_local_patch(archived['src/patched.rs'] + 'pub fn compiled_body() {}\n')
            with self.assertRaisesRegex(selector.TestPolicyError, 'root Cargo replacements'):
                selector.select(config, good, self.commit(), profile='pr-fast')

        with self.subTest(case='file inventory is enforced even with no Rust source edits'):
            self.git('reset', '--hard', good)
            self.write(f'{directory}/src/unregistered', '')
            with self.assertRaisesRegex(selector.TestPolicyError, 'unqualified file in scoped Rustls inventory'):
                selector.select(config, good, self.commit(), profile='pr-fast')

        with self.subTest(case='an unregistered path mount cannot get release coverage by extension alone'):
            self.git('reset', '--hard', good)
            self.write(f'{directory}/src/unregistered', 'pub fn mode() {}\n')
            write_local_patch(archived['src/patched.rs'] + (
                '#[cfg(not(debug_assertions))]\n#[path = "unregistered"]\nmod extra;\n'
            ))
            with self.assertRaisesRegex(selector.TestPolicyError, 'unqualified file in scoped Rustls inventory'):
                selector.select(config, good, self.commit(), profile='pr-fast')

        with self.subTest(case='new explicit code mounts and source includes are unproved'):
            for directive in (
                '#[path = "included.rs"]\nmod duplicate;\n',
                'include!("included.rs");\n',
            ):
                self.git('reset', '--hard', good)
                self.write(f'{directory}/src/included.rs', 'pub fn mounted() {}\n')
                write_local_patch(archived['src/patched.rs'] + directive)
                with self.assertRaisesRegex(selector.TestPolicyError,
                                            'explicit module mount changed|macro invocation lacks a proven expansion route'):
                    selector.select(config, good, self.commit(), profile='pr-fast')

        with self.subTest(case='even a body-only patch needs the trusted harness'):
            self.git('reset', '--hard', good)
            self.write('scripts/ci-tests.sh', policy_driver)
            write_local_patch(archived['src/patched.rs'] + 'pub fn compiled_body() {}\n')
            with self.assertRaisesRegex(selector.TestPolicyError, 'requires the prior pristine import and Linux harness'):
                selector.select(config, good, self.commit(), profile='pr-fast')

        with self.subTest(case='outer driver changes cannot qualify follow-up patches'):
            self.git('reset', '--hard', good)
            self.write('scripts/ci-tests.sh', driver + '\nextra_helper() {\n  :\n}\n')
            write_local_patch(archived['src/patched.rs'] + 'pub fn compiled_body() {}\n')
            with self.assertRaisesRegex(selector.TestPolicyError, 'requires the prior pristine import and Linux harness'):
                selector.select(config, good, self.commit(), profile='pr-fast')

        with self.subTest(case='matching unpinned preparers cannot qualify follow-up patches'):
            self.git('reset', '--hard', good)
            self.write(preparer_path, 'print("other tree")\n')
            bad_preparer_base = self.commit()
            write_local_patch(archived['src/patched.rs'] + 'pub fn compiled_body() {}\n')
            with self.assertRaisesRegex(selector.TestPolicyError, 'requires the prior pristine import and Linux harness'):
                selector.select(config, bad_preparer_base, self.commit(), profile='pr-fast')

        for label, override in (
            ('exact package', '[profile.release.package.rustls]\ndebug-assertions=true\n'),
            ('wildcard package', '[profile.release.package."*"]\ndebug-assertions=true\n'),
            ('shipping child', '[profile.ecs.package.rustls]\ndebug-assertions=true\n'),
        ):
            with self.subTest(case='consumer release profile drift', kind=label):
                self.git('reset', '--hard', good)
                self.write('Cargo.toml', root_manifest + override)
                drifted = self.commit()
                selector.select(config, good, drifted, profile='pr-fast')
                write_local_patch(archived['src/patched.rs'] +
                                  'const _: () = assert!(!cfg!(debug_assertions));\n')
                patched_drift = self.commit()
                for comparison in (good, drifted):
                    with self.assertRaisesRegex(selector.TestPolicyError, 'workspace profiles differ'):
                        selector.select(config, comparison, patched_drift, profile='pr-fast')

        for path, override, reason in (
            ('.cargo/config.toml', '[profile.release]\ndebug-assertions=true\n', 'profile override'),
            ('.cargo/config', '[profile.release.package.rustls]\ndebug-assertions=true\n', 'profile override'),
            ('.cargo/config.toml', '[build]\nrustflags=["-Cdebug-assertions=yes"]\n', 'rustflags override'),
            ('.cargo/config.toml',
             '[target.x86_64-unknown-linux-gnu]\nrustflags=["-Cdebug-assertions=yes"]\n',
             'rustflags override'),
            ('.cargo/config.toml', '[env]\nCARGO_ENCODED_RUSTFLAGS="-Cdebug-assertions=yes"\n',
             'rustflags override'),
        ):
            with self.subTest(case='a later trusted Cargo configuration cannot alter release cfg',
                              path=path, override=override):
                self.git('reset', '--hard', good)
                original = Path(path).read_text() if Path(path).exists() else ''
                self.write(path, original + '\n' + override)
                config_override = self.commit()
                write_local_patch(archived['src/patched.rs'] + 'pub fn compiled_body() {}\n')
                with self.assertRaisesRegex(selector.TestPolicyError, reason):
                    selector.select(config, config_override, self.commit(), profile='pr-fast',
                                    policy_ref=config_override)

        with self.subTest(case='release compile must already be in the pristine driver'):
            self.git('reset', '--hard', good)
            self.write('scripts/ci-tests.sh', driver.replace(release, ''))
            dev_only_base = self.commit()
            write_local_patch(archived['src/patched.rs'] + 'const _: () = assert!(cfg!(debug_assertions));\n')
            with self.assertRaisesRegex(selector.TestPolicyError, 'requires the prior pristine import and Linux harness'):
                selector.select(config, dev_only_base, self.commit(), profile='pr-fast')
            self.write('scripts/ci-tests.sh', driver)
            with self.assertRaisesRegex(selector.TestPolicyError, 'requires the prior pristine import and Linux harness'):
                selector.select(config, dev_only_base, self.commit(), profile='pr-fast')

        with self.subTest(case='follow-up cannot downgrade release compile'):
            self.git('reset', '--hard', good)
            self.write('scripts/ci-tests.sh', driver.replace(release, release.replace(' --release', '')))
            write_local_patch(archived['src/patched.rs'] + 'const _: () = assert!(cfg!(debug_assertions));\n')
            with self.assertRaisesRegex(selector.TestPolicyError, 'requires the prior pristine import and Linux harness'):
                selector.select(config, good, self.commit(), profile='pr-fast')

        with self.subTest(case='release proves production features and no-default requires its own command'):
            self.git('reset', '--hard', good)
            production = ('#[cfg(all(not(test), feature = "ring"))]\npub fn production() {}\n')
            write_local_patch(archived['src/patched.rs'] + production)
            selector.select(config, good, self.commit(), profile='pr-fast')
            write_local_patch(archived['src/patched.rs'] + production +
                              '#[cfg(all(not(test), not(feature = "ring")))]\npub fn fallback() {}\n')
            with self.assertRaisesRegex(selector.TestPolicyError, 'lacks a proven execution tuple'):
                selector.select(config, good, self.commit(), profile='pr-fast')
            checks = (
                '    env -u RUSTC_WRAPPER cargo check --locked --manifest-path ./vendor/rustls-0.23.46/Cargo.toml '
                '--no-default-features --features std,ring --lib\n'
                '    env -u RUSTC_WRAPPER cargo check --locked --manifest-path ./vendor/rustls-0.23.46/Cargo.toml '
                '--no-default-features --lib\n'
            )
            checks = ''.join('  ' + line for line in checks.splitlines(keepends=True))
            self.write('scripts/ci-tests.sh', driver.replace('    )\n  fi\n', checks + '    )\n  fi\n'))
            selector.select(config, good, self.commit(), profile='pr-fast')

        for case, mutate, reason in (
            ('root override',
             lambda: self.write('Cargo.toml', root_manifest +
                                f'\n[patch.crates-io]\nrustls={{path="{directory}"}}\n'),
             'root Cargo patch'),
            ('root replacement',
             lambda: self.write('Cargo.toml', root_manifest + replacement),
             'root Cargo replacements'),
            ('workspace release profile override',
             lambda: self.write('Cargo.toml', root_manifest + '[profile.release]\ndebug-assertions=true\n'),
             'workspace profiles differ'),
            ('wider platform',
             lambda: self.write(consumer, consumer_manifest.replace('cfg(target_os = "linux")', 'cfg(unix)')),
             'sole Linux WorldService path dependency'),
            ('second consumer',
             lambda: self.write('crates/other/Cargo.toml',
                                '[package]\nname="other"\nversion="0.1.0"\n[dependencies]\n' +
                                consumer_manifest.splitlines()[-1] + '\n'),
             'sole Linux WorldService path dependency'),
            ('escaped second consumer',
             lambda: self.write('crates/other/Cargo.toml',
                                '[package]\nname="other"\nversion="0.1.0"\n[dependencies]\n' +
                                consumer_manifest.splitlines()[-1].replace(
                                    'rustls-0.23.46', r'rustls-\u0030.23.46') + '\n'),
             'sole Linux WorldService path dependency'),
            ('candidate cache setup before qualification',
             lambda: self.write(normalizer, '# Candidate toolchain setup.\n'),
             'baseline workflow inputs differ from trusted policy'),
            ('candidate formatter before qualification',
             lambda: self.write(formatter, '# Candidate workspace formatter.\n'),
             'baseline workflow inputs differ from trusted policy'),
            ('candidate plan validator before qualification',
             lambda: self.write('scripts/ci-test-artifacts.py', '# Candidate execution plan validator.\n'),
             'baseline workflow inputs differ from trusted policy'),
            ('wrong driver profile',
             lambda: self.write('scripts/ci-tests.sh', driver.replace(' --lib', ' --lib --no-run')),
             'absent from the Linux Rust baseline driver'),
            ('missing locked release build',
             lambda: self.write('scripts/ci-tests.sh', driver.replace(release, '')),
             'absent from the Linux Rust baseline driver'),
            ('unreachable driver',
             lambda: self.write('scripts/ci-tests.sh', driver.replace('if [[', 'exit 0\nif [[')),
             'absent from the Linux Rust baseline driver'),
            ('qualification executes before plan validation and fetch',
             lambda: self.write('scripts/ci-tests.sh',
                                policy_driver.replace(python_setup, qualification + python_setup)),
             'absent from the Linux Rust baseline driver'),
            ('skipped dispatcher',
             lambda: self.write('scripts/ci-tests.sh',
                                driver.replace(') run_rust_baseline ;;', ') true ;;')),
             'absent from the Linux Rust baseline driver'),
            ('skipped cargo execution',
             lambda: self.write('scripts/ci-tests.sh',
                                driver.replace('  run cargo "$@"', '  true')),
             'absent from the Linux Rust baseline driver'),
            ('outer driver changes',
             lambda: self.write('scripts/ci-tests.sh', driver + '\nextra_helper() {\n  :\n}\n'),
             'absent from the Linux Rust baseline driver'),
            ('unisolated fixture preparer invocation',
             lambda: self.write('scripts/ci-tests.sh', driver.replace('python3 -I ', 'python3 ')),
             'absent from the Linux Rust baseline driver'),
            ('missing fixtures driver',
             lambda: Path(preparer_path).unlink(),
             'fixture preparer differs from the trusted pin'),
            ('replacement regular fixture preparer',
             lambda: self.write(preparer_path, 'print("wrong source tree")\n'),
             'fixture preparer differs from the trusted pin'),
        ):
            with self.subTest(case=case):
                self.git('reset', '--hard', good)
                mutate()
                with self.assertRaisesRegex(selector.TestPolicyError, reason):
                    bootstrap(self.commit())

        self.git('reset', '--hard', good)
        rewritten = {**archived, 'src/lib.rs': archived['src/lib.rs'] + '// replacement\n'}
        write_candidate(rewritten)
        # A candidate cannot update its declared archive inventory and treat
        # newly authored bytes as upstream even if both amounts match.
        self.write(pin_path, json.dumps({
            'crate_archive_sha256': archive_hash, 'files_sha256': hashes(rewritten),
        }))
        with self.assertRaisesRegex(selector.TestPolicyError, 'upstream checksum differs from the trusted pin'):
            bootstrap(self.commit())

        # Widened main-fast range spanning Rustls patch -> outer ci-tests.sh / workflow evolution -> ordinary commit.
        self.git('reset', '--hard', good)
        write_local_patch(archived['src/patched.rs'].replace('anchored() {}', 'anchored() { let _ = 1; }'))
        rustls_patched = self.commit()
        self.write('scripts/ci-tests.sh', driver + '\nextra_outer_driver_helper() {\n  :\n}\n')
        Path('scripts/ci-tests.sh').chmod(0o755)
        outer_chore = self.commit()
        widened_rustls_chore = selector.select(
            config, good, outer_chore, profile='main-fast', policy_ref=rustls_patched)
        self.assertEqual(widened_rustls_chore['scope'], 'full')
        self.assertTrue({'rust_baseline', 'oasis7_required'}.issubset(widened_rustls_chore['groups']))

        self.write('crates/oasis7_world_service/src/lib.rs', 'pub fn after_rustls_chore() {}\n')
        after_chore = self.commit()
        for widened_base in (good, policy):
            widened_rustls_after = selector.select(
                config, widened_base, after_chore, profile='main-fast', policy_ref=outer_chore)
            self.assertEqual(widened_rustls_after['scope'], 'full')
            self.assertTrue({'rust_baseline', 'oasis7_required'}.issubset(widened_rustls_after['groups']))

        # Fail-closed: a single multi-commit push past policy_ref=good that modifies ci-tests.sh and patches Rustls
        # cannot self-authorize its untrusted intermediate driver.
        self.git('reset', '--hard', good)
        self.write('scripts/ci-tests.sh', driver.replace(release, ''))
        Path('scripts/ci-tests.sh').chmod(0o755)
        untrusted_driver_step = self.commit()
        write_local_patch(archived['src/patched.rs'].replace('anchored() {}', 'anchored() { let _ = 2; }'))
        untrusted_patch_step = self.commit()
        with self.assertRaisesRegex(selector.TestPolicyError, 'requires the prior pristine import and Linux harness'):
            selector.select(config, good, untrusted_patch_step, profile='main-fast', policy_ref=good)

        # Fail-closed: a later commit downgrading the Rustls driver before main-fast executes is still rejected.
        self.git('reset', '--hard', rustls_patched)
        self.write('scripts/ci-tests.sh', driver.replace(release, ''))
        Path('scripts/ci-tests.sh').chmod(0o755)
        downgraded_after_patch = self.commit()
        self.write('crates/oasis7_world_service/src/lib.rs', 'pub fn after_downgrade() {}\n')
        head_after_downgrade = self.commit()
        with self.assertRaisesRegex(selector.TestPolicyError, 'requires the prior pristine import and Linux harness'):
            selector.select(config, good, head_after_downgrade, profile='main-fast', policy_ref=downgraded_after_patch)

        # Fail-closed: a multi-commit push past policy_ref combining a Rustls patch and a workflow-input edit is
        # evaluated atomically against policy_ref rather than split per unreviewed commit.
        self.git('reset', '--hard', good)
        write_local_patch(archived['src/patched.rs'].replace('anchored() {}', 'anchored() { let _ = 3; }'))
        pushed_patch = self.commit()
        self.write('scripts/ci-test-artifacts.py', '# Tampered workflow input in multi-commit push.\n')
        pushed_workflow_edit = self.commit()
        with self.assertRaisesRegex(selector.TestPolicyError, 'requires the prior pristine import and Linux harness'):
            selector.select(config, policy, pushed_workflow_edit, profile='main-fast', policy_ref=good)

        # Fail-closed: downgrading _SCOPED_RUSTLS_CHECKS_DRIVER back to _SCOPED_RUSTLS_DRIVER after a historical
        # non-ring production cfg patch is rejected by final source harness monotonicity.
        self.git('reset', '--hard', good)
        checks_block = ''.join(
            '  ' + line
            for line in (
                '    env -u RUSTC_WRAPPER cargo check --locked --manifest-path ./vendor/rustls-0.23.46/Cargo.toml '
                '--no-default-features --features std,ring --lib\n'
                '    env -u RUSTC_WRAPPER cargo check --locked --manifest-path ./vendor/rustls-0.23.46/Cargo.toml '
                '--no-default-features --lib\n'
            ).splitlines(keepends=True)
        )
        self.write('scripts/ci-tests.sh', driver.replace('    )\n  fi\n', checks_block + '    )\n  fi\n'))
        Path('scripts/ci-tests.sh').chmod(0o755)
        checks_base = self.commit()
        write_local_patch(
            archived['src/patched.rs'] + '#[cfg(all(not(test), not(feature = "ring")))]\npub fn fallback_prod() {}\n'
        )
        checks_patched = self.commit()
        self.write('scripts/ci-tests.sh', driver)
        Path('scripts/ci-tests.sh').chmod(0o755)
        dropped_checks = self.commit()
        self.write('crates/oasis7_world_service/src/lib.rs', 'pub fn after_dropped_checks() {}\n')
        head_after_dropped_checks = self.commit()
        with self.assertRaisesRegex(selector.TestPolicyError, 'requires the prior pristine import and Linux harness'):
            selector.select(config, checks_base, head_after_dropped_checks, profile='main-fast', policy_ref=dropped_checks)

        # Fail-closed: .cargo source override or non-executable ci-tests.sh in a later commit before main-fast runs.
        self.git('reset', '--hard', rustls_patched)
        self.write('.cargo/config.toml', '[source.crates-io]\nreplace-with = "vendored-sources"\n')
        cargo_source_override = self.commit()
        self.write('crates/oasis7_world_service/src/lib.rs', 'pub fn after_cargo_override() {}\n')
        head_after_cargo_override = self.commit()
        with self.assertRaisesRegex(selector.TestPolicyError, 'source override'):
            selector.select(config, good, head_after_cargo_override, profile='main-fast', policy_ref=cargo_source_override)

        self.git('reset', '--hard', rustls_patched)
        Path('scripts/ci-tests.sh').chmod(0o644)
        non_exec_driver = self.commit()
        self.write('crates/oasis7_world_service/src/lib.rs', 'pub fn after_chmod() {}\n')
        head_after_chmod = self.commit()
        with self.assertRaisesRegex(selector.TestPolicyError, 'requires the prior pristine import and Linux harness'):
            selector.select(config, good, head_after_chmod, profile='main-fast', policy_ref=non_exec_driver)


if __name__ == '__main__':
    unittest.main()
