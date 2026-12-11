#!/usr/bin/env python3
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import tarfile
import unittest
from unittest.mock import patch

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

    def component_config(self):
        config = self.bounded_config()
        config['groups'].append('launcher_web')
        config['resources']['launcher_web'] = []
        config['package_groups']['core'].append('launcher_web')
        config.update(fast_execution_version=1, architecture_build_policy_version=1,
                      ordinary_fast_component_rules=[{
            'match': ['crates/core/src/**'], 'exclude': ['crates/core/src/bin/**'],
            'targets': ['core-lib'], 'reason': 'whole component behavior'}])
        return config


class FilteredTargetOrdinaryProof(unittest.TestCase):
    ROOT = 'crates/core/src/lib.rs'
    BEFORE = 'mod selected { #[test] fn existing() {} } pub fn product() -> u8 { 1 }'
    FORMAL_WRITER_PATH = 'crates/oasis7_chain_runtime/src/host/execution_bridge/formal_writer.rs'

    def policy(self, after, *, before=None, complete=False, unrelated=False, narrow=True):
        before = self.BEFORE if before is None else before
        target = dict(package='core', target_kind='lib', target_name='core',
                      default_features=True, features=['test_tier_required'],
                      cases=['selected::existing'], case_prefixes=['selected::'])
        targets = [target]
        if complete:
            targets.append({key: value for key, value in target.items() if key != 'case_prefixes'})
        if unrelated:
            targets.append(dict(package='other', target_kind='lib', target_name='other',
                                default_features=True, features=[], cases=[]))
        manifest = {'features': {'test_tier_required': [], 'test_tier_full': []}}
        sources = {self.ROOT: after.encode(), 'crates/other/src/lib.rs': b'pub fn unrelated() {}'}
        unavailable = set()
        def read(*args):
            self.assertEqual(args[0], 'show')
            ref, path = args[1].split(':', 1)
            self.assertEqual(path, self.ROOT)
            return {'base': before, 'source': after}[ref].encode()
        with patch.object(selector, 'git', side_effect=read):
            result = selector.changed_test_policy(
                'base', 'source', [self.ROOT], {self.ROOT: {'core'}}, {'core'},
                {'core': set(manifest['features'])}, ordinary_roots={self.ROOT},
                source_inputs={'sources': sources,
                               'directories': {'core': 'crates/core', 'other': 'crates/other'},
                               'manifests': {'core': manifest, 'other': {'features': {}}},
                               'default_features': {'core': set(), 'other': set()}},
                narrow_features_by_path={self.ROOT: {'test_tier_required'}} if narrow else None,
                narrow_unavailable=unavailable, selected_targets=targets,
                required_source_paths={self.ROOT})
        return result, unavailable

    def test_filtered_target_does_not_prove_new_test_or_test_module_execution(self):
        for addition in (
            '#[test] fn outside_filter() {}',
            '#[cfg(test)] mod outside { #[test] fn added() {} }',
        ):
            for narrow in (False, True):
                for unrelated in (False, True):
                    with self.subTest(addition=addition, narrow=narrow, unrelated=unrelated):
                        result, _ = self.policy(self.BEFORE + addition, narrow=narrow, unrelated=unrelated)
                        self.assertEqual(result, ([self.ROOT], False, []))

    def test_complete_same_source_target_still_proves_new_ordinary_test(self):
        result, _ = self.policy(self.BEFORE + '#[test] fn outside_filter() {}', complete=True)
        self.assertEqual(result, ([], False, []))

    def test_filter_preserves_production_reachability_without_test_changes(self):
        result, unavailable = self.policy(self.BEFORE.replace('{ 1 }', '{ 2 }'))
        self.assertEqual(result, ([], False, []))
        self.assertEqual(unavailable, set())

    def test_existing_test_and_test_helper_body_edits_invalidate_filter(self):
        fixtures = (
            self.BEFORE.replace('fn existing() {}', 'fn existing() { assert_eq!(1, 1); }'),
            self.BEFORE.replace('mod selected {', 'mod selected { fn fixture() -> u8 { 1 }'),
            self.BEFORE + '#[cfg(test)] fn fixture() -> u8 { 1 }',
            self.BEFORE + 'impl<T> Writer<T> { #[cfg(test)] fn fixture() -> u8 { 1 } }',
        )
        for before in fixtures:
            # Leave the production body untouched; change the test-only token.
            after = (before.replace('assert_eq!(1, 1)', 'assert_eq!(1, 2)')
                     if 'assert_eq!' in before else before.replace('fixture() -> u8 { 1 }', 'fixture() -> u8 { 2 }'))
            for complete in (False, True):
                with self.subTest(before=before, complete=complete):
                    result, unavailable = self.policy(after, before=before, complete=complete)
                    self.assertEqual(result, ([], False, []))
                    self.assertEqual(unavailable, set() if complete else {self.ROOT})

    def test_test_helper_moves_and_opaque_test_regions_invalidate_filter(self):
        before = self.BEFORE + 'impl<T> First<T> { #[cfg(test)] fn fixture() {} }'
        _, unavailable = self.policy(before.replace('First<T>', 'Other<T>'), before=before)
        self.assertEqual(unavailable, {self.ROOT})
        for region in (
            '#[cfg(test)] generated_tests!();',
            'impl<T> Writer<T> { fn outer() { #[cfg(test)] fn nested() {} } }',
        ):
            before = self.BEFORE + region
            with self.subTest(region=region):
                _, unavailable = self.policy(before.replace('{ 1 }', '{ 2 }'), before=before)
                self.assertEqual(unavailable, {self.ROOT})

    def test_real_unchanged_test_helpers_and_hooks_allow_business_edit(self):
        before = (HERE.parent / self.FORMAL_WRITER_PATH).read_text()
        after = before.replace('let head = saved_candidate::verify_qualified_commit(',
                               'let unrelated = 0; let head = saved_candidate::verify_qualified_commit(')
        self.assertNotEqual(before, after)
        result, unavailable = self.policy(after, before=before)
        self.assertEqual(result, ([], False, []))
        self.assertEqual(unavailable, set())

    def test_item_macros_and_proc_attributes_cannot_hide_changed_or_new_cases(self):
        pairs = (
            ('other::test_case!(outside_filter, 1);', 'other::test_case!(outside_filter, 2);'),
            ('', 'other::test_case!(outside_filter, 2);'),
            ('#[other::case] fn generated() { assert_eq!(1, 1); }',
             '#[other::case] fn generated() { assert_eq!(1, 2); }'),
            ('#[derive(other::Cases)] struct Input { bytes: [u8; 1] }',
             '#[derive(other::Cases)] struct Input { bytes: [u8; 2] }'),
            ('#[other::cases] impl Input { fn value() -> u8 { 1 } }',
             '#[other::cases] impl Input { fn value() -> u8 { 2 } }'),
        )
        for before, after in pairs:
            with self.subTest(before=before):
                _, unavailable = self.policy(self.BEFORE + after, before=self.BEFORE + before)
                self.assertEqual(unavailable, {self.ROOT})

    def test_qualified_attributes_do_not_borrow_builtin_transparency(self):
        for name in ('allow', 'warn', 'deny', 'forbid', 'expect', 'doc', 'should_panic', 'inline', 'cold'):
            for item in ('fn generated() { assert_eq!(1, 1); }',
                         'mod generated { fn case() { assert_eq!(1, 1); } }',
                         'impl Input { fn generated() { assert_eq!(1, 1); } }'):
                before = self.BEFORE + '#[' + name + '::case] ' + item
                with self.subTest(attribute=name, item=item):
                    _, unavailable = self.policy(before.replace('assert_eq!(1, 1)', 'assert_eq!(1, 2)'),
                                                 before=before)
                    self.assertEqual(unavailable, {self.ROOT})

    def test_function_local_macro_definitions_cannot_hide_exported_test_changes(self):
        definition = ('fn install() { #[macro_export] macro_rules! exported_case { ($attr:meta) => { '
                      '#[$attr] fn outside() { assert_eq!(1, 1); } }; } }')
        for before, after in ((definition, definition.replace('assert_eq!(1, 1)', 'assert_eq!(1, 2)')),
                              ('', definition)):
            with self.subTest(addition=not before):
                _, unavailable = self.policy(self.BEFORE + after, before=self.BEFORE + before)
                self.assertEqual(unavailable, {self.ROOT})

    def test_unchanged_opaque_items_do_not_capture_plain_business_bodies(self):
        before = (self.BEFORE + '#[derive(Debug)] struct Input { value: u8 }').replace(
            'pub fn product() -> u8 { 1 }', 'pub fn product() -> u8 { let _message = format!("same"); '
            'let _values = vec![1, 2]; let _value = 1; let _source = "macro_rules! example {}"; 1 }')
        after = before.replace('let _value = 1', 'let _value = 2 + 3').replace('example {}', 'different {}')
        after += 'fn additional_business_helper() { use std::mem::size_of; let _size = size_of::<u8>(); }'
        result, unavailable = self.policy(after, before=before)
        self.assertEqual(result, ([], False, []))
        self.assertEqual(unavailable, set())

    def test_macro_inputs_paths_headers_and_occurrence_counts_cannot_change_under_filter(self):
        body = 'impl<T> First<T> { fn install() { ::other::define!(1); let value = 1; } }'
        for changed in (
            body.replace('define!(1)', 'define!(2)'),
            body.replace('::other::define!', '::different::define!'),
            body.replace('::other::define!', 'other::define!'),
            body.replace('::other::define!(1);', '::other::define!(1); ::other::define!(1);'),
            body.replace('::other::define!(1);', ''),
            body.replace('fn install()', 'fn moved()'),
            body.replace('First<T>', 'Second<T>'),
            body.replace('impl<T>', 'impl<T: Clone>'),
        ):
            with self.subTest(changed=changed):
                _, unavailable = self.policy(self.BEFORE + changed, before=self.BEFORE + body)
                self.assertEqual(unavailable, {self.ROOT})
        for before, after in (('fn product_macro() { format!("before"); }', 'fn product_macro() { format!("after"); }'),
                              ('fn product_macro() { vec![1]; }', 'fn product_macro() { vec![2]; }'),
                              ('fn product_macro() {}', 'fn product_macro() { format!("new"); }')):
            with self.subTest(macro=before):
                _, unavailable = self.policy(self.BEFORE + after, before=self.BEFORE + before)
                self.assertEqual(unavailable, {self.ROOT})
        _, unavailable = self.policy(self.BEFORE + body.replace('let value = 1', 'let value = 2 + 3'),
                                     before=self.BEFORE + body)
        self.assertEqual(unavailable, set())

    def test_macro_binding_items_keep_their_complete_context(self):
        for declaration, replacement in (
            ('use first::define as generate;', 'use second::define as generate;'),
            ('extern crate first as macros;', 'extern crate second as macros;'),
            ('const VALUE: u8 = 1;', 'const VALUE: u8 = 2;'),
            ('static VALUE: u8 = 1;', 'static VALUE: u8 = 2;'),
            ('fn nested() -> u8 { 1 }', 'fn nested() -> u8 { 2 }'),
        ):
            for local in (False, True):
                before = (self.BEFORE + ('fn install() { ' + declaration + ' generate!(1); }' if local
                                        else declaration + ' fn install() { generate!(1); }'))
                with self.subTest(declaration=declaration, local=local):
                    _, unavailable = self.policy(before.replace(declaration, replacement), before=before)
                    # Ordinary uncalled sibling functions may still change;
                    # declarations binding macro inputs may not.
                    expected = set() if not local and declaration.startswith('fn ') else {self.ROOT}
                    self.assertEqual(unavailable, expected)


