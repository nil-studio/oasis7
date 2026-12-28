//! Differential compatibility tests for the hand-written LLM payload visitor.
//!
//! Error strings and boundaries below were recorded from the pre-change
//! serde_derive 1.0.229 implementation; no derived mirror remains in scanned Rust.

use super::{FIELD_COUNT, FIELD_NAMES, LlmDecisionPayload};
use serde_json::{Map, Value, json};

#[derive(Clone, Copy)]
enum WrongValue {
    IntegerOne,
    StringBad,
}

impl WrongValue {
    fn value(self) -> Value {
        match self {
            Self::IntegerOne => json!(1),
            Self::StringBad => json!("bad"),
        }
    }
}

struct WrongTypeGroup {
    fields: &'static [&'static str],
    value: WrongValue,
    expected: &'static str,
}

const WRONG_TYPE_GROUPS: &[WrongTypeGroup] = &[
    WrongTypeGroup {
        fields: &[
            "decision",
            "to",
            "from",
            "from_owner",
            "to_owner",
            "kind",
            "buyer",
            "seller",
            "side",
            "owner",
            "location_id",
            "factory_id",
            "factory_kind",
            "facility_id",
            "target_id",
            "blocker_type",
            "recipe_id",
            "publisher",
            "installer",
            "bidder",
            "module_id",
            "module_version",
            "install_target_type",
            "install_target_location_id",
            "manifest_path",
            "wasm_hash",
            "wasm_bytes_hex",
            "price_kind",
            "actor",
            "declarer",
            "subject",
            "object",
            "schema_id",
            "claim",
            "challenger",
            "reason",
            "adjudicator",
            "adjudication",
            "notes",
            "relation_kind",
            "proposer_agent_id",
            "alliance_id",
            "member_agent_id",
            "charter",
            "initiator_agent_id",
            "war_id",
            "aggressor_alliance_id",
            "defender_alliance_id",
            "objective",
            "proposal_key",
            "title",
            "description",
            "voter_agent_id",
            "option",
            "resolver_agent_id",
            "crisis_id",
            "strategy",
            "operator_agent_id",
            "target_agent_id",
            "track",
            "achievement_id",
            "creator_agent_id",
            "contract_id",
            "counterparty_agent_id",
            "settlement_kind",
            "accepter_agent_id",
        ],
        value: WrongValue::IntegerOne,
        expected: "invalid type: integer `1`, expected a string",
    },
    WrongTypeGroup {
        fields: &[
            "max_amount",
            "amount",
            "price_per_pu",
            "limit_price_per_pu",
            "compound_mass_g",
            "batches",
            "price_amount",
            "confidence_ppm",
            "weight_bps",
            "points",
            "settlement_amount",
            "reputation_stake",
        ],
        value: WrongValue::StringBad,
        expected: "invalid type: string \"bad\", expected i64",
    },
    WrongTypeGroup {
        fields: &[
            "ticks",
            "order_id",
            "bid_order_id",
            "ttl_ticks",
            "fact_id",
            "voting_window_ticks",
            "quorum_weight",
            "expires_at",
        ],
        value: WrongValue::StringBad,
        expected: "invalid type: string \"bad\", expected u64",
    },
    WrongTypeGroup {
        fields: &["intensity", "weight"],
        value: WrongValue::StringBad,
        expected: "invalid type: string \"bad\", expected u32",
    },
    WrongTypeGroup {
        fields: &["pass_threshold_bps"],
        value: WrongValue::StringBad,
        expected: "invalid type: string \"bad\", expected u16",
    },
    WrongTypeGroup {
        fields: &["activate", "success"],
        value: WrongValue::StringBad,
        expected: "invalid type: string \"bad\", expected a boolean",
    },
    WrongTypeGroup {
        fields: &[
            "evidence_event_ids",
            "backing_fact_ids",
            "members",
            "options",
        ],
        value: WrongValue::StringBad,
        expected: "invalid type: string \"bad\", expected a sequence",
    },
    WrongTypeGroup {
        fields: &["source_files"],
        value: WrongValue::StringBad,
        expected: "invalid type: string \"bad\", expected a map",
    },
    WrongTypeGroup {
        fields: &["action_kind", "base_cost_class", "base_risk_class"],
        value: WrongValue::IntegerOne,
        expected: "invalid type: integer `1`, expected string or map",
    },
    WrongTypeGroup {
        fields: &["stake"],
        value: WrongValue::IntegerOne,
        expected: "invalid type: integer `1`, expected struct LlmSocialStakePayload",
    },
];

fn parse_value(value: Value) -> Result<LlmDecisionPayload, String> {
    serde_json::from_value(value).map_err(|error| error.to_string())
}

fn empty_sequence() -> Vec<Value> {
    let mut values = vec![json!("wait")];
    values.extend((1..FIELD_COUNT).map(|_| Value::Null));
    values
}

#[test]
fn every_map_and_sequence_field_matches_legacy_wrong_type_oracle() {
    let mut tested = 0;
    for group in WRONG_TYPE_GROUPS {
        for &field in group.fields {
            assert!(FIELD_NAMES.contains(&field), "unknown test field {field}");
            let bad_value = group.value.value();
            let mut object = Map::new();
            object.insert("decision".into(), json!("wait"));
            object.insert(field.into(), bad_value.clone());
            assert_eq!(
                parse_value(Value::Object(object)).unwrap_err(),
                group.expected,
                "map field {field}",
            );

            let index = FIELD_NAMES
                .iter()
                .position(|name| *name == field)
                .expect("field name has source-order index");
            let mut sequence = empty_sequence();
            sequence[index] = bad_value;
            assert_eq!(
                parse_value(Value::Array(sequence)).unwrap_err(),
                group.expected,
                "sequence field {field} at index {index}",
            );
            tested += 1;
        }
    }
    assert_eq!(tested, FIELD_COUNT - 1);
}

#[test]
fn explicit_null_is_seen_before_duplicate_value_for_every_optional_field() {
    let mut tested = 0;
    for group in WRONG_TYPE_GROUPS {
        for &field in group.fields {
            if field == "decision" {
                continue;
            }
            let key = serde_json::to_string(field).unwrap();
            let input = format!("{{\"decision\":\"wait\",{key}:null,{key}:\"bad\"}}");
            let error = serde_json::from_str::<LlmDecisionPayload>(&input)
                .unwrap_err()
                .to_string();
            assert!(
                error.starts_with(&format!("duplicate field `{field}`")),
                "{error}"
            );
            tested += 1;
        }
    }
    let input = r#"{"decision":"wait","action":null,"action":"bad"}"#;
    let error = serde_json::from_str::<LlmDecisionPayload>(input)
        .unwrap_err()
        .to_string();
    assert!(error.starts_with("duplicate field `action`"), "{error}");
    assert_eq!(tested + 1, FIELD_COUNT - 1);
}
