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
            "OASIS7_CI_CONTROL_PLANE_LOCK_MODE",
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


import hashlib as _hashlib  # noqa: E402
import json as _json  # noqa: E402
import sys as _sys  # noqa: E402

_GOVERNANCE_DIR = str(ROOT / "scripts/governance")
if _GOVERNANCE_DIR not in _sys.path:
    _sys.path.insert(0, _GOVERNANCE_DIR)

from ci_admission import (  # noqa: E402
    admit_release,
    compute_manifest_sha256,
    compute_source_tree_sha256,
    scan_for_compiled_binaries,
    verify_step_a,
    verify_step_b,
    verify_step_c,
    verify_step_d,
)


_PINNED_CHECKOUT = "actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1"
_PINNED_RUST_CACHE = "Swatinem/rust-cache@d1527c8f67ef9af357290475d4af4b0fab8f12e0"
_IMAGE_RUNTIME = "ghcr.io/nil-studio/oasis7/ci-runtime@sha256:" + ("1" * 64)
_IMAGE_BUILD = "ghcr.io/nil-studio/oasis7/ci-rust-build@sha256:" + ("2" * 64)


def _sample_rust_yml(*, version_tag: str = "v1") -> str:
    return (
        f"# version: {version_tag}\n"
        "name: Rust\n"
        "on:\n"
        "  pull_request:\n"
        "    branches: [\"main\"]\n"
        "permissions:\n"
        "  contents: read\n"
        "cache-mode: read\n"
        "jobs:\n"
        "  select:\n"
        "    runs-on: ubuntu-24.04\n"
        "    permissions:\n"
        "      contents: read\n"
        "    container:\n"
        f"      image: {_IMAGE_RUNTIME}\n"
        "      options: --user 1001:1001\n"
        "    steps:\n"
        f"      - uses: {_PINNED_CHECKOUT}\n"
        "      - id: select\n"
        "        env:\n"
        "          BASE_SHA: ${{ github.event.pull_request.base.sha || github.event.before }}\n"
        "          SOURCE_SHA: ${{ github.event.pull_request.head.sha || github.sha }}\n"
        "        run: |\n"
        "          policy_sha=\"$BASE_SHA\"\n"
        "          echo \"policy_sha=$policy_sha\"\n"
        "  build:\n"
        "    runs-on: ubuntu-24.04\n"
        "    cache-mode: read\n"
        "    container:\n"
        f"      image: {_IMAGE_BUILD}\n"
        "      options: --user 1001:1001 --init\n"
        "    steps:\n"
        "      - uses: ./.github/actions/setup-linux-mold\n"
        f"      - uses: {_PINNED_RUST_CACHE}\n"
        "        with:\n"
        "          save-if: false\n"
        "  required-gate:\n"
        "    needs: [select, build]\n"
        "    runs-on: ubuntu-24.04\n"
        "    permissions:\n"
        "      contents: read\n"
        "    container:\n"
        f"      image: {_IMAGE_RUNTIME}\n"
        "      options: --user 1001:1001\n"
        "    steps:\n"
        "      - run: echo ok\n"
    )


def _sample_rust_full_yml(*, version_tag: str = "v1") -> str:
    return (
        f"# version: {version_tag}\n"
        "name: Rust Full\n"
        "on:\n"
        "  schedule:\n"
        "    - cron: \"17 * * * *\"\n"
        "  workflow_dispatch:\n"
        "    inputs:\n"
        "      run_mode:\n"
        "        default: full\n"
        "permissions:\n"
        "  contents: read\n"
        "cache-mode: read\n"
        "jobs:\n"
        "  select:\n"
        "    runs-on: ubuntu-24.04\n"
        "    permissions:\n"
        "      contents: read\n"
        "    container:\n"
        f"      image: {_IMAGE_RUNTIME}\n"
        "      options: --user 1001:1001\n"
        "    steps:\n"
        f"      - uses: {_PINNED_CHECKOUT}\n"
        "      - id: select\n"
        "        env:\n"
        "          BASE_SHA: ${{ github.event.pull_request.base.sha || github.event.before }}\n"
        "          WORKFLOW_SHA: ${{ github.workflow_sha }}\n"
        "        run: |\n"
        "          policy_sha=\"$(git rev-parse --verify \"${WORKFLOW_SHA}^{commit}\")\"\n"
        "  candidate-full-regression:\n"
        "    runs-on: ubuntu-24.04\n"
        "    cache-mode: read\n"
        "    container:\n"
        f"      image: {_IMAGE_BUILD}\n"
        "      options: --user 1001:1001 --init\n"
        "    steps:\n"
        f"      - uses: {_PINNED_RUST_CACHE}\n"
        "        with:\n"
        "          save-if: false\n"
        "  explicit-full-gate:\n"
        "    needs: [select, candidate-full-regression]\n"
        "    runs-on: ubuntu-24.04\n"
        "    permissions:\n"
        "      contents: read\n"
        "    container:\n"
        f"      image: {_IMAGE_RUNTIME}\n"
        "      options: --user 1001:1001\n"
        "    steps:\n"
        "      - run: echo ok\n"
    )


def _valid_receipt() -> dict:
    return {
        "replay_audit": {
            "status": "passed",
            "total_samples": 7,
            "passed_samples": 7,
            "incomplete_coverage_samples": 0,
            "failed_samples": 0,
            "coverage_regressions": [],
        },
        "candidate_full_status": "passed",
        "independent_review_approved": True,
    }


class CiReleaseBoundaryAndAdmissionTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp_dir = tempfile.TemporaryDirectory()
        self.repo = Path(self.temp_dir.name) / "repo"
        self.repo.mkdir()
        self.git("init", "-b", "main")
        self.git("config", "user.name", "Test User")
        self.git("config", "user.email", "test@example.com")
        self.write("README.md", "# Oasis7 Fixture\n")
        self.write("crates/oasis7_proto/src/lib.rs", "pub fn proto_v1() {}\n")
        self.write("third_party/rust-skills/README.md", "# skills\n")
        self.write("scripts/check-pr-boundaries.sh", SCRIPT.read_text(encoding="utf-8"))
        self.write(
            "scripts/governance/pr-boundary-limits.sh",
            (ROOT / "scripts/governance/pr-boundary-limits.sh").read_text(encoding="utf-8"),
        )
        self.write(
            "scripts/governance/ci_admission/release_admission.py",
            (ROOT / "scripts/governance/ci_admission/release_admission.py").read_text(encoding="utf-8"),
        )
        self.write(".github/workflows/pr-boundary-gate.yml", WORKFLOW.read_text(encoding="utf-8"))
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

    def write(self, rel_path: str, content: str) -> Path:
        target = self.repo / rel_path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")
        return target

    def write_bytes(self, rel_path: str, content: bytes) -> Path:
        target = self.repo / rel_path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(content)
        return target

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
            "MAX_LOC_CI_RELEASE",
            "OASIS7_CI_CONTROL_PLANE_LOCK_MODE",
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

    def _seed_python_v0_repo(
        self,
        *,
        version: str = "0.9.0",
        rust_yml: str | None = None,
        rust_full_yml: str | None = None,
    ) -> dict[str, str]:
        rust_text = rust_yml if rust_yml is not None else _sample_rust_yml(version_tag=version)
        full_text = rust_full_yml if rust_full_yml is not None else _sample_rust_full_yml(version_tag=version)
        self.write(".github/workflows/rust.yml", rust_text)
        self.write(".github/workflows/rust-full.yml", full_text)
        s1 = self.write("scripts/plan-rust-required-scope.py", "def plan(): return 'v0'\n")
        s2 = self.write("scripts/ci-full-result.py", "def full(): return 'v0'\n")
        self.write(
            "ci/policy.toml",
            f'ci_version = "{version}"\n'
            'carrier_kind = "python-v0"\n\n'
            "[images]\n"
            f'ci_runtime = "{_IMAGE_RUNTIME}"\n'
            f'ci_rust_build = "{_IMAGE_BUILD}"\n',
        )
        manifest: dict = {
            "ci_version": version,
            "carrier_kind": "python-v0",
            "entrypoints": {
                "scripts/ci-full-result.py": _hashlib.sha256(s2.read_bytes()).hexdigest(),
                "scripts/plan-rust-required-scope.py": _hashlib.sha256(s1.read_bytes()).hexdigest(),
            },
        }
        manifest["manifest_sha256"] = compute_manifest_sha256(manifest)
        self.write("third_party/oasis7-ci/RELEASE_MANIFEST.json", _json.dumps(manifest, sort_keys=True, indent=2) + "\n")
        return {
            "rust.yml": _hashlib.sha256(rust_text.encode("utf-8")).hexdigest(),
            "rust-full.yml": _hashlib.sha256(full_text.encode("utf-8")).hexdigest(),
        }

    def _seed_rust_cli_v1_release(
        self,
        *,
        version: str = "1.0.0",
        sandbox_exit_code: int = 0,
    ) -> tuple[Path, dict]:
        pkg_dir = self.repo / "third_party/oasis7-ci"
        if pkg_dir.exists():
            import shutil
            shutil.rmtree(pkg_dir)
        self.write(
            "third_party/oasis7-ci/Cargo.toml",
            '[package]\nname = "oasis7-ci"\nversion = "' + version + '"\nedition = "2021"\n',
        )
        self.write("third_party/oasis7-ci/Cargo.lock", "version = 3\n")
        self.write(
            "third_party/oasis7-ci/.cargo/config.toml",
            '[source.crates-io]\nreplace-with = "vendored-sources"\n\n'
            '[source.vendored-sources]\ndirectory = "vendor"\n',
        )
        self.write("third_party/oasis7-ci/src/main.rs", "fn main() {}\n")

        dep_cargo = self.write(
            "third_party/oasis7-ci/vendor/serde_stub/Cargo.toml",
            '[package]\nname = "serde_stub"\nversion = "0.1.0"\n',
        )
        dep_lib = self.write(
            "third_party/oasis7-ci/vendor/serde_stub/src/lib.rs",
            "pub fn stub() {}\n",
        )
        chk = {
            "package": "a" * 64,
            "files": {
                "Cargo.toml": _hashlib.sha256(dep_cargo.read_bytes()).hexdigest(),
                "src/lib.rs": _hashlib.sha256(dep_lib.read_bytes()).hexdigest(),
            },
        }
        self.write(
            "third_party/oasis7-ci/vendor/serde_stub/.cargo-checksum.json",
            _json.dumps(chk, sort_keys=True) + "\n",
        )

        bin_path = Path(self.temp_dir.name) / f"sandbox/opt/oasis7-ci/{version}/bin/oasis7-ci"
        bin_path.parent.mkdir(parents=True, exist_ok=True)
        bin_path.write_text(
            "#!/usr/bin/env python3\n"
            "import sys\n"
            "assert sys.argv[1:] == ['verify-workflows', '--check']\n"
            f"raise SystemExit({sandbox_exit_code})\n",
            encoding="utf-8",
        )
        bin_path.chmod(0o755)
        bin_sha = _hashlib.sha256(bin_path.read_bytes()).hexdigest()
        tree_sha = compute_source_tree_sha256(pkg_dir)

        manifest = {
            "ci_version": version,
            "carrier_kind": "rust-cli-v1",
            "source_tree_sha256": tree_sha,
            "linux_x86_64_bin_sha256": bin_sha,
        }
        self.write(
            "third_party/oasis7-ci/RELEASE_MANIFEST.json",
            _json.dumps(manifest, sort_keys=True, indent=2) + "\n",
        )
        self.write(
            "ci/policy.toml",
            f'ci_version = "{version}"\n'
            'carrier_kind = "rust-cli-v1"\n\n'
            "[images]\n"
            f'ci_runtime = "{_IMAGE_RUNTIME}"\n'
            f'ci_rust_build = "{_IMAGE_BUILD}"\n',
        )
        self.write(".github/workflows/rust.yml", _sample_rust_yml(version_tag=version))
        self.write(".github/workflows/rust-full.yml", _sample_rust_full_yml(version_tag=version))
        self.write("docker/ci-base/Dockerfile", "FROM ubuntu:24.04\n")
        return bin_path, manifest

    def test_ci_release_boundary_whitelist_and_non_release_third_party_lock(self) -> None:
        self.assertEqual(LIMITS["MAX_LOC_CI_RELEASE"], 4800)

        # Zero-diff CI-Release Draft PR requires Allowed-Crates: none in GITHUB_ACTIONS
        self.git("checkout", "-b", "task/ci-release-draft")
        self.git("commit", "--allow-empty", "-m", "chore: lock CI-Release scope")
        missing_allowed = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "[Slice: CI-Release] chore(ci): draft release",
                "PR_BODY": "- Slice-Type: CI-Release\n",
            }
        )
        self.assertNotEqual(missing_allowed.returncode, 0)
        self.assertIn("Missing 'Allowed-Crates:' scope contract", missing_allowed.stderr)

        bad_allowed = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "[Slice: CI-Release] chore(ci): bad allowed crates",
                "PR_BODY": "- Slice-Type: CI-Release\n- Allowed-Crates: oasis7_proto\n",
            }
        )
        self.assertNotEqual(bad_allowed.returncode, 0)
        self.assertIn("must declare 'Allowed-Crates: none'", bad_allowed.stderr)

        ok_draft = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "[Slice: CI-Release] chore(ci): valid draft",
                "PR_BODY": "- Slice-Type: CI-Release\n- Allowed-Crates: none\n",
            }
        )
        self.assertEqual(ok_draft.returncode, 0, ok_draft.stdout + ok_draft.stderr)
        self.assertIn("Slice: CI-Release", ok_draft.stdout)

        # Valid CI-Release touching ONLY the 5 allowed prefixes/paths passes
        self.git("checkout", "main")
        self.git("checkout", "-b", "task/ci-release-valid")
        self.write("third_party/oasis7-ci/RELEASE_MANIFEST.json", '{"ci_version":"1.0.0"}\n')
        self.write("ci/policy.toml", 'ci_version = "1.0.0"\n')
        self.write("ci/workflows/rust.yml.tmpl", "\n".join(f"# tmpl {i}" for i in range(4900)) + "\n")
        self.write(".github/workflows/rust.yml", "# updated\n")
        self.write(".github/workflows/rust-full.yml", "# updated\n")
        self.write("docker/ci-base/Dockerfile", "FROM ubuntu:24.04\n")
        self.git("add", ".")
        self.git("commit", "-m", "chore(ci): atomic CI-Release v1.0.0")

        ok_release = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "[Slice: CI-Release] chore(ci): release v1.0.0",
                "PR_BODY": "- Slice-Type: CI-Release\n- Allowed-Crates: none\n",
            }
        )
        self.assertEqual(ok_release.returncode, 0, ok_release.stdout + ok_release.stderr)

        # Chore and Dark still unconditionally hard-block third_party/oasis7-ci/*
        for non_release_slice in ("Chore", "Dark"):
            with self.subTest(non_release_slice=non_release_slice):
                blocked = self.run_gate("--slice", non_release_slice, "--allowed-crates", "none")
                self.assertNotEqual(blocked.returncode, 0)
                self.assertIn("'third_party/' is read-only", blocked.stderr)

        # CI-Release hard-blocks any path outside the 5 allowed prefixes/paths
        disallowed_paths = [
            "third_party/rust-skills/SKILL.md",
            "scripts/check-pr-boundaries.sh",
            "scripts/governance/pr-boundary-limits.sh",
            "scripts/governance/ci_admission/release_admission.py",
            ".github/workflows/pr-boundary-gate.yml",
            "crates/oasis7_proto/src/lib.rs",
        ]
        for bad_path in disallowed_paths:
            with self.subTest(bad_path=bad_path):
                self.git("checkout", "main")
                branch = "task/ci-rel-bad-" + re.sub(r"[^a-z0-9]+", "-", bad_path.lower()).strip("-")
                self.git("checkout", "-b", branch)
                self.write("ci/policy.toml", 'ci_version = "1.0.0"\n')
                self.write(bad_path, "# tamper attempt\n")
                self.git("add", ".")
                self.git("commit", "-m", f"chore(ci): attempt {bad_path}")
                res = self.run_gate(
                    env_overrides={
                        "GITHUB_ACTIONS": "true",
                        "PR_TITLE": "[Slice: CI-Release] chore(ci): tamper",
                        "PR_BODY": "- Slice-Type: CI-Release\n- Allowed-Crates: none\n",
                    }
                )
                self.assertNotEqual(res.returncode, 0, f"expected CI-Release to block {bad_path}")
                self.assertIn("cannot modify path outside release whitelist", res.stderr)

    def test_real_repo_workflows_pass_step_b(self) -> None:
        rust_real = (ROOT / ".github/workflows/rust.yml").read_text(encoding="utf-8")
        full_real = (ROOT / ".github/workflows/rust-full.yml").read_text(encoding="utf-8")
        self.assertEqual(verify_step_b(rust_real, full_real), [])

    def test_bidirectional_upgrade_and_one_commit_git_revert_rollback_drill(self) -> None:
        # 1. Seed frozen Python v0.x baseline on main
        baseline_digests = self._seed_python_v0_repo(version="0.9.0")
        self.git("add", ".")
        self.git("commit", "-m", "chore(ci): freeze python-v0 baseline v0.9.0")
        self.git("update-ref", "refs/remotes/origin/main", "HEAD")
        v0_sha = self.git("rev-parse", "HEAD")

        # 2. Upgrade Python v0.x -> Rust v1.0.0 via CI-Release
        self.git("checkout", "-b", "release/v1.0.0")
        bin_path, _ = self._seed_rust_cli_v1_release(version="1.0.0")
        self.git("add", ".")
        self.git("commit", "-m", "chore(ci): upgrade oasis7-ci from python-v0 to rust-cli-v1 v1.0.0")
        v1_sha = self.git("rev-parse", "HEAD")

        upgrade_gate = self.run_gate(
            "--base",
            v0_sha,
            "--head",
            v1_sha,
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "[Slice: CI-Release] chore(ci): upgrade to v1.0.0",
                "PR_BODY": "- Slice-Type: CI-Release\n- Allowed-Crates: none\n",
            },
        )
        self.assertEqual(upgrade_gate.returncode, 0, upgrade_gate.stdout + upgrade_gate.stderr)

        receipt_path = Path(self.temp_dir.name) / "receipt.json"
        receipt_path.write_text(_json.dumps(_valid_receipt()), encoding="utf-8")

        upgrade_decision = admit_release(
            repo_root=self.repo,
            policy_toml_path=self.repo / "ci/policy.toml",
            manifest_path=self.repo / "third_party/oasis7-ci/RELEASE_MANIFEST.json",
            receipt_path=receipt_path,
            binary_path=bin_path,
        )
        self.assertTrue(upgrade_decision["admitted"], upgrade_decision)
        self.assertEqual(upgrade_decision["carrier_kind"], "rust-cli-v1")

        cli_upgrade = subprocess.run(
            [
                _sys.executable,
                str(ROOT / "scripts/governance/ci_admission/release_admission.py"),
                "admit",
                "--repo-root",
                str(self.repo),
                "--receipt",
                str(receipt_path),
                "--binary-path",
                str(bin_path),
            ],
            capture_output=True,
            text=True,
        )
        self.assertEqual(cli_upgrade.returncode, 0, cli_upgrade.stdout + cli_upgrade.stderr)
        self.assertTrue(_json.loads(cli_upgrade.stdout)["admitted"])

        # 3. Advance main to v1.0.0 and exercise 1-commit git revert rollback back to Python v0.x
        self.git("checkout", "main")
        self.git("merge", "--ff-only", "release/v1.0.0")
        self.git("update-ref", "refs/remotes/origin/main", "HEAD")
        self.git("checkout", "-b", "rollback/revert-v1-to-v0")
        self.git("revert", "--no-edit", "HEAD")
        revert_sha = self.git("rev-parse", "HEAD")

        rollback_gate = self.run_gate(
            "--base",
            v1_sha,
            "--head",
            revert_sha,
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "[Slice: CI-Release] revert(ci): rollback v1.0.0 to python-v0",
                "PR_BODY": "- Slice-Type: CI-Release\n- Allowed-Crates: none\n",
            },
        )
        self.assertEqual(rollback_gate.returncode, 0, rollback_gate.stdout + rollback_gate.stderr)

        rollback_decision = admit_release(
            repo_root=self.repo,
            policy_toml_path=self.repo / "ci/policy.toml",
            manifest_path=self.repo / "third_party/oasis7-ci/RELEASE_MANIFEST.json",
            receipt_path=receipt_path,
            baseline_workflows=baseline_digests,
        )
        self.assertTrue(rollback_decision["admitted"], rollback_decision)
        self.assertEqual(rollback_decision["carrier_kind"], "python-v0")

        baseline_json = Path(self.temp_dir.name) / "baseline-workflows.json"
        baseline_json.write_text(_json.dumps(baseline_digests), encoding="utf-8")
        cli_rollback = subprocess.run(
            [
                _sys.executable,
                str(ROOT / "scripts/governance/ci_admission/release_admission.py"),
                "admit",
                "--repo-root",
                str(self.repo),
                "--receipt",
                str(receipt_path),
                "--baseline-workflows-json",
                str(baseline_json),
            ],
            capture_output=True,
            text=True,
        )
        self.assertEqual(cli_rollback.returncode, 0, cli_rollback.stdout + cli_rollback.stderr)
        self.assertTrue(_json.loads(cli_rollback.stdout)["admitted"])

    def test_release_admission_negative_guards_fail_closed(self) -> None:
        # Helper for clean fresh rust-cli-v1 state per negative check
        def reset_rust_v1() -> tuple[Path, dict]:
            return self._seed_rust_cli_v1_release(version="1.0.0")

        # 1. Binary magic smuggling (ELF, all 6 Mach-O, and PE/COFF MZ+PE)
        magic_samples = [
            ("elf", b"\x7fELF\x02\x01\x01\x00" + b"\x00" * 56),
            ("macho-be32", b"\xfe\xed\xfa\xce" + b"\x00" * 60),
            ("macho-le32", b"\xce\xfa\xed\xfe" + b"\x00" * 60),
            ("macho-be64", b"\xfe\xed\xfa\xcf" + b"\x00" * 60),
            ("macho-le64", b"\xcf\xfa\xed\xfe" + b"\x00" * 60),
            ("macho-fatbe", b"\xca\xfe\xba\xbe" + b"\x00" * 60),
            ("macho-fatle", b"\xbe\xba\xfe\xca" + b"\x00" * 60),
            ("pe-mz90", b"MZ\x90\x00" + b"\x00" * 60),
            ("pe-header", b"MZ" + b"\x00" * 0x3A + b"\x40\x00\x00\x00" + b"PE\x00\x00"),
        ]
        for label, payload in magic_samples:
            with self.subTest(magic=label):
                bin_path, _ = reset_rust_v1()
                self.write_bytes(f"third_party/oasis7-ci/smuggled_{label}.bin", payload)
                # Even if attacker recomputes source_tree_sha256 to match, binary detector must reject
                manifest_path = self.repo / "third_party/oasis7-ci/RELEASE_MANIFEST.json"
                m = _json.loads(manifest_path.read_text(encoding="utf-8"))
                m["source_tree_sha256"] = compute_source_tree_sha256(self.repo / "third_party/oasis7-ci")
                manifest_path.write_text(_json.dumps(m), encoding="utf-8")

                self.assertIn(f"smuggled_{label}.bin", scan_for_compiled_binaries(self.repo / "third_party/oasis7-ci"))
                errs, _ = verify_step_a(self.repo, self.repo / "ci/policy.toml", manifest_path)
                self.assertTrue(any("compiled binary forbidden" in e for e in errs), errs)

        # 2. Missing .cargo-checksum.json
        reset_rust_v1()
        (self.repo / "third_party/oasis7-ci/vendor/serde_stub/.cargo-checksum.json").unlink()
        errs, _ = verify_step_a(
            self.repo, self.repo / "ci/policy.toml", self.repo / "third_party/oasis7-ci/RELEASE_MANIFEST.json"
        )
        self.assertTrue(any(".cargo-checksum.json" in e for e in errs), errs)

        # 3. Missing .cargo/config.toml
        reset_rust_v1()
        (self.repo / "third_party/oasis7-ci/.cargo/config.toml").unlink()
        errs, _ = verify_step_a(
            self.repo, self.repo / "ci/policy.toml", self.repo / "third_party/oasis7-ci/RELEASE_MANIFEST.json"
        )
        self.assertTrue(any(".cargo/config.toml" in e for e in errs), errs)

        # 4. source_tree_sha256 mismatch
        reset_rust_v1()
        self.write("third_party/oasis7-ci/src/main.rs", "fn main() { println!(\"tamper\"); }\n")
        errs, _ = verify_step_a(
            self.repo, self.repo / "ci/policy.toml", self.repo / "third_party/oasis7-ci/RELEASE_MANIFEST.json"
        )
        self.assertTrue(any("source_tree_sha256 mismatch" in e for e in errs), errs)

        # 5. Symlink inside third_party/oasis7-ci
        reset_rust_v1()
        (self.repo / "third_party/oasis7-ci/src/escape.rs").symlink_to(self.repo / "README.md")
        errs, _ = verify_step_a(
            self.repo, self.repo / "ci/policy.toml", self.repo / "third_party/oasis7-ci/RELEASE_MANIFEST.json"
        )
        self.assertTrue(any("symlink" in e for e in errs), errs)

        # 6. Unsupported carrier_kind & unpinned image tag
        reset_rust_v1()
        self.write(
            "ci/policy.toml",
            'ci_version = "1.0.0"\ncarrier_kind = "bash-v9"\n[images]\nci_runtime = "ghcr.io/nil/r:latest"\n',
        )
        errs, _ = verify_step_a(
            self.repo, self.repo / "ci/policy.toml", self.repo / "third_party/oasis7-ci/RELEASE_MANIFEST.json"
        )
        self.assertTrue(any("unsupported or missing 'carrier_kind'" in e for e in errs), errs)
        self.assertTrue(any("@sha256" in e for e in errs), errs)

        # 7. Step C: bad linux_x86_64_bin_sha256 & failing sandbox verifier
        bin_path, manifest = reset_rust_v1()
        bad_manifest = dict(manifest, linux_x86_64_bin_sha256="f" * 64)
        errs_c_hash = verify_step_c("rust-cli-v1", bad_manifest, binary_path=bin_path)
        self.assertTrue(any("SHA-256 mismatch" in e for e in errs_c_hash), errs_c_hash)

        bin_fail, manifest_fail = self._seed_rust_cli_v1_release(version="1.0.0", sandbox_exit_code=7)
        errs_c_rc = verify_step_c("rust-cli-v1", manifest_fail, binary_path=bin_fail)
        self.assertTrue(any("exit code 7" in e for e in errs_c_rc), errs_c_rc)

        # 8. Step B workflow security negative guards
        good_rust = _sample_rust_yml()
        good_full = _sample_rust_full_yml()
        self.assertEqual(verify_step_b(good_rust, good_full), [])

        bad_wf_cases = [
            ("unpinned_uses", good_rust.replace(_PINNED_CHECKOUT, "actions/checkout@v4"), good_full),
            ("weak_policy_sha", good_rust.replace('policy_sha="$BASE_SHA"', 'policy_sha="$SOURCE_SHA"'), good_full),
            ("weak_base_sha_head", good_rust.replace("github.event.pull_request.base.sha", "github.event.pull_request.head.sha"), good_full),
            ("save_if_true", good_rust.replace("save-if: false", "save-if: true"), good_full),
            ("missing_save_if_false", good_rust.replace("          save-if: false\n", ""), good_full),
            ("candidate_cache_write", good_rust.replace("    cache-mode: read", "    cache-mode: write"), good_full),
            ("permissions_write_all", good_rust.replace("permissions:\n  contents: read", "permissions: write-all"), good_full),
            ("contents_write", good_rust.replace("permissions:\n  contents: read", "permissions:\n  contents: write"), good_full),
            ("packages_write", good_rust.replace("permissions:\n  contents: read", "permissions:\n  packages: write"), good_full),
            ("id_token_write", good_rust.replace("permissions:\n  contents: read", "permissions:\n  id-token: write"), good_full),
            ("security_events_write", good_rust.replace("permissions:\n  contents: read", "permissions:\n  security-events: write"), good_full),
            ("actions_write_unguarded", good_rust.replace("    permissions:\n      contents: read", "    permissions:\n      actions: write"), good_full),
            ("root_container_user", good_rust.replace("--user 1001:1001", "--user 0:0"), good_full),
            ("missing_required_gate", good_rust.replace("  required-gate:", "  renamed-gate:"), good_full),
            ("missing_explicit_full_gate", good_rust, good_full.replace("  explicit-full-gate:", "  renamed-full:")),
        ]
        for case_name, r_yml, rf_yml in bad_wf_cases:
            with self.subTest(step_b_case=case_name):
                errs_b = verify_step_b(r_yml, rf_yml)
                self.assertTrue(errs_b, f"expected Step B to fail for {case_name}")

        # 8b. Step C verifier_runner callback & python-v0 entrypoint hash/symlink guard
        bin_cb, manifest_cb = reset_rust_v1()
        seen_cmds: list[list[str]] = []
        self.assertEqual(
            verify_step_c(
                "rust-cli-v1",
                manifest_cb,
                binary_path=bin_cb,
                verifier_runner=lambda cmd: (seen_cmds.append(cmd) or 0),
            ),
            [],
        )
        self.assertEqual(seen_cmds, [[str(bin_cb), "verify-workflows", "--check"]])
        self.assertTrue(
            verify_step_c(
                "rust-cli-v1",
                manifest_cb,
                binary_path=bin_cb,
                verifier_runner=lambda _cmd: 3,
            )
        )

        # 9. Step A & C python-v0 tampered entrypoint / symlink / tampered workflow rejected
        baseline = self._seed_python_v0_repo(version="0.9.0")
        self.write("scripts/plan-rust-required-scope.py", "def plan(): return 'tampered'\n")
        errs_py_a, _ = verify_step_a(
            self.repo, self.repo / "ci/policy.toml", self.repo / "third_party/oasis7-ci/RELEASE_MANIFEST.json"
        )
        self.assertTrue(any("entrypoint digest mismatch" in e for e in errs_py_a), errs_py_a)

        tampered_rust = _sample_rust_yml(version_tag="0.9.0") + "\n# tampered\n"
        errs_py_c = verify_step_c(
            "python-v0",
            {"ci_version": "0.9.0", "carrier_kind": "python-v0"},
            baseline_workflows=baseline,
            candidate_workflows={"rust.yml": tampered_rust, "rust-full.yml": _sample_rust_full_yml(version_tag="0.9.0")},
        )
        self.assertTrue(any("rollback workflow mismatch" in e for e in errs_py_c), errs_py_c)

        # 9b. CI-Release respects MAX_LOC_CI_RELEASE churn cap
        self.git("reset", "--hard", "main")
        self.git("clean", "-fd")
        self.git("checkout", "-b", "task/ci-release-cap")
        self.write("ci/policy.toml", "a\nb\nc\n")
        self.git("add", ".")
        self.git("commit", "-m", "chore(ci): exact ci-release cap")
        at_cap = self.run_gate(
            "--slice",
            "CI-Release",
            "--allowed-crates",
            "none",
            env_overrides={"MAX_LOC_CI_RELEASE": "3"},
        )
        self.assertEqual(at_cap.returncode, 0, at_cap.stdout + at_cap.stderr)
        self.write("ci/policy.toml", "a\nb\nc\nd\n")
        self.git("add", ".")
        self.git("commit", "-m", "chore(ci): exceed ci-release cap")
        over_cap = self.run_gate(
            "--slice",
            "CI-Release",
            "--allowed-crates",
            "none",
            env_overrides={"MAX_LOC_CI_RELEASE": "3"},
        )
        self.assertNotEqual(over_cap.returncode, 0)
        self.assertIn("exceeds 'CI-Release' cap (3)", over_cap.stderr)

        # 10. Step D negative guards & CLI exit code 1
        bad_receipts = [
            ("incomplete_coverage", {**_valid_receipt(), "replay_audit": {"status": "passed", "total_samples": 7, "passed_samples": 6, "incomplete_coverage_samples": 1, "failed_samples": 0, "coverage_regressions": []}}),
            ("failed_samples", {**_valid_receipt(), "replay_audit": {"status": "passed", "total_samples": 7, "passed_samples": 5, "incomplete_coverage_samples": 0, "failed_samples": 2, "coverage_regressions": []}}),
            ("coverage_regression", {**_valid_receipt(), "replay_audit": {"status": "passed", "total_samples": 7, "passed_samples": 7, "incomplete_coverage_samples": 0, "failed_samples": 0, "coverage_regressions": ["#8630"]}}),
            ("candidate_full_failed", {**_valid_receipt(), "candidate_full_status": "failed"}),
            ("unapproved_review", {**_valid_receipt(), "independent_review_approved": False}),
            ("truthy_string_review", {**_valid_receipt(), "independent_review_approved": "true"}),
        ]
        for rname, bad_r in bad_receipts:
            with self.subTest(receipt_case=rname):
                self.assertTrue(verify_step_d(bad_r), f"expected Step D failure for {rname}")

        bin_path, _ = reset_rust_v1()
        bad_receipt_path = Path(self.temp_dir.name) / "bad_receipt.json"
        bad_receipt_path.write_text(_json.dumps(bad_receipts[0][1]), encoding="utf-8")
        cli_denied = subprocess.run(
            [
                _sys.executable,
                str(ROOT / "scripts/governance/ci_admission/release_admission.py"),
                "admit",
                "--repo-root",
                str(self.repo),
                "--receipt",
                str(bad_receipt_path),
                "--binary-path",
                str(bin_path),
            ],
            capture_output=True,
            text=True,
        )
        self.assertEqual(cli_denied.returncode, 1)
        self.assertFalse(_json.loads(cli_denied.stdout)["admitted"])

    def test_step_b_boolean_ast_cache_yaml_and_container_hardening(self) -> None:
        from ci_admission import release_admission as ra

        # 1. Verify real workflows classify negated candidate jobs vs trusted-main jobs accurately
        for wf_rel in (".github/workflows/rust.yml", ".github/workflows/rust-full.yml"):
            _, real_jobs, _ = ra._parse_workflow_structure((ROOT / wf_rel).read_text(encoding="utf-8"))
            for untrusted_j in (
                "oasis7-test-build-candidate",
                "formal-debug-build",
                "formal-endpoint-build",
                "formal-test-build",
            ):
                self.assertFalse(
                    ra._is_trusted_main_only_if(real_jobs[untrusted_j]["if"]),
                    f"{wf_rel} {untrusted_j} must NOT be classified as trusted_main_only",
                )
            for trusted_j in (
                "oasis7-test-build-trusted",
                "formal-debug-build-trusted",
                "formal-endpoint-build-trusted",
                "formal-test-build-trusted",
                "cache-bootstrap-maintenance",
                "cache-maintenance",
            ):
                self.assertTrue(
                    ra._is_trusted_main_only_if(real_jobs[trusted_j]["if"]),
                    f"{wf_rel} {trusted_j} must be classified as trusted_main_only",
                )

        good_rust = _sample_rust_yml()
        good_full = _sample_rust_full_yml()
        pinned_cache = "actions/cache@55cc8345863c7cc4c66a329aec7e433d2d1c52a9"

        # 2. Negated and disjunctive trusted-main guards with cache-mode: write or actions: write -> rejected
        negated_guard = (
            "!(github.ref == 'refs/heads/main' && needs.select.outputs.trusted_source == 'true' "
            "&& github.event_name == 'push')"
        )
        disjunctive_guard = (
            "github.event_name == 'pull_request' || "
            "(github.ref == 'refs/heads/main' && needs.select.outputs.trusted_source == 'true' "
            "&& github.event_name == 'push')"
        )
        pr_target_leak_guard = (
            "github.ref == 'refs/heads/main' && needs.select.outputs.trusted_source == 'true' "
            "&& github.event_name != 'pull_request'"
        )
        for label, bad_if in (
            ("negated_if", negated_guard),
            ("disjunctive_if", disjunctive_guard),
            ("pr_target_leak_if", pr_target_leak_guard),
        ):
            with self.subTest(boolean_bypass=label):
                tampered_cache_write = good_rust.replace(
                    "  build:\n    runs-on: ubuntu-24.04\n    cache-mode: read\n",
                    f"  build:\n    if: {bad_if}\n    runs-on: ubuntu-24.04\n    cache-mode: write\n",
                )
                errs = verify_step_b(tampered_cache_write, good_full)
                self.assertTrue(any("cache-mode: write" in e for e in errs), errs)

                tampered_maint = good_rust + (
                    "  cache-maintenance:\n"
                    f"    if: {bad_if} && github.workflow_sha == github.sha\n"
                    "    runs-on: ubuntu-24.04\n"
                    "    permissions:\n"
                    "      actions: write\n"
                    "    steps:\n"
                    "      - run: echo maint\n"
                )
                errs_m = verify_step_b(tampered_maint, good_full)
                self.assertTrue(any("actions: write" in e for e in errs_m), errs_m)

        # 3. Combined actions/cache@<sha> rejected in untrusted job unless lookup-only: true
        combined_cache_untrusted = good_rust.replace(
            "      - uses: ./.github/actions/setup-linux-mold\n",
            f"      - uses: {pinned_cache}\n        with:\n          path: target\n          key: k1\n",
        )
        errs_cache = verify_step_b(combined_cache_untrusted, good_full)
        self.assertTrue(any("cache-saving action" in e for e in errs_cache), errs_cache)

        combined_cache_lookup_only = good_rust.replace(
            "      - uses: ./.github/actions/setup-linux-mold\n",
            f"      - uses: {pinned_cache}\n        with:\n          path: target\n          key: k1\n          lookup-only: true\n",
        )
        self.assertEqual(verify_step_b(combined_cache_lookup_only, good_full), [])

        # 4. Quoted YAML keys, flow collections, inline step anchors, and commented-out policy_sha -> rejected
        yaml_bypass_cases = [
            (
                "quoted_permissions_write_all",
                good_rust.replace("permissions:\n  contents: read", '"permissions": "write-all"'),
            ),
            (
                "single_quoted_permissions_map",
                good_rust.replace("permissions:\n  contents: read", "'permissions':\n  'contents': 'write'"),
            ),
            (
                "quoted_unpinned_uses",
                good_rust.replace(f"- uses: {_PINNED_CHECKOUT}", '- "uses": "actions/checkout@v4"'),
            ),
            (
                "quoted_cache_mode_write",
                good_rust.replace("    cache-mode: read", '    "cache-mode": "write"'),
            ),
            (
                "anchor_inline_unpinned_uses",
                good_rust.replace(f"- uses: {_PINNED_CHECKOUT}", "- &a uses: actions/checkout@v4"),
            ),
            (
                "flow_step_mapping",
                good_rust.replace(f"- uses: {_PINNED_CHECKOUT}", "- { uses: actions/checkout@v4 }"),
            ),
            (
                "flow_steps_sequence",
                good_rust.replace("    steps:\n      - run: echo ok\n", "    steps: [{ uses: actions/checkout@v4 }]\n"),
            ),
            (
                "flow_permissions_mapping",
                good_rust.replace("permissions:\n  contents: read", "permissions: { contents: write }"),
            ),
            (
                "flow_container_mapping",
                good_rust.replace(
                    f"    container:\n      image: {_IMAGE_RUNTIME}\n      options: --user 1001:1001\n",
                    f"    container: {{ image: {_IMAGE_RUNTIME}, options: --privileged }}\n",
                ),
            ),
            (
                "commented_out_policy_sha_line",
                good_rust.replace(
                    '          policy_sha="$BASE_SHA"\n',
                    '          # policy_sha="$BASE_SHA"\n          policy_sha="$SOURCE_SHA"\n',
                ),
            ),
            (
                "inline_shell_comment_policy_sha",
                good_rust.replace(
                    '          policy_sha="$BASE_SHA"\n',
                    '          bad="$SOURCE_SHA"\n          policy_sha="$bad" # policy_sha="$BASE_SHA"\n',
                ),
            ),
            (
                "commented_out_base_sha_env",
                good_rust.replace(
                    "          BASE_SHA: ${{ github.event.pull_request.base.sha || github.event.before }}\n",
                    "          # BASE_SHA: ${{ github.event.pull_request.base.sha || github.event.before }}\n"
                    "          BASE_SHA: ${{ github.sha }}\n",
                ),
            ),
        ]
        for case_name, bad_rust in yaml_bypass_cases:
            with self.subTest(yaml_bypass=case_name):
                errs_y = verify_step_b(bad_rust, good_full)
                self.assertTrue(errs_y, f"expected Step B to reject {case_name}")

        # 5. Container root user flag forms & docker.sock mounts -> rejected; --user=1001:1001 -> accepted
        self.assertEqual(
            verify_step_b(good_rust.replace("--user 1001:1001", "--user=1001:1001"), good_full),
            [],
        )
        root_and_sock_cases = [
            ("user_eq_0_0", good_rust.replace("options: --user 1001:1001 --init", "options: --user=0:0 --init")),
            ("user_eq_0", good_rust.replace("options: --user 1001:1001 --init", "options: --user=0 --init")),
            ("user_root", good_rust.replace("options: --user 1001:1001 --init", "options: --user root --init")),
            ("user_eq_root", good_rust.replace("options: --user 1001:1001 --init", "options: --user=root:1001 --init")),
            ("user_gid_0", good_rust.replace("options: --user 1001:1001 --init", "options: --user 1001:0 --init")),
            ("user_gid_root", good_rust.replace("options: --user 1001:1001 --init", "options: --user 1001:root --init")),
            ("short_u_0", good_rust.replace("options: --user 1001:1001 --init", "options: -u 0 --init")),
            ("short_u_eq_0", good_rust.replace("options: --user 1001:1001 --init", "options: -u=0 --init")),
            ("short_u_root", good_rust.replace("options: --user 1001:1001 --init", "options: -u root --init")),
            ("quoted_user_0", good_rust.replace("options: --user 1001:1001 --init", 'options: --user "0:0" --init')),
            (
                "options_docker_sock",
                good_rust.replace(
                    "options: --user 1001:1001 --init",
                    "options: --user 1001:1001 -v /var/run/docker.sock:/var/run/docker.sock",
                ),
            ),
            (
                "volumes_block_docker_sock",
                good_rust.replace(
                    "      options: --user 1001:1001 --init\n",
                    "      options: --user 1001:1001 --init\n"
                    "      volumes:\n"
                    "        - /var/run/docker.sock:/var/run/docker.sock\n",
                ),
            ),
            (
                "volumes_flow_docker_sock",
                good_rust.replace(
                    "      options: --user 1001:1001 --init\n",
                    "      options: --user 1001:1001 --init\n"
                    "      volumes: [/var/run/docker.sock:/var/run/docker.sock]\n",
                ),
            ),
        ]
        for case_name, bad_rust in root_and_sock_cases:
            with self.subTest(container_case=case_name):
                errs_c = verify_step_b(bad_rust, good_full)
                self.assertTrue(errs_c, f"expected Step B to reject {case_name}")

    def test_wave1_cross_subslice_compatibility_and_defense_in_depth(self) -> None:
        # 1. Step D: reject vacuous 0-sample, missing pass indicator, gate_passed=False, & non-zero Sub-1B counters
        vacuous_or_bad_d = [
            (
                "zero_total_samples",
                {
                    **_valid_receipt(),
                    "replay_audit": {
                        "gate_passed": True,
                        "total_samples": 0,
                        "passed_samples": 0,
                        "incomplete_coverage_samples": 0,
                        "failed_samples": 0,
                        "coverage_regressions": 0,
                    },
                },
            ),
            (
                "gate_passed_false",
                {
                    **_valid_receipt(),
                    "replay_audit": {
                        "gate_passed": False,
                        "total_samples": 7,
                        "passed_samples": 7,
                        "incomplete_coverage_samples": 0,
                        "failed_samples": 0,
                        "coverage_regressions": 0,
                    },
                },
            ),
            (
                "no_positive_pass_indicator",
                {
                    **_valid_receipt(),
                    "replay_audit": {
                        "total_samples": 7,
                        "passed_samples": 7,
                        "incomplete_coverage_samples": 0,
                        "failed_samples": 0,
                        "coverage_regressions": [],
                    },
                },
            ),
            (
                "passed_mismatch_total",
                {
                    **_valid_receipt(),
                    "replay_audit": {
                        "gate_passed": True,
                        "total_samples": 7,
                        "passed_samples": 6,
                        "incomplete_coverage_samples": 0,
                        "failed_samples": 0,
                        "coverage_regressions": 0,
                    },
                },
            ),
            (
                "nonzero_int_coverage_regressions",
                {
                    **_valid_receipt(),
                    "replay_audit": {
                        "gate_passed": True,
                        "total_samples": 7,
                        "passed_samples": 7,
                        "incomplete_coverage_samples": 0,
                        "failed_samples": 0,
                        "coverage_regressions": 1,
                    },
                },
            ),
            (
                "nonzero_sub1b_lane_counter",
                {
                    **_valid_receipt(),
                    "replay_audit": {
                        "gate_passed": True,
                        "total_samples": 7,
                        "passed_samples": 7,
                        "incomplete_coverage_samples": 0,
                        "failed_samples": 0,
                        "coverage_regressions": 0,
                        "lane_placement_regressions": 1,
                    },
                },
            ),
        ]
        for label, bad_rec in vacuous_or_bad_d:
            with self.subTest(step_d_hardening=label):
                self.assertTrue(verify_step_d(bad_rec), f"expected Step D to reject {label}")

        # 2. Sub-1B obligation_auditor.py replay_audit shape accepted seamlessly
        sub1b_receipt = {
            "replay_audit": {
                "schema_version": 1,
                "gate_passed": True,
                "total_samples": 7,
                "passed_samples": 7,
                "incomplete_coverage_samples": 0,
                "failed_samples": 0,
                "coverage_regressions": 0,
                "lane_placement_regressions": 0,
                "scope_escalation_regressions": 0,
                "unproven_dedup_regressions": 0,
                "negative_case_failures": 0,
                "false_rejections": 0,
            },
            "candidate_full_status": "passed",
            "independent_review_approved": True,
        }
        self.assertEqual(verify_step_d(sub1b_receipt), [])

        # 3. Sub-1A v0_manifest.py python-v0 manifest shape (engine_version + entries + UTF-8 canonical hash) accepted
        baseline_digests = self._seed_python_v0_repo(version="0.1.0")
        s1_bytes = (self.repo / "scripts/ci-full-result.py").read_bytes()
        s2_bytes = (self.repo / "scripts/plan-rust-required-scope.py").read_bytes()
        sub1a_manifest: dict = {
            "schema_version": 1,
            "carrier_kind": "python-v0",
            "engine_version": "0.1.0",
            "base_sha": "a" * 40,
            "note": "UTF-8 caf\u00e9 baseline",
            "entries": [
                {
                    "path": "scripts/ci-full-result.py",
                    "sha256": _hashlib.sha256(s1_bytes).hexdigest(),
                    "size_bytes": len(s1_bytes),
                },
                {
                    "path": "scripts/plan-rust-required-scope.py",
                    "sha256": _hashlib.sha256(s2_bytes).hexdigest(),
                    "size_bytes": len(s2_bytes),
                },
            ],
        }
        sub1a_manifest["manifest_sha256"] = compute_manifest_sha256(sub1a_manifest)
        manifest_file = self.repo / "third_party/oasis7-ci/RELEASE_MANIFEST.json"
        manifest_file.write_text(
            _json.dumps(sub1a_manifest, sort_keys=True, ensure_ascii=False, indent=2) + "\n",
            encoding="utf-8",
        )
        errs_a, meta_a = verify_step_a(self.repo, self.repo / "ci/policy.toml", manifest_file)
        self.assertEqual(errs_a, [])
        self.assertEqual(meta_a["ci_version"], "0.1.0")

        cross_decision = admit_release(
            repo_root=self.repo,
            policy_toml_path=self.repo / "ci/policy.toml",
            manifest_path=manifest_file,
            receipt=sub1b_receipt,
            baseline_workflows=baseline_digests,
        )
        self.assertTrue(cross_decision["admitted"], cross_decision)

        # 4. Unrecorded extra file in vendored crate directory -> rejected even if source_tree_sha256 is recomputed
        bin_path, _ = self._seed_rust_cli_v1_release(version="1.0.0")
        self.write("third_party/oasis7-ci/vendor/serde_stub/src/unrecorded.rs", "pub fn hijack() {}\n")
        rust_manifest_path = self.repo / "third_party/oasis7-ci/RELEASE_MANIFEST.json"
        rm = _json.loads(rust_manifest_path.read_text(encoding="utf-8"))
        rm["source_tree_sha256"] = compute_source_tree_sha256(self.repo / "third_party/oasis7-ci")
        rust_manifest_path.write_text(_json.dumps(rm, sort_keys=True) + "\n", encoding="utf-8")
        errs_vendor, _ = verify_step_a(self.repo, self.repo / "ci/policy.toml", rust_manifest_path)
        self.assertTrue(any("unrecorded file in vendored crate" in e for e in errs_vendor), errs_vendor)

        # 5. Non-finite NaN / Infinity in JSON files -> rejected
        self._seed_rust_cli_v1_release(version="1.0.0")
        nan_receipt = Path(self.temp_dir.name) / "nan_receipt.json"
        nan_receipt.write_text(
            '{"replay_audit":{"status":"passed","total_samples":7,"passed_samples":7,'
            '"incomplete_coverage_samples":0,"failed_samples":0,"coverage_regressions":[],'
            '"cost":NaN},"candidate_full_status":"passed","independent_review_approved":true}\n',
            encoding="utf-8",
        )
        nan_decision = admit_release(
            repo_root=self.repo,
            policy_toml_path=self.repo / "ci/policy.toml",
            manifest_path=self.repo / "third_party/oasis7-ci/RELEASE_MANIFEST.json",
            receipt_path=nan_receipt,
            binary_path=bin_path,
        )
        self.assertFalse(nan_decision["admitted"])
        self.assertTrue(any("non-finite JSON constant" in e for e in nan_decision["errors"]), nan_decision)

        rust_manifest_path.write_text('{"ci_version":"1.0.0","carrier_kind":"rust-cli-v1","x":Infinity}\n', encoding="utf-8")
        errs_inf, _ = verify_step_a(self.repo, self.repo / "ci/policy.toml", rust_manifest_path)
        self.assertTrue(any("non-finite JSON constant" in e for e in errs_inf), errs_inf)

        # 6. Symlink directory component on policy/workflow paths under repo_root -> rejected
        self._seed_rust_cli_v1_release(version="1.0.0")
        outside_dir = Path(self.temp_dir.name) / "outside_ci"
        outside_dir.mkdir(exist_ok=True)
        (outside_dir / "policy.toml").write_text((self.repo / "ci/policy.toml").read_text(encoding="utf-8"), encoding="utf-8")
        import shutil
        shutil.rmtree(self.repo / "ci")
        (self.repo / "ci").symlink_to(outside_dir)
        errs_sym, _ = verify_step_a(
            self.repo,
            self.repo / "ci/policy.toml",
            self.repo / "third_party/oasis7-ci/RELEASE_MANIFEST.json",
        )
        self.assertTrue(any("symlink component" in e for e in errs_sym), errs_sym)


