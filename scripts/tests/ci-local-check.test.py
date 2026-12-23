#!/usr/bin/env python3
"""Local entry orchestration faults and immutable Git-input regressions.

Small fixture checkers below exercise orchestration, not product acceptance.
Real repository baseline consumers are additionally run through the public CLI.
"""
import contextlib
import io
import importlib.util
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock
from types import SimpleNamespace

HERE = Path(__file__).resolve().parents[1]


def module(name):
    spec = importlib.util.spec_from_file_location(name.replace('-', '_'), HERE / (name + '.py'))
    value = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(value)
    return value


# Give check-local.py the sibling imports it has when invoked directly.
with mock.patch.object(sys, 'path', [str(HERE), *sys.path]):
    entry = module('check-local')
inputs = module('ci-local-input')
command = module('ci-local-check-command')


class GitFixture(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls._base_template_dir = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls._base_template_dir.cleanup)
        trepo = Path(cls._base_template_dir.name) / 'repo'
        trepo.mkdir()
        def tgit(*args):
            return subprocess.check_output(['git', '-C', str(trepo), *args],
                                           env=inputs.environment(), stderr=subprocess.PIPE).decode().strip()
        tgit('init', '-q')
        tgit('config', 'user.name', 'Local Check Test')
        tgit('config', 'user.email', 'local@example.invalid')
        for rel, content in (
            ('.gitignore', 'target/\noutput/\nignored.txt\ncrates/sample/src/hidden.rs\n'),
            ('README.md', '# fixture\n'),
            ('Cargo.toml', '[workspace]\nmembers=["crates/sample"]\nresolver="2"\n'),
            ('crates/sample/Cargo.toml', '[package]\nname="oasis7_consensus"\nversion="0.1.0"\nedition="2021"\n'),
            ('crates/sample/src/lib.rs', 'pub fn value() -> usize { 1 }\n'),
        ):
            target = trepo / rel
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(content)
        tgit('add', '.')
        tgit('commit', '-qm', 'fixture')
        cls._template_base_sha = tgit('rev-parse', 'HEAD')
        tgit('update-ref', 'refs/remotes/origin/main', cls._template_base_sha)
        cls._template_repo = trepo

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name) / 'repo'
        shutil.copytree(self._template_repo, self.root)
        self.reports = Path(self.temp.name) / 'reports'
        self.base = self._template_base_sha
        self._index_refreshed = False

    def git(self, *args, env=None):
        return subprocess.check_output(['git', '-C', str(self.root), *args],
                                       env=env or inputs.environment(), stderr=subprocess.PIPE).decode().strip()

    def write(self, path, content, executable=False):
        target = self.root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content)
        if executable:
            target.chmod(0o755)
        return target

    def commit(self):
        self.git('add', '.')
        self.git('commit', '-qm', 'fixture')
        self._index_refreshed = True
        return self.git('rev-parse', 'HEAD')

    def state(self):
        if not self._index_refreshed:
            self.git('update-index', '-q', '--refresh')
            self._index_refreshed = True
        return (self.git('rev-parse', 'HEAD'), (self.root / '.git/index').read_bytes(),
                self.git('show-ref'), {path.relative_to(self.root).as_posix(): path.read_bytes()
                                      for path in self.root.rglob('*') if path.is_file()
                                      and '.git' not in path.relative_to(self.root).parts})

    def install_policy(self, real=False, groups=('baseline',)):
        for name in ('ci-required-scope.json', 'ci-ordinary-harness-costs.json', 'ci-formal-process-suites.json'):
            self.write('scripts/' + name, (HERE / name).read_text() if real else json.dumps({'groups': list(groups)}))
        if real:
            if (HERE / 'plan-rust-required-scope.py').is_file():
                self.write('scripts/plan-rust-required-scope.py', (HERE / 'plan-rust-required-scope.py').read_text())
            else:
                repo_root = HERE.parent
                self.write('ci/policy.toml', (repo_root / 'ci/policy.toml').read_text(encoding='utf-8'))
                if (HERE / 'cargo-dev-architecture.json').is_file():
                    self.write('scripts/cargo-dev-architecture.json', (HERE / 'cargo-dev-architecture.json').read_text(encoding='utf-8'))
                for bf in sorted((repo_root / 'third_party/oasis7-ci').rglob('*')):
                    if bf.is_file():
                        self.write('third_party/oasis7-ci/' + bf.relative_to(repo_root / 'third_party/oasis7-ci').as_posix(), bf.read_text(encoding='utf-8'))
                for sub in ('ci_admission', 'ci_launcher', 'ci_replay', 'ci_baseline'):
                    for gf in sorted((HERE / 'governance' / sub).rglob('*')):
                        if gf.is_file() and '__pycache__' not in gf.parts and not gf.name.endswith('.pyc') and not gf.name.startswith('test_'):
                            self.write('scripts/' + gf.relative_to(HERE).as_posix(), gf.read_text(encoding='utf-8'))
            if (HERE / 'run-ci-authority-python.py').is_file():
                self.write('scripts/run-ci-authority-python.py', (HERE / 'run-ci-authority-python.py').read_text())
            if (HERE / 'ci_engine').is_dir():
                for ef in sorted((HERE / 'ci_engine').rglob('*.py')):
                    self.write('scripts/' + ef.relative_to(HERE).as_posix(), ef.read_text())
        else:
            self.write('scripts/plan-rust-required-scope.py',
                       'import json, pathlib, sys\n'
                       f'plan = {dict(groups=list(groups), reasons=["fixture policy"], scope="targeted")!r}\n'
                       'pathlib.Path(sys.argv[sys.argv.index("--output") + 1]).write_text(json.dumps(plan))\n'
                       'print(json.dumps(plan))\n')
        self.base = self.commit()
        self.git('update-ref', 'refs/remotes/origin/main', self.base)


class InputCapture(GitFixture):
    def test_inactive_missing_fixture_is_versioned_as_absent_until_it_appears(self):
        self.write('crates/sample/src/lib.rs',
                   '#[cfg(feature="optional")] const DATA: &str = include_str!("../../../ignored.txt");\n')
        snapshot = inputs.capture(self.root, self.base)
        extra = inputs.referenced_inputs(self.root, snapshot, HERE / 'plan-rust-required-scope.py')
        self.assertIn('ignored.txt', extra)
        before = inputs.capture(self.root, self.base, extra)
        self.assertIn('ignored.txt', before['summary']['absent_referenced_paths'])
        self.assertNotIn('ignored.txt', before['files'])
        self.write('ignored.txt', 'generated during run\n')
        after = inputs.capture(self.root, self.base, extra)
        self.assertNotEqual(before['summary'], after['summary'])
        self.assertNotIn('ignored.txt', after['summary']['absent_referenced_paths'])

    def test_custom_ignored_cargo_target_build_and_modules_are_in_read_set(self):
        with (self.root / '.gitignore').open('a') as stream:
            stream.write('crates/sample/private/\ncrates/sample/builders/\n')
        self.write('crates/sample/Cargo.toml', '[package]\nname="oasis7_consensus"\nversion="0.1.0"\n'
                   'build="builders/custom.rs"\n[lib]\npath="private/lib.rs"\n')
        expected = {'crates/sample/private/lib.rs', 'crates/sample/private/child.rs',
                    'crates/sample/builders/custom.rs'}
        for path in expected:
            self.write(path, 'fn main() {}\n')
        snapshot = inputs.capture(self.root, self.base)
        self.assertEqual(inputs.referenced_inputs(self.root, snapshot, HERE / 'plan-rust-required-scope.py'), expected)

    def test_non_path_multiline_or_overlong_rust_literals_do_not_crash_referenced_inputs(self):
        overlong_snippet = 'a' * 270 + '//1_000_000\nline2'
        self.write('crates/sample/src/lib.rs', f'pub fn code() -> &\'static str {{ r#"{overlong_snippet}"# }}\n')
        snapshot = inputs.capture(self.root, self.base)
        self.assertEqual(inputs.referenced_inputs(self.root, snapshot, HERE / 'plan-rust-required-scope.py'), set())
        overlong_required = 'b' * 270 + '.rs'
        self.write('crates/sample/src/lib.rs', f'#[path = "{overlong_required}"]\nmod broken;\n')
        snapshot = inputs.capture(self.root, self.base)
        with self.assertRaises(inputs.Blocked):
            inputs.referenced_inputs(self.root, snapshot, HERE / 'plan-rust-required-scope.py')

    def test_ignored_directory_symlink_cannot_hide_baseline_input(self):
        outside = Path(self.temp.name) / 'foreign'
        outside.mkdir()
        (outside / 'SKILL.md').write_text('external input')
        (self.root / '.agents/skills').mkdir(parents=True)
        with (self.root / '.gitignore').open('a') as stream:
            stream.write('.agents/skills/foreign\n')
        os.symlink(outside, self.root / '.agents/skills/foreign')
        with self.assertRaisesRegex(inputs.Blocked, 'symlink directory'):
            inputs.capture(self.root, self.base)

    def test_filters_are_blocked_before_execution_and_eol_bytes_stay_dirty(self):
        marker = Path(self.temp.name) / 'filter-executed'
        self.git('config', 'filter.unsafe.clean', f'touch {marker}; cat')
        self.write('.gitattributes', '*.rs filter=unsafe\n')
        with self.assertRaisesRegex(inputs.Blocked, 'content transformation'):
            inputs.capture(self.root, self.base)
        self.assertFalse(marker.exists())
        self.write('.gitattributes', '*.rs text eol=lf\n')
        self.base = self.commit()
        source = self.root / 'crates/sample/src/lib.rs'
        source.write_bytes(b'pub fn value() -> usize { 1 }\r\n')
        self.assertEqual(self.git('diff', '--name-only'), '')
        snapshot = inputs.capture(self.root, self.base)
        self.assertTrue(snapshot['summary']['dirty'])
        self.assertIn(dict(origin='unstaged', status='M', path='crates/sample/src/lib.rs'),
                      snapshot['summary']['changes'])

    def test_private_trees_preserve_every_origin_and_do_not_write_user_git(self):
        self.write('README.md', '# committed\n')
        self.commit()
        self.write('README.md', '# staged\n')
        self.git('add', 'README.md')
        self.write('README.md', '# committed\n')
        self.write('doc/new name\n雪.md', '# new\n')
        self.git('mv', 'crates/sample/src/lib.rs', 'crates/sample/src/renamed.rs')
        original = self.state()
        objects = sorted(path.relative_to(self.root / '.git/objects').as_posix()
                         for path in (self.root / '.git/objects').rglob('*'))
        captured = inputs.capture(self.root, self.base)
        with tempfile.TemporaryDirectory() as directory:
            index, tree, env = inputs.private_trees(self.root, captured, Path(directory))
            self.assertEqual(self.git('show', index + ':README.md', env=env), '# staged')
            self.assertEqual(self.git('show', tree + ':README.md', env=env), '# committed')
            self.assertEqual(self.git('show', tree + ':doc/new name\n雪.md', env=env), '# new')
        origins = {item['origin'] for item in captured['summary']['changes']}
        self.assertEqual(origins, {'committed', 'staged', 'unstaged', 'untracked'})
        renamed = [item for item in captured['summary']['changes'] if item['status'].startswith('R')]
        self.assertEqual(renamed[0]['old_path'], 'crates/sample/src/lib.rs')
        self.assertEqual(self.state(), original)
        self.assertEqual(objects, sorted(path.relative_to(self.root / '.git/objects').as_posix()
                                        for path in (self.root / '.git/objects').rglob('*')))

    def test_ignored_rust_modules_and_literal_inputs_are_captured(self):
        self.write('crates/sample/src/lib.rs', 'mod hidden;\n#[path="other.rs"] mod other;\n'
                   'const DATA: &str = include_str!("../../../ignored.txt");\n')
        self.write('crates/sample/src/hidden.rs', 'pub fn hidden() {}\n')
        self.write('crates/sample/src/other.rs', 'pub fn other() {}\n')
        self.write('ignored.txt', 'input\n')
        snapshot = inputs.capture(self.root, self.base)
        extra = inputs.referenced_inputs(self.root, snapshot, HERE / 'plan-rust-required-scope.py')
        self.assertEqual(extra, {'ignored.txt', 'crates/sample/src/hidden.rs'})
        expanded = inputs.capture(self.root, self.base, extra)
        self.assertIn('crates/sample/src/hidden.rs', expanded['files'])
        self.assertIn('ignored.txt', expanded['files'])
        self.write('ignored.txt', 'changed\n')
        self.assertNotEqual(inputs.capture(self.root, self.base, extra)['summary'], expanded['summary'])

    def test_symlink_unreadable_and_external_dependency_block(self):
        if os.name == 'posix':
            os.symlink('ignored.txt', self.root / 'link')
            with self.assertRaisesRegex(inputs.Blocked, 'symlink'):
                inputs.capture(self.root, self.base)
            (self.root / 'link').unlink()
            path = self.write('unreadable', 'input')
            path.chmod(0)
            with self.assertRaisesRegex(inputs.Blocked, 'unreadable'):
                inputs.capture(self.root, self.base)
            path.chmod(0o600)
            path.unlink()
        self.write('crates/sample/Cargo.toml', '[package]\nname="oasis7_consensus"\nversion="0.1.0"\n'
                   '[dependencies]\nexternal={path="../../../../external"}\n')
        with self.assertRaisesRegex(inputs.Blocked, 'external referenced'):
            inputs.referenced_inputs(self.root, inputs.capture(self.root, self.base), HERE / 'plan-rust-required-scope.py')

    def test_index_change_during_capture_is_rejected(self):
        original = inputs.file_bytes
        edited = False
        def edit_index(root, path):
            nonlocal edited
            if not edited:
                edited = True
                self.write('README.md', 'new staged\n')
                self.git('add', 'README.md')
            return original(root, path)
        with mock.patch.object(inputs, 'file_bytes', edit_index):
            with self.assertRaisesRegex(inputs.Blocked, 'changed while capturing'):
                inputs.capture(self.root, self.base)

    def test_real_trusted_planner_reads_dirty_tree_and_old_policy(self):
        self.install_policy(real=True)
        self.write('README.md', '# staged\n')
        self.git('add', 'README.md')
        self.write('README.md', '# fixture\n')
        self.write('doc/new.md', '# new\n')
        result = subprocess.run([sys.executable, str(HERE / 'check-local.py'), '--profile', 'affected',
                                 '--dry-run', '--format', 'json', '--output-dir', str(self.reports)],
                                cwd=self.root, capture_output=True, text=True, timeout=30)
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual(report['status'], 'planned')
        self.assertEqual(report['plan']['groups'], ['baseline', 'site_quality'])
        self.assertEqual(report['policy_sha'], self.base)
        self.assertEqual(report['plan']['source_sha'], self.base)
        local = report['plan']['local_inputs']
        self.assertNotEqual(local['index_tree'], local['worktree_tree'])
        self.assertEqual({item['origin'] for item in local['changes']}, {'staged', 'unstaged', 'untracked'})
        self.assertFalse(report['validated'])


