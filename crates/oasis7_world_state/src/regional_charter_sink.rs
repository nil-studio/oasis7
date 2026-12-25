//! Rule-gated minimal rotating regional charter contract sink (`#10877`).
//!
//! Ensures production alone never decrements `remaining_qty`; only an explicit
//! colocated matching settlement debits `accepted_qty = min(deliver_qty, remaining_qty)`,
//! preserves surplus inventory in the site warehouse, records consumption totals in
//! an auditable sink ledger, and awards bounded per-epoch `agent_acquisition`
//! contextual reputation credit with replay-idempotent `request_id` deduplication.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use oasis7_agent_api::phase3_midgame_economy::Phase3MidgameRuleModeV1;
use serde::{Deserialize, Serialize};

/// Canonical `WorldState::module_states` key storing [`RegionalCharterLedgerStateV1`].
pub const M4_REGIONAL_CHARTER_SINK_STATE_KEY: &str = "m4.regional_charter_sink.v1";

/// Rotating pool of industrial materials eligible for regional charter demand slots.
pub const REGIONAL_CHARTER_DEMAND_MATERIALS: &[&str] = &[
    "alloy_plate",
    "gear",
    "control_chip",
    "motor_mk1",
    "sensor_pack",
];

/// Inclusive minimum target quantity for a derived charter slot.
pub const REGIONAL_CHARTER_MIN_TARGET_QTY: u64 = 4;

/// Inclusive maximum target quantity for a derived charter slot.
pub const REGIONAL_CHARTER_MAX_TARGET_QTY: u64 = 12;

/// Default contextual reputation credit awarded per accepted unit.
pub const REGIONAL_CHARTER_DEFAULT_REPUTATION_CREDIT_PER_UNIT: u32 = 2;

/// Contextual reputation domain credited by settled charter deliveries.
pub const REGIONAL_CHARTER_REPUTATION_DOMAIN: &str = "agent_acquisition";

/// Lane progression status reported once an owner settles at least one charter contract.
pub const CHARTER_LANE_STATUS_VERIFIED: &str = "verified_charter_contribution";

/// Default lane progression status before any settled charter delivery.
pub const CHARTER_LANE_STATUS_UNVERIFIED: &str = "unverified";

/// Active public charter procurement demand slot for one `(region_id, charter_epoch)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionalCharterDemandSlotV1 {
    pub charter_id: String,
    pub region_id: String,
    pub charter_epoch: u64,
    pub demanded_material: String,
    pub target_qty: u64,
    pub matched_qty: u64,
    pub remaining_qty: u64,
    pub expires_at_tick: u64,
    pub reputation_credit_per_unit: u32,
}

/// Read-only snapshot preview of fulfilling a regional charter slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionalCharterFulfillmentPreviewV1 {
    pub target_qty: u64,
    pub remaining_qty: u64,
    pub caller_colocated_available_qty: u64,
    pub fillable_qty: u64,
    pub surplus_preserved_qty: u64,
    pub expires_at_tick: u64,
}

/// Deterministic settlement receipt emitted for one explicit charter fulfillment request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionalCharterFulfillmentReceiptV1 {
    pub request_id: String,
    pub charter_id: String,
    pub owner_id: String,
    pub site_id: String,
    pub demanded_material: String,
    pub requested_qty: u64,
    pub accepted_qty: u64,
    pub surplus_preserved_qty: u64,
    pub remaining_qty_after: u64,
    pub settled_at_tick: u64,
    pub reputation_credit_awarded: u32,
    pub reputation_domain: String,
}

/// Deterministic rejection errors for charter fulfillment and preview operations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "error", rename_all = "snake_case")]
pub enum RegionalCharterFulfillmentError {
    LegacyDisabled,
    CharterNotFound {
        charter_id: String,
    },
    CharterExpired {
        charter_id: String,
        current_tick: u64,
        expires_at_tick: u64,
    },
    ZeroDeliveryQty,
    NotColocated,
    InsufficientInventory {
        material: String,
        requested: u64,
        available: u64,
    },
    CharterAlreadySatisfied {
        charter_id: String,
    },
}

impl fmt::Display for RegionalCharterFulfillmentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LegacyDisabled => {
                write!(f, "regional charter sink is disabled under legacy mode")
            }
            Self::CharterNotFound { charter_id } => {
                write!(f, "regional charter slot not found: {charter_id}")
            }
            Self::CharterExpired {
                charter_id,
                current_tick,
                expires_at_tick,
            } => write!(
                f,
                "regional charter {charter_id} expired at tick {expires_at_tick} (current {current_tick})"
            ),
            Self::ZeroDeliveryQty => {
                write!(f, "charter delivery quantity must be greater than zero")
            }
            Self::NotColocated => {
                write!(f, "caller is not colocated with the charter delivery site")
            }
            Self::InsufficientInventory {
                material,
                requested,
                available,
            } => write!(
                f,
                "insufficient site inventory for {material}: requested {requested}, available {available}"
            ),
            Self::CharterAlreadySatisfied { charter_id } => {
                write!(f, "regional charter {charter_id} is already satisfied")
            }
        }
    }
}

