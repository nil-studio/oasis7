#!/usr/bin/env python3
"""Report cache storage and safely retire trusted cache generations.

Trace refs: O7-REQ-d9292810-5229-417f-9fc8-262ee04759c7.
No cache payload is restored here. Remote maintenance is advisory, defaults to
read-only, and only deletes explicitly anchored main workspaces, enumerated
retired schema generations, compatible dependency redundancy with recovery,
or migrated Rust namespaces.
"""
import argparse
from collections import Counter, defaultdict
from datetime import datetime
import html
import importlib.util
import json
import os
from pathlib import Path
import re
import sys
import time
from types import SimpleNamespace
from urllib.error import HTTPError, URLError
from urllib.request import HTTPRedirectHandler, Request, build_opener

sys.dont_write_bytecode = True
_policy_spec = importlib.util.spec_from_file_location('maintenance_policy', Path(__file__).with_name('ci-cache-policy.py'))
policy = importlib.util.module_from_spec(_policy_spec)
_policy_spec.loader.exec_module(policy)

FORMAL_MAX_BYTES = policy.FAMILIES['formal']['max_bytes']
FORMAL_KEEP_GENERATIONS = policy.FAMILIES['formal']['keep_generations']
MAX_REQUESTS = 60
MAX_SECONDS = 120
PAGE_SIZE = 100
# GitHub limits workflow-run queries using status to 1,000 results.
MAX_FILTERED_RUNS = 1000
ACTIVE_RUN_INVENTORY_ATTEMPTS = 3
ACTIVE_RUN_STATUSES = ('requested', 'pending', 'waiting', 'queued', 'in_progress')
MAIN_REF = 'refs/heads/main'
WORKFLOW_PATH = '.github/workflows/rust.yml'
FULL_WORKFLOW_PATH = '.github/workflows/rust-full.yml'
RUST_WORKFLOW_PATHS = (WORKFLOW_PATH, FULL_WORKFLOW_PATH)
ECS_WORKFLOW_PATH = '.github/workflows/ecs-packages.yml'
RELEASE_WORKFLOW_PATH = '.github/workflows/release-packages.yml'
# The pinned Swatinem action's src/config.ts uses HASH_LENGTH=8 for both hashes.
RUST_KEY = re.compile(r'v0-rust-(?P<family>[A-Za-z0-9_]+(?:-[A-Za-z0-9_]+)*)-'
                      r'(?P<platform>Linux|Windows_NT|Darwin)-(?P<arch>x64|arm64)-'
                      r'(?P<environment>[0-9a-f]{8})-[0-9a-f]{8}\Z', re.ASCII)
