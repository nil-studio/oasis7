#!/usr/bin/env python3
"""Trusted `policy_sha` baseline assertion runner for CI control-plane contracts.

Replaces the retired 1.4k-line legacy `scripts/ci-python-control-contracts.py`
with a compact, fail-closed baseline verifier extracted from `policy_sha` into
`$RUNNER_TEMP/ci-authority/trusted_baseline_contracts.py`. Enforces:
1. Every surviving immutable `FIXED_TESTS` red-line method remains present in
   the candidate test suite AST and passes when executed from `policy_sha` test
   source against the candidate implementation.
2. Non-evolving selected `python_control_contracts` suites run their complete
   `policy_sha` test suite (and disallow dropping baseline test methods) unless
   an explicit full-scope policy migration is proved from Git.
3. Registered `workflow_governance_python_tests` cannot be silently deleted
   outside an explicit full-scope policy migration.
"""

from __future__ import annotations

import argparse
import ast
from concurrent.futures import ThreadPoolExecutor, as_completed
import importlib.machinery
import json
import linecache
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import tempfile
import types
import unittest

VERSION = 1

EVOLVING_POLICY_TESTS = frozenset({
    "scripts/tests/ci-workflow-core-part14.test.py",
    "scripts/tests/ci-bin-ownership.test.py",
    "scripts/tests/ci-cache-maintenance.test.py",
    "scripts/tests/ci-cache-policy.test.py",
    "scripts/tests/ci-contract-jobs.test.py",
    "scripts/tests/ci-ecs-cache.test.py",
    "scripts/tests/ci-formal-process.test.py",
    "scripts/tests/ci-full-result.test.py",
    "scripts/tests/ci-hosted-login-package.test.py",
    "scripts/tests/ci-local-check.test.py",
    "scripts/tests/ci-portable-cache-container-contract.test.py",
    "scripts/tests/ci-release-web-image.test.py",
    "scripts/tests/ci-rust-cache-admission.test.py",
    "scripts/tests/ci-storage-acceptance.test.py",
    "scripts/tests/ci-support-profiles.test.py",
    "scripts/tests/ci-workflow.test.py",
    "scripts/tests/ci-workspace-cache.test.py",
})

