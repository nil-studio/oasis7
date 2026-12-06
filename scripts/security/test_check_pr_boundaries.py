#!/usr/bin/env python3
"""Contract and scenario regressions for scripts/check-pr-boundaries.sh and pr-boundary-gate.yml."""
from __future__ import annotations

import os
from pathlib import Path
import re
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/check-pr-boundaries.sh"
WORKFLOW = ROOT / ".github/workflows/pr-boundary-gate.yml"


# Read literal defaults independently of the gate's shell loader. Expected boundary
# behavior comes from explicit cap/cap+1 inputs, not from the gate's output.
LIMITS = {
    key: int(value)
    for key, value in re.findall(
        r'^([A-Z_]+)="\$\{[A-Z_]+:-(\d+)\}"$',
        (ROOT / "scripts/governance/pr-boundary-limits.sh").read_text(),
        re.MULTILINE,
    )
}
SLICE_LIMIT_KEYS = {
    "Dark": "MAX_LOC_DARK", "Adapter": "MAX_LOC_ADAPTER",
    "Cutover": "MAX_LOC_CUTOVER", "Bugfix": "MAX_LOC_BUGFIX",
    "Docs": "MAX_LOC_CHORE", "Chore": "MAX_LOC_CHORE",
}


class PrBoundaryGateTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp_dir = tempfile.TemporaryDirectory()
        self.repo = Path(self.temp_dir.name) / "repo"
        self.repo.mkdir()
        self.git("init", "-b", "main")
        self.git("config", "user.name", "Test User")
        self.git("config", "user.email", "test@example.com")
        self.write("README.md", "# Oasis7 Fixture\n")
        self.write("crates/oasis7_proto/src/lib.rs", "pub fn proto_v1() {}\n")
        self.write("crates/oasis7_simulator/src/lib.rs", "pub fn sim_v1() {}\n")
        self.write("crates/oasis7_world_state/src/lib.rs", "pub fn state_v1() {}\n")
        self.write("crates/oasis7_viewer/src/lib.rs", "pub fn viewer_v1() {}\n")
        self.write("crates/oasis7_runtime/src/lib.rs", "pub fn runtime_v1() {}\n")
        self.write(
            "fixtures/staged_template.rs",
            "\n".join(f"pub fn staged_{i}() {{}}" for i in range(630)) + "\n",
        )
        self.git("add", ".")
        self.git("commit", "-m", "initial main")
        self.git("update-ref", "refs/remotes/origin/main", "HEAD")

    def tearDown(self) -> None:
        self.temp_dir.cleanup()

    def git(self, *args: str) -> str:
        proc = subprocess.run(
            ["git", *args],
            cwd=self.repo,
            check=True,
            text=True,
            capture_output=True,
        )
        return proc.stdout.strip()

    def write(self, rel_path: str, content: str) -> None:
        target = self.repo / rel_path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")

    def run_gate(
        self,
        *cli_args: str,
        env_overrides: dict[str, str] | None = None,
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
            "MAX_CRATES",
            "MAX_RING_SPAN",
            "WARN_BEHIND_COMMITS",
            "STRONG_WARN_BEHIND_COMMITS",
            "MAX_LOC_DARK",
            "MAX_LOC_ADAPTER",
            "MAX_LOC_CUTOVER",
            "MAX_LOC_BUGFIX",
            "MAX_LOC_CHORE",
        ):
            env.pop(key, None)
        env.update(getattr(self, "scenario_limits", {}))
        if env_overrides:
            env.update(env_overrides)
        return subprocess.run(
            ["bash", str(getattr(self, "gate_script", SCRIPT)), *cli_args],
            cwd=self.repo,
            env=env,
            text=True,
            capture_output=True,
        )

    def test_normative_limits_match_configuration(self) -> None:
        spec = (ROOT / "doc/engineering/workflow/pr-slicing-and-circuit-breaker.md").read_text()
        for slice_type in ("Dark", "Adapter", "Cutover", "Bugfix"):
            cap = LIMITS[SLICE_LIMIT_KEYS[slice_type]]
            self.assertRegex(spec, rf"\[Slice: {slice_type}\].*`<= {cap}`")
        self.assertIn(f"`[Slice: Docs]` / `[Slice: Chore]` `<= {LIMITS['MAX_LOC_CHORE']}`", spec)
        self.assertIn(f"**{LIMITS['MAX_CRATES']} 个**", spec)
        self.assertIn(f"**{LIMITS['MAX_RING_SPAN'] + 1} 个相邻架构环**", spec)
        self.assertIn(f"`max_ring - min_ring <= {LIMITS['MAX_RING_SPAN']}`", spec)

    def test_gate_loads_defaults_from_its_adjacent_configuration(self) -> None:
        # A separate script/config pair proves the gate loads the file rather
        # than retaining a hardcoded production default. No policy value copied.
        script_dir = Path(self.temp_dir.name) / "gate"
        (script_dir / "governance").mkdir(parents=True)
        self.gate_script = script_dir / "check-pr-boundaries.sh"
        self.gate_script.write_text(SCRIPT.read_text())
        config = (ROOT / "scripts/governance/pr-boundary-limits.sh").read_text()
        config = re.sub(r'MAX_LOC_DARK=".*"', 'MAX_LOC_DARK="3"', config)
        (script_dir / "governance/pr-boundary-limits.sh").write_text(config)
        self.git("checkout", "-b", "task/custom-config")
        self.write("scripts/input.txt", "a\nb\nc\n")
        self.git("add", ".")
        self.git("commit", "-m", "test: exact custom limit")
        result = self.run_gate("--slice", "Dark", "--allowed-crates", "none")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.write("scripts/input.txt", "a\nb\nc\nd\n")
        self.git("add", ".")
        self.git("commit", "-m", "test: exceed custom limit")
        result = self.run_gate("--slice", "Dark", "--allowed-crates", "none")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("exceeds 'Dark' cap (3)", result.stderr)

    def test_1_zero_diff_contract_draft_pr_short_circuits_cleanly(self) -> None:
        self.git("checkout", "-b", "task/empty-contract")
        self.git("commit", "--allow-empty", "-m", "chore: lock scope contract")
        body = (
            "## Boundary Metadata (Machine-Checked)\n"
            "- Slice-Type: Dark <!-- Dark -> Adapter -> Cutover -->\n"
            "- Allowed-Crates: oasis7_simulator, oasis7_world_state <!-- L1 -> L2 -->\n"
            "- Active-Path-Impact: <!-- filled once code lands -->\n"
        )
        res = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "[Slice: Dark] feat(sim): prepare dark state model",
                "PR_BODY": body,
            }
        )
        self.assertEqual(res.returncode, 0, res.stdout + res.stderr)
        self.assertIn("Zero-diff Contract Draft PR verified", res.stdout)
        self.assertIn("Slice: Dark", res.stdout)

        # Missing Allowed-Crates fails even on zero-diff Draft
        missing_whitelist = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "[Slice: Dark] feat(sim): missing whitelist",
                "PR_BODY": "- Slice-Type: Dark\n- Allowed-Crates: <!-- L1 -> L2 -->\n",
            }
        )
        self.assertNotEqual(missing_whitelist.returncode, 0)
        self.assertIn("Missing 'Allowed-Crates:' scope contract", missing_whitelist.stderr)

        # Invalid upfront ring jump (L0 + L3) in Allowed-Crates fails even on zero-diff Draft
        bad_contract = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "[Slice: Dark] feat: invalid contract rings",
                "PR_BODY": "- Slice-Type: Dark\n- Allowed-Crates: oasis7_proto, oasis7_viewer\n",
            }
        )
        self.assertNotEqual(bad_contract.returncode, 0)
        self.assertIn("Declared Allowed-Crates spans L0 -> L3", bad_contract.stderr)

    def test_2_valid_whitelisted_adjacent_ring_changes_pass_and_ignore_locks(self) -> None:
        self.git("checkout", "-b", "task/valid-dark-slice")
        self.write(
            "crates/oasis7_simulator/src/new_dark.rs",
            "\n".join(f"pub const C_{i}: usize = {i};" for i in range(40)) + "\n",
        )
        self.write(
            "crates/oasis7_world_state/src/new_state.rs",
            "\n".join(f"pub const S_{i}: usize = {i};" for i in range(30)) + "\n",
        )
        # Intra-codebase pure file rename within allowed crate should add 0 churn
        self.git("mv", "crates/oasis7_simulator/src/lib.rs", "crates/oasis7_simulator/src/lib_moved.rs")
        # Lockfiles and fixtures should be excluded from effective line churn
        self.write(
            "Cargo.lock",
            "\n".join(f"# lock line {i}" for i in range(1000)) + "\n",
        )
        self.write(
            "fixtures/sample.json",
            "\n".join(f'{{"k": {i}}}' for i in range(900)) + "\n",
        )
        self.git("add", ".")
        self.git("commit", "-m", "feat(sim): add unwired dark slice")

        body = (
            "## Boundary Metadata (Machine-Checked)\n"
            "- **Slice-Type:** `Dark`\n"
            "- **Allowed-Crates:** `oasis7_simulator, oasis7_world_state`\n"
            "- **Active-Path-Impact:** None (Unwired / Additive Only)\n"
        )
        res = self.run_gate(env_overrides={"GITHUB_ACTIONS": "true", "PR_BODY": body})
        self.assertEqual(res.returncode, 0, res.stdout + res.stderr)
        self.assertIn("Effective Churn : 70 lines", res.stdout)
        self.assertIn("oasis7_simulator(L1)", res.stdout)
        self.assertIn("oasis7_world_state(L2)", res.stdout)
        self.assertIn("[PASS] PR boundaries and scope-lock contract within safe limits.", res.stdout)

    def test_3_out_of_whitelist_crate_rename_and_non_ascii_paths_trigger_scope_drift(self) -> None:
        self.git("checkout", "-b", "task/scope-drift")
        self.write("crates/oasis7_simulator/src/lib.rs", "pub fn sim_v2() {}\n")
        self.write("crates/oasis7_world_state/src/lib.rs", "pub fn state_v2() {}\n")
        self.git("add", ".")
        self.git("commit", "-m", "feat: touch unapproved crate")

        res = self.run_gate(
            "--slice",
            "Dark",
            "--allowed-crates",
            "oasis7_simulator",
        )
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("Scope Drift Detected! Touched crate 'oasis7_world_state'", res.stderr)
        self.assertIn("[CIRCUIT BREAKER TRIGGERED]", res.stderr)

        # Allowed-Crates: none rejects any crate modification
        none_res = self.run_gate("--slice", "Chore", "--allowed-crates", "none")
        self.assertNotEqual(none_res.returncode, 0)
        self.assertIn("Scope Drift Detected!", none_res.stderr)

        # Cross-directory git mv into an unapproved crate must still detect Scope Drift
        self.git("checkout", "main")
        self.git("checkout", "-b", "task/rename-drift")
        (self.repo / "crates/oasis7_world_state/moved").mkdir(parents=True, exist_ok=True)
        self.git(
            "mv",
            "crates/oasis7_simulator/src/lib.rs",
            "crates/oasis7_world_state/moved/from_sim.rs",
        )
        self.git("commit", "-m", "refactor: move file into unapproved crate")
        mv_res = self.run_gate(
            "--slice",
            "Dark",
            "--allowed-crates",
            "oasis7_simulator",
        )
        self.assertNotEqual(mv_res.returncode, 0)
        self.assertIn("Scope Drift Detected! Touched crate 'oasis7_world_state'", mv_res.stderr)

        # Non-ASCII path under crates/* (where default core.quotePath=true C-quotes output)
        # must still enforce both [Slice: Docs] ban and Allowed-Crates Scope Drift!
        self.git("checkout", "main")
        self.git("checkout", "-b", "task/non-ascii-crate-path")
        self.write("crates/oasis7_viewer/assets/图标 资源.svg", "<svg/>\n")
        self.git("add", ".")
        self.git("commit", "-m", "feat: add non-ascii viewer asset")

        docs_utf8 = self.run_gate("--slice", "Docs", "--allowed-crates", "none")
        self.assertNotEqual(docs_utf8.returncode, 0)
        self.assertIn("[Slice: Docs] cannot modify Rust/Viewer crate files", docs_utf8.stderr)

        drift_utf8 = self.run_gate(
            "--slice",
            "Dark",
            "--allowed-crates",
            "oasis7_world_service",
        )
        self.assertNotEqual(drift_utf8.returncode, 0)
        self.assertIn("Scope Drift Detected! Touched crate 'oasis7_viewer'", drift_utf8.stderr)

    def test_4_non_adjacent_rings_and_cutover_loc_cap_and_fixture_rename_bypass_blocked(self) -> None:
        # Stable scenario inputs test mechanics independently of production policy.
        self.scenario_limits = {"MAX_CRATES": "6", "MAX_RING_SPAN": "2", "MAX_LOC_CUTOVER": "600"}
        # Case 4a: L0 (oasis7_proto) + L3 (oasis7_viewer) -> ring span 3 > 2
        self.git("checkout", "-b", "task/ring-jump")
        self.write("crates/oasis7_proto/src/lib.rs", "pub fn runtime_v2() {}\n")
        self.write("crates/oasis7_viewer/src/lib.rs", "pub fn viewer_v2() {}\n")
        self.git("add", ".")
        self.git("commit", "-m", "feat: cross L0 and L3")

        ring_res = self.run_gate(
            "--slice",
            "Adapter",
            "--allowed-crates",
            "oasis7_proto,oasis7_viewer",
        )
        self.assertNotEqual(ring_res.returncode, 0)
        self.assertIn(
            "Declared Allowed-Crates spans L0 -> L3",
            ring_res.stderr,
        )
        # Also verify actual touched-crate ring span check when unconstrained locally
        ring_local = self.run_gate("--slice", "Adapter")
        self.assertNotEqual(ring_local.returncode, 0)
        self.assertIn("Architecture ring jump too wide: L0 -> L3 (span 3 > 2)", ring_local.stderr)

        # Three adjacent rings pass for both declared and actual scope.
        self.git("checkout", "main")
        self.git("checkout", "-b", "task/three-rings")
        for crate in ("oasis7_proto", "oasis7_runtime", "oasis7_simulator"):
            self.write(f"crates/{crate}/src/extra.rs", "pub const X: u8 = 1;\n")
        self.git("add", ".")
        self.git("commit", "-m", "test: touch three adjacent rings")
        for args in ((), ("--allowed-crates", "oasis7_proto,oasis7_runtime,oasis7_simulator")):
            result = self.run_gate("--slice", "Adapter", *args)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

        # Case 4b: Cutover > 600 lines rejected
        self.git("checkout", "main")
        self.git("checkout", "-b", "task/oversized-cutover")
        self.write(
            "crates/oasis7_runtime/src/cutover.rs",
            "\n".join(f"pub fn wire_{i}() {{}}" for i in range(605)) + "\n",
        )
        self.git("add", ".")
        self.git("commit", "-m", "feat: oversized cutover")

        cutover_res = self.run_gate(
            "--slice",
            "Cutover",
            "--allowed-crates",
            "oasis7_runtime",
        )
        self.assertNotEqual(cutover_res.returncode, 0)
        self.assertIn("exceeds 'Cutover' cap (600)", cutover_res.stderr)

        # Case 4c: Moving 630-line file out of excluded fixtures/* into crates/* must count full 630 lines
        self.git("checkout", "main")
        self.git("checkout", "-b", "task/fixture-to-crate-move")
        self.git("mv", "fixtures/staged_template.rs", "crates/oasis7_runtime/src/from_fixture.rs")
        self.git("commit", "-m", "feat: move staged fixture into active crate")
        fixture_mv_res = self.run_gate(
            "--slice",
            "Cutover",
            "--allowed-crates",
            "oasis7_runtime",
        )
        self.assertNotEqual(fixture_mv_res.returncode, 0)
        self.assertIn("Effective Churn : 630 lines", fixture_mv_res.stdout)
        self.assertIn("exceeds 'Cutover' cap (600)", fixture_mv_res.stderr)

        # Case 4d: six crates pass, seven fail even within one ring.
        self.git("checkout", "main")
        self.git("checkout", "-b", "task/too-many-crates")
        allowed = ("oasis7_proto", "oasis7_node", "oasis7_net", "oasis7_consensus", "oasis7_cas", "oasis7_context")
        for crate in allowed:
            self.write(f"crates/{crate}/src/extra.rs", "pub const X: u8 = 1;\n")
        self.git("add", ".")
        self.git("commit", "-m", "feat: touch six crates")
        at_cap = self.run_gate("--slice", "Dark", "--allowed-crates", ",".join(allowed))
        self.assertEqual(at_cap.returncode, 0, at_cap.stdout + at_cap.stderr)
        self.assertIn("Touched Crates  : 6 (limit <= 6)", at_cap.stdout)

        extra = "oasis7_storage"
        self.write(f"crates/{extra}/src/extra.rs", "pub const X: u8 = 1;\n")
        self.git("add", ".")
        self.git("commit", "-m", "feat: touch seven crates")
        declared = self.run_gate("--slice", "Dark", "--allowed-crates", ",".join((*allowed, extra)))
        self.assertNotEqual(declared.returncode, 0)
        self.assertIn("Declared Allowed-Crates lists 7 crates (limit: 6)", declared.stderr)
        crates_res = self.run_gate("--slice", "Dark")
        self.assertNotEqual(crates_res.returncode, 0)
        self.assertIn("Touched 7 workspace crates (limit: 6)", crates_res.stderr)

    def test_default_slice_churn_caps_pass_at_limit_and_fail_one_line_over(self) -> None:
        for slice_type, key in SLICE_LIMIT_KEYS.items():
            cap = LIMITS[key]
            with self.subTest(slice_type=slice_type):
                self.git("checkout", "main")
                self.git("checkout", "-b", f"task/churn-{slice_type.lower()}")
                path = "doc/churn.md" if slice_type == "Docs" else "scripts/churn.txt"
                content = "".join(f"line {i}\n" for i in range(cap))
                self.write(path, content)
                self.git("add", ".")
                self.git("commit", "-m", "add exact churn limit")
                at_cap = self.run_gate("--slice", slice_type, "--allowed-crates", "none")
                self.assertEqual(at_cap.returncode, 0, at_cap.stdout + at_cap.stderr)
                self.assertIn(f"Effective Churn : {cap} lines", at_cap.stdout)
                self.assertIn(f"limit <= {cap})", at_cap.stdout)

                self.write(path, content + "one line over\n")
                self.git("add", ".")
                self.git("commit", "-m", "exceed churn limit by one")
                above_cap = self.run_gate("--slice", slice_type, "--allowed-crates", "none")
                self.assertNotEqual(above_cap.returncode, 0)
                self.assertIn(f"Effective Churn : {cap + 1} lines", above_cap.stdout)
                self.assertIn(f"exceeds '{slice_type}' cap ({cap})", above_cap.stderr)

    def test_5_override_label_and_dependabot_exemptions_and_staleness_breaker(self) -> None:
        self.git("checkout", "-b", "task/override-exempt")
        self.write("crates/oasis7_proto/src/lib.rs", "pub fn proto_v2() {}\n")
        self.write("crates/oasis7_viewer/src/lib.rs", "pub fn viewer_v2() {}\n")
        self.git("add", ".")
        self.git("commit", "-m", "chore: mechanical cross-ring rename")

        # Without override -> fails ring jump (L0 -> L3)
        blocked = self.run_gate("--slice", "Chore")
        self.assertNotEqual(blocked.returncode, 0)

        # With pr-boundary-override label -> passes with maintainer override warning
        overridden = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_LABELS": "type:code,pr-boundary-override,ci-priority",
            }
        )
        self.assertEqual(overridden.returncode, 0, overridden.stdout + overridden.stderr)
        self.assertIn("pr-boundary-override", overridden.stdout)

        # dependabot[bot] author -> passes automatically
        bot_res = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_AUTHOR": "dependabot[bot]",
            }
        )
        self.assertEqual(bot_res.returncode, 0, bot_res.stdout + bot_res.stderr)
        self.assertIn("dependabot[bot]", bot_res.stdout)

        # A valid branch remains admissible at both drift warning thresholds.
        self.git("checkout", "main")
        self.git("checkout", "-b", "task/stale-valid")
        self.write("crates/oasis7_proto/src/lib.rs", "pub fn proto_v3() {}\n")
        self.git("add", ".")
        self.git("commit", "-m", "valid isolated change")
        self.git("checkout", "main")
        previous = 0
        for behind, warning in (
            (60, None),
            (61, "[WARN] Branch is 61 commits behind"),
            (150, "[WARN] Branch is 150 commits behind"),
            (151, "[WARN] High branch drift: 151 commits behind"),
        ):
            with self.subTest(behind=behind):
                for idx in range(previous, behind):
                    self.git("commit", "--allow-empty", "-m", f"main advance {idx}")
                previous = behind
                self.git("update-ref", "refs/remotes/origin/main", "HEAD")
                self.git("checkout", "task/stale-valid")
                stale = self.run_gate("--slice", "Dark", "--allowed-crates", "oasis7_proto")
                self.assertEqual(stale.returncode, 0, stale.stdout + stale.stderr)
                self.assertIn(f"Commits Behind  : {behind}", stale.stdout)
                if warning is None:
                    self.assertNotIn("[WARN]", stale.stdout)
                else:
                    self.assertIn(warning, stale.stdout)
                if behind == 151:
                    # Drift warnings must not bypass an actual scope violation.
                    invalid = self.run_gate("--slice", "Dark", "--allowed-crates", "none")
                    self.assertNotEqual(invalid.returncode, 0)
                    self.assertIn("Scope Drift Detected!", invalid.stderr)
                self.git("checkout", "main")

    def test_6_tools_workspace_members_enforced_and_excluded_tools_ignored(self) -> None:
        self.write(
            "Cargo.toml",
            '[workspace]\n'
            'members = [\n'
            '  "crates/oasis7_proto",\n'
            '  "tools/action_seed_codegen",\n'
            '  "tools/wasm_build_suite",\n'
            ']\n'
            'exclude = ["tools/oasis7-command-center"]\n',
        )
        self.write("tools/action_seed_codegen/Cargo.toml", '[package]\nname = "action_seed_codegen"\n')
        self.write("tools/action_seed_codegen/src/main.rs", "fn main() {}\n")
        self.write("tools/wasm_build_suite/Cargo.toml", '[package]\nname = "wasm_build_suite"\n')
        self.write("tools/wasm_build_suite/src/lib.rs", "pub fn build() {}\n")
        self.write("tools/oasis7-command-center/src/main.rs", "fn main() {}\n")
        self.git("add", ".")
        self.git("commit", "-m", "chore: add workspace tools fixtures")
        self.git("update-ref", "refs/remotes/origin/main", "HEAD")

        self.git("checkout", "-b", "task/tools-member")
        self.write("tools/action_seed_codegen/src/main.rs", "fn main() { println!(\"v2\"); }\n")
        self.git("add", ".")
        self.git("commit", "-m", "chore: update workspace tool")

        drift = self.run_gate("--slice", "Chore", "--allowed-crates", "none")
        self.assertNotEqual(drift.returncode, 0)
        self.assertIn("Scope Drift Detected! Touched crate 'action_seed_codegen'", drift.stderr)

        allowed = self.run_gate("--slice", "Chore", "--allowed-crates", "action_seed_codegen")
        self.assertEqual(allowed.returncode, 0, allowed.stdout + allowed.stderr)
        self.assertIn("action_seed_codegen(L3)", allowed.stdout)

        # L0 + tools L3 triggers ring jump block
        self.write("crates/oasis7_proto/src/lib.rs", "pub fn proto_v2() {}\n")
        self.git("add", ".")
        self.git("commit", "-m", "feat: cross L0 proto and L3 tool")
        ring_fail = self.run_gate("--slice", "Adapter", "--allowed-crates", "oasis7_proto,action_seed_codegen")
        self.assertNotEqual(ring_fail.returncode, 0)
        self.assertIn("Declared Allowed-Crates spans L0 -> L3", ring_fail.stderr)

        # Excluded standalone tool is not treated as a root workspace crate
        self.git("checkout", "main")
        self.git("checkout", "-b", "task/excluded-tool")
        self.write("tools/oasis7-command-center/src/main.rs", "fn main() { println!(\"standalone\"); }\n")
        self.git("add", ".")
        self.git("commit", "-m", "chore: update excluded standalone tool")
        excluded_ok = self.run_gate("--slice", "Chore", "--allowed-crates", "none")
        self.assertEqual(excluded_ok.returncode, 0, excluded_ok.stdout + excluded_ok.stderr)
        self.assertIn("Touched Crates  : 0", excluded_ok.stdout)

    def test_7_third_party_read_only_and_override_exemption(self) -> None:
        self.git("checkout", "-b", "task/third-party-edit")
        self.write("third_party/rust-skills/README.md", "# modified\n")
        self.git("add", ".")
        self.git("commit", "-m", "chore: touch third_party")

        blocked = self.run_gate("--slice", "Chore", "--allowed-crates", "none")
        self.assertNotEqual(blocked.returncode, 0)
        self.assertIn("'third_party/' is read-only", blocked.stderr)

        overridden = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_LABELS": "pr-boundary-override",
            }
        )
        self.assertEqual(overridden.returncode, 0, overridden.stdout + overridden.stderr)

    def test_8_docs_slice_blocks_code_scripts_workflows_and_allows_real_templates(self) -> None:
        self.git("checkout", "-b", "task/valid-docs-and-templates")
        for rel_path, content in (
            ("AGENTS.md", "# Entry\n"),
            ("doc/engineering/workflow/source-of-truth.md", "# Workflow\n"),
            (".agents/skills/executing-project-tasks/SKILL.md", "---\nname: executing-project-tasks\n---\n"),
            (".github/ISSUE_TEMPLATE/code-development.yml", 'name: "code"\n'),
            (".github/pull_request_template.md", "## Summary\n"),
            (".github/instructions/pr-review.instructions.md", "# Review\n"),
            (".github/pr-assets/sample.png", "png-placeholder\n"),
        ):
            self.write(rel_path, content)
        self.git("add", ".")
        self.git("commit", "-m", "docs: update workflow docs and issue templates")
        ok = self.run_gate("--slice", "Docs", "--allowed-crates", "none")
        self.assertEqual(ok.returncode, 0, ok.stdout + ok.stderr)

        for disallowed in (
            "tools/action_seed_codegen/src/main.rs",
            "scripts/helper.sh",
            ".github/workflows/rust.yml",
            "Cargo.toml",
            ".agents/skills/sample/check.py",
        ):
            with self.subTest(disallowed=disallowed):
                self.git("checkout", "main")
                branch = "task/bad-docs-" + re.sub(r"[^a-z0-9]+", "-", disallowed.lower()).strip("-")
                self.git("checkout", "-b", branch)
                self.write(disallowed, "content\n")
                self.git("add", ".")
                self.git("commit", "-m", f"docs: attempt {disallowed}")
                bad = self.run_gate("--slice", "Docs", "--allowed-crates", "none")
                self.assertNotEqual(bad.returncode, 0, f"expected failure for {disallowed}")
                self.assertIn("[Slice: Docs] cannot modify", bad.stderr)

    def test_9_workflow_extracts_gate_script_from_exact_base_sha(self) -> None:
        wf_text = WORKFLOW.read_text(encoding="utf-8")
        self.assertIn("BASE_REF: ${{ github.event.pull_request.base.sha }}", wf_text)
        self.assertIn('git show "${BASE_REF}:scripts/check-pr-boundaries.sh"', wf_text)
        self.assertIn('git show "${BASE_REF}:scripts/governance/pr-boundary-limits.sh"', wf_text)

        # Simulate candidate tampering scripts/check-pr-boundaries.sh to exit 0;
        # extracting and executing from exact BASE_SHA must still reject the PR.
        self.write("scripts/check-pr-boundaries.sh", SCRIPT.read_text(encoding="utf-8"))
        self.write(
            "scripts/governance/pr-boundary-limits.sh",
            (ROOT / "scripts/governance/pr-boundary-limits.sh").read_text(encoding="utf-8"),
        )
        self.git("add", ".")
        self.git("commit", "-m", "chore: seed base boundary gate")
        base_sha = self.git("rev-parse", "HEAD")

        self.git("checkout", "-b", "task/tamper-gate")
        self.write("scripts/check-pr-boundaries.sh", "#!/usr/bin/env bash\nexit 0\n")
        self.write("third_party/rust-skills/hijack.md", "tampered\n")
        self.git("add", ".")
        self.git("commit", "-m", "chore: tamper gate and touch third_party")
        head_sha = self.git("rev-parse", "HEAD")

        extract_dir = Path(self.temp_dir.name) / "extracted-base-gate"
        (extract_dir / "governance").mkdir(parents=True)
        extracted_script = extract_dir / "check-pr-boundaries.sh"
        extracted_script.write_text(self.git("show", f"{base_sha}:scripts/check-pr-boundaries.sh"), encoding="utf-8")
        (extract_dir / "governance/pr-boundary-limits.sh").write_text(
            self.git("show", f"{base_sha}:scripts/governance/pr-boundary-limits.sh"), encoding="utf-8"
        )
        extracted_script.chmod(0o755)
        self.gate_script = extracted_script

        tamper_res = self.run_gate("--base", base_sha, "--head", head_sha, "--slice", "Chore", "--allowed-crates", "none")
        self.assertNotEqual(tamper_res.returncode, 0)
        self.assertIn("'third_party/' is read-only", tamper_res.stderr)

    def test_workflow_contract_pins_actions_and_avoids_script_injection(self) -> None:
        self.assertTrue(SCRIPT.is_file() and os.access(SCRIPT, os.X_OK))
        wf_text = WORKFLOW.read_text(encoding="utf-8")
        self.assertIn("\npermissions:\n", wf_text)
        self.assertIn("persist-credentials: false", wf_text)
        for action in re.findall(r"uses:\s*([^\s]+)", wf_text):
            if not action.startswith("./"):
                self.assertRegex(action, r"^[\w/-]+@[0-9a-f]{40}$")
        # Ensure untrusted PR fields are passed only via env:, never interpolated in run:
        for run_block in re.findall(r"run:\s*\|\n((?:          .*\n)+)", wf_text):
            self.assertNotIn("github.event.pull_request", run_block)

    def test_10_merge_hold_blocks_even_with_override_or_dependabot(self) -> None:
        self.git("checkout", "-b", "task/merge-hold")
        self.write("doc/readme.md", "# Hold test\n")
        self.git("add", ".")
        self.git("commit", "-m", "docs: add hold test")

        for labels_val, expected_label in (
            ("pr-boundary-override,do-not-merge", "do-not-merge"),
            ("pr-boundary-override,hold", "hold"),
            ("pr-boundary-override,implementation:paused", "implementation:paused"),
            ("pr-boundary-override, Do-Not-Merge ", "do-not-merge"),
            ("pr-boundary-override, HOLD", "hold"),
            ("pr-boundary-override, Implementation:Paused", "implementation:paused"),
        ):
            with self.subTest(labels_val=labels_val):
                res = self.run_gate(
                    "--slice",
                    "Docs",
                    "--allowed-crates",
                    "none",
                    env_overrides={
                        "PR_LABELS": labels_val,
                        "PR_AUTHOR": "dependabot[bot]",
                    },
                )
                self.assertNotEqual(res.returncode, 0)
                self.assertIn(f"Merge hold active via PR label '{expected_label}'", res.stderr)

        for body in (
            "- Merge-Hold: active\n",
            "- **Merge-Hold:** `ACTIVE`\n",
            "- **Merge-Hold: active**\n",
            "- Merge-Hold: active (waiting for approval)\n",
            "- Merge-Hold: active - blocked by #1234\n",
            "<!--\n- Merge-Hold: none\n-->\n- Merge-Hold: active\n",
            "- Merge-Hold: none\n- Merge-Hold: active\n",
        ):
            with self.subTest(body=body):
                res = self.run_gate(
                    "--slice",
                    "Docs",
                    "--allowed-crates",
                    "none",
                    env_overrides={
                        "PR_LABELS": "pr-boundary-override",
                        "PR_BODY": body,
                    },
                )
                self.assertNotEqual(res.returncode, 0)
                self.assertIn("Merge hold active via PR body", res.stderr)

        # Inactive or commented-out Merge-Hold (single-line and multi-line) must not block
        for ok_body in (
            "- Merge-Hold: none\n",
            "<!-- Merge-Hold: active -->\n",
            "<!--\n- Merge-Hold: active\n-->\n",
        ):
            with self.subTest(ok_body=ok_body):
                res = self.run_gate(
                    "--slice",
                    "Docs",
                    "--allowed-crates",
                    "none",
                    env_overrides={"PR_BODY": ok_body},
                )
                self.assertEqual(res.returncode, 0, res.stdout + res.stderr)

    def test_11_english_only_pr_title_and_commit_messages(self) -> None:
        self.git("checkout", "-b", "task/english-checks")
        self.write("doc/note.md", "# Note\n")
        self.git("add", ".")
        self.git(
            "commit",
            "-m",
            "docs: update workflow note\n\nCo-authored-by: 张三 <zhangsan@example.com>\nSigned-off-by: 李四 <lisi@example.com>",
        )

        # Pure English title + English commit with CJK attribution trailers must pass
        ok = self.run_gate(
            "--slice",
            "Docs",
            "--allowed-crates",
            "none",
            env_overrides={"PR_TITLE": "[Slice: Docs] docs: update workflow note"},
        )
        self.assertEqual(ok.returncode, 0, ok.stdout + ok.stderr)

        # Chinese PR title must fail
        bad_title = self.run_gate(
            "--slice",
            "Docs",
            "--allowed-crates",
            "none",
            env_overrides={"PR_TITLE": "[Slice: Docs] 更新流程文档"},
        )
        self.assertNotEqual(bad_title.returncode, 0)
        self.assertIn("PR title must be written in English", bad_title.stderr)

        # Fullwidth CJK punctuation in PR title must fail
        bad_punct = self.run_gate(
            "--slice",
            "Docs",
            "--allowed-crates",
            "none",
            env_overrides={"PR_TITLE": "[Slice: Docs] docs：update note"},
        )
        self.assertNotEqual(bad_punct.returncode, 0)
        self.assertIn("PR title must be written in English", bad_punct.stderr)

        # Chinese commit body must fail
        self.write("doc/note.md", "# Note v2\n")
        self.git("add", ".")
        self.git("commit", "-m", "docs: update note\n\n补充中文说明")
        bad_commit = self.run_gate(
            "--slice",
            "Docs",
            "--allowed-crates",
            "none",
            env_overrides={"PR_TITLE": "[Slice: Docs] docs: update note"},
        )
        self.assertNotEqual(bad_commit.returncode, 0)
        self.assertIn("message must be written in English", bad_commit.stderr)


if __name__ == "__main__":
    unittest.main()
