#!/usr/bin/env python3
"""Minimal fixture regressions for scripts/oasis7-node-wasm-metrics-monitor.sh."""

from __future__ import annotations

import json
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/oasis7-node-wasm-metrics-monitor.sh"


def make_status(
    *,
    observed_at_unix_ms: int | None,
    observed_since_unix_ms: int = 1_700_000_000_000,
    metrics_available: bool = True,
    executor_available: bool | None = None,
    router_available: bool | None = None,
    calls_total: int = 0,
    entrypoint_call_ms_total: int = 0,
    compile_ms_total: int = 0,
    call_buckets: dict[str, int] | None = None,
    match_calls_total: int = 0,
    match_ms_total: int = 0,
    match_buckets: dict[str, int] | None = None,
    module_hotspots: list[dict] | None = None,
) -> dict:
    exec_avail = metrics_available if executor_available is None else executor_available
    rtr_avail = metrics_available if router_available is None else router_available
    executor = {
        "metrics_available": exec_avail,
        "observed_since_unix_ms": observed_since_unix_ms,
        "calls_total": calls_total,
        "memory_cache_hits": calls_total,
        "disk_cache_hits": 0,
        "compile_misses": 0,
        "compile_ms_total": compile_ms_total,
        "deserialize_ms_total": 0,
        "instantiate_ms_total": 0,
        "entrypoint_call_ms_total": entrypoint_call_ms_total,
        "decode_ms_total": 0,
        "failure_by_code": {},
        "call_wall_ms_buckets": call_buckets or {},
    }
    if module_hotspots is not None:
        executor["module_hotspots"] = module_hotspots
    router = {
        "metrics_available": rtr_avail,
        "observed_since_unix_ms": observed_since_unix_ms,
        "prepare_calls_total": 0,
        "prepare_ms_total": 0,
        "match_calls_total": match_calls_total,
        "match_ms_total": match_ms_total,
        "parse_fallbacks": 0,
        "prepared_hits": match_calls_total,
        "regex_compile_ms_total": 0,
        "prepare_ms_buckets": {},
        "match_ms_buckets": match_buckets or {},
    }
    payload = {
        "node_id": "node-test-1",
        "world_id": "world-test-1",
        "role": "validator",
        "running": True,
        "wasm": {
            "metrics_available": metrics_available,
            "observed_since_unix_ms": observed_since_unix_ms,
            "degraded_reason": None if metrics_available else "lock_poisoned",
            "build": {"total_build_wall_ms": 120, "wasm_size_bytes": 4096},
            "executor": executor,
            "router": router,
        },
    }
    if observed_at_unix_ms is not None:
        payload["observed_at_unix_ms"] = observed_at_unix_ms
    return payload


