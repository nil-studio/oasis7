//! Event-effect projection and infallible commit installation for `TrustedCommandStage`.

use super::*;

impl<'a> TrustedCommandStage<'a> {
    pub(in crate::world) fn apply_event_effects(
        &mut self,
        body: &WorldEventBody,
    ) -> Result<(), WorldError> {
        match body {
            WorldEventBody::CapabilityAuthorization(
                CapabilityAuthorizationEvent::CommandCommitted { .. }
                | CapabilityAuthorizationEvent::InvocationContextInstalled { .. }
                | CapabilityAuthorizationEvent::EffectReceiptCommitted { .. },
            ) => {}
            WorldEventBody::CapabilityAuthorization(
                CapabilityAuthorizationEvent::WorldServiceIntentRecorded { key, .. },
            ) if crate::is_durable_outbox_journal_key(key)
                || crate::is_institution_migration_journal_key(key) => {}
            WorldEventBody::ReceiptAppended(_) => {}
            WorldEventBody::PolicyDecisionRecorded(_) => {}
            WorldEventBody::ModuleEmitted(event) => {
                if self.control.is_indexed() {
                    self.apply_indexed_visual_event(event)?;
                } else if let Some(next) = self
                    .base
                    .state
                    .prepare_module_visual_event_at_with_entities(
                        event,
                        self.base.state.time,
                        &self.module_visual_entities,
                    )?
                {
                    self.module_visual_entities = next;
                }
            }
            WorldEventBody::ModuleStateUpdated(update) => {
                if let CommandControl::Indexed(io) = self.control {
                    let entries = self
                        .module_states
                        .len()
                        .checked_add(1)
                        .ok_or(WorldError::JournalMismatch)?;
                    let height = usize::BITS as usize - entries.leading_zeros() as usize;
                    let probes = (height + 2)
                        .checked_mul(12)
                        .ok_or(WorldError::JournalMismatch)?;
                    let work = probes
                        .checked_mul(update.module_id.len())
                        .and_then(|n| n.checked_mul(2))
                        .and_then(|n| n.checked_add(update.state.len()))
                        .ok_or(WorldError::JournalMismatch)?;
                    io.charge_work_at_depth(probes as u64, work as u64, 2)?;
                    let bytes =
                        oasis7_proto::memory_budget::requested_btree_bytes::<String, Vec<u8>>(
                            entries,
                        )
                        .and_then(|n| n.checked_add(update.module_id.len()))
                        .and_then(|n| n.checked_add(update.state.len()))
                        .ok_or(WorldError::JournalMismatch)?;
                    self.merge_indexed_fee(io.reserve_owned(bytes)?)?;
                }
                self.module_states
                    .insert(update.module_id.clone(), update.state.clone());
            }
            WorldEventBody::ModuleRuntimeCharged(charge) => {
                self.apply_module_runtime_charge(charge)?;
            }
            WorldEventBody::EffectQueued(intent) => {
                self.push_pending_effect(intent)?;
            }
            WorldEventBody::Domain(crate::DomainEvent::ModuleTickScheduleUpdated {
                instance_id,
                next_tick,
            }) => match next_tick {
                Some(wake) => {
                    self.module_tick_schedule.insert(instance_id.clone(), *wake);
                }
                None => {
                    self.module_tick_schedule.remove(instance_id);
                }
            },
            _ => {
                return Err(crate::world::capability_authorization::deny(
                    "trusted command stage received unsupported event body",
                ));
            }
        }
        Ok(())
    }

