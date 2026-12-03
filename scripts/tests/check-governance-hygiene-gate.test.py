#!/usr/bin/env python3
"""Unit tests for scripts/check-governance-hygiene.py (#8195)."""

from __future__ import annotations

import importlib.util
import subprocess
import tempfile
import unittest
from pathlib import Path


def _load_gate_module():
    script = Path(__file__).resolve().parents[1] / "check-governance-hygiene.py"
    spec = importlib.util.spec_from_file_location("check_governance_hygiene", script)
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


gov_hygiene = _load_gate_module()


class GovernanceHygieneIncrementalGateTests(unittest.TestCase):
    def test_detects_new_doc_broken_paths_and_runtime_scratch_while_preserving_legacy_and_codex_configs(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            subprocess.run(["git", "init", "-q"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.name", "Test"], cwd=root, check=True)

            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/demo"]\n', encoding="utf-8")
            (root / "crates/demo/src").mkdir(parents=True)
            (root / "crates/demo/Cargo.toml").write_text('[package]\nname = "demo"\n', encoding="utf-8")
            (root / "crates/demo/src/lib.rs").write_text("pub fn ok() {}\n", encoding="utf-8")
            (root / "scripts").mkdir(parents=True)
            (root / "scripts/real.sh").write_text("#!/usr/bin/env bash\n", encoding="utf-8")
            # Untouched legacy files must NOT trigger false positives
            (root / ".pm/roles/tpm/memory").mkdir(parents=True)
            (root / ".pm/roles/tpm/memory/active.yaml").write_text("entries: []\n", encoding="utf-8")
            (root / "doc").mkdir(parents=True)
            (root / "doc/guide.md").write_text(
                "Legacy untouched line mentioning `scripts/legacy_missing.sh`\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "base"], cwd=root, check=True)
            base_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            # 1. Clean unrelated commit + allowed .codex config edit -> 0 findings in < 3s
            (root / ".codex/agents").mkdir(parents=True)
            (root / ".codex/config.toml").write_text("[agents]\n", encoding="utf-8")
            (root / ".codex/agents/qa_engineer.toml").write_text('model = "gpt-5"\n', encoding="utf-8")
            (root / ".pm/README.md").write_text("# Historical PM\n", encoding="utf-8")
            (root / "crates/demo/src/lib.rs").write_text("pub fn ok() -> usize { 1 }\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "clean-change"], cwd=root, check=True)
            clean_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            clean_res = gov_hygiene.run_incremental_hygiene_checks(root, base_sha, clean_sha)
            self.assertEqual(clean_res["all_findings"], [])
            self.assertLess(clean_res["elapsed_seconds"], 3.0)
            self.assertEqual(
                gov_hygiene.main(["--repo-root", str(root), "--base", base_sha, "--head", clean_sha]),
                0,
            )

            # 2. Commit introducing broken doc path + .pm scratch + .codex cache + session.meta + *.log -> exit 1
            (root / "doc/guide.md").write_text(
                "Legacy untouched line mentioning `scripts/legacy_missing.sh`\n"
                "Newly added broken reference `scripts/nonexistent_new_tool.py`\n",
                encoding="utf-8",
            )
            (root / ".pm/tasks").mkdir(parents=True)
            (root / ".pm/tasks/receipt.yaml").write_text("status: done\n", encoding="utf-8")
            (root / ".codex/sessions").mkdir(parents=True)
            (root / ".codex/sessions/cache.json").write_text("{}\n", encoding="utf-8")
            (root / "session.meta").write_text("meta\n", encoding="utf-8")
            (root / "debug-run.log").write_text("log\n", encoding="utf-8")
            subprocess.run(["git", "add", "-f", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "violations"], cwd=root, check=True)
            bad_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            bad_res = gov_hygiene.run_incremental_hygiene_checks(root, clean_sha, bad_sha)
            rules = [(f["path"], f["rule_id"]) for f in bad_res["all_findings"]]
            self.assertIn(("doc/guide.md", "DOC_MISSING_REPO_PATH"), rules)
            self.assertIn((".pm/tasks/receipt.yaml", "REPO_RUNTIME_SCRATCH_FILE"), rules)
            self.assertIn((".codex/sessions/cache.json", "REPO_RUNTIME_SCRATCH_FILE"), rules)
            self.assertIn(("session.meta", "REPO_RUNTIME_SCRATCH_FILE"), rules)
            self.assertIn(("debug-run.log", "REPO_RUNTIME_SCRATCH_FILE"), rules)
            self.assertEqual(
                gov_hygiene.main(["--repo-root", str(root), "--base", clean_sha, "--head", bad_sha]),
                1,
            )

            # 3. Invalid git revision or missing repo root -> explicit exit code 2
            self.assertEqual(
                gov_hygiene.main(["--repo-root", str(root), "--base", "deadbeef", "--head", bad_sha]),
                2,
            )
            self.assertEqual(
                gov_hygiene.main(["--repo-root", str(root / "missing"), "--base", clean_sha, "--head", bad_sha]),
                2,
            )


if __name__ == "__main__":
    unittest.main()
