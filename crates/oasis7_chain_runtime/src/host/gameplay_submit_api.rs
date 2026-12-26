#[allow(unused_imports)]
pub(crate) use oasis7_chain_live_services::gameplay_submit_api::*;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "gameplay_submit_api_tests.rs"]
mod tests;
