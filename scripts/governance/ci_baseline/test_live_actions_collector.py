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
    classify_live_pr_change_class,
    convert_actions_runs_to_health_and_phase4,
    enrich_actions_runs_with_pr_metadata,
    fetch_github_actions_runs,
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
    warm: bool | None = True,
    pr_number: int | None = None,
    merged: bool = False,
    conclusion: str = "success",
    title: str = "[Slice: Dark] Exercise declarative module pipeline",
    failed_job_name: str = "oasis7-required (all)",
    failed_step_name: str = "Execute selected group",
    step_conclusion: str | None = None,
    log_excerpt: str | None = None,
) -> dict[str, object]:
    created = base_dt + timedelta(minutes=run_id)
    started = created + timedelta(seconds=5)
    cache_end = started + timedelta(seconds=2)
    exec_end = created + timedelta(seconds=max(15, duration_s - 5))
    gate_end = created + timedelta(seconds=duration_s)

    restore_step: dict[str, object] = {
        "name": "Restore compatible inline ordinary workspace cache",
        "conclusion": "success",
        "startedAt": _iso(started),
        "completedAt": _iso(cache_end),
    }
    if warm is not None:
        restore_step["cache-hit"] = "true" if warm else "false"

    exec_step: dict[str, object] = {
        "name": failed_step_name,
        "conclusion": "success" if conclusion == "success" else (step_conclusion or conclusion),
        "startedAt": _iso(cache_end),
        "completedAt": _iso(exec_end),
    }
    if log_excerpt is not None:
        exec_step["log_excerpt"] = log_excerpt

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
            "conclusion": "success" if conclusion == "success" else (step_conclusion or conclusion),
            "startedAt": _iso(started),
            "completedAt": _iso(exec_end),
            "steps": [restore_step, exec_step],
        },
        {
            "name": "required-gate",
            "conclusion": "success" if conclusion == "success" else "failure",
            "startedAt": _iso(exec_end),
            "completedAt": _iso(gate_end),
            "steps": [],
        },
    ]
    record: dict[str, object] = {
        "databaseId": run_id,
        "workflowName": "Rust",
        "event": "pull_request",
        "displayTitle": title,
        "conclusion": conclusion,
        "createdAt": _iso(created),
        "updatedAt": _iso(gate_end),
        "jobs": jobs,
    }
    if pr_number is not None:
        record["pr_number"] = pr_number
    if merged:
        record["merged_at"] = _iso(gate_end + timedelta(seconds=30))
    return record


