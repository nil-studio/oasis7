#!/usr/bin/env python3
"""Workspace feature inventory contracts, with real offline Cargo metadata."""
import importlib.util
from pathlib import Path
import tempfile
import unittest

HERE = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('architecture', HERE / 'cargo-dev-architecture.py')
checker = importlib.util.module_from_spec(spec)
spec.loader.exec_module(checker)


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



if __name__ == "__main__":
    unittest.main()
