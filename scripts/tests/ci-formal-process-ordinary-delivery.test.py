#!/usr/bin/env python3
"""OrdinaryArtifactDelivery and CasePartitionArtifactDelivery regressions split from ci-formal-process.test.py."""
import copy
from contextlib import ExitStack
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import threading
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


def complete_partition_selection():
    packages = ('oasis7_viewer_codec',)
    return dict(
        fast_plan_version=1,
        execution_profile='pr-fast',
        scope='full',
        groups=['baseline', 'oasis7_required'],
        oasis7_required_packages=list(packages),
        oasis7_required_wasm_packages=[p for p in packages if p in artifacts.PORTABLE_REQUIRED_PACKAGES],
        formal_suites=[],
        test_policy_changed=False,
        architecture=dict(source='source', tested='tested'),
        ordinary_artifact_partition_version=2,
        ordinary_artifact_delivery_version=2,
        ordinary_partitions=list(artifacts.TARGETED_ORDINARY_ARTIFACT_PARTITIONS),
    )


def complete_partition_manifest(selected):
    binaries = {}
    for name, package, kind, variant in [
        ('runtime-tests', 'oasis7_chain_runtime', 'lib', 'required'),
        ('oasis7-lib-tests', 'oasis7', 'lib', 'required'),
        ('component', 'oasis7_runtime', 'lib', 'required'),
        ('new-integration', 'oasis7_runtime', 'test', 'required'),
        ('supplement', 'oasis7', 'lib', 'required-full-fast-0'),
        ('empty', 'oasis7', 'test', 'required')]:
        binaries[name] = dict(package=package, target=package, target_kind=[kind],
                              variant=variant, ordinary=True, tests=[] if name == 'empty' else ['actual_behavior'],
                              ignored_tests=[], path=name, cwd='.')
    for owner, pattern in artifacts.DEFAULT_SNAPSHOT_REGRESSIONS:
        binaries[owner] = dict(package='oasis7', target='oasis7', target_kind=['lib'],
                               variant=owner, ordinary=False, tests=[pattern + 'regression'],
                               ignored_tests=[], path=owner, cwd='.')
    return dict(scope='ordinary', execution_plan=selected, binaries=binaries)


def entry_coverage(manifest, entries):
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


class _ArtifactDeliveryFixture:
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.bundle, self.archives = self.root / 'producer', self.root / 'archives'
        self.bundle.mkdir()
        self.config = self.root / 'suites.json'
        self.config.write_text('{}')
        self.plan = complete_partition_selection() | dict(
            ordinary_artifact_delivery_version=1,
            oasis7_required_packages=['oasis7', 'oasis7_runtime', 'oasis7_chain_runtime', 'oasis7_runtime_host', 'oasis7_viewer_runtime'])
        self.manifest = complete_partition_manifest(self.plan)
        self.manifest['binaries']['viewer-component'] = dict(
            package='oasis7_viewer_runtime', target='oasis7_viewer_runtime', target_kind=['lib'],
            variant='required', ordinary=True, tests=['viewer_behavior'], ignored_tests=[], cwd='.')
        self.manifest['binaries']['runtime-host'] = dict(
            package='oasis7_runtime_host', target='oasis7_runtime_host', target_kind=['lib'],
            variant='required', ordinary=True, tests=['session_behavior'], ignored_tests=[], cwd='.')
        self.manifest['binaries']['viewer'] = dict(test=False, ordinary=False, tests=[], ignored_tests=[])
        self.manifest['binaries']['required-executable-helper'] = dict(test=False, ordinary=False, tests=[], ignored_tests=[])
        for name, entry in self.manifest['binaries'].items():
            entry.update(test=entry.get('test', True), path='bin/' + name, libraries=[])
            entry['original_executable'] = str(self.root / 'target/debug' / name)
            text = ('#!' + sys.executable + '\nimport sys\n'
                    'names = ' + repr(entry['tests']) + '\n'
                    'if "--ignored" not in sys.argv:\n'
                    '    for name in names: print(name + ": test")\n')
            self.file(entry['path'], text.encode(), executable=True)
            entry['sha256'] = artifacts.digest(self.bundle / entry['path'])
        # The two helpers intentionally have identical bytes, exercising safe
        # archive-local hardlinks without conflating their logical identities.
        self.file('lib/runtime.so', b'fixture dynamic library')
        self.manifest['binaries']['runtime-tests']['libraries'] = ['lib/runtime.so']
        self.manifest.update(schema_version=2, suites={},
            source_sha='source', tested_sha='tested', producer_run_id='local', producer_attempt='1',
            checkout=str(self.root), config_sha256=artifacts.digest(self.config), formal_authority_sha256=None,
            rust_toolchain='local', runner_image=sys.platform,
            libraries={'lib/runtime.so': artifacts.digest(self.bundle / 'lib/runtime.so')})
        stack = ExitStack()
        self.addCleanup(stack.close)
        stack.enter_context(patch.object(artifacts, 'ROOT', self.root))
        stack.enter_context(patch.object(artifacts, 'CONFIG', self.config))
        # Reduce only the package universe to this fixture; retain real parent,
        # closure, partition, archive, file and actual executable inventory checks.
        stack.enter_context(patch.object(artifacts, 'required_packages',
                                         return_value=self.plan['oasis7_required_packages']))
        stack.enter_context(patch.object(artifacts, 'output', return_value='tested'))
        stack.enter_context(patch.dict(os.environ, SOURCE_SHA='source', GITHUB_RUN_ID='local',
                                       RUST_TOOLCHAIN='local', ImageOS=sys.platform, GITHUB_RUN_ATTEMPT='2'))
        self.write_parent()

    def file(self, name, data, executable=False):
        path = self.bundle / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        path.chmod(0o755 if executable else 0o644)
        return dict(path=name, sha256=artifacts.digest(path))

    def write_parent(self):
        (self.bundle / 'manifest.json').write_text(json.dumps(self.manifest))

    def pack(self, diagnostic=False):
        self.write_parent()
        return artifacts.pack_ordinary_delivery(self.bundle, self.archives, self.plan, diagnostic=diagnostic)

    def unpack(self, owner, common=None, payload=None, diagnostic=False):
        destination = self.root / ('consume-' + owner)
        return destination, artifacts.unpack_ordinary_delivery(
            common or self.archives / 'common.tar.gz', payload or self.archives / (owner + '.tar.gz'),
            destination, self.plan, owner, diagnostic=diagnostic)

    def mutate_archive(self, source, mutate):
        members = []
        with tarfile.open(source) as archive:
            for member in archive:
                members.append((member, archive.extractfile(member).read() if member.isfile() else None))
        mutate(members)
        destination = self.root / 'damaged.tar.gz'
        with tarfile.open(destination, 'w:gz') as archive:
            for member, raw in members:
                if raw is not None:
                    member.size = len(raw)
                archive.addfile(member, io.BytesIO(raw) if raw is not None else None)
        return destination

    def test_receipts_reject_missing_duplicate_wrong_owner_and_mixed_parent(self):
        self.pack()
        for change in ({'schema_version': True}, {'schema_version': 2}, {'diagnostic_only': True},
                       {'partition': 'native-1'}, {'parent_manifest_sha256': '0' * 64},
                       {'included_binaries': []}, {'included_binaries': ['runtime-tests'] * 2}):
            def mutate(members):
                member, raw = members[0]
                members[0] = member, json.dumps(json.loads(raw) | change).encode()
            damaged = self.mutate_archive(self.archives / 'native-0.tar.gz', mutate)
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.unpack('native-0', payload=damaged)
        payload = self.root / 'earlier-native-0.tar.gz'
        shutil.copyfile(self.archives / 'native-0.tar.gz', payload)
        self.manifest['producer_attempt'] = '2'
        self.pack()
        with self.assertRaises(ValueError):
            self.unpack('native-0', payload=payload)

    def test_archive_refuses_overwrites_missing_files_and_external_links(self):
        self.pack()
        source = self.archives / 'native-0.tar.gz'
        for name in ('manifest.json', artifacts.ORDINARY_DELIVERY_RECEIPTS[0],
                     'bin/viewer', 'lib/runtime.so', '../outside', '/absolute'):
            def append(members):
                member = tarfile.TarInfo(name)
                member.mode = 0o644
                members.append((member, b'foreign payload'))
            damaged = self.mutate_archive(source, append)
            with self.subTest(name=name), self.assertRaises(ValueError):
                self.unpack('native-0', payload=damaged)
        for damage in ('duplicate', 'missing', 'symlink', 'cross-hardlink', 'corrupt'):
            def mutate(members):
                if damage == 'duplicate':
                    members.append(copy.deepcopy(members[-1]))
                elif damage == 'missing':
                    members.pop()
                elif damage == 'corrupt':
                    members[-1] = members[-1][0], b'corrupt bytes'
                else:
                    member, _ = members[-1]
                    member.type = tarfile.SYMTYPE if damage == 'symlink' else tarfile.LNKTYPE
                    member.linkname, member.size = 'bin/viewer', 0
                    members[-1] = member, None
            damaged = self.mutate_archive(source, mutate)
            with self.subTest(damage=damage), self.assertRaises(ValueError):
                self.unpack('native-0', payload=damaged)
        self.assertFalse((self.root / 'outside').exists())

    def test_pack_ordinary_delivery_compresses_archives_concurrently_and_preserves_order(self):
        entered = threading.Barrier(2)
        lock = threading.Lock()
        active = [0, 0]
        original_write = artifacts.write_artifact_archive

        def tracked_write(bundle, archive_path, metadata_files, files):
            with lock:
                active[0] += 1
                active[1] = max(active)
            try:
                if active[0] <= 2:
                    try:
                        entered.wait(timeout=1.5)
                    except threading.BrokenBarrierError:
                        pass
                return original_write(bundle, archive_path, metadata_files, files)
            finally:
                with lock:
                    active[0] -= 1

        with patch.object(artifacts, 'native_cpu_budget', return_value=4), \
                patch.object(artifacts, 'write_artifact_archive', side_effect=tracked_write):
            report = self.pack()
        self.assertGreaterEqual(active[1], 2)
        expected_owners = ['common', *artifacts.ordinary_partitions(self.plan)[1:]]
        self.assertEqual(list(report['archives'].keys()), expected_owners)
        for owner in expected_owners[1:]:
            self.unpack(owner)

    def test_load_keeps_real_inventory_executable_source_and_complete_parent_checks(self):
        self.pack()
        for damage in ('mode', 'missing', 'inventory', 'parent', 'source', 'tested', 'plan'):
            destination, _ = self.unpack('native-0')
            manifest = json.loads((destination / 'manifest.json').read_bytes())
            executable = destination / manifest['binaries']['runtime-tests']['path']
            if damage == 'mode':
                executable.chmod(0o644)
            elif damage == 'missing':
                executable.unlink()
            else:
                if damage == 'inventory':
                    manifest['binaries']['runtime-tests']['tests'].append('invented_case')
                elif damage == 'parent':
                    del manifest['binaries']['component']
                elif damage == 'plan':
                    manifest['execution_plan']['policy_sha'] = 'changed'
                else:
                    manifest[damage + '_sha'] = 'different'
                raw = json.dumps(manifest).encode()
                (destination / 'manifest.json').write_bytes(raw)
                for receipt_name in artifacts.ORDINARY_DELIVERY_RECEIPTS:
                    path = destination / receipt_name
                    receipt = json.loads(path.read_bytes())
                    receipt['parent_manifest_sha256'] = hashlib.sha256(raw).hexdigest()
                    path.write_text(json.dumps(receipt))
            with self.subTest(damage=damage), self.assertRaises(ValueError):
                artifacts.load(destination, 'ordinary', plan=self.plan, ordinary_artifact_partition='native-0')
            shutil.rmtree(destination)

    def test_shared_provider_and_builtin_resources_keep_full_parent_requirements(self):
        self.manifest['binaries']['runtime-tests']['features'] = ['test_tier_full']
        self.manifest['binaries']['component']['features'] = ['wasmtime', 'test_tier_full']
        identity = dict(source_sha='source', tested_sha='tested', checkout_tree_sha256='tree')
        provider = artifacts.ProviderArtifact
        provider_files = {kind: self.file(provider.DIRECTORY + '/' + provider.MODULE + suffix,
                                          b'explicit synthetic verifier fixture')
                          for kind, suffix in (('wasm', '.wasm'), ('metadata', '.metadata.json'),
                                                ('receipt', '.build-receipt.json'))}
        provider_files['checker'] = self.file(provider.DIRECTORY + '/sync_builtin_wasm_identity', b'checker', True)
        self.manifest['preview_provider'] = dict(identity, files=provider_files, libraries=[])
        builtin = artifacts.BuiltinTestArtifact
        modules = {module: {kind: self.file(builtin.DIRECTORY + '/' + module + suffix, b'builtin fixture')
                            for kind, suffix in (('wasm', '.wasm'), ('metadata', '.metadata.json'),
                                                  ('receipt', '.build-receipt.json'))}
                   for module in builtin.MODULES}
        checker = self.file(builtin.DIRECTORY + '/sync_builtin_wasm_identity', b'checker', True)
        self.manifest['builtin_test_resources'] = dict(identity, modules=modules,
                                                       checker=dict(files={'checker': checker}, libraries=[]))
        original_run = subprocess.run
        verified = []
        def official_verifier_fixture(command, *args, **kwargs):
            # Only the canonical Rust verifier is mocked. File identities,
            # requirements, environments and actual native --list stay real.
            if any(flag in command for flag in ('--verify-provider-artifact', '--verify-builtin-test-artifact')):
                verified.append(command)
                return subprocess.CompletedProcess(command, 0)
            return original_run(command, *args, **kwargs)
        with patch.object(provider, 'tree_digest', return_value='tree'), \
             patch.object(subprocess, 'run', side_effect=official_verifier_fixture):
            self.pack()
            for owner in self.plan['ordinary_partitions'][1:]:
                destination, _ = self.unpack(owner)
                parent, env = artifacts.load(destination, 'ordinary', plan=self.plan,
                                              ordinary_artifact_partition=owner)
                self.assertEqual(parent['selection'], {'suite': 'ordinary'})
                self.assertTrue(builtin.required(parent))
                self.assertTrue(provider.VARIABLES[0] in env and 'OASIS7_BUILTIN_WASM_FETCHER' in env)
            self.assertEqual(len(verified), 30)  # Producer and all four consumers, all six resources.
            destination = self.root / ('consume-' + self.plan['ordinary_partitions'][1])
            for entry in (provider_files['wasm'], modules['m1.memory.core']['metadata']):
                path = destination / entry['path']
                data = path.read_bytes()
                path.write_bytes(b'corrupt shared resource')
                with self.subTest(path=entry['path']), self.assertRaises(ValueError):
                    artifacts.load(destination, 'ordinary', plan=self.plan,
                                   ordinary_artifact_partition=self.plan['ordinary_partitions'][1])
                path.write_bytes(data)


