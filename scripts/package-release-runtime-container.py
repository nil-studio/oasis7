#!/usr/bin/env python3
"""Run the original package core/support gates as UID1001 in their fixed tool image."""
import argparse
import contextlib
import importlib.util
import json
import os
from pathlib import Path
import platform
import re
import stat
import subprocess
import sys
import tomllib
import tempfile

IMAGE = ('ghcr.io/nil-studio/oasis7/ci-rust-package-runtime@sha256:'
         'bcd9594800f20b3cbf015cfb0a2b7ee521ba4433e06961516e392f2664783adf')
IMAGE_SOURCE = 'dd693d14fd8e40aeddaab0e798af3d37d1fb941e'
IMAGE_INPUTS = tuple('docker/ci-base/package-runtime/' + name for name in
                     ('Dockerfile', 'build.sh', 'artifacts.json', 'prepare.py', 'smoke.py'))
ROOT = Path('/home/runner/work/oasis7/oasis7')
CONTROL = Path('/opt/oasis7-package-gate')
HOME = Path('/home/runner')
CARGO = HOME / '.cargo'
UID, GID = 1001, 1001
ROLES = {'core', 'support'}
SHA = re.compile(r'[0-9a-f]{40}')
FIXTURE = 'crates/oasis7_game_client/tests/fixtures/dev_test_local_linux.py'
TOOLS = ('package-release-runtime-container.py', 'ci-test-artifacts.py',
         'ci-run-isolated-game-client-fixture.py')
TOOLCHAIN = {'channel': '1.96.0', 'components': ['rustfmt', 'clippy'],
             'targets': ['wasm32-unknown-unknown']}
BUSINESS_EXEC = r'''
import json,os,sys
from pathlib import Path
status=dict(line.split(':',1) for line in Path('/proc/self/status').read_text().splitlines() if ':' in line)
assert list(map(int,status['Uid'].split())) == [1001]*4
assert list(map(int,status['Gid'].split())) == [1001]*4
expected=[] if sys.argv[1] == '-' else [int(sys.argv[1])]
assert sorted(os.getgroups()) == expected
assert all(int(status[name].strip(),16) == 0 for name in ('CapInh','CapPrm','CapEff','CapBnd','CapAmb'))
assert status['NoNewPrivs'].strip() == '1'
print(json.dumps(dict(package_business_uid=1001,groups=expected,capabilities_zero=True,no_new_privs=True)),flush=True)
os.execv('./scripts/ci-tests.sh',['./scripts/ci-tests.sh',*sys.argv[2:]])
'''


def git(*args):
    return subprocess.check_output(['git', '--no-pager', *args], timeout=20, stderr=subprocess.PIPE)


def blob(source, name):
    entry = git('ls-tree', source, '--', name).decode().strip().split('\t')
    if (len(entry) != 2 or entry[1] != name
            or entry[0].split()[:2] not in (['100644', 'blob'], ['100755', 'blob'])):
        raise ValueError('package gate input is not one regular Git blob: ' + name)
    return git('show', source + ':' + name)


def qualified_context(source, env):
    if (not SHA.fullmatch(source) or source != env.get('GITHUB_WORKFLOW_SHA')
            or source != env.get('GITHUB_SHA') or any(env.get(key) != value for key, value in {
                'GITHUB_REPOSITORY': 'nil-studio/oasis7', 'GITHUB_ACTIONS': 'true',
                'RUNNER_ENVIRONMENT': 'github-hosted', 'RUNNER_OS': 'Linux',
                'RUNNER_ARCH': 'X64',
            }.items())):
        return False
    workflow = env.get('GITHUB_WORKFLOW_REF')
    if env.get('GITHUB_EVENT_NAME') == 'workflow_dispatch':
        return env.get('GITHUB_REF') == 'refs/heads/main' and workflow in {
            f'nil-studio/oasis7/.github/workflows/{name}-packages.yml@refs/heads/main'
            for name in ('release', 'mainnet')}
    ref = env.get('GITHUB_REF', '')
    return (env.get('GITHUB_EVENT_NAME') == 'push' and ref.startswith('refs/tags/')
            and workflow == 'nil-studio/oasis7/.github/workflows/release-packages.yml@' + ref)