FIXED_TESTS: dict[str, list[str]] = {
    "scripts/tests/ci-workflow-core-part14.test.py": [
        "TrustedWorkspaceFeatureGateTests.test_trusted_workspace_feature_gate_cannot_be_removed_or_bypassed",
    ],
    "scripts/tests/ci-bin-ownership.test.py": [
        "Ownership.test_core_is_library_and_original_executable_names_survive_once",
        "Ownership.test_newapi_service_has_no_transitive_world_dependency",
        "Ownership.test_light_tool_and_provider_normal_build_dependency_boundaries",
        "Ownership.test_signer_protocol_and_client_storage_are_independent_foundations",
        "Ownership.test_client_proof_library_has_no_normal_world_or_node_dependency",
        "Ownership.test_shared_launch_configuration_and_artifact_adapter_do_not_depend_on_world",
        "Ownership.test_no_cross_package_source_borrowing_from_binary_directories",
    ],
    "scripts/tests/ci-cache-maintenance.test.py": [
        "RetentionTests.test_dry_run_never_deletes",
        "RetentionTests.test_invalid_api_fields_cannot_produce_a_deletion_plan",
        "RetentionTests.test_later_inventory_failure_or_missing_current_causes_zero_deletes",
        "RetentionTests.test_other_refs_unknown_keys_and_other_families_are_never_deleted",
        "TrustTests.test_pr_tag_local_and_wrong_sha_are_rejected_before_any_api_call",
        "TrustTests.test_real_run_identity_is_required_and_old_run_timestamp_is_used",
    ],
    "scripts/tests/ci-cache-policy.test.py": [
        "AdmissionTests.test_every_repository_ref_and_cache_family_counts_before_upload",
        "AdmissionTests.test_exact_immutable_key_and_unknown_quota_are_never_saved",
        "AdmissionTests.test_invalid_rotation_reserve_fails_closed_and_zero_preserves_default_admission",
        "CapacityEvidenceTests.test_incomplete_or_invalid_inventory_cannot_fall_back_or_use_quota",
        "OrdinaryUploadBudgetTests.test_existing_key_remains_immutable",
    ],
    "scripts/tests/ci-contract-jobs.test.py": [
        "TestContractJobs.test_rejects_duplicate_jobs_outside_managed_block",
        "TestContractJobs.test_rejects_markers_outside_jobs",
        "TestContractJobs.test_rejects_missing_begin_marker",
        "TestContractJobs.test_rejects_missing_end_marker",
        "TestContractJobs.test_rejects_symlink_parent_directory",
        "TestContractJobs.test_rejects_symlink_workflow",
        "TestContractJobs.test_rejects_unknown_or_missing_group_in_scope_config",
    ],
    "scripts/tests/ci-ecs-cache.test.py": [
        "EcsCacheTests.test_corrupt_cache_falls_back",
        "EcsCacheTests.test_inventory_failure_prevents_quota_fallback",
        "EcsCacheTests.test_missing_budget_invalid_quota_or_rate_limits_never_fallback",
        "EcsCacheTests.test_only_current_trusted_main_writer_can_stage",
        "EcsCacheTests.test_unrelated_caches_exhaust_repository_quota",
    ],
    "scripts/tests/ci-formal-process.test.py": [
        "Transition.test_selected_requires_real_success_and_not_selected_requires_skip",
        "Transition.test_formal_builder_failure_and_skip_combinations",
        "FastExecutionSelection.test_old_planner_and_uncertain_scope_cannot_narrow_old_inventory",
        "FastExecutionSelection.test_changed_test_policy_includes_expanded_features_before_merge",
        "FastExecutionSelection.test_source_and_tested_merge_are_bound_separately",
        "FastExecutionSelection.test_subset_artifact_rejects_another_consumer_plan_before_files",
        "FastExecutionSelection.test_selected_package_or_behavior_cannot_disappear_from_artifact",
        "FastExecutionSelection.test_selected_fast_bundle_runs_behavior_and_rejects_zero_execution",
        "FastTargetInventory.test_minimum_cases_target_and_actual_features_are_verified",
        "FastTargetInventory.test_full_supplements_cannot_replace_original_required_inventory",
        "InlineExecutionSelection.test_known_inline_capability_rejects_incomplete_or_expanded_plans",
        "InlineExecutionSelection.test_clippy_owner_requires_the_complete_known_inline_plan",
        "DriverCoverage.test_inline_driver_builds_once_runs_manifest_and_propagates_each_failure",
    ],
    "scripts/tests/ci-full-result.test.py": [
        "Collections.test_unsafe_artifact_redirects_never_open_storage",
        "DefinitionDigest.test_complete_governance_assertions_are_hashed_at_the_fixed_revision",
        "DefinitionDigest.test_complete_governance_inventory_cannot_escape_or_duplicate_files",
        "DefinitionDigest.test_digest_reads_contracts_at_fixed_revision_not_worktree",
        "DefinitionDigest.test_invalid_trusted_contract_paths_fail_before_reading_unowned_data",
        "DefinitionDigest.test_trusted_python_runner_change_invalidates_previous_definition",
        "InheritedAttempts.test_attempt_identity_and_missing_producer_timing_fail_closed",
        "InheritedAttempts.test_changed_failed_incomplete_or_ambiguous_alias_cannot_reuse_old_evidence",
        "InheritedAttempts.test_newer_artifact_cannot_be_skipped_or_forged_from_an_alias",
        "PeriodicAdmission.test_untrusted_workflow_or_current_context_fails_before_writing_a_decision",
        "PublicationSource.test_candidate_cli_still_requires_main_policy_and_full_result",
        "PublicationSource.test_only_trusted_main_testnet_can_opt_in_to_a_fixed_unmerged_source",
        "Qualification.test_candidate_bootstrap_old_definition_and_wrong_event_fail",
        "Qualification.test_failed_cancelled_missing_ambiguous_and_old_actual_gate",
        "Qualification.test_missing_platform_result_or_inventory_entry_fails",
        "Qualification.test_source_policy_attempt_and_repository_are_bound",
    ],
    "scripts/tests/ci-local-check.test.py": [
        "Entry.test_empty_plan_is_not_success_and_unique_reports_preserve_previous",
        "Entry.test_old_policy_cannot_be_replaced_by_candidate_and_unknown_stays_blocked",
        "Entry.test_report_write_failure_never_leaves_success_summary",
        "Entry.test_selected_unsupported_group_and_full_block_before_any_driver",
        "Evidence.test_counts_require_real_completion_and_reject_zero_skip_unknown",
        "InputCapture.test_ignored_directory_symlink_cannot_hide_baseline_input",
        "InputCapture.test_symlink_unreadable_and_external_dependency_block",
        "SupportContracts.test_invalid_and_expanded_support_plans_never_start_the_driver",
        "SupportContracts.test_support_failure_unknown_zero_and_skipped_cases_stop_later_profiles",
    ],
    "scripts/tests/ci-portable-cache-container-contract.test.py": [
        "PortableContainerContract.test_image_mount_uid_role_and_scope_mutations_fail_closed",
        "PortableContainerContract.test_original_prepare_admission_and_exact_key_negatives_are_preserved",
        "PortableContainerContract.test_preflight_and_mold_cannot_move_after_tool_io",
    ],
    "scripts/tests/ci-release-web-image.test.py": [
        "SourceCompatibility.test_each_tool_change_and_missing_source_reject",
        "SourceCompatibility.test_matching_symlinks_or_missing_material_do_not_admit",
    ],
    "scripts/tests/ci-rust-cache-admission.test.py": [
        "AdmissionTests.test_archive_growth_during_inventory_cannot_reuse_admission",
        "AdmissionTests.test_candidate_stale_workflow_wrong_job_and_wrong_family_cannot_upload",
        "AdmissionTests.test_known_create_shape_and_private_archive_directory_are_required",
        "AdmissionTests.test_missing_inventory_invalid_budget_and_bad_archive_fail_closed",
        "AdmissionTests.test_real_tar_failure_never_authorizes_upload",
        "AdmissionTests.test_unknown_family_is_not_echoed_at_any_denied_checkpoint",
    ],
    "scripts/tests/ci-storage-acceptance.test.py": [
        "Contracts.test_summary_rejects_missing_duplicate_mixed_identity_and_failed_jobs",
        "Contracts.test_summary_rejects_partial_nonzero_timeout_cancelled_or_unclean",
        "FixtureContracts.test_results_outside_fixture_and_temporary_symlink_rejected",
        "FixtureContracts.test_wrong_runner_identity_rejected_before_filesystem_operations",
    ],
    "scripts/tests/ci-support-profiles.test.py": [
        "Profiles.test_failure_is_not_completed",
        "Profiles.test_game_client_ci_cannot_silently_skip_missing_isolation",
        "Profiles.test_game_client_hosted_cross_uid_failure_prevents_completion",
        "Profiles.test_invalid_lists_fail_before_execution",
        "Profiles.test_old_trusted_plan_cannot_narrow_support",
        "Profiles.test_plan_omissions_and_unknown_versions_rejected",
        "ViewerChecks.test_viewer_failed_build_does_not_smoke_stale_dist",
        "ViewerChecks.test_viewer_zero_exit_with_detached_child_cannot_reach_security_smoke",
    ],
    "scripts/tests/ci-workflow.test.py": [
        "AllWorkflowJobsTimeoutGuardTests.test_every_executable_workflow_job_declares_timeout_minutes",
        "BrowserDownloadCache.test_archive_writer_rejects_foreign_identity_unbounded_restore_and_unadmitted_save",
        "PriorityRunnerRoutingContractTests.test_ci_priority_label_routes_same_repo_pr_required_jobs_only",
        "PriorityRunnerRoutingContractTests.test_noop_label_runs_never_publish_skipped_required_gate_or_cancel_preview",
        "WorkerToolCache.test_writer_rejects_foreign_identity_unbounded_keys_and_unadmitted_save",
        "Workflow.test_candidate_source_input_requires_trusted_main_dispatch",
        "Workflow.test_dependency_save_requires_success_and_current_trusted_source",
        "Workflow.test_explicit_full_gate_covers_every_group_and_records_only_success",
        "Workflow.test_failed_scope_planning_reports_gate_failure_before_artifact_download",
        "Workflow.test_full_gate_produces_verifiable_policy_bound_receipt_from_real_authority",
        "Workflow.test_governance_mode_is_fixed_before_candidate_code_can_write_outputs",
        "Workflow.test_invalid_selected_group_cannot_silently_skip_command",
        "Workflow.test_manual_candidate_full_is_read_only_and_not_scheduled",
        "Workflow.test_old_policy_cannot_be_replaced_by_candidate_fast_policy",
        "Workflow.test_partial_fast_builds_and_main_dispatched_candidates_never_write_cache",
        "Workflow.test_preview_is_cold_read_only_and_independent_of_required_authority",
        "Workflow.test_python_control_assertions_use_fixed_baseline_and_pinned_offline_tools",
        "Workflow.test_required_gate_runs_real_json_cli_with_large_file_and_preserves_failure",
        "Workflow.test_shared_cache_checkout_verifies_actual_current_main_source",
        "Workflow.test_trusted_closure_and_safe_checkout",
        "Workflow.test_trusted_writer_only_runs_on_protected_main",
    ],
    "scripts/tests/ci-workspace-cache.test.py": [
        "Workspace.test_formal_components_have_exact_writer_and_reader_boundaries",
        "Workspace.test_only_matching_trusted_main_lane_can_stage",
        "Workspace.test_manual_writer_requires_full_in_event_payload",
        "Workspace.test_stage_rechecks_capacity_and_never_saves_when_inventory_grows",
        "Workspace.test_stage_rejects_untrusted_or_nonfull_manual_runs_before_preparation",
        "Workspace.test_stage_round_trip_and_restore_requires_compatible_key",
        "Workspace.test_wrong_selection_cannot_be_uploaded_as_ordinary",
        "BoundedWorkspace.test_malformed_baseline_cannot_name_unrecorded_or_partial_units",
        "BoundedWorkspace.test_malformed_capture_cannot_be_pruned_into_success",
        "BoundedWorkspace.test_pack_retries_are_bounded_and_do_not_publish_an_oversized_archive",
    ],
}