    pub(in crate::world) fn try_charge_module_runtime(
        &mut self,
        module_id: &str,
        trace_id: &str,
        manifest: &ModuleManifest,
        input_bytes: u64,
        output: &ModuleOutput,
    ) -> Result<(), ModuleCallFailure> {
        let Some(payer_agent_id) = self
            .base
            .state
            .module_artifact_owners
            .get(manifest.wasm_hash.as_str())
            .filter(|owner| self.base.state.agents.contains_key(owner.as_str()))
        else {
            return Ok(());
        };

        let (available_compute, available_electricity) = self
            .agent_updates
            .get(payer_agent_id)
            .or_else(|| self.base.state.agents.get(payer_agent_id))
            .map(|cell| {
                (
                    cell.state.resources.get(ResourceKind::Data),
                    cell.state.resources.get(ResourceKind::Electricity),
                )
            })
            .unwrap_or((0, 0));
        use super::module_charge::{
            RuntimeChargeDecision, RuntimeChargePayer, plan_runtime_charge,
        };
        let plan = match plan_runtime_charge(
            Some(RuntimeChargePayer {
                id: payer_agent_id,
                compute: available_compute,
                electricity: available_electricity,
            }),
            input_bytes,
            output,
        ) {
            RuntimeChargeDecision::Skip => return Ok(()),
            RuntimeChargeDecision::Insufficient(plan) => {
                return Err(plan.legacy_insufficient(module_id, trace_id));
            }
            RuntimeChargeDecision::Charge(plan) => plan,
        };

        self.append_event(WorldEventBody::ModuleRuntimeCharged(
            ModuleRuntimeChargeEvent {
                module_id: module_id.to_string(),
                trace_id: trace_id.to_string(),
                payer_agent_id: plan.payer.id.to_owned(),
                compute_fee_kind: ResourceKind::Data,
                compute_fee_amount: plan.compute,
                electricity_fee_kind: ResourceKind::Electricity,
                electricity_fee_amount: plan.electricity,
                input_bytes: plan.input_bytes,
                output_bytes: plan.output_bytes,
                effect_count: plan.effect_count,
                emit_count: plan.emit_count,
            },
        ))
        .map_err(|err| ModuleCallFailure {
            module_id: module_id.to_string(),
            trace_id: trace_id.to_string(),
            code: ModuleCallErrorCode::PolicyDenied,
            detail: format!("module runtime fee apply failed: {err:?}"),
        })?;
        Ok(())
    }

    pub(in crate::world) fn push_pending_effect(
        &mut self,
        intent: &EffectIntent,
    ) -> Result<(), WorldError> {
        self.control.push_effect(intent)
    }