class LiveActionsCollectorTests(unittest.TestCase):
    def test_converts_mixed_4_pool_runs_and_executes_real_oasis7_ci_health(self) -> None:
        base_dt = datetime(2026, 12, 12, 8, 0, 0, tzinfo=timezone.utc)
        runs: list[dict[str, object]] = []
        # 30 ordinary PR success samples across 30 distinct merged PRs
        for i in range(1, 31):
            is_warm = i <= 24
            runs.append(
                _make_ordinary_run(
                    1000 + i,
                    base_dt=base_dt,
                    duration_s=360 if is_warm else 540,
                    warm=is_warm,
                    pr_number=8000 + i,
                    merged=True,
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
                log_excerpt="quorum_heartbeat deadline exceeded under multi-node contention",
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
        self.assertEqual(health["cost"]["merged_code_pr_count"], 30)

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

    def test_merge_dedup_explicit_cache_evidence_and_generic_full_regression_attribution(self) -> None:
        base_dt = datetime(2026, 12, 12, 9, 0, 0, tzinfo=timezone.utc)
        # 1) Unmerged successful PR run + two successful runs on the same merged PR (#9100)
        unmerged_ok = _make_ordinary_run(4001, base_dt=base_dt, duration_s=300, warm=True, pr_number=9099, merged=False)
        merged_dup_a = _make_ordinary_run(4002, base_dt=base_dt, duration_s=310, warm=True, pr_number=9100, merged=True)
        merged_dup_b = _make_ordinary_run(4003, base_dt=base_dt, duration_s=295, warm=True, pr_number=9100, merged=True)
        # 2) Generic failure in full-regression WITHOUT timeout/lease signal must stay code_regression
        generic_full_fail = _make_ordinary_run(
            4004,
            base_dt=base_dt,
            duration_s=500,
            warm=True,
            conclusion="failure",
            failed_job_name="full-regression",
            failed_step_name="Run full test tier",
        )
        report = run_live_health_bridge(
            REPO_ROOT,
            [unmerged_ok, merged_dup_a, merged_dup_b, generic_full_fail],
            window_label="review-regressions-verify",
        )
        self.assertEqual(report["merged_ordinary_code_prs"], 1)
        self.assertEqual(report["oasis7_ci_health"]["cost"]["merged_code_pr_count"], 1)
        self.assertEqual(report["oasis7_ci_health"]["failure_attribution"]["code_regression"], 1)
        self.assertEqual(report["oasis7_ci_health"]["failure_attribution"]["timing_contention"], 0)

        # 3) Missing explicit cache restore evidence on a latency-qualified PR run must fail closed
        missing_cache_ev = _make_ordinary_run(4005, base_dt=base_dt, duration_s=320, warm=None)
        with self.assertRaisesRegex(ValueError, "requires explicit cache_state"):
            convert_actions_runs_to_health_and_phase4([missing_cache_ev])

    def test_cli_entrypoint_writes_json_report_and_rejects_duplicate_ids(self) -> None:
        base_dt = datetime(2026, 12, 12, 9, 0, 0, tzinfo=timezone.utc)
        run1 = _make_ordinary_run(5001, base_dt=base_dt, duration_s=400, warm=True, pr_number=9200, merged=True)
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

    def test_pr_metadata_enrichment_scope_stratification_and_since_filter(self) -> None:
        base_dt = datetime(2026, 12, 13, 8, 0, 0, tzinfo=timezone.utc)
        pre_cutover = _make_ordinary_run(6001, base_dt=base_dt, duration_s=1500, warm=None)
        pre_cutover["headSha"] = "a" * 40

        inline_code = _make_ordinary_run(6010, base_dt=base_dt, duration_s=410, warm=None)
        inline_code["headSha"] = "b" * 40

        docs_pr = _make_ordinary_run(6011, base_dt=base_dt, duration_s=180, warm=None)
        docs_pr["headBranch"] = "task/docs-update"

        heavy_fanout = _make_ordinary_run(6012, base_dt=base_dt, duration_s=1400, warm=None)
        heavy_fanout["headSha"] = "c" * 40
        heavy_fanout["jobs"] = [
            *list(heavy_fanout["jobs"]),  # type: ignore[arg-type]
            {
                "name": "test-build-candidate / test-build-candidate",
                "conclusion": "success",
                "startedAt": _iso(base_dt + timedelta(minutes=6012, seconds=5)),
                "completedAt": _iso(base_dt + timedelta(minutes=6012, seconds=600)),
                "steps": [],
            },
        ]

        pr_records = [
            {
                "number": 9301,
                "title": "[Slice: Dark] Add bounded module projection",
                "headRefOid": "b" * 40,
                "headRefName": "task/mod-proj",
                "mergedAt": "2026-12-13T09:00:00Z",
                "files": [{"path": "crates/alpha_leaf/src/lib.rs"}],
                "labels": [],
            },
            {
                "number": 9302,
                "title": "Update engineering workflow guide",
                "headRefOid": "d" * 40,
                "headRefName": "task/docs-update",
                "mergedAt": "2026-12-13T09:05:00Z",
                "files": [{"path": "doc/engineering/note.md"}],
                "labels": [],
            },
            {
                "number": 9303,
                "title": "[Slice: Adapter] Cross-workspace lockfile refresh",
                "headRefOid": "c" * 40,
                "headRefName": "task/lock-refresh",
                "mergedAt": "2026-12-13T09:10:00Z",
                "files": [{"path": "Cargo.lock"}],
                "labels": [{"name": "ci-priority"}],
            },
        ]

        cutoff_iso = _iso(base_dt + timedelta(minutes=6005))
        enriched = enrich_actions_runs_with_pr_metadata(
            [pre_cutover, inline_code, docs_pr, heavy_fanout],
            pr_records,
            since_created_at=cutoff_iso,
            infer_step_cache_evidence=True,
        )
        self.assertEqual([r["databaseId"] for r in enriched], [6010, 6011, 6012])
        self.assertEqual(enriched[0]["pr_number"], 9301)
        self.assertTrue(enriched[0]["merged"])
        self.assertEqual(enriched[0]["pr_class"], "ordinary-code-pr")
        self.assertEqual(enriched[0]["cache_state"], "warm")

        self.assertEqual(enriched[1]["pr_number"], 9302)
        self.assertEqual(enriched[1]["pr_class"], "docs-only")

        self.assertEqual(enriched[2]["pr_number"], 9303)
        self.assertEqual(enriched[2]["pr_class"], "cross-workspace-full-pr")
        self.assertEqual(enriched[2]["runner_class"], "priority-larger")
        self.assertEqual(
            classify_live_pr_change_class({"displayTitle": "[Slice: CI-Release] Cut over engine"}),
            "engine-release",
        )

    def test_fetch_github_actions_runs_with_stub_gh_cli(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            gh_stub = root / "gh"
            gh_stub.write_text(
                "#!/usr/bin/env python3\n"
                "import json, sys\n"
                "args = sys.argv[1:]\n"
                "if args[0] == 'pr':\n"
                "    print(json.dumps([{'number': 9401, 'title': '[Slice: Dark] Fast targeted change',\n"
                "        'headRefOid': 'e'*40, 'headRefName': 'task/fast',\n"
                "        'mergedAt': '2026-12-13T09:30:00Z',\n"
                "        'files': [{'path': 'crates/sample_mod/src/lib.rs'}], 'labels': []}]))\n"
                "elif 'workflows/rust.yml/runs' in args[1]:\n"
                "    print(json.dumps({'workflow_runs': [{'id': 7001, 'run_attempt': 1,\n"
                "        'event': 'pull_request', 'display_title': 'Fast targeted change',\n"
                "        'conclusion': 'success', 'created_at': '2026-12-13T09:10:00Z',\n"
                "        'run_started_at': '2026-12-13T09:10:05Z', 'updated_at': '2026-12-13T09:16:45Z',\n"
                "        'head_sha': 'e'*40, 'head_branch': 'task/fast', 'pull_requests': []}]}))\n"
                "elif '/jobs' in args[1]:\n"
                "    print(json.dumps({'jobs': [\n"
                "        {'name': 'rust-baseline', 'conclusion': 'success',\n"
                "         'started_at': '2026-12-13T09:10:05Z', 'completed_at': '2026-12-13T09:14:00Z',\n"
                "         'labels': ['ubuntu-24.04'],\n"
                "         'steps': [{'name': 'Restore compatible inline ordinary workspace cache', 'conclusion': 'success'}]},\n"
                "        {'name': 'required-gate', 'conclusion': 'success',\n"
                "         'started_at': '2026-12-13T09:16:40Z', 'completed_at': '2026-12-13T09:16:45Z',\n"
                "         'labels': ['ubuntu-24.04'], 'steps': []}\n"
                "    ]}))\n"
                "else:\n"
                "    print(json.dumps({'workflow_runs': []}))\n",
                encoding="utf-8",
            )
            gh_stub.chmod(0o755)
            fetched = fetch_github_actions_runs(
                "nil-studio/oasis7",
                rust_limit=5,
                other_limit=2,
                pr_limit=10,
                since_created_at="2026-12-13T09:00:00Z",
                gh_bin=str(gh_stub),
            )
            self.assertEqual(len(fetched), 1)
            self.assertEqual(fetched[0]["pr_number"], 9401)
            self.assertTrue(fetched[0]["merged"])
            self.assertEqual(fetched[0]["pr_class"], "ordinary-code-pr")
            self.assertEqual(fetched[0]["cache_state"], "warm")


if __name__ == "__main__":
    unittest.main()
