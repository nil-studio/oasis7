#!/usr/bin/env python3
"""Local-server lifecycle probe for an already built Linux/macOS bundle.

Use digests from independently verified candidate evidence. Supplying a
Launcher digest additionally exercises its default provisioned local stack.
This does not qualify the indexed gateway, or Stage S1 acceptance.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
from secrets import token_hex
import selectors
import signal
import socket
import subprocess
import sys
import tempfile
from contextlib import ExitStack, contextmanager
from time import monotonic, sleep


READY_LIMIT = 4096
PUBLIC_CONFIG_LIMIT = 65536
LAUNCHER_OUTPUT_LIMIT = 256 * 1024
START_TIMEOUT = 30
STOP_TIMEOUT = 5
WORLD = 'stage-s1-local-process-probe'


def require(condition, message):
    if not condition:
        raise ValueError(message)


def unique_object(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs), 'duplicate JSON field')
    return result


def read_json(raw):
    value = json.loads(raw.decode('utf-8'), object_pairs_hook=unique_object)
    require(isinstance(value, dict), 'expected JSON object')
    return value


def checked_member(directory, name, digest):
    require(re.fullmatch(r'[0-9a-f]{64}', digest), f'invalid SHA-256: {name}')
    path = directory / name
    require(not path.is_symlink() and path.is_file() and os.access(path, os.X_OK),
            f'missing regular executable: {name}')
    with path.open('rb') as handle:
        actual = hashlib.file_digest(handle, 'sha256').hexdigest()
    require(actual == digest, f'bundle SHA-256 mismatch: {name}')
    return path


@contextmanager
def child(command, working_directory, **io):
    with subprocess.Popen(command, cwd=working_directory, **io) as process:
        try:
            yield process
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()


def setup(binary, root, *arguments):
    subprocess.run([binary, *arguments], cwd=root, stdin=subprocess.DEVNULL,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                   timeout=START_TIMEOUT, check=True)


def ready_frame(pipe):
    data = bytearray()
    deadline = monotonic() + START_TIMEOUT
    with selectors.DefaultSelector() as selector:
        selector.register(pipe, selectors.EVENT_READ)
        while b'\n' not in data:
            left = deadline - monotonic()
            require(left > 0 and selector.select(left), 'ready frame timeout')
            block = os.read(pipe.fileno(), READY_LIMIT + 1 - len(data))
            require(block, 'no complete ready frame')
            data.extend(block)
            if b'\n' not in data:
                require(len(data) <= READY_LIMIT, 'ready frame too large')
    line = bytes(data).partition(b'\n')[0]
    require(len(line) + 1 <= READY_LIMIT, 'ready frame too large')
    return read_json(line)


def identity(config):
    world = config.get('world')
    key = config.get('service_public_key')
    require(isinstance(world, dict) and world.keys() == {'world_id', 'genesis_digest'}
            and world['world_id'] == WORLD and isinstance(world['genesis_digest'], str)
            and bool(world['genesis_digest'])
            and isinstance(key, str) and bool(re.fullmatch(r'[0-9a-f]{64}', key)),
            'preview public identity invalid')
    return world, key


def require_ready(process, expected):
    frame = ready_frame(process.stdout)
    require(frame.keys() == {'type', 'endpoint', 'world_id', 'world', 'service_public_key'}
            and frame['type'] == 'LocalServerReadyFrame' and frame['world_id'] == WORLD
            and (frame['world'], frame['service_public_key']) == expected,
            'ready frame does not match the initialized world and service key')
    endpoint = frame['endpoint']
    address = re.fullmatch(r'http://127\.0\.0\.1:([1-9][0-9]{0,4})', endpoint) \
        if isinstance(endpoint, str) else None
    require(address is not None and int(address[1]) <= 65535, 'ready endpoint is not numeric loopback')
    port = int(address[1])
    require_listening(process, port)
    return port


def require_listening(process, port):
    with socket.create_connection(('127.0.0.1', port), timeout=STOP_TIMEOUT):
        require(process.poll() is None, 'local server exited after reporting ready')


def shutdown(process):
    process.stdin.close()
    require(process.wait(timeout=STOP_TIMEOUT) == 0, 'stdin EOF did not stop local server cleanly')


def launcher_environment(world, keys, placeholder_port):
    with (world / 'private/viewer.env').open('rb') as private:
        raw = private.read(8193)
    require(len(raw) <= 8192, 'preview viewer environment too large')
    expected = {
        'OASIS7_WORLD_SERVICE_ENDPOINT',
        'OASIS7_WORLD_SERVICE_PUBLIC_KEY',
        'OASIS7_WORLD_SERVICE_WORLD_ID',
        'OASIS7_WORLD_SERVICE_GENESIS_DIGEST',
        'OASIS7_WORLD_SERVICE_SCOPE',
        'OASIS7_WORLD_SERVICE_READ_PRIVATE_KEY',
    }
    env = {}
    for line in raw.decode('utf-8').splitlines():
        name, separator, value = line.partition('=')
        require(separator and value and name in expected and name not in env,
                'invalid preview viewer environment')
        env[name] = value
    require(env.keys() == expected, 'incomplete preview viewer environment')
    env.update({
        'PATH': os.defpath,
        'OASIS7_WORLD_SERVICE_ENDPOINT': f'http://127.0.0.1:{placeholder_port}',
        'OASIS7_LOCAL_WORLD_DIR': str(world),
        'OASIS7_LOCAL_NODE_CONFIG': str(keys / 'node-keypair.toml'),
        'OASIS7_LOCAL_NODE_ID': WORLD,
    })
    return env


def unused_loopback_ports(count):
    with ExitStack() as stack:
        listeners = [stack.enter_context(socket.socket()) for _ in range(count)]
        for listener in listeners:
            listener.bind(('127.0.0.1', 0))
        return [listener.getsockname()[1] for listener in listeners]


@contextmanager
def launcher_process(command, root, env):
    # A fixture failure must also clean up any descendants of the Launcher.
    with tempfile.TemporaryFile() as log:
        with child(command, root, env=env, stdin=subprocess.DEVNULL,
                   stdout=log, stderr=log, start_new_session=True) as process:
            try:
                yield process, log
            finally:
                try:
                    os.killpg(process.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass


def launcher_ready(process, output):
    deadline = monotonic() + START_TIMEOUT
    while monotonic() < deadline:
        raw = os.pread(output.fileno(), LAUNCHER_OUTPUT_LIMIT + 1, 0)
        require(len(raw) <= LAUNCHER_OUTPUT_LIMIT, 'Launcher startup output too large')
        value = re.search(rb'^- local world: http://127\.0\.0\.1:([1-9][0-9]{0,4})$', raw, re.M)
        server = re.search(rb'^- oasis7_local_server pid: ([1-9][0-9]*)$', raw, re.M)
        bridge = re.search(rb'^- viewer bridge pid: ([1-9][0-9]*)$', raw, re.M)
        if b'Launcher stack is ready.' in raw and value and server and bridge:
            port, server_pid, bridge_pid = (int(item[1]) for item in (value, server, bridge))
            require(port <= 65535 and server_pid != bridge_pid, 'invalid Launcher ready details')
            for pid in (server_pid, bridge_pid):
                parent = subprocess.run(
                    ['ps', '-o', 'ppid=', '-p', str(pid)],
                    capture_output=True, check=False, text=True, timeout=STOP_TIMEOUT,
                )
                require(parent.returncode == 0 and parent.stdout.strip() == str(process.pid),
                        'Launcher did not own the reported child')
            require_listening(process, port)
            return port, (server_pid, bridge_pid)
        require(process.poll() is None, 'Launcher exited before managed stack ready')
        sleep(0.025)
    raise ValueError('Launcher managed stack ready timeout')


@contextmanager
def adopted_child_reaper():
    if sys.platform != 'linux':
        yield False
        return
    # A PID-namespace init may not reap. Adopt the children only while
    # testing abrupt parent death, then collect their actual exit statuses.
    import ctypes

    prctl = ctypes.CDLL(None, use_errno=True).prctl
    old = ctypes.c_int()
    if prctl(37, ctypes.byref(old), 0, 0, 0) == -1:  # PR_GET_CHILD_SUBREAPER
        raise OSError(ctypes.get_errno(), 'could not inspect Linux child reaper')
    if prctl(36, 1, 0, 0, 0) == -1:  # PR_SET_CHILD_SUBREAPER
        raise OSError(ctypes.get_errno(), 'could not establish Linux child reaper')
    try:
        yield True
    finally:
        if prctl(36, old.value, 0, 0, 0) == -1:
            raise OSError(ctypes.get_errno(), 'could not restore Linux child reaper')


def require_children_reaped(pids, adopted=False):
    deadline = monotonic() + STOP_TIMEOUT
    pending = set(pids)
    while pending and monotonic() < deadline:
        for pid in tuple(pending):
            if adopted:
                try:
                    reaped, status = os.waitpid(pid, os.WNOHANG)
                except ChildProcessError:
                    pass
                else:
                    if reaped:
                        require(os.WIFEXITED(status) and os.WEXITSTATUS(status) == 0,
                                'managed child did not exit cleanly after its parent died')
                        pending.remove(pid)
                    continue
            try:
                os.kill(pid, 0)
            except ProcessLookupError:
                pending.remove(pid)
        if pending:
            sleep(0.025)
    require(not pending, 'Launcher left a managed child after exit')


def verify_first_projection(live):
    with socket.create_connection(('127.0.0.1', live), timeout=10) as conn, conn.makefile('rb') as reader:
        def send(request):
            conn.sendall(json.dumps(request).encode() + b'\n')
        send(dict(type='hello_v2', client='Launcher local probe', version=2, capabilities=[]))
        hello = read_json(reader.readline(65537))
        require(hello.get('type') == 'hello_ack' and hello.get('world_id') == WORLD, 'unexpected Viewer world')
        send(dict(type='subscribe', streams=['snapshot', 'events'], event_kinds=[]))
        send(dict(type='request_snapshot'))
        for _ in range(32):
            message = read_json(reader.readline(8 * 1024 * 1024 + 1))
            if message.get('type') == 'snapshot' and message.get('snapshot'):
                require(isinstance(message['snapshot'], dict) and 'runtime_snapshot' in message['snapshot'],
                        'Viewer omitted the runtime snapshot')
                return
        raise ValueError('missing Viewer snapshot')


def probe_launcher(launcher, root, world, keys):
    placeholder, live, bridge, viewer, other_live, other_bridge, other_viewer = (
        unused_loopback_ports(7)
    )
    env = launcher_environment(world, keys, placeholder)
    command = [launcher, '--no-open-browser',
               '--viewer-static-dir', launcher.parent.parent / 'web']

    def start(live_port, bridge_port, viewer_port):
        return launcher_process(
            command + ['--live-bind', f'127.0.0.1:{live_port}', '--web-bind',
                       f'127.0.0.1:{bridge_port}', '--viewer-host', '127.0.0.1',
                       '--viewer-port', str(viewer_port)],
            root, env,
        )

    with start(live, bridge, viewer) as (first, log):
        port, pids = launcher_ready(first, log)
        verify_first_projection(live)
        require(port != placeholder, 'Launcher used the provisioned placeholder port')
        with start(other_live, other_bridge, other_viewer) as (duplicate, _):
            require(duplicate.wait(timeout=START_TIMEOUT) == 75,
                    'duplicate Launcher writer did not exit with 75')
        require_listening(first, port)
        first.terminate()
        require(first.wait(timeout=STOP_TIMEOUT) == 0, 'Launcher did not stop cleanly')
        require_children_reaped(pids)

    with adopted_child_reaper() as adopted:
        with start(live, bridge, viewer) as (second, log):
            _, pids = launcher_ready(second, log)
            verify_first_projection(live)
            second.kill()
            require(second.wait(timeout=STOP_TIMEOUT) == -signal.SIGKILL,
                    'could not verify abrupt Launcher death')
            require_children_reaped(pids, adopted)

    with start(live, bridge, viewer) as (reopened, log):
        _, pids = launcher_ready(reopened, log)
        verify_first_projection(live)
        reopened.terminate()
        require(reopened.wait(timeout=STOP_TIMEOUT) == 0, 'reopened Launcher did not stop cleanly')
        require_children_reaped(pids)


def probe(directory, server_digest, chain_digest, launcher_digest=None):
    require(sys.platform in ('linux', 'darwin'), 'probe requires a native Linux/macOS bundle')
    directory = directory.resolve(strict=True) / 'bin'
    require(directory.is_dir() and not directory.is_symlink(), 'bundle bin directory is missing or linked')
    server = checked_member(directory, 'oasis7_local_server', server_digest)
    chain = checked_member(directory, 'oasis7_chain_runtime', chain_digest)
    launcher = (checked_member(directory, 'oasis7_game_launcher', launcher_digest)
                if launcher_digest is not None else None)
    with tempfile.TemporaryDirectory(prefix='oasis7-bundle-local-') as temporary:
        root = Path(temporary).resolve()
        keys = root / 'keys'
        keys.mkdir(mode=0o700)
        world = root / 'preview'
        setup(chain, root, 'provision-identity', '--config-dir', keys, '--node-id', WORLD)
        setup(chain, root, 'initialize-preview-world', '--root', world, '--key-dir', keys,
              '--world-id', WORLD, '--node-id', WORLD, '--genesis-nonce', token_hex(32),
              '--status-bind', '127.0.0.1:7319')
        with (world / 'viewer.public.json').open('rb') as public:
            config = public.read(PUBLIC_CONFIG_LIMIT + 1)
        require(len(config) <= PUBLIC_CONFIG_LIMIT, 'preview public config too large')
        expected = identity(read_json(config))
        command = [server, '--profile=local', '--world-dir', world, '--world-id', WORLD,
                   '--node-id', WORLD, '--node-config', keys / 'node-keypair.toml']
        foreground = dict(stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        with child(command, root, **foreground) as first:
            port = require_ready(first, expected)
            with child(command, root, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                       stderr=subprocess.DEVNULL) as duplicate:
                require(duplicate.wait(timeout=START_TIMEOUT) == 75,
                        'duplicate writer did not exit with 75')
            require_listening(first, port)
            shutdown(first)
        with child(command, root, **foreground) as reopened:
            require_ready(reopened, expected)
            shutdown(reopened)
        if launcher is not None:
            probe_launcher(launcher, root, world, keys)
    receipt = {
        'scope': 'bundle-local-server-lifecycle-only',
        'platform': sys.platform,
        'local_server_sha256': server_digest,
        'chain_runtime_sha256': chain_digest,
        'ready': True,
        'duplicate_writer_exit': 75,
        'clean_stdin_shutdowns': 2,
        'reopened_same_world_and_service': True,
    }
    if launcher is not None:
        receipt.update({
            'scope': 'bundle-local-server-and-default-launcher-lifecycle',
            'game_launcher_sha256': launcher_digest,
            'launcher_duplicate_writer_exit': 75,
            'launcher_children_reaped_after_signal_and_parent_death': True,
            'launcher_reopened_after_parent_death': True,
            'launcher_verified_live_snapshots': 3,
        })
    return receipt


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bundle-dir', type=Path, required=True)
    parser.add_argument('--local-server-sha256', required=True)
    parser.add_argument('--chain-runtime-sha256', required=True)
    parser.add_argument('--launcher-sha256', help='also probe the default local Launcher path')
    args = parser.parse_args()
    try:
        receipt = probe(args.bundle_dir, args.local_server_sha256, args.chain_runtime_sha256,
                        args.launcher_sha256)
    except (OSError, ValueError, subprocess.SubprocessError) as exc:
        parser.exit(1, f'local server probe failed: {exc}\n')
    print(json.dumps(receipt, sort_keys=True))


if __name__ == '__main__':
    main()
