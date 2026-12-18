#!/usr/bin/env python3
"""Run immutable baseline CI assertions against the tested Python implementation.

This runner is copied from policy_sha by the selector job. It never uses a
candidate test file as the authority for a narrowed CI-control change.
"""
import argparse
import ast
from concurrent.futures import ThreadPoolExecutor, as_completed
import copy
import fnmatch
import hashlib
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
import threading
import time
import types
import unittest


VERSION = 1
PLANNER_TEST = 'scripts/plan-rust-required-scope.test.py'
EVOLVING_POLICY_TESTS = frozenset({
    'scripts/tests/ci-workflow-core-part14.test.py',
    PLANNER_TEST,
    'scripts/ci-bin-ownership.test.py',
    'scripts/ci-cache-maintenance.test.py',
    'scripts/ci-cache-policy.test.py',
    'scripts/tests/ci-contract-jobs.test.py',
    'scripts/tests/ci-engine-unit.test.py',
    'scripts/tests/ci-formal-process.test.py',
    'scripts/tests/ci-full-result.test.py',
    'scripts/tests/ci-local-check.test.py',
    'scripts/tests/ci-portable-cache-container-contract.test.py',
    'scripts/ci-release-web-image.test.py',
    'scripts/tests/ci-required-result.test.py',
    'scripts/ci-rust-cache-admission.test.py',
    'scripts/tests/ci-storage-acceptance.test.py',
    'scripts/tests/ci-support-profiles.test.py',
    'scripts/ci-workflow.test.py',
    'scripts/tests/ci-workspace-cache.test.py',
})
# These are safety properties, not an exhaustive snapshot of path-selection,
# workflow DAG wiring, or mid-migration module ownership. Evolving suites run
# these immutable baseline red-lines from policy_sha while executing their
# complete updated suite from the candidate checkout.
FIXED_TESTS = {
    'scripts/tests/ci-workflow-core-part14.test.py': [
        'TrustedWorkspaceFeatureGateTests.test_trusted_workspace_feature_gate_cannot_be_removed_or_bypassed',
    ],
    PLANNER_TEST: [
        'Selection.test_unknown_inputs_block_even_with_full_control_or_extra_groups',
        'Selection.test_unknown_deleted_and_renamed_endpoints_block',
        'Selection.test_wrong_merge_source_and_unrelated_base_fail_closed',
        'Selection.test_merge_resolution_lock_change_still_full',
        'Selection.test_source_lock_change_still_full_on_advanced_target',
        'Selection.test_component_unavailable_feature_keeps_expanded_execution',
        'Selection.test_fast_test_tier_downgrade_requires_full_feature_execution',
        'Selection.test_fast_unmapped_ignore_is_rejected_instead_of_silently_skipped',
        'Selection.test_fast_item_macros_keep_full_coverage_for_every_delimiter',
        'Selection.test_fast_cross_module_same_function_name_cannot_hide_test_tier_move',
        'Selection.test_component_native_host_build_dependencies_keep_generated_portable_consumers',
        'Selection.test_component_native_proc_macro_dependencies_keep_generated_portable_consumers',
        'Selection.test_component_portable_and_alternate_library_mounts_keep_wasm_and_launcher',
        'Selection.test_component_unparsed_explicit_cargo_root_cannot_prove_portable_exclusion',
        'Selection.test_fast_cross_package_path_and_include_cannot_authorize_shared_tests',
        'Selection.test_bounded_inventory_old_policy_cannot_self_enrol_from_candidate',
        'Selection.test_fast_capability_must_come_from_trusted_config',
        'Selection.test_full_profile_expands_inventory_without_diff_and_binds_fixed_identity',
        'EnclosingFunctionCfgOwners.test_added_module_does_not_change_existing_initializer_cfg_policy',
        'EnclosingFunctionCfgOwners.test_initializer_expression_or_gate_changes_keep_expanded_coverage',
        'EnclosingFunctionCfgOwners.test_function_impl_and_module_moves_do_not_cancel_cfg_changes',
        'EnclosingFunctionCfgOwners.test_macro_and_unknown_parent_contexts_keep_conservative_handling',
    ],
    'scripts/ci-bin-ownership.test.py': [
        'Ownership.test_core_is_library_and_original_executable_names_survive_once',
        'Ownership.test_newapi_service_has_no_transitive_world_dependency',
        'Ownership.test_light_tool_and_provider_normal_build_dependency_boundaries',
        'Ownership.test_signer_protocol_and_client_storage_are_independent_foundations',
        'Ownership.test_client_proof_library_has_no_normal_world_or_node_dependency',
        'Ownership.test_shared_launch_configuration_and_artifact_adapter_do_not_depend_on_world',
        'Ownership.test_no_cross_package_source_borrowing_from_binary_directories',
    ],
    'scripts/ci-cache-maintenance.test.py': [
        'RetentionTests.test_dry_run_never_deletes',
        'RetentionTests.test_invalid_api_fields_cannot_produce_a_deletion_plan',
        'RetentionTests.test_later_inventory_failure_or_missing_current_causes_zero_deletes',
        'RetentionTests.test_other_refs_unknown_keys_and_other_families_are_never_deleted',
        'TrustTests.test_pr_tag_local_and_wrong_sha_are_rejected_before_any_api_call',
        'TrustTests.test_real_run_identity_is_required_and_old_run_timestamp_is_used',
    ],
    'scripts/ci-cache-policy.test.py': [
        'AdmissionTests.test_every_repository_ref_and_cache_family_counts_before_upload',
        'AdmissionTests.test_exact_immutable_key_and_unknown_quota_are_never_saved',
        'AdmissionTests.test_invalid_rotation_reserve_fails_closed_and_zero_preserves_default_admission',
        'CapacityEvidenceTests.test_incomplete_or_invalid_inventory_cannot_fall_back_or_use_quota',
        'OrdinaryUploadBudgetTests.test_existing_key_remains_immutable',
    ],
    'scripts/tests/ci-contract-jobs.test.py': [
        'TestContractJobs.test_rejects_duplicate_jobs_outside_managed_block',
        'TestContractJobs.test_rejects_markers_outside_jobs',
        'TestContractJobs.test_rejects_missing_begin_marker',
        'TestContractJobs.test_rejects_missing_end_marker',
        'TestContractJobs.test_rejects_symlink_parent_directory',
        'TestContractJobs.test_rejects_symlink_workflow',
        'TestContractJobs.test_rejects_unknown_or_missing_group_in_scope_config',
    ],
    'scripts/tests/ci-engine-unit.test.py': [
        'AuthorityLauncherTests.test_launcher_isolates_cwd_allows_sibling_and_rejects_symlink',
        'CapabilitySchemaTests.test_rejects_order_physical_and_orphan_violations',
        'RustSourceGraphTests.test_uncertain_paths_and_cfg_three_valued',
    ],
    'scripts/tests/ci-formal-process.test.py': [
        'Transition.test_selected_requires_real_success_and_not_selected_requires_skip',
        'Transition.test_formal_builder_failure_and_skip_combinations',
        'FastExecutionSelection.test_old_planner_and_uncertain_scope_cannot_narrow_old_inventory',
        'FastExecutionSelection.test_changed_test_policy_includes_expanded_features_before_merge',
        'FastExecutionSelection.test_source_and_tested_merge_are_bound_separately',
        'FastExecutionSelection.test_subset_artifact_rejects_another_consumer_plan_before_files',
        'FastExecutionSelection.test_selected_package_or_behavior_cannot_disappear_from_artifact',
        'FastExecutionSelection.test_selected_fast_bundle_runs_behavior_and_rejects_zero_execution',
        'FastTargetInventory.test_minimum_cases_target_and_actual_features_are_verified',
        'FastTargetInventory.test_full_supplements_cannot_replace_original_required_inventory',
        'InlineExecutionSelection.test_known_inline_capability_rejects_incomplete_or_expanded_plans',
        'InlineExecutionSelection.test_clippy_owner_requires_the_complete_known_inline_plan',
        'DriverCoverage.test_inline_driver_builds_once_runs_manifest_and_propagates_each_failure',
    ],
    'scripts/tests/ci-full-result.test.py': [
        'Collections.test_unsafe_artifact_redirects_never_open_storage',
        'DefinitionDigest.test_complete_governance_assertions_are_hashed_at_the_fixed_revision',
        'DefinitionDigest.test_complete_governance_inventory_cannot_escape_or_duplicate_files',
        'DefinitionDigest.test_digest_reads_contracts_at_fixed_revision_not_worktree',
        'DefinitionDigest.test_invalid_trusted_contract_paths_fail_before_reading_unowned_data',
        'DefinitionDigest.test_trusted_python_runner_change_invalidates_previous_definition',
        'InheritedAttempts.test_attempt_identity_and_missing_producer_timing_fail_closed',
        'InheritedAttempts.test_changed_failed_incomplete_or_ambiguous_alias_cannot_reuse_old_evidence',
        'InheritedAttempts.test_newer_artifact_cannot_be_skipped_or_forged_from_an_alias',
        'PeriodicAdmission.test_untrusted_workflow_or_current_context_fails_before_writing_a_decision',
        'PublicationSource.test_candidate_cli_still_requires_main_policy_and_full_result',
        'PublicationSource.test_only_trusted_main_testnet_can_opt_in_to_a_fixed_unmerged_source',
        'Qualification.test_candidate_bootstrap_old_definition_and_wrong_event_fail',
        'Qualification.test_failed_cancelled_missing_ambiguous_and_old_actual_gate',
        'Qualification.test_missing_platform_result_or_inventory_entry_fails',
        'Qualification.test_source_policy_attempt_and_repository_are_bound',
    ],
    'scripts/tests/ci-local-check.test.py': [
        'Entry.test_empty_plan_is_not_success_and_unique_reports_preserve_previous',
        'Entry.test_old_policy_cannot_be_replaced_by_candidate_and_unknown_stays_blocked',
        'Entry.test_report_write_failure_never_leaves_success_summary',
        'Entry.test_selected_unsupported_group_and_full_block_before_any_driver',
        'Evidence.test_counts_require_real_completion_and_reject_zero_skip_unknown',
        'InputCapture.test_ignored_directory_symlink_cannot_hide_baseline_input',
        'InputCapture.test_symlink_unreadable_and_external_dependency_block',
        'SupportContracts.test_invalid_and_expanded_support_plans_never_start_the_driver',
        'SupportContracts.test_support_failure_unknown_zero_and_skipped_cases_stop_later_profiles',
    ],
    'scripts/tests/ci-portable-cache-container-contract.test.py': [
        'PortableContainerContract.test_image_mount_uid_role_and_scope_mutations_fail_closed',
        'PortableContainerContract.test_original_prepare_admission_and_exact_key_negatives_are_preserved',
        'PortableContainerContract.test_preflight_and_mold_cannot_move_after_tool_io',
    ],
    'scripts/ci-release-web-image.test.py': [
        'SourceCompatibility.test_each_tool_change_and_missing_source_reject',
        'SourceCompatibility.test_matching_symlinks_or_missing_material_do_not_admit',
    ],
    'scripts/tests/ci-required-result.test.py': [
        'Results.test_command_center_failure_cannot_pass_gate',
        'Results.test_expected_success',
        'Results.test_selected_failure_cancelled_missing_skipped_unknown',
        'Results.test_selected_workspace_support_failure_or_missing_result_fails_gate',
        'Results.test_select_failure_or_skip',
        'Results.test_unselected_failure_is_not_hidden',
        'Results.test_added_workflow_dependency_must_explicitly_succeed',
        'Results.test_invalid_groups_fail_closed',
        'Results.test_extra_legacy_plan_fields_do_not_change_results',
        'Results.test_full_main_and_exact_manual_candidate',
        'Results.test_full_rejects_every_missing_or_unsuccessful_required_job',
        'Results.test_full_cannot_hide_platform_by_omitting_inventory',
        'Results.test_full_checks_exact_identity_profile_and_inventory_version',
        'Results.test_full_candidate_requires_read_only_full_lane_not_main_success',
    ],
    'scripts/ci-rust-cache-admission.test.py': [
        'AdmissionTests.test_archive_growth_during_inventory_cannot_reuse_admission',
        'AdmissionTests.test_candidate_stale_workflow_wrong_job_and_wrong_family_cannot_upload',
        'AdmissionTests.test_known_create_shape_and_private_archive_directory_are_required',
        'AdmissionTests.test_missing_inventory_invalid_budget_and_bad_archive_fail_closed',
        'AdmissionTests.test_real_tar_failure_never_authorizes_upload',
        'AdmissionTests.test_unknown_family_is_not_echoed_at_any_denied_checkpoint',
    ],
    'scripts/tests/ci-storage-acceptance.test.py': [
        'Contracts.test_summary_rejects_missing_duplicate_mixed_identity_and_failed_jobs',
        'Contracts.test_summary_rejects_partial_nonzero_timeout_cancelled_or_unclean',
        'FixtureContracts.test_results_outside_fixture_and_temporary_symlink_rejected',
        'FixtureContracts.test_wrong_runner_identity_rejected_before_filesystem_operations',
    ],
    'scripts/tests/ci-support-profiles.test.py': [
        'Profiles.test_failure_is_not_completed',
        'Profiles.test_game_client_ci_cannot_silently_skip_missing_isolation',
        'Profiles.test_game_client_hosted_cross_uid_failure_prevents_completion',
        'Profiles.test_invalid_lists_fail_before_execution',
        'Profiles.test_old_trusted_plan_cannot_narrow_support',
        'Profiles.test_plan_omissions_and_unknown_versions_rejected',
        'ViewerChecks.test_viewer_failed_build_does_not_smoke_stale_dist',
        'ViewerChecks.test_viewer_zero_exit_with_detached_child_cannot_reach_security_smoke',
    ],
    'scripts/ci-workflow.test.py': [
        'AllWorkflowJobsTimeoutGuardTests.test_every_executable_workflow_job_declares_timeout_minutes',
        'BrowserDownloadCache.test_archive_writer_rejects_foreign_identity_unbounded_restore_and_unadmitted_save',
        'PriorityRunnerRoutingContractTests.test_ci_priority_label_routes_same_repo_pr_required_jobs_only',
        'PriorityRunnerRoutingContractTests.test_noop_label_runs_never_publish_skipped_required_gate_or_cancel_preview',
        'WorkerToolCache.test_writer_rejects_foreign_identity_unbounded_keys_and_unadmitted_save',
        'Workflow.test_candidate_source_input_requires_trusted_main_dispatch',
        'Workflow.test_dependency_save_requires_success_and_current_trusted_source',
        'Workflow.test_explicit_full_gate_covers_every_group_and_records_only_success',
        'Workflow.test_failed_scope_planning_reports_gate_failure_before_artifact_download',
        'Workflow.test_full_gate_produces_verifiable_policy_bound_receipt_from_real_authority',
        'Workflow.test_governance_mode_is_fixed_before_candidate_code_can_write_outputs',
        'Workflow.test_invalid_selected_group_cannot_silently_skip_command',
        'Workflow.test_manual_candidate_full_is_read_only_and_not_scheduled',
        'Workflow.test_old_policy_cannot_be_replaced_by_candidate_fast_policy',
        'Workflow.test_partial_fast_builds_and_main_dispatched_candidates_never_write_cache',
        'Workflow.test_preview_is_cold_read_only_and_independent_of_required_authority',
        'Workflow.test_python_control_assertions_use_fixed_baseline_and_pinned_offline_tools',
        'Workflow.test_required_gate_runs_real_json_cli_with_large_file_and_preserves_failure',
        'Workflow.test_shared_cache_checkout_verifies_actual_current_main_source',
        'Workflow.test_trusted_closure_and_safe_checkout',
        'Workflow.test_trusted_writer_only_runs_on_protected_main',
    ],
    'scripts/tests/ci-workspace-cache.test.py': [
        'Workspace.test_formal_components_have_exact_writer_and_reader_boundaries',
        'Workspace.test_only_matching_trusted_main_lane_can_stage',
        'Workspace.test_manual_writer_requires_full_in_event_payload',
        'Workspace.test_stage_rechecks_capacity_and_never_saves_when_inventory_grows',
        'Workspace.test_stage_rejects_untrusted_or_nonfull_manual_runs_before_preparation',
        'Workspace.test_stage_round_trip_and_restore_requires_compatible_key',
        'Workspace.test_wrong_selection_cannot_be_uploaded_as_ordinary',
        'BoundedWorkspace.test_malformed_baseline_cannot_name_unrecorded_or_partial_units',
        'BoundedWorkspace.test_malformed_capture_cannot_be_pruned_into_success',
        'BoundedWorkspace.test_pack_retries_are_bounded_and_do_not_publish_an_oversized_archive',
    ],
    'scripts/ci-python-control-contracts.test.py': [
        'TrustedContracts.test_baseline_code_loads_candidate_with_correct_main_and_inherited_inventory',
        'TrustedContracts.test_removing_candidate_tests_cannot_hide_a_broken_implementation',
        'TrustedContracts.test_import_exit_zero_and_os_exit_zero_have_no_completion_witness',
        'TrustedContracts.test_selected_test_failure_skip_and_empty_inventory_fail_closed',
        'TrustedContracts.test_candidate_cannot_retire_one_case_while_other_cases_still_exist',
        'TrustedContracts.test_procedural_main_cannot_drop_one_scenario_or_its_assertions',
        'TrustedContracts.test_procedural_scenario_failure_caught_by_main_is_still_failure',
        'TrustedContracts.test_inline_procedural_scenarios_have_stable_required_identities',
        'TrustedContracts.test_baseline_test_helpers_cannot_be_replaced_by_candidate_noops',
        'TrustedContracts.test_support_shell_uses_candidate_transitive_helpers_and_keeps_baseline_assertions',
        'TrustedContracts.test_support_shell_injection_is_limited_to_its_independent_fixture',
        'TrustedContracts.test_legacy_support_driver_keeps_the_original_fixture_path',
        'TrustedContracts.test_fixed_safety_inventory_exists_in_current_repository',
        'SelectionAndMigration.test_registered_test_path_alone_selects_the_complete_baseline_contract',
        'SelectionAndMigration.test_target_only_policy_advance_does_not_authorize_source_migration',
        'SelectionAndMigration.test_full_dispatch_executes_fixed_and_selected_baseline_contracts',
    ],
}


