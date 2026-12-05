//! Pure decoding of module visual emit contracts. State ownership and anchor admission stay in Runtime.
use crate::world_entity::{ModuleVisualAnchor, ModuleVisualEntity};
use oasis7_wasm_abi::ModuleEmitEvent;
use serde::Deserialize;
const MAX_IDENTIFIER_BYTES: usize = 128;
const MAX_EXPECTED_VALUE_BYTES: usize = 512;
const MODULE_VISUAL_ENTITY_UPSERTED_KIND: &str = "module_visual_entity_upserted";
const MODULE_VISUAL_ENTITY_REMOVED_KIND: &str = "module_visual_entity_removed";
#[derive(Debug, Clone, PartialEq)]
pub enum ModuleVisualMutation {
    Upsert(ModuleVisualEntity),
    Remove(String),
}

#[path = "module_visual_borrowed.rs"]
mod borrowed;
pub use borrowed::{
    ModuleVisualAnchorRef, ModuleVisualEntityRef, ModuleVisualMutationRef, VisualParseDetail,
    VisualParseError, parse_module_visual_emit_borrowed,
};

pub fn parse_module_visual_emit(
    event: &ModuleEmitEvent,
) -> Result<Option<ModuleVisualMutation>, String> {
    match parse_module_visual_emit_borrowed(event, &mut |_, _, _| {
        Ok::<_, std::convert::Infallible>(())
    }) {
        Ok(value) => Ok(value.map(ModuleVisualMutationRef::into_owned)),
        // Preserve the existing Hot API's precise Serde diagnostics and error
        // priority. This lazy legacy allocation path is never used by a Cold
        // consumer; its shared borrowed parser returns a structural error.
        Err(error) => Err(legacy_diagnostic::parse_module_visual_emit(event)
            .err()
            .unwrap_or_else(|| error.to_string())),
    }
}

mod legacy_diagnostic {
    use super::*;
    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct ModuleVisualEntityUpsertPayload {
        entity: StrictModuleVisualEntity,
    }

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct StrictModuleVisualEntity {
        entity_id: String,
        module_id: String,
        kind: String,
        #[serde(default)]
        label: Option<String>,
        anchor: ModuleVisualAnchor,
    }

    impl StrictModuleVisualEntity {
        fn into_entity(self) -> ModuleVisualEntity {
            ModuleVisualEntity {
                entity_id: self.entity_id,
                module_id: self.module_id,
                kind: self.kind,
                label: self.label,
                anchor: self.anchor,
            }
            .sanitized()
        }
    }

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct ModuleVisualEntityRemovedPayload {
        entity_id: String,
    }

    pub fn parse_module_visual_emit(
        event: &ModuleEmitEvent,
    ) -> Result<Option<ModuleVisualMutation>, String> {
        let kind = match event.kind.as_str() {
            MODULE_VISUAL_ENTITY_UPSERTED_KIND | "ModuleVisualEntityUpserted" => {
                MODULE_VISUAL_ENTITY_UPSERTED_KIND
            }
            MODULE_VISUAL_ENTITY_REMOVED_KIND | "ModuleVisualEntityRemoved" => {
                MODULE_VISUAL_ENTITY_REMOVED_KIND
            }
            _ => return Ok(None),
        };
        validate_bounded_non_empty(
            event.module_id.as_str(),
            "module_id",
            MAX_IDENTIFIER_BYTES,
            kind,
        )?;
        let module_id = event.module_id.trim();
        let mutation = if kind == MODULE_VISUAL_ENTITY_UPSERTED_KIND {
            let payload =
                serde_json::from_value::<ModuleVisualEntityUpsertPayload>(event.payload.clone())
                    .map_err(|error| invalid_payload(kind, error))?;
            validate_bounded_non_empty(
                payload.entity.entity_id.as_str(),
                "entity_id",
                MAX_IDENTIFIER_BYTES,
                kind,
            )?;
            validate_bounded_non_empty(
                payload.entity.module_id.as_str(),
                "module_id",
                MAX_IDENTIFIER_BYTES,
                kind,
            )?;
            validate_bounded_text(
                payload.entity.kind.as_str(),
                "kind",
                MAX_IDENTIFIER_BYTES,
                kind,
            )?;
            if let Some(label) = payload.entity.label.as_deref() {
                validate_bounded_text(label, "label", MAX_EXPECTED_VALUE_BYTES, kind)?;
            }
            let entity = payload.entity.into_entity();
            if entity.module_id != module_id {
                return Err(invalid_payload(
                    kind,
                    format!(
                        "entity module_id {} does not match emitter module_id {}",
                        entity.module_id, module_id
                    ),
                ));
            }
            ModuleVisualMutation::Upsert(entity)
        } else {
            let payload =
                serde_json::from_value::<ModuleVisualEntityRemovedPayload>(event.payload.clone())
                    .map_err(|error| invalid_payload(kind, error))?;
            ModuleVisualMutation::Remove(non_empty(payload.entity_id.as_str(), "entity_id")?)
        };
        Ok(Some(mutation))
    }

