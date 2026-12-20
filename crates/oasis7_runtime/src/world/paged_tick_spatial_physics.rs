//! Metered streaming spatial registry projection for paid-tick admission and sweeps (`#9840`).
use super::{Result, invalid, pay_lookup};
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
use serde::de::{DeserializeOwned, IgnoredAny};
use std::{collections::BTreeMap, mem::size_of, ops::Range};
type Span = Range<usize>;
type Ctx<'a, C> = ControlPageContext<'a, C>;
fn is_json_bytes(b: &[u8]) -> bool {
    let first = b.iter().find(|x| !x.is_ascii_whitespace());
    matches!(first, Some(b'{' | b'['))
}
fn dec_slice<T: DeserializeOwned>(is_json: bool, raw: &[u8]) -> Result<T> {
    match is_json {
        true => serde_json::from_slice(raw).map_err(|_| invalid()),
        false => serde_cbor::from_slice(raw).map_err(|_| invalid()),
    }
}
pub(in super::super) fn is_mining_scalable(r: &str, k: &str, nom: i64) -> bool {
    nom > 0 && (crate::WorldState::is_site_mining_ore_kind(k) || r.contains("miner.extract_"))
}
pub(super) fn decode_json_metered<T: DeserializeOwned + Default, C: FnMut() -> bool>(
    raw: &[u8],
    ctx: &mut Ctx<'_, C>,
) -> Result<T> {
    if raw.is_empty() {
        return Ok(T::default());
    }
    let is_json = is_json_bytes(raw);
    if is_json {
        for ch in raw.chunks(256) {
            ctx.charge_work(1 + (ch.len() as u64).div_ceil(32), ch.len() as u64)?;
        }
    } else {
        let mut at = 0;
        if cbor_val(raw, &mut at, 0, ctx)?.end != raw.len() {
            return Err(invalid());
        }
    }
    dec_slice(is_json, raw)
}
#[derive(serde::Deserialize)]
pub(in super::super) struct BudgetedSiteEnv {
    pub material: FragmentMaterialKind,
    pub chunk_coord: ChunkCoord,
    pub location_id: String,
}
pub(in super::super) struct BudgetedSpatialPhysics {
    sites: BTreeMap<String, BudgetedSiteEnv>,
    crises: BTreeMap<String, CrisisInstanceV2>,
    _fee: MemoryReservation,
}
fn cbor_hdr(b: &[u8], at: &mut usize) -> Option<(u8, Option<usize>)> {
    let h = *b.get(*at)?;
    *at += 1;
    let (maj, ai) = (h >> 5, h & 31);
    if ai < 24 {
        return Some((maj, Some(ai as usize)));
    }
    if ai == 31 {
        return matches!(maj, 2..=5).then_some((maj, None));
    }
    let w = 1usize << ai.checked_sub(24).filter(|&s| s <= 3)?;
    if maj == 7 && ai == 24 && *b.get(*at)? < 32 {
        return None;
    }
    let mut buf = [0u8; 8];
    buf[8 - w..].copy_from_slice(b.get(*at..*at + w)?);
    *at += w;
    usize::try_from(u64::from_be_bytes(buf))
        .ok()
        .map(|n| (maj, Some(n)))
}
fn cbor_step<C: FnMut() -> bool>(
    b: &[u8],
    at: &mut usize,
    (rem, d): (&mut Option<usize>, usize),
    ctx: &mut Ctx<'_, C>,
) -> Result<bool> {
    match rem {
        Some(0) => Ok(false),
        Some(n) => {
            *n -= 1;
            Ok(true)
        }
        None if *b.get(*at).ok_or_else(invalid)? == 0xff => {
            *at += 1;
            ctx.charge_work_at_depth(1, 1, d)?;
            Ok(false)
        }
        None => Ok(true),
    }
}
fn cbor_str<C: FnMut() -> bool>(
    b: &[u8],
    at: &mut usize,
    (m, n, d): (u8, usize, usize),
    ctx: &mut Ctx<'_, C>,
) -> Result<()> {
    let s = *at;
    *at = s
        .checked_add(n)
        .filter(|&e| e <= b.len())
        .ok_or_else(invalid)?;
    for ch in b[s..*at].chunks(256) {
        ctx.charge_work_at_depth(1, ch.len() as u64, d)?;
    }
    (m != 3 || std::str::from_utf8(&b[s..*at]).is_ok())
        .then_some(())
        .ok_or_else(invalid)
}
fn cbor_val<C: FnMut() -> bool>(
    b: &[u8],
    at: &mut usize,
    d: usize,
    ctx: &mut Ctx<'_, C>,
) -> Result<Span> {
    let (start, (maj, mut len)) = (*at, cbor_hdr(b, at).ok_or_else(invalid)?);
    ctx.charge_work_at_depth(1, (*at - start) as u64, d)?;
    match (maj, len) {
        (0 | 1 | 7, Some(_)) => {}
        (2 | 3, Some(n)) => cbor_str(b, at, (maj, n, d), ctx)?,
        (2 | 3, None) => {
            while cbor_step(b, at, (&mut len, d), ctx)? {
                let cs = *at;
                let Some((_, Some(cn))) = cbor_hdr(b, at).filter(|x| x.0 == maj) else {
                    return Err(invalid());
                };
                ctx.charge_work_at_depth(1, (*at - cs) as u64, d + 1)?;
                cbor_str(b, at, (maj, cn, d + 1), ctx)?;
            }
        }
        (4 | 5, _) => {
            while cbor_step(b, at, (&mut len, d), ctx)? {
                _ = cbor_val(b, at, d + 1, ctx)?;
                if maj == 5 {
                    _ = cbor_val(b, at, d + 1, ctx)?;
                }
            }
        }
        (6, Some(_)) => _ = cbor_val(b, at, d + 1, ctx)?,
        _ => return Err(invalid()),
    }
    Ok(start..*at)
}
struct ProjScan<'r, 'a, 'b, C>(
    &'r [u8],
    usize,
    bool,
    MemoryReservation,
    usize,
    &'a mut Ctx<'b, C>,
);
impl<C: FnMut() -> bool> ProjScan<'_, '_, '_, C> {
    fn reserve_more(&mut self, n: usize) -> Result<()> {
        if self.3.bytes().checked_add(n).is_none_or(|t| t > self.4) {
            return Err(invalid());
        }
        self.5.charge_work(1 + (n / 128) as u64, n as u64)?;
        let mut r = self.5.memory_budget().reserve(n, MemoryClass::Ordinary)?;
        self.3.merge(&mut r).map_err(|_| invalid())
    }
    fn charge(&mut self, n: usize) -> Result<()> {
        if n > 0 {
            self.5.charge_work(1 + (n as u64).div_ceil(32), n as u64)?;
        }
        Ok(())
    }
    fn ws(&mut self) -> Result<()> {
        let s = self.1;
        while self.0.get(self.1).is_some_and(u8::is_ascii_whitespace) {
            self.1 += 1;
            if (self.1 - s).is_multiple_of(256) {
                self.5.charge_work(2, 256)?;
            }
        }
        self.charge((self.1 - s) % 256)
    }
    fn try_eat(&mut self, ch: u8) -> Result<bool> {
        self.ws()?;
        let hit = *self.0.get(self.1).ok_or_else(invalid)? == ch;
        self.1 += usize::from(hit);
        Ok(hit)
    }
    fn eat(&mut self, ch: u8) -> Result<()> {
        self.try_eat(ch)?.then_some(()).ok_or_else(invalid)
    }
    fn str_span(&mut self) -> Result<Span> {
        self.ws()?;
        let (start, mut run) = (self.1, 1usize);
        self.eat(b'"')?;
        while let Some(&c) = self.0.get(self.1) {
            if run >= 256 {
                self.charge(run)?;
                run = 0;
            }
            match c {
                b'"' => {
                    self.1 += 1;
                    self.charge(run + 1)?;
                    std::str::from_utf8(&self.0[start..self.1]).map_err(|_| invalid())?;
                    return Ok(start..self.1);
                }
                b'\\' => {
                    let u = self.0.get(self.1 + 2..self.1 + 6);
                    let ok_u = u.is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit));
                    let step = match self.0.get(self.1 + 1).copied().ok_or_else(invalid)? {
                        b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => 2,
                        b'u' if ok_u => 6,
                        _ => return Err(invalid()),
                    };
                    (self.1, run) = (self.1 + step, run + step);
                }
                0..=0x1f => return Err(invalid()),
                _ => (self.1, run) = (self.1 + 1, run + 1),
            }
        }
        Err(invalid())
    }
    fn obj_at(
        &mut self,
        d: usize,
        mut f: impl FnMut(&mut Self, Span, Span) -> Result<()>,
    ) -> Result<()> {
        self.5.charge_work_at_depth(1, 1, d)?;
        self.eat(b'{')?;
        if self.try_eat(b'}')? {
            return Ok(());
        }
        loop {
            let kr = self.str_span()?;
            self.eat(b':')?;
            let vr = self.val_span(d + 1)?;
            f(self, kr, vr)?;
            if !self.try_eat(b',')? {
                return self.eat(b'}');
            }
        }
    }
    fn val_span(&mut self, d: usize) -> Result<Span> {
        self.ws()?;
        let (c, start) = (*self.0.get(self.1).ok_or_else(invalid)?, self.1);
        if c != b'{' {
            self.5.charge_work_at_depth(1, 1, d)?;
        }
        match c {
            b'"' => self.str_span(),
            b'{' => self.obj_at(d, |_, _, _| Ok(())).map(|()| start..self.1),
            b'[' => {
                self.1 += 1;
                if !self.try_eat(b']')? {
                    loop {
                        self.val_span(d + 1)?;
                        if !self.try_eat(b',')? {
                            self.eat(b']')?;
                            break;
                        }
                    }
                }
                Ok(start..self.1)
            }
            _ => {
                while self
                    .0
                    .get(self.1)
                    .is_some_and(|&x| !x.is_ascii_whitespace() && !b",}]:\"{[".contains(&x))
                {
                    self.1 += 1;
                    if (self.1 - start).is_multiple_of(256) {
                        self.5.charge_work(9, 256)?;
                    }
                }
                self.charge((self.1 - start) % 256)?;
                serde_json::from_slice::<IgnoredAny>(&self.0[start..self.1])
                    .map_err(|_| invalid())?;
                Ok(start..self.1)
            }
        }
    }
    fn each_entry(
        &mut self,
        r: Span,
        d: usize,
        mut f: impl FnMut(&mut Self, Span, Span) -> Result<()>,
    ) -> Result<()> {
        let saved = std::mem::replace(&mut self.1, r.start);
        if self.2 {
            self.obj_at(d, f)?;
            if d == 0 {
                self.ws()?;
            }
        } else {
            let mut md = d;
            let mut rem = loop {
                let hs = self.1;
                match cbor_hdr(self.0, &mut self.1) {
                    Some((6, Some(_))) => {
                        self.5.charge_work_at_depth(1, (self.1 - hs) as u64, md)?;
                        md += 1;
                    }
                    Some((5, len)) => {
                        self.5.charge_work_at_depth(1, (self.1 - hs) as u64, md)?;
                        break len;
                    }
                    _ => return Err(invalid()),
                }
            };
            while cbor_step(self.0, &mut self.1, (&mut rem, md), self.5)? {
                let kr = cbor_val(self.0, &mut self.1, md + 1, self.5)?;
                let vr = cbor_val(self.0, &mut self.1, md + 1, self.5)?;
                f(self, kr, vr)?;
            }
        }
        (std::mem::replace(&mut self.1, saved) == r.end)
            .then_some(())
            .ok_or_else(invalid)
    }
}
fn top_key<C: FnMut() -> bool>(sc: &mut ProjScan<'_, '_, '_, C>, kr: Span) -> Result<u8> {
    let (raw, mut at) = (&sc.0[kr], 0usize);
    let tmp: String;
    let s = if !sc.2
        && let Some((3, Some(n))) = cbor_hdr(raw, &mut at)
        && at + n == raw.len()
    {
        std::str::from_utf8(&raw[at..]).map_err(|_| invalid())?
    } else if sc.2 && !raw.contains(&b'\\') {
        std::str::from_utf8(&raw[1..raw.len() - 1]).map_err(|_| invalid())?
    } else {
        let need = raw.len().saturating_add(32);
        if sc.3.bytes().checked_add(need).is_none_or(|t| t > sc.4) {
            return Err(invalid());
        }
        let _g = sc.5.memory_budget().reserve(need, MemoryClass::Ordinary)?;
        tmp = dec_slice(sc.2, raw)?;
        &tmp
    };
    Ok(match s {
        "site_environments" => 1,
        "spatial_crises_v2" => 2,
        _ => 0,
    })
}
impl BudgetedSpatialPhysics {
    pub(in super::super) fn decode_from_state<C: FnMut() -> bool>(
        state: &crate::WorldState,
        include_crises: bool,
        max: usize,
        ctx: &mut Ctx<'_, C>,
    ) -> Result<Option<Self>> {
        let k = M4_SPATIAL_BEACON_STATE_KEY;
        if !state.has_spatial_beacon_registry() {
            return Ok(None);
        }
        pay_lookup(state.module_states.len(), k, ctx)?;
        let Some(b) = state.module_states.get(k).filter(|b| !b.is_empty()) else {
            return Ok(None);
        };
        let base = size_of::<Self>();
        if base > max {
            return Err(invalid());
        }
        ctx.charge_work(4, base as u64)?;
        let fee = ctx.memory_budget().reserve(base, MemoryClass::Ordinary)?;
        let is_json = is_json_bytes(b);
        let mut sc = ProjScan(b, 0, is_json, fee, max, ctx);
        let (mut sites, mut crises, mut seen) = (BTreeMap::new(), BTreeMap::new(), (false, false));
        let leaf = requested_btree_bytes::<String, BudgetedSiteEnv>(1).unwrap_or(256);
        let node = leaf + size_of::<BudgetedSiteEnv>();
        sc.each_entry(0..b.len(), 0, |sc, kr, vr| match top_key(sc, kr)? {
            1 if !std::mem::replace(&mut seen.0, true) => {
                sc.reserve_more(512)?;
                sc.each_entry(vr, 1, |sc, skr, svr| {
                    sc.reserve_more(node.saturating_add((skr.len() + svr.len()) * 2))?;
                    sites.insert(dec_slice(is_json, &b[skr])?, dec_slice(is_json, &b[svr])?);
                    Ok(())
                })
            }
            2 if !std::mem::replace(&mut seen.1, true) => {
                if !include_crises {
                    return Ok(());
                }
                let cl = requested_btree_bytes::<String, CrisisInstanceV2>(1).unwrap_or(512);
                let cnode = cl + size_of::<CrisisInstanceV2>();
                sc.reserve_more(512)?;
                sc.each_entry(vr, 1, |sc, ckr, cvr| {
                    sc.reserve_more(cnode.saturating_add((ckr.len() + cvr.len()) * 2))?;
                    crises.insert(dec_slice(is_json, &b[ckr])?, dec_slice(is_json, &b[cvr])?);
                    Ok(())
                })
            }
            1 | 2 => Err(invalid()),
            _ => Ok(()),
        })?;
        let _fee = sc.3;
        Ok(Some(Self {
            sites,
            crises,
            _fee,
        }))
    }
    pub(in super::super) fn scale_mining<C: FnMut() -> bool>(
        &self,
        s: &str,
        r: &str,
        k: &str,
        nom: i64,
        ctx: &mut Ctx<'_, C>,
    ) -> Result<i64> {
        if !is_mining_scalable(r, k, nom) {
            return Ok(nom);
        }
        pay_lookup(self.sites.len(), s, ctx)?;
        let Some(env) = self.sites.get(s) else {
            return Ok(nom);
        };
        let ore = !r.contains("miner.extract_") || crate::WorldState::is_site_mining_ore_kind(k);
        let y = ore_yield_bps_for_fragment_material(env.material, if ore { k } else { r });
        Ok(((nom as i128).saturating_mul(y as i128) / 10_000) as i64)
    }
    fn chunk_mod<C: FnMut() -> bool>(
        &self,
        s: &str,
        now: WorldTime,
        ctx: &mut Ctx<'_, C>,
    ) -> Result<Option<(&BudgetedSiteEnv, u32, u32)>> {
        pay_lookup(self.sites.len(), s, ctx)?;
        let Some(env) = self.sites.get(s) else {
            return Ok(None);
        };
        let cl = self.crises.len();
        ctx.charge_work(1 + cl as u64, (cl * size_of::<CrisisInstanceV2>()) as u64)?;
        let (mut wear, mut att) = (10_000u32, 0u32);
        for c in self.crises.values() {
            if matches!(c.anchor, SpatialCrisisAnchor::Chunk(ch) if ch == env.chunk_coord) {
                let e = c.effective_modifier_at_tick(now);
                wear = wear.max(e.ambient_wear_multiplier_bps);
                att = att.max(e.power_attenuation_bps);
            }
        }
        Ok(Some((env, wear, att)))
    }
    pub(in super::super) fn site_wear_bps<C: FnMut() -> bool>(
        &self,
        s: &str,
        now: WorldTime,
        ctx: &mut Ctx<'_, C>,
    ) -> Result<u32> {
        let Some((e, w, _)) = self.chunk_mod(s, now, ctx)? else {
            return Ok(10_000);
        };
        Ok(e.material
            .ambient_decay_multiplier_m()
            .saturating_mul(w)
            .max(10_000))
    }
    pub(in super::super) fn attenuate_power<C: FnMut() -> bool>(
        &self,
        s: &str,
        gross: i64,
        now: WorldTime,
        ctx: &mut Ctx<'_, C>,
    ) -> Result<i64> {
        if gross <= 0 {
            return Ok(0);
        }
        let Some((_, _, att)) = self.chunk_mod(s, now, ctx)? else {
            return Ok(gross);
        };
        let keep = 10_000u32.saturating_sub(att.min(10_000)) as i128;
        Ok(((gross as i128 * keep) / 10_000).clamp(0, gross as i128) as i64)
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
    ctx: &mut Ctx<'_, C>,
) -> Result<i64> {
    let (base, state) = (base_bps.max(0), &factories.base.state);
    let Some(phys) = BudgetedSpatialPhysics::decode_from_state(state, true, 1 << 20, ctx)? else {
        return Ok(base);
    };
    if phys.crises.is_empty() {
        return Ok(base);
    }
    let has_ag =
        matches!(from, MaterialLedgerId::Agent(_)) || matches!(to, MaterialLedgerId::Agent(_));
    let debits = match organization.filter(|_| has_ag) {
        Some((org, max)) => Some(org.project_debits(&factories.recipes, max, ctx)?),
        None => None,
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
                let rec = debits
                    .as_ref()
                    .and_then(|d| d.recovery.locations.get(a.as_str()).copied());
                let au = rec
                    .or_else(|| state.agent_location_authorities.get(a))
                    .filter(|x| x.active && x.effective_at <= now);
                let by_loc = au.and_then(|u| {
                    phys.sites
                        .values()
                        .find(|b| b.location_id == u.location_id)
                        .map(|b| b.chunk_coord)
                });
                ctx.charge_work(1 + phys.sites.len() as u64, a.len() as u64)?;
                match by_loc {
                    Some(ch) => Some(ch),
                    None => actors.read(a, ctx)?.map(|r| {
                        let p = r.position();
                        let x = p.x_cm.div_euclid(CHUNK_SIZE_X_CM) as i32;
                        let y = p.y_cm.div_euclid(CHUNK_SIZE_Y_CM) as i32;
                        let z = p.z_cm.div_euclid(CHUNK_SIZE_Z_CM) as i32;
                        ChunkCoord { x, y, z }
                    }),
                }
            }
            MaterialLedgerId::World => None,
        };
    }
    let cl = phys.crises.len();
    ctx.charge_work(1 + cl as u64, (cl * size_of::<CrisisInstanceV2>()) as u64)?;
    let (mut mult, mut sur) = (10_000u64, 0u64);
    for c in phys.crises.values() {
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
    let scaled = ((base as i128).saturating_mul(mult as i128) + 9_999) / 10_000;
    Ok((scaled + sur as i128).clamp(0, 10_000) as i64)
}
