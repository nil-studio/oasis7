#!/usr/bin/env python3
"""TargetedArtifactProcess regressions split from ci-formal-process.test.py."""
import copy
from contextlib import ExitStack
from concurrent.futures import ThreadPoolExecutor
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(HERE))


def module(name):
    spec = importlib.util.spec_from_file_location(name.replace('-', '_'), HERE / (name + '.py'))
    result = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(result)
    return result


artifacts = module('ci-test-artifacts')
from ci_process_runner import run


FULL_SYNC_CASES = (
    'formal_full_sync_pins_the_first_verified_target_cut_across_providers',
    'formal_full_sync_rejects_over_budget_material_without_publishing_then_recovers',
    'formal_full_sync_pins_only_objects_the_successful_candidate_persisted',
    'formal_full_sync_shared_budget_accumulates_prior_charges_without_publishing',
)


def fast_execution_selection(packages=('oasis7_viewer_codec',), suites=()):
    return dict(
        fast_plan_version=1,
        execution_profile='pr-fast',
        scope='targeted',
        groups=['baseline', 'oasis7_required'] + (['formal_process'] if suites else []),
        oasis7_required_packages=list(packages),
        oasis7_required_wasm_packages=[p for p in packages if p in artifacts.PORTABLE_REQUIRED_PACKAGES],
        formal_suites=list(suites),
        test_policy_changed=False,
        architecture=dict(source='source', tested='tested'),
    )


def targeted_artifact_selection():
    return fast_execution_selection(packages=('oasis7_chain_runtime',)) | dict(
        ordinary_artifact_partition_version=2,
        ordinary_partitions=['controls', 'native-0', 'native-1', 'native-2', 'native-3'],
    )


def targeted_artifact_costs(rows=()):
    return dict(
        version=1,
        fallback_ms=1000,
        evidence=dict(
            run_id=43179733413,
            run_attempt=1,
            source_sha='718dee8464b5681082d7ab4ea7d267cd838ead8c',
            tested_sha='40c170e7837b1bf0d30ab877a2a826b37555ba71',
            policy_sha='e2dbafdaf507a1f228c09c1d2d49420f278117ae',
        ),
        harnesses=list(rows),
    )


def targeted_artifact_coverage(manifest, entries):
    selected = []
    for entry in entries:
        binary = manifest['binaries'][entry['binary']]
        if entry.get('batch'):
            names = set(binary['tests']) - set(binary['ignored_tests'])
            names -= set(entry.get('skip', ())) | set(entry.get('skip_exact', ()))
        elif 'filter' in entry:
            names = {name for name in binary['tests'] if entry['filter'] in name
                     and name not in binary['ignored_tests']}
        else:
            names = {entry['name']}
        selected.extend((entry['binary'], name) for name in names)
    return selected


def complete_artifact_selection():
    return fast_execution_selection() | dict(
        scope='full',
        ordinary_artifact_partition_version=1,
        ordinary_partitions=['controls', 'runtime', 'component-libs', 'integrations-0', 'integrations-1'],
    )


def complete_artifact_manifest(selected):
    binaries = {}
    for name, package, kind, variant in [
        ('runtime-tests', 'oasis7_chain_runtime', 'lib', 'required'),
        ('oasis7-lib-tests', 'oasis7', 'lib', 'required'),
        ('component', 'oasis7_runtime', 'lib', 'required'),
        ('new-integration', 'oasis7_runtime', 'test', 'required'),
        ('supplement', 'oasis7', 'lib', 'required-full-fast-0'),
        ('empty', 'oasis7', 'test', 'required'),
    ]:
        binaries[name] = dict(
            package=package, target=package, target_kind=[kind],
            variant=variant, ordinary=True, tests=[] if name == 'empty' else ['actual_behavior'],
            ignored_tests=[], path=name, cwd='.',
        )
    for owner, pattern in artifacts.DEFAULT_SNAPSHOT_REGRESSIONS:
        binaries[owner] = dict(
            package='oasis7', target='oasis7', target_kind=['lib'],
            variant=owner, ordinary=False, tests=[pattern + 'regression'],
            ignored_tests=[], path=owner, cwd='.',
        )
    return dict(scope='ordinary', execution_plan=selected, binaries=binaries)


def fake_receipt(suite, name, results, count, **changes):
    result = dict(
        suite=suite, test_name=name, expected_count=count, count_ok=True,
        passed=True, cleanup_result='clean', cancelled=False, timeout=False,
        exit_code=0, leaked_processes=False,
    ) | changes
    results.parent.mkdir(parents=True, exist_ok=True)
    with results.open('a') as stream:
        stream.write(json.dumps(result) + '\n')
    return result