    fn non_empty(value: &str, field: &str) -> Result<String, String> {
        let value = value.trim();
        if value.is_empty() {
            return Err(invalid_payload(field, format!("{field} is required")));
        }
        Ok(value.to_string())
    }

    fn validate_bounded_non_empty(
        value: &str,
        field: &str,
        max_bytes: usize,
        kind: &str,
    ) -> Result<(), String> {
        if value.trim().is_empty() {
            return Err(invalid_payload(kind, format!("{field} is required")));
        }
        validate_bounded_text(value, field, max_bytes, kind)
    }

    fn validate_bounded_text(
        value: &str,
        field: &str,
        max_bytes: usize,
        kind: &str,
    ) -> Result<(), String> {
        if value.len() > max_bytes {
            return Err(invalid_payload(
                kind,
                format!("{field} exceeds maximum of {max_bytes} bytes"),
            ));
        }
        Ok(())
    }

    fn invalid_payload(kind: &str, detail: impl std::fmt::Display) -> String {
        format!("invalid {kind} module visual payload: {detail}")
    }
}

#[cfg(test)]
mod borrowed_tests {
    use super::*;
    use serde_json::{Value, json};
    fn event(kind: &str, payload: Value) -> ModuleEmitEvent {
        ModuleEmitEvent {
            module_id: " m ".into(),
            trace_id: "trace".into(),
            kind: kind.into(),
            payload,
        }
    }
    #[test]
    fn borrowed_visual_parser_matches_original_owned_success_domain() {
        let anchors = vec![
            json!({"type":"agent","data":{"agent_id":" a ","ignored":12},"extra":true}),
            json!({"type":"location","data":{"location_id":" l "}}),
            json!({"type":"absolute","data":{"pos":{"x_cm":1.0,"y_cm":-2,"z_cm":0,"extra":7}}}),
            json!(["agent", ["a"]]),
            json!({"type":"absolute","data":{"pos":[1,2,3]}}),
        ];
        for anchor in anchors {
            let object = json!({"entity":{"entity_id":" e ","module_id":" m ","kind":" ","label":" hi ","anchor":anchor}});
            let array = json!([[
                " e ",
                " m ",
                " ",
                " hi ",
                object["entity"]["anchor"].clone()
            ]]);
            for payload in [object, array] {
                for kind in [
                    "module_visual_entity_upserted",
                    "ModuleVisualEntityUpserted",
                ] {
                    let event = event(kind, payload.clone());
                    let old = legacy_diagnostic::parse_module_visual_emit(&event);
                    let new = parse_module_visual_emit(&event);
                    assert_eq!(new.is_ok(), old.is_ok(), "{event:?} / {old:?} / {new:?}");
                    if let Ok(old) = old {
                        assert_eq!(new.unwrap(), old);
                    }
                }
            }
        }
        for id in [" e ".to_owned(), "legacy".repeat(4096)] {
            for payload in [json!({"entity_id":id}), json!([id])] {
                let event = event("ModuleVisualEntityRemoved", payload);
                assert_eq!(
                    parse_module_visual_emit(&event).unwrap(),
                    legacy_diagnostic::parse_module_visual_emit(&event).unwrap()
                );
            }
        }
    }
    #[test]
    fn borrowed_visual_parser_preserves_rejection_and_stops_on_work_failure() {
        let valid = json!({"entity":{"entity_id":"e","module_id":"m","kind":"artifact","anchor":{"type":"absolute","data":{"pos":{"x_cm":0,"y_cm":0,"z_cm":0}}}}});
        let mut bads = vec![
            Value::Null,
            json!({}),
            json!({"entity":null}),
            json!({"entity_id":"e","extra":0}),
        ];
        for (field, value) in [
            ("entity_id", json!("")),
            ("module_id", json!("other")),
            ("kind", json!("x".repeat(129))),
            ("label", json!(false)),
            ("extra", json!(1)),
        ] {
            let mut value0 = valid.clone();
            value0["entity"][field] = value;
            bads.push(value0);
        }
        for pos in [
            json!({"x_cm":1.5,"y_cm":0,"z_cm":0}),
            json!({"x_cm":1e30,"y_cm":0,"z_cm":0}),
            json!({"x_cm":{},"y_cm":0,"z_cm":0}),
        ] {
            let mut value = valid.clone();
            value["entity"]["anchor"]["data"]["pos"] = pos;
            bads.push(value);
        }
        for payload in bads {
            let event = event("ModuleVisualEntityUpserted", payload);
            assert!(legacy_diagnostic::parse_module_visual_emit(&event).is_err());
            assert!(parse_module_visual_emit(&event).is_err());
            assert_eq!(
                parse_module_visual_emit(&event).unwrap_err(),
                legacy_diagnostic::parse_module_visual_emit(&event).unwrap_err(),
                "{event:?}"
            );
        }
        let event = event("ModuleVisualEntityUpserted", valid);
        let mut calls = 0;
        let result = parse_module_visual_emit_borrowed(&event, &mut |_, _, _| {
            calls += 1;
            Err::<(), _>("work")
        });
        assert!(matches!(result, Err(VisualParseError::Work("work"))));
        assert_eq!(calls, 1);
    }
}
