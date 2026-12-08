#!/usr/bin/env python3
import copy
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

HERE = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('selector', HERE / 'plan-rust-required-scope.py')
selector = importlib.util.module_from_spec(spec)
spec.loader.exec_module(selector)


class _ScopeFixtureBase(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.previous = Path.cwd()
        os.chdir(self.temp.name)
        self.git('init', '-q')
        self.git('config', 'user.email', 'ci@example.invalid')
        self.git('config', 'user.name', 'CI fixture')
        self.write('Cargo.toml', '[workspace]\nmembers=["crates/*"]\n[workspace.dependencies]\ncore={path="crates/core"}\n')
        for package in ['core', 'consumer', 'other']:
            manifest = f'[package]\nname="{package}"\nversion="0.1.0"\n'
            if package == 'consumer':
                manifest += '[target.\'cfg(unix)\'.dev-dependencies]\ncore={workspace=true,optional=true}\n'
            manifest += '[features]\ntest_tier_required=[]\ntest_tier_full=["test_tier_required"]\n'
            self.write(f'crates/{package}/Cargo.toml', manifest)
            self.write(f'crates/{package}/src/lib.rs', '')
        self.write('doc/readme.md', 'ordinary doc')
        # Plans that grant an optional execution protocol also inspect its
        # declaration in this immutable tested source, independently of policy.
        self.write('scripts/ci-required-scope.json', (HERE / 'ci-required-scope.json').read_text())
        self.base = self.commit()
        groups = ['baseline', 'rust_baseline', 'core', 'consumer', 'other', *selector.PLATFORM_GROUPS]
        self.config = {'groups': groups, 'resources': {g: [] for g in groups},
                       'package_groups': {p: [p] for p in ['core', 'consumer', 'other']},
                       'rules': [{'match': ['doc/**'], 'groups': [], 'reason': 'doc'}]}

    def tearDown(self):
        os.chdir(self.previous)
        self.temp.cleanup()

    def git(self, *args):
        return subprocess.check_output(['git', *args], stderr=subprocess.DEVNULL).decode().strip()

    def write(self, path, content):
        Path(path).parent.mkdir(parents=True, exist_ok=True)
        Path(path).write_text(content)

    def commit(self):
        self.git('add', '-A')
        self.git('commit', '-qm', 'fixture')
        return self.git('rev-parse', 'HEAD')

    def fast_config(self):
        config = json.loads(json.dumps(self.config))
        for group in ('oasis7_required', 'formal_process', 'command_center'):
            config['groups'].append(group)
            config['resources'][group] = []
        config.update(
            fast_scope_version=1,
            oasis7_required_packages=['core', 'consumer', 'other'],
            oasis7_required_wasm_packages=['core', 'other'],
            formal_risk_rules=[
                {'match': ['crates/core/src/**', 'crates/core/tests/**'], 'suites': [],
                 'reason': 'core behavior has ordinary contracts'},
                {'match': ['crates/core/src/history.rs'], 'suites': ['world-history'],
                 'reason': 'retained history'}],
            command_center_fast_paths=['tools/oasis7-command-center/ui/src/**'])
        config['package_groups'] = {name: ['oasis7_required', 'formal_process']
                                    for name in ('core', 'consumer', 'other')}
        config['rules'].append({'match': ['tools/oasis7-command-center/**'],
                                'groups': ['command_center'], 'reason': 'desktop'})
        return config

    def bounded_config(self, paths=('crates/core/src/lib.rs',)):
        config = self.fast_config()
        config.update(fast_test_inventory_version=1, ordinary_fast_targets={
            'core-lib': {'package': 'core', 'target_kind': 'lib', 'target_name': 'core',
                         'default_features': False, 'features': ['test_tier_required'],
                         'cases': ['existing']}}, ordinary_fast_rules=[
                {'paths': list(paths), 'targets': ['core-lib'], 'reason': 'bounded contract'}])
        return config

    def ordinary_route_cargo(self, arguments, *, list_only=False):
        environment = dict(os.environ)
        environment.pop('RUSTC_WRAPPER', None)
        command = ['cargo', 'test', *arguments, '--offline']
        if list_only:
            command += ['--', '--list']
        result = subprocess.run(command, env=environment, text=True, capture_output=True, timeout=60)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        return result.stdout


class SelectedCargoMountPaths(_ScopeFixtureBase):
    LEAF = 'crates/core/src/bridge/writer.rs'

    def fixture(self, *, test_gate='test', extra_gate=None, local_gate='', defaults=True, optional_forward=False):
        self.write('.gitignore', 'target/\nCargo.lock\n')
        self.write('Cargo.toml', '[workspace]\nresolver="2"\nmembers=["crates/core"]\n')
        self.write('crates/core/Cargo.toml', '[package]\nname="core"\nversion="0.1.0"\nedition="2021"\n'
                   '[features]\ndefault=["transport"]\ntransport=[]\n'
                   'test_tier_required=[]\ntest_tier_full=["test_tier_required"]\n')
        self.write('crates/core/src/lib.rs',
                   '#[cfg(all(not(target_arch="wasm32"), feature="transport"))] mod host;\n')
        host = '#[cfg(not(test))] #[path="bridge/mod.rs"] mod production;\n'
        if test_gate is not None:
            host += '#[cfg(' + test_gate + ')] #[path="bridge/mod.rs"] mod test_bridge;\n'
        if extra_gate is not None:
            host += extra_gate + ' #[path="bridge/mod.rs"] mod extra;\n'
        self.write('crates/core/src/host.rs', host)
        self.write('crates/core/src/bridge/mod.rs', 'mod writer;\n'
                   '#[test] fn required() { assert_eq!(writer::value(), 2); }\n')
        if optional_forward:
            self.write('Cargo.toml', '[workspace]\nresolver="2"\nmembers=["crates/core", "crates/wire"]\n')
            self.write('crates/wire/Cargo.toml', '[package]\nname="wire"\nversion="0.1.0"\n'
                       '[features]\nlibp2p=[]\n')
            self.write('crates/wire/src/lib.rs', '#[cfg(feature="libp2p")] pub fn value() -> u8 { 2 }\n')
            self.write('crates/core/Cargo.toml', Path('crates/core/Cargo.toml').read_text()
                       + 'node-libp2p=["wire/libp2p", "activate-wire"]\nactivate-wire=["dep:wire"]\n'
                       + '[target.\'cfg(not(target_arch="wasm32"))\'.dependencies]\n'
                       + 'wire={path="../wire", optional=true}\n')
            self.write('crates/core/src/lib.rs',
                       '#[cfg(all(not(target_arch="wasm32"), feature="node-libp2p"))] mod host;\n')
        self.write(self.LEAF, local_gate + 'pub fn value() -> u8 { 1 }\n')
        base = self.commit()
        self.write(self.LEAF, local_gate + ('pub fn value() -> u8 { wire::value() }\n' if optional_forward
                                          else 'pub fn value() -> u8 { 2 }\n'))
        config = self.bounded_config((self.LEAF,))
        config['fast_execution_version'] = 1
        config['architecture_build_policy_version'] = 1
        config['ordinary_fast_component_rules'] = [dict(
            match=['crates/core/src/**'], exclude=['crates/core/src/bin/**'],
            targets=['core-lib'], reason='complete selected library')]
        config['ordinary_fast_targets']['core-lib'].update(
            default_features=defaults, cases=['host::test_bridge::required'])
        if optional_forward:
            config['ordinary_fast_targets']['core-lib'].update(
                default_features=False, features=['node-libp2p', 'test_tier_required'])
        return config, base, self.commit()

    def test_selected_test_route_does_not_and_the_production_only_mount(self):
        config, base, head = self.fixture(test_gate='all(test, feature="transport")')
        plan = selector.select(config, base, head, profile='pr-fast')
        self.assertFalse(plan['test_policy_changed'])
        self.assertEqual(plan['test_policy_paths'], [])
        self.assertEqual(plan['ordinary_fast_targets'], [config['ordinary_fast_targets']['core-lib']])
        self.assertEqual(plan['ordinary_execution'], 'inline')
        output = self.ordinary_route_cargo(['-p', 'core', '--lib', '--features', 'test_tier_required'])
        self.assertIn('host::test_bridge::required ... ok', output)
        self.assertIn('1 passed; 0 failed', output)

    def test_selected_optional_forwarding_matches_actual_node_style_cargo_tuple(self):
        config, base, head = self.fixture(optional_forward=True)
        plan = selector.select(config, base, head, profile='pr-fast')
        self.assertFalse(plan['test_policy_changed'])
        self.assertEqual(plan['ordinary_fast_targets'], [config['ordinary_fast_targets']['core-lib']])
        output = self.ordinary_route_cargo(['-p', 'core', '--lib', '--no-default-features',
                                           '--features', 'node-libp2p,test_tier_required'])
        self.assertIn('host::test_bridge::required ... ok', output)
        self.assertIn('1 passed; 0 failed', output)

    def test_explicit_optional_feature_proof_is_order_independent_and_worker_stays_strict(self):
        for edges in (['wire/libp2p', 'activate'], ['activate', 'wire/libp2p']):
            manifest = {'features': {'node-libp2p': edges, 'activate': ['dep:wire', 'node-libp2p']},
                        'target': {'cfg(unix)': {'dependencies': {'wire': {'optional': True}}}}}
            with self.subTest(edges=edges):
                self.assertEqual(selector.local_feature_closure(
                    manifest, ['node-libp2p'], include_dev=True, allow_enabled_optional=True),
                    {'node-libp2p', 'activate'})
                with self.assertRaises(selector.TestPolicyError):
                    selector.local_feature_closure(manifest, ['node-libp2p'], include_dev=True)
                with self.assertRaises(selector.TestPolicyError):
                    selector.worker_local_feature_closure(manifest, ['node-libp2p'])

    def test_optional_implicit_weak_missing_and_ambiguous_declarations_remain_rejected(self):
        base = {'features': {'node-libp2p': ['wire/libp2p', 'activate'], 'activate': ['dep:wire']},
                'target': {'cfg(unix)': {'dependencies': {'wire': {'optional': True}}}}}
        for mode in ('not-activated', 'weak', 'missing', 'duplicate', 'inconsistent', 'unknown-optional'):
            manifest = copy.deepcopy(base)
            if mode == 'not-activated':
                manifest['features']['node-libp2p'] = ['wire/libp2p']
            elif mode == 'weak':
                manifest['features']['node-libp2p'][0] = 'wire?/libp2p'
            elif mode == 'missing':
                manifest['target'] = {}
            elif mode in ('duplicate', 'inconsistent'):
                manifest['target']['cfg(windows)'] = {'dependencies': {'wire': {'optional': mode == 'duplicate'}}}
            else:
                manifest['target']['cfg(unix)']['dependencies']['wire']['optional'] = 'true'
            with self.subTest(mode=mode), self.assertRaises(selector.TestPolicyError):
                selector.local_feature_closure(manifest, ['node-libp2p'], include_dev=True, allow_enabled_optional=True)

    def test_unselected_full_unknown_and_opaque_routes_do_not_supply_proof(self):
        variants = (
            {'test_gate': None},
            {'test_gate': 'all(test, feature="test_tier_full")'},
            {'test_gate': 'all(test, unknown_target)'},
            {'defaults': False},
            {'local_gate': '#![cfg(feature="test_tier_full")]\n'},
            {'extra_gate': '#[cfg(feature="test_tier_full")]'},
            {'extra_gate': '#[cfg(unknown_target)]'},
            {'extra_gate': '#[opaque]'},
        )
        for options in variants:
            config, base, head = self.fixture(**options)
            with self.subTest(options=options):
                plan = selector.select(config, base, head, profile='pr-fast')
                self.assertTrue(plan['test_policy_changed'])
                self.assertIn(self.LEAF, plan['test_policy_paths'])
                self.assertNotIn('ordinary_fast_targets', plan)

    def test_inline_literal_path_test_module_does_not_poison_sibling_component_inline_selection(self):
        self.write('.gitignore', 'target/\nCargo.lock\n')
        self.write('Cargo.toml', '[workspace]\nresolver="2"\nmembers=["crates/core"]\n')
        self.write(
            'crates/core/Cargo.toml',
            '[package]\nname="core"\nversion="0.1.0"\nedition="2021"\n'
            '[features]\ndefault=[]\ntest_tier_required=[]\n'
            'test_tier_full=["test_tier_required"]\ncustom_off=[]\n',
        )
        self.write('crates/core/src/lib.rs', '#[cfg(not(target_arch="wasm32"))] include!("native.rs");\n')
        self.write(
            'crates/core/src/native.rs',
            'mod events {\n'
            '    #[cfg(test)]\n'
            '    #[path = "recipe_origin_tests.rs"]\n'
            '    pub(crate) mod recipe_origin_tests;\n'
            '}\n'
            'mod world;\n',
        )
        self.write('crates/core/src/events/recipe_origin_tests.rs', '#[test] fn origin_ok() {}\n')
        self.write(
            'crates/core/src/world/mod.rs',
            'pub mod governance;\n#[test] fn existing() { assert_eq!(governance::val(), 2); }\n',
        )
        self.write('crates/core/src/world/governance.rs', 'pub fn val() -> u8 { 1 }\n')
        base = self.commit()
        self.write('crates/core/src/world/governance.rs', 'pub fn val() -> u8 { 2 }\n')
        head = self.commit()

        config = self.bounded_config(('crates/core/src/world/governance.rs',))
        config['fast_execution_version'] = 1
        config['architecture_build_policy_version'] = 1
        config['ordinary_fast_component_rules'] = [
            dict(
                match=['crates/core/src/**'],
                exclude=['crates/core/src/bin/**'],
                targets=['core-lib'],
                reason='complete selected library',
            )
        ]
        config['ordinary_fast_targets']['core-lib'].update(
            default_features=False,
            features=['test_tier_required'],
            cases=['world::existing'],
        )
        plan = selector.select(config, base, head, profile='pr-fast')
        self.assertFalse(plan['test_policy_changed'])
        self.assertEqual(plan['test_policy_paths'], [])
        self.assertEqual(plan['ordinary_execution'], 'inline')
        self.assertEqual(plan['architecture']['build_policy'], 'ordinary-targets')
        summary = selector.explain_plan_fallbacks(plan)
        self.assertEqual(summary['execution_tier'], 'targeted-inline')
        self.assertFalse(summary['is_fallback'])

        # Inherited gates on the inline #[path] child must still be enforced.
        for gate_feat in ('test_tier_full', 'custom_off'):
            self.write(
                'crates/core/src/native.rs',
                'mod events {\n'
                f'    #[cfg(all(test, feature = "{gate_feat}"))]\n'
                '    #[path = "recipe_origin_tests.rs"]\n'
                '    pub(crate) mod recipe_origin_tests;\n'
                '}\n'
                'mod world;\n',
            )
            self.write('crates/core/src/events/recipe_origin_tests.rs', '#[test] fn origin_ok() {}\n')
            gated_base = self.commit()
            self.write(
                'crates/core/src/events/recipe_origin_tests.rs',
                '#[test] fn origin_ok() {}\n#[test] fn added_case() {}\n',
            )
            gated_head = self.commit()
            with self.subTest(gate_feat=gate_feat):
                if gate_feat == 'custom_off':
                    with self.assertRaisesRegex(selector.TestPolicyError, 'validated test feature combinations'):
                        selector.select(config, gated_base, gated_head, profile='pr-fast')
                else:
                    fallback_plan = selector.select(config, gated_base, gated_head, profile='pr-fast')
                    self.assertTrue(fallback_plan['test_policy_changed'])
                    self.assertIn(
                        'crates/core/src/events/recipe_origin_tests.rs',
                        fallback_plan['test_policy_paths'],
                    )
                    self.assertTrue(selector.explain_plan_fallbacks(fallback_plan)['is_fallback'])

    def test_struct_field_attribute_before_closing_brace_does_not_leak_to_following_path_module(self):
        self.write('.gitignore', 'target/\nCargo.lock\n')
        self.write('Cargo.toml', '[workspace]\nresolver="2"\nmembers=["crates/core"]\n')
        self.write(
            'crates/core/Cargo.toml',
            '[package]\nname="core"\nversion="0.1.0"\nedition="2021"\n'
            '[features]\ndefault=[]\ntest_tier_required=[]\ntest_tier_full=["test_tier_required"]\n',
        )
        self.write(
            'crates/core/src/lib.rs',
            'pub struct Header {\n'
            '    #[allow(dead_code)]\n'
            '    pub version: u32\n'
            '}\n'
            '#[path = "journal.rs"]\n'
            'pub mod journal;\n'
            '#[test] fn existing() { assert_eq!(journal::seq(), 2); }\n',
        )
        self.write('crates/core/src/journal.rs', 'pub fn seq() -> u32 { 1 }\n')
        base = self.commit()
        self.write('crates/core/src/journal.rs', 'pub fn seq() -> u32 { 2 }\n')
        head = self.commit()

        config = self.bounded_config(('crates/core/src/journal.rs',))
        config['fast_execution_version'] = 1
        config['architecture_build_policy_version'] = 1
        config['ordinary_fast_component_rules'] = [
            dict(
                match=['crates/core/src/**'],
                exclude=['crates/core/src/bin/**'],
                targets=['core-lib'],
                reason='complete selected library',
            )
        ]
        config['ordinary_fast_targets']['core-lib'].update(
            default_features=False,
            features=['test_tier_required'],
            cases=['existing'],
        )
        plan = selector.select(config, base, head, profile='pr-fast')
        self.assertFalse(plan['test_policy_changed'])
        self.assertEqual(plan['test_policy_paths'], [])
        self.assertEqual(plan['ordinary_execution'], 'inline')

    def test_non_root_main_and_dual_include_mod_inline_literal_path_stay_conservative(self):
        # 1. `src/lib.rs` mounts `mod main;` where `src/main.rs` has an inline
        #    `mod outer { #[path = "checks.rs"] mod checks; }`: `cargo test --lib`
        #    executes `src/main/outer/checks.rs`, NOT the bin root's `src/outer/checks.rs`.
        self.write('.gitignore', 'target/\nCargo.lock\n')
        self.write('Cargo.toml', '[workspace]\nresolver="2"\nmembers=["crates/core"]\n')
        self.write(
            'crates/core/Cargo.toml',
            '[package]\nname="core"\nversion="0.1.0"\nedition="2021"\n'
            '[features]\ndefault=[]\ntest_tier_required=[]\ntest_tier_full=["test_tier_required"]\n',
        )
        self.write('crates/core/src/lib.rs', 'mod main;\n#[test] fn existing() {}\n')
        self.write(
            'crates/core/src/main.rs',
            'mod outer {\n    #[path = "checks.rs"]\n    mod checks;\n}\npub fn main() {}\n',
        )
        self.write('crates/core/src/main/outer/checks.rs', '#[test] fn lib_child() {}\n')
        decoy = 'crates/core/src/outer/checks.rs'
        self.write(decoy, '#[test] fn bin_only_test() {}\n')
        base = self.commit()
        self.write(decoy, '#[test] fn bin_only_test() { panic!("boom"); }\n#[test] fn new_bin_case() {}\n')
        head = self.commit()

        config = self.bounded_config((decoy,))
        config['fast_execution_version'] = 1
        config['architecture_build_policy_version'] = 1
        config['ordinary_fast_component_rules'] = [
            dict(
                match=['crates/core/src/**'],
                exclude=['crates/core/src/bin/**'],
                targets=['core-lib'],
                reason='complete selected library',
            )
        ]
        config['ordinary_fast_targets']['core-lib'].update(
            default_features=False,
            features=['test_tier_required'],
            cases=['existing'],
        )
        plan = selector.select(config, base, head, profile='pr-fast')
        self.assertTrue(plan['test_policy_changed'])
        self.assertIn(decoy, plan['test_policy_paths'])
        self.assertNotIn('ordinary_fast_targets', plan)

        # 2. A file included via `include!("shared.rs")` in an integration target
        #    but mounted as `mod shared;` in `src/lib.rs` must not authorize the
        #    sibling `src/outer/checks.rs` route under `core-lib`.
        self.write('crates/core/src/lib.rs', 'mod shared;\n#[test] fn existing() {}\n')
        self.write(
            'crates/core/src/shared.rs',
            'mod outer {\n    #[path = "checks.rs"]\n    mod checks;\n}\n',
        )
        self.write('crates/core/src/shared/outer/checks.rs', '#[test] fn lib_child() {}\n')
        self.write('crates/core/tests/other.rs', '#![cfg(feature="test_tier_full")]\ninclude!("../src/shared.rs");\n')
        self.write(decoy, '#[test] fn integration_only() {}\n')
        dual_base = self.commit()
        self.write(decoy, '#[test] fn integration_only() {}\n#[test] fn added_integration_only() {}\n')
        dual_head = self.commit()
        dual_plan = selector.select(config, dual_base, dual_head, profile='pr-fast')
        self.assertTrue(dual_plan['test_policy_changed'])
        self.assertIn(decoy, dual_plan['test_policy_paths'])
        self.assertNotIn('ordinary_fast_targets', dual_plan)


class WorkspaceMemberCargoAndScopedCfgTests(_ScopeFixtureBase):
    ROOT_TOML = (
        '[workspace]\n'
        'members=["crates/oasis7_runtime", "crates/oasis7_runtime_host", '
        '"crates/oasis7_chain_runtime", "crates/oasis7_context", "crates/oasis7_viewer"]\n'
        'resolver="2"\n'
        '[workspace.dependencies]\n'
        'serde = "1.0"\n'
    )

    BASE_LOCK = (
        'version = 3\n\n'
        '[[package]]\nname = "oasis7_chain_runtime"\nversion = "0.1.0"\n'
        'dependencies = ["oasis7_runtime_host"]\n\n'
        '[[package]]\nname = "oasis7_context"\nversion = "0.1.0"\n\n'
        '[[package]]\nname = "oasis7_runtime"\nversion = "0.1.0"\n\n'
        '[[package]]\nname = "oasis7_runtime_host"\nversion = "0.1.0"\n'
        'dependencies = ["oasis7_runtime"]\n\n'
        '[[package]]\nname = "oasis7_viewer"\nversion = "0.1.0"\n\n'
        '[[package]]\nname = "serde"\nversion = "1.0.210"\n'
        'source = "registry+https://github.com/rust-lang/crates.io-index"\n'
        'checksum = "c8e3592472072e6e22e0a54d5904d9febf8508f65fb8552499a1abc7d1078c3a"\n'
    )

    def setUp(self):
        super().setUp()
        self.config = json.loads((HERE / 'ci-required-scope.json').read_text())
        self.write('Cargo.toml', self.ROOT_TOML)
        self.write('Cargo.lock', self.BASE_LOCK)
        self.write('crates/oasis7_runtime/Cargo.toml', '[package]\nname="oasis7_runtime"\nversion="0.1.0"\nedition="2021"\n')
        self.write('crates/oasis7_runtime/src/lib.rs', 'pub fn rt() {}\n')
        self.write(
            'crates/oasis7_runtime_host/Cargo.toml',
            '[package]\nname="oasis7_runtime_host"\nversion="0.1.0"\nedition="2021"\n'
            '[dependencies]\noasis7_runtime={path="../oasis7_runtime"}\n',
        )
        self.write('crates/oasis7_runtime_host/src/lib.rs', 'pub fn host() {}\n')
        self.write(
            'crates/oasis7_chain_runtime/Cargo.toml',
            '[package]\nname="oasis7_chain_runtime"\nversion="0.1.0"\nedition="2021"\n'
            '[dependencies]\noasis7_runtime_host={path="../oasis7_runtime_host"}\n',
        )
        self.write('crates/oasis7_chain_runtime/build.rs', 'fn main() {}\n')
        self.write('crates/oasis7_chain_runtime/src/lib.rs', 'pub fn chain() {}\n')
        self.write('crates/oasis7_context/Cargo.toml', '[package]\nname="oasis7_context"\nversion="0.1.0"\nedition="2021"\n')
        self.write('crates/oasis7_context/src/lib.rs', 'pub fn ctx() {}\n')
        self.write('crates/oasis7_viewer/Cargo.toml', '[package]\nname="oasis7_viewer"\nversion="0.1.0"\nedition="2021"\n')
        self.write('crates/oasis7_viewer/src/lib.rs', 'pub fn view() {}\n')
        self.base = self.commit()

    def test_registry_retirement_shadow_requires_exact_manifest_delta(self):
        registry = 'scripts/cargo-dev-architecture.json'
        path = 'crates/oasis7_runtime_host/Cargo.toml'
        target = 'crates/oasis7_runtime/Cargo.toml'
        owner = 'oasis7_runtime_host'
        old_manifest = Path(path).read_text() + (
            '[dev-dependencies]\noasis7_runtime={path="../oasis7_runtime",'
            'default-features=false,features=["alpha","beta"]}\n')
        self.write(path, old_manifest)
        self.write(target, Path(target).read_text() + '[features]\nalpha=[]\nbeta=[]\n')

        def entry(feature):
            return dict(fact=['internal-dependency-feature', owner, path, 'oasis7_runtime',
                              target, 'dev', '<unconditional>', 'oasis7_runtime', feature],
                        state='active', reason='existing request', owner_role='fixture',
                        issue=1, exit_condition='retire after proof')

        def write_registry(entries, rules=None):
            self.write(registry, json.dumps(dict(revision=1, rules=rules or [], source_rules=[],
                                                feature_policy=dict(revision=1, entries=entries))))

        write_registry([entry('alpha'), entry('beta')])
        # A separate implicit build-script owner must remain covered even
        # though it is not a reverse consumer of the retired request.
        self.write('crates/oasis7_context/build.rs', 'fn main() {}\n')
        capability = 'architecture_registry_retirement_version'
        # Exercise the previous generation even when production enables v1 / feature-policy scope v1.
        self.config.pop(capability, None)
        self.config.pop('architecture_feature_policy_scope_version', None)
        self.write('scripts/ci-required-scope.json', json.dumps(self.config))
        old_policy = self.commit()
        enabled = dict(self.config, **{capability: 1})
        self.write('scripts/ci-required-scope.json', json.dumps(enabled))
        base = self.commit()
        retired = old_manifest.replace(',features=["alpha","beta"]', '')
        write_registry([])
        self.write(path, retired)
        head = self.commit()
        reason = 'feature registry manifest retirement proof shadow: owners=1; routing unchanged'
        for profile in ('pr-fast', 'main-fast'):
            plan = selector.select(self.config, base, head, profile=profile, policy_ref=base)
            self.assertEqual(plan['scope'], 'targeted', plan['reasons'])
            self.assertEqual(plan['architecture']['mode'], 'full')
            self.assertEqual(plan['windows_qualification']['mode'], 'full')
            self.assertIn(reason, plan['reasons'])
            active = selector.select(enabled, base, head, profile=profile, policy_ref=base)
            self.assertEqual(active['architecture']['mode'], 'targeted', active['reasons'])
            self.assertEqual(active['architecture']['registry_retirement_version'], 1)
            self.assertIn(owner, active['architecture']['packages'])
            self.assertIn('oasis7_chain_runtime', active['architecture']['packages'])
            self.assertIn('oasis7_context', active['architecture']['packages'])
            self.assertNotIn('oasis7_viewer', active['architecture']['packages'])
            self.assertEqual(active['windows_qualification'], plan['windows_qualification'])
            self.assertEqual({k: v for k, v in active.items() if k not in ('architecture', 'reasons')},
                             {k: v for k, v in plan.items() if k not in ('architecture', 'reasons')})
            for cfg, policy in ((dict(enabled, **{capability: 2}), base),
                                (dict(enabled, **{capability: True}), base),
                                (enabled, old_policy)):
                fallback = selector.select(cfg, base, head, profile=profile, policy_ref=policy)
                self.assertEqual(fallback['architecture']['mode'], 'full')
                self.assertNotIn('registry_retirement_version', fallback['architecture'])

        for name, manifest, entries, rules in (
                ('missing-retirement', old_manifest, [], None),
                ('unregistered-removal', retired, [entry('beta')], None),
                ('default-change', retired.replace('default-features=false', 'default-features=true'), [], None),
                ('rule-change', retired, [], [{'key': 'changed'}]),
                ('replaced-feature', old_manifest.replace('["alpha","beta"]', '["gamma"]'), [], None)):
            with self.subTest(name=name):
                self.git('checkout', '-q', base)
                self.write(path, manifest)
                write_registry(entries, rules)
                candidate = self.commit()
                plan = selector.select(enabled, base, candidate, profile='pr-fast', policy_ref=base)
                self.assertNotIn(reason, plan['reasons'])
                self.assertEqual(plan['architecture']['mode'], 'full')
        self.git('checkout', '-q', head)
        self.write('crates/oasis7_context/src/lib.rs', 'pub fn mixed() {}\n')
        mixed = selector.select(enabled, base, self.commit(), profile='pr-fast', policy_ref=base)
        self.assertNotIn(reason, mixed['reasons'])
        self.assertEqual(mixed['architecture']['mode'], 'full')

    def test_feature_policy_scope_v1_routes_consumed_retired_mixed_rs_lock_and_exempts_reviewed_build_rs(self):
        import hashlib
        registry = 'scripts/cargo-dev-architecture.json'
        path = 'crates/oasis7_runtime_host/Cargo.toml'
        target = 'crates/oasis7_runtime/Cargo.toml'
        owner = 'oasis7_runtime_host'
        ctx_build = 'fn main() { println!("cargo:rerun-if-changed=Cargo.lock"); }\n'
        self.write('crates/oasis7_context/build.rs', ctx_build)
        ctx_sha = hashlib.sha256(ctx_build.encode('utf-8')).hexdigest()

        base_host = (
            '[package]\nname="oasis7_runtime_host"\nversion="0.1.0"\nedition="2021"\n'
            '[dependencies]\noasis7_runtime={path="../oasis7_runtime"}\n'
            '[dev-dependencies]\noasis7_runtime={path="../oasis7_runtime",'
            'default-features=false,features=["alpha","beta"]}\n'
        )
        self.write(path, base_host)
        self.write(target, Path(target).read_text() + '[features]\nalpha=[]\nbeta=[]\ngamma=[]\ndelta=[]\n')

        def feat_entry(feature, state='active'):
            return dict(
                fact=['internal-dependency-feature', owner, path, 'oasis7_runtime',
                      target, 'dev', '<unconditional>', 'oasis7_runtime', feature],
                state=state, reason='fixture transition', owner_role='fixture',
                issue=8620, exit_condition='retire after migration',
            )

        no_default_entry = dict(
            fact=['internal-no-default', owner, path, 'oasis7_runtime',
                  target, 'dev', '<unconditional>', 'oasis7_runtime'],
            state='active', reason='no default dev request', owner_role='fixture',
            issue=8620, exit_condition='retire after migration',
        )

        def write_registry(entries, rules=None, source_rules=None):
            self.write(registry, json.dumps(dict(
                revision=1,
                rules=rules or [],
                source_rules=source_rules or [],
                feature_policy=dict(revision=1, entries=entries),
            )))

        capability = 'architecture_feature_policy_scope_version'
        cfg_base = copy.deepcopy(self.config)
        cfg_base['reviewed_member_build_scripts'] = [
            *(e for e in cfg_base.get('reviewed_member_build_scripts', ()) if e.get('package') != 'oasis7_context'),
            {'package': 'oasis7_context', 'script': 'crates/oasis7_context/build.rs', 'sha256': ctx_sha},
        ]
        base_entries = [no_default_entry, feat_entry('alpha', 'active'),
                        feat_entry('beta', 'active'), feat_entry('gamma', 'pending')]
        write_registry(base_entries)

        legacy_cfg = copy.deepcopy(cfg_base)
        legacy_cfg.pop(capability, None)
        self.write('scripts/ci-required-scope.json', json.dumps(legacy_cfg))
        old_policy = self.commit()

        enabled = dict(cfg_base, **{capability: 1})
        self.write('scripts/ci-required-scope.json', json.dumps(enabled))
        base = self.commit()

        # Positive 1: pre-approved pending -> active consumption + active retirement (#8607 pattern).
        # Reviewed unchanged build.rs owner oasis7_context is exempted from host-reader seeds.
        consumed_manifest = base_host.replace('features=["alpha","beta"]', 'features=["beta","gamma"]')
        consumed_entries = [no_default_entry, feat_entry('beta', 'active'), feat_entry('gamma', 'active')]
        self.write(path, consumed_manifest)
        write_registry(consumed_entries)
        consumed_head = self.commit()
        for profile in ('pr-fast', 'main-fast'):
            plan = selector.select(enabled, base, consumed_head, profile=profile, policy_ref=base)
            self.assertEqual(plan['scope'], 'targeted', plan['reasons'])
            self.assertEqual(plan['architecture']['mode'], 'targeted', plan['reasons'])
            self.assertEqual(plan['architecture']['feature_policy_scope_version'], 1)
            self.assertNotIn('registry_retirement_version', plan['architecture'])
            self.assertEqual(plan['architecture']['packages'], ['oasis7_chain_runtime', 'oasis7_runtime_host'])
            self.assertEqual(
                plan['windows_qualification'],
                {'version': 1, 'mode': 'targeted', 'packages': ['oasis7_chain_runtime', 'oasis7_runtime_host']},
            )
            for holdback_cfg, holdback_policy in (
                (dict(enabled, **{capability: 2}), base),
                (dict(enabled, **{capability: True}), base),
                (enabled, old_policy),
            ):
                fb = selector.select(holdback_cfg, base, consumed_head, profile=profile, policy_ref=holdback_policy)
                self.assertEqual(fb['architecture']['mode'], 'full')
                self.assertEqual(fb['windows_qualification']['mode'], 'full')
                self.assertNotIn('feature_policy_scope_version', fb['architecture'])

        # Stale reviewed_member_build_scripts SHA-256 falls back to seeding that build.rs crate.
        stale_sha_cfg = copy.deepcopy(enabled)
        stale_sha_cfg['reviewed_member_build_scripts'] = [
            {'package': 'oasis7_context', 'script': 'crates/oasis7_context/build.rs', 'sha256': '0' * 64},
        ]
        stale_plan = selector.select(stale_sha_cfg, base, consumed_head, profile='pr-fast', policy_ref=base)
        self.assertEqual(stale_plan['architecture']['mode'], 'targeted')
        self.assertIn('oasis7_context', stale_plan['architecture']['packages'])
        self.assertEqual(stale_plan['windows_qualification']['packages'], stale_plan['architecture']['packages'])

        # Explicit additional group requests never narrow architecture or Windows contracts.
        add_plan = selector.select(enabled, base, consumed_head, additions=['net'], profile='pr-fast', policy_ref=base)
        self.assertEqual(add_plan['architecture']['mode'], 'full')
        self.assertEqual(add_plan['windows_qualification']['mode'], 'full')

        # Candidate without deployed capability in tested_sha scripts/ci-required-scope.json fails closed.
        self.git('checkout', '-q', consumed_head)
        self.write('scripts/ci-required-scope.json', json.dumps(legacy_cfg))
        undeployed_tested = self.commit()
        undeployed_plan = selector.select(enabled, base, undeployed_tested, profile='pr-fast', policy_ref=base)
        self.assertEqual(undeployed_plan['architecture']['mode'], 'full')
        self.assertEqual(undeployed_plan['windows_qualification']['mode'], 'full')

        # Positive 2: complete dev-dependency removal + featureless internal dependency + Cargo.lock + .rs co-edit (#8611 pattern).
        self.git('checkout', '-q', base)
        removed_dep_manifest = (
            '[package]\nname="oasis7_runtime_host"\nversion="0.1.0"\nedition="2021"\n'
            '[dependencies]\noasis7_runtime={path="../oasis7_runtime"}\n'
            'serde={workspace=true}\n'
        )
        updated_lock = self.BASE_LOCK.replace(
            'dependencies = ["oasis7_runtime"]',
            'dependencies = ["oasis7_runtime", "serde"]',
        )
        self.write(path, removed_dep_manifest)
        self.write('Cargo.lock', updated_lock)
        self.write('crates/oasis7_runtime_host/src/lib.rs', 'pub fn host() {}\n#[test]\nfn migrated() {}\n')
        write_registry([feat_entry('gamma', 'pending')])
        mixed_head = self.commit()
        mixed_plan = selector.select(enabled, base, mixed_head, profile='pr-fast', policy_ref=base)
        self.assertEqual(mixed_plan['scope'], 'targeted', mixed_plan['reasons'])
        self.assertEqual(mixed_plan['architecture']['mode'], 'targeted', mixed_plan['reasons'])
        self.assertEqual(mixed_plan['architecture']['feature_policy_scope_version'], 1)
        self.assertEqual(mixed_plan['architecture']['packages'], ['oasis7_chain_runtime', 'oasis7_runtime_host'])
        self.assertEqual(
            mixed_plan['windows_qualification'],
            {'version': 1, 'mode': 'targeted', 'packages': ['oasis7_chain_runtime', 'oasis7_runtime_host']},
        )

        # Negatives: new pending/active authorizations, rule/source_rule mutations, manifest/registry mismatches,
        # and mixed build.rs or control-script edits all fail closed to full architecture + full Windows qualification.
        negatives = (
            ('new-pending-auth', consumed_manifest, [*consumed_entries, feat_entry('delta', 'pending')], None, None, {}),
            ('new-active-auth', base_host.replace('["alpha","beta"]', '["alpha","beta","delta"]'),
             [*base_entries, feat_entry('delta', 'active')], None, None, {}),
            ('unapproved-manifest-feature', base_host.replace('["alpha","beta"]', '["beta","delta"]'),
             consumed_entries, None, None, {}),
            ('missing-manifest-retirement', base_host,
             [no_default_entry, feat_entry('beta', 'active'), feat_entry('gamma', 'pending')], None, None, {}),
            ('default-features-mismatch', consumed_manifest.replace('default-features=false,', ''),
             consumed_entries, None, None, {}),
            ('underscore-default-features',
             consumed_manifest.replace('default-features=false', 'default_features=false'),
             [feat_entry('beta', 'active'), feat_entry('gamma', 'active')], None, None, {}),
            ('rules-changed', consumed_manifest, consumed_entries, [{'key': 'changed'}], None, {}),
            ('source-rules-changed', consumed_manifest, consumed_entries, None, [{'key': 'changed'}], {}),
            ('mixed-build-rs', consumed_manifest, consumed_entries, None, None,
             {'crates/oasis7_runtime_host/build.rs': 'fn main() {}\n'}),
            ('mixed-checker-py', consumed_manifest, consumed_entries, None, None,
             {'scripts/cargo-dev-architecture.py': '# changed\n'}),
        )
        for name, manifest_body, reg_entries, rules, srules, extra_files in negatives:
            with self.subTest(negative=name):
                self.git('checkout', '-q', base)
                self.write(path, manifest_body)
                write_registry(reg_entries, rules=rules, source_rules=srules)
                for extra_path, extra_body in extra_files.items():
                    self.write(extra_path, extra_body)
                cand = self.commit()
                neg_plan = selector.select(enabled, base, cand, profile='pr-fast', policy_ref=base)
                self.assertEqual(neg_plan['architecture']['mode'], 'full', name)
                self.assertEqual(neg_plan['windows_qualification']['mode'], 'full', name)
                self.assertNotIn('feature_policy_scope_version', neg_plan['architecture'], name)

        # Workspace inheritance TOML normalization:
        # 1) workspace=true + package="serde" masking an unapproved internal feature fails closed.
        # 2) workspace=true + default-features=false over wspec default-features=true fails closed.
        # 3) workspace=true + default-features=true over wspec default-features=false retires internal-no-default cleanly.
        self.git('checkout', '-q', base)
        ws_root_toml = (
            self.ROOT_TOML
            + 'oasis7_runtime = { path = "crates/oasis7_runtime" }\n'
            + 'oasis7_context = { path = "crates/oasis7_context", default-features = false }\n'
        )
        self.write('Cargo.toml', ws_root_toml)
        ctx_no_default = dict(
            fact=['internal-no-default', owner, path, 'oasis7_context',
                  'crates/oasis7_context/Cargo.toml', 'dev', '<unconditional>', 'oasis7_context'],
            state='active', reason='ws no-default', owner_role='fixture',
            issue=8620, exit_condition='retire after migration',
        )
        ws_host_base = (
            base_host
            + 'oasis7_context={workspace=true}\n'
        )
        self.write(path, ws_host_base)
        ws_base_entries = [*base_entries, ctx_no_default]
        write_registry(ws_base_entries)
        ws_base = self.commit()

        for ws_neg_name, ws_manifest, ws_entries in (
            (
                'workspace-package-mask',
                ws_host_base.replace(
                    'oasis7_runtime={path="../oasis7_runtime",default-features=false,features=["alpha","beta"]}',
                    'oasis7_runtime={workspace=true,package="serde",features=["delta"]}',
                ),
                [feat_entry('gamma', 'pending'), ctx_no_default],
            ),
            (
                'workspace-ignored-false-default',
                ws_host_base.replace(
                    'oasis7_runtime={path="../oasis7_runtime",default-features=false,features=["alpha","beta"]}',
                    'oasis7_runtime={workspace=true,default-features=false,features=["beta","gamma"]}',
                ),
                [*consumed_entries, ctx_no_default],
            ),
        ):
            with self.subTest(ws_negative=ws_neg_name):
                self.git('checkout', '-q', ws_base)
                self.write(path, ws_manifest)
                write_registry(ws_entries)
                ws_cand = self.commit()
                ws_plan = selector.select(enabled, ws_base, ws_cand, profile='pr-fast', policy_ref=ws_base)
                self.assertEqual(ws_plan['architecture']['mode'], 'full', ws_neg_name)
                self.assertEqual(ws_plan['windows_qualification']['mode'], 'full', ws_neg_name)

        # Re-enabling default features via {workspace=true, default-features=true} retires ctx_no_default 1-for-1.
        self.git('checkout', '-q', ws_base)
        self.write(path, ws_host_base.replace('oasis7_context={workspace=true}',
                                              'oasis7_context={workspace=true,default-features=true}'))
        write_registry(base_entries)
        reenable_head = self.commit()
        reenable_plan = selector.select(enabled, ws_base, reenable_head, profile='pr-fast', policy_ref=ws_base)
        self.assertEqual(reenable_plan['architecture']['mode'], 'targeted', reenable_plan['reasons'])
        self.assertEqual(reenable_plan['architecture']['feature_policy_scope_version'], 1)

        # Dual-leg PR merge-commit: valid (base, consumed_head) leg paired with an unaligned (target, evil_merge) leg fails closed.
        self.git('checkout', '-q', base)
        self.write('crates/oasis7_viewer/src/lib.rs', 'pub fn view() {}\npub fn target_advance() {}\n')
        target_sha = self.commit()
        self.git('checkout', '-q', consumed_head)
        self.git('merge', '--no-edit', '-q', target_sha)
        # Tamper the merge commit manifest without matching registry delta on the (target, evil_merge) leg.
        self.write(path, base_host.replace('["alpha","beta"]', '["beta","delta"]'))
        self.git('add', path)
        self.git('-c', 'user.email=test@example.com', '-c', 'user.name=Test',
                 'commit', '--amend', '--no-edit', '-q')
        evil_merge = self.git('rev-parse', 'HEAD')
        evil_plan = selector.select(
            enabled, base, consumed_head, test_head=evil_merge, profile='pr-fast', policy_ref=target_sha,
        )
        self.assertEqual(evil_plan['architecture']['mode'], 'full')
        self.assertEqual(evil_plan['windows_qualification']['mode'], 'full')
        self.assertNotIn('feature_policy_scope_version', evil_plan['architecture'])


    def test_workspace_member_manifest_and_internal_lock_edges_scope_and_include_lock_consumers(self):
        self.write(
            'crates/oasis7_runtime_host/Cargo.toml',
            '[package]\nname="oasis7_runtime_host"\nversion="0.1.0"\nedition="2021"\n'
            '[dependencies]\noasis7_runtime={path="../oasis7_runtime"}\n'
            'oasis7_context={path="../oasis7_context"}\nserde={workspace=true}\n',
        )
        updated_lock = self.BASE_LOCK.replace(
            'dependencies = ["oasis7_runtime"]',
            'dependencies = ["oasis7_context", "oasis7_runtime", "serde"]',
        )
        self.write('Cargo.lock', updated_lock)
        head = self.commit()
        plan = selector.select(self.config, self.base, head, profile='pr-fast')
        self.assertEqual(plan['scope'], 'targeted', plan['reasons'])
        self.assertEqual(
            set(plan['groups']),
            {'baseline', 'rust_baseline', 'cargo_tooling_contracts', 'oasis7_required', 'workspace_support'},
        )
        self.assertEqual(plan['workspace_support_profiles'], ['action_seed_codegen'])
        self.assertEqual(plan['affected_packages'], ['oasis7_chain_runtime', 'oasis7_runtime_host'])
        self.assertEqual(plan['oasis7_required_packages'], ['oasis7_chain_runtime', 'oasis7_runtime_host'])
        self.assertNotIn('ordinary_fast_targets', plan)
        self.assertEqual(plan['architecture']['mode'], 'targeted')
        self.assertNotEqual(plan['architecture'].get('build_policy'), 'ordinary-targets')
        self.assertTrue(any('scoped workspace member Cargo manifest/lockfile changed: Cargo.lock' == r
                            for r in plan['reasons']))

        # Even if oasis7_context Cargo.toml changes + Cargo.lock changes, generated_inputs native-Cargo.lock
        # ensures oasis7_chain_runtime stays in oasis7_required_packages!
        self.git('checkout', '-q', self.base)
        self.write(
            'crates/oasis7_context/Cargo.toml',
            '[package]\nname="oasis7_context"\nversion="0.1.0"\nedition="2021"\n'
            '[dependencies]\nserde={workspace=true}\n',
        )
        ctx_lock = self.BASE_LOCK.replace(
            '[[package]]\nname = "oasis7_context"\nversion = "0.1.0"\n',
            '[[package]]\nname = "oasis7_context"\nversion = "0.1.0"\ndependencies = ["serde"]\n',
        )
        self.write('Cargo.lock', ctx_lock)
        ctx_head = self.commit()
        ctx_plan = selector.select(self.config, self.base, ctx_head, profile='pr-fast')
        self.assertEqual(ctx_plan['scope'], 'targeted', ctx_plan['reasons'])
        self.assertIn('oasis7_chain_runtime', ctx_plan['oasis7_required_packages'])
        self.assertNotIn('command_center', ctx_plan['groups'])
        self.assertFalse(ctx_plan['command_center_package'])
        self.assertEqual(ctx_plan.get('command_center_offline_version'), 1)
        self.assertNotIn('viewer_js_required', ctx_plan['groups'])
        self.assertNotIn('site_quality', ctx_plan['groups'])

        # Old baseline without workspace_member_cargo_manifest_scope_version stays full
        old_cfg = copy.deepcopy(self.config)
        del old_cfg['workspace_member_cargo_manifest_scope_version']
        self.assertEqual(selector.select(old_cfg, self.base, head, profile='pr-fast')['scope'], 'full')

        # Removing an internal member dependency edge still retains reverse consumers across compared graphs
        self.git('checkout', '-q', self.base)
        self.write(
            'crates/oasis7_runtime_host/Cargo.toml',
            '[package]\nname="oasis7_runtime_host"\nversion="0.1.0"\nedition="2021"\n',
        )
        removed_lock = self.BASE_LOCK.replace(
            '[[package]]\nname = "oasis7_runtime_host"\nversion = "0.1.0"\ndependencies = ["oasis7_runtime"]\n',
            '[[package]]\nname = "oasis7_runtime_host"\nversion = "0.1.0"\n',
        )
        self.write('Cargo.lock', removed_lock)
        removed_head = self.commit()
        removed_plan = selector.select(self.config, self.base, removed_head, profile='pr-fast')
        self.assertEqual(removed_plan['scope'], 'targeted', removed_plan['reasons'])
        self.assertEqual(removed_plan['affected_packages'], ['oasis7_chain_runtime', 'oasis7_runtime_host'])
        self.assertEqual(removed_plan['oasis7_required_packages'], ['oasis7_chain_runtime', 'oasis7_runtime_host'])

    def test_workspace_member_manifest_rejects_unsafe_manifest_or_lock_mutations(self):
        valid_member = (
            '[package]\nname="oasis7_runtime_host"\nversion="0.1.0"\nedition="2021"\n'
            '[dependencies]\noasis7_runtime={path="../oasis7_runtime"}\nserde={workspace=true}\n'
        )
        cases = [
            ('lone_lock', {'Cargo.lock': self.BASE_LOCK + '\n'}),
            ('root_toml', {'Cargo.toml': self.ROOT_TOML + '# root comment\n',
                           'crates/oasis7_runtime_host/Cargo.toml': valid_member}),
            ('ext_lock_checksum', {
                'crates/oasis7_runtime_host/Cargo.toml': valid_member,
                'Cargo.lock': self.BASE_LOCK.replace('1.0.210', '1.0.211'),
            }),
            ('other_member_lock_edge', {
                'crates/oasis7_runtime_host/Cargo.toml': valid_member,
                'Cargo.lock': self.BASE_LOCK.replace(
                    '[[package]]\nname = "oasis7_viewer"\nversion = "0.1.0"\n',
                    '[[package]]\nname = "oasis7_viewer"\nversion = "0.1.0"\ndependencies = ["serde"]\n',
                ),
            }),
            ('features_changed', {
                'crates/oasis7_runtime_host/Cargo.toml': valid_member + '[features]\nextra = []\n',
            }),
            ('optional_dep_changed', {
                'crates/oasis7_runtime_host/Cargo.toml': (
                    '[package]\nname="oasis7_runtime_host"\nversion="0.1.0"\nedition="2021"\n'
                    '[dependencies]\noasis7_runtime={path="../oasis7_runtime"}\nserde={workspace=true, optional=true}\n'
                ),
            }),
            ('windows_target_deps_changed', {
                'crates/oasis7_runtime_host/Cargo.toml': (
                    valid_member + '[target.\'cfg(windows)\'.dependencies]\nserde={workspace=true}\n'
                ),
            }),
            ('macos_target_deps_changed', {
                'crates/oasis7_runtime_host/Cargo.toml': (
                    valid_member + '[target.\'cfg(target_os = "macos")\'.dependencies]\nserde={workspace=true}\n'
                ),
            }),
            ('target_build_deps_changed', {
                'crates/oasis7_runtime_host/Cargo.toml': (
                    valid_member + '[target.\'cfg(not(target_arch = "wasm32"))\'.build-dependencies]\nserde={workspace=true}\n'
                ),
            }),
            ('target_optional_dep_changed', {
                'crates/oasis7_runtime_host/Cargo.toml': (
                    valid_member + '[target.\'cfg(not(target_arch = "wasm32"))\'.dependencies]\nserde={workspace=true, optional=true}\n'
                ),
            }),
            ('target_git_dep_changed', {
                'crates/oasis7_runtime_host/Cargo.toml': (
                    valid_member + '[target.\'cfg(not(target_arch = "wasm32"))\'.dependencies]\nfoo={git="https://example.invalid/foo.git"}\n'
                ),
            }),
            ('target_outside_path_dep_changed', {
                'crates/oasis7_runtime_host/Cargo.toml': (
                    valid_member + '[target.\'cfg(not(target_arch = "wasm32"))\'.dependencies]\noutside={path="../../outside"}\n'
                ),
            }),
            ('build_deps_changed', {
                'crates/oasis7_runtime_host/Cargo.toml': valid_member + '[build-dependencies]\nserde={workspace=true}\n',
            }),
            ('git_dep', {
                'crates/oasis7_runtime_host/Cargo.toml': (
                    '[package]\nname="oasis7_runtime_host"\nversion="0.1.0"\nedition="2021"\n'
                    '[dependencies]\nfoo={git="https://example.invalid/foo.git"}\n'
                ),
            }),
            ('outside_path_dep', {
                'crates/oasis7_runtime_host/Cargo.toml': (
                    '[package]\nname="oasis7_runtime_host"\nversion="0.1.0"\nedition="2021"\n'
                    '[dependencies]\noutside={path="../../outside"}\n'
                ),
            }),
            ('member_with_build_rs', {
                'crates/oasis7_chain_runtime/Cargo.toml': (
                    '[package]\nname="oasis7_chain_runtime"\nversion="0.1.0"\nedition="2021"\n'
                    '[dependencies]\noasis7_runtime_host={path="../oasis7_runtime_host"}\nserde={workspace=true}\n'
                ),
            }),
        ]
        for label, edits in cases:
            with self.subTest(case=label):
                self.git('checkout', '-q', self.base)
                for path, content in edits.items():
                    self.write(path, content)
                head = self.commit()
                self.assertEqual(selector.select(self.config, self.base, head, profile='pr-fast')['scope'], 'full')

    def test_scoped_production_cfg_retains_affected_closure_without_unrelated_groups(self):
        self.write('crates/oasis7_runtime_host/src/lib.rs', '#[cfg(unix)]\npub fn host() {}\n')
        head = self.commit()
        plan = selector.select(self.config, self.base, head, profile='pr-fast')
        self.assertEqual(plan['scope'], 'targeted', plan['reasons'])
        self.assertEqual(set(plan['groups']), {'baseline', 'rust_baseline', 'oasis7_required'})
        self.assertEqual(plan['affected_packages'], ['oasis7_chain_runtime', 'oasis7_runtime_host'])
        self.assertEqual(plan['oasis7_required_packages'], ['oasis7_chain_runtime', 'oasis7_runtime_host'])
        self.assertNotIn('ordinary_fast_targets', plan)
        self.assertTrue(any('production cfg changed; scoped package and platform coverage' in r
                            for r in plan['reasons']))

        old_cfg = copy.deepcopy(self.config)
        del old_cfg['scoped_production_cfg_version']
        self.assertEqual(selector.select(old_cfg, self.base, head, profile='pr-fast')['scope'], 'full')

        # Unowned standalone .rs production cfg falls back to conservative full,
        # even when embedded/referenced by a root-workspace member (populate path_affected)
        # or nested inside a standalone Cargo.toml subdirectory under a workspace member.
        self.git('checkout', '-q', self.base)
        self.write('tools/oasis7-command-center/src-tauri/Cargo.toml',
                   '[package]\nname="oasis7-command-center"\nversion="0.1.0"\nedition="2021"\n')
        self.write('tools/oasis7-command-center/src-tauri/src/main.rs', 'fn main() {}\n')
        self.write('crates/oasis7_runtime_host/templates/subcrate/Cargo.toml',
                   '[package]\nname="subcrate"\nversion="0.1.0"\nedition="2021"\n')
        self.write('crates/oasis7_runtime_host/templates/subcrate/src/lib.rs', 'pub fn f() {}\n')
        self.write(
            'crates/oasis7_runtime_host/src/lib.rs',
            'pub const CC_REF: &str = include_str!("../../../tools/oasis7-command-center/src-tauri/src/main.rs");\n'
            'pub const PATH_LIT: &str = "tools/oasis7-command-center/src-tauri/src/main.rs";\n'
            'pub fn host() {}\n',
        )
        cc_base = self.commit()
        self.write('tools/oasis7-command-center/src-tauri/src/main.rs', '#[cfg(target_os = "macos")]\nfn main() {}\n')
        cc_head = self.commit()
        cc_plan = selector.select(self.config, cc_base, cc_head, profile='pr-fast')
        self.assertIn('oasis7_runtime_host', cc_plan['affected_packages'])
        self.assertEqual(cc_plan['scope'], 'full')

        self.git('checkout', '-q', cc_base)
        nested_cfg = copy.deepcopy(self.config)
        nested_cfg['rules'].append({
            'match': ['crates/oasis7_runtime_host/templates/subcrate/**'],
            'groups': ['packaging_contracts'],
            'reason': 'nested_template_fixture',
        })
        self.write('crates/oasis7_runtime_host/templates/subcrate/src/lib.rs', '#[cfg(unix)]\npub fn f() {}\n')
        nested_head = self.commit()
        self.assertEqual(selector.select(nested_cfg, cc_base, nested_head, profile='pr-fast')['scope'], 'full')

    def test_v5_capability_version_validation(self):
        for key, bad_values in (
            ('workspace_member_cargo_manifest_scope_version', (0, 4, True, '1')),
            ('ordinary_controls_in_rust_baseline_version', (0, 2, True, '1')),
            ('contract_job_consolidation_version', (0, 7, True, '5')),
            ('workspace_support_direct_gate_version', (0, 4, True, '2')),
            ('ordinary_scope_config_slice_version', (0, 3, True, '2')),
            ('scoped_production_cfg_version', (0, 2, True, '1')),
            ('main_fast_coalesce_concurrency_version', (0, 2, True, '1')),
            ('architecture_artifact_build_policy_version', (0, 2, True, '1')),
        ):
            for bad in bad_values:
                with self.subTest(key=key, bad=bad), self.assertRaises(ValueError):
                    cfg = copy.deepcopy(self.config)
                    cfg[key] = bad
                    selector.validate_config(cfg)

        for bad_reviewed in (
            'not-a-list',
            [{}],
            [{'package': 'oasis7_chain_runtime', 'script': 'crates/oasis7_chain_runtime/build.rs'}],
            [{'package': '', 'script': 'crates/oasis7_chain_runtime/build.rs', 'sha256': 'a' * 64}],
            [{'package': 'oasis7_chain_runtime', 'script': '../build.rs', 'sha256': 'a' * 64}],
            [{'package': 'oasis7_chain_runtime', 'script': '/abs/build.rs', 'sha256': 'a' * 64}],
            [{'package': 'oasis7_chain_runtime', 'script': 'crates/oasis7_chain_runtime/build.txt', 'sha256': 'a' * 64}],
            [{'package': 'oasis7_chain_runtime', 'script': 'crates/oasis7_chain_runtime/build.rs', 'sha256': 'A' * 64}],
            [
                {'package': 'oasis7_chain_runtime', 'script': 'crates/oasis7_chain_runtime/build.rs', 'sha256': 'a' * 64},
                {'package': 'oasis7_chain_runtime', 'script': 'crates/oasis7_chain_runtime/build.rs', 'sha256': 'b' * 64},
            ],
        ):
            with self.subTest(bad_reviewed=bad_reviewed), self.assertRaises(ValueError):
                cfg = copy.deepcopy(self.config)
                cfg['reviewed_member_build_scripts'] = bad_reviewed
                selector.validate_config(cfg)

    def test_v6_capability_version_validation(self):
        cfg = copy.deepcopy(self.config)
        cfg['contract_job_consolidation_version'] = 6
        selector.validate_config(cfg)

        for bad in (0, 7, True, '6'):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                bad_cfg = copy.deepcopy(self.config)
                bad_cfg['contract_job_consolidation_version'] = bad
                selector.validate_config(bad_cfg)

    def test_workspace_member_v3_scopes_reviewed_unchanged_build_rs_and_fails_closed(self):
        import hashlib

        build_sha = hashlib.sha256(b'fn main() {}\n').hexdigest()
        v3_cfg = copy.deepcopy(self.config)
        v3_cfg['workspace_member_cargo_manifest_scope_version'] = 3
        v3_cfg['reviewed_member_build_scripts'] = [
            {
                'package': 'oasis7_chain_runtime',
                'script': 'crates/oasis7_chain_runtime/build.rs',
                'sha256': build_sha,
            }
        ]
        selector.validate_config(v3_cfg)

        self.write(
            'crates/oasis7_chain_runtime/Cargo.toml',
            '[package]\nname="oasis7_chain_runtime"\nversion="0.1.0"\nedition="2021"\n'
            '[dependencies]\noasis7_runtime_host={path="../oasis7_runtime_host"}\n'
            'oasis7_context={path="../oasis7_context"}\n',
        )
        self.write(
            'Cargo.lock',
            self.BASE_LOCK.replace(
                '[[package]]\nname = "oasis7_chain_runtime"\nversion = "0.1.0"\ndependencies = ["oasis7_runtime_host"]\n',
                '[[package]]\nname = "oasis7_chain_runtime"\nversion = "0.1.0"\n'
                'dependencies = ["oasis7_context", "oasis7_runtime_host"]\n',
            ),
        )
        head = self.commit()
        plan = selector.select(v3_cfg, self.base, head, profile='pr-fast')
        self.assertEqual(plan['scope'], 'targeted', plan['reasons'])
        self.assertIn('oasis7_chain_runtime', plan['affected_packages'])
        self.assertIn('rust_baseline', plan['groups'])
        self.assertIn('cargo_tooling_contracts', plan['groups'])
        self.assertNotIn('ordinary_fast_targets', plan)

        # v1 and v2 policies conservatively fall back to full even when reviewed_member_build_scripts is present
        for old_ver in (1, 2):
            with self.subTest(old_version=old_ver):
                old_cfg = v3_cfg | {'workspace_member_cargo_manifest_scope_version': old_ver}
                self.assertEqual(selector.select(old_cfg, self.base, head, profile='pr-fast')['scope'], 'full')

        # Stale SHA-256 anchor fails closed to full
        stale_cfg = copy.deepcopy(v3_cfg)
        stale_cfg['reviewed_member_build_scripts'][0]['sha256'] = '0' * 64
        self.assertEqual(selector.select(stale_cfg, self.base, head, profile='pr-fast')['scope'], 'full')

        # Co-editing build.rs in the same PR (even if head matches an anchor) fails closed to full
        self.git('checkout', '-q', self.base)
        self.write('crates/oasis7_chain_runtime/build.rs', 'fn main() { println!("cargo:rerun-if-changed=build.rs"); }\n')
        self.write(
            'crates/oasis7_chain_runtime/Cargo.toml',
            '[package]\nname="oasis7_chain_runtime"\nversion="0.1.0"\nedition="2021"\n'
            '[dependencies]\noasis7_runtime_host={path="../oasis7_runtime_host"}\n'
            'oasis7_context={path="../oasis7_context"}\n',
        )
        co_edit_head = self.commit()
        co_edit_sha = hashlib.sha256(Path('crates/oasis7_chain_runtime/build.rs').read_bytes()).hexdigest()
        for candidate_sha in (build_sha, co_edit_sha):
            cfg_try = copy.deepcopy(v3_cfg)
            cfg_try['reviewed_member_build_scripts'][0]['sha256'] = candidate_sha
            self.assertEqual(selector.select(cfg_try, self.base, co_edit_head, profile='pr-fast')['scope'], 'full')

        # Custom package.build escaping or mismatching reviewed script path fails closed to full
        for bad_build_decl in ('"custom_build.rs"', '"../oasis7_runtime/src/lib.rs"', '["build.rs"]'):
            with self.subTest(bad_build_decl=bad_build_decl):
                self.git('checkout', '-q', self.base)
                self.write('crates/oasis7_chain_runtime/custom_build.rs', 'fn main() {}\n')
                self.write(
                    'crates/oasis7_chain_runtime/Cargo.toml',
                    f'[package]\nname="oasis7_chain_runtime"\nversion="0.1.0"\nedition="2021"\nbuild={bad_build_decl}\n'
                    '[dependencies]\noasis7_runtime_host={path="../oasis7_runtime_host"}\n',
                )
                bad_head = self.commit()
                self.assertEqual(selector.select(v3_cfg, self.base, bad_head, profile='pr-fast')['scope'], 'full')

    def test_scoped_lock_does_not_cascade_through_reviewed_external_pin_build_rs_to_viewer(self):
        import hashlib

        proto_build = (
            'fn main() {\n'
            '    println!("cargo:rerun-if-changed=../../Cargo.lock");\n'
            '    let _ = std::fs::read_to_string("../../Cargo.lock");\n'
            '}\n'
        )
        chain_build = 'fn main() {}\n'
        self.write(
            'Cargo.toml',
            self.ROOT_TOML.replace(
                '"crates/oasis7_viewer"]',
                '"crates/oasis7_viewer", "crates/oasis7_proto", "crates/oasis7_browser_game_client"]',
            ),
        )
        ext_lock = (
            self.BASE_LOCK
            + '\n[[package]]\nname = "oasis7_browser_game_client"\nversion = "0.1.0"\n'
            + 'dependencies = ["oasis7_proto"]\n'
            + '\n[[package]]\nname = "oasis7_proto"\nversion = "0.1.0"\n'
        )
        self.write('Cargo.lock', ext_lock)
        self.write(
            'crates/oasis7_proto/Cargo.toml',
            '[package]\nname="oasis7_proto"\nversion="0.1.0"\nedition="2021"\n',
        )
        self.write('crates/oasis7_proto/build.rs', proto_build)
        self.write('crates/oasis7_proto/src/lib.rs', 'pub fn proto() {}\n')
        self.write(
            'crates/oasis7_browser_game_client/Cargo.toml',
            '[package]\nname="oasis7_browser_game_client"\nversion="0.1.0"\nedition="2021"\n'
            '[dependencies]\noasis7_proto={path="../oasis7_proto"}\n',
        )
        self.write('crates/oasis7_browser_game_client/src/lib.rs', 'pub fn bgc() {}\n')
        base = self.commit()

        cfg = copy.deepcopy(self.config)
        cfg['workspace_member_cargo_manifest_scope_version'] = 3
        cfg['reviewed_member_build_scripts'] = [
            {
                'package': 'oasis7_chain_runtime',
                'script': 'crates/oasis7_chain_runtime/build.rs',
                'sha256': hashlib.sha256(chain_build.encode()).hexdigest(),
            },
            {
                'package': 'oasis7_proto',
                'script': 'crates/oasis7_proto/build.rs',
                'sha256': hashlib.sha256(proto_build.encode()).hexdigest(),
            },
        ]
        # Internal member edge on oasis7_chain_runtime + Cargo.lock must not wake oasis7_proto -> viewer_js_required
        self.write(
            'crates/oasis7_chain_runtime/Cargo.toml',
            '[package]\nname="oasis7_chain_runtime"\nversion="0.1.0"\nedition="2021"\n'
            '[dependencies]\noasis7_runtime_host={path="../oasis7_runtime_host"}\n'
            'oasis7_context={path="../oasis7_context"}\n',
        )
        self.write(
            'Cargo.lock',
            ext_lock.replace(
                '[[package]]\nname = "oasis7_chain_runtime"\nversion = "0.1.0"\ndependencies = ["oasis7_runtime_host"]\n',
                '[[package]]\nname = "oasis7_chain_runtime"\nversion = "0.1.0"\n'
                'dependencies = ["oasis7_context", "oasis7_runtime_host"]\n',
            ),
        )
        head = self.commit()
        plan = selector.select(cfg, base, head, profile='pr-fast')
        self.assertEqual(plan['scope'], 'targeted', plan['reasons'])
        self.assertEqual(plan['affected_packages'], ['oasis7_chain_runtime'])
        self.assertNotIn('oasis7_proto', plan['affected_packages'])
        self.assertNotIn('oasis7_browser_game_client', plan['affected_packages'])
        self.assertNotIn('viewer_js_required', plan['groups'])
        self.assertEqual(plan['workspace_support_profiles'], ['action_seed_codegen'])

        # Fail-closed 1: unanchored/stale reviewed SHA for oasis7_proto retains oasis7_proto + viewer_js_required
        unanchored_cfg = copy.deepcopy(cfg)
        unanchored_cfg['reviewed_member_build_scripts'] = [cfg['reviewed_member_build_scripts'][0]]
        unanchored_plan = selector.select(unanchored_cfg, base, head, profile='pr-fast')
        self.assertEqual(unanchored_plan['scope'], 'targeted')
        self.assertIn('oasis7_proto', unanchored_plan['affected_packages'])
        self.assertIn('oasis7_browser_game_client', unanchored_plan['affected_packages'])
        self.assertIn('viewer_js_required', unanchored_plan['groups'])

        # Fail-closed 2: non-build.rs reader or include_str!("../../Cargo.lock") retains full reverse closure
        for label, lib_src, bld_src in (
            ('lib_literal_reader', 'pub const P: &str = "../../Cargo.lock";\n', proto_build),
            ('build_include_str', 'pub fn proto() {}\n', 'const _: &str = include_str!("../../Cargo.lock");\nfn main() {}\n'),
        ):
            with self.subTest(case=label):
                self.git('checkout', '-q', base)
                self.write('crates/oasis7_proto/src/lib.rs', lib_src)
                self.write('crates/oasis7_proto/build.rs', bld_src)
                variant_base = self.commit()
                variant_cfg = copy.deepcopy(cfg)
                variant_cfg['reviewed_member_build_scripts'][1]['sha256'] = hashlib.sha256(bld_src.encode()).hexdigest()
                self.write(
                    'crates/oasis7_chain_runtime/Cargo.toml',
                    '[package]\nname="oasis7_chain_runtime"\nversion="0.1.0"\nedition="2021"\n'
                    '[dependencies]\noasis7_runtime_host={path="../oasis7_runtime_host"}\n'
                    'oasis7_context={path="../oasis7_context"}\n',
                )
                self.write(
                    'Cargo.lock',
                    ext_lock.replace(
                        '[[package]]\nname = "oasis7_chain_runtime"\nversion = "0.1.0"\ndependencies = ["oasis7_runtime_host"]\n',
                        '[[package]]\nname = "oasis7_chain_runtime"\nversion = "0.1.0"\n'
                        'dependencies = ["oasis7_context", "oasis7_runtime_host"]\n',
                    ),
                )
                variant_head = self.commit()
                variant_plan = selector.select(variant_cfg, variant_base, variant_head, profile='pr-fast')
                self.assertIn('oasis7_proto', variant_plan['affected_packages'])
                self.assertIn('viewer_js_required', variant_plan['groups'])

        # Positive 2: direct edit to oasis7_proto/Cargo.toml + Cargo.lock still selects oasis7_browser_game_client + viewer_js_required
        self.git('checkout', '-q', base)
        self.write(
            'crates/oasis7_proto/Cargo.toml',
            '[package]\nname="oasis7_proto"\nversion="0.1.0"\nedition="2021"\n'
            '[dependencies]\nserde={workspace=true}\n',
        )
        self.write(
            'Cargo.lock',
            ext_lock.replace(
                '[[package]]\nname = "oasis7_proto"\nversion = "0.1.0"\n',
                '[[package]]\nname = "oasis7_proto"\nversion = "0.1.0"\ndependencies = ["serde"]\n',
            ),
        )
        proto_head = self.commit()
        proto_plan = selector.select(cfg, base, proto_head, profile='pr-fast')
        self.assertEqual(proto_plan['scope'], 'targeted', proto_plan['reasons'])
        self.assertIn('oasis7_proto', proto_plan['affected_packages'])
        self.assertIn('oasis7_browser_game_client', proto_plan['affected_packages'])
        self.assertIn('viewer_js_required', proto_plan['groups'])

    def test_real_policy_has_no_unmapped_workspace_support_packages_and_routes_formal_protocol(self):
        sup_profiles = set(selector._support_profiles(self.config))
        unmapped = sorted(
            pkg for pkg, groups in self.config['package_groups'].items()
            if 'workspace_support' in groups and pkg not in sup_profiles
        )
        self.assertEqual(unmapped, [])

        self.write(
            'Cargo.toml',
            self.ROOT_TOML.replace(
                '"crates/oasis7_viewer"]',
                '"crates/oasis7_viewer", "crates/oasis7_formal_protocol"]',
            ),
        )
        fp_lock = (
            self.BASE_LOCK
            + '\n[[package]]\nname = "oasis7_formal_protocol"\nversion = "0.1.0"\n'
        )
        self.write('Cargo.lock', fp_lock)
        self.write(
            'crates/oasis7_formal_protocol/Cargo.toml',
            '[package]\nname="oasis7_formal_protocol"\nversion="0.1.0"\nedition="2021"\n',
        )
        self.write('crates/oasis7_formal_protocol/src/lib.rs', 'pub fn protocol() {}\n')
        fp_base = self.commit()

        self.write('crates/oasis7_formal_protocol/src/lib.rs', 'pub fn protocol() -> u8 { 1 }\n')
        src_plan = selector.select(self.config, fp_base, self.commit(), profile='pr-fast')
        self.assertEqual(src_plan['scope'], 'targeted', src_plan['reasons'])
        self.assertEqual(src_plan['workspace_support_profiles'], ['action_seed_codegen'])

        self.git('checkout', '-q', fp_base)
        self.write(
            'crates/oasis7_formal_protocol/Cargo.toml',
            '[package]\nname="oasis7_formal_protocol"\nversion="0.1.0"\nedition="2021"\n'
            '[dependencies]\nserde={workspace=true}\n',
        )
        self.write(
            'Cargo.lock',
            fp_lock.replace(
                '[[package]]\nname = "oasis7_formal_protocol"\nversion = "0.1.0"\n',
                '[[package]]\nname = "oasis7_formal_protocol"\nversion = "0.1.0"\ndependencies = ["serde"]\n',
            ),
        )
        manifest_plan = selector.select(self.config, fp_base, self.commit(), profile='pr-fast')
        self.assertEqual(manifest_plan['scope'], 'targeted', manifest_plan['reasons'])
        self.assertEqual(manifest_plan['workspace_support_profiles'], ['action_seed_codegen'])

    def test_workspace_member_v2_scopes_linux_and_wasm_target_deps_and_preserves_v1_fallback(self):
        for cfg_pred in ('cfg(not(target_arch = "wasm32"))',
                         'cfg(target_arch = "wasm32")',
                         'cfg(unix)',
                         'cfg(target_os = "linux")',
                         'wasm32-unknown-unknown'):
            with self.subTest(cfg=cfg_pred):
                self.git('checkout', '-q', self.base)
                self.write(
                    'crates/oasis7_runtime_host/Cargo.toml',
                    '[package]\nname="oasis7_runtime_host"\nversion="0.1.0"\nedition="2021"\n'
                    '[dependencies]\noasis7_runtime={path="../oasis7_runtime"}\n'
                    f'[target.\'{cfg_pred}\'.dependencies]\noasis7_viewer={{path="../oasis7_viewer"}}\n'
                    f'[target.\'{cfg_pred}\'.dev-dependencies]\nserde={{workspace=true}}\n',
                )
                self.write(
                    'Cargo.lock',
                    self.BASE_LOCK.replace(
                        '[[package]]\nname = "oasis7_runtime_host"\nversion = "0.1.0"\ndependencies = ["oasis7_runtime"]\n',
                        '[[package]]\nname = "oasis7_runtime_host"\nversion = "0.1.0"\n'
                        'dependencies = ["oasis7_runtime", "oasis7_viewer", "serde"]\n',
                    ),
                )
                head = self.commit()
                v2_plan = selector.select(self.config, self.base, head, profile='pr-fast')
                self.assertEqual(v2_plan['scope'], 'targeted', v2_plan['reasons'])
                self.assertIn('cargo_tooling_contracts', v2_plan['groups'])
                self.assertIn('rust_baseline', v2_plan['groups'])
                self.assertIn('oasis7_chain_runtime', v2_plan['affected_packages'])
                self.assertNotIn('ordinary_fast_targets', v2_plan)
                # v1 policy must conservatively fall back to full on target.<cfg> edits
                v1_cfg = self.config | {'workspace_member_cargo_manifest_scope_version': 1}
                self.assertEqual(selector.select(v1_cfg, self.base, head, profile='pr-fast')['scope'], 'full')

        # Historical tested_sha without ordinary_controls_in_rust_baseline_version retains controls partition
        self.git('checkout', '-q', self.base)
        old_scope_cfg = {k: v for k, v in self.config.items() if k != 'ordinary_controls_in_rust_baseline_version'}
        self.write('scripts/ci-required-scope.json', json.dumps(old_scope_cfg))
        self.write('crates/oasis7_chain_runtime/src/lib.rs', 'pub fn chain_updated() {}\n')
        old_source_head = self.commit()
        old_source_plan = selector.select(
            self.config, self.base, old_source_head, old_source_head,
            profile='pr-fast', policy_ref=self.base,
        )
        self.assertNotIn('ordinary_controls_in_rust_baseline_version', old_source_plan)
        if 'ordinary_partitions' in old_source_plan:
            self.assertEqual(old_source_plan['ordinary_partitions'][0], 'controls')


class WindowsQualificationWireTests(_ScopeFixtureBase):
    def test_wire_contract_preserves_legacy_inputs_and_fails_closed(self):
        architecture = dict(version=1, mode='targeted', packages=['other', 'core'])
        plan = dict(scope='targeted', architecture=architecture)
        snapshot = selector.windows_qualification_contract(plan)
        self.assertEqual(snapshot, dict(version=1, mode='targeted', packages=['core', 'other']))
        architecture['mode'] = 'full'
        self.assertEqual(snapshot['mode'], 'targeted')
        for invalid in (None, {}, dict(architecture, version=True),
                        dict(architecture, mode='targeted', packages=['core', 'core']),
                        dict(architecture, mode='targeted', packages=[{}])):
            self.assertEqual(selector.windows_qualification_contract(
                dict(scope='targeted', architecture=invalid)),
                dict(version=1, mode='full', packages=[]))
        self.assertEqual(selector.windows_qualification_contract(dict(plan, scope='full')),
                         dict(version=1, mode='full', packages=[]))


class DependencyKindShadowSelectionTests(_ScopeFixtureBase):
    def test_kind_shadow_preserves_actual_selection_and_normal_bypass(self):
        from unittest.mock import patch

        manifest = '[package]\nname="{name}"\nversion="0.1.0"\nedition="2021"\n'
        for name in ('core', 'consumer', 'other'):
            self.write(f'crates/{name}/Cargo.toml', manifest.format(name=name))
        self.write('crates/consumer/Cargo.toml', manifest.format(name='consumer') +
                   '[dev-dependencies]\ncore={path="../core"}\n')
        other = manifest.format(name='other') + '[dependencies]\nconsumer={path="../consumer"}\n'
        self.write('crates/other/Cargo.toml', other)
        base = self.commit()
        self.write('crates/core/src/lib.rs', 'pub fn changed() {}\n')
        head = self.commit()
        before = selector.cargo_graph(base)
        self.assertEqual(before[2]['__dependency_kind_edges__'],
                         frozenset({('core', 'consumer', 'dev'), ('consumer', 'other', 'normal')}))
        config = self.fast_config()
        for profile in ('pr-fast', 'main-fast'):
            with self.subTest(profile=profile):
                with patch.object(selector, 'dependency_kind_shadow_reason', return_value=None):
                    original = selector.select(config, base, head, profile=profile)
                observed = selector.select(config, base, head, profile=profile)
                reason = ('dependency kind shadow: hypothetical terminal dev edges would remove '
                          '1 of 3 reverse consumers; routing unchanged')
                self.assertIn(reason, observed['reasons'])
                observed['reasons'].remove(reason)
                self.assertEqual(observed, original)
        self.write('crates/other/Cargo.toml', other + 'core={path="../core"}\n')
        bypass = self.commit()
        after = selector.cargo_graph(bypass)
        self.assertIsNone(selector.dependency_kind_shadow_reason(
            [before, after], {0: {'core'}, 1: {'core'}}))
        self.assertIsNotNone(selector.dependency_kind_shadow_reason([before], {0: {'core'}}))
        self.assertIsNone(selector.dependency_kind_shadow_reason([after], {0: {'core'}}))


class DependencyImpactCandidateTests(unittest.TestCase):
    """A terminal dev edge is an explicit proof input, never a default."""

    def test_conservative_and_terminal_dev_closure(self):
        module_path = HERE / 'ci_engine' / 'dependency_impact.py'
        module_spec = importlib.util.spec_from_file_location('dependency_impact', module_path)
        module = importlib.util.module_from_spec(module_spec)
        module_spec.loader.exec_module(module)
        dependency_impact_candidates = module.dependency_impact_candidates

        dev = ('dep', 'harness', 'dev')
        edges = {dev, ('harness', 'client', 'normal'),
                 ('client', 'app', 'normal'), ('dep', 'builder', 'build')}
        all_nodes = frozenset({'dep', 'harness', 'client', 'app', 'builder'})
        self.assertEqual(dependency_impact_candidates({'dep'}, edges),
                         (all_nodes, all_nodes, frozenset()))
        self.assertEqual(
            dependency_impact_candidates({'dep'}, edges, proven_terminal_dev={dev}),
            (all_nodes, frozenset({'dep', 'builder'}), frozenset({'harness'})))

        for kind in ('normal', 'build', 'unknown'):
            with self.subTest(kind=kind):
                self.assertEqual(
                    dependency_impact_candidates(
                        {'dep'}, edges | {('dep', 'harness', kind)},
                        proven_terminal_dev={dev}),
                    (all_nodes, all_nodes, frozenset()))

        # A second changed production root or a different transitive route
        # invalidates terminal-only treatment of the same consumer.
        self.assertEqual(
            dependency_impact_candidates({'dep', 'harness'}, edges,
                                         proven_terminal_dev={dev}),
            (all_nodes, all_nodes, frozenset()))
        self.assertEqual(
            dependency_impact_candidates(
                {'dep'}, edges | {('builder', 'harness', 'normal')},
                proven_terminal_dev={dev}),
            (all_nodes, all_nodes, frozenset()))

        # A test-only reached consumer must not propagate even via another dev
        # edge. An unproven edge still propagates, including across a cycle.
        next_dev = ('harness', 'extra', 'dev')
        cyclic = edges | {next_dev, ('app', 'dep', 'normal')}
        full = all_nodes | {'extra'}
        self.assertEqual(
            dependency_impact_candidates({'dep'}, cyclic, proven_terminal_dev={dev}),
            (full, frozenset({'dep', 'builder'}), frozenset({'harness'})))
        self.assertEqual(dependency_impact_candidates({'dep'}, cyclic),
                         (full, full, frozenset()))
        for invalid in ({('dep', 'builder', 'build')}, {('dep', 'missing', 'dev')}):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                dependency_impact_candidates({'dep'}, edges, proven_terminal_dev=invalid)


if __name__ == '__main__':
    unittest.main()