def _sibling_python_impl_candidates(path):
    candidates = []
    paths = (path, 'scripts/' + path.removeprefix('scripts/tests/')) if path.startswith('scripts/tests/') else (path,)
    for p in paths:
        stem = p.removesuffix('.test.py')
        parent_dir, _, name = stem.rpartition('/')
        prefix = (parent_dir + '/') if parent_dir else ''
        candidates.extend((stem + '.py', prefix + name.replace('-', '_') + '.py'))
    return tuple(dict.fromkeys(candidates))


def _fixed_assertions(path):
    if path in FIXED_TESTS:
        return FIXED_TESTS.get(path)
    if path.startswith('scripts/') and path.count('/') == 1:
        return FIXED_TESTS.get('scripts/tests/' + path.removeprefix('scripts/'))
    if path.startswith('scripts/tests/'):
        return FIXED_TESTS.get('scripts/' + path.removeprefix('scripts/tests/'))
    return None


def evolving_policy_owner(path, contracts=None, *, root=None, policy_sha=None, scoped_control_paths=None):
    """Resolve an evolving suite or its pure `<stem>-*.test.py` shard to its fixed-redline parent."""
    if not isinstance(path, str) or not path.endswith('.test.py'):
        return None
    if path.startswith('scripts/tests/'):
        candidates = (path, 'scripts/' + path.removeprefix('scripts/tests/'))
    elif path.startswith('scripts/') and path.count('/') == 1:
        candidates = (path, 'scripts/tests/' + path.removeprefix('scripts/'))
    else:
        candidates = (path,)
    for candidate_path in candidates:
        if candidate_path in EVOLVING_POLICY_TESTS and _fixed_assertions(candidate_path):
            return candidate_path
    for candidate_path in candidates:
        if _fixed_assertions(candidate_path) is not None:
            return None
    for own_impl in _sibling_python_impl_candidates(path):
        if isinstance(contracts, dict) and own_impl in contracts:
            return None
        if isinstance(scoped_control_paths, dict) and own_impl in scoped_control_paths:
            return None
        if root is not None:
            candidate_impl = Path(root) / own_impl
            if candidate_impl.exists() or candidate_impl.is_symlink():
                return None
            if policy_sha is not None and checked(
                ['git', '--literal-pathspecs', 'ls-tree', policy_sha, '--', own_impl], root=root
            ).strip():
                return None
    for parent in sorted(EVOLVING_POLICY_TESTS, key=len, reverse=True):
        if _fixed_assertions(parent):
            parent_canonical = ('scripts/' + parent.removeprefix('scripts/tests/')) if parent.startswith('scripts/tests/') else parent
            parent_stems = (parent.removesuffix('.test.py') + '-', parent_canonical.removesuffix('.test.py') + '-')
            if any(candidate_path.startswith(stem) for candidate_path in candidates for stem in parent_stems):
                return parent
    return None



