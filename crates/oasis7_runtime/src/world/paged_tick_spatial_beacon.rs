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
    CrisisInstanceV2, CrisisRuleModifier, ESCROW_BEACON_ELECTRICITY_CUSTODY_AGENT_ID,
    EscrowBeaconSlot, FragmentMaterialKind, M4_SPATIAL_BEACON_STATE_KEY,
    SiteBeaconCommandV1 as Cmd, SpatialBeaconRegistryV1, SpatialCrisisAnchor,
    decode_site_beacon_body_action, escrow_beacon_material_custody_ledger,
    escrow_beacon_oc_custody_account, ore_yield_bps_for_fragment_material,
};
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use oasis7_agent_api::world_geometry::{
    CHUNK_SIZE_X_CM, CHUNK_SIZE_Y_CM, CHUNK_SIZE_Z_CM, ChunkCoord,
};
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
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        Ok(Self { fee, max, ctx })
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
        let n = measure_json_with_work_v1(row, &mut |v, b| self.ctx.charge_work(v, b)).map_err(
            |e| match e {
                JsonHashWorkErrorV1::Work(e) => PagedActionError::from(e),
                _ => invalid(),
            },
        )?;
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
                beacon_id,
                site_id,
                maker_material_ledger,
                material_kind,
                ..
            } => {
                t.kinds.insert(material_kind.clone());
                t.oc_accts
                    .insert(escrow_beacon_oc_custody_account(site_id, beacon_id));
                t.push_ledger(maker_material_ledger);
                t.push_ledger(&escrow_beacon_material_custody_ledger(site_id, beacon_id));
                (site_id, beacon_id)
            }
            Cmd::FulfillSiteBeacon {
                site_id,
                beacon_id,
                taker_material_ledger,
                ..
            } => {
                t.push_ledger(taker_material_ledger);
                (site_id, beacon_id)
            }
            Cmd::CancelSiteBeacon {
                site_id, beacon_id, ..
            } => (site_id, beacon_id),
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
        stage.apply_supply_power(
            NativeActorStock {
                id,
                stock,
                kind: ResourceKind::Electricity,
                amount: after,
                other_edit,
                last_active: now,
            },
            max,
            ctx,
        )?;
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
        action: Option<(&str, &Cmd)>,
        max: usize,
    ) -> Result<(crate::WorldState, MemoryReservation)> {
        let now = self.clock.time();
        let mod_bytes = self
            .latest_mod_bytes(M4_SPATIAL_BEACON_STATE_KEY)?
            .unwrap_or_default();
        let stocks = self
            .commands
            .stage
            .as_ref()
            .map(|s| s.indexed_state_root_fields(self.control))
            .transpose()?
            .map(|f| f.agent_resources);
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
                decode_json_metered::<SpatialBeaconRegistryV1, _>(&mod_bytes, m.ctx)?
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
                    .insert(M4_SPATIAL_BEACON_STATE_KEY.into(), mod_bytes);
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
                if let Some(a) = debits
                    .recovery
                    .sites
                    .get(sid.as_str())
                    .copied()
                    .or_else(|| base.factory_site_authorities.get(sid))
                {
                    m.pay(a)?;
                    locs.insert(a.location_id.clone());
                    cand.factory_site_authorities.insert(sid.clone(), a.clone());
                }
            }
            for aid in &t.agents {
                pay_lookup(debits.recovery.locations.len(), aid, m.ctx)?;
                pay_lookup(base.agent_location_authorities.len(), aid, m.ctx)?;
                if let Some(a) = debits
                    .recovery
                    .locations
                    .get(aid.as_str())
                    .copied()
                    .or_else(|| base.agent_location_authorities.get(aid))
                {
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
        let (index, meta) = (stage.private_event_count(), stage.module_event_metadata());
        let src = WorldEvent {
            id: meta.id,
            time: meta.time,
            caused_by: cause.map(CausedBy::Action),
            body,
        };
        let ctrl = self.control;
        let owned = paid_io!(ctrl, |ctx| ctx
            .clone_tick_event_graph(&src, max)
            .map_err(PagedActionError::from))?;
        let id = stage.append_indexed_spatial_beacon_event(ctrl, cause, owned)?;
        Ok(PublishedActionResult { id, index })
    }

    fn append_mod(
        &mut self,
        cause: Option<u64>,
        (k, tid, state): (&str, String, Vec<u8>),
        max: usize,
    ) -> Result<PublishedActionResult> {
        let upd = ModuleStateUpdate {
            module_id: k.into(),
            trace_id: tid,
            state,
        };
        self.append_spatial_body(cause, WorldEventBody::ModuleStateUpdated(upd), max)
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
                let (tokens, agents, mats) = (
                    &mut self.starter_claims,
                    &mut self.agents,
                    &mut self.materials,
                );
                paid_io!(ctrl, |ctx| {
                    tokens.apply_recorded_main_token_transfer(&event, now, max, ctx)?;
                    let norm = mats.prepare_normalization(max, ctx)?;
                    agents.route_mailbox_data(&event, max, ctx)?;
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

    fn reject_site_beacon<'front>(
        &mut self,
        aid: u64,
        reason: RejectReason,
        settled: SettledRuleAction<'front>,
        max: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>> {
        let r = self.apply_and_append_domain(
            Some(aid),
            DomainEvent::ActionRejected {
                action_id: aid,
                reason,
            },
            max,
        )?;
        Ok(Some((r, settled.into_origin())))
    }

    pub(super) fn publish_site_beacon_action<'front>(
        &mut self,
        front: &'front FrontData,
        settled: SettledRuleAction<'front>,
        max: usize,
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
                max,
            );
        }
        let cmd: Cmd = match parsed {
            Ok(c) => c,
            Err(n) => {
                return self.reject_site_beacon(
                    aid,
                    RejectReason::RuleDenied { notes: vec![n] },
                    settled,
                    max,
                );
            }
        };
        let (mut cand, _fee) =
            self.build_spatial_candidate(Some((actor_id.as_str(), &cmd)), max)?;
        match cand.execute_site_beacon_command(aid, &actor_id, &cmd, self.clock.time()) {
            Ok((_, evs, state)) => {
                drop((cand, _fee));
                let mut first = None;
                for ev in evs {
                    let p = self.apply_and_append_domain(Some(aid), ev, max)?;
                    first.get_or_insert(p);
                }
                let reg_res = self.append_mod(
                    Some(aid),
                    (
                        M4_SPATIAL_BEACON_STATE_KEY,
                        format!("action-{aid}-site-escrow-beacon"),
                        state,
                    ),
                    max,
                )?;
                Ok(Some((first.unwrap_or(reg_res), settled.into_origin())))
            }
            Err(e) => {
                drop((cand, _fee));
                self.reject_site_beacon(aid, world_error_to_reject_reason(e), settled, max)
            }
        }
    }

    pub(super) fn publish_spatial_beacon_tail(&mut self, max: usize) -> Result<()> {
        let Some(prev) = self
            .latest_mod_bytes(M4_SPATIAL_BEACON_STATE_KEY)?
            .filter(|b| !b.is_empty())
        else {
            return Ok(());
        };
        let now = self.clock.time();
        let (c_enc, has_due) = self.contribute(|ctx| {
            let m = Meter::new(prev.len(), 8192, max, ctx)?;
            let mut reg = decode_json_metered::<SpatialBeaconRegistryV1, _>(&prev, m.ctx)?;
            m.ctx.charge_work(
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
            let _ = self.append_mod(
                None,
                (
                    M4_SPATIAL_BEACON_STATE_KEY,
                    format!("tick-{now}-spatial-crisis-advance"),
                    c_enc,
                ),
                max,
            )?;
        }
        if !has_due {
            return Ok(());
        }
        let (mut cand, _fee) = self.build_spatial_candidate(None, max)?;
        let (expired, refunds, b_enc) = cand
            .expire_due_site_beacons((1u64 << 60) | now.saturating_mul(256), now)
            .map_err(|_| invalid())?;
        drop((cand, _fee));
        if !expired.is_empty() {
            for ev in refunds {
                let _ = self.apply_and_append_domain(None, ev, max)?;
            }
            if self.latest_mod_bytes(M4_SPATIAL_BEACON_STATE_KEY)? != Some(b_enc.clone()) {
                let _ = self.append_mod(
                    None,
                    (
                        M4_SPATIAL_BEACON_STATE_KEY,
                        format!("tick-{now}-site-beacon-expiry"),
                        b_enc,
                    ),
                    max,
                )?;
            }
        }
        Ok(())
    }
}

pub(super) fn is_mining_scalable(recipe_id: &str, kind: &str, nominal: i64) -> bool {
    let ore = matches!(
        kind,
        "iron_ore"
            | "copper_ore"
            | "silicate_ore"
            | "carbon_fuel"
            | "water_ice_fuel"
            | "resin_precursor"
    );
    nominal > 0 && (ore || recipe_id.contains("miner.extract_"))
}

fn decode_json_metered<T: serde::de::DeserializeOwned, C: FnMut() -> bool>(
    raw: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<T> {
    struct ChunkReader<'a, 'b, C> {
        rest: &'a [u8],
        ctx: &'a mut ControlPageContext<'b, C>,
        err: Option<PagedActionError>,
    }
    impl<C: FnMut() -> bool> std::io::Read for ChunkReader<'_, '_, C> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.rest.is_empty() {
                return Ok(0);
            }
            let n = self.rest.len().min(buf.len()).min(256);
            if let Err(e) = self.ctx.charge_work(1 + (n as u64).div_ceil(32), n as u64) {
                self.err = Some(PagedActionError::from(e));
                return Err(std::io::Error::other("paid spatial json work"));
            }
            buf[..n].copy_from_slice(&self.rest[..n]);
            self.rest = &self.rest[n..];
            Ok(n)
        }
    }
    let mut reader = ChunkReader {
        rest: raw,
        ctx,
        err: None,
    };
    let parsed = serde_json::from_reader(&mut reader);
    if let Some(err) = reader.err {
        return Err(err);
    }
    parsed.map_err(|_| invalid())
}

#[derive(serde::Deserialize)]
pub(super) struct BudgetedSiteEnv {
    pub material: FragmentMaterialKind,
    pub chunk_coord: ChunkCoord,
    pub location_id: String,
}

pub(super) struct BudgetedSpatialPhysics {
    sites: std::collections::BTreeMap<String, BudgetedSiteEnv>,
    crises: Vec<CrisisInstanceV2>,
    _fee: MemoryReservation,
}

struct StreamBudget<'a, 'b, C> {
    fee: MemoryReservation,
    limit: usize,
    ctx: &'a mut ControlPageContext<'b, C>,
    err: Option<PagedActionError>,
}

impl<C: FnMut() -> bool> StreamBudget<'_, '_, C> {
    fn charge_chunk(&mut self, n: usize) -> std::result::Result<(), &'static str> {
        if self.err.is_some() {
            return Err("paid spatial decode budget");
        }
        if let Err(e) = self.ctx.charge_work(1 + (n as u64).div_ceil(32), n as u64) {
            self.err = Some(PagedActionError::from(e));
            return Err("paid spatial decode budget");
        }
        Ok(())
    }

    fn reserve_more(&mut self, bytes: usize) -> std::result::Result<(), &'static str> {
        if self.err.is_some() {
            return Err("paid spatial decode budget");
        }
        if self.fee.bytes().saturating_add(bytes) > self.limit {
            self.err = Some(invalid());
            return Err("paid spatial decode budget");
        }
        if let Err(e) = self.ctx.charge_work(1 + (bytes / 128) as u64, bytes as u64) {
            self.err = Some(PagedActionError::from(e));
            return Err("paid spatial decode budget");
        }
        let mut next = match self
            .ctx
            .memory_budget()
            .reserve(bytes, MemoryClass::Ordinary)
        {
            Ok(r) => r,
            Err(e) => {
                self.err = Some(PagedActionError::from(e));
                return Err("paid spatial decode budget");
            }
        };
        if self.fee.merge(&mut next).is_err() {
            self.err = Some(invalid());
            return Err("paid spatial decode budget");
        }
        Ok(())
    }
}

