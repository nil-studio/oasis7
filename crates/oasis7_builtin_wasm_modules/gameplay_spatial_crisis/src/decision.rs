//! The host binds one clock and registry snapshot, meters each row before
//! Tick and publishes changed registry bytes before beacon expiry. Only status
//! is persisted on Tick. The other outputs are projections for this clock.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    PendingForecast,
    Forecast,
    Active,
    Resolved,
    Expired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Window {
    forecast: u64,
    from: u64,
    until: u64,
}

impl Window {
    fn phase(self, status: Status, now: u64) -> Status {
        if status == Status::Resolved {
            Status::Resolved
        } else if now < self.forecast {
            Status::PendingForecast
        } else if now < self.from {
            Status::Forecast
        } else if now < self.until {
            Status::Active
        } else {
            Status::Expired
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Modifier {
    route_loss_multiplier_bps: u32,
    route_loss_surcharge_bps_per_km: u32,
    power_attenuation_bps: u32,
    ambient_wear_multiplier_bps: u32,
}

impl Modifier {
    const IDENTITY: Self = Self {
        route_loss_multiplier_bps: 10_000,
        route_loss_surcharge_bps_per_km: 0,
        power_attenuation_bps: 0,
        ambient_wear_multiplier_bps: 10_000,
    };
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    period: u64,
    lead: u64,
    duration: u64,
}

impl Schedule {
    fn valid(self) -> bool {
        self.period != 0 && self.lead != 0 && self.duration != 0
    }

    fn window(self, epoch: u64, raw: u64) -> Option<Window> {
        let span = self.lead.saturating_add(self.duration);
        let offset = raw % self.period.saturating_sub(span).saturating_add(1);
        let forecast = epoch.checked_mul(self.period)?.checked_add(offset)?;
        let from = forecast.checked_add(self.lead)?;
        let until = from.checked_add(self.duration)?;
        Some(Window {
            forecast,
            from,
            until,
        })
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Register {
        crisis_id: String,
        crisis_kind: String,
        // Null for a chunk anchor, verbatim edge ID otherwise.
        #[serde(deserialize_with = "Option::deserialize")]
        edge_id: Option<String>,
        window: Window,
        min_lead_ticks: u64,
        power_attenuation_bps: u32,
        now: u64,
    },
    Registry { crisis_id: String, exists: bool },
    Tick {
        window: Window,
        status: Status,
        modifier: Modifier,
        now: u64,
    },
    Director {
        enabled: bool,
        period: u64,
        has_chunks: bool,
        now: u64,
    },
    Chunk { schedule: Schedule },
    Storm {
        schedule: Schedule,
        epoch: u64,
        version: u32,
        chunk: [i32; 3],
        prefix: [u8; 14],
    },
    Existing { found: bool },
    Seen { inserted: bool },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Denied { reason: String },
    ReadRegistry {
        min_lead_ticks: u64,
        status: Status,
    },
    Insert,
    Project {
        status: Status,
        effective: Modifier,
        remaining_lead_ticks: u64,
    },
    Stop,
    SnapshotIds { epoch: u64 },
    ReadDigest,
    SkipChunk,
    Candidate {
        crisis_id: String,
        crisis_kind: &'static str,
        severity: u32,
        modifier: Modifier,
        window: Window,
        min_lead_ticks: u64,
        status: Status,
    },
    MarkSeen,
    RegisterCandidate,
}

fn deny(reason: impl Into<String>) -> Decision {
    Decision::Denied {
        reason: reason.into(),
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Register {
            crisis_id,
            crisis_kind,
            edge_id,
            window,
            min_lead_ticks,
            power_attenuation_bps,
            now,
        } => {
            if crisis_id.trim().is_empty() || crisis_kind.trim().is_empty() {
                return deny("crisis_id and kind must be non-empty");
            }
            if edge_id.is_some_and(|id| id.trim().is_empty()) {
                return deny("logistics_edge crisis anchor edge_id cannot be empty");
            }
            let lead = min_lead_ticks.max(1);
            let Some(earliest) = window.forecast.checked_add(lead) else {
                return deny("crisis forecast_tick + min_lead_ticks overflow");
            };
            if window.from < earliest {
                return deny(format!(
                    "crisis active_from_tick ({}) must be >= forecast_tick ({}) \
                     + min_lead_ticks ({lead})",
                    window.from, window.forecast
                ));
            }
            if window.until <= window.from {
                return deny(format!(
                    "crisis active_until_tick ({}) must be > active_from_tick ({})",
                    window.until, window.from
                ));
            }
            if power_attenuation_bps > 10_000 {
                return deny("crisis power_attenuation_bps cannot exceed 10_000");
            }
            // Only these two fields replace the original row on Insert. Keep
            // even zero severity and resolution metadata from the caller.
            ReadRegistry {
                min_lead_ticks: lead,
                status: window.phase(Status::Forecast, now),
            }
        }
        Input::Registry { exists: false, .. } => Insert,
        Input::Registry { crisis_id, .. } => {
            deny(format!("spatial crisis `{crisis_id}` already exists"))
        }
        Input::Tick {
            window,
            status,
            modifier,
            now,
        } => {
            let status = window.phase(status, now);
            let effective = if status == Status::Active {
                modifier
            } else {
                Modifier::IDENTITY
            };
            let remaining_lead_ticks = match status {
                Status::PendingForecast | Status::Forecast => window.from.saturating_sub(now),
                _ => 0,
            };
            Project {
                status,
                effective,
                remaining_lead_ticks,
            }
        }
        Input::Director {
            enabled,
            period,
            has_chunks,
            now,
        } => {
            if enabled && period != 0 && has_chunks {
                SnapshotIds { epoch: now / period }
            } else {
                Stop
            }
        }
        // Snapshot once before scanning. The host hashes the seed per valid chunk.
        Input::Chunk { schedule } if schedule.valid() => ReadDigest,
        Input::Chunk { .. } => SkipChunk,
        Input::Storm {
            schedule,
            epoch,
            version,
            chunk: [x, y, z],
            prefix,
        } => {
            if !schedule.valid() {
                return SkipChunk;
            }
            let raw = u64::from_le_bytes(prefix[..8].try_into().unwrap());
            let Some(window) = schedule.window(epoch, raw) else {
                return SkipChunk;
            };
            let severity = u32::from(prefix[8] % 3) + 1;
            let kinds = ["radiation_storm", "solar_squall", "ion_surge"];
            let tag = u32::from_be_bytes(prefix[10..].try_into().unwrap());
            Candidate {
                crisis_id: format!("storm-v{version}-e{epoch}-c{x}_{y}_{z}-{tag:08x}"),
                crisis_kind: kinds[usize::from(prefix[9] % 3)],
                severity,
                modifier: Modifier {
                    route_loss_multiplier_bps: 10_000 + severity * 2_000,
                    route_loss_surcharge_bps_per_km: severity * 25,
                    power_attenuation_bps: severity * 1_500,
                    ambient_wear_multiplier_bps: 10_000 + severity * 2_500,
                },
                window,
                min_lead_ticks: schedule.lead,
                status: window.phase(Status::Forecast, window.forecast.saturating_sub(1)),
            }
        }
        // Check snapshot first. Only unseen IDs enter Register with the actual tick.
        Input::Existing { found: true } | Input::Seen { inserted: false } => SkipChunk,
        Input::Existing { found: false } => MarkSeen,
        Input::Seen { inserted: true } => RegisterCandidate,
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input, Modifier, Schedule, Status::*, Window, decide, deny};

    const WINDOW: Window = Window {
        forecast: 10,
        from: 12,
        until: 15,
    };
    const MOD: Modifier = Modifier {
        route_loss_multiplier_bps: 16_000,
        route_loss_surcharge_bps_per_km: 75,
        power_attenuation_bps: 4_500,
        ambient_wear_multiplier_bps: 17_500,
    };
    const PLAN: Schedule = Schedule {
        period: 60,
        lead: 6,
        duration: 12,
    };

    fn register(id: &str, edge: Option<&str>, window: Window, power: u32) -> super::Decision {
        decide(Input::Register {
            crisis_id: id.into(),
            crisis_kind: "rain".into(),
            edge_id: edge.map(str::to_owned),
            window,
            min_lead_ticks: 0,
            power_attenuation_bps: power,
            now: 12,
        })
    }

    #[test]
    fn invalid_identity_precedes_anchor_then_lead_overflow() {
        let mut bad = WINDOW;
        bad.forecast = u64::MAX;
        let identity = deny("crisis_id and kind must be non-empty");
        assert_eq!(register(" ", Some(""), bad, 10_001), identity);
        let edge = deny("logistics_edge crisis anchor edge_id cannot be empty");
        assert_eq!(register("id", Some(" "), bad, 10_001), edge);
        let overflow = deny("crisis forecast_tick + min_lead_ticks overflow");
        assert_eq!(register("id", None, bad, 10_001), overflow);
    }

    #[test]
    fn zero_lead_becomes_one_before_end_and_power_checks() {
        let early = Window { from: 10, ..WINDOW };
        let empty = Window { until: 12, ..WINDOW };
        assert_eq!(
            register("id", None, early, 10_001),
            deny("crisis active_from_tick (10) must be >= forecast_tick (10) + min_lead_ticks (1)")
        );
        assert_eq!(
            register("id", None, empty, 10_001),
            deny("crisis active_until_tick (12) must be > active_from_tick (12)")
        );
        let limit = deny("crisis power_attenuation_bps cannot exceed 10_000");
        assert_eq!(register("id", None, WINDOW, 10_001), limit);
    }

    #[test]
    fn duplicate_lookup_uses_original_key_after_validation() {
        assert_eq!(
            register(" a ", None, WINDOW, 10_000),
            ReadRegistry {
                min_lead_ticks: 1,
                status: Active,
            }
        );
        let lookup = |exists| {
            decide(Input::Registry {
                crisis_id: " a ".into(),
                exists,
            })
        };
        assert_eq!(lookup(true), deny("spatial crisis ` a ` already exists"));
        assert_eq!(lookup(false), Insert);
    }

    #[test]
    fn only_resolved_is_sticky_and_only_active_applies_modifiers() {
        let tick = |status, now| {
            decide(Input::Tick {
                window: WINDOW,
                status,
                modifier: MOD,
                now,
            })
        };
        let neutral = |status, remaining_lead_ticks| Project {
            status,
            effective: Modifier::IDENTITY,
            remaining_lead_ticks,
        };
        assert_eq!(tick(Expired, 9), neutral(PendingForecast, 3));
        assert_eq!(tick(Active, 10), neutral(Forecast, 2));
        assert_eq!(
            tick(Forecast, 12),
            Project {
                status: Active,
                effective: MOD,
                remaining_lead_ticks: 0,
            }
        );
        assert_eq!(tick(Active, 15), neutral(Expired, 0));
        assert_eq!(tick(Resolved, 13), neutral(Resolved, 0));
    }

    #[test]
    fn director_snapshots_before_chunk_and_deduplicates_in_order() {
        let run = |enabled, period, has_chunks| {
            decide(Input::Director {
                enabled,
                period,
                has_chunks,
                now: 119,
            })
        };
        assert_eq!(run(false, 60, true), Stop);
        assert_eq!(run(true, 0, true), Stop);
        assert_eq!(run(true, 60, false), Stop);
        assert_eq!(run(true, 60, true), SnapshotIds { epoch: 1 });
        let invalid = Schedule { lead: 0, ..PLAN };
        assert_eq!(decide(Input::Chunk { schedule: invalid }), SkipChunk);
        assert_eq!(decide(Input::Chunk { schedule: PLAN }), ReadDigest);
        assert_eq!(decide(Input::Existing { found: true }), SkipChunk);
        assert_eq!(decide(Input::Existing { found: false }), MarkSeen);
        assert_eq!(decide(Input::Seen { inserted: false }), SkipChunk);
        assert_eq!(decide(Input::Seen { inserted: true }), RegisterCandidate);
    }

    #[test]
    fn digest_uses_little_endian_offset_and_original_tag_order() {
        let storm = |epoch| {
            decide(Input::Storm {
                schedule: PLAN,
                epoch,
                version: 2,
                chunk: [-2, 1, 0],
                prefix: [42, 0, 0, 0, 0, 0, 0, 0, 5, 4, 0, 1, 10, 255],
            })
        };
        assert_eq!(
            storm(1),
            Candidate {
                crisis_id: "storm-v2-e1-c-2_1_0-00010aff".into(),
                crisis_kind: "solar_squall",
                severity: 3,
                modifier: MOD,
                window: Window {
                    forecast: 102,
                    from: 108,
                    until: 120,
                },
                min_lead_ticks: 6,
                status: PendingForecast,
            }
        );
        assert_eq!(storm(u64::MAX), SkipChunk);
    }
}