RETIRED_V0_GOVERNANCE_TESTS = frozenset({
    "scripts/ci-cache-diagnostic.test.py",
    "scripts/tests/ci-ecs-build-metrics.test.py",
    "scripts/tests/ci-fast-preview.test.py",
    "scripts/tests/ci-governance-preview.test.py",
    "scripts/plan-rust-required-scope.test.py",
    "scripts/tests/plan-rust-required-scope.test.py",
    "scripts/tests/plan-rust-required-scope-cargo-and-cfg-misc.test.py",
    "scripts/tests/plan-rust-required-scope-custody-and-additive.test.py",
    "scripts/tests/plan-rust-required-scope-member-cargo-and-mounts.test.py",
    "scripts/tests/plan-rust-required-scope-native-contracts.test.py",
    "scripts/tests/plan-rust-required-scope-native-root-and-ordinary-proof.test.py",
    "scripts/tests/plan-rust-required-scope-private-and-expanded-native.test.py",
    "scripts/tests/plan-rust-required-scope-retired-and-viewer.test.py",
    "scripts/tests/plan-rust-required-scope-selection-part1.test.py",
    "scripts/tests/plan-rust-required-scope-selection-part2.test.py",
    "scripts/tests/plan-rust-required-scope-selection-part3.test.py",
    "scripts/tests/plan-rust-required-scope-selection-part4.test.py",
    "scripts/tests/plan-rust-required-scope-selection-part5.test.py",
    "scripts/tests/plan-rust-required-scope-selection-part6.test.py",
    "scripts/tests/plan-rust-required-scope-slice-and-cfg.test.py",
    "scripts/tests/plan-rust-required-scope-targeted-plans.test.py",
    "scripts/tests/plan-rust-required-scope-worker-local.test.py",
    "scripts/tests/ci-engine-unit.test.py",
    "scripts/tests/ci-required-result.test.py",
    "scripts/ci-required-result.test.py",
    "scripts/tests/ci-cache-archive.test.py",
    "scripts/ci-cache-archive.test.py",
    "scripts/tests/ci-python-control-contracts.test.py",
    "scripts/ci-python-control-contracts.test.py",
})


