#!/usr/bin/env python3
"""Self-contained portable cache, local check driver, and workerd fault capture workflow contract tests."""
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import textwrap
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
RAW_WORKFLOW = (ROOT / '.github/workflows/rust.yml').read_text()
CONFIG = json.loads((ROOT / 'scripts/ci-required-scope.json').read_text())


def workflow_jobs(workflow):
    jobs = dict(re.findall(r'^  ([a-z][a-z0-9_-]*):\n(.*?)(?=^  [a-z][a-z0-9_-]*:|\Z)',
                          workflow.split('\njobs:\n', 1)[1], re.M | re.S))
    anchors = {}
    for job in jobs.values():
        match = re.search(r'^    steps: &([a-z0-9-]+)\n(.*)', job, re.M | re.S)
        if match:
            assert match[1] not in anchors, 'duplicate step sequence anchor'
            anchors[match[1]] = match[2]
    jobs = {name: re.sub(r'^    steps: &[a-z0-9-]+\n', '    steps:\n',
                        re.sub(r'^    steps: \*([a-z0-9-]+)\n',
                               lambda match: '    steps:\n' + anchors[match[1]], job, flags=re.M), flags=re.M)
            for name, job in jobs.items()}
    # Resolve individual step aliases as well as complete step sequences. Keep
    # the old observation alias opaque: contracts inspect that step separately.
    definitions = re.findall(
        r'^      - &([a-z0-9-]+)\n(.*?)(?=^      - |^\S|^  [a-z]|\Z)',
        workflow, re.M | re.S)
    step_anchors = dict(definitions)
    assert len(step_anchors) == len(definitions), 'duplicate step anchor'
    assert not set(step_anchors).intersection(anchors), 'ambiguous step anchor'
    known_steps = set(step_anchors)
    step_anchors.pop('engineering-job-observation', None)
    for name, body in step_anchors.items():
        assert body.startswith('        '), f'invalid step anchor {name}'
        step_anchors[name] = '      - ' + body.removeprefix('        ')
    for name, job in jobs.items():
        for alias in re.findall(r'^      - \*([a-z0-9-]+)\n', job, re.M):
            assert alias in known_steps, f'undefined step alias {alias}'
        job = re.sub(r'^      - &([a-z0-9-]+)\n(.*?)(?=^      - |\Z)',
                     lambda match: step_anchors.get(match[1], match[0]), job, flags=re.M | re.S)
        jobs[name] = re.sub(r'^      - \*([a-z0-9-]+)\n',
                           lambda match: step_anchors.get(match[1], match[0]), job, flags=re.M)
    return jobs


def workflow_contract_view(workflow):
    """Use each job's actual steps for both positive contracts and mutations."""
    header = workflow.split('\njobs:\n', 1)[0]
    return header + '\njobs:\n' + ''.join(
        '  ' + name + ':\n' + body.rstrip('\n') + '\n\n'
        for name, body in workflow_jobs(workflow).items())


WORKFLOW = workflow_contract_view(RAW_WORKFLOW)
JOBS = workflow_jobs(WORKFLOW)


def validate_custody_tools(node):
    if re.search(r'^    container:', node, re.M):
        if (not re.search(r'^    container:\n      image: ghcr\.io/nil-studio/oasis7/ci-build@sha256:[0-9a-f]{64}$',
                          node, re.M)
                or 'gdb --version && gcc --version && pkg-config --version' not in node
                or 'scripts/ci-apt-install.py' in node or 'apt-get ' in node):
            raise ValueError('custody image requires a pinned digest and preinstalled GDB tools')
    elif '-- gdb gcc pkg-config' not in node:
        raise ValueError('custody host runner requires GDB tools')


def validate_workerd_capture(node, summary):
    validate_custody_tools(node)
    run = next((line for line in node.splitlines() if 'ci-custody-platform.py run ' in line), '')
    validate = next((line for line in summary.splitlines() if 'ci-custody-platform.py validate ' in line), '')
    if '--capture-workerd-faults' not in run or '--capture-workerd-faults' not in validate:
        raise ValueError('client-abuse capture must be produced and consumed by the selected run')
    steps = re.findall(r'^      - .*?(?=^      - |\Z)', node, re.M | re.S)
    contracts = [step for step in steps if 'ci-custody-workerd-gdb-contracts.py' in step]
    if (len(contracts) != 1 or 'if: matrix.shard == 0' not in contracts[0]
            or "OASIS7_REQUIRE_GDB_TESTS: '1'" not in contracts[0]
            or '--failfast GdbContracts' not in contracts[0]
            or 'continue-on-error' in contracts[0]):
        raise ValueError('standard GDB process contracts must actually run on the hosted consumer')
    uploads = [step for step in steps if 'name: custody-workerd-fault-' in step]
    if (len(uploads) != 1 or 'if: always()' not in uploads[0]
            or not re.search(r'^        timeout-minutes: 5$', uploads[0], re.M)
            or 'continue-on-error' in uploads[0]
            or 'name: custody-workerd-fault-${{ github.run_id }}-${{ github.run_attempt }}-${{ matrix.shard }}' not in uploads[0]
            or 'overwrite:' in uploads[0]
            or '/workerd-fault/records.jsonl' not in uploads[0]
            or '/workerd-fault/report.json' not in uploads[0]
            or '/workerd-fault-attempt-1/records.jsonl' not in uploads[0]
            or '/workerd-fault-attempt-1/report.json' not in uploads[0]
            or '/client-abuse.integration.test.mjs.log' not in uploads[0]
            or '/client-abuse.integration.test.mjs.attempt-1.log' not in uploads[0]):
        raise ValueError('workerd failure evidence must survive later attempts')


