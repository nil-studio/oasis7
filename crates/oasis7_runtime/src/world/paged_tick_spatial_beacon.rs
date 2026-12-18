//! Paid-Tick FIFO, gameplay tail, and governed conflict war settlement for `#9840`.
use super::{
    FrontData, PublishedActionResult, TickFrame, TrustedCommandStage,
    agents::{AgentRows, pay_lookup},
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
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::collections::BTreeSet;

type Result<T> = std::result::Result<T, PagedActionError>;

fn invalid() -> PagedActionError {
    PagedActionError::Invalid("paid Tick spatial beacon / governed conflict")
}
fn read_elec<C: FnMut() -> bool>(
    id: &str,
    stage: &TrustedCommandStage<'_>,
    agents: &AgentRows<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<i64> {
    if let Some(v) = stage.supply_power(id, ctx)? {
        Ok(v)
    } else {
        agents
            .latest_actor_stock(id, ResourceKind::Electricity, ctx)?
            .ok_or_else(invalid)
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn latest_module_bytes(&self, key: &str) -> Result<Option<Vec<u8>>> {
        if let Some(stage) = self.commands.stage.as_ref()
            && let Some(b) = stage
                .indexed_state_root_fields(self.control)?
                .module_states
                .get(key)
        {
            return Ok(Some(b.clone()));
        }
        Ok(self.base.state.module_states.get(key).cloned())
    }

    fn build_spatial_candidate(&self, extra_agents: &[&str]) -> Result<crate::WorldState> {
        let mut cand = self.base.state.clone();
        cand.time = self.clock.time();
        if let Some(b) = self.latest_module_bytes(M4_SPATIAL_BEACON_STATE_KEY)? {
            cand.module_states
                .insert(M4_SPATIAL_BEACON_STATE_KEY.into(), b);
        }
        self.starter_claims.overlay_candidate_state(&mut cand);
        let stage_stocks = self
            .commands
            .stage
            .as_ref()
            .map(|s| s.indexed_state_root_fields(self.control))
            .transpose()?
            .map(|f| f.agent_resources);
        let mut ids: BTreeSet<String> = extra_agents.iter().map(|s| (*s).to_string()).collect();
        ids.insert(ESCROW_BEACON_ELECTRICITY_CUSTODY_AGENT_ID.into());
        if let Ok(reg) = cand.spatial_beacon_registry() {
            for slots in reg.site_beacons.values() {
                ids.extend(slots.iter().map(|s| s.maker_agent_id.clone()));
            }
        }
        self.contribute(|ctx| {
            if let Some((mats, world_mats)) = self.materials.projection(ctx)? {
                cand.materials = mats.clone();
                cand.material_ledgers
                    .insert(MaterialLedgerId::World, world_mats.clone());
            }
            for (ledger, edits) in self.materials.organization_material_edits(ctx)? {
                let row = cand.material_ledgers.entry(ledger.clone()).or_default();
                for (k, ed) in edits {
                    match ed.value() {
                        Some(v) if v > 0 => {
                            row.insert(k.clone(), v);
                        }
                        _ => {
                            row.remove(k);
                        }
                    }
                }
            }
            if let Some(w) = cand.material_ledgers.get(&MaterialLedgerId::World) {
                cand.materials = w.clone();
            }
            for id in &ids {
                if self.agents.read(id, ctx)?.is_none() {
                    cand.agents.remove(id);
                    continue;
                }
                let cell = cand.agents.entry(id.clone()).or_insert_with(|| {
                    AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), cand.time)
                });
                let elec = if let Some(st) = stage_stocks
                    && let Some(r) = st.get(id)
                {
                    pay_lookup(st.len(), id, ctx)?;
                    Some(r.resources.get(ResourceKind::Electricity))
                } else {
                    self.agents
                        .latest_actor_stock(id, ResourceKind::Electricity, ctx)?
                };
                if let Some(v) = elec {
                    let _ = cell.state.resources.set(ResourceKind::Electricity, v);
                }
            }
            Ok(())
        })?;
        Ok(cand)
    }

    fn append_spatial_body(
        &mut self,
        cause: Option<u64>,
        body: WorldEventBody,
        maximum: usize,
    ) -> Result<PublishedActionResult> {
        self.ensure_tick_journal_stage()?;
        let stage = self.commands.stage.as_mut().ok_or_else(invalid)?;
        let (index, meta) = (stage.private_event_count(), stage.module_event_metadata());
        let src = WorldEvent {
            id: meta.id,
            time: meta.time,
            caused_by: cause.map(CausedBy::Action),
            body,
        };
        let control = self.control;
        let owned = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.clone_tick_event_graph(&src, maximum)
                    .map_err(Into::into)
            })
        })?;
        let id = stage.append_indexed_spatial_beacon_event(control, cause, owned)?;
        Ok(PublishedActionResult { id, index })
    }

    fn apply_and_append_domain(
        &mut self,
        cause: Option<u64>,
        event: DomainEvent,
        maximum: usize,
    ) -> Result<PublishedActionResult> {
        self.ensure_tick_journal_stage()?;
        let (now, control) = (self.clock.time(), self.control);
        match &event {
            DomainEvent::MaterialTransferred { .. } => {
                self.apply_recorded_direct_material_transfer(&event, maximum)?;
            }
            DomainEvent::AgentRegistered { agent_id, pos, .. } => {
                let (agents, materials) = (&mut self.agents, &mut self.materials);
                let norm = control.with_io(|tx, _, _, ctx| {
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
                let (agents, materials) = (&mut self.agents, &mut self.materials);
                let res = (|| -> Result<()> {
                    let (norm, edits) = control.with_io(|tx, _, _, ctx| {
                        tx.contribute(|_| {
                            ctx.contribute(|ctx| {
                                let fb = read_elec(from_agent_id, &stage, agents, ctx)?;
                                let targets = if from_agent_id == to_agent_id {
                                    vec![(from_agent_id.as_str(), fb)]
                                } else {
                                    let tb = read_elec(to_agent_id, &stage, agents, ctx)?;
                                    let fa = checked_resource_remove_v1(*kind, fb, *amount)
                                        .map_err(|_| invalid())?;
                                    let ta = checked_resource_add_v1(*kind, tb, *amount)
                                        .map_err(|_| invalid())?;
                                    vec![(from_agent_id.as_str(), fa), (to_agent_id.as_str(), ta)]
                                };
                                let mut edits = Vec::with_capacity(targets.len());
                                for (id, after) in targets {
                                    edits.push(agents.prepare_actor_stock(
                                        id,
                                        Some((ResourceKind::Electricity, after)),
                                        None,
                                        ctx,
                                    )?);
                                    let stock = agents.resources(id, ctx)?.ok_or_else(invalid)?;
                                    let data =
                                        agents.actor_stock_override(id, ResourceKind::Data, ctx)?;
                                    stage.apply_supply_power(
                                        NativeActorStock {
                                            id,
                                            stock,
                                            kind: ResourceKind::Electricity,
                                            amount: after,
                                            other_edit: data.map(|v| (ResourceKind::Data, v)),
                                            last_active: now,
                                        },
                                        maximum,
                                        ctx,
                                    )?;
                                }
                                let norm = materials.prepare_normalization(maximum, ctx)?;
                                agents.route_mailbox_data(&event, maximum, ctx)?;
                                Ok::<_, PagedActionError>((norm, edits))
                            })
                        })
                    })?;
                    norm.apply();
                    for ed in edits {
                        ed.apply(agents);
                    }
                    Ok(())
                })();
                self.commands.stage = Some(stage);
                res?;
            }
            DomainEvent::MainTokenTransferred { .. } => {
                let (tokens, agents, materials) = (
                    &mut self.starter_claims,
                    &mut self.agents,
                    &mut self.materials,
                );
                let norm = control.with_io(|tx, _, _, ctx| {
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
            DomainEvent::ActionRejected { .. } => {
                let materials = &mut self.materials;
                control
                    .with_io(|tx, _, _, ctx| {
                        tx.contribute(|_| materials.prepare_normalization(maximum, ctx))
                    })?
                    .apply();
            }
            _ => return Err(invalid()),
        }
        self.append_spatial_body(cause, WorldEventBody::Domain(event), maximum)
    }

    pub(super) fn publish_site_beacon_action<'front>(
        &mut self,
        front: &'front FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>> {
        let selected = self.admitted_rule_action(front, &settled)?;
        let Some((actor, parsed)) = decode_site_beacon_body_action(&selected.action) else {
            return Ok(None);
        };
        let (aid, actor_id) = (front.original.id, actor.to_string());
        if !self.contribute(|ctx| self.agents.read(&actor_id, ctx).map(|r| r.is_some()))? {
            let res = self.apply_and_append_domain(
                Some(aid),
                DomainEvent::ActionRejected {
                    action_id: aid,
                    reason: RejectReason::AgentNotFound { agent_id: actor_id },
                },
                maximum,
            )?;
            return Ok(Some((res, settled.into_origin())));
        }
        let command: SiteBeaconCommandV1 = match parsed {
            Ok(cmd) => cmd,
            Err(note) => {
                let res = self.apply_and_append_domain(
                    Some(aid),
                    DomainEvent::ActionRejected {
                        action_id: aid,
                        reason: RejectReason::RuleDenied { notes: vec![note] },
                    },
                    maximum,
                )?;
                return Ok(Some((res, settled.into_origin())));
            }
        };
        let mut cand = self.build_spatial_candidate(&[actor_id.as_str()])?;
        match cand.execute_site_beacon_command(aid, &actor_id, &command, self.clock.time()) {
            Ok((_, domain_events, state)) => {
                let mut first = None;
                for ev in domain_events {
                    let pub_res = self.apply_and_append_domain(Some(aid), ev, maximum)?;
                    first.get_or_insert(pub_res);
                }
                let reg_res = self.append_spatial_body(
                    Some(aid),
                    WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
                        module_id: M4_SPATIAL_BEACON_STATE_KEY.into(),
                        trace_id: format!("action-{aid}-site-escrow-beacon"),
                        state,
                    }),
                    maximum,
                )?;
                Ok(Some((first.unwrap_or(reg_res), settled.into_origin())))
            }
            Err(err) => {
                let res = self.apply_and_append_domain(
                    Some(aid),
                    DomainEvent::ActionRejected {
                        action_id: aid,
                        reason: world_error_to_reject_reason(err),
                    },
                    maximum,
                )?;
                Ok(Some((res, settled.into_origin())))
            }
        }
    }

    pub(super) fn publish_spatial_beacon_tail(&mut self, maximum: usize) -> Result<()> {
        let Some(prev) = self
            .latest_module_bytes(M4_SPATIAL_BEACON_STATE_KEY)?
            .filter(|b| !b.is_empty())
        else {
            return Ok(());
        };
        let now = self.clock.time();
        let crisis_enc = self
            .build_spatial_candidate(&[])?
            .advance_spatial_crises_to_tick(now)
            .map_err(|_| invalid())?;
        if crisis_enc != prev {
            let _ = self.append_spatial_body(
                None,
                WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
                    module_id: M4_SPATIAL_BEACON_STATE_KEY.into(),
                    trace_id: format!("tick-{now}-spatial-crisis-advance"),
                    state: crisis_enc,
                }),
                maximum,
            )?;
        }
        let base_aid = (1u64 << 60) | now.saturating_mul(256);
        let (expired, refunds, beacon_enc) = self
            .build_spatial_candidate(&[])?
            .expire_due_site_beacons(base_aid, now)
            .map_err(|_| invalid())?;
        if !expired.is_empty() {
            for ev in refunds {
                let _ = self.apply_and_append_domain(None, ev, maximum)?;
            }
            if self.latest_module_bytes(M4_SPATIAL_BEACON_STATE_KEY)? != Some(beacon_enc.clone()) {
                let _ = self.append_spatial_body(
                    None,
                    WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
                        module_id: M4_SPATIAL_BEACON_STATE_KEY.into(),
                        trace_id: format!("tick-{now}-site-beacon-expiry"),
                        state: beacon_enc,
                    }),
                    maximum,
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn publish_due_governed_conflict_wars(&mut self, maximum: usize) -> Result<()> {
        if self
            .latest_module_bytes(CONFLICT_LOGISTICS_STATE_KEY)?
            .is_none_or(|b| b.is_empty())
        {
            return Ok(());
        }
        loop {
            let Some(c_bytes) = self.latest_module_bytes(CONFLICT_LOGISTICS_STATE_KEY)? else {
                break;
            };
            let p_bytes = self.latest_module_bytes(CONFLICT_WINDOW_PROGRESS_STATE_KEY)?;
            let now = self.clock.time();
            let mut probe = crate::WorldState::default();
            probe
                .module_states
                .insert(CONFLICT_LOGISTICS_STATE_KEY.into(), c_bytes.clone());
            if !probe
                .active_conflict_settlement_profile()
                .is_checkpoint_logistics_v1()
            {
                break;
            }
            let Ok(reg) = probe.conflict_logistics_registry() else {
                break;
            };
            let next_war = self.contribute(|ctx| {
                let mut chosen: Option<crate::WarState> = None;
                self.war_declarations
                    .visit(&self.base.state, ctx, |key, war, ctx| {
                        ctx.charge_work(2, 0)?;
                        if war_settlement::due(war, now)
                            && !self.wars.is_settled(key, ctx)?
                            && reg.instances.contains_key(&war.war_id)
                            && chosen.as_ref().is_none_or(|p| war.war_id < p.war_id)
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
            let (res, inst, encoded) =
                oasis7_world_state::settle_governed_conflict_bytes_for_due_war(
                    &c_bytes,
                    p_bytes.as_deref(),
                    &war.war_id,
                    war.declared_at,
                    now,
                )
                .map_err(|_| invalid())?
                .ok_or_else(invalid)?;
            let war_id_str = war.war_id.clone();
            let score = i64::from(inst.required_hold_windows_h.max(1)) * 10;
            let (win_id, lose_id, tag, agg_s, def_s) = match res {
                ConflictResolutionOutcomeV1::AttackerWinsControl => (
                    war.aggressor_alliance_id.clone(),
                    war.defender_alliance_id.clone(),
                    "attacker_wins_control",
                    score,
                    0,
                ),
                ConflictResolutionOutcomeV1::DefenderHoldsStatusQuo => (
                    war.defender_alliance_id.clone(),
                    war.aggressor_alliance_id.clone(),
                    "defender_holds_status_quo",
                    0,
                    score,
                ),
            };
            let fields = self
                .commands
                .stage
                .as_ref()
                .map(|s| s.indexed_state_root_fields(self.control))
                .transpose()?;
            let latest_stocks = fields.as_ref().map(|f| f.agent_resources);
            let war_ev = self.contribute(|ctx| {
                let mut team = |aid: &str, ctx: &mut ControlPageContext<'_, C>| -> Result<Vec<String>> {
                    let mut v: Vec<String> = self
                        .alliances
                        .get(aid, ctx)?
                        .map(|r| {
                            r.members
                                .iter()
                                .filter(|m| inst.enrolled_participants.contains(*m))
                                .cloned()
                                .collect()
                        })
                        .unwrap_or_default();
                    v.sort();
                    Ok(v)
                };
                let losers = team(&lose_id, ctx)?;
                let winners = team(&win_id, ctx)?;
                let mut outcomes = Vec::with_capacity(losers.len() + winners.len());
                let mut spoils = WarSpoils::new(war.intensity);
                for m in losers {
                    let (el, da) = if let Some(st) = latest_stocks {
                        pay_lookup(st.len(), &m, ctx)?;
                        if let Some(r) = st.get(&m) {
                            (
                                r.resources.get(ResourceKind::Electricity),
                                r.resources.get(ResourceKind::Data),
                            )
                        } else {
                            (
                                self.agents.latest_actor_stock(&m, ResourceKind::Electricity, ctx)?.unwrap_or(0),
                                self.agents.latest_actor_stock(&m, ResourceKind::Data, ctx)?.unwrap_or(0),
                            )
                        }
                    } else {
                        (
                            self.agents.latest_actor_stock(&m, ResourceKind::Electricity, ctx)?.unwrap_or(0),
                            self.agents.latest_actor_stock(&m, ResourceKind::Data, ctx)?.unwrap_or(0),
                        )
                    };
                    let [ed, dd, rd] = spoils.record_loss(el, da);
                    outcomes.push(WarParticipantOutcome {
                        agent_id: m,
                        electricity_delta: ed,
                        data_delta: dd,
                        reputation_delta: rd,
                    });
                }
                spoils.split(winners.len());
                for m in winners {
                    let [ed, dd, rd] = spoils.next_gain();
                    outcomes.push(WarParticipantOutcome {
                        agent_id: m,
                        electricity_delta: ed,
                        data_delta: dd,
                        reputation_delta: rd,
                    });
                }
                outcomes.sort_by(|a, b| a.agent_id.cmp(&b.agent_id));
                let summary = format!(
                    "checkpoint_logistics_v1: outcome={tag} tenure_transferred={} enrolled_outcomes={}",
                    inst.tenure_transferred,
                    outcomes.len()
                );
                let dom = DomainEvent::WarConcluded {
                    war_id: war.war_id,
                    winner_alliance_id: win_id,
                    loser_alliance_id: lose_id,
                    aggressor_score: agg_s,
                    defender_score: def_s,
                    summary,
                    participant_outcomes: outcomes,
                };
                Ok(ctx.clone_tick_domain_event_graph(&dom, maximum)?)
            })?;
            if encoded != c_bytes {
                let _ = self.append_spatial_body(
                    None,
                    WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
                        module_id: CONFLICT_LOGISTICS_STATE_KEY.into(),
                        trace_id: format!("conclude-governed-conflict-{}-{now}", war_id_str),
                        state: encoded,
                    }),
                    maximum,
                )?;
            }
            self.publish_war_conclusion(war_ev, maximum)?;
        }
        Ok(())
    }
}
