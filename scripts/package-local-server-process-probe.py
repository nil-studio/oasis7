#!/usr/bin/env python3
"""Local-server lifecycle probe for an already built Linux/macOS bundle.

Use digests from independently verified candidate evidence. Supplying a
Launcher and worker digest pair also exercises Linux local gateway enrollment
and HTTPS restart. This does not qualify a signed gameplay transaction.
"""
import argparse
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
from secrets import token_hex
import selectors
import signal
import socket
import ssl
import subprocess
import sys
import tempfile
from contextlib import contextmanager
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


def launcher_environment(world):
    return {
        'PATH': os.defpath,
        'OASIS7_LOCAL_WORLD_DIR': str(world),
        'OASIS7_LOCAL_NODE_CONFIG': str(world / 'gateway.json'),
        'OASIS7_LOCAL_NODE_ID': WORLD,
    }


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
        value = re.search(rb'^- URL: https://127\.0\.0\.1:([1-9][0-9]{0,4})/$', raw, re.M)
        server = re.search(rb'^- oasis7_local_server pid: ([1-9][0-9]*)$', raw, re.M)
        if b'Launcher stack is ready.' in raw and value and server:
            port, pid = int(value[1]), int(server[1])
            require(port <= 65535, 'invalid Launcher ready details')
            # The managed gateway probe is Linux-only. The installer image
            # provides procfs but may have no procps package.
            status = Path(f'/proc/{pid}/status').read_bytes()
            parent = re.search(rb'^PPid:[ \t]+([0-9]+)$', status, re.M)
            require(parent is not None and int(parent[1]) == process.pid and process.poll() is None,
                    'Launcher did not own the reported child')
            return port, (pid,)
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


def gateway_request(world, port, path, payload=None):
    context = ssl.create_default_context(cafile=str(world / 'local-ca.pem'))
    context.minimum_version = ssl.TLSVersion.TLSv1_3
    context.set_alpn_protocols(['http/1.1'])
    conn = http.client.HTTPSConnection('127.0.0.1', port, context=context, timeout=STOP_TIMEOUT)
    try:
        conn.connect()
        require(conn.sock.selected_alpn_protocol() == 'http/1.1', 'missing gateway ALPN')
        if payload is None:
            conn.request('GET', path)
        else:
            conn.request('POST', path, body=payload,
                         headers={'Origin': f'https://127.0.0.1:{port}', 'Content-Type': 'text/plain'})
        response = conn.getresponse()
        require(response.status == 200, f'gateway rejected {path} ({response.status})')
        body = response.read(PUBLIC_CONFIG_LIMIT + 1)
        require(len(body) <= PUBLIC_CONFIG_LIMIT, 'gateway response too large')
        if payload is None:
            expected = 'text/html' if path == '/' else 'application/json'
            require(body and response.headers.get_content_type() == expected
                    and response.headers.get('Content-Length') == str(len(body))
                    and not response.headers.get('Content-Encoding'), 'invalid gateway asset')
        return body
    finally:
        conn.close()


def enroll(process, world, port):
    private = world / 'enroll.url'
    deadline = monotonic() + START_TIMEOUT
    while not private.exists():
        require(process.poll() is None and monotonic() < deadline, 'no private enrollment URL')
        sleep(0.025)
    require(not private.is_symlink() and private.stat().st_mode & 0o077 == 0, 'public enrollment URL')
    with private.open('rb') as handle:
        url = handle.read(256).strip()
    prefix = f'https://127.0.0.1:{port}/#'.encode()
    require(url.startswith(prefix) and re.fullmatch(rb'[a-f0-9]{64}', url[len(prefix):]),
            'unexpected enrollment origin or token')
    config = read_json(gateway_request(world, port, '/local-config.json'))
    require(config.get('enroll') is True and config.get('worldId') == WORLD
            and re.fullmatch(r'[a-f0-9]{64}', str(config.get('servicePublicKey'))),
            'invalid public enrollment binding')
    # Generate a fresh probe-only Ed25519 owner. No key or token enters argv.
    key = subprocess.run(['openssl', 'genpkey', '-algorithm', 'ed25519'],
                         capture_output=True, check=True, timeout=STOP_TIMEOUT)
    public = subprocess.run(['openssl', 'pkey', '-pubout', '-outform', 'DER'],
                            input=key.stdout, capture_output=True, check=True, timeout=STOP_TIMEOUT)
    require(len(public.stdout) == 44 and public.stdout[:12].hex() == '302a300506032b6570032100',
            'unexpected owner public key format')
    owner = public.stdout[12:].hex()
    gateway_request(world, port, '/local-owner', url[len(prefix):] + b':' + owner.encode())
    return owner, config['servicePublicKey']


