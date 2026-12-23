//! Pure location/site authority, construction power profile, and validation/completion receipt records.

use oasis7_agent_api::{MaterialStack, ProductValidationDecision};
use serde::{Deserialize, Serialize};

use super::types::{ActionId, MaterialLedgerId, WorldEventId, WorldTime};

/// Current authority-bound factory build event contract. Version zero is
/// reserved for explicitly classified historical replay only.
pub const FACTORY_BUILD_STARTED_MODERN_VERSION: u8 = 1;

/// Runtime-owned identity for a location used by site and agent authority.
///
/// The registry is intentionally keyed by this exact `location_id`; physical
/// coordinates and caller-provided labels are not substitutes for an active
/// anchor.  The serde defaults keep older snapshots readable, while admission
/// still fails closed when a new authority update has no active anchor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LocationAnchorV1 {
    #[serde(default)]
    pub location_id: String,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub authority_revision: u64,
    #[serde(default)]
    pub effective_at: WorldTime,
}

/// Canonical location assignment for an agent that can participate in
/// location-bound runtime actions. `AgentState::pos` remains a physical
/// coordinate only and is not a location authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AgentLocationAuthorityV1 {
    #[serde(default)]
    pub agent_id: String,
    #[serde(default)]
    pub location_id: String,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub authority_revision: u64,
    #[serde(default)]
    pub effective_at: WorldTime,
}

/// Persisted site admission authority. The allowlist is normalized on update
/// so access checks and replay have one canonical order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct FactorySiteAuthorityV1 {
    #[serde(default)]
    pub site_id: String,
    #[serde(default)]
    pub location_id: String,
    #[serde(default)]
    pub owner_agent_id: String,
    #[serde(default)]
    pub authorized_agent_ids: Vec<String>,
    #[serde(default)]
    pub chunk_ready: bool,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub authority_revision: u64,
    #[serde(default)]
    pub registered_at: WorldTime,
}

pub use oasis7_agent_api::world_quote::FactoryConstructionPowerMode;

/// M4-governed construction electricity source. The map key is the exact
/// `factory_id` submitted by BuildFactory; callers cannot provide an amount.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct FactoryConstructionPowerProfileV1 {
    #[serde(default)]
    pub factory_id: String,
    #[serde(default)]
    pub factory_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_module_id: Option<String>,
    #[serde(default)]
    pub electricity_amount: i64,
    #[serde(default)]
    pub mode: FactoryConstructionPowerMode,
    #[serde(default)]
    pub authority_revision: u64,
    #[serde(default)]
    pub active: bool,
}

pub use oasis7_agent_api::world_quote::FactoryBuildPowerObligationV1;

/// Durable intent written before a product validation module call. If a
/// retry observes this intent without a settled receipt it must fail closed,
/// rather than invoke the module a second time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProductValidationAttemptV1 {
    #[serde(default)]
    pub job_id: ActionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_index: Option<u32>,
    #[serde(default)]
    pub requester_agent_id: String,
    #[serde(default)]
    pub module_id: String,
    #[serde(default = "default_receipt_material_stack")]
    pub stack: MaterialStack,
}

/// Durable receipt for a product-module decision.  The job and output index
/// bind a decision to one production commitment, allowing crash recovery to
/// reuse the decision without invoking a module again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProductValidationReceiptV1 {
    #[serde(default)]
    pub job_id: ActionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_index: Option<u32>,
    #[serde(default)]
    pub requester_agent_id: String,
    #[serde(default)]
    pub module_id: String,
    #[serde(default = "default_receipt_material_stack")]
    pub stack: MaterialStack,
    #[serde(default = "default_receipt_product_validation_decision")]
    pub decision: ProductValidationDecision,
    /// Structured module trap/invalid-output context, retained with the
    /// correlated rejection and blocker for replay/audit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_detail: Option<String>,
}

impl Default for ProductValidationReceiptV1 {
    fn default() -> Self {
        Self {
            job_id: 0,
            validation_index: None,
            requester_agent_id: String::new(),
            module_id: String::new(),
            stack: default_receipt_material_stack(),
            decision: default_receipt_product_validation_decision(),
            failure_detail: None,
        }
    }
}

fn default_receipt_material_stack() -> MaterialStack {
    MaterialStack::new(String::new(), 0)
}

fn default_receipt_product_validation_decision() -> ProductValidationDecision {
    ProductValidationDecision::rejected(String::new(), 0, false, Vec::new(), Vec::new())
}

/// Full replay identity for a settled recipe completion.  The legacy
/// settled-id set remains for old snapshots, while new completions persist
/// the payload needed to reject same-id tampering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RecipeCompletionReceiptV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub committed_recipe_origin: Option<crate::CommittedRecipeOrigin>,
    #[serde(default)]
    pub job_id: ActionId,
    #[serde(default)]
    pub requester_agent_id: String,
    #[serde(default)]
    pub factory_id: String,
    #[serde(default)]
    pub recipe_id: String,
    #[serde(default)]
    pub accepted_batches: u32,
    #[serde(default)]
    pub produce: Vec<MaterialStack>,
    #[serde(default)]
    pub byproducts: Vec<MaterialStack>,
    #[serde(default)]
    pub output_ledger: MaterialLedgerId,
    #[serde(default)]
    pub bottleneck_tags: Vec<String>,
    #[serde(default)]
    pub logistics_route_ids: Vec<String>,
    #[serde(default)]
    pub logistics_path_ids: Vec<String>,
}

/// Full replay identity for a retired factory event.  A tombstone alone is
/// insufficient to distinguish an exact duplicate from a conflicting event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct FactoryRecycleReceiptV1 {
    #[serde(default)]
    pub operator_agent_id: String,
    #[serde(default)]
    pub factory_id: String,
    #[serde(default)]
    pub recycle_ledger: MaterialLedgerId,
    #[serde(default)]
    pub recovered: Vec<MaterialStack>,
    #[serde(default)]
    pub durability_ppm: i64,
}

/// Durable high-water mark for product-validation event routing. Validation
/// events are generated in journal order, so a scalar cursor keeps recovery
/// metadata bounded independently from the number of events.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProductValidationDeliveryCursor {
    #[serde(default)]
    pub routed_through_event_id: WorldEventId,
    /// Era-aware bounded high-water mark; old snapshots default this era to 0.
    #[serde(default)]
    pub event_id_era: u64,
}

impl ProductValidationDeliveryCursor {
    pub fn has_routed(&self, event_id_era: u64, event_id: WorldEventId) -> bool {
        (self.event_id_era, self.routed_through_event_id) >= (event_id_era, event_id)
    }
    pub fn advance_to(&mut self, event_id_era: u64, event_id: WorldEventId) {
        if (event_id_era, event_id) > (self.event_id_era, self.routed_through_event_id) {
            self.event_id_era = event_id_era;
            self.routed_through_event_id = event_id;
        }
    }
}