def _git_checked(args: list[str], *, root: Path) -> str:
    return subprocess.check_output(["git", "-C", str(root), *args], text=True)


def _git_blob_exists(root: Path, rev: str, rel_path: str) -> bool:
    return subprocess.run(
        ["git", "-C", str(root), "cat-file", "-e", f"{rev}:{rel_path}"],
        capture_output=True,
        check=False,
    ).returncode == 0


def _git_regular_source(root: Path, rev: str, rel_path: str) -> str:
    if not re.fullmatch(r"[0-9a-f]{40}", rev):
        raise ValueError(f"invalid policy_sha: {rev!r}")
    if (
        not rel_path.startswith(("scripts/", "crates/"))
        or not rel_path.endswith(".test.py")
        or ".." in rel_path.split("/")
        or "\\" in rel_path
    ):
        raise ValueError(f"untrusted test path: {rel_path!r}")
    listing = _git_checked(["ls-tree", "-z", rev, "--", rel_path], root=root).split("\0")
    if len(listing) != 2 or listing[1] != "":
        raise ValueError(f"missing tracked baseline test at {rev}: {rel_path}")
    meta, found = listing[0].split("\t", 1)
    mode, kind, _ = meta.split(" ")
    if found != rel_path or kind != "blob" or mode not in ("100644", "100755"):
        raise ValueError(f"baseline test is not a regular Git blob: {rel_path}")
    return _git_checked(["show", f"{rev}:{rel_path}"], root=root)


