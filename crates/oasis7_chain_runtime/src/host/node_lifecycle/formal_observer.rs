#[cfg(test)]
use super::LocalInstance;
pub(crate) use oasis7_chain_node_ops::node_lifecycle::formal_observer::*;
#[cfg(test)]
use oasis7_world_service::client::FormalReadTrustConfigV1;
#[cfg(test)]
#[path = "formal_observer_tests.rs"]
mod tests;