    pub(in crate::world) fn apply_module_runtime_charge(
        &mut self,
        charge: &ModuleRuntimeChargeEvent,
    ) -> Result<(), WorldError> {
        if self.control.is_indexed() {
            return self.apply_indexed_module_runtime_charge(charge);
        }
        if charge.compute_fee_amount < 0 || charge.electricity_fee_amount < 0 {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "module runtime fee must be >= 0: compute={} electricity={}",
                    charge.compute_fee_amount, charge.electricity_fee_amount
                ),
            });
        }
        let mut cell = self
            .agent_updates
            .get(&charge.payer_agent_id)
            .cloned()
            .or_else(|| self.base.state.agents.get(&charge.payer_agent_id).cloned())
            .ok_or_else(|| WorldError::AgentNotFound {
                agent_id: charge.payer_agent_id.clone(),
            })?;
        let available_compute = cell.state.resources.get(charge.compute_fee_kind);
        let available_electricity = cell.state.resources.get(charge.electricity_fee_kind);
        if available_compute < charge.compute_fee_amount {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "module runtime compute fee debit failed: payer={} kind={:?} amount={} err=Insufficient",
                    charge.payer_agent_id, charge.compute_fee_kind, charge.compute_fee_amount
                ),
            });
        }
        if available_electricity < charge.electricity_fee_amount {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "module runtime electricity fee debit failed: payer={} kind={:?} amount={} err=Insufficient",
                    charge.payer_agent_id,
                    charge.electricity_fee_kind,
                    charge.electricity_fee_amount
                ),
            });
        }
        if charge.compute_fee_amount > 0 {
            cell.state
                .resources
                .remove(charge.compute_fee_kind, charge.compute_fee_amount)
                .map_err(|err| WorldError::ResourceBalanceInvalid {
                    reason: format!(
                        "module runtime compute fee debit failed: payer={} kind={:?} amount={} err={err:?}",
                        charge.payer_agent_id,
                        charge.compute_fee_kind,
                        charge.compute_fee_amount
                    ),
                })?;
        }
        if charge.electricity_fee_amount > 0 {
            cell.state
                .resources
                .remove(charge.electricity_fee_kind, charge.electricity_fee_amount)
                .map_err(|err| WorldError::ResourceBalanceInvalid {
                    reason: format!(
                        "module runtime electricity fee debit failed: payer={} kind={:?} amount={} err={err:?}",
                        charge.payer_agent_id,
                        charge.electricity_fee_kind,
                        charge.electricity_fee_amount
                    ),
                })?;
        }
        cell.last_active = self.base.state.time;
        self.agent_updates
            .insert(charge.payer_agent_id.clone(), cell);
        self.add_resource_update(charge.compute_fee_kind, charge.compute_fee_amount);
        self.add_resource_update(charge.electricity_fee_kind, charge.electricity_fee_amount);
        Ok(())
    }

    pub(in crate::world) fn add_resource_update(&mut self, kind: ResourceKind, amount: i64) {
        if amount <= 0 {
            return;
        }
        let current = self
            .resource_updates
            .get(&kind)
            .copied()
            .unwrap_or_else(|| self.base.state.resources.get(&kind).copied().unwrap_or(0));
        self.resource_updates
            .insert(kind, current.saturating_add(amount));
    }

    pub(in crate::world) fn prepare(
        self,
        state_root: String,
    ) -> Result<PreparedTrustedCommand, WorldError> {
        self.control.require_hot()?;
        let (journal_events, overflow) = self.journal_projection();
        let tick_events: Vec<WorldEvent> = journal_events
            .iter()
            .filter(|event| event.time == self.base.state.time)
            .cloned()
            .collect();
        let consensus_record = self.base.build_tick_consensus_record_for_prepared_events(
            self.base.state.time,
            tick_events.as_slice(),
            state_root.as_str().to_string(),
        )?;
        self.base
            .validate_tick_consensus_candidate_for_prepared_publication(
                &consensus_record,
                tick_events.as_slice(),
                state_root.as_str(),
            )?;
        Ok(PreparedTrustedCommand {
            base_head: self.base_head.ok_or(WorldError::JournalMismatch)?,
            module_cache_additions: self.module_cache_additions,
            module_states: self.module_states,
            module_visual_entities: self.module_visual_entities,
            agent_updates: self.agent_updates,
            resource_updates: self.resource_updates,
            control: self.control.finish_hot()?,
            durable_effect_outbox_updates: self.durable_effect_outbox_updates,
            escrow_holds_updates: self.escrow_holds_updates,
            institution_execution_receipt_updates: self.institution_execution_receipt_updates,
            next_event_id: self.next_event_id,
            next_event_id_era: self.next_event_id_era,
            next_intent_id: self.next_intent_id,
            next_intent_id_era: self.next_intent_id_era,
            journal_events,
            journal_events_evicted: overflow as u64,
            module_tick_schedule: self.module_tick_schedule,
            module_tick_routing_sample: self.module_tick_routing_sample,
            consensus_record: Some(consensus_record),
            capability_authorization: None,
        })
    }

    pub(in crate::world) fn prepare_tick_route(
        self,
        routed: Result<usize, WorldError>,
    ) -> Result<Option<(usize, PreparedTrustedCommand)>, WorldError> {
        self.control.require_hot()?;
        match routed {
            Ok(invoked) => {
                let (journal_events, overflow) = self.journal_projection();
                Ok(Some((
                    invoked,
                    PreparedTrustedCommand {
                        base_head: self.base_head.ok_or(WorldError::JournalMismatch)?,
                        module_cache_additions: self.module_cache_additions,
                        module_states: self.module_states,
                        module_visual_entities: self.module_visual_entities,
                        agent_updates: self.agent_updates,
                        resource_updates: self.resource_updates,
                        control: self.control.finish_hot()?,
                        durable_effect_outbox_updates: self.durable_effect_outbox_updates,
                        escrow_holds_updates: self.escrow_holds_updates,
                        institution_execution_receipt_updates: self
                            .institution_execution_receipt_updates,
                        next_event_id: self.next_event_id,
                        next_event_id_era: self.next_event_id_era,
                        next_intent_id: self.next_intent_id,
                        next_intent_id_era: self.next_intent_id_era,
                        journal_events,
                        journal_events_evicted: overflow as u64,
                        module_tick_schedule: self.module_tick_schedule,
                        module_tick_routing_sample: self.module_tick_routing_sample,
                        consensus_record: None,
                        capability_authorization: None,
                    },
                )))
            }
            Err(error) => Err(error),
        }
    }

    pub(in crate::world) fn journal_projection(&self) -> (Vec<WorldEvent>, usize) {
        let mut journal_events = self.base.journal.events.clone();
        journal_events.extend(self.events.iter().cloned());
        let max_len = self.base.runtime_memory_limits.max_journal_events.max(1);
        let overflow = journal_events.len().saturating_sub(max_len);
        if overflow > 0 {
            journal_events.drain(0..overflow);
        }
        (journal_events, overflow)
    }
}

