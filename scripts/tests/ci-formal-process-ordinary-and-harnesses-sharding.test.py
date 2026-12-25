import unittest.mock
#!/usr/bin/env python3
"""Full-fast batching and ordinary candidate sharding/slow-tail regressions split from ci-formal-process-ordinary-and-harnesses.test.py (#10247)."""
import copy
from contextlib import ExitStack, redirect_stdout
import io
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import patch

_BASE_PATH = Path(__file__).with_name("ci-formal-process-ordinary-and-harnesses.test.py").resolve()
_base = sys.modules.get("ci_formal_process_oh_active_base") or next(
    (m for m in list(sys.modules.values())
     if getattr(m, "__file__", None) and Path(m.__file__).resolve() == _BASE_PATH),
    None,
)
if _base is None:
    _BASE_SPEC = importlib.util.spec_from_file_location("ci_formal_process_ordinary_harnesses_base", _BASE_PATH)
    _base = importlib.util.module_from_spec(_BASE_SPEC)
    sys.modules["ci_formal_process_ordinary_harnesses_base"] = _base
    _BASE_SPEC.loader.exec_module(_base)

for _k, _v in list(_base.__dict__.items()):
    if not _k.startswith("__"):
        globals().setdefault(_k, _v)


def load_tests(loader, tests, pattern):
    suite = unittest.TestSuite()
    for _cls in list(globals().values()):
        if isinstance(_cls, type) and issubclass(_cls, unittest.TestCase) and _cls is not unittest.TestCase and _cls.__module__ == __name__:
            suite.addTests(loader.loadTestsFromTestCase(_cls))
    return suite


class FullFastBatchTests(unittest.TestCase):
    def trio(self):
        return [fast_target(package='oasis7_runtime', target_name=name, cases=['common'])
                for name in ('pr_fast_runtime', 'pr_fast_incremental')] + [
                    fast_target(package='oasis7_runtime', target_kind='lib',
                                target_name='oasis7_runtime', cases=['fast_only'])]

    def variants(self, targets, prefix='required-full-fast-'):
        variants = artifacts.target_build_variants(targets, prefix)
        return variants, {v[0]: spec for v, spec in zip(variants, targets)}

    def test_exact_trio_preserves_ordinals_and_falls_back_without_metadata_proof(self):
        trio = self.trio()
        targets = [fast_target(target_name='other'), *trio, fast_target(target_name='last')]
        serial, specs = self.variants(targets)
        metadata = [{'name': trio[0]['package'], 'targets': [
            {'kind': [spec['target_kind']], 'name': spec['target_name']} for spec in trio]}]
        batched, members = artifacts.batch_full_fast(serial, specs, packages=metadata)
        self.assertEqual([v[0] for v in batched],
                         ['required-full-fast-0', 'required-full-fast-1', 'required-full-fast-4'])
        self.assertEqual(batched[1][1],
            ['test', '-p', 'oasis7_runtime', '--test', 'pr_fast_runtime', '--test',
             'pr_fast_incremental', '--lib', '--no-default-features', '--features',
             'test_tier_required', '--no-run'])
        self.assertEqual(list(members['required-full-fast-1']), list(specs)[1:4])
        for unproved in ([], metadata * 2, [{'name': trio[0]['package'], 'targets': []}],
                         [{'name': trio[0]['package'], 'targets': metadata[0]['targets'] + [
                             {'kind': ['bin'], 'name': 'side'}]}]):
            self.assertEqual(artifacts.batch_full_fast(serial, specs, packages=unproved), (serial, {}))
        for changed in ([trio[0], trio[1] | {'features': []}, trio[2]],
                        [*trio[:2], trio[2] | {'default_features': True}],
                        [trio[0], fast_target(target_name='other'), *trio[1:]],
                        trio[:2], [trio[0], trio[0], trio[2]]):
            variants, inventory = self.variants(changed)
            self.assertEqual(artifacts.batch_full_fast(variants, inventory, packages=metadata), (variants, {}))
        variants, inventory = self.variants(trio, 'required-risk-')
        self.assertEqual(artifacts.batch_full_fast(variants, inventory, packages=metadata), (variants, {}))
        with patch.object(artifacts.subprocess, 'run', side_effect=subprocess.TimeoutExpired('cargo', 30)):
            self.assertEqual(artifacts.batch_full_fast(serial, specs), (serial, {}))

    def test_real_cargo_serial_and_batch_keep_full_harness_inventory(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            member = root / 'runtime'
            (member / 'src').mkdir(parents=True)
            (member / 'tests').mkdir()
            (root / 'Cargo.toml').write_text('[workspace]\nmembers=["runtime"]\nresolver="2"\n')
            (member / 'Cargo.toml').write_text(
                '[package]\nname="oasis7_runtime"\nversion="0.1.0"\nedition="2021"\n'
                '[features]\ndefault=[]\ntest_tier_required=[]\n')
            (member / 'src/lib.rs').write_text(
                '#[test] fn common() {}\n'
                '#[cfg(feature="default")] #[test] fn original_only() {}\n'
                '#[cfg(not(feature="default"))] #[test] fn fast_only() {}\n'
                '#[test] #[ignore] fn ignored() {}\n')
            (member / 'build.rs').write_text('fn main() {}\n')
            for spec in self.trio()[:2]:
                (member / 'tests' / (spec['target_name'] + '.rs')).write_text(
                    '#[test] fn common() {}\n#[test] fn additional() {}\n')
            config = root / 'scripts/ci-formal-process-suites.json'
            config.parent.mkdir()
            config.write_text('{}')
            subprocess.run(['cargo', 'generate-lockfile', '--offline'], cwd=root, check=True)
            for command in (['git', 'init', '-q'], ['git', 'add', '.'],
                            ['git', '-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid',
                             'commit', '-qm', 'fixture']):
                subprocess.run(command, cwd=root, check=True, capture_output=True)
            sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=root, text=True).strip()
            plan = fast_target_selection(self.trio(), full=True)
            plan.update(oasis7_required_packages=['oasis7_runtime'], oasis7_required_wasm_packages=[],
                        architecture=dict(source=sha, tested=sha))
            with patch.object(artifacts, 'ROOT', root), patch.object(artifacts, 'CONFIG', config), \
                 patch.object(artifacts, 'required_packages', return_value=['oasis7_runtime']), \
                 patch.dict(os.environ, SOURCE_SHA=sha):
                serial, batched = root / 'serial', root / 'batched'
                with patch.object(artifacts, 'batch_full_fast', side_effect=lambda v, s: (v, {})):
                    artifacts.build(serial, 'ordinary', plan=plan)
                trusted = artifacts.build_environment('ordinary') | OrdinaryRuntimeLibtestBuildTests.standard_trusted
                with patch.object(artifacts, 'build_environment', return_value=trusted), \
                     redirect_stdout(io.StringIO()) as log:
                    artifacts.build(batched, 'ordinary', plan=plan)
                rows = [json.loads(line.split('=', 1)[1]) for line in log.getvalue().splitlines()
                        if line.startswith('ordinary_runtime_libtest_memory=')]
                mixed = [row for row in rows if row['variant'] == 'required-full-fast-0']
                self.assertEqual([row['phase'] for row in mixed], ['before', 'after'])
                self.assertEqual(mixed[-1]['cargo_build_jobs'], 1)
                self.assertEqual(mixed[-1]['exit_code'], 0)
                before, after = [json.loads((bundle / 'manifest.json').read_text())
                                 for bundle in (serial, batched)]
                fields = ('package', 'target_kind', 'target', 'variant', 'features',
                          'requested_features', 'default_features', 'test', 'ordinary',
                          'tests', 'ignored_tests', 'test_list_sha256')
                def inventory(manifest):
                    return {name: {key: item.get(key) for key in fields}
                            for name, item in manifest['binaries'].items()}
                self.assertEqual(inventory(before), inventory(after))
                self.assertEqual(len([v for v in before['build_timings']
                                      if v['variant'].startswith('required-full-fast-')]), 3)
                combined = [v for v in after['build_timings']
                            if v['variant'].startswith('required-full-fast-')]
                self.assertEqual(len(combined), 1)
                self.assertEqual(combined[0]['target_variants'],
                                 ['required-full-fast-0', 'required-full-fast-1', 'required-full-fast-2'])
                archive_path = root / 'ordinary.tar.gz'
                consumer = root / 'consumer'
                artifacts.pack(batched, archive_path, suite='ordinary', plan=plan)
                with tarfile.open(archive_path) as archive:
                    archive.extractall(consumer, filter='data')
                results = root / 'results.jsonl'
                artifacts.execute(consumer, 'ordinary', results, plan=plan)
                records = [json.loads(line) for line in results.read_text().splitlines()]
                self.assertTrue(records)
                self.assertTrue(all(record['passed'] for record in records))

