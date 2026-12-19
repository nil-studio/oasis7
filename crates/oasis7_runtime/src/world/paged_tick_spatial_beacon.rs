//! Paid-Tick FIFO, gameplay tail, and governed conflict war settlement for `#9840`.
use super::{
    FrontData, PublishedActionResult, TickFrame, TrustedCommandStage,
    agents::{AgentRows, pay_lookup},
    rule_settlement::{RuleActionOrigin, SettledRuleAction},
};
use crate::world::capability_authorization_command_stage::module_charge::NativeActorStock;
use crate::world::paged_actions::PagedActionError;
use crate::world::spatial_beacon_conflict_runtime::world_error_to_reject_reason;
use crate::{
    AgentCell, CausedBy, DomainEvent, MaterialLedgerId, RejectReason, WorldEvent, WorldEventBody,
    WorldTime, agent_state::AgentState,
};
use oasis7_agent_api::spatial_beacon::{
    BODY_ACTION_KIND_SITE_ESCROW_BEACON_V1, ESCROW_BEACON_ELECTRICITY_CUSTODY_AGENT_ID,
    EscrowBeaconSlot, M4_SPATIAL_BEACON_STATE_KEY, SiteBeaconCommandV1 as Cmd,
    SpatialBeaconRegistryV1, escrow_beacon_material_custody_ledger,
    escrow_beacon_oc_custody_account,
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
macro_rules! paid_io {
    ($ctrl:expr, |$ctx:ident| $body:expr) => {
        $ctrl.with_io(|tx, _, _, ctx| tx.contribute(|_| ctx.contribute(|$ctx| $body)))
    };
}
struct Meter<'a, 'b, C> {
    fee: MemoryReservation,
    max: usize,
    ctx: &'a mut ControlPageContext<'b, C>,
}
fn json_len<T: serde::Serialize, C: FnMut() -> bool>(
    row: &T,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    measure_json_with_work_v1(row, &mut |v, b| ctx.charge_work(v, b)).map_err(|e| match e {
        JsonHashWorkErrorV1::Work(w) => PagedActionError::from(w),
        _ => invalid(),
    })
}
impl<'a, 'b, C: FnMut() -> bool> Meter<'a, 'b, C> {
    fn new(
        len: usize,
        extra: usize,
        max: usize,
        ctx: &'a mut ControlPageContext<'b, C>,
    ) -> Result<Self> {
        let bytes = len
            .checked_mul(16)
            .and_then(|n| n.checked_add(extra))
            .filter(|&n| n <= max)
            .ok_or_else(invalid)?;
        ctx.charge_work(12, bytes as u64)?;
        Ok(Self {
            fee: ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?,
            max,
            ctx,
        })
    }
    fn rem(&self) -> usize {
        self.max.saturating_sub(self.fee.bytes())
    }
    fn more(&mut self, bytes: usize) -> Result<()> {
        if bytes > self.rem() {
            return Err(invalid());
        }
        self.ctx
            .charge_work(1 + (bytes / 256) as u64, bytes as u64)?;
        let mut next = self
            .ctx
            .memory_budget()
            .reserve(bytes, MemoryClass::Ordinary)?;
        self.fee.merge(&mut next).map_err(|_| invalid())
    }
    fn pay<T: serde::Serialize>(&mut self, row: &T) -> Result<()> {
        let n = json_len(row, self.ctx)?;
        self.more(
            n.checked_mul(32)
                .and_then(|v| v.checked_add(1024 + 4 * size_of::<T>()))
                .ok_or_else(invalid)?,
        )
    }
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
    fn from_scope(
        now: WorldTime,
        reg: &SpatialBeaconRegistryV1,
        action: Option<(&str, &Cmd)>,
    ) -> Self {
        let mut t = Self {
            agents: BTreeSet::from([ESCROW_BEACON_ELECTRICITY_CUSTODY_AGENT_ID.into()]),
            ledgers: vec![MaterialLedgerId::World],
            ..Default::default()
        };
        let Some((actor, cmd)) = action else {
            for s in reg
                .beacons_by_id
                .values()
                .filter(|s| s.is_active() && now >= s.expires_at_tick)
            {
                t.add_slot(s);
            }
            return t;
        };
        t.agents.insert(actor.into());
        t.oc_accts.insert(actor.into());
        let (sid, bid) = match cmd {
            Cmd::PostSiteBeacon {
                beacon_id: b,
                site_id: s,
                maker_material_ledger: l,
                material_kind: k,
                ..
            } => {
                t.kinds.insert(k.clone());
                t.oc_accts.insert(escrow_beacon_oc_custody_account(s, b));
                for x in [l, &escrow_beacon_material_custody_ledger(s, b)] {
                    t.push_ledger(x);
                }
                (s, b)
            }
            Cmd::FulfillSiteBeacon {
                site_id: s,
                beacon_id: b,
                taker_material_ledger: l,
                ..
            } => {
                t.push_ledger(l);
                (s, b)
            }
            Cmd::CancelSiteBeacon {
                site_id: s,
                beacon_id: b,
                ..
            } => (s, b),
        };
        t.sites.insert(sid.clone());
        if let Some(s) = reg.beacons_by_id.get(bid) {
            t.add_slot(s);
        }
        t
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
    fn add_slot(&mut self, s: &EscrowBeaconSlot) {
        self.agents.insert(s.maker_owner_id.clone());
        self.oc_accts.insert(s.maker_owner_id.clone());
        self.oc_accts.insert(s.oc_custody_account_id());
        self.sites.insert(s.site_id.clone());
        self.kinds.insert(s.material_kind.clone());
        self.push_ledger(&s.maker_material_ledger);
        self.push_ledger(&s.material_custody_ledger());
    }
}
fn stage_elec_transfer<'a, C: FnMut() -> bool>(
    (from_id, to_id, kind, amount): (&'a str, &'a str, ResourceKind, i64),
    (now, max): (WorldTime, usize),
    stage: &mut TrustedCommandStage<'_>,
    agents: &AgentRows<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Vec<super::agents::PreparedBuildActor>> {
    if kind != ResourceKind::Electricity {
        return Err(invalid());
    }
    let rd = |id: &str, s: &TrustedCommandStage<'_>, c: &mut ControlPageContext<'_, C>| match s
        .supply_power(id, c)?
    {
        Some(v) => Ok(v),
        None => agents
            .latest_actor_stock(id, ResourceKind::Electricity, c)?
            .ok_or_else(invalid),
    };
    let fb = rd(from_id, stage, ctx)?;
    let targets = if from_id == to_id {
        vec![(from_id, fb)]
    } else {
        let tb = rd(to_id, stage, ctx)?;
        let fa = checked_resource_remove_v1(kind, fb, amount).map_err(|_| invalid())?;
        let ta = checked_resource_add_v1(kind, tb, amount).map_err(|_| invalid())?;
        vec![(from_id, fa), (to_id, ta)]
    };
    let mut edits = Vec::with_capacity(targets.len());
    for (id, after) in targets {
        let el_edit = Some((ResourceKind::Electricity, after));
        edits.push(agents.prepare_actor_stock(id, el_edit, None, ctx)?);
        let stock = agents.resources(id, ctx)?.ok_or_else(invalid)?;
        let other = agents
            .actor_stock_override(id, ResourceKind::Data, ctx)?
            .map(|v| (ResourceKind::Data, v));
        let row = NativeActorStock {
            id,
            stock,
            kind: ResourceKind::Electricity,
            amount: after,
            other_edit: other,
            last_active: now,
        };
        stage.apply_supply_power(row, max, ctx)?;
    }
    Ok(edits)
}
type FundedEv = (DomainEvent, MemoryReservation);
type FundedBatch = (Vec<FundedEv>, Vec<u8>, MemoryReservation);
fn fund_bytes<C: FnMut() -> bool>(
    b: Vec<u8>,
    max: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(Vec<u8>, MemoryReservation)> {
    let sb = b
        .len()
        .checked_add(512)
        .filter(|&n| n <= max)
        .ok_or_else(invalid)?;
    ctx.charge_work(1 + (sb / 256) as u64, sb as u64)?;
    Ok((b, ctx.memory_budget().reserve(sb, MemoryClass::Ordinary)?))
}
fn fund_ev<C: FnMut() -> bool>(
    ev: DomainEvent,
    max: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<FundedEv> {
    let mut m = Meter::new(0, 1024, max, ctx)?;
    m.pay(&ev)?;
    Ok((ev, m.fee))
}
fn fund_batch<C: FnMut() -> bool>(
    evs: Vec<DomainEvent>,
    st: Vec<u8>,
    max: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<FundedBatch> {
    let mut out = Vec::new();
    out.try_reserve_exact(evs.len()).map_err(|_| invalid())?;
    for ev in evs {
        out.push(fund_ev(ev, max, ctx)?);
    }
    let (st, sf) = fund_bytes(st, max, ctx)?;
    Ok((out, st, sf))
}
impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn latest_mod_bytes(&self) -> Result<Option<&[u8]>> {
        if let Some(s) = self.commands.stage.as_ref()
            && let Some(b) = s
                .indexed_state_root_fields(self.control)?
                .module_states
                .get(M4_SPATIAL_BEACON_STATE_KEY)
        {
            return Ok(Some(b.as_slice()));
        }
        Ok(self
            .base
            .state
            .module_states
            .get(M4_SPATIAL_BEACON_STATE_KEY)
            .map(Vec::as_slice))
    }
    fn build_spatial_candidate(
        &self,
        action: Option<(&str, &Cmd)>,
        max: usize,
    ) -> Result<(crate::WorldState, MemoryReservation)> {
        let now = self.clock.time();
        let mod_bytes = self.latest_mod_bytes()?.unwrap_or_default();
        let st_res = self
            .commands
            .stage
            .as_ref()
            .map(|s| s.indexed_state_root_fields(self.control))
            .transpose()?;
        let stocks = st_res.map(|f| f.agent_resources);
        self.contribute(|ctx| {
            let base = &self.base.state;
            let mut m = Meter::new(
                mod_bytes.len(),
                4 * size_of::<crate::WorldState>() + 16384,
                max,
                ctx,
            )?;
            let reg = if mod_bytes.is_empty() {
                SpatialBeaconRegistryV1::default()
            } else {
                decode_json_metered(mod_bytes, m.ctx)?
            };
            m.ctx
                .charge_work((reg.beacons_by_id.len() + 1) as u64, mod_bytes.len() as u64)?;
            let mut t = BeaconTargets::from_scope(now, &reg, action);
            let debits =
                self.organization
                    .project_debits(&self.factories.recipes, m.rem(), m.ctx)?;
            let mut cand = crate::WorldState {
                time: now,
                ..Default::default()
            };
            if !mod_bytes.is_empty() {
                cand.module_states
                    .insert(M4_SPATIAL_BEACON_STATE_KEY.into(), mod_bytes.to_vec());
            }
            for l in &t.ledgers {
                let MaterialLedgerId::Factory(fid) = l else {
                    continue;
                };
                pay_lookup(base.retired_factory_ids.len(), fid, m.ctx)?;
                if base.retired_factory_ids.contains(fid) {
                    m.more(fid.len() + 128)?;
                    cand.retired_factory_ids.insert(fid.clone());
                }
                if let Some(fr) = self.factories.read(fid, m.ctx)? {
                    let f = fr.factory();
                    m.pay(f)?;
                    t.sites.insert(f.site_id.clone());
                    cand.factories.insert(fid.clone(), f.clone());
                }
            }
            let mut locs = BTreeSet::new();
            for sid in &t.sites {
                pay_lookup(debits.recovery.sites.len(), sid, m.ctx)?;
                pay_lookup(base.factory_site_authorities.len(), sid, m.ctx)?;
                let site_au = debits.recovery.sites.get(sid.as_str()).copied();
                if let Some(a) = site_au.or_else(|| base.factory_site_authorities.get(sid)) {
                    m.pay(a)?;
                    locs.insert(a.location_id.clone());
                    cand.factory_site_authorities.insert(sid.clone(), a.clone());
                }
            }
            for aid in &t.agents {
                pay_lookup(debits.recovery.locations.len(), aid, m.ctx)?;
                pay_lookup(base.agent_location_authorities.len(), aid, m.ctx)?;
                let loc_au = debits.recovery.locations.get(aid.as_str()).copied();
                if let Some(a) = loc_au.or_else(|| base.agent_location_authorities.get(aid)) {
                    m.pay(a)?;
                    locs.insert(a.location_id.clone());
                    cand.agent_location_authorities
                        .insert(aid.clone(), a.clone());
                }
            }
            for lid in &locs {
                pay_lookup(base.location_anchors.len(), lid, m.ctx)?;
                if let Some(a) = base.location_anchors.get(lid) {
                    m.pay(a)?;
                    cand.location_anchors.insert(lid.clone(), a.clone());
                }
            }
            for mk in &t.kinds {
                pay_lookup(base.material_profiles.len(), mk, m.ctx)?;
                if let Some(p) = self.transit.material_profile(mk) {
                    m.pay(p)?;
                    cand.material_profiles.insert(mk.clone(), p.clone());
                }
                for l in &t.ledgers {
                    let v = self.materials.raw_balance(l, mk, m.ctx)?;
                    if v > 0 {
                        m.more(mk.len() + 256)?;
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
                if self.agents.read(id, m.ctx)?.is_none() {
                    continue;
                }
                m.more(id.len() * 4 + 4 * size_of::<AgentCell>())?;
                let mut cell = AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), now);
                let elec = if let Some(st) = stocks
                    && let Some(r) = st.get(id)
                {
                    pay_lookup(st.len(), id, m.ctx)?;
                    Some(r.resources.get(ResourceKind::Electricity))
                } else {
                    self.agents
                        .latest_actor_stock(id, ResourceKind::Electricity, m.ctx)?
                };
                if let Some(v) = elec {
                    let _ = cell.state.resources.set(ResourceKind::Electricity, v);
                }
                cand.agents.insert(id.clone(), cell);
            }
            let sup = self.starter_claims.supply(m.ctx)?;
            m.pay(sup)?;
            cand.main_token_supply = sup.clone();
            for acct in &t.oc_accts {
                if let Some(bal) = self.starter_claims.account(acct, m.ctx)? {
                    m.pay(bal)?;
                    cand.main_token_balances.insert(acct.clone(), bal.clone());
                }
                if let Some(n) = self.starter_claims.transfer_nonce(acct, m.ctx)? {
                    m.more(acct.len() * 4 + 128)?;
                    cand.main_token_transfer_nonces.insert(acct.clone(), n);
                }
            }
            Ok((cand, m.fee))
        })
    }
    fn append_spatial_body(
        &mut self,
        cause: Option<u64>,
        body: WorldEventBody,
        max: usize,
    ) -> Result<PublishedActionResult> {
        self.ensure_tick_journal_stage()?;
        let stage = self.commands.stage.as_mut().ok_or_else(invalid)?;
        let (index, meta, ctrl) = (
            stage.private_event_count(),
            stage.module_event_metadata(),
            self.control,
        );
        let src = WorldEvent {
            id: meta.id,
            time: meta.time,
            caused_by: cause.map(CausedBy::Action),
            body,
        };
        let owned = paid_io!(ctrl, |ctx| ctx
            .clone_tick_event_graph(&src, max)
            .map_err(PagedActionError::from))?;
        Ok(PublishedActionResult {
            id: stage.append_indexed_spatial_beacon_event(ctrl, cause, owned)?,
            index,
        })
    }
    fn append_mod(
        &mut self,
        cause: Option<u64>,
        trace_id: String,
        state: Vec<u8>,
        max: usize,
    ) -> Result<PublishedActionResult> {
        let upd = ModuleStateUpdate {
            module_id: M4_SPATIAL_BEACON_STATE_KEY.into(),
            trace_id,
            state,
        };
        self.append_spatial_body(cause, WorldEventBody::ModuleStateUpdated(upd), max)
    }
    fn apply_recorded_direct_material_transfer(
        &mut self,
        ev: &DomainEvent,
        max: usize,
    ) -> Result<()> {
        use super::material_transit::{TransferView, prepare_direct};
        use oasis7_world_state::state::industry_transition::material_replay::DirectTransferReplay as Dir;
        let (now, ctrl) = (self.clock.time(), self.control);
        let st_res = self
            .commands
            .stage
            .as_ref()
            .map(|s| s.indexed_state_root_fields(ctrl))
            .transpose()?;
        let (stock, logistics, materials) = (
            st_res.map(|f| f.agent_resources),
            &self.transit,
            &self.materials,
        );
        let (factories, actors, organization) = (
            &self.factories,
            &self.agents,
            Some((&self.organization, max)),
        );
        let writes = paid_io!(ctrl, |ctx| {
            logistics.qualify(ctx)?;
            let view = TransferView {
                logistics,
                materials,
                factories,
                actors,
                organization,
                stock,
                ctx,
            };
            prepare_direct(Dir::from_event(ev).ok_or_else(invalid)?, now, max, view)
        })?;
        writes.apply(&mut self.materials, &mut self.agents, &mut self.transit);
        let agents = &mut self.agents;
        paid_io!(ctrl, |ctx| agents.route_mailbox_data(ev, max, ctx))
    }
    fn apply_and_append_domain(
        &mut self,
        cause: Option<u64>,
        event: DomainEvent,
        max: usize,
    ) -> Result<PublishedActionResult> {
        self.ensure_tick_journal_stage()?;
        let (now, ctrl) = (self.clock.time(), self.control);
        match &event {
            DomainEvent::MaterialTransferred { .. } => {
                self.apply_recorded_direct_material_transfer(&event, max)?
            }
            DomainEvent::AgentRegistered { agent_id, pos, .. } => {
                let (agents, mats) = (&mut self.agents, &mut self.materials);
                paid_io!(ctrl, |ctx| {
                    let norm = mats.prepare_normalization(max, ctx)?;
                    agents.contribute_registration(agent_id, *pos, now, max, ctx)?;
                    agents.route_mailbox_data(&event, max, ctx)?;
                    Ok::<_, PagedActionError>(norm)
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
                let (agents, mats) = (&mut self.agents, &mut self.materials);
                let args = (from_agent_id.as_str(), to_agent_id.as_str(), *kind, *amount);
                let res = paid_io!(ctrl, |ctx| {
                    let edits = stage_elec_transfer(args, (now, max), &mut stage, agents, ctx)?;
                    let norm = mats.prepare_normalization(max, ctx)?;
                    agents.route_mailbox_data(&event, max, ctx)?;
                    Ok::<_, PagedActionError>((norm, edits))
                });
                self.commands.stage = Some(stage);
                let (norm, edits) = res?;
                norm.apply();
                for ed in edits {
                    ed.apply(agents);
                }
            }
            DomainEvent::MainTokenTransferred { .. } => {
                let (tok, ag, mats) = (
                    &mut self.starter_claims,
                    &mut self.agents,
                    &mut self.materials,
                );
                paid_io!(ctrl, |ctx| {
                    tok.apply_recorded_main_token_transfer(&event, now, max, ctx)?;
                    let norm = mats.prepare_normalization(max, ctx)?;
                    ag.route_mailbox_data(&event, max, ctx)?;
                    Ok::<_, PagedActionError>(norm)
                })?
                .apply();
            }
            DomainEvent::ActionRejected { .. } => {
                let mats = &mut self.materials;
                paid_io!(ctrl, |ctx| mats.prepare_normalization(max, ctx))?.apply();
            }
            _ => return Err(invalid()),
        }
        self.append_spatial_body(cause, WorldEventBody::Domain(event), max)
    }
    fn emit_rej<'f>(
        &mut self,
        aid: u64,
        (ev, fee): (DomainEvent, MemoryReservation),
        s: SettledRuleAction<'f>,
        max: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'f>)>> {
        let res = self.apply_and_append_domain(Some(aid), ev, max)?;
        drop(fee);
        Ok(Some((res, s.into_origin())))
    }
    pub(super) fn publish_site_beacon_action<'front>(
        &mut self,
        front: &'front FrontData,
        settled: SettledRuleAction<'front>,
        max: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>> {
        let selected = self.admitted_rule_action(front, &settled)?;
        let crate::Action::BodyAction {
            agent_id,
            kind,
            payload,
        } = &selected.action
        else {
            return Ok(None);
        };
        if kind != BODY_ACTION_KIND_SITE_ESCROW_BEACON_V1 {
            return Ok(None);
        }
        let aid = front.original.id;
        let step1 = self.contribute(|ctx| {
            if self.agents.read(agent_id, ctx)?.is_none() {
                let m = Meter::new(agent_id.len(), 512, max, ctx)?;
                let reason = RejectReason::AgentNotFound {
                    agent_id: agent_id.clone(),
                };
                return Ok(Err((
                    DomainEvent::ActionRejected {
                        action_id: aid,
                        reason,
                    },
                    m.fee,
                )));
            }
            let n = json_len(payload, ctx)?;
            let mut m = Meter::new(n, 4 * size_of::<Cmd>() + 2048, max, ctx)?;
            match <Cmd as serde::Deserialize>::deserialize(payload) {
                Ok(c) => Ok(Ok((c, m.fee))),
                Err(e) => {
                    let msg = format!("invalid SiteBeaconCommandV1 payload: {e}");
                    m.more(msg.len() + 256)?;
                    let reason = RejectReason::RuleDenied { notes: vec![msg] };
                    Ok(Err((
                        DomainEvent::ActionRejected {
                            action_id: aid,
                            reason,
                        },
                        m.fee,
                    )))
                }
            }
        })?;
        let (cmd, cmd_fee) = match step1 {
            Ok(pair) => pair,
            Err(rej) => return self.emit_rej(aid, rej, settled, max),
        };
        let (mut cand, cand_fee) =
            self.build_spatial_candidate(Some((agent_id.as_str(), &cmd)), max)?;
        let exec = self.contribute(|ctx| {
            let mlen = cand
                .module_states
                .get(M4_SPATIAL_BEACON_STATE_KEY)
                .map_or(0, Vec::len);
            let _sc = Meter::new(mlen / 8 + 1, mlen + 8192, max, ctx)?;
            match cand.execute_site_beacon_command(aid, agent_id, &cmd, self.clock.time()) {
                Ok((_, evs, state)) => Ok(Ok(fund_batch(evs, state, max, ctx)?)),
                Err(e) => {
                    let ev = DomainEvent::ActionRejected {
                        action_id: aid,
                        reason: world_error_to_reject_reason(e),
                    };
                    Ok(Err(fund_ev(ev, max, ctx)?))
                }
            }
        })?;
        drop((cand, cand_fee, cmd, cmd_fee));
        match exec {
            Ok((evs, state, sf)) => {
                for (ev, ef) in evs {
                    let _ = self.apply_and_append_domain(Some(aid), ev, max)?;
                    drop(ef);
                }
                let reg_res = self.append_mod(
                    Some(aid),
                    format!("action-{aid}-site-escrow-beacon"),
                    state,
                    max,
                )?;
                drop(sf);
                Ok(Some((reg_res, settled.into_origin())))
            }
            Err(rej) => self.emit_rej(aid, rej, settled, max),
        }
    }
    pub(super) fn publish_spatial_beacon_tail(&mut self, max: usize) -> Result<()> {
        let Some(prev) = self.latest_mod_bytes()?.filter(|b| !b.is_empty()) else {
            return Ok(());
        };
        let now = self.clock.time();
        let (c_enc, has_due) = self.contribute(|ctx| {
            let mut m = Meter::new(prev.len() / 2 + 1, prev.len() + 8192, max, ctx)?;
            let mut reg = decode_json_metered::<SpatialBeaconRegistryV1, _>(prev, m.ctx)?;
            for c in reg.spatial_crises_v2.values_mut() {
                m.ctx.charge_work(2, 128)?;
                c.status = c.phase_at_tick(now);
            }
            let mut due = false;
            for s in reg.beacons_by_id.values() {
                m.ctx.charge_work(2, size_of::<EscrowBeaconSlot>() as u64)?;
                due |= s.is_active() && now >= s.expires_at_tick;
            }
            let enc_len = json_len(&reg, m.ctx)?;
            m.more(enc_len + 512)?;
            let enc = reg.encode_bytes();
            let out = if enc.as_slice() != prev {
                Some(fund_bytes(enc, max, m.ctx)?)
            } else {
                None
            };
            Ok((out, due))
        })?;
        if let Some((c_enc, cf)) = c_enc {
            let _ = self.append_mod(
                None,
                format!("tick-{now}-spatial-crisis-advance"),
                c_enc,
                max,
            )?;
            drop(cf);
        }
        if !has_due {
            return Ok(());
        }
        let (mut cand, cand_fee) = self.build_spatial_candidate(None, max)?;
        let due_out = self.contribute(|ctx| {
            let cur = cand
                .module_states
                .remove(M4_SPATIAL_BEACON_STATE_KEY)
                .unwrap_or_default();
            let mut m = Meter::new(cur.len() / 2 + 1, cur.len() + 8192, max, ctx)?;
            let mut reg = decode_json_metered::<SpatialBeaconRegistryV1, _>(&cur, m.ctx)?;
            for _ in reg.beacons_by_id.values() {
                m.ctx.charge_work(2, size_of::<EscrowBeaconSlot>() as u64)?;
            }
            let base_id = (1u64 << 60) | now.saturating_mul(256);
            let (expired, refunds) = cand
                .expire_due_site_beacons_in_registry_metered(&mut reg, base_id, now, |slot, _| {
                    m.pay(slot)?;
                    m.more(1024)
                })?
                .map_err(|_| invalid())?;
            if expired.is_empty() {
                return Ok(None);
            }
            let enc_len = json_len(&reg, m.ctx)?;
            m.more(enc_len + 512)?;
            let b_enc = reg.encode_bytes();
            Ok(Some(fund_batch(refunds, b_enc, max, m.ctx)?))
        })?;
        drop((cand, cand_fee));
        if let Some((refunds, b_enc, bf)) = due_out {
            for (ev, ef) in refunds {
                let _ = self.apply_and_append_domain(None, ev, max)?;
                drop(ef);
            }
            if self.latest_mod_bytes()? != Some(b_enc.as_slice()) {
                let _ =
                    self.append_mod(None, format!("tick-{now}-site-beacon-expiry"), b_enc, max)?;
            }
            drop(bf);
        }
        Ok(())
    }
}
#[path = "paged_tick_spatial_physics.rs"]
mod spatial_physics;
pub(super) use spatial_physics::*;
