//! Private beacon projection and viewer shortcuts. Pin the observer, raw
//! registry order, observation time and world time to one snapshot. Keys
//! represent exact, untrimmed identities. The host retains read permissions,
//! metering, world-service exclusions, feature flags, request IDs, protocol
//! encoding and all authority checks. No suggestion authorizes a transfer.
//!
//! Viewer starts at Menu. A missing registry key stops even the optional
//! post. Direct projection starts at Registry (a missing key decodes as an
//! empty registry). A decode error ends projection only. Storage, budget
//! or guest failures abort. The viewer checks the host post flag only after
//! all projected rows, even for a present but corrupt registry.
//!
//! On ReadObserver run agent.spatial_observation for the mounted sensor,
//! then Location at world time, then read the observer chunk. Use these
//! results for every entry. Clock consumes logistics.beacon_release Clock
//! at the query time. Every ReadEnvironment looks up the original site,
//! even for makers, sensor owners or a missing observer chunk. Send Distance
//! unchanged to agent.spatial_observation and bind its Radius to that probe.
//!
//! Attach the original projection fields only to Visible. In the viewer
//! replay those rows in order through Action. A disabled fill is displayed
//! but never treated as admission. On ReadPostLocation repeat Location at
//! world time. Bind agent and site ledger keys to their original variants.
//! Submission still requires full cancel, post or fill revalidation.
use serde::{Deserialize, Serialize};

