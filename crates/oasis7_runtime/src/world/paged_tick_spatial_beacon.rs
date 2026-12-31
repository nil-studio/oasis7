//! Paid-Tick FIFO, gameplay tail, and governed conflict war settlement for `#9840`.
use super::{
    FrontData, PublishedActionResult, TickFrame, TrustedCommandStage,
    agents::{AgentRows, pay_lookup},
    rule_settlement::{RuleActionOrigin, SettledRuleAction},
};
use crate::world::capability_authorization_command_stage::module_charge::NativeActorStock;
use crate::world::paged_actions::PagedActionError;
use crate::world::spatial_beacon_conflict_runtime::{
    CONFLICT_WINDOW_PROGRESS_STATE_KEY, ConflictWindowProgressEntryV1,
    build_governed_war_concluded_event, world_error_to_reject_reason,
};
use crate::world::war_settlement;
use crate::{
    AgentCell, CausedBy, DomainEvent, MaterialLedgerId, RejectReason, WorldEvent, WorldEventBody,
    WorldTime, agent_state::AgentState,
};
use oasis7_agent_api::conflict_logistics::{
    CONFLICT_LOGISTICS_STATE_KEY, ConflictLogisticsRegistryV1,
    MAX_CONFLICT_PARTICIPANTS_PER_INSTANCE,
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
    control_page_cbor::{ControlPageContext, OwnedTickDomainEvent},
    util::{JsonHashWorkErrorV1, measure_json_with_work_v1},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    mem::size_of,
};
type Result<T> = std::result::Result<T, PagedActionError>;
type Ctx<'a, C> = ControlPageContext<'a, C>;
fn invalid() -> PagedActionError {
    PagedActionError::Invalid("paid Tick spatial beacon / governed conflict")
}
macro_rules! paid_io {
    ($ctrl:expr, |$ctx:ident| $body:expr) => {
        $ctrl.with_io(|tx, _, _, ctx| tx.contribute(|_| ctx.contribute(|$ctx| $body)))
    };
}
struct Meter<'a, 'b, C>(MemoryReservation, usize, &'a mut Ctx<'b, C>);
fn json_len<T: serde::Serialize, C: FnMut() -> bool>(
    row: &T,
    ctx: &mut Ctx<'_, C>,
) -> Result<usize> {
    measure_json_with_work_v1(row, &mut |v, b| ctx.charge_work(v, b)).map_err(|e| match e {
        JsonHashWorkErrorV1::Work(w) => PagedActionError::from(w),
        _ => invalid(),
    })
}
impl<'a, 'b, C: FnMut() -> bool> Meter<'a, 'b, C> {
    fn new(len: usize, ex: usize, max: usize, ctx: &'a mut Ctx<'b, C>) -> Result<Self> {
        let b = len
            .checked_mul(16)
            .and_then(|n| n.checked_add(ex))
            .ok_or_else(invalid)?;
        if b > max {
            return Err(invalid());
        }
        ctx.charge_work(12, b as u64)?;
        let fee = ctx.memory_budget().reserve(b, MemoryClass::Ordinary)?;
        Ok(Self(fee, max, ctx))
    }
    fn rem(&self) -> usize {
        self.1.saturating_sub(self.0.bytes())
    }
    fn more(&mut self, b: usize) -> Result<()> {
        if b > self.rem() {
            return Err(invalid());
        }
        self.2.charge_work(1 + (b / 256) as u64, b as u64)?;
        let mut next = self.2.memory_budget().reserve(b, MemoryClass::Ordinary)?;
        self.0.merge(&mut next).map_err(|_| invalid())
    }
    fn pay<T: serde::Serialize>(&mut self, row: &T) -> Result<()> {
        let (n, ex) = (json_len(row, self.2)?, 1024 + 4 * size_of::<T>());
        let need = n
            .checked_mul(32)
            .and_then(|v| v.checked_add(ex))
            .ok_or_else(invalid)?;
        self.more(need)
    }
}
type SSet = BTreeSet<String>;
#[derive(Default)]
struct BeaconTargets(SSet, SSet, SSet, SSet, Vec<MaterialLedgerId>);
impl BeaconTargets {
    fn from_scope(
        now: WorldTime,
        reg: &SpatialBeaconRegistryV1,
        action: Option<(&str, &Cmd)>,
    ) -> Self {
        let mut t = Self::default();
        t.0.insert(ESCROW_BEACON_ELECTRICITY_CUSTODY_AGENT_ID.into());
        t.4.push(MaterialLedgerId::World);
        let Some((actor, cmd)) = action else {
            for s in reg.beacons_by_id.values() {
                if s.is_active() && now >= s.expires_at_tick {
                    t.add_slot(s);
                }
            }
            return t;
        };
        t.0.insert(actor.into());
        t.3.insert(actor.into());
        let (Cmd::PostSiteBeacon {
            site_id: sid,
            beacon_id: bid,
            ..
        }
        | Cmd::FulfillSiteBeacon {
            site_id: sid,
            beacon_id: bid,
            ..
        }
        | Cmd::CancelSiteBeacon {
            site_id: sid,
            beacon_id: bid,
            ..
        }) = cmd;
        match cmd {
            Cmd::PostSiteBeacon {
                maker_material_ledger: l,
                material_kind: k,
                ..
            } => {
                t.2.insert(k.clone());
                t.3.insert(escrow_beacon_oc_custody_account(sid, bid));
                t.push_ledger(l);
                t.push_ledger(&escrow_beacon_material_custody_ledger(sid, bid));
            }
            Cmd::FulfillSiteBeacon {
                taker_material_ledger: l,
                ..
            } => t.push_ledger(l),
            Cmd::CancelSiteBeacon { .. } => {}
        }
        t.1.insert(sid.clone());
        if let Some(s) = reg.beacons_by_id.get(bid) {
            t.add_slot(s);
        }
        t
    }
    fn push_ledger(&mut self, l: &MaterialLedgerId) {
        match l {
            MaterialLedgerId::Site(s) => _ = self.1.insert(s.clone()),
            MaterialLedgerId::Agent(a) => _ = self.0.insert(a.clone()),
            _ => {}
        }
        if !self.4.contains(l) {
            self.4.push(l.clone());
        }
    }
    fn add_slot(&mut self, s: &EscrowBeaconSlot) {
        self.0.insert(s.maker_owner_id.clone());
        self.1.insert(s.site_id.clone());
        self.3
            .extend([s.maker_owner_id.clone(), s.oc_custody_account_id()]);
        self.2.insert(s.material_kind.clone());
        self.push_ledger(&s.maker_material_ledger);
        self.push_ledger(&s.material_custody_ledger());
    }
}
fn stage_elec_transfer<'a, C: FnMut() -> bool>(
    (from_id, to_id, kind, amount): (&'a str, &'a str, ResourceKind, i64),
    (now, max): (WorldTime, usize),
    stage: &mut TrustedCommandStage<'_>,
    agents: &AgentRows<'_>,
    ctx: &mut Ctx<'_, C>,
) -> Result<Vec<super::agents::PreparedBuildActor>> {
    if kind != ResourceKind::Electricity {
        return Err(invalid());
    }
    let rd =
        |id: &str, s: &TrustedCommandStage<'_>, c: &mut Ctx<'_, C>| match s.supply_power(id, c)? {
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
    for (id, amount) in targets {
        let (kind, last_active) = (ResourceKind::Electricity, now);
        edits.push(agents.prepare_actor_stock(id, Some((kind, amount)), None, ctx)?);
        let stock = agents.resources(id, ctx)?.ok_or_else(invalid)?;
        let other_edit = agents
            .actor_stock_override(id, ResourceKind::Data, ctx)?
            .map(|v| (ResourceKind::Data, v));
        let row = NativeActorStock {
            id,
            stock,
            kind,
            amount,
            other_edit,
            last_active,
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
    ctx: &mut Ctx<'_, C>,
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
    ctx: &mut Ctx<'_, C>,
) -> Result<FundedEv> {
    let mut m = Meter::new(0, 1024, max, ctx)?;
    m.pay(&ev)?;
    Ok((ev, m.0))
}
fn fund_batch<C: FnMut() -> bool>(
    evs: Vec<DomainEvent>,
    st: Vec<u8>,
    max: usize,
    ctx: &mut Ctx<'_, C>,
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
    fn latest_key_bytes(&self, k: &str) -> Result<Option<&[u8]>> {
        if let Some(s) = self.commands.stage.as_ref() {
            let f = s.indexed_state_root_fields(self.control)?;
            if let Some(b) = f.module_states.get(k) {
                return Ok(Some(b.as_slice()));
            }
        }
        Ok(self.base.state.module_states.get(k).map(Vec::as_slice))
    }
    fn latest_mod_bytes(&self) -> Result<Option<&[u8]>> {
        self.latest_key_bytes(M4_SPATIAL_BEACON_STATE_KEY)
    }
    fn build_spatial_candidate(
        &self,
        action: Option<(&str, &Cmd)>,
        max: usize,
    ) -> Result<(crate::WorldState, MemoryReservation)> {
        let now = self.clock.time();
        let mod_bytes = self.latest_mod_bytes()?.unwrap_or_default();
        let st = match self.commands.stage.as_ref() {
            Some(s) => Some(s.indexed_state_root_fields(self.control)?.agent_resources),
            None => None,
        };
        let ex = 4 * size_of::<crate::WorldState>() + 16384;
        self.contribute(|ctx| {
            let (base, mut m) = (&self.base.state, Meter::new(mod_bytes.len(), ex, max, ctx)?);
            let reg: SpatialBeaconRegistryV1 = decode_json_metered(mod_bytes, m.2)?;
            m.2.charge_work((reg.beacons_by_id.len() + 1) as u64, mod_bytes.len() as u64)?;
            let mut t = BeaconTargets::from_scope(now, &reg, action);
            let debits = self
                .organization
                .project_debits(&self.factories.recipes, m.rem(), m.2)?;
            let mut cand = crate::WorldState {
                time: now,
                ..Default::default()
            };
            if let Some((actor, _)) = action
                && let Some((owner_key, claim)) =
                    self.organization.actor_active_pioneer_claim(actor, m.2)?
            {
                if let Some(fr) = self.factories.read(&claim.factory_id, m.2)? {
                    let f = fr.factory();
                    m.pay(f)?;
                    cand.factories.insert(claim.factory_id.clone(), f.clone());
                } else if self.factories.service_retired(&claim.factory_id, m.2)? {
                    m.more(claim.factory_id.len() + 128)?;
                    cand.retired_factory_ids.insert(claim.factory_id.clone());
                }
                m.pay(claim)?;
                m.more(owner_key.len() + 64)?;
                let mut wr = oasis7_world_state::world_rules::WorldRulesStateV1::default();
                wr.ordinary_starter
                    .claims
                    .insert(owner_key.to_owned(), claim.clone());
                cand.world_rules = Some(wr);
            }
            if !mod_bytes.is_empty() {
                cand.module_states
                    .insert(M4_SPATIAL_BEACON_STATE_KEY.into(), mod_bytes.to_vec());
            }
            for l in &t.4 {
                let MaterialLedgerId::Factory(fid) = l else {
                    continue;
                };
                pay_lookup(base.retired_factory_ids.len(), fid, m.2)?;
                if base.retired_factory_ids.contains(fid) {
                    m.more(fid.len() + 128)?;
                    cand.retired_factory_ids.insert(fid.clone());
                }
                if let Some(fr) = self.factories.read(fid, m.2)? {
                    let f = fr.factory();
                    m.pay(f)?;
                    t.1.insert(f.site_id.clone());
                    cand.factories.insert(fid.clone(), f.clone());
                }
            }
            let mut locs = BTreeSet::new();
            for sid in &t.1 {
                pay_lookup(debits.recovery.sites.len(), sid, m.2)?;
                pay_lookup(base.factory_site_authorities.len(), sid, m.2)?;
                let site_au = debits.recovery.sites.get(sid.as_str()).copied();
                if let Some(a) = site_au.or_else(|| base.factory_site_authorities.get(sid)) {
                    m.pay(a)?;
                    locs.insert(a.location_id.clone());
                    cand.factory_site_authorities.insert(sid.clone(), a.clone());
                }
            }
            for aid in &t.0 {
                pay_lookup(debits.recovery.locations.len(), aid, m.2)?;
                pay_lookup(base.agent_location_authorities.len(), aid, m.2)?;
                let loc_au = debits.recovery.locations.get(aid.as_str()).copied();
                if let Some(a) = loc_au.or_else(|| base.agent_location_authorities.get(aid)) {
                    m.pay(a)?;
                    locs.insert(a.location_id.clone());
                    cand.agent_location_authorities
                        .insert(aid.clone(), a.clone());
                }
            }
            for lid in &locs {
                pay_lookup(base.location_anchors.len(), lid, m.2)?;
                if let Some(a) = base.location_anchors.get(lid) {
                    m.pay(a)?;
                    cand.location_anchors.insert(lid.clone(), a.clone());
                }
            }
            if cand.location_anchors.is_empty()
                && let Some((k, a)) = base.location_anchors.iter().next()
            {
                m.pay(a)?;
                m.more(k.len() + 64)?;
                cand.location_anchors.insert(k.clone(), a.clone());
            }
            for mk in &t.2 {
                pay_lookup(base.material_profiles.len(), mk, m.2)?;
                if let Some(p) = self.transit.material_profile(mk) {
                    m.pay(p)?;
                    cand.material_profiles.insert(mk.clone(), p.clone());
                }
                for l in &t.4 {
                    let v = self.materials.raw_balance(l, mk, m.2)?;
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
            for id in &t.0 {
                if self.agents.read(id, m.2)?.is_none() {
                    continue;
                }
                m.more(id.len() * 4 + 4 * size_of::<AgentCell>())?;
                let mut cell = AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), now);
                let elec = if let Some(st) = st
                    && let Some(r) = st.get(id)
                {
                    pay_lookup(st.len(), id, m.2)?;
                    Some(r.resources.get(ResourceKind::Electricity))
                } else {
                    self.agents
                        .latest_actor_stock(id, ResourceKind::Electricity, m.2)?
                };
                if let Some(v) = elec {
                    let _ = cell.state.resources.set(ResourceKind::Electricity, v);
                }
                cand.agents.insert(id.clone(), cell);
            }
            let sup = self.starter_claims.supply(m.2)?;
            m.pay(sup)?;
            cand.main_token_supply = sup.clone();
            for acct in &t.3 {
                if let Some(bal) = self.starter_claims.account(acct, m.2)? {
                    m.pay(bal)?;
                    cand.main_token_balances.insert(acct.clone(), bal.clone());
                }
                if let Some(n) = self.starter_claims.transfer_nonce(acct, m.2)? {
                    m.more(acct.len() * 4 + 128)?;
                    cand.main_token_transfer_nonces.insert(acct.clone(), n);
                }
            }
            Ok((cand, m.0))
        })
    }
    fn append_spatial_body(
        &mut self,
        cause: Option<u64>,
        body: WorldEventBody,
        max: usize,
    ) -> Result<PublishedActionResult> {
        self.ensure_tick_journal_stage()?;
        let (stage, ctrl) = (
            self.commands.stage.as_mut().ok_or_else(invalid)?,
            self.control,
        );
        let (index, meta) = (stage.private_event_count(), stage.module_event_metadata());
        let src = WorldEvent {
            id: meta.id,
            time: meta.time,
            caused_by: cause.map(CausedBy::Action),
            body,
        };
        let owned = paid_io!(ctrl, |c| Result::Ok(c.clone_tick_event_graph(&src, max)?))?;
        Ok(PublishedActionResult {
            id: stage.append_indexed_spatial_beacon_event(ctrl, cause, owned)?,
            index,
        })
    }
    fn append_key_mod(
        &mut self,
        cause: Option<u64>,
        module_id: &str,
        trace_id: String,
        state: Vec<u8>,
        max: usize,
    ) -> Result<PublishedActionResult> {
        let upd = ModuleStateUpdate {
            module_id: module_id.into(),
            trace_id,
            state,
        };
        self.append_spatial_body(cause, WorldEventBody::ModuleStateUpdated(upd), max)
    }
    fn append_mod(
        &mut self,
        cause: Option<u64>,
        trace_id: String,
        state: Vec<u8>,
        max: usize,
    ) -> Result<PublishedActionResult> {
        self.append_key_mod(cause, M4_SPATIAL_BEACON_STATE_KEY, trace_id, state, max)
    }
    fn apply_recorded_direct_material_transfer(
        &mut self,
        ev: &DomainEvent,
        max: usize,
    ) -> Result<()> {
        use super::material_transit::{TransferView, prepare_direct};
        use oasis7_world_state::state::industry_transition::material_replay::DirectTransferReplay as Dir;
        let (now, ctrl, organization) = (
            self.clock.time(),
            self.control,
            Some((&self.organization, max)),
        );
        let stock = match self.commands.stage.as_ref() {
            Some(s) => Some(s.indexed_state_root_fields(ctrl)?.agent_resources),
            None => None,
        };
        let (logistics, materials, factories, actors) = (
            &self.transit,
            &self.materials,
            &self.factories,
            &self.agents,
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
                let (ag, mats) = (&mut self.agents, &mut self.materials);
                paid_io!(ctrl, |c| {
                    let n = mats.prepare_normalization(max, c)?;
                    ag.contribute_registration(agent_id, *pos, now, max, c)?;
                    ag.route_mailbox_data(&event, max, c).map(|()| n)
                })?
                .apply();
            }
            DomainEvent::ResourceTransferred {
                from_agent_id: f,
                to_agent_id: t,
                kind: k,
                amount: a,
            } => {
                let mut stage = self.commands.stage.take().ok_or_else(invalid)?;
                let (ag, mats) = (&mut self.agents, &mut self.materials);
                let res = paid_io!(ctrl, |c| {
                    let ed = stage_elec_transfer((f, t, *k, *a), (now, max), &mut stage, ag, c)?;
                    let n = mats.prepare_normalization(max, c)?;
                    ag.route_mailbox_data(&event, max, c).map(|()| (n, ed))
                });
                self.commands.stage = Some(stage);
                let (n, edits) = res?;
                n.apply();
                edits.into_iter().for_each(|e| e.apply(ag));
            }
            DomainEvent::MainTokenTransferred { .. } => {
                let policy_epoch = self.claim_due_epoch();
                let (tok, ag) = (&mut self.starter_claims, &mut self.agents);
                let mats = &mut self.materials;
                paid_io!(ctrl, |c| {
                    tok.apply_recorded_main_token_transfer(&event, now, policy_epoch, max, c)?;
                    let n = mats.prepare_normalization(max, c)?;
                    ag.route_mailbox_data(&event, max, c).map(|()| n)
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
        let rej = |reason| DomainEvent::ActionRejected {
            action_id: aid,
            reason,
        };
        let step1 = self.contribute(|ctx| {
            if self.agents.read(agent_id, ctx)?.is_none() {
                let m = Meter::new(agent_id.len(), 512, max, ctx)?;
                let r = RejectReason::AgentNotFound {
                    agent_id: agent_id.clone(),
                };
                return Ok(Err((rej(r), m.0)));
            }
            let ex = 4 * size_of::<Cmd>() + 2048;
            let mut m = Meter::new(json_len(payload, ctx)?, ex, max, ctx)?;
            match <Cmd as serde::Deserialize>::deserialize(payload) {
                Ok(c) => Ok(Ok((c, m.0))),
                Err(e) => {
                    let msg = format!("invalid SiteBeaconCommandV1 payload: {e}");
                    m.more(msg.len() + 256)?;
                    let r = RejectReason::RuleDenied { notes: vec![msg] };
                    Ok(Err((rej(r), m.0)))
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
                    let ev = rej(world_error_to_reject_reason(e));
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
                let tr = format!("action-{aid}-site-escrow-beacon");
                let reg_res = self.append_mod(Some(aid), tr, state, max)?;
                drop(sf);
                Ok(Some((reg_res, settled.into_origin())))
            }
            Err(rej) => self.emit_rej(aid, rej, settled, max),
        }
    }
    pub(super) fn publish_spatial_beacon_tail(&mut self, max: usize) -> Result<()> {
        let Some(prev) = self.latest_mod_bytes()? else {
            return Ok(());
        };
        let now = self.clock.time();
        let (c_enc, has_due) = self.contribute(|ctx| {
            let mut m = Meter::new(prev.len() / 2 + 1, prev.len() + 8192, max, ctx)?;
            let mut reg = decode_json_metered::<SpatialBeaconRegistryV1, _>(prev, m.2)?;
            for c in reg.spatial_crises_v2.values_mut() {
                m.2.charge_work(2, 128)?;
                c.status = c.phase_at_tick(now);
            }
            let mut due = false;
            for s in reg.beacons_by_id.values() {
                m.2.charge_work(2, size_of::<EscrowBeaconSlot>() as u64)?;
                due |= s.is_active() && now >= s.expires_at_tick;
            }
            let enc_len = json_len(&reg, m.2)?;
            m.more(enc_len + 512)?;
            let enc = reg.encode_bytes();
            let diff = enc.as_slice() != prev;
            Ok((diff.then(|| fund_bytes(enc, max, m.2)).transpose()?, due))
        })?;
        if let Some((c_enc, cf)) = c_enc {
            let tr = format!("tick-{now}-spatial-crisis-advance");
            let _ = self.append_mod(None, tr, c_enc, max)?;
            drop(cf);
        }
        if !has_due {
            return Ok(());
        }
        let (mut cand, cand_fee) = self.build_spatial_candidate(None, max)?;
        let due_out = self.contribute(|ctx| {
            let k = M4_SPATIAL_BEACON_STATE_KEY;
            let cur = cand.module_states.remove(k).unwrap_or_default();
            let mut m = Meter::new(cur.len() / 2 + 1, cur.len() + 8192, max, ctx)?;
            let mut reg = decode_json_metered::<SpatialBeaconRegistryV1, _>(&cur, m.2)?;
            for _ in reg.beacons_by_id.values() {
                m.2.charge_work(2, size_of::<EscrowBeaconSlot>() as u64)?;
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
            let enc_len = json_len(&reg, m.2)?;
            m.more(enc_len + 512)?;
            let b_enc = reg.encode_bytes();
            Ok(Some(fund_batch(refunds, b_enc, max, m.2)?))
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
    pub(super) fn try_publish_next_due_governed_conflict_war(
        &mut self,
        max: usize,
    ) -> Result<bool> {
        let Some(cb) = self
            .latest_key_bytes(CONFLICT_LOGISTICS_STATE_KEY)?
            .filter(|b| !b.is_empty())
        else {
            return Ok(false);
        };
        let (pb, now) = (
            self.latest_key_bytes(CONFLICT_WINDOW_PROGRESS_STATE_KEY)?,
            self.clock.time(),
        );
        let fields = self
            .commands
            .stage
            .as_ref()
            .map(|s| s.indexed_state_root_fields(self.control))
            .transpose()?;
        let stocks = fields.as_ref().map(|f| f.agent_resources);
        type GovOut = (
            String,
            Option<(Vec<u8>, MemoryReservation)>,
            OwnedTickDomainEvent,
        );
        let settled: Option<GovOut> = self.contribute(|ctx| {
            let total_in = cb.len().saturating_add(pb.map_or(0, <[u8]>::len));
            let mut m = Meter::new(total_in / 2 + 1, total_in.saturating_add(16384), max, ctx)?;
            let mut reg = match decode_json_metered::<ConflictLogisticsRegistryV1, _>(cb, m.2) {
                Ok(r) => r,
                Err(PagedActionError::Invalid(_)) => return Ok(None),
                Err(e) => return Err(e),
            };
            if !reg.active_profile.is_checkpoint_logistics_v1() {
                return Ok(None);
            }
            let mut first: Option<(&str, &crate::WarState)> = None;
            self.war_declarations
                .visit(&self.base.state, m.2, |key, war, c| {
                    c.charge_work(2, 0)?;
                    if war_settlement::due(war, now) && !self.wars.is_settled(key, c)? {
                        if let Some((pk, pw)) = first {
                            let cmp_b = war
                                .war_id
                                .len()
                                .min(pw.war_id.len())
                                .saturating_add(key.len().min(pk.len()));
                            c.charge_work(2, cmp_b as u64)?;
                            if (war.war_id.as_str(), key) >= (pw.war_id.as_str(), pk) {
                                return Ok(false);
                            }
                        }
                        first = Some((key, war));
                    }
                    Ok(false)
                })?;
            let Some((_, war)) = first else {
                return Ok(None);
            };
            pay_lookup(reg.instances.len(), &war.war_id, m.2)?;
            let auto_parts = if reg.instances.contains_key(&war.war_id) {
                None
            } else {
                let mut parts = BTreeSet::new();
                for aid in [&war.aggressor_alliance_id, &war.defender_alliance_id] {
                    if let Some(r) = self.alliances.get(aid, m.2)? {
                        for mid in &r.members {
                            m.2.charge_work(1, mid.len() as u64)?;
                            if !parts.contains(mid) {
                                if parts.len() >= MAX_CONFLICT_PARTICIPANTS_PER_INSTANCE {
                                    return Ok(None);
                                }
                                m.more(mid.len() + 64)?;
                                parts.insert(mid.clone());
                            }
                        }
                    }
                }
                if parts.is_empty() {
                    return Ok(None);
                }
                Some(parts)
            };
            m.pay(war)?;
            let (last_tick, pending_tick) = match pb {
                Some(raw) if !raw.is_empty() => {
                    match decode_json_metered::<BTreeMap<String, ConflictWindowProgressEntryV1>, _>(
                        raw, m.2,
                    ) {
                        Ok(map) => match map.get(&war.war_id).copied() {
                            Some(e) => (Some(e.next_open_tick), e.pending_delivery_tick),
                            None => (None, None),
                        },
                        Err(PagedActionError::Invalid(_)) => {
                            match decode_json_metered::<BTreeMap<String, WorldTime>, _>(raw, m.2) {
                                Ok(legacy) => (legacy.get(&war.war_id).copied(), None),
                                Err(PagedActionError::Invalid(_)) => (None, None),
                                Err(e) => return Err(e),
                            }
                        }
                        Err(e) => return Err(e),
                    }
                }
                _ => (None, None),
            };
            let auto_fb = auto_parts.map(|direct_participants| {
                oasis7_world_state::AutoGovernedWarFallbackV1 {
                    world_branch_id: "main",
                    aggressor_alliance_id: &war.aggressor_alliance_id,
                    defender_alliance_id: &war.defender_alliance_id,
                    objective: &war.objective,
                    declared_intensity: war.intensity,
                    direct_participants,
                }
            });
            let (res, inst) = oasis7_world_state::settle_due_war_in_conflict_registry(
                &mut reg,
                last_tick,
                pending_tick,
                &war.war_id,
                war.declared_at,
                now,
                auto_fb,
            )
            .map_err(|_| invalid())?
            .ok_or_else(invalid)?;
            let enc_len = json_len(&reg, m.2)?;
            m.more(enc_len + 512)?;
            let enc = reg.encode_bytes();
            let funded_enc = (enc.as_slice() != cb)
                .then(|| fund_bytes(enc, max, m.2))
                .transpose()?;
            let cell = std::cell::RefCell::new(&mut *m.2);
            let dom = build_governed_war_concluded_event::<PagedActionError>(
                war,
                res,
                &inst,
                |aid| {
                    let mut c = cell.borrow_mut();
                    let Some(r) = self.alliances.get(aid, *c)? else {
                        return Ok(Vec::new());
                    };
                    let mut out = Vec::new();
                    for mid in &r.members {
                        c.charge_work(1, mid.len() as u64)?;
                        if inst.enrolled_participants.contains(mid) {
                            out.push(mid.clone());
                        }
                    }
                    Ok(out)
                },
                |id| {
                    let mut c = cell.borrow_mut();
                    if let Some(st) = stocks {
                        pay_lookup(st.len(), id, *c)?;
                        if let Some(r) = st.get(id) {
                            return Ok((
                                r.resources.get(ResourceKind::Electricity),
                                r.resources.get(ResourceKind::Data),
                            ));
                        }
                    }
                    let el = self
                        .agents
                        .latest_actor_stock(id, ResourceKind::Electricity, *c)?
                        .unwrap_or(0);
                    let da = self
                        .agents
                        .latest_actor_stock(id, ResourceKind::Data, *c)?
                        .unwrap_or(0);
                    Ok((el, da))
                },
            )?;
            let owned = cell.into_inner().clone_tick_domain_event_graph(&dom, max)?;
            Ok(Some((war.war_id.clone(), funded_enc, owned)))
        })?;
        let Some((wid, funded_enc, war_ev)) = settled else {
            return Ok(false);
        };
        if let Some((enc, ef)) = funded_enc {
            let tr = format!("conclude-governed-conflict-{wid}-{now}");
            let _ = self.append_key_mod(None, CONFLICT_LOGISTICS_STATE_KEY, tr, enc, max)?;
            drop(ef);
        }
        self.publish_war_conclusion(war_ev, max)?;
        Ok(true)
    }
}
#[path = "paged_tick_spatial_physics.rs"]
mod spatial_physics;
pub(super) use spatial_physics::*;
