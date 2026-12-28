//! Replay-deterministic Wave P4-2 ledger for 6-slot `OperationalDoctrineCardV1`
//! (`owner_generation` isolation, `<= 384 B` card / `<= 4096 B` memory budget, zero cadence
//! privilege) and jury-free `2..=4` checkpoint `CorridorTemplateV1` auto-settlement (`#11109`).

use std::collections::{BTreeMap, BTreeSet};

use oasis7_agent_api::phase4_veteran_corridor_reputation::{
    CORRIDOR_RESOLUTION_MODE, CorridorCheckpointSettlementReceiptV1, CorridorCheckpointSpecV1,
    CorridorTailDispositionKindV1, CorridorTailExemptionFactsV1, CorridorTemplateV1,
    DoctrineCardStateV1, DoctrineOverrideOpV1, OperationalDoctrineCardV1,
    OperationalDoctrineKindV1, Phase4Wave2ContractErrorV1, Phase4Wave2RuleModeV1,
    VeteranMilestoneProvenancePlaqueV1, validate_corridor_template_v1, validate_doctrine_card_v1,
    validate_doctrine_deck_budget_v1,
};
use serde::{Deserialize, Serialize};

use crate::state::WorldState;

pub const M4_PHASE4_DOCTRINE_CORRIDOR_STATE_KEY: &str = "m4.phase4_doctrine_corridor.v1";