type Key = u64;
type Chunk = [i32; 3];

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Clock {
    BeforeExpiry {},
    Inactive {},
    Due {},
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Sensor {
    Sensor { present: bool },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Position {
    Position {
        #[serde(deserialize_with = "Option::deserialize")]
        location: Option<Key>,
    },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Radius {
    Radius { within: bool },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Probe {
    ReadEnvironment { colocated: bool, sensor: bool },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Projection {
    Visible { observer_colocated: bool },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Menu {
        registry_present: bool,
    },
    Registry {
        decoded: bool,
    },
    Clock {
        result: Clock,
        observer: Key,
        maker: Key,
        location: Key,
        position: Position,
        sensor: Sensor,
    },
    Environment {
        probe: Probe,
        #[serde(deserialize_with = "Option::deserialize")]
        observer: Option<Chunk>,
        #[serde(deserialize_with = "Option::deserialize")]
        target: Option<Chunk>,
        radius: i32,
    },
    Adjacent {
        probe: Probe,
        result: Radius,
    },
    Action {
        projection: Projection,
        observer: Key,
        maker: Key,
        revision: u64,
        remaining_qty: i64,
    },
    PostGate {
        enabled: bool,
    },
    Post {
        now: u64,
        position: Position,
    },
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Stop,
    ReadRegistry,
    EndProjection,
    ReadObserver,
    Skip,
    ReadEnvironment { colocated: bool, sensor: bool },
    Distance {
        observer: Chunk,
        target: Chunk,
        radius: i32,
    },
    Visible { observer_colocated: bool },
    Cancel { expected_revision: u64 },
    Fulfill {
        taker_agent_ledger: Key,
        expected_revision: u64,
        fill_qty: i64,
        disabled: bool,
    },
    ReadPostLocation,
    Post {
        site: Key,
        maker_site_ledger: Key,
        side: &'static str,
        material_kind: &'static str,
        qty: i64,
        settlement_currency: &'static str,
        unit_price_electricity_or_oc: i64,
        expires_at_tick: u64,
    },
}

fn visibility(probe: Probe, adjacent: bool) -> Decision {
    let Probe::ReadEnvironment { colocated, sensor } = probe;
    if colocated || adjacent || sensor {
        Decision::Visible {
            observer_colocated: colocated,
        }
    } else {
        Decision::Skip
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Menu {
            registry_present: false,
        } => Stop,
        I::Menu {
            registry_present: true,
        } => ReadRegistry,
        I::Registry { decoded: false } => EndProjection,
        I::Registry { decoded: true } => ReadObserver,
        I::Clock {
            result: Clock::BeforeExpiry {},
            observer,
            maker,
            location,
            position: Position::Position { location: current },
            sensor: Sensor::Sensor { present },
        } => ReadEnvironment {
            colocated: current == Some(location) || maker == observer,
            sensor: present,
        },
        I::Clock { .. } => Skip,
        I::Environment {
            observer: Some(observer),
            target: Some(target),
            radius,
            ..
        } => Distance {
            observer,
            target,
            radius,
        },
        I::Environment { probe, .. } => visibility(probe, false),
        I::Adjacent {
            probe,
            result: Radius::Radius { within },
        } => visibility(probe, within),
        I::Action {
            observer,
            maker,
            revision,
            ..
        } if maker == observer => Cancel {
            expected_revision: revision,
        },
        I::Action {
            projection: Projection::Visible { observer_colocated },
            observer,
            revision,
            remaining_qty,
            ..
        } => Fulfill {
            taker_agent_ledger: observer,
            expected_revision: revision,
            fill_qty: remaining_qty,
            disabled: !observer_colocated,
        },
        I::PostGate { enabled: false } => Stop,
        I::PostGate { enabled: true } => ReadPostLocation,
        I::Post { now, position } => {
            let Position::Position { location } = position;
            let Some(site) = location else {
                return Stop;
            };
            Post {
                site,
                maker_site_ledger: site,
                side: "sell_material",
                material_kind: "hardware_part",
                qty: 1,
                settlement_currency: "electricity",
                unit_price_electricity_or_oc: 1,
                expires_at_tick: now.saturating_add(20),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Input, decide};
    use serde_json::{Value, json};

    fn run(action: Value) -> Value {
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let out = decide(serde_cbor::from_slice(&bytes).unwrap());
        let direct = decide(serde_json::from_value(action).unwrap());
        let payload = serde_json::to_value(out).unwrap();
        assert_eq!(payload, serde_json::to_value(direct).unwrap());
        payload
    }

    fn clock(kind: &str, maker: u64, location: Option<u64>, sensor: bool) -> Value {
        run(json!({
            "kind":"clock","result":{"kind":kind},"observer":1,"maker":maker,"location":7,
            "position":{"kind":"position","location":location},
            "sensor":{"kind":"sensor","present":sensor}
        }))
    }

    fn no_site(probe: Value) -> Value {
        run(json!({
            "kind":"environment","probe":probe,"observer":[0,0,0],"target":null,"radius":1
        }))
    }

    fn action(projection: Value, maker: u64) -> Value {
        run(json!({
            "kind":"action","projection":projection,"observer":1,"maker":maker,
            "revision":u64::MAX,"remaining_qty":i64::MAX
        }))
    }

    #[test]
    fn absent_registry_stops_menu_but_decode_error_ends_only_projection() {
        let menu = |present| run(json!({"kind":"menu","registry_present":present}));
        assert_eq!(menu(false)["kind"], "stop");
        assert_eq!(menu(true)["kind"], "read_registry");
        let registry = |decoded| run(json!({"kind":"registry","decoded":decoded}));
        assert_eq!(registry(false)["kind"], "end_projection");
        assert_eq!(registry(true)["kind"], "read_observer");
    }

    #[test]
    fn inactive_and_due_never_visit_the_site_even_for_the_maker() {
        for kind in ["inactive", "due"] {
            assert_eq!(clock(kind, 1, Some(7), true), json!({"kind":"skip"}));
        }
    }

    #[test]
    fn remote_maker_can_cancel_without_a_position_or_sensor() {
        let probe = clock("before_expiry", 1, None, false);
        assert_eq!(probe["kind"], "read_environment");
        let view = no_site(probe);
        assert_eq!(view, json!({"kind":"visible","observer_colocated":true}));
        assert_eq!(
            action(view, 1),
            json!({"kind":"cancel","expected_revision":u64::MAX})
        );
    }

    #[test]
    fn missing_either_chunk_disables_only_adjacency() {
        let probe = clock("before_expiry", 2, Some(8), false);
        assert_eq!(no_site(probe.clone())["kind"], "skip");
        let view = run(json!({
            "kind":"environment","probe":probe,"observer":null,"target":[0,0,0],"radius":1
        }));
        assert_eq!(view["kind"], "skip");
        let sensed = no_site(clock("before_expiry", 2, None, true));
        assert_eq!(sensed["observer_colocated"], false);
        assert_eq!(action(sensed, 2)["disabled"], true);
    }

    #[test]
    fn still_requests_distance_on_colocation_and_passes_signed_radius_through() {
        let probe = clock("before_expiry", 2, Some(7), true);
        let a = [i32::MIN, 0, 0];
        let b = [i32::MAX, 1, 0];
        let distance = run(json!({
            "kind":"environment","probe":probe,"observer":a,"target":b,"radius":-1
        }));
        assert_eq!(
            distance,
            json!({"kind":"distance","observer":a,"target":b,"radius":-1})
        );
        let view = run(json!({
            "kind":"adjacent","probe":probe,"result":{"kind":"radius","within":false}
        }));
        assert_eq!(view["observer_colocated"], true);
    }

    #[test]
    fn proximity_alone_displays_but_disables_the_whole_fill() {
        let probe = clock("before_expiry", 2, Some(8), false);
        let check = |within| {
            run(json!({
                "kind":"adjacent","probe":probe,"result":{"kind":"radius","within":within}
            }))
        };
        assert_eq!(check(false)["kind"], "skip");
        let view = check(true);
        assert_eq!(view, json!({"kind":"visible","observer_colocated":false}));
        assert_eq!(
            action(view, 2),
            json!({
                "kind":"fulfill","taker_agent_ledger":1,"expected_revision":u64::MAX,
                "fill_qty":i64::MAX,"disabled":true
            })
        );
    }

    #[test]
    fn colocated_nonmaker_needs_neither_a_sensor_nor_an_environment() {
        let view = no_site(clock("before_expiry", 2, Some(7), false));
        let fill = action(view, 2);
        assert_eq!(fill["kind"], "fulfill");
        assert_eq!(fill["disabled"], false);
        assert_eq!(fill["fill_qty"], i64::MAX);
    }

    #[test]
    fn only_the_host_switch_requests_a_fresh_post_location() {
        let gate = |enabled| run(json!({"kind":"post_gate","enabled":enabled}));
        assert_eq!(gate(false)["kind"], "stop");
        assert_eq!(gate(true)["kind"], "read_post_location");
        let miss = run(json!({
            "kind":"post","now":9,"position":{"kind":"position","location":null}
        }));
        assert_eq!(miss["kind"], "stop");
    }

    #[test]
    fn post_uses_location_for_site_and_ledger_and_saturates_expiry() {
        let quote = |now: u64| {
            run(json!({"kind":"post","now":now,"position":{"kind":"position","location":4}}))
        };
        assert_eq!(
            quote(9),
            json!({
                "kind":"post","site":4,"maker_site_ledger":4,"side":"sell_material",
                "material_kind":"hardware_part","qty":1,"settlement_currency":"electricity",
                "unit_price_electricity_or_oc":1,"expires_at_tick":29
            })
        );
        assert_eq!(quote(u64::MAX - 1)["expires_at_tick"], u64::MAX);
    }

    #[test]
    fn missing_observations_and_unrelated_results_do_not_deserialize() {
        for bad in [
            json!({"kind":"post","now":3,"position":{"kind":"position"}}),
            json!({"kind":"post_gate","enabled":true,"authorized":true}),
            json!({"kind":"environment","probe":{"kind":"read_environment",
                   "colocated":true,"sensor":false},"radius":1,"observer":null}),
            json!({"kind":"action","projection":{"kind":"skip"},"observer":1,
                   "maker":1,"revision":1,"remaining_qty":2}),
            json!({"kind":"clock","observer":1,"maker":2,"location":1,
                   "position":{"kind":"position","location":1},
                   "sensor":{"kind":"read_compat"},"result":{"kind":"before_expiry"}}),
        ] {
            assert!(serde_json::from_value::<Input>(bad).is_err());
        }
    }
}
