#[allow(unused_imports)]
pub(crate) use oasis7_chain_live_services::main_token_submit_api::*;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "main_token_submit_api_tests.rs"]
mod tests;
