//! Versioned `ConflictCheckpointSupplyPool` (`<= 4 KiB` within `<= 128 KiB` L2 budget)
//! reducer, physical-arrival-only root deduplication, `DefenderHoldsStatusQuo`
//! anti-dominance resolution, non-participant contractor isolation, and read-only
//! `war_declaration_quote` logistics runway projection (`§5.9`, `DES-WAR-POLITICS-003`).
use std::collections::{BTreeMap, BTreeSet};

use oasis7_agent_api::conflict_logistics::*;
use oasis7_agent_api::world_action::ResourceKind;

use super::{invalid_state, ledger_material_balance};
use crate::error::WorldError;
use crate::state::WorldState;
use crate::types::{MaterialLedgerId, WorldTime};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckpointSupplyIngestOutcomeV1 {
    Credited {
        credited_units: u64,
        new_delivery_root: [u8; 32],
        attacker_delivered_units: u64,
        defender_delivered_units: u64,
    },
    ZeroEligiblePhysicalUnits,
    DeduplicatedReplay {
        existing_delivery_root: [u8; 32],
    },
}

impl WorldState {
    pub fn set_versioned_conflict_settlement_profile(
        &mut self,
        profile: ConflictSettlementProfileV1,
    ) -> Result<Vec<u8>, WorldError> {
        let mut registry = self.conflict_logistics_registry()?;
        registry.active_profile = profile;
        Ok(self.store_conflict_logistics_registry(&registry))
    }
    pub fn active_conflict_settlement_profile(&self) -> ConflictSettlementProfileV1 {
        self.conflict_logistics_registry()
            .map(|reg| reg.active_profile)
            .unwrap_or(ConflictSettlementProfileV1::LegacyCoreDefer)
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "Governed conflict admission validates participants, checkpoints, hold windows, and byte budgets atomically."
    )]
    pub fn open_governed_conflict_instance(
        &mut self,
        conflict_id: &str,
        world_branch_id: &str,
        aggressor_alliance_id: &str,
        defender_alliance_id: &str,
        declared_intensity: u32,
        required_hold_windows_h: u32,
        direct_participants: BTreeSet<String>,
        checkpoint_ids: &[String],
        defender_hold_threshold: u64,
    ) -> Result<(GovernedConflictInstanceV1, Vec<u8>), WorldError> {
        let mut registry = self.conflict_logistics_registry()?;
        if !registry.active_profile.is_checkpoint_logistics_v1() {
            return Err(invalid_state(
                "conflict_profile_war_deferred: CheckpointLogisticsV1 is not active (War=Defer preserved)",
            ));
        }
        if conflict_id.trim().is_empty()
            || world_branch_id.trim().is_empty()
            || aggressor_alliance_id.trim().is_empty()
            || defender_alliance_id.trim().is_empty()
            || aggressor_alliance_id == defender_alliance_id
        {
            return Err(invalid_state(
                "governed conflict requires distinct non-empty conflict_id, branch, aggressor, and defender",
            ));
        }
        if declared_intensity == 0 || required_hold_windows_h == 0 {
            return Err(invalid_state(
                "governed conflict declared_intensity and required_hold_windows_h must be >= 1",
            ));
        }
        if checkpoint_ids.is_empty() || checkpoint_ids.len() > MAX_CONFLICT_CHECKPOINTS_PER_INSTANCE
        {
            return Err(invalid_state(format!(
                "governed conflict checkpoint count ({}) must be in 1..={MAX_CONFLICT_CHECKPOINTS_PER_INSTANCE}",
                checkpoint_ids.len()
            )));
        }
        if direct_participants.is_empty()
            || direct_participants.len() > MAX_CONFLICT_PARTICIPANTS_PER_INSTANCE
        {
            return Err(invalid_state(format!(
                "governed conflict participant count ({}) must be in 1..={MAX_CONFLICT_PARTICIPANTS_PER_INSTANCE}",
                direct_participants.len()
            )));
        }
        if registry.instances.contains_key(conflict_id) {
            return Err(invalid_state(format!(
                "governed conflict `{conflict_id}` already exists"
            )));
        }
        let mut checkpoints = BTreeMap::new();
        for cp_id in checkpoint_ids {
            if cp_id.trim().is_empty() {
                return Err(invalid_state("checkpoint_id cannot be empty"));
            }
            checkpoints.insert(
                cp_id.clone(),
                ConflictCheckpointSupplyPool::new(
                    cp_id.clone(),
                    declared_intensity,
                    defender_hold_threshold.max(1),
                ),
            );
        }
        let instance = GovernedConflictInstanceV1 {
            conflict_id: conflict_id.to_string(),
            world_branch_id: world_branch_id.to_string(),
            aggressor_alliance_id: aggressor_alliance_id.to_string(),
            defender_alliance_id: defender_alliance_id.to_string(),
            declared_intensity,
            required_hold_windows_h,
            active: true,
            enrolled_participants: direct_participants.clone(),
            exposed_asset_owners: direct_participants.clone(),
            loot_entitlement_targets: direct_participants,
            checkpoints,
            consumed_delivery_digests: BTreeSet::new(),
            resolution: None,
            tenure_transferred: false,
        };
        instance.validate_byte_budgets().map_err(invalid_state)?;
        registry
            .instances
            .insert(conflict_id.to_string(), instance.clone());
        let encoded = self.store_conflict_logistics_registry(&registry);
        Ok((instance, encoded))
    }
    pub fn ingest_checkpoint_supply_delivery(
        &mut self,
        conflict_id: &str,
        checkpoint_id: &str,
        evidence: &CheckpointSupplyDeliveryEvidenceV1,
    ) -> Result<(CheckpointSupplyIngestOutcomeV1, Vec<u8>), WorldError> {
        let mut registry = self.conflict_logistics_registry()?;
        if !registry.active_profile.is_checkpoint_logistics_v1() {
            return Err(invalid_state(
                "conflict_profile_war_deferred: CheckpointLogisticsV1 is not active",
            ));
        }
        let Some(mut instance) = registry.instances.get(conflict_id).cloned() else {
            return Err(invalid_state(format!(
                "governed conflict `{conflict_id}` not found"
            )));
        };
        if !instance.active {
            return Err(invalid_state(format!(
                "governed conflict `{conflict_id}` is already concluded"
            )));
        }
        if evidence.delivery_receipt_id.trim().is_empty() {
            return Err(invalid_state("delivery_receipt_id cannot be empty"));
        }
        if evidence.world_branch_id != instance.world_branch_id {
            return Err(invalid_state(format!(
                "delivery world_branch_id `{}` mismatches conflict branch `{}`",
                evidence.world_branch_id, instance.world_branch_id
            )));
        }
        if !instance
            .enrolled_participants
            .contains(&evidence.delivering_participant_id)
        {
            return Err(invalid_state(format!(
                "delivering subject `{}` is not an enrolled conflict participant",
                evidence.delivering_participant_id
            )));
        }
        let participants_snapshot = instance.enrolled_participants.clone();
        let exposed_snapshot = instance.exposed_asset_owners.clone();
        let loot_snapshot = instance.loot_entitlement_targets.clone();
        let digest = evidence.canonical_delivery_digest(checkpoint_id);
        let Some(pool) = instance.checkpoints.get_mut(checkpoint_id) else {
            return Err(invalid_state(format!(
                "checkpoint `{checkpoint_id}` not registered in conflict `{conflict_id}`"
            )));
        };
        let packed_digest = pack_delivery_digest_words(&digest);
        if instance.consumed_delivery_digests.contains(&packed_digest) {
            let root = pool.last_consumed_delivery_root;
            let bytes = registry.encode_bytes();
            return Ok((
                CheckpointSupplyIngestOutcomeV1::DeduplicatedReplay {
                    existing_delivery_root: root,
                },
                bytes,
            ));
        }
        let units = evaluate_physical_checkpoint_supply_units(checkpoint_id, &evidence.payload);
        if units == 0 {
            let bytes = registry.encode_bytes();
            return Ok((
                CheckpointSupplyIngestOutcomeV1::ZeroEligiblePhysicalUnits,
                bytes,
            ));
        }
        match evidence.side {
            ConflictSideV1::Attacker => {
                pool.attacker_delivered_units = pool.attacker_delivered_units.saturating_add(units);
            }
            ConflictSideV1::Defender => {
                pool.defender_delivered_units = pool.defender_delivered_units.saturating_add(units);
            }
        }
        pool.last_consumed_delivery_root =
            chain_consumed_delivery_root(&pool.last_consumed_delivery_root, checkpoint_id, &digest);
        pool.consumed_delivery_count = pool.consumed_delivery_count.saturating_add(1);
        let new_root = pool.last_consumed_delivery_root;
        let atk_units = pool.attacker_delivered_units;
        let def_units = pool.defender_delivered_units;
        instance.consumed_delivery_digests.insert(packed_digest);
        debug_assert_eq!(instance.enrolled_participants, participants_snapshot);
        debug_assert_eq!(instance.exposed_asset_owners, exposed_snapshot);
        debug_assert_eq!(instance.loot_entitlement_targets, loot_snapshot);
        if let Some(supplier_id) = &evidence.upstream_commercial_supplier_id
            && !participants_snapshot.contains(supplier_id)
            && !instance.is_isolated_non_participant(supplier_id)
        {
            return Err(invalid_state(
                "non-participant contractor isolation invariant violated",
            ));
        }
        instance.validate_byte_budgets().map_err(invalid_state)?;
        registry.instances.insert(conflict_id.to_string(), instance);
        let encoded = self.store_conflict_logistics_registry(&registry);
        Ok((
            CheckpointSupplyIngestOutcomeV1::Credited {
                credited_units: units,
                new_delivery_root: new_root,
                attacker_delivered_units: atk_units,
                defender_delivered_units: def_units,
            },
            encoded,
        ))
    }
    pub fn record_checkpoint_control_window(
        &mut self,
        conflict_id: &str,
    ) -> Result<(BTreeMap<String, CheckpointWindowStatusV1>, Vec<u8>), WorldError> {
        let mut registry = self.conflict_logistics_registry()?;
        if !registry.active_profile.is_checkpoint_logistics_v1() {
            return Err(invalid_state(
                "conflict_profile_war_deferred: CheckpointLogisticsV1 is not active",
            ));
        }
        let Some(mut instance) = registry.instances.get(conflict_id).cloned() else {
            return Err(invalid_state(format!(
                "governed conflict `{conflict_id}` not found"
            )));
        };
        if !instance.active {
            return Err(invalid_state(format!(
                "governed conflict `{conflict_id}` is already concluded"
            )));
        }
        let mut outcomes = BTreeMap::new();
        for (cp_id, pool) in &mut instance.checkpoints {
            let defender_effective = pool
                .defender_delivered_units
                .max(pool.defender_hold_threshold);
            let status = if pool.attacker_delivered_units < pool.required_offensive_upkeep {
                pool.consecutive_attacker_windows = 0;
                CheckpointWindowStatusV1::SupplyStarvedStreakBroken
            } else if pool.attacker_delivered_units <= defender_effective {
                pool.consecutive_attacker_windows = 0;
                CheckpointWindowStatusV1::DefenderHeldStreakBroken
            } else {
                pool.consecutive_attacker_windows =
                    pool.consecutive_attacker_windows.saturating_add(1);
                CheckpointWindowStatusV1::AttackerControlSustained
            };
            pool.window_index = pool.window_index.saturating_add(1);
            pool.attacker_delivered_units = 0;
            pool.defender_delivered_units = 0;
            outcomes.insert(cp_id.clone(), status);
        }
        instance.validate_byte_budgets().map_err(invalid_state)?;
        registry.instances.insert(conflict_id.to_string(), instance);
        let encoded = self.store_conflict_logistics_registry(&registry);
        Ok((outcomes, encoded))
    }
    pub fn conclude_governed_conflict_instance(
        &mut self,
        conflict_id: &str,
    ) -> Result<(ConflictResolutionOutcomeV1, Vec<u8>), WorldError> {
        let mut registry = self.conflict_logistics_registry()?;
        if !registry.active_profile.is_checkpoint_logistics_v1() {
            return Err(invalid_state(
                "conflict_profile_war_deferred: CheckpointLogisticsV1 is not active",
            ));
        }
        let Some(mut instance) = registry.instances.get(conflict_id).cloned() else {
            return Err(invalid_state(format!(
                "governed conflict `{conflict_id}` not found"
            )));
        };
        if let Some(existing) = instance.resolution {
            let bytes = registry.encode_bytes();
            return Ok((existing, bytes));
        }
        let attacker_held_all = !instance.checkpoints.is_empty()
            && instance
                .checkpoints
                .values()
                .all(|pool| pool.consecutive_attacker_windows >= instance.required_hold_windows_h);
        let outcome = if attacker_held_all {
            ConflictResolutionOutcomeV1::AttackerWinsControl
        } else {
            ConflictResolutionOutcomeV1::DefenderHoldsStatusQuo
        };
        instance.active = false;
        instance.resolution = Some(outcome);
        instance.tenure_transferred =
            matches!(outcome, ConflictResolutionOutcomeV1::AttackerWinsControl);
        instance.validate_byte_budgets().map_err(invalid_state)?;
        registry.instances.insert(conflict_id.to_string(), instance);
        let encoded = self.store_conflict_logistics_registry(&registry);
        Ok((outcome, encoded))
    }
    pub fn project_conflict_logistics_quote_extension(
        &self,
        aggressor_alliance_id: &str,
        defender_alliance_id: &str,
        declared_intensity: u32,
        now: WorldTime,
    ) -> Option<ConflictLogisticsQuoteExtensionV1> {
        self.project_conflict_logistics_quote_extension_with_mobilization_debit(
            aggressor_alliance_id,
            defender_alliance_id,
            declared_intensity,
            None,
            now,
        )
    }
    pub fn project_conflict_logistics_quote_extension_with_mobilization_debit(
        &self,
        aggressor_alliance_id: &str,
        defender_alliance_id: &str,
        declared_intensity: u32,
        initiator_electricity_debit: Option<(&str, i64)>,
        now: WorldTime,
    ) -> Option<ConflictLogisticsQuoteExtensionV1> {
        let profile = self.active_conflict_settlement_profile();
        if !profile.is_checkpoint_logistics_v1() {
            return None;
        }
        let aggressor = self.alliances.get(aggressor_alliance_id)?;
        let defender = self.alliances.get(defender_alliance_id)?;
        let mut participants: BTreeSet<&str> =
            aggressor.members.iter().map(String::as_str).collect();
        participants.extend(defender.members.iter().map(String::as_str));
        if participants.is_empty() || participants.len() > MAX_CONFLICT_PARTICIPANTS_PER_INSTANCE {
            return None;
        }
        let required_upkeep = required_offensive_upkeep_for_intensity(declared_intensity).max(1);
        let defender_hold_threshold = DEFAULT_DEFENDER_HOLD_THRESHOLD_UNITS;
        let alliance_physical_supply_pool = |members: &[String]| -> u64 {
            let mut total_units = 0u64;
            let mut counted_sites = BTreeSet::new();
            for member_id in members {
                let agent_ledger = MaterialLedgerId::agent(member_id);
                let alloy =
                    ledger_material_balance(self, &agent_ledger, "alloy_plate").max(0) as u64;
                let parts =
                    ledger_material_balance(self, &agent_ledger, "hardware_part").max(0) as u64;
                let raw_elec = self
                    .agents
                    .get(member_id)
                    .map(|c| c.state.resources.get(ResourceKind::Electricity))
                    .unwrap_or(0);
                let post_mob_elec = match initiator_electricity_debit {
                    Some((initiator_id, debit)) if initiator_id == member_id.as_str() => {
                        raw_elec.saturating_sub(debit.max(0))
                    }
                    _ => raw_elec,
                };
                let elec = post_mob_elec.max(0) as u64;
                total_units = total_units
                    .saturating_add(alloy.saturating_mul(SUPPLY_WEIGHT_ALLOY_PLATE_UNITS))
                    .saturating_add(parts.saturating_mul(SUPPLY_WEIGHT_HARDWARE_PART_UNITS))
                    .saturating_add(elec.saturating_mul(SUPPLY_WEIGHT_SETTLED_ELECTRICITY_UNITS));
                for (site_id, auth) in &self.factory_site_authorities {
                    if auth.active
                        && auth.owner_agent_id == *member_id
                        && counted_sites.insert(site_id.clone())
                    {
                        let site_ledger = MaterialLedgerId::site(site_id);
                        let s_alloy = ledger_material_balance(self, &site_ledger, "alloy_plate")
                            .max(0) as u64;
                        let s_parts = ledger_material_balance(self, &site_ledger, "hardware_part")
                            .max(0) as u64;
                        total_units = total_units
                            .saturating_add(s_alloy.saturating_mul(SUPPLY_WEIGHT_ALLOY_PLATE_UNITS))
                            .saturating_add(
                                s_parts.saturating_mul(SUPPLY_WEIGHT_HARDWARE_PART_UNITS),
                            );
                    }
                }
            }
            total_units
        };
        let mut max_route_loss_bps = 500u32;
        for (route_id, route) in &self.logistics_routes {
            if !route.available {
                continue;
            }
            let base_bps = (route.distance_km.max(1) * 100).clamp(100, 5_000);
            let eff_bps = self.effective_transit_loss_bps_with_spatial_crises(
                base_bps,
                route.distance_km.max(1),
                std::slice::from_ref(route_id),
                &[],
                now,
            );
            max_route_loss_bps = max_route_loss_bps.max(eff_bps.clamp(0, 10_000) as u32);
        }
        let raw_attacker_units = alliance_physical_supply_pool(&aggressor.members);
        let net_delivery_keep_bps =
            10_000u64.saturating_sub(u64::from(max_route_loss_bps.min(9_500)));
        let effective_attacker_deliverable =
            raw_attacker_units.saturating_mul(net_delivery_keep_bps) / 10_000;
        let attacker_window_need = required_upkeep.max(defender_hold_threshold.saturating_add(1));
        let estimated_supply_runway_windows =
            (effective_attacker_deliverable / attacker_window_need).min(u32::MAX as u64) as u32;
        let defender_units = alliance_physical_supply_pool(&defender.members);
        let defender_estimated_supply_runway_windows =
            (defender_units / defender_hold_threshold.max(1)).min(u32::MAX as u64) as u32;
        Some(ConflictLogisticsQuoteExtensionV1 {
            profile,
            estimated_supply_runway_windows,
            defender_estimated_supply_runway_windows,
            route_loss_sensitivity_bps: max_route_loss_bps,
            defender_hold_threshold,
            required_offensive_upkeep_per_window: required_upkeep,
            tie_or_starvation_outcome: ConflictResolutionOutcomeV1::DefenderHoldsStatusQuo,
        })
    }
}
