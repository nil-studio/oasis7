//! Shared private observation probes. Pin one observer and world snapshot.
//! Keys intern whole raw strings, without trimming or hashing. The host owns
//! registry decoding, grants, exact map order, lookup charges and effects.
//! Neither visibility nor an active sensor authorizes a transfer.
//!
//! Each projection first opens its own spatial registry. Decode failure
//! there returns the native empty view. The sensor query does its own read:
//! walk native sensors first, then only on exhaustion or decode failure
//! try the compatibility registry (nonempty JSON, then CBOR). Decode the
//! entire original registry before visiting any slots. On missing, empty
//! or undecodable compatibility data end its scan with a null row. A page,
//! payment or invocation failure always aborts instead.
//!
//! Compat carries raw status including absent-as-null. Project host_target
//! string fields into target_kind and exact ID handles (null for a missing
//! or nonstring field). Bind them to the original slot. Site and grant also
//! serve crisis observer membership, which uses the outer site map key.
//! Only Access from a sensor's site lookup may resume Membership.
//!
//! Location uses world time, independently of a projection's expiry clock.
//! The chunk dimensions match oasis7_domain_types::world_geometry in cm.
//! Distance widens and clamps before comparing the nonnegative radius.
use serde::{Deserialize, Serialize};
use serde_json::Value;

