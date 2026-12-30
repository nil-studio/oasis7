#!/usr/bin/env python3
"""Execute the real profile dispatcher with recording Cargo functions."""
import importlib.util
import json
import os
import re
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import tomllib
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DRIVER = (ROOT / 'scripts/ci-tests.sh').read_text()
DRIVER_LIBRARY = '# ci-driver-library: functions-v1' in DRIVER.splitlines()


def support_driver_definitions():
    if DRIVER_LIBRARY:
        return 'source "$driver_dir/ci-tests.sh"\n'
    # Historical drivers have no source interface. Preserve their existing
    # fixture path; a missing dependency remains a failure, never a skipped test.
    worker = re.search(r'^run_worker_wasm_compile_profiles\(\) \{\n.*?^\}', DRIVER, re.M | re.S)
    protocol = DRIVER.split('run_signed_read_protocol_contract_tests() {', 1)[1].split('\n}', 1)[0]
    selected = DRIVER.split('run_selected_workspace_support() {', 1)[1].split(
        '\nrun_rustsec_advisory_check()', 1)[0]
    return ((worker.group() + '\n' if worker else '') + 'run_signed_read_protocol_contract_tests() {'
            + protocol + '\n}\nrun_selected_workspace_support() {' + selected + '\n')


def production_workspace_closure(package, *, wasm):
    """Inspect local normal dependencies, including optional production edges.

    Keep this conservative about features: an optional native client in a portable
    target is still a boundary violation. Dev/build dependencies are not linked
    into the application's production target.
    """
    target_matches = {
        'cfg(not(target_arch = "wasm32"))': not wasm,
        'cfg(target_arch = "wasm32")': wasm,
        'cfg(unix)': not wasm,
        'cfg(target_os = "linux")': not wasm,
        'cfg(any(unix, windows))': not wasm,
        'cfg(windows)': False,
    }
    workspace = tomllib.loads((ROOT / 'Cargo.toml').read_text())['workspace']
    pending = [ROOT / 'crates' / package / 'Cargo.toml']
    seen = set()
    packages = set()
    while pending:
        path = pending.pop().resolve()
        if path in seen:
            continue
        seen.add(path)
        manifest = tomllib.loads(path.read_text())
        packages.add(manifest['package']['name'])
        dependencies = list(manifest.get('dependencies', {}).items())
        for target, table in manifest.get('target', {}).items():
            if not table.get('dependencies'):
                continue
            # New target expressions need an explicit classification; never
            # silently skip an unfamiliar condition that could admit a client.
            if target not in target_matches:
                raise AssertionError(f'Unclassified production target: {path}: {target}')
            if target_matches[target]:
                dependencies.extend(table['dependencies'].items())
        for name, dependency in dependencies:
            dependency_root = path.parent
            if isinstance(dependency, dict) and dependency.get('workspace'):
                dependency = workspace['dependencies'][name]
                dependency_root = ROOT
            if isinstance(dependency, dict):
                packages.add(dependency.get('package', name))
                if 'path' in dependency:
                    pending.append(dependency_root / dependency['path'] / 'Cargo.toml')
            else:
                packages.add(name)
    return packages


