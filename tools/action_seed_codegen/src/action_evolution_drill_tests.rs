//! #8341 (F) anti-regression evolution drill for Action single-source codegen.
//!
//! Proves in-memory (without committing any fake `Action` variant into product
//! code) that:
//! 1. Adding a realistic ordinary `Action` variant regenerates all three
//!    generated outlets (paid DATA decoder, adjacent-tag `Serialize`, and
//!    `action_kind_label`) with zero manual infrastructure touchpoints beyond
//!    explicit stable metadata (`LOCKED_ACTION_TAGS`, `LOCKED_ACTION_KIND_LABELS`).
//! 2. Mutating a nested domain struct referenced by `Action` regenerates the
//!    paid DATA decoder automatically with zero manual infrastructure touchpoints.
//! 3. Unreviewed variant additions or unsupported `#[serde(...)]` attributes
//!    fail closed across all generators.
//! 4. All committed generated outlets parse cleanly as Rust syntax and stay
//!    under the 1,200-line file-size cap.
use super::*;
use std::path::PathBuf;

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_owned()
}

fn drill_ordinary_action_variant() -> syn::Variant {
    let item: syn::ItemEnum = syn::parse_str(
        r#"
        enum Drill {
            DrillInspectDepot {
                inspector_agent_id: String,
                depot_id: String,
                batch_limit: u32,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                optional_memo: Option<String>,
                observations: Vec<Observation>,
            }
        }
        "#,
    )
    .expect("parse drill variant");
    item.variants.into_iter().next().unwrap()
}

#[test]
fn new_ordinary_action_regenerates_all_codegen_outlets_with_zero_infrastructure_touchpoints() {
    crate::run_on_cached_test_worker(|| {
        let mut model = Model::load(&workspace_root()).expect("load live Action model");
        let new_variant = drill_ordinary_action_variant();

        let action_enum = {
            let (_, Decl::Enum(action)) = model.types.get_mut("Action").expect("Action enum")
            else {
                panic!("expected Action to be an enum");
            };
            action.variants.push(new_variant);
            action.clone()
        };

        // 1. Paid DATA decoder regenerates with zero manual allowlist updates.
        let decoder_src = model.generate().expect("regenerate paid DATA decoder");
        syn::parse_file(&decoder_src).expect("decoder output must parse as valid Rust");
        assert!(decoder_src.contains("DrillInspectDepot"));
        assert!(decoder_src.contains("inspector_agent_id"));
        assert!(decoder_src.contains("depot_id"));
        assert!(decoder_src.contains("batch_limit"));
        assert!(decoder_src.contains("optional_memo"));
        assert!(decoder_src.contains("Vec<oasis7_agent_api::world_action::Observation>"));

        // 2. Action Serialize regenerates all 4 split files once the explicit
        //    stable ABI tag entry is reviewed.
        let mut tags = action_serialize_gen::LOCKED_ACTION_TAGS_FOR_TEST.to_vec();
        let next_index = tags.len() as u32;
        tags.push((next_index, "DrillInspectDepot"));
        let [serializer_src, head_src, tail_src, payloads_src] =
            action_serialize_gen::render_all_for_tags(&action_enum, &tags)
                .expect("regenerate Action Serialize files");
        for (label, src) in [
            ("generated_action_serialize.rs", &serializer_src),
            ("generated_action_serialize_head.rs", &head_src),
            ("generated_action_serialize_tail.rs", &tail_src),
            ("generated_action_serialize_payloads.rs", &payloads_src),
        ] {
            syn::parse_file(src).unwrap_or_else(|e| panic!("{label} failed to parse: {e}"));
        }
        assert!(serializer_src.contains(&format!(
            "GeneratedActionTag {{ index: {next_index}, name: \"DrillInspectDepot\" }}"
        )));
        assert!(tail_src.contains("Action::DrillInspectDepot {"));
        assert!(tail_src.contains(&format!("ACTION_TAGS[{next_index}]")));
        assert!(payloads_src.contains("pub(super) struct DrillInspectDepotPayload<'a>"));
        assert!(payloads_src.contains("#[serde(skip_serializing_if = \"Option::is_none\")]"));
        assert!(payloads_src.contains("pub(super) optional_memo: &'a Option < String >,"));

        // 3. Runtime action_kind_label regenerates once the explicit stable
        //    route label entry is reviewed.
        let mut labels = action_labels_gen::LOCKED_ACTION_KIND_LABELS_FOR_TEST.to_vec();
        labels.push((
            next_index,
            "DrillInspectDepot",
            "action.drill.inspect_depot",
        ));
        let labels_src = action_labels_gen::render_for_table(&action_enum, &labels)
            .expect("regenerate action_kind_label");
        syn::parse_file(&labels_src).expect("labels output must parse as valid Rust");
        assert!(
            labels_src
                .contains("Action::DrillInspectDepot { .. } => \"action.drill.inspect_depot\",")
        );
    });
}