class NativeRootModuleAdditions(_ScopeFixtureBase):
    ROOT = 'crates/core/src/lib.rs'
    LEAF = 'crates/core/src/added.rs'
    ORIGINAL = 'pub fn portable() -> u8 { 1 }\n#[test] fn existing() {}\n'
    DECLARATION = '#[cfg(not(target_arch = "wasm32"))]\npub mod added;\n'
    BODY = 'pub fn value() -> u8 { 2 }\n#[test] fn behavior() { assert_eq!(value(), 2); }\n'

    def fixture(self):
        config = self.component_config()
        # A trusted complete-library component contract, not a filename waiver
        # or an expansion of the attribute-free static_module_additions rule.
        config['ordinary_fast_rules'][0]['paths'] = ['crates/core/src/registered.rs']
        self.write(self.ROOT, self.ORIGINAL)
        return config, self.commit()

    def add_module(self, declaration=None, body=None):
        self.write(self.ROOT, self.ORIGINAL + '\n' + (declaration or self.DECLARATION))
        self.write(self.LEAF, body or self.BODY)
        return self.commit()

    def assert_portable(self, plan):
        self.assertIn('core', plan['oasis7_required_wasm_packages'])
        self.assertIn('launcher_web', plan['groups'])
        self.assertNotIn('build_policy', plan['architecture'])

    def test_pr5405_native_root_addition_defers_only_unrelated_consumers(self):
        config, base = self.fixture()
        head = self.add_module()
        for profile in ('pr-fast', 'main-fast'):
            with self.subTest(profile=profile):
                plan = selector.select(config, base, head, profile=profile)
                self.assertEqual(plan['scope'], 'targeted')
                self.assertEqual(set(plan['groups']), {'baseline', 'rust_baseline', 'oasis7_required'})
                self.assertEqual(plan['ordinary_execution'], 'inline')
                self.assertEqual(plan['ordinary_clippy_group'], 'rust_baseline')
                self.assertEqual(plan['ordinary_fast_targets'], [config['ordinary_fast_targets']['core-lib']])
                self.assertEqual(plan['affected_packages'], ['consumer', 'core'])
                self.assertEqual(plan['oasis7_required_wasm_packages'], [])
                self.assertEqual(plan['architecture']['packages'], ['core'])
                self.assertEqual(plan['architecture']['build_policy'], 'ordinary-targets')
                self.assertFalse(plan['test_policy_changed'])
                self.assertEqual(plan['fast_plan_exceptions'], [])

    def test_native_root_proof_uses_actual_selected_cargo_entry_and_regular_new_module(self):
        config, base = self.fixture()
        root = 'crates/core/src/entry.rs'
        self.write('crates/core/Cargo.toml', Path('crates/core/Cargo.toml').read_text()
                   + '\n[lib]\npath="src/entry.rs"\n')
        self.write(root, self.ORIGINAL)
        base = self.commit()
        self.write(root, self.ORIGINAL + self.DECLARATION)
        self.write(self.LEAF, self.BODY)
        plan = selector.select(config, base, self.commit(), profile='pr-fast')
        self.assertEqual(plan['oasis7_required_wasm_packages'], [])
        self.assertNotIn('launcher_web', plan['groups'])
        self.assertEqual(plan['architecture']['build_policy'], 'ordinary-targets')

    def test_root_delta_does_not_change_legacy_execution_or_full_inventory(self):
        config, base = self.fixture()
        head = self.add_module()
        legacy = dict(config)
        del legacy['fast_execution_version']
        del legacy['ordinary_fast_component_rules']
        del legacy['architecture_build_policy_version']
        plan = selector.select(legacy, base, head, profile='pr-fast')
        self.assert_portable(plan)
        self.assertNotIn('ordinary_execution', plan)
        for profile in ('periodic-full', 'candidate-full'):
            plan = selector.full_plan(config, profile, head)
            self.assertEqual(set(plan['groups']), set(config['groups']))
            self.assertEqual(set(plan['oasis7_required_wasm_packages']), {'core', 'other'})
            self.assertNotIn('build_policy', plan['architecture'])

    def test_changed_existing_cfg_and_mixed_portable_body_keep_original_coverage(self):
        config, base = self.fixture()
        for root in (self.ORIGINAL.replace('{ 1 }', '{ 2 }') + self.DECLARATION,
                     self.ORIGINAL + self.DECLARATION + 'pub const PORTABLE: u8 = 2;\n',
                     '#[cfg(not(target_arch="wasm32"))]\n' + self.ORIGINAL + self.DECLARATION):
            self.write(self.ROOT, root)
            self.write(self.LEAF, self.BODY)
            with self.subTest(root=root):
                self.assert_portable(selector.select(config, base, self.commit(), profile='pr-fast'))
            self.git('reset', '--hard', base)
        self.write(self.ROOT, '#[cfg(not(target_arch="wasm32"))] mod original;\n')
        self.write('crates/core/src/original.rs', 'pub fn original() {}\n')
        base = self.commit()
        self.write(self.ROOT, 'mod original;\n' + self.DECLARATION)
        self.write(self.LEAF, self.BODY)
        plan = selector.select(config, base, self.commit(), profile='pr-fast')
        self.assertEqual(plan['scope'], 'full')
        self.assert_portable(plan)

    def test_existing_unwired_or_renamed_module_cannot_borrow_new_source_proof(self):
        config, base = self.fixture()
        self.write(self.LEAF, self.BODY)
        base = self.commit()
        self.write(self.ROOT, self.ORIGINAL + self.DECLARATION)
        self.assert_portable(selector.select(config, base, self.commit(), profile='pr-fast'))
        self.git('reset', '--hard', base)
        self.write(self.ROOT, self.ORIGINAL + '#[cfg(not(target_arch="wasm32"))] mod added;\n')
        base = self.commit()
        self.write(self.ROOT, self.ORIGINAL + '#[cfg(not(target_arch="wasm32"))] mod renamed;\n')
        self.git('mv', self.LEAF, 'crates/core/src/renamed.rs')
        plan = selector.select(config, base, self.commit(), profile='pr-fast')
        self.assertNotIn('ordinary_execution', plan)
        self.assert_portable(plan)

    def test_portable_and_host_readers_of_root_or_new_module_keep_consumers(self):
        config, original_base = self.fixture()
        for target in ('lib.rs', 'added.rs'):
            for reader in ('data', 'module', 'build'):
                self.git('reset', '--hard', original_base)
                path = 'crates/consumer/' + ('build.rs' if reader == 'build' else 'src/lib.rs')
                relative = os.path.relpath('crates/core/src/' + target, Path(path).parent)
                body = (f'#[path="{relative}"] mod shared;\n' if reader == 'module'
                        else f'const SOURCE: &str = include_str!("{relative}");\n')
                self.write(path, body + ('fn main() {}\n' if reader == 'build' else ''))
                base = self.commit()
                with self.subTest(target=target, reader=reader):
                    self.assert_portable(selector.select(config, base, self.add_module(), profile='pr-fast'))

    def test_root_delta_preserves_transitive_host_generation_and_unknown_readers(self):
        config, original_base = self.fixture()
        consumer_manifest = Path('crates/consumer/Cargo.toml').read_text()
        for kind in ('build-dependency', 'proc-macro', 'dynamic-data', 'dynamic-include'):
            self.git('reset', '--hard', original_base)
            if kind == 'build-dependency':
                self.write('crates/consumer/Cargo.toml', consumer_manifest
                           + '\n[build-dependencies]\ncore={workspace=true}\n')
                self.write('crates/consumer/build.rs', 'fn main() { let _ = core::portable(); }\n')
            elif kind == 'proc-macro':
                self.write('crates/other/Cargo.toml', Path('crates/other/Cargo.toml').read_text()
                           + '\n[lib]\nproc-macro=true\n[dependencies]\ncore={workspace=true}\n')
                self.write('crates/consumer/Cargo.toml', consumer_manifest
                           + '\n[dependencies]\nother={path="../other"}\n')
            elif kind == 'dynamic-data':
                self.write('crates/consumer/src/lib.rs', 'const SOURCE: &str = include_str!(env!("SOURCE"));\n')
            else:
                self.write('crates/core/src/lib.rs', self.ORIGINAL + 'include!(env!("SOURCE"));\n')
            base = self.commit()
            original = Path(self.ROOT).read_text()
            self.write(self.ROOT, original + self.DECLARATION)
            self.write(self.LEAF, self.BODY)
            with self.subTest(kind=kind):
                head = self.commit()
                if kind == 'dynamic-include':
                    with self.assertRaisesRegex(selector.TestPolicyError, 'unresolved or cyclic module path'):
                        selector.select(config, base, head, profile='pr-fast')
                else:
                    self.assert_portable(selector.select(config, base, head, profile='pr-fast'))

    def test_uncovered_source_and_explicit_risk_are_not_waived_by_root_delta(self):
        config, base = self.fixture()
        head = self.add_module()
        risky = json.loads(json.dumps(config))
        risky['formal_risk_rules'].append({'match': [self.LEAF], 'suites': ['world-history'],
                                           'reason': 'retained history'})
        plan = selector.select(risky, base, head, profile='pr-fast')
        self.assertEqual(plan['formal_suites'], ['world-history'])
        self.assertNotIn('build_policy', plan['architecture'])
        self.write('crates/core/src/unwired.rs', '#[test] fn never_runs() {}\n')
        plan = selector.select(config, base, self.commit(), profile='pr-fast')
        self.assertNotIn('ordinary_execution', plan)
        self.assert_portable(plan)

        self.write('not-registered/added.rs', self.BODY)
        with self.assertRaises(selector.UnknownInputsError):
            selector.select(config, base, self.commit(), profile='pr-fast')

    def test_native_delta_parser_preserves_exact_gate_and_top_level_boundary(self):
        _, base = self.fixture()
        native = '#[cfg(not(target_arch="wasm32"))] '
        for declaration in (
                'mod added;', '#[cfg(test)] mod added;',
                '#[cfg(any(test,not(target_arch="wasm32")))] mod added;',
                native + '#[path="added.rs"] mod added;',
                native + '#[unknown] mod added;',
                native + 'mod added {}', native + 'pub(in crate) mod added;',
                'fn nested() { ' + native + 'mod added; }',
                'mount! { ' + native + 'mod added; }',
                'include!("added.rs");'):
            head = self.add_module(declaration=declaration)
            with self.subTest(declaration=declaration):
                self.assertIsNone(selector.added_static_module_sources(self.ROOT, [(base, head)], native_root=True))
            self.git('reset', '--hard', base)

        self.write(self.ROOT, '/*\n' + self.ORIGINAL + '*/\n' + self.DECLARATION)
        self.write(self.LEAF, self.BODY)
        self.assertIsNone(selector.added_static_module_sources(self.ROOT, [(base, self.commit())], native_root=True))

    def test_native_delta_parser_cannot_rebind_an_existing_attribute(self):
        _, base = self.fixture()
        original = self.ORIGINAL + '#[cfg(not(target_arch="wasm32"))]\nmod original;\n'
        self.write(self.ROOT, original)
        self.write('crates/core/src/original.rs', 'pub fn original() {}\n')
        base = self.commit()
        self.write(self.ROOT, original.replace('mod original;', 'mod added;\nmod original;'))
        self.write(self.LEAF, self.BODY)
        self.assertIsNone(selector.added_static_module_sources(self.ROOT, [(base, self.commit())], native_root=True))

    def test_native_delta_parser_requires_unique_new_regular_source(self):
        _, base = self.fixture()
        for kind in ('missing', 'ambiguous', 'symlink', 'executable'):
            self.git('reset', '--hard', base)
            self.write(self.ROOT, self.ORIGINAL + self.DECLARATION)
            if kind != 'missing':
                if kind == 'symlink':
                    Path(self.LEAF).symlink_to('lib.rs')
                else:
                    self.write(self.LEAF, self.BODY)
                if kind == 'ambiguous':
                    self.write('crates/core/src/added/mod.rs', self.BODY)
                elif kind == 'executable':
                    Path(self.LEAF).chmod(0o755)
            with self.subTest(kind=kind):
                self.assertIsNone(selector.added_static_module_sources(self.ROOT, [(base, self.commit())], native_root=True))

    def test_native_delta_accepts_independently_gated_visibility_and_directory_modules(self):
        config, base = self.fixture()
        root = self.ORIGINAL
        expected = set()
        for number, visibility in enumerate(('', 'pub ', 'pub(crate) ', 'pub(self) ', 'pub(super) ')):
            name = 'r#type' if number == 0 else 'added_' + str(number)
            root += '#[cfg(not(target_arch="wasm32"))]\n' + visibility + 'mod ' + name + ';\n'
            path = 'crates/core/src/' + name.removeprefix('r#') + ('/mod.rs' if number == 0 else '.rs')
            self.write(path, self.BODY)
            expected.add(path)
        self.write(self.ROOT, root)
        head = self.commit()
        self.assertEqual(selector.added_static_module_sources(self.ROOT, [(base, head)], native_root=True), expected)
        self.assertFalse(selector.only_static_modules_added(self.ROOT, [(base, head)]))
        self.assertEqual(selector.select(config, base, head, profile='pr-fast')['oasis7_required_wasm_packages'], [])

    def test_native_delta_requires_a_selected_complete_library_not_only_integration(self):
        config, base = self.fixture()
        self.write('crates/core/tests/probe.rs', '#[path="../src/lib.rs"] mod product;\n')
        base = self.commit()
        config['ordinary_fast_targets']['core-lib'].update(target_kind='test', target_name='probe')
        plan = selector.select(config, base, self.add_module(), profile='pr-fast')
        self.assertEqual(plan['ordinary_execution'], 'inline')
        self.assert_portable(plan)

    def test_native_delta_checks_source_and_actual_tested_merge_independently(self):
        config, base = self.fixture()
        for wider in ('source', 'tested'):
            self.git('checkout', '-qb', 'source-' + wider, base)
            self.write(self.ROOT, self.ORIGINAL + self.DECLARATION
                       + ('pub const PORTABLE: u8 = 2;\n' if wider == 'source' else ''))
            self.write(self.LEAF, self.BODY)
            source = self.commit()
            self.git('checkout', '-qb', 'target-' + wider, base)
            self.write('doc/readme.md', 'target history is not the PR delta')
            target = self.commit()
            self.git('merge', '--no-ff', '-qm', 'fixture merge', source)
            if wider == 'tested':
                clean = selector.select(config, target, source, self.git('rev-parse', 'HEAD'), profile='pr-fast')
                self.assertEqual(clean['architecture']['build_policy'], 'ordinary-targets')
            self.write(self.ROOT, self.ORIGINAL + self.DECLARATION
                       + ('pub const PORTABLE: u8 = 2;\n' if wider == 'tested' else ''))
            self.git('add', '-A')
            self.git('commit', '--amend', '-qm', 'fixture resolution')
            with self.subTest(wider=wider):
                plan = selector.select(config, target, source, self.git('rev-parse', 'HEAD'), profile='pr-fast')
                self.assert_portable(plan)

    def test_merge_restoring_native_addition_cannot_borrow_source_only_proof(self):
        config, base = self.fixture()
        source = self.add_module()
        self.git('checkout', '-qb', 'target', base)
        self.write('doc/readme.md', 'target advance')
        target = self.commit()
        self.git('merge', '--no-ff', '-qm', 'fixture merge', source)
        self.git('checkout', target, '--', self.ROOT)
        self.git('rm', self.LEAF)
        self.git('commit', '--amend', '-qm', 'restore complete module addition')
        plan = selector.select(config, target, source, self.git('rev-parse', 'HEAD'), profile='pr-fast')
        self.assert_portable(plan)


