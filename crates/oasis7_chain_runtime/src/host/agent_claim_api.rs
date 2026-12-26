#[allow(unused_imports)]
pub(crate) use oasis7_chain_live_services::agent_claim_api::*;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "agent_claim_api_tests.rs"]
mod tests;