class Profiles(unittest.TestCase):
    def test_support_partitions_preserve_complete_profiles_and_reject_missing_owners(self):
        selected = dict(scope='targeted', groups=['workspace_support'],
                        workspace_support_profile_version=1,
                        workspace_support_profiles=['oasis7_proto', 'oasis7_context'],
                        workspace_support_partition_version=1,
                        workspace_support_partitions=['other'])
        other = self.invoke('plan:' + json.dumps(selected), environment={'support_partition': 'other'})
        self.assertEqual(other.returncode, 0, other.stderr)
        self.assertCountEqual(
            [line for line in other.stdout.splitlines() if line.startswith('+ support profile: ')],
            ['+ support profile: oasis7_proto', '+ support profile: oasis7_context'],
        )
        for change in ({'workspace_support_partition_version': True}, {'workspace_support_partitions': ['custody']},
                       {'workspace_support_partitions': ['custody', 'custody']}, {'workspace_support_partitions': ['all']}):
            with self.subTest(change=change):
                result = self.invoke('plan:' + json.dumps(selected | change), environment={'support_partition': 'other'})
                self.assertNotEqual(result.returncode, 0)
                self.assertNotIn('+ support profile: ', result.stdout)
        result = self.invoke('plan:' + json.dumps(selected), fail=True, environment={'support_partition': 'other'})
        self.assertEqual(result.returncode, 17)
        legacy = {key: value for key, value in selected.items() if not key.startswith('workspace_support_partition')}
        result = self.invoke('plan:' + json.dumps(legacy))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.count('+ support profile: '), 2)

    def test_other_support_host_and_image_cover_the_exact_selected_profiles(self):
        plan = dict(scope='targeted', groups=['workspace_support'],
                    workspace_support_profile_version=1,
                    workspace_support_profiles=['oasis7_proto', 'oasis7_context', 'oasis7_game_client', 'oasis7_local_signer'],
                    workspace_support_partition_version=1,
                    workspace_support_partitions=['other'])
        planned = 'plan:' + json.dumps(plan)
        for mode, profiles in [('host', ['oasis7_game_client', 'oasis7_local_signer']),
                               ('image', ['oasis7_context', 'oasis7_proto'])]:
            with self.subTest(mode=mode):
                result = self.invoke(planned, environment={'support_partition': 'other',
                                                          'support_execution': mode})
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual([line for line in result.stdout.splitlines()
                                  if line.startswith('+ support profile: ')], ['+ support profile: ' + profile for profile in profiles])
        for partition, mode in [('all', 'host'), ('custody', 'image'), ('other', 'unknown')]:
            result = self.invoke(planned, environment={'support_partition': partition,
                                                      'support_execution': mode})
            self.assertNotEqual(result.returncode, 0)
            self.assertNotIn('+ support profile: ', result.stdout)
        plan['workspace_support_profiles'] = ['oasis7_proto', 'oasis7_context']
        result = self.invoke('plan:' + json.dumps(plan), environment={'support_partition': 'other',
                                                                     'support_execution': 'host'})
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn('+ support profile: ', result.stdout)

    def test_large_plan_file_cli_keeps_profile_partition_and_failure_checks(self):
        selected = dict(scope='targeted', groups=['workspace_support'],
                        workspace_support_profile_version=1,
                        workspace_support_profiles=['oasis7_context'],
                        workspace_support_partition_version=1,
                        workspace_support_partitions=['other'],
                        workspace_support_execution_contract={
                            'version': 1, 'selected_profiles': ['oasis7_context'],
                            'partitions': {'custody': [], 'other': ['oasis7_context']},
                            'host_profiles': [], 'image_profiles': ['oasis7_context'],
                            'expanded_targets_by_profile': {}, 'complete_features_by_profile': {},
                            'wasm_compile_checks': {},
                        },
                        reasons=["quoted ' \" \\\n$(touch transport-must-not-execute)\nPY\n" * 4000])
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            scripts = root / 'scripts'
            scripts.mkdir()
            for name in (*(['plan-rust-required-scope.py'] if (ROOT / 'scripts/plan-rust-required-scope.py').is_file() else []),
                         'ci-required-scope.json', 'find-python-with-module.sh', 'viewer-dependency-preflight.sh'):
                shutil.copyfile(ROOT / 'scripts' / name, scripts / name)
            if (ROOT / 'scripts/run-ci-authority-python.py').is_file():
                shutil.copyfile(ROOT / 'scripts/run-ci-authority-python.py', scripts / 'run-ci-authority-python.py')
            if (ROOT / 'scripts/ci_engine').is_dir():
                for ef in sorted((ROOT / 'scripts/ci_engine').rglob('*.py')):
                    dst = root / ef.relative_to(ROOT)
                    dst.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(ef, dst)
            # Keep the complete production CLI and dispatcher; record only the
            # expensive Cargo boundary after parsing has selected the real path.
            marker = '  run_group "$group"\n'
            self.assertEqual(DRIVER.count(marker), 1)
            driver = DRIVER.replace(marker, '''  run_cargo() { printf 'cargo %s\\n' "$*"; return "${FIXTURE_CARGO_EXIT:-0}"; }
  run_cargo_clippy() { printf 'clippy %s\\n' "$*"; }
''' + marker)
            (scripts / 'ci-tests.sh').write_text(driver)
            selection = root / 'selection \'"\n.json'
            def invoke(plan, *, exit_code='0', partition='other'):
                selection.write_text(json.dumps(plan), encoding='utf-8')
                self.assertGreater(selection.stat().st_size, 128 * 1024)
                return subprocess.run(['bash', str(scripts / 'ci-tests.sh'), 'required',
                    '--group', 'workspace_support', '--repo-root', str(root),
                    '--support-plan-file', str(selection), '--support-partition', partition],
                    text=True, capture_output=True, cwd=root,
                    env=dict(os.environ, FIXTURE_CARGO_EXIT=exit_code))
            result = invoke(selected)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn('+ support profile completed: oasis7_context', result.stdout)
            self.assertFalse((root / 'transport-must-not-execute').exists())
            self.assertEqual(invoke(selected, exit_code='17').returncode, 17)
            for change in ({'groups': ['baseline']}, {'workspace_support_profile_version': 2},
                           {'workspace_support_profiles': ['unknown']},
                           {'workspace_support_partition_version': True},
                           {'workspace_support_partitions': ['custody']}):
                with self.subTest(change=change):
                    result = invoke(selected | change)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertNotIn('+ support profile: ', result.stdout)
            self.assertNotEqual(invoke(selected, partition='unknown').returncode, 0)
            selection.unlink()
            result = subprocess.run(['bash', str(scripts / 'ci-tests.sh'), 'required',
                '--group', 'workspace_support', '--support-plan-file', str(selection)],
                text=True, capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertNotIn('+ support profile: ', result.stdout)

    def test_unpartitioned_support_plan_runs_all_profiles_and_keeps_validation(self):
        for profiles, partitions in ((['oasis7_context'], ['other']),
                                     (['oasis7_proto', 'oasis7_context'], ['other'])):
            selected = dict(scope='targeted', groups=['workspace_support'],
                            workspace_support_profile_version=1, workspace_support_profiles=profiles,
                            workspace_support_partition_version=1, workspace_support_partitions=partitions)
            for environment in ({}, {'support_partition': 'all'}):
                with self.subTest(profiles=profiles, environment=environment):
                    result = self.invoke('plan:' + json.dumps(selected), environment=environment)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertCountEqual([line for line in result.stdout.splitlines()
                                           if line.startswith('+ support profile: ')],
                                          ['+ support profile: ' + profile for profile in profiles])
                    result = self.invoke('plan:' + json.dumps(selected), fail=True, environment=environment)
                    self.assertEqual(result.returncode, 17, result.stderr)
            for partitions in ([], ['all'], ['custody', 'custody'], ['unknown']):
                result = self.invoke('plan:' + json.dumps(selected | {'workspace_support_partitions': partitions}))
                self.assertNotEqual(result.returncode, 0)
                self.assertNotIn('+ support profile: ', result.stdout)
            result = self.invoke('plan:' + json.dumps(selected), environment={'support_partition': 'unknown'})
            self.assertNotEqual(result.returncode, 0)
            self.assertNotIn('+ support profile: ', result.stdout)

    def test_driver_library_preserves_shell_context_without_running_cli(self):
        script = '''set +e
set +u
set +o pipefail
before_options=$(set +o)
before_directory=$PWD
before_arguments="$*"
source "$1"
[[ $(set +o) == "$before_options" ]] || exit 71
[[ $PWD == "$before_directory" ]] || exit 72
[[ $* == "$before_arguments" ]] || exit 73
[[ -z ${driver_dir+x} && -z ${repo_root+x} && -z ${ci_python+x} && -z ${tier+x} ]] || exit 74
declare -F run_selected_workspace_support >/dev/null || exit 75
declare -F run_worker_wasm_compile_profiles >/dev/null || exit 76
echo 'loaded definitions only'
'''
        with tempfile.TemporaryDirectory() as directory:
            # A definitions-only source must not even discover an interpreter,
            # run preflight, or invoke dirname/cd in the CLI initialization.
            result = subprocess.run([shutil.which('bash'), '-c', script, 'library-test',
                                     str(ROOT / 'scripts/ci-tests.sh'), 'untouched-argument'],
                                    cwd=directory, text=True, capture_output=True,
                                    env=dict(os.environ, PATH=str(Path(directory) / 'missing-bin')))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, 'loaded definitions only\n')

    def test_driver_cli_argument_errors_keep_their_exit_codes(self):
        cases = [((), 2), (('unknown-tier',), 1),
                 (('required', '--unknown-option'), 1),
                 (('required', '--group', 'unknown-group'), 2)]
        for arguments, expected in cases:
            with self.subTest(arguments=arguments):
                result = subprocess.run(['bash', str(ROOT / 'scripts/ci-tests.sh'), *arguments],
                                        text=True, capture_output=True)
                self.assertEqual(result.returncode, expected, result.stdout + result.stderr)

    def test_owner_setup_protocol_inputs_retain_actual_custody_world_coverage(self):
        config = json.loads((ROOT / 'scripts/ci-required-scope.json').read_text())
        self.assertNotIn('oasis7_custody_worker', config['workspace_support_profile_paths'])

    def test_participant_protocol_inputs_retain_actual_custody_world_coverage(self):
        config = json.loads((ROOT / 'scripts/ci-required-scope.json').read_text())
        self.assertNotIn('oasis7_custody_worker', config['workspace_support_profile_paths'])

    def test_native_custody_protocol_inputs_retain_real_platform_coverage(self):
        config = json.loads((ROOT / 'scripts/ci-required-scope.json').read_text())
        self.assertNotIn('oasis7_custody_worker', config['workspace_support_profile_paths'])

    def invoke(self, profiles, fail=False, fail_protocol=False, fail_expanded=False, cwd=None,
               real_cargo=False, real_worker_compile=False, environment=None,
               fail_local_fixture=False):
        script = '''set -euo pipefail
ci_python="$1"; driver_dir="$2"; support_profiles="$3"
'''
        script += support_driver_definitions()
        script += '''
run() { echo "contract $*"; }
run_cargo() {
    echo "cargo $*"
    if [[ "$*" == "test -p oasis7_proto --locked --doc" ]]; then
        echo "running 1 test"
        echo "test result: ok. 1 passed; 0 failed; 0 ignored;"
        echo "running 4 tests"
        echo "test result: ok. 4 passed; 0 failed; 0 ignored;"
    fi
}
run_cargo_clippy() { echo "clippy $*"; }
run_oasis7_workspace_support_crate_tests() { echo full-inventory; }
'''
        if fail_protocol:
            script += 'run() { echo "contract $*"; return 19; }\n'
        if fail_local_fixture:
            script += """run() {
    echo "contract $*"
    if [[ "$1" == sudo || ( "${2:-}" == -I && "$3" == "${OASIS7_WORKSPACE_SUPPORT_FIXTURE_CLIENT:-}" ) ]]; then
        return 41
    fi
}
"""
        if fail:
            script += 'run_cargo() { return 17; }\n'
        if fail_expanded:
            script += 'run_cargo() { echo "cargo $*"; [[ "$*" != *--features* ]] || return 23; }\n'
        if real_cargo:
            script += 'run_cargo() { echo "cargo $*"; env -u RUSTC_WRAPPER cargo "$@"; }\n'
            script += 'run_cargo_clippy() { env -u RUSTC_WRAPPER cargo clippy "$@" -- -D warnings; }\n'
        if real_worker_compile:
            script += 'run() { echo "contract $*"; if [[ "$1" == "$ci_python" && "${2:-}" == - ]]; then "$@"; fi; }\n'
        script += '\nrun_selected_workspace_support\n'
        return subprocess.run(['bash', '-c', script, 'test', sys.executable,
                               str(ROOT / 'scripts'), profiles],
                              text=True, capture_output=True, cwd=cwd, env=environment)

    def test_new_support_tier_executes_before_merge_and_propagates_failure(self):
        plan = dict(fast_plan_version=1, execution_profile='pr-fast', scope='targeted',
                    groups=['workspace_support'], workspace_support_profile_version=1,
                    workspace_support_profiles=['oasis7_agent_harness'], test_policy_changed=True)
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / 'Cargo.toml').write_text('[workspace]\nmembers=["harness"]\n')
            package = root / 'harness'
            package.mkdir()
            (package / 'Cargo.toml').write_text('[package]\nname="oasis7_agent_harness"\n'
                                              '[features]\ntest_tier_required=[]\n'
                                              'test_tier_full=["test_tier_required"]\n')
            for fail in (False, True):
                result = self.invoke('plan:' + json.dumps(plan), fail_expanded=fail, cwd=root)
                self.assertEqual(result.returncode, 23 if fail else 0, result.stderr)
                self.assertIn('cargo test -p oasis7_agent_harness --lib', result.stdout)
                self.assertIn('cargo test -p oasis7_agent_harness --all-targets --features oasis7_agent_harness/test_tier_required,oasis7_agent_harness/test_tier_full', result.stdout)
                self.assertEqual('support profile completed' in result.stdout, not fail)

    @unittest.skipUnless(shutil.which('cargo') and shutil.which('rustc'), 'requires a Rust toolchain')
    def test_changed_support_policy_runs_no_feature_integration_before_completion(self):
        plan = dict(fast_plan_version=1, execution_profile='pr-fast', scope='targeted',
                    groups=['workspace_support'], workspace_support_profile_version=1,
                    workspace_support_profiles=['oasis7_agent_harness'])
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / 'Cargo.toml').write_text('[workspace]\nresolver="2"\nmembers=["harness"]\n')
            member = root / 'harness'
            (member / 'src').mkdir(parents=True)
            (member / 'tests').mkdir()
            (member / 'Cargo.toml').write_text('[package]\nname="oasis7_agent_harness"\n'
                                               'version="0.1.0"\nedition="2021"\n')
            (member / 'src/lib.rs').write_text('#[test] fn original_library_case() {}\n')
            integration = member / 'tests/integration.rs'
            integration.write_text('#[test] fn no_feature_integration() { panic!("regression"); }\n')
            # An unchanged fast plan and an old trusted plan retain their
            # original --lib profile; the new policy flag is not self-implied.
            legacy = {key: value for key, value in plan.items() if key != 'fast_plan_version'}
            legacy['test_policy_changed'] = True
            for ordinary in (plan, legacy):
                result = self.invoke('plan:' + json.dumps(ordinary), cwd=root, real_cargo=True)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertIn('original_library_case ... ok', result.stdout)
                self.assertNotIn('no_feature_integration ...', result.stdout)
            plan['test_policy_changed'] = True
            for fail in (True, False):
                integration.write_text('#[test] fn no_feature_integration() { '
                                       + ('panic!("regression");' if fail else '') + ' }\n')
                result = self.invoke('plan:' + json.dumps(plan), cwd=root, real_cargo=True)
                self.assertEqual(result.stdout.count('original_library_case ... ok'), 1, result.stdout)
                self.assertNotIn('--features', result.stdout)
                if fail:
                    self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
                    self.assertIn('no_feature_integration ... FAILED', result.stdout)
                else:
                    self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                    self.assertIn('no_feature_integration ... ok', result.stdout)
                self.assertEqual('support profile completed' in result.stdout, not fail)

    def test_changed_policy_reuses_completed_all_targets_only_without_feature_expansion(self):
        plan = dict(fast_plan_version=1, execution_profile='pr-fast', scope='targeted',
                    groups=['workspace_support'], workspace_support_profile_version=1,
                    workspace_support_profiles=['oasis7_context'], test_policy_changed=True)
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / 'Cargo.toml').write_text('[workspace]\nmembers=["context"]\n')
            member = root / 'context'
            member.mkdir()
            for feature_section in ('', '[features]\ntest_tier_required=[]\ntest_tier_full=[]\n'):
                (member / 'Cargo.toml').write_text('[package]\nname="oasis7_context"\n' + feature_section)
                result = self.invoke('plan:' + json.dumps(plan), cwd=root)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn('cargo test -p oasis7_context --all-targets --locked', result.stdout)
                self.assertEqual(result.stdout.count('cargo test -p oasis7_context '),
                                 2 if feature_section else 1)

    def test_changed_policy_without_features_avoids_duplicate_lib_runs(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / 'Cargo.toml').write_text(
                '[workspace]\nmembers=["harness","signer","agent_api","executor"]\n')
            for directory, name in (
                ('harness', 'oasis7_agent_harness'),
                ('signer', 'oasis7_local_signer'),
                ('agent_api', 'oasis7_agent_api'),
                ('executor', 'oasis7_wasm_executor'),
            ):
                (root / directory).mkdir()
                (root / directory / 'Cargo.toml').write_text(f'[package]\nname="{name}"\n')
            plan = dict(fast_plan_version=1, execution_profile='pr-fast', scope='targeted',
                        groups=['workspace_support'], workspace_support_profile_version=1,
                        workspace_support_profiles=[
                            'oasis7_agent_harness', 'oasis7_local_signer', 'oasis7_agent_api'],
                        test_policy_changed=True)
            result = self.invoke('plan:' + json.dumps(plan), cwd=root)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout.count('cargo test -p oasis7_agent_harness --all-targets'), 1)
            self.assertNotIn('cargo test -p oasis7_agent_harness --lib', result.stdout)
            self.assertEqual(result.stdout.count('cargo test -p oasis7_local_signer --all-targets'), 1)
            self.assertNotIn('cargo test -p oasis7_local_signer --lib', result.stdout)
            self.assertNotIn('cargo test -p oasis7_local_signer --test context_cli', result.stdout)
            self.assertEqual(result.stdout.count('cargo test -p oasis7_agent_api --all-targets'), 1)
            self.assertEqual(result.stdout.count('cargo test -p oasis7_agent_api --doc'), 1)
            self.assertNotIn('cargo test -p oasis7_agent_api\n', result.stdout)
            executor_plan = dict(scope='targeted', groups=['workspace_support'],
                                 workspace_support_profile_version=1,
                                 workspace_support_profiles=['oasis7_wasm_executor'])
            executor_result = self.invoke('plan:' + json.dumps(executor_plan), cwd=root)
            self.assertEqual(executor_result.returncode, 0, executor_result.stderr)
            self.assertEqual(
                executor_result.stdout.count('cargo test -p oasis7_wasm_executor --features wasmtime --all-targets --locked'), 1)
            self.assertNotIn('cargo test -p oasis7_wasm_executor --features wasmtime --lib', executor_result.stdout)

    def test_support_capacity_profile_checkpoints_skip_du_when_healthy_and_escalate_on_low_water(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / 'target/debug/deps').mkdir(parents=True)
            (root / 'target/debug/deps/sample').write_text('ok', encoding='utf-8')
            stub_bin = root / 'stub-bin'
            stub_bin.mkdir()
            du_stub = stub_bin / 'du'
            du_stub.write_text('#!/usr/bin/env bash\nexit 99\n', encoding='utf-8')
            du_stub.chmod(0o755)
            base_env = {
                **os.environ,
                'OASIS7_SUPPORT_CAPACITY': '1',
                'RUNNER_TEMP': str(root / 'runner-temp'),
                'CARGO_HOME': str(root / 'cargo-home'),
                'RUSTUP_HOME': str(root / 'rustup-home'),
            }
            (root / 'runner-temp').mkdir()
            def run_snapshot(checkpoint, extra_env=None):
                script = (
                    'set -euo pipefail\n'
                    f'source {shlex.quote(str(ROOT / "scripts/ci-tests.sh"))}\n'
                    f'support_capacity_snapshot {shlex.quote(checkpoint)}\n'
                )
                env = {**base_env, **(extra_env or {})}
                completed = subprocess.run(['bash', '-c', script], cwd=root, env=env,
                                           text=True, capture_output=True)
                self.assertEqual(completed.returncode, 0, completed.stdout + completed.stderr)
                records = [json.loads(line.split('SUPPORT_CAPACITY ', 1)[1])
                           for line in completed.stdout.splitlines()
                           if line.startswith('SUPPORT_CAPACITY ')]
                return records

            for checkpoint in ('profile-before:oasis7_context', 'profile-after:oasis7_context'):
                records = run_snapshot(checkpoint, {'PATH': f'{stub_bin}:{os.environ["PATH"]}'})
                self.assertTrue(any(r['kind'] == 'filesystem' and r['label'] == 'workspace' for r in records))
                self.assertEqual([r for r in records if r['kind'] == 'directory'], [])
                complete = [r for r in records if r['kind'] == 'complete']
                self.assertEqual(len(complete), 1)
                self.assertEqual(complete[0]['directory_scan'], 'skipped-healthy')

            low_water_records = run_snapshot(
                'profile-before:oasis7_context',
                {'OASIS7_SUPPORT_CAPACITY_LOW_WATER_BYTES': str(10**18)},
            )
            self.assertTrue(any(r['kind'] == 'directory' and r['label'] == 'target' and r['status'] == 'ok'
                                for r in low_water_records))
            low_water_complete = [r for r in low_water_records if r['kind'] == 'complete']
            self.assertEqual(low_water_complete[0]['directory_scan'], 'low-water')

            boundary_records = run_snapshot('before-cache')
            self.assertTrue(any(r['kind'] == 'directory' and r['label'] == 'target' and r['status'] == 'ok'
                                for r in boundary_records))
            boundary_complete = [r for r in boundary_records if r['kind'] == 'complete']
            self.assertEqual(boundary_complete[0]['directory_scan'], 'boundary')

    @unittest.skipUnless(shutil.which('cargo') and shutil.which('rustc'), 'requires a Rust toolchain')
    def test_full_support_runs_featured_and_no_feature_integration_cases(self):
        support_profiles = tuple(
            pkg for pkg, cap in json.loads((ROOT / 'scripts/ci-required-scope.json').read_text())['package_capabilities'].items()
            if 'support_profile' in cap
        )
        scope = type('_SupportScope', (), {'SUPPORT_PROFILES': support_profiles})()
        script = 'set -euo pipefail\nci_python="$1"; driver_dir="$2"\nexport OASIS7_WASM_BUILD_STD=1\n'
        if DRIVER_LIBRARY:
            script += 'source "$driver_dir/ci-tests.sh"\n'
        else:
            body = DRIVER.split('run_workspace_support_full_feature_tests() {', 1)[1].split('\n}', 1)[0]
            script += 'run_workspace_support_full_feature_tests() {' + body + '\n}\n'
        script += 'run_cargo() { echo "cargo $*"; env -u RUSTC_WRAPPER cargo "$@"; }\n'
        script += 'run_workspace_support_full_feature_tests\n'
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / 'Cargo.toml').write_text('[workspace]\nresolver="2"\nmembers=' +
                                            json.dumps(list(scope.SUPPORT_PROFILES)) + '\n')
            for package in scope.SUPPORT_PROFILES:
                member = root / package
                (member / 'src').mkdir(parents=True)
                manifest = '[package]\nname="' + package + '"\nversion="0.1.0"\nedition="2021"\n'
                if package == 'oasis7_agent_harness':
                    manifest += '[features]\ntest_tier_required=[]\ntest_tier_full=[]\nwasmtime=[]\nviewer_live_integration=[]\n'
                (member / 'Cargo.toml').write_text(manifest)
                (member / 'src/lib.rs').write_text('#[cfg(feature="test_tier_required")] #[test] fn required_case() {}\n'
                                                  if package == 'oasis7_agent_harness' else '')
                if package in ('wasm_build_suite', 'wasm_module_observe'):
                    (member / 'src/lib.rs').write_text('#[test] fn uses_installed_wasm_target() { '
                                                      'assert_eq!(std::env::var("OASIS7_WASM_BUILD_STD").as_deref(), Ok("0")); }\n')
            integration = root / 'oasis7_agent_harness/tests/integration.rs'
            integration.parent.mkdir()
            plain_integration = root / 'oasis7_client_storage/tests/integration.rs'
            plain_integration.parent.mkdir()
            for failure in ('no_features', None, 'features'):
                integration.write_text('#[cfg(feature="test_tier_full")] #[test] fn expanded_integration() { '
                                       'assert!(cfg!(feature="wasmtime") && cfg!(feature="viewer_live_integration")); '
                                       + ('panic!("expanded regression");' if failure == 'features' else '') + ' }\n')
                plain_integration.write_text('#[test] fn no_feature_integration() { '
                                             + ('panic!("plain regression");' if failure == 'no_features' else '') + ' }\n')
                result = subprocess.run(['bash', '-c', script, 'full-support', sys.executable, str(ROOT / 'scripts')],
                                        cwd=root, text=True, capture_output=True)
                if failure:
                    self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
                    case = 'no_feature_integration' if failure == 'no_features' else 'expanded_integration'
                    self.assertIn(case + ' ... FAILED', result.stdout)
                else:
                    self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                    self.assertIn('required_case ... ok', result.stdout)
                    self.assertIn('expanded_integration ... ok', result.stdout)
                    self.assertIn('no_feature_integration ... ok', result.stdout)
                    self.assertIn('cargo test -p oasis7_client_storage --all-targets\n', result.stdout)
                    self.assertEqual(result.stdout.count('uses_installed_wasm_target ... ok'), 2)
                    self.assertEqual(result.stdout.count('+ complete support features:'), len(scope.SUPPORT_PROFILES))
        full = DRIVER.split('run_full_extended_tier_tests() {', 1)[1].split('\n}', 1)[0]
        self.assertIn('run_workspace_support_full_feature_tests', full)

    def test_dev_test_worker_runs_actual_platform_and_propagates_failure(self):
        result = self.invoke(json.dumps(['oasis7_dev_test_worker']))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('contract bash crates/oasis7_dev_test_worker/scripts/verify.sh', result.stdout)
        failed = self.invoke(json.dumps(['oasis7_dev_test_worker']), fail_protocol=True)
        self.assertNotEqual(failed.returncode, 0)
        self.assertNotIn('support profile completed', failed.stdout)

    def test_secure_envelope_retains_all_target_tests(self):
        result = self.invoke(json.dumps(['oasis7_secure_envelope']))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('cargo test -p oasis7_secure_envelope --all-targets --locked', result.stdout)
        self.assertNotIn('verify.sh', result.stdout)

    def test_harness_isolated_and_strict(self):
        result = self.invoke(json.dumps(['oasis7_agent_harness']))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('clippy -p oasis7_agent_harness --all-targets', result.stdout)
        self.assertIn('cargo test -p oasis7_agent_harness --lib', result.stdout)
        self.assertNotIn('oasis7_local_signer', result.stdout)
        self.assertNotIn('full-inventory', result.stdout)

    def test_world_service_uses_formal_reader_and_keeps_sdk_for_conformance(self):
        service = tomllib.loads(
            (ROOT / "crates/oasis7_world_service/Cargo.toml").read_text())
        self.assertIn("oasis7_game_client_formal", service["dependencies"])
        self.assertIn("oasis7_game_client_sdk", service["dev-dependencies"])
        # Follow real package names through aliases and intermediate crates.
        closure = production_workspace_closure("oasis7_world_service", wasm=False)
        self.assertIn("oasis7_game_client_formal", closure)
        self.assertNotIn("oasis7_game_client", closure)
        self.assertNotIn("oasis7_game_client_sdk", closure)
        self.assertNotIn("oasis7_client_gateway", closure)

    def test_application_keeps_native_sdk_out_of_wasm(self):
        oasis7_manifest = ROOT / "crates/oasis7/Cargo.toml"
        if oasis7_manifest.is_file():
            manifest = tomllib.loads(oasis7_manifest.read_text())
            native = manifest["target"]['cfg(not(target_arch = "wasm32"))']["dependencies"]
            # The legacy native application reached the SDK indirectly.
            self.assertNotIn("oasis7_game_client", manifest["dependencies"])
            self.assertNotIn("oasis7_game_client", native)
            self.assertIn("oasis7_world_service", native)
            self.assertIn("oasis7_game_client",
                          production_workspace_closure('oasis7', wasm=False))
        roots = ('oasis7', 'oasis7_viewer_runtime') if oasis7_manifest.is_file() else ('oasis7_viewer_runtime',)
        for root in roots:
            with self.subTest(root=root):
                closure = production_workspace_closure(root, wasm=True)
                for package in ('oasis7_world_service', 'oasis7_game_client', 'oasis7_game_client_dev_test', 'oasis7_game_client_sdk', 'oasis7_game_client_identity',
                                'oasis7_game_client_formal_verifier', 'oasis7_game_client_formal', 'oasis7_client_gateway',
                                'oasis7_model_provider'):
                    self.assertNotIn(package, closure)

    def test_game_client_isolated_and_strict(self):
        result = self.invoke(json.dumps(['oasis7_game_client']))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('clippy -p oasis7_game_client --all-targets', result.stdout)
        self.assertIn('cargo test -p oasis7_game_client --lib', result.stdout)
        self.assertIn('cargo test -p oasis7_game_client --test dev_test_cli --locked', result.stdout)
        self.assertNotIn('cargo test -p oasis7 ', result.stdout)
        self.assertNotIn('full-inventory', result.stdout)

    def test_game_client_hosted_cross_uid_failure_prevents_completion(self):
        environment = dict(os.environ, GITHUB_ACTIONS='true', RUNNER_OS='Linux',
                           RUNNER_ENVIRONMENT='github-hosted')
        for fail in (False, True):
            with self.subTest(fail=fail):
                result = self.invoke('["oasis7_game_client"]', environment=environment,
                                     fail_local_fixture=fail)
                self.assertEqual(result.returncode, 41 if fail else 0, result.stderr)
                self.assertIn('cargo build -p oasis7_game_client --bin oasis7_game_client --locked',
                              result.stdout)
                self.assertIn('sudo -n timeout --signal=TERM --kill-after=5s 60s ' + sys.executable
                              + ' crates/oasis7_game_client/tests/fixtures/dev_test_local_linux.py '
                              'target/debug/oasis7_game_client', result.stdout)
                self.assertEqual('support profile completed' in result.stdout, not fail)
                self.assertNotIn('NOT EXECUTED', result.stdout)
        unrelated = self.invoke('["oasis7_agent_harness"]', environment=environment)
        self.assertEqual(unrelated.returncode, 0, unrelated.stderr)
        self.assertNotIn('sudo', unrelated.stdout)

    def test_game_client_service_receipt_is_required_before_completion(self):
        client = '/ci-temp/fixture-client.py'
        environment = dict(os.environ, GITHUB_ACTIONS='true', RUNNER_OS='Linux',
                           RUNNER_ENVIRONMENT='github-hosted',
                           OASIS7_WORKSPACE_SUPPORT_FIXTURE_CLIENT=client)
        for fail in (False, True):
            with self.subTest(fail=fail):
                result = self.invoke('["oasis7_game_client", "oasis7_model_provider"]',
                                     environment=environment, fail_local_fixture=fail)
                self.assertEqual(result.returncode, 41 if fail else 0, result.stderr)
                lines = result.stdout.splitlines()
                self.assertLess(
                    lines.index('cargo build -p oasis7_game_client --bin oasis7_game_client --locked'),
                    lines.index(f'contract {sys.executable} -I {client} --client'),
                )
                self.assertNotIn('sudo', result.stdout)
                self.assertEqual('support profile completed' in result.stdout, not fail)
                self.assertEqual('cargo test -p oasis7_model_provider --all-targets' in lines, not fail)

    def test_game_client_ci_cannot_silently_skip_missing_isolation(self):
        for platform, runner in (('', 'github-hosted'), ('macOS', 'github-hosted'),
                                 ('Linux', ''), ('Linux', 'self-hosted')):
            with self.subTest(platform=platform, runner=runner):
                environment = dict(os.environ, GITHUB_ACTIONS='true', RUNNER_OS=platform,
                                   RUNNER_ENVIRONMENT=runner)
                result = self.invoke('["oasis7_game_client"]', environment=environment)
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertNotIn('support profile completed', result.stdout)
                self.assertNotIn('sudo', result.stdout)
                self.assertNotIn('NOT EXECUTED', result.stdout)
        local = self.invoke('["oasis7_game_client"]', environment=dict(os.environ, GITHUB_ACTIONS=''))
        self.assertEqual(local.returncode, 0, local.stderr)
        self.assertIn('cross-UID fixture NOT EXECUTED locally', local.stderr)
        self.assertNotIn('sudo', local.stdout)

    def test_model_provider_runs_integration_tests_and_strict_clippy(self):
        result = self.invoke(json.dumps(['oasis7_model_provider']))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('clippy -p oasis7_model_provider --all-targets', result.stdout)
        self.assertIn('cargo test -p oasis7_model_provider --all-targets', result.stdout)
        self.assertNotIn('cargo test -p oasis7_model_provider --lib', result.stdout)
        self.assertNotIn('cargo test -p oasis7 ', result.stdout)
        self.assertNotIn('full-inventory', result.stdout)

    def test_main_portable_harness_keeps_native_clients_out_of_wasm(self):
        oasis7_manifest = ROOT / 'crates/oasis7/Cargo.toml'
        if oasis7_manifest.is_file():
            manifest = tomllib.loads(oasis7_manifest.read_text())
            native = manifest['target']['cfg(not(target_arch = "wasm32"))']['dependencies']
            self.assertIn('oasis7_agent_harness', manifest['dependencies'])
            self.assertNotIn('oasis7_agent_harness', native)
            self.assertNotIn('oasis7_model_provider', manifest['dependencies'])
            self.assertIn('oasis7_model_provider', native)
        harness = tomllib.loads((ROOT / 'crates/oasis7_agent_harness/Cargo.toml').read_text())
        native_harness = harness['target']['cfg(not(target_arch = "wasm32"))']['dependencies']
        for package in ('oasis7_game_client_sdk', 'oasis7_client_api'):
            self.assertNotIn(package, harness['dependencies'])
            self.assertIn(package, native_harness)
        roots = ('oasis7', 'oasis7_agent_harness') if oasis7_manifest.is_file() else ('oasis7_agent_harness',)
        for root in roots:
            with self.subTest(root=root):
                closure = production_workspace_closure(root, wasm=True)
                self.assertIn('oasis7_agent_harness', closure)
                for package in ('oasis7_game_client', 'oasis7_game_client_dev_test', 'oasis7_game_client_sdk', 'oasis7_model_provider'):
                    self.assertNotIn(package, closure)

    def test_invalid_lists_fail_before_execution(self):
        for value in ['[]', '["unknown"]', '["oasis7_agent_api", "oasis7_agent_api"]',
                      'null', '{}', '[1]', 'invalid']:
            with self.subTest(value=value):
                result = self.invoke(value)
                self.assertNotEqual(result.returncode, 0)
                self.assertNotIn('cargo test', result.stdout)

    def test_proto_doctests_replace_retired_client_pilot_inventory(self):
        command = 'cargo test -p oasis7_proto --locked --doc'
        result = self.invoke('["oasis7_client_api","oasis7_proto"]')
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(result.stdout.count(command), 1)
        self.assertNotIn('action-frame-pilot', result.stdout)
        self.assertIn('support profile completed: oasis7_proto', result.stdout)
        self.assertIn('support profile completed: oasis7_client_api', result.stdout)
        failed = self.invoke('["oasis7_proto"]', fail=True)
        self.assertNotEqual(failed.returncode, 0)
        self.assertNotIn('support profile completed: oasis7_proto', failed.stdout)
        unrelated = self.invoke('["oasis7_context"]')
        self.assertEqual(unrelated.returncode, 0, unrelated.stderr)
        self.assertNotIn(command, unrelated.stdout)
        legacy = DRIVER.split('run_oasis7_workspace_support_crate_tests() {', 1)[1].split('\\n}', 1)[0]
        self.assertIn('run_' + command, legacy)
        self.assertNotIn('action-frame-pilot', legacy)

    def test_agent_api_runs_protocol_contract_before_cargo(self):
        result = self.invoke('["oasis7_agent_api"]')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('protocol_codegen/generate.py check', result.stdout)
        self.assertIn('unittest discover -s crates/oasis7_agent_api/protocol_codegen', result.stdout)
        self.assertIn('npm ci --prefix crates/oasis7_agent_api/protocol_conformance --ignore-scripts', result.stdout)
        self.assertIn('npm test --prefix crates/oasis7_agent_api/protocol_conformance', result.stdout)
        self.assertLess(result.stdout.index('protocol_codegen/generate.py check'),
                        result.stdout.index('clippy -p oasis7_agent_api'))
        other = self.invoke('["oasis7_agent_harness"]')
        self.assertNotIn('contract ', other.stdout)

    def test_protocol_failure_stops_profile_before_cargo(self):
        result = self.invoke('["oasis7_agent_api"]', fail_protocol=True)
        self.assertEqual(result.returncode, 19, result.stderr)
        self.assertNotIn('clippy ', result.stdout)
        self.assertNotIn('cargo test', result.stdout)
        self.assertNotIn('support profile completed', result.stdout)

    def test_failure_is_not_completed(self):
        result = self.invoke('["oasis7_agent_api"]', fail=True)
        self.assertEqual(result.returncode, 17)
        self.assertNotIn('support profile completed', result.stdout)

    def test_legacy_full_default_preserved(self):
        result = self.invoke('')
        self.assertEqual(result.returncode, 0)
        self.assertIn('full-inventory', result.stdout)

    def test_plan_omissions_and_unknown_versions_rejected(self):
        for plan in [dict(groups=['workspace_support'], scope='targeted',
                          workspace_support_profile_version=1),
                     dict(groups=['workspace_support'], workspace_support_profile_version=2)]:
            result = self.invoke('plan:' + json.dumps(plan))
            self.assertNotEqual(result.returncode, 0, result.stdout)
            self.assertNotIn('cargo test', result.stdout)

    def test_trusted_support_profile_and_feature_floor_survives_full_transition(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            scripts = root / 'scripts'
            scripts.mkdir()
            for name in ('ci-tests.sh', 'ci-test-artifacts.py', 'ci-required-scope.json',
                         'find-python-with-module.sh', 'viewer-dependency-preflight.sh'):
                shutil.copyfile(ROOT / 'scripts' / name, scripts / name)
            cfg = json.loads((scripts / 'ci-required-scope.json').read_text())
            proto = cfg['package_capabilities']['oasis7_proto'].pop('support_profile')
            proto['extra_features'] = ['candidate_feature']
            for entry in cfg['package_capabilities'].values():
                entry.pop('support_profile', None)
            cfg['package_capabilities']['oasis7_context']['support_profile'] = dict(
                proto, profile_id='oasis7_context', extra_features=[], wasm_compile_feature_sets=[])
            (scripts / 'ci-required-scope.json').write_text(json.dumps(cfg))
            (root / 'Cargo.toml').write_text('[workspace]\nmembers=["proto", "context"]\n')
            for directory, package in [('proto', 'oasis7_proto'), ('context', 'oasis7_context')]:
                member = root / directory
                member.mkdir()
                (member / 'Cargo.toml').write_text('[package]\nname="' + package + '"\n'
                    '[features]\ntrusted_feature=[]\ncandidate_feature=[]\ntest_tier_full=[]\n')
            marker = '  run_group "$group"\n'
            driver = DRIVER.replace(marker, '  run_cargo() { printf "cargo %s\\n" "$*"; if [[ "$*" == "test -p oasis7_proto --locked --doc" ]]; then echo "running 1 test"; echo "test result: ok. 1 passed; 0 failed; 0 ignored;"; echo "running 4 tests"; echo "test result: ok. 4 passed; 0 failed; 0 ignored;"; fi; }\n' + marker)
            (scripts / 'ci-tests.sh').write_text(driver)
            plan = dict(scope='full', groups=['workspace_support'], fast_plan_version=1,
                        test_policy_changed=True, execution_profile='pr-fast',
                        workspace_support_execution_contract=dict(
                            version=1, selected_profiles=['oasis7_proto'],
                            host_profiles=['oasis7_proto'], image_profiles=[],
                            partitions={'other': ['oasis7_proto'], 'custody': []},
                            complete_features_by_profile={'oasis7_proto': ['trusted_feature']},
                            wasm_compile_checks={'oasis7_proto': [[], ['trusted_feature']]}))
            selection = root / 'selection.json'
            def invoke(*args):
                selection.write_text(json.dumps(plan))
                return subprocess.run(['bash', str(scripts / 'ci-tests.sh'), 'required',
                    '--group', 'workspace_support', '--repo-root', str(root),
                    '--support-plan-file', str(selection), *args], cwd=root, text=True, capture_output=True)
            result = invoke()
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn('cargo test -p oasis7_proto --lib', result.stdout)
            self.assertIn('cargo test -p oasis7_proto --all-targets --features oasis7_proto/test_tier_full,oasis7_proto/trusted_feature', result.stdout)
            self.assertIn('cargo check -p oasis7_proto --target wasm32-unknown-unknown --no-default-features --locked\n', result.stdout)
            self.assertIn('--locked --features oasis7_proto/trusted_feature', result.stdout)
            self.assertIn('support profile completed: oasis7_context', result.stdout)
            plan.update(workspace_support_partition_version=1, workspace_support_partitions=['other'])
            for lane, expected, excluded in [('host', 'oasis7_proto', 'oasis7_context'),
                                             ('image', 'oasis7_context', 'oasis7_proto')]:
                result = invoke('--support-partition', 'other', '--support-execution', lane)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertIn('support profile completed: ' + expected, result.stdout)
                self.assertNotIn('support profile completed: ' + excluded, result.stdout)
            plan['test_policy_changed'] = False
            self.assertNotEqual(invoke().returncode, 0)
            # Retain the feature/WASM obligation even without a test-policy edit.
            cfg['package_capabilities']['oasis7_proto']['support_profile'] = proto
            (scripts / 'ci-required-scope.json').write_text(json.dumps(cfg))
            plan['scope'] = 'targeted'
            result = invoke()
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn('--all-targets --features oasis7_proto/trusted_feature,oasis7_proto/candidate_feature', result.stdout)
            self.assertIn('--locked --features oasis7_proto/trusted_feature', result.stdout)
            plan['workspace_support_execution_contract']['complete_features_by_profile']['oasis7_proto'] = ['unknown']
            self.assertNotEqual(invoke().returncode, 0)
            plan.update(scope='full', test_policy_changed=True)
            del cfg['package_capabilities']['oasis7_proto']
            (scripts / 'ci-required-scope.json').write_text(json.dumps(cfg))
            (root / 'Cargo.toml').write_text('[workspace]\nmembers=["context"]\n')
            shutil.rmtree(root / 'proto')
            result = invoke()
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertNotIn('support profile: oasis7_proto', result.stdout)
            self.assertIn('support profile completed: oasis7_context', result.stdout)

    def test_actual_selector_support_cli_preserves_trusted_feature_coverage(self):
        # Use real committed Cargo trees and the selector CLI, not a hand-built
        # execution contract. The miniature crates have no external dependencies.
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            scripts = root / 'scripts'
            scripts.mkdir()
            for name in ('ci-test-artifacts.py', 'find-python-with-module.sh',
                         'viewer-dependency-preflight.sh'):
                shutil.copyfile(ROOT / 'scripts' / name, scripts / name)
            marker = '  run_group "$group"\n'
            self.assertEqual(DRIVER.count(marker), 1)
            driver = DRIVER.replace(marker, '  run_cargo() { echo "cargo $*"; env -u RUSTC_WRAPPER cargo "$@"; }\n' + marker)
            (scripts / 'ci-tests.sh').write_text(driver)
            groups = ['baseline', 'rust_baseline', 'oasis7_required', 'workspace_support',
                      'formal_process', 'command_center', 'windows_rollout',
                      'macos_package_contract', 'fleet_health']
            proto = dict(profile_id='oasis7_proto', partition='other',
                         requires_host_runner=False, extra_features=['trusted_feature'],
                         wasm_compile_feature_sets=[[], ['trusted_feature']])
            context = dict(profile_id='oasis7_context', partition='other',
                           requires_host_runner=False, extra_features=[], wasm_compile_feature_sets=[])
            config = dict(groups=groups, resources={g: [] for g in groups}, rules=[],
                          package_groups={'oasis7_runtime': ['oasis7_required'],
                                          'oasis7_proto': ['workspace_support'],
                                          'oasis7_context': ['workspace_support']},
                          package_capabilities_version=1, fast_scope_version=1,
                          formal_risk_rules=[], command_center_fast_paths=[],
                          package_capabilities={
                              'oasis7_context': dict(ordinary_package=False, support_profile=context),
                              'oasis7_proto': dict(ordinary_package=False, support_profile=proto),
                              'oasis7_runtime': dict(ordinary_package=True, required_wasm_build=True)})
            cfg_path = scripts / 'ci-required-scope.json'
            cfg_path.write_text(json.dumps(config))
            trusted = root / 'trusted.json'
            trusted.write_text(json.dumps(config))
            (root / 'Cargo.toml').write_text('[workspace]\nresolver="2"\nmembers=["crates/oasis7_context","crates/oasis7_proto","crates/oasis7_runtime"]\n')
            for package in config['package_capabilities']:
                crate = root / 'crates' / package
                (crate / 'src').mkdir(parents=True)
                (crate / 'Cargo.toml').write_text(
                    f'[package]\nname="{package}"\nversion="0.1.0"\nedition="2021"\n'
                    '[features]\ntest_tier_required=[]\ntest_tier_full=["test_tier_required"]\ntrusted_feature=[]\n')
                (crate / 'src/lib.rs').write_text('#![cfg_attr(target_arch="wasm32", no_std)]\n'
                    '#[cfg(all(test, feature="trusted_feature"))] #[test] fn trusted_feature_case() {}\n')
                if package == 'oasis7_proto':
                    # Exercise actual rustdoc with the same positive/negative
                    # inventory as the selected support contract.
                    with (crate / 'src/lib.rs').open('a') as stream:
                        stream.write('/// ```\n/// assert_eq!(1, 1);\n/// ```\n'
                                     + '/// ```compile_fail\n/// let _: u8 = "bad";\n/// ```\n' * 4
                                     + 'pub fn frame_fixture() {}\n')
            def command(*args, check=True):
                result = subprocess.run(args, cwd=root, text=True, capture_output=True,
                                        env=dict(os.environ, CARGO_TARGET_DIR=str(root / 'target')))
                if check:
                    self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                return result
            def git(*args):
                return command('git', *args).stdout.strip()
            command('cargo', 'generate-lockfile', '--offline')
            (root / '.gitignore').write_text('/target/\n/trusted.json\n/selection.json\n')
            git('init', '-q')
            git('config', 'user.name', 'fixture')
            git('config', 'user.email', 'fixture@example.invalid')
            def commit():
                git('add', '-A')
                git('commit', '-qm', 'fixture')
                return git('rev-parse', 'HEAD')
            base = commit()
            del config['package_capabilities']['oasis7_proto']['support_profile']
            cfg_path.write_text(json.dumps(config))
            selection = root / 'selection.json'
            def select(head):
                if (ROOT / 'scripts/plan-rust-required-scope.py').is_file():
                    result = command(sys.executable, str(ROOT / 'scripts/plan-rust-required-scope.py'),
                        '--base-ref', base, '--head-ref', head, '--policy-ref', base,
                        '--profile', 'pr-fast', '--config', str(trusted),
                        '--formal-config', str(root / 'absent.json'), '--output', str(selection))
                    plan = json.loads(result.stdout)
                else:
                    sys.path.insert(0, str(ROOT / 'scripts/governance'))
                    from ci_gate.binary_resolver import read_policy_ci_version
                    from ci_launcher.oasis7_ci_launcher import resolve_or_bootstrap_binary
                    from ci_replay.live_shadow_plan import build_live_plan_request_toml
                    bin_p = Path('/opt/oasis7-ci') / read_policy_ci_version(ROOT) / 'bin/oasis7-ci'
                    if not bin_p.is_file():
                        bin_p = resolve_or_bootstrap_binary(ROOT / 'third_party/oasis7-ci').binary_path
                    changed = [p for p in git('diff', '--name-only', '--no-renames', base, head).splitlines() if p]
                    req_p = root / 'plan_req.toml'
                    req_p.write_text(build_live_plan_request_toml(
                        root, policy_ref=base, changed_files=changed, profile='pr-fast',
                        base_ref=base, head_ref=head, tested_ref=head, include_projection=True), encoding='utf-8')
                    command(str(bin_p), 'plan', '--input', str(req_p), '--output-selection', str(selection))
                    plan = json.loads(selection.read_text(encoding='utf-8'))
                self.assertEqual(plan['scope'], 'full')
                self.assertIn('oasis7_proto', plan['workspace_support_execution_contract']['selected_profiles'])
                return plan
            def dispatch():
                return command('bash', str(scripts / 'ci-tests.sh'), 'required',
                    '--group', 'workspace_support', '--repo-root', str(root),
                    '--support-plan-file', str(selection), check=False)
            plan = select(commit())
            self.assertFalse(plan['test_policy_changed'])
            self.assertNotEqual(dispatch().returncode, 0)
            runtime = root / 'crates/oasis7_runtime/src/lib.rs'
            with runtime.open('a') as stream:
                stream.write('#[cfg(feature="test_tier_full")] #[test] fn new_full_case() {}\n')
            plan = select(commit())
            self.assertTrue(plan['test_policy_changed'])
            result = dispatch()
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn('support profile completed: oasis7_proto', result.stdout)
            self.assertIn('trusted_feature_case ... ok', result.stdout)
            self.assertIn('cargo check -p oasis7_proto --target wasm32-unknown-unknown --no-default-features --locked\n', result.stdout)
            self.assertIn('cargo check -p oasis7_proto --target wasm32-unknown-unknown --no-default-features --locked --features oasis7_proto/trusted_feature', result.stdout)
            # The exact same trusted plan must propagate a real featured failure.
            src = root / 'crates/oasis7_proto/src/lib.rs'
            src.write_text(src.read_text().replace('fn trusted_feature_case() {}',
                                                   'fn trusted_feature_case() { panic!("fixture failure"); }'))
            result = dispatch()
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('trusted_feature_case ... FAILED', result.stdout)
            self.assertNotIn('support profile completed: oasis7_proto', result.stdout)

    def test_trusted_base_full_plan_expands_new_candidate_profiles(self):
        plan = dict(groups=['workspace_support'], scope='full',
                    workspace_support_profile_version=1,
                    workspace_support_profiles=['oasis7_agent_api'])
        result = self.invoke('plan:' + json.dumps(plan))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('support profile completed: oasis7_game_client', result.stdout)
        self.assertIn('support profile completed: oasis7_model_provider', result.stdout)
        self.assertIn('support profile completed: wasm_module_observe', result.stdout)

    def test_direct_full_tier_prepares_worker_before_viewer_and_propagates_failure(self):
        # Only the executable preparation is doubled: source the actual shell
        # entry so a missing worker cannot silently reach the real Raw banks.
        with tempfile.TemporaryDirectory() as temporary:
            calls = Path(temporary) / 'calls'
            script = r'''set -euo pipefail
source "$1/scripts/ci-tests.sh"
repo_root="$1"; driver_dir="$1/scripts"; ci_python="$2"
run() {
  [[ "$1" == python3 && "$3" == prepare-test-worker ]]
  [[ "$*" == *"--worker-features test_tier_full,wasmtime"* ]]
  [[ "$*" == *"--worker-default-features"* ]]
  echo prepare >> "$WORKER_CALLS"
  [[ "$PREPARE_FAIL" != 1 ]] || return 23
  shift 3
  while [[ "$#" != 0 ]]; do
    if [[ "$1" == --worker-env-file ]]; then
      printf '%s\n' 'unset OASIS7_WASM_WORKER_TEST_BIN' \
        'export OASIS7_WASM_WORKER_TEST_BIN="/checked worker"' > "$2"
      break
    fi
    shift
  done
}
build_oasis7_viewer_binary() {
  echo viewer >> "$WORKER_CALLS"
  printf '%s\n' /checked-viewer
}
run_oasis7_package_tests() {
  [[ "$OASIS7_WASM_WORKER_TEST_BIN" == '/checked worker' ]]
  [[ "$PRE2_VIEWER_BINARY" == /checked-viewer ]]
  [[ "$*" == 'test_tier_full,wasmtime --tests' ]]
  echo tests >> "$WORKER_CALLS"
}
run_oasis7_test_tier_with_viewer test_tier_full,wasmtime
[[ "$OASIS7_WASM_WORKER_TEST_BIN" == /untrusted ]]
echo restored >> "$WORKER_CALLS"
'''
            for fail in ('0', '1'):
                with self.subTest(fail=fail):
                    calls.unlink(missing_ok=True)
                    result = subprocess.run(
                        ['bash', '-c', script, 'test', str(ROOT), sys.executable],
                        capture_output=True, text=True, cwd=ROOT,
                        env=dict(os.environ, WORKER_CALLS=str(calls), PREPARE_FAIL=fail,
                                 OASIS7_WASM_WORKER_TEST_BIN='/untrusted'))
                    self.assertEqual(result.returncode, 23 if fail == '1' else 0,
                                     result.stdout + result.stderr)
                    self.assertEqual(calls.read_text().splitlines(), ['prepare'] if fail == '1'
                                     else ['prepare', 'viewer', 'tests', 'restored'])

    def test_old_full_plan_consumes_candidate_action_tool_and_all_configurations(self):
        # The trusted JSON intentionally predates this candidate root member.
        # Exercise the real dispatcher and real sequential feature driver. Cargo
        # is the explicit executable double; this is wiring, not Rust evidence.
        plan = dict(groups=['workspace_support'], scope='full', test_policy_changed=True,
                    workspace_support_profile_version=1,
                    workspace_support_profiles=['oasis7_agent_api'])
        self.assertNotIn('action_seed_codegen', plan['workspace_support_profiles'])
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            calls = root / 'calls.jsonl'
            cargo = root / 'cargo'
            cargo.write_text('#!' + sys.executable + '\n' + r'''import json, os, pathlib, sys
args = sys.argv[1:]
case = ('unknown_rustc' if 'unqualified-rustc' in os.environ.get('RUSTC', '') else
        {'raw':'raw_value','preserve':'preserve_order','arbitrary':'arbitrary_precision',
         'raw,float_roundtrip':'raw_float_roundtrip'}.get(
            args[args.index('--features') + 1] if '--features' in args else '', 'normal'))
rule = 'rule_contract_tests::' in args
case += '-rule' if rule else ''
with pathlib.Path(os.environ['ACTION_CALLS']).open('a') as stream:
    stream.write(json.dumps(['fixture',case,args]) + '\n')
if os.environ.get('ACTION_FAIL') == case: raise SystemExit(31)
count = 9 if rule else 1
print(f'running {count} tests')
for n in range(count):
    name = f'rule_contract_tests::oracle_{n}' if rule else 'tests::actual_unified_json_features_gate_the_public_action_reader_before_source_or_allocation'
    print(f'test {name} ... ok')
print(f'test result: ok. {count} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;')
''')
            cargo.chmod(0o755)
            script = ('''set -euo pipefail
ci_python="$1"; driver_dir="$2"; support_profiles="$3"
''' + support_driver_definitions() + '''
run() {
  if [[ "$1" == */tools/action_seed_codegen/check-json-features.py ]]; then "$@"; fi
}
run_cargo() {
  if [[ "$*" == "test -p oasis7_proto --locked --doc" ]]; then echo "running 1 test"; echo "test result: ok. 1 passed; 0 failed; 0 ignored;"; echo "running 4 tests"; echo "test result: ok. 4 passed; 0 failed; 0 ignored;"; fi
  if [[ "$*" == "test -p action_seed_codegen --all-targets --locked" ]]; then
    echo '["tool-test"]' >> "$ACTION_CALLS"
    [[ "$ACTION_FAIL" != tool-test ]] || return 29
  fi
}
run_cargo_clippy() {
  if [[ "$*" == "-p action_seed_codegen --all-targets --locked" ]]; then
    echo '["tool-clippy"]' >> "$ACTION_CALLS"
    [[ "$ACTION_FAIL" != tool-clippy ]] || return 30
  fi
}
run_selected_workspace_support
''')
            cases = ['normal', 'raw_value', 'preserve_order', 'arbitrary_precision',
                     'unknown_rustc', 'raw_float_roundtrip']
            expected = ['tool-test', 'tool-clippy',
                        *[name for case in cases for name in (case, case + '-rule')]]
            fixture_cases = expected[2:]
            for fail in ['', *expected, 'parallel-success']:
                with self.subTest(fail=fail):
                    calls.unlink(missing_ok=True)
                    environment = dict(os.environ, PATH=str(root) + os.pathsep + os.environ['PATH'],
                                       ACTION_CALLS=str(calls),
                                       ACTION_FAIL='' if fail == 'parallel-success' else fail,
                                       OASIS7_ACTION_JSON_FEATURES_WORKERS='3' if fail == 'parallel-success' else '1',
                                       OASIS7_LOCAL_CHECK='0')
                    environment.pop('OASIS7_ACTION_JSON_FEATURES_VERIFIED_TIER', None)
                    result = subprocess.run(['bash', '-c', script, 'test', sys.executable,
                                             str(ROOT / 'scripts'), 'plan:' + json.dumps(plan)],
                                            text=True, capture_output=True, cwd=ROOT,
                                            env=environment, timeout=90)
                    events = [json.loads(line) for line in calls.read_text().splitlines()] if calls.exists() else []
                    actual = [e[1] if e[0] == 'fixture' else e[0] for e in events]
                    success = fail in ('', 'parallel-success')
                    if success:
                        self.assertEqual(actual[:2], expected[:2], result.stdout + result.stderr)
                        self.assertEqual(sorted(actual[2:]), sorted(fixture_cases), result.stdout + result.stderr)
                        self.assertEqual(len(actual), len(expected), result.stdout + result.stderr)
                        if not fail:
                            self.assertEqual(actual, expected, result.stdout + result.stderr)
                        else:
                            targets = {event[2][event[2].index('--target-dir') + 1]
                                       for event in events if event[0] == 'fixture'}
                            self.assertEqual(len(targets), 6)
                    else:
                        self.assertEqual(actual, expected[:expected.index(fail) + 1],
                                         result.stdout + result.stderr)
                    self.assertEqual(result.returncode == 0, success, result.stdout + result.stderr)
                    self.assertEqual('+ support profile completed: action_seed_codegen' in result.stdout, success)
                    for event in events:
                        if event[0] == 'fixture':
                            self.assertEqual(event[2][:3], ['test', '--locked', '--manifest-path'])
                            if event[1].endswith('-rule'):
                                self.assertNotIn('--exact', event[2])
                                self.assertIn('rule_contract_tests::', event[2])
                            else:
                                self.assertIn('--exact', event[2])
                                self.assertIn('tests::actual_unified_json_features_gate_the_public_action_reader_before_source_or_allocation', event[2])
                            self.assertEqual(event[2][-1], '--test-threads=1')

    def test_action_seed_codegen_tiers_normal_in_required_and_escalates_sensitive_paths_and_full_scopes(self):
        import importlib.util
        cjf_spec = importlib.util.spec_from_file_location(
            'cjf', ROOT / 'tools/action_seed_codegen/check-json-features.py')
        cjf = importlib.util.module_from_spec(cjf_spec)
        cjf_spec.loader.exec_module(cjf)
        cmd_spec = importlib.util.spec_from_file_location(
            'local_cmd', ROOT / 'scripts/ci-local-check-command.py')
        local_cmd = importlib.util.module_from_spec(cmd_spec)
        cmd_spec.loader.exec_module(local_cmd)

        self.assertEqual(tuple(name for name, _, _ in cjf.CASES), local_cmd.FULL_JSON_FEATURE_CASES)
        self.assertEqual(tuple(name for name, _, _ in cjf.FAST_CASES), local_cmd.FAST_JSON_FEATURE_CASES)
        self.assertEqual(tuple(name for name, _, _ in cjf.REQUIRED_CASES), local_cmd.REQUIRED_JSON_FEATURE_CASES)
        self.assertEqual(cjf.parse_tier(['--tier', 'full'], {'OASIS7_ACTION_JSON_FEATURES_VERIFIED_TIER': 'fast', 'OASIS7_LOCAL_CHECK': '0'}), 'full')
        self.assertEqual(cjf.parse_tier([], {'OASIS7_ACTION_JSON_FEATURES_VERIFIED_TIER': 'fast', 'OASIS7_LOCAL_CHECK': '0'}), 'fast')
        self.assertEqual(cjf.parse_tier([], {'OASIS7_ACTION_JSON_FEATURES_VERIFIED_TIER': 'fast', 'OASIS7_LOCAL_CHECK': '1'}), 'full')
        self.assertEqual(cjf.parse_tier([], {'OASIS7_CI_PROFILE': 'pr-fast', 'OASIS7_CI_SCOPE': 'targeted', 'OASIS7_LOCAL_CHECK': '0'}), 'full')
        self.assertEqual(cjf.JSON_FEATURES_LOCAL_MANIFESTS, local_cmd.JSON_FEATURES_LOCAL_MANIFESTS)
        fixture_lock = tomllib.loads(
            (ROOT / 'tools/action_seed_codegen/tests/fixtures/json_features/Cargo.lock').read_text())
        expected_local_manifests = frozenset(
            f'crates/{pkg["name"]}/Cargo.toml'
            for pkg in fixture_lock.get('package', [])
            if 'source' not in pkg and pkg['name'] != 'action_reader_json_features'
        )
        self.assertEqual(cjf.JSON_FEATURES_LOCAL_MANIFESTS, expected_local_manifests)

        for bad_arg in ('bogus', 'fast'):
            bad_flag = subprocess.run(
                [sys.executable, str(ROOT / 'tools/action_seed_codegen/check-json-features.py'), '--tier', bad_arg],
                text=True, capture_output=True, cwd=ROOT, timeout=30,
            )
            self.assertEqual(bad_flag.returncode, 2)

        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            calls = root / 'calls.jsonl'
            cargo = root / 'cargo'
            cargo.write_text('#!' + sys.executable + '\n' + r'''import json, os, pathlib, sys
args = sys.argv[1:]
case = ('unknown_rustc' if 'unqualified-rustc' in os.environ.get('RUSTC', '') else
        {'raw':'raw_value','preserve':'preserve_order','arbitrary':'arbitrary_precision',
         'raw,float_roundtrip':'raw_float_roundtrip'}.get(
            args[args.index('--features') + 1] if '--features' in args else '', 'normal'))
rule = 'rule_contract_tests::' in args
case += '-rule' if rule else ''
with pathlib.Path(os.environ['ACTION_CALLS']).open('a') as stream:
    stream.write(json.dumps(['fixture', case]) + '\n')
count = 9 if rule else 1
print(f'running {count} tests')
for n in range(count):
    name = f'rule_contract_tests::oracle_{n}' if rule else 'tests::actual_unified_json_features_gate_the_public_action_reader_before_source_or_allocation'
    print(f'test {name} ... ok')
print(f'test result: ok. {count} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;')
''')
            cargo.chmod(0o755)
            repo = root / 'repo'
            repo.mkdir()
            git_env = dict(os.environ, GIT_AUTHOR_NAME='t', GIT_AUTHOR_EMAIL='t@e',
                           GIT_COMMITTER_NAME='t', GIT_COMMITTER_EMAIL='t@e')
            subprocess.run(['git', 'init', '-q'], cwd=repo, env=git_env, check=True)
            (repo / 'README.md').write_text('seed\n')
            subprocess.run(['git', 'add', 'README.md'], cwd=repo, env=git_env, check=True)
            subprocess.run(['git', 'commit', '-qm', 'base'], cwd=repo, env=git_env, check=True)
            base_sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=repo, text=True).strip()

            def commit_change(rel_path):
                subprocess.run(['git', 'checkout', '-q', base_sha], cwd=repo, env=git_env, check=True)
                target_file = repo / rel_path
                target_file.parent.mkdir(parents=True, exist_ok=True)
                target_file.write_text(f'changed {rel_path}\n')
                subprocess.run(['git', 'add', rel_path], cwd=repo, env=git_env, check=True)
                subprocess.run(['git', 'commit', '-qm', f'edit {rel_path}'], cwd=repo, env=git_env, check=True)
                return subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=repo, text=True).strip()

            script = ('''set -euo pipefail
ci_python="$1"; driver_dir="$2"; support_profiles="$3"; repo_root="$4"
''' + support_driver_definitions() + '''
run() {
  if [[ "$1" == */tools/action_seed_codegen/check-json-features.py ]]; then "$@"; fi
}
run_cargo() {
  if [[ "$*" == "test -p action_seed_codegen --all-targets --locked" ]]; then
    echo '["tool-test"]' >> "$ACTION_CALLS"
  fi
}
run_cargo_clippy() {
  if [[ "$*" == "-p action_seed_codegen --all-targets --locked" ]]; then
    echo '["tool-clippy"]' >> "$ACTION_CALLS"
  fi
}
run_selected_workspace_support
''')
            base_plan = dict(
                groups=['workspace_support'],
                scope='targeted',
                execution_profile='pr-fast',
                fast_plan_version=1,
                test_policy_changed=False,
                workspace_support_profile_version=1,
                workspace_support_profiles=['action_seed_codegen'],
            )
            full_expected = [
                'tool-test', 'tool-clippy',
                *[name for case in local_cmd.FULL_JSON_FEATURE_CASES for name in (case, case + '-rule')],
            ]
            fast_expected = [
                'tool-test', 'tool-clippy',
                *[name for case, _, _ in cjf.FAST_CASES for name in (case, case + '-rule')],
            ]
            required_expected = ['tool-test', 'tool-clippy', 'normal', 'normal-rule']

            def invoke_for(plan_overrides, changed_path, extra_env=None, *, gha=False):
                head_sha = commit_change(changed_path)
                calls.unlink(missing_ok=True)
                env = dict(
                    os.environ,
                    PATH=str(root) + os.pathsep + os.environ['PATH'],
                    ACTION_CALLS=str(calls),
                    GITHUB_ACTIONS='true' if gha else '',
                    OASIS7_LOCAL_CHECK='0',
                    OASIS7_ACTION_JSON_FEATURES_WORKERS='3',
                    OASIS7_SUPPORT_RANGE_BASE=base_sha,
                    OASIS7_SUPPORT_SOURCE_SHA=head_sha if gha else '',
                    OASIS7_SUPPORT_TESTED_SHA=head_sha,
                )
                env.pop('OASIS7_LOCAL_CHECK_COMMAND_RUNNER', None)
                env.pop('OASIS7_ACTION_JSON_FEATURES_VERIFIED_TIER', None)
                if extra_env:
                    env.update(extra_env)
                plan_data = dict(base_plan, **plan_overrides)
                res = subprocess.run(
                    ['bash', '-c', script, 'test', sys.executable, str(ROOT / 'scripts'),
                     'plan:' + json.dumps(plan_data), str(repo)],
                    text=True, capture_output=True, cwd=ROOT, env=env, timeout=90,
                )
                self.assertEqual(res.returncode, 0, res.stdout + res.stderr)
                events = [json.loads(line) for line in calls.read_text().splitlines()]
                return [e[1] if e[0] == 'fixture' else e[0] for e in events]

            for benign_path in (
                'crates/oasis7_formal_protocol/src/lib.rs',
                'crates/oasis7_world_state_records/src/events/domain_event.rs',
                'crates/oasis7_agent_api/src/model.rs',
                'crates/oasis7_runtime/Cargo.toml',
            ):
                with self.subTest(benign_path=benign_path):
                    self.assertEqual(invoke_for({}, benign_path), required_expected)
                    self.assertEqual(invoke_for({}, benign_path, gha=True), required_expected)
                    # Indirect test_policy_changed=True on benign Rust/non-fixture manifests runs `fast` in pr-fast targeted,
                    # and escalates to `full` in main-fast or local_check.
                    self.assertEqual(
                        sorted(invoke_for({'test_policy_changed': True, 'fast_plan_version': 0}, benign_path, gha=True)),
                        sorted(fast_expected),
                    )
                    self.assertEqual(
                        sorted(invoke_for({'test_policy_changed': True, 'fast_plan_version': 0, 'execution_profile': 'main-fast'}, benign_path, gha=True)),
                        sorted(full_expected),
                    )

            for indirect_path in (
                'Cargo.toml',
                'scripts/cargo-dev-architecture.py',
                '.github/CODEOWNERS',
            ):
                with self.subTest(indirect_path=indirect_path):
                    # Real pr-fast targeted run without synthetic env vars produces `fast` (3 cases),
                    # while main-fast and local_check fail closed to `full` (all 6 cases).
                    self.assertEqual(sorted(invoke_for({}, indirect_path)), sorted(fast_expected))
                    self.assertEqual(sorted(invoke_for({}, indirect_path, gha=True)), sorted(fast_expected))
                    self.assertEqual(sorted(invoke_for({'execution_profile': 'main-fast'}, indirect_path)), sorted(full_expected))
                    self.assertEqual(sorted(invoke_for({}, indirect_path, {'OASIS7_LOCAL_CHECK': '1'})), sorted(full_expected))

            for direct_sensitive_path in (
                'Cargo.lock',
                'rust-toolchain.toml',
                'crates/oasis7_world_state/Cargo.toml',
                'crates/oasis7_client_api/Cargo.toml',
                'crates/oasis7_world_state/build.rs',
                'crates/oasis7_world_state/src/action_reader/mod.rs',
                'crates/oasis7_world_state_effects/src/action_reader/mod.rs',
                'crates/oasis7_world_state/src/module_output_wire_json.rs',
                'crates/oasis7_world_state_effects/src/module_output_wire_json.rs',
                'crates/oasis7_world_state/src/rule_json_reader/content.rs',
                'crates/oasis7_world_state_owned_graph/src/rule_json_reader/content.rs',
                'crates/oasis7_world_state/src/control_page_cbor.rs',
                'crates/oasis7_world_state/src/control_page_read.rs',
                'crates/oasis7_world_state/src/indexed_actions.rs',
                'crates/oasis7_world_state/src/world_event_reader.rs',
                'crates/oasis7_world_state/src/rules.rs',
                'crates/oasis7_agent_api/src/world_action/test_data/sample.json',
                'fixtures/action_serde_v2/sample.json',
                'tools/action_seed_codegen/src/main.rs',
                'scripts/ci-tests.sh',
                'scripts/ci-local-check-command.py',
                'scripts/check-local.py',
            ):
                with self.subTest(direct_sensitive_path=direct_sensitive_path):
                    self.assertEqual(sorted(invoke_for({}, direct_sensitive_path)), sorted(full_expected))
                    self.assertEqual(sorted(invoke_for({}, direct_sensitive_path, gha=True)), sorted(full_expected))
                    self.assertEqual(
                        sorted(invoke_for({'test_policy_changed': True, 'fast_plan_version': 0}, direct_sensitive_path, gha=True)),
                        sorted(full_expected),
                    )

            for label, plan_overrides, env_overrides in (
                ('periodic-full', {'execution_profile': 'periodic-full'}, None),
                ('candidate-full', {'execution_profile': 'candidate-full'}, None),
                ('full-scope', {'scope': 'full'}, None),
                ('explicit-full', {'scope': 'explicit-full'}, None),
                ('policy-changed-main-fast', {'test_policy_changed': True, 'fast_plan_version': 0, 'execution_profile': 'main-fast'}, None),
                ('policy-changed-local-check', {'test_policy_changed': True, 'fast_plan_version': 0}, {'OASIS7_LOCAL_CHECK': '1'}),
                ('missing-range-base', {}, {'OASIS7_SUPPORT_RANGE_BASE': ''}),
                ('missing-range-base-with-forged-token', {}, {
                    'OASIS7_SUPPORT_RANGE_BASE': '',
                    'OASIS7_ACTION_JSON_FEATURES_VERIFIED_TIER': 'fast',
                }),
                ('missing-gha-source-sha', {}, {'GITHUB_ACTIONS': 'true', 'OASIS7_SUPPORT_SOURCE_SHA': ''}),
                ('mismatched-gha-head', {}, {
                    'GITHUB_ACTIONS': 'true',
                    'OASIS7_SUPPORT_SOURCE_SHA': base_sha,
                    'OASIS7_SUPPORT_TESTED_SHA': base_sha,
                }),
            ):
                with self.subTest(escalation=label):
                    self.assertEqual(
                        sorted(invoke_for(plan_overrides, 'crates/oasis7_formal_protocol/src/lib.rs', env_overrides)),
                        sorted(full_expected),
                    )

            def invoke_at_head(tested_sha, source_sha, plan_overrides=None):
                subprocess.run(['git', 'checkout', '-q', tested_sha], cwd=repo, env=git_env, check=True)
                calls.unlink(missing_ok=True)
                env = dict(
                    os.environ,
                    PATH=str(root) + os.pathsep + os.environ['PATH'],
                    ACTION_CALLS=str(calls),
                    GITHUB_ACTIONS='true',
                    OASIS7_LOCAL_CHECK='0',
                    OASIS7_ACTION_JSON_FEATURES_WORKERS='3',
                    OASIS7_SUPPORT_RANGE_BASE=base_sha,
                    OASIS7_SUPPORT_SOURCE_SHA=source_sha,
                    OASIS7_SUPPORT_TESTED_SHA=tested_sha,
                )
                env.pop('OASIS7_ACTION_JSON_FEATURES_VERIFIED_TIER', None)
                plan_data = dict(base_plan, **(plan_overrides or {}))
                res = subprocess.run(
                    ['bash', '-c', script, 'test', sys.executable, str(ROOT / 'scripts'),
                     'plan:' + json.dumps(plan_data), str(repo)],
                    text=True, capture_output=True, cwd=ROOT, env=env, timeout=90,
                )
                self.assertEqual(res.returncode, 0, res.stdout + res.stderr)
                events = [json.loads(line) for line in calls.read_text().splitlines()]
                return [e[1] if e[0] == 'fixture' else e[0] for e in events]

            # 2-parent PR merge commit: main advanced Cargo.lock + sensitive file after base_sha,
            # while the PR branch only edited a benign Rust file -> stays `required` (`normal`), or `fast` when policy_changed.
            subprocess.run(['git', 'checkout', '-q', base_sha], cwd=repo, env=git_env, check=True)
            (repo / 'Cargo.lock').write_text('# main advanced lockfile\n')
            sensitive_file = repo / 'crates/oasis7_world_state/src/module_output_wire_json.rs'
            sensitive_file.parent.mkdir(parents=True, exist_ok=True)
            sensitive_file.write_text('// main v2\n')
            subprocess.run(['git', 'add', 'Cargo.lock', 'crates/oasis7_world_state/src/module_output_wire_json.rs'],
                           cwd=repo, env=git_env, check=True)
            subprocess.run(['git', 'commit', '-qm', 'main advance'], cwd=repo, env=git_env, check=True)
            target_sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=repo, text=True).strip()

            source_sha = commit_change('crates/oasis7_formal_protocol/src/lib.rs')
            subprocess.run(['git', 'checkout', '-q', target_sha], cwd=repo, env=git_env, check=True)
            subprocess.run(['git', 'merge', '--no-ff', '-qm', 'pr merge', source_sha],
                           cwd=repo, env=git_env, check=True)
            benign_merge_sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=repo, text=True).strip()
            self.assertEqual(invoke_at_head(benign_merge_sha, source_sha), required_expected)
            self.assertEqual(
                sorted(invoke_at_head(benign_merge_sha, source_sha, {'test_policy_changed': True, 'fast_plan_version': 0})),
                sorted(fast_expected),
            )

            # 2-parent PR merge commit whose merge tree alters/reverts a direct sensitive file relative
            # to target_sha (T..M) must escalate to `full` (all 6 variants).
            subprocess.run(['git', 'checkout', '-q', target_sha], cwd=repo, env=git_env, check=True)
            subprocess.run(['git', 'merge', '--no-ff', '--no-commit', '-q', source_sha],
                           cwd=repo, env=git_env, check=True)
            sensitive_file.write_text('// reverted in merge commit\n')
            subprocess.run(['git', 'add', 'crates/oasis7_world_state/src/module_output_wire_json.rs'],
                           cwd=repo, env=git_env, check=True)
            subprocess.run(['git', 'commit', '-qm', 'evil merge'], cwd=repo, env=git_env, check=True)
            evil_merge_sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=repo, text=True).strip()
            self.assertEqual(sorted(invoke_at_head(evil_merge_sha, source_sha)), sorted(full_expected))
            self.assertEqual(
                sorted(invoke_at_head(evil_merge_sha, source_sha, {'test_policy_changed': True, 'fast_plan_version': 0})),
                sorted(full_expected),
            )

    def test_full_inventory_preserves_packages_and_special_commands(self):
        support_profiles = tuple(
            pkg for pkg, cap in json.loads((ROOT / 'scripts/ci-required-scope.json').read_text())['package_capabilities'].items()
            if 'support_profile' in cap
        )
        module = type('_SupportScope', (), {'SUPPORT_PROFILES': support_profiles})()
        legacy = DRIVER.split('run_oasis7_workspace_support_crate_tests() {', 1)[1].split('\n}', 1)[0]
        self.assertIn('run_cargo test -p oasis7_model_provider --all-targets', legacy)
        self.assertIn('run_cargo_clippy -p oasis7_model_provider --all-targets', legacy)
        # Independent old full entry is retained: profiles must cover every package
        # in it, not merely agree with their own inventory constant.
        self.assertEqual(set(module.SUPPORT_PROFILES),
                         set(re.findall(r'-p\s+([a-zA-Z0-9_]+)', legacy)) | {'oasis7_dev_test_worker'})
        self.assertNotIn('oasis7_custody_worker', legacy)
        self.assertIn('run_dev_test_worker_checks', legacy)
        # The Linux worker's executable and process/FD/regex integration tests
        # must run in the old full-inventory path, not just library tests.
        self.assertIn('run_cargo test -p oasis7_wasm_executor --features wasmtime --all-targets --locked', legacy)
        plan = dict(groups=['workspace_support'], scope='full',
                    workspace_support_profile_version=1,
                    workspace_support_profiles=list(module.SUPPORT_PROFILES))
        result = self.invoke('plan:' + json.dumps(plan))
        self.assertEqual(result.returncode, 0, result.stderr)
        for profile in module.SUPPORT_PROFILES:
            self.assertIn('+ support profile completed: ' + profile, result.stdout)
        for command in ['oasis7_wasm_executor --features wasmtime --all-targets --locked',
                        'oasis7_context --all-targets --locked',
                        'oasis7_secure_envelope --all-targets --locked',
                        'oasis7_local_signer --test context_cli --locked']:
            self.assertIn(command, result.stdout)

    def test_proto_frame_real_runner_requires_complete_doctest_receipts(self):
        # Stub only the actual process boundary, not run_cargo: this exercises
        # the hosted receipt validator separately from the dispatcher inventory.
        for summaries, expected in (
            ('running 1 test\ntest result: ok. 1 passed; 0 failed; 0 ignored;\n'
             'running 5 tests\ntest result: ok. 5 passed; 0 failed; 0 ignored;\n', 0),
            ('running 5 tests\ntest result: ok. 5 passed; 0 failed; 0 ignored;\n', 1),
            ('running 6 tests\ntest result: ok. 5 passed; 0 failed; 1 ignored;\n', 1),
            ('running 6 tests\ntest result: FAILED. 5 passed; 1 failed; 0 ignored;\n', 1),
            ('running 6 tests\ntest result: ok. 6 passed; 0 failed; 0 ignored;\n', 0),
            ('running 7 tests\ntest result: ok. 7 passed; 0 failed; 0 ignored;\n', 1),
            ('test result: ok. 6 passed; 0 failed; 0 ignored;\n', 1),
        ):
            with self.subTest(summaries=summaries):
                script = ('set -euo pipefail\nsource "$1"\n'
                          'run() { printf "%s" "$DOC_FIXTURE"; }\n')
                script += 'run_cargo test -p oasis7_proto --locked --doc\n'
                result = subprocess.run(
                    ['bash', '-c', script, 'test', str(ROOT / 'scripts/ci-tests.sh')],
                    text=True, capture_output=True,
                    env=dict(os.environ, OASIS7_LOCAL_CHECK='0', DOC_FIXTURE=summaries))
                self.assertEqual(result.returncode, expected, result.stdout + result.stderr)

    def test_old_trusted_plan_cannot_narrow_support(self):
        result = self.invoke('plan:' + json.dumps(dict(groups=['workspace_support'], scope='targeted')))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('support profile completed: wasm_module_observe', result.stdout)

    def test_same_plan_peer_groups_deduplicate_covered_support_profiles_while_keeping_unique_contracts(self):
        hosted_env = dict(os.environ, GITHUB_ACTIONS='true', RUNNER_OS='Linux',
                          RUNNER_ENVIRONMENT='github-hosted')
        hosted_env.pop('OASIS7_LOCAL_CHECK', None)
        parts = ['native-0', 'native-1', 'native-2', 'native-3']
        valid_costs = {
            'version': 1,
            'fallback_ms': 1000,
            'evidence': {
                'run_id': 1,
                'run_attempt': 1,
                'source_sha': 'a' * 40,
                'tested_sha': 'b' * 40,
                'policy_sha': 'c' * 40,
            },
            'harnesses': [{'package': 'oasis7_cas', 'target_kind': 'lib', 'target_name': 'oasis7_cas', 'variant': 'required', 'mode': 'batch', 'selector': '', 'elapsed_ms': 1000}],
        }
        valid_ordinary_contract = {
            'version': 1,
            'mode': 'artifact-v2',
            'candidate_container_eligible': False,
            'supports_universal_v2': True,
            'logical_harness_aliases': {},
            'artifact_partitions': parts,
            'partitions': parts,
            'required_wasm_packages': [],
            'required_host_docker_wasm_fixtures': [],
            'delegated_clippy': [],
            'deferred_cases': {},
        }
        targeted = dict(
            fast_plan_version=1,
            execution_profile='pr-fast',
            scope='targeted',
            test_policy_changed=False,
            groups=['oasis7_required', 'rust_baseline', 'pixel_world_bridge', 'workspace_support'],
            oasis7_required_packages=['oasis7_browser_game_client', 'oasis7_game_client'],
            oasis7_required_wasm_packages=[],
            ordinary_artifact_delivery_version=2,
            ordinary_artifact_partition_version=2,
            ordinary_universal_sharding_version=1,
            ordinary_harness_costs=valid_costs,
            ordinary_artifact_partitions=parts,
            ordinary_controls_in_rust_baseline_version=1,
            ordinary_clippy_group='rust_baseline',
            ordinary_wasm_group='rust_baseline',
            ordinary_partitions=parts,
            ordinary_execution_contract=valid_ordinary_contract,
            workspace_support_profile_version=1,
            workspace_support_profiles=[
                'oasis7_browser_game_client', 'oasis7_game_client', 'pixel_world_bridge',
            ],
            workspace_support_partition_version=1,
            workspace_support_partitions=['other'],
        )
        full = dict(
            fast_plan_version=1,
            execution_profile='pr-fast',
            scope='full',
            test_policy_changed=False,
            groups=['oasis7_required', 'rust_baseline', 'pixel_world_bridge', 'workspace_support'],
            ordinary_artifact_delivery_version=2,
            ordinary_artifact_partition_version=2,
            ordinary_universal_sharding_version=1,
            ordinary_harness_costs=valid_costs,
            ordinary_artifact_partitions=parts,
            ordinary_controls_in_rust_baseline_version=1,
            ordinary_clippy_group='rust_baseline',
            ordinary_wasm_group='rust_baseline',
            ordinary_partitions=parts,
            ordinary_execution_contract=valid_ordinary_contract,
            workspace_support_profile_version=1,
            workspace_support_profiles=['oasis7_agent_api'],
            workspace_support_partition_version=1,
            workspace_support_partitions=['other'],
        )
        for label, plan in (('targeted', targeted), ('full', full)):
            with self.subTest(label=label):
                result = self.invoke('plan:' + json.dumps(plan), environment=hosted_env)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertIn('clippy -p oasis7_browser_game_client --examples', result.stdout)
                self.assertNotIn('clippy -p oasis7_browser_game_client --all-targets', result.stdout)
                self.assertNotIn('cargo test -p oasis7_browser_game_client', result.stdout)
                self.assertIn('clippy -p oasis7_game_client --examples', result.stdout)
                self.assertNotIn('clippy -p oasis7_game_client --all-targets', result.stdout)
                self.assertIn('cargo check -p oasis7_game_client --no-default-features --all-targets --locked',
                              result.stdout)
                self.assertNotIn('cargo test -p oasis7_game_client --lib', result.stdout)
                self.assertNotIn('cargo test -p oasis7_game_client --test dev_test_cli', result.stdout)
                self.assertIn('cargo build -p oasis7_game_client --bin oasis7_game_client --locked',
                              result.stdout)
                self.assertIn('sudo -n timeout --signal=TERM --kill-after=5s 60s ' + sys.executable
                              + ' crates/oasis7_game_client/tests/fixtures/dev_test_local_linux.py '
                              'target/debug/oasis7_game_client', result.stdout)
                self.assertNotIn('cargo test -p pixel_world_bridge --lib', result.stdout)
                for profile in ('oasis7_browser_game_client', 'oasis7_game_client', 'pixel_world_bridge'):
                    self.assertIn('+ support profile completed: ' + profile, result.stdout)
        failed_fixture = self.invoke('plan:' + json.dumps(targeted), environment=hosted_env,
                                     fail_local_fixture=True)
        self.assertEqual(failed_fixture.returncode, 41, failed_fixture.stderr)
        self.assertNotIn('+ support profile completed: oasis7_game_client', failed_fixture.stdout)
        bad_runner = dict(hosted_env, RUNNER_OS='macOS')
        missing_isolation = self.invoke('plan:' + json.dumps(targeted), environment=bad_runner)
        self.assertEqual(missing_isolation.returncode, 2, missing_isolation.stderr)
        self.assertNotIn('+ support profile completed: oasis7_game_client', missing_isolation.stdout)

    def test_same_plan_deduplication_fails_closed_when_peer_coverage_is_incomplete_or_local(self):
        base_env = dict(os.environ, GITHUB_ACTIONS='')
        base_env.pop('OASIS7_LOCAL_CHECK', None)
        parts = ['native-0', 'native-1', 'native-2', 'native-3']
        valid_ordinary_contract = {
            'version': 1,
            'mode': 'artifact-v2',
            'candidate_container_eligible': False,
            'supports_universal_v2': True,
            'logical_harness_aliases': {},
            'artifact_partitions': parts,
            'partitions': parts,
            'required_wasm_packages': [],
            'required_host_docker_wasm_fixtures': [],
            'delegated_clippy': [],
            'deferred_cases': {},
        }
        base_plan = dict(
            fast_plan_version=1,
            execution_profile='pr-fast',
            scope='targeted',
            test_policy_changed=False,
            groups=['oasis7_required', 'rust_baseline', 'pixel_world_bridge', 'workspace_support'],
            oasis7_required_packages=['oasis7_chain_runtime', 'oasis7_browser_game_client', 'oasis7_game_client'],
            oasis7_required_wasm_packages=[],
            ordinary_artifact_delivery_version=2,
            ordinary_artifact_partition_version=2,
            ordinary_universal_sharding_version=1,
            ordinary_harness_costs={
                'version': 1,
                'fallback_ms': 1000,
                'evidence': {
                    'run_id': 1,
                    'run_attempt': 1,
                    'source_sha': 'a' * 40,
                    'tested_sha': 'b' * 40,
                    'policy_sha': 'c' * 40,
                },
                'harnesses': [{'package': 'oasis7_cas', 'target_kind': 'lib', 'target_name': 'oasis7_cas', 'variant': 'required', 'mode': 'batch', 'selector': '', 'elapsed_ms': 1000}],
            },
            ordinary_artifact_partitions=parts,
            ordinary_controls_in_rust_baseline_version=1,
            ordinary_clippy_group='rust_baseline',
            ordinary_wasm_group='rust_baseline',
            ordinary_partitions=parts,
            ordinary_execution_contract=valid_ordinary_contract,
            workspace_support_profile_version=1,
            workspace_support_profiles=[
                'oasis7_browser_game_client', 'oasis7_game_client', 'pixel_world_bridge',
            ],
            workspace_support_partition_version=1,
            workspace_support_partitions=['other'],
        )
        ordinary_negatives = (
            ('missing_oasis7_required', {'groups': ['rust_baseline', 'workspace_support']}),
            ('missing_rust_baseline', {'groups': ['oasis7_required', 'workspace_support']}),
            ('unselected_ordinary_pkg', {'oasis7_required_packages': ['oasis7_runtime']}),
            ('inline_mode', {'ordinary_execution': 'inline'}),
            ('fast_execution_v1', {'fast_execution_version': 1}),
            ('fast_targets', {'ordinary_fast_targets': []}),
            ('fast_inventory_v1', {'fast_test_inventory_version': 1}),
            ('case_prefix_v1', {'ordinary_case_prefix_contract_version': 1}),
            ('unit_test_v1', {'ordinary_unit_test_contract_version': 1}),
            ('missing_clippy_owner', {'ordinary_clippy_group': 'oasis7_required',
                                      'ordinary_partitions': ['native-0']}),
            ('missing_baseline_controls_v1', {'ordinary_controls_in_rust_baseline_version': 0}),
            ('inline_contract', {'ordinary_execution_contract': dict(valid_ordinary_contract, mode='inline')}),
            ('deferred_pkg', {'ordinary_execution_contract': dict(
                valid_ordinary_contract,
                deferred_cases={'oasis7_game_client': ['case_a'], 'oasis7_browser_game_client': ['case_b']},
            )}),
            ('policy_expanded', {'test_policy_changed': True, 'scope': 'full'}),
        )
        for label, override in ordinary_negatives:
            with self.subTest(label=label):
                result = self.invoke('plan:' + json.dumps(base_plan | override), environment=base_env)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertIn('clippy -p oasis7_browser_game_client --all-targets', result.stdout)
                self.assertIn('clippy -p oasis7_game_client --all-targets', result.stdout)
                expected_target = '--all-targets' if override.get('test_policy_changed') else '--lib'
                self.assertIn('cargo test -p oasis7_browser_game_client ' + expected_target, result.stdout)
                self.assertIn('cargo test -p oasis7_game_client ' + expected_target, result.stdout)
                self.assertIn('cargo test -p oasis7_game_client --test dev_test_cli --locked', result.stdout)
        pixel_missing = self.invoke(
            'plan:' + json.dumps(base_plan | {'groups': ['oasis7_required', 'rust_baseline', 'workspace_support']}),
            environment=base_env,
        )
        self.assertEqual(pixel_missing.returncode, 0, pixel_missing.stderr)
        self.assertIn('cargo test -p pixel_world_bridge --lib', pixel_missing.stdout)
        local_result = self.invoke('plan:' + json.dumps(base_plan),
                                   environment=dict(base_env, OASIS7_LOCAL_CHECK='1'))
        self.assertEqual(local_result.returncode, 0, local_result.stderr)
        self.assertIn('clippy -p oasis7_browser_game_client --all-targets', local_result.stdout)
        self.assertIn('cargo test -p oasis7_browser_game_client --lib', local_result.stdout)
        self.assertIn('clippy -p oasis7_game_client --all-targets', local_result.stdout)
        self.assertIn('cargo test -p oasis7_game_client --lib', local_result.stdout)
        self.assertIn('cargo test -p pixel_world_bridge --lib', local_result.stdout)


