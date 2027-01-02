#!/usr/bin/env python3
"""Record one actual ci-tests.sh command; the parent owns deadlines and cleanup."""
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

TOOL_GROUPS = frozenset(('baseline', 'codex_agent_config_validation',
                       'doc_checker_contracts', 'cargo_tooling_contracts', 'compile_metrics'))
FIXTURE_GROUPS = frozenset(('doc_checker_contracts', 'cargo_tooling_contracts', 'compile_metrics'))
VIEWER_FIXTURE_GROUPS = frozenset(('viewer_js_required', 'viewer_performance_report'))


def viewer_fixture_command(command, group):
    return group in VIEWER_FIXTURE_GROUPS and (
        any(arg.endswith(('.test.sh', '.test.py', '.test.mjs', '-test.sh')) or '/test_' in arg
            for arg in command)
        or ('npm' in command and 'run' in command and 'test:frontend-structure' in command))


FULL_JSON_FEATURE_CASES = (
    'normal', 'raw_value', 'preserve_order', 'arbitrary_precision',
    'unknown_rustc', 'raw_float_roundtrip',
)
FAST_JSON_FEATURE_CASES = (
    'normal', 'preserve_order',
)
REQUIRED_JSON_FEATURE_CASES = ('normal',)
JSON_FEATURES_LOCAL_MANIFESTS = frozenset(
    f'crates/{package}/Cargo.toml'
    for package in (
        'oasis7_agent_api',
        'oasis7_cas',
        'oasis7_client_api',
        'oasis7_domain_types',
        'oasis7_formal_execution',
        'oasis7_formal_incremental',
        'oasis7_formal_protocol',
        'oasis7_proto',
        'oasis7_wasm_abi',
        'oasis7_world_state',
        'oasis7_world_state_control',
        'oasis7_world_state_effects',
        'oasis7_world_state_owned_graph',
        'oasis7_world_state_publications',
        'oasis7_world_state_records',
        'oasis7_world_state_rules',
    )
)


JSON_FEATURES_DIRECT_EXACT_ESCALATION_PATHS = frozenset((
    'Cargo.lock',
    'rust-toolchain.toml',
    '.cargo/config',
    '.cargo/config.toml',
    'build.rs',
    'scripts/ci-tests.sh',
    'scripts/ci-local-check-command.py',
    'scripts/check-local.py',
    'crates/oasis7_world_state/src/control_page_cbor.rs',
    'crates/oasis7_world_state_effects/src/control_page_cbor.rs',
    'crates/oasis7_world_state_owned_graph/src/control_page_cbor.rs',
    'crates/oasis7_world_state_publications/src/control_page_cbor.rs',
    'crates/oasis7_world_state_rules/src/control_page_cbor.rs',
    'crates/oasis7_world_state_control/src/control_page_cbor.rs',
    'crates/oasis7_world_state_control/src/snapshot_view.rs',
    'crates/oasis7_world_state/src/control_page_read.rs',
    'crates/oasis7_world_state_effects/src/control_page_read.rs',
    'crates/oasis7_world_state/src/indexed_actions.rs',
    'crates/oasis7_world_state_effects/src/indexed_actions.rs',
    'crates/oasis7_world_state/src/world_event_reader.rs',
    'crates/oasis7_world_state_effects/src/world_event_reader.rs',
    'crates/oasis7_world_state/src/rules.rs',
    'crates/oasis7_world_state_records/src/rules.rs',
    'crates/oasis7_world_state_owned_graph/src/rules.rs',
))
JSON_FEATURES_EXACT_ESCALATION_PATHS = JSON_FEATURES_DIRECT_EXACT_ESCALATION_PATHS | frozenset((
    'Cargo.toml',
))
JSON_FEATURES_DIRECT_ESCALATION_PREFIXES = (
    'tools/action_seed_codegen/',
    'crates/oasis7_world_state/src/action_reader',
    'crates/oasis7_world_state_effects/src/action_reader',
    'crates/oasis7_world_state/src/module_output_wire',
    'crates/oasis7_world_state_effects/src/module_output_wire',
    'crates/oasis7_world_state/src/rule_json_reader',
    'crates/oasis7_world_state_owned_graph/src/rule_json_reader',
    'crates/oasis7_agent_api/src/world_action/test_data/',
    'fixtures/action_serde_v2/',
)
JSON_FEATURES_ESCALATION_PREFIXES = JSON_FEATURES_DIRECT_ESCALATION_PREFIXES + (
    'scripts/',
    '.github/',
)


def _normalize_repo_path(path):
    if not isinstance(path, str) or any(0xDC80 <= ord(ch) <= 0xDCFF for ch in path):
        return None
    normalized = path.replace('\\', '/')
    if normalized.startswith('/') or '//' in normalized:
        return None
    while normalized.startswith('./'):
        normalized = normalized[2:]
    normalized = normalized.rstrip('/')
    if (not normalized or normalized in ('.', '..')
            or '/./' in f'/{normalized}/' or '/../' in f'/{normalized}/'):
        return None
    return normalized