#[test]
fn nested_domain_struct_field_mutation_regenerates_decoder_with_zero_infrastructure_touchpoints() {
    crate::run_on_cached_test_worker(|| {
        let mut model = Model::load(&workspace_root()).expect("load live Action model");
        let extra: syn::ItemStruct = syn::parse_str(
            r#"
            struct Extra {
                #[serde(default)]
                pub telemetry_tag: Option<String>,
                pub revision: u64,
            }
            "#,
        )
        .expect("parse extra nested fields");

        let (_, Decl::Struct(observation)) = model
            .types
            .get_mut("Observation")
            .expect("Observation struct in Action closure")
        else {
            panic!("expected Observation to be a struct");
        };
        let Fields::Named(fields) = &mut observation.fields else {
            panic!("expected Observation to have named fields");
        };
        for field in extra.fields {
            fields.named.push(field);
        }

        // Nested domain struct mutation requires zero changes to locked Action
        // tag/label tables and zero manual codec/budget glue.
        let decoder_src = model
            .generate()
            .expect("regenerate decoder after nested mutation");
        syn::parse_file(&decoder_src).expect("mutated decoder must parse as valid Rust");
        assert!(decoder_src.contains("telemetry_tag"));
        assert!(decoder_src.contains("revision"));

        let (_, Decl::Enum(action_enum)) = model.types.get("Action").expect("Action enum") else {
            panic!("expected Action to be an enum");
        };
        action_serialize_gen::render_all_for_tags(
            action_enum,
            action_serialize_gen::LOCKED_ACTION_TAGS_FOR_TEST,
        )
        .expect("Action Serialize remains valid without touching locked tags");
        action_labels_gen::render_for_table(
            action_enum,
            action_labels_gen::LOCKED_ACTION_KIND_LABELS_FOR_TEST,
        )
        .expect("action_kind_label remains valid without touching locked labels");
    });
}

