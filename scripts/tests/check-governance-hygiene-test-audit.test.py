#!/usr/bin/env python3
"""Unit tests for scripts/check-governance-hygiene-test-audit.py (#8194, #8331)."""

from __future__ import annotations

import importlib.util
import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest import mock


def _load_module():
    script = Path(__file__).resolve().parents[1] / "check-governance-hygiene-test-audit.py"
    spec = importlib.util.spec_from_file_location("check_governance_hygiene_test_audit", script)
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


test_audit = _load_module()


def _git(repo: Path, *args: str) -> str:
    res = subprocess.run(
        ["git", "-C", str(repo), *args],
        capture_output=True,
        text=True,
        check=True,
    )
    return res.stdout.strip()


def _init_git_repo(repo: Path) -> None:
    _git(repo, "init", "-q", "-b", "main")
    _git(repo, "config", "user.name", "Test Audit Fixture")
    _git(repo, "config", "user.email", "test-audit@example.invalid")
    _git(repo, "config", "diff.noprefix", "true")


class TestValueCluesAndMutationPilotTests(unittest.TestCase):
    def test_detects_true_zero_assertion_and_protects_result_should_panic_proptest_and_wire_compat(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            demo_tests = root / "crates/demo_logic/src"
            proto_tests = root / "crates/oasis7_proto/src"
            prop_tests = root / "crates/demo_logic/tests"
            demo_tests.mkdir(parents=True)
            proto_tests.mkdir(parents=True)
            prop_tests.mkdir(parents=True)

            (demo_tests / "lib.rs").write_text(
                "#[cfg(test)]\nmod tests {\n"
                "    #[test]\n"
                "    fn empty_smoke_runs_without_assertions() {\n"
                "        let x = 1 + 1;\n"
                "        let _ = x;\n"
                "    }\n\n"
                "    #[test]\n"
                "    fn result_returning_test_is_valid() -> Result<(), String> {\n"
                "        Ok(())\n"
                "    }\n\n"
                "    #[test]\n"
                "    #[should_panic(expected = \"boom\")]\n"
                "    fn panic_contract_test_is_valid() {\n"
                "        todo!(\"boom\");\n"
                "    }\n\n"
                "    #[test]\n"
                "    fn helper_verifier_test_is_valid() {\n"
                "        assert_valid_transition();\n"
                "    }\n\n"
                "    #[test]\n"
                "    fn cbor_wire_roundtrip_compat() {\n"
                "        let _ = 42;\n"
                "    }\n\n"
                "    #[test]\n"
                "    fn security_recovery_regression_flagged_as_safety_net() {\n"
                "        let _ = 7;\n"
                "    }\n\n"
                "    #[test]\n"
                "    fn self_playtest_bypasses_client() {\n"
                "        let _w = World::new();\n"
                "        assert_eq!(1, 1);\n"
                "    }\n"
                "}\n",
                encoding="utf-8",
            )
            # Wire-compatibility crate (`oasis7_proto`) must never be flagged
            (proto_tests / "viewer.rs").write_text(
                "#[test]\nfn decode_legacy_frame() {\n    let _x = 1;\n}\n",
                encoding="utf-8",
            )
            # `proptest!` file must never be flagged
            (prop_tests / "props.rs").write_text(
                "proptest! {\n    #[test]\n    fn prop_conserves_supply(x in 0u64..100) {\n        prop_assert!(x < 100);\n    }\n}\n",
                encoding="utf-8",
            )

            res = test_audit.scan_test_value_clues(root)
            self.assertEqual(res["scan_source"], "worktree")
            self.assertIsNone(res["resolved_base"])
            self.assertIsNone(res["resolved_head"])
            self.assertTrue(res["complete"])
            self.assertEqual(res["selected_files"], 3)
            self.assertEqual(res["scanned_files"], 3)
            self.assertEqual(res["excluded_files"], 0)
            self.assertEqual(res["unreadable_files"], [])
            by_name = {c["test_name"]: c for c in res["zero_assertion_candidates"]}
            self.assertEqual(
                sorted(by_name.keys()),
                [
                    "empty_smoke_runs_without_assertions",
                    "security_recovery_regression_flagged_as_safety_net",
                ],
            )
            self.assertFalse(by_name["empty_smoke_runs_without_assertions"]["protected_safety_regression"])
            self.assertTrue(
                by_name["security_recovery_regression_flagged_as_safety_net"]["protected_safety_regression"]
            )
            self.assertEqual(res["protected_safety_or_incident_regressions"], 1)
            fake_play = [c["test_name"] for c in res["fake_self_playtest_candidates"]]
            self.assertEqual(fake_play, ["self_playtest_bypasses_client"])
            self.assertGreaterEqual(res["protected_wire_compatibility_tests"], 2)

    def test_diff_mode_reads_resolved_head_commit_consistently_across_dirty_and_missing_worktree(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp) / "repo"
            repo.mkdir()
            _init_git_repo(repo)

            (repo / "README.md").write_text("base\n", encoding="utf-8")
            _git(repo, "add", "README.md")
            _git(repo, "commit", "-qm", "base")
            base_oid = _git(repo, "rev-parse", "HEAD")

            rs_file = repo / "crates/demo_audit/src/lib.rs"
            rs_file.parent.mkdir(parents=True)
            rs_file.write_text(
                "#[cfg(test)]\nmod tests {\n"
                "    #[test]\n"
                "    fn zero_assertion_in_committed_head() {\n"
                "        let v = 10 + 20;\n"
                "        let _ = v;\n"
                "    }\n\n"
                "    #[test]\n"
                "    fn custody_recovery_regression_without_assert() {\n"
                "        let _ = 99;\n"
                "    }\n"
                "}\n",
                encoding="utf-8",
            )
            excluded_vendor = repo / "third_party/ext_crate/src/lib.rs"
            excluded_vendor.parent.mkdir(parents=True)
            excluded_vendor.write_text(
                "#[test]\nfn vendor_zero_assert_ignored_by_policy() {\n    let _ = 1;\n}\n",
                encoding="utf-8",
            )
            _git(repo, "add", ".")
            _git(repo, "commit", "-qm", "head with test clues and excluded third_party rust file")
            head_oid = _git(repo, "rev-parse", "HEAD")
            _git(repo, "tag", "audit-head-tag", head_oid)

            # 1. Clean worktree scan using symbolic ref (`audit-head-tag`)
            clean_res = test_audit.scan_test_value_clues(
                repo, base="HEAD~1", head="audit-head-tag"
            )
            self.assertEqual(clean_res["scan_source"], "git_commit")
            self.assertEqual(clean_res["resolved_base"], base_oid)
            self.assertEqual(clean_res["resolved_head"], head_oid)
            self.assertTrue(clean_res["complete"])
            self.assertEqual(clean_res["selected_files"], 2)
            self.assertEqual(clean_res["scanned_files"], 1)
            self.assertEqual(clean_res["excluded_files"], 1)
            self.assertEqual(clean_res["unreadable_files"], [])
            self.assertEqual(clean_res["scanned_test_functions"], 2)
            self.assertEqual(clean_res["protected_safety_or_incident_regressions"], 1)
            self.assertEqual(
                [c["test_name"] for c in clean_res["zero_assertion_candidates"]],
                [
                    "zero_assertion_in_committed_head",
                    "custody_recovery_regression_without_assert",
                ],
            )

            # 2. Mutate worktree file to appear completely assertion-clean (or empty):
            # diff scan for the fixed base/head MUST still report the committed head clues.
            rs_file.write_text(
                "#[cfg(test)]\nmod tests {\n"
                "    #[test]\n"
                "    fn zero_assertion_in_committed_head() {\n"
                "        assert_eq!(2 + 2, 4);\n"
                "    }\n"
                "}\n",
                encoding="utf-8",
            )
            dirty_res = test_audit.scan_test_value_clues(
                repo, base=base_oid, head="audit-head-tag"
            )
            self.assertEqual(dirty_res, clean_res)

            # 3. Remove the committed Rust files from worktree entirely (#8331 exact repro):
            # diff scan MUST remain identical rather than silently dropping to 0 functions / 0 clues.
            rs_file.unlink()
            excluded_vendor.unlink()
            out = io.StringIO()
            with redirect_stdout(out):
                rc = test_audit.main(
                    [
                        "--repo-root",
                        str(repo),
                        "--base",
                        base_oid,
                        "--head",
                        "audit-head-tag",
                        "--format",
                        "json",
                    ]
                )
            self.assertEqual(rc, 0)
            cli_clues = json.loads(out.getvalue())["test_value_clues"]
            self.assertEqual(cli_clues, clean_res)

            # 4. Scoped `--scan-path` in diff mode filters without requiring worktree presence
            scoped_res = test_audit.scan_test_value_clues(
                repo,
                paths=["crates/demo_audit"],
                base=base_oid,
                head="audit-head-tag",
            )
            self.assertEqual(scoped_res["selected_files"], 1)
            self.assertEqual(scoped_res["scanned_files"], 1)
            self.assertEqual(scoped_res["excluded_files"], 0)
            self.assertEqual(
                [c["test_name"] for c in scoped_res["zero_assertion_candidates"]],
                [
                    "zero_assertion_in_committed_head",
                    "custody_recovery_regression_without_assert",
                ],
            )

            # 5. Replacing `crates/demo_audit` with a worktree symlink to another directory
            # must NOT redirect lexical `--scan-path` in fixed-commit diff mode.
            other_dir = repo / "crates/other_target"
            other_dir.mkdir(parents=True)
            demo_dir = repo / "crates/demo_audit"
            (demo_dir / "src").rmdir()
            demo_dir.rmdir()
            demo_dir.symlink_to(other_dir, target_is_directory=True)
            symlink_scoped_res = test_audit.scan_test_value_clues(
                repo,
                paths=["crates/demo_audit"],
                base=base_oid,
                head="audit-head-tag",
            )
            self.assertEqual(symlink_scoped_res, scoped_res)
            with self.assertRaisesRegex(test_audit.TestAuditError, "escapes repository root"):
                test_audit.scan_test_value_clues(
                    repo,
                    paths=["../outside"],
                    base=base_oid,
                    head="audit-head-tag",
                )

    def test_diff_mode_fails_closed_when_head_object_is_unreadable(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp) / "repo"
            repo.mkdir()
            _init_git_repo(repo)

            (repo / "README.md").write_text("base\n", encoding="utf-8")
            _git(repo, "add", "README.md")
            _git(repo, "commit", "-qm", "base")
            base_oid = _git(repo, "rev-parse", "HEAD")

            rs_rel = "crates/demo_broken/src/lib.rs"
            rs_file = repo / rs_rel
            rs_file.parent.mkdir(parents=True)
            rs_file.write_text(
                "#[test]\nfn clue_must_not_silently_vanish() {\n    let _ = 1;\n}\n",
                encoding="utf-8",
            )
            _git(repo, "add", rs_rel)
            _git(repo, "commit", "-qm", "head")
            head_oid = _git(repo, "rev-parse", "HEAD")

            # Case A: blob read fails after diff selection -> structured incomplete report + exit 2
            with mock.patch.object(
                test_audit,
                "_read_git_commit_blob_text",
                return_value=(None, "simulated corrupt head blob"),
            ):
                out = io.StringIO()
                err = io.StringIO()
                with redirect_stdout(out), redirect_stderr(err):
                    rc = test_audit.main(
                        [
                            "--repo-root",
                            str(repo),
                            "--base",
                            base_oid,
                            "--head",
                            head_oid,
                            "--format",
                            "json",
                        ]
                    )
                self.assertEqual(rc, 2)
                self.assertIn("Incomplete test clue scan", err.getvalue())
                payload = json.loads(out.getvalue())
                clues = payload["test_value_clues"]
                self.assertFalse(clues["complete"])
                self.assertEqual(clues["resolved_head"], head_oid)
                self.assertEqual(clues["selected_files"], 1)
                self.assertEqual(clues["scanned_files"], 0)
                self.assertEqual(clues["excluded_files"], 0)
                self.assertEqual(clues["unreadable_files"], [rs_rel])

            # Case B: real missing loose blob object in `.git/objects` -> fails closed with exit 2
            blob_oid = _git(repo, "rev-parse", f"{head_oid}:{rs_rel}")
            loose_obj = repo / ".git" / "objects" / blob_oid[:2] / blob_oid[2:]
            self.assertTrue(loose_obj.is_file())
            os.chmod(loose_obj, 0o644)
            loose_obj.unlink()

            out2 = io.StringIO()
            err2 = io.StringIO()
            with redirect_stdout(out2), redirect_stderr(err2):
                rc2 = test_audit.main(
                    [
                        "--repo-root",
                        str(repo),
                        "--base",
                        base_oid,
                        "--head",
                        head_oid,
                        "--format",
                        "json",
                    ]
                )
            self.assertEqual(rc2, 2)
            self.assertIn("ERROR:", err2.getvalue())

    def test_controlled_mutation_pilot_records_all_five_states_and_restores_worktree(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            target = root / "subject.py"
            original = (
                "MODE = 'baseline'\n"
                "LIMIT = 16\n"
                "SIDE_EFFECT = True\n"
                "EQUIV_GUARD = True\n"
            )
            target.write_text(original, encoding="utf-8")

            fast_runner = root / "run_fast.py"
            fast_runner.write_text(
                "import pathlib, sys, time\n"
                "txt = pathlib.Path('subject.py').read_text(encoding='utf-8')\n"
                "if 'SYNTAX_BROKEN' in txt:\n"
                "    sys.stderr.write('error[E0001]: could not compile subject\\n')\n"
                "    sys.exit(101)\n"
                "if 'HANG_FOREVER' in txt:\n"
                "    time.sleep(5)\n"
                "if 'LIMIT = 32' in txt:\n"
                "    sys.exit(1)\n"
                "sys.exit(0)\n",
                encoding="utf-8",
            )
            ablation_runner = root / "run_ablation.py"
            ablation_runner.write_text(
                "import pathlib, sys\n"
                "txt = pathlib.Path('subject.py').read_text(encoding='utf-8')\n"
                "if 'LIMIT = 32' in txt or 'CAUGHT_ONLY_BY_ABLATION' in txt:\n"
                "    sys.exit(1)\n"
                "sys.exit(0)\n",
                encoding="utf-8",
            )

            spec = {
                "target_file": "subject.py",
                "fast_command": [sys.executable, "run_fast.py"],
                "ablation_command": [sys.executable, "run_ablation.py"],
                "timeout_seconds": 0.4,
                "mutants": [
                    {
                        "id": "m_killed_fast",
                        "category": "boundary",
                        "target": "LIMIT = 16",
                        "replacement": "LIMIT = 32",
                    },
                    {
                        "id": "m_killed_ablation_only",
                        "category": "side_effect",
                        "target": "MODE = 'baseline'",
                        "replacement": "MODE = 'CAUGHT_ONLY_BY_ABLATION'",
                    },
                    {
                        "id": "m_survived",
                        "category": "side_effect",
                        "target": "SIDE_EFFECT = True",
                        "replacement": "SIDE_EFFECT = False",
                    },
                    {
                        "id": "m_equiv",
                        "category": "equivalent_candidate",
                        "target": "EQUIV_GUARD = True",
                        "replacement": "EQUIV_GUARD = 1",
                        "suspected_equivalent_reason": "Downstream truthiness invariant identical.",
                    },
                    {
                        "id": "m_unviable",
                        "category": "compile",
                        "target": "MODE = 'baseline'",
                        "replacement": "MODE = 'SYNTAX_BROKEN'",
                    },
                    {
                        "id": "m_timeout",
                        "category": "loop",
                        "target": "MODE = 'baseline'",
                        "replacement": "MODE = 'HANG_FOREVER'",
                    },
                ],
            }

            pilot = test_audit.run_controlled_mutation_pilot(root, spec)
            self.assertTrue(pilot["worktree_restored"])
            self.assertEqual(target.read_text(encoding="utf-8"), original)
            self.assertEqual(
                pilot["summary_counts"],
                {
                    "killed": 2,
                    "survived": 1,
                    "equivalent_suspected": 1,
                    "unviable": 1,
                    "timeout": 1,
                },
            )
            self.assertEqual(
                pilot["ablation_comparison"]["unique_marginal_kills_by_ablation_suite"],
                ["m_killed_ablation_only"],
            )

    def test_optional_cargo_mutants_skips_when_missing_and_invalid_inputs_return_2(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cm = test_audit.run_optional_cargo_mutants(root, which_fn=lambda _n: None)
            self.assertEqual(cm["status"], "skipped")

            err = io.StringIO()
            with redirect_stderr(err):
                rc_bad_root = test_audit.main(["--repo-root", str(root / "missing")])
            self.assertEqual(rc_bad_root, 2)

            with redirect_stderr(err):
                rc_bad_diff = test_audit.main(["--repo-root", str(root), "--base", "deadbeef"])
            self.assertEqual(rc_bad_diff, 2)

            out = io.StringIO()
            with redirect_stdout(out):
                rc_ok = test_audit.main(["--repo-root", str(root), "--with-cargo-mutants", "--format", "json"])
            self.assertEqual(rc_ok, 0)
            parsed = json.loads(out.getvalue())
            self.assertEqual(parsed["cargo_mutants"]["status"], "skipped")
            summary = parsed["optional_tools_summary"]
            self.assertEqual(summary["executed_count"], 0)
            self.assertEqual(summary["skipped_count"], 1)
            self.assertEqual(summary["skipped"], ["cargo_mutants"])
            self.assertEqual(
                summary["preflight_commands"]["cargo_mutants"],
                "cargo mutants --version",
            )

            text_out = io.StringIO()
            with redirect_stdout(text_out):
                rc_text = test_audit.main(["--repo-root", str(root), "--with-cargo-mutants", "--format", "text"])
            self.assertEqual(rc_text, 0)
            rendered = text_out.getvalue()
            self.assertIn("Optional tools status         : executed=0, skipped=1, not_requested=0", rendered)
            self.assertIn("cargo mutants --version", rendered)

            completed_summary = test_audit.summarize_optional_tools({"status": "completed"})
            self.assertEqual(completed_summary["executed_count"], 1)
            self.assertEqual(completed_summary["skipped_count"], 0)
            self.assertEqual(completed_summary["preflight_commands"], {})



    def test_weak_is_err_clue_and_per_crate_aggregation_respects_keep_comment(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            f = root / "crates" / "oasis7_consensus" / "src" / "vote_tests.rs"
            f.parent.mkdir(parents=True, exist_ok=True)
            f.write_text(
                """#[test]
fn weak_consensus_reject() {
    let res: Result<(), &'static str> = Err("bad_vote");
    assert!(res.is_err());
}

#[test]
fn weak_negated_is_ok_reject() {
    let res: Result<(), &'static str> = Err("bad_qc");
    assert!(!res.is_ok());
}

#[test]
fn documented_opaque_err() {
    let res: Result<(), ()> = Err(());
    // keep(any_err): external library returns opaque unit error type
    assert!(res.is_err());
}
""",
                encoding="utf-8",
            )
            clues = test_audit.scan_test_value_clues(root)
            self.assertEqual(len(clues["weak_is_err_candidates"]), 2, clues["weak_is_err_candidates"])
            self.assertEqual(clues["weak_is_err_candidates"][0]["rule_id"], "TEST_WEAK_IS_ERR_ASSERTION_CLUE")
            self.assertEqual(clues["weak_is_err_candidates"][0]["test_name"], "weak_consensus_reject")
            self.assertEqual(clues["weak_is_err_by_crate"], {"oasis7_consensus": 2})


if __name__ == "__main__":
    unittest.main()
