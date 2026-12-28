#!/usr/bin/env python3
"""PR title/body Slice-Type consistency, override metadata discipline, Bugfix feat guard, and crate-split sync regressions (#10876, #10938)."""
from __future__ import annotations

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/check-pr-boundaries.sh"

_GOVERNANCE_DIR = str(ROOT / "scripts/governance")
if _GOVERNANCE_DIR not in sys.path:
    sys.path.insert(0, _GOVERNANCE_DIR)

from ci_baseline.phase4_readiness import is_surface4_dual_write_sync_only_change  # noqa: E402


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

    def write(self, rel_path: str, content: str) -> Path:
        target = self.repo / rel_path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")
        return target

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

        # 3. Non-bot PR with valid title [Slice: Docs] but non-empty body missing Slice-Type: -> BLOCKED (#10938)
        missing_body_slice = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "docs(governance): [Slice: Docs] title has slice but body omits it",
                "PR_BODY": "## Summary\nUpdated doc note without Slice-Type metadata.\n",
            }
        )
        self.assertNotEqual(missing_body_slice.returncode, 0)
        self.assertIn("Missing 'Slice-Type:' in PR body", missing_body_slice.stderr)

        # 4. Unsupported slice tag in PR title or PR body -> BLOCKED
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

        # 5. Matching conventional-commit + [Slice: Docs] title and body -> PASS
        matching_ok = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "docs(governance): [Slice: Docs] aligned title and body",
                "PR_BODY": docs_body,
            }
        )
        self.assertEqual(matching_ok.returncode, 0, matching_ok.stdout + matching_ok.stderr)

        # 6. Automated dependency bots without [Slice: ...] in title -> exempted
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

    def test_pr_boundary_override_enforces_english_title_and_slice_metadata_when_present(self) -> None:
        self.git("checkout", "-b", "task/override-metadata-discipline")
        self.write("scripts/check-pr-boundaries.sh", "# authorized surface-5 edit\n")
        self.git("add", ".")
        self.git("commit", "-m", "chore: authorized gate maintenance")

        # 1. Override with missing Slice-Type in non-empty PR_BODY -> BLOCKED
        ov_no_body_slice = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_LABELS": "pr-boundary-override",
                "PR_TITLE": "chore(ci): [Slice: Chore] rotate images",
                "PR_BODY": "## Summary\nMissing Slice-Type field.\n",
            }
        )
        self.assertNotEqual(ov_no_body_slice.returncode, 0)
        self.assertIn("Missing 'Slice-Type:' in PR body! Even with 'pr-boundary-override'", ov_no_body_slice.stderr)

        # 2. Override with missing [Slice: ...] in non-empty PR_TITLE -> BLOCKED
        ov_no_title_slice = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_LABELS": "pr-boundary-override",
                "PR_TITLE": "chore(ci): rotate images without slice prefix",
                "PR_BODY": "- Slice-Type: Chore\n- Allowed-Crates: none\n",
            }
        )
        self.assertNotEqual(ov_no_title_slice.returncode, 0)
        self.assertIn("Even with 'pr-boundary-override', non-bot PR titles must include", ov_no_title_slice.stderr)

        # 3. Override with mismatched title vs body Slice-Type -> BLOCKED
        ov_mismatch = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_LABELS": "pr-boundary-override",
                "PR_TITLE": "chore(ci): [Slice: Chore] rotate images",
                "PR_BODY": "- Slice-Type: Docs\n- Allowed-Crates: none\n",
            }
        )
        self.assertNotEqual(ov_mismatch.returncode, 0)
        self.assertIn("does not match PR body", ov_mismatch.stderr)

        # 4. Override with CJK PR title -> BLOCKED
        ov_cjk = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_LABELS": "pr-boundary-override",
                "PR_TITLE": "chore(ci): [Slice: Chore] 中文标题",
                "PR_BODY": "- Slice-Type: Chore\n- Allowed-Crates: none\n",
            }
        )
        self.assertNotEqual(ov_cjk.returncode, 0)
        self.assertIn("PR title must be written in English", ov_cjk.stderr)

        # 5. Override with valid matching English title and body -> PASSES surface-5 lock!
        ov_valid = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_LABELS": "pr-boundary-override",
                "PR_TITLE": "chore(governance): [Slice: Chore] harden boundary gate",
                "PR_BODY": "- Slice-Type: Chore\n- Allowed-Crates: none\n",
            }
        )
        self.assertEqual(ov_valid.returncode, 0, ov_valid.stdout + ov_valid.stderr)
        self.assertIn("pr-boundary-override", ov_valid.stdout)

    def test_bugfix_slice_rejects_feat_conventional_commit_titles(self) -> None:
        self.git("checkout", "-b", "task/bugfix-feat-guard")
        self.write("crates/oasis7_viewer/src/lib.rs", "pub fn ui() {}\n")
        self.git("add", ".")
        self.git("commit", "-m", "fix(viewer): adjust panel")

        bugfix_body = (
            "- Slice-Type: Bugfix\n"
            "- Allowed-Crates: oasis7_viewer\n"
            "- Active-Path-Impact: Viewer UI layout adjustment.\n"
        )
        for bad_title in (
            "feat(viewer): [Slice: Bugfix] add industrial flow telemetry",
            "[Slice: Bugfix] feat(viewer): add semantic zoom LOD",
            "[Slice: Bugfix] feat!: introduce breaking visual mode",
        ):
            with self.subTest(bad_title=bad_title):
                res = self.run_gate(
                    env_overrides={
                        "GITHUB_ACTIONS": "true",
                        "PR_TITLE": bad_title,
                        "PR_BODY": bugfix_body,
                    }
                )
                self.assertNotEqual(res.returncode, 0)
                self.assertIn("Semantic slice mismatch: '[Slice: Bugfix]' cannot be used with a 'feat' PR title", res.stderr)

        # Legitimate fix(...) title mentioning the word 'feat' in prose -> PASS
        good_fix = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "fix(viewer): [Slice: Bugfix] prevent sticky header overlap after zoom feat",
                "PR_BODY": bugfix_body,
            }
        )
        self.assertEqual(good_fix.returncode, 0, good_fix.stdout + good_fix.stderr)

    def test_clean_room_crate_split_and_monotonic_arch_tightening_pass_without_override(self) -> None:
        seed_arch = {
            "revision": 1,
            "feature_policy": {"revision": 1, "entries": []},
            "rules": [
                {
                    "key": "proto-bottom-closed",
                    "roots": [{"name": "oasis7_proto", "source": None, "version": "0.1.0"}],
                    "forbidden": [{"name": "oasis7_simulator"}],
                    "kinds": ["normal", "build"],
                    "exceptions": [],
                }
            ],
            "source_rules": [],
        }
        self.write(
            "Cargo.toml",
            '[workspace]\nmembers = ["crates/oasis7_proto", "crates/oasis7_simulator"]\n',
        )
        self.write("crates/oasis7_proto/Cargo.toml", '[package]\nname = "oasis7_proto"\n')
        self.write("crates/oasis7_proto/src/lib.rs", "pub fn proto() {}\n")
        self.write("crates/oasis7_simulator/Cargo.toml", '[package]\nname = "oasis7_simulator"\n')
        self.write("crates/oasis7_simulator/src/lib.rs", "pub fn sim() {}\n")
        self.write("scripts/cargo-dev-architecture.json", json.dumps(seed_arch, indent=2) + "\n")
        gate_src = SCRIPT.read_text(encoding="utf-8")
        gate_file = self.write("scripts/check-pr-boundaries.sh", gate_src)
        gate_file.chmod(0o755)
        self.write(
            "scripts/governance/pr-boundary-limits.sh",
            (ROOT / "scripts/governance/pr-boundary-limits.sh").read_text(encoding="utf-8"),
        )
        self.git("add", ".")
        self.git("commit", "-m", "chore: seed workspace for crate split test")
        base_sha = self.git("rev-parse", "HEAD")
        self.git("update-ref", "refs/remotes/origin/main", base_sha)

        # 1. Monotonic dependency pruning in Chore (like PR #10914) without new crate -> PASS without override!
        self.git("checkout", "-b", "task/monotonic-dep-prune")
        tighter_arch = json.loads(json.dumps(seed_arch))
        tighter_arch["rules"][0]["forbidden"].append({"name": "libp2p"})
        self.write("scripts/cargo-dev-architecture.json", json.dumps(tighter_arch, indent=2) + "\n")
        self.git("add", ".")
        self.git("commit", "-m", "chore(arch): lock pruned libp2p edge")
        prune_head = self.git("rev-parse", "HEAD")
        prune_ok = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "chore(architecture): [Slice: Chore] lock pruned libp2p edge",
                "PR_BODY": "- Slice-Type: Chore\n- Allowed-Crates: none\n",
            }
        )
        self.assertEqual(prune_ok.returncode, 0, prune_ok.stdout + prune_ok.stderr)
        self.assertTrue(
            is_surface4_dual_write_sync_only_change(
                self.repo, base_sha, prune_head, "scripts/cargo-dev-architecture.json", "Chore"
            )
        )

        # Negative: removing an existing forbidden edge in Chore -> HARD-BLOCKED!
        self.git("checkout", base_sha)
        self.git("checkout", "-b", "task/weaken-arch-forbidden")
        weaker_arch = json.loads(json.dumps(seed_arch))
        weaker_arch["rules"][0]["forbidden"] = []
        self.write("scripts/cargo-dev-architecture.json", json.dumps(weaker_arch, indent=2) + "\n")
        self.git("add", ".")
        self.git("commit", "-m", "chore(arch): attempt to drop forbidden edge")
        weaken_res = self.run_gate("--base", base_sha, "--head", "HEAD", "--slice", "Chore", "--allowed-crates", "none")
        self.assertNotEqual(weaken_res.returncode, 0)
        self.assertIn("surface-4:frozen-ci-engine-entrypoints", weaken_res.stderr)

        # 2. Clean-room crate split (like PR #10883): new workspace crate + new isolation rule (exceptions=[]) + crate_to_ring_static registration -> PASS without override!
        self.git("checkout", base_sha)
        self.git("checkout", "-b", "task/clean-room-crate-split")
        self.write(
            "Cargo.toml",
            '[workspace]\nmembers = ["crates/oasis7_proto", "crates/oasis7_simulator", "crates/oasis7_sim_subcore"]\n',
        )
        self.write("crates/oasis7_sim_subcore/Cargo.toml", '[package]\nname = "oasis7_sim_subcore"\nversion = "0.1.0"\n')
        self.write("crates/oasis7_sim_subcore/src/lib.rs", "pub fn subcore() {}\n")
        split_arch = json.loads(json.dumps(seed_arch))
        split_arch["rules"][0]["forbidden"].append({"name": "oasis7_sim_subcore"})
        split_arch["rules"].append(
            {
                "key": "sim-subcore-isolation",
                "roots": [{"name": "oasis7_sim_subcore", "source": None, "version": "0.1.0"}],
                "forbidden": [{"name": "libp2p"}, {"name": "wasmtime"}],
                "kinds": ["normal", "build"],
                "exceptions": [],
            }
        )
        self.write("scripts/cargo-dev-architecture.json", json.dumps(split_arch, indent=2) + "\n")
        updated_gate_src = gate_src.replace(
            "oasis7|oasis7_simulator|",
            "oasis7|oasis7_simulator|oasis7_sim_subcore|",
            1,
        )
        self.assertNotEqual(updated_gate_src, gate_src)
        self.write("scripts/check-pr-boundaries.sh", updated_gate_src).chmod(0o755)
        self.git("add", ".")
        self.git("commit", "-m", "refactor(sim): extract L1 oasis7_sim_subcore crate")
        split_head = self.git("rev-parse", "HEAD")

        split_ok = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "refactor(sim): [Slice: Chore] extract L1 oasis7_sim_subcore crate",
                "PR_BODY": "- Slice-Type: Chore\n- Allowed-Crates: oasis7_simulator, oasis7_sim_subcore\n",
            }
        )
        self.assertEqual(split_ok.returncode, 0, split_ok.stdout + split_ok.stderr)
        self.assertTrue(
            is_surface4_dual_write_sync_only_change(
                self.repo, base_sha, split_head, "scripts/cargo-dev-architecture.json", "Chore"
            )
        )
        self.assertTrue(
            is_surface4_dual_write_sync_only_change(
                self.repo, base_sha, split_head, "scripts/check-pr-boundaries.sh", "Chore"
            )
        )

        # Negative A: Appended new-crate rule smuggling non-empty exceptions -> HARD-BLOCKED!
        bad_exc_arch = json.loads(json.dumps(split_arch))
        bad_exc_arch["rules"][-1]["exceptions"] = [{"from": "oasis7_sim_subcore", "to": "libp2p"}]
        self.write("scripts/cargo-dev-architecture.json", json.dumps(bad_exc_arch, indent=2) + "\n")
        self.git("add", "scripts/cargo-dev-architecture.json")
        self.git("commit", "-m", "refactor: attempt exception smuggling in new rule")
        bad_exc_res = self.run_gate("--base", base_sha, "--head", "HEAD", "--slice", "Chore", "--allowed-crates", "oasis7_simulator,oasis7_sim_subcore")
        self.assertNotEqual(bad_exc_res.returncode, 0)
        self.assertIn("surface-4:frozen-ci-engine-entrypoints", bad_exc_res.stderr)

        # Negative B: Editing check-pr-boundaries.sh outside crate_to_ring_static() alongside new crate -> HARD-BLOCKED!
        self.write("scripts/cargo-dev-architecture.json", json.dumps(split_arch, indent=2) + "\n")
        self.write("scripts/check-pr-boundaries.sh", updated_gate_src + "\n# unauthorized tail edit\n").chmod(0o755)
        self.git("add", "scripts/cargo-dev-architecture.json", "scripts/check-pr-boundaries.sh")
        self.git("commit", "-m", "refactor: attempt gate edit outside ring function")
        bad_gate_res = self.run_gate("--base", base_sha, "--head", "HEAD", "--slice", "Chore", "--allowed-crates", "oasis7_simulator,oasis7_sim_subcore")
        self.assertNotEqual(bad_gate_res.returncode, 0)
        self.assertIn("surface-5:boundary-gate-self", bad_gate_res.stderr)


    def test_final_cutover_issue_closing_backfill_gate(self) -> None:
        trace_a = "O7-REQ-11111111-2222-4333-8444-555555555555"
        trace_b = "O7-REQ-66666666-7777-4888-9999-aaaaaaaaaaaa"
        self.write(
            "Cargo.toml",
            '[workspace]\nmembers = ["crates/oasis7_context"]\nresolver = "2"\n',
        )
        self.write(
            "crates/oasis7_context/Cargo.toml",
            '[package]\nname = "oasis7_context"\nversion = "0.1.0"\nedition = "2021"\n',
        )
        self.write("crates/oasis7_context/src/lib.rs", "pub fn active_entry() -> u32 { 1 }\n")
        self.write(
            "doc/product/demo/demo_a.prd.md",
            f"# Demo A PRD\n\n### REQ-DEMO-A\n- Trace ID: {trace_a}\n- 实现状态：部分实现\n",
        )
        self.write(
            "doc/product/demo/demo_b.prd.md",
            f"# Demo B PRD\n\n### REQ-DEMO-B\n- Trace ID: {trace_b}\n- 实现状态：部分实现\n",
        )
        self.git("add", ".")
        self.git("commit", "-m", "chore: baseline with two governed product cards")
        self.git("update-ref", "refs/remotes/origin/main", "HEAD")

        # Branch 1: code-only Cutover without doc update
        self.git("checkout", "-b", "task/cutover-code-only", "main")
        self.write("crates/oasis7_context/src/lib.rs", "pub fn active_entry() -> u32 { 2 }\n")
        self.git("add", ".")
        self.git("commit", "-m", "feat(context): [Slice: Cutover] wire active entry")

        # Case 1: Final Cutover + Closes #100 WITHOUT doc update or Docs-Followup-Issue -> BLOCKED
        r1 = self.run_gate(
            "--ci-control-plane-lock-mode",
            "off",
            "--trace-refs-gate-mode",
            "blocking",
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "feat(context): [Slice: Cutover] wire active entry (#100)",
                "PR_BODY": (
                    "- Slice-Type: Cutover\n"
                    "- Allowed-Crates: oasis7_context\n"
                    "- Active-Path-Impact: wires active entry\n"
                    "- Related-Issue: #100\n"
                    f"- Trace-Refs: {trace_a}\n\n"
                    "Closes #100\n"
                ),
            },
        )
        self.assertNotEqual(r1.returncode, 0)
        self.assertIn("[FAIL][CLOSEOUT-BACKFILL]", r1.stderr)
        self.assertIn("doc/product/demo/demo_a.prd.md", r1.stderr)

        # Case 2: Final Cutover + Closes #100 WITH distinct Docs-Followup-Issue: #101 -> PASS
        r2 = self.run_gate(
            "--ci-control-plane-lock-mode",
            "off",
            "--trace-refs-gate-mode",
            "blocking",
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "feat(context): [Slice: Cutover] wire active entry (#100)",
                "PR_BODY": (
                    "- Slice-Type: Cutover\n"
                    "- Allowed-Crates: oasis7_context\n"
                    "- Active-Path-Impact: wires active entry\n"
                    "- Related-Issue: #100\n"
                    "- Docs-Followup-Issue: #101\n"
                    f"- Trace-Refs: {trace_a}\n\n"
                    "Closes #100\n"
                ),
            },
        )
        self.assertEqual(r2.returncode, 0, r2.stdout + r2.stderr)

        # Case 3: Self-referencing Docs-Followup-Issue (#100 or full GitHub URL to #100) -> BLOCKED
        for bad_followup in ("#100", "https://github.com/nil-studio/oasis7/issues/100", "#101, #100"):
            r3 = self.run_gate(
                "--ci-control-plane-lock-mode",
                "off",
                "--trace-refs-gate-mode",
                "blocking",
                env_overrides={
                    "GITHUB_ACTIONS": "true",
                    "PR_TITLE": "feat(context): [Slice: Cutover] wire active entry (#100)",
                    "PR_BODY": (
                        "- Slice-Type: Cutover\n"
                        "- Allowed-Crates: oasis7_context\n"
                        "- Active-Path-Impact: wires active entry\n"
                        "- Related-Issue: #100\n"
                        f"- Docs-Followup-Issue: {bad_followup}\n"
                        f"- Trace-Refs: {trace_a}\n\n"
                        "Closes #100\n"
                    ),
                },
            )
            self.assertNotEqual(r3.returncode, 0)
            self.assertIn("cannot reference the same issue being closed", r3.stderr)

        # Case 4: Intermediate Cutover (Planned-Slice: PR 1/2) + Closes #100 (or inline-code `Closes #100`) -> PASS
        r4 = self.run_gate(
            "--ci-control-plane-lock-mode",
            "off",
            "--trace-refs-gate-mode",
            "blocking",
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "feat(context): [Slice: Cutover] partial wire (#100)",
                "PR_BODY": (
                    "- Slice-Type: Cutover\n"
                    "- Allowed-Crates: oasis7_context\n"
                    "- Active-Path-Impact: partial wire\n"
                    "- Planned-Slice: PR 1/2\n"
                    "- Related-Issue: #100\n"
                    f"- Trace-Refs: {trace_a}\n\n"
                    "Closes #100\n"
                ),
            },
        )
        self.assertEqual(r4.returncode, 0, r4.stdout + r4.stderr)

        # Case 5: Updating owning PRD status card in same PR (even if Non-Goals mentions out-of-scope trace_b) -> PASS
        self.git("checkout", "-b", "task/cutover-with-doc", "task/cutover-code-only")
        self.write(
            "doc/product/demo/demo_a.prd.md",
            f"# Demo A PRD\n\n### REQ-DEMO-A\n- Trace ID: {trace_a}\n- 实现状态：已实现待验证\n",
        )
        self.git("add", ".")
        self.git("commit", "-m", "docs(demo): update status card to ready for signoff")
        r5 = self.run_gate(
            "--ci-control-plane-lock-mode",
            "off",
            "--trace-refs-gate-mode",
            "blocking",
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "feat(context): [Slice: Cutover] wire active entry and update card (#100)",
                "PR_BODY": (
                    "- Slice-Type: Cutover\n"
                    "- Allowed-Crates: oasis7_context\n"
                    "- Active-Path-Impact: wires active entry\n"
                    "- Related-Issue: #100\n"
                    f"- Trace-Refs: {trace_a}\n\n"
                    f"Non-Goals: {trace_b} remains tracked separately.\n\n"
                    "Closes #100\n"
                ),
            },
        )
        self.assertEqual(r5.returncode, 0, r5.stdout + r5.stderr)

        # Case 5b: Multi-Trace-Refs where trace_a is updated but trace_b is NOT updated -> BLOCKED
        r5b = self.run_gate(
            "--ci-control-plane-lock-mode",
            "off",
            "--trace-refs-gate-mode",
            "blocking",
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "feat(context): [Slice: Cutover] wire active entry (#100)",
                "PR_BODY": (
                    "- Slice-Type: Cutover\n"
                    "- Allowed-Crates: oasis7_context\n"
                    "- Active-Path-Impact: wires active entry\n"
                    "- Related-Issue: #100\n"
                    f"- Trace-Refs: {trace_a}, {trace_b}\n\n"
                    "Closes #100\n"
                ),
            },
        )
        self.assertNotEqual(r5b.returncode, 0)
        self.assertIn("doc/product/demo/demo_b.prd.md", r5b.stderr)

        # Case 6: Zero-diff Contract Draft PR with Closes #100 -> PASS (short-circuits before Section 6.5)
        self.git("checkout", "-b", "task/cutover-empty-draft", "main")
        self.git("commit", "--allow-empty", "-m", "chore(context): [Slice: Cutover] lock cutover scope")
        r6 = self.run_gate(
            "--ci-control-plane-lock-mode",
            "off",
            "--trace-refs-gate-mode",
            "blocking",
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "feat(context): [Slice: Cutover] lock cutover scope (#100)",
                "PR_BODY": (
                    "- Slice-Type: Cutover\n"
                    "- Allowed-Crates: oasis7_context\n"
                    "- Active-Path-Impact: wires active entry\n"
                    "- Related-Issue: #100\n"
                    f"- Trace-Refs: {trace_a}\n\n"
                    "Closes #100\n"
                ),
            },
        )
        self.assertEqual(r6.returncode, 0, r6.stdout + r6.stderr)

        # Case 7: Non-intermediate [Slice: Dark] and [Slice: Adapter] closing #100 -> enforced identically (#11361)
        for biz_slice, impact_val in (("Dark", "None"), ("Adapter", "dual-read adapter")):
            self.git("checkout", "task/cutover-code-only")
            # 7a) Missing doc update & missing Docs-Followup-Issue -> BLOCKED
            r_biz_fail = self.run_gate(
                "--ci-control-plane-lock-mode",
                "off",
                "--trace-refs-gate-mode",
                "blocking",
                env_overrides={
                    "GITHUB_ACTIONS": "true",
                    "PR_TITLE": f"feat(context): [Slice: {biz_slice}] closeout slice (#100)",
                    "PR_BODY": (
                        f"- Slice-Type: {biz_slice}\n"
                        "- Allowed-Crates: oasis7_context\n"
                        f"- Active-Path-Impact: {impact_val}\n"
                        "- Related-Issue: #100\n"
                        f"- Trace-Refs: {trace_a}\n\n"
                        "Fixes nil-studio/oasis7#100\n"
                    ),
                },
            )
            self.assertNotEqual(r_biz_fail.returncode, 0)
            self.assertIn("[FAIL][CLOSEOUT-BACKFILL]", r_biz_fail.stderr)
            self.assertIn(f"Final [Slice: {biz_slice}] closing #100", r_biz_fail.stderr)
            self.assertIn("doc/product/demo/demo_a.prd.md", r_biz_fail.stderr)

            # 7b) Intermediate Planned-Slice: 1/3 on Dark/Adapter -> PASS
            r_biz_interm = self.run_gate(
                "--ci-control-plane-lock-mode",
                "off",
                "--trace-refs-gate-mode",
                "blocking",
                env_overrides={
                    "GITHUB_ACTIONS": "true",
                    "PR_TITLE": f"feat(context): [Slice: {biz_slice}] step 1 (#100)",
                    "PR_BODY": (
                        f"- Slice-Type: {biz_slice}\n"
                        "- Allowed-Crates: oasis7_context\n"
                        f"- Active-Path-Impact: {impact_val}\n"
                        "- Planned-Slice: 1/3\n"
                        f"- Trace-Refs: {trace_a}\n\n"
                        "Resolves #100\n"
                    ),
                },
            )
            self.assertEqual(r_biz_interm.returncode, 0, r_biz_interm.stdout + r_biz_interm.stderr)

            # 7c) Distinct Docs-Followup-Issue -> PASS; self-ref or external-repo Docs-Followup-Issue -> BLOCKED
            r_biz_followup_ok = self.run_gate(
                "--ci-control-plane-lock-mode",
                "off",
                "--trace-refs-gate-mode",
                "blocking",
                env_overrides={
                    "GITHUB_ACTIONS": "true",
                    "PR_TITLE": f"feat(context): [Slice: {biz_slice}] closeout with followup (#100)",
                    "PR_BODY": (
                        f"- Slice-Type: {biz_slice}\n"
                        "- Allowed-Crates: oasis7_context\n"
                        f"- Active-Path-Impact: {impact_val}\n"
                        "- Docs-Followup-Issue: nil-studio/oasis7#101\n"
                        f"- Trace-Refs: {trace_a}\n\n"
                        "Resolves: #100\n"
                    ),
                },
            )
            self.assertEqual(r_biz_followup_ok.returncode, 0, r_biz_followup_ok.stdout + r_biz_followup_ok.stderr)

            r_biz_ext_followup = self.run_gate(
                "--ci-control-plane-lock-mode",
                "off",
                "--trace-refs-gate-mode",
                "blocking",
                env_overrides={
                    "GITHUB_ACTIONS": "true",
                    "PR_TITLE": f"feat(context): [Slice: {biz_slice}] invalid external followup (#100)",
                    "PR_BODY": (
                        f"- Slice-Type: {biz_slice}\n"
                        "- Allowed-Crates: oasis7_context\n"
                        f"- Active-Path-Impact: {impact_val}\n"
                        "- Docs-Followup-Issue: rust-lang/cargo#101\n"
                        f"- Trace-Refs: {trace_a}\n\n"
                        "Closes #100\n"
                    ),
                },
            )
            self.assertNotEqual(r_biz_ext_followup.returncode, 0)
            self.assertIn("without a valid `#<issue>` reference", r_biz_ext_followup.stderr)

            # 7d) External upstream "Fixes rust-lang/cargo#100" does NOT close an Oasis7 issue -> PASS
            r_biz_upstream_ref = self.run_gate(
                "--ci-control-plane-lock-mode",
                "off",
                "--trace-refs-gate-mode",
                "blocking",
                env_overrides={
                    "GITHUB_ACTIONS": "true",
                    "PR_TITLE": f"feat(context): [Slice: {biz_slice}] upstream workaround",
                    "PR_BODY": (
                        f"- Slice-Type: {biz_slice}\n"
                        "- Allowed-Crates: oasis7_context\n"
                        f"- Active-Path-Impact: {impact_val}\n"
                        f"- Trace-Refs: {trace_a}\n\n"
                        "Workaround that fixes rust-lang/cargo#100 upstream behavior.\n"
                    ),
                },
            )
            self.assertEqual(r_biz_upstream_ref.returncode, 0, r_biz_upstream_ref.stdout + r_biz_upstream_ref.stderr)

            # 7e) Same-PR owning status card update on Dark/Adapter -> PASS
            self.git("checkout", "task/cutover-with-doc")
            r_biz_doc_ok = self.run_gate(
                "--ci-control-plane-lock-mode",
                "off",
                "--trace-refs-gate-mode",
                "blocking",
                env_overrides={
                    "GITHUB_ACTIONS": "true",
                    "PR_TITLE": f"feat(context): [Slice: {biz_slice}] closeout with card update (#100)",
                    "PR_BODY": (
                        f"- Slice-Type: {biz_slice}\n"
                        "- Allowed-Crates: oasis7_context\n"
                        f"- Active-Path-Impact: {impact_val}\n"
                        f"- Trace-Refs: {trace_a}\n\n"
                        "Closes https://github.com/nil-studio/oasis7/issues/100\n"
                    ),
                },
            )
            self.assertEqual(r_biz_doc_ok.returncode, 0, r_biz_doc_ok.stdout + r_biz_doc_ok.stderr)

        # Case 8: Non-business slices (Bugfix / Chore) closing an issue even when citing Trace-Refs -> exempt
        self.git("checkout", "task/cutover-code-only")
        for non_biz_slice, prefix in (("Bugfix", "fix"), ("Chore", "chore")):
            r_non_biz = self.run_gate(
                "--ci-control-plane-lock-mode",
                "off",
                "--trace-refs-gate-mode",
                "blocking",
                env_overrides={
                    "GITHUB_ACTIONS": "true",
                    "PR_TITLE": f"{prefix}(context): [Slice: {non_biz_slice}] maintenance fix (#100)",
                    "PR_BODY": (
                        f"- Slice-Type: {non_biz_slice}\n"
                        "- Allowed-Crates: oasis7_context\n"
                        "- Active-Path-Impact: maintenance fix\n"
                        f"- Trace-Refs: {trace_a}\n\n"
                        "Closes #100\n"
                    ),
                },
            )
            self.assertEqual(r_non_biz.returncode, 0, r_non_biz.stdout + r_non_biz.stderr)


if __name__ == "__main__":
    unittest.main()