class ViewerChecks(unittest.TestCase):
    """Run the real Viewer dispatcher with two independent executable fixtures."""

    def viewer_fixture(self, directory, *, failing='', leak=False, timeout=False,
                       cancel=False, source_failure=False, local_entry=False):
        root = Path(directory)
        (root / 'bin').mkdir()
        (root / 'scripts').mkdir()
        (root / 'scripts/tests').mkdir()
        (root / 'dist').mkdir()
        (root / 'dist/current').write_text('stale')
        executable = f'''#!{sys.executable}
import json, os, pathlib, subprocess, sys, time
root = pathlib.Path(os.environ['VIEWER_FIXTURE_ROOT'])
role = pathlib.Path(sys.argv[0]).name
role = {{'npm': 'ui', 'build-viewer-software-safe.sh': 'build', 'node': 'smoke'}}[role]
if role == 'ui' and 'build:viewer:bundle' in sys.argv:
    role = 'visual'
if role == 'smoke' and len(sys.argv) > 1 and sys.argv[1].endswith('browser-functional-regression.mjs'):
    role = 'browser'
if role == 'smoke' and len(sys.argv) > 1 and sys.argv[1].endswith('viewer-local-output.mjs'):
    assert sys.argv[2:] == ['dist', 'release']
    print(str(root / 'dist/release'))
    raise SystemExit(0)
if role == 'build' and (root / 'build.complete').is_file():
    assert sys.argv[1:] == []
    role = 'canonical-build'
with (root / 'events.jsonl').open('a') as stream:
    stream.write(json.dumps([role, sys.argv[1:]]) + '\\n')
if role == 'canonical-build':
    assert (root / 'ui.complete').is_file() and (root / 'build.complete').is_file()
    assert (root / 'dist/current').read_text() == 'current'
    (root / 'dist/release').mkdir(exist_ok=True)
    (root / 'canonical.complete').write_text('complete')
    raise SystemExit(0)
if role in ('smoke', 'browser'):
    expected = ('crates/oasis7_viewer/scripts/viewer-auth-browser-security-smoke.mjs'
                if role == 'smoke' else 'crates/oasis7_viewer/scripts/browser-functional-regression.mjs')
    assert sys.argv[1:] == [expected] + (['--skip-build'] if role == 'browser' and {local_entry!r} else [])
    assert (root / 'ui.complete').is_file() and (root / 'build.complete').is_file()
    if {local_entry!r}: assert (root / 'visual.complete').is_file()
    assert (root / 'dist/current').read_text() == 'current'
    raise SystemExit(0)
if role == 'visual':
    assert sys.argv[1:] == ['--prefix', 'crates/oasis7_viewer', 'run', 'build:viewer:bundle', '--', '--mode', 'visual-test']
    assert (root / 'ui.complete').is_file() and (root / 'build.complete').is_file()
    (root / 'visual.complete').write_text('complete')
    raise SystemExit(0)
assert sys.argv[1:] == (['--prefix', 'crates/oasis7_viewer', 'run', 'test:ui'] + (['--', '--reporter=tap-flat'] if {local_entry!r} else []) if role == 'ui' else [])
(root / (role + '.started')).write_text('started')
other = 'build' if role == 'ui' else 'ui'
deadline = time.monotonic() + 3
while not (root / (other + '.started')).is_file():
    if time.monotonic() >= deadline:
        raise SystemExit('parallel peer did not start')
    time.sleep(.01)
time.sleep(float(os.environ.get('VIEWER_HOLD_SECONDS', '0')))
if role == os.environ.get('VIEWER_FAIL_ROLE'):
    raise SystemExit(17 if role == 'ui' else 19)
if role == 'ui' and os.environ.get('VIEWER_LEAK') == '1':
    # An intentionally detached, short-lived child must still be observed as
    # a leak after both direct commands exit zero. It cannot survive the fixture.
    subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(.4)'],
                     start_new_session=True)
if role == 'build':
    (root / 'dist/current').write_text('current')
(root / (role + '.complete')).write_text('complete')
if role == 'ui': print('TAP version 13\\n1..1\\nok 1 UI fixture assertions\\n# tests 1\\n# pass 1')
'''
        for path in (root / 'bin/npm', root / 'bin/node',
                     root / 'scripts/build-viewer-software-safe.sh'):
            path.write_text(executable)
            path.chmod(0o755)
        # The new real compiled HTTP suite has an isolated deterministic command
        # double here; the selected Viewer CI job still executes actual Vite/WASM
        # bytes and loopback HTTP assertions, not this supervisor fixture.
        (root / 'scripts/tests/release-web-startup.test.py').write_text('''import json, os, pathlib, sys
root = pathlib.Path(os.environ['VIEWER_FIXTURE_ROOT'])
assert len(sys.argv) == 3 and sys.argv[1] == '--compiled-viewer-dist'
output = pathlib.Path(sys.argv[2])
assert output.is_absolute()
assert output in (root / 'dist/release', root / 'crates/oasis7_viewer/dist')
assert (root / 'canonical.complete').is_file()
with (root / 'events.jsonl').open('a') as stream:
    stream.write(json.dumps(['http', sys.argv[1:]]) + '\\n')
print(json.dumps({'expected_count': 21, 'count_ok': True, 'passed': True}))
''')
        environment = dict(os.environ, VIEWER_FIXTURE_ROOT=str(root), VIEWER_FAIL_ROLE=failing,
                           VIEWER_LEAK='1' if leak else '0',
                           VIEWER_HOLD_SECONDS='.8' if timeout or cancel else '0',
                           VIEWER_SOURCE_FAIL='1' if source_failure else '0',
                           PATH=str(root / 'bin') + os.pathsep + os.environ['PATH'])
        if local_entry:
            environment.update(OASIS7_LOCAL_CHECK='1',
                               OASIS7_LOCAL_CHECK_COMMAND_RUNNER=str(ROOT / 'scripts/ci-local-check-command.py'),
                               OASIS7_LOCAL_CHECK_RUN_DIR=str(root),
                               OASIS7_LOCAL_CHECK_GROUP='viewer_js_required')
        interpreter = root / 'bin/fixture-python'
        interpreter.write_text(f'''#!{sys.executable}
import os, pathlib, sys
pathlib.Path(os.environ['VIEWER_FIXTURE_ROOT'], 'supervisor.pid').write_text(str(os.getpid()))
sys.argv = sys.argv[1:]
if {timeout!r}:
    sys.path.insert(0, {str(ROOT / 'scripts')!r})
    import ci_process_runner
    actual_run = ci_process_runner.run
    def short_deadline(*args, **kwargs):
        assert kwargs['timeout_seconds'] > 0
        kwargs['timeout_seconds'] = .1
        return actual_run(*args, **kwargs)
    ci_process_runner.run = short_deadline
exec(compile(sys.stdin.read(), '<viewer-driver>', 'exec'), {{'__name__': '__main__'}})
''')
        interpreter.chmod(0o755)
        script = '''set -euo pipefail
source "$1/ci-tests.sh"
driver_dir="$1"; ci_python="$2"; repo_root="$3"
viewer_dependency_preflight() { :; }
run() {
  case "$1" in
    ./scripts/tests/viewer-dependency-preflight.test.sh)
      [[ "$VIEWER_SOURCE_FAIL" != 1 ]] || return 23 ;;
    npm)
      if [[ "$*" == *test:ui* || "$*" == *build:viewer:bundle* ]]; then "$@"; fi ;;
    ./scripts/build-viewer-software-safe.sh) "$@" ;;
    node)
      if [[ "$*" == *viewer-auth-browser-security-smoke.mjs* || "$*" == *browser-functional-regression.mjs* ]]; then "$@"; fi ;;
    "$ci_python"|python3)
      if [[ "${2:-}" == - || "${2:-}" == scripts/tests/release-web-startup.test.py ]]; then "$@"; fi ;;
  esac
}
run_group viewer_js_required
'''
        arguments = ['bash', '-c', script, 'viewer-checks', str(ROOT / 'scripts'),
                     str(interpreter), str(root)]
        if cancel:
            process = subprocess.Popen(arguments, cwd=root, env=environment, text=True,
                                       stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            try:
                deadline = time.monotonic() + 5
                while not all((root / marker).is_file() for marker in
                              ('supervisor.pid', 'ui.started', 'build.started')):
                    if process.poll() is not None or time.monotonic() >= deadline:
                        self.fail('Viewer parallel supervisor did not start both branches')
                    time.sleep(.01)
                os.kill(int((root / 'supervisor.pid').read_text()), signal.SIGTERM)
                stdout, stderr = process.communicate(timeout=10)
                result = subprocess.CompletedProcess(arguments, process.returncode, stdout, stderr)
            finally:
                if process.poll() is None:
                    process.kill()
                    process.communicate(timeout=10)
        else:
            result = subprocess.run(arguments, cwd=root, env=environment,
                                    text=True, capture_output=True, timeout=15)
        event_path = root / 'events.jsonl'
        events = [json.loads(line) for line in event_path.read_text().splitlines()] if event_path.exists() else []
        return result, events

    def test_viewer_ui_and_build_overlap_before_security_smoke(self):
        with tempfile.TemporaryDirectory(prefix='oasis7-viewer-parallel-') as directory:
            result, events = self.viewer_fixture(directory)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertCountEqual([role for role, _ in events], ['ui', 'build', 'browser', 'smoke', 'canonical-build', 'http'])
        self.assertEqual([role for role, _ in events][-2:], ['canonical-build', 'http'])

    def test_viewer_ui_failure_cannot_be_overwritten_by_successful_build(self):
        with tempfile.TemporaryDirectory(prefix='oasis7-viewer-parallel-') as directory:
            result, events = self.viewer_fixture(directory, failing='ui')
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertNotIn('smoke', [role for role, _ in events])

    def test_viewer_failed_build_does_not_smoke_stale_dist(self):
        with tempfile.TemporaryDirectory(prefix='oasis7-viewer-parallel-') as directory:
            result, events = self.viewer_fixture(directory, failing='build')
            self.assertEqual((Path(directory) / 'dist/current').read_text(), 'stale')
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertNotIn('smoke', [role for role, _ in events])

    def test_viewer_contract_failure_stops_before_parallel_children(self):
        with tempfile.TemporaryDirectory(prefix='oasis7-viewer-parallel-') as directory:
            result, events = self.viewer_fixture(directory, source_failure=True)
        self.assertEqual(result.returncode, 23, result.stdout + result.stderr)
        self.assertEqual(events, [])

    def test_viewer_timeout_cannot_reach_security_smoke(self):
        with tempfile.TemporaryDirectory(prefix='oasis7-viewer-parallel-') as directory:
            result, events = self.viewer_fixture(directory, timeout=True)
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn('"timeout": true', result.stdout)
        self.assertNotIn('smoke', [role for role, _ in events])

    def test_viewer_cancellation_cannot_reach_security_smoke(self):
        with tempfile.TemporaryDirectory(prefix='oasis7-viewer-parallel-') as directory:
            result, events = self.viewer_fixture(directory, cancel=True)
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn('"cancelled": true', result.stdout)
        self.assertNotIn('smoke', [role for role, _ in events])

    def test_viewer_zero_exit_with_detached_child_cannot_reach_security_smoke(self):
        with tempfile.TemporaryDirectory(prefix='oasis7-viewer-parallel-') as directory:
            result, events = self.viewer_fixture(directory, leak=True)
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn('"leaked_processes": true', result.stdout)
        self.assertNotIn('smoke', [role for role, _ in events])

    def test_local_viewer_reuses_the_finished_production_build_and_records_atomic_commands(self):
        with tempfile.TemporaryDirectory(prefix='oasis7-viewer-local-') as directory:
            result, events = self.viewer_fixture(directory, local_entry=True)
            commands = [json.loads(path.read_text()) for path in (Path(directory) / 'commands').glob('*.json')]
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertCountEqual([role for role, _ in events], ['ui', 'build', 'visual', 'browser', 'smoke', 'canonical-build', 'http'])
        self.assertEqual([role for role, _ in events][-5:], ['visual', 'browser', 'smoke', 'canonical-build', 'http'])
        self.assertEqual(len(commands), 2, 'the outer supervisor must not duplicate nested UI/build records')
        self.assertEqual(sum(command['tests_executed'] for command in commands), 1)
        self.assertTrue(all(command['status'] == 'passed' for command in commands))

    def test_local_viewer_build_failure_and_cancellation_stop_all_browser_consumers(self):
        for options in [dict(failing='build'), dict(cancel=True), dict(timeout=True)]:
            with self.subTest(options=options), tempfile.TemporaryDirectory(prefix='oasis7-viewer-local-') as directory:
                result, events = self.viewer_fixture(directory, local_entry=True, **options)
            self.assertNotEqual(result.returncode, 0, result.stderr)
            self.assertFalse(set(['visual', 'browser', 'smoke']) & {role for role, _ in events})

    def test_viewer_gha_tiering_handles_two_parent_pr_merges_push_and_fail_closed_full_scopes(self):
        spec = importlib.util.spec_from_file_location('viewer_cmd_contract', ROOT / 'scripts/ci-local-check-command.py')
        local_cmd = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(local_cmd)
        expected_fast_suffix = f"|{local_cmd.REQUIRED_VIEWER_BFR_CASES_CSV}|{local_cmd.REQUIRED_VIEWER_BFR_VIEWPORTS_CSV}"

        with tempfile.TemporaryDirectory(prefix='oasis7-viewer-gha-tier-') as directory:
            root = Path(directory)
            repo = root / 'repo'
            repo.mkdir()
            git_env = dict(
                os.environ,
                GIT_AUTHOR_NAME='CI',
                GIT_AUTHOR_EMAIL='ci@example.invalid',
                GIT_COMMITTER_NAME='CI',
                GIT_COMMITTER_EMAIL='ci@example.invalid',
            )
            subprocess.run(['git', 'init', '-q'], cwd=repo, env=git_env, check=True)
            for rel in (
                'Cargo.lock',
                'crates/oasis7_browser_game_client/src/lib.rs',
                'crates/oasis7_viewer/viewer.html',
                'crates/oasis7_viewer/viewer_base.css',
                'crates/oasis7_viewer/software_safe_src/orthogonal_browser_outbox.js',
                'crates/oasis7_viewer/software_safe_src/world_feed_panel.jsx',
            ):
                p = repo / rel
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text('// base\n')
            subprocess.run(['git', 'add', '-A'], cwd=repo, env=git_env, check=True)
            subprocess.run(['git', 'commit', '-qm', 'base'], cwd=repo, env=git_env, check=True)
            base_sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=repo, text=True).strip()

            # Main advances sensitive files (Cargo.lock, Rust client, CSS) after base_sha
            (repo / 'Cargo.lock').write_text('# main advanced\n')
            (repo / 'crates/oasis7_browser_game_client/src/lib.rs').write_text('// main rust\n')
            (repo / 'crates/oasis7_viewer/viewer_base.css').write_text('/* main css */\n')
            subprocess.run(['git', 'add', '-A'], cwd=repo, env=git_env, check=True)
            subprocess.run(['git', 'commit', '-qm', 'main-advance'], cwd=repo, env=git_env, check=True)
            target_sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=repo, text=True).strip()

            def make_pr_merge(rel_path, *, merge_tamper=None):
                subprocess.run(['git', 'checkout', '-q', base_sha], cwd=repo, env=git_env, check=True)
                p = repo / rel_path
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text(f'// pr change {rel_path}\n')
                subprocess.run(['git', 'add', rel_path], cwd=repo, env=git_env, check=True)
                subprocess.run(['git', 'commit', '-qm', 'pr-head'], cwd=repo, env=git_env, check=True)
                src_sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=repo, text=True).strip()
                subprocess.run(['git', 'checkout', '-q', target_sha], cwd=repo, env=git_env, check=True)
                if merge_tamper is None:
                    subprocess.run(['git', 'merge', '--no-ff', '-qm', 'pr-merge', src_sha],
                                   cwd=repo, env=git_env, check=True)
                else:
                    subprocess.run(['git', 'merge', '--no-ff', '--no-commit', '-q', src_sha],
                                   cwd=repo, env=git_env, check=True)
                    tp = repo / merge_tamper
                    tp.parent.mkdir(parents=True, exist_ok=True)
                    tp.write_text('// merge conflict tamper\n')
                    subprocess.run(['git', 'add', merge_tamper], cwd=repo, env=git_env, check=True)
                    subprocess.run(['git', 'commit', '-qm', 'pr-merge-tampered'],
                                   cwd=repo, env=git_env, check=True)
                merge_sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=repo, text=True).strip()
                return src_sha, merge_sha

            event_file = root / 'event.json'
            probe_script = '''set -euo pipefail
source "$1/ci-tests.sh"
driver_dir="$1"; repo_root="$2"; tier="${3:-required}"
resolve_oasis7_viewer_js_tiers
'''

            def resolve_tier(*, event_name, event_payload, range_base, tested_sha,
                             ci_scope='targeted', tier_arg='required', extra_env=None):
                event_file.write_text(json.dumps(event_payload))
                env = {
                    k: v for k, v in os.environ.items()
                    if not k.startswith(('GITHUB_', 'OASIS7_')) and k != 'CI_SCOPE'
                }
                env.update(
                    GITHUB_ACTIONS='true',
                    GITHUB_EVENT_NAME=event_name,
                    GITHUB_EVENT_PATH=str(event_file),
                    CI_SCOPE=ci_scope,
                    OASIS7_PRODUCT_DOC_BASE=range_base,
                    OASIS7_PRODUCT_DOC_HEAD=tested_sha,
                    OASIS7_VIEWER_TIER_PYTHON=sys.executable,
                )
                if extra_env:
                    env.update(extra_env)
                completed = subprocess.run(
                    ['bash', '-c', probe_script, 'viewer-tier-probe',
                     str(ROOT / 'scripts'), str(repo), tier_arg],
                    cwd=repo, env=env, text=True, capture_output=True, timeout=30,
                )
                self.assertEqual(completed.returncode, 0, completed.stdout + completed.stderr)
                return completed.stdout.strip()

            # 1) 2-parent PR merge touching only non-orthogonal, non-BFR-core UI file
            src1, merge1 = make_pr_merge('crates/oasis7_viewer/software_safe_src/world_feed_panel.jsx')
            pr_event1 = {'pull_request': {'base': {'sha': base_sha}, 'head': {'sha': src1}}}
            self.assertEqual(
                resolve_tier(event_name='pull_request', event_payload=pr_event1,
                             range_base=base_sha, tested_sha=merge1),
                'deferred|required' + expected_fast_suffix,
            )

            # 2) Full scopes / periodic-full / force-full / wrong HEAD all fail closed to full|full||
            for bad_label, kwargs in (
                ('scope_full', dict(ci_scope='full')),
                ('scope_explicit_full', dict(ci_scope='explicit-full')),
                ('tier_full', dict(tier_arg='full')),
                ('force_full_superset', dict(extra_env={'OASIS7_FORCE_FULL_VIEWER_TIER': '1'})),
                ('wrong_tested_head', dict(tested_sha=base_sha)),
                ('wrong_source_parent', dict(event_payload={'pull_request': {'base': {'sha': base_sha}, 'head': {'sha': target_sha}}})),
                ('non_ancestor_pr_base', dict(event_payload={'pull_request': {'base': {'sha': src1}, 'head': {'sha': src1}}})),
                ('invalid_policy_changed_env', dict(extra_env={'OASIS7_CI_TEST_POLICY_CHANGED': 'unexpected'})),
            ):
                with self.subTest(fail_closed=bad_label):
                    call_kwargs = dict(
                        event_name='pull_request',
                        event_payload=pr_event1,
                        range_base=base_sha,
                        tested_sha=merge1,
                    )
                    call_kwargs.update(kwargs)
                    self.assertEqual(resolve_tier(**call_kwargs), 'full|full||')
            self.assertEqual(
                resolve_tier(
                    event_name='pull_request',
                    event_payload=pr_event1,
                    range_base=base_sha,
                    tested_sha=merge1,
                    extra_env={'OASIS7_CI_TEST_POLICY_CHANGED': 'true'},
                ),
                'full|full' + expected_fast_suffix,
            )

            # 3) Merge commit altering orthogonal JS or viewer.html relative to target_sha escalates fail-closed
            src_t1, merge_t1 = make_pr_merge(
                'crates/oasis7_viewer/software_safe_src/world_feed_panel.jsx',
                merge_tamper='crates/oasis7_viewer/software_safe_src/orthogonal_browser_outbox.js',
            )
            self.assertEqual(
                resolve_tier(
                    event_name='pull_request',
                    event_payload={'pull_request': {'base': {'sha': base_sha}, 'head': {'sha': src_t1}}},
                    range_base=base_sha,
                    tested_sha=merge_t1,
                ),
                'full|required' + expected_fast_suffix,
            )
            src_t2, merge_t2 = make_pr_merge(
                'crates/oasis7_viewer/software_safe_src/world_feed_panel.jsx',
                merge_tamper='crates/oasis7_viewer/viewer.html',
            )
            self.assertEqual(
                resolve_tier(
                    event_name='pull_request',
                    event_payload={'pull_request': {'base': {'sha': base_sha}, 'head': {'sha': src_t2}}},
                    range_base=base_sha,
                    tested_sha=merge_t2,
                ),
                'deferred|full' + expected_fast_suffix,
            )

            # 3b) Unattested .rs change in GHA fails closed for test_policy_changed -> full|full;
            # explicit OASIS7_CI_TEST_POLICY_CHANGED=false allows full|required
            src_rs, merge_rs = make_pr_merge('crates/oasis7_browser_game_client/src/session.rs')
            pr_event_rs = {'pull_request': {'base': {'sha': base_sha}, 'head': {'sha': src_rs}}}
            self.assertEqual(
                resolve_tier(
                    event_name='pull_request',
                    event_payload=pr_event_rs,
                    range_base=base_sha,
                    tested_sha=merge_rs,
                ),
                'full|full' + expected_fast_suffix,
            )
            self.assertEqual(
                resolve_tier(
                    event_name='pull_request',
                    event_payload=pr_event_rs,
                    range_base=base_sha,
                    tested_sha=merge_rs,
                    extra_env={'OASIS7_CI_TEST_POLICY_CHANGED': 'false'},
                ),
                'full|required' + expected_fast_suffix,
            )

            # 4) Linear main-fast push range
            subprocess.run(['git', 'checkout', '-q', target_sha], cwd=repo, env=git_env, check=True)
            (repo / 'crates/oasis7_viewer/software_safe_src/world_feed_panel.jsx').write_text('// push ui\n')
            subprocess.run(['git', 'add', '-A'], cwd=repo, env=git_env, check=True)
            subprocess.run(['git', 'commit', '-qm', 'push-ui'], cwd=repo, env=git_env, check=True)
            push_head = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=repo, text=True).strip()
            self.assertEqual(
                resolve_tier(
                    event_name='push',
                    event_payload={'before': target_sha, 'after': push_head},
                    range_base=target_sha,
                    tested_sha=push_head,
                ),
                'deferred|required' + expected_fast_suffix,
            )
            # Widened range_base back to base_sha includes main's Cargo.lock + Rust + CSS advance -> full|full
            self.assertEqual(
                resolve_tier(
                    event_name='push',
                    event_payload={'before': target_sha, 'after': push_head},
                    range_base=base_sha,
                    tested_sha=push_head,
                ),
                'full|full' + expected_fast_suffix,
            )


