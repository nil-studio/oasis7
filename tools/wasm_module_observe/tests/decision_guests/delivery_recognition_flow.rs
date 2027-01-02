use super::{CHAPTER, COLLAB, CORRIDOR, DELIVERY};
use serde_json::{Value, json};

pub(super) fn check(call: &mut impl FnMut(&str, Value) -> Value) {
    // Two units of the same seven-unit receipt already cover [0, 2).
    let request = call(
        DELIVERY,
        json!({
            "kind":"request","found":true,"start":2,"end":7,
            "electricity":false,"has_event":true
        }),
    );
    assert_eq!(request, json!({"kind":"read_consumed","units":5}));
    let evidence = call(
        DELIVERY,
        json!({"kind":"units","tick":7,"arrived":7,"used":2,"units":request["units"]}),
    );
    assert_eq!(
        evidence,
        json!({"kind":"settle_evidence","tick":7,"next_used":7})
    );
    // Only the proof tick is inside the delivery window. Credit at processing time.
    let window = call(
        CORRIDOR,
        json!({
            "kind":"window","operation":"deliver","tick":evidence["tick"],"grace":2,
            "checkpoint":{"closed":false,"opens":3,"due":6}
        }),
    );
    assert_eq!(window["kind"], "check_range");
    let range = call(
        CORRIDOR,
        json!({"kind":"range","start":2,"end":7,"quantity":8}),
    );
    assert_eq!(range["kind"], "read_range");
    let scan = call(
        CORRIDOR,
        json!({"kind":"scan","start":2,"end":7,"prior":[0,2]}),
    );
    assert_eq!(scan["kind"], "read_range");
    let price = call(
        CORRIDOR,
        json!({"kind":"scan","start":2,"end":7,"prior":null}),
    );
    assert_eq!(price["kind"], "price");
    assert_eq!(price["units"], request["units"]);
    let payment = call(
        CORRIDOR,
        json!({
            "kind":"payment","units":price["units"],"unit_price":5,"unit_collateral":2,
            "tick":evidence["tick"],"held":{"price":30,"collateral":12,"delivered":2,"last":7}
        }),
    );
    assert_eq!(
        payment,
        json!({
            "kind":"deliver","paid":25,"released":10,"price_left":5,
            "collateral_left":2,"delivered":7,"last":7
        })
    );
    let payout = call(
        DELIVERY,
        json!({
            "kind":"payout","paid":payment["paid"],"released":payment["released"],"now":9
        }),
    );
    let expected = json!({"kind":"pay_provider","data":35,"credited_at":9});
    assert_eq!(payout, expected);
    // The checkpoint has one unit left, but this receipt has none.
    let denied = call(
        DELIVERY,
        json!({
            "kind":"units","tick":evidence["tick"],"arrived":7,
            "used":evidence["next_used"],"units":1
        }),
    );
    assert_eq!(denied["kind"], "settled_logistics_receipt_units_exhausted");

    // Final row of the second evidence pass. Recognition only prefills a quote.
    let recognition = call(
        COLLAB,
        json!({
            "kind":"row","category":"co_authored_blueprint_or_corridor_delivery",
            "cursor":{"pass":"public","total":4,"index":3,"corridor":2,"public":0}
        }),
    );
    assert_eq!(recognition["kind"], "recognized");
    assert_eq!(recognition["tier"], "t2_corridor_syndicate");
    let quote = call(COLLAB, json!({"kind":"quote","tier":recognition["tier"]}));
    assert_eq!(
        quote,
        json!({
            "kind":"prefill","code":"prefill.corridor_syndicate.v1",
            "production_bonus_bps":0,"tax_discount_bps":0,
            "governance_voting_bonus_bps":0,"slot_cap_bonus":0
        })
    );
    let monument = call(COLLAB, json!({"kind":"key","receipt":null}));
    assert_eq!(monument["kind"], "save_monument");
    assert_eq!(monument["enters_distributable_estate"], false);
    let end = call(
        CHAPTER,
        json!({"kind":"end","now":payout["credited_at"],"end":9}),
    );
    assert_eq!(end["kind"], "mark_finalized_and_scan_roots");
    let archive = call(
        CHAPTER,
        json!({"kind":"header","season":1,"theme":2,"now":payout["credited_at"]}),
    );
    assert_eq!(
        archive,
        json!({
            "kind":"publish_archive","season_id":1,"chapter_theme_code":2,
            "finalized_at_tick":9,"minted_oc_reward":"0","governance_voting_bonus_bps":0
        })
    );
}