class ParentSourceScanCache(unittest.TestCase):
    def test_candidate_parent_scan_reuses_content_predicate_across_leaves(self):
        root = 'crates/core/src/lib.rs'
        leaves = [f'crates/core/src/leaf_{index}.rs' for index in range(3)]
        before = '#[test] fn existing() {}'
        after = before + ' #[test] fn added() {}'
        sources = {root: '\n'.join(f'#[cfg(test)] mod leaf_{index};'
                                   for index in range(3)).encode(),
                   **{path: (after + f' // {index}\n').encode()
                      for index, path in enumerate(leaves)},
                   'crates/core/src/included.rs': b'include!("extra.rs");',
                   'crates/core/src/extra.rs': b'pub fn extra() {}',
                   'crates/core/src/unrelated.rs': b'#[allow(dead_code)] pub fn unused() {}'}
        manifest = {'features': {'test_tier_required': [], 'test_tier_full': []}}
        calls = []
        compile_pattern = selector.re.compile

        class CountSearch:
            def __init__(self, compiled):
                self.compiled = compiled

            def search(self, contents):
                calls.append(contents)
                return self.compiled.search(contents)

            def __getattr__(self, name):
                return getattr(self.compiled, name)

        def instrument(pattern, *args, **kwargs):
            compiled = compile_pattern(pattern, *args, **kwargs)
            if isinstance(pattern, bytes) and b'include' in pattern and b'cfg_attr' in pattern:
                return CountSearch(compiled)
            return compiled

        ref_sources = {'base': {path: before for path in leaves},
                       'source': {path: sources[path].decode() for path in leaves}}
        with patch.object(selector.re, 'compile', side_effect=instrument):
            result = selector.changed_test_policy(
                'base', 'source', leaves, {path: {'core'} for path in leaves}, {'core'},
                {'core': set(manifest['features'])}, ordinary_roots={root},
                source_inputs={'sources': sources, 'ref_sources': ref_sources,
                               'directories': {'core': 'crates/core'},
                               'manifests': {'core': manifest},
                               'default_features': {'core': set()}})
        self.assertEqual(result, ([], False, []))
        for name in ('included', 'unrelated'):
            self.assertEqual(calls.count(sources[f'crates/core/src/{name}.rs']), 1)