#[test]
fn unreviewed_action_addition_or_serde_attribute_fails_closed_across_generators() {
    crate::run_on_cached_test_worker(|| {
        let mut model = Model::load(&workspace_root()).expect("load live Action model");
        let mut unreviewed_variant = drill_ordinary_action_variant();

        // Fail-closed 1: adding a variant without updating locked tag/label tables.
        let action_with_unreviewed = {
            let (_, Decl::Enum(action)) = model.types.get("Action").expect("Action enum") else {
                panic!("expected Action to be an enum");
            };
            let mut cloned = action.clone();
            cloned.variants.push(unreviewed_variant.clone());
            cloned
        };
        assert!(
            action_serialize_gen::render_all_for_tags(
                &action_with_unreviewed,
                action_serialize_gen::LOCKED_ACTION_TAGS_FOR_TEST,
            )
            .unwrap_err()
            .contains("variant count mismatch")
        );
        assert!(
            action_labels_gen::render_for_table(
                &action_with_unreviewed,
                action_labels_gen::LOCKED_ACTION_KIND_LABELS_FOR_TEST,
            )
            .unwrap_err()
            .contains("variant count mismatch")
        );

        // Fail-closed 2: unreviewed #[serde(flatten)] on a new Action field
        // is rejected by both the paid DATA decoder and Action Serialize generator.
        let Fields::Named(fields) = &mut unreviewed_variant.fields else {
            panic!("expected named fields");
        };
        fields.named[0]
            .attrs
            .push(syn::parse_quote!(#[serde(flatten)]));

        let action_with_bad_attr = {
            let (_, Decl::Enum(action)) = model.types.get_mut("Action").expect("Action enum")
            else {
                panic!("expected Action to be an enum");
            };
            action.variants.push(unreviewed_variant);
            action.clone()
        };

        assert!(
            model.generate().is_err(),
            "decoder must reject unreviewed #[serde(flatten)] on new Action field"
        );
        let mut tags = action_serialize_gen::LOCKED_ACTION_TAGS_FOR_TEST.to_vec();
        tags.push((tags.len() as u32, "DrillInspectDepot"));
        assert!(
            action_serialize_gen::render_all_for_tags(&action_with_bad_attr, &tags).is_err(),
            "Action Serialize generator must reject unreviewed #[serde(flatten)] on new Action field"
        );
    });
}

#[test]
fn committed_generated_outlets_parse_cleanly_and_respect_file_size_cap() {
    crate::run_on_cached_test_worker(|| {
        let root = workspace_root();
        produce(&root, true, false).expect("all committed generated outlets must be in sync");

        for rel in [
            "crates/oasis7_agent_api/src/world_action/generated_action_serialize.rs",
            "crates/oasis7_agent_api/src/world_action/generated_action_serialize_head.rs",
            "crates/oasis7_agent_api/src/world_action/generated_action_serialize_tail.rs",
            "crates/oasis7_agent_api/src/world_action/generated_action_serialize_payloads.rs",
            "crates/oasis7_runtime_kernel/src/world/generated_action_kind_labels.rs",
        ] {
            let content = std::fs::read_to_string(root.join(rel))
                .unwrap_or_else(|e| panic!("read {rel}: {e}"));
            let lines = content.lines().count();
            assert!(
                lines <= 1200,
                "{rel} exceeded 1200-line file-size cap ({lines} lines)"
            );
            syn::parse_file(&content)
                .unwrap_or_else(|e| panic!("committed {rel} failed to parse: {e}"));
        }
    });
}

#[test]
fn u128_and_decimal_u128_fields_regenerate_all_codegen_outlets() {
    crate::run_on_cached_test_worker(|| {
        let mut model = Model::load(&workspace_root()).expect("load live Action model");
        let item: syn::ItemEnum = syn::parse_str(
            r#"
            enum Drill {
                DrillFundTreasuryU128 {
                    funder_account_id: String,
                    raw_amount: u128,
                    #[serde(with = "crate::decimal_u128_wire")]
                    decimal_wire_amount: u128,
                    wire_amount: crate::game::DecimalU128,
                    #[serde(default, skip_serializing_if = "Option::is_none")]
                    optional_cap: Option<u128>,
                    #[serde(default, skip_serializing_if = "Option::is_none", with = "crate::decimal_u128_wire::option")]
                    optional_decimal_cap: Option<u128>,
                }
            }
            "#,
        )
        .expect("parse u128 drill variant");
        let new_variant = item.variants.into_iter().next().unwrap();
        let action_enum = {
            let (_, Decl::Enum(action)) = model.types.get_mut("Action").expect("Action enum")
            else {
                panic!("expected Action to be an enum");
            };
            action.variants.push(new_variant);
            action.clone()
        };

        let decoder_src = model
            .generate()
            .expect("regenerate paid DATA decoder with u128");
        syn::parse_file(&decoder_src).expect("u128 decoder output must parse");
        assert!(decoder_src.contains("DrillFundTreasuryU128"));
        assert!(decoder_src.contains("u128"));
        assert!(decoder_src.contains("oasis7_agent_api::game::DecimalU128"));

        let mut tags = action_serialize_gen::LOCKED_ACTION_TAGS_FOR_TEST.to_vec();
        let next_index = tags.len() as u32;
        tags.push((next_index, "DrillFundTreasuryU128"));
        let [serializer_src, head_src, tail_src, payloads_src] =
            action_serialize_gen::render_all_for_tags(&action_enum, &tags)
                .expect("regenerate Action Serialize with u128");
        for src in [&serializer_src, &head_src, &tail_src, &payloads_src] {
            syn::parse_file(src).expect("serialized output must parse");
        }
        assert!(payloads_src.contains("pub(super) raw_amount: &'a u128,"));
        assert!(payloads_src.contains("#[serde(with = \"crate::decimal_u128_wire::ref_wire\")]"));
        assert!(payloads_src.contains("#[serde(with = \"crate::decimal_u128_wire::option_ref\")]"));
        let parsed_payloads = syn::parse_file(&payloads_src).unwrap();
        for item in &parsed_payloads.items {
            if let syn::Item::Struct(st) = item {
                for f in &st.fields {
                    crate::site_attrs(&f.attrs, crate::Site::Field)
                        .expect("generated ref_wire attrs must pass site_attrs");
                }
            }
        }
    });
}