class UniversalDeliveryLayout(unittest.TestCase):
    """Exercise physical delivery without compiling the process fixtures."""

    def setUp(self):
        # These delivery inventories do not model either product snapshot harness.
        scoped = patch.object(artifacts, 'snapshot_regressions', return_value=())
        scoped.start()
        self.addCleanup(scoped.stop)

    def test_delivery_fixture_is_independent_of_the_product_snapshot_owner(self):
        config = copy.deepcopy(artifacts._load_scope_config())
        config['snapshot_regression_owners']['viewer-snapshot-tests'] = 'oasis7_chain_runtime'
        with patch.object(artifacts, '_load_scope_config', return_value=config):
            self.test_universal_delivery_shares_all_capability_libraries_with_exact_case_coverage()

    def fixture(self):
        packages = ('oasis7_chain_runtime', 'oasis7_runtime')
        plan = fast_execution_selection(packages=packages) | dict(
            ordinary_artifact_partition_version=2,
            ordinary_artifact_delivery_version=2,
            ordinary_universal_sharding_version=1,
            ordinary_partitions=['controls', 'native-0', 'native-1', 'native-2', 'native-3'],
            ordinary_harness_costs=targeted_artifact_costs([
                dict(package=package, target_kind='lib', target_name=package,
                     variant='required', mode='batch', selector='', elapsed_ms=500)
                for package in packages]),
        )
        binaries = {
            package: dict(
                package=package, target=package, target_kind=['lib'], variant='required',
                ordinary=True, test=True, tests=[f'case_{index}' for index in range(16)],
                ignored_tests=['ignored'], path=f'bin/{package}', sha256='a' * 64,
                libraries=[], cwd='.',
            ) for package in packages
        }
        binaries['viewer'] = dict(
            package='oasis7_viewer_runtime', target='oasis7_viewer_live', target_kind=['bin'],
            variant='required', ordinary=False, test=False, tests=[], ignored_tests=[],
            path='bin/viewer', sha256='b' * 64, libraries=[], cwd='.',
        )
        return plan, dict(
            scope='ordinary', execution_plan=plan, selection={'suite': 'ordinary'},
            ordinary_partition=None, binaries=binaries, libraries={},
            included_binaries=sorted(binaries),
        )

    def test_universal_delivery_shares_all_capability_libraries_with_exact_case_coverage(self):
        plan, manifest = self.fixture()
        layout, files = artifacts.ordinary_delivery_layout(manifest, plan)
        self.assertEqual(layout['common'], ['oasis7_chain_runtime', 'oasis7_runtime', 'viewer'])
        self.assertEqual(set(files['common']),
                         {'bin/oasis7_chain_runtime', 'bin/oasis7_runtime', 'bin/viewer'})
        cases = []
        for owner in plan['ordinary_partitions'][1:]:
            self.assertEqual(layout[owner], [])
            selected = targeted_artifact_coverage(
                manifest, artifacts.ordinary_artifact_entries(manifest, plan, owner))
            self.assertEqual(len(selected), 8)
            self.assertEqual({binary for binary, _ in selected},
                             {'oasis7_chain_runtime', 'oasis7_runtime'})
            cases.extend(selected)
        expected = {(package, f'case_{index}')
                    for package in ('oasis7_chain_runtime', 'oasis7_runtime')
                    for index in range(16)}
        self.assertEqual(set(cases), expected)
        self.assertEqual(len(cases), len(expected))

    def test_universal_delivery_rejects_shared_foreign_target_and_variant(self):
        for changes in ({'target_kind': ['test']}, {'variant': 'required-other'}):
            with self.subTest(changes=changes):
                plan, manifest = self.fixture()
                foreign = dict(manifest['binaries']['oasis7_runtime'],
                               target='foreign', path='bin/foreign') | changes
                manifest['binaries']['foreign'] = foreign
                manifest['included_binaries'] = sorted(manifest['binaries'])
                assignments = {owner: artifacts.ordinary_artifact_entries(manifest, plan, owner)
                               for owner in plan['ordinary_partitions'][1:]}
                # Forge disjoint, complete case ownership of a target that the
                # universal capability did not authorize for shared delivery.
                for index, (owner, entries) in enumerate(assignments.items()):
                    names = {f'case_{case}' for case in range(index * 4, index * 4 + 4)}
                    assignments[owner] = [entry for entry in entries if entry['binary'] != 'foreign']
                    assignments[owner].append(dict(
                        binary='foreign', batch=True, count=4,
                        skip_exact=sorted(set(foreign['tests']) - names)))
                with patch.object(artifacts, 'ordinary_artifact_entries',
                                  side_effect=lambda _m, _p, owner: assignments[owner]), \
                     self.assertRaisesRegex(ValueError, 'authorized complete batch targets'):
                    artifacts.ordinary_delivery_layout(manifest, plan)

    def test_universal_delivery_rejects_missing_owners_duplicate_and_missing_cases(self):
        for failure in ('owner', 'duplicate', 'missing'):
            with self.subTest(failure=failure):
                plan, manifest = self.fixture()
                assignments = {owner: artifacts.ordinary_artifact_entries(manifest, plan, owner)
                               for owner in plan['ordinary_partitions'][1:]}
                entries = assignments['native-0']
                if failure == 'owner':
                    assignments['native-0'] = [entry for entry in entries
                                               if entry['binary'] != 'oasis7_runtime']
                elif failure == 'duplicate':
                    entries.append(dict(entries[0]))
                else:
                    entries.pop(0)  # Another subbatch still owns this same binary.
                message = ('authorized complete batch targets' if failure == 'owner' else
                           'duplicate case owners' if failure == 'duplicate' else
                           'complete case inventory')
                with patch.object(artifacts, 'ordinary_artifact_entries',
                                  side_effect=lambda _m, _p, owner: assignments[owner]), \
                     self.assertRaisesRegex(ValueError, message):
                    artifacts.ordinary_delivery_layout(manifest, plan)

    def test_nonuniversal_delivery_keeps_the_single_runtime_shared_boundary(self):
        plan, manifest = self.fixture()
        del plan['ordinary_universal_sharding_version']
        layout, _ = artifacts.ordinary_delivery_layout(manifest, plan)
        self.assertEqual(layout['common'], ['oasis7_chain_runtime', 'viewer'])
        self.assertEqual(sum('oasis7_runtime' in names for owner, names in layout.items()
                             if owner != 'common'), 1)
        assignments = {owner: artifacts.ordinary_artifact_entries(manifest, plan, owner)
                       for owner in plan['ordinary_partitions'][1:]}
        for index, (owner, entries) in enumerate(assignments.items()):
            names = {f'case_{case}' for case in range(index * 4, index * 4 + 4)}
            assignments[owner] = [entry for entry in entries if entry['binary'] != 'oasis7_runtime']
            assignments[owner].append(dict(
                binary='oasis7_runtime', batch=True, count=4,
                skip_exact=sorted(set(manifest['binaries']['oasis7_runtime']['tests']) - names)))
        with patch.object(artifacts, 'ordinary_artifact_entries',
                          side_effect=lambda _m, _p, owner: assignments[owner]), \
             self.assertRaisesRegex(ValueError, 'only the complete required runtime'):
            artifacts.ordinary_delivery_layout(manifest, plan)


