import json
import subprocess
import tempfile
import unittest
from pathlib import Path

import sys
sys.path.insert(0, str(Path(__file__).resolve().parent))
from supplement_policy import dump_architecture_supplement_json

REPO_ROOT = Path(__file__).resolve().parents[3]
RULES_PATH = REPO_ROOT / "scripts/cargo-dev-architecture.json"


class NativeArchitectureParityTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        subprocess.run(
            ["cargo", "build", "--locked", "--offline", "--manifest-path", str(REPO_ROOT / "tools/oasis7-ci/Cargo.toml")],
            check=True,
        )
        cls.bin_path = REPO_ROOT / "tools/oasis7-ci/target/debug/oasis7-ci"

    def test_real_repo_feature_inventory_matches_legacy_python_inspector(self) -> None:
        rust_out = subprocess.check_output(
            [str(self.bin_path), "check-graph", "--feature-inventory", "--repo-root", str(REPO_ROOT)],
            text=True,
        )
        py_out = subprocess.check_output(
            ["python3", str(REPO_ROOT / "scripts/cargo-dev-architecture.py"), "--feature-inventory"],
            cwd=REPO_ROOT,
            text=True,
        )
        self.assertEqual(json.loads(rust_out), json.loads(py_out))

    def test_real_repo_supplement_and_targeted_profile_graphs_pass(self) -> None:
        with tempfile.TemporaryDirectory(prefix="oasis7-ci-arch-sup-") as td:
            sup_path = Path(td) / "supplement.json"
            sup_path.write_text(dump_architecture_supplement_json(), encoding="utf-8")
            proc = subprocess.run(
                [
                    str(self.bin_path),
                    "check-graph",
                    "--repo-root",
                    str(REPO_ROOT),
                    "--architecture-rules",
                    str(RULES_PATH),
                    "--architecture-supplement",
                    str(sup_path),
                    "--graphs-only",
                    "--profile",
                    "consensus-host",
                    "--json",
                ],
                capture_output=True,
                text=True,
                check=False,
            )
        doc = json.loads(proc.stdout)
        by_rule = {}
        for item in doc["results"]:
            by_rule.setdefault(item.get("rule"), []).append(item)

        for key in (
            "node-network-policy-facts",
            "trusted-runtime-envelope-seed",
            "l0-third-party-feature-unification-floor",
        ):
            self.assertIn(key, by_rule, f"missing rule {key} in output")
            for entry in by_rule[key]:
                self.assertEqual(entry["status"], "pass", entry)

        violations = [r for r in doc["results"] if r.get("status") in ("violation", "inspection_error")]
        self.assertEqual(violations, [])


    def test_supplement_policy_cli_emits_canonical_json(self) -> None:
        emitted = subprocess.check_output(
            [sys.executable, "-I", str(REPO_ROOT / "scripts/governance/ci_architecture/supplement_policy.py")],
            text=True,
        )
        self.assertEqual(emitted, dump_architecture_supplement_json())


if __name__ == "__main__":
    unittest.main()