class ScheduledProductionBinary(unittest.TestCase):
    def execution_contract(self, version=2):
        return dict(version=version, mode='artifact-v1', candidate_container_eligible=False,
                    supports_universal_v2=False, logical_harness_aliases={},
                    artifact_partitions=[], partitions=['all'], required_wasm_packages=[],
                    required_host_docker_wasm_fixtures=[], delegated_clippy=[], deferred_cases={})

    def test_controlled_production_rebuilds_a_poisoned_same_target(self):
        spec = importlib.util.spec_from_file_location('controlled_artifacts', HERE / 'ci-test-artifacts.py')
        artifacts = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(artifacts)
        compiler = subprocess.check_output(['rustup', 'which', 'rustc'], text=True).strip()
        for mode in ('config', 'RUSTC', 'CARGO_BUILD_RUSTC'):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                (root / 'src').mkdir()
                (root / '.cargo').mkdir()
                (root / 'Cargo.toml').write_text('[package]\nname="hostpkg"\nversion="0.1.0"\n'
                    '[[bin]]\nname="host"\npath="src/main.rs"\n'
                    '[features]\ndefault=[]\ntest_tier_required=[]\n'
                    '[dependencies]\ndep_marker={package="dependency-marker",path="dep"}\n')
                (root / 'dep/src').mkdir(parents=True)
                (root / 'dep/Cargo.toml').write_text('[package]\nname="dependency-marker"\nversion="0.1.0"\n')
                (root / 'dep/src/lib.rs').write_text('pub fn tick() {}')
                (root / 'dep/build.rs').write_text('fn main() { println!("cargo:rustc-cfg=dependency_marker"); }')
                (root / 'src/lib.rs').write_text('extern crate dep_marker; pub fn is_test() -> bool { dep_marker::tick(); cfg!(test) } '
                    '#[test] fn original_behavior() { assert!(is_test()); }')
                (root / 'src/main.rs').write_text('extern crate hostpkg; fn main() { '
                    'println!("cfg_test={}", cfg!(test)); assert!(!hostpkg::is_test()); assert!(!cfg!(test)); }')
                injected = root / 'injected-rustc'
                injected.write_text('#!' + sys.executable + '\nimport os,sys\ncompiler=' + repr(compiler)
                    + '\nargs=sys.argv[1:]\nwhile args and not args[0].startswith("-"): args=args[1:]\n'
                    + 'os.execv(compiler,[compiler,*args,*(["--cfg","test"] '
                    'if "--crate-name" in args else [])])\n')
                injected.chmod(0o755)
                env = dict(os.environ, RUSTFLAGS='--cfg test', CARGO_ENCODED_RUSTFLAGS='--cfg\x1ftest')
                for key in ('RUSTC', 'CARGO_BUILD_RUSTC', 'RUSTC_WRAPPER', 'RUSTC_WORKSPACE_WRAPPER'):
                    env.pop(key, None)
                config = ('[build]\nrustflags=["--cfg","test"]\n'
                          + 'rustc-wrapper=' + json.dumps(str(injected)) + '\n'
                          + 'rustc-workspace-wrapper=' + json.dumps(str(injected)) + '\n')
                if mode == 'config':
                    config += 'rustc=' + json.dumps(str(injected)) + '\n'
                else:
                    env[mode] = str(injected)
                (root / '.cargo/config.toml').write_text(config)
                for command in (['cargo', 'generate-lockfile'], ['git', 'init', '-q'], ['git', 'add', '.'],
                                ['git', '-c', 'user.name=CI', '-c', 'user.email=ci@example.invalid',
                                 'commit', '-qm', 'fixture']):
                    subprocess.run(command, cwd=root, env=env, check=True, capture_output=True)
                sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=root, text=True).strip()
                command = ['cargo', 'build', '--bin', 'host', '--features', 'test_tier_required', '--message-format=json']
                raw = subprocess.run(command, cwd=root, env=env, text=True, capture_output=True, check=True)
                binary = next(json.loads(line) for line in raw.stdout.splitlines() if json.loads(line).get('executable'))
                poisoned = subprocess.run([binary['executable']], text=True, capture_output=True)
                self.assertFalse(binary['profile']['test'])
                self.assertNotEqual(poisoned.returncode, 0)
                self.assertIn('cfg_test=true', poisoned.stdout)
                proof = dict(version=1, package='hostpkg', binary='host', features=['test_tier_required'], default_features=True)
                plan = dict(fast_plan_version=1, execution_profile='pr-fast', scope='targeted',
                            groups=['oasis7_required'], oasis7_required_packages=['hostpkg'],
                            ordinary_execution_contract=self.execution_contract(),
                            architecture=dict(source=sha, tested=sha), ordinary_production_binary=proof)
                with patch.object(artifacts, 'ROOT', root), \
                        patch.object(artifacts, 'required_packages', return_value=['hostpkg']), \
                        patch.object(artifacts, 'required_arguments', return_value=[
                            '-p', 'hostpkg', '--lib', '--features', 'test_tier_required']), \
                        patch.dict(os.environ, dict(env, SOURCE_SHA=sha), clear=True):
                    artifacts.build(root / 'bundle', 'ordinary', plan=plan)
                    # No clean or different CARGO_TARGET_DIR: the previously bad
                    # target must be rebuilt under the trusted compiler here.
                    result = subprocess.run([str(root / 'bundle/bin/viewer')], text=True, capture_output=True)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertIn('cfg_test=false', result.stdout)
                    manifest = json.loads((root / 'bundle/manifest.json').read_bytes())
                    self.assertEqual(manifest['binaries']['viewer']['original_executable'], binary['executable'])
                    archive = root / 'published.tar.gz'
                    artifacts.pack(root / 'bundle', archive, suite='ordinary', plan=plan)
                    restored = root / 'restored'
                    restored.mkdir()
                    with tarfile.open(archive) as packed:
                        packed.extractall(restored, filter='data')
                    artifacts.load(restored, suite='ordinary', plan=plan)
                    original = (root / 'bundle/manifest.json').read_bytes()
                    selected = (restored / 'manifest.json').read_bytes()
                    for damage in (None, {}, dict(artifacts.production_context(), compiler_policy='cargo-config'),
                                   dict(artifacts.production_context(), encoded_rustflags='--cfg test'),
                                   dict(artifacts.production_context(), root_build_cfgs=['test']),
                                   dict(artifacts.production_context(), version=True)):
                        for location, raw in ((root / 'bundle', original), (restored, selected)):
                            invalid = json.loads(raw)
                            invalid['binaries']['viewer']['production_context'] = damage
                            (location / 'manifest.json').write_text(json.dumps(invalid))
                            with self.assertRaisesRegex(ValueError, 'controlled production'):
                                if location == restored:
                                    artifacts.load(restored, suite='ordinary', plan=plan)
                                else:
                                    artifacts.pack(location, root / 'invalid.tar.gz', suite='ordinary', plan=plan)
                        (root / 'bundle/manifest.json').write_bytes(original)
                        (restored / 'manifest.json').write_bytes(selected)
                    for number, cfg in enumerate(('test', 'feature="test_tier_required"')):
                        (root / 'build.rs').write_text('fn main() { println!('
                            + json.dumps('cargo:rustc-cfg=' + cfg) + '); }')
                        subprocess.run(['git', 'add', 'build.rs'], cwd=root, check=True)
                        subprocess.run(['git', '-c', 'user.name=CI', '-c', 'user.email=ci@example.invalid',
                                        'commit', '-qm', 'inject root cfg'], cwd=root, check=True)
                        new_sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=root, text=True).strip()
                        plan['architecture'] = dict(source=new_sha, tested=new_sha)
                        with patch.dict(os.environ, SOURCE_SHA=new_sha):
                            with self.assertRaisesRegex(ValueError, 'production build cfg'):
                                artifacts.build(root / f'rejected-{number}', 'ordinary', plan=plan)


    def fixture(self):
        manifest = {'package': {'name': 'hostpkg', 'version': '0.1.0'},
                    'bin': [{'name': 'host', 'path': 'src/bin/host.rs'}],
                    'features': {'default': [], 'test_tier_required': ['legacy_host'], 'legacy_host': []}}
        path = 'crates/hostpkg/src/child.rs'
        sources = {'crates/hostpkg/src/lib.rs': b'#[cfg(feature="legacy_host")] #[path="layer.rs"] pub mod gated;',
                   'crates/hostpkg/src/layer.rs': b'pub(in crate::gated) mod child; #[cfg(not(test))] pub fn value() -> u32 { child::S::value() }',
                   'crates/hostpkg/src/bin/host.rs': b'fn main() { assert_eq!(hostpkg::gated::value(), 7); }',
                   path: b'pub struct S; #[cfg(not(test))] impl S { pub fn value() -> u32 { 7 } }'}
        inputs = {'manifests': {'hostpkg': manifest}, 'directories': {'hostpkg': 'crates/hostpkg'},
                  'sources': sources, 'default_features': {'hostpkg': set()},
                  'ref_sources': {'base': {path: 'pub struct S;'},
                                  'source': {path: sources[path].decode()}}}
        config = {'artifact_build_contracts': {'viewer_binary': {'package': 'former_owner', 'bin': 'host'}}}
        return config, inputs, path

    def check_policy(self, inputs, path, proof=None):
        used = set()
        result = selector.changed_test_policy(
            'base', 'source', [path], {path: {'hostpkg'}}, {'hostpkg'},
            {'hostpkg': set(inputs['manifests']['hostpkg']['features'])},
            source_inputs=inputs, production_binary=proof, production_proof_paths=used)
        return result, used

    def test_default_production_rejects_transitively_enabled_test_tiers(self):
        import copy
        config, inputs, _ = self.fixture()
        spec = importlib.util.spec_from_file_location('default_tier_artifacts', HERE / 'ci-test-artifacts.py')
        artifacts = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(artifacts)
        for tier in ('test_tier_required', 'test_tier_full'):
            for source in ('default', 'legacy_host'):
                candidate = copy.deepcopy(inputs)
                manifest = candidate['manifests']['hostpkg']
                manifest['bin'][0]['required-features'] = ['legacy_host']
                manifest['features'][source] = [tier]
                manifest['features'].setdefault(tier, [])
                with self.subTest(tier=tier, source=source):
                    self.assertIsNone(selector.scheduled_viewer_default_production_binary(config, candidate))
                proof = dict(version=1, package='hostpkg', binary='host', default_features=True,
                             features=['legacy_host'], enabled_features=sorted({'default', 'legacy_host', tier}))
                with self.subTest(contract=tier), self.assertRaises(ValueError):
                    artifacts.default_production_binary_contract(dict(
                        ordinary_default_production_binary=proof,
                        ordinary_execution_contract=self.execution_contract(3)))

    def test_default_production_statement_requires_an_isolated_exact_build(self):
        config, inputs, path = self.fixture()
        inputs['manifests']['hostpkg']['bin'][0]['required-features'] = ['legacy_host']
        body = ('#[cfg(not(any(test, feature="test_tier_required")))] pub struct Phase; '
                '#[cfg(not(any(test, feature="test_tier_required")))] impl Drop for Phase { fn drop(&mut self) {} } '
                '#[inline] pub fn value() -> u32 { '
                '#[cfg(not(any(test, feature="test_tier_required")))] { drop(Phase); return 7; } 9 }')
        inputs['sources'][path] = body.encode()
        inputs['sources']['crates/hostpkg/src/layer.rs'] = b'pub mod child; pub use self::child::value;'
        inputs['ref_sources']['source'][path] = body
        with self.assertRaises(selector.TestPolicyError):
            self.check_policy(inputs, path, selector.scheduled_viewer_production_binary(config, inputs))
        proof = selector.scheduled_viewer_default_production_binary(config, inputs)
        used = set()
        result = selector.changed_test_policy(
            'base', 'source', [path], {path: {'hostpkg'}}, {'hostpkg'},
            {'hostpkg': set(inputs['manifests']['hostpkg']['features'])},
            source_inputs=inputs, default_production_binary=proof,
            default_production_proof_paths=used)
        self.assertEqual(used, {path})
        self.assertIn(path, result[2])
        self.assertEqual(proof['features'], ['legacy_host'])
        self.assertEqual(proof['enabled_features'], ['default', 'legacy_host'])
        spec = importlib.util.spec_from_file_location('default_artifacts', HERE / 'ci-test-artifacts.py')
        artifacts = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(artifacts)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'src/bin').mkdir(parents=True)
            (root / 'Cargo.toml').write_text('[package]\nname="hostpkg"\nversion="0.1.0"\n'
                '[[bin]]\nname="host"\npath="src/bin/host.rs"\nrequired-features=["legacy_host"]\n'
                '[features]\ndefault=[]\ntest_tier_required=["legacy_host"]\nlegacy_host=[]\n')
            for name, contents in inputs['sources'].items():
                (root / name.removeprefix('crates/hostpkg/')).write_bytes(contents)
            with (root / 'src/lib.rs').open('ab') as stream:
                stream.write(b'\n#[test] fn original_behavior() { assert_eq!(gated::value(), 9); }')
            for command in (['cargo', 'generate-lockfile'], ['git', 'init', '-q'], ['git', 'add', '.'],
                            ['git', '-c', 'user.name=CI', '-c', 'user.email=ci@example.invalid',
                             'commit', '-qm', 'fixture']):
                subprocess.run(command, cwd=root, check=True, capture_output=True)
            sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=root, text=True).strip()
            plan = dict(fast_plan_version=1, execution_profile='pr-fast', scope='targeted',
                        groups=['oasis7_required'], oasis7_required_packages=['hostpkg'],
                        ordinary_execution_contract=self.execution_contract(3), architecture=dict(source=sha, tested=sha), ordinary_default_production_binary=proof,
                        ordinary_production_binary=selector.scheduled_viewer_production_binary(config, inputs))
            bundle, restored = root / 'bundle', root / 'restored'
            with patch.object(artifacts, 'ROOT', root), \
                    patch.object(artifacts, 'required_packages', return_value=['hostpkg']), \
                    patch.object(artifacts, 'required_arguments', return_value=[
                        '-p', 'hostpkg', '--lib', '--features', 'test_tier_required']), \
                    patch.dict(os.environ, SOURCE_SHA=sha):
                variants = artifacts.build_variants('ordinary', plan)
                isolated = next(item for item in variants if item[0] == 'default-production-viewer')
                self.assertIn(isolated, artifacts.batch_ordinary_viewer_build(variants))
                self.assertEqual(isolated[1], ['build', '-p', 'hostpkg', '--bin', 'host', '--features', 'legacy_host'])
                artifacts.build(bundle, 'ordinary', plan=plan)
                archive = root / 'bundle.tar.gz'
                artifacts.pack(bundle, archive, suite='ordinary', plan=plan)
                restored.mkdir()
                with tarfile.open(archive) as packed:
                    packed.extractall(restored, filter='data')
                manifest, _ = artifacts.load(restored, suite='ordinary', plan=plan)
                entry = manifest['binaries']['default-production-viewer']
                subprocess.run([str(restored / entry['path'])], check=True)
                for damage in ({}, {'test': True}, {'features': ['default', 'legacy_host', 'test_tier_required']},
                               {'features': ['legacy_host']}, {'requested_features': []},
                               {'package': 'former_owner'}, {'default_features': False},
                               {'target': 'other'}, {'profile': {'test': True}}, {'variant': 'required'},
                               {'production_context': None},
                               {'production_context': dict(artifacts.production_context(), root_build_cfgs=['test'])}):
                    broken = dict(manifest, binaries=dict(manifest['binaries']))
                    broken['binaries']['default-production-viewer'] = dict(entry, **damage) if damage else {}
                    with self.subTest(damage=damage), self.assertRaises(ValueError):
                        artifacts.validate_default_production_binary(broken)

                (root / '.cargo').mkdir()
                wrapper = root / 'inject-wrapper'
                wrapper.write_text('#!/usr/bin/env python3\nimport os,sys\n'
                    'os.execv(sys.argv[1], sys.argv[1:]+([] if "--test" in sys.argv else ["--cfg","test"]))\n')
                wrapper.chmod(0o755)
                (root / '.cargo/config.toml').write_text('[build]\nrustflags=["--cfg","test"]\n'
                    f'rustc-wrapper={json.dumps(str(wrapper))}\n'
                    f'rustc-workspace-wrapper={json.dumps(str(wrapper))}\n')
                with patch.dict(os.environ, RUSTFLAGS='--cfg test', CARGO_ENCODED_RUSTFLAGS='--cfg\x1ftest'):
                    raw = subprocess.run(['cargo', 'run', '--bin', 'host', '--features', 'legacy_host'],
                                         cwd=root, capture_output=True, text=True)
                    self.assertNotEqual(raw.returncode, 0)
                    self.assertIn('assertion', raw.stderr)
                    artifacts.build(root / 'controlled', 'ordinary', plan=plan)
                    subprocess.run([str(root / 'controlled/bin/default-production-viewer')], check=True)
                for number, cfg in enumerate(('test', 'feature="test_tier_required"')):
                    (root / 'build.rs').write_text('fn main() { println!('
                        + json.dumps('cargo:rustc-cfg=' + cfg) + '); }')
                    subprocess.run(['git', 'add', 'build.rs'], cwd=root, check=True)
                    subprocess.run(['git', '-c', 'user.name=CI', '-c', 'user.email=ci@example.invalid',
                                    'commit', '-qm', 'inject build cfg'], cwd=root, check=True)
                    injected_sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=root, text=True).strip()
                    plan['architecture'] = dict(source=injected_sha, tested=injected_sha)
                    with patch.dict(os.environ, SOURCE_SHA=injected_sha):
                        with self.assertRaisesRegex(ValueError, 'production build cfg'):
                            artifacts.build(root / f'injected-{number}', 'ordinary', plan=plan)


    def test_block_valued_headers_preserve_unchanged_parent_gates(self):
        marker = '#[cfg(not(feature="test_tier_required"))]'
        for statement in (
            'if { true } { EDIT }', 'while { false } { EDIT }',
            'for _ in { [0] } { EDIT }', 'match { 0 } { _ => { EDIT } }',
            'for _ in { [0] }.into_iter() { EDIT }', 'async {}.then(|_| { EDIT });',
            'for Pattern { value } in [0] { EDIT }',
            'ARM_PATTERN',
        ):
            with self.subTest(statement=statement):
                config, inputs, path = self.fixture()
                inputs['manifests']['hostpkg']['bin'][0]['required-features'] = ['legacy_host']
                inputs['manifests']['hostpkg']['features']['disabled'] = []
                prefix = '#[cfg(feature="disabled")] '
                statement = ('match 0 { ' + prefix + ' Pattern { value } if true => { EDIT } _ => {} }'
                             if statement == 'ARM_PATTERN' else prefix + statement)
                body = 'pub fn value() { ' + statement.replace('EDIT', marker + ' let n: NeverCompiledType = 7;') + ' }'
                inputs['sources'][path] = body.encode()
                inputs['ref_sources']['base'][path] = body.replace(marker, '')
                inputs['ref_sources']['source'][path] = body
                with tempfile.TemporaryDirectory() as directory:
                    root = Path(directory)
                    (root / 'lib.rs').write_text(body)
                    # Success despite an undefined inner type proves the default
                    # compiler removed that branch; it cannot witness the edit.
                    subprocess.run(['rustc', '--edition=2024', '--crate-type=lib', str(root / 'lib.rs'),
                                    '-o', str(root / 'lib.rlib')], check=True, capture_output=True)
                used = set()
                try:
                    selector.changed_test_policy('base', 'source', [path], {path: {'hostpkg'}}, {'hostpkg'},
                        {'hostpkg': set(inputs['manifests']['hostpkg']['features'])}, source_inputs=inputs,
                        default_production_binary=selector.scheduled_viewer_default_production_binary(config, inputs),
                        default_production_proof_paths=used)
                except selector.TestPolicyError:
                    pass
                self.assertFalse(used)

    def test_an_unrelated_header_does_not_hide_known_production_evidence(self):
        config, inputs, path = self.fixture()
        inputs['manifests']['hostpkg']['bin'][0]['required-features'] = ['legacy_host']
        inputs['manifests']['hostpkg']['features']['disabled'] = []
        marker = '#[cfg(not(feature="test_tier_required"))]'
        body = ('fn unrelated() { #[cfg(feature="disabled")] if { true } {} } '
                'pub fn value() { ' + marker + ' let n = 7; }')
        inputs['sources'][path] = body.encode()
        inputs['ref_sources']['base'][path] = body.replace(marker, '')
        inputs['ref_sources']['source'][path] = body
        used = set()
        selector.changed_test_policy('base', 'source', [path], {path: {'hostpkg'}}, {'hostpkg'},
            {'hostpkg': set(inputs['manifests']['hostpkg']['features'])}, source_inputs=inputs,
            default_production_binary=selector.scheduled_viewer_default_production_binary(config, inputs),
            default_production_proof_paths=used)
        self.assertEqual(used, {path})

    def test_default_production_rejects_uncompiled_opaque_and_test_statements(self):
        cases = [
            '#[cfg(test)] pub fn value() { #[cfg(not(feature="test_tier_required"))] let n = 7; }',
            '#[erase] pub fn value() { #[cfg(not(feature="test_tier_required"))] let n = 7; }',
            'pub fn value() { #[cfg(feature="disabled")] { #[cfg(not(feature="test_tier_required"))] let n = 7; } }',
            'pub fn value() { #[cfg(feature="disabled")] let f = || { #[cfg(not(feature="test_tier_required"))] let n = 7; }; }',
            'pub fn value() { wrap! { #[cfg(not(feature="test_tier_required"))] let n = 7; } }',
            'pub fn value() { #[cfg(not(feature="test_tier_required"))] fn nested() {} }',
            '#[cfg_attr(feature="legacy_host", erase)] pub fn value() { #[cfg(not(feature="test_tier_required"))] let n = 7; }',
            'pub fn value() { #[cfg(unknown_predicate)] { #[cfg(not(feature="test_tier_required"))] let n = 7; } }',
        ]
        for body in cases:
            with self.subTest(body=body):
                config, inputs, path = self.fixture()
                inputs['manifests']['hostpkg']['bin'][0]['required-features'] = ['legacy_host']
                inputs['manifests']['hostpkg']['features']['disabled'] = []
                inputs['sources'][path] = body.encode()
                inputs['ref_sources']['base'][path] = body.replace('#[cfg(not(feature="test_tier_required"))]', '')
                inputs['ref_sources']['source'][path] = body
                proof = selector.scheduled_viewer_default_production_binary(config, inputs)
                used = set()
                try:
                    selector.changed_test_policy('base', 'source', [path], {path: {'hostpkg'}}, {'hostpkg'},
                        {'hostpkg': set(inputs['manifests']['hostpkg']['features'])}, source_inputs=inputs,
                        default_production_binary=proof, default_production_proof_paths=used)
                except selector.TestPolicyError:
                    pass
                self.assertFalse(used)

    def test_real_production_impl_build_and_artifact_are_required(self):
        config, inputs, path = self.fixture()
        with self.assertRaises(selector.TestPolicyError):
            self.check_policy(inputs, path)
        proof = selector.scheduled_viewer_production_binary(config, inputs)
        result, used = self.check_policy(inputs, path, proof)
        self.assertEqual(used, {path})
        self.assertIn(path, result[2])
        spec = importlib.util.spec_from_file_location('production_artifacts', HERE / 'ci-test-artifacts.py')
        artifacts = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(artifacts)
        plan = {'ordinary_production_binary': proof, 'ordinary_execution_contract': self.execution_contract()}
        with patch.object(artifacts, 'fast_plan', side_effect=lambda value: value), \
                patch.object(artifacts, 'ordinary_fast_targets', return_value=None), \
                patch.object(artifacts, 'ordinary_partition_targets', return_value=[]), \
                patch.object(artifacts, 'required_packages', return_value=['hostpkg']), \
                patch.object(artifacts, 'required_arguments', return_value=['-p', 'hostpkg', '--tests']), \
                patch.object(artifacts, 'ordinary_full_fast_targets', return_value=None), \
                patch.object(artifacts, 'ordinary_risk_supplements', return_value=[]):
            _, command, requested = next(item for item in artifacts.build_variants('ordinary', plan)
                                         if item[0] == 'viewer')
        self.assertEqual(command, ['build', '-p', 'hostpkg', '--bin', 'host', '--features', 'test_tier_required'])
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'src/bin').mkdir(parents=True)
            (root / 'Cargo.toml').write_text('[package]\nname="hostpkg"\nversion="0.1.0"\n'
                '[[bin]]\nname="host"\npath="src/bin/host.rs"\n'
                '[features]\ndefault=[]\ntest_tier_required=["legacy_host"]\nlegacy_host=[]\n')
            for name, contents in inputs['sources'].items():
                (root / name.removeprefix('crates/hostpkg/')).write_bytes(contents)
            env = dict(os.environ)
            env = artifacts.production_build_environment(env)
            completed = subprocess.run(['cargo', *command, '--message-format=json'], cwd=root, env=env,
                                       text=True, capture_output=True, check=True)
            binary = next(json.loads(line) for line in completed.stdout.splitlines()
                          if json.loads(line).get('executable'))
            subprocess.run([binary['executable']], check=True)
        entry = dict(package='hostpkg', target='host', target_kind=binary['target']['kind'],
                     test=binary['profile']['test'], profile=binary['profile'], default_features=True,
                     features=binary['features'], requested_features=requested,
                     production_context=artifacts.production_context())
        manifest = dict(scope='ordinary', execution_plan=plan, binaries={'viewer': entry})
        artifacts.validate_production_binary(manifest)
        for version in (1, 3, True):
            with self.subTest(contract_version=version), self.assertRaises(ValueError):
                artifacts.resolve_ordinary_execution_contract(dict(plan, ordinary_execution_contract=
                    dict(self.execution_contract(), version=version)))
        no_proof = {'ordinary_execution_contract': dict(self.execution_contract(), version=1)}
        self.assertEqual(artifacts.resolve_ordinary_execution_contract(no_proof)['version'], 1)
        artifacts.resolve_ordinary_execution_contract(plan)
        for damage in ({}, {'test': True}, {'features': []}, {'package': 'former_owner'},
                       {'default_features': False}, {'target_kind': ['lib']},
                       {'profile': {'test': True}}, {'requested_features': []}, {'profile': None},
                       {'features': {'test_tier_required': True}},
                       {'requested_features': {'test_tier_required': True}}, {'production_context': None},
                       {'production_context': dict(artifacts.production_context(), root_build_cfgs=['test'])}):
            with self.subTest(damage=damage), self.assertRaises(ValueError):
                artifacts.validate_production_binary(dict(manifest, binaries={'viewer': dict(entry, **damage)}
                    if damage else {}))

    def test_unchanged_inline_file_and_test_gates_cannot_be_bypassed(self):
        for attribute in ('#[erase]', '#![erase]', '#[cfg_attr(feature="legacy_host", erase)]'):
            with self.subTest(opaque=attribute):
                config, inputs, path = self.fixture()
                body = inputs['sources'][path].decode().replace('pub struct S;', '')
                body = attribute + ' ' + body + ' pub struct S;'
                inputs['sources'][path] = body.encode()
                inputs['ref_sources']['source'][path] = body
                proof = selector.scheduled_viewer_production_binary(config, inputs)
                try:
                    _, used = self.check_policy(inputs, path, proof)
                except selector.TestPolicyError:
                    used = set()
                self.assertFalse(used)
        for parent in ('#[cfg(feature="disabled")]', '#[cfg(test)]'):
            with self.subTest(parent=parent):
                config, inputs, path = self.fixture()
                inputs['manifests']['hostpkg']['features']['disabled'] = []
                inputs['sources']['crates/hostpkg/src/lib.rs'] = b'pub mod child;'
                inputs['ref_sources']['base'][path] = 'pub struct S; ' + parent + ' mod hidden {}'
                body = 'pub struct S; ' + parent + ' mod hidden { #[cfg(not(test))] impl super::S { fn never_compiled() {} } }'
                inputs['sources'][path] = body.encode()
                inputs['ref_sources']['source'][path] = body
                proof = selector.scheduled_viewer_production_binary(config, inputs)
                try:
                    _, used = self.check_policy(inputs, path, proof)
                except selector.TestPolicyError:
                    used = set()
                self.assertFalse(used)

    def test_missing_ambiguous_and_uncompiled_features_cannot_grant_proof(self):
        config, inputs, path = self.fixture()
        for mutate in ('missing', 'ambiguous', 'undeclared', 'uncompiled'):
            with self.subTest(mutate=mutate):
                import copy
                candidate = copy.deepcopy(inputs)
                if mutate == 'missing':
                    candidate['sources'].pop('crates/hostpkg/src/bin/host.rs')
                elif mutate == 'ambiguous':
                    candidate['manifests']['other'] = candidate['manifests']['hostpkg']
                elif mutate == 'undeclared':
                    candidate['manifests']['hostpkg']['features'].pop('test_tier_required')
                else:
                    candidate['manifests']['hostpkg']['bin'][0]['required-features'] = ['uncompiled']
                self.assertIsNone(selector.scheduled_viewer_production_binary(config, candidate))
        proof = selector.scheduled_viewer_production_binary(config, inputs)
        wrong = 'crates/hostpkg/src/layer/child.rs'
        inputs['sources'][wrong] = inputs['sources'][path]
        inputs['ref_sources']['base'][wrong] = 'pub struct S;'
        inputs['ref_sources']['source'][wrong] = inputs['sources'][wrong].decode()
        with self.assertRaises(selector.TestPolicyError):
            self.check_policy(inputs, wrong, proof)
        unused = 'crates/hostpkg/src/bin/admin.rs'
        inputs['manifests']['hostpkg']['bin'].append({'name': 'admin', 'path': 'src/bin/admin.rs'})
        inputs['sources'][unused] = b'#[cfg(not(test))] impl S {}'
        inputs['ref_sources']['base'][unused] = ''
        inputs['ref_sources']['source'][unused] = inputs['sources'][unused].decode()
        with self.assertRaises(selector.TestPolicyError):
            self.check_policy(inputs, unused, proof)
        inputs['sources'][path] = b'pub struct S; #[cfg(not(feature="unknown"))] impl S {}'
        inputs['ref_sources']['source'][path] = inputs['sources'][path].decode()
        self.assertFalse(self.check_policy(inputs, path, proof)[1])
        for body in ('#[cfg(test)] impl S {}',
                     '#[test] #[cfg(not(test))] fn hidden() {}'):
            inputs['sources'][path] = ('pub struct S; ' + body).encode()
            inputs['ref_sources']['source'][path] = inputs['sources'][path].decode()
            try:
                _, used = self.check_policy(inputs, path, proof)
            except selector.TestPolicyError:
                used = set()
            self.assertFalse(used)


