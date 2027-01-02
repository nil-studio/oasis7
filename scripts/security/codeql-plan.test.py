#!/usr/bin/env python3
"""Local Git fixtures: these do not prove hosted extraction or scanning."""
import hashlib
import importlib.util
import json
import pathlib
import re
import subprocess
import tempfile
import unittest
from types import SimpleNamespace
from unittest.mock import patch

HERE = pathlib.Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location('planner', HERE / 'codeql-plan.py')
planner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(planner)


class PlannerTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = pathlib.Path(self.temp.name)
        self.git('init', '-b', 'main')
        self.git('config', 'user.email', 'fixture@example.test')
        self.git('config', 'user.name', 'Fixture')
        self.write('Cargo.toml', '[workspace]\nmembers=[]\n')
        self.write('src/lib.rs', 'const S: &str = include_str!("../data/help.md");\n')
        self.write('data/help.md', 'embedded')
        self.write('docs/guide.md', 'ordinary')
        self.base = self.commit()

    def git(self, *args):
        return subprocess.check_output(['git', '-C', str(self.root), *args], stderr=subprocess.DEVNULL).decode().strip()

    def write(self, path, value='fixture'):
        target = self.root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(value)

    def commit(self):
        self.git('add', '.')
        self.git('commit', '-m', 'fixture')
        return self.git('rev-parse', 'HEAD')

    def run_plan(self, **kw):
        args = dict(repo_root=str(self.root), policy=str(HERE / 'codeql-policy.json'), base=self.base,
                    head=self.git('rev-parse', 'HEAD'), checkout=None, mode='observe', event='pull_request',
                    default_branch='main', profile='default', full=False, pr_number=3, max_slots=2,
                    batch_modes=json.dumps({u + '/' + p: 'observe' if p == 'default' else 'baseline' for u, _ in planner.UNITS for p in ('default', 'extended')}))
        args.update(kw)
        return planner.plan(SimpleNamespace(**args))

    def test_pure_rust_crate_test_fixtures_add_modify_move_delete_route_rust(self):
        self.write('crates/oasis7/Cargo.toml', '[package]\nname="oasis7"\nversion="0.1.0"\n')
        self.write('crates/oasis7_runtime_agent_host/Cargo.toml', '[package]\nname="oasis7_runtime_agent_host"\nversion="0.1.0"\n')
        self.write('crates/oasis7_runtime_host/Cargo.toml', '[package]\nname="oasis7_runtime_host"\nversion="0.1.0"\n')
        self.base = self.commit()
        for path in (
            'crates/oasis7_runtime_agent_host/src/agent_execution/llm_agent/decision_flow/fixtures/llm_decision_payload_legacy_all_fields.json',
            'crates/oasis7_runtime_host/tests/fixtures/sample_case.cbor',
            'crates/oasis7_runtime_host/fixtures/compressed.zst',
            'crates/oasis7_runtime_host/testdata/nested/case.json',
            'crates/oasis7_runtime_host/src/codec/serialization_fixtures/v1.json',
            'crates/oasis7_runtime_host/tests/fixtures/runtime_history/snapshot.bin',
        ):
            for value in ('{"decision":"first"}', '{"decision":"second"}', None):
                with self.subTest(path=path, value=value):
                    self.base = self.git('rev-parse', 'HEAD')
                    if value is None:
                        (self.root / path).unlink()
                    else:
                        self.write(path, value)
                    self.commit()
                    result = self.run_plan()
                    self.assertEqual(result['completeness']['diff_paths'], [path])
                    self.assertEqual(result['candidate_units'], ['rust-repo'])
                    self.assertEqual(result['selected_units'], ['rust-repo'])
                    self.assertEqual(result['reasons']['rust-repo'], [path])
                    self.assertEqual(self.run_plan(batch_modes='{}')['selected_units'], [])

        # Moving a golden fixture (including .bin) from crates/oasis7 to crates/oasis7_runtime_host routes both endpoints to rust-repo.
        for old_path, new_path, payload in (
            ('crates/oasis7/src/simulator/llm_agent/decision_flow/fixtures/llm_decision_payload_legacy_all_fields.json',
             'crates/oasis7_runtime_agent_host/src/agent_execution/llm_agent/decision_flow/fixtures/llm_decision_payload_legacy_all_fields.json',
             '{"decision":"wait"}'),
            ('crates/oasis7/tests/fixtures/runtime_history/moved.bin',
             'crates/oasis7_runtime_host/tests/fixtures/runtime_history/moved.bin',
             'bin-payload'),
        ):
            with self.subTest(old_path=old_path, new_path=new_path):
                self.write(old_path, payload)
                self.base = self.commit()
                self.write(new_path, payload)
                (self.root / old_path).unlink()
                self.commit()
                moved = self.run_plan()
                self.assertEqual(moved['selected_units'], ['rust-repo'])
                self.assertEqual(moved['completeness']['diff_paths'], sorted([old_path, new_path]))
                self.assertEqual(self.run_plan(batch_modes='{}')['selected_units'], [])

    def test_frozen_runtime_history_binaries_route_rust_without_admitting_other_binaries(self):
        prefix = 'crates/oasis7_formal_protocol/tests/fixtures/runtime_history/'
        moved_prefix = 'crates/oasis7_formal_fixture_source/tests/fixtures/runtime_history/'
        for path in (prefix + 'some-zero.bin', moved_prefix + 'gen.bin'):
            for value in ('original', 'modified', None):
                with self.subTest(path=path, value=value):
                    self.base = self.git('rev-parse', 'HEAD')
                    if value is None:
                        (self.root / path).unlink()
                    else:
                        self.write(path, value)
                    self.commit()
                    result = self.run_plan()
                    self.assertEqual(result['completeness']['diff_paths'], [path])
                    self.assertEqual(result['candidate_units'], ['rust-repo'])
                    self.assertEqual(result['selected_units'], ['rust-repo'])
                    self.assertIn(path, result['reasons']['rust-repo'])
        clean = self.git('rev-parse', 'HEAD')
        for path in (prefix + 'gen.bin', prefix + 'unknown.bin', prefix + 'gen.bin.exe',
                     moved_prefix + 'unknown.bin', moved_prefix + 'gen.bin.exe',
                     moved_prefix + 'some-zero.bin',
                     'crates/other/tests/fixtures/runtime_history/gen.bin',
                     'scripts/gen.bin'):
            with self.subTest(unregistered=path):
                self.git('reset', '--hard', clean)
                self.base = clean
                self.write(path)
                self.commit()
                with self.assertRaisesRegex(ValueError, 'unregistered input: ' + re.escape(path)):
                    self.run_plan()

    def test_historical_guest_inputs_route_exact_units_without_opening_wasm_suffix(self):
        prefix = 'crates/oasis7_runtime/tests/fixtures/action_legacy_guest_v1/'
        for name, units in (
                ('m1.rule.transfer.wasm', ['rust-repo']),
                ('provenance.json', ['python-repo', 'rust-repo']),
                ('wasm-fixtures-manifest.json', ['python-repo', 'rust-repo'])):
            path = prefix + name
            for value in ('original', 'modified', None):
                with self.subTest(path=path, value=value):
                    self.base = self.git('rev-parse', 'HEAD')
                    if value is None:
                        (self.root / path).unlink()
                    else:
                        self.write(path, value)
                    self.commit()
                    result = self.run_plan()
                    self.assertEqual(result['completeness']['diff_paths'], [path])
                    self.assertEqual(sorted(result['candidate_units']), units)
                    for unit in units:
                        self.assertIn(path, result['reasons'][unit])
        clean = self.git('rev-parse', 'HEAD')
        for path in (prefix + 'unknown.wasm', prefix + 'm1.rule.transfer.wasm.exe',
                     'crates/other/tests/fixtures/action_legacy_guest_v1/m1.rule.transfer.wasm'):
            with self.subTest(unregistered=path):
                self.git('reset', '--hard', clean)
                self.base = clean
                self.write(path)
                self.commit()
                with self.assertRaisesRegex(ValueError, 'unregistered input: ' + re.escape(path)):
                    self.run_plan()

    def test_institution_migration_manifest_routes_exact_rust_fixture(self):
        prefix = 'crates/oasis7_runtime/tests/fixtures/world_runtime/'
        path = prefix + 'institution-migration-v1/manifest.json'
        # A different Python manifest shares the basename on the real tree.
        self.write('scripts/package.py', 'PATH = "release/manifest.json"\n')
        self.write('crates/oasis7_runtime/Cargo.toml', '[package]\nname="oasis7_runtime"\nversion="0.1.0"\n')
        self.base = self.commit()
        for value in ('{"version": 1}', '{"version": 2}', None):
            with self.subTest(value=value):
                self.base = self.git('rev-parse', 'HEAD')
                if value is None:
                    (self.root / path).unlink()
                else:
                    self.write(path, value)
                self.commit()
                result = self.run_plan()
                self.assertEqual(result['completeness']['diff_paths'], [path])
                self.assertEqual(result['candidate_units'], ['rust-repo'])
                self.assertEqual(result['selected_units'], ['rust-repo'])
                self.assertEqual(result['reasons']['rust-repo'], [path])
                self.assertEqual(self.run_plan(batch_modes='{}')['selected_units'], [])

        self.base = self.git('rev-parse', 'HEAD')
        self.write(prefix + 'other/manifest.json', '{}')
        self.commit()
        for full in (False, True):
            with self.assertRaisesRegex(ValueError, 'unregistered input: ' + re.escape(prefix + 'other/manifest.json')):
                self.run_plan(full=full)
        (self.root / (prefix + 'other/manifest.json')).unlink()
        self.base = self.commit()
        (self.root / path).symlink_to('other.json')
        self.commit()
        with self.assertRaisesRegex(ValueError, 'symbolic link'):
            self.run_plan()

    def test_rust_crate_test_fixture_boundaries_stay_fail_closed(self):
        self.write('crates/oasis7_runtime_host/Cargo.toml', '[package]\nname="oasis7_runtime_host"\nversion="0.1.0"\n')
        self.write('crates/oasis7_hybrid/Cargo.toml', '[package]\nname="oasis7_hybrid"\nversion="0.1.0"\n')
        self.write('crates/oasis7_hybrid/subpkg/package.json', '{"name":"hybrid"}\n')
        self.write('web/consumer.ts',
                   'const f = "../../crates/oasis7_runtime_host/tests/fixtures/shared_with_ts.json";\n'
                   'const b = "../../crates/oasis7_runtime_host/tests/fixtures/shared_with_ts.bin";\n')
        self.write('scripts/reader.py',
                   'PATH = "crates/oasis7_runtime_host/tests/fixtures/shared_with_py.json"\n'
                   'BIN_PATH = "crates/oasis7_runtime_host/tests/fixtures/shared_with_py.bin"\n')
        self.base = self.commit()
        for path in (
            'crates/untracked_crate/tests/fixtures/other.json',
            'crates/oasis7_hybrid/tests/fixtures/other.json',
            'crates/oasis7_runtime_host/tests/fixtures/shared_with_ts.json',
            'crates/oasis7_runtime_host/tests/fixtures/shared_with_py.json',
            'crates/oasis7_runtime_host/src/not_fixture_dir/other.json',
            'crates/oasis7_runtime_host/src/world/artifacts/other.json',
            'crates/oasis7_runtime_host/scenarios/other.json',
            'crates/oasis7_runtime_host/tests/fixtures/other.yaml',
            'crates/oasis7_runtime_host/tests/fixtures/other.toml',
            'crates/oasis7_runtime_host/tests/fixtures/other.JSON',
            'crates/untracked_crate/tests/fixtures/other.bin',
            'crates/oasis7_hybrid/tests/fixtures/other.bin',
            'crates/oasis7_runtime_host/tests/fixtures/shared_with_ts.bin',
            'crates/oasis7_runtime_host/tests/fixtures/shared_with_py.bin',
            'crates/oasis7_runtime_host/src/not_fixture_dir/other.bin',
            'crates/oasis7_runtime_host/src/world/artifacts/other.bin',
            'crates/oasis7_runtime_host/tests/fixtures/other.BIN',
            'crates/oasis7_runtime_host/tests/fixtures/other.bin.exe',
            'scripts/other.bin',
        ):
            with self.subTest(path=path):
                self.base = self.git('rev-parse', 'HEAD')
                self.write(path, '{}')
                self.commit()
                for full in (False, True):
                    with self.assertRaisesRegex(ValueError, 'unregistered input: ' + re.escape(path)):
                        self.run_plan(full=full)
                (self.root / path).unlink()
                self.commit()

    def test_triad_fixture_add_modify_delete_routes_only_rust(self):
        path = 'tools/scenario_test_runner/scenarios/triad_p2p.yaml'
        for value in ('name: before', 'name: after', None):
            with self.subTest(value=value):
                self.base = self.git('rev-parse', 'HEAD')
                if value is None:
                    (self.root / path).unlink()
                else:
                    self.write(path, value)
                self.commit()
                result = self.run_plan()
                self.assertEqual(result['completeness']['diff_paths'], [path])
                self.assertEqual(result['candidate_units'], ['rust-repo'])
                self.assertEqual(result['selected_units'], ['rust-repo'])
                self.assertEqual(result['reasons']['rust-repo'], [path])
                self.assertEqual(self.run_plan(batch_modes='{}')['selected_units'], [])

    def test_triad_yaml_neighbors_still_fail_closed(self):
        for path in ('tools/scenario_test_runner/scenarios/other.yaml',
                     'tools/scenario_test_runner/scenarios/triad_p2p.yml',
                     'other/triad_p2p.yaml'):
            with self.subTest(path=path):
                self.base = self.git('rev-parse', 'HEAD')
                self.write(path, 'name: unregistered')
                self.commit()
                for full in (False, True):
                    with self.assertRaisesRegex(ValueError, 'unregistered input: ' + path):
                        self.run_plan(full=full)
                (self.root / path).unlink()
                self.commit()

    def test_root_deny_policy_add_modify_delete_routes_actions(self):
        for value in ('[advisories]\nignore=[]\n', '[advisories]\nignore=["fixture"]\n'):
            self.base = self.git('rev-parse', 'HEAD')
            self.write('deny.toml', value); self.commit()
            result = self.run_plan()
            self.assertEqual(result['selected_units'], ['actions-repo'])
            self.assertEqual(result['reasons']['actions-repo'], ['deny.toml'])
        self.base = self.git('rev-parse', 'HEAD')
        (self.root / 'deny.toml').unlink(); self.commit()
        self.assertEqual(self.run_plan()['selected_units'], ['actions-repo'])

    def test_root_deny_policy_neighbors_and_rename_fail_closed(self):
        self.write('deny.toml', '[advisories]'); self.base = self.commit()
        for path in ('other/deny.toml', 'scripts/deny.toml', 'deny-extra.toml', 'deny.toml.backup'):
            with self.subTest(path=path):
                self.base = self.git('rev-parse', 'HEAD')
                self.write(path, '[advisories]'); self.commit()
                for full in (False, True):
                    with self.assertRaisesRegex(ValueError, 'unregistered input'):
                        self.run_plan(full=full)
                (self.root / path).unlink(); self.commit()
        self.base = self.git('rev-parse', 'HEAD')
        self.git('mv', 'deny.toml', 'renamed.toml'); self.commit()
        with self.assertRaisesRegex(ValueError, 'unregistered input'):
            self.run_plan()

    def test_root_deny_policy_symlink_requires_review(self):
        (self.root / 'deny.toml').symlink_to('docs/guide.md'); self.commit()
        with self.assertRaisesRegex(ValueError, 'symbolic link'):
            self.run_plan()

    def test_root_deny_policy_preserves_old_consumers_and_batch_limits(self):
        self.write('deny.toml', '[advisories]')
        self.write('src/lib.rs', 'const S: &str = include_str!("../deny.toml");')
        self.write('build.rs', 'fn main() {}'); self.base = self.commit()
        self.write('src/lib.rs', '')
        (self.root / 'build.rs').unlink()
        self.write('deny.toml', '[advisories]\nignore=[]'); self.commit()
        result = self.run_plan(batch_modes='{"actions-repo/default":"observe"}')
        self.assertEqual(result['candidate_units'], ['actions-repo', 'rust-repo'])
        self.assertEqual(result['selected_units'], ['actions-repo'])
        self.assertEqual(result['not_selected_reasons']['rust-repo'], 'batch_disabled')
        self.assertIn('embedded or possible build input: deny.toml', result['reasons']['rust-repo'])
        self.assertEqual(self.run_plan(batch_modes='{}')['status'], 'disabled')

    def test_root_deny_policy_preserves_full_maintenance(self):
        self.write('deny.toml', '[advisories]'); self.commit()
        self.assertEqual(self.run_plan(full=True)['selected_units'],
                         ['actions-repo', 'python-repo', 'javascript-repo', 'rust-repo'])

    def test_wasm_builder_inputs_add_modify_delete_route_known_consumers(self):
        expected = ['actions-repo', 'python-repo', 'rust-repo']
        for path in ('.dockerignore', 'docker/wasm-builder/Dockerfile'):
            for value in ('before', 'after', None):
                with self.subTest(path=path, value=value):
                    self.base = self.git('rev-parse', 'HEAD')
                    if value is None:
                        (self.root / path).unlink()
                    else:
                        self.write(path, value)
                    self.commit()
                    result = self.run_plan()
                    self.assertEqual(result['completeness']['diff_paths'], [path])
                    self.assertEqual(result['candidate_units'], expected)
                    self.assertEqual(result['selected_units'], expected)
                    self.assertEqual([row['unit'] for row in result['matrix']['include']], expected)
                    self.assertEqual(result['fallback_reasons'], [])
                    for unit in expected:
                        self.assertEqual(result['reasons'][unit], [path])
                    self.assertEqual(result['reasons']['javascript-repo'], [])

    def test_wasm_builder_neighbors_and_rename_fail_closed(self):
        for path in ('.dockerignore.local', 'nested/.dockerignore',
                     'docker/other/Dockerfile', 'docker/wasm-builder/Dockerfile.backup'):
            with self.subTest(path=path):
                self.base = self.git('rev-parse', 'HEAD')
                self.write(path); self.commit()
                for full in (False, True):
                    with self.assertRaisesRegex(ValueError, 'unregistered input'):
                        self.run_plan(full=full)
                (self.root / path).unlink(); self.commit()
        for known in ('.dockerignore', 'docker/wasm-builder/Dockerfile'):
            unknown = known + '.backup'
            for old, new in ((known, unknown), (unknown, known)):
                with self.subTest(old=old, new=new):
                    self.write(old); self.base = self.commit()
                    self.git('mv', old, new); self.commit()
                    self.assertTrue(self.git('diff', '--name-status', self.base, 'HEAD').startswith('R100\t'))
                    with self.assertRaisesRegex(ValueError, 'unregistered input'):
                        self.run_plan()
                    (self.root / new).unlink(); self.commit()

    def test_wasm_builder_input_symlinks_require_review(self):
        for path in ('.dockerignore', 'docker/wasm-builder/Dockerfile'):
            with self.subTest(path=path):
                self.base = self.git('rev-parse', 'HEAD')
                target = self.root / path
                target.parent.mkdir(parents=True, exist_ok=True)
                target.symlink_to(self.root / 'docs/guide.md'); self.commit()
                with self.assertRaisesRegex(ValueError, 'symbolic link'):
                    self.run_plan()
                target.unlink(); self.commit()

    def test_wasm_builder_inputs_preserve_old_and_new_rust_consumers(self):
        for path in ('.dockerignore', 'docker/wasm-builder/Dockerfile'):
            for source, content in (
                    ('src/lib.rs', 'const S: &str = include_str!("../' + path + '");'),
                    ('src/lib.rs', 'const S: &str = include_str!(env!("INPUT"));'),
                    ('build.rs', 'fn main() {}')):
                with self.subTest(path=path, source=source, content=content):
                    self.write('src/lib.rs', '')
                    (self.root / 'build.rs').unlink(missing_ok=True)
                    self.write(path, 'before'); self.write(source, content)
                    self.base = self.commit()
                    (self.root / source).unlink()
                    self.write(path, 'after'); self.commit()
                    reason = 'embedded or possible build input: ' + path
                    self.assertIn(reason, self.run_plan()['reasons']['rust-repo'])
                    self.base = self.git('rev-parse', 'HEAD')
                    self.write(source, content)
                    self.write(path, 'new consumer'); self.commit()
                    self.assertIn(reason, self.run_plan()['reasons']['rust-repo'])

    def test_wasm_builder_inputs_preserve_batch_limits_and_full_maintenance(self):
        for path in ('.dockerignore', 'docker/wasm-builder/Dockerfile'):
            self.write(path)
        self.commit()
        result = self.run_plan(batch_modes='{"actions-repo/default":"observe","python-repo/default":"observe"}')
        self.assertEqual(result['candidate_units'], ['actions-repo', 'python-repo', 'rust-repo'])
        self.assertEqual(result['selected_units'], ['actions-repo', 'python-repo'])
        self.assertEqual(result['not_selected_reasons']['rust-repo'], 'batch_disabled')
        self.assertEqual(result['not_selected_reasons']['javascript-repo'], 'not_affected')
        disabled = self.run_plan(batch_modes='{}')
        self.assertEqual(disabled['status'], 'disabled')
        self.assertEqual(disabled['selected_units'], [])
        self.assertEqual(disabled['matrix']['include'], [])
        full = self.run_plan(event='schedule', full=True)
        self.assertEqual(full['selected_units'],
                         ['actions-repo', 'python-repo', 'javascript-repo', 'rust-repo'])
        self.assertEqual(full['fallback_reasons'], ['full maintenance scan'])
        self.write('web/app.js', 'export const value = 1;'); self.commit()
        self.assertEqual(self.run_plan()['selected_units'], full['selected_units'])

    def test_issue_metadata_add_modify_delete_is_not_executable_code(self):
        for name in ('code-development', 'config', 'decision', 'defect', 'document', 'test'):
            path = '.github/ISSUE_TEMPLATE/' + name + '.yml'
            for value in ('name: Example\n', 'name: Updated\n'):
                self.base = self.git('rev-parse', 'HEAD')
                self.write(path, value); self.commit()
                result = self.run_plan()
                self.assertEqual(result['selected_units'], [])
                self.assertEqual(result['status'], 'not_applicable')
            self.base = self.git('rev-parse', 'HEAD')
            (self.root / path).unlink(); self.commit()
            self.assertEqual(self.run_plan()['selected_units'], [])

    def test_issue_metadata_neighbors_fail_closed(self):
        for path in ('.github/ISSUE_TEMPLATE/future.yml',
                     '.github/ISSUE_TEMPLATE/code-development.yaml',
                     '.github/ISSUE_TEMPLATE/nested/config.yml',
                     '.github/config.yml', 'data/config.yml'):
            with self.subTest(path=path):
                self.base = self.git('rev-parse', 'HEAD')
                self.write(path); self.commit()
                for full in (False, True):
                    with self.assertRaisesRegex(ValueError, 'unregistered input'):
                        self.run_plan(full=full)

    def test_issue_metadata_rename_to_unknown_fails_closed(self):
        self.write('.github/ISSUE_TEMPLATE/config.yml'); self.base = self.commit()
        self.git('mv', '.github/ISSUE_TEMPLATE/config.yml', '.github/ISSUE_TEMPLATE/future.yml')
        self.commit()
        with self.assertRaisesRegex(ValueError, 'unregistered input'):
            self.run_plan()

    def test_issue_metadata_symlink_requires_review(self):
        path = self.root / '.github/ISSUE_TEMPLATE/config.yml'
        path.parent.mkdir(parents=True)
        path.symlink_to('../../docs/guide.md'); self.commit()
        with self.assertRaisesRegex(ValueError, 'symbolic link'):
            self.run_plan()

    def test_issue_metadata_preserves_rust_consumers_and_batch_limits(self):
        path = '.github/ISSUE_TEMPLATE/config.yml'
        self.write(path, 'blank_issues_enabled: false\n')
        self.write('src/lib.rs', 'const S: &str = include_str!("../' + path + '");\n')
        self.base = self.commit()
        self.write(path, 'blank_issues_enabled: true\n'); self.commit()
        self.assertEqual(self.run_plan()['selected_units'], ['rust-repo'])
        self.assertEqual(self.run_plan(batch_modes='{}')['status'], 'disabled')
        # Old-side build scripts still count even when deleted in the same diff.
        self.write('build.rs', 'fn main() {}'); self.base = self.commit()
        (self.root / 'build.rs').unlink()
        self.write(path, 'blank_issues_enabled: false\n'); self.commit()
        result = self.run_plan()
        self.assertIn('embedded or possible build input: ' + path, result['reasons']['rust-repo'])

    def test_issue_metadata_possible_build_and_dynamic_consumers(self):
        path = '.github/ISSUE_TEMPLATE/config.yml'
        for source, content in (('build.rs', 'fn main() {}'),
                                ('src/lib.rs', 'const S: &str = include_str!(env!("INPUT"));')):
            with self.subTest(source=source):
                self.write(path, 'blank_issues_enabled: false')
                self.write(source, content); self.base = self.commit()
                self.write(path, 'blank_issues_enabled: true'); self.commit()
                self.assertEqual(self.run_plan()['selected_units'], ['rust-repo'])
                # The metadata registration must not cancel full maintenance.
                self.assertEqual(self.run_plan(full=True)['selected_units'],
                                 ['actions-repo', 'python-repo', 'javascript-repo', 'rust-repo'])
                (self.root / source).unlink(); self.commit()

    def test_worker_deployment_config_routes_both_consumers(self):
        for name in ('wrangler.toml', 'wrangler.gateway.example.toml'):
            with self.subTest(name=name):
                path = 'crates/oasis7_dev_test_worker/' + name
                for value in ('name="fixture"', 'name="changed"'):
                    self.base = self.git('rev-parse', 'HEAD')
                    self.write(path, value); self.commit()
                    result = self.run_plan()
                    self.assertEqual(result['selected_units'], ['javascript-repo', 'rust-repo'])
                    for unit in result['selected_units']:
                        self.assertIn(path, result['reasons'][unit])
                self.base = self.git('rev-parse', 'HEAD')
                (self.root / path).unlink(); self.commit()
                self.assertEqual(self.run_plan()['selected_units'], ['javascript-repo', 'rust-repo'])

    def test_worker_deployment_neighbors_remain_unregistered(self):
        for name in ('other.toml', 'wrangler.gateway.other.toml'):
            with self.subTest(name=name):
                path = 'crates/oasis7_dev_test_worker/' + name
                self.write(path)
                self.commit()
                for full in (False, True):
                    with self.assertRaisesRegex(ValueError, 'unregistered input'):
                        self.run_plan(full=full)
                (self.root / path).unlink()
                self.commit()

    def test_workers_policy_fixture_owners_across_changes(self):
        for name in ('policy.json', 'policy-large-input.json', 'policy-large-bindings.json',
                     'account-site-rows.json'):
            path = 'crates/oasis7_dev_test_worker/tests/fixtures/' + name
            for value in ('{}', '{"changed": true}'):
                self.base = self.git('rev-parse', 'HEAD')
                self.write(path, value); self.commit()
                result = self.run_plan()
                self.assertEqual(result['selected_units'], ['javascript-repo', 'rust-repo'])
                for unit in result['selected_units']:
                    self.assertIn(path, result['reasons'][unit])
            self.base = self.git('rev-parse', 'HEAD')
            (self.root / path).unlink(); self.commit()
            self.assertEqual(self.run_plan()['selected_units'], ['javascript-repo', 'rust-repo'])

    def test_workers_policy_unknown_neighbor_stays_closed(self):
        self.write('crates/oasis7_dev_test_worker/tests/fixtures/unregistered.json', '{}')
        self.commit()
        for full in (False, True):
            with self.assertRaisesRegex(ValueError, 'unregistered input'):
                self.run_plan(full=full)

    def test_exclusively_route_the_exact_original_native_ring_tree(self):
        directory = planner.PRISTINE_RING_DIRECTORY
        archived = {
            'crypto/native.c': 'int native(void) { return 0; }',
            'pregenerated/native.S': '.text',
            'pregenerated/windows.obj': 'pinned binary object',
            'src/lib.rs': 'fn original() {}',
        }
        prefix_header = 'pregenerated/ring_core_generated/prefix_symbols_asm.h'
        archived[prefix_header] = '#define example ring_core_0_17_14__example\n'
        switched = archived | {prefix_header: '#define example oasis7_ring_rsa_core_0_17_14__example\n'}

        def digest(inputs):
            rows = ''.join(f'{name}\0{hashlib.sha256(data.encode()).hexdigest()}\n'
                           for name, data in sorted(inputs.items()))
            return hashlib.sha256(rows.encode()).hexdigest()

        with patch.object(planner, 'PRISTINE_RING_COUNT', len(archived)), patch.object(
                planner, 'PRISTINE_RING_TREE_SHA256', digest(archived)), patch.object(
                planner, 'RING_LINUX_NAMESPACE_TREE_SHA256', digest(switched)):
            for name, content in archived.items():
                self.write(f'{directory}/{name}', content)
            pristine = self.commit()
            result = self.run_plan()
            self.assertEqual(result['selected_units'], ['rust-repo'])
            for name in archived:
                self.assertIn(f'{directory}/{name}', result['reasons']['rust-repo'])

            self.write(f'{directory}/{prefix_header}', switched[prefix_header])
            self.commit()
            plan = self.run_plan(base=pristine)
            self.assertEqual(plan['selected_units'], ['rust-repo'])
            self.assertEqual(plan['fallback_reasons'], [])
            self.assertIn(f'{directory}/{prefix_header}', plan['reasons']['rust-repo'])

            self.write(f'{directory}/pregenerated/native.S', '.data')
            self.commit()
            with self.assertRaisesRegex(ValueError, 'pristine Ring archive content'):
                self.run_plan()
            self.git('reset', '--hard', pristine)
            self.write(f'{directory}/crypto/unregistered.c', 'int neighbor(void) { return 1; }')
            self.commit()
            with self.assertRaisesRegex(ValueError, 'pristine Ring archive file count'):
                self.run_plan()

    def test_fixed_quic_vendor_metadata_routes_to_rust(self):
        for path in ('vendor/h2-0.4.15/.cargo_vcs_info.json',
                     'vendor/h2-0.4.15/.github/FUNDING.yml',
                     'vendor/h2-0.4.15/.github/workflows/CI.yml',
                     'vendor/h2-0.4.15/.gitignore',
                     'vendor/h2-0.4.15/CHANGELOG.md',
                     'vendor/h2-0.4.15/CONTRIBUTING.md',
                     'vendor/h2-0.4.15/Cargo.toml.orig',
                     'vendor/h2-0.4.15/LICENSE',
                     'vendor/h2-0.4.15/README.md',
                     'vendor/snow-0.10.0/Cargo.toml.orig',
                     'vendor/rustls-0.23.46/.cargo_vcs_info.json',
                     'vendor/rustls-0.23.46/.clippy.toml',
                     'vendor/rustls-0.23.46/Cargo.toml.orig',
                     'vendor/rustls-0.23.46/LICENSE-APACHE',
                     'vendor/rustls-0.23.46/LICENSE-ISC',
                     'vendor/rustls-0.23.46/LICENSE-MIT',
                     'vendor/rustls-0.23.46/README.md',
                     'vendor/snow-0.10.0/LICENSE-APACHE',
                     'vendor/snow-0.10.0/LICENSE-MIT',
                     'vendor/snow-0.10.0/tests/vectors/cacophony.txt',
                     'vendor/snow-0.10.0/tests/vectors/snow.txt',
                     'vendor/snow-0.10.0/tests/vectors/snow-extended.txt',
                     'vendor/eventsource-stream-0.2.3/Cargo.toml.orig',
                     'vendor/if-watch-3.2.2/Cargo.toml.orig',
                     'vendor/libp2p-quic-0.15.0/.gitignore',
                     'vendor/libp2p-quic-0.15.0/LICENSE'):
            with self.subTest(path=path):
                self.base = self.git('rev-parse', 'HEAD')
                self.write(path, 'fixed vendor metadata\n')
                self.commit()
                result = self.run_plan()
                self.assertEqual(result['selected_units'], ['rust-repo'])
                self.assertIn(path, result['reasons']['rust-repo'])
                self.assertEqual(result['fallback_reasons'], [])
                self.base = self.git('rev-parse', 'HEAD')
                (self.root / path).unlink()
                self.commit()
                deleted = self.run_plan()
                self.assertEqual(deleted['selected_units'], ['rust-repo'])
                self.assertIn(path, deleted['reasons']['rust-repo'])

    def test_cache_sdk_metadata_routes_exact_add_modify_delete(self):
        for path in ('.github/actions/cache-sdk/build-receipt.json',
                     '.github/actions/cache-sdk/provenance.json', '.github/actions/cache-sdk/sdk-patch.json'):
            for value in ('{"fixture":1}', '{"fixture":2}', None):
                self.base = self.git('rev-parse', 'HEAD')
                if value is None:
                    (self.root / path).unlink()
                else:
                    self.write(path, value)
                self.commit()
                result = self.run_plan()
                expected = ['python-repo'] if path.endswith('/build-receipt.json') else ['python-repo', 'javascript-repo']
                self.assertEqual(result['candidate_units'], expected)
                self.assertEqual(result['selected_units'], expected)
                self.assertEqual(result['fallback_reasons'], [])
                self.assertEqual(self.run_plan(batch_modes='{}')['selected_units'], [])

    def test_cache_sdk_metadata_neighbors_remain_unregistered(self):
        for path in ('.github/actions/cache-sdk/unknown.json', '.github/actions/other/provenance.json',
                     '.github/actions/cache-sdk/nested/provenance.json',
                     '.github/actions/cache-sdk/provenance.JSON',
                     'vendor/actions-cache-explicit-context/provenance.json'):
            self.base = self.git('rev-parse', 'HEAD')
            self.write(path, '{}'); self.commit()
            for full in (False, True):
                with self.subTest(path=path, full=full), self.assertRaisesRegex(ValueError, 'unregistered input'):
                    self.run_plan(full=full)

    def test_cache_sdk_metadata_rename_validates_both_endpoints(self):
        original = '.github/actions/cache-sdk/build-receipt.json'
        known = '.github/actions/cache-sdk/provenance.json'
        unknown = '.github/actions/cache-sdk/unknown.json'
        self.write(original, '{"unique":"rename"}'); self.base = self.commit()
        (self.root / original).rename(self.root / known); self.commit()
        self.assertEqual(self.run_plan()['selected_units'], ['python-repo', 'javascript-repo'])
        for source, destination in ((known, unknown), (unknown, known)):
            self.base = self.git('rev-parse', 'HEAD')
            (self.root / source).rename(self.root / destination); self.commit()
            with self.assertRaisesRegex(ValueError, 'unregistered input: ' + unknown):
                self.run_plan()

    def test_cache_sdk_metadata_preserves_old_rust_consumers_and_batch_hold(self):
        path = '.github/actions/cache-sdk/sdk-patch.json'
        self.write(path, '{}')
        self.write('src/sdk.rs', 'const SDK: &str = include_str!("../' + path + '");')
        self.base = self.commit()
        (self.root / path).unlink(); (self.root / 'src/sdk.rs').unlink(); self.commit()
        result = self.run_plan(batch_modes=json.dumps({'javascript-repo/default': 'observe'}))
        self.assertEqual(result['candidate_units'], ['python-repo', 'javascript-repo', 'rust-repo'])
        self.assertEqual(result['selected_units'], ['javascript-repo'])
        self.assertIn('embedded or possible build input: ' + path, result['reasons']['rust-repo'])
        self.assertEqual(result['not_selected_reasons']['rust-repo'], 'batch_disabled')

    def test_fixed_vendor_provenance_routes_to_python_and_rust_including_deletion(self):
        for path in ('vendor/snow-0.10.0/upstream-source-sha256.json',
                     'vendor/rustls-0.23.46/local-patch-sha256.json',
                     'vendor/rustls-0.23.46/upstream-source-sha256.json',
                     'vendor/h2-0.4.15/local-patch-sha256.json',
                     'vendor/h2-0.4.15/upstream-source-sha256.json',
                     'vendor/eventsource-stream-0.2.3/local-patch-sha256.json',
                     'vendor/eventsource-stream-0.2.3/upstream-source-sha256.json',
                     'vendor/if-watch-3.2.2/upstream-source-sha256.json',
                     'vendor/libp2p-quic-0.15.0/local-patch-sha256.json',
                     'vendor/libp2p-quic-0.15.0/upstream-source-sha256.json'):
            with self.subTest(path=path):
                self.base = self.git('rev-parse', 'HEAD')
                self.write(path, '{"sha256": "fixed"}\n')
                self.commit()
                result = self.run_plan()
                self.assertEqual(result['selected_units'], ['python-repo', 'rust-repo'])
                self.assertIn(path, result['reasons']['python-repo'])
                self.assertIn(path, result['reasons']['rust-repo'])
                self.assertEqual(result['fallback_reasons'], [])
                self.base = self.git('rev-parse', 'HEAD')
                (self.root / path).unlink()
                self.commit()
                deleted = self.run_plan()
                self.assertEqual(deleted['selected_units'], ['python-repo', 'rust-repo'])

    def test_fixed_quic_vendor_registration_does_not_admit_neighbors(self):
        for path in ('vendor/snow-0.10.1/Cargo.toml.orig',
                     'vendor/rustls-0.23.46/unregistered.rs.txt',
                     'vendor/rustls-0.23.47/.cargo_vcs_info.json',
                     'vendor/snow-0.10.0/tests/vectors/unknown.txt',
                     'vendor/snow-0.10.0/unknown.json',
                     'vendor-if-watch-3.2.2/Cargo.toml.orig',
                     'vendor-libp2p-quic-0.14.0/LICENSE',
                     'vendor-libp2p-rendezvous-0.18.1/LICENSE',
                     'vendor-libp2p-swarm-0.48.0/LICENSE',
                     'vendor/if-watch-3.2.2/unregistered.json',
                     'vendor/if-watch-3.2.3/Cargo.toml.orig',
                     'vendor/libp2p-quic-0.15.0/unregistered.json',
                     'vendor/libp2p-quic-0.16.0/LICENSE',
                     'vendor/libp2p-swarm-0.49.0/unregistered.json',
                     'vendor/libp2p-swarm-0.50.0/LICENSE',
                     'vendor/unregistered.json'):
            with self.subTest(path=path):
                self.base = self.git('rev-parse', 'HEAD')
                self.write(path, '{}')
                self.commit()
                for full in (False, True):
                    with self.assertRaisesRegex(ValueError, 'unregistered input'):
                        self.run_plan(full=full)

    def test_action_codegen_declaration_manifest_routes_actual_rust_input(self):
        for path in ('tools/action_seed_codegen/source_declarations.tsv',
                     'tools/action_seed_codegen/module_output_wire_declarations.tsv',
                     'tools/action_seed_codegen/module_output_wire_contracts.txt'):
            for value in ('Action\tsrc/action.rs\tfirst', 'Action\tsrc/action.rs\tsecond', None):
                self.base = self.git('rev-parse', 'HEAD')
                if value is None:
                    (self.root / path).unlink()
                else:
                    self.write(path, value)
                self.commit()
                result = self.run_plan()
                self.assertEqual(result['selected_units'], ['rust-repo'])
                self.assertIn(path, result['reasons']['rust-repo'])
                self.assertEqual(result['fallback_reasons'], [])
                self.assertIn('rust-repo', self.run_plan(full=True)['candidate_units'])

    def test_action_codegen_manifest_neighbors_remain_unregistered(self):
        for path in ('tools/action_seed_codegen/other.tsv',
                     'tools/action_seed_codegen/source_declarations_v2.tsv',
                     'tools/action_seed_codegen/module_output_wire_declarations_v2.tsv',
                     'tools/action_seed_codegen/nested/module_output_wire_declarations.tsv',
                     'tools/action_seed_codegen/nested/source_declarations.tsv'):
            self.base = self.git('rev-parse', 'HEAD')
            self.write(path); self.commit()
            for full in (False, True):
                with self.subTest(path=path, full=full), self.assertRaisesRegex(
                        ValueError, 'unregistered input: ' + re.escape(path)):
                    self.run_plan(full=full)
            (self.root / path).unlink()
            self.commit()

    def test_viewer_stylesheet_keeps_javascript_owner_across_changes(self):
        for path in (
            'crates/oasis7_viewer/viewer_base.css',
            'crates/oasis7_viewer/viewer_base_tokens.css',
            'crates/oasis7_viewer/viewer_base_visual_fixtures.css',
            'crates/oasis7_viewer/viewer_base_shell_surfaces.css',
            'crates/oasis7_viewer/viewer_base_cards.css',
            'crates/oasis7_viewer/viewer_base_layout.css',
            'crates/oasis7_viewer/viewer_base_stage_controls.css',
            'crates/oasis7_viewer/viewer_base_components.css',
            'crates/oasis7_viewer/viewer_base_overlays.css',
            'crates/oasis7_viewer/viewer_terminal_shell.css',
            'crates/oasis7_viewer/viewer_terminal_shell_base.css',
            'crates/oasis7_viewer/viewer_terminal_shell_panels.css',
            'crates/oasis7_viewer/software_safe_src/local_gateway.css',
        ):
            for value in ('body { color: red; }', 'body { color: blue; }'):
                self.base = self.git('rev-parse', 'HEAD')
                self.write(path, value); self.commit()
                result = self.run_plan()
                self.assertEqual(result['selected_units'], ['javascript-repo'])
                self.assertIn(path, result['reasons']['javascript-repo'])
                self.assertEqual(result['fallback_reasons'], [])
            for source, destination in ((path, 'moved.js'), ('moved.js', path)):
                self.base = self.git('rev-parse', 'HEAD')
                (self.root / source).rename(self.root / destination); self.commit()
                result = self.run_plan()
                self.assertEqual(result['selected_units'], ['javascript-repo'])
                self.assertEqual(result['completeness']['diff_paths'], sorted([source, destination]))
            self.base = self.git('rev-parse', 'HEAD')
            (self.root / path).unlink(); self.commit()
            self.assertEqual(self.run_plan()['selected_units'], ['javascript-repo'])

    def test_viewer_stylesheet_unknown_rename_endpoint_fails_closed(self):
        known = 'crates/oasis7_viewer/viewer_terminal_shell.css'
        unknown = 'crates/oasis7_viewer/unregistered.css'
        self.write(known, 'unique stylesheet fixture'); self.base = self.commit()
        for source, destination in ((known, unknown), (unknown, known)):
            self.base = self.git('rev-parse', 'HEAD')
            (self.root / source).rename(self.root / destination); self.commit()
            self.assertEqual(planner.changes(self.root, self.base, self.git('rev-parse', 'HEAD')),
                             sorted([known, unknown]))
            for full in (False, True):
                with self.subTest(source=source, full=full):
                    with self.assertRaisesRegex(ValueError, 'unregistered input: ' + unknown):
                        self.run_plan(full=full)

    def test_viewer_stylesheet_does_not_register_neighbors_even_for_full(self):
        for path in ('crates/oasis7_viewer/other.css',
                     'crates/oasis7_viewer/nested/viewer_terminal_shell.css',
                     'other/viewer_terminal_shell.css',
                     'crates/oasis7_viewer/viewer_terminal_shell.CSS',
                     'crates/oasis7_viewer/viewer_terminal_shell.css.extra'):
            self.base = self.git('rev-parse', 'HEAD')
            self.write(path); self.commit()
            for full in (False, True):
                with self.subTest(path=path, full=full):
                    with self.assertRaisesRegex(ValueError, 'unregistered input'):
                        self.run_plan(full=full)

    def test_viewer_stylesheet_preserves_deleted_rust_consumers_and_batch_hold(self):
        path = 'crates/oasis7_viewer/viewer_terminal_shell.css'
        consumers = (
            ('src/css.rs', 'const CSS: &str = include_str!("../' + path + '");'),
            ('src/css.rs', 'const CSS: &[u8] = include_bytes!(concat!("../", "' + path + '"));'),
            ('build.rs', 'fn main() {}'),
        )
        for consumer, content in consumers:
            with self.subTest(consumer=consumer, content=content):
                self.write(path, 'stylesheet fixture'); self.write(consumer, content)
                self.base = self.commit()
                (self.root / consumer).unlink(); (self.root / path).unlink(); self.commit()
                result = self.run_plan(batch_modes=json.dumps({'javascript-repo/default': 'observe'}))
                self.assertEqual(result['candidate_units'], ['javascript-repo', 'rust-repo'])
                self.assertEqual(result['selected_units'], ['javascript-repo'])
                self.assertIn('embedded or possible build input: ' + path, result['reasons']['rust-repo'])
                self.assertEqual(result['not_selected_reasons']['rust-repo'], 'batch_disabled')
                self.assertEqual(result['fallback_reasons'], [])

    def test_viewer_stylesheet_symlink_addition_and_deletion_require_review(self):
        path = self.root / 'crates/oasis7_viewer/viewer_terminal_shell.css'
        path.parent.mkdir(parents=True)
        path.symlink_to('../../docs/guide.md'); self.commit()
        with self.assertRaisesRegex(ValueError, 'symbolic link'):
            self.run_plan()
        self.base = self.git('rev-parse', 'HEAD')
        path.unlink(); self.commit()
        with self.assertRaisesRegex(ValueError, 'symbolic link'):
            self.run_plan()

    def test_CQ_T01_non_consumed_docs(self):
        self.write('docs/guide.md', 'changed'); self.commit()
        self.assertEqual(self.run_plan()['status'], 'not_applicable')

    def test_CQ_T02_T03_T04_T05_language_selection(self):
        for path, unit in [('tools/a.py', 'python-repo'), ('web/a.html', 'javascript-repo'),
                           ('src/new.rs', 'rust-repo'), ('.github/workflows/test.yml', 'actions-repo')]:
            with self.subTest(path=path):
                self.base = self.git('rev-parse', 'HEAD')
                self.write(path); self.commit()
                self.assertEqual(self.run_plan()['selected_units'], [unit])

    def test_CQ_T06_T12_policy_change_full_and_tamper_rejected(self):
        self.write('scripts/security/codeql-policy.json', '{}'); self.commit()
        self.assertEqual(len(self.run_plan()['selected_units']), 4)
        policy = json.loads((HERE / 'codeql-policy.json').read_text())
        policy['excluded_prefixes'].append('src/')
        self.write('candidate.json', json.dumps(policy))
        with self.assertRaisesRegex(ValueError, 'exclusion'):
            self.run_plan(policy=str(self.root / 'candidate.json'))

    def test_architecture_policy_keeps_owners_across_add_edit_rename_delete(self):
        path = 'scripts/cargo-dev-architecture.json'
        for value in ('original fixture', 'changed fixture'):
            self.base = self.git('rev-parse', 'HEAD')
            self.write(path, value); self.commit()
            result = self.run_plan()
            self.assertEqual(result['selected_units'], ['actions-repo', 'python-repo'])
            for unit in ('actions-repo', 'python-repo'):
                self.assertIn(path, result['reasons'][unit])
        self.base = self.git('rev-parse', 'HEAD')
        (self.root / path).rename(self.root / 'moved.js'); self.commit()
        result = self.run_plan()
        self.assertEqual(result['selected_units'], ['actions-repo', 'python-repo', 'javascript-repo'])
        self.assertEqual(result['completeness']['diff_paths'], ['moved.js', path])
        self.write(path); self.base = self.commit()
        (self.root / path).unlink(); self.commit()
        self.assertEqual(self.run_plan()['selected_units'], ['actions-repo', 'python-repo'])

    def test_architecture_policy_preserves_old_rust_consumers_and_batch_limits(self):
        path = 'scripts/cargo-dev-architecture.json'
        self.write(path, '{}')
        self.write('build.rs', 'fn main() {}')
        self.write('src/lib.rs', 'const S: &str = include_str!("../scripts/cargo-dev-architecture.json");\n')
        self.base = self.commit()
        (self.root / 'build.rs').unlink()
        self.write('src/lib.rs', '')
        self.write(path, '{"revision":1}'); self.commit()
        result = self.run_plan()
        self.assertEqual(result['selected_units'], ['actions-repo', 'python-repo', 'rust-repo'])
        self.assertIn('embedded or possible build input: ' + path, result['reasons']['rust-repo'])
        limited = self.run_plan(batch_modes=json.dumps({'python-repo/default': 'observe'}))
        self.assertEqual(limited['candidate_units'], ['actions-repo', 'python-repo', 'rust-repo'])
        self.assertEqual(limited['selected_units'], ['python-repo'])
        for unit in ('actions-repo', 'rust-repo'):
            self.assertEqual(limited['not_selected_reasons'][unit], 'batch_disabled')

    def test_architecture_policy_does_not_register_neighboring_inputs(self):
        for path in ('scripts/cargo-dev-architecture-v2.json',
                     'scripts/nested/cargo-dev-architecture.json',
                     'other/cargo-dev-architecture.json',
                     'scripts/cargo-dev-architecture.json.extra'):
            with self.subTest(path=path):
                self.base = self.git('rev-parse', 'HEAD')
                self.write(path, '{}'); self.commit()
                with self.assertRaisesRegex(ValueError, 'unregistered input'):
                    self.run_plan()

    def test_architecture_policy_symlink_still_requires_review(self):
        path = self.root / 'scripts/cargo-dev-architecture.json'
        path.parent.mkdir(parents=True)
        path.symlink_to('../docs/guide.md'); self.commit()
        with self.assertRaisesRegex(ValueError, 'symbolic link'):
            self.run_plan()

    def test_ci_base_image_inputs_select_actions(self):
        paths = ('docker/ci-base/Dockerfile', 'docker/ci-base/build.sh',
                 'docker/ci-base/runtime-packages.txt', 'docker/ci-base/build-packages.txt')
        for path in paths:
            self.write(path, 'fixture\n')
        self.commit()
        plan = self.run_plan()
        self.assertEqual(plan['selected_units'], ['actions-repo'])
        for path in paths:
            self.assertIn(path, plan['reasons']['actions-repo'])

    def test_ci_base_image_does_not_register_neighboring_dockerfile(self):
        self.write('docker/ci-base/nested/Dockerfile', 'FROM scratch\n')
        self.commit()
        with self.assertRaisesRegex(ValueError, 'unregistered input'):
            self.run_plan()

    def test_ecs_oss_leaf_inputs_select_their_actual_consumers(self):
        root = 'docker/ci-base/ecs-oss/'
        for name in ('Dockerfile', 'build.sh', 'artifacts.json', 'prepare.py', 'prepare.test.py', 'smoke.py'):
            self.write(root + name, 'fixture\n')
        self.commit()
        plan = self.run_plan()
        self.assertEqual(plan['selected_units'], ['actions-repo', 'python-repo'])
        for name in ('Dockerfile', 'build.sh', 'artifacts.json'):
            self.assertIn(root + name, plan['reasons']['actions-repo'])
        for name in ('artifacts.json', 'prepare.py', 'prepare.test.py', 'smoke.py'):
            self.assertIn(root + name, plan['reasons']['python-repo'])

    def test_ecs_oss_leaf_metadata_does_not_register_neighbors_or_rename(self):
        for path in ('docker/ci-base/ecs-oss/other.json', 'docker/ci-base/ecs-oss/nested/Dockerfile',
                     'docker/ci-base/ecs-oss/artifacts.json.extra'):
            self.base = self.git('rev-parse', 'HEAD')
            self.write(path, 'fixture\n'); self.commit()
            with self.subTest(path=path), self.assertRaisesRegex(ValueError, 'unregistered input'):
                self.run_plan()
        self.base = self.git('rev-parse', 'HEAD')
        self.write('docker/ci-base/ecs-oss/artifacts.json', '{}'); self.commit()
        self.base = self.git('rev-parse', 'HEAD')
        self.git('mv', 'docker/ci-base/ecs-oss/artifacts.json', 'docker/ci-base/ecs-oss/unowned.json')
        self.commit()
        with self.assertRaisesRegex(ValueError, 'unregistered input'):
            self.run_plan()
        self.base = self.git('rev-parse', 'HEAD')
        self.git('mv', 'docker/ci-base/ecs-oss/unowned.json', 'docker/ci-base/ecs-oss/artifacts.json')
        self.commit()
        with self.assertRaisesRegex(ValueError, 'unregistered input'):
            self.run_plan()

    def test_package_runtime_leaf_inputs_select_their_actual_consumers(self):
        root = 'docker/ci-base/package-runtime/'
        for name in ('Dockerfile', 'build.sh', 'artifacts.json', 'prepare.py', 'prepare.test.py', 'smoke.py'):
            self.write(root + name, 'fixture\n')
        self.commit()
        plan = self.run_plan()
        self.assertEqual(plan['selected_units'], ['actions-repo', 'python-repo'])
        for name in ('Dockerfile', 'build.sh', 'artifacts.json'):
            self.assertIn(root + name, plan['reasons']['actions-repo'])
        for name in ('artifacts.json', 'prepare.py', 'prepare.test.py', 'smoke.py'):
            self.assertIn(root + name, plan['reasons']['python-repo'])

    def test_package_runtime_leaf_metadata_does_not_register_neighbors_or_rename(self):
        for path in ('docker/ci-base/package-runtime/other.json', 'docker/ci-base/package-runtime/nested/Dockerfile',
                     'docker/ci-base/package-runtime/artifacts.json.extra'):
            self.base = self.git('rev-parse', 'HEAD')
            self.write(path, 'fixture\n'); self.commit()
            with self.subTest(path=path), self.assertRaisesRegex(ValueError, 'unregistered input'):
                self.run_plan()
        self.base = self.git('rev-parse', 'HEAD')
        self.write('docker/ci-base/package-runtime/artifacts.json', '{}'); self.commit()
        self.base = self.git('rev-parse', 'HEAD')
        self.git('mv', 'docker/ci-base/package-runtime/artifacts.json', 'docker/ci-base/package-runtime/unowned.json')
        self.commit()
        with self.assertRaisesRegex(ValueError, 'unregistered input'):
            self.run_plan()
        self.base = self.git('rev-parse', 'HEAD')
        self.git('mv', 'docker/ci-base/package-runtime/unowned.json', 'docker/ci-base/package-runtime/artifacts.json')
        self.commit()
        with self.assertRaisesRegex(ValueError, 'unregistered input'):
            self.run_plan()

    def test_fixture_service_leaf_exact_inputs_and_rename_boundaries(self):
        root = 'docker/ci-base/workspace-support-fixture/'
        for name in ('Dockerfile', 'build.sh', 'service.py', 'service-test.py'):
            self.write(root + name, 'fixture\n')
        self.commit()
        plan = self.run_plan()
        self.assertEqual(plan['selected_units'], ['actions-repo', 'python-repo'])
        for name in ('Dockerfile', 'build.sh'):
            self.assertIn(root + name, plan['reasons']['actions-repo'])
        for name in ('service.py', 'service-test.py'):
            self.assertIn(root + name, plan['reasons']['python-repo'])
        for path in (root + 'other.json', root + 'nested/Dockerfile'):
            self.base = self.git('rev-parse', 'HEAD')
            self.write(path, 'fixture\n'); self.commit()
            with self.subTest(path=path), self.assertRaisesRegex(ValueError, 'unregistered input'):
                self.run_plan()
        self.base = self.git('rev-parse', 'HEAD')
        self.git('mv', root + 'Dockerfile', root + 'unknown')
        self.commit()
        with self.assertRaisesRegex(ValueError, 'unregistered input'):
            self.run_plan()
        self.base = self.git('rev-parse', 'HEAD')
        self.git('mv', root + 'unknown', root + 'Dockerfile')
        self.commit()
        with self.assertRaisesRegex(ValueError, 'unregistered input'):
            self.run_plan()

    def test_dependabot_configuration_selects_its_python_coverage_consumer(self):
        self.write('.github/dependabot.yml', 'version: 2\nupdates: []\n')
        self.commit()
        plan = self.run_plan()
        self.assertEqual(plan['selected_units'], ['python-repo'])
        self.assertIn('.github/dependabot.yml', plan['reasons']['python-repo'])

    def test_dependabot_registration_rejects_neighbors_and_rename_both_ends(self):
        for path in ('.github/dependabot-extra.yml', '.github/nested/dependabot.yml',
                     '.github/dependabot.yml.extra'):
            self.base = self.git('rev-parse', 'HEAD')
            self.write(path, 'fixture\n'); self.commit()
            with self.subTest(path=path), self.assertRaisesRegex(ValueError, 'unregistered input'):
                self.run_plan()
        self.write('.github/dependabot.yml', 'version: 2\nupdates: []\n'); self.commit()
        for old, new in (('.github/dependabot.yml', '.github/unowned.yml'),
                         ('.github/unowned.yml', '.github/dependabot.yml')):
            self.base = self.git('rev-parse', 'HEAD')
            self.git('mv', old, new); self.commit()
            with self.subTest(old=old), self.assertRaisesRegex(ValueError, 'unregistered input'):
                self.run_plan()

    def test_retired_oasis7_conformance_dockerfile_is_unregistered(self):
        path = 'crates/oasis7/scripts/world-service-conformance-runtime.Dockerfile'
        self.write(path, 'FROM scratch\n')
        self.commit()
        with self.assertRaisesRegex(ValueError, 'unregistered input: ' + re.escape(path)):
            self.run_plan()

    def test_formal_process_suite_inventory_selects_python(self):
        path = 'scripts/ci-formal-process-suites.json'
        self.write(path, '{}\n')
        self.commit()
        plan = self.run_plan()
        self.assertEqual(plan['selected_units'], ['python-repo'])
        self.assertIn(path, plan['reasons']['python-repo'])

    def test_formal_process_suite_inventory_does_not_register_neighbor(self):
        path = 'scripts/ci-formal-process-suites-v2.json'
        self.write(path, '{}\n')
        self.commit()
        with self.assertRaisesRegex(ValueError, 'unregistered input: ' + path):
            self.run_plan()

    def test_remote_provider_template_routes_known_consumers(self):
        path = 'scripts/provider-remote-https/remote-provider-bridge.env.example'
        for value in ('PROVIDER=first\n', 'PROVIDER=second\n', None):
            self.base = self.git('rev-parse', 'HEAD')
            if value is None:
                (self.root / path).unlink()
            else:
                self.write(path, value)
            self.commit()
            result = self.run_plan()
            self.assertEqual(result['selected_units'], ['actions-repo', 'python-repo'])
            for unit in ('actions-repo', 'python-repo'):
                self.assertIn(path, result['reasons'][unit])
        self.base = self.git('rev-parse', 'HEAD')
        self.write('scripts/provider-remote-https/unknown.env.example', 'X=1\n')
        self.commit()
        with self.assertRaisesRegex(ValueError, 'unregistered input'):
            self.run_plan()

    def test_ci_required_scope_selects_its_python_and_actions_consumers(self):
        for path in ('scripts/ci-required-scope.json', 'scripts/ci-ordinary-harness-costs.json',
                     'scripts/ci-h2-0.4.15-originals.json',
                     'scripts/ci-rustls-0.23.46-originals.json'):
            with self.subTest(path=path):
                self.base = self.git('rev-parse', 'HEAD')
                self.write(path, '{}\n')
                self.commit()
                plan = self.run_plan()
                self.assertEqual(plan['selected_units'], ['actions-repo', 'python-repo'])
                for unit in ('actions-repo', 'python-repo'):
                    self.assertIn(path, plan['reasons'][unit])

    def test_ci_required_scope_does_not_register_neighboring_json_inputs(self):
        for path in ('scripts/ci-required-scope-v2.json', 'scripts/ci-unregistered.json',
                     'scripts/ci-rustls-0.23.47-originals.json',
                     'scripts/nested/ci-required-scope.json', 'scripts/ci-required-scope.json.extra'):
            with self.subTest(path=path):
                self.base = self.git('rev-parse', 'HEAD')
                self.write(path, '{}\n')
                self.commit()
                with self.assertRaisesRegex(ValueError, 'unregistered input'):
                    self.run_plan()

    def test_ci_required_scope_keeps_existing_rust_embedded_consumers(self):
        path = 'scripts/ci-required-scope.json'
        self.write(path, '{}\n')
        self.write('src/lib.rs', 'const S: &str = include_str!("../scripts/ci-required-scope.json");\n')
        self.base = self.commit()
        self.write(path, '{"groups":["baseline"]}\n')
        self.commit()
        plan = self.run_plan()
        self.assertEqual(plan['selected_units'], ['actions-repo', 'python-repo', 'rust-repo'])
        self.assertIn('embedded or possible build input: ' + path, plan['reasons']['rust-repo'])

    def test_required_scope_config_selects_its_python_and_actions_consumers(self):
        path = 'scripts/ci-required-scope.json'
        self.write(path, '{}'); self.commit()
        result = self.run_plan()
        self.assertEqual(result['selected_units'], ['actions-repo', 'python-repo'])
        for unit in ('actions-repo', 'python-repo'):
            self.assertIn(path, result['reasons'][unit])

    def test_required_scope_config_preserves_build_consumers_and_batch_limits(self):
        self.write('build.rs', 'fn main() {}'); self.base = self.commit()
        self.write('scripts/ci-required-scope.json', '{}'); self.commit()
        result = self.run_plan(batch_modes=json.dumps({'python-repo/default': 'observe'}))
        self.assertEqual(result['candidate_units'], ['actions-repo', 'python-repo', 'rust-repo'])
        self.assertEqual(result['selected_units'], ['python-repo'])
        self.assertEqual(result['not_selected_reasons']['actions-repo'], 'batch_disabled')
        self.assertEqual(result['not_selected_reasons']['rust-repo'], 'batch_disabled')

    def test_required_scope_config_changes_keep_old_consumers(self):
        path = 'scripts/ci-required-scope.json'
        self.write(path, 'unique fixture'); self.base = self.commit()
        self.write(path, 'changed fixture'); self.commit()
        self.assertEqual(self.run_plan()['selected_units'], ['actions-repo', 'python-repo'])
        self.base = self.git('rev-parse', 'HEAD')
        (self.root / path).rename(self.root / 'moved.js'); self.commit()
        result = self.run_plan()
        self.assertEqual(result['selected_units'], ['actions-repo', 'python-repo', 'javascript-repo'])
        self.assertEqual(result['completeness']['diff_paths'], ['moved.js', path])
        self.write(path); self.base = self.commit()
        (self.root / path).unlink(); self.commit()
        self.assertEqual(self.run_plan()['selected_units'], ['actions-repo', 'python-repo'])

    def test_required_scope_registration_does_not_accept_neighboring_json(self):
        for path in ('scripts/ci-required-scope.json.extra', 'scripts/ci-required-scope-v2.json',
                     'scripts/nested/ci-required-scope.json', 'other/ci-required-scope.json',
                     'scripts/ci-unknown.json'):
            with self.subTest(path=path):
                self.base = self.git('rev-parse', 'HEAD')
                self.write(path, '{}'); self.commit()
                with self.assertRaisesRegex(ValueError, 'unregistered input'):
                    self.run_plan()

    def test_required_scope_symlink_remains_rejected(self):
        path = self.root / 'scripts/ci-required-scope.json'
        path.parent.mkdir(parents=True)
        path.symlink_to('../docs/guide.md'); self.commit()
        with self.assertRaisesRegex(ValueError, 'symbolic link'):
            self.run_plan()

    def retired_metadata_paths(self):
        key = '41' + '9' * 62
        return (
            'doc/.governance/document-corpus-inventory.json',
            'doc/testing/evidence/inventory.json',
            'doc/.governance/top-level-directory-registry.json',
            f'doc/.governance/document-corpus/objects/41/{key}.json',
            f'doc/.governance/document-corpus/semantic/entries/41/{key}.json',
            'doc/.governance/document-corpus/semantic/bundles/current-design.json',
            f'doc/.governance/document-corpus/evidence/entries/41/{key}.json',
            'doc/.governance/document-corpus/evidence/groups/current-evidence.json',
            'scripts/fixtures/document-corpus-v3/legacy/document-corpus-inventory.json',
            'scripts/fixtures/document-corpus-v3/legacy/document-semantic-review-overrides.json',
            'scripts/fixtures/document-corpus-v3/legacy/inventory.json',
            'scripts/fixtures/document-corpus-v3/legacy/manifest.json',
        )

    def test_retired_document_metadata_paths_stay_fail_closed(self):
        for path in (
            'doc/.governance/document-corpus-inventory.json',
            'doc/testing/evidence/inventory.json',
            'scripts/fixtures/document-corpus-v3/legacy/inventory.json',
        ):
            with self.subTest(path=path):
                self.base = self.git('rev-parse', 'HEAD')
                self.write(path, '{}'); self.commit()
                with self.assertRaisesRegex(ValueError, 'unregistered input'):
                    self.run_plan()

    def test_root_evidence_paths_stay_fail_closed(self):
        for path in (
            'evidence/issue-1973/selected-target-polish.png',
            'evidence/pr-234/viewer-entry-after-advance.png',
            'evidence/pr-234/viewer-entry-before.png',
            'evidence/other/new.png',
        ):
            with self.subTest(path=path):
                self.base = self.git('rev-parse', 'HEAD')
                self.write(path, 'png-bytes'); self.commit()
                with self.assertRaisesRegex(ValueError, 'unregistered input'):
                    self.run_plan()

    def test_git_attributes_preserve_all_language_consumers(self):
        for path in ('.gitattributes', 'scripts/.gitattributes'):
            with self.subTest(path=path):
                self.base = self.git('rev-parse', 'HEAD')
                self.write(path, '*.py text eol=lf\n'); self.commit()
                result = self.run_plan()
                self.assertEqual(len(result['selected_units']), 4)
                for unit, _ in planner.UNITS:
                    self.assertIn('Git checkout attributes: ' + path, result['reasons'][unit])

    def test_gitmodules_preserves_all_language_consumers(self):
        self.base = self.git('rev-parse', 'HEAD')
        self.write('.gitmodules', '[submodule "third_party/rust-skills"]\n\tpath = third_party/rust-skills\n')
        self.commit()
        result = self.run_plan()
        self.assertEqual(len(result['selected_units']), 4)
        for unit, _ in planner.UNITS:
            self.assertIn('Git submodule manifest: .gitmodules', result['reasons'][unit])

    def test_CQ_T07_T08_all_manifest_inventory_and_delete(self):
        self.write('standalone/Cargo.toml', '[package]\nname="standalone"\nversion="0.1.0"\n')
        self.write('excluded/Cargo.toml', '[package]\nname="excluded"\nversion="0.1.0"\n')
        self.write('vendor-patch/Cargo.toml', '[package]\nname="patch"\nversion="0.1.0"\n')
        self.base = self.commit()
        (self.root / 'standalone/Cargo.toml').unlink(); self.commit()
        result = self.run_plan()
        self.assertIn('standalone/Cargo.toml', result['completeness']['manifest_inventory']['base'])
        self.assertNotIn('standalone/Cargo.toml', result['completeness']['manifest_inventory']['head'])
        self.assertIn('excluded/Cargo.toml', result['completeness']['manifest_inventory']['head'])
        self.assertIn('vendor-patch/Cargo.toml', result['completeness']['manifest_inventory']['head'])
        self.assertEqual(result['selected_units'], ['rust-repo'])

    def test_wasm_candidate_bundle_selects_rust_and_python_consumers(self):
        root = 'crates/oasis7_runtime/src/world/artifacts/'
        names = ['builtin_wasm_candidate_baseline.v1.json']
        names += [f'{group}_builtin_modules.source-rule2-candidate.{suffix}'
                  for group in ('m1', 'm4', 'm5') for suffix in ('identity.json', 'sha256')]
        for name in names:
            with self.subTest(name=name):
                self.base = self.git('rev-parse', 'HEAD')
                self.write(root + name); self.commit()
                result = self.run_plan()
                self.assertEqual(result['selected_units'], ['python-repo', 'rust-repo'])
                self.assertIn(root + name, result['reasons']['python-repo'])
                self.assertIn(root + name, result['reasons']['rust-repo'])

    def test_wasm_candidate_registration_preserves_non_rust_batches(self):
        self.write('crates/oasis7_runtime/src/world/artifacts/builtin_wasm_candidate_baseline.v1.json')
        self.commit()
        batches = json.dumps({unit + '/default': 'observe' for unit in
                              ('actions-repo', 'python-repo', 'javascript-repo')})
        result = self.run_plan(batch_modes=batches)
        self.assertEqual(result['candidate_units'], ['python-repo', 'rust-repo'])
        self.assertEqual(result['status'], 'selected')
        self.assertEqual(result['selected_units'], ['python-repo'])
        self.assertEqual([row['unit'] for row in result['matrix']['include']], ['python-repo'])
        self.assertEqual(result['not_selected_reasons']['rust-repo'], 'batch_disabled')
        self.write('scripts/probe.py')
        self.write('web/app.js')
        self.write('.github/workflows/test.yml')
        self.commit()
        result = self.run_plan(batch_modes=batches)
        self.assertEqual(result['selected_units'], ['actions-repo', 'python-repo', 'javascript-repo'])
        self.assertEqual(result['not_selected_reasons']['rust-repo'], 'batch_disabled')

    def test_wasm_candidate_rename_and_delete_keep_old_consumers(self):
        path = 'crates/oasis7_runtime/src/world/artifacts/m1_builtin_modules.source-rule2-candidate.identity.json'
        self.write(path, 'unique candidate fixture'); self.base = self.commit()
        (self.root / path).rename(self.root / 'moved.js'); self.commit()
        result = self.run_plan()
        self.assertEqual(result['selected_units'], ['python-repo', 'javascript-repo', 'rust-repo'])
        self.assertIn(path, result['completeness']['diff_paths'])
        self.assertIn('moved.js', result['completeness']['diff_paths'])
        self.write(path); self.base = self.commit()
        (self.root / path).unlink(); self.commit()
        self.assertEqual(self.run_plan()['selected_units'], ['python-repo', 'rust-repo'])

    def test_wasm_candidate_registration_does_not_accept_other_artifacts(self):
        root = 'crates/oasis7_runtime/src/world/artifacts/'
        for path in (
            root + 'builtin_wasm_candidate_baseline.v2.json',
            root + 'm2_builtin_modules.source-rule2-candidate.identity.json',
            root + 'm1_builtin_modules.source-rule2-candidate.identity.json.extra',
            root + 'm4_builtin_modules.source-rule2-candidate.sha256.tmp',
            root + 'm2_builtin_modules.identity.json',
            root + 'nested/builtin_wasm_candidate_baseline.v1.json',
            'web/builtin_wasm_candidate_baseline.v1.json',
        ):
            with self.subTest(path=path):
                self.base = self.git('rev-parse', 'HEAD')
                self.write(path); self.commit()
                with self.assertRaisesRegex(ValueError, 'unregistered input'):
                    self.run_plan()

    def test_wasm_candidate_symlink_still_requires_review(self):
        path = self.root / 'crates/oasis7_runtime/src/world/artifacts/builtin_wasm_candidate_baseline.v1.json'
        path.parent.mkdir(parents=True)
        path.symlink_to(self.root / 'src/lib.rs')
        self.commit()
        with self.assertRaisesRegex(ValueError, 'changed symbolic link'):
            self.run_plan()

    def test_CQ_T09_rename_both_sides_special_paths(self):
        self.write('old file\n$.py'); self.base = self.commit()
        (self.root / 'old file\n$.py').rename(self.root / 'new file\n$.js'); self.commit()
        result = self.run_plan()
        self.assertEqual(result['selected_units'], ['python-repo', 'javascript-repo'])
        self.assertEqual(len(result['completeness']['diff_paths']), 2)

    def test_CQ_T10_missing_identity(self):
        with self.assertRaisesRegex(ValueError, 'unreadable'):
            self.run_plan(base='0' * 40)

    def test_CQ_T11_complete_over_300_diff(self):
        for i in range(350): self.write(f'docs/{i}.md')
        self.write('last.py'); self.commit()
        result = self.run_plan()
        self.assertEqual(len(result['completeness']['diff_paths']), 351)
        self.assertEqual(result['selected_units'], ['python-repo'])

    def test_CQ_T13_embedded_document_and_build_data(self):
        self.write('data/help.md', 'changed'); self.commit()
        self.assertEqual(self.run_plan()['selected_units'], ['rust-repo'])
        self.base = self.git('rev-parse', 'HEAD')
        self.write('build.rs', 'fn main() {}'); self.base = self.commit()
        self.write('web/data.json', '{}'); self.commit()
        with self.assertRaisesRegex(ValueError, 'unregistered input'): self.run_plan()

    def test_possible_rust_consumption_does_not_register_unknown_paths(self):
        self.write('build.rs', 'fn main() {}')
        self.write('web/app.js', 'import data from "./data.json";')
        self.base = self.commit()
        for path in ('new.config', 'web/data.json'):
            with self.subTest(path=path):
                self.base = self.git('rev-parse', 'HEAD')
                self.write(path, '{}'); self.commit()
                with self.assertRaisesRegex(ValueError, 'unregistered input'): self.run_plan()

    def test_CQ_T13_build_script_text_and_unknown_inputs(self):
        self.write('build.rs', 'fn main() { std::fs::read_to_string("docs/generated.txt").unwrap(); }')
        self.write('docs/generated.txt', 'before'); self.base = self.commit()
        for path in ('docs/generated.txt', 'docs/guide.md', 'docs/input.rst', 'docs/input.adoc', 'tools/input.py', 'tools/input.sh'):
            with self.subTest(path=path):
                self.base = self.git('rev-parse', 'HEAD')
                self.write(path, 'changed'); self.commit()
                self.assertIn('rust-repo', self.run_plan()['selected_units'])

    def test_CQ_T13_deleted_build_script_old_side_consumer(self):
        self.write('build.rs', 'fn main() { std::fs::read_to_string("docs/guide.md").unwrap(); }')
        self.base = self.commit()
        (self.root / 'build.rs').unlink()
        self.write('docs/guide.md', 'changed'); self.commit()
        self.assertIn('embedded or possible build input: docs/guide.md', self.run_plan()['reasons']['rust-repo'])

    def test_CQ_T05_workflow_shell_boundary_and_independent_shell(self):
        self.write('scripts/independent.sh', 'echo standalone'); self.commit()
        self.assertEqual(self.run_plan()['selected_units'], [])
        self.write('.github/workflows/test.yml', 'jobs:\n  check:\n    steps:\n      - run: ./scripts/check.sh\n')
        self.write('scripts/check.sh', 'echo before'); self.base = self.commit()
        self.write('scripts/check.sh', 'echo after'); self.commit()
        self.assertEqual(self.run_plan()['selected_units'], ['actions-repo'])

    def test_CQ_T05_unknown_action_shell_linkage_old_side(self):
        self.write('local/action.yml', 'runs:\n  using: composite\n  steps:\n    - shell: bash\n      run: $SCRIPT_PATH\n')
        self.write('scripts/check.sh', 'echo before'); self.base = self.commit()
        (self.root / 'local/action.yml').unlink()
        self.write('scripts/check.sh', 'echo after'); self.commit()
        self.assertIn('workflow or possible action input: scripts/check.sh', self.run_plan()['reasons']['actions-repo'])

    def test_CQ_T14_vendor_and_exclusions(self):
        self.write('third_party/a.rs'); self.write('target/out.rs'); self.commit()
        self.assertEqual(self.run_plan()['selected_units'], [])
        self.base = self.git('rev-parse', 'HEAD')
        self.write('vendor-patched/a.rs'); self.commit()
        self.assertEqual(self.run_plan()['selected_units'], ['rust-repo'])

    def test_CQ_T15_T37_modes_profiles_and_slots(self):
        self.write('a.py'); self.commit()
        self.assertEqual(self.run_plan(mode='off')['status'], 'disabled')
        self.assertEqual(self.run_plan(mode='baseline')['status'], 'disabled')
        result = self.run_plan(profile='extended', max_slots=1, event='schedule')
        row = result['matrix']['include'][0]
        self.assertEqual(row['category'], 'oasis7/python-repo/extended')
        self.assertEqual(row['queries'], 'security-extended')
        self.assertEqual(row['slot'], 0)
        self.assertEqual(len(self.run_plan(event='schedule', mode='baseline', full=True)['selected_units']), 4)

    def test_unknown_and_symlink_fail_closed(self):
        self.write('new.config'); self.commit()
        with self.assertRaisesRegex(ValueError, 'unregistered input'): self.run_plan()
        self.base = self.git('rev-parse', 'HEAD')
        (self.root / 'link.py').symlink_to('/outside'); self.commit()
        with self.assertRaisesRegex(ValueError, 'symbolic link'): self.run_plan()

    def test_maintenance_scope_keeps_full_candidates_and_batch_gates(self):
        units = [u for u, _ in planner.UNITS]
        for scope, expected in [('all', units), ('non-rust', units[:-1]), ('rust', units[-1:])]:
            with self.subTest(scope=scope):
                result = self.run_plan(event='schedule', full=True, maintenance_scope=scope)
                self.assertEqual(result['candidate_units'], units)
                self.assertEqual(result['selected_units'], expected)
                self.assertEqual(result['maintenance_scope'], scope)
                for unit in set(units) - set(expected):
                    self.assertEqual(result['not_selected_reasons'][unit], 'maintenance_scope')
        result = self.run_plan(event='schedule', full=True, maintenance_scope='rust',
                               batch_modes='{"python-repo/default":"observe"}')
        self.assertEqual(result['status'], 'disabled')
        self.assertEqual(result['not_selected_reasons']['rust-repo'], 'batch_disabled')

    def test_rust_budget_is_only_default_maintenance(self):
        for event, profile, expected in [('pull_request', 'default', 45),
                ('schedule', 'default', 120), ('workflow_dispatch', 'default', 120),
                ('schedule', 'extended', 45)]:
            with self.subTest(event=event, profile=profile):
                result = self.run_plan(event=event, profile=profile, full=True)
                rows = {row['unit']: row for row in result['matrix']['include']}
                self.assertEqual(rows['rust-repo']['timeout_minutes'], expected)
                self.assertEqual(rows['python-repo']['timeout_minutes'], 12)
        result = self.run_plan(full=True, batch_modes='{"rust-repo/default":"baseline"}')
        self.assertEqual(result['selected_units'], [])

    def test_maintenance_scope_cannot_change_pr_coverage(self):
        for scope in ('rust', 'non-rust', 'invalid'):
            with self.subTest(scope=scope), self.assertRaisesRegex(ValueError, 'maintenance scope'):
                self.run_plan(full=True, maintenance_scope=scope)

    def test_batches_default_disabled_and_single_trial(self):
        self.write("tools/a.py"); self.commit()
        result = self.run_plan(batch_modes="{}")
        self.assertEqual(result["status"], "disabled")
        self.assertEqual(result["candidate_units"], ["python-repo"])
        self.assertEqual(result["not_selected_reasons"]["python-repo"], "batch_disabled")
        config = json.dumps({"python-repo/default": "baseline"})
        self.assertEqual(self.run_plan(batch_modes=config)["status"], "disabled")
        result = self.run_plan(batch_modes=config, mode="baseline", event="workflow_dispatch", full=True)
        self.assertEqual(result["selected_units"], ["python-repo"])
        self.assertEqual(result["batch_modes"], {"python-repo/default": "baseline"})
        self.assertNotIn("accepted", result)
        self.assertEqual(result["matrix"]["include"][0]["category"], "oasis7/python-repo/default")

    def test_cli_missing_batch_option_defaults_to_no_scans(self):
        self.write("tools/a.py"); head = self.commit()
        output = self.root / "plan-output.json"
        result = subprocess.run(['python3', str(HERE / 'codeql-plan.py'), '--repo-root', str(self.root),
            '--policy', str(HERE / 'codeql-policy.json'), '--base', self.base, '--head', head,
            '--output', str(output), '--mode', 'baseline', '--event', 'workflow_dispatch', '--full'],
            capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        value = json.loads(output.read_text())
        self.assertEqual(value['batch_modes'], {})
        self.assertEqual(value['status'], 'disabled')
        self.assertEqual(value['matrix']['include'], [])

    def test_batches_global_ceiling_profiles_and_config_routing(self):
        self.write("scripts/security/config.py"); self.commit()
        config = json.dumps({"python-repo/default": "observe", "rust-repo/default": "baseline", "python-repo/extended": "baseline"})
        result = self.run_plan(batch_modes=config)
        self.assertEqual(len(result["candidate_units"]), 4)
        self.assertEqual(result["selected_units"], ["python-repo"])
        self.assertEqual(result["not_selected_reasons"]["rust-repo"], "pr_baseline_only")
        self.assertEqual(self.run_plan(batch_modes=config, mode="off")["selected_units"], [])
        self.assertEqual(self.run_plan(batch_modes=config, mode="baseline")["selected_units"], [])
        result = self.run_plan(batch_modes=config, event="schedule", profile="extended", full=True)
        self.assertEqual(result["selected_units"], ["python-repo"])
        self.assertEqual(result["matrix"]["include"][0]["queries"], "security-extended")

    def test_batch_configuration_rejects_untrusted_shapes(self):
        for config in ("[]", "null", "{", "{\"python-repo/default\":\"observe\",\"python-repo/default\":\"baseline\"}",
                       json.dumps({"unknown/default": "baseline"}), json.dumps({"python-repo/default": True}),
                       json.dumps({"python-repo/extended": "observe"}), json.dumps({"python-repo/default": "off"})):
            with self.subTest(config=config), self.assertRaises(ValueError): self.run_plan(batch_modes=config)

    def test_dynamic_include_and_invalid_cli_configuration(self):
        self.write('src/lib.rs', 'include_bytes!(concat!(env!("OUT_DIR"), "/data"));')
        self.base = self.commit()
        self.write('docs/guide.md', 'possible input'); self.commit()
        self.assertEqual(self.run_plan()['selected_units'], ['rust-repo'])
        result = subprocess.run(['python3', str(HERE / 'codeql-plan.py'), '--mode', 'invalid'], capture_output=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b'invalid choice', result.stderr)

    def test_batched_blob_reads_and_identical_head_merge_base_deduplication(self):
        self.write('src/a.rs', 'const A: &str = include_str!("../data/a.md");\n')
        self.write('src/b.rs', 'const B: &[u8] = include_bytes!("../data/b.md");\n')
        self.write('data/a.md', 'v1')
        self.write('data/b.md', 'v1')
        self.base = self.commit()
        self.write('data/b.md', 'v2')
        self.commit()
        result = self.run_plan()
        self.assertEqual(result['selected_units'], ['rust-repo'])
        self.assertEqual(result['reasons']['rust-repo'], ['embedded or possible build input: data/b.md'])
        maintenance = self.run_plan(event='schedule', full=True)
        self.assertEqual(len(maintenance['selected_units']), 4)

    def test_hybrid_receipt_fixture_is_exact_and_preserves_other_consumers(self):
        root = 'crates/oasis7_agent_api/'
        path = root + 'src/test_data/starter_oc_receipts_v1.json'
        self.write(root + 'Cargo.toml', '[package]\nname="oasis7_agent_api"\nversion="0.1.0"\n')
        self.write(root + 'protocol_codegen/package.json', '{"name":"codegen"}\n')
        self.base = self.commit()
        self.write(path, '[]')
        self.commit()
        self.assertEqual(self.run_plan()['selected_units'], ['rust-repo'])
        self.write('scripts/reader.py', f'PATH = "{path}"\n')
        self.base = self.commit()
        self.write(path, '[{}]')
        self.commit()
        self.assertEqual(self.run_plan()['selected_units'], ['python-repo', 'rust-repo'])
        self.base = self.git('rev-parse', 'HEAD')
        (self.root / path).unlink()
        self.commit()
        self.assertEqual(self.run_plan()['selected_units'], ['python-repo', 'rust-repo'])
        self.base = self.git('rev-parse', 'HEAD')
        sibling = root + 'src/test_data/unregistered.json'
        self.write(sibling, '[]')
        self.commit()
        for full in (False, True):
            with self.assertRaisesRegex(ValueError, 'unregistered input: ' + re.escape(sibling)):
                self.run_plan(full=full)

    def test_hybrid_crate_root_fixtures_and_managed_assets_preserve_cross_language_and_fail_closed_boundaries(self):
        self.write('crates/oasis7_agent_api/Cargo.toml', '[package]\nname="oasis7_agent_api"\nversion="0.1.0"\n')
        self.write('crates/oasis7_agent_api/protocol_codegen/package.json', '{"name":"codegen"}\n')
        self.write('scripts/py_reader.py', 'CASE = "crates/oasis7_agent_api/src/world_action/test_data/case.cbor"\n')
        self.write('site/js_reader.ts', 'const snap = "fixtures/llm_baseline/state_01/snapshot.json";\n')
        self.base = self.commit()

        # 1) Hybrid crate fixture referenced by Python selects rust-repo + python-repo
        cbor = 'crates/oasis7_agent_api/src/world_action/test_data/case.cbor'
        self.write(cbor, 'cbor')
        self.commit()
        res_cbor = self.run_plan()
        self.assertEqual(res_cbor['selected_units'], ['python-repo', 'rust-repo'])

        # 2) Root fixtures/** referenced by TypeScript selects actions-repo + javascript-repo + rust-repo
        self.base = self.git('rev-parse', 'HEAD')
        snap = 'fixtures/llm_baseline/state_01/snapshot.json'
        self.write(snap, '{}')
        self.commit()
        res_snap = self.run_plan()
        self.assertEqual(res_snap['selected_units'], ['actions-repo', 'javascript-repo', 'rust-repo'])

        # 3) Managed static media, CSS, and .codex TOML
        self.base = self.git('rev-parse', 'HEAD')
        self.write('site/assets/images/og.png', 'png')
        self.commit()
        self.assertEqual(self.run_plan()['selected_units'], [])

        self.base = self.git('rev-parse', 'HEAD')
        self.write('site/assets/styles.css', 'body {}\n')
        self.commit()
        self.assertEqual(self.run_plan()['selected_units'], ['javascript-repo'])

        self.base = self.git('rev-parse', 'HEAD')
        self.write('.codex/agents/demo.toml', 'name = "demo"\n')
        self.commit()
        self.assertEqual(self.run_plan()['selected_units'], ['python-repo'])

        # 4) Unknown high-risk executable/suffix still fails closed
        self.base = self.git('rev-parse', 'HEAD')
        self.write('scripts/unknown.exe', 'mz')
        self.commit()
        with self.assertRaisesRegex(ValueError, 'unregistered input: scripts/unknown.exe'):
            self.run_plan()

    def test_manifest_bound_patched_vendor_metadata_vectors_and_managed_fixtures(self):
        self.base = self.git('rev-parse', 'HEAD')
        self.write(
            'Cargo.toml',
            '[workspace]\nmembers=[]\nexclude=["vendor/demo-crypto-0.2.0"]\n'
            '[patch.crates-io]\ndemo-crypto={path="vendor/demo-crypto-0.2.0"}\n',
        )
        self.write('vendor/demo-crypto-0.2.0/Cargo.toml', '[package]\nname="demo-crypto"\nversion="0.2.0"\n')
        self.write('vendor/demo-crypto-0.2.0/Cargo.toml.orig', '[package]\nname="demo-crypto"\n')
        self.write('vendor/demo-crypto-0.2.0/LICENSE-APACHE', 'Apache-2.0\n')
        self.write('vendor/demo-crypto-0.2.0/.gitignore', '/target\n')
        self.write('vendor/demo-crypto-0.2.0/upstream-source-sha256.json', '{}\n')
        self.write('vendor/demo-crypto-0.2.0/local-patch-sha256.json', '{}\n')
        self.write(
            'vendor/demo-crypto-0.2.0/tests/vectors.rs',
            'const VEC: &str = include_str!("vectors/known.txt");\n',
        )
        self.write('vendor/demo-crypto-0.2.0/tests/vectors/known.txt', 'vector-data\n')
        self.commit()
        added = self.run_plan()
        self.assertEqual(added['selected_units'], ['python-repo', 'rust-repo'])
        for meta in (
            'vendor/demo-crypto-0.2.0/Cargo.toml.orig',
            'vendor/demo-crypto-0.2.0/LICENSE-APACHE',
            'vendor/demo-crypto-0.2.0/.gitignore',
            'vendor/demo-crypto-0.2.0/tests/vectors/known.txt',
        ):
            self.assertIn(meta, added['reasons']['rust-repo'])
        for prov in (
            'vendor/demo-crypto-0.2.0/upstream-source-sha256.json',
            'vendor/demo-crypto-0.2.0/local-patch-sha256.json',
        ):
            self.assertIn(prov, added['reasons']['python-repo'])
            self.assertIn(prov, added['reasons']['rust-repo'])

        # Unembedded .txt (root or nested), LICENSE-* smuggling, extra .json, and unbound vendor/vendor-* stay fail-closed.
        bound_base = self.git('rev-parse', 'HEAD')
        for bad_path in (
            'vendor/demo-crypto-0.2.0/unreferenced.txt',
            'vendor/demo-crypto-0.2.0/tests/vectors/unreferenced.txt',
            'vendor/demo-crypto-0.2.0/LICENSE-evil.json',
            'vendor/demo-crypto-0.2.0/unknown.json',
            'vendor/demo-crypto-0.3.0/LICENSE',
            'vendor/demo-crypto-0.3.0/unreferenced.txt',
            'vendor/demo-crypto-0.3.0/README.md',
            'vendor-unbound-0.1.0/tests/vectors/unreferenced.txt',
            'LICENSE-evil.yaml',
            'scripts/LICENSE-evil.json',
            'crates/foo/LICENSE-blob.wasm',
            'evidence/unowned/LICENSE',
        ):
            with self.subTest(bad_path=bad_path):
                self.git('reset', '--hard', bound_base)
                self.base = bound_base
                self.write(bad_path, 'bad\n')
                self.commit()
                with self.assertRaisesRegex(ValueError, 'unregistered input: ' + re.escape(bad_path)):
                    self.run_plan()

        # Retiring a bound [patch] vendor crate from base preserves python-repo + rust-repo via base Cargo.toml.
        self.git('reset', '--hard', bound_base)
        self.base = bound_base
        self.write('Cargo.toml', '[workspace]\nmembers=[]\n')
        self.git('rm', '-rf', '-q', 'vendor/demo-crypto-0.2.0')
        self.commit()
        retired = self.run_plan()
        self.assertEqual(retired['selected_units'], ['python-repo', 'rust-repo'])

        # Managed first-party .gitignore / LICENSE-* and scripts/tests/fixtures/** route without prerequisite PRs,
        # and LICENSE-*.json inside structured fixture dirs never bypasses consumer routing.
        self.base = self.git('rev-parse', 'HEAD')
        self.write('crates/oasis7_new_mod/.gitignore', '/dist\n')
        self.write('crates/oasis7_new_mod/LICENSE-MIT', 'MIT\n')
        self.write('crates/oasis7_new_mod/LICENSE-Apache-2.0.txt', 'Apache-2.0\n')
        self.commit()
        self.assertEqual(self.run_plan()['selected_units'], [])

        self.write('scripts/js_probe.cjs', 'const f = "LICENSE-case.json";\n')
        self.base = self.commit()
        self.write('scripts/tests/fixtures/relocated/LICENSE-case.json', '{"ok": true}\n')
        self.commit()
        self.assertEqual(self.run_plan()['selected_units'], ['actions-repo', 'python-repo', 'javascript-repo'])

    def test_ecs_bazel_inputs_route_all_consumers_and_reject_unknown_rules(self):
        prefix = 'scripts/governance/bazel/'
        names = ('.bazelversion', 'BUILD.bazel', 'MODULE.bazel', 'MODULE.bazel.lock', 'ecs.bzl', 'libsqlite3-sys.patch')
        for name in names:
            self.write(prefix + name)
        self.commit()
        result = self.run_plan()
        expected = {'actions-repo', 'python-repo', 'rust-repo'}
        self.assertEqual(set(result['selected_units']), expected)
        for unit in expected:
            self.assertEqual(set(result['reasons'][unit]), {prefix + name for name in names})
        self.base = self.git('rev-parse', 'HEAD')
        self.write(prefix + 'unreviewed.bzl')
        self.commit()
        with self.assertRaisesRegex(ValueError, 'unregistered input: .*unreviewed'):
            self.run_plan()

    def test_head_full_tree_has_zero_unregistered_inputs(self):
        repo_root = HERE.parent.parent
        policy = json.loads((HERE / 'codeql-policy.json').read_text())
        exclusions = tuple(policy['excluded_prefixes'])
        files, symlinks, blobs = planner.inventory(repo_root, 'HEAD', with_blobs=True)
        all_files = set(files)
        hybrid_crates = {
            pathlib.PurePosixPath(p).parts[1]
            for p in all_files
            if p.startswith('crates/') and len(pathlib.PurePosixPath(p).parts) >= 3
            and pathlib.PurePosixPath(p).name in ('package.json', 'wrangler.toml')
        }
        trees = [('HEAD', files, blobs)]
        cache = {}
        unregistered = []
        for path in files:
            if path in symlinks or path.startswith(exclusions):
                continue
            try:
                planner._classify_path(
                    repo_root, path, all_files, hybrid_crates, trees, exclusions,
                    set(), False, False, True, lambda u, r: None, lambda r: None,
                    cross_lang_cache=cache,
                )
            except ValueError as exc:
                unregistered.append(str(exc))
        self.assertEqual(unregistered, [])


if __name__ == '__main__': unittest.main()
