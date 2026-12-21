//! Pure single-factory depreciation decision shared by Hot and paid tick work.
//!
//! This computes the original factory durability event payload only. It does
//! not debit resource balances or publish an event.
use crate::{FactoryState, WorldTime};

const FACTORY_DURABILITY_PPM_BASE: i64 = 1_000_000;
const FACTORY_DEPRECIATION_PPM_PER_MAINTENANCE_UNIT: i64 = 1_000;
const FACTORY_DEPRECIATION_REASON: &str = "depreciation_tick";
const FACTORY_LOAD_FACTOR_BASE_BPS: i64 = 10_000;
const FACTORY_LOAD_FACTOR_MAX_BPS: i64 = 20_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::world) struct FactoryDepreciation<'a> {
    pub(in crate::world) factory_id: &'a str,
    pub(in crate::world) previous_durability_ppm: i64,
    pub(in crate::world) durability_ppm: i64,
    pub(in crate::world) reason: &'static str,
}

/// Return the original depreciation change for one borrowed factory, when it
/// should emit an event. The caller owns deterministic enumeration, active-job
/// accounting, allocation, and publication order.
#[cfg(test)]
pub(in crate::world) fn for_factory(
    factory: &FactoryState,
    now: WorldTime,
    active_jobs: impl FnOnce() -> i64,
) -> Option<FactoryDepreciation<'_>> {
    for_factory_with_durability(factory, factory.durability_ppm, now, active_jobs)
}

/// Evaluate the same reducer against the explicit latest durability scalar.
/// The ordinary Hot wrapper above supplies the original Factory field; paid
/// field-family consumers may supply their borrowed overlay value.
type WearMap = std::collections::BTreeMap<String, u32>;
pub(in crate::world) struct HotSpatialWearSweep<'a>(&'a crate::WorldState, Option<WearMap>);
impl<'a> HotSpatialWearSweep<'a> {
    pub(in crate::world) const fn new(state: &'a crate::WorldState) -> Self {
        Self(state, None)
    }
    pub(in crate::world) fn wear_bps(&mut self, site_id: &str, now: WorldTime) -> u32 {
        use oasis7_agent_api::{spatial_beacon::*, world_geometry::ChunkCoord};
        #[derive(serde::Deserialize)]
        struct Env {
            material: FragmentMaterialKind,
            chunk_coord: ChunkCoord,
        }
        #[derive(Default, serde::Deserialize)]
        struct Proj {
            #[serde(default)]
            site_environments: std::collections::BTreeMap<String, Env>,
            #[serde(default)]
            spatial_crises_v2: std::collections::BTreeMap<String, CrisisInstanceV2>,
        }
        let map = self.1.get_or_insert_with(|| {
            let k = M4_SPATIAL_BEACON_STATE_KEY;
            let Some(b) = self.0.module_states.get(k) else {
                return WearMap::new();
            };
            let first = b.iter().find(|x| !x.is_ascii_whitespace());
            let is_j = matches!(first, Some(b'{' | b'['));
            let Some(p) = (match is_j {
                true => serde_json::from_slice::<Proj>(b).ok(),
                false => serde_cbor::from_slice::<Proj>(b).ok(),
            }) else {
                return WearMap::new();
            };
            let mut out = WearMap::new();
            for (sid, e) in p.site_environments {
                let mut w = 10_000u32;
                for c in p.spatial_crises_v2.values() {
                    if matches!(c.anchor, SpatialCrisisAnchor::Chunk(ch) if ch == e.chunk_coord) {
                        w = w.max(
                            c.effective_modifier_at_tick(now)
                                .ambient_wear_multiplier_bps,
                        );
                    }
                }
                out.insert(
                    sid,
                    e.material
                        .ambient_decay_multiplier_m()
                        .saturating_mul(w)
                        .max(10_000),
                );
            }
            out
        });
        map.get(site_id).copied().unwrap_or(10_000)
    }
}
pub(in crate::world) fn for_factory_in_sweep<'f>(
    sw: &mut HotSpatialWearSweep<'_>,
    f: &'f FactoryState,
    now: WorldTime,
    jobs: impl FnOnce() -> i64,
) -> Option<FactoryDepreciation<'f>> {
    let mut m = HotFactoryDepreciationMeter {
        active_jobs: Some(jobs),
        sweep: Some(sw),
    };
    match for_factory_with_metered_durability(f, f.durability_ppm, now, &mut m) {
        Ok(v) => v,
        Err(never) => match never {},
    }
}
#[cfg(test)]
pub(in crate::world) fn for_factory_with_durability(
    factory: &FactoryState,
    current_durability_ppm: i64,
    now: WorldTime,
    active_jobs: impl FnOnce() -> i64,
) -> Option<FactoryDepreciation<'_>> {
    let mut meter = HotFactoryDepreciationMeter {
        active_jobs: Some(active_jobs),
        sweep: None,
    };
    match for_factory_with_metered_durability(factory, current_durability_ppm, now, &mut meter) {
        Ok(value) => value,
        Err(never) => match never {},
    }
}

