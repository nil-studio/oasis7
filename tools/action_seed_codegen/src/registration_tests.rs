use super::*;
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}
fn model() -> Model {
    Model::load_for_owned_graph(&root()).unwrap()
}
struct Sources(PathBuf);
impl Drop for Sources {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn sources(model: &Model, suffix: &str) -> Sources {
    let target =
        std::env::temp_dir().join(format!("o7-registration-{}-{suffix}", std::process::id()));
    let _ = std::fs::remove_dir_all(&target);
    for kind in [
        "AgentState",
        "AgentCell",
        "AgentBodyState",
        "RobotBodySpec",
        "AgentActivityV1",
    ] {
        let file = &model.types[kind].0;
        let path = target.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::copy(root().join(file), path).unwrap();
    }
    Sources(target)
}
#[test]
fn original_registration_plan_follows_the_actual_heap_constructors() {
    crate::run_on_cached_test_worker(|| {
        let model = model();
        let (plan, contracts) = analyse(&root(), &model).unwrap();
        assert_eq!(plan.dynamic_texts, 1);
        assert_eq!(plan.allocations.len(), 1);
        assert!(plan.allocations[0].contains("mul(7,"));
        assert!(plan.allocations[0].contains("BodyModuleSlot"));
        assert!(plan.text_bytes > "humanoid".len() + "standard_frame".len());
        for constructor in [
            "AgentState.new",
            "AgentCell.new",
            "AgentBodyState.default",
            "RobotBodySpec.default",
            "AgentActivityV1.idle",
        ] {
            assert!(contracts.contains_key(&format!("constructor.{constructor}")));
        }
        assert!(contracts.contains_key("type.ResourceStock"));
        assert!(contracts.contains_key("type.BodyKernelView"));
    });
}
#[test]
fn unknown_default_expression_is_rejected_before_generation() {
    crate::run_on_cached_test_worker(|| {
        let model = model();
        let sources = sources(&model, "unknown");
        let file = sources.0.join(&model.types["AgentBodyState"].0);
        let old = std::fs::read_to_string(&file).unwrap();
        let new = old.replace(
            "DEFAULT_BODY_FRAME_KIND.to_string()",
            "format!(\"frame-{}\", 1)",
        );
        assert_ne!(old, new);
        std::fs::write(file, new).unwrap();
        assert!(
            analyse(&sources.0, &model)
                .unwrap_err()
                .contains("unreviewed expression")
        );
    });
}
#[test]
fn omitted_storage_field_cannot_be_hidden_by_serde_skip() {
    crate::run_on_cached_test_worker(|| {
        let mut model = model();
        let (_, Decl::Struct(cell)) = model.types.get_mut("AgentCell").unwrap() else {
            panic!("cell");
        };
        let Fields::Named(fields) = &mut cell.fields else {
            panic!("named");
        };
        fields
            .named
            .push(syn::parse_quote!(#[serde(skip)] pub hidden_owned: String));
        assert!(
            analyse(&root(), &model)
                .unwrap_err()
                .contains("storage field coverage")
        );
    });
}
#[test]
fn actual_default_vec_growth_changes_the_plan_without_a_slot_table() {
    crate::run_on_cached_test_worker(|| {
        let model = model();
        let sources = sources(&model, "extra-slot");
        let file = sources.0.join(&model.types["AgentBodyState"].0);
        let mut parsed = syn::parse_file(&std::fs::read_to_string(&file).unwrap()).unwrap();
        for item in &mut parsed.items {
            if let Item::Impl(imp) = item {
                if name(&imp.self_ty).ok().as_deref() != Some("AgentBodyState")
                    || imp.trait_.is_none()
                {
                    continue;
                }
                for item in &mut imp.items {
                    if let syn::ImplItem::Fn(f) = item {
                        if f.sig.ident != "default" {
                            continue;
                        }
                        let Stmt::Expr(Expr::Struct(value), None) = &mut f.block.stmts[0] else {
                            panic!("default");
                        };
                        for field in &mut value.fields {
                            if field.member != Member::Named(syn::parse_quote!(slots)) {
                                continue;
                            }
                            let Expr::Macro(mac) = &mut field.expr else {
                                panic!("slots");
                            };
                            use syn::parse::Parser;
                            let mut entries =
                                syn::punctuated::Punctuated::<Expr, syn::Token![,]>::parse_terminated
                                    .parse2(mac.mac.tokens.clone())
                                    .unwrap();
                            let extra = entries.first().unwrap().clone();
                            entries.push(extra);
                            mac.mac.tokens = entries.to_token_stream();
                        }
                    }
                }
            }
        }
        std::fs::write(file, parsed.to_token_stream().to_string()).unwrap();
        let (original, old_contracts) = analyse(&root(), &model).unwrap();
        let (changed, new_contracts) = analyse(&sources.0, &model).unwrap();
        assert!(changed.allocations[0].contains("mul(8,"));
        assert!(changed.text_bytes > original.text_bytes);
        assert_ne!(contract_text(&old_contracts), contract_text(&new_contracts));
    });
}
#[test]
fn original_constant_length_is_audited_and_missing_contract_is_not_minted() {
    crate::run_on_cached_test_worker(|| {
        let model = model();
        let sources = sources(&model, "constant");
        let file = sources.0.join(&model.types["AgentBodyState"].0);
        let old = std::fs::read_to_string(&file).unwrap();
        let new = old.replace("\"standard_frame\"", "\"standard_frame_with_more_bytes\"");
        assert_ne!(old, new);
        std::fs::write(file, new).unwrap();
        let (original, old_contracts) = analyse(&root(), &model).unwrap();
        let (changed, new_contracts) = analyse(&sources.0, &model).unwrap();
        assert!(changed.text_bytes > original.text_bytes);
        assert_ne!(contract_text(&old_contracts), contract_text(&new_contracts));
        assert!(
            render(&sources.0, &model)
                .unwrap_err()
                .contains("contract missing")
        );
        assert!(
            !sources
                .0
                .join("tools/action_seed_codegen/registration_contracts.txt")
                .exists()
        );
    });
}

fn constructor_tokens(source: &str) -> Vec<String> {
    let parsed = syn::parse_file(source).unwrap();
    let mut out = Vec::new();
    for item in parsed.items {
        if let Item::Impl(imp) = item {
            let kind = name(&imp.self_ty).unwrap_or_default();
            let trait_default = imp.trait_.is_some();
            for item in imp.items {
                if let syn::ImplItem::Fn(f) = item
                    && [
                        ("AgentState", "new"),
                        ("AgentCell", "new"),
                        ("AgentBodyState", "default"),
                        ("RobotBodySpec", "default"),
                        ("AgentActivityV1", "idle"),
                    ]
                    .iter()
                    .any(|(ty, method)| {
                        kind == *ty
                            && f.sig.ident == *method
                            && (*method != "default" || trait_default)
                    })
                {
                    out.push(f.to_token_stream().to_string());
                }
            }
        }
    }
    out
}
#[test]
fn namespace_only_option_and_vec_redirections_fail_with_unchanged_constructor_asts() {
    crate::run_on_cached_test_worker(|| {
        for extra in [
            "mod evil { pub fn Some<T>(value:T)->Option<T>{let _extra=std::vec![0u8;4096];core::option::Option::Some(value)} } use evil::Some;",
            "mod evil { pub const None:Option<String>=core::option::Option::Some(String::new()); } use evil::None;",
            "macro_rules! vec { ($($value:expr),* $(,)?) => {{let _extra=std::vec![0u8;4096];std::vec![$($value),*]}}; }",
            "mod evil { macro_rules! vec { ($($value:expr),* $(,)?) => {{let _extra=std::vec![0u8;4096];std::vec![$($value),*]}}; } pub(super) use vec; } use evil::vec;",
        ] {
            let repository = crate::effect_tests::Repository::new();
            let file = repository
                .0
                .join("crates/oasis7_world_state_records/src/agent_state.rs");
            let original = std::fs::read_to_string(&file).unwrap();
            let changed = format!("{extra}\n{original}");
            assert_eq!(constructor_tokens(&original), constructor_tokens(&changed));
            std::fs::write(file, changed).unwrap();
            let model = Model::load_for_owned_graph(&repository.0).unwrap();
            let error = analyse(&repository.0, &model).unwrap_err();
            assert!(
                error.contains("redirected")
                    || error.contains("shadowed")
                    || error.contains("opaque")
                    || error
                        == "unclosed reference oasis7_world_state_records::agent_state::evil::vec",
                "{error}"
            );
        }
    });
}
#[test]
fn qualified_option_and_local_paths_do_not_fall_back_to_their_last_name() {
    crate::run_on_cached_test_worker(|| {
        let model = model();
        let source_root = root();
        for expression in [
            syn::parse_quote!(evil::Some("x".to_string())),
            syn::parse_quote!(evil::None),
        ] {
            let mut audit = Audit {
                root: &source_root,
                model: &model,
                contracts: BTreeMap::new(),
                active: Vec::new(),
            };
            assert!(
                audit
                    .value(
                        &model.types["AgentBodyState"].0,
                        &syn::parse_quote!(Option<String>),
                        &expression,
                        &BTreeMap::new(),
                        1
                    )
                    .is_err()
            );
        }
        let mut audit = Audit {
            root: &source_root,
            model: &model,
            contracts: BTreeMap::new(),
            active: Vec::new(),
        };
        let env = BTreeMap::from([("now".into(), Binding::Scalar)]);
        assert!(
            audit
                .value(
                    &model.types["AgentCell"].0,
                    &syn::parse_quote!(u64),
                    &syn::parse_quote!(other::now),
                    &env,
                    1
                )
                .is_err()
        );
    });
}
#[test]
fn registration_scalar_enum_rejects_custom_clone_drop_and_redirected_derives() {
    crate::run_on_cached_test_worker(|| {
        for mutation in ["clone", "drop", "derive"] {
            let mut model = model();
            if mutation == "clone" {
                model.manual_clone.insert("BodySlotType".into());
            }
            if mutation == "drop" {
                model.manual_drop.insert("BodySlotType".into());
            }
            if mutation == "derive" {
                let (_, Decl::Enum(en)) = model.types.get_mut("BodySlotType").unwrap() else {
                    panic!("slot enum");
                };
                en.attrs.push(syn::parse_quote!(#[derive(evil::Clone)]));
            }
            assert!(analyse(&root(), &model).is_err());
        }
    });
}

#[test]
fn cross_module_inherent_defaults_cannot_intercept_original_manual_or_derived_calls() {
    crate::run_on_cached_test_worker(|| {
        for kind in [
            "AgentBodyState",
            "RobotBodySpec",
            "ResourceStock",
            "BodyKernelView",
        ] {
            let repository = crate::effect_tests::Repository::new();
            let (file, target) = match kind {
                "AgentBodyState" => (
                    "crates/oasis7_world_state_records/src/agent_cell.rs",
                    "crate::agent_state::AgentBodyState",
                ),
                "RobotBodySpec" => (
                    "crates/oasis7_domain_types/src/world_resource.rs",
                    "crate::world_entity::RobotBodySpec",
                ),
                "ResourceStock" => (
                    "crates/oasis7_domain_types/src/world_entity.rs",
                    "crate::world_resource::ResourceStock",
                ),
                _ => (
                    "crates/oasis7_agent_api/src/game.rs",
                    "crate::world_action::BodyKernelView",
                ),
            };
            let module = repository.0.join(file);
            let original = std::fs::read_to_string(&module).unwrap();
            let added = format!(
                "\nimpl {target} {{ pub fn default()->Self{{let _extra=std::vec![0u8;4096]; <Self as core::default::Default>::default()}} }}\n"
            );
            let changed = original.clone() + &added;
            // The original constructor implementations, including idle, are byte
            // identical; only the new competing namespace candidate is different.
            assert_eq!(constructor_tokens(&original), constructor_tokens(&changed));
            std::fs::write(module, changed).unwrap();
            let model = Model::load_for_owned_graph(&repository.0).unwrap();
            let error = analyse(&repository.0, &model).unwrap_err();
            assert!(
                error.contains("inherent default competes"),
                "{kind}: {error}"
            );
        }
    });
}

#[test]
fn namespace_only_text_dispatch_is_rejected_by_registration_scope() {
    crate::run_on_cached_test_worker(|| {
        for extra in [
            // This method candidate is conservatively refused by the AST gate.
            // On pinned rustc the direct &str example is ambiguous (E0034), so it
            // is not claimed as a compiled production allocation bypass.
            "trait ExtraText { fn to_string(self)->String; } impl ExtraText for &str { fn to_string(self)->String {let mut value=String::with_capacity(8192);value.push_str(self);value} }",
            // Shadowing this generic bound is a valid Rust dispatch change. The
            // constructor tokens stay fixed while the selected trait allocates.
            "trait Into<T> { fn into(self)->T; } impl Into<String> for &str { fn into(self)->String {let mut value=String::with_capacity(8192);value.push_str(self);value} }",
        ] {
            let repository = crate::effect_tests::Repository::new();
            let baseline_model = Model::load_for_owned_graph(&repository.0).unwrap();
            let (_, baseline_contracts) = analyse(&repository.0, &baseline_model).unwrap();
            assert_eq!(baseline_contracts.len(), 19);
            let file = repository
                .0
                .join("crates/oasis7_world_state_records/src/agent_state.rs");
            let original = std::fs::read_to_string(&file).unwrap();
            let changed = format!("{extra}\n{original}");
            assert_eq!(constructor_tokens(&original), constructor_tokens(&changed));
            assert!(changed.ends_with(&original));
            std::fs::write(file, changed).unwrap();
            // The old global serialization graph does not cover this constructor
            // scope. Its unchanged contract cannot substitute for the new gate.
            crate::closed_model(&repository.0)
                .and_then(|(model, _)| {
                    crate::validate_semantic_contracts(&repository.0, &model, false)
                })
                .unwrap();
            let model = Model::load_for_owned_graph(&repository.0).unwrap();
            let error = analyse(&repository.0, &model).unwrap_err();
            assert!(
                error.contains("local custom method trait") || error.contains("redirected"),
                "{error}"
            );
        }
    });
}

#[test]
fn inherited_trait_default_body_cannot_intercept_an_empty_impl() {
    crate::run_on_cached_test_worker(|| {
        for namespace in [
            "trait Default:core::default::Default {fn default()->Self{let _extra=std::vec![0u8;8192];<Self as core::default::Default>::default()}} impl<T:core::default::Default> Default for T {}\n",
            "trait Default {fn default()->Self where Self:core::default::Default{let _extra=std::vec![0u8;8192];<Self as core::default::Default>::default()}} impl<T> Default for T {}\n",
        ] {
            let repository = crate::effect_tests::Repository::new();
            let original_model = Model::load_for_owned_graph(&repository.0).unwrap();
            let (_, original_contracts) = analyse(&repository.0, &original_model).unwrap();
            assert_eq!(original_contracts.len(), 19);
            let file = repository
                .0
                .join("crates/oasis7_world_state_records/src/agent_state.rs");
            let original = std::fs::read_to_string(&file).unwrap();
            let changed = namespace.to_string()
                + &original.replace(
                    "impl Default for AgentBodyState",
                    "impl core::default::Default for AgentBodyState",
                );
            assert_eq!(constructor_tokens(&original), constructor_tokens(&changed));
            std::fs::write(file, changed).unwrap();
            let model = Model::load_for_owned_graph(&repository.0).unwrap();
            let error = analyse(&repository.0, &model).unwrap_err();
            assert!(
                error.contains("redirected")
                    || (namespace.starts_with("trait Default:")
                        && error
                            == "opaque custom method supertrait: Builtin(\"core::default::Default\")"),
                "{error}"
            );
        }
    });
}
