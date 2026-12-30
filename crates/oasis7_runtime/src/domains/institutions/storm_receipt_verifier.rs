//! Narrow Tier-2 read-only storm loss / emergency beacon receipt verification port and global
//! single-claim anti-double-claim lineage for `SC-32` Peacetime Co-op Institution #1
//! (**Storm Insurance Pool**, `inst.storm_insurance_pool.v1`; `DES-WR-SC32-V1` §10.3).
//!
//! Security invariants:
//! - Reads authoritative `CrisisInstanceV2` and `SiteBeaconFulfilledReceiptV1` directly from
//!   `WorldState.spatial_beacon_registry()` (`M4_SPATIAL_BEACON_STATE_KEY`); zero new `WorldState`
//!   or `Snapshot` top-level fields.
//! - Enforces strict storm emergency relief window membership via
//!   `evaluate_beacon_storm_emergency_relief_v1(receipt.fulfilled_at_tick, crisis)`.
//! - Enforces authenticated caller binding (`claimant_agent_id == authenticated_caller_agent_id`)
//!   and authentic receipt party membership (`taker_agent_id` or `maker_owner_id`).
//! - Caps `claimed_loss_amount` at `receipt.total_payment_settled` (`> 0`).
//! - Enforces global single-claim lineage across all insurance pool instances via kernel-owned
//!   `WorldState.module_states` key [`SC32_CONSUMED_STORM_CLAIM_RECEIPTS_KEY`].

use std::collections::{BTreeMap, BTreeSet};

use oasis7_world_state::spatial_beacon_conflict::SpatialBeaconRegistryV1;
use oasis7_world_state::spatial_storm_upside::evaluate_beacon_storm_emergency_relief_v1;
use oasis7_world_state::{InstitutionEscrowError, MAX_ESCROW_IDENTIFIER_BYTES, WorldState};
use serde::{Deserialize, Serialize};

use crate::util::to_canonical_cbor;

/// Effect kind emitted by `SC-32` storm insurance institution modules to verify an authoritative
/// storm emergency beacon receipt and consume its global single-claim lineage atomically.
pub const EFFECT_KIND_STORM_RECEIPT_VERIFY_V1: &str = "storm.receipt_verify.v1";

/// Kernel-owned `WorldState.module_states` key recording globally consumed storm claim receipts
/// (`receipt_id -> execution_receipt_id`). Reserved against user module instance collisions in
/// `pilot_gate::resolve_sc32_command_target`.
pub const SC32_CONSUMED_STORM_CLAIM_RECEIPTS_KEY: &str = "sc32.consumed_storm_claim_receipts.v1";

/// Maximum `storm.receipt_verify.v1` effect intents permitted in a single institution command.
pub const MAX_STORM_RECEIPT_VERIFY_INTENTS_PER_COMMAND: usize = 8;

/// Maximum globally consumed storm claim receipt lineage records retained in the kernel ledger.
pub const MAX_CONSUMED_STORM_CLAIM_RECEIPTS: usize = 65_536;

/// Prefix applied by `execute_fulfill_site_beacon` when constructing authoritative `receipt_id`.
const SITE_BEACON_FULFILLED_RECEIPT_PREFIX: &str = "site-beacon-fulfilled:";

/// Maximum `receipt_id` byte length preserving full 256-byte `request_id` plus prefix overhead.
pub const MAX_STORM_RECEIPT_ID_BYTES: usize =
    MAX_ESCROW_IDENTIFIER_BYTES + SITE_BEACON_FULFILLED_RECEIPT_PREFIX.len();

/// Reason token embedded in errors when a storm receipt fails verification or was already claimed.
pub const REASON_STORM_RECEIPT_INVALID: &str = "storm_receipt_invalid";
pub const REASON_STORM_RECEIPT_ALREADY_CONSUMED: &str = "storm_receipt_already_consumed";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StormReceiptVerifyEffectIntentV1 {
    pub instance_id: String,
    pub crisis_id: String,
    pub receipt_request_id: String,
    pub receipt_id: String,
    pub claimant_agent_id: String,
    pub claimed_loss_amount: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_site_id: Option<String>,
    pub cap_slot: String,
}

