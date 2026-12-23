#!/usr/bin/env python3
"""Compare image warming with real readers and execute a tiny Cargo producer."""
from collections import Counter
import importlib.util
import json
import os
import re
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile
import tomllib
import unittest
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location('image_cache', ROOT / 'scripts/ci-image-cache.py')
cache = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cache)


CARGO_VALUE_FLAGS = frozenset({
    '-p', '--package', '--bin', '--test', '--example',
    '--manifest-path', '--target-dir', '--features', '--target',
})


def normalized(command, environment=None):
    command, environment = list(command), dict(environment or {})
    if command[0] == 'env' and 'cargo' in command:
        command.pop(0)
        while command and command[0] != 'cargo':
            item = command.pop(0)
            if item == '-u':
                command.pop(0)
            elif '=' in item:
                name, value = item.split('=', 1)
                environment[name] = value
            else:
                raise AssertionError('unexpected compiler environment: ' + item)
    if command[0] != 'cargo':
        return None
    if '--' in command:
        command = command[:command.index('--')]
    command = [arg for arg in command if arg not in ('--locked', '--no-run')]
    if command[1] == 'clippy':
        command[1] = 'check'
    elif command[1] == 'test':
        # Positional TESTNAME arguments filter runtime execution without changing
        # the compiled unit tuple.
        filtered = command[:2]
        index = 2
        while index < len(command):
            arg = command[index]
            if arg in CARGO_VALUE_FLAGS and index + 1 < len(command):
                filtered.extend((arg, command[index + 1]))
                index += 2
            elif arg.startswith('-'):
                filtered.append(arg)
                index += 1
            else:
                index += 1
        command = filtered
    return tuple(command), tuple(sorted(environment.items()))


def warmed_covers_consumer(warmed_tuple, consumer_tuple):
    if warmed_tuple == consumer_tuple:
        return True
    warmed_cmd, warmed_env = warmed_tuple
    consumer_cmd, consumer_env = consumer_tuple
    if warmed_env != consumer_env:
        return False
    # Warming `cargo test -p <pkg> --lib --bin <name>` compiles the exact same
    # `--lib` test binary reused by a filtered `cargo test -p <pkg> --lib` run.
    if (len(consumer_cmd) >= 2 and consumer_cmd[:2] == ('cargo', 'test')
            and consumer_cmd[-1] == '--lib'
            and len(warmed_cmd) == len(consumer_cmd) + 2
            and warmed_cmd[:len(consumer_cmd)] == consumer_cmd
            and warmed_cmd[len(consumer_cmd)] == '--bin'):
        return True
    return False


