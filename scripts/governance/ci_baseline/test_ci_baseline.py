#!/usr/bin/env python3
"""Unit tests for Phase 1 Python v0.x manifest, JSON replay contracts, and cost telemetry."""

from __future__ import annotations

import copy
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

_GOVERNANCE_DIR = Path(__file__).resolve().parents[1]
if str(_GOVERNANCE_DIR) not in sys.path:
    sys.path.insert(0, str(_GOVERNANCE_DIR))

from ci_baseline import (  # noqa: E402
    COST_POOLS,
    FROZEN_V0_CONTROL_PATHS,
    aggregate_latency_metrics,
    aggregate_whole_repo_cost,
    build_v0_manifest,
    canonical_json_dumps,
    canonical_json_loads,
    compute_run_timing,
    resolve_v0_control_paths,
    validate_audit_report,
    validate_compile_unit_evidence,
    validate_replay_input,
    validate_replay_output,
    verify_v0_manifest,
)

REPO_ROOT = Path(__file__).resolve().parents[3]


def _make_synthetic_repo(root: Path, *, ci_engine_files: tuple[str, ...] = ("__init__.py", "capability_schema.py")) -> None:
    for rel in FROZEN_V0_CONTROL_PATHS:
        target = root / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(f"# synthetic {rel}\n", encoding="utf-8")
    for name in ci_engine_files:
        target = root / "scripts/ci_engine" / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(f"# synthetic ci_engine/{name}\n", encoding="utf-8")


def _resign_manifest(manifest: dict) -> dict:
    signed = copy.deepcopy(manifest)
    unsigned = {k: v for k, v in signed.items() if k != "manifest_sha256"}
    signed["manifest_sha256"] = hashlib.sha256(canonical_json_dumps(unsigned).encode("utf-8")).hexdigest()
    return signed


def _valid_compile_unit(**overrides) -> dict:
    base = {
        "package": "oasis7_runtime",
        "target_kind": "lib",
        "target_name": "oasis7_runtime",
        "compile_context": "target:x86_64-unknown-linux-gnu",
        "execution_mode": "check",
        "profile": "dev",
        "default_features": False,
        "features": ["test_tier_required"],
        "input_fingerprint": "a" * 64,
        "satisfied_by": None,
    }
    base.update(overrides)
    return base


def _valid_run(
    *,
    runner_class: str = "standard_ubuntu_24_04",
    change_class: str = "ordinary_code_pr",
    attempt: int = 1,
    outcome: str = "success",
    cache_state: str = "warm_hit",
    queue_seconds: int = 60,
    exec_seconds: int = 240,
) -> dict:
    created = 1_764_583_200.0  # 2025-12-01T10:00:00Z
    started = created + queue_seconds
    completed = started + exec_seconds
    return {
        "runner_class": runner_class,
        "change_class": change_class,
        "attempt": attempt,
        "outcome": outcome,
        "cache_state": cache_state,
        "workflow_created_at": created,
        "run_started_at": started,
        "required_gate_completed_at": completed,
    }


