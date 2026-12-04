//! Top-level AST/codegen feasibility, deliberately separate from strict decoding.
//! Trusted test corpus only: nested field decoding here uses existing Serde as
//! an oracle, not a budget admission implementation.
use super::*;
use std::collections::BTreeSet;
use std::path::PathBuf;

macro_rules! oracle_field {
    ($record:ident, $meter:ident, $name:ident, required) => {
        serde_cbor::from_slice($record.required(stringify!($name), $meter)?)
            .map_err(|_| Error::Invalid)?
    };
    ($record:ident, $meter:ident, $name:ident, optional) => {
        match $record.get(stringify!($name), $meter)? {
            Some(value) => serde_cbor::from_slice(value).map_err(|_| Error::Invalid)?,
            None => None,
        }
    };
}

macro_rules! action_inventory {
    ($($variant:ident { $($name:ident : $mode:ident),+ $(,)? }),+ $(,)?) => {
        pub(super) fn oracle_decode(input: &[u8], meter: &Meter<'_>) -> Result<Action> {
            let envelope = Record::scan(input, ["type", "data"], meter)?;
            let tag = text(envelope.required("type", meter)?, meter)?;
            let data = envelope.required("data", meter)?;
            match tag {
                $(stringify!($variant) => {
                    let record = Record::scan(data, [$(stringify!($name)),+], meter)?;
                    Ok(Action::$variant {
                        $($name: oracle_field!(record, meter, $name, $mode)),+
                    })
                }),+
                _ => Err(Error::Unsupported),
            }
        }
        // No '..': compiler rejects any new or changed field/variant until
        // the inventory is regenerated.
        pub(super) fn variant_name(action: &Action) -> &'static str {
            match action {
                $(Action::$variant { $($name: _),+ } => stringify!($variant)),+
            }
        }
        pub(super) const VARIANTS: &[&str] = &[$(stringify!($variant)),+];
    };
}
#[path = "action_schema_pilot_inventory_generated.rs"]
mod generated;
use generated::{VARIANTS, oracle_decode, variant_name};

fn agent_source() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../oasis7_agent_api/src/world_action")
}

// Real syn AST for the entire top-level Action; closed subset for this
// experiment. Explicitly reject unexpected field Serde semantics rather than
// inventing a default. Nested closure remains the production codegen task.
fn ast_inventory() -> String {
    let source = std::fs::read_to_string(agent_source().join("action.rs")).unwrap();
    let file = syn::parse_file(&source).unwrap();
    let action = file
        .items
        .into_iter()
        .find_map(|item| match item {
            syn::Item::Enum(item) if item.ident == "Action" => Some(item),
            _ => None,
        })
        .unwrap();
    let mut generated = String::from("action_inventory! {\n");
    for variant in action.variants {
        assert!(variant.discriminant.is_none());
        assert!(
            variant.attrs.iter().all(|a| a.path().is_ident("doc")),
            "unsupported variant attribute"
        );
        generated.push_str(&format!("{} {{\n", variant.ident));
        let syn::Fields::Named(fields) = variant.fields else {
            panic!("unsupported Action variant shape")
        };
        for field in fields.named {
            let mut mode = "required";
            for attr in field.attrs {
                if attr.path().is_ident("doc") {
                    continue;
                }
                assert!(attr.path().is_ident("serde"));
                attr.parse_nested_meta(|meta| {
                    if meta.path.is_ident("default") {
                        if meta.input.peek(syn::Token![=]) {
                            let _: syn::LitStr = meta.value()?.parse()?;
                        }
                    } else if meta.path.is_ident("skip_serializing_if") {
                        let predicate: syn::LitStr = meta.value()?.parse()?;
                        assert_eq!(predicate.value(), "Option::is_none");
                        mode = "optional";
                    } else {
                        return Err(meta.error("unsupported pilot field attribute"));
                    }
                    Ok(())
                })
                .unwrap();
            }
            generated.push_str(&format!("{}: {mode},\n", field.ident.unwrap()));
        }
        generated.push_str("},\n");
    }
    generated.push_str("}\n");
    generated
}

