//! Finite public starter offers and durable, owner-bound claim receipts.
use super::MaterialLedgerId;
use crate::{FactoryProfileV1, MaterialStack};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const ORDINARY_STARTER_PROFILE_ID: &str = "ordinary-industrial-starter-v1";
pub const ORDINARY_STARTER_PROFILE_REVISION: u64 = 1;
pub const ORDINARY_STARTER_FACTORY_KIND: &str = "factory.smelter.mk1";
pub const ORDINARY_STARTER_RECIPE_ID: &str = "recipe.smelter.iron_ingot";
pub const ORDINARY_STARTER_MAX_SLOTS: usize = 128;
pub const ORDINARY_STARTER_RING_SLOTS: usize = 32;
pub const ORDINARY_STARTER_UNLOCK_THRESHOLD: usize = 4;
pub const ORDINARY_STARTER_PIONEER_LEASE_TICKS: u64 = 300;

/// Initialization selects existing authorities; a player cannot create a slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrdinaryStarterSlotInputV1 {
    pub slot_id: String,
    pub site_id: String,
    pub factory_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrdinaryStarterSlotV1 {
    pub slot_id: String,
    pub site_id: String,
    pub factory_id: String,
    pub location_id: String,
    pub location_anchor_revision: u64,
    pub site_authority_revision: u64,
    pub factory_profile: FactoryProfileV1,
    pub construction_power_revision: u64,
    pub construction_electricity: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrdinaryStarterOfferV1 {
    pub offer_id: String,
    pub revision: u64,
    pub world_binding: String,
    pub supplier_agent_id: String,
    pub profile_id: String,
    pub profile_revision: u64,
    pub factory_kind: String,
    pub recipe_id: String,
    pub input_batches: u32,
    /// One canonical build plus two complete recipe inputs, including maintenance.
    pub materials: BTreeMap<String, i64>,
    pub recipe_electricity: i64,
    /// Pins the actual canonical recipe and maintenance profiles used for the package.
    pub dependency_digest: String,
    pub slots: BTreeMap<String, OrdinaryStarterSlotV1>,
    pub published_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", deny_unknown_fields)]
pub enum OrdinaryStarterCommandV1 {
    /// Only a trusted initialization event with action_id zero may publish.
    Publish { offer: OrdinaryStarterOfferV1 },
    Claim {
        offer_id: String,
        offer_revision: u64,
        slot_id: String,
        offer_digest: String,
        owner_binding: String,
        owner_generation: u64,
    },
}

impl OrdinaryStarterCommandV1 {
    pub fn authority_scope(&self) -> String {
        match self {
            Self::Publish { offer } => offer.offer_id.clone(),
            Self::Claim { offer_id, .. } => offer_id.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrdinaryStarterClaimReceiptV1 {
    pub receipt_key: String,
    pub request_id: String,
    pub actor_id: String,
    pub command: OrdinaryStarterCommandV1,
    pub committed_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrdinaryStarterFirstProductionV1 {
    pub owner_binding: String,
    pub agent_id: String,
    pub site_id: String,
    pub factory_id: String,
    pub profile_id: String,
    pub profile_revision: u64,
    pub recipe_id: String,
    pub job_id: u64,
    pub settled_at: u64,
    pub output_ledger: MaterialLedgerId,
    pub accepted_batches: u32,
    pub consume: Vec<MaterialStack>,
    pub power_required: i64,
    pub produce: Vec<MaterialStack>,
    pub byproducts: Vec<MaterialStack>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrdinaryStarterClaimV1 {
    pub world_binding: String,
    pub owner_binding: String,
    pub owner_generation: u64,
    pub agent_id: String,
    pub offer_id: String,
    pub offer_revision: u64,
    pub offer_digest: String,
    pub slot_id: String,
    pub site_id: String,
    pub factory_id: String,
    pub location_id: String,
    pub profile_id: String,
    pub profile_revision: u64,
    pub recipe_id: String,
    pub materials: BTreeMap<String, i64>,
    pub electricity: i64,
    pub receipt: OrdinaryStarterClaimReceiptV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_until_tick: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reclaimed_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_production: Option<OrdinaryStarterFirstProductionV1>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct OrdinaryStarterStateV1 {
    pub offers: BTreeMap<String, OrdinaryStarterOfferV1>,
    /// Stable world/genesis + owner binding, independent of credential generation.
    pub claims: BTreeMap<String, OrdinaryStarterClaimV1>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrdinaryStarterOfferStatusV1 {
    pub offer: OrdinaryStarterOfferV1,
    pub offer_digest: String,
    pub available_slots: Vec<String>,
    pub supplier_materials: BTreeMap<String, i64>,
    pub supplier_electricity: i64,
    pub blocker: Option<String>,
    #[serde(default)]
    pub unlocked_ring: u32,
    #[serde(default)]
    pub total_rings: u32,
    #[serde(default)]
    pub pioneer_lease_ticks: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct OrdinaryStarterStatusV1 {
    pub world_binding: Option<String>,
    pub eligible: bool,
    pub blocker: Option<String>,
    pub owner_binding: Option<String>,
    pub owner_generation: Option<u64>,
    pub offers: BTreeMap<String, OrdinaryStarterOfferStatusV1>,
    pub claim: Option<OrdinaryStarterClaimV1>,
}

// dark: #11985 switches canonical frontier genesis and expansion onto per-ring offers in PR 2/3.
pub const ORDINARY_STARTER_INITIAL_RING: u32 = 1;

pub fn ordinary_starter_ring_offer_id(ring: u32) -> Option<String> {
    match ring {
        0 => None,
        1 => Some(ORDINARY_STARTER_PROFILE_ID.to_owned()),
        r => Some(format!("{ORDINARY_STARTER_PROFILE_ID}-ring-{r}")),
    }
}

pub fn ordinary_starter_offer_ring_index(offer_id: &str) -> Option<u32> {
    if offer_id == ORDINARY_STARTER_PROFILE_ID {
        return Some(1);
    }
    let suffix = offer_id
        .strip_prefix(ORDINARY_STARTER_PROFILE_ID)?
        .strip_prefix("-ring-")?;
    if suffix.is_empty() || suffix.starts_with('0') || !suffix.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    suffix.parse::<u32>().ok().filter(|&ring| ring >= 2)
}

pub fn ordinary_starter_ring_slot_range(ring: u32) -> Option<std::ops::RangeInclusive<usize>> {
    if ring == 0 {
        return None;
    }
    let zero_based = usize::try_from(ring - 1).ok()?;
    let start = zero_based
        .checked_mul(ORDINARY_STARTER_RING_SLOTS)?
        .checked_add(1)?;
    let end = start.checked_add(ORDINARY_STARTER_RING_SLOTS - 1)?;
    Some(start..=end)
}

pub fn ordinary_starter_unbounded_parcel_ring(slot_index: usize) -> Option<u32> {
    if slot_index == 0 {
        return None;
    }
    let zero_based = (slot_index - 1) / ORDINARY_STARTER_RING_SLOTS;
    u32::try_from(zero_based).ok()?.checked_add(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elastic_frontier_ring_offer_ids_and_unbounded_ranges_round_trip() {
        assert_eq!(ordinary_starter_ring_offer_id(0), None);
        assert_eq!(ordinary_starter_ring_slot_range(0), None);
        assert_eq!(ordinary_starter_unbounded_parcel_ring(0), None);

        assert_eq!(
            ordinary_starter_ring_offer_id(1).as_deref(),
            Some(ORDINARY_STARTER_PROFILE_ID)
        );
        assert_eq!(
            ordinary_starter_offer_ring_index(ORDINARY_STARTER_PROFILE_ID),
            Some(1)
        );
        assert_eq!(ordinary_starter_ring_slot_range(1), Some(1..=32));

        for ring in 2..=8 {
            let offer_id = ordinary_starter_ring_offer_id(ring).expect("ring offer id");
            assert_eq!(ordinary_starter_offer_ring_index(&offer_id), Some(ring));
            let range = ordinary_starter_ring_slot_range(ring).expect("slot range");
            assert_eq!(range.clone().count(), ORDINARY_STARTER_RING_SLOTS);
            assert_eq!(
                ordinary_starter_unbounded_parcel_ring(*range.start()),
                Some(ring)
            );
            assert_eq!(
                ordinary_starter_unbounded_parcel_ring(*range.end()),
                Some(ring)
            );
        }
        assert_eq!(ordinary_starter_ring_slot_range(5), Some(129..=160));
        for malformed in [
            "ordinary-industrial-starter-v1-ring-0",
            "ordinary-industrial-starter-v1-ring-1",
            "ordinary-industrial-starter-v1-ring-02",
            "ordinary-industrial-starter-v1-ring-",
            "custom-offer",
        ] {
            assert_eq!(ordinary_starter_offer_ring_index(malformed), None);
        }
    }
}