def checked(command, *, root, env=None):
    result = subprocess.run(command, cwd=root, env=env, text=True, capture_output=True)
    if result.returncode:
        raise ValueError(f'command failed ({result.returncode}): {command!r}\n'
                         + result.stdout + result.stderr)
    return result.stdout


def git_source(root, revision, path, *, governance=False):
    if not re.fullmatch(r'[0-9a-f]{40}', revision):
        raise ValueError('policy must be a fixed commit identity')
    if (not isinstance(path, str) or not path.startswith(('scripts/', 'crates/') if governance else 'scripts/')
            or '..' in path.split('/') or '\\' in path or Path(path).is_absolute()):
        raise ValueError('invalid trusted Python contract path')
    return checked(['git', 'show', f'{revision}:{path}'], root=root)


def governance_tests(config):
    """An explicit file inventory, never a candidate-supplied skip receipt."""
    paths = config.get('workflow_governance_python_tests')
    if (not isinstance(paths, list) or not paths or len(paths) > 256
            or any(not isinstance(path, str) or not path.startswith(('scripts/', 'crates/'))
                   or not path.endswith('.test.py')
                   or any(part in ('', '.', '..') for part in path.split('/'))
                   or any(character in path for character in ('\\', '*', '?', '[', ']'))
                   or any(ord(character) < 32 for character in path) for path in paths)
            or len(paths) != len(set(paths))):
        raise ValueError('invalid complete governance Python inventory')
    return paths


def run_governance_remaining(root):
    # Keep the final call outside an if/|| context: Bash would otherwise disable
    # errexit inside its functions and mask an earlier failing contract.
    subprocess.run(['bash', '--noprofile', '--norc', '-e', '-u', '-o', 'pipefail', '-c',
                    'driver_dir="$1/scripts"\nrepo_root="$1"\nci_python="$2"\ntier=required\n'
                    'source "$driver_dir/ci-tests.sh"\ncd "$repo_root"\n'
                    'run_workflow_governance_remaining_contract_tests\n',
                    'governance-remaining', str(root), sys.executable], cwd=root, check=True)


def local_governance(root):
    """Preserve each canonical CLI's local platform/optional-tool semantics."""
    paths = governance_tests(json.loads((root / 'scripts/ci-required-scope.json').read_text()))
    workers = 1 if os.environ.get('OASIS7_LOCAL_CHECK') == '1' else contract_workers(len(paths))
    if workers <= 1:
        for path in paths:
            subprocess.run([sys.executable, str(root / path)], cwd=root, check=True)
    else:
        ordered = sorted(paths, key=lambda path: (_HEAVY_CONTRACT_ORDER.get(path, 100), path))
        stop_event = threading.Event()
        results = {}

        def invoke(index, path):
            if stop_event.is_set():
                return
            completed = subprocess.run([sys.executable, str(root / path)], cwd=root,
                                       capture_output=True, text=True)
            results[index] = completed
            if completed.returncode != 0:
                stop_event.set()

        with ThreadPoolExecutor(max_workers=workers) as pool:
            futures = [pool.submit(invoke, index, path) for index, path in enumerate(ordered)]
            for future in as_completed(futures):
                future.result()
        first_failure = None
        for index, path in enumerate(ordered):
            completed = results.get(index)
            if completed is None:
                continue
            if completed.stdout:
                sys.stdout.write(completed.stdout)
                sys.stdout.flush()
            if completed.stderr:
                sys.stderr.write(completed.stderr)
                sys.stderr.flush()
            if completed.returncode != 0 and first_failure is None:
                first_failure = subprocess.CalledProcessError(completed.returncode, [sys.executable, str(root / path)])
        if first_failure is not None:
            raise first_failure
    run_governance_remaining(root)


def contract_selection(config, plan):
    if type(plan.get('python_control_contract_version')) is not int or plan['python_control_contract_version'] != VERSION:
        raise ValueError('unsupported Python control contract plan')
    paths, contracts = plan.get('python_control_paths'), config.get('python_control_contracts')
    if (not isinstance(paths, list) or any(not isinstance(path, str) for path in paths)
            or len(paths) != len(set(paths)) or not isinstance(contracts, dict)):
        raise ValueError('untrusted Python control path inventory')
    eligible = set(contracts)
    for spec in contracts.values():
        eligible.update(spec.get('tests', []))
    if set(paths) - eligible:
        raise ValueError('untrusted Python control path inventory')
    selected = (sorted(contracts) if plan.get('scope') == 'explicit-full' else
                [path for path, spec in contracts.items()
                 if path in paths or set(paths).intersection(spec['tests'])])
    expected = {}
    for path in selected:
        spec = contracts[path]
        if (not isinstance(spec, dict) or spec.get('group') not in plan.get('groups', [])
                or not isinstance(spec.get('tests'), list) or not spec['tests']
                or any(not isinstance(test, str) or not test.startswith('scripts/')
                       or not test.endswith('.test.py') or '..' in test.split('/')
                       or '\\' in test for test in spec['tests'])):
            raise ValueError('invalid baseline Python contract registration')
        expected.setdefault(spec['group'], set()).update(spec['tests'])
    expected = {group: sorted(tests) for group, tests in sorted(expected.items())}
    if plan.get('python_control_tests') != expected:
        raise ValueError('Python contract inventory differs from trusted baseline')
    if expected and 'workflow_governance' not in plan.get('groups', []):
        raise ValueError('Python contracts have no selected trusted executor')
    return sorted({test for tests in expected.values() for test in tests})