class Evidence(unittest.TestCase):
    def test_focused_libtest_rejects_empty_wrong_skipped_failed_or_inconsistent_runs(self):
        selector = 'tests::module::'
        one = 'tests::module::first'
        two = 'tests::module::second'
        summary = 'test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 0.01s\n'
        valid = f'running 2 tests\ntest {one} ... ok\ntest {two} ... ok\n{summary}'
        self.assertEqual(command.verified_libtest_count(valid, selector, exact=False), 2)
        for output in (
            '', 'running 0 tests\n' + summary.replace('2 passed', '0 passed'),
            valid.replace(two, 'tests::other::second'), valid.replace(two, one),
            valid.replace(f'{two} ... ok', f'{two} ... ignored'),
            valid.replace(f'{two} ... ok', f'{two} ... FAILED'),
            valid.replace('0 ignored', '1 ignored'), valid.replace('2 passed', '1 passed'),
            valid.replace('running 2', 'running 3'), valid + valid,
            valid.replace(summary, ''), valid.replace('result: ok', 'result: FAILED'),
        ):
            with self.subTest(output=output):
                self.assertEqual(command.verified_libtest_count(output, selector, exact=False), 0)
        valid_exact = f'running 1 test\ntest {one} ... ok\n' + summary.replace('2 passed', '1 passed')
        self.assertEqual(command.verified_libtest_count(valid_exact, one, exact=True), 1)
        self.assertEqual(command.verified_libtest_count(valid_exact, two, exact=True), 0)
        self.assertEqual(command.verified_libtest_count(valid, one, exact=True), 0)

    def test_main_token_drives_each_runtime_target_and_propagates_selector_failure(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            record = root / 'cargo.jsonl'
            cargo = root / 'cargo'
            cargo.write_text(f'#!{sys.executable}\n' + """
import json, os, sys
from pathlib import Path
args = sys.argv[1:]
with Path(os.environ['CARGO_FIXTURE_RECORD']).open('a') as record:
    record.write(json.dumps(args) + '\\n')
if 'CARGO_FIXTURE_JOBS_RECORD' in os.environ:
    with Path(os.environ['CARGO_FIXTURE_JOBS_RECORD']).open('a') as jobs_rec:
        jobs_rec.write(json.dumps(os.environ.get('CARGO_BUILD_JOBS')) + '\\n')
assert args[:5] == ['test', '-p', 'oasis7_runtime', '--lib', '--features']
assert args[7:] == ['--', '--format', 'pretty', '--color', 'never']
failed_selector = 'tests::reward_asset_settlement_action::'
failed = args[6] == failed_selector
mode = os.environ['CARGO_FIXTURE_MODE']
if failed and mode == 'failed':
    sys.exit(7)
count = 0 if failed and mode == 'zero' else 1
print(f'running {count} test' + ('s' if count != 1 else ''))
if count:
    print(f'test {args[6]}fixture ... ok')
print(f'test result: ok. {count} passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 0.01s')
""")
            cargo.chmod(0o755)
            env = dict(os.environ, PATH=f"{root}{os.pathsep}{os.environ['PATH']}",
                       OASIS7_FORCE_RAW_CARGO='1', CARGO_FIXTURE_RECORD=str(record))
            required = [
                ('test_tier_full', 'tests::main_token::'),
                ('test_tier_full', 'tests::reward_asset_settlement_action::'),
            ]
            for tier, expected in (
                ('required', required),
                ('full', required + [
                    ('test_tier_full', 'tests::reward_asset::'),
                ]),
            ):
                record.write_text('')
                result = subprocess.run(['bash', str(HERE / 'main-token-regression.sh'), tier],
                                        env=dict(env, CARGO_FIXTURE_MODE='valid'), capture_output=True, text=True)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual([tuple(json.loads(line)[5:7]) for line in record.read_text().splitlines()], expected)
            for mode, code in [('zero', 1), ('failed', 7)]:
                record.write_text('')
                result = subprocess.run(['bash', str(HERE / 'main-token-regression.sh'), 'full'],
                                        env=dict(env, CARGO_FIXTURE_MODE=mode), capture_output=True, text=True)
                self.assertEqual(result.returncode, code, result.stderr)
                self.assertEqual([tuple(json.loads(line)[5:7]) for line in record.read_text().splitlines()], required)

            record.write_text('')
            result = subprocess.run(['bash', str(HERE / 'main-token-regression.sh'), 'invalid'],
                                    env=dict(env, CARGO_FIXTURE_MODE='valid'), capture_output=True, text=True)
            self.assertEqual(result.returncode, 1, result.stderr)
            self.assertIn('Usage:', result.stdout)
            self.assertEqual(record.read_text(), '')

            jobs_record = root / 'jobs.jsonl'
            base_jobs_env = {k: v for k, v in env.items() if k != 'CARGO_BUILD_JOBS'}
            base_jobs_env['CARGO_FIXTURE_JOBS_RECORD'] = str(jobs_record)
            base_jobs_env['CARGO_FIXTURE_MODE'] = 'valid'
            for gha, job, tier, expected_jobs in (
                ('true', 'full-regression', 'full', '1'),
                ('true', 'candidate-full-regression', 'full', '1'),
                ('true', 'full-regression', 'required', None),
                ('true', 'oasis7-required', 'full', None),
                ('', 'full-regression', 'full', None),
            ):
                record.write_text('')
                jobs_record.write_text('')
                res = subprocess.run(
                    ['bash', str(HERE / 'main-token-regression.sh'), tier],
                    env=dict(base_jobs_env, GITHUB_ACTIONS=gha, GITHUB_JOB=job),
                    capture_output=True, text=True,
                )
                self.assertEqual(res.returncode, 0, res.stderr)
                self.assertEqual(
                    {json.loads(line) for line in jobs_record.read_text().splitlines()},
                    {expected_jobs},
                )

    def test_module_release_dry_run_shows_chain_and_runtime_targets_without_cargo(self):
        bash_version = subprocess.check_output(['bash', '-c', 'echo "${BASH_VERSINFO[0]}"'], text=True)
        if int(bash_version) < 4:
            self.skipTest('module-release acceptance requires Bash 4+')
        with tempfile.TemporaryDirectory() as temporary:
            result = subprocess.run(['bash', str(HERE / 'module-release-node-acceptance.sh'),
                                     '--include-full', '--dry-run', '--out-dir', temporary],
                                    capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            report_path, = Path(temporary).glob('*/summary.json')
            report = json.loads(report_path.read_text())
            self.assertTrue(report['dry_run'])
            commands = {step['name']: step['command'] for step in report['steps']}
            self.assertIn('cargo test -p oasis7_chain_runtime --lib', commands['required_submit_api'])
            self.assertIn('module_release_attestation_submit_api::tests::', commands['required_submit_api'])
            self.assertIn('cargo test -p oasis7_chain_runtime --lib', commands['required_release_policy'])
            for name in ('required_attestation', 'required_threshold', 'required_receipt_evidence'):
                self.assertIn('cargo test -p oasis7_runtime --lib --features test_tier_required', commands[name])
            for name in ('required_threshold', 'required_receipt_evidence'):
                self.assertIn('--exact', commands[name])
            self.assertIn('test_tier_full\\,wasmtime tests::power_bootstrap_release_manifest_full::',
                          commands['full_manifest_faults'])

    def test_structured_completion_rejects_boolean_counts_and_truthy_flags(self):
        argv = ['python3', 'scripts/ci-python-control-contracts.py', 'local-contract']
        valid = dict(expected_count=2, passed=True, count_ok=True)
        for field, value in [('expected_count', True), ('expected_count', 0),
                             ('passed', 1), ('passed', 'true'), ('count_ok', 1), ('count_ok', 'yes')]:
            with self.subTest(field=field, value=value):
                report = command.evidence(argv, json.dumps(dict(valid, **{field: value})), 0,
                                          'doc_checker_contracts')
                self.assertEqual(report['status'], 'incomplete')
        self.assertEqual(command.evidence(argv, json.dumps(valid), 7, 'doc_checker_contracts')['status'], 'failed')

    def test_engineering_cases_are_tool_evidence_and_missing_summary_is_incomplete(self):
        for group in entry.ENGINEERING_CHECKS:
            report = command.evidence(['python3', 'scripts/checker.test.py'], 'Ran 2 tests in 0.1s\nOK\n', 0, group)
            self.assertEqual((report['tests_executed'], report['business_tests_executed']), (2, 0))
            self.assertEqual(command.evidence(['python3', 'scripts/checker.test.py'], 'OK', 0, group)['status'],
                             'incomplete')


    def test_viewer_tap_flat_requires_the_complete_unique_plan_before_other_summaries(self):
        argv = ['npm', '--prefix', 'crates/oasis7_viewer', 'run', 'test:ui', '--', '--reporter=tap-flat']
        valid = 'TAP version 13\n1..2\nok 1 first\nok 2 second\n'
        self.assertEqual(command.evidence(argv, valid, 0, 'viewer_js_required')['tests_executed'], 2)
        invalid = ['', 'TAP version 13\n1..0\n', 'TAP version 13\n1..2\nok 1 first\n',
                   valid.replace('ok 2', 'ok 1'), valid.replace('ok 2', 'ok 3'),
                   valid + '1..2\n', valid + 'Bail out! broken runner\n',
                   valid.replace('1..2', '1..2 # SKIP whole suite'),
                   valid.replace('1..2', '1..2 # TODO pending'),
                   valid.replace('second', 'second # SKIP unavailable'),
                   valid.replace('second', 'second # TODO pending'), valid.replace('ok 2', 'not ok 2')]
        for output in invalid:
            with self.subTest(output=output):
                for decoy in ['', '{"expected_count":2,"count_ok":true,"passed":true}\n# tests 2\n# pass 2\n']:
                    self.assertEqual(command.evidence(argv, output + decoy, 0, 'viewer_js_required')['status'], 'incomplete')
        self.assertEqual(command.evidence(argv, valid, 17, 'viewer_js_required')['status'], 'failed')
        self.assertEqual(command.evidence(argv[:-2], '', 0, 'viewer_js_required')['status'], 'incomplete')

    def test_viewer_frontend_and_browser_require_their_actual_execution_evidence(self):
        frontend = ['npm', '--prefix', 'crates/oasis7_viewer', 'run', 'test:frontend-structure']
        browser = ['node', 'crates/oasis7_viewer/scripts/browser-functional-regression.mjs', '--skip-build']
        structured = '{"expected_count":26,"count_ok":true,"passed":true}\n'
        node = '# tests 2\n# pass 2\n'
        self.assertEqual(command.evidence(frontend, node, 0, 'viewer_js_required')['status'], 'passed')
        self.assertEqual(command.evidence(frontend, structured, 0, 'viewer_js_required')['status'], 'incomplete')
        self.assertEqual(command.evidence(frontend, '# tests 0\n# pass 0\n', 0, 'viewer_js_required')['status'], 'incomplete')
        self.assertEqual(command.evidence(browser, node, 0, 'viewer_js_required')['status'], 'incomplete')
        self.assertEqual(command.evidence(browser, structured, 0, 'viewer_js_required')['tests_executed'], 26)
        for invalid in [structured.replace('26', 'true'), structured.replace('true', '"true"'),
                        structured.replace('26', '7')]:
            self.assertEqual(command.evidence(browser, invalid, 0, 'viewer_js_required')['status'], 'incomplete')
        browser_fast = [
            *browser,
            '--cases', command.REQUIRED_VIEWER_BFR_CASES_CSV,
            '--viewports', command.REQUIRED_VIEWER_BFR_VIEWPORTS_CSV,
        ]
        structured_fast = '{"expected_count":7,"count_ok":true,"passed":true}\n'
        self.assertEqual(command.evidence(browser_fast, structured_fast, 0, 'viewer_js_required')['tests_executed'], 7)
        self.assertEqual(command.evidence(browser_fast, structured, 0, 'viewer_js_required')['status'], 'incomplete')
        self.assertEqual(
            command.evidence([*browser, '--cases', 'p01-loading'], '{"expected_count":1,"count_ok":true,"passed":true}\n', 0, 'viewer_js_required')['status'],
            'incomplete',
        )

    def test_command_summary_preserves_flat_tap_and_rejects_fixture_environment_leaks(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            log = root / 'output.log'
            log.write_text('unrelated output\nTAP version 13\n1..2\nok 1 yes\nnot ok 2 no # SKIP\nBail out!\n')
            self.assertEqual(command.summaries(log), log.read_text().replace('unrelated output\n', ''))
            fixture = root / 'environment.test.py'
            fixture.write_text('import os,unittest\nclass Fixture(unittest.TestCase):\n'
                               ' def test_environment(self):\n'
                               '  self.assertFalse(any(k.startswith(("OASIS7_LOCAL_CHECK","AGENT_BROWSER_")) for k in os.environ))\n'
                               '  os.environ["OASIS7_LOCAL_CHECK"]="1"\n'
                               '  self.assertEqual(os.environ["OASIS7_LOCAL_CHECK"],"1")\n'
                               'unittest.main()\n')
            env = dict(os.environ, OASIS7_LOCAL_CHECK='1', OASIS7_LOCAL_CHECK_GROUP='viewer_js_required',
                       OASIS7_LOCAL_CHECK_RUN_DIR=str(root), AGENT_BROWSER_SESSION='foreign-session')
            completed = subprocess.run([sys.executable, str(HERE / 'ci-local-check-command.py'), '--',
                                        sys.executable, str(fixture)], env=env, capture_output=True, text=True)
            self.assertEqual(completed.returncode, 0, completed.stdout + completed.stderr)
            record, = [json.loads(path.read_text()) for path in (root / 'commands').glob('*.json')]
            self.assertEqual((record['tests_executed'], record['business_tests_executed']), (1, 0))

    def test_counts_require_real_completion_and_reject_zero_skip_unknown(self):
        scenarios = [
            ('running 2 tests\ntest result: ok. 2 passed; 0 failed; 0 ignored;', 'passed', 2),
            ('running 2 tests\ntest result: ok. 1 passed; 0 failed; 1 ignored;', 'incomplete', 1),
            ('running 0 tests\ntest result: ok. 0 passed; 0 failed; 0 ignored;', 'incomplete', 0),
            ('running 2 tests\ntest result: ok. 1 passed; 0 failed; 0 ignored;', 'incomplete', 1),
            ('success without a summary', 'incomplete', None),
        ]
        for output, status, count in scenarios:
            with self.subTest(output=output):
                report = command.evidence(['cargo', 'test'], output, 0, 'consensus')
                self.assertEqual((report['status'], report['tests_executed']), (status, count))
        for output, status in [('Ran 2 tests in 0.001s\nOK\n', 'passed'),
                               ('Ran 2 tests in 0.001s\nOK (skipped=1)\n', 'incomplete'),
                               ('Ran 2 tests in 0.001s\n', 'incomplete')]:
            self.assertEqual(command.evidence(['python3', 'script.test.py'], output, 0, 'net')['status'], status)

    def test_baseline_and_shell_validators_never_invent_business_counts(self):
        report = command.evidence(['bash', 'script.test.sh'], 'validator OK', 0, 'rust_baseline')
        self.assertEqual(report['tests_executed'], 0)
        self.assertEqual(report['status'], 'passed')
        report = command.evidence(['bash', './scripts/lint-skills.sh'], 'Ran 13 tests in 0.3s\nOK\n', 0, 'baseline')
        self.assertEqual((report['tests_executed'], report['business_tests_executed']), (13, 0))

    def test_baseline_committed_whitespace_evidence_is_bound_to_the_driver_and_range(self):
        driver = Path('/repo/scripts/ci-tests.sh')
        base, head = 'a' * 40, 'b' * 40
        common = [['./scripts/' + name] for name in (
            'tests/unified-world-code-terminology-scan.test.sh', 'doc-governance-check.sh',
            'lint-skills.sh', 'check-windows-paths.sh', 'check-script-executable-bits.sh',
            'check-ci-scope-paths.py', 'tests/check-governance-hygiene.test.py',
            'validate-codex-agent-config.py',
        )]
        common += [['git', 'diff', '--check', '--no-ext-diff', '--no-textconv', '--cached'],
                   ['git', 'diff', '--check', '--no-ext-diff', '--no-textconv'],
                   ['python3', '-']]
        helper = str(driver.with_name('check-governance-hygiene-whitespace.py'))
        python = '/tools with spaces/bin/python42'
        for committed, valid in (
            (['git', 'diff', '--check', base, head], True),
            ([python, '-I', helper, base, head], True),
            (['/tools/bin/python3.13', '-I', helper, base, head], False),
            ([python, '-I', '/other/' + Path(helper).name, base, head], False),
            ([python, '-I', helper, head, base], False),
            ([python, helper, base, head], False),
        ):
            with self.subTest(command=committed):
                records = [{'argv': argv} for argv in [*common, committed]]
                self.assertEqual(entry.baseline_complete(records, base, head, driver, python), valid)


class Entry(GitFixture):
    def setUp(self):
        super().setUp()
        # Real driver + real subprocess/receipt supervision, small fake
        # checkers for deterministic orchestration and failure injection.
        self.write('scripts/ci-tests.sh', (HERE / 'ci-tests.sh').read_text(), True)
        checker = 'check-governance-hygiene-whitespace.py'
        self.write('scripts/' + checker, (HERE / checker).read_text())
        self.write('scripts/viewer-dependency-preflight.sh', (HERE / 'viewer-dependency-preflight.sh').read_text(), True)
        self.write('scripts/find-python-with-module.sh', f'#!/bin/sh\nprintf "%s\\n" "{sys.executable}"\n', True)
        for name in ('tests/unified-world-code-terminology-scan.test.sh', 'doc-governance-check.sh', 'lint-skills.sh',
                     'check-windows-paths.sh', 'check-script-executable-bits.sh'):
            self.write('scripts/' + name, '#!/bin/sh\necho fixture-check-completed\n', True)
        self.write('scripts/validate-codex-agent-config.py', 'assert 2 + 2 == 4\nprint("fixture checked")\n')
        self.write('scripts/check-ci-scope-paths.py', 'print("fixture checked")\n')
        self.write('scripts/tests/check-governance-hygiene.test.py', 'print("fixture checked")\n')
        self.install_policy()

    def invoke(self, *args, env=None, timeout=30):
        return subprocess.run([sys.executable, str(HERE / 'check-local.py'), '--format', 'json',
                               '--output-dir', str(self.reports), *args], cwd=self.root,
                              env=env, capture_output=True, text=True, timeout=timeout)

    def assert_result(self, process, status, code):
        self.assertEqual(process.returncode, code, process.stderr)
        report = json.loads(process.stdout)
        self.assertEqual(report['status'], status, report.get('reason'))
        self.assertEqual(report['validated'], status == 'passed')
        if report['logs'].get('report'):
            self.assertEqual(json.loads(Path(report['logs']['report']).read_bytes()), report)
        return report

    def test_quick_affected_and_formal_required_execute_same_driver(self):
        before = self.state()
        for args in (('--profile', 'quick'), ('--profile', 'affected'),
                     ('--profile', 'formal', '--tier', 'required')):
            with self.subTest(args=args):
                report = self.assert_result(self.invoke(*args), 'passed', 0)
                self.assertEqual(report['checks_expected'], 12)
                self.assertEqual(report['checks_executed'], 12)
                self.assertEqual(report['business_tests_executed'], 0)
                self.assertEqual(report['groups'][0]['name'], 'baseline')
                self.assertEqual(self.state(), before)

    def test_plan_reports_public_evidence_without_environment_values(self):
        sentinel = 'local-check-environment-value-must-stay-out-of-reports'
        env = dict(os.environ, LOCAL_ENTRY_FIXTURE_API_KEY=sentinel)
        for output_format in ('json', 'text'):
            with self.subTest(output_format=output_format):
                process = subprocess.run(
                    [sys.executable, str(HERE / 'check-local.py'), '--profile', 'affected',
                     '--dry-run', '--format', output_format, '--output-dir', str(self.reports)],
                    cwd=self.root, env=env, capture_output=True, text=True, timeout=30)
                self.assertEqual(process.returncode, 0, process.stderr)
                payload = (process.stdout if output_format == 'json'
                           else process.stdout.split('Full result:\n', 1)[1])
                report = json.loads(payload)
                self.assertEqual(report['status'], 'planned')
                self.assertFalse(report['validated'])
                self.assertEqual([group['name'] for group in report['groups']], ['baseline'])
                self.assertEqual(report['plan']['groups'], ['baseline'])
                self.assertEqual(report['selection_reasons'], ['fixture policy'])
                self.assertEqual(report['policy_sha'], self.base)
                self.assertEqual(json.loads(Path(report['logs']['report']).read_text()), report)
                self.assertNotIn(sentinel, process.stdout + process.stderr)
                for path in Path(report['logs']['directory']).rglob('*'):
                    if path.is_file():
                        self.assertNotIn(sentinel, path.read_text(), str(path))

    def test_arguments_and_formal_dirty_are_blocked(self):
        for args in ((), ('--profile', 'formal'), ('--profile', 'quick', '--tier', 'required'),
                     ('--profile', 'quick', '--timeout-seconds', 'nan'),
                     ('--profile', 'quick', '--base-ref', 'missing')):
            self.assert_result(self.invoke(*args), 'blocked', 2)
        self.write('README.md', '# changed\n')
        self.assert_result(self.invoke('--profile', 'formal', '--tier', 'required'), 'blocked', 2)

    def test_dirty_quick_and_dirty_unsupported_policy_are_distinct(self):
        self.write('README.md', '# changed\n')
        self.assert_result(self.invoke('--profile', 'quick'), 'passed', 0)
        report = self.assert_result(self.invoke('--profile', 'affected', '--dry-run'), 'blocked', 2)
        self.assertIn('snapshot capability', report['reason'])

    def test_old_policy_cannot_be_replaced_by_candidate_and_unknown_stays_blocked(self):
        self.write('scripts/plan-rust-required-scope.py', 'raise RuntimeError("candidate executed")\n')
        self.commit()
        report = self.assert_result(self.invoke('--profile', 'affected', '--dry-run'), 'planned', 0)
        self.assertEqual(report['plan']['reasons'], ['fixture policy'])
        self.assertEqual(report['policy_sha'], self.base)

    def test_incomplete_viewer_checkout_blocks_before_rust_input_discovery(self):
        # This minimal trusted planner can select groups but cannot discover
        # Rust references. Missing Viewer sources must block before that stage.
        for group in ('viewer_js_required', 'viewer_performance_report'):
            self.install_policy(groups=('baseline', group))
            before = self.state()
            report = self.assert_result(self.invoke('--profile', 'affected'), 'blocked', 2)
            self.assertIn('missing Viewer prerequisite source', report['reason'])
            self.assertEqual(report['checks_executed'], 0)
            self.assertEqual(report['groups'][1]['status'], 'blocked')
            self.assertEqual(self.state(), before)

    def test_selected_unsupported_group_and_full_block_before_any_driver(self):
        self.install_policy(groups=('baseline', 'command_center'))
        for args in (('--profile', 'affected'), ('--profile', 'formal', '--tier', 'full')):
            report = self.assert_result(self.invoke(*args), 'blocked', 2)
            self.assertEqual(report['checks_executed'], 0)
            self.assertEqual(report['groups'][1]['status'], 'blocked')

    def test_engineering_rust_prerequisites_block_before_running_any_group(self):
        available = shutil.which
        for group in ('cargo_tooling_contracts', 'compile_metrics'):
            result = dict(groups=[dict(name='baseline'), dict(name=group)], configuration={})
            with mock.patch.object(entry.shutil, 'which', side_effect=lambda name, **kw:
                                   None if name in ('cargo', 'rustc', 'rustup', 'zstdmt') else available(name, **kw)):
                with self.assertRaisesRegex(entry.Blocked, 'missing tool: cargo'):
                    entry.preflight(self.root, SimpleNamespace(tier='required', offline=True), result,
                                    entry.execution_environment())
            if group == 'compile_metrics':
                self.assertIn('missing tool: zstdmt', result['preconditions'])
        self.assertTrue(entry.RUST_GROUPS.isdisjoint(entry.ENGINEERING_CHECKS))

    def test_document_interpreter_is_checked_before_any_contract_command(self):
        python = self.write('not-ready-python', '#!/bin/sh\nexit 17\n', True)
        self.write('scripts/find-python-with-module.sh',
                   '#!/bin/sh\nprintf "%s\\n" "' + str(python) + '"\n', True)
        self.install_policy(groups=('doc_checker_contracts',))
        report = self.assert_result(self.invoke('--profile', 'affected'), 'blocked', 2)
        self.assertEqual(report['checks_executed'], 0)
        self.assertIn('one Python with tomllib and markdown_it', report['reason'])

    def test_compile_metrics_fixture_worktrees_never_register_in_the_callers_git(self):
        source = (HERE / 'tests/ci-compile-metrics-contract.test.sh').read_text()
        setup = source[source.index('fixture_git='):source.index('mutation_fake_bin=')]
        add = next(line for line in source.splitlines() if 'worktree add --detach "$mutation_worktree"' in line)
        remove = next(line for line in source.splitlines() if 'worktree remove --force "$mutation_worktree"' in line)
        before = self.git('worktree', 'list', '--porcelain')
        for interrupted in (False, True):
            output = Path(self.temp.name) / ('interrupted' if interrupted else 'normal')
            output.mkdir()
            shell = ('set -euo pipefail\nrepo_root="$1"; tmp_dir="$2"; expected_commit_oid="$3"\n'
                     'mutation_worktree="$tmp_dir/worktree"\n' + setup + '\n' + add + '\n'
                     + ('exit 19\n' if interrupted else remove + '\n'))
            process = subprocess.run(['bash', '-c', shell, 'metrics-fixture', str(self.root), str(output), self.base],
                                     cwd=self.root, text=True, capture_output=True)
            self.assertEqual(process.returncode, 19 if interrupted else 0, process.stderr)
            self.assertEqual(self.git('worktree', 'list', '--porcelain'), before)
            if interrupted:
                self.assertTrue((output / 'worktree/.git').is_file())
                self.assertIn(str(output / 'worktree-fixture.git'), (output / 'worktree/.git').read_text())

    def test_document_contract_group_requires_every_command_and_real_counts(self):
        document_python = subprocess.check_output(['bash', str(HERE / 'find-python-with-module.sh'),
                                                   'markdown_it'], text=True).strip()
        self.write('scripts/find-python-with-module.sh',
                   '#!/bin/sh\nprintf "%s\\n" "' + document_python + '"\n', True)
        for name in entry.ENGINEERING_CHECKS['doc_checker_contracts']:
            if name in ('tests/product-doc-governance-check.test.py', 'tests/product-doc-content-check.test.py',
                        'tests/system-design-traceability-check.test.py'):
                source = 'def main():\n    assert 2 + 2 == 4\n\nif __name__ == "__main__":\n    main()\n'
            elif name.endswith('.py'):
                source = ('import unittest\nclass Test(unittest.TestCase):\n'
                          '    def test_contract(self):\n        self.assertEqual(2 + 2, 4)\n'
                          'if __name__ == "__main__":\n    unittest.main()\n')
            else:
                source = ('#!/bin/sh\nset -eu\n'
                          'test -z "${OASIS7_LOCAL_CHECK:-}"\n'
                          'test -z "${OASIS7_LOCAL_CHECK_RUN_DIR:-}"\n'
                          'test -z "${OASIS7_PRODUCT_DOC_BASE:-}"\n'
                          'echo fixture contract passed\n')
            self.write('scripts/' + name, source, executable=True)
        self.install_policy(groups=('doc_checker_contracts',))
        before = self.state()
        report = self.assert_result(self.invoke('--profile', 'affected'), 'passed', 0)
        self.assertEqual((report['checks_expected'], report['checks_executed'], report['tests_executed'],
                          report['business_tests_executed']), (12, 12, 8, 0))
        self.assertEqual(report['configuration']['document_python'], str(Path(document_python).resolve()))
        self.assertEqual(self.state(), before)
        # One missing stage cannot turn a partial driver into a successful group.
        driver = self.root / 'scripts/ci-tests.sh'
        driver.write_text(driver.read_text().replace('  run bash ./scripts/tests/testing-manual-active-contract.test.sh\n', ''))
        self.commit()
        report = self.assert_result(self.invoke('--profile', 'affected'), 'incomplete', 1)
        self.assertIn('inventory', report['reason'])

    def test_failure_stops_later_commands(self):
        self.write('scripts/doc-governance-check.sh', '#!/bin/sh\nexit 19\n', True)
        report = self.assert_result(self.invoke('--profile', 'quick'), 'failed', 1)
        commands = report['groups'][0]['commands']
        self.assertEqual(len(commands), 2)
        self.assertEqual(commands[-1]['exit_code'], 19)

    def test_source_change_during_check_is_stale(self):
        self.write('scripts/doc-governance-check.sh', '#!/bin/sh\necho changed >> README.md\n', True)
        report = self.assert_result(self.invoke('--profile', 'quick'), 'stale_input', 2)
        self.assertIn('changed during', report['reason'])

    def test_timeout_and_cancel_kill_owned_descendants_only(self):
        marker = Path(self.temp.name) / 'child.pid'
        self.write('scripts/doc-governance-check.sh',
                   '#!/bin/sh\nsleep 60 &\necho "$!" > "$LOCAL_ENTRY_FIXTURE_MARKER"\nwait\n', True)
        env = dict(os.environ, LOCAL_ENTRY_FIXTURE_MARKER=str(marker))
        report = self.assert_result(self.invoke('--profile', 'quick', '--timeout-seconds', '1', env=env), 'failed', 1)
        self.assertTrue(report['groups'][0]['timeout'])
        self.assertEqual(report['groups'][0]['cleanup_result'], 'clean')
        marker.unlink(missing_ok=True)
        process = subprocess.Popen([sys.executable, str(HERE / 'check-local.py'), '--profile', 'quick',
                                    '--format', 'json', '--output-dir', str(self.reports)],
                                   cwd=self.root, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        try:
            deadline = time.monotonic() + 10
            while not marker.exists() and time.monotonic() < deadline:
                time.sleep(.02)
            self.assertTrue(marker.exists())
            process.send_signal(signal.SIGINT)
            stdout, stderr = process.communicate(timeout=15)
        finally:
            if process.poll() is None:
                process.kill()
                process.communicate()
        report = self.assert_result(subprocess.CompletedProcess(process.args, process.returncode, stdout, stderr), 'cancelled', 130)
        self.assertEqual(report['groups'][0]['cleanup_result'], 'clean')
        pid = int(marker.read_text())
        state = Path(f'/proc/{pid}/stat')
        self.assertTrue(not state.exists() or state.read_text().rsplit(')', 1)[1].split()[0] == 'Z')

    def test_report_parent_cannot_be_source_or_checker_read_tree(self):
        for path in (self.root, self.root / 'scripts/ignored-output'):
            with self.assertRaises(inputs.Blocked):
                # Entry's helper uses its own module instance of Blocked.
                try:
                    entry.report_directory(self.root, str(path))
                except entry.Blocked as error:
                    raise inputs.Blocked(str(error)) from error

    def test_report_write_failure_never_leaves_success_summary(self):
        real_write = Path.write_text
        def write(path, data, *args, **kwargs):
            if path.name == 'result.tmp':
                raise OSError('injected full report volume')
            return real_write(path, data, *args, **kwargs)
        previous = Path.cwd()
        output = io.StringIO()
        try:
            os.chdir(self.root)
            with mock.patch.object(Path, 'write_text', write), contextlib.redirect_stdout(output):
                code = entry.main(['--profile', 'quick', '--dry-run', '--format', 'json',
                                   '--output-dir', str(self.reports)])
        finally:
            os.chdir(previous)
        report = json.loads(output.getvalue())
        self.assertEqual((code, report['status'], report['validated']), (1, 'failed', False))
        self.assertIsNone(report['logs']['report'])
        self.assertFalse(list(self.reports.rglob('result.json')))

    def test_actual_cargo_target_is_resolved_before_any_build(self):
        bins = Path(self.temp.name) / 'bin'
        bins.mkdir()
        target = str(Path(self.temp.name) / 'external-target')
        for name in ('cargo', 'rustc', 'rustup'):
            path = bins / name
            path.write_text('#!/bin/sh\nprintf \'%s\\n\' \'' + json.dumps({'target_directory': target}) + '\'\n')
            path.chmod(0o755)
        env = dict(os.environ, PATH=str(bins) + os.pathsep + os.environ['PATH'],
                   CARGO_HOME=str(Path(self.temp.name) / 'cargo-home'))
        result = dict(groups=[dict(name='consensus', status='not_run')], configuration={})
        with self.assertRaisesRegex(entry.Blocked, 'external/nonstandard target'):
            entry.preflight(self.root, SimpleNamespace(tier='required', offline=False), result, env)
        self.assertFalse(Path(target).exists())
        self.assertIn('--locked', result['cargo_preflight']['argv'])
        self.assertIn('--offline', result['cargo_preflight']['argv'])

    @unittest.skipUnless(Path('/proc').is_dir(), 'Linux ownership enumeration')
    def test_nested_supervisor_timeout_reaps_term_ignoring_leaf(self):
        marker = Path(self.temp.name) / 'nested-leaf.pid'
        leaf = Path(self.temp.name) / 'leaf.py'
        leaf.write_text('import os, pathlib, signal, time\n'
                        'signal.signal(signal.SIGTERM, signal.SIG_IGN)\n'
                        f'pathlib.Path({str(marker)!r}).write_text(str(os.getpid()))\n'
                        'time.sleep(60)\n')
        supervisor = Path(self.temp.name) / 'supervisor.py'
        supervisor.write_text('import os, pathlib, sys\n'
                              f'sys.path.insert(0, {str(HERE)!r})\n'
                              'from ci_process_runner import run\n'
                              f'run([sys.executable, {str(leaf)!r}], pathlib.Path.cwd(), os.environ.copy(), '
                              f'"inner", "leaf", pathlib.Path({str(Path(self.temp.name) / "inner.jsonl")!r}), '
                              'timeout_seconds=30)\n')
        self.write('scripts/doc-governance-check.sh',
                   f'#!/bin/sh\nexec "{sys.executable}" "{supervisor}"\n', True)
        unrelated = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'])
        try:
            report = self.assert_result(self.invoke('--profile', 'quick', '--timeout-seconds', '1.5'), 'failed', 1)
            self.assertTrue(marker.exists(), report['reason'])
            self.assertIsNone(unrelated.poll())
            state = Path(f'/proc/{int(marker.read_text())}/stat')
            self.assertTrue(not state.exists() or state.read_text().rsplit(')', 1)[1].split()[0] == 'Z')
            self.assertEqual(report['groups'][0]['cleanup_result'], 'clean')
        finally:
            unrelated.terminate()
            unrelated.wait(timeout=5)

    def test_empty_plan_is_not_success_and_unique_reports_preserve_previous(self):
        self.install_policy(groups=())
        report = self.assert_result(self.invoke('--profile', 'affected', '--dry-run'), 'no_checks', 3)
        path = Path(report['logs']['report'])
        before = path.read_bytes()
        again = self.assert_result(self.invoke('--profile', 'affected', '--dry-run'), 'no_checks', 3)
        self.assertNotEqual(path, Path(again['logs']['report']))
        self.assertEqual(path.read_bytes(), before)


def action_rule_feature_receipts(cases=('normal', 'raw_value', 'preserve_order', 'arbitrary_precision',
                                        'unknown_rustc', 'raw_float_roundtrip')):
    return [dict(suite=suite, test_name=name, expected_count=count, passed=True, count_ok=True)
            for suite, count in (('action-reader-allocation-contract', 1), ('rule-reader-json-contract', 9))
            for name in cases]


class ActionReaderSupportEvidence(unittest.TestCase):
    def test_feature_receipts_are_required_after_both_canonical_cargo_commands(self):
        root = Path('/reviewed/worktree')
        cargo = [dict(argv=['env', '-u', 'RUSTC_WRAPPER', 'cargo', kind,
                           '-p', 'action_seed_codegen', '--all-targets', '--locked'])
                 for kind in ('test', 'clippy')]
        driver = dict(argv=[str(root / 'tools/action_seed_codegen/check-json-features.py')],
                      status='passed', tests_expected=60, tests_executed=60,
                      business_tests_executed=0, action_rule_json_receipts=action_rule_feature_receipts())
        self.assertTrue(entry.support_complete([*cargo, driver], ['action_seed_codegen'], root))
        verbose = [dict(cargo[0], argv=[*cargo[0]['argv'][:4], '--verbose', *cargo[0]['argv'][4:]]),
                   dict(cargo[1], argv=[*cargo[1]['argv'][:5], '--verbose', *cargo[1]['argv'][5:]])]
        self.assertTrue(entry.support_complete([*verbose, driver], ['action_seed_codegen'], root))
        for commands in (cargo, [driver, *cargo], [*cargo, driver, driver]):
            self.assertFalse(entry.support_complete(commands, ['action_seed_codegen'], root))
        for changes in (dict(status='failed'), dict(tests_expected=5),
                        dict(tests_executed=5), dict(business_tests_executed=6),
                        dict(tests_expected=True), dict(argv=[*driver['argv'], '--skip'])):
            self.assertFalse(entry.support_complete([*cargo, dict(driver, **changes)],
                                                    ['action_seed_codegen'], root))

    def test_required_feature_tier_is_accepted_only_when_input_and_plan_permit(self):
        root = Path('/reviewed/worktree')
        cargo = [dict(argv=['env', '-u', 'RUSTC_WRAPPER', 'cargo', kind,
                           '-p', 'action_seed_codegen', '--all-targets', '--locked'])
                 for kind in ('test', 'clippy')]
        req_argv = [str(root / 'tools/action_seed_codegen/check-json-features.py'), '--tier', 'required']
        req_rows = action_rule_feature_receipts(('normal',))
        record = command.evidence(req_argv, '\n'.join(map(json.dumps, req_rows)), 0, 'workspace_support')
        self.assertEqual(record['status'], 'passed')
        self.assertEqual((record['tests_expected'], record['tests_executed'],
                          record['business_tests_executed']), (10, 10, 0))
        req_driver = dict(record, argv=req_argv)
        self.assertFalse(entry.support_complete([*cargo, req_driver], ['action_seed_codegen'], root))
        self.assertTrue(entry.support_complete(
            [*cargo, req_driver], ['action_seed_codegen'], root, allow_required_json_tier=True))
        self.assertNotEqual(
            command.evidence(req_argv, '\n'.join(map(json.dumps, action_rule_feature_receipts())), 0, 'workspace_support')['status'],
            'passed',
        )
        self.assertNotEqual(
            command.evidence([req_argv[0], '--tier', 'bogus'], '\n'.join(map(json.dumps, req_rows)), 0, 'workspace_support')['status'],
            'passed',
        )

        benign_result = dict(
            plan=dict(scope='targeted', test_policy_changed=False, execution_profile='pr-fast'),
            input=dict(changes=[dict(path='crates/oasis7_formal_protocol/src/lib.rs', status='M')]),
        )
        self.assertTrue(entry._allow_local_required_json_tier(benign_result))
        self.assertTrue(entry._allow_local_required_json_tier(dict(
            plan=benign_result['plan'],
            input=dict(changes=[dict(
                path='crates/oasis7_formal_protocol/src/new.rs',
                old_path='crates/oasis7_formal_protocol/src/old.rs',
                status='R100',
            )]),
        )))
        for invalid_result in (
            dict(plan=benign_result['plan']),
            dict(plan=benign_result['plan'], input=dict(changes=[])),
            dict(plan=dict(benign_result['plan'], scope='full'), input=benign_result['input']),
            dict(plan=dict(benign_result['plan'], test_policy_changed=True), input=benign_result['input']),
            dict(plan=dict(benign_result['plan'], execution_profile='periodic-full'), input=benign_result['input']),
            dict(plan=dict(benign_result['plan'], execution_profile='candidate-full'), input=benign_result['input']),
            dict(plan=benign_result['plan'],
                 input=dict(changes=[dict(path='crates/oasis7_world_state/src/module_output_wire_json.rs', status='M')])),
            dict(plan=benign_result['plan'],
                 input=dict(changes=[dict(path='crates/oasis7_world_state/src/control_page_read.rs', status='M')])),
            dict(plan=benign_result['plan'],
                 input=dict(changes=[dict(path='crates/oasis7_world_state/src/indexed_actions.rs', status='M')])),
            dict(plan=benign_result['plan'],
                 input=dict(changes=[dict(path='crates/oasis7_world_state/src/rules.rs', status='M')])),
            dict(plan=benign_result['plan'],
                 input=dict(changes=[dict(
                     path='crates/oasis7_world_state/src/benign.rs',
                     old_path='crates/oasis7_world_state/src/action_reader/mod.rs',
                     status='R100',
                 )])),
            dict(plan=benign_result['plan'],
                 input=dict(changes=[dict(path='crates/oasis7_world_state/src/benign.rs', status='R100')])),
            dict(plan=benign_result['plan'],
                 input=dict(changes=[dict(path='crates/oasis7_world_state/Cargo.toml', status='M')])),
            dict(plan=benign_result['plan'],
                 input=dict(changes=[dict(path='tools/action_seed_codegen/src/main.rs', status='M')])),
        ):
            self.assertFalse(entry._allow_local_required_json_tier(invalid_result))

    def test_feature_inventory_rejects_missing_rule_duplicate_identity_and_wrong_count(self):
        root = Path('/reviewed/worktree')
        argv = [str(root / 'tools/action_seed_codegen/check-json-features.py')]
        cargo = [dict(argv=['env', '-u', 'RUSTC_WRAPPER', 'cargo', kind,
                           '-p', 'action_seed_codegen', '--all-targets', '--locked'])
                 for kind in ('test', 'clippy')]
        good = action_rule_feature_receipts()
        variants = [[], good[:6], good[:-1], [*good[:-1], good[-2]],
                    [dict(row, expected_count=9) if index == 0 else
                     dict(row, expected_count=1) if index == 6 else row
                     for index, row in enumerate(good)],
                    [dict(row, expected_count=1) if row['suite'] == 'rule-reader-json-contract' else row
                     for row in good],
                    [dict(row, count_ok=False) if index == 7 else row for index, row in enumerate(good)],
                    [dict(row, expected_count=True) if index == 0 else row for index, row in enumerate(good)]]
        for rows in variants:
            with self.subTest(rows=rows):
                record = command.evidence(argv, '\n'.join(map(json.dumps, rows)), 0, 'workspace_support')
                self.assertNotEqual(record['status'], 'passed')
                # Even forged aggregate totals cannot bypass inventory checks.
                forged = dict(record, argv=argv, status='passed', tests_expected=60, tests_executed=60)
                self.assertFalse(entry.support_complete([*cargo, forged], ['action_seed_codegen'], root))

    def test_feature_driver_counts_are_fixture_evidence_not_business_cases(self):
        argv = ['/reviewed/worktree/tools/action_seed_codegen/check-json-features.py']
        output = '\n'.join(map(json.dumps, action_rule_feature_receipts()))
        record = command.evidence(argv, output, 0, 'workspace_support')
        self.assertEqual((record['tests_expected'], record['tests_executed'],
                          record['business_tests_executed']), (60, 60, 0))
        self.assertEqual(record['status'], 'passed')
        self.assertNotEqual(command.evidence(argv, output, 1, 'workspace_support')['status'], 'passed')
        tool = ['env', '-u', 'RUSTC_WRAPPER', 'cargo', 'test', '-p', 'action_seed_codegen']
        record = command.evidence(tool, 'running 6 tests\ntest result: ok. 6 passed; 0 failed; 0 ignored;',
                                  0, 'workspace_support')
        self.assertEqual((record['tests_executed'], record['business_tests_executed']), (6, 0))


class SupportContracts(GitFixture):
    """The real support dispatcher/receipt runner, with an explicit Cargo double.

    These cases prove local wiring and failure semantics, not Rust execution.
    """

    def setUp(self):
        super().setUp()
        for name in ('ci-tests.sh', 'viewer-dependency-preflight.sh',
                     *(['plan-rust-required-scope.py'] if (HERE / 'plan-rust-required-scope.py').is_file() else [])):
            self.write('scripts/' + name, (HERE / name).read_text(), True)
        if (HERE / 'ci_engine').is_dir():
            for ef in sorted((HERE / 'ci_engine').rglob('*.py')):
                self.write('scripts/' + ef.relative_to(HERE).as_posix(), ef.read_text())
        self.write('scripts/find-python-with-module.sh',
                   f'#!/bin/sh\nprintf "%s\\n" "{sys.executable}"\n', True)
        self.calls = Path(self.temp.name) / 'cargo-calls.jsonl'
        binaries = Path(self.temp.name) / 'bin'
        binaries.mkdir()
        cargo = binaries / 'cargo'
        cargo.write_text(r'''#!/usr/bin/env bash
set -euo pipefail
args_json=""; sep=""
for arg in "$@"; do
  s="${arg//\\/\\\\}"; s="${s//\"/\\\"}"
  args_json+="${sep}\"${s}\""; sep=", "
done
printf '[%s]\n' "$args_json" >> "$LOCAL_SUPPORT_CALLS"
if [[ "${1:-}" == "--verbose" ]]; then shift; fi
op="${1:-}"
if [[ "$op" == "metadata" ]]; then
  tdir="$PWD/target"
  tdir="${tdir//\\/\\\\}"; tdir="${tdir//\"/\\\"}"
  printf '{"target_directory": "%s"}\n' "$tdir"
elif [[ "$op" == "test" ]]; then
  mode="${LOCAL_SUPPORT_MODE:-passed}"
  if [[ "$mode" == "failed" ]]; then exit 19; fi
  if [[ "$mode" == "unknown" ]]; then printf 'finished without case evidence\n'; exit 0; fi
  count=1
  if [[ " $* " == *" --doc "* && " $* " == *" -p oasis7_proto "* ]]; then count=6; fi
  [[ "$mode" != "zero" ]] || count=0
  ignored=0; [[ "$mode" != "skipped" ]] || ignored=1
  printf 'running %d tests\n' "$count"
  printf 'test result: ok. %d passed; 0 failed; %d ignored;\n' "$((count - ignored))" "$ignored"
elif [[ "$op" != "clippy" ]]; then
  printf 'unexpected Cargo operation: %s\n' "$op" >&2
  exit 1
fi
''')
        cargo.chmod(0o755)
        for name in ('rustc', 'rustup'):
            binary = binaries / name
            binary.write_text('#!/bin/sh\nexit 0\n')
            binary.chmod(0o755)
        self.env = dict(entry.execution_environment(), PATH=str(binaries) + os.pathsep + os.environ['PATH'],
                        CARGO_HOME=str(Path(self.temp.name) / 'cargo-home'),
                        LOCAL_SUPPORT_CALLS=str(self.calls))
        self.base = self.commit()

    def result(self, profiles=('oasis7_signer_protocol',), **changes):
        plan = dict(scope='targeted', groups=['workspace_support'], test_policy_changed=False,
                    workspace_support_profile_version=1, workspace_support_profiles=list(profiles))
        plan.update(changes)
        return dict(groups=[dict(name='workspace_support', status='not_run')], plan=plan,
                    configuration={}, checks_executed=0, base_sha=self.base, source_sha=self.base)

    def execute(self, result, **environment):
        directory = Path(tempfile.mkdtemp(prefix='support-', dir=self.temp.name))
        (directory / 'plan.json').write_text(json.dumps(result['plan']))
        entry.execute(self.root, SimpleNamespace(tier='required', offline=False, timeout_seconds=15),
                      result, directory, dict(self.env, **environment))
        return directory

    def recorded_calls(self):
        calls = [json.loads(line) for line in self.calls.read_text().splitlines()] if self.calls.exists() else []
        # CI adds Cargo's global verbosity flag before the subcommand. Keep
        # raw argv in the fixture journal; ignore only this prefix for identity.
        return [args[1:] if args[:1] == ['--verbose'] else args for args in calls]

    def test_verbose_cargo_keeps_real_argv_and_complete_support_receipts(self):
        result = self.result(('oasis7_proto', 'oasis7_signer_protocol'))
        self.execute(result, CI_VERBOSE='1')
        raw = [json.loads(line) for line in self.calls.read_text().splitlines()]
        self.assertEqual(sum(args[:2] == ['--verbose', 'test'] for args in raw), 3)
        self.assertIn(['clippy', '--verbose', '--locked', '-p', 'oasis7_signer_protocol',
                       '--all-targets', '--', '-D', 'warnings', '-D', 'clippy::correctness',
                       '-D', 'clippy::suspicious'], raw)
        self.assertEqual([args[args.index('-p') + 1] for args in self.recorded_calls()
                          if args[0] == 'test'], ['oasis7_proto', 'oasis7_proto', 'oasis7_signer_protocol'])
        self.assertEqual(result['status'], 'passed')
        self.assertEqual(result['groups'][0]['tests_executed'], 8)
        self.assertEqual(len(result['groups'][0]['commands']), 4)

    def test_action_codegen_requires_the_serial_feature_driver_and_its_complete_receipts(self):
        driver = 'tools/action_seed_codegen/check-json-features.py'
        missing = self.result(('action_seed_codegen',))
        with self.assertRaisesRegex(entry.Blocked, 'command prerequisite unavailable'):
            self.execute(missing)
        self.assertEqual([args[0] for args in self.recorded_calls() if args[0] != 'metadata'],
                         ['test', 'clippy'])
        self.assertNotEqual(missing['groups'][0]['status'], 'passed')
        self.write(driver, '#!/usr/bin/env python3\nimport json\n'
                   + 'for row in ' + repr(action_rule_feature_receipts()) + ':\n'
                   + ' print(json.dumps(row))\n', True)
        result = self.result(('action_seed_codegen',))
        self.execute(result, CI_VERBOSE='1')
        self.assertEqual(result['groups'][0]['status'], 'passed')
        records = result['groups'][0]['commands']
        calls = [args[0] for args in self.recorded_calls() if args[0] != 'metadata']
        self.assertEqual(calls, ['test', 'clippy', 'test', 'clippy'])
        self.assertEqual(records[2]['tests_expected'], 60)
        self.assertEqual(records[2]['tests_executed'], 60)
        self.assertEqual(records[2]['business_tests_executed'], 0)
        self.assertFalse(entry.support_complete(records[:2], ['action_seed_codegen'], self.root))
        self.assertFalse(entry.support_complete([records[2], *records[:2]], ['action_seed_codegen'], self.root))
        self.write(driver, '#!/bin/sh\nexit 1\n', True)
        failed = self.result(('action_seed_codegen',))
        with self.assertRaises(entry.Failed):
            self.execute(failed)
        self.assertNotEqual(failed['groups'][0]['status'], 'passed')

    def test_action_codegen_tiers_required_for_benign_changes_and_escalates_on_dirty_sensitive_files(self):
        driver = 'tools/action_seed_codegen/check-json-features.py'
        self.write(
            driver,
            '#!/usr/bin/env python3\nimport json, sys\n'
            + 'req = ' + repr(action_rule_feature_receipts(('normal',))) + '\n'
            + 'full = ' + repr(action_rule_feature_receipts()) + '\n'
            + 'rows = req if sys.argv[1:] == ["--tier", "required"] else full\n'
            + 'for row in rows:\n'
            + ' print(json.dumps(row))\n',
            True,
        )
        base = self.commit()
        self.write('crates/oasis7_formal_protocol/src/lib.rs', '// benign change\n')
        head = self.commit()

        benign = self.result(('action_seed_codegen',), execution_profile='pr-fast')
        benign.update(
            base_sha=base,
            source_sha=head,
            input=dict(changes=[dict(path='crates/oasis7_formal_protocol/src/lib.rs', status='M')]),
        )
        self.execute(benign)
        self.assertEqual(benign['status'], 'passed')
        self.assertEqual(benign['groups'][0]['commands'][2]['argv'][1:], ['--tier', 'required'])
        self.assertEqual(benign['groups'][0]['commands'][2]['tests_expected'], 10)

        # Even when git diff/ls-files only sees the benign commit (e.g. a referenced
        # gitignored file or sensitive rename old_path), check-local.py's explicit
        # OASIS7_LOCAL_ALLOW_REQUIRED_JSON_FEATURES=0 forces ci-tests.sh to run `full`.
        referenced = self.result(('action_seed_codegen',), execution_profile='pr-fast')
        referenced.update(
            base_sha=base,
            source_sha=head,
            input=dict(changes=[
                dict(path='crates/oasis7_formal_protocol/src/lib.rs',
                     old_path='crates/oasis7_world_state/src/action_reader/mod.rs',
                     status='R100'),
            ]),
        )
        self.execute(referenced)
        self.assertEqual(referenced['status'], 'passed')
        self.assertEqual(referenced['groups'][0]['commands'][2]['argv'][1:], [])
        self.assertEqual(referenced['groups'][0]['commands'][2]['tests_expected'], 60)

        # If a dirty sensitive path is present in the worktree, ci-tests.sh must
        # escalate to the full 6-case driver automatically.
        self.write('crates/oasis7_world_state/src/module_output_wire_json.rs', '// sensitive dirty edit\n')
        escalated = self.result(('action_seed_codegen',), execution_profile='pr-fast')
        escalated.update(
            base_sha=base,
            source_sha=head,
            input=dict(changes=[
                dict(path='crates/oasis7_formal_protocol/src/lib.rs', status='M'),
                dict(path='crates/oasis7_world_state/src/module_output_wire_json.rs', status='?'),
            ]),
        )
        self.execute(escalated)
        self.assertEqual(escalated['status'], 'passed')
        self.assertEqual(escalated['groups'][0]['commands'][2]['argv'][1:], [])
        self.assertEqual(escalated['groups'][0]['commands'][2]['tests_expected'], 60)

    def test_native_profiles_keep_the_complete_canonical_command_chain(self):
        profiles = ('oasis7_agent_harness', 'oasis7_browser_game_client', 'oasis7_client_api',
                    'oasis7_model_provider', 'oasis7_client_storage', 'oasis7_signer_protocol',
                    'oasis7_proto', 'oasis7_wasm_build',
                    'oasis7_wasm_sdk', 'oasis7_wasm_store', 'pixel_world_bridge',
                    'oasis7_secure_envelope', 'oasis7_context')
        before = self.state()
        result = self.result(profiles)
        self.execute(result)
        group = result['groups'][0]
        self.assertEqual(result['status'], 'passed')
        self.assertEqual(group['profiles'], list(profiles))
        self.assertEqual(group['tests_executed'], 19)
        self.assertEqual(len(group['commands']), 19)
        self.assertIn('--support-plan-file', group['argv'])
        self.assertNotIn('--plan', group['argv'])
        calls = self.recorded_calls()
        tests = [args for args in calls if args[0] == 'test']
        self.assertEqual([args[args.index('-p') + 1] for args in tests if '--doc' not in args],
                         sorted(profiles))
        self.assertEqual([args for args in tests if '--doc' in args],
                         [['test', '-p', 'oasis7_proto', '--locked', '--doc']])
        clippy = [args for args in calls if args[0] == 'clippy']
        self.assertEqual([args[args.index('-p') + 1] for args in clippy],
                         ['oasis7_agent_harness', 'oasis7_browser_game_client',
                          'oasis7_client_storage', 'oasis7_model_provider', 'oasis7_signer_protocol'])
        for args in tests + clippy:
            self.assertIn('--locked', args)
        for profile in ('oasis7_model_provider',
                        'oasis7_secure_envelope', 'oasis7_context'):
            selected = next(args for args in tests if args[args.index('-p') + 1] == profile)
            self.assertIn('--all-targets', selected)
        self.assertEqual(self.state(), before)

    def test_client_profile_rejects_retired_action_pilot_receipt(self):
        lib = dict(argv=['env', '-u', 'RUSTC_WRAPPER', 'cargo', 'test',
                         '--locked', '-p', 'oasis7_client_api', '--lib'],
                   status='passed', tests_expected=1, tests_executed=1)
        retired = dict(argv=['env', '-u', 'RUSTC_WRAPPER', 'cargo', 'test',
                             '-p', 'oasis7_client_api', '--locked',
                             '--features', 'action-frame-pilot', '--doc'],
                       status='passed', tests_expected=4, tests_executed=4)
        profiles = ['oasis7_client_api']
        self.assertTrue(entry.support_complete([lib], profiles))
        self.assertFalse(entry.support_complete([lib, retired], profiles))
        self.assertFalse(entry.support_complete([retired], profiles))

    def test_proto_requires_exact_six_doctest_receipts(self):
        lib = dict(argv=['env', '-u', 'RUSTC_WRAPPER', 'cargo', 'test',
                         '--locked', '-p', 'oasis7_proto', '--lib'],
                   status='passed', tests_expected=1, tests_executed=1)
        doc = dict(argv=['env', '-u', 'RUSTC_WRAPPER', 'cargo', 'test',
                         '-p', 'oasis7_proto', '--locked', '--doc'],
                   status='passed', tests_expected=6, tests_executed=6)
        profiles = ['oasis7_proto']
        self.assertTrue(entry.support_complete([lib, doc], profiles))
        for records in ([lib], [doc, lib], [lib, doc, doc],
                        [lib, dict(doc, tests_executed=5)],
                        [lib, dict(doc, tests_expected=7, tests_executed=7)],
                        [lib, dict(doc, tests_expected=0, tests_executed=0)],
                        [lib, dict(doc, status='failed')],
                        [lib, dict(doc, argv=doc['argv'] + ['--', '--skip', 'case'])]):
            self.assertFalse(entry.support_complete(records, profiles))

    def test_unsupported_profile_blocks_the_whole_plan_before_any_test(self):
        cases = ('oasis7_agent_api', 'oasis7_dev_test_worker', 'oasis7_custody_worker',
                 'oasis7_game_client', 'wasm_build_suite', 'wasm_module_observe',
                 'oasis7_local_signer', 'oasis7_wasm_abi', 'oasis7_wasm_router',
                 'oasis7_wasm_executor', 'future_support_profile')
        for profile in cases:
            with self.subTest(profile=profile):
                result = self.result(('oasis7_signer_protocol', profile))
                with self.assertRaisesRegex(entry.Blocked, profile):
                    self.execute(result)
                self.assertEqual(result['checks_executed'], 0)
                self.assertEqual(result['groups'][0]['status'], 'blocked')
                self.assertEqual(result['groups'][0]['profiles'], ['oasis7_signer_protocol', profile])
        self.assertTrue(all(args[0] == 'metadata' for args in self.recorded_calls()))

    def test_partial_success_cannot_replace_the_selected_support_inventory(self):
        actual_invoke = entry.invoke
        for mode in ('missing_test', 'missing_clippy', 'duplicate_test', 'unselected_test'):
            with self.subTest(mode=mode):
                result = self.result(('oasis7_proto', 'oasis7_signer_protocol'))

                def tamper(argv, root, env, directory, name, timeout):
                    outcome = actual_invoke(argv, root, env, directory, name, timeout)
                    self.assertTrue(outcome['passed'])
                    records = [(path, json.loads(path.read_bytes()))
                               for path in (directory / 'commands').glob('*.json')]
                    self.assertEqual(len(records), 4)
                    proto = next((path, record) for path, record in records
                                 if 'oasis7_proto' in record['argv'] and '--doc' not in record['argv'])
                    clippy = next((path, record) for path, record in records
                                  if 'clippy' in record['argv'])
                    if mode == 'missing_test':
                        proto[0].unlink()
                    elif mode == 'missing_clippy':
                        clippy[0].unlink()
                    elif mode == 'duplicate_test':
                        signer = next(record for _, record in records
                                      if 'test' in record['argv'] and 'oasis7_signer_protocol' in record['argv'])
                        proto[0].write_text(json.dumps(signer))
                    else:
                        command = proto[1]['argv']
                        command[command.index('-p') + 1] = 'oasis7_client_api'
                        proto[0].write_text(json.dumps(proto[1]))
                    return outcome

                with mock.patch.object(entry, 'invoke', side_effect=tamper):
                    with self.assertRaisesRegex(entry.Failed, 'support command inventory'):
                        self.execute(result, CI_VERBOSE='1')
                group = result['groups'][0]
                self.assertEqual(group['status'], 'incomplete')
                self.assertGreater(group['tests_executed'], 0)
                self.assertTrue(all(command['status'] == 'passed' for command in group['commands']))
                self.assertFalse(result.get('validated', False))

    def test_invalid_and_expanded_support_plans_never_start_the_driver(self):
        cases = (
            {'workspace_support_profiles': []},
            {'workspace_support_profiles': ['oasis7_signer_protocol'] * 2},
            {'workspace_support_profiles': [{'profile': 'oasis7_signer_protocol'}]},
            {'workspace_support_profiles': 'oasis7_signer_protocol'},
            {'workspace_support_profile_version': None},
            {'workspace_support_profile_version': True},
            {'workspace_support_profile_version': 2},
            {'scope': 'full'}, {'scope': 'explicit-full'}, {'scope': None},
            {'test_policy_changed': True}, {'test_policy_changed': None},
        )
        for fields in cases:
            with self.subTest(fields=fields):
                result = self.result(**fields)
                with self.assertRaisesRegex(entry.Blocked, 'workspace_support:'):
                    self.execute(result)
                self.assertEqual(result['checks_executed'], 0)
                self.assertEqual(result['driver']['status'], 'not_started')
        self.assertTrue(all(args[0] == 'metadata' for args in self.recorded_calls()))

    def test_support_failure_unknown_zero_and_skipped_cases_stop_later_profiles(self):
        for mode in ('failed', 'unknown', 'zero', 'skipped'):
            with self.subTest(mode=mode):
                self.calls.unlink(missing_ok=True)
                result = self.result(('oasis7_proto', 'oasis7_signer_protocol'))
                with self.assertRaises(entry.Failed):
                    self.execute(result, LOCAL_SUPPORT_MODE=mode)
                self.assertEqual(result['groups'][0]['status'], 'failed' if mode == 'failed' else 'incomplete')
                tests = [args for args in self.recorded_calls() if args[0] == 'test']
                self.assertEqual([args[args.index('-p') + 1] for args in tests], ['oasis7_proto'])

    def test_missing_rust_prerequisites_block_before_support_execution(self):
        result = self.result()
        actual_which = entry.shutil.which
        def which(name, *args, **kwargs):
            return None if name in ('cargo', 'rustc', 'rustup') else actual_which(name, *args, **kwargs)
        with mock.patch.object(entry.shutil, 'which', side_effect=which):
            with self.assertRaisesRegex(entry.Blocked, 'missing tool: cargo'):
                self.execute(result)
        self.assertEqual(result['checks_executed'], 0)
        self.assertEqual(self.recorded_calls(), [])

    def test_existing_environment_sanitizer_disables_native_fixture_exports(self):
        names = ('OASIS7_CUSTODY_SCHEMA_OUTPUT', 'OASIS7_CUSTODY_ADMISSION_FIXTURE_OUTPUT',
                 'OASIS7_CONTEXT_BODY_FIXTURE_OUTPUT', 'PIXEL_WORLD_BEVY_RENDER_PROBE_OUT_DIR',
                 'PIXEL_WORLD_BEVY_PIXEL_PROBE_OUT_DIR')
        with mock.patch.dict(os.environ, {name: '/unowned/output' for name in names}):
            sanitized = entry.execution_environment()
        self.assertFalse(set(names) & sanitized.keys())
        self.assertEqual(sanitized['RUSTUP_AUTO_INSTALL'], '0')


class ViewerEntry(GitFixture):
    """Real entry/driver/receipts; build and browser executables are test doubles."""

    def setUp(self):
        super().setUp()
        self.bins = Path(self.temp.name) / 'bin'
        self.bins.mkdir()
        self.tool_log = Path(self.temp.name) / 'tools.jsonl'
        self.write('scripts/ci-tests.sh', (HERE / 'ci-tests.sh').read_text(), True)
        for name in ('viewer-dependency-preflight.sh', 'ensure-wasm-bindgen-cli.sh', 'wasm-bindgen-cli-common.sh',
                     'ci_process_runner.py'):
            self.write('scripts/' + name, (HERE / name).read_text(), True)
        self.write('scripts/find-python-with-module.sh', f'#!/bin/sh\nprintf "%s\\n" "{sys.executable}"\n', True)
        self.write('Cargo.lock', '[[package]]\nname="wasm-bindgen"\nversion="0.2.999"\n'.replace('=', ' = '))
        self.write('crates/oasis7_viewer/package.json', '{}\n')
        self.write('crates/oasis7_viewer/package-lock.json', '{}\n')
        self.write('crates/oasis7_viewer/node_modules/.package-lock.json', '{}\n')
        for name in ('vite', 'vitest'):
            self.write('crates/oasis7_viewer/node_modules/.bin/' + name, '#!/bin/sh\nexit 0\n', True)
        fixture_tool = f'''#!{sys.executable}
import json,os,pathlib,sys
root=pathlib.Path(os.environ['LOCAL_VIEWER_FIXTURE_ROOT']); role=pathlib.Path(sys.argv[0]).name; args=sys.argv[1:]
with open(os.environ['LOCAL_VIEWER_FIXTURE_LOG'],'a') as f:f.write(json.dumps([role,args])+"\\n")
if args==['--version']:
 print({{'agent-browser':'agent-browser 0.37.1','wasm-bindgen':'wasm-bindgen 0.2.999'}}.get(role,role+' fixture 1'));sys.exit(0)
if role=='rustup' and args==['target','list','--installed']:
 print('' if os.environ.get('LOCAL_VIEWER_FIXTURE_NO_WASM') else 'wasm32-unknown-unknown');sys.exit(0)
if role=='cargo' and args==['metadata','--no-deps','--format-version','1','--locked','--offline']:
 print(json.dumps({{'target_directory':str(root/'target')}}));sys.exit(0)
if role=='cargo' and args==['build','--locked','-p','oasis7_browser_game_client','--example','orthogonal_browser_fixture','--example','orthogonal_session_fixture']:
 (root/'target/sender.complete').write_text('complete');sys.exit(0)
if role=='cargo' and args==['build','--locked','-p','oasis7_world_service','--no-default-features','--example','orthogonal_browser_blob_fixture']:
 (root/'target/blob.complete').write_text('complete');sys.exit(0)
def tap(n):print('TAP version 13\\n1..'+str(n)+'\\n'+'\\n'.join('ok '+str(i)+' fixture assertion' for i in range(1,n+1))+'\\n# tests '+str(n)+'\\n# pass '+str(n))
if role=='node' and args and args[0].endswith('viewer-local-output.mjs'):
 assert args[1:]==['dist','release']
 print(str(pathlib.Path(os.environ['OASIS7_VIEWER_LOCAL_OUTPUT_ROOT'])/'dist'/'release'));sys.exit(0)
if role=='npm' and 'test:frontend-structure' in args:
 assert 'OASIS7_LOCAL_CHECK' not in os.environ;tap(2);sys.exit(0)
if role=='npm' and 'test:ui' in args:
 assert args[-2:]==['--','--reporter=tap-flat'];assert os.environ['OASIS7_LOCAL_CHECK']=='1'
 (root/'target/ui.complete').write_text('complete');tap(2);sys.exit(0)
if role=='npm' and 'build:viewer:bundle' in args:
 assert (root/'target/ui.complete').exists() and (root/'target/build.complete').exists()
 (root/'target/visual.complete').write_text('complete');sys.exit(0)
if role=='npm' and 'build:viewer:visual-test' in args:
 assert os.environ['WASM_BINDGEN_BIN'];sys.exit(0)
if role=='node' and '--test' in args:
 assert '--test-reporter=tap' in args;assert 'OASIS7_LOCAL_CHECK' not in os.environ
 if any(arg.endswith('browser-orthogonal-outbox.test.mjs') for arg in args):
  assert (root/'target/build.complete').exists() and (root/'target/sender.complete').exists()
  assert any(arg.endswith('browser-orthogonal-sender.test.mjs') for arg in args)
  assert any(arg.endswith('browser-orthogonal-session.test.mjs') for arg in args)
  assert any(arg.endswith('browser-orthogonal-blob.test.mjs') for arg in args) and (root/'target/blob.complete').exists();tap(42);sys.exit(0)
 tap(1);sys.exit(0)
if role=='node' and args and args[0].endswith('browser-functional-regression.mjs'):
 assert (root/'target/visual.complete').exists();assert args[1]=='--skip-build'
 if len(args)==2:
  print(json.dumps({{'expected_count':26,'count_ok':True,'passed':True}}));sys.exit(0)
 assert args[2:]==['--cases',{command.REQUIRED_VIEWER_BFR_CASES_CSV!r},'--viewports',{command.REQUIRED_VIEWER_BFR_VIEWPORTS_CSV!r}]
 print(json.dumps({{'expected_count':7,'count_ok':True,'passed':True}}));sys.exit(0)
if role=='node' and args and args[0].endswith('viewer-auth-browser-security-smoke.mjs'):
 assert (root/'target/visual.complete').exists()
 print(json.dumps({{'expected_count':1,'count_ok':True,'passed':True}}));sys.exit(0)
raise SystemExit('unexpected build/install/command '+repr((role,args)))
'''
        for name in ('node', 'npm', 'cargo', 'rustc', 'rustup', 'agent-browser', 'chromium', 'wasm-bindgen'):
            path = self.bins / name
            path.write_text(fixture_tool)
            path.chmod(0o755)
        for name in ('tests/viewer-dependency-preflight.test.sh', 'tests/ensure-wasm-bindgen-cli.test.sh',
                     'tests/copy-viewer-web-dist.test.sh', 'agent-browser-viewer-dist-freshness-test.sh',
                     'tests/agent-browser-lifecycle-contract.test.sh', 'tests/viewer-prompt-control-regression.test.sh',
                     'tests/viewer-prompt-control-race.test.sh', 'tests/viewer-prompt-control-race-identity.test.sh',
                     'tests/bundle-freshness-lib.test.sh', 'tests/viewer-performance-report-only-contract.test.sh'):
            self.write('scripts/' + name, '#!/bin/sh\n[ -z "${OASIS7_LOCAL_CHECK:-}" ] || exit 71\necho fixture-contract-completed\n',
                       os.access(HERE / name, os.X_OK))
        self.write('scripts/tests/test_industrial_starter_evidence.py',
                   'import unittest\nclass Fixture(unittest.TestCase):\n def test_assertion(self): self.assertEqual(2+2,4)\nunittest.main()\n')
        # The local fixture checks runner command selection and proof receipts.
        # Real compiled bytes and HTTP checks remain in the trusted startup suite.
        self.write('scripts/tests/release-web-startup.test.py',
                   'import json,sys\nfrom pathlib import Path\n'
                   'assert sys.argv[1] == "--compiled-viewer-dist"\n'
                   'assert Path(sys.argv[2]).is_absolute() and sys.argv[2].endswith("/dist/release")\n'
                   'print(json.dumps({"expected_count":21,"count_ok":True,"passed":True}))\n')
        self.write('scripts/build-viewer-software-safe.sh', '#!/bin/sh\n'
                   '[ "${OASIS7_LOCAL_CHECK:-}" = 1 ] || exit 72\n'
                   '[ -d "$OASIS7_VIEWER_LOCAL_OUTPUT_ROOT" ] || exit 73\n'
                   '[ -d "$AGENT_BROWSER_SOCKET_DIR" ] || exit 74\n'
                   'printf "%s\\n" "$AGENT_BROWSER_SOCKET_DIR" > target/socket-path\n'
                   'test "${LOCAL_VIEWER_FIXTURE_BUILD_FAIL:-0}" = 0 || exit 19\n'
                   'touch target/build.complete\n', True)
        self.write('scripts/viewer-performance-report-only.sh', '#!/bin/sh\n'
                   '[ "${OASIS7_LOCAL_CHECK:-}" = 1 ] || exit 75\necho fixture-collection-completed\n', True)
        (self.root / 'target').mkdir()
        self.env = dict(entry.execution_environment(), PATH=str(self.bins) + os.pathsep + os.environ['PATH'],
                        CARGO_HOME=str(Path(self.temp.name) / 'cargo'), XDG_CACHE_HOME=str(Path(self.temp.name) / 'cache'),
                        LOCAL_VIEWER_FIXTURE_ROOT=str(self.root), LOCAL_VIEWER_FIXTURE_LOG=str(self.tool_log))
        self.args = SimpleNamespace(tier='required', offline=True, timeout_seconds=10)

    def result(self, groups=('viewer_js_required',)):
        return dict(groups=[dict(name=name, status='not_run') for name in groups], configuration={},
                    checks_executed=0, base_sha=self.base, source_sha=self.base)

    def test_preflight_checks_prepared_dependencies_without_building_or_installing(self):
        result = self.result()
        entry.preflight(self.root, self.args, result, self.env)
        self.assertEqual(result['viewer_tools']['agent-browser'], str(self.bins / 'agent-browser'))
        self.assertEqual(result['viewer_tools']['wasm_bindgen'], str(self.bins / 'wasm-bindgen'))
        self.assertIn('--locked', result['cargo_preflight']['argv'])
        self.assertIn('--offline', result['cargo_preflight']['argv'])
        calls = [json.loads(line) for line in self.tool_log.read_text().splitlines()]
        self.assertFalse(any('install' in args or 'build' in args for _, args in calls))

    def test_missing_viewer_tools_target_or_npm_preparation_blocks_the_whole_plan(self):
        original = entry.shutil.which
        for missing in ('node', 'npm', 'cargo', 'rustc', 'rustup', 'agent-browser', 'chromium'):
            def which(name, *args, **kwargs):
                if name == missing or (missing == 'chromium' and name in ('chromium-browser', 'google-chrome', 'google-chrome-stable')):
                    return None
                return original(name, *args, **kwargs)
            with self.subTest(missing=missing), mock.patch.object(entry.shutil, 'which', side_effect=which), mock.patch.object(entry, 'invoke') as invoke:
                with self.assertRaises(entry.Blocked):
                    entry.execute(self.root, self.args, self.result(('baseline', 'viewer_js_required')),
                                  Path(self.temp.name), self.env)
                invoke.assert_not_called()
        for variation in ('target', 'npm', 'bindgen'):
            env = dict(self.env)
            if variation == 'target': env['LOCAL_VIEWER_FIXTURE_NO_WASM'] = '1'
            path = (self.root / 'crates/oasis7_viewer/node_modules/.bin/vitest' if variation == 'npm'
                    else self.bins / 'wasm-bindgen')
            if variation != 'target': path.rename(path.with_suffix('.saved'))
            try:
                with self.subTest(variation=variation), mock.patch.object(entry, 'invoke') as invoke:
                    with self.assertRaises(entry.Blocked):
                        entry.execute(self.root, self.args, self.result(), Path(self.temp.name), env)
                    invoke.assert_not_called()
            finally:
                if variation != 'target': path.with_suffix('.saved').rename(path)
        self.assertFalse((self.root / 'target/build.complete').exists())

    def test_real_driver_executes_complete_viewer_groups_and_isolates_owned_outputs(self):
        result = self.result(('viewer_js_required', 'viewer_performance_report'))
        directory = Path(self.temp.name) / 'run'
        directory.mkdir()
        with (directory / 'fixture-output.log').open('w') as log, contextlib.redirect_stderr(log):
            entry.execute(self.root, self.args, result, directory, self.env)
        self.assertEqual(result['status'], 'passed')
        self.assertEqual(result['checks_executed'], 28)
        self.assertEqual([len(group['commands']) for group in result['groups']], [24, 4])
        self.assertEqual(result['groups'][0]['business_tests_executed'], 29)
        browser = next(command for command in result['groups'][0]['commands']
                       if any(arg.endswith('browser-orthogonal-sender.test.mjs') for arg in command['argv']))
        counts = (browser['tests_expected'], browser['tests_executed'], browser['business_tests_executed'])
        self.assertEqual(counts, (42, 42, 0))
        self.assertEqual(result['groups'][1]['business_tests_executed'], 0)
        self.assertFalse(Path((self.root / 'target/socket-path').read_text().strip()).exists())
        for group in result['groups']:
            self.assertTrue(Path(group['viewer_output']).is_dir())
        for group in result['groups']:
            for index in range(len(group['commands'])):
                with self.subTest(group=group['name'], missing=index):
                    self.assertFalse(entry.viewer_complete(group['commands'][:index] + group['commands'][index+1:],
                                                           group['name'], result['viewer_tools']['wasm_bindgen']))

    def test_build_failure_does_not_start_browser_checks_and_cleans_socket_directory(self):
        result = self.result()
        directory = Path(self.temp.name) / 'run'
        directory.mkdir()
        with (directory / 'fixture-output.log').open('w') as log, contextlib.redirect_stderr(log):
            with self.assertRaises(entry.Failed):
                entry.execute(self.root, self.args, result, directory,
                              dict(self.env, LOCAL_VIEWER_FIXTURE_BUILD_FAIL='1'))
        calls = [json.loads(line) for line in self.tool_log.read_text().splitlines()]
        self.assertFalse(any('browser-functional-regression.mjs' in ' '.join(args) for _, args in calls))
        self.assertFalse(Path((self.root / 'target/socket-path').read_text().strip()).exists())

    def test_inherited_browser_sessions_and_output_overrides_are_removed(self):
        inherited = dict(AGENT_BROWSER_SESSION='foreign', AGENT_BROWSER_CDP='9222',
                         AGENT_BROWSER_PROVIDER='remote', AGENT_BROWSER_EXECUTABLE_PATH='/foreign/chrome',
                         AGENT_BROWSER_SOCKET_DIR='/foreign/sockets', AGENT_VISUAL_ARTIFACT_ROOT='/foreign/dist',
                         WASM_BINDGEN_BIN='/foreign/bindgen', OASIS7_VIEWER_LOCAL_OUTPUT_ROOT='/foreign/output')
        with mock.patch.dict(os.environ, inherited):
            env = entry.execution_environment()
        self.assertFalse(set(inherited) & set(env))

    def test_viewer_fast_tiers_defer_orthogonal_and_narrow_bfr_while_rejecting_unearned_downgrade(self):
        fixture_base = self.commit()
        targeted_plan = dict(scope='targeted', execution_profile='pr-fast', test_policy_changed=False)
        scenarios = (
            (
                'non_orthogonal_ui_card',
                'crates/oasis7_viewer/software_safe_src/war_declaration_quote_card.jsx',
                {'orthogonal': 'deferred', 'bfr': 'required'},
                21,
                10,
            ),
            (
                'responsive_css_escalates_bfr_only',
                'crates/oasis7_viewer/viewer_base.css',
                {'orthogonal': 'deferred', 'bfr': 'full'},
                21,
                29,
            ),
            (
                'browser_game_client_rust_escalates_orthogonal_only',
                'crates/oasis7_browser_game_client/src/lib.rs',
                {'orthogonal': 'full', 'bfr': 'required'},
                24,
                10,
            ),
            (
                'orthogonal_js_and_prompt_escalate_both',
                'crates/oasis7_viewer/package.json',
                {'orthogonal': 'full', 'bfr': 'full'},
                24,
                29,
            ),
        )
        for label, rel_path, expected_tiers, expected_cmd_count, expected_biz_count in scenarios:
            with self.subTest(scenario=label):
                self.git('checkout', '-q', fixture_base)
                self.write(rel_path, f'// {label}\n')
                head = self.commit()
                res = dict(
                    self.result(),
                    base_sha=fixture_base,
                    source_sha=head,
                    plan=dict(targeted_plan),
                    input=dict(changes=[dict(origin='committed', status='M', path=rel_path)]),
                )
                self.assertEqual(entry._resolve_local_viewer_js_tiers(res), expected_tiers)
                run_dir = Path(self.temp.name) / f'run-{label}'
                run_dir.mkdir()
                for marker in ('sender.complete', 'blob.complete', 'build.complete', 'ui.complete', 'visual.complete'):
                    (self.root / 'target' / marker).unlink(missing_ok=True)
                with (run_dir / 'fixture-output.log').open('w') as log, contextlib.redirect_stderr(log):
                    entry.execute(self.root, self.args, res, run_dir, self.env)
                self.assertEqual(res['status'], 'passed')
                cmds = res['groups'][0]['commands']
                self.assertEqual(len(cmds), expected_cmd_count)
                self.assertEqual(res['groups'][0]['business_tests_executed'], expected_biz_count)
                bindgen = res['viewer_tools']['wasm_bindgen']
                self.assertTrue(entry.viewer_complete(cmds, 'viewer_js_required', bindgen, viewer_tiers=expected_tiers))
                if expected_tiers != {'orthogonal': 'full', 'bfr': 'full'}:
                    # Unearned downgrade must be rejected when full tiers are required
                    self.assertFalse(entry.viewer_complete(cmds, 'viewer_js_required', bindgen))

        # Rename from sensitive orthogonal source to benign UI filename must still escalate orthogonal
        rename_res = dict(
            self.result(),
            plan=dict(targeted_plan),
            input=dict(changes=[dict(
                origin='committed',
                status='R100',
                old_path='crates/oasis7_viewer/software_safe_src/orthogonal_browser_blob.js',
                path='crates/oasis7_viewer/software_safe_src/war_declaration_quote_card.jsx',
            )]),
        )
        self.assertEqual(entry._resolve_local_viewer_js_tiers(rename_res), {'orthogonal': 'full', 'bfr': 'required'})
        for full_plan in (
            dict(targeted_plan, scope='full'),
            dict(targeted_plan, scope='explicit-full'),
            dict(targeted_plan, execution_profile='periodic-full'),
            dict(targeted_plan, execution_profile='candidate-full'),
            dict(targeted_plan, test_policy_changed=True),
        ):
            self.assertEqual(
                command.resolve_viewer_js_tiers(full_plan, ['crates/oasis7_viewer/software_safe_src/war_declaration_quote_card.jsx']),
                {'orthogonal': 'full', 'bfr': 'full'},
            )
        for dot_path in (
            '.github/actions/setup-ci-browser/action.yml',
            './.github/workflows/rust.yml',
            './/.github/workflows/rust.yml',
            '.cargo/config',
            '.cargo/config.toml',
            './.cargo/config.toml',
            '/crates/oasis7_viewer/software_safe_src/war_declaration_quote_card.jsx',
        ):
            with self.subTest(dot_path=dot_path):
                self.assertTrue(command.requires_full_viewer_bfr_path(dot_path))
                self.assertTrue(command.requires_full_json_features_path(dot_path))
        for bfr_sensitive in (
            'crates/oasis7_viewer/scripts/viewer-static-files.mjs',
            'crates/oasis7_viewer/scripts/viewer-compat-aliases.mjs',
            'crates/oasis7_viewer/software_safe_src/main.jsx',
            'crates/oasis7_viewer/software_safe_src/main.visual-test.jsx',
            'crates/oasis7_viewer/software_safe_src/pixel_world_bevy_bridge.js',
            'crates/oasis7_viewer/software_safe_src/pixel_world_mobile_safe_area.js',
            'crates/oasis7_viewer/software_safe_src/viewer_control_loss_module.js',
            'crates/oasis7_viewer/software_safe_src/viewer_ui_cards.jsx',
            'crates/oasis7_viewer/software_safe_src/viewer_semantic_timeout_module.js',
            'crates/oasis7_viewer/software_safe_src/viewer_auth_surface_module.js',
            'crates/oasis7_viewer/software_safe_src/viewer_authoritative_recovery_module.js',
            'crates/oasis7_viewer/software_safe_src/viewer_session_register_module.js',
            'crates/oasis7_viewer/software_safe_src/viewer_navigation.jsx',
            'crates/oasis7_viewer/software_safe_src/viewer_details_panel.jsx',
            'crates/oasis7_viewer/software_safe_src/viewer_world_stage_hero.jsx',
        ):
            with self.subTest(bfr_sensitive=bfr_sensitive):
                self.assertTrue(command.requires_full_viewer_bfr_path(bfr_sensitive))
        self.assertTrue(command.requires_full_viewer_orthogonal_path('crates/oasis7_viewer/scripts/viewer-compat-aliases.mjs'))


class WorkflowAdvisoryTests(GitFixture):
    def test_change_summary_deduplicates_renames_excludes_referenced_and_splits_docs(self):
        changes = [
            dict(origin='committed', status='M', path='crates/sample/src/lib.rs'),
            dict(origin='staged', status='R100', old_path='crates/sample/src/lib.rs', path='crates/sample/src/moved.rs'),
            dict(origin='unstaged', status='M', path='crates/sample/src/moved.rs'),
            dict(origin='untracked', status='??', path='crates/sample/src/lib.rs'),
            dict(origin='committed', status='C100', old_path='crates/sample/Cargo.toml', path='crates/sample/Cargo.copy.toml'),
            dict(origin='committed', status='M', path='doc/engineering/workflow/source-of-truth.md'),
            dict(origin='committed', status='M', path='testing-manual.md'),
            dict(origin='committed', status='M', path='.agents/roles/tpm.md'),
            dict(origin='committed', status='M', path='.github/pull_request_template.md'),
            dict(origin='committed', status='M', path='skills/oasis7/SKILL.md'),
            dict(origin='referenced', status='A', path='scripts/ignored-local.py'),
        ]
        code_files, doc_files = entry.summarize_task_changes(changes)
        self.assertEqual(doc_files, [
            '.agents/roles/tpm.md',
            'doc/engineering/workflow/source-of-truth.md',
            'testing-manual.md',
        ])
        self.assertEqual(code_files, [
            '.github/pull_request_template.md',
            'crates/sample/Cargo.copy.toml',
            'crates/sample/src/lib.rs',
            'crates/sample/src/moved.rs',
            'skills/oasis7/SKILL.md',
        ])

    def test_advisory_reminders_cover_main_branch_micro_pr_dirty_and_guideline_without_blocking(self):
        self.git('branch', '-M', 'main')
        self.install_policy(real=True)
        self.git('switch', '-c', 'task/micro-slice')
        self.write('crates/sample/src/lib.rs', 'pub fn value() -> usize { 2 }\n')
        self.write('doc/notes.md', '# doc sync\n')
        self.commit()
        self.write('crates/sample/src/uncommitted.rs', 'pub fn draft() {}\n')

        process = subprocess.run(
            [sys.executable, str(HERE / 'check-local.py'), '--profile', 'quick',
             '--dry-run', '--format', 'text', '--output-dir', str(self.reports)],
            cwd=self.root, capture_output=True, text=True, timeout=30)
        self.assertEqual(process.returncode, 0, process.stderr)
        self.assertIn('Task scope (advisory): 2 code file(s), 1 doc file(s), 1 commit(s) ahead of base', process.stdout)
        self.assertIn('Worktree has uncommitted or untracked changes', process.stdout)
        report = json.loads(process.stdout.split('Full result:\n', 1)[1])
        self.assertEqual(report['status'], 'planned')
        advisory = report['workflow_advisory']
        self.assertTrue(advisory['advisory_only'])
        self.assertEqual(advisory['branch'], 'task/micro-slice')
        self.assertFalse(advisory['on_main_branch'])
        self.assertEqual((advisory['code_file_count'], advisory['doc_file_count'], advisory['commits_ahead']), (2, 1, 1))
        self.assertFalse(advisory['exceeds_code_task_guideline'])

        (self.root / 'crates/sample/src/uncommitted.rs').unlink()
        affected = subprocess.run(
            [sys.executable, str(HERE / 'check-local.py'), '--profile', 'affected',
             '--dry-run', '--format', 'json', '--output-dir', str(self.reports)],
            cwd=self.root, capture_output=True, text=True, timeout=30)
        self.assertEqual(affected.returncode, 0, affected.stderr)
        affected_advisory = json.loads(affected.stdout)['workflow_advisory']
        self.assertTrue(any('Small code change (1 code file(s)) selects heavy CI (oasis7_required, rust_baseline)' in item
                            for item in affected_advisory['reminders']), affected_advisory['reminders'])

        for index in range(31):
            self.write(f'crates/sample/src/mod_{index:02d}.rs', f'pub const V_{index}: usize = {index};\n')
        self.commit()
        large = subprocess.run(
            [sys.executable, str(HERE / 'check-local.py'), '--profile', 'quick',
             '--dry-run', '--format', 'json', '--output-dir', str(self.reports)],
            cwd=self.root, capture_output=True, text=True, timeout=30)
        self.assertEqual(large.returncode, 0, large.stderr)
        large_report = json.loads(large.stdout)
        self.assertEqual(large_report['status'], 'planned')
        self.assertTrue(large_report['workflow_advisory']['exceeds_code_task_guideline'])
        self.assertEqual(large_report['workflow_advisory']['code_file_count'], 32)
        self.assertTrue(any('exceed the 30-file task guideline' in item
                            for item in large_report['workflow_advisory']['reminders']))

        detached = entry.build_workflow_advisory(
            'main', 0, dict(changes=[], dirty=False, untracked=False), dict(scope='targeted', groups=[]))
        self.assertTrue(detached['on_main_branch'])
        self.assertTrue(any('HEAD is on main' in item for item in detached['reminders']))


class Oasis7CiNativeLocalPlannerTests(GitFixture):
    _PACKAGED_V110_BUNDLE_DIR = None
    _PACKAGED_V110_CACHE_DIR = None

    @classmethod
    def _ensure_v110_bundle(cls):
        if cls._PACKAGED_V110_BUNDLE_DIR is not None:
            return cls._PACKAGED_V110_BUNDLE_DIR, cls._PACKAGED_V110_CACHE_DIR
        bundle_tmp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(bundle_tmp.cleanup)
        bundle_dir = Path(bundle_tmp.name) / 'bundle'
        cache_dir = Path(bundle_tmp.name) / 'bin-cache'
        gov_dir = HERE / 'governance'
        sys.path.insert(0, str(gov_dir))
        try:
            from ci_launcher.oasis7_ci_launcher import (
                package_frozen_rust_bundle,
                resolve_or_bootstrap_binary,
            )
        finally:
            sys.path.pop(0)
        import re, tomllib
        repo_root = HERE.parent
        tool_ver = str(
            tomllib.loads((repo_root / 'tools' / 'oasis7-ci' / 'Cargo.toml').read_text(encoding='utf-8'))['package']['version']
        )
        staged_src = Path(bundle_tmp.name) / 'clean-src'
        staged_src.mkdir()
        for fn in ('Cargo.toml', 'Cargo.lock'):
            (staged_src / fn).write_text((repo_root / 'tools' / 'oasis7-ci' / fn).read_text(encoding='utf-8'), encoding='utf-8')
        shutil.copytree(repo_root / 'tools' / 'oasis7-ci' / 'src', staged_src / 'src')
        package_frozen_rust_bundle(
            staged_src,
            bundle_dir,
            ci_version=tool_ver,
            measure_host_binary=True,
            overwrite=True,
        )
        resolve_or_bootstrap_binary(
            bundle_dir,
            cache_root=cache_dir,
            max_bootstrap_seconds=60.0,
        )
        cls._PACKAGED_V110_BUNDLE_DIR = bundle_dir
        cls._PACKAGED_V110_CACHE_DIR = cache_dir
        return bundle_dir, cache_dir

    def _install_rust_v110_policy(self, *, poison_legacy=True):
        bundle_dir, cache_dir = self._ensure_v110_bundle()
        repo_root = HERE.parent
        for name in ('ci-required-scope.json', 'ci-ordinary-harness-costs.json', 'ci-formal-process-suites.json', 'cargo-dev-architecture.json'):
            self.write('scripts/' + name, (HERE / name).read_text(encoding='utf-8'))
        import re, tomllib
        tool_ver = str(
            tomllib.loads((repo_root / 'tools' / 'oasis7-ci' / 'Cargo.toml').read_text(encoding='utf-8'))['package']['version']
        )
        raw_pol = (repo_root / 'ci/policy.toml').read_text(encoding='utf-8')
        self.write('ci/policy.toml', re.sub(r'^ci_version\s*=\s*"[^"]+"', f'ci_version = "{tool_ver}"', raw_pol, count=1, flags=re.M))
        for bf in sorted(bundle_dir.rglob('*')):
            if bf.is_file():
                rel = bf.relative_to(bundle_dir).as_posix()
                self.write('third_party/oasis7-ci/' + rel, bf.read_text(encoding='utf-8'))
        for sub in ('ci_admission', 'ci_launcher', 'ci_replay', 'ci_baseline'):
            src_sub = HERE / 'governance' / sub
            for gf in sorted(src_sub.rglob('*')):
                if gf.is_file() and '__pycache__' not in gf.parts and not gf.name.endswith('.pyc'):
                    if gf.name.startswith('test_'):
                        continue
                    rel = gf.relative_to(HERE).as_posix()
                    self.write('scripts/' + rel, gf.read_text(encoding='utf-8'))
        if poison_legacy:
            self.write('scripts/plan-rust-required-scope.py', 'raise RuntimeError("legacy python-v0 planner must not run")\n')
        else:
            self.write(
                'scripts/plan-rust-required-scope.py',
                'import json, pathlib, sys\nLOCAL_INPUTS_VERSION = 1\n'
                'plan = {"groups": ["baseline"], "reasons": ["legacy-python-v0-fallback"], "scope": "targeted"}\n'
                'pathlib.Path(sys.argv[sys.argv.index("--output") + 1]).write_text(json.dumps(plan))\n',
            )
        self.base = self.commit()
        self.git('update-ref', 'refs/remotes/origin/main', self.base)
        return cache_dir

    def test_builtin_rust_scanner_resolves_referenced_inputs_without_python_planner(self):
        self.write(
            'crates/sample/src/lib.rs',
            'mod hidden;\n#[path="other.rs"] mod other;\n'
            'const DATA: &str = include_str!("../../../ignored.txt");\n',
        )
        self.write('crates/sample/src/hidden.rs', 'pub fn hidden() {}\n')
        self.write('crates/sample/src/other.rs', 'pub fn other() {}\n')
        self.write('ignored.txt', 'input\n')
        snapshot = inputs.capture(self.root, self.base)
        self.assertEqual(
            inputs.referenced_inputs(self.root, snapshot, None),
            {'ignored.txt', 'crates/sample/src/hidden.rs'},
        )

    def test_oasis7_ci_v110_plans_clean_and_dirty_worktrees_and_honors_fallback_switch(self):
        cache_dir = self._install_rust_v110_policy(poison_legacy=True)
        run_env = dict(os.environ, OASIS7_CI_CACHE_ROOT=str(cache_dir), OASIS7_CI_PREBUILT_DIR=str(cache_dir / 'no-prebuilt'))

        # 1. Dirty docs-only worktree (staged + unstaged + untracked) via oasis7-ci v1.1.0
        self.write('README.md', '# staged\n')
        self.git('add', 'README.md')
        self.write('README.md', '# unstaged\n')
        self.write('doc/new-guide.md', '# guide\n')
        dirty_res = subprocess.run(
            [sys.executable, str(HERE / 'check-local.py'), '--profile', 'affected',
             '--dry-run', '--format', 'json', '--output-dir', str(self.reports)],
            cwd=self.root, env=run_env, capture_output=True, text=True, timeout=60,
        )
        self.assertEqual(dirty_res.returncode, 0, dirty_res.stderr)
        dirty_report = json.loads(dirty_res.stdout)
        self.assertEqual(dirty_report['status'], 'planned')
        self.assertEqual(dirty_report['policy']['carrier_kind'], 'rust-cli-v1')
        self.assertEqual(dirty_report['planner']['engine'], 'oasis7-ci')
        import re, tomllib
        expected_tool_ver = str(
            tomllib.loads((HERE.parent / 'tools' / 'oasis7-ci' / 'Cargo.toml').read_text(encoding='utf-8'))['package']['version']
        )
        self.assertEqual(dirty_report['planner']['ci_version'], expected_tool_ver)
        self.assertEqual(dirty_report['plan']['groups'], ['baseline', 'site_quality'])
        self.assertIn('local_inputs', dirty_report['plan'])
        self.assertNotEqual(
            dirty_report['plan']['local_inputs']['index_tree'],
            dirty_report['plan']['local_inputs']['worktree_tree'],
        )

        # 1b. Dirty unstaged Rust #[test] attribute edit sets test_policy_changed=True while keeping real source_sha
        (self.root / 'doc/new-guide.md').unlink(missing_ok=True)
        self.git('reset', '-q', 'HEAD', '--', 'README.md')
        self.git('checkout', '--', 'README.md')
        self.write(
            'crates/sample/src/lib.rs',
            'pub fn value() -> usize { 1 }\n#[cfg(test)]\nmod tests { #[test] fn added_dirty_test() {} }\n',
        )
        dirty_pol_res = subprocess.run(
            [sys.executable, str(HERE / 'check-local.py'), '--profile', 'affected',
             '--dry-run', '--format', 'json', '--output-dir', str(self.reports)],
            cwd=self.root, env=dict(run_env, OASIS7_CHECK_LOCAL_PLANNER='rust'),
            capture_output=True, text=True, timeout=60,
        )
        self.assertEqual(dirty_pol_res.returncode, 0, dirty_pol_res.stderr)
        dirty_pol_report = json.loads(dirty_pol_res.stdout)
        self.assertTrue(dirty_pol_report['plan']['test_policy_changed'])
        self.assertEqual(dirty_pol_report['plan']['source_sha'], self.base)
        self.git('checkout', '--', 'crates/sample/src/lib.rs')

        # 2. Clean committed Rust crate edit + ignored referenced Rust module closure (zero python-v0 execution)
        (self.root / 'doc/new-guide.md').unlink(missing_ok=True)
        self.git('reset', '-q', 'HEAD', '--', 'README.md')
        self.git('checkout', '--', 'README.md')
        self.write('crates/sample/src/lib.rs', 'mod hidden;\npub fn value() -> usize { 42 }\n')
        self.commit()
        self.write('crates/sample/src/hidden.rs', 'pub fn hidden_helper() {}\n')
        rust_res = subprocess.run(
            [sys.executable, str(HERE / 'check-local.py'), '--profile', 'affected',
             '--dry-run', '--format', 'json', '--output-dir', str(self.reports)],
            cwd=self.root, env=dict(run_env, OASIS7_CHECK_LOCAL_PLANNER='rust'),
            capture_output=True, text=True, timeout=60,
        )
        self.assertEqual(rust_res.returncode, 0, rust_res.stderr)
        rust_report = json.loads(rust_res.stdout)
        self.assertEqual(rust_report['status'], 'planned')
        self.assertEqual(rust_report['planner']['engine'], 'oasis7-ci')
        self.assertEqual(rust_report['plan']['groups'], ['baseline', 'oasis7_required', 'rust_baseline'])
        self.assertIn('crates/sample/src/hidden.rs', rust_report['input']['referenced_paths'])

        # 3. Invalid OASIS7_CHECK_LOCAL_PLANNER blocks without echoing untrusted value
        secret_bad = 'invalid-secret-token-9803'
        bad_res = subprocess.run(
            [sys.executable, str(HERE / 'check-local.py'), '--profile', 'affected',
             '--dry-run', '--format', 'json', '--output-dir', str(self.reports)],
            cwd=self.root, env=dict(run_env, OASIS7_CHECK_LOCAL_PLANNER=secret_bad),
            capture_output=True, text=True, timeout=30,
        )
        self.assertEqual(bad_res.returncode, 2, bad_res.stderr)
        self.assertEqual(json.loads(bad_res.stdout)['status'], 'blocked')
        self.assertNotIn(secret_bad, bad_res.stdout + bad_res.stderr)

        # 4. Explicit OASIS7_CHECK_LOCAL_PLANNER=python-v0 uses legacy fallback
        (self.root / 'crates/sample/src/hidden.rs').unlink()
        self._install_rust_v110_policy(poison_legacy=False)
        fallback_res = subprocess.run(
            [sys.executable, str(HERE / 'check-local.py'), '--profile', 'affected',
             '--dry-run', '--format', 'json', '--output-dir', str(self.reports)],
            cwd=self.root, env=dict(run_env, OASIS7_CHECK_LOCAL_PLANNER='python-v0'),
            capture_output=True, text=True, timeout=30,
        )
        self.assertEqual(fallback_res.returncode, 0, fallback_res.stderr)
        fallback_report = json.loads(fallback_res.stdout)
        self.assertEqual(fallback_report['selection_reasons'], ['legacy-python-v0-fallback'])

        # 5. Pre-v1.1.0 (v1.0.0) baseline falls back to python-v0 under auto even with PATH=/usr/bin:/bin (no rustc/cargo)
        repo_root = HERE.parent
        v100_pol = re.sub(
            r'^ci_version\s*=\s*"[^"]+"',
            'ci_version = "1.0.0"',
            (repo_root / 'ci/policy.toml').read_text(encoding='utf-8'),
            count=1,
            flags=re.M,
        )
        self.write('ci/policy.toml', v100_pol)
        self.write(
            'third_party/oasis7-ci/RELEASE_MANIFEST.json',
            json.dumps(
                {
                    'schema_version': 1,
                    'ci_version': '1.0.0',
                    'source_tree_sha256': '1' * 64,
                    'linux_x86_64_bin_sha256': '2' * 64,
                },
                indent=2,
            )
            + '\n',
        )
        self.base = self.commit()
        self.git('update-ref', 'refs/remotes/origin/main', self.base)
        self.write('doc/no-rust-host.md', '# docs only on stripped host\n')
        stripped_env = {'PATH': '/usr/bin:/bin', 'HOME': str(self.reports)}
        v100_auto = subprocess.run(
            [sys.executable, str(HERE / 'check-local.py'), '--profile', 'affected',
             '--dry-run', '--format', 'json', '--output-dir', str(self.reports)],
            cwd=self.root, env=stripped_env, capture_output=True, text=True, timeout=30,
        )
        self.assertEqual(v100_auto.returncode, 0, v100_auto.stdout + v100_auto.stderr)
        v100_report = json.loads(v100_auto.stdout)
        self.assertEqual(v100_report['status'], 'planned')
        self.assertEqual(v100_report['selection_reasons'], ['legacy-python-v0-fallback'])

        v100_rust = subprocess.run(
            [sys.executable, str(HERE / 'check-local.py'), '--profile', 'affected',
             '--dry-run', '--format', 'json', '--output-dir', str(self.reports)],
            cwd=self.root, env=dict(stripped_env, OASIS7_CHECK_LOCAL_PLANNER='rust'),
            capture_output=True, text=True, timeout=30,
        )
        self.assertEqual(v100_rust.returncode, 2, v100_rust.stderr)
        self.assertIn('predates v1.1.0', json.loads(v100_rust.stdout)['reason'])


class VendoredQualificationScopeTests(unittest.TestCase):
    PR_FAST_PLAN = {
        'scope': 'targeted',
        'execution_profile': 'pr-fast',
        'test_policy_changed': False,
    }

    def test_unrelated_crate_edits_defer_all_three_on_pr_fast(self):
        self.assertEqual(
            command.select_vendored_qualification_targets(
                self.PR_FAST_PLAN,
                ['crates/oasis7_runtime/src/lib.rs', 'crates/oasis7_world_state/src/lib.rs'],
            ),
            (),
        )

    def test_targeted_vendor_and_fixture_paths_select_matching_target(self):
        self.assertEqual(
            command.select_vendored_qualification_targets(self.PR_FAST_PLAN, ['vendor/rustls-0.23.46/src/lib.rs']),
            ('rustls',),
        )
        self.assertEqual(
            command.select_vendored_qualification_targets(self.PR_FAST_PLAN, ['scripts/fixtures/gateway-ring-namespace/probe-main.rs.in']),
            ('ring',),
        )
        self.assertEqual(
            command.select_vendored_qualification_targets(self.PR_FAST_PLAN, ['scripts/ci-prepare-linux-gateway-h2-fixtures.py']),
            ('h2',),
        )
        self.assertEqual(
            command.select_vendored_qualification_targets(
                self.PR_FAST_PLAN,
                ['vendor/h2-0.4.15/Cargo.toml', 'vendor/rustls-0.23.46/Cargo.toml'],
            ),
            ('rustls', 'h2'),
        )

    def test_shared_paths_and_non_pr_fast_plans_fail_closed_to_all(self):
        for shared in (
            'Cargo.toml',
            'Cargo.lock',
            'rust-toolchain.toml',
            '.cargo/config.toml',
            'scripts/ci-tests.sh',
            'scripts/ci-local-check-command.py',
            '.github/workflows/rust.yml',
        ):
            with self.subTest(shared=shared):
                self.assertEqual(
                    command.select_vendored_qualification_targets(self.PR_FAST_PLAN, [shared]),
                    command.VENDORED_QUALIFICATION_TARGETS,
                )

        for plan in (
            {'scope': 'full', 'execution_profile': 'pr-fast', 'test_policy_changed': False},
            {'scope': 'targeted', 'execution_profile': 'main-fast', 'test_policy_changed': False},
            None,
        ):
            with self.subTest(plan=plan):
                self.assertEqual(
                    command.select_vendored_qualification_targets(plan, ['crates/oasis7_runtime/src/lib.rs']),
                    command.VENDORED_QUALIFICATION_TARGETS,
                )

        # Adding #[test] in an unrelated business crate sets test_policy_changed=True on pr-fast;
        # verified git diff still safely defers untouched standalone vendored qualifications.
        self.assertEqual(
            command.select_vendored_qualification_targets(
                {'scope': 'targeted', 'execution_profile': 'pr-fast', 'test_policy_changed': True},
                ['crates/oasis7_runtime/src/lib.rs'],
            ),
            (),
        )

        self.assertEqual(
            command.select_vendored_qualification_targets(self.PR_FAST_PLAN, []),
            command.VENDORED_QUALIFICATION_TARGETS,
        )
        self.assertEqual(
            command.select_vendored_qualification_targets(self.PR_FAST_PLAN, ['../outside']),
            command.VENDORED_QUALIFICATION_TARGETS,
        )

    def test_resolve_targets_verifies_real_pr_merge_commit_and_fails_closed_on_tampering(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp) / 'repo'
            repo.mkdir()
            git = lambda *args: subprocess.check_output(['git', '-C', str(repo), *args], text=True).strip()
            git('init', '-b', 'main')
            git('config', 'user.email', 'test@example.com')
            git('config', 'user.name', 'Test')
            (repo / 'crates/oasis7_runtime/src').mkdir(parents=True)
            (repo / 'crates/oasis7_runtime/src/lib.rs').write_text('pub fn a() {}\n')
            git('add', '.')
            git('commit', '-m', 'base')
            base_sha = git('rev-parse', 'HEAD')

            git('checkout', '-b', 'feature')
            (repo / 'crates/oasis7_runtime/src/lib.rs').write_text('pub fn a() -> i32 { 1 }\n')
            git('commit', '-am', 'feature edit')
            pr_head = git('rev-parse', 'HEAD')

            git('checkout', 'main')
            git('merge', '--no-ff', 'feature', '-m', 'merge pr')
            merge_sha = git('rev-parse', 'HEAD')

            plan_path = Path(tmp) / 'selection.json'
            plan_path.write_text(json.dumps(self.PR_FAST_PLAN))
            event_path = Path(tmp) / 'event.json'
            event_path.write_text(json.dumps({
                'pull_request': {'base': {'sha': base_sha}, 'head': {'sha': pr_head}},
            }))
            env = {
                'GITHUB_ACTIONS': 'true',
                'GITHUB_EVENT_NAME': 'pull_request',
                'GITHUB_EVENT_PATH': str(event_path),
                'OASIS7_PRODUCT_DOC_BASE': base_sha,
                'OASIS7_PRODUCT_DOC_HEAD': merge_sha,
            }
            self.assertEqual(command.resolve_vendored_qualification_targets(str(plan_path), repo, env), ())
            self.assertEqual(
                command.resolve_vendored_qualification_targets(str(plan_path), repo, env | {'OASIS7_LOCAL_CHECK': '1'}),
                command.VENDORED_QUALIFICATION_TARGETS,
            )
            self.assertEqual(
                command.resolve_vendored_qualification_targets(str(plan_path), repo, env | {'GITHUB_EVENT_NAME': 'push'}),
                command.VENDORED_QUALIFICATION_TARGETS,
            )
            self.assertEqual(
                command.resolve_vendored_qualification_targets(None, repo, env),
                command.VENDORED_QUALIFICATION_TARGETS,
            )


if __name__ == '__main__':
    unittest.main()
