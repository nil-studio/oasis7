//! Public-API state, projection, backpressure, and governance rotation test suites.
#![cfg(not(target_arch = "wasm32"))]

pub use oasis7_world_state::*;

#[path = "state_and_governance_suites/batch_durability_tests.rs"]
mod batch_durability_tests;
// tier_full(slow): Multi-tick state scaling, formal proof replay, or compile-budgeted full-tier suite (>= 300 LOC)
#[cfg(feature = "test_tier_full")]
#[path = "state_and_governance_suites/capability_backpressure_tests.rs"]
mod capability_backpressure_tests;
// tier_full(slow): Multi-tick state scaling, formal proof replay, or compile-budgeted full-tier suite (>= 300 LOC)
#[cfg(feature = "test_tier_full")]
#[path = "state_and_governance_suites/colocated_handoff_tests.rs"]
mod colocated_handoff_tests;
#[path = "state_and_governance_suites/core_policy_move_tests.rs"]
mod core_policy_move_tests;
#[path = "state_and_governance_suites/core_policy_registration_tests.rs"]
mod core_policy_registration_tests;
#[path = "state_and_governance_suites/domain_event_mailbox_recipients_tests.rs"]
mod domain_event_mailbox_recipients_tests;
#[path = "state_and_governance_suites/factory_durability_projection_tests.rs"]
mod factory_durability_projection_tests;
// tier_full(slow): Multi-tick state scaling, formal proof replay, or compile-budgeted full-tier suite (>= 300 LOC)
#[cfg(feature = "test_tier_full")]
#[path = "state_and_governance_suites/governance_bootstrap_finality_rotation_tests.rs"]
mod governance_bootstrap_finality_rotation_tests;
#[path = "state_and_governance_suites/governance_finality_rotation_tests.rs"]
pub(crate) mod governance_finality_rotation_tests;
// tier_full(slow): Multi-tick state scaling, formal proof replay, or compile-budgeted full-tier suite (>= 300 LOC)
#[cfg(feature = "test_tier_full")]
#[path = "state_and_governance_suites/mining_power_progression_tests.rs"]
mod mining_power_progression_tests;
// tier_full(slow): Multi-tick state scaling, formal proof replay, or compile-budgeted full-tier suite (>= 300 LOC)
#[cfg(feature = "test_tier_full")]
#[path = "state_and_governance_suites/tick_projection_tests.rs"]
mod tick_projection_tests;
