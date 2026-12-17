#!/usr/bin/env python3
"""Hermetic offline contract tests for native `oasis7-ci check-graph` architecture checks."""
from __future__ import annotations

import json
import os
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
        with tempfile.TemporaryDirectory(prefix="oasis7-ci-arch-build-home-") as empty_home:
            env = dict(os.environ, CARGO_HOME=empty_home)
            subprocess.run(
                [
                    "cargo",
                    "build",
                    "--locked",
                    "--offline",
                    "--manifest-path",
                    str(REPO_ROOT / "tools/oasis7-ci/Cargo.toml"),
                ],
                env=env,
                check=True,
            )
        cls.bin_path = REPO_ROOT / "tools/oasis7-ci/target/debug/oasis7-ci"

    def test_real_repo_feature_inventory_works_with_empty_cargo_home_and_covers_feature_policy(self) -> None:
        with tempfile.TemporaryDirectory(prefix="oasis7-ci-empty-home-") as empty_home:
            env = dict(os.environ, CARGO_HOME=empty_home)
            rust_out = subprocess.check_output(
                [str(self.bin_path), "check-graph", "--feature-inventory", "--repo-root", str(REPO_ROOT)],
                env=env,
                text=True,
            )
            rust_out_second = subprocess.check_output(
                [str(self.bin_path), "check-graph", "--feature-inventory", "--repo-root", str(REPO_ROOT)],
                env=env,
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

    def test_hermetic_workspace_architecture_rules_and_supplement_work_offline_with_empty_cargo_home(self) -> None:
        with tempfile.TemporaryDirectory(prefix="oasis7-ci-arch-hermetic-") as td:
            root = Path(td) / "ws"
            empty_home = Path(td) / "empty-cargo-home"
            empty_home.mkdir(parents=True)
            (root / "crates/core_pkg/src").mkdir(parents=True)
            (root / "crates/app_pkg/src").mkdir(parents=True)
            (root / "scripts").mkdir(parents=True)

            (root / "Cargo.toml").write_text(
                '[workspace]\nresolver = "2"\nmembers = ["crates/core_pkg", "crates/app_pkg"]\n',
                encoding="utf-8",
            )
            (root / "crates/core_pkg/Cargo.toml").write_text(
                '[package]\nname = "core_pkg"\nversion = "0.1.0"\nedition = "2024"\n',
                encoding="utf-8",
            )
            (root / "crates/core_pkg/src/lib.rs").write_text(
                "pub fn seed_ok() -> u32 { 7 }\n",
                encoding="utf-8",
            )
            (root / "crates/app_pkg/Cargo.toml").write_text(
                '[package]\nname = "app_pkg"\nversion = "0.1.0"\nedition = "2024"\n'
                '[dependencies]\ncore_pkg = { path = "../core_pkg" }\n',
                encoding="utf-8",
            )
            (root / "crates/app_pkg/src/lib.rs").write_text(
                "pub fn run() -> u32 { core_pkg::seed_ok() }\n",
                encoding="utf-8",
            )
            (root / "Cargo.lock").write_text(
                'version = 4\n\n[[package]]\nname = "app_pkg"\nversion = "0.1.0"\n'
                'dependencies = [\n "core_pkg",\n]\n\n[[package]]\nname = "core_pkg"\nversion = "0.1.0"\n',
                encoding="utf-8",
            )
            rules = {
                "revision": 1,
                "rules": [
                    {
                        "key": "core-never-depends-on-app",
                        "roots": ["core_pkg"],
                        "forbidden": ["app_pkg"],
                        "kinds": ["normal", "build", "dev"],
                        "declaration_kinds": ["normal", "build", "dev"],
                        "profiles": [
                            {"id": "core-host", "package": "core_pkg", "kind": "production", "default_features": True, "features": []}
                        ],
                    }
                ],
                "source_rules": [],
            }
            sup = {
                "schema_version": 1,
                "anchor_rules": [
                    {
                        "key": "core-seed-anchor",
                        "level": "error",
                        "anchors": [{"file": "crates/core_pkg/src/lib.rs", "substrings": ["pub fn seed_ok()"]}],
                    }
                ],
                "third_party_feature_floor_rules": [],
            }
            rules_file = root / str(rules_file)
            sup_file = root / str(sup_file)
            rules_file.write_text(json.dumps(rules), encoding="utf-8")
            sup_file.write_text(json.dumps(sup), encoding="utf-8")
            subprocess.run(["git", "init", "-q", str(root)], check=True)
            subprocess.run(["git", "-C", str(root), "add", "."], check=True)
            subprocess.run(
                ["git", "-C", str(root), "-c", "user.name=T", "-c", "user.email=t@e.invalid", "commit", "-qm", "init"],
                check=True,
            )

            env = dict(os.environ, CARGO_HOME=str(empty_home))
            ok_proc = subprocess.run(
                [
                    str(self.bin_path),
                    "check-graph",
                    "--repo-root",
                    str(root),
                    "--architecture-rules",
                    str(rules_file),
                    "--architecture-supplement",
                    str(sup_file),
                    "--json",
                ],
                cwd=root,
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(ok_proc.returncode, 0, ok_proc.stderr + ok_proc.stdout)
            ok_doc = json.loads(ok_proc.stdout)
            self.assertTrue(all(r["status"] == "pass" for r in ok_doc["results"]), ok_doc)

            # Introducing reverse edge core_pkg -> app_pkg must fail closed with violation even offline
            (root / "crates/core_pkg/Cargo.toml").write_text(
                '[package]\nname = "core_pkg"\nversion = "0.1.0"\nedition = "2024"\n'
                '[dev-dependencies]\napp_pkg = { path = "../app_pkg" }\n',
                encoding="utf-8",
            )
            (root / "Cargo.lock").write_text(
                'version = 4\n\n[[package]]\nname = "app_pkg"\nversion = "0.1.0"\n'
                'dependencies = [\n "core_pkg",\n]\n\n[[package]]\nname = "core_pkg"\nversion = "0.1.0"\n'
                'dependencies = [\n "app_pkg",\n]\n',
                encoding="utf-8",
            )
            bad_proc = subprocess.run(
                [
                    str(self.bin_path),
                    "check-graph",
                    "--repo-root",
                    str(root),
                    "--architecture-rules",
                    str(rules_file),
                    "--architecture-supplement",
                    str(sup_file),
                    "--graphs-only",
                    "--json",
                ],
                cwd=root,
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(bad_proc.returncode, 0)
            bad_doc = json.loads(bad_proc.stdout)
            self.assertTrue(any(r.get("status") == "violation" for r in bad_doc["results"]), bad_doc)

    def test_supplement_policy_cli_emits_canonical_json(self) -> None:
        emitted = subprocess.check_output(
            [sys.executable, "-I", str(REPO_ROOT / "scripts/governance/ci_architecture/supplement_policy.py")],
            text=True,
        )
        self.assertEqual(emitted, dump_architecture_supplement_json())


if __name__ == "__main__":
    unittest.main()