struct MeteredSliceReader<'m, 'a, 'b, C> {
    rest: &'m [u8],
    budget: &'m std::cell::RefCell<StreamBudget<'a, 'b, C>>,
}

impl<C: FnMut() -> bool> std::io::Read for MeteredSliceReader<'_, '_, '_, C> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.rest.is_empty() {
            return Ok(0);
        }
        let n = self.rest.len().min(buf.len()).min(256);
        self.budget
            .borrow_mut()
            .charge_chunk(n)
            .map_err(std::io::Error::other)?;
        buf[..n].copy_from_slice(&self.rest[..n]);
        self.rest = &self.rest[n..];
        Ok(n)
    }
}

impl BudgetedSpatialPhysics {
    pub(super) fn decode_from_state<C: FnMut() -> bool>(
        state: &crate::WorldState,
        include_crises: bool,
        max: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<Self>> {
        use serde::de::{DeserializeSeed, IgnoredAny, MapAccess, Visitor};
        if !state.has_spatial_beacon_registry() {
            return Ok(None);
        }
        pay_lookup(state.module_states.len(), M4_SPATIAL_BEACON_STATE_KEY, ctx)?;
        let Some(raw) = state.module_states.get(M4_SPATIAL_BEACON_STATE_KEY) else {
            return Ok(None);
        };
        if raw.is_empty() {
            return Ok(None);
        }
        let scratch = raw.len().min(4096).saturating_add(512);
        let base_bytes = size_of::<Self>();
        if scratch.checked_add(base_bytes).is_none_or(|n| n > max) {
            return Err(invalid());
        }
        ctx.charge_work(4, (scratch + base_bytes) as u64)?;
        let scratch_fee = ctx
            .memory_budget()
            .reserve(scratch, MemoryClass::Ordinary)?;
        let retained_fee = ctx
            .memory_budget()
            .reserve(base_bytes, MemoryClass::Ordinary)?;
        let budget = std::cell::RefCell::new(StreamBudget {
            fee: retained_fee,
            limit: max.saturating_sub(scratch),
            ctx,
            err: None,
        });

        struct SitesSeed<'m, 'a, 'b, C>(&'m std::cell::RefCell<StreamBudget<'a, 'b, C>>);
        impl<'de, C: FnMut() -> bool> DeserializeSeed<'de> for SitesSeed<'_, '_, '_, C> {
            type Value = std::collections::BTreeMap<String, BudgetedSiteEnv>;
            fn deserialize<D: serde::Deserializer<'de>>(
                self,
                deserializer: D,
            ) -> std::result::Result<Self::Value, D::Error> {
                struct V<'m, 'a, 'b, C>(&'m std::cell::RefCell<StreamBudget<'a, 'b, C>>);
                impl<'de, C: FnMut() -> bool> Visitor<'de> for V<'_, '_, '_, C> {
                    type Value = std::collections::BTreeMap<String, BudgetedSiteEnv>;
                    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        f.write_str("site_environments map")
                    }
                    fn visit_map<M: MapAccess<'de>>(
                        self,
                        mut map: M,
                    ) -> std::result::Result<Self::Value, M::Error> {
                        let mut out = std::collections::BTreeMap::new();
                        let node = oasis7_proto::memory_budget::requested_btree_bytes::<
                            String,
                            BudgetedSiteEnv,
                        >(1)
                        .unwrap_or(256);
                        while let Some(key) = map.next_key::<String>()? {
                            let val = map.next_value::<BudgetedSiteEnv>()?;
                            let bytes = node
                                .saturating_add(key.len())
                                .saturating_add(val.location_id.len());
                            self.0
                                .borrow_mut()
                                .reserve_more(bytes)
                                .map_err(serde::de::Error::custom)?;
                            out.insert(key, val);
                        }
                        Ok(out)
                    }
                }
                deserializer.deserialize_map(V(self.0))
            }
        }

        struct CrisesSeed<'m, 'a, 'b, C>(&'m std::cell::RefCell<StreamBudget<'a, 'b, C>>);
        impl<'de, C: FnMut() -> bool> DeserializeSeed<'de> for CrisesSeed<'_, '_, '_, C> {
            type Value = Vec<CrisisInstanceV2>;
            fn deserialize<D: serde::Deserializer<'de>>(
                self,
                deserializer: D,
            ) -> std::result::Result<Self::Value, D::Error> {
                struct V<'m, 'a, 'b, C>(&'m std::cell::RefCell<StreamBudget<'a, 'b, C>>);
                impl<'de, C: FnMut() -> bool> Visitor<'de> for V<'_, '_, '_, C> {
                    type Value = Vec<CrisisInstanceV2>;
                    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        f.write_str("spatial_crises_v2 map")
                    }
                    fn visit_map<M: MapAccess<'de>>(
                        self,
                        mut map: M,
                    ) -> std::result::Result<Self::Value, M::Error> {
                        let mut out = Vec::new();
                        while let Some(_id) = map.next_key::<IgnoredAny>()? {
                            let val = map.next_value::<CrisisInstanceV2>()?;
                            let anchor_len = match &val.anchor {
                                SpatialCrisisAnchor::Chunk(_) => 0,
                                SpatialCrisisAnchor::LogisticsEdge(e) => e.len(),
                            };
                            let resolved_len =
                                val.resolved_by_agent_id.as_ref().map_or(0, String::len);
                            let bytes = size_of::<CrisisInstanceV2>()
                                .saturating_add(val.crisis_id.len())
                                .saturating_add(val.kind.len())
                                .saturating_add(anchor_len)
                                .saturating_add(resolved_len);
                            self.0
                                .borrow_mut()
                                .reserve_more(bytes)
                                .map_err(serde::de::Error::custom)?;
                            out.push(val);
                        }
                        Ok(out)
                    }
                }
                deserializer.deserialize_map(V(self.0))
            }
        }

        struct TopSeed<'m, 'a, 'b, C> {
            include_crises: bool,
            budget: &'m std::cell::RefCell<StreamBudget<'a, 'b, C>>,
        }
        impl<'de, C: FnMut() -> bool> DeserializeSeed<'de> for TopSeed<'_, '_, '_, C> {
            type Value = (
                std::collections::BTreeMap<String, BudgetedSiteEnv>,
                Vec<CrisisInstanceV2>,
            );
            fn deserialize<D: serde::Deserializer<'de>>(
                self,
                deserializer: D,
            ) -> std::result::Result<Self::Value, D::Error> {
                struct V<'m, 'a, 'b, C> {
                    include_crises: bool,
                    budget: &'m std::cell::RefCell<StreamBudget<'a, 'b, C>>,
                }
                impl<'de, C: FnMut() -> bool> Visitor<'de> for V<'_, '_, '_, C> {
                    type Value = (
                        std::collections::BTreeMap<String, BudgetedSiteEnv>,
                        Vec<CrisisInstanceV2>,
                    );
                    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        f.write_str("SpatialBeaconRegistryV1 object")
                    }
                    fn visit_map<M: MapAccess<'de>>(
                        self,
                        mut map: M,
                    ) -> std::result::Result<Self::Value, M::Error> {
                        let mut sites = std::collections::BTreeMap::new();
                        let mut crises = Vec::new();
                        enum TopField {
                            Sites,
                            Crises,
                            Other,
                        }
                        impl<'de> serde::Deserialize<'de> for TopField {
                            fn deserialize<D: serde::Deserializer<'de>>(
                                de: D,
                            ) -> std::result::Result<Self, D::Error> {
                                struct FV;
                                impl Visitor<'_> for FV {
                                    type Value = TopField;
                                    fn expecting(
                                        &self,
                                        f: &mut std::fmt::Formatter<'_>,
                                    ) -> std::fmt::Result {
                                        f.write_str("field identifier")
                                    }
                                    fn visit_str<E: serde::de::Error>(
                                        self,
                                        v: &str,
                                    ) -> std::result::Result<Self::Value, E>
                                    {
                                        Ok(match v {
                                            "site_environments" => TopField::Sites,
                                            "spatial_crises_v2" => TopField::Crises,
                                            _ => TopField::Other,
                                        })
                                    }
                                    fn visit_bytes<E: serde::de::Error>(
                                        self,
                                        v: &[u8],
                                    ) -> std::result::Result<Self::Value, E>
                                    {
                                        Ok(match v {
                                            b"site_environments" => TopField::Sites,
                                            b"spatial_crises_v2" => TopField::Crises,
                                            _ => TopField::Other,
                                        })
                                    }
                                }
                                de.deserialize_identifier(FV)
                            }
                        }
                        while let Some(field) = map.next_key::<TopField>()? {
                            match field {
                                TopField::Sites => {
                                    sites = map.next_value_seed(SitesSeed(self.budget))?;
                                }
                                TopField::Crises if self.include_crises => {
                                    crises = map.next_value_seed(CrisesSeed(self.budget))?;
                                }
                                TopField::Crises | TopField::Other => {
                                    map.next_value::<IgnoredAny>()?;
                                }
                            }
                        }
                        Ok((sites, crises))
                    }
                }
                deserializer.deserialize_map(V {
                    include_crises: self.include_crises,
                    budget: self.budget,
                })
            }
        }

        let mut reader = MeteredSliceReader {
            rest: raw,
            budget: &budget,
        };
        let mut de = serde_json::Deserializer::from_reader(&mut reader);
        let parsed = (TopSeed {
            include_crises,
            budget: &budget,
        })
        .deserialize(&mut de);
        drop(scratch_fee);
        let inner = budget.into_inner();
        if let Some(err) = inner.err {
            return Err(err);
        }
        let (sites, crises) = parsed.map_err(|_| invalid())?;
        Ok(Some(Self {
            sites,
            crises,
            _fee: inner.fee,
        }))
    }

    pub(super) fn scale_mining<C: FnMut() -> bool>(
        &self,
        site_id: &str,
        recipe_id: &str,
        kind: &str,
        nominal: i64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<i64> {
        let ore = matches!(
            kind,
            "iron_ore"
                | "copper_ore"
                | "silicate_ore"
                | "carbon_fuel"
                | "water_ice_fuel"
                | "resin_precursor"
        );
        if nominal <= 0 || (!ore && !recipe_id.contains("miner.extract_")) {
            return Ok(nominal);
        }
        pay_lookup(self.sites.len(), site_id, ctx)?;
        let Some(env) = self.sites.get(site_id) else {
            return Ok(nominal);
        };
        let y =
            ore_yield_bps_for_fragment_material(env.material, if ore { kind } else { recipe_id });
        Ok(((nominal as i128).saturating_mul(y as i128) / 10_000) as i64)
    }

    pub(super) fn site_wear_bps<C: FnMut() -> bool>(
        &self,
        site_id: &str,
        now: WorldTime,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<u32> {
        pay_lookup(self.sites.len(), site_id, ctx)?;
        let Some(env) = self.sites.get(site_id) else {
            return Ok(10_000);
        };
        ctx.charge_work(
            1 + self.crises.len() as u64,
            (self.crises.len() * size_of::<CrisisInstanceV2>()) as u64,
        )?;
        let mut max_bps = 10_000u32;
        for c in &self.crises {
            if matches!(c.anchor, SpatialCrisisAnchor::Chunk(ch) if ch == env.chunk_coord) {
                max_bps = max_bps.max(
                    c.effective_modifier_at_tick(now)
                        .ambient_wear_multiplier_bps,
                );
            }
        }
        Ok(env
            .material
            .ambient_decay_multiplier_m()
            .saturating_mul(max_bps)
            .max(10_000))
    }

    pub(super) fn attenuate_power<C: FnMut() -> bool>(
        &self,
        site_id: &str,
        gross: i64,
        now: WorldTime,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<i64> {
        if gross <= 0 {
            return Ok(0);
        }
        pay_lookup(self.sites.len(), site_id, ctx)?;
        let Some(env) = self.sites.get(site_id) else {
            return Ok(gross);
        };
        ctx.charge_work(
            1 + self.crises.len() as u64,
            (self.crises.len() * size_of::<CrisisInstanceV2>()) as u64,
        )?;
        let mut max_att = 0u32;
        for c in &self.crises {
            if matches!(c.anchor, SpatialCrisisAnchor::Chunk(ch) if ch == env.chunk_coord) {
                max_att = max_att.max(c.effective_modifier_at_tick(now).power_attenuation_bps);
            }
        }
        if max_att == 0 {
            return Ok(gross);
        }
        let keep_bps = 10_000u32.saturating_sub(max_att.min(10_000));
        Ok(
            ((gross as i128).saturating_mul(keep_bps as i128) / 10_000).clamp(0, gross as i128)
                as i64,
        )
    }
}

pub(super) fn paid_spatial_transit_loss_bps<C: FnMut() -> bool>(
    factories: &super::factories::FactoryRows<'_>,
    base_bps: i64,
    from: &MaterialLedgerId,
    to: &MaterialLedgerId,
    path: &crate::world::logistics::route_source::BorrowedPathPlan<'_>,
    now: WorldTime,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<i64> {
    let base = base_bps.max(0);
    let state = &factories.base.state;
    let Some(phys) = BudgetedSpatialPhysics::decode_from_state(state, true, 1 << 20, ctx)? else {
        return Ok(base);
    };
    if phys.crises.is_empty() {
        return Ok(base);
    }
    let mut chunks = [None, None];
    for (slot, ledger) in chunks.iter_mut().zip([from, to]) {
        *slot = match ledger {
            MaterialLedgerId::Site(s) => {
                pay_lookup(phys.sites.len(), s, ctx)?;
                phys.sites.get(s).map(|b| b.chunk_coord)
            }
            MaterialLedgerId::Factory(f) => match factories.read(f, ctx)? {
                Some(fr) => {
                    let sid = &fr.factory().site_id;
                    pay_lookup(phys.sites.len(), sid, ctx)?;
                    phys.sites.get(sid).map(|b| b.chunk_coord)
                }
                None => None,
            },
            MaterialLedgerId::Agent(a) => {
                pay_lookup(state.agent_location_authorities.len(), a, ctx)?;
                let by_loc = state
                    .agent_location_authorities
                    .get(a)
                    .filter(|x| x.active && x.effective_at <= state.time)
                    .and_then(|au| {
                        phys.sites
                            .values()
                            .find(|b| b.location_id == au.location_id)
                            .map(|b| b.chunk_coord)
                    });
                ctx.charge_work(1 + phys.sites.len() as u64, a.len() as u64)?;
                match by_loc {
                    Some(ch) => Some(ch),
                    None => {
                        pay_lookup(state.agents.len(), a, ctx)?;
                        state.agents.get(a).map(|c| ChunkCoord {
                            x: c.state.pos.x_cm.div_euclid(CHUNK_SIZE_X_CM) as i32,
                            y: c.state.pos.y_cm.div_euclid(CHUNK_SIZE_Y_CM) as i32,
                            z: c.state.pos.z_cm.div_euclid(CHUNK_SIZE_Z_CM) as i32,
                        })
                    }
                }
            }
            MaterialLedgerId::World => None,
        };
    }
    ctx.charge_work(
        1 + phys.crises.len() as u64,
        (phys.crises.len() * size_of::<CrisisInstanceV2>()) as u64,
    )?;
    let (mut mult, mut sur) = (10_000u64, 0u64);
    for c in &phys.crises {
        let eff = c.effective_modifier_at_tick(now);
        let hit = eff != CrisisRuleModifier::identity()
            && match &c.anchor {
                SpatialCrisisAnchor::LogisticsEdge(e) => path.route_ids().any(|r| r == e),
                SpatialCrisisAnchor::Chunk(ch) => chunks.iter().flatten().any(|x| x == ch),
            };
        if hit {
            mult = mult.max(u64::from(eff.route_loss_multiplier_bps));
            sur = sur.saturating_add(u64::from(eff.route_loss_surcharge_bps_per_km));
        }
    }
    Ok(((((base as i128)
        .saturating_mul(mult as i128)
        .saturating_add(9_999))
        / 10_000)
        .saturating_add(sur as i128))
    .clamp(0, 10_000) as i64)
}
