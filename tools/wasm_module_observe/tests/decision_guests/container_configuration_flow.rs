//! Two independent commands for factory 8 with one held output. The host
//! fixture supplies the paid authority result and successive event IDs.
//! Neither original actions nor registry writes are published here.
use super::{BUFFER, CONFIGURE, CONTAINER, MOUNT};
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

    for (spec, limit) in [(11, 0), (12, 4)] {
        let dispatch = step!(CONFIGURE, "read_target", {
            "kind":"dispatch","operator_exists":true,"command":"configure"
        });
        step!(MOUNT, "read_retirement", {"kind":"target","class":dispatch["class"]});
        step!(MOUNT, "read_target_factory", {"kind":"retirement","retired":false});
        let probe = step!(MOUNT, "resolve_factory_ledger", {
            "kind":"target_factory","exists":true
        });
        step!(CONFIGURE, "resolve_authority", {"kind":"target","result":probe});
        step!(CONFIGURE, "read_factory_id", {"kind":"authority","authorized":true});
        step!(CONFIGURE, "read_registry", {
            "kind":"factory","chunk":"factory-a","last":true,"slots":1
        });
        let update = step!(CONFIGURE, "replace", {
            "kind":"registry","decoded":true,"factory":8,"spec":spec
        });
        assert_eq!(update["spec"], spec);
        let scan = step!(CONFIGURE, "scan_jobs", {
            "kind":"installed","factory":update["factory"],"event":17
        });
        let held = step!(BUFFER, "include_job", {
            "kind":"jobs","factory":scan["factory"],"any":false,"row":[5,8]
        });
        step!(BUFFER, "read_builder", {
            "kind":"jobs","factory":scan["factory"],"any":true,"row":null
        });
        step!(BUFFER, "use_builder", {"kind":"builder","builder":6});
        let retry = step!(BUFFER, "container", {
            "kind":"next","released":false,"job":held["job"]
        });

        step!(CONTAINER, "read_spec", {"kind":"registry","decoded":true});
        step!(CONTAINER, "read_factory", {"kind":"spec","found":true});
        step!(CONTAINER, "scan_plan", {"kind":"factory","found":true});
        let units = step!(CONTAINER, "read_aggregate", {
            "kind":"stack","planned":true,"amount":4,"blank":false
        });
        let plan = step!(CONTAINER, "store", {
            "kind":"add","prior":0,"units":units["units"]
        });
        step!(CONTAINER, "scan_pending", {"kind":"plans","empty":false});
        step!(CONTAINER, "scan_tracked", {"kind":"pending_end","mode":retry["mode"]});
        let amounts = json!({"settled":0,"reserved":0,"planned":plan["total"]});
        let count = step!(CONTAINER, "counted", {
            "kind":"count","distinct":0,"amounts":amounts
        });
        let cap = step!(CONTAINER, "read_amounts", {"kind":"capacity","limit":limit});
        let expected = if limit == 0 { "full" } else { "skip" };
        let checked = step!(CONTAINER, expected, {
            "kind":"check","key":3,"amounts":amounts,"limit":cap["limit"],
            "distinct":count["distinct"],"slots":1
        });
        if limit == 0 {
            assert_eq!(checked["shortfall_capacity"], 4);
            step!(BUFFER, "next_job", {
                "kind":"capacity","mode":retry["mode"],"result":checked
            });
            let done = step!(BUFFER, "done", {"kind":"next","released":false,"job":null});
            let end = step!(CONFIGURE, "finalize", {
                "kind":"drain","configuration":scan["configuration"],"result":done
            });
            assert_eq!(end["event"], 17);
            continue;
        }
        let fits = step!(CONTAINER, "fits", {
            "kind":"slots","distinct":count["distinct"],"slots":1
        });
        step!(BUFFER, "aggregate_held", {
            "kind":"capacity","mode":retry["mode"],"result":fits
        });
        let delta = step!(BUFFER, "read_total", {
            "kind":"stack","batch":"release","row":{"key":3,"amount":4},"blank":false
        });
        let sum = step!(BUFFER, "store", {
            "kind":"add","batch":"release","row":delta["row"],"prior":0
        });
        step!(BUFFER, "preflight", {"kind":"end","batch":"release","empty":false});
        let source = step!(BUFFER, "read_buffer", {"kind":"check","row":sum["row"]});
        let dest = step!(BUFFER, "read_destination", {
            "kind":"buffer","row":source["row"],"available":4
        });
        step!(BUFFER, "next_key", {"kind":"destination","row":dest["row"],"before":0});
        step!(BUFFER, "start_transfers", {"kind":"check","row":null});
        let transfer = step!(BUFFER, "move", {
            "kind":"transfer","batch":"release","job":retry["job"],"row":sum["row"]
        });
        assert_eq!(transfer["row"]["amount"], 4);
        let remove = step!(BUFFER, "remove", {
            "kind":"transfer","batch":"release","job":transfer["job"],"row":null
        });
        assert_eq!(remove["job"], 5);
        let publish = step!(BUFFER, "publish_registry", {
            "kind":"next","released":true,"job":null
        });
        step!(CONFIGURE, "append_release_registry", {
            "kind":"drain","configuration":scan["configuration"],"result":publish
        });
        let end = step!(CONFIGURE, "finalize", {"kind":"released","event":19});
        assert_eq!(end["event"], 19);
    }
    step!(CONFIGURE, "reject_zero_slots", {
        "kind":"factory","chunk":"factory-a","last":true,"slots":0
    });
    assert_eq!(calls, 64);
}
