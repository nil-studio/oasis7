#!/usr/bin/env python3
"""Warm the actual component CI compile contexts in their matching image.

Trace refs: O7-REQ-d9292810-5229-417f-9fc8-262ee04759c7.
No test process or validation receipt is produced. Trusted writer identity and
final compressed-archive capacity admission remain in the cache workflow.
"""
import argparse
import os
import re
from pathlib import Path
import subprocess


ROOT = Path(__file__).resolve().parent.parent
PROFILES = ('native', 'node', 'net', 'launcher', 'tooling', 'support', 'viewer')


def build_variants(root, profile):
    """Keep separate feature contexts; wider unions do not warm the readers."""
    if profile not in PROFILES:
        raise ValueError('unknown image cache compile profile')
    variants = []

    def cargo(name, action, selectors, environment=None):
        command = ['cargo', action, '--locked', *selectors]
        if action == 'test':
            command.append('--no-run')
        variants.append((name, command, environment or {}))

    def native(name, selectors):
        # Check warms the dependency metadata used by the consumer's Clippy;
        # test --no-run warms its separate test-codegen dependency context.
        cargo(name + '-check', 'check', selectors)
        cargo(name + '-test', 'test', selectors)

    if profile == 'native':
        native('consensus', ['-p', 'oasis7_consensus', '--lib'])
        native('storage-libs', ['-p', 'oasis7_cas', '-p', 'oasis7_formal_protocol', '-p', 'oasis7_protected_bft', '--lib'])
        if (root / 'crates/oasis7_distfs/tests/incremental_industry_jobs.rs').is_file():
            cargo('distfs-check', 'check', [
                '-p', 'oasis7_distfs', '--lib', '--bin', 'oasis7_durability_endpoint',
                '--test', 'incremental_industry_jobs',
            ])
            cargo('distfs-test', 'test', ['-p', 'oasis7_distfs', '--lib', '--bin', 'oasis7_durability_endpoint'])
            cargo('distfs-industry-test', 'test', ['-p', 'oasis7_distfs', '--test', 'incremental_industry_jobs'])
        else:
            native('distfs', ['-p', 'oasis7_distfs', '--lib', '--bin', 'oasis7_durability_endpoint'])
    elif profile == 'node':
        native('node', ['-p', 'oasis7_node', '--lib'])
    elif profile == 'net':
        native('net', ['-p', 'oasis7_net', '--lib'])
        cargo('if-watch', 'test', ['--manifest-path', './vendor/if-watch-3.2.2/Cargo.toml',
                                  '--target-dir', './target', '--all-features', '--lib'])
        native('net-libp2p', ['-p', 'oasis7_net', '--features', 'libp2p', '--lib'])
        snow = ['--manifest-path', './vendor/snow-0.10.0/Cargo.toml']
        crypto = 'default-resolver,use-curve25519,use-blake2,use-chacha20poly1305'
        cargo('snow-resolvers', 'test', [*snow, '--features', 'ring-resolver,vector-tests', '--lib', '--tests'])
        cargo('snow-minimal', 'test', [*snow, '--no-default-features', '--lib', '--tests'])
        cargo('snow-crypto', 'test', [*snow, '--no-default-features', '--features', crypto, '--lib', '--tests'])
        # Reuse the actual CI pin; compiler flags and toolchain select distinct
        # dependency artifacts, including when AVX execution is unavailable.
        workflow = (root / '.github/workflows/rust.yml').read_text()
        nightly = re.search(r'^  OASIS7_WASM_TOOLCHAIN: (\S+)$', workflow, re.M)
        if nightly is None:
            raise ValueError('missing pinned WASM toolchain')
        nightly_env = {'RUSTUP_TOOLCHAIN': nightly.group(1)}
        avx = {'RUSTFLAGS': '--cfg curve25519_dalek_backend="avx512" -C target-feature=+avx512ifma,+avx512vl'}
        cargo('snow-nightly', 'test', [*snow, '--features', 'vector-tests', '--lib', '--tests'], nightly_env)
        cargo('custody-avx512', 'test', ['--target', 'x86_64-unknown-linux-gnu', '-p', 'oasis7_custody_core', '--test', 'ed25519_compat'], avx)
        cargo('snow-nightly-avx512', 'test', ['--target', 'x86_64-unknown-linux-gnu', *snow, '--features', 'vector-tests', '--lib', '--tests'], nightly_env | avx)
        cargo('snow-wasm', 'check', [*snow, '--target', 'wasm32-unknown-unknown',
                                    '--no-default-features', '--features', crypto])
        wasm = {'CC_wasm32_unknown_unknown': 'clang', 'AR_wasm32_unknown_unknown': 'llvm-ar'}
        cargo('net-wasm', 'check', ['-p', 'oasis7_net', '--no-default-features',
                                   '--target', 'wasm32-unknown-unknown'], wasm)
        cargo('node-wasm', 'check', ['-p', 'oasis7_node', '--features', 'libp2p',
                                    '--target', 'wasm32-unknown-unknown'], wasm)
    elif profile == 'support':
        # Use the image lane's baseline feature contexts. The host-only game
        # client and local signer stay in their existing host cache family.
        cargo('context-test', 'test', ['-p', 'oasis7_context', '--all-targets'])
        cargo('wasm-executor-all-test', 'test', ['-p', 'oasis7_wasm_executor', '--features', 'wasmtime', '--all-targets'])
        if (root / 'tools/action_seed_codegen/Cargo.toml').is_file():
            native('action-seed-codegen', ['-p', 'action_seed_codegen', '--all-targets'])
            if (root / 'tools/action_seed_codegen/tests/fixtures/json_features/Cargo.toml').is_file():
                json_features = [
                    '--manifest-path', './tools/action_seed_codegen/tests/fixtures/json_features/Cargo.toml',
                    '--target-dir', './target',
                ]
                cargo('action-seed-json-features-normal', 'test', [*json_features, '--lib'])
                cargo('action-seed-json-features-preserve', 'test', [*json_features, '--lib', '--features', 'preserve'])
        # Warm the heavy workspace-support-other (image) compile contexts that
        # otherwise cold-compile for 20+ minutes on every expanded PR.
        cargo('dev-test-worker-lib-test', 'test', ['-p', 'oasis7_dev_test_worker', '--lib'])
        cargo('dev-test-worker-material-example', 'test', ['-p', 'oasis7_client_storage', '--example', 'dev_test_worker_material'])
        cargo('dev-test-worker-wasm-check', 'clippy', ['-p', 'oasis7_dev_test_worker', '--target', 'wasm32-unknown-unknown', '--no-deps'])
        cargo('dev-test-worker-wasm-release', 'build', ['-p', 'oasis7_dev_test_worker', '--release', '--target', 'wasm32-unknown-unknown'])
        cargo('pixel-world-bridge-test', 'test', ['-p', 'pixel_world_bridge', '--lib'])
        native('model-provider', ['-p', 'oasis7_model_provider', '--all-targets'])
        cargo('agent-harness-check', 'check', ['-p', 'oasis7_agent_harness', '--all-targets'])
        cargo('agent-harness-test', 'test', ['-p', 'oasis7_agent_harness', '--lib'])
        cargo('browser-game-client-check', 'check', ['-p', 'oasis7_browser_game_client', '--all-targets'])
        cargo('browser-game-client-test', 'test', ['-p', 'oasis7_browser_game_client', '--lib'])
        cargo('client-storage-check', 'check', ['-p', 'oasis7_client_storage', '--all-targets'])
        cargo('client-storage-test', 'test', ['-p', 'oasis7_client_storage', '--lib'])
        cargo('signer-protocol-check', 'check', ['-p', 'oasis7_signer_protocol', '--all-targets'])
        cargo('signer-protocol-test', 'test', ['-p', 'oasis7_signer_protocol', '--lib'])
        cargo('secure-envelope-test', 'test', ['-p', 'oasis7_secure_envelope', '--all-targets'])
        cargo('client-api-test', 'test', ['-p', 'oasis7_client_api', '--lib'])
        cargo('agent-api-check', 'check', ['-p', 'oasis7_agent_api', '--all-targets'])
        cargo('agent-api-test', 'test', ['-p', 'oasis7_agent_api'])
        cargo('private-fs-test', 'test', ['-p', 'oasis7_private_fs', '--lib'])
        cargo('proto-test', 'test', ['-p', 'oasis7_proto', '--lib'])
        cargo('wasm-build-test', 'test', ['-p', 'oasis7_wasm_build', '--lib'])
    elif profile == 'viewer':
        # Warm the exact software-safe WASM release build invoked by
        # crates/oasis7_viewer/scripts/finalize-software-safe-build.mjs and the
        # two host dev orthogonal fixture examples built by viewer_js_required
        # so viewer PRs hit warm dependencies instead of cold-compiling on every run.
        cargo('viewer-wasm-release', 'build', [
            '--config', 'profile.release.lto="off"',
            '--config', 'profile.release.package.oasis7_browser_game_client.opt-level="s"',
            '--config', 'profile.release.package.pixel_world_bridge.opt-level="s"',
            '-p', 'oasis7_browser_game_client',
            '-p', 'pixel_world_bridge',
            '--target', 'wasm32-unknown-unknown',
            '--release',
        ])
        cargo('viewer-orthogonal-client-examples', 'build', [
            '-p', 'oasis7_browser_game_client',
            '--example', 'orthogonal_browser_fixture',
            '--example', 'orthogonal_session_fixture',
        ])
        cargo('viewer-orthogonal-world-example', 'build', [
            '-p', 'oasis7_world_service',
            '--no-default-features',
            '--example', 'orthogonal_browser_blob_fixture',
        ])
    else:
        # Tooling's real repository work resolves the standalone lockfiles.
        # Its temporary Rust fixtures are local and do not share root targets.
        # Reuse the consumer's discovery, keeping root and standalone resolution
        # locked, without inventing compilation solely to populate this cache.
        variants.append(('tooling-locked-metadata', ['bash', 'scripts/check-standalone-tool-lockfiles.sh'], {
            'OASIS7_LOCAL_CHECK': '1', 'OASIS7_CI_RUN_RUST_BASELINE': 'true',
            'OASIS7_STANDALONE_TOOL_REPO_ROOT': str(root),
        }))
    return variants


def build(root, profile):
    variants = build_variants(root, profile)
    environment = {key: value for key, value in os.environ.items() if key != 'RUSTC_WRAPPER'}
    for name, command, overrides in variants:
        print('image_cache_variant=' + name + ' command=' + ' '.join(command), flush=True)
        subprocess.run(command, cwd=root, env=environment | overrides, check=True)
    print(f'image_cache_complete profile={profile} variants={len(variants)} verification=false', flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--profile', required=True, choices=PROFILES)
    parser.add_argument('--repo-root', type=Path, default=ROOT)
    args = parser.parse_args()
    build(args.repo_root.resolve(), args.profile)


if __name__ == '__main__':
    main()
