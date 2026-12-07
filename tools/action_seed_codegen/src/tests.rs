use super::*;
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_owned()
}
fn model() -> Model {
    Model::load(&root()).unwrap()
}
#[test]
fn committed_decoder_and_manifest_are_regenerated_from_the_current_original_types() {
    // Temporary fail-closed inspection after the serde_json security upgrade.
    if let Err(error) = produce(&root(), true, false) {
        eprintln!("security-upgraded frame regeneration rejected: {error}");
        if let Err(error) = produce(&root(), false, true) {
            eprintln!("security-upgraded Action inspection rejected: {error}");
        }
        if let Err(error) = super::wire_profile::inspect(&root()) {
            eprintln!("security-upgraded wire inspection rejected: {error}");
        }
        panic!("explicit semantic review and regeneration required");
    }
}
#[test]
fn all_current_types_close_and_an_original_new_variant_is_not_a_handwritten_whitelist() {
    crate::run_on_cached_test_worker(|| {
        let mut m = model();
        assert_eq!(m.closure().unwrap().len(), 195);
        let (_, Decl::Enum(action)) = m.types.get_mut("Action").unwrap() else {
            panic!("Action enum")
        };
        let item: syn::ItemEnum =
            syn::parse_str("enum Extra { NewBudgetCase { nested: Vec<Observation> } }").unwrap();
        action.variants.push(item.variants.first().unwrap().clone());
        let generated = m.generate().unwrap();
        assert!(generated.contains("NewBudgetCase"));
        assert!(generated.contains("Vec<oasis7_agent_api::world_action::Observation>"));
    });
}
#[test]
fn grant_json_uses_the_original_declarations_and_rejects_unreviewed_representation_changes() {
    crate::run_on_cached_test_worker(|| {
        let m = model();
        assert_eq!(m.closure().unwrap().len(), 195);
        assert_eq!(m.closure_from(&["CapabilityGrantV2"]).unwrap().len(), 5);
        assert_eq!(m.source_closure().unwrap().len(), 195);
        let mut extended = m.clone();
        let (_, Decl::Struct(grant)) = extended.types.get_mut("CapabilityGrantV2").unwrap() else {
            panic!("Grant declaration")
        };
        let candidate: syn::ItemStruct =
            syn::parse_str("struct Extra { #[serde(default)] pub extra_note: Option<String> }")
                .unwrap();
        let Fields::Named(fields) = &mut grant.fields else {
            panic!("named Grant fields")
        };
        fields
            .named
            .push(candidate.fields.iter().next().unwrap().clone());
        assert!(
            extended
                .generate_grant_json()
                .unwrap()
                .contains("extra_note")
        );
        let mut strict = m.clone();
        let (_, Decl::Struct(grant)) = strict.types.get_mut("CapabilityGrantV2").unwrap() else {
            panic!("Grant declaration")
        };
        grant
            .attrs
            .push(syn::parse_quote!(#[serde(deny_unknown_fields)]));
        assert!(
            strict
                .generate_grant_json()
                .unwrap_err()
                .contains("representation")
        );
        let mut implicit = m;
        let (_, Decl::Struct(grant)) = implicit.types.get_mut("CapabilityGrantV2").unwrap() else {
            panic!("Grant declaration")
        };
        let candidate: syn::ItemStruct =
            syn::parse_str("struct Extra { pub tail: Option<String> }").unwrap();
        let Fields::Named(fields) = &mut grant.fields else {
            panic!("named Grant fields")
        };
        fields
            .named
            .push(candidate.fields.iter().next().unwrap().clone());
        assert!(
            implicit
                .generate_grant_json()
                .unwrap_err()
                .contains("sequence default")
        );
    });
}
#[test]
fn unsupported_attributes_types_and_manual_deserializers_never_fallback() {
    crate::run_on_cached_test_worker(|| {
        for field in [
            "#[serde(flatten)] pub future: String",
            "pub future: std::sync::Arc<String>",
            "#[serde(skip_serializing_if=\"allocating_predicate\")] pub future: String",
        ] {
            let mut m = model();
            let (_, Decl::Struct(s)) = m.types.get_mut("Observation").unwrap() else {
                panic!()
            };
            let candidate: syn::ItemStruct =
                syn::parse_str(&format!("pub struct Extra {{{field}}}")).unwrap();
            let Fields::Named(fields) = &mut s.fields else {
                panic!()
            };
            fields
                .named
                .push(candidate.fields.iter().next().unwrap().clone());
            assert!(m.generate().is_err(), "{field}");
        }
        let mut m = model();
        let (_, Decl::Struct(s)) = m.types.get_mut("Observation").unwrap() else {
            panic!()
        };
        s.attrs.retain(|a| !a.path().is_ident("derive"));
        assert!(m.generate().unwrap_err().contains("manual Deserialize"));
    });
}
#[test]
fn unsafe_default_ordering_and_drop_paths_require_an_explicit_new_contract() {
    crate::run_on_cached_test_worker(|| {
        let mut m = model();
        m.manual_defaults.insert("ModuleAbiContract".into());
        assert!(m.generate().unwrap_err().contains("manual Default"));
        let mut m = model();
        m.manual_order.insert("OrganizationEstateScopeV1".into());
        assert!(m.generate().unwrap_err().contains("key ordering"));
        let mut m = model();
        m.manual_drop.insert("Observation".into());
        assert!(m.generate().unwrap_err().contains("Drop"));
    });
}
#[test]
fn default_function_must_remain_a_same_source_pure_scalar_expression() {
    crate::run_on_cached_test_worker(|| {
        let mut m = model();
        let (_, value) = m
            .defaults
            .iter_mut()
            .find(|((_, n), _)| n == "default_logistics_capacity_units")
            .unwrap();
        *value = syn::parse_str("allocating_callback()").unwrap();
        assert!(m.generate().unwrap_err().contains("pure supported scalar"));
    });
}
#[test]
fn reviewed_custom_semantics_change_even_if_serde_attributes_do_not() {
    crate::run_on_cached_test_worker(|| {
        let m = model();
        let expected = std::fs::read_to_string(
            root().join("tools/action_seed_codegen/semantic_contracts.txt"),
        )
        .unwrap();
        for node in [
            "MaterialLedgerId.TryFrom",
            "MaterialLedgerId.Serialize",
            "MaterialLedgerId.Display",
            "GeoPos.into_i64",
            "GovernanceAuthorizationV1.unique_signatures",
            "GameplayContract.Default",
            "ModuleSchemaDeclarations.is_empty",
        ] {
            let mut changed = m.clone();
            changed
                .semantics
                .get_mut(node)
                .unwrap()
                .push_str(" changed-semantic-node");
            let actual = changed
                .semantics
                .iter()
                .map(|(n, s)| format!("{n} {}\n", blake3::hash(s.as_bytes()).to_hex()))
                .collect::<String>();
            assert_ne!(actual, expected, "{node}");
        }
    });
}

#[test]
fn primitive_and_json_aliases_are_read_from_the_original_ast_and_unknown_changes_fail_closed() {
    let items = syn::parse_file("type ActionId = u64; mod types { pub type WorldTime = u64; } use serde_json::Value as JsonValue;").unwrap();
    let mut aliases = Vec::new();
    collect_aliases(&items.items, &mut aliases).unwrap();
    assert!(aliases.contains(&("ActionId".into(), "u64".into())));
    assert!(aliases.contains(&("WorldTime".into(), "u64".into())));
    assert!(aliases.contains(&("JsonValue".into(), "serde_json::Value".into())));
    for source in [
        "type ActionId = Vec<u64>;",
        "type ActionId = u32;",
        "use allocating::Value as JsonValue;",
        "#[cfg(future)] type WorldTime = u64;",
    ] {
        let items = syn::parse_file(source).unwrap();
        assert!(
            collect_aliases(&items.items, &mut Vec::new()).is_err(),
            "{source}"
        );
    }
}

#[test]
fn every_custom_serializer_and_procedural_declaration_requires_review() {
    crate::run_on_cached_test_worker(|| {
        let mut m = model();
        let (_, Decl::Struct(s)) = m.types.get_mut("Observation").unwrap() else {
            panic!()
        };
        s.attrs.retain(|a| !a.path().is_ident("derive"));
        s.attrs
            .push(syn::parse_quote!(#[derive(Debug, Clone, PartialEq, Deserialize)]));
        assert!(
            m.generate()
                .unwrap_err()
                .contains("manual Serialize Observation")
        );
        for attr in [
            syn::parse_quote!(#[allocating_transform]),
            syn::parse_quote!(#[derive(AllocatingDrop)]),
            syn::parse_quote!(#[unknown::allow(dead_code)]),
        ] {
            let mut m = model();
            let (_, Decl::Struct(s)) = m.types.get_mut("Observation").unwrap() else {
                panic!()
            };
            s.attrs.push(attr);
            assert!(m.generate().is_err());
        }
    });
}

#[test]
fn serde_attributes_are_admitted_only_at_the_implemented_site_and_type_kind() {
    crate::run_on_cached_test_worker(|| {
        for attribute in [
            syn::parse_quote!(#[serde(into="String")]),
            syn::parse_quote!(#[serde(rename_all="snake_case")]),
            syn::parse_quote!(#[serde(default)]),
        ] {
            let mut m = model();
            let (_, Decl::Struct(item)) = m.types.get_mut("Observation").unwrap() else {
                panic!()
            };
            item.attrs.push(attribute);
            assert!(m.generate().is_err());
        }
        for attribute in [
            syn::parse_quote!(#[serde(into="String",try_from="String")]),
            syn::parse_quote!(#[serde(default)]),
            syn::parse_quote!(#[serde(rename_all="camelCase")]),
        ] {
            assert!(site_attrs(&[attribute], Site::Enum("Unreviewed")).is_err());
        }
        assert!(
            site_attrs(
                &[syn::parse_quote!(#[serde(into="String",try_from="String")])],
                Site::Enum("MaterialLedgerId")
            )
            .is_ok()
        );
        assert!(site_attrs(&[syn::parse_quote!(#[serde(tag="kind")])], Site::Field).is_err());
        assert!(site_attrs(&[syn::parse_quote!(#[serde(default)])], Site::Variant).is_err());
    });
}

#[test]
fn unreviewed_flatten_field_callbacks_cannot_be_ignored() {
    crate::run_on_cached_test_worker(|| {
        let mut m = model();
        let (_, Decl::Struct(event)) = m.types.get_mut("ModuleEvent").unwrap() else {
            panic!("ModuleEvent source")
        };
        let field = event
            .fields
            .iter_mut()
            .find(|f| f.ident.as_ref().is_some_and(|name| name == "kind"))
            .unwrap();
        field
            .attrs
            .push(syn::parse_quote!(#[serde(deserialize_with="unreviewed_flatten_parser")]));
        assert!(
            m.generate().is_err(),
            "flatten callback bypassed the reviewed field contract"
        );
    });
}