def requires_direct_full_json_features_path(path):
    normalized = _normalize_repo_path(path)
    if normalized is None:
        return True
    if (normalized in JSON_FEATURES_DIRECT_EXACT_ESCALATION_PATHS
            or normalized in JSON_FEATURES_LOCAL_MANIFESTS):
        return True
    if normalized.endswith(('/Cargo.lock', '/build.rs')):
        return True
    return normalized.startswith(JSON_FEATURES_DIRECT_ESCALATION_PREFIXES)


def requires_full_json_features_path(path):
    normalized = _normalize_repo_path(path)
    if normalized is None:
        return True
    if normalized in JSON_FEATURES_EXACT_ESCALATION_PATHS or normalized in JSON_FEATURES_LOCAL_MANIFESTS:
        return True
    if normalized.endswith(('/Cargo.lock', '/build.rs')):
        return True
    return normalized.startswith(JSON_FEATURES_ESCALATION_PREFIXES)


def allow_required_json_features_tier(plan, changed_paths, *, allow_none_profile=False):
    if not isinstance(plan, dict):
        return False
    if plan.get('scope') != 'targeted' or plan.get('test_policy_changed') is not False:
        return False
    allowed_profiles = ('pr-fast', 'main-fast', None) if allow_none_profile else ('pr-fast', 'main-fast')
    if plan.get('execution_profile') not in allowed_profiles:
        return False
    paths = list(changed_paths) if changed_paths is not None else []
    if not paths or any(not isinstance(p, str) or requires_full_json_features_path(p) for p in paths):
        return False
    return True


def json_feature_driver_tier(command):
    if not command or not command[0].endswith('/tools/action_seed_codegen/check-json-features.py'):
        return None
    if len(command) == 1 or command[1:] == ['--tier', 'full']:
        return 'full'
    if command[1:] == ['--tier', 'required']:
        return 'required'
    return None


def action_seed_fixture_command(command, group):
    if group != 'workspace_support':
        return False
    if json_feature_driver_tier(command) is not None:
        return True
    return (command[:4] == ['env', '-u', 'RUSTC_WRAPPER', 'cargo']
            and any(command[i:i + 2] == ['-p', 'action_seed_codegen']
                    for i in range(4, len(command) - 1)))


REQUIRED_VIEWER_BFR_CASES = (
    'p01-loading',
    'p02-success',
    'p03-rejected',
    'p04-signing-deferred',
    'p05-duplicate-out-of-order',
    'p06-reconnect-recovery',
    'p07-unmount-remount',
)
REQUIRED_VIEWER_BFR_CASES_CSV = ','.join(REQUIRED_VIEWER_BFR_CASES)
REQUIRED_VIEWER_BFR_VIEWPORTS_CSV = 'desktop'
FULL_VIEWER_BFR_EXPECTED_COUNT = 26
REQUIRED_VIEWER_BFR_EXPECTED_COUNT = len(REQUIRED_VIEWER_BFR_CASES)

VIEWER_ORTHOGONAL_SAFE_PREFIXES = (
    'crates/oasis7_viewer/',
    'scripts/viewer/',
    'doc/',
    'site/',
)
VIEWER_ORTHOGONAL_ESCALATION_EXACT = frozenset((
    'crates/oasis7_viewer/package.json',
    'crates/oasis7_viewer/package-lock.json',
))
VIEWER_ORTHOGONAL_ESCALATION_PREFIXES = (
    'crates/oasis7_viewer/vite',
    'crates/oasis7_viewer/scripts/finalize-software-safe-build',
    'crates/oasis7_viewer/scripts/viewer-compat-aliases',
    'crates/oasis7_viewer/scripts/viewer-local-output',
    'crates/oasis7_viewer/scripts/browser-orthogonal-',
    'crates/oasis7_viewer/software_safe_src/orthogonal_browser_',
    'crates/oasis7_viewer/software_safe_src/browser_game_protocol',
    'crates/oasis7_viewer/software_safe_src/browser_game_identity',
)

