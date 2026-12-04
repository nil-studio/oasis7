#!/usr/bin/env python3
"""Run the real Action reader under five actual dependency/compiler contracts.

This is a sequential profile postcondition, never a nested Cargo unit test.
All cases share this worktree's target and exercise the public SnapshotView API.
"""
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'scripts'))
from ci_process_runner import run

TEST = 'tests::actual_unified_json_features_gate_the_public_action_reader_before_source_or_allocation'
CASES = (('normal', None, False), ('raw_value', 'raw', False),
         ('preserve_order', 'preserve', True), ('arbitrary_precision', 'arbitrary', True),
         ('unknown_rustc', None, True))


def main():
    manifest = ROOT / 'tools/action_seed_codegen/tests/fixtures/json_features/Cargo.toml'
    target = ROOT / 'target'
    if target.is_symlink():
        raise SystemExit('fixture target must be this worktree target')
    real_rustc = shutil.which('rustc')
    if real_rustc is None:
        raise SystemExit('rustc is required')
    with tempfile.TemporaryDirectory(prefix='o7-action-features-') as temporary:
        directory = Path(temporary)
        wrapper = directory / 'unqualified-rustc'
        wrapper.write_text('#!' + sys.executable + '\nimport os,subprocess,sys\n'
                           + 'compiler=' + repr(real_rustc) + '\n'
                           + 'if sys.argv[1:] == ["-vV"]:\n'
                           + ' p=subprocess.run([compiler,"-vV"],capture_output=True,check=True)\n'
                           + ' sys.stdout.buffer.write(p.stdout.replace(b"release: 1.96.0",b"release: 1.96.1"))\n'
                           + 'else: os.execv(compiler,[compiler,*sys.argv[1:]])\n')
        wrapper.chmod(0o700)
        artifacts = target / 'action-reader-feature-results'
        artifacts.mkdir(parents=True, exist_ok=True)
        results = Path(tempfile.mkdtemp(prefix='run-', dir=artifacts)) / 'results.jsonl'
        for name, feature, unsupported in CASES:
            environment = dict(os.environ)
            environment.pop('RUSTC_WRAPPER', None)
            environment.pop('OASIS7_EXPECT_UNSUPPORTED_JSON_LAYOUT', None)
            environment['CARGO_BUILD_JOBS'] = '1'
            environment['CARGO_INCREMENTAL'] = '0'
            environment['CARGO_PROFILE_DEV_DEBUG'] = '0'
            environment['CARGO_PROFILE_TEST_DEBUG'] = '0'
            if unsupported:
                environment['OASIS7_EXPECT_UNSUPPORTED_JSON_LAYOUT'] = '1'
            if name == 'unknown_rustc':
                environment['RUSTC'] = str(wrapper)
            command = ['env', '-u', 'RUSTC_WRAPPER', 'cargo', 'test', '--locked',
                       '--manifest-path', str(manifest), '--target-dir', str(target), '--lib']
            if feature:
                command.extend(['--features', feature])
            command.extend(['--', '--exact', TEST, '--test-threads=1'])
            record = run(command, ROOT, environment, 'action-reader-allocation-contract', name,
                         results, expected_count=1, timeout_seconds=600, heartbeat_seconds=20)
            if not (record.get('passed') is True and record.get('count_ok') is True):
                return 1
        records = [json.loads(line) for line in results.read_text().splitlines()]
        return 0 if len(records) == len(CASES) else 1


if __name__ == '__main__':
    sys.exit(main())
