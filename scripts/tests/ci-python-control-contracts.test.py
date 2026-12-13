#!/usr/bin/env python3
"""Trusted assertion loading, completion evidence and real offline CI fixtures."""
import ast
import copy
import importlib.util
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch


HERE = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('controls', HERE / 'ci-python-control-contracts.py')
controls = importlib.util.module_from_spec(spec)
spec.loader.exec_module(controls)


# Independent minimum assertions carried by the immutable baseline test source.
# New invariants may be added; a candidate cannot remove these and its own checks.
REQUIRED_FIXED_TESTS = json.loads(r'''
{
  "scripts/ci-bin-ownership.test.py": [
    "Ownership.test_core_is_library_and_original_executable_names_survive_once",
    "Ownership.test_newapi_service_has_no_transitive_world_dependency",
    "Ownership.test_light_tool_and_provider_normal_build_dependency_boundaries",
    "Ownership.test_signer_protocol_and_client_storage_are_independent_foundations",
    "Ownership.test_client_proof_library_has_no_normal_world_or_node_dependency",
    "Ownership.test_shared_launch_configuration_and_artifact_adapter_do_not_depend_on_world",
    "Ownership.test_no_cross_package_source_borrowing_from_binary_directories"
  ],
  "scripts/ci-cache-maintenance.test.py": [
    "RetentionTests.test_dry_run_never_deletes",
    "RetentionTests.test_invalid_api_fields_cannot_produce_a_deletion_plan",
    "RetentionTests.test_later_inventory_failure_or_missing_current_causes_zero_deletes",
    "RetentionTests.test_other_refs_unknown_keys_and_other_families_are_never_deleted",
    "TrustTests.test_pr_tag_local_and_wrong_sha_are_rejected_before_any_api_call",
    "TrustTests.test_real_run_identity_is_required_and_old_run_timestamp_is_used"
  ],
  "scripts/ci-cache-policy.test.py": [
    "AdmissionTests.test_every_repository_ref_and_cache_family_counts_before_upload",
    "AdmissionTests.test_exact_immutable_key_and_unknown_quota_are_never_saved",
    "AdmissionTests.test_invalid_rotation_reserve_fails_closed_and_zero_preserves_default_admission",
    "CapacityEvidenceTests.test_incomplete_or_invalid_inventory_cannot_fall_back_or_use_quota",
    "OrdinaryUploadBudgetTests.test_existing_key_remains_immutable"
  ],
  "scripts/tests/ci-contract-jobs.test.py": [
    "TestContractJobs.test_rejects_duplicate_jobs_outside_managed_block",
    "TestContractJobs.test_rejects_markers_outside_jobs",
    "TestContractJobs.test_rejects_missing_begin_marker",
    "TestContractJobs.test_rejects_missing_end_marker",
    "TestContractJobs.test_rejects_symlink_parent_directory",
    "TestContractJobs.test_rejects_symlink_workflow",
    "TestContractJobs.test_rejects_unknown_or_missing_group_in_scope_config"
  ],
  "scripts/tests/ci-engine-unit.test.py": [
    "AuthorityLauncherTests.test_launcher_isolates_cwd_allows_sibling_and_rejects_symlink",
    "CapabilitySchemaTests.test_rejects_order_physical_and_orphan_violations",
    "RustSourceGraphTests.test_uncertain_paths_and_cfg_three_valued"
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
    "DriverCoverage.test_inline_driver_builds_once_runs_manifest_and_propagates_each_failure"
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
    "Qualification.test_source_policy_attempt_and_repository_are_bound"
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
    "SupportContracts.test_support_failure_unknown_zero_and_skipped_cases_stop_later_profiles"
  ],
  "scripts/tests/ci-portable-cache-container-contract.test.py": [
    "PortableContainerContract.test_image_mount_uid_role_and_scope_mutations_fail_closed",
    "PortableContainerContract.test_original_prepare_admission_and_exact_key_negatives_are_preserved",
    "PortableContainerContract.test_preflight_and_mold_cannot_move_after_tool_io"
  ],
  "scripts/ci-python-control-contracts.test.py": [
    "TrustedContracts.test_baseline_code_loads_candidate_with_correct_main_and_inherited_inventory",
    "TrustedContracts.test_removing_candidate_tests_cannot_hide_a_broken_implementation",
    "TrustedContracts.test_import_exit_zero_and_os_exit_zero_have_no_completion_witness",
    "TrustedContracts.test_selected_test_failure_skip_and_empty_inventory_fail_closed",
    "TrustedContracts.test_candidate_cannot_retire_one_case_while_other_cases_still_exist",
    "TrustedContracts.test_procedural_main_cannot_drop_one_scenario_or_its_assertions",
    "TrustedContracts.test_procedural_scenario_failure_caught_by_main_is_still_failure",
    "TrustedContracts.test_inline_procedural_scenarios_have_stable_required_identities",
    "TrustedContracts.test_baseline_test_helpers_cannot_be_replaced_by_candidate_noops",
    "TrustedContracts.test_support_shell_uses_candidate_transitive_helpers_and_keeps_baseline_assertions",
    "TrustedContracts.test_support_shell_injection_is_limited_to_its_independent_fixture",
    "TrustedContracts.test_legacy_support_driver_keeps_the_original_fixture_path",
    "TrustedContracts.test_fixed_safety_inventory_exists_in_current_repository",
    "SelectionAndMigration.test_registered_test_path_alone_selects_the_complete_baseline_contract",
    "SelectionAndMigration.test_target_only_policy_advance_does_not_authorize_source_migration",
    "SelectionAndMigration.test_full_dispatch_executes_fixed_and_selected_baseline_contracts"
  ],
  "scripts/ci-release-web-image.test.py": [
    "SourceCompatibility.test_each_tool_change_and_missing_source_reject",
    "SourceCompatibility.test_matching_symlinks_or_missing_material_do_not_admit"
  ],
  "scripts/tests/ci-required-result.test.py": [
    "Results.test_command_center_failure_cannot_pass_gate",
    "Results.test_expected_success",
    "Results.test_selected_failure_cancelled_missing_skipped_unknown",
    "Results.test_selected_workspace_support_failure_or_missing_result_fails_gate",
    "Results.test_select_failure_or_skip",
    "Results.test_unselected_failure_is_not_hidden",
    "Results.test_added_workflow_dependency_must_explicitly_succeed",
    "Results.test_invalid_groups_fail_closed",
    "Results.test_extra_legacy_plan_fields_do_not_change_results",
    "Results.test_full_main_and_exact_manual_candidate",
    "Results.test_full_rejects_every_missing_or_unsuccessful_required_job",
    "Results.test_full_cannot_hide_platform_by_omitting_inventory",
    "Results.test_full_checks_exact_identity_profile_and_inventory_version",
    "Results.test_full_candidate_requires_read_only_full_lane_not_main_success"
  ],
  "scripts/ci-rust-cache-admission.test.py": [
    "AdmissionTests.test_archive_growth_during_inventory_cannot_reuse_admission",
    "AdmissionTests.test_candidate_stale_workflow_wrong_job_and_wrong_family_cannot_upload",
    "AdmissionTests.test_known_create_shape_and_private_archive_directory_are_required",
    "AdmissionTests.test_missing_inventory_invalid_budget_and_bad_archive_fail_closed",
    "AdmissionTests.test_real_tar_failure_never_authorizes_upload",
    "AdmissionTests.test_unknown_family_is_not_echoed_at_any_denied_checkpoint"
  ],
  "scripts/tests/ci-storage-acceptance.test.py": [
    "Contracts.test_summary_rejects_missing_duplicate_mixed_identity_and_failed_jobs",
    "Contracts.test_summary_rejects_partial_nonzero_timeout_cancelled_or_unclean",
    "FixtureContracts.test_results_outside_fixture_and_temporary_symlink_rejected",
    "FixtureContracts.test_wrong_runner_identity_rejected_before_filesystem_operations"
  ],
  "scripts/tests/ci-support-profiles.test.py": [
    "Profiles.test_failure_is_not_completed",
    "Profiles.test_game_client_ci_cannot_silently_skip_missing_isolation",
    "Profiles.test_game_client_hosted_cross_uid_failure_prevents_completion",
    "Profiles.test_invalid_lists_fail_before_execution",
    "Profiles.test_old_trusted_plan_cannot_narrow_support",
    "Profiles.test_plan_omissions_and_unknown_versions_rejected",
    "ViewerChecks.test_viewer_failed_build_does_not_smoke_stale_dist",
    "ViewerChecks.test_viewer_zero_exit_with_detached_child_cannot_reach_security_smoke"
  ],
  "scripts/ci-workflow.test.py": [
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
    "Workflow.test_trusted_writer_only_runs_on_protected_main"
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
    "BoundedWorkspace.test_pack_retries_are_bounded_and_do_not_publish_an_oversized_archive"
  ],
  "scripts/plan-rust-required-scope.test.py": [
    "Selection.test_unknown_inputs_block_even_with_full_control_or_extra_groups",
    "Selection.test_unknown_deleted_and_renamed_endpoints_block",
    "Selection.test_wrong_merge_source_and_unrelated_base_fail_closed",
    "Selection.test_merge_resolution_lock_change_still_full",
    "Selection.test_source_lock_change_still_full_on_advanced_target",
    "Selection.test_component_unavailable_feature_keeps_expanded_execution",
    "Selection.test_fast_test_tier_downgrade_requires_full_feature_execution",
    "Selection.test_fast_unmapped_ignore_is_rejected_instead_of_silently_skipped",
    "Selection.test_fast_item_macros_keep_full_coverage_for_every_delimiter",
    "Selection.test_fast_cross_module_same_function_name_cannot_hide_test_tier_move",
    "Selection.test_component_native_host_build_dependencies_keep_generated_portable_consumers",
    "Selection.test_component_native_proc_macro_dependencies_keep_generated_portable_consumers",
    "Selection.test_component_portable_and_alternate_library_mounts_keep_wasm_and_launcher",
    "Selection.test_component_unparsed_explicit_cargo_root_cannot_prove_portable_exclusion",
    "Selection.test_fast_cross_package_path_and_include_cannot_authorize_shared_tests",
    "Selection.test_bounded_inventory_old_policy_cannot_self_enrol_from_candidate",
    "Selection.test_fast_capability_must_come_from_trusted_config",
    "Selection.test_full_profile_expands_inventory_without_diff_and_binds_fixed_identity",
    "EnclosingFunctionCfgOwners.test_added_module_does_not_change_existing_initializer_cfg_policy",
    "EnclosingFunctionCfgOwners.test_initializer_expression_or_gate_changes_keep_expanded_coverage",
    "EnclosingFunctionCfgOwners.test_function_impl_and_module_moves_do_not_cancel_cfg_changes",
    "EnclosingFunctionCfgOwners.test_macro_and_unknown_parent_contexts_keep_conservative_handling"
  ]
}
''')

