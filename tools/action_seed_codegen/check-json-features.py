#!/usr/bin/env python3
"""Run the real Action reader under actual dependency/compiler contracts.

This is a profile postcondition, never a nested Cargo unit test.
All cases run under this worktree's target and exercise the public SnapshotView API.
"""
from concurrent.futures import ThreadPoolExecutor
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
RULE_TEST_PREFIX = 'rule_contract_tests::'
SUITES = (
    ('action-reader-allocation-contract', ('--exact', TEST), 1),
    ('rule-reader-json-contract', (RULE_TEST_PREFIX,), 9),
)
CASES = (('normal', None, False), ('raw_value', 'raw', False),
         ('preserve_order', 'preserve', True), ('arbitrary_precision', 'arbitrary', True),
         ('unknown_rustc', None, True),
         ('raw_float_roundtrip', 'raw,float_roundtrip', False))


def resolve_worker_count(case_count=len(CASES), env=None, cpu_count=None):
    env = os.environ if env is None else env
    if env.get('OASIS7_LOCAL_CHECK') == '1':
        return 1
    raw = env.get('OASIS7_ACTION_JSON_FEATURES_WORKERS')
    if raw:
        try:
            requested = int(raw)
        except ValueError as exc:
            raise SystemExit(f'invalid OASIS7_ACTION_JSON_FEATURES_WORKERS: {raw}') from exc
        return max(1, min(case_count, requested))
    cpus = max(1, (os.cpu_count() or 1) if cpu_count is None else cpu_count)
    return max(1, min(case_count, min(3, cpus)))


def _run_case(name, feature, unsupported, *, manifest, case_target, wrapper,
              case_results, build_jobs):
    environment = dict(os.environ)
    environment.pop('RUSTC_WRAPPER', None)
    environment.pop('OASIS7_EXPECT_UNSUPPORTED_JSON_LAYOUT', None)
    environment['CARGO_INCREMENTAL'] = '0'
    environment['CARGO_PROFILE_DEV_DEBUG'] = '0'
    environment['CARGO_PROFILE_TEST_DEBUG'] = '0'
    if build_jobs is not None:
        environment['CARGO_BUILD_JOBS'] = str(build_jobs)
    if unsupported:
        environment['OASIS7_EXPECT_UNSUPPORTED_JSON_LAYOUT'] = '1'
    if name == 'unknown_rustc':
        environment['RUSTC'] = str(wrapper)
    command = ['env', '-u', 'RUSTC_WRAPPER', 'cargo', 'test', '--locked',
               '--manifest-path', str(manifest), '--target-dir', str(case_target), '--lib']
    if feature:
        command.extend(['--features', feature])
    for suite, selection, expected_count in SUITES:
        invocation = command + ['--', *selection, '--test-threads=1']
        record = run(invocation, ROOT, environment, suite, name,
                     case_results, expected_count=expected_count,
                     timeout_seconds=600, heartbeat_seconds=20)
        if not (record.get('passed') is True and record.get('count_ok') is True):
            return name, record
    return name, record


def main():
    manifest = ROOT / 'tools/action_seed_codegen/tests/fixtures/json_features/Cargo.toml'
    target = ROOT / 'target'
    if target.is_symlink():
        raise SystemExit('fixture target must be this worktree target')
    real_rustc = shutil.which('rustc')
    if real_rustc is None:
        raise SystemExit('rustc is required')
    workers = resolve_worker_count()
    cpus = max(1, os.cpu_count() or 1)
    build_jobs = max(1, (cpus + workers - 1) // workers) if workers > 1 else None
    artifacts = target / 'action-reader-feature-results'
    artifacts.mkdir(parents=True, exist_ok=True)
    targets_root = target / 'action-reader-feature-targets'
    if workers > 1:
        targets_root.mkdir(parents=True, exist_ok=True)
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
        run_dir = Path(tempfile.mkdtemp(prefix='run-', dir=artifacts))
        results = run_dir / 'results.jsonl'
        if workers == 1:
            for name, feature, unsupported in CASES:
                _, record = _run_case(
                    name, feature, unsupported,
                    manifest=manifest, case_target=target, wrapper=wrapper,
                    case_results=results, build_jobs=None,
                )
                if not (record.get('passed') is True and record.get('count_ok') is True):
                    return 1
        else:
            with tempfile.TemporaryDirectory(prefix='run-', dir=targets_root) as parallel_targets:
                parallel_root = Path(parallel_targets)
                case_result_files = {name: run_dir / f'{name}.jsonl' for name, _, _ in CASES}
                records_by_name = {}
                with ThreadPoolExecutor(max_workers=workers) as pool:
                    futures = [
                        pool.submit(
                            _run_case, name, feature, unsupported,
                            manifest=manifest,
                            case_target=parallel_root / name,
                            wrapper=wrapper,
                            case_results=case_result_files[name],
                            build_jobs=build_jobs,
                        )
                        for name, feature, unsupported in CASES
                    ]
                    for future in futures:
                        name, record = future.result()
                        records_by_name[name] = record
                merged_lines = []
                all_passed = True
                for name, _, _ in CASES:
                    record = records_by_name[name]
                    if not (record.get('passed') is True and record.get('count_ok') is True):
                        all_passed = False
                    if case_result_files[name].is_file():
                        merged_lines.extend(case_result_files[name].read_text().splitlines())
                results.write_text('\n'.join(merged_lines) + ('\n' if merged_lines else ''))
                if not all_passed:
                    return 1
        records = [json.loads(line) for line in results.read_text().splitlines()]
        expected = {(suite, name) for suite, _, _ in SUITES for name, _, _ in CASES}
        actual = {(record.get('suite'), record.get('test_name')) for record in records}
        return 0 if (len(records) == len(expected) and actual == expected
                     and all(record.get('passed') is True and record.get('count_ok') is True
                             for record in records)) else 1


if __name__ == '__main__':
    sys.exit(main())
