"""Declarative gate policy for oasis7-ci verify-gate."""
import json
from typing import Any

GATE_POLICY: dict[str, Any] = {'schema_version': 1, 'baseline_group': 'baseline', 'select_job': 'select', 'command_center_group': 'command_center', 'command_center_target_job': 'baseline', 'legacy_doc_checker_job': 'doc-checker-contracts', 'legacy_v1_v4_doc_checker_groups': ['compile_metrics'], 'legacy_v3_v4_doc_checker_groups': ['packaging_contracts'], 'legacy_consolidation_tiers': {'1': ['codex_agent_config_validation', 'macos_package_contract', 'compile_metrics'], '2': ['codex_agent_config_validation', 'macos_package_contract', 'compile_metrics', 'consensus', 'pixel_world_bridge', 'viewer_performance_report'], '3': ['codex_agent_config_validation', 'macos_package_contract', 'compile_metrics', 'consensus', 'pixel_world_bridge', 'viewer_performance_report', 'packaging_contracts', 'cargo_tooling_contracts', 'windows_rollout'], '4': ['codex_agent_config_validation', 'macos_package_contract', 'compile_metrics', 'consensus', 'pixel_world_bridge', 'viewer_performance_report', 'packaging_contracts', 'cargo_tooling_contracts', 'windows_rollout', 'operational_contracts'], '5': ['codex_agent_config_validation', 'macos_package_contract', 'compile_metrics', 'consensus', 'pixel_world_bridge', 'viewer_performance_report', 'packaging_contracts', 'cargo_tooling_contracts', 'windows_rollout', 'operational_contracts', 'command_center', 'doc_checker_contracts', 'site_quality']}, 'workspace_support_group': 'workspace_support', 'workspace_support_legacy_job': 'workspace-support', 'workspace_support_other_job': 'workspace-support-other', 'workspace_support_other_partition': 'other', 'workspace_support_custody_partition': 'custody', 'custody_node_job': 'custody-node', 'direct_custody_jobs': ['custody-native-contracts', 'custody-native', 'custody-wasm-production', 'custody-node'], 'native_consolidated_groups': ['consensus', 'node'], 'native_consolidated_required_groups': ['oasis7_required', 'rust_baseline'], 'native_consolidated_target_job': 'oasis7-required', 'full_legacy_build_job': 'oasis7-test-build', 'full_candidate_build_job': 'oasis7-test-build-candidate', 'full_trusted_build_job': 'oasis7-test-build-trusted', 'full_trusted_regression_job': 'full-regression', 'full_candidate_regression_job': 'candidate-full-regression'}


def dump_gate_policy_json() -> str:
    return json.dumps(GATE_POLICY, indent=2, sort_keys=True) + "\n"


if __name__ == "__main__":
    import sys
    sys.stdout.write(dump_gate_policy_json())