class TrustedContracts(unittest.TestCase):

    def test_fixed_suite_requires_single_trusted_registered_alias(self):
        original = 'scripts/ci-full-result.test.py'
        moved = 'scripts/tests/ci-full-result.test.py'
        for fixed_path in (original, moved):
            other_path = moved if fixed_path == original else original
            with self.subTest(fixed_path=fixed_path), patch.object(
                controls, 'FIXED_TESTS', {fixed_path: ['Proof.test_required']}
            ):
                self.assertEqual(
                    controls.fixed_registered_paths({fixed_path}),
                    {fixed_path: fixed_path},
                )
                self.assertEqual(
                    controls.fixed_registered_paths({other_path}),
                    {fixed_path: other_path},
                )
                for invalid in (set(), {original, moved}, {'scripts/tests/unrelated.test.py'}):
                    with self.subTest(invalid=invalid), self.assertRaisesRegex(
                        ValueError, 'fixed safety assertions are missing or duplicated'
                    ):
                        controls.fixed_registered_paths(invalid)

    def test_governance_move_requires_exact_registered_path_and_unchanged_test_bodies(self):
        old = 'scripts/example.test.py'
        new = 'scripts/tests/example.test.py'
        code = ('import unittest\n'
                'class Example(unittest.TestCase):\n'
                '    def test_actual_assertion(self):\n'
                '        self.assertTrue(True)\n')
        baseline = {
            'workflow_governance_python_tests': [old],
            'scoped_control_paths': {old: ['workflow_governance']},
            'python_control_contracts': {
                old: {'group': 'workflow_governance', 'tests': [old]}},
            'rules': [{'match': ['scripts/tests/example*.test.py'],
                       'groups': ['workflow_governance'], 'reason': 'registered'}],
        }
        candidate = copy.deepcopy(baseline)
        candidate['workflow_governance_python_tests'] = [new]
        candidate['scoped_control_paths'] = {new: ['workflow_governance']}
        candidate['python_control_contracts'] = {
            new: {'group': 'workflow_governance', 'tests': [new]}}
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            path = root / new
            path.parent.mkdir(parents=True)
            path.write_text(code)
            with patch.object(controls, 'git_source', return_value=code):
                self.assertEqual(
                    controls.validated_governance_renames(
                        root, 'a' * 40, baseline, candidate, ['scripts/ci-required-scope.json']),
                    {old: new})
                with self.assertRaisesRegex(ValueError, 'retired complete'):
                    controls.validated_governance_renames(root, 'a' * 40, baseline, candidate, [])
                unregistered = copy.deepcopy(baseline)
                unregistered['rules'] = []
                with self.assertRaisesRegex(ValueError, 'original scope groups'):
                    controls.validated_governance_renames(
                        root, 'a' * 40, unregistered, candidate, ['scripts/ci-required-scope.json'])
                changed = copy.deepcopy(candidate)
                changed['scoped_control_paths'] = {new: ['packaging_contracts']}
                with self.assertRaisesRegex(ValueError, 'original scope groups'):
                    controls.validated_governance_renames(
                        root, 'a' * 40, baseline, changed, ['scripts/ci-required-scope.json'])
                changed = copy.deepcopy(candidate)
                changed['python_control_contracts'][new]['tests'] = [old]
                with self.assertRaisesRegex(ValueError, 'trusted Python consumers'):
                    controls.validated_governance_renames(
                        root, 'a' * 40, baseline, changed, ['scripts/ci-required-scope.json'])
                changed = copy.deepcopy(candidate)
                changed['workflow_governance_python_tests'] = ['scripts/tests/wrong.test.py']
                with self.assertRaisesRegex(ValueError, 'move destination'):
                    controls.validated_governance_renames(
                        root, 'a' * 40, baseline, changed, ['scripts/ci-required-scope.json'])
                path.write_text(code.replace('self.assertTrue(True)', 'self.assertTrue(False)'))
                with self.assertRaisesRegex(ValueError, 'changed assertions'):
                    controls.validated_governance_renames(
                        root, 'a' * 40, baseline, candidate, ['scripts/ci-required-scope.json'])
                path.write_text(code + 'unittest.TestCase.assertTrue = lambda *args: None\n')
                with self.assertRaisesRegex(ValueError, 'changed module setup'):
                    controls.validated_governance_renames(
                        root, 'a' * 40, baseline, candidate, ['scripts/ci-required-scope.json'])
                path.write_text(code)
                prior = root / old
                prior.parent.mkdir(parents=True, exist_ok=True)
                prior.write_text(code)
                with self.assertRaisesRegex(ValueError, 'move destination'):
                    controls.validated_governance_renames(
                        root, 'a' * 40, baseline, candidate, ['scripts/ci-required-scope.json'])


    TEST = 'scripts/probe.test.py'
    SOURCE = '''import importlib.util
from pathlib import Path
import sys
import unittest
spec = importlib.util.spec_from_file_location('probe', Path(__file__).with_name('probe.py'))
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)
class Parent(unittest.TestCase):
    def test_value(self):
        self.assertEqual(probe.VALUE, 7)
        self.assertIs(sys.modules['__main__'].__dict__['Parent'], Parent)
        self.assertEqual(Path(__file__).name, 'probe.test.py')
class Child(Parent):
    pass
if __name__ == '__main__':
    unittest.main()
'''

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        directory = Path(self.temp.name).resolve()
        self.root, self.snapshot = directory / 'candidate', directory / 'baseline'
        self.write(self.root, 'scripts/probe.py', 'VALUE = 7\n')
        self.write(self.root, self.TEST, self.SOURCE)
        self.write(self.snapshot, self.TEST, self.SOURCE)

    @staticmethod
    def write(root, path, text):
        destination = root / path
        destination.parent.mkdir(parents=True, exist_ok=True)
        destination.write_text(text)

    def run_contract(self, **options):
        return controls.run_contract(self.root, self.snapshot, self.TEST, **options)

    def test_repeated_named_scenarios_keep_each_call_and_nested_assertions(self):
        source = '''def scenario(value):
    assert value > 0
def scenario_checked(value):
    scenario(value)
def main():
    for value in (1, 2):
        for other in (3, 4):
            scenario_checked(value + other)
    scenario_checked(5)
'''
        self.write(self.root, self.TEST, source)
        self.write(self.snapshot, self.TEST, source)
        self.assertEqual(len(controls.test_inventory(source)[1]), 6)
        self.assertEqual(self.run_contract(), 6)
        broken = source.replace('scenario(value)\n', 'try:\n        scenario(0)\n    except AssertionError:\n        pass\n')
        self.write(self.snapshot, self.TEST, broken)
        with self.assertRaisesRegex(ValueError, 'did not completely execute'):
            self.run_contract()

    def test_named_scenario_inventory_loop_and_local_action_reject_missing_completion(self):
        for source in ('def main():\n    assert True\n    scenario()\n',
                       'from external import scenario\ndef main():\n    assert True\n    scenario()\n'):
            with self.assertRaisesRegex(ValueError, 'no local asserted implementation'):
                controls.test_inventory(source)
        source = '''def scenario_first():
    assert 1 + 1 == 2
def scenario_second():
    assert 2 + 2 == 4
def main():
    scenarios = (scenario_first, scenario_second)
    for scenario in scenarios:
        scenario()
'''
        self.write(self.root, self.TEST, source)
        self.write(self.snapshot, self.TEST, source)
        self.assertEqual(self.run_contract(), 3)
        path = 'scripts/product-doc-content-check.test.py'
        self.write(self.root, path, 'def main():\n    raise SystemExit(0)\n    assert True\n')
        with self.assertRaisesRegex(ValueError, 'did not completely execute'):
            controls.local_contract(self.root, path)
        with self.assertRaisesRegex(ValueError, 'audited procedural'):
            controls.local_contract(self.root, self.TEST)

    def test_baseline_code_loads_candidate_with_correct_main_and_inherited_inventory(self):
        self.assertEqual(controls.test_inventory(self.SOURCE),
                         ('unittest', ['Child.test_value', 'Parent.test_value']))
        self.write(self.root, self.TEST, 'raise AssertionError("candidate assertions are not baseline")\n')
        self.assertEqual(self.run_contract(), 2)

    def test_removing_candidate_tests_cannot_hide_a_broken_implementation(self):
        self.write(self.root, self.TEST, '# candidate removed every assertion\n')
        self.write(self.root, 'scripts/probe.py', 'VALUE = 0\n')
        with self.assertRaisesRegex(ValueError, 'did not completely execute'):
            self.run_contract()

    def test_import_exit_zero_and_os_exit_zero_have_no_completion_witness(self):
        for source in ('raise SystemExit(0)\n', 'import os\nos._exit(0)\n'):
            with self.subTest(source=source):
                self.write(self.root, 'scripts/probe.py', source)
                with self.assertRaisesRegex(ValueError, 'did not completely execute'):
                    self.run_contract()

    def test_selected_test_failure_skip_and_empty_inventory_fail_closed(self):
        variants = [self.SOURCE.replace('def test_value(self):', '@unittest.skip("removed")\n    def test_value(self):'),
                    self.SOURCE.replace('self.assertEqual(probe.VALUE, 7)', 'self.fail("failure")')]
        for source in variants:
            with self.subTest(source=source):
                self.write(self.snapshot, self.TEST, source)
                with self.assertRaisesRegex(ValueError, 'did not completely execute'):
                    self.run_contract()
        self.write(self.snapshot, self.TEST, 'import unittest\n')
        with self.assertRaisesRegex(ValueError, 'no statically enumerable'):
            self.run_contract()

    def test_candidate_cannot_retire_one_case_while_other_cases_still_exist(self):
        self.write(self.root, self.TEST, self.SOURCE.replace('class Child(Parent):\n    pass\n', ''))
        with self.assertRaisesRegex(ValueError, 'retired baseline'):
            self.run_contract(retain_candidate=True)
        self.write(self.root, self.TEST, self.SOURCE + '\nclass Added(Parent):\n    pass\n')
        self.assertEqual(self.run_contract(retain_candidate=True), 2)

    SUPPORT_TEST = 'scripts/ci-support-profiles.test.py'
    SUPPORT_SOURCE = '''from pathlib import Path
import subprocess
import sys
import unittest
ROOT = Path(__file__).resolve().parent.parent
DRIVER = (ROOT / 'scripts/ci-tests.sh').read_text()
FUNCTION = DRIVER.split('run_selected_workspace_support() {', 1)[1].split('\\n}', 1)[0]
class Profiles(unittest.TestCase):
    def test_recorded_candidate_command(self):
        script = 'set -euo pipefail\\nci_python="$1"; driver_dir="$2"\\n'
        script += 'run_cargo() { echo "cargo $*"; }\\n'
        script += 'run_selected_workspace_support() {' + FUNCTION + '\\n}\\n'
        script += 'run_selected_workspace_support\\n'
        result = subprocess.run(['bash', '-c', script, 'test', sys.executable,
                                 str(ROOT / 'scripts'), '["fixture"]'],
                                capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, 'cargo test -p fixture --lib\\n')
'''
    SUPPORT_DRIVER = '''#!/usr/bin/env bash
# ci-driver-library: functions-v1
run_new_support_helper() {
  run_transitive_support_helper
}
run_transitive_support_helper() {
  bash -c '[[ -z "${BASH_ENV+x}" ]] && ! declare -F run_new_support_helper >/dev/null'
  run_cargo test -p fixture --lib
}
run_selected_workspace_support() {
  run_new_support_helper
}
if [[ "${BASH_SOURCE[0]}" != "$0" ]]; then return 0; fi
echo 'CLI must not execute while loading functions' >&2
exit 91
'''

    def support_fixture(self, driver, source=None):
        self.write(self.root, 'scripts/ci-tests.sh', driver)
        self.write(self.snapshot, self.SUPPORT_TEST, source or self.SUPPORT_SOURCE)
        # Candidate assertions are deliberately unusable: the old BASE source
        # must still own the expected command and its failure assertions.
        self.write(self.root, self.SUPPORT_TEST, 'raise SystemExit(0)\n')
        return controls.run_contract(self.root, self.snapshot, self.SUPPORT_TEST)

    def test_support_shell_uses_candidate_transitive_helpers_and_keeps_baseline_assertions(self):
        self.assertEqual(self.support_fixture(self.SUPPORT_DRIVER), 1)
        variants = {
            'missing helper': self.SUPPORT_DRIVER.replace('run_transitive_support_helper() {',
                                                         'removed_helper() {'),
            'wrong candidate command': self.SUPPORT_DRIVER.replace('-p fixture', '-p wrong'),
            'real command failure': self.SUPPORT_DRIVER.replace('run_cargo test', 'bash -c "exit 23"\n  run_cargo test'),
            'early success exit': self.SUPPORT_DRIVER.replace('run_new_support_helper\n}', 'exit 0\n}'),
            'source failure': self.SUPPORT_DRIVER.replace('then return 0;', 'then return 24;'),
        }
        for label, driver in variants.items():
            with self.subTest(label=label), self.assertRaisesRegex(ValueError, 'did not completely execute'):
                self.support_fixture(driver)

    def test_support_shell_injection_is_limited_to_its_independent_fixture(self):
        source = self.SUPPORT_SOURCE.replace('import subprocess', 'import os\nimport subprocess') + '''
    def test_unrelated_bash_does_not_import_candidate_functions(self):
        result = subprocess.run(['bash', '-c',
                                 '[[ -z "${BASH_ENV+x}" ]] && ! declare -F run_new_support_helper >/dev/null'],
                                capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
    def test_explicit_environment_keeps_values_and_unrelated_startup(self):
        startup = ROOT / 'custom-bash-env.sh'
        startup.write_text('export EXISTING_STARTUP=preserved\\n')
        environment = dict(os.environ, BASH_ENV=str(startup), EXPLICIT_VALUE='kept')
        for caller, scripts, extra in [('unrelated', str(ROOT / 'scripts'), ['[]']),
                                       ('test', str(ROOT / 'other-scripts'), ['[]']),
                                       ('test', str(ROOT / 'scripts'), []),
                                       ('full-support', str(ROOT / 'scripts'), ['[]'])]:
            result = subprocess.run(['bash', '-c',
                '[[ "$EXPLICIT_VALUE" == kept && "$EXISTING_STARTUP" == preserved ]]',
                caller, sys.executable, scripts, *extra], env=environment)
            self.assertEqual(result.returncode, 0)
        for caller, extra in [('test', ['[]']), ('full-support', [])]:
            result = subprocess.run(['bash', '-c',
                '[[ "$EXPLICIT_VALUE" == kept && -z "${BASH_ENV+x}" ]] && declare -F run_new_support_helper >/dev/null',
                caller, sys.executable, str(ROOT / 'scripts'), *extra], env=environment)
            self.assertEqual(result.returncode, 0)
        self.assertEqual(environment['BASH_ENV'], str(startup))
'''
        self.assertEqual(self.support_fixture(self.SUPPORT_DRIVER, source), 3)
        self.write(self.snapshot, self.TEST, self.SUPPORT_SOURCE)
        with self.assertRaisesRegex(ValueError, 'did not completely execute'):
            self.run_contract()

    def test_legacy_support_driver_keeps_the_original_fixture_path(self):
        legacy = self.SUPPORT_DRIVER.replace('# ci-driver-library: functions-v1\n', '')
        legacy = legacy.replace('  run_new_support_helper\n}', '  run_cargo test -p fixture --lib\n}')
        self.assertEqual(self.support_fixture(legacy), 1)

    def test_procedural_main_executes_real_assertions_and_rejects_early_exit(self):
        source = '''from pathlib import Path
import importlib.util
spec = importlib.util.spec_from_file_location('probe', Path(__file__).with_name('probe.py'))
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)
def main():
    assert probe.VALUE == 7
if __name__ == '__main__':
    main()
'''
        self.write(self.snapshot, self.TEST, source)
        self.assertEqual(self.run_contract(), 1)
        self.write(self.root, 'scripts/probe.py', 'raise SystemExit(0)\n')
        with self.assertRaisesRegex(ValueError, 'did not completely execute'):
            self.run_contract()
        self.write(self.root, 'scripts/probe.py', 'VALUE=7\n')
        self.write(self.snapshot, self.TEST, source.replace('    assert probe.VALUE == 7', '    if False:\n        assert probe.VALUE == 7'))
        with self.assertRaisesRegex(ValueError, 'did not completely execute'):
            self.run_contract()

    def test_procedural_main_cannot_drop_one_scenario_or_its_assertions(self):
        source = '''def test_first():
    assert 1 + 1 == 2
def test_second():
    assert 2 + 2 == 4
def main():
    for test in [test_first, test_second]:
        test()
'''
        self.write(self.snapshot, self.TEST, source)
        self.write(self.root, self.TEST, source)
        self.assertEqual(self.run_contract(retain_candidate=True), 3)
        self.write(self.root, self.TEST, source.replace('[test_first, test_second]', '[test_first]'))
        with self.assertRaisesRegex(ValueError, 'retired baseline'):
            self.run_contract(retain_candidate=True)
        self.write(self.snapshot, self.TEST, source.replace('assert 2 + 2 == 4', 'pass'))
        with self.assertRaisesRegex(ValueError, 'did not completely execute'):
            self.run_contract()

    def test_inline_procedural_scenarios_have_stable_required_identities(self):
        source = '''def scenario(value):
    assert value > 0
def main():
    scenario(1)
    scenario(2)
'''
        self.write(self.snapshot, self.TEST, source)
        self.write(self.root, self.TEST, source)
        self.assertEqual(self.run_contract(retain_candidate=True), 3)
        before = controls.test_inventory(source)
        self.assertEqual(before, controls.test_inventory('# unrelated new lines\n\n' + source))
        self.write(self.root, self.TEST, source.replace('    scenario(2)\n', ''))
        with self.assertRaisesRegex(ValueError, 'retired baseline'):
            self.run_contract(retain_candidate=True)
        loop = source.replace('    scenario(1)\n    scenario(2)',
                              '    for value in (1, 2, 3):\n        scenario(value)')
        self.write(self.snapshot, self.TEST, loop)
        self.write(self.root, self.TEST, loop)
        self.assertEqual(self.run_contract(retain_candidate=True), 4)
        self.write(self.root, self.TEST, loop.replace('(1, 2, 3)', '(1, 3)'))
        with self.assertRaisesRegex(ValueError, 'retired baseline'):
            self.run_contract(retain_candidate=True)
        repeated = '''def scenario(value):
    assert value > 0
def main():
    count = 0
    while count < 2:
        count += 1
        for value in (1, 2):
            try:
                scenario(value)
            except ValueError:
                pass
'''
        self.write(self.snapshot, self.TEST, repeated)
        with self.assertRaisesRegex(ValueError, 'did not completely execute'):
            self.run_contract()

    def test_procedural_scenario_failure_caught_by_main_is_still_failure(self):
        source = '''def test_case():
    assert False
def main():
    try:
        test_case()
    except AssertionError:
        pass
'''
        escaped = source.replace('    assert False', '    try:\n        assert False\n    finally:\n        marker = 1')
        for failed in (source, escaped):
            with self.subTest(source=failed):
                self.write(self.snapshot, self.TEST, failed)
                with self.assertRaisesRegex(ValueError, 'did not completely execute'):
                    self.run_contract()
        handled = '''def test_case():
    try:
        raise ValueError('expected')
    except ValueError as error:
        assert str(error) == 'expected'
def main():
    test_case()
'''
        self.write(self.snapshot, self.TEST, handled)
        self.assertEqual(self.run_contract(), 2)

    def test_baseline_test_helpers_cannot_be_replaced_by_candidate_noops(self):
        source = '''from pathlib import Path
import importlib.util
def load(name):
    spec = importlib.util.spec_from_file_location(name, Path(__file__).with_name(name + '.py'))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module
helper = load('helper.test')
probe = load('probe')
def main():
    helper.verify(probe.VALUE)
    assert True
'''
        self.write(self.snapshot, self.TEST, source)
        self.write(self.snapshot, 'scripts/helper.test.py', 'def verify(value):\n    assert value == 7\n')
        self.write(self.root, 'scripts/helper.test.py', 'def verify(value):\n    pass\n')
        self.write(self.root, 'scripts/probe.py', 'VALUE=0\n')
        with self.assertRaisesRegex(ValueError, 'did not completely execute'):
            self.run_contract()

    def test_fixed_safety_inventory_exists_in_current_repository(self):
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        registered = {test for entry in config['python_control_contracts'].values() for test in entry['tests']}
        def resolve_current_path(path):
            if (HERE.parent / path).is_file():
                return path
            if path.startswith('scripts/') and path.count('/') == 1:
                moved = 'scripts/tests/' + path.removeprefix('scripts/')
                if (HERE.parent / moved).is_file():
                    return moved
            return path
        self.assertTrue(all(path in registered or resolve_current_path(path) in registered for path in controls.FIXED_TESTS))
        for path, required in REQUIRED_FIXED_TESTS.items():
            self.assertIn(path, controls.FIXED_TESTS)
            actual = controls.FIXED_TESTS[path]
            if actual is None:
                actual = controls.test_inventory((HERE.parent / resolve_current_path(path)).read_text())[1]
            self.assertLessEqual(set(required), set(actual), path)
        self.assertLessEqual(set(controls.EVOLVING_POLICY_TESTS), set(controls.FIXED_TESTS))
        for path in controls.EVOLVING_POLICY_TESTS:
            self.assertTrue(controls.FIXED_TESTS[path], f'{path} requires explicit non-empty FIXED_TESTS')
        for path, identifiers in controls.FIXED_TESTS.items():
            with self.subTest(path=path):
                kind, inventory = controls.test_inventory((HERE.parent / resolve_current_path(path)).read_text())
                self.assertEqual(kind, 'unittest')
                self.assertTrue(inventory)
                self.assertLessEqual(set(identifiers or inventory), set(inventory))


