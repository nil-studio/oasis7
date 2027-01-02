//! Public-API claim replay, industrial paid quotes, and ordinary starter lifecycle test suites.
#![cfg(not(target_arch = "wasm32"))]

pub use oasis7_world_state::*;

#[path = "world_rules_and_replay_suites/agent_claim_monetary_replay_tests.rs"]
mod agent_claim_monetary_replay_tests;
#[path = "world_rules_and_replay_suites/agent_claim_nonterminal_replay_tests.rs"]
mod agent_claim_nonterminal_replay_tests;
// tier_full(slow): Multi-tick state scaling, formal proof replay, or compile-budgeted full-tier suite (>= 300 LOC)
#[cfg(feature = "test_tier_full")]
#[path = "world_rules_and_replay_suites/agent_claim_terminal_replay_tests.rs"]
mod agent_claim_terminal_replay_tests;
#[path = "world_rules_and_replay_suites/industrial_paid_tests.rs"]
mod industrial_paid_tests;
// tier_full(slow): Multi-tick state scaling, formal proof replay, or compile-budgeted full-tier suite (>= 300 LOC)
#[cfg(feature = "test_tier_full")]
#[path = "world_rules_and_replay_suites/ordinary_starter_tests.rs"]
mod ordinary_starter_tests;
