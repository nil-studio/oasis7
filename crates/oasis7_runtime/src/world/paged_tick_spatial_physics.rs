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
use std::{cell::RefCell, collections::BTreeMap, mem::size_of};

pub(in super::super) fn is_mining_scalable(recipe_id: &str, kind: &str, nominal: i64) -> bool {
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

pub(super) fn decode_json_metered<T: DeserializeOwned, C: FnMut() -> bool>(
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
    let mut r = ChunkReader {
        rest: raw,
        ctx,
        err: None,
    };
    let parsed = serde_json::from_reader(&mut r);
    if let Some(err) = r.err {
        return Err(err);
    }
    parsed.map_err(|_| invalid())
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
    fn charge_chunk(&mut self, n: usize) -> std::result::Result<(), &'static str> {
        if self.err.is_some() {
            return Err("paid spatial decode budget");
        }
        self.ctx
            .charge_work(1 + (n as u64).div_ceil(32), n as u64)
            .map_err(|e| {
                self.err = Some(PagedActionError::from(e));
                "paid spatial decode budget"
            })
    }

    fn reserve_more(&mut self, bytes: usize) -> std::result::Result<(), &'static str> {
        if self.err.is_some() {
            return Err("paid spatial decode budget");
        }
        if self.fee.bytes().saturating_add(bytes) > self.limit {
            self.err = Some(invalid());
            return Err("paid spatial decode budget");
        }
        self.ctx
            .charge_work(1 + (bytes / 128) as u64, bytes as u64)
            .map_err(|e| {
                self.err = Some(PagedActionError::from(e));
                "paid spatial decode budget"
            })?;
        let mut next = self
            .ctx
            .memory_budget()
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(|e| {
                self.err = Some(PagedActionError::from(e));
                "paid spatial decode budget"
            })?;
        self.fee.merge(&mut next).map_err(|_| {
            self.err = Some(invalid());
            "paid spatial decode budget"
        })
    }
}

struct MeteredSliceReader<'m, 'a, 'b, C> {
    rest: &'m [u8],
    budget: &'m RefCell<StreamBudget<'a, 'b, C>>,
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

enum TopField {
    Sites,
    Crises,
    Other,
}

