#!/usr/bin/env python3
"""Exercise the actual dependency archive checkpoint without remote writes."""
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch
from urllib.error import HTTPError


HERE = Path(__file__).resolve().parents[1]
# Keep sibling production helpers importable before and after scripts/tests relocation.
sys.path.insert(0, str(HERE))
ROOT = HERE.parent
spec = importlib.util.spec_from_file_location('admission', Path(__file__).resolve().parents[1] / 'ci-rust-cache-admission.py')
admission = importlib.util.module_from_spec(spec)
spec.loader.exec_module(admission)


class AdmissionTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.workspace = self.root / 'workspace'
        self.workspace.mkdir()
        subprocess.run(['git', 'init', '-q', '-b', 'main', str(self.workspace)], check=True)
        subprocess.run(['git', '-C', str(self.workspace), '-c', 'user.name=CI fixture',
                        '-c', 'user.email=ci-fixture@example.invalid', 'commit', '-q',
                        '--allow-empty', '-m', 'trusted cache source'], check=True)
        self.source_sha = subprocess.check_output(
            ['git', '-C', str(self.workspace), 'rev-parse', 'HEAD'], text=True).strip()
        self.archive_dir = self.root / 'cache-run'
        self.archive_dir.mkdir()
        self.archive = self.archive_dir / 'cache.tgz'
        self.archive.write_bytes(b'x' * 100)
        (self.archive_dir / 'manifest.txt').write_text('payload\n')
        self.environment = dict(os.environ, GITHUB_ACTIONS='true', RUNNER_OS='Linux', RUNNER_ARCH='X64',
            GITHUB_REPOSITORY='nil-studio/oasis7', GITHUB_REF='refs/heads/main', GITHUB_SHA=self.source_sha,
            GITHUB_WORKFLOW_SHA=self.source_sha, GITHUB_RUN_ID='42', GITHUB_EVENT_NAME='schedule',
            GITHUB_JOB='shared-native-cache', GITHUB_WORKFLOW_REF='nil-studio/oasis7/.github/workflows/rust-cache.yml@refs/heads/main',
            GITHUB_WORKSPACE=str(self.workspace), RUNNER_TEMP=str(self.root), GH_TOKEN='fixture-secret',
            OASIS7_DEPENDENCY_CACHE_FAMILY='shared-native', OASIS7_DEPENDENCY_CACHE_BUDGET_BYTES='1000')
        self.environment['INPUT_SHARED-KEY'] = admission.FAMILIES['shared-native'][0]
        self.api = Mock()
        self.api.repository = 'nil-studio/oasis7'
        self.run = dict(id=42, head_sha=self.source_sha, head_branch='main', event='schedule',
                        path='.github/workflows/rust-cache.yml', repository={'full_name': 'nil-studio/oasis7'})
        self.api.request.side_effect = lambda method, path: self.run if path == '/actions/runs/42' else {'max_cache_size_gb': 10}
        self.api.list_caches.return_value = []

    def entry(self, size=900, **overrides):
        result = dict(id=1, key='other-family', version='v1', ref='refs/pull/1/merge',
                      size_in_bytes=size, created_at='2026-10-24T00:00:00Z', last_accessed_at='2026-10-24T00:00:00Z')
        return result | overrides

    def args(self):
        return ['--posix', '-cf', 'cache.tgz', '--exclude', 'cache.tgz', '-P', '-C',
                str(self.workspace), '--files-from', 'manifest.txt', '-z']

    def test_report_family_preserves_only_registered_public_labels(self):
        for family in admission.FAMILIES:
            with self.subTest(family=family):
                environment = self.environment | {'OASIS7_DEPENDENCY_CACHE_FAMILY': family}
                self.assertEqual(admission.empty_report(environment)['family'], family)
        for family in (None, '', 'unknown', 'SHARED-NATIVE', 'shared-native ',
                       'fixture-only-secret\n::error::untrusted-family'):
            with self.subTest(family=family):
                environment = self.environment | {'OASIS7_DEPENDENCY_CACHE_FAMILY': family}
                self.assertIsNone(admission.empty_report(environment)['family'])

    def test_unknown_family_is_not_echoed_at_any_denied_checkpoint(self):
        sentinel = 'fixture-only-secret\n::error::untrusted-family'
        environment = self.environment | {'OASIS7_DEPENDENCY_CACHE_FAMILY': sentinel,
                                         'GITHUB_STEP_SUMMARY': str(self.root / 'summary.md')}
        cases = (
            ('writer', lambda: admission.check_archive(self.archive, environment, self.api),
             'unknown dependency cache writer family'),
            ('archive', lambda: admission.check_archive(self.root / 'missing', environment, self.api),
             'cache archive or event could not be read'),
        )
        for name, check, reason in cases:
            with self.subTest(checkpoint=name), patch('sys.stdout', new_callable=io.StringIO) as output:
                report = check()
                admission.emit_report(report, environment)
                self.assertFalse(report['allowed'])
                self.assertEqual(report['reason'], reason)
                self.assertIsNone(json.loads(output.getvalue().splitlines()[0])['family'])
                self.assertNotIn('fixture-only-secret', output.getvalue())
        with patch('sys.stdout', new_callable=io.StringIO) as output, \
                patch.object(admission.subprocess, 'run') as tar:
            result = admission.run_tar(['-cf', 'cache.tgz'], environment, self.archive_dir, api=self.api)
        self.assertEqual(result, admission.DENIED)
        self.assertIsNone(json.loads(output.getvalue().splitlines()[0])['family'])
        self.assertNotIn('fixture-only-secret', output.getvalue())
        tar.assert_not_called()
        with patch.dict(os.environ, environment, clear=True), \
                patch('sys.stdout', new_callable=io.StringIO) as output:
            result = admission.main(['check', '--archive', str(self.root / 'missing')])
        self.assertEqual(result, admission.DENIED)
        self.assertIsNone(json.loads(output.getvalue().splitlines()[0])['family'])
        self.assertNotIn('fixture-only-secret', output.getvalue())
        self.assertNotIn('fixture-only-secret', (self.root / 'summary.md').read_text())
        self.api.request.assert_not_called()
        self.api.list_caches.assert_not_called()

    def test_full_core_exact_main_inventory_and_capacity(self):
        namespace, workflow, job = admission.FAMILIES['full-regression']
        key = 'v0-rust-' + namespace + '-Linux-x64-01234567-abcdef01'
        self.run['path'] = workflow
        env = self.environment | {
            'GITHUB_JOB': job, 'GITHUB_WORKFLOW_REF': f'nil-studio/oasis7/{workflow}@refs/heads/main',
            'INPUT_SHARED-KEY': namespace, 'INPUT_CACHE-PROVIDER': 'github',
            'OASIS7_DEPENDENCY_CACHE_FAMILY': 'full-regression', 'OASIS7_FULL_SHARD': 'core',
            'STATE_RUST_CACHE_CONFIG': json.dumps({'cacheKey': key})}
        check = lambda **changes: admission.check_archive(self.archive, env | changes, self.api)
        self.assertTrue(check()['allowed'])
        for shard in ('support', 'wasmtime', ''):
            self.assertFalse(check(OASIS7_FULL_SHARD=shard)['allowed'])
        self.assertFalse(check(GITHUB_JOB='candidate-full-regression')['allowed'])
        self.assertFalse(check(STATE_RUST_CACHE_CONFIG='{}')['allowed'])
        self.assertFalse(check(GITHUB_SHA='a'*40)['allowed'])
        self.api.list_caches.return_value = [self.entry(801)]
        self.assertEqual(check()['reason'], 'ordinary workspace headroom')
        row = self.entry(50, key=key, ref='refs/heads/main')
        for change in ({'ref': 'refs/pull/1/merge'}, {'key': key+'-other'}, {'size_in_bytes': 0}):
            self.api.list_caches.return_value = [row | change]
            self.assertIsNone(admission.full_entry(env, self.api))
        self.api.list_caches.return_value = [row]
        self.assertFalse(check()['allowed'])
        self.assertEqual(admission.confirm_full(env, self.api), 0)

    def test_final_compressed_bytes_count_every_family_and_ref(self):
        self.api.list_caches.return_value = [self.entry(800)]
        result = admission.check_archive(self.archive, self.environment, self.api)
        self.assertTrue(result['allowed'])
        self.assertEqual(result['archive_bytes'], 100)
        self.assertEqual(result['projected_repository_bytes'], 900)
        self.assertEqual(result['ordinary_workspace_reserved_bytes'], 100)
        self.api.list_caches.return_value = [self.entry(801)]
        result = admission.check_archive(self.archive, self.environment, self.api)
        self.assertFalse(result['allowed'])
        self.assertEqual(result['reason'], 'ordinary workspace headroom')
        self.api.list_caches.return_value = [self.entry(901)]
        result = admission.check_archive(self.archive, self.environment, self.api)
        self.assertFalse(result['allowed'])
        self.assertEqual(result['reason'], 'repository cache capacity gap')
        self.api.delete_cache.assert_not_called()

    def test_formal_dependency_writers_bind_profile_namespace_and_main_full_events(self):
        for component in ('debug', 'endpoint'):
            family = 'formal-' + component
            namespace = 'ci-' + family + '-deps-trusted-v1'
            environment = self.environment | dict(OASIS7_DEPENDENCY_CACHE_FAMILY=family,
                                                  GITHUB_JOB=family + '-build-trusted',
                                                  GITHUB_WORKFLOW_REF='nil-studio/oasis7/.github/workflows/rust.yml@refs/heads/main')
            environment['INPUT_SHARED-KEY'] = namespace
            self.run['event'] = 'schedule'
            self.run['path'] = '.github/workflows/rust.yml'
            with self.subTest(component=component):
                self.assertTrue(admission.check_archive(self.archive, environment, self.api)['allowed'])
                for change in ({'GITHUB_JOB': family + '-build'}, {'GITHUB_JOB': 'formal-test-build-trusted'},
                               {'INPUT_SHARED-KEY': 'ci-shared-native-trusted-v3'},
                               {'INPUT_SHARED-KEY': 'ci-shared-native-trusted-v4'},
                               {'GITHUB_WORKFLOW_REF': 'nil-studio/oasis7/.github/workflows/rust-cache.yml@refs/heads/main'},
                               {'INPUT_SHARED-KEY': 'ci-formal-' + ('endpoint' if component == 'debug' else 'debug') + '-deps-trusted-v1'},
                               {'GITHUB_EVENT_NAME': 'push'}, {'GITHUB_EVENT_NAME': 'pull_request'},
                               {'GITHUB_REF': 'refs/pull/1/merge'}, {'RUNNER_ARCH': 'ARM64'},
                               {'GITHUB_WORKFLOW_SHA': 'b' * 40}):
                    with self.subTest(change=change):
                        self.assertFalse(admission.check_archive(self.archive, environment | change, self.api)['allowed'])
                self.run['path'] = '.github/workflows/rust-cache.yml'
                self.assertFalse(admission.check_archive(self.archive, environment, self.api)['allowed'])
                self.run['path'] = '.github/workflows/rust.yml'
                event = self.root / (component + '-event.json')
                environment.update(GITHUB_EVENT_NAME='workflow_dispatch', GITHUB_EVENT_PATH=str(event))
                self.run['event'] = 'workflow_dispatch'
                for mode in ('full', 'pr-fast', None):
                    event.write_text(json.dumps({'inputs': {'run_mode': mode}}))
                    self.assertEqual(admission.check_archive(self.archive, environment, self.api)['allowed'], mode == 'full')
                event.write_text(json.dumps({'inputs': {'run_mode': 'full'}}))
                self.api.list_caches.return_value = [self.entry(901)]
                self.assertFalse(admission.check_archive(self.archive, environment, self.api)['allowed'])
                self.api.list_caches.return_value = []
        self.api.delete_cache.assert_not_called()

    def test_formal_image_dependency_writers_require_their_exact_role_source_and_namespace(self):
        self.run.update(event='schedule', path='.github/workflows/rust.yml')
        for component, other in (('debug', 'endpoint'), ('endpoint', 'debug')):
            family = f'formal-{component}-image'
            namespace, workflow, job = admission.FAMILIES[family]
            image = 'ghcr.io/nil-studio/oasis7/ci-rust-build@sha256:' + namespace.rsplit('-image-', 1)[1]
            environment = self.environment | {
                'OASIS7_DEPENDENCY_CACHE_FAMILY': family, 'RUST_FORMAL_BUILD_IMAGE': image,
                'GITHUB_JOB': job, 'GITHUB_EVENT_NAME': 'schedule',
                'GITHUB_WORKFLOW_REF': f'nil-studio/oasis7/{workflow}@refs/heads/main',
                'INPUT_SHARED-KEY': namespace, 'INPUT_CACHE-PROVIDER': 'github',
            }
            self.assertIn(namespace, admission.maintenance.DEPENDENCY_NAMESPACES)
            self.assertTrue(admission.check_archive(self.archive, environment, self.api)['allowed'])
            for override in ({'GITHUB_JOB': f'formal-{other}-build-trusted'},
                             {'INPUT_SHARED-KEY': f'ci-formal-{component}-deps-trusted-v1'},
                             {'INPUT_SHARED-KEY': admission.FAMILIES[f'formal-{other}-image'][0]},
                             {'RUST_FORMAL_BUILD_IMAGE': image[:-1] + ('1' if image.endswith('0') else '0')},
                             {'INPUT_CACHE-PROVIDER': 'other'}, {'GITHUB_EVENT_NAME': 'push'},
                             {'GITHUB_WORKSPACE': str(self.root)}):
                with self.subTest(component=component, override=override):
                    self.api.list_caches.reset_mock()
                    self.assertFalse(admission.check_archive(self.archive, environment | override, self.api)['allowed'])
                    self.api.list_caches.assert_not_called()

    def test_image_writer_binds_the_main_dispatch_and_exact_namespace(self):
        mode = self.root / 'image-event.json'
        mode.write_text(json.dumps({'inputs': {'run_mode': 'image-native'}}))
        namespace, _, job = admission.FAMILIES['rust-image-native']
        self.assertEqual(namespace, admission.maintenance.RUST_IMAGE_DEPENDENCY_NAMESPACE)
        environment = self.environment | {
            'OASIS7_DEPENDENCY_CACHE_FAMILY': 'rust-image-native',
            'INPUT_SHARED-KEY': namespace, 'GITHUB_JOB': job,
            'GITHUB_EVENT_NAME': 'workflow_dispatch', 'GITHUB_EVENT_PATH': str(mode),
        }
        self.run['event'] = 'workflow_dispatch'
        self.assertTrue(admission.check_archive(self.archive, environment, self.api)['allowed'])
        for change in ({'GITHUB_REF': 'refs/pull/1/merge'}, {'GITHUB_EVENT_NAME': 'pull_request'},
                       {'INPUT_SHARED-KEY': 'ci-shared-native-trusted-v4'},
                       {'INPUT_SHARED-KEY': 'ci-rust-build-' + 'a' * 64},
                       {'GITHUB_JOB': 'shared-native-cache'}, {'GITHUB_WORKFLOW_SHA': 'a' * 40}):
            with self.subTest(change=change):
                self.assertFalse(admission.check_archive(self.archive, environment | change, self.api)['allowed'])
        mode.write_text(json.dumps({'inputs': {'run_mode': 'full'}}))
        self.assertTrue(admission.check_archive(self.archive, environment, self.api)['allowed'])
        mode.write_text(json.dumps({'inputs': {'run_mode': 'pr-fast'}}))
        self.assertFalse(admission.check_archive(self.archive, environment, self.api)['allowed'])
        self.run['event'] = 'schedule'
        scheduled = environment | {'GITHUB_EVENT_NAME': 'schedule'}
        self.assertTrue(admission.check_archive(self.archive, scheduled, self.api)['allowed'])
        self.assertFalse(admission.check_archive(self.archive, scheduled | {'GITHUB_EVENT_NAME': 'push'}, self.api)['allowed'])

    def test_component_image_writers_keep_main_source_namespace_and_capacity_boundaries(self):
        self.assertNotIn('rust-image-tooling', admission.FAMILIES)
        self.assertFalse(admission.check_archive(
            self.archive,
            self.environment | {
                'OASIS7_DEPENDENCY_CACHE_FAMILY': 'rust-image-tooling',
                'INPUT_SHARED-KEY': 'ci-rust-build-d35b866df7219a041165b3da463865465f8c3ab481a315c2b9a5afe23c92cecc',
                'GITHUB_JOB': 'rust-image-component-cache',
            },
            self.api,
        )['allowed'])
        images = {
            'rust-image-components': 'ci-rust-build-components-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
            'rust-image-net': 'ci-rust-wasm-build-89efcdde2602461c01aa48a2b9043fe2caf42b8a4c8233beef8aaa4bd55ee1ae',
            'rust-image-support': 'ci-rust-package-runtime-48e81d11cd3b7f7195d262ecdb86e01effbe3fa6727d6eaebaf496a898ebc46e',
            'rust-image-viewer': 'ci-rust-viewer-ab5aea13d7826812d51effa260df85bffaae9c57643b128067167f991aa72f55',
        }
        event = self.root / 'component-image-event.json'
        for family, namespace in images.items():
            with self.subTest(family=family):
                environment = self.environment | {
                    'OASIS7_DEPENDENCY_CACHE_FAMILY': family,
                    'INPUT_SHARED-KEY': namespace, 'GITHUB_JOB': 'rust-image-component-cache',
                }
                self.run['event'] = 'schedule'
                self.assertTrue(admission.check_archive(self.archive, environment, self.api)['allowed'])
                self.assertIn(namespace, admission.maintenance.DEPENDENCY_NAMESPACES)
                self.run['event'] = 'push'
                push_env = environment | {'GITHUB_EVENT_NAME': 'push'}
                self.assertTrue(admission.check_archive(self.archive, push_env, self.api)['allowed'])
                self.assertFalse(admission.check_archive(self.archive, push_env | {'GITHUB_REF': 'refs/heads/topic'}, self.api)['allowed'])
                self.assertFalse(admission.check_archive(self.archive, push_env | {'GITHUB_WORKFLOW_SHA': 'a' * 40}, self.api)['allowed'])
                self.run['event'] = 'schedule'
                for change in ({'GITHUB_REF': 'refs/pull/1/merge'}, {'GITHUB_EVENT_NAME': 'pull_request'},
                               {'INPUT_SHARED-KEY': 'ci-shared-native-trusted-v4'},
                               {'INPUT_SHARED-KEY': admission.maintenance.RUST_IMAGE_DEPENDENCY_NAMESPACE},
                               {'GITHUB_JOB': 'rust-image-native-cache'}, {'GITHUB_WORKFLOW_SHA': 'a' * 40},
                               {'RUNNER_OS': 'Windows'}, {'RUNNER_ARCH': 'ARM64'}):
                    with self.subTest(change=change):
                        self.assertFalse(admission.check_archive(self.archive, environment | change, self.api)['allowed'])
                self.run['event'] = 'workflow_dispatch'
                manual = environment | {'GITHUB_EVENT_NAME': 'workflow_dispatch', 'GITHUB_EVENT_PATH': str(event)}
                for mode in ('full', 'image-native', 'image-support', 'pr-fast', '', None):
                    event.write_text(json.dumps({'inputs': {'run_mode': mode}}))
                    self.assertEqual(admission.check_archive(self.archive, manual, self.api)['allowed'],
                                     mode in ('full', 'image-native'))
                    for profile in ('support', 'native', 'node', ''):
                        selected = manual | {'OASIS7_DEPENDENCY_CACHE_PROFILE': profile}
                        self.assertEqual(admission.check_archive(self.archive, selected, self.api)['allowed'],
                            mode in ('full', 'image-native'))
                        if mode == 'image-support':
                            for change in ({'GITHUB_JOB': 'rust-image-native-cache'},
                                           {'GITHUB_REPOSITORY': 'fork/oasis7'},
                                           {'GITHUB_REF': 'refs/heads/topic'}):
                                self.assertFalse(admission.check_archive(
                                    self.archive, selected | change, self.api)['allowed'])
                if family == 'rust-image-support':
                    event.write_text(json.dumps({'inputs': {'run_mode': 'image-support'}}))
                    self.api.repository = 'fork/oasis7'
                    fork = manual | {'GITHUB_REPOSITORY': 'fork/oasis7',
                        'GITHUB_WORKFLOW_REF': 'fork/oasis7/.github/workflows/rust-cache.yml@refs/heads/main',
                        'OASIS7_DEPENDENCY_CACHE_PROFILE': 'support'}
                    try:
                        self.assertFalse(admission.check_archive(self.archive, fork, self.api)['allowed'])
                    finally:
                        self.api.repository = 'nil-studio/oasis7'
                self.run['event'] = 'schedule'
                self.api.list_caches.return_value = [self.entry(901)]
                self.assertFalse(admission.check_archive(self.archive, environment, self.api)['allowed'])
                self.api.list_caches.return_value = []
        self.api.delete_cache.assert_not_called()

    def test_hosted_login_writer_requires_its_release_only_dispatch_and_matching_consumer(self):
        namespace, workflow, job = admission.FAMILIES['hosted-login-release']
        definition = (ROOT / workflow).read_text()
        reader, writer = definition.split(f'\n  {job}:\n', 1)
        native_job = reader.split('\n  build-linux-x86-64:\n', 1)[1].split('\n  build-viewer:\n', 1)[0]
        timeout_match = re.search(r'^    timeout-minutes:\s*(\d+)\s*$', native_job, re.M)
        self.assertIsNotNone(timeout_match)
        self.assertGreater(int(timeout_match.group(1)), 0)
        self.assertLessEqual(int(timeout_match.group(1)), 30)
        self.assertIn("if: inputs.run_mode != 'release-deps'", reader)
        self.assertIn(f'shared-key: &hosted-login-cache-key {namespace}', reader)
        self.assertIn('save-if: false', reader)
        self.assertIn('shared-key: *hosted-login-cache-key', writer)
        self.assertIn('container: *hosted-login-container', writer)
        self.assertIn('cargo build --locked --release', writer)
        self.assertNotIn('upload-artifact', writer)
        self.assertNotIn('Stage viewer', writer)
        self.assertNotIn('pull_request:', definition)
        self.assertNotIn('schedule:', definition)
        self.assertIn(namespace, admission.maintenance.DEPENDENCY_NAMESPACES)

        event = self.root / 'hosted-login-release.json'
        environment = self.environment | {
            'GITHUB_EVENT_NAME': 'workflow_dispatch', 'GITHUB_EVENT_PATH': str(event),
            'GITHUB_JOB': job, 'INPUT_SHARED-KEY': namespace, 'INPUT_CACHE-PROVIDER': 'github',
            'GITHUB_WORKFLOW_REF': f'nil-studio/oasis7/{workflow}@refs/heads/main',
            'OASIS7_DEPENDENCY_CACHE_FAMILY': 'hosted-login-release',
            'OASIS7_DEPENDENCY_CACHE_SOURCE_SHA': self.source_sha,
        }
        self.run.update(event='workflow_dispatch', path=workflow)
        for mode, profile, expected in (('release-deps', 'release', True), ('package', 'release', False),
                                        ('release-deps', 'dev', False), ('release-deps', None, False)):
            with self.subTest(mode=mode, profile=profile):
                event.write_text(json.dumps({'inputs': {'run_mode': mode, 'build_profile': profile}}))
                self.assertEqual(admission.check_archive(self.archive, environment, self.api)['allowed'], expected)

        event.write_text(json.dumps({'inputs': {'run_mode': 'release-deps', 'build_profile': 'release'}}))
        invalid_identities = (
            {'GITHUB_JOB': 'build-linux-x86-64'}, {'GITHUB_REF': 'refs/heads/topic'},
            {'GITHUB_EVENT_NAME': 'schedule'}, {'GITHUB_EVENT_NAME': 'pull_request'},
            {'INPUT_SHARED-KEY': 'unrelated-cache'}, {'INPUT_CACHE-PROVIDER': 'other'},
            {'OASIS7_DEPENDENCY_CACHE_SOURCE_SHA': '0' * 40},
            {'GITHUB_WORKSPACE': str(self.root)}, {'GITHUB_WORKFLOW_SHA': '0' * 40},
        )
        for change in invalid_identities:
            with self.subTest(change=change):
                self.assertFalse(admission.check_archive(self.archive, environment | change, self.api)['allowed'])
        self.api.repository = 'fork/oasis7'
        fork = environment | {'GITHUB_REPOSITORY': 'fork/oasis7',
                              'GITHUB_WORKFLOW_REF': f'fork/oasis7/{workflow}@refs/heads/main'}
        self.assertFalse(admission.check_archive(self.archive, fork, self.api)['allowed'])
        self.api.repository = 'nil-studio/oasis7'
        self.api.list_caches.return_value = [self.entry(901)]
        self.assertFalse(admission.check_archive(self.archive, environment, self.api)['allowed'])
        self.api.delete_cache.assert_not_called()

    def test_component_image_writer_rejects_a_different_actual_checkout(self):
        family = 'rust-image-components'
        namespace = 'ci-rust-build-components-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c'
        environment = self.environment | {'OASIS7_DEPENDENCY_CACHE_FAMILY': family,
            'INPUT_SHARED-KEY': namespace, 'GITHUB_JOB': 'rust-image-component-cache'}
        self.assertTrue(admission.check_archive(self.archive, environment, self.api)['allowed'])
        subprocess.run(['git', '-C', str(self.workspace), '-c', 'user.name=CI fixture',
                        '-c', 'user.email=ci-fixture@example.invalid', 'commit', '-q',
                        '--allow-empty', '-m', 'untrusted changed source'], check=True)
        self.api.list_caches.reset_mock()
        self.assertFalse(admission.check_archive(self.archive, environment, self.api)['allowed'])
        self.api.list_caches.assert_not_called()

    def test_archive_growth_during_inventory_cannot_reuse_admission(self):
        def changed():
            self.archive.write_bytes(b'x' * 101)
            return []
        self.api.list_caches.side_effect = changed
        result = admission.check_archive(self.archive, self.environment, self.api)
        self.assertFalse(result['allowed'])
        self.assertIn('changed', result['reason'])

    def test_only_recognized_quota_denial_uses_configured_budget(self):
        def denial(code, message):
            return admission.maintenance.MaintenanceApiError('GET', HTTPError(
                'https://api.github.com', code, 'denied', {}, io.BytesIO(json.dumps({'message': message}).encode())))
        for error, allowed in ((denial(403, 'Resource not accessible by integration'), True),
                               (denial(403, 'API rate limit exceeded'), False),
                               (denial(500, 'unknown'), False)):
            with self.subTest(error=error, allowed=allowed):
                self.api.request.side_effect = lambda method, path: self.run if path == '/actions/runs/42' else (_ for _ in ()).throw(error)
                result = admission.check_archive(self.archive, self.environment, self.api)
                self.assertEqual(result['allowed'], allowed)
                if allowed:
                    self.assertIsNone(result['live_repository_limit_bytes'])
                    self.assertEqual(result['capacity_basis'], 'verified_configured_budget')

    def test_missing_inventory_invalid_budget_and_bad_archive_fail_closed(self):
        self.api.list_caches.side_effect = admission.maintenance.MaintenanceError('page two failed')
        self.assertFalse(admission.check_archive(self.archive, self.environment, self.api)['allowed'])
        self.api.list_caches.side_effect = None
        for budget in ('', '0', 'unknown'):
            with self.subTest(budget=budget):
                self.assertFalse(admission.check_archive(self.archive, self.environment |
                    {'OASIS7_DEPENDENCY_CACHE_BUDGET_BYTES': budget}, self.api)['allowed'])
        self.archive.unlink()
        self.assertFalse(admission.check_archive(self.archive, self.environment, self.api)['allowed'])
        self.archive.symlink_to(self.archive_dir / 'manifest.txt')
        self.assertFalse(admission.check_archive(self.archive, self.environment, self.api)['allowed'])

    def test_candidate_stale_workflow_wrong_job_and_wrong_family_cannot_upload(self):
        for change in ({'GITHUB_REF': 'refs/pull/5/merge'}, {'GITHUB_WORKFLOW_SHA': 'b' * 40},
                       {'GITHUB_JOB': 'candidate-full-regression'}, {'GITHUB_JOB': 'full-regression'},
                       {'GITHUB_EVENT_NAME': 'push'}, {'GITHUB_EVENT_NAME': 'workflow_run'},
                       {'GITHUB_ACTIONS': 'false'}, {'INPUT_SHARED-KEY': 'another-cache'},
                       {'INPUT_SHARED-KEY': 'ci-shared-native-trusted-v3'},
                       {'GITHUB_WORKFLOW_REF': 'nil-studio/oasis7/.github/workflows/rust.yml@refs/heads/main'},
                       {'GITHUB_WORKFLOW_REF': 'nil-studio/oasis7/.github/workflows/rust-cache.yml@refs/heads/topic'},
                       {'OASIS7_DEPENDENCY_CACHE_FAMILY': ''}, {'RUNNER_OS': 'Windows'}):
            with self.subTest(change=change):
                self.assertFalse(admission.check_archive(self.archive, self.environment | change, self.api)['allowed'])
        self.run['head_sha'] = 'b' * 40
        self.assertFalse(admission.check_archive(self.archive, self.environment, self.api)['allowed'])

    def test_shared_native_writer_verifies_real_checkout_before_upload(self):
        # The event and workflow can agree while the workspace contains another
        # source. Check the actual local Git boundary, not a forged HEAD string.
        self.assertTrue(admission.check_archive(self.archive, self.environment, self.api)['allowed'])
        subprocess.run(['git', '-C', str(self.workspace), '-c', 'user.name=CI fixture',
                        '-c', 'user.email=ci-fixture@example.invalid', 'commit', '-q',
                        '--allow-empty', '-m', 'different unchecked source'], check=True)
        self.api.list_caches.reset_mock()
        rejected = admission.check_archive(self.archive, self.environment, self.api)
        self.assertFalse(rejected['allowed'])
        self.api.list_caches.assert_not_called()
        (self.workspace / '.git').rename(self.workspace / 'unavailable-git')
        self.assertFalse(admission.check_archive(self.archive, self.environment, self.api)['allowed'])

    def test_ordinary_image_writer_requires_exact_source_job_image_and_mode(self):
        namespace, workflow, job = admission.FAMILIES['ordinary-image']
        image = getattr(admission, 'ORDINARY_IMAGE_REPOSITORY',
                        'ghcr.io/nil-studio/oasis7/ci-rust-build') + '@sha256:' + namespace.removeprefix('ci-ordinary-image-')
        environment = self.environment | {
            'OASIS7_DEPENDENCY_CACHE_FAMILY': 'ordinary-image',
            'GITHUB_JOB': job, 'GITHUB_WORKFLOW_REF': 'nil-studio/oasis7/' + workflow + '@refs/heads/main',
            'INPUT_SHARED-KEY': namespace, 'INPUT_CACHE-PROVIDER': 'github', 'ORDINARY_BUILD_IMAGE': image}
        self.run['path'] = workflow
        for event in ('push', 'schedule', 'workflow_dispatch'):
            event_file = self.root / 'event.json'
            event_file.write_text(json.dumps({'inputs': {'run_mode': 'full'}}))
            current = environment | {'GITHUB_EVENT_NAME': event, 'GITHUB_EVENT_PATH': str(event_file)}
            self.run['event'] = event
            self.assertTrue(admission.check_archive(self.archive, current, self.api)['allowed'])
            warm = current | {'GITHUB_JOB': 'ordinary-dependency-warmup'}
            self.assertTrue(admission.check_archive(self.archive, warm, self.api)['allowed'])
            for invalid in ({'GITHUB_REF': 'refs/pull/1/merge'}, {'GITHUB_EVENT_NAME': 'pull_request'},
                            {'ORDINARY_BUILD_IMAGE': ''}, {'GITHUB_WORKFLOW_SHA': 'c' * 40}):
                self.assertFalse(admission.check_archive(self.archive, warm | invalid, self.api)['allowed'])
            for changes in ({'GITHUB_REF': 'refs/pull/1/merge'}, {'GITHUB_JOB': 'oasis7-test-build-candidate'},
                            {'GITHUB_WORKFLOW_SHA': 'c' * 40}, {'GITHUB_SHA': 'c' * 40},
                            {'GITHUB_REPOSITORY': 'fork/oasis7'},
                            {'GITHUB_WORKFLOW_REF': 'nil-studio/oasis7/.github/workflows/other.yml@refs/heads/main'},
                            {'ORDINARY_BUILD_IMAGE': image[:-1] + ('1' if image.endswith('0') else '0')}, {'ORDINARY_BUILD_IMAGE': ''},
                            {'ORDINARY_BUILD_IMAGE': image.replace('/ci-rust-ordinary-builder@', '/ci-rust-build@')
                             if '/ci-rust-ordinary-builder@' in image else image.replace('/ci-rust-build@', '/ci-rust-ordinary-builder@')},
                            {'INPUT_SHARED-KEY': 'ci-shared-native-trusted-v4'},
                            {'INPUT_CACHE-PROVIDER': 'buildjet'}, {'GITHUB_EVENT_NAME': 'pull_request'}):
                with self.subTest(event=event, changes=changes):
                    self.api.list_caches.reset_mock()
                    self.assertFalse(admission.check_archive(self.archive, current | changes, self.api)['allowed'])
                    self.api.list_caches.assert_not_called()
            if event == 'workflow_dispatch':
                event_file.write_text(json.dumps({'inputs': {'run_mode': 'image-native'}}))
                self.assertFalse(admission.check_archive(self.archive, current, self.api)['allowed'])
        # rust-full.yml executes oasis7-test-build-trusted on schedule and manual full dispatch, never push.
        full_wf = '.github/workflows/rust-full.yml'
        event_file = self.root / 'full-event.json'
        event_file.write_text(json.dumps({'inputs': {'run_mode': 'full'}}))
        for event, expected in (('schedule', True), ('workflow_dispatch', True), ('push', False)):
            full_env = environment | {
                'GITHUB_WORKFLOW_REF': f'nil-studio/oasis7/{full_wf}@refs/heads/main',
                'GITHUB_EVENT_NAME': event,
                'GITHUB_EVENT_PATH': str(event_file),
            }
            self.run['path'] = full_wf
            self.run['event'] = event
            with self.subTest(full_workflow_event=event):
                self.assertEqual(admission.check_archive(self.archive, full_env, self.api)['allowed'], expected)
            if expected:
                self.run['path'] = workflow
                self.api.list_caches.reset_mock()
                self.assertFalse(admission.check_archive(self.archive, full_env, self.api)['allowed'])
                self.api.list_caches.assert_not_called()
        formal_ns, _, formal_job = admission.FAMILIES['formal-debug-image']
        formal_img = 'ghcr.io/nil-studio/oasis7/ci-rust-build@sha256:' + formal_ns.rsplit('-image-', 1)[1]
        formal_env = self.environment | {
            'OASIS7_DEPENDENCY_CACHE_FAMILY': 'formal-debug-image',
            'GITHUB_JOB': formal_job,
            'GITHUB_WORKFLOW_REF': f'nil-studio/oasis7/{full_wf}@refs/heads/main',
            'GITHUB_EVENT_NAME': 'schedule',
            'INPUT_SHARED-KEY': formal_ns,
            'INPUT_CACHE-PROVIDER': 'github',
            'RUST_FORMAL_BUILD_IMAGE': formal_img,
        }
        self.run['path'] = full_wf
        self.run['event'] = 'schedule'
        self.assertTrue(admission.check_archive(self.archive, formal_env, self.api)['allowed'])
        self.run['path'] = workflow
        self.assertFalse(admission.check_archive(self.archive, formal_env, self.api)['allowed'])
        self.run['path'] = workflow
        self.run['event'] = 'schedule'
        original_run = self.run.copy()
        for changes in ({'id': 43}, {'head_sha': 'c' * 40}, {'head_branch': 'topic'},
                        {'path': '.github/workflows/rust-cache.yml'},
                        {'path': full_wf}, {'event': 'pull_request'},
                        {'repository': {'full_name': 'fork/oasis7'}}):
            with self.subTest(rest=changes):
                self.run = original_run | changes
                self.api.list_caches.reset_mock()
                self.assertFalse(admission.check_archive(self.archive, environment, self.api)['allowed'])
                self.api.list_caches.assert_not_called()
        self.run = original_run
        subprocess.run(['git', '-C', str(self.workspace), '-c', 'user.name=CI fixture',
                        '-c', 'user.email=ci-fixture@example.invalid', 'commit', '-q',
                        '--allow-empty', '-m', 'different checked-out source'], check=True)
        self.assertFalse(admission.check_archive(self.archive, environment, self.api)['allowed'])

    def test_shared_native_writer_requires_exact_rest_run_identity(self):
        original = self.run.copy()
        self.assertTrue(admission.check_archive(self.archive, self.environment, self.api)['allowed'])
        for changes in ({'path': '.github/workflows/rust.yml'}, {'id': 43},
                        {'head_branch': 'topic'}, {'event': 'workflow_run'},
                        {'head_sha': 'b' * 40}, {'repository': {'full_name': 'another/oasis7'}}):
            with self.subTest(changes=changes):
                self.run = original | changes
                self.api.list_caches.reset_mock()
                self.assertFalse(admission.check_archive(self.archive, self.environment, self.api)['allowed'])
                self.api.list_caches.assert_not_called()

    def test_manual_full_event_and_ecs_native_are_verified(self):
        event = self.root / 'event.json'
        event.write_text(json.dumps({'inputs': {'run_mode': 'full'}}))
        self.environment.update(GITHUB_EVENT_NAME='workflow_dispatch', GITHUB_EVENT_PATH=str(event))
        self.run['event'] = 'workflow_dispatch'
        self.assertTrue(admission.check_archive(self.archive, self.environment, self.api)['allowed'])
        for payload in ({'inputs': {'run_mode': 'other'}},
                        {'inputs': {'run_mode': ''}}, {'inputs': {}}, {}, {'inputs': None}):
            event.write_text(json.dumps(payload))
            with self.subTest(payload=payload):
                self.assertFalse(admission.check_archive(self.archive, self.environment, self.api)['allowed'])
        self.environment.update(OASIS7_DEPENDENCY_CACHE_FAMILY='ecs', GITHUB_JOB='native-trusted',
            GITHUB_WORKFLOW_REF='nil-studio/oasis7/.github/workflows/ecs-packages.yml@refs/heads/main')
        self.environment['INPUT_SHARED-KEY'] = 'oasis7-ecs-native-linux-ecs-v2'
        self.run['path'] = '.github/workflows/ecs-packages.yml'
        self.assertTrue(admission.check_archive(self.archive, self.environment, self.api)['allowed'])

    def test_release_web_image_binds_source_mode_provider_and_full_image(self):
        namespace, workflow, job = admission.FAMILIES['release-web-image']
        image = admission.expected_published_image('rust-release-web')
        abi = admission.expected_compile_abi_digest('rust-release-web')
        environment = self.environment | {
            'OASIS7_DEPENDENCY_CACHE_FAMILY': 'release-web-image',
            'OASIS7_RELEASE_WEB_IMAGE': image,
            'RUST_RELEASE_WEB_COMPILE_ABI': abi,
            'GITHUB_JOB': job, 'OASIS7_DEPENDENCY_CACHE_SOURCE_SHA': self.source_sha,
            'INPUT_SHARED-KEY': namespace, 'INPUT_CACHE-PROVIDER': 'github',
        }
        self.assertTrue(admission.check_archive(self.archive, environment, self.api)['allowed'])
        self.assertIn(namespace, admission.maintenance.DEPENDENCY_NAMESPACES)
        self.assertIn('release-packages-web-wasm-trusted-v3', admission.maintenance.DEPENDENCY_NAMESPACES)
        for override in (
                {'OASIS7_RELEASE_WEB_IMAGE': image.replace('ci-rust-release-web@', 'ci-rust-viewer@')},
                {'OASIS7_RELEASE_WEB_IMAGE': image[:-1] + ('1' if image.endswith('0') else '0')},
                {'OASIS7_RELEASE_WEB_IMAGE': ''},
                {'RUST_RELEASE_WEB_COMPILE_ABI': abi[:-1] + ('1' if abi.endswith('0') else '0')},
                {'RUST_RELEASE_WEB_COMPILE_ABI': ''},
                {'RUST_RELEASE_WEB_IMAGE': image},
                {'INPUT_SHARED-KEY': 'release-packages-web-wasm-trusted-v3'},
                {'GITHUB_JOB': 'release_gate_web'}, {'GITHUB_REF': 'refs/pull/1/merge'},
                {'GITHUB_WORKFLOW_SHA': '0' * 40}, {'INPUT_CACHE-PROVIDER': 'warpbuild'},
                {'OASIS7_DEPENDENCY_CACHE_SOURCE_SHA': '0' * 40}):
            with self.subTest(override=override):
                self.api.list_caches.reset_mock()
                self.assertFalse(admission.check_archive(self.archive, environment | override, self.api)['allowed'])
                self.api.list_caches.assert_not_called()
        event = self.root / 'web-mode.json'
        self.run['event'] = 'workflow_dispatch'
        environment |= {'GITHUB_EVENT_NAME': 'workflow_dispatch', 'GITHUB_EVENT_PATH': str(event)}
        for mode, allowed in (('full', True), ('image-native', False), ('image-support', False), ('', False)):
            event.write_text(json.dumps({'inputs': {'run_mode': mode}}))
            self.assertEqual(admission.check_archive(self.archive, environment, self.api)['allowed'], allowed)
        event.write_text(json.dumps({'inputs': {'run_mode': 'full'}}))
        subprocess.run(['git', '-C', str(self.workspace), '-c', 'user.name=CI fixture',
                        '-c', 'user.email=ci-fixture@example.invalid', 'commit', '-q',
                        '--allow-empty', '-m', 'changed source'], check=True)
        self.assertFalse(admission.check_archive(self.archive, environment, self.api)['allowed'])

    def test_ecs_image_writer_requires_frozen_image_source_and_namespace(self):
        namespace, workflow, job = admission.FAMILIES['ecs-image']
        image = admission.expected_published_image('rust-build')
        abi = admission.expected_compile_abi_digest('rust-build')
        self.run.update(event='workflow_dispatch', path=workflow)
        environment = self.environment | {
            'OASIS7_DEPENDENCY_CACHE_FAMILY': 'ecs-image',
            'OASIS7_ECS_NATIVE_IMAGE': image,
            'RUST_ECS_COMPILE_ABI': abi,
            'GITHUB_EVENT_NAME': 'workflow_dispatch', 'GITHUB_JOB': job,
            'GITHUB_WORKFLOW_REF': f'nil-studio/oasis7/{workflow}@refs/heads/main',
            'INPUT_SHARED-KEY': namespace, 'INPUT_CACHE-PROVIDER': 'github',
        }
        self.assertTrue(admission.check_archive(self.archive, environment, self.api)['allowed'])
        self.assertIn(namespace, admission.maintenance.DEPENDENCY_NAMESPACES)
        for override in ({'GITHUB_JOB': 'native'}, {'GITHUB_REF': 'refs/heads/candidate'},
                         {'OASIS7_ECS_NATIVE_IMAGE': image[:-1] + ('1' if image.endswith('0') else '0')},
                         {'OASIS7_ECS_NATIVE_IMAGE': ''},
                         {'RUST_ECS_COMPILE_ABI': abi[:-1] + ('1' if abi.endswith('0') else '0')},
                         {'RUST_ECS_COMPILE_ABI': ''},
                         {'RUST_ECS_NATIVE_IMAGE': image},
                         {'INPUT_SHARED-KEY': 'oasis7-ecs-native-linux-ecs-v2'}, {'INPUT_CACHE-PROVIDER': 'buildjet'}):
            with self.subTest(override=override):
                self.api.list_caches.reset_mock()
                self.assertFalse(admission.check_archive(self.archive, environment | override, self.api)['allowed'])
                self.api.list_caches.assert_not_called()
        subprocess.run(['git', '-C', str(self.workspace), '-c', 'user.name=CI fixture',
                        '-c', 'user.email=ci-fixture@example.invalid', 'commit', '-q',
                        '--allow-empty', '-m', 'different native source'], check=True)
        self.assertFalse(admission.check_archive(self.archive, environment, self.api)['allowed'])

    def test_release_writers_require_matching_platform_source_and_workflow(self):
        web = admission.FAMILIES['release-web']
        self.assertIn(web, (
            ('release-packages-web-wasm-trusted-v3', '.github/workflows/release-packages.yml', 'build-web-dist'),
            ('release-packages-web-wasm-trusted-v3', '.github/workflows/rust-cache.yml', 'web-wasm-cache'),
        ))
        cases = (
            ('release-web', web[2], 'Linux', 'X64', web[0]),
            ('release-linux', 'package-native', 'Linux', 'X64', 'oasis7-package-native-Linux-native-packaging-trusted-v2'),
            ('release-windows', 'package-native', 'Windows', 'X64', 'release-packages-package-native-Windows-native-trusted-v2'),
            ('release-macos', 'package-native', 'macOS', 'ARM64', 'release-packages-package-native-macOS-x86_64-apple-darwin-trusted-v2'),
        )
        event = self.root / 'release-event.json'
        event.write_text(json.dumps({'inputs': {'run_mode': 'full'}}))
        for family, job, runner, arch, namespace in cases:
            workflow = web[1] if family == 'release-web' else '.github/workflows/release-packages.yml'
            self.run.update(event='workflow_dispatch', path=workflow)
            environment = self.environment | dict(OASIS7_DEPENDENCY_CACHE_FAMILY=family,
                GITHUB_JOB=job, RUNNER_OS=runner, RUNNER_ARCH=arch, GITHUB_EVENT_NAME='workflow_dispatch',
                GITHUB_WORKFLOW_REF=f'nil-studio/oasis7/{workflow}@refs/heads/main',
                GITHUB_EVENT_PATH=str(event),
                OASIS7_DEPENDENCY_CACHE_SOURCE_SHA=self.source_sha)
            environment['INPUT_SHARED-KEY'] = namespace
            environment['INPUT_CACHE-PROVIDER'] = 'github'
            with self.subTest(family=family), patch.object(admission.subprocess, 'check_output', return_value=self.source_sha + '\n'):
                self.assertTrue(admission.check_archive(self.archive, environment, self.api)['allowed'])
                for bad in ({'OASIS7_DEPENDENCY_CACHE_SOURCE_SHA': 'b' * 40},
                            {'GITHUB_WORKFLOW_SHA': 'b' * 40}, {'GITHUB_REF': 'refs/tags/v1'},
                            {'INPUT_CACHE-PROVIDER': 'warpbuild'}, {'GITHUB_EVENT_NAME': 'push'},
                            {'RUNNER_ARCH': 'unknown'}, {'GITHUB_JOB': 'publish'}):
                    self.assertFalse(admission.check_archive(self.archive, environment | bad, self.api)['allowed'])
            with patch.object(admission.subprocess, 'check_output', return_value='b' * 40 + '\n'):
                self.assertFalse(admission.check_archive(self.archive, environment, self.api)['allowed'])

    def test_windows_qualification_writer_requires_main_windows_and_exact_key(self):
        self.assertEqual(
            admission.FAMILIES['windows-qualification'],
            ('ci-rust-windows-qualification-v1', '.github/workflows/rust-cache.yml', 'windows-qualification-cache'),
        )
        self.assertEqual(admission.PLATFORMS['windows-qualification'], (('Windows', 'X64'),))
        event = self.root / 'win-event.json'
        event.write_text(json.dumps({'inputs': {'run_mode': 'full'}}))
        self.run.update(event='schedule', path='.github/workflows/rust-cache.yml')
        environment = self.environment | dict(
            OASIS7_DEPENDENCY_CACHE_FAMILY='windows-qualification',
            GITHUB_JOB='windows-qualification-cache',
            RUNNER_OS='Windows',
            RUNNER_ARCH='X64',
            GITHUB_EVENT_NAME='schedule',
            GITHUB_WORKFLOW_REF='nil-studio/oasis7/.github/workflows/rust-cache.yml@refs/heads/main',
            GITHUB_EVENT_PATH=str(event),
        )
        environment['INPUT_SHARED-KEY'] = 'ci-rust-windows-qualification-v1'
        with patch.object(admission.subprocess, 'check_output', return_value=self.source_sha + '\n'):
            self.assertTrue(admission.check_archive(self.archive, environment, self.api)['allowed'])
            for bad in (
                {'RUNNER_OS': 'Linux'},
                {'GITHUB_REF': 'refs/heads/topic'},
                {'GITHUB_EVENT_NAME': 'pull_request'},
                {'GITHUB_JOB': 'windows-local-wal'},
                {'INPUT_SHARED-KEY': 'ci-rust-windows-local-wal-v1'},
            ):
                with self.subTest(bad=bad):
                    self.assertFalse(admission.check_archive(self.archive, environment | bad, self.api)['allowed'])

    def test_web_writer_migration_retains_one_identity_and_event_boundary(self):
        namespace = 'release-packages-web-wasm-trusted-v3'
        identities = ((namespace, '.github/workflows/release-packages.yml', 'build-web-dist'),
                      (namespace, '.github/workflows/rust-cache.yml', 'web-wasm-cache'))
        registered = admission.FAMILIES['release-web']
        self.assertIn(registered, identities)
        self.assertEqual([name for name, value in admission.FAMILIES.items() if value[0] == namespace],
                         ['release-web'])
        payload = self.root / 'web-event.json'
        for identity in identities:
            for event in ('schedule', 'workflow_dispatch', 'push', 'pull_request', 'workflow_run'):
                for mode in ('full', 'pr-fast', '', None):
                    payload.write_text(json.dumps({'inputs': {'run_mode': mode}}))
                    self.run.update(path=identity[1], event=event)
                    environment = self.environment | dict(
                        OASIS7_DEPENDENCY_CACHE_FAMILY='release-web', GITHUB_JOB=identity[2],
                        GITHUB_WORKFLOW_REF=f'nil-studio/oasis7/{identity[1]}@refs/heads/main',
                        GITHUB_EVENT_NAME=event, GITHUB_EVENT_PATH=str(payload),
                        OASIS7_DEPENDENCY_CACHE_SOURCE_SHA=self.source_sha)
                    environment['INPUT_SHARED-KEY'] = namespace
                    environment['INPUT_CACHE-PROVIDER'] = 'github'
                    active = identity == registered
                    allowed = active and (event == 'workflow_dispatch' if identity == identities[0]
                                          else event == 'schedule' or event == 'workflow_dispatch' and mode == 'full')
                    with self.subTest(identity=identity, event=event, mode=mode):
                        self.assertEqual(admission.check_archive(self.archive, environment, self.api)['allowed'], allowed)
        payload.write_text(json.dumps({'inputs': {'run_mode': 'full'}}))
        self.run.update(path=registered[1], event='workflow_dispatch')
        environment.update(GITHUB_JOB=registered[2], GITHUB_EVENT_NAME='workflow_dispatch',
                           GITHUB_WORKFLOW_REF=f'nil-studio/oasis7/{registered[1]}@refs/heads/main')
        self.assertTrue(admission.check_archive(self.archive, environment, self.api)['allowed'])
        for change in ({'GITHUB_JOB': 'unregistered-writer'}, {'RUNNER_OS': 'Windows'},
                       {'RUNNER_ARCH': 'ARM64'}, {'INPUT_SHARED-KEY': namespace + '-other'},
                       {'GITHUB_REF': 'refs/pull/1/merge'}, {'GITHUB_WORKFLOW_SHA': 'b' * 40},
                       {'OASIS7_DEPENDENCY_CACHE_SOURCE_SHA': 'b' * 40},
                       {'INPUT_CACHE-PROVIDER': 'warpbuild'}):
            with self.subTest(change=change):
                self.assertFalse(admission.check_archive(self.archive, environment | change, self.api)['allowed'])
        original = self.run.copy()
        for changes in ({'id': 43}, {'path': '.github/workflows/unknown.yml'},
                        {'head_branch': 'topic'}, {'event': 'push'}, {'head_sha': 'b' * 40},
                        {'repository': {'full_name': 'another/oasis7'}}):
            self.run = original | changes
            self.assertFalse(admission.check_archive(self.archive, environment, self.api)['allowed'])
        self.run = original
        self.api.list_caches.return_value = [self.entry(901)]
        self.assertFalse(admission.check_archive(self.archive, environment, self.api)['allowed'])
        self.api.delete_cache.assert_not_called()

    def test_release_guard_installer_refuses_inherited_node_options(self):
        environment = self.environment | {'NODE_OPTIONS': '--require unknown.cjs'}
        with self.assertRaises(admission.AdmissionError):
            admission.install_release_guard(environment)
        ready = admission.install_release_guard(self.environment | {'NODE_OPTIONS': ''})
        self.assertEqual(ready['guard_ready'], 'true')
        self.assertTrue(Path(ready['python']).is_absolute())
        self.assertEqual(ready['node_options'], '--require "' + str(
            Path(admission.__file__).with_suffix('.cjs')).replace('\\', '/') + '"')

    def test_testnet_writer_is_limited_to_the_existing_trusted_packaging_lane(self):
        event = self.root / 'event.json'
        self.run.update(event='workflow_dispatch', path='.github/workflows/testnet-packages.yml')
        environment = self.environment | dict(OASIS7_DEPENDENCY_CACHE_FAMILY='testnet-linux',
            GITHUB_JOB='package-native-trusted', GITHUB_EVENT_NAME='workflow_dispatch',
            GITHUB_EVENT_PATH=str(event), OASIS7_DEPENDENCY_CACHE_SOURCE_SHA=self.source_sha,
            GITHUB_WORKFLOW_REF='nil-studio/oasis7/.github/workflows/testnet-packages.yml@refs/heads/main')
        environment['INPUT_SHARED-KEY'] = 'oasis7-package-native-Linux-native-packaging-trusted-v2'
        environment['INPUT_CACHE-PROVIDER'] = 'github'
        with patch.object(admission.subprocess, 'check_output', return_value=self.source_sha + '\n') as git:
            for scope, profile, allowed in (('linux_only', 'packaging', True),
                    ('all_existing', 'packaging', False), ('linux_only', 'dev', False)):
                event.write_text(json.dumps({'inputs': {'package_scope': scope, 'build_profile': profile}}))
                self.assertEqual(admission.check_archive(self.archive, environment, self.api)['allowed'], allowed)
            event.write_text(json.dumps({'inputs': {'package_scope': 'linux_only', 'build_profile': 'packaging'}}))
            self.assertFalse(admission.check_archive(self.archive,
                environment | {'GITHUB_JOB': 'package-native'}, self.api)['allowed'])
            self.assertFalse(admission.check_archive(self.archive,
                environment | {'GITHUB_WORKFLOW_SHA': 'b' * 40}, self.api)['allowed'])
            self.assertNotIn('GH_TOKEN', git.call_args.kwargs['env'])
            self.assertNotIn('NODE_OPTIONS', git.call_args.kwargs['env'])

    def test_package_image_writers_keep_exact_policy_boundaries(self):
        event = self.root / 'package-image-event.json'
        event.write_text(json.dumps({'inputs': {'package_scope': 'linux_only', 'build_profile': 'packaging'}}))
        image = admission.expected_published_image('rust-build')
        abi = admission.expected_compile_abi_digest('rust-build')
        for family in ('release-linux-image', 'testnet-linux-image'):
            namespace, workflow, job = admission.FAMILIES[family]
            self.run.update(event='workflow_dispatch', path=workflow)
            environment = self.environment | {
                'OASIS7_DEPENDENCY_CACHE_FAMILY': family,
                'OASIS7_PACKAGE_NATIVE_IMAGE': image,
                'RUST_PACKAGE_NATIVE_COMPILE_ABI': abi,
                'GITHUB_JOB': job, 'GITHUB_EVENT_NAME': 'workflow_dispatch',
                'GITHUB_WORKFLOW_REF': f'nil-studio/oasis7/{workflow}@refs/heads/main',
                'GITHUB_EVENT_PATH': str(event), 'OASIS7_DEPENDENCY_CACHE_SOURCE_SHA': self.source_sha,
                'INPUT_SHARED-KEY': namespace, 'INPUT_CACHE-PROVIDER': 'github',
            }
            self.assertIn(namespace, admission.maintenance.DEPENDENCY_NAMESPACES)
            self.assertTrue(admission.check_archive(self.archive, environment, self.api)['allowed'])
            for override in ({'OASIS7_PACKAGE_NATIVE_IMAGE': image[:-1] + ('1' if image.endswith('0') else '0')},
                             {'OASIS7_PACKAGE_NATIVE_IMAGE': ''},
                             {'RUST_PACKAGE_NATIVE_COMPILE_ABI': abi[:-1] + ('1' if abi.endswith('0') else '0')},
                             {'RUST_PACKAGE_NATIVE_COMPILE_ABI': ''},
                             {'RUST_PACKAGE_NATIVE_IMAGE': image},
                             {'INPUT_SHARED-KEY': 'oasis7-package-native-Linux-native-packaging-trusted-v2'},
                             {'INPUT_CACHE-PROVIDER': 'buildjet'},
                             {'OASIS7_DEPENDENCY_CACHE_SOURCE_SHA': 'b' * 40},
                             {'GITHUB_JOB': 'untrusted'}, {'GITHUB_REF': 'refs/heads/candidate'}):
                with self.subTest(family=family, override=override):
                    self.api.list_caches.reset_mock()
                    self.assertFalse(admission.check_archive(self.archive, environment | override, self.api)['allowed'])
                    self.api.list_caches.assert_not_called()
            if family == 'testnet-linux-image':
                event.write_text(json.dumps({'inputs': {'package_scope': 'linux_only', 'build_profile': 'dev'}}))
                self.assertFalse(admission.check_archive(self.archive, environment, self.api)['allowed'])

    def test_node_preload_uses_the_reviewed_upstream_revision(self):
        hook = HERE / 'ci-rust-cache-admission-hook.cjs'
        result = subprocess.run(['node', '-e',
                                 "process.stdout.write(require(process.argv[1]).ACTION_REVISION || '')",
                                 str(hook)], capture_output=True, text=True, timeout=30)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, admission.ACTION_REVISION,
                         'upstream pin and reviewed Node bundle manifest must be upgraded together')

    def test_node_preload_checkpoint_contract(self):
        result = subprocess.run(['node', str(HERE / 'tests' / 'ci-rust-cache-admission.test.cjs')],
                                capture_output=True, text=True, timeout=30)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_completed_release_archive_requires_private_directory_and_manifest(self):
        self.assertEqual(admission.completed_archive(self.archive, self.environment), self.archive)
        with self.assertRaises(admission.AdmissionError):
            admission.completed_archive(self.archive,
                self.environment | {'GITHUB_WORKSPACE': str(self.archive_dir)})
        (self.archive_dir / 'manifest.txt').unlink()
        with self.assertRaises((admission.AdmissionError, OSError)):
            admission.completed_archive(self.archive, self.environment)

    def test_real_tar_creates_archive_before_inventory_and_denial_stops_save(self):
        self.archive.unlink()
        (self.workspace / 'payload').write_bytes(b'compressible data' * 20000)
        observed = []
        def inventory():
            observed.append(self.archive.stat().st_size)
            return [self.entry(1000)]
        self.api.list_caches.side_effect = inventory
        with patch('sys.stdout', new_callable=io.StringIO) as output:
            result = admission.run_tar(self.args(), self.environment, self.archive_dir, api=self.api)
        self.assertEqual(result, admission.DENIED)
        self.assertTrue(observed and observed[0] > 0)
        self.assertIn('repository cache capacity gap', output.getvalue())
        self.assertNotIn('fixture-secret', output.getvalue())
        subprocess.run(['/usr/bin/tar', '-tzf', str(self.archive)], check=True, capture_output=True)

    def test_known_create_shape_and_private_archive_directory_are_required(self):
        self.archive.unlink()
        self.assertEqual(admission.archive_for_create(self.args(), self.environment, self.archive_dir), self.archive)
        for args in (['-cf', 'cache.tgz'], self.args() + ['--dereference'],
                     [item.replace('cache.tgz', '../cache.tgz') for item in self.args()]):
            with self.subTest(args=args), patch.object(admission.subprocess, 'run') as tar:
                self.assertEqual(admission.run_tar(args, self.environment, self.archive_dir, api=self.api), admission.DENIED)
                tar.assert_not_called()
        with self.assertRaises(admission.AdmissionError):
            admission.archive_for_create(self.args(), self.environment, self.workspace)

    def test_restore_and_version_passthrough_never_request_inventory(self):
        for args in (['--version'], ['-tf', 'cache.tgz', '-P', '-z'],
                     ['-xf', 'cache.tgz', '-P', '-C', str(self.workspace), '-z']):
            with self.subTest(args=args), patch.object(admission.subprocess, 'run', return_value=Mock(returncode=0)) as tar:
                self.assertEqual(admission.run_tar(args, {}, self.workspace, api=self.api), 0)
                tar.assert_called_once()
        self.api.request.assert_not_called()
        self.api.list_caches.assert_not_called()

    def test_real_tar_failure_never_authorizes_upload(self):
        self.archive.unlink()
        with patch.object(admission.subprocess, 'run', return_value=Mock(returncode=2)):
            self.assertEqual(admission.run_tar(self.args(), self.environment, self.archive_dir, api=self.api), 2)
        self.api.request.assert_not_called()


