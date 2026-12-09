//! Physical incremental-state contracts shared with the complete integration suite.
//!
//! Keep the original Raw/Zstd reopen, continuation, ordering, and bounded-read cases.
//! These exercise candidate persistence and queries, not canonical acceptance.
#![cfg(all(unix, not(target_arch = "wasm32")))]
#![allow(clippy::duplicate_mod)]

#[allow(dead_code)]
#[path = "support/incremental_inventory_fixture.rs"]
mod fixture;

#[path = "incremental_due_module_batch.rs"]
mod due_module_batch;
// The unchanged standalone cases each own this fixture module. Keep their
// original scopes when composing the cases into one fast integration target.
#[path = "incremental_diplomacy_records.rs"]
mod diplomacy_records;
#[path = "incremental_factory_authority_records.rs"]
mod factory_authority_records;
#[path = "incremental_main_token_policy_records.rs"]
mod main_token_policy_records;
#[path = "incremental_reward_budget_records.rs"]
mod reward_budget_records;
#[path = "incremental_runtime_allocators.rs"]
mod runtime_allocators;
#[path = "incremental_runtime_commit.rs"]
mod runtime_commit;

#[allow(dead_code)]
#[path = "support/incremental_agent_event.rs"]
mod agent_event_support;
#[allow(dead_code, unused_imports)]
#[path = "support/incremental_runtime_scheduler_fixture.rs"]
mod scheduler_fixture;
#[path = "support/incremental_runtime_scheduler_scaling.rs"]
mod scheduler_scaling;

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
fn actual_public_agent_event_streams_originals_across_value_chunks_then_reopens_in_small_recovery_pool()
 {
    agent_event_support::exercise_large_originals(&[2
        * oasis7_formal_protocol::incremental_value::VALUE_CHUNK_BYTES
        + 17]);
}

#[test]
fn unchanged_cursor_is_not_read_by_scalar_sender_or_complete_receiver_across_value_chunks() {
    scheduler_scaling::exercise_unchanged_cursor(&[
        64,
        2 * oasis7_formal_protocol::incremental_value::VALUE_CHUNK_BYTES + 17,
    ]);
}

#[test]
fn scalar_receiver_cost_excludes_unchanged_proposal_description_across_value_chunks() {
    use oasis7_distfs::incremental_page_store::PageCompression;

    let sizes = [
        8_000,
        2 * oasis7_formal_protocol::incremental_value::VALUE_CHUNK_BYTES + 17,
    ];
    governance_scaling::exercise(&[PageCompression::Raw], sizes, 4);
}

#[test]
fn scalar_receiver_cost_excludes_unchanged_intent_text_across_value_chunks() {
    use oasis7_distfs::incremental_page_store::PageCompression;

    let sizes = [
        8_000,
        2 * oasis7_formal_protocol::incremental_value::VALUE_CHUNK_BYTES + 17,
    ];
    agent_authority_scaling::exercise(&[PageCompression::Raw], sizes);
}
