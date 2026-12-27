use super::*;
use syn::parse::Parser as _;
fn load_model() -> Model {
    Model::load_for_owned_graph(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap(),
    )
    .unwrap()
}
#[test]
fn graph_clone_must_be_the_original_derived_implementation() {
    crate::run_on_cached_test_worker(|| {
        let mut model = load_model();
        model.manual_clone.insert("Action".into());
        let (_, decl) = &model.types["Action"];
        assert!(
            audit(&model, "Action", decl)
                .unwrap_err()
                .contains("Clone/clone_from")
        );
        let mut model = load_model();
        let (_, decl) = model.types.get_mut("Action").unwrap();
        let Decl::Enum(en) = decl else {
            panic!("Action enum")
        };
        en.attrs.retain(|a| !a.path().is_ident("derive"));
        let (_, decl) = &model.types["Action"];
        assert!(
            audit(&model, "Action", decl)
                .unwrap_err()
                .contains("Clone/clone_from")
        );
    });
}
#[test]
fn graph_storage_fields_do_not_follow_serde_skip() {
    crate::run_on_cached_test_worker(|| {
        let mut model = load_model();
        let (path, decl) = model.types.get_mut("RuleDecisionRecord").unwrap();
        let path = path.clone();
        let Decl::Struct(st) = decl else {
            panic!("record struct")
        };
        let field = st
            .fields
            .iter_mut()
            .find(|f| f.ident.as_ref().is_some_and(|i| i == "notes"))
            .unwrap();
        field.attrs.push(syn::parse_quote!(#[serde(skip)]));
        let storage = st.fields.clone();
        let actual = fields(&model, &path, &storage).unwrap();
        assert!(actual.contains("notes:"));
        assert!(actual.contains("Vec"));
    });
}

#[test]
fn industrial_quote_and_order_graphs_include_claim_cost_and_serde_skipped_storage() {
    crate::run_on_cached_test_worker(|| {
        let model = load_model();
        let quote_closure = model.closure_from(&["AgentManufacturingQuoteV1"]).unwrap();
        assert!(quote_closure.contains("AgentClaimCostQuote"));

        let generated = render(&model)
            .unwrap()
            .values()
            .cloned()
            .collect::<String>();
        let (_, Decl::Struct(order)) = &model.types["AgentIndustrialOrderV1"] else {
            panic!("industrial order struct")
        };
        for field in &order.fields {
            let name = field.ident.as_ref().unwrap();
            assert!(
                generated.contains(&format!("{name}:")),
                "missing order.{name}"
            );
        }
        let (_, Decl::Struct(claim_cost)) = &model.types["AgentClaimCostQuote"] else {
            panic!("claim cost struct")
        };
        for field in &claim_cost.fields {
            let name = field.ident.as_ref().unwrap();
            assert!(
                generated.contains(&format!("{name}:")),
                "missing claim_cost.{name}"
            );
        }
    });
}

#[test]
fn generated_parts_cover_the_actual_domain_and_rule_declarations() {
    crate::run_on_cached_test_worker(|| {
        let model = load_model();
        let parts = render_parts(&model).unwrap();
        let (_, Decl::Enum(domain)) = &model.types["DomainEvent"] else {
            panic!("DomainEvent enum")
        };
        for variant in &domain.variants {
            assert!(parts.contains(&format!("{}{{", variant.ident)));
        }
        assert!(parts.contains("RuleDecisionRecordParts"));
        assert!(parts.contains("ActionOverrideRecordParts"));
        assert!(parts.contains("TickTextList<'a>"));
        assert!(!parts.contains("Serde"));
    });
}

#[test]
fn first_construction_parts_borrow_optional_actions_and_text_lists() {
    crate::run_on_cached_test_worker(|| {
        let model = load_model();
        let parts = render_parts(&model).unwrap();
        assert!(parts.contains("Option<&'a crate::events::Action>"));
        assert!(parts.contains("TickTextList<'a>"));
        assert!(!parts.contains("override_action:(&'a Option"));
    });
}

#[test]
fn bootstrap_is_exclusive_to_normal_generation() {
    let root = std::env::temp_dir().join(format!("o7-owned-bootstrap-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let path =
        root.join("crates/oasis7_world_state_owned_graph/src/typed_owned_graph/generated/mod.rs");
    assert!(
        bootstrap(&root, true, false)
            .unwrap_err()
            .contains("output missing")
    );
    assert!(!path.exists());
    assert!(
        bootstrap(&root, false, true)
            .unwrap_err()
            .contains("output missing")
    );
    assert!(!path.exists());
    let guard = bootstrap(&root, false, false).unwrap();
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("Incomplete generator bootstrap")
    );
    drop(guard);
    assert!(!path.exists());
    std::fs::write(&path, "existing").unwrap();
    bootstrap(&root, false, false).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "existing");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn body_parts_cover_every_real_payload_and_do_not_invent_heapless_lifetimes() {
    crate::run_on_cached_test_worker(|| {
        let model = load_model();
        let parts = render_parts(&model).unwrap();
        let (_, Decl::Enum(body)) = &model.types["WorldEventBody"] else {
            panic!("body");
        };
        assert_eq!(body.variants.len(), 17);
        for variant in &body.variants {
            assert!(parts.contains(&format!("{}:", variant.ident)));
        }
        assert!(parts.contains("pub struct SnapshotMetaParts {"));
        assert!(parts.contains("pub struct ProductValidationDeliveryCursorParts {"));
        assert!(!parts.contains("struct SnapshotMetaParts<'a>"));
        assert!(parts.contains("pub state:&'a [u8]"));
        assert!(parts.contains("tick_body_parts!"));
    });
}

#[test]
fn exact_legacy_index_migration_restores_failure_but_never_a_new_index() {
    let root = std::env::temp_dir().join(format!("o7-owned-migration-{}", std::process::id()));
    let directory =
        root.join("crates/oasis7_world_state_owned_graph/src/typed_owned_graph/generated");
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("mod.rs");
    let legacy = directory.join("parts.rs");
    let original = format!("{GENERATED}use super::*;\nmod parts;\npub use parts::*;\n");
    std::fs::write(&path, &original).unwrap();
    std::fs::write(
        &legacy,
        format!("{GENERATED}pub enum WorldEventBodyParts<'a>{{Domain(&'a str)}}"),
    )
    .unwrap();
    drop(bootstrap(&root, true, false).unwrap());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    drop(bootstrap(&root, false, true).unwrap());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    {
        let _guard = bootstrap(&root, false, false).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), INCOMPLETE);
        assert!(legacy.exists());
    }
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    {
        let _guard = bootstrap(&root, false, false).unwrap();
        std::fs::write(&path, "new complete index").unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "new complete index"
    );
    // Even a matching former index cannot authorize migration of non-generated content.
    std::fs::write(&path, &original).unwrap();
    std::fs::write(&legacy, "pub enum WorldEventBodyParts {}").unwrap();
    drop(bootstrap(&root, false, false).unwrap());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn parts_split_at_complete_items_under_the_repository_file_cap() {
    crate::run_on_cached_test_worker(|| {
        let files = render(&load_model()).unwrap();
        assert!(!files.contains_key("parts.rs"));
        let parts: Vec<_> = files
            .iter()
            .filter(|(name, _)| name.starts_with("parts_"))
            .collect();
        assert!(parts.len() > 1);
        for (_, source) in parts {
            assert!(source.lines().count() <= 1200);
            syn::parse_file(source).unwrap();
        }
    });
}

#[test]
fn module_call_input_parts_follow_complete_abi_fields_and_all_caller_shapes() {
    crate::run_on_cached_test_worker(|| {
        let model = load_model();
        let parts = render_parts(&model).unwrap();
        for name in ["ModuleCallInput", "ModuleContext", "ModuleCallOrigin"] {
            let (_, Decl::Struct(st)) = &model.types[name] else {
                panic!("ABI struct");
            };
            assert!(parts.contains(&format!("pub struct {name}Parts<'a>")));
            for field in &st.fields {
                assert!(parts.contains(&format!("pub {}:", field.ident.as_ref().unwrap())));
            }
        }
        let (_, Decl::Enum(caller)) = &model.types["ModuleCallCaller"] else {
            panic!("caller enum");
        };
        assert_eq!(caller.variants.len(), 4);
        for variant in &caller.variants {
            let suffix = if matches!(variant.fields, Fields::Unit) {
                ","
            } else {
                "{"
            };
            assert!(parts.contains(&format!("{}{suffix}", variant.ident)));
        }
        assert!(parts.contains("pub ctx:ModuleContextParts<'a>"));
        assert!(parts.contains("pub origin:ModuleCallOriginParts<'a>"));
        assert!(parts.contains("pub caller:ModuleCallCallerParts<'a>"));
        for field in ["event", "action", "state"] {
            assert!(parts.contains(&format!("pub {field}:Option<&'a [u8]>")));
        }
        assert!(parts.contains("pub module_version:Option<&'a str>"));
        assert!(parts.contains("ModuleContextParts::borrow_fields(&source.ctx)"));
        let files = render(&model).unwrap();
        let all = files.values().cloned().collect::<String>();
        for name in [
            "ModuleCallInput",
            "ModuleContext",
            "ModuleCallOrigin",
            "ModuleCallCaller",
        ] {
            assert!(all.contains(&format!(":: {name}\n")));
        }
    });
}
#[test]
fn input_parts_include_skipped_new_storage_and_reject_unreviewed_clone_or_tuple() {
    crate::run_on_cached_test_worker(|| {
        let mut model = load_model();
        let (_, Decl::Struct(st)) = model.types.get_mut("ModuleContext").unwrap() else {
            panic!("context");
        };
        let mut field: Field = syn::Field::parse_named
            .parse_str("pub hidden_storage: String")
            .unwrap();
        field.attrs.push(syn::parse_quote!(#[serde(skip)]));
        let Fields::Named(fields) = &mut st.fields else {
            panic!("named");
        };
        fields.named.push(field);
        let parts = render_parts(&model).unwrap();
        assert!(parts.contains("pub hidden_storage:&'a str"));
        assert!(parts.contains("part_measure!(hidden_storage,text,w,d+1)"));
        assert!(parts.contains("hidden_storage:part_build!(self.hidden_storage,text)"));
        model.manual_clone.insert("ModuleCallInput".into());
        assert!(render(&model).unwrap_err().contains("Clone/clone_from"));
        let mut model = load_model();
        let (_, Decl::Enum(en)) = model.types.get_mut("ModuleCallCaller").unwrap() else {
            panic!("caller");
        };
        en.variants.push(syn::parse_quote!(UnknownTuple(String)));
        assert!(
            render_parts(&model)
                .unwrap_err()
                .contains("unsupported tuple")
        );
    });
}
#[test]
fn input_heapless_leaf_gaining_storage_becomes_nested_first_construction_parts() {
    crate::run_on_cached_test_worker(|| {
        let mut model = load_model();
        let (_, Decl::Struct(st)) = model.types.get_mut("ModuleLimits").unwrap() else {
            panic!("limits");
        };
        let Fields::Named(fields) = &mut st.fields else {
            panic!("named");
        };
        fields.named.push(
            syn::Field::parse_named
                .parse_str("new_storage: String")
                .unwrap(),
        );
        let parts = render_parts(&model).unwrap();
        assert!(parts.contains("pub struct ModuleLimitsParts<'a>"));
        assert!(parts.contains("pub limits:ModuleLimitsParts<'a>"));
        assert!(parts.contains("pub new_storage:&'a str"));
    });
}

#[test]
fn effect_origin_first_construction_parts_follow_all_real_variants() {
    crate::run_on_cached_test_worker(|| {
        let model = load_model();
        let parts = render_parts(&model).unwrap();
        let (_, Decl::Enum(origin)) = &model.types["EffectOrigin"] else {
            panic!("origin");
        };
        assert_eq!(origin.variants.len(), 4);
        for variant in &origin.variants {
            let suffix = if matches!(variant.fields, Fields::Unit) {
                ","
            } else {
                "{"
            };
            assert!(parts.contains(&format!("{}{suffix}", variant.ident)));
        }
        assert!(parts.contains("tick_enum_parts!(EffectOriginParts,crate::effect::EffectOrigin"));
        assert!(parts.contains("pub origin:EffectOriginParts<'a>"));
        assert!(parts.contains("EffectOriginParts::borrow_fields(&source.origin)"));
        assert!(!parts.contains("pub origin:&'a crate::effect::EffectOrigin"));
    });
}
#[test]
fn effect_parts_cover_new_skipped_origin_storage_and_reject_unknown_clone_or_tuple() {
    crate::run_on_cached_test_worker(|| {
        let mut model = load_model();
        let (_, Decl::Enum(en)) = model.types.get_mut("EffectOrigin").unwrap() else {
            panic!("origin");
        };
        let Fields::Named(fields) = &mut en
            .variants
            .iter_mut()
            .find(|v| v.ident == "Module")
            .unwrap()
            .fields
        else {
            panic!("module");
        };
        let mut field = syn::Field::parse_named
            .parse_str("new_storage: String")
            .unwrap();
        field.attrs.push(syn::parse_quote!(#[serde(skip)]));
        fields.named.push(field);
        let parts = render_parts(&model).unwrap();
        assert!(parts.contains("new_storage:(&'a str,text,text)"));
        assert!(parts.contains("new_storage=>new_storage.as_str()"));
        model.manual_clone.insert("EffectOrigin".into());
        assert!(
            render_parts(&model)
                .unwrap_err()
                .contains("Clone/clone_from")
        );
        let mut model = load_model();
        let (_, Decl::Enum(en)) = model.types.get_mut("EffectOrigin").unwrap() else {
            panic!("origin");
        };
        en.variants.push(syn::parse_quote!(UnknownTuple(String)));
        assert!(
            render_parts(&model)
                .unwrap_err()
                .contains("unsupported tuple")
        );
    });
}

#[test]
fn reject_reason_parts_follow_the_complete_source_enum_and_borrow_fields() {
    crate::run_on_cached_test_worker(|| {
        let model = load_model();
        let parts = render_parts(&model).unwrap();
        let (_, Decl::Enum(reason)) = &model.types["RejectReason"] else {
            panic!("reject reason enum");
        };
        let reason_block = parts
            .split("tick_enum_parts!(RejectReasonParts")
            .nth(1)
            .expect("generated RejectReason Parts")
            .split("});")
            .next()
            .expect("generated RejectReason variants");
        for variant in &reason.variants {
            assert!(
                reason_block.contains(&format!("{}{{", variant.ident)),
                "missing source variant {}",
                variant.ident
            );
            if let Fields::Named(fields) = &variant.fields {
                for field in &fields.named {
                    assert!(
                        reason_block.contains(&format!("{}:", field.ident.as_ref().unwrap())),
                        "missing field {}::{}",
                        variant.ident,
                        field.ident.as_ref().unwrap()
                    );
                }
            }
        }
        assert!(parts.contains(
            "ActionRejected{action_id:(u64,scalar,scalar),reason:(RejectReasonParts<'a>,nested_parts,nested_parts),},"
        ));
        assert!(parts.contains("reason=>RejectReasonParts::borrow_fields(reason)"));
        assert!(parts.contains("notes:(TickTextList<'a>,texts,texts)"));
        assert!(!parts.contains("reason:(&'a oasis7_agent_api::world_quote::RejectReason"));

        // A source-model variant and dynamic field added after generator startup
        // must flow through the same closure. This prevents a parallel hand list
        // from silently going stale when the API enum changes.
        let mut changed = load_model();
        let (_, Decl::Enum(reason)) = changed.types.get_mut("RejectReason").unwrap() else {
            panic!("reject reason enum");
        };
        reason
            .variants
            .push(syn::parse_quote!(GeneratorDriftProbe { payload: String }));
        let changed_parts = render_parts(&changed).unwrap();
        assert!(changed_parts.contains("GeneratorDriftProbe{payload:(&'a str,text,text),}"));
        assert!(changed_parts.contains("payload=>payload.as_str()"));
    });
}

#[test]
fn extracted_clone_impls_and_inherent_methods_reach_owned_graph_rejection() {
    crate::run_on_cached_test_worker(|| {
        let rel = Path::new("crates/oasis7_agent_api/src/world_action/clone_audit_fixture.rs");
        for source in [
            "impl Clone for Action { fn clone(&self) -> Self { loop {} } }",
            "impl core::clone::Clone for Action { fn clone(&self) -> Self { loop {} } }",
            "impl Action { fn clone(&self) -> Self { loop {} } }",
            "impl Action { fn clone_from(&mut self, _source: &Self) {} }",
        ] {
            let extracted = crate::extract_model_file(rel, source).unwrap();
            assert!(extracted.manual_clone.contains("Action"), "missed {source}");
            let mut model = load_model();
            model.absorb_model_file(rel, extracted).unwrap();
            let (_, decl) = &model.types["Action"];
            assert!(
                audit(&model, "Action", decl)
                    .unwrap_err()
                    .contains("Clone/clone_from")
            );
        }
    });
}

#[test]
fn extracted_clone_audit_cache_tracks_source_content_and_preserves_other_sets() {
    crate::run_on_cached_test_worker(|| {
        let rel =
            Path::new("crates/oasis7_agent_api/src/world_action/clone_audit_cache_fixture.rs");
        let plain = "impl Action { fn unrelated(&self) {} }";
        let changed = "impl Action { fn clone_from(&mut self, _source: &Self) {} }";
        for source in [plain, changed, changed, plain] {
            let actual = crate::extract_model_file(rel, source).unwrap();
            let uncached = crate::extract_model_file_uncached(rel, source).unwrap();
            assert_eq!(actual.manual_clone, uncached.manual_clone);
            assert_eq!(actual.manual_clone.contains("Action"), source == changed);
        }
        let source = "impl Default for Action { fn default()->Self { loop {} } }
            impl Drop for Action { fn drop(&mut self) {} }
            impl PartialOrd for Action { fn partial_cmp(&self, _other:&Self)->Option<core::cmp::Ordering> { None } }
            impl Action { fn clone_from(&mut self, _source:&Self) {} }";
        let extracted = crate::extract_model_file(rel, source).unwrap();
        let mut model = load_model();
        model.absorb_model_file(rel, extracted).unwrap();
        assert!(model.manual_defaults.contains("Action"));
        assert!(model.manual_order.contains("Action"));
        assert!(model.manual_drop.contains("Action"));
        assert!(model.manual_clone.contains("Action"));
    });
}

#[test]
fn native_cell_graph_covers_all_storage_and_keeps_clone_rejection() {
    crate::run_on_cached_test_worker(|| {
        let mut model = load_model();
        let rendered = render(&model).unwrap();
        let all = rendered.values().cloned().collect::<String>();
        assert!(all.contains("owned_struct!(crate::agent_cell::AgentCell"));
        assert!(all.contains("std::collections::VecDeque<crate::events::DomainEvent>"));
        assert_eq!(
            model.name("RobotBodySpec").unwrap(),
            "oasis7_agent_api::world_entity::RobotBodySpec"
        );
        assert_eq!(
            model.name("ResourceStock").unwrap(),
            "oasis7_agent_api::world_resource::ResourceStock"
        );
        assert_eq!(
            model.name("ResourceKind").unwrap(),
            "oasis7_agent_api::world_action::ResourceKind"
        );
        model.manual_clone.insert("AgentCell".into());
        assert!(
            render(&model)
                .unwrap_err()
                .contains("Clone/clone_from AgentCell")
        );
    });
}

#[test]
fn module_lifecycle_roots_reject_manual_clone_and_render_complete_parts() {
    crate::run_on_cached_test_worker(|| {
        let mut model = load_model();
        for name in ["ModuleRecord", "ModuleInstanceState", "ModuleInstallTarget"] {
            model.manual_clone.insert(name.into());
            let (_, decl) = &model.types[name];
            assert!(
                audit(&model, name, decl)
                    .unwrap_err()
                    .contains("Clone/clone_from")
            );
            model.manual_clone.remove(name);
        }
        let blocks = render_parts_blocks(&model).unwrap().concat();
        for name in [
            "ModuleRecordParts",
            "ModuleInstanceStateParts",
            "ModuleInstallTargetParts",
        ] {
            assert!(blocks.contains(name));
        }
    });
}

#[test]
fn admission_freeze_new_storage_is_covered_by_graph_and_parts() {
    crate::run_on_cached_test_worker(|| {
        let mut model = load_model();
        let (_, Decl::Struct(st)) = model.types.get_mut("ModuleAdmissionFreeze").unwrap() else {
            panic!("freeze struct")
        };
        let mut field: Field = syn::Field::parse_named
            .parse_str("pub future_storage: String")
            .unwrap();
        field.attrs.push(syn::parse_quote!(#[serde(skip)]));
        let Fields::Named(fields) = &mut st.fields else {
            panic!("named")
        };
        fields.named.push(field);
        let graph = render(&model)
            .unwrap()
            .values()
            .cloned()
            .collect::<String>();
        assert!(graph.contains("future_storage:String"));
        let parts = render_parts(&model).unwrap();
        assert!(parts.contains("pub future_storage:&'a str"));
        assert!(parts.contains("part_measure!(future_storage,text,w,d+1)"));
        assert!(parts.contains("future_storage:part_build!(self.future_storage,text)"));
        model.manual_clone.insert("ModuleAdmissionFreeze".into());
        assert!(render(&model).unwrap_err().contains("Clone/clone_from"));
    });
}

#[test]
fn parts_follow_actual_construction_edges_not_borrowed_container_closure() {
    crate::run_on_cached_test_worker(|| {
        let mut model = load_model();
        let parts = render_parts(&model).unwrap();
        for unused in [
            "GameplayContractParts",
            "ModuleArtifactIdentityParts",
            "ModuleCommandDeclarationParts",
            "ModuleSubscriptionParts",
        ] {
            assert!(
                !parts.contains(&format!("pub struct {unused}")),
                "unused borrowed child {unused}"
            );
        }
        // A formerly optional borrowed graph becomes a real direct construction
        // dependency. Its complete Parts must now be emitted without a whitelist.
        let (_, Decl::Struct(manifest)) = model.types.get_mut("ModuleManifest").unwrap() else {
            panic!("manifest")
        };
        manifest
            .fields
            .iter_mut()
            .find(|field| {
                field
                    .ident
                    .as_ref()
                    .is_some_and(|id| id == "artifact_identity")
            })
            .unwrap()
            .ty = syn::parse_quote!(ModuleArtifactIdentity);
        let parts = render_parts(&model).unwrap();
        assert!(parts.contains("pub struct ModuleArtifactIdentityParts"));
    });
}

#[test]
fn admission_freeze_actual_model_uses_the_public_state_outlet() {
    crate::run_on_cached_test_worker(|| {
        let model = load_model();
        assert_eq!(
            model.types["ModuleAdmissionFreeze"].0,
            Path::new("crates/oasis7_world_state_owned_graph/src/state/module_admission_freeze.rs")
        );
        assert_eq!(
            model.name("ModuleAdmissionFreeze").unwrap(),
            "crate::state::ModuleAdmissionFreeze"
        );
        let closure = model.closure_from(&["ModuleAdmissionFreeze"]).unwrap();
        assert!(closure.contains("ModuleAdmissionFreeze"));
        assert!(
            render_parts(&model)
                .unwrap()
                .contains("ModuleAdmissionFreezeParts")
        );
    });
}
