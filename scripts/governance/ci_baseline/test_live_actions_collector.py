#!/usr/bin/env python3
"""Unit and integration tests for `live_actions_collector.py` (`Sub-3c` / `Sub-4` live health bridge)."""

from __future__ import annotations

from datetime import datetime, timedelta, timezone
import json
from pathlib import Path
import sys
import tempfile
import unittest

_GOV_DIR = Path(__file__).resolve().parents[1]
if str(_GOV_DIR) not in sys.path:
    sys.path.insert(0, str(_GOV_DIR))

from ci_baseline.live_actions_collector import (  # type: ignore[import-not-found]
    convert_actions_runs_to_health_and_phase4,
    main as collector_main,
    run_live_health_bridge,
)

REPO_ROOT = Path(__file__).resolve().parents[3]


def _iso(dt: datetime) -> str:
    return dt.astimezone(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def _make_ordinary_run(
    run_id: int,
    *,
    base_dt: datetime,
    duration_s: int,
    warm: bool,
    conclusion: str = "success",
    title: str = "[Slice: Dark] Exercise declarative module pipeline",
    failed_job_name: str = "oasis7-required (all)",
    failed_step_name: str = "Execute selected group",
) -> dict[str, object]:
    created = base_dt + timedelta(minutes=run_id)
    started = created + timedelta(seconds=5)
    cache_end = started + timedelta(seconds=6 if warm else 0)
    exec_end = created + timedelta(seconds=max(15, duration_s - 5))
    gate_end = created + timedelta(seconds=duration_s)

    jobs: list[dict[str, object]] = [
        {
            "name": "select",
            "conclusion": "success",
            "startedAt": _iso(started),
            "completedAt": _iso(started + timedelta(seconds=20)),
            "steps": [],
        },
        {
            "name": failed_job_name,
            "conclusion": "success" if conclusion == "success" else conclusion,
            "startedAt": _iso(started),
            "completedAt": _iso(exec_end),
            "steps": [
                {
                    "name": "Restore compatible inline ordinary workspace cache",
                    "conclusion": "success",
                    "startedAt": _iso(started),
                    "completedAt": _iso(cache_end),
                },
                {
                    "name": failed_step_name,
                    "conclusion": "success" if conclusion == "success" else conclusion,
                    "startedAt": _iso(cache_end),
                    "completedAt": _iso(exec_end),
                },
            ],
        },
        {
            "name": "required-gate",
            "conclusion": "success" if conclusion == "success" else "failure",
            "startedAt": _iso(exec_end),
            "completedAt": _iso(gate_end),
            "steps": [],
        },
    ]
    return {
        "databaseId": run_id,
        "workflowName": "Rust",
        "event": "pull_request",
        "displayTitle": title,
        "conclusion": conclusion,
        "createdAt": _iso(created),
        "updatedAt": _iso(gate_end),
        "jobs": jobs,
    }


class LiveActionsCollectorTests(unittest.TestCase):
    def test_converts_mixed_4_pool_runs_and_executes_real_oasis7_ci_health(self) -> None:
        base_dt = datetime(2026, 12, 12, 8, 0, 0, tzinfo=timezone.utc)
        runs: list[dict[str, object]] = []
        # 30 ordinary PR success samples (24 warm @ 360s, 6 cold @ 540s -> P50=360s<=480s, P95=540s<=600s)
        for i in range(1, 31):
            is_warm = i <= 24
            runs.append(
                _make_ordinary_run(
                    1000 + i,
                    base_dt=base_dt,
                    duration_s=360 if is_warm else 540,
                    warm=is_warm,
                )
            )
        # 4 failed runs exercising all 4 deterministic attribution categories
        runs.append(
            _make_ordinary_run(
                2001,
                base_dt=base_dt,
                duration_s=300,
                warm=True,
                conclusion="failure",
                failed_job_name="oasis7-required (all)",
                failed_step_name="Execute selected group",
            )
        )
        runs.append(
            _make_ordinary_run(
                2002,
                base_dt=base_dt,
                duration_s=900,
                warm=True,
                conclusion="failure",
                failed_job_name="full-regression",
                failed_step_name="Run full test tier",
            )
        )
        runs.append(
            _make_ordinary_run(
                2003,
                base_dt=base_dt,
                duration_s=600,
                warm=False,
                conclusion="failure",
                failed_job_name="oasis7-required (all)",
                failed_step_name="Validate and restore inline ordinary workspace units",
            )
        )
        runs.append(
            _make_ordinary_run(
                2004,
                base_dt=base_dt,
                duration_s=120,
                warm=True,
                conclusion="failure",
                failed_job_name="baseline",
                failed_step_name="Initialize containers",
            )
        )
        # Engine release, cache maintenance, and periodic full runs for whole-repo 4-pool coverage
        runs.append(
            _make_ordinary_run(
                3001,
                base_dt=base_dt,
                duration_s=420,
                warm=True,
                title="[Slice: CI-Release] Cut over single capability (#8835)",
            )
        )
        runs.append(
            {
                "databaseId": 3002,
                "workflowName": "rust-cache.yml",
                "event": "schedule",
                "displayTitle": "Scheduled cache writer",
                "conclusion": "success",
                "createdAt": _iso(base_dt),
                "updatedAt": _iso(base_dt + timedelta(minutes=8)),
                "billed_minutes": 8,
                "jobs": [],
            }
        )
        runs.append(
            {
                "databaseId": 3003,
                "workflowName": "Rust Full",
                "event": "schedule",
                "displayTitle": "Periodic Rust Full",
                "conclusion": "success",
                "createdAt": _iso(base_dt),
                "updatedAt": _iso(base_dt + timedelta(minutes=1)),
                "billed_minutes": 1,
                "jobs": [],
            }
        )

        report = run_live_health_bridge(
            REPO_ROOT,
            runs,
            window_label="post-sub3b-pr2-canary",
        )
        health = report["oasis7_ci_health"]
        self.assertTrue(health["valid"])
        self.assertTrue(health["read_only_advisory"])
        self.assertEqual(health["total_runs"], 37)
        self.assertEqual(health["latency"]["sample_count"], 30)
        self.assertEqual(health["latency"]["warm_sample_count"], 24)
        self.assertEqual(health["latency"]["cold_sample_count"], 6)
        self.assertTrue(health["latency"]["combines_warm_and_cold"])
        self.assertTrue(health["phase3b_exit_target_met"])
        self.assertTrue(health["phase4_ready"], health["phase4_blocking_reasons"])

        attr = health["failure_attribution"]
        self.assertEqual(attr["total_failed_runs"], 4)
        self.assertEqual(attr["code_regression"], 1)
        self.assertEqual(attr["timing_contention"], 1)
        self.assertEqual(attr["cache_cold_degradation"], 1)
        self.assertEqual(attr["infra_flake"], 1)

        p_eval = report["phase_exit_evaluation"]
        self.assertTrue(p_eval["phase3_exit_passed"], p_eval["phase3_blocking_reasons"])
        self.assertEqual(p_eval["sample_count"], 30)
        self.assertLessEqual(p_eval["p95_seconds"], 600.0)

    def test_cli_entrypoint_writes_json_report_and_rejects_duplicate_ids(self) -> None:
        base_dt = datetime(2026, 12, 12, 9, 0, 0, tzinfo=timezone.utc)
        run1 = _make_ordinary_run(5001, base_dt=base_dt, duration_s=400, warm=True)
        with self.assertRaises(ValueError):
            convert_actions_runs_to_health_and_phase4([run1, run1])

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            in_path = root / "runs.json"
            out_path = root / "report.json"
            in_path.write_text(json.dumps({"runs": [run1]}), encoding="utf-8")
            rc = collector_main(
                [
                    "--repo-root",
                    str(REPO_ROOT),
                    "--runs-json",
                    str(in_path),
                    "--window-label",
                    "single-run-smoke",
                    "--output",
                    str(out_path),
                ]
            )
            self.assertEqual(rc, 0)
            payload = json.loads(out_path.read_text(encoding="utf-8"))
            self.assertEqual(payload["window_label"], "single-run-smoke")
            self.assertEqual(payload["oasis7_ci_health"]["total_runs"], 1)


if __name__ == "__main__":
    unittest.main()
