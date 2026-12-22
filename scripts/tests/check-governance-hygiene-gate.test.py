#!/usr/bin/env python3
"""Unit tests for scripts/check-governance-hygiene.py and check-windows-paths.sh wiring (#8195)."""

from __future__ import annotations

import hashlib
import importlib.util
import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch


SCRIPTS_DIR = Path(__file__).resolve().parents[1]
H2_DIRECTORY = "vendor/h2-0.4.15"
H2_INVENTORY = "scripts/ci-h2-0.4.15-originals.json"
H2_INVENTORY_SHA256 = "2554e7c99c20254480beeaa3249f9be8b053a6cc2798979f35dfd4316d37c443"


def matches_original_h2_lock_ignore(repo_root: Path) -> bool:
    ignore = f"{H2_DIRECTORY}/.gitignore"
    lock = f"{H2_DIRECTORY}/Cargo.lock"
    provenance_file = f"{H2_DIRECTORY}/upstream-source-sha256.json"
    paths = (H2_INVENTORY, ignore, lock, provenance_file)

    def git(*args, **kwargs):
        return subprocess.run(
            ["git", *args], cwd=repo_root, capture_output=True, check=True, **kwargs,
        ).stdout

    def unique_json_fields(pairs):
        fields = dict(pairs)
        if len(fields) != len(pairs):
            raise ValueError("duplicate h2 provenance field")
        return fields

    try:
        rule = git("check-ignore", "--verbose", "-z", "--no-index", "--stdin",
                   input=lock.encode() + b"\0")
        if rule != f"{ignore}\x002\x00Cargo.lock\x00{lock}\x00".encode():
            return False
        index = git("ls-files", "--stage", "-z", "--", *paths)
        entries = {}
        for entry in filter(None, index.split(b"\0")):
            metadata, path = entry.split(b"\t")
            mode, blob, stage = metadata.split()
            if mode != b"100644" or stage != b"0" or path in entries:
                return False
            entries[path] = blob
        if entries.keys() != {path.encode() for path in paths}:
            return False
        blobs = {path: git("cat-file", "blob", entries[path.encode()].decode("ascii"))
                 for path in paths}
        if any((repo_root / path).is_symlink() or (repo_root / path).read_bytes() != raw
               for path, raw in blobs.items()):
            return False
        if hashlib.sha256(blobs[H2_INVENTORY]).hexdigest() != H2_INVENTORY_SHA256:
            return False
        pin = json.loads(blobs[H2_INVENTORY])
        provenance = json.loads(blobs[provenance_file], object_pairs_hook=unique_json_fields)
        return (
            provenance["source"] == "registry+https://github.com/rust-lang/crates.io-index"
            and all(provenance[key] == pin[key] for key in
                    ("crate", "version", "crate_archive_sha256", "upstream_git_revision"))
            and all(
                hashlib.sha256(blobs[path]).hexdigest() == pin["files_sha256"][name]
                == provenance["unchanged_files_sha256"][name]
                for path, name in ((ignore, ".gitignore"), (lock, "Cargo.lock"))
            )
        )
    except (OSError, subprocess.CalledProcessError, ValueError, KeyError, TypeError):
        return False


def _load_script_module(module_name: str, script_name: str):
    script = SCRIPTS_DIR / script_name
    spec = importlib.util.spec_from_file_location(module_name, script)
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


