//! Metered streaming spatial registry projection for paid-tick admission and sweeps (`#9840`).
use super::{Result, invalid, pay_lookup};
use crate::world::paged_actions::PagedActionError;
use crate::{MaterialLedgerId, WorldTime};
use oasis7_agent_api::spatial_beacon::{
    CrisisInstanceV2, CrisisRuleModifier, FragmentMaterialKind, M4_SPATIAL_BEACON_STATE_KEY,
    SpatialCrisisAnchor, ore_yield_bps_for_fragment_material,
};
use oasis7_agent_api::world_geometry::{
    CHUNK_SIZE_X_CM, CHUNK_SIZE_Y_CM, CHUNK_SIZE_Z_CM, ChunkCoord,
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, requested_btree_bytes};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use serde::de::{DeserializeOwned, DeserializeSeed, IgnoredAny, MapAccess, Visitor};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    marker::PhantomData,
    mem::size_of,
};
pub(in super::super) fn is_mining_scalable(recipe_id: &str, kind: &str, nominal: i64) -> bool {
    nominal > 0
        && (crate::WorldState::is_site_mining_ore_kind(kind)
            || recipe_id.contains("miner.extract_"))
}
pub(super) fn decode_json_metered<T: DeserializeOwned, C: FnMut() -> bool>(
    raw: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<T> {
    struct R<'a, 'b, C>(
        &'a [u8],
        &'a mut ControlPageContext<'b, C>,
        Option<PagedActionError>,
    );
    impl<C: FnMut() -> bool> std::io::Read for R<'_, '_, C> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.0.len().min(buf.len()).min(256);
            if n == 0 {
                return Ok(0);
            }
            self.1
                .charge_work(1 + (n as u64).div_ceil(32), n as u64)
                .map_err(|e| {
                    self.2 = Some(PagedActionError::from(e));
                    std::io::Error::other("paid spatial work")
                })?;
            buf[..n].copy_from_slice(&self.0[..n]);
            self.0 = &self.0[n..];
            Ok(n)
        }
    }
    let mut r = R(raw, ctx, None);
    let parsed = serde_json::from_reader(&mut r);
    match r.2 {
        Some(err) => Err(err),
        None => parsed.map_err(|_| invalid()),
    }
}
#[derive(serde::Deserialize)]
pub(in super::super) struct BudgetedSiteEnv {
    pub material: FragmentMaterialKind,
    pub chunk_coord: ChunkCoord,
    pub location_id: String,
}
pub(in super::super) struct BudgetedSpatialPhysics {
    sites: BTreeMap<String, BudgetedSiteEnv>,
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
    fn fail(&mut self, e: PagedActionError) -> &'static str {
        if self.err.is_none() {
            self.err = Some(e);
        }
        "paid spatial decode budget"
    }
    fn charge_chunk(&mut self, n: usize, reserve: bool) -> std::result::Result<(), &'static str> {
        if self.err.is_some() {
            return Err("paid spatial decode budget");
        }
        self.ctx
            .charge_work(1 + (n as u64).div_ceil(32), n as u64)
            .map_err(|e| self.fail(PagedActionError::from(e)))?;
        if reserve {
            self.reserve_more(n.saturating_mul(2))?;
        }
        Ok(())
    }
    fn reserve_more(&mut self, bytes: usize) -> std::result::Result<(), &'static str> {
        if self.err.is_some() || self.fee.bytes().saturating_add(bytes) > self.limit {
            return Err(self.fail(invalid()));
        }
        self.ctx
            .charge_work(1 + (bytes / 128) as u64, bytes as u64)
            .map_err(|e| self.fail(PagedActionError::from(e)))?;
        let mut next = self
            .ctx
            .memory_budget()
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(|e| self.fail(PagedActionError::from(e)))?;
        self.fee.merge(&mut next).map_err(|_| self.fail(invalid()))
    }
}
struct MeteredReader<'m, 'a, 'b, C>(
    &'m [u8],
    &'m RefCell<StreamBudget<'a, 'b, C>>,
    &'m Cell<bool>,
);
impl<C: FnMut() -> bool> std::io::Read for MeteredReader<'_, '_, '_, C> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.0.len().min(buf.len()).min(256);
        if n > 0 {
            self.1
                .borrow_mut()
                .charge_chunk(n, self.2.get())
                .map_err(std::io::Error::other)?;
            buf[..n].copy_from_slice(&self.0[..n]);
            self.0 = &self.0[n..];
        }
        Ok(n)
    }
}
#[derive(serde::Deserialize)]
enum TopField {
    #[serde(rename = "site_environments")]
    Sites,
    #[serde(rename = "spatial_crises_v2")]
    Crises,
    #[serde(other)]
    Other,
}
struct MapSeed<'m, 'a, 'b, C, K, V, O, F>(
    &'m RefCell<StreamBudget<'a, 'b, C>>,
    usize,
    F,
    PhantomData<(K, V, O)>,
);
impl<'de, C, K, V, O, F> DeserializeSeed<'de> for MapSeed<'_, '_, '_, C, K, V, O, F>
where
    C: FnMut() -> bool,
    K: serde::Deserialize<'de>,
    V: serde::Deserialize<'de>,
    O: Default,
    F: FnMut(&mut O, Option<(K, V)>),
{
    type Value = O;
    fn deserialize<D: serde::Deserializer<'de>>(self, de: D) -> std::result::Result<O, D::Error> {
        de.deserialize_map(self)
    }
}
impl<'de, C, K, V, O, F> Visitor<'de> for MapSeed<'_, '_, '_, C, K, V, O, F>
where
    C: FnMut() -> bool,
    K: serde::Deserialize<'de>,
    V: serde::Deserialize<'de>,
    O: Default,
    F: FnMut(&mut O, Option<(K, V)>),
{
    type Value = O;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("spatial registry map")
    }
    fn visit_map<M: MapAccess<'de>>(mut self, mut map: M) -> std::result::Result<O, M::Error> {
        let mut out = O::default();
        loop {
            self.0
                .borrow_mut()
                .reserve_more(self.1)
                .map_err(serde::de::Error::custom)?;
            (self.2)(&mut out, None);
            let Some(k) = map.next_key::<K>()? else {
                break;
            };
            let v = map.next_value::<V>()?;
            (self.2)(&mut out, Some((k, v)));
        }
        Ok(out)
    }
}
impl BudgetedSpatialPhysics {
    pub(in super::super) fn decode_from_state<C: FnMut() -> bool>(
        state: &crate::WorldState,
        include_crises: bool,
        max: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<Self>> {
        if !state.has_spatial_beacon_registry() {
            return Ok(None);
        }
        pay_lookup(state.module_states.len(), M4_SPATIAL_BEACON_STATE_KEY, ctx)?;
        let Some(raw) = state
            .module_states
            .get(M4_SPATIAL_BEACON_STATE_KEY)
            .filter(|b| !b.is_empty())
        else {
            return Ok(None);
        };
        let (scratch, base) = (raw.len().min(4096) + 512, size_of::<Self>());
        if scratch.checked_add(base).is_none_or(|n| n > max) {
            return Err(invalid());
        }
        ctx.charge_work(4, (scratch + base) as u64)?;
        let scratch_fee = ctx
            .memory_budget()
            .reserve(scratch, MemoryClass::Ordinary)?;
        let fee = ctx.memory_budget().reserve(base, MemoryClass::Ordinary)?;
        let budget = RefCell::new(StreamBudget {
            fee,
            limit: max - scratch,
            ctx,
            err: None,
        });
        let retained = Cell::new(false);
        struct Scope<'a>(&'a Cell<bool>);
        impl Drop for Scope<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        struct Top<'m, 'a, 'b, C>(bool, &'m RefCell<StreamBudget<'a, 'b, C>>, &'m Cell<bool>);
        impl<'de, C: FnMut() -> bool> DeserializeSeed<'de> for Top<'_, '_, '_, C> {
            type Value = (BTreeMap<String, BudgetedSiteEnv>, Vec<CrisisInstanceV2>);
            fn deserialize<D: serde::Deserializer<'de>>(
                self,
                de: D,
            ) -> std::result::Result<Self::Value, D::Error> {
                de.deserialize_map(self)
            }
        }
        impl<'de, C: FnMut() -> bool> Visitor<'de> for Top<'_, '_, '_, C> {
            type Value = (BTreeMap<String, BudgetedSiteEnv>, Vec<CrisisInstanceV2>);
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("SpatialBeaconRegistryV1")
            }
            fn visit_map<M: MapAccess<'de>>(
                self,
                mut map: M,
            ) -> std::result::Result<Self::Value, M::Error> {
                let (mut sites, mut crises) = (BTreeMap::new(), Vec::new());
                let node = requested_btree_bytes::<String, BudgetedSiteEnv>(1)
                    .unwrap_or(256)
                    .saturating_add(size_of::<BudgetedSiteEnv>());
                while let Some(field) = map.next_key::<TopField>()? {
                    match field {
                        TopField::Sites => {
                            self.1
                                .borrow_mut()
                                .reserve_more(512)
                                .map_err(serde::de::Error::custom)?;
                            self.2.set(true);
                            let _g = Scope(self.2);
                            sites = map.next_value_seed(MapSeed(
                                self.1,
                                node,
                                |m: &mut BTreeMap<String, BudgetedSiteEnv>, kv| {
                                    if let Some((k, v)) = kv {
                                        m.insert(k, v);
                                    }
                                },
                                PhantomData,
                            ))?;
                        }
                        TopField::Crises if self.0 => {
                            self.1
                                .borrow_mut()
                                .reserve_more(512)
                                .map_err(serde::de::Error::custom)?;
                            self.2.set(true);
                            let _g = Scope(self.2);
                            crises = map.next_value_seed(MapSeed(
                                self.1,
                                2 * size_of::<CrisisInstanceV2>(),
                                |out: &mut Vec<CrisisInstanceV2>, kv: Option<(IgnoredAny, CrisisInstanceV2)>| {
                                    match kv {
                                        None => out.reserve(1),
                                        Some((_, v)) => out.push(v),
                                    }
                                },
                                PhantomData,
                            ))?;
                        }
                        TopField::Crises | TopField::Other => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok((sites, crises))
            }
        }
        let mut reader = MeteredReader(raw, &budget, &retained);
        let mut de = serde_json::Deserializer::from_reader(&mut reader);
        let parsed = Top(include_crises, &budget, &retained).deserialize(&mut de);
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
    pub(in super::super) fn scale_mining<C: FnMut() -> bool>(
        &self,
        site_id: &str,
        recipe_id: &str,
        kind: &str,
        nominal: i64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<i64> {
        if !is_mining_scalable(recipe_id, kind, nominal) {
            return Ok(nominal);
        }
        pay_lookup(self.sites.len(), site_id, ctx)?;
        let Some(env) = self.sites.get(site_id) else {
            return Ok(nominal);
        };
        let ore = !recipe_id.contains("miner.extract_")
            || crate::WorldState::is_site_mining_ore_kind(kind);
        let y =
            ore_yield_bps_for_fragment_material(env.material, if ore { kind } else { recipe_id });
        Ok(((nominal as i128).saturating_mul(y as i128) / 10_000) as i64)
    }
    pub(in super::super) fn site_wear_bps<C: FnMut() -> bool>(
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
    pub(in super::super) fn attenuate_power<C: FnMut() -> bool>(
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
        let mut att = 0u32;
        for c in &self.crises {
            if matches!(c.anchor, SpatialCrisisAnchor::Chunk(ch) if ch == env.chunk_coord) {
                att = att.max(c.effective_modifier_at_tick(now).power_attenuation_bps);
            }
        }
        let keep = 10_000u32.saturating_sub(att.min(10_000));
        Ok(((gross as i128).saturating_mul(keep as i128) / 10_000).clamp(0, gross as i128) as i64)
    }
}
pub(in super::super) type SpatialTransitView<'r, 'w> = (
    &'r super::super::factories::FactoryRows<'w>,
    &'r super::super::agents::AgentRows<'w>,
    Option<(&'r super::super::organization::OrganizationRows<'w>, usize)>,
);
pub(in super::super) fn paid_spatial_transit_loss_bps<C: FnMut() -> bool>(
    (factories, actors, organization): SpatialTransitView<'_, '_>,
    base_bps: i64,
    (from, to): (&MaterialLedgerId, &MaterialLedgerId),
    path: &crate::world::logistics::route_source::BorrowedPathPlan<'_>,
    now: WorldTime,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<i64> {
    let (base, state) = (base_bps.max(0), &factories.base.state);
    let Some(phys) = BudgetedSpatialPhysics::decode_from_state(state, true, 1 << 20, ctx)? else {
        return Ok(base);
    };
    if phys.crises.is_empty() {
        return Ok(base);
    }
    let debits = match organization {
        Some((org, max))
            if matches!(from, MaterialLedgerId::Agent(_))
                || matches!(to, MaterialLedgerId::Agent(_)) =>
        {
            Some(org.project_debits(&factories.recipes, max, ctx)?)
        }
        _ => None,
    };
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
                if let Some(d) = &debits {
                    pay_lookup(d.recovery.locations.len(), a, ctx)?;
                }
                pay_lookup(state.agent_location_authorities.len(), a, ctx)?;
                let au = debits
                    .as_ref()
                    .and_then(|d| d.recovery.locations.get(a.as_str()).copied())
                    .or_else(|| state.agent_location_authorities.get(a))
                    .filter(|x| x.active && x.effective_at <= now);
                let by_loc = au.and_then(|au| {
                    phys.sites
                        .values()
                        .find(|b| b.location_id == au.location_id)
                        .map(|b| b.chunk_coord)
                });
                ctx.charge_work(1 + phys.sites.len() as u64, a.len() as u64)?;
                match by_loc {
                    Some(ch) => Some(ch),
                    None => actors.read(a, ctx)?.map(|r| {
                        let p = r.position();
                        let (x, y, z) = (
                            p.x_cm.div_euclid(CHUNK_SIZE_X_CM) as i32,
                            p.y_cm.div_euclid(CHUNK_SIZE_Y_CM) as i32,
                            p.z_cm.div_euclid(CHUNK_SIZE_Z_CM) as i32,
                        );
                        ChunkCoord { x, y, z }
                    }),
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
    Ok(
        ((((base as i128).saturating_mul(mult as i128) + 9_999) / 10_000) + sur as i128)
            .clamp(0, 10_000) as i64,
    )
}