VIEWER_BFR_ESCALATION_EXACT = frozenset((
    'Cargo.toml',
    'Cargo.lock',
    'rust-toolchain.toml',
    '.cargo/config',
    '.cargo/config.toml',
    'build.rs',
    'crates/oasis7_viewer/package.json',
    'crates/oasis7_viewer/package-lock.json',
    'crates/oasis7_viewer/viewer.html',
    'crates/oasis7_viewer/software_safe_src/main.jsx',
    'crates/oasis7_viewer/software_safe_src/main.visual-test.jsx',
    'crates/oasis7_viewer/software_safe_src/viewer_app.jsx',
    'crates/oasis7_viewer/software_safe_src/viewer_application.js',
    'crates/oasis7_viewer/software_safe_src/legacy_core.js',
    'crates/oasis7_viewer/software_safe_src/pixel_world_bevy_bridge.js',
    'crates/oasis7_viewer/software_safe_src/pixel_world_mobile_safe_area.js',
    'crates/oasis7_viewer/software_safe_src/software_safe_constants.js',
    'crates/oasis7_viewer/software_safe_src/software_safe_state.js',
    'crates/oasis7_viewer/software_safe_src/target_list_window.jsx',
    'crates/oasis7_viewer/software_safe_src/viewer_authoritative_recovery_module.js',
    'crates/oasis7_viewer/software_safe_src/viewer_control_loss_module.js',
    'crates/oasis7_viewer/software_safe_src/viewer_details_panel.jsx',
    'crates/oasis7_viewer/software_safe_src/viewer_navigation.jsx',
    'crates/oasis7_viewer/software_safe_src/viewer_runtime_ack_identity.js',
    'crates/oasis7_viewer/software_safe_src/viewer_selection_projection_module.js',
    'crates/oasis7_viewer/software_safe_src/viewer_semantic_timeout_module.js',
    'crates/oasis7_viewer/software_safe_src/viewer_session_register_module.js',
    'crates/oasis7_viewer/software_safe_src/viewer_snapshot_ingestion_module.js',
    'crates/oasis7_viewer/software_safe_src/viewer_targets_panel.jsx',
    'crates/oasis7_viewer/software_safe_src/viewer_test_startup.js',
    'crates/oasis7_viewer/software_safe_src/viewer_ui_cards.jsx',
    'crates/oasis7_viewer/software_safe_src/viewer_ui_primitives.jsx',
    'crates/oasis7_viewer/software_safe_src/viewer_visual_test_assembly.js',
    'crates/oasis7_viewer/software_safe_src/viewer_world_stage_hero.jsx',
    'crates/oasis7_viewer/software_safe_src/viewer_interaction_panel.jsx',
    'crates/oasis7_viewer/software_safe_src/viewer_interaction_advanced_panels.jsx',
))
VIEWER_BFR_ESCALATION_PREFIXES = (
    '.github/',
    '.cargo/',
    'rust-toolchain',
    'crates/oasis7_viewer/vite',
    'crates/oasis7_viewer/viewer_',
    'crates/oasis7_viewer/scripts/browser-functional-regression',
    'crates/oasis7_viewer/scripts/browser_functional_regression_',
    'crates/oasis7_viewer/scripts/agent-browser-',
    'crates/oasis7_viewer/scripts/finalize-software-safe-build',
    'crates/oasis7_viewer/scripts/viewer-compat-aliases',
    'crates/oasis7_viewer/scripts/viewer-local-output',
    'crates/oasis7_viewer/scripts/viewer-static-files',
    'crates/oasis7_viewer/software_safe_src/viewer_prompt_',
    'crates/oasis7_viewer/software_safe_src/viewer_feedback_',
    'crates/oasis7_viewer/software_safe_src/viewer_ws_transport_module',
    'crates/oasis7_viewer/software_safe_src/viewer_auth_session_module',
    'crates/oasis7_viewer/software_safe_src/viewer_auth_surface_module',
    'crates/oasis7_viewer/software_safe_src/viewer_browser_race_',
    'crates/oasis7_viewer/software_safe_src/viewer_live_control_',
)


def requires_full_viewer_orthogonal_path(path):
    normalized = _normalize_repo_path(path)
    if normalized is None:
        return True
    if not normalized.startswith(VIEWER_ORTHOGONAL_SAFE_PREFIXES):
        return True
    if normalized in VIEWER_ORTHOGONAL_ESCALATION_EXACT:
        return True
    return normalized.startswith(VIEWER_ORTHOGONAL_ESCALATION_PREFIXES)


def requires_full_viewer_bfr_path(path):
    normalized = _normalize_repo_path(path)
    if normalized is None:
        return True
    if normalized in VIEWER_BFR_ESCALATION_EXACT:
        return True
    if normalized.endswith(('/Cargo.lock', '/build.rs')):
        return True
    if normalized.startswith('crates/oasis7_viewer/') and normalized.endswith(('.css', '.html')):
        return True
    if normalized.startswith('scripts/') and not normalized.startswith('scripts/viewer/'):
        return True
    return normalized.startswith(VIEWER_BFR_ESCALATION_PREFIXES)


def resolve_viewer_js_tiers(plan, changed_paths, *, allow_none_profile=False):
    full = {'orthogonal': 'full', 'bfr': 'full'}
    if not isinstance(plan, dict):
        return full
    if plan.get('scope') != 'targeted' or plan.get('test_policy_changed') is not False:
        return full
    allowed_profiles = ('pr-fast', 'main-fast', None) if allow_none_profile else ('pr-fast', 'main-fast')
    if plan.get('execution_profile') not in allowed_profiles:
        return full
    paths = list(changed_paths) if changed_paths is not None else []
    if not paths or any(not isinstance(p, str) or _normalize_repo_path(p) is None for p in paths):
        return full
    return {
        'orthogonal': 'full' if any(requires_full_viewer_orthogonal_path(p) for p in paths) else 'deferred',
        'bfr': 'full' if any(requires_full_viewer_bfr_path(p) for p in paths) else 'required',
    }


def viewer_bfr_driver_tier(command):
    bfr_idx = next(
        (i for i, arg in enumerate(command)
         if arg == 'crates/oasis7_viewer/scripts/browser-functional-regression.mjs'
         or arg.endswith('/browser-functional-regression.mjs')),
        None,
    )
    if bfr_idx is None:
        return None
    tail = list(command[bfr_idx + 1:])
    if tail in ([], ['--skip-build']):
        return 'full'
    required_flags = [
        '--cases', REQUIRED_VIEWER_BFR_CASES_CSV,
        '--viewports', REQUIRED_VIEWER_BFR_VIEWPORTS_CSV,
    ]
    if tail in (required_flags, ['--skip-build', *required_flags]):
        return 'required'
    return None


