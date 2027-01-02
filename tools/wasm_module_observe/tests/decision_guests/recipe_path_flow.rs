//! One recipe plus a maintenance sink, two paid path rows and one shared
//! route. Handles 6 and 7 represent outer keys in native sort order. The
//! host supplies ledger 4 and binds the normalized key "ore" to material 9.
use super::{INPUTS, PATHS};
use serde_json::{Value, json};

fn key(row: &Value) -> &str {
    let start = row["start"].as_u64().unwrap() as usize;
    let end = row["end"].as_u64().unwrap() as usize;
    &row["text"].as_str().unwrap()[start..end]
}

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

    let inputs = step!(INPUTS, "inputs", {
        "order":"first_seen","consume":[{"kind":" Ore ","amount":3}],
        "produce":[{"kind":"bar","amount":1}],
        "profiles":[[{"kind":"ore","amount":2}]]
    });
    let stacks = inputs["stacks"].as_array().unwrap();
    assert_eq!(stacks.len(), 2);
    step!(PATHS, "reserve", {"kind":"start","paths":2});
    let mut requested = json!(0);
    for (raw, stack) in stacks.iter().enumerate() {
        let part = step!(PATHS, "folded", {"kind":"normalize","text":stack["kind"]});
        let material = key(&part);
        assert_eq!(material, "ore");
        step!(PATHS, "read_requirement", {"kind":"stack","bytes":material.len()});
        let merge = step!(PATHS, "required", {
            "kind":"merge","raw":raw,"prior":requested,"amount":stack["amount"]
        });
        requested = merge["requested"].clone();
    }
    assert_eq!(requested, 5);

    let mut rows = Vec::new();
    let mut previous = Value::Null;
    let mut seen = false;
    let mut extra = false;
    let mut unseen = 1;
    for (path, available) in [(6, 2), (7, 5)] {
        let read = step!(PATHS, "read_path", {
            "kind":"path","path":path,"previous":previous
        });
        assert_eq!(read["path"], path);
        previous = read["path"].clone();
        let target = step!(PATHS, "read_material", {
            "kind":"target","path":previous,"ledger":4,"to":4
        });
        let folded = step!(PATHS, "folded", {"kind":"normalize","text":"ORE"});
        assert_eq!(key(&folded), "ore");
        let lookup = step!(PATHS, "read_remaining", {
            "kind":"material","path":target["path"],"material":9,
            "requested":requested,"settled":5
        });
        let row = step!(PATHS, "accepted", {
            "kind":"remaining","binding":lookup["binding"],"available":available,"submitted":1
        });
        assert_eq!(row["scan_routes"], true);
        assert_eq!(row["material"], 9);
        assert_eq!(row["requested"], requested);
        let route = step!(PATHS, "marked", {
            "kind":"route","extra":extra,"unseen":unseen,"seen":seen
        });
        assert_eq!(route["mark"], !seen);
        seen |= route["mark"].as_bool().unwrap();
        extra = route["extra"].as_bool().unwrap();
        unseen = route["unseen"].as_u64().unwrap();
        rows.push(row);
    }
    step!(PATHS, "sort_groups", {"kind":"routes","extra":extra,"unseen":unseen});

    let mut total = json!(0);
    for row in &rows {
        let sum = step!(PATHS, "summed", {
            "kind":"sum","material":row["material"],"total":total,"available":row["available"]
        });
        total = sum["total"].clone();
    }
    assert_eq!(total, 7);
    let group = step!(PATHS, "distribute", {
        "kind":"group","material":rows[0]["material"],"requested":rows[0]["requested"],
        "total":total
    });
    let mut remaining = group["remaining"].clone();
    let mut plan = Vec::new();
    for row in rows {
        let debit = step!(PATHS, "allocated", {
            "kind":"allocate","path":row["path"],"available":row["available"],
            "remaining":remaining
        });
        remaining = debit["remaining"].clone();
        plan.push(debit);
    }
    let expected = json!([
        {"kind":"allocated","path":6,"amount":2,"residual":0,"remaining":3},
        {"kind":"allocated","path":7,"amount":3,"residual":2,"remaining":0}
    ]);
    assert_eq!(Value::Array(plan), expected);
    assert_eq!(calls, 26);
}