pub fn world_phase4_wave2_doctrine_corridor_mode(state: &WorldState) -> Phase4Wave2RuleModeV1 {
    state
        .module_states
        .get(M4_PHASE4_DOCTRINE_CORRIDOR_STATE_KEY)
        .and_then(|raw| serde_json::from_slice::<VeteranDoctrineAndCorridorLedgerV1>(raw).ok())
        .map(|l| l.mode)
        .unwrap_or_default()
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentDoctrineProfileV1 {
    pub current_owner_generation: u64,
    pub cards: BTreeMap<u8, OperationalDoctrineCardV1>,
    pub milestone_receipt_pool: BTreeMap<OperationalDoctrineKindV1, BTreeSet<String>>,
    #[serde(default)]
    pub doctrine_unlock_receipts: BTreeMap<String, (String, OperationalDoctrineCardV1)>,
    pub active_pending_request_ids: BTreeSet<String>,
    pub frozen_pending_requests_requiring_reconfirm: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnlockDoctrineCardInputV1 {
    pub request_id: String,
    pub agent_id: String,
    pub owner_generation: u64,
    pub slot_index: u8,
    pub doctrine_kind: OperationalDoctrineKindV1,
    pub trigger_receipt_refs: Vec<String>,
    pub preferred_posture: Option<String>,
    pub tradeoff_constraint: Option<String>,
    pub pinned: bool,
    pub existing_non_doctrine_memory_bytes: usize,
    pub unlocked_at_tick: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CorridorCheckpointLedgerStateV1 {
    pub spec: CorridorCheckpointSpecV1,
    pub delivered_ranges: Vec<(u64, u64)>,
    pub delivered_units: u64,
    #[serde(default)]
    pub last_delivery_tick: Option<u64>,
    pub remaining_price_hold_data: u64,
    pub remaining_collateral_hold_data: u64,
    pub tail_closed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CorridorInstanceRecordV1 {
    pub template: CorridorTemplateV1,
    pub activated_at_tick: u64,
    pub checkpoints: Vec<CorridorCheckpointLedgerStateV1>,
    pub paid_to_provider_total_data: u128,
    pub refunded_to_receiver_total_data: u128,
    pub released_to_provider_collateral_total_data: u128,
    pub compensated_to_receiver_collateral_total_data: u128,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CorridorActivationReceiptV1 {
    pub corridor_id: String,
    pub lineage_id: String,
    pub locked_receiver_price_data: u128,
    pub locked_provider_collateral_data: u128,
    pub locked_operational_fee_data: u64,
    pub locked_closure_fee_data: u64,
    pub activated_at_tick: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliverCorridorUnitsInputV1 {
    pub request_id: String,
    pub corridor_id: String,
    pub checkpoint_index: u8,
    pub unit_start: u64,
    pub unit_end: u64,
    pub delivered_at_tick: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CorridorDeliveryReceiptV1 {
    pub request_id: String,
    pub corridor_id: String,
    pub checkpoint_index: u8,
    pub unit_start: u64,
    pub unit_end: u64,
    pub paid_to_provider_data: u64,
    pub released_to_provider_collateral_data: u64,
    pub delivered_at_tick: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettleCorridorCheckpointTailInputV1 {
    pub request_id: String,
    pub corridor_id: String,
    pub checkpoint_index: u8,
    pub current_tick: u64,
    pub exemption_facts: CorridorTailExemptionFactsV1,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VeteranDoctrineAndCorridorLedgerV1 {
    pub mode: Phase4Wave2RuleModeV1,
    pub agent_doctrines: BTreeMap<String, AgentDoctrineProfileV1>,
    pub provenance_plaques: Vec<VeteranMilestoneProvenancePlaqueV1>,
    pub corridors: BTreeMap<String, CorridorInstanceRecordV1>,
    pub corridor_activation_receipts: BTreeMap<String, (String, CorridorActivationReceiptV1)>,
    pub corridor_delivery_receipts: BTreeMap<String, (String, CorridorDeliveryReceiptV1)>,
    pub corridor_tail_receipts: BTreeMap<String, (String, CorridorCheckpointSettlementReceiptV1)>,
}

impl VeteranDoctrineAndCorridorLedgerV1 {
    pub fn new_active() -> Self {
        Self {
            mode: Phase4Wave2RuleModeV1::ActiveV1,
            ..Self::default()
        }
    }

    pub fn record_agent_milestone_receipt_v1(
        &mut self,
        agent_id: &str,
        owner_generation: u64,
        doctrine_kind: OperationalDoctrineKindV1,
        receipt_id: &str,
    ) -> Result<(), Phase4Wave2ContractErrorV1> {
        if !self.mode.is_active() {
            return Err(Phase4Wave2ContractErrorV1::LegacyRuleModeDisabled);
        }
        if agent_id.trim().is_empty() || receipt_id.trim().is_empty() {
            return Err(Phase4Wave2ContractErrorV1::DoctrineMilestoneReceiptsInsufficient);
        }
        let prof = self
            .agent_doctrines
            .entry(agent_id.to_string())
            .or_insert_with(|| AgentDoctrineProfileV1 {
                current_owner_generation: owner_generation,
                ..Default::default()
            });
        if prof.current_owner_generation != owner_generation {
            return Err(Phase4Wave2ContractErrorV1::OwnerGenerationMismatch {
                expected: prof.current_owner_generation,
                actual: owner_generation,
            });
        }
        prof.milestone_receipt_pool
            .entry(doctrine_kind)
            .or_default()
            .insert(receipt_id.to_string());
        Ok(())
    }

    pub fn register_doctrine_bound_pending_request_v1(
        &mut self,
        agent_id: &str,
        owner_generation: u64,
        pending_request_id: &str,
    ) -> Result<(), Phase4Wave2ContractErrorV1> {
        if !self.mode.is_active() {
            return Err(Phase4Wave2ContractErrorV1::LegacyRuleModeDisabled);
        }
        let prof = self
            .agent_doctrines
            .entry(agent_id.to_string())
            .or_insert_with(|| AgentDoctrineProfileV1 {
                current_owner_generation: owner_generation,
                ..Default::default()
            });
        if prof.current_owner_generation != owner_generation {
            return Err(Phase4Wave2ContractErrorV1::OwnerGenerationMismatch {
                expected: prof.current_owner_generation,
                actual: owner_generation,
            });
        }
        prof.active_pending_request_ids
            .insert(pending_request_id.to_string());
        Ok(())
    }

    pub fn unlock_veteran_doctrine_card_v1(
        &mut self,
        input: UnlockDoctrineCardInputV1,
    ) -> Result<OperationalDoctrineCardV1, Phase4Wave2ContractErrorV1> {
        if !self.mode.is_active() {
            return Err(Phase4Wave2ContractErrorV1::LegacyRuleModeDisabled);
        }
        let fp = semantic_fp(&(
            &input.request_id,
            &input.agent_id,
            input.owner_generation,
            input.slot_index,
            input.doctrine_kind,
            &input.trigger_receipt_refs,
            &input.preferred_posture,
            &input.tradeoff_constraint,
            input.pinned,
        ));
        let prof = self
            .agent_doctrines
            .get_mut(&input.agent_id)
            .ok_or(Phase4Wave2ContractErrorV1::DoctrineMilestoneReceiptsInsufficient)?;
        if prof.current_owner_generation != input.owner_generation {
            return Err(Phase4Wave2ContractErrorV1::OwnerGenerationMismatch {
                expected: prof.current_owner_generation,
                actual: input.owner_generation,
            });
        }
        if let Some((saved_fp, saved_card)) = prof.doctrine_unlock_receipts.get(&input.request_id) {
            if saved_fp == &fp {
                return Ok(saved_card.clone());
            }
            return Err(Phase4Wave2ContractErrorV1::SemanticConflict);
        }
        if let Some(existing) = prof.cards.get(&input.slot_index)
            && existing.state != DoctrineCardStateV1::Retired
        {
            return Err(Phase4Wave2ContractErrorV1::DuplicateDoctrineSlot {
                slot_index: input.slot_index,
            });
        }
        let pool = prof
            .milestone_receipt_pool
            .get(&input.doctrine_kind)
            .ok_or(Phase4Wave2ContractErrorV1::DoctrineMilestoneReceiptsInsufficient)?;
        if !input
            .trigger_receipt_refs
            .iter()
            .all(|r| pool.contains(r.as_str()))
        {
            return Err(Phase4Wave2ContractErrorV1::DoctrineMilestoneReceiptsInsufficient);
        }
        let (def_pref, def_trade) = input.doctrine_kind.default_posture_and_tradeoff();
        let card = OperationalDoctrineCardV1 {
            slot_index: input.slot_index,
            owner_generation: input.owner_generation,
            doctrine_kind: input.doctrine_kind,
            trigger_receipt_refs: input.trigger_receipt_refs,
            preferred_posture: input
                .preferred_posture
                .unwrap_or_else(|| def_pref.to_string()),
            tradeoff_constraint: input
                .tradeoff_constraint
                .unwrap_or_else(|| def_trade.to_string()),
            pinned: input.pinned,
            state: DoctrineCardStateV1::Active,
            unlocked_at_tick: input.unlocked_at_tick,
        };
        validate_doctrine_card_v1(&card)?;
        let mut candidate_deck: Vec<OperationalDoctrineCardV1> = prof
            .cards
            .iter()
            .filter(|(idx, _)| **idx != input.slot_index)
            .map(|(_, c)| c.clone())
            .collect();
        candidate_deck.push(card.clone());
        validate_doctrine_deck_budget_v1(
            &candidate_deck,
            input.owner_generation,
            input.existing_non_doctrine_memory_bytes,
        )?;
        prof.cards.insert(input.slot_index, card.clone());
        self.provenance_plaques
            .push(VeteranMilestoneProvenancePlaqueV1 {
                agent_id: input.agent_id,
                doctrine_kind: card.doctrine_kind,
                milestone_receipt_count: card.trigger_receipt_refs.len() as u32,
                unlocked_at_tick: card.unlocked_at_tick,
            });
        prof.doctrine_unlock_receipts
            .insert(input.request_id, (fp, card.clone()));
        Ok(card)
    }

    pub fn apply_doctrine_override_v1(
        &mut self,
        agent_id: &str,
        owner_generation: u64,
        slot_index: u8,
        op: DoctrineOverrideOpV1,
        existing_non_doctrine_memory_bytes: usize,
    ) -> Result<OperationalDoctrineCardV1, Phase4Wave2ContractErrorV1> {
        if !self.mode.is_active() {
            return Err(Phase4Wave2ContractErrorV1::LegacyRuleModeDisabled);
        }
        let prof = self
            .agent_doctrines
            .get_mut(agent_id)
            .ok_or(Phase4Wave2ContractErrorV1::DoctrineSlotNotFound { slot_index })?;
        if prof.current_owner_generation != owner_generation {
            return Err(Phase4Wave2ContractErrorV1::OwnerGenerationMismatch {
                expected: prof.current_owner_generation,
                actual: owner_generation,
            });
        }
        let current = prof
            .cards
            .get(&slot_index)
            .ok_or(Phase4Wave2ContractErrorV1::DoctrineSlotNotFound { slot_index })?
            .clone();
        if current.state == DoctrineCardStateV1::Retired && op != DoctrineOverrideOpV1::Retire {
            return Err(Phase4Wave2ContractErrorV1::DoctrineCardRetiredImmutable { slot_index });
        }
        let mut updated = current.clone();
        match op {
            DoctrineOverrideOpV1::Pin => updated.pinned = true,
            DoctrineOverrideOpV1::Unpin => updated.pinned = false,
            DoctrineOverrideOpV1::Mute => {
                updated.state = DoctrineCardStateV1::Muted;
                updated.pinned = false;
            }
            DoctrineOverrideOpV1::Activate => updated.state = DoctrineCardStateV1::Active,
            DoctrineOverrideOpV1::Retire => {
                updated.state = DoctrineCardStateV1::Retired;
                updated.pinned = false;
            }
        }
        let mut deck: Vec<OperationalDoctrineCardV1> = prof
            .cards
            .iter()
            .filter(|(idx, _)| **idx != slot_index)
            .map(|(_, c)| c.clone())
            .collect();
        deck.push(updated.clone());
        validate_doctrine_deck_budget_v1(
            &deck,
            owner_generation,
            existing_non_doctrine_memory_bytes,
        )?;
        if current.state == DoctrineCardStateV1::Active
            && updated.state != DoctrineCardStateV1::Active
        {
            let drained: Vec<String> = prof.active_pending_request_ids.iter().cloned().collect();
            prof.active_pending_request_ids.clear();
            prof.frozen_pending_requests_requiring_reconfirm
                .extend(drained);
        }
        prof.cards.insert(slot_index, updated.clone());
        Ok(updated)
    }

    /// Rotates `owner_generation`, immediately clearing/freezing prior active doctrines and pending
    /// requests (zero cross-owner leakage, zero auto-resume) while keeping anonymized provenance plaques.
    pub fn rotate_agent_owner_generation_v1(
        &mut self,
        agent_id: &str,
        new_owner_generation: u64,
    ) -> Result<(), Phase4Wave2ContractErrorV1> {
        if !self.mode.is_active() {
            return Err(Phase4Wave2ContractErrorV1::LegacyRuleModeDisabled);
        }
        let prof = self
            .agent_doctrines
            .entry(agent_id.to_string())
            .or_default();
        if new_owner_generation <= prof.current_owner_generation {
            return Err(Phase4Wave2ContractErrorV1::OwnerGenerationMismatch {
                expected: prof.current_owner_generation.saturating_add(1),
                actual: new_owner_generation,
            });
        }
        let drained: Vec<String> = prof.active_pending_request_ids.iter().cloned().collect();
        prof.active_pending_request_ids.clear();
        prof.frozen_pending_requests_requiring_reconfirm
            .extend(drained);
        prof.cards.clear();
        prof.milestone_receipt_pool.clear();
        prof.doctrine_unlock_receipts.clear();
        prof.current_owner_generation = new_owner_generation;
        Ok(())
    }

    pub fn active_doctrine_cards_for_harness_v1(
        &self,
        agent_id: &str,
        owner_generation: u64,
    ) -> Vec<OperationalDoctrineCardV1> {
        let Some(prof) = self.agent_doctrines.get(agent_id) else {
            return Vec::new();
        };
        if prof.current_owner_generation != owner_generation {
            return Vec::new();
        }
        let mut active: Vec<OperationalDoctrineCardV1> = prof
            .cards
            .values()
            .filter(|c| c.state == DoctrineCardStateV1::Active)
            .cloned()
            .collect();
        active.sort_by_key(|c| (!c.pinned, c.slot_index));
        active
    }

    pub fn activate_corridor_template_v1(
        &mut self,
        request_id: &str,
        template: CorridorTemplateV1,
        activated_at_tick: u64,
    ) -> Result<CorridorActivationReceiptV1, Phase4Wave2ContractErrorV1> {
        if !self.mode.is_active() {
            return Err(Phase4Wave2ContractErrorV1::LegacyRuleModeDisabled);
        }
        let fp = semantic_fp(&(request_id, &template));
        if let Some((saved_fp, saved_rec)) = self.corridor_activation_receipts.get(request_id) {
            if saved_fp == &fp {
                return Ok(saved_rec.clone());
            }
            return Err(Phase4Wave2ContractErrorV1::SemanticConflict);
        }
        if request_id.trim().is_empty() {
            return Err(Phase4Wave2ContractErrorV1::InvalidCorridorPrincipals);
        }
        if self.corridors.contains_key(&template.corridor_id) {
            return Err(Phase4Wave2ContractErrorV1::CorridorAlreadyActivated);
        }
        let (total_price, total_coll) = validate_corridor_template_v1(&template)?;
        if !template
            .checkpoints
            .first()
            .is_some_and(|cp0| activated_at_tick < cp0.opens_at_tick)
        {
            return Err(Phase4Wave2ContractErrorV1::InvalidCorridorCheckpointSchedule);
        }
        let mut checkpoints = Vec::with_capacity(template.checkpoints.len());
        for cp in &template.checkpoints {
            let p_hold = cp
                .quantity_q
                .checked_mul(cp.unit_price_data_p)
                .ok_or(Phase4Wave2ContractErrorV1::ArithmeticOverflow)?;
            let c_hold = cp
                .quantity_q
                .checked_mul(cp.unit_collateral_c)
                .ok_or(Phase4Wave2ContractErrorV1::ArithmeticOverflow)?;
            checkpoints.push(CorridorCheckpointLedgerStateV1 {
                spec: cp.clone(),
                delivered_ranges: Vec::new(),
                delivered_units: 0,
                last_delivery_tick: None,
                remaining_price_hold_data: p_hold,
                remaining_collateral_hold_data: c_hold,
                tail_closed: false,
            });
        }
        let receipt = CorridorActivationReceiptV1 {
            corridor_id: template.corridor_id.clone(),
            lineage_id: template.lineage_id.clone(),
            locked_receiver_price_data: total_price,
            locked_provider_collateral_data: total_coll,
            locked_operational_fee_data: template.operational_fee_hold_data,
            locked_closure_fee_data: template.closure_fee_hold_data,
            activated_at_tick,
        };
        self.corridors.insert(
            template.corridor_id.clone(),
            CorridorInstanceRecordV1 {
                template,
                activated_at_tick,
                checkpoints,
                paid_to_provider_total_data: 0,
                refunded_to_receiver_total_data: 0,
                released_to_provider_collateral_total_data: 0,
                compensated_to_receiver_collateral_total_data: 0,
            },
        );
        self.corridor_activation_receipts
            .insert(request_id.to_string(), (fp, receipt.clone()));
        Ok(receipt)
    }

    pub fn deliver_corridor_checkpoint_range_v1(
        &mut self,
        input: DeliverCorridorUnitsInputV1,
    ) -> Result<CorridorDeliveryReceiptV1, Phase4Wave2ContractErrorV1> {
        if !self.mode.is_active() {
            return Err(Phase4Wave2ContractErrorV1::LegacyRuleModeDisabled);
        }
        let fp = semantic_fp(&(
            &input.request_id,
            &input.corridor_id,
            input.checkpoint_index,
            input.unit_start,
            input.unit_end,
        ));
        if let Some((saved_fp, saved_rec)) = self.corridor_delivery_receipts.get(&input.request_id)
        {
            if saved_fp == &fp {
                return Ok(saved_rec.clone());
            }
            return Err(Phase4Wave2ContractErrorV1::SemanticConflict);
        }
        let cor = self
            .corridors
            .get_mut(&input.corridor_id)
            .ok_or(Phase4Wave2ContractErrorV1::CorridorNotFound)?;
        let grace_q = cor.template.grace_ticks_q;
        let cp = cor
            .checkpoints
            .get_mut(usize::from(input.checkpoint_index))
            .ok_or(Phase4Wave2ContractErrorV1::CheckpointOutOfBounds)?;
        if cp.tail_closed {
            return Err(Phase4Wave2ContractErrorV1::CheckpointAlreadyClosed);
        }
        let close_tick = cp
            .spec
            .due_at_tick
            .checked_add(grace_q)
            .ok_or(Phase4Wave2ContractErrorV1::ArithmeticOverflow)?;
        if input.delivered_at_tick < cp.spec.opens_at_tick || input.delivered_at_tick >= close_tick
        {
            return Err(Phase4Wave2ContractErrorV1::CheckpointWindowNotOpen);
        }
        if input.unit_start >= input.unit_end || input.unit_end > cp.spec.quantity_q {
            return Err(Phase4Wave2ContractErrorV1::UnitRangeInvalidOrOverlapping);
        }
        if cp
            .delivered_ranges
            .iter()
            .any(|&(s, e)| input.unit_start < e && s < input.unit_end)
        {
            return Err(Phase4Wave2ContractErrorV1::UnitRangeInvalidOrOverlapping);
        }
        let units = input.unit_end - input.unit_start;
        let pay_data = units
            .checked_mul(cp.spec.unit_price_data_p)
            .ok_or(Phase4Wave2ContractErrorV1::ArithmeticOverflow)?;
        let rel_coll = units
            .checked_mul(cp.spec.unit_collateral_c)
            .ok_or(Phase4Wave2ContractErrorV1::ArithmeticOverflow)?;
        cp.remaining_price_hold_data = cp
            .remaining_price_hold_data
            .checked_sub(pay_data)
            .ok_or(Phase4Wave2ContractErrorV1::ArithmeticOverflow)?;
        cp.remaining_collateral_hold_data = cp
            .remaining_collateral_hold_data
            .checked_sub(rel_coll)
            .ok_or(Phase4Wave2ContractErrorV1::ArithmeticOverflow)?;
        cp.delivered_units += units;
        cp.last_delivery_tick = Some(
            cp.last_delivery_tick
                .map_or(input.delivered_at_tick, |prev| {
                    prev.max(input.delivered_at_tick)
                }),
        );
        cp.delivered_ranges.push((input.unit_start, input.unit_end));
        cp.delivered_ranges.sort_unstable();
        cor.paid_to_provider_total_data += pay_data as u128;
        cor.released_to_provider_collateral_total_data += rel_coll as u128;

        let rec = CorridorDeliveryReceiptV1 {
            request_id: input.request_id.clone(),
            corridor_id: input.corridor_id,
            checkpoint_index: input.checkpoint_index,
            unit_start: input.unit_start,
            unit_end: input.unit_end,
            paid_to_provider_data: pay_data,
            released_to_provider_collateral_data: rel_coll,
            delivered_at_tick: input.delivered_at_tick,
        };
        self.corridor_delivery_receipts
            .insert(input.request_id, (fp, rec.clone()));
        Ok(rec)
    }

    pub fn settle_corridor_checkpoint_tail_v1(
        &mut self,
        input: SettleCorridorCheckpointTailInputV1,
    ) -> Result<CorridorCheckpointSettlementReceiptV1, Phase4Wave2ContractErrorV1> {
        if !self.mode.is_active() {
            return Err(Phase4Wave2ContractErrorV1::LegacyRuleModeDisabled);
        }
        let fp = semantic_fp(&(
            &input.request_id,
            &input.corridor_id,
            input.checkpoint_index,
            &input.exemption_facts,
        ));
        if let Some((saved_fp, saved_rec)) = self.corridor_tail_receipts.get(&input.request_id) {
            if saved_fp == &fp {
                return Ok(saved_rec.clone());
            }
            return Err(Phase4Wave2ContractErrorV1::SemanticConflict);
        }
        let cor = self
            .corridors
            .get_mut(&input.corridor_id)
            .ok_or(Phase4Wave2ContractErrorV1::CorridorNotFound)?;
        let grace_q = cor.template.grace_ticks_q;
        let lineage_id = cor.template.lineage_id.clone();
        let cp = cor
            .checkpoints
            .get_mut(usize::from(input.checkpoint_index))
            .ok_or(Phase4Wave2ContractErrorV1::CheckpointOutOfBounds)?;
        if cp.tail_closed {
            return Err(Phase4Wave2ContractErrorV1::CheckpointAlreadyClosed);
        }
        let close_tick = cp
            .spec
            .due_at_tick
            .checked_add(grace_q)
            .ok_or(Phase4Wave2ContractErrorV1::ArithmeticOverflow)?;
        if input.current_tick < close_tick {
            return Err(Phase4Wave2ContractErrorV1::CheckpointGraceNotExpired);
        }
        let shortfall = cp.spec.quantity_q.saturating_sub(cp.delivered_units);
        let completed_on_time = shortfall == 0
            && cp
                .last_delivery_tick
                .is_some_and(|last_tick| last_tick <= cp.spec.due_at_tick);
        let refund_price = cp.remaining_price_hold_data;
        let rem_coll = cp.remaining_collateral_hold_data;
        let (rel_prov, comp_recv, disposition) = if shortfall == 0 {
            (
                rem_coll,
                0,
                CorridorTailDispositionKindV1::FullFulfilledNoShortfall,
            )
        } else if input.exemption_facts.is_exempt() {
            (
                rem_coll,
                0,
                CorridorTailDispositionKindV1::NeutralForceMajeureOrReceiverBlockedRefund,
            )
        } else {
            (
                0,
                rem_coll,
                CorridorTailDispositionKindV1::ProviderShortfallLiquidatedCompensation,
            )
        };
        let paid_so_far = cp
            .delivered_units
            .checked_mul(cp.spec.unit_price_data_p)
            .ok_or(Phase4Wave2ContractErrorV1::ArithmeticOverflow)?;
        cp.remaining_price_hold_data = 0;
        cp.remaining_collateral_hold_data = 0;
        cp.tail_closed = true;
        cor.refunded_to_receiver_total_data += refund_price as u128;
        cor.released_to_provider_collateral_total_data += rel_prov as u128;
        cor.compensated_to_receiver_collateral_total_data += comp_recv as u128;

        let rec = CorridorCheckpointSettlementReceiptV1 {
            corridor_id: input.corridor_id,
            lineage_id,
            checkpoint_index: input.checkpoint_index,
            delivered_units: cp.delivered_units,
            shortfall_units: shortfall,
            completed_on_time,
            paid_to_provider_data: paid_so_far,
            refunded_to_receiver_price_data: refund_price,
            released_to_provider_collateral_data: rel_prov,
            compensated_to_receiver_collateral_data: comp_recv,
            disposition,
            resolution_mode: CORRIDOR_RESOLUTION_MODE.to_string(),
            settled_at_tick: input.current_tick,
        };
        self.corridor_tail_receipts
            .insert(input.request_id, (fp, rec.clone()));
        Ok(rec)
    }
}

fn semantic_fp<T: Serialize>(val: &T) -> String {
    let bytes = serde_json::to_vec(val).unwrap_or_default();
    let mut h = blake3::Hasher::new();
    h.update(b"oasis7.m4.phase4_doctrine_corridor.semantic_key.v1:");
    h.update(&bytes);
    h.finalize().to_hex().to_string()
}

#[cfg(test)]
mod tests;