def probe_launcher(launcher, root, worker):
    with socket.socket() as listener:
        listener.bind(('127.0.0.1', 0))
        port = listener.getsockname()[1]
    world = root / 'gateway'
    web = launcher.parent.parent / 'web'
    require(web.is_dir() and not web.is_symlink(), 'invalid gateway static directory')
    setup(sys.executable, root, '-I', Path(__file__).resolve().with_name('package-provision-local-gateway.py'),
          '--world-dir', world, '--world-id', WORLD, '--node-id', WORLD, '--worker', worker,
          '--viewer-static-dir', web, '--bind', f'127.0.0.1:{port}')
    env = launcher_environment(world)

    def start():
        return launcher_process([launcher, '--no-open-browser', '--viewer-static-dir', web,
                                 '--viewer-host', '127.0.0.1', '--viewer-port', str(port)],
                                root, env)

    def verify(process, output):
        actual_port, pids = launcher_ready(process, output)
        require(port == actual_port, 'Launcher opened an unexpected endpoint')
        gateway_request(world, port, '/')
        current = read_json(gateway_request(world, port, '/local-config.json'))
        current_world, _ = identity({'world': current.get('world'),
                                     'service_public_key': current.get('servicePublicKey')})
        require((current.get('ownerPublicKey'), current.get('servicePublicKey')) == pins
                and 'enroll' not in current, 'gateway owner or service pin changed')
        return current_world, pids

    with start() as (first, log):
        pins = enroll(first, world, port)
        expected, pids = verify(first, log)
        with start() as (duplicate, _):
            require(duplicate.wait(timeout=START_TIMEOUT) == 75,
                    'duplicate Launcher writer did not exit with 75')
        gateway_request(world, port, '/local-config.json')
        first.terminate()
        require(first.wait(timeout=STOP_TIMEOUT) == 0, 'Launcher did not stop cleanly')
        require_children_reaped(pids)

    with adopted_child_reaper() as adopted:
        with start() as (second, log):
            current, pids = verify(second, log)
            require(current == expected, 'gateway identity changed after restart')
            second.kill()
            require(second.wait(timeout=STOP_TIMEOUT) == -signal.SIGKILL,
                    'could not verify abrupt Launcher death')
            require_children_reaped(pids, adopted)

    with start() as (reopened, log):
        current, pids = verify(reopened, log)
        require(current == expected, 'gateway identity changed after parent death')
        reopened.terminate()
        require(reopened.wait(timeout=STOP_TIMEOUT) == 0, 'reopened Launcher did not stop cleanly')
        require_children_reaped(pids)


def probe(directory, server_digest, chain_digest, launcher_digest=None, worker_digest=None):
    require(sys.platform in ('linux', 'darwin'), 'probe requires a native Linux/macOS bundle')
    directory = directory.resolve(strict=True) / 'bin'
    require(directory.is_dir() and not directory.is_symlink(), 'bundle bin directory is missing or linked')
    server = checked_member(directory, 'oasis7_local_server', server_digest)
    chain = checked_member(directory, 'oasis7_chain_runtime', chain_digest)
    require((launcher_digest is None) == (worker_digest is None),
            'provide both Launcher and worker SHA-256 digests')
    require(launcher_digest is None or sys.platform == 'linux', 'managed gateway requires Linux')
    worker = (checked_member(directory, 'oasis7-wasm-worker', worker_digest)
              if worker_digest is not None else None)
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
        command = [server, '--profile=node', '--world-dir', world, '--world-id', WORLD,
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
            probe_launcher(launcher, root, worker)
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
            'worker_sha256': worker_digest,
            'launcher_verified_tls_gateway_bindings': 3,
        })
    return receipt


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bundle-dir', type=Path, required=True)
    parser.add_argument('--local-server-sha256', required=True)
    parser.add_argument('--chain-runtime-sha256', required=True)
    parser.add_argument('--launcher-sha256', help='also probe the default local Launcher path')
    parser.add_argument('--worker-sha256', help='verified worker digest for the default Launcher')
    args = parser.parse_args()
    try:
        receipt = probe(args.bundle_dir, args.local_server_sha256, args.chain_runtime_sha256,
                        args.launcher_sha256, args.worker_sha256)
    except (OSError, ValueError, subprocess.SubprocessError, http.client.HTTPException) as exc:
        parser.exit(1, f'local server probe failed: {exc}\n')
    print(json.dumps(receipt, sort_keys=True))


if __name__ == '__main__':
    main()