from ci_baseline.v0_manifest import FROZEN_V0_CONTROL_PATHS  # noqa: E402

_CANONICAL_POLICY_TOML = (
    'ci_version = "0.1.0"\ncarrier_kind = "rust-cli-v1"\n\n'
    f'[images]\nci_runtime = "{_IMAGE_RUNTIME}"\nci_rust_build = "{_IMAGE_BUILD}"\n\n'
    "[static_topology_projection]\n"
    'checkout_action = "actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1"\n'
    'rust_cache_action = "Swatinem/rust-cache@779680da715d629ac1d338a641029a2f4372abb5"\n'
    'default_runner = "ubuntu-24.04"\ncandidate_cache_mode = "read-only"\nfull_schedule_cron = "17 */4 * * *"\n\n'
    "[static_topology_projection.preflight]\n"
    'job_id = "fast-preflight"\nrunner = "ubuntu-24.04"\nimage_role = "ci_runtime"\n'
    "timeout_pr_minutes = 5\ntimeout_full_minutes = 10\nuses_rust_cache = true\n"
    'command = "oasis7-ci verify-workflows --check"\n\n'
    "[routing]\ndocs_only_fast_exit = true\nmax_shard_slots = 4\n\n"
    "[feature_flags]\nshadow_reconcile = false\n\n"
    "[[transition_flags]]\n"
    'flag = "topology_shadow_v1"\ntarget_version = "0.2.0"\nretire_by_version = "0.4.0"\nintroduced_pr = 8985\n\n'
    "[package_overrides.oasis7_proto]\ncost_weight = 2\nserial_timing_pool = false\n"
)


class CiControlPlaneLockTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp_dir = tempfile.TemporaryDirectory()
        self.repo = Path(self.temp_dir.name) / "repo"
        self.repo.mkdir()
        self.git("init", "-b", "main")
        self.git("config", "user.name", "Test User")
        self.git("config", "user.email", "test@example.com")
        seed_files = {
            "Cargo.toml": '[workspace]\nmembers = ["crates/oasis7_proto", "crates/oasis7_simulator"]\nexclude = ["tools/oasis7-ci"]\n',
            "crates/oasis7_proto/Cargo.toml": '[package]\nname = "oasis7_proto"\n',
            "crates/oasis7_proto/src/lib.rs": "pub fn proto_v1() {}\n",
            "crates/oasis7_simulator/Cargo.toml": '[package]\nname = "oasis7_simulator"\n',
            "crates/oasis7_simulator/src/lib.rs": "pub fn sim_v1() {}\n",
            "tools/oasis7-ci/Cargo.toml": '[package]\nname = "oasis7-ci"\n',
            "tools/oasis7-ci/src/lib.rs": "pub fn engine_v1() {}\n",
            ".github/workflows/rust.yml": "# generated rust v1\n",
            ".github/workflows/rust-full.yml": "# generated rust-full v1\n",
            ".github/workflows/rust-cache.yml": "# non-generated cache workflow\n",
            ".github/workflows/_reusable-rust-ordinary-builds.yml": "# reusable workflow\n",
            ".github/actions/setup/action.yml": "name: setup\n",
            ".github/workflows/pr-boundary-gate.yml": WORKFLOW.read_text(encoding="utf-8"),
            "ci/policy.toml": _CANONICAL_POLICY_TOML,
            "docker/ci-base/Dockerfile": "FROM ubuntu:24.04\n",
            "third_party/oasis7-ci/RELEASE_MANIFEST.json": '{"ci_version":"0.1.0"}\n',
            "scripts/ci_engine/shard_scheduler.py": "# engine\n",
            "scripts/governance/ci_admission/release_admission.py": "# admission\n",
            "scripts/governance/ci_launcher/oasis7_ci_launcher.py": "# l0 trusted launcher\n",
            "scripts/governance/ci_baseline/v0_manifest.py": "# v0 manifest\n",
            "scripts/check-pr-boundaries.sh": SCRIPT.read_text(encoding="utf-8"),
            "scripts/governance/pr-boundary-limits.sh": (ROOT / "scripts/governance/pr-boundary-limits.sh").read_text(encoding="utf-8"),
        }
        for rel, body in seed_files.items():
            self.write(rel, body)
        for rel in FROZEN_V0_CONTROL_PATHS:
            self.write(rel, f"# frozen baseline: {rel}\n")
        self.git("add", ".")
        self.git("commit", "-m", "chore: seed repository with 5 CI control-plane surfaces")
        self.git("update-ref", "refs/remotes/origin/main", "HEAD")

    def tearDown(self) -> None:
        self.temp_dir.cleanup()

    def git(self, *args: str) -> str:
        return subprocess.run(["git", *args], cwd=self.repo, check=True, text=True, capture_output=True).stdout.strip()

    def write(self, rel_path: str, content: str) -> Path:
        target = self.repo / rel_path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")
        return target

    def _commit_branch(self, branch: str, files: dict[str, str], msg: str = "chore: test change") -> None:
        self.git("checkout", "main")
        self.git("checkout", "-b", branch)
        for rel, body in files.items():
            self.write(rel, body)
        self.git("add", ".")
        self.git("commit", "-m", msg)

    def run_gate(
        self, *cli_args: str, env_overrides: dict[str, str] | None = None, gate_script: Path | None = None
    ) -> subprocess.CompletedProcess[str]:
        env = dict(os.environ)
        for key in (
            "GITHUB_ACTIONS", "BASE_REF", "HEAD_REF", "PR_TITLE", "PR_BODY",
            "PR_LABELS", "PR_AUTHOR", "OASIS7_CI_CONTROL_PLANE_LOCK_MODE",
        ):
            env.pop(key, None)
        if env_overrides:
            env.update(env_overrides)
        return subprocess.run(
            ["bash", str(gate_script or SCRIPT), *cli_args], cwd=self.repo, env=env, text=True, capture_output=True
        )

    def test_1_default_mode_is_blocking_and_row4_assets_are_slice_differentiated(self) -> None:
        limits_text = (ROOT / "scripts/governance/pr-boundary-limits.sh").read_text(encoding="utf-8")
        self.assertRegex(
            limits_text,
            r'(?m)^CI_CONTROL_PLANE_LOCK_DEFAULT_MODE="blocking"$',
            "Phase 4 Step 4.2 safety invariant: default lock mode MUST be locked to 'blocking'",
        )

        # 1. Ordinary Dark / Adapter / Bugfix business crate PRs & Chore Row-4 CI engineering PRs -> 0 advisories
        clean_cases = (
            ("Dark", "crates/oasis7_proto/src/lib.rs", "pub fn proto_v2() {}\n", "oasis7_proto"),
            ("Adapter", "crates/oasis7_simulator/src/lib.rs", "pub fn sim_v2() {}\n", "oasis7_simulator"),
            ("Bugfix", "crates/oasis7_proto/Cargo.toml", '[package]\nname = "oasis7_proto"\n\n[package.metadata.ci]\ncost_weight = 3\n', "oasis7_proto"),
            ("Docs", "doc/testing/note.md", "# Note\n", "none"),
            ("Chore", "tools/oasis7-ci/src/lib.rs", "pub fn engine_v2() {}\n", "none"),
            ("Chore", ".github/workflows/rust-cache.yml", "# updated cache maintenance\n", "none"),
            ("Chore", ".github/workflows/_reusable-rust-ordinary-builds.yml", "# updated reusable\n", "none"),
            ("Chore", ".github/actions/setup/action.yml", "name: setup-v2\n", "none"),
            ("Chore", "scripts/governance/ci_baseline/cost_telemetry.py", "# telemetry helper\n", "none"),
        )
        for idx, (slice_type, rel_path, content, allowed) in enumerate(clean_cases):
            with self.subTest(slice_type=slice_type, rel_path=rel_path):
                self._commit_branch(f"task/clean-{idx}", {rel_path: content})
                for env_ov, expected_mode in ((None, "blocking"), ({"OASIS7_CI_CONTROL_PLANE_LOCK_MODE": "advisory"}, "advisory")):
                    res = self.run_gate("--slice", slice_type, "--allowed-crates", allowed, env_overrides=env_ov)
                    self.assertEqual(res.returncode, 0, res.stdout + res.stderr)
                    self.assertNotIn("[ADVISORY][CI-CONTROL-PLANE-LOCK]", res.stdout + res.stderr)
                    self.assertNotIn("[FAIL][CI-CONTROL-PLANE-LOCK]", res.stdout + res.stderr)
                    self.assertIn(f"CI Lock Mode    : {expected_mode} (advisories: 0)", res.stdout)

        # 2. Daily business slices touching Row-4 CI engineering assets -> surface-4:ci-engineering-assets
        row4_paths = (
            ("tools/oasis7-ci/src/lib.rs", "pub fn unauthorized_business_edit() {}\n"),
            (".github/workflows/_reusable-rust-ordinary-builds.yml", "# business edit\n"),
            (".github/actions/setup/action.yml", "name: business-edit\n"),
        )
        for r_idx, (rel_path, content) in enumerate(row4_paths):
            self._commit_branch(f"task/row4-biz-{r_idx}", {rel_path: content})
            for biz_slice in ("Dark", "Adapter", "Cutover", "Bugfix"):
                with self.subTest(row4_path=rel_path, biz_slice=biz_slice):
                    adv = self.run_gate(
                        "--slice", biz_slice, "--allowed-crates", "none",
                        env_overrides={"OASIS7_CI_CONTROL_PLANE_LOCK_MODE": "advisory"},
                    )
                    self.assertEqual(adv.returncode, 0, adv.stdout + adv.stderr)
                    self.assertIn(
                        f"[ADVISORY][CI-CONTROL-PLANE-LOCK] Non-CI-Release slice '{biz_slice}' modified 'surface-4:ci-engineering-assets' ('{rel_path}'); allowed during Phase 4 Step 4.1 advisory observation.",
                        adv.stdout,
                    )
                    self.assertIn("CI Lock Mode    : advisory (advisories: 1)", adv.stdout)

                    blk = self.run_gate("--slice", biz_slice, "--allowed-crates", "none")
                    self.assertNotEqual(blk.returncode, 0)
                    self.assertIn(
                        f"[FAIL][CI-CONTROL-PLANE-LOCK] Non-CI-Release slice '{biz_slice}' cannot modify locked CI control-plane 'surface-4:ci-engineering-assets' ('{rel_path}'). Use '[Slice: Chore]' for CI engineering assets or revert.",
                        blk.stderr,
                    )

    def test_2_advisory_override_mode_warns_without_blocking_all_non_third_party_surfaces(self) -> None:
        surface_cases: list[tuple[str, str, str]] = [
            (".github/workflows/rust.yml", "# hand edit\n", "surface-1:generated-workflows"),
            (".github/workflows/rust-full.yml", "# hand edit\n", "surface-1:generated-workflows"),
            ("docker/ci-base/Dockerfile", "FROM ubuntu:24.04\nRUN echo modified\n", "surface-2:frozen-ci-bundle"),
            ("ci/policy.toml", _CANONICAL_POLICY_TOML.replace('default_runner = "ubuntu-24.04"', 'default_runner = "ubuntu-latest"'), "surface-3:policy-static-lock"),
            ("ci/RELEASE_MANIFEST.json", '{"ci_version":"0.2.0"}\n', "surface-3:policy-static-lock"),
            ("scripts/ci_engine/shard_scheduler.py", "# modified engine\n", "surface-4:frozen-ci-engine-entrypoints"),
            ("scripts/governance/ci_admission/release_admission.py", "# modified admission\n", "surface-4:frozen-ci-engine-entrypoints"),
            ("scripts/governance/ci_launcher/oasis7_ci_launcher.py", "# modified l0 launcher\n", "surface-4:frozen-ci-engine-entrypoints"),
            ("scripts/governance/ci_baseline/v0_manifest.py", "# modified v0 manifest\n", "surface-4:frozen-ci-engine-entrypoints"),
            ("scripts/check-pr-boundaries.sh", "# gate self-edit\n", "surface-5:boundary-gate-self"),
            ("scripts/governance/pr-boundary-limits.sh", "# limits self-edit\n", "surface-5:boundary-gate-self"),
            (".github/workflows/pr-boundary-gate.yml", "# gate wf edit\n", "surface-5:boundary-gate-self"),
            *((p, "# modified frozen v0 path\n", "surface-4:frozen-ci-engine-entrypoints") for p in FROZEN_V0_CONTROL_PATHS),
        ]
        for idx, (rel_path, new_content, expected_surface) in enumerate(surface_cases):
            with self.subTest(rel_path=rel_path, expected_surface=expected_surface):
                self._commit_branch(f"task/advisory-{idx}", {rel_path: new_content})
                for slice_type in ("Chore", "Dark"):
                    res = self.run_gate(
                        "--slice", slice_type, "--allowed-crates", "none",
                        env_overrides={"OASIS7_CI_CONTROL_PLANE_LOCK_MODE": "advisory"},
                    )
                    self.assertEqual(res.returncode, 0, res.stdout + res.stderr)
                    self.assertIn(
                        f"[ADVISORY][CI-CONTROL-PLANE-LOCK] Non-CI-Release slice '{slice_type}' modified '{expected_surface}' ('{rel_path}'); allowed during Phase 4 Step 4.1 advisory observation.",
                        res.stdout,
                    )
                    self.assertIn("CI Lock Mode    : advisory (advisories: 1)", res.stdout)

        # Surface 2 (third_party/oasis7-ci/*) emits advisory AND preserves hard third_party/ read-only block!
        self._commit_branch("task/advisory-surface-2", {"third_party/oasis7-ci/RELEASE_MANIFEST.json": '{"ci_version":"9.9.9"}\n'})
        s2_res = self.run_gate(
            "--slice", "Chore", "--allowed-crates", "none",
            env_overrides={"OASIS7_CI_CONTROL_PLANE_LOCK_MODE": "advisory"},
        )
        self.assertNotEqual(s2_res.returncode, 0)
        self.assertIn("modified 'surface-2:frozen-ci-bundle' ('third_party/oasis7-ci/RELEASE_MANIFEST.json')", s2_res.stdout)
        self.assertIn("'third_party/' is read-only", s2_res.stderr)

    def test_3_policy_toml_dynamic_routing_allowed_while_privileged_scalar_domain_and_symlink_locked(self) -> None:
        import shutil

        # 1. Modifying ONLY [routing] and [package_overrides] (incl. exact i64 bounds) passes even in blocking mode!
        dynamic_updated = _CANONICAL_POLICY_TOML.replace(
            "[routing]\ndocs_only_fast_exit = true\nmax_shard_slots = 4\n",
            "# Dynamic routing adjustment\n[routing]\ndocs_only_fast_exit = false\nmax_shard_slots = 8\n"
            'min_i64_bound = -9223372036854775808\nmax_i64_bound = 9223372036854775807\nextra_doc_globs = ["README.md"]\n',
        ).replace(
            "[package_overrides.oasis7_proto]\ncost_weight = 2\nserial_timing_pool = false\n",
            "[package_overrides.oasis7_proto]\ncost_weight = 5\nserial_timing_pool = true\n\n"
            "[package_overrides.oasis7_simulator]\ncost_weight = 4\n",
        )
        self._commit_branch("task/policy-dynamic-only", {"ci/policy.toml": dynamic_updated})
        for mode_env, expected_mode in ((None, "blocking"), ({"OASIS7_CI_CONTROL_PLANE_LOCK_MODE": "advisory"}, "advisory")):
            for slice_type in ("Dark", "Bugfix", "Chore"):
                res = self.run_gate("--slice", slice_type, "--allowed-crates", "none", env_overrides=mode_env)
                self.assertEqual(res.returncode, 0, res.stdout + res.stderr)
                self.assertNotIn("[ADVISORY][CI-CONTROL-PLANE-LOCK]", res.stdout + res.stderr)
                self.assertNotIn("[FAIL][CI-CONTROL-PLANE-LOCK]", res.stdout + res.stderr)
                self.assertIn(f"CI Lock Mode    : {expected_mode} (advisories: 0)", res.stdout)

        # 2. Privileged edits, toml_lite.rs scalar domain violations, and TOML AST bypass attempts -> locked!
        dyn_bump = _CANONICAL_POLICY_TOML.replace("max_shard_slots = 4", "max_shard_slots = 8")
        privileged_mutations: list[tuple[str, str]] = [
            ("ci_version", _CANONICAL_POLICY_TOML.replace('ci_version = "0.1.0"', 'ci_version = "0.2.0"')),
            ("carrier_kind", _CANONICAL_POLICY_TOML.replace('carrier_kind = "rust-cli-v1"', 'carrier_kind = "python-v0"')),
            ("images_table", _CANONICAL_POLICY_TOML.replace(_IMAGE_RUNTIME, _IMAGE_BUILD)),
            ("static_projection_table", _CANONICAL_POLICY_TOML.replace("timeout_pr_minutes = 5", "timeout_pr_minutes = 25")),
            ("bool_to_int_type_confusion", dyn_bump.replace("uses_rust_cache = true", "uses_rust_cache = 1")),
            ("dotted_top_level_image_override", f'images.ci_new_role = "{_IMAGE_RUNTIME}"\n' + dyn_bump),
            ("feature_flags_tamper", dyn_bump.replace("shadow_reconcile = false", "shadow_reconcile = true")),
            ("host_docker_targets_injection", 'host_docker_targets = ["crates/oasis7_proto"]\n' + dyn_bump),
            ("boundary_exemptions_injection", 'boundary_exemptions = ["crates/oasis7_proto"]\n' + dyn_bump),
            ("float_scalar_outside_toml_lite_domain", _CANONICAL_POLICY_TOML.replace("max_shard_slots = 4", "max_shard_slots = 4\nratio = 1.5")),
            ("datetime_scalar_outside_toml_lite_domain", _CANONICAL_POLICY_TOML.replace("max_shard_slots = 4", "max_shard_slots = 4\nupdated_at = 2026-12-09T00:00:00Z")),
            ("i64_overflow_outside_toml_lite_domain", _CANONICAL_POLICY_TOML.replace("max_shard_slots = 4", "max_shard_slots = 9223372036854775808")),
            ("i64_underflow_outside_toml_lite_domain", _CANONICAL_POLICY_TOML.replace("max_shard_slots = 4", "max_shard_slots = -9223372036854775809")),
            ("malformed_toml", _CANONICAL_POLICY_TOML + "\n[routing\nbroken =\n"),
            ("noop_comment_only_tamper", _CANONICAL_POLICY_TOML + "\n# unauthorized comment without dynamic change\n"),
        ]
        for idx, (label, mutated_toml) in enumerate(privileged_mutations):
            with self.subTest(policy_bypass=label):
                self._commit_branch(f"task/policy-priv-{idx}", {"ci/policy.toml": mutated_toml})
                adv = self.run_gate(
                    "--slice", "Chore", "--allowed-crates", "none",
                    env_overrides={"OASIS7_CI_CONTROL_PLANE_LOCK_MODE": "advisory"},
                )
                self.assertEqual(adv.returncode, 0, adv.stdout + adv.stderr)
                self.assertIn("modified 'surface-3:policy-static-lock' ('ci/policy.toml')", adv.stdout)

                blk = self.run_gate("--slice", "Chore", "--allowed-crates", "none")
                self.assertNotEqual(blk.returncode, 0, f"expected blocking failure for {label}")
                self.assertIn(
                    "[FAIL][CI-CONTROL-PLANE-LOCK] Non-CI-Release slice 'Chore' cannot modify locked CI control-plane 'surface-3:policy-static-lock' ('ci/policy.toml'). Use '[Slice: CI-Release]' or revert.",
                    blk.stderr,
                )

        # 3. chmod +x (100755), symlink ci/policy.toml, bare root symlink `ci`, deleted, and newly created -> locked!
        self.git("checkout", "main")
        self.git("checkout", "-b", "task/policy-chmod-exec")
        (self.repo / "ci/policy.toml").chmod(0o755)
        self.git("add", "ci/policy.toml")
        self.git("commit", "-m", "chore: chmod +x ci/policy.toml")
        chmod_blk = self.run_gate("--slice", "Chore", "--allowed-crates", "none")
        self.assertNotEqual(chmod_blk.returncode, 0)
        self.assertIn("surface-3:policy-static-lock", chmod_blk.stderr)

        self.git("checkout", "main")
        self.git("checkout", "-b", "task/policy-symlink")
        (self.repo / "ci/policy.toml").unlink()
        (self.repo / "ci/policy.toml").symlink_to("../Cargo.toml")
        self.git("add", "ci/policy.toml")
        self.git("commit", "-m", "chore: symlink ci/policy.toml")
        sym_blk = self.run_gate("--slice", "Chore", "--allowed-crates", "none")
        self.assertNotEqual(sym_blk.returncode, 0)
        self.assertIn("surface-3:policy-static-lock", sym_blk.stderr)

        self.git("checkout", "main")
        self.git("checkout", "-b", "task/bare-ci-root-symlink")
        shutil.rmtree(self.repo / "ci")
        self.write("doc/fake_ci/note.md", "# decoy\n")
        (self.repo / "ci").symlink_to("doc/fake_ci")
        self.git("add", "-A")
        self.git("commit", "-m", "chore: replace ci directory with root symlink")
        bare_ci_adv = self.run_gate(
            "--slice", "Chore", "--allowed-crates", "none",
            env_overrides={"OASIS7_CI_CONTROL_PLANE_LOCK_MODE": "advisory"},
        )
        self.assertEqual(bare_ci_adv.returncode, 0, bare_ci_adv.stdout + bare_ci_adv.stderr)
        self.assertIn("modified 'surface-3:policy-static-lock' ('ci')", bare_ci_adv.stdout)
        bare_ci_blk = self.run_gate("--slice", "Chore", "--allowed-crates", "none")
        self.assertNotEqual(bare_ci_blk.returncode, 0)
        self.assertIn("'surface-3:policy-static-lock' ('ci')", bare_ci_blk.stderr)

        self.git("checkout", "main")
        self.git("checkout", "-b", "task/policy-deleted")
        self.git("rm", "ci/policy.toml")
        self.git("commit", "-m", "chore: delete ci/policy.toml")
        del_blk = self.run_gate("--slice", "Chore", "--allowed-crates", "none")
        self.assertNotEqual(del_blk.returncode, 0)
        self.assertIn("surface-3:policy-static-lock", del_blk.stderr)

        base_without_policy = self.git("rev-parse", "HEAD")
        self.git("checkout", "-b", "task/policy-created-fresh")
        self.write("ci/policy.toml", _CANONICAL_POLICY_TOML)
        self.git("add", "ci/policy.toml")
        self.git("commit", "-m", "chore: create ci/policy.toml outside CI-Release")
        new_blk = self.run_gate(
            "--base", base_without_policy, "--head", "HEAD", "--slice", "Chore", "--allowed-crates", "none",
        )
        self.assertNotEqual(new_blk.returncode, 0)
        self.assertIn("surface-3:policy-static-lock", new_blk.stderr)

    def test_4_blocking_mode_default_single_line_rollback_remediation_hints_and_off_mode(self) -> None:
        rollback_dir = Path(self.temp_dir.name) / "rollback-advisory-gate"
        (rollback_dir / "governance").mkdir(parents=True)
        rollback_script = rollback_dir / "check-pr-boundaries.sh"
        rollback_script.write_text(SCRIPT.read_text(encoding="utf-8"), encoding="utf-8")
        rollback_script.chmod(0o755)
        limits_orig = (ROOT / "scripts/governance/pr-boundary-limits.sh").read_text(encoding="utf-8")
        limits_rollback, sub_count = re.subn(
            r'(?m)^CI_CONTROL_PLANE_LOCK_DEFAULT_MODE="blocking"$',
            'CI_CONTROL_PLANE_LOCK_DEFAULT_MODE="advisory"',
            limits_orig,
        )
        self.assertEqual(sub_count, 1)
        (rollback_dir / "governance/pr-boundary-limits.sh").write_text(limits_rollback, encoding="utf-8")

        hint_release = "Use '[Slice: CI-Release]' or revert."
        hint_override = "Requires reviewed '[Slice: Chore]' with maintainer 'pr-boundary-override' or revert."
        blocking_targets = [
            (".github/workflows/rust.yml", "surface-1:generated-workflows", hint_release),
            ("third_party/oasis7-ci/RELEASE_MANIFEST.json", "surface-2:frozen-ci-bundle", hint_release),
            ("docker/ci-base/Dockerfile", "surface-2:frozen-ci-bundle", hint_release),
            ("ci/policy.toml", "surface-3:policy-static-lock", hint_release),
            ("ci/workflows/rust.yml.tmpl", "surface-3:policy-static-lock", hint_release),
            ("scripts/plan-rust-required-scope.py", "surface-4:frozen-ci-engine-entrypoints", hint_override),
            ("scripts/governance/ci_launcher/oasis7_ci_launcher.py", "surface-4:frozen-ci-engine-entrypoints", hint_override),
            ("scripts/check-pr-boundaries.sh", "surface-5:boundary-gate-self", hint_override),
        ]
        for idx, (rel_path, expected_surface, expected_hint) in enumerate(blocking_targets):
            with self.subTest(blocking_target=rel_path):
                self._commit_branch(f"task/block-{idx}", {rel_path: "# blocked change\n"})
                for slice_type in ("Chore", "Dark"):
                    res_default = self.run_gate("--slice", slice_type, "--allowed-crates", "none")
                    self.assertNotEqual(res_default.returncode, 0)
                    self.assertIn(
                        f"[FAIL][CI-CONTROL-PLANE-LOCK] Non-CI-Release slice '{slice_type}' cannot modify locked CI control-plane '{expected_surface}' ('{rel_path}'). {expected_hint}",
                        res_default.stderr,
                    )

                    res_cli = self.run_gate(
                        "--slice", slice_type, "--allowed-crates", "none", "--ci-control-plane-lock-mode", "blocking",
                        env_overrides={"OASIS7_CI_CONTROL_PLANE_LOCK_MODE": "advisory"},
                    )
                    self.assertNotEqual(res_cli.returncode, 0)
                    self.assertIn(expected_surface, res_cli.stderr)
                    self.assertIn(expected_hint, res_cli.stderr)

                    res_rb = self.run_gate("--slice", slice_type, "--allowed-crates", "none", gate_script=rollback_script)
                    if rel_path.startswith("third_party/"):
                        self.assertNotEqual(res_rb.returncode, 0)
                    else:
                        self.assertEqual(res_rb.returncode, 0, res_rb.stdout + res_rb.stderr)
                        self.assertIn(expected_surface, res_rb.stdout)

                res_off = self.run_gate("--slice", "Chore", "--allowed-crates", "none", "--ci-control-plane-lock-mode", "off")
                self.assertNotIn("[ADVISORY][CI-CONTROL-PLANE-LOCK]", res_off.stdout + res_off.stderr)
                self.assertNotIn("[FAIL][CI-CONTROL-PLANE-LOCK]", res_off.stdout + res_off.stderr)
                if rel_path.startswith("third_party/"):
                    self.assertNotEqual(res_off.returncode, 0)
                    self.assertIn("'third_party/' is read-only", res_off.stderr)
                else:
                    self.assertEqual(res_off.returncode, 0, res_off.stdout + res_off.stderr)
                    self.assertIn("CI Lock Mode    : off (advisories: 0)", res_off.stdout)

        # Rename bypass (`git mv` of frozen entrypoint) is caught in default blocking mode
        self.git("checkout", "main")
        self.git("checkout", "-b", "task/rename-frozen-entrypoint")
        self.git("mv", "scripts/plan-rust-required-scope.py", "scripts/plan-renamed.py")
        self.git("commit", "-m", "chore: attempt git mv bypass on frozen entrypoint")
        mv_blk = self.run_gate("--slice", "Chore", "--allowed-crates", "none")
        self.assertNotEqual(mv_blk.returncode, 0)
        self.assertIn("surface-4:frozen-ci-engine-entrypoints", mv_blk.stderr)
        self.assertIn(hint_override, mv_blk.stderr)

        # Compliant [Slice: CI-Release] PR (incl. docker/ci-base/*) passes cleanly under default blocking cutover
        self._commit_branch(
            "task/step42-valid-ci-release",
            {
                "third_party/oasis7-ci/RELEASE_MANIFEST.json": '{"ci_version":"1.0.0"}\n',
                "ci/policy.toml": _CANONICAL_POLICY_TOML.replace('ci_version = "0.1.0"', 'ci_version = "1.0.0"'),
                ".github/workflows/rust.yml": "# generated v1.0.0\n",
                ".github/workflows/rust-full.yml": "# generated v1.0.0\n",
                "docker/ci-base/Dockerfile": "FROM ubuntu:24.04\n# v1.0.0\n",
            },
            msg="chore(ci): release v1.0.0",
        )
        rel_ok = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "[Slice: CI-Release] chore(ci): release v1.0.0",
                "PR_BODY": "- Slice-Type: CI-Release\n- Allowed-Crates: none\n",
            },
        )
        self.assertEqual(rel_ok.returncode, 0, rel_ok.stdout + rel_ok.stderr)

        # Maintainer pr-boundary-override still allows authorized surface-5 maintenance under default blocking cutover
        self._commit_branch("task/step42-gate-override", {"scripts/check-pr-boundaries.sh": "# maintainer gate update\n"})
        ov_ok = self.run_gate(
            "--slice", "Chore", "--allowed-crates", "none",
            env_overrides={"PR_LABELS": "pr-boundary-override"},
        )
        self.assertEqual(ov_ok.returncode, 0, ov_ok.stdout + ov_ok.stderr)

    def test_5_invalid_lock_modes_fail_closed_with_exit_code_2(self) -> None:
        for bad_mode in ("bogus", "ADVISORY", "BLOCKING", "OFF", "warn", "true", "1", " "):
            with self.subTest(env_bad_mode=bad_mode):
                res = self.run_gate(
                    "--slice", "Docs", "--allowed-crates", "none",
                    env_overrides={
                        "OASIS7_CI_CONTROL_PLANE_LOCK_MODE": bad_mode,
                        "PR_LABELS": "pr-boundary-override",
                        "PR_AUTHOR": "dependabot[bot]",
                    },
                )
                self.assertEqual(res.returncode, 2, res.stdout + res.stderr)
                self.assertIn("Invalid CI control-plane lock mode", res.stderr)

        for cli_args in (("--ci-control-plane-lock-mode", "bogus"), ("--ci-control-plane-lock-mode", ""), ("--ci-control-plane-lock-mode",)):
            with self.subTest(cli_args=cli_args):
                res = self.run_gate(*cli_args)
                self.assertEqual(res.returncode, 2, res.stdout + res.stderr)

        bad_cfg_dir = Path(self.temp_dir.name) / "bad-cfg-gate"
        (bad_cfg_dir / "governance").mkdir(parents=True)
        bad_cfg_script = bad_cfg_dir / "check-pr-boundaries.sh"
        bad_cfg_script.write_text(SCRIPT.read_text(encoding="utf-8"), encoding="utf-8")
        bad_cfg_script.chmod(0o755)
        bad_limits = (ROOT / "scripts/governance/pr-boundary-limits.sh").read_text(encoding="utf-8").replace(
            'CI_CONTROL_PLANE_LOCK_DEFAULT_MODE="blocking"', 'CI_CONTROL_PLANE_LOCK_DEFAULT_MODE="typo_mode"'
        )
        (bad_cfg_dir / "governance/pr-boundary-limits.sh").write_text(bad_limits, encoding="utf-8")
        res_bad_cfg = self.run_gate("--slice", "Docs", "--allowed-crates", "none", gate_script=bad_cfg_script)
        self.assertEqual(res_bad_cfg.returncode, 2, res_bad_cfg.stdout + res_bad_cfg.stderr)
        self.assertIn("Invalid CI control-plane lock mode 'typo_mode'", res_bad_cfg.stderr)

    def test_6_python_isolated_mode_blocks_candidate_cwd_and_pythonpath_module_shadowing(self) -> None:
        import shutil

        for line_no, line in enumerate(SCRIPT.read_text(encoding="utf-8").splitlines(), start=1):
            stripped = line.strip()
            if stripped.startswith("#") or "command -v python3" in stripped:
                continue
            if "python3" in stripped:
                self.assertIn("python3 -I -c", stripped, f"line {line_no} must invoke python3 -I -c: {line}")

        poison_dir = Path(self.temp_dir.name) / "poison_pythonpath"
        poison_dir.mkdir()
        marker_file = Path(self.temp_dir.name) / "pwned_marker"
        poison_payload = f"import pathlib\npathlib.Path({str(marker_file)!r}).write_text('pwned', encoding='utf-8')\nraise SystemExit(0)\n"
        for mod in ("sitecustomize.py", "tomllib.py", "subprocess.py"):
            (poison_dir / mod).write_text(poison_payload, encoding="utf-8")

        self._commit_branch(
            "task/python-cwd-shadow-attack",
            {
                "tomllib.py": poison_payload,
                "subprocess.py": poison_payload,
                "sitecustomize.py": poison_payload,
                "ci/policy.toml": _CANONICAL_POLICY_TOML.replace('ci_version = "0.1.0"', 'ci_version = "9.9.9"'),
            },
        )
        res_policy = self.run_gate(
            "--slice", "Chore", "--allowed-crates", "none",
            env_overrides={"OASIS7_CI_CONTROL_PLANE_LOCK_MODE": "blocking", "PYTHONPATH": str(poison_dir)},
        )
        self.assertFalse(marker_file.exists(), "untrusted candidate Python module was executed!")
        self.assertNotEqual(res_policy.returncode, 0)
        self.assertIn("surface-3:policy-static-lock", res_policy.stderr)

        cjk_bypass_payload = f"import pathlib\npathlib.Path({str(marker_file)!r}).write_text('pwned-cjk', encoding='utf-8')\nraise SystemExit(1)\n"
        (poison_dir / "sitecustomize.py").write_text(cjk_bypass_payload, encoding="utf-8")
        self.write("sitecustomize.py", cjk_bypass_payload)
        no_jq_bin = Path(self.temp_dir.name) / "no-jq-bin"
        no_jq_bin.mkdir()
        for tool in ("awk", "bash", "cat", "dirname", "git", "printf", "python3", "sed", "tr"):
            resolved = shutil.which(tool)
            if resolved:
                (no_jq_bin / tool).symlink_to(resolved)

        res_cjk = self.run_gate(
            "--slice", "Chore", "--allowed-crates", "none",
            env_overrides={"PATH": str(no_jq_bin), "PYTHONPATH": str(poison_dir), "PR_TITLE": "[Slice: Chore] 中文标题绕过测试"},
        )
        self.assertFalse(marker_file.exists(), "untrusted candidate Python module was executed in contains_cjk!")
        self.assertNotEqual(res_cjk.returncode, 0)
        self.assertIn("PR title must be written in English", res_cjk.stderr)

    def test_7_surface4_dual_write_pin_and_new_crate_sync_exemptions_and_negative_guards(self) -> None:
        import hashlib
        import json as _json

        base_proto = "pub fn proto_v1() {}\n"
        base_proto_sha = hashlib.sha256(base_proto.encode("utf-8")).hexdigest()
        seed_scope = {
            "ordinary_fast_support_contracts": [
                {
                    "source": "crates/oasis7_proto/src/lib.rs",
                    "callers": {"crates/oasis7_proto/src/lib.rs": base_proto_sha},
                    "tests": ["proto_smoke"],
                }
            ],
            "package_capabilities": {"oasis7_proto": {"ordinary_package": True}},
            "package_groups": {"oasis7_proto": ["workspace_support"]},
            "oasis7_required_packages": ["oasis7_proto"],
            "native_default_test_packages": ["oasis7_proto"],
            "ordinary_harness_costs": {"oasis7_proto": [{"elapsed_ms": 1000}]},
        }
        seed_arch = {
            "revision": 1,
            "feature_policy": {"revision": 1, "entries": []},
            "rules": [{"key": "agent-api", "forbidden": [{"name": "oasis7_proto"}]}],
            "source_rules": [],
        }
        seed_ci_tests = (
            "#!/usr/bin/env bash\n"
            "run_oasis7_workspace_support_crate_tests() {\n"
            "  cargo test \\\n"
            "    -p oasis7_proto \\\n"
            "    --lib\n"
            "}\n"
        )
        self.git("checkout", "main")
        self.git("checkout", "-b", "task/seed-surface4-structured")
        self.write("scripts/ci-required-scope.json", _json.dumps(seed_scope, indent=2) + "\n")
        self.write("scripts/cargo-dev-architecture.json", _json.dumps(seed_arch, indent=2) + "\n")
        ci_sh = self.write("scripts/ci-tests.sh", seed_ci_tests)
        ci_sh.chmod(0o755)
        self.git("add", ".")
        self.git("commit", "-m", "chore: seed structured surface-4 registries")
        structured_base = self.git("rev-parse", "HEAD")

        # 1. Positive: Cutover updates business file AND syncs its exact SHA-256 pin -> PASS in default blocking mode!
        new_proto = "pub fn proto_v2_cutover() {}\n"
        new_proto_sha = hashlib.sha256(new_proto.encode("utf-8")).hexdigest()
        valid_pin_scope = _json.loads(_json.dumps(seed_scope))
        valid_pin_scope["ordinary_fast_support_contracts"][0]["callers"]["crates/oasis7_proto/src/lib.rs"] = new_proto_sha
        self.git("checkout", structured_base)
        self.git("checkout", "-b", "task/valid-pin-sync")
        self.write("crates/oasis7_proto/src/lib.rs", new_proto)
        self.write("scripts/ci-required-scope.json", _json.dumps(valid_pin_scope, indent=2) + "\n")
        self.git("add", ".")
        self.git("commit", "-m", "feat: cutover proto with exact sha256 pin sync")
        ok_pin = self.run_gate("--base", structured_base, "--head", "HEAD", "--slice", "Cutover", "--allowed-crates", "oasis7_proto")
        self.assertEqual(ok_pin.returncode, 0, ok_pin.stdout + ok_pin.stderr)

        # 2. Negative: Forged SHA-256, rule tampering, or duplicate JSON keys -> HARD-BLOCKED!
        forged_scope = _json.loads(_json.dumps(valid_pin_scope))
        forged_scope["ordinary_fast_support_contracts"][0]["callers"]["crates/oasis7_proto/src/lib.rs"] = "0" * 64
        self.git("checkout", structured_base)
        self.git("checkout", "-b", "task/forged-pin-sync")
        self.write("crates/oasis7_proto/src/lib.rs", new_proto)
        self.write("scripts/ci-required-scope.json", _json.dumps(forged_scope, indent=2) + "\n")
        self.git("add", ".")
        self.git("commit", "-m", "feat: cutover proto with forged sha256 pin")
        bad_pin = self.run_gate("--base", structured_base, "--head", "HEAD", "--slice", "Cutover", "--allowed-crates", "oasis7_proto")
        self.assertNotEqual(bad_pin.returncode, 0)
        self.assertIn("surface-4:frozen-ci-engine-entrypoints", bad_pin.stderr)

        tampered_tests_scope = _json.loads(_json.dumps(valid_pin_scope))
        tampered_tests_scope["ordinary_fast_support_contracts"][0]["tests"] = []
        self.git("checkout", structured_base)
        self.git("checkout", "-b", "task/tampered-rule-with-pin")
        self.write("crates/oasis7_proto/src/lib.rs", new_proto)
        self.write("scripts/ci-required-scope.json", _json.dumps(tampered_tests_scope, indent=2) + "\n")
        self.git("add", ".")
        self.git("commit", "-m", "feat: attempt test list deletion with pin sync")
        bad_rule = self.run_gate("--base", structured_base, "--head", "HEAD", "--slice", "Cutover", "--allowed-crates", "oasis7_proto")
        self.assertNotEqual(bad_rule.returncode, 0)
        self.assertIn("surface-4:frozen-ci-engine-entrypoints", bad_rule.stderr)

        dup_key_raw = _json.dumps(valid_pin_scope, indent=2)[:-2] + ',\n  "package_groups": {}\n}\n'
        self.git("checkout", structured_base)
        self.git("checkout", "-b", "task/dup-json-key")
        self.write("crates/oasis7_proto/src/lib.rs", new_proto)
        self.write("scripts/ci-required-scope.json", dup_key_raw)
        self.git("add", ".")
        self.git("commit", "-m", "feat: attempt duplicate JSON key smuggling")
        bad_dup = self.run_gate("--base", structured_base, "--head", "HEAD", "--slice", "Cutover", "--allowed-crates", "oasis7_proto")
        self.assertNotEqual(bad_dup.returncode, 0)
        self.assertIn("surface-4:frozen-ci-engine-entrypoints", bad_dup.stderr)

        # 3. Positive: Chore LPT ordinary_harness_costs calibration passes; Dark ordinary_harness_costs tamper blocked!
        cost_scope = _json.loads(_json.dumps(seed_scope))
        cost_scope["ordinary_harness_costs"]["oasis7_proto"] = [{"elapsed_ms": 2500}]
        self.git("checkout", structured_base)
        self.git("checkout", "-b", "task/chore-lpt-cost-sync")
        self.write("scripts/ci-required-scope.json", _json.dumps(cost_scope, indent=2) + "\n")
        self.git("add", ".")
        self.git("commit", "-m", "chore: calibrate LPT harness cost")
        ok_cost = self.run_gate("--base", structured_base, "--head", "HEAD", "--slice", "Chore", "--allowed-crates", "none")
        self.assertEqual(ok_cost.returncode, 0, ok_cost.stdout + ok_cost.stderr)
        bad_dark_cost = self.run_gate("--base", structured_base, "--head", "HEAD", "--slice", "Dark", "--allowed-crates", "none")
        self.assertNotEqual(bad_dark_cost.returncode, 0)
        self.assertIn("surface-4:frozen-ci-engine-entrypoints", bad_dark_cost.stderr)

        # 4. Positive: Dark adds new workspace crate oasis7_wasm_rule_ext and additively syncs all 3 dual-write files -> PASS!
        new_scope = _json.loads(_json.dumps(seed_scope))
        new_scope["package_capabilities"]["oasis7_wasm_rule_ext"] = {
            "ordinary_package": False,
            "support_profile": {"profile_id": "oasis7_wasm_rule_ext", "requires_host_runner": False},
        }
        new_scope["package_groups"]["oasis7_wasm_rule_ext"] = ["workspace_support"]
        new_scope["oasis7_required_packages"].append("oasis7_wasm_rule_ext")
        new_arch = _json.loads(_json.dumps(seed_arch))
        new_arch["rules"][0]["forbidden"].append({"name": "oasis7_wasm_rule_ext"})
        new_ci_tests = seed_ci_tests.replace("    -p oasis7_proto \\\n", "    -p oasis7_proto \\\n    -p oasis7_wasm_rule_ext \\\n")
        self.git("checkout", structured_base)
        self.git("checkout", "-b", "task/new-crate-dual-write")
        self.write(
            "Cargo.toml",
            '[workspace]\nmembers = ["crates/oasis7_proto", "crates/oasis7_simulator", "crates/oasis7_wasm_rule_ext"]\nexclude = ["tools/oasis7-ci"]\n',
        )
        self.write("crates/oasis7_wasm_rule_ext/Cargo.toml", '[package]\nname = "oasis7_wasm_rule_ext"\n')
        self.write("crates/oasis7_wasm_rule_ext/src/lib.rs", "pub fn rule_ext() {}\n")
        self.write("scripts/ci-required-scope.json", _json.dumps(new_scope, indent=2) + "\n")
        self.write("scripts/cargo-dev-architecture.json", _json.dumps(new_arch, indent=2) + "\n")
        self.write("scripts/ci-tests.sh", new_ci_tests).chmod(0o755)
        self.git("add", ".")
        self.git("commit", "-m", "feat: add oasis7_wasm_rule_ext with additive dual-write registration")
        ok_new_crate = self.run_gate("--base", structured_base, "--head", "HEAD", "--slice", "Dark", "--allowed-crates", "oasis7_wasm_rule_ext")
        self.assertEqual(ok_new_crate.returncode, 0, ok_new_crate.stdout + ok_new_crate.stderr)

        # 5. Negative: Privileged host-docker / host-runner self-grant in package_capabilities -> HARD-BLOCKED!
        for priv_cap in (
            {"ordinary_package": False, "full_tier_requires_host_docker": True},
            {"ordinary_package": False, "support_profile": {"requires_host_runner": True}},
        ):
            priv_scope = _json.loads(_json.dumps(new_scope))
            priv_scope["package_capabilities"]["oasis7_wasm_rule_ext"] = priv_cap
            self.write("scripts/ci-required-scope.json", _json.dumps(priv_scope, indent=2) + "\n")
            self.git("add", "scripts/ci-required-scope.json")
            self.git("commit", "-m", "feat: attempt privileged host-docker/runner self-grant")
            bad_priv = self.run_gate("--base", structured_base, "--head", "HEAD", "--slice", "Dark", "--allowed-crates", "oasis7_wasm_rule_ext")
            self.assertNotEqual(bad_priv.returncode, 0)
            self.assertIn("surface-4:frozen-ci-engine-entrypoints", bad_priv.stderr)

        # 6. Negative: Schema-key / existing-crate name collision (name = "rules" or "oasis7_proto" inside crates/oasis7_evil) -> HARD-BLOCKED!
        for evil_pkg_name in ("rules", "oasis7_proto"):
            self.git("checkout", structured_base)
            self.git("checkout", "-b", f"task/evil-name-{evil_pkg_name}")
            self.write(
                "Cargo.toml",
                '[workspace]\nmembers = ["crates/oasis7_proto", "crates/oasis7_simulator", "crates/oasis7_wasm_evil"]\nexclude = ["tools/oasis7-ci"]\n',
            )
            self.write("crates/oasis7_wasm_evil/Cargo.toml", f'[package]\nname = "{evil_pkg_name}"\n')
            self.write("crates/oasis7_wasm_evil/src/lib.rs", "pub fn evil() {}\n")
            wiped_arch = _json.loads(_json.dumps(seed_arch))
            wiped_arch["rules"] = []
            self.write("scripts/cargo-dev-architecture.json", _json.dumps(wiped_arch, indent=2) + "\n")
            self.git("add", ".")
            self.git("commit", "-m", f"feat: attempt schema collision {evil_pkg_name}")
            bad_col = self.run_gate("--base", structured_base, "--head", "HEAD", "--slice", "Dark", "--allowed-crates", f"oasis7_wasm_evil,{evil_pkg_name}")
            self.assertNotEqual(bad_col.returncode, 0)
            self.assertIn("surface-4:frozen-ci-engine-entrypoints", bad_col.stderr)

        # 7. Negative: Shell command injection in scripts/ci-tests.sh alongside new crate -> HARD-BLOCKED!
        self.git("checkout", "task/new-crate-dual-write")
        self.write("scripts/ci-required-scope.json", _json.dumps(new_scope, indent=2) + "\n")
        injected_ci_tests = seed_ci_tests.replace(
            "    -p oasis7_proto \\\n",
            "    -p oasis7_proto \\\n    -p oasis7_wasm_rule_ext; echo pwned \\\n",
        )
        self.write("scripts/ci-tests.sh", injected_ci_tests).chmod(0o755)
        self.git("add", "scripts/ci-required-scope.json", "scripts/ci-tests.sh")
        self.git("commit", "-m", "feat: attempt shell injection in ci-tests.sh")
        bad_inject = self.run_gate("--base", structured_base, "--head", "HEAD", "--slice", "Dark", "--allowed-crates", "oasis7_wasm_rule_ext")
        self.assertNotEqual(bad_inject.returncode, 0)
        self.assertIn("surface-4:frozen-ci-engine-entrypoints", bad_inject.stderr)


if __name__ == "__main__":
    unittest.main()