def compatible(source):
    if not SHA.fullmatch(source):
        return False
    try:
        toolchain = tomllib.loads(blob(source, 'rust-toolchain.toml').decode()).get('toolchain')
        driver = blob(source, 'scripts/ci-tests.sh')
        markdown = [line.strip() for line in blob(source, 'scripts/doc-governance-requirements.txt').decode().splitlines()
                    if line.strip() and not line.lstrip().startswith('#')]
        return (toolchain == TOOLCHAIN and not git('ls-tree', source, '--', 'rust-toolchain').strip()
                and b'--full-support-phase before-cross-uid|after-cross-uid' in driver
                and b'full-core' in driver and markdown == ['markdown-it-py==3.0.0']
                and b'[[ "$(worker-build --version)" != "0.7.5" ]]' in driver
                and b'run_cargo install worker-build --version 0.7.5 --locked' in driver
                and all(blob(source, name) == blob(IMAGE_SOURCE, name) for name in IMAGE_INPUTS))
    except (OSError, UnicodeError, ValueError, subprocess.SubprocessError):
        return False


def selected(source, env):
    return qualified_context(source, env) and compatible(source)


def regular(path):
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), 'rb') as handle:
        info = os.fstat(handle.fileno())
        if not stat.S_ISREG(info.st_mode) or info.st_size > 16 * 1024 * 1024:
            raise ValueError('invalid frozen package gate tool')
        return handle.read(16 * 1024 * 1024 + 1)


def load_tool(name):
    spec = importlib.util.spec_from_file_location(name.replace('-', '_'), CONTROL / name)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def exact_directory(path):
    if path.is_symlink() or not stat.S_ISDIR(path.lstat().st_mode) or path.resolve(strict=True) != path:
        raise ValueError('package gate directory alias escaped: ' + str(path))


def no_nested_mounts(path):
    for line in Path('/proc/self/mountinfo').read_text().splitlines():
        fields = line.split()
        if len(fields) < 6:
            raise ValueError('unreadable package mount boundary')
        mount = Path(re.sub(r'\\([0-7]{3})', lambda value: chr(int(value[1], 8)), fields[4]))
        if mount != path and mount.is_relative_to(path):
            raise ValueError('package ownership cannot cross a nested mount')


def restore_business_ownership(path):
    """Restore the original UID1001 checkout, using directory FDs across no links/mounts."""
    exact_directory(path)
    no_nested_mounts(path)
    flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
    root = os.open(path, flags)
    device = os.fstat(root).st_dev
    def checked(info):
        if info.st_dev != device or info.st_uid not in {0, UID}:
            raise ValueError('package ownership boundary changed')
    def walk(parent):
        checked(os.fstat(parent))
        os.fchown(parent, UID, GID)
        with os.scandir(parent) as entries:
            for entry in entries:
                info = os.stat(entry.name, dir_fd=parent, follow_symlinks=False)
                checked(info)
                if stat.S_ISDIR(info.st_mode):
                    child = os.open(entry.name, flags, dir_fd=parent)
                    try:
                        walk(child)
                    finally:
                        os.close(child)
                elif stat.S_ISLNK(info.st_mode):
                    os.chown(entry.name, UID, GID, dir_fd=parent, follow_symlinks=False)
                elif stat.S_ISREG(info.st_mode):
                    file = os.open(entry.name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=parent)
                    try:
                        actual = os.fstat(file)
                        checked(actual)
                        if not stat.S_ISREG(actual.st_mode) or (actual.st_nlink > 1 and actual.st_uid != UID):
                            raise ValueError('unexpected package working-tree hardlink')
                        os.fchown(file, UID, GID)
                    finally:
                        os.close(file)
                else:
                    raise ValueError('unexpected package working-tree entry')
    try:
        walk(root)
    finally:
        os.close(root)


