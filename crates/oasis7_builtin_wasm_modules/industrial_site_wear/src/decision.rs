//! Spatial adjustment only. Reuse factory_wear_v1 for the base loss.
//! The host pins the tick, site, current durability and ordered cursors.
//! Hot builds its site map lazily, treating absent or unreadable projection
//! bytes as no sites. Paged keeps its upfront decode and propagates errors.
//! Retain every original charge, reservation and atomic publication barrier.
//! InvalidPage and InvalidRow are control failures, never neutral modifiers.
use serde::{Deserialize, Serialize};

const NORMAL: u32 = 10_000;
const FULL: u64 = 1_000_000;
const PAGE: usize = 32;
type Chunk = [i32; 3];

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Material {
    Silicate,
    Metal,
    Ice,
    Carbon,
    Composite,
}

impl Material {
    fn multiplier(self) -> u32 {
        match self {
            Self::Silicate | Self::Ice => 1,
            Self::Carbon | Self::Composite => 2,
            Self::Metal => 3,
        }
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Site {
    material: Material,
    chunk: Chunk,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    PendingForecast,
    Forecast,
    Active,
    Resolved,
    Expired,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Crisis {
    // Null is a logistics edge. Keep these rows in the ordered scan.
    #[serde(deserialize_with = "Option::deserialize")]
    chunk: Option<Chunk>,
    status: Status,
    forecast_tick: u64,
    active_from_tick: u64,
    active_until_tick: u64,
    ambient_wear_multiplier_bps: u32,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuestRow {
    exempt: bool,
    current_ppm: u64,
    loss_ppm: u64,
}

impl GuestRow {
    fn valid(self) -> bool {
        self.current_ppm <= FULL
            && self.loss_ppm <= self.current_ppm
            && (!self.exempt || self.loss_ppm == 0)
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    // Native ordering: after the built-at, durability, maintenance and
    // workload steps. Only a positive raw decay reaches the site lookup.
    NativeBase { decay_ppm: u64 },
    // Start at remaining = registry length and peak_bps = 10_000. A missing
    // site has no scan. On a hit Paged prepays the full scan before page one.
    Page {
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        site: Option<Site>,
        remaining: u64,
        peak_bps: u32,
        rows: Vec<Crisis>,
    },
    // For the governed path freeze wear for eligible factories before
    // invoking factory_wear_v1. A paid override is already material-adjusted.
    Override {
        #[serde(deserialize_with = "Option::deserialize")]
        value: Option<u32>,
    },
    // Native pays one extra work unit only for a non-neutral adjustment,
    // then one work unit before Finish even when scaling was skipped.
    Scale { decay_ppm: u64, site_wear_bps: u32 },
    Finish { current_ppm: u64, decay_ppm: u64 },
    // The governed sink checks ALL guest rows before reserving any events.
    // Apply only after the entire first pass and reservation succeeded.
    ValidateGuest { row: GuestRow },
    ApplyGuest { row: GuestRow, site_wear_bps: u32 },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ReadSite,
    More { remaining: u64, peak_bps: u32 },
    Wear { site_wear_bps: u32 },
    Scaled { decay_ppm: u64 },
    Validated { nonzero: bool },
    Unchanged,
    Change {
        previous_durability_ppm: u64,
        durability_ppm: u64,
        reason: &'static str,
    },
    InvalidPage,
    InvalidRow,
}

fn fold(
    now: u64,
    site: Option<Site>,
    remaining: u64,
    mut peak_bps: u32,
    rows: &[Crisis],
) -> Decision {
    use self::Decision::*;
    let count = rows.len() as u64;
    if rows.len() > PAGE
        || count > remaining
        || peak_bps < NORMAL
        || (count == 0 && (remaining != 0 || peak_bps != NORMAL))
        || (site.is_none() && count != 0)
    {
        return InvalidPage;
    }
    let Some(site) = site else {
        return Wear { site_wear_bps: NORMAL };
    };
    for row in rows {
        if row.chunk == Some(site.chunk)
            && !matches!(row.status, Status::Resolved)
            && now >= row.forecast_tick
            && now >= row.active_from_tick
            && now < row.active_until_tick
        {
            peak_bps = peak_bps.max(row.ambient_wear_multiplier_bps);
        }
    }
    // Never stop at saturation or multiply the carry between pages.
    if count < remaining {
        return More { remaining: remaining - count, peak_bps };
    }
    Wear {
        site_wear_bps: site.material.multiplier().saturating_mul(peak_bps).max(NORMAL),
    }
}

fn scale(base: u64, bps: u32) -> u64 {
    if base == 0 || bps <= NORMAL {
        return base;
    }
    (u128::from(base) * u128::from(bps))
        .div_ceil(u128::from(NORMAL))
        .clamp(u128::from(base), u128::from(FULL)) as u64
}

fn finish(current_ppm: u64, decay_ppm: u64) -> Decision {
    // Native raw decay can exceed remaining durability. A guest base loss
    // above that balance has already failed the independent row check.
    if current_ppm > FULL || decay_ppm > FULL {
        return Decision::InvalidRow;
    }
    let durability_ppm = current_ppm.saturating_sub(decay_ppm);
    if durability_ppm == current_ppm {
        return Decision::Unchanged;
    }
    Decision::Change {
        previous_durability_ppm: current_ppm,
        durability_ppm,
        reason: "depreciation_tick",
    }
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I};
    match input {
        I::NativeBase { decay_ppm: 0 } => Unchanged,
        I::NativeBase { decay_ppm } if decay_ppm <= FULL => ReadSite,
        I::Page { now, site, remaining, peak_bps, rows } => {
            fold(now, site, remaining, peak_bps, &rows)
        }
        I::Override { value } => Wear { site_wear_bps: value.unwrap_or(NORMAL).max(NORMAL) },
        I::Scale { decay_ppm, site_wear_bps } if decay_ppm <= FULL => Scaled {
            decay_ppm: scale(decay_ppm, site_wear_bps),
        },
        I::Finish { current_ppm, decay_ppm } => finish(current_ppm, decay_ppm),
        I::ValidateGuest { row } if row.valid() => Validated { nonzero: row.loss_ppm != 0 },
        I::ApplyGuest { row, site_wear_bps } if row.valid() => {
            finish(row.current_ppm, scale(row.loss_ppm, site_wear_bps))
        }
        _ => InvalidRow,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Crisis, Decision, Decision::*, FULL, GuestRow, Input as I, Material, NORMAL, PAGE, Site,
        Status, decide,
    };

    const SITE: Site = Site { material: Material::Metal, chunk: [-1, 0, 4] };

    fn crisis(bps: u32) -> Crisis {
        Crisis {
            chunk: Some(SITE.chunk),
            status: Status::Forecast,
            forecast_tick: 3,
            active_from_tick: 5,
            active_until_tick: 8,
            ambient_wear_multiplier_bps: bps,
        }
    }

    fn page(now: u64, remaining: u64, peak_bps: u32, rows: Vec<Crisis>) -> Decision {
        decide(I::Page { now, site: Some(SITE), remaining, peak_bps, rows })
    }

    fn change(previous: u64, next: u64) -> Decision {
        Change {
            previous_durability_ppm: previous,
            durability_ppm: next,
            reason: "depreciation_tick",
        }
    }

    #[test]
    fn native_positive_decay_before_lookup_and_missing_site_is_neutral() {
        assert_eq!(decide(I::NativeBase { decay_ppm: 0 }), Unchanged);
        assert_eq!(decide(I::NativeBase { decay_ppm: 1 }), ReadSite);
        let absent = I::Page { now: 5, site: None, remaining: 0, peak_bps: NORMAL, rows: vec![] };
        assert_eq!(decide(absent), Wear { site_wear_bps: NORMAL });
        assert_eq!(page(5, 0, NORMAL, vec![]), Wear { site_wear_bps: 30_000 });
    }

    #[test]
    fn all_five_materials_keep_the_neutral_crisis_floor() {
        use super::Material::{Carbon, Composite, Ice, Metal, Silicate};
        for (material, expected) in [
            (Silicate, 10_000),
            (Ice, 10_000),
            (Carbon, 20_000),
            (Composite, 20_000),
            (Metal, 30_000),
        ] {
            let input = I::Page {
                now: 5,
                site: Some(Site { material, ..SITE }),
                remaining: 1,
                peak_bps: NORMAL,
                rows: vec![crisis(1)],
            };
            assert_eq!(decide(input), Wear { site_wear_bps: expected });
        }
    }

    #[test]
    fn same_chunk_peak_excludes_edges_and_never_stacks_crises() {
        let edge = Crisis { chunk: None, ..crisis(u32::MAX) };
        let nearby = Crisis { chunk: Some([-1, 0, 3]), ..crisis(u32::MAX) };
        let rows = vec![edge, crisis(12_500), nearby, crisis(11_000)];
        assert_eq!(page(5, 4, NORMAL, rows), Wear { site_wear_bps: 37_500 });
    }

    #[test]
    fn only_resolved_overrides_the_forecast_and_half_open_window() {
        let normal = Wear { site_wear_bps: 30_000 };
        let row = Crisis { status: Status::Expired, ..crisis(12_000) };
        assert_eq!(page(4, 1, NORMAL, vec![row]), normal);
        assert_eq!(page(5, 1, NORMAL, vec![row]), Wear { site_wear_bps: 36_000 });
        assert_eq!(page(8, 1, NORMAL, vec![row]), normal);
        let resolved = Crisis { status: Status::Resolved, ..row };
        assert_eq!(page(5, 1, NORMAL, vec![resolved]), normal);
        let late = Crisis { forecast_tick: 7, status: Status::Active, ..row };
        assert_eq!(page(6, 1, NORMAL, vec![late]), normal);
    }

    #[test]
    fn page_carry_is_unscaled_even_at_saturation() {
        for peak_bps in [12_500, u32::MAX] {
            let rows = vec![crisis(peak_bps); PAGE];
            assert_eq!(
                page(5, PAGE as u64 + 1, NORMAL, rows),
                More { remaining: 1, peak_bps }
            );
            assert_eq!(
                page(5, 1, peak_bps, vec![crisis(12_000)]),
                Wear { site_wear_bps: peak_bps.saturating_mul(3) }
            );
        }
    }

    #[test]
    fn malformed_continuations_never_become_neutral_wear() {
        assert_eq!(page(5, 1, NORMAL, vec![]), InvalidPage);
        assert_eq!(page(5, 0, NORMAL, vec![crisis(1)]), InvalidPage);
        assert_eq!(page(5, 1, NORMAL - 1, vec![crisis(1)]), InvalidPage);
        assert_eq!(page(5, 0, NORMAL + 1, vec![]), InvalidPage);
        assert_eq!(page(5, 40, NORMAL, vec![crisis(1); PAGE + 1]), InvalidPage);
        let missing = serde_json::json!({"kind":"override"});
        assert!(serde_json::from_value::<I>(missing).is_err());
    }

    #[test]
    fn override_has_a_floor_and_is_not_scaled_by_material_again() {
        for value in [None, Some(0), Some(9_999)] {
            assert_eq!(decide(I::Override { value }), Wear { site_wear_bps: NORMAL });
        }
        let value = Some(37_500);
        assert_eq!(decide(I::Override { value }), Wear { site_wear_bps: 37_500 });
    }

    #[test]
    fn ceil_after_multiplication_then_cap_and_subtract() {
        let scale = |decay_ppm, site_wear_bps| decide(I::Scale { decay_ppm, site_wear_bps });
        assert_eq!(scale(1_001, 12_500), Scaled { decay_ppm: 1_252 });
        assert_eq!(scale(1_000, 12_500), Scaled { decay_ppm: 1_250 });
        assert_eq!(scale(FULL - 1, u32::MAX), Scaled { decay_ppm: FULL });
        assert_eq!(scale(FULL + 1, u32::MAX), InvalidRow);
        assert_eq!(decide(I::Finish { current_ppm: 40, decay_ppm: 41 }), change(40, 0));
        assert_eq!(decide(I::Finish { current_ppm: 40, decay_ppm: 0 }), Unchanged);
    }

    #[test]
    fn invalid_guest_loss_fails_before_scaling_and_zero_emits_nothing() {
        let check = |exempt, loss_ppm| {
            decide(I::ValidateGuest { row: GuestRow { exempt, current_ppm: 9, loss_ppm } })
        };
        assert_eq!(check(true, 1), InvalidRow);
        assert_eq!(check(false, 10), InvalidRow);
        assert_eq!(check(false, 9), Validated { nonzero: true });
        assert_eq!(check(true, 0), Validated { nonzero: false });
        let row = GuestRow { exempt: true, current_ppm: 9, loss_ppm: 0 };
        assert_eq!(decide(I::ApplyGuest { row, site_wear_bps: u32::MAX }), Unchanged);
    }

    #[test]
    fn governed_and_native_match_when_base_already_exceeds_current() {
        for current_ppm in [1, 1_000, 1_001, 50_000, FULL] {
            for site_wear_bps in [NORMAL, 10_001, 37_500, u32::MAX] {
                let row = GuestRow { exempt: false, current_ppm, loss_ppm: current_ppm.min(1_001) };
                let governed = decide(I::ApplyGuest { row, site_wear_bps });
                let decay_ppm = (1_001u64 * u64::from(site_wear_bps)).div_ceil(10_000).min(FULL);
                let expected = current_ppm.saturating_sub(decay_ppm);
                assert_eq!(governed, change(current_ppm, expected));
            }
        }
    }
}
