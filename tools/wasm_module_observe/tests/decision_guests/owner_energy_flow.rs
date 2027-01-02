//! Read-only projection at one fixed point. The profile and spatial
//! discount come from their real guests. There is no settlement request.
use super::{ATTENUATE, ENERGY, POWER};
use serde_json::{Value, json};

pub(super) fn check(mut call: impl FnMut(&str, Value) -> Value) {
    let mut calls = 0;
    macro_rules! step {
        ($id:ident, $kind:expr, $action:tt) => {{
            let result = call($id, json!($action));
            assert_eq!(result["kind"], $kind, "{}: {}", $id, result);
            calls += 1;
            result
        }};
    }

    let mut totals = json!({"plants":0,"stalled":0,"miners":0,"gross":0,"demand":0});
    for (id, status, expected) in [
        ("factory.miner.mk1", "blocked", "not_power_plant"),
        ("factory.power.thermal.mk1", "paused", "profile"),
        ("factory.power.thermal.mk1", "idle", "profile"),
    ] {
        let factory = step!(ENERGY, "read_spec", {
            "kind":"factory","totals":totals,"owner":1,"builder":1,
            "durability_ppm":300,"status":status
        });
        let spec = step!(ENERGY, "read_profile", {
            "kind":"spec","totals":factory["totals"],"operational":factory["operational"],
            "factory_id":id,"tags":[]
        });
        let profile = step!(POWER, expected, {
            "kind":"profile","factory_id":id,"tags":[]
        });
        let probe = if expected == "profile" {
            "read_fuel"
        } else {
            "next_factory"
        };
        let plant = step!(ENERGY, probe, {
            "kind":"generator","totals":spec["totals"],"operational":spec["operational"],
            "profile":profile
        });
        if probe == "next_factory" {
            totals = plant["totals"].clone();
            continue;
        }
        let next = if status == "paused" {
            "next_factory"
        } else {
            "read_output"
        };
        let fuel = step!(ENERGY, next, {
            "kind":"fuel","totals":plant["totals"],"operational":plant["operational"],"available":1
        });
        totals = fuel["totals"].clone();
        if next == "read_output" {
            step!(ATTENUATE, "read_site", {"kind":"gross","gross":fuel["gross"]});
            let result = step!(ATTENUATE, "output", {
                "kind":"page","gross":fuel["gross"],"site":[0,0,0],"now":9,
                "remaining":1,"peak_bps":0,"rows":[{
                    "chunk":[0,0,0],"status":"active","forecast_tick":1,
                    "active_from_tick":5,"active_until_tick":10,"power_attenuation_bps":2500
                }]
            });
            assert_eq!(result["amount"], 18);
            let added = step!(ENERGY, "next_factory", {
                "kind":"add","totals":totals,"result":result
            });
            totals = added["totals"].clone();
        }
    }
    assert_eq!(
        totals,
        json!({"plants":1,"stalled":1,"miners":1,"gross":18,"demand":0})
    );
    let jobs = [(Some(2), 1, 100, 0), (Some(1), 2, 9, 5), (None, 1, 26, 18)];
    for (payer, requester, power, demand) in jobs {
        let job = step!(ENERGY, "next_job", {
            "kind":"job","totals":totals,"owner":1,"requester":requester,
            "power_owner":payer,"duration_ticks":2,"power_required":power
        });
        totals = job["totals"].clone();
        assert_eq!(totals["demand"], demand);
        let view = step!(ENERGY, "projection", {"kind":"finish","totals":totals});
        assert_eq!(view["net_electricity_per_tick"], 18 - demand);
        assert_eq!(view["positive_net_self_sustaining"], demand < 18);
    }
    assert_eq!(calls, 23);
}
