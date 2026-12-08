#!/usr/bin/env python3
"""Real, offline Cargo fixtures for RG-A01 through RG-A04 (no Cargo stubs)."""
import importlib.util
import copy
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('architecture', HERE / 'cargo-dev-architecture.py')
checker = importlib.util.module_from_spec(spec)
spec.loader.exec_module(checker)


class RepositoryUpstreams(unittest.TestCase):
    def test_explicit_invalid_plan_file_and_json_fail_before_inspection(self):
        with tempfile.TemporaryDirectory(prefix='oasis7-architecture-input-') as temp:
            plan_path = Path(temp) / 'selection "quoted"\ninput.json'
            for raw in ('null', '[]', 'false', '0', '""', '{'):
                plan_path.write_text(raw, encoding='utf-8')
                for option, value in (('--plan-file', str(plan_path)), ('--plan', raw)):
                    with self.subTest(raw=raw, option=option):
                        result = subprocess.run(
                            ['bash', '-c', 'exec "$@"', 'architecture-input', sys.executable,
                             str(HERE / 'cargo-dev-architecture.py'), option, value],
                            capture_output=True, text=True, check=False)
                        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                        report = json.loads(result.stdout)
                        self.assertEqual(len(report['results']), 1, report)
                        self.assertEqual(report['results'][0]['status'], 'inspection_error')
                        reason = report['results'][0]['reason']
                        if raw == '{':
                            self.assertIn('Expecting property name', reason)
                        else:
                            self.assertEqual(reason, 'trusted selection plan must be an object')
            plan_path.unlink()
            missing = subprocess.run(
                [sys.executable, str(HERE / 'cargo-dev-architecture.py'), '--plan-file', str(plan_path)],
                capture_output=True, text=True, check=False)
            self.assertEqual(missing.returncode, 1, missing.stdout + missing.stderr)
            self.assertIn('No such file', json.loads(missing.stdout)['results'][0]['reason'])

    def test_markdown_rules_reference_defined_anchors(self):
        rules = json.loads((HERE / 'cargo-dev-architecture.json').read_text(encoding='utf-8'))['rules']
        for rule in rules:
            path, anchor = rule['upstream'].split('#')
            if not path.endswith('.md'):
                continue
            with self.subTest(rule=rule['key'], upstream=rule['upstream']):
                source = (HERE.parent / path).read_text(encoding='utf-8')
                anchors = set(re.findall(r'<a\s+(?:id|name)=["\']([^"\']+)["\']', source))
                for heading in re.findall(r'^#{1,6}\s+(.+)$', source, re.MULTILINE):
                    anchors.add(re.sub(r'[^\w\- ]', '', heading.strip()).lower().replace(' ', '-'))
                self.assertIn(anchor, anchors, 'upstream must name a defined anchor, not a historical link')

    def test_root_workspace_members_have_no_duplicates(self):
        import tomllib
        manifest = tomllib.loads((HERE.parent / 'Cargo.toml').read_text(encoding='utf-8'))
        members = manifest['workspace']['members']
        duplicates = sorted({m for m in members if members.count(m) > 1})
        self.assertEqual(duplicates, [], f'root Cargo.toml workspace.members has duplicate entries: {duplicates}')

    def test_l0_api_rules_cover_all_upper_layer_and_capable_leaf_members(self):
        import tomllib
        rules = json.loads((HERE / 'cargo-dev-architecture.json').read_text(encoding='utf-8'))['rules']
        pure_l0 = {
            'oasis7_agent_api', 'oasis7_client_api', 'oasis7_formal_protocol',
            'oasis7_bft_protocol', 'oasis7_proto', 'oasis7_wasm_abi', 'oasis7_wasm_sdk',
            'oasis7_secure_envelope', 'oasis7_signer_protocol',
            'oasis7_domain_types',
        }
        members = tomllib.loads((HERE.parent / 'Cargo.toml').read_text(encoding='utf-8'))['workspace']['members']
        expected_forbidden = {
            tomllib.loads((HERE.parent / m / 'Cargo.toml').read_text(encoding='utf-8'))['package']['name']
            for m in members
        } - pure_l0
        for key in ('agent-api', 'client-api', 'domain-types'):
            rule = next(r for r in rules if r['key'] == key)
            actual = {entry['name'] for entry in rule['forbidden']}
            missing = sorted(expected_forbidden - actual)
            self.assertEqual(missing, [], f'{key} rule omits non-pure-L0 workspace crates: {missing}')
            self.assertIn('oasis7_cas', actual)
            if key == 'domain-types':
                self.assertIn('oasis7_agent_api', actual)
                self.assertIn('oasis7_client_api', actual)


    def test_chain_native_provider_cutover_keeps_real_tcp_and_retirement_gate(self):
        root = HERE.parent
        manifest = (root / 'crates/oasis7_chain_runtime/Cargo.toml').read_text(encoding='utf-8')
        self.assertNotIn('oasis7 = { path = "../oasis7"', manifest)
        self.assertNotIn('oasis7_viewer_runtime = {', manifest)
        native_qa = (root / 'crates/oasis7_chain_runtime/src/host/execution_bridge/tests/'
                     'simulator_driver.rs').read_text(encoding='utf-8')
        self.assertIn('type_name::<oasis7_legacy_viewer_host::viewer::ViewerRuntimeLiveServer>()', native_qa)
        self.assertIn('.starts_with("oasis7_legacy_viewer_host::")', native_qa)
        qa = (root / 'crates/oasis7_chain_runtime/src/host/execution_bridge/tests/'
              'qa_conformance/application_fresh.rs').read_text(encoding='utf-8')
        self.assertIn('use oasis7_runtime_host::provider_loopback_adapter::', qa)
        for witness in (
            'real_tcp_hosted_fresh_admission_observes_reserves_and_invokes_provider',
            'application_harness::run_isolated_application_mode(',
            'ProviderLoopbackAdapter::new(&endpoint, None, 1000)',
            '.decide_with_continuous_request_context(',
            'assert_eq!(response.request_digest, request.request_digest)',
            'fresh-provider-counter-reset',
            'canonical_reserve_prefix_start_count=0',
        ):
            self.assertIn(witness, qa)
        self.assertNotIn('oasis7::simulator', qa)
        self.assertNotIn('MockDecisionProvider', qa)
        self.assertNotIn('#[ignore]', qa)
        rules = json.loads((HERE / 'cargo-dev-architecture.json').read_text(encoding='utf-8'))['rules']
        selected = [r for r in rules if r['key'] == 'chain-runtime-umbrella-retirement']
        self.assertEqual(len(selected), 1)
        rule = selected[0]
        self.assertEqual([x['name'] for x in rule['roots']], ['oasis7_chain_runtime'])
        self.assertEqual([x['name'] for x in rule['forbidden']], ['oasis7'])
        self.assertEqual(set(rule['declaration_kinds']), {'normal', 'build', 'dev'})
        self.assertEqual(set(rule['test_kinds']), {'normal', 'build', 'dev'})
        self.assertEqual(set(rule['required_profiles']),
                         {'default', 'lightweight', 'test_tier_required', 'test_tier_full'})
        self.assertEqual(rule['exceptions'], [])


