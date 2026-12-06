#!/usr/bin/env python3
"""Unit tests for scripts/check-governance-hygiene.py and check-windows-paths.sh wiring (#8195)."""

from __future__ import annotations

import importlib.util
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch


SCRIPTS_DIR = Path(__file__).resolve().parents[1]


def _load_gate_module():
    script = SCRIPTS_DIR / "check-governance-hygiene.py"
    spec = importlib.util.spec_from_file_location("check_governance_hygiene", script)
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


gov_hygiene = _load_gate_module()


class GovernanceHygieneIncrementalGateTests(unittest.TestCase):
    def test_detects_new_doc_broken_paths_renames_unicode_and_behind_base_without_false_positives(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            subprocess.run(["git", "init", "-q", "-b", "main"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.name", "Test"], cwd=root, check=True)

            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/demo"]\n', encoding="utf-8")
            (root / "crates/demo/src").mkdir(parents=True)
            (root / "crates/demo/Cargo.toml").write_text('[package]\nname = "demo"\n', encoding="utf-8")
            (root / "crates/demo/src/lib.rs").write_text("pub fn ok() {}\n", encoding="utf-8")
            (root / "scripts").mkdir(parents=True)
            (root / "scripts/real.sh").write_text("#!/usr/bin/env bash\n", encoding="utf-8")
            (root / "notes.txt").write_text("seed content for rename detection\n", encoding="utf-8")
            # Untouched legacy files must NOT trigger false positives even if `main` later deletes them
            (root / ".pm/roles/tpm/memory").mkdir(parents=True)
            (root / ".pm/roles/tpm/memory/active.yaml").write_text("entries: []\n", encoding="utf-8")
            (root / "doc").mkdir(parents=True)
            (root / "doc/guide.md").write_text(
                "Legacy untouched line mentioning `scripts/legacy_missing.sh`\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "base"], cwd=root, check=True)
            fork_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            # Advance `main` by removing `.pm/roles/tpm/memory/active.yaml` so feature branch is BEHIND `main`
            (root / ".pm/roles/tpm/memory/active.yaml").unlink()
            subprocess.run(["git", "add", "-A"], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "main-pm-prune"], cwd=root, check=True)
            advanced_main_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            # 1. Clean feature branch off `fork_sha` (behind `advanced_main_sha`) + allowed `.codex` config edit
            subprocess.run(["git", "checkout", "-q", "-b", "feature", fork_sha], cwd=root, check=True)
            (root / ".codex/agents").mkdir(parents=True)
            (root / ".codex/config.toml").write_text("[agents]\n", encoding="utf-8")
            (root / ".codex/agents/qa_engineer.toml").write_text('model = "gpt-5"\n', encoding="utf-8")
            (root / ".pm/README.md").write_text("# Historical PM\n", encoding="utf-8")
            (root / "crates/demo/src/lib.rs").write_text("pub fn ok() -> usize { 1 }\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "clean-change"], cwd=root, check=True)
            clean_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            clean_res = gov_hygiene.run_incremental_hygiene_checks(root, advanced_main_sha, clean_sha)
            self.assertEqual(clean_res["all_findings"], [])
            self.assertLess(clean_res["elapsed_seconds"], 3.0)
            with patch.dict(os.environ, {"OASIS7_LOCAL_CHECK": "0"}, clear=False):
                self.assertEqual(
                    gov_hygiene.main(["--repo-root", str(root), "--base", advanced_main_sha, "--head", clean_sha]),
                    0,
                )

            # 2. Commit introducing `git mv` rename into `.pm/tasks/evidence/`, non-ASCII `调试.log`,
            #    `.codex` cache, `session.meta`, and renamed doc with newly added broken path -> exit 1
            (root / ".pm/tasks/evidence").mkdir(parents=True)
            subprocess.run(["git", "mv", "notes.txt", ".pm/tasks/evidence/renamed.yaml"], cwd=root, check=True)
            subprocess.run(["git", "mv", "doc/guide.md", "doc/guide-renamed.md"], cwd=root, check=True)
            (root / "doc/guide-renamed.md").write_text(
                "Legacy untouched line mentioning `scripts/legacy_missing.sh`\n"
                "Newly added broken reference `scripts/nonexistent_new_tool.py`\n",
                encoding="utf-8",
            )
            (root / ".codex/sessions").mkdir(parents=True)
            (root / ".codex/sessions/cache.json").write_text("{}\n", encoding="utf-8")
            (root / "session.meta").write_text("meta\n", encoding="utf-8")
            (root / "调试.log").write_text("unicode log\n", encoding="utf-8")
            subprocess.run(["git", "add", "-f", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "violations"], cwd=root, check=True)
            bad_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            bad_res = gov_hygiene.run_incremental_hygiene_checks(root, clean_sha, bad_sha)
            rules = {(f["path"], f["rule_id"]) for f in bad_res["all_findings"]}
            self.assertIn(("doc/guide-renamed.md", "DOC_MISSING_REPO_PATH"), rules)
            self.assertIn((".pm/tasks/evidence/renamed.yaml", "REPO_RUNTIME_SCRATCH_FILE"), rules)
            self.assertIn((".codex/sessions/cache.json", "REPO_RUNTIME_SCRATCH_FILE"), rules)
            self.assertIn(("session.meta", "REPO_RUNTIME_SCRATCH_FILE"), rules)
            self.assertIn(("调试.log", "REPO_RUNTIME_SCRATCH_FILE"), rules)
            with patch.dict(os.environ, {"OASIS7_LOCAL_CHECK": "0"}, clear=False):
                self.assertEqual(
                    gov_hygiene.main(["--repo-root", str(root), "--base", clean_sha, "--head", bad_sha]),
                    1,
                )

            # 3. Dirty worktree alignment: shifting lines in uncommitted worktree must NOT cause
            #    committed-mode (`include_local_worktree=False`) to misread legacy lines on `clean_sha`,
            #    while `include_local_worktree=True` catches uncommitted broken doc paths & scratch!
            subprocess.run(["git", "checkout", "-q", clean_sha], cwd=root, check=True)
            # Prepend 3 clean lines before the legacy untouched broken path in uncommitted worktree
            (root / "doc/guide.md").write_text(
                "Header 1\nHeader 2\nHeader 3\n"
                "Legacy untouched line mentioning `scripts/legacy_missing.sh`\n",
                encoding="utf-8",
            )
            committed_only = gov_hygiene.run_incremental_hygiene_checks(
                root, fork_sha, clean_sha, include_local_worktree=False
            )
            self.assertEqual(committed_only["all_findings"], [])
            local_clean = gov_hygiene.run_incremental_hygiene_checks(
                root, fork_sha, clean_sha, include_local_worktree=True
            )
            self.assertEqual(local_clean["all_findings"], [])

            # Now add an uncommitted broken path and untracked `.log` in worktree -> caught in local mode
            (root / "doc/guide.md").write_text(
                "Header 1 referencing `scripts/uncommitted_missing.py`\n"
                "Legacy untouched line mentioning `scripts/legacy_missing.sh`\n",
                encoding="utf-8",
            )
            (root / "untracked-local.log").write_text("dirty\n", encoding="utf-8")
            local_dirty = gov_hygiene.run_incremental_hygiene_checks(
                root, fork_sha, clean_sha, include_local_worktree=True
            )
            dirty_rules = {(f["path"], f["line"], f["rule_id"]) for f in local_dirty["all_findings"]}
            self.assertIn(("doc/guide.md", 1, "DOC_MISSING_REPO_PATH"), dirty_rules)
            self.assertIn(("untracked-local.log", 1, "REPO_RUNTIME_SCRATCH_FILE"), dirty_rules)

            # 4. Invalid git revision or missing repo root -> explicit exit code 2
            with patch.dict(os.environ, {"OASIS7_LOCAL_CHECK": "0"}, clear=False):
                self.assertEqual(
                    gov_hygiene.main(["--repo-root", str(root), "--base", "deadbeef", "--head", clean_sha]),
                    2,
                )
                self.assertEqual(
                    gov_hygiene.main(["--repo-root", str(root / "missing"), "--base", fork_sha, "--head", clean_sha]),
                    2,
                )

    def test_check_windows_paths_fails_closed_on_partial_range_env(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            subprocess.run(["git", "init", "-q"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.name", "Test"], cwd=root, check=True)
            (root / "scripts").mkdir()
            win_script = root / "scripts/check-windows-paths.sh"
            win_script.write_bytes((SCRIPTS_DIR / "check-windows-paths.sh").read_bytes())
            win_script.chmod(0o755)
            (root / "README.md").write_text("hi\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "init"], cwd=root, check=True)

            env = dict(os.environ, OASIS7_PRODUCT_DOC_BASE="HEAD")
            env.pop("OASIS7_PRODUCT_DOC_HEAD", None)
            res = subprocess.run(
                [str(win_script)],
                cwd=root,
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res.returncode, 2)
            self.assertIn("must be supplied together", res.stderr)


    def test_gitignore_matches_runtime_scratch_classification_without_ignoring_tracked_files(self) -> None:
        repo_root = SCRIPTS_DIR.parent
        # Verify representative scratch vs allowed paths agree between .gitignore and classify_runtime_scratch_path.
        sample_cases = [
            (".codex/sessions/cache.json", True),
            (".codex/auth.json", True),
            (".codex/config.toml", False),
            (".codex/agents/qa_engineer.toml", False),
            (".pm/tasks/run-1.json", True),
            (".pm/README.md", False),
            (".pm/.gitignore", False),
            ("session.meta", True),
            ("nested/dir/session.meta", True),
            ("debug.log", True),
            ("nested/run.log", True),
            ("third_party/rust-skills/sample.log", False),
            ("vendor/snow-0.10.0/sample.log", False),
        ]
        for rel_path, expected_ignored in sample_cases:
            with self.subTest(path=rel_path):
                is_scratch = gov_hygiene.classify_runtime_scratch_path(rel_path) is not None
                self.assertEqual(is_scratch, expected_ignored)
                res = subprocess.run(
                    ["git", "check-ignore", "-q", "--no-index", rel_path],
                    cwd=repo_root,
                    capture_output=True,
                    text=True,
                    check=False,
                )
                self.assertEqual(
                    res.returncode == 0,
                    expected_ignored,
                    f"git check-ignore mismatch for {rel_path}: rc={res.returncode}, stderr={res.stderr}",
                )

        # Ensure new rules do not accidentally ignore any tracked files (only pre-existing .cargo/config.toml).
        ignored_tracked = [
            line
            for line in subprocess.check_output(
                ["git", "ls-files", "-i", "-c", "--exclude-standard"],
                cwd=repo_root,
                text=True,
            ).splitlines()
            if line
        ]
        unexpected = [p for p in ignored_tracked if p != ".cargo/config.toml"]
        self.assertEqual(unexpected, [], f"unexpected tracked files matched by .gitignore: {unexpected}")


if __name__ == "__main__":
    unittest.main()
