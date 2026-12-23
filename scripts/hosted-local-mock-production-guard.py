#!/usr/bin/env python3
"""Check Launcher retires mock funding and Chain Runtime gates it in production."""
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile


CHAIN_REJECTION = 'Hosted local-mock funding requires a binary built with feature test_tier_required'
LAUNCHER_REJECTION = 'is no longer accepted by Launcher; configure the World Service separately'
FUNDING_OPTIONS = (
    ('--chain-local-standalone-test',),
    ('--local-test-provider-authority', 'authority.json'),
    ('--local-test-provider-wasm', 'provider.wasm'),
    ('--local-test-provider-metadata', 'provider.metadata.json'),
    ('--local-test-provider-finality-block-hash', 'blake3:' + '0' * 64),
    ('--local-test-provider-session-mode', 'hosted_public_join'),
)
LAUNCHER_OPTIONS = (
    ('--chain-enable',),
    *FUNDING_OPTIONS,
    ('--provider-bootstrap-authority', 'authority.json'),
)
ROOT = Path(__file__).resolve().parent.parent
TARGETS = {
    'oasis7_chain_runtime': ('oasis7_chain_runtime', {'wasmtime'}),
    'oasis7_game_launcher': ('oasis7_launcher_backend', set()),
}


def verify(manifest):
    executables = {}
    for line in Path(manifest).read_text().splitlines():
        if not line.startswith('{'):
            continue
        artifact = json.loads(line)
        name = artifact.get('target', {}).get('name')
        if artifact.get('reason') != 'compiler-artifact' or name not in TARGETS or not artifact.get('executable'):
            continue
        package, required_features = TARGETS[name]
        package_manifest = artifact.get('manifest_path')
        assert package_manifest and Path(package_manifest).resolve() == ROOT / 'crates' / package / 'Cargo.toml', (name, package_manifest)
        assert artifact['target'].get('kind') == ['bin'], (name, artifact['target'])
        assert artifact.get('profile', {}).get('test') is False, (name, artifact.get('profile'))
        features = set(artifact['features'])
        assert required_features <= features, (name, features)
        assert not features.intersection({'test_tier_required', 'test_tier_full'}), (name, features)
        assert name not in executables, name
        executables[name] = Path(artifact['executable']).resolve(strict=True)
    assert set(executables) == set(TARGETS), executables
    chain_args = [
        *(arg for option in FUNDING_OPTIONS for arg in option),
        '--agent-decision-source', 'provider_backed',
        '--agent-provider-backend', 'provider_local_mock',
        '--agent-provider-contract', 'worldsim_provider_v1',
        '--agent-provider-transport', 'loopback_http',
        '--agent-execution-lane', 'player_parity',
    ]
    with tempfile.TemporaryDirectory(prefix='oasis7-chain-production-guard-') as directory:
        verify_rejection(executables['oasis7_chain_runtime'], chain_args, CHAIN_REJECTION,
                         directory, dict(os.environ, RUST_LOG='error'))
    print('oasis7_chain_runtime: production Hosted mock funding rejected')

    with tempfile.TemporaryDirectory(prefix='oasis7-launcher-production-guard-') as directory:
        root = Path(directory)
        local_server = root / 'oasis7_local_server'
        child_marker = root / 'local-server-started'
        local_server.write_text('#!/bin/sh\nprintf started > "${0%/*}/local-server-started"\n')
        local_server.chmod(0o755)
        environment = dict(os.environ, RUST_LOG='error',
                           OASIS7_LOCAL_SERVER_BIN=str(local_server),
                           OASIS7_SERVICE_GATEWAY_BIN=str(local_server),
                           OASIS7_LOCAL_WORLD_DIR=str(root / 'world'),
                           OASIS7_LOCAL_NODE_CONFIG=str(root / 'node.json'),
                           OASIS7_LOCAL_NODE_ID='guard-node',
                           OASIS7_WORLD_SERVICE_ENDPOINT='http://127.0.0.1:5841')
        for option in LAUNCHER_OPTIONS:
            verify_rejection(executables['oasis7_game_launcher'],
                             ['--no-open-browser', *option],
                             f'{option[0]} {LAUNCHER_REJECTION}', directory, environment)
            assert not child_marker.exists(), (option[0], 'Launcher started a local server')
    print('oasis7_game_launcher: retired funding options individually rejected before startup')


def verify_rejection(executable, args, rejection, directory, environment):
    process = subprocess.Popen([str(executable), *args], cwd=directory, env=environment,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                               start_new_session=True)
    try:
        stdout, stderr = process.communicate(timeout=10)
        assert process.returncode == 1 and rejection in stdout + stderr, (
            executable.name, args, process.returncode, stdout, stderr)
    finally:
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        process.wait()


if __name__ == '__main__':
    verify(sys.argv[1])