impl PreparedTrustedCommand {
    pub(in crate::world) fn with_capability_authorization_projection(
        mut self,
        mut projection: PreparedCapabilityAuthorizationProjection,
    ) -> Self {
        self.control.replace_links(std::mem::take(
            &mut projection.capability_effect_receipt_links,
        ));
        self.capability_authorization = Some(projection);
        self
    }

    pub(in crate::world) fn apply_fields_infallible(self, world: &mut World) {
        for artifact in self.module_cache_additions {
            world.module_cache.insert(artifact);
        }
        for (module_id, state) in self.module_states {
            world.state.module_states.insert(module_id, state);
        }
        world.state.module_visual_entities = self.module_visual_entities;
        for (agent_id, cell) in self.agent_updates {
            world.state.agents.insert(agent_id, cell);
        }
        for (kind, amount) in self.resource_updates {
            world.state.resources.insert(kind, amount);
        }
        for (outbox_key, outbox_record) in self.durable_effect_outbox_updates {
            world
                .durable_effect_outbox
                .insert(outbox_key, outbox_record);
        }
        for (escrow_key, escrow_slot) in self.escrow_holds_updates {
            world.escrow_holds.insert(escrow_key, escrow_slot);
        }
        for (op_key, receipt) in self.institution_execution_receipt_updates {
            world.institution_execution_receipts.insert(op_key, receipt);
        }
        RootInstallContext::new(world).install_control(self.control);
        world.next_event_id = self.next_event_id;
        world.next_event_id_era = self.next_event_id_era;
        world.next_intent_id = self.next_intent_id;
        world.next_intent_id_era = self.next_intent_id_era;
        world.journal.events = self.journal_events;
        world.module_tick_schedule = self.module_tick_schedule;
        if let Some(sample) = self.module_tick_routing_sample {
            world.record_module_tick_routing_metrics(
                sample.schedule_len,
                sample.due_count,
                sample.invoked_count,
                sample.missing_invocation_count,
                sample.oldest_overdue_ticks,
                sample.duration,
            );
        }
        world.runtime_backpressure_stats.journal_events_evicted = world
            .runtime_backpressure_stats
            .journal_events_evicted
            .saturating_add(self.journal_events_evicted);
        if let Some(projection) = self.capability_authorization {
            world.capability_grants_v2 = projection.capability_grants_v2;
            world.capability_nonce_records = projection.capability_nonce_records;
            world.capability_authorization_receipts = projection.capability_authorization_receipts;
            world.capability_budget_accounts = projection.capability_budget_accounts;
            if let Some(contexts) = projection.capability_invocation_contexts {
                world.capability_invocation_contexts = contexts;
            }
            world.capability_authorization_root = projection.capability_authorization_root;
        }
    }

    pub(in crate::world) fn install(mut self, world: &mut World) -> Result<(), WorldError> {
        let base_head = self.base_head.clone();
        let consensus_record = self.consensus_record.take();
        crate::world::transition::PreparedStagedCommit::new(
            base_head,
            consensus_record,
            TrustedCommandDelta(self),
        )
        .install_confirmed(
            world,
            crate::world::transition::DurableCommitConfirmation::Confirmed,
        )
        .map_err(crate::world::transition::TransitionReject::into_world_error)
    }
}

impl SubsystemDelta for TrustedCommandDelta {
    fn apply_infallible(self, ctx: &mut RootInstallContext<'_>) {
        self.0.apply_fields_infallible(ctx.world_mut());
    }
}