class DualWorkflowIdentityTests(unittest.TestCase):
    def test_tool_cache_supports_tuple_writer_workflow_and_rejects_mismatch(self):
        spec = importlib.util.spec_from_file_location('tool_cache_mod', HERE / 'ci-tool-cache.py')
        tool_cache = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(tool_cache)
        sha = 'a' * 40
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            api = Mock(repository='nil-studio/oasis7')
            api.request.return_value = {
                'id': 42, 'head_sha': sha, 'head_branch': 'main', 'event': 'schedule',
                'path': '.github/workflows/rust-full.yml', 'repository': {'full_name': 'nil-studio/oasis7'},
            }
            env = {
                'GITHUB_ACTIONS': 'true', 'RUNNER_OS': 'Linux', 'RUNNER_ARCH': 'X64',
                'GITHUB_REPOSITORY': 'nil-studio/oasis7', 'GITHUB_REF': 'refs/heads/main',
                'GITHUB_SHA': sha, 'GITHUB_WORKFLOW_SHA': sha,
                'GITHUB_WORKFLOW_REF': 'nil-studio/oasis7/.github/workflows/rust-full.yml@refs/heads/main',
                'GITHUB_JOB': 'full-regression', 'GITHUB_EVENT_NAME': 'schedule',
                'GITHUB_RUN_ID': '42', 'GITHUB_WORKSPACE': str(root),
            }
            workflows = ('.github/workflows/rust.yml', '.github/workflows/rust-full.yml')
            tool_cache.trusted_writer(
                env, api, 'k1', root, repository_root=root, expected_key='k1',
                writer_workflow=workflows, writer_job='full-regression', checkout_reader=lambda _env: sha,
            )
            api.request.return_value['path'] = '.github/workflows/rust.yml'
            with self.assertRaises(tool_cache.ToolCacheError):
                tool_cache.trusted_writer(
                    env, api, 'k1', root, repository_root=root, expected_key='k1',
                    writer_workflow=workflows, writer_job='full-regression', checkout_reader=lambda _env: sha,
                )

    def test_candidate_capacity_accepts_rust_and_rust_full(self):
        spec = importlib.util.spec_from_file_location('cand_cap_mod', HERE / 'ci-candidate-capacity.py')
        cand_cap = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(cand_cap)
        release = {'ID': 'ubuntu', 'VERSION_ID': '24.04'}
        base_env = {
            'GITHUB_ACTIONS': 'true', 'RUNNER_ENVIRONMENT': 'github-hosted', 'RUNNER_OS': 'Linux',
            'GITHUB_JOB': 'oasis7-test-build-candidate',
            'OASIS7_CAPACITY_PURPOSE': 'ordinary-native-candidate-v1',
        }
        for wf in ('.github/workflows/rust.yml', '.github/workflows/rust-full.yml'):
            cand_cap.check_environment(base_env | {'GITHUB_WORKFLOW_REF': f'nil-studio/oasis7/{wf}@refs/heads/main'}, release, 0)
        with self.assertRaises(RuntimeError):
            cand_cap.check_environment(base_env | {'GITHUB_WORKFLOW_REF': 'nil-studio/oasis7/.github/workflows/other.yml@refs/heads/main'}, release, 0)

    def test_workspace_cache_trusted_writer_accepts_both_workflows(self):
        spec = importlib.util.spec_from_file_location('ws_cache_mod', HERE / 'ci-workspace-cache.py')
        ws_cache = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(ws_cache)
        sha = 'a' * 40
        key = f'ordinary-workspace-v2-{"a" * 64}-{"0" * 64}-{sha}'
        for wf in ('.github/workflows/rust.yml', '.github/workflows/rust-full.yml'):
            env = {
                'GITHUB_ACTIONS': 'true', 'GITHUB_REF': 'refs/heads/main', 'GITHUB_REPOSITORY': 'nil-studio/oasis7',
                'GITHUB_JOB': 'oasis7-test-build-trusted', 'GITHUB_EVENT_NAME': 'schedule',
                'GITHUB_SHA': sha, 'GITHUB_WORKFLOW_SHA': sha,
                'GITHUB_WORKFLOW_REF': f'nil-studio/oasis7/{wf}@refs/heads/main',
            }
            with patch.dict(os.environ, env, clear=False):
                ws_cache.trusted_writer('ordinary', key)


