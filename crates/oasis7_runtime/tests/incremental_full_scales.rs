//! Original large-scale contracts, independent from the required behavior harnesses.
#![cfg(all(unix, not(target_arch = "wasm32"), feature = "test_tier_full"))]

#[allow(dead_code)]
#[path = "support/incremental_inventory_fixture.rs"]
mod fixture;
#[allow(dead_code)]
#[path = "support/incremental_cognition_fixture.rs"]
mod incremental_cognition_fixture;
#[path = "support/incremental_cognition_scaling.rs"]
mod incremental_cognition_scaling;
#[path = "support/incremental_factory_authority_fixture.rs"]
mod incremental_factory_authority_fixture;
#[path = "support/incremental_factory_authority_scaling.rs"]
mod incremental_factory_authority_scaling;
#[path = "support/incremental_main_token_policy_fixture.rs"]
mod incremental_main_token_policy_fixture;
#[path = "support/incremental_main_token_policy_scaling.rs"]
mod incremental_main_token_policy_scaling;
#[path = "support/incremental_module_state_step.rs"]
mod incremental_module_state_step;
#[path = "support/incremental_runtime_effect_fixture.rs"]
mod incremental_runtime_effect_fixture;
#[path = "support/incremental_runtime_effect_scaling.rs"]
mod incremental_runtime_effect_scaling;
#[allow(dead_code, unused_imports)]
#[path = "support/incremental_runtime_scheduler_fixture.rs"]
mod scheduler_fixture;
#[path = "support/incremental_runtime_scheduler_scaling.rs"]
mod scheduler_scaling;
#[allow(dead_code)]
#[path = "support/incremental_agent_event.rs"]
mod support;

#[allow(dead_code, unused_imports)]
#[path = "support/incremental_governance_scale_fixture.rs"]
mod governance_scale_fixture;
#[path = "support/incremental_governance_scaling.rs"]
mod governance_scaling;
#[allow(dead_code, unused_imports)]
#[path = "support/incremental_agent_authority_scale_fixture.rs"]
mod agent_authority_scale_fixture;
#[path = "support/incremental_agent_authority_scaling.rs"]
mod agent_authority_scaling;

#[test]
fn module_state_event_genesis_step_original_and_recovery_are_raw_zstd_stable() {
    // 9 MiB strictly exceeds both u16::MAX (32-bit CBOR array header) and the 8 MiB Recovery pool.
    incremental_module_state_step::exercise_module_state(9 << 20);
}

#[test]
fn point_and_receiver_skip_unchanged_symbol_through_thirty_two_mib() {
    incremental_main_token_policy_scaling::exercise_unchanged_symbol(&[64, 32 << 20]);
}

#[test]
fn scalar_receiver_cost_excludes_unchanged_site_text_and_allowlist() {
    incremental_factory_authority_scaling::exercise_site_scaling(&[(64, 3), (32 << 20, 32)]);
}

#[test]
fn unchanged_params_do_not_enter_handoff_sender_or_complete_typed_receiver() {
    let sizes = [64, (24 << 20) + (1 << 20), 32 << 20];
    for &size in &sizes[1..] {
        assert!(incremental_runtime_effect_scaling::RECEIVER_POOL_BYTES < size);
    }
    incremental_runtime_effect_scaling::exercise_unchanged_params(&sizes);
}

#[test]
fn cognition_fixed_delta_receiver_does_not_visit_unchanged_large_json() {
    let small = incremental_cognition_scaling::run(64);
    let large = incremental_cognition_scaling::run(32 << 20);
    small.assert_fixed(&large);
}

#[test]
fn actual_public_agent_event_streams_large_originals_then_reopens_in_small_recovery_pool() {
    support::exercise_large_originals(&[32 << 20, 64 << 20]);
}

#[test]
fn unchanged_32m_cursor_is_not_read_by_scalar_sender_or_complete_receiver() {
    scheduler_scaling::exercise_unchanged_cursor(&[64, 1 << 20, 32 << 20]);
}

#[test]
fn scalar_receiver_cost_excludes_unchanged_proposal_description() {
    use oasis7_distfs::incremental_page_store::PageCompression;

    governance_scaling::exercise(
        &[PageCompression::Raw, PageCompression::Zstd],
        [8_000, 420_000],
        32,
    );
}

#[test]
fn scalar_receiver_cost_excludes_unchanged_intent_text() {
    use oasis7_distfs::incremental_page_store::PageCompression;

    agent_authority_scaling::exercise(
        &[PageCompression::Raw, PageCompression::Zstd],
        [8_000, 420_000],
    );
}