def tap_flat_evidence(output):
    """Validate Vitest's flat TAP inventory, including required skipped cases."""
    lines = output.splitlines()
    plans = [re.fullmatch(r'1\.\.(\d+)\s*', line) for line in lines if line.startswith('1..')]
    if len(plans) != 1 or plans[0] is None:
        return None, None, False
    expected = int(plans[0][1])
    rows = [re.fullmatch(r'(ok|not ok) (\d+)(?:\s+.*)?', line)
            for line in lines if re.match(r'(?:ok|not ok)\b', line)]
    if any(row is None for row in rows):
        return expected, 0, False
    numbers = [int(row[2]) for row in rows]
    completed = [row for row in rows if row[1] == 'ok'
                 and not re.search(r'\s#\s*(?:SKIP|TODO)\b', row[0], re.I)]
    valid = (expected > 0 and lines.count('TAP version 13') == 1
             and len(numbers) == expected and set(numbers) == set(range(1, expected + 1))
             and len(completed) == expected and not any(line.startswith('Bail out!') for line in lines))
    return expected, len(completed), valid


def evidence(command, output, returncode, group):
    """Require supported execution evidence for commands that claim test cases.

    Baseline contains validators and fixture self-checks, not selected business
    test targets. Its effective checks remain distinct from business cases.
    """
    expected = executed = 0
    status = 'passed' if returncode == 0 else 'failed'
    reason = 'command completed' if returncode == 0 else f'command exited {returncode}'
    structured = []
    for line in output.splitlines():
        if line.startswith('{'):
            try:
                record = json.loads(line)
            except ValueError:
                continue
            if isinstance(record, dict) and 'expected_count' in record and 'count_ok' in record:
                structured.append(record)
    rust = re.findall(r'test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored;', output)
    python = re.findall(r'Ran (\d+) tests? in [\d.]+s', output)
    node = re.findall(r'^# tests (\d+)$', output, re.M)
    is_test = ('test' in command and any(Path(arg).name == 'cargo' for arg in command))
    # Shell validator fixtures expose a command-level contract, not a libtest
    # case inventory. Do not invent a case count from a script filename.
    is_test |= any(arg.endswith(('.test.py', '.test.mjs')) or '/test_' in arg for arg in command)
    is_test |= '-m' in command and 'unittest' in command
    is_test |= any(arg.endswith('ci-test-artifacts.py') for arg in command) and 'run' in command
    is_test |= '--procedural-contract' in command or (any(arg.endswith('ci-python-control-contracts.py') for arg in command) and 'local-contract' in command)
    viewer_npm_test = ('run' in command and any(Path(arg).name == 'npm' for arg in command)
                       and any(arg in ('test:ui', 'test:frontend-structure', 'test:feedback-contract')
                               for arg in command))
    is_test |= viewer_npm_test
    browser_test = any(arg.endswith(('/browser-functional-regression.mjs', '/viewer-auth-browser-security-smoke.mjs'))
                       for arg in command)
    is_test |= browser_test
    if viewer_npm_test and 'test:ui' in command and '--reporter=tap-flat' in command:
        expected, executed, complete = tap_flat_evidence(output)
        if not complete:
            status, reason = 'incomplete', 'Vitest TAP inventory is missing, duplicated, failed or skipped'
    elif viewer_npm_test and 'test:frontend-structure' in command:
        if node:
            expected = sum(map(int, node))
            executed = sum(map(int, re.findall(r'^# pass (\d+)$', output, re.M)))
            if expected != executed:
                status, reason = 'incomplete', 'frontend Node test count mismatch or required skip'
        else:
            expected = executed = None
            status, reason = 'incomplete', 'frontend command has no Node execution counts'
    elif browser_test and not structured:
        expected = executed = None
        status, reason = 'incomplete', 'browser command has no structured execution counts'
    elif structured:
        counts = [item.get('expected_count') for item in structured]
        if any(type(value) is not int or value <= 0 for value in counts):
            status, reason = 'incomplete', 'unknown or zero expected artifact case count'
            expected = executed = None
        else:
            expected = sum(counts)
            executed = sum(item['expected_count'] for item in structured
                           if item.get('passed') is True and item.get('count_ok') is True)
            if executed != expected:
                status, reason = 'incomplete', 'artifact execution did not prove every selected case'
    elif rust:
        executed = sum(int(passed) for passed, _, _ in rust)
        expected = sum(int(passed) + int(failed) + int(ignored) for passed, failed, ignored in rust)
        declared = sum(map(int, re.findall(r'^running (\d+) tests?$', output, re.M)))
        if declared != expected or any(int(failed) or int(ignored) for _, failed, ignored in rust):
            status, reason = 'incomplete', 'Rust execution count mismatch, failure or required skip'
    elif python:
        expected = sum(map(int, python))
        skipped = sum(map(int, re.findall(r'skipped=(\d+)', output)))
        executed = expected - skipped
        if skipped or len(re.findall(r'^OK(?: \(.*\))?$', output, re.M)) != len(python):
            status, reason = 'incomplete', 'Python test completion is missing or includes required skips'
    elif node:
        expected = sum(map(int, node))
        executed = sum(map(int, re.findall(r'^# pass (\d+)$', output, re.M)))
        if expected != executed:
            status, reason = 'incomplete', 'Node test count mismatch or required skip'
    elif is_test and group not in ('baseline', 'codex_agent_config_validation'):
        expected = executed = None
        status, reason = 'incomplete', 'test command has no supported case-count evidence'
    if is_test and group != 'baseline' and expected == 0:
        status, reason = 'incomplete', 'selected test command executed zero cases'
    feature_inventory = None
    if (group == 'workspace_support' and command
            and command[0].endswith('/tools/action_seed_codegen/check-json-features.py')):
        # This specific driver proves two independent suites per real feature
        # profile. A total count alone cannot prove either suite was executed.
        driver_tier = json_feature_driver_tier(command)
        if driver_tier is None:
            status, reason = 'incomplete', 'unsupported Action/Rule feature driver arguments'
        else:
            cases = REQUIRED_JSON_FEATURE_CASES if driver_tier == 'required' else FULL_JSON_FEATURE_CASES
            required = {(suite, name): count for suite, count in (
                ('action-reader-allocation-contract', 1), ('rule-reader-json-contract', 9))
                for name in cases}
            feature_inventory = [{key: item.get(key) for key in
                                  ('suite', 'test_name', 'expected_count', 'passed', 'count_ok')}
                                 for item in structured]
            identities = [(item['suite'], item['test_name']) for item in feature_inventory]
            if (len(identities) != len(required)
                    or any(not isinstance(suite, str) or not isinstance(name, str)
                           for suite, name in identities)
                    or set(identities) != set(required)
                    or any(type(item['expected_count']) is not int
                           or item['expected_count'] != required.get((item['suite'], item['test_name']))
                           or item['passed'] is not True or item['count_ok'] is not True
                           for item in feature_inventory)):
                status, reason = 'incomplete', 'Action/Rule feature receipt inventory is incomplete or invalid'
    if (group == 'viewer_js_required' and command
            and any(arg == 'crates/oasis7_viewer/scripts/browser-functional-regression.mjs'
                    or arg.endswith('/browser-functional-regression.mjs') for arg in command)):
        bfr_tier = viewer_bfr_driver_tier(command)
        if bfr_tier is None:
            status, reason = 'incomplete', 'unsupported browser-functional-regression arguments'
        else:
            bfr_expected = (
                REQUIRED_VIEWER_BFR_EXPECTED_COUNT if bfr_tier == 'required'
                else FULL_VIEWER_BFR_EXPECTED_COUNT
            )
            if (len(structured) != 1 or expected != bfr_expected or executed != bfr_expected):
                status, reason = 'incomplete', 'browser-functional-regression case count mismatch for selected tier'
    if returncode:
        status, reason = 'failed', f'command exited {returncode}'
    if (group == 'cargo_tooling_contracts' and returncode == 0
            and any(arg.endswith('/cargo-dev-windows-toolchain.test.sh') for arg in command)):
        reason = 'Windows-only fallback is not applicable on this Linux host; no Windows cases executed'
    return dict(status=status, reason=reason, tests_expected=expected, tests_executed=executed,
                business_tests_executed=0 if (group in TOOL_GROUPS or viewer_fixture_command(command, group)
                    or action_seed_fixture_command(command, group)) else executed,
                **({'action_rule_json_receipts': feature_inventory}
                   if feature_inventory is not None else {}))


