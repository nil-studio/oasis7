#!/usr/bin/env python3
"""Regression tests for post-merge push-range vs PR closed-issue policy in check-rust-hygiene.py."""

from __future__ import annotations

import contextlib
import importlib.util
import io
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

SCRIPTS_DIR = Path(__file__).resolve().parents[1]


def load_rust_hygiene():
    spec = importlib.util.spec_from_file_location("check_rust_hygiene", SCRIPTS_DIR / "check-rust-hygiene.py")
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


rust_hygiene = load_rust_hygiene()


class RustHygieneClosedIssuePolicyTests(unittest.TestCase):
    def test_resolve_closed_issue_policy_by_event_and_override(self) -> None:
        for strict_event in ("", "pull_request", "pull_request_target", "merge_group", "repository_dispatch"):
            self.assertEqual(
                rust_hygiene.resolve_closed_issue_policy("auto", strict_event),
                "error",
                f"expected strict blocking for event={strict_event!r}",
            )
        for post_merge_event in ("push", "PUSH", "schedule", "workflow_dispatch"):
            self.assertEqual(
                rust_hygiene.resolve_closed_issue_policy("auto", post_merge_event),
                "warn",
                f"expected advisory warn for post-merge event={post_merge_event!r}",
            )
        self.assertEqual(rust_hygiene.resolve_closed_issue_policy("error", "push"), "error")
        self.assertEqual(rust_hygiene.resolve_closed_issue_policy("warn", "pull_request"), "warn")
        with self.assertRaises(rust_hygiene.RustHygieneError):
            rust_hygiene.resolve_closed_issue_policy("invalid", "push")

    def test_widened_push_range_warns_on_closed_issues_while_pr_and_local_block(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            subprocess.run(["git", "init", "-q", "-b", "main"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.name", "Test"], cwd=root, check=True)
            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/demo"]\n', encoding="utf-8")
            src = root / "crates/demo/src"
            src.mkdir(parents=True)
            (root / "crates/demo/Cargo.toml").write_text(
                '[package]\nname = "demo"\nversion = "0.1.0"\n', encoding="utf-8"
            )
            (src / "lib.rs").write_text("pub mod handoff;\npub mod unrelated;\n", encoding="utf-8")
            (src / "handoff.rs").write_text("pub fn baseline() {}\n", encoding="utf-8")
            (src / "unrelated.rs").write_text("pub fn untouched() -> usize { 1 }\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "range-base"], cwd=root, check=True)
            range_base = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            # Commit 1: Dark slice merged while #9410 and #9169 were OPEN (later closed post-merge).
            (src / "handoff.rs").write_text(
                "pub fn baseline() {}\n"
                "// dark: #9410\n"
                "pub fn wired_dark_helper() {}\n"
                "// dark: #9410\n"
                "#[allow(dead_code)]\n"
                "fn unwired_frozen_handoff() {}\n"
                "// dark: #9169, #9410\n"
                "pub fn dual_closed_dark_helper() {}\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "dark-slice-9410"], cwd=root, check=True)

            # Commit 2: Unrelated commit on main tested against widened range_base..head.
            (src / "unrelated.rs").write_text("pub fn untouched() -> usize { 2 }\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "unrelated-chore"], cwd=root, check=True)
            head_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            status_table = {
                9410: ("closed", "issue #9410 is closed"),
                9169: ("closed", "issue #9169 is closed"),
            }
            fake_fetcher = lambda repo, num, tok: status_table[num]

            with mock.patch.object(rust_hygiene, "fetch_github_issue_status", side_effect=fake_fetcher):
                # 1) PR / local preflight remains strictly blocking (exit code 1).
                for strict_env in ({}, {"GITHUB_EVENT_NAME": "pull_request"}, {"GITHUB_EVENT_NAME": "merge_group"}):
                    err_buf = io.StringIO()
                    with contextlib.redirect_stderr(err_buf), contextlib.redirect_stdout(io.StringIO()):
                        rc = rust_hygiene.main(
                            [
                                "--repo-root",
                                str(root),
                                "--base",
                                range_base,
                                "--head",
                                head_sha,
                                "--check-github-issues",
                                "--github-repo",
                                "nil-studio/oasis7",
                            ],
                            environ=strict_env,
                        )
                    self.assertEqual(rc, 1, f"expected exit 1 for env={strict_env}")
                    self.assertIn("RUST_DARK_MARKER_ISSUE_CLOSED", err_buf.getvalue())
                    self.assertIn("RUST_ALLOW_DEAD_CODE_ISSUE_CLOSED", err_buf.getvalue())

                # 2) Post-merge push / schedule / workflow_dispatch downgrades closed issues to WARN (exit code 0).
                for post_env in (
                    {"GITHUB_EVENT_NAME": "push"},
                    {"GITHUB_EVENT_NAME": "schedule"},
                    {"GITHUB_EVENT_NAME": "workflow_dispatch"},
                ):
                    warn_buf = io.StringIO()
                    out_buf = io.StringIO()
                    with contextlib.redirect_stderr(warn_buf), contextlib.redirect_stdout(out_buf):
                        rc = rust_hygiene.main(
                            [
                                "--repo-root",
                                str(root),
                                "--base",
                                range_base,
                                "--head",
                                head_sha,
                                "--check-github-issues",
                                "--github-repo",
                                "nil-studio/oasis7",
                            ],
                            environ=post_env,
                        )
                    self.assertEqual(rc, 0, f"expected exit 0 for env={post_env}, stderr={warn_buf.getvalue()}")
                    self.assertIn("WARN: crates/demo/src/handoff.rs:2 | RUST_DARK_MARKER_ISSUE_CLOSED", warn_buf.getvalue())
                    self.assertIn("WARN: crates/demo/src/handoff.rs:5 | RUST_ALLOW_DEAD_CODE_ISSUE_CLOSED", warn_buf.getvalue())
                    self.assertIn("WARN: crates/demo/src/handoff.rs:7 | RUST_DARK_MARKER_ISSUE_CLOSED", warn_buf.getvalue())
                    self.assertIn("check-rust-hygiene: OK", out_buf.getvalue())

                # 3) Explicit --audit-dark-markers still blocks even when GITHUB_EVENT_NAME=push.
                audit_err = io.StringIO()
                with contextlib.redirect_stderr(audit_err), contextlib.redirect_stdout(io.StringIO()):
                    rc_audit = rust_hygiene.main(
                        [
                            "--repo-root",
                            str(root),
                            "--audit-dark-markers",
                            "--check-github-issues",
                            "--github-repo",
                            "nil-studio/oasis7",
                        ],
                        environ={"GITHUB_EVENT_NAME": "push"},
                    )
                self.assertEqual(rc_audit, 1)
                self.assertIn("RUST_DARK_MARKER_ISSUE_CLOSED", audit_err.getvalue())

    def test_push_policy_still_blocks_missing_nonexistent_and_pr_references(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            subprocess.run(["git", "init", "-q", "-b", "main"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.name", "Test"], cwd=root, check=True)
            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/demo"]\n', encoding="utf-8")
            src = root / "crates/demo/src"
            src.mkdir(parents=True)
            (root / "crates/demo/Cargo.toml").write_text(
                '[package]\nname = "demo"\nversion = "0.1.0"\n', encoding="utf-8"
            )
            (src / "lib.rs").write_text("pub fn base() {}\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "base"], cwd=root, check=True)
            base_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            (src / "lib.rs").write_text(
                "pub fn base() {}\n"
                "// dark: missing issue number\n"
                "pub fn bad_bare_dark() {}\n"
                "// dark: #404\n"
                "pub fn bad_not_found() {}\n"
                "// dark: #200, #300\n"
                "#[allow(dead_code)]\n"
                "fn bad_closed_plus_pr_ref() {}\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "head"], cwd=root, check=True)
            head_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            table = {
                200: ("closed", "issue #200 is closed"),
                300: ("is_pr", "#300 is a pull request"),
                404: ("not_found", "issue #404 does not exist"),
            }
            err_buf = io.StringIO()
            with contextlib.redirect_stderr(err_buf):
                violations = rust_hygiene.check_allow_dead_code_comments(
                    root,
                    base_sha,
                    head_sha,
                    check_github_issues=True,
                    github_repo="nil-studio/oasis7",
                    issue_fetcher=lambda repo, num, tok: table[num],
                    closed_issue_policy="warn",
                )
            self.assertEqual(len(violations), 3, violations)
            self.assertIn("RUST_DARK_MARKER_MISSING_ISSUE", violations[0])
            self.assertIn("RUST_DARK_MARKER_ISSUE_NOT_FOUND", violations[1])
            self.assertIn("RUST_ALLOW_DEAD_CODE_REF_IS_PR", violations[2])
            self.assertIn("#300", violations[2])


if __name__ == "__main__":
    unittest.main()