impl<'de> serde::Deserialize<'de> for TopField {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> std::result::Result<Self, D::Error> {
        struct FV;
        impl Visitor<'_> for FV {
            type Value = TopField;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("field identifier")
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<TopField, E> {
                Ok(match v {
                    "site_environments" => TopField::Sites,
                    "spatial_crises_v2" => TopField::Crises,
                    _ => TopField::Other,
                })
            }
            fn visit_bytes<E: serde::de::Error>(
                self,
                v: &[u8],
            ) -> std::result::Result<TopField, E> {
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
        let Some(raw) = state.module_states.get(M4_SPATIAL_BEACON_STATE_KEY) else {
            return Ok(None);
        };
        if raw.is_empty() {
            return Ok(None);
        }
        let (scratch, base_bytes) = (raw.len().min(4096).saturating_add(512), size_of::<Self>());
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
        let budget = RefCell::new(StreamBudget {
            fee: retained_fee,
            limit: max.saturating_sub(scratch),
            ctx,
            err: None,
        });

        struct SitesSeed<'m, 'a, 'b, C>(&'m RefCell<StreamBudget<'a, 'b, C>>);
        impl<'de, C: FnMut() -> bool> DeserializeSeed<'de> for SitesSeed<'_, '_, '_, C> {
            type Value = BTreeMap<String, BudgetedSiteEnv>;
            fn deserialize<D: serde::Deserializer<'de>>(
                self,
                de: D,
            ) -> std::result::Result<Self::Value, D::Error> {
                de.deserialize_map(self)
            }
        }
        impl<'de, C: FnMut() -> bool> Visitor<'de> for SitesSeed<'_, '_, '_, C> {
            type Value = BTreeMap<String, BudgetedSiteEnv>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("site_environments map")
            }
            fn visit_map<M: MapAccess<'de>>(
                self,
                mut map: M,
            ) -> std::result::Result<Self::Value, M::Error> {
                let mut out = BTreeMap::new();
                let node = requested_btree_bytes::<String, BudgetedSiteEnv>(1).unwrap_or(256);
                while let Some(k) = map.next_key::<String>()? {
                    let v = map.next_value::<BudgetedSiteEnv>()?;
                    let bytes = node.saturating_add(k.len() + v.location_id.len());
                    self.0
                        .borrow_mut()
                        .reserve_more(bytes)
                        .map_err(serde::de::Error::custom)?;
                    out.insert(k, v);
                }
                Ok(out)
            }
        }

        struct CrisesSeed<'m, 'a, 'b, C>(&'m RefCell<StreamBudget<'a, 'b, C>>);
        impl<'de, C: FnMut() -> bool> DeserializeSeed<'de> for CrisesSeed<'_, '_, '_, C> {
            type Value = Vec<CrisisInstanceV2>;
            fn deserialize<D: serde::Deserializer<'de>>(
                self,
                de: D,
            ) -> std::result::Result<Self::Value, D::Error> {
                de.deserialize_map(self)
            }
        }
        impl<'de, C: FnMut() -> bool> Visitor<'de> for CrisesSeed<'_, '_, '_, C> {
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
                    let v = map.next_value::<CrisisInstanceV2>()?;
                    let alen = match &v.anchor {
                        SpatialCrisisAnchor::Chunk(_) => 0,
                        SpatialCrisisAnchor::LogisticsEdge(e) => e.len(),
                    };
                    let rlen = v.resolved_by_agent_id.as_ref().map_or(0, String::len);
                    let bytes = size_of::<CrisisInstanceV2>()
                        + v.crisis_id.len()
                        + v.kind.len()
                        + alen
                        + rlen;
                    self.0
                        .borrow_mut()
                        .reserve_more(bytes)
                        .map_err(serde::de::Error::custom)?;
                    out.push(v);
                }
                Ok(out)
            }
        }

        struct TopSeed<'m, 'a, 'b, C>(bool, &'m RefCell<StreamBudget<'a, 'b, C>>);
        impl<'de, C: FnMut() -> bool> DeserializeSeed<'de> for TopSeed<'_, '_, '_, C> {
            type Value = (BTreeMap<String, BudgetedSiteEnv>, Vec<CrisisInstanceV2>);
            fn deserialize<D: serde::Deserializer<'de>>(
                self,
                de: D,
            ) -> std::result::Result<Self::Value, D::Error> {
                de.deserialize_map(self)
            }
        }
        impl<'de, C: FnMut() -> bool> Visitor<'de> for TopSeed<'_, '_, '_, C> {
            type Value = (BTreeMap<String, BudgetedSiteEnv>, Vec<CrisisInstanceV2>);
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("SpatialBeaconRegistryV1")
            }
            fn visit_map<M: MapAccess<'de>>(
                self,
                mut map: M,
            ) -> std::result::Result<Self::Value, M::Error> {
                let (mut sites, mut crises) = (BTreeMap::new(), Vec::new());
                while let Some(field) = map.next_key::<TopField>()? {
                    match field {
                        TopField::Sites => sites = map.next_value_seed(SitesSeed(self.1))?,
                        TopField::Crises if self.0 => {
                            crises = map.next_value_seed(CrisesSeed(self.1))?
                        }
                        TopField::Crises | TopField::Other => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok((sites, crises))
            }
        }

        let mut reader = MeteredSliceReader {
            rest: raw,
            budget: &budget,
        };
        let mut de = serde_json::Deserializer::from_reader(&mut reader);
        let parsed = TopSeed(include_crises, &budget).deserialize(&mut de);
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
        let ore = matches!(
            kind,
            "iron_ore"
                | "copper_ore"
                | "silicate_ore"
                | "carbon_fuel"
                | "water_ice_fuel"
                | "resin_precursor"
        );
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
        let mut max_att = 0u32;
        for c in &self.crises {
            if matches!(c.anchor, SpatialCrisisAnchor::Chunk(ch) if ch == env.chunk_coord) {
                max_att = max_att.max(c.effective_modifier_at_tick(now).power_attenuation_bps);
            }
        }
        if max_att == 0 {
            return Ok(gross);
        }
        let keep = 10_000u32.saturating_sub(max_att.min(10_000));
        Ok(((gross as i128).saturating_mul(keep as i128) / 10_000).clamp(0, gross as i128) as i64)
    }
}

pub(in super::super) fn paid_spatial_transit_loss_bps<C: FnMut() -> bool>(
    factories: &super::super::factories::FactoryRows<'_>,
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