class CompileContexts(unittest.TestCase):
    def consumer_commands(self, functions):
        # Run the real driver functions, replacing only the command boundary.
        # This catches changes to target/feature tuples in the actual readers.
        record = ('import json, os, sys; print(json.dumps([sys.argv[1:], '
                  '{k:os.environ[k] for k in ("CC_wasm32_unknown_unknown", '
                  '"AR_wasm32_unknown_unknown", "RUSTUP_TOOLCHAIN", "RUSTFLAGS") if k in os.environ}]))')
        script = '\n'.join((
            'set -euo pipefail',
            'source ' + shlex.quote(str(ROOT / 'scripts/ci-tests.sh')),
            'repo_root=' + shlex.quote(str(ROOT)),
            # The Clippy driver now reads its single-source contract through
            # the actual artifact helper, rather than duplicating static argv.
            'driver_dir=' + shlex.quote(str(ROOT / 'scripts')),
            'ci_python=' + shlex.quote(sys.executable),
            'tier=full',
            'uname() { if [[ "${1:-}" == -s ]]; then echo Linux; else command uname "$@"; fi; }',
            'export OASIS7_WASM_TOOLCHAIN=nightly-2025-12-11',
            'rustc() { printf \"host: x86_64-unknown-linux-gnu\\n\"; }',
            'record() { ' + shlex.quote(sys.executable) + ' -c ' + shlex.quote(record) + ' "$@"; }',
            'run_cargo() { record cargo "$@"; }',
            'run_cargo_clippy() { record cargo clippy "$@"; }',
            'run() { record "$@"; }',
            *functions,
        ))
        env = {key: value for key, value in os.environ.items()
               if key not in ('CC_wasm32_unknown_unknown', 'AR_wasm32_unknown_unknown', 'RUSTUP_TOOLCHAIN', 'RUSTFLAGS')}
        result = subprocess.run(['bash', '-c', script], cwd=ROOT,
            env=env | {'GITHUB_ACTIONS': 'true', 'RUNNER_OS': 'Linux'}, text=True, capture_output=True)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        return Counter(item for line in result.stdout.splitlines()
                       if line.startswith('[') and (item := normalized(*json.loads(line))) is not None)

    def test_snow_target_is_archived_and_restored_with_the_net_cache(self):
        producer = (ROOT / '.github/workflows/rust-cache.yml').read_text().split('  rust-image-component-cache:', 1)[1].split('\n  web-wasm-cache:', 1)[0]
        consumer = re.split(r'^  [a-z][a-z0-9_-]*:', (ROOT / '.github/workflows/rust.yml').read_text().split('\n  net:\n', 1)[1], maxsplit=1, flags=re.M)[0]
        # Both actual jobs compile the standalone workspace into the root
        # target already archived by the unchanged trusted cache layout.
        self.assertIn('          CARGO_TARGET_DIR: ${{ github.workspace }}/target\n', producer)
        self.assertNotIn('CARGO_TARGET_DIR:', consumer.split('    steps:', 1)[0])
        execute = consumer.split('      - name: Execute selected group\n', 1)[1]
        self.assertIn('          CARGO_TARGET_DIR: ${{ github.workspace }}/target\n', execute)
        self.assertNotIn('CARGO_TARGET_DIR:', producer.split('      - name: Warm', 1)[0])
        for block in (producer, consumer):
            self.assertNotRegex(block, re.compile(r'^          (?:workspaces|cache-directories):', re.M))
        self.assertIn('save-if: false', consumer)

    def test_native_node_and_net_warm_every_actual_reader_compile_tuple(self):
        readers = {
            'native': ['run_oasis7_consensus_clippy', 'run_oasis7_consensus_tests',
                       'run_oasis7_distfs_clippy', 'run_oasis7_distfs_tests'],
            'node': ['run_oasis7_node_clippy', 'run_oasis7_node_tests'],
            'net': ['run_oasis7_net_clippy', 'run_oasis7_net_libp2p_clippy',
                    'run_oasis7_net_tests', 'run_oasis7_net_libp2p_tests'],
        }
        for profile, functions in readers.items():
            with self.subTest(profile=profile):
                variants = cache.build_variants(ROOT, profile)
                warmed = [normalized(command, env) for _, command, env in variants]
                self.assertEqual(len(warmed), len(set(warmed)), 'duplicate warming compile tuple')
                consumers = set(self.consumer_commands(functions))
                uncovered = [c for c in consumers if not any(warmed_covers_consumer(w, c) for w in warmed)]
                unused = [w for w in warmed if not any(warmed_covers_consumer(w, c) for c in consumers)]
                self.assertEqual(uncovered, [], f'unwarmed reader compile tuples: {uncovered}')
                self.assertEqual(unused, [], f'unused warming compile tuples: {unused}')
                for _, command, _ in variants:
                    self.assertIn('--locked', command)
                    if command[1] == 'test':
                        self.assertIn('--no-run', command)
                    self.assertNotIn('--', command, 'warming must not contain runtime test arguments')

    def test_net_group_runs_one_native_library_tuple_with_libp2p_defaults(self):
        manifest = ROOT / 'crates/oasis7_net/Cargo.toml'
        with manifest.open('rb') as source:
            defaults = set(tomllib.load(source)['features']['default'])
        self.assertIn('libp2p', defaults)

        commands = self.consumer_commands(['run_group net'])
        native_net = Counter({command: count for command, count in commands.items()
                              if '-p' in command[0] and 'oasis7_net' in command[0]
                              and command[0][1] in ('test', 'check') and '--target' not in command[0]})
        self.assertEqual(native_net, Counter({
            normalized(['cargo', 'test', '-p', 'oasis7_net', '--lib']): 1,
            normalized(['cargo', 'clippy', '-p', 'oasis7_net', '--lib']): 1,
        }))

    def test_support_warms_the_selected_image_profile_compile_tuples(self):
        def image_commands(plan):
            return self.consumer_commands([
                'ci_python=' + shlex.quote(sys.executable),
                'driver_dir=' + shlex.quote(str(ROOT / 'scripts')),
                'support_profiles=' + shlex.quote('plan:' + json.dumps(plan)),
                'support_partition=other',
                'support_execution=image',
                'run_selected_workspace_support',
            ])

        baseline_plan = dict(scope='targeted', groups=['workspace_support'],
                             workspace_support_profile_version=1,
                             workspace_support_profiles=['oasis7_context', 'oasis7_wasm_executor'],
                             workspace_support_partition_version=1, workspace_support_partitions=['other'])
        full_plan = dict(scope='full', groups=['workspace_support'],
                         workspace_support_profile_version=1,
                         workspace_support_profiles=['oasis7_context', 'oasis7_wasm_executor'],
                         workspace_support_partition_version=1, workspace_support_partitions=['other'])
        baseline_commands = image_commands(baseline_plan)
        allowed_commands = image_commands(full_plan)
        # dev_test_worker and check-json-features.py invoke Cargo inside their own helper scripts.
        for helper_cmd in (
            ['cargo', 'test', '-p', 'oasis7_dev_test_worker', '--lib'],
            ['cargo', 'test', '-p', 'oasis7_client_storage', '--example', 'dev_test_worker_material'],
            ['cargo', 'check', '-p', 'oasis7_dev_test_worker', '--target', 'wasm32-unknown-unknown', '--no-deps'],
            ['cargo', 'build', '-p', 'oasis7_dev_test_worker', '--release', '--target', 'wasm32-unknown-unknown'],
            ['cargo', 'test', '--manifest-path', './tools/action_seed_codegen/tests/fixtures/json_features/Cargo.toml',
             '--target-dir', './target', '--lib'],
            ['cargo', 'test', '--manifest-path', './tools/action_seed_codegen/tests/fixtures/json_features/Cargo.toml',
             '--target-dir', './target', '--lib', '--features', 'preserve'],
        ):
            allowed_commands[normalized(helper_cmd)] += 1

        variants = cache.build_variants(ROOT, 'support')
        actual = Counter(normalized(command, env) for _, command, env in variants)
        self.assertTrue(set(baseline_commands) <= set(actual),
                        f'missing baseline support warm tuples: {set(baseline_commands) - set(actual)}')
        self.assertTrue(set(actual) <= set(allowed_commands),
                        f'unexpected support warm tuples: {set(actual) - set(allowed_commands)}')
        self.assertIn(normalized(['cargo', 'test', '-p', 'oasis7_private_fs', '--lib']), actual)
        self.assertEqual(len(actual), len(variants), 'support cache must not duplicate identical compile tuples')
        for _, command, _ in variants:
            self.assertIn('--locked', command)
            if command[1] == 'test':
                self.assertIn('--no-run', command)
            self.assertNotIn('--', command, 'warming must not contain runtime test arguments')

    def test_viewer_warms_exact_software_safe_wasm_release_tuple(self):
        finalize = (ROOT / 'crates/oasis7_viewer/scripts/finalize-software-safe-build.mjs').read_text(encoding='utf-8')
        ci_tests = (ROOT / 'scripts/ci-tests.sh').read_text(encoding='utf-8')
        variants = cache.build_variants(ROOT, 'viewer')
        wasm_expected = (
            'viewer-wasm-release',
            [
                'cargo', 'build', '--locked',
                '--config', 'profile.release.lto="off"',
                '--config', 'profile.release.package.oasis7_browser_game_client.opt-level="s"',
                '--config', 'profile.release.package.pixel_world_bridge.opt-level="s"',
                '-p', 'oasis7_browser_game_client',
                '-p', 'pixel_world_bridge',
                '--target', 'wasm32-unknown-unknown',
                '--release',
            ],
            {},
        )
        allowed_optional = {
            'viewer-orthogonal-client-examples': [
                'cargo', 'build', '--locked',
                '-p', 'oasis7_browser_game_client',
                '--example', 'orthogonal_browser_fixture',
                '--example', 'orthogonal_session_fixture',
            ],
            'viewer-orthogonal-world-example': [
                'cargo', 'build', '--locked',
                '-p', 'oasis7_world_service',
                '--no-default-features',
                '--example', 'orthogonal_browser_blob_fixture',
            ],
        }
        self.assertGreaterEqual(len(variants), 1)
        self.assertEqual(variants[0], wasm_expected)
        seen_names = {variants[0][0]}
        for name, command, env in variants[1:]:
            self.assertNotIn(name, seen_names)
            seen_names.add(name)
            self.assertIn(name, allowed_optional, f'unexpected viewer warm tuple: {name}')
            self.assertEqual(command, allowed_optional[name])
            self.assertEqual(env, {})
            self.assertIn(' '.join(command), ci_tests)
        for token in (
            'profile.release.lto="off"',
            'profile.release.package.oasis7_browser_game_client.opt-level="s"',
            'profile.release.package.pixel_world_bridge.opt-level="s"',
            '"oasis7_browser_game_client"',
            '"pixel_world_bridge"',
            '"wasm32-unknown-unknown"',
            '"--release"',
        ):
            self.assertIn(token, finalize)

    def test_unknown_profile_is_rejected_before_any_command(self):
        for profile in ('', 'all', 'native;echo unsafe', 'Native'):
            with self.subTest(profile=profile), patch.object(cache.subprocess, 'run') as execute:
                with self.assertRaisesRegex(ValueError, 'unknown image cache'):
                    cache.build(ROOT, profile)
                execute.assert_not_called()