gov_hygiene = _load_script_module("check_governance_hygiene", "check-governance-hygiene.py")
codex_validator = _load_script_module("validate_codex_agent_config", "validate-codex-agent-config.py")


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

            # 1. Clean feature branch off `fork_sha` (behind `advanced_main_sha`) + allowed `.codex/config.toml` edit
            subprocess.run(["git", "checkout", "-q", "-b", "feature", fork_sha], cwd=root, check=True)
            (root / ".codex").mkdir(parents=True)
            (root / ".codex/config.toml").write_text('sandbox_mode = "danger-full-access"\n', encoding="utf-8")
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
            #    `.codex` cache + retired `.codex/agents/*.toml`, `session.meta`, and renamed doc with newly added broken path -> exit 1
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
            (root / ".codex/agents").mkdir(parents=True)
            (root / ".codex/agents/qa_engineer.toml").write_text('model = "gpt-5"\n', encoding="utf-8")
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
            self.assertIn((".codex/agents/qa_engineer.toml", "REPO_RUNTIME_SCRATCH_FILE"), rules)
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

    def test_detects_shell_script_cargo_package_and_filter_drift_and_windows_closure_drift(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            subprocess.run(["git", "init", "-q", "-b", "main"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.name", "Test"], cwd=root, check=True)

            (root / "Cargo.toml").write_text(
                '[workspace]\nmembers = ["crates/*"]\n\n'
                "[workspace.dependencies]\n"
                'oasis7_extra_dep = { path = "crates/oasis7_extra_dep" }\n',
                encoding="utf-8",
            )
            for pkg in (
                "oasis7_client_storage",
                "oasis7_game_client",
                "oasis7_client_cli",
                "oasis7_world_service",
                "oasis7_extra_dep",
            ):
                (root / f"crates/{pkg}/src").mkdir(parents=True)
                (root / f"crates/{pkg}/Cargo.toml").write_text(f'[package]\nname = "{pkg}"\n', encoding="utf-8")
                (root / f"crates/{pkg}/src/lib.rs").write_text(
                    "#[cfg(test)]\nmod tests {\n    #[test]\n    fn valid_smoke_case() {}\n}\n",
                    encoding="utf-8",
                )

            (root / ".github/workflows").mkdir(parents=True)
            (root / ".github/workflows/rust.yml").write_text(
                "jobs:\n  select:\n    steps:\n      - run: |\n"
                "          python3 - <<'PY_WINDOWS_CLIENT_SELECT'\n"
                "          direct_client_packages = {\n"
                "              'oasis7_client_storage',\n"
                "              'oasis7_game_client',\n"
                "              'oasis7_client_cli',\n"
                "          }\n"
                "          closure_extra_packages = {\n"
                "              'oasis7_world_service',\n"
                "          }\n"
                "          PY_WINDOWS_CLIENT_SELECT\n",
                encoding="utf-8",
            )
            (root / "scripts").mkdir()
            (root / "scripts/gate.sh").write_text(
                "#!/usr/bin/env bash\n"
                "oasis7_cargo_dev test -p oasis7_game_client tests::valid_smoke_case -- --nocapture\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "base"], cwd=root, check=True)
            base_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            # Valid script & clean Windows closure -> 0 findings
            (root / "scripts/gate.sh").write_text(
                "#!/usr/bin/env bash\n"
                "oasis7_cargo_dev test -p oasis7_game_client tests::valid_smoke_case -- --nocapture\n"
                "cargo test -p oasis7_world_service valid_smoke -- --nocapture\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "valid-update"], cwd=root, check=True)
            valid_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()
            self.assertEqual(gov_hygiene.run_incremental_hygiene_checks(root, base_sha, valid_sha)["all_findings"], [])

            # Break 1) dead package `-p oasis7`, 2) dead test filter, 3) unindexed Windows client dep
            (root / "scripts/gate.sh").write_text(
                "#!/usr/bin/env bash\n"
                "oasis7_cargo_dev test -p oasis7 old_test\n"
                "oasis7_cargo_dev test -p oasis7_game_client \\\n"
                "  tests::deleted_submod::missing_case -- --nocapture\n",
                encoding="utf-8",
            )
            (root / "crates/oasis7_game_client/Cargo.toml").write_text(
                '[package]\nname = "oasis7_game_client"\n\n[dependencies]\noasis7_extra_dep.workspace = true\n',
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "drift"], cwd=root, check=True)
            drift_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            res = gov_hygiene.run_incremental_hygiene_checks(root, valid_sha, drift_sha)
            by_rule = {f["rule_id"] for f in res["all_findings"]}
            self.assertEqual(
                by_rule,
                {
                    "SCRIPT_MISSING_CARGO_PACKAGE",
                    "SCRIPT_MISSING_CARGO_TEST_FILTER",
                    "WINDOWS_CLIENT_CLOSURE_DRIFT",
                },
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
            (".codex/agents/qa_engineer.toml", True),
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

        # Check all tracked paths and require provenance for the exact upstream exception.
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
        h2_lock = f"{H2_DIRECTORY}/Cargo.lock"
        if h2_lock in unexpected and matches_original_h2_lock_ignore(repo_root):
            unexpected.remove(h2_lock)
        self.assertEqual(unexpected, [], f"unexpected tracked files matched by .gitignore: {unexpected}")

    def test_validate_codex_agent_config_enforces_sandbox_mode_and_rejects_retired_subagents(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            codex_dir = root / ".codex"
            codex_dir.mkdir()
            cfg = codex_dir / "config.toml"
            cfg.write_text('sandbox_mode = "danger-full-access"\n', encoding="utf-8")
            self.assertEqual(codex_validator.validate(root), 0)

            for bad_toml in (
                "",
                'sandbox_mode = ""\n',
                'sandbox_mode = "danger-full-access"\n[agents.qa]\ndescription = "qa"\n',
                'sandbox_mode = "danger-full-access"\n[memories]\ngenerate_memories = true\n',
                'sandbox_mode = "danger-full-access"\n[features]\nmulti_agent_v2 = true\n',
                'sandbox_mode = "danger-full-access"\n[features]\nmemories = true\n',
            ):
                with self.subTest(bad_toml=bad_toml):
                    cfg.write_text(bad_toml, encoding="utf-8")
                    with self.assertRaises(ValueError):
                        codex_validator.validate(root)

            cfg.write_text('sandbox_mode = "danger-full-access"\n', encoding="utf-8")
            (codex_dir / "agents").mkdir()
            with self.assertRaises(ValueError):
                codex_validator.validate(root)

    def test_original_h2_lock_ignore_requires_exact_rule_and_index_provenance(self):
        lock = f"{H2_DIRECTORY}/Cargo.lock"
        ignore = f"{H2_DIRECTORY}/.gitignore"
        provenance = f"{H2_DIRECTORY}/upstream-source-sha256.json"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            subprocess.run(["git", "init", "-q"], cwd=root, check=True)

            def write(path, raw, *, stage=True):
                destination = root / path
                destination.parent.mkdir(parents=True, exist_ok=True)
                destination.write_bytes(raw)
                if stage:
                    subprocess.run(["git", "add", "-f", "--", path], cwd=root, check=True)

            files = {ignore: b"target\nCargo.lock\nh2spec\n", lock: b"version = 4\n"}
            hashes = {Path(path).name: hashlib.sha256(raw).hexdigest() for path, raw in files.items()}
            identity = {"crate": "h2", "version": "0.4.15", "crate_archive_sha256": "a" * 64,
                        "upstream_git_revision": "b" * 40}
            raw_pin = json.dumps(identity | {"files_sha256": hashes}).encode()
            metadata = identity | {
                "source": "registry+https://github.com/rust-lang/crates.io-index",
                "unchanged_files_sha256": hashes,
            }
            files |= {H2_INVENTORY: raw_pin, provenance: json.dumps(metadata).encode()}
            for path, raw in files.items():
                write(path, raw)

            with patch.dict(globals(), H2_INVENTORY_SHA256=hashlib.sha256(raw_pin).hexdigest()):
                self.assertTrue(matches_original_h2_lock_ignore(root))
                for path, changed, stage in (
                    (ignore, files[ignore] + b"# drift\n", True),
                    (ignore, b"target\n/Cargo.lock\nh2spec\n", True),
                    (lock, b"changed\n", False),
                    (lock, b"changed\n", True),
                    (H2_INVENTORY, raw_pin + b" ", True),
                    (provenance, files[provenance].replace(b"{", b'{"crate":"h2",', 1), True),
                    (provenance, json.dumps(metadata | {"crate_archive_sha256": "c" * 64}).encode(), True),
                    (provenance, json.dumps(metadata | {"unchanged_files_sha256": {}}).encode(), True),
                ):
                    with self.subTest(path=path, stage=stage, changed=changed):
                        write(path, changed, stage=stage)
                        self.assertFalse(matches_original_h2_lock_ignore(root))
                        write(path, files[path])

                (root / ignore).unlink()
                write(".gitignore", f"/{lock}\n".encode())
                self.assertFalse(matches_original_h2_lock_ignore(root))


    def test_local_mode_emits_collapsed_reverse_code_hint_and_blocks_deleted_markdown_linked_code(self) -> None:
        import contextlib
        import io

        trace_id = "O7-REQ-276983b3-3187-405e-8453-e2785f01c5e6"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            subprocess.run(["git", "init", "-q", "-b", "main"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=root, check=True)
            subprocess.run(["git", "config", "user.name", "Test"], cwd=root, check=True)
            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/demo"]\n', encoding="utf-8")
            (root / "crates/demo/src").mkdir(parents=True)
            (root / "crates/demo/Cargo.toml").write_text('[package]\nname = "demo"\n', encoding="utf-8")
            (root / "crates/demo/src/lib.rs").write_text("pub mod contract;\n", encoding="utf-8")
            (root / "crates/demo/src/contract.rs").write_text("pub fn check() {}\n", encoding="utf-8")
            (root / "doc/demo").mkdir(parents=True)
            (root / "doc/demo/demo.prd.md").write_text(f"# PRD\n\n- Trace ID: {trace_id}\n", encoding="utf-8")
            (root / "doc/demo/demo.design.md").write_text(
                f"# Design\n\n- Trace refs: {trace_id} -> [contract](../../crates/demo/src/contract.rs)\n",
                encoding="utf-8",
            )
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "base"], cwd=root, check=True)
            base_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            # Modify mapped file -> CI mode (OASIS7_LOCAL_CHECK=0) stays silent; local mode emits 1 note line
            (root / "crates/demo/src/contract.rs").write_text("pub fn check() -> bool { true }\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "modify"], cwd=root, check=True)
            mod_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            out_ci = io.StringIO()
            with patch.dict(os.environ, {"OASIS7_LOCAL_CHECK": "0"}, clear=False), contextlib.redirect_stdout(out_ci):
                rc_ci = gov_hygiene.main(["--repo-root", str(root), "--base", base_sha, "--head", mod_sha])
            self.assertEqual(rc_ci, 0)
            self.assertNotIn("reverse --code", out_ci.getvalue())

            out_local = io.StringIO()
            with patch.dict(os.environ, {"OASIS7_LOCAL_CHECK": "1"}, clear=False), contextlib.redirect_stdout(out_local):
                rc_local = gov_hygiene.main(["--repo-root", str(root), "--base", base_sha, "--head", mod_sha])
            self.assertEqual(rc_local, 0)
            self.assertIn("check-governance-hygiene: note: 1 touched code/test file(s) map to 1 Layer-2 O7-REQ-* contract(s)", out_local.getvalue())

            # Pure-code delete of Markdown-linked contract.rs -> blocked with exit 1!
            (root / "crates/demo/src/lib.rs").write_text("pub fn ok() {}\n", encoding="utf-8")
            (root / "crates/demo/src/contract.rs").unlink()
            subprocess.run(["git", "add", "-A"], cwd=root, check=True)
            subprocess.run(["git", "commit", "-q", "-m", "delete-linked"], cwd=root, check=True)
            del_sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()

            err_del = io.StringIO()
            with patch.dict(os.environ, {"OASIS7_LOCAL_CHECK": "0"}, clear=False), contextlib.redirect_stderr(err_del):
                rc_del = gov_hygiene.main(["--repo-root", str(root), "--base", base_sha, "--head", del_sha])
            self.assertEqual(rc_del, 1)
            self.assertIn("DOC_DELETED_REPO_PATH_REFERENCED", err_del.getvalue())


if __name__ == "__main__":
    unittest.main()
