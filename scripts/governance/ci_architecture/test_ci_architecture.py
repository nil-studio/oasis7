#!/usr/bin/env python3
"""Integration and contract tests for native `oasis7-ci check-graph` architecture checks."""
from __future__ import annotations

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from supplement_policy import dump_architecture_supplement_json  # noqa: E402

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

    def test_real_repo_feature_inventory_is_deterministic_and_covers_feature_policy(self) -> None:
        rust_out = subprocess.check_output(
            [str(self.bin_path), "check-graph", "--feature-inventory", "--repo-root", str(REPO_ROOT)],
            text=True,
        )
        rust_out_second = subprocess.check_output(
            [str(self.bin_path), "check-graph", "--feature-inventory", "--repo-root", str(REPO_ROOT)],
            text=True,
        )
        self.assertEqual(rust_out, rust_out_second)
        inv = json.loads(rust_out)
        rules_doc = json.loads(RULES_PATH.read_text(encoding="utf-8"))
        self.assertEqual(inv.get("revision"), rules_doc["feature_policy"]["revision"])
        facts = inv.get("facts")
        self.assertIsInstance(facts, list)
        self.assertGreater(len(facts), 50)
        fact_set = {tuple(item) for item in facts}
        active_policy_facts = {
            tuple(entry["fact"])
            for entry in rules_doc["feature_policy"]["entries"]
            if entry.get("state") == "active"
        }
        self.assertTrue(active_policy_facts.issubset(fact_set))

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
        by_rule: dict[str | None, list[dict]] = {}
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