class RealCargoWarming(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix='image-cache-contract-')
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        (self.root / 'src').mkdir()
        (self.root / 'Cargo.toml').write_text(
            '[package]\nname="oasis7_node"\nversion="0.1.0"\nedition="2024"\n')
        (self.root / 'src/lib.rs').write_text(
            '#[test]\nfn must_not_execute() { panic!("cache warming executed a test"); }\n')
        self.env = dict(os.environ, CARGO_NET_OFFLINE='true')
        self.env.pop('RUSTC_WRAPPER', None)
        self.command(['cargo', 'generate-lockfile', '--offline'])

    def command(self, args, **kwargs):
        result = subprocess.run(args, cwd=self.root, env=self.env, text=True, capture_output=True, **kwargs)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        return result

    def warm(self, profile):
        # An unusable inherited wrapper must not enter canonical warming.
        return subprocess.run([sys.executable, str(ROOT / 'scripts/ci-image-cache.py'),
                               '--profile', profile, '--repo-root', str(self.root)], cwd=self.root,
            env=self.env | {'RUSTC_WRAPPER': str(self.root / 'must-not-run-wrapper')},
            text=True, capture_output=True)

    def test_real_check_and_test_build_succeed_without_executing_the_test(self):
        result = self.warm('node')
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn('image_cache_complete profile=node variants=2 verification=false', result.stdout)
        self.assertTrue(list((self.root / 'target/debug/deps').glob('oasis7_node-*')))
        self.assertNotIn('running 1 test', result.stdout + result.stderr)

    def test_second_compile_failure_cannot_report_a_complete_cache(self):
        (self.root / 'src/lib.rs').write_text('#[cfg(test)] compile_error!("test build must fail");\n')
        result = self.warm('node')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('image_cache_variant=node-check', result.stdout)
        self.assertIn('image_cache_variant=node-test', result.stdout)
        self.assertIn('test build must fail', result.stderr)
        self.assertNotIn('image_cache_complete', result.stdout)

    def test_tooling_resolves_real_tracked_standalone_metadata_without_compiling(self):
        tools = self.root / 'tools/example'
        (tools / 'src').mkdir(parents=True)
        (tools / 'Cargo.toml').write_text(
            '[package]\nname="example"\nversion="0.1.0"\nedition="2024"\n[workspace]\n')
        (tools / 'src/lib.rs').write_text('compile_error!("metadata must not compile this crate");\n')
        self.command(['cargo', 'generate-lockfile', '--offline', '--manifest-path', str(tools / 'Cargo.toml')])
        (self.root / 'scripts').mkdir()
        (self.root / 'scripts/check-standalone-tool-lockfiles.sh').write_bytes(
            (ROOT / 'scripts/check-standalone-tool-lockfiles.sh').read_bytes())
        self.command(['git', 'init', '-q', '-b', 'main'])
        self.command(['git', 'add', 'tools'])
        result = self.warm('tooling')
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn('manifest-consistent (1 manifests)', result.stdout)
        self.assertIn('image_cache_complete profile=tooling variants=1 verification=false', result.stdout)
        self.assertFalse((self.root / 'target').exists())
        self.assertFalse((tools / 'target').exists())


    def test_cargo_check_variants_do_not_pass_clippy_only_no_deps_flag(self):
        for profile in cache.PROFILES:
            for name, command, _ in cache.build_variants(ROOT, profile):
                if command[:2] == ['cargo', 'check']:
                    self.assertNotIn('--no-deps', command, f'{profile}:{name} passes clippy-only --no-deps to cargo check')


if __name__ == '__main__':
    unittest.main()