class PortableCacheContainers(unittest.TestCase):
    def authority(self):
        import importlib.util
        spec = importlib.util.spec_from_file_location('portable_workflow_authority', ROOT / 'scripts/tests/ci-workflow.test.py')
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        return module

    def test_both_jobs_use_finite_containers_and_remove_the_mixed_launcher(self):
        jobs = workflow_jobs((ROOT / '.github/workflows/rust-cache.yml').read_text())
        self.assertNotIn('worker-build-cache', jobs)
        authority = self.authority()
        for kind, name in (('browser', 'browser-archive-cache'),):
            job = jobs[name]
            self.assertIn('    container:', job)
            authority.portable_cache_container_layout(job, kind)
            self.assertNotIn('BASH_ENV', job)
            self.assertNotIn('portable-cache-image', job)
            self.assertNotIn('actions/cache/save@', job)
            self.assertNotIn('actions/cache/restore@', job)
            self.assertNotIn('env:\n          GITHUB_WORKSPACE:', job)
        self.assertFalse((ROOT / 'scripts/ci-portable-cache-container.py').exists())

    def test_original_admission_output_and_save_guards_are_the_only_writers(self):
        jobs = workflow_jobs((ROOT / '.github/workflows/rust-cache.yml').read_text())
        authority = self.authority()
        authority.browser_archive_cache_writer(jobs['browser-archive-cache'])
        for kind, name in (('browser', 'browser-archive-cache'),):
            job = jobs[name]
            for before, after in [('--user 1001:1001', '--user 0:0'),
                                  ('/home/runner/work/_temp:/home/runner/work/_temp', '/:/home/runner/work/_temp'),
                                  ('operation: restore', 'operation: lookup'),
                                  ('outputs.upload_bound_bytes', 'outputs.unbounded')]:
                self.assertIn(before, job)
                with self.subTest(kind=kind, before=before), self.assertRaises(AssertionError):
                    authority.portable_cache_container_layout(job.replace(before, after), kind)

    def test_direct_tool_commands_preserve_real_failure_without_startup_interception(self):
        jobs = workflow_jobs((ROOT / '.github/workflows/rust-cache.yml').read_text())
        browser = ('python3 scripts/ci-browser-deps.py fetch --component fonts-noto-cjk '
                   '--cache-base /home/runner/work/_temp/oasis7-browser-archives\n')
        self.assertIn('        run: ' + browser, jobs['browser-archive-cache'])
        with tempfile.TemporaryDirectory() as name:
            root = Path(name).resolve()
            stub = root / 'python3'
            stub.write_text('#!/bin/sh\nprintf "<%s>\\n" "$@"\nexit "${FIXTURE_EXIT:-0}"\n')
            stub.chmod(0o755)
            for code in (0, 19):
                env = dict(PATH=str(root) + ':' + os.environ['PATH'], HOME=str(root), FIXTURE_EXIT=str(code))
                result = subprocess.run(['bash', '-e', '-c', browser + 'echo reached\n'],
                                        env=env, capture_output=True, text=True)
                self.assertEqual(result.returncode, code, result.stderr)
                self.assertEqual('reached' in result.stdout, code == 0)



