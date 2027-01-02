#!/usr/bin/env python3
"""Executable ownership and lightweight service dependency contracts."""
from pathlib import Path
import json
import os
import re
import tomllib
import unittest
import tempfile
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
ORIGINAL_EXECUTABLE_NAMES = frozenset({
    'oasis7_chain_runtime',
    'oasis7_chain_transfer_submit_client',
    'oasis7_game_launcher',
    'oasis7_generate_world_artifact',
    'oasis7_governance_registry_audit',
    'oasis7_governance_registry_import',
    'oasis7_init_demo',
    'oasis7_liveops_grant_cli',
    'oasis7_llm_agent_demo',
    'oasis7_llm_provider_probe',
    'oasis7_local_server',
    'oasis7_provider_local_bridge',
    'oasis7_provider_parity_bench',
    'oasis7_pure_api_client',
    'oasis7_rollback_strict_audit_evidence',
    'oasis7_runtime_module_routing_perf',
    'oasis7_testnet_faucet',
    'oasis7_world_repair_rebuild',
})


def manifest(package):
    return tomllib.loads((ROOT / 'crates' / package / 'Cargo.toml').read_text())


def workspace_ownership(root):
    """Resolve active path members and Cargo binary forms, without pinning owners."""
    root = root.resolve()
    workspace = tomllib.loads((root / 'Cargo.toml').read_text())['workspace']
    excluded = {p.resolve() for pattern in workspace.get('exclude', []) for p in root.glob(pattern)}
    explicit = {root / member for member in workspace['members'] if not any(c in member for c in '*?[')}
    if any(not (path / 'Cargo.toml').is_file() for path in explicit):
        raise AssertionError('missing explicit workspace member manifest')
    pending = []
    for pattern in workspace['members']:
        paths = list(root.glob(pattern))
        if not paths:
            raise AssertionError('workspace member pattern has no matches: ' + pattern)
        pending.extend(p for p in paths if p in explicit or p.resolve() not in excluded)
    visited, packages, executables = set(), {}, {}
    while pending:
        directory = pending.pop().resolve()
        if directory in visited:
            continue
        visited.add(directory)
        if not directory.is_relative_to(root):
            raise AssertionError('workspace member escapes repository')
        data = tomllib.loads((directory / 'Cargo.toml').read_text())
        package = data['package']['name']
        if package in packages:
            raise AssertionError('duplicate package identity: ' + package)
        packages[package] = directory
        if package == 'oasis7' and (data['package'].get('autobins') is not False
                or data.get('bin') or list((directory / 'src/bin').rglob('*.rs'))):
            raise AssertionError('the core package must remain a library')
        tables = [data, *data.get('target', {}).values()]
        for table in tables:
            for kind in ('dependencies', 'build-dependencies', 'dev-dependencies'):
                for name, spec in table.get(kind, {}).items():
                    if not isinstance(spec, dict):
                        continue
                    parent = directory
                    if spec.get('workspace') is True:
                        spec = workspace.get('dependencies', {}).get(name, {})
                        parent = root
                    if not isinstance(spec, dict) or 'path' not in spec:
                        continue
                    path = (parent / spec['path']).resolve()
                    if path.is_relative_to(root) and path not in excluded:
                        pending.append(path)
        declared = {}
        for target in data.get('bin', []):
            name = target['name']
            if name in declared:
                raise AssertionError('duplicate explicit binary: ' + name)
            source = target.get('path')
            if source is None:
                choices = ([directory / 'src/main.rs'] if name == package else []) + [
                    directory / 'src/bin' / (name + '.rs'), directory / 'src/bin' / name / 'main.rs']
                choices = [path for path in choices if path.is_file()]
                if len(choices) != 1:
                    raise AssertionError('ambiguous or missing binary source: ' + name)
                source = str(choices[0].relative_to(directory))
            declared[name] = directory / source
        targets = list(declared.items())
        if data['package'].get('autobins', True):
            explicit_sources = {path.resolve() for path in declared.values()}
            automatic = [(package, directory / 'src/main.rs')]
            automatic += [(p.stem, p) for p in (directory / 'src/bin').glob('*.rs')]
            automatic += [(p.parent.name, p) for p in (directory / 'src/bin').glob('*/main.rs')]
            targets += [(name, path) for name, path in automatic
                        if name not in declared and path.resolve() not in explicit_sources and path.is_file()]
        for name, path in targets:
            normalized = Path(os.path.abspath(path))
            if not path.is_file() or path.resolve() != normalized or not normalized.is_relative_to(directory):
                raise AssertionError('invalid binary source: ' + str(path))
            if name in executables:
                raise AssertionError('duplicate binary identity: ' + name)
            executables[name] = (package, normalized)
    if not packages:
        raise AssertionError('workspace has no active packages')
    return executables, packages


def flat_rust_imports(source, crate_path):
    """Read direct, unaliased members of one Rust import path."""
    pattern = '^use ' + re.escape(crate_path) + r'::(?:([A-Za-z_]\w*)|\{([^{};]*)\});'
    return {
        member.strip()
        for direct, group in re.findall(pattern, source, re.MULTILINE)
        for member in ([direct] if direct else group.split(','))
        if re.fullmatch(r'[A-Za-z_]\w*', member.strip())
    }


def require_materialized_native_archive(root):
    """The trusted gate requires real L4 archive behavior and selected facades."""
    native = root / 'crates/oasis7_runtime_world_host/src/simulator_archive'
    if not native.exists():
        native = root / 'crates/oasis7_runtime_host/src/simulator_archive'
    facade = root / 'crates/oasis7/src/simulator'

    def require(path, patterns):
        source = path.read_text()
        for pattern in patterns:
            if re.search(pattern, source, re.MULTILINE) is None:
                raise AssertionError(f'incomplete native archive source: {path}: {pattern}')
        return source

    require(native / 'mod.rs', (
        r'^pub mod archive;$', r'^pub mod kernel_host;$', r'^pub mod persist;$',
    ))
    require(native / 'kernel_host.rs', (
        r'^pub struct WorldKernel \{$', r'^\s*kernel: NativeKernel,',
        r'^\s*runtime_events: .*RuntimeWorldEvent',
        r'^\s*archive_origin: .*ArchiveOrigin',
        r'^impl WorldKernel \{$', r'^\s*fn assert_journal_sidecar\(',
        r'^\s*pub fn snapshot\(', r'^\s*pub fn journal_snapshot\(',
        r'^\s*pub fn replay_from_snapshot\(',
        r'^\s*pub fn save_to_dir\(', r'^\s*pub fn load_from_dir\(',
    ))
    require(native / 'persist.rs', (
        r'^pub struct WorldSnapshot \{$', r'^pub struct WorldJournal \{$',
        r'^\s*pub runtime_snapshot: Option<RuntimeSnapshot>,',
        r'^\s*pub player_gameplay: Option<PlayerGameplaySnapshot>,',
        r'^\s*pub chain_resource_manifest: ChainResourceManifest,',
        r'^impl WorldSnapshot \{$', r'^impl WorldJournal \{$',
    ))
    archive_source = require(native / 'archive.rs', (
        r'^(?:pub struct WorldEvent \{|pub type WorldEvent = CompositeWorldEvent<RuntimeWorldEvent>;)$',
        r'^pub struct WorldSnapshotExtensions \{$',
        r'^impl WorldSnapshot \{$', r'^\s*pub fn into_kernel_parts\(',
        r'^\s*pub fn from_kernel_parts\(',
    ))
    if 'pub struct WorldEvent {' in archive_source:
        require(native / 'archive.rs', (r'^\s*pub runtime_event: Option<RuntimeWorldEvent>,',))
    for name, patterns in (
        ('archive_origin.rs', (r'ArchiveOrigin \{',)),
        ('codec.rs', (r'^impl Serialize for WorldKernel \{$',)),
        ('forwarding.rs', (r'^impl WorldKernel \{$', r'self\.kernel\.set_module_source_compiler')),
        ('journal_view.rs', (r'WorldJournalView',)),
    ):
        require(native / 'kernel_host' / name, patterns)

    if (facade / 'mod.rs').is_file():
        selected = (facade / 'mod.rs').read_text()
        for name, module, visibility in (
            ('archive_host_facade.rs', 'archive', 'pub '),
            ('persist_host_facade.rs', 'persist', r'pub\(crate\) '),
            ('kernel_host_host_facade.rs', 'kernel_host', ''),
        ):
            native_decl = (r'#\[cfg\(not\(target_arch = "wasm32"\)\)\]\s*'
                           + re.escape(f'#[path = "{name}"]')
                           + r'\s*' + visibility + r'mod ' + module + r';')
            wasm_decl = (r'#\[cfg\(target_arch = "wasm32"\)\]\s*'
                         + visibility + r'mod ' + module + r';')
            unified_decl = (r'(?m)^'
                            + re.escape(f'#[path = "{name}"]')
                            + r'\s*' + visibility + r'mod ' + module + r';')
            has_native = re.search(native_decl, selected) is not None
            has_wasm = re.search(wasm_decl, selected) is not None
            has_unified = not has_native and re.search(unified_decl, selected) is not None
            if not ((has_native and has_wasm) or has_unified):
                if has_native and not has_wasm:
                    raise AssertionError(f'original wasm archive removed: {module}')
                raise AssertionError(f'native archive facade not selected: {module}')
            require(facade / name, (
                r'^pub use oasis7_runtime_host::simulator_archive::' + module + r'::\*;$',
            ))