LEGACY_DEPENDENCY_NAMESPACES = frozenset(('ci-shared-native-trusted-v4', 'oasis7-ecs-native-linux-ecs-v2'))
RUST_IMAGE_DEPENDENCY_NAMESPACE = 'ci-rust-build-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e'
DEPENDENCY_PLATFORMS = {
    'ci-ordinary-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e':
        frozenset({('Linux', 'x64')}),
    'ci-rust-full-regression-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163-native-v1':
        frozenset({('Linux', 'x64')}),
    RUST_IMAGE_DEPENDENCY_NAMESPACE: frozenset({('Linux', 'x64')}),
    **{name: frozenset({('Linux', 'x64')}) for name in (
        'ci-rust-build-components-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
        'ci-rust-wasm-build-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163',
        'ci-rust-package-runtime-e1e6bcfd2b463851b8ced9ac7862a0db2837216abc52221584c78c1c28637caa',
        'ci-rust-viewer-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64')},
    **{name: frozenset({('Linux', 'x64')}) for name in LEGACY_DEPENDENCY_NAMESPACES},
    'oasis7-ecs-native-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e':
        frozenset({('Linux', 'x64')}),
    'hosted-login-linux-x86-64-ci-rust-build-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e':
        frozenset({('Linux', 'x64')}),
    'ci-formal-debug-deps-trusted-v1': frozenset({('Linux', 'x64')}),
    'ci-formal-endpoint-deps-trusted-v1': frozenset({('Linux', 'x64')}),
    'ci-formal-debug-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e':
        frozenset({('Linux', 'x64')}),
    'ci-formal-endpoint-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e':
        frozenset({('Linux', 'x64')}),
    'release-packages-web-wasm-trusted-v3': frozenset({('Linux', 'x64')}),
    'ci-rust-release-web-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64':
        frozenset({('Linux', 'x64')}),
    'oasis7-package-native-Linux-native-packaging-trusted-v2': frozenset({('Linux', 'x64')}),
    'oasis7-package-native-linux-x64-packaging-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e':
        frozenset({('Linux', 'x64')}),
    'ci-rust-windows-qualification-v1': frozenset({('Windows_NT', 'x64')}),
    'release-packages-package-native-Windows-native-trusted-v2': frozenset({('Windows_NT', 'x64')}),
    'release-packages-package-native-macOS-x86_64-apple-darwin-trusted-v2':
        frozenset({('Darwin', 'arm64'), ('Darwin', 'x64')}),
}
DEPENDENCY_NAMESPACES = frozenset(DEPENDENCY_PLATFORMS)
_RAW_RETIRED_NAMESPACES = {
    'ci-shared-native-trusted-v3': 'ci-shared-native-trusted-v4',
    'ci-full-regression-trusted-v2': 'ci-shared-native-trusted-v4',
    **{f'release-packages-release-gate-{shard}-trusted-v2': 'ci-shared-native-trusted-v4'
       for shard in ('runtime-core', 'runtime-support', 'runtime-sync', 'soak')},
    'release-packages-web-wasm-trusted-v2': 'release-packages-web-wasm-trusted-v3',
    'oasis7-ecs-native-linux-packaging-v1': 'oasis7-ecs-native-linux-ecs-v2',
    'oasis7-ecs-native-linux-ecs-v1': 'oasis7-ecs-native-linux-ecs-v2',
    'ci-ordinary-image-f121df903f97527a7097134d39f25822c46a3775152768a9cbd591fe65ee987c':
        'ci-ordinary-image-f040c955c6dc3dec7ab96647b63bdbdb5c7516b3284a8489645e8b5f6f1d6616',
    'ci-ordinary-image-714b3f428097659c56639b37083269f04a67f1dcbde56cdcef501a7b18d3c7a8':
        'ci-ordinary-image-f040c955c6dc3dec7ab96647b63bdbdb5c7516b3284a8489645e8b5f6f1d6616',
    'ci-ordinary-image-33c05cc739031fe501ec946fe88c1bce664c0c7dacba2ed7499b31e6ca4571bd':
        'ci-ordinary-image-f040c955c6dc3dec7ab96647b63bdbdb5c7516b3284a8489645e8b5f6f1d6616',
    'ci-ordinary-image-d0654390e7ca8f91c131590ea831b9ea4f2984df43862c2ba7346c8aa3c92e92':
        'ci-ordinary-image-f040c955c6dc3dec7ab96647b63bdbdb5c7516b3284a8489645e8b5f6f1d6616',
    'ci-rust-build-0b13d0b5ba9051617eb6ab77a5af324f066af79bb2753d664b780535c2fe13a3':
        RUST_IMAGE_DEPENDENCY_NAMESPACE,
    'ci-rust-build-822b05e151a77828e600b742ac3ec80449fbc41be107fcd724b20ce01a5afbf2':
        RUST_IMAGE_DEPENDENCY_NAMESPACE,
    'ci-rust-build-cdc889675ddb97eb24bb13bf1f49722efb4750d2a01094b8676996c4f95f46c6':
        RUST_IMAGE_DEPENDENCY_NAMESPACE,
    'ci-rust-build-d35b866df7219a041165b3da463865465f8c3ab481a315c2b9a5afe23c92cecc':
        RUST_IMAGE_DEPENDENCY_NAMESPACE,
    'ci-rust-build-fe9fdd6aa6c08b4b8d921c6f91df8b2a295835d3af2b0e1f66738aa628c044bd':
        RUST_IMAGE_DEPENDENCY_NAMESPACE,
    'ci-rust-build-3dee46c4b06f308d97a8f681f07e4877fb530acd3a0cba73e119a023e70f7b63':
        RUST_IMAGE_DEPENDENCY_NAMESPACE,
    'ci-rust-build-27bf5d464536fc0a23f591a67ed078a25a44ed419b730bffe3bde8c9acb453be':
        RUST_IMAGE_DEPENDENCY_NAMESPACE,
    'ci-rust-build-bc886637f7bf153dfb60df5c8f56e82949a8f4d9ec2ffd571750eae2fe1a795f':
        'ci-rust-build-components-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-rust-build-components-fe9fdd6aa6c08b4b8d921c6f91df8b2a295835d3af2b0e1f66738aa628c044bd':
        'ci-rust-build-components-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-rust-build-components-3dee46c4b06f308d97a8f681f07e4877fb530acd3a0cba73e119a023e70f7b63':
        'ci-rust-build-components-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-rust-build-components-27bf5d464536fc0a23f591a67ed078a25a44ed419b730bffe3bde8c9acb453be':
        'ci-rust-build-components-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-rust-wasm-build-57c5784d5c038fbd43037bdf2b6c1bdaed3a5e4433354b21a5eee39797da3aa6':
        'ci-rust-wasm-build-89efcdde2602461c01aa48a2b9043fe2caf42b8a4c8233beef8aaa4bd55ee1ae',
    'ci-rust-wasm-build-5e3dc8fb747a34365bee2111549e2f81c00dbc78e418d98c2bef8d5c8821d35c':
        'ci-rust-wasm-build-89efcdde2602461c01aa48a2b9043fe2caf42b8a4c8233beef8aaa4bd55ee1ae',
    'ci-rust-wasm-build-a6e7dfa8d470523269307e814d3d7e23d7c7f70e8a36c996edbedfad7323780b':
        'ci-rust-wasm-build-89efcdde2602461c01aa48a2b9043fe2caf42b8a4c8233beef8aaa4bd55ee1ae',
    'ci-rust-package-runtime-bcd9594800f20b3cbf015cfb0a2b7ee521ba4433e06961516e392f2664783adf':
        'ci-rust-package-runtime-48e81d11cd3b7f7195d262ecdb86e01effbe3fa6727d6eaebaf496a898ebc46e',
    'ci-rust-package-runtime-9b6b5e9dc7d503d4c1ad98b05291fa7b1d3d8537de514505c18afe307c60780b':
        'ci-rust-package-runtime-48e81d11cd3b7f7195d262ecdb86e01effbe3fa6727d6eaebaf496a898ebc46e',
    'ci-rust-package-runtime-b11500c84ee7dbbe0334361784b7fe56a28b3002d738b4347bfaf4a7153b183f':
        'ci-rust-package-runtime-48e81d11cd3b7f7195d262ecdb86e01effbe3fa6727d6eaebaf496a898ebc46e',
    'ci-rust-release-web-1fdcfa0cf785b53080b6e9d1518b17b3c5e14b6605824138520d96d7de3f73f5':
        'ci-rust-release-web-bd1204a30a5e493b52468660c30f302baf577a651619967b6c584865e69fd71b',
    'ci-rust-release-web-c1f5148d4b671f0a79531f563266d3a2c3f01e69b481288782e5f67eedb787ef':
        'ci-rust-release-web-bd1204a30a5e493b52468660c30f302baf577a651619967b6c584865e69fd71b',
    'ci-rust-release-web-3b9962679f4ac2f5a22ae7e22e17985fe8fa220127be5172560869f9e4d23c02':
        'ci-rust-release-web-bd1204a30a5e493b52468660c30f302baf577a651619967b6c584865e69fd71b',
    'oasis7-ecs-native-image-68c879968b0a578cbb76874d236998ef1c0b3369e456995ecad7f79ce1f4ba42':
        'oasis7-ecs-native-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'oasis7-ecs-native-image-fe9fdd6aa6c08b4b8d921c6f91df8b2a295835d3af2b0e1f66738aa628c044bd':
        'oasis7-ecs-native-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'oasis7-ecs-native-image-3dee46c4b06f308d97a8f681f07e4877fb530acd3a0cba73e119a023e70f7b63':
        'oasis7-ecs-native-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'oasis7-ecs-native-image-27bf5d464536fc0a23f591a67ed078a25a44ed419b730bffe3bde8c9acb453be':
        'oasis7-ecs-native-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'hosted-login-linux-x86-64-ci-rust-build-068f6982d684c23a39e4b52e56f35f307da388c5893c7837c10b5882ec7dd9fb':
        'hosted-login-linux-x86-64-ci-rust-build-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'hosted-login-linux-x86-64-ci-rust-build-fe9fdd6aa6c08b4b8d921c6f91df8b2a295835d3af2b0e1f66738aa628c044bd':
        'hosted-login-linux-x86-64-ci-rust-build-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'hosted-login-linux-x86-64-ci-rust-build-3dee46c4b06f308d97a8f681f07e4877fb530acd3a0cba73e119a023e70f7b63':
        'hosted-login-linux-x86-64-ci-rust-build-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'hosted-login-linux-x86-64-ci-rust-build-27bf5d464536fc0a23f591a67ed078a25a44ed419b730bffe3bde8c9acb453be':
        'hosted-login-linux-x86-64-ci-rust-build-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-debug-deps-image-68c879968b0a578cbb76874d236998ef1c0b3369e456995ecad7f79ce1f4ba42':
        'ci-formal-debug-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-debug-deps-image-fe9fdd6aa6c08b4b8d921c6f91df8b2a295835d3af2b0e1f66738aa628c044bd':
        'ci-formal-debug-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-debug-deps-image-3dee46c4b06f308d97a8f681f07e4877fb530acd3a0cba73e119a023e70f7b63':
        'ci-formal-debug-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-debug-deps-image-27bf5d464536fc0a23f591a67ed078a25a44ed419b730bffe3bde8c9acb453be':
        'ci-formal-debug-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-endpoint-deps-image-68c879968b0a578cbb76874d236998ef1c0b3369e456995ecad7f79ce1f4ba42':
        'ci-formal-endpoint-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-endpoint-deps-image-fe9fdd6aa6c08b4b8d921c6f91df8b2a295835d3af2b0e1f66738aa628c044bd':
        'ci-formal-endpoint-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-endpoint-deps-image-3dee46c4b06f308d97a8f681f07e4877fb530acd3a0cba73e119a023e70f7b63':
        'ci-formal-endpoint-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-endpoint-deps-image-27bf5d464536fc0a23f591a67ed078a25a44ed419b730bffe3bde8c9acb453be':
        'ci-formal-endpoint-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'oasis7-package-native-linux-x64-packaging-image-68c879968b0a578cbb76874d236998ef1c0b3369e456995ecad7f79ce1f4ba42':
        'oasis7-package-native-linux-x64-packaging-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'oasis7-package-native-linux-x64-packaging-image-fe9fdd6aa6c08b4b8d921c6f91df8b2a295835d3af2b0e1f66738aa628c044bd':
        'oasis7-package-native-linux-x64-packaging-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'oasis7-package-native-linux-x64-packaging-image-3dee46c4b06f308d97a8f681f07e4877fb530acd3a0cba73e119a023e70f7b63':
        'oasis7-package-native-linux-x64-packaging-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'oasis7-package-native-linux-x64-packaging-image-27bf5d464536fc0a23f591a67ed078a25a44ed419b730bffe3bde8c9acb453be':
        'oasis7-package-native-linux-x64-packaging-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-ordinary-image-676a45c38095a2c94d3cb359544974943b0ca4bf5249c7937e758cbccb7dc0d0':
        'ci-ordinary-image-f040c955c6dc3dec7ab96647b63bdbdb5c7516b3284a8489645e8b5f6f1d6616',
    'ci-rust-build-307e0ed9db69dc7376f18350b2c9d1d3ddc85bad4b30475e4845795fd7b028ad':
        RUST_IMAGE_DEPENDENCY_NAMESPACE,
    'ci-rust-build-components-307e0ed9db69dc7376f18350b2c9d1d3ddc85bad4b30475e4845795fd7b028ad':
        'ci-rust-build-components-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-rust-wasm-build-f82ed31030868c2df156d9a6b678e178bf5fd55e2ba4a103402695132413731d':
        'ci-rust-wasm-build-89efcdde2602461c01aa48a2b9043fe2caf42b8a4c8233beef8aaa4bd55ee1ae',
    'ci-rust-package-runtime-0ef40b72abb6374efbb3817fe9f4bf6b9a1603c87de17e7b614623f9fabdde19':
        'ci-rust-package-runtime-48e81d11cd3b7f7195d262ecdb86e01effbe3fa6727d6eaebaf496a898ebc46e',
    'ci-rust-release-web-38fa5cf05b07dce99dd5ccba8cc93f14e2e0f1ed0f24cf2ee885c7dca0aa40e2':
        'ci-rust-release-web-bd1204a30a5e493b52468660c30f302baf577a651619967b6c584865e69fd71b',
    'oasis7-ecs-native-image-307e0ed9db69dc7376f18350b2c9d1d3ddc85bad4b30475e4845795fd7b028ad':
        'oasis7-ecs-native-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'hosted-login-linux-x86-64-ci-rust-build-307e0ed9db69dc7376f18350b2c9d1d3ddc85bad4b30475e4845795fd7b028ad':
        'hosted-login-linux-x86-64-ci-rust-build-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-debug-deps-image-307e0ed9db69dc7376f18350b2c9d1d3ddc85bad4b30475e4845795fd7b028ad':
        'ci-formal-debug-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-endpoint-deps-image-307e0ed9db69dc7376f18350b2c9d1d3ddc85bad4b30475e4845795fd7b028ad':
        'ci-formal-endpoint-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'oasis7-package-native-linux-x64-packaging-image-307e0ed9db69dc7376f18350b2c9d1d3ddc85bad4b30475e4845795fd7b028ad':
        'oasis7-package-native-linux-x64-packaging-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-ordinary-image-76a98251fa3f46201acdbc569b640a310ec2a0602377383a59a2c71d3e0488bc':
        'ci-ordinary-image-f040c955c6dc3dec7ab96647b63bdbdb5c7516b3284a8489645e8b5f6f1d6616',
    'ci-rust-build-7d468db93822b78a210ce23caada9d42e408175484506c1bef71f50bee7e9dde':
        RUST_IMAGE_DEPENDENCY_NAMESPACE,
    'ci-rust-build-components-7d468db93822b78a210ce23caada9d42e408175484506c1bef71f50bee7e9dde':
        'ci-rust-build-components-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-rust-wasm-build-1736ef5c44873cb7162f306acc99f85925a90938b603541137ef63200366249f':
        'ci-rust-wasm-build-89efcdde2602461c01aa48a2b9043fe2caf42b8a4c8233beef8aaa4bd55ee1ae',
    'ci-rust-package-runtime-ea4818a73ce27a815172ccb52e65653850cdf40ea06fc2318d4ce41f5618f947':
        'ci-rust-package-runtime-48e81d11cd3b7f7195d262ecdb86e01effbe3fa6727d6eaebaf496a898ebc46e',
    'ci-rust-release-web-d8fc7b966e931de83594030ffcb77f65cdaab3ec1d70f3445c44540878c97e7b':
        'ci-rust-release-web-bd1204a30a5e493b52468660c30f302baf577a651619967b6c584865e69fd71b',
    'oasis7-ecs-native-image-7d468db93822b78a210ce23caada9d42e408175484506c1bef71f50bee7e9dde':
        'oasis7-ecs-native-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'hosted-login-linux-x86-64-ci-rust-build-7d468db93822b78a210ce23caada9d42e408175484506c1bef71f50bee7e9dde':
        'hosted-login-linux-x86-64-ci-rust-build-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-debug-deps-image-7d468db93822b78a210ce23caada9d42e408175484506c1bef71f50bee7e9dde':
        'ci-formal-debug-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-endpoint-deps-image-7d468db93822b78a210ce23caada9d42e408175484506c1bef71f50bee7e9dde':
        'ci-formal-endpoint-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'oasis7-package-native-linux-x64-packaging-image-7d468db93822b78a210ce23caada9d42e408175484506c1bef71f50bee7e9dde':
        'oasis7-package-native-linux-x64-packaging-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-debug-deps-image-845e441a43e89c546e622975a1fb39bec186d48d11bd50b89c753168d23250eb':
        'ci-formal-debug-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-endpoint-deps-image-845e441a43e89c546e622975a1fb39bec186d48d11bd50b89c753168d23250eb':
        'ci-formal-endpoint-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-ordinary-image-098efa0b715c5ff6dcd6ca3f445bba5803954c04b92176264fd833f733383188':
        'ci-ordinary-image-f040c955c6dc3dec7ab96647b63bdbdb5c7516b3284a8489645e8b5f6f1d6616',
    'ci-rust-build-845e441a43e89c546e622975a1fb39bec186d48d11bd50b89c753168d23250eb':
        RUST_IMAGE_DEPENDENCY_NAMESPACE,
    'ci-rust-build-components-845e441a43e89c546e622975a1fb39bec186d48d11bd50b89c753168d23250eb':
        'ci-rust-build-components-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-rust-package-runtime-24235ad808a0785f0fc881efd0ec241bb461bc23ee2f6c4de87f0fbf6e144e04':
        'ci-rust-package-runtime-48e81d11cd3b7f7195d262ecdb86e01effbe3fa6727d6eaebaf496a898ebc46e',
    'ci-rust-release-web-c1bf7a7e97dfc77004f957dc0ca3b89f06508bee4985fc276b69feec3fe1a78b':
        'ci-rust-release-web-bd1204a30a5e493b52468660c30f302baf577a651619967b6c584865e69fd71b',
    'ci-rust-wasm-build-2eb093d12f816412378099d49263ebf2160f1dadc969601d241486583deb8bac':
        'ci-rust-wasm-build-89efcdde2602461c01aa48a2b9043fe2caf42b8a4c8233beef8aaa4bd55ee1ae',
    'hosted-login-linux-x86-64-ci-rust-build-845e441a43e89c546e622975a1fb39bec186d48d11bd50b89c753168d23250eb':
        'hosted-login-linux-x86-64-ci-rust-build-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'oasis7-ecs-native-image-845e441a43e89c546e622975a1fb39bec186d48d11bd50b89c753168d23250eb':
        'oasis7-ecs-native-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'oasis7-package-native-linux-x64-packaging-image-845e441a43e89c546e622975a1fb39bec186d48d11bd50b89c753168d23250eb':
        'oasis7-package-native-linux-x64-packaging-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-rust-full-regression-d61c0b8676834eb65bb83faaa8783703587d22e17c9706abdae682de6982b757-native-v1':
        'ci-rust-full-regression-7706cb5aa86ea8bba9b1753a33adcde4d1c0e66e53a07054971d3e7c113680dd-native-v1',
    'ci-rust-full-regression-208280010b30a8700cf439cd75240c82baded41ea03ea64b7775e1fed77f6762-native-v1':
        'ci-rust-full-regression-7706cb5aa86ea8bba9b1753a33adcde4d1c0e66e53a07054971d3e7c113680dd-native-v1',
    'ci-formal-debug-deps-image-d9d7a3209b98e2c30d57a34b25c9df524717c3eb8d6b22fd9715611995940c0c':
        'ci-formal-debug-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-endpoint-deps-image-d9d7a3209b98e2c30d57a34b25c9df524717c3eb8d6b22fd9715611995940c0c':
        'ci-formal-endpoint-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-ordinary-image-ec707b5b4b78e77e3e04e199aba71887330910776da56b642f498e85be5d25e3':
        'ci-ordinary-image-f040c955c6dc3dec7ab96647b63bdbdb5c7516b3284a8489645e8b5f6f1d6616',
    'ci-rust-build-d9d7a3209b98e2c30d57a34b25c9df524717c3eb8d6b22fd9715611995940c0c':
        RUST_IMAGE_DEPENDENCY_NAMESPACE,
    'ci-rust-build-components-d9d7a3209b98e2c30d57a34b25c9df524717c3eb8d6b22fd9715611995940c0c':
        'ci-rust-build-components-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-rust-package-runtime-6189a66e4726a72874f542c8096df518e9c84421e1a4288c3103bf55a94752ea':
        'ci-rust-package-runtime-48e81d11cd3b7f7195d262ecdb86e01effbe3fa6727d6eaebaf496a898ebc46e',
    'ci-rust-release-web-a353a9ff408443b74e75d899b9f7ecd4b4ff478ddf6ef29b9d2d7b388f666d1f':
        'ci-rust-release-web-bd1204a30a5e493b52468660c30f302baf577a651619967b6c584865e69fd71b',
    'ci-rust-wasm-build-32088e5f8fb0f1f3619c17276f992ca51dd23dc2b6e9fe3b6fd816122d499bcb':
        'ci-rust-wasm-build-89efcdde2602461c01aa48a2b9043fe2caf42b8a4c8233beef8aaa4bd55ee1ae',
    'hosted-login-linux-x86-64-ci-rust-build-d9d7a3209b98e2c30d57a34b25c9df524717c3eb8d6b22fd9715611995940c0c':
        'hosted-login-linux-x86-64-ci-rust-build-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'oasis7-ecs-native-image-d9d7a3209b98e2c30d57a34b25c9df524717c3eb8d6b22fd9715611995940c0c':
        'oasis7-ecs-native-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'oasis7-package-native-linux-x64-packaging-image-d9d7a3209b98e2c30d57a34b25c9df524717c3eb8d6b22fd9715611995940c0c':
        'oasis7-package-native-linux-x64-packaging-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-debug-deps-image-ea3230f21b80423264efc189265f2e1c020aa5606f952463410c489dad858fe1':
        'ci-formal-debug-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-endpoint-deps-image-ea3230f21b80423264efc189265f2e1c020aa5606f952463410c489dad858fe1':
        'ci-formal-endpoint-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-ordinary-image-394c5e13de54519b9e525c85a1317d834452a4a712b2173a407516364c3a5832':
        'ci-ordinary-image-f040c955c6dc3dec7ab96647b63bdbdb5c7516b3284a8489645e8b5f6f1d6616',
    'ci-rust-build-ea3230f21b80423264efc189265f2e1c020aa5606f952463410c489dad858fe1':
        RUST_IMAGE_DEPENDENCY_NAMESPACE,
    'ci-rust-build-components-ea3230f21b80423264efc189265f2e1c020aa5606f952463410c489dad858fe1':
        'ci-rust-build-components-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-rust-package-runtime-6177008e082daed6a13eee474fbe229c4051e626cc36fceb5235db58b9522829':
        'ci-rust-package-runtime-48e81d11cd3b7f7195d262ecdb86e01effbe3fa6727d6eaebaf496a898ebc46e',
    'ci-rust-release-web-b3048bd6023e45e3cd686178574fabf5c064e50f079f5bd5a8d2d49131ce2e1d':
        'ci-rust-release-web-bd1204a30a5e493b52468660c30f302baf577a651619967b6c584865e69fd71b',
    'ci-rust-wasm-build-fce7e8448bd37e49e86331c8965c77f66b0d0b41a0bd4ac698d98f8c43bbbd84':
        'ci-rust-wasm-build-89efcdde2602461c01aa48a2b9043fe2caf42b8a4c8233beef8aaa4bd55ee1ae',
    'hosted-login-linux-x86-64-ci-rust-build-ea3230f21b80423264efc189265f2e1c020aa5606f952463410c489dad858fe1':
        'hosted-login-linux-x86-64-ci-rust-build-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'oasis7-ecs-native-image-ea3230f21b80423264efc189265f2e1c020aa5606f952463410c489dad858fe1':
        'oasis7-ecs-native-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'oasis7-package-native-linux-x64-packaging-image-ea3230f21b80423264efc189265f2e1c020aa5606f952463410c489dad858fe1':
        'oasis7-package-native-linux-x64-packaging-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-rust-full-regression-cb950a06f21d6fa6f04c1084b7507706e54e991e9dddde13c1e683597c3ae374-native-v1':
        'ci-rust-full-regression-7706cb5aa86ea8bba9b1753a33adcde4d1c0e66e53a07054971d3e7c113680dd-native-v1',
    'ci-ordinary-image-3ce82bb5ced58ad8034d2e68f6a5e18dead5379a10c925b514feb2bef76944c7':
        'ci-ordinary-image-f040c955c6dc3dec7ab96647b63bdbdb5c7516b3284a8489645e8b5f6f1d6616',
    'ci-rust-build-6406c2f689df0eff8b4d20332c6275156ff8d29fd496c37e8b37ba8feb557b39':
        RUST_IMAGE_DEPENDENCY_NAMESPACE,
    'ci-rust-build-components-6406c2f689df0eff8b4d20332c6275156ff8d29fd496c37e8b37ba8feb557b39':
        'ci-rust-build-components-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-rust-wasm-build-eab066ffac2c4efb02a50a0b041cb9c1ab8cecf1398d522d6a6cc7ce13fb7d25':
        'ci-rust-wasm-build-89efcdde2602461c01aa48a2b9043fe2caf42b8a4c8233beef8aaa4bd55ee1ae',
    'ci-rust-package-runtime-b82c6a5e3a8776f05793a0814b991497a51583e43aaa32d8652f3888cae283c6':
        'ci-rust-package-runtime-48e81d11cd3b7f7195d262ecdb86e01effbe3fa6727d6eaebaf496a898ebc46e',
    'ci-rust-release-web-0178f5c625ca3e1a816c0f13f402c5f23aa93ee675a113d61e6e742b7b9d57b7':
        'ci-rust-release-web-bd1204a30a5e493b52468660c30f302baf577a651619967b6c584865e69fd71b',
    'oasis7-ecs-native-image-6406c2f689df0eff8b4d20332c6275156ff8d29fd496c37e8b37ba8feb557b39':
        'oasis7-ecs-native-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'hosted-login-linux-x86-64-ci-rust-build-6406c2f689df0eff8b4d20332c6275156ff8d29fd496c37e8b37ba8feb557b39':
        'hosted-login-linux-x86-64-ci-rust-build-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-debug-deps-image-6406c2f689df0eff8b4d20332c6275156ff8d29fd496c37e8b37ba8feb557b39':
        'ci-formal-debug-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-endpoint-deps-image-6406c2f689df0eff8b4d20332c6275156ff8d29fd496c37e8b37ba8feb557b39':
        'ci-formal-endpoint-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'oasis7-package-native-linux-x64-packaging-image-6406c2f689df0eff8b4d20332c6275156ff8d29fd496c37e8b37ba8feb557b39':
        'oasis7-package-native-linux-x64-packaging-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-rust-full-regression-ff94536c694c8e5ceb0105ded899ffe6633b1af0816981225e44bc344fecc296-native-v1':
        'ci-rust-full-regression-7706cb5aa86ea8bba9b1753a33adcde4d1c0e66e53a07054971d3e7c113680dd-native-v1',
    'ci-ordinary-image-41840a98040170a1c38da249c6e0673d06d56fdc37a04c7c07bf11fe452be542':
        'ci-ordinary-image-f040c955c6dc3dec7ab96647b63bdbdb5c7516b3284a8489645e8b5f6f1d6616',
    'ci-rust-build-ed5d58aacfa2dfb0276a637c5942e71b6d6e4e08c9137eb3d13c8f5de785b4f1':
        RUST_IMAGE_DEPENDENCY_NAMESPACE,
    'ci-rust-build-components-ed5d58aacfa2dfb0276a637c5942e71b6d6e4e08c9137eb3d13c8f5de785b4f1':
        'ci-rust-build-components-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-rust-wasm-build-fefdc6b65eb225295eefbc3ae96188bc3c35c1fddc5c1a08c13d999d65bcf460':
        'ci-rust-wasm-build-89efcdde2602461c01aa48a2b9043fe2caf42b8a4c8233beef8aaa4bd55ee1ae',
    'ci-rust-package-runtime-17b37dd25cc07deceb403f315b0fc3752421e51e8b5ba4787d9b7885b4ed6589':
        'ci-rust-package-runtime-48e81d11cd3b7f7195d262ecdb86e01effbe3fa6727d6eaebaf496a898ebc46e',
    'ci-rust-release-web-cff632540869b58e080b09d22b13218498034fda019fd5327e9da7fe2e0e8ce0':
        'ci-rust-release-web-bd1204a30a5e493b52468660c30f302baf577a651619967b6c584865e69fd71b',
    'oasis7-ecs-native-image-ed5d58aacfa2dfb0276a637c5942e71b6d6e4e08c9137eb3d13c8f5de785b4f1':
        'oasis7-ecs-native-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'hosted-login-linux-x86-64-ci-rust-build-ed5d58aacfa2dfb0276a637c5942e71b6d6e4e08c9137eb3d13c8f5de785b4f1':
        'hosted-login-linux-x86-64-ci-rust-build-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-debug-deps-image-ed5d58aacfa2dfb0276a637c5942e71b6d6e4e08c9137eb3d13c8f5de785b4f1':
        'ci-formal-debug-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-endpoint-deps-image-ed5d58aacfa2dfb0276a637c5942e71b6d6e4e08c9137eb3d13c8f5de785b4f1':
        'ci-formal-endpoint-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'oasis7-package-native-linux-x64-packaging-image-ed5d58aacfa2dfb0276a637c5942e71b6d6e4e08c9137eb3d13c8f5de785b4f1':
        'oasis7-package-native-linux-x64-packaging-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-rust-full-regression-3f6f8d4cdbf89ab1826de7b089d5cbe1c18a3e1b559612c48db5b20d032b7575-native-v1':
        'ci-rust-full-regression-7706cb5aa86ea8bba9b1753a33adcde4d1c0e66e53a07054971d3e7c113680dd-native-v1',
    'ci-rust-build-25ad85234577cc62916e3fd37a234d690dd29b62c70abec783c60d48321a4d4e':
        'ci-rust-build-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-ordinary-image-43b1947a9f5f2aade48713c17cacfa94a974a4ae2beb9109717c7e2aa975aa93':
        'ci-ordinary-image-f040c955c6dc3dec7ab96647b63bdbdb5c7516b3284a8489645e8b5f6f1d6616',
    'ci-rust-full-regression-ff97610913643acc35ef33fa36ad75d615df2536abbb45609b80e86558b4610f-native-v1':
        'ci-rust-full-regression-7706cb5aa86ea8bba9b1753a33adcde4d1c0e66e53a07054971d3e7c113680dd-native-v1',
    'ci-rust-build-components-25ad85234577cc62916e3fd37a234d690dd29b62c70abec783c60d48321a4d4e':
        'ci-rust-build-components-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-rust-wasm-build-934d63924a0223abc49f6a9353ff5dddd2d36be2eed9ac891a3946c1829bc84d':
        'ci-rust-wasm-build-89efcdde2602461c01aa48a2b9043fe2caf42b8a4c8233beef8aaa4bd55ee1ae',
    'ci-rust-package-runtime-a5e52c88121f152ee9cb3a13c68883620719fd89c4acd3ec4b076bdb6d93b352':
        'ci-rust-package-runtime-48e81d11cd3b7f7195d262ecdb86e01effbe3fa6727d6eaebaf496a898ebc46e',
    'ci-rust-viewer-0fd5eb8ae5d030fa81e95778f93d67b429990748718ba8dadc4bb2da16e6de7a':
        'ci-rust-viewer-ab5aea13d7826812d51effa260df85bffaae9c57643b128067167f991aa72f55',
    'oasis7-ecs-native-image-25ad85234577cc62916e3fd37a234d690dd29b62c70abec783c60d48321a4d4e':
        'oasis7-ecs-native-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'hosted-login-linux-x86-64-ci-rust-build-25ad85234577cc62916e3fd37a234d690dd29b62c70abec783c60d48321a4d4e':
        'hosted-login-linux-x86-64-ci-rust-build-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-debug-deps-image-25ad85234577cc62916e3fd37a234d690dd29b62c70abec783c60d48321a4d4e':
        'ci-formal-debug-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-endpoint-deps-image-25ad85234577cc62916e3fd37a234d690dd29b62c70abec783c60d48321a4d4e':
        'ci-formal-endpoint-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-rust-release-web-fb2595eb37b9236e7387ba4da6f17cef942f8ab85b722f92e7843380e318d5e2':
        'ci-rust-release-web-bd1204a30a5e493b52468660c30f302baf577a651619967b6c584865e69fd71b',
    'oasis7-package-native-linux-x64-packaging-image-25ad85234577cc62916e3fd37a234d690dd29b62c70abec783c60d48321a4d4e':
        'oasis7-package-native-linux-x64-packaging-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-ordinary-image-7770a165373461eb883e6cc4075018e112bbdeed9328c9f4be64125e9f8404e1':
        'ci-ordinary-image-f040c955c6dc3dec7ab96647b63bdbdb5c7516b3284a8489645e8b5f6f1d6616',
    'ci-rust-full-regression-6f1f3d81ac63fde2e11572af68f12fbd6c22e75977cb90c345b31bbd3fedc367-native-v1':
        'ci-rust-full-regression-7706cb5aa86ea8bba9b1753a33adcde4d1c0e66e53a07054971d3e7c113680dd-native-v1',
    'ci-rust-build-b4b25dfd8540e305de232a623a7bd69464db24f54989c6f169e50793627d2594':
        'ci-rust-build-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-rust-build-components-b4b25dfd8540e305de232a623a7bd69464db24f54989c6f169e50793627d2594':
        'ci-rust-build-components-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-rust-wasm-build-716c363c299a0c7ff5f3c5368f28f033bbcd4ea68d9dc134f1a1580d664c8623':
        'ci-rust-wasm-build-89efcdde2602461c01aa48a2b9043fe2caf42b8a4c8233beef8aaa4bd55ee1ae',
    'ci-rust-package-runtime-7d284330b8393bb840ffe7cfc3af550e7d7d55e2f0649369505eee5242d587ab':
        'ci-rust-package-runtime-48e81d11cd3b7f7195d262ecdb86e01effbe3fa6727d6eaebaf496a898ebc46e',
    'ci-rust-viewer-ba6be97a2abd42265427dc31f27acbf9e371a4b85737ed905bb1056e1dff8cf6':
        'ci-rust-viewer-ab5aea13d7826812d51effa260df85bffaae9c57643b128067167f991aa72f55',
    'oasis7-ecs-native-image-b4b25dfd8540e305de232a623a7bd69464db24f54989c6f169e50793627d2594':
        'oasis7-ecs-native-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'hosted-login-linux-x86-64-ci-rust-build-b4b25dfd8540e305de232a623a7bd69464db24f54989c6f169e50793627d2594':
        'hosted-login-linux-x86-64-ci-rust-build-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-debug-deps-image-b4b25dfd8540e305de232a623a7bd69464db24f54989c6f169e50793627d2594':
        'ci-formal-debug-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-endpoint-deps-image-b4b25dfd8540e305de232a623a7bd69464db24f54989c6f169e50793627d2594':
        'ci-formal-endpoint-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-rust-release-web-4cf1cfe044cf59c8823ff36d233e8b3390c9cd9be0fc36e9cc21441baa18c436':
        'ci-rust-release-web-bd1204a30a5e493b52468660c30f302baf577a651619967b6c584865e69fd71b',
    'oasis7-package-native-linux-x64-packaging-image-b4b25dfd8540e305de232a623a7bd69464db24f54989c6f169e50793627d2594':
        'oasis7-package-native-linux-x64-packaging-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-ordinary-image-6d290529ce98adeb965c2f160137dc2bbf626820f3187d2682b81c41e14b801c':
        'ci-ordinary-image-f040c955c6dc3dec7ab96647b63bdbdb5c7516b3284a8489645e8b5f6f1d6616',
    'ci-rust-full-regression-1a6598d1e5d1b9885c00dc06fea588697b5a111bedc7af04737d4882e4bdeb5d-native-v1':
        'ci-rust-full-regression-7706cb5aa86ea8bba9b1753a33adcde4d1c0e66e53a07054971d3e7c113680dd-native-v1',
    'ci-rust-build-d66d6261b78fdbc612671a7c4960ca49093938993a06267b3e5f9c81b22db6fb':
        RUST_IMAGE_DEPENDENCY_NAMESPACE,
    'ci-rust-build-components-d66d6261b78fdbc612671a7c4960ca49093938993a06267b3e5f9c81b22db6fb':
        'ci-rust-build-components-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-rust-wasm-build-edcb58c4eff21404b190c57dd43ece58631ffd4e5f25804a194e8d81b53a4714':
        'ci-rust-wasm-build-89efcdde2602461c01aa48a2b9043fe2caf42b8a4c8233beef8aaa4bd55ee1ae',
    'ci-rust-package-runtime-ce17182606b77898aa3abe809e0e5b5ed7ab50678790b91f138e7ed64d88a0dc':
        'ci-rust-package-runtime-48e81d11cd3b7f7195d262ecdb86e01effbe3fa6727d6eaebaf496a898ebc46e',
    'ci-rust-viewer-d60ae932ee2afea3e1cf76b2aa04f77cef34b3ada0ca1969ff4a3b9012cf1224':
        'ci-rust-viewer-ab5aea13d7826812d51effa260df85bffaae9c57643b128067167f991aa72f55',
    'oasis7-ecs-native-image-d66d6261b78fdbc612671a7c4960ca49093938993a06267b3e5f9c81b22db6fb':
        'oasis7-ecs-native-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'hosted-login-linux-x86-64-ci-rust-build-d66d6261b78fdbc612671a7c4960ca49093938993a06267b3e5f9c81b22db6fb':
        'hosted-login-linux-x86-64-ci-rust-build-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-debug-deps-image-d66d6261b78fdbc612671a7c4960ca49093938993a06267b3e5f9c81b22db6fb':
        'ci-formal-debug-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-endpoint-deps-image-d66d6261b78fdbc612671a7c4960ca49093938993a06267b3e5f9c81b22db6fb':
        'ci-formal-endpoint-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-rust-release-web-13e399d89558c7adc8418ce61dfcc619b19c29cd55764eccb34314a9b9fe9882':
        'ci-rust-release-web-bd1204a30a5e493b52468660c30f302baf577a651619967b6c584865e69fd71b',
    'oasis7-package-native-linux-x64-packaging-image-d66d6261b78fdbc612671a7c4960ca49093938993a06267b3e5f9c81b22db6fb':
        'oasis7-package-native-linux-x64-packaging-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-rust-full-regression-2a86cc1409166de7dc2a62d174262ba9bd780df7b743b4288a3be46ab35ed0dc-native-v1':
        'ci-rust-full-regression-7706cb5aa86ea8bba9b1753a33adcde4d1c0e66e53a07054971d3e7c113680dd-native-v1',
    'ci-rust-release-web-5a58ad02d1380e0156f59a2482e3bc22cdea90628ef5c9b3cbd929938447d704':
        'ci-rust-release-web-bd1204a30a5e493b52468660c30f302baf577a651619967b6c584865e69fd71b',
    'ci-rust-build-fced7e1dabc5eeb56c2081c0c87c0238fe2932fe9f9521aaa21f4dcf0cc371c6':
        RUST_IMAGE_DEPENDENCY_NAMESPACE,
    'ci-rust-build-components-fced7e1dabc5eeb56c2081c0c87c0238fe2932fe9f9521aaa21f4dcf0cc371c6':
        'ci-rust-build-components-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'oasis7-ecs-native-image-fced7e1dabc5eeb56c2081c0c87c0238fe2932fe9f9521aaa21f4dcf0cc371c6':
        'oasis7-ecs-native-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'hosted-login-linux-x86-64-ci-rust-build-fced7e1dabc5eeb56c2081c0c87c0238fe2932fe9f9521aaa21f4dcf0cc371c6':
        'hosted-login-linux-x86-64-ci-rust-build-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-debug-deps-image-fced7e1dabc5eeb56c2081c0c87c0238fe2932fe9f9521aaa21f4dcf0cc371c6':
        'ci-formal-debug-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-endpoint-deps-image-fced7e1dabc5eeb56c2081c0c87c0238fe2932fe9f9521aaa21f4dcf0cc371c6':
        'ci-formal-endpoint-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'oasis7-package-native-linux-x64-packaging-image-fced7e1dabc5eeb56c2081c0c87c0238fe2932fe9f9521aaa21f4dcf0cc371c6':
        'oasis7-package-native-linux-x64-packaging-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-ordinary-image-7a8197da2c0d5622db261699856abfc335c6792f409f9c50495343efe5fe7d10':
        'ci-ordinary-image-f040c955c6dc3dec7ab96647b63bdbdb5c7516b3284a8489645e8b5f6f1d6616',
    'ci-rust-full-regression-80393e83cfc505932688273cc39946379c1a020999b5f1fefc9815bb4d599704-native-v1':
        'ci-rust-full-regression-7706cb5aa86ea8bba9b1753a33adcde4d1c0e66e53a07054971d3e7c113680dd-native-v1',
    'ci-rust-build-ef1f39ade2965e8787b6beaa23716b6cddaa90fb81ec3b6e00c6406c7bd6299e':
        RUST_IMAGE_DEPENDENCY_NAMESPACE,
    'ci-rust-build-components-ef1f39ade2965e8787b6beaa23716b6cddaa90fb81ec3b6e00c6406c7bd6299e':
        'ci-rust-build-components-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-rust-wasm-build-f77de433e2a68b4039808d7b587201d3966013bb845a66c96fbe95baeeebd3eb':
        'ci-rust-wasm-build-89efcdde2602461c01aa48a2b9043fe2caf42b8a4c8233beef8aaa4bd55ee1ae',
    'ci-rust-package-runtime-cdb42de121a5bcbb0234398f38b926db27aa40618f26f951515063e2470f5ffd':
        'ci-rust-package-runtime-48e81d11cd3b7f7195d262ecdb86e01effbe3fa6727d6eaebaf496a898ebc46e',
    'ci-rust-viewer-faaf405440e74c3591891d21bb0c22a5fd06e97aa7a9ce498af815df5673efed':
        'ci-rust-viewer-ab5aea13d7826812d51effa260df85bffaae9c57643b128067167f991aa72f55',
    'oasis7-ecs-native-image-ef1f39ade2965e8787b6beaa23716b6cddaa90fb81ec3b6e00c6406c7bd6299e':
        'oasis7-ecs-native-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'hosted-login-linux-x86-64-ci-rust-build-ef1f39ade2965e8787b6beaa23716b6cddaa90fb81ec3b6e00c6406c7bd6299e':
        'hosted-login-linux-x86-64-ci-rust-build-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-debug-deps-image-ef1f39ade2965e8787b6beaa23716b6cddaa90fb81ec3b6e00c6406c7bd6299e':
        'ci-formal-debug-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-formal-endpoint-deps-image-ef1f39ade2965e8787b6beaa23716b6cddaa90fb81ec3b6e00c6406c7bd6299e':
        'ci-formal-endpoint-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c',
    'ci-rust-release-web-f89650763c08c7f3020e5af63a1a8b9a35985fad10c13eaf28ce190a3ee415a2':
        'ci-rust-release-web-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64',
    'oasis7-package-native-linux-x64-packaging-image-ef1f39ade2965e8787b6beaa23716b6cddaa90fb81ec3b6e00c6406c7bd6299e':
        'oasis7-package-native-linux-x64-packaging-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
    'oasis7-ecs-native-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c':
        'oasis7-ecs-native-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
    'hosted-login-linux-x86-64-ci-rust-build-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c':
        'hosted-login-linux-x86-64-ci-rust-build-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
    'ci-rust-release-web-bd1204a30a5e493b52468660c30f302baf577a651619967b6c584865e69fd71b':
        'ci-rust-release-web-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64',
    'oasis7-package-native-linux-x64-packaging-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c':
        'oasis7-package-native-linux-x64-packaging-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
    'ci-ordinary-image-f040c955c6dc3dec7ab96647b63bdbdb5c7516b3284a8489645e8b5f6f1d6616':
        'ci-ordinary-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
    'ci-rust-full-regression-7706cb5aa86ea8bba9b1753a33adcde4d1c0e66e53a07054971d3e7c113680dd-native-v1':
        'ci-rust-full-regression-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163-native-v1',
    'ci-rust-build-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c':
        RUST_IMAGE_DEPENDENCY_NAMESPACE,
    'ci-rust-build-components-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c':
        'ci-rust-build-components-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
    'ci-rust-wasm-build-89efcdde2602461c01aa48a2b9043fe2caf42b8a4c8233beef8aaa4bd55ee1ae':
        'ci-rust-wasm-build-7d867e9328f0bedc09281aed417ef269628afa94665c95430fe8caab12493163',
    'ci-rust-package-runtime-48e81d11cd3b7f7195d262ecdb86e01effbe3fa6727d6eaebaf496a898ebc46e':
        'ci-rust-package-runtime-e1e6bcfd2b463851b8ced9ac7862a0db2837216abc52221584c78c1c28637caa',
    'ci-rust-viewer-ab5aea13d7826812d51effa260df85bffaae9c57643b128067167f991aa72f55':
        'ci-rust-viewer-8b300366a441e7974f531beb9cd5a754c4f9f43d4bb0d81d62cc68930e4b6c64',
    'ci-formal-debug-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c':
        'ci-formal-debug-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
    'ci-formal-endpoint-deps-image-986f7c81db8f49e980a7d2d46851fd73b3df03a2598c1c29003e38bc05b0d29c':
        'ci-formal-endpoint-deps-image-55c476aa5e5905411a062998f4df311356889d867d7f1681a3a4ebe0ed6a582e',
}
IMAGE_DIGEST_NAMESPACE_SUFFIX = re.compile(r'-[0-9a-f]{64}(?:-native-v1)?\Z', re.ASCII)
IMAGE_DIGEST_NAMESPACE_TEMPLATE = re.compile(
    r'\A(?P<stem>[A-Za-z0-9_]+(?:-[A-Za-z0-9_]+)*)-(?P<digest>[0-9a-f]{64})(?P<suffix>-native-v1)?\Z',
    re.ASCII,
)