def test_inventory(source: str) -> tuple[str, list[str]]:
    tree = ast.parse(source)
    classes = {node.name: node for node in tree.body if isinstance(node, ast.ClassDef)}
    resolved: dict[str, tuple[bool, set[str]]] = {}
    visiting: set[str] = set()

    def methods(name: str) -> tuple[bool, set[str]]:
        if name in resolved:
            return resolved[name]
        if name in visiting:
            raise ValueError("cyclic test class inventory")
        visiting.add(name)
        node = classes[name]
        inherited: set[str] = set()
        is_case = False
        for base in node.bases:
            bname = ast.unparse(base)
            if bname in ("unittest.TestCase", "TestCase"):
                is_case = True
            elif bname in classes:
                p_case, p_methods = methods(bname)
                is_case |= p_case
                inherited.update(p_methods)
        inherited.update(
            child.name
            for child in node.body
            if isinstance(child, (ast.FunctionDef, ast.AsyncFunctionDef)) and child.name.startswith("test")
        )
        visiting.remove(name)
        resolved[name] = (is_case, inherited)
        return resolved[name]

    ids = sorted(f"{cname}.{m}" for cname in classes for ok, ms in [methods(cname)] if ok for m in ms)
    if ids:
        return "unittest", ids
    if any(isinstance(n, ast.FunctionDef) and n.name == "main" for n in tree.body) and any(isinstance(n, ast.Assert) for n in ast.walk(tree)):
        return "main", ["main"]
    raise ValueError("contract has no statically enumerable unittest cases or asserted main")


def _is_evolving_suite(path: str, contracts: dict, scoped_ctrl: dict, root: Path) -> bool:
    if path in EVOLVING_POLICY_TESTS:
        return True
    base_name = path.removeprefix("scripts/tests/").removeprefix("scripts/")
    for ev in EVOLVING_POLICY_TESTS:
        ev_stem = ev.removeprefix("scripts/tests/").removesuffix(".test.py")
        if base_name.startswith(ev_stem + "-") and base_name.endswith(".test.py"):
            shard_stem = path.removesuffix(".test.py")
            parent_dir, _, sname = shard_stem.rpartition("/")
            pfx = (parent_dir + "/") if parent_dir else ""
            impls = (shard_stem + ".py", pfx + sname.replace("-", "_") + ".py")
            if any(imp in contracts or imp in scoped_ctrl or (root / imp).exists() for imp in impls):
                return False
            return True
    return False


def _policy_migration_paths(root: Path, policy_sha: str, plan: dict, config: dict) -> list[str]:
    hotfix = (
        plan.get("ci_hotfix_override") is True
        and plan.get("execution_profile") == "pr-fast"
        and plan.get("scope") == "targeted"
        and {"baseline", "workflow_governance"}.issubset(plan.get("groups", ()))
    )
    if not hotfix:
        if plan.get("scope") not in ("full", "explicit-full"):
            return []
        expected = set(config.get("groups", ()))
        if (
            config.get("formal_full_profiles_only_version") == 1
            and plan.get("formal_full_profiles_only_version") == 1
            and plan.get("scope") == "full"
            and plan.get("execution_profile") in ("pr-fast", "main-fast")
        ):
            expected.discard("formal_process")
        if set(plan.get("groups", ())) != expected:
            raise ValueError("full Python control migration omitted a required group")
    boundaries = [
        "scripts/ci-required-scope.json",
        "scripts/governance/ci_gate/trusted_baseline_contracts.py",
        "scripts/ci-python-control-contracts.py",
    ]
    changed: set[str] = set()
    for field in ("source_sha", "tested_sha"):
        rev = plan.get(field, "")
        if not isinstance(rev, str) or not re.fullmatch(r"[0-9a-f]{40}", rev):
            raise ValueError("invalid Python control source identity")
        prev = _git_checked(["merge-base", policy_sha, rev], root=root).strip() if field == "source_sha" else policy_sha
        changed.update(_git_checked(["diff", "--name-only", "--no-renames", prev, rev, "--", *boundaries], root=root).splitlines())
    return sorted(changed)