/// The single shared scalar-read/active-job seam. The source predicate and
/// short-circuit order remain in this module; Hot and paid callers supply only
/// their Work and current active-job view.
pub(in crate::world) trait FactoryDepreciationMeter {
    type Error;

    fn work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error>;
    fn active_jobs(&mut self, factory_id: &str) -> Result<i64, Self::Error>;
    fn site_wear_bps(&mut self, site_id: &str, now: WorldTime) -> Result<u32, Self::Error>;
}

struct HotFactoryDepreciationMeter<'s, 'a, F> {
    active_jobs: Option<F>,
    sweep: Option<&'s mut HotSpatialWearSweep<'a>>,
}

impl<F: FnOnce() -> i64> FactoryDepreciationMeter for HotFactoryDepreciationMeter<'_, '_, F> {
    type Error = std::convert::Infallible;

    fn work(&mut self, _visits: u64, _bytes: u64) -> Result<(), Self::Error> {
        Ok(())
    }

    fn active_jobs(&mut self, _factory_id: &str) -> Result<i64, Self::Error> {
        let lookup = self
            .active_jobs
            .take()
            .expect("eligible factory reads active jobs once");
        Ok(lookup())
    }

    fn site_wear_bps(&mut self, site_id: &str, now: WorldTime) -> Result<u32, Self::Error> {
        Ok(match self.sweep.as_deref_mut() {
            Some(sw) => sw.wear_bps(site_id, now),
            None => 10_000,
        })
    }
}

/// Fallible paid form of the same ordered arithmetic. The Work callback runs
/// before each scalar check/calculation; the active-job lookup callback is
/// invoked only after the original built-at, durability, and maintenance
/// short-circuits have passed.
pub(in crate::world) fn for_factory_with_metered_durability<
    'factory,
    M: FactoryDepreciationMeter,
>(
    factory: &'factory FactoryState,
    current_durability_ppm: i64,
    now: WorldTime,
    meter: &mut M,
) -> Result<Option<FactoryDepreciation<'factory>>, M::Error> {
    meter.work(1, 0)?;
    if factory.built_at >= now {
        return Ok(None);
    }
    meter.work(1, 0)?;
    let current = current_durability_ppm.clamp(0, FACTORY_DURABILITY_PPM_BASE);
    if current <= 0 {
        return Ok(None);
    }
    meter.work(1, 0)?;
    let maintenance_rate = factory.spec.maintenance_per_tick.max(0);
    if maintenance_rate <= 0 {
        return Ok(None);
    }
    meter.work(1, 0)?;
    let base_decay = maintenance_rate
        .saturating_mul(FACTORY_DEPRECIATION_PPM_PER_MAINTENANCE_UNIT)
        .clamp(0, FACTORY_DURABILITY_PPM_BASE);
    if base_decay <= 0 {
        return Ok(None);
    }

    // Keep the old short-circuit order: only eligible factories perform the
    // active-job lookup.
    let active_jobs = meter.active_jobs(&factory.factory_id)?;
    meter.work(1, 0)?;
    let recipe_slots = i64::from(factory.spec.recipe_slots.max(1));
    let utilization_bps = ((active_jobs as i128)
        .saturating_mul(FACTORY_LOAD_FACTOR_BASE_BPS as i128)
        .saturating_div(recipe_slots as i128))
    .clamp(0, FACTORY_LOAD_FACTOR_BASE_BPS as i128) as i64;
    meter.work(1, 0)?;
    let load_factor_bps = FACTORY_LOAD_FACTOR_BASE_BPS
        .saturating_add(utilization_bps)
        .clamp(FACTORY_LOAD_FACTOR_BASE_BPS, FACTORY_LOAD_FACTOR_MAX_BPS);
    meter.work(1, 0)?;
    let decay = ((base_decay as i128)
        .saturating_mul(load_factor_bps as i128)
        .saturating_div(FACTORY_LOAD_FACTOR_BASE_BPS as i128))
    .clamp(0, FACTORY_DURABILITY_PPM_BASE as i128) as i64;
    if decay <= 0 {
        return Ok(None);
    }
    let wear = meter.site_wear_bps(&factory.site_id, now)?;
    let decay = if wear == 10_000 {
        decay
    } else {
        meter.work(1, 0)?;
        (((decay as i128 * wear as i128) + 9_999) / 10_000)
            .clamp(decay as i128, FACTORY_DURABILITY_PPM_BASE as i128) as i64
    };
    meter.work(1, 0)?;
    let durability_ppm = current
        .saturating_sub(decay)
        .clamp(0, FACTORY_DURABILITY_PPM_BASE);
    if durability_ppm == current {
        return Ok(None);
    }

    Ok(Some(FactoryDepreciation {
        factory_id: &factory.factory_id,
        previous_durability_ppm: current,
        durability_ppm,
        reason: FACTORY_DEPRECIATION_REASON,
    }))
}

#[cfg(test)]
#[path = "factory_depreciation_tests.rs"]
mod tests;