def _build_active_image_templates() -> dict[tuple[str, str], str]:
    counts = Counter()
    mapping = {}
    for ns in DEPENDENCY_PLATFORMS:
        if ns in LEGACY_DEPENDENCY_NAMESPACES:
            continue
        match = IMAGE_DIGEST_NAMESPACE_TEMPLATE.fullmatch(ns)
        if match:
            tpl = (match['stem'], match['suffix'] or '')
            counts[tpl] += 1
            mapping[tpl] = ns
    return {tpl: ns for tpl, ns in mapping.items() if counts[tpl] == 1}


def _resolve_retired_namespaces(raw: dict[str, str]) -> dict[str, str]:
    active_templates = _build_active_image_templates()
    resolved = {}
    for old, target in raw.items():
        match = IMAGE_DIGEST_NAMESPACE_TEMPLATE.fullmatch(target)
        actual_target = (
            active_templates.get((match['stem'], match['suffix'] or ''), target)
            if match else target
        )
        if old != actual_target:
            resolved[old] = actual_target
    return resolved


RETIRED_NAMESPACES = _resolve_retired_namespaces(_RAW_RETIRED_NAMESPACES)
RETIRED_IMAGE_NAMESPACES = frozenset(
    old for old, new in RETIRED_NAMESPACES.items()
    if IMAGE_DIGEST_NAMESPACE_SUFFIX.search(old) and IMAGE_DIGEST_NAMESPACE_SUFFIX.search(new)
)
# Mass base-image rotation needs room for both the ordinary rotation reserve
# (3 GB) and an incoming cold image dependency archive (~3 GB) before the new
# image namespace has saved its first replacement snapshot.
RETIRED_IMAGE_PRE_EVICTION_HEADROOM_BYTES = max(policy.DEPENDENCY_ROTATION_HEADROOM_BYTES, 6 * 1000 ** 3)
# This list is intentionally explicit. A current format with a different
# compiler/environment hash is never a bootstrap retirement candidate.
RETIRED_WORKSPACE_SCHEMAS = {
    'formal-v2': re.compile(policy.FORMAL_V2 + r'\Z', re.ASCII),
    'ecs-v1': re.compile(r'ecs-workspace-v1-' + policy.SOURCE_SUFFIX + r'\Z', re.ASCII),
}
# These known schemas have fixed Linux X64 writers. Cache version alone is not
# platform proof; a future writer platform must introduce a distinct schema.
LINEAGE_WORKSPACE_SCHEMAS = frozenset(('ordinary-workspace-v1', 'ordinary-workspace-v2', 'formal-workspace-v3', 'ecs-workspace-v2',
                                     'formal-debug-workspace-v1', 'formal-endpoint-workspace-v1'))