def _without_main_guard(source: str, filename: str):
    tree = ast.parse(source, filename)
    tree.body = [
        node
        for node in tree.body
        if not (
            isinstance(node, ast.If)
            and isinstance(node.test, ast.Compare)
            and isinstance(node.test.left, ast.Name)
            and node.test.left.id == "__name__"
            and len(node.test.ops) == 1
            and isinstance(node.test.ops[0], ast.Eq)
            and len(node.test.comparators) == 1
            and isinstance(node.test.comparators[0], ast.Constant)
            and node.test.comparators[0].value == "__main__"
        )
    ]
    return compile(tree, filename, "exec")


def _inject_support_driver_helpers(module, root: Path, path: str, work_dir: Path) -> None:
    if path not in ("scripts/ci-support-profiles.test.py", "scripts/tests/ci-support-profiles.test.py"):
        return
    driver = root / "scripts/ci-tests.sh"
    if not driver.is_file() or "# ci-driver-library: functions-v1" not in driver.read_text(encoding="utf-8").splitlines():
        return
    startup = work_dir / "support-fixture-bash-env.sh"
    startup.write_text("unset BASH_ENV\nsource " + shlex.quote(str(driver)) + " || exit $?\n", encoding="utf-8")
    original = module.subprocess

    class _SupportSubprocess:
        def __getattr__(self, name: str):
            return getattr(original, name)

        def run(self, command, *args, **kwargs):
            if (
                isinstance(command, (list, tuple))
                and len(command) in (6, 7)
                and list(command[:2]) == ["bash", "-c"]
                and (command[3], len(command)) in (("test", 7), ("full-support", 6))
                and command[4] == sys.executable
                and command[5] == str(root / "scripts")
            ):
                env = kwargs.get("env")
                kwargs["env"] = dict(os.environ if env is None else env, BASH_ENV=str(startup))
            return original.run(command, *args, **kwargs)

    module.subprocess = _SupportSubprocess()


def run_worker(request_path: Path, witness_path: Path) -> None:
    req = json.loads(request_path.read_text(encoding="utf-8"))
    root = Path(req["root"]).resolve()
    snapshot = Path(req["snapshot"]).resolve()
    path = req["path"]
    filename = str(root / path)
    source = (snapshot / path).read_text(encoding="utf-8")
    orig_get_code = importlib.machinery.SourceFileLoader.get_code

    def _trusted_test_code(loader, fullname):
        try:
            rel = Path(loader.path).resolve().relative_to(root)
        except ValueError:
            return orig_get_code(loader, fullname)
        saved = snapshot / rel
        if str(rel).endswith(".test.py") and saved.is_file():
            txt = saved.read_text(encoding="utf-8")
            logical = str(root / rel)
            linecache.cache[logical] = (len(txt), None, txt.splitlines(keepends=True), logical)
            return compile(txt, logical, "exec")
        return orig_get_code(loader, fullname)

    importlib.machinery.SourceFileLoader.get_code = _trusted_test_code
    sys.path.insert(0, str(root / "scripts"))
    sys.path.insert(0, str((root / path).parent))
    sys.dont_write_bytecode = True
    mod = types.ModuleType("__main__")
    mod.__file__ = filename
    sys.modules["__main__"] = mod
    linecache.cache[filename] = (len(source), None, source.splitlines(keepends=True), filename)
    exec(_without_main_guard(source, filename), mod.__dict__)
    _inject_support_driver_helpers(mod, root, path, request_path.parent)

    completed: list[str] = []
    successes: list[str] = []

    class _Result(unittest.TextTestResult):
        def stopTest(self, test):
            completed.append(test.id().removeprefix("__main__."))
            super().stopTest(test)

        def addSuccess(self, test):
            successes.append(test.id().removeprefix("__main__."))
            super().addSuccess(test)

    if req.get("kind") == "main":
        mod.main()
        report = {"completed": ["main"], "count": 1, "passed": True, "skipped": 0, "successes": ["main"]}
    else:
        suite = unittest.defaultTestLoader.loadTestsFromNames(req["ids"], mod)
        res = unittest.TextTestRunner(verbosity=1, resultclass=_Result).run(suite)
        report = {
            "completed": completed,
            "count": res.testsRun,
            "passed": res.wasSuccessful(),
            "skipped": len(res.skipped),
            "successes": successes,
        }
    witness_path.write_text(json.dumps(report, sort_keys=True), encoding="utf-8")
    if not report["passed"] or report["skipped"] != 0:
        raise SystemExit(1)