def procedural_cases(tree):
    functions = {node.name: node for node in tree.body if isinstance(node, ast.FunctionDef)}
    main = functions.get('main')
    if main is None:
        return [], {}, {}
    named = sorted({node.id for node in ast.walk(main) if isinstance(node, ast.Name)
                    and node.id in functions and node.id.startswith(('test_', 'scenario_'))})
    inline, occurrences, calls = {}, {}, []
    # Some legacy CLIs iterate a literal tuple of named local scenarios. Only
    # that proven local binding may use the name "scenario" without a matching
    # function definition; an imported or unresolved helper remains rejected.
    literals = {target.id: node.value for node in main.body if isinstance(node, ast.Assign)
                for target in node.targets if isinstance(target, ast.Name)}
    bound_scenarios = set()
    for node in ast.walk(main):
        if not isinstance(node, ast.For) or not isinstance(node.target, ast.Name) or node.target.id != 'scenario':
            continue
        values = literals.get(node.iter.id) if isinstance(node.iter, ast.Name) else node.iter
        if (isinstance(values, (ast.Tuple, ast.List)) and values.elts
                and all(isinstance(value, ast.Name) and value.id in named for value in values.elts)):
            bound_scenarios.update(id(child) for statement in node.body for child in ast.walk(statement)
                                   if isinstance(child, ast.Call) and isinstance(child.func, ast.Name)
                                   and child.func.id == 'scenario')

    def is_scenario(node):
        if (isinstance(node, ast.Call) and isinstance(node.func, ast.Name) and node.func.id == 'scenario'
                and 'scenario' not in functions and id(node) not in bound_scenarios):
            raise ValueError('procedural scenario has no local asserted implementation')
        return (isinstance(node, ast.Call) and isinstance(node.func, ast.Name)
                and node.func.id in functions and (node.func.id == 'scenario' or node.func.id in named))

    def visit(node, context=()):
        if isinstance(node, ast.For) and any(is_scenario(child) for child in ast.walk(node)):
            if not isinstance(node.iter, (ast.Tuple, ast.List)) or not isinstance(node.target, ast.Name):
                raise ValueError('procedural scenario loop requires an explicit finite inventory')
            for value in node.iter.elts:
                identity = node.target.id + '=' + ast.dump(value, include_attributes=False)
                for child in node.body:
                    visit(child, (*context, identity))
            for child in node.orelse:
                visit(child, context)
            return
        if is_scenario(node):
            calls.append((node, context))
        for child in ast.iter_child_nodes(node):
            visit(child, context)

    visit(main)
    # A named scenario may be called at several sites or inside a finite
    # parameter loop. Preserve the established single-call identity; witness
    # each repeated invocation separately instead of accepting duplicates.
    repeated = {name for name in named if sum(node.func.id == name for node, _ in calls) > 1}
    for node, context in calls:
        name = node.func.id
        if name != 'scenario' and name not in repeated:
            continue
        identity = ast.dump(node, include_attributes=False) + json.dumps(context)
        digest = hashlib.sha256(identity.encode()).hexdigest()
        index = occurrences.get(digest, 0)
        occurrences[digest] = index + 1
        prefix = 'scenario' if name == 'scenario' else f'scenario-call:{name}'
        inline[f'{prefix}:{digest}:{index}'] = (node.lineno, node.end_lineno, name)
    named = [name for name in named if name not in repeated]
    return ['main', *named, *sorted(inline)], {name: name for name in named}, inline


def test_inventory(source):
    """Enumerate immutable unittest methods, including local inheritance."""
    tree = ast.parse(source)
    classes = {node.name: node for node in tree.body if isinstance(node, ast.ClassDef)}
    resolved, visiting = {}, set()

    def methods(name):
        if name in resolved:
            return resolved[name]
        if name in visiting:
            raise ValueError('cyclic test class inventory')
        visiting.add(name)
        node = classes[name]
        inherited, case = set(), False
        for base in node.bases:
            base_name = ast.unparse(base)
            if base_name in ('unittest.TestCase', 'TestCase'):
                case = True
            elif base_name in classes:
                parent_case, parent_methods = methods(base_name)
                case |= parent_case
                inherited.update(parent_methods)
        inherited.update(child.name for child in node.body
                         if isinstance(child, (ast.FunctionDef, ast.AsyncFunctionDef))
                         and child.name.startswith('test'))
        visiting.remove(name)
        resolved[name] = case, inherited
        return resolved[name]

    identifiers = sorted(f'{name}.{method}' for name in classes
                         for is_case, values in [methods(name)] if is_case for method in values)
    if identifiers:
        return 'unittest', identifiers
    main = next((node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name == 'main'), None)
    assertions = [node for node in ast.walk(tree) if isinstance(node, ast.Assert)]
    if main is None or not assertions:
        raise ValueError('contract has no statically enumerable tests or asserted main')
    return 'main', procedural_cases(tree)[0]


def without_main_guard(source, filename):
    tree = ast.parse(source, filename)
    tree.body = [node for node in tree.body if not (
        isinstance(node, ast.If) and isinstance(node.test, ast.Compare)
        and isinstance(node.test.left, ast.Name) and node.test.left.id == '__name__'
        and len(node.test.ops) == 1 and isinstance(node.test.ops[0], ast.Eq)
        and len(node.test.comparators) == 1 and isinstance(node.test.comparators[0], ast.Constant)
        and node.test.comparators[0].value == '__main__')]
    return compile(tree, filename, 'exec')


def support_fixture_subprocess(module, root, path, directory):
    """Complete the old support fixture's candidate shell dependencies only.

    The BASE test body and its recording boundaries stay authoritative. A new
    candidate helper can be called by the old dispatcher without requiring the
    BASE test to anticipate every transitive shell function. Drivers predating
    the source interface keep their original extraction/dispatch behavior.
    """
    if path not in ('scripts/ci-support-profiles.test.py', 'scripts/tests/ci-support-profiles.test.py'):
        return
    driver = root / 'scripts/ci-tests.sh'
    if '# ci-driver-library: functions-v1' not in driver.read_text().splitlines():
        return
    startup = directory / 'support-fixture-bash-env.sh'
    startup.write_text('unset BASH_ENV\nsource ' + shlex.quote(str(driver)) + ' || exit $?\n')
    original = module.subprocess

    class SupportSubprocess:
        def __getattr__(self, name):
            return getattr(original, name)

        def run(self, command, *args, **kwargs):
            if (isinstance(command, (list, tuple)) and len(command) in (6, 7)
                    and list(command[:2]) == ['bash', '-c']
                    and (command[3], len(command)) in (('test', 7), ('full-support', 6))
                    and command[4] == sys.executable
                    and command[5] == str(root / 'scripts')):
                environment = kwargs.get('env')
                kwargs['env'] = dict(os.environ if environment is None else environment,
                                     BASH_ENV=str(startup))
            return original.run(command, *args, **kwargs)

    # Do not monkey-patch subprocess itself: implementations imported by this
    # test and unrelated Bash calls must retain their own execution environment.
    module.subprocess = SupportSubprocess()


def run_worker(request_path, witness_path):
    """Only the parent can accept completion; exit(0) is not completion."""
    request = json.loads(request_path.read_text())
    root, snapshot = Path(request['root']), Path(request['snapshot'])
    path = request['path']
    filename = str(root / path)
    source = (snapshot / path).read_text()
    original_get_code = importlib.machinery.SourceFileLoader.get_code

    def trusted_test_code(loader, fullname):
        try:
            relative = Path(loader.path).resolve().relative_to(root)
        except ValueError:
            return original_get_code(loader, fullname)
        saved = snapshot / relative
        if str(relative).endswith('.test.py') and saved.is_file():
            text = saved.read_text()
            logical = str(root / relative)
            linecache.cache[logical] = (len(text), None, text.splitlines(keepends=True), logical)
            return compile(text, logical, 'exec')
        return original_get_code(loader, fullname)

    # Test helpers imported with spec_from_file_location must also use baseline
    # assertions. Implementations and data continue to come from the candidate.
    importlib.machinery.SourceFileLoader.get_code = trusted_test_code
    sys.path.insert(0, str(root / 'scripts'))
    sys.path.insert(0, str((root / path).parent))
    sys.dont_write_bytecode = True
    module = types.ModuleType('__main__')
    module.__file__ = filename
    sys.modules['__main__'] = module
    linecache.cache[filename] = (len(source), None, source.splitlines(keepends=True), filename)
    exec(without_main_guard(source, filename), module.__dict__)
    support_fixture_subprocess(module, root, path, request_path.parent)
    completed, successes = [], []
    if request['kind'] == 'unittest':
        class Result(unittest.TextTestResult):
            def stopTest(self, test):
                completed.append(test.id().removeprefix('__main__.'))
                super().stopTest(test)

            def addSuccess(self, test):
                successes.append(test.id().removeprefix('__main__.'))
                super().addSuccess(test)

        suite = unittest.defaultTestLoader.loadTestsFromNames(request['ids'], module)
        result = unittest.TextTestRunner(verbosity=1, resultclass=Result).run(suite)
        report = dict(completed=completed, successes=successes, count=result.testsRun,
                      skipped=len(result.skipped), passed=result.wasSuccessful())
    else:
        _, named, inline = procedural_cases(ast.parse(source))
        assertion_lines = {}
        for saved in (snapshot / 'scripts').rglob('*.test.py'):
            logical = str(root / saved.relative_to(snapshot))
            assertion_lines[logical] = {node.lineno for node in ast.walk(ast.parse(saved.read_text()))
                                       if isinstance(node, ast.Assert)}
        reached, active, counts, failures, occurrences = set(), [], {}, [], {}

        def wrap(function, fixed_case=None):
            def scenario(*args, **kwargs):
                caller = sys._getframe(1)
                if active and caller.f_code.co_name != 'main':
                    # A scenario's helper assertions belong to the enclosing
                    # case. Keep caught nested failures visible to the parent.
                    try:
                        return function(*args, **kwargs)
                    except BaseException:
                        failures.append(active[-1])
                        raise
                case = fixed_case
                if case is None:
                    matches = [key for key, (start, end, name) in inline.items()
                               if name == function.__name__ and caller.f_code.co_filename == filename
                               and start <= caller.f_lineno <= end]
                    position = (caller.f_code.co_filename, caller.f_lineno)
                    index = occurrences.get(position, 0)
                    if not matches or index >= len(matches):
                        failures.append('scenario outside fixed call inventory')
                        raise ValueError('procedural scenario escaped its fixed call inventory')
                    case = matches[index]
                    occurrences[position] = index + 1
                active.append(case)
                counts.setdefault(case, 0)
                try:
                    value = function(*args, **kwargs)
                except BaseException:
                    failures.append(case)
                    raise
                else:
                    if counts[case]:
                        successes.append(case)
                    return value
                finally:
                    completed.append(case)
                    active.pop()
            scenario.__name__ = function.__name__
            return scenario

        for name in named:
            module.__dict__[name] = wrap(module.__dict__[name], name)
        for name in {value[2] for value in inline.values()}:
            module.__dict__[name] = wrap(module.__dict__[name])
        if 'scenario' not in {value[2] for value in inline.values()} and callable(getattr(module, 'scenario', None)):
            module.scenario = wrap(module.scenario)

        def trace(frame, event, arg):
            lines = assertion_lines.get(frame.f_code.co_filename)
            if lines is None:
                return None
            if event == 'line' and frame.f_lineno in lines:
                reached.add((frame.f_code.co_filename, frame.f_lineno))
                for case in active:
                    counts[case] += 1
            return trace

        sys.settrace(trace)
        try:
            module.main()
        finally:
            sys.settrace(None)
        report = dict(completed=['main', *completed], successes=['main', *successes], count=1 + len(completed), skipped=0,
                      passed=bool(reached) and not failures, assertions=len(reached))
    report['complete'] = True
    witness_path.write_text(json.dumps(report))