class CargoBoundaries(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix='oasis7-architecture-')
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.write('Cargo.toml', '[workspace]\nresolver="2"\nmembers=["root","middle","forbidden","other"]\n'
                   '[workspace.dependencies]\nrenamed={package="forbidden",path="forbidden"}\n')
        self.write('owner.md', '<a id="boundary"></a>\n')
        for name in ('root', 'middle', 'forbidden', 'other'):
            self.package(name)
        self.command('git', 'init', '-q')
        self.command('git', '-c', 'user.email=fixture@example.invalid', '-c', 'user.name=Fixture',
                     'commit', '--allow-empty', '-qm', 'fixture')
        self.rule = dict(key='fixture', upstream='owner.md#boundary',
                         roots=[dict(name='root', source=None)], forbidden=[dict(name='forbidden')],
                         kinds=['normal', 'build'], declaration_kinds=['normal', 'build'],
                         profiles=[dict(id='production', target='host', default_features=False,
                                        features=[], mode='production')], allows=[], exceptions=[])
        self.rule['required_profiles'] = ['production']

    def write(self, path, text):
        target = self.root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text)

    def package(self, name, extra=''):
        self.write(f'{name}/Cargo.toml', f'[package]\nname="{name}"\nversion="0.1.0"\nedition="2024"\n' + extra)
        self.write(f'{name}/src/lib.rs', '')

    def command(self, *args):
        return checker.run(self.root, list(args))

    def inspect(self, builds=True):
        self.command('cargo', 'generate-lockfile', '--offline')
        return checker.inspect(self.root, dict(revision=1, rules=[self.rule]), builds)

    def violations(self, report):
        self.assertFalse([r for r in report['results'] if r['status'] == 'inspection_error'], report)
        return [r for r in report['results'] if r['status'] == 'violation']

    def test_legal_graph_real_build(self):
        self.assertTrue(all(r['status'] == 'pass' for r in self.inspect()['results']))

    def test_direct_alias_workspace_optional_and_target_declarations(self):
        for table, value in [('[dependencies]', 'renamed={workspace=true,optional=true}'),
                             ("[target.'cfg(windows)'.dependencies]", 'renamed={workspace=true}'),
                             ("[target.'cfg(target_arch = \"wasm32\")'.dependencies]", 'renamed={workspace=true}'),
                             ('[build-dependencies]', 'renamed={workspace=true}')]:
            with self.subTest(table=table):
                self.package('root', table + '\n' + value + '\n')
                failures = self.violations(self.inspect())
                self.assertTrue(any(r['view'] == 'declaration' and r['edge']['alias'] == 'renamed'
                                    for r in failures), failures)

    def test_indirect_normal_and_host_build_paths(self):
        for kind in ('dependencies', 'build-dependencies'):
            with self.subTest(kind=kind):
                self.package('root', f'[{kind}]\nmiddle={{path="../middle"}}\n')
                if kind == 'build-dependencies':
                    self.write('root/build.rs', 'fn main() {}')
                self.package('middle', '[dependencies]\nforbidden={path="../forbidden"}\n')
                failures = self.violations(self.inspect())
                closures = [r for r in failures if r['view'] == 'closure']
                closures = [r for r in closures if 'path' in r]
                self.assertEqual(len(closures), 1, failures)
                self.assertEqual(len(closures[0]['path']), 3)
                self.assertEqual(closures[0]['edges'][0]['declarations'][0]['kind'],
                                 'build' if kind == 'build-dependencies' else 'normal')

    def test_optional_activation(self):
        self.package('root', '[dependencies]\nmiddle={path="../middle",optional=true}\n'
                     '[features]\nenable=["dep:middle"]\n')
        self.package('middle', '[dependencies]\nforbidden={path="../forbidden"}\n')
        self.assertFalse(self.violations(self.inspect()))
        self.rule['profiles'][0]['features'] = ['enable']
        self.assertTrue(self.violations(self.inspect()))

    def test_platform_activation_and_host_build(self):
        self.package('root', "[target.'cfg(windows)'.dependencies]\nmiddle={path=\"../middle\"}\n")
        self.package('middle', '[dependencies]\nforbidden={path="../forbidden"}\n')
        host = self.command('rustc', '-vV')
        native = self.violations(self.inspect())
        self.assertEqual(bool(native), 'windows' in host)
        # Cargo resolves target cfg without installing a foreign std. Builds
        # remain explicitly uncovered rather than forging cross-build success.
        for target in ('x86_64-pc-windows-msvc', 'wasm32-unknown-unknown'):
            self.rule['profiles'][0]['target'] = target
            report = self.inspect(builds=False)
            failures = self.violations(report)
            self.assertEqual(bool(failures), target.startswith('x86_64'))
            self.assertTrue(any(r['status'] == 'coverage_gap' for r in report['results']))

    def test_root_dev_isolation_and_exact_interoperability_edge(self):
        self.package('root', '[dev-dependencies]\nmiddle={path="../middle",default-features=false,features=["interop"]}\n')
        self.package('middle', '[features]\ninterop=[]\n[dependencies]\nforbidden={path="../forbidden"}\n')
        self.package('other', '[dev-dependencies]\nforbidden={path="../forbidden"}\n')
        self.assertFalse(self.violations(self.inspect()))
        self.rule['profiles'][0]['mode'] = 'test'
        self.assertTrue(self.violations(self.inspect()))
        self.rule['test_edges'] = [dict(root=dict(name='root',source=None),
                                       dependency=dict(name='middle',source=None), cfg=None,
                                       default_features=False, features=['interop'], kind='dev', target='host', profiles=['production'],
                                       purpose='real interoperability', upstream='owner.md#boundary')]
        self.assertFalse(self.violations(self.inspect()))
        self.package('root', '[dependencies]\nmiddle={path="../middle",default-features=false,features=["interop"]}\n')
        self.assertTrue(self.violations(self.inspect()))

    def test_dev_allowance_does_not_exempt_activated_normal_edge(self):
        self.package('root', '[dependencies]\nmiddle={path="../middle",optional=true}\n'
                     '[features]\nenable=["dep:middle"]\n'
                     '[dev-dependencies]\nmiddle={path="../middle",default-features=false,features=["interop"]}\n')
        self.package('middle', '[features]\ninterop=[]\n[dependencies]\nforbidden={path="../forbidden"}\n')
        self.rule['test_edges'] = [dict(root=dict(name='root',source=None),
                                       dependency=dict(name='middle',source=None), cfg=None,
                                       default_features=False, features=['interop'], kind='dev', target='host', profiles=['production'],
                                       purpose='real interoperability', upstream='owner.md#boundary')]
        self.assertFalse(self.violations(self.inspect()))
        self.rule['profiles'][0].update(mode='test', features=['enable'])
        self.assertTrue(self.violations(self.inspect()))

    def test_other_root_dev_features_do_not_activate_production(self):
        self.package('root', '[dependencies]\nmiddle={path="../middle"}\n')
        self.package('middle', '[dependencies]\nforbidden={path="../forbidden",optional=true}\n[features]\nactivate=["dep:forbidden"]\n')
        self.package('other', '[dev-dependencies]\nmiddle={path="../middle",features=["activate"]}\n')
        self.assertFalse(self.violations(self.inspect()))
        self.rule["profiles"][0]["mode"] = "test"
        self.assertFalse(self.violations(self.inspect()))

    def test_deduplicated_node_does_not_hide_unallowed_second_path(self):
        self.package('root', '[dev-dependencies]\nmiddle={path="../middle",default-features=false,features=["interop"]}\n'
                     'other={path="../other"}\n')
        self.package('middle', '[features]\ninterop=[]\n[dependencies]\nforbidden={path="../forbidden"}\n')
        self.package('other', '[dependencies]\nmiddle={path="../middle",default-features=false,features=["interop"]}\n')
        self.rule['test_edges'] = [dict(root=dict(name='root',source=None),
                                       dependency=dict(name='middle',source=None), cfg=None,
                                       default_features=False, features=['interop'], kind='dev', target='host', profiles=['production'],
                                       purpose='interoperability', upstream='owner.md#boundary')]
        self.rule['profiles'][0]['mode'] = 'test'
        failures = self.violations(self.inspect())
        self.assertTrue(failures)
        self.assertIn('other', failures[0]['path'][1])

    def test_dependency_dev_does_not_enter_selected_root_tests(self):
        self.package('root', '[dependencies]\nmiddle={path="../middle"}\n')
        self.package('middle', '[dev-dependencies]\nforbidden={path="../forbidden"}\n')
        self.rule['profiles'][0]['mode'] = 'test'
        self.assertFalse(self.violations(self.inspect()))

    def test_errors_and_coverage(self):
        config = dict(revision=1, rules=[self.rule])
        with self.assertRaisesRegex(checker.InspectionError, 'missing Cargo.lock'):
            checker.inspect(self.root, config)
        self.command('cargo', 'generate-lockfile', '--offline')
        self.rule['roots'][0]['name'] = 'absent'
        with self.assertRaisesRegex(checker.InspectionError, 'root identity'):
            checker.inspect(self.root, config)
        self.rule['roots'][0]['name'] = 'root'
        report = checker.inspect(self.root, config, selected=['absent'])
        self.assertEqual(report['results'][0]['status'], 'coverage_gap')
        self.rule['profiles'][0]['features'] = ['unregistered']
        self.assertEqual(self.inspect()['results'][0]['status'], 'coverage_gap')
        self.rule['profiles'] = []
        self.assertEqual(self.inspect()['results'][0]['status'], 'coverage_gap')
        self.rule['exceptions'] = ['allow_all_dev']
        with self.assertRaises(checker.InspectionError):
            self.inspect()

    def test_version_specific_forbidden_does_not_expand(self):
        self.package('root', '[dependencies]\nforbidden={path="../forbidden"}\n')
        self.rule['forbidden'][0]['version'] = '0.0.1'
        self.assertFalse(self.violations(self.inspect()))
        self.rule['forbidden'][0]['version'] = '0.1.0'
        self.assertTrue(self.violations(self.inspect()))

    def test_invalid_tree_is_error(self):
        with self.assertRaises(checker.InspectionError):
            checker.tree_nodes('not a graph', [])

    def test_legacy_host_scope_does_not_ban_foreign_target_declaration(self):
        self.package('root', "[target.'cfg(target_arch = \"wasm32\")'.dependencies]\nforbidden={path=\"../forbidden\"}\n")
        self.rule['forbidden'][0]['version'] = '0.1.0'
        self.rule['declaration_kinds'] = []  # Explicit legacy activated-graph scope.
        self.assertFalse(self.violations(self.inspect()))
        self.package('root', '[dependencies]\nforbidden={path="../forbidden"}\n')
        self.assertTrue(self.violations(self.inspect()))

    def test_provider_feature_names_are_exact(self):
        self.rule['forbidden'] = [dict(name='never_present')]
        self.rule['forbidden_feature_tokens'] = ['viewer', 'wasmtime', 'libp2p']
        self.package('middle', '[features]\nviewer_protocol=[]\npreviewer=[]\nviewer=[]\nwasmtime=[]\nlibp2p=[]\n')
        prefix = '[dependencies]\nmiddle={path="../middle",optional=true}\nviewer={package="forbidden",path="../forbidden",optional=true}\n'
        self.package('root', prefix + '[features]\npreview=["middle/viewer_protocol","middle/previewer"]\n')
        self.assertFalse(self.violations(self.inspect()))
        for reference in ('middle/viewer', 'middle?/viewer', 'dep:viewer', 'middle/wasmtime', 'middle/libp2p'):
            self.package('root', prefix + f'[features]\nforward=["{reference}"]\n')
            self.assertTrue(any(r['view'] == 'features' for r in self.violations(self.inspect())))

    def test_every_registered_rule_with_real_positive_and_alias_counterexample(self):
        rules = json.loads((HERE / 'cargo-dev-architecture.json').read_text(encoding='utf-8'))['rules']
        state = next(r for r in rules if r['key'] == 'world-state')
        self.assertIn(dict(name='wasmtime'), state['forbidden'])
        scenarios = [(rule, rule['forbidden'][0]) for rule in rules]
        scenarios.append((state, dict(name='wasmtime')))
        for key in ('agent-api', 'client-api'):
            api_rule = next(r for r in rules if r['key'] == key)
            scenarios.append((api_rule, dict(name='oasis7_cas')))
        # Each disposable workspace has one selected root. Exercise every
        # registered root independently, including multi-root policy rules.
        root_scenarios = [(rule, forbidden, root) for rule, forbidden in scenarios
                          for root in rule['roots']]
        for rule, forbidden, root in root_scenarios:
            with self.subTest(rule=rule['key'], forbidden=forbidden['name'], root=root['name']):
                rule = json.loads(json.dumps(rule))
                rule['roots'] = [copy.deepcopy(root)]
                rule['upstream'] = 'owner.md#boundary'
                rule['profiles'] = [dict(id='production', target='host', default_features=True,
                                         features=[], mode='production')]
                rule['required_profiles'] = ['production']
                rule.pop('test_edges', None)
                self.rule = rule
                name = rule['roots'][0]['name']
                root_manifest = f'[package]\nname="{name}"\nversion="0.1.0"\nedition="2024"\n[features]\ndefault=[]\n'
                self.write('root/Cargo.toml', root_manifest)
                self.write('forbidden/Cargo.toml', f'[package]\nname="{forbidden["name"]}"\nversion="{forbidden.get("version", "0.1.0")}"\nedition="2024"\n')
                self.assertFalse(self.violations(self.inspect()))
                self.write('root/Cargo.toml', root_manifest + f'[dependencies]\nbanned={{package="{forbidden["name"]}",path="../forbidden"}}\n')
                self.assertTrue(self.violations(self.inspect()))

    def test_custody_js_and_native_storage_boundaries(self):
        rules = json.loads((HERE / 'cargo-dev-architecture.json').read_text())['rules']
        bridges = ('wasm-bindgen', 'js-sys', 'web-sys')
        native = ('oasis7_client_storage', 'oasis7_local_signer')
        for dependency in bridges + native:
            for indirect in (False, True):
                with self.subTest(key='custody-core', dependency=dependency, indirect=indirect):
                    self.rule = json.loads(json.dumps(next(r for r in rules if r['key'] == 'custody-core')))
                    self.rule['upstream'] = 'owner.md#boundary'
                    self.rule['profiles'] = [
                        dict(id=profile, target=target, default_features=False,
                             features=[], mode='production')
                        for profile, target in (('host', 'host'), ('wasm', 'wasm32-unknown-unknown'))]
                    self.rule['required_profiles'] = ['host', 'wasm']
                    name = self.rule['roots'][0]['name']
                    manifest = f'[package]\nname="{name}"\nversion="0.1.0"\nedition="2024"\n'
                    edge = f'[dependencies]\naliased={{package="{dependency}",path="../forbidden"}}\n'
                    self.write('root/Cargo.toml', manifest + (
                        '[dependencies]\nmiddle={path="../middle"}\n' if indirect else edge))
                    self.package('middle', edge if indirect else '')
                    self.write('forbidden/Cargo.toml',
                               f'[package]\nname="{dependency}"\nversion="0.1.0"\nedition="2024"\n')
                    failures = self.violations(self.inspect(builds=False))
                    self.assertTrue(failures)
                    self.assertEqual({r['profile']['id'] for r in failures if r['view'] == 'closure'},
                                     {'host', 'wasm'})
                    if not indirect:
                        self.assertTrue(any(r['view'] == 'declaration' for r in failures))

    def test_custody_roles_cover_wasm_and_reject_transitive_native_runtime(self):
        rules = json.loads((HERE / 'cargo-dev-architecture.json').read_text())['rules']
        self.rule = next(r for r in rules if r['key'] == 'custody-core')
        self.rule['upstream'] = 'owner.md#boundary'
        name = self.rule['roots'][0]['name']
        manifest = f'[package]\nname="{name}"\nversion="0.1.0"\nedition="2024"\n'
        self.write('root/Cargo.toml', manifest)
        report = self.inspect(builds=False)
        self.assertFalse(self.violations(report))
        targets = {r['profile']['id'] for r in report['results'] if r.get('view') == 'closure'}
        expected = {'host', 'unit-tests', 'wasm'}
        self.assertEqual(targets, expected)
        self.write('root/Cargo.toml', manifest + '[dependencies]\nmiddle={path="../middle"}\n')
        self.package('forbidden')
        self.write('forbidden/Cargo.toml',
                   '[package]\nname="oasis7_runtime"\nversion="0.1.0"\nedition="2024"\n')
        self.package('middle', '[dependencies]\nnative={package="oasis7_runtime",path="../forbidden"}\n')
        failures = self.violations(self.inspect(builds=False))
        self.assertEqual({r['profile']['id'] for r in failures if r['view'] == 'closure'}, expected)
        self.package('middle')
        self.package('forbidden')

    def test_registered_game_client_profiles_reject_transitive_dev_backend(self):
        rules = json.loads((HERE / 'cargo-dev-architecture.json').read_text(encoding='utf-8'))['rules']
        self.rule = next(r for r in rules if r['key'] == 'game-client')
        self.rule['upstream'] = 'owner.md#boundary'
        root_manifest = '[package]\nname="oasis7_game_client"\nversion="0.1.0"\nedition="2024"\n'
        self.write('root/Cargo.toml', root_manifest)
        self.write('forbidden/Cargo.toml', '[package]\nname="oasis7_runtime"\nversion="0.1.0"\nedition="2024"\n')
        self.package('middle', '[dependencies]\nruntime={package="oasis7_runtime",path="../forbidden"}\n')
        self.assertFalse(self.violations(self.inspect()))
        self.write('root/Cargo.toml', root_manifest + '[dev-dependencies]\nmiddle={path="../middle"}\n')
        failures = self.violations(self.inspect())
        self.assertTrue(any(r['view'] == 'closure' and r['profile']['mode'] == 'test'
                            for r in failures), failures)

    def test_violation_never_reports_closure_and_build_pass(self):
        self.package('root', '[dependencies]\nforbidden={path="../forbidden"}\n')
        report = self.inspect()
        self.assertTrue(self.violations(report))
        self.assertTrue(any(r['view'] == 'build' and r['status'] == 'pass' for r in report['results']))
        self.assertFalse(any(r.get('view') in ('closure', 'closure_and_build') and r['status'] == 'pass'
                             for r in report['results']))

    def test_production_only_test_boundary_still_builds_dev(self):
        self.package('root', '[dev-dependencies]\nforbidden={path="../forbidden"}\n')
        self.rule['profiles'][0]['mode'] = 'test'
        self.rule['test_kinds'] = ['normal', 'build']
        self.assertFalse(self.violations(self.inspect()))
        self.write('forbidden/src/lib.rs', 'compile_error!("dev must compile");')
        self.assertTrue(any(r['status'] == 'inspection_error' for r in self.inspect()['results']))
        self.write('forbidden/src/lib.rs', '')
        self.package('root', '[dependencies]\nforbidden={path="../forbidden"}\n')
        self.assertTrue(self.violations(self.inspect()))

    def test_trusted_graph_selection_tracks_features_dev_and_host_target(self):
        self.package('root', '[dependencies]\nmiddle={path="../middle",optional=true}\n'
                     '[features]\nenable=["dep:middle"]\n'
                     '[dev-dependencies]\nother={path="../other"}\n')
        self.rule['forbidden'] = [dict(name='absent')]
        self.rule['profiles'] += [dict(id='enabled', target='host', default_features=False,
                                      features=['enable'], mode='production'),
                                 dict(id='tests', target='host', default_features=False, features=[], mode='test')]
        self.rule['required_profiles'] = [p['id'] for p in self.rule['profiles']]
        self.command('cargo', 'generate-lockfile', '--offline')
        self.command('git', 'add', '.')
        self.command('git', '-c', 'user.email=fixture@example.invalid', '-c', 'user.name=Fixture', 'commit', '-qm', 'inputs')
        config = dict(revision=1, rules=[self.rule])
        def inspect(packages):
            plan = {'architecture': {'version': 1, 'mode': 'targeted', 'packages': packages, 'tested': 'HEAD'}}
            return checker.inspect(self.root, config, plan=plan)
        for package, expected in [('middle', {'enabled'}), ('other', {'tests'}), ('root', {'production','enabled','tests'}), ('forbidden', set())]:
            report = inspect([package])
            self.assertFalse(self.violations(report))
            built = {r['profile']['id'] for r in report['results'] if r.get('view') == 'build' and r['status'] == 'pass'}
            self.assertEqual(built, expected, report)
            self.assertEqual(report['timings']['graph_profiles'], 3)
        # Even a build exempted by trusted scope retains complete forbidden graph inspection.
        self.rule['forbidden'] = [dict(name='middle')]
        self.assertTrue(self.violations(inspect(['forbidden'])))
        diagnostic = checker.inspect(self.root, config, selected=['production'], plan={'architecture': {
            'version': 1, 'mode': 'targeted', 'packages': [], 'tested': 'HEAD'}})
        self.assertTrue(any(r['status'] == 'coverage_gap' for r in diagnostic['results']))
        self.assertEqual(checker.inspect(self.root, config, plan={})['timings']['build_profiles'], 3)

    def test_registry_retirement_contract_requires_both_committed_versions(self):
        self.write('.gitignore', '/target/\n')
        self.command('cargo', 'generate-lockfile', '--offline')
        field = 'architecture_registry_retirement_version'
        path = 'scripts/ci-required-scope.json'

        def commit(message):
            self.command('git', 'add', '.')
            self.command('git', '-c', 'user.email=fixture@example.invalid', '-c', 'user.name=Fixture',
                         'commit', '-qm', message)
            return self.command('git', 'rev-parse', 'HEAD').strip()

        self.write(path, '{}')
        legacy = commit('legacy')
        self.write(path, json.dumps({field: 1}))
        policy = commit('policy support')
        self.write('other/src/lib.rs', 'pub fn fixture() {}\n')
        tested = commit('tested support')
        plan = {
            'scope': 'targeted', 'execution_profile': 'pr-fast',
            'groups': ['baseline', 'rust_baseline', 'cargo_tooling_contracts'],
            'policy_sha': policy, 'source_sha': tested, 'tested_sha': tested,
            'windows_qualification': {'version': 1, 'mode': 'full', 'packages': []},
            'architecture': {'version': 1, 'mode': 'targeted', 'packages': ['other'],
                             'source': tested, 'tested': tested, 'registry_retirement_version': 1},
        }
        config = dict(revision=1, rules=[self.rule])

        def inspect(candidate, expected):
            report = checker.inspect(self.root, config, plan=candidate)
            self.assertEqual(report['evidence']['selection']['mode'], expected, report)
            self.assertFalse(self.violations(report))
            self.assertEqual(report['timings']['graph_profiles'], 1)
            self.assertEqual(report['timings']['build_profiles'], int(expected == 'full'))
            return report

        inspect(plan, 'targeted')
        for change in (
                {'registry_retirement_version': 2}, {'registry_retirement_version': True},
                {'packages': []}, {'packages': ['unknown']}, {'packages': ['other', 'other']},
                {'source': legacy}, {'tested': policy}, {'build_policy_version': 1}):
            with self.subTest(architecture=change):
                invalid = copy.deepcopy(plan)
                invalid['architecture'].update(change)
                inspect(invalid, 'full')
        for change in (
                {'policy_sha': legacy}, {'tested_sha': policy}, {'source_sha': legacy},
                {'scope': 'full'}, {'groups': ['rust_baseline']},
                {'windows_qualification': {'version': 1, 'mode': 'targeted', 'packages': ['other']}}):
            with self.subTest(plan=change):
                inspect({**plan, **change}, 'full')
        invalid = copy.deepcopy(plan)
        invalid.pop('windows_qualification')
        inspect(invalid, 'full')
        # Legacy plans without the new marker retain the old targeted semantics.
        old_plan = copy.deepcopy(plan)
        old_plan['architecture'].pop('registry_retirement_version')
        old_plan['policy_sha'] = legacy
        inspect(old_plan, 'targeted')
        # A supported policy cannot authorize a tested tree that lacks support.
        self.write(path, json.dumps({field: 2}))
        unsupported = commit('unsupported tested version')
        invalid = {**plan, 'source_sha': unsupported, 'tested_sha': unsupported,
                   'architecture': {**plan['architecture'], 'source': unsupported, 'tested': unsupported}}
        inspect(invalid, 'full')

    def test_exact_profile_check_dedup_preserves_graphs_and_failed_builds(self):
        self.write('.gitignore', '/target/\n')
        self.rule['profiles'] = [
            dict(id=name, target='host', default_features=defaults, features=[], mode=mode)
            for name, defaults, mode in (
                ('production', False, 'production'), ('production_alias', False, 'production'),
                ('tests', False, 'test'), ('tests_alias', False, 'test'),
                ('default', True, 'production'))]
        self.rule['required_profiles'] = [p['id'] for p in self.rule['profiles']]
        self.command('cargo', 'generate-lockfile', '--offline')
        self.command('git', 'add', '.')
        self.command('git', '-c', 'user.email=fixture@example.invalid', '-c', 'user.name=Fixture',
                     'commit', '-qm', 'clean profile inputs')
        report = self.inspect()
        rows = {r['profile']['id']: r for r in report['results'] if r.get('view') == 'build'}
        self.assertEqual(report['timings']['graph_profiles'], 5)
        self.assertEqual(report['timings']['build_profiles'], 3)
        self.assertEqual(report['timings']['deduplicated_build_profiles'], 2)
        for alias, original in (('production_alias', 'production'), ('tests_alias', 'tests')):
            self.assertEqual(rows[original]['status'], 'pass')
            self.assertEqual(rows[alias]['status'], 'covered_by_same_run')
            self.assertEqual(rows[alias]['covered_by']['profile'], original)
            self.assertEqual(rows[alias]['deferred_command'], rows[original]['command'])
        self.assertEqual(rows['default']['status'], 'pass')
        # Every profile still receives its own graph and policy check.
        self.assertEqual({r['profile']['id'] for r in report['results'] if r.get('view') == 'closure'},
                         set(self.rule['required_profiles']))
        self.write('root/src/lib.rs', '#[cfg(test)] compile_error!("broken test target");\n')
        self.command('git', 'add', 'root/src/lib.rs')
        self.command('git', '-c', 'user.email=fixture@example.invalid', '-c', 'user.name=Fixture',
                     'commit', '-qm', 'broken test input')
        failed = self.inspect()
        self.assertEqual({r['profile']['id'] for r in failed['results'] if r['status'] == 'inspection_error'},
                         {'tests', 'tests_alias'})
        self.assertEqual(failed['timings']['build_profiles'], 4)
        self.assertEqual(failed['timings']['deduplicated_build_profiles'], 1)


    def test_trusted_selection_preserves_target_conditions_and_host_build_tools(self):
        self.package('root', "[target.'cfg(windows)'.dependencies]\nmiddle={path=\"../middle\"}\n")
        self.rule['forbidden'] = [dict(name='absent')]
        self.rule['profiles'].append(dict(id='windows', target='x86_64-pc-windows-msvc',
                                         default_features=False, features=[], mode='production'))
        self.rule['required_profiles'].append('windows')
        def report():
            self.command('cargo', 'generate-lockfile', '--offline')
            self.command('git', 'add', '.')
            self.command('git', '-c', 'user.email=fixture@example.invalid', '-c', 'user.name=Fixture', 'commit', '-qm', 'inputs')
            return checker.inspect(self.root, dict(revision=1, rules=[self.rule]), builds=False,
                plan={'architecture': {'version': 1, 'mode': 'targeted', 'packages': ['middle'], 'tested': 'HEAD'}})
        host_windows = 'windows' in self.command('rustc', '-vV')
        required = {r['profile']['id']: r['build_required'] for r in report()['results'] if r.get('view') == 'closure'}
        self.assertEqual(required, {'production': host_windows, 'windows': True})
        self.package('root', '[build-dependencies]\nmiddle={path="../middle"}\n')
        self.write('root/build.rs', 'fn main() {}')
        required = {r['profile']['id']: r['build_required'] for r in report()['results'] if r.get('view') == 'closure'}
        self.assertEqual(required, {'production': True, 'windows': True})

    def test_unregistered_required_profile_is_gap(self):
        self.rule['required_profiles'].append('required-wasm')
        self.assertTrue(any(r['status'] == 'coverage_gap' for r in self.inspect()['results']))

    def test_host_cfg_build_tools_survive_foreign_target(self):
        self.package('root', '[build-dependencies]\nmiddle={path="../middle"}\n')
        self.write('root/build.rs', 'fn main() {}')
        host_unix = 'windows' not in self.command('rustc', '-vV')
        self.package('middle', "[target.'cfg(unix)'.dependencies]\nforbidden={path=\"../forbidden\"}\n")
        self.rule['profiles'][0]['target'] = 'wasm32-unknown-unknown'
        failures = self.violations(self.inspect(builds=False))
        self.assertEqual(bool(failures), host_unix)

    def test_cli_parse_lock_offline_and_tool_failures_are_nonzero(self):
        config = dict(revision=1, rules=[self.rule])
        self.write('rules.json', json.dumps(config))
        command = [sys.executable, str(HERE / 'cargo-dev-architecture.py'),
                   '--repo-root', str(self.root), '--rules', str(self.root / 'rules.json')]
        def check_error(env=None):
            result = subprocess.run(command, env=env, text=True, capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(json.loads(result.stdout)['results'][0]['status'], 'inspection_error')
        check_error()  # missing lock
        self.command('cargo', 'generate-lockfile', '--offline')
        self.write('rules.json', '{broken')
        check_error()
        self.write('rules.json', json.dumps(config))
        check_error(dict(os.environ, PATH=''))  # missing actual tool
        self.package('root', '[dependencies]\nmissing={path="../missing"}\n')
        check_error()  # real Cargo resolver error
        self.package('root', '[dependencies]\nnot_cached_5023="=999.0.0"\n')
        check_error()  # real offline resolution failure


class OrdinaryTargetBuildPolicy(unittest.TestCase):
    write = CargoBoundaries.write
    package = CargoBoundaries.package
    command = CargoBoundaries.command

    def setUp(self):
        CargoBoundaries.setUp(self)
        self.write('.gitignore', '/target/\n')
        self.runtime_manifest = ('[package]\nname="oasis7_runtime"\nversion="0.1.0"\nedition="2024"\n'
                                 '[features]\ndefault=[]\ntest_tier_required=[]\n')
        self.write('middle/Cargo.toml', self.runtime_manifest)
        self.write('middle/src/lib.rs', '#[cfg(test)] mod tests { #[test] fn fast_contract() { assert_eq!(2 + 2, 4); } }\n')
        self.write('other/Cargo.toml', '[package]\nname="oasis7_custody"\nversion="0.1.0"\nedition="2024"\n')
        self.consumer_manifest = ('[dependencies]\nruntime={package="oasis7_runtime",path="../middle"}\n'
                                  '[features]\ndefault=[]\nfull=[]\ntest-support=[]\nwasmtime=[]\n')
        self.package('root', self.consumer_manifest)
        self.rule['profiles'] = [
            dict(id='native', target='host', default_features=False, features=[], mode='production'),
            dict(id='full', target='host', default_features=True, features=['full'], mode='production'),
            dict(id='tests', target='host', default_features=False, features=['test-support'], mode='test'),
            dict(id='wasmtime', target='host', default_features=False, features=['wasmtime'], mode='production'),
            dict(id='wasm', target='wasm32-unknown-unknown', default_features=False, features=[], mode='production')]
        self.rule['required_profiles'] = [profile['id'] for profile in self.rule['profiles']]
        self.config = dict(revision=1, rules=[self.rule])
        self.commit()

    def commit(self):
        self.command('cargo', 'generate-lockfile', '--offline')
        self.command('git', 'add', 'Cargo.toml', 'Cargo.lock', '.gitignore', 'owner.md',
                     'root', 'middle', 'forbidden', 'other')
        self.command('git', '-c', 'user.email=fixture@example.invalid', '-c', 'user.name=Fixture',
                     'commit', '--allow-empty', '-qm', 'committed architecture inputs')
        self.sha = self.command('git', 'rev-parse', 'HEAD').strip()

    def plan(self):
        return dict(fast_plan_version=1, fast_execution_version=1, execution_profile='pr-fast', scope='targeted',
                    ordinary_execution='inline', ordinary_clippy_group='rust_baseline',
                    groups=['baseline', 'rust_baseline', 'oasis7_required'], rust_baseline_checks=[],
                    source_sha=self.sha, tested_sha=self.sha, policy_sha=self.sha, test_policy_changed=False,
                    fast_plan_exceptions=[], formal_suites=[], oasis7_required_wasm_packages=[],
                    oasis7_required_packages=['oasis7_runtime'], fast_test_inventory_version=1,
                    ordinary_fast_targets=[dict(package='oasis7_runtime', target_kind='lib',
                        target_name='oasis7_runtime', default_features=False,
                        features=['test_tier_required'], cases=['tests::fast_contract'])],
                    architecture=dict(version=1, mode='targeted', packages=['oasis7_runtime'],
                        base=self.sha, source=self.sha, tested=self.sha,
                        build_policy_version=1, build_policy='ordinary-targets'))

    def inspect(self, plan=None, **options):
        with patch.dict(os.environ, SOURCE_SHA=self.sha):
            return checker.inspect(self.root, self.config, plan=self.plan() if plan is None else plan, **options)

    def cli(self, plan, *args, **environment):
        self.write('rules.json', json.dumps(self.config))
        return subprocess.run([sys.executable, str(HERE / 'cargo-dev-architecture.py'), '--repo-root', str(self.root),
            '--rules', str(self.root / 'rules.json'), '--plan', json.dumps(plan), *args], text=True, capture_output=True,
            env=dict(os.environ, SOURCE_SHA=self.sha) | environment)

    def test_large_plan_file_crosses_shell_without_weakening_architecture_identity_or_coverage(self):
        plan = self.plan()
        plan['reasons'] = ["quoted ' \" \\\n$(touch transport-must-not-execute)\nPY\n" * 4000]
        selection = self.root / 'selection \'"\n.json'
        self.write('rules.json', json.dumps(self.config))
        def invoke(selected, *extra):
            selection.write_text(json.dumps(selected), encoding='utf-8')
            self.assertGreater(selection.stat().st_size, 128 * 1024)
            return subprocess.run(['bash', '-euc', 'exec "$@"', 'architecture-file-test',
                sys.executable, str(HERE / 'cargo-dev-architecture.py'), '--repo-root', str(self.root),
                '--rules', str(self.root / 'rules.json'), '--plan-file', str(selection), *extra],
                text=True, capture_output=True, cwd=self.root, env=dict(os.environ, SOURCE_SHA=self.sha))
        result = invoke(plan)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertFalse((self.root / 'transport-must-not-execute').exists())
        for change in ({'source_sha': '0' * 40}, {'execution_profile': 'unknown'},
                       {'groups': ['baseline', 'oasis7_required']},
                       {'fast_plan_exceptions': ['coverage must not be deferred']}):
            with self.subTest(change=change):
                result = invoke(plan | change)
                self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertEqual(json.loads(result.stdout)['results'][0]['status'], 'inspection_error')
        self.assertNotEqual(invoke(plan, '--plan', '{}').returncode, 0)

    def test_real_fast_target_passes_while_full_only_and_upper_consumer_errors_are_deferred(self):
        for source in ('#[cfg(feature="full")] compile_error!("full compatibility sentinel");\n',
                       'compile_error!("upper consumer compatibility sentinel");\n'):
            self.write('root/src/lib.rs', source)
            self.commit()
            fast = self.command('cargo', 'test', '--offline', '--locked', '-p', 'oasis7_runtime', '--lib',
                                '--no-default-features', '--features', 'test_tier_required')
            self.assertIn('1 passed', fast)
            report = self.inspect()
            self.assertEqual(report['timings']['graph_profiles'], 5)
            self.assertEqual(report['timings']['build_profiles'], 0)
            self.assertEqual(report['timings']['deferred_build_profiles'], 5)
            builds = [row for row in report['results'] if row.get('view') == 'build']
            self.assertEqual({row['status'] for row in builds}, {'deferred_to_full'})
            self.assertTrue(all(row['deferred_command'][:2] == ['cargo', 'check'] for row in builds))
            self.assertFalse(any(command[:2] == ['cargo', 'check'] for command in report['commands']))
            self.assertEqual(self.cli(self.plan()).returncode, 0)
            for profile in ('pr-fast', 'periodic-full', 'candidate-full'):
                full = self.plan()
                del full['architecture']['build_policy_version']
                del full['architecture']['build_policy']
                if profile != 'pr-fast':
                    full.update(execution_profile=profile, scope='explicit-full')
                    full['architecture'].update(mode='full', packages=[])
                    for key in ('fast_execution_version', 'ordinary_execution', 'ordinary_clippy_group'):
                        del full[key]
                report = self.inspect(full)
                with self.subTest(source=source, profile=profile):
                    self.assertEqual(report['timings']['build_profiles'], 5)
                    self.assertEqual(report['timings']['deferred_build_profiles'], 0)
                    self.assertTrue(any(row['status'] == 'inspection_error' and 'compatibility sentinel' in row['reason']
                                        for row in report['results']))
                    self.assertNotEqual(self.cli(full).returncode, 0)

    def test_every_graph_and_forbidden_declaration_remains_blocking(self):
        cases = ('normal', 'optional', 'target', 'build', 'transitive')
        for kind in cases:
            self.write('middle/Cargo.toml', self.runtime_manifest)
            self.package('root', self.consumer_manifest)
            if kind == 'transitive':
                self.write('middle/Cargo.toml', self.runtime_manifest + '[dependencies]\nforbidden={path="../forbidden"}\n')
            else:
                table = {'normal': '[dependencies]', 'optional': '[dependencies]',
                         'target': "[target.'cfg(target_arch = \"wasm32\")'.dependencies]",
                         'build': '[build-dependencies]'}[kind]
                addition = '\nrenamed={package="forbidden",path="../forbidden"' + (',optional=true' if kind == 'optional' else '') + '}\n'
                manifest = self.consumer_manifest.replace('[dependencies]', table + addition, 1) if kind in ('normal', 'optional') else self.consumer_manifest + table + addition
                self.package('root', manifest)
                if kind == 'build':
                    self.write('root/build.rs', 'fn main() {}\n')
            self.commit()
            report = self.inspect()
            with self.subTest(kind=kind):
                self.assertEqual(report['timings']['graph_profiles'], 5)
                failures = [row for row in report['results'] if row['status'] == 'violation']
                self.assertTrue(failures, report)
                self.assertTrue(any(row['view'] == ('closure' if kind == 'transitive' else 'declaration') for row in failures))
                self.assertEqual(report['timings']['build_profiles'], 0)
                self.assertNotEqual(self.cli(self.plan()).returncode, 0)

    def test_unknown_and_dirty_plans_preserve_real_compilation_and_diagnostics_keep_gaps(self):
        self.write('root/src/lib.rs', 'compile_error!("old matrix sentinel");\n')
        self.commit()
        for version in (None, 3):
            selected = self.plan()
            if version is None:
                del selected['architecture']['build_policy_version']
            else:
                selected['architecture']['build_policy_version'] = version
            report = self.inspect(selected)
            self.assertEqual(report['timings']['build_profiles'], 5)
            self.assertEqual(report['timings']['deferred_build_profiles'], 0)
            self.assertTrue(any(row['status'] == 'inspection_error' and 'old matrix sentinel' in row['reason']
                                for row in report['results']))
        self.write('root/src/lib.rs', 'compile_error!("dirty matrix sentinel");\n')
        report = self.inspect()
        self.assertEqual(report['evidence']['selection']['mode'], 'full')
        self.assertEqual(report['timings']['build_profiles'], 5)
        self.assertEqual(report['timings']['deferred_build_profiles'], 0)
        self.assertTrue(any(row['status'] == 'inspection_error' and 'dirty matrix sentinel' in row['reason'] for row in report['results']))
        self.commit()
        for args in (['--graphs-only'], ['--profile', 'native']):
            result = self.cli(self.plan(), *args)
            self.assertNotEqual(result.returncode, 0)
            self.assertTrue(any(row['status'] == 'coverage_gap' for row in json.loads(result.stdout)['results']))

    def test_artifact_mode_v2_defers_extra_profiles_and_rejects_incomplete_or_mixed_plans(self):
        self.write('scripts/ci-required-scope.json', json.dumps({
            'architecture_artifact_build_policy_version': 1,
            'oasis7_required_packages': ['oasis7_runtime', 'oasis7_chain_runtime'],
            'package_groups': {'root': ['node']},
        }))
        self.command('git', 'add', 'scripts/ci-required-scope.json')
        self.write('root/src/lib.rs', 'compile_error!("upper consumer deferred in v2");\n')
        self.commit()
        v2 = dict(
            fast_plan_version=1,
            execution_profile='pr-fast',
            scope='targeted',
            ordinary_artifact_partition_version=2,
            ordinary_artifact_delivery_version=2,
            ordinary_controls_in_rust_baseline_version=1,
            ordinary_clippy_group='rust_baseline',
            ordinary_wasm_group='rust_baseline',
            ordinary_partitions=['native-0', 'native-1', 'native-2', 'native-3'],
            groups=['baseline', 'rust_baseline', 'oasis7_required'],
            source_sha=self.sha,
            tested_sha=self.sha,
            policy_sha=self.sha,
            test_policy_changed=False,
            fast_plan_exceptions=[],
            formal_suites=[],
            oasis7_required_wasm_packages=[],
            oasis7_required_packages=['oasis7_runtime', 'oasis7_chain_runtime'],
            architecture=dict(
                version=1,
                mode='targeted',
                packages=['oasis7_runtime'],
                base=self.sha,
                source=self.sha,
                tested=self.sha,
                build_policy_version=2,
                build_policy='ordinary-targets',
            ),
        )
        report = self.inspect(v2)
        self.assertEqual(report['timings']['graph_profiles'], 5)
        self.assertEqual(report['timings']['build_profiles'], 0)
        self.assertEqual(report['timings']['deferred_build_profiles'], 5)
        self.assertEqual(self.cli(v2).returncode, 0)

        for bad in (
            {'ordinary_controls_in_rust_baseline_version': 2},
            {'ordinary_clippy_group': 'oasis7_required'},
            {'ordinary_wasm_group': 'oasis7_required'},
            {'ordinary_execution': 'inline'},
            {'fast_execution_version': 1},
            {'oasis7_required_packages': ['not_registered_package']},
            {'oasis7_required_packages': ['oasis7_chain_runtime']},
            {'oasis7_required_wasm_packages': ['oasis7_runtime']},
            {'test_policy_changed': True},
            {'scope': 'full'},
        ):
            with self.subTest(bad=bad), self.assertRaises(checker.InspectionError):
                self.inspect(v2 | bad)

        # Candidate scope edits cannot self-enrol v2 or lend unregistered packages when policy_sha lacks them.
        self.write('scripts/ci-required-scope.json', json.dumps({
            'oasis7_required_packages': ['oasis7_runtime'],
        }))
        self.command('git', 'add', 'scripts/ci-required-scope.json')
        self.commit()
        old_policy = self.sha
        self.write('scripts/ci-required-scope.json', json.dumps({
            'architecture_artifact_build_policy_version': 1,
            'oasis7_required_packages': ['oasis7_runtime', 'oasis7_chain_runtime'],
        }))
        self.command('git', 'add', 'scripts/ci-required-scope.json')
        self.commit()
        tampered = copy.deepcopy(v2)
        tampered.update(source_sha=self.sha, tested_sha=self.sha, policy_sha=old_policy)
        tampered['architecture'].update(base=old_policy, source=self.sha, tested=self.sha)
        with self.assertRaisesRegex(checker.InspectionError, 'trusted policy capability'):
            self.inspect(tampered)

    def test_mixed_custody_inputs_cannot_defer_even_when_other_fast_inputs_are_covered(self):
        selected = self.plan()
        selected['architecture']['packages'].append('oasis7_custody')
        with self.assertRaisesRegex(checker.InspectionError, 'every direct architecture input'):
            self.inspect(selected)
        del selected['architecture']['build_policy_version']
        report = self.inspect(selected)
        self.assertEqual(report['timings']['build_profiles'], 5)
        self.assertEqual(report['timings']['deferred_build_profiles'], 0)

    def native_consumer_plan(self):
        self.write('scripts/ci-required-scope.json', json.dumps({'package_groups': {
            'root': ['distfs', 'net', 'node'], 'oasis7_custody': ['net']}}))
        self.command('git', 'add', 'scripts/ci-required-scope.json')
        self.commit()
        plan = self.plan()
        plan['groups'].extend(['distfs', 'net', 'node'])
        plan['affected_packages'] = ['oasis7_runtime', 'root']
        plan['architecture']['consumer_groups'] = {group: ['root'] for group in ('distfs', 'net', 'node')}
        return plan

    def test_native_reverse_consumer_groups_preserve_all_graphs_and_required_jobs(self):
        selected = self.native_consumer_plan()
        report = self.inspect(selected)
        self.assertEqual(set(selected['groups']),
                         {'baseline', 'rust_baseline', 'oasis7_required', 'distfs', 'net', 'node'})
        self.assertEqual(report['timings']['graph_profiles'], 5)
        self.assertEqual(report['timings']['deferred_build_profiles'], 5)
        self.assertEqual(report['timings']['build_profiles'], 0)
        self.assertFalse(any(command[:2] == ['cargo', 'check'] for command in report['commands']))
        self.assertEqual(self.cli(selected).returncode, 0)

    def test_extra_group_proofs_reject_missing_unmapped_duplicate_and_nonconsumer_owners(self):
        original = self.native_consumer_plan()
        cases = [None, {}, {'net': ['root']},
                 {'distfs': ['root'], 'net': [], 'node': ['root']},
                 {'distfs': ['root'], 'net': ['root', 'root'], 'node': ['root']},
                 {'distfs': ['root'], 'net': ['missing'], 'node': ['root']},
                 {'distfs': ['root'], 'net': ['oasis7_custody'], 'node': ['root']},
                 {'distfs': ['root'], 'net': ['oasis7_runtime'], 'node': ['root']},
                 {'distfs': ['root'], 'net': ['root'], 'node': ['root'], 'workspace_support': ['root']}]
        for groups in cases:
            selected = copy.deepcopy(original)
            selected['architecture']['consumer_groups'] = groups
            selected['affected_packages'].extend(['missing', 'oasis7_custody'])
            with self.subTest(groups=groups), self.assertRaises(checker.InspectionError):
                self.inspect(selected)
        for removed in ('net', 'node', 'distfs', 'oasis7_required', 'rust_baseline'):
            selected = copy.deepcopy(original)
            selected['groups'].remove(removed)
            with self.subTest(removed=removed), self.assertRaises(checker.InspectionError):
                self.inspect(selected)
        selected = copy.deepcopy(original)
        selected['affected_packages'] = ['oasis7_runtime']
        with self.assertRaises(checker.InspectionError):
            self.inspect(selected)

    def test_native_consumer_proof_uses_pinned_policy_and_actual_cargo_edges(self):
        original = self.native_consumer_plan()
        policy = self.sha
        # A candidate policy cannot lend an absent BASE package/group mapping.
        self.write('scripts/ci-required-scope.json', json.dumps({'package_groups': {'root': ['consensus']}}))
        self.command('git', 'add', 'scripts/ci-required-scope.json')
        self.commit()
        selected = self.plan()
        selected['policy_sha'] = policy
        selected['groups'].append('consensus')
        selected['affected_packages'] = ['oasis7_runtime', 'root']
        selected['architecture']['consumer_groups'] = {'consensus': ['root']}
        with self.assertRaisesRegex(checker.InspectionError, 'consumer'):
            self.inspect(selected)

        # Keeping names in the plan does not preserve a removed dependency edge.
        self.package('root', '[features]\ndefault=[]\nfull=[]\ntest-support=[]\nwasmtime=[]\n')
        self.commit()
        selected = self.plan()
        selected['policy_sha'] = policy
        selected['groups'] = original['groups']
        selected['affected_packages'] = original['affected_packages']
        selected['architecture']['consumer_groups'] = original['architecture']['consumer_groups']
        with self.assertRaisesRegex(checker.InspectionError, 'consumer'):
            self.inspect(selected)

    def test_dirty_consumer_dependencies_restore_complete_profile_compilation(self):
        selected = self.native_consumer_plan()
        self.package('root', '[features]\ndefault=[]\nfull=[]\ntest-support=[]\nwasmtime=[]\n')
        self.command('cargo', 'generate-lockfile', '--offline')
        report = self.inspect(selected)
        self.assertEqual(report['evidence']['selection']['mode'], 'full')
        self.assertEqual(report['timings']['graph_profiles'], 5)
        self.assertEqual(report['timings']['build_profiles'], 5)
        self.assertEqual(report['timings']['deferred_build_profiles'], 0)

    def test_known_malformed_policy_and_identity_fail_before_any_deferral(self):
        invalid = [('architecture.build_policy_version', True), ('architecture.build_policy_version', '1'),
                   ('architecture.version', True), ('architecture.version', 2), ('architecture.mode', 'full'),
                   ('architecture.build_policy', 'graphs-only'), ('architecture.packages', []),
                   ('architecture.packages', ['oasis7_runtime', 'oasis7_runtime']),
                   ('architecture.source', '0' * 40), ('architecture.tested', '0' * 40),
                   ('source_sha', '0' * 40), ('tested_sha', '0' * 40),
                   ('groups', ['baseline', 'oasis7_required']), ('groups', ['baseline', 'rust_baseline']),
                   ('groups', ['baseline', 'rust_baseline', 'oasis7_required', 'workspace_support']),
                   ('ordinary_fast_targets', []), ('ordinary_clippy_group', 'other'),
                   ('ordinary_execution', 'artifact'), ('fast_execution_version', 2),
                   ('execution_profile', 'periodic-full'), ('scope', 'full'),
                   ('test_policy_changed', True), ('fast_plan_exceptions', ['necessary check']),
                   ('formal_suites', ['storage-recovery']), ('oasis7_required_wasm_packages', ['oasis7_viewer_runtime'])]
        for field, value in invalid:
            selected = self.plan()
            container, key = (selected['architecture'], field.split('.')[1]) if '.' in field else (selected, field)
            container[key] = value
            with self.subTest(field=field, value=value), self.assertRaises(checker.InspectionError):
                self.inspect(selected)
        for field in ('source_sha', 'tested_sha'):
            selected = self.plan()
            del selected[field]
            result = self.cli(selected)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(json.loads(result.stdout)['results'][0]['status'], 'inspection_error')
        selected = self.plan()
        selected['source_sha'] = selected['architecture']['source'] = '0' * 40
        with self.assertRaisesRegex(checker.InspectionError, 'identity mismatch: source'):
            self.inspect(selected)

    def test_preview_identity_uses_validated_source_env_and_unaffected_profiles_stay_unrequired(self):
        self.write('event.json', json.dumps({'pull_request': {'head': {'sha': 'f' * 40}}}))
        result = self.cli(self.plan(), GITHUB_EVENT_PATH=str(self.root / 'event.json'), GITHUB_WORKSPACE=str(self.root))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)['evidence']['source_sha'], self.sha)
        rule = copy.deepcopy(self.rule)
        rule.update(key='unaffected', roots=[dict(name='oasis7_custody', source=None)],
                    profiles=[dict(id='native', target='host', default_features=False, features=[], mode='production')],
                    required_profiles=['native'])
        self.config['rules'].append(rule)
        report = self.inspect()
        build = next(row for row in report['results'] if row['rule'] == 'unaffected' and row.get('view') == 'build')
        self.assertEqual(build['status'], 'not_required')
        self.assertEqual(report['timings']['graph_profiles'], 6)

    def test_artifact_mode_v4_covers_portable_wasm_and_extended_consumer_groups(self):
        self.write(
            'Cargo.toml',
            '[workspace]\nresolver="2"\nmembers=["root","middle","forbidden","other","leaf_wasm"]\n'
            '[workspace.dependencies]\nrenamed={package="forbidden",path="forbidden"}\n',
        )
        self.write(
            'other/Cargo.toml',
            '[package]\nname="oasis7_viewer_runtime"\nversion="0.1.0"\nedition="2024"\n'
            '[dependencies]\nruntime={package="oasis7_runtime",path="../middle"}\n',
        )
        self.write('other/src/lib.rs', '')
        self.write(
            'leaf_wasm/Cargo.toml',
            '[package]\nname="oasis7_agent_api"\nversion="0.1.0"\nedition="2024"\n',
        )
        self.write('leaf_wasm/src/lib.rs', '')
        self.write('scripts/ci-required-scope.json', json.dumps({
            'architecture_artifact_build_policy_version': 1,
            'oasis7_required_packages': [
                'oasis7_agent_api', 'oasis7_runtime', 'oasis7_chain_runtime', 'oasis7_viewer_runtime',
            ],
            'oasis7_required_wasm_packages': [
                'oasis7_agent_api', 'oasis7_viewer_codec', 'oasis7_viewer_runtime',
            ],
            'package_groups': {'root': ['node', 'pixel_world_bridge', 'viewer_js_required']},
        }))
        self.command('git', 'add', 'scripts/ci-required-scope.json', 'leaf_wasm')
        self.write('root/src/lib.rs', 'compile_error!("upper consumer deferred in v4");\n')
        self.commit()
        v4 = dict(
            fast_plan_version=1,
            execution_profile='pr-fast',
            scope='targeted',
            ordinary_artifact_partition_version=2,
            ordinary_artifact_delivery_version=2,
            ordinary_controls_in_rust_baseline_version=1,
            ordinary_clippy_group='rust_baseline',
            ordinary_wasm_group='rust_baseline',
            ordinary_partitions=['native-0', 'native-1', 'native-2', 'native-3'],
            groups=['baseline', 'rust_baseline', 'oasis7_required', 'node', 'pixel_world_bridge', 'viewer_js_required'],
            affected_packages=['oasis7_runtime', 'oasis7_viewer_runtime', 'root'],
            source_sha=self.sha,
            tested_sha=self.sha,
            policy_sha=self.sha,
            test_policy_changed=False,
            fast_plan_exceptions=[],
            formal_suites=[],
            oasis7_required_wasm_packages=['oasis7_viewer_runtime'],
            oasis7_required_packages=[
                'oasis7_agent_api', 'oasis7_runtime', 'oasis7_chain_runtime', 'oasis7_viewer_runtime',
            ],
            architecture=dict(
                version=1,
                mode='targeted',
                packages=['oasis7_runtime'],
                base=self.sha,
                source=self.sha,
                tested=self.sha,
                build_policy_version=4,
                build_policy='ordinary-targets',
                consumer_groups={
                    'node': ['root'],
                    'pixel_world_bridge': ['root'],
                    'viewer_js_required': ['root'],
                },
            ),
        )
        report = self.inspect(v4)
        self.assertEqual(report['timings']['graph_profiles'], 5)
        self.assertEqual(report['timings']['build_profiles'], 0)
        self.assertEqual(report['timings']['deferred_build_profiles'], 5)
        self.assertEqual(self.cli(v4).returncode, 0)

        for bad in (
            {'oasis7_required_wasm_packages': []},
            {'oasis7_required_wasm_packages': [], 'affected_packages': ['oasis7_runtime', 'root']},
            {
                'oasis7_required_wasm_packages': ['oasis7_agent_api'],
                'affected_packages': ['oasis7_agent_api', 'oasis7_runtime', 'root'],
            },
            {'oasis7_required_wasm_packages': ['oasis7_runtime']},
            {'oasis7_required_wasm_packages': ['oasis7_viewer_runtime', 'oasis7_viewer_codec']},
            {'ordinary_wasm_group': 'oasis7_required'},
            {
                'oasis7_required_wasm_packages': [],
                'affected_packages': ['oasis7_runtime', 'root'],
                'groups': ['baseline', 'rust_baseline', 'oasis7_required', 'node'],
                'architecture': dict(v4['architecture'], consumer_groups={'node': ['root']}),
            },
            {
                'groups': [*v4['groups'], 'workspace_support'],
                'architecture': dict(
                    v4['architecture'],
                    consumer_groups=v4['architecture']['consumer_groups'] | {'workspace_support': ['root']},
                ),
            },
            {
                'groups': [*v4['groups'], 'operational_contracts'],
                'architecture': dict(
                    v4['architecture'],
                    consumer_groups=v4['architecture']['consumer_groups'] | {'operational_contracts': ['root']},
                ),
            },
        ):
            with self.subTest(bad=bad), self.assertRaises(checker.InspectionError):
                self.inspect(v4 | bad)

    def test_artifact_mode_v5_accepts_standalone_support_reader_and_rejects_misuse(self):
        self.write(
            'Cargo.toml',
            '[workspace]\nresolver="2"\nmembers=["root","middle","forbidden","other","tools/action_seed_codegen"]\n'
            '[workspace.dependencies]\nrenamed={package="forbidden",path="forbidden"}\n',
        )
        self.write(
            'other/Cargo.toml',
            '[package]\nname="oasis7_viewer_runtime"\nversion="0.1.0"\nedition="2024"\n'
            '[dependencies]\nruntime={package="oasis7_runtime",path="../middle"}\n',
        )
        self.write('other/src/lib.rs', '')
        self.write(
            'tools/action_seed_codegen/Cargo.toml',
            '[package]\nname="action_seed_codegen"\nversion="0.1.0"\nedition="2024"\n',
        )
        self.write('tools/action_seed_codegen/src/lib.rs', 'pub fn codegen_check() -> bool { true }\n')
        scope_policy = {
            'architecture_artifact_build_policy_version': 1,
            'oasis7_required_packages': ['oasis7_runtime', 'oasis7_chain_runtime', 'oasis7_viewer_runtime'],
            'oasis7_required_wasm_packages': ['oasis7_viewer_runtime'],
            'workspace_support_profiles': ['action_seed_codegen'],
            'package_groups': {
                'root': ['node', 'workspace_support'],
                'action_seed_codegen': ['workspace_support'],
            },
        }
        self.write('scripts/ci-required-scope.json', json.dumps(scope_policy))
        self.command('git', 'add', 'scripts/ci-required-scope.json', 'tools/action_seed_codegen')
        self.commit()
        base_sha = self.sha

        self.write('middle/src/lib.rs', 'pub fn changed_ordinary() -> u8 { 2 }\n')
        self.write('root/src/lib.rs', 'compile_error!("upper consumer deferred in v5");\n')
        self.commit()

        v5 = dict(
            fast_plan_version=1,
            execution_profile='pr-fast',
            scope='targeted',
            ordinary_artifact_partition_version=2,
            ordinary_artifact_delivery_version=2,
            ordinary_controls_in_rust_baseline_version=1,
            ordinary_clippy_group='rust_baseline',
            ordinary_wasm_group='rust_baseline',
            ordinary_partitions=['native-0', 'native-1', 'native-2', 'native-3'],
            groups=['baseline', 'rust_baseline', 'oasis7_required', 'node', 'workspace_support'],
            workspace_support_profiles=['action_seed_codegen'],
            affected_packages=['action_seed_codegen', 'oasis7_runtime', 'oasis7_viewer_runtime', 'root'],
            source_sha=self.sha,
            tested_sha=self.sha,
            policy_sha=base_sha,
            test_policy_changed=False,
            fast_plan_exceptions=[],
            formal_suites=[],
            risk_test_inventory_version=1,
            ordinary_risk_targets=[dict(
                package='oasis7_runtime',
                target_kind='test',
                target_name='incremental_full_scales',
                default_features=True,
                features=['test_tier_full'],
                cases=['scale_case'],
            )],
            oasis7_required_wasm_packages=['oasis7_viewer_runtime'],
            oasis7_required_packages=['oasis7_runtime', 'oasis7_chain_runtime', 'oasis7_viewer_runtime'],
            architecture=dict(
                version=1,
                mode='targeted',
                packages=['action_seed_codegen', 'oasis7_runtime'],
                base=base_sha,
                source=self.sha,
                tested=self.sha,
                build_policy_version=5,
                build_policy='ordinary-targets',
                consumer_groups={
                    'node': ['root'],
                    'workspace_support': ['action_seed_codegen', 'root'],
                },
            ),
        )
        report = self.inspect(v5)
        self.assertEqual(report['evidence']['selection']['build_policy'], 'ordinary-targets')
        self.assertEqual(report['evidence']['selection']['test_profile_tiering'], 'complete')
        self.assertEqual(report['timings']['graph_profiles'], 5)
        self.assertEqual(report['timings']['build_profiles'], 0)
        self.assertEqual(report['timings']['deferred_build_profiles'], 5)
        self.assertEqual(self.cli(v5).returncode, 0)

        for bad in (
            {'workspace_support_profiles': []},
            {
                'groups': ['baseline', 'rust_baseline', 'oasis7_required', 'node'],
                'architecture': dict(v5['architecture'], consumer_groups={'node': ['root']}),
            },
            {
                'architecture': dict(
                    v5['architecture'],
                    consumer_groups={'node': ['action_seed_codegen'], 'workspace_support': ['action_seed_codegen']},
                ),
            },
            {
                'architecture': dict(
                    v5['architecture'],
                    test_profile_tiering_version=1,
                    test_profile_tiering='defer-full-tests',
                ),
            },
            {
                'groups': [*v5['groups'], 'scenario_regression'],
                'architecture': dict(
                    v5['architecture'],
                    consumer_groups=v5['architecture']['consumer_groups'] | {'scenario_regression': ['root']},
                ),
            },
        ):
            with self.subTest(bad=bad), self.assertRaises(checker.InspectionError):
                self.inspect(v5 | bad)

        retired_v5 = v5 | {'architecture': dict(v5['architecture'], registry_retirement_version=1)}
        retired_v5_report = self.inspect(retired_v5)
        self.assertEqual(retired_v5_report['evidence']['selection']['mode'], 'full')
        self.assertEqual(retired_v5_report['timings']['deferred_build_profiles'], 0)
        self.assertNotEqual(self.cli(retired_v5).returncode, 0)

        # Reject if the inferred support reader is an architecture rule root.
        root_rule = dict(
            key='support-root',
            upstream='owner.md#fixture',
            roots=[dict(name='action_seed_codegen', source=None)],
            forbidden=[dict(name='forbidden', source=None)],
            kinds=['normal', 'build'],
            declaration_kinds=['normal', 'build', 'dev'],
            allows=[],
            exceptions=[],
            profiles=[dict(id='native', target='host', default_features=False, features=[], mode='production')],
            required_profiles=['native'],
        )
        self.config['rules'].append(root_rule)
        try:
            with self.assertRaisesRegex(checker.InspectionError, 'standalone support coverage'):
                self.inspect(v5)
        finally:
            self.config['rules'].pop()

        # Reject if direct ordinary input itself is registered as a support profile in BASE policy.
        support_ord_policy = dict(scope_policy, workspace_support_profiles=['action_seed_codegen', 'oasis7_runtime'])
        self.write('scripts/ci-required-scope.json', json.dumps(support_ord_policy))
        self.command('git', 'add', 'scripts/ci-required-scope.json')
        self.commit()
        bad_policy_plan = copy.deepcopy(v5)
        bad_policy_plan.update(source_sha=self.sha, tested_sha=self.sha, policy_sha=self.sha)
        bad_policy_plan['architecture'].update(base=self.sha, source=self.sha, tested=self.sha)
        with self.assertRaisesRegex(checker.InspectionError, 'direct ordinary architecture input'):
            self.inspect(bad_policy_plan)

        # Restore policy, then reject if the inferred support package directory was directly modified.
        self.write('scripts/ci-required-scope.json', json.dumps(scope_policy))
        self.command('git', 'add', 'scripts/ci-required-scope.json')
        self.commit()
        clean_base = self.sha
        self.write('tools/action_seed_codegen/src/lib.rs', 'pub fn codegen_check() -> bool { false }\n')
        self.command('git', 'add', 'tools/action_seed_codegen')
        self.commit()
        edited_support_sha = self.sha
        direct_edit_plan = copy.deepcopy(v5)
        direct_edit_plan.update(source_sha=edited_support_sha, tested_sha=edited_support_sha, policy_sha=clean_base)
        direct_edit_plan['architecture'].update(base=clean_base, source=edited_support_sha, tested=edited_support_sha)
        with self.assertRaisesRegex(checker.InspectionError, 'direct package directory changes'):
            self.inspect(direct_edit_plan)

        # Advancing architecture.base to source_sha cannot bypass policy_sha ancestry check.
        tampered_base_plan = copy.deepcopy(direct_edit_plan)
        tampered_base_plan['architecture']['base'] = edited_support_sha
        with self.assertRaisesRegex(checker.InspectionError, 'ancestry mismatch'):
            self.inspect(tampered_base_plan)

        # Rolling architecture.base back to an older ancestor cannot hide a revert since policy_sha.
        self.write('tools/action_seed_codegen/src/lib.rs', 'pub fn codegen_check() -> bool { true }\n')
        self.command('git', 'add', 'tools/action_seed_codegen')
        self.commit()
        reverted_sha = self.sha
        revert_hide_plan = copy.deepcopy(v5)
        revert_hide_plan.update(source_sha=reverted_sha, tested_sha=reverted_sha, policy_sha=edited_support_sha)
        revert_hide_plan['architecture'].update(base=clean_base, source=reverted_sha, tested=reverted_sha)
        with self.assertRaisesRegex(checker.InspectionError, 'direct package directory changes'):
            self.inspect(revert_hide_plan)

        # Legitimate 2-parent PR merge commit succeeds when main (not the PR) edited action_seed_codegen after fork.
        fork_base = self.sha
        self.write('middle/src/lib.rs', 'pub fn changed_ordinary() -> u8 { 99 }\n')
        self.commit()
        pr_source = self.sha
        self.command('git', 'checkout', '-q', fork_base)
        self.write('tools/action_seed_codegen/src/lib.rs', 'pub fn main_only_change() -> bool { true }\n')
        self.command('git', 'add', 'tools/action_seed_codegen')
        self.commit()
        main_target = self.sha
        self.command(
            'git', '-c', 'user.email=fixture@example.invalid', '-c', 'user.name=Fixture',
            'merge', '--no-ff', '-qm', 'simulated GitHub PR merge', pr_source,
        )
        self.sha = self.command('git', 'rev-parse', 'HEAD').strip()
        pr_merge_plan = copy.deepcopy(v5)
        pr_merge_plan.update(source_sha=pr_source, tested_sha=self.sha, policy_sha=main_target)
        pr_merge_plan['architecture'].update(base=main_target, source=pr_source, tested=self.sha)
        with patch.dict(os.environ, SOURCE_SHA=pr_source):
            merge_report = checker.inspect(self.root, self.config, plan=pr_merge_plan)
        self.assertEqual(merge_report['timings']['build_profiles'], 0)
        self.assertEqual(merge_report['timings']['deferred_build_profiles'], 5)

        # Reject if the inferred support reader has any reverse Cargo consumer (with clean support directory).
        clean_after_merge = self.sha
        self.package(
            'root',
            self.consumer_manifest.replace(
                '[dependencies]\n',
                '[dependencies]\naction_seed_codegen={path="../tools/action_seed_codegen"}\n',
                1,
            ),
        )
        self.commit()
        consumer_plan = copy.deepcopy(v5)
        consumer_plan.update(source_sha=self.sha, tested_sha=self.sha, policy_sha=clean_after_merge)
        consumer_plan['architecture'].update(base=clean_after_merge, source=self.sha, tested=self.sha)
        with self.assertRaisesRegex(checker.InspectionError, 'reverse consumers'):
            self.inspect(consumer_plan)

    def test_profile_tiering_defers_only_full_and_non_input_test_support_builds(self):
        self.package(
            'root',
            '[dependencies]\nruntime={package="oasis7_runtime",path="../middle"}\n'
            '[features]\ndefault=[]\nfull=[]\ntest_tier_required=[]\ntest_tier_full=["test_tier_required"]\n'
            'test-support=[]\n',
        )
        self.rule['profiles'] = [
            dict(id='native', target='host', default_features=False, features=[], mode='production'),
            dict(id='full_prod', target='host', default_features=True, features=['full'], mode='production'),
            dict(id='test_required', target='host', default_features=False, features=['test_tier_required'], mode='test'),
            dict(id='test_full', target='host', default_features=True, features=['test_tier_full'], mode='test'),
            dict(id='test_support', target='host', default_features=False, features=['test-support'], mode='test'),
        ]
        self.rule['required_profiles'] = [p['id'] for p in self.rule['profiles']]
        self.write(
            'root/src/lib.rs',
            'pub fn prod_ok() -> u8 { 1 }\n'
            '#[cfg(all(test, feature = "test_tier_full"))] compile_error!("deferred full test sentinel");\n'
            '#[cfg(all(test, feature = "test-support"))] compile_error!("conditional test-support sentinel");\n',
        )
        self.write('scripts/ci-required-scope.json', json.dumps({
            'architecture_artifact_build_policy_version': 1,
            'ordinary_artifact_partition_version': 2,
            'ordinary_controls_in_rust_baseline_version': 1,
            'oasis7_required_packages': ['oasis7_runtime'],
        }))
        self.command('git', 'add', 'scripts/ci-required-scope.json')
        self.commit()

        plan = dict(
            fast_plan_version=1,
            execution_profile='pr-fast',
            scope='targeted',
            groups=['baseline', 'rust_baseline', 'workspace_support'],
            workspace_support_profiles=['oasis7_runtime'],
            affected_packages=['oasis7_runtime', 'root'],
            oasis7_required_packages=[],
            oasis7_required_wasm_packages=[],
            source_sha=self.sha,
            tested_sha=self.sha,
            policy_sha=self.sha,
            test_policy_changed=False,
            fast_plan_exceptions=[],
            formal_suites=[],
            architecture=dict(
                version=1,
                mode='targeted',
                packages=['oasis7_runtime'],
                base=self.sha,
                source=self.sha,
                tested=self.sha,
                test_profile_tiering_version=1,
                test_profile_tiering='defer-full-tests',
            ),
        )
        # Non-input downstream root: production + test_required compile; test_full and test_support defer.
        report = self.inspect(plan)
        self.assertEqual(report['evidence']['selection']['build_policy'], 'profile-matrix')
        self.assertEqual(report['evidence']['selection']['test_profile_tiering'], 'defer-full-tests')
        self.assertEqual(report['timings']['graph_profiles'], 5)
        self.assertEqual(report['timings']['build_profiles'], 3)
        self.assertEqual(report['timings']['deferred_build_profiles'], 2)
        builds = {row['profile']['id']: row for row in report['results'] if row.get('view') == 'build'}
        self.assertEqual(builds['native']['status'], 'pass')
        self.assertEqual(builds['full_prod']['status'], 'pass')
        self.assertEqual(builds['test_required']['status'], 'pass')
        self.assertEqual(builds['test_full']['status'], 'deferred_to_full')
        self.assertEqual(builds['test_support']['status'], 'deferred_to_full')
        self.assertEqual(builds['test_full']['build_policy'], 'defer-full-tests')
        self.assertEqual(self.cli(plan).returncode, 0)

        # Direct input root: test_support on root MUST compile and catch its compile_error!, while test_full defers.
        direct_root_plan = copy.deepcopy(plan)
        direct_root_plan['architecture']['packages'] = ['root']
        direct_fail = self.inspect(direct_root_plan)
        self.assertTrue(any(
            row['status'] == 'inspection_error' and 'conditional test-support sentinel' in row['reason']
            for row in direct_fail['results']
        ))
        self.write(
            'root/src/lib.rs',
            'pub fn prod_ok() -> u8 { 1 }\n'
            '#[cfg(all(test, feature = "test_tier_full"))] compile_error!("deferred full test sentinel");\n',
        )
        self.commit()
        for target_plan in (plan, direct_root_plan):
            target_plan.update(source_sha=self.sha, tested_sha=self.sha, policy_sha=self.sha)
            target_plan['architecture'].update(base=self.sha, source=self.sha, tested=self.sha)
        direct_ok = self.inspect(direct_root_plan)
        self.assertEqual(direct_ok['timings']['build_profiles'], 4)
        self.assertEqual(direct_ok['timings']['deferred_build_profiles'], 1)
        direct_builds = {row['profile']['id']: row for row in direct_ok['results'] if row.get('view') == 'build'}
        self.assertEqual(direct_builds['test_support']['status'], 'pass')
        self.assertEqual(direct_builds['test_full']['status'], 'deferred_to_full')

        # Unknown future integer version and incompatible registry_retirement_version fall back to full matrix.
        for fallback_arch in (
            dict(plan['architecture'], test_profile_tiering_version=2),
            dict(plan['architecture'], registry_retirement_version=1),
        ):
            fallback = self.inspect(plan | {'architecture': fallback_arch})
            self.assertEqual(fallback['evidence']['selection']['test_profile_tiering'], 'complete')
            self.assertEqual(fallback['timings']['deferred_build_profiles'], 0)
            self.assertTrue(any(
                row['status'] == 'inspection_error' and 'deferred full test sentinel' in row['reason']
                for row in fallback['results']
            ))

        # Fail-closed validation on tampered / incompatible plans.
        for bad in (
            {'test_policy_changed': True},
            {'fast_plan_exceptions': ['manifest changed']},
            {'formal_suites': ['world-history']},
            {'scope': 'full'},
            {'execution_profile': 'periodic-full'},
            {'groups': ['baseline']},
            {'architecture': {k: v for k, v in plan['architecture'].items() if k != 'test_profile_tiering_version'}},
            {'architecture': dict(plan['architecture'], test_profile_tiering_version=True)},
            {'architecture': dict(plan['architecture'], test_profile_tiering='ordinary-targets')},
            {'architecture': dict(plan['architecture'], build_policy='ordinary-targets')},
            {'architecture': dict(plan['architecture'], packages=[])},
        ):
            with self.subTest(bad=bad), self.assertRaises(checker.InspectionError):
                self.inspect(plan | bad)


    def test_deduplicates_only_exact_covered_builds_and_preserves_non_default_cfg_rs_only_changes(self):
        # Simulate a .rs-only edit in non-default cfg branches (without touching Cargo.toml)
        # where ordinary_targets is False (e.g., scope='full' or test_policy_changed=True).
        self.write(
            'middle/Cargo.toml',
            '[package]\nname="oasis7_runtime"\nversion="0.1.0"\nedition="2024"\n'
            '[features]\ndefault=["wasmtime"]\nwasmtime=[]\ntest_tier_required=[]\ntest_tier_full=[]\n'
            '[dependencies]\n',
        )
        self.write(
            'middle/src/lib.rs',
            '#[cfg(not(feature = "wasmtime"))]\npub fn non_default_cfg() -> u8 { 1 }\n'
            '#[cfg(feature = "wasmtime")]\npub fn default_cfg() -> u8 { 1 }\n'
            '#[cfg(all(feature = "test_tier_full", not(feature = "test_tier_required")))]\n'
            'pub fn full_only_cfg() -> u8 { 1 }\n',
        )
        self.write('scripts/ci-required-scope.json', json.dumps({'oasis7_required_packages': ['oasis7_runtime']}))
        self.command('git', 'add', 'scripts/ci-required-scope.json')
        self.rule['roots'] = [dict(name='oasis7_runtime', source=None)]
        self.rule['profiles'] = [
            dict(id='native', target='host', default_features=True, features=[], mode='production'),
            dict(id='lightweight', target='host', default_features=False, features=[], mode='production'),
            dict(id='test_tier_required', target='host', default_features=True, features=['test_tier_required'], mode='test'),
            dict(id='test_tier_full', target='host', default_features=True, features=['test_tier_full'], mode='test'),
        ]
        self.rule['required_profiles'] = ['native', 'lightweight', 'test_tier_required', 'test_tier_full']
        self.commit()
        plan = dict(
            fast_plan_version=1,
            execution_profile='pr-fast',
            scope='full',
            ordinary_artifact_partition_version=1,
            ordinary_artifact_delivery_version=1,
            ordinary_controls_in_rust_baseline_version=1,
            ordinary_clippy_group='rust_baseline',
            ordinary_wasm_group='rust_baseline',
            ordinary_partitions=['runtime', 'component-libs', 'integrations-0', 'integrations-1'],
            groups=['baseline', 'rust_baseline', 'oasis7_required'],
            affected_packages=['oasis7_runtime'],
            oasis7_required_packages=['oasis7_runtime'],
            oasis7_required_wasm_packages=[],
            source_sha=self.sha,
            tested_sha=self.sha,
            policy_sha=self.sha,
            test_policy_changed=False,
            fast_plan_exceptions=[],
            formal_suites=[],
            architecture=dict(
                version=1,
                mode='targeted',
                packages=['oasis7_runtime'],
                base=self.sha,
                source=self.sha,
                tested=self.sha,
            ),
        )
        # When test_policy_changed=False, candidate builds ('test_tier_required',),
        # so test_tier_required IS deduplicated as covered_by_same_run.
        report = self.inspect(plan)
        by_profile = {row['profile']['id']: row for row in report['results'] if row.get('view') == 'build'}
        self.assertEqual(by_profile['test_tier_required']['status'], 'covered_by_same_run')
        self.assertEqual(by_profile['test_tier_full']['status'], 'pass')
        self.assertEqual(by_profile['lightweight']['status'], 'pass')
        self.assertEqual(by_profile['native']['status'], 'pass')
        self.assertEqual(report['timings']['deduplicated_build_profiles'], 1)
        self.assertEqual(report['timings']['build_profiles'], 3)
        self.assertEqual(self.cli(plan).returncode, 0)

        # P2: When test_policy_changed=True on a package with test_tier_required, test_tier_full,
        # and wasmtime, candidate builds ('test_tier_full', 'test_tier_required', 'wasmtime').
        # Therefore test_tier_full-only profile is NOT deduplicated (stays pass).
        expanded_plan = dict(plan, test_policy_changed=True)
        expanded_report = self.inspect(expanded_plan)
        expanded_by_profile = {row['profile']['id']: row for row in expanded_report['results'] if row.get('view') == 'build'}
        self.assertEqual(expanded_by_profile['test_tier_full']['status'], 'pass')
        self.assertEqual(expanded_by_profile['test_tier_required']['status'], 'pass')
        self.assertEqual(expanded_by_profile['lightweight']['status'], 'pass')
        self.assertEqual(expanded_by_profile['native']['status'], 'pass')
        self.assertEqual(expanded_report['timings']['deduplicated_build_profiles'], 0)
        self.assertEqual(expanded_report['timings']['build_profiles'], 4)
        self.assertEqual(self.cli(expanded_plan).returncode, 0)

        # Inject a compile error ONLY in #[cfg(all(feature = "test_tier_full", not(feature = "test_tier_required")))]
        # and in #[cfg(not(feature = "wasmtime"))] (pure .rs edit, Cargo.toml untouched):
        # test_tier_full and lightweight MUST both catch them!
        self.write(
            'middle/src/lib.rs',
            '#[cfg(not(feature = "wasmtime"))]\npub fn non_default_cfg() -> u8 { broken_symbol }\n'
            '#[cfg(feature = "wasmtime")]\npub fn default_cfg() -> u8 { 1 }\n'
            '#[cfg(all(feature = "test_tier_full", not(feature = "test_tier_required")))]\n'
            'pub fn full_only_cfg() -> u8 { broken_full_only_symbol }\n',
        )
        self.commit()
        expanded_plan['source_sha'] = expanded_plan['tested_sha'] = expanded_plan['architecture']['source'] = expanded_plan['architecture']['tested'] = self.sha
        failing = self.inspect(expanded_plan)
        failing_profiles = {row['profile']['id'] for row in failing['results'] if row['status'] == 'inspection_error'}
        self.assertIn('lightweight', failing_profiles)
        self.assertIn('test_tier_full', failing_profiles)

    def test_full_tier_deferral_requires_known_versioned_contract(self):
        self.write(
            'middle/Cargo.toml',
            '[package]\nname="oasis7_runtime"\nversion="0.1.0"\nedition="2024"\n'
            '[features]\ndefault=["wasmtime"]\nwasmtime=[]\ntest_tier_required=[]\ntest_tier_full=[]\n'
            '[dependencies]\n',
        )
        self.write(
            'middle/src/lib.rs',
            '#[cfg(not(feature = "wasmtime"))]\npub fn non_default_cfg() -> u8 { 1 }\n'
            '#[cfg(feature = "wasmtime")]\npub fn default_cfg() -> u8 { 1 }\n'
            '#[cfg(all(feature = "test_tier_full", not(feature = "test_tier_required")))]\n'
            'pub fn full_only_cfg() -> u8 { 1 }\n',
        )
        self.write('scripts/ci-required-scope.json',
                   json.dumps({'oasis7_required_packages': ['oasis7_runtime', 'oasis7_chain_runtime'],
                               'architecture_artifact_build_policy_version': 1,
                               'ordinary_artifact_partition_version': 2,
                               'ordinary_controls_in_rust_baseline_version': 1}))
        self.command('git', 'add', 'scripts/ci-required-scope.json')
        self.rule['roots'] = [dict(name='oasis7_runtime', source=None)]
        self.rule['profiles'] = [
            dict(id='native', target='host', default_features=True, features=[], mode='production'),
            dict(id='lightweight', target='host', default_features=False, features=[], mode='production'),
            dict(id='test_tier_required', target='host', default_features=True, features=['test_tier_required'], mode='test'),
            dict(id='test_tier_full', target='host', default_features=True, features=['test_tier_full'], mode='test'),
        ]
        self.rule['required_profiles'] = ['native', 'lightweight', 'test_tier_required', 'test_tier_full']
        self.commit()
        targeted_plan = dict(
            fast_plan_version=1,
            execution_profile='pr-fast',
            scope='targeted',
            ordinary_artifact_partition_version=2,
            ordinary_artifact_delivery_version=2,
            ordinary_controls_in_rust_baseline_version=1,
            ordinary_clippy_group='rust_baseline',
            ordinary_wasm_group='rust_baseline',
            ordinary_partitions=['native-0', 'native-1', 'native-2', 'native-3'],
            groups=['baseline', 'rust_baseline', 'oasis7_required'],
            affected_packages=['oasis7_runtime'],
            oasis7_required_packages=['oasis7_runtime', 'oasis7_chain_runtime'],
            oasis7_required_wasm_packages=[],
            source_sha=self.sha,
            tested_sha=self.sha,
            policy_sha=self.sha,
            test_policy_changed=False,
            fast_plan_exceptions=[],
            formal_suites=[],
            architecture=dict(
                version=1,
                mode='targeted',
                packages=['oasis7_runtime'],
                base=self.sha,
                source=self.sha,
                tested=self.sha,
                test_profile_tiering_version=1,
                test_profile_tiering='defer-full-tests',
            ),
        )
        report = self.inspect(targeted_plan)
        self.assertEqual(report['evidence']['selection']['build_policy'], 'profile-matrix')
        by_build = {row['profile']['id']: row for row in report['results'] if row.get('view') == 'build'}
        by_graph = {row['profile']['id']: row for row in report['results'] if row.get('view') == 'closure'}
        self.assertEqual(by_graph['test_tier_full']['status'], 'pass')
        self.assertEqual(by_build['test_tier_required']['status'], 'covered_by_same_run')
        self.assertEqual(by_build['test_tier_full']['status'], 'deferred_to_full')
        self.assertEqual(by_build['test_tier_full']['build_policy'], 'defer-full-tests')
        self.assertEqual(by_build['lightweight']['status'], 'pass')
        self.assertEqual(by_build['native']['status'], 'pass')
        self.assertEqual(report['timings']['deduplicated_build_profiles'], 1)
        self.assertEqual(report['timings']['deferred_build_profiles'], 1)
        self.assertEqual(report['timings']['build_profiles'], 2)
        self.assertEqual(self.cli(targeted_plan).returncode, 0)

        # Older plans and unknown future tiering versions cannot borrow the
        # removed unversioned full-tier exemption, even when ordinary groups
        # and same-run build identities otherwise qualify.
        for version in (None, 2):
            with self.subTest(version=version):
                fallback = copy.deepcopy(targeted_plan)
                if version is None:
                    fallback['architecture'].pop('test_profile_tiering_version')
                    fallback['architecture'].pop('test_profile_tiering')
                else:
                    fallback['architecture']['test_profile_tiering_version'] = version
                report = self.inspect(fallback)
                builds = {row['profile']['id']: row for row in report['results']
                          if row.get('view') == 'build'}
                self.assertEqual(builds['test_tier_full']['status'], 'pass')
                self.assertEqual(report['timings']['deferred_build_profiles'], 0)
                self.assertEqual(report['evidence']['selection']['test_profile_tiering'], 'complete')

        # Full-tier feature names on a production profile never authorize
        # test deferral, even under the supported version.
        self.rule['profiles'][-1]['mode'] = 'production'
        production = self.inspect(targeted_plan)
        builds = {row['profile']['id']: row for row in production['results']
                  if row.get('view') == 'build'}
        self.assertEqual(builds['test_tier_full']['status'], 'pass')
        self.assertEqual(production['timings']['deferred_build_profiles'], 0)



