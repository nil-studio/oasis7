//! Shared industrial settlement values; no authoritative World state.
pub use crate::world_action::{
    COLOCATED_DIRECT_HANDOFF_PROVENANCE_PREFIX, ColocatedHandoffProvenanceDisplay,
    ColocatedHandoffScopeV1, ColocatedTransferReceiptViewV1, HandoffMode,
    STARTER_CAUSAL_DEFAULT_IRON_INGOT_DELTA, STARTER_CAUSAL_HANDOFF_PROFILE_ID,
    STARTER_CAUSAL_IRON_INGOT_DELTA_MAX, STARTER_CAUSAL_IRON_INGOT_DELTA_MIN,
    STARTER_LEGACY_ASSEMBLER_SITE_IRON_INGOT_SEED, STARTER_LEGACY_BUILDER_IRON_INGOT_SEED,
    StarterBootstrapLedgerMode, StarterCausalLedgerSeedPlanV1,
    decode_colocated_handoff_provenance_tag, encode_colocated_handoff_provenance_tag,
    is_colocated_handoff_provenance_tag,
};
use oasis7_wasm_abi::MaterialStack;
use serde::{Deserialize, Serialize};

/// Actual verified recipe commitment retained with the first settlement.
/// Older jobs keep this absent; this is neither a quote nor a cash charge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StarterIndustrialSettlementSummaryV1 {
    pub requester_agent_id: String,
    pub accepted_batches: u32,
    pub consume: Vec<MaterialStack>,
    pub power_required: i64,
    pub produce: Vec<MaterialStack>,
}
