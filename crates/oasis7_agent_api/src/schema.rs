//! Optional developer-time schemas. This module never changes protocol serialization.
use crate::game::{DecimalU64, DecimalU128, ReadBootstrapError};
use schemars::{JsonSchema, Schema, SchemaGenerator};
use std::borrow::Cow;

/// Regex alternatives for canonical positive decimal strings bounded by `maximum`.
/// The caller supplies a nonzero decimal constant, never untrusted input.
pub fn bounded_decimal_pattern(maximum: &str) -> String {
    let mut alternatives = vec!["0".to_owned()];
    if maximum.len() > 1 {
        alternatives.push(format!("[1-9][0-9]{{0,{}}}", maximum.len() - 2));
    }
    for (index, digit) in maximum.bytes().enumerate() {
        let low = if index == 0 { b'1' } else { b'0' };
        if digit <= low {
            continue;
        }
        let range = if digit == low + 1 {
            char::from(low).to_string()
        } else {
            format!("[{}-{}]", char::from(low), char::from(digit - 1))
        };
        let remaining = maximum.len() - index - 1;
        alternatives.push(format!(
            "{}{}{}",
            &maximum[..index],
            range,
            if remaining == 0 {
                String::new()
            } else {
                format!("[0-9]{{{remaining}}}")
            }
        ));
    }
    alternatives.push(maximum.to_owned());
    format!("(?:{})", alternatives.join("|"))
}
impl JsonSchema for DecimalU64 {
    fn schema_name() -> Cow<'static, str> {
        "DecimalU64".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        schemars::json_schema!({"type":"string", "minLength":1, "maxLength":20,
            "pattern":format!("^{}$",bounded_decimal_pattern("18446744073709551615"))})
    }
}

impl JsonSchema for DecimalU128 {
    fn schema_name() -> Cow<'static, str> {
        "DecimalU128".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        schemars::json_schema!({"type":"string", "minLength":1, "maxLength":39,
            "pattern":format!("^{}$",bounded_decimal_pattern("340282366920938463463374607431768211455"))})
    }
}

impl JsonSchema for ReadBootstrapError {
    fn schema_name() -> Cow<'static, str> {
        "ReadError".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        // Compile-time exhaustive field check: adding, removing, or renaming
        // any field on ReadBootstrapError requires updating this schema.
        let _exhaustive = |err: ReadBootstrapError| {
            let ReadBootstrapError {
                code: _,
                retryable: _,
            } = err;
        };
        schemars::json_schema!({
            "type": "object",
            "properties": {
                "code": {
                    "type": "string",
                    "minLength": 1
                },
                "retryable": {
                    "type": "boolean"
                }
            },
            "required": ["code", "retryable"],
            "additionalProperties": true
        })
    }
}

/// Export the OpenAPI component schema for [`ReadBootstrapError`] (`ReadError`).
pub fn read_bootstrap_error_schema() -> serde_json::Value {
    let mut value = serde_json::to_value(
        SchemaGenerator::default().into_root_schema_for::<ReadBootstrapError>(),
    )
    .expect("ReadBootstrapError schema must serialize");
    if let Some(obj) = value.as_object_mut() {
        obj.remove("$schema");
        obj.remove("title");
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exported_read_bootstrap_error_schema_matches_committed_component() {
        let exported = read_bootstrap_error_schema();
        let committed: serde_json::Value = serde_json::from_str(include_str!(
            "../protocol_codegen/rust_components/ReadError.schema.json"
        ))
        .expect("committed ReadError.schema.json must be valid JSON");
        assert_eq!(exported, committed);
    }
}