class OrdinaryCandidateShardingAndSlowTailTests(unittest.TestCase):
    def test_inline_runtime_fast_libtest_bounds_cargo_without_changing_other_builds(self):
        env = {'GITHUB_JOB': 'oasis7-required', 'ORDINARY_PARTITION': 'all',
               'ImageOS': 'ubuntu24', 'ORDINARY_BUILD_IMAGE': 'sha256:ordinary-image'}
        args = ['test', '-p', 'oasis7_runtime', '--lib', '--no-default-features', '--no-run']

        def limited(command=args, context=env, variant='required-fast-0'):
            return artifacts.limit_ordinary_runtime_libtest_jobs(
                'ordinary', command, [], context, variant=variant)

        self.assertTrue(limited())
        with ExitStack() as stack:
            bounded, policy = artifacts.ordinary_runtime_compiler_environment(env, stack, args=args)
        self.assertEqual(policy, 'serial_inline_runtime_libtest')
        self.assertEqual(bounded, {**env, 'CARGO_BUILD_JOBS': '1'})
        self.assertNotIn('CARGO_BUILD_JOBS', env)
        self.assertFalse(limited(args + ['--jobs=2']))
        self.assertFalse(limited(['test', '-p', 'oasis7_chain_runtime', '--lib']))
        self.assertFalse(limited(context={**env, 'ORDINARY_PARTITION': 'native-0'}))
        self.assertFalse(limited(variant='required'))

        for package, jobs, image in [
            ('oasis7_runtime', '1', True), ('oasis7_runtime', '1', False),
            ('oasis7_chain_runtime', '4', True), ('oasis7_chain_runtime', '4', False),
        ]:
            with self.subTest(package=package, image=image):
                target = fast_target(package=package, target_kind='lib', target_name=package,
                                     features=[], cases=['world::tests::example'])
                plan = fast_target_selection([target])
                plan['oasis7_required_packages'] = [package]
                plan['oasis7_required_wasm_packages'] = []
                # Exercise the real inventory, partition and variant selection through Cargo dispatch.
                with tempfile.TemporaryDirectory() as work, \
                     patch.dict(os.environ, env | {'CARGO_BUILD_JOBS': '4', 'SOURCE_SHA': 'source'}), \
                     patch.object(artifacts, 'output', return_value='tested'), \
                     patch.object(artifacts.subprocess, 'run') as prewarm, \
                     patch.object(artifacts.subprocess, 'Popen') as popen, redirect_stdout(io.StringIO()):
                    if not image:
                        os.environ.pop('ORDINARY_BUILD_IMAGE', None)
                    # ci-tests.sh omits --ordinary-partition for the all partition.
                    child = popen.return_value.__enter__.return_value
                    child.stdout = ()
                    child.wait.return_value = child.returncode = 73
                    with self.assertRaisesRegex(RuntimeError, 'build failed: required-fast-0'):
                        artifacts.build(Path(work) / 'bundle', 'ordinary', plan=plan)
                    prewarm.assert_not_called()
                    popen.assert_called_once()
                    self.assertEqual(popen.call_args.kwargs['env']['CARGO_BUILD_JOBS'], jobs)
                    self.assertEqual(os.environ['CARGO_BUILD_JOBS'], '4')
                    self.assertIn('--no-default-features', popen.call_args.args[0])
                    self.assertIn(package, popen.call_args.args[0])

    def test_workspace_candidate_compiler_environment_bounds_non_runtime_to_two_jobs(self):
        rt_pkg = artifacts._DEFAULT_SCOPE_CONFIG['ordinary_runtime_observer_package']
        chain_pkg = artifacts._PRIMARY_RUNTIME_PACKAGE
        ws_env = {
            'GITHUB_JOB': 'oasis7-test-build-candidate-workspace',
            'ORDINARY_RUNTIME_LIBTEST_STANDARD_RUNNER': 'true',
            'ORDINARY_BUILD_IMAGE': 'sha256:ordinary-image',
            'OASIS7_FORBID_ORDINARY_DOCKER_WASM': '1',
        }
        self.assertTrue(artifacts.limit_ordinary_runtime_libtest_jobs(
            'ordinary', ['test', '-p', chain_pkg, '--tests', '--no-run'],
            [f'{chain_pkg}/test_tier_required'], ws_env))
        with ExitStack() as stack:
            bounded, policy = artifacts.ordinary_runtime_compiler_environment(
                ws_env, stack, args=['test', '-p', chain_pkg, '--tests', '--no-run'])
            self.assertEqual(policy, 'bounded_candidate_workspace_libtest')
            self.assertEqual(bounded['CARGO_BUILD_JOBS'], '2')
            self.assertNotIn('RUSTC_WRAPPER', bounded)

            capped, policy = artifacts.ordinary_runtime_compiler_environment(
                {**ws_env, 'CARGO_BUILD_JOBS': '1'}, stack,
                args=['test', '-p', chain_pkg, '--tests', '--no-run'])
            self.assertEqual(policy, 'serial_candidate_runtime_libtest')
            self.assertEqual(capped['CARGO_BUILD_JOBS'], '1')

            rt_serial, policy = artifacts.ordinary_runtime_compiler_environment(
                ws_env, stack, args=['test', '-p', rt_pkg, '--tests', '--no-run'])
            self.assertEqual(policy, 'serial_candidate_runtime_libtest')
            self.assertEqual(rt_serial['CARGO_BUILD_JOBS'], '1')

            omitted_serial, policy = artifacts.ordinary_runtime_compiler_environment(ws_env, stack)
            self.assertEqual(policy, 'serial_candidate_runtime_libtest')
            self.assertEqual(omitted_serial['CARGO_BUILD_JOBS'], '1')

            cand_env = {**ws_env, 'GITHUB_JOB': 'oasis7-test-build-candidate'}
            with unittest.mock.patch.object(artifacts, '_candidate_runtime_parallel_memory_available', return_value=False):
                cand_16g, policy = artifacts.ordinary_runtime_compiler_environment(
                    cand_env, stack, args=['test', '-p', rt_pkg, '--tests', '--no-run'])
                self.assertEqual(policy, 'serial_candidate_runtime_libtest')
                self.assertEqual(cand_16g['CARGO_BUILD_JOBS'], '1')

            with unittest.mock.patch.object(artifacts, '_candidate_runtime_parallel_memory_available', return_value=True):
                cand_bounded, policy = artifacts.ordinary_runtime_compiler_environment(
                    cand_env, stack, args=['test', '-p', rt_pkg, '--tests', '--no-run'])
                self.assertEqual(policy, 'bounded_candidate_runtime_libtest')
                self.assertEqual(cand_bounded['CARGO_BUILD_JOBS'], '2')
                self.assertNotIn('RUSTC_WRAPPER', cand_bounded)

                cand_capped, policy = artifacts.ordinary_runtime_compiler_environment(
                    {**cand_env, 'CARGO_BUILD_JOBS': '1'}, stack,
                    args=['test', '-p', rt_pkg, '--tests', '--no-run'])
                self.assertEqual(policy, 'serial_candidate_runtime_libtest')
                self.assertEqual(cand_capped['CARGO_BUILD_JOBS'], '1')

            cand_multi, policy = artifacts.ordinary_runtime_compiler_environment(
                cand_env, stack,
                args=['test', '-p', rt_pkg, '-p', chain_pkg, '--tests', '--no-run'])
            self.assertEqual(policy, 'serial_candidate_runtime_libtest')
            self.assertEqual(cand_multi['CARGO_BUILD_JOBS'], '1')

            cand_omitted, policy = artifacts.ordinary_runtime_compiler_environment(cand_env, stack)
            self.assertEqual(policy, 'serial_candidate_runtime_libtest')
            self.assertEqual(cand_omitted['CARGO_BUILD_JOBS'], '1')

            with unittest.mock.patch.object(artifacts, '_candidate_runtime_parallel_memory_available', return_value=False):
                cand_chain, policy = artifacts.ordinary_runtime_compiler_environment(
                    cand_env, stack,
                    args=['test', '-p', 'oasis7_chain_node_ops', '-p', chain_pkg, '--tests', '--no-run'])
                self.assertEqual(policy, 'bounded_candidate_workspace_libtest')
                self.assertEqual(cand_chain['CARGO_BUILD_JOBS'], '2')
                self.assertNotIn('RUSTC_WRAPPER', cand_chain)

                cand_chain_capped, policy = artifacts.ordinary_runtime_compiler_environment(
                    {**cand_env, 'CARGO_BUILD_JOBS': '1'}, stack,
                    args=['test', '-p', chain_pkg, '--tests', '--no-run'])
                self.assertEqual(policy, 'serial_candidate_runtime_libtest')
                self.assertEqual(cand_chain_capped['CARGO_BUILD_JOBS'], '1')

    def test_candidate_shards_build_pack_merge_parity_and_fail_closed_guards(self):
        rt_pkg = artifacts._DEFAULT_SCOPE_CONFIG['ordinary_runtime_observer_package']
        chain_pkg = artifacts._PRIMARY_RUNTIME_PACKAGE
        viewer_spec = artifacts._DEFAULT_SCOPE_CONFIG['artifact_build_contracts']['viewer_binary']
        viewer_pkg, viewer_bin = viewer_spec['package'], viewer_spec['bin']
        with tempfile.TemporaryDirectory(prefix='o7-cand-shard-') as tmp:
            root = Path(tmp).resolve()
            pkgs = sorted({rt_pkg, chain_pkg, viewer_pkg, 'shared_inc'})
            (root / 'Cargo.toml').write_text(
                '[workspace]\nresolver = "2"\nmembers = ['
                + ', '.join(f'"{p}"' for p in pkgs)
                + ']\n'
            )
            (root / 'shared_inc/src').mkdir(parents=True)
            (root / 'shared_inc/Cargo.toml').write_text(
                '[package]\nname = "shared_inc"\nversion = "0.1.0"\nedition = "2021"\n'
                '[features]\ndefault = []\ntest_support = []\n'
            )
            (root / 'shared_inc/src/lib.rs').write_text(
                '#[cfg(feature = "test_support")]\npub fn helper() -> u32 { 7 }\n'
                'pub fn base() -> u32 { 1 }\n'
            )
            (root / rt_pkg / 'src').mkdir(parents=True)
            (root / rt_pkg / 'tests').mkdir(parents=True)
            (root / rt_pkg / 'Cargo.toml').write_text(
                f'[package]\nname = "{rt_pkg}"\nversion = "0.1.0"\nedition = "2021"\n'
                '[dependencies]\nshared_inc = { path = "../shared_inc" }\n'
                '[features]\ndefault = []\ntest_support = ["shared_inc/test_support"]\ntest_tier_required = []\n'
            )
            (root / rt_pkg / 'src/lib.rs').write_text(
                'pub fn rt_val() -> u32 { shared_inc::base() }\n'
                '#[cfg(feature = "test_support")]\npub fn rt_test_helper() -> u32 { shared_inc::helper() }\n'
                '#[cfg(test)]\nmod tests {\n'
                '    #[test]\n    fn rt_unit() {\n'
                '        assert_eq!(super::rt_val(), 1);\n'
                '        #[cfg(feature = "test_support")]\n'
                '        assert_eq!(super::rt_test_helper(), 7);\n'
                '    }\n}\n'
            )
            (root / rt_pkg / 'tests/rt_integ.rs').write_text(
                f'#[test]\nfn rt_integ_case() {{ assert_eq!({rt_pkg}::rt_val(), 1); }}\n'
            )
            if chain_pkg != viewer_pkg:
                (root / chain_pkg / 'src').mkdir(parents=True)
                (root / chain_pkg / 'Cargo.toml').write_text(
                    f'[package]\nname = "{chain_pkg}"\nversion = "0.1.0"\nedition = "2021"\n'
                    f'[dependencies]\n{rt_pkg} = {{ path = "../{rt_pkg}" }}\n'
                    f'[dev-dependencies]\n{rt_pkg} = {{ path = "../{rt_pkg}", features = ["test_support"] }}\n'
                    '[features]\ndefault = []\ntest_tier_required = []\n'
                )
                (root / chain_pkg / 'src/lib.rs').write_text(
                    '#[cfg(test)]\nmod tests {\n'
                    f'    #[test]\n    fn chain_unit_a() {{ assert_eq!({rt_pkg}::rt_test_helper(), 7); }}\n'
                    f'    #[test]\n    fn chain_unit_b() {{ assert_eq!({rt_pkg}::rt_val(), 1); }}\n'
                    '}\n'
                )
            (root / viewer_pkg / 'src/bin').mkdir(parents=True, exist_ok=True)
            viewer_deps = (
                f'[dependencies]\n{rt_pkg} = {{ path = "../{rt_pkg}" }}\n'
                f'[dev-dependencies]\n{rt_pkg} = {{ path = "../{rt_pkg}", features = ["test_support"] }}\n'
            )
            (root / viewer_pkg / 'Cargo.toml').write_text(
                f'[package]\nname = "{viewer_pkg}"\nversion = "0.1.0"\nedition = "2021"\n'
                + viewer_deps
                + '[features]\ndefault = []\ntest_tier_required = []\n'
            )
            (root / viewer_pkg / 'src/lib.rs').write_text(
                '#[cfg(test)]\nmod tests {\n'
                f'    #[test]\n    fn viewer_unit() {{ assert_eq!({rt_pkg}::rt_test_helper(), 7); }}\n'
                f'    #[test]\n    fn viewer_unit_b() {{ assert_eq!({rt_pkg}::rt_val(), 1); }}\n'
                '}\n'
            )
            (root / viewer_pkg / 'src/bin' / f'{viewer_bin}.rs').write_text('fn main() {}\n')

            subprocess.run(['git', 'init', '-q'], cwd=root, check=True)
            subprocess.run(['git', 'config', 'user.email', 'ci@example.com'], cwd=root, check=True)
            subprocess.run(['git', 'config', 'user.name', 'CI'], cwd=root, check=True)
            config = root / 'ci-formal-process-suites.json'
            config.write_text(json.dumps({'version': 1, 'shards': {}, 'suites': {}, 'binary_dependencies': {}, 'script_dependencies': {}}))
            subprocess.run(['cargo', 'generate-lockfile', '--offline'], cwd=root, check=True)
            subprocess.run(['git', 'add', '.'], cwd=root, check=True)
            subprocess.run(['git', 'commit', '-qm', 'fixture'], cwd=root, check=True)
            sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=root, text=True).strip()

            req_pkgs = sorted({rt_pkg, chain_pkg, viewer_pkg})
            req_feats = [f'{p}/test_tier_required' for p in req_pkgs]
            costs = {
                'version': 1,
                'fallback_ms': 5000,
                'evidence': {
                    'run_id': 1, 'run_attempt': 1,
                    'source_sha': sha, 'tested_sha': sha, 'policy_sha': sha,
                },
                'harnesses': [
                    {
                        'package': rt_pkg, 'target_kind': 'lib', 'target_name': rt_pkg,
                        'variant': 'required', 'mode': 'batch', 'selector': '', 'elapsed_ms': 10000,
                    },
                ],
            }
            plan = {
                'fast_plan_version': 1,
                'execution_profile': 'pr-fast',
                'scope': 'targeted',
                'test_policy_changed': False,
                'groups': ['oasis7_required'],
                'oasis7_required_packages': req_pkgs,
                'oasis7_required_wasm_packages': [],
                'ordinary_artifact_partition_version': 2,
                'ordinary_artifact_delivery_version': 2,
                'ordinary_dynamic_partition_version': 1,
                'ordinary_universal_sharding_version': 1,
                'ordinary_partitions': ['controls', 'native-0', 'native-1'],
                'ordinary_harness_costs': costs,
                'architecture': {'source': sha, 'tested': sha},
            }
            req_args = [
                *(tok for p in req_pkgs for tok in ('-p', p)),
                '--tests', '--features', ','.join(req_feats),
            ]
            env_vars = {
                'SOURCE_SHA': sha,
                'GITHUB_RUN_ID': '9494',
                'GITHUB_RUN_ATTEMPT': '1',
                'RUST_TOOLCHAIN': '1.96.0',
                'ImageOS': 'ubuntu24',
            }
            with patch.object(artifacts, 'ROOT', root), \
                 patch.object(artifacts, 'CONFIG', config), \
                 patch.object(artifacts, 'required_packages', return_value=req_pkgs), \
                 patch.object(artifacts, 'required_arguments', return_value=req_args), \
                 patch.object(artifacts, 'load_ordinary_artifact_isolated_packages', return_value=frozenset()), \
                 patch.object(artifacts, 'load_legacy_viewer_process_consumers', return_value=frozenset({viewer_pkg})), \
                 patch.object(artifacts, 'package_features', return_value=[f'{viewer_pkg}/test_tier_required']), \
                 patch.object(artifacts, 'preview_provider_required', return_value=False), \
                 patch.object(artifacts.BuiltinTestArtifact, 'required', return_value=False), \
                 patch.dict(os.environ, env_vars, clear=False):
                unsplit_bundle = root / 'bundle-unsplit'
                rt_bundle = root / 'bundle-rt'
                ws_bundle = root / 'bundle-ws'
                rt_archive = root / 'rt-shard.tar.gz'
                ws_archive = root / 'ws-shard.tar.gz'

                artifacts.build(unsplit_bundle, 'ordinary', plan=plan)
                artifacts.build(rt_bundle, 'ordinary', plan=plan, candidate_shard='runtime')
                artifacts.build(ws_bundle, 'ordinary', plan=plan, candidate_shard='workspace')

                # Partial candidate shards must fail closed if consumed directly before merge.
                for partial in (rt_bundle, ws_bundle):
                    with self.assertRaisesRegex(ValueError, 'partial ordinary candidate shard'):
                        artifacts.pack(partial, root / 'illegal.tar.gz', suite='ordinary', plan=plan)
                    with self.assertRaisesRegex(ValueError, 'partial ordinary candidate shard'):
                        artifacts.load(partial, 'ordinary', plan=plan)

                # Trusted cache writer must never build a partial candidate shard.
                with patch.dict(os.environ, GITHUB_JOB='oasis7-test-build-trusted'):
                    with self.assertRaisesRegex(ValueError, 'trusted cache writer cannot build a partial candidate shard'):
                        artifacts.build(root / 'illegal-trusted', 'ordinary', plan=plan, candidate_shard='runtime')

                # Complete ordinary bundle cannot be packed as a partial candidate shard archive.
                with self.assertRaisesRegex(ValueError, 'invalid ordinary candidate shard manifest'):
                    artifacts.pack_ordinary_candidate_shard(unsplit_bundle, root / 'illegal-shard.tar.gz', plan=plan)

                artifacts.pack_ordinary_candidate_shard(rt_bundle, rt_archive, plan=plan)
                artifacts.pack_ordinary_candidate_shard(ws_bundle, ws_archive, plan=plan)

                # Merging same-scope shard into itself (runtime -> runtime or workspace -> workspace) must fail closed.
                same_scope_ws = root / 'bundle-ws-same-scope'
                shutil.copytree(ws_bundle, same_scope_ws)
                with self.assertRaisesRegex(ValueError, 'invalid runtime candidate shard archive manifest'):
                    artifacts.merge_ordinary_candidate_shards(same_scope_ws, ws_archive, plan=plan)

                # Empty expected_peer_attempt (e.g. unbound env var fallback) must fail closed.
                empty_attempt_ws = root / 'bundle-ws-empty-attempt'
                shutil.copytree(ws_bundle, empty_attempt_ws)
                with self.assertRaisesRegex(ValueError, 'invalid expected peer producer attempt'):
                    artifacts.merge_ordinary_candidate_shards(
                        empty_attempt_ws, rt_archive, plan=plan, expected_peer_attempt='')

                # Identity mismatch (e.g. different run_id or compiler_environment) must fail closed without corrupting input archive.
                bad_ws_copy = root / 'bundle-ws-bad-id'
                shutil.copytree(ws_bundle, bad_ws_copy)
                with patch.dict(os.environ, GITHUB_RUN_ID='9999'):
                    with self.assertRaisesRegex(ValueError, 'identity mismatch: producer_run_id'):
                        artifacts.merge_ordinary_candidate_shards(bad_ws_copy, rt_archive, plan=plan)

                bad_rt_env = root / 'bundle-rt-bad-env'
                shutil.copytree(rt_bundle, bad_rt_env)
                with patch.dict(os.environ, RUSTFLAGS='-C debuginfo=2'):
                    with self.assertRaisesRegex(ValueError, 'identity mismatch: compiler_environment'):
                        artifacts.merge_ordinary_candidate_shards(bad_rt_env, ws_archive, plan=plan)

                # Tampered binary bytes in shard archive must fail closed and leave no consumable manifest.json.
                tampered_rt = root / 'bundle-rt-tampered'
                shutil.copytree(rt_bundle, tampered_rt)
                first_rt_bin = next((tampered_rt / 'bin').iterdir())
                first_rt_bin.write_bytes(first_rt_bin.read_bytes() + b'\x00')
                with self.assertRaisesRegex(ValueError, 'executable bytes or mode|missing, invalid or corrupt'):
                    artifacts.pack_ordinary_candidate_shard(tampered_rt, root / 'tampered.tar.gz', plan=plan)

                # Nested or path-traversal logical binary names must fail closed.
                nested_ws = root / 'bundle-ws-nested'
                shutil.copytree(ws_bundle, nested_ws)
                nested_manifest_path = nested_ws / 'manifest.json'
                nested_manifest = json.loads(nested_manifest_path.read_text())
                orig_key, orig_val = next(iter(nested_manifest['binaries'].items()))
                (nested_ws / 'bin/sub').mkdir(parents=True, exist_ok=True)
                shutil.copy2(nested_ws / orig_val['path'], nested_ws / 'bin/sub/evil')
                bad_entry = dict(orig_val, path='bin/sub/evil')
                nested_manifest['binaries'] = {'sub/evil': bad_entry}
                nested_manifest['included_binaries'] = ['sub/evil']
                nested_manifest_path.write_text(json.dumps(nested_manifest))
                with self.assertRaisesRegex(ValueError, 'invalid ordinary candidate shard executable metadata'):
                    artifacts.pack_ordinary_candidate_shard(nested_ws, root / 'nested.tar.gz', plan=plan)

                # Selective rerun (`GITHUB_RUN_ATTEMPT=2` workspace shard + inherited Attempt 1 runtime shard archive):
                rerun_ws = root / 'bundle-ws-attempt2'
                with patch.dict(os.environ, GITHUB_RUN_ATTEMPT='2'):
                    artifacts.build(rerun_ws, 'ordinary', plan=plan, candidate_shard='workspace')
                    mismatch_ws = root / 'bundle-ws-attempt2-mismatch'
                    shutil.copytree(rerun_ws, mismatch_ws)
                    with self.assertRaisesRegex(ValueError, 'runtime shard identity mismatch: producer_attempt'):
                        artifacts.merge_ordinary_candidate_shards(
                            mismatch_ws, rt_archive, plan=plan, expected_peer_attempt='2')
                    artifacts.merge_ordinary_candidate_shards(
                        rerun_ws, rt_archive, plan=plan, expected_peer_attempt='1')
                    rerun_merged = json.loads((rerun_ws / 'manifest.json').read_text())
                    self.assertEqual(rerun_merged['producer_attempt'], '2')
                    self.assertEqual(rerun_merged['ordinary_candidate_shards']['runtime']['producer_attempt'], '1')
                    self.assertEqual(rerun_merged['ordinary_candidate_shards']['workspace']['producer_attempt'], '2')

                # Future peer shard attempt (`producer_attempt=2` when `GITHUB_RUN_ATTEMPT=1`) must fail closed.
                rt_attempt2 = root / 'bundle-rt-attempt2'
                rt_archive2 = root / 'rt-shard-attempt2.tar.gz'
                with patch.dict(os.environ, GITHUB_RUN_ATTEMPT='2'):
                    artifacts.build(rt_attempt2, 'ordinary', plan=plan, candidate_shard='runtime')
                    artifacts.pack_ordinary_candidate_shard(rt_attempt2, rt_archive2, plan=plan)
                future_ws = root / 'bundle-ws-future-check'
                shutil.copytree(ws_bundle, future_ws)
                with self.assertRaisesRegex(ValueError, 'runtime shard identity mismatch: producer_attempt'):
                    artifacts.merge_ordinary_candidate_shards(future_ws, rt_archive2, plan=plan)

                # Valid merge in BOTH directions (runtime -> workspace primary AND workspace -> runtime symmetric)
                # produces exact binary, feature (including lifted dev-dep test_support!), and test inventory parity.
                artifacts.merge_ordinary_candidate_shards(ws_bundle, rt_archive, plan=plan, expected_peer_attempt='1')
                artifacts.merge_ordinary_candidate_shards(rt_bundle, ws_archive, plan=plan, expected_workspace_attempt='1')
                unsplit_manifest = json.loads((unsplit_bundle / 'manifest.json').read_text())
                ws_merged_manifest = json.loads((ws_bundle / 'manifest.json').read_text())
                rt_merged_manifest = json.loads((rt_bundle / 'manifest.json').read_text())
                for merged_manifest in (ws_merged_manifest, rt_merged_manifest):
                    self.assertEqual(merged_manifest['scope'], 'ordinary')
                    self.assertNotIn('ordinary_candidate_shard_version', merged_manifest)
                    self.assertIn('ordinary_candidate_shards', merged_manifest)
                self.assertEqual(
                    ws_merged_manifest['ordinary_candidate_shards'],
                    rt_merged_manifest['ordinary_candidate_shards'],
                )
                fields = (
                    'package', 'target_kind', 'target', 'variant', 'features',
                    'requested_features', 'default_features', 'test', 'ordinary',
                    'tests', 'ignored_tests', 'test_list_sha256',
                )
                def snap(m):
                    return {k: {f: v.get(f) for f in fields} for k, v in m['binaries'].items()}
                self.assertEqual(snap(ws_merged_manifest), snap(unsplit_manifest))
                self.assertEqual(snap(rt_merged_manifest), snap(unsplit_manifest))

                # Primary runtime -> workspace merged bundle packs and executes across split ordinary partitions cleanly.
                delivery_dir = root / 'delivery'
                artifacts.pack_ordinary_delivery(ws_bundle, delivery_dir, plan)
                for part in ('native-0', 'native-1'):
                    unpacked = root / f'unpacked-{part}'
                    artifacts.unpack_ordinary_delivery(
                        delivery_dir / 'common.tar.gz',
                        delivery_dir / f'{part}.tar.gz',
                        unpacked, plan, part,
                    )
                    res_file = root / f'results-{part}.jsonl'
                    artifacts.execute(unpacked, 'ordinary', res_file, plan=plan, ordinary_partition=part)
                    rows = [json.loads(line) for line in res_file.read_text().splitlines()]
                    self.assertTrue(rows)
                    self.assertTrue(all(r['passed'] for r in rows))

    def test_candidate_shard_split_addresses_transitive_features_only_through_cargo_roots_and_direct_deps(self):
        rt_pkg = artifacts._DEFAULT_SCOPE_CONFIG['ordinary_runtime_observer_package']
        with tempfile.TemporaryDirectory(prefix='o7-cand-trans-') as tmp:
            root = Path(tmp).resolve()
            pkgs = [rt_pkg, 'host_pkg', 'wasm_exec', 'world_inc', 'opt_side']
            (root / 'Cargo.toml').write_text(
                '[workspace]\nresolver = "2"\nmembers = ['
                + ', '.join(f'"{p}"' for p in pkgs)
                + ']\n'
            )
            for p in pkgs:
                (root / p / 'src').mkdir(parents=True)
            (root / 'wasm_exec/Cargo.toml').write_text(
                '[package]\nname = "wasm_exec"\nversion = "0.1.0"\nedition = "2021"\n'
                '[features]\nwasmtime = []\n'
            )
            (root / 'wasm_exec/src/lib.rs').write_text(
                '#[cfg(feature = "wasmtime")]\npub fn engine_ready() -> bool { true }\n'
                '#[cfg(not(feature = "wasmtime"))]\npub fn engine_ready() -> bool { false }\n'
            )
            (root / 'world_inc/Cargo.toml').write_text(
                '[package]\nname = "world_inc"\nversion = "0.1.0"\nedition = "2021"\n'
                '[features]\ntest-support = []\n'
            )
            (root / 'world_inc/src/lib.rs').write_text(
                'pub fn inc_base() -> u32 { 3 }\n'
                '#[cfg(feature = "test-support")]\npub fn inc_test_only() -> u32 { 9 }\n'
            )
            (root / 'opt_side/Cargo.toml').write_text(
                '[package]\nname = "opt_side"\nversion = "0.1.0"\nedition = "2021"\n'
                '[features]\nside_feat = []\n'
            )
            (root / 'opt_side/src/lib.rs').write_text('')
            (root / rt_pkg / 'Cargo.toml').write_text(
                f'[package]\nname = "{rt_pkg}"\nversion = "0.1.0"\nedition = "2021"\n'
                '[dependencies]\n'
                'wasm_exec = { path = "../wasm_exec" }\n'
                'world_inc = { path = "../world_inc" }\n'
                'opt_side = { path = "../opt_side" }\n'
                '[dev-dependencies]\n'
                'world_inc = { path = "../world_inc", features = ["test-support"] }\n'
                'opt_side = { path = "../opt_side", features = ["side_feat"] }\n'
                '[features]\n'
                'default = ["wasmtime"]\n'
                'wasmtime = ["wasm_exec/wasmtime"]\n'
                'test_tier_required = []\n'
                'test-support = []\n'
            )
            (root / rt_pkg / 'src/lib.rs').write_text(
                'pub fn rt_engine() -> bool { wasm_exec::engine_ready() }\n'
                '#[test]\nfn rt_uses_dev_inc() { assert_eq!(world_inc::inc_test_only(), 9); }\n'
            )
            # host_pkg depends on rt_pkg with default-features = false (and has an unactivated optional dep on opt_side),
            # and does NOT directly depend on wasm_exec or world_inc.
            (root / 'host_pkg/Cargo.toml').write_text(
                '[package]\nname = "host_pkg"\nversion = "0.1.0"\nedition = "2021"\n'
                '[dependencies]\n'
                f'{rt_pkg} = {{ path = "../{rt_pkg}", default-features = false }}\n'
                'opt_side = { path = "../opt_side", optional = true }\n'
                '[dev-dependencies]\n'
                f'{rt_pkg} = {{ path = "../{rt_pkg}", default-features = false, features = ["test-support"] }}\n'
                '[features]\n'
                'test_tier_required = []\n'
            )
            (root / 'host_pkg/src/lib.rs').write_text(
                '#[cfg(feature = "opt_side")]\ncompile_error!("must not activate disabled optional dep opt_side!");\n'
                f'#[test]\nfn host_sees_unified_wasmtime() {{ assert!({rt_pkg}::rt_engine()); }}\n'
            )
            subprocess.run(['cargo', 'generate-lockfile', '--offline'], cwd=root, check=True)
            with patch.object(artifacts, 'ROOT', root):
                layout = artifacts._ordinary_workspace_prewarm_layout()
                feats = [f'{rt_pkg}/test_tier_required', 'host_pkg/test_tier_required']
                raw_args = ['test', '-p', rt_pkg, '-p', 'host_pkg', '--tests', '--features', ','.join(feats), '--no-run']
                ws_variants = artifacts.split_ordinary_candidate_variants(
                    [('required', raw_args, feats)], 'workspace', layout=layout)
                self.assertEqual(len(ws_variants), 1)
                _, ws_args, _ = ws_variants[0]
                feat_csv = ws_args[ws_args.index('--features') + 1]
                ws_feats = feat_csv.split(',')
                self.assertIn(f'{rt_pkg}/default', ws_feats)
                self.assertNotIn('wasm_exec/wasmtime', ws_feats)
                self.assertNotIn('world_inc/test-support', ws_feats)
                self.assertNotIn('opt_side/side_feat', ws_feats)
                # Real Cargo 1.96 must accept and execute the workspace shard command AND pass host_sees_unified_wasmtime!
                subprocess.run(['cargo', *ws_args, '--offline'], cwd=root, check=True, capture_output=True)
                test_run = subprocess.run(
                    ['cargo', *(t for t in ws_args if t != '--no-run'), '--offline'],
                    cwd=root, check=True, capture_output=True, text=True,
                )
                self.assertIn('host_sees_unified_wasmtime ... ok', test_run.stdout)

    def test_wait_ordinary_candidate_shard_polls_and_enforces_security_invariants(self):
        base_env = {
            'GITHUB_TOKEN': 'ghs_test_token_123',
            'GITHUB_API_URL': 'http://127.0.0.1:18494',
            'GITHUB_REPOSITORY': 'nil-studio/oasis7',
            'GITHUB_RUN_ID': '49400',
            'GITHUB_RUN_ATTEMPT': '1',
        }
        # Reject non-HTTPS non-loopback API URLs and missing tokens.
        with self.assertRaisesRegex(ValueError, 'invalid GITHUB_API_URL'):
            artifacts.wait_ordinary_candidate_shard(
                'oasis7-test-build-candidate-workspace', 'art-1',
                env={**base_env, 'GITHUB_API_URL': 'http://api.github.com'},
            )
        with self.assertRaisesRegex(ValueError, 'missing or invalid GITHUB_TOKEN'):
            artifacts.wait_ordinary_candidate_shard(
                'oasis7-test-build-candidate-workspace', 'art-1',
                env={**base_env, 'GITHUB_TOKEN': ''},
            )

        class FakeResponse:
            def __init__(self, payload):
                self._raw = json.dumps(payload).encode('utf-8')
            def read(self, limit=-1):
                return self._raw[:limit] if limit >= 0 else self._raw
            def __enter__(self):
                return self
            def __exit__(self, *args):
                return False

        class SequenceOpener:
            def __init__(self, steps):
                self.steps = list(steps)
                self.urls = []
            def open(self, req, timeout=30):
                self.urls.append(req.full_url)
                item = self.steps.pop(0)
                if isinstance(item, BaseException):
                    raise item
                return FakeResponse(item)

        clock = [100.0]
        def fake_mono():
            return clock[0]
        def fake_sleep(dt):
            clock[0] += max(0.01, float(dt))

        # 1) Pending -> completed success + live artifact -> returns verified report.
        ok_opener = SequenceOpener([
            {'jobs': [{'id': 11, 'name': 'oasis7-test-build-candidate / oasis7-test-build-candidate-workspace',
                       'status': 'in_progress', 'conclusion': None}]},
            {'jobs': [{'id': 11, 'name': 'oasis7-test-build-candidate / oasis7-test-build-candidate-workspace',
                       'status': 'completed', 'conclusion': 'success'}]},
            {'artifacts': [{'id': 77, 'name': 'ordinary-candidate-workspace-sha-49400-1',
                            'expired': False, 'size_in_bytes': 12345}]},
        ])
        report = artifacts.wait_ordinary_candidate_shard(
            'oasis7-test-build-candidate-workspace',
            'ordinary-candidate-workspace-sha-49400-1',
            timeout_seconds=120, poll_interval_seconds=1.0,
            env=base_env, opener=ok_opener, sleep_fn=fake_sleep, monotonic_fn=fake_mono,
        )
        self.assertEqual(report['job_id'], 11)
        self.assertEqual(report['artifact_id'], 77)

        # 2) Sibling job failure fails closed immediately without waiting for timeout.
        fail_opener = SequenceOpener([
            {'jobs': [{'id': 12, 'name': 'oasis7-test-build-candidate / oasis7-test-build-candidate-workspace',
                       'status': 'completed', 'conclusion': 'failure'}]},
        ])
        with self.assertRaisesRegex(RuntimeError, "failed with conclusion='failure'"):
            artifacts.wait_ordinary_candidate_shard(
                'oasis7-test-build-candidate-workspace', 'art-1',
                timeout_seconds=120, poll_interval_seconds=1.0,
                env=base_env, opener=fail_opener, sleep_fn=fake_sleep, monotonic_fn=fake_mono,
            )

        # 3) Ambiguous active job match fails closed, whereas a skipped duplicate caller row is ignored.
        ambig_opener = SequenceOpener([
            {'jobs': [
                {'id': 1, 'name': 'oasis7-test-build-candidate-workspace', 'status': 'completed', 'conclusion': 'success'},
                {'id': 2, 'name': 'caller / oasis7-test-build-candidate-workspace', 'status': 'completed', 'conclusion': 'success'},
            ]},
        ])
        with self.assertRaisesRegex(ValueError, 'ambiguous candidate shard job match'):
            artifacts.wait_ordinary_candidate_shard(
                'oasis7-test-build-candidate-workspace', 'art-1',
                timeout_seconds=120, poll_interval_seconds=1.0,
                env=base_env, opener=ambig_opener, sleep_fn=fake_sleep, monotonic_fn=fake_mono,
            )
        skipped_sibling_opener = SequenceOpener([
            {'jobs': [
                {'id': 31, 'name': 'oasis7-test-build-trusted / oasis7-test-build-candidate',
                 'status': 'completed', 'conclusion': 'skipped'},
                {'id': 32, 'name': 'oasis7-test-build-candidate / oasis7-test-build-candidate',
                 'status': 'completed', 'conclusion': 'success'},
            ]},
            {'artifacts': [{'id': 91, 'name': 'ordinary-candidate-runtime-sha-49400-1',
                            'expired': False, 'size_in_bytes': 4321}]},
        ])
        skipped_report = artifacts.wait_ordinary_candidate_shard(
            'oasis7-test-build-candidate',
            'ordinary-candidate-runtime-sha-49400-1',
            timeout_seconds=120, poll_interval_seconds=1.0,
            env=base_env, opener=skipped_sibling_opener, sleep_fn=fake_sleep, monotonic_fn=fake_mono,
        )
        self.assertEqual(skipped_report['job_id'], 32)
        self.assertEqual(skipped_report['artifact_id'], 91)

        # 4) Expired artifact fails closed.
        exp_opener = SequenceOpener([
            {'jobs': [{'id': 13, 'name': 'oasis7-test-build-candidate-workspace',
                       'status': 'completed', 'conclusion': 'success'}]},
            {'artifacts': [{'id': 88, 'name': 'art-1', 'expired': True}]},
        ])
        with self.assertRaisesRegex(RuntimeError, 'is expired'):
            artifacts.wait_ordinary_candidate_shard(
                'oasis7-test-build-candidate-workspace', 'art-1',
                timeout_seconds=120, poll_interval_seconds=1.0,
                env=base_env, opener=exp_opener, sleep_fn=fake_sleep, monotonic_fn=fake_mono,
            )

        # 5) _SameOriginRedirectHandler refuses cross-origin redirect before forwarding Authorization.
        handler = artifacts._SameOriginRedirectHandler()
        orig_req = artifacts.urllib.request.Request(
            'https://api.github.com/repos/nil-studio/oasis7/actions/runs/1/jobs',
            headers={'Authorization': 'Bearer secret'},
        )
        with self.assertRaisesRegex(ValueError, 'refusing cross-origin GitHub API redirect'):
            handler.redirect_request(orig_req, None, 302, 'Found', {}, 'https://evil.example/leak')

        # 6) Selective rerun (`GITHUB_RUN_ATTEMPT=3` inheriting Attempt 1 execution) resolves `...-1` and writes GITHUB_OUTPUT.
        inherited_job = {
            'name': 'oasis7-test-build-candidate / oasis7-test-build-candidate-workspace',
            'status': 'completed', 'conclusion': 'success',
            'started_at': '2026-12-15T01:00:00Z', 'completed_at': '2026-12-15T01:09:00Z',
            'runner_id': 501, 'runner_name': 'actions-runner-501',
        }
        rerun_opener = SequenceOpener([
            {'jobs': [{**inherited_job, 'id': 303}]},  # attempt 3 alias
            {'jobs': [{**inherited_job, 'id': 202}]},  # attempt 2 alias
            {'jobs': [{**inherited_job, 'id': 101}]},  # attempt 1 producer
            {'artifacts': [{'id': 901, 'name': 'ordinary-candidate-workspace-sha-49400-1',
                            'expired': False, 'size_in_bytes': 54321}]},
        ])
        with tempfile.TemporaryDirectory() as out_tmp:
            gh_out = Path(out_tmp) / 'github_output.txt'
            inh_report = artifacts.wait_ordinary_candidate_shard(
                'oasis7-test-build-candidate-workspace',
                artifact_prefix='ordinary-candidate-workspace-sha-49400',
                github_output=gh_out,
                timeout_seconds=120, poll_interval_seconds=1.0,
                env={**base_env, 'GITHUB_RUN_ATTEMPT': '3'},
                opener=rerun_opener, sleep_fn=fake_sleep, monotonic_fn=fake_mono,
            )
            self.assertEqual(inh_report['artifact'], 'ordinary-candidate-workspace-sha-49400-1')
            self.assertEqual(inh_report['producer_attempt'], '1')
            self.assertEqual(
                gh_out.read_text(),
                'artifact_name=ordinary-candidate-workspace-sha-49400-1\nproducer_attempt=1\n',
            )

        # 7) Full rerun (`GITHUB_RUN_ATTEMPT=2` with distinct timestamps) never falls back to stale `...-1`.
        full_rerun_opener = SequenceOpener([
            {'jobs': [{
                'id': 222, 'name': 'oasis7-test-build-candidate-workspace',
                'status': 'completed', 'conclusion': 'success',
                'started_at': '2026-12-15T02:00:00Z', 'completed_at': '2026-12-15T02:09:00Z',
                'runner_id': 502, 'runner_name': 'actions-runner-502',
            }]},
            {'jobs': [{**inherited_job, 'id': 101}]},  # attempt 1 had different timestamps
        ] + [{'artifacts': []} for _ in range(40)])
        with self.assertRaisesRegex(RuntimeError, "artifact 'ordinary-candidate-workspace-sha-49400-2' missing"):
            artifacts.wait_ordinary_candidate_shard(
                'oasis7-test-build-candidate-workspace',
                artifact_prefix='ordinary-candidate-workspace-sha-49400',
                timeout_seconds=120, poll_interval_seconds=5.0,
                env={**base_env, 'GITHUB_RUN_ATTEMPT': '2'},
                opener=full_rerun_opener, sleep_fn=fake_sleep, monotonic_fn=fake_mono,
            )

    def test_slow_runtime_cases_sort_ahead_of_fast_harnesses_without_polluting_drift_estimates(self):
        slow_case = next(iter(sorted(artifacts.SLOW_RUNTIME_CASES)))
        rt_pkg = artifacts.SLOW_RUNTIME_PACKAGE
        sha = 'a' * 40
        with tempfile.TemporaryDirectory(prefix='o7-slow-order-') as tmp:
            root = Path(tmp).resolve()
            bundle = root / 'bundle'
            (bundle / 'bin').mkdir(parents=True)
            (bundle / 'lib').mkdir(parents=True)
            for name in ('rt-lib', 'fast-integ'):
                exe = bundle / 'bin' / name
                exe.write_text('#!/bin/sh\nexit 0\n')
                exe.chmod(0o755)
            plan = {
                'fast_plan_version': 1,
                'execution_profile': 'pr-fast',
                'scope': 'targeted',
                'test_policy_changed': False,
                'groups': ['oasis7_required'],
                'oasis7_required_packages': sorted({rt_pkg, artifacts._PRIMARY_RUNTIME_PACKAGE}),
                'oasis7_required_wasm_packages': [],
                'ordinary_artifact_partition_version': 2,
                'ordinary_artifact_delivery_version': 2,
                'ordinary_dynamic_partition_version': 1,
                'ordinary_universal_sharding_version': 1,
                'ordinary_partitions': ['controls', 'native-0', 'native-1'],
                'ordinary_harness_costs': {
                    'version': 1,
                    'fallback_ms': 5000,
                    'evidence': {
                        'run_id': 1, 'run_attempt': 1,
                        'source_sha': sha, 'tested_sha': sha, 'policy_sha': sha,
                    },
                    'harnesses': [
                        {
                            'package': rt_pkg, 'target_kind': 'test', 'target_name': 'fast_integ',
                            'variant': 'required', 'mode': 'batch', 'selector': '', 'elapsed_ms': 15000,
                        },
                    ],
                },
            }
            manifest = {
                'schema_version': 2,
                'scope': 'ordinary',
                'execution_plan': plan,
                'binaries': {
                    'rt-lib': {
                        'path': 'bin/rt-lib', 'sha256': artifacts.digest(bundle / 'bin/rt-lib'),
                        'package': rt_pkg, 'target': rt_pkg, 'target_kind': ['lib'],
                        'variant': 'required', 'test': True, 'ordinary': True,
                        'features': ['test_tier_required'], 'requested_features': ['test_tier_required'],
                        'default_features': True, 'cwd': '.', 'libraries': [],
                        'tests': ['fast_unit_case', slow_case], 'ignored_tests': [],
                    },
                    'fast-integ': {
                        'path': 'bin/fast-integ', 'sha256': artifacts.digest(bundle / 'bin/fast-integ'),
                        'package': rt_pkg, 'target': 'fast_integ', 'target_kind': ['test'],
                        'variant': 'required', 'test': True, 'ordinary': True,
                        'features': ['test_tier_required'], 'requested_features': ['test_tier_required'],
                        'default_features': True, 'cwd': '.', 'libraries': [],
                        'tests': ['integ_a', 'integ_b'], 'ignored_tests': [],
                    },
                },
                'libraries': {},
                'included_binaries': ['fast-integ', 'rt-lib'],
                'selection': {'suite': 'ordinary'},
            }
            captured_jobs = []
            def capture_inline(jobs, results, **kwargs):
                captured_jobs.extend(jobs)
                with results.open('w') as f:
                    for j in jobs:
                        f.write(json.dumps({'test_name': j['name'], 'passed': True, 'elapsed_seconds': 0.1,
                                            'cleanup_result': 'clean'}) + '\n')

            entries = [
                {'binary': 'fast-integ', 'batch': True, 'estimated_ms': 15000},
                {'binary': 'rt-lib', 'batch': True, 'estimated_ms': 5000},
            ]
            with patch.object(artifacts, 'ROOT', root), \
                 patch.object(artifacts, 'load', return_value=(manifest, {})), \
                 patch.object(artifacts, 'ordinary_artifact_entries', return_value=entries), \
                 patch.object(artifacts, 'execute_inline_jobs', side_effect=capture_inline), \
                 redirect_stdout(io.StringIO()) as out:
                artifacts.execute(bundle, 'ordinary', root / 'res.jsonl', plan=plan, ordinary_partition='native-0')
            self.assertEqual([j['name'] for j in captured_jobs], [slow_case, 'fast-integ', 'rt-lib'])
            telemetry = next(
                json.loads(line.split('=', 1)[1])
                for line in out.getvalue().splitlines()
                if line.startswith('ordinary_partition_telemetry=')
            )
            # Raw estimated_slot_ms stays 15000 + 5000 + 0 = 20000 (not inflated by the 85000 scheduling floor).
            self.assertEqual(telemetry['estimated_slot_ms'], 20000)

    def test_split_ordinary_candidate_variants_rebalances_runtime_risk_isolated_and_default_viewer(self):
        rt_pkg = artifacts._ordinary_candidate_runtime_package()
        variants = [
            ('viewer', ['build', '-p', 'oasis7_chain_runtime', '--bin', 'oasis7_local_server', '--features', 'test_tier_required'], ['test_tier_required']),
            ('default-production-viewer', ['build', '-p', 'oasis7_chain_runtime', '--bin', 'oasis7_local_server'], []),
            ('required-isolated-oasis7_launcher_backend', ['test', '-p', 'oasis7_launcher_backend', '--tests', '--no-run'], []),
            ('required-risk-0', ['test', '-p', rt_pkg, '--test', 'incremental_full_scales', '--features', 'test_tier_full', '--no-run'], ['test_tier_full']),
            ('required-risk-1', ['test', '-p', 'oasis7_world_state', '--test', 'world_scale', '--no-run'], []),
            ('required-executable-oasis7_wasm_executor-bin-oasis7-wasm-worker', ['build', '-p', 'oasis7_wasm_executor', '--bin', 'oasis7-wasm-worker'], []),
        ]
        rt = artifacts.split_ordinary_candidate_variants(variants, 'runtime', layout={})
        ws = artifacts.split_ordinary_candidate_variants(variants, 'workspace', layout={})
        rt_names = [v for v, _, _ in rt]
        ws_names = [v for v, _, _ in ws]
        # Disjoint and complete partition
        self.assertEqual(set(rt_names) & set(ws_names), set())
        self.assertEqual(set(rt_names) | set(ws_names), {v for v, _, _ in variants})
        # Light-runtime mode (no heavy `required` rt_pkg build): runtime shard absorbs
        # rt_pkg --test, required-isolated-*, and default-production-viewer.
        self.assertEqual(rt_names, [
            'default-production-viewer',
            'required-isolated-oasis7_launcher_backend',
            'required-risk-0',
        ])
        self.assertEqual(ws_names, [
            'viewer',
            'required-risk-1',
            'required-executable-oasis7_wasm_executor-bin-oasis7-wasm-worker',
        ])

        # Heavy-runtime mode (`required` includes rt_pkg): keep default-production-viewer
        # (which shares oasis7_chain_runtime deps with `viewer`) on the workspace shard,
        # while always rebalancing required-isolated-* onto the faster runtime shard.
        heavy_layout = {
            rt_pkg: {'features': {'default': []}, 'norm_deps': [], 'dev_deps': [], 'bins': []},
            'oasis7_world_state': {'features': {'default': []}, 'norm_deps': [], 'dev_deps': [], 'bins': []},
        }
        heavy_variants = [
            ('required', ['test', '-p', rt_pkg, '-p', 'oasis7_world_state', '--tests', '--no-run'], []),
            *variants,
        ]
        rt_heavy = artifacts.split_ordinary_candidate_variants(heavy_variants, 'runtime', layout=heavy_layout)
        ws_heavy = artifacts.split_ordinary_candidate_variants(heavy_variants, 'workspace', layout=heavy_layout)
        rt_heavy_names = [v for v, _, _ in rt_heavy]
        ws_heavy_names = [v for v, _, _ in ws_heavy]
        self.assertEqual(
            set(rt_heavy_names) - {'required'},
            {'required-isolated-oasis7_launcher_backend', 'required-risk-0'},
        )
        self.assertEqual(
            set(ws_heavy_names) - {'required'},
            {
                'viewer',
                'default-production-viewer',
                'required-risk-1',
                'required-executable-oasis7_wasm_executor-bin-oasis7-wasm-worker',
            },
        )
        self.assertEqual((set(rt_heavy_names) & set(ws_heavy_names)), {'required'})


for _cls_name in ("FullFastBatchTests", "OrdinaryCandidateShardingAndSlowTailTests"):
    setattr(_base, _cls_name, globals()[_cls_name])


if __name__ == "__main__":
    unittest.main()
