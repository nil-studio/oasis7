//! Runtime execution, journal-replayable event emission, held-buffer overflow
//! parking/draining, and read-only query adapters for M4 `CommissionCapability`
//! and `OutputContainerSpec` dual byproduct clearance (`#9839`, `§6.9`).

use std::collections::{BTreeMap, BTreeSet};

use oasis7_agent_api::world_action::{
    BackfillSlagSubgradeRequestV1, BackfillTargetV1, ByproductClearanceQuoteV1,
    CapabilityBackpressureCommandV1, ClearByproductToSinkRequestV1,
    FactoryCapabilityBackpressureViewV1, M4_CAPABILITY_BACKPRESSURE_STATE_KEY,
    MaterialTransitPriority, MicroDepotDeploymentReadinessV1, ResourceKind,
    SlagSubgradeBackfillQuoteV1, SourceAssessmentFreshnessViewV1,
    decode_capability_backpressure_body_action,
};
use oasis7_wasm_abi::{MaterialStack, ModuleStateUpdate};

use crate::world::World;
use crate::world_event::ModuleRuntimeChargeEvent;
use crate::{
    ActionEnvelope, ActionId, CausedBy, DomainEvent, MaterialLedgerId, RecipeJobState,
    RejectReason, WorldError, WorldEventBody,
};

fn deterministic_buffer_transfer_id(tag: &str, job_id: ActionId, kind: &str) -> ActionId {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"oasis7.m4.output_buffer_transfer.v1:");
    hasher.update(tag.as_bytes());
    hasher.update(&job_id.to_le_bytes());
    hasher.update(kind.as_bytes());
    let digest = hasher.finalize();
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&digest.as_bytes()[..8]);
    u64::from_le_bytes(bytes) | (1u64 << 62)
}

fn aggregate_positive_stacks(stacks: &[MaterialStack]) -> Option<BTreeMap<String, i64>> {
    let mut out = BTreeMap::<String, i64>::new();
    for stack in stacks {
        if stack.amount < 0 {
            return None;
        }
        if stack.amount > 0 && !stack.kind.trim().is_empty() {
            let cur = out.entry(stack.kind.clone()).or_default();
            *cur = cur.checked_add(stack.amount)?;
        }
    }
    Some(out)
}

impl World {
    // dark: #9839
    /// Project unified [`FactoryCapabilityBackpressureViewV1`] for Viewer and pure API parity.
    pub fn factory_capability_backpressure_view(
        &self,
        operator_agent_id: &str,
        factory_id: &str,
    ) -> Option<FactoryCapabilityBackpressureViewV1> {
        self.state
            .project_factory_capability_backpressure_view(operator_agent_id, factory_id)
    }

    // dark: #9839
    /// Read-only quote for `ClearByproductToSink`.
    pub fn quote_clear_byproduct_to_sink(
        &self,
        operator_agent_id: &str,
        factory_id: &str,
        kind: &str,
        requested_amount: i64,
    ) -> ByproductClearanceQuoteV1 {
        self.state.quote_clear_byproduct_to_sink(
            operator_agent_id,
            factory_id,
            kind,
            requested_amount,
        )
    }

    // dark: #9839
    /// Read-only quote for `BackfillSlagSubgrade`.
    pub fn quote_backfill_slag_subgrade(
        &self,
        operator_agent_id: &str,
        slag_ledger: &MaterialLedgerId,
        consume_ledger: &MaterialLedgerId,
        target: &BackfillTargetV1,
        requested_structural_frame_offset: i64,
    ) -> SlagSubgradeBackfillQuoteV1 {
        self.state.quote_backfill_slag_subgrade(
            operator_agent_id,
            slag_ledger,
            consume_ledger,
            target,
            requested_structural_frame_offset,
        )
    }