# Leave room in the shared request budget for inventories, active runs and DELETEs.
MAX_ANCESTRY_REQUESTS = 20
# Under repository headroom pressure, an older dependency environment recovery
# snapshot on main may be retired only when a newer complete snapshot in the
# same (namespace, platform, arch, cache version) exists and the older
# environment had no reads for at least this window before the successor was
# created (in addition to active-run cutoff protection).
DORMANT_DEPENDENCY_ENV_GRACE_SECONDS = 2 * 3600


class MaintenanceError(ValueError):
    """No further mutations are safe with the available evidence."""


class ActiveRunInventoryChanged(MaintenanceError):
    """A complete fresh inventory may resolve non-atomic status pagination."""


class MaintenanceApiError(MaintenanceError):
    """An HTTP failure with bounded, non-secret diagnostics for cache callers."""

    def __init__(self, method, error):
        self.status = error.code
        self.diagnostics = {'http_status': error.code}
        headers = error.headers or {}
        allowed = {
            'X-Accepted-GitHub-Permissions': ('accepted_permissions',
                r'[a-z][a-z0-9_-]*=(?:read|write)(?:[,;] ?[a-z][a-z0-9_-]*=(?:read|write))*'),
            'X-GitHub-Request-Id': ('request_id', r'[A-Fa-f0-9:]{1,128}'),
        }
        for header, (name, pattern) in allowed.items():
            value = headers.get(header, '')
            if isinstance(value, str) and len(value) <= 512 and re.fullmatch(pattern, value, re.ASCII):
                self.diagnostics[name] = value
        for header, name in (('X-RateLimit-Remaining', 'rate_limit_remaining'),
                             ('X-RateLimit-Reset', 'rate_limit_reset'),
                             ('Retry-After', 'retry_after_seconds')):
            value = headers.get(header, '')
            if isinstance(value, str) and re.fullmatch(r'[0-9]{1,16}', value, re.ASCII):
                self.diagnostics[name] = int(value)
        # Classify known errors without publishing arbitrary response text, URLs,
        # credentials, header values or exception messages.
        category = 'unknown'
        try:
            body = error.read(16 * 1024 + 1)
            value = json.loads(body) if len(body) <= 16 * 1024 else None
            message = value.get('message') if isinstance(value, dict) else None
            if message == 'Resource not accessible by integration':
                category = 'integration_access'
            elif message == 'Resource not accessible by personal access token':
                category = 'personal_token_access'
            elif isinstance(message, str) and 'rate limit' in message.lower():
                category = 'rate_limit'
        except (OSError, ValueError):
            pass
        self.diagnostics['category'] = category
        self.rate_limited = (error.code == 429 or category == 'rate_limit'
                             or self.diagnostics.get('rate_limit_remaining') == 0
                             or headers.get('Retry-After') is not None)
        super().__init__(f'cache API {method} returned HTTP {error.code}')