def environment(source):
    if (not compatible(source) or (os.getuid(), os.getgid()) != (0, 0)
            or 'OASIS7_WASM_BUILD_IN_CONTAINER' in os.environ):
        raise ValueError('package gate requires the fixed root control environment')
    exact_directory(ROOT)
    if not ROOT.samefile(os.environ['GITHUB_WORKSPACE']) or git('rev-parse', 'HEAD').decode().strip() != source:
        raise ValueError('package gate differs from its exact planned physical checkout')
    release = platform.freedesktop_os_release()
    if release.get('ID') != 'ubuntu' or release.get('VERSION_ID') != '24.04':
        raise ValueError('package gate requires Ubuntu 24.04')
    exact_directory(CONTROL)
    if (CONTROL.stat().st_uid != 0 or CONTROL.stat().st_mode & 0o077
            or CONTROL.parent.stat().st_uid != 0 or CONTROL.parent.stat().st_mode & 0o022):
        raise ValueError('package control is not protected from business replacement')
    for name in TOOLS:
        if regular(CONTROL / name) != blob(source, 'scripts/' + name):
            raise ValueError('package control differs from the frozen workflow: ' + name)
    tools = load_tool('ci-test-artifacts.py')
    docker = tools.ordinary_docker_preflight()
    if (docker['client_version'] != '28.5.2' or docker['buildx_version'] != 'v0.29.1'
            or tuple(map(int, docker['server_api'].split('.'))) < (1, 48)):
        raise ValueError('package gate requires its fixed Docker clients and default daemon')
    for command, prefix in ((['rustc', '--version'], 'rustc 1.96.0 '),
                            (['/opt/oasis7-node22/bin/node', '--version'], 'v22.'),
                            (['/opt/oasis7-worker/bin/worker-build', '--version'], '0.7.5')):
        if not subprocess.check_output(command, text=True, timeout=20).strip().startswith(prefix):
            raise ValueError('package tool differs from its fixed image')
    subprocess.run(['/usr/bin/setpriv', '--version'], check=True, stdout=subprocess.DEVNULL, timeout=10)
    for channel in ('1.96.0', 'nightly-2025-12-11'):
        if 'wasm32-unknown-unknown' not in subprocess.check_output(
                ['rustup', 'target', 'list', '--toolchain', channel, '--installed'], text=True, timeout=20).splitlines():
            raise ValueError('missing package WASM target')
    if 'rust-src' not in subprocess.check_output(
            ['rustup', 'component', 'list', '--toolchain', 'nightly-2025-12-11', '--installed'], text=True, timeout=20):
        raise ValueError('missing package nightly rust-src')
    for key, value in {'RUST_TOOLCHAIN': '1.96.0', 'CARGO_INCREMENTAL': '0',
                       'CARGO_PROFILE_DEV_DEBUG': '0', 'CARGO_PROFILE_TEST_DEBUG': '0',
                       'OASIS7_WASM_TOOLCHAIN': 'nightly-2025-12-11',
                       'OASIS7_WASM_TARGET': 'wasm32-unknown-unknown', 'OASIS7_WASM_BUILD_STD': '1',
                       'OASIS7_WASM_BUILD_STD_COMPONENTS': 'std,panic_abort'}.items():
        if os.environ.get(key) != value:
            raise ValueError('package build environment changed: ' + key)
    return docker


def preflight(source, role):
    if role not in ROLES or not selected(source, os.environ) or os.environ.get('GITHUB_JOB') != 'release_gate_runtime_' + role:
        raise ValueError('package gate requires its qualified same-source hosted job')
    docker = environment(source)
    for path in (HOME, CARGO):
        if not path.exists() and not path.is_symlink():
            path.mkdir(mode=0o700)
        exact_directory(path)
        os.chown(path, UID, GID, follow_symlinks=False)
    startup = CONTROL / 'cwd.bash'
    with startup.open('x') as output:
        output.write('cd -- /home/runner/work/oasis7/oasis7 || exit 1\n')
    startup.chmod(0o600)
    with open(os.environ['GITHUB_ENV'], 'a') as output:
        output.write(f'CARGO_HOME={CARGO}\nBASH_ENV={startup}\n')
    print(json.dumps(dict(image=IMAGE, source=source, role=role, docker=docker)))


def business_environment(source):
    values = {key: value for key, value in os.environ.items()
              if not key.startswith(('ACTIONS_', 'INPUT_', 'GITHUB_', 'GH_'))
              and not any(word in key for word in ('TOKEN', 'SECRET', 'PASSWORD'))}
    values.pop('BASH_ENV', None)
    values.update(HOME=str(HOME), PWD=str(ROOT), CARGO_HOME=str(CARGO), GITHUB_WORKSPACE=str(ROOT),
                  RUSTUP_AUTO_INSTALL='0', EXPECTED_SHA=source, CI_VERBOSE='1')
    for key in ('GITHUB_ACTIONS', 'RUNNER_ENVIRONMENT', 'RUNNER_OS', 'RUNNER_ARCH'):
        if key in os.environ:
            values[key] = os.environ[key]
    return values


def run(source, role):
    if role not in ROLES or not selected(source, os.environ) or os.environ.get('GITHUB_JOB') != 'release_gate_runtime_' + role:
        raise ValueError('package gate requires its qualified same-source hosted job')
    return _execute_component(source, role)


