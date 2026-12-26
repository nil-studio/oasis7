//! Runtime World re-export and full-tier test mount for `incremental_module_fee_accounts`.
pub use oasis7_runtime_paged_domain_steps::world::incremental_module_fee_accounts::*;

#[cfg(all(test, feature = "test_tier_full"))]
use super::incremental_module_fee as core;
#[cfg(all(test, feature = "test_tier_full"))]
use crate::{ModuleManifest, ModuleRuntimeChargeEvent};
#[cfg(all(test, feature = "test_tier_full"))]
use oasis7_agent_api::world_action::ResourceKind;
#[cfg(all(test, feature = "test_tier_full"))]
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionError, ExecutionFence, PreparedGuard, RootSetV1},
    incremental_state::{MerkleNodeReader, StateNamespaceV1},
    incremental_value::{ValueNodeReader, ValueReadContext, ValueTreeError},
};
#[cfg(all(test, feature = "test_tier_full"))]
use oasis7_proto::memory_budget::ReservedValue;
#[cfg(all(test, feature = "test_tier_full"))]
use oasis7_wasm_abi::ModuleOutput;
#[cfg(all(test, feature = "test_tier_full"))]
use oasis7_world_incremental::{
    incremental_agent_fields::AgentFieldV1,
    incremental_agent_subtree::{
        AgentSubtreeQualifiedRequestV1, AgentSubtreeScalarRequestV1,
        AgentSubtreeStructureQualificationV1,
    },
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1},
};

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "incremental_module_fee_tests.rs"]
mod tests;