def timestamp(value):
    try:
        parsed = datetime.fromisoformat(value.replace('Z', '+00:00'))
        if parsed.tzinfo is None:
            raise ValueError('timezone missing')
        return parsed
    except (AttributeError, TypeError, ValueError) as error:
        raise MaintenanceError('cache/run timestamp is invalid') from error


def validate_inventory(entries):
    if not isinstance(entries, list):
        raise MaintenanceError('cache inventory is not a list')
    ids = set()
    for entry in entries:
        if not isinstance(entry, dict):
            raise MaintenanceError('cache entry is not an object')
        if type(entry.get('id')) is not int or entry['id'] <= 0 or entry['id'] in ids:
            raise MaintenanceError('cache inventory has invalid or duplicate IDs')
        ids.add(entry['id'])
        if type(entry.get('size_in_bytes')) is not int or entry['size_in_bytes'] < 0:
            raise MaintenanceError('cache size is invalid')
        for field in ('key', 'ref', 'version'):
            value = entry.get(field)
            if not isinstance(value, str) or not value or len(value) > 1024 or any(ord(c) < 32 for c in value):
                raise MaintenanceError(f'cache {field} is invalid')
        timestamp(entry.get('created_at'))
        timestamp(entry.get('last_accessed_at'))
    return entries


def managed(entry):
    return entry['ref'] == MAIN_REF and policy.family_for_key(entry['key']) is not None


def workspace_schema(key):
    return key.rsplit('-', 3 if key.startswith('ordinary-workspace-v2-') else 2)[0]


def compatibility(entry):
    # The archive version encodes paths/compression and is part of restore identity.
    return entry['key'].rsplit('-', 1)[0], entry['version']


def immutable_identity(entry):
    return tuple(entry[field] for field in ('id', 'key', 'ref', 'version', 'created_at', 'size_in_bytes'))


def validate_active_runs(entries, repository=None, *, allow_completed=False):
    if not isinstance(entries, list):
        raise MaintenanceError('active run inventory is not a list')
    ids = set()
    statuses = (*ACTIVE_RUN_STATUSES, 'completed') if allow_completed else ACTIVE_RUN_STATUSES
    for entry in entries:
        if not isinstance(entry, dict):
            raise MaintenanceError('active run entry is not an object')
        if type(entry.get('id')) is not int or entry['id'] <= 0 or entry['id'] in ids:
            raise MaintenanceError('active run inventory has invalid or duplicate IDs')
        ids.add(entry['id'])
        if entry.get('status') not in statuses:
            raise MaintenanceError('active run status is unknown')
        timestamp(entry.get('created_at'))
        if not isinstance(entry.get('head_sha'), str) or not re.fullmatch('[0-9a-f]{40}', entry['head_sha']):
            raise MaintenanceError('active run source identity is invalid')
        path = entry.get('path')
        if not isinstance(path, str) or not path or len(path) > 1024 or any(ord(c) < 32 for c in path):
            raise MaintenanceError('active run workflow identity is invalid')
        owner = entry.get('repository')
        if (not isinstance(owner, dict) or not isinstance(owner.get('full_name'), str)
                or not re.fullmatch('[A-Za-z0-9][A-Za-z0-9-]*/[A-Za-z0-9_.-]+', owner['full_name'])
                or (repository is not None and owner['full_name'] != repository)):
            raise MaintenanceError('active run repository identity is invalid')
    return entries


def run_identity(entry):
    return (entry['id'], entry['head_sha'], entry['path'], entry['created_at'], entry['repository']['full_name'])


def protected_by_activity(entry, cutoff):
    return (entry['size_in_bytes'] == 0 or timestamp(entry['created_at']) >= cutoff
            or timestamp(entry['last_accessed_at']) >= cutoff)


def retired_image_replacement(family_name: str) -> str | None:
    if (family_name in DEPENDENCY_PLATFORMS
            or family_name in LEGACY_DEPENDENCY_NAMESPACES
            or family_name in RETIRED_NAMESPACES):
        return None
    match = IMAGE_DIGEST_NAMESPACE_TEMPLATE.fullmatch(family_name)
    if not match:
        return None
    templates = _build_active_image_templates()
    target = templates.get((match['stem'], match['suffix'] or ''))
    if target is None or target == family_name:
        return None
    return target


def effective_retired_namespaces(entries=()) -> dict[str, str]:
    merged = dict(RETIRED_NAMESPACES)
    for entry in entries or ():
        if not isinstance(entry, dict) or entry.get('ref') != MAIN_REF:
            continue
        key = entry.get('key')
        if not isinstance(key, str):
            continue
        match = RUST_KEY.fullmatch(key)
        if not match:
            continue
        target = retired_image_replacement(match['family'])
        if target is not None:
            plats = DEPENDENCY_PLATFORMS.get(target, frozenset({('Linux', 'x64')}))
            if (match['platform'], match['arch']) in plats:
                merged[match['family']] = target
    return merged


def rust_namespace(entry):
    match = RUST_KEY.fullmatch(entry['key']) if entry['ref'] == MAIN_REF else None
    if not match:
        return None
    platforms = DEPENDENCY_PLATFORMS.get(match['family'])
    if platforms is None:
        target = RETIRED_NAMESPACES.get(match['family']) or retired_image_replacement(match['family'])
        if target is not None:
            platforms = DEPENDENCY_PLATFORMS.get(target, frozenset({('Linux', 'x64')}))
    return match['family'] if (match['platform'], match['arch']) in (platforms or ()) else None


def compatible_namespace_replacement(entry, replacement):
    """The v4 coverage migration preserves recovery in each v3 environment."""
    if rust_namespace(entry) != 'ci-shared-native-trusted-v3':
        return True
    old, new = RUST_KEY.fullmatch(entry['key']), RUST_KEY.fullmatch(replacement['key'])
    return (new is not None and new['family'] == 'ci-shared-native-trusted-v4'
            and all(old[field] == new[field] for field in ('platform', 'arch', 'environment'))
            and entry['version'] == replacement['version'])


_SCRIPT_REPO_ROOT = Path(__file__).resolve().parent.parent
_REAL_SUBPROCESS_RUN = __import__('subprocess').run
_MAINT_BIN_CACHE = None


def _supports_plan_maintenance(cand: Path) -> bool:
    if not cand.is_file() or not os.access(cand, os.X_OK):
        return False
    try:
        proc = _REAL_SUBPROCESS_RUN(
            [str(cand), 'workspace-cache', 'plan-maintenance', '--help'],
            capture_output=True, text=True,
        )
        return proc.returncode == 0
    except OSError:
        return False


def _resolve_maint_bin() -> Path:
    global _MAINT_BIN_CACHE
    env_bin = os.environ.get('OASIS7_CI_BIN', '')
    if env_bin and _supports_plan_maintenance(Path(env_bin)):
        return Path(env_bin)
    if _MAINT_BIN_CACHE is not None and _supports_plan_maintenance(_MAINT_BIN_CACHE):
        return _MAINT_BIN_CACHE
    import importlib.util
    spec = importlib.util.spec_from_file_location('_oasis7_bin_resolver', _SCRIPT_REPO_ROOT / 'scripts/governance/ci_gate/binary_resolver.py')
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    try:
        _MAINT_BIN_CACHE = mod.resolve_policy_oasis7_ci_bin(
            _SCRIPT_REPO_ROOT,
            check_fn=_supports_plan_maintenance,
            subprocess_run=_REAL_SUBPROCESS_RUN,
            required_source_rel='src/cache_maintenance.rs',
        )
        return _MAINT_BIN_CACHE
    except RuntimeError as exc:
        raise MaintenanceError('unable to resolve native oasis7-ci workspace-cache plan-maintenance binary') from exc


def _maintenance_policy_payload(entries=()) -> dict:
    retired_ns = effective_retired_namespaces(entries)
    retired_img = [
        old for old, new in retired_ns.items()
        if IMAGE_DIGEST_NAMESPACE_SUFFIX.search(old) and IMAGE_DIGEST_NAMESPACE_SUFFIX.search(new)
    ]
    return {
        'main_ref': MAIN_REF,
        'families': {
            name: {
                'max_bytes': int(spec['max_bytes']),
                'keep_generations': int(spec['keep_generations']),
            }
            for name, spec in policy.FAMILIES.items()
        },
        'dependency_platforms': {
            ns: sorted([list(pair) for pair in plats])
            for ns, plats in DEPENDENCY_PLATFORMS.items()
            if ns in DEPENDENCY_NAMESPACES
        },
        'legacy_dependency_namespaces': sorted(LEGACY_DEPENDENCY_NAMESPACES),
        'retired_namespaces': retired_ns,
        'retired_image_namespaces': sorted(retired_img),
        'lineage_workspace_schemas': sorted(LINEAGE_WORKSPACE_SCHEMAS),
        'dependency_rotation_headroom_bytes': int(policy.DEPENDENCY_ROTATION_HEADROOM_BYTES),
        'retired_image_pre_eviction_headroom_bytes': int(
            max(policy.DEPENDENCY_ROTATION_HEADROOM_BYTES, RETIRED_IMAGE_PRE_EVICTION_HEADROOM_BYTES)
        ),
        'dormant_dependency_env_grace_seconds': int(DORMANT_DEPENDENCY_ENV_GRACE_SECONDS),
        'active_run_statuses': sorted(ACTIVE_RUN_STATUSES),
        'inventory_family_prefixes': [
            'trunk-archive-', 'wasm-bindgen-', 'node-cache-', 'setup-node-',
            'cache-trust-sentinel-', 'oasis7-cache-permission-sentinel-',
        ],
        'strict_env_match_namespaces': {
            'ci-shared-native-trusted-v3': 'ci-shared-native-trusted-v4',
        },
    }


def _invoke_plan_maintenance(payload: dict) -> dict:
    validate_inventory(payload.get('entries'))
    if payload.get('active_runs') is not None:
        validate_active_runs(payload['active_runs'])
    if not isinstance(payload.get('run_started_at'), str):
        raise MaintenanceError('cache/run timestamp is invalid')
    timestamp(payload['run_started_at'])
    proc = _REAL_SUBPROCESS_RUN(
        [str(_resolve_maint_bin()), 'workspace-cache', 'plan-maintenance', '--input', '-'],
        input=json.dumps(payload),
        capture_output=True, text=True,
    )
    if proc.returncode != 0:
        msg = (proc.stderr or proc.stdout or 'workspace-cache plan-maintenance failed').strip()
        for pfx in ('error: ', 'ci-workspace-cache: '):
            if msg.startswith(pfx):
                msg = msg[len(pfx):]
        raise MaintenanceError(msg)
    return json.loads(proc.stdout)


