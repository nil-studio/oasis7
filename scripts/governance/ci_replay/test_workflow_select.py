#!/usr/bin/env python3
"""Contract and parity tests for `scripts.governance.ci_replay.workflow_select` (#8240)."""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
GOVERNANCE_ROOT = REPO_ROOT / "scripts" / "governance"
if str(GOVERNANCE_ROOT) not in sys.path:
    sys.path.insert(0, str(GOVERNANCE_ROOT))

from ci_replay.workflow_select import (  # noqa: E402
    _is_viewer_production_owner_change,
    load_git_policy,
    publish_workflow_projection,
    resolve_legacy_support_fixture_required,
    resolve_select_diff,
    run_trusted_rust_plan,
    validate_selection_capabilities,
)


def _extract_select_projection_script(workflow_rel: str) -> str:
    text = (REPO_ROOT / workflow_rel).read_text(encoding="utf-8")
    jobs_part = text.split("\njobs:\n", 1)[1]
    select_match = re.search(
        r"^  select:\n(.*?)(?=^  [a-z][a-z0-9_-]*:|\Z)",
        jobs_part,
        re.M | re.S,
    )
    assert select_match is not None, f"missing select job in {workflow_rel}"
    select_body = select_match.group(1)
    steps = re.findall(r"^      - .*?(?=^      - |\Z)", select_body, re.M | re.S)
    step = next(s for s in steps if "name: Publish workflow scheduling projection\n" in s)
    return textwrap.dedent(step.split("        run: |\n", 1)[1])


def _parse_github_output(path: Path) -> dict[str, str]:
    if not path.is_file():
        return {}
    return dict(
        line.split("=", 1)
        for line in path.read_text(encoding="utf-8").splitlines()
        if "=" in line
    )


