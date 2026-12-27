//! Independent legacy JSON oracles. No generated constructions or reader are
//! used to produce the expected value/error. Also reusable by feature fixtures.
use crate::rules::{RuleDecision, decode_rule_decision_value};
use serde_json::{Value, json};
use std::collections::BTreeSet;

const LEGACY: &str = include_str!(
    "../../../oasis7_agent_api/src/world_action/test_data/action_serde_legacy_v1/action-all-variants-v1.json"
);
const OPTIONAL: &str = include_str!(
    "../../../oasis7_agent_api/src/world_action/test_data/action_serde_legacy_v1/action-optional-present-v1.json"
);
const ROTATIONS: &str = include_str!(
    "../../../oasis7_agent_api/src/world_action/test_data/action_serde_v2_rotation.json"
);
const FAMILIES: &[&str] = &[
    include_str!("../../../../fixtures/action_serde_v2/world_rule_direct.json"),
    include_str!("../../../../fixtures/action_serde_v2/world_rule_services_organizations.json"),
    include_str!("../../../../fixtures/action_serde_v2/world_rule_industry_starter.json"),
    include_str!("../../../../fixtures/action_serde_v2/action_module_resource_economy.json"),
];

fn paired(label: &str, source: Value) -> Result<RuleDecision, String> {
    let before = source.clone();
    let old = serde_json::from_value::<RuleDecision>(source.clone());
    let new = decode_rule_decision_value(&source);
    assert_eq!(source, before, "source modified: {label}");
    match (old, new) {
        (Ok(expected), Ok(actual)) => {
            assert_eq!(actual, expected, "typed value: {label}");
            // PartialEq alone can equate floating negative zero with zero. The
            // actual typed serializer independently retains that distinction.
            assert_eq!(
                serde_json::to_string(&actual).unwrap(),
                serde_json::to_string(&expected).unwrap(),
                "serialized representation: {label}"
            );
            Ok(actual)
        }
        (Err(expected), Err(actual)) => {
            assert_eq!(actual.to_string(), expected.to_string(), "detail: {label}");
            assert_eq!(actual.classify(), expected.classify(), "class: {label}");
            assert_eq!(
                (actual.line(), actual.column()),
                (expected.line(), expected.column()),
                "location: {label}"
            );
            Err(expected.to_string())
        }
        (expected, actual) => {
            panic!("success-domain mismatch {label}: old={expected:?}, new={actual:?}")
        }
    }
}

fn decision(action: Value) -> Value {
    json!({"action_id": 7, "verdict": "modify", "override_action": action})
}

fn actions() -> Vec<Value> {
    let mut values: Vec<Value> = serde_json::from_str(LEGACY).unwrap();
    assert_eq!(values.len(), 90);
    let rotations: Value = serde_json::from_str(ROTATIONS).unwrap();
    for sample in rotations["samples"].as_array().unwrap() {
        values.push(serde_json::from_str(sample["wire_json"].as_str().unwrap()).unwrap());
    }
    assert_eq!(values.len(), 92);
    let tags: BTreeSet<_> = values.iter().map(|a| a["type"].as_str().unwrap()).collect();
    assert_eq!(
        tags.len(),
        92,
        "legacy producer plus independent rotation oracle"
    );
    values
}

#[derive(Clone, Debug)]
enum JsonPathPart {
    Key(String),
    Index(usize),
}

// Shape discovery uses only the historical JSON DTO. Sorted object keys make
// the capped selection deterministic even when preserve_order changes Map.
// At most 92 * 64 * 10 = 58,880 paired cases, with path depth <= 8.
fn mutation_paths(source: &Value) -> Vec<Vec<JsonPathPart>> {
    fn visit(value: &Value, path: &mut Vec<JsonPathPart>, out: &mut Vec<Vec<JsonPathPart>>) {
        if out.len() == 64 {
            return;
        }
        out.push(path.clone());
        if path.len() == 8 {
            return;
        }
        match value {
            Value::Array(values) => {
                for (index, value) in values.iter().enumerate() {
                    if out.len() == 64 {
                        break;
                    }
                    path.push(JsonPathPart::Index(index));
                    visit(value, path, out);
                    path.pop();
                }
            }
            Value::Object(fields) => {
                let mut keys: Vec<_> = fields.keys().collect();
                keys.sort();
                for key in keys {
                    if out.len() == 64 {
                        break;
                    }
                    path.push(JsonPathPart::Key(key.clone()));
                    visit(&fields[key], path, out);
                    path.pop();
                }
            }
            _ => {}
        }
    }
    let mut paths = Vec::new();
    visit(source, &mut Vec::new(), &mut paths);
    assert!(!paths.is_empty() && paths.len() <= 64);
    paths
}

