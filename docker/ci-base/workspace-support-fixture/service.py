#!/usr/bin/env python3
"""One local workspace-support request for the frozen cross-UID fixture."""

import ctypes
import errno
import hashlib
import json
import os
from pathlib import Path
import selectors
import signal
import socket
import stat
import struct
import subprocess
import sys
import tempfile
import time

ROOT = Path('/opt/oasis7-support-fixture')
SOCKET = Path('/oasis7-support-ipc/fixture.sock')
REQUEST = struct.Struct('!8sQ32s')
MAGIC = b'O7UIDv1\0'
ELF = 'oasis7_game_client'
MAX_ELF = 512 * 1024 * 1024
MAX_REPORT = 65536
AUDIT_ARCH_X86_64 = 0xC000003E
ACTION_ALLOW = 0x7FFF0000
ACTION_KILL_PROCESS = 0x80000000
ACTION_ERRNO_EPERM = 0x00050000 | errno.EPERM
ATTR_BAD_ARCH = 2
ATTR_NO_NEW_PRIVS = 3
CMP_NE = 1


class ArgumentComparison(ctypes.Structure):
    _fields_ = [('arg', ctypes.c_uint), ('op', ctypes.c_int),
                ('datum_a', ctypes.c_uint64), ('datum_b', ctypes.c_uint64)]


def restrict_socket_families():
    seccomp = ctypes.CDLL('libseccomp.so.2')
    seccomp.seccomp_arch_native.restype = ctypes.c_uint32
    seccomp.seccomp_init.argtypes = [ctypes.c_uint32]
    seccomp.seccomp_init.restype = ctypes.c_void_p
    seccomp.seccomp_attr_set.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_uint32]
    seccomp.seccomp_syscall_resolve_name.argtypes = [ctypes.c_char_p]
    seccomp.seccomp_rule_add_array.argtypes = [
        ctypes.c_void_p, ctypes.c_uint32, ctypes.c_int, ctypes.c_uint,
        ctypes.POINTER(ArgumentComparison),
    ]
    seccomp.seccomp_load.argtypes = [ctypes.c_void_p]
    seccomp.seccomp_release.argtypes = [ctypes.c_void_p]
    seccomp.seccomp_release.restype = None
    if seccomp.seccomp_arch_native() != AUDIT_ARCH_X86_64:
        raise RuntimeError('workspace fixture requires the native x86-64 syscall ABI')
    # A fresh context contains only the native architecture. libseccomp also
    # emits the x32 syscall-bit gate for a lone x86-64 architecture.
    context = seccomp.seccomp_init(ACTION_ALLOW)
    if not context:
        raise RuntimeError('cannot initialize workspace fixture seccomp')

    def require(result):
        if result < 0:
            raise OSError(-result, 'cannot apply workspace fixture seccomp')

    try:
        require(seccomp.seccomp_attr_set(context, ATTR_BAD_ARCH, ACTION_KILL_PROCESS))
        require(seccomp.seccomp_attr_set(context, ATTR_NO_NEW_PRIVS, 1))
        unix_only = ArgumentComparison(0, CMP_NE, socket.AF_UNIX, 0)
        for call in ('socket', 'socketpair', 'recvmsg', 'recvmmsg', 'pidfd_getfd',
                     'io_uring_setup', 'io_uring_enter', 'io_uring_register'):
            number = seccomp.seccomp_syscall_resolve_name(call.encode())
            if number < 0:
                raise RuntimeError(f'missing required syscall rule for {call}')
            comparison = ctypes.byref(unix_only) if call in ('socket', 'socketpair') else None
            require(seccomp.seccomp_rule_add_array(
                context, ACTION_ERRNO_EPERM, number, int(comparison is not None), comparison))
        require(seccomp.seccomp_load(context))
    finally:
        seccomp.seccomp_release(context)