    // dark: #9839
    /// Evaluate `source_assessment` freshness TTL and hazard forecast eligibility.
    pub fn source_assessment_freshness_view(
        &self,
        observer_agent_id: &str,
        target_scope_id: &str,
        assessed_tick: u64,
        base_ttl_ticks: u64,
    ) -> SourceAssessmentFreshnessViewV1 {
        self.state.evaluate_source_assessment_freshness(
            observer_agent_id,
            target_scope_id,
            assessed_tick,
            base_ttl_ticks,
        )
    }

    // dark: #9839
    /// Validate joint `FactoryCore` + `Data` readiness for `micro_depot` deployment.
    pub fn quote_micro_depot_deployment_readiness(
        &self,
        operator_agent_id: &str,
        site_id: &str,
        consume_ledger: &MaterialLedgerId,
        required_data_cost: i64,
    ) -> MicroDepotDeploymentReadinessV1 {
        self.state.validate_micro_depot_deployment_prerequisites(
            operator_agent_id,
            site_id,
            consume_ledger,
            required_data_cost,
        )
    }

    pub(in crate::world) fn try_apply_capability_backpressure_body_action(
        &mut self,
        envelope: &ActionEnvelope,
    ) -> Result<bool, WorldError> {
        let Some((operator_raw, decoded)) =
            decode_capability_backpressure_body_action(&envelope.action)
        else {
            return Ok(false);
        };
        let operator_agent_id = operator_raw.to_string();
        let action_id = envelope.id;
        let caused_by = Some(CausedBy::Action(action_id));

        if !self.state.agents.contains_key(&operator_agent_id) {
            self.append_action_accepted_event(envelope)?;
            let event_id = self.append_event(
                WorldEventBody::Domain(DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::AgentNotFound {
                        agent_id: operator_agent_id,
                    },
                }),
                caused_by,
            )?;
            self.finalize_safe_alternative(envelope, event_id)?;
            return Ok(true);
        }

        let command = match decoded {
            Ok(cmd) => cmd,
            Err(reason) => {
                return self.reject_capability_backpressure_action(envelope, reason);
            }
        };