def write_record(path, value):
    temporary = path.with_suffix('.tmp')
    temporary.write_text(json.dumps(value, ensure_ascii=True, sort_keys=True, indent=2) + '\n')
    os.replace(temporary, path)


def summaries(path):
    """Read count/completion lines without loading a heavy build log in memory."""
    selected = []
    with path.open('rb') as stream:
        while True:
            line = stream.readline(65537)
            if not line:
                break
            if not line.endswith(b'\n') and len(line) > 65536:
                while line and not line.endswith(b'\n'):
                    line = stream.readline(65537)
                continue
            if (b'test result:' in line or line.startswith((b'running ', b'Ran ', b'OK', b'# ', b'{',
                                                           b'TAP version ', b'1..', b'ok ', b'not ok ', b'Bail out!'))):
                selected.append(line.decode('utf-8', 'replace'))
    return ''.join(selected)


def verified_libtest_count(output, selector, exact):
    """Verify a single pretty-printed libtest target, not an aggregate of runs."""
    runs = re.findall(r'^running (\d+) tests? *$', output, re.M)
    tests = re.findall(r'^test (\S+) \.\.\. (\S+) *$', output, re.M)
    results = re.findall(
        r'^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; '
        r'(\d+) ignored; (\d+) measured; \d+ filtered out; finished in [^\n]+$',
        output, re.M,
    )
    count = len(tests)
    if not selector or not count or len(runs) != 1 or int(runs[0]) != count:
        return 0
    if len(results) != 1 or results[0] != ('ok', str(count), '0', '0', '0'):
        return 0
    if exact:
        return 1 if tests == [(selector, 'ok')] else 0
    if len({identity for identity, _ in tests}) != count:
        return 0
    return count if all(selector in identity and status == 'ok' for identity, status in tests) else 0



