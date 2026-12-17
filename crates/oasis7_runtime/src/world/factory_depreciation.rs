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

pub(in crate::world) fn for_factory_in_state<'a>(
    state: &crate::WorldState,
    factory: &'a FactoryState,
    now: WorldTime,
    active_jobs: impl FnOnce() -> i64,
) -> Option<FactoryDepreciation<'a>> {
    let mut meter = HotFactoryDepreciationMeter {
        active_jobs: Some(active_jobs),
        site_wear_bps: state.site_ambient_wear_factor_bps(&factory.site_id, now),
    };
    match for_factory_with_metered_durability(factory, factory.durability_ppm, now, &mut meter) {
        Ok(value) => value,
        Err(never) => match never {},
    }
}

/// Evaluate the same reducer against the explicit latest durability scalar.
/// The ordinary Hot wrapper above supplies the original Factory field; paid
/// field-family consumers may supply their borrowed overlay value.
#[cfg(test)]
pub(in crate::world) fn for_factory_with_durability(
    factory: &FactoryState,
    current_durability_ppm: i64,
    now: WorldTime,
    active_jobs: impl FnOnce() -> i64,
) -> Option<FactoryDepreciation<'_>> {
    let mut meter = HotFactoryDepreciationMeter {
        active_jobs: Some(active_jobs),
        site_wear_bps: 10_000,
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
    fn site_wear_bps(&mut self, site_id: &str, now: WorldTime) -> Result<u32, Self::Error> {
        let _ = (site_id, now);
        Ok(10_000)
    }
}

struct HotFactoryDepreciationMeter<F> {
    active_jobs: Option<F>,
    site_wear_bps: u32,
}

impl<F: FnOnce() -> i64> FactoryDepreciationMeter for HotFactoryDepreciationMeter<F> {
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

    fn site_wear_bps(&mut self, _site_id: &str, _now: WorldTime) -> Result<u32, Self::Error> {
        Ok(self.site_wear_bps)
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
    let wear_bps = meter.site_wear_bps(&factory.site_id, now)?;
    let decay = if wear_bps == 10_000 {
        decay
    } else {
        meter.work(1, 0)?;
        (((decay as i128)
            .saturating_mul(wear_bps as i128)
            .saturating_add(9_999))
            / 10_000)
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