class V0ManifestTests(unittest.TestCase):
    def test_real_repo_build_and_verify_manifest(self):
        manifest = build_v0_manifest(REPO_ROOT, base_sha="b36fe63a")
        self.assertEqual(manifest["schema_version"], 1)
        self.assertEqual(manifest["carrier_kind"], "python-v0")
        self.assertEqual(manifest["engine_version"], "0.1.0")
        self.assertEqual(manifest["base_sha"], "b36fe63a")
        self.assertEqual(verify_v0_manifest(REPO_ROOT, manifest), [])

        expected_paths = resolve_v0_control_paths(REPO_ROOT)
        entry_paths = [entry["path"] for entry in manifest["entries"]]
        self.assertEqual(entry_paths, list(expected_paths))
        self.assertEqual(entry_paths, sorted(entry_paths))
        for required in FROZEN_V0_CONTROL_PATHS:
            self.assertIn(required, entry_paths)
        real_ci_engine = (
            sorted(f"scripts/ci_engine/{p.name}" for p in (REPO_ROOT / "scripts/ci_engine").glob("*.py"))
            if (REPO_ROOT / "scripts/ci_engine").is_dir()
            else []
        )
        for engine_file in real_ci_engine:
            self.assertIn(engine_file, entry_paths)

    def test_manifest_cli_generate_and_verify_round_trip(self):
        script = REPO_ROOT / "scripts/governance/ci_baseline/v0_manifest.py"
        with tempfile.TemporaryDirectory() as tmp:
            out_path = Path(tmp) / "manifest.json"
            gen = subprocess.run(
                [
                    sys.executable,
                    str(script),
                    "generate",
                    "--repo-root",
                    str(REPO_ROOT),
                    "--base-sha",
                    "b36fe63a",
                    "--output",
                    str(out_path),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(gen.returncode, 0, gen.stderr)
            ver = subprocess.run(
                [
                    sys.executable,
                    str(script),
                    "verify",
                    "--repo-root",
                    str(REPO_ROOT),
                    "--manifest",
                    str(out_path),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(ver.returncode, 0, ver.stdout + ver.stderr)
            self.assertTrue(json.loads(ver.stdout)["ok"])

            tampered = json.loads(out_path.read_text(encoding="utf-8"))
            tampered["schema_version"] = 2
            out_path.write_text(json.dumps(tampered), encoding="utf-8")
            bad = subprocess.run(
                [
                    sys.executable,
                    str(script),
                    "verify",
                    "--repo-root",
                    str(REPO_ROOT),
                    "--manifest",
                    str(out_path),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(bad.returncode, 0)
            self.assertFalse(json.loads(bad.stdout)["ok"])

    def test_rejects_schema_carrier_tamper_unsorted_duplicate_missing_and_extra(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "repo"
            _make_synthetic_repo(root)
            baseline = build_v0_manifest(root, base_sha="deadbeef")
            self.assertEqual(verify_v0_manifest(root, baseline), [])

            for field, bad_val in (
                ("schema_version", 2),
                ("schema_version", True),
                ("schema_version", "1"),
                ("carrier_kind", "rust-cli-v1"),
                ("engine_version", "1.0.0"),
                ("manifest_sha256", "0" * 64),
            ):
                mutated = copy.deepcopy(baseline)
                mutated[field] = bad_val
                self.assertTrue(verify_v0_manifest(root, mutated), f"expected violation for {field}={bad_val!r}")

            # Tamper file contents on disk -> sha256 & size mismatch
            (root / "scripts/ci-tests.sh").write_text("#!/bin/sh\necho tampered\n", encoding="utf-8")
            violations = verify_v0_manifest(root, baseline)
            self.assertTrue(any("sha256 mismatch" in v for v in violations), violations)
            self.assertTrue(any("size_bytes mismatch" in v for v in violations), violations)
            # Restore original file content
            (root / "scripts/ci-tests.sh").write_text("# synthetic scripts/ci-tests.sh\n", encoding="utf-8")
            self.assertEqual(verify_v0_manifest(root, baseline), [])

            # Unsorted entries (even if manifest_sha256 is re-signed)
            unsorted_manifest = copy.deepcopy(baseline)
            unsorted_manifest["entries"] = list(reversed(unsorted_manifest["entries"]))
            unsorted_manifest = _resign_manifest(unsorted_manifest)
            self.assertTrue(
                any("sorted" in v for v in verify_v0_manifest(root, unsorted_manifest))
            )

            # Duplicate entry (even if re-signed)
            dup_manifest = copy.deepcopy(baseline)
            dup_manifest["entries"].append(copy.deepcopy(dup_manifest["entries"][0]))
            dup_manifest = _resign_manifest(dup_manifest)
            self.assertTrue(
                any("duplicate" in v for v in verify_v0_manifest(root, dup_manifest))
            )

            # Unexpected extra path (even if file exists on disk & manifest is re-signed)
            (root / "scripts/rogue_extra.py").write_text("# extra\n", encoding="utf-8")
            extra_manifest = copy.deepcopy(baseline)
            extra_bytes = (root / "scripts/rogue_extra.py").read_bytes()
            extra_manifest["entries"].append(
                {
                    "path": "scripts/rogue_extra.py",
                    "sha256": hashlib.sha256(extra_bytes).hexdigest(),
                    "size_bytes": len(extra_bytes),
                }
            )
            extra_manifest["entries"].sort(key=lambda e: e["path"])
            extra_manifest = _resign_manifest(extra_manifest)
            self.assertTrue(
                any("unexpected extra path" in v for v in verify_v0_manifest(root, extra_manifest))
            )
            (root / "scripts/rogue_extra.py").unlink()

            # Missing required entrypoint in entries (even if re-signed)
            missing_entry_manifest = copy.deepcopy(baseline)
            missing_entry_manifest["entries"] = [
                e for e in missing_entry_manifest["entries"] if e["path"] != "scripts/ci-tests.sh"
            ]
            missing_entry_manifest = _resign_manifest(missing_entry_manifest)
            self.assertTrue(
                any("missing required control path" in v for v in verify_v0_manifest(root, missing_entry_manifest))
            )

            # Missing file on disk
            (root / "scripts/check-local.py").unlink()
            self.assertTrue(
                any("missing control path" in v for v in verify_v0_manifest(root, baseline))
            )

            # Extra ci_engine file added on disk not present in manifest
            _make_synthetic_repo(root, ci_engine_files=("__init__.py", "capability_schema.py", "rogue_engine.py"))
            self.assertTrue(
                any("rogue_engine.py" in v for v in verify_v0_manifest(root, baseline))
            )

    def test_rejects_symlinks_at_leaf_intermediate_and_root_components(self):
        with tempfile.TemporaryDirectory() as tmp:
            base_dir = Path(tmp)
            outside = base_dir / "outside.py"
            outside.write_text("# outside\n", encoding="utf-8")

            # 1. Symlinked leaf file
            root_leaf = base_dir / "repo_leaf"
            _make_synthetic_repo(root_leaf)
            manifest = build_v0_manifest(root_leaf)
            leaf_path = root_leaf / "scripts/ci-tests.sh"
            leaf_path.unlink()
            leaf_path.symlink_to(outside)
            with self.assertRaisesRegex(ValueError, "symlink"):
                build_v0_manifest(root_leaf)
            violations = verify_v0_manifest(root_leaf, manifest)
            self.assertTrue(any("symlink" in v for v in violations), violations)

            # 2. Symlinked intermediate directory (scripts/ci_engine)
            root_dir_link = base_dir / "repo_dir_link"
            _make_synthetic_repo(root_dir_link)
            dir_manifest = build_v0_manifest(root_dir_link)
            real_engine = base_dir / "real_engine"
            real_engine.mkdir()
            for p in (root_dir_link / "scripts/ci_engine").iterdir():
                (real_engine / p.name).write_bytes(p.read_bytes())
                p.unlink()
            (root_dir_link / "scripts/ci_engine").rmdir()
            (root_dir_link / "scripts/ci_engine").symlink_to(real_engine)
            with self.assertRaisesRegex(ValueError, "symlink"):
                build_v0_manifest(root_dir_link)
            violations = verify_v0_manifest(root_dir_link, dir_manifest)
            self.assertTrue(any("symlink" in v for v in violations), violations)

            # 2b. Symlinked top-level intermediate directory (scripts)
            root_scripts_link = base_dir / "repo_scripts_link"
            _make_synthetic_repo(root_scripts_link)
            scripts_manifest = build_v0_manifest(root_scripts_link)
            real_scripts = base_dir / "real_scripts"
            (root_scripts_link / "scripts").rename(real_scripts)
            (root_scripts_link / "scripts").symlink_to(real_scripts)
            with self.assertRaisesRegex(ValueError, "symlink"):
                build_v0_manifest(root_scripts_link)
            violations = verify_v0_manifest(root_scripts_link, scripts_manifest)
            self.assertTrue(any("symlink" in v for v in violations), violations)

            # 3. Symlinked repo_root itself
            root_real = base_dir / "repo_real"
            _make_synthetic_repo(root_real)
            real_manifest = build_v0_manifest(root_real)
            root_symlink = base_dir / "repo_symlink"
            root_symlink.symlink_to(root_real)
            with self.assertRaisesRegex(ValueError, "symlink"):
                build_v0_manifest(root_symlink)
            violations = verify_v0_manifest(root_symlink, real_manifest)
            self.assertTrue(any("symlink" in v for v in violations), violations)


class ReplayContractTests(unittest.TestCase):
    def test_canonical_json_rejects_nan_and_infinity_and_enforces_format(self):
        dumped = canonical_json_dumps({"b": 2, "a": [1, {"z": True}]})
        self.assertEqual(dumped, '{"a":[1,{"z":true}],"b":2}')

        for bad in (
            {"x": float("nan")},
            {"x": float("inf")},
            {"nested": [{"y": float("-inf")}]},
            {1: "non-string-key"},
        ):
            with self.assertRaises(ValueError):
                canonical_json_dumps(bad)

        for bad_raw in ('{"x":NaN}', '{"x":Infinity}', '{"x":-Infinity}'):
            with self.assertRaises(ValueError):
                canonical_json_loads(bad_raw)

    def test_validate_replay_input_contracts(self):
        curated = {
            "schema_version": 1,
            "sample_id": "curated-pr-8630",
            "corpus_kind": "curated",
            "pr_number": 8630,
            "base_sha": "a" * 40,
            "head_sha": "b" * 40,
            "changed_paths": ["crates/oasis7_runtime/src/lib.rs"],
            "profile": "pr-fast",
            "expected_obligations": {"scope": "targeted", "groups": ["baseline", "oasis7_required"]},
            "metadata": {"defect_tag": "pr-8630"},
        }
        norm = validate_replay_input(curated)
        self.assertEqual(norm["pr_number"], 8630)

        rolling = dict(curated, sample_id="rolling-001", corpus_kind="rolling", pr_number=None)
        self.assertIsNone(validate_replay_input(rolling)["pr_number"])

        for mut in (
            {"schema_version": 2},
            {"schema_version": True},
            {"corpus_kind": "synthetic"},
            {"profile": "unknown-profile"},
            {"sample_id": "   "},
            {"pr_number": True},
            {"pr_number": 0},
            {"changed_paths": ["a.rs", "a.rs"]},
            {"changed_paths": [""]},
            {"expected_obligations": {"score": float("nan")}},
            {"metadata": None},
            {"unexpected_key": 1},
        ):
            bad = dict(curated, **mut)
            with self.assertRaises(ValueError, msg=f"expected failure for {mut!r}"):
                validate_replay_input(bad)

    def test_compile_unit_evidence_fail_closed_blocks_incomplete_satisfied_by(self):
        unit = _valid_compile_unit(satisfied_by="rust-architecture")
        norm = validate_compile_unit_evidence(unit)
        self.assertEqual(norm["satisfied_by"], "rust-architecture")

        # Fail-closed: if satisfied_by is set, omitting or emptying ANY identity field must fail
        for field in (
            "package",
            "target_kind",
            "target_name",
            "compile_context",
            "execution_mode",
            "profile",
            "input_fingerprint",
        ):
            for bad_val in ("", "  ", None):
                bad = _valid_compile_unit(satisfied_by="rust-architecture")
                if bad_val is None:
                    bad.pop(field)
                else:
                    bad[field] = bad_val
                with self.assertRaises(ValueError, msg=f"expected fail-closed rejection for {field}={bad_val!r}"):
                    validate_compile_unit_evidence(bad)

        with self.assertRaises(ValueError):
            validate_compile_unit_evidence(_valid_compile_unit(satisfied_by=""))
        with self.assertRaises(ValueError):
            validate_compile_unit_evidence(_valid_compile_unit(default_features=1))

    def test_validate_replay_output_and_incomplete_coverage(self):
        valid_ok = {
            "schema_version": 1,
            "carrier_kind": "python-v0",
            "engine_version": "0.1.0",
            "sample_id": "curated-pr-8630",
            "status": "ok",
            "scope": "targeted",
            "groups": ["workflow_governance", "baseline"],
            "ordinary_execution": "inline",
            "selected_packages": ["oasis7_runtime"],
            "host_docker_targets": [],
            "compile_unit_evidence": [_valid_compile_unit()],
            "cache_identities": [{"family": "ordinary-workspace-v1", "key": "abc"}],
            "failure_reason": None,
        }
        norm_ok = validate_replay_output(valid_ok)
        self.assertEqual(norm_ok["groups"], ["baseline", "workflow_governance"])

        incomplete = dict(
            valid_ok,
            carrier_kind="rust-cli-v1",
            status="incomplete_coverage",
            scope="full",
            failure_reason="missing preserved git bundle for sample",
        )
        self.assertEqual(validate_replay_output(incomplete)["status"], "incomplete_coverage")

        # incomplete_coverage / error require failure_reason; ok forbids failure_reason
        with self.assertRaises(ValueError):
            validate_replay_output(dict(incomplete, failure_reason=None))
        with self.assertRaises(ValueError):
            validate_replay_output(dict(valid_ok, status="error", failure_reason=""))
        with self.assertRaises(ValueError):
            validate_replay_output(dict(valid_ok, failure_reason="should not be set on ok"))
        with self.assertRaises(ValueError):
            validate_replay_output(dict(valid_ok, compile_unit_evidence=[_valid_compile_unit(target_name="")]))
        with self.assertRaises(ValueError):
            validate_replay_output(dict(valid_ok, cache_identities=[{}]))

    def test_validate_audit_report_contracts(self):
        report = {
            "schema_version": 1,
            "baseline_carrier": "python-v0",
            "candidate_carrier": "rust-cli-v1",
            "total_samples": 105,
            "passed_samples": 104,
            "incomplete_coverage_samples": 1,
            "failed_samples": 0,
            "coverage_regressions": [],
            "execution_costs": {
                "offline_replay_seconds": 12.5,
                "real_execution_seconds": 340.0,
                "real_execution_samples": 3,
            },
        }
        norm = validate_audit_report(report)
        self.assertEqual(norm["execution_costs"]["offline_replay_seconds"], 12.5)

        with self.assertRaises(ValueError):
            validate_audit_report(dict(report, passed_samples=105))  # sum != total
        with self.assertRaises(ValueError):
            validate_audit_report(dict(report, coverage_regressions=[{"sample_id": "x"}]))  # failed_samples == 0
        with self.assertRaises(ValueError):
            validate_audit_report(
                dict(
                    report,
                    execution_costs={
                        "offline_replay_seconds": float("nan"),
                        "real_execution_seconds": 0.0,
                        "real_execution_samples": 0,
                    },
                )
            )


class CostTelemetryTests(unittest.TestCase):
    def test_created_at_queue_time_included_vs_run_started_at(self):
        timing = compute_run_timing(
            {
                "workflow_created_at": "2026-12-01T10:00:00Z",
                "run_started_at": "2026-12-01T10:02:00+00:00",
                "required_gate_completed_at": "2026-12-01T10:07:00Z",
                "attempt": 1,
                "outcome": "success",
            }
        )
        self.assertEqual(timing["queue_seconds"], 120.0)
        self.assertEqual(timing["execution_seconds"], 300.0)
        # End-to-end MUST be required_gate_completed_at - workflow_created_at (420s), NEVER 300s!
        self.assertEqual(timing["end_to_end_seconds"], 420.0)
        self.assertEqual(timing["attempt"], 1)

        # Reject missing required_gate_completed_at on success (even if completed_at is provided)
        with self.assertRaises(ValueError):
            compute_run_timing(
                {
                    "workflow_created_at": "2026-12-01T10:00:00Z",
                    "run_started_at": "2026-12-01T10:01:00Z",
                    "completed_at": "2026-12-01T10:05:00Z",
                    "outcome": "success",
                }
            )

        # Reject inverted, missing, or non-UTC timestamps
        for bad_run in (
            {
                "workflow_created_at": "2026-12-01T10:05:00Z",
                "run_started_at": "2026-12-01T10:02:00Z",
                "required_gate_completed_at": "2026-12-01T10:07:00Z",
                "outcome": "success",
            },
            {
                "workflow_created_at": "2026-12-01T10:00:00Z",
                "run_started_at": "2026-12-01T10:05:00Z",
                "required_gate_completed_at": "2026-12-01T10:04:00Z",
                "outcome": "success",
            },
            {
                "workflow_created_at": "2026-12-01T10:00:00",  # naive timestamp
                "run_started_at": "2026-12-01T10:01:00Z",
                "required_gate_completed_at": "2026-12-01T10:02:00Z",
                "outcome": "success",
            },
            {
                "workflow_created_at": "2026-12-01T10:00:00+02:00",  # non-UTC
                "run_started_at": "2026-12-01T10:01:00Z",
                "required_gate_completed_at": "2026-12-01T10:02:00Z",
                "outcome": "success",
            },
            {
                "workflow_created_at": "2026-12-01T10:00:00Z",
                "run_started_at": "2026-12-01T10:01:00Z",
                "required_gate_completed_at": "2026-12-01T10:02:00Z",
                "attempt": True,
                "outcome": "success",
            },
        ):
            with self.assertRaises(ValueError):
                compute_run_timing(bad_run)

    def test_warm_and_cold_combined_p95_vs_warm_only_and_min_samples_guard(self):
        # 27 fast warm runs (240s) + 3 slow cold runs (900s) => 30 combined samples
        runs = [
            _valid_run(cache_state="warm_hit", queue_seconds=40, exec_seconds=200)
            for _ in range(27)
        ] + [
            _valid_run(cache_state="cold_miss", queue_seconds=100, exec_seconds=800)
            for _ in range(3)
        ]
        # Add extra runs in other strata that must NOT dilute or bypass standard ordinary success
        runs.extend(
            [
                _valid_run(runner_class="priority_larger", cache_state="warm_hit", queue_seconds=10, exec_seconds=90),
                _valid_run(change_class="docs_only", cache_state="warm_hit", queue_seconds=5, exec_seconds=25),
                _valid_run(
                    change_class="cross_workspace_full_pr",
                    attempt=2,
                    cache_state="cold_miss",
                    queue_seconds=60,
                    exec_seconds=1200,
                ),
                _valid_run(outcome="failure", cache_state="warm_hit", queue_seconds=15, exec_seconds=45),
                _valid_run(outcome="cancelled", cache_state="cold_miss", queue_seconds=15, exec_seconds=30),
            ]
        )

        report = aggregate_latency_metrics(runs, min_samples=30)
        self.assertEqual(report["qualification_status"], "qualified")
        headline = report["headline_ordinary_success"]
        self.assertEqual(headline["sample_count"], 30)
        self.assertEqual(headline["warm_hit_samples"], 27)
        self.assertEqual(headline["cold_miss_samples"], 3)
        self.assertTrue(headline["combines_warm_and_cold"])

        # Warm-only P95 is 240s, but combined warm+cold P95 must reflect the cold tail (> 600s)!
        warm_only_p95 = report["cache_attribution"]["warm_hit"]["p95_seconds"]
        cold_only_p95 = report["cache_attribution"]["cold_miss"]["p95_seconds"]
        self.assertEqual(warm_only_p95, 240.0)
        self.assertEqual(cold_only_p95, 900.0)
        self.assertGreater(headline["p95_seconds"], warm_only_p95)
        self.assertGreater(headline["p95_seconds"], 600.0)

        # Verify failure-to-conclusion stats and all 5 stratification dimensions
        self.assertEqual(report["failure_to_conclusion"]["overall"]["sample_count"], 2)
        self.assertEqual(report["failure_to_conclusion"]["standard_ordinary_pr"]["sample_count"], 2)
        self.assertEqual(set(report["dimensions"].keys()), {"runner_class", "change_class", "attempt_bucket", "outcome", "cache_state"})
        self.assertEqual(report["dimensions"]["runner_class"]["priority_larger"]["sample_count"], 1)
        self.assertEqual(report["dimensions"]["change_class"]["docs_only"]["sample_count"], 1)
        self.assertEqual(report["dimensions"]["attempt_bucket"]["rerun"]["sample_count"], 1)

        # Fewer than 30 standard ordinary success samples => observational_only (insufficient_sample)
        under_threshold = [_valid_run(cache_state="warm_hit") for _ in range(29)] + [
            _valid_run(runner_class="priority_larger", cache_state="warm_hit") for _ in range(10)
        ]
        obs = aggregate_latency_metrics(under_threshold, min_samples=30)
        self.assertEqual(obs["headline_ordinary_success"]["sample_count"], 29)
        self.assertEqual(obs["qualification_status"], "observational_only (insufficient_sample)")

    def test_r6_four_pool_whole_repo_cost_and_amortization(self):
        entries = [
            {"pool": "ordinary_pr", "billed_minutes": 100.0, "outcome": "success", "attempt": 1},
            {"pool": "ordinary_pr", "billed_minutes": 40.0, "outcome": "failure", "attempt": 2},
            {"pool": "engine_release_and_replay", "billed_minutes": 25.5, "outcome": "cancelled", "attempt": 1},
            {"pool": "image_and_cache_writer", "billed_minutes": 60.0, "outcome": "success", "attempt": 1},
            {"pool": "periodic_and_candidate_full", "billed_minutes": 174.5, "outcome": "timed_out", "attempt": 2},
        ]
        cost = aggregate_whole_repo_cost(entries, merged_ordinary_code_prs=10)
        self.assertEqual(cost["window_total_minutes"], 400.0)
        self.assertEqual(cost["merged_ordinary_code_prs"], 10)
        self.assertEqual(cost["amortized_minutes_per_merged_ordinary_code_pr"], 40.0)
        self.assertEqual(set(cost["pools"].keys()), set(COST_POOLS))
        self.assertEqual(cost["pools"]["ordinary_pr"]["total_minutes"], 140.0)
        self.assertEqual(cost["pools"]["ordinary_pr"]["non_success_minutes"], 40.0)
        self.assertEqual(cost["pools"]["ordinary_pr"]["rerun_minutes"], 40.0)
        self.assertEqual(cost["pools"]["engine_release_and_replay"]["non_success_minutes"], 25.5)
        self.assertEqual(cost["pools"]["periodic_and_candidate_full"]["rerun_minutes"], 174.5)

        zero_prs = aggregate_whole_repo_cost(entries, merged_ordinary_code_prs=0)
        self.assertIsNone(zero_prs["amortized_minutes_per_merged_ordinary_code_pr"])

        for bad_entries, prs in (
            ([{"pool": "unknown_pool", "billed_minutes": 10.0}], 1),
            ([{"pool": "ordinary_pr", "billed_minutes": -1.0}], 1),
            ([{"pool": "ordinary_pr", "billed_minutes": float("nan")}], 1),
            ([{"pool": "ordinary_pr", "billed_minutes": True}], 1),
            (entries, -1),
            (entries, True),
        ):
            with self.assertRaises(ValueError):
                aggregate_whole_repo_cost(bad_entries, prs)

    def test_collect_baseline_cli_offline_round_trip(self):
        script = REPO_ROOT / "scripts/governance/ci_baseline/cost_telemetry.py"
        payload = {
            "schema_version": 1,
            "window_label": "2026-11-08..2026-12-08",
            "merged_ordinary_code_prs": 4,
            "runs": [
                _valid_run(cache_state="warm_hit", queue_seconds=30, exec_seconds=210),
                _valid_run(cache_state="cold_miss", queue_seconds=60, exec_seconds=540),
            ],
            "cost_entries": [
                {"pool": "ordinary_pr", "billed_minutes": 50.0, "outcome": "success"},
                {"pool": "engine_release_and_replay", "billed_minutes": 10.0, "outcome": "failure"},
                {"pool": "image_and_cache_writer", "billed_minutes": 20.0, "outcome": "success"},
                {"pool": "periodic_and_candidate_full", "billed_minutes": 40.0, "outcome": "cancelled"},
            ],
        }
        with tempfile.TemporaryDirectory() as tmp:
            in_path = Path(tmp) / "input.json"
            out_path = Path(tmp) / "baseline-report.json"
            in_path.write_text(json.dumps(payload), encoding="utf-8")
            proc = subprocess.run(
                [
                    sys.executable,
                    str(script),
                    "collect-baseline",
                    "--input",
                    str(in_path),
                    "--output",
                    str(out_path),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            report = json.loads(out_path.read_text(encoding="utf-8"))
            self.assertEqual(report["report_kind"], "ci_baseline_telemetry_report_v1")
            self.assertEqual(
                report["latency"]["qualification_status"],
                "observational_only (insufficient_sample)",
            )
            self.assertEqual(report["whole_repo_cost"]["window_total_minutes"], 120.0)
            self.assertEqual(
                report["whole_repo_cost"]["amortized_minutes_per_merged_ordinary_code_pr"],
                30.0,
            )



class Phase4ReadinessAndControlPlaneAuditTests(unittest.TestCase):
    def test_five_surface_classification_and_dynamic_policy_exemption(self) -> None:
        from ci_baseline import (
            classify_ci_control_plane_surface,
            is_dynamic_only_policy_toml_change,
            parse_slice_from_subject,
        )

        self.assertEqual(parse_slice_from_subject("[Slice: Dark] feat: add logic"), "Dark")
        self.assertEqual(parse_slice_from_subject("[slice: ci-release] release 0.1.1"), "CI-Release")
        self.assertEqual(parse_slice_from_subject("ordinary unlabeled commit"), "Unlabeled")

        self.assertEqual(
            classify_ci_control_plane_surface(".github/workflows/rust.yml", "Dark"),
            "surface-1:generated-workflows",
        )
        self.assertEqual(
            classify_ci_control_plane_surface(".github/workflows/rust.yml", "CI-Release"),
            "",
        )
        self.assertEqual(
            classify_ci_control_plane_surface("third_party/oasis7-ci/Cargo.toml", "Chore"),
            "surface-2:frozen-ci-bundle",
        )
        self.assertEqual(
            classify_ci_control_plane_surface("tools/oasis7-ci/src/lib.rs", "Chore"),
            "",
        )
        self.assertEqual(
            classify_ci_control_plane_surface("tools/oasis7-ci/src/lib.rs", "Dark"),
            "surface-4:ci-engineering-assets",
        )
        self.assertEqual(
            classify_ci_control_plane_surface("scripts/check-pr-boundaries.sh", "Chore"),
            "surface-5:boundary-gate-self",
        )

        base_pol = 'ci_version = "0.1.1"\n[routing]\nmax_shard_slots = 4\n[package_overrides.alpha]\ncost_weight = 1\n'
        dyn_pol = 'ci_version = "0.1.1"\n[routing]\nmax_shard_slots = 8\n[package_overrides.alpha]\ncost_weight = 3\n'
        stat_pol = 'ci_version = "0.1.2"\n[routing]\nmax_shard_slots = 4\n[package_overrides.alpha]\ncost_weight = 1\n'
        ff_base = 'ci_version = "0.1.1"\n[feature_flags]\nshadow_reconcile = false\n[[transition_flags]]\nflag = "f1"\ntarget_version = "0.2.0"\nretire_by_version = "0.4.0"\nintroduced_pr = 1\n'
        ff_mut = 'ci_version = "0.1.1"\n[feature_flags]\nshadow_reconcile = true\n[[transition_flags]]\nflag = "f1"\ntarget_version = "0.2.0"\nretire_by_version = "0.4.0"\nintroduced_pr = 1\n'
        tf_mut = 'ci_version = "0.1.1"\n[feature_flags]\nshadow_reconcile = false\n[[transition_flags]]\nflag = "f2"\ntarget_version = "0.2.0"\nretire_by_version = "0.4.0"\nintroduced_pr = 2\n'
        self.assertTrue(is_dynamic_only_policy_toml_change(base_pol, dyn_pol))
        self.assertFalse(is_dynamic_only_policy_toml_change(base_pol, stat_pol))
        # Parity with scripts/check-pr-boundaries.sh: feature_flags and transition_flags are NOT dynamic-exempt.
        self.assertFalse(is_dynamic_only_policy_toml_change(ff_base, ff_mut))
        self.assertFalse(is_dynamic_only_policy_toml_change(ff_base, tf_mut))
        self.assertEqual(
            classify_ci_control_plane_surface("ci/policy.toml", "Dark", dynamic_only_policy_change=True),
            "",
        )
        self.assertEqual(
            classify_ci_control_plane_surface("ci/policy.toml", "Dark", dynamic_only_policy_change=False),
            "surface-3:policy-static-lock",
        )

    def test_advisory_history_audit_synthetic_and_live_surfaces(self) -> None:
        from ci_baseline import audit_control_plane_lock_history

        with tempfile.TemporaryDirectory(prefix="ci-phase4-adv-hist-") as tmp:
            repo = Path(tmp)
            subprocess.run(["git", "init", "-q", "-b", "main", str(repo)], check=True)
            subprocess.run(["git", "-C", str(repo), "config", "user.email", "t@e.invalid"], check=True)
            subprocess.run(["git", "-C", str(repo), "config", "user.name", "T"], check=True)

            (repo / "ci").mkdir(parents=True)
            (repo / "ci" / "policy.toml").write_text(
                'ci_version = "0.1.1"\n[routing]\nmax_shard_slots = 4\n',
                encoding="utf-8",
            )
            subprocess.run(["git", "-C", str(repo), "add", "-A"], check=True)
            subprocess.run(["git", "-C", str(repo), "commit", "-qm", "seed"], check=True)

            # 1) [Slice: Dark] business crate + dynamic-only policy edit -> 0 hits
            (repo / "crates" / "sample_pkg").mkdir(parents=True)
            (repo / "crates" / "sample_pkg" / "lib.rs").write_text("pub fn x() {}\n", encoding="utf-8")
            (repo / "ci" / "policy.toml").write_text(
                'ci_version = "0.1.1"\n[routing]\nmax_shard_slots = 8\n',
                encoding="utf-8",
            )
            subprocess.run(["git", "-C", str(repo), "add", "-A"], check=True)
            subprocess.run(["git", "-C", str(repo), "commit", "-qm", "[Slice: Dark] update routing (#1)"], check=True)

            # 2) [Slice: Chore] tools/oasis7-ci edit -> allowed without false positive
            (repo / "tools" / "oasis7-ci").mkdir(parents=True)
            (repo / "tools" / "oasis7-ci" / "lib.rs").write_text("pub fn y() {}\n", encoding="utf-8")
            subprocess.run(["git", "-C", str(repo), "add", "-A"], check=True)
            subprocess.run(["git", "-C", str(repo), "commit", "-qm", "[Slice: Chore] engine dark (#2)"], check=True)

            # 3) [Slice: CI-Release] workflow + bundle release -> allowed
            (repo / ".github" / "workflows").mkdir(parents=True)
            (repo / ".github" / "workflows" / "rust.yml").write_text("name: Rust\n", encoding="utf-8")
            (repo / "third_party" / "oasis7-ci").mkdir(parents=True)
            (repo / "third_party" / "oasis7-ci" / "RELEASE_MANIFEST.json").write_text("{}\n", encoding="utf-8")
            subprocess.run(["git", "-C", str(repo), "add", "-A"], check=True)
            subprocess.run(["git", "-C", str(repo), "commit", "-qm", "[Slice: CI-Release] release (#3)"], check=True)

            clean_audit = audit_control_plane_lock_history(repo, count=10)
            self.assertEqual(clean_audit["audited_commit_count"], 3)
            self.assertEqual(clean_audit["explicit_slice_ordinary_false_positive_count"], 0)
            self.assertTrue(clean_audit["advisory_zero_false_positives"])

            # 4) Negative: [Slice: Bugfix] modifying surface-4 frozen entrypoint is flagged
            (repo / "scripts").mkdir(parents=True)
            (repo / "scripts" / "ci-required-scope.json").write_text("{}\n", encoding="utf-8")
            subprocess.run(["git", "-C", str(repo), "add", "-A"], check=True)
            subprocess.run(["git", "-C", str(repo), "commit", "-qm", "[Slice: Bugfix] touch scope (#4)"], check=True)

            flagged_audit = audit_control_plane_lock_history(repo, count=10)
            self.assertFalse(flagged_audit["advisory_zero_false_positives"])
            self.assertEqual(flagged_audit["explicit_slice_ordinary_false_positive_count"], 1)

            # A non-release workflow edit must still be flagged, even when
            # older advisory hits have rolled out of the selected window.
            workflow = ".github/workflows/rust.yml"
            (repo / workflow).write_text("name: Rust changed\n", encoding="utf-8")
            subprocess.run(["git", "-C", str(repo), "commit", "-qam", "[Slice: Bugfix] change gate (#5)"], check=True)
            recent = audit_control_plane_lock_history(repo, count=1)
            self.assertEqual(recent["audited_commit_count"], 1)
            self.assertFalse(recent["advisory_zero_false_positives"])
            self.assertEqual(recent["explicit_slice_ordinary_false_positive_count"], 1)
            self.assertEqual(recent["explicit_slice_ordinary_false_positives"][0]["hits"], [
                {"path": workflow, "surface": "surface-1:generated-workflows"},
            ])

        # Real advisory findings inform Phase 4 readiness, not the pass/fail
        # result of every unrelated PR in the next 50 first-parent commits.
        repo_root = Path(__file__).resolve().parents[3]
        live_audit = audit_control_plane_lock_history(repo_root, count=50)
        self.assertEqual(live_audit["audited_commit_count"], 50)
        findings = live_audit["explicit_slice_ordinary_false_positives"]
        self.assertEqual(live_audit["explicit_slice_ordinary_false_positive_count"], len(findings))
        self.assertEqual(live_audit["advisory_zero_false_positives"], not findings)
        for rec in findings:
            surfaces = sorted({hit["surface"] for hit in rec["hits"]})
            print(f"::warning::CI control-plane advisory {rec['commit_sha']}: {', '.join(surfaces)}")

    def test_github_actions_normalizer_and_phase3_phase4_exit_gates(self) -> None:
        from ci_baseline import evaluate_phase_exit_gates, normalize_github_actions_runs
        from ci_baseline.phase4_readiness import main as p4_main

        raw_runs = []
        for i in range(32):
            is_cold = i % 8 == 0
            dur = 1410 if is_cold else 920
            raw_runs.append(
                {
                    "pool": "ordinary_pr",
                    "conclusion": "success",
                    "run_attempt": 1,
                    "billed_minutes": 18.0 if is_cold else 12.0,
                    "runner_label": "ubuntu-24.04",
                    "change_class": "ordinary_code_pr",
                    "cache_hit": not is_cold,
                    "created_at": 1_760_000_000 + i * 1800,
                    "run_started_at": 1_760_000_000 + i * 1800 + 15,
                    "required_gate_completed_at": 1_760_000_000 + i * 1800 + 15 + dur,
                }
            )
        raw_runs.append(
            {
                "pool": "periodic_and_candidate_full",
                "conclusion": "success",
                "run_attempt": 1,
                "billed_minutes": 35.0,
            }
        )
        cand_report = normalize_github_actions_runs(
            raw_runs,
            merged_ordinary_code_prs=25,
            window_label="phase4-window",
        )
        base_report = normalize_github_actions_runs(
            [
                {**r, "billed_minutes": float(r["billed_minutes"]) * 1.5}
                for r in raw_runs
            ],
            merged_ordinary_code_prs=25,
            window_label="phase1-baseline",
        )
        adv_ok = {"advisory_zero_false_positives": True}

        gate = evaluate_phase_exit_gates(
            cand_report,
            baseline_report=base_report,
            advisory_audit=adv_ok,
            extra_governance_prereq_prs=0,
        )
        self.assertTrue(gate["phase3_exit_passed"], gate["phase3_blocking_reasons"])
        self.assertTrue(gate["phase4_exit_passed"], gate["phase4_blocking_reasons"])
        self.assertTrue(gate["cost_net_reduced_vs_baseline"])

        # Natural 100% warm-cache window (32 warm, 0 cold, <= 1500s) passes without requiring artificial cold misses
        all_warm_report = normalize_github_actions_runs(
            [
                {**r, "cache_hit": True} if r["pool"] == "ordinary_pr" else r
                for r in raw_runs
            ],
            merged_ordinary_code_prs=25,
            window_label="all-warm-window",
        )
        all_warm_gate = evaluate_phase_exit_gates(
            all_warm_report,
            baseline_report=base_report,
            advisory_audit=adv_ok,
        )
        self.assertEqual(all_warm_gate["cold_miss_samples"], 0)
        self.assertTrue(all_warm_gate["phase3_exit_passed"], all_warm_gate["phase3_blocking_reasons"])
        self.assertTrue(all_warm_gate["phase4_exit_passed"], all_warm_gate["phase4_blocking_reasons"])

        # 0% warm-cache window (0 warm, 32 cold) fails closed with missing_warm_hit_samples
        all_cold_report = normalize_github_actions_runs(
            [
                {**r, "cache_hit": False} if r["pool"] == "ordinary_pr" else r
                for r in raw_runs
            ],
            merged_ordinary_code_prs=25,
            window_label="all-cold-window",
        )
        all_cold_gate = evaluate_phase_exit_gates(
            all_cold_report,
            baseline_report=base_report,
            advisory_audit=adv_ok,
        )
        self.assertFalse(all_cold_gate["phase3_exit_passed"])
        self.assertFalse(all_cold_gate["phase4_exit_passed"])
        self.assertEqual(
            all_cold_gate["qualification_status"],
            "unqualified (missing_warm_cache_samples)",
        )
        self.assertIn("missing_warm_hit_samples", all_cold_gate["phase4_blocking_reasons"])

        # P95 > 1500s (25m) blocks Phase 4 with p95_exceeds_1500s
        over_25m_runs = [
            (
                {
                    **r,
                    "required_gate_completed_at": int(r["created_at"]) + 1580,
                }
                if idx < 4 and r["pool"] == "ordinary_pr"
                else r
            )
            for idx, r in enumerate(raw_runs)
        ]
        over_25m_report = normalize_github_actions_runs(
            over_25m_runs,
            merged_ordinary_code_prs=25,
            window_label="over-25m-window",
        )
        over_25m_gate = evaluate_phase_exit_gates(
            over_25m_report,
            baseline_report=base_report,
            advisory_audit=adv_ok,
        )
        self.assertFalse(over_25m_gate["phase4_exit_passed"])
        self.assertTrue(
            any(r.startswith("p95_exceeds_1500s") for r in over_25m_gate["phase4_blocking_reasons"]),
            over_25m_gate["phase4_blocking_reasons"],
        )

        # Negative check (Section 9.2 30-sample floor): <30 samples (even with min_samples=2 override) blocks BOTH Phase 3 & Phase 4
        tiny_report = normalize_github_actions_runs(
            raw_runs[:2],
            merged_ordinary_code_prs=2,
            window_label="tiny-window",
            min_samples=2,
        )
        self.assertEqual(tiny_report["latency"]["qualification_status"], "qualified")
        tiny_gate = evaluate_phase_exit_gates(
            tiny_report,
            baseline_report=base_report,
            advisory_audit=adv_ok,
        )
        self.assertFalse(tiny_gate["phase3_exit_passed"])
        self.assertFalse(tiny_gate["phase4_exit_passed"])
        self.assertTrue(any("insufficient_samples" in r for r in tiny_gate["phase3_blocking_reasons"]))
        self.assertTrue(any("insufficient_samples" in r for r in tiny_gate["phase4_blocking_reasons"]))

        # Negative checks: advisory false positive or cost regression blocks Phase 4
        bad_adv = evaluate_phase_exit_gates(
            cand_report,
            baseline_report=base_report,
            advisory_audit={"advisory_zero_false_positives": False},
        )
        self.assertFalse(bad_adv["phase4_exit_passed"])
        self.assertIn("advisory_false_positive_detected", bad_adv["phase4_blocking_reasons"])

        bad_cost = evaluate_phase_exit_gates(
            base_report,
            baseline_report=cand_report,
            advisory_audit=adv_ok,
        )
        self.assertFalse(bad_cost["phase4_exit_passed"])

        with tempfile.TemporaryDirectory() as tmp:
            t_p = Path(tmp)
            (t_p / "cand.json").write_text(json.dumps(cand_report), encoding="utf-8")
            (t_p / "base.json").write_text(json.dumps(base_report), encoding="utf-8")
            (t_p / "adv.json").write_text(json.dumps(adv_ok), encoding="utf-8")
            out_p = t_p / "gate.json"
            rc = p4_main(
                [
                    "evaluate-readiness",
                    "--telemetry",
                    str(t_p / "cand.json"),
                    "--baseline",
                    str(t_p / "base.json"),
                    "--advisory-audit",
                    str(t_p / "adv.json"),
                    "--output",
                    str(out_p),
                ]
            )
            self.assertEqual(rc, 0)
            self.assertTrue(json.loads(out_p.read_text(encoding="utf-8"))["phase4_exit_passed"])



class Tier2LivePartitionBridgeTests(unittest.TestCase):
    def test_live_tier2_extraction_and_frozen_oasis7_ci_partition_conservation(self) -> None:
        from ci_baseline import (
            extract_live_tier2_suites,
            read_tier2_dual_pool_flag,
            run_live_tier2_partition_bridge,
        )

        import tomllib as _tomllib
        repo_root = Path(__file__).resolve().parents[3]
        live_t2_active = bool(
            (_tomllib.loads((repo_root / "ci" / "policy.toml").read_text(encoding="utf-8")).get("feature_flags") or {}).get("enable_tier2_dual_pool") is True
        )
        self.assertEqual(read_tier2_dual_pool_flag(repo_root), live_t2_active)
        with tempfile.TemporaryDirectory(prefix="oasis7-ci-t2-pol-") as t2_tmp:
            self.assertFalse(read_tier2_dual_pool_flag(Path(t2_tmp)))

        suites = extract_live_tier2_suites(repo_root)
        self.assertGreaterEqual(len(suites), 10)
        self.assertTrue(any(s["timing_sensitive"] for s in suites))
        self.assertTrue(any(not s["timing_sensitive"] for s in suites))

        with tempfile.TemporaryDirectory(prefix="oasis7-ci-sub3c-test-cache-") as cache_tmp:
            c_root = Path(cache_tmp)
            dark_res = run_live_tier2_partition_bridge(
                repo_root,
                candidate_preview=False,
                cache_root=c_root,
            )
            dark_plan = dark_res["partition_plan"]
            self.assertTrue(dark_plan["valid"])
            self.assertEqual(dark_plan["active_cutover"], live_t2_active)
            self.assertTrue(dark_plan["conservation_verified"])
            self.assertTrue(dark_plan["disjointness_verified"])
            self.assertEqual(dark_plan["serial_timing_pool"]["cargo_test_args"], ["--test-threads=1"])
            self.assertGreaterEqual(dark_plan["serial_suite_count"], 1)
            self.assertEqual(
                dark_plan["serial_suite_count"] + dark_plan["parallel_suite_count"],
                dark_plan["discovered_suite_count"],
            )

            cand_res = run_live_tier2_partition_bridge(
                repo_root,
                candidate_preview=True,
                execution_mode="candidate-full",
                cache_root=c_root,
            )
            cand_plan = cand_res["partition_plan"]
            self.assertTrue(cand_plan["valid"])
            self.assertTrue(cand_plan["candidate_preview"])
            self.assertEqual(cand_plan["active_cutover"], live_t2_active)


if __name__ == "__main__":
    unittest.main()
