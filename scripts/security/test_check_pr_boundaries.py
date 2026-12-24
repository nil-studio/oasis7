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
        self.write(
            "doc/requirements.prd.md",
            "# Fixture Requirements\n\n"
            "### REQ-FIX-001\n"
            "Trace ID: O7-REQ-4c622b94-22bd-4559-9595-6b134bdc00b1\n\n"
            "### REQ-FIX-002\n"
            "Trace ID: O7-REQ-95ce5d57-0a42-48eb-9ca2-fd7d6a56ef43\n",
        )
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
            "OASIS7_TRACE_REFS_GATE_MODE",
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
            "- Trace-Refs: O7-REQ-4c622b94-22bd-4559-9595-6b134bdc00b1\n"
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

        # Trace-Refs: N/A is rejected on zero-diff Dark/Adapter/Cutover Drafts under blocking mode
        na_zero_diff_body = (
            "## Boundary Metadata (Machine-Checked)\n"
            "- Slice-Type: Dark\n"
            "- Allowed-Crates: oasis7_simulator, oasis7_world_state\n"
            "- Trace-Refs: N/A (internal refactor bypass attempt)\n"
        )
        na_zero_diff_res = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "[Slice: Dark] feat(sim): na trace on draft",
                "PR_BODY": na_zero_diff_body,
            }
        )
        self.assertNotEqual(na_zero_diff_res.returncode, 0)
        self.assertIn("does not allow 'Trace-Refs: N/A' or 'none'", na_zero_diff_res.stderr)

        # Syntactically valid but undeclared UUID v4 fails closed even on zero-diff Draft
        undecl_zero_diff_body = (
            "## Boundary Metadata (Machine-Checked)\n"
            "- Slice-Type: Dark\n"
            "- Allowed-Crates: oasis7_simulator, oasis7_world_state\n"
            "- Trace-Refs: O7-REQ-deadbeef-1234-4123-8123-123456789abc\n"
        )
        undecl_zero_diff_res = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "[Slice: Dark] feat(sim): forged uuid on draft",
                "PR_BODY": undecl_zero_diff_body,
            }
        )
        self.assertNotEqual(undecl_zero_diff_res.returncode, 0)
        self.assertIn("Undeclared Trace ID 'O7-REQ-deadbeef-1234-4123-8123-123456789abc'", undecl_zero_diff_res.stderr)

        # Missing Trace-Refs on zero-diff business Draft fails upfront under default blocking mode
        missing_zero_diff_trace_body = (
            "## Boundary Metadata (Machine-Checked)\n"
            "- Slice-Type: Dark\n"
            "- Allowed-Crates: oasis7_simulator, oasis7_world_state\n"
        )
        missing_zero_diff_trace = self.run_gate(
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "[Slice: Dark] feat(sim): missing trace on draft",
                "PR_BODY": missing_zero_diff_trace_body,
            }
        )
        self.assertNotEqual(missing_zero_diff_trace.returncode, 0)
        self.assertIn("[FAIL][TRACE-REFS]", missing_zero_diff_trace.stderr)

        # Advisory mode allows zero-diff Draft with warning
        adv_zero_diff_trace = self.run_gate(
            "--trace-refs-gate-mode",
            "advisory",
            env_overrides={
                "GITHUB_ACTIONS": "true",
                "PR_TITLE": "[Slice: Dark] feat(sim): advisory trace on draft",
                "PR_BODY": missing_zero_diff_trace_body,
            },
        )
        self.assertEqual(adv_zero_diff_trace.returncode, 0, adv_zero_diff_trace.stdout + adv_zero_diff_trace.stderr)
        self.assertIn("[ADVISORY][TRACE-REFS]", adv_zero_diff_trace.stdout)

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
            "- **Trace-Refs:** `O7-REQ-4c622b94-22bd-4559-9595-6b134bdc00b1`\n"
        )
        res = self.run_gate(env_overrides={"GITHUB_ACTIONS": "true", "PR_TITLE": "[Slice: Dark] feat(sim): add unwired dark slice", "PR_BODY": body})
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
        self.write(
            "doc/requirements.prd.md",
            "# Fixture Requirements\n\n"
            "### REQ-FIX-001\n"
            "Trace ID: O7-REQ-4c622b94-22bd-4559-9595-6b134bdc00b1\n\n"
            "### REQ-FIX-002\n"
            "Trace ID: O7-REQ-95ce5d57-0a42-48eb-9ca2-fd7d6a56ef43\n",
        )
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

    def test_all_real_workspace_members_map_to_valid_static_ring(self) -> None:
        import tomllib
        cargo_data = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
        excludes = set(cargo_data.get("workspace", {}).get("exclude", []))
        active_pkg_names: list[str] = []
        for member in cargo_data.get("workspace", {}).get("members", []):
            paths = sorted(ROOT.glob(member)) if any(c in member for c in "*?[") else [ROOT / member]
            for p in paths:
                rel = p.relative_to(ROOT).as_posix()
                if rel in excludes or not (p / "Cargo.toml").is_file():
                    continue
                pkg = tomllib.loads((p / "Cargo.toml").read_text(encoding="utf-8"))
                active_pkg_names.append(pkg["package"]["name"])

        self.assertGreaterEqual(len(active_pkg_names), 60)
        probe = subprocess.run(
            [
                "bash",
                "-c",
                f'eval "$(awk "/^crate_to_ring_static\\(\\)/,/^\\}}$/" "{SCRIPT}")"; '
                + "for c in "
                + " ".join(active_pkg_names)
                + '; do echo "$c:$(crate_to_ring_static "$c")"; done',
            ],
            check=True,
            text=True,
            capture_output=True,
        )
        unmapped = [
            line.split(":", 1)[0]
            for line in probe.stdout.splitlines()
            if line.endswith(":-1")
        ]
        self.assertEqual(
            unmapped,
            [],
            f"Active workspace members missing from crate_to_ring_static in check-pr-boundaries.sh: {unmapped}",
        )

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


    def test_cutover_blocks_new_dark_markers_and_retired_related_issue_dark_markers(self) -> None:
        self.git("checkout", "-b", "task/dark-lifecycle")
        self.write("crates/oasis7_proto/src/lib.rs", "// dark: #9836\npub fn proto_v1() {}\n")
        self.write("crates/oasis7_simulator/src/lib.rs", "// dark: #9836\npub fn sim_v1() {}\n")
        self.git("add", ".")
        self.git("commit", "-m", "seed dark markers on base")
        base_with_dark = self.git("rev-parse", "HEAD")

        # 1) Cutover adding a new `// dark:` marker -> BLOCKED
        self.git("checkout", "-b", "task/cutover-adds-dark")
        self.write("crates/oasis7_proto/src/lib.rs", "pub fn proto_v1() {}\n// dark: #9999\npub fn sneaking_dark() {}\n")
        self.git("add", ".")
        self.git("commit", "-m", "feat: bad cutover adding dark")
        res_new_dark = self.run_gate(
            "--base", base_with_dark, "--head", "HEAD", "--slice", "Cutover", "--allowed-crates", "oasis7_proto"
        )
        self.assertNotEqual(res_new_dark.returncode, 0)
        self.assertIn("[FAIL][DARK-MARKER]", res_new_dark.stderr)

        # 2) Final Cutover touching oasis7_proto while leaving `// dark: #9836` in oasis7_proto -> BLOCKED
        self.git("checkout", base_with_dark)
        self.git("checkout", "-b", "task/cutover-leaves-dark")
        self.write("crates/oasis7_proto/src/lib.rs", "// dark: #9836\npub fn proto_v1() { let _ = 1; }\n")
        self.git("add", ".")
        self.git("commit", "-m", "feat: cutover forgetting to clean dark comment")
        cutover_body = (
            "- Slice-Type: Cutover\n"
            "- Allowed-Crates: oasis7_proto\n"
            "- Active-Path-Impact: proto_v1\n"
            "- Related-Issue: Refs #9836\n"
            "- Planned-Slice: PR 3/3\n"
            "- Trace refs: O7-REQ-4c622b94-22bd-4559-9595-6b134bdc00b1\n"
        )
        res_retained = self.run_gate(
            "--base", base_with_dark, "--head", "HEAD",
            env_overrides={"GITHUB_ACTIONS": "true", "PR_TITLE": "[Slice: Cutover] feat: cutover slice", "PR_BODY": cutover_body},
        )
        self.assertNotEqual(res_retained.returncode, 0)
        self.assertIn("retains `// dark: #9836` inside touched crate 'oasis7_proto'", res_retained.stderr)

        # Accepted case/spacing/prose variants (`// Dark: #9836`, `// dark : #9836`, `// dark: retire after #9836`) are also caught
        for variant_marker in ("// Dark: #9836", "// dark : #9836", "// dark: retire after #9836"):
            self.write("crates/oasis7_proto/src/lib.rs", f"{variant_marker}\npub fn proto_v1() {{ let _ = 1; }}\n")
            self.git("add", ".")
            self.git("commit", "-m", f"test: cutover variant {variant_marker}")
            res_var = self.run_gate(
                "--base", base_with_dark, "--head", "HEAD",
                env_overrides={"GITHUB_ACTIONS": "true", "PR_TITLE": "[Slice: Cutover] feat: cutover slice", "PR_BODY": cutover_body},
            )
            self.assertNotEqual(res_var.returncode, 0, f"expected {variant_marker} to fail Cutover retirement")
            self.assertIn("[FAIL][DARK-MARKER]", res_var.stderr)

        # 3) Cleaning touched crate oasis7_proto passes while emitting advisory WARN for untouched oasis7_simulator
        self.write("crates/oasis7_proto/src/lib.rs", "pub fn proto_v1() { let _ = 1; }\n")
        self.git("add", ".")
        self.git("commit", "-m", "chore: retire dark marker in touched crate")
        res_cleaned = self.run_gate(
            "--base", base_with_dark, "--head", "HEAD",
            env_overrides={"GITHUB_ACTIONS": "true", "PR_TITLE": "[Slice: Cutover] feat: cutover slice", "PR_BODY": cutover_body},
        )
        self.assertEqual(res_cleaned.returncode, 0, res_cleaned.stdout + res_cleaned.stderr)
        self.assertIn("[WARN][DARK-MARKER] Untouched crate 'oasis7_simulator'", res_cleaned.stdout)
        # 4) Ordinary prose / doc comments starting with "Dark" without `// dark:` colon delimiter must pass Bugfix/Cutover
        self.write("crates/oasis7_proto/src/lib.rs", "/// Dark passive backing\n// Dark mode uses alternate palette.\npub fn proto_v1() {}\n")
        self.git("add", ".")
        self.git("commit", "-m", "fix: prose dark comment")
        res_prose = self.run_gate("--base", base_with_dark, "--head", "HEAD", "--slice", "Bugfix", "--allowed-crates", "oasis7_proto")
        self.assertEqual(res_prose.returncode, 0, res_prose.stdout + res_prose.stderr)

        # 5) Bugfix editing code on an existing inline `// dark: #1234` line passes, while duplicating it onto a new line fails
        self.git("checkout", base_with_dark)
        self.git("checkout", "-b", "task/inline-dark-base")
        self.write("crates/oasis7_proto/src/lib.rs", "pub fn proto_v1() {} // dark: #1234\n")
        self.git("add", ".")
        self.git("commit", "-m", "seed inline dark marker")
        inline_base = self.git("rev-parse", "HEAD")

        self.git("checkout", "-b", "task/bugfix-retained-inline-dark")
        self.write("crates/oasis7_proto/src/lib.rs", "pub fn proto_v1() { let _x = 42; } // dark: #1234\n")
        self.git("add", ".")
        self.git("commit", "-m", "fix: edit body without adding new dark marker")
        res_retained_inline = self.run_gate(
            "--base", inline_base, "--head", "HEAD", "--slice", "Bugfix", "--allowed-crates", "oasis7_proto"
        )
        self.assertEqual(res_retained_inline.returncode, 0, res_retained_inline.stdout + res_retained_inline.stderr)

        self.write(
            "crates/oasis7_proto/src/lib.rs",
            "pub fn proto_v1() { let _x = 42; } // dark: #1234\npub fn proto_v2() {} // dark: #1234\n",
        )
        self.git("add", ".")
        self.git("commit", "-m", "fix: sneak second dark marker with same issue")
        res_dup_inline = self.run_gate(
            "--base", inline_base, "--head", "HEAD", "--slice", "Bugfix", "--allowed-crates", "oasis7_proto"
        )
        self.assertNotEqual(res_dup_inline.returncode, 0)
        self.assertIn("[FAIL][DARK-MARKER]", res_dup_inline.stderr)

        # 6) Multiline raw strings containing `// dark: #9836` and test_support/*_test_stub files must NOT misfire
        self.git("checkout", inline_base)
        self.git("checkout", "-b", "task/raw-string-and-test-support")
        self.write(
            "crates/oasis7_proto/src/lib.rs",
            'pub fn proto_v1() {} // dark: #1234\n'
            'pub const FIXTURE: &str = r#"\n// dark: #9836\n// dark: sample annotation\n"#;\n',
        )
        self.write("crates/oasis7_proto/src/test_support.rs", "// dark: #9999\npub fn helper() {}\n")
        self.write("crates/oasis7_proto/src/foo_test_support.rs", "// dark: #9999\npub fn helper2() {}\n")
        self.write("crates/oasis7_proto/src/bar_test_stub.rs", "// dark: #9999\npub fn stub() {}\n")
        self.git("add", ".")
        self.git("commit", "-m", "fix: raw string fixture and test_support modules")
        res_raw_and_test = self.run_gate(
            "--base", inline_base, "--head", "HEAD", "--slice", "Bugfix", "--allowed-crates", "oasis7_proto"
        )
        self.assertEqual(res_raw_and_test.returncode, 0, res_raw_and_test.stdout + res_raw_and_test.stderr)

        # Final Cutover for #9836 also ignores `// dark: #9836` inside multiline raw strings
        res_cutover_raw = self.run_gate(
            "--base", inline_base, "--head", "HEAD",
            env_overrides={"GITHUB_ACTIONS": "true", "PR_TITLE": "[Slice: Cutover] feat: cutover slice", "PR_BODY": cutover_body},
        )
        self.assertEqual(res_cutover_raw.returncode, 0, res_cutover_raw.stdout + res_cutover_raw.stderr)

        # 7) Markdown-emphasized `- **Planned-Slice:** PR 1/3` is recognized as intermediate Cutover
        self.git("checkout", base_with_dark)
        self.git("checkout", "-b", "task/bold-planned-slice")
        self.write("crates/oasis7_proto/src/lib.rs", "// dark: #9836\npub fn proto_v1() { let _ = 7; }\n")
        self.git("add", ".")
        self.git("commit", "-m", "feat: intermediate cutover 1/3 with bold metadata")
        bold_intermediate_body = (
            "- **Slice-Type:** Cutover\n"
            "- **Allowed-Crates:** oasis7_proto\n"
            "- **Active-Path-Impact:** proto_v1\n"
            "- **Related-Issue:** Refs #9836\n"
            "- **Planned-Slice:** PR 1/3\n"
            "- **Trace refs:** O7-REQ-4c622b94-22bd-4559-9595-6b134bdc00b1\n"
        )
        res_bold_inter = self.run_gate(
            "--base", base_with_dark, "--head", "HEAD",
            env_overrides={"GITHUB_ACTIONS": "true", "PR_TITLE": "[Slice: Cutover] feat: intermediate cutover", "PR_BODY": bold_intermediate_body},
        )
        self.assertEqual(res_bold_inter.returncode, 0, res_bold_inter.stdout + res_bold_inter.stderr)

        # Changing `- **Planned-Slice:** PR 3/3` (bold final slice) properly triggers retirement check
        bold_final_body = bold_intermediate_body.replace("PR 1/3", "PR 3/3")
        res_bold_final = self.run_gate(
            "--base", base_with_dark, "--head", "HEAD",
            env_overrides={"GITHUB_ACTIONS": "true", "PR_TITLE": "[Slice: Cutover] feat: final cutover", "PR_BODY": bold_final_body},
        )
        self.assertNotEqual(res_bold_final.returncode, 0)
        self.assertIn("[FAIL][DARK-MARKER]", res_bold_final.stderr)

    def test_trace_refs_validation_and_cargo_toml_ring_fallback(self) -> None:
        # 1) Malformed O7-REQ-* or reserved example ID in PR body -> BLOCKED
        self.git("checkout", "-b", "task/trace-and-ring")
        self.write(
            "crates/oasis7_page_store/Cargo.toml",
            '[package]\nname = "oasis7_page_store"\nversion = "0.1.0"\n\n'
            '[package.metadata.ci]\nsplit_from = "oasis7_distfs"\n',
        )
        self.write("crates/oasis7_page_store/src/lib.rs", "// dark: #8601\npub fn page_store() {}\n")
        self.write("crates/oasis7_viewer/src/lib.rs", "pub fn viewer_v2() {}\n")
        self.git("add", ".")
        self.git("commit", "-m", "feat: split page_store from L0 distfs and touch L3 viewer")

        # Because oasis7_page_store inherits L0 from split_from = "oasis7_distfs", combining it with L3 oasis7_viewer must trigger ring span 3 > 2!
        span_fail = self.run_gate("--slice", "Dark", "--allowed-crates", "oasis7_page_store,oasis7_viewer")
        self.assertNotEqual(span_fail.returncode, 0)
        self.assertIn("L0 -> L3", span_fail.stderr)
        # Explicit slice_ring after split_from must override split_from deterministically regardless of key order
        self.write(
            "crates/oasis7_page_store/Cargo.toml",
            '[package]\nname = "oasis7_page_store"\nversion = "0.1.0"\n\n'
            '[package.metadata.ci]\nsplit_from = "oasis7_distfs"\nslice_ring = "L2"\n',
        )
        self.git("add", ".")
        self.git("commit", "-m", "feat: explicit slice_ring after split_from")
        span_override_ok = self.run_gate("--slice", "Dark", "--allowed-crates", "oasis7_page_store,oasis7_viewer")
        self.assertEqual(span_override_ok.returncode, 0, span_override_ok.stdout + span_override_ok.stderr)

        # Transitive split_from through a metadata-defined parent inherits parent's L0 ring, and cycle terminates safely
        self.write(
            "crates/oasis7_page_store/Cargo.toml",
            '[package]\nname = "oasis7_page_store"\nversion = "0.1.0"\n\n'
            '[package.metadata.ci]\nslice_ring = "L0"\n',
        )
        self.write(
            "crates/oasis7_page_cache/Cargo.toml",
            '[package]\nname = "oasis7_page_cache"\nversion = "0.1.0"\n\n'
            '[package.metadata.ci]\nsplit_from = "oasis7_page_store"\n',
        )
        self.write("crates/oasis7_page_cache/src/lib.rs", "// dark: #8601\npub fn page_cache() {}\n")
        self.git("add", ".")
        self.git("commit", "-m", "feat: child split_from metadata-defined parent")
        transitive_fail = self.run_gate(
            "--slice", "Dark", "--allowed-crates", "oasis7_page_store,oasis7_page_cache,oasis7_viewer"
        )
        self.assertNotEqual(transitive_fail.returncode, 0)
        self.assertIn("L0 -> L3", transitive_fail.stderr)

        # Single-quoted TOML literal strings (`slice_ring = 'L0'`, `split_from = 'oasis7_page_store'`) and inline tables also resolve
        self.write(
            "crates/oasis7_page_store/Cargo.toml",
            "[package]\nname = 'oasis7_page_store'\nversion = '0.1.0'\n"
            "metadata.ci = { slice_ring = 'L0' }\n",
        )
        self.write(
            "crates/oasis7_page_cache/Cargo.toml",
            "[package]\nname = 'oasis7_page_cache'\nversion = '0.1.0'\n\n"
            "[package.metadata.ci]\nsplit_from = 'oasis7_page_store'\n",
        )
        self.git("add", ".")
        self.git("commit", "-m", "test: single-quoted TOML literal strings and inline metadata table")
        single_quote_fail = self.run_gate(
            "--slice", "Dark", "--allowed-crates", "oasis7_page_store,oasis7_page_cache,oasis7_viewer"
        )
        self.assertNotEqual(single_quote_fail.returncode, 0)
        self.assertIn("L0 -> L3", single_quote_fail.stderr)

        # Mutual split_from cycle terminates cleanly without infinite recursion
        self.git("checkout", "main")
        self.git("checkout", "-b", "task/split-cycle")
        self.write(
            "crates/oasis7_cycle_a/Cargo.toml",
            '[package]\nname = "oasis7_cycle_a"\nversion = "0.1.0"\n\n'
            '[package.metadata.ci]\nsplit_from = "oasis7_cycle_b"\n',
        )
        self.write("crates/oasis7_cycle_a/src/lib.rs", "// dark: #8601\npub fn a() {}\n")
        self.write(
            "crates/oasis7_cycle_b/Cargo.toml",
            '[package]\nname = "oasis7_cycle_b"\nversion = "0.1.0"\n\n'
            '[package.metadata.ci]\nsplit_from = "oasis7_cycle_a"\n',
        )
        self.write("crates/oasis7_cycle_b/src/lib.rs", "// dark: #8601\npub fn b() {}\n")
        self.git("add", ".")
        self.git("commit", "-m", "test: split_from cycle safety")
        cycle_res = self.run_gate("--slice", "Dark", "--allowed-crates", "oasis7_cycle_a,oasis7_cycle_b")
        self.assertEqual(cycle_res.returncode, 0, cycle_res.stdout + cycle_res.stderr)
        self.assertIn("oasis7_cycle_a(L?)", cycle_res.stdout)

        # Touching only oasis7_page_store (L0) with malformed Trace ID -> BLOCKED
        self.git("checkout", "main")
        self.git("checkout", "-b", "task/trace-check")
        self.write("crates/oasis7_proto/src/lib.rs", "// dark: #8600\npub fn proto_v2() {}\n")
        self.git("add", ".")
        self.git("commit", "-m", "feat: dark slice with trace check")

        bad_example_body = (
            "- Slice-Type: Dark\n- Allowed-Crates: oasis7_proto\n- Active-Path-Impact: None\n"
            "- Trace refs: O7-REQ-7b97fe34-2be1-4b6c-9e8a-54fb03b52c16\n"
        )
        res_ex = self.run_gate(env_overrides={"GITHUB_ACTIONS": "true", "PR_TITLE": "[Slice: Dark] feat: dark example trace", "PR_BODY": bad_example_body})
        self.assertNotEqual(res_ex.returncode, 0)
        self.assertIn("reserved specification example Trace ID", res_ex.stderr)

        missing_trace_body = "- Slice-Type: Dark\n- Allowed-Crates: oasis7_proto\n- Active-Path-Impact: None\n"
        res_default_blk = self.run_gate(env_overrides={"GITHUB_ACTIONS": "true", "PR_TITLE": "[Slice: Dark] feat: dark missing trace", "PR_BODY": missing_trace_body})
        self.assertNotEqual(res_default_blk.returncode, 0)
        self.assertIn("[FAIL][TRACE-REFS]", res_default_blk.stderr)

        res_adv = self.run_gate(
            "--trace-refs-gate-mode", "advisory",
            env_overrides={"GITHUB_ACTIONS": "true", "PR_TITLE": "[Slice: Dark] feat: dark missing trace", "PR_BODY": missing_trace_body},
        )
        self.assertEqual(res_adv.returncode, 0, res_adv.stdout + res_adv.stderr)
        self.assertIn("[ADVISORY][TRACE-REFS]", res_adv.stdout)

        res_off = self.run_gate(
            "--trace-refs-gate-mode", "off",
            env_overrides={"GITHUB_ACTIONS": "true", "PR_TITLE": "[Slice: Dark] feat: dark missing trace", "PR_BODY": missing_trace_body},
        )
        self.assertEqual(res_off.returncode, 0, res_off.stdout + res_off.stderr)
        self.assertNotIn("[ADVISORY][TRACE-REFS]", res_off.stdout)

        # Valid Trace IDs wrapped in Markdown bold/italic (**O7-REQ-...** / *O7-REQ-...*) pass in blocking mode
        bold_trace_body = (
            "- Slice-Type: Dark\n- Allowed-Crates: oasis7_proto\n- Active-Path-Impact: None\n"
            "- Trace refs: **O7-REQ-4c622b94-22bd-4559-9595-6b134bdc00b1**, *O7-REQ-95ce5d57-0a42-48eb-9ca2-fd7d6a56ef43*, "
            "_O7-REQ-4c622b94-22bd-4559-9595-6b134bdc00b1_, __O7-REQ-95ce5d57-0a42-48eb-9ca2-fd7d6a56ef43__\n"
        )
        res_bold_ok = self.run_gate(
            "--trace-refs-gate-mode", "blocking",
            env_overrides={"GITHUB_ACTIONS": "true", "PR_TITLE": "[Slice: Dark] feat: dark bold trace", "PR_BODY": bold_trace_body},
        )
        self.assertEqual(res_bold_ok.returncode, 0, res_bold_ok.stdout + res_bold_ok.stderr)

        # Malformed Trace ID wrapped in Markdown bold (**O7-REQ-BAD**) still fails
        bold_bad_body = (
            "- Slice-Type: Dark\n- Allowed-Crates: oasis7_proto\n- Active-Path-Impact: None\n"
            "- Trace refs: **O7-REQ-4c622b94-bad**\n"
        )
        res_bold_bad = self.run_gate(env_overrides={"GITHUB_ACTIONS": "true", "PR_TITLE": "[Slice: Dark] feat: dark malformed trace", "PR_BODY": bold_bad_body})
        self.assertNotEqual(res_bold_bad.returncode, 0)
        self.assertIn("Malformed Trace ID 'O7-REQ-4c622b94-bad'", res_bold_bad.stderr)

        # Remove transitional // dark: marker before testing Cutover and Bugfix slices on this branch
        self.write("crates/oasis7_proto/src/lib.rs", "pub fn proto_v2() {}\n")
        self.git("add", ".")
        self.git("commit", "-m", "feat: clean active code for slice trace checks")

        # Trace-Refs: N/A and none are rejected on Dark, Adapter, and Cutover in blocking mode
        for biz_slice in ("Dark", "Adapter", "Cutover"):
            for na_val in ("N/A (internal refactor)", "none"):
                na_biz_body = (
                    f"- Slice-Type: {biz_slice}\n- Allowed-Crates: oasis7_proto\n"
                    f"- Active-Path-Impact: None\n- Trace-Refs: {na_val}\n"
                )
                res_na_biz = self.run_gate(env_overrides={"GITHUB_ACTIONS": "true", "PR_TITLE": f"[Slice: {biz_slice}] feat: na trace check", "PR_BODY": na_biz_body})
                self.assertNotEqual(res_na_biz.returncode, 0, f"{biz_slice} with {na_val} must fail")
                self.assertIn("does not allow 'Trace-Refs: N/A' or 'none'", res_na_biz.stderr)

        # Chore and Bugfix still pass without O7-REQ-* or with N/A when no undeclared ID is cited
        for non_biz_slice in ("Chore", "Bugfix"):
            non_biz_body = (
                f"- Slice-Type: {non_biz_slice}\n- Allowed-Crates: oasis7_proto\n"
                "- Active-Path-Impact: None\n- Trace-Refs: N/A\n"
            )
            res_non_biz = self.run_gate(env_overrides={"GITHUB_ACTIONS": "true", "PR_TITLE": f"[Slice: {non_biz_slice}] chore: non-biz trace check", "PR_BODY": non_biz_body})
            self.assertEqual(res_non_biz.returncode, 0, res_non_biz.stdout + res_non_biz.stderr)

        # Undeclared valid UUID v4 fails closed even on Chore and even under advisory mode
        forged_chore_body = (
            "- Slice-Type: Chore\n- Allowed-Crates: oasis7_proto\n"
            "- Trace-Refs: O7-REQ-deadbeef-1234-4123-8123-123456789abc\n"
        )
        res_forged_chore = self.run_gate(
            "--trace-refs-gate-mode", "advisory",
            env_overrides={"GITHUB_ACTIONS": "true", "PR_TITLE": "[Slice: Chore] chore: forged uuid", "PR_BODY": forged_chore_body},
        )
        self.assertNotEqual(res_forged_chore.returncode, 0)
        self.assertIn("Undeclared Trace ID 'O7-REQ-deadbeef-1234-4123-8123-123456789abc'", res_forged_chore.stderr)

        # Reference-only (Trace refs:) or example-section / fenced-code mentions in doc/ do NOT count as formal declarations
        candidate_id = "O7-REQ-11111111-2222-4333-8444-555555555555"
        self.write(
            "doc/engineering/non-decl.design.md",
            "# Design Ref Only\n\n"
            f"Trace refs: {candidate_id}\n\n"
            "## Examples\n\n"
            f"Trace ID: {candidate_id}\n\n"
            "## Real Section\n\n"
            f"`Trace ID: {candidate_id}`\n\n"
            "```markdown\n"
            f"Trace ID: {candidate_id}\n"
            "```\n",
        )
        self.git("add", ".")
        self.git("commit", "-m", "docs: reference and example mentions only")
        cand_body = (
            "- Slice-Type: Dark\n- Allowed-Crates: oasis7_proto\n"
            f"- Active-Path-Impact: None\n- Trace-Refs: {candidate_id}\n"
        )
        res_ref_only = self.run_gate(env_overrides={"GITHUB_ACTIONS": "true", "PR_TITLE": "[Slice: Dark] feat: ref-only trace", "PR_BODY": cand_body})
        self.assertNotEqual(res_ref_only.returncode, 0)
        self.assertIn(f"Undeclared Trace ID '{candidate_id}'", res_ref_only.stderr)

        # Adding a formal Trace ID declaration (field or Trace ID table column) on HEAD passes
        table_id = "O7-REQ-aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee"
        self.write(
            "doc/engineering/real-decl.design.md",
            "# Engineering Contract\n\n"
            f"Trace ID: {candidate_id}\n\n"
            "| Item | Trace ID |\n"
            "| :--- | :--- |\n"
            f"| Row 1 | `{table_id}` |\n",
        )
        self.git("add", ".")
        self.git("commit", "-m", "docs: declare candidate and table trace IDs on HEAD")
        both_body = (
            "- Slice-Type: Dark\n- Allowed-Crates: oasis7_proto\n"
            f"- Active-Path-Impact: None\n- Trace-Refs: {candidate_id}, {table_id}\n"
        )
        res_head_decl = self.run_gate(env_overrides={"GITHUB_ACTIONS": "true", "PR_TITLE": "[Slice: Dark] feat: head trace decl", "PR_BODY": both_body})
        self.assertEqual(res_head_decl.returncode, 0, res_head_decl.stdout + res_head_decl.stderr)

        # A Trace ID newly merged on BASE_REF after branch fork also passes without forced rebase
        base_merged_id = "O7-REQ-22222222-3333-4444-8555-666666666666"
        feature_head = self.git("rev-parse", "HEAD")
        self.git("checkout", "main")
        self.write("doc/product/late-merged.prd.md", f"# Late Merged PRD\n\nTrace ID: {base_merged_id}\n")
        self.git("add", ".")
        self.git("commit", "-m", "docs: merge new requirement on main")
        self.git("update-ref", "refs/remotes/origin/main", "HEAD")
        self.git("checkout", feature_head)
        late_base_body = (
            "- Slice-Type: Dark\n- Allowed-Crates: oasis7_proto\n"
            f"- Active-Path-Impact: None\n- Trace-Refs: {base_merged_id}\n"
        )
        res_base_decl = self.run_gate(env_overrides={"GITHUB_ACTIONS": "true", "PR_TITLE": "[Slice: Dark] feat: late base trace decl", "PR_BODY": late_base_body})
        self.assertEqual(res_base_decl.returncode, 0, res_base_decl.stdout + res_base_decl.stderr)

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


_SECURITY_DIR = str(Path(__file__).resolve().parent)
if _SECURITY_DIR not in _sys.path:
    _sys.path.insert(0, _SECURITY_DIR)

from test_check_pr_boundaries_control_plane_lock import CiControlPlaneLockTests  # noqa: E402,F401


if __name__ == "__main__":
    unittest.main()