class LocalCheckDriverContract(unittest.TestCase):
    """Exercise the real driver functions and Git inputs without a Rust build."""

    def shell(self, command, *, cwd=ROOT, **environment):
        script = ('set -euo pipefail\nci_python=' + shlex.quote(sys.executable)
                  + '\nsource ' + shlex.quote(str(ROOT / 'scripts/ci-tests.sh'))
                  + '\n' + command)
        return subprocess.run(['bash', '-c', script], cwd=cwd, text=True,
                              capture_output=True, env=dict(os.environ,
                              **({'OASIS7_LOCAL_CHECK': '0', 'GIT_OPTIONAL_LOCKS': '0'} | environment)))

    def runner(self, directory):
        directory = Path(directory)
        runner = directory / 'command runner.py'
        runner.write_text(
            'import json, os, pathlib, subprocess, sys\n'
            'assert sys.argv[1] == "--"\n'
            'path = pathlib.Path(os.environ["OASIS7_LOCAL_CHECK_RUN_DIR"]) / "command.json"\n'
            'path.write_text(json.dumps(sys.argv[2:]))\n'
            'raise SystemExit(subprocess.run(sys.argv[2:]).returncode)\n')
        return dict(OASIS7_LOCAL_CHECK='1', OASIS7_LOCAL_CHECK_COMMAND_RUNNER=str(runner),
                    OASIS7_LOCAL_CHECK_RUN_DIR=str(directory))

    def test_command_runner_preserves_python_resolution_arguments_and_failures(self):
        with tempfile.TemporaryDirectory() as directory:
            environment = self.runner(directory)
            argument = 'space $() "quote"\nnext line'
            program = 'import json,sys; print(json.dumps(sys.argv[1:])); sys.exit(int(sys.argv[1]))'
            for code in (0, 37):
                with self.subTest(code=code):
                    command = 'run python3 -c ' + shlex.quote(program)
                    command += ' ' + str(code) + ' ' + shlex.quote(argument) + '\necho reached-next-command\n'
                    result = self.shell(command, **environment)
                    self.assertEqual(result.returncode, code, result.stderr)
                    recorded = json.loads((Path(directory) / 'command.json').read_text())
                    self.assertEqual(recorded, [sys.executable, '-c', program, str(code), argument])
                    self.assertIn(json.dumps([str(code), argument]), result.stdout)
                    self.assertEqual('reached-next-command' in result.stdout, code == 0)

    def test_normal_driver_does_not_use_local_runner(self):
        result = self.shell('run python3 -c "print(12345)"\n',
                            OASIS7_LOCAL_CHECK_COMMAND_RUNNER='/missing/runner.py')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('12345', result.stdout)

    def test_local_runner_requires_existing_absolute_paths(self):
        with tempfile.TemporaryDirectory() as directory:
            environment = self.runner(directory)
            for invalid in ({'OASIS7_LOCAL_CHECK_COMMAND_RUNNER': 'relative.py'},
                            {'OASIS7_LOCAL_CHECK_COMMAND_RUNNER': '/missing/runner.py'},
                            {'OASIS7_LOCAL_CHECK_RUN_DIR': 'relative'},
                            {'OASIS7_LOCAL_CHECK_RUN_DIR': '/missing/reports'}):
                with self.subTest(invalid=invalid):
                    result = self.shell('run python3 -c "print(12345)"\n', **(environment | invalid))
                    self.assertEqual(result.returncode, 2, result.stderr)
                    self.assertFalse((Path(directory) / 'command.json').exists())

    def test_local_cargo_locks_stay_before_test_and_clippy_arguments(self):
        recorder = 'run() { "$ci_python" -c \'import json,sys; print(json.dumps(sys.argv[1:]))\' "$@"; }\n'
        commands = ('run_cargo test -p fixture -- --ignored\n'
                    'run_cargo test --locked -p fixture -- --locked\n'
                    'run_cargo_clippy -p fixture\n'
                    'run_cargo fmt --all -- --check\n')
        for mode in ('0', '1'):
            for verbose in ('0', '1'):
                with self.subTest(mode=mode, verbose=verbose):
                    result = self.shell(recorder + commands, OASIS7_LOCAL_CHECK=mode, CI_VERBOSE=verbose)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    rows = [json.loads(line) for line in result.stdout.splitlines()]
                    cargo_prefix = ['env', '-u', 'RUSTC_WRAPPER', 'cargo']
                    verbose_args = ['--verbose'] if verbose == '1' else []
                    lock = ['--locked'] if mode == '1' else []
                    self.assertEqual(rows[0], cargo_prefix + verbose_args +
                                     ['test', *lock, '-p', 'fixture', '--', '--ignored'])
                    self.assertEqual(rows[1], cargo_prefix + verbose_args +
                                     ['test', '--locked', '-p', 'fixture', '--', '--locked'])
                    self.assertEqual(rows[2], cargo_prefix + ['clippy', *verbose_args, *lock,
                                     '-p', 'fixture', '--', '-D', 'warnings', '-D',
                                     'clippy::correctness', '-D', 'clippy::suspicious'])
                    self.assertEqual(rows[3], cargo_prefix + verbose_args + ['fmt', '--all', '--', '--check'])

    def test_local_cargo_deny_requires_the_installed_exact_version_without_installing(self):
        cases = [('1', None), ('1', '0.0.0'), ('1', '0.19.9'), ('0', None), ('0', '0.0.0')]
        for mode, version in cases:
            with self.subTest(mode=mode, version=version), tempfile.TemporaryDirectory() as directory:
                directory = Path(directory)
                scripts, binaries, report = (directory / name for name in ('scripts', 'bin', 'report'))
                for path in (scripts, binaries, report):
                    path.mkdir()
                for name in ('bash', 'env', 'awk', 'python3'):
                    (binaries / name).symlink_to(shutil.which(name))
                helper = scripts / 'ensure-cargo-deny.sh'
                helper.write_bytes((ROOT / 'scripts/ensure-cargo-deny.sh').read_bytes())
                helper.chmod(0o755)
                # Only unrelated validators are fixture no-ops. The real driver,
                # command receipt runner and unmodified provisioning helper run.
                for name in ('tests/check-rustsec-ignore-baseline.test.sh', 'check-rustsec-ignore-baseline.sh'):
                    path = scripts / name
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_text('#!/bin/sh\nexit 0\n')
                    path.chmod(0o755)
                cargo = binaries / 'cargo'
                cargo.write_text('#!/bin/sh\nprintf "%s\\n" "$*" >> "$CARGO_CALLS"\n'
                                 'if [ "$1" = install ]; then printf attempted > "$INSTALL_LOG"; fi\n')
                cargo.chmod(0o755)
                if version is not None:
                    deny = binaries / 'cargo-deny'
                    deny.write_text('#!/bin/sh\nprintf "cargo-deny ' + version + '\\n"\n')
                    deny.chmod(0o755)
                result = self.shell('run_rustsec_advisory_check\nprintf "after-ci=%s\\n" "$CI"\n',
                    cwd=directory, PATH=str(binaries), CI='false', CARGO_DENY_VERSION='0.0.0',
                    OASIS7_LOCAL_CHECK=mode, OASIS7_LOCAL_CHECK_GROUP='rust_baseline',
                    OASIS7_LOCAL_CHECK_COMMAND_RUNNER=str(ROOT / 'scripts/ci-local-check-command.py'),
                    OASIS7_LOCAL_CHECK_RUN_DIR=str(report), INSTALL_LOG=str(directory / 'installed'),
                    CARGO_CALLS=str(directory / 'cargo-calls'))
                passed = mode == '0' or version == '0.19.9'
                self.assertEqual(result.returncode, 0 if passed else 1, result.stdout + result.stderr)
                self.assertEqual((directory / 'installed').exists(), mode == '0' and version is None)
                if mode == '1':
                    receipts = [json.loads(path.read_text()) for path in (report / 'commands').glob('*.json')]
                    ensures = [row for row in receipts if any(arg.endswith('/ensure-cargo-deny.sh') for arg in row['argv'])]
                    self.assertEqual(len(ensures), 1)
                    self.assertEqual(ensures[0]['argv'], ['env', 'CI=true', 'CARGO_DENY_VERSION=0.19.9',
                                                        './scripts/ensure-cargo-deny.sh'])
                    self.assertEqual(ensures[0]['exit_code'], 0 if passed else 127)
                    self.assertEqual(ensures[0]['status'], 'passed' if passed else 'failed')
                    if not passed:
                        self.assertIn('cargo-deny 0.19.9 is required in CI', result.stdout)
                        self.assertFalse((directory / 'cargo-calls').exists())
                else:
                    self.assertFalse((report / 'commands').exists())
                    if version is None:
                        self.assertIn('install cargo-deny --version 0.0.0 --locked',
                                      (directory / 'cargo-calls').read_text())
                if passed:
                    self.assertIn('after-ci=false', result.stdout)

    def test_rustsec_advisories_non_blocking_in_pr_ci_and_blocking_in_full_ci(self):
        rust_wf = (ROOT / '.github/workflows/rust.yml').read_text()
        full_wf = (ROOT / '.github/workflows/rust-full.yml').read_text()
        rust_baseline = rust_wf.split('\n  rust-baseline:\n', 1)[1].split('\n  rust-architecture:\n', 1)[0]
        full_baseline = full_wf.split('\n  rust-baseline:\n', 1)[1].split('\n  rust-architecture:\n', 1)[0]
        self.assertIn('OASIS7_RUSTSEC_ADVISORY_NON_BLOCKING: "1"', rust_baseline)
        self.assertIn('OASIS7_RUSTSEC_ADVISORY_NON_BLOCKING: "0"', full_baseline)

        cases = [
            # (tier, non_blocking_env, fail_check, expect_rc, expect_warning)
            ('required', '1', 'advisories', 0, True),
            ('required', '1', 'bans', 1, False),
            ('required', '0', 'advisories', 1, False),
            ('required', None, 'advisories', 1, False),
            ('full', '1', 'advisories', 1, False),
            ('full-standard', '1', 'advisories', 1, False),
        ]
        for tier, non_blocking, fail_check, expect_rc, expect_warning in cases:
            with self.subTest(tier=tier, non_blocking=non_blocking, fail_check=fail_check):
                with tempfile.TemporaryDirectory() as directory:
                    directory = Path(directory)
                    scripts, binaries = directory / 'scripts', directory / 'bin'
                    scripts.mkdir()
                    binaries.mkdir()
                    for name in ('bash', 'env', 'awk', 'python3'):
                        (binaries / name).symlink_to(shutil.which(name))
                    for name in (
                        'tests/check-rustsec-ignore-baseline.test.sh',
                        'check-rustsec-ignore-baseline.sh',
                        'ensure-cargo-deny.sh',
                    ):
                        path = scripts / name
                        path.parent.mkdir(parents=True, exist_ok=True)
                        path.write_text('#!/bin/sh\nexit 0\n')
                        path.chmod(0o755)
                    cargo = binaries / 'cargo'
                    cargo.write_text(
                        '#!/bin/sh\n'
                        'printf "%s\\n" "$*" >> "$CARGO_CALLS"\n'
                        'for arg in "$@"; do\n'
                        '  if [ "$arg" = "$FAIL_CHECK" ]; then exit 1; fi\n'
                        'done\n'
                    )
                    cargo.chmod(0o755)
                    extra_env = dict(
                        PATH=str(binaries),
                        CARGO_CALLS=str(directory / 'cargo-calls'),
                        FAIL_CHECK=fail_check,
                    )
                    if non_blocking is not None:
                        extra_env['OASIS7_RUSTSEC_ADVISORY_NON_BLOCKING'] = non_blocking
                    result = self.shell(
                        f'tier={tier}\nrun_rustsec_advisory_check\n',
                        cwd=directory,
                        **extra_env,
                    )
                    self.assertEqual(result.returncode, expect_rc, result.stdout + result.stderr)
                    calls = (directory / 'cargo-calls').read_text().splitlines()
                    self.assertIn('deny --locked --all-features check bans', calls)
                    if fail_check != 'bans':
                        self.assertIn('deny --locked --all-features check advisories', calls)
                    self.assertEqual('::warning ' in result.stderr, expect_warning, result.stderr)

    def test_local_standalone_lockfile_inspection_locks_root_metadata_too(self):
        with tempfile.TemporaryDirectory() as directory:
            directory = Path(directory)
            repo = self.repository(directory)
            tool = repo / 'tools/demo'
            tool.mkdir(parents=True)
            (tool / 'Cargo.toml').write_text('[package]\nname="demo"\nversion="0.1.0"\n')
            (tool / 'Cargo.lock').write_text('version = 4\n')
            self.git(repo, 'add', 'tools')
            binaries = directory / 'bin'
            binaries.mkdir()
            cargo = binaries / 'cargo'
            cargo.write_text('#!' + sys.executable + '\nimport json,os,sys\n'
                'with open(os.environ["CALLS"], "a") as log: log.write(json.dumps(sys.argv[1:])+"\\n")\n'
                'if sys.argv[1] == "locate-project": print(os.environ["TOOL_MANIFEST"])\n'
                'else: print(json.dumps({"packages":[], "workspace_members":[]}))\n')
            cargo.chmod(0o755)
            calls = directory / 'calls'
            before = self.identity(repo)
            for mode in ('0', '1'):
                calls.unlink(missing_ok=True)
                result = subprocess.run(['bash', str(ROOT / 'scripts/check-standalone-tool-lockfiles.sh')],
                    text=True, capture_output=True, env=dict(os.environ, PATH=str(binaries) + os.pathsep + os.environ['PATH'],
                    OASIS7_LOCAL_CHECK=mode, OASIS7_STANDALONE_TOOL_REPO_ROOT=str(repo),
                    OASIS7_CI_RUN_RUST_BASELINE='true', GIT_OPTIONAL_LOCKS='0', CALLS=str(calls),
                    TOOL_MANIFEST=str(tool / 'Cargo.toml')))
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                metadata = [args for args in map(json.loads, calls.read_text().splitlines()) if args[0] == 'metadata']
                self.assertEqual(len(metadata), 2)
                self.assertEqual('--locked' in metadata[0], mode == '1')
                self.assertIn('--locked', metadata[1])
                self.assertEqual(self.identity(repo), before)

    def repository(self, directory):
        repo = Path(directory) / 'repo'
        repo.mkdir()
        self.git(repo, 'init', '-q')
        self.git(repo, 'config', 'user.name', 'Local checks fixture')
        self.git(repo, 'config', 'user.email', 'fixture@example.invalid')
        (repo / 'tracked.txt').write_text('clean\n')
        (repo / '.gitignore').write_text('ignored/\n')
        self.git(repo, 'add', '.')
        self.git(repo, 'commit', '-qm', 'Base fixture')
        return repo

    @staticmethod
    def git(repo, *args):
        return subprocess.check_output(['git', '-C', str(repo), *args], stderr=subprocess.PIPE,
                                       env=dict(os.environ, GIT_OPTIONAL_LOCKS='0')).decode().strip()

    def identity(self, repo):
        return (self.git(repo, 'rev-parse', 'HEAD'), (repo / '.git/index').read_bytes(),
                {str(path.relative_to(repo)): path.read_bytes() for path in repo.rglob('*')
                 if path.is_file() and '.git' not in path.relative_to(repo).parts})

    def test_local_baseline_checks_each_whitespace_origin_without_mutation(self):
        # Isolate unrelated baseline checks; execute the actual Git/Python checks.
        script = '''run() {
  if [[ "$1" == git || ( "$1" == "$ci_python" &&
        ( "${2:-}" == - || "${3:-}" == "$driver_dir/check-governance-hygiene-whitespace.py" ) ) ]]; then
    "$@"
  fi
}
run_product_doc_governance_check() { :; }
run_required_gate_checks
'''
        for case in ('committed', 'staged-cancelled', 'unstaged', 'untracked',
                     'untracked-clean', 'untracked-binary', 'ignored'):
            with self.subTest(case=case), tempfile.TemporaryDirectory() as directory:
                repo = self.repository(directory)
                base = self.git(repo, 'rev-parse', 'HEAD')
                if case in ('committed', 'staged-cancelled', 'unstaged'):
                    (repo / 'tracked.txt').write_text('bad trailing whitespace  \n')
                    if case != 'unstaged':
                        self.git(repo, 'add', 'tracked.txt')
                    if case == 'committed':
                        self.git(repo, 'commit', '-qm', 'Changed fixture')
                    elif case == 'staged-cancelled':
                        (repo / 'tracked.txt').write_text('clean\n')
                else:
                    path = repo / ('ignored/file.txt' if case == 'ignored' else 'new file\nname.txt')
                    path.parent.mkdir(exist_ok=True)
                    path.write_bytes(b'clean\n' if case == 'untracked-clean' else
                                     b'\0binary  \n' if case == 'untracked-binary' else b'bad  \n')
                before = self.identity(repo)
                result = self.shell(script, cwd=repo, OASIS7_LOCAL_CHECK='1',
                                    driver_dir=str(ROOT / 'scripts'),
                                    OASIS7_PRODUCT_DOC_BASE=base,
                                    OASIS7_PRODUCT_DOC_HEAD=self.git(repo, 'rev-parse', 'HEAD'))
                passed = case in ('untracked-clean', 'untracked-binary', 'ignored')
                self.assertEqual(result.returncode == 0, passed, result.stdout + result.stderr)
                self.assertEqual(self.identity(repo), before)
                if not passed:
                    self.assertIn('trailing whitespace', result.stdout)

    def test_windows_local_paths_include_untracked_and_preserve_nul_boundaries(self):
        for name, valid in [('new:invalid.txt', False), ('line\nbreak.txt', False),
                            ('tab\tname.txt', False), ('new file 中文.txt', True),
                            ('ignored/NUL.txt', True)]:
            with self.subTest(name=name), tempfile.TemporaryDirectory() as directory:
                repo = self.repository(directory)
                (repo / 'scripts').mkdir()
                checker = repo / 'scripts/check-windows-paths.sh'
                checker.write_bytes((ROOT / 'scripts/check-windows-paths.sh').read_bytes())
                path = repo / name
                path.parent.mkdir(exist_ok=True)
                path.write_text('input\n')
                before = self.identity(repo)
                for mode, expected in [('0', True), ('1', valid)]:
                    result = subprocess.run(['bash', str(checker)], cwd=repo, text=True,
                        capture_output=True, env=dict(os.environ, OASIS7_LOCAL_CHECK=mode,
                                                       GIT_OPTIONAL_LOCKS='0'))
                    self.assertEqual(result.returncode == 0, expected, result.stdout + result.stderr)
                self.assertEqual(self.identity(repo), before)