def current_keys(value):
    """An explicit anchor per family; creation order cannot choose an anchor."""
    values = [value] if isinstance(value, str) else value
    if not isinstance(values, (list, tuple)) or not values:
        raise MaintenanceError('retention requires explicit current workspace keys')
    anchors = {}
    for key in values:
        name = policy.family_for_key(key)
        if name is None:
            raise MaintenanceError('current key is outside the managed workspace schemas')
        if name in anchors and anchors[name] != key:
            raise MaintenanceError('each workspace family requires one unambiguous current key')
        anchors[name] = key
    return [anchors[name] for name in sorted(anchors)]


def family(key):
    workspace = policy.family_for_key(key)
    if workspace:
        return workspace + '-workspace'
    match = RUST_KEY.fullmatch(key)
    if match:
        return 'rust/' + match['family']
    if key.startswith('v0-rust-'):
        match = re.match(r'v0-rust-(.+?-trusted-v[23])(?:-|$)', key)
        if match:
            return 'rust/' + match[1]
    for prefix in ('trunk-archive-', 'wasm-bindgen-', 'node-cache-', 'setup-node-', 'cache-trust-sentinel-',
                   'oasis7-cache-permission-sentinel-'):
        if key.startswith(prefix):
            return prefix.rstrip('-')
    return 'unknown'


def inventory_summary(entries):
    validate_inventory(entries)
    out = _invoke_plan_maintenance({
        'mode': 'bootstrap',
        'policy': _maintenance_policy_payload(entries),
        'entries': entries,
        'run_started_at': '2026-01-01T00:00:00Z',
        'active_runs': [],
    })
    return out['before']


def _hydrate_plan(plan: dict, entries: list, *, is_recovery: bool = False) -> dict:
    by_id = {entry['id']: entry for entry in entries if isinstance(entry, dict) and 'id' in entry}
    for section in ('retired_schemas', 'dependencies', 'workspace_recovery'):
        sec = plan.get(section)
        if isinstance(sec, dict) and 'recoveries' not in sec:
            sec['recoveries'] = [by_id[i] for i in sec.get('recovery_ids', ()) if i in by_id]
    if is_recovery and isinstance(plan.get('retired_namespaces'), dict):
        plan['retired_namespaces'].setdefault('pre_evicted_ids', [])
    return plan


def plan_bootstrap(entries, run_started_at, *, active_runs=None):
    validate_inventory(entries)
    res = _invoke_plan_maintenance({
        'mode': 'bootstrap',
        'policy': _maintenance_policy_payload(entries),
        'entries': entries,
        'run_started_at': run_started_at,
        'active_runs': [] if active_runs is None else active_runs,
    })['plan']
    return _hydrate_plan(res, entries)


def plan_retention(entries, current_key, run_started_at, *, max_bytes=None,
                   keep_generations=FORMAL_KEEP_GENERATIONS, active_runs=None):
    validate_inventory(entries)
    keys = current_keys(current_key)
    if type(keep_generations) is not int or keep_generations < 2:
        raise MaintenanceError('retention must preserve the current cache and a compatible recovery point')
    if max_bytes is not None and (type(max_bytes) is not int or max_bytes <= 0):
        raise MaintenanceError('workspace family byte budget is invalid')
    payload = {
        'mode': 'retention',
        'policy': _maintenance_policy_payload(entries),
        'entries': entries,
        'current_keys': keys,
        'run_started_at': run_started_at,
        'keep_generations': keep_generations,
        'active_runs': [] if active_runs is None else active_runs,
    }
    if max_bytes is not None:
        payload['max_bytes'] = max_bytes
    return _hydrate_plan(_invoke_plan_maintenance(payload)['plan'], entries)


def _collect_lineage_ancestry_pairs(entries, recoveries, keys, head_sha, is_ancestor):
    if not head_sha or is_ancestor is None:
        return None
    if not isinstance(head_sha, str) or not re.fullmatch(r'[0-9a-f]{40}', head_sha):
        raise MaintenanceError('workspace lineage requires the verified immutable main source')
    explicit_families = {policy.family_for_key(key) for key in keys}
    groups = defaultdict(list)
    for entry in entries:
        if managed(entry):
            groups[compatibility(entry)].append(entry)
    eligible = {}
    pairs = []
    for recovery in recoveries:
        schema = workspace_schema(recovery['key'])
        source = recovery['key'].rsplit('-', 1)[1]
        if (schema in LINEAGE_WORKSPACE_SCHEMAS
                and policy.family_for_key(recovery['key']) not in explicit_families
                and (source == head_sha or is_ancestor(source, head_sha) is True)):
            eligible[recovery['id']] = recovery
            if source != head_sha:
                pairs.append([source, head_sha])
    for old in eligible.values():
        old_group = compatibility(old)
        old_sources = {entry['key'].rsplit('-', 1)[1] for entry in groups[old_group]
                       if entry['size_in_bytes'] > 0}
        for new in eligible.values():
            if (old_group == compatibility(new) or old['version'] != new['version']
                    or workspace_schema(old['key']) != workspace_schema(new['key'])):
                continue
            source = new['key'].rsplit('-', 1)[1]
            if all(prior != source and is_ancestor(prior, source) is True for prior in old_sources):
                for prior in sorted(old_sources):
                    pairs.append([prior, source])
    return pairs


def plan_recovery(entries, run_started_at, *, repository_limit_bytes, current_key=None, active_runs=None,
                  verified_head_sha=None, is_ancestor=None):
    validate_inventory(entries)
    if type(repository_limit_bytes) is not int or repository_limit_bytes <= 0:
        raise MaintenanceError('recovery requires a verified positive repository budget')
    keys = current_keys(current_key) if current_key else []
    runs = validate_active_runs([] if active_runs is None else active_runs)
    base_payload = {
        'mode': 'recovery',
        'policy': _maintenance_policy_payload(entries),
        'entries': entries,
        'run_started_at': run_started_at,
        'repository_limit_bytes': repository_limit_bytes,
        'current_keys': keys,
        'active_runs': runs,
    }
    first_plan = _hydrate_plan(_invoke_plan_maintenance(base_payload)['plan'], entries, is_recovery=True)
    rot = first_plan['rotation']
    fallback_reclaimed = sum(
        item['size_in_bytes'] for item in first_plan['delete']
        if item.get('reason') in ('dormant superseded dependency environment', 'high-watermark retired image pre-eviction')
    )
    under_pressure = (
        rot['projected_repository_bytes'] + fallback_reclaimed > rot['resident_target_bytes']
        or any(fam['projected_bytes'] > fam['max_bytes'] for fam in first_plan['families'].values())
    )
    if not under_pressure or not verified_head_sha or is_ancestor is None:
        if under_pressure and verified_head_sha is not None and verified_head_sha != '' and (
            not isinstance(verified_head_sha, str) or not re.fullmatch(r'[0-9a-f]{40}', verified_head_sha)
        ) and is_ancestor is not None:
            raise MaintenanceError('workspace lineage requires the verified immutable main source')
        return first_plan
    pairs = _collect_lineage_ancestry_pairs(
        entries, first_plan['workspace_recovery']['recoveries'], keys, verified_head_sha, is_ancestor
    )
    base_payload['verified_head_sha'] = verified_head_sha
    base_payload['ancestry_pairs'] = pairs or []
    return _hydrate_plan(_invoke_plan_maintenance(base_payload)['plan'], entries, is_recovery=True)


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        # Never forward the job token to a redirected or arbitrary pagination URL.
        return None


class GitHubApi:
    def __init__(self, repository, token):
        if (not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9-]*/[A-Za-z0-9_.-]+', repository or '')
                or repository.split('/')[-1] in ('.', '..')):
            raise MaintenanceError('invalid GitHub repository')
        self.repository = repository
        self.token = token
        self.requests = 0
        self.active_run_inventory_retries = 0
        self.ancestry_requests = 0
        self.ancestry_deferred = False
        self.ancestry = {}
        self.deadline = time.monotonic() + MAX_SECONDS
        self.opener = build_opener(NoRedirect())

    def request(self, method, path):
        comparison = (method == 'GET' and re.fullmatch(
            r'/compare/[0-9a-f]{40}\.\.\.[0-9a-f]{40}\?per_page=1', path or '', re.ASCII))
        action = (method in ('GET', 'DELETE') and isinstance(path, str)
                  and path.startswith('/actions/') and '..' not in path)
        if not (action or comparison):
            raise MaintenanceError('API path is outside the repository Actions boundary')
        remaining = self.deadline - time.monotonic()
        if self.requests >= MAX_REQUESTS or remaining <= 0:
            raise MaintenanceError('cache API request/time budget exhausted')
        self.requests += 1
        headers = {'Accept': 'application/vnd.github+json', 'X-GitHub-Api-Version': '2022-11-28',
                   'User-Agent': 'oasis7-ci-cache-maintenance'}
        if self.token:
            headers['Authorization'] = 'Bearer ' + self.token
        request = Request(f'https://api.github.com/repos/{self.repository}{path}', headers=headers, method=method)
        try:
            with self.opener.open(request, timeout=min(15, remaining)) as response:
                if method == 'DELETE':
                    if response.status != 204:
                        raise MaintenanceError(f'cache DELETE returned HTTP {response.status}')
                    return True
                body = response.read(5 * 1024 * 1024 + 1)
                if len(body) > 5 * 1024 * 1024:
                    raise MaintenanceError('cache API response exceeds size budget')
                return json.loads(body)
        except HTTPError as error:
            if method == 'DELETE' and error.code == 404:
                return False
            raise MaintenanceApiError(method, error) from None
        except (URLError, OSError, ValueError) as error:
            if isinstance(error, MaintenanceError):
                raise
            # Do not print response bodies, bearer tokens, URLs or arbitrary exception messages.
            raise MaintenanceError(f'cache API {method} failed ({type(error).__name__})') from None

    def is_ancestor(self, older, newer):
        if any(not isinstance(sha, str) or not re.fullmatch(r'[0-9a-f]{40}', sha) for sha in (older, newer)):
            raise MaintenanceError('source ancestry requires immutable complete SHA identities')
        if older == newer:
            return True
        pair = older, newer
        if pair in self.ancestry:
            return self.ancestry[pair]
        if self.ancestry_requests >= MAX_ANCESTRY_REQUESTS:
            self.ancestry_deferred = True
            return None
        self.ancestry_requests += 1
        try:
            result = self.request('GET', f'/compare/{newer}...{older}?per_page=1')
        except MaintenanceApiError as error:
            if error.status != 404:
                raise
            # Missing historical objects cannot prove a successor; ordinary
            # within-group retention does not require this optional proof.
            self.ancestry[pair] = None
            self.ancestry_deferred = True
            return None
        if (not isinstance(result, dict) or not isinstance(result.get('base_commit'), dict)
                or result['base_commit'].get('sha') != newer
                or not isinstance(result.get('merge_base_commit'), dict)
                or not isinstance(result['merge_base_commit'].get('sha'), str)
                or not re.fullmatch(r'[0-9a-f]{40}', result['merge_base_commit']['sha'])
                or any(type(result.get(field)) is not int or result[field] < 0
                       for field in ('ahead_by', 'behind_by', 'total_commits'))
                or not isinstance(result.get('commits'), list) or len(result['commits']) > 1):
            raise MaintenanceError('source ancestry response has invalid immutable identity or counts')
        status = result.get('status')
        if status == 'behind':
            if (result['merge_base_commit']['sha'] != older or result['ahead_by'] != 0
                    or result['behind_by'] <= 0 or result['total_commits'] != 0 or result['commits']):
                raise MaintenanceError('source ancestry response does not prove the exact ancestor')
            value = True
        elif status in ('ahead', 'diverged') and result['ahead_by'] > 0:
            if (result['total_commits'] != result['ahead_by'] or len(result['commits']) != 1
                    or (status == 'ahead' and (result['behind_by'] != 0
                                              or result['merge_base_commit']['sha'] != newer))
                    or (status == 'diverged' and result['behind_by'] <= 0)):
                raise MaintenanceError('source ancestry response has inconsistent divergence')
            value = False
        else:
            raise MaintenanceError('source ancestry response has no valid relationship')
        self.ancestry[pair] = value
        return value

    def list_caches(self):
        entries, total, page = [], None, 1
        while True:
            result = self.request('GET', f'/actions/caches?per_page={PAGE_SIZE}&page={page}&sort=created_at&direction=asc')
            if not isinstance(result, dict) or type(result.get('total_count')) is not int or result['total_count'] < 0:
                raise MaintenanceError('cache pagination has invalid total_count')
            if total is None:
                total = result['total_count']
            if result['total_count'] != total:
                raise MaintenanceError('cache inventory changed during pagination')
            batch = result.get('actions_caches')
            validate_inventory(batch)
            if len(batch) > PAGE_SIZE or len(entries) + len(batch) > total:
                raise MaintenanceError('cache pagination exceeds expected count')
            entries.extend(batch)
            validate_inventory(entries)
            if len(entries) == total:
                return entries
            if len(batch) != PAGE_SIZE:
                raise MaintenanceError('cache pagination ended before total_count')
            page += 1

    def list_active_runs(self):
        for attempt in range(ACTIVE_RUN_INVENTORY_ATTEMPTS):
            try:
                return self._list_active_runs_once()
            except ActiveRunInventoryChanged:
                if attempt + 1 == ACTIVE_RUN_INVENTORY_ATTEMPTS:
                    raise
                self.active_run_inventory_retries += 1
                # Restart every status and page on this same bounded client.
                # Partial runs from the failed attempt cannot authorize deletion.

    def _list_active_runs_once(self):
        # The API has no "all unfinished" filter. Query every nonterminal
        # status, conservatively covering the entire repository. A run moving
        # between statuses may appear twice; its immutable identity must agree.
        active = {}
        for status in ACTIVE_RUN_STATUSES:
            entries, total, page = [], None, 1
            while True:
                result = self.request('GET', f'/actions/runs?per_page={PAGE_SIZE}&page={page}&status={status}')
                if (not isinstance(result, dict) or type(result.get('total_count')) is not int
                        or not 0 <= result['total_count'] <= MAX_FILTERED_RUNS):
                    raise MaintenanceError('active run pagination has invalid or truncated total_count')
                if total is None:
                    total = result['total_count']
                batch = validate_active_runs(result.get('workflow_runs'), self.repository, allow_completed=True)
                if len(batch) > PAGE_SIZE:
                    raise MaintenanceError('active run pagination exceeds expected count')
                if result['total_count'] != total:
                    raise ActiveRunInventoryChanged('active run inventory changed during pagination')
                if len(entries) + len(batch) > total:
                    raise ActiveRunInventoryChanged('active run pagination exceeds expected count')
                entries.extend(batch)
                validate_active_runs(entries, self.repository, allow_completed=True)
                if len(entries) == total:
                    break
                if len(batch) != PAGE_SIZE:
                    raise ActiveRunInventoryChanged('active run pagination ended before total_count')
                page += 1
            for entry in entries:
                prior = active.get(entry['id'])
                if prior and run_identity(prior) != run_identity(entry):
                    raise MaintenanceError('active run identity changed between status queries')
                if entry['status'] != 'completed':
                    active.setdefault(entry['id'], entry)
        return sorted(active.values(), key=lambda run: run['id'])

    def delete_cache(self, cache_id):
        if type(cache_id) is not int or cache_id <= 0:
            raise MaintenanceError('invalid cache ID')
        return self.request('DELETE', f'/actions/caches/{cache_id}')


