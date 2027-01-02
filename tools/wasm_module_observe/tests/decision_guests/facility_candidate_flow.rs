//! Two read-only projections of factory.power.thermal.mk1. The first has
//! a pending build but no first product. The second has reached the starter
//! milestone. Host handles bind factory 1, site 2, builder 3 and location 4.
use super::{FACILITY, POWER, PROGRESSION};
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

    let id = "factory.power.thermal.mk1";
    let tags = ["power", "carbon_generator"];
    for pending in [true, false] {
        let quote = step!(FACILITY, "read_generation", {
            "kind":"quote","registered":6,"catalog":6
        });
        let profile = step!(POWER, "profile", {
            "kind":"profile","factory_id":id,"tags":tags
        });
        let plant = step!(FACILITY, "read_built", {"kind":"generation","profile":profile});
        assert_eq!(plant["plant"], "thermal");
        assert_eq!(plant["fuel_kind"], "carbon_fuel");
        step!(FACILITY, "next_build", {"kind":"build","factory":1,"built":false,"row":7});
        let read = step!(FACILITY, "read_progression", {
            "kind":"build","factory":1,"built":false,"row":pending.then_some(1)
        });
        assert_eq!(read["in_flight"], pending);

        // Both snapshots have the starter chain and no frontier offers.
        step!(PROGRESSION, "read_profiles", {
            "kind":"facility","factory_id":id,"tags":tags
        });
        step!(PROGRESSION, "read_assembler", {
            "kind":"profiles","smelter":true,"assembler":null
        });
        let frontier = step!(PROGRESSION, "read_frontier", {
            "kind":"profiles","smelter":true,"assembler":true
        });
        step!(PROGRESSION, "check_legacy_id", {"kind":"frontier","offers":0});
        step!(PROGRESSION, "check_chain", {"kind":"legacy_id","factory_id":id});
        step!(PROGRESSION, "read_milestone", {"kind":"chain","configured":frontier["chain"]});
        if pending {
            step!(PROGRESSION, "read_legacy_factory", {"kind":"milestone","row":null});
            let block = step!(PROGRESSION, "block_legacy", {
                "kind":"factory","target":{"kind":"legacy"},"found":false
            });
            let busy = step!(FACILITY, "occupied", {
                "kind":"progression","built":read["built"],
                "in_flight":read["in_flight"],"result":block
            });
            assert_eq!(busy["unlocked"], false);
            continue;
        }
        let allow = step!(PROGRESSION, "allow", {
            "kind":"milestone","row":{
                "profile_id":"starter-industrial-smelter-to-assembler-v1","profile_revision":1,
                "factory_id":"factory.smelter.mk1","recipe_id":"recipe.smelter.iron_ingot"
            }
        });
        step!(FACILITY, "read_builder", {
            "kind":"progression","built":read["built"],"in_flight":read["in_flight"],"result":allow
        });
        step!(FACILITY, "read_retired", {"kind":"builder","present":true});
        step!(FACILITY, "read_profile", {"kind":"retired","present":false});
        let spec = json!({"factory":1,"tier":2,"slots":1});
        let mut cursor = step!(FACILITY, "next_tag", {"kind":"profile","spec":spec,"row":spec});
        for tag in [" Carbon_Generator ", "POWER"] {
            cursor = step!(FACILITY, "next_tag", {
                "kind":"tag","expected":tags,"mask":cursor["mask"],"row":tag
            });
        }
        step!(FACILITY, "read_power", {
            "kind":"tag","expected":tags,"mask":cursor["mask"],"row":null
        });
        step!(FACILITY, "read_site", {
            "kind":"power","factory":1,
            "row":{"factory":1,"revision":1,"active":true,"amount":6}
        });
        step!(FACILITY, "next_authorized", {
            "kind":"site","site":2,"builder":3,"row":{
                "site":2,"owner":8,"active":true,"chunk_ready":true,"revision":1,"location":"north"
            }
        });
        step!(FACILITY, "read_anchor", {"kind":"authorized","builder":3,"row":3});
        let anchor = json!({"location":4,"active":true,"revision":1,"effective_at":9});
        step!(FACILITY, "read_position", {"kind":"anchor","location":4,"now":9,"row":anchor});
        step!(FACILITY, "check_electricity", {
            "kind":"position","builder":3,"location":4,"now":9,"row":{"agent":3,"anchor":anchor}
        });
        step!(FACILITY, "next_stack", {
            "kind":"electricity","required":quote["cost"],"available":6
        });

        // The agent can afford iron_ingot but lacks the gear ledger entry.
        let iron = step!(FACILITY, "read_balance", {
            "kind":"stack","row":{"material":5,"amount":8}
        });
        step!(FACILITY, "next_stack", {
            "kind":"balance","material":iron["material"],"required":iron["required"],"available":8
        });
        let gear = step!(FACILITY, "read_balance", {
            "kind":"stack","row":{"material":6,"amount":2}
        });
        let short = step!(FACILITY, "short_material", {
            "kind":"balance","material":gear["material"],"required":gear["required"],
            "available":null
        });
        assert_eq!(
            short,
            json!({"kind":"short_material","material":6,"required":2,"available":0})
        );
    }
    assert_eq!(calls, 43);
}
