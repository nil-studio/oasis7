#!/usr/bin/env python3
"""Run the real Action reader under actual dependency/compiler contracts.

This is a profile postcondition, never a nested Cargo unit test.
All cases run under this worktree's target and exercise the public SnapshotView API.
"""
from concurrent.futures import ThreadPoolExecutor
import importlib.util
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
FAST_CASES = (CASES[0], CASES[2], CASES[4])
REQUIRED_CASES = (CASES[0],)
_CMD_SPEC = importlib.util.spec_from_file_location(
    'ci_local_check_command', ROOT / 'scripts/ci-local-check-command.py')
_CMD_MOD = importlib.util.module_from_spec(_CMD_SPEC)
_CMD_SPEC.loader.exec_module(_CMD_MOD)
JSON_FEATURES_LOCAL_MANIFESTS = _CMD_MOD.JSON_FEATURES_LOCAL_MANIFESTS
requires_direct_full_json_features_path = _CMD_MOD.requires_direct_full_json_features_path
requires_full_json_features_path = _CMD_MOD.requires_full_json_features_path


def parse_tier(argv=None, env=None) -> str:
    args = list(sys.argv[1:] if argv is None else argv)
    env = os.environ if env is None else env
    if not args:
        if (env.get('OASIS7_LOCAL_CHECK') != '1'
                and env.get('OASIS7_ACTION_JSON_FEATURES_VERIFIED_TIER') == 'fast'):
            return 'fast'
        return 'full'
    if args == ['--tier', 'full']:
        return 'full'
    if args == ['--tier', 'required']:
        return 'required'
    sys.stderr.write(f'usage: {Path(__file__).name} [--tier required|full]\n')
    raise SystemExit(2)


def cases_for_tier(tier: str):
    if tier == 'required':
        return REQUIRED_CASES
    if tier == 'fast':
        return FAST_CASES
    if tier == 'full':
        return CASES
    raise ValueError(f'unsupported json features tier: {tier}')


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


def _link_or_copy(src_file: Path, dst_file: Path):
    try:
        os.link(src_file, dst_file)
    except OSError:
        shutil.copy2(src_file, dst_file)


def _seed_feature_target(source_target: Path, dest_target: Path):
    # Cargo and rustc overwrite `.fingerprint/**`, `*.d`, and `build/*` status files
    # in place with `O_TRUNC`; always copy mutable metadata so parallel workers can
    # never mutate `source_target` inodes, and hardlink only immutable binaries.
    immutable_exts = {'.rlib', '.rmeta', '.so', '.dylib', '.dll'}
    mutable_build_names = {'invoked.timestamp', 'output', 'root-output', 'stderr'}
    for sub in ('debug/deps', 'debug/build', 'debug/.fingerprint'):
        src_root = source_target / sub
        if not src_root.is_dir():
            continue
        dst_root = dest_target / sub
        for dirpath, _, filenames in os.walk(src_root):
            rel = os.path.relpath(dirpath, src_root)
            rel_parts = () if rel == '.' else Path(rel).parts
            cur_dst = dst_root if rel == '.' else dst_root / rel
            cur_dst.mkdir(parents=True, exist_ok=True)
            for filename in filenames:
                if filename.endswith('.lock'):
                    continue
                if sub == 'debug/deps' and rel == '.' and '.' not in filename:
                    continue
                src_file = Path(dirpath) / filename
                if src_file.is_symlink():
                    continue
                dst_file = cur_dst / filename
                suffix = src_file.suffix
                if sub == 'debug/.fingerprint' or suffix in {'.d', '.timestamp'}:
                    shutil.copy2(src_file, dst_file)
                elif sub == 'debug/deps':
                    if suffix in immutable_exts:
                        _link_or_copy(src_file, dst_file)
                    else:
                        shutil.copy2(src_file, dst_file)
                else:
                    if 'out' in rel_parts or filename in mutable_build_names:
                        shutil.copy2(src_file, dst_file)
                    else:
                        _link_or_copy(src_file, dst_file)