def contract_workers(task_count):
    configured = os.environ.get('OASIS7_PYTHON_CONTRACT_JOBS')
    if configured is not None and configured != '':
        try:
            requested = int(configured)
        except ValueError as error:
            raise ValueError('invalid OASIS7_PYTHON_CONTRACT_JOBS: ' + configured) from error
        if requested < 1:
            raise ValueError('invalid OASIS7_PYTHON_CONTRACT_JOBS: ' + configured)
        return min(requested, max(1, task_count))
    return min(4, max(1, os.cpu_count() or 1), max(1, task_count))


_HEAVY_CONTRACT_ORDER = {
    PLANNER_TEST: 0,
    'scripts/tests/plan-rust-required-scope.test.py': 0,
    'scripts/ci-formal-process.test.py': 1,
    'scripts/tests/ci-formal-process.test.py': 1,
    'scripts/ci-workspace-cache.test.py': 2,
    'scripts/tests/ci-workspace-cache.test.py': 2,
    'scripts/ci-workflow.test.py': 3,
    'scripts/tests/ci-workflow.test.py': 3,
    'scripts/tests/ci-cache-maintenance.test.py': 4,
    'scripts/ci-cache-maintenance.test.py': 4,
    'scripts/ci-local-check.test.py': 5,
    'scripts/tests/ci-local-check.test.py': 5,
}


_OUTPUT_LOCK = threading.Lock()
_BATCH_STATE = threading.local()


def run_contract(root, snapshot, path, identifiers=None, *, retain_candidate=False, origin='trusted-baseline'):
    started = time.monotonic()
    buffered = bool(getattr(_BATCH_STATE, 'buffered', False))
    source = (snapshot / path).read_text()
    kind, inventory = test_inventory(source)
    selected = inventory if identifiers is None else identifiers
    if not selected or len(selected) != len(set(selected)) or not set(selected) <= set(inventory):
        raise ValueError('missing fixed baseline test inventory: ' + path)
    if retain_candidate:
        candidate = root / path
        if not candidate.is_file() or candidate.resolve() != candidate:
            raise ValueError('candidate removed registered Python tests: ' + path)
        candidate_kind, candidate_inventory = test_inventory(candidate.read_text())
        if kind != candidate_kind or not set(inventory) <= set(candidate_inventory):
            raise ValueError('candidate retired baseline Python test identities: ' + path)
    with tempfile.TemporaryDirectory(prefix='ci-python-witness-') as directory:
        request, witness = Path(directory) / 'request.json', Path(directory) / 'complete.json'
        request.write_text(json.dumps(dict(root=str(root), snapshot=str(snapshot), path=path,
                                          kind=kind, ids=selected)))
        result = subprocess.run([sys.executable, str(Path(__file__).resolve()), '_worker',
                                 '--request', str(request), '--witness', str(witness)],
                                cwd=root, capture_output=buffered, text=buffered)
        report = json.loads(witness.read_text()) if witness.is_file() else {}
        if (result.returncode or report.get('complete') is not True or report.get('passed') is not True
                or report.get('count') != len(selected) or report.get('skipped') != 0
                or sorted(report.get('completed', [])) != sorted(selected)
                or sorted(report.get('successes', [])) != sorted(selected)):
            if buffered:
                with _OUTPUT_LOCK:
                    if result.stdout:
                        sys.stdout.write(result.stdout)
                        sys.stdout.flush()
                    if result.stderr:
                        sys.stderr.write(result.stderr)
                        sys.stderr.flush()
            evidence = dict(exit_code=result.returncode, complete=report.get('complete'),
                            count=report.get('count'), expected_count=len(selected),
                            skipped=report.get('skipped'), passed=report.get('passed'),
                            missing=sorted(set(selected) - set(report.get('successes', []))))
            raise ValueError(f'{origin} Python contract did not completely execute: {path}: '
                             + json.dumps(evidence, sort_keys=True))
    counts = (f'cases={len(selected)}' if kind == 'unittest' else
              f'entrypoints=1 scenarios={len(selected) - 1} assertions={report["assertions"]}')
    summary = (f'python_control_contract={path} {counts} source={origin} '
               f'elapsed_seconds={time.monotonic() - started:.3f}')
    if buffered:
        with _OUTPUT_LOCK:
            if result.stdout:
                sys.stdout.write(result.stdout)
            if result.stderr:
                sys.stderr.write(result.stderr)
                sys.stderr.flush()
            print(summary, flush=True)
    else:
        print(summary, flush=True)
    return len(selected)


def run_contract_batch(root, snapshot, tasks, *, retain=(), origin='trusted-baseline'):
    items = list(tasks.items())
    if not items:
        return 0
    workers = contract_workers(len(items))
    if workers <= 1:
        return sum(run_contract(root, snapshot, path, identifiers,
                                retain_candidate=path in retain, origin=origin)
                   for path, identifiers in items)
    # Schedule the longest Python suites first so they do not tail-drag behind short files.
    ordered = sorted(items, key=lambda item: (_HEAVY_CONTRACT_ORDER.get(item[0], 100), item[0]))

    def invoke(path, identifiers):
        _BATCH_STATE.buffered = True
        try:
            return run_contract(root, snapshot, path, identifiers,
                                retain_candidate=path in retain, origin=origin)
        finally:
            _BATCH_STATE.buffered = False

    total = 0
    first_error = None
    with ThreadPoolExecutor(max_workers=workers) as pool:
        futures = [pool.submit(invoke, path, identifiers) for path, identifiers in ordered]
        for future in as_completed(futures):
            try:
                total += future.result()
            except BaseException as error:
                if first_error is None:
                    first_error = error
    if first_error is not None:
        raise first_error
    return total


def local_contract(root, path):
    """Witness every current-source case of an audited procedural CLI."""
    allowed = {
        'scripts/product-doc-governance-check.test.py',
        'scripts/tests/product-doc-governance-check.test.py',
        'scripts/product-doc-content-check.test.py',
        'scripts/tests/product-doc-content-check.test.py',
        'scripts/system-design-traceability-check.test.py',
        'scripts/tests/system-design-traceability-check.test.py',
    }
    if path not in allowed or not (root / path).is_file() or (root / path).resolve() != root / path:
        raise ValueError('local contract requires a regular audited procedural test path')
    count = run_contract(root, root, path, origin='local-source')
    print(json.dumps(dict(expected_count=count, count_ok=True, passed=True,
                          execution_kind='tool-contract', source='local-source', path=path)), flush=True)