def _execute_one_baseline_suite(root: Path, snapshot: Path, path: str, kind: str, ids: list[str]) -> int:
    with tempfile.TemporaryDirectory(prefix="ci-trusted-worker-") as td:
        tdir = Path(td)
        req_p = tdir / "request.json"
        wit_p = tdir / "witness.json"
        req_p.write_text(json.dumps({"ids": ids, "kind": kind, "path": path, "root": str(root), "snapshot": str(snapshot)}), encoding="utf-8")
        env = dict(os.environ)
        env.pop("PYTHONPATH", None)
        if not env.get("OASIS7_CI_BIN"):
            import tomllib
            pol = root / "ci/policy.toml"
            ci_ver = tomllib.loads(pol.read_text(encoding="utf-8")).get("ci_version", "1.6.0") if pol.is_file() else "1.6.0"
            prebuilt = Path("/opt/oasis7-ci") / str(ci_ver) / "bin/oasis7-ci"
            if prebuilt.is_file():
                env["OASIS7_CI_BIN"] = str(prebuilt)
            else:
                runner_tmp = os.environ.get("RUNNER_TEMP") or tempfile.gettempdir()
                shared_rel = Path(runner_tmp) / f"oasis7-ci-{ci_ver}-{os.getuid()}" / "release/oasis7-ci"
                for cand_bin in (shared_rel, root / "tools/oasis7-ci/target/release/oasis7-ci", root / "tools/oasis7-ci/target/debug/oasis7-ci"):
                    if cand_bin.is_file():
                        env["OASIS7_CI_BIN"] = str(cand_bin)
                        break
        proc = subprocess.run(
            [sys.executable, "-I", str(Path(__file__).resolve()), "_worker", "--request", str(req_p), "--witness", str(wit_p)],
            cwd=root,
            env=env,
            capture_output=True,
            text=True,
        )
        if proc.stdout:
            sys.stdout.write(proc.stdout)
        if proc.stderr:
            sys.stderr.write(proc.stderr)
        if proc.returncode != 0 or not wit_p.is_file():
            raise RuntimeError(f"trusted baseline contract failed or lacked completion witness: {path}")
        witness = json.loads(wit_p.read_text(encoding="utf-8"))
        if (
            witness.get("passed") is not True
            or witness.get("skipped") != 0
            or witness.get("count") != len(ids)
            or sorted(witness.get("successes", ())) != sorted(ids)
        ):
            raise RuntimeError(f"trusted baseline contract witness mismatch for {path}: {witness}")
        return len(ids)


