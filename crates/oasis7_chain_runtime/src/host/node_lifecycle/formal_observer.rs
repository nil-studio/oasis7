#[cfg(test)]
#[cfg_attr(not(feature = "test_tier_full"), allow(unused_imports))]
use super::LocalInstance;
pub(crate) use oasis7_chain_node_ops::node_lifecycle::formal_observer::*;
#[cfg(test)]
#[cfg_attr(not(feature = "test_tier_full"), allow(unused_imports))]
use oasis7_world_service::client::FormalReadTrustConfigV1;
#[cfg(all(test, feature = "test_tier_full"))]
#[path = "formal_observer_tests.rs"]
mod tests;