        match command {
            CapabilityBackpressureCommandV1::CommissionCapability {
                request_id,
                consume_ledger,
                host_target,
                kind,
                service_units_override,
            } => {
                let already_commissioned = self
                    .state
                    .capability_backpressure_registry()?
                    .commissioned_receipts
                    .contains_key(&request_id);
                let mut preview = self.state.clone();
                let (_, transfer_event, encoded) = match preview.execute_commission_capability(
                    action_id,
                    &request_id,
                    &operator_agent_id,
                    &consume_ledger,
                    &host_target,
                    kind,
                    service_units_override,
                    self.state.time,
                ) {
                    Ok(ok) => ok,
                    Err(err) => {
                        return self
                            .reject_capability_backpressure_action(envelope, format!("{err:?}"));
                    }
                };
                self.append_action_accepted_event(envelope)?;
                if !already_commissioned {
                    self.append_event(WorldEventBody::Domain(transfer_event), caused_by.clone())?;
                }
                let mut last_event_id = self.append_capability_registry_state_event(
                    format!("commission:{action_id}:{request_id}"),
                    encoded,
                    caused_by.clone(),
                )?;
                if let Some(released_id) =
                    self.drain_held_factory_outputs_for_ledger(&consume_ledger, caused_by)?
                {
                    last_event_id = released_id;
                }
                self.finalize_safe_alternative(envelope, last_event_id)?;
                Ok(true)
            }
            CapabilityBackpressureCommandV1::ConfigureFactoryOutputContainer {
                factory_id,
                spec,
            } => {
                if let Err(err) = self
                    .state
                    .authorize_factory_output_container_update(&operator_agent_id, &factory_id)
                {
                    return self
                        .reject_capability_backpressure_action(envelope, format!("{err:?}"));
                }
                let mut preview = self.state.clone();
                let encoded = match preview.set_factory_output_container_spec(&factory_id, spec) {
                    Ok(bytes) => bytes,
                    Err(err) => {
                        return self
                            .reject_capability_backpressure_action(envelope, format!("{err:?}"));
                    }
                };
                self.append_action_accepted_event(envelope)?;
                let mut last_event_id = self.append_capability_registry_state_event(
                    format!("configure-container:{action_id}:{factory_id}"),
                    encoded,
                    caused_by.clone(),
                )?;
                if let Some(released_id) =
                    self.release_held_factory_outputs_via_events(&factory_id, caused_by)?
                {
                    last_event_id = released_id;
                }
                self.finalize_safe_alternative(envelope, last_event_id)?;
                Ok(true)
            }
            CapabilityBackpressureCommandV1::ClearByproductToSink(request) => {
                self.apply_clear_byproduct_command(envelope, &operator_agent_id, &request)
            }
            CapabilityBackpressureCommandV1::BackfillSlagSubgrade(request) => {
                self.apply_backfill_slag_command(envelope, &operator_agent_id, &request)
            }
            CapabilityBackpressureCommandV1::DeployMicroDepotWithFactoryCore {
                request_id,
                facility_id,
                site_id,
                consume_ledger,
                data_cost_override,
            } => {
                let already_deployed = self
                    .state
                    .capability_backpressure_registry()?
                    .micro_depot_receipts
                    .contains_key(&request_id);
                let mut preview = self.state.clone();
                let (receipt, transfer_event, encoded) = match preview
                    .execute_deploy_micro_depot_with_factory_core(
                        action_id,
                        &request_id,
                        &facility_id,
                        &operator_agent_id,
                        &site_id,
                        &consume_ledger,
                        data_cost_override,
                        self.state.time,
                    ) {
                    Ok(ok) => ok,
                    Err(err) => {
                        return self
                            .reject_capability_backpressure_action(envelope, format!("{err:?}"));
                    }
                };
                self.append_action_accepted_event(envelope)?;
                if !already_deployed {
                    if let Some(ev) = transfer_event {
                        self.append_event(WorldEventBody::Domain(ev), caused_by.clone())?;
                    }
                    if receipt.data_cost_paid > 0 {
                        self.append_event(
                            WorldEventBody::ModuleRuntimeCharged(ModuleRuntimeChargeEvent {
                                module_id: M4_CAPABILITY_BACKPRESSURE_STATE_KEY.to_string(),
                                trace_id: format!("micro-depot:{action_id}:{request_id}"),
                                payer_agent_id: operator_agent_id,
                                compute_fee_kind: ResourceKind::Data,
                                compute_fee_amount: receipt.data_cost_paid,
                                electricity_fee_kind: ResourceKind::Electricity,
                                electricity_fee_amount: 0,
                                input_bytes: 0,
                                output_bytes: 0,
                                effect_count: 0,
                                emit_count: 1,
                            }),
                            caused_by.clone(),
                        )?;
                    }
                }
                let mut last_event_id = self.append_capability_registry_state_event(
                    format!("micro-depot-state:{action_id}:{request_id}"),
                    encoded,
                    caused_by.clone(),
                )?;
                if let Some(released_id) =
                    self.drain_held_factory_outputs_for_ledger(&consume_ledger, caused_by)?
                {
                    last_event_id = released_id;
                }
                self.finalize_safe_alternative(envelope, last_event_id)?;
                Ok(true)
            }
        }
    }

    fn apply_clear_byproduct_command(
        &mut self,
        envelope: &ActionEnvelope,
        operator_agent_id: &str,
        request: &ClearByproductToSinkRequestV1,
    ) -> Result<bool, WorldError> {
        let action_id = envelope.id;
        let caused_by = Some(CausedBy::Action(action_id));
        let already_cleared = self
            .state
            .capability_backpressure_registry()?
            .byproduct_clearance_receipts
            .contains_key(&request.request_id);
        let mut preview = self.state.clone();
        let (receipt, transfer_event, encoded) = match preview.execute_clear_byproduct_to_sink(
            action_id,
            operator_agent_id,
            request,
            self.state.time,
        ) {
            Ok(ok) => ok,
            Err(err) => {
                return self.reject_capability_backpressure_action(envelope, format!("{err:?}"));
            }
        };

        self.append_action_accepted_event(envelope)?;
        if !already_cleared {
            self.append_event(WorldEventBody::Domain(transfer_event), caused_by.clone())?;
            if receipt.electricity_cost > 0 {
                self.append_event(
                    WorldEventBody::ModuleRuntimeCharged(ModuleRuntimeChargeEvent {
                        module_id: M4_CAPABILITY_BACKPRESSURE_STATE_KEY.to_string(),
                        trace_id: format!("clear-byproduct:{action_id}:{}", request.request_id),
                        payer_agent_id: operator_agent_id.to_string(),
                        compute_fee_kind: ResourceKind::Data,
                        compute_fee_amount: 0,
                        electricity_fee_kind: ResourceKind::Electricity,
                        electricity_fee_amount: receipt.electricity_cost,
                        input_bytes: 0,
                        output_bytes: 0,
                        effect_count: 0,
                        emit_count: 1,
                    }),
                    caused_by.clone(),
                )?;
            }
        }
        let mut last_event_id = self.append_capability_registry_state_event(
            format!("clear-byproduct-state:{action_id}:{}", request.request_id),
            encoded,
            caused_by.clone(),
        )?;
        if let Some(released_id) =
            self.release_held_factory_outputs_via_events(&request.factory_id, caused_by)?
        {
            last_event_id = released_id;
        }
        self.finalize_safe_alternative(envelope, last_event_id)?;
        Ok(true)
    }

    fn apply_backfill_slag_command(
        &mut self,
        envelope: &ActionEnvelope,
        operator_agent_id: &str,
        request: &BackfillSlagSubgradeRequestV1,
    ) -> Result<bool, WorldError> {
        let action_id = envelope.id;
        let caused_by = Some(CausedBy::Action(action_id));
        let existing_backfill = self
            .state
            .capability_backpressure_registry()?
            .slag_backfill_receipts
            .get(&request.request_id)
            .cloned();
        let already_settled = existing_backfill.is_some();
        let build_job_id = match &existing_backfill {
            Some(existing) => existing.build_job_id,
            None => {
                matches!(request.target, BackfillTargetV1::BuildFactory { .. }).then_some(action_id)
            }
        };

        let mut preview_world = self.clone();
        let (_, adjusted_spec, transfer_events, encoded) = match preview_world
            .state
            .execute_backfill_slag_subgrade(
                action_id,
                build_job_id,
                operator_agent_id,
                request,
                self.state.time,
            ) {
            Ok(ok) => ok,
            Err(err) => {
                return self.reject_capability_backpressure_action(envelope, format!("{err:?}"));
            }
        };

        let operator_string = operator_agent_id.to_string();
        if !already_settled
            && let (BackfillTargetV1::BuildFactory { site_id, .. }, Some(spec)) =
                (&request.target, adjusted_spec.as_ref())
        {
            let build_preview = preview_world.build_factory_to_event(
                action_id,
                &operator_string,
                site_id,
                spec,
                true,
            )?;
            if let WorldEventBody::Domain(DomainEvent::ActionRejected { reason, .. }) =
                build_preview
            {
                self.append_action_accepted_event(envelope)?;
                let event_id = self.append_event(
                    WorldEventBody::Domain(DomainEvent::ActionRejected { action_id, reason }),
                    caused_by,
                )?;
                self.finalize_safe_alternative(envelope, event_id)?;
                return Ok(true);
            }
        }

        self.append_action_accepted_event(envelope)?;
        if !already_settled {
            for ev in transfer_events {
                self.append_event(WorldEventBody::Domain(ev), caused_by.clone())?;
            }
            if let (BackfillTargetV1::BuildFactory { site_id, .. }, Some(spec)) =
                (&request.target, adjusted_spec.as_ref())
            {
                self.install_staged_industrial(
                    &crate::domains::industrial::staged_writes::StagedFactoryConstruction {
                        action_id,
                        builder_agent_id: &operator_string,
                        site_id,
                        spec,
                        validate_materials: true,
                        module_id: None,
                    },
                    caused_by.clone(),
                )?;
            }
        }
        let mut last_event_id = self.append_capability_registry_state_event(
            format!("slag-backfill-state:{action_id}:{}", request.request_id),
            encoded,
            caused_by.clone(),
        )?;
        for ledger in [&request.slag_ledger, &request.consume_ledger] {
            if let Some(released_id) =
                self.drain_held_factory_outputs_for_ledger(ledger, caused_by.clone())?
            {
                last_event_id = released_id;
            }
        }
        self.finalize_safe_alternative(envelope, last_event_id)?;
        Ok(true)
    }

    fn reject_capability_backpressure_action(
        &mut self,
        envelope: &ActionEnvelope,
        note: String,
    ) -> Result<bool, WorldError> {
        let action_id = envelope.id;
        self.append_action_accepted_event(envelope)?;
        let event_id = self.append_event(
            WorldEventBody::Domain(DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied { notes: vec![note] },
            }),
            Some(CausedBy::Action(action_id)),
        )?;
        self.finalize_safe_alternative(envelope, event_id)?;
        Ok(true)
    }

    fn append_capability_registry_state_event(
        &mut self,
        trace_id: String,
        state: Vec<u8>,
        caused_by: Option<CausedBy>,
    ) -> Result<crate::WorldEventId, WorldError> {
        self.append_event(
            WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
                module_id: M4_CAPABILITY_BACKPRESSURE_STATE_KEY.to_string(),
                trace_id,
                state,
            }),
            caused_by,
        )
    }

    pub(in crate::world) fn park_completed_recipe_outputs_in_held_buffer(
        &mut self,
        job: &RecipeJobState,
    ) -> Result<(), WorldError> {
        let combined: Vec<MaterialStack> = job
            .produce
            .iter()
            .chain(job.byproducts.iter())
            .filter(|s| s.amount > 0 && !s.kind.trim().is_empty())
            .cloned()
            .collect();
        let Some(deltas) = aggregate_positive_stacks(&combined) else {
            return Ok(());
        };
        if deltas.is_empty() {
            return Ok(());
        }
        let buffer_ledger = crate::WorldState::factory_output_buffer_ledger(&job.factory_id);
        for (kind, amount) in &deltas {
            let transfer_id = deterministic_buffer_transfer_id("park", job.job_id, kind);
            self.append_event(
                WorldEventBody::Domain(DomainEvent::MaterialTransferred {
                    transfer_id: Some(transfer_id),
                    requester_agent_id: job.requester_agent_id.clone(),
                    from_ledger: job.output_ledger.clone(),
                    to_ledger: buffer_ledger.clone(),
                    kind: kind.clone(),
                    amount: *amount,
                    distance_km: 0,
                    priority: MaterialTransitPriority::Standard,
                    route_id: None,
                }),
                None,
            )?;
        }
        let held_stacks: Vec<MaterialStack> = deltas
            .into_iter()
            .map(|(kind, amount)| MaterialStack::new(kind, amount))
            .collect();
        let mut preview = self.state.clone();
        let (_, encoded) = preview.hold_factory_output_in_buffer(
            job.job_id,
            &job.factory_id,
            &job.recipe_id,
            &job.output_ledger,
            held_stacks,
            "container_shrunk_mid_flight",
            self.state.time,
        )?;
        self.append_capability_registry_state_event(
            format!("hold-output:{}:{}", job.factory_id, job.job_id),
            encoded,
            None,
        )?;
        Ok(())
    }

    pub(in crate::world) fn release_held_factory_outputs_via_events(
        &mut self,
        factory_id: &str,
        caused_by: Option<CausedBy>,
    ) -> Result<Option<crate::WorldEventId>, WorldError> {
        let mut registry = self.state.capability_backpressure_registry()?;
        let held_job_ids: Vec<u64> = registry
            .buffer_held_outputs
            .iter()
            .filter(|(_, held)| held.factory_id == factory_id)
            .map(|(job_id, _)| *job_id)
            .collect();
        if held_job_ids.is_empty() {
            return Ok(None);
        }
        let buffer_ledger = crate::WorldState::factory_output_buffer_ledger(factory_id);
        let requester_id = self
            .state
            .factories
            .get(factory_id)
            .map(|f| f.builder_agent_id.clone())
            .unwrap_or_else(|| "system".to_string());
        let mut released_any = false;

        for job_id in held_job_ids {
            let candidate = registry.buffer_held_outputs[&job_id].clone();
            if self
                .state
                .check_factory_output_container_capacity_excluding_held(
                    factory_id,
                    &candidate.held_stacks,
                )
                .is_err()
            {
                continue;
            }
            let Some(deltas) = aggregate_positive_stacks(&candidate.held_stacks) else {
                continue;
            };
            let buffer_and_dest_valid = deltas.iter().all(|(kind, &delta)| {
                self.ledger_material_balance(&buffer_ledger, kind) >= delta
                    && self
                        .ledger_material_balance(&candidate.output_ledger, kind)
                        .checked_add(delta)
                        .is_some()
            });
            if !buffer_and_dest_valid {
                continue;
            }
            for (kind, delta) in deltas {
                let transfer_id = deterministic_buffer_transfer_id("release", job_id, &kind);
                self.append_event(
                    WorldEventBody::Domain(DomainEvent::MaterialTransferred {
                        transfer_id: Some(transfer_id),
                        requester_agent_id: requester_id.clone(),
                        from_ledger: buffer_ledger.clone(),
                        to_ledger: candidate.output_ledger.clone(),
                        kind,
                        amount: delta,
                        distance_km: 0,
                        priority: MaterialTransitPriority::Standard,
                        route_id: None,
                    }),
                    caused_by.clone(),
                )?;
            }
            registry.buffer_held_outputs.remove(&job_id);
            released_any = true;
        }

        if !released_any {
            return Ok(None);
        }
        let encoded = registry.encode_bytes();
        let event_id = self.append_capability_registry_state_event(
            format!("release-held-outputs:{factory_id}:{}", self.state.time),
            encoded,
            caused_by,
        )?;
        Ok(Some(event_id))
    }

    pub(in crate::world) fn drain_held_outputs_after_domain_event(
        &mut self,
        event_body: &WorldEventBody,
        caused_by: Option<CausedBy>,
    ) -> Result<(), WorldError> {
        if let WorldEventBody::Domain(
            DomainEvent::MaterialTransferred { from_ledger, .. }
            | DomainEvent::MaterialTransitStarted { from_ledger, .. }
            | DomainEvent::RecipeStarted {
                consume_ledger: from_ledger,
                ..
            }
            | DomainEvent::FactoryMaintained {
                consume_ledger: from_ledger,
                ..
            }
            | DomainEvent::FactoryBuildStarted {
                consume_ledger: from_ledger,
                ..
            },
        ) = event_body
        {
            let _ = self.drain_held_factory_outputs_for_ledger(from_ledger, caused_by)?;
        }
        Ok(())
    }

    pub(in crate::world) fn drain_held_factory_outputs_for_ledger(
        &mut self,
        ledger: &MaterialLedgerId,
        caused_by: Option<CausedBy>,
    ) -> Result<Option<crate::WorldEventId>, WorldError> {
        if !self.state.has_held_factory_outputs_for_ledger(ledger) {
            return Ok(None);
        }
        let factory_ids: BTreeSet<String> = self
            .state
            .capability_backpressure_registry()?
            .buffer_held_outputs
            .values()
            .filter(|held| &held.output_ledger == ledger)
            .map(|held| held.factory_id.clone())
            .collect();
        let mut last_released = None;
        for factory_id in factory_ids {
            if let Some(released_id) =
                self.release_held_factory_outputs_via_events(&factory_id, caused_by.clone())?
            {
                last_released = Some(released_id);
            }
        }
        Ok(last_released)
    }
}
