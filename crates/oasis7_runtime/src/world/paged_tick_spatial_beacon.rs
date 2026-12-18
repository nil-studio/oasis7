//! Paid-Tick FIFO, gameplay tail, and governed conflict war settlement for `#9840`.
use super::{
    FrontData, PublishedActionResult, TickFrame,
    agents::pay_lookup,
    rule_settlement::{RuleActionOrigin, SettledRuleAction},
};
use crate::world::capability_authorization_command_stage::module_charge::NativeActorStock;
use crate::world::paged_actions::PagedActionError;
use crate::world::spatial_beacon_conflict_runtime::{
    CONFLICT_WINDOW_PROGRESS_STATE_KEY, world_error_to_reject_reason,
};
use crate::world::war_settlement::{self, WarSpoils};
use crate::{
    AgentCell, CausedBy, DomainEvent, MaterialLedgerId, RejectReason, WarParticipantOutcome,
    WorldEvent, WorldEventBody, agent_state::AgentState,
};
use oasis7_agent_api::conflict_logistics::{
    CONFLICT_LOGISTICS_STATE_KEY, ConflictResolutionOutcomeV1,
};
use oasis7_agent_api::spatial_beacon::{
    ESCROW_BEACON_ELECTRICITY_CUSTODY_AGENT_ID, M4_SPATIAL_BEACON_STATE_KEY, SiteBeaconCommandV1,
    decode_site_beacon_body_action,
};
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use oasis7_agent_api::world_resource::{checked_resource_add_v1, checked_resource_remove_v1};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_wasm_abi::ModuleStateUpdate;
use std::collections::BTreeSet;

type Result<T> = std::result::Result<T, PagedActionError>;