impl std::error::Error for RegionalCharterFulfillmentError {}

/// Deterministically derives a regional charter demand slot from seed, region, epoch, and rule version.
pub fn derive_regional_charter_slot_v1(
    world_seed: &[u8],
    region_id: &str,
    charter_epoch: u64,
    epoch_start_tick: u64,
    epoch_duration_ticks: u64,
    rule_version: u32,
) -> RegionalCharterDemandSlotV1 {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"oasis7.m4.regional_charter_slot.v1:");
    hasher.update(&rule_version.to_le_bytes());
    hasher.update(b":");
    hasher.update(world_seed);
    hasher.update(b":");
    hasher.update(region_id.as_bytes());
    hasher.update(b":");
    hasher.update(&charter_epoch.to_le_bytes());
    let digest = hasher.finalize();
    let bytes = digest.as_bytes();

    let mut material_word = [0u8; 8];
    material_word.copy_from_slice(&bytes[0..8]);
    let material_idx =
        (u64::from_le_bytes(material_word) as usize) % REGIONAL_CHARTER_DEMAND_MATERIALS.len();
    let demanded_material = REGIONAL_CHARTER_DEMAND_MATERIALS[material_idx].to_string();

    let mut qty_word = [0u8; 8];
    qty_word.copy_from_slice(&bytes[8..16]);
    let span = REGIONAL_CHARTER_MAX_TARGET_QTY - REGIONAL_CHARTER_MIN_TARGET_QTY + 1;
    let target_qty = REGIONAL_CHARTER_MIN_TARGET_QTY + (u64::from_le_bytes(qty_word) % span);

    let charter_id = format!("charter:{region_id}:e{charter_epoch}:v{rule_version}");
    let expires_at_tick = epoch_start_tick.saturating_add(epoch_duration_ticks);

    RegionalCharterDemandSlotV1 {
        charter_id,
        region_id: region_id.to_string(),
        charter_epoch,
        demanded_material,
        target_qty,
        matched_qty: 0,
        remaining_qty: target_qty,
        expires_at_tick,
        reputation_credit_per_unit: REGIONAL_CHARTER_DEFAULT_REPUTATION_CREDIT_PER_UNIT,
    }
}

/// Deterministic ledger tracking rotating charter slots, receipts, sink totals,
/// and per-epoch capped `agent_acquisition` contextual reputation credits.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionalCharterLedgerStateV1 {
    #[serde(default)]
    pub mode: Phase3MidgameRuleModeV1,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub slots: BTreeMap<String, RegionalCharterDemandSlotV1>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fulfillment_receipts: BTreeMap<String, RegionalCharterFulfillmentReceiptV1>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub charter_consumption_sink_totals: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub reputation_credit_by_owner: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub rewarded_charter_owners: BTreeSet<(String, String)>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub settled_owners: BTreeSet<String>,
}

impl RegionalCharterLedgerStateV1 {
    /// Creates a new ledger configured with `mode`.
    pub fn new(mode: Phase3MidgameRuleModeV1) -> Self {
        Self {
            mode,
            ..Self::default()
        }
    }

    /// Registers or replaces a charter slot keyed by its `charter_id`.
    pub fn register_slot(&mut self, slot: RegionalCharterDemandSlotV1) {
        self.slots.insert(slot.charter_id.clone(), slot);
    }

    /// Performs a read-only preview of fulfilling `charter_id` at a single snapshot cut.
    ///
    /// Mutates zero state.
    pub fn preview_regional_charter_fulfillment(
        &self,
        charter_id: &str,
        caller_colocated_available_qty: u64,
    ) -> Result<RegionalCharterFulfillmentPreviewV1, RegionalCharterFulfillmentError> {
        let slot = self.slots.get(charter_id).ok_or_else(|| {
            RegionalCharterFulfillmentError::CharterNotFound {
                charter_id: charter_id.to_string(),
            }
        })?;
        let fillable_qty = caller_colocated_available_qty.min(slot.remaining_qty);
        let surplus_preserved_qty = caller_colocated_available_qty.saturating_sub(fillable_qty);
        Ok(RegionalCharterFulfillmentPreviewV1 {
            target_qty: slot.target_qty,
            remaining_qty: slot.remaining_qty,
            caller_colocated_available_qty,
            fillable_qty,
            surplus_preserved_qty,
            expires_at_tick: slot.expires_at_tick,
        })
    }