def verify_envelope():
    if (os.geteuid(), os.getegid()) != (0, 1001) or set(os.getgroups()) - {1001}:
        raise RuntimeError('workspace fixture requires root and only its socket group')
    capability_mask = (1 << 5) | (1 << 6) | (1 << 7)  # KILL, SETGID, SETUID
    status = dict(line.split(':', 1) for line in Path('/proc/self/status').read_text().splitlines())
    if (any(int(status[name].strip(), 16) != capability_mask for name in ('CapPrm', 'CapEff', 'CapBnd'))
            or any(int(status[name].strip(), 16) for name in ('CapInh', 'CapAmb'))
            or status['NoNewPrivs'].strip() != '1'):
        raise RuntimeError('workspace fixture capability boundary differs from its contract')
    if any(Path(path).exists() for path in ('/run/docker.sock', '/var/run/docker.sock', '/__w', '/github')):
        raise RuntimeError('workspace fixture unexpectedly sees Docker or runner mounts')
    for descriptor in Path('/proc/self/fd').iterdir():
        try:
            target = os.readlink(descriptor)
        except FileNotFoundError:
            continue
        if target.startswith('socket:['):
            raise RuntimeError('workspace fixture started with an inherited socket')


def read_exact(connection, count, deadline):
    chunks = bytearray()
    while len(chunks) < count:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError('workspace fixture input deadline exceeded')
        connection.settimeout(remaining)
        incoming = connection.recv(count - len(chunks))
        if not incoming:
            raise ValueError('workspace fixture input ended early')
        chunks.extend(incoming)
    return chunks


def receive_executable(connection, destination, deadline):
    protocol, length, expected = REQUEST.unpack(read_exact(connection, REQUEST.size, deadline))
    if protocol != MAGIC or length < 20 or length > MAX_ELF:
        raise ValueError('workspace fixture has an invalid executable envelope')
    header = read_exact(connection, 20, deadline)
    if (header[:7] != b'\x7fELF\x02\x01\x01' or header[16:18] not in (b'\x02\0', b'\x03\0')
            or header[18:20] != b'\x3e\0'):
        raise ValueError('workspace fixture requires an x86-64 ELF')
    digest = hashlib.sha256(header)
    with destination.open('xb') as executable:
        executable.write(header)
        length -= len(header)
        while length:
            chunk = read_exact(connection, min(length, 1024 * 1024), deadline)
            executable.write(chunk)
            digest.update(chunk)
            length -= len(chunk)
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        raise TimeoutError('workspace fixture input deadline exceeded')
    connection.settimeout(remaining)
    if connection.recv(1) or digest.digest() != expected:
        raise ValueError('workspace fixture input length or digest differs')
    destination.chmod(0o500)
    return digest.hexdigest()


def run_original_fixture(executable, digest):
    command = ['/usr/bin/timeout', '--signal=TERM', '--kill-after=5s', '60s',
               '/usr/bin/python3', '-I', str(ROOT / 'fixture.py'), str(executable)]
    allowed = {'PATH': '/usr/local/bin:/usr/bin:/bin', 'HOME': '/tmp'}
    deadline = time.monotonic() + 67
    with subprocess.Popen(command, env=allowed, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                          stderr=subprocess.STDOUT, start_new_session=True) as process:
        try:
            report = bytearray()
            with selectors.DefaultSelector() as waits:
                waits.register(process.stdout, selectors.EVENT_READ)
                while len(report) <= MAX_REPORT:
                    remaining = deadline - time.monotonic()
                    if remaining <= 0 or not waits.select(remaining):
                        raise TimeoutError('workspace fixture process deadline exceeded')
                    chunk = os.read(process.stdout.fileno(), min(8192, MAX_REPORT + 1 - len(report)))
                    if not chunk:
                        break
                    report.extend(chunk)
            if len(report) > MAX_REPORT:
                raise ValueError('workspace fixture output exceeds the allowed receipt')
            result = process.wait(timeout=max(0, deadline - time.monotonic()))
        finally:
            if process.poll() is None:
                os.killpg(process.pid, signal.SIGKILL)
    output = report.decode('utf-8', 'replace')
    for line in output.splitlines():
        print('workspace fixture | ' + line, flush=True)
    if result or output.splitlines().count('Linux CLI sha256=' + digest) != 1:
        raise ValueError('original workspace fixture did not pass the verified executable')


