use oasis7_wasm_abi::{ModuleLimits, ModuleSandbox};
use std::sync::{Arc, Mutex};

use super::super::types::{
    Action, ActionId, AgentId, FacilityId, LocationId, ResourceKind, ResourceOwner,
};
use super::super::world_model::RegionalInfrastructure;
use super::WorldKernel;
use super::micro_depot_commissioning::MicroDepotCommissioning;
use super::micro_depot_validation::measured_micro_depot_inventory_depleted;
use super::types::{MicroDepotResourceDebit, RejectReason, WorldEventKind};

pub use super::micro_depot_codec::*;

impl WorldKernel {
    pub(super) fn apply_micro_depot_action(
        &mut self,
        action_id: ActionId,
        action: Action,
    ) -> WorldEventKind {
        match action {
            Action::InstallMicroDepot {
                installer_agent_id,
                facility_id,
                location_id,
                owner_claim_id,
                regional_blocker_receipt_id,
                module_id,
                module_version,
                wasm_hash,
                entrypoint,
                service_radius_cm,
                supported_resource_kinds,
            } => self.apply_install_micro_depot(
                installer_agent_id,
                facility_id,
                location_id,
                owner_claim_id,
                regional_blocker_receipt_id,
                module_id,
                module_version,
                wasm_hash,
                entrypoint,
                service_radius_cm,
                supported_resource_kinds,
            ),
            Action::ServiceMicroDepotRepair {
                agent_id,
                facility_id,
                target_id,
                base_cost_class,
                base_risk_class,
                blocker_type,
            } => self.apply_service_micro_depot_repair(
                action_id,
                agent_id,
                facility_id,
                target_id,
                base_cost_class,
                base_risk_class,
                blocker_type,
            ),
            Action::ServiceMicroDepotLogistics {
                agent_id,
                facility_id,
                target_id,
                base_cost_class,
                base_risk_class,
                blocker_type,
            } => self.apply_service_micro_depot_logistics(
                action_id,
                agent_id,
                facility_id,
                target_id,
                base_cost_class,
                base_risk_class,
                blocker_type,
            ),
            Action::PayMicroDepotUpkeep {
                agent_id,
                facility_id,
            } => self.apply_pay_micro_depot_upkeep(agent_id, facility_id),
            Action::SuspendMicroDepot {
                agent_id,
                facility_id,
            } => {
                self.apply_suspend_micro_depot(agent_id, facility_id, "manual_suspend".to_string())
            }
            Action::ReclaimMicroDepot {
                agent_id,
                facility_id,
            } => self.apply_reclaim_micro_depot(agent_id, facility_id),
            _ => unreachable!("micro_depot action dispatcher received non-micro_depot action"),
        }
    }

    pub fn set_micro_depot_wasm_module_evaluator<S>(
        &mut self,
        module_id: impl Into<String>,
        wasm_hash: impl Into<String>,
        entrypoint: impl Into<String>,
        wasm_bytes: Vec<u8>,
        limits: ModuleLimits,
        sandbox: Arc<Mutex<S>>,
    ) where
        S: ModuleSandbox + Send + 'static,
    {
        let module_id = module_id.into();
        let wasm_hash = wasm_hash.into();
        let entrypoint = entrypoint.into();
        let wasm_bytes = Arc::<[u8]>::from(wasm_bytes);
        self.rule_hooks.micro_depot_wasm = Some(Arc::new(move |input| {
            evaluate_micro_depot_quote_with_module(
                input,
                module_id.clone(),
                wasm_hash.clone(),
                entrypoint.clone(),
                wasm_bytes.to_vec(),
                limits.clone(),
                Arc::clone(&sandbox),
            )
        }));
    }

    pub fn register_micro_depot_wasm_artifact(
        &mut self,
        wasm_hash: impl Into<String>,
        wasm_bytes: Vec<u8>,
    ) -> Result<(), String> {
        let wasm_hash = wasm_hash.into();
        if wasm_hash.trim().is_empty() {
            return Err("micro_depot wasm hash is empty".to_string());
        }
        if wasm_bytes.is_empty() {
            return Err(format!(
                "micro_depot wasm bytes are empty for hash {wasm_hash}"
            ));
        }
        if let Some(existing) = self.rule_hooks.micro_depot_wasm_artifacts.get(&wasm_hash) {
            if existing != &wasm_bytes {
                return Err(format!(
                    "micro_depot artifact hash {wasm_hash} already registered with different bytes"
                ));
            }
            return Ok(());
        }
        self.rule_hooks
            .micro_depot_wasm_artifacts
            .insert(wasm_hash, wasm_bytes);
        Ok(())
    }

