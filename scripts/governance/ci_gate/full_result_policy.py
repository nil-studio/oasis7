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
        "scripts/ci-tests.sh",
        "scripts/ci-test-artifacts.py",
        "scripts/ci-formal-process-suites.json",
        "scripts/ci_process_runner.py",
        "scripts/ci-full-result.py",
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
    "trailing_optional_files_before_tree": [
        "scripts/plan-rust-required-scope.py",
        "scripts/ci-formal-plan.py",
        "scripts/ci-required-result.py",
        "scripts/ci-python-control-contracts.py",
        "scripts/run-ci-authority-python.py",
    ],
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


def load_native_legacy_shim(name: str):
    from pathlib import Path
    import subprocess
    import tempfile

    repo_root = Path(__file__).resolve().parents[3]

    def _bin() -> Path:
        for cand in (
            Path("/opt/oasis7-ci/1.3.0/bin/oasis7-ci"),
            repo_root / "tools/oasis7-ci/target/release/oasis7-ci",
            repo_root / "tools/oasis7-ci/target/debug/oasis7-ci",
        ):
            if cand.is_file():
                return cand
        subprocess.run(
            ["cargo", "build", "--manifest-path", str(repo_root / "tools/oasis7-ci/Cargo.toml"), "--locked", "--offline"],
            check=True, stdout=subprocess.DEVNULL,
        )
        return repo_root / "tools/oasis7-ci/target/debug/oasis7-ci"

    if name == "ci-formal-plan":
        class _FormalPlanShim:
            CORE = {"rust_baseline", "oasis7_required", "consensus", "distfs", "node", "net"}

            @staticmethod
            def selected(plan_doc, known_groups):
                if "formal_process" in known_groups:
                    return "formal_process" in plan_doc["groups"]
                return plan_doc["scope"] == "full" or bool(_FormalPlanShim.CORE.intersection(plan_doc["groups"]))

            @staticmethod
            def aggregate(selected_value, needs):
                from .execute_lane_policy import dump_execute_lane_policy_json
                with tempfile.TemporaryDirectory() as td:
                    lp = Path(td) / "lane_policy.json"
                    lp.write_text(dump_execute_lane_policy_json(), encoding="utf-8")
                    proc = subprocess.run(
                        [
                            str(_bin()), "execute-lane", "formal-plan",
                            "--lane-policy", str(lp),
                            "--selected", str(bool(selected_value)).lower(),
                            "--needs", json.dumps(needs),
                        ],
                        capture_output=True, text=True,
                    )
                    if proc.returncode != 0:
                        raise ValueError((proc.stderr or proc.stdout).strip())
                    return proc.stdout.strip()

        return _FormalPlanShim

    if name == "ci-required-result":
        class _RequiredResultShim:
            @staticmethod
            def validate(plan_doc, needs_doc, jobs):
                from .gate_policy import dump_gate_policy_json
                with tempfile.TemporaryDirectory() as td:
                    gp = Path(td) / "gate_policy.json"
                    cfg = Path(td) / "scope.json"
                    gp.write_text(dump_gate_policy_json(), encoding="utf-8")
                    gj = {g: j for g, j in jobs.items() if j != g.replace("_", "-")}
                    cfg_doc: dict[str, Any] = {"groups": list(jobs)}
                    if gj:
                        cfg_doc["contract_job_consolidation_version"] = 6
                        cfg_doc["group_jobs"] = gj
                    cfg.write_text(json.dumps(cfg_doc), encoding="utf-8")
                    proc = subprocess.run(
                        [
                            str(_bin()), "verify-gate",
                            "--plan", json.dumps(plan_doc),
                            "--needs", json.dumps(needs_doc),
                            "--config", str(cfg),
                            "--gate-policy", str(gp),
                        ],
                        capture_output=True, text=True,
                    )
                    if proc.returncode != 0:
                        raise ValueError((proc.stderr or proc.stdout).strip())
                    return True

        return _RequiredResultShim

    raise FileNotFoundError(name)


if __name__ == "__main__":
    sys.stdout.write(dump_full_result_policy_json())