def main(argv=None):
    tier = parse_tier(argv)
    selected_cases = cases_for_tier(tier)
    manifest = ROOT / 'tools/action_seed_codegen/tests/fixtures/json_features/Cargo.toml'
    target = ROOT / 'target'
    if target.is_symlink():
        raise SystemExit('fixture target must be this worktree target')
    real_rustc = shutil.which('rustc')
    if real_rustc is None:
        raise SystemExit('rustc is required')
    workers = resolve_worker_count(case_count=len(selected_cases))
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
            for name, feature, unsupported in selected_cases:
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
                case_result_files = {name: run_dir / f'{name}.jsonl' for name, _, _ in selected_cases}
                records_by_name = {}
                base_name, base_feature, base_unsupported = selected_cases[0]
                unknown_case = next(
                    (case for case in selected_cases[1:] if case[0] == 'unknown_rustc'),
                    None,
                )
                seeded_cases = [case for case in selected_cases[1:] if case[0] != 'unknown_rustc']
                if unknown_case is not None:
                    unknown_dir = parallel_root / unknown_case[0]
                    unknown_dir.mkdir(parents=True, exist_ok=True)
                    wave0_unknown_jobs = max(1, cpus // 2)
                    wave0_base_jobs = max(1, cpus - wave0_unknown_jobs)
                else:
                    wave0_base_jobs = build_jobs
                with ThreadPoolExecutor(max_workers=workers) as pool:
                    # `unknown_rustc` compiles under a distinct `RUSTC` fingerprint and does
                    # not seed from `target`, so overlap it with `normal` from T=0 when selected.
                    unknown_future = (
                        pool.submit(
                            _run_case, *unknown_case,
                            manifest=manifest,
                            case_target=unknown_dir,
                            wrapper=wrapper,
                            case_results=case_result_files[unknown_case[0]],
                            build_jobs=wave0_unknown_jobs,
                        )
                        if unknown_case is not None else None
                    )
                    base_future = pool.submit(
                        _run_case, base_name, base_feature, base_unsupported,
                        manifest=manifest,
                        case_target=target,
                        wrapper=wrapper,
                        case_results=case_result_files[base_name],
                        build_jobs=wave0_base_jobs,
                    )
                    _, base_record = base_future.result()
                    records_by_name[base_name] = base_record
                    if not (base_record.get('passed') is True and base_record.get('count_ok') is True):
                        if unknown_future is not None:
                            unknown_future.result()
                        if case_result_files[base_name].is_file():
                            results.write_text(case_result_files[base_name].read_text())
                        return 1
                    futures = [unknown_future] if unknown_future is not None else []
                    active_siblings = len(seeded_cases) + (
                        1 if (unknown_future is not None and not unknown_future.done()) else 0
                    )
                    active_workers = min(workers, max(1, active_siblings))
                    seeded_build_jobs = (
                        None if active_workers == 1
                        else max(1, (cpus + active_workers - 1) // active_workers)
                    )
                    for name, feature, unsupported in seeded_cases:
                        case_dir = parallel_root / name
                        case_dir.mkdir(parents=True, exist_ok=True)
                        _seed_feature_target(target, case_dir)
                        futures.append(
                            pool.submit(
                                _run_case, name, feature, unsupported,
                                manifest=manifest,
                                case_target=case_dir,
                                wrapper=wrapper,
                                case_results=case_result_files[name],
                                build_jobs=seeded_build_jobs,
                            )
                        )
                    for future in futures:
                        name, record = future.result()
                        records_by_name[name] = record
                merged_lines = []
                all_passed = True
                for name, _, _ in selected_cases:
                    record = records_by_name[name]
                    if not (record.get('passed') is True and record.get('count_ok') is True):
                        all_passed = False
                    if case_result_files[name].is_file():
                        merged_lines.extend(case_result_files[name].read_text().splitlines())
                results.write_text('\n'.join(merged_lines) + ('\n' if merged_lines else ''))
                if not all_passed:
                    return 1
        records = [json.loads(line) for line in results.read_text().splitlines()]
        expected = {(suite, name) for suite, _, _ in SUITES for name, _, _ in selected_cases}
        actual = {(record.get('suite'), record.get('test_name')) for record in records}
        return 0 if (len(records) == len(expected) and actual == expected
                     and all(record.get('passed') is True and record.get('count_ok') is True
                             for record in records)) else 1


if __name__ == '__main__':
    sys.exit(main())