class RustCacheIdempotencyTests(unittest.TestCase):
    @staticmethod
    def load_module():
        import importlib.util
        path = ROOT / 'scripts/ci-rust-cache-idempotency.py'
        spec = importlib.util.spec_from_file_location('ci_rust_cache_idempotency', path)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        return module

    def test_same_sha_schedule_skips_only_with_recent_run_and_active_cache(self):
        from datetime import datetime, timezone
        mod = self.load_module()
        sha = 'a' * 40
        now = datetime(2026, 12, 2, 12, 0, 0, tzinfo=timezone.utc)

        class FakeApi:
            def __init__(self, responses):
                self.responses = responses
                self.calls = []

            def get_json(self, path):
                self.calls.append(path)
                for prefix, payload in self.responses.items():
                    if path.startswith(prefix):
                        if isinstance(payload, Exception):
                            raise payload
                        return payload
                raise AssertionError(f'unexpected path: {path}')

        recent_run = {
            'id': 100,
            'head_sha': sha,
            'event': 'schedule',
            'conclusion': 'success',
            'updated_at': '2026-12-02T08:00:00Z',
        }
        stale_run = dict(recent_run, id=99, updated_at='2026-12-01T11:00:00Z')
        self_run = dict(recent_run, id=200)
        dispatch_run = dict(recent_run, id=101, event='workflow_dispatch')

        # Hit: recent successful schedule run + active cache entry -> skip=True
        api_hit = FakeApi({
            '/actions/workflows/rust-cache.yml/runs': {'workflow_runs': [self_run, recent_run]},
            '/actions/caches': {'total_count': 1, 'actions_caches': [{'key': 'v0-rust-ci-shared-native-trusted-v4-x'}]},
        })
        skip, reason = mod.evaluate_idempotency(
            event_name='schedule', ref='refs/heads/main', repository='nil-studio/oasis7',
            head_sha=sha, run_id='200', token='secret-token', key_prefix='ci-shared-native-trusted-v4',
            now=now, api_factory=lambda r, t: api_hit,
        )
        self.assertTrue(skip)
        self.assertEqual(reason, 'same-sha-warm-cache-hit')
        self.assertEqual(len(api_hit.calls), 2)
        self.assertIn('key=v0-rust-ci-shared-native-trusted-v4&', api_hit.calls[1])

        # Already prefixed with v0-rust- -> does not double-prefix
        api_prefixed = FakeApi({
            '/actions/workflows/rust-cache.yml/runs': {'workflow_runs': [recent_run]},
            '/actions/caches': {'total_count': 1, 'actions_caches': [{'key': 'v0-rust-ci-shared-native-trusted-v4-x'}]},
        })
        skip, reason = mod.evaluate_idempotency(
            event_name='schedule', ref='refs/heads/main', repository='nil-studio/oasis7',
            head_sha=sha, run_id='200', token='secret-token', key_prefix='v0-rust-ci-shared-native-trusted-v4',
            now=now, api_factory=lambda r, t: api_prefixed,
        )
        self.assertTrue(skip)
        self.assertEqual(reason, 'same-sha-warm-cache-hit')
        self.assertEqual(len(api_prefixed.calls), 2)
        self.assertIn('key=v0-rust-ci-shared-native-trusted-v4&', api_prefixed.calls[1])
        self.assertNotIn('v0-rust-v0-rust-', api_prefixed.calls[1])

        # Evicted cache: recent run exists, but total_count == 0 -> skip=False
        api_evicted = FakeApi({
            '/actions/workflows/rust-cache.yml/runs': {'workflow_runs': [recent_run]},
            '/actions/caches': {'total_count': 0, 'actions_caches': []},
        })
        skip, reason = mod.evaluate_idempotency(
            event_name='schedule', ref='refs/heads/main', repository='nil-studio/oasis7',
            head_sha=sha, run_id='200', token='secret-token', key_prefix='ci-shared-native-trusted-v4',
            now=now, api_factory=lambda r, t: api_evicted,
        )
        self.assertFalse(skip)
        self.assertEqual(reason, 'cache-entry-missing')

        # Stale, self-only, or non-schedule prior runs -> skip=False
        for runs in ([], [self_run], [stale_run], [dispatch_run]):
            api_no_run = FakeApi({'/actions/workflows/rust-cache.yml/runs': {'workflow_runs': runs}})
            skip, reason = mod.evaluate_idempotency(
                event_name='schedule', ref='refs/heads/main', repository='nil-studio/oasis7',
                head_sha=sha, run_id='200', token='secret-token', key_prefix='ci-shared-native-trusted-v4',
                now=now, api_factory=lambda r, t: api_no_run,
            )
            self.assertFalse(skip)
            self.assertEqual(reason, 'no-recent-success-run')

        # Non-schedule event, non-main ref, or missing token -> skip=False without API calls
        for kwargs, expected_reason in [
            ({'event_name': 'workflow_dispatch'}, 'non-schedule-event:workflow_dispatch'),
            ({'ref': 'refs/heads/topic'}, 'non-main-ref'),
            ({'token': ''}, 'missing-token'),
        ]:
            params = dict(event_name='schedule', ref='refs/heads/main', repository='nil-studio/oasis7',
                          head_sha=sha, run_id='200', token='secret-token', key_prefix='k', now=now,
                          api_factory=lambda r, t: (_ for _ in ()).throw(AssertionError('should not call API')))
            params.update(kwargs)
            skip, reason = mod.evaluate_idempotency(**params)
            self.assertFalse(skip)
            self.assertEqual(reason, expected_reason)

        # API error fails open with exit 0 and writes GITHUB_OUTPUT
        api_err = FakeApi({'/actions/workflows/rust-cache.yml/runs': mod.IdempotencyError('http-503')})
        with tempfile.TemporaryDirectory() as tmp:
            out_file = Path(tmp) / 'github_output.txt'
            old_env = os.environ.copy()
            try:
                os.environ.update({
                    'GITHUB_EVENT_NAME': 'schedule',
                    'GITHUB_REF': 'refs/heads/main',
                    'GITHUB_REPOSITORY': 'nil-studio/oasis7',
                    'GITHUB_SHA': sha,
                    'GITHUB_RUN_ID': '200',
                    'GITHUB_TOKEN': 'ghs_do_not_leak',
                    'GITHUB_OUTPUT': str(out_file),
                })
                rc = mod.main(['--key-prefix', 'ci-shared-native-trusted-v4'], api_factory=lambda r, t: api_err)
            finally:
                os.environ.clear()
                os.environ.update(old_env)
            self.assertEqual(rc, 0)
            content = out_file.read_text(encoding='utf-8')
            self.assertIn('skip=false\n', content)
            self.assertIn('reason=fail-open:http-503\n', content)
            self.assertNotIn('ghs_do_not_leak', content)

    def test_rust_cache_workflow_wires_idempotency_for_heavy_schedule_jobs(self):
        import re
        text = (ROOT / '.github/workflows/rust-cache.yml').read_text(encoding='utf-8')
        jobs_section = text.split('\njobs:\n', 1)[1]
        for job_name in ('rust-image-native-cache', 'rust-image-component-cache', 'web-wasm-cache', 'windows-qualification-cache'):
            match = re.search(rf'^  {re.escape(job_name)}:\n(.*?)(?=^  [a-z][a-z0-9-]*:\n|\Z)', jobs_section, re.M | re.S)
            self.assertIsNotNone(match, job_name)
            job = match.group(1)
            self.assertIn('id: cache-idempotency\n', job)
            self.assertIn('GITHUB_TOKEN: ${{ github.token }}\n', job)
            self.assertIn('scripts/ci-rust-cache-idempotency.py --key-prefix', job)
            self.assertIn("steps.cache-idempotency.outputs.skip != 'true'", job)

    def test_windows_qualification_cache_writer_and_readonly_pr_readers_match(self):
        cache_jobs = workflow_jobs((ROOT / '.github/workflows/rust-cache.yml').read_text(encoding='utf-8'))
        writer = cache_jobs['windows-qualification-cache']
        self.assertIn("github.ref == 'refs/heads/main' && github.workflow_sha == github.sha", writer)
        self.assertIn('runs-on: windows-2022', writer)
        self.assertIn('shared-key: ci-rust-windows-qualification-v1', writer)
        self.assertIn('env-vars: CARGO CC CFLAGS CXX CMAKE RUST', writer)
        self.assertIn('OASIS7_DEPENDENCY_CACHE_FAMILY: windows-qualification', writer)
        self.assertIn("save-if: ${{ job.status == 'success' && steps.dependency-cache-tools.outputs.guard_ready == 'true' && github.ref == 'refs/heads/main' && github.workflow_sha == github.sha }}", writer)
        rust_jobs = workflow_jobs((ROOT / '.github/workflows/rust.yml').read_text(encoding='utf-8'))
        for reader_name in ('windows-local-wal', 'windows-client-libraries'):
            with self.subTest(reader=reader_name):
                reader = rust_jobs[reader_name]
                self.assertIn('save-if: false', reader)
                self.assertIn('shared-key: ci-rust-windows-qualification-v1', reader)
                self.assertIn('env-vars: CARGO CC CFLAGS CXX CMAKE RUST', reader)
                self.assertIn('CARGO_TERM_COLOR: never', reader)

    def test_rust_cache_warmup_covers_all_wasm32_architecture_roots_and_windows_client_libraries(self):
        cache_jobs = workflow_jobs((ROOT / '.github/workflows/rust-cache.yml').read_text(encoding='utf-8'))
        # 1. Every wasm32-unknown-unknown root in cargo-dev-architecture.json must be warmed in ci-rust-build.
        arch_cfg = json.loads((ROOT / 'scripts/cargo-dev-architecture.json').read_text(encoding='utf-8'))
        expected_wasm32 = {
            root['name']
            for rule in arch_cfg.get('rules', [])
            if any(p.get('target') == 'wasm32-unknown-unknown' for p in rule.get('profiles', []))
            for root in rule.get('roots', [])
            if isinstance(root, dict) and isinstance(root.get('name'), str)
        }
        self.assertTrue(expected_wasm32, 'expected non-empty wasm32-unknown-unknown architecture roots')
        native_writer = cache_jobs['rust-image-native-cache']
        warmed_wasm32 = set()
        for line in native_writer.splitlines():
            if '--target wasm32-unknown-unknown' in line:
                warmed_wasm32.update(re.findall(r'(?:-p|--package)\s+([a-z0-9_]+)', line))
        self.assertEqual(
            sorted(expected_wasm32 - warmed_wasm32), [],
            'rust-cache.yml rust-image-native-cache is missing wasm32-unknown-unknown warmup for architecture roots',
        )
        # 2. Every package qualified by windows-client-libraries must be warmed in windows-qualification-cache.
        rust_jobs = workflow_jobs((ROOT / '.github/workflows/rust.yml').read_text(encoding='utf-8'))
        win_client_job = rust_jobs['windows-client-libraries']
        loop_match = re.search(r'for package in ([^;]+); do', win_client_job)
        self.assertIsNotNone(loop_match, 'expected package loop in windows-client-libraries')
        expected_win_client = set(loop_match.group(1).split())
        win_writer = cache_jobs['windows-qualification-cache']
        warmed_win = set(re.findall(r'(?:-p|--package)\s+([a-z0-9_]+)', win_writer))
        self.assertEqual(
            sorted(expected_win_client - warmed_win), [],
            'rust-cache.yml windows-qualification-cache is missing warmup for Windows client library packages',
        )
        # 3. Every third-party crate in the Cargo.lock closure of host rust-architecture build roots
        #    must be covered by warmed host packages in rust-image-native-cache (prevents cold-compiling
        #    stacks like libp2p / hickory / async-openai inside every PR's rust-architecture job).
        expected_host_roots = {
            root['name']
            for rule in arch_cfg.get('rules', [])
            if any(p.get('target', 'host') == 'host' and p.get('build', True) for p in rule.get('profiles', []))
            for root in rule.get('roots', [])
            if isinstance(root, dict) and isinstance(root.get('name'), str)
        }
        warmed_host = set()
        for line in native_writer.splitlines():
            if 'cargo ' in line and '--target wasm32-unknown-unknown' not in line:
                warmed_host.update(re.findall(r'(?:-p|--package)\s+([a-z0-9_]+)', line))
        import tomllib
        lock = tomllib.loads((ROOT / 'Cargo.lock').read_text(encoding='utf-8'))
        by_name = {}
        workspace_crates = set()
        for pkg in lock.get('package', []):
            name = pkg['name']
            by_name.setdefault(name, []).append(pkg)
            if 'source' not in pkg:
                workspace_crates.add(name)

        def third_party_closure(roots):
            seen = set()
            stack = list(roots)
            while stack:
                cur = stack.pop()
                if cur in seen:
                    continue
                seen.add(cur)
                for entry in by_name.get(cur, ()):
                    for dep in entry.get('dependencies', ()):
                        dep_name = dep.split()[0]
                        if dep_name not in seen:
                            stack.append(dep_name)
            return seen - workspace_crates

        missing_host_3p = sorted(third_party_closure(expected_host_roots) - third_party_closure(warmed_host))
        self.assertEqual(
            missing_host_3p, [],
            'rust-cache.yml rust-image-native-cache is missing third-party warmup coverage for host architecture roots',
        )

        # 4. Feature-aware architecture profile parity: every required profile in
        #    cargo-dev-architecture.json that either (a) disables non-empty default features or
        #    (b) enables explicit crate features must have an exact feature/target/mode warmup in
        #    rust-image-native-cache so feature-divergent Cargo fingerprints never cold-compile on PRs.
        import shlex
        crate_features = {}
        for ct in sorted((ROOT / 'crates').glob('*/Cargo.toml')):
            doc = tomllib.loads(ct.read_text(encoding='utf-8'))
            pname = doc.get('package', {}).get('name')
            if pname:
                crate_features[pname] = doc.get('features', {})

        def canonical_feats(pkg_name, default_features, feat_list):
            fmap = crate_features.get(pkg_name, {})
            active = set(feat_list)
            if default_features and 'default' in fmap:
                active.add('default')
            changed = True
            while changed:
                changed = False
                for f in list(active):
                    for sub in fmap.get(f, ()):
                        if '/' not in sub and not sub.startswith('dep:') and sub in fmap and sub not in active:
                            active.add(sub)
                            changed = True
            active.discard('default')
            return tuple(sorted(active))

        warmed_profiles = set()
        for raw_ln in native_writer.splitlines():
            ln = raw_ln.strip()
            if not ln.startswith('env -u RUSTC_WRAPPER cargo '):
                continue
            toks = shlex.split(ln)
            ci = toks.index('cargo')
            sub = toks[ci + 1]
            pkgs, feats, no_def, tgt, has_tests = [], [], False, 'host', False
            has_prod = False
            idx = ci + 2
            while idx < len(toks):
                tok = toks[idx]
                if tok in ('-p', '--package'):
                    pkgs.append(toks[idx + 1])
                    idx += 2
                elif tok == '--features':
                    feats.extend(x for x in toks[idx + 1].split(',') if x)
                    idx += 2
                elif tok == '--no-default-features':
                    no_def = True
                    idx += 1
                elif tok == '--target':
                    tgt = toks[idx + 1]
                    idx += 2
                elif tok == '--tests':
                    has_tests = True
                    idx += 1
                elif tok in ('--lib', '--bins'):
                    has_prod = True
                    idx += 1
                else:
                    idx += 1
            modes = set()
            if sub == 'test' or has_tests:
                modes.update(('test', 'production'))
            if has_prod or (not has_tests and sub == 'check'):
                modes.add('production')
            for p in pkgs:
                cf = canonical_feats(p, not no_def, feats)
                for m in modes:
                    warmed_profiles.add((p, tgt, cf, m))

        missing_feature_profiles = []
        for rule in arch_cfg.get('rules', []):
            req_ids = set(rule.get('required_profiles') or [p['id'] for p in rule.get('profiles', [])])
            for prof in rule.get('profiles', []):
                if prof.get('id') not in req_ids or not prof.get('build', True):
                    continue
                tgt = prof.get('target', 'host')
                df = prof.get('default_features', True)
                pfeats = prof.get('features', [])
                pmode = 'test' if prof.get('mode') == 'test' else 'production'
                for root_ent in rule.get('roots', []):
                    if not isinstance(root_ent, dict) or root_ent.get('source') is not None:
                        continue
                    pkg_name = root_ent['name']
                    has_non_empty_default = bool(crate_features.get(pkg_name, {}).get('default'))
                    needs_exact = bool(pfeats) or (not df and has_non_empty_default)
                    if not needs_exact:
                        continue
                    cf = canonical_feats(pkg_name, df, pfeats)
                    if (pkg_name, tgt, cf, pmode) not in warmed_profiles:
                        missing_feature_profiles.append((rule['key'], pkg_name, tgt, df, pfeats, pmode))

        self.assertEqual(
            missing_feature_profiles, [],
            'rust-cache.yml rust-image-native-cache is missing feature-specific architecture profile warmups',
        )


if __name__ == '__main__':
    unittest.main()
