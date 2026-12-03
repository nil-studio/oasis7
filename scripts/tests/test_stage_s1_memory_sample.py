import importlib.util
from pathlib import Path
import unittest
from unittest.mock import patch
import contextlib
import io
import json
import os
import sys

SPEC = importlib.util.spec_from_file_location(
    "memory_sample", Path(__file__).resolve().parents[1] / "stage_s1_memory_sample.py")
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class MemorySampleTests(unittest.TestCase):
    @unittest.skipUnless(sys.platform == "linux", "requires Linux procfs")
    def test_live_linux_process(self):
        first = MODULE.sample(os.getpid())
        second = MODULE.sample(os.getpid())
        self.assertEqual(first["start_time_ticks"], second["start_time_ticks"])
        self.assertGreater(first["rss_bytes"], 0)
        self.assertGreater(first["status_rss_bytes"], 0)
        self.assertGreater(first["lifetime_hwm_bytes"], 0)
        self.assertLessEqual(first["monotonic_end_ns"], second["monotonic_start_ns"])

    def test_stream_records_intervals(self):
        output = io.StringIO()
        observations = [{"start_time_ticks": 7, "monotonic_start_ns": stamp}
                        for stamp in (100, 250)]
        with patch("sys.argv", ["sample", "--pid", "12", "--samples", "2"]), \
                patch.object(MODULE, "sample", side_effect=observations), \
                patch.object(MODULE.time, "sleep") as sleep, \
                contextlib.redirect_stdout(output):
            MODULE.main()
        rows = [json.loads(line) for line in output.getvalue().splitlines()]
        self.assertEqual([row["actual_interval_ns"] for row in rows], [None, 150])
        self.assertEqual([row["sample_index"] for row in rows], [0, 1])
        sleep.assert_called_once_with(0.1)

    def test_reused_pid_stops_without_emitting_replacement(self):
        output = io.StringIO()
        observations = [{"start_time_ticks": start, "monotonic_start_ns": 100}
                        for start in (7, 8)]
        with patch("sys.argv", ["sample", "--pid", "12", "--samples", "2"]), \
                patch.object(MODULE, "sample", side_effect=observations), \
                patch.object(MODULE.time, "sleep"), \
                contextlib.redirect_stdout(output), contextlib.redirect_stderr(io.StringIO()):
            with self.assertRaises(SystemExit) as failure:
                MODULE.main()
        self.assertEqual(failure.exception.code, 1)
        self.assertEqual(len(output.getvalue().splitlines()), 1)

    def test_page_conversion_and_distinct_lifetime_peak(self):
        result = MODULE.parse_memory("100 4 0 0 0 0 0", "VmRSS: 16 kB\nVmHWM: 24 kB", 4096)
        self.assertEqual(result, {"rss_bytes": 16384, "status_rss_bytes": 16384,
                                  "lifetime_hwm_bytes": 24576})

    def test_bad_observations_fail_instead_of_skipping(self):
        cases = [
            ("1 2", "VmRSS: 1 kB\nVmHWM: 2 kB", 4096),
            ("1 2 0 0 0 0 0", "VmRSS: 1 kB", 4096),
            ("1 2 0 0 0 0 0", "VmRSS: 1 MB\nVmHWM: 2 kB", 4096),
            ("1 2 0 0 0 0 0", "VmRSS: 1 kB\nVmHWM: 2 kB", 0),
            ("1 18446744073709551615 0 0 0 0 0", "VmRSS: 1 kB\nVmHWM: 2 kB", 4096),
            ("1 -2 0 0 0 0 0", "VmRSS: 1 kB\nVmHWM: 2 kB", 4096),
            ("1 2 0 0 0 0 0", "VmRSS: 1 kB\nVmRSS: 1 kB\nVmHWM: 2 kB", 4096),
        ]
        for arguments in cases:
            with self.subTest(arguments=arguments), self.assertRaises(ValueError):
                MODULE.parse_memory(*arguments)

    def test_process_name_with_parentheses_and_spaces(self):
        self.assertEqual(MODULE.identity("123 (a ) b) S " + "0 " * 18 + "987 0"), 987)


if __name__ == "__main__":
    unittest.main()
