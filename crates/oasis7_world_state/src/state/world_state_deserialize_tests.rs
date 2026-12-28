use super::{FIELDS, WorldState};
use serde_json::{Map, Value, json};

fn legacy_oracle() -> Value {
    serde_json::from_str(include_str!("world_state_deserialize_legacy_oracle.json")).unwrap()
}

fn full_default_map() -> Map<String, Value> {
    let mut map = serde_json::to_value(WorldState::default())
        .unwrap()
        .as_object()
        .unwrap()
        .clone();
    for field in FIELDS {
        map.entry((*field).to_owned())
            .or_insert_with(|| match *field {
                "world_rules"
                | "retained_history_root"
                | "latest_product_validation"
                | "governance_finality_signer_registry"
                | "governance_main_token_controller_registry" => Value::Null,
                _ => json!({}),
            });
    }
    assert_eq!(map.len(), 100);
    map
}

#[test]
fn preserves_required_fields_defaults_and_full_map_sequence_shape() {
    let oracle = legacy_oracle();
    let expected = WorldState {
        time: 7,
        ..WorldState::default()
    };
    let minimal: WorldState = serde_json::from_str(r#"{"time":7,"agents":{}}"#).unwrap();
    assert_eq!(minimal, expected);
    assert_eq!(
        serde_json::to_value(&minimal).unwrap(),
        oracle["minimal_serialized"]
    );
    assert_eq!(
        minimal.material_ledgers,
        super::super::default_material_ledgers()
    );
    assert_eq!(minimal.next_industry_settlement_order, 1);
    assert_eq!(minimal.next_module_release_request_id, 1);
    assert_eq!(minimal.next_module_instance_id, 1);
    assert_eq!(minimal.next_module_market_order_id, 1);
    assert_eq!(minimal.next_module_market_sale_id, 1);

    let full_map = full_default_map();
    let parsed_map: WorldState = serde_json::from_value(Value::Object(full_map.clone())).unwrap();
    assert_eq!(parsed_map, WorldState::default());
    assert_eq!(
        serde_json::to_value(parsed_map).unwrap(),
        oracle["full_map_serialized"]
    );
    let full_sequence = Value::Array(
        FIELDS
            .iter()
            .map(|field| full_map.get(*field).unwrap().clone())
            .collect(),
    );
    let parsed_sequence: WorldState = serde_json::from_value(full_sequence).unwrap();
    assert_eq!(parsed_sequence, WorldState::default());
    assert_eq!(
        serde_json::to_value(parsed_sequence).unwrap(),
        oracle["full_sequence_serialized"]
    );
    for prefix_len in [4, 34] {
        let prefix = Value::Array(
            FIELDS
                .iter()
                .take(prefix_len)
                .map(|field| full_map.get(*field).unwrap().clone())
                .collect(),
        );
        assert_eq!(
            serde_json::from_value::<WorldState>(prefix).unwrap(),
            WorldState::default()
        );
    }

    assert_eq!(
        serde_json::from_str::<WorldState>("[]")
            .unwrap_err()
            .to_string(),
        "invalid length 1, expected struct WorldState with 100 elements at line 1 column 2"
    );
    assert_eq!(
        serde_json::from_str::<WorldState>("[null,7]")
            .unwrap_err()
            .to_string(),
        "invalid length 3, expected struct WorldState with 100 elements at line 1 column 8"
    );
    assert_eq!(
        serde_json::from_str::<WorldState>("[null,7,null]")
            .unwrap_err()
            .to_string(),
        "invalid length 3, expected struct WorldState with 100 elements at line 1 column 13"
    );
    assert_eq!(
        serde_json::from_str::<WorldState>(r#"{"time":7}"#)
            .unwrap_err()
            .to_string(),
        "missing field `agents` at line 1 column 10"
    );
    let mut too_long = match full_sequence_for_oracle() {
        Value::Array(items) => items,
        _ => unreachable!(),
    };
    too_long.push(Value::Null);
    assert_eq!(
        serde_json::from_value::<WorldState>(Value::Array(too_long))
            .unwrap_err()
            .to_string(),
        "invalid length 101, expected fewer elements in array"
    );
}

fn full_sequence_for_oracle() -> Value {
    let map = full_default_map();
    Value::Array(
        FIELDS
            .iter()
            .map(|field| map.get(*field).unwrap().clone())
            .collect(),
    )
}

#[test]
fn preserves_map_order_duplicate_and_unknown_field_behavior() {
    assert_eq!(
        serde_json::from_str::<WorldState>("{}")
            .unwrap_err()
            .to_string(),
        "missing field `time` at line 1 column 2"
    );
    assert_eq!(
        serde_json::from_str::<WorldState>(r#"{"time":"bad","agents":{},"resources":1}"#)
            .unwrap_err()
            .to_string(),
        "invalid type: string \"bad\", expected u64 at line 1 column 13"
    );
    assert_eq!(
        serde_json::from_str::<WorldState>(r#"{"agents":{},"resources":1,"time":"bad"}"#)
            .unwrap_err()
            .to_string(),
        "invalid type: integer `1`, expected a map at line 1 column 26"
    );
    assert_eq!(
        serde_json::from_str::<WorldState>(r#"{"time":1,"time":2,"agents":{}}"#)
            .unwrap_err()
            .to_string(),
        "duplicate field `time` at line 1 column 16"
    );
    assert!(
        serde_json::from_str::<WorldState>(r#"{"time":1,"agents":{},"future_field":{"x":1}}"#)
            .is_ok()
    );
}
