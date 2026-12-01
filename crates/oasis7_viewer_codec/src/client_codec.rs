//! Read-only legacy Viewer presentation data. Never a Runtime restore input.
use serde::{Deserialize, Deserializer, Serialize, de::Error};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
/// Read-only presentation data; no execution state or recovery methods.
pub struct ClientWorldSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chunk_generation_schema_version: Option<u32>,
    pub time: u64,
    #[serde(deserialize_with = "object")]
    pub config: Value,
    #[serde(deserialize_with = "object")]
    pub model: Value,
    #[serde(
        default,
        deserialize_with = "runtime_data",
        skip_serializing_if = "Option::is_none"
    )]
    pub runtime_snapshot: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub player_gameplay: Option<Value>,
    #[serde(flatten)]
    pub additional: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
/// Event presentation with its original extension fields retained.
pub struct ClientWorldEvent {
    pub id: u64,
    pub time: u64,
    #[serde(deserialize_with = "event_kind")]
    pub kind: Value,
    #[serde(flatten)]
    pub additional: BTreeMap<String, Value>,
}

pub type ClientViewerResponse =
    oasis7_proto::viewer::ViewerResponse<ClientWorldSnapshot, ClientWorldEvent, Value, Value, u64>;

fn object<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Value, D::Error> {
    let value = Value::deserialize(deserializer)?;
    if !value.is_object() {
        return Err(D::Error::custom("Viewer presentation object required"));
    }
    Ok(value)
}

fn valid_spoke(kind: &Value) -> bool {
    let data = &kind["data"];
    kind["type"] == "AgentSpoke"
        && ["agent_id", "location_id", "message"]
            .iter()
            .all(|key| data[*key].is_string())
        && data
            .get("target_agent_id")
            .is_none_or(|value| value.is_null() || value.is_string())
}
fn event_kind<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Value, D::Error> {
    let value = object(deserializer)?;
    if !value["type"].is_string() || (value["type"] == "AgentSpoke" && !valid_spoke(&value)) {
        return Err(D::Error::custom("invalid Viewer event kind"));
    }
    Ok(value)
}

fn runtime_data<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Value>, D::Error> {
    let value = Option::<Value>::deserialize(deserializer)?;
    if let Some(data) = &value {
        if !data.is_object() {
            return Err(D::Error::custom("runtime presentation object required"));
        }
        if let Some(epochs) = data.get("governance_finality_epoch_snapshots") {
            let epochs = epochs
                .as_object()
                .ok_or_else(|| D::Error::custom("epoch map required"))?;
            for (key, epoch) in epochs {
                key.parse::<u64>().map_err(D::Error::custom)?;
                if epoch.get("epoch_id").and_then(Value::as_u64).is_none() {
                    return Err(D::Error::custom("unsigned epoch id required"));
                }
            }
        }
    }
    Ok(value)
}

/// Decode without constructing authoritative state or normalizing original keys.
///
/// # Errors
/// Returns the JSON shape or numeric range error for an invalid envelope.
pub fn decode_client_viewer_response(
    raw: &Value,
) -> Result<ClientViewerResponse, serde_json::Error> {
    serde_json::from_value(raw.clone())
}

/// Whether this envelope contains a well-formed legacy Agent speech event.
#[must_use]
pub fn is_client_agent_spoke_event(response: &ClientViewerResponse) -> bool {
    let ClientViewerResponse::Event { event } = response else {
        return false;
    };
    valid_spoke(&event.kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn original_snapshot_fields_and_numeric_epoch_keys_round_trip_without_runtime_types() {
        let original = json!({"type":"snapshot", "snapshot":{"time":u64::MAX,"config":{},"model":{"future_field":[1,2]},"runtime_snapshot":{"governance_finality_epoch_snapshots":{"0":{"epoch_id":0}}},"player_gameplay":{"stage":"visible"},"future_wire_field":{"id":"340282366920938463463374607431768211455","counter":u64::MAX}}});
        let decoded = decode_client_viewer_response(&original).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), original);
        for bad in [json!("0"), json!(-1), json!(0.0), json!(true)] {
            let mut invalid = original.clone();
            invalid["snapshot"]["runtime_snapshot"]["governance_finality_epoch_snapshots"]["0"]["epoch_id"] =
                bad;
            assert!(decode_client_viewer_response(&invalid).is_err());
        }
        for invalid in [
            json!({"type":"snapshot"}),
            json!({"type":"snapshot","snapshot":{"time":0,"model":null,"config":{}}}),
        ] {
            assert!(decode_client_viewer_response(&invalid).is_err());
        }
    }
    #[test]
    fn only_well_formed_original_agent_spoke_events_complete_chat() {
        let original = json!({"type":"event","event":{"id":1,"time":2,"kind":{"type":"AgentSpoke","data":{"agent_id":"a","location_id":"l","message":"hello"}},"future_event_field":"kept"}});
        let response = decode_client_viewer_response(&original).unwrap();
        assert!(is_client_agent_spoke_event(&response));
        assert_eq!(serde_json::to_value(response).unwrap(), original);
        let mut invalid = original.clone();
        invalid["event"]["kind"]["data"]["message"] = json!(4);
        assert!(decode_client_viewer_response(&invalid).is_err());
    }
}