fn shape_mutations(tag: &str, source: &Value) -> usize {
    let replacements = [
        ("null", Value::Null),
        ("bool", json!(false)),
        ("zero", json!(0)),
        ("negative", json!(-1)),
        ("fraction", json!(0.5)),
        ("empty-string", json!("")),
        ("empty-array", json!([])),
        ("one-array", json!([0])),
        ("empty-map", json!({})),
        ("one-map", json!({"x":0})),
    ];
    let paths = mutation_paths(source);
    for path in &paths {
        for (name, replacement) in &replacements {
            let mut action = source.clone();
            let mut node = &mut action;
            for part in path {
                node = match part {
                    JsonPathPart::Key(key) => node.as_object_mut().unwrap().get_mut(key).unwrap(),
                    JsonPathPart::Index(index) => &mut node.as_array_mut().unwrap()[*index],
                };
            }
            *node = replacement.clone();
            // Even an identical replacement is tested. Accept/reject is never
            // inferred from the mutation kind or from the destination schema.
            let _ = paired(
                &format!("shape/{tag}/path={path:?}/mutation={name}"),
                decision(action),
            );
        }
    }
    paths.len() * replacements.len()
}

#[test]
fn rule_value_all_92_actions_and_nested_legacy_families() {
    let mut mutation_count = 0;
    for action in actions() {
        let tag = action["type"].as_str().unwrap().to_owned();
        paired(&format!("all92/{tag}"), decision(action.clone())).unwrap();
        mutation_count += shape_mutations(&tag, &action);
    }
    assert!((92 * 10..=92 * 64 * 10).contains(&mutation_count));
    eprintln!("rule Action fixture shape mutations executed={mutation_count} cap=58880 depth=8");
    let optional: Vec<Value> = serde_json::from_str(OPTIONAL).unwrap();
    assert_eq!(optional.len(), 4);
    for (n, action) in optional.into_iter().enumerate() {
        paired(&format!("optional-present/{n}"), decision(action)).unwrap();
    }
    for (family, document) in FAMILIES.iter().enumerate() {
        let document: Value = serde_json::from_str(document).unwrap();
        let samples = document["samples"].as_array().unwrap();
        assert!(!samples.is_empty());
        for (n, sample) in samples.iter().enumerate() {
            let action: Value =
                serde_json::from_str(sample["wire_json"].as_str().unwrap()).unwrap();
            paired(&format!("family/{family}/{n}"), decision(action)).unwrap();
        }
    }
}

