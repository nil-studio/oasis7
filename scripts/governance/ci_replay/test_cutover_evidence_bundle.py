#!/usr/bin/env python3
"""Unit and live-repository tests for `cutover_evidence_bundle.py` and pure-source fallback isolation."""

from __future__ import annotations

import json
from pathlib import Path
import shutil
import sys
import tempfile
import unittest

_THIS_FILE = Path(__file__).resolve()
_GOV_DIR = _THIS_FILE.parents[1]
_SCRIPTS_DIR = _THIS_FILE.parents[2]
for _sys_entry in (str(_GOV_DIR), str(_SCRIPTS_DIR)):
    if _sys_entry not in sys.path:
        sys.path.insert(0, _sys_entry)

from ci_baseline.tier2_live_bridge import _resolve_tier2_oasis7_ci_binary  # noqa: E402
from ci_replay.cutover_evidence_bundle import (  # noqa: E402
    build_phase3_cutover_evidence_bundle,
    evaluate_flag2_planner_readiness,
    evaluate_flag3_dedup_fail_closed,
    main as evidence_cli_main,
)
from ci_replay.live_shadow_plan import _resolve_frozen_binary, _rust_test_policy_signature, build_live_plan_request_toml  # noqa: E402


REPO_ROOT = _THIS_FILE.parents[3]


