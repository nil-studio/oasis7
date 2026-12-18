from __future__ import annotations

import importlib.util
import json
import subprocess
import sys
import tempfile
import unittest
from datetime import datetime, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from full_result_policy import dump_full_result_policy_json
from gate_policy import dump_gate_policy_json

REPO_ROOT = Path(__file__).resolve().parents[3]
SPEC = importlib.util.spec_from_file_location(
    "legacy_full_result", REPO_ROOT / "scripts/ci-full-result.py"
)
assert SPEC is not None and SPEC.loader is not None
LEGACY = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(LEGACY)


class NativeFullResultParityTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        subprocess.run(
            [
                "cargo",
                "build",
                "--locked",
                "--offline",
                "--manifest-path",
                str(REPO_ROOT / "tools/oasis7-ci/Cargo.toml"),
            ],
            check=True,
        )
        cls.bin_path = REPO_ROOT / "tools/oasis7-ci/target/debug/oasis7-ci"

    def test_live_repo_definition_digest_matches_legacy_python_byte_for_byte(self) -> None:
        head_sha = subprocess.check_output(
            ["git", "-C", str(REPO_ROOT), "rev-parse", "HEAD"], text=True
        ).strip()
        py_digest = LEGACY.definition_digest(REPO_ROOT, head_sha)
        with tempfile.TemporaryDirectory(prefix="oasis7-ci-full-res-") as td:
            dp_path = Path(td) / "def_policy.json"
            dp_path.write_text(dump_full_result_policy_json(), encoding="utf-8")
            rust_digest = subprocess.check_output(
                [
                    str(self.bin_path),
                    "full-result",
                    "definition-digest",
                    "--repo-root",
                    str(REPO_ROOT),
                    "--revision",
                    head_sha,
                    "--definition-policy",
                    str(dp_path),
                ],
                text=True,
            ).strip()
        self.assertEqual(rust_digest, py_digest)

    def test_periodic_decision_and_produce_match_legacy_python(self) -> None:
        head_sha = subprocess.check_output(
            ["git", "-C", str(REPO_ROOT), "rev-parse", "HEAD"], text=True
        ).strip()
        scope_cfg = json.loads((REPO_ROOT / "scripts/ci-required-scope.json").read_text())
        groups = sorted(scope_cfg["groups"])
        plan = {
            "scope": "explicit-full",
            "execution_profile": "periodic-full",
            "check_inventory_version": 1,
            "contract_job_consolidation_version": scope_cfg["contract_job_consolidation_version"],
            "command_center_offline_version": scope_cfg["command_center_offline_version"],
            "workspace_support_partition_version": 1,
            "workspace_support_direct_gate_version": 3,
            "workspace_support_partitions": ["other"],
            "native_domain_consolidation_version": 1,
            "source_sha": head_sha,
            "tested_sha": head_sha,
            "policy_sha": head_sha,
            "groups": groups,
        }
        jobs_map = LEGACY.validator_module().configured_group_jobs(scope_cfg, plan)
        needs = {"select": {"result": "success"}, "oasis7-test-build-candidate": {"result": "skipped"}, "oasis7-test-build-trusted": {"result": "success"}, "full-regression": {"result": "success"}, "candidate-full-regression": {"result": "skipped"}}
        for job in sorted(set(jobs_map.values())):
            needs[job] = {"result": "success"}
        context = {
            "repository": "nil-studio/oasis7",
            "event_name": "schedule",
            "ref": "refs/heads/main",
            "workflow_sha": head_sha,
            "workflow_ref": "nil-studio/oasis7/.github/workflows/rust-full.yml@refs/heads/main",
            "source_sha": head_sha,
            "run_id": 9001,
            "run_attempt": 1,
        }
        py_digest = LEGACY.definition_digest(REPO_ROOT, head_sha)
        py_ctx = {k: v for k, v in context.items() if k != "source_sha"}
        py_receipt = LEGACY.make_receipt(plan, needs, scope_cfg, py_ctx, py_digest)

        with tempfile.TemporaryDirectory(prefix="oasis7-ci-full-parity-") as td:
            td_p = Path(td)
            dp_p = td_p / "def_policy.json"
            gp_p = td_p / "gate_policy.json"
            plan_p = td_p / "plan.json"
            needs_p = td_p / "needs.json"
            ctx_p = td_p / "ctx.json"
            out_p = td_p / "receipt.json"
            dp_p.write_text(dump_full_result_policy_json(), encoding="utf-8")
            gp_p.write_text(dump_gate_policy_json(), encoding="utf-8")
            plan_p.write_text(json.dumps(plan), encoding="utf-8")
            needs_p.write_text(json.dumps(needs), encoding="utf-8")
            ctx_p.write_text(json.dumps(py_ctx), encoding="utf-8")

            subprocess.run(
                [
                    str(self.bin_path),
                    "full-result",
                    "produce",
                    "--repo-root",
                    str(REPO_ROOT),
                    "--plan-file",
                    str(plan_p),
                    "--needs-file",
                    str(needs_p),
                    "--context-file",
                    str(ctx_p),
                    "--config",
                    str(REPO_ROOT / "scripts/ci-required-scope.json"),
                    "--gate-policy",
                    str(gp_p),
                    "--definition-policy",
                    str(dp_p),
                    "--output",
                    str(out_p),
                ],
                check=True,
            )
            rust_receipt = json.loads(out_p.read_text(encoding="utf-8"))
            self.assertEqual(rust_receipt, py_receipt)

            # Compare periodic_decision across deterministic failure circuit break
            history = [
                {
                    "kind": "full",
                    "successful": False,
                    "failure_kind": "deterministic",
                    "full_started_at": "2026-12-17T00:00:00+00:00",
                    "reserved_at": "2026-12-17T00:00:00+00:00",
                    "run": {
                        "id": 9000,
                        "run_attempt": 1,
                        "workflow_id": 55,
                        "head_sha": head_sha,
                        "created_at": "2026-12-17T00:00:00+00:00",
                        "status": "completed",
                        "conclusion": "failure",
                    },
                }
            ]
            now_dt = datetime(2026, 12, 17, 5, 0, 0, tzinfo=timezone.utc)
            py_dec = LEGACY.periodic_decision(
                history, context, now_dt, digest=py_digest, workflow_id=55
            )
            hist_p = td_p / "hist.json"
            full_ctx_p = td_p / "full_ctx.json"
            hist_p.write_text(json.dumps(history), encoding="utf-8")
            full_ctx_p.write_text(json.dumps(context), encoding="utf-8")
            rust_dec_raw = subprocess.check_output(
                [
                    str(self.bin_path),
                    "full-result",
                    "periodic-decision",
                    "--history-file",
                    str(hist_p),
                    "--context-file",
                    str(full_ctx_p),
                    "--definition-policy",
                    str(dp_p),
                    "--now",
                    now_dt.isoformat(),
                    "--digest",
                    py_digest,
                    "--workflow-id",
                    "55",
                ],
                text=True,
            )
            rust_dec = json.loads(rust_dec_raw)
            self.assertEqual(rust_dec, py_dec)


if __name__ == "__main__":
    unittest.main()