def run_trusted_baseline_contracts(root: Path, policy_sha: str, plan: dict) -> int:
    base_cfg_raw = _git_checked(["show", f"{policy_sha}:scripts/ci-required-scope.json"], root=root)
    base_cfg = json.loads(base_cfg_raw)
    cand_cfg_p = root / "scripts/ci-required-scope.json"
    if not cand_cfg_p.is_file() or cand_cfg_p.is_symlink():
        raise ValueError("missing or symlinked candidate scripts/ci-required-scope.json")
    cand_cfg = json.loads(cand_cfg_p.read_text(encoding="utf-8"))

    migration = _policy_migration_paths(root, policy_sha, plan, base_cfg)
    base_gov = set(base_cfg.get("workflow_governance_python_tests", ())) - RETIRED_V0_GOVERNANCE_TESTS
    cand_gov = set(cand_cfg.get("workflow_governance_python_tests", ()))
    dropped_gov = sorted(p for p in (base_gov - cand_gov) if not p.startswith("crates/oasis7_custody_worker/"))
    if dropped_gov and not migration:
        raise ValueError(f"candidate retired registered workflow_governance_python_tests without policy migration: {dropped_gov}")

    contracts = base_cfg.get("python_control_contracts", {})
    scoped_ctrl = base_cfg.get("scoped_control_paths", {})
    selected_map = plan.get("python_control_tests") if isinstance(plan.get("python_control_tests"), dict) else {}
    selected = sorted(
        {
            t
            for tlist in selected_map.values()
            if isinstance(tlist, list)
            for t in tlist
            if isinstance(t, str) and t not in RETIRED_V0_GOVERNANCE_TESTS
        }
    )

    tasks: dict[str, tuple[str, list[str]]] = {}
    with tempfile.TemporaryDirectory(prefix="ci-trusted-baseline-") as td:
        snapshot = Path(td)
        needed_files = sorted(set(FIXED_TESTS) | set(selected))
        for rel in needed_files:
            alt = "scripts/" + rel.removeprefix("scripts/tests/") if rel.startswith("scripts/tests/") else "scripts/tests/" + rel.removeprefix("scripts/")
            resolved_base = None
            for cand_rel in (rel, alt):
                try:
                    src = _git_regular_source(root, policy_sha, cand_rel)
                    resolved_base = (cand_rel, src)
                    break
                except (subprocess.CalledProcessError, ValueError):
                    continue
            if resolved_base is None:
                raise ValueError(f"missing baseline test in policy_sha {policy_sha}: {rel}")
            base_rel, base_src = resolved_base
            dst = snapshot / base_rel
            dst.parent.mkdir(parents=True, exist_ok=True)
            dst.write_text(base_src, encoding="utf-8")

            cand_file = root / rel if (root / rel).is_file() else (root / alt)
            if not cand_file.is_file() or cand_file.resolve() != cand_file:
                if not migration:
                    raise ValueError(f"candidate removed or symlinked registered Python test: {rel}")
                continue
            cand_kind, cand_ids = test_inventory(cand_file.read_text(encoding="utf-8"))

            if rel in FIXED_TESTS:
                req_ids = list(FIXED_TESTS[rel])
                missing = sorted(set(req_ids) - set(cand_ids))
                if missing:
                    raise ValueError(f"candidate retired FIXED_TESTS safety assertions in {rel}: {missing}")
                if (
                    rel == "scripts/tests/ci-workflow.test.py"
                    and migration
                    and not (root / "scripts/ci-python-control-contracts.py").exists()
                    and _git_blob_exists(root, policy_sha, "scripts/ci-python-control-contracts.py")
                ):
                    retiring_runner_coupled = {
                        "Workflow.test_candidate_source_input_requires_trusted_main_dispatch",
                        "Workflow.test_full_gate_produces_verifiable_policy_bound_receipt_from_real_authority",
                        "Workflow.test_python_control_assertions_use_fixed_baseline_and_pinned_offline_tools",
                    }
                    req_ids = [m for m in req_ids if m not in retiring_runner_coupled]
                tasks[base_rel] = ("unittest", req_ids)

            if rel in selected and not _is_evolving_suite(base_rel, contracts, scoped_ctrl, root):
                if not migration:
                    base_kind, full_base_ids = test_inventory(base_src)
                    missing_base = sorted(set(full_base_ids) - set(cand_ids))
                    if base_kind != cand_kind or missing_base:
                        raise ValueError(f"candidate dropped baseline contract cases in {rel}: {missing_base}")
                    tasks[base_rel] = (base_kind, full_base_ids)

        # Copy any sibling test helper modules under scripts/tests/ from policy_sha if present
        workers = min(max(os.cpu_count() or 2, 2), 4, max(len(tasks), 1))
        total_cases = 0
        with ThreadPoolExecutor(max_workers=workers) as pool:
            futs = {
                pool.submit(_execute_one_baseline_suite, root, snapshot, bpath, bkind, ids): bpath
                for bpath, (bkind, ids) in sorted(tasks.items())
            }
            for fut in as_completed(futs):
                total_cases += fut.result()

    print(
        "trusted_baseline_contracts="
        + json.dumps({"baseline_suites": len(tasks), "migration": bool(migration), "witnessed_cases": total_cases}, sort_keys=True),
        flush=True,
    )
    return total_cases


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", nargs="?", default="run", choices=("run", "_worker"))
    parser.add_argument("--repo-root", type=Path, default=Path.cwd())
    parser.add_argument("--policy-sha")
    parser.add_argument("--plan", type=Path)
    parser.add_argument("--request", type=Path)
    parser.add_argument("--witness", type=Path)
    args = parser.parse_args(argv)
    if args.mode == "_worker":
        if not args.request or not args.witness:
            parser.error("_worker requires --request and --witness")
        run_worker(args.request, args.witness)
        return 0
    if not args.policy_sha or not args.plan:
        parser.error("run requires --policy-sha and --plan")
    plan_doc = json.loads(args.plan.read_text(encoding="utf-8"))
    cases = run_trusted_baseline_contracts(args.repo_root.resolve(), args.policy_sha, plan_doc)
    print(f"Trusted baseline Python control contracts passed ({cases} witnessed baseline assertions).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
