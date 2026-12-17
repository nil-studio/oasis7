"""Declarative full-result definition & rotation policy for oasis7-ci full-result."""
from __future__ import annotations

import json
import sys
from typing import Any


FULL_RESULT_DEFINITION_POLICY: dict[str, Any] = {
    "schema_version": 1,
    "receipt_schema": "oasis7.ci-full-result/v1",
    "periodic_admission_schema": "oasis7.ci-periodic-admission/v1",
    "main_fast_admission_schema": "oasis7.ci-main-fast-admission/v1",
    "explicit_full_gate_job": "explicit-full-gate",
    "scope_config_path": "scripts/ci-required-scope.json",
    "command_center_group": "command_center",
    "command_center_target_job": "baseline",
    "policy_files": [
        ".github/workflows/rust.yml",
        "scripts/ci-required-scope.json",
        "scripts/plan-rust-required-scope.py",
        "scripts/ci-tests.sh",
        "scripts/ci-test-artifacts.py",
        "scripts/ci-formal-process-suites.json",
        "scripts/ci-formal-plan.py",
        "scripts/ci_process_runner.py",
        "scripts/ci-required-result.py",
        "scripts/ci-full-result.py",
        "scripts/ci-python-control-contracts.py",
    ],
    "custody_platform_file": "scripts/ci-custody-platform.py",
    "custody_compile_proof_file": "crates/oasis7_custody_worker/scripts/verify.sh",
    "allowed_governance_test_prefixes": ["scripts/", "crates/"],
    "worker_build_contract_key": "scripts/ci-worker-build.py",
    "custody_capture_contract_key": "scripts/ci-custody-workerd-capture.py",
    "custody_capture_files": [
        "scripts/ci-custody-workerd-capture.py",
        "scripts/ci-custody-workerd-gdb.py",
        "scripts/ci-custody-workerd-gdb-contracts.py",
    ],
    "trailing_optional_files_before_tree": ["scripts/run-ci-authority-python.py"],
    "trailing_optional_trees": ["scripts/ci_engine"],
    "trailing_optional_files_after_tree": [".github/workflows/rust-full.yml"],
    "main_fast_cache_rotation_files": [
        ".github/workflows/_reusable-rust-ordinary-builds.yml",
        "Cargo.lock",
        "Cargo.toml",
        "rust-toolchain",
        "rust-toolchain.toml",
        "scripts/ci-cache-archive.py",
        "scripts/ci-rust-cache-admission.py",
        "scripts/ci-rust-cache-toolchains.py",
        "scripts/ci-workspace-cache.py",
    ],
    "main_fast_cache_rotation_prefixes": [".cargo/"],
}


def dump_full_result_policy_json() -> str:
    return json.dumps(FULL_RESULT_DEFINITION_POLICY, indent=2, sort_keys=True) + "\n"


if __name__ == "__main__":
    sys.stdout.write(dump_full_result_policy_json())
