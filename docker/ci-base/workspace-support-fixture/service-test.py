#!/usr/bin/env python3
"""Validate the ingress format and exercise the installed Linux syscall filter."""

from array import array
import hashlib
import importlib.util
from pathlib import Path
import os
import platform
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
import unittest

SERVICE = Path(__file__).with_name('service.py')
spec = importlib.util.spec_from_file_location('fixture_service', SERVICE)
fixture = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixture)


class FixtureService(unittest.TestCase):
    def test_receiver_checks_regular_elf_size_digest_and_trailing_bytes(self):
        elf = b'\x7fELF\x02\x01\x01' + bytes(9) + b'\x03\x00\x3e\x00' + bytes(64)
        digest = hashlib.sha256(elf).digest()
        header = fixture.REQUEST.pack(fixture.MAGIC, len(elf), digest)
        for wire, success in (
                (header + elf, True),
                (header + elf[:-1], False), (header + elf + b'!', False),
                (header + b'?' + elf[1:], False), (header + elf[:-1] + b'?', False),
                (fixture.REQUEST.pack(fixture.MAGIC, fixture.MAX_ELF + 1, digest), False),
                (fixture.REQUEST.pack(b'different', len(elf), digest) + elf, False)):
            first, second = socket.socketpair()
            with self.subTest(success=success, size=len(wire)), first, second, tempfile.TemporaryDirectory() as root:
                first.sendall(wire)
                first.shutdown(socket.SHUT_WR)
                output = Path(root) / fixture.ELF
                if success:
                    self.assertEqual(fixture.receive_executable(second, output, time.monotonic() + 2), digest.hex())
                    self.assertEqual(output.read_bytes(), elf)
                    self.assertEqual(output.stat().st_mode & 0o777, 0o500)
                else:
                    with self.assertRaises(ValueError):
                        fixture.receive_executable(second, output, time.monotonic() + 2)

        sha = digest.hex()
        valid_receipt = f'{{"version":1,"sha256":"{sha}","passed":true}}\n'.encode()
        fixture.verify_receipt(valid_receipt, sha)
        for invalid in (b'', b'[]\n', valid_receipt[:-1], valid_receipt + b'\n' + b' ' * 256,
                        valid_receipt.replace(b'"version":1', b'"version":true'),
                        valid_receipt.replace(b'"passed":true', b'"passed":false,"passed":true'),
                        valid_receipt.replace(sha.encode(), b'0' * 64)):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                fixture.verify_receipt(invalid, sha)

    @unittest.skipUnless(sys.platform == 'linux' and platform.machine() == 'x86_64' and shutil.which('cc'),
                         'requires a real x86-64 Linux filter and a C compiler')
    def test_native_unix_works_while_network_and_compat_syscalls_fail_after_exec(self):
        program = r'''
#include <errno.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/syscall.h>
#include <unistd.h>
int main(int argc, char **argv) {
    if (argc != 2) return 2;
    if (!strcmp(argv[1], "x32")) {
        syscall(0x40000000 | SYS_getpid);
        return 1;
    }
    if (!strcmp(argv[1], "i386")) {
        asm volatile("int $0x80" : : "a"(20) : "memory");
        return 1;
    }
    int fds[2];
    if (socketpair(AF_UNIX, SOCK_STREAM, 0, fds) != 0) return 3;
    if (write(fds[0], "x", 1) != 1) return 4;
    char byte;
    if (read(fds[1], &byte, 1) != 1 || byte != 'x') return 5;
    if (syscall(SYS_recvmsg, fds[1], 0, 0) != -1 || errno != EPERM) return 6;
    if (syscall(SYS_recvmmsg, fds[1], 0, 1, 0, 0) != -1 || errno != EPERM) return 7;
    int denied[] = {AF_INET, AF_INET6, AF_NETLINK, AF_PACKET};
    for (unsigned int i = 0; i < sizeof(denied)/sizeof(denied[0]); i++)
        if (socket(denied[i], SOCK_STREAM, 0) != -1 || errno != EPERM) return 8;
    int escape[] = {SYS_io_uring_setup, SYS_io_uring_enter, SYS_io_uring_register, SYS_pidfd_getfd};
    for (unsigned int i = 0; i < sizeof(escape)/sizeof(escape[0]); i++)
        if (syscall(escape[i], 0, 0, 0, 0, 0, 0) != -1 || errno != EPERM) return 9;
    return 0;
}
'''
        launcher = """
import importlib.util, os, subprocess, sys
spec = importlib.util.spec_from_file_location('service_filter', sys.argv[1])
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
module.restrict_socket_families()
uid = int(sys.argv[3])
if uid:
    os.setgroups([])
    os.setgid(uid)
    os.setuid(uid)
command = [sys.argv[2], sys.argv[4]]
if uid:
    process = subprocess.run(command)
    if process.returncode < 0:
        import signal
        signal.signal(-process.returncode, signal.SIG_DFL)
        os.kill(os.getpid(), -process.returncode)
    raise SystemExit(process.returncode)
os.execv(command[0], command)
"""
        with tempfile.TemporaryDirectory() as root:
            binary = str(Path(root) / 'policy-probe')
            subprocess.run(['cc', '-x', 'c', '-Wall', '-Wextra', '-Werror', '-o', binary, '-'],
                           input=program, text=True, check=True)
            os.chmod(root, 0o755)
            for uid in ((0, 1001, 1002) if os.geteuid() == 0 else (0,)):
                for mode, status in (('native', 0), ('x32', -signal.SIGSYS), ('i386', -signal.SIGSYS)):
                    with self.subTest(mode=mode, uid=uid):
                        completed = subprocess.run([sys.executable, '-I', '-c', launcher, str(SERVICE),
                                                    binary, str(uid), mode],
                                                   check=False, capture_output=True, timeout=5)
                        self.assertEqual(completed.returncode, status, completed.stderr)

    @unittest.skipUnless(sys.platform == 'linux' and platform.machine() == 'x86_64',
                         'requires the real Linux descriptor policy')
    def test_queued_inet_descriptor_cannot_be_received(self):
        receiver_code = """
import errno, importlib.util, socket, sys
spec = importlib.util.spec_from_file_location('service_filter', sys.argv[1])
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
module.restrict_socket_families()
with socket.socket(fileno=int(sys.argv[2])) as receiver:
    try:
        receiver.recvmsg(1, socket.CMSG_SPACE(4))
    except PermissionError as error:
        assert error.errno == errno.EPERM
    else:
        raise AssertionError('accepted an external INET descriptor')
"""
        sender, receiver = socket.socketpair()
        with sender, receiver, socket.socket(socket.AF_INET, socket.SOCK_STREAM) as inet:
            sender.sendmsg([b'f'], [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array('i', [inet.fileno()]))])
            result = subprocess.run([sys.executable, '-I', '-c', receiver_code, str(SERVICE), str(receiver.fileno())],
                                    pass_fds=(receiver.fileno(),), capture_output=True, timeout=5)
            self.assertEqual(result.returncode, 0, result.stderr)

        if os.geteuid() == 0:
            with tempfile.TemporaryDirectory(dir='/dev/shm') as shared:
                root = Path(shared)
                receipt = root / 'receipt.json'
                receipt.write_bytes(b'original')
                # This directory is root-writable before the child policy, like
                # the service volume. The child starts as root with no IPC FD.
                with self.subTest('receipt volume'):
                    result = subprocess.run([sys.executable, '-I', '-c', '''
import errno, importlib.util, os, sys, tempfile
from pathlib import Path
spec = importlib.util.spec_from_file_location('service_filter', sys.argv[1])
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
module.restrict_socket_families()
module.restrict_fixture_writes()
os.execv(sys.executable, [sys.executable, '-I', '-c', sys.argv[3], sys.argv[2]])
''', str(SERVICE), shared, '''
import errno, os, subprocess, sys, tempfile
from pathlib import Path
assert os.geteuid() == 0
subprocess.run(['/usr/bin/true'], stdout=subprocess.DEVNULL, check=True)
try:
    os.close(os.open('/dev/zero', os.O_RDWR))
except PermissionError as error:
    assert error.errno == errno.EACCES
else:
    raise AssertionError('fixture child opened another device for writing')
root = Path(sys.argv[1])
receipt = root / 'receipt.json'
for writable in ('/tmp', '/run'):
    with tempfile.NamedTemporaryFile(dir=writable) as temp:
        Path(temp.name).write_bytes(b'fixture writes')
        for mutate in (lambda: (root / 'fake.json').write_bytes(b'fake'),
                       lambda: receipt.write_bytes(b'fake'),
                       lambda: os.rename(temp.name, receipt),
                       lambda: os.unlink(receipt),
                       lambda: os.truncate(receipt, 0)):
            try:
                mutate()
            except OSError as error:
                assert error.errno in (errno.EACCES, errno.EXDEV), error
            else:
                raise AssertionError('fixture child changed protected evidence')
assert receipt.read_bytes() == b'original'
'''], capture_output=True, timeout=5)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(receipt.read_bytes(), b'original')
                    self.assertFalse((root / 'fake.json').exists())


if __name__ == '__main__':
    unittest.main()
