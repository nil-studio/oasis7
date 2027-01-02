//! The observer fixture keeps the paid snapshot and exact key handles.
//! Repeat with a native sensor. A forecast must still show the original
//! modifier, and an active endpoint match takes precedence over the sensor.
use super::{CRISIS, FORECAST, HANDOFF, SPATIAL};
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

    for mounted in [false, true] {
        step!(FORECAST, "read_sensor", {"kind":"registry","decoded":true});
        let probe = if mounted {
            step!(SPATIAL, "sensor", {
                "kind":"native","observer":1,"row":{"active":true,"owner":1}
            })
        } else {
            step!(SPATIAL, "read_compat", {"kind":"native","observer":1,"row":null});
            step!(SPATIAL, "sensor", {"kind":"compat","observer":1,"row":null})
        };
        let sensor = step!(FORECAST, "read_position", {"kind":"sensor","result":probe});
        assert_eq!(sensor["sensor"], mounted);
        let position = step!(SPATIAL, "position", {
            "kind":"location","now":9,"row":{"active":true,"effective_at":8,"location":4}
        });
        let cell = step!(FORECAST, "read_cell", {"kind":"location","result":position});
        let chunk = step!(SPATIAL, "chunk", {"kind":"chunk","cm":[0,0,0]});
        let sites = step!(FORECAST, "scan_sites", {"kind":"cell","chunk":chunk["value"]});
        step!(SPATIAL, "read_grants", {
            "kind":"site","observer":1,"row":{"active":true,"owner":2}
        });
        let grant = step!(SPATIAL, "access", {"kind":"grant","observer":1,"row":1});
        let site = step!(FORECAST, "keep_site", {
            "kind":"site","site":7,"location":5,"result":grant
        });
        step!(FORECAST, "keep_location", {
            "kind":"site_location","seen":site["location"] == cell["location"]
        });
        step!(FORECAST, "scan_environments", {"kind":"sites_end"});
        // A different site shares the granted location and adds a chunk.
        step!(FORECAST, "check_location", {"kind":"environment","site_seen":site["site"] == 8});
        step!(FORECAST, "check_chunk", {"kind":"location_match","seen":site["location"] == 5});
        let added = json!([3, 0, 0]);
        step!(FORECAST, "keep_chunk", {"kind":"chunk_match","seen":sites["chunk"] == added});
        step!(FORECAST, "read_agent_parts", {"kind":"environments_end"});
        let agent = step!(FORECAST, "total", {"kind":"parts","prior":0,"balance":1});
        let total = step!(FORECAST, "total", {"kind":"parts","prior":agent["parts"],"balance":2});
        let stock = step!(FORECAST, "scan_crises", {
            "kind":"electricity","parts":total["parts"],"available":8
        });
        assert_eq!(stock["parts"], 3);
        let modifier = json!({
            "route_loss_multiplier_bps":16000,"route_loss_surcharge_bps_per_km":75,
            "power_attenuation_bps":4500,"ambient_wear_multiplier_bps":17500
        });
        for (case, from, until, severity) in [(0, 11, 15, 3), (1, 8, 13, 2), (2, 8, 13, 4)] {
            let tick = step!(CRISIS, "project", {
                "kind":"tick","window":{"forecast":6,"from":from,"until":until},
                "status":"pending_forecast","now":9,"modifier":modifier
            });
            assert_eq!(tick["effective"] == modifier, case != 0);
            let (anchor, next) = if case == 0 {
                ("chunk", "scan_chunks")
            } else {
                ("logistics_edge", "read_route")
            };
            let phase = step!(FORECAST, next, {"kind":"phase","result":tick,"anchor":anchor});
            let radius = match case {
                0 => {
                    let far = step!(SPATIAL, "radius", {
                        "kind":"distance","observer":sites["chunk"],"target":[4,0,0],"radius":1
                    });
                    step!(FORECAST, "next_chunk", {"kind":"distance","result":far});
                    let near = step!(SPATIAL, "radius", {
                        "kind":"distance","observer":added,"target":[4,0,0],"radius":1
                    });
                    step!(FORECAST, "radius", {"kind":"distance","result":near})
                }
                1 => {
                    let from = step!(FORECAST, "resolve", {"kind":"route","found":true});
                    let world = step!(HANDOFF, "unconfigured", {
                        "kind":"ledger","ledger":"world","reserved_site":false
                    });
                    let to = step!(FORECAST, "resolve", {
                        "kind":"endpoint","side":from["side"],"result":world
                    });
                    assert_eq!(to["side"], "to");
                    step!(HANDOFF, "read_agent", {
                        "kind":"ledger","ledger":"agent","reserved_site":false
                    });
                    let check = step!(HANDOFF, "check_anchors", {
                        "kind":"agent","expected":2,"now":9,"row":{
                            "id":2,"revision":1,"active":true,"effective_at":8,
                            "location":{"raw":5,"trimmed_bytes":1}
                        }
                    });
                    let active = step!(HANDOFF, "active", {
                        "kind":"anchors","scope":check["scope"],"empty":true
                    });
                    let endpoint = step!(FORECAST, "check_endpoint", {
                        "kind":"endpoint","side":to["side"],"result":active
                    });
                    let location = &endpoint["location"];
                    let found = *location == cell["location"] || *location == site["location"];
                    step!(FORECAST, "radius", {
                        "kind":"contains","side":endpoint["side"],"found":found
                    })
                }
                _ => step!(FORECAST, "radius", {"kind":"route","found":false}),
            };
            let skip = case == 2 && !mounted;
            let expected = if skip { "skip" } else { "visible" };
            let view = step!(FORECAST, expected, {
                "kind":"visibility","base":radius["base"],"sensor":sensor["sensor"]
            });
            if skip {
                continue;
            }
            let row = step!(FORECAST, "emit", {
                "kind":"project","phase":phase["phase"],"lead":phase["lead"],
                "source":view["source"],"modifier":modifier,"from":from,"until":until,
                "severity":severity,"parts":stock["parts"],"electricity":stock["electricity"]
            });
            assert_eq!(row["current_tick_inflicts_loss"], case != 0);
            assert_eq!(row["remaining_lead_ticks"], if case == 0 { 2 } else { 0 });
            assert_eq!(row["future_or_active_modifier"], modifier);
            let advice = &row["local_stop_loss_preflight"];
            assert_eq!(advice["covers_impact_window"], case == 0);
            let (source, action) = match case {
                0 => (
                    "base_observation_radius",
                    "local_reserve_sufficient_hold_or_reroute",
                ),
                1 => (
                    "base_observation_radius",
                    "preserve_safety_electricity_margin_or_reroute",
                ),
                _ => (
                    "mounted_sensor_pack",
                    "stock_hardware_part_at_site_or_micro_depot",
                ),
            };
            assert_eq!(row["visibility_source"], source);
            assert_eq!(advice["recommended_action"], action);
        }
    }
    assert_eq!(calls, 88);
}
