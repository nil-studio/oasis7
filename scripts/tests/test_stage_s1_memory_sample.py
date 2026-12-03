import importlib.util
from pathlib import Path
import unittest

SPEC = importlib.util.spec_from_file_location(
    "memory_sample", Path(__file__).resolve().parents[1] / "stage_s1_memory_sample.py")
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class MemorySampleTests(unittest.TestCase):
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
