//! Paid-Tick FIFO, gameplay tail, and governed conflict war settlement for `#9840`.
use super::{
    FrontData, PublishedActionResult, TickFrame, TrustedCommandStage,
    agents::{AgentRows, pay_lookup},
    rule_settlement::{RuleActionOrigin, SettledRuleAction},
};
use crate::world::capability_authorization_command_stage::module_charge::NativeActorStock;
use crate::world::paged_actions::PagedActionError;
use crate::world::spatial_beacon_conflict_runtime::{
    CONFLICT_WINDOW_PROGRESS_STATE_KEY, build_governed_war_concluded_event,
    world_error_to_reject_reason,
};
use crate::world::war_settlement;
use crate::{
    AgentCell, CausedBy, DomainEvent, MaterialLedgerId, RejectReason, WorldEvent, WorldEventBody,
    WorldTime, agent_state::AgentState,
};
use oasis7_agent_api::conflict_logistics::{
    CONFLICT_LOGISTICS_STATE_KEY, ConflictLogisticsRegistryV1,
};
use oasis7_agent_api::spatial_beacon::{
    ESCROW_BEACON_ELECTRICITY_CUSTODY_AGENT_ID, EscrowBeaconSlot, M4_SPATIAL_BEACON_STATE_KEY,
    SiteBeaconCommandV1, SpatialBeaconRegistryV1, decode_site_beacon_body_action,
    escrow_beacon_material_custody_ledger, escrow_beacon_oc_custody_account,
};
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use oasis7_agent_api::world_resource::{checked_resource_add_v1, checked_resource_remove_v1};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_wasm_abi::ModuleStateUpdate;
use oasis7_world_state::{
    control_page_cbor::ControlPageContext,
    util::{JsonHashWorkErrorV1, measure_json_with_work_v1},
};
use std::{collections::BTreeSet, mem::size_of};

type Result<T> = std::result::Result<T, PagedActionError>;
fn invalid() -> PagedActionError {
    PagedActionError::Invalid("paid Tick spatial beacon / governed conflict")
}
fn reserve_more<C: FnMut() -> bool>(
    fee: &mut MemoryReservation,
    bytes: usize,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    if bytes > maximum.saturating_sub(fee.bytes()) {
        return Err(invalid());
    }
    ctx.charge_work(1 + (bytes / 256) as u64, bytes as u64)?;
    fee.merge(&mut ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?)
        .map_err(|_| invalid())
}
fn pay_row<T: serde::Serialize, C: FnMut() -> bool>(
    fee: &mut MemoryReservation,
    row: &T,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    let n =
        measure_json_with_work_v1(row, &mut |v, b| ctx.charge_work(v, b)).map_err(|e| match e {
            JsonHashWorkErrorV1::Work(e) => PagedActionError::from(e),
            _ => invalid(),
        })?;
    let bytes = n
        .checked_mul(32)
        .and_then(|v| v.checked_add(1024 + 4 * size_of::<T>()))
        .ok_or_else(invalid)?;
    reserve_more(fee, bytes, maximum, ctx)
}

#[derive(Default)]
struct BeaconTargets {
    agents: BTreeSet<String>,
    sites: BTreeSet<String>,
    kinds: BTreeSet<String>,
    oc_accts: BTreeSet<String>,
    ledgers: Vec<MaterialLedgerId>,
}
impl BeaconTargets {
    fn new() -> Self {
        Self {
            agents: BTreeSet::from([ESCROW_BEACON_ELECTRICITY_CUSTODY_AGENT_ID.to_string()]),
            ledgers: vec![MaterialLedgerId::World],
            ..Default::default()
        }
    }
    fn push_ledger(&mut self, l: &MaterialLedgerId) {
        if let MaterialLedgerId::Site(s) = l {
            self.sites.insert(s.clone());
        } else if let MaterialLedgerId::Agent(a) = l {
            self.agents.insert(a.clone());
        }
        if !self.ledgers.contains(l) {
            self.ledgers.push(l.clone());
        }
    }
    fn add_slot(&mut self, slot: &EscrowBeaconSlot) {
        self.agents.insert(slot.maker_owner_id.clone());
        self.oc_accts.insert(slot.maker_owner_id.clone());
        self.oc_accts.insert(slot.oc_custody_account_id());
        self.sites.insert(slot.site_id.clone());
        self.kinds.insert(slot.material_kind.clone());
        self.push_ledger(&slot.maker_material_ledger);
        self.push_ledger(&slot.material_custody_ledger());
    }
}