class WorkflowSelectProjectionParityTests(unittest.TestCase):
    def _assert_projection_parity(
        self,
        plan: dict[str, object],
        *,
        standard_pr_runner: bool = False,
    ) -> None:
        rust_script = _extract_select_projection_script(".github/workflows/rust.yml")
        full_script = _extract_select_projection_script(".github/workflows/rust-full.yml")

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            sel_path = root / "selection.json"
            sel_path.write_text(json.dumps(plan, indent=2) + "\n", encoding="utf-8")

            wf_rust_out = root / "wf-rust.out"
            wf_full_out = root / "wf-full.out"
            py_rust_out = root / "py-rust.out"
            py_full_out = root / "py-full.out"

            base_env = dict(
                os.environ,
                RUNNER_TEMP=str(root),
                STANDARD_PR_RUNNER="true" if standard_pr_runner else "false",
            )
            subprocess.run(
                ["bash", "-euo", "pipefail", "-c", rust_script],
                cwd=REPO_ROOT,
                env=dict(base_env, GITHUB_OUTPUT=str(wf_rust_out)),
                check=True,
                capture_output=True,
                text=True,
            )
            subprocess.run(
                ["bash", "-euo", "pipefail", "-c", full_script],
                cwd=REPO_ROOT,
                env=dict(base_env, GITHUB_OUTPUT=str(wf_full_out)),
                check=True,
                capture_output=True,
                text=True,
            )

            publish_workflow_projection(
                selection_path=sel_path,
                github_output_path=py_rust_out,
                emit_ordinary_fast_outputs=True,
                standard_pr_runner=standard_pr_runner,
                repo_dir=REPO_ROOT,
            )
            publish_workflow_projection(
                selection_path=sel_path,
                github_output_path=py_full_out,
                emit_ordinary_fast_outputs=False,
                standard_pr_runner=standard_pr_runner,
                repo_dir=REPO_ROOT,
            )

            self.assertEqual(_parse_github_output(py_rust_out), _parse_github_output(wf_rust_out))
            self.assertEqual(_parse_github_output(py_full_out), _parse_github_output(wf_full_out))

    def test_projection_matches_both_workflows_across_profiles_and_capabilities(self) -> None:
        head_oid = subprocess.check_output(
            ["git", "-C", str(REPO_ROOT), "rev-parse", "HEAD"],
            text=True,
        ).strip()
        scenarios = [
            (
                {
                    "scope": "targeted",
                    "test_policy_changed": False,
                    "execution_profile": "pr-fast",
                    "fast_plan_version": 1,
                    "fast_execution_version": 1,
                    "ordinary_execution": "inline",
                    "ordinary_partitions": ["all"],
                    "oasis7_required_wasm_packages": [],
                    "ordinary_fast_targets": [
                        {
                            "package": "oasis7_runtime",
                            "target_kind": "lib",
                            "target_name": "oasis7_runtime",
                        }
                    ],
                    "ordinary_execution_contract": {
                        "mode": "inline",
                        "candidate_container_eligible": True,
                        "build_container_eligible": True,
                        "host_docker_partitions": [],
                        "deferred_host_docker_wasm_fixtures": [],
                    },
                    "workspace_support_direct_gate_version": 1,
                    "workspace_support_partition_version": 1,
                    "workspace_support_partitions": ["other"],
                    "workspace_support_profile_version": 1,
                    "workspace_support_profiles": ["oasis7_local_signer"],
                    "fleet_health_subcontracts_version": 1,
                    "fleet_health_oses": ["ubuntu-24.04", "macos-15"],
                    "fleet_health_checks": ["fleet_script", "macos_signer"],
                    "groups": ["baseline", "oasis7_required", "workspace_support", "fleet_health"],
                    "source_sha": head_oid,
                    "tested_sha": head_oid,
                    "policy_sha": head_oid,
                    "reasons": ["secret reason must stay out of projected plan"],
                },
                True,
            ),
            (
                {
                    "scope": "targeted",
                    "test_policy_changed": False,
                    "execution_profile": "main-fast",
                    "fast_plan_version": 1,
                    "ordinary_execution": "artifact",
                    "ordinary_artifact_delivery_version": 2,
                    "ordinary_artifact_partition_version": 2,
                    "ordinary_dynamic_partition_version": 1,
                    "ordinary_controls_in_rust_baseline_version": 1,
                    "ordinary_main_fast_cache_writer_version": 1,
                    "ordinary_clippy_group": "rust_baseline",
                    "ordinary_wasm_group": "rust_baseline",
                    "contract_job_consolidation_version": 6,
                    "command_center_offline_version": 1,
                    "native_domain_consolidation_version": 1,
                    "workspace_support_direct_gate_version": 3,
                    "workspace_support_partition_version": 1,
                    "workspace_support_partitions": ["other"],
                    "workspace_support_profile_version": 1,
                    "workspace_support_profiles": ["action_seed_codegen", "oasis7_cli"],
                    "groups": ["baseline", "rust_baseline", "workspace_support"],
                    "source_sha": head_oid,
                    "tested_sha": head_oid,
                    "policy_sha": head_oid,
                },
                False,
            ),
            (
                {
                    "scope": "explicit-full",
                    "test_policy_changed": False,
                    "execution_profile": "periodic-full",
                    "fast_plan_version": 1,
                    "workspace_support_direct_gate_version": 3,
                    "workspace_support_partition_version": 1,
                    "workspace_support_partitions": ["other"],
                    "fleet_health_subcontracts_version": 1,
                    "fleet_health_oses": ["macos-15"],
                    "fleet_health_checks": ["macos_signer"],
                    "groups": ["baseline", "oasis7_required", "workspace_support", "fleet_health"],
                    "source_sha": head_oid,
                    "tested_sha": head_oid,
                    "policy_sha": head_oid,
                },
                False,
            ),
        ]
        for plan, std_runner in scenarios:
            self._assert_projection_parity(plan, standard_pr_runner=std_runner)

    def test_validate_selection_capabilities_rejects_malformed_inputs(self) -> None:
        bad_cases = [
            ([], "complete selection must be an object"),
            ({"ordinary_main_fast_cache_writer_version": 2}, "ordinary main-fast cache writer"),
            ({"ordinary_dynamic_partition_version": 1}, "ordinary dynamic partition"),
            (
                {
                    "ordinary_controls_in_rust_baseline_version": 1,
                    "ordinary_artifact_partition_version": 2,
                    "fast_plan_version": 1,
                    "ordinary_execution": "inline",
                },
                "ordinary controls in rust-baseline",
            ),
            ({"fleet_health_oses": ["ubuntu-24.04"]}, "fleet-health subcontracts"),
            ({"test_policy_changed": "false"}, "invalid test policy flag"),
        ]
        for payload, msg in bad_cases:
            with self.assertRaisesRegex(ValueError, msg):
                validate_selection_capabilities(payload)

    def test_legacy_support_fixture_helper_handles_modern_and_legacy_plans(self) -> None:
        head_oid = subprocess.check_output(
            ["git", "-C", str(REPO_ROOT), "rev-parse", "HEAD"],
            text=True,
        ).strip()
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            sel = root / "selection.json"
            out = root / "out.txt"
            sel.write_text(
                json.dumps(
                    {
                        "scope": "targeted",
                        "groups": ["workspace_support"],
                        "workspace_support_direct_gate_version": 3,
                    }
                ),
                encoding="utf-8",
            )
            req = resolve_legacy_support_fixture_required(
                tested_sha=head_oid,
                selection_path=sel,
                github_output_path=out,
                repo_dir=REPO_ROOT,
            )
            self.assertFalse(req)
            self.assertEqual(out.read_text(encoding="utf-8").strip(), "fixture_required=false")

            out.unlink()
            sel.write_text(
                json.dumps(
                    {
                        "scope": "targeted",
                        "groups": ["workspace_support"],
                        "workspace_support_execution_contract": {
                            "version": 1,
                            "partitions": {"other": ["oasis7_game_client"]},
                        },
                    }
                ),
                encoding="utf-8",
            )
            req_legacy = resolve_legacy_support_fixture_required(
                tested_sha=head_oid,
                selection_path=sel,
                github_output_path=out,
                repo_dir=REPO_ROOT,
            )
            self.assertTrue(req_legacy)
            self.assertEqual(out.read_text(encoding="utf-8").strip(), "fixture_required=true")


