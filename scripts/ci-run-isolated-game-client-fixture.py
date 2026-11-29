#!/usr/bin/env python3
"""Send the original game-client ELF and trusted fixture into an isolated Linux container."""

from contextlib import ExitStack
import hashlib
from io import BytesIO
import os
import shutil
import stat
import subprocess
import tarfile
import tempfile
import uuid


IMAGE = (
    'ghcr.io/nil-studio/oasis7/ci-rust-full-regression'
    '@sha256:32f8b8cc2b07729362df6f1bceba09ff4ac1659e4932e41d88a06b3bc5d8d427'
)
ELF = 'oasis7_game_client'
DOCKER = '/usr/local/bin/docker'


def copy_executable(workspace, destination, owner=1001):
    """Seal the one original output without following candidate-controlled links."""
    directories = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
    with ExitStack() as stack:
        parent = os.open(workspace, directories)
        stack.callback(os.close, parent)
        for name in ('target', 'debug'):
            parent = os.open(name, directories, dir_fd=parent)
            stack.callback(os.close, parent)
        descriptor = os.open(ELF, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=parent)
        executable = stack.enter_context(os.fdopen(descriptor, 'rb'))
        before = os.fstat(descriptor)
        if (not stat.S_ISREG(before.st_mode) or before.st_uid != owner
                or not before.st_mode & stat.S_IXUSR
                or before.st_mode & (stat.S_ISUID | stat.S_ISGID | 0o022)):
            raise ValueError('support handoff requires its original owner-executable Linux ELF')
        header = executable.read(20)
        if (header[:7] != b'\x7fELF\x02\x01\x01' or header[16:18] not in (b'\x02\0', b'\x03\0')
                or header[18:20] != b'\x3e\0'):
            raise ValueError('support handoff requires an x86-64 executable ELF')
        executable.seek(0)
        digest = hashlib.file_digest(executable, 'sha256').hexdigest()
        executable.seek(0)
        shutil.copyfileobj(executable, destination)
        after = os.fstat(descriptor)
        if (before.st_size, before.st_mtime_ns, before.st_ctime_ns) != (
                after.st_size, after.st_mtime_ns, after.st_ctime_ns):
            raise ValueError('support handoff ELF changed while being sealed')
    destination.seek(0)
    if hashlib.file_digest(destination, 'sha256').hexdigest() != digest:
        raise ValueError('support handoff ELF differs from the compiled file')
    destination.seek(0)
    return digest, before.st_size


# Fixed code from the authorized controller runs first. Stdin is its entire
# dependency on the caller. The candidate has no host path in this container.
RECEIVE = r"""
import hashlib, os, shutil, sys, tarfile, tempfile
from pathlib import Path

expected = dict(zip(('fixture.py', 'oasis7_game_client'), sys.argv[1:], strict=True))
with tempfile.TemporaryDirectory(prefix='oasis7-support-input-', dir='/tmp') as directory:
    source = Path(directory)
    with tarfile.open(fileobj=sys.stdin.buffer, mode='r|') as stream:
        for name, digest in expected.items():
            entry = stream.next()
            if entry is None or entry.name != name or not entry.isfile():
                raise ValueError('unexpected support fixture input')
            path = source / name
            with path.open('xb') as output:
                shutil.copyfileobj(stream.extractfile(entry), output)
            with path.open('rb') as output:
                if hashlib.file_digest(output, 'sha256').hexdigest() != digest:
                    raise ValueError('corrupt support fixture input')
        if stream.next() is not None:
            raise ValueError('surplus support fixture input')
    os.execv('/usr/bin/timeout', ['timeout', '--signal=TERM', '--kill-after=5s', '60s',
                                 '/usr/bin/python3', '-I', str(source / 'fixture.py'),
                                 str(source / 'oasis7_game_client')])
"""


def fixture_command(name, fixture_digest, elf_digest):
    return [
        DOCKER, 'run', '--name', name, '--rm', '--init', '--interactive',
        '--pull=never', '--platform=linux/amd64', '--network=none', '--read-only',
        '--user=0:0', '--cap-drop=ALL', '--cap-add=SETUID', '--cap-add=SETGID',
        '--cap-add=KILL', '--security-opt=no-new-privileges',
        '--tmpfs', '/run:rw,nosuid,nodev,noexec,mode=0755',
        '--tmpfs', '/tmp:rw,nosuid,nodev,exec,mode=1777',
        '--entrypoint', '/usr/bin/python3', IMAGE, '-I', '-c', RECEIVE, fixture_digest, elf_digest,
    ]


def run_fixture(workspace, fixture):
    name = 'oasis7-game-client-fixture-' + uuid.uuid4().hex
    environment = {'PATH': '/usr/local/bin:/usr/bin:/bin', 'HOME': '/root'}
    with tempfile.TemporaryFile() as executable, tempfile.TemporaryFile() as stream:
        digest, size = copy_executable(workspace, executable)
        with tarfile.open(fileobj=stream, mode='w') as archive:
            for name_in_archive, contents, length in (
                ('fixture.py', BytesIO(fixture), len(fixture)), (ELF, executable, size),
            ):
                info = tarfile.TarInfo(name_in_archive)
                info.size = length
                archive.addfile(info, contents)
        stream.seek(0)
        command = fixture_command(name, hashlib.sha256(fixture).hexdigest(), digest)
        try:
            result = subprocess.run(command, env=environment, stdin=stream, text=True,
                                    stdout=subprocess.PIPE, check=False, timeout=80)
        finally:
            subprocess.run([DOCKER, 'rm', '-f', name], env=environment,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False, timeout=8)
    print(result.stdout, end='', flush=True)
    result.check_returncode()
    if result.stdout.splitlines().count('Linux CLI sha256=' + digest) != 1:
        raise ValueError('support fixture did not execute the sealed ELF')
    return digest
