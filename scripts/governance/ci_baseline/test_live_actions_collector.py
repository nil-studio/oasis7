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
    _copy_regular_tree_rejecting_symlinks,
    _resolve_oasis7_ci_binary,
    classify_live_pr_change_class,
    convert_actions_runs_to_health_and_phase4,
    enrich_actions_runs_with_pr_metadata,
    extract_cache_hit_from_job_log,
    extract_selection_plan_from_zip_bytes,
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
        # 30 ordinary PR success samples across 30 distinct merged PRs (<= 1500s v1.0.0 threshold)
        for i in range(1, 31):
            is_warm = i <= 24
            runs.append(
                _make_ordinary_run(
                    1000 + i,
                    base_dt=base_dt,
                    duration_s=960 if is_warm else 1410,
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
        self.assertGreater(p_eval["p95_seconds"], 600.0)
        self.assertLessEqual(p_eval["p95_seconds"], 1500.0)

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

    def test_extract_cache_hit_from_job_log_and_selection_zip(self) -> None:
        warm_log = (
            "2026-12-13T09:10:06.123Z Run python3 scripts/ci-workspace-cache.py restore\n"
            '2026-12-13T09:10:09.456Z {"action_cache_hit": true, "mode": "restore", "restored": true, "scope": "ordinary"}\n'
        )
        # Real Linux job pattern: setup-linux-mold hits mold-archive-* tool cache before ci-workspace-cache.py misses!
        cold_miss_with_mold_tool_hit_log = (
            "2026-12-13T09:10:01.000Z Cache hit for: mold-archive-v3.0.0-X64-v1\n"
            "2026-12-13T09:10:01.100Z Cache restored successfully\n"
            "2026-12-13T09:10:01.200Z Cache restored from key: mold-archive-v3.0.0-X64-v1\n"
            "2026-12-13T09:10:06.123Z Workspace cache unavailable; full build remains enabled: workspace cache miss\n"
            '2026-12-13T09:10:06.124Z {"action_cache_hit": null, "mode": "restore", "restored": false, "scope": "ordinary"}\n'
        )
        mold_only_log = (
            "2026-12-13T09:10:01.000Z Cache restored from key: mold-archive-v3.0.0-X64-v1\n"
            "2026-12-13T09:10:01.100Z Cache restored successfully\n"
        )
        swatinem_hit_log = "2026-12-13T09:10:06.123Z Cache hit for: v0-rust-linux-x64-1234\n"
        actions_hit_log = "2026-12-13T09:10:06.123Z Cache restored from key: Linux-rust-1234\n"
        actions_miss_log = "2026-12-13T09:10:06.123Z Cache not found for input keys: v0-rust-linux-x64-1234\n"
        no_cache_log = "2026-12-13T09:10:06.123Z Compiling sample_mod v0.1.0\n"

        self.assertIs(extract_cache_hit_from_job_log(warm_log), True)
        self.assertIs(extract_cache_hit_from_job_log(cold_miss_with_mold_tool_hit_log), False)
        self.assertIsNone(extract_cache_hit_from_job_log(mold_only_log))
        self.assertIs(extract_cache_hit_from_job_log(swatinem_hit_log), True)
        self.assertIs(extract_cache_hit_from_job_log(actions_hit_log), True)
        self.assertIs(extract_cache_hit_from_job_log(actions_miss_log), False)
        self.assertIsNone(extract_cache_hit_from_job_log(no_cache_log))

        import io
        import zipfile

        buf = io.BytesIO()
        with zipfile.ZipFile(buf, mode="w") as zf:
            zf.writestr("selection.json", json.dumps({"scope": "targeted", "groups": ["baseline"]}))
        parsed_sel = extract_selection_plan_from_zip_bytes(buf.getvalue())
        self.assertEqual(parsed_sel, {"scope": "targeted", "groups": ["baseline"]})

    def test_pr_metadata_enrichment_scope_stratification_runner_precedence_and_join_safety(self) -> None:
        base_dt = datetime(2026, 12, 13, 8, 0, 0, tzinfo=timezone.utc)
        pre_cutover = _make_ordinary_run(6001, base_dt=base_dt, duration_s=1500, warm=True)
        pre_cutover["headSha"] = "a" * 40

        # 1) Missing cache evidence is left unqualified rather than fabricating warm/cold
        unverified_cache_code = _make_ordinary_run(6010, base_dt=base_dt, duration_s=410, warm=None)
        unverified_cache_code["headSha"] = "b" * 40

        # 2) Unambiguous branch join for docs-only PR
        docs_pr = _make_ordinary_run(6011, base_dt=base_dt, duration_s=180, warm=None)
        docs_pr["headBranch"] = "task/docs-update"

        # 3) Lockfile fan-out PR with historical standard-runner job labels vs later PR ci-priority label
        heavy_fanout = _make_ordinary_run(6012, base_dt=base_dt, duration_s=1400, warm=True)
        heavy_fanout["headSha"] = "c" * 40
        for jm in heavy_fanout["jobs"]:  # type: ignore[union-attr]
            jm["labels"] = ["ubuntu-24.04"]

        # 4) Artifact-v2 targeted single-crate PR executing test-build-candidate MUST stay ordinary-code-pr
        artifact_v2_ordinary = _make_ordinary_run(6013, base_dt=base_dt, duration_s=480, warm=True)
        artifact_v2_ordinary["headSha"] = "f" * 40
        artifact_v2_ordinary["jobs"] = [
            *list(artifact_v2_ordinary["jobs"]),  # type: ignore[arg-type]
            {
                "name": "test-build-candidate / test-build-candidate",
                "conclusion": "success",
                "startedAt": _iso(base_dt + timedelta(minutes=6013, seconds=5)),
                "completedAt": _iso(base_dt + timedelta(minutes=6013, seconds=240)),
                "labels": ["ubuntu-24.04"],
                "steps": [],
            },
        ]

        # 5) Explicit pr_number not in pr_records must NOT fall back to a different PR sharing headBranch;
        #    and reused ambiguous branch name across 2 PRs must NOT join by branch.
        explicit_unlisted = _make_ordinary_run(
            6014, base_dt=base_dt, duration_s=390, warm=True, pr_number=9999
        )
        explicit_unlisted["headBranch"] = "task/docs-update"

        ambiguous_branch_run = _make_ordinary_run(6015, base_dt=base_dt, duration_s=400, warm=True)
        ambiguous_branch_run["headBranch"] = "task/reused-branch"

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
            {
                "number": 9304,
                "title": "[Slice: Dark] High fan-out crate targeted change",
                "headRefOid": "f" * 40,
                "headRefName": "task/artifact-v2",
                "mergedAt": "2026-12-13T09:12:00Z",
                "files": [{"path": "crates/beta_mod/src/lib.rs"}],
                "labels": [],
            },
            {
                "number": 9305,
                "title": "[Slice: Docs] Earlier reused branch PR",
                "headRefOid": "1" * 40,
                "headRefName": "task/reused-branch",
                "mergedAt": "2026-12-12T09:00:00Z",
                "files": [{"path": "doc/old.md"}],
                "labels": [],
            },
            {
                "number": 9306,
                "title": "[Slice: Docs] Later reused branch PR",
                "headRefOid": "2" * 40,
                "headRefName": "task/reused-branch",
                "mergedAt": "2026-12-13T09:15:00Z",
                "files": [{"path": "doc/new.md"}],
                "labels": [],
            },
        ]

        cutoff_iso = _iso(base_dt + timedelta(minutes=6005))
        enriched = enrich_actions_runs_with_pr_metadata(
            [
                pre_cutover,
                unverified_cache_code,
                docs_pr,
                heavy_fanout,
                artifact_v2_ordinary,
                explicit_unlisted,
                ambiguous_branch_run,
            ],
            pr_records,
            since_created_at=cutoff_iso,
        )
        self.assertEqual([r["databaseId"] for r in enriched], [6010, 6011, 6012, 6013, 6014, 6015])

        # 6010: missing cache evidence -> left unqualified, no fabricated cache_state
        self.assertEqual(enriched[0]["pr_number"], 9301)
        self.assertTrue(enriched[0]["merged"])
        self.assertEqual(enriched[0]["pr_class"], "ordinary-code-pr")
        self.assertNotIn("cache_state", enriched[0])
        self.assertIs(enriched[0]["include_in_pr_latency"], False)
        self.assertEqual(enriched[0]["latency_unqualified_reason"], "missing_verified_cache_evidence")

        # 6011: unambiguous branch join -> docs-only
        self.assertEqual(enriched[1]["pr_number"], 9302)
        self.assertEqual(enriched[1]["pr_class"], "docs-only")

        # 6012: historical ubuntu-24.04 job labels override current PR ci-priority label
        self.assertEqual(enriched[2]["pr_number"], 9303)
        self.assertEqual(enriched[2]["pr_class"], "cross-workspace-full-pr")
        self.assertNotIn("runner_class", enriched[2])
        converted_6012 = convert_actions_runs_to_health_and_phase4([enriched[2]])
        self.assertIn('runner_class = "ubuntu-24.04"', converted_6012["health_toml"])

        # 6013: artifact-v2 targeted single-crate PR stays ordinary-code-pr
        self.assertEqual(enriched[3]["pr_number"], 9304)
        self.assertEqual(enriched[3]["pr_class"], "ordinary-code-pr")

        # 6014 & 6015: join safety preserved
        self.assertEqual(enriched[4]["pr_number"], 9999)
        self.assertEqual(enriched[4]["pr_class"], "ordinary-code-pr")
        self.assertNotIn("pr_number", enriched[5])
        self.assertEqual(enriched[5]["pr_class"], "ordinary-code-pr")

        # Failed preflight with skipped rust-baseline and empty changed_files must NOT become docs-only
        failed_preflight = {
            "displayTitle": "[Slice: Dark] Broken import",
            "conclusion": "failure",
            "jobs": [
                {"name": "fast-preflight", "conclusion": "failure"},
                {"name": "rust-baseline", "conclusion": "skipped"},
            ],
        }
        self.assertEqual(classify_live_pr_change_class(failed_preflight, changed_files=()), "ordinary-code-pr")
        # Pure CI/governance Chore PR routes to engine-release unless selection_scope is full
        self.assertEqual(
            classify_live_pr_change_class(
                {"displayTitle": "[Slice: Chore] Enhance live telemetry collector"},
                changed_files=("scripts/governance/ci_baseline/live_actions_collector.py",),
            ),
            "engine-release",
        )
        self.assertEqual(
            classify_live_pr_change_class(
                {"displayTitle": "[Slice: Chore] Workflow change", "selection_scope": "full"},
                changed_files=(".github/workflows/rust.yml",),
            ),
            "cross-workspace-full-pr",
        )

        # Bridge excludes unverified-cache run 6010 from latency sample count and blocks both phase_exit_evaluation and oasis7_ci_health
        bridge_rep = run_live_health_bridge(REPO_ROOT, [enriched[0], enriched[3]])
        self.assertEqual(bridge_rep["unverified_cache_excluded_run_ids"], ["6010"])
        self.assertEqual(bridge_rep["phase_exit_evaluation"]["sample_count"], 1)
        self.assertEqual(
            bridge_rep["phase_exit_evaluation"]["qualification_status"],
            "unqualified (unverified_cache_evidence)",
        )
        self.assertFalse(bridge_rep["phase_exit_evaluation"]["phase3_exit_passed"])
        self.assertFalse(bridge_rep["phase_exit_evaluation"]["phase4_exit_passed"])
        self.assertTrue(
            any("unverified_cache_evidence" in r for r in bridge_rep["phase_exit_evaluation"]["phase4_blocking_reasons"])
        )
        self.assertFalse(bridge_rep["oasis7_ci_health"]["phase4_ready"])
        self.assertEqual(
            bridge_rep["oasis7_ci_health"]["latency"]["qualification_status"],
            "unqualified (unverified_cache_evidence)",
        )

    def test_fetch_github_actions_runs_multi_attempt_job_logs_and_unmatched_pr_hydration(self) -> None:
        import io
        import zipfile

        sel_zip_buf = io.BytesIO()
        with zipfile.ZipFile(sel_zip_buf, mode="w") as zf:
            zf.writestr("selection.json", json.dumps({"scope": "targeted", "groups": ["rust_baseline"]}))
        sel_zip_hex = sel_zip_buf.getvalue().hex()

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            gh_stub = root / "gh"
            gh_stub.write_text(
                "#!/usr/bin/env python3\n"
                "import json, sys\n"
                "args = sys.argv[1:]\n"
                "if args[0] == 'pr':\n"
                "    # Two other PRs reuse branch 'task/fast' while PR 9401 is omitted from initial pr list,\n"
                "    # and run 7001 ran on intermediate commit 'e'*40 != PR 9401 final headRefOid '9'*40!\n"
                "    print(json.dumps([\n"
                "        {'number': 9101, 'title': 'Old PR', 'headRefOid': '1'*40, 'headRefName': 'task/fast', 'mergedAt': None, 'files': [], 'labels': []},\n"
                "        {'number': 9102, 'title': 'Other PR', 'headRefOid': '2'*40, 'headRefName': 'task/fast', 'mergedAt': None, 'files': [], 'labels': []}\n"
                "    ]))\n"
                "elif 'workflows/rust.yml/runs' in args[1]:\n"
                "    print(json.dumps({'workflow_runs': [\n"
                "        {'id': 7000, 'run_attempt': 1, 'event': 'pull_request', 'display_title': 'Docs only paths-ignore',\n"
                "         'conclusion': 'skipped', 'created_at': '2026-12-13T09:08:00Z', 'updated_at': '2026-12-13T09:08:01Z',\n"
                "         'head_sha': 'd'*40, 'head_branch': 'task/docs', 'pull_requests': []},\n"
                "        {'id': 7001, 'run_attempt': 2,\n"
                "         'event': 'pull_request', 'display_title': 'Fast targeted change',\n"
                "         'conclusion': 'success', 'created_at': '2026-12-13T09:10:00Z',\n"
                "         'run_started_at': '2026-12-13T09:20:05Z', 'updated_at': '2026-12-13T09:26:45Z',\n"
                "         'head_sha': 'e'*40, 'head_branch': 'task/fast', 'pull_requests': []}\n"
                "    ]}))\n"
                "elif 'workflows/ordinary-cache.yml/runs' in args[1]:\n"
                "    print(json.dumps({'workflow_runs': [\n"
                "        {'id': 7009, 'run_attempt': 1, 'event': 'push', 'display_title': 'Ordinary Workspace Cache',\n"
                "         'conclusion': 'success', 'created_at': '2026-12-13T09:05:00Z',\n"
                "         'run_started_at': '2026-12-13T09:05:02Z', 'updated_at': '2026-12-13T09:09:02Z',\n"
                "         'head_sha': 'c'*40, 'head_branch': 'main', 'pull_requests': []}\n"
                "    ]}))\n"
                "elif '/runs/7009/attempts/1/jobs' in args[1]:\n"
                "    print(json.dumps({'jobs': [\n"
                "        {'id': 8901, 'name': 'oasis7-test-build-trusted', 'conclusion': 'success',\n"
                "         'started_at': '2026-12-13T09:05:02Z', 'completed_at': '2026-12-13T09:09:02Z',\n"
                "         'labels': ['ubuntu-24.04'], 'steps': []}\n"
                "    ]}))\n"
                "elif '/runs/7001/artifacts' in args[1]:\n"
                "    print(json.dumps({'artifacts': [{'id': 555, 'name': 'ci-selection-7001-2', 'expired': False}]}))\n"
                "elif '/artifacts/555/zip' in args[1]:\n"
                f"    sys.stdout.buffer.write(bytes.fromhex({sel_zip_hex!r}))\n"
                "elif '/runs/7001/attempts/1/jobs' in args[1]:\n"
                "    print(json.dumps({'jobs': [\n"
                "        {'id': 8101, 'name': 'rust-baseline', 'conclusion': 'failure',\n"
                "         'started_at': '2026-12-13T09:10:05Z', 'completed_at': '2026-12-13T09:15:05Z',\n"
                "         'labels': ['ubuntu-24.04'], 'steps': [{'name': 'Execute selected group', 'conclusion': 'failure'}]}\n"
                "    ]}))\n"
                "elif '/runs/7001/attempts/2/jobs' in args[1]:\n"
                "    print(json.dumps({'jobs': [\n"
                "        {'id': 8201, 'name': 'rust-baseline', 'conclusion': 'success',\n"
                "         'started_at': '2026-12-13T09:20:05Z', 'completed_at': '2026-12-13T09:22:05Z',\n"
                "         'labels': ['ubuntu-24.04'],\n"
                "         'steps': [{'name': 'Swatinem/rust-cache', 'conclusion': 'success'}]},\n"
                "        {'id': 8203, 'name': 'oasis7-test-build-candidate / oasis7-test-build-candidate', 'conclusion': 'success',\n"
                "         'started_at': '2026-12-13T09:20:05Z', 'completed_at': '2026-12-13T09:25:05Z',\n"
                "         'labels': ['ubuntu-24.04'],\n"
                "         'steps': [{'name': 'Restore compatible ordinary workspace cache', 'conclusion': 'success'}]},\n"
                "        {'id': 8202, 'name': 'required-gate', 'conclusion': 'success',\n"
                "         'started_at': '2026-12-13T09:26:40Z', 'completed_at': '2026-12-13T09:26:45Z',\n"
                "         'labels': ['ubuntu-24.04'], 'steps': []}\n"
                "    ]}))\n"
                "elif any('/jobs/8201/logs' in a for a in args):\n"
                "    # Auxiliary rust-baseline hit Swatinem/rust-cache, which MUST NOT mask primary workspace cold miss!\n"
                "    print('2026-12-13T09:20:06Z Cache hit for: v0-rust-linux-x64-aux')\n"
                "elif any('/jobs/8203/logs' in a for a in args):\n"
                "    if '--allow-escape-sequences' not in args:\n"
                "        sys.stderr.write('the response contains terminal escape sequences; pass --allow-escape-sequences to output it anyway\\n')\n"
                "        raise SystemExit(1)\n"
                "    # Primary workspace job hit mold tool cache, then missed ordinary workspace cache!\n"
                "    print('2026-12-13T09:20:06Z Cache restored from key: mold-archive-v3.0.0-X64-v1')\n"
                "    print('2026-12-13T09:20:07Z \\x1b[36mWorkspace cache unavailable; full build remains enabled: miss\\x1b[0m')\n"
                "    print('2026-12-13T09:20:07Z {\"action_cache_hit\": null, \"mode\": \"restore\", \"restored\": false}')\n"
                "elif any('/commits/' + ('e'*40) + '/pulls' in a for a in args):\n"
                "    print(json.dumps([{'number': 9401}]))\n"
                "elif any(a.endswith('/pulls/9401') for a in args):\n"
                "    print(json.dumps({'number': 9401, 'title': '[Slice: Dark] Fast targeted change',\n"
                "        'head': {'sha': '9'*40, 'ref': 'task/fast'}, 'merged_at': '2026-12-13T09:30:00Z',\n"
                "        'labels': [{'name': 'ci-priority'}]}))\n"
                "elif any('/pulls/9401/files' in a for a in args):\n"
                "    print(json.dumps([{'filename': 'crates/sample_mod/src/lib.rs'}]))\n"
                "else:\n"
                "    print(json.dumps({'workflow_runs': []}))\n",
                encoding="utf-8",
            )
            gh_stub.chmod(0o755)

            with self.assertRaises(ValueError):
                fetch_github_actions_runs("../bad/repo", gh_bin=str(gh_stub))

            fetched = fetch_github_actions_runs(
                "nil-studio/oasis7",
                rust_limit=5,
                other_limit=2,
                pr_limit=10,
                since_created_at="2026-12-13T09:00:00Z",
                gh_bin=str(gh_stub),
            )
            self.assertEqual(len(fetched), 4)
            skipped_live, att1, att2, cache_writer = fetched[0], fetched[1], fetched[2], fetched[3]
            self.assertEqual(skipped_live["databaseId"], 7000)
            self.assertEqual(skipped_live["conclusion"], "skipped")
            self.assertEqual(skipped_live["jobs"], [])

            self.assertEqual(att1["databaseId"], "7001-attempt-1")
            self.assertEqual(att1["pr_number"], 9401)
            self.assertEqual(att1["conclusion"], "failure")
            self.assertTrue(att1["prior_attempt"])
            self.assertFalse(att1.get("merged", False))
            self.assertIs(att1["include_in_pr_latency"], False)

            self.assertEqual(att2["databaseId"], 7001)
            self.assertEqual(att2["pr_number"], 9401)
            self.assertTrue(att2["merged"])
            self.assertEqual(att2["pr_class"], "ordinary-code-pr")
            self.assertEqual(att2["selection_scope"], "targeted")
            self.assertNotIn("runner_class", att2)
            self.assertIs(att2["cache_hit"], False)

            self.assertEqual(cache_writer["databaseId"], 7009)
            self.assertEqual(cache_writer["workflow"], "ordinary-cache.yml")

            # Fail-closed checks on skipped runs: all-skipped run list, executed job, None/"" job conclusion, or nonzero billing
            with self.assertRaisesRegex(ValueError, "no executed non-skipped"):
                convert_actions_runs_to_health_and_phase4([skipped_live])
            for bad_mut in (
                {"databaseId": 7008, "jobs": [{"name": "select", "conclusion": "success"}]},
                {"databaseId": 7010, "jobs": [{"name": "select", "conclusion": None}]},
                {"databaseId": 7011, "jobs": [{"name": "select", "conclusion": ""}]},
                {"databaseId": 7012, "billed_minutes": 1, "jobs": []},
            ):
                with self.assertRaisesRegex(ValueError, "unsupported terminal conclusion 'skipped'"):
                    convert_actions_runs_to_health_and_phase4([{**skipped_live, **bad_mut}])

            # Live fetcher also fails closed downstream when a 'skipped' listing has an executed job in /jobs
            bad_gh_stub = root / "gh_bad_skip"
            bad_gh_stub.write_text(
                "#!/usr/bin/env python3\n"
                "import json, sys\n"
                "args = sys.argv[1:]\n"
                "if args[0] == 'pr':\n"
                "    print('[]')\n"
                "elif 'workflows/rust.yml/runs' in args[1]:\n"
                "    print(json.dumps({'workflow_runs': [{'id': 7777, 'run_attempt': 1, 'event': 'pull_request',\n"
                "        'conclusion': 'skipped', 'created_at': '2026-12-13T09:08:00Z',\n"
                "        'updated_at': '2026-12-13T09:12:00Z', 'head_sha': 'a'*40, 'head_branch': 'task/x', 'pull_requests': []}]}))\n"
                "elif '/runs/7777/attempts/1/jobs' in args[1]:\n"
                "    print(json.dumps({'jobs': [{'id': 91, 'name': 'select', 'conclusion': 'success',\n"
                "        'started_at': '2026-12-13T09:08:05Z', 'completed_at': '2026-12-13T09:09:05Z', 'labels': ['ubuntu-24.04'], 'steps': []}]}))\n"
                "else:\n"
                "    print(json.dumps({'workflow_runs': []}))\n",
                encoding="utf-8",
            )
            bad_gh_stub.chmod(0o755)
            bad_fetched = fetch_github_actions_runs(
                "nil-studio/oasis7",
                rust_limit=2,
                other_limit=1,
                pr_limit=5,
                gh_bin=str(bad_gh_stub),
            )
            with self.assertRaisesRegex(ValueError, "unsupported terminal conclusion 'skipped' on run 7777"):
                convert_actions_runs_to_health_and_phase4(bad_fetched)

            bridge = run_live_health_bridge(
                REPO_ROOT,
                fetched,
                window_label="multi-attempt-cold",
            )
            self.assertEqual(bridge["skipped_zero_job_run_ids"], ["7000"])
            # Attempt 1 (5 min) + Attempt 2 (2 min + 5 min + 1 min gate = 8 min) + ordinary-cache.yml (4 min) = 17 total billed minutes across 1 merged PR
            self.assertEqual(bridge["oasis7_ci_health"]["cost"]["total_pool_billed_minutes"], 17)
            self.assertEqual(
                bridge["telemetry_report"]["whole_repo_cost"]["pools"]["image_and_cache_writer"]["total_minutes"],
                4.0,
            )
            self.assertEqual(bridge["oasis7_ci_health"]["cost"]["merged_code_pr_count"], 1)
            self.assertEqual(bridge["oasis7_ci_health"]["failure_attribution"]["total_failed_runs"], 1)
            self.assertEqual(bridge["oasis7_ci_health"]["latency"]["sample_count"], 1)
            self.assertEqual(bridge["oasis7_ci_health"]["latency"]["cold_sample_count"], 1)
            self.assertEqual(bridge["oasis7_ci_health"]["latency"]["warm_sample_count"], 0)

    def test_symlink_rejection_private_staging_cache_and_governance_prereq_propagation(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            src = root / "src"
            src.mkdir()
            (src / "real.rs").write_text("fn main() {}\n", encoding="utf-8")
            (src / "bad_link.rs").symlink_to(src / "real.rs")
            with self.assertRaisesRegex(ValueError, "refusing symlink"):
                _copy_regular_tree_rejecting_symlinks(src, root / "dst")

            # Build a minimal synthetic repo where tools/oasis7-ci (0.2.0) is ahead of third_party/oasis7-ci (0.1.0)
            repo = root / "repo"
            cache_dir = root / "priv-cache"
            stage_tmp = root / "stage-tmp"
            stage_tmp.mkdir()
            cargo_toml_tpl = '[workspace]\n[package]\nname = "oasis7-ci"\nversion = "{ver}"\nedition = "2024"\nlicense = "MIT"\n[dependencies]\n'
            cargo_lock_tpl = 'version = 4\n[[package]]\nname = "oasis7-ci"\nversion = "{ver}"\n'
            for rel_dir, ver, ret_msg in (
                ("third_party/oasis7-ci", "0.1.0", "old"),
                ("tools/oasis7-ci", "0.2.0", "new"),
            ):
                pkg = repo / rel_dir
                (pkg / "src").mkdir(parents=True)
                (pkg / "Cargo.toml").write_text(cargo_toml_tpl.format(ver=ver), encoding="utf-8")
                (pkg / "Cargo.lock").write_text(cargo_lock_tpl.format(ver=ver), encoding="utf-8")
                (pkg / "src" / "main.rs").write_text(f'fn main() {{ println!("{ret_msg}"); }}\n', encoding="utf-8")

            # 1) Cold stage + warm cache hit with private 0o700 cache permissions & full 64-hex bundle key
            bin_cold = _resolve_oasis7_ci_binary(repo, stage_tmp, cache_root=cache_dir)
            self.assertTrue(bin_cold.is_file())
            self.assertEqual(cache_dir.lstat().st_mode & 0o077, 0)
            staged_entries = list((cache_dir / "staged-bundles").iterdir())
            self.assertEqual(len(staged_entries), 1)
            self.assertEqual(len(staged_entries[0].name), len("bundle-") + 64)
            bin_warm = _resolve_oasis7_ci_binary(repo, stage_tmp, cache_root=cache_dir)
            self.assertEqual(bin_cold, bin_warm)

            # 2) Even when staged_bundle is warm-cached, replacing tools/oasis7-ci/src/main.rs with a symlink fails closed
            outside_rs = root / "outside_same.rs"
            outside_rs.write_text('fn main() { println!("new"); }\n', encoding="utf-8")
            main_rs = repo / "tools" / "oasis7-ci" / "src" / "main.rs"
            main_rs.unlink()
            main_rs.symlink_to(outside_rs)
            with self.assertRaisesRegex(ValueError, "refusing symlink"):
                _resolve_oasis7_ci_binary(repo, stage_tmp, cache_root=cache_dir)

            # 3) Parity fast-path check: symlink matching third_party/oasis7-ci content also fails closed
            outside_old = root / "outside_old.rs"
            outside_old.write_text('fn main() { println!("old"); }\n', encoding="utf-8")
            (repo / "tools" / "oasis7-ci" / "Cargo.toml").write_text(cargo_toml_tpl.format(ver="0.1.0"), encoding="utf-8")
            (repo / "tools" / "oasis7-ci" / "Cargo.lock").write_text(cargo_lock_tpl.format(ver="0.1.0"), encoding="utf-8")
            main_rs.unlink()
            main_rs.symlink_to(outside_old)
            with self.assertRaisesRegex(ValueError, "refusing symlink"):
                _resolve_oasis7_ci_binary(repo, stage_tmp, cache_root=cache_dir)

            # 4) Root directory symlink at tools/oasis7-ci fails closed
            import shutil as _shutil

            real_tools_pkg = root / "real_tools_pkg"
            _shutil.rmtree(repo / "tools" / "oasis7-ci")
            (real_tools_pkg / "src").mkdir(parents=True)
            (real_tools_pkg / "Cargo.toml").write_text(cargo_toml_tpl.format(ver="0.2.0"), encoding="utf-8")
            (real_tools_pkg / "Cargo.lock").write_text(cargo_lock_tpl.format(ver="0.2.0"), encoding="utf-8")
            (real_tools_pkg / "src" / "main.rs").write_text('fn main() { println!("new"); }\n', encoding="utf-8")
            (repo / "tools" / "oasis7-ci").symlink_to(real_tools_pkg)
            with self.assertRaisesRegex(ValueError, "refusing symlink"):
                _resolve_oasis7_ci_binary(repo, stage_tmp, cache_root=cache_dir)

        base_dt = datetime(2026, 12, 13, 10, 0, 0, tzinfo=timezone.utc)
        gov_prereq = _make_ordinary_run(8001, base_dt=base_dt, duration_s=300, warm=True)
        gov_prereq["governance_prereq_pr"] = True
        converted = convert_actions_runs_to_health_and_phase4([gov_prereq])
        self.assertEqual(converted["governance_prereq_prs"], 1)
        self.assertEqual(converted["phase_exit_evaluation"]["extra_governance_prereq_prs"], 1)
        self.assertTrue(
            any("governance_prereq" in r for r in converted["phase_exit_evaluation"]["phase4_blocking_reasons"])
        )


if __name__ == "__main__":
    unittest.main()