def trusted_run_start(api, environment, current_key=None, *, bootstrap=False, recover=False):
    if bootstrap and recover:
        raise MaintenanceError('bootstrap and recovery modes cannot be combined')
    if bootstrap and current_key:
        raise MaintenanceError('bootstrap cannot be combined with current workspace keys')
    keys = [] if bootstrap or (recover and not current_key) else current_keys(current_key)
    sha = environment.get('GITHUB_SHA', '')
    event = environment.get('GITHUB_EVENT_NAME', '')
    run_id = environment.get('GITHUB_RUN_ID', '')
    workflow_ref = environment.get('GITHUB_WORKFLOW_REF')
    matched_rust = next(
        (path for path in RUST_WORKFLOW_PATHS if workflow_ref == f'{api.repository}/{path}@{MAIN_REF}'),
        None,
    )
    if matched_rust is not None:
        workflow, allowed_families, events = (matched_rust,
            {'formal', 'ordinary', 'formal-debug', 'formal-endpoint'}, ('push', 'schedule', 'workflow_dispatch'))
    elif workflow_ref == f'{api.repository}/.github/workflows/ordinary-cache.yml@{MAIN_REF}':
        workflow, allowed_families, events = '.github/workflows/ordinary-cache.yml', set(), ('push', 'schedule', 'workflow_run')
        if not recover or keys or environment.get('GITHUB_JOB') != 'cache-maintenance':
            raise MaintenanceError('ordinary producer permits only isolated unanchored recovery')
    elif workflow_ref == f'{api.repository}/{ECS_WORKFLOW_PATH}@{MAIN_REF}':
        workflow, allowed_families, events = ECS_WORKFLOW_PATH, {'ecs'}, ('workflow_dispatch',)
    elif workflow_ref == f'{api.repository}/{RELEASE_WORKFLOW_PATH}@{MAIN_REF}':
        workflow, allowed_families, events = RELEASE_WORKFLOW_PATH, set(), ('workflow_dispatch',)
        if not recover or keys or environment.get('CACHE_MAINTENANCE_SOURCE_SHA') != sha:
            raise MaintenanceError('Release recovery requires the matching current source plan and no workspace keys')
    else:
        raise MaintenanceError('retention requires a trusted main Rust, ECS or Release workflow')
    if bootstrap and workflow not in RUST_WORKFLOW_PATHS:
        raise MaintenanceError('bootstrap requires the trusted main Rust workflow')
    if (environment.get('GITHUB_ACTIONS') != 'true' or environment.get('GITHUB_REF') != MAIN_REF
            or environment.get('GITHUB_REPOSITORY') != api.repository
            or event not in events
            or not re.fullmatch(r'[1-9][0-9]*', run_id)
            or not re.fullmatch(r'[0-9a-f]{40}', sha)
            or environment.get('GITHUB_WORKFLOW_SHA') != sha
            or any(policy.family_for_key(key) not in allowed_families or not key.endswith('-' + sha) for key in keys)):
        raise MaintenanceError('retention requires the current trusted main workflow and exact source keys')
    if event == 'workflow_dispatch' and workflow in RUST_WORKFLOW_PATHS:
        try:
            payload = json.loads(Path(environment.get('GITHUB_EVENT_PATH', '')).read_text())
            full = payload.get('inputs', {}).get('run_mode') == 'full'
        except (OSError, ValueError, AttributeError):
            full = False
        if not full:
            raise MaintenanceError('manual retention requires run_mode=full in the workflow event')
    if event == 'workflow_run' and workflow == '.github/workflows/ordinary-cache.yml':
        try:
            payload = json.loads(Path(environment.get('GITHUB_EVENT_PATH', '')).read_text())
            upstream = payload.get('workflow_run') if isinstance(payload, dict) else None
            repo_info = upstream.get('head_repository') if isinstance(upstream, dict) else None
            wf_info = payload.get('workflow') if isinstance(payload, dict) else None
            valid_upstream = (
                isinstance(upstream, dict)
                and upstream.get('head_branch') == 'main'
                and isinstance(upstream.get('conclusion'), str)
                and upstream.get('conclusion') not in ('', 'cancelled', 'skipped')
                and isinstance(repo_info, dict)
                and repo_info.get('full_name') == api.repository
                and (
                    upstream.get('path') == '.github/workflows/rust-cache.yml'
                    or (isinstance(wf_info, dict) and wf_info.get('path') == '.github/workflows/rust-cache.yml')
                )
            )
        except (OSError, ValueError, AttributeError):
            valid_upstream = False
        if not valid_upstream:
            raise MaintenanceError('workflow_run recovery requires a completed main rust-cache.yml upstream run')
    run = api.request('GET', f'/actions/runs/{run_id}')
    if (not isinstance(run, dict) or run.get('id') != int(run_id) or run.get('head_sha') != sha
            or run.get('head_branch') != 'main' or run.get('event') != event
            or run.get('path') != workflow
            or not isinstance(run.get('repository'), dict)
            or run['repository'].get('full_name') != api.repository):
        raise MaintenanceError('REST workflow run identity does not match the trusted main execution')
    timestamp(run.get('created_at'))
    return run['created_at']


def empty_report(apply, *, bootstrap=False, recover=False):
    return {'mode': 'apply' if apply else 'dry-run', 'status': 'skipped', 'bootstrap': bootstrap, 'recover': recover,
            'policy': {'formal_max_bytes': FORMAL_MAX_BYTES, 'keep_generations': FORMAL_KEEP_GENERATIONS,
                       'workspace_families': {name: {field: values.get(field) for field in
                           ('max_upload_bytes', 'max_bytes', 'rotation_bytes', 'migration_bytes',
                            'staging_bytes', 'keep_generations')}
                           for name, values in policy.FAMILIES.items()},
                       'retired_namespaces': RETIRED_NAMESPACES,
                       'dependency_namespaces': sorted(LEGACY_DEPENDENCY_NAMESPACES if bootstrap else DEPENDENCY_NAMESPACES),
                       'lineage_workspace_schemas': sorted(LINEAGE_WORKSPACE_SCHEMAS),
                       'max_ancestry_requests': MAX_ANCESTRY_REQUESTS,
                       'bootstrap_retired_schemas': sorted(RETIRED_WORKSPACE_SCHEMAS),
                       'dependency_rotation_headroom_bytes': policy.DEPENDENCY_ROTATION_HEADROOM_BYTES},
            'before': None, 'after': None, 'plan': None, 'delete_candidates': [],
            'stable_replacement_ids': {}, 'stable_recovery_ids': [], 'stable_dependency_recovery_ids': [],
            'stable_workspace_recovery_ids': [], 'capacity_before': None, 'capacity_revalidation': None,
            'rotation_after': None, 'active_run_inventory_retries': 0,
            'ancestry_requests': 0, 'ancestry_deferred': False,
            'deleted_ids': [], 'deleted_dependency_ids': [], 'deleted_workspace_ids': [],
            'deleted_namespace_ids': [], 'already_absent_ids': [], 'warnings': []}


def maintain(api, current_key=None, run_started_at=None, *, apply=False, bootstrap=False, recover=False,
             repository_budget_bytes=None, verified_head_sha=None):
    report = empty_report(apply, bootstrap=bootstrap, recover=recover)
    try:
        if bootstrap and recover:
            raise MaintenanceError('bootstrap and recovery modes cannot be combined')
        if bootstrap and current_key:
            raise MaintenanceError('bootstrap cannot be combined with current workspace keys')
        if (apply or recover) and (not (current_key or bootstrap or recover) or not run_started_at):
            raise MaintenanceError('apply requires an anchor or recovery mode and a verified workflow run boundary')
        def read_inventory(field):
            if not recover:
                return validate_inventory(api.list_caches())
            report[field] = {}
            boundary = SimpleNamespace(validate_inventory=validate_inventory, MaintenanceApiError=MaintenanceApiError)
            return policy.capacity_context(boundary, api, repository_budget_bytes, report[field])

        def build_plan(entries, capacity):
            active_runs = api.list_active_runs()
            if recover:
                return plan_recovery(entries, run_started_at, current_key=current_key, active_runs=active_runs,
                                     repository_limit_bytes=capacity['effective_repository_budget_bytes'],
                                     verified_head_sha=verified_head_sha,
                                     is_ancestor=api.is_ancestor if verified_head_sha else None)
            if bootstrap:
                return plan_bootstrap(entries, run_started_at, active_runs=active_runs)
            return plan_retention(entries, current_key, run_started_at, active_runs=active_runs)
        first = read_inventory('capacity_before')
        report['policy']['retired_namespaces'] = effective_retired_namespaces(first)
        report['before'] = inventory_summary(first)
        if current_key or bootstrap or recover:
            report['plan'] = build_plan(first, report['capacity_before'])
        if not apply:
            report['status'] = 'dry-run'
            return report
        initial = {entry['id']: entry for entry in report['plan']['delete']}
        second = read_inventory('capacity_revalidation')
        latest_plan = build_plan(second, report['capacity_revalidation'])
        for key in report['plan']['current_keys']:
            first_current = next(entry for entry in first if managed(entry) and entry['key'] == key)
            second_current = next(entry for entry in second if managed(entry) and entry['key'] == key)
            if immutable_identity(first_current) != immutable_identity(second_current):
                raise MaintenanceError('confirmed current cache identity changed between inventories')
        first_replacements = report['plan']['retired_namespaces']['replacements']
        second_replacements = latest_plan['retired_namespaces']['replacements']
        stable = {}
        for namespace, replacements in first_replacements.items():
            identities = {immutable_identity(entry) for entry in replacements}
            stable[namespace] = sorted(entry['id'] for entry in second_replacements.get(namespace, [])
                                       if immutable_identity(entry) in identities)
        report['stable_replacement_ids'] = stable
        stable_replacements = [entry for replacements in second_replacements.values()
                               for entry in replacements if entry['id'] in stable.get(rust_namespace(entry), [])]
        for section, result_field, label in (
                ('retired_schemas', 'stable_recovery_ids', 'retired workspace'),
                ('dependencies', 'stable_dependency_recovery_ids', 'dependency'),
                ('workspace_recovery', 'stable_workspace_recovery_ids', 'workspace')):
            if section not in report['plan']:
                continue
            first_group, second_group = report['plan'][section], latest_plan[section]
            identities = {immutable_identity(entry) for entry in first_group['recoveries']}
            report[result_field] = sorted(entry['id'] for entry in second_group['recoveries']
                                          if immutable_identity(entry) in identities)
            if set(first_group['recovery_ids']) - set(report[result_field]):
                report['warnings'].append(label + ' recovery changed between inventories; affected groups deferred')
        stable_recoveries = (set(report['stable_recovery_ids']) | set(report['stable_dependency_recovery_ids'])
                             | set(report['stable_workspace_recovery_ids']))
        # Revalidation may only shrink the original mutation set. A recent read,
        # new cache or archive identity change cannot expand this invocation.
        candidates = [entry for entry in latest_plan['delete'] if entry['id'] in initial
                      and immutable_identity(entry) == immutable_identity(initial[entry['id']])
                      and entry.get('recovery_id') == initial[entry['id']].get('recovery_id')
                      and (not entry.get('replacement_family') or any(
                          rust_namespace(successor) == entry['replacement_family']
                          and compatible_namespace_replacement(entry, successor)
                          for successor in stable_replacements))
                      and (not entry.get('recovery_id') or entry['recovery_id'] in stable_recoveries)]
        report['plan'] = latest_plan
        report['delete_candidates'] = candidates
        report['status'] = 'completed'
        for entry in candidates:
            try:
                deleted = api.delete_cache(entry['id'])
                report['deleted_ids' if deleted else 'already_absent_ids'].append(entry['id'])
                if deleted:
                    category = ('workspace' if managed(entry) else
                                'dependency' if rust_namespace(entry) in DEPENDENCY_NAMESPACES else 'namespace')
                    report['deleted_' + category + '_ids'].append(entry['id'])
            except MaintenanceError as error:
                report['status'] = 'partial'
                report['warnings'].append(str(error))
                break
        try:
            report['after'] = inventory_summary(api.list_caches())
            if recover:
                limit = report['capacity_revalidation']['effective_repository_budget_bytes']
                observed = report['after']['total_bytes']
                report['rotation_after'] = dict(effective_repository_budget_bytes=limit,
                    observed_repository_bytes=observed, available_repository_bytes=max(0, limit - observed),
                    headroom_deficit_bytes=max(0, observed + policy.DEPENDENCY_ROTATION_HEADROOM_BYTES - limit))
                if report['rotation_after']['headroom_deficit_bytes']:
                    report['warnings'].append('dependency rotation headroom remains below target; protected or other caches retained')
        except MaintenanceError as error:
            report['warnings'].append('remaining storage unknown: ' + str(error))
        if latest_plan['protected_over_budget_bytes']:
            report['warnings'].append('protected concurrent/current/recovery caches exceed a workspace family budget')
    except ValueError as error:
        report['warnings'].append(str(error))
    finally:
        retries = getattr(api, 'active_run_inventory_retries', 0)
        report['active_run_inventory_retries'] = retries if type(retries) is int else 0
        ancestry_requests = getattr(api, 'ancestry_requests', 0)
        report['ancestry_requests'] = ancestry_requests if type(ancestry_requests) is int else 0
        report['ancestry_deferred'] = getattr(api, 'ancestry_deferred', False) is True
        if report['ancestry_deferred']:
            report['warnings'].append('some workspace source comparisons deferred; unproven compatibility groups retained')
    return report