class ArchitectureBuildTieringContracts(_ScopeFixtureBase):
    def tiering_fixture(self):
        import shutil
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        shutil.rmtree('crates', ignore_errors=True)
        self.write(
            'Cargo.toml',
            '[workspace]\nmembers=["crates/*","tools/action_seed_codegen"]\n',
        )
        self.write(
            'crates/oasis7_formal_protocol/Cargo.toml',
            '[package]\nname="oasis7_formal_protocol"\nversion="0.1.0"\n'
            '[features]\ntest_tier_required=[]\ntest_tier_full=["test_tier_required"]\n',
        )
        self.write('crates/oasis7_formal_protocol/src/lib.rs', 'pub fn proto_v() -> u64 { 1 }\n')
        self.write(
            'crates/oasis7_chain_runtime/Cargo.toml',
            '[package]\nname="oasis7_chain_runtime"\nversion="0.1.0"\n'
            '[dependencies]\noasis7_formal_protocol={path="../oasis7_formal_protocol"}\n'
            '[features]\ndefault=["wasmtime","node-libp2p"]\nwasmtime=[]\nnode-libp2p=[]\n'
            'test_tier_required=[]\ntest_tier_full=["test_tier_required"]\n',
        )
        self.write('crates/oasis7_chain_runtime/src/lib.rs', 'pub fn rt_v() -> u64 { 1 }\n')
        self.write(
            'crates/oasis7_wasm_executor/Cargo.toml',
            '[package]\nname="oasis7_wasm_executor"\nversion="0.1.0"\n',
        )
        self.write('crates/oasis7_wasm_executor/src/lib.rs', 'pub fn exec_v() -> u64 { 1 }\n')
        self.write(
            'crates/oasis7_agent_harness/Cargo.toml',
            '[package]\nname="oasis7_agent_harness"\nversion="0.1.0"\n'
            '[dependencies]\noasis7_formal_protocol={path="../oasis7_formal_protocol"}\n',
        )
        self.write('crates/oasis7_agent_harness/src/lib.rs', 'pub fn harness_v() -> u64 { 1 }\n')
        self.write(
            'crates/oasis7_custody_core/Cargo.toml',
            '[package]\nname="oasis7_custody_core"\nversion="0.1.0"\n'
            '[features]\ntest_tier_required=[]\ntest_tier_full=["test_tier_required"]\n',
        )
        self.write('crates/oasis7_custody_core/src/lib.rs', 'pub mod dev_test;\n')
        self.write('crates/oasis7_custody_core/src/dev_test.rs', 'pub fn custody_dev() -> u64 { 1 }\n')
        self.write(
            'tools/action_seed_codegen/Cargo.toml',
            '[package]\nname="action_seed_codegen"\nversion="0.1.0"\n',
        )
        # Trigger directory-level __library_readers__ on crates/oasis7_formal_protocol/src as in production.
        self.write(
            'tools/action_seed_codegen/src/main.rs',
            'fn main() { let _ = "crates/oasis7_formal_protocol/src/lib.rs"; }\n',
        )
        self.write('scripts/ci-required-scope.json', json.dumps(config))
        self.write('scripts/cargo-dev-architecture.json', (HERE / 'cargo-dev-architecture.json').read_text())
        return config, self.commit()

    def test_v5_ordinary_targets_and_v1_defer_full_tests_route_clean_and_risky_changes(self):
        config, base = self.tiering_fixture()

        # 1. Clean ordinary .rs edit with inferred action_seed_codegen library reader + workspace_support consumer -> v5.
        self.write('crates/oasis7_formal_protocol/src/lib.rs', 'pub fn proto_v() -> u64 { 2 }\n')
        ord_head = self.commit()
        ord_plan = selector.select(config, base, ord_head, profile='pr-fast')
        self.assertEqual(ord_plan['scope'], 'targeted')
        self.assertIn('action_seed_codegen', ord_plan['architecture']['packages'])
        self.assertIn('oasis7_formal_protocol', ord_plan['architecture']['packages'])
        self.assertEqual(ord_plan['architecture'].get('build_policy_version'), 5)
        self.assertEqual(ord_plan['architecture'].get('build_policy'), 'ordinary-targets')
        self.assertNotIn('test_profile_tiering', ord_plan['architecture'])
        self.assertEqual(
            ord_plan['architecture']['consumer_groups'],
            {
                'distfs': ['oasis7_formal_protocol'],
                'workspace_support': ['action_seed_codegen', 'oasis7_agent_harness'],
            },
        )

        # 2. Direct .rs edit in a pure workspace_support crate -> profile-matrix + defer-full-tests (no ordinary-targets).
        self.git('reset', '--hard', base)
        self.write('crates/oasis7_wasm_executor/src/lib.rs', 'pub fn exec_v() -> u64 { 2 }\n')
        sup_head = self.commit()
        sup_plan = selector.select(config, base, sup_head, profile='pr-fast')
        self.assertEqual(sup_plan['scope'], 'targeted')
        self.assertNotIn('build_policy', sup_plan['architecture'])
        self.assertNotIn('build_policy_version', sup_plan['architecture'])
        self.assertEqual(sup_plan['architecture'].get('test_profile_tiering_version'), 1)
        self.assertEqual(sup_plan['architecture'].get('test_profile_tiering'), 'defer-full-tests')

        # 3. Direct edit inside action_seed_codegen alongside ordinary crate -> withholds v5, uses defer-full-tests.
        self.git('reset', '--hard', base)
        self.write('crates/oasis7_formal_protocol/src/lib.rs', 'pub fn proto_v() -> u64 { 3 }\n')
        self.write(
            'tools/action_seed_codegen/src/main.rs',
            'fn main() { let _ = "crates/oasis7_formal_protocol/src/lib.rs"; println!("edited"); }\n',
        )
        mixed_head = self.commit()
        mixed_plan = selector.select(config, base, mixed_head, profile='pr-fast')
        self.assertNotIn('build_policy', mixed_plan['architecture'])
        self.assertEqual(mixed_plan['architecture'].get('test_profile_tiering_version'), 1)
        self.assertEqual(mixed_plan['architecture'].get('test_profile_tiering'), 'defer-full-tests')

        # 4. Cross-package workspace_support_profile_paths hit on an ordinary crate (oasis7_dev_test_worker) -> defer-full-tests.
        self.git('reset', '--hard', base)
        self.write('crates/oasis7_custody_core/src/dev_test.rs', 'pub fn custody_dev() -> u64 { 2 }\n')
        cross_plan = selector.select(config, base, self.commit(), profile='pr-fast')
        self.assertIn('oasis7_dev_test_worker', cross_plan['workspace_support_profiles'])
        self.assertNotIn('build_policy', cross_plan['architecture'])
        self.assertEqual(cross_plan['architecture'].get('test_profile_tiering_version'), 1)
        self.assertEqual(cross_plan['architecture'].get('test_profile_tiering'), 'defer-full-tests')

        # 5. If inferred support reader is registered as an architecture rule root in BASE -> withholds v5, uses defer-full-tests.
        self.git('reset', '--hard', base)
        arch_doc = json.loads((HERE / 'cargo-dev-architecture.json').read_text())
        arch_doc['rules'].append({
            'key': 'codegen-root-fixture',
            'upstream': 'doc/engineering/rust-governance/rust-engineering-contracts.design.md#trusted-local-architecture',
            'roots': [{'name': 'action_seed_codegen'}],
            'forbidden': [],
            'kinds': ['normal', 'build'],
            'declaration_kinds': ['normal', 'build', 'dev'],
            'profiles': [],
            'required_profiles': [],
            'allows': [],
            'exceptions': [],
        })
        self.write('scripts/cargo-dev-architecture.json', json.dumps(arch_doc))
        root_policy_base = self.commit()
        self.write('crates/oasis7_formal_protocol/src/lib.rs', 'pub fn proto_v() -> u64 { 22 }\n')
        root_plan = selector.select(config, root_policy_base, self.commit(), profile='pr-fast')
        self.assertNotIn('build_policy', root_plan['architecture'])
        self.assertEqual(root_plan['architecture'].get('test_profile_tiering_version'), 1)
        self.assertEqual(root_plan['architecture'].get('test_profile_tiering'), 'defer-full-tests')

        # 6. Production #[cfg], test_tier_full policy change, Cargo.toml edit, and full profiles withhold BOTH deferrals.
        self.git('reset', '--hard', base)
        self.write('crates/oasis7_formal_protocol/src/lib.rs', '#[cfg(unix)]\npub fn proto_v() -> u64 { 4 }\n')
        cfg_plan = selector.select(config, base, self.commit(), profile='pr-fast')
        self.assertNotIn('build_policy', cfg_plan['architecture'])
        self.assertNotIn('test_profile_tiering', cfg_plan['architecture'])

        self.git('reset', '--hard', base)
        self.write(
            'crates/oasis7_formal_protocol/src/lib.rs',
            'pub fn proto_v() -> u64 { 5 }\n#[cfg(feature = "test_tier_full")] #[test] fn added_full() {}\n',
        )
        policy_plan = selector.select(config, base, self.commit(), profile='pr-fast')
        self.assertIs(policy_plan['test_policy_changed'], True)
        self.assertNotIn('build_policy', policy_plan['architecture'])
        self.assertNotIn('test_profile_tiering', policy_plan['architecture'])

        self.git('reset', '--hard', base)
        self.write(
            'crates/oasis7_wasm_executor/Cargo.toml',
            '[package]\nname="oasis7_wasm_executor"\nversion="0.1.0"\n# manifest edit\n',
        )
        manifest_plan = selector.select(config, base, self.commit(), profile='pr-fast')
        self.assertNotIn('build_policy', manifest_plan['architecture'])
        self.assertNotIn('test_profile_tiering', manifest_plan['architecture'])

        for full_profile in ('periodic-full', 'candidate-full'):
            full_plan = selector.full_plan(config, full_profile, ord_head)
            self.assertNotIn('build_policy', full_plan['architecture'])
            self.assertNotIn('test_profile_tiering', full_plan['architecture'])

    def test_v6_ordinary_targets_and_v2_defer_full_tests_unlock_unconditional_test_edits(self):
        config, _ = self.tiering_fixture()
        self.write(
            'crates/oasis7_formal_protocol/src/lib.rs',
            '#[cfg(test)]\n#[path = "unwatched_tests.rs"]\nmod tests;\n'
            '#[cfg(all(test, feature = "test_tier_full"))]\n#[path = "full_only_tests.rs"]\nmod full_tests;\n'
            '#[cfg(all(test, feature = "test_tier_full"))]\nmod inline_full { #[test] fn f1() {} }\n'
            'pub fn proto_v() -> u64 { 1 }\n',
        )
        self.write('crates/oasis7_formal_protocol/src/unwatched_tests.rs', '#[test]\nfn base_case() {}\n')
        self.write('crates/oasis7_formal_protocol/src/full_only_tests.rs', '#[test]\nfn full_case() {}\n')
        self.write(
            'crates/oasis7_chain_runtime/src/lib.rs',
            'pub fn rt_v() -> u64 { 1 }\n#[cfg(test)] mod t { #[test] fn old_rt_case() {} }\n',
        )
        v6_base = self.commit()

        # 1a. Pure new #[derive] + #[test] addition in unwatched_tests.rs keeps test_policy_changed=False -> v5.
        self.write(
            'crates/oasis7_formal_protocol/src/unwatched_tests.rs',
            '#[test]\nfn base_case() {}\n'
            '#[derive(Debug, PartialEq, Eq)]\nstruct ShapeWitness { v: u64 }\n'
            '#[test]\nfn added_unconditional_case() { assert_eq!(ShapeWitness { v: 1 }.v, 1); }\n',
        )
        benign_ord_plan = selector.select(config, v6_base, self.commit(), profile='pr-fast')
        self.assertIs(benign_ord_plan['test_policy_changed'], False)
        self.assertEqual(benign_ord_plan['architecture'].get('build_policy_version'), 5)
        self.assertEqual(benign_ord_plan['architecture'].get('build_policy'), 'ordinary-targets')

        # 1b. Renaming/replacing #[test] + #[derive] in unwatched_tests.rs with inferred action_seed_codegen reader
        #     sets test_policy_changed=True -> unlocked as ordinary-targets v6!
        self.git('reset', '--hard', v6_base)
        self.write(
            'crates/oasis7_formal_protocol/src/unwatched_tests.rs',
            '#[derive(Debug, PartialEq, Eq)]\nstruct ShapeWitness { v: u64 }\n'
            '#[test]\nfn renamed_unconditional_case() { assert_eq!(ShapeWitness { v: 1 }.v, 1); }\n',
        )
        uncond_ord_plan = selector.select(config, v6_base, self.commit(), profile='pr-fast')
        self.assertIs(uncond_ord_plan['test_policy_changed'], True)
        self.assertIn('action_seed_codegen', uncond_ord_plan['architecture']['packages'])
        self.assertEqual(uncond_ord_plan['architecture'].get('build_policy_version'), 6)
        self.assertEqual(uncond_ord_plan['architecture'].get('build_policy'), 'ordinary-targets')
        self.assertNotIn('test_profile_tiering', uncond_ord_plan['architecture'])

        # 2. Renaming/updating unconditional #[test] in a pure ordinary crate without support readers -> ordinary-targets v6!
        self.git('reset', '--hard', v6_base)
        self.write(
            'crates/oasis7_chain_runtime/src/lib.rs',
            'pub fn rt_v() -> u64 { 1 }\n#[cfg(test)] mod t { #[test] fn renamed_rt_case() {} }\n',
        )
        pure_ord_plan = selector.select(config, v6_base, self.commit(), profile='pr-fast')
        self.assertIs(pure_ord_plan['test_policy_changed'], True)
        self.assertEqual(pure_ord_plan['architecture'].get('build_policy_version'), 6)
        self.assertEqual(pure_ord_plan['architecture'].get('build_policy'), 'ordinary-targets')

        # 3. Unconditional #[derive] + #[test] addition in workspace_support crate -> defer-full-tests v2!
        self.git('reset', '--hard', v6_base)
        self.write(
            'crates/oasis7_wasm_executor/src/lib.rs',
            'pub fn exec_v() -> u64 { 1 }\n'
            '#[cfg(test)]\nmod tests {\n'
            '    #[derive(Debug, PartialEq, Eq)]\n    struct ExecWitness(u64);\n'
            '    #[test]\n    fn added_support_case() { assert_eq!(ExecWitness(super::exec_v()), ExecWitness(1)); }\n'
            '}\n',
        )
        uncond_sup_plan = selector.select(config, v6_base, self.commit(), profile='pr-fast')
        self.assertIs(uncond_sup_plan['test_policy_changed'], True)
        self.assertNotIn('build_policy', uncond_sup_plan['architecture'])
        self.assertEqual(uncond_sup_plan['architecture'].get('test_profile_tiering_version'), 2)
        self.assertEqual(uncond_sup_plan['architecture'].get('test_profile_tiering'), 'defer-full-tests')

        # 4. Adding/renaming a test inside a submodule or inline module gated behind
        #    #[cfg(all(test, feature = "test_tier_full"))] withholds BOTH deferrals.
        self.git('reset', '--hard', v6_base)
        self.write(
            'crates/oasis7_formal_protocol/src/full_only_tests.rs',
            '#[test]\nfn full_case() {}\n#[test]\nfn second_full_case() {}\n',
        )
        gated_sub_plan = selector.select(config, v6_base, self.commit(), profile='pr-fast')
        self.assertIs(gated_sub_plan['test_policy_changed'], True)
        self.assertNotIn('build_policy', gated_sub_plan['architecture'])
        self.assertNotIn('test_profile_tiering', gated_sub_plan['architecture'])

        self.git('reset', '--hard', v6_base)
        self.write(
            'crates/oasis7_formal_protocol/src/lib.rs',
            '#[cfg(test)]\n#[path = "unwatched_tests.rs"]\nmod tests;\n'
            '#[cfg(all(test, feature = "test_tier_full"))]\n#[path = "full_only_tests.rs"]\nmod full_tests;\n'
            '#[cfg(all(test, feature = "test_tier_full"))]\nmod inline_full { #[test] fn f1() {} #[test] fn f2() {} }\n'
            'pub fn proto_v() -> u64 { 1 }\n',
        )
        enclosed_cfg_plan = selector.select(config, v6_base, self.commit(), profile='pr-fast')
        self.assertIs(enclosed_cfg_plan['test_policy_changed'], True)
        self.assertNotIn('build_policy', enclosed_cfg_plan['architecture'])
        self.assertNotIn('test_profile_tiering', enclosed_cfg_plan['architecture'])

        # 5. Nested standalone/excluded sub-crate under an ordinary crate's tests/ directory must not
        #    masquerade as an auto-discovered integration test target of the outer member.
        self.git('reset', '--hard', v6_base)
        self.write(
            'crates/oasis7_formal_protocol/tests/subcrate/Cargo.toml',
            '[package]\nname="subcrate_fixture"\nversion="0.1.0"\n',
        )
        self.write(
            'crates/oasis7_formal_protocol/tests/subcrate/main.rs',
            '#[test]\nfn sub_old() {}\nfn main() {}\n',
        )
        nested_base = self.commit()
        self.write(
            'crates/oasis7_formal_protocol/tests/subcrate/main.rs',
            '#[test]\nfn sub_renamed() {}\nfn main() {}\n',
        )
        nested_plan = selector.select(config, nested_base, self.commit(), profile='pr-fast')
        self.assertNotIn('build_policy', nested_plan['architecture'])
        self.assertNotIn('test_profile_tiering', nested_plan['architecture'])

        # 6. Widened main-fast (C0 < C1 < C2 with policy_ref=C1) checks BOTH (C0, C2) and (C1, C2):
        #    reverted Cargo.toml or gated cfg edit in C1 withholds v5/v6/v1/v2, while clean C1 -> C2 unlocks v6.
        self.git('reset', '--hard', v6_base)
        self.write(
            'crates/oasis7_wasm_executor/Cargo.toml',
            '[package]\nname="oasis7_wasm_executor"\nversion="0.1.0"\n# transient C1 edit\n',
        )
        c1_dirty = self.commit()
        self.write(
            'crates/oasis7_wasm_executor/Cargo.toml',
            '[package]\nname="oasis7_wasm_executor"\nversion="0.1.0"\n',
        )
        self.write(
            'crates/oasis7_chain_runtime/src/lib.rs',
            'pub fn rt_v() -> u64 { 1 }\n#[cfg(test)] mod t { #[test] fn widened_rt_case() {} }\n',
        )
        c2_reverted = self.commit()
        widened_reverted_plan = selector.select(
            config, v6_base, c2_reverted, profile='main-fast', policy_ref=c1_dirty,
        )
        self.assertNotIn('build_policy', widened_reverted_plan['architecture'])
        self.assertNotIn('test_profile_tiering', widened_reverted_plan['architecture'])

        self.git('reset', '--hard', v6_base)
        self.write(
            'crates/oasis7_chain_runtime/src/lib.rs',
            'pub fn rt_v() -> u64 { 1 }\n#[cfg(test)] mod t { #[test] fn step1_rt_case() {} }\n',
        )
        c1_clean = self.commit()
        self.write(
            'crates/oasis7_chain_runtime/src/lib.rs',
            'pub fn rt_v() -> u64 { 1 }\n#[cfg(test)] mod t { #[test] fn step2_rt_case() {} }\n',
        )
        c2_clean = self.commit()
        widened_clean_plan = selector.select(
            config, v6_base, c2_clean, profile='main-fast', policy_ref=c1_clean,
        )
        self.assertEqual(widened_clean_plan['architecture'].get('build_policy_version'), 6)
        self.assertEqual(widened_clean_plan['architecture'].get('build_policy'), 'ordinary-targets')
        self.assertEqual(widened_clean_plan.get('ordinary_unconditional_test_policy_version'), 1)

    def test_ordinary_unconditional_test_policy_v1_preserves_container_required_features_and_fails_closed(self):
        for bad_ver in (0, 2, True, '1', None):
            cfg_bad = json.loads((HERE / 'ci-required-scope.json').read_text())
            cfg_bad['ordinary_unconditional_test_policy_version'] = bad_ver
            with self.assertRaisesRegex(ValueError, 'invalid ordinary unconditional test policy capability'):
                selector.validate_config(cfg_bad)

        config, _ = self.tiering_fixture()
        self.write(
            'crates/oasis7_runtime/Cargo.toml',
            '[package]\nname="oasis7_runtime"\nversion="0.1.0"\n'
            '[features]\ndefault=[]\nwasmtime=[]\ntest_tier_required=[]\ntest_tier_full=["test_tier_required"]\n',
        )
        self.write(
            'crates/oasis7_runtime/src/lib.rs',
            'pub fn run_v() -> u64 { 1 }\n'
            '#[cfg(test)]\nmod tests {\n    #[test]\n    fn old_runtime_case() {}\n}\n'
            '#[cfg(all(test, feature = "test_tier_full"))]\nmod full_tests {\n    #[test]\n    fn full_only() {}\n}\n',
        )
        self.write(
            'crates/oasis7_runtime/tests/incremental_full_scales.rs',
            '#[test]\nfn scale_smoke() {}\n',
        )
        self.write(
            'crates/oasis7_runtime/tests/unrelated_smoke.rs',
            '#[test]\nfn old_smoke() {}\n',
        )
        self.write(
            'crates/oasis7_formal_protocol/src/lib.rs',
            '#[cfg(test)]\nmod tests { #[test] fn old_proto_case() {} }\n'
            'pub fn proto_v() -> u64 { 1 }\n',
        )
        base = self.commit()

        # 1a. Unconditional #[test] rename in crates/oasis7_runtime/src/lib.rs:
        #     emits ordinary_unconditional_test_policy_version=1, keeps candidate_container_eligible=True,
        #     zero host_docker_partitions, zero deferred/required WASM fixtures, while retaining test-only scale risk target!
        self.write(
            'crates/oasis7_runtime/src/lib.rs',
            'pub fn run_v() -> u64 { 1 }\n'
            '#[cfg(test)]\nmod tests {\n    #[test]\n    fn renamed_runtime_case() {}\n}\n'
            '#[cfg(all(test, feature = "test_tier_full"))]\nmod full_tests {\n    #[test]\n    fn full_only() {}\n}\n',
        )
        rt_head = self.commit()
        rt_plan = selector.select(config, base, rt_head, profile='pr-fast')
        self.assertIs(rt_plan['test_policy_changed'], True)
        self.assertEqual(rt_plan.get('ordinary_unconditional_test_policy_version'), 1)
        self.assertNotIn('ordinary_fast_targets', rt_plan)
        self.assertIn('ordinary_risk_targets', rt_plan)
        rt_contract = rt_plan['ordinary_execution_contract']
        self.assertIs(rt_contract['candidate_container_eligible'], True)
        self.assertIs(rt_contract['build_container_eligible'], True)
        self.assertEqual(rt_contract['host_docker_partitions'], [])
        self.assertEqual(rt_contract['required_host_docker_wasm_fixtures'], [])
        self.assertEqual(rt_contract['deferred_host_docker_wasm_fixtures'], [])
        self.assertFalse(selector._ordinary_runtime_full_requires_host_docker(rt_plan, config))
        self.assertEqual(selector._ordinary_host_docker_wasm_fixture_needs(config, rt_plan), (False, False))

        # 1b. Unconditional #[test] rename in an unrelated integration test (tests/unrelated_smoke.rs)
        #     unlocks scale_path_unrelated_to_targets and omits ordinary_risk_targets too!
        self.git('reset', '--hard', base)
        self.write(
            'crates/oasis7_runtime/tests/unrelated_smoke.rs',
            '#[test]\nfn renamed_smoke() {}\n',
        )
        unrelated_rt_plan = selector.select(config, base, self.commit(), profile='pr-fast')
        self.assertEqual(unrelated_rt_plan.get('ordinary_unconditional_test_policy_version'), 1)
        self.assertNotIn('ordinary_risk_targets', unrelated_rt_plan)
        self.assertEqual(unrelated_rt_plan['ordinary_partitions'], ['native-0', 'native-1', 'native-2', 'native-3'])
        self.git('reset', '--hard', rt_head)

        # 2. Mixed-version safety: when BOTH ordinary_unconditional_test_policy_version and
        #    ordinary_required_tier_lock_version are absent from BASE/tested config, conservative
        #    host-Docker fixtures remain active.
        legacy_cfg = {
            k: v for k, v in config.items()
            if k not in ('ordinary_unconditional_test_policy_version', 'ordinary_required_tier_lock_version')
        }
        legacy_base_plan = selector.select(legacy_cfg, base, rt_head, profile='pr-fast')
        self.assertNotIn('ordinary_unconditional_test_policy_version', legacy_base_plan)
        self.assertNotIn('ordinary_required_tier_lock_version', legacy_base_plan)
        self.assertIs(legacy_base_plan['ordinary_execution_contract']['candidate_container_eligible'], False)
        self.assertEqual(
            legacy_base_plan['ordinary_execution_contract']['deferred_host_docker_wasm_fixtures'],
            ['builtin_test_modules'],
        )

        self.write('scripts/ci-required-scope.json', json.dumps(legacy_cfg))
        old_tested_head = self.commit()
        mixed_tested_plan = selector.select(config, base, old_tested_head, profile='pr-fast')
        self.assertNotIn('ordinary_unconditional_test_policy_version', mixed_tested_plan)
        self.assertNotIn('ordinary_required_tier_lock_version', mixed_tested_plan)

        # 3. Real #[cfg(feature = "test_tier_full")] test edit withholds ordinary_unconditional_test_policy_version
        #    (retaining rust-baseline architecture test_tier_full compile check) while ordinary_required_tier_lock_version=1
        #    keeps oasis7_required strictly in required tier (container-eligible, zero host-Docker WASM fixtures).
        self.git('reset', '--hard', base)
        self.write(
            'crates/oasis7_runtime/src/lib.rs',
            'pub fn run_v() -> u64 { 1 }\n'
            '#[cfg(test)]\nmod tests {\n    #[test]\n    fn old_runtime_case() {}\n}\n'
            '#[cfg(all(test, feature = "test_tier_full"))]\nmod full_tests {\n'
            '    #[test]\n    fn full_only() {}\n    #[test]\n    fn added_full_only() {}\n}\n',
        )
        full_cfg_head = self.commit()
        full_cfg_plan = selector.select(config, base, full_cfg_head, profile='pr-fast')
        self.assertIs(full_cfg_plan['test_policy_changed'], True)
        self.assertNotIn('ordinary_unconditional_test_policy_version', full_cfg_plan)
        self.assertEqual(full_cfg_plan['ordinary_required_tier_lock_version'], 1)
        self.assertIs(full_cfg_plan['ordinary_execution_contract']['candidate_container_eligible'], True)
        self.assertEqual(
            full_cfg_plan['ordinary_execution_contract']['deferred_host_docker_wasm_fixtures'],
            [],
        )
        legacy_full_cfg_plan = selector.select(legacy_cfg, base, full_cfg_head, profile='pr-fast')
        self.assertIs(legacy_full_cfg_plan['ordinary_execution_contract']['candidate_container_eligible'], False)
        self.assertEqual(
            legacy_full_cfg_plan['ordinary_execution_contract']['deferred_host_docker_wasm_fixtures'],
            ['builtin_test_modules'],
        )

        # 4. Pure workspace_support unconditional test edit does NOT emit ordinary_unconditional_test_policy_version.
        self.git('reset', '--hard', base)
        self.write(
            'crates/oasis7_wasm_executor/src/lib.rs',
            'pub fn exec_v() -> u64 { 1 }\n#[cfg(test)] mod t { #[test] fn sup_case() {} }\n',
        )
        sup_only_plan = selector.select(config, base, self.commit(), profile='pr-fast')
        self.assertIs(sup_only_plan['test_policy_changed'], True)
        self.assertNotIn('ordinary_unconditional_test_policy_version', sup_only_plan)

        # 5. Multi-package ordinary unconditional test rename exceeding the 60s compact budget keeps 4 shards native-0..3
        #    while confining host_docker_partitions solely to native-0 (iws_legacy_workload owner) with zero deferred WASM fixtures!
        self.git('reset', '--hard', base)
        self.write(
            'crates/oasis7_formal_protocol/src/lib.rs',
            '#[cfg(test)]\nmod tests { #[test] fn renamed_proto_case() {} }\n'
            'pub fn proto_v() -> u64 { 1 }\n',
        )
        multi_ord_plan = selector.select(config, base, self.commit(), profile='pr-fast')
        self.assertEqual(multi_ord_plan.get('ordinary_unconditional_test_policy_version'), 1)
        self.assertNotIn('ordinary_dynamic_partition_version', multi_ord_plan)
        self.assertEqual(multi_ord_plan['ordinary_partitions'], ['native-0', 'native-1', 'native-2', 'native-3'])
        self.assertEqual(multi_ord_plan['ordinary_execution_contract']['host_docker_partitions'], ['native-0'])
        self.assertEqual(multi_ord_plan['ordinary_execution_contract']['deferred_host_docker_wasm_fixtures'], [])

        # 6. Lightweight non-excluded multi-harness package (oasis7_ops_tools, 5 harnesses = 490 ms <= 60s)
        #    unlocks compact 2-shard native-0..1 scheduling under ordinary_unconditional_test_policy_version=1!
        self.git('reset', '--hard', base)
        self.write(
            'crates/oasis7_ops_tools/Cargo.toml',
            '[package]\nname="oasis7_ops_tools"\nversion="0.1.0"\n',
        )
        self.write(
            'crates/oasis7_ops_tools/src/lib.rs',
            'pub fn ops_v() -> u64 { 1 }\n#[cfg(test)] mod tests { #[test] fn old_ops() {} }\n',
        )
        ops_base = self.commit()
        self.write(
            'crates/oasis7_ops_tools/src/lib.rs',
            'pub fn ops_v() -> u64 { 1 }\n#[cfg(test)] mod tests { #[test] fn renamed_ops() {} }\n',
        )
        compact_plan = selector.select(config, ops_base, self.commit(), profile='pr-fast')
        self.assertEqual(compact_plan.get('ordinary_unconditional_test_policy_version'), 1)
        self.assertEqual(compact_plan.get('ordinary_dynamic_partition_version'), 1)
        self.assertEqual(compact_plan['ordinary_partitions'], ['native-0', 'native-1'])

    def test_legacy_unversioned_test_tier_downgrade_transitional_fallback(self):
        legacy_config = self.fast_config()
        path = 'crates/core/src/lib.rs'
        self.write(path, '#[cfg(feature = "test_tier_required")]\n#[test]\nfn regression() {}\n')
        base = self.commit()
        self.write(path, '#[cfg(feature = "test_tier_full")]\n#[test]\nfn regression() {}\n')
        legacy_plan = selector.select(legacy_config, base, self.commit(), profile='pr-fast')
        self.assertTrue(legacy_plan['test_policy_changed'])
        self.assertEqual(legacy_plan['test_policy_paths'], [path])
        self.assertIn('core', legacy_plan['oasis7_required_packages'])
        self.assertTrue(any('full features' in reason for reason in legacy_plan['fast_plan_exceptions']))

    def test_ordinary_required_tier_lock_decouples_standalone_narrow_and_downgrade_inputs(self):
        for bad_ver in (0, 2, True, '1', None):
            bad_cfg = dict(self.fast_config(), ordinary_required_tier_lock_version=bad_ver)
            with self.assertRaisesRegex(ValueError, 'invalid ordinary required tier lock capability'):
                selector.validate_config(bad_cfg)

        config = dict(self.fast_config(), ordinary_required_tier_lock_version=1)
        config['rules'].append(
            {'match': ['tools/oasis7-ci/**', 'third_party/oasis7-ci/**'],
             'groups': ['baseline'], 'reason': 'standalone ci workspace'}
        )
        self.write('third_party/oasis7-ci/src/sha256.rs', 'pub fn hash() -> u8 { 1 }\n#[test] fn old_t() {}\n')
        self.write('tools/oasis7-ci/src/lib.rs', 'pub fn cli() -> u8 { 1 }\n#[test] fn old_cli() {}\n')
        self.write('tools/oasis7-command-center/src/main.rs', 'fn main() {}\n#[test] fn old_cc() {}\n')
        base_a = self.commit()
        self.write('third_party/oasis7-ci/src/sha256.rs', 'pub fn hash() -> u8 { 2 }\n#[test] fn renamed_t() {}\n')
        self.write('tools/oasis7-ci/src/lib.rs', 'pub fn cli() -> u8 { 2 }\n#[test] fn renamed_cli() {}\n')
        self.write('tools/oasis7-command-center/src/main.rs', 'fn main() {}\n#[test] fn renamed_cc() {}\n')
        plan_a = selector.select(config, base_a, self.commit(), profile='pr-fast')
        self.assertFalse(plan_a['test_policy_changed'])
        self.assertEqual(plan_a['test_policy_paths'], [])
        self.assertEqual(plan_a['fast_plan_exceptions'], [])

        self.write('crates/core/src/lib.rs',
                   'pub const EMBED: &str = include_str!("../../../third_party/oasis7-ci/src/sha256.rs");\n')
        base_embed = self.commit()
        self.write('third_party/oasis7-ci/src/sha256.rs',
                   '#[cfg(target_os = "macos")] pub fn hash() -> u8 { 3 }\n')
        plan_embed = selector.select(config, base_embed, self.commit(), profile='pr-fast')
        self.assertEqual(plan_embed['scope'], 'full')

        comp_cfg = dict(self.component_config(), ordinary_required_tier_lock_version=1,
                        ordinary_case_prefix_contract_version=1)
        self.write('crates/core/src/lib.rs', 'pub mod extra;\n#[cfg(feature="test_tier_full")] mod full_mod;\n')
        self.write('crates/core/src/extra.rs', 'pub fn val() -> u8 { 1 }\n')
        self.write('crates/core/src/full_mod.rs', '#[test] fn full_c() {}\n')
        comp_cfg['ordinary_fast_targets']['core-lib'].update(
            case_prefixes=['scoped::'], cases=['scoped::c1'],
        )
        base_b = self.commit()
        self.write('crates/core/src/extra.rs', 'pub fn val() -> u8 { 2 }\n#[test] fn unscoped_req() {}\n')
        plan_b = selector.select(comp_cfg, base_b, self.commit(), profile='pr-fast')
        self.assertFalse(plan_b['test_policy_changed'])
        self.assertNotIn('ordinary_fast_targets', plan_b)
        self.assertTrue(any('expanded coverage: crates/core/src/extra.rs' in r for r in plan_b['reasons']))

        self.git('reset', '--hard', base_b)
        self.write('crates/core/src/full_mod.rs', '#[test] fn full_c() { assert!(true); }\n')
        plan_b_full = selector.select(comp_cfg, base_b, self.commit(), profile='pr-fast')
        self.assertTrue(plan_b_full['test_policy_changed'])
        self.assertNotIn('test_tier_downgrade_paths', plan_b_full)
        self.assertEqual(plan_b_full['fast_plan_exceptions'], [selector.REQUIRED_TIER_POLICY_EXCEPTION])

        self.git('reset', '--hard', base_b)
        self.write('crates/core/src/lib.rs', 'pub mod a;\npub mod b;\n')
        self.write('crates/core/src/a.rs', '#[test] fn must_run_in_pr() {}\n')
        self.write('crates/core/src/b.rs', 'pub fn ok() {}\n')
        base_d = self.commit()
        self.write('crates/core/src/a.rs', 'pub fn emptied() {}\n')
        self.write('crates/core/src/b.rs',
                   'pub fn ok() {}\n#[cfg(feature = "test_tier_full")] #[test] fn moved_to_full() {}\n')
        plan_d = selector.select(config, base_d, self.commit(), profile='pr-fast')
        self.assertTrue(plan_d['test_policy_changed'])
        self.assertEqual(plan_d['test_tier_downgrade_paths'], ['crates/core/src/a.rs', 'crates/core/src/b.rs'])
        self.assertEqual(plan_d['fast_plan_exceptions'], [selector.REQUIRED_TIER_DOWNGRADE_EXCEPTION])
        self.assertTrue(any('test tier downgraded from required to full: crates/core/src/a.rs' == r
                            for r in plan_d['reasons']))


if __name__ == '__main__':
    unittest.main()