class CutoverEvidenceBundleTests(unittest.TestCase):
    def test_pure_source_fallback_ignores_local_target_compiled_artifacts(self) -> None:
        with tempfile.TemporaryDirectory(prefix="oasis7-ci-fallback-elf-") as tmp_str:
            tmp = Path(tmp_str)
            fake_repo = tmp / "fake_repo"
            (fake_repo / "tools").mkdir(parents=True)
            src_tool = REPO_ROOT / "tools" / "oasis7-ci"
            dst_tool = fake_repo / "tools" / "oasis7-ci"
            dst_tool.mkdir(parents=True)
            for item_name in ("Cargo.toml", "Cargo.lock", "src"):
                s = src_tool / item_name
                d = dst_tool / item_name
                if s.is_dir():
                    shutil.copytree(s, d)
                else:
                    shutil.copy2(s, d)

            # Inject synthetic ELF binary under target/debug/ without third_party/oasis7-ci present
            fake_target_bin = dst_tool / "target" / "debug" / "synthetic-elf"
            fake_target_bin.parent.mkdir(parents=True, exist_ok=True)
            fake_target_bin.write_bytes(b"\x7fELF\x02\x01\x01\x00" + b"\x00" * 64)

            c_plan = tmp / "cache_plan"
            c_tier2 = tmp / "cache_tier2"
            bin_plan = _resolve_frozen_binary(fake_repo, cache_root=c_plan, prebuilt_bin_dir=None)
            self.assertTrue(bin_plan.is_file(), f"expected resolved plan binary at {bin_plan}")

            bin_tier2 = _resolve_tier2_oasis7_ci_binary(fake_repo, cache_root=c_tier2, prebuilt_bin_dir=None)
            self.assertTrue(bin_tier2.is_file(), f"expected resolved tier2 binary at {bin_tier2}")

    def test_rust_test_policy_signature_detects_new_test_and_ignores_plain_body_edits(self) -> None:
        sig1, cfg1 = _rust_test_policy_signature("pub fn compute(x: u32) -> u32 { x + 1 }\n")
        sig2, cfg2 = _rust_test_policy_signature("pub fn compute(x: u32) -> u32 { x + 2 }\n")
        self.assertEqual(sig1, sig2)
        self.assertFalse(cfg1)
        self.assertFalse(cfg2)

        sig3, _ = _rust_test_policy_signature("#[test]\nfn added_case() { assert!(true); }\n")
        self.assertNotEqual(sig1, sig3)

    def test_flag2_and_flag3_negative_fail_closed_predicates(self) -> None:
        good_curated = {
            "complete_sample_count": 7,
            "dark_default_audit": {"gate_passed": True, "incomplete_coverage_samples": 0},
            "candidate_preview_audit": {"gate_passed": True, "incomplete_coverage_samples": 0},
        }
        # Rolling sample with coverage regression or false rejection MUST fail Flag 2 readiness
        bad_rolling = {
            "all_samples_planned": True,
            "incomplete_coverage_count": 0,
            "evaluated_count": 4,
            "obligation_audit": {
                "gate_passed": False,
                "failed_samples": 1,
                "incomplete_coverage_samples": 0,
                "coverage_regressions": 1,
                "lane_placement_regressions": 0,
                "unproven_dedup_regressions": 0,
                "false_rejections": 0,
            },
        }
        curated_ok, flag2_ok = evaluate_flag2_planner_readiness(
            parity_passed=True,
            curated_r4=good_curated,
            rolling_shadow=bad_rolling,
        )
        self.assertTrue(curated_ok)
        self.assertFalse(flag2_ok)

        # Missing actual dedup fields (`deduped_count`, `dedup_receipts`, `compile_checks`) MUST fail closed
        missing_fields_resp = {
            "returncode": 0,
            "normalized": {"status": "ok"},
            "raw_rust_plan": {
                "status": "ok",
                "rejected": False,
                "rollout_flags": {"enable_evidence_compile_dedup": True},
            },
        }
        ok_missing, info_missing = evaluate_flag3_dedup_fail_closed(missing_fields_resp)
        self.assertFalse(ok_missing)
        self.assertEqual(info_missing["reason"], "missing_dedup_output_fields")

        # Non-zero speculative deduped_count without evidence MUST fail closed
        speculative_resp = {
            "returncode": 0,
            "normalized": {"status": "ok"},
            "raw_rust_plan": {
                "status": "ok",
                "rejected": False,
                "rollout_flags": {"enable_evidence_compile_dedup": True},
                "compile_checks": [{"check_id": "c1"}],
                "retained_compile_check_count": 1,
                "deduped_count": 1,
                "dedup_receipts": [{"satisfied_check_id": "c2"}],
            },
        }
        ok_spec, _ = evaluate_flag3_dedup_fail_closed(speculative_resp)
        self.assertFalse(ok_spec)

    def test_live_phase3_cutover_evidence_bundle_and_cli(self) -> None:
        with tempfile.TemporaryDirectory(prefix="oasis7-ci-ev-bundle-test-") as tmp_str:
            tmp = Path(tmp_str)
            bin_path = _resolve_frozen_binary(REPO_ROOT, cache_root=tmp / "bin_cache")
            bundle = build_phase3_cutover_evidence_bundle(
                REPO_ROOT,
                policy_ref="HEAD",
                rolling_count=4,
                binary_path=bin_path,
                cache_root=tmp / "cache",
            )
            self.assertTrue(bundle["all_lanes_pre_cutover_ready"], json.dumps(bundle, indent=2))
            self.assertTrue(bundle["r1_zero_business_dependency_passed"])

            s3a = bundle["sub3a_reconcile"]
            self.assertTrue(s3a["ready"])
            self.assertEqual(s3a["candidate_member_count"], 60)
            self.assertEqual(s3a["candidate_migrated_member_count"], 60)

            s3b = bundle["sub3b_planner_cache_dedup"]
            self.assertTrue(s3b["flag1_inline_container_cache"]["ready"])
            self.assertTrue(s3b["flag2_rust_planner"]["ready"])
            self.assertTrue(s3b["flag2_rust_planner"]["rolling_gate_passed"])
            self.assertEqual(s3b["flag2_rust_planner"]["rolling_coverage_regressions"], 0)
            self.assertEqual(s3b["flag2_rust_planner"]["rolling_false_rejections"], 0)
            self.assertEqual(s3b["flag2_rust_planner"]["rolling_evaluated_count"], 4)
            self.assertEqual(s3b["flag2_rust_planner"]["rolling_incomplete_coverage_count"], 0)

            f3 = s3b["flag3_evidence_compile_dedup"]
            self.assertTrue(f3["ready"])
            self.assertTrue(f3["fail_closed_without_evidence_verified"])
            self.assertGreaterEqual(f3["compile_check_count"], 1)
            self.assertEqual(f3["deduped_count"], 0)
            self.assertEqual(f3["dedup_receipt_count"], 0)

            s3c = bundle["sub3c_tier2_dual_pool"]
            self.assertTrue(s3c["ready"])
            self.assertEqual(s3c["serial_thread_args"], ["--test-threads=1"])
            self.assertEqual(
                s3c["serial_suite_count"] + s3c["parallel_suite_count"],
                s3c["discovered_suite_count"],
            )

            out_json = tmp / "evidence.json"
            rc = evidence_cli_main(
                [
                    "--repo-root",
                    str(REPO_ROOT),
                    "--rolling-count",
                    "2",
                    "--binary-path",
                    str(bin_path),
                    "--output",
                    str(out_json),
                ]
            )
            self.assertEqual(rc, 0)
            parsed = json.loads(out_json.read_text(encoding="utf-8"))
            self.assertTrue(parsed["all_lanes_pre_cutover_ready"])


if __name__ == "__main__":
    unittest.main()