class WorkflowWriterAdmissionMaintenanceParityTests(unittest.TestCase):
    """Prevent #8355 / #8380 class regressions across all workflows and reusable callees."""

    ROOT = HERE.parent

    @staticmethod
    def expected_maintenance_platforms(admission_platforms):
        os_map = {'Linux': 'Linux', 'Windows': 'Windows_NT', 'macOS': 'Darwin'}
        return frozenset((os_map[os_name], arch.lower()) for os_name, arch in admission_platforms)

    # Brand-new 1st-generation image-digest cache namespaces with zero retired predecessors yet.
    # Rotating any namespace listed here out of DEPENDENCY_PLATFORMS fails closed until moved to RETIRED_NAMESPACES.
    INITIAL_IMAGE_NAMESPACES: frozenset[str] = frozenset()

    @classmethod
    def assert_registry_parity(
        cls,
        families,
        platforms,
        dep_platforms,
        retired_namespaces,
        unrotated_image_namespaces: frozenset[str] = INITIAL_IMAGE_NAMESPACES,
    ):
        active_by_ns = {}
        for fam, (namespace, _wf, _job) in families.items():
            if fam not in platforms:
                raise AssertionError(f'missing PLATFORMS entry for admission family {fam!r}')
            active_by_ns.setdefault(namespace, set()).update(
                cls.expected_maintenance_platforms(platforms[fam])
            )
        expected_ns = set(active_by_ns)
        actual_ns = set(dep_platforms)
        if expected_ns != actual_ns:
            raise AssertionError(
                f'admission/maintenance namespace mismatch: only_in_admission={sorted(expected_ns - actual_ns)} '
                f'only_in_maintenance={sorted(actual_ns - expected_ns)}'
            )
        for namespace, expected_plats in active_by_ns.items():
            if frozenset(expected_plats) != dep_platforms[namespace]:
                raise AssertionError(
                    f'platform mismatch for {namespace!r}: admission={sorted(expected_plats)} '
                    f'maintenance={sorted(dep_platforms[namespace])}'
                )
        overlap = set(retired_namespaces) & actual_ns
        if overlap:
            raise AssertionError(f'retired namespaces still listed as active: {sorted(overlap)}')
        dangling = set(retired_namespaces.values()) - actual_ns
        if dangling:
            raise AssertionError(f'retired namespaces point to non-active targets: {sorted(dangling)}')
        digest_re = admission.re.compile(r'-[0-9a-f]{64}\Z')
        active_image_ns = {ns for ns in actual_ns if digest_re.search(ns)}
        stale_unrotated = set(unrotated_image_namespaces) - active_image_ns
        if stale_unrotated:
            raise AssertionError(
                f'unrotated 1st-gen image namespaces are not active (must move to RETIRED_NAMESPACES): '
                f'{sorted(stale_unrotated)}'
            )
        covered_targets = {target for target in retired_namespaces.values() if digest_re.search(target)}
        uncovered = active_image_ns - covered_targets - set(unrotated_image_namespaces)
        if uncovered:
            raise AssertionError(f'active image namespaces missing retired predecessor mapping: {sorted(uncovered)}')

    @classmethod
    def validate_all_workflow_rust_cache_steps(cls, workflow_texts: dict[str, str], families: dict):
        import re

        job_re = re.compile(r'(?ms)^  ([A-Za-z0-9_-]+):\n(.*?)(?=^  [A-Za-z0-9_-]+:\n|\Z)')
        step_block_re = re.compile(r'(?ms)^      - .*?(?=^      - |\Z)')
        # Collect reusable caller inputs for _reusable-package-native.yml.
        native_callers: list[tuple[str, dict[str, str]]] = []
        for wf_name, text in workflow_texts.items():
            jobs_section = text.split('\njobs:\n', 1)[1] if '\njobs:\n' in text else ''
            for job_match in job_re.finditer(jobs_section):
                job_name, body = job_match.group(1), job_match.group(2)
                if 'uses: ./.github/workflows/_reusable-package-native.yml' not in body:
                    continue
                with_block = body.split('    with:\n', 1)[1] if '    with:\n' in body else ''
                inputs = dict(re.findall(r'^      ([a-z0-9_]+):\s*(.+?)\s*$', with_block, re.M))
                if '${{ inputs.build_profile }}' in inputs.get('linux_cache_shared_key', ''):
                    guard_profile = re.search(r"inputs\.build_profile == '([a-z0-9_-]+)'", body)
                    if guard_profile:
                        inputs['linux_cache_shared_key'] = inputs['linux_cache_shared_key'].replace(
                            '${{ inputs.build_profile }}', guard_profile.group(1)
                        )
                native_callers.append((job_name, inputs))

        writers_checked = 0
        for wf_name, text in sorted(workflow_texts.items()):
            expected_occurrences = text.count('Swatinem/rust-cache@')
            matched_occurrences = 0
            anchors = dict(re.findall(r'&([A-Za-z0-9_-]+)\s+(\S+)', text))
            declared_env = dict(re.findall(r'^\s{2,6}([A-Z0-9_]+):\s*(\S+)\s*$', text, re.M))
            jobs_section = text.split('\njobs:\n', 1)[1] if '\njobs:\n' in text else ''
            for job_match in job_re.finditer(jobs_section):
                job_name, job_body = job_match.group(1), job_match.group(2)
                for step_match in step_block_re.finditer(job_body):
                    block = step_match.group(0)
                    step_hits = block.count('Swatinem/rust-cache@')
                    if step_hits == 0:
                        continue
                    matched_occurrences += step_hits
                    save_match = re.search(r'^\s+save-if:\s*(.+)$', block, re.M)
                    if save_match is None:
                        raise AssertionError(f'{wf_name}:{job_name}: Swatinem/rust-cache step omits explicit save-if')
                    save_val = save_match.group(1).strip()
                    if save_val == 'false':
                        continue
                    fam_match = re.search(r'^\s+OASIS7_DEPENDENCY_CACHE_FAMILY:\s*(.+)$', block, re.M)
                    key_match = re.search(r'^\s+shared-key:\s*(.+)$', block, re.M)
                    if fam_match is None or key_match is None:
                        raise AssertionError(
                            f'{wf_name}:{job_name}: writable Swatinem/rust-cache step lacks family or shared-key'
                        )
                    if 'NODE_OPTIONS:' not in block or 'OASIS7_DEPENDENCY_CACHE_PYTHON:' not in block:
                        raise AssertionError(
                            f'{wf_name}:{job_name}: writable Swatinem/rust-cache step lacks admission preload env'
                        )
                    raw_fam = fam_match.group(1).strip()
                    raw_key = key_match.group(1).strip()
                    if raw_key.startswith('*'):
                        raw_key = anchors[raw_key[1:]]
                    elif raw_key.startswith('${{ env.') and raw_key.endswith(' }}'):
                        env_name = raw_key.removeprefix('${{ env.').removesuffix(' }}').strip()
                        raw_key = declared_env[env_name]

                    pairs: list[tuple[str, str]] = []
                    if raw_fam == '${{ matrix.family }}' and raw_key == '${{ matrix.namespace }}':
                        for inc_fam, inc_ns in re.findall(
                            r'family:\s*(\S+)\s*\n\s*image:[^\n]+\n\s*namespace:\s*(\S+)', text
                        ):
                            pairs.append((inc_fam, inc_ns))
                        if not pairs:
                            raise AssertionError(f'{wf_name}:{job_name}: matrix cache writer resolved zero pairs')
                    elif 'inputs.linux_cache_family' in raw_fam:
                        for caller_job, caller in native_callers:
                            if caller.get('mode') == 'testnet-stage' and caller_job != 'package-native-trusted':
                                continue
                            cfam = caller.get('linux_cache_family', '')
                            ckey = caller.get('linux_cache_shared_key', '')
                            if not cfam or not ckey:
                                continue
                            if '&&' in cfam and '||' in cfam:
                                branches_f = re.findall(r"'([^']+)'", cfam)
                                branches_k = re.findall(r"'([^']+)'", ckey)
                                pairs.extend(zip(branches_f[-2:], branches_k[-2:]))
                            else:
                                pairs.append((cfam.strip("'\""), ckey.strip("'\"")))
                    elif 'release-windows' in raw_fam and 'release-macos' in raw_fam:
                        for _caller_job, caller in native_callers:
                            if caller.get('non_linux_cache_save_enabled') == 'true':
                                prefix = caller['non_linux_cache_shared_key_prefix'].strip("'\"")
                                pairs.append(('release-windows', f'{prefix}-Windows-native-trusted-v2'))
                                pairs.append(('release-macos', f'{prefix}-macOS-x86_64-apple-darwin-trusted-v2'))
                    else:
                        pairs.append((raw_fam, raw_key))

                    if not pairs:
                        raise AssertionError(f'{wf_name}:{job_name}: unresolved writer step {raw_fam} / {raw_key}')
                    for resolved_fam, resolved_key in pairs:
                        if resolved_fam not in families:
                            raise AssertionError(f'{wf_name}:{job_name}: unknown admission family {resolved_fam!r}')
                        expected_keys = {families[resolved_fam][0]}
                        if resolved_fam == 'formal-endpoint-image':
                            expected_keys.add(
                                'ci-formal-endpoint-deps-image-'
                                + admission.expected_compile_abi_digest('rust-build').removeprefix('sha256:')
                            )
                        elif resolved_fam == 'full-regression':
                            expected_keys.add(
                                'ci-rust-full-regression-'
                                + admission.expected_compile_abi_digest('rust-full-regression').removeprefix('sha256:')
                                + '-native-v1'
                            )
                        if resolved_key not in expected_keys:
                            raise AssertionError(
                                f'{wf_name}:{job_name}: writer {resolved_fam!r} shared-key {resolved_key!r} not in '
                                f'admission {sorted(expected_keys)!r}'
                            )
                        writers_checked += 1
            if matched_occurrences != expected_occurrences:
                raise AssertionError(
                    f'{wf_name}: inspected {matched_occurrences} Swatinem/rust-cache steps, '
                    f'expected {expected_occurrences}'
                )
        if writers_checked < 12:
            raise AssertionError(f'expected >= 12 resolved workflow cache writers, got {writers_checked}')

    def test_all_workflows_admission_and_maintenance_registries_stay_in_lockstep(self):
        maint = admission.maintenance
        self.assert_registry_parity(
            admission.FAMILIES, admission.PLATFORMS, maint.DEPENDENCY_PLATFORMS, maint.RETIRED_NAMESPACES
        )
        workflow_texts = {
            path.name: path.read_text(encoding='utf-8')
            for path in sorted((self.ROOT / '.github/workflows').glob('*.yml'))
        }
        self.validate_all_workflow_rust_cache_steps(workflow_texts, admission.FAMILIES)

        # Negative #1 (#8380 regression): admission family missing from maintenance.DEPENDENCY_PLATFORMS.
        missing_maint = dict(maint.DEPENDENCY_PLATFORMS)
        missing_maint.pop('ci-rust-windows-qualification-v1')
        with self.assertRaisesRegex(AssertionError, 'only_in_admission=.*ci-rust-windows-qualification-v1'):
            self.assert_registry_parity(
                admission.FAMILIES, admission.PLATFORMS, missing_maint, maint.RETIRED_NAMESPACES
            )

        # Negative #2a (#8355 regression): _reusable-rust-ordinary-builds.yml bumps digest without admission update.
        drifted_ordinary = dict(workflow_texts)
        drifted_ordinary['_reusable-rust-ordinary-builds.yml'] = drifted_ordinary[
            '_reusable-rust-ordinary-builds.yml'
        ].replace(
            'ci-ordinary-image-f040c955c6dc3dec7ab96647b63bdbdb5c7516b3284a8489645e8b5f6f1d6616',
            'ci-ordinary-image-' + 'f' * 64,
        )
        with self.assertRaisesRegex(AssertionError, "writer 'ordinary-image' shared-key"):
            self.validate_all_workflow_rust_cache_steps(drifted_ordinary, admission.FAMILIES)

        # Negative #2b (#8355 regression): _reusable-rust-formal-debug-builds.yml bumps digest without admission update.
        drifted_formal = dict(workflow_texts)
        drifted_formal['_reusable-rust-formal-debug-builds.yml'] = drifted_formal[
            '_reusable-rust-formal-debug-builds.yml'
        ].replace(
            'ci-formal-debug-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
            'ci-formal-debug-deps-image-' + 'd' * 64,
        )
        with self.assertRaisesRegex(AssertionError, "writer 'formal-debug-image' shared-key"):
            self.validate_all_workflow_rust_cache_steps(drifted_formal, admission.FAMILIES)

        # Negative #2c: writable step placing id/if before uses: Swatinem/rust-cache@ is still inspected.
        injected_step = dict(workflow_texts)
        injected_step['rust-cache.yml'] += (
            '\n  rogue-writer:\n'
            '    runs-on: ubuntu-24.04\n'
            '    steps:\n'
            '      - id: cache\n'
            '        if: always()\n'
            '        uses: Swatinem/rust-cache@d1527c8f67ef9af357290475d4af4b0fab8f12e0\n'
            '        with:\n'
            '          save-if: true\n'
            '          shared-key: ci-rogue-v1\n'
        )
        with self.assertRaisesRegex(AssertionError, 'rogue-writer: writable Swatinem/rust-cache step lacks family'):
            self.validate_all_workflow_rust_cache_steps(injected_step, admission.FAMILIES)

        # Negative #3 (#8355 regression): RETIRED_NAMESPACES left pointing to stale non-active digest.
        stale_retired = dict(maint.RETIRED_NAMESPACES, **{'ci-ordinary-image-' + '0' * 64: 'ci-ordinary-image-' + 'e' * 64})
        with self.assertRaisesRegex(AssertionError, 'retired namespaces point to non-active targets'):
            self.assert_registry_parity(
                admission.FAMILIES, admission.PLATFORMS, maint.DEPENDENCY_PLATFORMS, stale_retired
            )

        # 1st-gen image namespace onboarding hook: allowed while active, rejected if left stale after rotation.
        first_gen_ns = 'ci-rust-viewer-' + 'a' * 64
        fam_with_first_gen = dict(admission.FAMILIES, **{'viewer-image': (first_gen_ns, 'rust-cache.yml', 'viewer-cache')})
        plat_with_first_gen = dict(admission.PLATFORMS, **{'viewer-image': frozenset({('Linux', 'X64')})})
        dep_with_first_gen = dict(maint.DEPENDENCY_PLATFORMS, **{first_gen_ns: frozenset({('Linux', 'x64')})})
        self.assert_registry_parity(
            fam_with_first_gen,
            plat_with_first_gen,
            dep_with_first_gen,
            maint.RETIRED_NAMESPACES,
            unrotated_image_namespaces=self.INITIAL_IMAGE_NAMESPACES | {first_gen_ns},
        )
        # Negative #2d: ordinary-cache.yml bumps digest without admission update.
        drifted_producer = dict(workflow_texts)
        drifted_producer['ordinary-cache.yml'] = drifted_producer['ordinary-cache.yml'].replace(
            'ci-ordinary-image-f040c955c6dc3dec7ab96647b63bdbdb5c7516b3284a8489645e8b5f6f1d6616',
            'ci-ordinary-image-' + 'f' * 64,
        )
        with self.assertRaisesRegex(AssertionError, "writer 'ordinary-image' shared-key"):
            self.validate_all_workflow_rust_cache_steps(drifted_producer, admission.FAMILIES)

        with self.assertRaisesRegex(AssertionError, 'unrotated 1st-gen image namespaces are not active'):
            self.assert_registry_parity(
                admission.FAMILIES,
                admission.PLATFORMS,
                maint.DEPENDENCY_PLATFORMS,
                maint.RETIRED_NAMESPACES,
                unrotated_image_namespaces=self.INITIAL_IMAGE_NAMESPACES | {first_gen_ns},
            )