    pub fn set_micro_depot_wasm_module_from_registry<S>(
        &mut self,
        module_id: impl Into<String>,
        wasm_hash: impl Into<String>,
        entrypoint: impl Into<String>,
        limits: ModuleLimits,
        sandbox: Arc<Mutex<S>>,
    ) -> Result<(), String>
    where
        S: ModuleSandbox + Send + 'static,
    {
        let wasm_hash = wasm_hash.into();
        let wasm_bytes = self
            .rule_hooks
            .micro_depot_wasm_artifacts
            .get(&wasm_hash)
            .cloned()
            .ok_or_else(|| format!("micro_depot wasm artifact missing for hash {wasm_hash}"))?;
        self.set_micro_depot_wasm_module_evaluator(
            module_id, wasm_hash, entrypoint, wasm_bytes, limits, sandbox,
        );
        Ok(())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Stable install command seam preserves deterministic action argument order."
    )]
    pub(super) fn apply_install_micro_depot(
        &mut self,
        installer_agent_id: AgentId,
        facility_id: FacilityId,
        location_id: LocationId,
        owner_claim_id: String,
        regional_blocker_receipt_id: String,
        module_id: String,
        module_version: String,
        wasm_hash: String,
        entrypoint: String,
        service_radius_cm: i64,
        supported_resource_kinds: Vec<String>,
    ) -> WorldEventKind {
        if self
            .model
            .regional_infrastructure
            .contains_key(&facility_id)
        {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::FacilityAlreadyExists { facility_id },
            };
        }
        if !self.model.agents.contains_key(&installer_agent_id) {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::AgentNotFound {
                    agent_id: installer_agent_id,
                },
            };
        }
        if !self.model.locations.contains_key(&location_id) {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::LocationNotFound { location_id },
            };
        }
        if owner_claim_id.trim().is_empty()
            || regional_blocker_receipt_id.trim().is_empty()
            || module_id.trim().is_empty()
            || module_version.trim().is_empty()
            || wasm_hash.trim().is_empty()
            || entrypoint.trim().is_empty()
            || service_radius_cm <= 0
            || supported_resource_kinds.as_slice() != ["data"]
        {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::RuleDenied {
                    notes: vec![
                        "install_micro_depot requires owner claim, regional blocker receipt, module identity, entrypoint, positive radius, and canonical supported resources [data]"
                            .to_string(),
                    ],
                },
            };
        }
        if self.model.regional_infrastructure.values().any(|facility| {
            facility.kind == "micro_depot"
                && facility.location_id == location_id
                && facility.owner_claim_id == owner_claim_id
        }) {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "micro_depot already exists for claim {owner_claim_id} at location {location_id}"
                    )],
                },
            };
        }
        let owner = ResourceOwner::Agent {
            agent_id: installer_agent_id.clone(),
        };
        let commissioning = MicroDepotCommissioning::v2();
        for debit in &commissioning.install_cost_resources {
            if let Err(reason) = self.remove_from_owner(&owner, debit.kind, debit.amount) {
                return WorldEventKind::ActionRejected { reason };
            }
        }
        let facility = RegionalInfrastructure {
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
            service_radius_cm,
            supported_resource_kinds: supported_resource_kinds.clone(),
            measured_supply_schema_version: 2,
            inventory_revision: 0,
            available_units_by_kind: commissioning.inventory_by_kind.clone(),
            throughput_limit_units_per_epoch: commissioning.throughput_limit_units_per_epoch,
            throughput_epoch: 0,
            throughput_remaining_units: commissioning.throughput_remaining_units,
            upkeep_paid: true,
            last_proposal_hash: None,
            last_receipt_id: None,
            last_serviced_target_id: None,
        };
        self.model
            .regional_infrastructure
            .insert(facility_id.clone(), facility);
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
            install_cost_resources: commissioning.install_cost_resources,
            measured_supply_schema_version: 2,
            commissioning_sink_resources: commissioning.sink_resources,
            commissioned_inventory_by_kind: commissioning.inventory_by_kind,
            initial_throughput_limit_units_per_epoch: commissioning
                .throughput_limit_units_per_epoch,
            initial_throughput_remaining_units: commissioning.throughput_remaining_units,
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Stable repair command seam preserves deterministic action argument order."
    )]
    pub(super) fn apply_service_micro_depot_repair(
        &mut self,
        action_id: ActionId,
        agent_id: AgentId,
        facility_id: FacilityId,
        target_id: String,
        base_cost_class: MicroDepotPressureClass,
        base_risk_class: MicroDepotPressureClass,
        blocker_type: Option<String>,
    ) -> WorldEventKind {
        self.apply_service_micro_depot(
            action_id,
            agent_id,
            facility_id,
            target_id,
            MicroDepotActionKind::Repair,
            base_cost_class,
            base_risk_class,
            blocker_type,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Stable logistics command seam preserves deterministic action argument order."
    )]
    pub(super) fn apply_service_micro_depot_logistics(
        &mut self,
        action_id: ActionId,
        agent_id: AgentId,
        facility_id: FacilityId,
        target_id: String,
        base_cost_class: MicroDepotPressureClass,
        base_risk_class: MicroDepotPressureClass,
        blocker_type: Option<String>,
    ) -> WorldEventKind {
        self.apply_service_micro_depot(
            action_id,
            agent_id,
            facility_id,
            target_id,
            MicroDepotActionKind::Logistics,
            base_cost_class,
            base_risk_class,
            blocker_type,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Stable micro-depot command seam keeps validated transition inputs explicit."
    )]
    fn apply_service_micro_depot(
        &mut self,
        action_id: ActionId,
        agent_id: AgentId,
        facility_id: FacilityId,
        target_id: String,
        action_kind: MicroDepotActionKind,
        base_cost_class: MicroDepotPressureClass,
        base_risk_class: MicroDepotPressureClass,
        blocker_type: Option<String>,
    ) -> WorldEventKind {
        let Some(evaluator) = self.rule_hooks.micro_depot_wasm.clone() else {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::RuleDenied {
                    notes: vec!["micro_depot wasm evaluator is not configured".to_string()],
                },
            };
        };
        if !self.model.agents.contains_key(&agent_id) {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::AgentNotFound { agent_id },
            };
        }
        let Some(facility) = self
            .model
            .regional_infrastructure
            .get(&facility_id)
            .cloned()
        else {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::FacilityNotFound { facility_id },
            };
        };
        if facility.kind != "micro_depot" {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::RuleDenied {
                    notes: vec![format!("facility {} is not a micro_depot", facility_id)],
                },
            };
        }
        match self.ensure_micro_depot_owner(&facility_id, &agent_id) {
            Ok(()) => {}
            Err(reason) => return WorldEventKind::ActionRejected { reason },
        }
        if facility.status != "active" || !facility.upkeep_paid {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::RuleDenied {
                    notes: vec![format!("micro_depot {} is not active", facility_id)],
                },
            };
        }
        let Some(distance_to_target_cm) =
            self.micro_depot_distance_to_target(&facility, &target_id)
        else {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::RuleDenied {
                    notes: vec![format!("micro_depot target not found: {target_id}")],
                },
            };
        };
        let input = MicroDepotEvalInput {
            schema_version: "micro_depot.eval.v2".to_string(),
            module_id: facility.module_id.clone(),
            module_version: facility.module_version.clone(),
            action: MicroDepotActionContext {
                action_id,
                kind: action_kind,
                target_id: target_id.clone(),
                base_cost_class,
                base_risk_class,
                blocker_type,
            },
            player: MicroDepotPlayerContext {
                account_id: self
                    .player_binding_for_agent(&agent_id)
                    .unwrap_or(agent_id.as_str())
                    .to_string(),
                claim_id: facility.owner_claim_id.clone(),
            },
            depot: MicroDepotFacilityContext {
                facility_id: facility.facility_id.clone(),
                status: MicroDepotStatus::Active,
                owner_claim_id: facility.owner_claim_id.clone(),
                capacity_class: MicroDepotPressureClass::Medium,
                inventory_revision: facility.inventory_revision,
                current_epoch: facility.throughput_epoch,
                available_units_by_kind: facility.available_units_by_kind.clone(),
                throughput_remaining_units: facility.throughput_remaining_units,
                throughput_limit_units_per_epoch: facility.throughput_limit_units_per_epoch,
                supported_resource_kinds: facility.supported_resource_kinds.clone(),
                service_radius_cm: facility.service_radius_cm,
                upkeep_paid: facility.upkeep_paid,
            },
            context: MicroDepotRegionContext {
                distance_to_target_cm,
                resource_gap_class: base_cost_class,
                route_pressure_class: MicroDepotPressureClass::Medium,
                region_pressure_class: MicroDepotPressureClass::Medium,
            },
        };
        let preview = match evaluator(&input) {
            Ok(preview) => preview,
            Err(err) => {
                return WorldEventKind::ActionRejected {
                    reason: RejectReason::RuleDenied {
                        notes: vec![format!("micro_depot wasm quote failed: {err}")],
                    },
                };
            }
        };
        if preview.module_id != facility.module_id
            || preview.wasm_hash != facility.wasm_hash
            || preview.entrypoint != facility.entrypoint
        {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "micro_depot wasm identity mismatch for facility {}",
                        facility_id
                    )],
                },
            };
        }
        if preview.proposal.decision != MicroDepotDecision::Applicable {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "micro_depot proposal was not applicable: {:?}",
                        preview.proposal.decision
                    )],
                },
            };
        }
        let resource_debits = match micro_depot_resource_debits(&preview.proposal) {
            Ok(debits) => debits,
            Err(note) => {
                return WorldEventKind::ActionRejected {
                    reason: RejectReason::RuleDenied { notes: vec![note] },
                };
            }
        };
        if let Err(note) = ensure_micro_depot_supported_resources(
            &facility.supported_resource_kinds,
            &resource_debits,
        ) {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::RuleDenied { notes: vec![note] },
            };
        }
        let total_units = match resource_debits
            .iter()
            .try_fold(0_i64, |total, debit| total.checked_add(debit.units))
        {
            Some(total) => total,
            None => {
                return WorldEventKind::ActionRejected {
                    reason: RejectReason::RuleDenied {
                        notes: vec!["micro_depot resource debit total overflow".to_string()],
                    },
                };
            }
        };
        if total_units > facility.throughput_remaining_units {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "DEPOT_THROUGHPUT_EXHAUSTED required_units={total_units} remaining_units={}",
                        facility.throughput_remaining_units
                    )],
                },
            };
        }
        for debit in &resource_debits {
            let available = facility
                .available_units_by_kind
                .get(micro_depot_resource_kind_label(debit.resource_kind))
                .copied()
                .unwrap_or(0);
            if debit.units > available {
                return WorldEventKind::ActionRejected {
                    reason: RejectReason::RuleDenied {
                        notes: vec![format!(
                            "DEPOT_INVENTORY_INSUFFICIENT resource_kind={} required_units={} available_units={available}",
                            micro_depot_resource_kind_label(debit.resource_kind),
                            debit.units
                        )],
                    },
                };
            }
        }

        let receipt_id = format!("micro-depot:{facility_id}:{action_id}");
        let inventory_units_before_by_kind = facility.available_units_by_kind.clone();
        let inventory_revision_before = facility.inventory_revision;
        let Some(inventory_revision_after) = inventory_revision_before.checked_add(1) else {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::RuleDenied {
                    notes: vec!["micro_depot inventory revision overflow".to_string()],
                },
            };
        };
        let throughput_units_before = facility.throughput_remaining_units;
        let throughput_units_after = throughput_units_before - total_units;
        let mut inventory_units_after_by_kind = inventory_units_before_by_kind.clone();
        for debit in &resource_debits {
            let kind = micro_depot_resource_kind_label(debit.resource_kind).to_string();
            *inventory_units_after_by_kind.entry(kind).or_default() -= debit.units;
        }
        if let Some(stored) = self.model.regional_infrastructure.get_mut(&facility_id) {
            stored.available_units_by_kind = inventory_units_after_by_kind.clone();
            stored.throughput_remaining_units = throughput_units_after;
            stored.inventory_revision = inventory_revision_after;
            stored.last_proposal_hash = Some(preview.proposal.proposal_hash.clone());
            stored.last_receipt_id = Some(receipt_id.clone());
            stored.last_serviced_target_id = Some(target_id.clone());
        }
        WorldEventKind::MicroDepotServiceApplied {
            facility_id,
            action_id,
            agent_id,
            target_id,
            action_kind: micro_depot_action_kind_label(action_kind).to_string(),
            schema_version: input.schema_version,
            module_id: preview.module_id,
            module_version: facility.module_version,
            wasm_hash: preview.wasm_hash,
            entrypoint: preview.entrypoint,
            proposal_hash: preview.proposal.proposal_hash,
            receipt_id,
            cost_delta_class: micro_depot_delta_class_label(preview.effect.cost_delta_class)
                .to_string(),
            risk_delta_class: micro_depot_delta_class_label(preview.effect.risk_delta_class)
                .to_string(),
            wait_delta_class: micro_depot_delta_class_label(preview.effect.wait_delta_class)
                .to_string(),
            blocker_change: preview.effect.blocker_change,
            consumed_resources: resource_debits
                .iter()
                .map(|debit| MicroDepotResourceDebit {
                    kind: debit.resource_kind,
                    amount: debit.units,
                })
                .collect(),
            evaluated_epoch: facility.throughput_epoch,
            inventory_revision_before,
            inventory_revision_after,
            resource_debits,
            inventory_units_before_by_kind,
            inventory_units_after_by_kind,
            throughput_units_before,
            throughput_units_after,
            explanation_code: preview.effect.explanation_code,
        }
    }

    pub(super) fn apply_pay_micro_depot_upkeep(
        &mut self,
        agent_id: AgentId,
        facility_id: FacilityId,
    ) -> WorldEventKind {
        match self.ensure_micro_depot_owner(&facility_id, &agent_id) {
            Ok(()) => {}
            Err(reason) => return WorldEventKind::ActionRejected { reason },
        }
        if self
            .model
            .regional_infrastructure
            .get(&facility_id)
            .is_some_and(measured_micro_depot_inventory_depleted)
        {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::RuleDenied {
                    notes: vec![
                        "DEPOT_INVENTORY_INSUFFICIENT required_units=1 available_units=0"
                            .to_string(),
                    ],
                },
            };
        }
        let owner = ResourceOwner::Agent {
            agent_id: agent_id.clone(),
        };
        let consumed_resources = vec![MicroDepotResourceDebit {
            kind: ResourceKind::Data,
            amount: MICRO_DEPOT_UPKEEP_DATA_COST,
        }];
        for debit in &consumed_resources {
            if let Err(reason) = self.remove_from_owner(&owner, debit.kind, debit.amount) {
                return WorldEventKind::ActionRejected { reason };
            }
        }
        let Some(facility) = self.model.regional_infrastructure.get_mut(&facility_id) else {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::FacilityNotFound { facility_id },
            };
        };
        facility.status = "active".to_string();
        facility.upkeep_paid = true;
        let receipt_id = format!("micro-depot-upkeep:{facility_id}:{}", self.time);
        facility.last_receipt_id = Some(receipt_id.clone());
        WorldEventKind::MicroDepotUpkeepPaid {
            facility_id,
            agent_id,
            receipt_id,
            consumed_resources,
        }
    }

    pub(super) fn apply_suspend_micro_depot(
        &mut self,
        agent_id: AgentId,
        facility_id: FacilityId,
        reason: String,
    ) -> WorldEventKind {
        match self.ensure_micro_depot_owner(&facility_id, &agent_id) {
            Ok(()) => {}
            Err(reason) => return WorldEventKind::ActionRejected { reason },
        }
        let Some(facility) = self.model.regional_infrastructure.get_mut(&facility_id) else {
            return WorldEventKind::ActionRejected {
                reason: RejectReason::FacilityNotFound { facility_id },
            };
        };
        facility.status = "suspended".to_string();
        facility.upkeep_paid = false;
        WorldEventKind::MicroDepotSuspended {
            facility_id,
            agent_id,
            reason,
        }
    }

    pub(super) fn apply_reclaim_micro_depot(
        &mut self,
        agent_id: AgentId,
        facility_id: FacilityId,
    ) -> WorldEventKind {
        match self.ensure_micro_depot_owner(&facility_id, &agent_id) {
            Ok(()) => {}
            Err(reason) => return WorldEventKind::ActionRejected { reason },
        }
        self.model.regional_infrastructure.remove(&facility_id);
        WorldEventKind::MicroDepotReclaimed {
            facility_id,
            agent_id,
        }
    }
}