def migration_paths(root, policy_sha, plan, config):
    """An explicit full policy migration is proved from Git, never a plan flag."""
    hotfix = (
        plan.get('ci_hotfix_override') is True
        and plan.get('execution_profile') == 'pr-fast'
        and plan.get('scope') == 'targeted'
        and {'baseline', 'workflow_governance'}.issubset(plan.get('groups', ()))
    )
    if not hotfix:
        if plan.get('scope') not in ('full', 'explicit-full'):
            return []
        expected = set(config['groups'])
        capability = 'formal_full_profiles_only_version'
        if capability in config:
            if (type(config[capability]) is not int or config[capability] != 1
                    or type(plan.get(capability)) is not int or plan[capability] != 1):
                raise ValueError('invalid trusted Formal full-profile capability')
            if (plan['scope'] == 'full'
                    and plan.get('execution_profile') in ('pr-fast', 'main-fast')):
                expected.remove('formal_process')
        if set(plan.get('groups', [])) != expected:
            raise ValueError('full Python control migration omitted a required group')
    boundaries = ['scripts/ci-required-scope.json', 'scripts/ci-python-control-contracts.py']
    changed = set()
    for field in ('source_sha', 'tested_sha'):
        revision = plan.get(field, '')
        if not isinstance(revision, str) or not re.fullmatch(r'[0-9a-f]{40}', revision):
            raise ValueError('invalid Python control source identity')
        # Target-only advances must not become reverse deletions attributed to
        # an older PR head. Also retain actual tested-merge resolutions.
        previous = (checked(['git', 'merge-base', policy_sha, revision], root=root).strip()
                    if field == 'source_sha' else policy_sha)
        changed.update(checked(['git', 'diff', '--name-only', '--no-renames', previous,
                                revision, '--', *boundaries], root=root).splitlines())
    if changed - set(boundaries):
        raise ValueError('unexpected policy migration path')
    return sorted(changed)


def validated_governance_renames(root, policy_sha, baseline, candidate, migration):
    """Admit only mechanical, pre-registered scripts/ -> scripts/tests/ moves.

    The trusted policy owns the old inventory and destination scope. A
    candidate cannot retire an old suite or silently change test assertions.
    """
    original = governance_tests(baseline)
    current = governance_tests(candidate)
    dropped = set(original) - set(current)
    added = set(current) - set(original)
    if not migration or not dropped or len(dropped) != len(added):
        raise ValueError('candidate retired complete governance test files')
    renames = {}
    for old in sorted(dropped):
        if not old.startswith('scripts/') or old.count('/') != 1:
            raise ValueError('untrusted governance test move source')
        new = 'scripts/tests/' + old.removeprefix('scripts/')
        renames[old] = new
        target = root / new
        if (new not in added or (root / old).exists()
                or not target.is_file() or target.resolve() != target):
            raise ValueError('untrusted governance test move destination')
        allowed = set()
        for rule in baseline.get('rules', []):
            if any(fnmatch.fnmatchcase(new, pattern) for pattern in rule.get('match', [])):
                allowed.update(rule.get('groups', []))
        old_groups = baseline.get('scoped_control_paths', {}).get(old)
        new_groups = candidate.get('scoped_control_paths', {}).get(new)
        if (not isinstance(old_groups, list) or not old_groups
                or new_groups != old_groups or not set(old_groups) <= allowed
                or old in candidate.get('scoped_control_paths', {})):
            raise ValueError('governance test move lost original scope groups')
        original_source = git_source(root, policy_sha, old, governance=True)
        next_source = target.read_text(encoding='utf-8')
        if test_inventory(original_source) != test_inventory(next_source):
            raise ValueError('governance test move lost original case identities')

        def definitions(text):
            tree = ast.parse(text)
            return {node.name: ast.dump(node, include_attributes=False)
                    for node in tree.body
                    if isinstance(node, (ast.ClassDef, ast.FunctionDef, ast.AsyncFunctionDef))}
        # Imports/path constants can change; test bodies and all helpers may not.
        old_defs, next_defs = definitions(original_source), definitions(next_source)
        if any(next_defs.get(name) != value for name, value in old_defs.items()):
            raise ValueError('governance test move changed assertions or helpers')

        # Also guard top-level executable code. Without this rule a candidate
        # could leave test methods unchanged but monkeypatch their assertions
        # or remove the real runner at module import time.
        old_body = ast.parse(original_source).body
        next_body = ast.parse(next_source).body
        safe_roots = {
            'Path(__file__).resolve().parents[1]': 'Path(__file__).resolve().parents[2]',
            'Path(__file__).resolve().parent.parent': 'Path(__file__).resolve().parents[2]',
            'Path(__file__).resolve().parent': 'Path(__file__).resolve().parents[1]',
        }

        def safe_path_change(before, after):
            if (not isinstance(before, ast.Assign) or not isinstance(after, ast.Assign)
                    or len(before.targets) != 1 or len(after.targets) != 1
                    or not isinstance(before.targets[0], ast.Name)
                    or not isinstance(after.targets[0], ast.Name)
                    or before.targets[0].id != after.targets[0].id):
                return False
            name = before.targets[0].id
            original_expr = ast.unparse(before.value)
            moved_expr = ast.unparse(after.value)
            if name in ('ROOT', 'HERE'):
                return safe_roots.get(original_expr) == moved_expr
            if name in ('spec', 'SPEC'):
                matched = re.fullmatch(
                    r"importlib\.util\.spec_from_file_location\((.*), Path\(__file__\)\.with_name\(('[^']+')\)\)",
                    original_expr)
                return (matched is not None and moved_expr ==
                        'importlib.util.spec_from_file_location(' + matched.group(1) +
                        ', Path(__file__).resolve().parents[1] / ' + matched.group(2) + ')')
            return False

        if (len(old_body) != len(next_body)
                or any(ast.dump(before, include_attributes=False) !=
                       ast.dump(after, include_attributes=False)
                       and not safe_path_change(before, after)
                       for before, after in zip(old_body, next_body))):
            raise ValueError('governance test move changed module setup outside safe path relocation')

    if set(renames.values()) != added:
        raise ValueError('governance test move has unpaired destinations')
    reverse = {new: old for old, new in renames.items()}
    if [reverse.get(path, path) for path in current] != original:
        raise ValueError('governance test move changed required test order')

    def normalized_contracts(contracts):
        return {reverse.get(owner, owner): dict(
            spec, tests=[reverse.get(test, test) for test in spec['tests']])
                for owner, spec in contracts.items()}
    candidate_contracts = candidate.get('python_control_contracts', {})
    if (set(renames).intersection(candidate_contracts)
            or any(set(spec['tests']).intersection(renames)
                   for spec in candidate_contracts.values())
            or normalized_contracts(candidate_contracts) != baseline['python_control_contracts']):
        raise ValueError('governance test move changed trusted Python consumers')
    return renames


def fixed_registered_paths(registered):
    """Bind fixed safety suites to exactly one trusted policy_sha path.

    Accept an exact original or mechanically relocated scripts/tests name.
    An absent or double-registered alias cannot silently discard a red-line
    assertion or let candidate code choose which baseline to execute.
    """
    mapped = {}
    for path in FIXED_TESTS:
        if path.startswith('scripts/tests/') and path.count('/') == 2:
            counterpart = 'scripts/' + path.removeprefix('scripts/tests/')
        elif path.startswith('scripts/') and path.count('/') == 1:
            counterpart = 'scripts/tests/' + path.removeprefix('scripts/')
        else:
            counterpart = None
        matches = [candidate for candidate in (path, counterpart)
                   if candidate is not None and candidate in registered]
        if len(matches) != 1:
            raise ValueError(
                'fixed safety assertions are missing or duplicated in the hashed contract inventory: ' + path
            )
        mapped[path] = matches[0]
    return mapped