class WorkspaceFeatureInventory(unittest.TestCase):
    def fixture(self, root):
        def package(name, directory, features=None, dependencies=None):
            return {'id': f'path+file://{root}/{directory}#{name}@0.1.0',
                    'name': name, 'manifest_path': str(root / directory / 'Cargo.toml'),
                    'features': features or {}, 'dependencies': dependencies or []}
        dep = {'name': 'foundation', 'path': str(root / 'crates/foundation'),
               'rename': 'foundation_alias', 'kind': 'dev',
               'target': 'cfg(unix)', 'optional': True,
               'uses_default_features': False, 'features': ['schema']}
        foreign = dict(dep, path=None, rename='registry_foundation')
        tool = package('tool', 'tools/tool',
                       {'default': [], 'support': ['foundation_alias?/schema']},
                       [dep, foreign])
        foundation = package('foundation', 'crates/foundation', {'schema': []})
        return {'workspace_members': [tool['id'], foundation['id']],
                'packages': [tool, foundation]}

    def test_exact_normalized_members_and_edges(self):
        root = Path('/tmp/oasis7-feature-fixture')
        inventory = checker.feature_inventory(root, self.fixture(root))
        facts = inventory['facts']
        edge = ['tool', 'tools/tool/Cargo.toml', 'foundation',
                'crates/foundation/Cargo.toml', 'dev', 'cfg(unix)', 'foundation_alias']
        self.assertIn(['feature', 'tool', 'tools/tool/Cargo.toml', 'default'], facts)
        self.assertIn(['feature-token', 'tool', 'tools/tool/Cargo.toml',
                       'support', 'foundation_alias?/schema'], facts)
        self.assertIn(['internal-optional', *edge], facts)
        self.assertIn(['internal-no-default', *edge], facts)
        self.assertIn(['internal-dependency-feature', *edge, 'schema'], facts)
        self.assertFalse(any('registry_foundation' in row for row in facts))
        self.assertEqual(inventory, checker.feature_inventory(
            Path('/tmp/other-checkout'), self.fixture(Path('/tmp/other-checkout'))))

    def test_expansion_is_not_authorized_by_removal_or_same_name(self):
        root = Path('/tmp/oasis7-feature-fixture')
        metadata = self.fixture(root)
        baseline = checker.feature_inventory(root, metadata)
        metadata['packages'][0]['features']['support'].append('foundation_alias')
        metadata['packages'][0]['features'].pop('default')
        metadata['packages'][0]['dependencies'][0]['features'].append('extra')
        candidate = checker.feature_inventory(root, metadata)
        delta = checker.compare_feature_inventories(baseline, candidate)
        self.assertEqual(len(delta['added']), 2)
        self.assertEqual(len(delta['removed']), 1)
        self.assertEqual(checker.compare_feature_inventories(candidate, baseline)['added'],
                         delta['removed'])
        self.assertEqual(checker.compare_feature_inventories(baseline, baseline)['added'], [])

    def test_alias_target_and_kind_changes_are_new_facts(self):
        root = Path('/tmp/oasis7-feature-fixture')
        metadata = self.fixture(root)
        baseline = checker.feature_inventory(root, metadata)
        metadata['packages'][0]['dependencies'][0].update(
            rename='new_alias', kind='build', target=None)
        delta = checker.compare_feature_inventories(
            baseline, checker.feature_inventory(root, metadata))
        self.assertEqual(len(delta['added']), 3)
        self.assertEqual(len(delta['removed']), 3)

    def test_bad_inventory_and_missing_members_fail_closed(self):
        root = Path('/tmp/oasis7-feature-fixture')
        metadata = self.fixture(root)
        good = checker.feature_inventory(root, metadata)
        for bad in ({'revision': True, 'facts': []},
                    {'revision': 1, 'facts': [['feature', '*', 'Cargo.toml', 'x']]},
                    {'revision': 1, 'facts': [good['facts'][0], good['facts'][0]]},
                    {'revision': 1, 'facts': [['feature', 'a']]},
                    {'revision': 1, 'facts': [], 'approvals': []}):
            with self.subTest(bad=bad), self.assertRaises(checker.InspectionError):
                checker.compare_feature_inventories(bad, good)
        metadata['workspace_members'].append('missing')
        with self.assertRaises(checker.InspectionError):
            checker.feature_inventory(root, metadata)

    def test_real_cargo_workspace_inheritance_and_implicit_feature(self):
        with tempfile.TemporaryDirectory(prefix='oasis7-feature-inventory-') as temp:
            root = Path(temp)
            (root / 'Cargo.toml').write_text(
                '[workspace]\nresolver = "2"\nmembers = ["core", "tools/consumer"]\n'
                '[workspace.dependencies]\nshared = {package = "foundation", '
                'path = "core", default-features = false, features = ["schema"]}\n')
            for name, directory, extra in (
                    ('foundation', 'core', '[features]\nschema = []\n'),
                    ('consumer', 'tools/consumer', '[target."cfg(unix)".dependencies]\n'
                     'shared = {workspace = true, optional = true}\n')):
                folder = root / directory
                (folder / 'src').mkdir(parents=True)
                (folder / 'src/lib.rs').write_text('pub fn marker() {}\n')
                (folder / 'Cargo.toml').write_text(
                    f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2021"\n' + extra)
            checker.run(root, ['cargo', 'generate-lockfile', '--offline'])
            facts = checker.inspect_feature_inventory(root)['facts']
            edge = ['consumer', 'tools/consumer/Cargo.toml', 'foundation',
                    'core/Cargo.toml', 'normal', 'cfg(unix)', 'shared']
            self.assertIn(['internal-optional', *edge], facts)
            self.assertIn(['internal-no-default', *edge], facts)
            self.assertIn(['internal-dependency-feature', *edge, 'schema'], facts)
            self.assertIn(['feature', 'consumer', 'tools/consumer/Cargo.toml', 'shared'], facts)



class WorkspaceFeaturePolicy(unittest.TestCase):
    fact = ['feature', 'core', 'crates/core/Cargo.toml', 'default']
    extra = ['feature-token', 'core', 'crates/core/Cargo.toml', 'default', 'schema']

    def inventory(self, *facts):
        return {'revision': 1, 'facts': list(facts)}

    def entry(self, fact, state='active'):
        return {'fact': fact, 'state': state, 'reason': 'Required for explicit fixture',
                'owner_role': 'repository_health_engineer', 'issue': 8242,
                'exit_condition': 'Retire when fixture no longer consumes it'}

    def policy(self, *entries):
        return {'revision': 1, 'entries': list(entries)}

    def test_same_pr_approval_cannot_authorize_feature(self):
        base = self.inventory(self.fact)
        candidate = self.inventory(self.fact, self.extra)
        trusted = self.policy(self.entry(self.fact))
        proposed = self.policy(self.entry(self.fact), self.entry(self.extra))
        result = checker.evaluate_feature_policy(base, candidate, trusted, proposed)
        self.assertFalse(result['accepted'])
        self.assertEqual(result['violations']['unauthorized_additions'], [self.extra])
        # Merely marking a present feature pending cannot hide it either.
        proposed['entries'][1]['state'] = 'pending'
        result = checker.evaluate_feature_policy(base, candidate, trusted, proposed)
        self.assertFalse(result['accepted'])
        self.assertEqual(result['violations']['pending_present_in_inventory'], [self.extra])

    def test_policy_only_pending_then_exact_consumption(self):
        base = self.inventory(self.fact)
        trusted = self.policy(self.entry(self.fact))
        approved = self.policy(self.entry(self.fact), self.entry(self.extra, 'pending'))
        self.assertTrue(checker.evaluate_feature_policy(base, base, trusted, approved)['accepted'])
        candidate = self.inventory(self.fact, self.extra)
        proposed = self.policy(self.entry(self.fact), self.entry(self.extra))
        result = checker.evaluate_feature_policy(base, candidate, approved, proposed)
        self.assertTrue(result['accepted'])
        self.assertEqual(result['consumed_pending'], [self.extra])
        other = ['feature-token', *self.extra[1:-1], 'other']
        result = checker.evaluate_feature_policy(
            base, self.inventory(self.fact, other), approved,
            self.policy(self.entry(self.fact), self.entry(other)))
        self.assertFalse(result['accepted'])
        self.assertEqual(result['violations']['unauthorized_additions'], [other])

    def test_approval_metadata_cannot_change_on_consumption(self):
        base = self.inventory(self.fact)
        trusted = self.policy(self.entry(self.fact), self.entry(self.extra, 'pending'))
        changed = dict(self.entry(self.extra), owner_role='different_owner')
        result = checker.evaluate_feature_policy(
            base, self.inventory(self.fact, self.extra), trusted,
            self.policy(self.entry(self.fact), changed))
        self.assertFalse(result['accepted'])
        self.assertEqual(result['violations']['changed_approval_on_consumption'], [self.extra])

    def test_removed_active_entry_must_be_retired_not_rearmed(self):
        base = self.inventory(self.fact)
        trusted = self.policy(self.entry(self.fact))
        result = checker.evaluate_feature_policy(base, self.inventory(), trusted, trusted)
        self.assertFalse(result['accepted'])
        self.assertEqual(result['violations']['stale_active_entries'], [self.fact])
        self.assertTrue(checker.evaluate_feature_policy(
            base, self.inventory(), trusted, self.policy())['accepted'])
        result = checker.evaluate_feature_policy(
            base, self.inventory(), trusted, self.policy(self.entry(self.fact, 'pending')))
        self.assertFalse(result['accepted'])
        self.assertEqual(result['violations']['rearmed_retired_entries'], [self.fact])

    def test_new_pending_cannot_accompany_other_fact_removal(self):
        result = checker.evaluate_feature_policy(
            self.inventory(self.fact), self.inventory(), self.policy(self.entry(self.fact)),
            self.policy(self.entry(self.extra, 'pending')))
        self.assertFalse(result['accepted'])
        self.assertEqual(result['violations']['approval_and_manifest_change'], [self.extra])

    def test_invalid_exact_entry_and_trusted_snapshot_fail(self):
        good = self.entry(self.fact)
        for document in (
                {'revision': True, 'entries': []},
                self.policy(good, good),
                self.policy(dict(good, issue=True)),
                self.policy(dict(good, owner_role=' ')),
                self.policy(dict(good, state='all')),
                self.policy(dict(good, fact=['feature', 'core', 'crates/*/Cargo.toml', 'default'])),
                self.policy(dict(good, fact=['feature', 'core', '../Cargo.toml', 'default'])),
                self.policy(dict(good, fact=['feature', 'core', '/Cargo.toml', 'default']))):
            with self.subTest(document=document), self.assertRaises(checker.InspectionError):
                checker.feature_policy_entries(document)
        with self.assertRaises(checker.InspectionError):
            checker.evaluate_feature_policy(
                self.inventory(self.fact), self.inventory(self.fact), self.policy(), self.policy(good))

    def test_actual_workspace_inventory_is_available_for_policy_review(self):
        # Collect actual Cargo normalized facts without another compile. The
        # output is diagnostic evidence for a separately reviewed seed policy,
        # never an automatically authorized candidate registry.
        inventory = checker.inspect_feature_inventory(HERE.parent)
        facts = checker._feature_facts(inventory)
        self.assertTrue(facts)
        self.assertEqual(inventory, checker.inspect_feature_inventory(HERE.parent))
        payload = json.dumps(inventory, ensure_ascii=True, separators=(',', ':'))
        self.assertLessEqual(len(payload), 128 * 1024)
        print('workspace_feature_inventory=' + payload, flush=True)



class CommittedWorkspaceFeaturePolicy(unittest.TestCase):
    def test_gate_reads_trusted_and_tested_registry_and_rejects_self_authorization(self):
        root = Path('/tmp/oasis7-policy-fixture')
        policy, tested = 'a' * 40, 'b' * 40
        plan = {'policy_sha': policy, 'tested_sha': tested}
        fact = WorkspaceFeaturePolicy.fact
        added = WorkspaceFeaturePolicy.extra
        helper = WorkspaceFeaturePolicy()
        actual = helper.inventory(fact, added)
        trusted = helper.policy(helper.entry(fact))
        proposed = helper.policy(helper.entry(fact), helper.entry(added))
        def git(root, command):
            if command[:3] == ['git', 'rev-parse', 'HEAD']:
                return tested
            if command[:2] == ['git', 'status']:
                return ''
            raise AssertionError(command)
        with patch.object(checker, 'run', side_effect=git), \
                patch.object(checker, '_committed_feature_policy', side_effect=[trusted, proposed]) as registry, \
                patch.object(checker, 'inspect_feature_inventory', return_value=actual):
            result = checker.check_feature_policy(root, plan, policy, tested)
        self.assertFalse(result['accepted'])
        self.assertEqual(result['violations']['unauthorized_additions'], [added])
        self.assertEqual([args.args[1] for args in registry.call_args_list], [policy, tested])
        with self.assertRaises(checker.InspectionError):
            checker.check_feature_policy(root, plan, tested, tested)

    def test_bootstrap_requires_no_cargo_change_and_exact_active_inventory(self):
        root = Path('/tmp/oasis7-policy-fixture')
        policy, tested = 'a' * 40, 'b' * 40
        plan = {'policy_sha': policy, 'tested_sha': tested}
        helper = WorkspaceFeaturePolicy()
        fact = helper.fact
        def check(paths, proposed):
            def git(root, command):
                if command[:2] == ['git', 'rev-parse']:
                    return tested
                if command[:2] == ['git', 'status']:
                    return ''
                if command[:2] == ['git', 'diff']:
                    return paths
                raise AssertionError(command)
            with patch.object(checker, 'run', side_effect=git), \
                    patch.object(checker, '_committed_feature_policy', side_effect=[None, proposed]), \
                    patch.object(checker, 'inspect_feature_inventory', return_value=helper.inventory(fact)):
                return checker.check_feature_policy(root, plan, policy, tested)
        good = helper.policy(helper.entry(fact))
        self.assertTrue(check('scripts/cargo-dev-architecture.json\0', good)['accepted'])
        with self.assertRaises(checker.InspectionError):
            check('crates/core/Cargo.toml\0', good)
        with self.assertRaises(checker.InspectionError):
            check('', helper.policy())
        with self.assertRaises(checker.InspectionError):
            check('', helper.policy(helper.entry(fact), helper.entry(helper.extra, 'pending')))

    def test_committed_policy_is_read_from_git_not_checkout(self):
        root = Path('/tmp/oasis7-policy-fixture')
        ref = 'a' * 40
        path = 'scripts/cargo-dev-architecture.json'
        with patch.object(checker, 'run', side_effect=[
                '100644 blob ' + 'b' * 40 + '\t' + path,
                '{"feature_policy":{"revision":1,"entries":[]}}']) as git:
            self.assertEqual(checker._committed_feature_policy(root, ref), {'revision': 1, 'entries': []})
            self.assertEqual(git.call_args_list[1].args[1], ['git', 'show', ref + ':' + path])
        with patch.object(checker, 'run', return_value='120000 blob ' + 'b' * 40 + '\t' + path):
            with self.assertRaises(checker.InspectionError):
                checker._committed_feature_policy(root, ref)

    def test_legacy_viewer_host_forbids_chain_runtime_reverse_edge(self):
        rules = json.loads((HERE / 'cargo-dev-architecture.json').read_text(encoding='utf-8'))['rules']
        rule = next(r for r in rules if r['key'] == 'legacy-viewer-host-chain-runtime-isolation')
        self.assertEqual([r['name'] for r in rule['roots']], ['oasis7_legacy_viewer_host'])
        self.assertIn('oasis7_chain_runtime', {f['name'] for f in rule['forbidden']})
        self.assertEqual(set(rule['kinds']), {'normal', 'build'})
        self.assertEqual(set(rule['declaration_kinds']), {'normal', 'build', 'dev'})
        self.assertEqual(set(rule['test_kinds']), {'normal', 'build', 'dev'})
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'Cargo.toml').write_text(
                '[workspace]\nmembers = ["crates/oasis7_legacy_viewer_host", "crates/oasis7_chain_runtime"]\nresolver = "2"\n',
                encoding='utf-8',
            )
            (root / 'crates/oasis7_chain_runtime/src').mkdir(parents=True)
            (root / 'crates/oasis7_chain_runtime/Cargo.toml').write_text(
                '[package]\nname = "oasis7_chain_runtime"\nversion = "0.1.0"\nedition = "2024"\n',
                encoding='utf-8',
            )
            (root / 'crates/oasis7_chain_runtime/src/lib.rs').write_text('', encoding='utf-8')
            (root / 'crates/oasis7_legacy_viewer_host/src').mkdir(parents=True)
            (root / 'crates/oasis7_legacy_viewer_host/src/lib.rs').write_text('', encoding='utf-8')
            base_manifest = (
                '[package]\nname = "oasis7_legacy_viewer_host"\nversion = "0.1.0"\nedition = "2024"\n'
                '[features]\ntest_tier_required = []\ntest_tier_full = ["test_tier_required"]\n'
            )
            config = {'revision': 1, 'rules': [rule]}
            upstream = root / 'doc/engineering/rust-governance/rust-engineering-contracts.design.md'
            upstream.parent.mkdir(parents=True)
            upstream.write_text('<a id="compile-topology-governance"></a>\n', encoding='utf-8')
            # Positive: no reverse dependency passes all graph checks.
            (root / 'crates/oasis7_legacy_viewer_host/Cargo.toml').write_text(base_manifest, encoding='utf-8')
            checker.run(root, ['cargo', 'generate-lockfile', '--offline'])
            checker.run(root, ['git', 'init', '-q'])
            checker.run(root, ['git', 'add', '.'])
            checker.run(root, ['git', '-c', 'user.email=fixture@example.invalid', '-c', 'user.name=Fixture', 'commit', '-qm', 'init'])
            report = checker.inspect(root, config, builds=False)
            self.assertEqual([r for r in report['results'] if r['status'] in ('violation', 'inspection_error')], [], report)
            # Negative: declaring oasis7_chain_runtime in normal, build, or dev triggers violation.
            for section in ('dependencies', 'build-dependencies', 'dev-dependencies'):
                (root / 'crates/oasis7_legacy_viewer_host/Cargo.toml').write_text(
                    base_manifest + f'[{section}]\noasis7_chain_runtime = {{ path = "../oasis7_chain_runtime" }}\n',
                    encoding='utf-8',
                )
                checker.run(root, ['cargo', 'generate-lockfile', '--offline'])
                report = checker.inspect(root, config, builds=False)
                violations = [r for r in report['results'] if r['status'] == 'violation']
                self.assertTrue(violations, f'expected violation for [{section}] oasis7_chain_runtime')

    def test_bft_protocol_forbids_proto_reverse_edge(self):
        rules = json.loads((HERE / 'cargo-dev-architecture.json').read_text(encoding='utf-8'))['rules']
        rule = next(r for r in rules if r['key'] == 'bft-protocol-proto-isolation')
        self.assertEqual([r['name'] for r in rule['roots']], ['oasis7_bft_protocol'])
        self.assertIn('oasis7_proto', {f['name'] for f in rule['forbidden']})
        self.assertEqual(set(rule['kinds']), {'normal', 'build'})
        self.assertEqual(set(rule['declaration_kinds']), {'normal', 'build', 'dev'})
        self.assertEqual(set(rule['test_kinds']), {'normal', 'build', 'dev'})
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'Cargo.toml').write_text(
                '[workspace]\nmembers = ["crates/oasis7_bft_protocol", "crates/oasis7_proto"]\nresolver = "2"\n',
                encoding='utf-8',
            )
            (root / 'crates/oasis7_proto/src').mkdir(parents=True)
            (root / 'crates/oasis7_proto/Cargo.toml').write_text(
                '[package]\nname = "oasis7_proto"\nversion = "0.1.0"\nedition = "2024"\n',
                encoding='utf-8',
            )
            (root / 'crates/oasis7_proto/src/lib.rs').write_text('', encoding='utf-8')
            (root / 'crates/oasis7_bft_protocol/src').mkdir(parents=True)
            (root / 'crates/oasis7_bft_protocol/src/lib.rs').write_text('', encoding='utf-8')
            base_manifest = (
                '[package]\nname = "oasis7_bft_protocol"\nversion = "0.1.0"\nedition = "2024"\n'
            )
            config = {'revision': 1, 'rules': [rule]}
            upstream = root / 'doc/engineering/rust-governance/rust-engineering-contracts.design.md'
            upstream.parent.mkdir(parents=True)
            upstream.write_text('<a id="compile-topology-governance"></a>\n', encoding='utf-8')
            # Positive: no reverse dependency passes all graph checks.
            (root / 'crates/oasis7_bft_protocol/Cargo.toml').write_text(base_manifest, encoding='utf-8')
            checker.run(root, ['cargo', 'generate-lockfile', '--offline'])
            checker.run(root, ['git', 'init', '-q'])
            checker.run(root, ['git', 'add', '.'])
            checker.run(root, ['git', '-c', 'user.email=fixture@example.invalid', '-c', 'user.name=Fixture', 'commit', '-qm', 'init'])
            report = checker.inspect(root, config, builds=False)
            self.assertEqual([r for r in report['results'] if r['status'] in ('violation', 'inspection_error')], [], report)
            # Negative: declaring oasis7_proto in normal, build, or dev triggers violation.
            for section in ('dependencies', 'build-dependencies', 'dev-dependencies'):
                (root / 'crates/oasis7_bft_protocol/Cargo.toml').write_text(
                    base_manifest + f'[{section}]\noasis7_proto = {{ path = "../oasis7_proto" }}\n',
                    encoding='utf-8',
                )
                checker.run(root, ['cargo', 'generate-lockfile', '--offline'])
                report = checker.inspect(root, config, builds=False)
                violations = [r for r in report['results'] if r['status'] == 'violation']
                self.assertTrue(violations, f'expected violation for [{section}] oasis7_proto')

    def test_proto_forbids_bft_protocol_normal_or_build_edge(self):
        rules = json.loads((HERE / 'cargo-dev-architecture.json').read_text(encoding='utf-8'))['rules']
        rule = next(r for r in rules if r['key'] == 'proto-bft-protocol-isolation')
        self.assertEqual([r['name'] for r in rule['roots']], ['oasis7_proto'])
        self.assertIn('oasis7_bft_protocol', {f['name'] for f in rule['forbidden']})
        self.assertEqual(set(rule['kinds']), {'normal', 'build'})
        self.assertEqual(set(rule['declaration_kinds']), {'normal', 'build'})
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'Cargo.toml').write_text(
                '[workspace]\nmembers = ["crates/oasis7_bft_protocol", "crates/oasis7_proto"]\nresolver = "2"\n',
                encoding='utf-8',
            )
            (root / 'crates/oasis7_bft_protocol/src').mkdir(parents=True)
            (root / 'crates/oasis7_bft_protocol/Cargo.toml').write_text(
                '[package]\nname = "oasis7_bft_protocol"\nversion = "0.1.0"\nedition = "2024"\n',
                encoding='utf-8',
            )
            (root / 'crates/oasis7_bft_protocol/src/lib.rs').write_text('', encoding='utf-8')
            (root / 'crates/oasis7_proto/src').mkdir(parents=True)
            (root / 'crates/oasis7_proto/src/lib.rs').write_text('', encoding='utf-8')
            base_manifest = (
                '[package]\nname = "oasis7_proto"\nversion = "0.1.0"\nedition = "2024"\n'
            )
            config = {'revision': 1, 'rules': [rule]}
            upstream = root / 'doc/engineering/rust-governance/rust-engineering-contracts.design.md'
            upstream.parent.mkdir(parents=True)
            upstream.write_text('<a id="compile-topology-governance"></a>\n', encoding='utf-8')
            # Positive: dev-dependency only (for cbor_compatibility_tests) passes production isolation.
            (root / 'crates/oasis7_proto/Cargo.toml').write_text(
                base_manifest + '[dev-dependencies]\noasis7_bft_protocol = { path = "../oasis7_bft_protocol" }\n',
                encoding='utf-8',
            )
            checker.run(root, ['cargo', 'generate-lockfile', '--offline'])
            checker.run(root, ['git', 'init', '-q'])
            checker.run(root, ['git', 'add', '.'])
            checker.run(root, ['git', '-c', 'user.email=fixture@example.invalid', '-c', 'user.name=Fixture', 'commit', '-qm', 'init'])
            report = checker.inspect(root, config, builds=False)
            self.assertEqual([r for r in report['results'] if r['status'] in ('violation', 'inspection_error')], [], report)
            # Negative: re-adding oasis7_bft_protocol in [dependencies] or [build-dependencies] triggers violation.
            for section in ('dependencies', 'build-dependencies'):
                (root / 'crates/oasis7_proto/Cargo.toml').write_text(
                    base_manifest + f'[{section}]\noasis7_bft_protocol = {{ path = "../oasis7_bft_protocol" }}\n',
                    encoding='utf-8',
                )
                checker.run(root, ['cargo', 'generate-lockfile', '--offline'])
                report = checker.inspect(root, config, builds=False)
                violations = [r for r in report['results'] if r['status'] == 'violation']
                self.assertTrue(violations, f'expected violation for [{section}] oasis7_bft_protocol')

    def test_protected_bft_forbids_distfs_and_upper_layers(self):
        real_rules = json.loads((HERE / 'cargo-dev-architecture.json').read_text(encoding='utf-8'))['rules']
        rule = next(r for r in real_rules if r['key'] == 'protected-bft-distfs-isolation')
        self.assertEqual([r['name'] for r in rule['roots']], ['oasis7_protected_bft'])
        self.assertIn('oasis7_distfs', {f['name'] for f in rule['forbidden']})
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'Cargo.toml').write_text(
                '[workspace]\nmembers = ["crates/oasis7_protected_bft", "crates/oasis7_distfs"]\nresolver = "2"\n',
                encoding='utf-8',
            )
            (root / 'crates/oasis7_distfs/src').mkdir(parents=True)
            (root / 'crates/oasis7_distfs/Cargo.toml').write_text(
                '[package]\nname = "oasis7_distfs"\nversion = "0.1.0"\nedition = "2024"\n',
                encoding='utf-8',
            )
            (root / 'crates/oasis7_distfs/src/lib.rs').write_text('', encoding='utf-8')
            (root / 'crates/oasis7_protected_bft/src').mkdir(parents=True)
            (root / 'crates/oasis7_protected_bft/src/lib.rs').write_text('', encoding='utf-8')
            base_manifest = (
                '[package]\nname = "oasis7_protected_bft"\nversion = "0.1.0"\nedition = "2024"\n'
                '[features]\nprotected-bft-luna-key = []\n'
            )
            config = {'revision': 1, 'rules': [rule]}
            upstream = root / 'doc/engineering/rust-governance/rust-engineering-contracts.design.md'
            upstream.parent.mkdir(parents=True)
            upstream.write_text('<a id="compile-topology-governance"></a>\n', encoding='utf-8')
            # Positive: oasis7_protected_bft without oasis7_distfs passes all profiles.
            (root / 'crates/oasis7_protected_bft/Cargo.toml').write_text(base_manifest, encoding='utf-8')
            checker.run(root, ['cargo', 'generate-lockfile', '--offline'])
            checker.run(root, ['git', 'init', '-q'])
            checker.run(root, ['git', 'add', '.'])
            checker.run(root, ['git', '-c', 'user.email=fixture@example.invalid', '-c', 'user.name=Fixture', 'commit', '-qm', 'init'])
            report = checker.inspect(root, config, builds=False)
            self.assertEqual([r for r in report['results'] if r['status'] in ('violation', 'inspection_error')], [], report)
            # Negative: depending on oasis7_distfs in normal, build, or dev triggers violation.
            for section in ('dependencies', 'build-dependencies', 'dev-dependencies'):
                (root / 'crates/oasis7_protected_bft/Cargo.toml').write_text(
                    base_manifest + f'[{section}]\noasis7_distfs = {{ path = "../oasis7_distfs" }}\n',
                    encoding='utf-8',
                )
                checker.run(root, ['cargo', 'generate-lockfile', '--offline'])
                report = checker.inspect(root, config, builds=False)
                violations = [r for r in report['results'] if r['status'] == 'violation']
                self.assertTrue(violations, f'expected violation for [{section}] oasis7_distfs')

    def test_distfs_forbids_protected_bft_after_facade_retirement(self):
        real_rules = json.loads((HERE / 'cargo-dev-architecture.json').read_text(encoding='utf-8'))['rules']
        rule = next(r for r in real_rules if r['key'] == 'distfs-protected-bft-isolation')
        self.assertEqual([r['name'] for r in rule['roots']], ['oasis7_distfs'])
        self.assertIn('oasis7_protected_bft', {f['name'] for f in rule['forbidden']})
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'Cargo.toml').write_text(
                '[workspace]\nmembers = ["crates/oasis7_distfs", "crates/oasis7_protected_bft"]\nresolver = "2"\n',
                encoding='utf-8',
            )
            (root / 'crates/oasis7_protected_bft/src').mkdir(parents=True)
            (root / 'crates/oasis7_protected_bft/Cargo.toml').write_text(
                '[package]\nname = "oasis7_protected_bft"\nversion = "0.1.0"\nedition = "2024"\n',
                encoding='utf-8',
            )
            (root / 'crates/oasis7_protected_bft/src/lib.rs').write_text('', encoding='utf-8')
            (root / 'crates/oasis7_distfs/src').mkdir(parents=True)
            (root / 'crates/oasis7_distfs/src/lib.rs').write_text('', encoding='utf-8')
            base_manifest = '[package]\nname = "oasis7_distfs"\nversion = "0.1.0"\nedition = "2024"\n'
            config = {'revision': 1, 'rules': [rule]}
            upstream = root / 'doc/engineering/rust-governance/rust-engineering-contracts.design.md'
            upstream.parent.mkdir(parents=True)
            upstream.write_text('<a id="compile-topology-governance"></a>\n', encoding='utf-8')
            # Positive: oasis7_distfs without oasis7_protected_bft passes all profiles.
            (root / 'crates/oasis7_distfs/Cargo.toml').write_text(base_manifest, encoding='utf-8')
            checker.run(root, ['cargo', 'generate-lockfile', '--offline'])
            checker.run(root, ['git', 'init', '-q'])
            checker.run(root, ['git', 'add', '.'])
            checker.run(root, ['git', '-c', 'user.email=fixture@example.invalid', '-c', 'user.name=Fixture', 'commit', '-qm', 'init'])
            report = checker.inspect(root, config, builds=False)
            self.assertEqual([r for r in report['results'] if r['status'] in ('violation', 'inspection_error')], [], report)
            # Negative: depending on oasis7_protected_bft in normal, build, or dev triggers violation.
            for section in ('dependencies', 'build-dependencies', 'dev-dependencies'):
                (root / 'crates/oasis7_distfs/Cargo.toml').write_text(
                    base_manifest + f'[{section}]\noasis7_protected_bft = {{ path = "../oasis7_protected_bft" }}\n',
                    encoding='utf-8',
                )
                checker.run(root, ['cargo', 'generate-lockfile', '--offline'])
                report = checker.inspect(root, config, builds=False)
                violations = [r for r in report['results'] if r['status'] == 'violation']
                self.assertTrue(violations, f'expected violation for [{section}] oasis7_protected_bft')

    def test_world_incremental_and_projection_enforce_bidirectional_isolation(self):
        real_rules = json.loads((HERE / 'cargo-dev-architecture.json').read_text(encoding='utf-8'))['rules']
        state_rule = next(r for r in real_rules if r['key'] == 'world-state')
        proj_rule = next(r for r in real_rules if r['key'] == 'world-projection-incremental-isolation')
        inc_rule = next(r for r in real_rules if r['key'] == 'world-incremental-isolation')
        distfs_prod_rule = next(r for r in real_rules if r['key'] == 'world-incremental-distfs-production-isolation')
        self.assertTrue({'oasis7_world_incremental', 'oasis7_distfs'}.issubset({f['name'] for f in state_rule['forbidden']}))
        self.assertIn('oasis7_world_incremental', {f['name'] for f in proj_rule['forbidden']})
        self.assertIn('oasis7_runtime', {f['name'] for f in inc_rule['forbidden']})
        self.assertIn('oasis7_distfs', {f['name'] for f in distfs_prod_rule['forbidden']})
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            members = [
                'oasis7_world_state', 'oasis7_world_incremental', 'oasis7_world_projection',
                'oasis7_distfs', 'oasis7_runtime',
            ]
            (root / 'Cargo.toml').write_text(
                '[workspace]\nmembers = [' + ', '.join(f'"crates/{m}"' for m in members) + ']\nresolver = "2"\n',
                encoding='utf-8',
            )
            for name in members:
                (root / f'crates/{name}/src').mkdir(parents=True)
                (root / f'crates/{name}/src/lib.rs').write_text('', encoding='utf-8')
            state_base = '[package]\nname = "oasis7_world_state"\nversion = "0.1.0"\nedition = "2024"\n[features]\ntest_tier_full = []\ntest-support = []\n'
            inc_base = (
                '[package]\nname = "oasis7_world_incremental"\nversion = "0.1.0"\nedition = "2024"\n'
                '[dependencies]\noasis7_world_state = { path = "../oasis7_world_state" }\n'
                '[features]\ntest_tier_full = []\ntest-support = []\n'
                '[target.\'cfg(not(target_arch = "wasm32"))\'.dev-dependencies]\n'
                'oasis7_distfs = { path = "../oasis7_distfs" }\n'
            )
            proj_base = (
                '[package]\nname = "oasis7_world_projection"\nversion = "0.1.0"\nedition = "2024"\n'
                '[dependencies]\noasis7_world_state = { path = "../oasis7_world_state" }\n'
            )
            for name, content in (
                ('oasis7_world_state', state_base),
                ('oasis7_world_incremental', inc_base),
                ('oasis7_world_projection', proj_base),
                ('oasis7_distfs', '[package]\nname = "oasis7_distfs"\nversion = "0.1.0"\nedition = "2024"\n'),
                ('oasis7_runtime', '[package]\nname = "oasis7_runtime"\nversion = "0.1.0"\nedition = "2024"\n'),
            ):
                (root / f'crates/{name}/Cargo.toml').write_text(content, encoding='utf-8')
            for rel, anchor in (
                ('doc/world-runtime/design.md', '状态与服务投影的编译边界'),
                ('doc/engineering/rust-governance/rust-engineering-contracts.design.md', 'compile-topology-governance'),
            ):
                up = root / rel
                up.parent.mkdir(parents=True, exist_ok=True)
                up.write_text(f'<a id="{anchor}"></a>\n', encoding='utf-8')
            config = {'revision': 1, 'rules': [state_rule, proj_rule, inc_rule, distfs_prod_rule]}
            checker.run(root, ['cargo', 'generate-lockfile', '--offline'])
            checker.run(root, ['git', 'init', '-q'])
            checker.run(root, ['git', 'add', '.'])
            checker.run(root, ['git', '-c', 'user.email=fixture@example.invalid', '-c', 'user.name=Fixture', 'commit', '-qm', 'init'])
            report = checker.inspect(root, config, builds=False)
            self.assertEqual([r for r in report['results'] if r['status'] in ('violation', 'inspection_error')], [], report)
            # Negative 1: oasis7_world_state reverse edge to oasis7_world_incremental or oasis7_distfs (including dev) fails.
            for dep in ('oasis7_world_incremental', 'oasis7_distfs'):
                (root / 'crates/oasis7_world_state/Cargo.toml').write_text(
                    state_base + f'[dev-dependencies]\n{dep} = {{ path = "../{dep}" }}\n', encoding='utf-8',
                )
                checker.run(root, ['cargo', 'generate-lockfile', '--offline'])
                self.assertTrue([r for r in checker.inspect(root, config, builds=False)['results'] if r['status'] == 'violation'])
            (root / 'crates/oasis7_world_state/Cargo.toml').write_text(state_base, encoding='utf-8')
            # Negative 2: oasis7_world_projection depending on oasis7_world_incremental (even in dev) fails.
            (root / 'crates/oasis7_world_projection/Cargo.toml').write_text(
                proj_base + '[dev-dependencies]\noasis7_world_incremental = { path = "../oasis7_world_incremental" }\n',
                encoding='utf-8',
            )
            checker.run(root, ['cargo', 'generate-lockfile', '--offline'])
            self.assertTrue([r for r in checker.inspect(root, config, builds=False)['results'] if r['status'] == 'violation'])
            (root / 'crates/oasis7_world_projection/Cargo.toml').write_text(proj_base, encoding='utf-8')
            # Negative 3: oasis7_world_incremental normal/build edge to oasis7_distfs or reverse edge to oasis7_runtime fails.
            for extra in (
                '[dependencies]\noasis7_distfs = { path = "../oasis7_distfs" }\n',
                '[dev-dependencies]\noasis7_runtime = { path = "../oasis7_runtime" }\n',
            ):
                hdr, rest = inc_base.split('[dependencies]\n', 1)
                (root / 'crates/oasis7_world_incremental/Cargo.toml').write_text(
                    hdr + '[dependencies]\n' + (extra.removeprefix('[dependencies]\n') if extra.startswith('[dependencies]') else '') + rest
                    + (extra if extra.startswith('[dev-dependencies]') else ''),
                    encoding='utf-8',
                )
                checker.run(root, ['cargo', 'generate-lockfile', '--offline'])
                self.assertTrue([r for r in checker.inspect(root, config, builds=False)['results'] if r['status'] == 'violation'])