def _procedural_case_count(source: str) -> int:
    import ast
    tree = ast.parse(source)
    functions = {node.name: node for node in tree.body if isinstance(node, ast.FunctionDef)}
    main_fn = functions.get('main')
    if main_fn is None:
        return 0
    named = sorted({node.id for node in ast.walk(main_fn) if isinstance(node, ast.Name)
                    and node.id in functions and node.id.startswith(('test_', 'scenario_'))})
    literals = {target.id: node.value for node in main_fn.body if isinstance(node, ast.Assign)
                for target in node.targets if isinstance(target, ast.Name)}
    bound_scenarios = set()
    for node in ast.walk(main_fn):
        if not isinstance(node, ast.For) or not isinstance(node.target, ast.Name) or node.target.id != 'scenario':
            continue
        values = literals.get(node.iter.id) if isinstance(node.iter, ast.Name) else node.iter
        if (isinstance(values, (ast.Tuple, ast.List)) and values.elts
                and all(isinstance(value, ast.Name) and value.id in named for value in values.elts)):
            bound_scenarios.update(id(child) for statement in node.body for child in ast.walk(statement)
                                   if isinstance(child, ast.Call) and isinstance(child.func, ast.Name)
                                   and child.func.id == 'scenario')

    def is_scenario(node):
        if (isinstance(node, ast.Call) and isinstance(node.func, ast.Name) and node.func.id == 'scenario'
                and 'scenario' not in functions and id(node) not in bound_scenarios):
            raise ValueError('procedural scenario has no local asserted implementation')
        return (isinstance(node, ast.Call) and isinstance(node.func, ast.Name)
                and node.func.id in functions and (node.func.id == 'scenario' or node.func.id in named))

    calls = []
    def visit(node, context=()):
        if isinstance(node, ast.For) and any(is_scenario(child) for child in ast.walk(node)):
            if not isinstance(node.iter, (ast.Tuple, ast.List)) or not isinstance(node.target, ast.Name):
                raise ValueError('procedural scenario loop requires an explicit finite inventory')
            for value in node.iter.elts:
                identity = node.target.id + '=' + ast.dump(value, include_attributes=False)
                for child in node.body:
                    visit(child, (*context, identity))
            for child in node.orelse:
                visit(child, context)
            return
        if is_scenario(node):
            calls.append((node, context))
        for child in ast.iter_child_nodes(node):
            visit(child, context)

    visit(main_fn)
    repeated = {name for name in named if sum(node.func.id == name for node, _ in calls) > 1}
    inline_count = sum(1 for node, _ in calls if node.func.id == 'scenario' or node.func.id in repeated)
    unique_named = [name for name in named if name not in repeated]
    return 1 + len(unique_named) + inline_count


def _run_procedural_contract(rel_path: str) -> int:
    allowed = {
        'scripts/product-doc-governance-check.test.py',
        'scripts/tests/product-doc-governance-check.test.py',
        'scripts/product-doc-content-check.test.py',
        'scripts/tests/product-doc-content-check.test.py',
        'scripts/system-design-traceability-check.test.py',
        'scripts/tests/system-design-traceability-check.test.py',
    }
    root = Path.cwd().resolve()
    target = root / rel_path
    if rel_path not in allowed or not target.is_file() or target.resolve() != target:
        raise SystemExit('local contract requires a regular audited procedural test path')
    count = _procedural_case_count(target.read_text(encoding='utf-8'))
    if count <= 0:
        raise SystemExit(f'procedural test defines no main entrypoint: {rel_path}')
    completed = subprocess.run([sys.executable, str(target)], cwd=root)
    if completed.returncode != 0:
        return completed.returncode
    print(json.dumps(dict(expected_count=count, count_ok=True, passed=True,
                          execution_kind='tool-contract', source='local-source', path=rel_path)), flush=True)
    return 0


