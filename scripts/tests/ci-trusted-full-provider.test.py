#!/usr/bin/env python3
"""Exercise Provider transport and its original byte-level checker interface."""
import hashlib
from importlib import import_module
from io import BytesIO
import json
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
# Direct/local runs must resolve the same sibling Python modules as CI authority.
sys.path.insert(0, str(ROOT / 'scripts'))
handoff = import_module('ci-trusted-full-provider')


class ProviderHandoffTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.directory = Path(temporary.name).resolve()
        self.checkout = self.directory / 'checkout'
        self.checkout.mkdir()
        self.git('init', '-q')
        (self.checkout / 'source.txt').write_text('provider fixture\n')
        self.git('add', 'source.txt')
        self.git('-c', 'user.name=fixture', '-c', 'user.email=fixture@example.invalid', 'commit', '-qm', 'fixture')
        self.source = self.git('rev-parse', 'HEAD').strip()
        source_environment = mock.patch.dict(os.environ, {'SOURCE_SHA': self.source})
        source_environment.start()
        self.addCleanup(source_environment.stop)
        self.bundle = self.directory / 'original'
        provider = self.bundle / handoff.ProviderArtifact.DIRECTORY
        provider.mkdir(parents=True)
        self.marker = self.directory / 'checker-invocations'
        module = handoff.ProviderArtifact.MODULE
        files = {}
        for kind, path, body in (
            ('wasm', provider / (module + '.wasm'), b'fixture wasm'),
            ('metadata', provider / (module + '.metadata.json'), b'{}'),
            ('receipt', provider / (module + '.build-receipt.json'), b'{}'),
            ('checker', provider / 'sync_builtin_wasm_identity',
             f'#!/bin/sh\ntest "$1" = --verify-provider-artifact || exit 7\nprintf "+\\n" >> "{self.marker}"\n'.encode()),
        ):
            path.write_bytes(body)
            path.chmod(0o755 if kind == 'checker' else 0o644)
            files[kind] = {'path': path.relative_to(self.bundle).as_posix(), 'sha256': hashlib.sha256(body).hexdigest()}
        library = provider / 'lib/fixture.so'
        library.parent.mkdir()
        library.write_bytes(b'fixture library')
        library.chmod(0o755)
        self.record = dict(handoff.ProviderArtifact.identity(self.checkout), files=files, libraries=[
            {'path': library.relative_to(self.bundle).as_posix(), 'sha256': hashlib.sha256(library.read_bytes()).hexdigest()}
        ])
        (self.bundle / handoff.RECORD).write_text(json.dumps(self.record))
        (self.bundle / 'environment.sh').write_text('exit 91\n')
        self.archive = self.directory / 'provider.tar'
        self.sha = handoff.pack(self.checkout, self.bundle, self.source, '711', '1', self.archive)

    def git(self, *args):
        return subprocess.check_output(['git', *args], text=True, cwd=self.checkout)

    def restore(self, **overrides):
        options = dict(root=self.checkout, archive=self.archive, target=self.directory / 'out', source=self.source,
                       run='711', current_attempt='2', producer_attempt='1', artifact_id='55', expected_digest=self.sha)
        return handoff.consume(**(options | overrides))

    def rewrite(self, change, name='modified.tar'):
        updated = self.directory / name
        with tarfile.open(self.archive) as source, tarfile.open(updated, 'w', format=tarfile.USTAR_FORMAT) as target:
            rows = [(member, source.extractfile(member).read()) for member in source]
            for member, contents in change(rows):
                member.size = len(contents)
                target.addfile(member, BytesIO(contents))
        return dict(archive=updated, expected_digest=hashlib.sha256(updated.read_bytes()).hexdigest())

    def test_current_or_previous_attempt_same_run_validates_original_checker(self):
        for attempt in ('1', '2'):
            target = self.directory / f'out-{attempt}'
            result = self.restore(current_attempt=attempt, target=target)
            self.assertEqual(set(result), set(handoff.ProviderArtifact.VARIABLES))
            self.assertFalse((target / 'environment.sh').exists())
            self.assertEqual((target / self.record['libraries'][0]['path']).stat().st_mode & 0o777, 0o755)
        self.assertEqual(self.marker.read_text().splitlines(), ['+', '+', '+'])

    def test_wrong_run_attempt_tree_id_and_outer_digest_do_not_run_checker(self):
        (self.checkout / 'source.txt').write_text('other tree\n')
        cases = (
            ({}, 'tree'), ({'run': '712'}, 'run'), ({'producer_attempt': '3'}, 'future attempt'),
            ({'producer_attempt': '2'}, 'origin attempt'), ({'artifact_id': '55,56'}, 'numeric'),
            ({'source': '0' * 40}, 'trusted checkout'), ({'expected_digest': '0' * 64}, 'SHA-256 mismatch'),
        )
        for index, (overrides, reason) in enumerate(cases):
            with self.subTest(reason=reason), self.assertRaisesRegex(ValueError, reason):
                self.restore(target=self.directory / f'out-{index}', **overrides)
        self.assertEqual(self.marker.read_text().splitlines(), ['+'])

    def test_narrow_inventory_members_and_hashes_are_required_before_checker(self):
        receipt = self.record['files']['receipt']['path']
        cases = (
            (lambda rows: [item for item in rows if item[0].name != receipt], 'inventory'),
            (lambda rows: [*rows, (self.regular('other'), b'additional')], 'inventory'),
            (lambda rows: [*rows, (self.regular('../outside'), b'escape')], 'archive member'),
            (lambda rows: [*rows, (self.regular('link', tarfile.SYMTYPE), b'link')], 'archive member'),
            (lambda rows: [*rows, rows[-1]], 'archive member'),
            (lambda rows: [(member, b'changed' if member.name == receipt else data) for member, data in rows], 'hash mismatch'),
        )
        for index, (change, error) in enumerate(cases):
            with self.subTest(error=error), self.assertRaisesRegex(ValueError, error):
                self.restore(target=self.directory / f'out-{index}', **self.rewrite(change, f'fixture-{index}.tar'))
        self.assertEqual(self.marker.read_text().splitlines(), ['+'])

    @staticmethod
    def regular(name, kind=tarfile.REGTYPE):
        member = tarfile.TarInfo(name)
        member.type = kind
        return member

    def test_bad_checker_mode_and_trailing_archive_rejected(self):
        checker = self.record['files']['checker']['path']

        def change_mode(rows):
            for member, _ in rows:
                if member.name == checker:
                    member.mode = 0o644
            return rows

        with self.assertRaisesRegex(ValueError, 'mode mismatch'):
            self.restore(**self.rewrite(change_mode))
        updated = self.directory / 'trailing.tar'
        updated.write_bytes(self.archive.read_bytes() + b'unlisted')
        with self.assertRaisesRegex(ValueError, 'trailing content'):
            self.restore(target=self.directory / 'trailing', archive=updated,
                         expected_digest=hashlib.sha256(updated.read_bytes()).hexdigest())
        self.assertEqual(self.marker.read_text().splitlines(), ['+'])

    def test_shell_never_rebuilds_after_rejected_handoff(self):
        driver = (ROOT / 'scripts/ci-tests.sh').read_text()
        original = 'prepare_full_provider_artifact() {'
        command = original + driver.split(original, 1)[1].split('\n}\n', 1)[0] + '\n}\n'
        for use_handoff, expected, status in ((True, 'ci-trusted-full-provider.py consume', 17),
                                               (False, 'ci-test-artifacts.py prepare-provider', 18)):
            script = command + r'''
run() {
  printf '%s %s\n' "${2##*/}" "$3"
  case "$3" in
    consume) return 17 ;;
    prepare-provider) return 18 ;;
  esac
}
repo_root=$1
driver_dir=$repo_root
ci_python=python3
if [[ $2 == yes ]]; then
  export OASIS7_TRUSTED_FULL_PROVIDER_ARCHIVE=/absent SOURCE_SHA=sha
  export GITHUB_RUN_ID=711 GITHUB_RUN_ATTEMPT=2 OASIS7_TRUSTED_FULL_PROVIDER_ARTIFACT_ID=55
  export OASIS7_TRUSTED_FULL_PROVIDER_ATTEMPT=1 OASIS7_TRUSTED_FULL_PROVIDER_SHA256=digest
fi
prepare_full_provider_artifact
'''
            result = subprocess.run(['bash', '-c', script, 'test', str(self.checkout), 'yes' if use_handoff else 'no'],
                                    capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, status, result.stderr)
            self.assertEqual(result.stdout.splitlines(), [expected])

    def test_prod_consumer_rejects_prs_and_mismatched_workflow(self):
        trusted = {
            'GITHUB_ACTIONS': 'true', 'GITHUB_REPOSITORY': handoff.REPOSITORY,
            'GITHUB_REF': 'refs/heads/main', 'GITHUB_WORKFLOW_REF': handoff.WORKFLOW,
            'GITHUB_SHA': self.source, 'GITHUB_WORKFLOW_SHA': self.source,
            'GITHUB_JOB': 'full-regression', 'GITHUB_EVENT_NAME': 'schedule',
            'RUNNER_ENVIRONMENT': 'github-hosted', 'RUNNER_OS': 'Linux', 'RUNNER_ARCH': 'X64',
        }
        handoff.trusted_consumer(trusted, self.source)
        for name, changed in [('GITHUB_EVENT_NAME', 'pull_request'), ('GITHUB_WORKFLOW_SHA', '1' * 40),
                              ('GITHUB_JOB', 'candidate-full-regression'), ('GITHUB_REF', 'refs/pull/9/merge')]:
            with self.subTest(name=name), self.assertRaises(ValueError):
                handoff.trusted_consumer(trusted | {name: changed}, self.source)

        self.git('branch', '-M', 'main')
        event = self.directory / 'dispatch.json'
        dispatch = trusted | {'GITHUB_EVENT_NAME': 'workflow_dispatch', 'GITHUB_EVENT_PATH': str(event)}
        for ref in ('main', self.source):
            with self.subTest(ref=ref):
                event.write_text(json.dumps({'inputs': {'run_mode': 'full', 'source_ref': ref}}))
                selected_source = self.git('rev-parse', '--verify', f'{ref}^{{commit}}').strip()
                handoff.trusted_consumer(dispatch, selected_source)
        old = self.git('-c', 'user.name=fixture', '-c', 'user.email=fixture@example.invalid',
                       'commit-tree', f'{self.source}^{{tree}}', '-m', 'historical').strip()
        event.write_text(json.dumps({'inputs': {'run_mode': 'full', 'source_ref': old}}))
        with self.assertRaisesRegex(ValueError, 'exact trusted full regression job'):
            handoff.trusted_consumer(dispatch, old)


    def test_protected_builtin_checkout_requires_the_exact_precreated_distfs_leaf(self):
        # The original sync script runs mkdir -p for this leaf before its
        # candidate-only branch. An existing leaf needs no checkout writes.
        root = self.directory / 'protected'
        root.mkdir()
        leaf = root / '.distfs/builtin_wasm/blobs'
        root.chmod(0o555)
        try:
            original = subprocess.run(['mkdir', '-p', str(leaf)], capture_output=True, check=False)
            if os.geteuid() != 0:
                self.assertNotEqual(original.returncode, 0)
            else:
                self.assertTrue(leaf.is_dir())
            root.chmod(0o755)
            leaf.mkdir(parents=True, exist_ok=True)
            for path in (leaf, leaf.parent, leaf.parent.parent, root):
                path.chmod(0o555)
            subprocess.run(['mkdir', '-p', str(leaf)], check=True)
            self.assertEqual(list(leaf.iterdir()), [])
        finally:
            for path in (root, leaf.parent.parent, leaf.parent, leaf):
                if path.exists():
                    path.chmod(0o755)

    def test_builtin_transport_rejects_foreign_origin_nonapproved_bytes_and_missing_module(self):
        builtins = import_module('ci-trusted-full-builtins')
        metadata = self.checkout / '.tmp/runtime-sync-current.fixture'
        metadata.mkdir(parents=True)
        inventory = {}
        for ident in range(37):
            module = 'm1.power.storage' if ident == 36 else f'm1.fixture.{ident}'
            body = f'fixture bytes {ident}'.encode()
            inventory[module] = hashlib.sha256(body).hexdigest()
            (metadata / (module + '.wasm')).write_bytes(body)
        report = metadata.parent / 'release_gate_runtime_sync/current-source-freshness.json'
        report.parent.mkdir()
        report.write_text(json.dumps(dict(metadata_dir=str(metadata), module_hashes=inventory,
                                          source=self.source, purpose='current-source-freshness',
                                          native_candidate_checks=['m1', 'm4', 'm5'],
                                          approved_active_hashes_match=True,
                                          release_identity_generated=False)))
        archive = self.directory / 'builtins.tar'
        with mock.patch.object(builtins.baseline, 'source_contract', return_value={'approved': inventory}), \
                mock.patch.object(builtins, 'subprocess') as command:
            process = command.run
            builtins.build(self.checkout, self.source, '711', '1', archive)
            self.assertEqual(process.call_args.args[0], ['bash', 'scripts/package-runtime-sync-check.sh', self.source])
            digest = hashlib.sha256(archive.read_bytes()).hexdigest()
            options = dict(root=self.checkout, archive=archive, target=self.directory / 'material',
                           source=self.source, run='711', current_attempt='2', producer_attempt='1',
                           artifact_id='55', sha=digest)
            for index, invalid in enumerate(({'run': '712'}, {'producer_attempt': '3'}, {'sha': '0' * 64})):
                with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                    builtins.consume(**(options | {'target': self.directory / f'invalid-{index}'} | invalid))
            original = self.archive
            self.archive = archive
            first_wasm = next(iter(inventory)) + '.wasm'
            artifact_root = ROOT / 'crates/oasis7_runtime/src/world/artifacts'
            historical = builtins.baseline.hashes((artifact_root / 'm1_builtin_modules.sha256').read_bytes())
            storage = 'm1.power.storage'
            current = (metadata / f'{storage}.wasm').read_bytes()

            def legacy_storage_seal(rows):
                for entry, data in rows:
                    if entry.name == builtins.SEAL:
                        data = data.replace(hashlib.sha256(current).hexdigest().encode(), historical[storage].encode())
                    yield entry, data

            for index, change in enumerate((
                    lambda rows: [(entry, b'/forged') if entry.name == first_wasm else (entry, data)
                                  for entry, data in rows],
                    lambda rows: [(entry, data) for entry, data in rows if entry.name != first_wasm],
                    legacy_storage_seal)):
                altered = self.rewrite(change, name=f'invalid-builtin-{index}.tar')
                with self.assertRaises(ValueError):
                    builtins.consume(**(options | dict(target=self.directory / f'rewrite-{index}',
                                     archive=altered['archive'], sha=altered['expected_digest'])))
            self.archive = original

            self.assertEqual(process.call_count, 1)
            builtins.consume(**options)
            self.assertEqual(process.call_count, 2)
            self.assertIn('hydrate_builtin_wasm', process.call_args.args[0])
            self.assertTrue((self.checkout / '.distfs/builtin_wasm').is_dir())
            material_list = (options['target'] / 'verified.sha256').read_text().splitlines()
            self.assertEqual(dict(line.split() for line in material_list), inventory)

            distfs = self.checkout / '.distfs/builtin_wasm'
            distfs.rmdir()  # Empty directory created by the mocked cold import.
            target = options['target']
            marker = target / 'verified.sha256'
            marker.write_text('old manifest')
            (target / first_wasm).write_bytes(b'old module')
            imports = []

            def check_hydration(args, *, cwd, check):
                self.assertEqual(cwd, self.checkout)
                self.assertTrue(check)
                self.assertIn('hydrate_builtin_wasm', args)
                stage = Path(args[args.index('--built-dir') + 1])
                self.assertEqual(stage.parent, target.parent)
                self.assertNotEqual(stage, target)
                self.assertEqual(stage.stat().st_mode & 0o777, 0o700)
                self.assertNotIn(stage, imports)
                imports.append(stage)
                manifest = Path(args[args.index('--manifest') + 1])
                self.assertEqual(manifest, stage / 'verified.sha256')
                material_list = manifest.read_text().splitlines()
                self.assertEqual(dict(line.split() for line in material_list), inventory)
                self.assertEqual((stage / first_wasm).read_bytes(), (metadata / first_wasm).read_bytes())
                if len(imports) == 1:
                    raise subprocess.CalledProcessError(1, args)

            process.side_effect = check_hydration
            # Even a failed hydrator retires only its own import. DistFS
            # remains separately protected against reuse on the next attempt.
            with self.assertRaises(subprocess.CalledProcessError):
                builtins.consume(**options)
            self.assertEqual(marker.read_text(), 'old manifest')
            self.assertFalse(imports[0].exists())
            self.assertTrue(distfs.is_dir())
            with self.assertRaises(FileExistsError):
                builtins.consume(**options)
            distfs.rmdir()  # Empty directory created above in this test checkout.

            builtins.consume(**options)
            self.assertEqual(process.call_count, 4)
            self.assertTrue(distfs.is_dir())
            self.assertFalse(imports[1].exists())
            self.assertEqual(marker.read_text(), 'old manifest')
            self.assertEqual((target / first_wasm).read_bytes(), b'old module')
            self.assertEqual(list(target.parent.glob('material-*')), [])

            link = self.directory / 'linked'
            link.symlink_to(target, target_is_directory=True)
            for invalid in (link, link / 'child', marker):
                with self.subTest(target=invalid), self.assertRaises(ValueError):
                    builtins.consume(**(options | dict(target=invalid)))
            self.assertEqual(process.call_count, 4)

    def test_real_active_storage_manifest_keeps_historical_identity_separate(self):
        builtins = import_module('ci-trusted-full-builtins')
        root = ROOT
        source = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=root, text=True).strip()
        artifacts = root / 'crates/oasis7_runtime/src/world/artifacts'
        active = builtins.baseline.hashes((artifacts / 'm1_storage_power_v0_2_0.sha256').read_bytes())
        legacy = builtins.baseline.hashes((artifacts / 'm1_builtin_modules.sha256').read_bytes())
        observed = builtins.module_paths(source)
        self.assertEqual(len(observed), 37)
        self.assertEqual(observed['m1.power.storage.wasm'], active['m1.power.storage'])
        self.assertNotEqual(observed['m1.power.storage.wasm'], legacy['m1.power.storage'])

    def test_candidate_consumer_and_producer_gate(self):
        event = self.directory / 'candidate-dispatch.json'
        event.write_text(json.dumps({'inputs': {'run_mode': 'full', 'source_ref': self.source}}))
        candidate = {
            'GITHUB_ACTIONS': 'true', 'GITHUB_REPOSITORY': handoff.REPOSITORY,
            'GITHUB_REF': 'refs/heads/topic', 'GITHUB_SHA': '1' * 40,
            'GITHUB_WORKFLOW_SHA': '2' * 40, 'GITHUB_JOB': 'candidate-full-regression',
            'GITHUB_EVENT_NAME': 'workflow_dispatch', 'GITHUB_EVENT_PATH': str(event),
            'RUNNER_ENVIRONMENT': 'github-hosted', 'RUNNER_OS': 'Linux', 'RUNNER_ARCH': 'X64',
        }
        handoff.candidate_consumer(candidate)
        for name, changed in [('GITHUB_EVENT_NAME', 'schedule'), ('GITHUB_EVENT_NAME', 'pull_request'),
                              ('GITHUB_JOB', 'full-regression'), ('GITHUB_REPOSITORY', 'other/repo'),
                              ('GITHUB_ACTIONS', 'false')]:
            with self.subTest(name=name, changed=changed), self.assertRaises(ValueError):
                handoff.candidate_consumer(candidate | {name: changed})
        bad_event = self.directory / 'bad-dispatch.json'
        bad_event.write_text(json.dumps({'inputs': {'run_mode': 'other'}}))
        with self.assertRaises(ValueError):
            handoff.candidate_consumer(candidate | {'GITHUB_EVENT_PATH': str(bad_event)})

        driver = (ROOT / 'scripts/ci-tests.sh').read_text()
        original = 'prepare_full_provider_artifact() {'
        command = original + driver.split(original, 1)[1].split('\n}\n', 1)[0] + '\n}\n'
        for extra_env, expected in (
                ({}, 'ci-trusted-full-provider.py consume --root'),
                ({'OASIS7_FULL_PROVIDER_CANDIDATE': '1'}, 'ci-trusted-full-provider.py consume --candidate --root'),
                ({'GITHUB_JOB': 'candidate-full-regression'}, 'ci-trusted-full-provider.py consume --candidate --root')):
            script = command + r'''
run() { printf '%s %s %s %s\n' "${2##*/}" "$3" "$4" "$5"; return 19; }
repo_root=$1; driver_dir=$repo_root; ci_python=python3
export OASIS7_TRUSTED_FULL_PROVIDER_ARCHIVE=/absent SOURCE_SHA=sha
export GITHUB_RUN_ID=711 GITHUB_RUN_ATTEMPT=2 OASIS7_TRUSTED_FULL_PROVIDER_ARTIFACT_ID=55
export OASIS7_TRUSTED_FULL_PROVIDER_ATTEMPT=1 OASIS7_TRUSTED_FULL_PROVIDER_SHA256=digest
prepare_full_provider_artifact
'''
            result = subprocess.run(['bash', '-c', script, 'test', str(self.checkout)],
                                    env=os.environ | extra_env, capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 19, result.stderr)
            self.assertTrue(result.stdout.strip().startswith(expected), result.stdout)

        producer = str(ROOT / 'scripts/ci-full-provider-producer.sh')
        for kind, job_name in (('candidate-provider', 'candidate-full-regression-provider'),
                               ('candidate-builtins', 'candidate-full-regression-builtins')):
            cmd = ['bash', '-c', 'source "$1"; verify_candidate_provider_job "$2" "$3"', 'cand-auth',
                   producer, self.source, kind]
            env_ok = dict(os.environ, **(candidate | {'GITHUB_JOB': job_name}))
            self.assertEqual(subprocess.run(cmd, env=env_ok, check=False).returncode, 0)
            self.assertNotEqual(subprocess.run(cmd, env=env_ok | {'GITHUB_JOB': 'full-regression-provider'}, check=False).returncode, 0)
            self.assertNotEqual(subprocess.run(cmd, env=env_ok | {'GITHUB_EVENT_NAME': 'schedule'}, check=False).returncode, 0)


if __name__ == '__main__':
    unittest.main()