class FormalFixtureProductionIsolationTests(unittest.TestCase):
    def test_native_optional_fixture_is_test_only_and_production_paths_fail_closed(self):
        real = json.loads((HERE / 'cargo-dev-architecture.json').read_text(encoding='utf-8'))
        keys = ('formal-fixture-native-consumer-isolation', 'formal-fixture-world-state-isolation')
        rules = [copy.deepcopy(next(r for r in real['rules'] if r['key'] == key)) for key in keys]
        self.assertEqual({r['name'] for r in rules[0]['roots']}, {
            'oasis7_formal_protocol', 'oasis7_consensus', 'oasis7_distfs',
            'oasis7_protected_bft', 'oasis7_chain_runtime', 'oasis7_runtime',
            'oasis7_world_service', 'oasis7_node',
        })
        self.assertEqual(rules[0]['declaration_kinds'], ['normal', 'build'])
        self.assertEqual(rules[1]['declaration_kinds'], [])
        self.assertEqual({r['name'] for r in rules[1]['roots']},
                         {'oasis7_world_state', 'oasis7_world_incremental'})
        self.assertEqual({(p['target'], p['default_features']) for p in rules[1]['profiles']},
                         {('host', True), ('host', False), ('wasm32-unknown-unknown', True),
                          ('wasm32-unknown-unknown', False)})
        for rule in rules:
            self.assertEqual({f['name'] for f in rule['forbidden']},
                             {'oasis7_formal_fixture_source', 'oasis7_formal_fixture_support'})
            self.assertTrue(all(p['mode'] == 'production' for p in rule['profiles']))
        rules[0]['roots'] = [r for r in rules[0]['roots'] if r['name'] == 'oasis7_formal_protocol']
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            members = ('oasis7_formal_protocol', 'oasis7_world_state', 'oasis7_world_incremental',
                       'oasis7_formal_fixture_source', 'oasis7_formal_fixture_support')
            (root / 'Cargo.toml').write_text(
                '[workspace]\nresolver = "2"\nmembers = ' + json.dumps(list(members)) + '\n')
            for name in members:
                (root / name / 'src').mkdir(parents=True)
                (root / name / 'src/lib.rs').write_text('')
                (root / name / 'Cargo.toml').write_text(
                    '[package]\nname = "' + name + '"\nversion = "0.1.0"\nedition = "2024"\n')
            upstream = root / rules[0]['upstream'].split('#')[0]
            upstream.parent.mkdir(parents=True)
            upstream.write_text('<a id="formal-fixture-production-isolation"></a>\n')
            formal = root / 'oasis7_formal_protocol/Cargo.toml'
            worlds = [root / name / 'Cargo.toml' for name in ('oasis7_world_state', 'oasis7_world_incremental')]
            formal_base = formal.read_text()
            world_bases = {world: world.read_text() for world in worlds}
            edge = 'oasis7_formal_fixture_source = { path = "../oasis7_formal_fixture_source" }\n'
            optional = ('[target.\'cfg(not(target_arch = "wasm32"))\'.dependencies]\n'
                        'oasis7_formal_fixture_support = { path = "../oasis7_formal_fixture_support", optional = true }\n')
            features = '[features]\ntest-support = ["dep:oasis7_formal_fixture_support"]\n'
            formal.write_text(formal_base + '[dev-dependencies]\n' + edge)
            for world, world_base in world_bases.items():
                world.write_text(world_base + optional + features)
            checker.run(root, ['cargo', 'generate-lockfile', '--offline'])
            checker.run(root, ['git', 'init', '-q'])
            checker.run(root, ['git', 'add', '.'])
            checker.run(root, ['git', '-c', 'user.email=fixture@example.invalid', '-c', 'user.name=Fixture', 'commit', '-qm', 'init'])
            config = {'revision': 1, 'rules': rules}
            def violations():
                checker.run(root, ['cargo', 'generate-lockfile', '--offline'])
                report = checker.inspect(root, config, builds=False)
                self.assertFalse([r for r in report['results'] if r['status'] == 'inspection_error'], report)
                return [r for r in report['results'] if r['status'] == 'violation']
            self.assertEqual(violations(), [])
            formal.write_text(formal_base + '[dependencies]\n' + edge)
            self.assertTrue(any(r['view'] == 'declaration' for r in violations()))
            formal.write_text(formal_base + '[dev-dependencies]\n' + edge)
            for world, world_base in world_bases.items():
                with self.subTest(owner=world.parent.name):
                    world.write_text(world_base + optional + features + 'default = ["test-support"]\n')
                    self.assertTrue(any(r['view'] == 'closure' for r in violations()))
                    world.write_text(world_base + optional.replace(', optional = true', '') + '[features]\n')
                    self.assertTrue(any(r['view'] == 'closure' for r in violations()))
                    world.write_text(world_base + optional + features)
                    self.assertEqual(violations(), [])


