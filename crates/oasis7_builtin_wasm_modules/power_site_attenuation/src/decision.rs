//! M4 site output after provisional generation and before the final balance check.
//! Hot probes gross before registry access and treats an unreadable registry
//! as absent. Paged decodes first, propagating failures, then probes gross
//! before a site lookup. The host keeps the fuel and owner settlement atomic.
use serde::{Deserialize, Serialize};

type Chunk = [i32; 3];
const PAGE: usize = 32;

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
    // Null denotes a logistics edge. Never prefilter anchors or phases.
    #[serde(deserialize_with = "Option::deserialize")]
    chunk: Option<Chunk>,
    status: Status,
    forecast_tick: u64,
    active_from_tick: u64,
    active_until_tick: u64,
    power_attenuation_bps: u32,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Gross {
        gross: i64,
    },
    // Bind site, gross, tick, ordered cursor and continuation to one snapshot.
    // For a found site Paged charges the entire scan once before page one.
    // Start with its full row count and peak zero. No site means zero rows.
    Page {
        gross: i64,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        site: Option<Chunk>,
        remaining: u64,
        peak_bps: u32,
        rows: Vec<Crisis>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ReadSite,
    More { remaining: u64, peak_bps: u32 },
    Output { amount: i64 },
    InvalidPage,
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Gross { gross } if gross <= 0 => Output { amount: 0 },
        Input::Gross { .. } => ReadSite,
        Input::Page {
            gross,
            now,
            site,
            remaining,
            mut peak_bps,
            rows,
        } => {
            let count = rows.len() as u64;
            if gross <= 0
                || rows.len() > PAGE
                || count > remaining
                || (count == 0 && (remaining != 0 || peak_bps != 0))
                || (site.is_none() && count != 0)
            {
                return InvalidPage;
            }
            for row in rows {
                // Only Resolved overrides the clock, including for stale statuses.
                if row.chunk == site
                    && !matches!(row.status, Status::Resolved)
                    && now >= row.forecast_tick
                    && now >= row.active_from_tick
                    && now < row.active_until_tick
                {
                    peak_bps = peak_bps.max(row.power_attenuation_bps);
                }
            }
            // Consume every paid row even when a previous page reached 100%.
            if count < remaining {
                return More {
                    remaining: remaining - count,
                    peak_bps,
                };
            }
            let keep = 10_000u32.saturating_sub(peak_bps);
            Output {
                amount: (i128::from(gross) * i128::from(keep) / 10_000) as i64,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Chunk, Crisis, Decision, Decision::*, Input, PAGE, Status, decide};

    const SITE: Chunk = [-1, 0, 3];

    fn crisis(power_attenuation_bps: u32) -> Crisis {
        Crisis {
            chunk: Some(SITE),
            status: Status::Forecast,
            forecast_tick: 5,
            active_from_tick: 7,
            active_until_tick: 9,
            power_attenuation_bps,
        }
    }

    fn page(now: u64, remaining: u64, peak_bps: u32, rows: Vec<Crisis>) -> Decision {
        decide(Input::Page {
            gross: 101,
            now,
            site: Some(SITE),
            remaining,
            peak_bps,
            rows,
        })
    }

    #[test]
    fn nonpositive_gross_skips_the_site_lookup() {
        for gross in [i64::MIN, -1, 0] {
            assert_eq!(decide(Input::Gross { gross }), Output { amount: 0 });
        }
        assert_eq!(decide(Input::Gross { gross: 1 }), ReadSite);
    }

    #[test]
    fn absent_site_and_empty_registry_preserve_gross() {
        for site in [None, Some(SITE)] {
            assert_eq!(
                decide(Input::Page {
                    gross: 101,
                    now: 7,
                    site,
                    remaining: 0,
                    peak_bps: 0,
                    rows: vec![],
                }),
                Output { amount: 101 }
            );
        }
    }

    #[test]
    fn only_resolved_overrides_the_half_open_window() {
        let mut row = crisis(2500);
        for now in [4, 5, 6, 9, u64::MAX] {
            assert_eq!(page(now, 1, 0, vec![row]), Output { amount: 101 });
        }
        assert_eq!(page(7, 1, 0, vec![row]), Output { amount: 75 });
        row.status = Status::Expired;
        assert_eq!(page(8, 1, 0, vec![row]), Output { amount: 75 });
        row.status = Status::Resolved;
        assert_eq!(page(8, 1, 0, vec![row]), Output { amount: 101 });
        row.status = Status::Active;
        row.forecast_tick = 8;
        assert_eq!(page(7, 1, 0, vec![row]), Output { amount: 101 });
    }

    #[test]
    fn only_same_chunk_contributes_and_losses_do_not_stack() {
        let mut edge = crisis(10_000);
        edge.chunk = None;
        let mut other = edge;
        other.chunk = Some([-1, 0, 4]);
        let rows = vec![edge, crisis(2500), other, crisis(2000)];
        assert_eq!(page(8, 4, 0, rows), Output { amount: 75 });
    }

    #[test]
    fn peak_crosses_page_boundaries_without_early_exit() {
        for (peak_bps, amount) in [(2500, 75), (500, 80), (10_000, 0), (u32::MAX, 0)] {
            let rows = vec![crisis(peak_bps); PAGE];
            assert_eq!(
                page(7, PAGE as u64 + 1, 0, rows),
                More {
                    remaining: 1,
                    peak_bps
                }
            );
            assert_eq!(page(7, 1, peak_bps, vec![crisis(2000)]), Output { amount });
        }
    }

    #[test]
    fn multiplication_widens_before_flooring() {
        assert_eq!(
            decide(Input::Page {
                gross: i64::MAX,
                now: 7,
                site: Some(SITE),
                remaining: 1,
                peak_bps: 0,
                rows: vec![crisis(5000)],
            }),
            Output {
                amount: i64::MAX / 2
            }
        );
    }

    #[test]
    fn malformed_pages_never_settle() {
        assert_eq!(page(7, 1, 0, vec![]), InvalidPage);
        assert_eq!(page(7, 0, 1, vec![]), InvalidPage);
        assert_eq!(page(7, 0, 0, vec![crisis(0)]), InvalidPage);
        let oversized = vec![crisis(0); PAGE + 1];
        assert_eq!(page(7, PAGE as u64 + 1, 0, oversized), InvalidPage);
        assert_eq!(
            decide(Input::Page {
                gross: 101,
                now: 7,
                site: None,
                remaining: 1,
                peak_bps: 0,
                rows: vec![crisis(0)],
            }),
            InvalidPage
        );
    }
}
