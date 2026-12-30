#!/usr/bin/env python3
"""Unit tests for check-rust-hygiene-antiregression.py and check-rust-hygiene.py wiring (#11490)."""

from __future__ import annotations

import importlib.util
import json
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPTS_DIR = Path(__file__).resolve().parents[1]


def load_module(name: str, filename: str):
    spec = importlib.util.spec_from_file_location(name, SCRIPTS_DIR / filename)
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


antireg = load_module("check_rust_hygiene_antiregression", "check-rust-hygiene-antiregression.py")
rust_hygiene = load_module("check_rust_hygiene_entry", "check-rust-hygiene.py")


class AntiRegressionHygieneTests(unittest.TestCase):
    def test_live_workspace_passes_costs_parity_and_ci_tests_features(self) -> None:
        repo_root = SCRIPTS_DIR.parent
        self.assertEqual(antireg.check_ordinary_harness_costs_parity(repo_root), [])
        self.assertEqual(antireg.check_ci_tests_feature_flags(repo_root), [])

    def test_ordinary_harness_costs_parity_catches_missing_stale_and_autotests_false(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "scripts").mkdir()
            (root / "crates/pkg_auto/tests").mkdir(parents=True)
            (root / "crates/pkg_manual/tests").mkdir(parents=True)
            (root / "Cargo.toml").write_text(
                '[workspace]\nmembers = ["crates/pkg_auto", "crates/pkg_manual"]\n',
                encoding="utf-8",
            )
            (root / "crates/pkg_auto/Cargo.toml").write_text(
                '[package]\nname = "pkg_auto"\n[features]\ntest_tier_full = []\n\n'
                '[[test]]\nname = "renamed_it"\npath = "tests/original_source.rs"\n',
                encoding="utf-8",
            )
            (root / "crates/pkg_auto/tests/original_source.rs").write_text("#[test]\nfn renamed_ok() {}\n", encoding="utf-8")
            (root / "crates/pkg_auto/tests/fast_it.rs").write_text("#[test]\nfn ok() {}\n", encoding="utf-8")
            (root / "crates/pkg_manual/Cargo.toml").write_text(
                '[package]\nname = "pkg_manual"\nautotests = false\n\n'
                '[features]\ntest_tier_full = []\n\n'
                '[[test]]\nname = "declared_full"\npath = "tests/declared_full.rs"\n'
                'required-features = ["test_tier_full"]\n',
                encoding="utf-8",
            )
            (root / "crates/pkg_manual/tests/declared_full.rs").write_text("#[test]\nfn ok() {}\n", encoding="utf-8")
            # Unlisted file under autotests = false must NOT be treated as a Cargo test target.
            (root / "crates/pkg_manual/tests/helper_not_a_target.rs").write_text("pub fn helper() {}\n", encoding="utf-8")

            (root / "scripts/ci-required-scope.json").write_text(
                json.dumps({"oasis7_required_packages": ["pkg_auto", "pkg_manual"]}),
                encoding="utf-8",
            )
            (root / "scripts/ci-ordinary-harness-costs.json").write_text(
                json.dumps(
                    {
                        "ordinary_harness_costs": {
                            "version": 1,
                            "harnesses": [
                                {
                                    "package": "pkg_auto",
                                    "target_kind": "test",
                                    "target_name": "renamed_it",
                                    "variant": "required",
                                    "mode": "batch",
                                    "selector": "",
                                    "elapsed_ms": 25,
                                },
                                {
                                    "package": "pkg_auto",
                                    "target_kind": "test",
                                    "target_name": "fast_it",
                                    "variant": "required",
                                    "mode": "batch",
                                    "selector": "",
                                    "elapsed_ms": 50,
                                },
                                {
                                    "package": "pkg_manual",
                                    "target_kind": "test",
                                    "target_name": "declared_full",
                                    "variant": "required-full",
                                    "mode": "batch",
                                    "selector": "",
                                    "elapsed_ms": 500,
                                },
                            ],
                        }
                    }
                ),
                encoding="utf-8",
            )
            self.assertEqual(antireg.check_ordinary_harness_costs_parity(root), [])

            # 1. Add unregistered integration test + stale cost entry + wrong variant on fast test.
            (root / "crates/pkg_auto/tests/unregistered_it.rs").write_text("#[test]\nfn new_case() {}\n", encoding="utf-8")
            (root / "scripts/ci-ordinary-harness-costs.json").write_text(
                json.dumps(
                    {
                        "ordinary_harness_costs": {
                            "version": 1,
                            "harnesses": [
                                {
                                    "package": "pkg_auto",
                                    "target_kind": "test",
                                    "target_name": "renamed_it",
                                    "variant": "required",
                                    "mode": "batch",
                                    "selector": "",
                                    "elapsed_ms": 25,
                                },
                                {
                                    "package": "pkg_auto",
                                    "target_kind": "test",
                                    "target_name": "fast_it",
                                    "variant": "required-full",
                                    "mode": "batch",
                                    "selector": "",
                                    "elapsed_ms": 50,
                                },
                                {
                                    "package": "pkg_auto",
                                    "target_kind": "test",
                                    "target_name": "deleted_it",
                                    "variant": "required",
                                    "mode": "batch",
                                    "selector": "",
                                    "elapsed_ms": 50,
                                },
                                {
                                    "package": "pkg_manual",
                                    "target_kind": "test",
                                    "target_name": "declared_full",
                                    "variant": "required-full",
                                    "mode": "batch",
                                    "selector": "",
                                    "elapsed_ms": 500,
                                },
                            ],
                        }
                    }
                ),
                encoding="utf-8",
            )
            errs = antireg.check_ordinary_harness_costs_parity(root)
            joined = "\n".join(errs)
            self.assertIn("RUST_HARNESS_COST_MISSING_TARGET", joined)
            self.assertIn("pkg_auto::unregistered_it", joined)
            self.assertIn("RUST_HARNESS_COST_MISSING_REQUIRED_VARIANT", joined)
            self.assertIn("pkg_auto::fast_it", joined)
            self.assertIn("RUST_HARNESS_COST_STALE_TARGET", joined)
            self.assertIn("pkg_auto::deleted_it", joined)

    def test_ci_tests_feature_flags_catches_static_and_shard_feature_drift(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "scripts").mkdir()
            (root / "crates/oasis7_runtime/src").mkdir(parents=True)
            (root / "crates/oasis7_runtime_host/src").mkdir(parents=True)
            (root / "Cargo.toml").write_text(
                '[workspace]\nmembers = ["crates/oasis7_runtime", "crates/oasis7_runtime_host"]\n',
                encoding="utf-8",
            )
            (root / "crates/oasis7_runtime/Cargo.toml").write_text(
                '[package]\nname = "oasis7_runtime"\n[dependencies]\nrustix = { version = "0.38", optional = true }\n[features]\ntest_tier_required = []\ntest_tier_full = []\nwasmtime = ["dep:rustix"]\n',
                encoding="utf-8",
            )
            (root / "crates/oasis7_runtime_host/Cargo.toml").write_text(
                '[package]\nname = "oasis7_runtime_host"\n[features]\ntest_tier_required = []\ntest_tier_full = []\nwasmtime = []\nviewer_live_integration = []\n',
                encoding="utf-8",
            )
            (root / "scripts/ci-required-scope.json").write_text(
                json.dumps({"oasis7_required_packages": ["oasis7_runtime", "oasis7_runtime_host"]}),
                encoding="utf-8",
            )
            # Without core-runtime feature strip, viewer_live_integration fails on core-runtime shard (R4-CI-01).
            (root / "scripts/ci-tests.sh").write_text(
                "run_oasis7_package_tests() {\n"
                '  is_core_runtime_pkg=0\n'
                '  case "$package" in\n'
                '    oasis7_runtime|oasis7_world_state*) is_core_runtime_pkg=1 ;;\n'
                '  esac\n'
                '  run_cargo test -p oasis7_runtime --features "ghost_feature quoted_ghost oasis7_runtime/missing_pkg_feat rustix"\n  run_oasis7_package_tests wrapper_ghost_feat\n'
                "}\n",
                encoding="utf-8",
            )
            errs = antireg.check_ci_tests_feature_flags(root)
            joined = "\n".join(errs)
            self.assertIn("RUST_CI_TESTS_UNDEFINED_FEATURE", joined)
            self.assertIn("ghost_feature", joined)
            self.assertIn("quoted_ghost", joined)
            self.assertIn("oasis7_runtime/missing_pkg_feat", joined)
            self.assertIn("Feature `rustix` is not defined", joined)
            self.assertIn("RUST_CI_SHARD_UNDEFINED_FEATURE", joined)
            self.assertIn("viewer_live_integration", joined)
            self.assertIn("wrapper_ghost_feat", joined)

            # With core-runtime override and valid static feature, check passes cleanly.
            (root / "scripts/ci-tests.sh").write_text(
                "run_oasis7_package_tests() {\n"
                '  is_core_runtime_pkg=0\n'
                '  case "$package" in\n'
                '    oasis7_runtime|oasis7_world_state*) is_core_runtime_pkg=1 ;;\n'
                '  esac\n'
                '  if [[ "$split_mode" == core-runtime && "$features" == test_tier_full,wasmtime,viewer_live_integration ]]; then\n'
                '    effective_features="test_tier_full,wasmtime"\n'
                '  fi\n'
                '  run_oasis7_package_tests "test_tier_required viewer_live_integration" --lib\n  run_cargo test -p oasis7_runtime --features "wasmtime oasis7_runtime/test_tier_full" # formerly --features retired_inline_comment_feat\n'
                "}\n",
                encoding="utf-8",
            )
            self.assertEqual(antireg.check_ci_tests_feature_flags(root), [])

    def test_diff_test_hygiene_blocks_new_antipatterns_while_ignoring_legacy_and_exemptions(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            subprocess.run(["git", "init", "-q", "-b", "main"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.name", "Test"], cwd=root, check=True)

            (root / "crates/demo/src").mkdir(parents=True)
            (root / "crates/oasis7_test_support/src").mkdir(parents=True)
            (root / "Cargo.toml").write_text(
                '[workspace]\nmembers = ["crates/demo", "crates/oasis7_test_support"]\n',
                encoding="utf-8",
            )
            (root / "crates/demo/Cargo.toml").write_text('[package]\nname = "demo"\n', encoding="utf-8")
            (root / "crates/oasis7_test_support/Cargo.toml").write_text(
                '[package]\nname = "oasis7_test_support"\n',
                encoding="utf-8",
            )
            (root / "crates/oasis7_test_support/src/lib.rs").write_text(
                "pub fn base_support() {}\n",
                encoding="utf-8",
            )
            # Legacy untouched violations at base must not fire.
            (root / "crates/demo/src/lib.rs").write_text(
                "pub fn prod() -> std::path::PathBuf { std::env::temp_dir() }\n"
                "#[cfg(test)]\n"
                "mod legacy_tests {\n"
                "    use std::time::Duration;\n"
                "    #[cfg(feature = \"test_tier_full\")]\n"
                "    #[test]\n"
                "    fn old_legacy() {\n"
                "        let _p = std::env::temp_dir();\n"
                "        let (_tx, rx) = std::sync::mpsc::channel::<u8>();\n"
                "        let _ = rx.recv_timeout(Duration::from_millis(150)).unwrap();\n"
                "    }\n"
                "}\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "base"], cwd=root, check=True)
            base_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            # Add both valid/exempted and invalid new lines on head.
            (root / "crates/oasis7_test_support/src/lib.rs").write_text(
                "#[cfg(test)]\nmod tests {\n    #[test]\n    fn canonical_temp_allowed() { let _ = std::env::temp_dir(); }\n}\n",
                encoding="utf-8",
            )
            (root / "crates/demo/src/inner_bank.rs").write_text(
                "#![cfg(test)]\npub fn helper_in_inner_cfg_test() -> std::path::PathBuf { std::env::temp_dir() }\n",
                encoding="utf-8",
            )
            (root / "crates/demo/src/lib.rs").write_text(
                (root / "crates/demo/src/lib.rs").read_text(encoding="utf-8")
                + "#[cfg(test)] mod inner_bank;\npub fn prod_new_temp_ok() -> std::path::PathBuf { std::env::temp_dir() }\n"
                + "#[cfg(test)]\n"
                + "mod new_tests {\n"
                + "    use std::time::Duration;\n"
                + "    // tier_full(slow): replays 2500 ticks across persisted epochs\n"
                + "    #[cfg(all(test, feature = \"test_tier_full\"))]\n"
                + "    fn justified_full() {}\n"
                + "    #[cfg(all(test, feature = \"test_tier_full\"))]\n"
                + "    fn unjustified_full() {}\n"
                + "    #[test]\n"
                + "    fn checks() {\n"
                + "        // keep(raw_temp_dir): verifying OS temp directory resolution semantics\n"
                + "        let _ok_dir = std::env::temp_dir();\n"
                + "        struct Worker; impl Worker { fn temp_dir(&self) -> &str { \"/tmp\" } }\n"
                + "        let _method_ok = Worker.temp_dir();\n"
                + "        use std::env::temp_dir as aliased_td;\n"
                + "        let _bad_alias_dir = aliased_td();\n"
                + "        let _bad_dir = std::env::temp_dir();\n"
                + "        let (_tx, rx) = std::sync::mpsc::channel::<u8>();\n"
                + "        assert!(rx.recv_timeout(Duration::from_millis(40)).is_err());\n"
                + "        // negative_timeout: channel must remain quiet before manual release\n"
                + "        let _quiet = rx.recv_timeout(Duration::from_millis(50));\n"
                + "        let _ok_pos = rx.recv_timeout(Duration::from_secs(5));\n"
                + "        let _bad_pos = rx.recv_timeout(Duration::from_millis(250)).unwrap();\n"
                + "        assert!(!vec![1].is_empty());\n"
                + "        // String literals and block comments must never trigger false positives:\n"
                + "        let _lit = \"std::env::temp_dir() #[cfg(feature = \\\"test_tier_full\\\")]\";\n"
                + "        let _raw = r#\"rx.recv_timeout(Duration::from_millis(50)).unwrap()\"#;\n"
                + "        /* std::env::temp_dir(); rx.recv_timeout(Duration::from_millis(90)).unwrap(); */\n"
                + "        let _multiline_bad_to = rx.recv_timeout(\n"
                + "            Duration::from_millis(300),\n"
                + "        ).unwrap();\n"
                + "    }\n"
                + "    #[cfg(all(\n"
                + "        test,\n"
                + "        feature = \"test_tier_full\",\n"
                + "    ))]\n"
                + "    fn multiline_unjustified_full() {}\n"
                + "}\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "head"], cwd=root, check=True)
            head_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            errs = antireg.check_diff_test_hygiene(root, base_sha, head_sha)
            self.assertEqual(len(errs), 7, errs)
            codes = [e.split("|")[1].strip() for e in errs]
            self.assertEqual(
                sorted(codes),
                [
                    "RUST_TEST_RAW_TEMP_DIR",
                    "RUST_TEST_RAW_TEMP_DIR",
                    "RUST_TEST_RAW_TEMP_DIR",
                    "RUST_TEST_TIER_FULL_MISSING_REASON",
                    "RUST_TEST_TIER_FULL_MISSING_REASON",
                    "RUST_TEST_TIGHT_POSITIVE_TIMEOUT",
                    "RUST_TEST_TIGHT_POSITIVE_TIMEOUT",
                ],
            )
            # Also confirm check-rust-hygiene.py CLI fails with exit code 1 on these violations.
            joined_errs = "\n".join(errs)
            self.assertIn("oasis7_test_support::TestTempDir::new", joined_errs)
            self.assertIn("oasis7_test_support::{TestLatch, StepGate, poll_until}", joined_errs)
            rc = rust_hygiene.main(["--repo-root", str(root), "--base", base_sha, "--head", head_sha])
            self.assertEqual(rc, 1)


if __name__ == "__main__":
    unittest.main()