class MaterializedDualContractAndZeroEngineImportTests(unittest.TestCase):
    def test_executors_run_without_ci_engine_or_planner_across_s2_and_s4_matrix(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            scripts = root / 'scripts'
            scripts.mkdir()
            for name in ('ci-test-artifacts.py', 'ci-required-scope.json',
                         'find-python-with-module.sh', 'viewer-dependency-preflight.sh'):
                shutil.copyfile(ROOT / 'scripts' / name, scripts / name)
            # Physically omit scripts/ci_engine/ and scripts/plan-rust-required-scope.py.
            self.assertFalse((scripts / 'ci_engine').exists())
            self.assertFalse((scripts / 'plan-rust-required-scope.py').exists())
            marker = '  run_group "$group"\n'
            driver = DRIVER.replace(marker, '  run_cargo() { printf "cargo %s\\n" "$*"; if [[ "$*" == "test -p oasis7_proto --locked --doc" ]]; then echo "running 1 test"; echo "test result: ok. 1 passed; 0 failed; 0 ignored;"; echo "running 4 tests"; echo "test result: ok. 4 passed; 0 failed; 0 ignored;"; fi; }\n  run_cargo_clippy() { :; }\n' + marker)
            (scripts / 'ci-tests.sh').write_text(driver, encoding='utf-8')

            # 1. Test ci-test-artifacts.py S2 -> S5 fail-closed rejection and S5 direct contract read.
            import importlib.util
            spec = importlib.util.spec_from_file_location('sandbox_artifacts', scripts / 'ci-test-artifacts.py')
            art = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(art)
            s2_plan = {'groups': ['oasis7_required'], 'scope': 'targeted', 'execution_profile': 'pr-fast',
                       'fast_plan_version': 1, 'check_inventory_version': 1,
                       'source_sha': 'a' * 40, 'tested_sha': 'a' * 40, 'policy_sha': 'a' * 40,
                       'test_policy_changed': False, 'oasis7_required_wasm_packages': ['oasis7_agent_api']}
            with self.assertRaisesRegex(ValueError, 'missing required ordinary_execution_contract v1'):
                art.resolve_ordinary_execution_contract(s2_plan)
            s5_plan = dict(s2_plan, ordinary_execution_contract={
                'version': 1, 'mode': 'artifact-v2', 'supports_universal_v2': True,
                'candidate_container_eligible': False, 'artifact_partitions': ['compact'],
                'partitions': ['all'], 'logical_harness_aliases': {},
                'required_wasm_packages': ['oasis7_agent_api'], 'required_host_docker_wasm_fixtures': [],
                'deferred_cases': {}, 'delegated_clippy': [],
            })
            self.assertFalse(art.ordinary_candidate_image_eligible(s5_plan))
            self.assertEqual(art.required_wasm_packages(s5_plan), ['oasis7_agent_api'])
            with self.assertRaises(ValueError):
                art.resolve_ordinary_execution_contract(dict(s2_plan, ordinary_execution_contract={'version': 99}))
            with self.assertRaises(ValueError):
                art.resolve_ordinary_execution_contract(dict(s5_plan, ordinary_execution='inline'))

            # 2. Test ci-tests.sh --support-plan-file: S2 -> S5 fail-closed rejected; S5 -> S5 succeeds without planner/ci_engine.
            s2_support = {'groups': ['workspace_support'], 'scope': 'targeted',
                          'workspace_support_profile_version': 1,
                          'workspace_support_profiles': ['oasis7_proto', 'oasis7_game_client'],
                          'workspace_support_partition_version': 1, 'workspace_support_partitions': ['other']}
            s2_pf = root / 'S2_S5.json'
            s2_pf.write_text(json.dumps(s2_support), encoding='utf-8')
            s2_res = subprocess.run(
                ['bash', str(scripts / 'ci-tests.sh'), 'required', '--group', 'workspace_support',
                 '--support-plan-file', str(s2_pf), '--support-partition', 'other', '--support-execution', 'image'],
                cwd=root, text=True, capture_output=True)
            self.assertNotEqual(s2_res.returncode, 0, 'S2 plan without workspace_support_execution_contract must fail-closed in S5')
            self.assertIn('missing required workspace_support_execution_contract v1', s2_res.stderr)

            s5_support = dict(s2_support, workspace_support_execution_contract={
                'version': 1, 'selected_profiles': ['oasis7_game_client', 'oasis7_proto'],
                'partitions': {'custody': [], 'other': ['oasis7_game_client', 'oasis7_proto']},
                'host_profiles': ['oasis7_game_client'], 'image_profiles': ['oasis7_proto'],
                'expanded_targets_by_profile': {}, 'complete_features_by_profile': {},
                'wasm_compile_checks': {},
            })
            s5_pf = root / 'S5_S5.json'
            s5_pf.write_text(json.dumps(s5_support), encoding='utf-8')
            s5_res = subprocess.run(
                ['bash', str(scripts / 'ci-tests.sh'), 'required', '--group', 'workspace_support',
                 '--support-plan-file', str(s5_pf), '--support-partition', 'other', '--support-execution', 'image'],
                cwd=root, text=True, capture_output=True)
            self.assertEqual(s5_res.returncode, 0, f'S5->S5: {s5_res.stdout}{s5_res.stderr}')
            self.assertIn('+ support profile: oasis7_proto', s5_res.stdout)
            self.assertNotIn('+ support profile: oasis7_game_client', s5_res.stdout)


if __name__ == '__main__':
    unittest.main()
