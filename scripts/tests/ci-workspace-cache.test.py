#!/usr/bin/env python3
"""Workspace cache boundaries without GitHub credentials or a native Rust build."""
from contextlib import redirect_stdout
import importlib.util
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import MagicMock, patch

spec = importlib.util.spec_from_file_location('workspace_cache', Path(__file__).resolve().parents[1] / 'ci-workspace-cache.py')
cache = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cache)


def key(scope='ordinary', source='b'):
    if scope == 'ordinary':
        return 'ordinary-workspace-v2-' + 'a' * 64 + '-' + 'e' * 64 + '-' + source * 40
    version = 'v3' if scope == 'formal' else 'v1'
    return f'{scope}-workspace-{version}-' + 'a' * 64 + '-' + source * 40


def environment(scope='ordinary', **changes):
    value = dict(PATH=os.environ.get("PATH", os.defpath), GITHUB_ACTIONS='true', GITHUB_REF='refs/heads/main', GITHUB_SHA='b' * 40,
        GITHUB_WORKFLOW_SHA='b' * 40, GITHUB_EVENT_NAME='push', GITHUB_REPOSITORY='nil-studio/oasis7',
        GITHUB_JOB={'ordinary': 'oasis7-test-build-trusted', 'formal': 'formal-test-build-trusted',
                    'formal-debug': 'formal-debug-build-trusted',
                    'formal-endpoint': 'formal-endpoint-build-trusted'}[scope],
        ACTIONS_CACHE_MODE='write',
        GITHUB_WORKFLOW_REF='nil-studio/oasis7/.github/workflows/rust.yml@refs/heads/main')
    return dict(value, **changes)


def entry(number=1, **changes):
    return dict(dict(id=number, key=key(source=f'{number:x}'), ref='refs/heads/main',
        version='v1', size_in_bytes=100, created_at='2026-10-22T00:00:00Z',
        last_accessed_at='2026-10-22T00:00:00Z'), **changes)


def api(entries=()):
    client = MagicMock()
    client.list_caches.return_value = list(entries)
    client.request.return_value = {'max_cache_size_gb': 10}
    return client


def fixture(directory, scope='ordinary'):
    import time
    root = directory / 'checkout'
    (root / 'src').mkdir(parents=True)
    (root / 'Cargo.toml').write_text('[package]\nname="tiny"\nversion="0.1.0"\n')
    (root / 'src/lib.rs').write_text('pub fn tiny() {}\n')
    target = root / 'target'
    fingerprint = target / 'debug/.fingerprint/tiny-1234567890abcdef'
    fingerprint.mkdir(parents=True)
    (fingerprint / 'lib-tiny').write_bytes(b'fingerprint')
    library = target / 'debug/deps/libtiny-1234567890abcdef.rlib'
    library.parent.mkdir(parents=True)
    library.write_bytes(b'complete library unit\n' * 100)
    past = time.time_ns() - 1_000_000_000
    for item in (root / 'Cargo.toml', root / 'src/lib.rs', root / 'src',
                 fingerprint / 'lib-tiny', fingerprint, library):
        os.utime(item, ns=(past, past))
    state = cache.units.cache_begin(root, selection='libraries' if scope == 'ordinary' else 'all')
    state.update(packages={'tiny': str(root / 'Cargo.toml')},
        files=[library.relative_to(target).as_posix()],
        directories=[fingerprint.relative_to(target).as_posix()])
    cache.units.cache_finish(state)
    state_path = directory / 'state.json'
    state_path.write_text(json.dumps(state))
    return root, state_path, library