#[test]
fn rule_value_actual_object_order_adjacent_data_first_and_sequences() {
    // Literal order matters under preserve_order. Under BTree it exercises the
    // actual sorted order instead. Both compare the original current codec.
    for raw in [
        r#"{"action_id":7,"verdict":"modify","override_action":{"data":{"agent_id":"a","to":{"x_cm":1,"y_cm":2,"z_cm":3}},"type":"MoveAgent"}}"#,
        r#"{"verdict":"modify","override_action":{"type":"MoveAgent","data":{"to":{"z_cm":3,"y_cm":2,"x_cm":1},"agent_id":"a"}},"action_id":7}"#,
        r#"{"action_id":7,"verdict":"modify","override_action":["MoveAgent",{"agent_id":"a","to":{"x_cm":1,"y_cm":2,"z_cm":3}}]}"#,
        r#"{"action_id":7,"verdict":"modify","override_action":["MoveAgent",["a",[1,2,3]]]}"#,
    ] {
        let source = serde_json::from_str(raw).unwrap();
        // Some custom-owner sequence shapes are rejected by the old codec;
        // preserve that exact result rather than assume all structs accept it.
        let _ = paired(raw, source);
    }
    // An adjacent enum's sequence starts with a variant *identifier*, whereas
    // its object tag value uses enum deserialization. Do not reuse the latter
    // (which can accept a single-key unit map) for the former.
    let move_data = json!({"agent_id":"a","to":{"x_cm":1,"y_cm":2,"z_cm":3}});
    for tag in [
        json!({"MoveAgent":null}),
        json!({"MoveAgent":{}}),
        json!({"MoveAgent":{"not_unit":true}}),
        json!({"not-an-action":null}),
        json!({"MoveAgent":null,"RegisterAgent":null}),
        json!(0),
        json!(3),
        json!(91),
        json!(92),
        json!(u64::MAX),
    ] {
        for payload in [move_data.clone(), json!(false)] {
            let _ = paired(
                &format!("adjacent-identifier/sequence/{tag}/{payload}"),
                decision(json!([tag.clone(), payload.clone()])),
            );
            for data_first in [true, false] {
                let tag_wire = serde_json::to_string(&tag).unwrap();
                let data_wire = serde_json::to_string(&payload).unwrap();
                let action = if data_first {
                    format!(r#"{{"data":{data_wire},"type":{tag_wire}}}"#)
                } else {
                    format!(r#"{{"type":{tag_wire},"data":{data_wire}}}"#)
                };
                let raw =
                    format!(r#"{{"action_id":7,"verdict":"modify","override_action":{action}}}"#);
                let _ = paired(
                    &format!("adjacent-identifier/object/{tag}/data-first={data_first}"),
                    serde_json::from_str(&raw).unwrap(),
                );
            }
        }
    }
    let estate_data =
        json!({"organization_id":"o","material":"m","amount":1,"held_in_trust":false});
    for tag in [
        json!({"DepositOrganizationEstate":null}),
        json!({"DepositOrganizationEstate":{}}),
        json!({"DepositOrganizationEstate":{"not_unit":true}}),
        json!({"not-a-rule":null}),
        json!({"DepositOrganizationEstate":null,"OpenOrganizationProtection":null}),
        json!(0),
        json!(5),
        json!(999),
        json!(u64::MAX),
    ] {
        for payload in [estate_data.clone(), json!(false)] {
            let commands = [
                json!([tag.clone(), payload.clone()]),
                json!({"kind":tag.clone(),"data":payload.clone()}),
            ];
            for (shape, command) in commands.into_iter().enumerate() {
                let command_wire = serde_json::to_string(&command).unwrap();
                let data =
                    format!(r#"{{"actor_id":"a","request_id":"r","command":{command_wire}}}"#);
                for data_first in [true, false] {
                    let action = if data_first {
                        format!(r#"{{"data":{data},"type":"WorldRule"}}"#)
                    } else {
                        format!(r#"{{"type":"WorldRule","data":{data}}}"#)
                    };
                    let raw = format!(
                        r#"{{"action_id":7,"verdict":"modify","override_action":{action}}}"#
                    );
                    let _ = paired(
                        &format!(
                            "nested-adjacent-identifier/{tag}/shape={shape}/outer-data-first={data_first}"
                        ),
                        serde_json::from_str(&raw).unwrap(),
                    );
                }
            }
        }
    }
    // ContentDeserializer accepts an empty map as unit whereas direct Value
    // unit deserialization does not. Adjacent data-first capture can therefore
    // change the domain of nested external unit enums; the old codec decides.
    for unit_payload in [
        Value::Null,
        json!({}),
        json!([]),
        json!(false),
        json!({"extra": 1}),
    ] {
        for tag in ["data", "electricity", "not-a-resource"] {
            let kind = serde_json::to_string(&json!({tag: unit_payload.clone()})).unwrap();
            let data =
                format!(r#"{{"from_agent_id":"a","to_agent_id":"b","kind":{kind},"amount":1}}"#);
            for data_first in [true, false] {
                let action = if data_first {
                    format!(r#"{{"data":{data},"type":"TransferResource"}}"#)
                } else {
                    format!(r#"{{"type":"TransferResource","data":{data}}}"#)
                };
                let raw =
                    format!(r#"{{"action_id":7,"verdict":"modify","override_action":{action}}}"#);
                let source: Value = serde_json::from_str(&raw).unwrap();
                let keys: Vec<_> = source["override_action"]
                    .as_object()
                    .unwrap()
                    .keys()
                    .cloned()
                    .collect();
                let _ = paired(
                    &format!(
                        "Content-unit/{tag}/{unit_payload}/text-data-first={data_first}/actual={keys:?}"
                    ),
                    source,
                );
            }
        }
        // The root verdict is not inside Action's captured content. Keep this
        // distinction rather than accepting empty maps globally as unit.
        let _ = paired(
            "Value-unit/root-verdict",
            json!({"action_id":7,"verdict":{"allow":unit_payload.clone()}}),
        );
        let tag =
            serde_json::to_string(&json!({"DepositOrganizationEstate": unit_payload.clone()}))
                .unwrap();
        for command_data_first in [true, false] {
            let data = r#"{"organization_id":"o","material":"m","amount":1,"held_in_trust":false}"#;
            let command = if command_data_first {
                format!(r#"{{"data":{data},"kind":{tag}}}"#)
            } else {
                format!(r#"{{"kind":{tag},"data":{data}}}"#)
            };
            for action_data_first in [true, false] {
                let data = format!(r#"{{"actor_id":"a","request_id":"r","command":{command}}}"#);
                let action = if action_data_first {
                    format!(r#"{{"data":{data},"type":"WorldRule"}}"#)
                } else {
                    format!(r#"{{"type":"WorldRule","data":{data}}}"#)
                };
                let raw =
                    format!(r#"{{"action_id":7,"verdict":"modify","override_action":{action}}}"#);
                let _ = paired(
                    &format!(
                        "Content/adjacent-tag-enum-map/{unit_payload}/outer-data-first={action_data_first}/inner-data-first={command_data_first}"
                    ),
                    serde_json::from_str(&raw).unwrap(),
                );
            }
        }
    }
    for action in actions() {
        let tag = action["type"].as_str().unwrap();
        let sequence = json!([tag, action["data"].clone()]);
        let _ = paired(&format!("adjacent-sequence/{tag}"), decision(sequence));
        for bad in [
            json!([tag]),
            json!([tag, action["data"].clone(), 9]),
            json!([]),
        ] {
            let _ = paired(&format!("adjacent-sequence-bad/{tag}"), decision(bad));
        }
    }
    for len in 0..=6 {
        let mut fields = vec![
            json!(7),
            json!("allow"),
            Value::Null,
            json!({"entries": {}}),
            json!([]),
            json!(0),
        ];
        fields.truncate(len);
        let _ = paired(&format!("decision-sequence/{len}"), Value::Array(fields));
    }
}

#[test]
fn rule_value_defaults_null_unknown_and_resource_maps() {
    paired("minimum", json!({"action_id":7,"verdict":"allow"})).unwrap();
    for verdict in ["allow", "deny", "modify"] {
        for cost in [
            json!({}),
            json!({"entries":{}}),
            json!({"entries":{"data":-1,"electricity":0}}),
        ] {
            let _ = paired(
                "cost/default",
                json!({"action_id":7,"verdict":verdict,"cost":cost}),
            );
        }
    }
    for raw in [
        r#"{"unknown":{"deep":[{"ignored":true}]},"action_id":7,"verdict":"allow"}"#,
        r#"{"action_id":7,"verdict":"allow","override_action":null,"cost":null}"#,
        r#"{"action_id":7,"verdict":"allow","notes":null}"#,
        r#"{"action_id":7,"verdict":"allow","cost":{"entries":{"Data":-1,"Electricity":2}}}"#,
        r#"{"action_id":7,"verdict":"allow","cost":{"entries":{"unknown":0}}}"#,
        r#"{"action_id":7,"verdict":"allow","cost":{"entries":{"data":9223372036854775808}}}"#,
    ] {
        let _ = paired(raw, serde_json::from_str(raw).unwrap());
    }
    // ResourceDelta's actual owner is a one-field struct (entries required).
    // Exercise original sequence length diagnostics, including singular element,
    // independently of any generated field count or expected-message helper.
    for cost in [
        json!([]),
        json!([{}]),
        json!([{}, null]),
        json!([null]),
        json!([0]),
        json!([{"data":-1}]),
    ] {
        let _ = paired(
            &format!("ResourceDelta/one-field-sequence/{cost}"),
            json!({"action_id":7,"verdict":"allow","cost":cost}),
        );
    }
    let long = "\0\n界\\\"".repeat(2048);
    paired(
        "long-notes",
        json!({"action_id":7,"verdict":"allow","notes":[long]}),
    )
    .unwrap();
}

#[test]
fn rule_value_geo_and_material_owner_custom_oracles() {
    for coord in [
        json!(1),
        json!(1.0),
        json!(-0.0),
        json!(1.5),
        json!(i64::MIN),
        json!(u64::MAX),
        Value::Null,
        json!("1"),
        json!({"bad":[true]}),
    ] {
        let source = decision(
            json!({"type":"MoveAgent","data":{"agent_id":"a","to":{"x_cm":coord,"y_cm":2,"z_cm":3}}}),
        );
        let _ = paired("GeoPos/custom-x", source);
    }
    paired("GeoPos/integral-f64", decision(json!({"type":"MoveAgent","data":{"agent_id":"a","to":{"x_cm":1.0,"y_cm":-0.0,"z_cm":3.0}}}))).unwrap();
    let transfer = actions()
        .into_iter()
        .find(|a| a["type"] == "TransferMaterial")
        .unwrap();
    for ledger in [
        json!("world"),
        json!("agent:a"),
        json!("site:s"),
        json!("factory:f"),
        json!(""),
        json!("agent:"),
        json!(" world "),
        json!(false),
        json!([]),
    ] {
        let mut action = transfer.clone();
        action["data"]["from_ledger"] = ledger;
        let _ = paired("ledger/custom", decision(action));
    }
    for action in actions() {
        // These mutate actual fixture fields, not a parallel field-name/schema
        // table. Each missing/default/custom outcome comes from the old codec.
        if let Some(fields) = action["data"].as_object() {
            for key in fields.keys() {
                let mut missing = action.clone();
                missing["data"].as_object_mut().unwrap().remove(key);
                let _ = paired("action-field-missing", decision(missing));
                let mut malformed = action.clone();
                malformed["data"][key] = json!(false);
                let _ = paired("action-field-wrong-type", decision(malformed));
            }
        }
    }
}

#[test]
fn rule_value_multiple_invalid_fields_preserve_precise_original_error_order() {
    for raw in [
        r#"{"action_id":1,"cost":{"entries":false},"verdict":7}"#,
        r#"{"verdict":7,"cost":{"entries":false},"action_id":1}"#,
        r#"{"unknown":false,"cost":{"entries":false}}"#,
        r#"{"cost":{"entries":false},"unknown":false}"#,
        r#"{"override_action":{"data":{"agent_id":false},"type":"MoveAgent"},"verdict":false}"#,
        r#"{"override_action":{"type":"not-an-action","data":false},"verdict":"allow","action_id":7}"#,
        r#"{"action_id":false,"verdict":false,"cost":false,"notes":false}"#,
        r#"{"action_id":7,"verdict":"allow","override_action":{"type":"MoveAgent","data":{"agent_id":"a","to":{"x_cm":"bad","y_cm":false}}}}"#,
    ] {
        assert_rule_json_contract_err(
            &paired(raw, serde_json::from_str(raw).unwrap()),
            "paired(raw, serde_json::from_str(raw).unwrap())",
        );
    }
    for source in [
        Value::Null,
        json!(false),
        json!(7),
        json!(1.5),
        json!("decision"),
        json!({}),
        json!({"action_id":7}),
        json!({"verdict":"allow"}),
    ] {
        assert_rule_json_contract_err(
            &paired("root-shape-or-missing", source),
            "paired(\"root-shape-or-missing\", source)",
        );
    }
}

#[test]
fn rule_value_nested_json_number_and_feature_sensitive_private_keys() {
    // Build private-key objects as actual input DTO Values. Parsing their JSON
    // text can itself invoke Number/RawValue magic and reject/normalize the
    // adversarial object before either Rule decoder is called.
    let object = |fields: Vec<(&str, Value)>| {
        Value::Object(
            fields
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value))
                .collect(),
        )
    };
    let inputs = [
        ("null", Value::Null),
        (
            "nested-number-values",
            serde_json::from_str(r#"{"z":-0.0,"a":[1.25,18446744073709551615,"界"]}"#).unwrap(),
        ),
        (
            "private-Number-text",
            object(vec![(
                "$serde_json::private::Number",
                Value::String("1.2500".into()),
            )]),
        ),
        (
            "private-Number-bool",
            object(vec![("$serde_json::private::Number", Value::Bool(false))]),
        ),
        (
            "private-RawValue-valid",
            object(vec![(
                "$serde_json::private::RawValue",
                Value::String(r#"{"x":1}"#.into()),
            )]),
        ),
        (
            "private-RawValue-trailing",
            object(vec![(
                "$serde_json::private::RawValue",
                Value::String(r#"{"x":1} trailing"#.into()),
            )]),
        ),
        (
            "nonfirst-private-RawValue",
            object(vec![
                ("!first", json!(0)),
                (
                    "$serde_json::private::RawValue",
                    Value::String(r#"{"x":1}"#.into()),
                ),
            ]),
        ),
    ];
    for (label, payload) in inputs {
        let _ = paired(
            label,
            decision(
                json!({"type":"BodyAction","data":{"agent_id":"a","kind":"fixture","payload":payload}}),
            ),
        );
    }
    for literal in [
        "-0.0",
        "1.0000000000000002",
        "1e-300",
        "1e300",
        "18446744073709551616",
    ] {
        let payload: Value = serde_json::from_str(literal).unwrap();
        let _ = paired(
            literal,
            decision(json!({"type":"WorldServiceIntent","data":{"request":payload}})),
        );
    }
}

#[test]
fn rule_value_governance_custom_signature_limit_and_unknown_field_order() {
    let rotations: Value = serde_json::from_str(ROTATIONS).unwrap();
    let original: Value =
        serde_json::from_str(rotations["samples"][0]["wire_json"].as_str().unwrap()).unwrap();
    for count in [0, 1, 32, 33] {
        let signatures: serde_json::Map<String, Value> = (0..count)
            .map(|n| (format!("key-{n:02}"), json!(format!("signature-{n}"))))
            .collect();
        let mut action = original.clone();
        action["data"]["body"]["authorization"]["signatures"] = Value::Object(signatures);
        let result = paired(&format!("unique-signatures/{count}"), decision(action));
        if count <= 32 {
            result.unwrap();
        } else {
            assert!(
                result
                    .unwrap_err()
                    .contains("duplicate or excessive governance signer")
            );
        }
    }
    for invalid in [
        Value::Null,
        json!([]),
        json!({"a":false}),
        json!({"a":1,"b":null}),
    ] {
        let mut action = original.clone();
        action["data"]["body"]["authorization"]["signatures"] = invalid;
        assert_rule_json_contract_err(
            &paired("signature-custom-value", decision(action)),
            "paired(\"signature-custom-value\", decision(action))",
        );
    }
    for unknown in ["!unknown", "zz_unknown"] {
        let mut action = original.clone();
        let fields = action["data"]["body"]["authorization"]
            .as_object_mut()
            .unwrap();
        fields.insert(unknown.into(), json!({"ignored_if_allowed":[false]}));
        fields.insert("nonce".into(), json!(false));
        assert_rule_json_contract_err(
            &paired("deny-unknown-versus-bad-known", decision(action)),
            "paired(\"deny-unknown-versus-bad-known\", decision(action))",
        );
    }
}

#[test]
fn rule_value_content_capture_unknown_numbers_follow_actual_map_order() {
    // Number::deserialize_any can expose its private single-key map under
    // arbitrary_precision. Old Content then feeds that map to actual typed
    // owners, including all-default structs and String->String maps.
    let module = actions()
        .into_iter()
        .find(|a| a["type"] == "InstallModuleFromArtifact")
        .unwrap();
    for literal in ["1.2500", "1.23456789012345678901234567890"] {
        let number: Value = serde_json::from_str(literal).expect("finite Number-map fixture");
        for slots in [false, true] {
            let mut action = module.clone();
            if slots {
                action["data"]["manifest"]["abi_contract"]["cap_slots"] = number.clone();
            } else {
                action["data"]["manifest"]["limits"] = number.clone();
            }
            let data = serde_json::to_string(&action["data"]).unwrap();
            for data_first in [true, false] {
                let action = if data_first {
                    format!(r#"{{"data":{data},"type":"InstallModuleFromArtifact"}}"#)
                } else {
                    format!(r#"{{"type":"InstallModuleFromArtifact","data":{data}}}"#)
                };
                let raw =
                    format!(r#"{{"action_id":7,"verdict":"modify","override_action":{action}}}"#);
                let source: Value = serde_json::from_str(&raw).unwrap();
                let keys: Vec<_> = source["override_action"]
                    .as_object()
                    .unwrap()
                    .keys()
                    .cloned()
                    .collect();
                let _ = paired(
                    &format!(
                        "Content/Number-as-map/{literal}/cap-slots={slots}/text-data-first={data_first}/actual={keys:?}"
                    ),
                    source,
                );
            }
        }
        // A non-captured owner must retain Value's original numeric error,
        // rather than globally treating every Number as an Object.
        let _ = paired(
            "Value/Number-cost-entries",
            json!({"action_id":7,"verdict":"allow","cost":{"entries":number}}),
        );
    }
    // All literals are finite and parseable as Value in every supported JSON
    // configuration. Their *subsequent* Content/typed interpretation is the
    // original codec's decision. In particular arbitrary_precision can expose
    // u128 to ContentVisitor even inside a field the final typed owner ignores.
    let numbers = [
        "18446744073709551616",
        "340282366920938463463374607431768211455",
        "340282366920938463463374607431768211456",
        "999999999999999999999999999999999999999999999999999999999999999999999999999999",
        "1e100",
        "0.12345678901234567890123456789012345678901234567890123456789",
    ];
    for number in numbers {
        // This is a fixture precondition, not a conditional skip. A profile
        // unable to represent the input Value fails explicitly here.
        let _: Value =
            serde_json::from_str(number).expect("finite numeric fixture must form Value");
        for data_first in [true, false] {
            for unknown_first in [true, false] {
                let unknown = format!(r#""unknown":{{"nested":[{{"number":{number}}}]}}"#);
                let known = r#""agent_id":"a","to":{"x_cm":1,"y_cm":2,"z_cm":3}"#;
                let fields = if unknown_first {
                    format!("{unknown},{known}")
                } else {
                    format!("{known},{unknown}")
                };
                let data = format!("{{{fields}}}");
                let action = if data_first {
                    format!(r#"{{"data":{data},"type":"MoveAgent"}}"#)
                } else {
                    format!(r#"{{"type":"MoveAgent","data":{data}}}"#)
                };
                let raw =
                    format!(r#"{{"action_id":7,"verdict":"modify","override_action":{action}}}"#);
                let source: Value =
                    serde_json::from_str(&raw).expect("complete unknown-number fixture");
                // Do not infer iteration order from insertion/text order: a
                // BTree Map sorts data first, preserve_order retains the text.
                let actual_keys: Vec<_> = source["override_action"]
                    .as_object()
                    .unwrap()
                    .keys()
                    .cloned()
                    .collect();
                let label = format!(
                    "capture/number={number}/text-data-first={data_first}/unknown-first={unknown_first}/actual-keys={actual_keys:?}"
                );
                let _ = paired(&label, source);
            }
            // Dynamic Value payload is visited rather than ignored. It still
            // traverses adjacent content first on the original data-first path.
            let data =
                format!(r#"{{"agent_id":"a","kind":"fixture","payload":{{"nested":[{number}]}}}}"#);
            let action = if data_first {
                format!(r#"{{"data":{data},"type":"BodyAction"}}"#)
            } else {
                format!(r#"{{"type":"BodyAction","data":{data}}}"#)
            };
            let raw = format!(r#"{{"action_id":7,"verdict":"modify","override_action":{action}}}"#);
            let _ = paired(
                &format!("capture/body-payload/{number}/data-first={data_first}"),
                serde_json::from_str(&raw).unwrap(),
            );

            // Known numeric targets distinguish capture failure from the
            // ordinary GeoPos and i64 ResourceDelta owner rejection paths.
            let data = format!(r#"{{"agent_id":"a","to":{{"x_cm":{number},"y_cm":2,"z_cm":3}}}}"#);
            let action = if data_first {
                format!(r#"{{"data":{data},"type":"MoveAgent"}}"#)
            } else {
                format!(r#"{{"type":"MoveAgent","data":{data}}}"#)
            };
            let raw = format!(r#"{{"action_id":7,"verdict":"modify","override_action":{action}}}"#);
            let _ = paired(
                &format!("capture/typed-coordinate/{number}/data-first={data_first}"),
                serde_json::from_str(&raw).unwrap(),
            );
        }
        for raw in [
            format!(r#"{{"action_id":{number},"verdict":"allow"}}"#),
            format!(
                r#"{{"action_id":7,"verdict":"allow","cost":{{"entries":{{"data":{number}}}}}}}"#
            ),
        ] {
            let _ = paired(
                &format!("typed-numeric/{number}"),
                serde_json::from_str(&raw).unwrap(),
            );
        }
    }
}

#[test]
fn rule_value_world_rule_adjacent_deny_unknown_outer_keys_and_error_order() {
    // Protocol's independent source counterexample: data is a valid original
    // DepositOrganizationEstate; the forbidden key belongs to the adjacent
    // command wrapper (kind/data), not to that variant's payload fields.
    let valid_data = r#"{"organization_id":"o","material":"m","amount":1,"held_in_trust":false}"#;
    let wrap = |command: &str| {
        let raw = format!(
            r#"{{"action_id":7,"verdict":"modify","override_action":{{"type":"WorldRule","data":{{"actor_id":"a","request_id":"r","command":{command}}}}}}}"#
        );
        serde_json::from_str::<Value>(&raw).expect("literal RuleDecision fixture")
    };
    let valid = format!(r#"{{"kind":"DepositOrganizationEstate","data":{valid_data}}}"#);
    paired("deny-adjacent/valid-control", wrap(&valid)).unwrap();
    let exact_counterexample =
        format!(r#"{{"kind":"DepositOrganizationEstate","data":{valid_data},"zz_unknown":0}}"#);
    let counterexample_err = paired(
        "deny-adjacent/protocol-counterexample",
        wrap(&exact_counterexample),
    )
    .expect_err("adjacent WorldRule wrapper must reject unknown outer key");
    assert!(
        counterexample_err
            .contains(r#"invalid value: string "zz_unknown", expected "kind" or "data""#),
        "unexpected counterexample diagnostic: {counterexample_err}"
    );

    let permutations = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    for unknown in ["!unknown", "zz_unknown"] {
        for (case, kind, data) in [
            (
                "valid-data",
                Some(r#""DepositOrganizationEstate""#),
                Some(valid_data),
            ),
            (
                "wrong-data-type",
                Some(r#""DepositOrganizationEstate""#),
                Some("false"),
            ),
            ("missing-data", Some(r#""DepositOrganizationEstate""#), None),
            ("missing-kind", None, Some(valid_data)),
            ("wrong-kind-type", Some("7"), Some(valid_data)),
            (
                "unknown-variant",
                Some(r#""not-a-world-rule""#),
                Some(valid_data),
            ),
            ("both-bad", Some("7"), Some("false")),
            ("missing-both", None, None),
        ] {
            for order in permutations {
                let candidates = [
                    kind.map(|value| format!(r#""kind":{value}"#)),
                    data.map(|value| format!(r#""data":{value}"#)),
                    Some(format!(r#""{unknown}":0"#)),
                ];
                let fields = order
                    .into_iter()
                    .filter_map(|n| candidates[n].as_deref())
                    .collect::<Vec<_>>()
                    .join(",");
                let source = wrap(&format!("{{{fields}}}"));
                let actual_keys: Vec<_> = source["override_action"]["data"]["command"]
                    .as_object()
                    .unwrap()
                    .keys()
                    .cloned()
                    .collect();
                // BTree and preserve_order must each follow their *actual*
                // iteration order. Do not encode text order as the oracle.
                let label = format!(
                    "deny-adjacent/{case}/{unknown}/order={order:?}/actual={actual_keys:?}"
                );
                let err = paired(&label, source).expect_err(&label);
                assert!(!err.is_empty(), "empty error diagnostic for {label}");
            }
        }
    }
}

fn assert_rule_json_contract_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
