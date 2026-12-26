#[allow(unused_imports)]
pub(crate) use oasis7_chain_live_services::governance_registry::*;

#[cfg(all(test, feature = "test_tier_full"))]
use oasis7_node::PosValidator;
#[cfg(all(test, feature = "test_tier_full"))]
use oasis7_runtime::GovernanceFinalitySignerRegistry;
#[cfg(all(test, feature = "test_tier_full"))]
use std::collections::BTreeMap;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "governance_registry_tests.rs"]
mod tests;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "governance_signer_completeness_tests.rs"]
mod signer_completeness_tests;