def pull_fixture_image(image):
    token = os.environ.pop('GHCR_TOKEN', '')
    actor = os.environ.get('GITHUB_ACTOR', '')
    if not token or not actor:
        raise ValueError('isolated fixture pull requires its root-only read token')
    with tempfile.TemporaryDirectory(prefix='registry-', dir=CONTROL) as config:
        pull_env = {'PATH': '/usr/local/bin:/usr/bin:/bin', 'HOME': '/root',
                    'DOCKER_CONFIG': config}
        subprocess.run(['/usr/local/bin/docker', 'login', 'ghcr.io', '--username', actor,
                        '--password-stdin'], input=token.encode(), env=pull_env,
                       check=True, timeout=30, stdout=subprocess.DEVNULL)
        token = ''
        subprocess.run(['/usr/local/bin/docker', 'pull', image], check=True,
                       timeout=120, env=pull_env)


def _execute_component(source, role):
    """Execution component; not a package authority or a public CLI mode.

    A separately reviewed fixed-source diagnostic may exercise this body after
    proving its actual PR context is rejected by run/preflight. Such execution
    never produces package qualification or release identity.
    """
    if role not in ROLES:
        raise ValueError('unknown package component role')
    # Freeze all privileged Git/control reads before returning the original
    # writable checkout to UID1001. Postprocessing uses only loaded control code.
    preflight_docker = environment(source)
    fixture = blob(source, FIXTURE) if role == 'support' else None
    isolated = load_tool('ci-run-isolated-game-client-fixture.py') if role == 'support' else None
    if isolated is not None:
        # Register the original public, immutable runtime image before any business
        # stage. The package parent layers are already shared by the job image.
        pull_fixture_image(isolated.IMAGE)
    restore_business_ownership(ROOT)
    restore_business_ownership(CARGO)
    values = business_environment(source)
    destination = ROOT / '.tmp' / ('release_gate_runtime_' + role)
    for directory in (ROOT / '.tmp', destination):
        if not directory.exists() and not directory.is_symlink():
            directory.mkdir(mode=0o700)
        exact_directory(directory)
        os.chown(directory, UID, GID, follow_symlinks=False)
    temporary = ROOT / '.tmp' / ('pc-' + role)
    temporary.mkdir(mode=0o700)
    exact_directory(temporary)
    if temporary.stat().st_dev != ROOT.stat().st_dev:
        raise ValueError('package temporary files must share the workspace filesystem')
    os.chown(temporary, UID, GID, follow_symlinks=False)
    values['TMPDIR'] = str(temporary)
    log = destination / ('ci-tests-full-' + role + '.log')
    descriptor = os.open(log, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | os.O_NONBLOCK, 0o600)
    os.fchown(descriptor, UID, GID)
    with os.fdopen(descriptor, 'wb') as output:
        console = sys.__stdout__.buffer
        class Tee:
            def write(self, text):
                self.write_bytes(text.encode('utf-8'))
                return len(text)
            def write_bytes(self, data):
                output.write(data); output.flush()
                console.write(data); console.flush()
            def flush(self):
                output.flush(); console.flush()
        tee = Tee()
        def phase(*args):
            groups = [os.stat('/var/run/docker.sock').st_gid] if role == 'core' else []
            group_option = '--groups=' + str(groups[0]) if groups else '--clear-groups'
            command = ['/usr/bin/setpriv', '--reuid=1001', '--regid=1001', group_option,
                       '--bounding-set=-all', '--inh-caps=-all', '--ambient-caps=-all', '--no-new-privs',
                       '/usr/bin/python3', '-I', '-B', '-c', BUSINESS_EXEC,
                       str(groups[0]) if groups else '-', 'full-' + role, *args]
            with subprocess.Popen(command, cwd=ROOT, env=values,
                                  stdout=subprocess.PIPE) as process:
                while data := process.stdout.read1(65536):
                    tee.write_bytes(data)
                if process.wait():
                    raise subprocess.CalledProcessError(process.returncode, process.args)
        with contextlib.redirect_stdout(tee):
            if role == 'core':
                phase()
            else:
                phase('--full-support-phase', 'before-cross-uid')
                # The original helper seals UID1001's actual ELF and sends it by
                # anonymous stdin, with no host workspace/temp/socket mounts.
                isolated.run_fixture(ROOT, fixture)
                phase('--full-support-phase', 'after-cross-uid')
    return preflight_docker


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('mode', choices=('select', 'preflight', 'run'))
    parser.add_argument('source')
    parser.add_argument('--role', choices=sorted(ROLES))
    args = parser.parse_args()
    if args.mode == 'select':
        result = 'true' if selected(args.source, os.environ) else 'false'
        with open(os.environ['GITHUB_OUTPUT'], 'a') as output:
            output.write('compatible=' + result + '\n')
    elif not args.role:
        parser.error('execution requires its exact role')
    elif args.mode == 'preflight':
        preflight(args.source, args.role)
    else:
        run(args.source, args.role)


if __name__ == '__main__':
    main()
