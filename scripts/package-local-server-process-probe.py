#!/usr/bin/env python3
"""Opt-in local-server lifecycle probe for an already built Linux/macOS bundle.

Use digests from independently verified candidate evidence. This exercises
the named bundle members, not the Launcher default, authenticated gateway,
paid actions, or Stage S1 acceptance. It does not build or publish anything.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
from secrets import token_hex
import selectors
import socket
import subprocess
import sys
import tempfile
from contextlib import contextmanager
from time import monotonic


READY_LIMIT = 4096
PUBLIC_CONFIG_LIMIT = 65536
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


def probe(directory, server_digest, chain_digest):
    require(sys.platform in ('linux', 'darwin'), 'probe requires a native Linux/macOS bundle')
    directory = directory.resolve(strict=True) / 'bin'
    require(directory.is_dir() and not directory.is_symlink(), 'bundle bin directory is missing or linked')
    server = checked_member(directory, 'oasis7_local_server', server_digest)
    chain = checked_member(directory, 'oasis7_chain_runtime', chain_digest)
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
    return {
        'scope': 'bundle-local-server-lifecycle-only',
        'platform': sys.platform,
        'local_server_sha256': server_digest,
        'chain_runtime_sha256': chain_digest,
        'ready': True,
        'duplicate_writer_exit': 75,
        'clean_stdin_shutdowns': 2,
        'reopened_same_world_and_service': True,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bundle-dir', type=Path, required=True)
    parser.add_argument('--local-server-sha256', required=True)
    parser.add_argument('--chain-runtime-sha256', required=True)
    args = parser.parse_args()
    try:
        receipt = probe(args.bundle_dir, args.local_server_sha256, args.chain_runtime_sha256)
    except (OSError, ValueError, subprocess.SubprocessError) as exc:
        parser.exit(1, f'local server probe failed: {exc}\n')
    print(json.dumps(receipt, sort_keys=True))


if __name__ == '__main__':
    main()
