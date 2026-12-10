#!/usr/bin/env python3
"""Use synthetic executables to check the opt-in consumer, not native qualification."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

PROBE = Path(__file__).resolve().parents[1] / 'package-local-server-process-probe.py'
FIXTURE = r'''
import json
import os
from pathlib import Path
import socket
import sys

args = sys.argv
value = lambda flag: args[args.index(flag) + 1]
world = ('stage-s1-local-process-probe', 'a' * 64)
config = {'world': {'world_id': world[0], 'genesis_digest': world[1]},
          'service_public_key': 'b' * 64}
if Path(args[0]).name == 'oasis7_chain_runtime':
    if args[1] == 'provision-identity':
        Path(value('--config-dir'), 'node-keypair.toml').touch()
    else:
        directory = Path(value('--root'))
        directory.mkdir()
        (directory / 'viewer.public.json').write_text(json.dumps(config))
    sys.exit(0)

mode = os.environ.get('O7_PROBE_FIXTURE_MODE')
directory = Path(value('--world-dir'))
lock = directory / 'held'
try:
    lock.touch(exist_ok=False)
except FileExistsError:
    sys.exit(73 if mode == 'wrong-exit' else 75)
try:
    with socket.socket() as listener:
        listener.bind(('127.0.0.1', 0))
        listener.listen(2)
        port = listener.getsockname()[1]
        frame = {'type': 'LocalServerReadyFrame', 'world_id': world[0],
                 'endpoint': f'http://127.0.0.1:{port}', **config}
        if mode == 'wrong-world':
            frame['world']['genesis_digest'] = 'c' * 64
        if mode == 'oversize':
            frame['endpoint'] = 'x' * 4096
        print(json.dumps(frame), flush=True)
        sys.stdin.read()
        if mode == 'shutdown':
            sys.exit(74)
finally:
    lock.unlink()
'''


def run_cases(bundle):
    bin_dir = bundle / 'bin'
    bin_dir.mkdir()
    for name in ['oasis7_local_server', 'oasis7_chain_runtime']:
        p = bin_dir / name
        p.write_text('#!' + sys.executable + '\n' + FIXTURE)
        p.chmod(0o755)
    digest = hashlib.sha256((bin_dir / 'oasis7_local_server').read_bytes()).hexdigest()
    command = [sys.executable, str(PROBE), '--bundle-dir', str(bundle),
               '--local-server-sha256', digest, '--chain-runtime-sha256', digest]

    def run(mode, args=None):
        return subprocess.run(args or command, capture_output=True, text=True, timeout=20,
                              env={**os.environ, 'O7_PROBE_FIXTURE_MODE': mode}, check=False)

    positive = run('ok')
    assert positive.returncode == 0, positive.stderr
    receipt = json.loads(positive.stdout)
    assert receipt['scope'] == 'bundle-local-server-lifecycle-only'
    assert receipt['duplicate_writer_exit'] == 75
    assert receipt['reopened_same_world_and_service'] is True
    assert receipt['local_server_sha256'] == digest
    assert receipt['clean_stdin_shutdowns'] == 2
    for mode, message in [('wrong-exit', 'did not exit with 75'),
                          ('wrong-world', 'does not match the initialized world'),
                          ('oversize', 'ready frame too large'),
                          ('shutdown', 'did not stop local server cleanly')]:
        result = run(mode)
        assert result.returncode == 1 and not result.stdout and message in result.stderr, result
    result = run('ok', [*command[:-1], '0' * 64])
    assert result.returncode == 1 and 'SHA-256 mismatch: oasis7_chain_runtime' in result.stderr, result
    linked = bin_dir / 'oasis7_local_server'
    saved = linked.with_suffix('.saved')
    linked.rename(saved)
    linked.symlink_to(saved)
    result = run('ok')
    assert result.returncode == 1 and 'missing regular executable: oasis7_local_server' in result.stderr, result


if sys.platform in ('linux', 'darwin'):
    with tempfile.TemporaryDirectory() as temporary:
        run_cases(Path(temporary))
    print('ok: synthetic local-server probe verifies bytes, lifecycle and refusals (no native bundle evidence)')
