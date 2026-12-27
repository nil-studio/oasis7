//! Bottom-closed industrial quote/order records and generated allocation profiles.

pub mod industrial;
pub use industrial::{
    AGENT_MANUFACTURING_POWER, AGENT_MANUFACTURING_WORK_TICKS, AgentIndustrialOrderBlockerContext,
    AgentIndustrialOrderV1, AgentIndustrialPhaseV1, AgentManufacturingQuoteDigestView,
    AgentManufacturingQuoteV1, BuiltinFactorySpecAllocationProfile, HotIndustrialOrderMeter,
    IndustrialEligibilityMeter, IndustrialOrderMeter, builtin_factory_spec_allocation_profile,
    factory_module_spec_matches_with_work, meter_tree_iteration,
};
