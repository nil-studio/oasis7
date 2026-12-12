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
    main as evidence_cli_main,
)
from ci_replay.live_shadow_plan import _resolve_frozen_binary  # noqa: E402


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

    def test_live_phase3_cutover_evidence_bundle_and_cli(self) -> None:
        with tempfile.TemporaryDirectory(prefix="oasis7-ci-ev-bundle-test-") as tmp_str:
            tmp = Path(tmp_str)
            bundle = build_phase3_cutover_evidence_bundle(
                REPO_ROOT,
                policy_ref="HEAD",
                rolling_count=4,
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
            self.assertEqual(s3b["flag2_rust_planner"]["rolling_evaluated_count"], 4)
            self.assertEqual(s3b["flag2_rust_planner"]["rolling_incomplete_coverage_count"], 0)
            self.assertTrue(s3b["flag3_evidence_compile_dedup"]["ready"])
            self.assertTrue(s3b["flag3_evidence_compile_dedup"]["fail_closed_without_evidence_verified"])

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
                    "--output",
                    str(out_json),
                ]
            )
            self.assertEqual(rc, 0)
            parsed = json.loads(out_json.read_text(encoding="utf-8"))
            self.assertTrue(parsed["all_lanes_pre_cutover_ready"])


if __name__ == "__main__":
    unittest.main()
