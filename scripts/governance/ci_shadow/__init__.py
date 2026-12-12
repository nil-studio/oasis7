"""Real tools/oasis7-ci shadow parity harness and Python v0.x <-> Rust bidirectional admission drill."""

from .git_ref_reconcile import (
    extract_trusted_baseline_graph_from_git_ref,
    resolve_effective_reconcile_mode,
    run_git_ref_reconcile,
)
from .shadow_parity import (
    CANONICAL_CI_VERSION,
    PYTHON_V0_ROLLBACK_CI_VERSION,
    ShadowParityError,
    bootstrap_real_oasis7_ci,
    build_canonical_shadow_policy_toml,
    build_live_shadow_workspace_capabilities,
    build_plan_request_toml_for_sample,
    effective_cold_bootstrap_budget_seconds,
    main,
    run_curated_corpus_r4_shadow_diff,
    run_real_engine_bidirectional_admission_drill,
    run_shadow_parity_suite,
)

__all__ = [
    "CANONICAL_CI_VERSION",
    "PYTHON_V0_ROLLBACK_CI_VERSION",
    "ShadowParityError",
    "bootstrap_real_oasis7_ci",
    "build_canonical_shadow_policy_toml",
    "build_live_shadow_workspace_capabilities",
    "build_plan_request_toml_for_sample",
    "effective_cold_bootstrap_budget_seconds",
    "main",
    "run_curated_corpus_r4_shadow_diff",
    "run_real_engine_bidirectional_admission_drill",
    "extract_trusted_baseline_graph_from_git_ref",
    "resolve_effective_reconcile_mode",
    "run_git_ref_reconcile",
    "run_shadow_parity_suite",
]