impl StormReceiptVerifyEffectIntentV1 {
    pub fn validate(&self) -> Result<(), InstitutionEscrowError> {
        for (field, val, max_len) in [
            (
                "instance_id",
                self.instance_id.as_str(),
                MAX_ESCROW_IDENTIFIER_BYTES,
            ),
            (
                "crisis_id",
                self.crisis_id.as_str(),
                MAX_ESCROW_IDENTIFIER_BYTES,
            ),
            (
                "receipt_request_id",
                self.receipt_request_id.as_str(),
                MAX_ESCROW_IDENTIFIER_BYTES,
            ),
            (
                "receipt_id",
                self.receipt_id.as_str(),
                MAX_STORM_RECEIPT_ID_BYTES,
            ),
            (
                "claimant_agent_id",
                self.claimant_agent_id.as_str(),
                MAX_ESCROW_IDENTIFIER_BYTES,
            ),
            (
                "cap_slot",
                self.cap_slot.as_str(),
                MAX_ESCROW_IDENTIFIER_BYTES,
            ),
        ] {
            if val.is_empty() || val.trim() != val || val.len() > max_len {
                return Err(InstitutionEscrowError::invalid_field(
                    field,
                    REASON_STORM_RECEIPT_INVALID,
                ));
            }
        }
        if let Some(site_id) = self.expected_site_id.as_deref()
            && (site_id.is_empty()
                || site_id.trim() != site_id
                || site_id.len() > MAX_ESCROW_IDENTIFIER_BYTES)
        {
            return Err(InstitutionEscrowError::invalid_field(
                "expected_site_id",
                REASON_STORM_RECEIPT_INVALID,
            ));
        }
        if self.claimed_loss_amount <= 0 {
            return Err(InstitutionEscrowError::invalid_field(
                "claimed_loss_amount",
                REASON_STORM_RECEIPT_INVALID,
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsumedStormClaimReceiptsLedgerV1 {
    #[serde(default)]
    pub consumed_by_receipt_id: BTreeMap<String, String>,
}

impl ConsumedStormClaimReceiptsLedgerV1 {
    pub fn decode_from_world_state(state: &WorldState) -> Result<Self, InstitutionEscrowError> {
        match state
            .module_states
            .get(SC32_CONSUMED_STORM_CLAIM_RECEIPTS_KEY)
        {
            None => Ok(Self::default()),
            Some(bytes) if bytes.is_empty() => Ok(Self::default()),
            Some(bytes) => serde_cbor::from_slice(bytes).map_err(|err| {
                InstitutionEscrowError::codec(format!("decode consumed storm receipts: {err}"))
            }),
        }
    }

    pub fn encode_canonical_cbor(&self) -> Result<Vec<u8>, InstitutionEscrowError> {
        to_canonical_cbor(self).map_err(|err| {
            InstitutionEscrowError::codec(format!("encode consumed storm receipts: {err:?}"))
        })
    }
}

pub struct KernelStormReceiptVerifier;

impl KernelStormReceiptVerifier {
    /// Verifies every `storm.receipt_verify.v1` intent against authoritative `SpatialBeaconRegistryV1`
    /// state and global single-claim lineage, returning canonical CBOR bytes for
    /// [`SC32_CONSUMED_STORM_CLAIM_RECEIPTS_KEY`] to stage atomically via `ModuleStateUpdated`.
    pub fn verify_and_encode_consumption(
        state: &WorldState,
        target_instance_id: &str,
        authenticated_caller_agent_id: &str,
        execution_receipt_id: &str,
        intents: &[StormReceiptVerifyEffectIntentV1],
    ) -> Result<Vec<u8>, InstitutionEscrowError> {
        if intents.is_empty() {
            return Err(InstitutionEscrowError::invalid_field(
                "storm_receipt_intents",
                "empty",
            ));
        }
        if intents.len() > MAX_STORM_RECEIPT_VERIFY_INTENTS_PER_COMMAND {
            return Err(InstitutionEscrowError::capacity(
                "MAX_STORM_RECEIPT_VERIFY_INTENTS_PER_COMMAND",
            ));
        }

        let registry: SpatialBeaconRegistryV1 = state.spatial_beacon_registry().map_err(|err| {
            InstitutionEscrowError::codec(format!("spatial_beacon_registry: {err:?}"))
        })?;
        let mut ledger = ConsumedStormClaimReceiptsLedgerV1::decode_from_world_state(state)?;
        let mut batch_seen_receipts = BTreeSet::new();

        for intent in intents {
            intent.validate()?;
            if intent.instance_id != target_instance_id {
                return Err(InstitutionEscrowError::target_mismatch(
                    "storm receipt intent target",
                ));
            }
            if intent.claimant_agent_id != authenticated_caller_agent_id {
                return Err(InstitutionEscrowError::unauthorized(
                    "storm claim claimant mismatches authenticated caller",
                ));
            }
            let crisis = registry
                .spatial_crises_v2
                .get(&intent.crisis_id)
                .ok_or_else(|| {
                    InstitutionEscrowError::invalid_field(
                        "crisis_id",
                        format!("{REASON_STORM_RECEIPT_INVALID}: unknown crisis"),
                    )
                })?;
            let receipt = registry
                .fulfill_receipts_by_request
                .get(&intent.receipt_request_id)
                .ok_or_else(|| {
                    InstitutionEscrowError::invalid_field(
                        "receipt_request_id",
                        format!("{REASON_STORM_RECEIPT_INVALID}: unknown beacon receipt"),
                    )
                })?;
            if receipt.receipt_id != intent.receipt_id {
                return Err(InstitutionEscrowError::invalid_field(
                    "receipt_id",
                    format!("{REASON_STORM_RECEIPT_INVALID}: receipt_id mismatch"),
                ));
            }
            if !evaluate_beacon_storm_emergency_relief_v1(receipt.fulfilled_at_tick, crisis) {
                return Err(InstitutionEscrowError::invalid_field(
                    "fulfilled_at_tick",
                    format!("{REASON_STORM_RECEIPT_INVALID}: receipt outside storm active window"),
                ));
            }
            if receipt.taker_agent_id != authenticated_caller_agent_id
                && receipt.maker_owner_id != authenticated_caller_agent_id
            {
                return Err(InstitutionEscrowError::unauthorized(format!(
                    "{REASON_STORM_RECEIPT_INVALID}: caller is not a party to beacon receipt"
                )));
            }
            if let Some(expected_site) = intent.expected_site_id.as_deref()
                && receipt.site_id != expected_site
            {
                return Err(InstitutionEscrowError::invalid_field(
                    "expected_site_id",
                    format!("{REASON_STORM_RECEIPT_INVALID}: receipt site mismatch"),
                ));
            }
            if intent.claimed_loss_amount > receipt.total_payment_settled {
                return Err(InstitutionEscrowError::invalid_field(
                    "claimed_loss_amount",
                    format!(
                        "{REASON_STORM_RECEIPT_INVALID}: claimed_loss_amount exceeds authoritative total_payment_settled"
                    ),
                ));
            }
            if ledger
                .consumed_by_receipt_id
                .contains_key(&intent.receipt_id)
                || !batch_seen_receipts.insert(intent.receipt_id.clone())
            {
                return Err(InstitutionEscrowError::idempotency_conflict(format!(
                    "{REASON_STORM_RECEIPT_ALREADY_CONSUMED}: receipt `{}` already claimed",
                    intent.receipt_id
                )));
            }
            if ledger.consumed_by_receipt_id.len().saturating_add(1)
                > MAX_CONSUMED_STORM_CLAIM_RECEIPTS
            {
                return Err(InstitutionEscrowError::capacity(
                    "MAX_CONSUMED_STORM_CLAIM_RECEIPTS",
                ));
            }
            ledger
                .consumed_by_receipt_id
                .insert(intent.receipt_id.clone(), execution_receipt_id.to_string());
        }

        ledger.encode_canonical_cbor()
    }
}

pub(crate) fn claimer_owns_source_ledger(
    state: &crate::WorldState,
    from_ledger: &oasis7_agent_api::world_action::MaterialLedgerId,
    claimer: &str,
) -> bool {
    use oasis7_agent_api::world_action::MaterialLedgerId;
    match from_ledger {
        MaterialLedgerId::Agent(id) => id == claimer,
        MaterialLedgerId::Site(site) => state.factory_site_authorities.get(site).is_some_and(|a| {
            a.site_id == *site && a.authority_revision > 0 && a.owner_agent_id == claimer
        }),
        MaterialLedgerId::Factory(fid) => {
            state
                .factories
                .get(fid)
                .is_some_and(|f| f.factory_id == *fid && f.builder_agent_id == claimer)
                || state
                    .factory_recycle_receipts
                    .get(fid)
                    .is_some_and(|r| r.factory_id == *fid && r.operator_agent_id == claimer)
        }
        MaterialLedgerId::World => false,
    }
}

pub(crate) fn resolve_facility_destination_ledger(
    state: &crate::WorldState,
    facility_id: &str,
) -> Option<oasis7_agent_api::world_action::MaterialLedgerId> {
    use oasis7_agent_api::world_action::MaterialLedgerId;
    if facility_id.is_empty() || facility_id.trim() != facility_id {
        return None;
    }
    if let Some(id) = facility_id.strip_prefix("factory:") {
        return (!id.is_empty() && id.trim() == id)
            .then(|| MaterialLedgerId::Factory(id.to_string()));
    }
    if let Some(id) = facility_id.strip_prefix("site:") {
        return (!id.is_empty() && id.trim() == id).then(|| MaterialLedgerId::Site(id.to_string()));
    }
    if facility_id.starts_with("agent:") || facility_id == "world" {
        return None;
    }
    let fac_led = MaterialLedgerId::Factory(facility_id.to_string());
    let site_led = MaterialLedgerId::Site(facility_id.to_string());
    let has_fac = state.factories.contains_key(facility_id)
        || state.retired_factory_ids.contains(facility_id)
        || state.factory_recycle_receipts.contains_key(facility_id)
        || state.material_ledgers.contains_key(&fac_led);
    let has_site = state.location_anchors.contains_key(facility_id)
        || state.factory_site_authorities.contains_key(facility_id)
        || state.material_ledgers.contains_key(&site_led);
    match (has_fac, has_site) {
        (true, false) => Some(fac_led),
        (false, true) => Some(site_led),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_agent_api::spatial_beacon::{
        CrisisInstanceV2, CrisisRuleModifier, EscrowBeaconSide, EscrowBeaconStatus,
        EscrowSettlementCurrency, M4_SPATIAL_BEACON_STATE_KEY, SiteBeaconFulfilledReceiptV1,
        SpatialCrisisAnchor,
    };
    use oasis7_agent_api::world_geometry::ChunkCoord;
    use oasis7_world_state::MaterialLedgerId;

    fn fixture_world_state_with_storm_receipt(fulfilled_at_tick: u64) -> WorldState {
        let mut registry = SpatialBeaconRegistryV1::default();
        let crisis = CrisisInstanceV2::new_checked(
            "storm-1",
            "radiation_storm",
            2,
            SpatialCrisisAnchor::Chunk(ChunkCoord { x: 1, y: 0, z: 0 }),
            5,
            5,
            10,
            25,
            CrisisRuleModifier::identity(),
            12,
        )
        .unwrap();
        registry
            .spatial_crises_v2
            .insert(crisis.crisis_id.clone(), crisis);
        let receipt = SiteBeaconFulfilledReceiptV1 {
            receipt_id: "rcpt-beacon-1".into(),
            request_id: "req-beacon-1".into(),
            beacon_id: "beacon-1".into(),
            site_id: "site-alpha".into(),
            location_id: "loc-alpha".into(),
            maker_owner_id: "bob".into(),
            taker_agent_id: "alice".into(),
            taker_material_ledger: MaterialLedgerId::agent("alice"),
            side: EscrowBeaconSide::SellMaterial,
            material_kind: "iron_ingot".into(),
            filled_qty: 10,
            settlement_currency: EscrowSettlementCurrency::Electricity,
            unit_price_electricity_or_oc: 25,
            total_payment_settled: 250,
            previous_revision: 1,
            new_revision: 2,
            remaining_qty_after: 0,
            locked_escrow_balance_after: 0,
            slot_status_after: EscrowBeaconStatus::Closed,
            conflict_exposure_enrolled: false,
            fulfilled_at_tick,
        };
        registry
            .fulfill_receipts_by_request
            .insert(receipt.request_id.clone(), receipt);

        let mut state = WorldState::default();
        state.module_states.insert(
            M4_SPATIAL_BEACON_STATE_KEY.to_string(),
            registry.encode_bytes(),
        );
        state
    }

    fn base_intent() -> StormReceiptVerifyEffectIntentV1 {
        StormReceiptVerifyEffectIntentV1 {
            instance_id: "inst-storm-a".into(),
            crisis_id: "storm-1".into(),
            receipt_request_id: "req-beacon-1".into(),
            receipt_id: "rcpt-beacon-1".into(),
            claimant_agent_id: "alice".into(),
            claimed_loss_amount: 200,
            expected_site_id: Some("site-alpha".into()),
            cap_slot: "storm_receipt_verify_slot".into(),
        }
    }

    #[test]
    fn valid_storm_receipt_verifies_and_blocks_global_double_claim() {
        let mut state = fixture_world_state_with_storm_receipt(15);
        let encoded = KernelStormReceiptVerifier::verify_and_encode_consumption(
            &state,
            "inst-storm-a",
            "alice",
            "exec-rcpt-1",
            &[base_intent()],
        )
        .expect("valid storm-window receipt must verify");

        state
            .module_states
            .insert(SC32_CONSUMED_STORM_CLAIM_RECEIPTS_KEY.to_string(), encoded);

        // Even a different insurance pool instance cannot re-claim the same authoritative receipt.
        let mut other_inst = base_intent();
        other_inst.instance_id = "inst-storm-b".into();
        let err = KernelStormReceiptVerifier::verify_and_encode_consumption(
            &state,
            "inst-storm-b",
            "alice",
            "exec-rcpt-2",
            &[other_inst],
        )
        .unwrap_err();
        assert!(
            err.to_string()
                .contains(REASON_STORM_RECEIPT_ALREADY_CONSUMED),
            "unexpected err: {err}"
        );
    }

    #[test]
    fn rejects_out_of_window_forged_wrong_party_site_mismatch_and_overclaim() {
        // Out of storm active window [10, 25): tick 25 is exclusive end.
        let out_state = fixture_world_state_with_storm_receipt(25);
        let err = KernelStormReceiptVerifier::verify_and_encode_consumption(
            &out_state,
            "inst-storm-a",
            "alice",
            "exec-rcpt-out",
            &[base_intent()],
        )
        .unwrap_err();
        assert!(err.to_string().contains(REASON_STORM_RECEIPT_INVALID));

        let in_state = fixture_world_state_with_storm_receipt(15);
        // Forged / unknown receipt_id
        let mut forged = base_intent();
        forged.receipt_id = "rcpt-forged".into();
        assert!(
            KernelStormReceiptVerifier::verify_and_encode_consumption(
                &in_state,
                "inst-storm-a",
                "alice",
                "exec-rcpt-f",
                &[forged],
            )
            .is_err()
        );

        // Non-party caller ("carol" is neither taker "alice" nor maker "bob")
        let mut carol = base_intent();
        carol.claimant_agent_id = "carol".into();
        assert!(
            KernelStormReceiptVerifier::verify_and_encode_consumption(
                &in_state,
                "inst-storm-a",
                "carol",
                "exec-rcpt-c",
                &[carol],
            )
            .is_err()
        );

        // Site mismatch
        let mut wrong_site = base_intent();
        wrong_site.expected_site_id = Some("site-beta".into());
        assert!(
            KernelStormReceiptVerifier::verify_and_encode_consumption(
                &in_state,
                "inst-storm-a",
                "alice",
                "exec-rcpt-s",
                &[wrong_site],
            )
            .is_err()
        );

        // Inflated claim > total_payment_settled (250)
        let mut inflated = base_intent();
        inflated.claimed_loss_amount = 251;
        assert!(
            KernelStormReceiptVerifier::verify_and_encode_consumption(
                &in_state,
                "inst-storm-a",
                "alice",
                "exec-rcpt-i",
                &[inflated],
            )
            .is_err()
        );
    }

    #[test]
    fn accepts_max_length_beacon_request_id_with_fulfilled_receipt_prefix() {
        let long_req_id = "r".repeat(MAX_ESCROW_IDENTIFIER_BYTES);
        let long_rcpt_id = format!("{SITE_BEACON_FULFILLED_RECEIPT_PREFIX}{long_req_id}");
        assert_eq!(long_rcpt_id.len(), MAX_STORM_RECEIPT_ID_BYTES);

        let mut state = fixture_world_state_with_storm_receipt(15);
        let mut registry = state.spatial_beacon_registry().unwrap();
        let mut receipt = registry
            .fulfill_receipts_by_request
            .remove("req-beacon-1")
            .unwrap();
        receipt.request_id = long_req_id.clone();
        receipt.receipt_id = long_rcpt_id.clone();
        registry
            .fulfill_receipts_by_request
            .insert(long_req_id.clone(), receipt);
        state.module_states.insert(
            M4_SPATIAL_BEACON_STATE_KEY.to_string(),
            registry.encode_bytes(),
        );

        let mut intent = base_intent();
        intent.receipt_request_id = long_req_id;
        intent.receipt_id = long_rcpt_id;
        assert!(
            KernelStormReceiptVerifier::verify_and_encode_consumption(
                &state,
                "inst-storm-a",
                "alice",
                "exec-rcpt-long",
                &[intent],
            )
            .is_ok()
        );
    }
}
