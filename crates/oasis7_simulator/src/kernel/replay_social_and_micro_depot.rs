//! Social, power-order, visual-entity, and micro-depot replay handlers for `WorldKernel`.

use super::super::kernel_snapshot::KernelEvent;
use super::super::persist_error::PersistError;
use super::super::types::ResourceKind;
use super::super::world_model::RegionalInfrastructure;
use super::WorldKernel;
use super::micro_depot_commissioning::validate_install_commissioning;
use super::micro_depot_validation::validate_micro_depot_exact_resource_debits;
use super::types::WorldEventKind;

impl WorldKernel {
    pub(super) fn replay_social_and_micro_depot_event(
        &mut self,
        event: &KernelEvent,
        kind: &WorldEventKind,
    ) -> Result<(), PersistError> {
        let _ = event;
        match kind {
            WorldEventKind::SocialFactPublished { fact } => {
                self.replay_social_fact_published(fact)
                    .map_err(|message| PersistError::ReplayConflict { message })?;
            }
            WorldEventKind::SocialFactChallenged {
                fact_id,
                challenger,
                reason,
                challenged_at_tick,
                stake,
            } => {
                self.replay_social_fact_challenged(
                    *fact_id,
                    challenger,
                    reason,
                    *challenged_at_tick,
                    stake.clone(),
                )
                .map_err(|message| PersistError::ReplayConflict { message })?;
            }
            WorldEventKind::SocialFactAdjudicated {
                fact_id,
                adjudicator,
                decision,
                adjudicated_at_tick,
                ..
            } => {
                self.replay_social_fact_adjudicated(
                    *fact_id,
                    adjudicator,
                    *decision,
                    *adjudicated_at_tick,
                )
                .map_err(|message| PersistError::ReplayConflict { message })?;
            }
            WorldEventKind::SocialFactRevoked {
                fact_id,
                actor,
                revoked_at_tick,
                ..
            } => {
                self.replay_social_fact_revoked(*fact_id, actor, *revoked_at_tick)
                    .map_err(|message| PersistError::ReplayConflict { message })?;
            }
            WorldEventKind::SocialFactExpired {
                fact_id,
                expired_at_tick,
            } => {
                self.replay_social_fact_expired(*fact_id, *expired_at_tick)
                    .map_err(|message| PersistError::ReplayConflict { message })?;
            }
            WorldEventKind::SocialEdgeDeclared { edge } => {
                self.replay_social_edge_declared(edge)
                    .map_err(|message| PersistError::ReplayConflict { message })?;
            }
            WorldEventKind::SocialEdgeExpired {
                edge_id,
                expired_at_tick,
                ..
            } => {
                self.replay_social_edge_expired(*edge_id, *expired_at_tick)
                    .map_err(|message| PersistError::ReplayConflict { message })?;
            }
            WorldEventKind::PowerOrderPlaced {
                order_id,
                owner,
                side,
                requested_amount,
                remaining_amount,
                limit_price_per_pu,
                fills,
                auto_cancelled_order_ids,
            } => {
                self.replay_power_order_placed(
                    event.time,
                    *order_id,
                    owner,
                    *side,
                    *requested_amount,
                    *remaining_amount,
                    *limit_price_per_pu,
                    fills,
                    auto_cancelled_order_ids,
                )?;
            }
            WorldEventKind::PowerOrderCancelled {
                owner,
                order_id,
                side,
                remaining_amount,
            } => {
                self.replay_power_order_cancelled(owner, *order_id, *side, *remaining_amount)?;
            }
            WorldEventKind::ActionRejected { .. } => {}
            WorldEventKind::ModuleVisualEntityUpserted { entity } => {
                if entity.entity_id.trim().is_empty() || entity.module_id.trim().is_empty() {
                    return Err(PersistError::ReplayConflict {
                        message: "invalid module visual entity payload".to_string(),
                    });
                }
                self.ensure_module_visual_anchor_exists(&entity.anchor)
                    .map_err(|reason| PersistError::ReplayConflict {
                        message: format!(
                            "module visual entity anchor missing for {}: {reason:?}",
                            entity.entity_id
                        ),
                    })?;
                self.model
                    .module_visual_entities
                    .insert(entity.entity_id.clone(), entity.clone());
            }
            WorldEventKind::ModuleVisualEntityRemoved { entity_id } => {
                if self
                    .model
                    .module_visual_entities
                    .remove(entity_id)
                    .is_none()
                {
                    return Err(PersistError::ReplayConflict {
                        message: format!("module visual entity not found: {entity_id}"),
                    });
                }
            }
            WorldEventKind::MicroDepotInstalled {
                facility_id,
                installer_agent_id,
                location_id,
                owner,
                owner_claim_id,
                regional_blocker_receipt_id,
                module_id,
                module_version,
                wasm_hash,
                entrypoint,
                service_radius_cm,
                supported_resource_kinds,
                install_cost_resources,
                measured_supply_schema_version,
                commissioning_sink_resources,
                commissioned_inventory_by_kind,
                initial_throughput_limit_units_per_epoch,
                initial_throughput_remaining_units,
            } => {
                if self.model.regional_infrastructure.contains_key(facility_id) {
                    return Err(PersistError::ReplayConflict {
                        message: format!("micro_depot already exists: {facility_id}"),
                    });
                }
                if !self.model.agents.contains_key(installer_agent_id) {
                    return Err(PersistError::ReplayConflict {
                        message: format!("installer agent not found: {installer_agent_id}"),
                    });
                }
                if !self.model.locations.contains_key(location_id) {
                    return Err(PersistError::ReplayConflict {
                        message: format!("micro_depot location not found: {location_id}"),
                    });
                }
                self.ensure_owner_exists(owner)
                    .map_err(|reason| PersistError::ReplayConflict {
                        message: format!("invalid micro_depot owner: {reason:?}"),
                    })?;
                let measured_supply_v2 = validate_install_commissioning(
                    *measured_supply_schema_version,
                    facility_id,
                    supported_resource_kinds,
                    install_cost_resources,
                    commissioning_sink_resources,
                    commissioned_inventory_by_kind,
                    *initial_throughput_limit_units_per_epoch,
                    *initial_throughput_remaining_units,
                )
                .map_err(|message| PersistError::ReplayConflict { message })?;
                for debit in install_cost_resources {
                    self.remove_from_owner_for_replay(owner, debit.kind, debit.amount)?;
                }
                self.model.regional_infrastructure.insert(
                    facility_id.clone(),
                    RegionalInfrastructure {
                        facility_id: facility_id.clone(),
                        kind: "micro_depot".to_string(),
                        location_id: location_id.clone(),
                        owner: owner.clone(),
                        owner_claim_id: owner_claim_id.clone(),
                        regional_blocker_receipt_id: regional_blocker_receipt_id.clone(),
                        status: "active".to_string(),
                        module_id: module_id.clone(),
                        module_version: module_version.clone(),
                        wasm_hash: wasm_hash.clone(),
                        entrypoint: entrypoint.clone(),
                        service_radius_cm: *service_radius_cm,
                        supported_resource_kinds: supported_resource_kinds.clone(),
                        measured_supply_schema_version: *measured_supply_schema_version,
                        inventory_revision: 0,
                        available_units_by_kind: if measured_supply_v2 {
                            commissioned_inventory_by_kind.clone()
                        } else {
                            Default::default()
                        },
                        throughput_limit_units_per_epoch: if measured_supply_v2 {
                            *initial_throughput_limit_units_per_epoch
                        } else {
                            0
                        },
                        throughput_epoch: 0,
                        throughput_remaining_units: if measured_supply_v2 {
                            *initial_throughput_remaining_units
                        } else {
                            0
                        },
                        upkeep_paid: true,
                        last_proposal_hash: None,
                        last_receipt_id: None,
                        last_serviced_target_id: None,
                    },
                );
            }
            WorldEventKind::MicroDepotServiceApplied {
                facility_id,
                target_id,
                proposal_hash,
                receipt_id,
                schema_version,
                consumed_resources,
                resource_debits,
                evaluated_epoch,
                inventory_revision_before,
                inventory_revision_after,
                inventory_units_before_by_kind,
                inventory_units_after_by_kind,
                throughput_units_before,
                throughput_units_after,
                ..
            } => {
                let measured_supply_schema_version = self
                    .model
                    .regional_infrastructure
                    .get(facility_id)
                    .ok_or_else(|| PersistError::ReplayConflict {
                        message: format!("micro_depot not found: {facility_id}"),
                    })?
                    .measured_supply_schema_version;
                if schema_version == "micro_depot.eval.v1" {
                    if measured_supply_schema_version > 1 {
                        return Err(PersistError::ReplayConflict {
                            message: format!(
                                "micro_depot v1 receipt does not match measured supply schema {measured_supply_schema_version}: {facility_id}"
                            ),
                        });
                    }
                    if !resource_debits.is_empty() {
                        return Err(PersistError::ReplayConflict {
                            message: format!(
                                "micro_depot v1 receipt has exact debits: {facility_id}"
                            ),
                        });
                    }
                    let owner = self
                        .model
                        .regional_infrastructure
                        .get(facility_id)
                        .ok_or_else(|| PersistError::ReplayConflict {
                            message: format!("micro_depot not found: {facility_id}"),
                        })?
                        .owner
                        .clone();
                    for debit in consumed_resources {
                        self.remove_from_owner_for_replay(&owner, debit.kind, debit.amount)?;
                    }
                    let depot = self
                        .model
                        .regional_infrastructure
                        .get_mut(facility_id)
                        .ok_or_else(|| PersistError::ReplayConflict {
                            message: format!("micro_depot not found: {facility_id}"),
                        })?;
                    depot.last_proposal_hash = Some(proposal_hash.clone());
                    depot.last_receipt_id = Some(receipt_id.clone());
                    depot.last_serviced_target_id = Some(target_id.clone());
                    return Ok(());
                }
                if schema_version != "micro_depot.eval.v2" || resource_debits.is_empty() {
                    return Err(PersistError::ReplayConflict {
                        message: format!(
                            "micro_depot v2 service requires exact resource debits: {facility_id}"
                        ),
                    });
                }
                if measured_supply_schema_version != 2 {
                    return Err(PersistError::ReplayConflict {
                        message: format!(
                            "micro_depot v2 receipt does not match measured supply schema {measured_supply_schema_version}: {facility_id}"
                        ),
                    });
                }
                validate_micro_depot_exact_resource_debits(resource_debits).map_err(|message| {
                    PersistError::ReplayConflict {
                        message: format!("{message}: {facility_id}"),
                    }
                })?;
                if *throughput_units_before < 0
                    || *throughput_units_after < 0
                    || inventory_units_before_by_kind
                        .values()
                        .any(|units| *units < 0)
                    || inventory_units_after_by_kind
                        .values()
                        .any(|units| *units < 0)
                {
                    return Err(PersistError::ReplayConflict {
                        message: format!(
                            "micro_depot v2 receipt contains negative measured supply: {facility_id}"
                        ),
                    });
                }
                let consumed_matches_exact = consumed_resources.len() == resource_debits.len()
                    && consumed_resources
                        .iter()
                        .zip(resource_debits)
                        .all(|(consumed, exact)| {
                            consumed.kind == exact.resource_kind && consumed.amount == exact.units
                        });
                if !consumed_matches_exact {
                    return Err(PersistError::ReplayConflict {
                        message: format!(
                            "micro_depot v2 consumed resources do not match exact resource debits: {facility_id}"
                        ),
                    });
                }
                let depot = self
                    .model
                    .regional_infrastructure
                    .get_mut(facility_id)
                    .ok_or_else(|| PersistError::ReplayConflict {
                        message: format!("micro_depot not found: {facility_id}"),
                    })?;
                if depot.throughput_limit_units_per_epoch < 0 {
                    return Err(PersistError::ReplayConflict {
                        message: format!(
                            "micro_depot v2 throughput limit is negative: {facility_id}"
                        ),
                    });
                }
                if depot.throughput_remaining_units > depot.throughput_limit_units_per_epoch
                    || *throughput_units_before > depot.throughput_limit_units_per_epoch
                    || *throughput_units_after > depot.throughput_limit_units_per_epoch
                {
                    return Err(PersistError::ReplayConflict {
                        message: format!(
                            "micro_depot v2 throughput balance exceeds epoch limit: {facility_id}"
                        ),
                    });
                }
                if depot.throughput_epoch != *evaluated_epoch
                    || depot.inventory_revision != *inventory_revision_before
                    || depot.available_units_by_kind != *inventory_units_before_by_kind
                    || depot.throughput_remaining_units != *throughput_units_before
                {
                    return Err(PersistError::ReplayConflict {
                        message: format!("micro_depot supply receipt mismatch: {facility_id}"),
                    });
                }
                let expected_revision_after =
                    inventory_revision_before.checked_add(1).ok_or_else(|| {
                        PersistError::ReplayConflict {
                            message: format!(
                                "micro_depot inventory revision overflow: {facility_id}"
                            ),
                        }
                    })?;
                let total_units = resource_debits
                    .iter()
                    .try_fold(0_i64, |total, debit| total.checked_add(debit.units))
                    .ok_or_else(|| PersistError::ReplayConflict {
                        message: format!("micro_depot resource debit overflow: {facility_id}"),
                    })?;
                if total_units > *throughput_units_before {
                    return Err(PersistError::ReplayConflict {
                        message: format!(
                            "micro_depot resource debits exceed throughput before balance: {facility_id}"
                        ),
                    });
                }
                let expected_throughput_after = throughput_units_before
                    .checked_sub(total_units)
                    .ok_or_else(|| PersistError::ReplayConflict {
                        message: format!("micro_depot throughput underflow: {facility_id}"),
                    })?;
                let mut expected_inventory_after = inventory_units_before_by_kind.clone();
                for debit in resource_debits {
                    let kind = match debit.resource_kind {
                        ResourceKind::Data => "data",
                        ResourceKind::Electricity => "electricity",
                    };
                    let available = expected_inventory_after.get(kind).copied().unwrap_or(0);
                    let remaining = available.checked_sub(debit.units).ok_or_else(|| {
                        PersistError::ReplayConflict {
                            message: format!("micro_depot inventory underflow: {facility_id}"),
                        }
                    })?;
                    if remaining < 0 {
                        return Err(PersistError::ReplayConflict {
                            message: format!("micro_depot inventory insufficient: {facility_id}"),
                        });
                    }
                    expected_inventory_after.insert(kind.to_string(), remaining);
                }
                if *inventory_revision_after != expected_revision_after
                    || *throughput_units_after != expected_throughput_after
                    || *inventory_units_after_by_kind != expected_inventory_after
                {
                    return Err(PersistError::ReplayConflict {
                        message: format!(
                            "micro_depot supply receipt after-state mismatch: {facility_id}"
                        ),
                    });
                }
                depot.inventory_revision = *inventory_revision_after;
                depot.available_units_by_kind = inventory_units_after_by_kind.clone();
                depot.throughput_remaining_units = *throughput_units_after;
                depot.last_proposal_hash = Some(proposal_hash.clone());
                depot.last_receipt_id = Some(receipt_id.clone());
                depot.last_serviced_target_id = Some(target_id.clone());
            }
            WorldEventKind::MicroDepotUpkeepPaid {
                facility_id,
                receipt_id,
                consumed_resources,
                ..
            } => {
                let owner = self
                    .model
                    .regional_infrastructure
                    .get(facility_id)
                    .ok_or_else(|| PersistError::ReplayConflict {
                        message: format!("micro_depot not found: {facility_id}"),
                    })?
                    .owner
                    .clone();
                for debit in consumed_resources {
                    self.remove_from_owner_for_replay(&owner, debit.kind, debit.amount)?;
                }
                let depot = self
                    .model
                    .regional_infrastructure
                    .get_mut(facility_id)
                    .ok_or_else(|| PersistError::ReplayConflict {
                        message: format!("micro_depot not found: {facility_id}"),
                    })?;
                depot.status = "active".to_string();
                depot.upkeep_paid = true;
                depot.last_receipt_id = Some(receipt_id.clone());
            }
            WorldEventKind::MicroDepotSuspended { facility_id, .. } => {
                let depot = self
                    .model
                    .regional_infrastructure
                    .get_mut(facility_id)
                    .ok_or_else(|| PersistError::ReplayConflict {
                        message: format!("micro_depot not found: {facility_id}"),
                    })?;
                depot.status = "suspended".to_string();
                depot.upkeep_paid = false;
            }
            WorldEventKind::MicroDepotReclaimed { facility_id, .. } => {
                if self
                    .model
                    .regional_infrastructure
                    .remove(facility_id)
                    .is_none()
                {
                    return Err(PersistError::ReplayConflict {
                        message: format!("micro_depot not found: {facility_id}"),
                    });
                }
            }
            _ => unreachable!(
                "non-social/micro-depot event routed to replay_social_and_micro_depot_event"
            ),
        }
        Ok(())
    }
}