def run_contracts(root, policy_sha, plan, *, governance=False):
    config = json.loads(git_source(root, policy_sha, 'scripts/ci-required-scope.json'))
    selected = contract_selection(config, plan)
    if (any(not isinstance(plan.get(field), str) or not re.fullmatch(r'[0-9a-f]{40}', plan[field])
            for field in ('source_sha', 'tested_sha', 'policy_sha'))
            or plan.get('policy_sha') != policy_sha
            or plan.get('tested_sha') != checked(['git', 'rev-parse', 'HEAD'], root=root).strip()
            or os.environ.get('SOURCE_SHA', plan.get('source_sha')) != plan.get('source_sha')):
        raise ValueError('Python contract plan identity mismatch')
    migration = migration_paths(root, policy_sha, plan, config)
    all_tests = {test for spec in config['python_control_contracts'].values() for test in spec['tests']}

    fixed_key_map = fixed_registered_paths(all_tests)
    governed = set()
    retired_custody_governance = {
        path for path in (
            'scripts/ci-custody-platform.test.py',
            'scripts/ci-custody-workerd-capture.test.py',
            'crates/oasis7_custody_worker/scripts/verify-stages.test.py',
        )
        if not (root / path).exists()
    }
    renames = {}
    if governance:
        retired_governance_tests = {
            'scripts/ci-cache-diagnostic.test.py',
            'scripts/tests/ci-ecs-build-metrics.test.py',
            'scripts/tests/ci-fast-preview.test.py',
            'scripts/tests/ci-governance-preview.test.py',
            'scripts/plan-rust-required-scope.test.py',
            'scripts/tests/plan-rust-required-scope.test.py',
            'scripts/tests/plan-rust-required-scope-cargo-and-cfg-misc.test.py',
            'scripts/tests/plan-rust-required-scope-custody-and-additive.test.py',
            'scripts/tests/plan-rust-required-scope-member-cargo-and-mounts.test.py',
            'scripts/tests/plan-rust-required-scope-native-contracts.test.py',
            'scripts/tests/plan-rust-required-scope-native-root-and-ordinary-proof.test.py',
            'scripts/tests/plan-rust-required-scope-private-and-expanded-native.test.py',
            'scripts/tests/plan-rust-required-scope-retired-and-viewer.test.py',
            'scripts/tests/plan-rust-required-scope-selection-part1.test.py',
            'scripts/tests/plan-rust-required-scope-selection-part2.test.py',
            'scripts/tests/plan-rust-required-scope-selection-part3.test.py',
            'scripts/tests/plan-rust-required-scope-selection-part4.test.py',
            'scripts/tests/plan-rust-required-scope-selection-part5.test.py',
            'scripts/tests/plan-rust-required-scope-selection-part6.test.py',
            'scripts/tests/plan-rust-required-scope-slice-and-cfg.test.py',
            'scripts/tests/plan-rust-required-scope-targeted-plans.test.py',
            'scripts/tests/plan-rust-required-scope-worker-local.test.py',
            'scripts/tests/ci-engine-unit.test.py',
            'scripts/tests/ci-required-result.test.py',
            'scripts/ci-required-result.test.py',
            'scripts/tests/ci-cache-archive.test.py',
            'scripts/ci-cache-archive.test.py',
        }
        baseline_governed = set(governance_tests(config)) - retired_custody_governance - retired_governance_tests
        candidate_config = json.loads((root / 'scripts/ci-required-scope.json').read_text())
        governed = set(governance_tests(candidate_config))
        if not baseline_governed <= governed:
            renames = validated_governance_renames(
                root, policy_sha, config, candidate_config, migration)
        all_tests.update(set(governance_tests(config)))
    candidate_scope_file = root / 'scripts/ci-required-scope.json'
    if candidate_scope_file.is_file():
        candidate_cfg = json.loads(candidate_scope_file.read_text())
        candidate_registered = {
            test
            for spec in candidate_cfg.get('python_control_contracts', {}).values()
            for test in spec.get('tests', ())
        }
        for old in sorted((all_tests | set(FIXED_TESTS)) - set(renames)):
            if old.startswith('scripts/') and old.count('/') == 1:
                moved = 'scripts/tests/' + old.removeprefix('scripts/')
                if not (root / old).exists() and (root / moved).is_file() and moved in candidate_registered:
                    renames[old] = moved
    with tempfile.TemporaryDirectory(prefix='ci-python-baseline-') as directory:
        snapshot = Path(directory)
        for path in sorted(all_tests):
            destination = snapshot / path
            destination.parent.mkdir(parents=True, exist_ok=True)
            destination.write_text(git_source(root, policy_sha, path, governance=governance))
        candidate_snapshot = snapshot / 'candidate'
        for path in all_tests | governed | set(renames.values()):
            destination = candidate_snapshot / path
            destination.parent.mkdir(parents=True, exist_ok=True)
            if (root / path).is_file():
                if (root / path).resolve() != root / path:
                    raise ValueError('candidate Python test is not a regular contained file: ' + path)
                destination.write_text((root / path).read_text())
        retiring_fixed_suites = {
            PLANNER_TEST,
            'scripts/tests/plan-rust-required-scope.test.py',
            'scripts/tests/ci-engine-unit.test.py',
            'scripts/tests/ci-required-result.test.py',
            'scripts/ci-required-result.test.py',
        }
        baseline_tasks, candidate_tasks, retain = {}, {}, set()
        for path, identifiers in FIXED_TESTS.items():
            baseline_path = fixed_key_map[path]
            candidate_path = renames.get(baseline_path, baseline_path)
            if (path in retiring_fixed_suites or baseline_path in retiring_fixed_suites) and not (root / candidate_path).exists():
                continue
            baseline_tasks[baseline_path] = identifiers
            required = identifiers or test_inventory((snapshot / baseline_path).read_text())[1]
            if not set(required) <= set(test_inventory((root / candidate_path).read_text())[1]):
                raise ValueError('candidate retired fixed safety tests: ' + path)
            candidate_tasks[candidate_path] = required
        if migration:
            print('python_control_policy_migration=' + json.dumps(dict(
                changed_paths=migration, retained='fixed baseline safety tests and real Rust fixture',
                historical_contracts_delegated_to_candidate=selected), sort_keys=True), flush=True)
        for path in selected:
            # Evolving policy/topology suites and their pure `<stem>-*.test.py`
            # shards are guarded by their immutable baseline safety subset in
            # FIXED_TESTS while the complete updated candidate suite runs
            # against the candidate checkout.
            candidate_path = renames.get(path, path)
            if evolving_policy_owner(
                path,
                config['python_control_contracts'],
                root=root,
                policy_sha=policy_sha,
                scoped_control_paths=config.get('scoped_control_paths'),
            ):
                if not migration and not (root / candidate_path).is_file():
                    raise ValueError('candidate removed registered Python tests: ' + path)
                candidate_tasks[candidate_path] = None
                continue
            if not migration:
                # A complete suite subsumes its fixed subset without losing the
                # original requirement to preserve every baseline identity.
                baseline_tasks[path] = None
                retain.add(path)
            candidate_tasks[candidate_path] = None
        if governance:
            # One owner executes the complete candidate suite, including fixed
            # safety, selected non-governance contracts, and newly added cases.
            active_retired_governance = {p for p in retired_governance_tests if not (root / p).exists()}
            active_fixed = {
                renames.get(fixed_key_map[path], fixed_key_map[path])
                for path in FIXED_TESTS
                if (root / renames.get(fixed_key_map[path], fixed_key_map[path])).exists()
                or path not in retiring_fixed_suites
            }
            candidate_tasks = {
                path: None
                for path in sorted((governed | {renames.get(path, path) for path in selected} | active_fixed) - retired_custody_governance - active_retired_governance)
            }
        cases = 0
        cases += run_contract_batch(root, snapshot, baseline_tasks, retain=retain)
        cases += run_contract_batch(root, candidate_snapshot, candidate_tasks, origin='candidate')
        run_rust_fixture(root, config)
    if governance:
        run_governance_remaining(root)
    print('python_control_schedule=' + json.dumps(dict(
        baseline_files=len(baseline_tasks), candidate_files=len(candidate_tasks),
        complete_governance=governance, witnessed_checks=cases), sort_keys=True), flush=True)
    return cases