class OrdinaryCacheWorkflowAdmissionTests(AdmissionTests):
    def test_ordinary_cache_workflow_admits_trusted_push_and_schedule_only(self):
        namespace, _, job = admission.FAMILIES['ordinary-image']
        expected_image = admission.ORDINARY_IMAGE_REPOSITORY + '@sha256:' + namespace.removeprefix('ci-ordinary-image-')
        wf_path = '.github/workflows/ordinary-cache.yml'
        base_env = self.environment | {
            'OASIS7_DEPENDENCY_CACHE_FAMILY': 'ordinary-image',
            'ORDINARY_BUILD_IMAGE': expected_image,
            'GITHUB_JOB': job,
            'GITHUB_WORKFLOW_REF': f'nil-studio/oasis7/{wf_path}@refs/heads/main',
            'INPUT_SHARED-KEY': namespace,
            'INPUT_CACHE-PROVIDER': 'github',
        }
        for event in ('push', 'schedule'):
            self.run.update(event=event, path=wf_path)
            with self.subTest(event=event):
                report = admission.check_archive(self.archive, base_env | {'GITHUB_EVENT_NAME': event}, self.api)
                self.assertTrue(report['allowed'], report)

        for bad_event in ('workflow_run', 'workflow_dispatch', 'pull_request'):
            self.run.update(event=bad_event, path=wf_path)
            with self.subTest(bad_event=bad_event):
                report = admission.check_archive(self.archive, base_env | {'GITHUB_EVENT_NAME': bad_event}, self.api)
                self.assertFalse(report['allowed'], report)

        self.run.update(event='push', path=wf_path)
        for bad_override in (
            {'GITHUB_JOB': 'cache-maintenance'},
            {'GITHUB_JOB': 'ordinary-dependency-warmup'},
            {'GITHUB_REF': 'refs/pull/1/merge'},
            {'GITHUB_WORKFLOW_SHA': 'a' * 40},
            {'ORDINARY_BUILD_IMAGE': expected_image[:-1] + ('0' if expected_image.endswith('6') else '6')},
            {'INPUT_CACHE-PROVIDER': 'other'},
        ):
            with self.subTest(bad_override=bad_override):
                report = admission.check_archive(self.archive, base_env | {'GITHUB_EVENT_NAME': 'push'} | bad_override, self.api)
                self.assertFalse(report['allowed'], report)


if __name__ == '__main__':
    unittest.main()