class Ownership(unittest.TestCase):
    def test_chain_and_viewer_observability_use_native_owner(self):
        """The actual process startup and diagnostics must share one native owner."""
        native = ROOT / 'crates/oasis7_observability/src/lib.rs'
        source = native.read_text()
        for function in ('init_tracing', 'emit_stderr_or_event', 'resolve_trace_session_id'):
            self.assertIn(f'pub fn {function}(', source)
        for package in ('oasis7_chain_runtime', 'oasis7_chain_entry'):
            deps = manifest(package)['target']['cfg(not(target_arch = "wasm32"))']['dependencies']
            self.assertEqual(deps['oasis7_observability'], {'path': '../oasis7_observability'})
            for rust in (ROOT / 'crates' / package / 'src').rglob('*.rs'):
                self.assertNotIn('oasis7::observability::', rust.read_text(), str(rust))
        for package, relative, function in (
            ('oasis7_chain_http_host', 'host.rs', 'resolve_trace_session_id'),
            ('oasis7_chain_execution_bridge', 'host/execution_bridge/driver_observability.rs', 'emit_stderr_or_event'),
            ('oasis7_runtime_host', 'session_worker/application.rs', 'resolve_trace_session_id'),
            ('oasis7_runtime_host', 'web_session.rs', 'emit_stderr_or_event'),
        ):
            source = (ROOT / 'crates' / package / 'src' / relative).read_text()
            self.assertIn(f'oasis7_observability::{function}', source, relative)

    def test_offline_demo_and_web_bridge_do_not_route_through_the_legacy_host(self):
        chain = manifest('oasis7_chain_runtime')
        examples = {entry['name']: entry for entry in chain['example']}
        self.assertFalse(examples['codec_cost'].get('required-features'))
        self.assertNotIn('legacy-viewer-host', chain['features']['default'])
        native = ROOT / 'crates/oasis7_chain_runtime/src'
        self.assertFalse((native / 'viewer_demo.rs').exists())
        self.assertFalse((native / 'viewer_server.rs').exists())
        demo = (ROOT / 'crates/oasis7_runtime_host/src/viewer/viewer_demo_test_support.rs').read_text()
        playback = (ROOT / 'crates/oasis7_runtime_host/src/viewer/viewer_server_test_support.rs').read_text()
        example = (native.parent / 'examples/codec_cost/native.rs').read_text()
        example_cli = (native.parent / 'examples/codec_cost/main.rs').read_text()
        self.assertIn('#[cfg(target_arch = "wasm32")]\nfn main() {', example_cli)
        self.assertIn('std::process::exit(64);', example_cli)
        self.assertIn('#[cfg(not(target_arch = "wasm32"))]\nfn main() {', example_cli)
        self.assertIn('#[cfg(not(target_arch = "wasm32"))]\nmod native;', example_cli)
        self.assertNotIn('oasis7_runtime_host', demo + playback + example + example_cli)
        self.assertIn('oasis7_runtime_world_host::viewer::', playback)
        self.assertIn('oasis7_runtime_world_host::viewer::native_viewer_codec::', example)
        self.assertIn('WorldKernel', flat_rust_imports(
            demo, 'oasis7_runtime_world_host::simulator_archive::kernel_host'))
        app = (ROOT / 'crates/oasis7_runtime_host/src/session_worker/application.rs').read_text()
        self.assertIn('use crate::web_session::WebListener;', app)

    def test_native_client_is_free_of_viewer_servers(self):
        for package in ('oasis7_game_client', 'oasis7_viewer_runtime'):
            root = ROOT / 'crates' / package
            self.assertNotIn('tungstenite', (root / 'Cargo.toml').read_text())
        for package in ('oasis7_game_client', 'oasis7_viewer_runtime', 'oasis7_runtime_host'):
            self.assertFalse((ROOT / 'crates' / package / 'src/viewer_web_bridge.rs').exists())
        host = ROOT / 'crates/oasis7_runtime_host/src'
        web = (host / 'web_session.rs').read_text().split('#[cfg(test)]', 1)[0]
        for relay in ('upstream_addr', 'TcpStream::connect', 'connect_timeout'):
            self.assertNotIn(relay, web)
        live = (host / 'viewer/runtime_live.rs').read_text()
        self.assertIn('SessionSocket::Web', live)
        self.assertNotIn('WorldServiceClientConfig::from_env', live)
        self.assertNotIn('WorldServiceAgentSignerConfig::from_env', live)
        self.assertTrue((host / 'game_read_api.rs').is_file())
        client = (ROOT / 'crates/oasis7_game_client_sdk/src/game_read_api.rs').read_text()
        for server in ('TcpListener', 'tungstenite', 'serve_if_game_request', 'accept('):
            self.assertNotIn(server, client)
        self.assertFalse((ROOT / 'crates/oasis7_viewer_runtime/src/game_read_api.rs').exists())
        chain = manifest('oasis7_chain_runtime')
        self.assertNotIn('legacy-viewer-host', chain['features'])
        for table in (chain, *chain.get('target', {}).values()):
            for spec in ('dependencies', 'build-dependencies'):
                self.assertNotIn('oasis7_runtime_host', table.get(spec, {}))
        owners = workspace_ownership(ROOT)[0]
        for name in ('oasis7_chain_runtime', 'oasis7_local_server'):
            entry = ROOT / 'crates/oasis7_chain_entry/src/bin' / (name + '.rs')
            self.assertEqual(owners[name], ('oasis7_chain_entry', entry))
        local = (ROOT / 'crates/oasis7_chain_entry/src/bin/oasis7_local_server.rs').read_text()
        self.assertNotIn('--profile=viewer', local)
        self.assertNotIn('ViewerRuntimeLiveServer', local)
        executable = host / 'bin/oasis7_session_worker.rs'
        self.assertIn('oasis7_runtime_host::session_worker::run(', executable.read_text())
        self.assertEqual(workspace_ownership(ROOT)[0]['oasis7_session_worker'], ('oasis7_runtime_host', executable))

    def test_viewer_and_game_api_share_one_sdk_configuration_load(self):
        viewer = ROOT / 'crates/oasis7_runtime_host/src/session_worker'
        entry = (viewer / 'mod.rs').read_text()
        self.assertIn('mod world_service_bootstrap;', entry)
        self.assertIn('Some("--supervised")', entry)
        self.assertNotIn('Some("connect")', entry)
        self.assertIn('std::process::exit(64)', entry)
        launcher = ROOT / 'crates/oasis7_launcher_backend/src/bin/oasis7_game_launcher'
        command = (launcher / 'session_command.rs').read_text()
        self.assertIn('.arg("--supervised")', command)
        self.assertNotIn('.arg("connect")', command)
        self.assertFalse((launcher / 'gateway_command.rs').exists())
        self.assertNotIn('Some("diagnose")', entry)
        bootstrap = (viewer / 'world_service_bootstrap.rs').read_text()
        for host_type in ('oasis7_runtime_host', 'ViewerRuntimeLiveServer', 'CliOptions'):
            self.assertNotIn(host_type, bootstrap.split('#[cfg(test)]', 1)[0])
        startup = (viewer / 'application.rs').read_text() + bootstrap
        for config in ('WorldServiceClientConfig', 'WorldServiceAgentSignerConfig'):
            self.assertEqual(startup.count(config + '::from_env()'), 1)
            self.assertIn(config + '::from_env()', bootstrap)
        self.assertNotIn('oasis7_world_service::', startup)
        self.assertNotIn('RemoteWorldServiceClient', startup)
        self.assertIn('oasis7_game_client_formal::remote_world_service::', startup)
        self.assertNotIn('oasis7_game_client::', startup)
        host = manifest('oasis7_runtime_host')
        native = host['target']['cfg(not(target_arch = "wasm32"))']['dependencies']
        self.assertIn('oasis7_game_client_formal', native)
        self.assertNotIn('oasis7_game_client_formal', host['dependencies'])
        for table in (host, *host['target'].values()):
            self.assertNotIn('oasis7_game_client', table.get('dependencies', {}))
        self.assertIn('with_game_read_api(', startup)

    def test_native_viewer_value_types_and_retired_service_consumers(self):
        """Seal native Service consumers, preserve the composite historical kernel."""
        deps = manifest('oasis7_runtime_host')['dependencies']
        self.assertEqual(deps['oasis7_simulator'], {'path': '../oasis7_simulator'})
        codec = (ROOT / 'crates/oasis7_runtime_world_host/src/viewer/native_viewer_codec.rs').read_text()
        self.assertIn('use oasis7_simulator::{AgentDecisionTrace, RunnerMetrics, WorldTime};', codec)
        self.assertNotIn('oasis7::simulator::WorldTime', codec)
        for relative in (
            'crates/oasis7_chain_runtime/examples/codec_cost/native.rs',
            'crates/oasis7_runtime_host/src/lib.rs',
            'crates/oasis7_client_cli/src/bin/oasis7_pure_api_client/canonical_chat_fixture.rs',
        ):
            source = (ROOT / relative).read_text()
            self.assertNotIn('oasis7::GeoPos', source, relative)
            self.assertIn('oasis7_simulator::GeoPos' if relative.endswith('oasis7_runtime_host/src/lib.rs')
                          or relative.endswith('canonical_chat_fixture.rs') else 'GeoPos {',
                          source, relative)
        example = (ROOT / 'crates/oasis7_chain_runtime/examples/codec_cost/native.rs').read_text()
        self.assertIn('use oasis7_runtime_world_host::simulator_archive::archive::WorldEvent;', example)
        self.assertIn('use oasis7_runtime_world_host::simulator_archive::kernel_host::WorldKernel;', example)
        self.assertNotIn('oasis7::simulator', example)
        self.assertIn('use oasis7_simulator::{Agent, GeoPos, RejectReason, WorldEventKind};', example)
        # The composite old archive WorldKernel/WorldSnapshot is intentionally
        # not replaced by the non-equivalent pure Simulator kernel.
        for package in (ROOT / 'crates').iterdir():
            if not package.is_dir() or package.name == 'oasis7':
                continue
            for source_path in package.rglob('*.rs'):
                text = source_path.read_text()
                self.assertNotIn('oasis7::world_service::', text, str(source_path))

    def require_native_viewer_codec_archive_owner(self, source, manifest_data):
        """Keep the exact archive encoding on its native R2 owner without oasis7."""
        self.assertIn(
            'use crate::simulator_archive::archive::WorldEvent;',
            source,
        )
        self.assertIn(
            'use crate::simulator_archive::persist::WorldSnapshot;',
            source,
        )
        self.assertEqual(
            manifest_data['dependencies']['oasis7_runtime_world_host'],
            {'path': '../oasis7_runtime_world_host'},
        )
        self.assertNotIn('oasis7', manifest_data['dependencies'])
        self.assertNotIn('oasis7::', source)
        self.assertNotIn('use oasis7_simulator::{WorldEvent, WorldSnapshot};', source)

    def test_native_viewer_codec_archive_owner_positive_and_negative(self):
        """Exact native owner on host, wasm exclusion, and partial-migration rejection."""
        codec = (ROOT / 'crates/oasis7_runtime_world_host/src/viewer/native_viewer_codec.rs').read_text()
        native_lib = (ROOT / 'crates/oasis7_runtime_world_host/src/lib.rs').read_text()
        self.assertIn('#[cfg(not(target_arch = "wasm32"))]\npub mod viewer;', native_lib)
        host_facade = (ROOT / 'crates/oasis7_runtime_host/src/lib.rs').read_text()
        self.assertIn('#[cfg(not(target_arch = "wasm32"))]\npub mod viewer;', host_facade)
        self.assertIn('#[cfg(not(target_arch = "wasm32"))]\npub mod native_viewer_codec {', host_facade)
        self.assertIn('pub use oasis7_runtime_world_host::viewer::native_viewer_codec::*;', host_facade)
        viewer = (ROOT / 'crates/oasis7_runtime_host/src/viewer/mod.rs').read_text()
        self.assertRegex(viewer, r'pub use oasis7_runtime_world_host::viewer::\{\s*native_viewer_codec,')
        manifest_data = manifest('oasis7_runtime_host')
        self.require_native_viewer_codec_archive_owner(codec, manifest_data)
        for wrong in (
            codec.replace(
                'crate::simulator_archive::archive::WorldEvent',
                'oasis7_simulator::WorldEvent',
            ),
            codec.replace(
                'crate::simulator_archive::persist::WorldSnapshot',
                'oasis7_simulator::WorldSnapshot',
            ),
            codec.replace(
                'crate::simulator_archive::archive::WorldEvent',
                'oasis7::simulator::WorldEvent',
            ),
        ):
            with self.assertRaises(AssertionError):
                self.require_native_viewer_codec_archive_owner(wrong, manifest_data)
        inventory = json.loads((ROOT / 'scripts/ci-required-scope.json').read_text())['ordinary_fast_targets']
        native_tests = (ROOT / 'crates/oasis7_runtime_host/src/native_viewer_codec/tests.rs').read_text()
        client_tests = (ROOT / 'crates/oasis7_viewer_codec/src/client_codec.rs').read_text()
        native_cases = {'native_viewer_codec::tests::' + name
                        for name in re.findall(r'#\[test\]\s+fn (\w+)\(', native_tests)}
        client_cases = {'client_codec::tests::' + name
                        for name in re.findall(r'#\[test\]\s+fn (\w+)\(', client_tests)}
        self.assertEqual(len(native_cases), 9)
        self.assertEqual(len(client_cases), 2)
        self.assertTrue(native_cases <= set(inventory['runtime-host-lib']['cases']))
        self.assertIn('native_viewer_codec::tests::', inventory['runtime-host-lib']['case_prefixes'])
        self.assertEqual(set(inventory['viewer-codec-lib']['cases']), client_cases)
        removed = {
            **manifest_data,
            'dependencies': {
                k: v for k, v in manifest_data['dependencies'].items()
                if k != 'oasis7_runtime_world_host'
            },
        }
        with self.assertRaises(KeyError):
            self.require_native_viewer_codec_archive_owner(codec, removed)

    def test_native_runtime_host_is_registered_in_required_test_drivers(self):
        """Archive and migrated host behavior must run as the real package, not only a dependency."""
        import importlib.util
        import subprocess
        import sys
        owner = 'oasis7_runtime_host'
        cfg = json.loads((ROOT / 'scripts/ci-required-scope.json').read_text())
        self.assertIn(owner, cfg['oasis7_required_packages'])
        features = manifest(owner)['features']
        self.assertIn('test_tier_required', features)
        self.assertIn('test_tier_required', features['test_tier_full'])
        shell = (ROOT / 'scripts/ci-tests.sh').read_text()
        functions = dict(re.findall(r'^(\w+)\(\) \{\n(.*?)^\}', shell, re.M | re.S))
        for fn_name, cargo_fn, invocation in (
            ('run_oasis7_package_tests', 'run_cargo', 'run_oasis7_package_tests test_tier_required --tests'),
            ('run_oasis7_required_tier_clippy', 'run_cargo_clippy', 'run_oasis7_required_tier_clippy'),
        ):
            script = (
                'set -euo pipefail\n'
                f'ci_python="{sys.executable}"\n'
                f'driver_dir="{ROOT / "scripts"}"\n'
                'required_plan=""\n'
                f'{cargo_fn}() {{ printf "%s\\n" "$*"; }}\n'
                f'{fn_name}() {{\n{functions[fn_name]}}}\n'
                f'{invocation}\n'
            )
            result = subprocess.run(['bash', '-c', script], text=True, capture_output=True, check=True)
            lines = result.stdout.splitlines()
            self.assertEqual(len(lines), 1, fn_name)
            self.assertIn(f'-p {owner} ', lines[0], fn_name)
        spec = importlib.util.spec_from_file_location('ci_test_artifacts', ROOT / 'scripts/ci-test-artifacts.py')
        artifacts = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(artifacts)
        required = next(args for name, args, _ in artifacts.build_variants('ordinary') if name == 'required')
        required_packages = [required[index + 1] for index, value in enumerate(required) if value == '-p']
        self.assertEqual(required_packages, cfg['oasis7_required_packages'])
        self.assertIn(owner, required_packages)

    def test_provider_original_material_contract_has_portable_owner(self):
        """Portable pending-root DTOs have one owner; native service keeps the codec."""
        native = (ROOT / 'crates/oasis7_formal_protocol/src/provider_material.rs').read_text()
        service = (ROOT / 'crates/oasis7_world_service/src/provider_material.rs').read_text()
        self.assertIn('pub use oasis7_formal_protocol::provider_material::*;', service)
        self.assertNotIn('pub struct ProviderMaterialOwnerBindingV1', service)
        self.assertIn('pub struct ProviderMaterialOwnerBindingV1', native)
        self.assertIn('pub struct ProviderPendingRootsPageV1', native)
        legacy_capture = ROOT / 'crates/oasis7/src/simulator/provider_material_capture.rs'
        host_capture = ROOT / 'crates/oasis7_runtime_agent_host/src/agent_execution/provider_material_capture.rs'
        decision_capture = ROOT / 'crates/oasis7_provider_decision/src/provider_material_capture.rs'
        capture_sources = [p.read_text() for p in (legacy_capture, host_capture, decision_capture) if p.is_file()]
        self.assertTrue(capture_sources, 'provider_material_capture owner missing')
        for capture in capture_sources:
            self.assertNotIn('oasis7_world_service::provider_material', capture)
            self.assertNotIn('pub struct ProviderMaterialOwnerBindingV1', capture)
        self.assertTrue(
            any('oasis7_formal_protocol::provider_material' in capture for capture in capture_sources),
            'active provider_material_capture must consume oasis7_formal_protocol::provider_material',
        )
        store = (ROOT / 'crates/oasis7_runtime_host/src/viewer/runtime_live/provider_original_store.rs').read_text()
        codec = (ROOT / 'crates/oasis7_runtime_host/src/viewer/runtime_live/provider_original_store_codec.rs').read_text()
        self.assertIn('use oasis7_formal_protocol::provider_material::{', store)
        self.assertNotIn('use oasis7_world_service::provider_material::{', store)
        native_codec = (ROOT / 'crates/oasis7_world_service/src/provider_material_codec.rs').read_text()
        self.assertIn('use crate::provider_material::ProviderMaterialOwnerBindingV1;', native_codec)
        self.assertIn('pub fn encode_event(record: &EventRecord)', native_codec)
        self.assertIn('pub(super) use oasis7_world_service::provider_material_codec::*;', codec)

    def test_incomplete_composite_archive_host_cannot_pass_trusted_gate(self):
        """Original dependency delta cannot be unlocked by empty structs."""
        from tempfile import TemporaryDirectory
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            owner = root / 'crates/oasis7_runtime_host/src/simulator_archive'
            facade = root / 'crates/oasis7/src/simulator'
            (owner / 'kernel_host').mkdir(parents=True)
            facade.mkdir(parents=True)
            (owner / 'mod.rs').write_text(
                'pub mod archive;\npub mod kernel_host;\npub mod persist;\n')
            for path, typ in (('kernel_host.rs', 'WorldKernel'),
                              ('persist.rs', 'WorldSnapshot'),
                              ('archive.rs', 'WorldEvent')):
                (owner / path).write_text(f'pub struct {typ} {{}}\n')
            for name in ('archive_origin.rs', 'codec.rs', 'forwarding.rs', 'journal_view.rs'):
                (owner / 'kernel_host' / name).write_text('')
            for name, target in (('archive_host_facade.rs', 'archive'),
                                 ('persist_host_facade.rs', 'persist'),
                                 ('kernel_host_host_facade.rs', 'kernel_host')):
                (facade / name).write_text(
                    f'pub use oasis7_runtime_host::simulator_archive::{target}::*;\n')
            (facade / 'mod.rs').write_text(
                '#[cfg(target_arch = "wasm32")]\n'
                'pub mod archive;\npub(crate) mod persist;\nmod kernel_host;\n'
                '// archive_host_facade.rs persist_host_facade.rs kernel_host_host_facade.rs\n')
            with self.assertRaises(AssertionError):
                require_materialized_native_archive(root)

    def test_viewer_wire_telemetry_uses_native_owner_without_replacing_host_archive(self):
        """Clients preserve JSON fields; the staged old host retains native encoding."""
        cli = (ROOT / 'crates/oasis7_client_cli/src/bin/oasis7_pure_api_client.rs').read_text()
        server = (ROOT / 'crates/oasis7_runtime_host/src/viewer/viewer_server_test_support.rs').read_text()
        codec = (ROOT / 'crates/oasis7_viewer_codec/src/client_codec.rs').read_text()
        native = (ROOT / 'crates/oasis7_runtime_world_host/src/viewer/native_viewer_codec.rs').read_text()
        support = (ROOT / 'crates/oasis7_client_cli/src/bin/oasis7_pure_api_client/support.rs').read_text()
        self.assertIn('ClientViewerResponse as ViewerResponse', cli)
        self.assertIn('ViewerResponse<ClientWorldSnapshot,', codec)
        self.assertIn('latest_snapshot_value(&response)', cli)
        self.assertIn('decode_client_viewer_response as decode_viewer_response', cli)
        self.assertIn('decode_viewer_response(&raw)', cli)
        self.assertIn('oasis7_viewer_codec::is_client_agent_spoke_event(response)', support)
        self.assertIn('pub fn decode_client_viewer_response(', codec)
        for production in (cli, support, codec):
            for owner in ('oasis7_runtime::', 'oasis7_runtime_host::', 'oasis7_runtime_world_host::', 'oasis7_simulator::'):
                self.assertNotIn(owner, production)
        self.assertIn('use crate::simulator_archive::persist::WorldSnapshot;', native)
        self.assertIn('use oasis7_runtime_world_host::simulator_archive::persist::{WorldJournal, WorldSnapshot};', server)
        self.assertNotIn('oasis7_viewer_codec', manifest('oasis7_chain_runtime')['dependencies'])
        self.assertNotIn('oasis7_viewer_codec', manifest('oasis7_runtime_host')['dependencies'])
        self.assertNotIn('legacy-viewer-host', manifest('oasis7_chain_runtime')['features'])
        self.assertLessEqual(
            {'PersistError', 'RunnerMetrics', 'WorldTime'}, flat_rust_imports(server, 'oasis7_simulator'),
        )
        require_materialized_native_archive(ROOT)

    def require_viewer_archive_wire_owner(self, cli, server, test_source):
        """Accept only the intact old facade or the complete native owner transition."""
        old_cli = 'use oasis7::simulator::{WorldEvent, WorldSnapshot};'
        old_server = 'use oasis7::simulator::{RuntimePerfSnapshot, WorldEvent, WorldJournal, WorldSnapshot};'
        native_event = 'use oasis7_runtime_host::simulator_archive::archive::WorldEvent;'
        native_cli = 'use oasis7_runtime_host::simulator_archive::persist::WorldSnapshot;'
        native_server = 'use oasis7_runtime_host::simulator_archive::persist::{WorldJournal, WorldSnapshot};'
        kernel = 'use oasis7_runtime_host::simulator_archive::kernel_host::WorldKernel;'
        if old_cli in cli and old_server in server:
            self.assertNotIn(native_event, cli)
            self.assertNotIn(native_event, server)
            self.assertNotIn(native_cli, cli)
            self.assertNotIn(native_server, server)
            return
        self.assertNotIn(old_cli, cli)
        self.assertNotIn(old_server, server)
        for source in (cli, server):
            self.assertIn(native_event, source)
        self.assertIn(native_cli, cli)
        self.assertIn(native_server, server)
        self.assertTrue(
            any(
                'RuntimePerfSnapshot' in flat_rust_imports(server, owner)
                for owner in ('oasis7::simulator', 'oasis7_simulator', 'oasis7_runtime_host::simulator_archive')
            ),
            'server must import canonical RuntimePerfSnapshot owner',
        )
        self.assertNotIn('struct RuntimePerfSnapshot', server)
        self.assertIn(kernel, server)
        for module, name in (('persist', 'WorldSnapshot'), ('archive', 'WorldEvent')):
            self.assertIn(f'oasis7_runtime_host::simulator_archive::{module}::{name},', test_source)
        self.assertIn('oasis7_runtime_host::simulator_archive::kernel_host::WorldKernel::new()', test_source)

    def test_viewer_archive_transition_accepts_complete_native_owner(self):
        """The new native state must pass with actual source newlines, not escaped literals."""
        cli = (
            'use oasis7_runtime_host::simulator_archive::archive::WorldEvent;\n'
            'use oasis7_runtime_host::simulator_archive::persist::WorldSnapshot;'
        )
        server = (
            'use oasis7::simulator::RuntimePerfSnapshot;\n'
            'use oasis7_runtime_host::simulator_archive::archive::WorldEvent;\n'
            'use oasis7_runtime_host::simulator_archive::persist::{WorldJournal, WorldSnapshot};\n'
            'use oasis7_runtime_host::simulator_archive::kernel_host::WorldKernel;'
        )
        test_source = (
            'TypeId::of::<oasis7_runtime_host::simulator_archive::persist::WorldSnapshot>(),\n'
            '        TypeId::of::<oasis7::simulator::WorldSnapshot>(),\n'
            'TypeId::of::<oasis7_runtime_host::simulator_archive::archive::WorldEvent>(),\n'
            '        TypeId::of::<oasis7::simulator::WorldEvent>(),\n'
            'oasis7_runtime_host::simulator_archive::persist::WorldSnapshot,\n'
            'oasis7_runtime_host::simulator_archive::archive::WorldEvent,\n'
            'oasis7_runtime_host::simulator_archive::kernel_host::WorldKernel::new()'
        )
        self.require_viewer_archive_wire_owner(cli, server, test_source)
        grouped = server.replace(
            'use oasis7::simulator::RuntimePerfSnapshot;',
            'use oasis7_simulator::{\n    PersistError, RuntimePerfSnapshot, WorldTime,\n};',
        )
        self.require_viewer_archive_wire_owner(cli, grouped, test_source)
        for invalid in ('RuntimePerfSnapshot as Alias', 'ProviderSnapshot'):
            with self.subTest(invalid=invalid), self.assertRaisesRegex(AssertionError, 'canonical RuntimePerfSnapshot'):
                self.require_viewer_archive_wire_owner(cli, grouped.replace('RuntimePerfSnapshot', invalid), test_source)

    def test_viewer_archive_transition_rejects_partial_or_wrong_owner(self):
        cli = 'use oasis7::simulator::{WorldEvent, WorldSnapshot};'
        server = 'use oasis7::simulator::{RuntimePerfSnapshot, WorldEvent, WorldJournal, WorldSnapshot};'
        self.require_viewer_archive_wire_owner(cli, server, '')
        with self.assertRaises(AssertionError):
            self.require_viewer_archive_wire_owner(cli, '', '')
        with self.assertRaises(AssertionError):
            self.require_viewer_archive_wire_owner(
                cli.replace('oasis7::simulator', 'oasis7_simulator'),
                server.replace('oasis7::simulator', 'oasis7_simulator'),
                '',
            )
        with self.assertRaises(AssertionError):
            self.require_viewer_archive_wire_owner(
                'use oasis7_runtime_host::simulator_archive::archive::WorldEvent;',
                server, '',
            )

    def test_chain_composite_mirror_recovery_uses_native_l4_owner(self):
        """Shipping Chain mirror/legacy restore/BFT and original QA share one archive-bearing L4 type."""
        owner = ROOT / 'crates/oasis7_runtime_world_host/src/simulator_archive'
        self.assertIn('pub mod kernel_host;', (owner / 'mod.rs').read_text())
        self.assertIn('pub mod persist;', (owner / 'mod.rs').read_text())
        cr_root = ROOT / 'crates/oasis7_chain_runtime/src/host'
        hh_root = ROOT / 'crates/oasis7_chain_http_host/src/host'
        eb_root = ROOT / 'crates/oasis7_chain_execution_bridge/src/host'
        paths = (
            (eb_root, 'execution_bridge/driver.rs'),
            (eb_root, 'execution_bridge/driver_bft.rs'),
            (eb_root, 'execution_bridge/driver_bft_v2.rs'),
            (eb_root, 'execution_bridge/driver_startup_recovery.rs'),
            (eb_root, 'execution_bridge/tests/simulator_driver.rs'),
            (eb_root, 'execution_bridge/tests/driver.rs'),
            (hh_root, 'status_payload_world_resource.rs'),
            (cr_root, 'execution_bridge/tests/qa_conformance/viewer_process.rs'),
        )
        for base_dir, path in paths:
            source = (base_dir / path).read_text()
            if path != 'execution_bridge/tests/simulator_driver.rs':
                self.assertNotIn('oasis7::simulator::WorldKernel', source, path)
                self.assertNotIn('oasis7::simulator::WorldSnapshot', source, path)
            self.assertNotIn('oasis7::simulator::WorldJournal', source, path)
        source = (eb_root / 'execution_bridge/tests/simulator_driver.rs').read_text()
        self.assertIn('fn chain_native_composite_archive_has_one_type_identity_and_original_json_wire()', source)
        mirror = (ROOT / 'crates/oasis7_chain_live_services/src/execution_persistence/simulator_mirror.rs').read_text()
        self.assertNotIn('oasis7::simulator::WorldKernel', mirror)
        self.assertNotIn('oasis7::simulator::WorldSnapshot', mirror)
        self.assertNotIn('oasis7::simulator::WorldJournal', mirror)
        self.assertIn('use oasis7_runtime_world_host::simulator_archive::kernel_host::WorldKernel;', mirror)

    def test_agent_memory_original_store_and_real_llm_consumers_share_native_l2_owner(self):
        """No legacy memory algorithm, shadow representation or host-owned duplicate."""
        native = (ROOT / 'crates/oasis7_simulator/src/agent_memory.rs').read_text()
        tests = (ROOT / 'crates/oasis7_simulator/src/agent_memory_tests.rs').read_text()
        self.assertIn('pub struct AgentMemory', native)
        self.assertIn('pub struct ShortTermMemory', native)
        self.assertIn('pub struct LongTermMemory', native)
        legacy_path = ROOT / 'crates/oasis7/src/simulator/memory.rs'
        if legacy_path.is_file():
            legacy = legacy_path.read_text()
            self.assertIn('pub use oasis7_simulator::{', legacy)
            self.assertNotIn('pub struct AgentMemory', legacy)
        legacy_llm = ROOT / 'crates/oasis7/src/simulator/llm_agent.rs'
        native_llm = ROOT / 'crates/oasis7_runtime_agent_host/src/agent_execution/llm_agent.rs'
        llm_sources = [p.read_text() for p in (legacy_llm, native_llm) if p.is_file()]
        self.assertTrue(llm_sources, 'LlmAgentBehavior owner missing')
        for source in llm_sources:
            self.assertNotIn('pub struct AgentMemory', source)
            if 'pub struct LlmAgentBehavior' in source:
                self.assertIn('use oasis7_simulator::{AgentMemory', source)
        if legacy_llm.is_file() and 'pub struct LlmAgentBehavior' not in legacy_llm.read_text():
            self.assertIn('oasis7_runtime_host::', legacy_llm.read_text())
        legacy_selector = ROOT / 'crates/oasis7/src/simulator/llm_agent/memory_selector.rs'
        native_selector = ROOT / 'crates/oasis7_simulator/src/agent_memory_selector.rs'
        selector_sources = [p.read_text() for p in (legacy_selector, native_selector) if p.is_file()]
        self.assertTrue(selector_sources, 'memory_selector owner missing')
        for source in selector_sources:
            self.assertNotIn('pub struct AgentMemory', source)
        if legacy_selector.is_file() and 'fn collect_short_term_candidates(' in legacy_selector.read_text():
            self.assertIn(
                'use oasis7_simulator::{AgentMemory, LongTermMemoryEntry, MemoryEntry, MemoryEntryKind};',
                legacy_selector.read_text(),
            )
        else:
            self.assertTrue(native_selector.is_file())
            self.assertIn('AgentMemory', native_selector.read_text())
            if legacy_selector.is_file():
                self.assertIn('oasis7_simulator::agent_memory_selector', legacy_selector.read_text())
        self.assertIn('fn long_term_memory_export_restore_roundtrip_preserves_entries_and_next_id()', tests)
        self.assertIn('fn agent_memory_restores_long_term_entries()', tests)

    def test_chain_native_world_service_keeps_actual_gameplay_host_seam(self):
        """Fail closed for both accepted two-argument host seams during native migration.

        A trusted policy may migrate its producer before the consumers; neither
        the old nor native adapter may accidentally select the generic
        three-argument Service interface. Both real Chain consumers must use
        *one identical* adapter owner with matching executable evidence.
        """
        cr_root = ROOT / 'crates/oasis7_chain_http_host/src/host'
        eb_root = ROOT / 'crates/oasis7_chain_execution_bridge/src/host'
        legacy_import = 'use oasis7::world_service::gameplay;'
        native_import = 'use oasis7_runtime_world_host::gameplay_service as gameplay;'
        accepted_owners = set()
        for base_dir, relative in (
            (cr_root, 'world_service_api.rs'),
            (eb_root, 'execution_bridge/world_service_execution.rs'),
        ):
            source = (base_dir / relative).read_text()
            self.assertIn('use oasis7_world_service::*;', source, relative)
            self.assertNotIn('use oasis7::world_service::*;', source, relative)
            self.assertNotIn('use oasis7_world_service::gameplay;', source, relative)
            self.assertIn('gameplay::authenticated_action', source, relative)
            legacy = legacy_import in source
            native = native_import in source
            self.assertNotEqual(legacy, native, relative)
            accepted_owners.add('legacy' if legacy else 'native')
        self.assertEqual(len(accepted_owners), 1, 'two Chain callers chose different gameplay owners')

        old_bridge_path = ROOT / 'crates/oasis7/src/world_service/gameplay.rs'
        if 'legacy' in accepted_owners:
            self.assertTrue(old_bridge_path.is_file(), old_bridge_path)
            old_bridge = old_bridge_path.read_text()
            self.assertIn('pub fn authenticated_action(', old_bridge)
            self.assertIn('pub fn authenticated_action_with_origin(', old_bridge)
            self.assertIn(
                'oasis7_runtime_host::gameplay_actions::build_runtime_action_from_gameplay_request',
                old_bridge,
            )
        else:
            native_path = ROOT / 'crates/oasis7_runtime_world_host/src/gameplay_service.rs'
            self.assertTrue(native_path.is_file())
            native_owner = native_path.read_text()
            if old_bridge_path.is_file():
                old_bridge = old_bridge_path.read_text()
                self.assertIn('pub use oasis7_runtime_host::gameplay_service::*;', old_bridge)
                self.assertNotIn('pub fn authenticated_action(', old_bridge)
            self.assertIn('pub fn authenticated_action(', native_owner)
            self.assertIn('pub fn authenticated_action_with_origin(', native_owner)
            self.assertIn(
                'oasis7_world_service::gameplay::authenticated_action(',
                native_owner,
            )
            self.assertIn(
                'oasis7_world_service::gameplay::authenticated_action_with_origin(',
                native_owner,
            )
            self.assertIn(
                'crate::gameplay_actions::build_runtime_action_from_gameplay_request',
                native_owner,
            )
            self.assertNotIn('oasis7::', native_owner)
            self.assertNotIn('oasis7', manifest('oasis7_runtime_host')['dependencies'])
            nonce = (
                ROOT / 'crates/oasis7_chain_runtime/src/host'
                / 'execution_bridge/tests/qa_conformance/legacy_nonce.rs'
            ).read_text()
            self.assertIn(
                'oasis7_runtime_world_host::gameplay_service::authenticated_action',
                nonce,
            )

    def test_provider_tools_and_viewer_use_native_runtime_owner(self):
        """Reject old umbrella Runtime imports while preserving host Simulator seams."""
        native = manifest('oasis7_provider_tools')['dependencies']['oasis7_runtime']
        viewer = manifest('oasis7_chain_runtime')['dependencies']['oasis7_runtime']
        self.assertEqual(viewer, {'path': '../oasis7_runtime', 'default-features': False})
        self.assertEqual(native, {'path': '../oasis7_runtime', 'default-features': False})
        for relative in (
            'crates/oasis7_provider_tools/src/bin/oasis7_llm_agent_demo/runtime_bridge.rs',
            'crates/oasis7_provider_tools/src/bin/oasis7_llm_agent_demo/tests.rs',
            'crates/oasis7_runtime_host/src/session_worker/application.rs',
        ):
            source = (ROOT / relative).read_text()
            self.assertNotIn('oasis7::runtime::', source, relative)
            self.assertIn('oasis7_runtime::', source, relative)

    def test_chain_client_native_service_runtime_owner_contracts(self):
        """Keep the real Gameplay/Starter/Chat consumer paths on their canonical owners."""
        chain = ROOT / 'crates/oasis7_chain_http_host/src/host'
        client = ROOT / 'crates/oasis7_client_cli/src/bin/oasis7_pure_api_client'
        for full_p in (ROOT / 'crates/oasis7_chain_live_services/src/host/gameplay_submit_api.rs', chain / 'execution_bridge/tests/world_service.rs'):
            relative = str(full_p.relative_to(ROOT))
            source = full_p.read_text()
            self.assertNotIn('oasis7::world_service::', source, relative)
            self.assertIn('oasis7_world_service::', source, relative)
        for relative in ('preview_world_init.rs', 'execution_bridge/tests/participant_ordinary_starter.rs'):
            source = (chain / relative).read_text()
            self.assertNotIn('oasis7::runtime_host::ordinary_starter::', source, relative)
            self.assertIn('oasis7_world_service::ordinary_starter::', source, relative)
        gameplay_test = (chain / 'execution_bridge/tests/world_service.rs').read_text()
        self.assertIn('use oasis7_runtime_world_host::gameplay_service as gameplay;', gameplay_test)
        self.assertNotIn('use oasis7_world_service::gameplay;', gameplay_test)
        self.assertIn('gameplay::authenticated_action_with_origin(&world,', gameplay_test)
        for relative in ('canonical_chat_fixture.rs',):
            source = (client / relative).read_text()
            self.assertNotIn('oasis7::runtime::', source, relative)
            self.assertIn('oasis7_runtime::', source, relative)
        cli = manifest('oasis7_client_cli')
        cli_unix_dev = cli['target']['cfg(unix)']['dev-dependencies']
        for server_dep in ('oasis7_runtime', 'oasis7_runtime_kernel', 'oasis7_runtime_paged_plan', 'oasis7_runtime_paged_domain_steps', 'oasis7_world_service', 'oasis7_simulator', 'oasis7_runtime_agent_host', 'oasis7_runtime_host', 'oasis7_runtime_world_host'):
            self.assertNotIn(server_dep, cli.get('dev-dependencies', {}))
        # Unix-only server-fixture dev edges retain direct dependencies without redundant feature requests.
        self.assertEqual(
            cli_unix_dev['oasis7_runtime'],
            {'path': '../oasis7_runtime', 'default-features': False},
        )
        self.assertEqual(
            cli_unix_dev['oasis7_world_service'],
            {'path': '../oasis7_world_service', 'default-features': False,
             'features': ['wasmtime']},
        )
        ops = manifest('oasis7_ops_tools')
        self.assertIn('oasis7_simulator/test_tier_required', ops['features']['test_tier_required'])
        self.assertNotIn('oasis7_world_service/test_tier_required', ops['features']['test_tier_required'])
        self.assertIn('oasis7_world_service/test_tier_full', ops['features']['test_tier_full'])
        self.assertIn('oasis7_world_service/wasmtime', ops['features']['wasmtime'])
        for spec in (cli, *cli.get('target', {}).values()):
            for kind in ('dependencies', 'build-dependencies'):
                resolved = {
                    dep.get('package', name) if isinstance(dep, dict) else name
                    for name, dep in spec.get(kind, {}).items()
                }
                self.assertTrue({'oasis7_runtime', 'oasis7_simulator', 'oasis7_runtime_agent_host', 'oasis7_runtime_host', 'oasis7_runtime_world_host'}.isdisjoint(resolved), kind)
        self.assertEqual(cli_unix_dev['oasis7_simulator'], {'path': '../oasis7_simulator'})
        self.assertEqual(cli_unix_dev['oasis7_runtime_world_host'], {'path': '../oasis7_runtime_world_host'})
        self.assertNotIn('oasis7_legacy_viewer_host', cli_unix_dev)
        features = cli['features']
        chain = manifest('oasis7_chain_runtime')
        host = manifest('oasis7_runtime_host')
        native = chain['features']
        native_target = 'cfg(not(target_arch = "wasm32"))'
        # Both normal edges resolve the same Runtime package on native targets.
        runtime_edge = {'path': '../oasis7_runtime', 'default-features': False}
        self.assertEqual(chain['dependencies']['oasis7_runtime'], runtime_edge)
        self.assertEqual(host['target'][native_target]['dependencies']['oasis7_runtime'], runtime_edge)
        self.assertEqual(chain['target'][native_target]['dependencies']['oasis7_runtime_world_host'],
                         {'path': '../oasis7_runtime_world_host'})
        self.assertNotIn('oasis7_runtime_host', chain['target'][native_target]['dependencies'])
        self.assertNotIn('oasis7_runtime_host', chain['dev-dependencies'])
        self.assertNotIn('oasis7_runtime_host', chain['target'][native_target]['dev-dependencies'])
        self.assertNotIn('test_tier_required', features)
        self.assertNotIn('oasis7_chain_runtime', cli['dev-dependencies'])
        self.assertNotIn('oasis7_runtime_host', cli_unix_dev)
        service = manifest('oasis7_world_service')
        runtime = manifest('oasis7_runtime')
        self.assertEqual(chain['dependencies']['oasis7_world_service'],
                         {'path': '../oasis7_world_service', 'default-features': False})
        self.assertEqual(service['dependencies']['oasis7_runtime'], runtime_edge)
        self.assertNotIn('wasmtime', features)
        self.assertEqual(features['test_tier_full'], [])
        for owner, kind in ((chain, 'dev-dependencies'), (host, 'dependencies')):
            self.assertEqual(owner['target'][native_target][kind]['oasis7_world_service'],
                             {'path': '../oasis7_world_service', 'default-features': False})
            self.assertNotIn('oasis7_world_service/test_tier_required',
                             owner['features']['test_tier_required'])
        self.assertNotIn('oasis7_world_service', host['dependencies'])
        self.assertNotIn('oasis7_world_service', host['target'][native_target]['dev-dependencies'])
        self.assertIn('oasis7_runtime/test-support', host['features']['test_tier_required'])
        self.assertNotIn('test_tier_required', service['features'])
        for feature in ('wasmtime', 'test_tier_required', 'test_tier_full'):
            if feature != 'test_tier_required':
                self.assertIn(f'oasis7_world_service/{feature}', native[feature])
                self.assertIn(f'oasis7_runtime/{feature}', service['features'][feature])
            self.assertNotIn(f'oasis7_runtime/{feature}', native[feature])
            if feature != 'wasmtime':
                self.assertIn(f'oasis7_simulator/{feature}', native[feature])
                self.assertNotIn(f'oasis7_runtime_host/{feature}', native[feature])
            self.assertNotIn(f'oasis7_runtime/{feature}', features.get(feature, []))
        chain_native = chain['target'][native_target]['dependencies']
        self.assertEqual(chain_native['oasis7_wasm_executor'],
                         {'version': '0.1.0', 'path': '../oasis7_wasm_executor', 'default-features': False})
        self.assertEqual(runtime['target'][native_target]['dependencies']['oasis7_wasm_executor'],
                         {'path': '../oasis7_wasm_executor', 'default-features': False})
        self.assertIn('oasis7_wasm_executor/wasmtime', runtime['features']['wasmtime'])
        self.assertNotIn('oasis7_wasm_executor/wasmtime', native['wasmtime'])
        node = manifest('oasis7_node')
        self.assertEqual(chain_native['oasis7_node'],
                         {'version': '0.1.0', 'path': '../oasis7_node', 'default-features': False})
        self.assertEqual(chain_native['oasis7_net'],
                         {'version': '0.1.0', 'path': '../oasis7_net', 'default-features': False, 'optional': True})
        self.assertEqual(node['dependencies']['oasis7_net'],
                         {'version': '0.1.0', 'path': '../oasis7_net', 'default-features': False})
        self.assertIn('dep:oasis7_net', native['node-libp2p'])
        self.assertIn('oasis7_node/libp2p', native['node-libp2p'])
        self.assertIn('oasis7_net/libp2p', node['features']['libp2p'])
        self.assertNotIn('oasis7_net/libp2p', native['node-libp2p'])
        for alias in ('runtime_wasmtime', 'runtime_test_tier_required', 'runtime_test_tier_full'):
            self.assertNotIn(alias, host['features'])
            self.assertFalse(any(f'oasis7_runtime_host/{alias}' in values for values in native.values()))
        self.assertIn('test_tier_required', native['test_tier_full'])

    def test_native_composite_archive_original_wasm_and_replay_witnesses(self):
        """The real extracted L4 owner must retain original wasm and replay witnesses."""
        archive = ROOT / 'crates/oasis7_runtime_world_host/src/simulator_archive'
        original = ROOT / 'crates/oasis7/src/simulator'
        archive_text = (archive / 'archive.rs').read_text()
        self.assertTrue(
            'pub struct WorldEvent {' in archive_text
            or 'pub type WorldEvent = CompositeWorldEvent<RuntimeWorldEvent>;' in archive_text,
        )
        self.assertIn('pub struct WorldSnapshot {', (archive / 'persist.rs').read_text())
        if (original / 'persist.rs').exists():
            self.assertIn('pub struct WorldSnapshot {', (original / 'persist.rs').read_text())
        self.assertIn('pub struct WorldKernel {', (archive / 'kernel_host.rs').read_text())
        source = (archive / 'tests.rs').read_text()
        self.assertIn('original_composite_snapshot_extensions_survive_exact_native_split_rejoin', source)
        self.assertIn('native_composite_event_roundtrip_keeps_rejection_and_host_field', source)
        self.assertIn('snapshot_split_rejoin_preserves_nonempty_host_extensions_and_exact_codecs', source)
        self.assertIn('restored_snapshot_keeps_external_cut_exactly_through_no_journal_mutations', source)
        deps = manifest('oasis7_runtime_host')['dependencies']
        self.assertEqual(deps['oasis7_agent_harness'],
                         {'path': '../oasis7_agent_harness', 'default-features': False})
        self.assertEqual(deps['serde'], {'version': '1', 'features': ['derive']})
        self.assertEqual(deps['serde_json'], '1')

    def test_core_is_library_and_original_executable_names_survive_once(self):
        if (ROOT / 'crates/oasis7/Cargo.toml').is_file():
            core = manifest('oasis7')
            self.assertIs(core['package']['autobins'], False)
            self.assertFalse(core.get('bin', []))
            self.assertFalse(list((ROOT / 'crates/oasis7/src/bin').glob('**/*.rs')))
        actual, packages = workspace_ownership(ROOT)
        self.assertNotIn('oasis7_legacy_viewer_host', packages)
        self.assertNotIn('oasis7_viewer_live', actual)
        self.assertNotIn('oasis7_service_gateway', actual)
        self.assertTrue(ORIGINAL_EXECUTABLE_NAMES.issubset(actual),
                        ORIGINAL_EXECUTABLE_NAMES - actual.keys())

    def test_newapi_service_has_no_transitive_world_dependency(self):
        self.assertFalse((ROOT / 'crates/oasis7_newapi_bridge_service').exists())

    def test_light_tool_and_provider_normal_build_dependency_boundaries(self):
        for root, forbidden in (
            ('oasis7_protocol_tools', {'oasis7', 'oasis7_runtime', 'oasis7_node', 'oasis7_node_network', 'oasis7_node_replication', 'oasis7_node_types', 'oasis7_wasm_executor', 'wasmtime'}),
            ('oasis7_simulator', {'oasis7', 'oasis7_ops_tools', 'oasis7_runtime', 'wasmtime'}),
            ('oasis7_model_provider', {'oasis7_agent_harness', 'oasis7_game_client', 'oasis7_game_client_dev_test', 'oasis7_game_client_sdk', 'oasis7_game_client_identity', 'oasis7_game_client_formal', 'oasis7_game_client_formal_verifier', 'oasis7_client_api', 'oasis7'}),
            ('oasis7_agent_api', {'oasis7_agent_harness', 'oasis7_game_client', 'oasis7_game_client_dev_test', 'oasis7_game_client_sdk', 'oasis7_game_client_identity', 'oasis7_game_client_formal', 'oasis7_game_client_formal_verifier', 'oasis7_model_provider', 'oasis7'}),
        ):
            pending, visited = [root], set()
            while pending:
                package = pending.pop()
                if package in visited:
                    continue
                visited.add(package)
                data = manifest(package)
                tables = [data.get(kind, {}) for kind in ('dependencies', 'build-dependencies')]
                for target in data.get('target', {}).values():
                    tables.extend(target.get(kind, {}) for kind in ('dependencies', 'build-dependencies'))
                for table in tables:
                    self.assertTrue(forbidden.isdisjoint(table), (root, package, forbidden.intersection(table)))
                    for name, dependency in table.items():
                        if isinstance(dependency, dict) and 'path' in dependency:
                            pending.append(dependency.get('package', name))
        tools = manifest('oasis7_protocol_tools')
        self.assertEqual(tools['features'].get('default', []), [])
        self.assertNotIn('oasis7', tools['dev-dependencies'])
        if 'oasis7_runtime' in tools['dev-dependencies']:
            self.assertEqual(tools['dev-dependencies']['oasis7_runtime'], {
                'path': '../oasis7_runtime',
                'default-features': False,
            })
        self.assertEqual(tools['dev-dependencies']['oasis7_world_service'], {
            'path': '../oasis7_world_service',
            'default-features': False,
        })

    def test_client_production_does_not_enable_world_execution_features(self):
        data = manifest('oasis7_client_cli')
        self.assertEqual(data['features'].get('default', []), [])
        if 'oasis7' in data['dependencies']:
            self.assertIs(data['dependencies']['oasis7']['default-features'], False)
            self.assertFalse(data['dependencies']['oasis7'].get('features', []))
        self.assertNotIn('oasis7_runtime', data['dependencies'])
        codec = data['dependencies']['oasis7_viewer_codec']
        self.assertFalse(codec.get('features', []))
        codec_manifest = manifest('oasis7_viewer_codec')
        codec_features = codec_manifest.get('features', {})
        self.assertEqual(codec_features.get('default', []), [])
        self.assertEqual(codec_features.get('test_tier_required', []), [])
        self.assertNotIn('legacy-server', codec_features)
        self.assertFalse(any(name.startswith('native_') for name in codec_features))
        backend = {'oasis7_runtime', 'oasis7_provider_decision', 'oasis7_runtime_agent_host', 'oasis7_runtime_host', 'oasis7_runtime_world_host', 'oasis7_simulator',
                   'oasis7_chain_runtime', 'oasis7_world_state', 'oasis7_world_state_control', 'oasis7_world_state_effects', 'oasis7_world_state_owned_graph', 'oasis7_world_state_records', 'oasis7_world_incremental', 'oasis7_world_incremental_core', 'oasis7_world_incremental_domains', 'oasis7_world_incremental_runtime', 'oasis7_world_service', 'oasis7_world_service_orthogonal_blob',
                   'oasis7_world_gameplay_projection', 'oasis7_world_projection', 'oasis7_node', 'oasis7_node_network', 'oasis7_node_replication', 'oasis7_node_types', 'oasis7_net_core', 'oasis7_distfs', 'oasis7_distfs_feedback', 'oasis7_distfs_formal_storage', 'oasis7_distfs_incremental', 'oasis7_distfs_replicated', 'oasis7_consensus', 'oasis7_consensus_membership', 'oasis7_consensus_tendermint', 'oasis7_protected_bft'}
        for spec in [codec_manifest, *codec_manifest.get('target', {}).values()]:
            for section in ('dependencies', 'build-dependencies', 'dev-dependencies'):
                self.assertTrue(backend.isdisjoint(spec.get(section, {})), section)
        self.assertEqual(codec.get('default-features'), False)
        self.assertEqual(manifest('oasis7_runtime_host')['features'].get('default', []), [])

    def test_storage_and_protocol_consumers_have_direct_owners(self):
        for package in ('oasis7_consensus', 'oasis7_wasm_materializer'):
            data = manifest(package)
            dependencies = dict(data.get('dependencies', {}))
            for target in data.get('target', {}).values():
                dependencies.update(target.get('dependencies', {}))
            self.assertIn('oasis7_cas', dependencies)
            self.assertNotIn('oasis7_distfs', dependencies)
        for formal_pkg in ('oasis7_formal_protocol', 'oasis7_formal_execution', 'oasis7_formal_incremental', 'oasis7_formal_bft'):
            dependencies = manifest(formal_pkg)['dependencies']
            self.assertTrue({'oasis7_distfs', 'oasis7_cas', 'zstd'}.isdisjoint(dependencies))

    def test_signer_protocol_and_client_storage_are_independent_foundations(self):
        for root, forbidden in (
            ('oasis7_signer_protocol', {'oasis7_local_signer', 'oasis7_context', 'oasis7_secure_envelope', 'libc', 'nix', 'argon2', 'chacha20poly1305'}),
            ('oasis7_client_storage', {'oasis7_game_client', 'oasis7_game_client_dev_test', 'oasis7_game_client_sdk', 'oasis7_game_client_identity', 'oasis7_game_client_formal', 'oasis7_game_client_formal_verifier', 'oasis7', 'oasis7_distfs', 'oasis7_model_provider', 'reqwest'}),
        ):
            pending, visited = [root], set()
            while pending:
                package = pending.pop()
                if package in visited:
                    continue
                visited.add(package)
                data = manifest(package)
                tables = [data.get('dependencies', {})]
                tables += [target.get('dependencies', {}) for target in data.get('target', {}).values()]
                for table in tables:
                    self.assertTrue(forbidden.isdisjoint(table), (root, package))
                    for name, dependency in table.items():
                        if isinstance(dependency, dict) and 'path' in dependency:
                            pending.append(dependency.get('package', name))

    def test_client_proof_library_has_no_normal_world_or_node_dependency(self):
        pending, visited = ['oasis7_game_client'], set()
        while pending:
            package = pending.pop()
            if package in visited:
                continue
            visited.add(package)
            data = manifest(package)
            tables = [data.get('dependencies', {})]
            tables += [target.get('dependencies', {}) for target in data.get('target', {}).values()]
            for table in tables:
                for name, dependency in table.items():
                    if isinstance(dependency, dict) and 'path' in dependency:
                        pending.append(dependency.get('package', name))
        self.assertTrue({'oasis7', 'oasis7_node', 'oasis7_node_network', 'oasis7_node_replication', 'oasis7_node_types', 'oasis7_wasm_executor', 'oasis7_distfs', 'oasis7_cas'}.isdisjoint(visited))

    def test_service_correlation_payload_owner_is_native_and_legacy_source_is_retired(self):
        """Regression ratchet: canonical Service encoding must not move back into the umbrella."""
        old = ROOT / 'crates/oasis7/src/world_service/correlation.rs'
        current = ROOT / 'crates/oasis7_world_service/src/correlation.rs'
        self.assertFalse(old.exists(), old)
        source = current.read_text()
        for symbol in ('pub fn encode_consensus_intent(', 'pub fn encode_cleanup_consensus_v2('):
            self.assertIn(symbol, source)
        self.assertIn('crate::consensus_action_payload::*', source)
        legacy_mod = ROOT / 'crates/oasis7/src/world_service/mod.rs'
        if legacy_mod.is_file():
            self.assertNotIn('pub mod correlation;', legacy_mod.read_text())
        for package in ('oasis7_chain_runtime', 'oasis7_viewer_runtime'):
            for rust in (ROOT / 'crates' / package / 'src').rglob('*.rs'):
                self.assertNotIn('oasis7::world_service::correlation::', rust.read_text(), str(rust))

    def check_runtime_host_dependency_boundaries(self, load_manifest):
        """Enforce architectural invariants on oasis7_runtime_host without brittle exact-set snapshots."""
        required_core_edges = {
            'oasis7_runtime', 'oasis7_world_service', 'oasis7_formal_protocol', 'oasis7_agent_api',
            'oasis7_agent_harness', 'oasis7_client_api', 'oasis7_proto', 'oasis7_simulator',
            'oasis7_wasm_abi', 'serde', 'serde_json',
        }
        forbidden_transitive = {
            'oasis7',
            'oasis7_node', 'oasis7_node_network', 'oasis7_node_replication', 'oasis7_node_types', 'oasis7_net', 'oasis7_net_core', 'oasis7_distfs', 'oasis7_distfs_feedback', 'oasis7_distfs_formal_storage', 'oasis7_distfs_incremental', 'oasis7_distfs_replicated', 'libp2p',
            'oasis7_chain_runtime', 'oasis7_viewer_runtime', 'oasis7_viewer', 'oasis7_viewer_codec',
            'oasis7_launcher_backend', 'oasis7_client_launcher', 'oasis7_launcher_ui',
            'oasis7_client_cli', 'oasis7_client_dev_test_tools', 'oasis7_ops_tools', 'oasis7_protocol_tools', 'oasis7_provider_tools',
            'oasis7_newapi_bridge_service', 'oasis7_custody_worker', 'oasis7_dev_test_worker',
            'pixel_world_bridge',
        }
        forbidden_direct = forbidden_transitive | {'wasmtime'}

        host_path = ROOT / 'crates/oasis7_runtime_host/Cargo.toml'
        host_spec = load_manifest(host_path)
        host_deps = host_spec.get('dependencies', {})
        # Preserve the accepted URL-policy admission contract after replacing
        # the brittle dependency snapshot with architectural invariants.
        if 'url' in host_deps or 'oasis7_provider_decision' in host_deps:
            policy_path = ROOT / 'crates/oasis7_provider_decision/src/provider_transport_url.rs'
            decision_lib = (ROOT / 'crates/oasis7_provider_decision/src/lib.rs').read_text()
            host_source = (ROOT / 'crates/oasis7_runtime_host/src/lib.rs').read_text()
            self.assertIn('pub mod provider_transport_url;', decision_lib)
            self.assertNotIn('pub use oasis7_provider_decision::provider_transport_url;', host_source)
            self.assertTrue(policy_path.is_file(), 'native provider URL owner missing')
            policy_source = policy_path.read_text()
            for required in (
                'pub fn validate_provider_http_base_url(',
                'url::Url;',
                'fn is_public_remote_https_host(',
                'loopback_accepts_only_http_and_explicit_loopback_hosts',
                'remote_requires_https_and_rejects_local_private_or_linklocal_hosts',
                'unknown_transport_and_url_syntax_fail_closed',
            ):
                self.assertIn(required, policy_source)
        host_non_wasm_deps = (
            host_spec.get('target', {})
            .get('cfg(not(target_arch = "wasm32"))', {})
            .get('dependencies', {})
        )
        effective_host_deps = {**host_deps, **host_non_wasm_deps}
        self.assertTrue(
            required_core_edges.issubset(effective_host_deps),
            f'missing core RuntimeHost dependencies: {sorted(required_core_edges - set(effective_host_deps))}',
        )
        for core_pkg in ('oasis7_runtime', 'oasis7_world_service'):
            for table in (host_deps, host_non_wasm_deps):
                if core_pkg in table:
                    edge = table[core_pkg]
                    self.assertIsInstance(edge, dict, core_pkg)
                    self.assertIs(edge.get('default-features'), False, core_pkg)
                    self.assertNotIn('wasmtime', edge.get('features', ()), core_pkg)

        # The supervised session uses only the bounded page store in production.
        # Full storage recovery and client codec conformance are test-only.
        native_tests = host_spec['target']['cfg(not(target_arch = "wasm32"))'].get('dev-dependencies', {})

        def checked_names(table):
            exceptions = {}
            if table is host_non_wasm_deps:
                exceptions = {'oasis7_distfs_incremental': {'path': '../oasis7_distfs_incremental'}}
            elif table is native_tests:
                exceptions = {'oasis7_distfs': {'path': '../oasis7_distfs'}}
            elif table is host_spec.get('dev-dependencies'):
                exceptions = {'oasis7_viewer_codec': {'path': '../oasis7_viewer_codec', 'default-features': False}}
            resolved = set()
            for name, dep in table.items():
                if name in exceptions and dep == exceptions[name]:
                    continue
                resolved.add(name)
                if isinstance(dep, dict):
                    resolved.add(dep.get('package', name))
            return resolved

        direct_tables = [host_spec.get(k, {}) for k in ('dependencies', 'build-dependencies', 'dev-dependencies')]
        for target in host_spec.get('target', {}).values():
            direct_tables.extend(target.get(k, {}) for k in ('dependencies', 'build-dependencies', 'dev-dependencies'))
        for table in direct_tables:
            resolved = checked_names(table)
            self.assertTrue(
                forbidden_direct.isdisjoint(resolved),
                f'forbidden direct RuntimeHost dependency: {sorted(forbidden_direct & resolved)}',
            )

        pending, visited = [('oasis7_runtime_host', host_path)], set()
        while pending:
            package, manifest_path = pending.pop()
            if (manifest_path, package) in visited:
                continue
            visited.add((manifest_path, package))
            spec = host_spec if manifest_path == host_path else load_manifest(manifest_path)
            self.assertEqual(spec['package']['name'], package, str(manifest_path))
            tables = [spec.get(k, {}) for k in ('dependencies', 'build-dependencies')]
            for target in spec.get('target', {}).values():
                tables.extend(target.get(k, {}) for k in ('dependencies', 'build-dependencies'))
            for table in tables:
                resolved = checked_names(table)
                self.assertTrue(
                    forbidden_transitive.isdisjoint(resolved),
                    (package, sorted(forbidden_transitive & resolved)),
                )
                for name, dep in table.items():
                    if isinstance(dep, dict) and 'path' in dep:
                        dependency_path = (manifest_path.parent / dep['path'] / 'Cargo.toml').resolve()
                        self.assertTrue(dependency_path.is_relative_to(ROOT), str(dependency_path))
                        pending.append((dep.get('package', name), dependency_path))

    def test_runtime_host_dependency_boundaries_admit_legitimate_additions_and_reject_violations(self):
        import copy

        cache = {}

        def cached_manifest(path):
            if path not in cache:
                cache[path] = tomllib.loads(path.read_text())
            return copy.deepcopy(cache[path])

        self.check_runtime_host_dependency_boundaries(cached_manifest)

        # Legitimate additive host/provider/test dependencies must not require a prerequisite PR.
        def with_legitimate_additions(path):
            data = cached_manifest(path)
            if path.parent.name == 'oasis7_runtime_host':
                data['dependencies']['url'] = '2'
                (
                    data.setdefault('target', {})
                    .setdefault('cfg(not(target_arch = "wasm32"))', {})
                    .setdefault('dependencies', {})
                    .update({
                        'blake3': '1',
                        'hex': '0.4',
                        'oasis7_model_provider': {'path': '../oasis7_model_provider'},
                        'reqwest': {'version': '0.13.4', 'default-features': False, 'features': ['blocking', 'json', 'rustls']},
                        'toml': '0.9.12',
                        'tracing': '0.1',
                    })
                )
                data['dev-dependencies'] = {
                    'oasis7_hosted_access': {'path': '../oasis7_hosted_access', 'features': ['test-support']},
                    'oasis7_runtime': {'path': '../oasis7_runtime', 'default-features': False, 'features': ['test-support']},
                }
            return data

        self.check_runtime_host_dependency_boundaries(with_legitimate_additions)

        vendor_fixture = ROOT / 'vendor/package-source-fixture/Cargo.toml'

        def with_vendor_path(path, vendor_manifest):
            if path == vendor_fixture:
                return vendor_manifest
            data = cached_manifest(path)
            if path.parent.name == 'oasis7_world_service':
                data.setdefault('target', {}).setdefault('cfg(target_os = "linux")', {}).setdefault(
                    'dependencies', {}
                )['aliased_vendor'] = {
                    'package': 'source-fixture', 'path': '../../vendor/package-source-fixture',
                }
            return data

        self.check_runtime_host_dependency_boundaries(
            lambda path: with_vendor_path(path, {'package': {'name': 'source-fixture'}})
        )
        for vendor_manifest in (
            {'package': {'name': 'wrong-source'}},
            {'package': {'name': 'source-fixture'}, 'dependencies': {'oasis7_node': '1'}},
        ):
            with self.assertRaises(AssertionError):
                self.check_runtime_host_dependency_boundaries(
                    lambda path: with_vendor_path(path, vendor_manifest)
                )

        def core_dep_table(d, pkg):
            if pkg in d.get('dependencies', {}):
                return d['dependencies']
            return d['target']['cfg(not(target_arch = "wasm32"))']['dependencies']

        for label, mutate in (
            ('umbrella_direct', lambda d: d['dependencies'].__setitem__('oasis7', {'path': '../oasis7'})),
            ('umbrella_dev', lambda d: d.setdefault('dev-dependencies', {}).__setitem__('oasis7', {'path': '../oasis7'})),
            ('umbrella_aliased', lambda d: d['dependencies'].__setitem__('legacy_umbrella', {'package': 'oasis7', 'path': '../oasis7'})),
            ('surface_viewer', lambda d: d['dependencies'].__setitem__('oasis7_viewer_runtime', {'path': '../oasis7_viewer_runtime'})),
            ('surface_chain', lambda d: d['dependencies'].__setitem__('oasis7_chain_runtime', {'path': '../oasis7_chain_runtime'})),
            ('node_p2p', lambda d: d['dependencies'].__setitem__('oasis7_node', {'path': '../oasis7_node'})),
            ('production_distfs', lambda d: d['dependencies'].__setitem__('oasis7_distfs', {'path': '../oasis7_distfs'})),
            ('production_viewer_codec', lambda d: d['dependencies'].__setitem__('oasis7_viewer_codec', {'path': '../oasis7_viewer_codec'})),
            ('portable_page_store', lambda d: d['dependencies'].__setitem__('oasis7_distfs_incremental', {'path': '../oasis7_distfs_incremental'})),
            ('direct_wasmtime', lambda d: d['dependencies'].__setitem__('wasmtime', '49')),
            ('runtime_default_features', lambda d: core_dep_table(d, 'oasis7_runtime')['oasis7_runtime'].__setitem__('default-features', True)),
            ('runtime_wasmtime_feature', lambda d: core_dep_table(d, 'oasis7_runtime')['oasis7_runtime'].__setitem__('features', ['wasmtime'])),
            ('missing_core_edge', lambda d: core_dep_table(d, 'oasis7_world_service').pop('oasis7_world_service')),
        ):
            with self.subTest(case=label):
                def mutated_manifest(path, fn=mutate):
                    data = cached_manifest(path)
                    if path.parent.name == 'oasis7_runtime_host':
                        fn(data)
                    return data

                with self.assertRaises(AssertionError):
                    self.check_runtime_host_dependency_boundaries(mutated_manifest)

    def test_native_world_host_factory_has_one_owner_and_real_app_dependencies(self):
        native = ROOT / 'crates/oasis7_runtime_world_host/src/lib.rs'
        source = native.read_text()
        host_reexport = (ROOT / 'crates/oasis7_runtime_host/src/lib.rs').read_text()
        self.assertIn('pub(crate) use oasis7_runtime_world_host::{install_runtime_capabilities, world};', host_reexport)
        self.assertIn('pub fn install_runtime_capabilities(', source)
        self.assertIn('pub fn load_authoritative_recovery_generation(', source)
        self.assertIn('HostModuleSourceCompiler', source)
        umbrella_path = ROOT / 'crates/oasis7/src/runtime_host.rs'
        if umbrella_path.is_file():
            umbrella = umbrella_path.read_text()
            self.assertIn('pub use oasis7_runtime_host::{install_runtime_capabilities, world};', umbrella)
            self.assertNotIn('pub fn install_runtime_capabilities(', umbrella)
        self.check_runtime_host_dependency_boundaries(lambda path: tomllib.loads(path.read_text()))
        self.assertIn('pub mod simulator_archive;', source)
        self.assertIn('pub(crate) use oasis7_runtime_world_host::simulator_archive;', host_reexport)
        require_materialized_native_archive(ROOT)
        for package in ('oasis7_chain_runtime', 'oasis7_viewer_runtime', 'oasis7_ops_tools', 'oasis7_provider_tools', 'oasis7_client_cli'):
            for rust in (ROOT / 'crates' / package / 'src').rglob('*.rs'):
                rust_source = rust.read_text()
                self.assertNotIn('oasis7::runtime_host::world::', rust_source, str(rust))
                self.assertNotIn('crate::runtime_host::world::', rust_source, str(rust))
                self.assertNotIn('oasis7::runtime_host::install_runtime_capabilities', rust_source, str(rust))
                self.assertNotIn('crate::runtime_host::install_runtime_capabilities', rust_source, str(rust))
        for package, expected_host in (('oasis7_chain_runtime', 'oasis7_runtime_world_host'), ('oasis7_ops_tools', 'oasis7_runtime_world_host'), ('oasis7_provider_tools', 'oasis7_runtime_agent_host')):
            spec = manifest(package)
            deps = dict(spec.get('dependencies', {}))
            for target in spec.get('target', {}).values():
                deps.update(target.get('dependencies', {}))
            self.assertIn(expected_host, deps, package)
        self.assertNotIn('oasis7_runtime_host', manifest('oasis7_ops_tools')['dependencies'])
        self.assertNotIn('oasis7_runtime_host', manifest('oasis7_chain_runtime')['dependencies'])
        self.assertNotIn('oasis7_runtime_host', manifest('oasis7_provider_tools')['dependencies'])

        # The L4 bootstrap closure is enforced under this original, stable
        # architecture test identity; the trusted governance baseline disallows
        # silently introducing an unregistered standalone Python test.
        legacy = ROOT / 'crates/oasis7/src/runtime_host/bootstrap.rs'
        native = ROOT / 'crates/oasis7_runtime_world_host/src/bootstrap.rs'
        source = native.read_text()
        for symbol in (
            'pub fn bootstrap_formal_release_runtime_world(',
            'pub fn bootstrap_runtime_world_with_chunk_runtime(',
            'fn install_starter_factory_authorities_with_ledger_mode(',
            'native_formal_release_bootstrap_installs_original_agent_and_resources',
        ):
            self.assertIn(symbol, source)
        self.assertNotIn('crate::runtime_host::', source)
        sidecar_fn = 'pub fn bootstrap_generated_sidecar_runtime_world_with_chunk_runtime('
        if legacy.is_file():
            legacy_source = legacy.read_text()
            self.assertIn('pub use oasis7_runtime_host::bootstrap::*;', legacy_source)
            self.assertNotIn('fn bootstrap_formal_release_runtime_world(', legacy_source)
            self.assertNotIn('fn install_starter_factory_authorities', legacy_source)
            sidecar_owners = [text for text in (legacy_source, source) if sidecar_fn in text]
            self.assertEqual(len(sidecar_owners), 1, 'sidecar bootstrap must have exactly one owner')
            self.assertIn('WorldKernel::load_from_dir(', sidecar_owners[0])
        else:
            self.assertIn(sidecar_fn, source)
            self.assertIn('WorldKernel::load_from_dir(', source)
        for package in ('oasis7_chain_runtime', 'oasis7_viewer_runtime'):
            for rust in (ROOT / 'crates' / package / 'src').rglob('*.rs'):
                actual = rust.read_text()
                self.assertNotIn('oasis7::runtime_host::bootstrap::bootstrap_formal_release_runtime_world', actual, str(rust))
                self.assertNotIn('oasis7::runtime_host::bootstrap::bootstrap_runtime_world_with_chunk_runtime', actual, str(rust))
        host = manifest('oasis7_runtime_host')['dependencies']
        self.assertIn('oasis7_simulator', host)
        self.assertNotIn('oasis7', host)

    def test_world_library_does_not_own_launcher_or_network_hosting(self):
        source = ROOT / 'crates/oasis7/src'
        self.assertFalse((source / 'launcher_bootstrap_peers.rs').exists())
        self.assertFalse((source / 'viewer/server.rs').exists())
        self.assertFalse((ROOT / 'crates/oasis7_runtime_host/src/server.rs').exists())
        self.assertFalse((ROOT / 'crates/oasis7_chain_runtime/src/viewer_demo.rs').exists())
        self.assertFalse((ROOT / 'crates/oasis7_chain_runtime/src/viewer_server.rs').exists())
        self.assertTrue((ROOT / 'crates/oasis7_runtime_host/src/viewer/viewer_demo_test_support.rs').is_file())
        self.assertTrue((ROOT / 'crates/oasis7_runtime_host/src/viewer/viewer_server_test_support.rs').is_file())
        if (ROOT / 'crates/oasis7/Cargo.toml').is_file():
            core = manifest('oasis7')
            native = core['target']['cfg(not(target_arch = "wasm32"))']['dependencies']
            self.assertTrue({'ctrlc', 'tracing-subscriber', 'tungstenite', 'async-openai'}.isdisjoint(native))
            self.assertNotIn('multiaddr', core['dependencies'])

    def test_shared_launch_configuration_and_artifact_adapter_do_not_depend_on_world(self):
        for package in ('oasis7_wasm_materializer',):
            data = manifest(package)
            tables = [data.get('dependencies', {})]
            tables += [target.get('dependencies', {}) for target in data.get('target', {}).values()]
            for table in tables:
                self.assertTrue({'oasis7', 'oasis7_node', 'oasis7_node_network', 'oasis7_node_replication', 'oasis7_node_types'}.isdisjoint(table), package)

    def test_no_cross_package_source_borrowing_from_binary_directories(self):
        executables, packages = workspace_ownership(ROOT)
        directories = {packages[executables[name][0]] for name in ORIGINAL_EXECUTABLE_NAMES}
        directories.update(ROOT / 'crates' / name for name in ('oasis7', 'oasis7_hosted_access'))
        for directory in directories:
            for source in (directory / 'src').rglob('*.rs'):
                for relative in re.findall(r'#\[path\s*=\s*"([^"]+)"\]', source.read_text()):
                    target = (source.parent / relative).resolve()
                    if '/src/bin/' in str(target):
                        self.assertTrue(target.is_relative_to(directory), f'{source}: {relative}')


