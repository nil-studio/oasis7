#!/usr/bin/env python3
"""Unit tests for scripts/check-governance-hygiene-impact.py (#8192)."""

from __future__ import annotations

import importlib.util
import json
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPTS_DIR = Path(__file__).resolve().parents[1]


def _load_impact_module():
    spec = importlib.util.spec_from_file_location(
        "check_governance_hygiene_impact",
        SCRIPTS_DIR / "check-governance-hygiene-impact.py",
    )
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


impact = _load_impact_module()


def _init_git_repo(root: Path) -> None:
    subprocess.run(["git", "init", "-q"], cwd=root, check=True)
    subprocess.run(["git", "config", "user.email", "test@example.com"], cwd=root, check=True)
    subprocess.run(["git", "config", "user.name", "Test"], cwd=root, check=True)


def _commit_all(root: Path, msg: str) -> str:
    subprocess.run(["git", "add", "-A"], cwd=root, check=True)
    subprocess.run(["git", "commit", "-q", "-m", msg], cwd=root, check=True)
    return subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()


class SemanticImpactAndDocPathsTests(unittest.TestCase):
    def test_non_utf8_patch_preserves_active_docs_and_full_trace_attribution(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_git_repo(root)
            trace = "O7-REQ-4e9e8863-8c74-427d-9490-a21cce3596f7"
            (root / "Cargo.toml").write_text('[workspace]\nmembers = []\n', encoding="utf-8")
            (root / "README.md").write_text(f"Trace: {trace}\n", encoding="utf-8")
            (root / "doc").mkdir()
            (root / "scripts").mkdir()
            (root / "scripts/removed.sh").touch()
            (root / "doc/existing.md").write_text("Run `scripts/removed.sh`.\n", encoding="utf-8")
            base = _commit_all(root, "base")

            (root / "vendor/archive").mkdir(parents=True)
            (root / "vendor/archive/README.md").write_bytes(b"unrelated \xfc bytes\n")
            (root / "vendor/archive/fixture.txt").write_bytes(f"Trace: {trace} ".encode() + b"\xfc\n")
            (root / "doc/archive").mkdir()
            (root / "doc/archive/retired.md").write_bytes(b"old \xfc `scripts/irrelevant.sh`\n")
            (root / "doc/new.md").write_text("Run `scripts/missing.sh`.\n", encoding="utf-8")
            (root / "scripts/removed.sh").unlink()
            head = _commit_all(root, "immutable fixtures and doc change")
            for local in (False, True):
                findings = impact.check_diff_added_doc_paths(
                    root, base, head, include_local_worktree=local, check_deleted_references=True,
                )
                self.assertEqual(
                    {(finding["path"], finding["target"]) for finding in findings},
                    {("doc/new.md", "scripts/missing.sh"), ("doc/existing.md", "scripts/removed.sh")},
                )
            report = impact.analyze_semantic_impact(root, base, head)
            self.assertEqual(report["changed_summary"]["touched_trace_ids"], [trace])

            (root / "doc/new.md").write_bytes(b"invalid \xfc `scripts/missing.sh`\n")
            invalid_doc = _commit_all(root, "invalid active Markdown")
            with self.assertRaises(UnicodeDecodeError):
                impact.check_diff_added_doc_paths(root, base, invalid_doc)

    def test_explicit_doc_paths_detects_missing_and_ignores_placeholders_and_archives(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_git_repo(root)
            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/oasis7_demo"]\n', encoding="utf-8")
            (root / "crates/oasis7_demo/src").mkdir(parents=True)
            (root / "crates/oasis7_demo/Cargo.toml").write_text('[package]\nname = "oasis7_demo"\n', encoding="utf-8")
            (root / "crates/oasis7_demo/src/lib.rs").write_text("pub fn ok() {}\n", encoding="utf-8")
            (root / "scripts").mkdir()
            (root / "scripts/live.sh").write_text("#!/bin/sh\n", encoding="utf-8")

            # Active doc with 1 valid path, placeholders, retired note, and 2 real broken refs
            (root / "doc/guide").mkdir(parents=True)
            (root / "doc/guide/README.md").write_text(
                "# Guide\n"
                "- Valid: `crates/oasis7_demo/src/lib.rs` and `./scripts/live.sh`\n"
                "- Placeholder skipped: `scripts/<task>.sh` and `crates/oasis7_*`\n"
                "- Retired history note skipped: 已退役旧包 `crates/oasis7_old_umbrella`\n"
                "- Missing script: `scripts/vanished-helper.py`\n"
                "- Missing package: `cargo test -p oasis7_ghost_pkg`\n",
                encoding="utf-8",
            )
            # Archive and devlog docs should never be flagged
            (root / "doc/devlog").mkdir(parents=True)
            (root / "doc/devlog/2026-01-01.md").write_text("`scripts/deleted_long_ago.sh`\n", encoding="utf-8")
            (root / "doc/guide/evidence").mkdir(parents=True)
            (root / "doc/guide/evidence/run.md").write_text("`crates/deleted_in_evidence`\n", encoding="utf-8")
            _commit_all(root, "initial")

            findings = impact.check_explicit_doc_paths(
                root,
                ["doc/guide/README.md", "doc/devlog/2026-01-01.md", "doc/guide/evidence/run.md"],
            )
            by_rule = {(f["rule_id"], f["target"]) for f in findings}
            self.assertEqual(
                by_rule,
                {
                    ("DOC_MISSING_REPO_PATH", "scripts/vanished-helper.py"),
                    ("DOC_MISSING_WORKSPACE_PACKAGE", "oasis7_ghost_pkg"),
                },
            )
            formatted = impact.format_finding_line(findings[0])
            self.assertRegex(formatted, r"^doc/guide/README\.md:\d+ \| DOC_MISSING_")

    def test_history_exempts_only_the_adjacent_path(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_git_repo(root)
            (root / "README.md").write_text(
                "例如执行 `scripts/typo.sh`\n"
                "旧脚本 `scripts/retired.sh`，请运行 `scripts/missing.sh`。\n"
                "`scripts/vanished.sh` 已随 `#8323` 移除，改用 `scripts/new.sh`。\n"
                "Run `scripts/broken.sh`; the legacy mode is supported.\n"
                "Legacy path: `scripts/old.sh`; run `cargo test -p missing_pkg`.\n"
                "删除对 `scripts/old.sh` 的旧调用，运行 `scripts/current.sh`。\n"
                "The `.github/workflows/old.yml` manual workflow has been retired. "
                "Run `scripts/replacement.sh`.\n"
                "请还原 `scripts/missing-restore.sh`。\n"
                "双反引号示范：``如 `scripts/literal.sh` 这样引用``。\n"
                "双反引号路径：``scripts/double.sh``。\n",
                encoding="utf-8",
            )
            findings = impact.check_explicit_doc_paths(root, ["README.md"], workspace_packages={})
            self.assertEqual(
                [(f["line"], f["target"]) for f in findings],
                [(1, "scripts/typo.sh"), (2, "scripts/missing.sh"), (3, "scripts/new.sh"),
                 (4, "scripts/broken.sh"), (5, "missing_pkg"), (6, "scripts/current.sh"),
                 (7, "scripts/replacement.sh"), (8, "scripts/missing-restore.sh"),
                 (10, "scripts/double.sh")],
            )

    def test_skill_local_scripts_site_docs_and_chained_historical_lists(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_git_repo(root)
            (root / "Cargo.toml").write_text("[workspace]\nmembers = []\n", encoding="utf-8")
            (root / ".agents/skills/demo-skill/scripts").mkdir(parents=True)
            (root / ".agents/skills/demo-skill/scripts/trial.py").write_text("#!/usr/bin/env python3\n", encoding="utf-8")
            (root / ".agents/skills/demo-skill/SKILL.md").write_text(
                "- Local skill script: `scripts/trial.py`\n"
                "- Missing skill script: `scripts/missing_trial.py`\n",
                encoding="utf-8",
            )
            (root / "site/skills").mkdir(parents=True)
            (root / "site/skills/oasis7.md").write_text(
                "- Chained retired list: 原 `crates/oasis7_client_launcher/src/a.rs`（旧窗口）、`crates/oasis7_client_launcher/src/b.rs`（旧请求）\n"
                "- Chained retired suffix: `crates/oasis7_client_launcher/src/c.rs`、`d.rs`（已随 #7326 下线）\n"
                "- Planned fixture: future `scripts/fixtures/planned-v1.json`\n"
                "- Table status row: | `.github/workflows/compile-metrics.yml` | Retired. Removed workflow. |\n"
                "- Real broken site path: `scripts/broken-site-helper.sh`\n",
                encoding="utf-8",
            )
            _commit_all(root, "init")
            findings = impact.check_explicit_doc_paths(
                root,
                [".agents/skills/demo-skill/SKILL.md", "site/skills/oasis7.md"],
            )
            self.assertEqual(
                [(f["path"], f["line"], f["target"]) for f in findings],
                [
                    (".agents/skills/demo-skill/SKILL.md", 2, "scripts/missing_trial.py"),
                    ("site/skills/oasis7.md", 5, "scripts/broken-site-helper.sh"),
                ],
            )

    def test_gate_reverse_checks_deleted_and_renamed_paths_in_the_selected_tree(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_git_repo(root)
            files = {
                "scripts/deleted.sh": "",
                "tools/retained/renamed.py": "# a renamed file\n",
                "tools/retained/keep.py": "",
                "scripts/historical.sh": "",
                "README.md": (
                    "Run `./scripts/deleted.sh:12#anchor` and `tools/retained/renamed.py`.\n"
                    "Old: `scripts/historical.sh` was retired.\n"
                    "The directory `tools/retained` and `scripts/deleted.sh.bak`.\n"
                    "<!-- `scripts/deleted.sh` -->\n"
                    "Plain text scripts/deleted.sh\n"
                    "```text\n"
                    "scripts/deleted.sh\n"
                    "```\n"
                ),
                "doc/archive/README.md": "`scripts/deleted.sh`\n",
            }
            for name, content in files.items():
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(content, encoding="utf-8")
            base = _commit_all(root, "base")
            (root / "scripts/deleted.sh").unlink()
            (root / "scripts/historical.sh").unlink()
            (root / "tools/retained/renamed.py").rename(root / "tools/retained/replacement.py")
            head = _commit_all(root, "delete and rename")

            gate_path = SCRIPTS_DIR / "check-governance-hygiene.py"
            spec = importlib.util.spec_from_file_location("governance_gate", gate_path)
            assert spec and spec.loader
            gate = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(gate)
            (root / "scripts/deleted.sh").touch()
            expected = [
                ("README.md", 1, "DOC_DELETED_REPO_PATH_REFERENCED", "scripts/deleted.sh"),
                ("README.md", 1, "DOC_DELETED_REPO_PATH_REFERENCED", "tools/retained/renamed.py"),
            ]
            for local, wanted in ((False, expected), (True, expected[1:])):
                with self.subTest(include_local_worktree=local):
                    findings = gate.run_incremental_hygiene_checks(
                        root, base, head, include_local_worktree=local
                    )["doc_path_findings"]
                    self.assertEqual(
                        [(f["path"], f["line"], f["rule_id"], f["target"]) for f in findings], wanted
                    )

            (root / "README.md").unlink()
            committed_findings = gate.run_incremental_hygiene_checks(root, base, head)["doc_path_findings"]
            self.assertEqual(
                [(f["path"], f["line"], f["rule_id"], f["target"]) for f in committed_findings], expected
            )
            self.assertEqual(
                gate.run_incremental_hygiene_checks(
                    root, base, head, include_local_worktree=True
                )["doc_path_findings"], []
            )

    def test_semantic_drift_detects_valid_link_stale_consumers_and_ignores_untouched_unrelated_docs(self) -> None:
        trace_id = "O7-REQ-276983b3-3187-405e-8453-e2785f01c5e6"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_git_repo(root)
            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/oasis7_demo"]\n', encoding="utf-8")
            (root / "crates/oasis7_demo/src").mkdir(parents=True)
            (root / "crates/oasis7_demo/tests").mkdir(parents=True)
            (root / "crates/oasis7_demo/Cargo.toml").write_text('[package]\nname = "oasis7_demo"\n', encoding="utf-8")
            (root / "crates/oasis7_demo/src/lib.rs").write_text("pub fn verify_session() -> bool { true }\n", encoding="utf-8")
            (root / "crates/oasis7_demo/tests/contract.rs").write_text("#[test] fn smoke() {}\n", encoding="utf-8")
            (root / "scripts").mkdir()
            (root / "scripts/obsolete.sh").write_text("#!/bin/sh\n", encoding="utf-8")

            (root / "doc/runtime").mkdir(parents=True)
            (root / "doc/viewer").mkdir(parents=True)
            (root / "doc/unrelated").mkdir(parents=True)
            (root / "doc/devlog").mkdir(parents=True)

            (root / "doc/runtime/design.md").write_text(
                f"# Runtime Design\n\nTrace ID: {trace_id}\n\nDefines `verify_session`.\n",
                encoding="utf-8",
            )
            # Consumer doc whose link to ../runtime/design.md stays valid, AND shares Trace ID + crate surface
            (root / "doc/viewer/manual.md").write_text(
                f"# Viewer Manual\n\nTrace refs: {trace_id}\n"
                "See [Runtime Design](../runtime/design.md). Uses `crates/oasis7_demo` (`verify_session`) and `scripts/obsolete.sh`.\n",
                encoding="utf-8",
            )
            (root / "doc/unrelated/README.md").write_text("# Unrelated Module\nNo shared links or crates.\n", encoding="utf-8")
            (root / "doc/devlog/2026-02-01.md").write_text(
                f"Historical note {trace_id} [Runtime](../runtime/design.md) `scripts/obsolete.sh`\n",
                encoding="utf-8",
            )
            base_sha = _commit_all(root, "base")

            # Modify upstream design + crate public fn, delete scripts/obsolete.sh, leave doc/viewer/manual.md untouched!
            (root / "doc/runtime/design.md").write_text(
                f"# Runtime Design\n\nTrace ID: {trace_id}\n\n`verify_session` now requires an epoch token.\n",
                encoding="utf-8",
            )
            (root / "crates/oasis7_demo/src/lib.rs").write_text(
                "pub fn verify_session(epoch: u64) -> bool { epoch > 0 }\n",
                encoding="utf-8",
            )
            (root / "scripts/obsolete.sh").unlink()
            head_sha = _commit_all(root, "head")

            report = impact.analyze_semantic_impact(root, base_sha, head_sha)
            det_del = report["deterministic_findings"]["active_docs_referencing_deleted_paths"]
            self.assertEqual(det_del, [{"certainty": "deterministic", "deleted_paths": ["scripts/obsolete.sh"], "document": "doc/viewer/manual.md"}])

            cand = report["semantic_drift_candidates"]
            self.assertEqual([c["document"] for c in cand["trace_id_consumers"]], ["doc/viewer/manual.md"])
            self.assertEqual([c["document"] for c in cand["reverse_link_doc_consumers"]], ["doc/viewer/manual.md"])
            self.assertEqual([c["document"] for c in cand["crate_surface_doc_consumers"]], ["doc/viewer/manual.md"])
            self.assertIn("oasis7_demo::verify_session", cand["crate_surface_doc_consumers"][0]["matched_public_symbols"])
            self.assertEqual(cand["crate_test_consumers"], [{"crate": "oasis7_demo", "integration_tests": ["crates/oasis7_demo/tests/contract.rs"]}])
            self.assertTrue(len(report["unknown_coverage"]) >= 3)

    def test_invalid_git_revision_or_missing_repo_fails_explicitly(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_git_repo(root)
            (root / "Cargo.toml").write_text("[workspace]\nmembers = []\n", encoding="utf-8")
            _commit_all(root, "init")

            rc = impact.main(["--repo-root", str(root), "--base", "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef", "--head", "HEAD"])
            self.assertEqual(rc, 2)

            rc_missing = impact.main(["--repo-root", str(root / "nonexistent"), "--base", "HEAD", "--head", "HEAD"])
            self.assertEqual(rc_missing, 2)

    def test_cli_json_and_strict_doc_paths_exit_codes(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_git_repo(root)
            (root / "Cargo.toml").write_text("[workspace]\nmembers = []\n", encoding="utf-8")
            (root / "doc").mkdir()
            (root / "doc/README.md").write_text("# Docs\n", encoding="utf-8")
            base_sha = _commit_all(root, "base")

            (root / "doc/README.md").write_text("# Docs\nBroken ref: `scripts/missing_cli_tool.py`\n", encoding="utf-8")
            head_sha = _commit_all(root, "head")

            # Non-strict mode exits 0 (advisory/report mode)
            self.assertEqual(
                impact.main(["--repo-root", str(root), "--base", base_sha, "--head", head_sha, "--check-doc-paths-only"]),
                0,
            )
            # Strict mode exits 1 on deterministic broken explicit path
            self.assertEqual(
                impact.main(["--repo-root", str(root), "--base", base_sha, "--head", head_sha, "--check-doc-paths-only", "--strict"]),
                1,
            )

    def test_diff_added_mode_ignores_untouched_legacy_lines_and_accepts_workflows_and_build_outputs(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_git_repo(root)
            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/oasis7_viewer"]\n', encoding="utf-8")
            (root / "crates/oasis7_viewer/src").mkdir(parents=True)
            (root / "crates/oasis7_viewer/Cargo.toml").write_text('[package]\nname = "oasis7_viewer"\n', encoding="utf-8")
            (root / "crates/oasis7_viewer/src/lib.rs").write_text("", encoding="utf-8")
            (root / ".github/workflows").mkdir(parents=True)
            (root / ".github/workflows/rust.yml").write_text("name: Rust\n", encoding="utf-8")
            (root / "doc").mkdir()
            (root / "doc/README.md").write_text(
                "# Legacy Doc\n"
                "Old untouched line: `scripts/legacy_uncleaned_from_2025.sh`\n",
                encoding="utf-8",
            )
            base_sha = _commit_all(root, "base")

            # Add valid `.github/workflows/rust.yml` and build output `crates/oasis7_viewer/dist/viewer.js`
            (root / "doc/README.md").write_text(
                "# Legacy Doc\n"
                "Old untouched line: `scripts/legacy_uncleaned_from_2025.sh`\n"
                "New valid refs: `.github/workflows/rust.yml` and `crates/oasis7_viewer/dist/viewer.js`\n",
                encoding="utf-8",
            )
            head_sha = _commit_all(root, "head")

            self.assertEqual(impact.check_diff_added_doc_paths(root, base_sha, head_sha), [])


    def test_deleted_markdown_relative_and_reference_links_blocked_while_historical_and_code_samples_skipped(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_git_repo(root)
            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/oasis7_demo"]\n', encoding="utf-8")
            (root / "crates/oasis7_demo/src").mkdir(parents=True)
            (root / "crates/oasis7_demo/tests").mkdir(parents=True)
            (root / "crates/oasis7_demo/Cargo.toml").write_text('[package]\nname = "oasis7_demo"\n', encoding="utf-8")
            (root / "crates/oasis7_demo/src/lib.rs").write_text("pub fn keep() {}\n", encoding="utf-8")
            (root / "crates/oasis7_demo/src/contract.rs").write_text("pub struct Contract;\n", encoding="utf-8")
            (root / "crates/oasis7_demo/src/legacy.rs").write_text("pub struct Legacy;\n", encoding="utf-8")
            (root / "crates/oasis7_demo/tests/smoke.rs").write_text("#[test] fn ok() {}\n", encoding="utf-8")
            (root / "doc/runtime").mkdir(parents=True)
            (root / "doc/runtime/design.md").write_text(
                "# Runtime Design\n\n"
                "- Relative link with backtick label & anchor: [`contract.rs`](../../crates/oasis7_demo/src/contract.rs#L1 \"contract\")\n"
                "- Reference link: see [smoke test][smoke-ref] for verification.\n"
                "- Historical link ignored: 已退役 [legacy](../../crates/oasis7_demo/src/legacy.rs)\n"
                "- Inline code sample ignored: `[sample](../../crates/oasis7_demo/src/contract.rs)`\n"
                "```markdown\n"
                "[fenced](../../crates/oasis7_demo/src/contract.rs)\n"
                "```\n\n"
                "[smoke-ref]: ../../crates/oasis7_demo/tests/smoke.rs \"smoke\"\n",
                encoding="utf-8",
            )
            base_sha = _commit_all(root, "base")

            # Pure-code deletion without touching doc/runtime/design.md
            (root / "crates/oasis7_demo/src/contract.rs").unlink()
            (root / "crates/oasis7_demo/src/legacy.rs").unlink()
            (root / "crates/oasis7_demo/tests/smoke.rs").unlink()
            head_sha = _commit_all(root, "pure-code delete")

            expected = [
                ("doc/runtime/design.md", 3, "DOC_DELETED_REPO_PATH_REFERENCED", "crates/oasis7_demo/src/contract.rs"),
                ("doc/runtime/design.md", 4, "DOC_DELETED_REPO_PATH_REFERENCED", "crates/oasis7_demo/tests/smoke.rs"),
            ]
            for local in (False, True):
                direct = impact.check_deleted_doc_references(root, base_sha, head_sha, include_local_worktree=local)
                self.assertEqual([(f["path"], f["line"], f["rule_id"], f["target"]) for f in direct], expected)
                via_diff = impact.check_diff_added_doc_paths(
                    root, base_sha, head_sha, include_local_worktree=local, check_deleted_references=True,
                )
                self.assertEqual([(f["path"], f["line"], f["rule_id"], f["target"]) for f in via_diff], expected)

            sem = impact.analyze_semantic_impact(root, base_sha, head_sha)
            self.assertEqual(
                sem["deterministic_findings"]["active_docs_referencing_deleted_paths"],
                [
                    {
                        "certainty": "deterministic",
                        "deleted_paths": [
                            "crates/oasis7_demo/src/contract.rs",
                            "crates/oasis7_demo/tests/smoke.rs",
                        ],
                        "document": "doc/runtime/design.md",
                    }
                ],
            )

    def test_summarize_local_contract_touch_hint_returns_single_collapsed_line(self) -> None:
        trace_id = "O7-REQ-276983b3-3187-405e-8453-e2785f01c5e6"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            _init_git_repo(root)
            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/oasis7_demo"]\n', encoding="utf-8")
            (root / "crates/oasis7_demo/src").mkdir(parents=True)
            (root / "crates/oasis7_demo/Cargo.toml").write_text('[package]\nname = "oasis7_demo"\n', encoding="utf-8")
            (root / "crates/oasis7_demo/src/lib.rs").write_text("pub fn v1() {}\n", encoding="utf-8")
            (root / "crates/oasis7_demo/src/unmapped.rs").write_text("pub fn helper() {}\n", encoding="utf-8")
            (root / "doc/demo").mkdir(parents=True)
            (root / "doc/demo/demo.prd.md").write_text(
                f"# Demo PRD\n\n## REQ-1\n- Trace ID: {trace_id}\n",
                encoding="utf-8",
            )
            (root / "doc/demo/demo.design.md").write_text(
                f"# Demo Design\n\n## Mapping\n- Trace refs: {trace_id} -> [`lib.rs`](../../crates/oasis7_demo/src/lib.rs)\n",
                encoding="utf-8",
            )
            base_sha = _commit_all(root, "base")

            # Touching unmapped file produces None
            (root / "crates/oasis7_demo/src/unmapped.rs").write_text("pub fn helper() -> usize { 1 }\n", encoding="utf-8")
            unmapped_sha = _commit_all(root, "unmapped edit")
            self.assertIsNone(
                impact.summarize_local_contract_touch_hint(root, base_sha, unmapped_sha, include_local_worktree=False)
            )

            # Touching mapped file produces exactly 1 collapsed non-blocking hint line
            (root / "crates/oasis7_demo/src/lib.rs").write_text("pub fn v2() {}\n", encoding="utf-8")
            mapped_sha = _commit_all(root, "mapped edit")
            hint = impact.summarize_local_contract_touch_hint(root, base_sha, mapped_sha, include_local_worktree=False)
            assert hint is not None
            self.assertEqual(len(hint.splitlines()), 1)
            self.assertIn("1 touched code/test file(s) map to 1 Layer-2 O7-REQ-* contract(s)", hint)
            self.assertIn("reverse --code crates/oasis7_demo/src/lib.rs", hint)


if __name__ == "__main__":
    unittest.main()
