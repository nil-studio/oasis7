#!/usr/bin/env python3
"""Build and bundle regressions split from ci-formal-process.test.py."""
from contextlib import redirect_stdout
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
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


class BuildAndBundles(unittest.TestCase):
    def test_prepare_test_worker_checked_export_and_fail_closed(self):
        from unittest.mock import MagicMock
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            spec = artifacts._WORKER_SPEC
            manifest = root / 'crates' / 'provider' / 'Cargo.toml'
            manifest.parent.mkdir(parents=True)
            manifest.write_text('[package]\nname=' + json.dumps(spec['package']) + '\n')
            executable = root / 'target' / 'worker with space'
            executable.parent.mkdir()
            executable.write_text('#!/bin/sh\nexit 0\n')
            executable.chmod(0o755)
            message = dict(reason='compiler-artifact', manifest_path=str(manifest),
                           target=dict(kind=['bin'], name=spec['bin']), profile=dict(test=False),
                           features=spec['features'], executable=str(executable))
            destination = root / 'worker.env'
            def process(rows, code=0):
                result = MagicMock()
                result.__enter__.return_value = result
                result.stdout = iter(json.dumps(row) for row in rows)
                result.wait.return_value = code
                return result
            with patch.object(artifacts, 'ROOT', root), \
                 patch.object(artifacts, 'native_worker_host', return_value=True), \
                 patch.dict(os.environ, {spec['env']: '/untrusted/worker'}):
                with patch.object(artifacts.subprocess, 'Popen', return_value=process([message])) as cargo:
                    artifacts.prepare_test_worker(destination, spec['feature'])
                    self.assertNotIn(spec['env'], cargo.call_args.kwargs['env'])
                    self.assertEqual(cargo.call_args.args[0], ['cargo', *artifacts.worker_build_variant()[1],
                                     '--locked', '--message-format=json-render-diagnostics'])
                environment = subprocess.check_output(['bash', '-c',
                        'source "$1"; printf "%s" "${' + spec['env'] + '}"', '--', str(destination)], text=True)
                self.assertEqual(environment, str(executable.resolve()))
                owner_manifest = root / 'crates' / artifacts._WORKER_OWNER / 'Cargo.toml'
                owner_manifest.parent.mkdir(parents=True, exist_ok=True)
                for default in (spec['feature'], 'alias'):
                    owner_manifest.write_text('[package]\nname=' + json.dumps(artifacts._WORKER_OWNER)
                        + '\n[features]\ndefault=[' + json.dumps(default) + ']\nalias=['
                        + json.dumps(spec['feature']) + ']\n' + spec['feature'] + '=[]\n')
                    with patch.object(artifacts.subprocess, 'Popen', return_value=process([message])) as cargo:
                        artifacts.prepare_test_worker(destination, 'test_tier_required', default_features=True)
                        cargo.assert_called_once()
                        self.assertIn('export ' + spec['env'], destination.read_text())
                for rows, code, error in (([], 0, ValueError), ([message, message], 0, ValueError),
                                          ([message], 1, RuntimeError)):
                    with patch.object(artifacts.subprocess, 'Popen', return_value=process(rows, code)):
                        with self.assertRaises(error):
                            artifacts.prepare_test_worker(destination, spec['feature'])
                        self.assertFalse(destination.exists())
                executable.unlink()
                with patch.object(artifacts.subprocess, 'Popen', return_value=process([message])):
                    with self.assertRaisesRegex(ValueError, 'missing or unsafe'):
                        artifacts.prepare_test_worker(destination, spec['feature'])
                    self.assertFalse(destination.exists())
                for host, features in ((False, spec['feature']), (True, 'unrelated')):
                    with patch.object(artifacts, 'native_worker_host', return_value=host), \
                         patch.object(artifacts.subprocess, 'Popen') as cargo:
                        artifacts.prepare_test_worker(destination, features)
                        cargo.assert_not_called()
                        self.assertEqual(destination.read_text(), 'unset ' + spec['env'] + '\n')

    def test_worker_declaration_is_required_on_role_use_not_unrelated_helpers(self):
        # The actual bare-selector import is covered by ci-support-profiles.
        # Every worker-aware use must still fail before I/O for absent,
        # ambiguous or malformed declarations, even on a non-worker manifest.
        manifest = dict(target_triple='x86_64-unknown-linux-gnu', binaries={})
        for declarations in ([], artifacts._WORKER_DECLARATIONS * 2):
            with self.subTest(declarations=declarations), patch.object(artifacts, '_WORKER_DECLARATIONS', declarations):
                for operation in (lambda: artifacts.worker_build_variant(),
                                  lambda: artifacts.runtime_worker_harness({}),
                                  lambda: artifacts.validate_runtime_worker(manifest),
                                  lambda: artifacts.load(Path('/must-not-read-worker-fixture'))):
                    with self.assertRaisesRegex(ValueError, 'exactly one declared'):
                        operation()
        for changes in (dict(package='missing-provider'), dict(features=[]),
                        dict(features=['feature', 'feature']), dict(logical='wrong-role'),
                        dict(env='invalid-env'), dict(extra=True)):
            with self.subTest(changes=changes), patch.object(artifacts, '_WORKER_SPEC', artifacts._WORKER_SPEC | changes):
                with self.assertRaisesRegex(ValueError, 'invalid declared'):
                    artifacts.worker_build_variant()

    def test_runtime_worker_role_rejects_missing_or_incorrect_executables(self):
        import copy
        runtime = dict(package='oasis7_runtime', target='oasis7_runtime', target_kind=['lib'],
                       test=True, features=['default', 'wasmtime'])
        worker = dict(package='oasis7_wasm_executor', target='oasis7-wasm-worker', target_kind=['bin'],
                      test=False, features=['wasmtime'], requested_features=['wasmtime'])
        manifest = dict(target_triple='x86_64-unknown-linux-gnu', binaries={'runtime': runtime})
        with self.assertRaisesRegex(ValueError, 'missing Runtime test worker'):
            artifacts.validate_runtime_worker(manifest)
        manifest['binaries'][artifacts._WASM_WORKER_LOGICAL] = worker
        artifacts.validate_runtime_worker(manifest)
        for key, value in [('test', True), ('test', 0), ('features', 'wasmtime'), ('package', 'other'), ('target_kind', ['lib']),
                           ('target', 'other'), ('features', []), ('requested_features', [])]:
            with self.subTest(key=key):
                bad = copy.deepcopy(manifest)
                bad['binaries'][artifacts._WASM_WORKER_LOGICAL][key] = value
                with self.assertRaisesRegex(ValueError, 'invalid Runtime test worker'):
                    artifacts.validate_runtime_worker(bad)
        del manifest['binaries'][artifacts._WASM_WORKER_LOGICAL]
        runtime['features'] = []
        artifacts.validate_runtime_worker(manifest)
        runtime['features'] = ['wasmtime']
        manifest['target_triple'] = 'aarch64-apple-darwin'
        artifacts.validate_runtime_worker(manifest)

    def test_selected_runtime_shard_requires_its_worker_but_unrelated_shards_do_not(self):
        runtime = dict(package='oasis7_runtime', target_kind=['lib'], test=True, features=['wasmtime'])
        manifest = dict(target_triple='aarch64-unknown-linux-gnu', binaries={
            'runtime': runtime, artifacts._WASM_WORKER_LOGICAL: dict(test=False), 'other': dict(test=True)},
            suites={'storage-recovery': [dict(binary='runtime', name='raw_worker', ignored=True)],
                    'lifecycle-cli': [dict(binary='other', name='other', ignored=True)]})
        config = dict(script_dependencies={})
        self.assertEqual(artifacts.dependency_closure(manifest, config, suite='storage-recovery'),
                         {'runtime', artifacts._WASM_WORKER_LOGICAL})
        with patch.object(artifacts, 'selected_entries', return_value=[dict(binary='other')]):
            self.assertEqual(artifacts.dependency_closure(manifest, config, suite='lifecycle-cli'), {'other'})
        del manifest['binaries'][artifacts._WASM_WORKER_LOGICAL]
        with self.assertRaisesRegex(ValueError, 'missing executable dependency'):
            artifacts.dependency_closure(manifest, config, suite='storage-recovery')
        manifest['target_triple'] = 'riscv64gc-unknown-linux-gnu'
        artifacts.validate_runtime_worker(manifest)
        self.assertEqual(artifacts.dependency_closure(manifest, config, suite='storage-recovery'), {'runtime'})

    def test_formal_component_inventory_includes_the_exact_runtime_worker(self):
        root = artifacts.ROOT
        metadata = dict(packages=[
            dict(name='oasis7_runtime', manifest_path=str(root / 'crates/oasis7_runtime/Cargo.toml'),
                 features={'default': ['wasmtime'], 'wasmtime': []},
                 targets=[dict(name='oasis7_runtime', kind=['lib'])]),
            dict(name='oasis7_wasm_executor', manifest_path=str(root / 'crates/oasis7_wasm_executor/Cargo.toml'),
                 features={'wasmtime': []}, targets=[dict(name='oasis7-wasm-worker', kind=['bin'])])])
        with patch.object(artifacts, 'output', return_value=json.dumps(metadata)), \
             patch.object(artifacts, 'native_worker_host', return_value=True), \
             patch.object(artifacts, 'build_variants', return_value=[
                 ('storage-libs', ['test', '-p', 'oasis7_runtime', '--lib'], [])]):
            expected = artifacts.formal_component_targets('storage-libs')
        worker = expected[artifacts._WASM_WORKER_LOGICAL]
        self.assertFalse(worker['test'])
        self.assertEqual(worker['target_kind'], ['bin'])
        self.assertEqual(worker['enabled_features'], ['wasmtime'])
        self.assertEqual(worker['requested_features'], ['wasmtime'])

    def test_runtime_worker_observed_feature_build_and_checked_load_environment(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            messages = []
            for package, target, kind, test in [('oasis7_runtime', 'oasis7_runtime', 'lib', True),
                                                 ('oasis7_wasm_executor', 'oasis7-wasm-worker', 'bin', False)]:
                directory = root / 'crates' / package
                directory.mkdir(parents=True)
                cargo = directory / 'Cargo.toml'
                cargo.write_text('[package]\nname=' + json.dumps(package) + '\n')
                executable = root / 'target/debug' / target
                executable.parent.mkdir(parents=True, exist_ok=True)
                executable.write_text('#!/bin/sh\nexit 0\n')
                executable.chmod(0o755)
                messages.append(dict(reason='compiler-artifact', manifest_path=str(cargo), fresh=False,
                    target=dict(name=target, kind=[kind]), profile=dict(test=test, opt_level='0',
                    debug_assertions=True, overflow_checks=True), features=['wasmtime'], executable=str(executable)))
            class CargoOutput:
                def __init__(self, message):
                    self.stdout = iter([json.dumps(message)])
                def __enter__(self):
                    return self
                def __exit__(self, *args):
                    pass
                def wait(self):
                    return 0
            config = root / 'suites.json'
            config.write_text('{}')
            bundle = root / 'bundle'
            with patch.object(artifacts, 'ROOT', root), patch.object(artifacts, 'CONFIG', config), \
                 patch.object(artifacts, 'native_worker_host', return_value=True), \
                 patch.object(artifacts.sys, 'platform', 'fixture'), \
                 patch.object(artifacts, 'build_variants', return_value=[('required', ['test'], [])]), \
                 patch.object(artifacts.subprocess, 'Popen', side_effect=[CargoOutput(m) for m in messages]) as cargo, \
                 patch.object(artifacts, 'inventory_pairs', return_value={'required-test-oasis7_runtime-lib-oasis7_runtime': (['raw_worker'], [])}), \
                 patch.object(artifacts, 'output', return_value='host: x86_64-unknown-linux-gnu'):
                artifacts.build(bundle, 'ordinary')
            self.assertEqual(cargo.call_count, 2)
            self.assertEqual(cargo.call_args_list[1].args[0], ['cargo', *artifacts.worker_build_variant()[1],
                             '--locked', '--message-format=json-render-diagnostics'])
            manifest = json.loads((bundle / 'manifest.json').read_text())
            artifacts.validate_runtime_worker(manifest)
            worker = manifest['binaries'][artifacts._WASM_WORKER_LOGICAL]
            selected = set(manifest['binaries'])
            with patch.object(artifacts, 'ROOT', root), \
                 patch.object(artifacts, 'validate_artifact_manifest', return_value=selected), \
                 patch.object(artifacts, 'inventory_pairs', side_effect=lambda pairs, **_: {
                     logical: (['raw_worker'], []) for logical, _ in pairs}), \
                 patch.dict(os.environ, {artifacts._WASM_WORKER_ENV: '/untrusted/worker'}):
                _, environment = artifacts.load(bundle, suite='ordinary')
                self.assertEqual(environment[artifacts._WASM_WORKER_ENV], str(bundle / worker['path']))
                with patch.object(artifacts, 'validate_artifact_manifest', return_value=set()):
                    _, environment = artifacts.load(bundle, suite='ordinary')
                    self.assertNotIn(artifacts._WASM_WORKER_ENV, environment)
                (bundle / worker['path']).write_text('corrupt')
                with self.assertRaisesRegex(ValueError, 'corrupt executable'):
                    artifacts.load(bundle, suite='ordinary')

    def test_featureless_projection_and_codec_inventory_keeps_native_lib_targets(self):
        inventory = artifacts._load_scope_config()['ordinary_fast_targets']
        for key, package in (('world-projection-lib', 'oasis7_world_projection'),
                             ('viewer-codec-lib', 'oasis7_viewer_codec')):
            with self.subTest(package=package):
                target = inventory[key]
                self.assertEqual(target['package'], package)
                self.assertEqual(target['target_kind'], 'lib')
                self.assertEqual(target['target_name'], package)
                self.assertFalse(target['default_features'])
                self.assertEqual(target['features'], [])
                self.assertTrue(target['cases'])
                self.assertEqual(artifacts.target_native_arguments(target),
                                 ['-p', package, '--lib', '--no-default-features'])

    def test_ordinary_docker_preflight_checks_daemon_and_default_driver(self):
        responses = {
            ('info', '--format', '{{json .ServerVersion}}'): '"28.0.4"',
            ('version', '--format', '{{.Client.Version}} {{.Server.APIVersion}}'): '28.5.2 1.48',
            ('buildx', 'version'): 'github.com/docker/buildx v0.29.1 test-commit',
            ('context', 'show'): 'default',
            ('buildx', 'inspect'): ('Name:          default\nDriver:        docker\n\nNodes:\n'
                                    'Name:          default\nEndpoint:      default\nStatus:        running\n'),
        }

        def invoke(command, **kwargs):
            self.assertEqual(command[0], 'docker')
            self.assertEqual(kwargs['timeout'], 15)
            self.assertTrue(kwargs['text'])
            for name in ('GH_TOKEN', 'GITHUB_TOKEN', 'ACTIONS_RUNTIME_TOKEN', 'INPUT_GITHUB-TOKEN', 'NODE_OPTIONS'):
                self.assertNotIn(name, kwargs['env'])
            if tuple(command[1:]) not in responses:
                raise subprocess.CalledProcessError(1, command, output='unknown command or flag')
            return responses[tuple(command[1:])]

        with patch.object(artifacts.Path, 'is_socket', return_value=True), \
             patch.dict(os.environ, DOCKER_HOST='', DOCKER_CONTEXT='', BUILDX_BUILDER='',
                        GH_TOKEN='private', GITHUB_TOKEN='private', ACTIONS_RUNTIME_TOKEN='private',
                        NODE_OPTIONS='private', **{'INPUT_GITHUB-TOKEN': 'private'}), \
             patch.object(artifacts.subprocess, 'check_output', side_effect=invoke) as execute:
            self.assertEqual(artifacts.ordinary_docker_preflight(), {
                'client_version': '28.5.2', 'server_version': '28.0.4', 'server_api': '1.48',
                'buildx_version': 'v0.29.1', 'context': 'default', 'builder': 'default', 'driver': 'docker',
                'builder_status': 'running'})
            self.assertEqual(execute.call_count, 5)
            for key, invalid in (
                    (('info', '--format', '{{json .ServerVersion}}'), 'null'),
                    (('version', '--format', '{{.Client.Version}} {{.Server.APIVersion}}'), '28.5.2 invalid-api'),
                    (('buildx', 'version'), 'unknown plugin'),
                    (('context', 'show'), 'remote'),
                    (('buildx', 'inspect'), 'Name: default\nDriver: docker-container\n\nNodes:\nStatus: running'),
                    (('buildx', 'inspect'), 'Name: default\nDriver: docker\nError: private\n\nNodes:\nStatus: running'),
                    (('buildx', 'inspect'), 'Name: default\nDriver: docker\n\nNodes:\nStatus: stopped'),
                    (('buildx', 'inspect'), 'Name: default\nDriver: docker\n\nNodes:\nStatus: running\nError: private')):
                with self.subTest(command=key):
                    original = responses[key]
                    responses[key] = invalid
                    try:
                        with self.assertRaises(ValueError):
                            artifacts.ordinary_docker_preflight()
                    finally:
                        responses[key] = original
            for environment in ({'DOCKER_HOST': 'tcp://remote:2375'},
                                {'DOCKER_CONTEXT': 'remote'}, {'BUILDX_BUILDER': 'remote'}):
                with self.subTest(environment=environment), patch.dict(os.environ, environment):
                    execute.reset_mock()
                    with self.assertRaises(ValueError):
                        artifacts.ordinary_docker_preflight()
                    execute.assert_not_called()
            with patch.object(artifacts.Path, 'is_socket', return_value=False):
                with self.assertRaisesRegex(ValueError, 'runner-provided Docker socket'):
                    artifacts.ordinary_docker_preflight()
            for failure in (subprocess.CalledProcessError(1, ['docker', 'info'], output='private'),
                            subprocess.TimeoutExpired(['docker', 'info'], 15, output='private')):
                with self.subTest(failure=type(failure).__name__), \
                     patch.object(artifacts.subprocess, 'check_output', side_effect=failure):
                    with self.assertRaisesRegex(ValueError, 'daemon info') as rejected:
                        artifacts.ordinary_docker_preflight()
                    self.assertNotIn('private', str(rejected.exception))

    def test_ordinary_image_cli_reports_the_checked_docker_capability(self):
        docker = {'driver': 'docker', 'server_api': '1.48'}
        output = io.StringIO()
        with patch.object(artifacts, 'ordinary_image_preflight', return_value={'same_directory': True}), \
             patch.object(artifacts, 'ordinary_docker_preflight', return_value=docker) as checked, \
             patch.object(sys, 'argv', ['ci-test-artifacts.py', 'ordinary-image-preflight']), \
             patch.multiple(artifacts, ROOT=artifacts.ROOT, CONFIG=artifacts.CONFIG,
                            FORMAL_AUTHORITY=artifacts.FORMAL_AUTHORITY), redirect_stdout(output):
            artifacts.main()
        checked.assert_called_once_with()
        self.assertEqual(json.loads(output.getvalue()), {'same_directory': True, 'docker': docker})

    def test_ordinary_image_cli_refuses_missing_canonical_docker(self):
        with patch.object(artifacts, 'ordinary_image_preflight', return_value={'same_directory': True}), \
             patch.object(artifacts.Path, 'is_socket', return_value=True), \
             patch.object(artifacts.subprocess, 'check_output', side_effect=FileNotFoundError('docker')), \
             patch.dict(os.environ, DOCKER_HOST='', DOCKER_CONTEXT='', BUILDX_BUILDER=''), \
             patch.object(sys, 'argv', ['ci-test-artifacts.py', 'ordinary-image-preflight']), \
             patch.multiple(artifacts, ROOT=artifacts.ROOT, CONFIG=artifacts.CONFIG,
                            FORMAL_AUTHORITY=artifacts.FORMAL_AUTHORITY), redirect_stdout(io.StringIO()):
            with self.assertRaisesRegex(ValueError, 'Docker CLI'):
                artifacts.main()

    def test_ordinary_image_preflight_preserves_canonical_real_directory(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            checkout, other = root / 'checkout', root / 'other'
            checkout.mkdir()
            other.mkdir()
            alias = root / 'symlink'
            alias.symlink_to(checkout, target_is_directory=True)
            original_cwd = Path.cwd()
            try:
                os.chdir(checkout)
                with patch.object(artifacts, 'ROOT', checkout), \
                     patch.object(artifacts, 'ORDINARY_HOST_CHECKOUT', checkout), \
                     patch.object(artifacts.platform, 'freedesktop_os_release',
                                  return_value={'ID': 'ubuntu', 'VERSION_ID': '24.04'}), \
                     patch.dict(os.environ, ImageOS='ubuntu24', ORDINARY_ARTIFACT_CHECKOUT=str(checkout),
                                GITHUB_WORKSPACE=str(checkout),
                                ORDINARY_BUILD_IMAGE='ghcr.io/nil-studio/oasis7/ci-rust-build@sha256:' + 'a' * 64):
                    report = artifacts.ordinary_image_preflight()
                    self.assertTrue(report['same_directory'])
                    self.assertEqual((report['device'], report['inode']),
                                     (checkout.stat().st_dev, checkout.stat().st_ino))
                    for changes in ({'GITHUB_WORKSPACE': str(other)},
                                    {'GITHUB_WORKSPACE': str(alias)}, {'GITHUB_WORKSPACE': ''},
                                    {'ORDINARY_ARTIFACT_CHECKOUT': str(other)},
                                    {'ORDINARY_BUILD_IMAGE': 'rust-build:latest'},
                                    {'ImageOS': ''}, {'ImageOS': 'linux'}):
                        with self.subTest(changes=changes), patch.dict(os.environ, changes), self.assertRaises(ValueError):
                            artifacts.ordinary_image_preflight()
                    self.assertEqual(report['runner_image'], 'ubuntu24')
                    for release in ({'ID': 'debian', 'VERSION_ID': '24.04'},
                                    {'ID': 'ubuntu', 'VERSION_ID': '22.04'}, {}):
                        with patch.object(artifacts.platform, 'freedesktop_os_release', return_value=release), self.assertRaises(ValueError):
                            artifacts.ordinary_image_preflight()
                    with patch.object(artifacts, 'ROOT', other), self.assertRaises(ValueError):
                        artifacts.ordinary_image_preflight()
                    os.chdir(other)
                    with self.assertRaises(ValueError):
                        artifacts.ordinary_image_preflight()
            finally:
                os.chdir(original_cwd)

    def test_ordinary_candidate_isolation_and_cli_forbid_docker_access(self):
        with tempfile.TemporaryDirectory(dir='/tmp') as temporary:
            sock_path = Path(temporary) / 'docker.sock'
            with patch.object(os, 'getuid', return_value=1001), \
                 patch.object(os, 'getgid', return_value=1001), \
                 patch.object(os, 'geteuid', return_value=1001), \
                 patch.object(os, 'getegid', return_value=1001), \
                 patch.object(os, 'getgroups', return_value=[1001]), \
                 patch.dict(os.environ, {'DOCKER_HOST': ''}, clear=False):
                self.assertEqual(
                    artifacts.ordinary_candidate_isolation_preflight(sock_path),
                    {'uid': 1001, 'gid': 1001, 'groups': [1001], 'docker_socket': 'absent'},
                )
                server = artifacts.socket.socket(artifacts.socket.AF_UNIX, artifacts.socket.SOCK_STREAM)
                try:
                    server.bind(str(sock_path))
                    server.listen(1)
                    sock_path.chmod(0o600)
                    with self.assertRaisesRegex(ValueError, 'must not access'):
                        artifacts.ordinary_candidate_isolation_preflight(sock_path)
                    with patch.object(os, 'access', return_value=False):
                        with self.assertRaisesRegex(ValueError, 'must not connect'):
                            artifacts.ordinary_candidate_isolation_preflight(sock_path)
                    if os.geteuid() != 0:
                        sock_path.chmod(0o000)
                        self.assertEqual(
                            artifacts.ordinary_candidate_isolation_preflight(sock_path),
                            {'uid': 1001, 'gid': 1001, 'groups': [1001], 'docker_socket': 'permission_denied'},
                        )
                finally:
                    try:
                        sock_path.chmod(0o600)
                    except OSError:
                        pass
                    server.close()
                for bad_patch in (
                    patch.object(os, 'getuid', return_value=0),
                    patch.object(os, 'getgid', return_value=0),
                    patch.object(os, 'geteuid', return_value=0),
                    patch.object(os, 'getgroups', return_value=[1001, 999]),
                    patch.dict(os.environ, {'DOCKER_HOST': 'unix:///var/run/docker.sock'}, clear=False),
                ):
                    with bad_patch, self.assertRaises(ValueError):
                        artifacts.ordinary_candidate_isolation_preflight(Path(temporary) / 'missing.sock')

            tested = 'a' * 40
            source = 'b' * 40
            base_plan = {
                'fast_plan_version': 1,
                'execution_profile': 'pr-fast',
                'scope': 'full',
                'groups': ['baseline', 'rust_baseline', 'oasis7_required'],
                'oasis7_required_packages': ['oasis7_runtime'],
                'test_policy_changed': False,
                'source_sha': source,
                'tested_sha': tested,
                'architecture': {'version': 1, 'base': 'c' * 40, 'source': source, 'tested': tested},
                'risk_test_inventory_version': 1,
                'ordinary_risk_targets': [{
                    'package': 'oasis7_runtime',
                    'target_kind': 'test',
                    'target_name': 'incremental_full_scales',
                    'default_features': True,
                    'features': ['test_tier_full'],
                    'cases': ['case_a'],
                }],
            }
            self.assertTrue(artifacts.ordinary_candidate_image_eligible(base_plan))
            for ineligible in (
                {**base_plan, 'test_policy_changed': True},
                {**base_plan, 'execution_profile': 'candidate-full'},
                {**base_plan, 'ordinary_full_fast_targets': []},
                {**base_plan, 'ordinary_risk_targets': [{**base_plan['ordinary_risk_targets'][0], 'target_kind': 'lib'}]},
                {**base_plan, 'ordinary_risk_targets': [{**base_plan['ordinary_risk_targets'][0], 'package': 'oasis7_chain_runtime'}]},
            ):
                self.assertFalse(artifacts.ordinary_candidate_image_eligible(ineligible))

            plan_file = Path(temporary) / 'selection.json'
            base_plan['ordinary_execution_contract'] = dict(
                version=1, mode='artifact-v1', supports_universal_v2=False,
                candidate_container_eligible=True, selected_packages=base_plan['oasis7_required_packages'],
                artifact_partitions=[], partitions=['all'], logical_harness_aliases={},
                required_wasm_packages=[], required_host_docker_wasm_fixtures=[],
                delegated_clippy=[], deferred_cases={})
            plan_file.write_text(json.dumps(base_plan))
            digest = hashlib.sha256(plan_file.read_bytes()).hexdigest()
            isolation = {'uid': 1001, 'gid': 1001, 'groups': [1001], 'docker_socket': 'permission_denied'}
            output = io.StringIO()
            with patch.object(artifacts, 'ordinary_image_preflight', return_value={'same_directory': True}), \
                 patch.object(artifacts, 'ordinary_candidate_isolation_preflight', return_value=isolation), \
                 patch.object(artifacts, 'ordinary_docker_preflight', side_effect=AssertionError('must not run docker preflight')), \
                 patch.object(artifacts, 'output', return_value=tested), \
                 patch.dict(os.environ, {'SOURCE_SHA': source}, clear=False), \
                 patch.object(sys, 'argv', [
                     'ci-test-artifacts.py', 'ordinary-image-preflight', '--forbid-docker',
                     '--plan', str(plan_file), '--expected-selection-sha256', digest,
                 ]), \
                 patch.multiple(artifacts, ROOT=artifacts.ROOT, CONFIG=artifacts.CONFIG,
                                FORMAL_AUTHORITY=artifacts.FORMAL_AUTHORITY), redirect_stdout(output):
                artifacts.main()
            self.assertEqual(json.loads(output.getvalue()),
                             {'same_directory': True, 'candidate_isolation': isolation})
            for bad_digest in ('0' * 64, 'not-a-sha256'):
                with patch.object(artifacts, 'ordinary_image_preflight', return_value={'same_directory': True}), \
                     patch.object(sys, 'argv', [
                         'ci-test-artifacts.py', 'ordinary-image-preflight', '--forbid-docker',
                         '--plan', str(plan_file), '--expected-selection-sha256', bad_digest,
                     ]), \
                     patch.multiple(artifacts, ROOT=artifacts.ROOT, CONFIG=artifacts.CONFIG,
                                    FORMAL_AUTHORITY=artifacts.FORMAL_AUTHORITY):
                    with self.assertRaisesRegex(ValueError, 'selection digest mismatch'):
                        artifacts.main()

            bundle_dir = Path(temporary) / 'forbid-bundle'
            with patch.object(artifacts, 'build_variants', return_value=[]), \
                 patch.object(artifacts, 'output', side_effect=lambda cmd: 'host: x86_64-unknown-linux-gnu' if cmd == ['rustc', '-vV'] else tested), \
                 patch.object(artifacts, 'digest', return_value='d' * 64), \
                 patch.object(artifacts, 'formal_configuration', return_value={'suites': {}, 'shell_tests': {}, 'environment_formal_batches': {}}), \
                 patch.object(artifacts.BuiltinTestArtifact, 'required', return_value=True), \
                 patch.object(artifacts.BuiltinTestArtifact, 'build', side_effect=AssertionError('must not invoke Docker WASM build')), \
                 patch.dict(os.environ, {'OASIS7_FORBID_ORDINARY_DOCKER_WASM': '1', 'SOURCE_SHA': tested}, clear=False):
                with self.assertRaisesRegex(ValueError, 'forbids canonical Docker WASM builds'):
                    artifacts.build(bundle_dir, 'ordinary')

    def test_build_timings_include_dependency_freshness_per_variant(self):
        with tempfile.TemporaryDirectory() as temp:
            base = Path(temp)
            root = base / 'checkout'
            root.mkdir()
            config = root / 'suites.json'
            config.write_text('{}')
            def artifact(local, fresh):
                return dict(reason='compiler-artifact', fresh=fresh,
                    manifest_path=str((root if local else base / 'dependency') / 'Cargo.toml'))
            messages = [
                [artifact(True, False), artifact(False, True), artifact(True, True),
                 artifact(False, False), artifact(False, False), dict(reason='build-script-executed')],
                [artifact(False, True), artifact(True, True), dict(reason='build-finished', success=True)],
            ]
            class CargoOutput:
                def __init__(self, entries):
                    self.stdout = iter(json.dumps(entry) + '\n' for entry in entries)
                def __enter__(self):
                    return self
                def __exit__(self, *args):
                    pass
                def wait(self):
                    return 0
            bundle = base / 'bundle'
            with patch.object(artifacts, 'ROOT', root), patch.object(artifacts, 'CONFIG', config), \
                 patch.object(artifacts, 'build_variants', return_value=[('first', ['build'], []), ('second', ['test'], [])]), \
                 patch.object(artifacts.subprocess, 'Popen', side_effect=[CargoOutput(entries) for entries in messages]), \
                 patch.object(artifacts, 'output', return_value='host: fixture'), patch('builtins.print') as printed:
                artifacts.build(bundle, 'ordinary')
            timings = json.loads((bundle / 'manifest.json').read_text())['build_timings']
            observed = [{key: value for key, value in timing.items() if key != 'elapsed_seconds'} for timing in timings]
            self.assertEqual(observed, [
                dict(variant='first', local_units=2, local_fresh=1, local_rebuilt=1,
                     dependency_units=3, dependency_fresh=1, dependency_rebuilt=2),
                dict(variant='second', local_units=1, local_fresh=1, local_rebuilt=0,
                     dependency_units=1, dependency_fresh=1, dependency_rebuilt=0),
            ])
            reported = [json.loads(call.args[0].removeprefix('native_build='))
                        for call in printed.call_args_list if call.args[0].startswith('native_build=')]
            self.assertEqual(reported, timings)

    def test_ordinary_cache_state_selects_libraries_and_other_scopes_keep_all(self):
        with tempfile.TemporaryDirectory() as temp:
            base = Path(temp)
            root = base / 'checkout'
            root.mkdir()
            manifest = root / 'Cargo.toml'
            manifest.write_text('[package]\nname="cache_local"\nversion="0.1.0"\n')
            source = root / 'lib.rs'
            source.write_text('pub fn value() {}\n')
            config = root / 'suites.json'
            config.write_text(json.dumps(dict(suites={}, legacy_ignored_filters={},
                                             environment_formal_batches={}, shell_tests={})))
            variants = ('viewer', 'required', 'required-isolated-oasis7_launcher_backend',
                        'snapshot-tests', 'viewer-snapshot-tests', 'required-full-fast-0')
            messages, fingerprints = [], []
            for index, variant in enumerate(variants):
                unit_hash = f'{index + 1:016x}'
                library = root / 'target/debug/deps' / ('libcache_local-' + unit_hash + '.rlib')
                library.parent.mkdir(parents=True, exist_ok=True)
                library.write_text(variant)
                fingerprint = 'debug/.fingerprint/cache_local-' + unit_hash
                fingerprints.append(fingerprint)
                directory = root / 'target' / fingerprint
                directory.mkdir(parents=True)
                (directory / 'lib-cache_local').write_text(variant)
                messages.append(dict(reason='compiler-artifact', fresh=index == 1,
                    manifest_path=str(manifest), package_id='cache_local', filenames=[str(library)],
                    target=dict(name='cache_local', kind=['lib'], src_path=str(source)), profile=dict(test=False)))

            class CargoOutput:
                def __init__(self, entries):
                    self.stdout = iter(json.dumps(entry) + '\n' for entry in entries)
                def __enter__(self):
                    return self
                def __exit__(self, *args):
                    pass
                def wait(self):
                    return 0

            for scope in ('ordinary', 'formal', 'storage', 'all'):
                commands = [(name, ['test'], []) for name in variants]
                if scope == 'ordinary':
                    commands[1:3] = [('required', ['test', '-p', 'cache_local', '-p',
                                                   'oasis7_launcher_backend', '--tests', '--no-run'], [])]
                with self.subTest(scope=scope), \
                     patch.object(artifacts, 'ROOT', root), patch.object(artifacts, 'CONFIG', config), \
                     patch.object(artifacts, 'build_variants', return_value=commands), \
                     patch.object(artifacts.subprocess, 'Popen', side_effect=[CargoOutput([message])
                         for message in messages[:-1]] + [CargoOutput([dict(messages[0], fresh=True), messages[-1]])]), \
                     patch.object(artifacts, 'output', return_value='host: fixture'), \
                     patch.object(artifacts, 'cache_begin', wraps=artifacts.cache_begin) as begin, \
                     patch('builtins.print'):
                    state_path = base / (scope + '-state.json')
                    artifacts.build(base / scope, scope, state_path)
                    selection = 'libraries' if scope == 'ordinary' else 'all'
                    begin.assert_called_once_with(root, selection=selection)
                    state = json.loads(state_path.read_text())
                    self.assertEqual(state['selection'], selection)
                    self.assertTrue(state['complete'])
                    self.assertEqual(state['directories'], fingerprints)
                    if scope == 'ordinary':
                        self.assertEqual(state['ordinary_baseline_units'],
                                         [fingerprints[0], fingerprints[1], fingerprints[3], fingerprints[4]])
                    else:
                        self.assertNotIn('ordinary_baseline_units', state)

    def test_snapshot_descriptor_does_not_read_the_producer_checkout(self):
        with patch.object(artifacts, 'workspace_package_manifests',
                          side_effect=AssertionError('descriptor read the source checkout')):
            self.assertIn('viewer-snapshot-tests',
                          [name for name, _, _ in artifacts.build_variants('ordinary')])

    def test_selected_snapshot_producer_rejects_unknown_features_before_cargo(self):
        with tempfile.TemporaryDirectory() as temporary, \
                patch.object(artifacts, 'build_variants', return_value=[('viewer-snapshot-tests',
                    ['test', '-p', 'fixture_owner', '--lib', '--features', 'missing', '--no-run'], ['missing'])]), \
                patch.object(artifacts, 'workspace_package_manifests', return_value={
                    'fixture_owner': {'features': {}}}), \
                patch.object(artifacts.subprocess, 'Popen') as cargo:
            with self.assertRaisesRegex(ValueError, 'unknown or invalid support feature'):
                artifacts.build(Path(temporary) / 'bundle', 'ordinary')
            cargo.assert_not_called()

    def test_real_snapshot_alias_cannot_publish_a_consumable_tier_harness(self):
        for tier in ('test_tier_required', 'test_tier_full'):
            with self.subTest(tier=tier), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                (root / 'src').mkdir()
                (root / 'Cargo.toml').write_text('[package]\nname="fixture_owner"\nversion="0.1.0"\n'
                    f'[features]\ndefault=[]\nnative-host=["{tier}"]\n{tier}=[]\n')
                (root / 'src/lib.rs').write_text('#[test] fn snapshot_progress_case() {}')
                for command in (['cargo', 'generate-lockfile'], ['git', 'init', '-q'], ['git', 'add', '.'],
                                ['git', '-c', 'user.name=CI', '-c', 'user.email=ci@example.invalid',
                                 'commit', '-qm', 'fixture']):
                    subprocess.run(command, cwd=root, capture_output=True, check=True)
                variants = [('viewer-snapshot-tests', ['test', '-p', 'fixture_owner', '--lib',
                             '--features', 'native-host', '--no-run'], ['native-host'])]
                with patch.object(artifacts, 'ROOT', root), \
                        patch.object(artifacts, 'build_variants', return_value=variants), \
                        patch.object(artifacts, 'workspace_package_manifests', return_value={
                            'fixture_owner': {'features': {'native-host': [tier], tier: []}}}), \
                        patch.object(artifacts, 'snapshot_regressions', return_value=[
                            ('viewer-snapshot-tests', 'snapshot_progress_')]), \
                        patch.dict(os.environ, SOURCE_SHA=subprocess.check_output(
                            ['git', 'rev-parse', 'HEAD'], cwd=root, text=True).strip()):
                    with self.assertRaisesRegex(ValueError, 'must keep default-only features'):
                        artifacts.build(root / 'rejected', 'ordinary')
                    self.assertFalse((root / 'rejected/manifest.json').exists())
                    # Model an old/corrupt publisher bypassing its profile check;
                    # the current consumer must still reject Cargo's real tier.
                    with patch.object(artifacts, 'validate_profile'):
                        artifacts.build(root / 'donor', 'ordinary')
                    archive = root / 'donor.tar.gz'
                    artifacts.pack(root / 'donor', archive, suite='ordinary')
                    restored = root / 'restored'
                    restored.mkdir()
                    with tarfile.open(archive) as packed:
                        packed.extractall(restored, filter='data')
                    with self.assertRaisesRegex(ValueError, 'must keep default-only features'):
                        artifacts.load(restored, suite='ordinary')

    def test_snapshot_assembly_uses_declared_features_for_any_owner(self):
        owner = 'fixture_owner'
        capability = dict(ordinary_package=True, snapshot_assembly_features=['native-host'])
        with patch.object(artifacts, '_load_scope_capabilities', return_value={owner: capability}), \
             patch.object(artifacts, 'workspace_package_manifests', return_value={owner: {'features': {'native-host': []}}}):
            self.assertEqual(artifacts.snapshot_assembly_features(owner), ['native-host'])
            with self.assertRaises(ValueError):
                artifacts.support_declared_features(owner, ['missing'], [])
            for invalid in (None, 'native-host', ['native-host', 'native-host'],
                            ['test_tier_required'], ['test_tier_full'], ['bad/path']):
                with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                    with patch.object(artifacts, '_load_scope_capabilities', return_value={
                            owner: dict(capability, snapshot_assembly_features=invalid)}):
                        artifacts.snapshot_assembly_features(owner)
        with patch.object(artifacts, '_load_scope_capabilities', return_value={}):
            self.assertEqual(artifacts.snapshot_assembly_features(owner), [])

    def test_formal_builder_does_not_wait_for_ordinary_targets(self):
        formal = artifacts.build_variants('formal')
        ordinary = artifacts.build_variants('ordinary')
        self.assertEqual({v[0] for v in formal}, {'formal-required', 'runtime', 'endpoint', 'distfs-tests'})
        expected_ordinary = {'viewer', 'required', 'viewer-snapshot-tests'}
        if sys.platform == 'linux' and hasattr(artifacts, 'RUNTIME_WORKER_VARIANT'):
            expected_ordinary.add(artifacts.RUNTIME_WORKER_VARIANT)
        self.assertEqual({v[0] for v in ordinary}, expected_ordinary)
        args = next(args for name, args, _ in formal if name == 'formal-required')
        self.assertEqual([args[i + 1] for i, arg in enumerate(args) if arg == '-p'], ['oasis7_chain_runtime'])
        self.assertIn('--bins', args)
        self.assertIn('--lib', args)
        self.assertNotIn('oasis7_viewer_runtime', args)
        self.assertNotIn('oasis7_ops_tools', args)
        self.assertIn('ci_formal_required_features', args[args.index('--features') + 1].split(','))
        for variant, command, features in [*ordinary, *formal[1:], *artifacts.build_variants('all')]:
            self.assertNotIn('ci_formal_required_features', features, variant)
            self.assertFalse(any('ci_formal_required_features' in arg for arg in command), variant)
        for owner, package in [('viewer-snapshot-tests', 'oasis7_legacy_viewer_host')]:
            snapshot = next((args, features) for name, args, features in artifacts.build_variants('all') if name == owner)
            self.assertEqual(snapshot, (['test', '-p', package, '--lib', '--no-run'], []))
        required = next(args for name, args, _ in ordinary if name == 'required')
        required_packages = [required[index + 1] for index, value in enumerate(required) if value == '-p']
        scope_required_packages = json.loads((HERE / 'ci-required-scope.json').read_text(encoding='utf-8'))['oasis7_required_packages']
        self.assertEqual(required_packages, scope_required_packages)
        self.assertCountEqual(required_packages, [
            'oasis7_simulator', 'oasis7_runtime', 'oasis7_runtime_host', 'oasis7_world_state', 'oasis7_world_incremental', 'oasis7_world_projection', 'oasis7_world_service', 'scenario_test_runner', 'oasis7_chain_runtime', 'oasis7_legacy_viewer_host', 'oasis7_executable_image', 'oasis7_client_cli', 'oasis7_protocol_tools', 'oasis7_launcher_backend',
            'oasis7_ops_tools', 'oasis7_provider_local_bridge',
            'oasis7_provider_tools', 'oasis7_viewer_runtime', 'oasis7_viewer_codec', 'oasis7_observability',
            'oasis7_hosted_access',
            'oasis7_wasm_materializer', 'oasis7_game_client', 'oasis7_browser_game_client', 'oasis7_cas', 'oasis7_formal_protocol',
            'oasis7_consensus', 'oasis7_node', 'oasis7_custody_core',
        ])
        self.assertIn('--tests', required)
        shell = (HERE / 'ci-tests.sh').read_text()
        self.assertIn('run_cargo test -p oasis7_legacy_viewer_host --lib snapshot_progress::', shell)
        self.assertIn('run_cargo test -p oasis7_runtime_host --lib snapshot_player_gameplay_execution_state_backfills_from_legacy_fields', shell)

    def test_ordinary_reuses_only_the_required_viewer_library_with_snapshot_cases(self):
        package = 'oasis7_legacy_viewer_host'
        owner = artifacts.artifact_logical_name('required', package, dict(name=package, kind=['lib']), True)
        snapshots = sorted(artifacts.load_ordinary_viewer_snapshot_minimum_cases())
        self.assertGreaterEqual(len(snapshots), 2)
        expected = dict(package=package, target=package, target_kind=['lib'], variant='required',
                        ordinary=True, test=True, default_features=True, features=['test_tier_required'],
                        tests=['viewer::another_case', *snapshots], ignored_tests=[])
        plan = dict(fast_plan_version=1, execution_profile='pr-fast', scope='targeted',
                    groups=['baseline', 'oasis7_required'], oasis7_required_packages=[package],
                    oasis7_required_wasm_packages=[package], test_policy_changed=False,
                    architecture=dict(source='source', tested='tested'))
        viewer = dict(ordinary=False, test=False)
        manifest = dict(scope='ordinary', binaries={'viewer': viewer, owner: expected}, execution_plan=plan)
        self.assertEqual(artifacts.dependency_closure(manifest, {}, suite='ordinary'), {'viewer', owner})
        self.assertEqual(artifacts.ordinary_entries(manifest), [dict(binary=owner, batch=True)])
        for change in (dict(package='other'), dict(target_kind=['bin']), dict(variant='required-risk-0'),
                       dict(test=False), dict(ordinary=False), dict(default_features=False), dict(features=[]),
                       dict(features=['test_tier_required', 'test_tier_full']),
                       dict(ignored_tests=[snapshots[0]]), dict(tests=snapshots[1:])):
            with self.subTest(change=change):
                invalid = dict(manifest, binaries={'viewer': viewer, owner: dict(expected, **change)})
                with self.assertRaisesRegex(ValueError, 'missing matching required Viewer snapshot coverage'):
                    artifacts.dependency_closure(invalid, {}, suite='ordinary')
        legacy_name = 'viewer-snapshot-tests'
        legacy = dict(manifest, binaries={'viewer': viewer, legacy_name: dict(ordinary=False, tests=snapshots, ignored_tests=[])})
        self.assertEqual(artifacts.ordinary_entries(legacy),
                         [dict(binary=legacy_name, filter='snapshot_progress::', count=len(snapshots))])
        for preserved in (dict(manifest, scope='all'), dict(manifest, execution_plan=None)):
            with self.assertRaisesRegex(ValueError, 'missing default-feature snapshot harness'):
                artifacts.dependency_closure(preserved, {}, suite='ordinary')
        for full_profile in ('main-fast', 'pr-fast'):
            full_plan = dict(plan, execution_profile=full_profile, scope='full')
            self.assertTrue(artifacts.reuse_ordinary_viewer_snapshot(full_plan))
            self.assertNotIn('viewer-snapshot-tests', {name for name, _, _ in artifacts.build_variants('ordinary', full_plan)})
            full_manifest = dict(manifest, execution_plan=full_plan)
            self.assertEqual(artifacts.dependency_closure(full_manifest, {}, suite='ordinary'), {'viewer', owner})
            self.assertEqual(artifacts.ordinary_entries(full_manifest), [dict(binary=owner, batch=True)])
        main_fast_full = dict(plan, execution_profile='main-fast', scope='full')
        self.assertFalse(artifacts.reuse_ordinary_viewer_snapshot(dict(main_fast_full, scope='unknown')))
        for preserved_plan in (
            dict(main_fast_full, scope='explicit-full'),
            dict(main_fast_full, execution_profile='periodic-full'),
            dict(main_fast_full, test_policy_changed=True),
        ):
            self.assertFalse(artifacts.reuse_ordinary_viewer_snapshot(preserved_plan))
            self.assertIn('viewer-snapshot-tests', {name for name, _, _ in artifacts.build_variants('ordinary', preserved_plan)})

    def test_ordinary_mixed_build_isolates_launcher_without_dropping_roots_or_features(self):
        launcher = 'oasis7_launcher_backend'
        scenario = 'scenario_test_runner'
        configured = artifacts.load_ordinary_artifact_isolated_packages()
        self.assertEqual(configured, {launcher, scenario})
        with tempfile.TemporaryDirectory() as temp:
            config = Path(temp) / 'scope.json'
            config.write_text(json.dumps(dict(oasis7_required_packages=[launcher])))
            self.assertFalse(artifacts.load_ordinary_artifact_isolated_packages(config))
            for value in ([launcher, launcher], ['not-ordinary'], launcher):
                config.write_text(json.dumps(dict(oasis7_required_packages=[launcher],
                                                  ordinary_artifact_isolated_packages=value)))
                with self.assertRaisesRegex(ValueError, 'invalid ordinary_artifact_isolated_packages'):
                    artifacts.load_ordinary_artifact_isolated_packages(config)
        legacy = artifacts.build_variants('ordinary')
        split = list(artifacts.isolate_ordinary_builds(legacy, configured))
        original = next(args for name, args, _ in legacy if name == 'required')
        expected = list(original)
        for isolated_pkg in (launcher, scenario):
            root_index = expected.index(isolated_pkg) - 1
            expected = expected[:root_index] + expected[root_index + 2:]
        shared = next(args for name, args, _ in split if name == 'required')
        self.assertEqual(shared, expected)
        isolated_launcher = 'required-isolated-oasis7_launcher_backend'
        isolated_scenario = 'required-isolated-scenario_test_runner'
        self.assertIn((isolated_launcher, ['test', '-p', launcher, '--tests', '--features',
                                           'test_tier_required', '--no-run'], ['test_tier_required']), split)
        self.assertIn((isolated_scenario, ['test', '-p', scenario, '--tests', '--no-run'], []), split)
        self.assertEqual([v for v in split if v[0] not in ('required', isolated_launcher, isolated_scenario)],
                         [v for v in legacy if v[0] != 'required'])
        chain = 'oasis7_chain_runtime'
        features = [chain + '/test_tier_required', launcher + '/test_tier_required',
                    chain + '/test_tier_full', launcher + '/test_tier_full']
        mixed = [('required', ['test', '-p', chain, '-p', launcher,
                               '--tests', '--features', ','.join(features), '--no-run'], features)]
        for (name, args, flags), owner in zip(artifacts.isolate_ordinary_builds(mixed, configured),
                                              (chain, launcher), strict=True):
            selected = [flag for flag in features if flag.startswith(owner + '/')]
            self.assertEqual(name, 'required' if owner == chain else isolated_launcher)
            self.assertEqual(flags, selected)
            self.assertEqual(args, ['test', '-p', owner, '--tests', '--features',
                                    ','.join(selected), '--no-run'])
        narrow = [('required-fast-0', ['test', '-p', launcher, '--lib', '--no-run'], []),
                  ('required', ['test', '-p', launcher, '--tests', '--no-run'], [])]
        self.assertEqual(list(artifacts.isolate_ordinary_builds(narrow, configured)), narrow)

    def test_policy_isolation_shadow_preserves_roots_and_explicit_features(self):
        runtime = 'oasis7_runtime'
        service = 'oasis7_world_service'
        client = 'oasis7_client_api'
        roots = [runtime, service, 'oasis7_chain_runtime']
        flags = [runtime + '/test_tier_required', service + '/test_tier_full',
                 service + '/wasmtime', roots[2] + '/test_tier_required']
        args = ['test', *(arg for root in roots for arg in ('-p', root)),
                '--tests', '--features', ','.join(flags), '--no-run']
        variants = [('required', args, flags)]
        plan = dict(scope='targeted', execution_profile='pr-fast', test_policy_changed=True)
        with patch.object(artifacts, '_policy_expanded_packages',
                          return_value=frozenset({client, service})):
            shadow = artifacts.policy_isolation_shadow(variants, plan)
            self.assertFalse(shadow['coverage_proven'])
            self.assertEqual(shadow['policy_owners'], [service])
            ordinary, supplement = shadow['proposed']
            self.assertEqual(ordinary['variant'], 'required')
            self.assertNotIn(service, ordinary['args'])
            self.assertNotIn(service + '/test_tier_full', ordinary['features'])
            self.assertEqual(supplement['variant'], 'required-isolated-' + service)
            self.assertEqual(supplement['features'], flags[1:3])
            self.assertEqual(variants, [('required', args, flags)])
            self.assertIsNone(artifacts.policy_isolation_shadow(variants, plan | {'scope': 'full'}))
            self.assertIsNone(artifacts.policy_isolation_shadow(variants, plan | {'test_policy_changed': False}))
        for unknown in (None, frozenset(), frozenset(roots)):
            with patch.object(artifacts, '_policy_expanded_packages', return_value=unknown):
                self.assertIsNone(artifacts.policy_isolation_shadow(variants, plan))

    def test_policy_isolation_consumes_exact_owner_and_inventory_contract(self):
        runtime, service = 'oasis7_runtime', 'oasis7_world_service'
        flags = [runtime + '/test_tier_required', service + '/test_tier_full']
        variants = [('required', ['test', '-p', runtime, '-p', service,
                                  '--tests', '--features', ','.join(flags), '--no-run'], flags)]
        rows = [
            dict(package=runtime, target_kind='lib', target_name=runtime,
                 features=['test_tier_required'], tests=['fast'], ignored_tests=[]),
            dict(package=service, target_kind='lib', target_name=service,
                 features=['test_tier_full'], tests=['changed'], ignored_tests=[]),
        ]
        plan = dict(fast_plan_version=1, scope='targeted', execution_profile='pr-fast',
                    test_policy_changed=True, ordinary_artifact_delivery_version=2,
                    oasis7_required_packages=[runtime, service],
                    ordinary_policy_isolation=dict(version=1, owners=[service], inventory=rows))
        artifacts_for_plan = [
            dict(variant='required', package=row['package'], target_kind=['lib'],
                 target=row['target_name'], test=True, default_features=True, features=row['features'],
                 tests=row['tests'], ignored_tests=row['ignored_tests'])
            for row in rows
        ]
        with patch.object(artifacts, '_policy_expanded_packages', return_value=frozenset({service})):
            self.assertEqual(artifacts.policy_isolated_roots(variants, plan), {service})
            self.assertEqual(artifacts.policy_isolated_roots(variants, {}), set())
            split = list(artifacts.isolate_ordinary_builds(
                variants, artifacts.policy_isolated_roots(variants, plan)))
            self.assertEqual(split[0][2], [flags[0]])
            self.assertEqual(split[1][2], [flags[1]])
            artifacts.validate_policy_isolation_inventory(plan, artifacts_for_plan)
            for invalid in (
                artifacts_for_plan[:-1],
                artifacts_for_plan + [artifacts_for_plan[0]],
                artifacts_for_plan + [dict(artifacts_for_plan[0], variant='required-fast-0')],
                artifacts_for_plan + [dict(artifacts_for_plan[0], variant='required-risk-0')],
                [dict(artifacts_for_plan[0], default_features=False), artifacts_for_plan[1]],
                [dict(artifacts_for_plan[0], ignored_tests=None), artifacts_for_plan[1]],
                [dict(artifacts_for_plan[0], features=['test_tier_full']), artifacts_for_plan[1]],
                [dict(artifacts_for_plan[0], tests=[]), artifacts_for_plan[1]],
                [dict(artifacts_for_plan[0], ignored_tests=['fast']), artifacts_for_plan[1]],
            ):
                with self.assertRaises(ValueError):
                    artifacts.validate_policy_isolation_inventory(plan, invalid)
            for invalid in (
                plan | {'scope': 'full'},
                plan | {'ordinary_policy_isolation': dict(version=2, owners=[service], inventory=rows)},
                plan | {'ordinary_policy_isolation': dict(version=1, owners=[runtime], inventory=rows)},
                plan | {'ordinary_policy_isolation': dict(version=1, owners=[service], inventory=rows[:1])},
            ):
                with self.assertRaises(ValueError):
                    artifacts.policy_isolated_roots(variants, invalid)

    def test_policy_isolation_risk_variants_are_exact_declared_supplements(self):
        runtime, service = 'oasis7_runtime', 'oasis7_world_service'
        rows = [
            dict(package=runtime, target_kind='lib', target_name=runtime,
                 features=[], tests=['fast'], ignored_tests=[]),
            dict(package=service, target_kind='lib', target_name=service,
                 features=['test_tier_full'], tests=['owner'], ignored_tests=[]),
        ]
        plan = dict(fast_plan_version=1, scope='targeted', execution_profile='pr-fast',
                    test_policy_changed=True, ordinary_artifact_delivery_version=2,
                    oasis7_required_packages=[runtime, service], risk_test_inventory_version=1,
                    ordinary_policy_isolation=dict(version=1, owners=[service], inventory=rows))
        required = [dict(variant='required', package=row['package'], target_kind=['lib'],
                         target=row['target_name'], test=True, default_features=True,
                         features=row['features'], tests=row['tests'], ignored_tests=[])
                    for row in rows]
        target = dict(package=runtime, target_kind='test', target_name='scale',
                      features=['test_tier_full'], default_features=True, cases=['recovery'])
        risk = dict(variant='required-risk-0', package=runtime, target_kind=['test'], target='scale',
                    test=True, default_features=True, requested_features=['test_tier_full'],
                    features=['test_tier_full'], tests=['recovery'], ignored_tests=[])
        with patch.object(artifacts, 'ordinary_risk_supplements', return_value=[target]):
            artifacts.validate_policy_isolation_inventory(plan, [*required, risk])
            for invalid in (required, [*required, risk, risk],
                            [*required, dict(risk, variant='required-risk-1')],
                            [*required, dict(risk, target='unrelated_full')],
                            [*required, dict(risk, ignored_tests=['recovery'])]):
                with self.assertRaises(ValueError):
                    artifacts.validate_policy_isolation_inventory(plan, invalid)
        with patch.object(artifacts, 'ordinary_risk_supplements', return_value=[]):
            artifacts.validate_policy_isolation_inventory(plan, required)
            with self.assertRaisesRegex(ValueError, 'unexpected policy isolation artifact variant'):
                artifacts.validate_policy_isolation_inventory(plan, [*required, risk])

    def test_formal_alias_requires_owning_package_and_exact_target_kind(self):
        classify = artifacts.artifact_logical_name
        for variant in ('required', 'formal-required'):
            with self.subTest(variant=variant):
                self.assertEqual(classify(variant, 'oasis7_chain_runtime',
                    dict(name='oasis7_chain_runtime', kind=['lib']), True), 'runtime-tests')
                self.assertEqual(classify(variant, 'oasis7',
                    dict(name='oasis7', kind=['lib']), True), 'oasis7-lib-tests')
                for package, kind, name in [('oasis7_chain_runtime', 'bin', 'oasis7_chain_runtime'),
                                            ('other_package', 'bin', 'oasis7_chain_runtime'),
                                            ('oasis7', 'bin', 'oasis7')]:
                    logical = classify(variant, package, dict(name=name, kind=[kind]), True)
                    self.assertNotIn(logical, ('runtime-tests', 'oasis7-lib-tests'))
                    self.assertIn(package + '-' + kind + '-', logical)
                self.assertTrue(classify(variant, 'oasis7_chain_runtime',
                    dict(name='oasis7_chain_runtime', kind=['bin']), False).startswith('required-executable-'))

    def test_chain_library_and_binary_harnesses_keep_distinct_suite_owners(self):
        # Cargo emits both executable harnesses with target.name == package name.
        # Exercise the producer JSON path without compiling a Cargo workspace.
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            package = root / 'crates/oasis7_chain_runtime'
            package.mkdir(parents=True)
            manifest_path = package / 'Cargo.toml'
            manifest_path.write_text('[package]\nname = "oasis7_chain_runtime"\n')
            messages = []
            for kind in ('lib', 'bin'):
                executable = root / ('chain-' + kind)
                executable.write_bytes(kind.encode())
                messages.append(dict(reason='compiler-artifact', manifest_path=str(manifest_path),
                    package_id='path+file://' + str(package) + '#0.1.0', fresh=False,
                    target=dict(name='oasis7_chain_runtime', kind=[kind]),
                    profile=dict(test=True, opt_level='0', debug_assertions=True, overflow_checks=True),
                    features=[], executable=str(executable)))
            class CargoOutput:
                def __enter__(self):
                    self.stdout = iter(json.dumps(message) + '\n' for message in messages)
                    return self
                def __exit__(self, *args):
                    pass
                def wait(self):
                    return 0
            config_path = root / 'suites.json'
            config = dict(suites={'runtime-protocol': [dict(binary='runtime-tests', name='formal_case', ignored=True)]},
                          legacy_ignored_filters={'runtime-tests': ['formal_case']},
                          environment_formal_batches={}, shell_tests={})
            config_path.write_text(json.dumps(config))
            def inventory(path, ignored=False, env=None):
                if path.name == 'runtime-tests':
                    return ['formal_case'] if ignored else ['config::contract']
                return []
            for variant, scope in [('required', 'ordinary'), ('formal-required', 'formal')]:
                with self.subTest(variant=variant):
                    bundle = root / variant
                    with patch.object(artifacts, 'ROOT', root), patch.object(artifacts, 'CONFIG', config_path), \
                         patch.object(artifacts, 'build_variants', return_value=[(variant, ['test'], [])]), \
                         patch.object(artifacts.subprocess, 'Popen', return_value=CargoOutput()), \
                         patch.object(artifacts, 'inventory', side_effect=inventory), \
                         patch.object(artifacts, 'output', return_value='host: fixture'), \
                         patch.object(artifacts.sys, 'platform', 'fixture'):
                        artifacts.build(bundle, scope)
                    built = json.loads((bundle / 'manifest.json').read_text())
                    binaries = built['binaries']
                    library = next(name for name, binary in binaries.items() if binary.get('target_kind') == ['lib'])
                    self.assertEqual(library, 'runtime-tests')
                    self.assertEqual(binaries['runtime-tests']['target_kind'], ['lib'])
                    self.assertEqual(binaries[library]['package'], 'oasis7_chain_runtime')
                    self.assertEqual(binaries[library]['ordinary'], scope == 'ordinary')
                    if scope == 'formal':
                        entries = artifacts.selected_entries(built, config, suite='runtime-protocol')
                        self.assertEqual([entry['binary'] for entry in entries], ['runtime-tests'])
                        continue
                    for owner, pattern in artifacts.DEFAULT_SNAPSHOT_REGRESSIONS:
                        binaries[owner] = dict(path=owner, cwd='.', test=True, ordinary=False,
                            tests=[pattern + ('one' if pattern.endswith('::') else '')], ignored_tests=[])
                    self.assertIn(library, artifacts.dependency_closure(built, config, suite='ordinary'))
                    with patch.object(artifacts, 'ROOT', root), patch.object(artifacts, 'load', return_value=(built, {})), \
                         patch('ci_process_runner.run', return_value=dict(passed=True, cleanup_result='clean')) as run_test:
                        artifacts.execute(bundle, 'ordinary', root / 'results.jsonl')
                    library_runs = [call for call in run_test.call_args_list
                                    if call.args[0][0] == str(bundle / binaries[library]['path'])]
                    self.assertEqual(len(library_runs), 1)
                    self.assertEqual(library_runs[0].kwargs['expected_count'], 1)
            messages.append(messages[0])
            with patch.object(artifacts, 'ROOT', root), \
                 patch.object(artifacts, 'build_variants', return_value=[('required', ['test'], [])]), \
                 patch.object(artifacts.subprocess, 'Popen', return_value=CargoOutput()), \
                 patch.object(artifacts.sys, 'platform', 'fixture'):
                with self.assertRaisesRegex(ValueError, 'duplicate executable: runtime-tests'):
                    artifacts.build(root / 'duplicate', 'ordinary')

    def test_closure_contains_child_executables_but_not_other_suites(self):
        config = {'binary_dependencies': {'runtime-tests': ['runtime', 'endpoint'],
                                           'distfs-tests': ['endpoint']}, 'script_dependencies': {}}
        binaries = {name: {'test': name.endswith('tests')} for name in
                    ('runtime-tests', 'runtime', 'endpoint', 'distfs-tests', 'viewer', 'snapshot-tests', 'viewer-snapshot-tests')}
        manifest = {'binaries': binaries, 'suites': {'storage-recovery': [
            {'binary': 'distfs-tests', 'name': 'storage', 'ignored': True}]}}
        self.assertEqual(artifacts.dependency_closure(manifest, config, suite='storage-recovery'),
                         {'distfs-tests', 'endpoint'})
        del binaries['endpoint']
        with self.assertRaises(ValueError):
            artifacts.dependency_closure(manifest, config, suite='storage-recovery')

    def test_low_compression_package_preserves_modes_and_omits_unused_binary(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            bundle = root / 'bundle'
            (bundle / 'bin').mkdir(parents=True)
            (bundle / 'lib').mkdir()
            binaries = {}
            for name in ('viewer', 'snapshot-tests', 'viewer-snapshot-tests', 'required-test-lib-example', 'endpoint'):
                path = bundle / 'bin' / name
                path.write_bytes(b'fixture executable\n' * 2000)
                path.chmod(0o755)
                binaries[name] = dict(path=f'bin/{name}', sha256=artifacts.digest(path),
                    bytes=path.stat().st_size, test=name.endswith('tests') or name.startswith('required-test'),
                    ordinary=name.startswith('required-test'), tests=['one'], ignored_tests=[], libraries=[])
            (bundle / 'manifest.json').write_text(json.dumps(dict(schema_version=2, scope='all',
                binaries=binaries, suites={}, libraries={})))
            config = root / 'suites.json'
            config.write_text(json.dumps({}))
            with patch.object(artifacts, 'CONFIG', config):
                report = artifacts.pack(bundle, root / 'ordinary.tar.gz', suite='ordinary')
            self.assertLess(report['compressed_bytes'], report['raw_bytes'])
            with tarfile.open(root / 'ordinary.tar.gz') as archive:
                names = archive.getnames()
                self.assertNotIn('bin/endpoint', names)
                self.assertIn('bin/viewer', names)
                self.assertEqual(archive.getmember('bin/viewer').mode & 0o777, 0o755)
                manifest = json.load(archive.extractfile('manifest.json'))
                self.assertEqual(manifest['selection'], {'suite': 'ordinary'})
                self.assertNotIn('endpoint', manifest['included_binaries'])
                self.assertTrue({'snapshot-tests', 'viewer-snapshot-tests'} <= set(manifest['included_binaries']))
            for owner in ('viewer-snapshot-tests',):
                incomplete = dict(binaries)
                del incomplete[owner]
                with self.assertRaisesRegex(ValueError, 'missing default-feature snapshot harness: ' + owner):
                    artifacts.dependency_closure(dict(binaries=incomplete), {}, suite='ordinary')

    def test_cache_budget_is_a_skip_decision_not_a_test_failure(self):
        with tempfile.TemporaryDirectory() as temp:
            target = Path(temp)
            (target / 'artifact').write_bytes(b'x' * 101)
            self.assertFalse(artifacts.cache_budget(target, 100)['save'])
            self.assertTrue(artifacts.cache_budget(target, 101)['save'])

    def test_ordinary_build_container_eligible_and_host_docker_partition_pinning(self):
        with tempfile.TemporaryDirectory() as temporary:
            tested = 'a' * 40
            source = 'b' * 40
            owners = ['native-0', 'native-1', 'native-2', 'native-3']
            plan = {
                'fast_plan_version': 1,
                'execution_profile': 'pr-fast',
                'scope': 'targeted',
                'groups': ['baseline', 'rust_baseline', 'oasis7_required'],
                'oasis7_required_packages': ['oasis7_chain_runtime', 'oasis7_runtime'],
                'test_policy_changed': False,
                'source_sha': source,
                'tested_sha': tested,
                'ordinary_artifact_partition_version': 2,
                'ordinary_artifact_delivery_version': 2,
                'ordinary_controls_in_rust_baseline_version': 1,
                'ordinary_clippy_group': 'rust_baseline',
                'ordinary_wasm_group': 'rust_baseline',
                'ordinary_partitions': owners,
                'architecture': {'version': 1, 'base': 'c' * 40, 'source': source, 'tested': tested},
                'ordinary_execution_contract': {
                    'version': 1,
                    'mode': 'artifact-v2',
                    'supports_universal_v2': False,
                    'candidate_container_eligible': False,
                    'build_container_eligible': True,
                    'host_docker_partitions': ['native-0'],
                    'selected_packages': ['oasis7_chain_runtime', 'oasis7_runtime'],
                    'artifact_partitions': owners,
                    'partitions': owners,
                    'logical_harness_aliases': {'oasis7_chain_runtime': 'runtime-tests'},
                    'required_wasm_packages': [],
                    'required_host_docker_wasm_fixtures': ['provider_preview_wasm'],
                    'delegated_clippy': [],
                    'deferred_cases': {},
                },
            }
            self.assertFalse(artifacts.ordinary_candidate_image_eligible(plan))
            self.assertTrue(artifacts.ordinary_build_image_eligible(plan))
            for bad_contract in (
                {'build_container_eligible': 'yes'},
                {'host_docker_partitions': 'native-0'},
                {'host_docker_partitions': ['native-0', 'native-0']},
                {'host_docker_partitions': ['']},
            ):
                bad_plan = {**plan, 'ordinary_execution_contract': {**plan['ordinary_execution_contract'], **bad_contract}}
                with self.subTest(bad_contract=bad_contract), self.assertRaises(ValueError):
                    artifacts.resolve_ordinary_execution_contract(bad_plan)

            plan_file = Path(temporary) / 'selection.json'
            plan_file.write_text(json.dumps(plan))
            digest = hashlib.sha256(plan_file.read_bytes()).hexdigest()
            isolation = {'uid': 1001, 'gid': 1001, 'groups': [1001], 'docker_socket': 'permission_denied'}
            output = io.StringIO()
            with patch.object(artifacts, 'ordinary_image_preflight', return_value={'same_directory': True}), \
                 patch.object(artifacts, 'ordinary_candidate_isolation_preflight', return_value=isolation), \
                 patch.object(artifacts, 'ordinary_docker_preflight', side_effect=AssertionError('must not run docker preflight')), \
                 patch.object(artifacts, 'output', return_value=tested), \
                 patch.dict(os.environ, {'SOURCE_SHA': source}, clear=False), \
                 patch.object(sys, 'argv', [
                     'ci-test-artifacts.py', 'ordinary-image-preflight', '--forbid-docker',
                     '--plan', str(plan_file), '--expected-selection-sha256', digest,
                 ]), \
                 patch.multiple(artifacts, ROOT=artifacts.ROOT, CONFIG=artifacts.CONFIG,
                                FORMAL_AUTHORITY=artifacts.FORMAL_AUTHORITY), redirect_stdout(output):
                artifacts.main()
            self.assertEqual(json.loads(output.getvalue()),
                             {'same_directory': True, 'candidate_isolation': isolation})

            binaries = {
                'runtime-tests': {
                    'package': 'oasis7_chain_runtime',
                    'target': 'oasis7_chain_runtime',
                    'target_kind': ['lib'],
                    'variant': 'required',
                    'ordinary': True,
                    'test': True,
                    'tests': [f'case_{i}' for i in range(16)]
                    + sorted(artifacts.load_ordinary_viewer_snapshot_minimum_cases()),
                    'default_features': True,
                    'features': ['test_tier_required', 'legacy-viewer-host'],
                    'ignored_tests': [],
                },
                'iws-legacy': {
                    'package': 'oasis7_chain_runtime',
                    'target': 'iws_legacy_workload',
                    'target_kind': ['test'],
                    'variant': 'required',
                    'ordinary': True,
                    'test': True,
                    'tests': ['iws_a', 'iws_b'],
                    'ignored_tests': [],
                },
            }
            for idx in range(1, 6):
                binaries[f'extra-{idx}'] = {
                    'package': 'oasis7_runtime',
                    'target': f'extra_test_{idx}',
                    'target_kind': ['test'],
                    'variant': 'required',
                    'ordinary': True,
                    'test': True,
                    'tests': [f't_{idx}_1', f't_{idx}_2', f't_{idx}_3'],
                    'ignored_tests': [],
                }
            manifest = {'scope': 'ordinary', 'binaries': binaries, 'execution_plan': plan}
            by_owner = {
                owner: [entry['binary'] for entry in artifacts.targeted_ordinary_artifact_entries(manifest, owner, plan)]
                for owner in owners
            }
            self.assertIn('iws-legacy', by_owner['native-0'])
            for other in ('native-1', 'native-2', 'native-3'):
                self.assertNotIn('iws-legacy', by_owner[other])

    def test_deferred_host_docker_wasm_fixtures_round_trip_and_fail_closed_guards(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            tested = 'a' * 40
            source = 'b' * 40
            tree_sha = 'c' * 64
            owners = ['native-0', 'native-1', 'native-2', 'native-3']
            plan = {
                'fast_plan_version': 1,
                'execution_profile': 'pr-fast',
                'scope': 'targeted',
                'groups': ['baseline', 'rust_baseline', 'oasis7_required'],
                'oasis7_required_packages': ['oasis7_chain_runtime', 'oasis7_runtime', 'oasis7_viewer_runtime'],
                'test_policy_changed': True,
                'source_sha': source,
                'tested_sha': tested,
                'ordinary_artifact_partition_version': 2,
                'ordinary_artifact_delivery_version': 2,
                'ordinary_universal_sharding_version': 1,
                'ordinary_harness_costs': json.loads((artifacts.ROOT / 'scripts/ci-required-scope.json').read_text())['ordinary_harness_costs'],
                'ordinary_controls_in_rust_baseline_version': 1,
                'ordinary_clippy_group': 'rust_baseline',
                'ordinary_wasm_group': 'rust_baseline',
                'ordinary_partitions': owners,
                'architecture': {'version': 1, 'base': 'd' * 40, 'source': source, 'tested': tested},
                'ordinary_execution_contract': {
                    'version': 1,
                    'mode': 'artifact-v2',
                    'supports_universal_v2': True,
                    'candidate_container_eligible': False,
                    'build_container_eligible': True,
                    'host_docker_partitions': ['native-0'],
                    'selected_packages': ['oasis7_chain_runtime', 'oasis7_runtime', 'oasis7_viewer_runtime'],
                    'artifact_partitions': owners,
                    'partitions': owners,
                    'logical_harness_aliases': {'oasis7_chain_runtime': 'runtime-tests'},
                    'required_wasm_packages': [],
                    'required_host_docker_wasm_fixtures': ['builtin_test_modules', 'provider_preview_wasm'],
                    'deferred_host_docker_wasm_fixtures': ['builtin_test_modules', 'provider_preview_wasm'],
                    'delegated_clippy': [],
                    'deferred_cases': {},
                },
            }
            # Contract validation rejects bad deferred_host_docker_wasm_fixtures shapes.
            for bad_val in ('builtin_test_modules', ['unknown_fx'], ['builtin_test_modules', 'builtin_test_modules']):
                bad_plan = {**plan, 'ordinary_execution_contract': {
                    **plan['ordinary_execution_contract'], 'deferred_host_docker_wasm_fixtures': bad_val,
                }}
                with self.assertRaises(ValueError):
                    artifacts.resolve_ordinary_execution_contract(bad_plan)
            # Deferred fixtures must be a subset of required_host_docker_wasm_fixtures.
            subset_bad = {**plan, 'ordinary_execution_contract': {
                **plan['ordinary_execution_contract'],
                'required_host_docker_wasm_fixtures': ['provider_preview_wasm'],
                'deferred_host_docker_wasm_fixtures': ['builtin_test_modules'],
            }}
            with self.assertRaises(ValueError):
                artifacts.resolve_ordinary_execution_contract(subset_bad)

            # build_ordinary_wasm_fixtures refuses OASIS7_FORBID_ORDINARY_DOCKER_WASM=1.
            with patch.dict(os.environ, {'OASIS7_FORBID_ORDINARY_DOCKER_WASM': '1'}, clear=False):
                with self.assertRaisesRegex(ValueError, 'OASIS7_FORBID_ORDINARY_DOCKER_WASM'):
                    artifacts.build_ordinary_wasm_fixtures(plan, root / 'forbidden.tar.gz')
            # build_ordinary_wasm_fixtures refuses empty deferred list.
            empty_plan = {**plan, 'ordinary_execution_contract': {
                **plan['ordinary_execution_contract'], 'deferred_host_docker_wasm_fixtures': [],
            }}
            with patch.dict(os.environ, {'OASIS7_FORBID_ORDINARY_DOCKER_WASM': '0', 'SOURCE_SHA': source}, clear=False), \
                 patch.object(artifacts, 'output', return_value=tested):
                with self.assertRaisesRegex(ValueError, 'no deferred_host_docker_wasm_fixtures'):
                    artifacts.build_ordinary_wasm_fixtures(empty_plan, root / 'empty.tar.gz')

            # Build standalone wasm fixtures archive using mocked build_wasm_only.
            fx_archive = root / 'ordinary-wasm-fixtures.tar.gz'
            identity = {'tested_sha': tested, 'source_sha': source, 'checkout_tree_sha256': tree_sha}

            def fake_provider_wasm_only(_root, staging, _expected):
                d = staging / artifacts.ProviderArtifact.DIRECTORY
                d.mkdir(parents=True, exist_ok=False)
                out = {}
                for kind, suffix in (('wasm', '.wasm'), ('metadata', '.metadata.json'), ('receipt', '.build-receipt.json')):
                    p = d / (artifacts.ProviderArtifact.MODULE + suffix)
                    p.write_bytes(f'provider-{kind}'.encode())
                    out[kind] = {'path': f'{artifacts.ProviderArtifact.DIRECTORY}/{p.name}', 'sha256': artifacts.digest(p)}
                return identity, out

            def fake_builtin_wasm_only(_root, staging, _expected):
                d = staging / artifacts.BuiltinTestArtifact.DIRECTORY
                d.mkdir(parents=True, exist_ok=False)
                mods = {}
                for mod in artifacts.BuiltinTestArtifact.MODULES:
                    mods[mod] = {}
                    for kind, suffix in (('wasm', '.wasm'), ('metadata', '.metadata.json'), ('receipt', '.build-receipt.json')):
                        p = d / (mod + suffix)
                        p.write_bytes(f'{mod}-{kind}'.encode())
                        mods[mod][kind] = {'path': f'{artifacts.BuiltinTestArtifact.DIRECTORY}/{p.name}', 'sha256': artifacts.digest(p)}
                return identity, mods

            with patch.dict(os.environ, {'OASIS7_FORBID_ORDINARY_DOCKER_WASM': '0', 'SOURCE_SHA': source}, clear=False), \
                 patch.object(artifacts, 'output', return_value=tested), \
                 patch.object(artifacts, 'ordinary_docker_preflight', return_value={'ok': True}), \
                 patch.object(artifacts.ProviderArtifact, 'identity', return_value=identity), \
                 patch.object(artifacts.ProviderArtifact, 'build_wasm_only', side_effect=fake_provider_wasm_only), \
                 patch.object(artifacts.BuiltinTestArtifact, 'build_wasm_only', side_effect=fake_builtin_wasm_only):
                report = artifacts.build_ordinary_wasm_fixtures(plan, fx_archive)
            self.assertEqual(report['fixtures'], ['builtin_test_modules', 'provider_preview_wasm'])
            self.assertTrue(fx_archive.is_file())

            # Create a deferred ordinary bundle (with checkers only, no wasm files).
            bundle = root / 'bundle'
            (bundle / 'bin').mkdir(parents=True)
            (bundle / 'lib').mkdir(parents=True)
            exe_script = '#!/bin/sh\nfor a in "$@"; do\n  if [ "$a" = "--list" ]; then echo "case_0: test"; echo "1 test, 0 benchmarks"; exit 0; fi\ndone\nexit 0\n'
            rt_bin = bundle / 'bin' / 'runtime-tests'
            rt_bin.write_text(exe_script)
            rt_bin.chmod(0o755)
            builtin_bin = bundle / 'bin' / 'oasis7-runtime-lib'
            builtin_bin.write_text(exe_script)
            builtin_bin.chmod(0o755)
            checkers = {}
            for fx, rel_dir in (
                ('provider_preview_wasm', artifacts.ProviderArtifact.DIRECTORY),
                ('builtin_test_modules', artifacts.BuiltinTestArtifact.DIRECTORY),
            ):
                cdir = bundle / rel_dir
                cdir.mkdir(parents=True, exist_ok=True)
                cpath = cdir / 'sync_builtin_wasm_identity'
                cpath.write_text('#!/bin/sh\nexit 0\n')
                cpath.chmod(0o755)
                checkers[fx] = {
                    'files': {'checker': {'path': f'{rel_dir}/sync_builtin_wasm_identity', 'sha256': artifacts.digest(cpath)}},
                    'libraries': [],
                }
            vs_bin = bundle / 'bin' / 'viewer-snapshot-tests'
            for p in (vs_bin, bundle / 'bin' / 'viewer-lib', bundle / 'bin' / 'viewer'):
                p.write_text(exe_script)
                p.chmod(0o755)
            min_cases = sorted(artifacts.load_ordinary_viewer_snapshot_minimum_cases())
            binaries = {
                'runtime-tests': {
                    'package': 'oasis7_chain_runtime', 'target': 'oasis7_chain_runtime',
                    'target_kind': ['lib'], 'variant': 'required', 'ordinary': True, 'test': True,
                    'path': 'bin/runtime-tests', 'sha256': artifacts.digest(rt_bin),
                    'original_executable': str(artifacts.ROOT / 'target/debug/deps/rt'),
                    'default_features': True, 'features': ['test_tier_full', 'legacy-viewer-host'],
                    'tests': [f'case_{i}' for i in range(16)] + min_cases, 'ignored_tests': [],
                    'libraries': [], 'profile': {'opt_level': '0', 'debug_assertions': True, 'overflow_checks': True},
                },
                'oasis7-runtime-lib': {
                    'package': 'oasis7_runtime', 'target': 'oasis7_runtime',
                    'target_kind': ['lib'], 'variant': 'required', 'ordinary': True, 'test': True,
                    'path': 'bin/oasis7-runtime-lib', 'sha256': artifacts.digest(builtin_bin),
                    'original_executable': str(artifacts.ROOT / 'target/debug/deps/rtlib'),
                    'default_features': True, 'features': ['wasmtime', 'test_tier_full'],
                    'tests': ['b_0', 'b_1'], 'ignored_tests': [],
                    'libraries': [], 'profile': {'opt_level': '0', 'debug_assertions': True, 'overflow_checks': True},
                },
                'viewer-snapshot-tests': {
                    'package': 'oasis7_viewer_runtime', 'target': 'oasis7_viewer_runtime',
                    'target_kind': ['lib'], 'variant': 'viewer-snapshot-tests', 'ordinary': False, 'test': True,
                    'path': 'bin/viewer-snapshot-tests', 'sha256': artifacts.digest(vs_bin),
                    'original_executable': str(artifacts.ROOT / 'target/debug/deps/vs'),
                    'default_features': True, 'features': [],
                    'tests': ['snapshot_progress::ok'], 'ignored_tests': [],
                    'libraries': [], 'profile': {'opt_level': '0', 'debug_assertions': True, 'overflow_checks': True},
                },
                'viewer-lib': {
                    'package': 'oasis7_viewer_runtime', 'target': 'oasis7_viewer_runtime',
                    'target_kind': ['lib'], 'variant': 'required', 'ordinary': True, 'test': True,
                    'path': 'bin/viewer-lib', 'sha256': artifacts.digest(vs_bin),
                    'original_executable': str(artifacts.ROOT / 'target/debug/deps/vlib'),
                    'default_features': True, 'features': ['test_tier_required'],
                    'tests': ['v_0'], 'ignored_tests': [],
                    'libraries': [], 'profile': {'opt_level': '0', 'debug_assertions': True, 'overflow_checks': True},
                },
                'viewer': {
                    'package': 'oasis7_viewer_runtime', 'target': 'oasis7-viewer',
                    'target_kind': ['bin'], 'variant': 'viewer', 'ordinary': True, 'test': False,
                    'path': 'bin/viewer', 'sha256': artifacts.digest(vs_bin),
                    'original_executable': str(artifacts.ROOT / 'target/debug/oasis7-viewer'),
                    'default_features': True, 'features': [],
                    'tests': [], 'ignored_tests': [],
                    'libraries': [], 'profile': {'opt_level': '0', 'debug_assertions': True, 'overflow_checks': True},
                },
            }
            manifest = {
                'schema_version': 2,
                'scope': 'ordinary',
                'tested_sha': tested,
                'source_sha': source,
                'producer_run_id': 'local',
                'producer_attempt': '1',
                'checkout': str(artifacts.ROOT),
                'config_sha256': artifacts.digest(artifacts.CONFIG),
                'formal_authority_sha256': artifacts.formal_authority_digest(),
                'rust_toolchain': 'local',
                'runner_image': sys.platform,
                'execution_plan': plan,
                'ordinary_partition': None,
                'selection': {'suite': 'ordinary'},
                'libraries': {},
                'included_binaries': sorted(binaries),
                'binaries': binaries,
                'deferred_host_docker_wasm_fixtures': {
                    'schema_version': 1,
                    'tested_sha': tested,
                    'source_sha': source,
                    'checkout_tree_sha256': tree_sha,
                    'fixtures': ['builtin_test_modules', 'provider_preview_wasm'],
                    'declared_fixtures': ['builtin_test_modules', 'provider_preview_wasm'],
                    'checkers': checkers,
                },
            }
            (bundle / 'manifest.json').write_text(json.dumps(manifest, indent=2) + '\n')

            with patch.dict(
                os.environ,
                {
                    'SOURCE_SHA': source,
                    'RUST_TOOLCHAIN': 'local',
                    'ImageOS': sys.platform,
                    'GITHUB_RUN_ID': 'local',
                    'GITHUB_RUN_ATTEMPT': '1',
                },
                clear=False,
            ), \
                 patch.object(artifacts, 'output', return_value=tested), \
                 patch.object(artifacts.ProviderArtifact, 'tree_digest', return_value=tree_sha):
                # Monolithic pack MUST refuse unmerged deferred_host_docker_wasm_fixtures.
                with self.assertRaisesRegex(ValueError, 'monolithic pack refuses unmerged'):
                    artifacts.pack(bundle, root / 'mono.tar.gz', suite='ordinary', plan=plan)
                # load() MUST refuse unmerged deferred_host_docker_wasm_fixtures.
                with self.assertRaisesRegex(ValueError, 'unmerged deferred_host_docker_wasm_fixtures'):
                    artifacts.load(bundle, suite='ordinary', plan=plan)
                # Split ordinary delivery succeeds and includes checkers in common.tar.gz.
                archives_dir = root / 'archives'
                artifacts.pack_ordinary_delivery(bundle, archives_dir, plan)
                # Unpack WITHOUT --wasm-fixtures-archive MUST fail-closed.
                with self.assertRaisesRegex(ValueError, 'missing --wasm-fixtures-archive'):
                    artifacts.unpack_ordinary_delivery(
                        archives_dir / 'common.tar.gz', archives_dir / 'native-0.tar.gz',
                        root / 'unpacked-fail', plan, 'native-0',
                    )
                self.assertFalse((root / 'unpacked-fail').exists())
                # Unpack WITH --wasm-fixtures-archive merges, runs validate(), and strips deferred marker.
                unpacked = root / 'unpacked-ok'
                with patch.object(artifacts.ProviderArtifact, 'verify_metadata') as mock_pv, \
                     patch.object(artifacts.subprocess, 'run') as mock_sub:
                    artifacts.unpack_ordinary_delivery(
                        archives_dir / 'common.tar.gz', archives_dir / 'native-0.tar.gz',
                        unpacked, plan, 'native-0', wasm_fixtures_archive=fx_archive,
                    )
                self.assertEqual(mock_pv.call_count, 1)
                self.assertEqual(mock_sub.call_count, len(artifacts.BuiltinTestArtifact.MODULES))
                for call in mock_sub.call_args_list:
                    self.assertIn('--verify-builtin-test-artifact', call.args[0])
                merged_manifest = json.loads((unpacked / 'manifest.json').read_text())
                self.assertNotIn('deferred_host_docker_wasm_fixtures', merged_manifest)
                self.assertIn('preview_provider', merged_manifest)
                self.assertIn('builtin_test_resources', merged_manifest)
                # Re-sealed receipts must still pass check_delivery_receipt against merged manifest.json.
                merged_raw = (unpacked / 'manifest.json').read_bytes()
                layout, _ = artifacts.ordinary_delivery_layout(merged_manifest, plan)
                for receipt_name, owner in zip(artifacts.ORDINARY_DELIVERY_RECEIPTS, ('common', 'native-0')):
                    artifacts.check_delivery_receipt(
                        json.loads((unpacked / receipt_name).read_bytes()),
                        merged_raw, owner, layout[owner],
                    )


if __name__ == '__main__':
    unittest.main()
