//! Physical incremental-state contracts shared with the complete integration suite.
//!
//! Keep the original Raw/Zstd reopen, continuation, ordering, and bounded-read cases.
//! These exercise candidate persistence and queries, not canonical acceptance.
#![cfg(all(unix, not(target_arch = "wasm32")))]
#![allow(clippy::duplicate_mod)]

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