class ExecutableOwnership(unittest.TestCase):
    def fixture(self, layout):
        temporary = tempfile.TemporaryDirectory(prefix='o7-executable-owners-')
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name).resolve()
        (root / 'Cargo.toml').write_text('[workspace]\nmembers=' + json.dumps(
            ['crates/' + package for package in layout]) + '\n')
        for package, names in layout.items():
            directory = root / 'crates' / package
            (directory / 'src/bin').mkdir(parents=True)
            (directory / 'Cargo.toml').write_text(
                f'[package]\nname="{package}"\nversion="0.1.0"\n')
            (directory / 'src/lib.rs').write_text('')
            for name in names:
                (directory / 'src/bin' / (name + '.rs')).write_text('fn main() {}')
        return root

    def fixed(self, root):
        with patch.dict(globals(), ROOT=root):
            Ownership().test_core_is_library_and_original_executable_names_survive_once()

    def test_fixed_identity_accepts_arbitrary_owner_moves_and_additions(self):
        root = self.fixture({'historical': ORIGINAL_EXECUTABLE_NAMES})
        self.fixed(root)
        directory = root / 'crates/historical'
        directory.rename(root / 'crates/next_owner')
        directory = root / 'crates/next_owner'
        (directory / 'Cargo.toml').write_text('[package]\nname="next_owner"\nversion="0.1.0"\n')
        (root / 'Cargo.toml').write_text('[workspace]\nmembers=["crates/next_owner"]\n')
        (directory / 'src/bin/additional_tool.rs').write_text('fn main() {}')
        self.fixed(root)
        self.assertEqual(workspace_ownership(root)[0]['oasis7_local_server'][0], 'next_owner')

    def test_missing_original_duplicate_member_and_implicit_path_member_fail(self):
        for damage in ('missing', 'duplicate', 'implicit'):
            with self.subTest(damage=damage):
                root = self.fixture({'app': ORIGINAL_EXECUTABLE_NAMES, 'other': []})
                directory = root / 'crates/app'
                if damage == 'missing':
                    (directory / 'src/bin/oasis7_local_server.rs').unlink()
                else:
                    (root / 'crates/other/src/bin/oasis7_local_server.rs').write_text('fn main() {}')
                    if damage == 'implicit':
                        (root / 'Cargo.toml').write_text('[workspace]\nmembers=["crates/app"]\n')
                        with (directory / 'Cargo.toml').open('a') as file:
                            file.write('[dev-dependencies]\nother={path="../other"}\n')
                with self.assertRaises(AssertionError):
                    self.fixed(root)

    def test_explicit_directory_and_main_targets_and_disabled_autobins(self):
        root = self.fixture({'app': ORIGINAL_EXECUTABLE_NAMES, 'main_tool': []})
        directory = root / 'crates/app'
        (directory / 'src/bin/oasis7_local_server.rs').unlink()
        nested = directory / 'src/bin/oasis7_local_server/main.rs'
        nested.parent.mkdir()
        nested.write_text('fn main() {}')
        (root / 'crates/main_tool/src/main.rs').write_text('fn main() {}')
        self.fixed(root)
        self.assertIn('main_tool', workspace_ownership(root)[0])
        with (directory / 'Cargo.toml').open('a') as file:
            file.write('autobins=false\n')
        with self.assertRaises(AssertionError):
            self.fixed(root)
        with (directory / 'Cargo.toml').open('a') as file:
            for name in sorted(ORIGINAL_EXECUTABLE_NAMES):
                path = 'src/bin/oasis7_local_server/main.rs' if name == 'oasis7_local_server' else f'src/bin/{name}.rs'
                file.write(f'[[bin]]\nname="{name}"\npath="{path}"\n')
        self.fixed(root)

    def test_internal_parent_components_preserve_valid_source_identity(self):
        root = self.fixture({'app': ORIGINAL_EXECUTABLE_NAMES})
        directory = root / 'crates/app'
        with (directory / 'Cargo.toml').open('a') as file:
            file.write('[[bin]]\nname="oasis7_local_server"\n'
                       'path="src/bin/../bin/oasis7_local_server.rs"\n')
        self.fixed(root)
        source = directory / 'src/bin/oasis7_local_server.rs'
        source.unlink()
        source.symlink_to(directory / 'src/lib.rs')
        with self.assertRaises(AssertionError):
            self.fixed(root)

    def test_invalid_and_duplicate_explicit_targets_cannot_hide_automatic_sources(self):
        for source, duplicate in [('src/missing.rs', False), ('../foreign.rs', False),
                                  ('src/bin/oasis7_local_server.rs', True)]:
            root = self.fixture({'app': ORIGINAL_EXECUTABLE_NAMES})
            (root / 'crates/foreign.rs').write_text('fn main() {}')
            target = f'[[bin]]\nname="oasis7_local_server"\npath="{source}"\n'
            with (root / 'crates/app/Cargo.toml').open('a') as file:
                file.write(target * (2 if duplicate else 1))
            with self.assertRaises(AssertionError):
                self.fixed(root)

    def test_explicit_source_rename_retires_the_implicit_original_identity(self):
        for shape in ('main', 'file', 'directory'):
            with self.subTest(shape=shape):
                name = 'oasis7_local_server'
                root = self.fixture({'app': ORIGINAL_EXECUTABLE_NAMES - {name}, name: []})
                directory = root / 'crates' / name
                source = {'main': 'src/main.rs', 'file': f'src/bin/{name}.rs',
                          'directory': f'src/bin/{name}/main.rs'}[shape]
                path = directory / source
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text('fn main() {}')
                with (directory / 'Cargo.toml').open('a') as file:
                    file.write(f'[[bin]]\nname="renamed"\npath="{source}"\n')
                with self.assertRaises(AssertionError):
                    self.fixed(root)

    def test_missing_explicit_workspace_member_is_not_silently_dropped(self):
        for missing in ('missing', 'missing*'):
            with self.subTest(member=missing):
                root = self.fixture({'app': ORIGINAL_EXECUTABLE_NAMES})
                (root / 'Cargo.toml').write_text(f'[workspace]\nmembers=["crates/app","crates/{missing}"]\n')
                with self.assertRaises(AssertionError):
                    self.fixed(root)

    def test_core_library_constraint_follows_the_actual_package_identity(self):
        root = self.fixture({'app': ORIGINAL_EXECUTABLE_NAMES, 'relocated': []})
        directory = root / 'crates/relocated'
        (directory / 'Cargo.toml').write_text('[package]\nname="oasis7"\nversion="0.1.0"\nautobins=false\n')
        self.fixed(root)
        (directory / 'src/bin/unexpected.rs').write_text('fn main() {}')
        with (directory / 'Cargo.toml').open('a') as file:
            file.write('[[bin]]\nname="unexpected"\npath="src/bin/unexpected.rs"\n')
        with self.assertRaises(AssertionError):
            self.fixed(root)