type Key = u64;
type Chunk = [i32; 3];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sensor {
    active: bool,
    owner: Key,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    owner: Key,
    item: String,
    status: Value,
    units: u32,
    #[serde(deserialize_with = "Option::deserialize")]
    target_kind: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    agent: Option<Key>,
    #[serde(deserialize_with = "Option::deserialize")]
    site: Option<Key>,
    #[serde(deserialize_with = "Option::deserialize")]
    factory: Option<Key>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Location {
    location: Key,
    active: bool,
    effective_at: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SiteResult {
    Access { allowed: bool },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Native {
        observer: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Sensor>,
    },
    Compat {
        observer: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Slot>,
    },
    Site {
        observer: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Sensor>,
    },
    Grant {
        observer: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Key>,
    },
    Membership {
        result: SiteResult,
    },
    Factory {
        observer: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        builder: Option<Key>,
    },
    Location {
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Location>,
    },
    Chunk {
        cm: [i64; 3],
    },
    Distance {
        observer: Chunk,
        target: Chunk,
        radius: i32,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    NextNative,
    ReadCompat,
    NextCompat,
    ReadSite { site: Key },
    ReadFactory { factory: Key },
    ReadGrants,
    Access { allowed: bool },
    Sensor { present: bool },
    Position { location: Option<Key> },
    Chunk { value: Chunk },
    Radius { within: bool },
}

fn active(status: &Value) -> bool {
    match status.get("state").and_then(Value::as_str) {
        Some(state) => state == "active",
        None => status.is_null() || status.as_str() == Some("active"),
    }
}

fn matched(found: bool) -> Decision {
    if found {
        Decision::Sensor { present: true }
    } else {
        Decision::NextCompat
    }
}

fn compatible(observer: Key, slot: Slot) -> Decision {
    use self::Decision::*;
    if slot.units == 0 || slot.item != "sensor_pack" || !active(&slot.status) {
        return NextCompat;
    }
    match slot.target_kind.as_deref() {
        Some("agent") => matched(slot.agent == Some(observer)),
        Some("site" | "factory") if slot.owner == observer => matched(true),
        Some("site") => slot.site.map_or(NextCompat, |site| ReadSite { site }),
        Some("factory") => slot.factory.map_or(NextCompat, |factory| ReadFactory { factory }),
        _ => NextCompat,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Native { observer, row } => match row {
            Some(s) if s.active && s.owner == observer => Sensor { present: true },
            Some(_) => NextNative,
            None => ReadCompat,
        },
        I::Compat { observer, row } => match row {
            Some(slot) => compatible(observer, slot),
            None => Sensor { present: false },
        },
        I::Site { observer, row } => match row {
            Some(s) if s.active && s.owner == observer => Access { allowed: true },
            Some(s) if s.active => ReadGrants,
            _ => Access { allowed: false },
        },
        I::Grant { observer, row } => match row {
            Some(id) if id != observer => ReadGrants,
            _ => Access { allowed: row.is_some() },
        },
        I::Membership { result: SiteResult::Access { allowed } } => matched(allowed),
        I::Factory { observer, builder } => matched(builder == Some(observer)),
        I::Location { now, row } => Position {
            location: row.filter(|a| a.active && a.effective_at <= now).map(|a| a.location),
        },
        I::Chunk { cm: [x, y, z] } => Chunk {
            value: [
                x.div_euclid(2_000_000) as i32,
                y.div_euclid(2_000_000) as i32,
                z.div_euclid(1_000_000) as i32,
            ],
        },
        I::Distance { observer, target, radius } => {
            let within = observer.into_iter().zip(target).all(|(a, b)| {
                let distance = (i64::from(a) - i64::from(b)).abs();
                distance.min(i64::from(i32::MAX)) <= i64::from(radius.max(0))
            });
            Radius { within }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Input, decide};
    use serde_json::{Value, json};

    fn run(action: Value) -> Value {
        serde_json::to_value(decide(serde_json::from_value(action).unwrap())).unwrap()
    }

    fn compat(target: &str, owner: u64) -> Value {
        json!({
            "kind":"compat","observer":7,
            "row":{"owner":owner,"item":"sensor_pack","status":null,"units":1,
                   "target_kind":target,"agent":null,"site":null,"factory":null}
        })
    }

    #[test]
    fn only_native_active_owner_stops_before_compatibility_read() {
        for (active, owner) in [(false, 7), (true, 6), (true, 7)] {
            let out = run(json!({
                "kind":"native","observer":7,"row":{"active":active,"owner":owner}
            }));
            assert_eq!(out["kind"], if active && owner == 7 { "sensor" } else { "next_native" });
        }
        let end = run(json!({"kind":"native","observer":7,"row":null}));
        assert_eq!(end["kind"], "read_compat");
        let no = run(json!({"kind":"compat","observer":7,"row":null}));
        assert_eq!(no, json!({"kind":"sensor","present":false}));
    }

    #[test]
    fn legacy_status_accepts_null_string_and_active_state_only() {
        let probe = |status| {
            let mut request = compat("site", 7);
            request["row"]["status"] = status;
            run(request)
        };
        for status in [Value::Null, json!("active"), json!({"state":"active"})] {
            assert_eq!(probe(status)["present"], true);
        }
        for status in [json!("Active"), json!({}), json!({"state":null}), json!(false)] {
            assert_eq!(probe(status)["kind"], "next_compat");
        }
    }

    #[test]
    fn zero_service_and_unrelated_items_never_reach_target() {
        for (key, value) in [("units", json!(0)), ("item", json!("sensor_pack "))] {
            let mut request = compat("site", 7);
            request["row"][key] = value;
            assert_eq!(run(request)["kind"], "next_compat");
        }
    }

    #[test]
    fn agent_target_uses_identity_even_when_slot_owner_differs() {
        let mut request = compat("agent", 7);
        assert_eq!(run(request.clone())["kind"], "next_compat");
        request["row"]["agent"] = json!(7);
        request["row"]["owner"] = json!(9);
        assert_eq!(run(request)["present"], true);
        assert_eq!(run(compat("route", 7))["kind"], "next_compat");
    }

    #[test]
    fn ownership_shortcuts_only_site_and_factory_probes() {
        for kind in ["site", "factory"] {
            assert_eq!(run(compat(kind, 7))["present"], true);
            let mut request = compat(kind, 3);
            assert_eq!(run(request.clone())["kind"], "next_compat");
            request["row"][kind] = json!(0);
            let next = run(request);
            assert_eq!(next["kind"], format!("read_{kind}"));
            assert_eq!(next[kind], 0);
        }
    }

    #[test]
    fn only_active_site_uses_grants_and_exhaustion_continues_scan() {
        let site = |owner: u64, active: bool| {
            run(json!({"kind":"site","observer":7,"row":{"active":active,"owner":owner}}))
        };
        assert_eq!(site(7, false)["allowed"], false);
        assert_eq!(site(7, true)["allowed"], true);
        assert_eq!(site(1, true)["kind"], "read_grants");
        let grant = |row: Option<u64>| run(json!({"kind":"grant","observer":7,"row":row}));
        assert_eq!(grant(Some(1))["kind"], "read_grants");
        let resume = |row| run(json!({"kind":"membership","result":grant(row)}));
        assert_eq!(resume(None)["kind"], "next_compat");
        assert_eq!(resume(Some(7))["present"], true);
    }

    #[test]
    fn factory_uses_builder_without_site_owner_substitution() {
        let check = |builder: Option<u64>| run(json!({"kind":"factory","observer":7,"builder":builder}));
        assert_eq!(check(None)["kind"], "next_compat");
        assert_eq!(check(Some(6))["kind"], "next_compat");
        assert_eq!(check(Some(7))["present"], true);
    }

    #[test]
    fn location_uses_inclusive_world_time() {
        for (now, active, expected) in [(8, true, None), (9, false, None), (9, true, Some(0))] {
            let out = run(json!({
                "kind":"location","now":now,"row":{"location":0,"active":active,"effective_at":9}
            }));
            assert_eq!(out["location"], json!(expected));
        }
    }

    #[test]
    fn negative_centimeters_use_euclidean_chunks() {
        let out = run(json!({"kind":"chunk","cm":[-1,-2000001,1000000]}));
        assert_eq!(out["value"], json!([-1,-2,1]));
    }

    #[test]
    fn radius_covers_diagonals_and_clamps_both_ends() {
        let within = |radius: i32, x: i32, y: i32| {
            run(json!({
                "kind":"distance","observer":[x,0,0],"target":[y,1,1],"radius":radius
            }))["within"] == true
        };
        assert!(within(1, 0, 1));
        assert!(!within(1, 0, 2));
        assert!(!within(i32::MAX - 1, i32::MIN, i32::MAX));
        assert!(within(i32::MAX, i32::MIN, i32::MAX));
        assert_eq!(run(json!({
            "kind":"distance","observer":[2,3,4],"target":[2,3,4],"radius":-1
        }))["within"], true);
    }

    #[test]
    fn no_incomplete_grant_or_missing_row_is_a_negative_answer() {
        for action in [
            json!({"kind":"membership","result":{"kind":"read_grants"}}),
            json!({"kind":"native","observer":7}),
            json!({"kind":"site","observer":1,"row":null,"extra":0}),
        ] {
            assert!(serde_json::from_value::<Input>(action).is_err());
        }
    }
}