class Workspace(unittest.TestCase):
    def test_ordinary_fingerprint_contract(self):
        def identify(packages, features, flags='-C debuginfo=0'):
            args = ['build', *(a for pkg in packages for a in ('-p', pkg)), '--features', ','.join(features)]
            return cache.ordinary_identity(dict(member_manifests=[], variants=[('required', args, features)],
                                                environment={'RUSTFLAGS': flags}), 'b' * 40)

        base = identify('ab', ['viewer', 'test'])
        self.assertEqual(base, identify('ba', ['test', 'viewer']))
        self.assertNotIn('debuginfo', json.dumps(base))
        changed = identify('ab', ['test'])
        self.assertNotEqual(changed['prefix'], base['prefix'])
        self.assertEqual(changed['compat_prefix'], base['compat_prefix'])
        self.assertNotEqual(identify('ab', ['test'], 'new')['compat_prefix'], base['compat_prefix'])
        legacy = 'ordinary-workspace-v1-' + 'a' * 64 + '-' + 'b' * 40
        self.assertFalse(cache.current_key('ordinary', legacy))
        self.assertEqual(cache.policy.family_for_key(legacy), 'ordinary')

    def test_dynamic_dependency_reserve_and_independent_workspace_slot(self):
        client = api()
        entries = [entry(key='v0-rust-ci-ordinary-image-example', size_in_bytes=564388573),
                   entry(2, key='v0-rust-ci-rust-package-runtime-example', size_in_bytes=1506000000)]
        client.list_active_runs.return_value = []
        self.assertEqual(cache.dependency_reserve(client, entries, False, {}), 0)
        self.assertEqual(cache.dependency_reserve(client, entries, True, {}), 564388573)
        client.list_active_runs.return_value = [dict(id=1, head_branch='main', path='.github/workflows/rust-cache.yml')]
        client.request.return_value = dict(total_count=2, jobs=[
            dict(name='rust-image-component-cache (support, image)', status='in_progress'),
            dict(name='web-wasm-cache', status='completed')])
        self.assertEqual(cache.dependency_reserve(client, entries, False, {}), 1506000000)
        client.list_active_runs.return_value = [dict(id=2, head_branch='main', path='.github/workflows/ordinary-cache.yml')]
        client.request.return_value = dict(total_count=1, jobs=[
            dict(name='oasis7-test-build-trusted', status='in_progress')])
        self.assertEqual(cache.dependency_reserve(client, entries, False, {}), 564388573)
        client.list_active_runs.side_effect = ValueError('partial inventory')
        reserve = cache.policy.DEPENDENCY_ROTATION_HEADROOM_BYTES
        self.assertEqual(cache.dependency_reserve(client, entries, False, {}), reserve)
        limit = 20_000_000_000
        self.assertEqual(cache.policy.ordinary_slot(limit), 1342177280)
        crowded = [entry(key='other', size_in_bytes=16_800_000_000)]
        decision = cache.policy.writer_policy(crowded, key('formal'), 100, limit,
                                              reserved_repository_bytes=reserve)
        self.assertFalse(decision['capacity_allowed'])
        self.assertEqual(decision['reason'], 'ordinary workspace headroom')
        self.assertTrue(cache.policy.writer_policy(crowded, key(), 100, limit,
                                                   reserved_repository_bytes=reserve)['capacity_allowed'])

    def test_capacity_handoff_reuses_only_verified_archive_and_never_requeues(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory).resolve()
            root, state, _ = fixture(base)
            args = SimpleNamespace(scope='ordinary', cache=base / 'cache', state=state, key=key())
            client = api([entry(key='other', size_in_bytes=20_000_000_000)])
            client.list_active_runs.return_value = []
            with patch.object(cache, 'ROOT', root), patch.object(cache, 'identity', return_value={'key': key()}), \
                 patch.object(cache, 'api_client', return_value=client), \
                 patch.dict(os.environ, environment(ORDINARY_DEPENDENCY_PENDING='false'), clear=True):
                report = {}
                cache.stage_cache(args, 20_000_000_000, report)
                self.assertFalse(report['save'])
                payload = args.cache / cache.ARCHIVE_NAME
                self.assertEqual(report['retry_digest'], cache.units.digest(payload))
                with self.assertRaises(ValueError):
                    cache.retry_cache(args, 20_000_000_000, {})
                with patch.dict(os.environ, GITHUB_JOB='ordinary-cache-retry', EXPECTED_DIGEST=report['retry_digest']), \
                     patch.object(cache.archive, 'pack_archive') as pack:
                    for entries, allowed in ((client.list_caches.return_value, False), ([entry(key=key())], False), ([], True)):
                        client.list_caches.return_value = entries
                        second = {}
                        cache.retry_cache(args, 20_000_000_000, second)
                        self.assertEqual(second['save'], allowed, second)
                        self.assertNotIn('retry_digest', second)
                    payload.write_bytes(b'corrupt')
                    with self.assertRaisesRegex(ValueError, 'trusted build output'):
                        cache.retry_cache(args, 20_000_000_000, {})
                    pack.assert_not_called()
                    client.delete_cache.assert_not_called()

    def test_main_production_reconciles_only_missing_builds(self):
        request = dict(prefix=key()[:-40], key=key())
        self.assertEqual(cache.production_decision(api([entry()]), request), 'present')
        client = api([entry(ref='refs/pull/7/merge'), entry(2, size_in_bytes=0),
                      entry(3, key=key().replace('e' * 64, 'd' * 64))])
        client.list_active_runs.return_value = []
        self.assertEqual(cache.production_decision(client, request), 'produce')
        client.list_active_runs.return_value = [dict(id=12, path=cache.WORKFLOW, head_sha='b' * 40,
                                                      head_branch='main', event='push')]
        with patch.dict(os.environ, GITHUB_EVENT_NAME='push'), patch.object(cache.time, 'sleep') as sleep_mock:
            # 1) Targeted main-fast push: select running -> select finishes & trusted writer skipped -> produce!
            client.request.side_effect = [
                dict(total_count=1, jobs=[dict(name='select', status='in_progress')]),
                dict(status='in_progress'),
                dict(total_count=3, jobs=[
                    dict(name='select', status='completed', conclusion='success'),
                    dict(name='oasis7-test-build-candidate / oasis7-test-build-candidate', status='in_progress'),
                    dict(name='oasis7-test-build-trusted', status='completed', conclusion='skipped'),
                ]),
            ]
            self.assertEqual(cache.production_decision(client, request), 'produce')
            self.assertEqual(sleep_mock.call_count, 1)
            # 2) Scheduled rust-full.yml periodic-admission pending -> skipped -> produce!
            sleep_mock.reset_mock()
            client.request.side_effect = [
                dict(total_count=1, jobs=[dict(name='periodic-admission', status='in_progress')]),
                dict(status='in_progress'),
                dict(total_count=2, jobs=[
                    dict(name='periodic-admission', status='completed', conclusion='success'),
                    dict(name='select', status='completed', conclusion='skipped'),
                ]),
            ]
            self.assertEqual(cache.production_decision(client, request), 'produce')
            self.assertEqual(sleep_mock.call_count, 1)
            # 3) Full-scope push that gets cancelled while select was pending -> produce!
            sleep_mock.reset_mock()
            client.request.side_effect = [
                dict(total_count=1, jobs=[dict(name='main-fast-admission', status='in_progress')]),
                dict(status='completed', conclusion='cancelled'),
            ]
            self.assertEqual(cache.production_decision(client, request), 'produce')
            # 4) Active trusted writer, bootstrap maintenance, or post-build retry handoff gap -> deferred!
            sleep_mock.reset_mock()
            for active_jobs in (
                [dict(name='select', status='completed', conclusion='success'),
                 dict(name='oasis7-test-build-trusted / oasis7-test-build-trusted', status='in_progress')],
                [dict(name='cache-bootstrap-maintenance', status='in_progress')],
                [dict(name='oasis7-test-build-trusted', status='completed', conclusion='success'),
                 dict(name='formal-debug-build-trusted', status='in_progress')],
                [dict(name='oasis7-test-build-trusted', status='completed', conclusion='success'),
                 dict(name='cache-maintenance', status='in_progress')],
                [dict(name='oasis7-test-build-trusted', status='completed', conclusion='success'),
                 dict(name='cache-maintenance', status='completed', conclusion='success')],
                [dict(name='oasis7-test-build-trusted', status='completed', conclusion='success'),
                 dict(name='ordinary-cache-retry', status='queued')],
            ):
                client.request.side_effect = [dict(total_count=len(active_jobs), jobs=active_jobs)]
                self.assertEqual(cache.production_decision(client, request), 'deferred', active_jobs)
            sleep_mock.assert_not_called()
            # 5) Trusted writer succeeded and retry completed/skipped without saving -> produce (or present if saved)!
            client.request.side_effect = [
                dict(total_count=3, jobs=[
                    dict(name='oasis7-test-build-trusted', status='completed', conclusion='success'),
                    dict(name='cache-maintenance', status='completed', conclusion='skipped'),
                    dict(name='ordinary-cache-retry', status='completed', conclusion='skipped'),
                ]),
            ]
            self.assertEqual(cache.production_decision(client, request), 'produce')
            # 6) Selection remains unsettled past bounded API deadline / request cap -> fail-safe deferred!
            client.deadline = cache.time.monotonic() + 5
            client.request.side_effect = [
                dict(total_count=1, jobs=[dict(name='select', status='in_progress')]),
            ]
            self.assertEqual(cache.production_decision(client, request), 'deferred')
            del client.deadline
            client.request.side_effect = cache.maintenance.MaintenanceError('cache API request/time budget exhausted')
            self.assertEqual(cache.production_decision(client, request), 'deferred')
            client.request.side_effect = cache.maintenance.MaintenanceError('HTTP 403 Forbidden')
            with self.assertRaisesRegex(cache.maintenance.MaintenanceError, '403'):
                cache.production_decision(client, request)
        with patch.dict(os.environ, GITHUB_EVENT_NAME='schedule'):
            client.request.side_effect = [
                dict(total_count=0, jobs=[]),
                dict(total_count=1, jobs=[dict(name='cache-bootstrap-maintenance', status='in_progress')]),
                dict(total_count=101, jobs=[]),
                dict(total_count=101, jobs=[dict(name='build / oasis7-test-build-trusted', status='in_progress')]),
            ]
            self.assertEqual(cache.production_decision(client, request), 'produce')
            self.assertEqual(cache.production_decision(client, request), 'deferred')
            self.assertEqual(cache.production_decision(client, request), 'deferred')
        ref = 'nil-studio/oasis7/.github/workflows/ordinary-cache.yml@refs/heads/main'
        with patch.dict(os.environ, environment(GITHUB_WORKFLOW_REF=ref), clear=True):
            cache.trusted_writer('ordinary', key())
            with patch.dict(os.environ, GITHUB_EVENT_NAME='pull_request'), self.assertRaises(ValueError):
                cache.trusted_writer('ordinary', key())

    def test_producer_tracks_trusted_environment_and_restore_order(self):
        workflows = cache.ROOT / '.github/workflows'
        producer = (workflows / 'ordinary-cache.yml').read_text()
        reusable = (workflows / '_reusable-rust-ordinary-builds.yml').read_text()
        trusted = reusable.split('  oasis7-test-build-trusted:\n')[1]
        self.assertEqual(producer.split('\nenv:\n')[1].split('\njobs:')[0].strip(),
                         reusable.split('\nenv:\n')[1].split('\njobs:')[0].strip())
        self.assertEqual(producer.split('    timeout-minutes: 90')[1].split('    steps:')[0],
                         trusted.split('    timeout-minutes: 90')[1].split('    steps:')[0])
        for text, count in ((producer, 1), (reusable, 3)):
            self.assertEqual(text.count('outputs.prefix }}\n            ${{ steps.ordinary-cache-identity.outputs.compat_prefix }}'), count)
        ws_candidate = reusable.split('  oasis7-test-build-candidate-workspace:\n')[1]
        self.assertIn('save-if: false', ws_candidate)
        self.assertNotIn('actions/cache/save', ws_candidate)
        self.assertNotIn('ci-workspace-cache.py stage', ws_candidate)
        self.assertIn('cancel-in-progress: false', producer)
        self.assertIn('python3 scripts/ci-rust-cache-admission.py install-release', producer)
        self.assertIn('OASIS7_DEPENDENCY_CACHE_FAMILY: ordinary-image', producer)
        self.assertIn("ORDINARY_DEPENDENCY_PENDING: ${{ steps.ordinary-dependencies.outputs.cache-hit != 'true' }}", producer)
        self.assertIn('python3 scripts/ci-test-artifacts.py warm-ordinary-dependencies', producer)
        self.assertIn("outputs.cache_confirmed != 'true'", producer)
        self.assertIn('exit 1', producer)

    def test_formal_components_have_exact_writer_and_reader_boundaries(self):
        scopes = ('formal-debug', 'formal-endpoint')
        for scope in scopes:
            with self.subTest(scope=scope):
                self.assertTrue(cache.current_key(scope, key(scope)))
                with patch.dict(os.environ, environment(scope), clear=True):
                    cache.trusted_writer(scope, key(scope))
                for other in ('ordinary', 'formal', *scopes):
                    if scope == other:
                        continue
                    self.assertFalse(cache.current_key(scope, key(other)))
                    with patch.dict(os.environ, environment(other), clear=True), self.assertRaises(ValueError):
                        cache.trusted_writer(scope, key(scope))
                for changes in ({'GITHUB_JOB': scope + '-build'}, {'ACTIONS_CACHE_MODE': 'read'},
                                {'GITHUB_REF': 'refs/pull/1/merge'}, {'GITHUB_EVENT_NAME': 'pull_request'}):
                    with patch.dict(os.environ, environment(scope, **changes), clear=True), self.assertRaises(ValueError):
                        cache.trusted_writer(scope, key(scope))

    def test_identity_is_scoped_and_tracks_configuration_but_not_source_contents(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            inputs = ('Cargo.toml', 'Cargo.lock', 'scripts/ci-workspace-cache.py',
                      'scripts/ci-test-artifacts.py',
                      'scripts/ci-formal-process-suites.json', 'scripts/ci-rust-cache-toolchains.py',
                      '.cargo/config.toml', 'rust-toolchain.toml', 'crates/leaf/Cargo.toml')
            operational = (cache.WORKFLOW, 'scripts/ci-cache-policy.py')
            for name in (*inputs, *operational, 'src/lib.rs'):
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(name)
            source = ['b' * 40]

            def output(command, **kwargs):
                if command[:2] == ['cargo', 'metadata']:
                    # A virtual workspace does not list its root manifest as a package.
                    return json.dumps({'packages': [{'manifest_path': str(root / 'crates/leaf/Cargo.toml')}]})
                if command[:2] == ['git', 'rev-parse']:
                    return source[0]
                return ' '.join(command) + ' pinned-version'

            with patch.object(cache, 'ROOT', root), patch.object(cache.subprocess, 'check_output', side_effect=output), \
                 patch.dict(os.environ, {'OASIS7_WASM_TOOLCHAIN': 'nightly-2025-12-11'}, clear=True):
                for scope in ('formal-debug', 'formal-endpoint'):
                    host = cache.identity(scope)['prefix']
                    with patch.dict(os.environ, RUST_FORMAL_BUILD_IMAGE='sha256:' + 'a' * 64):
                        prebuilt = cache.identity(scope)['prefix']
                    with patch.dict(os.environ, RUST_FORMAL_BUILD_IMAGE='sha256:' + 'b' * 64):
                        other = cache.identity(scope)['prefix']
                    self.assertEqual(len({host, prebuilt, other}), 3)
                original = cache.identity('ordinary')
                self.assertTrue(cache.current_key('ordinary', original['key']))
                image = 'ghcr.io/nil-studio/oasis7/ci-rust-build@sha256:' + 'a' * 64
                with patch.dict(os.environ, ORDINARY_BUILD_IMAGE=image):
                    image_key = cache.identity('ordinary')['prefix']
                    self.assertNotEqual(image_key, original['prefix'])
                with patch.dict(os.environ, ORDINARY_BUILD_IMAGE=image[:-1] + 'b'):
                    self.assertNotEqual(cache.identity('ordinary')['prefix'], image_key)
                with patch.dict(os.environ, ORDINARY_BUILD_IMAGE='rust-build:latest'):
                    with self.assertRaisesRegex(ValueError, 'fixed Rust image'):
                        cache.identity('ordinary')
                self.assertEqual(cache.identity('ordinary')['prefix'], original['prefix'])

                self.assertNotEqual(cache.identity('formal')['prefix'], original['prefix'])
                source[0] = 'c' * 40
                (root / 'src/lib.rs').write_text('modified source')
                self.assertEqual(cache.identity('ordinary')['prefix'], original['prefix'])
                self.assertTrue(cache.identity('ordinary')['key'].endswith(source[0]))
                with patch.dict(os.environ, CARGO_BUILD_JOBS='1', CARGO_TERM_COLOR='never'):
                    self.assertEqual(cache.identity('ordinary')['prefix'], original['prefix'])
                for scope in ('ordinary', 'formal', 'formal-debug', 'formal-endpoint'):
                    baseline = cache.identity(scope)['prefix']
                    if scope != 'ordinary':
                        # Freeze every other input: profile alone must separate
                        # the abandoned opt2 Formal cache from opt0 restoration.
                        effective = cache.units.build_environment(scope)
                        self.assertEqual(effective['CARGO_PROFILE_DEV_OPT_LEVEL'], '0')
                        self.assertEqual(effective['CARGO_PROFILE_TEST_OPT_LEVEL'], '0')
                        old_environment = dict(effective, CARGO_PROFILE_DEV_OPT_LEVEL='2',
                                               CARGO_PROFILE_TEST_OPT_LEVEL='2')
                        with patch.object(cache.units, 'build_environment', return_value=old_environment):
                            old = cache.identity(scope)
                        self.assertNotEqual(old['prefix'], baseline)
                        requested = cache.identity(scope)['key']
                        args = SimpleNamespace(scope=scope, requested_key=requested,
                                               matched_key=old['key'], cache_hit='false')
                        report = {}
                        with patch.object(cache.archive, 'unpack_archive') as unpack:
                            with self.assertRaisesRegex(ValueError, 'incompatible action matched key'):
                                cache.restore_cache(args, report)
                        self.assertFalse(report['restored'])
                        unpack.assert_not_called()
                    for variable in ('RUSTFLAGS', 'CARGO_PROFILE_TEST_DEBUG', 'OASIS7_WASM_TOOLCHAIN',
                                     'CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER',
                                     'CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER'):
                        with self.subTest(scope=scope, variable=variable), patch.dict(os.environ, {variable: 'changed'}):
                            self.assertNotEqual(cache.identity(scope)['prefix'], baseline)
                    ordinary_stable = (
                        ('Cargo.lock', 'scripts/ci-workspace-cache.py',
                         'scripts/ci-rust-cache-toolchains.py', 'scripts/ci-test-artifacts.py',
                         'scripts/ci-formal-process-suites.json',
                         'crates/leaf/Cargo.toml')
                        if getattr(cache, 'ORDINARY_STABLE_IDENTITY', False)
                        else ()
                    )
                    for name in (*inputs, *operational):
                        path = root / name
                        before = path.read_text()
                        path.write_text(before + ' changed')
                        expected_unchanged = name in operational or (scope == 'ordinary' and name in ordinary_stable)
                        with self.subTest(scope=scope, path=name):
                            self.assertEqual(cache.identity(scope)['prefix'] == baseline, expected_unchanged)
                        path.write_text(before)
                    if getattr(cache, 'ORDINARY_STABLE_IDENTITY', False):
                        with patch.object(cache.units, 'CACHE_SCHEMA', cache.units.CACHE_SCHEMA + 1):
                            self.assertNotEqual(cache.identity(scope)['prefix'], baseline)
                    with patch.dict(os.environ, CI_CACHE_REPOSITORY_BUDGET_BYTES='20000000000'):
                        self.assertEqual(cache.identity(scope)['prefix'], baseline)
                    with patch.object(cache.units, 'build_variants', return_value=[('different', ['build'], [])]):
                        self.assertNotEqual(cache.identity(scope)['prefix'], baseline)
                if getattr(cache, 'ORDINARY_STABLE_IDENTITY', False):
                    # Incomplete metadata cannot prove independence, so retain all paths.
                    extra_manifest = root / 'crates/extra/Cargo.toml'
                    extra_manifest.parent.mkdir(parents=True, exist_ok=True)
                    extra_manifest.write_text('extra')

                    def output_with_extra(command, **kwargs):
                        if command[:2] == ['cargo', 'metadata']:
                            return json.dumps({'packages': [
                                {'manifest_path': str(root / 'crates/leaf/Cargo.toml')},
                                {'manifest_path': str(extra_manifest)},
                            ]})
                        return output(command, **kwargs)

                    with patch.object(cache.subprocess, 'check_output', side_effect=output_with_extra):
                        self.assertNotEqual(cache.identity('ordinary')['prefix'], original['prefix'])
                with patch.object(cache.platform, 'machine', return_value='different-architecture'):
                    self.assertNotEqual(cache.identity('ordinary')['prefix'], original['prefix'])
                (root / 'Cargo.toml').unlink()
                with self.assertRaises(FileNotFoundError):
                    cache.identity('ordinary')

    def test_ordinary_members_follow_local_nonmembers_and_require_explicit_roots(self):
        with tempfile.TemporaryDirectory() as directory, patch.object(cache, 'ROOT', Path(directory)):
            packages = [dict(name=name, manifest_path=str(cache.ROOT / name / 'Cargo.toml'), dependencies=[])
                        for name in ('app', 'leaf', 'unused')]
            packages[0]['dependencies'].append(dict(name='bridge', rename='alias'))
            (cache.ROOT / 'Cargo.lock').write_text(
                '[[package]]\nname="bridge"\ndependencies=["external"]\n'
                '[[package]]\nname="external"\nsource="registry+example"\ndependencies=["leaf 0.1.0"]\n')
            self.assertEqual(cache.ordinary_members(packages, [('test', ['test', '--package', 'app'], [])]),
                             {'app/Cargo.toml', 'leaf/Cargo.toml'})
            for args in (['test'], ['test', '--workspace'], ['test', '-p', 'unknown']):
                self.assertIsNone(cache.ordinary_members(packages, [('test', args, [])]))

    def test_only_matching_trusted_main_lane_can_stage(self):
        for scope in ('ordinary', 'formal', 'formal-debug', 'formal-endpoint'):
            for event in ('push', 'schedule'):
                with patch.dict(os.environ, environment(scope, GITHUB_EVENT_NAME=event), clear=True):
                    cache.trusted_writer(scope, key(scope))
            for changes in ({'GITHUB_JOB': 'oasis7-test-build-candidate'},
                            {'GITHUB_REF': 'refs/pull/1/merge'}, {'GITHUB_EVENT_NAME': 'pull_request'},
                            {'GITHUB_WORKFLOW_SHA': 'c' * 40}, {'ACTIONS_CACHE_MODE': 'read'},
                            {'GITHUB_WORKFLOW_REF': 'nil-studio/oasis7/.github/workflows/other.yml@refs/heads/main'}):
                with self.subTest(scope=scope, changes=changes), \
                     patch.dict(os.environ, environment(scope, **changes), clear=True), self.assertRaises(ValueError):
                    cache.trusted_writer(scope, key(scope))
            with patch.dict(os.environ, environment(scope), clear=True), self.assertRaises(ValueError):
                cache.trusted_writer(scope, key(scope, source='c'))

    def test_manual_writer_requires_full_in_event_payload(self):
        with tempfile.TemporaryDirectory() as directory:
            event = Path(directory).resolve() / 'event.json'
            for mode in ('full', 'newapi_bridge_package', None):
                event.write_text(json.dumps({'inputs': {'run_mode': mode}}))
                with patch.dict(os.environ, environment(GITHUB_EVENT_NAME='workflow_dispatch',
                                GITHUB_EVENT_PATH=str(event)), clear=True):
                    if mode == 'full':
                        cache.trusted_writer('ordinary', key())
                    else:
                        with self.assertRaises(ValueError):
                            cache.trusted_writer('ordinary', key())

    def test_measurement_does_not_query_capacity_or_prepare_payload(self):
        with tempfile.TemporaryDirectory() as directory:
            directory = Path(directory).resolve()
            root, state, _ = fixture(directory)
            args = SimpleNamespace(scope='ordinary', cache=directory / 'cache', state=state)
            with patch.object(cache, 'ROOT', root), patch.object(cache, 'api_client') as remote, \
                 patch.object(cache.archive, 'pack_archive') as pack:
                report = {}
                cache.measure_cache(args, report)
            self.assertTrue(report['eligible'])
            self.assertFalse(report['save'])
            self.assertEqual(report['selection'], 'libraries')
            remote.assert_not_called()
            pack.assert_not_called()
            self.assertFalse(args.cache.exists())

    def test_stage_rechecks_capacity_and_never_saves_when_inventory_grows(self):
        with tempfile.TemporaryDirectory() as directory:
            directory = Path(directory).resolve()
            root, state, _ = fixture(directory)
            args = SimpleNamespace(scope='ordinary', cache=directory / 'cache', state=state)
            first, second = api(), api([entry(key='unrelated', size_in_bytes=10_000_000_000)])
            with patch.object(cache, 'ROOT', root), patch.object(cache, 'identity', return_value={'key': key()}), \
                 patch.object(cache, 'api_client', side_effect=[first, second]), \
                 patch.dict(os.environ, environment(), clear=True):
                report = {}
                cache.stage_cache(args, 10_000_000_000, report)
            self.assertFalse(report['save'])
            self.assertEqual(report['reason'], 'repository cache capacity gap')
            self.assertGreater(report['upload_bound_bytes'], report['archive_bytes'])
            self.assertFalse((args.cache / cache.ARCHIVE_NAME).exists())

    def test_full_stage_preserves_dependency_space_after_final_inventory_read(self):
        reserve = 5 * 1024 ** 3 // 2
        limit = 10_000_000_000
        for scope in ('ordinary', 'formal'):
            for event in ('push', 'schedule', 'workflow_dispatch'):
                with self.subTest(scope=scope, event=event), tempfile.TemporaryDirectory() as directory:
                    directory = Path(directory).resolve()
                    root, state, _ = fixture(directory, scope)
                    event_path = directory / 'event.json'
                    event_path.write_text(json.dumps({'inputs': {'run_mode': 'full'}}))
                    args = SimpleNamespace(scope=scope, cache=directory / 'cache', state=state)
                    first = api()
                    final = api([entry(key='other-families', size_in_bytes=limit - reserve)])
                    with patch.object(cache, 'ROOT', root), \
                         patch.object(cache, 'identity', return_value={'key': key(scope)}), \
                         patch.object(cache, 'api_client', side_effect=[first, final]), \
                         patch.dict(os.environ, environment(scope, GITHUB_EVENT_NAME=event,
                                        GITHUB_EVENT_PATH=str(event_path)), clear=True):
                        report = {}
                        cache.stage_cache(args, limit, report)
                    first.list_caches.assert_called_once_with()
                    final.list_caches.assert_called_once_with()
                    self.assertEqual(report['observed_repository_bytes'], limit - reserve)
                    self.assertGreater(report['upload_bound_bytes'], report['archive_bytes'])
                    self.assertEqual(report['projected_repository_bytes'],
                                     limit - reserve + report['upload_bound_bytes'])
                    self.assertEqual(report['save'], event == 'push', report)
                    self.assertEqual(report['reserved_repository_bytes'], 0 if event == 'push' else reserve)
                    self.assertEqual((args.cache / cache.ARCHIVE_NAME).exists(), event == 'push')
                    if event != 'push':
                        self.assertEqual(report['reason'], 'dependency rotation headroom')

    def test_full_stage_can_save_when_actual_upload_and_rotation_space_both_fit(self):
        for scope in ('ordinary', 'formal'):
            with self.subTest(scope=scope), tempfile.TemporaryDirectory() as directory:
                directory = Path(directory).resolve()
                root, state, _ = fixture(directory, scope)
                args = SimpleNamespace(scope=scope, cache=directory / 'cache', state=state)
                with patch.object(cache, 'ROOT', root), \
                     patch.object(cache, 'identity', return_value={'key': key(scope)}), \
                     patch.object(cache, 'api_client', return_value=api()), \
                     patch.dict(os.environ, environment(scope, GITHUB_EVENT_NAME='schedule'), clear=True):
                    report = {}
                    cache.stage_cache(args, 10_000_000_000, report)
                self.assertTrue(report['save'], report)
                self.assertEqual(report['reserved_repository_bytes'], 5 * 1024 ** 3 // 2)
                self.assertGreaterEqual(report['projected_available_repository_bytes'],
                                        report['reserved_repository_bytes'])

    def test_stage_rejects_untrusted_or_nonfull_manual_runs_before_preparation(self):
        with tempfile.TemporaryDirectory() as directory:
            directory = Path(directory).resolve()
            event_path = directory / 'event.json'
            event_path.write_text(json.dumps({'inputs': {'run_mode': 'required'}}))
            args = SimpleNamespace(scope='ordinary', cache=directory / 'cache', state=directory / 'state.json')
            for changes in ({'GITHUB_JOB': 'oasis7-test-build-candidate'},
                            {'GITHUB_REF': 'refs/pull/1/merge'},
                            {'GITHUB_WORKFLOW_SHA': 'c' * 40},
                            {'GITHUB_EVENT_NAME': 'workflow_dispatch', 'GITHUB_EVENT_PATH': str(event_path)}):
                with self.subTest(changes=changes), \
                     patch.object(cache, 'identity', return_value={'key': key()}), \
                     patch.object(cache, 'api_client') as client, \
                     patch.object(cache, 'measure_cache') as measure, \
                     patch.dict(os.environ, environment(**changes), clear=True):
                    with self.assertRaises(ValueError):
                        cache.stage_cache(args, 10_000_000_000, {})
                    client.assert_not_called()
                    measure.assert_not_called()
                    self.assertFalse(args.cache.exists())

    def test_measured_ordinary_selection_fits_staging_without_hashing_or_copying(self):
        # Ordinary producer 120263591919 measured this logical library-only
        # byte count. A sparse file reproduces admission without allocating or
        # pretending to compress the hosted payload.
        observed_raw_bytes = 4_428_645_549
        with tempfile.TemporaryDirectory() as directory:
            directory = Path(directory).resolve()
            root, state, library = fixture(directory)
            with library.open('wb') as stream:
                stream.truncate(observed_raw_bytes - len(b'fingerprint'))
            args = SimpleNamespace(scope='ordinary', cache=directory / 'cache', state=state)
            with patch.object(cache, 'ROOT', root), patch.object(cache, 'api_client') as remote, \
                 patch.object(cache.units, '_cache_file') as hash_file, \
                 patch.object(cache.units, '_cache_copy') as copy_files:
                report = {}
                cache.measure_cache(args, report)
            self.assertEqual(report['raw_bytes'], observed_raw_bytes)
            self.assertTrue(report['eligible'], report)
            self.assertFalse(report['save'])
            remote.assert_not_called()
            hash_file.assert_not_called()
            copy_files.assert_not_called()

    def test_stage_round_trip_and_restore_requires_compatible_key(self):
        for scope in ('ordinary', 'formal'):
            with self.subTest(scope=scope), tempfile.TemporaryDirectory() as directory:
                directory = Path(directory).resolve()
                root, state, library = fixture(directory, scope)
                args = SimpleNamespace(scope=scope, cache=directory / 'cache', state=state)
                with patch.object(cache, 'ROOT', root), patch.object(cache, 'identity', return_value={'key': key(scope)}), \
                     patch.object(cache, 'api_client', return_value=api()), \
                     patch.dict(os.environ, environment(scope), clear=True):
                    report = {}
                    cache.stage_cache(args, 10_000_000_000, report)
                    self.assertTrue(report['save'], report)
                    payload = args.cache / 'workspace-units.tar.zst'
                    self.assertTrue(payload.is_file(), sorted(args.cache.iterdir()))
                    self.assertEqual(payload.read_bytes()[:4], b'\x28\xb5\x2f\xfd')
                    expected = library.read_bytes()
                    shutil.rmtree(root / 'target')
                    args.requested_key, args.matched_key, args.cache_hit = key(scope, 'c'), key(scope), 'false'
                    restored = {}
                    cache.restore_cache(args, restored)
                    self.assertTrue(restored['restored'], restored)
                    self.assertEqual(library.read_bytes(), expected)
                    args.matched_key = key(scope).replace('a' * 64, 'd' * 64)
                    with self.assertRaises(ValueError):
                        cache.restore_cache(args, {})

    def test_observation_requires_unique_complete_main_entry(self):
        for entries, confirmed in (([], False), ([entry(key=key())], True),
                                   ([entry(key=key(), size_in_bytes=0)], False),
                                   ([entry(key=key()), entry(2, key=key(), version='other')], False),
                                   ([entry(key=key(), ref='refs/pull/1/merge')], False)):
            with self.subTest(entries=entries), patch.object(cache, 'api_client', return_value=api(entries)):
                report = {}
                cache.observe_save('ordinary', key(), report)
                self.assertEqual(report['saved_confirmed'], confirmed)

    def test_wrong_selection_cannot_be_uploaded_as_ordinary(self):
        with tempfile.TemporaryDirectory() as directory:
            directory = Path(directory).resolve()
            root, state, _ = fixture(directory, 'formal')
            args = SimpleNamespace(scope='ordinary', cache=directory / 'cache', state=state)
            with patch.object(cache, 'ROOT', root), self.assertRaises(ValueError):
                cache.measure_cache(args, {})


class BoundedWorkspace(unittest.TestCase):
    def make_state(self, directory, sizes=(600, 500, 400)):
        import time
        base_ns = time.time_ns() - 1_000_000_000
        root = directory / 'checkout'
        root.mkdir()
        (root / 'Cargo.toml').write_text('[workspace]\n')
        os.utime(root / 'Cargo.toml', ns=(base_ns, base_ns))
        target = root / 'target'
        state = cache.units.cache_begin(root, selection='libraries')
        for index, size in enumerate(sizes):
            name, unit = f'unit{index}', f'{index + 1:016x}'
            fingerprint = f'debug/.fingerprint/{name}-{unit}'
            path = target / fingerprint
            path.mkdir(parents=True)
            (path / ('lib-' + name)).write_bytes(b'fingerprint')
            for suffix in ('rlib', 'rmeta', 'd'):
                output = f'debug/deps/{"" if suffix == "d" else "lib"}{name}-{unit}.{suffix}'
                file = target / output
                file.parent.mkdir(parents=True, exist_ok=True)
                with file.open('wb') as stream:
                    stream.truncate(size if suffix == 'rlib' else 10)
                os.utime(file, ns=(1_000_000_000 + index, 1_000_000_000 + index))
                state['files'].append(output)
            os.utime(path / ('lib-' + name), ns=(1_000_000_000 + index, 1_000_000_000 + index))
            os.utime(path, ns=(base_ns + index, base_ns + index))
            state['directories'].append(fingerprint)
            state['packages'][name] = name
        cache.units.cache_finish(state)
        return root, state

    def test_retains_complete_oldest_units_without_mutating_capture(self):
        with tempfile.TemporaryDirectory() as directory:
            root, state = self.make_state(Path(directory).resolve(), (400, 500, 600))
            original = json.loads(json.dumps(state))
            report = {}
            chosen = cache.bounded_library_state(state, 1000, report)
            self.assertEqual(state, original)
            self.assertEqual(len(chosen['directories']), 2)
            self.assertEqual(len(chosen['files']), 6)
            self.assertFalse(any('unit2-' in name for name in chosen['files'] + chosen['directories']))
            self.assertEqual(chosen['inputs'], state['inputs'])
            self.assertEqual(chosen['input_owners'], state['input_owners'])
            self.assertEqual(report['omitted_unit_groups'], 1)
            self.assertEqual(report['selection_policy'], 'whole-units-oldest-v2')
            self.assertNotIn('ordinary_baseline_units', chosen)
            measured = cache.units.cache_stage(chosen, Path(directory).resolve() / 'unused', 1000, measure_only=True)
            self.assertTrue(measured['eligible'], measured)
            self.assertEqual(report['selection_retained_bytes'], measured['raw_bytes'])
            reordered = dict(state, files=list(reversed(state['files'])), directories=list(reversed(state['directories'])))
            self.assertEqual(cache.bounded_library_state(reordered, 1000, {}), chosen)
            self.assertTrue(all((root / 'target' / name).exists() for name in state['files']))

    def test_public_library_alias_and_dep_info_follow_their_complete_unit(self):
        with tempfile.TemporaryDirectory() as directory:
            root, state = self.make_state(Path(directory).resolve(), (400, 500, 600))
            target = root / 'target'
            for index in range(3):
                unit = f'{index + 1:016x}'
                public = target / f'debug/libunit{index}.rlib'
                os.link(target / f'debug/deps/libunit{index}-{unit}.rlib', public)
                dep_info = public.with_suffix('.d')
                dep_info.write_bytes(b'dep-info')
                os.utime(dep_info, ns=(1_000_000_000 + index, 1_000_000_000 + index))
                state['files'].extend([public.relative_to(target).as_posix(),
                                       dep_info.relative_to(target).as_posix()])
            chosen = cache.bounded_library_state(state, 1900, {})
            self.assertNotIn('debug/libunit2.d', chosen['files'])
            self.assertNotIn('debug/libunit2.rlib', chosen['files'])
            for index in (0, 1):
                self.assertIn(f'debug/libunit{index}.d', chosen['files'])
                self.assertIn(f'debug/libunit{index}.rlib', chosen['files'])
                self.assertIn(f'debug/.fingerprint/unit{index}-{index + 1:016x}', chosen['directories'])
            mystery = target / 'debug/mystery.d'
            mystery.write_bytes(b'unbound')
            state['files'].append('debug/mystery.d')
            with self.assertRaisesRegex(ValueError, 'unbound bounded Cargo output'):
                cache.bounded_library_state(state, 1900, {})

    def test_ordinary_baseline_survives_newer_full_fast_units(self):
        with tempfile.TemporaryDirectory() as directory:
            _, state = self.make_state(Path(directory).resolve(), (500, 500, 600))
            baseline = 'debug/.fingerprint/unit2-0000000000000003'
            state['ordinary_baseline_units'] = [baseline]
            original = json.loads(json.dumps(state))
            report = {}
            chosen = cache.bounded_library_state(state, 1000, report)
            self.assertIn(baseline, chosen['directories'])
            self.assertEqual(len(chosen['files']), 3)
            self.assertEqual(state, original)
            self.assertEqual(report['selection_policy'], 'whole-units-ordinary-baseline-only-v3')
            self.assertEqual(report['ordinary_baseline_unit_groups'], 1)
            self.assertEqual(report['retained_ordinary_baseline_unit_groups'], 1)
            self.assertEqual(report['omitted_ordinary_baseline_unit_groups'], 0)
            self.assertEqual(report['omitted_ordinary_baseline_unit_samples'], [])
            self.assertFalse(report['omitted_ordinary_baseline_unit_samples_truncated'])
            self.assertLessEqual(report['selection_retained_bytes'], 1000)

    def test_measured_ordinary_selection_drops_unpinned_nonbaseline_even_under_budget(self):
        with tempfile.TemporaryDirectory() as directory:
            directory = Path(directory).resolve()
            root, state = self.make_state(directory, (100, 100, 100, 100))
            target = root / 'target/debug/deps'
            second = target / 'libunit1-0000000000000002.rlib'
            second.unlink()
            os.link(target / 'libunit0-0000000000000001.rlib', second)
            state['ordinary_baseline_units'] = [state['directories'][2]]
            state_path = directory / 'state.json'
            state_path.write_text(json.dumps(state))
            args = SimpleNamespace(scope='ordinary', state=state_path, cache=directory / 'cache')
            report = {}
            with patch.object(cache, 'ROOT', root):
                chosen = cache.measure_cache(args, report)
            self.assertEqual(set(chosen['directories']), set(state['directories'][:3]))
            self.assertEqual(report['retained_ordinary_baseline_unit_groups'], 1)
            self.assertEqual(report['omitted_ordinary_baseline_unit_groups'], 0)
            self.assertLess(report['raw_bytes'], report['full_selection_raw_bytes'])
            self.assertEqual(state['files'], json.loads(state_path.read_text())['files'])

    def test_oversized_baseline_retains_oldest_foundation_units_and_reports_omitted_samples(self):
        with tempfile.TemporaryDirectory() as directory:
            _, state = self.make_state(Path(directory).resolve(), (100, 100, 600))
            foundation = 'debug/.fingerprint/unit0-0000000000000001'
            middle = 'debug/.fingerprint/unit1-0000000000000002'
            top = 'debug/.fingerprint/unit2-0000000000000003'
            state['ordinary_baseline_units'] = [foundation, middle, top]
            report = {}
            chosen = cache.bounded_library_state(state, 350, report)
            self.assertEqual(chosen['ordinary_baseline_units'], [foundation, middle])
            self.assertEqual(chosen['directories'], [foundation, middle])
            self.assertEqual(report['ordinary_baseline_unit_groups'], 3)
            self.assertEqual(report['retained_ordinary_baseline_unit_groups'], 2)
            self.assertEqual(report['omitted_ordinary_baseline_unit_groups'], 1)
            self.assertEqual(report['omitted_ordinary_baseline_unit_samples'], [top])
            self.assertFalse(report['omitted_ordinary_baseline_unit_samples_truncated'])
            self.assertGreater(report['ordinary_baseline_bytes'], 350)
            self.assertLessEqual(report['selection_retained_bytes'], 350)
            reduced = cache.bounded_library_state(chosen, 150, {})
            self.assertEqual(reduced['directories'], [foundation])
            self.assertEqual(reduced['ordinary_baseline_units'], [foundation])

    def test_oversized_baseline_remains_bounded_and_reselection_keeps_priority(self):
        with tempfile.TemporaryDirectory() as directory:
            _, state = self.make_state(Path(directory).resolve(), (600, 100, 100))
            large = 'debug/.fingerprint/unit0-0000000000000001'
            small = 'debug/.fingerprint/unit1-0000000000000002'
            state['ordinary_baseline_units'] = [large, small]
            report = {}
            chosen = cache.bounded_library_state(state, 300, report)
            self.assertEqual(chosen['ordinary_baseline_units'], [small])
            self.assertEqual(chosen['directories'], [small])
            self.assertEqual(report['ordinary_baseline_unit_groups'], 2)
            self.assertEqual(report['retained_ordinary_baseline_unit_groups'], 1)
            self.assertEqual(report['omitted_ordinary_baseline_unit_groups'], 1)
            self.assertEqual(report['omitted_ordinary_baseline_unit_samples'], [large])
            self.assertGreater(report['ordinary_baseline_bytes'], 300)
            self.assertLessEqual(report['selection_retained_bytes'], 300)
            reduced = cache.bounded_library_state(chosen, 150, {})
            self.assertEqual(reduced['directories'], [small])
            self.assertEqual(reduced['ordinary_baseline_units'], [small])

    def test_measure_emits_warning_when_ordinary_baseline_is_trimmed(self):
        with tempfile.TemporaryDirectory() as directory:
            directory = Path(directory).resolve()
            root, state = self.make_state(directory, (100, 100, 600))
            state['ordinary_baseline_units'] = list(state['directories'])
            state_path = directory / 'state.json'
            state_path.write_text(json.dumps(state))
            buffer = io.StringIO()
            with patch.object(cache, 'ROOT', root), \
                 patch.dict(cache.policy.FAMILIES['ordinary'], {'staging_bytes': 350}), \
                 patch.dict(os.environ, {'GITHUB_ACTIONS': 'true'}, clear=False), \
                 redirect_stdout(buffer):
                code = cache.main(['measure', '--scope', 'ordinary',
                                   '--state', str(state_path),
                                   '--cache', str(directory / 'cache')])
            self.assertEqual(code, 0)
            lines = buffer.getvalue().splitlines()
            self.assertTrue(any(line.startswith('::warning::ordinary workspace cache omitted 1 baseline unit group(s)')
                                for line in lines), lines)
            payload = json.loads(lines[-1])
            self.assertEqual(payload['omitted_ordinary_baseline_unit_groups'], 1)
            self.assertEqual(payload['omitted_ordinary_baseline_unit_samples'],
                             ['debug/.fingerprint/unit2-0000000000000003'])

    def test_malformed_baseline_cannot_name_unrecorded_or_partial_units(self):
        baseline = 'debug/.fingerprint/unit0-0000000000000001'
        for value in (None, baseline, {}, [None], [baseline, baseline], ['../outside'],
                      ['debug/.fingerprint/unknown-ffffffffffffffff'],
                      ['debug/deps/libunit0-0000000000000001.rlib']):
            with self.subTest(value=value), tempfile.TemporaryDirectory() as directory:
                _, state = self.make_state(Path(directory).resolve())
                state['ordinary_baseline_units'] = value
                with self.assertRaisesRegex(ValueError, 'ordinary baseline'):
                    cache.bounded_library_state(state, 1000, {})

    def test_oversized_newest_unit_does_not_discard_smaller_complete_units(self):
        with tempfile.TemporaryDirectory() as directory:
            _, state = self.make_state(Path(directory).resolve(), (100, 100, 2000))
            chosen = cache.bounded_library_state(state, 300, {})
            self.assertEqual(len(chosen['directories']), 2)
            self.assertFalse(any('unit2-' in name for name in chosen['files']))

    def test_malformed_capture_cannot_be_pruned_into_success(self):
        for change in ('incomplete', 'selection', 'unsafe', 'missing', 'unbound', 'ambiguous'):
            with self.subTest(change=change), tempfile.TemporaryDirectory() as directory:
                root, state = self.make_state(Path(directory).resolve())
                if change == 'incomplete':
                    state['complete'] = False
                elif change == 'selection':
                    state['selection'] = 'all'
                elif change == 'unsafe':
                    state['files'].append('../outside')
                elif change == 'missing':
                    (root / 'target' / state['files'][0]).unlink()
                elif change == 'unbound':
                    path = root / 'target/debug/mystery.rlib'
                    path.write_bytes(b'x')
                    state['files'].append('debug/mystery.rlib')
                else:
                    state['directories'].append('debug/.fingerprint/other-0000000000000001')
                with self.assertRaises((OSError, ValueError)):
                    cache.bounded_library_state(state, 1000, {})

    def test_generator_units_and_unhashed_libraries_are_pinned(self):
        with tempfile.TemporaryDirectory() as directory:
            root, state = self.make_state(Path(directory).resolve())
            target = root / 'target'
            additions = ['debug/build/generator-1111111111111111',
                         'debug/.fingerprint/generator-1111111111111111',
                         'debug/build/generator-2222222222222222',
                         'debug/.fingerprint/generator-2222222222222222',
                         'debug/.fingerprint/mixed-3333333333333333']
            for name in additions:
                path = target / name
                path.mkdir(parents=True)
                (path / 'metadata').write_bytes(b'x')
            state['directories'].extend(additions)
            outputs = ['debug/build/generator-1111111111111111/build-script-build',
                       'debug/deps/libmixed.so', 'debug/deps/libmixed.rlib', 'debug/deps/mixed.d']
            for name in outputs:
                (target / name).write_bytes(b'output')
            state['files'].extend(outputs)
            state['unhashed_libraries'] = {'debug/mixed': dict(profile='debug', package='mixed',
                name='mixed', filenames=['debug/deps/libmixed.so', 'debug/deps/libmixed.rlib'])}
            chosen = cache.bounded_library_state(state, 500, {})
            self.assertTrue(set(additions) <= set(chosen['directories']))
            self.assertTrue(set(outputs) <= set(chosen['files']))
            with self.assertRaisesRegex(ValueError, 'mandatory'):
                cache.bounded_library_state(state, 1, {})

    def test_cross_unit_hardlinks_are_not_split(self):
        with tempfile.TemporaryDirectory() as directory:
            root, state = self.make_state(Path(directory).resolve(), (100, 100, 200))
            first, second = [root / 'target/debug/deps' / f'libunit{index}-{index + 1:016x}.rlib'
                             for index in (0, 1)]
            second.unlink()
            os.link(first, second)
            chosen = cache.bounded_library_state(state, 300, {})
            self.assertEqual(len(chosen['directories']), 2)
            self.assertFalse(any('unit2-' in name for name in chosen['files']))
            with self.assertRaisesRegex(ValueError, 'mandatory'):
                cache.bounded_library_state(state, 200, {})

    def test_real_observed_raw_size_is_bounded_without_hash_or_copy(self):
        # Sparse fixtures reproduce the 12,144,199,095-byte observed selection,
        # not its compression ratio or its actual compiled output contents.
        with tempfile.TemporaryDirectory() as directory:
            directory = Path(directory).resolve()
            observed = 12_144_199_095
            root, state = self.make_state(directory, (observed // 3 - 31,) * 3)
            state_path = directory / 'state.json'
            state_path.write_text(json.dumps(state))
            args = SimpleNamespace(scope='ordinary', state=state_path, cache=directory / 'cache')
            with patch.object(cache, 'ROOT', root), patch.object(cache.units, '_cache_file') as digest, \
                 patch.object(cache.units, '_cache_copy') as copy, patch.object(cache, 'api_client') as remote:
                report = {}
                chosen = cache.measure_cache(args, report)
            self.assertEqual(report['full_selection_raw_bytes'], observed)
            self.assertTrue(report['eligible'], report)
            self.assertLessEqual(report['raw_bytes'], cache.policy.FAMILIES['ordinary']['staging_bytes'])
            self.assertLess(len(chosen['files']), len(state['files']))
            digest.assert_not_called()
            copy.assert_not_called()
            remote.assert_not_called()
            self.assertFalse(args.cache.exists())

    def test_upload_miss_reselects_locally_and_rechecks_final_inventory(self):
        for inventory_growth in (False, True):
            with self.subTest(inventory_growth=inventory_growth), tempfile.TemporaryDirectory() as directory:
                directory = Path(directory).resolve()
                root, state = self.make_state(directory, (100, 300, 100))
                state['ordinary_baseline_units'] = state['directories'][:2]
                state_path = directory / 'state.json'
                state_path.write_text(json.dumps(state))
                args = SimpleNamespace(scope='ordinary', state=state_path, cache=directory / 'cache')
                first, final = api(), api([entry(key='other', size_in_bytes=10_000_000_000)] if inventory_growth else [])
                limit = cache.policy.FAMILIES['ordinary']['max_upload_bytes']
                packed = []

                def pack(staged, payload, maximum, **kwargs):
                    manifest = json.loads((staged / 'manifest.json').read_text())
                    packed.append(set(manifest['files']))
                    payload.write_bytes(b'mock archive')
                    return dict(archive_bytes=12)

                with patch.object(cache, 'ROOT', root), patch.object(cache, 'identity', return_value={'key': key()}), \
                     patch.object(cache, 'api_client', side_effect=[first, final]), \
                     patch.object(cache.archive, 'pack_archive', side_effect=pack), \
                     patch.object(cache.archive, 'upload_bound', side_effect=[{'upload_bound_bytes': limit * 2},
                                                                            {'upload_bound_bytes': limit}]), \
                     patch.dict(os.environ, environment(), clear=True):
                    report = {}
                    cache.stage_cache(args, 10_000_000_000, report)
                self.assertEqual(len(packed), 2)
                self.assertTrue(packed[1] < packed[0])
                self.assertTrue(any('unit0-' in name for name in packed[1]))
                self.assertEqual(report['retained_ordinary_baseline_unit_groups'], 1)
                self.assertEqual(report['omitted_ordinary_baseline_unit_groups'], 1)
                self.assertFalse(any('unit2-' in name for name in packed[0]))
                self.assertEqual(report['save'], not inventory_growth, report)
                self.assertEqual((args.cache / cache.ARCHIVE_NAME).exists(), not inventory_growth)
                first.list_caches.assert_called_once_with()
                final.list_caches.assert_called_once_with()
                self.assertEqual(len(report['pack_attempts']), 2)

    def test_pack_retries_are_bounded_and_do_not_publish_an_oversized_archive(self):
        with tempfile.TemporaryDirectory() as directory:
            directory = Path(directory).resolve()
            root, state = self.make_state(directory, (100,) * 20)
            state_path = directory / 'state.json'
            state_path.write_text(json.dumps(state))
            args = SimpleNamespace(scope='ordinary', state=state_path, cache=directory / 'cache')
            limit = cache.policy.FAMILIES['ordinary']['max_upload_bytes']

            def pack(staged, payload, maximum, **kwargs):
                payload.write_bytes(b'mock archive')
                return dict(archive_bytes=12)

            with patch.object(cache, 'ROOT', root), patch.object(cache, 'identity', return_value={'key': key()}), \
                 patch.object(cache, 'api_client', return_value=api()), \
                 patch.object(cache.archive, 'pack_archive', side_effect=pack) as packing, \
                 patch.object(cache.archive, 'upload_bound', return_value={'upload_bound_bytes': limit + 1}), \
                 patch.dict(os.environ, environment(), clear=True):
                report = {}
                cache.stage_cache(args, 10_000_000_000, report)
            self.assertEqual(packing.call_count, 3)
            self.assertFalse(report['save'])
            self.assertEqual(report['reason'], 'ordinary single upload budget')
            self.assertFalse((args.cache / cache.ARCHIVE_NAME).exists())

    def test_formal_budget_has_consistent_generation_and_repository_limits(self):
        policy = cache.policy
        spec = policy.FAMILIES['formal']
        self.assertEqual((spec['max_upload_bytes'], spec['max_bytes'], spec['rotation_bytes']),
                         (1024 ** 3, 2 * 1024 ** 3, 3 * 1024 ** 3))
        observed = 817_681_480
        self.assertTrue(policy.save_policy([], key('formal'), observed, 20_000_000_000)['capacity_allowed'])
        retained = [entry(index, key=key('formal', f'{index:x}'), size_in_bytes=1024 ** 3) for index in (1, 2)]
        self.assertTrue(policy.save_policy(retained, key('formal'), 1024 ** 3, 20_000_000_000)['capacity_allowed'])
        self.assertEqual(policy.save_policy([], key('formal'), 1024 ** 3 + 1, 20_000_000_000)['reason'],
                         'formal single upload budget')
        crowded = [entry(key='other-families', size_in_bytes=20_000_000_000 - observed + 1)]
        self.assertEqual(policy.save_policy(crowded, key('formal'), observed, 20_000_000_000)['reason'],
                         'repository cache capacity gap')
        occupied = [entry(key='other-families', size_in_bytes=20_000_000_000 - observed)]
        self.assertEqual(policy.save_policy(occupied, key('formal'), observed, 20_000_000_000,
                         reserved_repository_bytes=policy.DEPENDENCY_ROTATION_HEADROOM_BYTES)['reason'],
                         'dependency rotation headroom')


@unittest.skipUnless(all(shutil.which(tool) for tool in ('cargo', 'rustc', 'zstd')),
                     'compact workspace smoke requires Cargo, rustc and zstd')
class RealCargoCompact(unittest.TestCase):
    def test_ordinary_unrelated_member_preserves_prefix_and_real_cargo_reuse(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory).resolve()
            root = base / 'repo'
            variants = [('required', ['test', '-p', 'app'], [])]

            def write(name, content):
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(content)

            def member(name, deps=''):
                write(f'{name}/Cargo.toml', f'[package]\nname="{name}"\nversion="0.1.0"\nedition="2021"\n' + deps)
                write(f'{name}/src/lib.rs', 'pub fn value() -> u32 { 7 }\n')

            def workspace(members, resolver='2'):
                write('Cargo.toml', f'[workspace]\nmembers={json.dumps(members)}\nresolver="{resolver}"\n')
                subprocess.run(['cargo', 'generate-lockfile', '--offline'], cwd=root, check=True, capture_output=True)

            def build():
                data = subprocess.check_output(['cargo', 'build', '--offline', '--locked', '-p', 'app',
                                                '--message-format=json'], cwd=root, text=True)
                return [m for m in map(json.loads, data.splitlines()) if m['reason'] == 'compiler-artifact']

            for script in ('ci-workspace-cache.py', 'ci-rust-cache-toolchains.py',
                           'ci-test-artifacts.py', 'ci-formal-process-suites.json'):
                write('scripts/' + script, script)
            member('app', '[dependencies]\nalias={package="leaf",path="../leaf"}\n')
            member('leaf')
            subprocess.run(['git', 'init', '-q'], cwd=root, check=True)
            subprocess.run(['git', '-c', 'user.name=Test', '-c', 'user.email=test@example.org',
                            'commit', '-q', '--allow-empty', '-m', 'fixture'], cwd=root, check=True)
            with patch.object(cache, 'ROOT', root), patch.object(cache.units, 'build_variants', return_value=variants), \
                 patch.dict(os.environ, CARGO_INCREMENTAL='0'):
                for name in ('CARGO_TARGET_DIR', 'RUSTC_WRAPPER', 'RUSTC_WORKSPACE_WRAPPER'):
                    os.environ.pop(name, None)
                workspace(['app', 'leaf'])
                prefix = cache.identity('ordinary')['prefix']
                formal = cache.identity('formal')['prefix']
                state = cache.units.cache_begin(root, selection='libraries')
                for message in build():
                    cache.units.cache_record(state, message)
                cache.units.cache_finish(state)
                saved = base / 'saved'
                self.assertTrue(cache.units.cache_stage(state, saved)['save'])
                shutil.rmtree(root / 'target')
                member('extra')
                workspace(['app', 'leaf', 'extra'])
                self.assertEqual(cache.identity('ordinary')['prefix'], prefix)
                self.assertNotEqual(cache.identity('formal')['prefix'], formal)
                self.assertFalse(cache.units.cache_restore(root, saved)['restored'])
                result = cache.units.cache_restore(root, saved, unrelated_members=cache.unrelated_ordinary_members)
                self.assertTrue(result['restored'], result)
                self.assertEqual(result['refreshed_input_scopes'], ['extra'])
                self.assertEqual({m['target']['name']: m['fresh'] for m in build()}, {'app': True, 'leaf': True})
                workspace(['app', 'leaf', 'extra'], resolver='1')
                self.assertNotEqual(cache.identity('ordinary')['prefix'], prefix)
                workspace(['app', 'leaf', 'extra'])
                member('leaf', '[build-dependencies]\nextra={path="../extra"}\n')
                workspace(['app', 'leaf', 'extra'])
                self.assertNotEqual(cache.identity('ordinary')['prefix'], prefix)
                self.assertFalse(cache.units.cache_restore(
                    root, saved, unrelated_members=cache.unrelated_ordinary_members)['restored'])

    def test_baseline_survives_later_feature_variant_and_cargo_checks_changed_inputs(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory).resolve()
            root = base / 'checkout'
            sources = {
                'Cargo.toml': '[workspace]\nmembers=["base","app"]\nresolver="2"\n'
                              '[profile.dev]\ndebug=0\nincremental=false\n',
                'base/Cargo.toml': '[package]\nname="priority_base"\nversion="0.1.0"\nedition="2021"\n'
                                   '[features]\nfull=[]\n',
                'base/src/lib.rs': '#[cfg(not(feature="full"))]\npub fn value() -> u32 { 7 }\n'
                                   '#[cfg(feature="full")]\npub fn value() -> u32 { 11 }\n',
                'app/Cargo.toml': '[package]\nname="priority_app"\nversion="0.1.0"\nedition="2021"\n'
                                  '[dependencies]\npriority_base={path="../base"}\n'
                                  '[features]\nfull=["priority_base/full"]\n',
                'app/src/main.rs': 'fn main() { println!("{}", priority_base::value()); }\n',
                'app/tests/value.rs': '#[test]\nfn has_binary() { '
                                      'assert!(!env!("CARGO_BIN_EXE_priority_app").is_empty()); }\n',
            }
            for name, content in sources.items():
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(content)
            env = dict(os.environ, CARGO_INCREMENTAL='0')
            for name in ('CARGO_TARGET_DIR', 'RUSTC_WRAPPER', 'RUSTC_WORKSPACE_WRAPPER'):
                env.pop(name, None)
            subprocess.run(['cargo', 'generate-lockfile', '--offline'], cwd=root, env=env,
                           check=True, capture_output=True)

            def build(full=False, state=None):
                command = ['cargo', 'test', '--workspace', '--tests', '--no-run', '--offline', '--locked',
                           '--message-format=json']
                if full:
                    command += ['--features', 'priority_app/full']
                result = subprocess.run(command, cwd=root, env=env, text=True, capture_output=True)
                self.assertEqual(result.returncode, 0, result.stderr)
                messages = [json.loads(line) for line in result.stdout.splitlines() if line.startswith('{')]
                if state is not None:
                    for message in messages:
                        cache.units.cache_record(state, message, ordinary_baseline=not full)
                artifacts = [item for item in messages if item.get('reason') == 'compiler-artifact']
                library = [item for item in artifacts if item['target']['kind'] == ['lib']
                           and item['profile']['test'] is False]
                self.assertEqual(len(library), 1)
                # Test harnesses and ordinary executables remain outside this
                # library cache even when their invocation has baseline priority.
                self.assertTrue(all(not item['fresh'] for item in artifacts if item not in library))
                value = subprocess.check_output([str(root / 'target/debug/priority_app')], text=True).strip()
                return library[0]['fresh'], value

            state = cache.units.cache_begin(root, selection='libraries')
            self.assertEqual(build(full=True, state=state), (False, '11'))
            self.assertEqual(build(state=state), (False, '7'))
            cache.units.cache_finish(state)
            self.assertEqual(len(state['directories']), 2)
            self.assertEqual(len(state['ordinary_baseline_units']), 1)
            measured = cache.units.cache_stage(state, base / 'unused', measure_only=True)
            # Either complete feature variant fits, but their union cannot.
            budget = measured['raw_bytes'] - 1
            legacy = dict(state)
            del legacy['ordinary_baseline_units']
            selected = {
                'legacy': cache.bounded_library_state(legacy, budget, {}),
                'baseline': cache.bounded_library_state(state, budget, {}),
            }
            for name, chosen in selected.items():
                self.assertEqual(len(chosen['directories']), 1)
                staged = cache.units.cache_stage(chosen, base / name, budget)
                self.assertTrue(staged['save'], staged)
            self.assertNotEqual(selected['legacy']['directories'], selected['baseline']['directories'])

            def restore(name):
                shutil.rmtree(root / 'target')
                for source in (*sources, 'Cargo.lock'):
                    os.utime(root / source, None)
                restored = cache.units.cache_restore(root, base / name, budget)
                self.assertTrue(restored['restored'], restored)
                return restored

            self.assertEqual(restore('legacy')['changed_inputs'], 0)
            self.assertEqual(build(), (False, '7'))
            self.assertEqual(restore('baseline')['changed_inputs'], 0)
            self.assertEqual(build(), (True, '7'))
            self.assertEqual(restore('baseline')['changed_inputs'], 0)
            self.assertEqual(build(full=True), (False, '11'))

            source = root / 'base/src/lib.rs'
            source.write_text(sources['base/src/lib.rs'].replace('{ 7 }', '{ 9 }'))
            old_stamp = state['inputs']['base/src/lib.rs']['mtime_ns']
            os.utime(source, ns=(old_stamp, old_stamp))
            # Keep the changed input's old mtime to exercise content validation,
            # rather than relying only on Cargo observing a newer checkout.
            shutil.rmtree(root / 'target')
            restored = cache.units.cache_restore(root, base / 'baseline', budget)
            self.assertTrue(restored['restored'], restored)
            self.assertEqual(restored['changed_inputs'], 1)
            self.assertEqual(build(), (False, '9'))

    def test_compatible_restore_is_fresh_and_changed_leaf_rebuilds(self):
        for scope in ('ordinary', 'formal'):
            with self.subTest(scope=scope), tempfile.TemporaryDirectory() as directory:
                base = Path(directory).resolve()
                root = base / 'checkout'
                sources = {
                    'Cargo.toml': '[workspace]\nmembers=["base", "leaf"]\nresolver="2"\n'
                                  '[profile.dev]\ndebug=0\nincremental=false\n',
                    'base/Cargo.toml': '[package]\nname="compact_base"\nversion="0.1.0"\nedition="2021"\n',
                    'base/src/lib.rs': 'pub fn value() -> u32 { 7 }\n',
                    'base/build.rs': 'fn main() { println!("cargo:rerun-if-changed=src/lib.rs"); }\n',
                    'leaf/Cargo.toml': '[package]\nname="compact_leaf"\nversion="0.1.0"\nedition="2021"\n'
                                       '[dependencies]\ncompact_base={path="../base"}\n',
                    'leaf/src/lib.rs': 'pub fn value() -> u32 { compact_base::value() }\n',
                    'leaf/src/main.rs': 'fn main() { println!("{}", compact_leaf::value()); }\n',
                }
                for name, content in sources.items():
                    path = root / name
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_text(content)
                env = dict(os.environ, CARGO_INCREMENTAL='0')
                for name in ('CARGO_TARGET_DIR', 'RUSTC_WRAPPER', 'RUSTC_WORKSPACE_WRAPPER'):
                    env.pop(name, None)
                subprocess.run(['cargo', 'generate-lockfile', '--offline'], cwd=root, env=env,
                               check=True, capture_output=True)

                def build(state=None):
                    result = subprocess.run(['cargo', 'build', '--workspace', '--offline', '--locked',
                                             '--message-format=json'], cwd=root, env=env,
                                            text=True, capture_output=True)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    messages = [json.loads(line) for line in result.stdout.splitlines() if line.startswith('{')]
                    if state is not None:
                        for message in messages:
                            cache.units.cache_record(state, message)
                        cache.units.cache_finish(state)
                    value = subprocess.check_output([str(root / 'target/debug/compact_leaf')], text=True).strip()
                    return [m for m in messages if m.get('reason') == 'compiler-artifact'], value

                state = cache.units.cache_begin(root, selection='libraries' if scope == 'ordinary' else 'all')
                cold_units, value = build(state)
                self.assertEqual(value, '7')
                self.assertTrue(all(not unit['fresh'] for unit in cold_units))
                state_path = base / 'state.json'
                state_path.write_text(json.dumps(state))
                saved = {'key': key(scope)}
                requested = {'key': key(scope, 'c')}
                if scope == 'ordinary':
                    def variant(package, source):
                        return cache.ordinary_identity(dict(member_manifests=['leaf/Cargo.toml'],
                            variants=[('required', ['build', '-p', package], [])]), source * 40)
                    saved = variant('compact_base', 'b')
                    requested = variant('compact_leaf', 'c')
                args = SimpleNamespace(scope=scope, state=state_path, cache=base / 'cache',
                                       requested_key=requested['key'], matched_key=saved['key'], cache_hit='false')
                with patch.object(cache, 'ROOT', root), patch.object(cache, 'identity', return_value=saved) as identify, \
                     patch.object(cache, 'api_client', return_value=api()), \
                     patch.dict(os.environ, environment(scope)):
                    report = {}
                    cache.stage_cache(args, 10_000_000_000, report)
                    self.assertTrue(report['save'], report)
                    self.assertEqual((args.cache / cache.ARCHIVE_NAME).read_bytes()[:4], b'\x28\xb5\x2f\xfd')
                    identify.return_value = requested
                    for changed in (False, True):
                        shutil.rmtree(root / 'target')
                        for name in (*sources, 'Cargo.lock'):
                            os.utime(root / name, None)
                        if changed:
                            leaf = root / 'leaf/src/lib.rs'
                            leaf.write_text('pub fn value() -> u32 { compact_base::value() + 2 }\n')
                            previous = state['inputs']['leaf/src/lib.rs']['mtime_ns']
                            os.utime(leaf, ns=(previous, previous))
                        restored = {}
                        cache.restore_cache(args, restored)
                        self.assertTrue(restored['restored'], restored)
                        self.assertEqual(restored['changed_inputs'], int(changed))
                        if scope == 'ordinary':
                            self.assertEqual(restored['tier'], 'compat')
                            self.assertEqual(restored['changed_components'], ['build.variants'])
                            self.assertFalse((root / 'target/debug/compact_leaf').exists())
                        warm_units, value = build()
                        self.assertEqual(value, '9' if changed else '7')
                        for unit in warm_units:
                            expected = not ((changed and unit['target']['name'] == 'compact_leaf')
                                            or (scope == 'ordinary' and 'bin' in unit['target']['kind']))
                            self.assertEqual(unit['fresh'], expected, unit)

                    if scope == 'ordinary':
                        # Dropping the internal dependency edge updates both leaf/Cargo.toml and Cargo.lock;
                        # ordinary prefix stays compatible and cache_restore refreshes mtimes so Cargo
                        # keeps compact_base fresh while rebuilding compact_leaf cleanly.
                        shutil.rmtree(root / 'target')
                        for name in (*sources, 'Cargo.lock'):
                            os.utime(root / name, None)
                        leaf_manifest = root / 'leaf/Cargo.toml'
                        leaf_source = root / 'leaf/src/lib.rs'
                        lock_file = root / 'Cargo.lock'
                        leaf_manifest.write_text('[package]\nname="compact_leaf"\nversion="0.1.0"\nedition="2021"\n')
                        leaf_source.write_text('pub fn value() -> u32 { 42 }\n')
                        subprocess.run(['cargo', 'generate-lockfile', '--offline'], cwd=root, env=env,
                                       check=True, capture_output=True)
                        for modified, rel in ((leaf_manifest, 'leaf/Cargo.toml'),
                                              (leaf_source, 'leaf/src/lib.rs'),
                                              (lock_file, 'Cargo.lock')):
                            old_ns = state['inputs'][rel]['mtime_ns']
                            os.utime(modified, ns=(old_ns, old_ns))
                        restored = {}
                        cache.restore_cache(args, restored)
                        self.assertTrue(restored['restored'], restored)
                        self.assertEqual(restored['changed_inputs'], 3)
                        lock_units, value = build()
                        self.assertEqual(value, '42')
                        self.assertTrue(all(u['fresh'] for u in lock_units if u['target']['name'] == 'compact_base'))
                        self.assertTrue(all(not u['fresh'] for u in lock_units if u['target']['name'] == 'compact_leaf'))


    def test_bounded_subset_rebuilds_omitted_units_and_changed_retained_source(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory).resolve()
            root = base / 'checkout'
            sources = {
                'Cargo.toml': '[workspace]\nmembers=["a","b","app"]\nresolver="2"\n'
                              '[profile.dev]\ndebug=0\nincremental=false\n',
                'a/Cargo.toml': '[package]\nname="trim_a"\nversion="0.1.0"\nedition="2021"\n',
                'b/Cargo.toml': '[package]\nname="trim_b"\nversion="0.1.0"\nedition="2021"\n',
                'a/src/lib.rs': 'pub fn value() -> u32 { 7 }\n',
                'b/src/lib.rs': 'pub fn value() -> u32 { 8 }\n',
                'app/Cargo.toml': '[package]\nname="trim_app"\nversion="0.1.0"\nedition="2021"\n'
                                  '[dependencies]\ntrim_a={path="../a"}\ntrim_b={path="../b"}\n',
                'app/src/main.rs': 'fn main() { println!("{}", trim_a::value()+trim_b::value()); }\n',
            }
            for name, text in sources.items():
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(text)
            env = dict(os.environ, CARGO_INCREMENTAL='0')
            for name in ('CARGO_TARGET_DIR', 'RUSTC_WRAPPER', 'RUSTC_WORKSPACE_WRAPPER'):
                env.pop(name, None)
            subprocess.run(['cargo', 'generate-lockfile', '--offline'], cwd=root, env=env,
                           check=True, capture_output=True)

            def build():
                result = subprocess.run(['cargo', 'build', '--workspace', '--offline', '--locked',
                                         '--message-format=json'], cwd=root, env=env, text=True, capture_output=True)
                self.assertEqual(result.returncode, 0, result.stderr)
                return [json.loads(line) for line in result.stdout.splitlines() if line.startswith('{')]

            state = cache.units.cache_begin(root, selection='libraries')
            for message in build():
                cache.units.cache_record(state, message)
            cache.units.cache_finish(state)
            measured = cache.units.cache_stage(state, base / 'unused', measure_only=True)
            budget = measured['raw_bytes'] - 1
            chosen = cache.bounded_library_state(state, budget, {})
            self.assertEqual(len(chosen['directories']), 1)
            kept = Path(chosen['directories'][0]).name.rsplit('-', 1)[0]
            staged = cache.units.cache_stage(chosen, base / 'saved', budget)
            self.assertTrue(staged['save'], staged)
            for changed in (False, True):
                shutil.rmtree(root / 'target')
                for name in (*sources, 'Cargo.lock'):
                    os.utime(root / name, None)
                if changed:
                    file = root / ('a' if kept == 'trim_a' else 'b') / 'src/lib.rs'
                    old = 7 if kept == 'trim_a' else 8
                    file.write_text(f'pub fn value() -> u32 {{ {old + 1} }}\n')
                    old_stamp = state['inputs'][file.relative_to(root).as_posix()]['mtime_ns']
                    os.utime(file, ns=(old_stamp, old_stamp))
                restored = cache.units.cache_restore(root, base / 'saved', budget)
                self.assertTrue(restored['restored'], restored)
                artifacts = [item for item in build() if item.get('reason') == 'compiler-artifact']
                for item in artifacts:
                    self.assertEqual(item['fresh'], item['target']['name'] == kept and not changed, item)
                value = subprocess.check_output([str(root / 'target/debug/trim_app')], text=True).strip()
                self.assertEqual(value, '16' if changed else '15')

    def test_consume_source_restore_moves_same_device_inodes_and_falls_back_on_exdev(self):
        import errno
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory).resolve()
            root, state_path, library = fixture(base)
            alias = root / 'target/debug/deps/libtiny-alias-1234567890abcdef.rlib'
            os.link(library, alias)
            state = json.loads(state_path.read_text())
            state['files'] = sorted({*state['files'], alias.relative_to(root / 'target').as_posix()})
            state['complete'] = True
            staged_dir = base / 'staged'
            staged = cache.units.cache_stage(state, staged_dir)
            self.assertTrue(staged['save'], staged)
            rel_lib = library.relative_to(root / 'target').as_posix()
            rel_alias = alias.relative_to(root / 'target').as_posix()
            staged_inode = (staged_dir / 'target' / rel_lib).stat().st_ino
            self.assertEqual((staged_dir / 'target' / rel_alias).stat().st_ino, staged_inode)

            shutil.rmtree(root / 'target')
            restored = cache.units.cache_restore(root, staged_dir, consume_source=True)
            self.assertTrue(restored['restored'], restored)
            self.assertEqual((root / 'target' / rel_lib).stat().st_ino, staged_inode)
            self.assertEqual((root / 'target' / rel_alias).stat().st_ino, staged_inode)

            # Re-stage and verify cross-device EXDEV cleanly falls back to copy2.
            staged_exdev = base / 'staged-exdev'
            self.assertTrue(cache.units.cache_stage(state, staged_exdev)['save'])
            shutil.rmtree(root / 'target')
            with patch.object(cache.units.os, 'replace', side_effect=OSError(errno.EXDEV, 'Cross-device link')):
                fallback = cache.units.cache_restore(root, staged_exdev, consume_source=True)
            self.assertTrue(fallback['restored'], fallback)
            self.assertEqual((root / 'target' / rel_lib).read_bytes(), b'complete library unit\n' * 100)
            self.assertEqual((root / 'target' / rel_lib).stat().st_ino,
                             (root / 'target' / rel_alias).stat().st_ino)

    def test_parallel_digest_pairs_matches_sequential_and_respects_local_check(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory).resolve()
            pairs = []
            expected = {}
            for index in range(12):
                path = base / f'unit-{index}.bin'
                payload = f'payload-{index}\n'.encode() * (index + 1)
                path.write_bytes(payload)
                pairs.append((f'k-{index}', path))
                expected[f'k-{index}'] = cache.units.digest(path)
            with patch.dict(os.environ, {'OASIS7_LOCAL_CHECK': '0'}):
                self.assertEqual(cache.units._digest_pairs(pairs), expected)
            with patch.dict(os.environ, {'OASIS7_LOCAL_CHECK': '1'}), \
                 patch.object(cache.units, 'ThreadPoolExecutor') as executor:
                self.assertEqual(cache.units._digest_pairs(pairs), expected)
                executor.assert_not_called()

    def test_trusted_main_ordinary_targeted_warmup_records_baseline_units_only_on_main_writer(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve() / 'checkout'
            chain_dir = root / 'crates/oasis7_chain_runtime'
            (chain_dir / 'src').mkdir(parents=True)
            (chain_dir / 'tests').mkdir(parents=True)
            (root / 'Cargo.toml').write_text('[workspace]\nmembers=["crates/oasis7_chain_runtime"]\n')
            (chain_dir / 'Cargo.toml').write_text(
                '[package]\nname="oasis7_chain_runtime"\nversion="0.1.0"\n'
                '[features]\ntest_tier_required = []\n'
            )
            (chain_dir / 'src/lib.rs').write_text('pub fn chain() {}\n')
            (chain_dir / 'tests/incremental_cognition_history_original.rs').write_text('#[test] fn smoke() {}\n')
            deps = root / 'target/debug/deps'
            fp = root / 'target/debug/.fingerprint/oasis7_chain_runtime-fedcba9876543210'
            deps.mkdir(parents=True)
            fp.mkdir(parents=True)
            rlib = deps / 'liboasis7_chain_runtime-fedcba9876543210.rlib'
            rlib.write_bytes(b'narrow-feature-rlib')
            (fp / 'lib-oasis7_chain_runtime').write_bytes(b'fp')
            state = cache.units.cache_begin(root, selection='libraries')
            artifact_line = json.dumps({
                'reason': 'compiler-artifact',
                'package_id': 'path+file:///oasis7_chain_runtime#0.1.0',
                'manifest_path': str(chain_dir / 'Cargo.toml'),
                'target': {'kind': ['lib'], 'name': 'oasis7_chain_runtime', 'src_path': str(chain_dir / 'src/lib.rs')},
                'profile': {'test': False},
                'features': ['test_tier_required'],
                'filenames': [str(rlib)],
                'executable': None,
                'fresh': False,
            }) + '\n'

            class FakeProcess:
                def __init__(self, command, **kwargs):
                    calls.append(command)
                    self.stdout = [artifact_line]

                def __enter__(self):
                    return self

                def __exit__(self, *args):
                    return False

                def wait(self):
                    return 0

            calls = []
            full_variants = [('required', ['test', '-p', 'oasis7_chain_runtime', '-p', 'oasis7_launcher_backend',
                                           '--tests', '--features', 'test_tier_required', '--no-run'], ['test_tier_required'])]
            narrow_variants = [('required', ['test', '-p', 'oasis7_chain_runtime', '--tests',
                                             '--features', 'oasis7_chain_runtime/test_tier_required', '--no-run'],
                                ['oasis7_chain_runtime/test_tier_required'])]
            with patch.object(cache.units, 'ROOT', root), \
                 patch.object(cache.units.subprocess, 'Popen', side_effect=FakeProcess):
                # Candidate / PR lanes never run warmup.
                with patch.dict(os.environ, environment('ordinary', GITHUB_JOB='oasis7-test-build-candidate'), clear=True):
                    cache.units._warm_ordinary_targeted_cache(state, {}, full_variants)
                self.assertEqual(calls, [])
                # Already-narrow single-package variant skips redundant warmup.
                with patch.dict(os.environ, environment('ordinary'), clear=True):
                    cache.units._warm_ordinary_targeted_cache(state, {}, narrow_variants)
                self.assertEqual(calls, [])
                # Trusted main full build runs narrow integration-target warmup and records baseline unit.
                with patch.dict(os.environ, environment('ordinary'), clear=True):
                    cache.units._warm_ordinary_targeted_cache(state, {}, full_variants)
                self.assertEqual(len(calls), 1)
                self.assertIn('--test', calls[0])
                self.assertIn('incremental_cognition_history_original', calls[0])
                warmed_fp = 'debug/.fingerprint/oasis7_chain_runtime-fedcba9876543210'
                self.assertIn(warmed_fp, state.get('ordinary_baseline_units', ()))

                # On test_policy_changed=True, successful warmup replaces expanded test_tier_full baseline units.
                expanded_fp = 'debug/.fingerprint/oasis7_runtime-1111111111111111'
                policy_changed_plan = dict(
                    fast_plan_version=1, execution_profile='main-fast', scope='full',
                    groups=['baseline', 'oasis7_required'], oasis7_required_packages=['oasis7_chain_runtime'],
                    oasis7_required_wasm_packages=[], test_policy_changed=True,
                )
                state['ordinary_baseline_units'] = [expanded_fp]
                with patch.dict(os.environ, environment('ordinary'), clear=True):
                    cache.units._warm_ordinary_targeted_cache(state, {}, full_variants, plan=policy_changed_plan)
                self.assertEqual(state['ordinary_baseline_units'], [warmed_fp])

                # On test_policy_changed=False, warmup appends to existing required baseline units.
                normal_plan = dict(policy_changed_plan, test_policy_changed=False)
                state['ordinary_baseline_units'] = [expanded_fp]
                with patch.dict(os.environ, environment('ordinary'), clear=True):
                    cache.units._warm_ordinary_targeted_cache(state, {}, full_variants, plan=normal_plan)
                self.assertEqual(state['ordinary_baseline_units'], [expanded_fp, warmed_fp])

                # If warmup fails under test_policy_changed=True, prior baseline units are preserved.
                class FailingProcess(FakeProcess):
                    def wait(self):
                        return 1
                state['ordinary_baseline_units'] = [expanded_fp]
                state.pop('error', None)
                with patch.object(cache.units.subprocess, 'Popen', side_effect=FailingProcess), \
                     patch.dict(os.environ, environment('ordinary'), clear=True):
                    cache.units._warm_ordinary_targeted_cache(state, {}, full_variants, plan=policy_changed_plan)
                self.assertEqual(state['ordinary_baseline_units'], [expanded_fp])
                self.assertEqual(state.get('error'), 'ordinary targeted cache warmup failed')


    def test_cache_restore_rolls_back_target_outputs_when_native_mtime_refresh_fails(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory).resolve()
            root, state_path, library = fixture(base)
            state = json.loads(state_path.read_text())
            staged_dir = base / 'staged'
            self.assertTrue(cache.units.cache_stage(state, staged_dir)['save'])
            shutil.rmtree(root / 'target')
            unrelated = root / 'target/debug/keep-unrelated.txt'
            deps_dir = root / 'target/debug/deps'
            deps_dir.mkdir(parents=True, exist_ok=True)
            unrelated.write_text('keep', encoding='utf-8')
            deps_dir.chmod(0o555)
            try:
                rep = cache.units.cache_restore(root, staged_dir)
            finally:
                deps_dir.chmod(0o755)
            self.assertFalse(rep['restored'])
            self.assertFalse(library.exists())
            self.assertFalse((root / 'target/debug/.fingerprint/tiny-1234567890abcdef').exists())
            self.assertTrue(unrelated.is_file())


    def test_drop_vfs_page_cache_advises_regular_files_and_skips_symlinks(self):
        with tempfile.TemporaryDirectory() as td_str:
            root = Path(td_str)
            big = root / 'libdemo.rlib'
            small = root / 'tiny.d'
            link = root / 'link.rlib'
            big.write_bytes(b'x' * (70 * 1024))
            small.write_bytes(b'y' * 128)
            link.symlink_to(big)

            calls = []
            with unittest.mock.patch.object(cache.units.os, 'posix_fadvise',
                                   side_effect=lambda fd, off, length, advice: calls.append((off, length, advice)),
                                   create=True), \
                 unittest.mock.patch.object(cache.units.os, 'POSIX_FADV_DONTNEED', 4, create=True):
                rep = cache.units.drop_vfs_page_cache([root], min_bytes=64 * 1024)
            self.assertTrue(rep['supported'])
            self.assertEqual(rep['files'], 1)
            self.assertEqual(rep['bytes'], 70 * 1024)
            self.assertEqual(calls, [(0, 0, 4)])

            calls.clear()
            with unittest.mock.patch.object(cache.units.os, 'posix_fadvise',
                                   side_effect=lambda fd, off, length, advice: calls.append((off, length, advice)),
                                   create=True), \
                 unittest.mock.patch.object(cache.units.os, 'POSIX_FADV_DONTNEED', 4, create=True):
                rep_small = cache.units.drop_vfs_page_cache([small], min_bytes=0)
            self.assertEqual(rep_small['files'], 1)
            self.assertEqual(rep_small['bytes'], 128)

            with unittest.mock.patch.object(cache.units.os, 'posix_fadvise', None, create=True):
                rep_unsup = cache.units.drop_vfs_page_cache([root])
            self.assertFalse(rep_unsup['supported'])
            self.assertEqual(rep_unsup['files'], 0)

    def test_component_profile_prefixes_cover_rust_cache_matrix_without_unknown_component(self):
        import re
        wcp_spec = importlib.util.spec_from_file_location(
            '_workspace_cache_policy',
            cache.ROOT / 'scripts/governance/ci_gate/workspace_cache_policy.py',
        )
        wcp_mod = importlib.util.module_from_spec(wcp_spec)
        wcp_spec.loader.exec_module(wcp_mod)

        rust_cache_text = (cache.ROOT / '.github/workflows/rust-cache.yml').read_text(encoding='utf-8')
        comp_section = rust_cache_text.split('  rust-image-component-cache:\n', 1)[1].split('\n  web-wasm-cache:\n', 1)[0]
        profiles = dict(re.findall(
            r'-\s+profile:\s+([a-z0-9_-]+)\n(?:\s+[a-z-]+:.*\n)*?\s+namespace:\s+([a-z0-9_-]+)',
            comp_section,
        ))
        self.assertGreaterEqual(len(profiles), 4)
        mapping = wcp_mod.WORKSPACE_CACHE_POLICY['component_profile_prefixes']
        self.assertEqual(set(profiles), set(mapping))
        for prof, ns in profiles.items():
            self.assertTrue(ns.startswith(mapping[prof]), (prof, ns, mapping[prof]))

        # Active viewer component job resolves its real inventory entry instead of 2.5 GiB unknown-component ceiling.
        client = api()
        entries = [entry(1, key='v0-rust-ci-rust-viewer-example', size_in_bytes=678_000_000)]
        client.list_active_runs.return_value = [dict(id=1, head_branch='main', path='.github/workflows/rust-cache.yml')]
        client.request.return_value = dict(total_count=1, jobs=[
            dict(name='rust-image-component-cache (viewer)', status='in_progress'),
        ])
        report = {}
        self.assertEqual(cache.dependency_reserve(client, entries, False, report), 678_000_000)
        self.assertEqual(report['pending_dependency_prefixes'], ['ci-rust-viewer-'])
        self.assertNotIn('unknown-component', report['pending_dependency_prefixes'])

    def test_ordinary_cache_retry_workflow_soft_skips_verified_capacity_rejections_and_fails_closed_on_errors(self):
        import re, sys, textwrap
        retry_wf = (cache.ROOT / '.github/workflows/_reusable-ordinary-cache-retry.yml').read_text(encoding='utf-8')
        self.assertIn("if: steps.retry.outputs.capacity_skipped != 'true'", retry_wf)
        self.assertIn(
            "if: steps.retry.outputs.capacity_skipped != 'true' && steps.observe.outputs.saved_confirmed != 'true'",
            retry_wf,
        )
        match = re.search(r"python3 - \"\$report\" \"\$GITHUB_OUTPUT\" <<'PY'\n(.*?)\n\s+PY", retry_wf, re.S)
        self.assertIsNotNone(match)
        script = textwrap.dedent(match.group(1))

        with tempfile.TemporaryDirectory() as td_str:
            td = Path(td_str)
            rep_file = td / 'report.json'
            out_file = td / 'github_output'

            def run_classifier(payload: dict) -> tuple[int, str, str]:
                rep_file.write_text(json.dumps(payload), encoding='utf-8')
                out_file.write_text('', encoding='utf-8')
                proc = subprocess.run(
                    [sys.executable, '-c', script, str(rep_file), str(out_file)],
                    capture_output=True, text=True,
                )
                return proc.returncode, proc.stdout + proc.stderr, out_file.read_text(encoding='utf-8')

            target_key = key('ordinary')
            # 1) Renewed admission save=True (real writer_policy output) -> exit 0, no capacity_skipped.
            admitted = dict(
                cache.policy.writer_policy([], target_key, 1024, 30_000_000_000),
                save=True, inventory_complete=True,
            )
            rc, out, gh_out = run_classifier(admitted)
            self.assertEqual(rc, 0, out)
            self.assertEqual(gh_out, '')

            # 2) Verified complete-inventory capacity rejections (derived from real oasis7-ci writer_policy!).
            rot_limit = cache.policy.FAMILIES['ordinary']['rotation_bytes']
            real_capacity_cases = [
                cache.policy.writer_policy([], target_key, 2000, 3000, reserved_repository_bytes=2000),
                cache.policy.writer_policy([entry(1, size_in_bytes=2500)], target_key, 1000, 3000),
                cache.policy.writer_policy([entry(1, key=key('ordinary', '1'), size_in_bytes=rot_limit)],
                                           target_key, 1024, 30_000_000_000),
            ]
            seen_reasons = set()
            for wp in real_capacity_cases:
                self.assertFalse(wp['capacity_allowed'], wp)
                seen_reasons.add(wp['reason'])
                rc, out, gh_out = run_classifier(dict(wp, save=False, inventory_complete=True))
                self.assertEqual(rc, 0, out)
                self.assertIn('::warning::Ordinary workspace cache save skipped after maintenance', out)
                self.assertEqual(gh_out.strip(), 'capacity_skipped=true')
            self.assertEqual(
                seen_reasons,
                {'dependency rotation headroom', 'repository cache capacity gap', 'ordinary main family rotation budget'},
            )
            # Also cover 'ordinary workspace headroom' defensive reason.
            rc, out, gh_out = run_classifier({
                'save': False, 'capacity_allowed': False, 'inventory_complete': True,
                'reason': 'ordinary workspace headroom',
            })
            self.assertEqual(rc, 0, out)
            self.assertEqual(gh_out.strip(), 'capacity_skipped=true')

            # 3) Concurrent immutable key (derived from real oasis7-ci writer_policy!) -> exit 0 without capacity_skipped so observe-save confirms it.
            existing_wp = cache.policy.writer_policy([entry(1, key=target_key, size_in_bytes=1024)],
                                                     target_key, 1024, 30_000_000_000)
            self.assertEqual(existing_wp['reason'], 'existing immutable key')
            rc, out, gh_out = run_classifier(dict(existing_wp, save=False, inventory_complete=True))
            self.assertEqual(rc, 0, out)
            self.assertEqual(gh_out, '')

            # 4) Digest mismatch, incomplete inventory, API failure, or oversized upload -> MUST fail closed (exit 1)!
            oversized_wp = cache.policy.writer_policy(
                [], target_key, cache.policy.FAMILIES['ordinary']['max_upload_bytes'] + 1, 30_000_000_000,
            )
            for bad_payload in (
                {'save': False, 'reason': 'retry archive does not match the trusted build output'},
                {'save': False, 'capacity_allowed': False, 'inventory_complete': False, 'reason': 'dependency rotation headroom'},
                {'save': False, 'capacity_allowed': False, 'inventory_complete': True, 'reason': 'cache API GET returned HTTP 500'},
                dict(oversized_wp, save=False, inventory_complete=True),
                {'save': False},
            ):
                rc, out, gh_out = run_classifier(bad_payload)
                self.assertEqual(rc, 1, bad_payload)
                self.assertIn('::error::Ordinary workspace retry failed closed', out)
                self.assertEqual(gh_out, '')


if __name__ == '__main__':
    unittest.main()
