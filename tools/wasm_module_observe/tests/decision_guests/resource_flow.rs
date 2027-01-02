//! Compare the quote and admission cursors over the same merged inputs.
//! Announce a read before supplying its value. Nothing is debited here.
use super::{INPUTS, RESOURCES};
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

    // Invalid second stack. Admission stops before any balance read.
    // Quote stops at the first balance even if a later stack is invalid.
    let inputs = step!(INPUTS, "inputs", {
        "order":"canonical","consume":[{"kind":"ore","amount":2},{"kind":"salt","amount":0}],
        "produce":[{"kind":"bar","amount":2}],
        "profiles":[[{"kind":"ore","amount":3}]]
    });
    let first = &inputs["stacks"][0];
    let second = &inputs["stacks"][1];
    let validate = |stack: &Value| {
        json!({
            "kind":"validate",
            "row":{"text":stack["kind"],"amount":stack["amount"],"more":false}
        })
    };
    let row = validate(first);
    step!(RESOURCES, "next_stack", row);
    let row = validate(second);
    step!(RESOURCES, "invalid_consume", row);
    let read = step!(RESOURCES, "read_balance", {
        "kind":"material","route":"quote","amount":first["amount"]
    });
    let short = step!(RESOURCES, "short_material", {
        "kind":"balance","route":read["route"],"requested":read["requested"],"available":7
    });
    assert_eq!(short["requested"], 8);

    // A separate valid list. The factory ledger has exactly eight units.
    let merged = step!(INPUTS, "inputs", {
        "order":"canonical","consume":[{"kind":"ore","amount":2}],
        "produce":[{"kind":"bar","amount":2}],
        "profiles":[[{"kind":"ore","amount":3}]]
    });
    let only = &merged["stacks"][0];
    assert_eq!(only, first);
    let row = validate(only);
    step!(RESOURCES, "next_stack", row);
    step!(RESOURCES, "begin_balances", {"kind":"validate","row":null});
    for (route, expected) in [("schedule", "check_power"), ("quote", "read_bottlenecks")] {
        let read = step!(RESOURCES, "read_balance", {
            "kind":"material","route":route,"amount":only["amount"]
        });
        let advance = step!(RESOURCES, "next_material", {
            "kind":"balance","route":read["route"],"requested":read["requested"],"available":8
        });
        step!(RESOURCES, expected, {"kind":"material","route":advance["route"],"amount":null});
    }
    let power = step!(RESOURCES, "read_electricity", {"kind":"power","required":4});
    for (available, result) in [(3, "short_power"), (4, "ready")] {
        step!(RESOURCES, result, {
            "kind":"electricity","requested":power["requested"],"available":available
        });
    }
    // Both ledgers are site-bound, so no world fallback delay applies.
    let quote = step!(RESOURCES, "quoted", {"kind":"delay","ticks":0});
    assert_eq!(quote["reason"], "none");
    assert_eq!(calls, 18);
}