def serve():
    verify_envelope()
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.prctl(4, 0, 0, 0, 0) != 0:  # PR_SET_DUMPABLE
        raise OSError(ctypes.get_errno(), 'cannot isolate fixture supervisor descriptors')
    restrict_socket_families()
    info = SOCKET.parent.stat(follow_symlinks=False)
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != 0 or stat.S_IMODE(info.st_mode) != 0o755:
        raise RuntimeError('workspace fixture socket needs its root-owned volume')
    with socket.socket(socket.AF_UNIX) as listener:
        listener.bind(str(SOCKET))
        SOCKET.chmod(0o660)
        listener.listen(1)
        connection, _ = listener.accept()
        listener.close()
        SOCKET.unlink()
    with connection, tempfile.TemporaryDirectory(prefix='oasis7-support-fixture-', dir='/tmp') as private:
        # A peer outside this PID namespace can legitimately have PID zero.
        _, uid, gid = struct.unpack('3i', connection.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
        if (uid, gid) != (1001, 1001):
            raise PermissionError('workspace fixture requires the original non-root caller')
        executable = Path(private) / ELF
        digest = receive_executable(connection, executable, time.monotonic() + 30)
        run_original_fixture(executable, digest)
        connection.settimeout(2)
        result = json.dumps({'version': 1, 'sha256': digest, 'passed': True}, separators=(',', ':'))
        connection.sendall(result.encode() + b'\n')


def run_client():
    if (os.geteuid(), os.getegid()) != (1001, 1001):
        raise PermissionError('workspace fixture client requires UID/GID 1001')
    mount_fields = (entry.split() for entry in Path('/proc/self/mountinfo').read_text().splitlines())
    if not any(entry[4] == str(SOCKET.parent) and 'ro' in entry[5].split(',') for entry in mount_fields):
        raise PermissionError('workspace fixture client requires its read-only socket volume')
    workspace = Path(os.environ['GITHUB_WORKSPACE'])
    source = workspace / 'target/debug' / ELF
    if Path.cwd().resolve(strict=True) != workspace or source.resolve(strict=True) != source:
        raise ValueError('workspace fixture requires the original compiled executable path')
    with os.fdopen(os.open(source, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), 'rb') as executable:
        details = os.fstat(executable.fileno())
        if (not stat.S_ISREG(details.st_mode) or details.st_uid != 1001
                or not details.st_mode & stat.S_IXUSR
                or details.st_mode & (stat.S_ISUID | stat.S_ISGID | 0o022)
                or not 20 <= details.st_size <= MAX_ELF):
            raise ValueError('workspace fixture client requires a bounded owner-executable ELF')
        digest = hashlib.file_digest(executable, 'sha256').digest()
        executable.seek(0)
        with socket.socket(socket.AF_UNIX) as connection:
            connection.settimeout(30)
            connection.connect(str(SOCKET))
            _, uid, gid = struct.unpack('3i', connection.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
            if (uid, gid) != (0, 1001):
                raise PermissionError('workspace fixture service peer identity is not trusted')
            connection.sendall(REQUEST.pack(MAGIC, details.st_size, digest))
            if connection.sendfile(executable, count=details.st_size) != details.st_size:
                raise ValueError('workspace fixture sent an incomplete executable')
            connection.shutdown(socket.SHUT_WR)
            connection.settimeout(70)
            with connection.makefile('rb') as reply:
                line = reply.readline(257)
                if len(line) > 256 or not line.endswith(b'\n') or reply.read(1):
                    raise ValueError('workspace fixture returned an invalid receipt')
    receipt = json.loads(line)
    if (set(receipt) != {'version', 'sha256', 'passed'} or type(receipt['version']) is not int
            or receipt['version'] != 1 or receipt['sha256'] != digest.hex() or receipt['passed'] is not True):
        raise ValueError('workspace fixture receipt does not match the executable')
    print('isolated workspace fixture passed sha256=' + digest.hex(), flush=True)


if __name__ == '__main__':
    if sys.argv[1:] == ['--client']:
        run_client()
    elif not sys.argv[1:]:
        serve()
    else:
        raise SystemExit('unknown workspace fixture mode')
