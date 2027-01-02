//! Private projection only. Pin the registry, agent and ledgers to one
//! snapshot. A missing registry decodes as empty. Only a registry decode
//! failure returns Empty. Abort on guest, metering or storage failures.
//!
//! Run agent.spatial_observation Native (including its registry reread),
//! Location at state.time, Chunk for a present cell and Site for each
//! authority in order. Keep exact byte-identity handles. Seed the observer
//! lists with ReadCell.location and ScanSites.chunk when present. KeepSite
//! uses the site map key. Call SiteLocation before appending its location.
//! For each environment check its site then, only on miss, its location.
//! The host owns ordered lists, metered membership tests and append cursors.
//!
//! Fold hardware_part from zero over the agent then kept sites in order
//! (missing balances are zero). Reread the agent for electricity. For each
//! crisis use gameplay.spatial_crisis Tick at the projection clock, never
//! its saved status. Do not substitute Tick.effective for the original
//! modifier. Keep the original ID, kind, anchor and window on emission.
//! Use Spatial Distance in observer order, or logistics.material_handoff
//! Ledger through its endpoint result at state.time. No transfer admission,
//! route availability gate or second endpoint after an active location hit.
use serde::{Deserialize, Serialize};

type Key = u64;
type Chunk = [i32; 3];

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SensorResult {
    Sensor { present: bool },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PositionResult {
    Position {
        #[serde(deserialize_with = "Option::deserialize")]
        location: Option<Key>,
    },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AccessResult {
    Access { allowed: bool },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RadiusResult {
    Radius { within: bool },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    location: Key,
    #[serde(rename = "site", deserialize_with = "Option::deserialize")]
    _site: Option<Key>,
    #[serde(rename = "owner")]
    _owner: Key,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Endpoint {
    Unconfigured {},
    Inactive {},
    Active { scope: Scope },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Modifier {
    route_loss_multiplier_bps: u32,
    route_loss_surcharge_bps_per_km: u32,
    power_attenuation_bps: u32,
    ambient_wear_multiplier_bps: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    PendingForecast,
    Forecast,
    Active,
    Expired,
    Resolved,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Tick {
    Project {
        status: Status,
        #[serde(rename = "effective")]
        _effective: Modifier,
        remaining_lead_ticks: u64,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Forecast,
    Active,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    BaseObservationRadius,
    MountedSensorPack,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    From,
    To,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    Chunk,
    LogisticsEdge,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Registry { decoded: bool },
    Sensor { result: SensorResult },
    Location { result: PositionResult },
    Cell {
        #[serde(deserialize_with = "Option::deserialize")]
        chunk: Option<Chunk>,
    },
    Site { result: AccessResult, site: Key, location: Key },
    SiteLocation { seen: bool },
    SitesEnd {},
    Environment { site_seen: bool },
    LocationMatch { seen: bool },
    ChunkMatch { seen: bool },
    EnvironmentsEnd {},
    Parts { prior: i64, balance: i64 },
    Electricity {
        parts: i64,
        #[serde(deserialize_with = "Option::deserialize")]
        available: Option<i64>,
    },
    Phase { result: Tick, anchor: Anchor },
    Distance { result: RadiusResult },
    ChunksEnd {},
    Route { found: bool },
    Endpoint { side: Side, result: Endpoint },
    Contains { side: Side, found: bool },
    Visibility { base: bool, sensor: bool },
    Project {
        phase: Phase,
        lead: u64,
        source: Source,
        from: u64,
        until: u64,
        severity: u32,
        parts: i64,
        electricity: i64,
        modifier: Modifier,
    },
}

#[derive(Serialize)]
pub struct Preflight {
    hardware_parts_available: i64,
    hardware_parts_recommended: i64,
    owner_electricity_available: i64,
    safety_electricity_recommended: i64,
    covers_impact_window: bool,
    recommended_action: &'static str,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Empty,
    ReadSensor,
    ReadPosition { sensor: bool },
    ReadCell { location: Option<Key> },
    ScanSites { chunk: Option<Chunk> },
    NextSite,
    KeepSite { site: Key, location: Key },
    KeepLocation,
    ScanEnvironments,
    CheckLocation,
    CheckChunk,
    KeepChunk,
    NextEnvironment,
    ReadAgentParts,
    Total { parts: i64 },
    ScanCrises { parts: i64, electricity: i64 },
    Skip,
    ScanChunks { phase: Phase, lead: u64 },
    NextChunk,
    ReadRoute { phase: Phase, lead: u64 },
    Resolve { side: Side },
    CheckEndpoint { side: Side, location: Key },
    Radius { base: bool },
    Visible { source: Source },
    Emit {
        phase: Phase,
        severity: u32,
        remaining_lead_ticks: u64,
        expected_active_duration_ticks: u64,
        future_or_active_modifier: Modifier,
        current_tick_inflicts_loss: bool,
        visibility_source: Source,
        local_stop_loss_preflight: Preflight,
    },
}

fn miss(side: Side) -> Decision {
    match side {
        Side::From => Decision::Resolve { side: Side::To },
        Side::To => Decision::Radius { base: false },
    }
}

fn stop_loss(duration: u64, severity: u32, parts: i64, electricity: i64) -> Preflight {
    let hardware = i64::from(severity.max(1));
    // Preserve the signed native cast before saturating multiplication.
    let safety = (duration as i64).saturating_mul(2).max(6);
    let covers = parts >= hardware && electricity >= safety;
    let action = if covers {
        "local_reserve_sufficient_hold_or_reroute"
    } else if parts < hardware {
        "stock_hardware_part_at_site_or_micro_depot"
    } else {
        "preserve_safety_electricity_margin_or_reroute"
    };
    Preflight {
        hardware_parts_available: parts,
        hardware_parts_recommended: hardware,
        owner_electricity_available: electricity,
        safety_electricity_recommended: safety,
        covers_impact_window: covers,
        recommended_action: action,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Registry { decoded: false } => Empty,
        I::Registry { decoded: true } => ReadSensor,
        I::Sensor {
            result: SensorResult::Sensor { present },
        } => ReadPosition { sensor: present },
        I::Location {
            result: PositionResult::Position { location },
        } => ReadCell { location },
        I::Cell { chunk } => ScanSites { chunk },
        I::Site {
            result: AccessResult::Access { allowed },
            site,
            location,
        } => {
            if allowed {
                KeepSite { site, location }
            } else {
                NextSite
            }
        }
        I::SiteLocation { seen: true } => NextSite,
        I::SiteLocation { seen: false } => KeepLocation,
        I::SitesEnd {} => ScanEnvironments,
        I::Environment { site_seen: true } | I::LocationMatch { seen: true } => CheckChunk,
        I::Environment { site_seen: false } => CheckLocation,
        I::LocationMatch { seen: false } | I::ChunkMatch { seen: true } => NextEnvironment,
        I::ChunkMatch { seen: false } => KeepChunk,
        I::EnvironmentsEnd {} => ReadAgentParts,
        I::Parts { prior, balance } => Total {
            parts: prior.saturating_add(balance),
        },
        I::Electricity { parts, available } => ScanCrises {
            parts,
            electricity: available.unwrap_or(0),
        },
        I::Phase { result, anchor } => {
            let Tick::Project {
                status,
                remaining_lead_ticks: lead,
                ..
            } = result;
            let phase = match status {
                Status::Forecast => Phase::Forecast,
                Status::Active => Phase::Active,
                _ => return Skip,
            };
            match anchor {
                Anchor::Chunk => ScanChunks { phase, lead },
                Anchor::LogisticsEdge => ReadRoute { phase, lead },
            }
        }
        I::Distance {
            result: RadiusResult::Radius { within: true },
        } => Radius { base: true },
        I::Distance {
            result: RadiusResult::Radius { within: false },
        } => NextChunk,
        I::ChunksEnd {} | I::Route { found: false } => Radius { base: false },
        I::Route { found: true } => Resolve { side: Side::From },
        I::Endpoint {
            side,
            result: Endpoint::Active { scope },
        } => CheckEndpoint {
            side,
            location: scope.location,
        },
        I::Endpoint { side, .. } | I::Contains { side, found: false } => miss(side),
        I::Contains { found: true, .. } => Radius { base: true },
        I::Visibility { base: true, .. } => Visible {
            source: Source::BaseObservationRadius,
        },
        I::Visibility { sensor: true, .. } => Visible {
            source: Source::MountedSensorPack,
        },
        I::Visibility { .. } => Skip,
        I::Project {
            phase,
            lead,
            source,
            from,
            until,
            severity,
            parts,
            electricity,
            modifier,
        } => {
            let duration = until.saturating_sub(from);
            Emit {
                current_tick_inflicts_loss: matches!(phase, Phase::Active),
                phase,
                severity,
                remaining_lead_ticks: lead,
                expected_active_duration_ticks: duration,
                future_or_active_modifier: modifier,
                visibility_source: source,
                local_stop_loss_preflight: stop_loss(duration, severity, parts, electricity),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Input, decide, stop_loss};
    use serde_json::{Value, json};

    fn run(action: Value) -> Value {
        let request = serde_json::from_value::<Input>(action).unwrap();
        serde_json::to_value(decide(request)).unwrap()
    }

    #[test]
    fn bad_registry_stops_before_sensor_and_missing_cell_still_scans_sites() {
        assert_eq!(run(json!({"kind":"registry","decoded":false}))["kind"], "empty");
        assert_eq!(run(json!({"kind":"cell","chunk":null}))["kind"], "scan_sites");
        let waiting = json!({"kind":"sensor","result":{"kind":"read_compat"}});
        assert!(serde_json::from_value::<Input>(waiting).is_err());
    }

    #[test]
    fn site_access_uses_map_identity_and_not_location_alone() {
        let site = |allowed: bool| {
            run(json!({
                "kind":"site","site":3,"location":4,
                "result":{"kind":"access","allowed":allowed}
            }))
        };
        assert_eq!(site(false)["kind"], "next_site");
        let duplicate = run(json!({"kind":"site_location","seen":true}));
        assert_eq!(duplicate["kind"], "next_site");
        assert_eq!(site(true), json!({"kind":"keep_site","site":3,"location":4}));
    }

    #[test]
    fn site_hit_short_circuits_location_and_seen_chunks_are_not_repeated() {
        let environment_probe = |hit: bool| run(json!({"kind":"environment","site_seen":hit}));
        assert_eq!(environment_probe(true)["kind"], "check_chunk");
        assert_eq!(environment_probe(false)["kind"], "check_location");
        let seen = |kind: &str| run(json!({"kind":kind,"seen":true}));
        assert_eq!(seen("location_match")["kind"], "check_chunk");
        assert_eq!(seen("chunk_match")["kind"], "next_environment");
    }

    #[test]
    fn hardware_saturates_per_site_and_electricity_is_agent_only() {
        let add = |prior: i64, balance: i64| {
            run(json!({"kind":"parts","prior":prior,"balance":balance}))["parts"]
                .as_i64()
                .unwrap()
        };
        assert_eq!(add(add(i64::MAX, 1), -2), i64::MAX - 2);
        assert_eq!(add(i64::MIN, -1), i64::MIN);
        let missing = run(json!({"kind":"electricity","parts":-1,"available":null}));
        assert_eq!(missing, json!({"kind":"scan_crises","parts":-1,"electricity":0}));
    }

    #[test]
    fn nonvisible_phases_do_not_read_the_route() {
        for status in ["pending_forecast", "resolved", "expired"] {
            let row = json!({
                "kind":"phase","anchor":"logistics_edge",
                "result":{"kind":"project","status":status,"remaining_lead_ticks":0,
                    "effective":{"route_loss_multiplier_bps":10000,
                        "route_loss_surcharge_bps_per_km":0,"power_attenuation_bps":0,
                        "ambient_wear_multiplier_bps":10000}}
            });
            assert_eq!(run(row)["kind"], "skip");
        }
    }

    #[test]
    fn inactive_and_unconfigured_endpoints_never_probe_locations() {
        for kind in ["inactive", "unconfigured"] {
            let resolve = |side: &str| {
                run(json!({"kind":"endpoint","side":side,"result":{"kind":kind}}))
            };
            assert_eq!(resolve("from"), json!({"kind":"resolve","side":"to"}));
            assert_eq!(resolve("to"), json!({"kind":"radius","base":false}));
        }
        let hit = run(json!({"kind":"contains","side":"from","found":true}));
        assert_eq!(hit, json!({"kind":"radius","base":true}));
    }

    #[test]
    fn base_radius_wins_even_with_sensor_and_a_missing_route_can_fall_back() {
        let show = |base: bool, sensor: bool| {
            run(json!({"kind":"visibility","base":base,"sensor":sensor}))
        };
        assert_eq!(show(true, true)["source"], "base_observation_radius");
        let absent = run(json!({"kind":"route","found":false}));
        let base = absent["base"].as_bool().unwrap();
        assert_eq!(show(base, true)["source"], "mounted_sensor_pack");
        assert_eq!(show(base, false)["kind"], "skip");
    }

    #[test]
    fn parts_shortage_precedes_electricity_and_both_thresholds_are_inclusive() {
        let both = stop_loss(2, 0, 0, 0);
        assert_eq!(both.hardware_parts_recommended, 1);
        assert_eq!(both.safety_electricity_recommended, 6);
        assert_eq!(both.recommended_action, "stock_hardware_part_at_site_or_micro_depot");
        assert!(!stop_loss(4, 2, 2, 7).covers_impact_window);
        assert!(stop_loss(4, 2, 2, 8).covers_impact_window);
    }

    #[test]
    fn signed_duration_cast_precedes_saturation() {
        let threshold = |d| stop_loss(d, 0, 0, 0).safety_electricity_recommended;
        assert_eq!(threshold(i64::MAX as u64), i64::MAX);
        assert_eq!(threshold(u64::MAX), 6);
    }
}