def main(argv=None):
    argv = sys.argv[1:] if argv is None else argv
    if len(argv) == 2 and argv[0] == '--procedural-contract':
        return _run_procedural_contract(argv[1])
    if argv and argv[0] == '--verify-libtest':
        if len(argv) != 4 or argv[1] not in ('exact', 'contains'):
            raise SystemExit('usage: --verify-libtest {exact,contains} SELECTOR LOG')
        _, mode, selector, log = argv
        count = verified_libtest_count(Path(log).read_text(encoding='utf-8', errors='replace'),
                                       selector, exact=mode == 'exact')
        if not count:
            print(f'error: no verified passing libtest result for {mode} selector {selector!r}',
                  file=sys.stderr)
            return 1
        print(f'verified_test_count={count}')
        return 0
    if not argv or argv[0] != '--' or len(argv) == 1:
        raise SystemExit('internal command runner requires -- COMMAND')
    command = argv[1:]
    directory = Path(os.environ['OASIS7_LOCAL_CHECK_RUN_DIR']) / 'commands'
    directory.mkdir(exist_ok=True)
    fd, name = tempfile.mkstemp(prefix='command-', suffix='.log', dir=directory)
    log = Path(name)
    record_path = log.with_suffix('.json')
    group = os.environ['OASIS7_LOCAL_CHECK_GROUP']
    record = dict(argv=command, cwd=str(Path.cwd()), group=group, status='running',
                  started_at=datetime.now(timezone.utc).isoformat(), log=str(log),
                  exit_code=None, tests_expected=None, tests_executed=None)
    for arg in command:
        path = Path(arg)
        if path.is_file() and path.suffix in ('.sh', '.py', '.mjs'):
            record.setdefault('checker_sha256', {})[arg] = hashlib.sha256(path.read_bytes()).hexdigest()
    started = time.monotonic()
    try:
        write_record(record_path, record)
        # Preserve stdin (including driver heredocs). Do not create a detached
        # session: the outer supervisor owns this command and its descendants.
        with os.fdopen(fd, 'wb') as stream:
            child_env = os.environ.copy()
            if group in FIXTURE_GROUPS and any(arg.endswith(('.test.py', '.test.sh')) or '/test_' in arg for arg in command):
                # Fixtures own their nested Git histories and deliberately run
                # failing drivers. Their inner checks must not write into the
                # actual group's receipts or inherit the real source range.
                for name in ('OASIS7_LOCAL_CHECK', 'OASIS7_LOCAL_CHECK_COMMAND_RUNNER',
                             'OASIS7_LOCAL_CHECK_RUN_DIR', 'OASIS7_LOCAL_CHECK_GROUP',
                             'OASIS7_PRODUCT_DOC_BASE', 'OASIS7_PRODUCT_DOC_HEAD'):
                    child_env.pop(name, None)
            if viewer_fixture_command(command, group):
                # Fixture subprocesses own their input histories and output
                # namespaces. Tests explicitly enabling a local scenario still
                # supply that scenario's environment themselves.
                for name in list(child_env):
                    if name.startswith(('OASIS7_LOCAL_CHECK', 'OASIS7_VIEWER_LOCAL_',
                                        'AGENT_BROWSER_', 'AGENT_VISUAL_')) or name in (
                            'OASIS7_PRODUCT_DOC_BASE', 'OASIS7_PRODUCT_DOC_HEAD', 'WASM_BINDGEN_BIN'):
                        child_env.pop(name)
            process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, env=child_env)
            while True:
                data = process.stdout.read1(65536)
                if not data:
                    break
                stream.write(data)
                stream.flush()
                sys.stdout.buffer.write(data)
                sys.stdout.buffer.flush()
            process.stdout.close()
            record['exit_code'] = process.wait()
        output = summaries(log)
        record.update(evidence(command, output, record['exit_code'], group))
        record.update(finished_at=datetime.now(timezone.utc).isoformat(),
                      duration_seconds=time.monotonic() - started)
        write_record(record_path, record)
        return 0 if record['status'] == 'passed' else 1
    except FileNotFoundError as error:
        record.update(status='blocked', reason=f'missing tool or command input: {error}',
                      finished_at=datetime.now(timezone.utc).isoformat(),
                      duration_seconds=time.monotonic() - started)
        try:
            write_record(record_path, record)
        except OSError:
            return 1
        print(record['reason'], file=sys.stderr)
        return 2
    except (OSError, ValueError) as error:
        # A report failure can never be converted into a successful command.
        print(f'local command/report failure: {error}', file=sys.stderr)
        return 1


VENDORED_QUALIFICATION_TARGETS = ('rustls', 'ring', 'h2')
VENDORED_QUALIFICATION_SHA_RE = re.compile(r'[0-9a-f]{40}\Z')
VENDORED_QUALIFICATION_SHARED_EXACT_PATHS = frozenset((
    'Cargo.toml',
    'Cargo.lock',
    'rust-toolchain.toml',
    '.cargo/config',
    '.cargo/config.toml',
    'scripts/ci-tests.sh',
    'scripts/ci-local-check-command.py',
    '.github/workflows/rust.yml',
    '.github/workflows/rust-full.yml',
    'ci/workflows/rust.yml.tmpl',
    'ci/workflows/rust-full.yml.tmpl',
))
VENDORED_QUALIFICATION_TARGET_PREFIXES = {
    'rustls': (
        'vendor/rustls-0.23.46/',
        'scripts/ci-prepare-linux-gateway-rustls-fixtures.py',
        'scripts/ci-rustls-0.23.46-',
    ),
    'ring': (
        'vendor/ring-0.17.14/',
        'scripts/ci-prepare-linux-gateway-ring-fixtures.py',
        'scripts/ci-ring-0.17.14-',
        'scripts/fixtures/gateway-ring-namespace/',
    ),
    'h2': (
        'vendor/h2-0.4.15/',
        'scripts/ci-prepare-linux-gateway-h2-fixtures.py',
        'scripts/ci-h2-0.4.15-',
    ),
}