fn invalid() -> PagedActionError {
    PagedActionError::Invalid("paid Tick spatial beacon / governed conflict")
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn latest_module_state_bytes(&self, key: &str) -> Result<Option<Vec<u8>>> {
        if let Some(stage) = self.commands.stage.as_ref() {
            let fields = stage.indexed_state_root_fields(self.control)?;
            if let Some(bytes) = fields.module_states.get(key) {
                return Ok(Some(bytes.clone()));
            }
        }
        Ok(self.base.state.module_states.get(key).cloned())
    }

    fn build_spatial_beacon_candidate_state(
        &self,
        extra_agents: &[&str],
    ) -> Result<crate::WorldState> {
        let mut candidate = self.base.state.clone();
        candidate.time = self.clock.time();
        if let Some(bytes) = self.latest_module_state_bytes(M4_SPATIAL_BEACON_STATE_KEY)? {
            candidate
                .module_states
                .insert(M4_SPATIAL_BEACON_STATE_KEY.to_string(), bytes);
        }
        self.starter_claims.overlay_candidate_state(&mut candidate);
        let stage_stocks = self
            .commands
            .stage
            .as_ref()
            .map(|s| s.indexed_state_root_fields(self.control))
            .transpose()?
            .map(|f| f.agent_resources);
        let mut agent_ids: BTreeSet<String> =
            extra_agents.iter().map(|id| (*id).to_string()).collect();
        agent_ids.insert(ESCROW_BEACON_ELECTRICITY_CUSTODY_AGENT_ID.to_string());
        if let Ok(reg) = candidate.spatial_beacon_registry() {
            for slots in reg.site_beacons.values() {
                for slot in slots {
                    agent_ids.insert(slot.maker_agent_id.clone());
                }
            }
        }
        self.contribute(|ctx| {
            if let Some((materials, world_materials)) = self.materials.projection(ctx)? {
                candidate.materials = materials.clone();
                candidate
                    .material_ledgers
                    .insert(MaterialLedgerId::World, world_materials.clone());
            }
            for (ledger, edits) in self.materials.organization_material_edits(ctx)? {
                let row = candidate
                    .material_ledgers
                    .entry(ledger.clone())
                    .or_default();
                for (kind, edit) in edits {
                    match edit.value() {
                        Some(v) if v > 0 => {
                            row.insert(kind.clone(), v);
                        }
                        _ => {
                            row.remove(kind);
                        }
                    }
                }
            }
            if let Some(world_row) = candidate.material_ledgers.get(&MaterialLedgerId::World) {
                candidate.materials = world_row.clone();
            }
            for id in &agent_ids {
                let exists = self.agents.read(id, ctx)?.is_some();
                if !exists {
                    candidate.agents.remove(id);
                    continue;
                }
                let cell = candidate.agents.entry(id.clone()).or_insert_with(|| {
                    AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), candidate.time)
                });
                let elec = if let Some(stocks) = stage_stocks
                    && let Some(row) = stocks.get(id)
                {
                    pay_lookup(stocks.len(), id, ctx)?;
                    Some(row.resources.get(ResourceKind::Electricity))
                } else {
                    self.agents
                        .latest_actor_stock(id, ResourceKind::Electricity, ctx)?
                };
                if let Some(amount) = elec {
                    let _ = cell.state.resources.set(ResourceKind::Electricity, amount);
                }
            }
            Ok(())
        })?;
        Ok(candidate)
    }

    fn append_spatial_beacon_body(
        &mut self,
        cause: Option<u64>,
        body: WorldEventBody,
        maximum: usize,
    ) -> Result<PublishedActionResult> {
        self.ensure_tick_journal_stage()?;
        let stage = self.commands.stage.as_mut().ok_or_else(invalid)?;
        let index = stage.private_event_count();
        let meta = stage.module_event_metadata();
        let source = WorldEvent {
            id: meta.id,
            time: meta.time,
            caused_by: cause.map(CausedBy::Action),
            body,
        };
        let control = self.control;
        let owned = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.clone_tick_event_graph(&source, maximum)
                    .map_err(PagedActionError::from)
            })
        })?;
        let id = stage.append_indexed_spatial_beacon_event(control, cause, owned)?;
        Ok(PublishedActionResult { id, index })
    }

    fn apply_and_append_spatial_domain_event(
        &mut self,
        cause: Option<u64>,
        event: DomainEvent,
        maximum: usize,
    ) -> Result<PublishedActionResult> {
        self.ensure_tick_journal_stage()?;
        let now = self.clock.time();
        match &event {
            DomainEvent::MaterialTransferred { .. } => {
                self.apply_recorded_direct_material_transfer(&event, maximum)?;
            }
            DomainEvent::AgentRegistered { agent_id, pos, .. } => {
                let agents = &mut self.agents;
                let materials = &mut self.materials;
                let norm = self.control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| {
                        ctx.contribute(|ctx| {
                            let norm = materials.prepare_normalization(maximum, ctx)?;
                            agents.contribute_registration(agent_id, *pos, now, maximum, ctx)?;
                            agents.route_mailbox_data(&event, maximum, ctx)?;
                            Ok::<_, PagedActionError>(norm)
                        })
                    })
                })?;
                norm.apply();
            }
            DomainEvent::ResourceTransferred {
                from_agent_id,
                to_agent_id,
                kind,
                amount,
            } => {
                if *kind != ResourceKind::Electricity {
                    return Err(invalid());
                }
                let mut stage = self.commands.stage.take().ok_or_else(invalid)?;
                let control = self.control;
                let agents = &mut self.agents;
                let materials = &mut self.materials;
                let res = (|| -> Result<()> {
                    let (norm, edits) = control.with_io(|tx, _, _, ctx| {
                        tx.contribute(|_| {
                            ctx.contribute(|ctx| {
                                let read_elec = |id: &str,
                                                 stage: &super::TrustedCommandStage<'_>,
                                                 agents: &super::agents::AgentRows<'_>,
                                                 ctx: &mut oasis7_world_state::control_page_cbor::ControlPageContext<'_, C>|
                                 -> Result<i64> {
                                    if let Some(v) = stage.supply_power(id, ctx)? {
                                        Ok(v)
                                    } else {
                                        agents
                                            .latest_actor_stock(id, ResourceKind::Electricity, ctx)?
                                            .ok_or_else(invalid)
                                    }
                                };
                                let from_before = read_elec(from_agent_id, &stage, agents, ctx)?;
                                let targets: Vec<(String, i64)> = if from_agent_id == to_agent_id {
                                    vec![(from_agent_id.clone(), from_before)]
                                } else {
                                    let to_before = read_elec(to_agent_id, &stage, agents, ctx)?;
                                    let from_after = checked_resource_remove_v1(
                                        ResourceKind::Electricity,
                                        from_before,
                                        *amount,
                                    )
                                    .map_err(|_| invalid())?;
                                    let to_after = checked_resource_add_v1(
                                        ResourceKind::Electricity,
                                        to_before,
                                        *amount,
                                    )
                                    .map_err(|_| invalid())?;
                                    vec![
                                        (from_agent_id.clone(), from_after),
                                        (to_agent_id.clone(), to_after),
                                    ]
                                };
                                let mut actor_edits = Vec::with_capacity(targets.len());
                                for (id, after) in &targets {
                                    actor_edits.push(agents.prepare_actor_stock(
                                        id,
                                        Some((ResourceKind::Electricity, *after)),
                                        None,
                                        ctx,
                                    )?);
                                    let stock =
                                        agents.resources(id, ctx)?.ok_or_else(invalid)?;
                                    let data = agents.actor_stock_override(
                                        id,
                                        ResourceKind::Data,
                                        ctx,
                                    )?;
                                    stage.apply_supply_power(
                                        NativeActorStock {
                                            id,
                                            stock,
                                            kind: ResourceKind::Electricity,
                                            amount: *after,
                                            other_edit: data.map(|v| (ResourceKind::Data, v)),
                                            last_active: now,
                                        },
                                        maximum,
                                        ctx,
                                    )?;
                                }
                                let norm = materials.prepare_normalization(maximum, ctx)?;
                                agents.route_mailbox_data(&event, maximum, ctx)?;
                                Ok::<_, PagedActionError>((norm, actor_edits))
                            })
                        })
                    })?;
                    norm.apply();
                    for edit in edits {
                        edit.apply(agents);
                    }
                    Ok(())
                })();
                self.commands.stage = Some(stage);
                res?;
            }
            DomainEvent::MainTokenTransferred { .. } => {
                let tokens = &mut self.starter_claims;
                let agents = &mut self.agents;
                let materials = &mut self.materials;
                let norm = self.control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| {
                        ctx.contribute(|ctx| {
                            tokens.apply_recorded_main_token_transfer(&event, now, maximum, ctx)?;
                            let norm = materials.prepare_normalization(maximum, ctx)?;
                            agents.route_mailbox_data(&event, maximum, ctx)?;
                            Ok::<_, PagedActionError>(norm)
                        })
                    })
                })?;
                norm.apply();
            }
            DomainEvent::ActionRejected { .. } => {}
            _ => return Err(invalid()),
        }
        self.append_spatial_beacon_body(cause, WorldEventBody::Domain(event), maximum)
    }

    pub(super) fn publish_site_beacon_action<'front>(
        &mut self,
        front: &FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>> {
        let selected = self.admitted_rule_action(front, &settled)?;
        let Some((actor_id, parsed)) = decode_site_beacon_body_action(&selected.action) else {
            return Ok(None);
        };
        let action_id = front.original.id;
        let actor_id = actor_id.to_string();
        let actor_exists =
            self.contribute(|ctx| self.agents.read(&actor_id, ctx).map(|r| r.is_some()))?;
        if !actor_exists {
            let res = self.apply_and_append_spatial_domain_event(
                Some(action_id),
                DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::AgentNotFound { agent_id: actor_id },
                },
                maximum,
            )?;
            return Ok(Some((res, settled.into_origin())));
        }
        let command: SiteBeaconCommandV1 = match parsed {
            Ok(cmd) => cmd,
            Err(note) => {
                let res = self.apply_and_append_spatial_domain_event(
                    Some(action_id),
                    DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied { notes: vec![note] },
                    },
                    maximum,
                )?;
                return Ok(Some((res, settled.into_origin())));
            }
        };
        let mut candidate = self.build_spatial_beacon_candidate_state(&[actor_id.as_str()])?;
        let now = self.clock.time();
        match candidate.execute_site_beacon_command(action_id, &actor_id, &command, now) {
            Ok((_outcome, domain_events, encoded_registry)) => {
                let mut first = None;
                for ev in domain_events {
                    let published =
                        self.apply_and_append_spatial_domain_event(Some(action_id), ev, maximum)?;
                    if first.is_none() {
                        first = Some(published);
                    }
                }
                let reg_res = self.append_spatial_beacon_body(
                    Some(action_id),
                    WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
                        module_id: M4_SPATIAL_BEACON_STATE_KEY.to_string(),
                        trace_id: format!("action-{action_id}-site-escrow-beacon"),
                        state: encoded_registry,
                    }),
                    maximum,
                )?;
                Ok(Some((first.unwrap_or(reg_res), settled.into_origin())))
            }
            Err(err) => {
                let res = self.apply_and_append_spatial_domain_event(
                    Some(action_id),
                    DomainEvent::ActionRejected {
                        action_id,
                        reason: world_error_to_reject_reason(err),
                    },
                    maximum,
                )?;
                Ok(Some((res, settled.into_origin())))
            }
        }
    }

    pub(super) fn publish_spatial_beacon_tail(&mut self, maximum: usize) -> Result<()> {
        let Some(prev_bytes) = self.latest_module_state_bytes(M4_SPATIAL_BEACON_STATE_KEY)? else {
            return Ok(());
        };
        if prev_bytes.is_empty() {
            return Ok(());
        }
        let now = self.clock.time();
        let mut crisis_staged = self.build_spatial_beacon_candidate_state(&[])?;
        let crisis_encoded = crisis_staged
            .advance_spatial_crises_to_tick(now)
            .map_err(|_| invalid())?;
        if crisis_encoded != prev_bytes {
            let _ = self.append_spatial_beacon_body(
                None,
                WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
                    module_id: M4_SPATIAL_BEACON_STATE_KEY.to_string(),
                    trace_id: format!("tick-{now}-spatial-crisis-advance"),
                    state: crisis_encoded,
                }),
                maximum,
            )?;
        }
        let mut expiry_staged = self.build_spatial_beacon_candidate_state(&[])?;
        let base_action_id = (1u64 << 60) | now.saturating_mul(256);
        let (expired_receipts, refund_events, beacon_encoded) = expiry_staged
            .expire_due_site_beacons(base_action_id, now)
            .map_err(|_| invalid())?;
        if !expired_receipts.is_empty() {
            for ev in refund_events {
                let _ = self.apply_and_append_spatial_domain_event(None, ev, maximum)?;
            }
            if self.latest_module_state_bytes(M4_SPATIAL_BEACON_STATE_KEY)?
                != Some(beacon_encoded.clone())
            {
                let _ = self.append_spatial_beacon_body(
                    None,
                    WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
                        module_id: M4_SPATIAL_BEACON_STATE_KEY.to_string(),
                        trace_id: format!("tick-{now}-site-beacon-expiry"),
                        state: beacon_encoded,
                    }),
                    maximum,
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn publish_due_governed_conflict_wars(&mut self, maximum: usize) -> Result<()> {
        let Some(initial_bytes) = self.latest_module_state_bytes(CONFLICT_LOGISTICS_STATE_KEY)?
        else {
            return Ok(());
        };
        if initial_bytes.is_empty() {
            return Ok(());
        }
        loop {
            let Some(conflict_bytes) =
                self.latest_module_state_bytes(CONFLICT_LOGISTICS_STATE_KEY)?
            else {
                break;
            };
            let progress_bytes =
                self.latest_module_state_bytes(CONFLICT_WINDOW_PROGRESS_STATE_KEY)?;
            let now = self.clock.time();
            let mut probe = crate::WorldState::default();
            probe.module_states.insert(
                CONFLICT_LOGISTICS_STATE_KEY.to_string(),
                conflict_bytes.clone(),
            );
            if !probe
                .active_conflict_settlement_profile()
                .is_checkpoint_logistics_v1()
            {
                break;
            }
            let Ok(registry) = probe.conflict_logistics_registry() else {
                break;
            };
            let next_war = self.contribute(|ctx| {
                let mut chosen: Option<crate::WarState> = None;
                self.war_declarations
                    .visit(&self.base.state, ctx, |key, war, ctx| {
                        ctx.charge_work(2, 0)?;
                        if war_settlement::due(war, now)
                            && !self.wars.is_settled(key, ctx)?
                            && registry.instances.contains_key(&war.war_id)
                            && chosen.as_ref().is_none_or(|prev| war.war_id < prev.war_id)
                        {
                            chosen = Some(war.clone());
                        }
                        Ok(false)
                    })?;
                Ok(chosen)
            })?;
            let Some(war) = next_war else {
                break;
            };
            let (resolution, instance, encoded) =
                oasis7_world_state::settle_governed_conflict_bytes_for_due_war(
                    &conflict_bytes,
                    progress_bytes.as_deref(),
                    &war.war_id,
                    war.declared_at,
                    now,
                )
                .map_err(|_| invalid())?
                .ok_or_else(invalid)?;
            let (winner_id, loser_id, outcome_tag, agg_score, def_score) = match resolution {
                ConflictResolutionOutcomeV1::AttackerWinsControl => (
                    war.aggressor_alliance_id.clone(),
                    war.defender_alliance_id.clone(),
                    "attacker_wins_control",
                    i64::from(instance.required_hold_windows_h.max(1)) * 10,
                    0,
                ),
                ConflictResolutionOutcomeV1::DefenderHoldsStatusQuo => (
                    war.defender_alliance_id.clone(),
                    war.aggressor_alliance_id.clone(),
                    "defender_holds_status_quo",
                    0,
                    i64::from(instance.required_hold_windows_h.max(1)) * 10,
                ),
            };
            let stage_fields = self
                .commands
                .stage
                .as_ref()
                .map(|s| s.indexed_state_root_fields(self.control))
                .transpose()?;
            let latest_stocks = stage_fields.as_ref().map(|f| f.agent_resources);
            let war_event = self.contribute(|ctx| {
                let filter_team = |alliance_id: &str,
                                   ctx: &mut oasis7_world_state::control_page_cbor::ControlPageContext<'_, C>|
                 -> Result<Vec<String>> {
                    let mut list: Vec<String> = self
                        .alliances
                        .get(alliance_id, ctx)?
                        .map(|row| {
                            row.members
                                .iter()
                                .filter(|m| instance.enrolled_participants.contains(*m))
                                .cloned()
                                .collect()
                        })
                        .unwrap_or_default();
                    list.sort();
                    Ok(list)
                };
                let read_stock = |member: &str,
                                  ctx: &mut oasis7_world_state::control_page_cbor::ControlPageContext<'_, C>|
                 -> Result<(i64, i64)> {
                    if let Some(stocks) = latest_stocks {
                        pay_lookup(stocks.len(), member, ctx)?;
                        if let Some(row) = stocks.get(member) {
                            return Ok((
                                row.resources.get(ResourceKind::Electricity),
                                row.resources.get(ResourceKind::Data),
                            ));
                        }
                    }
                    Ok((
                        self.agents
                            .latest_actor_stock(member, ResourceKind::Electricity, ctx)?
                            .unwrap_or_default(),
                        self.agents
                            .latest_actor_stock(member, ResourceKind::Data, ctx)?
                            .unwrap_or_default(),
                    ))
                };
                let loser_members = filter_team(&loser_id, ctx)?;
                let winner_members = filter_team(&winner_id, ctx)?;
                let mut outcomes = Vec::new();
                let mut spoils = WarSpoils::new(war.intensity);
                for member in loser_members {
                    let (elec, data) = read_stock(&member, ctx)?;
                    let [electricity_delta, data_delta, reputation_delta] =
                        spoils.record_loss(elec, data);
                    outcomes.push(WarParticipantOutcome {
                        agent_id: member,
                        electricity_delta,
                        data_delta,
                        reputation_delta,
                    });
                }
                spoils.split(winner_members.len());
                for member in winner_members {
                    let [electricity_delta, data_delta, reputation_delta] = spoils.next_gain();
                    outcomes.push(WarParticipantOutcome {
                        agent_id: member,
                        electricity_delta,
                        data_delta,
                        reputation_delta,
                    });
                }
                outcomes.sort_by(|a, b| a.agent_id.cmp(&b.agent_id));
                let summary = format!(
                    "checkpoint_logistics_v1: outcome={outcome_tag} tenure_transferred={} enrolled_outcomes={}",
                    instance.tenure_transferred,
                    outcomes.len()
                );
                let domain = DomainEvent::WarConcluded {
                    war_id: war.war_id.clone(),
                    winner_alliance_id: winner_id.clone(),
                    loser_alliance_id: loser_id.clone(),
                    aggressor_score: agg_score,
                    defender_score: def_score,
                    summary,
                    participant_outcomes: outcomes,
                };
                Ok(ctx.clone_tick_domain_event_graph(&domain, maximum)?)
            })?;
            if encoded != conflict_bytes {
                let _ = self.append_spatial_beacon_body(
                    None,
                    WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
                        module_id: CONFLICT_LOGISTICS_STATE_KEY.to_string(),
                        trace_id: format!("conclude-governed-conflict-{}-{now}", war.war_id),
                        state: encoded,
                    }),
                    maximum,
                )?;
            }
            self.publish_war_conclusion(war_event, maximum)?;
        }
        Ok(())
    }
}