    /// Explicitly settles a colocated charter delivery request.
    ///
    /// Guarantees:
    /// - Replay of an already-settled `request_id` returns the exact prior receipt without
    ///   double-debiting inventory or double-crediting reputation.
    /// - Only `accepted_qty = deliver_qty.min(remaining_qty)` is debited from `site_inventory`;
    ///   any surplus remains untouched in `site_inventory`.
    /// - Once `remaining_qty == 0`, further deliveries return `CharterAlreadySatisfied`.
    /// - Contextual `agent_acquisition` reputation credit is capped once per `(charter_id, owner_id)`.
    #[allow(clippy::too_many_arguments)]
    pub fn fulfill_regional_charter_v1(
        &mut self,
        request_id: &str,
        charter_id: &str,
        owner_id: &str,
        site_id: &str,
        site_inventory: &mut BTreeMap<String, u64>,
        is_colocated: bool,
        deliver_qty: u64,
        current_tick: u64,
    ) -> Result<RegionalCharterFulfillmentReceiptV1, RegionalCharterFulfillmentError> {
        if !self.mode.is_active() {
            return Err(RegionalCharterFulfillmentError::LegacyDisabled);
        }
        if let Some(existing) = self.fulfillment_receipts.get(request_id) {
            return Ok(existing.clone());
        }
        if deliver_qty == 0 {
            return Err(RegionalCharterFulfillmentError::ZeroDeliveryQty);
        }
        if !is_colocated {
            return Err(RegionalCharterFulfillmentError::NotColocated);
        }

        let slot = self.slots.get_mut(charter_id).ok_or_else(|| {
            RegionalCharterFulfillmentError::CharterNotFound {
                charter_id: charter_id.to_string(),
            }
        })?;

        if current_tick >= slot.expires_at_tick {
            return Err(RegionalCharterFulfillmentError::CharterExpired {
                charter_id: slot.charter_id.clone(),
                current_tick,
                expires_at_tick: slot.expires_at_tick,
            });
        }
        if slot.remaining_qty == 0 {
            return Err(RegionalCharterFulfillmentError::CharterAlreadySatisfied {
                charter_id: slot.charter_id.clone(),
            });
        }

        let available = site_inventory
            .get(&slot.demanded_material)
            .copied()
            .unwrap_or(0);
        if available < deliver_qty {
            return Err(RegionalCharterFulfillmentError::InsufficientInventory {
                material: slot.demanded_material.clone(),
                requested: deliver_qty,
                available,
            });
        }

        let accepted_qty = deliver_qty.min(slot.remaining_qty);
        let surplus_preserved_qty = deliver_qty.saturating_sub(accepted_qty);

        if let Some(balance) = site_inventory.get_mut(&slot.demanded_material) {
            *balance = balance.saturating_sub(accepted_qty);
        }
        slot.matched_qty = slot.matched_qty.saturating_add(accepted_qty);
        slot.remaining_qty = slot.remaining_qty.saturating_sub(accepted_qty);

        *self
            .charter_consumption_sink_totals
            .entry(slot.demanded_material.clone())
            .or_insert(0) += accepted_qty;

        let reward_key = (slot.charter_id.clone(), owner_id.to_string());
        let reputation_credit_awarded = if self.rewarded_charter_owners.insert(reward_key) {
            let credit = accepted_qty.saturating_mul(u64::from(slot.reputation_credit_per_unit));
            *self
                .reputation_credit_by_owner
                .entry(owner_id.to_string())
                .or_insert(0) += credit;
            u32::try_from(credit).unwrap_or(u32::MAX)
        } else {
            0
        };

        self.settled_owners.insert(owner_id.to_string());

        let receipt = RegionalCharterFulfillmentReceiptV1 {
            request_id: request_id.to_string(),
            charter_id: slot.charter_id.clone(),
            owner_id: owner_id.to_string(),
            site_id: site_id.to_string(),
            demanded_material: slot.demanded_material.clone(),
            requested_qty: deliver_qty,
            accepted_qty,
            surplus_preserved_qty,
            remaining_qty_after: slot.remaining_qty,
            settled_at_tick: current_tick,
            reputation_credit_awarded,
            reputation_domain: REGIONAL_CHARTER_REPUTATION_DOMAIN.to_string(),
        };
        self.fulfillment_receipts
            .insert(request_id.to_string(), receipt.clone());
        Ok(receipt)
    }

    /// Classifies the lane progression status for `owner_id`.
    pub fn classify_charter_lane_progression_status(&self, owner_id: &str) -> &'static str {
        if self.settled_owners.contains(owner_id) {
            CHARTER_LANE_STATUS_VERIFIED
        } else {
            CHARTER_LANE_STATUS_UNVERIFIED
        }
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
mod tests;