def render_summary(report):
    def cell(value):
        return html.escape(str(value)).replace('|', '&#124;').replace('\n', ' ')

    lines = ['## CI cache storage', '', f"Mode: **{report['mode']}**; status: **{report['status']}**.", '']
    if report.get('recover'):
        lines += ['Recovery uses existing complete main workspace anchors even when this run saved no new cache.',
                  'Current-format groups target two generations; pressure may retire extra inactive copies or verified source ancestors while retaining a complete permanent successor.',
                  'Current exact keys, ambiguous groups, incomplete uploads and observed activity remain protected.', '']
    elif report.get('bootstrap'):
        lines += ['Bootstrap prunes enumerated retired workspace formats and redundant compatible dependency snapshots.',
                  'Every full compatibility prefix and cache version retains its newest complete recovery snapshot.',
                  'Current workspace schemas and other dependency environments are preserved; ambiguous, concurrent and actively accessed entries are protected.', '']
    else:
        lines += ['Each anchored main workspace family targets two current-compatible generations.',
                  'Current, previous compatible, concurrent and actively accessed caches take priority over these limits.',
                  'Retired Rust namespaces require a complete main replacement with the same identity in both inventories.', '']
    lines += ['Allowlisted dependency namespaces retain one complete recovery per existing restore prefix and cache version.',
              'A later dependency snapshot is a fallback candidate, not a promise to contain all older dependencies.', '']
    for label in ('before', 'after'):
        inventory = report[label]
        if inventory is None:
            lines += [f'{label.title()} inventory: unknown / not queried.', '']
            continue
        lines += [f"### {label.title()} inventory", '',
                  f"{inventory['total_count']:,} caches; **{inventory['total_bytes']:,} compressed bytes**.", '',
                  '| Family | Ref | Entries | Compressed bytes |', '| --- | --- | ---: | ---: |']
        for group in inventory['groups']:
            lines.append(f"| {cell(group['family'])} | {cell(group['ref'])} | {group['count']} | {group['bytes']:,} |")
        lines.append('')
    if report['plan']:
        plan = report['plan']
        retired = plan['retired_namespaces']
        if report.get('recover'):
            rotation = plan['rotation']
            workspaces = plan['workspace_recovery']
            lines += [f"Dependency rotation headroom target: {rotation['dependency_headroom_target_bytes']:,} bytes; "
                      f"repository resident target: {rotation['resident_target_bytes']:,} bytes.", '',
                      f"Planned remaining repository bytes: {rotation['projected_repository_bytes']:,}; "
                      f"planned headroom deficit: {rotation['projected_headroom_deficit_bytes']:,} bytes.", '',
                      f"Explicit current keys: {cell(plan['current_keys'])}; "
                      f"workspace recovery IDs: {cell(workspaces['recovery_ids'])}; "
                      f"stable in both inventories: {cell(report['stable_workspace_recovery_ids'])}.", '',
                      f"Ambiguous or incomplete workspace groups deferred: {len(workspaces['blocked_groups'])}.", '',
                      f"Verified source-lineage retirements: {len(workspaces['source_lineage'])}; "
                      f"immutable-source requests: {report['ancestry_requests']}; "
                      f"unproven comparisons deferred: {report['ancestry_deferred']}.", '',
                      '| Workspace family | Resident target | Planned remaining bytes | Protected excess |',
                      '| --- | ---: | ---: | ---: |']
            for name, values in sorted(plan['families'].items()):
                lines.append(f"| {cell(name)} | {values['max_bytes']:,} | {values['projected_bytes']:,} | "
                             f"{values['protected_over_budget_bytes']:,} |")
            lines.append('')
            if report['rotation_after']:
                observed = report['rotation_after']
                lines += [f"Observed remaining headroom: {observed['available_repository_bytes']:,} bytes; "
                          f"remaining target deficit: {observed['headroom_deficit_bytes']:,} bytes.", '']
        elif report.get('bootstrap'):
            schemas = plan['retired_schemas']
            lines += [f"Retired workspace entries: {schemas['managed_count']:,}; "
                      f"compressed bytes: {schemas['managed_bytes']:,}; protected bytes: {schemas['protected_bytes']:,}.", '',
                      f"Recovery snapshot IDs: {cell(schemas['recovery_ids'])}; "
                      f"stable in both inventories: {cell(report['stable_recovery_ids'])}.", '',
                      f"Ambiguous or incomplete retired groups deferred: {len(schemas['blocked_groups'])}.", '']
        else:
            lines += [f"Explicit current keys: {cell(plan['current_keys'])}.", '',
                      f"Unanchored families (no workspace deletions): {cell(plan['unanchored_families'])}.", '',
                      '| Anchored family | Resident byte target | Managed bytes | Protected bytes | Protected excess |',
                      '| --- | ---: | ---: | ---: | ---: |']
            for name, values in sorted(plan['families'].items()):
                lines.append(f"| {cell(name)} | {values['max_bytes']:,} | {values['managed_bytes']:,} | "
                             f"{values['protected_bytes']:,} | {values['protected_over_budget_bytes']:,} |")
            lines += ['', f"Anchored workspace bytes at planning: {plan['managed_bytes']:,}; protected: {plan['protected_bytes']:,}; "
                      f"protected excess: {plan['protected_over_budget_bytes']:,}.", '']
        lines += [f"Activity protection starts at {cell(plan['protection_started_at'])}; "
                  f"unfinished repository runs: {cell(plan['active_run_ids'])}.", '',
                  f"Dependency snapshots: {plan['dependencies']['managed_count']:,} entries, "
                  f"{plan['dependencies']['managed_bytes']:,} compressed bytes; "
                  f"protected bytes: {plan['dependencies']['protected_bytes']:,}; "
                  f"planned remaining bytes: {plan['dependencies']['projected_bytes']:,}.", '',
                  f"Dependency recovery IDs: {cell(plan['dependencies']['recovery_ids'])}; "
                  f"stable in both inventories: {cell(report['stable_dependency_recovery_ids'])}; "
                  f"ambiguous or incomplete groups deferred: {len(plan['dependencies']['blocked_groups'])}.", '',
                  f"Retired namespaces: {retired['managed_count']:,} entries, {retired['managed_bytes']:,} compressed bytes; "
                  f"protected IDs: {cell(retired['protected_ids'])}; "
                  f"missing complete replacement families: {cell(retired['missing_replacements'])}.", '',
                  f"Stable replacement IDs: {cell(report['stable_replacement_ids'])}.", '',
                  f"Verified DELETE candidates: {len(report['delete_candidates'])}; "
                  f"confirmed deleted IDs: {cell(report['deleted_ids'])}; already absent IDs: {cell(report['already_absent_ids'])}.", '',
                  f"Confirmed deleted IDs by category — dependency: {cell(report['deleted_dependency_ids'])}; "
                  f"workspace: {cell(report['deleted_workspace_ids'])}; retired namespaces: {cell(report['deleted_namespace_ids'])}.", '',
                  'The complete plan and per-ID results are in the step log. Planned bytes are not measured reclamation.', '']
    lines += [f"Active-run complete-inventory retries: {report['active_run_inventory_retries']}.", '']
    for warning in report['warnings']:
        lines += ['Warning: ' + cell(warning), '']
    return '\n'.join(lines)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--check-planner', action='store_true',
                        help='prepare the native planner and verify an empty inventory without contacting GitHub')
    parser.add_argument('--apply', action='store_true', help='delete only after trusted main run and recovery/anchor verification')
    parser.add_argument('--bootstrap', action='store_true',
                        help='prune known retired workspace and compatible dependency redundancy without a new saved key')
    parser.add_argument('--recover', action='store_true',
                        help='recover workspace rotation from stable existing anchors even without a new saved key')
    parser.add_argument('--repository-budget-bytes', default=os.environ.get('CI_CACHE_REPOSITORY_BUDGET_BYTES'))
    parser.add_argument('--current-key', action='append',
                        help='exact confirmed workspace key; repeat for distinct families; otherwise only recovery/bootstrap can plan deletion')
    parser.add_argument('--repository', default=os.environ.get('GITHUB_REPOSITORY'))
    parser.add_argument('--summary', default=os.environ.get('GITHUB_STEP_SUMMARY'))
    args = parser.parse_args(argv)
    if args.check_planner:
        if args.apply or args.recover or args.bootstrap or args.current_key:
            parser.error('--check-planner cannot be combined with maintenance operations')
        # Warm the same runner-local executable used by the later token-bearing step.
        summary = inventory_summary([])
        if summary.get('total_count') != 0 or summary.get('total_bytes') != 0:
            raise MaintenanceError('native cache planner returned an invalid empty inventory')
        return 0
    report = empty_report(args.apply, bootstrap=args.bootstrap, recover=args.recover)
    try:
        if args.bootstrap and args.recover:
            raise MaintenanceError('bootstrap and recovery modes cannot be combined')
        if args.bootstrap and args.current_key:
            raise MaintenanceError('bootstrap cannot be combined with current workspace keys')
        token = os.environ.get('CACHE_MAINTENANCE_TOKEN', '')
        if args.apply and (not token or not (args.current_key or args.bootstrap or args.recover)):
            raise MaintenanceError('apply requires the scoped job token and an exact saved key or recovery mode')
        api = GitHubApi(args.repository, token)
        cutoff = (trusted_run_start(api, os.environ, args.current_key, bootstrap=args.bootstrap, recover=args.recover)
                  if args.current_key or args.bootstrap or args.recover else None)
        report = maintain(api, args.current_key, cutoff, apply=args.apply, bootstrap=args.bootstrap, recover=args.recover,
                          repository_budget_bytes=policy.configured_budget(args.repository_budget_bytes) if args.recover else None,
                          verified_head_sha=os.environ.get('GITHUB_SHA') if args.recover else None)
    except ValueError as error:
        report['warnings'].append(str(error))
    if args.summary:
        try:
            with Path(args.summary).open('a') as output:
                output.write(render_summary(report) + '\n')
        except OSError:
            report['warnings'].append('could not write cache step summary')
    if args.apply and args.recover and os.environ.get('GITHUB_OUTPUT') and report['status'] == 'completed':
        with open(os.environ['GITHUB_OUTPUT'], 'a') as stream:
            print('recovered=true', file=stream)
    print(json.dumps(report, indent=2, sort_keys=True))
    for warning in report['warnings']:
        print('::warning::' + warning.replace('%', '%25').replace('\r', '%0D').replace('\n', '%0A'))
    return 0  # Cache maintenance cannot change the required build/test outcome.


if __name__ == '__main__':
    raise SystemExit(main())