class WorkflowAndImageCacheCargoFeatureContractTests(unittest.TestCase):
    """Run in baseline on every PR so retiring a crate/feature fails immediately."""

    @staticmethod
    def workspace_packages_and_features(root: Path) -> dict[str, set[str]]:
        root = root.resolve()
        workspace = tomllib.loads((root / 'Cargo.toml').read_text(encoding='utf-8'))['workspace']
        excluded = {p.resolve() for pattern in workspace.get('exclude', []) for p in root.glob(pattern)}
        explicit = {root / member for member in workspace['members'] if not any(c in member for c in '*?[')}
        member_dirs: list[Path] = []
        seen: set[Path] = set()
        for pattern in workspace['members']:
            for path in root.glob(pattern):
                resolved = path.resolve()
                if resolved not in seen and (path in explicit or resolved not in excluded):
                    seen.add(resolved)
                    member_dirs.append(resolved)

        packages: dict[str, set[str]] = {}
        for directory in member_dirs:
            manifest = tomllib.loads((directory / 'Cargo.toml').read_text(encoding='utf-8'))
            pkg_name = manifest['package']['name']
            declared_features = manifest.get('features', {})
            features = set(declared_features.keys())
            dep_triggers = {
                item.removeprefix('dep:')
                for items in declared_features.values()
                for item in items
                if isinstance(item, str) and item.startswith('dep:')
            }
            dep_containers = [manifest, *manifest.get('target', {}).values()]
            for container in dep_containers:
                if not isinstance(container, dict):
                    continue
                for dep_table in ('dependencies', 'build-dependencies'):
                    for dep_name, spec in container.get(dep_table, {}).items():
                        if (
                            isinstance(spec, dict)
                            and spec.get('optional') is True
                            and dep_name not in dep_triggers
                        ):
                            features.add(dep_name)
            packages[pkg_name] = features
        return packages

    @staticmethod
    def check_cargo_tokens(tokens: list[str], packages: dict[str, set[str]], context: str) -> bool:
        import re

        if 'cargo' not in tokens:
            return False
        args = tokens[tokens.index('cargo') + 1:]
        if args and args[0].startswith('+'):
            args = args[1:]
        if '--' in args:
            args = args[:args.index('--')]
        if (
            not args
            or args[0] not in ('check', 'test', 'build', 'clippy', 'run')
            or any(a == '--manifest-path' or a.startswith('--manifest-path=') for a in args)
        ):
            return False

        def is_static(val: str) -> bool:
            return bool(val) and not val.startswith('$') and '${{' not in val

        selected_pkgs: list[str] = []
        selected_features: list[str] = []
        i = 0
        while i < len(args):
            tok = args[i]
            if tok in ('-p', '--package') and i + 1 < len(args):
                if is_static(args[i + 1]):
                    selected_pkgs.append(args[i + 1])
                i += 2
                continue
            if tok.startswith('--package='):
                val = tok.split('=', 1)[1]
                if is_static(val):
                    selected_pkgs.append(val)
            elif tok in ('-F', '--features') and i + 1 < len(args):
                if is_static(args[i + 1]):
                    selected_features.extend(f for f in re.split(r'[\s,]+', args[i + 1]) if f)
                i += 2
                continue
            elif tok.startswith('--features='):
                val = tok.split('=', 1)[1]
                if is_static(val):
                    selected_features.extend(f for f in re.split(r'[\s,]+', val) if f)
            i += 1

        if not selected_pkgs:
            return False
        for pkg in selected_pkgs:
            if pkg not in packages:
                raise AssertionError(f'{context}: unknown workspace package {pkg!r}')
        for feat in selected_features:
            if '/' in feat:
                dep_pkg, dep_feat = feat.split('/', 1)
                dep_pkg = dep_pkg.removesuffix('?')
                if dep_pkg in packages and dep_feat not in packages[dep_pkg]:
                    raise AssertionError(f'{context}: package {dep_pkg!r} has no feature {dep_feat!r}')
            elif not any(feat in packages[pkg] for pkg in selected_pkgs):
                if len(selected_pkgs) == 1:
                    raise AssertionError(f'{context}: package {selected_pkgs[0]!r} has no feature {feat!r}')
                raise AssertionError(
                    f'{context}: none of selected packages {selected_pkgs!r} define feature {feat!r}'
                )
        return True

    @staticmethod
    def iter_workflow_logical_lines(text: str):
        raw_lines = text.splitlines()
        idx = 0
        while idx < len(raw_lines):
            start_lineno = idx + 1
            stripped = raw_lines[idx].strip()
            if not stripped or stripped.startswith('#'):
                idx += 1
                continue
            parts = [stripped]
            while parts[-1].endswith('\\') and idx + 1 < len(raw_lines):
                parts[-1] = parts[-1][:-1].rstrip()
                idx += 1
                next_part = raw_lines[idx].strip()
                if not next_part.startswith('#'):
                    parts.append(next_part)
            yield start_lineno, ' '.join(p for p in parts if p)
            idx += 1

    def test_workflows_and_image_cache_only_reference_declared_workspace_packages_and_features(self):
        import importlib.util
        import re
        import shlex

        packages = self.workspace_packages_and_features(ROOT)
        workflow_checked = 0
        run_prefix_re = re.compile(r'^(?:-\s+)?run:\s+')
        command_line_re = re.compile(r'^(?:env\b.*?\s+)?cargo\s+(?:\+\S+\s+)?(?:check|test|build|clippy|run)\b')
        for wf_path in sorted((ROOT / '.github/workflows').glob('*.yml')):
            for lineno, logical_line in self.iter_workflow_logical_lines(wf_path.read_text(encoding='utf-8')):
                line = run_prefix_re.sub('', logical_line).strip()
                if not command_line_re.match(line):
                    continue
                sanitized = re.sub(r'\$\{\{.*?\}\}', '$GHA_EXPR', line)
                tokens = shlex.split(sanitized, comments=True)
                if self.check_cargo_tokens(tokens, packages, f'{wf_path.name}:{lineno}'):
                    workflow_checked += 1
        self.assertGreaterEqual(workflow_checked, 25)

        spec = importlib.util.spec_from_file_location('ci_image_cache', ROOT / 'scripts/ci-image-cache.py')
        image_cache = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(image_cache)
        image_checked = 0
        for profile in image_cache.PROFILES:
            for variant_name, command, _env in image_cache.build_variants(ROOT, profile):
                if self.check_cargo_tokens(list(command), packages, f'ci-image-cache:{profile}:{variant_name}'):
                    image_checked += 1
        self.assertGreaterEqual(image_checked, 30)

        # Regression #1 (#8308 / #8385): retiring a crate feature must fail immediately.
        with self.assertRaisesRegex(AssertionError, "package 'oasis7_protocol_tools' has no feature 'test_tier_required'"):
            self.check_cargo_tokens(
                ['cargo', 'check', '--locked', '-p', 'oasis7_protocol_tools', '--features', 'test_tier_required', '--tests'],
                packages,
                'rust-cache.yml:258',
            )
        # Regression #2: dep:<name> suppresses implicit optional-dependency features.
        self.assertNotIn('oasis7_custody_core', packages['oasis7_game_client_dev_test'])
        with self.assertRaisesRegex(AssertionError, "package 'oasis7_game_client_dev_test' has no feature 'oasis7_custody_core'"):
            self.check_cargo_tokens(
                ['cargo', 'check', '-p', 'oasis7_game_client_dev_test', '--features', 'oasis7_custody_core'],
                packages,
                'dep-suppressed',
            )
        # Regression #3: multi-package unqualified --features succeeds iff at least one selected package owns it.
        self.assertTrue(
            self.check_cargo_tokens(
                ['cargo', '+stable', 'build', '--package=oasis7_launcher_backend', '-p', 'oasis7_chain_runtime', '--features=node-libp2p'],
                packages,
                'multi-pkg-valid',
            )
        )
        with self.assertRaisesRegex(AssertionError, 'none of selected packages .* define feature'):
            self.check_cargo_tokens(
                ['cargo', 'build', '-p', 'oasis7_launcher_backend', '-p', 'oasis7_chain_runtime', '--features', 'nonexistent_feature'],
                packages,
                'multi-pkg-invalid',
            )
        mutated = dict(packages, oasis7_runtime=packages['oasis7_runtime'] - {'test_tier_required'})
        with self.assertRaisesRegex(AssertionError, "package 'oasis7_runtime' has no feature 'test_tier_required'"):
            self.check_cargo_tokens(
                ['cargo', 'check', '--locked', '-p', 'oasis7_runtime', '--features', 'test_tier_required', '--tests'],
                mutated,
                'rust-cache.yml:254',
            )

    def test_windows_qualified_client_crates_isolate_heavy_server_dev_dependencies_to_unix(self):
        """Prevent 2x-billed Windows client qualification from compiling heavy server crates via unconditional dev-deps."""
        heavy_server_crates = {
            'oasis7_runtime', 'oasis7_provider_decision', 'oasis7_runtime_agent_host', 'oasis7_runtime_host', 'oasis7_runtime_world_host', 'oasis7_world_service',
            'oasis7_simulator', 'oasis7_chain_runtime',
            'oasis7_distfs', 'oasis7_node', 'oasis7_node_network', 'oasis7_consensus',
        }
        windows_client_crates = (
            'oasis7_client_storage', 'oasis7_game_client_formal_verifier', 'oasis7_game_client_formal',
            'oasis7_game_client_identity', 'oasis7_game_client_sdk', 'oasis7_game_client_dev_test', 'oasis7_game_client', 'oasis7_client_cli',
        )
        for crate in windows_client_crates:
            data = tomllib.loads((ROOT / 'crates' / crate / 'Cargo.toml').read_text(encoding='utf-8'))
            tables = [('unconditional', data)]
            for target_expr, target_tbl in data.get('target', {}).items():
                if 'windows' in target_expr and 'not(windows)' not in target_expr:
                    tables.append((f'target.{target_expr}', target_tbl))
            for scope_label, tbl in tables:
                for kind in ('dependencies', 'dev-dependencies', 'build-dependencies'):
                    resolved = {
                        dep.get('package', name) if isinstance(dep, dict) else name
                        for name, dep in tbl.get(kind, {}).items()
                    }
                    forbidden = sorted(resolved & heavy_server_crates)
                    self.assertEqual(
                        forbidden, [],
                        f'{crate} ({scope_label} {kind}) must not pull heavy server crates into Windows builds: {forbidden}',
                    )


    def test_runtime_basic_featureless_supplement_scopes_to_basic_prefix(self):
        """Featureless pr_fast_runtime supplement (required-full-fast) must filter to tests::basic:: while required runs all suites."""
        cfg = json.loads((ROOT / 'scripts/ci-required-scope.json').read_text(encoding='utf-8'))
        self.assertEqual(cfg.get('ordinary_case_prefix_contract_version'), 1)
        runtime_basic = cfg['ordinary_fast_targets']['runtime-basic']
        self.assertEqual(runtime_basic['package'], 'oasis7_runtime')
        self.assertEqual(runtime_basic['target_kind'], 'test')
        self.assertEqual(runtime_basic['target_name'], 'pr_fast_runtime')
        self.assertFalse(runtime_basic['default_features'])
        self.assertEqual(runtime_basic['features'], [])
        self.assertEqual(runtime_basic.get('case_prefixes'), ['tests::basic::'])
        basic_src = (ROOT / 'crates/oasis7_runtime/src/tests/basic.rs').read_text(encoding='utf-8')
        basic_cases = {'tests::basic::' + name for name in re.findall(r'#\[test\]\s+fn (\w+)\(', basic_src)}
        self.assertTrue(basic_cases, 'expected #[test] cases in crates/oasis7_runtime/src/tests/basic.rs')
        self.assertEqual(set(runtime_basic['cases']), basic_cases)


if __name__ == '__main__':
    unittest.main()