class SelectionAndMigration(unittest.TestCase):
    def setUp(self):
        self.groups = ['baseline', 'workflow_governance', 'cargo_tooling_contracts']
        self.config = dict(groups=self.groups, python_control_contracts={
            'scripts/control.py': dict(group='workflow_governance', tests=['scripts/control.test.py']),
            'scripts/other.py': dict(group='cargo_tooling_contracts', tests=['scripts/other.test.py']),
        })
        self.plan = dict(scope='targeted', groups=['baseline', 'workflow_governance'],
                         python_control_contract_version=1, python_control_paths=['scripts/control.py'],
                         python_control_tests={'workflow_governance': ['scripts/control.test.py']})

    def test_evolving_policy_suites_run_fixed_baseline_subset_and_complete_candidate_suite(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()

            def command(*args):
                return subprocess.check_output(args, cwd=root, text=True, stderr=subprocess.DEVNULL).strip()

            def commit():
                command('git', 'add', '.')
                command('git', '-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid',
                        'commit', '-qm', 'fixture')
                return command('git', 'rev-parse', 'HEAD')

            evolving = 'scripts/ci-workflow.test.py'
            config = dict(
                python_control_contract_version=1,
                groups={'baseline': {}, 'workflow_governance': {}},
                workflow_governance_python_tests=[evolving],
                python_control_contracts={
                    evolving: dict(group='workflow_governance', tests=[evolving]),
                },
            )
            TrustedContracts.write(root, 'scripts/ci-required-scope.json', json.dumps(config))
            TrustedContracts.write(
                root,
                'scripts/ci-tests.sh',
                'run_workflow_governance_remaining_contract_tests() { :; }\n',
            )
            TrustedContracts.write(root, 'scripts/policy_target.txt', 'v1\n')
            TrustedContracts.write(
                root,
                evolving,
                'import unittest\nfrom pathlib import Path\n'
                'ROOT = Path(__file__).resolve().parent.parent\n'
                'class Check(unittest.TestCase):\n'
                '    def test_fixed_redline(self):\n'
                '        self.assertTrue((ROOT / "scripts/policy_target.txt").is_file())\n'
                '    def test_old_exact_dag_snapshot(self):\n'
                '        self.assertEqual((ROOT / "scripts/policy_target.txt").read_text(), "v1\\n")\n',
            )
            command('git', 'init', '-q')
            policy = commit()

            # Candidate evolves both target and snapshot test in the same PR while keeping fixed red-line.
            TrustedContracts.write(root, 'scripts/policy_target.txt', 'v2\n')
            TrustedContracts.write(
                root,
                evolving,
                'import unittest\nfrom pathlib import Path\n'
                'ROOT = Path(__file__).resolve().parent.parent\n'
                'class Check(unittest.TestCase):\n'
                '    def test_fixed_redline(self):\n'
                '        self.assertTrue((ROOT / "scripts/policy_target.txt").is_file())\n'
                '    def test_new_exact_dag_snapshot(self):\n'
                '        self.assertEqual((ROOT / "scripts/policy_target.txt").read_text(), "v2\\n")\n',
            )
            candidate = commit()
            plan = dict(
                scope='targeted',
                groups=['baseline', 'workflow_governance'],
                python_control_contract_version=1,
                python_control_paths=[evolving],
                python_control_tests={'workflow_governance': [evolving]},
                source_sha=candidate,
                tested_sha=candidate,
                policy_sha=policy,
            )
            with patch.object(controls, 'FIXED_TESTS', {evolving: ['Check.test_fixed_redline']}), \
                 patch.object(controls, 'EVOLVING_POLICY_TESTS', frozenset({evolving})), \
                 patch.object(controls, 'run_rust_fixture') as rust, \
                 patch.dict(controls.os.environ, SOURCE_SHA=candidate):
                witnessed = controls.run_contracts(root, policy, plan, governance=True)
                self.assertEqual(witnessed, 3)
                rust.assert_called_once()

                # Removing or skipping the fixed safety red-line in candidate must fail closed.
                TrustedContracts.write(
                    root,
                    evolving,
                    'import unittest\nclass Check(unittest.TestCase):\n'
                    '    def test_new_exact_dag_snapshot(self): self.assertTrue(True)\n',
                )
                removed = commit()
                bad_plan = dict(plan, source_sha=removed, tested_sha=removed)
                with patch.dict(controls.os.environ, SOURCE_SHA=removed), \
                     self.assertRaisesRegex(ValueError, 'retired fixed safety tests'):
                    controls.run_contracts(root, policy, bad_plan, governance=True)

    def test_repository_evolving_shards_and_planner_parents_stay_synchronized(self):
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        contracts = config['python_control_contracts']
        planner_tree = ast.parse((HERE / 'plan-rust-required-scope.py').read_text())
        split_parents = None
        for node in planner_tree.body:
            if (isinstance(node, ast.Assign) and len(node.targets) == 1
                    and isinstance(node.targets[0], ast.Name)
                    and node.targets[0].id == 'EVOLVING_GOVERNANCE_SPLIT_PARENTS'
                    and isinstance(node.value, ast.Call) and len(node.value.args) == 1):
                split_parents = frozenset(ast.literal_eval(node.value.args[0]))
                break
        self.assertEqual(split_parents, controls.EVOLVING_POLICY_TESTS)
        self.assertIn(
            controls.evolving_policy_owner(
                'scripts/tests/ci-workflow-core-part9.test.py', contracts, root=HERE.parent
            ),
            {'scripts/ci-workflow.test.py', 'scripts/tests/ci-workflow.test.py'},
        )
        self.assertIn(
            controls.evolving_policy_owner(
                'scripts/tests/ci-workflow-delivery-and-capacity.test.py', contracts, root=HERE.parent
            ),
            {'scripts/ci-workflow.test.py', 'scripts/tests/ci-workflow.test.py'},
        )
        self.assertIn(
            controls.evolving_policy_owner(
                'scripts/tests/plan-rust-required-scope-retired-and-viewer.test.py', contracts, root=HERE.parent
            ),
            {'scripts/plan-rust-required-scope.test.py', 'scripts/tests/plan-rust-required-scope.test.py'},
        )
        self.assertEqual(
            controls.evolving_policy_owner(
                'scripts/ci-formal-process-build-bundles.test.py', contracts, root=HERE.parent
            ),
            'scripts/tests/ci-formal-process.test.py',
        )
        self.assertEqual(
            controls.evolving_policy_owner(
                'scripts/ci-formal-process.test.py', contracts, root=HERE.parent
            ),
            'scripts/tests/ci-formal-process.test.py',
        )
        self.assertEqual(
            controls.evolving_policy_owner(
                'scripts/tests/ci-formal-process.test.py', contracts, root=HERE.parent
            ),
            'scripts/tests/ci-formal-process.test.py',
        )
        # Sibling module test with its own scripts/ci-local-check-plan.py is NOT a shard.
        self.assertIsNone(
            controls.evolving_policy_owner(
                'scripts/tests/ci-local-check-plan.test.py', contracts, root=HERE.parent
            )
        )

    def test_evolving_policy_shards_evolve_atomically_and_distinguish_sibling_modules(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()

            def command(*args):
                return subprocess.check_output(args, cwd=root, text=True, stderr=subprocess.DEVNULL).strip()

            def commit():
                command('git', 'add', '-A')
                command('git', '-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid',
                        'commit', '-qm', 'fixture')
                return command('git', 'rev-parse', 'HEAD')

            parent = 'scripts/ci-workflow.test.py'
            shard = 'scripts/ci-workflow-core-part9.test.py'
            sibling_impl = 'scripts/ci-workflow-helper.py'
            sibling_test = 'scripts/ci-workflow-helper.test.py'
            config = dict(
                python_control_contract_version=1,
                groups={'baseline': {}, 'workflow_governance': {}},
                workflow_governance_python_tests=[parent, shard, sibling_test],
                python_control_contracts={
                    parent: dict(group='workflow_governance', tests=[parent]),
                    shard: dict(group='workflow_governance', tests=[shard]),
                    sibling_impl: dict(group='workflow_governance', tests=[sibling_test]),
                    sibling_test: dict(group='workflow_governance', tests=[sibling_test]),
                },
            )
            TrustedContracts.write(root, 'scripts/ci-required-scope.json', json.dumps(config))
            TrustedContracts.write(
                root, 'scripts/ci-tests.sh', 'run_workflow_governance_remaining_contract_tests() { :; }\n'
            )
            TrustedContracts.write(root, 'docker/ci-base/Dockerfile', 'FROM rust-custody-wasm AS rust-full-regression\n')
            TrustedContracts.write(
                root,
                parent,
                'import unittest\nfrom pathlib import Path\n'
                'ROOT = Path(__file__).resolve().parent.parent\n'
                'class Check(unittest.TestCase):\n'
                '    def test_fixed_redline(self):\n'
                '        self.assertTrue((ROOT / "docker/ci-base/Dockerfile").is_file())\n',
            )
            TrustedContracts.write(
                root,
                shard,
                'import unittest\nfrom pathlib import Path\n'
                'ROOT = Path(__file__).resolve().parent.parent\n'
                'class Shard(unittest.TestCase):\n'
                '    def test_old_custody_stage_snapshot(self):\n'
                '        self.assertIn("rust-custody-wasm", (ROOT / "docker/ci-base/Dockerfile").read_text())\n',
            )
            TrustedContracts.write(root, sibling_impl, 'VALUE = 1\n')
            TrustedContracts.write(
                root,
                sibling_test,
                'import unittest\nfrom pathlib import Path\n'
                'ROOT = Path(__file__).resolve().parent.parent\n'
                'class Sibling(unittest.TestCase):\n'
                '    def test_exact_helper_contract(self):\n'
                '        self.assertEqual((ROOT / "scripts/ci-workflow-helper.py").read_text(), "VALUE = 1\\n")\n',
            )
            command('git', 'init', '-q')
            policy = commit()

            # Single targeted PR retires rust-custody-wasm and updates shard snapshot + method name atomically.
            TrustedContracts.write(root, 'docker/ci-base/Dockerfile', 'FROM rust-build AS rust-full-regression\n')
            TrustedContracts.write(
                root,
                shard,
                'import unittest\nfrom pathlib import Path\n'
                'ROOT = Path(__file__).resolve().parent.parent\n'
                'class Shard(unittest.TestCase):\n'
                '    def test_retired_custody_stage_contract(self):\n'
                '        text = (ROOT / "docker/ci-base/Dockerfile").read_text()\n'
                '        self.assertNotIn("rust-custody-wasm", text)\n'
                '        self.assertIn("FROM rust-build AS rust-full-regression", text)\n',
            )
            candidate = commit()
            plan = dict(
                scope='targeted',
                groups=['baseline', 'workflow_governance'],
                python_control_contract_version=1,
                python_control_paths=[shard],
                python_control_tests={'workflow_governance': [shard]},
                source_sha=candidate,
                tested_sha=candidate,
                policy_sha=policy,
            )
            with patch.object(controls, 'FIXED_TESTS', {parent: ['Check.test_fixed_redline']}), \
                 patch.object(controls, 'EVOLVING_POLICY_TESTS', frozenset({parent})), \
                 patch.object(controls, 'run_rust_fixture') as rust, \
                 patch.dict(controls.os.environ, SOURCE_SHA=candidate):
                witnessed = controls.run_contracts(root, policy, plan, governance=True)
                # 1 baseline fixed red-line + 3 candidate governed suites (parent, shard, sibling).
                self.assertEqual(witnessed, 4)
                rust.assert_called_once()

                # Skipping a candidate shard assertion still fails closed.
                TrustedContracts.write(
                    root,
                    shard,
                    'import unittest\nclass Shard(unittest.TestCase):\n'
                    '    @unittest.skip("omitted")\n'
                    '    def test_retired_custody_stage_contract(self): pass\n',
                )
                skipped = commit()
                skip_plan = dict(plan, source_sha=skipped, tested_sha=skipped)
                with patch.dict(controls.os.environ, SOURCE_SHA=skipped), \
                     self.assertRaisesRegex(ValueError, 'candidate Python contract did not completely execute'):
                    controls.run_contracts(root, policy, skip_plan, governance=True)

                # Deleting a shard file without migration still fails closed even outside --governance.
                (root / shard).unlink()
                deleted = commit()
                del_plan = dict(plan, source_sha=deleted, tested_sha=deleted)
                with patch.dict(controls.os.environ, SOURCE_SHA=deleted), \
                     self.assertRaisesRegex(ValueError, 'candidate removed registered Python tests'):
                    controls.run_contracts(root, policy, del_plan, governance=False)

                # Independent sibling module with its own .py implementation stays baseline-enforced.
                TrustedContracts.write(
                    root,
                    shard,
                    'import unittest\nclass Shard(unittest.TestCase):\n'
                    '    def test_restored(self): self.assertTrue(True)\n',
                )
                TrustedContracts.write(root, sibling_impl, 'VALUE = 2\n')
                TrustedContracts.write(
                    root,
                    sibling_test,
                    'import unittest\nclass Sibling(unittest.TestCase):\n'
                    '    def test_exact_helper_contract(self): self.assertTrue(True)\n',
                )
                sibling_changed = commit()
                sibling_plan = dict(
                    plan,
                    python_control_paths=[sibling_impl, sibling_test],
                    python_control_tests={'workflow_governance': [sibling_test]},
                    source_sha=sibling_changed,
                    tested_sha=sibling_changed,
                )
                with patch.dict(controls.os.environ, SOURCE_SHA=sibling_changed), \
                     self.assertRaisesRegex(ValueError, 'trusted-baseline Python contract did not completely execute'):
                    controls.run_contracts(root, policy, sibling_plan, governance=True)

                # Candidate deleting an un-scoped sibling .py that existed at policy_sha,
                # replacing it with a dangling symlink, or pairing a kebab-case .test.py
                # with a snake_case .py module must all reject pure-shard classification.
                unscoped_impl = 'scripts/ci-workflow-unscoped.py'
                unscoped_test = 'scripts/ci-workflow-unscoped.test.py'
                snake_impl = 'scripts/ci_workflow_snake.py'
                snake_test = 'scripts/ci-workflow-snake.test.py'
                TrustedContracts.write(root, unscoped_impl, 'V = 1\n')
                TrustedContracts.write(root, snake_impl, 'S = 1\n')
                base_with_unscoped = commit()
                (root / unscoped_impl).unlink()
                dangling_impl = root / 'scripts/ci-workflow-dangling.py'
                dangling_impl.symlink_to('nonexistent-target.py')
                dangling_test = 'scripts/ci-workflow-dangling.test.py'
                for probe in (unscoped_test, dangling_test, snake_test):
                    with self.subTest(probe=probe):
                        self.assertIsNone(
                            controls.evolving_policy_owner(
                                probe, {}, root=root, policy_sha=base_with_unscoped
                            )
                        )

    def test_targeted_and_ordinary_full_use_actual_paths_explicit_full_uses_all(self):
        for scope in ('targeted', 'full'):
            self.plan['scope'] = scope
            self.assertEqual(controls.contract_selection(self.config, self.plan), ['scripts/control.test.py'])
        self.plan.update(scope='full', python_control_paths=[], python_control_tests={})
        self.assertEqual(controls.contract_selection(self.config, self.plan), [])
        self.plan.update(scope='explicit-full', groups=self.groups,
                         python_control_paths=list(self.config['python_control_contracts']),
                         python_control_tests={'workflow_governance': ['scripts/control.test.py'],
                                               'cargo_tooling_contracts': ['scripts/other.test.py']})
        self.assertEqual(controls.contract_selection(self.config, self.plan),
                         ['scripts/control.test.py', 'scripts/other.test.py'])

    def test_registered_test_path_alone_selects_the_complete_baseline_contract(self):
        self.config['python_control_contracts']['scripts/control.py']['tests'].append('scripts/neighbor.test.py')
        self.plan.update(python_control_paths=['scripts/control.test.py'],
                         python_control_tests={'workflow_governance': ['scripts/control.test.py', 'scripts/neighbor.test.py']})
        self.assertEqual(controls.contract_selection(self.config, self.plan),
                         ['scripts/control.test.py', 'scripts/neighbor.test.py'])

    def test_candidate_inventory_missing_group_unknown_path_and_bad_version_are_rejected(self):
        mutations = [('python_control_contract_version', True), ('python_control_contract_version', 2),
                     ('python_control_tests', {}), ('python_control_paths', ['scripts/not_registered.py']),
                     ('python_control_paths', ['scripts/control.py', 'scripts/control.py']),
                     ('groups', ['baseline'])]
        for field, value in mutations:
            with self.subTest(field=field, value=value), self.assertRaises(ValueError):
                controls.contract_selection(self.config, self.plan | {field: value})

    def test_full_migration_is_bound_to_actual_policy_git_changes(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            def command(*args):
                return subprocess.check_output(args, cwd=root, text=True).strip()
            def commit(path, value):
                TrustedContracts.write(root, path, value)
                command('git', 'add', '.')
                command('git', '-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid', 'commit', '-qm', 'fixture')
                return command('git', 'rev-parse', 'HEAD')
            command('git', 'init', '-q')
            base = commit('scripts/ci-required-scope.json', '{}')
            head = commit('Cargo.lock', 'mixed lock change')
            plan = self.plan | dict(scope='full', groups=self.groups, source_sha=head, tested_sha=head,
                                    python_control_policy_migration=True)
            self.assertEqual(controls.migration_paths(root, base, plan, self.config), [])
            changed = commit('scripts/ci-required-scope.json', '{"revision":2}')
            plan.update(source_sha=changed, tested_sha=changed)
            self.assertEqual(controls.migration_paths(root, base, plan, self.config), ['scripts/ci-required-scope.json'])
            self.assertEqual(controls.migration_paths(root, base, plan | {'scope': 'targeted'}, self.config), [])
            with self.assertRaisesRegex(ValueError, 'omitted a required group'):
                controls.migration_paths(root, base, plan | {'groups': ['baseline']}, self.config)
            old = dict(self.config, groups=[*self.groups, 'formal_process'])
            current = dict(old, formal_full_profiles_only_version=1)
            for profile in ('pr-fast', 'main-fast'):
                fast = plan | dict(execution_profile=profile, formal_full_profiles_only_version=1)
                self.assertEqual(controls.migration_paths(root, base, fast, current),
                                 ['scripts/ci-required-scope.json'])
                # A candidate marker cannot narrow the old BASE inventory.
                with self.assertRaisesRegex(ValueError, 'omitted a required group'):
                    controls.migration_paths(root, base, fast, old)
                for field, value in [('groups', ['baseline']), ('groups', old['groups']),
                                     ('scope', 'explicit-full'), ('execution_profile', 'periodic-full'),
                                     ('formal_full_profiles_only_version', True),
                                     ('formal_full_profiles_only_version', None)]:
                    with self.subTest(profile=profile, field=field, value=value), self.assertRaises(ValueError):
                        controls.migration_paths(root, base, fast | {field: value}, current)
            for profile in ('periodic-full', 'candidate-full'):
                full = plan | dict(scope='explicit-full', groups=old['groups'], execution_profile=profile,
                                   formal_full_profiles_only_version=1)
                self.assertEqual(controls.migration_paths(root, base, full, current),
                                 ['scripts/ci-required-scope.json'])
                with self.assertRaisesRegex(ValueError, 'omitted a required group'):
                    controls.migration_paths(root, base, full | {'groups': self.groups}, current)

    def test_target_only_policy_advance_does_not_authorize_source_migration(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            def command(*args):
                return subprocess.check_output(args, cwd=root, text=True, stderr=subprocess.DEVNULL).strip()
            def commit(path, value):
                TrustedContracts.write(root, path, value)
                command('git', 'add', '.')
                command('git', '-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid', 'commit', '-qm', 'fixture')
                return command('git', 'rev-parse', 'HEAD')
            command('git', 'init', '-q')
            ancestor = commit('scripts/ci-required-scope.json', '{}')
            command('git', 'switch', '-c', 'source')
            source = commit('Cargo.lock', 'candidate keeps ordinary full')
            command('git', 'switch', '-c', 'policy', ancestor)
            policy = commit('scripts/ci-required-scope.json', '{"target_only":true}')
            command('git', '-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid',
                    'merge', '--no-ff', '-m', 'tested merge', 'source')
            tested = command('git', 'rev-parse', 'HEAD')
            plan = self.plan | dict(scope='full', groups=self.groups, source_sha=source, tested_sha=tested)
            self.assertEqual(controls.migration_paths(root, policy, plan, self.config), [])

    def test_full_dispatch_executes_fixed_and_selected_baseline_contracts(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            def command(*args):
                return subprocess.check_output(args, cwd=root, text=True, stderr=subprocess.DEVNULL).strip()
            test = 'scripts/control.test.py'
            other = 'scripts/other.test.py'
            source = 'import unittest\nclass Check(unittest.TestCase):\n    def test_required(self): self.assertTrue(True)\n'
            config = copy.deepcopy(self.config)
            config['python_control_contracts']['scripts/control.py']['tests'].append(other)
            for path in (test, other):
                TrustedContracts.write(root, path, source)
            TrustedContracts.write(root, 'scripts/ci-required-scope.json', json.dumps(config))
            command('git', 'init', '-q')
            command('git', 'add', '.')
            command('git', '-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid', 'commit', '-qm', 'fixture')
            revision = command('git', 'rev-parse', 'HEAD')
            plan = self.plan | dict(scope='full', groups=self.groups, policy_sha=revision,
                                    source_sha=revision, tested_sha=revision,
                                    python_control_tests={'workflow_governance': [test, other]})
            for scope in ('full', 'explicit-full'):
                selected = copy.deepcopy(plan)
                selected['scope'] = scope
                if scope == 'explicit-full':
                    selected['python_control_paths'] = list(config['python_control_contracts'])
                    selected['python_control_tests']['cargo_tooling_contracts'] = [other]
                with self.subTest(scope=scope), patch.object(controls, 'FIXED_TESTS', {test: ['Check.test_required']}), \
                     patch.object(controls, 'run_contract', return_value=1) as execute, \
                     patch.object(controls, 'run_rust_fixture') as rust, \
                     patch.dict(controls.os.environ, SOURCE_SHA=revision):
                    controls.run_contracts(root, revision, selected)
                    actual = [(call.args[2], call.kwargs.get('origin', 'trusted-baseline'))
                              for call in execute.call_args_list]
                    self.assertIn((test, 'trusted-baseline'), actual)
                    self.assertIn((test, 'candidate'), actual)
                    self.assertIn((other, 'trusted-baseline'), actual)
                    self.assertIn((other, 'candidate'), actual)
                    rust.assert_called_once()


class RealRustControlFixture(unittest.TestCase):
    def test_actual_planner_executor_gate_and_cfg_feature_owners(self):
        config = json.loads((HERE / 'ci-required-scope.json').read_text())
        controls.run_rust_fixture(HERE.parent, config)


class GovernanceOwnership(unittest.TestCase):
    """Execute real worker processes: a complete suite must subsume its subset."""
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.control = 'scripts/control.test.py'
        self.fixed = 'scripts/fixed.test.py'
        self.other = 'scripts/other.test.py'
        self.governed = 'scripts/governed.test.py'
        self.config = dict(python_control_contract_version=1,
                           groups={'workflow_governance': {}},
                           workflow_governance_python_tests=[self.control, self.governed],
                           python_control_contracts={
                               'scripts/control.py': dict(group='workflow_governance',
                                                         tests=[self.control, self.other]),
                               'scripts/fixed.py': dict(group='workflow_governance', tests=[self.fixed])})
        for path, names in ((self.control, ['required', 'preserved']),
                            (self.fixed, ['required']), (self.other, ['required']),
                            (self.governed, ['required'])):
            self.write_test(path, names, 'baseline')
        self.write('scripts/ci-required-scope.json', json.dumps(self.config))
        self.write('scripts/ci-tests.sh',
                   'run_workflow_governance_remaining_contract_tests() {\n'
                   '  printf "remaining\\n" >> "$repo_root/trace.log"\n}\n')
        self.git('init', '-q')
        self.policy = self.commit()
        for path, names in ((self.control, ['required', 'preserved', 'new']),
                            (self.fixed, ['required', 'new']), (self.other, ['required']),
                            (self.governed, ['required'])):
            self.write_test(path, names, 'candidate')
        candidate = self.commit()
        self.plan = dict(scope='targeted', groups=['workflow_governance'],
                         python_control_contract_version=1,
                         python_control_paths=['scripts/control.py'],
                         python_control_tests={'workflow_governance': [self.control, self.other]},
                         source_sha=candidate, tested_sha=candidate, policy_sha=self.policy)

    def write(self, path, text):
        TrustedContracts.write(self.root, path, text)

    def git(self, *args):
        return subprocess.check_output(['git', *args], cwd=self.root, text=True,
                                       stderr=subprocess.DEVNULL).strip()

    def commit(self):
        self.git('add', '.')
        self.git('-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid',
                 'commit', '-qm', 'governance fixture')
        return self.git('rev-parse', 'HEAD')

    def write_test(self, path, names, origin):
        source = 'import unittest\nfrom pathlib import Path\nclass Check(unittest.TestCase):\n'
        for name in names:
            source += (f'    def test_{name}(self):\n'
                       '        with (Path(__file__).resolve().parent.parent / "trace.log").open("a") as log:\n'
                       f'            log.write("{origin}:{path}:{name}\\n")\n'
                       '        self.assertTrue(True)\n')
        self.write(path, source)

    def execute(self):
        with patch.object(controls, 'FIXED_TESTS', {
                self.control: ['Check.test_required'], self.fixed: ['Check.test_required']}), \
             patch.object(controls, 'run_rust_fixture') as rust, \
             patch.dict(controls.os.environ, SOURCE_SHA=self.plan['source_sha']):
            result = controls.run_contracts(self.root, self.policy, self.plan, governance=True)
            rust.assert_called_once()
            return result

    def test_complete_suites_execute_every_origin_and_case_once(self):
        self.assertEqual(self.execute(), 11)
        records = (self.root / 'trace.log').read_text().splitlines()
        expected = []
        for origin, path, names in (
                ('baseline', self.control, ['required', 'preserved']),
                ('baseline', self.fixed, ['required']), ('baseline', self.other, ['required']),
                ('candidate', self.control, ['required', 'preserved', 'new']),
                ('candidate', self.fixed, ['required', 'new']),
                ('candidate', self.other, ['required']), ('candidate', self.governed, ['required'])):
            expected.extend(f'{origin}:{path}:{name}' for name in names)
        self.assertCountEqual(records, [*expected, 'remaining'])
        self.assertEqual(records[-1], 'remaining')

    def test_candidate_cannot_retire_governance_files_or_selected_baseline_cases(self):
        with self.subTest(kind='file'):
            self.write('scripts/ci-required-scope.json', json.dumps(dict(
                self.config, workflow_governance_python_tests=[self.control])))
            with self.assertRaisesRegex(ValueError, 'retired complete governance'):
                self.execute()
        self.write('scripts/ci-required-scope.json', json.dumps(self.config))
        self.write_test(self.control, ['required', 'new'], 'candidate')
        with self.subTest(kind='case'), self.assertRaisesRegex(ValueError, 'retired baseline'):
            self.execute()

    def test_new_candidate_skip_fails_before_remaining(self):
        path = self.root / self.control
        path.write_text(path.read_text().replace('    def test_new(self):',
                        '    @unittest.skip("candidate omitted new regression")\n    def test_new(self):'))
        with self.assertRaisesRegex(ValueError, 'did not completely execute'):
            self.execute()
        self.assertNotIn('remaining', (self.root / 'trace.log').read_text().splitlines())

    def test_remaining_stops_on_first_failure(self):
        self.write('scripts/ci-tests.sh',
                   'run_workflow_governance_remaining_contract_tests() {\n'
                   '  false\n  printf "incorrect\\n" >> "$repo_root/trace.log"\n}\n')
        with self.assertRaises(subprocess.CalledProcessError):
            controls.run_governance_remaining(self.root)
        self.assertFalse((self.root / 'trace.log').exists())

    def test_inventory_rejects_ambiguous_or_escaping_paths(self):
        for paths in ([], [self.control, self.control], ['../escape.test.py'],
                      ['scripts/../escape.test.py'], ['/scripts/root.test.py'],
                      ['scripts/*.test.py'], ['scripts/a\\b.test.py'], ['scripts//a.test.py']):
            with self.subTest(paths=paths), self.assertRaises(ValueError):
                controls.governance_tests(dict(workflow_governance_python_tests=paths))

    def test_contract_batch_runs_concurrently_counts_accurately_and_propagates_failure(self):
        import os
        import threading
        from unittest import mock

        for invalid in ('0', '-1', 'abc'):
            with mock.patch.dict(os.environ, {'OASIS7_PYTHON_CONTRACT_JOBS': invalid}):
                with self.assertRaisesRegex(ValueError, 'OASIS7_PYTHON_CONTRACT_JOBS'):
                    controls.contract_workers(2)

        entered = threading.Barrier(2)
        lock = threading.Lock()
        active = [0, 0]
        seen = []

        def fake_run(root, snapshot, path, identifiers=None, *, retain_candidate=False,
                     origin='trusted-baseline'):
            self.assertTrue(getattr(controls._BATCH_STATE, 'buffered', False))
            with lock:
                active[0] += 1
                active[1] = max(active)
                seen.append(path)
            try:
                if len(seen) <= 2:
                    entered.wait(timeout=2)
                return 3
            finally:
                with lock:
                    active[0] -= 1

        tasks = {'scripts/a.test.py': None, 'scripts/b.test.py': None, 'scripts/c.test.py': None}
        with mock.patch.dict(os.environ, {'OASIS7_PYTHON_CONTRACT_JOBS': '2'}), \
                mock.patch.object(controls, 'run_contract', side_effect=fake_run):
            total = controls.run_contract_batch(self.root, self.root, tasks, origin='candidate')
        self.assertEqual(total, 9)
        self.assertEqual(active[1], 2)
        self.assertEqual(sorted(seen), sorted(tasks))

        def failing_run(root, snapshot, path, identifiers=None, *, retain_candidate=False,
                        origin='trusted-baseline'):
            if path == 'scripts/b.test.py':
                raise ValueError('simulated contract failure')
            return 2

        with mock.patch.dict(os.environ, {'OASIS7_PYTHON_CONTRACT_JOBS': '2'}), \
                mock.patch.object(controls, 'run_contract', side_effect=failing_run):
            with self.assertRaisesRegex(ValueError, 'simulated contract failure'):
                controls.run_contract_batch(self.root, self.root, tasks, origin='candidate')

    def test_local_governance_and_remaining_contracts_parallel_and_local_check_serial(self):
        import os
        import sys
        from unittest import mock

        log_path = self.root / 'local-gov.log'
        for name in ('scripts/g1.test.py', 'scripts/g2.test.py'):
            self.write(
                name,
                'import pathlib, sys, time\n'
                f'pathlib.Path({str(log_path)!r}).open("a").write({name!r} + "\\n")\n',
            )
        self.write('scripts/ci-required-scope.json',
                   json.dumps({'workflow_governance_python_tests': ['scripts/g1.test.py', 'scripts/g2.test.py']}))
        with mock.patch.dict(os.environ, {'OASIS7_PYTHON_CONTRACT_JOBS': '2', 'OASIS7_LOCAL_CHECK': '0'}), \
                mock.patch.object(controls, 'run_governance_remaining') as remaining:
            controls.local_governance(self.root)
            remaining.assert_called_once_with(self.root)
        self.assertEqual(sorted(log_path.read_text().splitlines()), ['scripts/g1.test.py', 'scripts/g2.test.py'])

        log_path.unlink()
        with mock.patch.dict(os.environ, {'OASIS7_PYTHON_CONTRACT_JOBS': '4', 'OASIS7_LOCAL_CHECK': '1'}), \
                mock.patch.object(controls, 'run_governance_remaining') as remaining:
            controls.local_governance(self.root)
            remaining.assert_called_once_with(self.root)
        self.assertEqual(log_path.read_text().splitlines(), ['scripts/g1.test.py', 'scripts/g2.test.py'])

        self.write('scripts/g1.test.py', 'import sys; sys.exit(7)\n')
        with mock.patch.dict(os.environ, {'OASIS7_PYTHON_CONTRACT_JOBS': '2', 'OASIS7_LOCAL_CHECK': '0'}), \
                mock.patch.object(controls, 'run_governance_remaining') as remaining:
            with self.assertRaises(subprocess.CalledProcessError) as ctx:
                controls.local_governance(self.root)
            self.assertEqual(ctx.exception.returncode, 7)
            remaining.assert_not_called()

        # Verify real ci-tests.sh remaining governance parallel pool, local-check serial fallback, and failure propagation.
        real_driver = HERE / 'ci-tests.sh'
        trace_file = self.root / 'remaining-pool.log'
        harness = (
            'set -euo pipefail\n'
            'driver_dir="$1"; repo_root="$2"; trace_file="$3"; ci_python="$4"; tier=required\n'
            'source "$driver_dir/ci-tests.sh"\n'
            'run_engineering_telemetry_contract_tests() { printf "telemetry\\n" >> "$trace_file"; }\n'
            'run() {\n'
            '  printf "%s\\n" "$*" >> "$trace_file"\n'
            '  if [[ -n "${FAIL_MATCH:-}" && "$*" == *"$FAIL_MATCH"* ]]; then return 9; fi\n'
            '}\n'
            'run_workflow_governance_remaining_contract_tests\n'
        )
        base_env = {k: v for k, v in os.environ.items()
                    if k not in ('SSH_CLIENT', 'SSH_CONNECTION', 'OASIS7_WORKFLOW_GOVERNANCE_REMAINING_JOBS')}
        ok_parallel = subprocess.run(
            ['bash', '--noprofile', '--norc', '-c', harness, 'gov-pool',
             str(HERE), str(self.root), str(trace_file), sys.executable],
            cwd=self.root,
            env=dict(base_env, OASIS7_WORKFLOW_GOVERNANCE_REMAINING_JOBS='4', OASIS7_LOCAL_CHECK='0'),
            capture_output=True, text=True,
        )
        self.assertEqual(ok_parallel.returncode, 0, ok_parallel.stderr)
        lines = trace_file.read_text().splitlines()
        self.assertEqual(lines[0], 'telemetry')
        self.assertIn('python3 ./scripts/security/codeql-plan.test.py', lines)
        self.assertIn('python3 ./scripts/tests/safe-git-archive.test.py', lines)
        self.assertIn('python3 ./scripts/tests/test_stage_s1_memory_sample.py', lines)
        self.assertEqual(len(lines), 17)

        bad_jobs = subprocess.run(
            ['bash', '--noprofile', '--norc', '-c', harness, 'gov-pool',
             str(HERE), str(self.root), str(trace_file), sys.executable],
            cwd=self.root,
            env=dict(base_env, OASIS7_WORKFLOW_GOVERNANCE_REMAINING_JOBS='0'),
            capture_output=True, text=True,
        )
        self.assertEqual(bad_jobs.returncode, 2)

        failed_pool = subprocess.run(
            ['bash', '--noprofile', '--norc', '-c', harness, 'gov-pool',
             str(HERE), str(self.root), str(trace_file), sys.executable],
            cwd=self.root,
            env=dict(base_env, OASIS7_WORKFLOW_GOVERNANCE_REMAINING_JOBS='4',
                     OASIS7_LOCAL_CHECK='0', FAIL_MATCH='safe-git-archive.test.py'),
            capture_output=True, text=True,
        )
        self.assertEqual(failed_pool.returncode, 9)
        self.assertTrue(real_driver.is_file())

    def test_ci_hotfix_override_authorizes_targeted_policy_migration_only_on_pr_fast(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            subprocess.check_call(['git', 'init', '-q'], cwd=root)
            config = {'groups': ['baseline', 'rust_baseline', 'oasis7_required', 'workflow_governance']}
            TrustedContracts.write(root, 'scripts/ci-required-scope.json', json.dumps(config) + '\n')
            subprocess.check_call(['git', 'add', '-A'], cwd=root)
            subprocess.check_call(
                ['git', '-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid', 'commit', '-qm', 'base'],
                cwd=root,
            )
            policy = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=root, text=True).strip()
            TrustedContracts.write(root, 'scripts/ci-required-scope.json', json.dumps(config, indent=2) + '\n')
            subprocess.check_call(['git', 'add', '-A'], cwd=root)
            subprocess.check_call(
                ['git', '-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid', 'commit', '-qm', 'hotfix'],
                cwd=root,
            )
            candidate = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=root, text=True).strip()

            hotfix_plan = {
                'scope': 'targeted',
                'execution_profile': 'pr-fast',
                'ci_hotfix_override': True,
                'groups': ['baseline', 'workflow_governance'],
                'source_sha': candidate,
                'tested_sha': candidate,
            }
            self.assertEqual(
                controls.migration_paths(root, policy, hotfix_plan, config),
                ['scripts/ci-required-scope.json'],
            )
            self.assertEqual(
                controls.migration_paths(root, policy, dict(hotfix_plan, ci_hotfix_override=False), config),
                [],
            )
            self.assertEqual(
                controls.migration_paths(root, policy, dict(hotfix_plan, execution_profile='main-fast'), config),
                [],
            )
            self.assertEqual(
                controls.migration_paths(root, policy, dict(hotfix_plan, groups=['baseline']), config),
                [],
            )


if __name__ == '__main__':
    unittest.main()