class SourceRuleTests(unittest.TestCase):
    def setUp(self):
        self.repo_root = HERE.parent
        self.real_config = json.loads((HERE / 'cargo-dev-architecture.json').read_text(encoding='utf-8'))
        self.node_rule = next(r for r in self.real_config['source_rules'] if r['key'] == 'node-network-policy-facts')

    def _fixture(self, rust_source, rule_overrides=None):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        upstream = root / 'doc/engineering/rust-governance/rust-engineering-contracts.design.md'
        upstream.parent.mkdir(parents=True, exist_ok=True)
        upstream.write_text('<a id="module-error-boundary"></a>\n# Module Error Boundary\n', encoding='utf-8')
        target = root / self.node_rule['file']
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(rust_source, encoding='utf-8')
        rule = copy.deepcopy(self.node_rule)
        if rule_overrides:
            rule.update(rule_overrides)
        return root, {'source_rules': [rule]}

    def test_real_repo_node_network_policy_facts_passes(self):
        checker.validate(self.real_config)
        results = checker.inspect_source_rules(self.repo_root, self.real_config)
        self.assertEqual(len(results), 1)
        self.assertEqual(results[0]['rule'], 'node-network-policy-facts')
        self.assertEqual(results[0]['view'], 'source_rule')
        self.assertEqual(results[0]['status'], 'pass')
        self.assertIn('replication_network_error_is_timeout_protocol', results[0]['checked_functions'])
        self.assertIn('replication_network_error_mentions_protocol', results[0]['checked_functions'])
        self.assertIn('replication_network_error_should_keep_timeout_over_provider_gap', results[0]['checked_functions'])
        self.assertNotIn('replication_network_failure', results[0]['checked_functions'])
        self.assertNotIn('persisted_network_reason', results[0]['checked_functions'])

    def test_comments_strings_operators_allowed_entries_and_cfg_test_do_not_false_positive(self):
        source = '''
pub(crate) fn replication_network_failure(err: &NodeError) -> NetworkFailure {
    if let NodeError::ReplicationNetwork { failure, .. } = err {
        return (**failure).clone();
    }
    interpret_node_diagnostic(err)
}
pub(crate) fn persisted_network_reason(ctx: String, err: &NodeError) -> String {
    format!("{ctx} {}", err.to_string())
}
pub(crate) fn replication_network_error_is_timeout_protocol(err: &NodeError, protocol: &str) -> bool {
    // Do NOT use err.to_string() or NodeError::Replication or format! here.
    let _note = "NodeError::Replication format! replication_reason err.to_string()";
    if let NodeError::ReplicationNetwork { .. } = err {
        let facts = replication_network_failure(err);
        let ok = facts.matches_protocol(protocol);
        if !ok || !(ok && facts.cause != FailureCause::NotFound) {
            return !ok;
        }
        return matches!(facts.cause, FailureCause::Timeout) && facts.cause != FailureCause::NotFound;
    }
    false
}
pub(crate) fn replication_network_error_mentions_protocol(err: &NodeError, protocol: &str) -> bool {
    replication_network_failure(err).matches_protocol(protocol)
}
pub(crate) fn replication_network_error_should_keep_timeout_over_provider_gap(
    current: Option<&NodeError>, candidate: &NodeError, protocol: &str,
) -> bool {
    current.is_some_and(|c| replication_network_error_is_timeout_protocol(c, protocol))
        && replication_network_error_mentions_protocol(candidate, protocol)
}
#[cfg(test)]
mod tests {
    #[test]
    fn sample() {
        let _ = NodeError::Replication { reason: format!("{}", err.to_string()) };
    }
}
'''
        root, cfg = self._fixture(source)
        results = checker.inspect_source_rules(root, cfg)
        self.assertEqual([r['status'] for r in results], ['pass'])

    def test_forbidden_text_matching_constructs_fail_with_violation(self):
        base_others = '''
pub(crate) fn replication_network_error_mentions_protocol(err: &NodeError, protocol: &str) -> bool {
    replication_network_failure(err).matches_protocol(protocol)
}
pub(crate) fn replication_network_error_should_keep_timeout_over_provider_gap(
    _c: Option<&NodeError>, _cand: &NodeError, _p: &str,
) -> bool { false }
'''
        cases = [
            ('.to_string()', 'err.to_string().contains("timed out")'),
            ('ToString::to_string', 'ToString::to_string(err).contains("timed out")'),
            ('format!', 'format!("{err}").contains("timed out")'),
            ('NodeError::Replication', 'matches!(err, NodeError::Replication { .. })'),
            ('replication_reason', 'replication_reason(err).contains("timed out")'),
            ('diagnostic_source', 'diagnostic_source(err).is_some()'),
            ('interpret_node_diagnostic', 'interpret_node_diagnostic(err).is_connection_gap()'),
        ]
        for expected_construct, body in cases:
            with self.subTest(construct=expected_construct):
                source = f'pub(crate) fn replication_network_error_is_timeout_protocol(err: &NodeError) -> bool {{ {body} }}\n' + base_others
                root, cfg = self._fixture(source)
                results = checker.inspect_source_rules(root, cfg)
                self.assertEqual(results[0]['status'], 'violation')
                self.assertEqual(results[0]['function'], 'replication_network_error_is_timeout_protocol')
                self.assertEqual(results[0]['construct'], expected_construct)

    def test_unsupported_macro_reports_coverage_gap_and_warning_level_stays_warning(self):
        source = '''
pub(crate) fn replication_network_error_is_timeout_protocol(err: &NodeError) -> bool {
    custom_check!(err)
}
pub(crate) fn replication_network_error_mentions_protocol(err: &NodeError, _p: &str) -> bool {
    format!("{err}").is_empty()
}
pub(crate) fn replication_network_error_should_keep_timeout_over_provider_gap(
    _c: Option<&NodeError>, _cand: &NodeError, _p: &str,
) -> bool { false }
'''
        root, cfg = self._fixture(source, {'level': 'warning'})
        results = checker.inspect_source_rules(root, cfg)
        by_fn = {r['function']: r for r in results}
        self.assertEqual(by_fn['replication_network_error_is_timeout_protocol']['status'], 'coverage_gap')
        self.assertEqual(by_fn['replication_network_error_is_timeout_protocol']['construct'], 'custom_check!')
        self.assertEqual(by_fn['replication_network_error_mentions_protocol']['status'], 'warning')

    def test_missing_file_missing_function_duplicate_function_and_unclosed_body_fail_inspection(self):
        root, cfg = self._fixture('pub(crate) fn replication_network_error_is_timeout_protocol() -> bool { false }\n')
        results = checker.inspect_source_rules(root, cfg)
        self.assertEqual(results[0]['status'], 'inspection_error')
        self.assertIn('missing functions', results[0]['reason'])

        dup_source = '''
pub(crate) fn replication_network_error_is_timeout_protocol() -> bool { false }
pub(crate) fn replication_network_error_is_timeout_protocol() -> bool { true }
pub(crate) fn replication_network_error_mentions_protocol() -> bool { false }
pub(crate) fn replication_network_error_should_keep_timeout_over_provider_gap() -> bool { false }
'''
        root_dup, cfg_dup = self._fixture(dup_source)
        res_dup = checker.inspect_source_rules(root_dup, cfg_dup)
        self.assertEqual(res_dup[0]['status'], 'inspection_error')
        self.assertIn('duplicate', res_dup[0]['reason'])

        root_unclosed, cfg_unclosed = self._fixture('pub(crate) fn replication_network_error_is_timeout_protocol() -> bool {\n')
        res_unclosed = checker.inspect_source_rules(root_unclosed, cfg_unclosed)
        self.assertEqual(res_unclosed[0]['status'], 'inspection_error')

        (root_dup / self.node_rule['file']).unlink()
        res_missing = checker.inspect_source_rules(root_dup, cfg_dup)
        self.assertEqual(res_missing[0]['status'], 'inspection_error')
        self.assertIn('not found', res_missing[0]['reason'])


if __name__ == '__main__':
    unittest.main()
