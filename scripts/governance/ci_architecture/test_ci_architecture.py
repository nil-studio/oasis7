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


def viewer_backend_path(packages, blocked):
    """Check the union of target and optional edges without fetching crates.

    Cargo resolves aliases and inherited dependencies in --no-deps metadata.
    A workspace member can enable any feature on a shared intermediate.
    Only the root's tests introduce dev edges into the Viewer build.
    """
    root = "oasis7_viewer_runtime"
    members = {p["name"]: p["dependencies"] for p in packages}
    if root not in members:
        raise ValueError("missing Viewer runtime in Cargo metadata")
    pending = [(root,)]
    seen = set()
    while pending:
        path = pending.pop()
        name = path[-1]
        if name in blocked:
            return path
        if name in seen:
            continue
        seen.add(name)
        for dep in members.get(name, ()):
            if name == root or dep["kind"] != "dev":
                pending.append((*path, dep["name"]))
    return None


class ViewerRuntimeBoundaryTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        rules = json.loads(RULES_PATH.read_text(encoding="utf-8"))["rules"]
        rule = next(r for r in rules if r["key"] == "viewer-runtime-umbrella-retirement")
        cls.blocked = {dep["name"] for dep in rule["forbidden"]}

    def test_all_workspace_feature_and_target_edges(self):
        with tempfile.TemporaryDirectory() as home:
            metadata = subprocess.check_output(
                ["cargo", "metadata", "--format-version", "1", "--no-deps",
                 "--all-features", "--locked", "--offline"],
                cwd=REPO_ROOT, env=dict(os.environ, CARGO_HOME=home), text=True,
            )
        path = viewer_backend_path(json.loads(metadata)["packages"], self.blocked)
        if path:
            self.fail("forbidden Viewer dependency via " + " -> ".join(path))

    def test_transitive_backend_edges_fail_even_off_host_or_optional(self):
        root, middle = "oasis7_viewer_runtime", "viewer_adapter"
        for backend, kind, target, optional in [
            ("oasis7_chain_runtime", None, None, True),
            ("oasis7_game_client", None, 'cfg(windows)', True),
            ("tungstenite", None, None, False),
            ("oasis7_runtime_host", "build", "cfg(windows)", False),
            ("oasis7_runtime_host", None, "cfg(target_arch = \"wasm32\")", True),
        ]:
            with self.subTest(backend=backend, kind=kind, target=target):
                edge = dict(name=backend, rename="alias", kind=kind, target=target, optional=optional)
                packages = [
                    dict(name=root, dependencies=[dict(name=middle, kind=None)]),
                    dict(name=middle, dependencies=[edge]),
                ]
                self.assertEqual(viewer_backend_path(packages, self.blocked), (root, middle, backend))
                edge["kind"] = "dev"
                self.assertIsNone(viewer_backend_path(packages, self.blocked))
                packages[0]["dependencies"].append(edge)
                self.assertEqual(viewer_backend_path(packages, self.blocked), (root, backend))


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
            (root / "docs").mkdir(parents=True)
            (root / "scripts").mkdir(parents=True)

            (root / "Cargo.toml").write_text(
                '[workspace]\nresolver = "2"\nmembers = ["crates/core_pkg", "crates/app_pkg"]\n',
                encoding="utf-8",
            )
            (root / "crates/core_pkg/Cargo.toml").write_text(
                '[package]\nname = "core_pkg"\nversion = "0.1.0"\nedition = "2021"\n\n[features]\ndefault = []\n',
                encoding="utf-8",
            )
            (root / "crates/core_pkg/src/lib.rs").write_text(
                "pub const SEED_ANCHOR: u32 = 7;\npub fn compute_fact() -> u32 { 42 }\n",
                encoding="utf-8",
            )
            (root / "crates/app_pkg/Cargo.toml").write_text(
                '[package]\nname = "app_pkg"\nversion = "0.1.0"\nedition = "2021"\n'
                '[dependencies]\ncore_pkg = { path = "../core_pkg" }\n',
                encoding="utf-8",
            )
            (root / "crates/app_pkg/src/lib.rs").write_text(
                "pub fn run() -> u32 { core_pkg::compute_fact() }\n",
                encoding="utf-8",
            )
            (root / "docs/arch.md").write_text(
                "# Architecture Rules\n\n## Core Boundary\nCore never depends on App.\n",
                encoding="utf-8",
            )
            env = dict(os.environ, CARGO_HOME=str(empty_home))
            subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=root, env=env, check=True)

            rules = {
                "revision": 1,
                "rules": [
                    {
                        "key": "core-never-depends-on-app",
                        "upstream": "docs/arch.md#core-boundary",
                        "roots": [{"name": "core_pkg", "source": None}],
                        "forbidden": [{"name": "app_pkg", "source": None}],
                        "allows": ["pure core domain"],
                        "exceptions": [],
                        "declaration_kinds": ["normal", "build", "dev"],
                        "kinds": ["normal", "build"],
                        "empty_default": True,
                        "forbidden_feature_tokens": ["banned_feat"],
                        "required_profiles": ["core-prod"],
                        "profiles": [
                            {
                                "id": "core-prod",
                                "target": "host",
                                "mode": "production",
                                "default_features": True,
                                "features": [],
                            }
                        ],
                    }
                ],
                "source_rules": [
                    {
                        "key": "core-pure-facts",
                        "level": "error",
                        "owner": "arch",
                        "upstream": "docs/arch.md#core-boundary",
                        "file": "crates/core_pkg/src/lib.rs",
                        "functions": ["compute_fact"],
                        "forbidden_paths": [["std", "process", "id"]],
                    }
                ],
            }
            sup = {
                "schema_version": 1,
                "anchor_reference_rules": [
                    {
                        "key": "seed-anchor-wired",
                        "level": "error",
                        "upstream": "docs/arch.md#core-boundary",
                        "restricted_identifiers": ["SEED_ANCHOR"],
                        "allowed_references": [
                            {
                                "file": "crates/core_pkg/src/lib.rs",
                                "function": None,
                                "fragment": "pub const SEED_ANCHOR: u32 = 7;",
                            }
                        ],
                    }
                ],
                "feature_unification_rules": [],
            }
            (root / "scripts/rules.json").write_text(json.dumps(rules), encoding="utf-8")
            (root / "scripts/sup.json").write_text(json.dumps(sup), encoding="utf-8")
            subprocess.run(["git", "init", "-q", str(root)], check=True)
            subprocess.run(["git", "-C", str(root), "add", "."], check=True)
            subprocess.run(
                ["git", "-C", str(root), "-c", "user.name=T", "-c", "user.email=t@e.invalid", "commit", "-qm", "init"],
                check=True,
            )

            ok_proc = subprocess.run(
                [
                    str(self.bin_path),
                    "check-graph",
                    "--repo-root",
                    str(root),
                    "--architecture-rules",
                    "scripts/rules.json",
                    "--architecture-supplement",
                    "scripts/sup.json",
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
                '[package]\nname = "core_pkg"\nversion = "0.1.0"\nedition = "2021"\n\n[features]\ndefault = []\n'
                '[dev-dependencies]\napp_pkg = { path = "../app_pkg" }\n',
                encoding="utf-8",
            )
            subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=root, env=env, check=True)
            bad_proc = subprocess.run(
                [
                    str(self.bin_path),
                    "check-graph",
                    "--repo-root",
                    str(root),
                    "--architecture-rules",
                    "scripts/rules.json",
                    "--architecture-supplement",
                    "scripts/sup.json",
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