class WorkflowSelectTrustedPlanTests(unittest.TestCase):
    def _build_fixture_repo(self, tmp_root: Path) -> tuple[Path, Path, str]:
        repo = tmp_root / "repo"
        repo.mkdir()
        subprocess.run(["git", "init", "-q", "-b", "main", str(repo)], check=True)

        def git(*args: str) -> str:
            return subprocess.check_output(["git", "-C", str(repo), *args], text=True).strip()

        git("config", "user.name", "Workflow Select Test")
        git("config", "user.email", "workflow-select@example.invalid")

        for rel in (
            "ci/policy.toml",
            "third_party/oasis7-ci",
            "scripts/governance",
            "scripts/ci-required-scope.json",
            "scripts/ci-ordinary-harness-costs.json",
            "scripts/ci-formal-process-suites.json",
            "rust-toolchain.toml",
        ):
            src = REPO_ROOT / rel
            if not src.exists():
                continue
            dst = repo / rel
            dst.parent.mkdir(parents=True, exist_ok=True)
            if src.is_dir():
                shutil.copytree(src, dst, dirs_exist_ok=True)
            else:
                dst.write_bytes(src.read_bytes())

        (repo / "Cargo.toml").write_text(
            '[workspace]\nmembers = ["crates/oasis7_runtime"]\nexclude = ["tools/oasis7-ci"]\nresolver = "2"\n',
            encoding="utf-8",
        )
        (repo / "Cargo.lock").write_text("version = 3\n", encoding="utf-8")
        rt_dir = repo / "crates/oasis7_runtime/src"
        rt_dir.mkdir(parents=True, exist_ok=True)
        (repo / "crates/oasis7_runtime/Cargo.toml").write_text(
            '[package]\nname = "oasis7_runtime"\nversion = "0.1.0"\nedition = "2024"\n',
            encoding="utf-8",
        )
        (rt_dir / "lib.rs").write_text("pub fn base() -> u32 { 1 }\n", encoding="utf-8")
        (repo / "README.md").write_text("trusted base\n", encoding="utf-8")
        git("add", ".")
        git("commit", "-qm", "trusted policy")
        policy_sha = git("rev-parse", "HEAD")

        auth_dir = tmp_root / "ci-authority"
        rust_auth = auth_dir / "rust-plan"
        rust_auth.mkdir(parents=True, exist_ok=True)
        for name in (
            "ci-required-scope.json",
            "ci-ordinary-harness-costs.json",
            "ci-formal-process-suites.json",
        ):
            s = repo / "scripts" / name
            if s.is_file():
                (auth_dir / name).write_bytes(s.read_bytes())
        for rel in (
            "ci/policy.toml",
            "third_party/oasis7-ci",
            "scripts/governance",
            "scripts/ci-required-scope.json",
            "scripts/ci-ordinary-harness-costs.json",
        ):
            src = repo / rel
            if not src.exists():
                continue
            dst = rust_auth / rel
            dst.parent.mkdir(parents=True, exist_ok=True)
            if src.is_dir():
                shutil.copytree(src, dst, dirs_exist_ok=True)
            else:
                dst.write_bytes(src.read_bytes())

        return repo, auth_dir, policy_sha

    def test_pr_fast_merge_commit_ci_hotfix_full_profiles_and_unknown_path_rejection(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_root = Path(tmp)
            repo, auth_dir, policy_sha = self._build_fixture_repo(tmp_root)
            rust_auth = auth_dir / "rust-plan"

            def git(*args: str) -> str:
                return subprocess.check_output(["git", "-C", str(repo), *args], text=True).strip()

            # Advance main by one doc-only commit so PR merge commit `tested_sha != source_sha`
            (repo / "README.md").write_text("main advance\n", encoding="utf-8")
            git("add", "README.md")
            git("commit", "-qm", "main advance")
            main_tip = git("rev-parse", "HEAD")

            git("checkout", "-qb", "pr-branch", policy_sha)
            (repo / "crates/oasis7_runtime/src/lib.rs").write_text(
                "pub fn base() -> u32 { 2 }\n", encoding="utf-8"
            )
            # Poison untrusted candidate governance tree to prove candidate code is never used
            (repo / "scripts/governance/ci_replay/workflow_select.py").write_text(
                "raise SystemExit('untrusted candidate workflow_select executed')\n",
                encoding="utf-8",
            )
            git("add", ".")
            git("commit", "-qm", "pr source")
            source_sha = git("rev-parse", "HEAD")

            git("checkout", "-q", main_tip)
            git("merge", "--no-ff", "-qm", "pr merge", source_sha)
            tested_sha = git("rev-parse", "HEAD")

            changed, cmps, err, uncertain = resolve_select_diff(
                repo, policy_sha, source_sha, tested_sha
            )
            self.assertIsNone(err)
            self.assertFalse(uncertain)
            self.assertIn("crates/oasis7_runtime/src/lib.rs", changed or [])
            self.assertEqual(len(cmps or []), 2)
            self.assertEqual(load_git_policy(repo, policy_sha).get("carrier_kind"), "rust-cli-v1")

            # 1. `pr-fast` targeted selection
            run_temp_1 = tmp_root / "run-pr-fast"
            run_temp_1.mkdir()
            summary_1 = run_temp_1 / "summary.md"
            run_trusted_rust_plan(
                policy_sha=policy_sha,
                range_base=policy_sha,
                source_sha=source_sha,
                tested_sha=tested_sha,
                profile="pr-fast",
                auth_dir=auth_dir,
                rust_auth=rust_auth,
                workspace_dir=repo,
                runner_temp=run_temp_1,
                step_summary=summary_1,
                ci_hotfix=False,
                enable_tier2_bridge=False,
            )
            sel_1 = json.loads((run_temp_1 / "selection.json").read_text(encoding="utf-8"))
            self.assertEqual(sel_1["execution_profile"], "pr-fast")
            self.assertEqual(
                (sel_1["policy_sha"], sel_1["source_sha"], sel_1["tested_sha"]),
                (policy_sha, source_sha, tested_sha),
            )
            self.assertIn("oasis7_required", sel_1["groups"])

            # 2. `pr-fast` with `ci_hotfix=True` narrows groups + subsequent `ci_hotfix_override` bypass
            run_temp_hf = tmp_root / "run-hotfix"
            run_temp_hf.mkdir()
            summary_hf = run_temp_hf / "summary.md"
            run_trusted_rust_plan(
                policy_sha=policy_sha,
                range_base=policy_sha,
                source_sha=source_sha,
                tested_sha=tested_sha,
                profile="pr-fast",
                auth_dir=auth_dir,
                rust_auth=rust_auth,
                workspace_dir=repo,
                runner_temp=run_temp_hf,
                step_summary=summary_hf,
                ci_hotfix=True,
                enable_tier2_bridge=False,
            )
            sel_hf = json.loads((run_temp_hf / "selection.json").read_text(encoding="utf-8"))
            self.assertTrue(sel_hf["ci_hotfix_override"])
            self.assertEqual(sel_hf["groups"], ["baseline", "workflow_governance"])
            run_trusted_rust_plan(
                policy_sha=policy_sha,
                range_base=policy_sha,
                source_sha=source_sha,
                tested_sha=tested_sha,
                profile="pr-fast",
                auth_dir=auth_dir,
                rust_auth=rust_auth,
                workspace_dir=repo,
                runner_temp=run_temp_hf,
                step_summary=summary_hf,
                ci_hotfix=False,
                enable_tier2_bridge=False,
            )
            self.assertIn(
                "bypassed for policy-authorized ci_hotfix_override",
                summary_hf.read_text(encoding="utf-8"),
            )

            # 3. `periodic-full` and `candidate-full` select `explicit-full` with complete group inventory
            scope_groups = set(
                json.loads((auth_dir / "ci-required-scope.json").read_text(encoding="utf-8"))[
                    "groups"
                ]
            )
            for full_prof in ("periodic-full", "candidate-full"):
                rt_full = tmp_root / f"run-{full_prof}"
                rt_full.mkdir()
                run_trusted_rust_plan(
                    policy_sha=policy_sha,
                    range_base=policy_sha,
                    source_sha=main_tip,
                    tested_sha=main_tip,
                    profile=full_prof,
                    auth_dir=auth_dir,
                    rust_auth=rust_auth,
                    workspace_dir=repo,
                    runner_temp=rt_full,
                    step_summary=rt_full / "summary.md",
                    ci_hotfix=False,
                    enable_tier2_bridge=False,
                )
                sel_full = json.loads((rt_full / "selection.json").read_text(encoding="utf-8"))
                self.assertEqual(sel_full["scope"], "explicit-full")
                self.assertEqual(sel_full["execution_profile"], full_prof)
                self.assertEqual(set(sel_full["groups"]), scope_groups)

            # 4. Unknown / unregistered path fails closed and unlinks `selection.json`
            git("checkout", "-qb", "unreg-branch", policy_sha)
            unreg = repo / "unregistered_top_dir/rogue.rs"
            unreg.parent.mkdir(parents=True)
            unreg.write_text("pub fn rogue() {}\n", encoding="utf-8")
            git("add", ".")
            git("commit", "-qm", "unregistered path")
            unreg_sha = git("rev-parse", "HEAD")

            rt_unreg = tmp_root / "run-unreg"
            rt_unreg.mkdir()
            (rt_unreg / "selection.json").write_text("{\"stale\": true}\n", encoding="utf-8")
            with self.assertRaisesRegex(SystemExit, "unknown_or_unregistered_path"):
                run_trusted_rust_plan(
                    policy_sha=policy_sha,
                    range_base=policy_sha,
                    source_sha=unreg_sha,
                    tested_sha=unreg_sha,
                    profile="pr-fast",
                    auth_dir=auth_dir,
                    rust_auth=rust_auth,
                    workspace_dir=repo,
                    runner_temp=rt_unreg,
                    step_summary=rt_unreg / "summary.md",
                    ci_hotfix=False,
                    enable_tier2_bridge=False,
                )
            self.assertFalse((rt_unreg / "selection.json").exists())

    def test_viewer_production_owner_change_skips_test_submodules_and_sibling_bins(self) -> None:
        owner = "crates/oasis7_chain_runtime"
        vbin = "oasis7_local_server"
        for non_prod in (
            f"{owner}/src/host/execution_bridge/tests/participant_ordinary_starter.rs",
            f"{owner}/src/host/execution_bridge/tests/qa_conformance/viewer_process.rs",
            f"{owner}/src/host/execution_bridge/driver_bft_v3_node_membership_tests.rs",
            f"{owner}/src/host/node_operations/tests.rs",
            f"{owner}/src/host/foo_regressions.rs",
            f"{owner}/tests/host_api.rs",
            f"{owner}/examples/codec_cost/native.rs",
            f"{owner}/benches/bench_codec.rs",
            f"{owner}/src/bin/oasis7_chain_runtime.rs",
            f"{owner}/src/bin/oasis7_chain_runtime/cli.rs",
        ):
            self.assertFalse(
                _is_viewer_production_owner_change(non_prod, owner, vbin),
                non_prod,
            )
        for prod in (
            f"{owner}/Cargo.toml",
            f"{owner}/build.rs",
            f"{owner}/src/lib.rs",
            f"{owner}/src/host/world_initialization_budget.rs",
            f"{owner}/src/bin/{vbin}.rs",
            f"{owner}/src/bin/{vbin}/gateway.rs",
        ):
            self.assertTrue(
                _is_viewer_production_owner_change(prod, owner, vbin),
                prod,
            )

        with tempfile.TemporaryDirectory() as tmp:
            tmp_root = Path(tmp)
            repo, auth_dir, _ = self._build_fixture_repo(tmp_root)
            rust_auth = auth_dir / "rust-plan"

            def git(*args: str) -> str:
                return subprocess.check_output(["git", "-C", str(repo), *args], text=True).strip()

            (repo / "Cargo.toml").write_text(
                '[workspace]\nmembers = ["crates/oasis7_runtime", "crates/oasis7_chain_runtime"]\n'
                'exclude = ["tools/oasis7-ci"]\nresolver = "2"\n',
                encoding="utf-8",
            )
            cr_dir = repo / "crates/oasis7_chain_runtime"
            (cr_dir / "src/bin").mkdir(parents=True, exist_ok=True)
            (cr_dir / "src/host/execution_bridge/tests").mkdir(parents=True, exist_ok=True)
            (cr_dir / "Cargo.toml").write_text(
                '[package]\nname = "oasis7_chain_runtime"\nversion = "0.1.0"\nedition = "2024"\n'
                '[features]\ndefault = []\ntest_tier_required = []\n',
                encoding="utf-8",
            )
            (cr_dir / "build.rs").write_text("fn main() {}\n", encoding="utf-8")
            (cr_dir / "src/lib.rs").write_text("pub fn host() -> u32 { 1 }\n", encoding="utf-8")
            (cr_dir / "src/bin/oasis7_local_server.rs").write_text("fn main() {}\n", encoding="utf-8")
            (cr_dir / "src/bin/oasis7_chain_runtime.rs").write_text("fn main() {}\n", encoding="utf-8")
            (cr_dir / "src/host/execution_bridge/tests/starter.rs").write_text(
                "#[test]\nfn t() {}\n", encoding="utf-8"
            )
            git("add", ".")
            git("commit", "-qm", "seed viewer owner crate")
            base_sha = git("rev-parse", "HEAD")

            # Case A: test submodule inside src/**/tests/*.rs must NOT schedule production viewer rebuilds
            git("checkout", "-qb", "pr-test-submodule", base_sha)
            (cr_dir / "src/host/execution_bridge/tests/starter.rs").write_text(
                "#[test]\nfn t() { assert_eq!(1, 1); }\n", encoding="utf-8"
            )
            git("add", ".")
            git("commit", "-qm", "edit src/**/tests submodule")
            test_only_sha = git("rev-parse", "HEAD")

            rt_test = tmp_root / "run-chain-test-submod"
            rt_test.mkdir()
            run_trusted_rust_plan(
                policy_sha=base_sha,
                range_base=base_sha,
                source_sha=test_only_sha,
                tested_sha=test_only_sha,
                profile="pr-fast",
                auth_dir=auth_dir,
                rust_auth=rust_auth,
                workspace_dir=repo,
                runner_temp=rt_test,
                step_summary=rt_test / "summary.md",
                ci_hotfix=False,
                enable_tier2_bridge=False,
            )
            sel_test = json.loads((rt_test / "selection.json").read_text(encoding="utf-8"))
            self.assertNotIn("ordinary_production_binary", sel_test)
            self.assertNotIn("ordinary_default_production_binary", sel_test)
            self.assertEqual(sel_test["ordinary_execution_contract"]["version"], 1)

            # Case B: production library source inside oasis7_chain_runtime MUST schedule both production binaries
            git("checkout", "-qb", "pr-prod-lib", base_sha)
            (cr_dir / "src/lib.rs").write_text("pub fn host() -> u32 { 2 }\n", encoding="utf-8")
            git("add", ".")
            git("commit", "-qm", "edit production lib.rs")
            prod_sha = git("rev-parse", "HEAD")

            rt_prod = tmp_root / "run-chain-prod"
            rt_prod.mkdir()
            run_trusted_rust_plan(
                policy_sha=base_sha,
                range_base=base_sha,
                source_sha=prod_sha,
                tested_sha=prod_sha,
                profile="pr-fast",
                auth_dir=auth_dir,
                rust_auth=rust_auth,
                workspace_dir=repo,
                runner_temp=rt_prod,
                step_summary=rt_prod / "summary.md",
                ci_hotfix=False,
                enable_tier2_bridge=False,
            )
            sel_prod = json.loads((rt_prod / "selection.json").read_text(encoding="utf-8"))
            self.assertEqual(sel_prod["ordinary_production_binary"]["binary"], vbin)
            self.assertEqual(sel_prod["ordinary_default_production_binary"]["binary"], vbin)
            self.assertEqual(sel_prod["ordinary_execution_contract"]["version"], 3)
            self.assertEqual(
                set(sel_prod["ordinary_execution_contract"]["packages"].keys()),
                set(sel_prod["oasis7_required_packages"]),
            )
            self.assertEqual(
                set(sel_test["ordinary_execution_contract"]["packages"].keys()),
                set(sel_test["oasis7_required_packages"]),
            )


if __name__ == "__main__":
    unittest.main()
