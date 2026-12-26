"""Unit tests for trusted Git-revision baseline graph extraction and reconcile mode resolution."""

from __future__ import annotations

from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

_GOV_DIR = Path(__file__).resolve().parents[1]
if str(_GOV_DIR) not in sys.path:
    sys.path.insert(0, str(_GOV_DIR))

from ci_shadow import (  # noqa: E402
    ShadowParityError,
    build_live_shadow_workspace_capabilities,
    extract_trusted_baseline_graph_from_git_ref,
    resolve_effective_reconcile_mode,
)

REPO_ROOT = _GOV_DIR.parents[1]


class GitRefReconcileTests(unittest.TestCase):
    def test_live_workspace_and_git_ref_extraction_match_member_inventory(self) -> None:
        live = build_live_shadow_workspace_capabilities(REPO_ROOT)
        trusted = extract_trusted_baseline_graph_from_git_ref(REPO_ROOT, "HEAD")
        self.assertGreater(live["member_count"], 50)
        self.assertEqual(live["member_count"], trusted["member_count"])
        self.assertEqual(live["migrated_member_count"], trusted["migrated_member_count"])
        self.assertIn("schema_version = 1", trusted["baseline_graph_toml"])
        self.assertEqual(resolve_effective_reconcile_mode(REPO_ROOT, "shadow"), "shadow")
        self.assertEqual(resolve_effective_reconcile_mode(REPO_ROOT, "enforce"), "enforce")

    def test_synthetic_git_repo_rejects_bad_ref_and_resolves_policy_flag(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            (repo / "crates" / "alpha").mkdir(parents=True)
            (repo / "ci").mkdir()
            (repo / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/alpha"]\n', encoding="utf-8")
            (repo / "crates/alpha/Cargo.toml").write_text(
                '[package]\nname = "alpha"\nversion = "0.1.0"\nedition = "2021"\n'
                '[package.metadata.ci]\nring = "L0"\n',
                encoding="utf-8",
            )
            (repo / "ci/policy.toml").write_text("[feature_flags]\nactive_reconcile = true\n", encoding="utf-8")
            subprocess.run(["git", "init", "-q"], cwd=repo, check=True)
            subprocess.run(["git", "config", "user.email", "ci@example.com"], cwd=repo, check=True)
            subprocess.run(["git", "config", "user.name", "CI"], cwd=repo, check=True)
            subprocess.run(["git", "add", "."], cwd=repo, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=repo, check=True)
            self.assertEqual(resolve_effective_reconcile_mode(repo, "policy"), "enforce")
            extracted = extract_trusted_baseline_graph_from_git_ref(repo, "HEAD")
            self.assertEqual(extracted["member_count"], 1)
            with self.assertRaises(ShadowParityError):
                extract_trusted_baseline_graph_from_git_ref(repo, "deadbeef")


    def test_fallback_packaging_when_frozen_bundle_is_absent(self) -> None:
        from ci_shadow.git_ref_reconcile import _resolve_oasis7_ci_binary

        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            shutil.copytree(REPO_ROOT / "tools" / "oasis7-ci", repo / "tools" / "oasis7-ci")
            if (repo / "tools" / "oasis7-ci" / "target").exists():
                shutil.rmtree(repo / "tools" / "oasis7-ci" / "target")
            resolved = _resolve_oasis7_ci_binary(repo, cache_root=repo / "cache", prebuilt_bin_dir=None)
            self.assertTrue(resolved.is_file())


    def test_retired_package_permit_in_policy_toml_allows_candidate_deletion(self) -> None:
        from ci_shadow import run_git_ref_reconcile

        # Resolve against the real workspace. The synthetic policy repository
        # below intentionally contains neither the CI sources nor a tool bundle.
        from ci_shadow.git_ref_reconcile import _resolve_oasis7_ci_binary

        bin_arg = _resolve_oasis7_ci_binary(REPO_ROOT)

        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp) / "repo"
            cand = Path(tmp) / "cand"
            (repo / "crates" / "alpha").mkdir(parents=True)
            (repo / "crates" / "beta").mkdir(parents=True)
            (repo / "ci").mkdir()
            (repo / "Cargo.toml").write_text(
                '[workspace]\nmembers = ["crates/alpha", "crates/beta"]\n', encoding="utf-8"
            )
            for pkg in ("alpha", "beta"):
                (repo / "crates" / pkg / "Cargo.toml").write_text(
                    f'[package]\nname = "{pkg}"\nversion = "0.1.0"\nedition = "2021"\n'
                    '[package.metadata.ci]\nring = "L0"\nrequired_lanes = ["unit-tests"]\n',
                    encoding="utf-8",
                )
            (repo / "ci/policy.toml").write_text(
                "[feature_flags]\nactive_reconcile = true\n", encoding="utf-8"
            )
            subprocess.run(["git", "init", "-q"], cwd=repo, check=True)
            subprocess.run(["git", "config", "user.email", "ci@example.com"], cwd=repo, check=True)
            subprocess.run(["git", "config", "user.name", "CI"], cwd=repo, check=True)
            subprocess.run(["git", "add", "."], cwd=repo, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "unretired baseline"], cwd=repo, check=True)

            shutil.copytree(repo, cand)
            shutil.rmtree(cand / "crates" / "beta")
            (cand / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/alpha"]\n', encoding="utf-8")

            denied = run_git_ref_reconcile(
                repo, policy_ref="HEAD", candidate_root=cand, mode="enforce", binary_path=bin_arg
            )
            self.assertFalse(denied["passed"])
            self.assertTrue(denied["blocking"])

            (repo / "ci/policy.toml").write_text(
                "[feature_flags]\nactive_reconcile = true\n\n"
                "[package_overrides.beta]\nretired = true\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "ci/policy.toml"], cwd=repo, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "retire beta permit"], cwd=repo, check=True)

            extracted = extract_trusted_baseline_graph_from_git_ref(repo, "HEAD")
            self.assertEqual(extracted["retired_packages"], ["beta"])
            allowed = run_git_ref_reconcile(
                repo, policy_ref="HEAD", candidate_root=cand, mode="enforce", binary_path=bin_arg
            )
            self.assertTrue(allowed["passed"], allowed)
            self.assertFalse(allowed["blocking"])

if __name__ == "__main__":
    unittest.main()