class TargetedArtifactProcess(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temporary = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.temporary.cleanup)
        cls.root = Path(cls.temporary.name).resolve()
        (cls.root / 'Cargo.toml').write_text('[workspace]\nmembers=["runtime","viewer","risk","core"]\nresolver="2"\n')
        (cls.root / '.gitignore').write_text('target/\nbundle/\nconsumer/\n*.tar.gz\n')
        runtime, viewer, risk, core = (cls.root / name for name in ('runtime', 'viewer', 'risk', 'core'))
        for member in (runtime, viewer, risk, core):
            (member / 'src').mkdir(parents=True)
        (runtime / 'Cargo.toml').write_text(
            '[package]\nname="oasis7_chain_runtime"\nversion="0.1.0"\nedition="2021"\n'
            '[features]\ndefault=["wasmtime","node-libp2p"]\nwasmtime=[]\nnode-libp2p=[]\n'
            'test_tier_required=[]\n')
        source = r'''
#[cfg(not(all(feature="wasmtime", feature="node-libp2p", feature="test_tier_required")))]
compile_error!("the original runtime feature combination is required");
pub fn mark(name: &str) {
    let path = std::path::PathBuf::from(std::env::var("FIXTURE_RECORDS").unwrap()).join(name);
    std::fs::OpenOptions::new().create_new(true).write(true).open(path).unwrap();
}
#[test] fn case() { mark("case"); }
#[test] fn case_suffix() { mark("case_suffix"); }
#[test] fn prefix_case() { mark("prefix_case"); }
#[test] fn exclusive_first() { mark("exclusive_first"); }
#[test] fn exclusive_second() { mark("exclusive_second"); }
#[test] fn parent() {
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "ignored_child", "--ignored"])
        .env("FIXTURE_CHILD", "1").output().unwrap();
    assert!(result.status.success(), "{:?}", result);
    mark("parent");
}
#[test] #[ignore] fn ignored_child() {
    assert_eq!(std::env::var("FIXTURE_CHILD").unwrap(), "1");
    mark("child-called");
}
#[test] fn fault() {
    let mode = std::env::var("FIXTURE_MODE").unwrap_or_default();
    if mode == "panic" { panic!("real shard failure"); }
    if mode == "timeout" || mode == "cancel" {
        mark("fault-started");
        std::thread::sleep(std::time::Duration::from_secs(30));
    }
    if mode == "leak" {
        let child = std::process::Command::new(std::env::var("FIXTURE_PYTHON").unwrap())
            .args(["-c", "import time; time.sleep(30)"])
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null()).spawn().unwrap();
        std::fs::write(std::path::PathBuf::from(std::env::var("FIXTURE_RECORDS").unwrap())
            .join("leaked-pid"), child.id().to_string()).unwrap();
        std::mem::forget(child);
    }
    mark("fault");
}
'''
        source += ''.join(f'#[test] fn generated_{index}() {{ mark("generated_{index}"); }}\n'
                          for index in range(12))
        source += ''.join(f'#[test] fn {name}() {{ mark("{name}"); }}\n'
                          for name in FULL_SYNC_CASES)
        (runtime / 'src/lib.rs').write_text(source)
        (runtime / 'src/main.rs').write_text('fn main() {}\n')
        (runtime / 'tests').mkdir()
        (runtime / 'tests/process.rs').write_text(
            '#[test] fn complete_integration() {\n'
            ' assert!(std::process::Command::new(env!("CARGO_BIN_EXE_oasis7_chain_runtime")).status().unwrap().success());\n'
            ' assert!(std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).unwrap().contains("oasis7_chain_runtime"));\n'
            ' oasis7_chain_runtime::mark("complete_integration");\n}\n'
            '#[test] fn new_integration_case() { oasis7_chain_runtime::mark("new_integration_case"); }\n')
        (risk / 'Cargo.toml').write_text(
            '[package]\nname="oasis7_viewer_codec"\nversion="0.1.0"\nedition="2021"\n'
            '[features]\ntest_tier_required=[]\ntest_tier_full=["test_tier_required"]\n'
            '[[test]]\nname="full_scales"\npath="tests/full_scales.rs"\nrequired-features=["test_tier_full"]\n')
        (risk / 'src/lib.rs').write_text(
            'pub fn mark(name: &str) {\n'
            ' let path = std::path::PathBuf::from(std::env::var("FIXTURE_RECORDS").unwrap()).join(name);\n'
            ' std::fs::OpenOptions::new().create_new(true).write(true).open(path).unwrap();\n}\n'
            '#[test] fn risk_required() { assert!(cfg!(feature="test_tier_required")); mark("risk_required"); }\n'
            '#[cfg(feature="test_tier_full")] #[test] fn newly_added_full_case() {\n'
            ' assert_ne!(std::env::var("FIXTURE_MODE").unwrap_or_default(), "policy-panic");\n'
            ' mark("newly_added_full_case");\n}\n')
        (risk / 'tests').mkdir()
        (risk / 'tests/full_scales.rs').write_text(
            '#[cfg(not(feature="test_tier_full"))] compile_error!("full risk tier is required");\n' +
            ''.join(f'#[test] fn full_scale_{index}() {{ oasis7_viewer_codec::mark("full_scale_{index}"); }}\n'
                    for index in range(5)))
        (viewer / 'Cargo.toml').write_text(
            '[package]\nname="oasis7_viewer_runtime"\nversion="0.1.0"\nedition="2021"\n'
            '[features]\ntest_tier_required=[]\n[[bin]]\nname="oasis7_viewer_live"\npath="src/main.rs"\n')
        (viewer / 'src/main.rs').write_text('fn main() {}\n')
        (core / 'Cargo.toml').write_text(
            '[package]\nname="oasis7"\nversion="0.1.0"\nedition="2021"\n'
            '[features]\ntest_tier_required=[]\n')
        marker = (
            'pub fn mark(name: &str) {\n'
            ' let path = std::path::PathBuf::from(std::env::var("FIXTURE_RECORDS").unwrap()).join(name);\n'
            ' std::fs::OpenOptions::new().create_new(true).write(true).open(path).unwrap();\n}\n')
        (core / 'src/lib.rs').write_text(marker +
            '#[test] fn ordinary_core() { mark("ordinary_core"); }\n'
            '#[test] fn snapshot_player_gameplay_execution_state_backfills_from_legacy_fields() {\n'
            ' mark(if cfg!(feature="test_tier_required") { "core_snapshot_required" } else { "core_snapshot_default" });\n}\n')
        (viewer / 'src/lib.rs').write_text(marker +
            '#[test] fn ordinary_viewer() { mark("ordinary_viewer"); }\n'
            '#[cfg(test)] mod snapshot_progress {\n'
            ' #[test] fn restored() { super::mark(if cfg!(feature="test_tier_required")\n'
            ' { "viewer_snapshot_required" } else { "viewer_snapshot_default" }); }\n}\n')
        cls.config = cls.root / 'scripts/ci-formal-process-suites.json'
        cls.config.parent.mkdir()
        cls.config.write_text('{}')
        subprocess.run(['cargo', 'generate-lockfile', '--offline'], cwd=cls.root, check=True,
                       stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        for command in (['git', 'init', '-q'], ['git', 'add', '.'],
                        ['git', '-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid',
                         'commit', '-qm', 'fixture']):
            subprocess.run(command, cwd=cls.root, check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        cls.sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=cls.root, text=True).strip()
        cls.selected = targeted_artifact_selection() | dict(
            source_sha=cls.sha, tested_sha=cls.sha, policy_sha=cls.sha,
            architecture=dict(source=cls.sha, tested=cls.sha),
            ordinary_harness_costs=targeted_artifact_costs([
                dict(package='oasis7_chain_runtime', target_kind='test', target_name='process',
                     variant='required', mode='batch', selector='', elapsed_ms=5000)]))
        cls.image = os.environ.get('ORDINARY_BUILD_IMAGE',
                                   'ghcr.io/nil-studio/oasis7/ci-rust-build@sha256:' + 'a' * 64)
        cls.bundle, cls.consumer = cls.root / 'bundle', cls.root / 'consumer'
        # This real four-package Cargo graph owns its Viewer in a separate crate.
        cls.scope = copy.deepcopy(artifacts._load_scope_config())
        cls.scope['snapshot_regression_owners']['viewer-snapshot-tests'] = 'oasis7_viewer_runtime'
        cls.scope['artifact_build_contracts']['viewer_binary']['package'] = 'oasis7_viewer_runtime'
        cls.scope['targeted_policy_required_packages']['viewer_runtime_package'] = 'oasis7_viewer_runtime'
        with patch.object(artifacts, 'ROOT', cls.root), patch.object(artifacts, 'CONFIG', cls.config), \
             patch.dict(os.environ, SOURCE_SHA=cls.sha), \
             patch.object(artifacts, '_load_scope_config', return_value=cls.scope):
            with patch.dict(os.environ, ORDINARY_BUILD_IMAGE=cls.image):
                artifacts.build(cls.bundle, 'ordinary', plan=cls.selected)
            archive = cls.root / 'ordinary.tar.gz'
            artifacts.pack(cls.bundle, archive, suite='ordinary', plan=cls.selected)
        cls.consumer.mkdir()
        with tarfile.open(archive) as compressed:
            compressed.extractall(cls.consumer, filter='data')
        cls.manifest = json.loads((cls.consumer / 'manifest.json').read_text())

    def context(self, records, **environment):
        stack = ExitStack()
        stack.enter_context(patch.object(artifacts, 'ROOT', self.root))
        stack.enter_context(patch.object(artifacts, '_load_scope_config', return_value=self.scope))
        stack.enter_context(patch.object(artifacts, 'CONFIG', self.config))
        stack.enter_context(patch.object(artifacts, 'ORDINARY_EXCLUSIVE_RUNTIME_CASES',
                                        frozenset(('exclusive_first', 'exclusive_second'))))
        stack.enter_context(patch.dict(os.environ, SOURCE_SHA=self.sha, FIXTURE_RECORDS=str(records),
                                        FIXTURE_PYTHON=sys.executable, **environment))
        return stack

    def test_real_build_pack_load_and_four_owners_equal_the_original_complete_execution(self):
        self.assertEqual(json.loads((self.bundle / 'manifest.json').read_text())['image'], self.image)
        self.assertEqual(json.loads((self.consumer / 'manifest.json').read_text())['image'], self.image)
        self.assertNotIn('ORDINARY_BUILD_IMAGE', os.environ)
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            baseline, partitioned = root / 'baseline', root / 'partitioned'
            baseline.mkdir()
            partitioned.mkdir()
            with self.context(baseline):
                artifacts.execute(self.consumer, 'ordinary', root / 'baseline.jsonl', plan=self.selected)
            tools = root / 'tools'
            tools.mkdir()
            calls = root / 'unexpected-compiler'
            for name in ('cargo', 'rustc', 'rustup'):
                executable = tools / name
                executable.write_text('#!' + sys.executable + '\nfrom pathlib import Path\n'
                                      f'Path({str(calls)!r}).write_text("unexpected compiler")\nraise SystemExit(91)\n')
                executable.chmod(0o755)
            with self.context(partitioned, PATH=str(tools) + os.pathsep + os.environ['PATH']):
                with ThreadPoolExecutor(max_workers=4) as pool:
                    futures = [pool.submit(artifacts.execute, self.consumer, 'ordinary',
                               root / (owner + '.jsonl'), plan=self.selected, ordinary_partition=owner)
                               for owner in self.selected['ordinary_partitions'][1:]]
                    for future in futures:
                        future.result()
            self.assertFalse(calls.exists(), 'compiled consumers cannot require Cargo, rustc or rustup')
            self.assertEqual(sorted(path.name for path in baseline.iterdir()),
                             sorted(path.name for path in partitioned.iterdir()))
            self.assertTrue((partitioned / 'child-called').is_file())
            self.assertTrue(all((partitioned / name).is_file()
                                for name in FULL_SYNC_CASES))
            baseline_records = [json.loads(line) for line in (root / 'baseline.jsonl').read_text().splitlines()]
            records = [json.loads(line) for owner in self.selected['ordinary_partitions'][1:]
                       for line in (root / (owner + '.jsonl')).read_text().splitlines()]
            self.assertEqual(sum(record['expected_count'] for record in records),
                             sum(record['expected_count'] for record in baseline_records))
            self.assertTrue(all(record['passed'] and record['count_ok'] for record in records))

    def test_ordinary_runner_image_identity_remains_exact(self):
        manifest = json.loads((self.consumer / 'manifest.json').read_text())
        with tempfile.TemporaryDirectory() as temporary, self.context(Path(temporary)), \
             patch.dict(os.environ, ImageOS='ubuntu24'):
            generic = dict(manifest, runner_image='linux')
            with self.assertRaisesRegex(ValueError, 'artifact identity mismatch: runner_image'):
                artifacts.validate_artifact_manifest(generic, suite='ordinary', plan=self.selected)
            verified = dict(manifest, runner_image='ubuntu24')
            self.assertEqual(artifacts.validate_artifact_manifest(verified, suite='ordinary', plan=self.selected),
                             set(manifest['included_binaries']))

    def test_real_ordinary_artifact_still_rejects_another_consumer_checkout(self):
        manifest = json.loads((self.bundle / 'manifest.json').read_text())
        with tempfile.TemporaryDirectory() as temporary, self.context(Path(temporary)):
            with patch.object(artifacts, 'ROOT', self.root / 'different-consumer'), \
                 patch.object(artifacts, 'output', return_value=self.sha), \
                 self.assertRaisesRegex(ValueError, 'artifact identity mismatch: checkout'):
                artifacts.validate_artifact_manifest(manifest, suite='ordinary', plan=self.selected)

    def test_real_v1_delivery_preserves_behavior_and_restores_cargo_binary_paths_without_compiling(self):
        selected = self.selected | dict(scope='full', ordinary_artifact_partition_version=1,
            ordinary_artifact_delivery_version=1, ordinary_partitions=list(artifacts.ORDINARY_ARTIFACT_PARTITIONS))
        selected.pop('ordinary_harness_costs')
        self.assert_delivery_roundtrip(selected)

    def test_real_targeted_policy_delivery_keeps_full_cases_risks_and_both_default_snapshots(self):
        for profile in ('pr-fast', 'main-fast'):
            selected = self.selected | dict(execution_profile=profile, test_policy_changed=True,
                ordinary_artifact_partition_version=1, ordinary_artifact_delivery_version=1,
                ordinary_partitions=list(artifacts.ORDINARY_ARTIFACT_PARTITIONS),
                oasis7_required_packages=['oasis7', 'oasis7_chain_runtime', 'oasis7_viewer_codec', 'oasis7_viewer_runtime'],
                oasis7_required_wasm_packages=['oasis7_viewer_codec', 'oasis7_viewer_runtime'],
                risk_test_inventory_version=1,
                ordinary_risk_targets=[dict(package='oasis7_viewer_codec', target_kind='test',
                    target_name='full_scales', default_features=True, features=['test_tier_full'],
                    cases=[f'full_scale_{index}' for index in range(5)])])
            selected.pop('ordinary_harness_costs')
            with self.subTest(profile=profile):
                self.assert_delivery_roundtrip(selected)

    def test_real_full_fast_v2_delivery_preserves_full_risks_exact_deferrals_and_failures(self):
        for profile in ('pr-fast', 'main-fast'):
            selected = self.selected | dict(scope='full', execution_profile=profile,
                ordinary_artifact_delivery_version=2, risk_test_inventory_version=1,
                oasis7_required_packages=['oasis7_chain_runtime', 'oasis7_viewer_codec'],
                ordinary_risk_targets=[dict(package='oasis7_viewer_codec', target_kind='test',
                    target_name='full_scales', default_features=True, features=['test_tier_full'],
                    cases=[f'full_scale_{index}' for index in range(5)])],
                formal_full_profiles_only_version=1, formal_shards=[],
                formal_deferred_ordinary_cases={'runtime-tests': ['case']})
            with self.subTest(profile=profile):
                self.assert_delivery_roundtrip(selected)

    def assert_delivery_roundtrip(self, selected):
        owners = selected['ordinary_partitions'][1:]
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            baseline, records = root / 'baseline', root / 'records'
            baseline.mkdir()
            records.mkdir()
            with self.context(baseline) as context:
                if selected['scope'] in ('full', 'explicit-full'):
                    context.enter_context(patch.object(artifacts, 'required_packages',
                                                      return_value=selected['oasis7_required_packages']))
                bundle, archives = root / 'bundle', root / 'archives'
                artifacts.build(bundle, 'ordinary', plan=selected)
                artifacts.pack_ordinary_delivery(bundle, archives, selected)
                artifacts.execute(bundle, 'ordinary', root / 'baseline.jsonl', plan=selected)
                manifest = json.loads((bundle / 'manifest.json').read_bytes())
                helpers = [Path(entry['original_executable']) for entry in manifest['binaries'].values()
                           if not entry['test']]
                tools = root / 'tools'
                tools.mkdir()
                compiler_called = root / 'unexpected-compiler'
                for name in ('cargo', 'rustc', 'rustup'):
                    executable = tools / name
                    executable.write_text('#!' + sys.executable + '\nfrom pathlib import Path\n'
                        f'Path({str(compiler_called)!r}).touch()\nraise SystemExit(91)\n')
                    executable.chmod(0o755)
                with patch.dict(os.environ, FIXTURE_RECORDS=str(records), PATH=str(tools) + os.pathsep + os.environ['PATH']):
                    restored_across_owners = set()
                    parent = None
                    for owner in owners:
                        for helper in helpers:
                            helper.unlink(missing_ok=True)
                        destination = root / owner
                        artifacts.unpack_ordinary_delivery(archives / 'common.tar.gz', archives / (owner + '.tar.gz'),
                                                           destination, selected, owner)
                        parent, _ = artifacts.load(destination, 'ordinary', plan=selected, ordinary_artifact_partition=owner)
                        layout, _ = artifacts.ordinary_delivery_layout(parent, selected)
                        expected_helpers = {
                            Path(parent['binaries'][name]['original_executable'])
                            for name in (set(layout['common']) | set(layout[owner]))
                            if not parent['binaries'][name]['test']
                        }
                        self.assertEqual({helper for helper in helpers if helper.is_file()}, expected_helpers)
                        restored_across_owners.update(expected_helpers)
                        entries = artifacts.ordinary_artifact_entries(parent, selected, owner)
                        if selected.get('test_policy_changed') is True:
                            self.assertTrue(entries, 'each admitted policy partition must actually execute')
                        if selected['ordinary_artifact_partition_version'] == 2:
                            self.assertTrue(entries)
                        elif entries:
                            artifacts.execute(destination, 'ordinary', root / (owner + '.jsonl'),
                                              plan=selected, ordinary_partition=owner)
                    included_helpers = {
                        Path(parent['binaries'][name]['original_executable'])
                        for name in parent['included_binaries']
                        if not parent['binaries'][name]['test']
                    }
                    self.assertEqual(restored_across_owners, included_helpers)
                    if selected['ordinary_artifact_partition_version'] == 2:
                        with ThreadPoolExecutor(max_workers=4) as pool:
                            futures = [pool.submit(artifacts.execute, root / owner, 'ordinary',
                                       root / (owner + '.jsonl'), plan=selected, ordinary_partition=owner)
                                       for owner in owners]
                            for future in futures:
                                future.result()
                        if selected.get('formal_deferred_ordinary_cases'):
                            self.assertFalse((records / 'case').exists())
                        self.assertTrue(all((records / name).is_file() for name in
                            ('case_suffix', 'prefix_case', 'exclusive_first', 'exclusive_second', 'child-called',
                             *(f'full_scale_{index}' for index in range(5)))))
                        if selected.get('test_policy_changed') is True:
                            self.assertTrue((records / 'newly_added_full_case').is_file())
                        else:
                            risk = [entry for entry in manifest['binaries'].values()
                                    if entry.get('variant', '').startswith('required-risk-')]
                            self.assertEqual(len(risk), 1)
                            self.assertEqual(risk[0]['requested_features'], ['test_tier_full'])
                            self.assertEqual(len(risk[0]['tests']), 5)
                            self.assertNotIn('test_tier_full', manifest['binaries']['runtime-tests']['features'])
                        self.assertTrue((records / 'risk_required').is_file())
                        if selected['execution_profile'] == 'pr-fast':
                            self.assert_failed_owners({owner: root / owner for owner in owners}, selected, manifest)
                    else:
                        if selected.get('test_policy_changed') is True:
                            self.assertTrue(all((records / name).is_file() for name in (
                                'ordinary_core', 'ordinary_viewer', 'core_snapshot_required',
                                'viewer_snapshot_required', 'viewer_snapshot_default', 'newly_added_full_case',
                                *(f'full_scale_{index}' for index in range(5)))))
                            risk = [entry for entry in manifest['binaries'].values()
                                    if entry.get('package') == 'oasis7_viewer_codec' and entry.get('target') == 'full_scales']
                            self.assertEqual(len(risk), 1)
                            self.assertEqual(risk[0]['variant'], 'required')
                            self.assertIn('test_tier_full', risk[0]['features'])
                            self.assertFalse(any(entry.get('variant', '').startswith('required-risk-')
                                                 for entry in manifest['binaries'].values()))
                            full_failure = root / 'full-failure'
                            full_failure.mkdir()
                            with patch.dict(os.environ, FIXTURE_MODE='policy-panic', FIXTURE_RECORDS=str(full_failure)), \
                                 self.assertRaises(RuntimeError):
                                artifacts.execute(root / 'component-libs', 'ordinary', root / 'full-failure.jsonl',
                                                  plan=selected, ordinary_partition='component-libs')
                            failures = [json.loads(line) for line in (root / 'full-failure.jsonl').read_text().splitlines()]
                            self.assertTrue(any(not row['passed'] for row in failures))
                        fault_records = root / 'fault'
                        fault_records.mkdir()
                        with patch.dict(os.environ, FIXTURE_MODE='panic', FIXTURE_RECORDS=str(fault_records)), self.assertRaises(RuntimeError):
                            artifacts.execute(root / 'runtime', 'ordinary', root / 'failure.jsonl',
                                              plan=selected, ordinary_partition='runtime')
                self.assertFalse(compiler_called.exists())
                self.assertEqual(sorted(path.name for path in baseline.iterdir()), sorted(path.name for path in records.iterdir()))
                expected = [json.loads(line) for line in (root / 'baseline.jsonl').read_text().splitlines()]
                actual = [json.loads(line) for owner in owners
                          if (root / (owner + '.jsonl')).exists()
                          for line in (root / (owner + '.jsonl')).read_text().splitlines()]
                self.assertEqual(sum(row['expected_count'] for row in actual), sum(row['expected_count'] for row in expected))
                self.assertTrue(all(row['passed'] and row['count_ok'] and row['cleanup_result'] == 'clean' for row in actual))

    def test_real_panic_partial_count_timeout_cancel_and_leaked_child_fail_the_owner(self):
        self.assert_failed_owners(self.consumer, self.selected, self.manifest)

    def assert_failed_owners(self, bundles, selected, manifest):
        for mode in ('panic', 'count', 'timeout', 'cancel', 'leak'):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                records = root / 'records'
                records.mkdir()
                receipts = root / 'receipts.jsonl'
                with self.context(records, FIXTURE_MODE=mode):
                    owner = next(owner for owner in selected['ordinary_partitions'][1:] if
                        ('runtime-tests', 'fault') in targeted_artifact_coverage(manifest,
                         artifacts.ordinary_artifact_entries(manifest, selected, owner)))
                    def invoke(command, cwd, env, suite, name, results, expected_count=None, **kwargs):
                        is_fault_batch = name.startswith('runtime-tests') and not any(
                            command[index:index + 2] == ['--skip', 'fault']
                            for index in range(len(command) - 1))
                        if mode == 'count' and is_fault_batch:
                            command = command + ['--skip', 'fault']
                        stop, waiter = threading.Event(), None
                        if mode == 'cancel' and is_fault_batch:
                            def cancel_after_start():
                                deadline = time.monotonic() + 5
                                while not (records / 'fault-started').exists() and time.monotonic() < deadline:
                                    time.sleep(0.01)
                                stop.set()
                            waiter = threading.Thread(target=cancel_after_start)
                            waiter.start()
                        try:
                            return run(command, cwd, env, suite, name, results, expected_count=expected_count,
                                       timeout_seconds=0.3 if mode == 'timeout' and is_fault_batch else 6,
                                       cancellation_event=stop)
                        finally:
                            if waiter:
                                waiter.join(timeout=6)
                    with patch('ci_process_runner.run', side_effect=invoke):
                        with self.assertRaises(RuntimeError):
                            artifacts.execute(bundles[owner] if isinstance(bundles, dict) else bundles,
                                              'ordinary', receipts, plan=selected, ordinary_partition=owner)
                failed = next(record for record in map(json.loads, receipts.read_text().splitlines())
                              if record['test_name'].startswith('runtime-tests') and not record['passed'])
                self.assertFalse(failed['passed'])
                if mode == 'panic':
                    self.assertNotEqual(failed['exit_code'], 0)
                elif mode == 'count':
                    self.assertEqual(failed['exit_code'], 0)
                    self.assertFalse(failed['count_ok'])
                else:
                    self.assertTrue(failed[{'timeout': 'timeout', 'cancel': 'cancelled',
                                            'leak': 'leaked_processes'}[mode]])
                    self.assertEqual(failed['cleanup_result'], 'clean')

    def test_actual_downloaded_inventory_and_source_tested_policy_identity_remain_required(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            with self.context(root):
                for field in ('source_sha', 'tested_sha', 'policy_sha'):
                    with self.subTest(field=field), self.assertRaisesRegex(ValueError, 'identity|execution plan'):
                        artifacts.load(self.consumer, 'ordinary', plan=self.selected | {field: 'f' * 40})
                damaged = root / 'damaged'
                shutil.copytree(self.consumer, damaged)
                manifest = copy.deepcopy(self.manifest)
                manifest['binaries']['runtime-tests']['tests'].remove('case_suffix')
                (damaged / 'manifest.json').write_text(json.dumps(manifest))
                with self.assertRaisesRegex(ValueError, 'downloaded test inventory'):
                    artifacts.execute(damaged, 'ordinary', root / 'never-created', plan=self.selected,
                                      ordinary_partition='native-0')
                self.assertFalse((root / 'never-created').exists())

    def test_native_artifact_partition_runs_complete_harnesses_with_bounded_concurrency(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            with self.context(root):
                entered = threading.Barrier(2)
                lock = threading.Lock()
                calls, active = [], [0, 0]

                def invoke(command, cwd, env, suite, name, results, expected_count=None, **kwargs):
                    with lock:
                        active[0] += 1
                        active[1] = max(active)
                        calls.append((name, env.get('RUST_TEST_THREADS')))
                    try:
                        if active[1] <= 2 and len(calls) <= 2:
                            entered.wait(timeout=2)
                        return fake_receipt(suite, name, results, expected_count)
                    finally:
                        with lock:
                            active[0] -= 1

                receipts = root / 'results.jsonl'
                with patch.object(artifacts, 'native_cpu_budget', return_value=4), \
                        patch('ci_process_runner.run', side_effect=invoke):
                    artifacts.execute(self.consumer, 'ordinary', receipts, plan=self.selected,
                                      ordinary_partition='native-0')
                records = [json.loads(line) for line in receipts.read_text().splitlines()]
                self.assertEqual(active[1], 2)
                self.assertTrue(all(threads == '2' for _, threads in calls))
                self.assertEqual(len(records), len(calls))
                self.assertTrue(all(record['passed'] for record in records))

    def test_v1_component_libs_partition_runs_largest_first_with_bounded_concurrency(self):
        selected = complete_artifact_selection()
        manifest = complete_artifact_manifest(selected)
        manifest['binaries'].update({
            'alpha-small-lib': dict(
                package='oasis7_cas', target='oasis7_cas', target_kind=['lib'],
                variant='required', ordinary=True, path='alpha-small-lib', cwd='.',
                tests=['s_0'], ignored_tests=[],
            ),
            'omega-large-lib': dict(
                package='oasis7_world_state', target='oasis7_world_state', target_kind=['lib'],
                variant='required', ordinary=True, path='omega-large-lib', cwd='.',
                tests=[f'w_{index}' for index in range(20)], ignored_tests=[],
            ),
            'zeta-medium-lib': dict(
                package='oasis7_runtime', target='oasis7_runtime', target_kind=['lib'],
                variant='required', ordinary=True, path='zeta-medium-lib', cwd='.',
                tests=[f'r_{index}' for index in range(15)], ignored_tests=[],
            ),
        })
        entered = threading.Barrier(2)
        lock = threading.Lock()
        calls, active = [], [0, 0]

        def invoke(command, cwd, env, suite, name, results, expected_count=None, **kwargs):
            with lock:
                active[0] += 1
                active[1] = max(active)
                calls.append((name, expected_count, env.get('RUST_TEST_THREADS')))
            try:
                if len(calls) <= 2:
                    entered.wait(timeout=2)
                return fake_receipt(suite, name, results, expected_count)
            finally:
                with lock:
                    active[0] -= 1

        with tempfile.TemporaryDirectory() as temporary, \
                patch.object(artifacts, 'load', return_value=(manifest, {})), \
                patch.object(artifacts, 'native_cpu_budget', return_value=4), \
                patch('ci_process_runner.run', side_effect=invoke):
            receipts = Path(temporary) / 'results.jsonl'
            artifacts.execute(Path(temporary), 'ordinary', receipts, plan=selected,
                              ordinary_partition='component-libs')
            records = [json.loads(line) for line in receipts.read_text().splitlines()]
        self.assertEqual(active[1], 2)
        self.assertEqual({name for name, _, _ in calls[:2]}, {'omega-large-lib', 'zeta-medium-lib'})
        self.assertTrue(all(threads == '2' for _, _, threads in calls))
        self.assertEqual(len(records), len(calls))

    def test_universal_sharding_subbatches_runtime_tests_across_both_workers_and_covers_policy_changes(self):
        universal_selected = self.selected | dict(
            ordinary_artifact_delivery_version=2,
            ordinary_universal_sharding_version=1,
            ordinary_harness_costs=targeted_artifact_costs([
                dict(package='oasis7_chain_runtime', target_kind='test', target_name='process',
                     variant='required', mode='batch', selector='', elapsed_ms=500)]),
        )
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            with self.context(root):
                entries = artifacts.ordinary_artifact_entries(
                    self.manifest | {'execution_plan': universal_selected},
                    universal_selected,
                    'native-0',
                )
                subbatches = [entry for entry in entries if entry.get('batch') and entry['binary'] == 'runtime-tests']
                self.assertEqual(len(subbatches), 2)
                self.assertEqual([entry['batch_label'] for entry in subbatches],
                                 ['runtime-tests[0/2]', 'runtime-tests[1/2]'])

                entered = threading.Barrier(2)
                lock = threading.Lock()
                calls, active = [], [0, 0]

                def invoke(command, cwd, env, suite, name, results, expected_count=None, **kwargs):
                    with lock:
                        active[0] += 1
                        active[1] = max(active)
                        calls.append((name, expected_count, env.get('RUST_TEST_THREADS')))
                    try:
                        if len(calls) <= 2:
                            entered.wait(timeout=2)
                        return fake_receipt(suite, name, results, expected_count)
                    finally:
                        with lock:
                            active[0] -= 1

                consumer_copy = root / 'consumer'
                shutil.copytree(self.consumer, consumer_copy)
                updated_manifest = copy.deepcopy(self.manifest)
                updated_manifest['execution_plan'] = universal_selected
                (consumer_copy / 'manifest.json').write_text(json.dumps(updated_manifest))
                layout, _ = artifacts.ordinary_delivery_layout(updated_manifest, universal_selected)
                raw = (consumer_copy / 'manifest.json').read_bytes()
                (consumer_copy / artifacts.ORDINARY_DELIVERY_RECEIPTS[0]).write_text(
                    json.dumps(artifacts.delivery_receipt(raw, 'common', layout['common'])))
                (consumer_copy / artifacts.ORDINARY_DELIVERY_RECEIPTS[1]).write_text(
                    json.dumps(artifacts.delivery_receipt(raw, 'native-0', layout['native-0'])))
                receipts = root / 'results.jsonl'
                with patch.object(artifacts, 'native_cpu_budget', return_value=4), \
                        patch('ci_process_runner.run', side_effect=invoke):
                    artifacts.execute(consumer_copy, 'ordinary', receipts, plan=universal_selected,
                                      ordinary_partition='native-0')
                self.assertEqual(active[1], 2)
                self.assertEqual([name for name, _, _ in calls[:2]],
                                 ['runtime-tests[0/2]', 'runtime-tests[1/2]'])
                self.assertEqual([threads for _, _, threads in calls[:2]], ['2', '2'])

        # Also verify end-to-end build/pack/unpack/execute delivery roundtrip for test_policy_changed=True on v2.
        policy_v2 = self.selected | dict(
            test_policy_changed=True,
            ordinary_artifact_partition_version=2,
            ordinary_artifact_delivery_version=2,
            ordinary_universal_sharding_version=1,
            oasis7_required_packages=['oasis7_chain_runtime', 'oasis7_viewer_codec'],
            oasis7_required_wasm_packages=['oasis7_viewer_codec'],
            risk_test_inventory_version=1,
            ordinary_risk_targets=[dict(
                package='oasis7_viewer_codec', target_kind='test', target_name='full_scales',
                default_features=True, features=['test_tier_full'],
                cases=[f'full_scale_{index}' for index in range(5)])],
        )
        self.assert_delivery_roundtrip(policy_v2)

    def test_universal_sharding_distributes_non_chain_runtime_multi_harness_and_fallback_sliced_packages(self):
        costs = targeted_artifact_costs([
            dict(package='oasis7_runtime', target_kind='test', target_name=f'suite_{index}',
                 variant='required', mode='batch', selector='', elapsed_ms=(index + 1) * 10000)
            for index in range(5)
        ])
        selected = fast_execution_selection(packages=('oasis7_runtime',)) | dict(
            ordinary_artifact_partition_version=2,
            ordinary_artifact_delivery_version=2,
            ordinary_universal_sharding_version=1,
            ordinary_partitions=['controls', 'native-0', 'native-1', 'native-2', 'native-3'],
            ordinary_harness_costs=costs,
        )
        binaries = {
            f'suite-{index}': dict(
                package='oasis7_runtime', target=f'suite_{index}', target_kind=['test'],
                variant='required', ordinary=True, test=True,
                tests=[f'case_{index}_{sub}' for sub in range(3)], ignored_tests=[],
                path=f'bin/suite-{index}', sha256='a' * 64, bytes=100, libraries=[], cwd='.',
            )
            for index in range(5)
        }
        manifest = dict(
            scope='ordinary', execution_plan=selected, selection={'suite': 'ordinary'},
            ordinary_partition=None, binaries=binaries, libraries={},
            included_binaries=sorted(binaries),
        )
        layout, _ = artifacts.ordinary_delivery_layout(manifest, selected)
        self.assertEqual(layout['common'], [])
        owners = ['native-0', 'native-1', 'native-2', 'native-3']
        self.assertTrue(all(layout[owner] for owner in owners))
        all_cases = [case for owner in owners
                     for case in targeted_artifact_coverage(
                         manifest, artifacts.ordinary_artifact_entries(manifest, selected, owner))]
        self.assertEqual(len(all_cases), 15)
        self.assertEqual(len(set(all_cases)), 15)

        # Fallback case-slicing when active binary count < shard count (e.g. 2 binaries across 4 shards).
        compact_binaries = {
            'runtime-lib': dict(
                package='oasis7_runtime', target='oasis7_runtime', target_kind=['lib'],
                variant='required', ordinary=True, test=True,
                tests=[f'unit_{index}' for index in range(10)], ignored_tests=[],
                path='bin/runtime-lib', sha256='b' * 64, bytes=200, libraries=[], cwd='.',
            ),
            'suite-0': binaries['suite-0'],
        }
        fallback_manifest = dict(
            manifest, binaries=compact_binaries, included_binaries=sorted(compact_binaries))
        fallback_layout, _ = artifacts.ordinary_delivery_layout(fallback_manifest, selected)
        self.assertEqual(fallback_layout['common'], ['runtime-lib'])
        fallback_cases = [case for owner in owners
                          for case in targeted_artifact_coverage(
                              fallback_manifest,
                              artifacts.ordinary_artifact_entries(fallback_manifest, selected, owner))]
        self.assertEqual(len(fallback_cases), 13)
        self.assertEqual(len(set(fallback_cases)), 13)

        # Reject single-harness packages (<4 costed harnesses) and invalid version values.
        with self.assertRaisesRegex(ValueError, 'universal sharding'):
            artifacts.ordinary_partitions(selected | {'oasis7_required_packages': ['oasis7_cas']})
        for bad in (0, 2, True, False, '1', None):
            with self.subTest(bad=bad), self.assertRaisesRegex(ValueError, 'universal sharding'):
                artifacts.ordinary_partitions(selected | {'ordinary_universal_sharding_version': bad})

    def test_environment_contract_places_full_runtime_and_ordinary_harnesses_on_separate_lanes(self):
        owners = ['native-0', 'native-1', 'native-2', 'native-3']
        packages = ['oasis7_runtime', 'oasis7_chain_runtime']
        costs = targeted_artifact_costs([
            dict(package='oasis7_runtime', target_kind='lib', target_name='oasis7_runtime',
                 variant='required-full', mode='batch', selector='', elapsed_ms=40000),
            *[dict(package='oasis7_chain_runtime', target_kind='test', target_name=f'ordinary_{i}',
                   variant='required', mode='batch', selector='', elapsed_ms=1000 + i)
              for i in range(4)],
        ])
        selected = fast_execution_selection(tuple(packages)) | dict(
            ordinary_artifact_partition_version=2, ordinary_artifact_delivery_version=2,
            ordinary_universal_sharding_version=1, ordinary_partitions=['controls', *owners],
            ordinary_harness_costs=costs,
            ordinary_execution_contract=dict(
                version=1, mode='artifact-v2', candidate_container_eligible=False,
                build_container_eligible=True, supports_universal_v2=True,
                logical_harness_aliases={}, artifact_partitions=['controls', *owners],
                partitions=['controls', *owners], required_wasm_packages=[],
                required_host_docker_wasm_fixtures=[], delegated_clippy=[], deferred_cases={},
                host_docker_partitions=owners[:2]),
            oasis7_required_wasm_packages=[])
        binaries = {
            'runtime-lib': dict(package='oasis7_runtime', target='oasis7_runtime',
                                target_kind=['lib'], variant='required', ordinary=True, test=True,
                                features=['test_tier_full'], tests=[f'full_{i}' for i in range(8)],
                                ignored_tests=[], path='bin/runtime-lib', sha256='a' * 64, bytes=100,
                                libraries=[], cwd='.'),
            **{f'ordinary-{i}': dict(package='oasis7_chain_runtime', target=f'ordinary_{i}',
                   target_kind=['test'], variant='required', ordinary=True, test=True,
                   features=[], tests=[f'case_{i}'], ignored_tests=[], path=f'bin/ordinary-{i}',
                   sha256='b' * 64, bytes=100, libraries=[], cwd='.') for i in range(4)},
        }
        rows = [dict(package=binary['package'], target_kind=binary['target_kind'][0],
                     target_name=binary['target'], variant=binary['variant'], features=binary['features'],
                     requires_host=name == 'runtime-lib') for name, binary in binaries.items()]
        selected['ordinary_environment_placement'] = dict(version=1, targets=rows)
        # The Viewer is a delivery companion, not an ordinary behavior harness.
        binaries['viewer'] = dict(
            package='oasis7_viewer_runtime', target='oasis7_viewer_live', target_kind=['bin'],
            variant='required', ordinary=False, test=False, tests=[], ignored_tests=[],
            path='bin/viewer', sha256='c' * 64, libraries=[], cwd='.',
        )
        manifest = dict(scope='ordinary', execution_plan=selected, selection={'suite': 'ordinary'},
                        ordinary_partition=None, binaries=binaries, libraries={},
                        included_binaries=sorted(binaries))
        coverage = []
        for owner in owners:
            entries = artifacts.targeted_ordinary_artifact_entries(manifest, owner, selected)
            self.assertTrue(entries)
            self.assertEqual({entry['binary'] == 'runtime-lib' for entry in entries},
                             {owner in owners[:2]})
            coverage.extend(targeted_artifact_coverage(manifest, entries))
        self.assertEqual(len(coverage), 12)
        self.assertEqual(len(set(coverage)), 12)
        layout, _ = artifacts.ordinary_delivery_layout(manifest, selected)
        self.assertIn('runtime-lib', layout['common'])
        self.assertIn('viewer', layout['common'])
        for invalid in (rows[:-1], [dict(rows[0], requires_host=False), *rows[1:]],
                        [dict(rows[0], features=[]), *rows[1:]], rows + [rows[0]]):
            bad = selected | {'ordinary_environment_placement': dict(version=1, targets=invalid)}
            with self.assertRaises(ValueError):
                artifacts.targeted_ordinary_artifact_entries(manifest, owners[0], bad)

        # Exercise both opt-in contracts together, using the same exact
        # behavior inventory that delivery just consumed.
        for binary in binaries.values():
            if binary['ordinary']:
                binary['default_features'] = True
        inventory = [dict(package=b['package'], target_kind=b['target_kind'][0],
                          target_name=b['target'], features=sorted(b['features']),
                          tests=sorted(b['tests']), ignored_tests=sorted(b['ignored_tests']))
                     for b in binaries.values() if b['ordinary']]
        combined = selected | dict(
            test_policy_changed=True,
            ordinary_policy_isolation=dict(version=1, owners=['oasis7_runtime'],
                                           inventory=inventory))
        combined_manifest = dict(manifest, execution_plan=combined)
        combined_layout, _ = artifacts.ordinary_delivery_layout(combined_manifest, combined)
        self.assertEqual(combined_layout, layout)
        assignments = {owner: artifacts.ordinary_artifact_entries(combined_manifest, combined, owner)
                       for owner in owners}
        # Moving a complete image harness into a host lane preserves total
        # behavior coverage and all shared owners, but violates placement.
        moved = assignments[owners[2]].pop()
        assignments[owners[0]].append(moved)
        with patch.object(artifacts, 'ordinary_artifact_entries',
                          side_effect=lambda _m, _p, owner: assignments[owner]), \
             self.assertRaisesRegex(ValueError, 'authorized environment lanes'):
            artifacts.ordinary_delivery_layout(combined_manifest, combined)
        # Changing only the artifact's observed feature identity or case
        # inventory cannot be legitimized by valid environment placement.
        for changes in ({'features': ['test_tier_full']}, {'tests': ['unexpected']}):
            altered = dict(binaries, **{'ordinary-0': dict(binaries['ordinary-0'], **changes)})
            with self.assertRaisesRegex(ValueError, 'policy isolation artifact differs'):
                artifacts.ordinary_delivery_layout(dict(combined_manifest, binaries=altered), combined)

    def test_universal_sharding_accepts_docker_backed_runtime_full_lib_plans(self):
        costs = targeted_artifact_costs([
            dict(package='oasis7_runtime', target_kind='test', target_name=f'suite_{index}',
                 variant='required', mode='batch', selector='', elapsed_ms=(index + 1) * 10000)
            for index in range(5)
        ])
        selected = fast_execution_selection(packages=('oasis7_runtime',)) | dict(
            ordinary_artifact_partition_version=2,
            ordinary_artifact_delivery_version=2,
            ordinary_universal_sharding_version=1,
            ordinary_partitions=['controls', 'native-0', 'native-1', 'native-2', 'native-3'],
            ordinary_harness_costs=costs,
        )
        expected = selected['ordinary_partitions']
        self.assertEqual(artifacts.ordinary_partitions(selected | {'test_policy_changed': True}), expected)
        self.assertEqual(artifacts.ordinary_partitions(selected | {'scope': 'full', 'test_policy_changed': True}), expected)
        self.assertEqual(artifacts.ordinary_partitions(selected | {
            'risk_test_inventory_version': 1,
            'ordinary_risk_targets': [dict(
                package='oasis7_runtime', target_kind='lib', target_name='oasis7_runtime',
                default_features=True, features=['test_tier_full'], cases=['wasm_case'],
            )],
        }), expected)
        without_universal = {k: v for k, v in selected.items() if k != 'ordinary_universal_sharding_version'}
        self.assertEqual(artifacts.ordinary_partitions(without_universal | {
            'oasis7_required_packages': ['oasis7_chain_runtime', 'oasis7_runtime'],
            'risk_test_inventory_version': 1,
            'ordinary_risk_targets': [dict(
                package='oasis7_runtime', target_kind='lib', target_name='oasis7_runtime',
                default_features=True, features=['test_tier_full'], cases=['wasm_case'],
            )],
        }), expected)


class PolicyIsolationCargoProof(unittest.TestCase):
    def test_real_cargo_forwarding_isolation_and_exact_risk_execution(self):
        # Minimal workspace models the real upper-owner full forwarding edge.
        # No candidate code or external registry dependencies are executed.
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / 'Cargo.toml').write_text(
                '[workspace]\nresolver="2"\nmembers=["runtime","service","client"]\n')
            for package in ('runtime', 'service', 'client'):
                (root / package / 'src').mkdir(parents=True)
                manifest = ('[package]\nname="' + package + '"\nversion="0.1.0"\n'
                            'edition="2024"\n[features]\ndefault=[]\ntest_tier_required=[]\n')
                if package == 'runtime':
                    manifest += ('test_tier_full=["test_tier_required"]\n'
                                 '[[test]]\nname="scale"\npath="tests/scale.rs"\n'
                                 'required-features=["test_tier_full"]\n')
                elif package == 'service':
                    manifest += ('test_tier_full=["test_tier_required","runtime/test_tier_full"]\n'
                                 '[dependencies]\nruntime={path="../runtime",default-features=false}\n')
                else:
                    manifest += '[dependencies]\nruntime={path="../runtime",default-features=false}\n'
                (root / package / 'Cargo.toml').write_text(manifest)
                source = ('pub fn value() -> u8 { 7 }\n'
                          '#[test] fn required_behavior() { assert_eq!(value(), 7); }\n')
                if package == 'runtime':
                    source += ('#[cfg(feature="test_tier_full")]\n'
                               '#[test] fn unrelated_full_only() { assert_eq!(value(), 7); }\n')
                    (root / package / 'tests').mkdir()
                    (root / package / 'tests/scale.rs').write_text(
                        '#[test] fn risk_recovery() { assert_eq!(runtime::value(), 7); }\n')
                if package == 'service':
                    source += ('#[cfg(feature="test_tier_full")]\n'
                               '#[test] fn changed_owner_full() { assert_eq!(runtime::value(), 7); }\n')
                (root / package / 'src/lib.rs').write_text(source)
            env = dict(os.environ, CARGO_TARGET_DIR=str(root / 'target'), CARGO_NET_OFFLINE='true')
            subprocess.run(['cargo', 'generate-lockfile', '--offline'], cwd=root, env=env,
                           capture_output=True, check=True, timeout=60)

            def observe(args):
                output = subprocess.run(['cargo', *args, '--offline', '--locked',
                                         '--message-format=json'], cwd=root, env=env,
                                        capture_output=True, text=True, check=True, timeout=120)
                tests, features = set(), {}
                for line in output.stdout.splitlines():
                    record = json.loads(line)
                    if record.get('reason') != 'compiler-artifact' or not record.get('executable'):
                        continue
                    if not record['profile']['test']:
                        continue
                    package = Path(record['manifest_path']).parent.name
                    target = record['target']['name']
                    key = (package, target)
                    self.assertNotIn(key, features)
                    features[key] = set(record['features'])
                    listing = subprocess.check_output(
                        [record['executable'], '--list', '--format', 'terse'], cwd=root,
                        text=True, timeout=30)
                    for entry in listing.splitlines():
                        if not entry.endswith(': test'):
                            continue
                        case = entry[:-6]
                        tests.add((package, target, case))
                        result = subprocess.run([record['executable'], '--exact', case],
                                                cwd=root, capture_output=True, text=True,
                                                check=True, timeout=30)
                        self.assertIn('1 passed', result.stdout)
                self.assertTrue(tests)
                return tests, features

            roots = ['runtime', 'service', 'client']
            flags = ['runtime/test_tier_required', 'service/test_tier_full',
                     'client/test_tier_required']
            args = ['test', *(arg for pkg in roots for arg in ('-p', pkg)),
                    '--tests', '--features', ','.join(flags), '--no-run']
            original, old_features = observe(args)
            self.assertIn('test_tier_full', old_features[('runtime', 'runtime')])
            self.assertIn(('runtime', 'runtime', 'unrelated_full_only'), original)
            self.assertIn(('runtime', 'scale', 'risk_recovery'), original)
            variants = list(artifacts.isolate_ordinary_builds(
                [('required', args, flags)], {'service'}))
            self.assertEqual(len(variants), 2)
            combined = set()
            for name, command, _ in variants:
                cases, features = observe(command)
                self.assertFalse(combined & cases)
                combined.update(cases)
                if name == 'required':
                    self.assertNotIn('test_tier_full', features[('runtime', 'runtime')])
                    self.assertNotIn(('runtime', 'scale'), features)
                else:
                    self.assertIn('test_tier_full', features[('service', 'service')])
            risk, risk_features = observe(['test', '-p', 'runtime', '--test', 'scale',
                                           '--features', 'test_tier_full', '--no-run'])
            self.assertEqual(risk, {('runtime', 'scale', 'risk_recovery')})
            self.assertIn('test_tier_full', risk_features[('runtime', 'scale')])
            # Only the explicitly designated unrelated full-only case is deferred
            # in this fixture. Actual repository inventory needs separate proof.
            self.assertEqual(original - (combined | risk),
                             {('runtime', 'runtime', 'unrelated_full_only')})
            self.assertFalse((combined | risk) - original)


class TestPolicyFeatureScoping(unittest.TestCase):
    def test_changed_test_policy_scopes_full_features_to_policy_owners_and_fails_closed(self):
        base_plan = fast_execution_selection(('oasis7_runtime', 'oasis7_world_state')) | {'test_policy_changed': True}
        scoped = base_plan | {'test_policy_paths': ['crates/oasis7_world_state/tests/pr_fast_reducers.rs']}
        features = artifacts.package_features(scoped['oasis7_required_packages'], scoped)
        self.assertIn('oasis7_world_state/test_tier_full', features)
        self.assertIn('oasis7_runtime/test_tier_required', features)
        self.assertNotIn('oasis7_runtime/test_tier_full', features)
        self.assertNotIn('oasis7_runtime/wasmtime', features)
        for bad_paths in ([], ['scripts/ci-required-scope.json'], ['../escape.rs']):
            with self.subTest(bad_paths=bad_paths):
                fallback = artifacts.package_features(base_plan['oasis7_required_packages'],
                                                      base_plan | {'test_policy_paths': bad_paths})
                self.assertIn('oasis7_runtime/test_tier_full', fallback)
                self.assertIn('oasis7_runtime/wasmtime', fallback)
        risk_target = dict(package='oasis7_runtime', target_kind='test', target_name='incremental_full_scales',
                           default_features=True, features=['test_tier_full'], cases=['scale_case'])
        risk_plan = scoped | {'risk_test_inventory_version': 1, 'ordinary_risk_targets': [risk_target]}
        self.assertEqual(artifacts.ordinary_risk_supplements(risk_plan), [risk_target])
        self.assertEqual(artifacts.ordinary_risk_supplements(risk_plan | {'test_policy_paths': ['crates/oasis7_runtime/src/lib.rs']}), [])
        self.assertEqual(artifacts.ordinary_risk_supplements(base_plan | {'risk_test_inventory_version': 1, 'ordinary_risk_targets': [risk_target]}), [])


if __name__ == '__main__':
    unittest.main()