def select_vendored_qualification_targets(plan, changed_paths):
    if not isinstance(plan, dict):
        return VENDORED_QUALIFICATION_TARGETS
    if plan.get('scope') != 'targeted' or plan.get('execution_profile') != 'pr-fast':
        return VENDORED_QUALIFICATION_TARGETS
    if not changed_paths:
        return VENDORED_QUALIFICATION_TARGETS

    selected = []
    for raw_path in changed_paths:
        path = _normalize_repo_path(raw_path)
        if path is None or path in VENDORED_QUALIFICATION_SHARED_EXACT_PATHS:
            return VENDORED_QUALIFICATION_TARGETS
        for target, prefixes in VENDORED_QUALIFICATION_TARGET_PREFIXES.items():
            if target not in selected and any(
                path == prefix.rstrip('/') or path.startswith(prefix)
                for prefix in prefixes
            ):
                selected.append(target)
    return tuple(t for t in VENDORED_QUALIFICATION_TARGETS if t in selected)


def resolve_vendored_qualification_targets(plan_file, repo_root, env=None):
    environ = os.environ if env is None else env
    if environ.get('OASIS7_LOCAL_CHECK') == '1':
        return VENDORED_QUALIFICATION_TARGETS
    if environ.get('GITHUB_ACTIONS') != 'true' or environ.get('GITHUB_EVENT_NAME') != 'pull_request':
        return VENDORED_QUALIFICATION_TARGETS
    if not plan_file:
        return VENDORED_QUALIFICATION_TARGETS
    try:
        plan = json.loads(Path(plan_file).read_text(encoding='utf-8'))
    except (OSError, ValueError):
        return VENDORED_QUALIFICATION_TARGETS
    if (
        not isinstance(plan, dict)
        or plan.get('scope') != 'targeted'
        or plan.get('execution_profile') != 'pr-fast'
    ):
        return VENDORED_QUALIFICATION_TARGETS

    base_ref = (environ.get('OASIS7_PRODUCT_DOC_BASE') or '').strip().lower()
    head_ref = (environ.get('OASIS7_PRODUCT_DOC_HEAD') or '').strip().lower()
    if not (VENDORED_QUALIFICATION_SHA_RE.fullmatch(base_ref)
            and VENDORED_QUALIFICATION_SHA_RE.fullmatch(head_ref)):
        return VENDORED_QUALIFICATION_TARGETS

    event_path = environ.get('GITHUB_EVENT_PATH', '')
    if not event_path or not Path(event_path).is_file():
        return VENDORED_QUALIFICATION_TARGETS
    try:
        event = json.loads(Path(event_path).read_text(encoding='utf-8'))
    except (OSError, ValueError):
        return VENDORED_QUALIFICATION_TARGETS
    if not isinstance(event, dict):
        return VENDORED_QUALIFICATION_TARGETS
    pr = event.get('pull_request')
    if not isinstance(pr, dict) or not isinstance(pr.get('head'), dict) or not isinstance(pr.get('base'), dict):
        return VENDORED_QUALIFICATION_TARGETS
    pr_base = str(pr['base'].get('sha', '')).lower()
    source_ref = str(pr['head'].get('sha', '')).lower()
    if not (VENDORED_QUALIFICATION_SHA_RE.fullmatch(pr_base)
            and VENDORED_QUALIFICATION_SHA_RE.fullmatch(source_ref)):
        return VENDORED_QUALIFICATION_TARGETS

    root = Path(repo_root)
    git_out = lambda args: subprocess.check_output(['git', '-C', str(root), *args], stderr=subprocess.DEVNULL)
    is_ancestor = lambda older, newer: subprocess.run(
        ['git', '-C', str(root), 'merge-base', '--is-ancestor', older, newer],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    ).returncode == 0
    try:
        actual_head = git_out(['rev-parse', '--verify', 'HEAD^{commit}']).decode('utf-8', errors='replace').strip().lower()
        if actual_head != head_ref:
            return VENDORED_QUALIFICATION_TARGETS
        parents = git_out(['show', '-s', '--format=%P', head_ref]).decode('utf-8', errors='replace').lower().split()
        if len(parents) != 2 or parents[1] != source_ref:
            return VENDORED_QUALIFICATION_TARGETS
        target_ref = parents[0]
        if not (is_ancestor(base_ref, target_ref) and is_ancestor(pr_base, target_ref)):
            return VENDORED_QUALIFICATION_TARGETS
        bases = git_out(['merge-base', '--all', target_ref, source_ref]).decode('utf-8', errors='replace').lower().split()
        if len(bases) != 1 or not VENDORED_QUALIFICATION_SHA_RE.fullmatch(bases[0]):
            return VENDORED_QUALIFICATION_TARGETS
        source_base = bases[0]
        changed = set()
        for query in (
            ['diff', '--name-only', '--no-renames', '-z', source_base, source_ref, '--'],
            ['diff', '--name-only', '--no-renames', '-z', target_ref, head_ref, '--'],
        ):
            for entry in git_out(query).split(b'\0'):
                if entry:
                    changed.add(entry.decode('utf-8', errors='surrogateescape'))
    except (OSError, subprocess.SubprocessError):
        return VENDORED_QUALIFICATION_TARGETS

    return select_vendored_qualification_targets(plan, changed)


if __name__ == '__main__':
    raise SystemExit(main())