fn read_elec<C: FnMut() -> bool>(
    id: &str,
    stage: &TrustedCommandStage<'_>,
    agents: &AgentRows<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<i64> {
    match stage.supply_power(id, ctx)? {
        Some(v) => Ok(v),
        None => agents
            .latest_actor_stock(id, ResourceKind::Electricity, ctx)?
            .ok_or_else(invalid),
    }
}
fn stage_elec_transfer<'a, C: FnMut() -> bool>(
    (from_id, to_id, kind, amount): (&'a str, &'a str, ResourceKind, i64),
    now: WorldTime,
    maximum: usize,
    stage: &mut TrustedCommandStage<'_>,
    agents: &AgentRows<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Vec<super::agents::PreparedBuildActor>> {
    if kind != ResourceKind::Electricity {
        return Err(invalid());
    }
    let fb = read_elec(from_id, stage, agents, ctx)?;
    let targets = if from_id == to_id {
        vec![(from_id, fb)]
    } else {
        let tb = read_elec(to_id, stage, agents, ctx)?;
        let fa = checked_resource_remove_v1(kind, fb, amount).map_err(|_| invalid())?;
        let ta = checked_resource_add_v1(kind, tb, amount).map_err(|_| invalid())?;
        vec![(from_id, fa), (to_id, ta)]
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
        let other_edit = agents
            .actor_stock_override(id, ResourceKind::Data, ctx)?
            .map(|v| (ResourceKind::Data, v));
        let item = NativeActorStock {
            id,
            stock,
            kind: ResourceKind::Electricity,
            amount: after,
            other_edit,
            last_active: now,
        };
        stage.apply_supply_power(item, maximum, ctx)?;
    }
    Ok(edits)
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn latest_mod_bytes(&self, key: &str) -> Result<Option<Vec<u8>>> {
        if let Some(s) = self.commands.stage.as_ref()
            && let Some(b) = s
                .indexed_state_root_fields(self.control)?
                .module_states
                .get(key)
        {
            return Ok(Some(b.clone()));
        }
        Ok(self.base.state.module_states.get(key).cloned())
    }

    fn build_spatial_candidate(
        &self,
        action: Option<(&str, &SiteBeaconCommandV1)>,
        maximum: usize,
    ) -> Result<(crate::WorldState, MemoryReservation)> {
        let now = self.clock.time();
        let mod_bytes = self
            .latest_mod_bytes(M4_SPATIAL_BEACON_STATE_KEY)?
            .unwrap_or_default();
        let stage_stocks = self
            .commands
            .stage
            .as_ref()
            .map(|s| s.indexed_state_root_fields(self.control))
            .transpose()?
            .map(|f| f.agent_resources);
        self.contribute(|ctx| {
            let base = &self.base.state;
            let init = mod_bytes
                .len()
                .checked_mul(16)
                .and_then(|n| n.checked_add(4 * size_of::<crate::WorldState>() + 16384))
                .filter(|&n| n <= maximum)
                .ok_or_else(invalid)?;
            ctx.charge_work(12, init as u64)?;
            let mut fee = ctx.memory_budget().reserve(init, MemoryClass::Ordinary)?;
            let reg = if mod_bytes.is_empty() {
                SpatialBeaconRegistryV1::default()
            } else {
                SpatialBeaconRegistryV1::decode_bytes(&mod_bytes).map_err(|_| invalid())?
            };
            ctx.charge_work((reg.beacons_by_id.len() + 1) as u64, mod_bytes.len() as u64)?;
            let mut t = BeaconTargets::new();
            if let Some((actor, cmd)) = action {
                t.agents.insert(actor.to_string());
                t.oc_accts.insert(actor.to_string());
                match cmd {
                    SiteBeaconCommandV1::PostSiteBeacon {
                        beacon_id,
                        site_id,
                        maker_material_ledger,
                        material_kind,
                        ..
                    } => {
                        t.sites.insert(site_id.clone());
                        t.kinds.insert(material_kind.clone());
                        t.oc_accts
                            .insert(escrow_beacon_oc_custody_account(site_id, beacon_id));
                        t.push_ledger(maker_material_ledger);
                        t.push_ledger(&escrow_beacon_material_custody_ledger(site_id, beacon_id));
                        if let Some(slot) = reg.beacons_by_id.get(beacon_id) {
                            t.add_slot(slot);
                        }
                    }
                    SiteBeaconCommandV1::FulfillSiteBeacon {
                        site_id,
                        beacon_id,
                        taker_material_ledger,
                        ..
                    } => {
                        t.sites.insert(site_id.clone());
                        t.push_ledger(taker_material_ledger);
                        if let Some(slot) = reg.beacons_by_id.get(beacon_id) {
                            t.add_slot(slot);
                        }
                    }
                    SiteBeaconCommandV1::CancelSiteBeacon {
                        site_id, beacon_id, ..
                    } => {
                        t.sites.insert(site_id.clone());
                        if let Some(slot) = reg.beacons_by_id.get(beacon_id) {
                            t.add_slot(slot);
                        }
                    }
                }
            } else {
                for slot in reg.beacons_by_id.values() {
                    if slot.is_active() && now >= slot.expires_at_tick {
                        t.add_slot(slot);
                    }
                }
            }
            let debits = self.organization.project_debits(
                &self.factories.recipes,
                maximum.saturating_sub(fee.bytes()),
                ctx,
            )?;
            let mut cand = crate::WorldState {
                time: now,
                ..Default::default()
            };
            if !mod_bytes.is_empty() {
                cand.module_states
                    .insert(M4_SPATIAL_BEACON_STATE_KEY.into(), mod_bytes);
            }
            for l in &t.ledgers {
                if let MaterialLedgerId::Factory(fid) = l {
                    pay_lookup(base.retired_factory_ids.len(), fid, ctx)?;
                    if base.retired_factory_ids.contains(fid) {
                        reserve_more(&mut fee, fid.len() + 128, maximum, ctx)?;
                        cand.retired_factory_ids.insert(fid.clone());
                    }
                    if let Some(fr) = self.factories.read(fid, ctx)? {
                        let f = fr.factory();
                        pay_row(&mut fee, f, maximum, ctx)?;
                        t.sites.insert(f.site_id.clone());
                        cand.factories.insert(fid.clone(), f.clone());
                    }
                }
            }
            let mut locs = BTreeSet::new();
            for sid in &t.sites {
                pay_lookup(debits.recovery.sites.len(), sid, ctx)?;
                pay_lookup(base.factory_site_authorities.len(), sid, ctx)?;
                if let Some(a) = debits
                    .recovery
                    .sites
                    .get(sid.as_str())
                    .copied()
                    .or_else(|| base.factory_site_authorities.get(sid))
                {
                    pay_row(&mut fee, a, maximum, ctx)?;
                    locs.insert(a.location_id.clone());
                    cand.factory_site_authorities.insert(sid.clone(), a.clone());
                }
            }
            for aid in &t.agents {
                pay_lookup(debits.recovery.locations.len(), aid, ctx)?;
                pay_lookup(base.agent_location_authorities.len(), aid, ctx)?;
                if let Some(a) = debits
                    .recovery
                    .locations
                    .get(aid.as_str())
                    .copied()
                    .or_else(|| base.agent_location_authorities.get(aid))
                {
                    pay_row(&mut fee, a, maximum, ctx)?;
                    locs.insert(a.location_id.clone());
                    cand.agent_location_authorities
                        .insert(aid.clone(), a.clone());
                }
            }
            for lid in &locs {
                pay_lookup(base.location_anchors.len(), lid, ctx)?;
                if let Some(a) = base.location_anchors.get(lid) {
                    pay_row(&mut fee, a, maximum, ctx)?;
                    cand.location_anchors.insert(lid.clone(), a.clone());
                }
            }
            for mk in &t.kinds {
                pay_lookup(base.material_profiles.len(), mk, ctx)?;
                if let Some(p) = self.transit.material_profile(mk) {
                    pay_row(&mut fee, p, maximum, ctx)?;
                    cand.material_profiles.insert(mk.clone(), p.clone());
                }
                for l in &t.ledgers {
                    let v = self.materials.raw_balance(l, mk, ctx)?;
                    if v > 0 {
                        reserve_more(&mut fee, mk.len() + 256, maximum, ctx)?;
                        cand.material_ledgers
                            .entry(l.clone())
                            .or_default()
                            .insert(mk.clone(), v);
                        if *l == MaterialLedgerId::World {
                            cand.materials.insert(mk.clone(), v);
                        }
                    }
                }
            }
            for id in &t.agents {
                if self.agents.read(id, ctx)?.is_none() {
                    continue;
                }
                reserve_more(
                    &mut fee,
                    id.len() * 4 + 4 * size_of::<AgentCell>(),
                    maximum,
                    ctx,
                )?;
                let mut cell = AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), now);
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
                cand.agents.insert(id.clone(), cell);
            }
            let sup = self.starter_claims.supply(ctx)?;
            pay_row(&mut fee, sup, maximum, ctx)?;
            cand.main_token_supply = sup.clone();
            for acct in &t.oc_accts {
                if let Some(bal) = self.starter_claims.account(acct, ctx)? {
                    pay_row(&mut fee, bal, maximum, ctx)?;
                    cand.main_token_balances.insert(acct.clone(), bal.clone());
                }
                if let Some(n) = self.starter_claims.transfer_nonce(acct, ctx)? {
                    reserve_more(&mut fee, acct.len() * 4 + 128, maximum, ctx)?;
                    cand.main_token_transfer_nonces.insert(acct.clone(), n);
                }
            }
            Ok((cand, fee))
        })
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
                    .map_err(PagedActionError::from)
            })
        })?;
        let id = stage.append_indexed_spatial_beacon_event(control, cause, owned)?;
        Ok(PublishedActionResult { id, index })
    }

    fn append_mod_update(
        &mut self,
        cause: Option<u64>,
        key: &str,
        trace_id: String,
        state: Vec<u8>,
        maximum: usize,
    ) -> Result<PublishedActionResult> {
        let upd = ModuleStateUpdate {
            module_id: key.into(),
            trace_id,
            state,
        };
        self.append_spatial_body(cause, WorldEventBody::ModuleStateUpdated(upd), maximum)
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
                self.apply_recorded_direct_material_transfer(&event, maximum)?
            }
            DomainEvent::AgentRegistered { agent_id, pos, .. } => {
                let (agents, materials) = (&mut self.agents, &mut self.materials);
                control
                    .with_io(|tx, _, _, ctx| {
                        tx.contribute(|_| {
                            ctx.contribute(|ctx| {
                                let norm = materials.prepare_normalization(maximum, ctx)?;
                                agents
                                    .contribute_registration(agent_id, *pos, now, maximum, ctx)?;
                                agents.route_mailbox_data(&event, maximum, ctx)?;
                                Ok::<_, PagedActionError>(norm)
                            })
                        })
                    })?
                    .apply();
            }
            DomainEvent::ResourceTransferred {
                from_agent_id,
                to_agent_id,
                kind,
                amount,
            } => {
                let mut stage = self.commands.stage.take().ok_or_else(invalid)?;
                let (agents, materials) = (&mut self.agents, &mut self.materials);
                let args = (from_agent_id.as_str(), to_agent_id.as_str(), *kind, *amount);
                let res = control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| {
                        ctx.contribute(|ctx| {
                            let edits =
                                stage_elec_transfer(args, now, maximum, &mut stage, agents, ctx)?;
                            let norm = materials.prepare_normalization(maximum, ctx)?;
                            agents.route_mailbox_data(&event, maximum, ctx)?;
                            Ok::<_, PagedActionError>((norm, edits))
                        })
                    })
                });
                self.commands.stage = Some(stage);
                let (norm, edits) = res?;
                norm.apply();
                for ed in edits {
                    ed.apply(agents);
                }
            }
            DomainEvent::MainTokenTransferred { .. } => {
                let (tokens, agents, materials) = (
                    &mut self.starter_claims,
                    &mut self.agents,
                    &mut self.materials,
                );
                control
                    .with_io(|tx, _, _, ctx| {
                        tx.contribute(|_| {
                            ctx.contribute(|ctx| {
                                tokens.apply_recorded_main_token_transfer(
                                    &event, now, maximum, ctx,
                                )?;
                                let norm = materials.prepare_normalization(maximum, ctx)?;
                                agents.route_mailbox_data(&event, maximum, ctx)?;
                                Ok::<_, PagedActionError>(norm)
                            })
                        })
                    })?
                    .apply();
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

    fn reject_site_beacon<'front>(
        &mut self,
        aid: u64,
        reason: RejectReason,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>> {
        let r = self.apply_and_append_domain(
            Some(aid),
            DomainEvent::ActionRejected {
                action_id: aid,
                reason,
            },
            maximum,
        )?;
        Ok(Some((r, settled.into_origin())))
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
            return self.reject_site_beacon(
                aid,
                RejectReason::AgentNotFound { agent_id: actor_id },
                settled,
                maximum,
            );
        }
        let cmd: SiteBeaconCommandV1 = match parsed {
            Ok(c) => c,
            Err(n) => {
                return self.reject_site_beacon(
                    aid,
                    RejectReason::RuleDenied { notes: vec![n] },
                    settled,
                    maximum,
                );
            }
        };
        let (mut cand, _fee) =
            self.build_spatial_candidate(Some((actor_id.as_str(), &cmd)), maximum)?;
        match cand.execute_site_beacon_command(aid, &actor_id, &cmd, self.clock.time()) {
            Ok((_, evs, state)) => {
                drop((cand, _fee));
                let mut first = None;
                for ev in evs {
                    let p = self.apply_and_append_domain(Some(aid), ev, maximum)?;
                    first.get_or_insert(p);
                }
                let reg_res = self.append_mod_update(
                    Some(aid),
                    M4_SPATIAL_BEACON_STATE_KEY,
                    format!("action-{aid}-site-escrow-beacon"),
                    state,
                    maximum,
                )?;
                Ok(Some((first.unwrap_or(reg_res), settled.into_origin())))
            }
            Err(e) => {
                drop((cand, _fee));
                self.reject_site_beacon(aid, world_error_to_reject_reason(e), settled, maximum)
            }
        }
    }

    pub(super) fn publish_spatial_beacon_tail(&mut self, maximum: usize) -> Result<()> {
        let Some(prev) = self
            .latest_mod_bytes(M4_SPATIAL_BEACON_STATE_KEY)?
            .filter(|b| !b.is_empty())
        else {
            return Ok(());
        };
        let now = self.clock.time();
        let (c_enc, has_due_beacons) = self.contribute(|ctx| {
            let bytes = prev
                .len()
                .checked_mul(16)
                .and_then(|n| n.checked_add(8192))
                .filter(|&n| n <= maximum)
                .ok_or_else(invalid)?;
            ctx.charge_work(8, bytes as u64)?;
            let _fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
            let mut reg = SpatialBeaconRegistryV1::decode_bytes(&prev).map_err(|_| invalid())?;
            ctx.charge_work(
                (reg.spatial_crises_v2.len() + reg.beacons_by_id.len() + 1) as u64,
                prev.len() as u64,
            )?;
            for c in reg.spatial_crises_v2.values_mut() {
                c.status = c.phase_at_tick(now);
            }
            let due = reg
                .beacons_by_id
                .values()
                .any(|s| s.is_active() && now >= s.expires_at_tick);
            Ok((reg.encode_bytes(), due))
        })?;
        if c_enc != prev {
            let _ = self.append_mod_update(
                None,
                M4_SPATIAL_BEACON_STATE_KEY,
                format!("tick-{now}-spatial-crisis-advance"),
                c_enc,
                maximum,
            )?;
        }
        if !has_due_beacons {
            return Ok(());
        }
        let (mut cand, _fee) = self.build_spatial_candidate(None, maximum)?;
        let (expired, refunds, b_enc) = cand
            .expire_due_site_beacons((1u64 << 60) | now.saturating_mul(256), now)
            .map_err(|_| invalid())?;
        drop((cand, _fee));
        if !expired.is_empty() {
            for ev in refunds {
                let _ = self.apply_and_append_domain(None, ev, maximum)?;
            }
            if self.latest_mod_bytes(M4_SPATIAL_BEACON_STATE_KEY)? != Some(b_enc.clone()) {
                let _ = self.append_mod_update(
                    None,
                    M4_SPATIAL_BEACON_STATE_KEY,
                    format!("tick-{now}-site-beacon-expiry"),
                    b_enc,
                    maximum,
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn publish_due_governed_conflict_wars(&mut self, maximum: usize) -> Result<()> {
        if self
            .latest_mod_bytes(CONFLICT_LOGISTICS_STATE_KEY)?
            .is_none_or(|b| b.is_empty())
        {
            return Ok(());
        }
        loop {
            let Some(cb) = self.latest_mod_bytes(CONFLICT_LOGISTICS_STATE_KEY)? else {
                break;
            };
            let (pb, now) = (
                self.latest_mod_bytes(CONFLICT_WINDOW_PROGRESS_STATE_KEY)?,
                self.clock.time(),
            );
            let next_war = self.contribute(|ctx| {
                let bytes = cb
                    .len()
                    .checked_add(pb.as_ref().map_or(0, Vec::len))
                    .and_then(|n| n.checked_mul(16))
                    .and_then(|n| n.checked_add(8192))
                    .filter(|&n| n <= maximum)
                    .ok_or_else(invalid)?;
                ctx.charge_work(8, bytes as u64)?;
                let _fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
                let Ok(reg) = ConflictLogisticsRegistryV1::decode_bytes(&cb) else {
                    return Ok(None);
                };
                if !reg.active_profile.is_checkpoint_logistics_v1() {
                    return Ok(None);
                }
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
            let Some(war) = next_war else { break };
            let (res, inst, encoded) = self.contribute(|ctx| {
                let bytes = cb
                    .len()
                    .checked_add(pb.as_ref().map_or(0, Vec::len))
                    .and_then(|n| n.checked_mul(16))
                    .and_then(|n| n.checked_add(8192))
                    .filter(|&n| n <= maximum)
                    .ok_or_else(invalid)?;
                ctx.charge_work(12, bytes as u64)?;
                let _fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
                oasis7_world_state::settle_governed_conflict_bytes_for_due_war(
                    &cb,
                    pb.as_deref(),
                    &war.war_id,
                    war.declared_at,
                    now,
                )
                .map_err(|_| invalid())?
                .ok_or_else(invalid)
            })?;
            let fields = self
                .commands
                .stage
                .as_ref()
                .map(|s| s.indexed_state_root_fields(self.control))
                .transpose()?;
            let latest_stocks = fields.as_ref().map(|f| f.agent_resources);
            let war_ev = self.contribute(|ctx| {
                let cell = std::cell::RefCell::new(ctx);
                let dom = build_governed_war_concluded_event::<PagedActionError>(
                    &war,
                    res,
                    &inst,
                    |aid| {
                        Ok(self
                            .alliances
                            .get(aid, *cell.borrow_mut())?
                            .map(|r| r.members.clone())
                            .unwrap_or_default())
                    },
                    |m| {
                        let mut c = cell.borrow_mut();
                        if let Some(st) = latest_stocks {
                            pay_lookup(st.len(), m, *c)?;
                            if let Some(r) = st.get(m) {
                                return Ok((
                                    r.resources.get(ResourceKind::Electricity),
                                    r.resources.get(ResourceKind::Data),
                                ));
                            }
                        }
                        let el = self
                            .agents
                            .latest_actor_stock(m, ResourceKind::Electricity, *c)?
                            .unwrap_or(0);
                        let da = self
                            .agents
                            .latest_actor_stock(m, ResourceKind::Data, *c)?
                            .unwrap_or(0);
                        Ok((el, da))
                    },
                )?;
                Ok(cell
                    .into_inner()
                    .clone_tick_domain_event_graph(&dom, maximum)?)
            })?;
            if encoded != cb {
                let _ = self.append_mod_update(
                    None,
                    CONFLICT_LOGISTICS_STATE_KEY,
                    format!("conclude-governed-conflict-{}-{now}", war.war_id),
                    encoded,
                    maximum,
                )?;
            }
            self.publish_war_conclusion(war_ev, maximum)?;
        }
        Ok(())
    }
}