class CasePartitionArtifactDelivery(_ArtifactDeliveryFixture, unittest.TestCase):
    def setUp(self):
        _ArtifactDeliveryFixture.setUp(self)
        self.plan.update(ordinary_artifact_partition_version=2, ordinary_artifact_delivery_version=2,
                         ordinary_partitions=list(artifacts.TARGETED_ORDINARY_ARTIFACT_PARTITIONS))
        runtime = self.manifest['binaries']['runtime-tests']
        runtime['tests'] = sorted([f'case_{index}' for index in range(12)] + list(artifacts.ORDINARY_EXCLUSIVE_RUNTIME_CASES))
        text = ('#!' + sys.executable + '\nimport sys\n'
                'names = ' + repr(runtime['tests']) + '\n'
                'if "--ignored" not in sys.argv:\n'
                '    for name in names: print(name + ": test")\n')
        self.file(runtime['path'], text.encode(), executable=True)
        runtime['sha256'] = artifacts.digest(self.bundle / runtime['path'])
        self.write_parent()

    def test_shared_provider_and_builtin_resources_keep_full_parent_requirements(self):
        _ArtifactDeliveryFixture.test_shared_provider_and_builtin_resources_keep_full_parent_requirements(self)

    def test_common_shares_only_runtime_and_payloads_cover_every_other_complete_harness(self):
        report = self.pack()
        whole = self.root / 'ordinary.tar.gz'
        artifacts.pack(self.bundle, whole, suite='ordinary', plan=self.plan)
        with tarfile.open(whole) as archive:
            parent = archive.extractfile('manifest.json').read()
        common = set(report['archives']['common']['included_binaries'])
        self.assertEqual({name for name in common if self.manifest['binaries'][name]['test']}, {'runtime-tests'})
        self.assertEqual(set(report['archives']), {'common', *self.plan['ordinary_partitions'][1:]})
        cases, payloads = [], []
        for owner in self.plan['ordinary_partitions'][1:]:
            destination, receipt = self.unpack(owner)
            manifest, env = artifacts.load(destination, 'ordinary', plan=self.plan, ordinary_artifact_partition=owner)
            self.assertEqual((destination / 'manifest.json').read_bytes(), parent)
            self.assertEqual(manifest['producer_attempt'], '1')
            self.assertTrue((destination / 'lib/runtime.so').is_file())
            self.assertIn('PRE2_VIEWER_BINARY', env)
            self.assertTrue((self.root / 'target/debug/required-executable-helper').is_file())
            selected = artifacts.ordinary_artifact_entries(manifest, self.plan, owner)
            actual = entry_coverage(manifest, selected)
            self.assertTrue(actual)
            self.assertTrue(any(name == 'runtime-tests' for name, _ in actual))
            cases.extend(actual)
            payload = set(report['archives'][owner]['included_binaries'])
            self.assertFalse(payload & common)
            payloads.extend(payload)
            self.assertEqual(set(receipt['included_binaries']), common | payload)
            self.assertEqual({p.relative_to(destination).as_posix() for p in (destination / 'bin').iterdir()},
                             {manifest['binaries'][name]['path'] for name in common | payload})
        self.assertEqual(len(payloads), len(set(payloads)))
        self.assertEqual(set(payloads) | common, set(json.loads(parent)['included_binaries']))
        self.assertCountEqual(cases, entry_coverage(self.manifest,
                              artifacts.ordinary_entries(self.manifest)))
        self.assertEqual(len(cases), len(set(cases)))
        self.assertTrue(all(any(binary == owner for binary, _ in cases)
                            for owner, _ in artifacts.DEFAULT_SNAPSHOT_REGRESSIONS))
        self.assertEqual(report['consumer_compressed_bytes'], sum(
            report['archives']['common']['compressed_bytes'] + report['archives'][owner]['compressed_bytes']
            for owner in self.plan['ordinary_partitions'][1:]))

    def test_compact_three_partition_delivery_covers_every_case_and_binary(self):
        self.plan.update(
            scope='targeted',
            oasis7_required_packages=['oasis7_chain_runtime'],
            ordinary_dynamic_partition_version=1,
            ordinary_partitions=list(artifacts.COMPACT_TARGETED_ORDINARY_ARTIFACT_PARTITIONS),
            ordinary_harness_costs=json.loads((HERE / 'ci-ordinary-harness-costs.json').read_text())['ordinary_harness_costs'],
        )
        self.write_parent()
        report = self.pack()
        self.assertEqual(set(report['archives']), {'common', 'native-0', 'native-1'})
        cases = []
        for owner in ('native-0', 'native-1'):
            destination, _ = self.unpack(owner)
            manifest, _ = artifacts.load(destination, 'ordinary', plan=self.plan, ordinary_artifact_partition=owner)
            selected = artifacts.ordinary_artifact_entries(manifest, self.plan, owner)
            cases.extend(entry_coverage(manifest, selected))
        self.assertCountEqual(cases, entry_coverage(
            self.manifest, artifacts.ordinary_entries(self.manifest)))
        self.assertEqual(len(cases), len(set(cases)))
        with self.assertRaises(ValueError):
            artifacts.fast_plan(self.plan | {'ordinary_partitions': ['controls', 'native-0', 'native-1', 'native-2', 'native-3']})

        # Multi-package targeted workloads exceeding 60s of non-runtime harnesses expand to 4 shards
        # so the ~358s/shard 2-way runtime-tests baseline does not push shards past 8m.
        bft_like = dict(
            self.plan,
            oasis7_required_packages=['oasis7_chain_runtime', 'oasis7_formal_protocol', 'oasis7_viewer_runtime'],
        )
        self.assertEqual(
            list(artifacts.targeted_ordinary_artifact_partitions(bft_like)),
            list(artifacts.TARGETED_ORDINARY_ARTIFACT_PARTITIONS),
        )
        with self.assertRaises(ValueError):
            artifacts.fast_plan(bft_like)

        # Verify inventory_pairs preserves exact keys/results under bounded concurrency and OASIS7_LOCAL_CHECK=1.
        with patch.object(artifacts, 'inventory', side_effect=lambda p, ignored=False, env=None: [f'{p.name}:{int(ignored)}']):
            for local_flag in ('0', '1'):
                with patch.dict(os.environ, {'OASIS7_LOCAL_CHECK': local_flag}):
                    pairs = artifacts.inventory_pairs([('a', Path('/tmp/bin_a')), ('b', Path('/tmp/bin_b'))])
                self.assertEqual(pairs, {'a': (['bin_a:0'], ['bin_a:1']), 'b': (['bin_b:0'], ['bin_b:1'])})

    def test_full_tier_non_lib_cost_rows_align_delivery_and_consumer_owners(self):
        owners = ['native-0', 'native-1', 'native-2', 'native-3']
        costs = {
            'version': 1, 'fallback_ms': 1000,
            'evidence': {'run_id': 1, 'run_attempt': 1, 'source_sha': 'a' * 40, 'tested_sha': 'b' * 40, 'policy_sha': 'c' * 40},
            'harnesses': [
                {'package': 'oasis7_runtime', 'target_kind': 'test', 'target_name': f'integration_{idx}',
                 'variant': 'required-full', 'mode': 'batch', 'selector': '', 'elapsed_ms': ms}
                for idx, ms in enumerate((90_000, 80_000, 70_000, 60_000, 50_000, 40_000))
            ],
        }
        self.plan.update(
            scope='targeted', ordinary_controls_in_rust_baseline_version=1,
            ordinary_universal_sharding_version=1, ordinary_clippy_group='rust_baseline',
            ordinary_wasm_group='rust_baseline', ordinary_partitions=owners,
            groups=['baseline', 'rust_baseline', 'oasis7_required'], ordinary_harness_costs=costs,
        )
        for idx in range(6):
            name, case = f'integration-{idx}', f'it_case_{idx}'
            entry = dict(
                package='oasis7_runtime', target=f'integration_{idx}', target_kind=['test'],
                variant='required', ordinary=True, test=True, features=['test_tier_required', 'test_tier_full'],
                tests=[case], ignored_tests=[], cwd='.', path=f'bin/{name}', libraries=[],
                original_executable=str(self.root / 'target/debug' / name),
            )
            text = f"#!{sys.executable}\nimport sys\nif '--ignored' not in sys.argv:\n    print('{case}: test')\n"
            self.file(entry['path'], text.encode(), executable=True)
            entry['sha256'] = artifacts.digest(self.bundle / entry['path'])
            self.manifest['binaries'][name] = entry
        self.manifest['execution_plan'] = self.plan
        report = self.pack()
        cases = []
        for owner in owners:
            destination, receipt = self.unpack(owner)
            manifest, _ = artifacts.load(destination, 'ordinary', plan=self.plan, ordinary_artifact_partition=owner)
            selected = artifacts.ordinary_artifact_entries(manifest, self.plan, owner)
            self.assertLessEqual({e['binary'] for e in selected}, set(receipt['included_binaries']))
            self.assertEqual(set(report['archives'][owner]['included_binaries']) | set(report['archives']['common']['included_binaries']),
                             set(receipt['included_binaries']))
            cases.extend(entry_coverage(manifest, selected))
        self.assertCountEqual(cases, entry_coverage(self.manifest, artifacts.ordinary_entries(self.manifest)))
        self.assertEqual(len(cases), len(set(cases)))

    def test_full_case_partition_delivery_requires_new_authority_and_preserves_profile_gates(self):
        for scope, profiles in (('targeted', ('pr-fast', 'main-fast')),
                                ('full', ('pr-fast', 'main-fast')),
                                ('explicit-full', ('periodic-full', 'candidate-full'))):
            for profile in profiles:
                selected = self.plan | dict(scope=scope, execution_profile=profile)
                self.assertEqual(artifacts.fast_plan(selected), selected)
        for change in ({'ordinary_artifact_delivery_version': 1}, {'ordinary_artifact_delivery_version': True},
                       {'ordinary_artifact_partition_version': 1}, {'scope': 'invalid-scope'},
                       {'execution_profile': 'invalid-profile'},
                       {'ordinary_fast_targets': []},
                       {'ordinary_full_fast_targets': []}, {'ordinary_execution': 'inline'}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                artifacts.fast_plan(self.plan | change)
        legacy = dict(self.plan)
        legacy.pop('ordinary_artifact_delivery_version')
        with self.assertRaises(ValueError):
            artifacts.fast_plan(legacy)
        legacy['scope'] = 'targeted'
        artifacts.fast_plan(legacy)
        with self.assertRaises(ValueError):
            self.pack(diagnostic=True)

    def test_changed_partition_inventory_cannot_drop_repeat_or_share_another_harness(self):
        original = artifacts.ordinary_artifact_entries
        groups = {owner: original(self.manifest, self.plan, owner) for owner in self.plan['ordinary_partitions'][1:]}
        for damage in ('missing-case', 'duplicate-case', 'empty-case', 'wrong-count',
                       'missing-owner', 'missing-harness', 'shared-harness'):
            changed = copy.deepcopy(groups)
            runtime = changed['native-0'][0]
            case = next(name for binary, name in entry_coverage(self.manifest, [runtime]))
            if damage == 'missing-case':
                runtime['skip_exact'].append(case)
                runtime['count'] -= 1
            elif damage == 'duplicate-case':
                changed['native-0'][0] = copy.deepcopy(changed['native-1'][0])
            elif damage == 'empty-case':
                runtime.update(skip_exact=self.manifest['binaries']['runtime-tests']['tests'], count=0)
            elif damage == 'wrong-count':
                runtime['count'] += 1
            elif damage == 'missing-owner':
                changed['native-0'] = []
            else:
                owner, index = next((owner, index) for owner, entries in changed.items()
                                    for index, entry in enumerate(entries) if entry['binary'] != 'runtime-tests')
                entry = changed[owner][index]
                if damage == 'missing-harness':
                    changed[owner].pop(index)
                else:
                    other = next(name for name in changed if name != owner)
                    changed[other].append(entry)
            with self.subTest(damage=damage), patch.object(artifacts, 'ordinary_artifact_entries',
                    side_effect=lambda manifest, plan, owner: changed[owner]), self.assertRaises(ValueError):
                self.pack()

    def test_v2_receipts_and_archives_reject_cross_parent_wrong_owner_and_common_overwrites(self):
        report = self.pack()
        owner = next(owner for owner in self.plan['ordinary_partitions'][1:]
                     if report['archives'][owner]['included_binaries'])
        payload = self.archives / (owner + '.tar.gz')
        for change in ({'partition': 'native-other'}, {'parent_manifest_sha256': '0' * 64},
                       {'included_binaries': ['runtime-tests']}, {'diagnostic_only': True}):
            def mutate(members):
                member, raw = members[0]
                members[0] = member, json.dumps(json.loads(raw) | change).encode()
            damaged = self.mutate_archive(payload, mutate)
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.unpack(owner, payload=damaged)
        for source, field in ((payload, 'payload'), (self.archives / 'common.tar.gz', 'common')):
            for damage in ('missing', 'corrupt', 'duplicate', 'common-overwrite', 'external-link'):
                def mutate(members):
                    if damage == 'missing':
                        members.pop()
                    elif damage == 'corrupt':
                        member, _ = next((member, raw) for member, raw in reversed(members) if member.isfile())
                        index = next(index for index, (item, _) in enumerate(members) if item is member)
                        members[index] = member, b'corrupt bytes'
                    elif damage == 'duplicate':
                        members.append(copy.deepcopy(members[-1]))
                    else:
                        member = tarfile.TarInfo('bin/runtime-tests')
                        member.mode = 0o755
                        if damage == 'external-link':
                            member.type, member.linkname = tarfile.SYMTYPE, '../outside'
                            members.append((member, None))
                        else:
                            members.append((member, b'overwrite common runtime'))
                damaged = self.mutate_archive(source, mutate)
                with self.subTest(field=field, damage=damage), self.assertRaises(ValueError):
                    self.unpack(owner, **{field: damaged})
        earlier = self.root / 'earlier-payload.tar.gz'
        shutil.copyfile(payload, earlier)
        self.manifest['producer_attempt'] = '2'
        self.pack()
        with self.assertRaises(ValueError):
            self.unpack(owner, payload=earlier)


    def test_universal_v2_explicit_full_supplement_runtime_with_exclusive_cases_packs_cleanly(self):
        excl = sorted(artifacts.ORDINARY_EXCLUSIVE_RUNTIME_CASES)
        self.assertGreaterEqual(len(excl), 2)
        raw_costs = json.loads((HERE / 'ci-ordinary-harness-costs.json').read_text())['ordinary_harness_costs']
        self.plan.update(
            execution_profile='periodic-full',
            scope='explicit-full',
            groups=['baseline', 'rust_baseline', 'oasis7_required'],
            ordinary_artifact_partition_version=2,
            ordinary_artifact_delivery_version=2,
            ordinary_controls_in_rust_baseline_version=1,
            ordinary_universal_sharding_version=1,
            ordinary_clippy_group='rust_baseline',
            ordinary_wasm_group='rust_baseline',
            ordinary_harness_costs=raw_costs,
            ordinary_partitions=['native-0', 'native-1', 'native-2', 'native-3'],
            full_fast_test_inventory_version=1,
            ordinary_full_fast_targets=[
                dict(
                    package='oasis7_chain_runtime',
                    target_kind='lib',
                    target_name='oasis7_chain_runtime',
                    default_features=False,
                    features=['node-libp2p', 'test_tier_required', 'wasmtime'],
                    cases=[*excl, 'extra_full_fast_case'],
                ),
            ],
        )
        rt_cases = [*excl, *(f'rt_case_{i}' for i in range(6))]
        self.manifest['execution_plan'] = self.plan
        self.manifest['binaries'].pop('supplement', None)
        self.manifest['binaries']['runtime-tests']['tests'] = rt_cases
        self.manifest['binaries']['required-full-fast-0-runtime-tests'] = dict(
            package='oasis7_chain_runtime',
            target='oasis7_chain_runtime',
            target_kind=['lib'],
            variant='required-full-fast-0',
            default_features=False,
            requested_features=['node-libp2p', 'test_tier_required', 'wasmtime'],
            features=['node-libp2p', 'test_tier_required', 'wasmtime'],
            ordinary=True,
            test=True,
            tests=[*excl, 'extra_full_fast_case'],
            ignored_tests=[],
            path='bin/required-full-fast-0-runtime-tests',
            cwd='.',
            libraries=[],
            original_executable=str(self.root / 'target/debug/required-full-fast-0-runtime-tests'),
        )
        package = 'oasis7_world_incremental_runtime'
        target = dict(name=package, kind=['lib'])
        baseline = artifacts.artifact_logical_name('required', package, target, True)
        supplement = artifacts.artifact_logical_name('required-full-fast-1', package, target, True)
        self.plan['oasis7_required_packages'].append(package)
        self.plan['ordinary_full_fast_targets'].append(dict(
            package=package, target_kind='lib', target_name=package,
            default_features=False, features=[], cases=['long_full_case'],
        ))
        self.assertGreater(len(('required-full-fast-1-' + baseline).encode('utf-8')), 100)
        self.assertLessEqual(len(supplement.encode('utf-8')), 100)
        for logical, variant, case, default in (
            (baseline, 'required', 'long_baseline_case', True),
            (supplement, 'required-full-fast-1', 'long_full_case', False),
        ):
            self.manifest['binaries'][logical] = dict(
                package=package, target=package, target_kind=['lib'], variant=variant,
                default_features=default, requested_features=[], features=[], ordinary=True, test=True,
                tests=[case], ignored_tests=[], path='bin/' + logical, cwd='.', libraries=[],
                original_executable=str(self.root / 'target/debug' / logical),
            )
        for logical in ('runtime-tests', 'required-full-fast-0-runtime-tests', baseline, supplement):
            entry = self.manifest['binaries'][logical]
            text = ('#!' + sys.executable + '\nimport sys\n'
                    'names = ' + repr(entry['tests']) + '\n'
                    'if "--ignored" not in sys.argv:\n'
                    '    for name in names: print(name + ": test")\n')
            self.file(entry['path'], text.encode(), executable=True)
            entry['sha256'] = artifacts.digest(self.bundle / entry['path'])
        self.manifest['included_binaries'] = sorted(
            artifacts.dependency_closure(self.manifest, artifacts.formal_configuration(), 'ordinary')
        )
        self.manifest['selection'] = {'suite': 'ordinary'}
        self.write_parent()
        with patch.object(artifacts, 'ordinary_full_fast_targets', return_value=self.plan['ordinary_full_fast_targets']):
            layout, _ = artifacts.ordinary_delivery_layout(self.manifest, self.plan)
            self.assertIn('runtime-tests', layout['common'])
            self.assertNotIn('required-full-fast-0-runtime-tests', layout['common'])
            owners_with_supp = [
                owner for owner in artifacts.native_ordinary_partitions(self.plan)
                if 'required-full-fast-0-runtime-tests' in layout[owner]
            ]
            self.assertEqual(len(owners_with_supp), 1)
            report = artifacts.pack_ordinary_delivery(self.bundle, self.archives, self.plan)
            self.assertEqual(report['schema_version'], 1)
            unpacked = self.root / 'unpacked-supp'
            artifacts.unpack_ordinary_delivery(
                self.archives / 'common.tar.gz',
                self.archives / (owners_with_supp[0] + '.tar.gz'),
                unpacked,
                self.plan,
                owners_with_supp[0],
            )
            self.assertTrue((unpacked / 'bin/required-full-fast-0-runtime-tests').is_file())
            self.assertNotIn(supplement, layout['common'])
            owners = [owner for owner in artifacts.native_ordinary_partitions(self.plan)
                      if supplement in layout[owner]]
            self.assertEqual(len(owners), 1)
            long_dest, receipt = self.unpack(owners[0])
            self.assertIn(supplement, receipt['included_binaries'])
            self.assertEqual(artifacts.digest(long_dest / ('bin/' + supplement)),
                             self.manifest['binaries'][supplement]['sha256'])
            delivered = json.loads((long_dest / 'manifest.json').read_text())
            entry = delivered['binaries'][supplement]
            self.assertEqual((entry['package'], entry['target'], entry['target_kind'], entry['variant'], entry['tests']),
                             (package, package, ['lib'], 'required-full-fast-1', ['long_full_case']))
            cases = entry_coverage(delivered, artifacts.ordinary_artifact_entries(delivered, self.plan, owners[0]))
            self.assertEqual(cases.count((supplement, 'long_full_case')), 1)

    def test_explicit_full_supplement_exceeding_100_byte_ustar_leaf_packs_and_unpacks_with_native_and_legacy_fallback(self):
        long_logical = (
            'required-full-fast-0-required-test-'
            'oasis7_world_incremental_runtime-lib-oasis7_world_incremental_runtime'
        )
        long_rel = 'bin/' + long_logical
        self.assertEqual(len(long_rel), 108)
        self.assertFalse(artifacts._fits_ustar_path(long_rel))
        self.assertTrue(artifacts._fits_ustar_path('a' * 90 + '/' + 'b' * 95))

        raw_costs = json.loads((HERE / 'ci-ordinary-harness-costs.json').read_text())['ordinary_harness_costs']
        self.plan.update(
            execution_profile='periodic-full',
            scope='explicit-full',
            groups=['baseline', 'rust_baseline', 'oasis7_required'],
            ordinary_artifact_partition_version=2,
            ordinary_artifact_delivery_version=2,
            ordinary_controls_in_rust_baseline_version=1,
            ordinary_universal_sharding_version=1,
            ordinary_clippy_group='rust_baseline',
            ordinary_wasm_group='rust_baseline',
            ordinary_harness_costs=raw_costs,
            ordinary_partitions=['native-0', 'native-1', 'native-2', 'native-3'],
            full_fast_test_inventory_version=1,
            ordinary_full_fast_targets=[
                dict(
                    package='oasis7_world_incremental_runtime',
                    target_kind='lib',
                    target_name='oasis7_world_incremental_runtime',
                    default_features=False,
                    features=[],
                    cases=['inc_case_a', 'inc_case_b'],
                ),
            ],
        )
        self.manifest['execution_plan'] = self.plan
        self.manifest['binaries'].pop('supplement', None)
        self.manifest['binaries'][long_logical] = dict(
            package='oasis7_world_incremental_runtime',
            target='oasis7_world_incremental_runtime',
            target_kind=['lib'],
            variant='required-full-fast-0',
            default_features=False,
            requested_features=[],
            features=[],
            ordinary=True,
            test=True,
            tests=['inc_case_a', 'inc_case_b'],
            ignored_tests=[],
            path=long_rel,
            cwd='.',
            libraries=[],
            original_executable=str(self.root / 'target/debug' / long_logical),
        )
        text = ('#!' + sys.executable + '\nimport sys\n'
                'if "--ignored" not in sys.argv:\n'
                '    print("inc_case_a: test")\n    print("inc_case_b: test")\n')
        self.file(long_rel, text.encode(), executable=True)
        self.manifest['binaries'][long_logical]['sha256'] = artifacts.digest(self.bundle / long_rel)
        self.manifest['included_binaries'] = sorted(
            artifacts.dependency_closure(self.manifest, artifacts.formal_configuration(), 'ordinary')
        )
        self.manifest['selection'] = {'suite': 'ordinary'}
        self.write_parent()

        with patch.object(artifacts, 'ordinary_full_fast_targets', return_value=self.plan['ordinary_full_fast_targets']):
            layout, _ = artifacts.ordinary_delivery_layout(self.manifest, self.plan)
            owners = [o for o in artifacts.native_ordinary_partitions(self.plan) if long_logical in layout[o]]
            self.assertEqual(len(owners), 1)
            owner = owners[0]

            # Path A: Newly built tools/oasis7-ci binary natively handles PAX long leaf without fallback
            fresh_bin_dir = self.root / 'fresh-ci-bin'
            subprocess.run(
                ['cargo', 'build', '--locked', '--offline',
                 '--manifest-path', str(artifacts._SCRIPT_REPO_ROOT / 'tools/oasis7-ci/Cargo.toml'),
                 '--target-dir', str(fresh_bin_dir)],
                check=True,
            )
            fresh_bin = fresh_bin_dir / 'debug/oasis7-ci'
            with patch.dict(os.environ, {'OASIS7_CI_BIN': str(fresh_bin)}):
                artifacts._TEST_BUNDLE_BIN_CACHE.clear()
                native_archives = self.root / 'archives-native-pax'
                rep_native = artifacts.pack_ordinary_delivery(self.bundle, native_archives, self.plan)
                self.assertEqual(rep_native['schema_version'], 1)
                unpacked_native = self.root / 'unpacked-native-pax'
                artifacts.unpack_ordinary_delivery(
                    native_archives / 'common.tar.gz',
                    native_archives / (owner + '.tar.gz'),
                    unpacked_native,
                    self.plan,
                    owner,
                )
                self.assertTrue((unpacked_native / long_rel).is_file())

            # Path B: Pre-baked 1.6.0 container binary lacking PAX gracefully falls back to verified Python PAX delivery
            real_exec = artifacts._exec_test_bundle_json

            def simulate_prebaked_160(subcmd, extra_args, **kwargs):
                if subcmd == 'pack-delivery':
                    raise ValueError(f"USTAR member path exceeds length bounds: '{long_rel}'")
                if subcmd == 'unpack-delivery':
                    raise ValueError("archive refuses symlinks and special member type 'x'")
                return real_exec(subcmd, extra_args, **kwargs)

            with patch.object(artifacts, '_exec_test_bundle_json', side_effect=simulate_prebaked_160):
                fallback_archives = self.root / 'archives-fallback-pax'
                rep_fb = artifacts.pack_ordinary_delivery(self.bundle, fallback_archives, self.plan)
                self.assertEqual(rep_fb['schema_version'], 1)
                unpacked_fb = self.root / 'unpacked-fallback-pax'
                artifacts.unpack_ordinary_delivery(
                    fallback_archives / 'common.tar.gz',
                    fallback_archives / (owner + '.tar.gz'),
                    unpacked_fb,
                    self.plan,
                    owner,
                )
                self.assertTrue((unpacked_fb / long_rel).is_file())

            # Cross-compatibility: Rust fresh_bin unpacks Python PAX archive cleanly
            with patch.dict(os.environ, {'OASIS7_CI_BIN': str(fresh_bin)}):
                artifacts._TEST_BUNDLE_BIN_CACHE.clear()
                unpacked_cross = self.root / 'unpacked-cross-pax'
                artifacts.unpack_ordinary_delivery(
                    fallback_archives / 'common.tar.gz',
                    fallback_archives / (owner + '.tar.gz'),
                    unpacked_cross,
                    self.plan,
                    owner,
                )
                self.assertTrue((unpacked_cross / long_rel).is_file())


class RestoreCargoExecutablesTests(unittest.TestCase):
    def test_local_server_restore_prefers_companion_and_accepts_batched_viewer(self):
        required = 'required-executable-oasis7_chain_runtime-bin-oasis7_local_server'
        default = 'default-production-viewer'
        viewer = 'viewer'
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            bundle = root / 'bundle'
            bundle.mkdir()
            original = root / 'target' / 'debug' / 'oasis7_local_server'
            entries = {}
            for name in (required, default, viewer):
                executable = bundle / name
                executable.write_bytes(name.encode())
                executable.chmod(0o755)
                entries[name] = {
                    'test': False,
                    'original_executable': str(original),
                    'path': name,
                    'sha256': artifacts.digest(executable),
                }
            with patch.object(artifacts, 'ROOT', root):
                for names, expected in (
                    ((required, viewer), required),
                    ((default, required), required),
                    ((required, default, viewer), required),
                    ((viewer, required, default), required),
                    ((viewer,), viewer),
                ):
                    with self.subTest(names=names):
                        original.unlink(missing_ok=True)
                        artifacts.restore_cargo_executables(
                            bundle, {name: entries[name] for name in names}
                        )
                        self.assertEqual(original.read_bytes(), expected.encode())


class OrdinaryViewerBuildBatchTests(unittest.TestCase):
    def test_full_viewer_integration_feature_stays_on_chain_runtime(self):
        chain_runtime = 'oasis7_chain_runtime'
        client_cli = 'oasis7_client_cli'
        feature = 'viewer_live_integration'
        features = artifacts.package_features((chain_runtime, client_cli), include_full=True)
        owners = {qualified for qualified in features if qualified.endswith('/' + feature)}
        self.assertEqual(owners, {chain_runtime + '/' + feature})
        self.assertIn(client_cli + '/test_tier_full', features)
        manifests = artifacts.workspace_package_manifests()
        target, = (entry for entry in manifests[chain_runtime]['test'] if entry['name'] == feature)
        self.assertEqual(set(target['required-features']), {feature, 'test_tier_full'})
        self.assertTrue(all(chain_runtime + '/' + required in features
                            for required in target['required-features']))

    def test_batches_equivalent_viewer_build_while_keeping_snapshot_and_launcher_isolated(self):
        base_variants = artifacts.build_variants('ordinary')
        isolated = list(artifacts.isolate_ordinary_builds(
            base_variants, artifacts.load_ordinary_artifact_isolated_packages()))
        batched = artifacts.batch_ordinary_viewer_build(isolated)
        names = [name for name, _, _ in batched]
        self.assertNotIn('viewer', names)
        self.assertIn('required', names)
        self.assertIn('viewer-snapshot-tests', names)
        self.assertIn('required-isolated-oasis7_launcher_backend', names)
        self.assertIn('required-isolated-scenario_test_runner', names)
        req_cmd = next(args for name, args, _ in batched if name == 'required')
        self.assertEqual(req_cmd[0], 'build')
        self.assertIn('--tests', req_cmd)
        self.assertIn('--bin', req_cmd)
        self.assertIn('oasis7_local_server', req_cmd)
        self.assertNotIn('--no-run', req_cmd)
        snap_cmd = next(args for name, args, _ in batched if name == 'viewer-snapshot-tests')
        self.assertEqual(snap_cmd[snap_cmd.index('-p') + 1], 'oasis7_runtime_host')
        self.assertNotIn('--features', snap_cmd)

        # Package-qualified features from fast plans (main-fast / pr-fast) must also batch.
        package = 'oasis7_chain_runtime'
        feature = package + '/test_tier_required'
        qualified = [
            ('viewer', ['build', '-p', package, '--bin', 'oasis7_local_server', '--features', feature], [feature]),
            ('required', ['test', '-p', 'oasis7_node', '-p', package, '--tests',
                          '--features', 'oasis7_node/test_tier_required,' + feature, '--no-run'],
             ['oasis7_node/test_tier_required', feature]),
        ]
        qualified_batched = artifacts.batch_ordinary_viewer_build(qualified)
        self.assertEqual([name for name, _, _ in qualified_batched], ['required'])
        self.assertEqual(qualified_batched[0][1][:1], ['build'])
        self.assertIn('--bin', qualified_batched[0][1])
        self.assertIn('oasis7_local_server', qualified_batched[0][1])

        # Preserve non-test 'viewer' alias and distinguish from test harness.
        target = {'name': 'oasis7_local_server', 'kind': ['bin']}
        self.assertEqual(artifacts.artifact_logical_name('required', 'oasis7_chain_runtime', target, False), 'viewer')
        self.assertEqual(
            artifacts.artifact_logical_name('required', 'oasis7_chain_runtime', target, True),
            'required-test-oasis7_chain_runtime-bin-oasis7_local_server',
        )

    def test_skips_batching_when_viewer_owner_absent_or_features_differ(self):
        missing_pkg = [
            ('viewer', ['build', '-p', 'oasis7_chain_runtime', '--bin', 'oasis7_local_server', '--features', 'test_tier_required'], ['test_tier_required']),
            ('required', ['test', '-p', 'oasis7_simulator', '--tests', '--features', 'test_tier_required', '--no-run'], ['test_tier_required']),
        ]
        self.assertEqual(artifacts.batch_ordinary_viewer_build(missing_pkg), missing_pkg)

        mismatched_feat = [
            ('viewer', ['build', '-p', 'oasis7_chain_runtime', '--bin', 'oasis7_local_server', '--features', 'test_tier_required'], ['test_tier_required']),
            ('required', ['test', '-p', 'oasis7_chain_runtime', '--tests', '--features', 'test_tier_full', '--no-run'], ['test_tier_full']),
        ]
        self.assertEqual(artifacts.batch_ordinary_viewer_build(mismatched_feat), mismatched_feat)

        foreign_feat = [
            ('viewer', ['build', '-p', 'oasis7_chain_runtime', '--bin', 'oasis7_local_server',
                        '--features', 'other_pkg/extra,oasis7_chain_runtime/test_tier_required'],
             ['other_pkg/extra', 'oasis7_chain_runtime/test_tier_required']),
            ('required', ['test', '-p', 'oasis7_chain_runtime', '--tests',
                          '--features', 'oasis7_chain_runtime/test_tier_required', '--no-run'],
             ['oasis7_chain_runtime/test_tier_required']),
        ]
        self.assertEqual(artifacts.batch_ordinary_viewer_build(foreign_feat), foreign_feat)

    def test_unbatched_ordinary_and_all_keep_distinct_viewer_identities(self):
        package = 'oasis7_chain_runtime'
        target = {'name': 'oasis7_local_server', 'kind': ['bin']}
        feature = package + '/test_tier_required'
        unbatched = [
            ('viewer', ['build', '-p', package, '--bin', target['name'], '--features', feature], [feature]),
            ('required', ['test', '-p', package, '--tests', '--features', package + '/test_tier_full', '--no-run'],
             [package + '/test_tier_full']),
        ]
        self.assertEqual(artifacts.batch_ordinary_viewer_build(unbatched), unbatched)
        self.assertTrue({'viewer', 'required'} <= {name for name, _, _ in artifacts.build_variants('all')})
        self.assertEqual(artifacts.artifact_logical_name('viewer', package, target, False, viewer_batched=False), 'viewer')
        self.assertEqual(
            artifacts.artifact_logical_name('required', package, target, False, viewer_batched=False),
            'required-executable-oasis7_chain_runtime-bin-oasis7_local_server',
        )
        self.assertEqual(
            artifacts.artifact_logical_name('required', package, target, True, viewer_batched=False),
            'required-test-oasis7_chain_runtime-bin-oasis7_local_server',
        )


class UniversalSplittableLibShardingTests(unittest.TestCase):
    def test_native_runtime_slow_cases_have_independent_deadlines(self):
        plan = dict(ordinary_artifact_partition_version=2, test_policy_changed=False,
                    ordinary_execution_contract=dict(deferred_host_docker_wasm_fixtures=[]))
        costs = artifacts._ordinary_bundle_cost_lookup(plan, {})
        slow = sorted(
            case for case in artifacts.SLOW_RUNTIME_CASES
            if ('oasis7_runtime', 'lib', 'oasis7_runtime', 'required', 'exact', case) in costs
        )
        similar = slow[0] + '_extra'
        binary = dict(package='oasis7_runtime', target='oasis7_runtime', target_kind=['lib'],
                      tests=slow + [similar], ignored_tests=[], path='runtime', cwd='.')
        entry = dict(binary='lib', batch=True, batch_label='lib[1/2]', skip_exact=[slow[0]])
        expected_slow_costs = [
            costs[('oasis7_runtime', 'lib', 'oasis7_runtime', 'required', 'exact', case)]
            for case in slow[1:]
        ]
        total_budget = sum(expected_slow_costs) + 90000
        split = artifacts.expand_ordinary_batches(
            [dict(entry, estimated_ms=total_budget)], {'lib': dict(binary, variant='required')},
            package='oasis7_runtime', exclusive_cases=artifacts.SLOW_RUNTIME_CASES, costs=costs)
        self.assertGreaterEqual(len(slow), 4)
        self.assertEqual(sorted(item['estimated_ms'] for item in split), sorted([90000, *expected_slow_costs]))
        with tempfile.TemporaryDirectory() as tmp, ExitStack() as stack:
            def stub(name, value):
                return stack.enter_context(patch.object(artifacts, name, return_value=value))
            stub('load', (dict(binaries={'lib': binary}), {}))
            stub('native_ordinary_partitions', ['native-1'])
            stub('ordinary_artifact_entries', [entry])
            stub('fast_plan', None)
            runner = stub('execute_inline_jobs', None)
            artifacts.execute(Path(tmp), 'ordinary', Path(tmp) / 'results', plan=plan, ordinary_partition='native-1')
            jobs = {j['name']: j for j in runner.call_args.args[0]}
            self.assertEqual(set(jobs), {'lib[1/2]', *slow[1:]})
            for case in slow[1:]:
                self.assertEqual(jobs[case]['command'][1:], ['--exact', case])
                self.assertEqual(jobs[case]['timeout_seconds'], 1200)
            rest = jobs['lib[1/2]']
            self.assertEqual(rest['timeout_seconds'], 600)
            self.assertEqual(rest['command'][1:], ['--exact'] + [arg for c in slow for arg in ('--skip', c)])
            self.assertEqual(sum(j['count'] for j in jobs.values()), len(slow))

    def test_splits_multiple_splittable_lib_harnesses_with_complete_disjoint_cases(self):
        raw_costs = json.loads((HERE / 'ci-ordinary-harness-costs.json').read_text())['ordinary_harness_costs']
        required_slow = sorted(
            r['selector'] for r in raw_costs['harnesses']
            if r['package'] == 'oasis7_runtime' and r['target_kind'] == 'lib'
            and r['variant'] == 'required' and r['mode'] == 'exact'
            and r['selector'] in artifacts.SLOW_RUNTIME_CASES
        )
        snapshot_cases = sorted(artifacts.load_ordinary_viewer_snapshot_minimum_cases())
        chain_cases = [f'chain_{i}' for i in range(12)] + ['ignored_chain', 'exclusive_chain'] + snapshot_cases
        runtime_cases = [f'rt_{i}' for i in range(40)] + required_slow + ['ignored_rt']
        plan = {
            'fast_plan_version': 1, 'execution_profile': 'pr-fast', 'scope': 'targeted',
            'ordinary_artifact_partition_version': 2, 'ordinary_artifact_delivery_version': 2,
            'ordinary_controls_in_rust_baseline_version': 1, 'ordinary_universal_sharding_version': 1,
            'ordinary_clippy_group': 'rust_baseline', 'ordinary_wasm_group': 'rust_baseline',
            'ordinary_harness_costs': raw_costs,
            'ordinary_partitions': ['native-0', 'native-1', 'native-2', 'native-3'],
            'groups': ['baseline', 'rust_baseline', 'oasis7_required'],
            'oasis7_required_packages': ['oasis7_chain_runtime', 'oasis7_runtime'],
            'oasis7_required_wasm_packages': [], 'test_policy_changed': False,
            'fast_plan_exceptions': [], 'formal_suites': [],
        }
        manifest = {
            'scope': 'ordinary',
            'execution_plan': plan,
            'binaries': {
                'runtime-tests': {
                    'package': 'oasis7_chain_runtime', 'target': 'oasis7_chain_runtime',
                    'target_kind': ['lib'], 'variant': 'required', 'ordinary': True,
                    'tests': chain_cases, 'ignored_tests': ['ignored_chain'],
                    'test': True, 'default_features': True, 'features': ['test_tier_required'],
                },
                'required-test-oasis7_runtime-lib-oasis7_runtime': {
                    'package': 'oasis7_runtime', 'target': 'oasis7_runtime',
                    'target_kind': ['lib'], 'variant': 'required', 'ordinary': True,
                    'tests': runtime_cases, 'ignored_tests': ['ignored_rt'],
                },
                'other-integration': {
                    'package': 'oasis7_runtime', 'target': 'other_it',
                    'target_kind': ['test'], 'variant': 'required', 'ordinary': True,
                    'tests': ['it_one'], 'ignored_tests': [],
                },
                'required-risk-0-required-test-oasis7_runtime-test-incremental_full_scales': {
                    'package': 'oasis7_runtime', 'target': 'incremental_full_scales',
                    'target_kind': ['test'], 'variant': 'required-risk-0', 'ordinary': True,
                    'tests': ['scale_one'], 'ignored_tests': [],
                },
                'required-test-oasis7_runtime-test-pr_fast_incremental': {
                    'package': 'oasis7_runtime', 'target': 'pr_fast_incremental',
                    'target_kind': ['test'], 'variant': 'required', 'ordinary': True,
                    'tests': ['inc_one'], 'ignored_tests': [],
                },
            },
        }
        with unittest.mock.patch.object(artifacts, 'ORDINARY_EXCLUSIVE_RUNTIME_CASES', frozenset({'exclusive_chain'})):
            all_covered = []
            slow_counts_by_owner = {}
            for owner in ('native-0', 'native-1', 'native-2', 'native-3'):
                entries = artifacts.targeted_ordinary_artifact_entries(manifest, owner, plan=plan)
                # Both chain_runtime and oasis7_runtime libs must appear in every shard.
                binaries_in_shard = {e['binary'] for e in entries}
                self.assertIn('runtime-tests', binaries_in_shard)
                self.assertIn('required-test-oasis7_runtime-lib-oasis7_runtime', binaries_in_shard)
                owner_slow = 0
                for e in entries:
                    b = manifest['binaries'][e['binary']]
                    active = set(b['tests']) - set(b['ignored_tests'])
                    if e.get('batch'):
                        selected = active - set(e.get('skip', ())) - set(e.get('skip_exact', ()))
                    else:
                        selected = {e['name']}
                    owner_slow += len(selected & artifacts.SLOW_RUNTIME_CASES)
                    all_covered.extend((e['binary'], c) for c in selected)
                slow_counts_by_owner[owner] = owner_slow
            # All 4 shards share the active required-tier paid-cognition cases without stacking on native-0.
            self.assertEqual(sum(slow_counts_by_owner.values()), len(required_slow))
            min_per_shard = len(required_slow) // 4
            max_per_shard = (len(required_slow) + 3) // 4
            for owner, cnt in slow_counts_by_owner.items():
                self.assertIn(cnt, range(min_per_shard, max_per_shard + 1), f'{owner}: {slow_counts_by_owner}')
            balance = artifacts.audit_ordinary_partition_balance(manifest, plan)
            self.assertLessEqual(balance['skew_ratio'], 1.15, balance)
            expected = (
                [('runtime-tests', f'chain_{i}') for i in range(12)]
                + [('runtime-tests', name) for name in snapshot_cases]
                + [('runtime-tests', 'exclusive_chain')]
                + [('required-test-oasis7_runtime-lib-oasis7_runtime', case) for case in runtime_cases if case != 'ignored_rt']
                + [('other-integration', 'it_one')]
                + [('required-risk-0-required-test-oasis7_runtime-test-incremental_full_scales', 'scale_one')]
                + [('required-test-oasis7_runtime-test-pr_fast_incremental', 'inc_one')]
            )
            self.assertCountEqual(all_covered, expected)
            self.assertEqual(len(all_covered), len(set(all_covered)))

    def test_cost_aware_lib_sharding_balances_heavy_cases_without_omission_or_duplication(self):
        heavy_cases = [
            'world::incremental_action_physical::tests::fixed::real_rooted_pending_fixed_children_bind_all_seven_actions_and_enforce_work',
            'tests::storage_footprint_fixture::storage_footprint_fixture_baseline_covers_2500_ticks',
            'tests::agent_default_modules::scenario_modules_replay_keeps_state_consistent',
            'tests::agent_delegation::world_rule_budget::case_a',
            'tests::agent_delegation::world_rule_budget::case_b',
            'tests::economy_bootstrap::case_a',
            'tests::economy_bootstrap::case_b',
            'tests::gameplay_bootstrap::case_a',
        ]
        light_cases = [f'tests::fast::case_{i}' for i in range(16)]
        runtime_cases = heavy_cases + light_cases
        plan = {
            'fast_plan_version': 1, 'execution_profile': 'pr-fast', 'scope': 'targeted',
            'ordinary_artifact_partition_version': 2, 'ordinary_artifact_delivery_version': 2,
            'ordinary_controls_in_rust_baseline_version': 1, 'ordinary_universal_sharding_version': 1,
            'ordinary_clippy_group': 'rust_baseline', 'ordinary_wasm_group': 'rust_baseline',
            'ordinary_partitions': ['native-0', 'native-1', 'native-2', 'native-3'],
            'groups': ['baseline', 'rust_baseline', 'oasis7_required'],
            'oasis7_required_packages': ['oasis7_chain_runtime', 'oasis7_runtime'],
            'oasis7_required_wasm_packages': [], 'test_policy_changed': False,
            'fast_plan_exceptions': [], 'formal_suites': [],
            'ordinary_harness_costs': {
                'version': 1,
                'fallback_ms': 1000,
                'evidence': {
                    'run_id': 1, 'run_attempt': 1,
                    'source_sha': 'a' * 40, 'tested_sha': 'b' * 40, 'policy_sha': 'c' * 40,
                },
                'harnesses': [
                    {'package': 'oasis7_runtime', 'target_kind': 'lib', 'target_name': 'oasis7_runtime',
                     'variant': 'required', 'mode': 'exact',
                     'selector': heavy_cases[0], 'elapsed_ms': 85000},
                    {'package': 'oasis7_runtime', 'target_kind': 'lib', 'target_name': 'oasis7_runtime',
                     'variant': 'required', 'mode': 'exact',
                     'selector': heavy_cases[1], 'elapsed_ms': 90000},
                    {'package': 'oasis7_runtime', 'target_kind': 'lib', 'target_name': 'oasis7_runtime',
                     'variant': 'required', 'mode': 'exact',
                     'selector': heavy_cases[2], 'elapsed_ms': 75000},
                    {'package': 'oasis7_runtime', 'target_kind': 'lib', 'target_name': 'oasis7_runtime',
                     'variant': 'required', 'mode': 'filter',
                     'selector': 'tests::agent_delegation::world_rule_budget::', 'elapsed_ms': 70000},
                    {'package': 'oasis7_runtime', 'target_kind': 'lib', 'target_name': 'oasis7_runtime',
                     'variant': 'required', 'mode': 'filter',
                     'selector': 'tests::economy_bootstrap::', 'elapsed_ms': 70000},
                    {'package': 'oasis7_runtime', 'target_kind': 'lib', 'target_name': 'oasis7_runtime',
                     'variant': 'required', 'mode': 'filter',
                     'selector': 'tests::gameplay_bootstrap::', 'elapsed_ms': 70000},
                ],
            },
        }
        manifest = {
            'scope': 'ordinary',
            'execution_plan': plan,
            'binaries': {
                'runtime-tests': {
                    'package': 'oasis7_chain_runtime', 'target': 'oasis7_chain_runtime',
                    'target_kind': ['lib'], 'variant': 'required', 'ordinary': True,
                    'tests': [f'chain_{i}' for i in range(8)] + sorted(artifacts.load_ordinary_viewer_snapshot_minimum_cases()),
                    'ignored_tests': [],
                    'test': True, 'default_features': True, 'features': ['test_tier_required'],
                },
                'required-test-oasis7_runtime-lib-oasis7_runtime': {
                    'package': 'oasis7_runtime', 'target': 'oasis7_runtime',
                    'target_kind': ['lib'], 'variant': 'required', 'ordinary': True,
                    'tests': runtime_cases, 'ignored_tests': [],
                },
            },
        }
        all_rt = []
        heavy_set = set(heavy_cases)
        for owner in ('native-0', 'native-1', 'native-2', 'native-3'):
            entries = artifacts.targeted_ordinary_artifact_entries(manifest, owner, plan=plan)
            rt_entries = [e for e in entries if e['binary'] == 'required-test-oasis7_runtime-lib-oasis7_runtime']
            self.assertEqual(len(rt_entries), 2)
            shard_heavy_counts = []
            for e in rt_entries:
                selected = set(runtime_cases) - set(e.get('skip', ())) - set(e.get('skip_exact', ()))
                all_rt.extend(selected)
                shard_heavy_counts.append(len(selected & heavy_set))
            # 8 heavy cases across 4 shards x 2 sub-batches => exactly 1 heavy case per sub-batch!
            self.assertEqual(shard_heavy_counts, [1, 1], f'{owner}: {shard_heavy_counts}')
        self.assertCountEqual(all_rt, runtime_cases)
        self.assertEqual(len(all_rt), len(set(all_rt)))

    def test_world_state_lib_cost_aware_sharding_separates_heavy_cases_without_omission_or_duplication(self):
        cfg = {**json.loads((HERE / 'ci-required-scope.json').read_text(encoding='utf-8')), **json.loads((HERE / 'ci-ordinary-harness-costs.json').read_text(encoding='utf-8'))}
        ws_cap = cfg['package_capabilities']['oasis7_world_state']
        self.assertEqual(
            ws_cap.get('splittable_lib_harness'),
            {'logical_alias': 'required-test-oasis7_world_state-lib-oasis7_world_state',
             'universal_v2_anchor': False},
        )
        heavy_a = 'control_page_cbor::queue::effects_order::prefix::authorization::tests::large_tests::default_8192_links_with_small_delta_match_old_bytes_without_hash_read_registration'
        heavy_b = 'control_page_cbor::queue::effects_order::tests::isolated_effects_bootstrap_uses_real_direct_anchors_without_an_execution_parent'
        effects_cases = [f'control_page_cbor::queue::effects_order::tests::case_{i}' for i in range(6)]
        light_cases = [f'state::tests::light_{i}' for i in range(40)]
        ws_cases = [heavy_a, heavy_b] + effects_cases + light_cases
        plan = {
            'fast_plan_version': 1, 'execution_profile': 'pr-fast', 'scope': 'targeted',
            'ordinary_artifact_partition_version': 2, 'ordinary_artifact_delivery_version': 2,
            'ordinary_controls_in_rust_baseline_version': 1, 'ordinary_universal_sharding_version': 1,
            'ordinary_clippy_group': 'rust_baseline', 'ordinary_wasm_group': 'rust_baseline',
            'ordinary_partitions': ['native-0', 'native-1', 'native-2', 'native-3'],
            'groups': ['baseline', 'rust_baseline', 'oasis7_required'],
            'oasis7_required_packages': ['oasis7_chain_runtime', 'oasis7_world_state'],
            'oasis7_required_wasm_packages': [], 'test_policy_changed': False,
            'fast_plan_exceptions': [], 'formal_suites': [],
            'ordinary_harness_costs': cfg['ordinary_harness_costs'],
        }
        manifest = {
            'scope': 'ordinary',
            'execution_plan': plan,
            'binaries': {
                'runtime-tests': {
                    'package': 'oasis7_chain_runtime', 'target': 'oasis7_chain_runtime',
                    'target_kind': ['lib'], 'variant': 'required', 'ordinary': True,
                    'tests': [f'chain_{i}' for i in range(8)] + sorted(artifacts.load_ordinary_viewer_snapshot_minimum_cases()),
                    'ignored_tests': [],
                    'test': True, 'default_features': True, 'features': ['test_tier_required'],
                },
                'required-test-oasis7_world_state-lib-oasis7_world_state': {
                    'package': 'oasis7_world_state', 'target': 'oasis7_world_state',
                    'target_kind': ['lib'], 'variant': 'required', 'ordinary': True,
                    'tests': ws_cases, 'ignored_tests': [],
                },
            },
        }
        all_ws = []
        heavy_owners = {}
        for owner in ('native-0', 'native-1', 'native-2', 'native-3'):
            entries = artifacts.targeted_ordinary_artifact_entries(manifest, owner, plan=plan)
            ws_entries = [e for e in entries if e['binary'] == 'required-test-oasis7_world_state-lib-oasis7_world_state']
            self.assertEqual(len(ws_entries), 2)
            for e in ws_entries:
                selected = set(ws_cases) - set(e.get('skip', ())) - set(e.get('skip_exact', ()))
                all_ws.extend(selected)
                if heavy_a in selected:
                    heavy_owners[heavy_a] = owner
                if heavy_b in selected:
                    heavy_owners[heavy_b] = owner
        self.assertCountEqual(all_ws, ws_cases)
        self.assertEqual(len(all_ws), len(set(all_ws)))
        self.assertEqual(set(heavy_owners), {heavy_a, heavy_b})
        self.assertNotEqual(heavy_owners[heavy_a], heavy_owners[heavy_b])

    def test_full_workspace_multi_lib_and_integration_sharding_prevents_starvation_and_skew(self):
        from contextlib import redirect_stdout
        cfg = {**json.loads((HERE / 'ci-required-scope.json').read_text(encoding='utf-8')), **json.loads((HERE / 'ci-ordinary-harness-costs.json').read_text(encoding='utf-8'))}
        harnesses = cfg['ordinary_harness_costs']['harnesses']
        splittable = {
            pkg: cap['splittable_lib_harness']['logical_alias']
            for pkg, cap in cfg['package_capabilities'].items()
            if cap.get('splittable_lib_harness')
        }
        snapshot_min = sorted(artifacts.load_ordinary_viewer_snapshot_minimum_cases())
        for full_tier in (False, True):
            features = ['test_tier_required', 'test_tier_full'] if full_tier else ['test_tier_required']
            binaries = {}
            for pkg, alias in sorted(splittable.items()):
                active_variants = {'required', 'required-full'} if full_tier else {'required'}
                exact_cases = [
                    r['selector'] for r in harnesses
                    if r['package'] == pkg and r['target_kind'] == 'lib'
                    and r['variant'] in active_variants and r['mode'] == 'exact'
                ]
                filter_cases = [
                    f"{r['selector']}case_{idx}"
                    for r in harnesses
                    if r['package'] == pkg and r['target_kind'] == 'lib'
                    and r['variant'] in active_variants and r['mode'] == 'filter'
                    for idx in range(6)
                ]
                light_count = 900 if (pkg == 'oasis7_runtime' and full_tier) else 400 if pkg == 'oasis7_runtime' else 240
                base_cases = sorted(set(exact_cases + filter_cases + [f'{pkg}_light_{i}' for i in range(light_count)]))
                if pkg == 'oasis7_chain_runtime':
                    base_cases = sorted(set(base_cases + snapshot_min))
                binaries[alias] = {
                    'package': pkg, 'target': pkg, 'target_kind': ['lib'], 'variant': 'required',
                    'ordinary': True, 'test': True, 'default_features': True, 'features': list(features),
                    'tests': base_cases, 'ignored_tests': [],
                }
            seen_complete = set()
            for r in harnesses:
                if r['mode'] != 'batch':
                    continue
                pkg, kind, tgt, var = r['package'], r['target_kind'], r['target_name'], r['variant']
                if pkg in splittable and kind == 'lib' and tgt == pkg:
                    continue
                if var == 'required-full' and not full_tier:
                    continue
                logical_var = 'required' if var == 'required-full' else var
                key = (pkg, kind, tgt, logical_var)
                if key in seen_complete:
                    continue
                seen_complete.add(key)
                bname = (
                    f'{logical_var}-required-test-{pkg}-{kind}-{tgt}'
                    if logical_var.startswith('required-risk-')
                    else f'required-test-{pkg}-{kind}-{tgt}' if logical_var == 'required'
                    else logical_var
                )
                cases = (
                    snapshot_min if (pkg == 'oasis7_runtime_host' and kind == 'lib' and logical_var == 'required')
                    else [f'snapshot_progress::{c}' for c in ('a', 'b', 'c')] if logical_var == 'viewer-snapshot-tests'
                    else [f'{tgt}_c_{i}' for i in range(5)]
                )
                binaries[bname] = {
                    'package': pkg, 'target': tgt, 'target_kind': [kind], 'variant': logical_var,
                    'ordinary': logical_var != 'viewer-snapshot-tests', 'test': True,
                    'default_features': True, 'features': list(features),
                    'tests': cases, 'ignored_tests': [],
                }
            binaries['snapshot-tests'] = {
                'package': 'oasis7', 'target': 'oasis7', 'target_kind': ['lib'],
                'variant': 'snapshot-tests', 'ordinary': False, 'test': True,
                'default_features': True, 'features': [], 'tests': ['snapshot_golden::case_0'], 'ignored_tests': [],
            }
            if full_tier:
                binaries['viewer-snapshot-tests'] = {
                    'package': 'oasis7_runtime_host', 'target': 'oasis7_runtime_host',
                    'target_kind': ['lib'], 'variant': 'viewer-snapshot-tests', 'ordinary': False, 'test': True,
                    'default_features': True, 'features': [], 'tests': ['snapshot_progress::case_0'], 'ignored_tests': [],
                }
            owners = ['native-0', 'native-1', 'native-2', 'native-3']
            plan = {
                'fast_plan_version': 1, 'execution_profile': 'pr-fast', 'scope': 'targeted',
                'ordinary_artifact_partition_version': 2, 'ordinary_artifact_delivery_version': 2,
                'ordinary_controls_in_rust_baseline_version': 1, 'ordinary_universal_sharding_version': 1,
                'ordinary_clippy_group': 'rust_baseline', 'ordinary_wasm_group': 'rust_baseline',
                'ordinary_partitions': owners,
                'groups': ['baseline', 'rust_baseline', 'oasis7_required'],
                'oasis7_required_packages': sorted(
                    pkg for pkg, cap in cfg['package_capabilities'].items() if cap.get('ordinary_package')
                ),
                'oasis7_required_wasm_packages': [], 'test_policy_changed': full_tier,
                'fast_plan_exceptions': [], 'formal_suites': [],
                'ordinary_harness_costs': cfg['ordinary_harness_costs'],
                'ordinary_execution_contract': {
                    'version': 1, 'mode': 'artifact-v2', 'supports_universal_v2': True,
                    'candidate_container_eligible': False, 'build_container_eligible': True,
                    'host_docker_partitions': list(owners) if full_tier else [],
                    'selected_packages': sorted(
                        pkg for pkg, cap in cfg['package_capabilities'].items() if cap.get('ordinary_package')
                    ),
                    'artifact_partitions': owners, 'partitions': owners,
                    'logical_harness_aliases': splittable,
                    'required_wasm_packages': [], 'required_host_docker_wasm_fixtures': [],
                    'deferred_host_docker_wasm_fixtures': [], 'deferred_cases': {}, 'delegated_clippy': [],
                },
            }
            manifest = {'scope': 'ordinary', 'execution_plan': plan, 'binaries': binaries}
            audit = artifacts.audit_ordinary_partition_balance(manifest, plan=plan)
            with self.subTest(full_tier=full_tier):
                self.assertEqual(audit['starved_owners'], [], f'starved owners detected: {audit}')
                for owner, count in audit['complete_harness_counts'].items():
                    self.assertGreaterEqual(
                        count, 8,
                        f"shard {owner} starved of complete harnesses ({audit['complete_harness_counts']}, est={audit['loads_ms']})",
                    )
                limit = 1.30 if full_tier else 1.20
                self.assertLessEqual(
                    audit['skew_ratio'], limit,
                    f"excessive cross-shard LPT load skew {audit['skew_ratio']:.3f} > {limit}: {audit['loads_ms']}",
                )

    def test_filter_cost_amortization_and_full_tier_variant_override(self):
        from contextlib import redirect_stdout
        owners = ['native-0', 'native-1', 'native-2', 'native-3']
        costs = {
            'version': 1, 'fallback_ms': 1000,
            'evidence': {'run_id': 1, 'run_attempt': 1, 'source_sha': 'a' * 40, 'tested_sha': 'b' * 40, 'policy_sha': 'c' * 40},
            'harnesses': [
                {'package': 'oasis7_runtime', 'target_kind': 'lib', 'target_name': 'oasis7_runtime',
                 'variant': 'required', 'mode': 'batch', 'selector': '', 'elapsed_ms': 120000},
                {'package': 'oasis7_runtime', 'target_kind': 'lib', 'target_name': 'oasis7_runtime',
                 'variant': 'required', 'mode': 'filter', 'selector': 'tests::mod_a::', 'elapsed_ms': 60000},
                {'package': 'oasis7_world_state', 'target_kind': 'lib', 'target_name': 'oasis7_world_state',
                 'variant': 'required', 'mode': 'batch', 'selector': '', 'elapsed_ms': 80000},
                {'package': 'oasis7_world_state', 'target_kind': 'lib', 'target_name': 'oasis7_world_state',
                 'variant': 'required', 'mode': 'exact', 'selector': 'ws_dual_tier_case', 'elapsed_ms': 10000},
                {'package': 'oasis7_world_state', 'target_kind': 'lib', 'target_name': 'oasis7_world_state',
                 'variant': 'required-full', 'mode': 'batch', 'selector': '', 'elapsed_ms': 800000},
                {'package': 'oasis7_world_state', 'target_kind': 'lib', 'target_name': 'oasis7_world_state',
                 'variant': 'required-full', 'mode': 'exact', 'selector': 'ws_dual_tier_case', 'elapsed_ms': 700000},
            ],
        }
        def total_est(mod_a_count, full_tier):
            feats = ['test_tier_required', 'test_tier_full'] if full_tier else ['test_tier_required']
            plan = {
                'fast_plan_version': 1, 'execution_profile': 'pr-fast', 'scope': 'targeted',
                'ordinary_artifact_partition_version': 2, 'ordinary_artifact_delivery_version': 2,
                'ordinary_controls_in_rust_baseline_version': 1, 'ordinary_universal_sharding_version': 1,
                'ordinary_clippy_group': 'rust_baseline', 'ordinary_wasm_group': 'rust_baseline',
                'ordinary_partitions': owners, 'groups': ['baseline', 'rust_baseline', 'oasis7_required'],
                'oasis7_required_packages': ['oasis7_chain_runtime', 'oasis7_runtime', 'oasis7_world_state'],
                'oasis7_required_wasm_packages': [], 'test_policy_changed': full_tier,
                'fast_plan_exceptions': [], 'formal_suites': [], 'ordinary_harness_costs': costs,
                'ordinary_execution_contract': {
                    'version': 1, 'mode': 'artifact-v2', 'supports_universal_v2': True,
                    'candidate_container_eligible': True, 'build_container_eligible': True,
                    'host_docker_partitions': [], 'selected_packages': ['oasis7_chain_runtime', 'oasis7_runtime', 'oasis7_world_state'],
                    'artifact_partitions': owners, 'partitions': owners,
                    'logical_harness_aliases': {
                        'oasis7_chain_runtime': 'runtime-tests',
                        'oasis7_runtime': 'required-test-oasis7_runtime-lib-oasis7_runtime',
                        'oasis7_world_state': 'required-test-oasis7_world_state-lib-oasis7_world_state',
                    },
                    'required_wasm_packages': [], 'required_host_docker_wasm_fixtures': [],
                    'deferred_host_docker_wasm_fixtures': [], 'deferred_cases': {}, 'delegated_clippy': [],
                },
            }
            manifest = {
                'scope': 'ordinary', 'execution_plan': plan,
                'binaries': {
                    'runtime-tests': {
                        'package': 'oasis7_chain_runtime', 'target': 'oasis7_chain_runtime', 'target_kind': ['lib'],
                        'variant': 'required', 'ordinary': True, 'test': True, 'default_features': True, 'features': feats,
                        'tests': [f'ch_{i}' for i in range(8)] + sorted(artifacts.load_ordinary_viewer_snapshot_minimum_cases()),
                        'ignored_tests': [],
                    },
                    'required-test-oasis7_runtime-lib-oasis7_runtime': {
                        'package': 'oasis7_runtime', 'target': 'oasis7_runtime', 'target_kind': ['lib'],
                        'variant': 'required', 'ordinary': True, 'test': True, 'default_features': True, 'features': feats,
                        'tests': [f'tests::mod_a::c_{i}' for i in range(mod_a_count)] + [f'rt_light_{i}' for i in range(16)],
                        'ignored_tests': [],
                    },
                    'required-test-oasis7_world_state-lib-oasis7_world_state': {
                        'package': 'oasis7_world_state', 'target': 'oasis7_world_state', 'target_kind': ['lib'],
                        'variant': 'required', 'ordinary': True, 'test': True, 'default_features': True, 'features': feats,
                        'tests': ['ws_dual_tier_case'] + [f'ws_light_{i}' for i in range(16)],
                        'ignored_tests': [],
                    },
                },
            }
            est = {}
            for o in owners:
                buf = io.StringIO()
                with redirect_stdout(buf):
                    artifacts.targeted_ordinary_artifact_entries(manifest, o, plan=plan)
                inv = json.loads([l for l in buf.getvalue().splitlines() if l.startswith('ordinary_partition_inventory=')][-1].split('=', 1)[1])
                est[o] = inv['harness_estimated_ms']
            return est

        est_small = total_est(4, full_tier=False)
        est_large = total_est(30, full_tier=False)
        # Adding 26 fast tests under a filtered module must NOT multiply 60s x 30 = 1800s!
        self.assertLessEqual(abs(sum(est_large.values()) - sum(est_small.values())), 100)
        # pr-fast ignores required-full (total ~200s), whereas full-tier applies required-full (~920s).
        self.assertLess(max(est_small.values()), 100_000)
        est_full = total_est(4, full_tier=True)
        self.assertGreaterEqual(max(est_full.values()), 700_000)

    def test_audit_ordinary_partition_balance_and_runtime_drift_telemetry(self):
        from contextlib import redirect_stdout
        owners = ['native-0', 'native-1', 'native-2', 'native-3']
        snapshot_min = sorted(artifacts.load_ordinary_viewer_snapshot_minimum_cases())
        skewed_costs = {
            'version': 1, 'fallback_ms': 1000,
            'evidence': {'run_id': 1, 'run_attempt': 1, 'source_sha': 'a' * 40, 'tested_sha': 'b' * 40, 'policy_sha': 'c' * 40},
            'harnesses': [
                {'package': 'oasis7_chain_runtime', 'target_kind': 'lib', 'target_name': 'oasis7_chain_runtime',
                 'variant': 'required', 'mode': 'exact', 'selector': 'huge_case_0', 'elapsed_ms': 900000},
            ],
        }
        plan = {
            'fast_plan_version': 1, 'execution_profile': 'pr-fast', 'scope': 'targeted',
            'ordinary_artifact_partition_version': 2, 'ordinary_artifact_delivery_version': 2,
            'ordinary_controls_in_rust_baseline_version': 1, 'ordinary_universal_sharding_version': 1,
            'ordinary_clippy_group': 'rust_baseline', 'ordinary_wasm_group': 'rust_baseline',
            'ordinary_partitions': owners, 'groups': ['baseline', 'rust_baseline', 'oasis7_required'],
            'oasis7_required_packages': ['oasis7_chain_runtime'],
            'oasis7_required_wasm_packages': [], 'test_policy_changed': False,
            'fast_plan_exceptions': [], 'formal_suites': [], 'ordinary_harness_costs': skewed_costs,
            'ordinary_execution_contract': {
                'version': 1, 'mode': 'artifact-v2', 'supports_universal_v2': True,
                'candidate_container_eligible': True, 'build_container_eligible': True,
                'host_docker_partitions': [], 'selected_packages': ['oasis7_chain_runtime'],
                'artifact_partitions': owners, 'partitions': owners,
                'logical_harness_aliases': {'oasis7_chain_runtime': 'runtime-tests'},
                'required_wasm_packages': [], 'required_host_docker_wasm_fixtures': [],
                'deferred_host_docker_wasm_fixtures': [], 'deferred_cases': {}, 'delegated_clippy': [],
            },
        }
        binaries = {
            'runtime-tests': {
                'package': 'oasis7_chain_runtime', 'target': 'oasis7_chain_runtime', 'target_kind': ['lib'],
                'variant': 'required', 'ordinary': True, 'test': True, 'default_features': True,
                'features': ['test_tier_required'], 'path': 'bin/runtime-tests', 'cwd': 'crates/oasis7_chain_runtime',
                'tests': ['huge_case_0'] + [f'ch_{i}' for i in range(8)] + snapshot_min,
                'ignored_tests': [],
            },
        }
        for idx in range(16):
            binaries[f'it-{idx}'] = {
                'package': 'oasis7_chain_runtime', 'target': f'it_{idx}', 'target_kind': ['test'],
                'variant': 'required', 'ordinary': True, 'test': True, 'default_features': True,
                'features': ['test_tier_required'], 'path': f'bin/it-{idx}', 'cwd': 'crates/oasis7_chain_runtime',
                'tests': ['c0'], 'ignored_tests': [],
            }
        manifest = {'scope': 'ordinary', 'execution_plan': plan, 'binaries': binaries}
        audit = artifacts.audit_ordinary_partition_balance(manifest, plan=plan)
        self.assertIn('native-0', audit['starved_owners'])
        self.assertGreater(audit['skew_ratio'], 2.0)

        # Verify execute() emits ordinary_partition_telemetry and flags >=2x & >=30s drifted harnesses.
        telemetry_costs = {
            'version': 1, 'fallback_ms': 1000,
            'evidence': {'run_id': 1, 'run_attempt': 1, 'source_sha': 'a' * 40, 'tested_sha': 'b' * 40, 'policy_sha': 'c' * 40},
            'harnesses': [
                {'package': 'oasis7_chain_runtime', 'target_kind': 'test', 'target_name': 'it_0',
                 'variant': 'required', 'mode': 'batch', 'selector': '', 'elapsed_ms': 20000},
                {'package': 'oasis7_chain_runtime', 'target_kind': 'test', 'target_name': 'it_1',
                 'variant': 'required', 'mode': 'batch', 'selector': '', 'elapsed_ms': 20000},
            ],
        }
        telemetry_plan = dict(plan, ordinary_harness_costs=telemetry_costs)
        telemetry_manifest = {
            'scope': 'ordinary',
            'execution_plan': telemetry_plan,
            'binaries': {
                'runtime-tests': dict(binaries['runtime-tests'], tests=[f'ch_{i}' for i in range(8)] + snapshot_min),
                'it-0': binaries['it-0'],
                'it-1': binaries['it-1'],
            },
        }
        def fake_inline_jobs(jobs, results_path, **kwargs):
            rows = [json.dumps({'test_name': 'malformed_null_elapsed', 'elapsed_seconds': None})]
            for job in jobs:
                elapsed = 65.0 if job['name'] == 'it-0' else 22.0 if job['name'] == 'it-1' else 5.0
                rows.append(json.dumps({
                    'suite': job['suite'], 'test_name': job['name'], 'passed': True,
                    'elapsed_seconds': elapsed, 'cleanup_result': 'clean',
                }))
            results_path.parent.mkdir(parents=True, exist_ok=True)
            with results_path.open('a', encoding='utf-8') as stream:
                stream.write('\n'.join(rows) + '\n')

        with tempfile.TemporaryDirectory() as tmpdir:
            bundle = Path(tmpdir) / 'bundle'
            results_path = Path(tmpdir) / 'results.jsonl'
            results_path.write_text(json.dumps({'test_name': 'stale_prior_run', 'elapsed_seconds': 999.0}) + '\n', encoding='utf-8')
            buf = io.StringIO()
            with patch.object(artifacts, 'load', return_value=(telemetry_manifest, {})), \
                    patch.object(artifacts, 'execute_inline_jobs', side_effect=fake_inline_jobs), \
                    redirect_stdout(buf):
                artifacts.execute(bundle, 'ordinary', results_path, plan=telemetry_plan, ordinary_partition='native-0')
            telemetry_lines = [l for l in buf.getvalue().splitlines() if l.startswith('ordinary_partition_telemetry=')]
            self.assertEqual(len(telemetry_lines), 1)
            payload = json.loads(telemetry_lines[0].split('=', 1)[1])
            self.assertEqual(payload['partition'], 'native-0')
            self.assertLess(payload['actual_slot_ms'], 200_000)
            drifted_names = {item['test_name'] for item in payload['drifted_harnesses']}
            self.assertIn('it-0', drifted_names)
            self.assertNotIn('it-1', drifted_names)

    def test_cumulative_lpt_rebalances_empty_shard_and_guards_single_case_sub_batches(self):
        owners = ['native-0', 'native-1', 'native-2', 'native-3']
        snapshot_min = sorted(artifacts.load_ordinary_viewer_snapshot_minimum_cases())
        costs = {
            'version': 1, 'fallback_ms': 1000,
            'evidence': {'run_id': 1, 'run_attempt': 1, 'source_sha': 'a' * 40, 'tested_sha': 'b' * 40, 'policy_sha': 'c' * 40},
            'harnesses': [
                {'package': 'oasis7_chain_runtime', 'target_kind': 'lib', 'target_name': 'oasis7_chain_runtime',
                 'variant': 'required', 'mode': 'exact', 'selector': 'dominant_chain_case', 'elapsed_ms': 200000},
                {'package': 'oasis7_runtime', 'target_kind': 'lib', 'target_name': 'oasis7_runtime',
                 'variant': 'required', 'mode': 'filter', 'selector': 'tests::all_filtered::', 'elapsed_ms': 40000},
            ],
        }
        for extra_light in (0, 1):
            rt_cases = [f'tests::all_filtered::c_{i}' for i in range(8)] + [f'rt_unfiltered_{i}' for i in range(extra_light)]
            plan = {
                'fast_plan_version': 1, 'execution_profile': 'pr-fast', 'scope': 'targeted',
                'ordinary_artifact_partition_version': 2, 'ordinary_artifact_delivery_version': 2,
                'ordinary_controls_in_rust_baseline_version': 1, 'ordinary_universal_sharding_version': 1,
                'ordinary_clippy_group': 'rust_baseline', 'ordinary_wasm_group': 'rust_baseline',
                'ordinary_partitions': owners, 'groups': ['baseline', 'rust_baseline', 'oasis7_required'],
                'oasis7_required_packages': ['oasis7_chain_runtime', 'oasis7_runtime'],
                'oasis7_required_wasm_packages': [], 'test_policy_changed': False,
                'fast_plan_exceptions': [], 'formal_suites': [], 'ordinary_harness_costs': costs,
                'ordinary_execution_contract': {
                    'version': 1, 'mode': 'artifact-v2', 'supports_universal_v2': True,
                    'candidate_container_eligible': True, 'build_container_eligible': True,
                    'host_docker_partitions': [], 'selected_packages': ['oasis7_chain_runtime', 'oasis7_runtime'],
                    'artifact_partitions': owners, 'partitions': owners,
                    'logical_harness_aliases': {
                        'oasis7_chain_runtime': 'runtime-tests',
                        'oasis7_runtime': 'required-test-oasis7_runtime-lib-oasis7_runtime',
                    },
                    'required_wasm_packages': [], 'required_host_docker_wasm_fixtures': [],
                    'deferred_host_docker_wasm_fixtures': [], 'deferred_cases': {}, 'delegated_clippy': [],
                },
            }
            manifest = {
                'scope': 'ordinary', 'selection': {'suite': 'ordinary'}, 'execution_plan': plan, 'libraries': {},
                'included_binaries': sorted(['runtime-tests', 'required-test-oasis7_runtime-lib-oasis7_runtime', 'viewer']),
                'binaries': {
                    'viewer': {
                        'test': False, 'ordinary': False, 'path': 'bin/viewer', 'sha256': 'c' * 64,
                        'libraries': [], 'tests': [], 'ignored_tests': [],
                    },
                    'runtime-tests': {
                        'package': 'oasis7_chain_runtime', 'target': 'oasis7_chain_runtime', 'target_kind': ['lib'],
                        'variant': 'required', 'ordinary': True, 'test': True, 'default_features': True,
                        'features': ['test_tier_required'], 'path': 'bin/runtime-tests', 'sha256': 'a' * 64, 'libraries': [],
                        'tests': ['dominant_chain_case'] + [f'ch_{i}' for i in range(8)] + snapshot_min,
                        'ignored_tests': [],
                    },
                    'required-test-oasis7_runtime-lib-oasis7_runtime': {
                        'package': 'oasis7_runtime', 'target': 'oasis7_runtime', 'target_kind': ['lib'],
                        'variant': 'required', 'ordinary': True, 'test': True, 'default_features': True,
                        'features': ['test_tier_required'], 'path': 'bin/rt-lib', 'sha256': 'b' * 64, 'libraries': [],
                        'tests': rt_cases, 'ignored_tests': [],
                    },
                },
            }
            with self.subTest(extra_light=extra_light):
                layout, _ = artifacts.ordinary_delivery_layout(manifest, plan)
                self.assertEqual(set(layout['common']), {'runtime-tests', 'required-test-oasis7_runtime-lib-oasis7_runtime', 'viewer'})
                covered_rt = []
                for owner in owners:
                    entries = artifacts.targeted_ordinary_artifact_entries(manifest, owner, plan=plan)
                    rt_entries = [e for e in entries if e['binary'] == 'required-test-oasis7_runtime-lib-oasis7_runtime']
                    self.assertGreaterEqual(len(rt_entries), 1)
                    for e in rt_entries:
                        self.assertGreaterEqual(e['count'], 1)
                        selected = set(rt_cases) - set(e.get('skip', ())) - set(e.get('skip_exact', ()))
                        self.assertEqual(len(selected), e['count'])
                        covered_rt.extend(selected)
                self.assertCountEqual(covered_rt, rt_cases)
                self.assertEqual(len(covered_rt), len(set(covered_rt)))

    def test_v2_delivery_prunes_unused_companions_and_routes_single_consumer_executables_to_owner_shard(self):
        with tempfile.TemporaryDirectory() as tmp:
            troot = Path(tmp)
            pkg_dir = troot / 'crates' / 'oasis7_chain_runtime'
            (pkg_dir / 'tests' / 'suites').mkdir(parents=True)
            (pkg_dir / 'Cargo.toml').write_text(
                '[package]\nname = "oasis7_chain_runtime"\nversion = "0.1.0"\n',
                encoding='utf-8',
            )
            (pkg_dir / 'tests' / 'host_api.rs').write_text(
                '#[path = "suites/sub.rs"]\nmod sub;\n',
                encoding='utf-8',
            )
            (pkg_dir / 'tests' / 'suites' / 'sub.rs').write_text(
                '#[test]\nfn spawns_cli() { let _ = env!("CARGO_BIN_EXE_oasis7_chain_runtime"); let _ = env!("CARGO_BIN_EXE_oasis7_local_server"); }\n',
                encoding='utf-8',
            )
            (pkg_dir / 'tests' / 'cognition.rs').write_text(
                '#[test]\nfn pure_lib_test() {}\n',
                encoding='utf-8',
            )
            cfg = {**json.loads((HERE / 'ci-required-scope.json').read_text(encoding='utf-8')), **json.loads((HERE / 'ci-ordinary-harness-costs.json').read_text(encoding='utf-8'))}
            snapshot_min = sorted(artifacts.load_ordinary_viewer_snapshot_minimum_cases())
            owners = ('native-0', 'native-1', 'native-2', 'native-3')
            plan = {
                'fast_plan_version': 1, 'execution_profile': 'pr-fast', 'scope': 'targeted',
                'ordinary_artifact_partition_version': 2, 'ordinary_artifact_delivery_version': 2,
                'ordinary_controls_in_rust_baseline_version': 1, 'ordinary_universal_sharding_version': 1,
                'ordinary_clippy_group': 'rust_baseline', 'ordinary_wasm_group': 'rust_baseline',
                'ordinary_partitions': list(owners),
                'groups': ['baseline', 'rust_baseline', 'oasis7_required'],
                'oasis7_required_packages': ['oasis7_chain_runtime'],
                'oasis7_required_wasm_packages': [], 'test_policy_changed': False,
                'fast_plan_exceptions': [], 'formal_suites': [],
                'ordinary_harness_costs': cfg['ordinary_harness_costs'],
            }
            binaries = {
                'viewer': {
                    'test': False, 'ordinary': False, 'path': 'bin/viewer', 'sha256': 'c' * 64,
                    'libraries': [], 'tests': [], 'ignored_tests': [],
                },
                'runtime-tests': {
                    'package': 'oasis7_chain_runtime', 'target': 'oasis7_chain_runtime', 'target_kind': ['lib'],
                    'variant': 'required', 'ordinary': True, 'test': True, 'default_features': True,
                    'features': ['test_tier_required'], 'path': 'bin/runtime-tests', 'sha256': 'a' * 64,
                    'libraries': [], 'tests': [f'ch_{i}' for i in range(8)] + snapshot_min, 'ignored_tests': [],
                },
                'required-test-oasis7_chain_runtime-test-host_api': {
                    'package': 'oasis7_chain_runtime', 'target': 'host_api', 'target_kind': ['test'],
                    'variant': 'required', 'ordinary': True, 'test': True, 'default_features': True,
                    'features': ['test_tier_required'], 'path': 'bin/host_api', 'sha256': 'b' * 64,
                    'libraries': [], 'tests': ['sub::spawns_cli'], 'ignored_tests': [],
                    'cwd': 'crates/oasis7_chain_runtime',
                },
                'required-test-oasis7_chain_runtime-test-cognition': {
                    'package': 'oasis7_chain_runtime', 'target': 'cognition', 'target_kind': ['test'],
                    'variant': 'required', 'ordinary': True, 'test': True, 'default_features': True,
                    'features': ['test_tier_required'], 'path': 'bin/cognition', 'sha256': 'd' * 64,
                    'libraries': [], 'tests': ['pure_lib_test'], 'ignored_tests': [],
                    'cwd': 'crates/oasis7_chain_runtime',
                },
                'required-executable-oasis7_chain_runtime-bin-oasis7_chain_runtime': {
                    'package': 'oasis7_chain_runtime', 'target': 'oasis7_chain_runtime', 'target_kind': ['bin'],
                    'variant': 'required', 'ordinary': False, 'test': False, 'path': 'bin/chain-bin',
                    'sha256': 'e' * 64, 'libraries': [], 'tests': [], 'ignored_tests': [],
                    'cwd': 'crates/oasis7_chain_runtime',
                },
                'required-executable-oasis7_chain_runtime-bin-oasis7_local_server': {
                    'package': 'oasis7_chain_runtime', 'target': 'oasis7_local_server', 'target_kind': ['bin'],
                    'variant': 'required', 'ordinary': False, 'test': False, 'path': 'bin/local-server',
                    'sha256': '1' * 64, 'libraries': [], 'tests': [], 'ignored_tests': [],
                    'cwd': 'crates/oasis7_chain_runtime',
                },
                'required-executable-oasis7_chain_runtime-bin-oasis7_unused_companion': {
                    'package': 'oasis7_chain_runtime', 'target': 'oasis7_unused_companion', 'target_kind': ['bin'],
                    'variant': 'required', 'ordinary': False, 'test': False, 'path': 'bin/unused-companion',
                    'sha256': 'f' * 64, 'libraries': [], 'tests': [], 'ignored_tests': [],
                    'cwd': 'crates/oasis7_chain_runtime',
                },
            }
            with patch.object(artifacts, 'ROOT', troot), \
                 patch.object(artifacts, 'snapshot_regressions', return_value=()):
                local_server = 'required-executable-oasis7_chain_runtime-bin-oasis7_local_server'
                missing_local_server = {name: artifact for name, artifact in binaries.items() if name != local_server}
                with self.assertRaisesRegex(ValueError, 'missing Cargo companion.*oasis7_local_server'):
                    artifacts.annotate_ordinary_companion_executables(missing_local_server)
                artifacts.annotate_ordinary_companion_executables(binaries)
                self.assertEqual(
                    binaries['required-test-oasis7_chain_runtime-test-host_api']['cargo_bin_exe_deps'],
                    ['oasis7_chain_runtime', 'oasis7_local_server'],
                )
                self.assertEqual(
                    binaries['required-test-oasis7_chain_runtime-test-cognition']['cargo_bin_exe_deps'],
                    [],
                )
                self.assertTrue(
                    binaries['required-executable-oasis7_chain_runtime-bin-oasis7_unused_companion'].get('unused_companion_executable'),
                )
                self.assertFalse(
                    binaries['required-executable-oasis7_chain_runtime-bin-oasis7_chain_runtime'].get('unused_companion_executable', False),
                )
                manifest = {
                    'scope': 'ordinary', 'selection': {'suite': 'ordinary'},
                    'execution_plan': plan, 'libraries': {}, 'binaries': binaries,
                }
                closure = artifacts.dependency_closure(manifest, {}, 'ordinary')
                self.assertNotIn('required-executable-oasis7_chain_runtime-bin-oasis7_unused_companion', closure)
                self.assertIn('required-executable-oasis7_chain_runtime-bin-oasis7_chain_runtime', closure)
                manifest['included_binaries'] = sorted(closure)
                layout, _ = artifacts.ordinary_delivery_layout(manifest, plan)
                self.assertNotIn('required-executable-oasis7_chain_runtime-bin-oasis7_chain_runtime', layout['common'])
                host_owner = next(
                    o for o in owners
                    if 'required-test-oasis7_chain_runtime-test-host_api' in layout[o]
                )
                self.assertIn('required-executable-oasis7_chain_runtime-bin-oasis7_chain_runtime', layout[host_owner])
                self.assertIn(local_server, layout[host_owner])
                self.assertNotIn(local_server, layout['common'])
                for other in owners:
                    if other != host_owner:
                        self.assertNotIn('required-executable-oasis7_chain_runtime-bin-oasis7_chain_runtime', layout[other])

                # The same Cargo binary can also be the verified Viewer artifact.
                # A separate copy under the ordinary companion name is unnecessary.
                aliased = copy.deepcopy(binaries)
                aliased['viewer'] = aliased.pop(local_server)
                artifacts.annotate_ordinary_companion_executables(aliased)
                self.assertEqual(
                    aliased['required-test-oasis7_chain_runtime-test-host_api']['cargo_bin_exe_deps'],
                    ['oasis7_chain_runtime', 'oasis7_local_server'],
                )
                self.assertFalse(aliased['viewer'].get('unused_companion_executable', False))
                aliased_manifest = {**manifest, 'binaries': aliased}
                aliased_closure = artifacts.dependency_closure(aliased_manifest, {}, 'ordinary')
                self.assertIn('viewer', aliased_closure)
                self.assertNotIn(local_server, aliased_closure)
                aliased_manifest['included_binaries'] = sorted(aliased_closure)
                aliased_layout, _ = artifacts.ordinary_delivery_layout(aliased_manifest, plan)
                self.assertIn('viewer', aliased_layout['common'])

    def test_ordinary_unconditional_test_policy_v1_keeps_required_features_viewer_reuse_and_rejects_forgery(self):
        cfg = {**json.loads((HERE / 'ci-required-scope.json').read_text(encoding='utf-8')), **json.loads((HERE / 'ci-ordinary-harness-costs.json').read_text(encoding='utf-8'))}
        exc = 'test execution policy changed; full features and independent retirement review required'
        base_plan = {
            'fast_plan_version': 1,
            'execution_profile': 'pr-fast',
            'scope': 'targeted',
            'groups': ['baseline', 'rust_baseline', 'oasis7_required'],
            'oasis7_required_packages': ['oasis7_runtime', 'oasis7_runtime_host'],
            'oasis7_required_wasm_packages': [],
            'test_policy_changed': True,
            'test_policy_paths': ['crates/oasis7_runtime/src/tests.rs'],
            'fast_plan_exceptions': [exc],
            'formal_suites': [],
            'formal_shards': [],
            'formal_full_profiles_only_version': 1,
            'formal_deferred_ordinary_cases': {},
            'ordinary_artifact_partition_version': 2,
            'ordinary_artifact_delivery_version': 2,
            'ordinary_universal_sharding_version': 1,
            'ordinary_unconditional_test_policy_version': 1,
            'ordinary_controls_in_rust_baseline_version': 1,
            'ordinary_clippy_group': 'rust_baseline',
            'ordinary_wasm_group': 'rust_baseline',
            'ordinary_partitions': ['native-0', 'native-1', 'native-2', 'native-3'],
            'ordinary_harness_costs': cfg['ordinary_harness_costs'],
            'risk_test_inventory_version': 1,
            'ordinary_risk_targets': cfg['ordinary_scale_contract']['targets'],
            'ordinary_execution_contract': {
                'version': 1,
                'mode': 'artifact-v2',
                'supports_universal_v2': True,
                'candidate_container_eligible': True,
                'build_container_eligible': True,
                'host_docker_partitions': [],
                'selected_packages': ['oasis7_runtime', 'oasis7_runtime_host'],
                'artifact_partitions': ['native-0', 'native-1', 'native-2', 'native-3'],
                'partitions': ['native-0', 'native-1', 'native-2', 'native-3'],
                'logical_harness_aliases': {'oasis7_runtime': 'oasis7-runtime-lib'},
                'required_wasm_packages': [],
                'required_host_docker_wasm_fixtures': [],
                'deferred_host_docker_wasm_fixtures': [],
                'deferred_cases': {},
                'delegated_clippy': [],
            },
        }
        validated = artifacts.fast_plan(base_plan)
        self.assertIsNotNone(validated)
        self.assertEqual(artifacts._policy_expanded_packages(base_plan), frozenset())
        feats = artifacts.package_features(base_plan['oasis7_required_packages'], base_plan)
        self.assertIn('oasis7_runtime/test_tier_required', feats)
        self.assertNotIn('oasis7_runtime/test_tier_full', feats)
        self.assertNotIn('oasis7_runtime/wasmtime', feats)
        self.assertIn('oasis7_runtime_host/test_tier_required', feats)
        self.assertNotIn('oasis7_runtime_host/test_tier_full', feats)
        self.assertNotIn('oasis7_runtime_host/viewer_live_integration', feats)
        # Scale risk supplement remains intact instead of being dropped as "already expanded".
        self.assertEqual(
            artifacts.ordinary_risk_supplements(base_plan),
            cfg['ordinary_scale_contract']['targets'],
        )
        self.assertTrue(artifacts.reuse_ordinary_viewer_snapshot(base_plan))
        self.assertFalse(artifacts._is_full_tier_ordinary_binary({'package': 'oasis7_runtime'}, base_plan))
        self.assertFalse(artifacts._ordinary_runtime_full_requires_host_docker(base_plan))
        self.assertEqual(
            artifacts.ordinary_harness_timeout_seconds(
                base_plan, 'native-3', {'package': 'oasis7_runtime', 'target_kind': ['lib']}
            ),
            artifacts.ORDINARY_FAST_NATIVE_HARNESS_TIMEOUT_SECONDS,
        )

        # Compact 2-shard layout is accepted under ordinary_dynamic_partition_version=1 + unconditional test policy.
        compact = copy.deepcopy(base_plan)
        compact['oasis7_required_packages'] = ['oasis7_formal_protocol', 'oasis7_consensus', 'oasis7_cas']
        compact['test_policy_paths'] = ['crates/oasis7_formal_protocol/src/lib.rs']
        compact['ordinary_dynamic_partition_version'] = 1
        compact['ordinary_partitions'] = ['native-0', 'native-1']
        compact['ordinary_execution_contract']['selected_packages'] = sorted(compact['oasis7_required_packages'])
        compact['ordinary_execution_contract']['artifact_partitions'] = ['native-0', 'native-1']
        compact['ordinary_execution_contract']['partitions'] = ['native-0', 'native-1']
        del compact['risk_test_inventory_version']
        del compact['ordinary_risk_targets']
        self.assertIsNotNone(artifacts.fast_plan(compact))
        self.assertEqual(
            artifacts.targeted_ordinary_artifact_partitions(compact),
            artifacts.COMPACT_TARGETED_ORDINARY_ARTIFACT_PARTITIONS,
        )

        # Forged or malformed plans fail closed in validate_unconditional_test_policy_capability.
        bad_mutations = [
            {'ordinary_unconditional_test_policy_version': 2},
            {'ordinary_unconditional_test_policy_version': True},
            {'scope': 'full'},
            {'execution_profile': 'periodic-full'},
            {'test_policy_changed': False},
            {'fast_plan_exceptions': []},
            {'fast_plan_exceptions': [exc, 'shared control or uncertain impact; original necessary groups retained']},
            {'test_policy_paths': []},
            {'test_policy_paths': ['crates/oasis7_runtime/Cargo.toml']},
            {'test_policy_paths': ['crates/oasis7_runtime/build.rs']},
            {'test_policy_paths': ['../crates/oasis7_runtime/src/tests.rs']},
            {'ordinary_execution': 'inline'},
            {'ordinary_fast_targets': []},
        ]
        for mut in bad_mutations:
            forged = copy.deepcopy(base_plan)
            forged.update(mut)
            with self.subTest(mut=mut), self.assertRaisesRegex(
                ValueError, 'invalid ordinary unconditional test policy capability'
            ):
                artifacts.fast_plan(forged)

        with patch.object(artifacts, '_load_scope_config', return_value={}):
            with self.assertRaisesRegex(ValueError, 'invalid ordinary unconditional test policy capability'):
                artifacts.fast_plan(base_plan)


class OrdinaryRequiredTierLockArtifactTests(unittest.TestCase):
    @staticmethod
    def selection(packages=('oasis7_viewer_codec',)):
        return dict(
            fast_plan_version=1,
            execution_profile='pr-fast',
            scope='targeted',
            groups=['baseline', 'oasis7_required'],
            oasis7_required_packages=list(packages),
            oasis7_required_wasm_packages=[p for p in packages if p in artifacts.PORTABLE_REQUIRED_PACKAGES],
            formal_suites=[],
            test_policy_changed=False,
            architecture=dict(source='source', tested='tested'),
        )

    def test_ordinary_required_tier_lock_rejects_direct_and_transitive_test_tier_full_artifacts(self):
        plan = dict(self.selection(('oasis7_runtime',)), ordinary_required_tier_lock_version=1,
                    test_policy_changed=True, test_policy_paths=['crates/oasis7_runtime/src/lib.rs'],
                    test_tier_downgrade_paths=['crates/oasis7_runtime/src/lib.rs'])
        self.assertIsNotNone(artifacts.fast_plan(plan))
        for bad_mut in (
            {'ordinary_required_tier_lock_version': 2},
            {'ordinary_required_tier_lock_version': True},
            {'execution_profile': 'periodic-full', 'scope': 'explicit-full'},
            {'test_tier_downgrade_paths': []},
            {'test_tier_downgrade_paths': ['crates/other/src/lib.rs']},
            {'test_policy_changed': False},
        ):
            with self.subTest(bad_mut=bad_mut), self.assertRaisesRegex(
                ValueError, 'invalid ordinary required tier lock capability'
            ):
                artifacts.fast_plan(dict(plan, **bad_mut))

        clean_manifest = {
            'scope': 'ordinary',
            'execution_plan': plan,
            'binaries': {
                'oasis7-runtime-lib': {
                    'package': 'oasis7_runtime',
                    'target': 'oasis7_runtime',
                    'target_kind': ['lib'],
                    'variant': 'required',
                    'ordinary': True,
                    'test': True,
                    'features': ['default', 'test_tier_required'],
                    'requested_features': ['oasis7_runtime/test_tier_required'],
                },
                'required-risk-0': {
                    'package': 'oasis7_runtime',
                    'target': 'incremental_full_scales',
                    'target_kind': ['test'],
                    'variant': 'required-risk-0',
                    'ordinary': True,
                    'test': True,
                    'features': ['default', 'test_tier_required', 'test_tier_full'],
                    'requested_features': ['test_tier_full'],
                },
            },
        }
        artifacts.validate_ordinary_required_tier_features(clean_manifest, plan)

        leaked_resolved = copy.deepcopy(clean_manifest)
        leaked_resolved['binaries']['oasis7-runtime-lib']['features'].append('test_tier_full')
        with self.assertRaisesRegex(ValueError, 'leaked test_tier_full in features'):
            artifacts.validate_ordinary_required_tier_features(leaked_resolved, plan)

        leaked_requested = copy.deepcopy(clean_manifest)
        leaked_requested['binaries']['oasis7-runtime-lib']['requested_features'].append('oasis7_runtime/test_tier_full')
        with self.assertRaisesRegex(ValueError, 'leaked test_tier_full in requested_features'):
            artifacts.validate_ordinary_required_tier_features(leaked_requested, plan)


    def test_artifact_commands_require_policy_release_even_with_matching_capabilities(self):
        def install(path, version):
            path.parent.mkdir(parents=True, exist_ok=True)
            replacement = path.with_suffix('.new')
            replacement.write_text(
                '#!/bin/sh\ncase "$1" in\n'
                f'--version) echo "oasis7-ci {version}";;\n'
                'execute-lane) echo "execute-lane requires a subcommand" >&2; exit 2;;\n'
                'test-bundle) exit 0;;\n'
                'cache-archive) echo "--root <dir> is required" >&2; exit 2;;\n'
                '*) exit 1;;\nesac\n',
                encoding='utf-8',
            )
            replacement.chmod(0o755)
            replacement.replace(path)

        with tempfile.TemporaryDirectory() as tmp, ExitStack() as stack:
            root = Path(tmp)
            policy = '9.8.7'
            explicit = root / 'oasis7-ci'
            on_path = root / 'bin' / 'oasis7-ci'
            install(on_path, '1.3.0')
            stack.callback(os.chdir, Path.cwd())
            os.chdir(root)
            fallback = root / f'oasis7-ci-{policy}-{artifacts._REAL_GETUID()}/release/oasis7-ci'
            install(explicit, '1.3.0')
            install(fallback, policy)
            stack.enter_context(patch.dict(os.environ, OASIS7_CI_BIN='./oasis7-ci', RUNNER_TEMP=tmp,
                                          PATH=str(on_path.parent) + os.pathsep + os.environ['PATH']))
            stack.enter_context(patch.object(artifacts, '_policy_ci_version', return_value=policy))
            stack.enter_context(patch.dict(artifacts._OASIS7_CI_BIN_CACHE, clear=True))
            stack.enter_context(patch.dict(artifacts._TEST_BUNDLE_BIN_CACHE, clear=True))
            self.assertTrue(artifacts._is_usable_oasis7_ci_bin(explicit))
            self.assertTrue(artifacts._is_usable_test_bundle_bin(explicit))
            for resolve in (artifacts._resolve_oasis7_ci_bin, artifacts._resolve_test_bundle_bin):
                self.assertEqual(resolve(), fallback)
            # Reusing a pathname must not preserve a stale version decision.
            install(explicit, policy)
            install(fallback, '1.4.0')
            for resolve in (artifacts._resolve_oasis7_ci_bin, artifacts._resolve_test_bundle_bin):
                self.assertEqual(resolve(), explicit)

    def test_resolve_oasis7_ci_bin_rejects_legacy_binaries_without_execute_lane(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            legacy_bin = root / 'oasis7-ci-legacy'
            legacy_bin.write_text(
                "#!/usr/bin/env bash\n"
                "echo \"error: unknown subcommand 'execute-lane'\" >&2\n"
                "echo \"  oasis7-ci verify-gate (--plan <json>|--plan-file <path>)\" >&2\n"
                "exit 2\n",
                encoding='utf-8',
            )
            legacy_bin.chmod(0o755)
            self.assertFalse(artifacts._is_usable_oasis7_ci_bin(legacy_bin))

            capable_bin = root / 'oasis7-ci-capable'
            capable_bin.write_text(
                "#!/usr/bin/env bash\n"
                "echo \"ci-execute-lane: execute-lane requires a subcommand: formal-plan | shards | required-args\" >&2\n"
                "exit 2\n",
                encoding='utf-8',
            )
            capable_bin.chmod(0o755)
            self.assertTrue(artifacts._is_usable_oasis7_ci_bin(capable_bin))

            fallback_bin = root / 'oasis7-ci-1.4.0'
            fallback_bin.write_text('#!/usr/bin/env bash\nexit 0\n', encoding='utf-8')
            fallback_bin.chmod(0o755)

            probed = []
            orig_usable = artifacts._is_usable_oasis7_ci_bin
            orig_fallback = artifacts._resolve_test_bundle_bin
            orig_env = os.environ.get('OASIS7_CI_BIN')
            saved_cache = dict(artifacts._OASIS7_CI_BIN_CACHE)
            try:
                os.environ['OASIS7_CI_BIN'] = str(legacy_bin)
                artifacts._OASIS7_CI_BIN_CACHE.clear()

                def record_usable(cand: Path) -> bool:
                    probed.append(str(cand))
                    if cand == legacy_bin:
                        return orig_usable(cand)
                    return False

                artifacts._is_usable_oasis7_ci_bin = record_usable
                artifacts._resolve_test_bundle_bin = lambda: fallback_bin
                resolved = artifacts._resolve_oasis7_ci_bin()
                self.assertEqual(resolved, fallback_bin)
                expected_ver = artifacts._policy_ci_version([artifacts._SCRIPT_REPO_ROOT])
                self.assertNotIn('/opt/oasis7-ci/1.4.0/bin/oasis7-ci', probed)
                self.assertNotIn('/opt/oasis7-ci/1.3.0/bin/oasis7-ci', probed)
                self.assertNotIn('/opt/oasis7-ci/1.2.0/bin/oasis7-ci', probed)
                self.assertNotIn('/opt/oasis7-ci/1.1.0/bin/oasis7-ci', probed)
                self.assertIn(f'/opt/oasis7-ci/{expected_ver}/bin/oasis7-ci', probed)
            finally:
                artifacts._is_usable_oasis7_ci_bin = orig_usable
                artifacts._resolve_test_bundle_bin = orig_fallback
                artifacts._OASIS7_CI_BIN_CACHE.clear()
                artifacts._OASIS7_CI_BIN_CACHE.update(saved_cache)
                if orig_env is None:
                    os.environ.pop('OASIS7_CI_BIN', None)
                else:
                    os.environ['OASIS7_CI_BIN'] = orig_env



    def test_annotate_ordinary_companion_executables_preserves_wasm_worker_exclusion(self):
        worker_logical = artifacts._WASM_WORKER_LOGICAL
        self.assertTrue(worker_logical)
        binaries = {
            worker_logical: {
                'package': 'oasis7_wasm_executor',
                'target': 'oasis7-wasm-worker',
                'target_kind': ['bin'],
                'cwd': 'crates/oasis7_wasm_executor',
                'ordinary': False,
                'test': False,
            },
            'required-executable-oasis7_wasm_executor-bin-unused_helper': {
                'package': 'oasis7_wasm_executor',
                'target': 'unused_helper',
                'target_kind': ['bin'],
                'cwd': 'crates/oasis7_wasm_executor',
                'ordinary': False,
                'test': False,
            },
        }
        artifacts.annotate_ordinary_companion_executables(binaries)
        self.assertNotIn('unused_companion_executable', binaries[worker_logical])
        self.assertTrue(binaries['required-executable-oasis7_wasm_executor-bin-unused_helper'].get('unused_companion_executable'))


if __name__ == '__main__':
    unittest.main()