class WasmMetricsMonitorTests(unittest.TestCase):
    def run_monitor(self, *args: str, out_dir: Path) -> tuple[subprocess.CompletedProcess, dict | None, str | None]:
        summary_json = out_dir / "latest_summary.json"
        summary_md = out_dir / "latest_summary.md"
        proc = subprocess.run(
            ["bash", str(SCRIPT), "--out-dir", str(out_dir), *args],
            cwd=ROOT,
            text=True,
            capture_output=True,
        )
        data = json.loads(summary_json.read_text(encoding="utf-8")) if summary_json.is_file() else None
        md = summary_md.read_text(encoding="utf-8") if summary_md.is_file() else None
        return proc, data, md

    def test_reset_window_shrinks_and_computes_checked_delta(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            sample_dir = tmp_path / "samples"
            sample_dir.mkdir()
            (sample_dir / "01.json").write_text(
                json.dumps(
                    make_status(
                        observed_at_unix_ms=1000,
                        observed_since_unix_ms=500,
                        calls_total=100,
                        entrypoint_call_ms_total=900,
                        call_buckets={"le_5_ms": 100},
                    )
                ),
                encoding="utf-8",
            )
            # Counter reset + new observed_since_unix_ms starts a fresh window.
            (sample_dir / "02.json").write_text(
                json.dumps(
                    make_status(
                        observed_at_unix_ms=2000,
                        observed_since_unix_ms=1900,
                        calls_total=10,
                        entrypoint_call_ms_total=40,
                        compile_ms_total=5,
                        call_buckets={"le_5_ms": 10},
                        match_calls_total=2,
                        match_ms_total=4,
                        match_buckets={"le_5_ms": 2},
                    )
                ),
                encoding="utf-8",
            )
            (sample_dir / "03.json").write_text(
                json.dumps(
                    make_status(
                        observed_at_unix_ms=5000,
                        observed_since_unix_ms=1900,
                        calls_total=25,
                        entrypoint_call_ms_total=190,
                        compile_ms_total=25,
                        call_buckets={"le_5_ms": 20, "le_20_ms": 5},
                        match_calls_total=12,
                        match_ms_total=34,
                        match_buckets={"le_5_ms": 12},
                    )
                ),
                encoding="utf-8",
            )

            proc, data, md = self.run_monitor("--status-sample-dir", str(sample_dir), out_dir=tmp_path / "out")
            self.assertEqual(proc.returncode, 0, proc.stderr)
            assert data is not None and md is not None
            window = data["window"]
            self.assertTrue(window["available"])
            self.assertTrue(window["window_reset_detected"])
            self.assertEqual(window["sample_count"], 3)
            self.assertEqual(window["window_sample_count"], 2)
            self.assertEqual(window["window_ms"], 3000)
            self.assertEqual(len(window["reset_events"]), 1)
            self.assertIn("wasm.observed_since_unix_ms_changed:500->1900", window["reset_events"][0]["reasons"])
            self.assertEqual(window["executor"]["calls_total_delta"], 15)
            self.assertEqual(window["executor"]["entrypoint_call_ms_total_delta"], 150)
            self.assertEqual(window["executor"]["compile_ms_total_delta"], 20)
            self.assertEqual(window["router"]["match_calls_total_delta"], 10)
            self.assertEqual(window["top_hotspot"], "executor.entrypoint_call_ms_total")
            self.assertIn("window_reset_detected: `True`", md)

    def test_exclusive_bucket_percentiles_and_no_traffic_null(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            # Case A: nearest-rank percentile bounds including open-ended gt_*_ms bucket.
            sample_dir = tmp_path / "buckets"
            sample_dir.mkdir()
            (sample_dir / "01.json").write_text(
                json.dumps(
                    make_status(
                        observed_at_unix_ms=1000,
                        calls_total=10,
                        call_buckets={"le_1_ms": 5, "le_5_ms": 3, "le_20_ms": 2, "gt_20_ms": 0},
                        match_calls_total=4,
                        match_buckets={"le_1_ms": 4},
                    )
                ),
                encoding="utf-8",
            )
            # Delta counts: le_1_ms=5, le_5_ms=4, le_20_ms=0, gt_20_ms=1 (total=10).
            # Nearest-rank: p50 target=5 -> le_1_ms (0..1ms); p95 target=10 -> gt_20_ms (>20ms).
            (sample_dir / "02.json").write_text(
                json.dumps(
                    make_status(
                        observed_at_unix_ms=2000,
                        calls_total=20,
                        call_buckets={"le_1_ms": 10, "le_5_ms": 7, "le_20_ms": 2, "gt_20_ms": 1},
                        match_calls_total=4,
                        match_buckets={"le_1_ms": 4},
                    )
                ),
                encoding="utf-8",
            )

            proc, data, md = self.run_monitor("--status-sample-dir", str(sample_dir), out_dir=tmp_path / "out_a")
            self.assertEqual(proc.returncode, 0, proc.stderr)
            assert data is not None and md is not None
            exec_win = data["window"]["executor"]
            self.assertEqual(exec_win["p50_call_ms"]["bucket_label"], "le_1_ms")
            self.assertEqual(exec_win["p50_call_ms"]["lower_bound_ms"], 0)
            self.assertEqual(exec_win["p50_call_ms"]["upper_bound_ms"], 1)
            self.assertEqual(exec_win["p50_call_ms"]["samples"], 10)
            self.assertEqual(exec_win["p95_call_ms"]["bucket_label"], "gt_20_ms")
            self.assertEqual(exec_win["p95_call_ms"]["lower_bound_ms"], 20)
            self.assertIsNone(exec_win["p95_call_ms"]["upper_bound_ms"])
            self.assertIn("executor.p95_call_ms: `>20ms`", md)
            # Zero-traffic router delta must yield None instead of fabricated percentiles.
            rtr_win = data["window"]["router"]
            self.assertIsNone(rtr_win["p50_match_ms"])
            self.assertIsNone(rtr_win["p95_match_ms"])

    def test_single_sample_disables_window_delta(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            sample = tmp_path / "single.json"
            sample.write_text(
                json.dumps(make_status(observed_at_unix_ms=1000, calls_total=7)),
                encoding="utf-8",
            )
            proc, data, _ = self.run_monitor("--status-json-path", str(sample), out_dir=tmp_path / "out")
            self.assertEqual(proc.returncode, 0, proc.stderr)
            assert data is not None
            window = data["window"]
            self.assertFalse(window["available"])
            self.assertEqual(window["window_sample_count"], 1)
            self.assertNotIn("executor", window)
            self.assertTrue(any("at least two" in note for note in window["notes"]))

    def test_unavailable_metrics_disables_window(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            sample_dir = tmp_path / "unavail"
            sample_dir.mkdir()
            (sample_dir / "01.json").write_text(
                json.dumps(make_status(observed_at_unix_ms=1000, metrics_available=True, calls_total=5)),
                encoding="utf-8",
            )
            (sample_dir / "02.json").write_text(
                json.dumps(make_status(observed_at_unix_ms=2000, metrics_available=False, calls_total=5)),
                encoding="utf-8",
            )
            proc, data, _ = self.run_monitor("--status-sample-dir", str(sample_dir), out_dir=tmp_path / "out")
            self.assertEqual(proc.returncode, 0, proc.stderr)
            assert data is not None
            window = data["window"]
            self.assertFalse(window["available"])
            self.assertTrue(any("latest sample does not expose available" in note for note in window["notes"]))

    def test_module_hotspots_latest_cumulative_top_n(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            sample_dir = tmp_path / "hotspots"
            sample_dir.mkdir()
            (sample_dir / "01.json").write_text(
                json.dumps(make_status(observed_at_unix_ms=1000, calls_total=1)),
                encoding="utf-8",
            )
            hotspots = [
                {"module_id": f"mod.{i:02d}", "calls_total": i + 1, "wall_ms_total": (i + 1) * 10, "failure_count": 0, "share_ppm": 1000}
                for i in range(12)
            ]
            (sample_dir / "02.json").write_text(
                json.dumps(make_status(observed_at_unix_ms=2000, calls_total=5, module_hotspots=hotspots)),
                encoding="utf-8",
            )
            proc, data, _ = self.run_monitor("--status-sample-dir", str(sample_dir), out_dir=tmp_path / "out")
            self.assertEqual(proc.returncode, 0, proc.stderr)
            assert data is not None
            window = data["window"]
            self.assertEqual(window["module_hotspot_source"], "reported")
            self.assertEqual(len(window["latest_module_hotspots"]), 10)
            self.assertEqual(window["top_module_hotspot"], "mod.11")
            self.assertTrue(any("latest cumulative bounded top-N" in note for note in window["notes"]))

    def test_rejects_invalid_cli_and_missing_observed_at(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            sample_dir = tmp_path / "bad"
            sample_dir.mkdir()
            sample_file = tmp_path / "one.json"
            sample_file.write_text(json.dumps(make_status(observed_at_unix_ms=1000)), encoding="utf-8")

            proc, _, _ = self.run_monitor(
                "--status-json-path", str(sample_file),
                "--status-sample-dir", str(sample_dir),
                out_dir=tmp_path / "out1",
            )
            self.assertEqual(proc.returncode, 2)

            proc, _, _ = self.run_monitor(
                "--status-sample-dir", str(sample_dir),
                "--sample-limit", "abc",
                out_dir=tmp_path / "out2",
            )
            self.assertEqual(proc.returncode, 2)

            # Empty directory must fail.
            proc, _, _ = self.run_monitor("--status-sample-dir", str(sample_dir), out_dir=tmp_path / "out3")
            self.assertNotEqual(proc.returncode, 0)

            # Sample missing observed_at_unix_ms must fail.
            (sample_dir / "missing.json").write_text(
                json.dumps(make_status(observed_at_unix_ms=None)),
                encoding="utf-8",
            )
            proc, _, _ = self.run_monitor("--status-sample-dir", str(sample_dir), out_dir=tmp_path / "out4")
            self.assertNotEqual(proc.returncode, 0)
            self.assertIn("missing observed_at_unix_ms", proc.stderr)


if __name__ == "__main__":
    unittest.main()
