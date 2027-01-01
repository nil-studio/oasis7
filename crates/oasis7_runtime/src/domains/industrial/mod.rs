//! Industrial bounded context: native factory and recipe admission quotes.
//!
//! The World-owned read-only preview APIs remain unchanged.  They must not
//! install state; future industrial mutations are staged at the shared root
//! transaction rather than independently committed inside this module.

use crate::{ActionEnvelope, World, WorldError};

mod agent_service_record;
pub(crate) mod bootstrap_economy;
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
// dark: #11602
#[allow(dead_code)]
pub(crate) mod collection_decision;
pub(crate) mod economy;
pub(crate) mod economy_product_validation;
mod economy_scheduling;
mod factory_authority;
pub(crate) mod factory_build_admission;
mod factory_quote;
pub(crate) mod factory_service_admission;
mod industrial_completion;
pub(crate) mod industrial_control;
pub(crate) use oasis7_runtime_paged_domain_steps::domains::industrial::industrial_factory_decision;
pub(crate) use oasis7_runtime_paged_domain_steps::domains::industrial::industrial_product_decision;
pub(crate) use oasis7_runtime_paged_domain_steps::domains::industrial::industrial_recipe_decision;
pub(crate) mod logistics;
mod logistics_sla_metrics;
pub(crate) mod material_transfer_admission;
mod ordinary_starter;
mod participant_production_publication;
mod phase4_wave1_cutover;
pub mod phase4_wave2_adapter;
mod product_validation_quote;
mod recipe_quote;
pub(crate) mod recipe_schedule_admission;
pub(crate) mod resource_transfer_admission;
pub(crate) mod staged_publication;
pub(crate) mod staged_writes;
mod subsurface_mask;

pub use agent_service_record::{
    AGENT_SERVICE_RECORD_STATE_KEY, AgentServiceBadgeStateV1, AgentServiceRecordRegistryV1,
    AgentServiceRecordViewV1, DEFAULT_CLUTCH_ELECTRICITY_THRESHOLD, LiveAgentOwnershipV1,
    MAX_CUSTOM_CALLSIGN_SCALARS, PrivateCallsignRecordV1, ServiceBadgeReplayContextV1,
    ServiceBadgeV1, ServiceRecordAudienceV1, SettledServiceFactV1, callsign_storage_key,
    derive_service_badges_from_domain_events, record_settled_service_fact,
    sanitize_custom_callsign,
};
pub use factory_quote::{BuiltinFactoryStartPreview, NativeBuiltinFactoryQuote};
pub(crate) use industrial_completion::IndustrialCompletionGuard;
pub use industrial_control::ResolvedAgentOwnerV1;
pub use logistics::{DIRECT_COLOCATED_QUOTE_PATH_PREFIX, LogisticsTransferQuote};
pub use logistics_sla_metrics::LogisticsSlaMetrics;
pub use product_validation_quote::ProductValidationQuote;
pub use recipe_quote::{
    BatchPreset, BuiltinRecipeDownstreamAffordability, BuiltinRecipePresetOptionQuote,
    BuiltinRecipeStartPreview, FactoryDurabilityStepEvaluation, FactoryDurabilityTier,
    NativeBuiltinRecipeLiquidityQuote, NativeBuiltinRecipeQuote,
    build_world_paced_builtin_recipe_plan, build_world_preset_builtin_recipe_plan,
    evaluate_world_downstream_affordability, evaluate_world_factory_durability_for_recipe,
    resolve_world_liquidity_preset_pacing_params, resolve_world_recipe_pacing_params,
};
pub use subsurface_mask::{
    M4_REGIONAL_SUPPLY_RECOGNITION_STATE_KEY, M4_SUBSURFACE_DISCOVERY_STATE_KEY,
    RegionalSupplyDownstreamUseInputV1, RegionalSupplyRecognitionLedgerV1,
    RegionalSupplyRecognitionReceiptV1, SUBSURFACE_HIDDEN_ORACLE_FIELDS,
    SubsurfaceDiscoveryOutcomeV1, SubsurfaceDiscoveryRegistryV1, SubsurfaceDiscoveryRuleVersionV1,
    SubsurfaceDiscoverySlotV1, SubsurfaceDiscoveryTriggerKindV1, SubsurfaceMaskedRecipeQuoteV1,
    SubsurfacePocketRevealedV1, SubsurfacePublicMaskV1, SubsurfaceRevealedSummaryV1,
    SubsurfaceRewardTierV1, derive_subsurface_discovery_slot,
    sanitize_json_for_unrevealed_subsurface,
};
