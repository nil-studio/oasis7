#!/usr/bin/env python3
"""Finite source, privilege, filesystem and byte-stream contracts for package gates."""
import importlib.util
import io
import os
from pathlib import Path
import tempfile
import socket
from types import SimpleNamespace
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parent.parent
spec = importlib.util.spec_from_file_location('package_gate', ROOT / 'scripts/package-release-runtime-container.py')
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)


class PackageRuntime(unittest.TestCase):
    def context(self):
        return dict(GITHUB_REPOSITORY='nil-studio/oasis7', GITHUB_ACTIONS='true',
                    RUNNER_ENVIRONMENT='github-hosted', RUNNER_OS='Linux', RUNNER_ARCH='X64',
                    GITHUB_EVENT_NAME='workflow_dispatch', GITHUB_REF='refs/heads/main',
                    GITHUB_SHA=gate.IMAGE_SOURCE, GITHUB_WORKFLOW_SHA=gate.IMAGE_SOURCE,
                    GITHUB_WORKFLOW_REF='nil-studio/oasis7/.github/workflows/release-packages.yml@refs/heads/main')

    def test_original_context_and_same_source_are_both_required(self):
        env = self.context()
        self.assertTrue(gate.qualified_context(gate.IMAGE_SOURCE, env))
        for key, value in (
                ('GITHUB_REPOSITORY', 'other/repo'), ('GITHUB_ACTIONS', 'false'),
                ('RUNNER_ENVIRONMENT', 'self-hosted'), ('RUNNER_OS', 'Windows'),
                ('RUNNER_ARCH', 'ARM64'), ('GITHUB_EVENT_NAME', 'pull_request'),
                ('GITHUB_REF', 'refs/heads/candidate'), ('GITHUB_SHA', 'a' * 40),
                ('GITHUB_WORKFLOW_SHA', 'a' * 40), ('GITHUB_WORKFLOW_REF', 'other/workflow')):
            with self.subTest(key=key), mock.patch.object(gate, 'compatible') as compatible:
                self.assertFalse(gate.selected(gate.IMAGE_SOURCE, dict(env, **{key: value})))
                compatible.assert_not_called()
        self.assertFalse(gate.qualified_context('a' * 40, env))
        for workflow in ('release', 'mainnet'):
            self.assertTrue(gate.qualified_context(gate.IMAGE_SOURCE, dict(env,
                GITHUB_WORKFLOW_REF=f'nil-studio/oasis7/.github/workflows/{workflow}-packages.yml@refs/heads/main')))
        tag = dict(env, GITHUB_EVENT_NAME='push', GITHUB_REF='refs/tags/v1.2.3',
                   GITHUB_WORKFLOW_REF='nil-studio/oasis7/.github/workflows/release-packages.yml@refs/tags/v1.2.3')
        self.assertTrue(gate.qualified_context(gate.IMAGE_SOURCE, tag))

    def test_published_material_and_declared_tool_changes_refuse_image(self):
        names = (*gate.IMAGE_INPUTS, 'rust-toolchain.toml', 'scripts/ci-tests.sh',
                 'scripts/doc-governance-requirements.txt')
        original = {name: gate.blob(gate.IMAGE_SOURCE, name) for name in names}
        source = 'b' * 40
        def candidate(changed=None, value=None):
            return lambda sha, name: (value if sha == source and name == changed else original[name])
        with mock.patch.object(gate, 'blob', side_effect=candidate()), mock.patch.object(gate, 'git', return_value=b''):
            self.assertTrue(gate.compatible(source))
        for name in gate.IMAGE_INPUTS:
            with self.subTest(name=name), mock.patch.object(gate, 'blob', side_effect=candidate(name, original[name] + b'\n')), \
                    mock.patch.object(gate, 'git', return_value=b''):
                self.assertFalse(gate.compatible(source))
        for name, value in (
                ('rust-toolchain.toml', original['rust-toolchain.toml'].replace(b'1.96.0', b'1.98.0')),
                ('scripts/ci-tests.sh', original['scripts/ci-tests.sh'].replace(b'0.7.5', b'0.8.0')),
                ('scripts/doc-governance-requirements.txt', b'markdown-it-py==3.1.0\n')):
            with self.subTest(name=name), mock.patch.object(gate, 'blob', side_effect=candidate(name, value)), \
                    mock.patch.object(gate, 'git', return_value=b''):
                self.assertFalse(gate.compatible(source))

    def test_regular_git_inputs_reject_symlink_tree_and_submodule(self):
        for mode in ('120000 blob', '040000 tree', '160000 commit'):
            with self.subTest(mode=mode), mock.patch.object(gate, 'git', return_value=(mode + ' ' + 'a' * 40 + '\tinput').encode()) as git:
                with self.assertRaises(ValueError):
                    gate.blob(gate.IMAGE_SOURCE, 'input')
                self.assertEqual(git.call_count, 1)

    def test_unqualified_or_wrong_role_run_cannot_read_root_environment(self):
        with mock.patch.object(gate, 'selected', return_value=False), mock.patch.object(gate, 'environment') as environment:
            with self.assertRaises(ValueError):
                gate.run(gate.IMAGE_SOURCE, 'support')
            environment.assert_not_called()
        with mock.patch.object(gate, 'selected', return_value=True), mock.patch.dict(os.environ, {'GITHUB_JOB': 'plan'}), \
                mock.patch.object(gate, 'environment') as environment:
            with self.assertRaises(ValueError):
                gate.run(gate.IMAGE_SOURCE, 'core')
            environment.assert_not_called()

    def test_ownership_does_not_follow_links_and_allows_original_relative_data(self):
        with tempfile.TemporaryDirectory() as directory:
            parent = Path(directory).resolve()
            root = parent / 'checkout'; root.mkdir()
            (root / 'crates/example').mkdir(parents=True)
            outside = parent / 'outside'; outside.write_bytes(b'outside')
            (root / 'link').symlink_to(outside)
            visited = []
            original = os.fchown
            def record(fd, uid, gid):
                visited.append(os.fstat(fd).st_ino)
                return original(fd, uid, gid)
            with mock.patch.object(gate, 'UID', os.getuid()), mock.patch.object(gate, 'GID', os.getgid()), \
                    mock.patch.object(gate, 'no_nested_mounts'), mock.patch.object(os, 'fchown', side_effect=record):
                gate.restore_business_ownership(root)
            self.assertNotIn(outside.stat().st_ino, visited)
            self.assertEqual(outside.read_bytes(), b'outside')
            (root / 'crates/example/.distfs').mkdir()
            (root / 'crates/example/data').mkdir()
            with self.assertRaises(ValueError):
                gate.exact_directory(root / 'link')

    def test_same_device_nested_mount_is_not_traversed(self):
        path = Path('/fixed/checkout')
        same = '1 0 8:1 / /fixed/checkout rw - ext4 dev rw\n'
        with mock.patch.object(Path, 'read_text', return_value=same):
            gate.no_nested_mounts(path)
        with mock.patch.object(Path, 'read_text', return_value=same + '2 1 8:1 / /fixed/checkout/data rw - ext4 dev rw\n'):
            with self.assertRaisesRegex(ValueError, 'nested mount'):
                gate.no_nested_mounts(path)

    def test_business_environment_keeps_build_flags_but_not_root_controls_or_tokens(self):
        public = dict(CARGO_INCREMENTAL='0', CARGO_PROFILE_DEV_DEBUG='0', CARGO_PROFILE_TEST_DEBUG='0',
                      OASIS7_WASM_BUILD_STD='1', RUSTUP_HOME='/opt/oasis7-rust')
        private = dict(BASH_ENV='/opt/root-control', GHCR_TOKEN='private', GITHUB_ENV='/tmp/env',
                       GITHUB_OUTPUT='/tmp/output', ACTIONS_RUNTIME_TOKEN='private', INPUT_GITHUB_TOKEN='private')
        with mock.patch.dict(os.environ, dict(public, **private), clear=True):
            actual = gate.business_environment(gate.IMAGE_SOURCE)
        for name, value in public.items():
            self.assertEqual(actual[name], value)
        for name in private:
            self.assertNotIn(name, actual)

    def test_execution_preserves_bytes_phase_order_and_privilege_drop(self):
        for role in ('core', 'support'):
            with self.subTest(role=role), tempfile.TemporaryDirectory() as directory:
                root = Path(directory).resolve(); cargo = root / 'cargo'; cargo.mkdir()
                sequence = []; calls = []; owned = False
                def ownership(path):
                    nonlocal owned
                    owned = True
                def frozen_blob(*args):
                    self.assertFalse(owned, 'root source lookup after business owns the checkout')
                    return b'frozen original fixture'
                def load(*args):
                    self.assertFalse(owned)
                    return SimpleNamespace(IMAGE='fixed-parent', run_fixture=lambda *args: (sequence.append('fixture'), print('fixture')))
                payload = b'original\xff\x00bytes\n'
                class Process:
                    def __init__(self, command):
                        self.args = command; self.stdout = io.BytesIO(payload); self.returncode = 0
                    def __enter__(self): return self
                    def __exit__(self, *args): self.stdout.close()
                    def wait(self): return self.returncode
                def popen(command, **kwargs):
                    calls.append((command, kwargs))
                    sequence.append(command[-1])
                    return Process(command)
                stat_original = os.stat
                def status(path, *args, **kwargs):
                    if os.fspath(path) == '/var/run/docker.sock': return SimpleNamespace(st_gid=456)
                    return stat_original(path, *args, **kwargs)
                with mock.patch.object(gate, 'ROOT', root), mock.patch.object(gate, 'CARGO', cargo), \
                        mock.patch.object(gate, 'UID', os.getuid()), mock.patch.object(gate, 'GID', os.getgid()), \
                        mock.patch.object(gate, 'environment', return_value={}), \
                        mock.patch.object(gate, 'restore_business_ownership', side_effect=ownership), \
                        mock.patch.object(gate, 'blob', side_effect=frozen_blob), mock.patch.object(gate, 'load_tool', side_effect=load), \
                        mock.patch.object(gate, 'pull_fixture_image'), mock.patch.object(gate.subprocess, 'Popen', side_effect=popen), mock.patch.object(gate.subprocess, 'run'), \
                        mock.patch.object(os, 'stat', side_effect=status), mock.patch.object(gate.sys, '__stdout__', SimpleNamespace(buffer=io.BytesIO())), \
                        mock.patch.dict(os.environ, {'CARGO_INCREMENTAL': '0', 'GHCR_TOKEN': 'test-secret', 'GITHUB_ACTOR': 'actor'}, clear=True):
                    gate._execute_component(gate.IMAGE_SOURCE, role)
                expected = payload if role == 'core' else payload + b'fixture\n' + payload
                self.assertEqual((root / '.tmp' / ('release_gate_runtime_' + role) / ('ci-tests-full-' + role + '.log')).read_bytes(), expected)
                self.assertEqual(sequence, ['full-core'] if role == 'core' else ['before-cross-uid', 'fixture', 'after-cross-uid'])
                for command, kwargs in calls:
                    self.assertEqual(command[0], '/usr/bin/setpriv')
                    for option in ('--reuid=1001', '--regid=1001', '--bounding-set=-all', '--inh-caps=-all', '--ambient-caps=-all', '--no-new-privs'):
                        self.assertIn(option, command)
                    self.assertIn('--groups=456' if role == 'core' else '--clear-groups', command)
                    self.assertEqual(kwargs['env']['TMPDIR'], str(root / '.tmp' / ('pc-' + role)))
                    self.assertNotIn('text', kwargs)
                    self.assertNotIn('stderr', kwargs)

    def test_registry_credentials_are_private_and_removed_on_failure(self):
        for fail in (False, True):
            with self.subTest(fail=fail), tempfile.TemporaryDirectory() as temporary:
                root=Path(temporary); calls=[]
                def execute(command, **kwargs):
                    config=Path(kwargs['env']['DOCKER_CONFIG'])
                    self.assertTrue(config.is_dir())
                    self.assertEqual(config.stat().st_mode & 0o777, 0o700)
                    self.assertNotIn('GHCR_TOKEN', os.environ)
                    self.assertNotIn('test-secret', repr(command))
                    calls.append((command,kwargs,config))
                    if command[1]=='login':
                        self.assertEqual(kwargs['input'], b'test-secret')
                        (config/'config.json').write_text('private')
                    elif fail:
                        raise RuntimeError('pull failed')
                with mock.patch.object(gate,'CONTROL',root), mock.patch.dict(os.environ,{'GHCR_TOKEN':'test-secret','GITHUB_ACTOR':'actor'},clear=True), mock.patch.object(gate.subprocess,'run',side_effect=execute):
                    if fail:
                        with self.assertRaises(RuntimeError): gate.pull_fixture_image('fixed-image')
                    else: gate.pull_fixture_image('fixed-image')
                    self.assertNotIn('GHCR_TOKEN',os.environ)
                self.assertEqual(len(calls),2)
                self.assertFalse(calls[0][2].exists())

    def test_native_temporary_hardlinks_preserve_inode(self):
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory); (root/'native-temp').mkdir()
            source=root/'source'; source.write_bytes(b'original')
            with tempfile.TemporaryDirectory(dir=root/'native-temp') as nested:
                target=Path(nested)/'link'
                os.link(source,target)
                self.assertTrue(source.samefile(target))
                self.assertEqual(source.stat().st_nlink,2)

    def test_production_temp_prefix_keeps_original_unix_socket_shape_short(self):
        prefix=str(gate.ROOT / '.tmp' / 'pc-support')
        full=prefix+'/o7-service-cli-'+'a'*24+'/service.sock'
        self.assertLess(len(full.encode()),108)
        with tempfile.TemporaryDirectory(dir="/tmp") as directory:
            path=Path(directory)/('x'*(len(prefix)-len(directory)-1))
            path.mkdir()
            nested=path/('o7-service-cli-'+'a'*24); nested.mkdir()
            with socket.socket(socket.AF_UNIX) as server:
                server.bind(str(nested/'service.sock'))

    def test_business_pwd_overrides_runner_alias(self):
        with mock.patch.dict(os.environ, {'PWD':'/__w/oasis7/oasis7'}, clear=True):
            env=gate.business_environment(gate.IMAGE_SOURCE)
        self.assertEqual(env['PWD'],str(gate.ROOT))


if __name__ == '__main__':
    unittest.main()
