#!/usr/bin/env python3
"""Offline, ordinary-UID proof of the package runtime's actual tool closure."""
import importlib.metadata
import os
from pathlib import Path
import subprocess
import sys
from markdown_it import MarkdownIt

assert sys.platform == 'linux' and sys.version_info[:2] == (3, 12)
assert (os.getuid(), os.getgid()) == (1001, 1001)
assert Path(sys.prefix) == Path('/opt/oasis7-package-python')
assert not os.access(sys.prefix, os.W_OK)
assert importlib.metadata.version('markdown-it-py') == '3.0.0'
assert importlib.metadata.version('mdurl') == '0.1.2'
assert MarkdownIt().render('[fixture](/safe)') == '<p><a href="/safe">fixture</a></p>\n'


def output(*argv):
    return subprocess.check_output(argv, text=True, stderr=subprocess.STDOUT, timeout=20).strip()


assert output('rustc', '--version').startswith('rustc 1.96.0 ')
assert output('/opt/oasis7-node22/bin/node', '--version').startswith('v22.')
assert output('/usr/local/bin/node', '--version').startswith('v24.')
assert output('worker-build', '--version') == '0.7.5'
assert not os.access('/opt/oasis7-worker/bin/worker-build', os.W_OK)
assert 'Docker version 28.5.2' in output('docker', '--version')
assert 'v0.29.1' in output('docker', 'buildx', 'version')
assert 'wasm32' in output('clang', '--print-targets')
assert 'LLVM' in output('llvm-ar', '--version')
assert 'wasm32-unknown-unknown' in output('rustup', 'target', 'list', '--toolchain', '1.96.0', '--installed').splitlines()
assert 'wasm32-unknown-unknown' in output('rustup', 'target', 'list', '--toolchain', 'nightly-2025-12-11', '--installed').splitlines()
assert 'rust-src' in output('rustup', 'component', 'list', '--toolchain', 'nightly-2025-12-11', '--installed')
subprocess.run(['pkg-config', '--exists', 'wayland-client', 'xkbcommon', 'x11', 'xi', 'xcursor', 'xrandr', 'xinerama', 'alsa', 'libudev'], check=True)
nc = subprocess.run(['/usr/bin/nc.openbsd', '-h'], text=True, capture_output=True, timeout=10)
assert 'OpenBSD netcat' in nc.stdout + nc.stderr
assert output('dpkg-query', '-W', '-f=${db:Status-Abbrev}|${Architecture}', 'netcat-openbsd') == 'ii |amd64'
verification = subprocess.run(['dpkg', '--verify', 'netcat-openbsd'], text=True, capture_output=True, timeout=20)
print(f'netcat_package_verification rc={verification.returncode} stdout={verification.stdout!r} stderr={verification.stderr!r}', flush=True)
if verification.returncode or verification.stdout or verification.stderr:
    print(output('dpkg-query', '-L', 'netcat-openbsd'), flush=True)
    for config in sorted(Path('/etc/dpkg/dpkg.cfg.d').glob('*')):
        if config.is_file():
            print(f'dpkg_config {config}: {config.read_text()}', flush=True)
assert verification.returncode == 0 and verification.stdout == '' and verification.stderr == ''
print('package_runtime_tool_closure_passed=true uid=1001 network=none')
