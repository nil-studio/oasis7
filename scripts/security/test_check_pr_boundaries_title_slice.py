#!/usr/bin/env python3
"""PR title [Slice: <Type>] prefix and PR body Slice-Type consistency regressions (#10876)."""
from __future__ import annotations

import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/check-pr-boundaries.sh"


class PrTitleSliceConsistencyTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp_dir = tempfile.TemporaryDirectory()
        self.repo = Path(self.temp_dir.name) / "repo"
        self.repo.mkdir()
        self.git("init", "-b", "main")
        self.git("config", "user.name", "Test User")
        self.git("config", "user.email", "test@example.com")
        self.write("README.md", "# Oasis7 Fixture\n")
        self.git("add", ".")
        self.git("commit", "-m", "initial main")
        self.git("update-ref", "refs/remotes/origin/main", "HEAD")

    def tearDown(self) -> None:
        self.temp_dir.cleanup()

    def git(self, *args: str) -> str:
        return subprocess.run(
            ["git", *args], cwd=self.repo, check=True, text=True, capture_output=True
        ).stdout.strip()

    def write(self, rel_path: str, content: str) -> None:
        target = self.repo / rel_path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")

    def run_gate(
        self, *cli_args: str, env_overrides: dict[str, str] | None = None
    ) -> subprocess.CompletedProcess[str]:
        env = dict(os.environ)
        for key in (
            "GITHUB_ACTIONS",
            "BASE_REF",
            "HEAD_REF",
            "PR_TITLE",
            "PR_BODY",
            "PR_LABELS",
            "PR_AUTHOR",
            "OASIS7_CI_CONTROL_PLANE_LOCK_MODE",
            "OASIS7_TRACE_REFS_GATE_MODE",
        ):
            env.pop(key, None)
        if env_overrides:
            env.update(env_overrides)
        return subprocess.run(
            ["bash", str(SCRIPT), *cli_args],
            cwd=self.repo,
            env=env,
            text=True,
            capture_output=True,
        )

    def test_pr_title_slice_prefix_required_and_consistent_with_body_for_non_bot_prs(self) -> None:
        self.git("checkout", "-b", "task/title-slice-contract")
        self.write("doc/note.md", "# Title contract check\n")
        self.git("add", ".")
        self.git("commit", "-m", "docs: verify pr title slice contract")

        docs_body = "- Slice-Type: Docs\n- Allowed-Crates: none\n"

        # 1. Non-bot PR in GITHUB_ACTIONS missing [Slice: ...] in title -> BLOCKED even if body has Slice-Type
        missing_title_tag = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "docs(governance): update workflow note without slice prefix",
                "PR_BODY": docs_body,
            }
        )
        self.assertNotEqual(missing_title_tag.returncode, 0)
        self.assertIn("Missing Slice Type in PR title", missing_title_tag.stderr)
        self.assertIn("[Slice: Docs]", missing_title_tag.stderr)

        # 2. Non-bot PR with mismatched title [Slice: Chore] vs body Slice-Type: Docs -> BLOCKED
        mismatch_res = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "chore(governance): [Slice: Chore] mismatched title tag",
                "PR_BODY": docs_body,
            }
        )
        self.assertNotEqual(mismatch_res.returncode, 0)
        self.assertIn("PR title slice '[Slice: Chore]' does not match PR body 'Slice-Type: Docs'", mismatch_res.stderr)

        # 3. Unsupported slice tag in PR title or PR body -> BLOCKED
        bad_title_slice = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "docs: [Slice: Hotfix] unsupported tag",
                "PR_BODY": docs_body,
            }
        )
        self.assertNotEqual(bad_title_slice.returncode, 0)
        self.assertIn("Unsupported PR title slice tag '[Slice: Hotfix]'", bad_title_slice.stderr)

        bad_body_slice = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "docs: [Slice: Docs] valid title tag",
                "PR_BODY": "- Slice-Type: Hotfix\n- Allowed-Crates: none\n",
            }
        )
        self.assertNotEqual(bad_body_slice.returncode, 0)
        self.assertIn("Unsupported Slice-Type 'Hotfix' in PR body", bad_body_slice.stderr)

        # 4. Matching conventional-commit + [Slice: Docs] title and body -> PASS
        matching_ok = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "docs(governance): [Slice: Docs] aligned title and body",
                "PR_BODY": docs_body,
            }
        )
        self.assertEqual(matching_ok.returncode, 0, matching_ok.stdout + matching_ok.stderr)

        # 5. Automated dependency bots without [Slice: ...] in title -> exempted
        for bot_login in ("dependabot[bot]", "app/dependabot", "renovate[bot]", "app/renovate"):
            bot_ok = self.run_gate(
                env_overrides={
                    "GITHUB_ACTIONS": "true",
                    "PR_AUTHOR": bot_login,
                    "PR_TITLE": "chore(deps): bump dependency without slice tag",
                    "PR_BODY": "Bumps dependency version.",
                }
            )
            self.assertEqual(bot_ok.returncode, 0, bot_ok.stdout + bot_ok.stderr)
            self.assertIn(bot_login, bot_ok.stdout)


if __name__ == "__main__":
    unittest.main()