fn macro_tokens(source: &str) -> String {
    let file = syn::parse_file(source).unwrap();
    let mut items = file.items.iter().filter_map(|item| match item {
        syn::Item::Macro(item) => Some(item),
        _ => None,
    });
    let item = items.next().expect("generated inventory macro");
    assert!(items.next().is_none());
    assert!(item.mac.path.is_ident("action_inventory"));
    item.mac.tokens.to_string()
}

#[test]
fn regenerate_entire_top_level_inventory_from_real_ast() {
    let generated = ast_inventory();
    assert_eq!(
        macro_tokens(&generated),
        macro_tokens(include_str!("action_schema_pilot_inventory_generated.rs"))
    );
    assert_eq!(VARIANTS.len(), 92);
    eprintln!(
        "action-schema-pilot generated_top_level_lines={} variants={}",
        generated.lines().count(),
        VARIANTS.len()
    );
}

fn rotation_sample(bootstrap: bool) -> Action {
    let auth = serde_json::json!({
        "schema_version":1,"world_id":"pilot","chain_id":"pilot","genesis_digest":"genesis",
        "parent_position":1,"parent_record_id":"parent","parent_state_root":"root",
        "policy_digest":"policy","controller_account_id":"controller","nonce":1,
        "valid_from_position":1,"valid_through_position":10,"signatures":{}
    });
    let mut body = serde_json::json!({
        "schema_version":1,"authorization":auth,"rotation_id":"rotation","node_id":"node",
        "expected_generation":1,"old_public_key_hex":"old","new_public_key_hex":"new",
        "decision_height":1,"activation_height":2,"target_epoch":1
    });
    let tag = if bootstrap {
        body["bootstrap_registry_digest_hex"] = "registry".into();
        body["bootstrap_public_key_hex"] = "bootstrap".into();
        "RotateGovernanceBootstrapFinalityKeyV1"
    } else {
        body["candidate_id"] = "candidate".into();
        "RotateGovernanceValidatorFinalityKeyV1"
    };
    // Structural wire examples only; these are not signed or authorized.
    serde_json::from_value(serde_json::json!({
        "type":tag,"data":{"controller_account_id":"controller","body":body,
        "old_key_proof":{"schema_version":1,"role":"OldKeyAuthorization","signature_hex":"old"},
        "new_key_proof":{"schema_version":1,"role":"NewKeyPossession","signature_hex":"new"}}
    }))
    .unwrap()
}

#[test]
fn generated_top_level_construction_matches_all_92_real_wire_variants() {
    let original = std::fs::read(
        agent_source().join("test_data/action_serde_legacy_v1/action-all-variants-v1.json"),
    )
    .unwrap();
    let mut actions: Vec<Action> = serde_json::from_slice(&original).unwrap();
    assert_eq!(actions.len(), 90);
    actions.extend([rotation_sample(false), rotation_sample(true)]);
    let mut seen = BTreeSet::new();
    let pool = MemoryBudget::new(1 << 20, 0).unwrap();
    for expected in actions {
        let name = variant_name(&expected);
        assert!(seen.insert(name), "duplicate sample {name}");
        let bytes = encode_canonical_cbor(&expected).unwrap();
        let meter = Meter::new(&pool, usize::MAX);
        let actual = oracle_decode(&bytes, &meter).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert_eq!(actual, expected, "{name}");
        assert_eq!(encode_canonical_cbor(&actual).unwrap(), bytes, "{name}");
        // Independent current WorldService consumer: legacy bare Action wire.
        use oasis7_client_api::consensus_action_wire::ConsensusPayloadBodyViewV1;
        let legacy =
            crate::consensus_action_payload::decode_consensus_action_payload_envelope(&bytes)
                .unwrap();
        assert_eq!(legacy.body.runtime_action(), Some(&expected), "{name}");
    }
    assert_eq!(seen, VARIANTS.iter().copied().collect());
}