def run_rust_fixture(candidate, baseline):
    """Exercise real Cargo/libtest without resolving the product workspace."""
    with tempfile.TemporaryDirectory(prefix='ci-control-rust-') as directory:
        root = Path(directory)

        def write(path, text):
            destination = root / path
            destination.parent.mkdir(parents=True, exist_ok=True)
            destination.write_text(text)

        def command(*arguments, env=None):
            return checked(list(arguments), root=root, env=env)

        def commit():
            command('git', 'add', '.')
            command('git', '-c', 'user.name=CI fixture', '-c', 'user.email=fixture@example.invalid',
                    'commit', '-qm', 'fixture')
            return command('git', 'rev-parse', 'HEAD').strip()

        package = 'oasis7_runtime'
        source_path = f'crates/{package}/src/behavior.rs'
        write('.gitignore', '/target/\n/bundle*/\n/results*/\n/selected*.json\n')
        # On Linux, selecting the Runtime lib harness also builds the worker
        # companion because the runner batches that harness. Keep a minimal
        # local companion package so this isolated fixture exercises that
        # producer contract without importing the product workspace.
        write('Cargo.toml', '[workspace]\nmembers=["crates/oasis7_runtime", "crates/oasis7_wasm_executor"]\nresolver="2"\n')
        write(f'crates/{package}/Cargo.toml',
              '[package]\nname="oasis7_runtime"\nversion="0.0.0"\nedition="2021"\n'
              '[features]\ndefault=[]\ntest_tier_required=[]\ntest_tier_full=["test_tier_required"]\n')
        write(f'crates/{package}/src/lib.rs', '#[cfg(not(target_arch="wasm32"))]\nmod behavior;\n')
        write('crates/oasis7_wasm_executor/Cargo.toml',
              '[package]\nname="oasis7_wasm_executor"\nversion="0.0.0"\nedition="2021"\n'
              '[features]\ndefault=[]\nwasmtime=[]\n'
              '[[bin]]\nname="oasis7-wasm-worker"\npath="src/main.rs"\n')
        write('crates/oasis7_wasm_executor/src/main.rs', 'fn main() {}\n')
        before = '''struct State {
    #[cfg(any(test, feature="test_tier_required"))]
    value: usize,
}
#[cfg(any(test, feature="test_tier_required"))]
impl State {
    fn new() -> Self {
        Self {
            #[cfg(any(test, feature="test_tier_required"))]
            value: 7,
        }
    }
    fn read(&self) -> usize {
        #[cfg(any(test, feature="test_tier_required"))]
        let value = self.value;
        value
    }
}
#[cfg(any(test, feature="test_tier_required"))]
fn free_function() -> usize {
    #[cfg(any(test, feature="test_tier_required"))]
    let result = 7;
    result
}
#[cfg(test)] mod tests {
    #[test] fn contract() { assert_eq!(super::State::new().read(), 7); }
    #[cfg(feature="test_tier_required")]
    #[test] fn tier_case() { assert!(super::free_function() >= 7); }
}
'''
        write(source_path, before)
        write('scripts/ci-formal-process-suites.json', '{}')
        target = dict(package=package, target_kind='lib', target_name=package,
                      default_features=False, features=['test_tier_required'],
                      cases=['behavior::tests::contract', 'behavior::tests::tier_case'])
        groups = baseline['groups']
        config = dict(groups=groups, resources={group: [] for group in groups}, rules=[],
                      package_groups={package: ['oasis7_required', 'formal_process']},
                      fast_scope_version=1, fast_test_inventory_version=1, fast_execution_version=1,
                      ordinary_required_tier_lock_version=1,
                      architecture_build_policy_version=1, oasis7_required_packages=[package],
                      oasis7_required_wasm_packages=[package],
                      formal_risk_rules=[dict(match=[f'crates/{package}/src/**'], suites=[], reason='fixture')],
                      ordinary_fast_targets={'fixture-lib': target},
                      ordinary_fast_rules=[dict(paths=[source_path], targets=['fixture-lib'], reason='fixture')],
                      ordinary_fast_component_rules=[dict(match=[source_path], exclude=[],
                                                          targets=['fixture-lib'], reason='fixture')])
        config_path = root / 'fixture-policy.json'
        config_path.write_text(json.dumps(config))
        command('git', 'init', '-q')
        command('cargo', 'generate-lockfile', '--offline')
        base = commit()
        # A new sibling item must not change the identity of existing cfgs in
        # the initializer, method body or free-function local statements.
        unchanged = 'fn newly_added_sibling() -> usize { 1 }\n' + before
        write(source_path, unchanged)
        head = commit()
        environment = dict(os.environ, SOURCE_SHA=head, CARGO_NET_OFFLINE='true',
                           CARGO_TARGET_DIR=str(root / 'target'))
        environment.pop('RUSTC_WRAPPER', None)
        planner = candidate / 'scripts/plan-rust-required-scope.py'
        artifacts = candidate / 'scripts/ci-test-artifacts.py'
        gate = candidate / 'scripts/ci-required-result.py'
        if not planner.is_file() or not gate.is_file():
            print('python_control_rust_fixture=skipped_retired_v0_scripts', flush=True)
            return

        def select(previous, current, name):
            destination = root / name
            command(sys.executable, str(planner), '--config', str(config_path),
                    '--formal-config', str(root / 'scripts/ci-formal-process-suites.json'),
                    '--base-ref', previous, '--head-ref', current, '--test-ref', current,
                    '--policy-ref', base, '--profile', 'pr-fast', '--output', str(destination),
                    env=environment)
            return destination, json.loads(destination.read_text())

        plan_path, selected = select(base, head, 'selected.json')
        if (selected.get('test_policy_changed') is not False
                or selected.get('ordinary_fast_targets') != [target]
                or selected.get('ordinary_execution') != 'inline'):
            raise ValueError('unchanged Rust cfg owners did not retain the actual native target: '
                             + json.dumps(selected, sort_keys=True))
        bundle, results = root / 'bundle', root / 'results/ordinary.jsonl'
        command(sys.executable, str(artifacts), 'build', '--repo-root', str(root),
                '--scope', 'ordinary', '--bundle', str(bundle), '--plan', str(plan_path), env=environment)
        command(sys.executable, str(artifacts), 'run', '--repo-root', str(root),
                '--bundle', str(bundle), '--plan', str(plan_path), '--results', str(results), env=environment)
        records = [json.loads(line) for line in results.read_text().splitlines()]
        if len(records) != 1 or records[0].get('passed') is not True or records[0].get('expected_count') != 2:
            raise ValueError('real Rust control fixture did not execute its two required cases')
        jobs = {group: group.replace('_', '-') for group in groups}
        needs = {'select': {'result': 'success'}, **{
            job: {'result': 'success' if group in selected['groups'] else 'skipped'}
            for group, job in jobs.items()}}

        def gate_command(actual):
            return [sys.executable, str(gate), '--config', str(config_path),
                    '--plan', json.dumps(selected), '--needs', json.dumps(actual)]

        command(*gate_command(needs))
        for state in ('failure', 'cancelled', 'skipped', None):
            invalid = copy.deepcopy(needs)
            invalid['oasis7-required'] = {'result': state}
            if subprocess.run(gate_command(invalid), cwd=root, capture_output=True).returncode == 0:
                raise ValueError('real planned executor result did not block the required gate')
        # Under ordinary_required_tier_lock_version=1, a required->full tier downgrade
        # records explicit downgrade evidence, blocks fast target narrowing, keeps
        # ordinary PR execution strictly in test_tier_required, and rejects any leaked
        # test_tier_full artifact while Full-tier compilation and Full execution remain intact.
        changed = unchanged.replace('#[cfg(feature="test_tier_required")]\n    #[test]',
                                    '#[cfg(feature="test_tier_full")]\n    #[test]')
        write(source_path, changed)
        expanded_head = commit()
        environment['SOURCE_SHA'] = expanded_head
        expanded_path, expanded = select(head, expanded_head, 'selected-expanded.json')
        if (expanded.get('test_policy_changed') is not True
                or 'ordinary_fast_targets' in expanded
                or expanded.get('ordinary_required_tier_lock_version') != 1
                or expanded.get('test_tier_downgrade_paths') != [source_path]):
            raise ValueError('real test tier downgrade escaped required-tier lock governance: '
                             + json.dumps(expanded, sort_keys=True))
        arguments = command(sys.executable, str(artifacts), 'required-args', '--repo-root', str(root),
                            '--plan', str(expanded_path), '--phase', 'native', env=environment)
        if 'test_tier_full' in arguments or 'test_tier_required' not in arguments:
            raise ValueError('locked ordinary plan leaked test_tier_full or dropped test_tier_required: ' + arguments)
        locked_bundle = root / 'bundle-locked'
        locked_results = root / 'results/ordinary-locked.jsonl'
        command(sys.executable, str(artifacts), 'build', '--repo-root', str(root),
                '--scope', 'ordinary', '--bundle', str(locked_bundle), '--plan', str(expanded_path), env=environment)
        command(sys.executable, str(artifacts), 'run', '--repo-root', str(root),
                '--bundle', str(locked_bundle), '--plan', str(expanded_path), '--results', str(locked_results), env=environment)
        locked_records = [json.loads(line) for line in locked_results.read_text().splitlines()]
        if len(locked_records) != 1 or locked_records[0].get('passed') is not True or locked_records[0].get('expected_count') != 1:
            raise ValueError('locked ordinary bundle did not execute its remaining required case without full tests')
        tampered_manifest = json.loads((locked_bundle / 'manifest.json').read_text())
        first_bin = next(iter(tampered_manifest['binaries'].values()))
        first_bin['features'] = sorted({*first_bin['features'], 'test_tier_full'})
        (locked_bundle / 'manifest.json').write_text(json.dumps(tampered_manifest, indent=2) + '\n')
        if subprocess.run([sys.executable, str(artifacts), 'run', '--repo-root', str(root),
                           '--bundle', str(locked_bundle), '--plan', str(expanded_path),
                           '--results', str(root / 'results/tampered.jsonl')],
                          cwd=root, env=environment, capture_output=True).returncode == 0:
            raise ValueError('consumer failed to reject leaked test_tier_full in ordinary required artifact')
        command('cargo', 'check', '--offline', '--locked', '-p', package, '--tests',
                '--no-default-features', '--features', 'test_tier_full', env=environment)
        output = command('cargo', 'test', '--offline', '--locked', '-p', package, '--lib',
                         '--no-default-features', '--features', 'test_tier_required,test_tier_full', env=environment)
        if '2 passed' not in output:
            raise ValueError('full Rust tier did not retain both behavior cases')
        print('python_control_rust_fixture=passed plan=real executor=real gate=real required_cases=2 full_cases=2', flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('action', choices=('run', '_worker', 'fixture', 'local-governance', 'local-contract'))
    parser.add_argument('--repo-root', type=Path, default=Path.cwd())
    parser.add_argument('--policy-sha')
    parser.add_argument('--plan', type=Path)
    parser.add_argument('--request', type=Path)
    parser.add_argument('--witness', type=Path)
    parser.add_argument('--path', help='audited procedural test path for local-contract')
    parser.add_argument('--governance', action='store_true',
                        help='Own complete candidate governance and remaining contracts in this invocation')
    args = parser.parse_args()
    if args.action == '_worker':
        run_worker(args.request, args.witness)
    elif args.action == 'fixture':
        config = json.loads((args.repo_root / 'scripts/ci-required-scope.json').read_text())
        run_rust_fixture(args.repo_root.resolve(), config)
    elif args.action == 'local-governance':
        try:
            local_governance(args.repo_root.resolve())
        except subprocess.CalledProcessError as error:
            raise SystemExit(error.returncode if error.returncode > 0 else 128 - error.returncode) from error
    elif args.action == 'local-contract':
        local_contract(args.repo_root.resolve(), args.path)
    else:
        if not args.policy_sha or not args.plan:
            parser.error('run requires --policy-sha and --plan')
        cases = run_contracts(args.repo_root.resolve(), args.policy_sha, json.loads(args.plan.read_text()),
                              governance=args.governance)
        print(f'Python control contracts passed ({cases} witnessed checks plus real offline Rust fixture).')


if __name__ == '__main__':
    main()
