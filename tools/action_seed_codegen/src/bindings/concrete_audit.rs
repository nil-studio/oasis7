//! Attribute qualification for the concrete closure. Reuse the existing
//! parser and derive binding checks; this is not decoder emission.
use super::*;

fn is_scheduler_revision_field(id: &Identity, path: &str) -> bool {
    id.package == "oasis7_client_api"
        && id.module == ["world_service_wire"]
        && id.name == "SchedulerIntentV1"
        && id.file == Path::new("crates/oasis7_client_api/src/world_service_wire.rs")
        && path == ".task_prefix_binding_revision"
}

fn verify_zero_revision_shape(function: &syn::ItemFn) -> Result<(), String> {
    let expected: syn::ItemFn = syn::parse_quote! {
        fn is_zero_revision(value: &u16) -> bool { *value == 0 }
    };
    if function.to_token_stream().to_string() != expected.to_token_stream().to_string() {
        return Err("scheduler revision predicate signature or body changed".into());
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
struct ConcreteSerdeReport {
    instances: Vec<String>,
    serde_sites: Vec<String>,
    failures: Vec<String>,
}

impl ConcreteSerdeReport {
    fn render(&self) -> String {
        let mut lines = vec![
            "# Legacy SubmitIntentRequest concrete Serde inventory".to_owned(),
            "# Diagnostic only: parsed attributes do not qualify callbacks or a decoder."
                .to_owned(),
        ];
        for (label, entries) in [
            ("instance", &self.instances),
            ("serde-site", &self.serde_sites),
            ("unresolved", &self.failures),
        ] {
            lines.extend(entries.iter().map(|entry| format!("{label}\t{entry}")));
        }
        lines.join("\n") + "\n"
    }
}

impl Graph {
    pub(crate) fn legacy_scheduler_operation() -> Type {
        syn::parse_quote!(SchedulerOperationV1<
            oasis7_agent_api::ContinuousAgentRequestContextV1,
            oasis7_agent_api::legacy_economy::CognitionLeaseRequestV1,
            oasis7_agent_api::legacy_scheduler::CognitionContinuationProposalV1,
            oasis7_agent_api::legacy_scheduler::ContinuationStatusV1,
            oasis7_agent_api::legacy_scheduler::CognitionContinuationResumeRequestV1,
            oasis7_agent_api::legacy_scheduler::CognitionWakeDispositionV1,
            oasis7_agent_api::legacy_scheduler::CognitionContextDigestsV1,
        >)
    }

    // Bind signed branches independently of the aliases used by producers.
    // Identity checks alone do not enable a decoder or a production route.
    pub(crate) fn verify_legacy_signed_leaf_instances(&self) -> Result<(), String> {
        let session = self.concrete_session();
        let payload = session.resolve(
            "oasis7_client_api::legacy_world_service",
            &syn::parse_quote!(WorldServicePayloadV1),
        )?;
        let ConcreteFields::Enum(variants) = session.fields(&payload)? else {
            return Err("legacy payload is not an enum".into());
        };
        let operation = Self::legacy_scheduler_operation();
        let wire = session.resolve("oasis7_client_api::world_service_wire", &operation)?;
        let alias = session.resolve(
            "oasis7_client_api::legacy_world_service",
            &syn::parse_quote!(SchedulerOperationV1),
        )?;
        if wire != alias {
            return Err("legacy signed branch changed: Scheduler".into());
        }
        let intent = session.resolve(
            "oasis7_client_api::world_service_wire",
            &syn::parse_quote!(SchedulerIntentV1<#operation>),
        )?;
        let intent_alias = session.resolve(
            "oasis7_client_api::legacy_world_service",
            &syn::parse_quote!(SchedulerIntentV1),
        )?;
        if intent != intent_alias {
            return Err("legacy scheduler intent alias changed".into());
        }
        let ConcreteType::Definition(owner, _) = &intent else {
            return Err("missing scheduler intent definition".into());
        };
        session.verify_zero_revision(owner)?;
        for (variant, ty) in [
            (
                "AgentChat",
                syn::parse_quote!(oasis7_proto::viewer::AgentChatRequest),
            ),
            (
                "Scheduler",
                syn::parse_quote!(SignedReadRequest<SchedulerIntentV1<#operation>>),
            ),
            ("GameplayJson", syn::parse_quote!(Vec<u8>)),
            (
                "Cognition",
                syn::parse_quote!(SignedReadRequest<CognitionIntentV1>),
            ),
            (
                "Delegation",
                syn::parse_quote!(SignedReadRequest<AgentSignerDelegationChangeV1>),
            ),
            (
                "FeedbackAck",
                syn::parse_quote!(SignedReadRequest<FeedbackAckIntentV1>),
            ),
            (
                "GameStarterClaim",
                syn::parse_quote!(SignedReadRequest<oasis7_agent_api::game::GameStarterClaimV1>),
            ),
            (
                "GameTaskCreate",
                syn::parse_quote!(SignedReadRequest<oasis7_agent_api::game::GameTaskCreateV1>),
            ),
            (
                "GameExecutorControl",
                syn::parse_quote!(SignedReadRequest<oasis7_agent_api::game::GameExecutorControlV1>),
            ),
            (
                "GameNativeDelegation",
                syn::parse_quote!(
                    SignedReadRequest<oasis7_agent_api::game::GameNativeDelegationControlV1>
                ),
            ),
            (
                "GameGoalPublish",
                syn::parse_quote!(SignedReadRequest<oasis7_agent_api::game::GameGoalPublishV1>),
            ),
            (
                "SafeAlternative",
                syn::parse_quote!(
                    SignedReadRequest<crate::safe_alternative::SafeAlternativeCommandV1>
                ),
            ),
        ] {
            let expected = session.resolve("oasis7_client_api::world_service_wire", &ty)?;
            let actual = variants
                .iter()
                .find(|item| item.name == variant)
                .ok_or_else(|| format!("missing legacy signed branch {variant}"))?;
            if !matches!(actual.fields.as_slice(), [field] if field.name.is_none() && field.ty == expected)
            {
                return Err(format!("legacy signed branch changed: {variant}"));
            }
        }
        let participant = variants
            .iter()
            .find(|item| item.name == "GameParticipantRegister")
            .ok_or("missing legacy participant registration branch")?;
        if participant.fields.len() != 2 {
            return Err("legacy participant registration shape changed".into());
        }
        for (name, ty) in [
            (
                "owner",
                syn::parse_quote!(
                    SignedReadRequest<oasis7_agent_api::game::GameParticipantRegisterV1>
                ),
            ),
            (
                "admission",
                syn::parse_quote!(
                    SignedReadRequest<oasis7_agent_api::game::GameParticipantAdmissionV1>
                ),
            ),
        ] {
            let expected = session.resolve("oasis7_client_api::world_service_wire", &ty)?;
            let actual = participant
                .fields
                .iter()
                .find(|field| field.name.as_deref() == Some(name))
                .ok_or_else(|| format!("missing legacy participant field {name}"))?;
            if actual.ty != expected {
                return Err(format!("legacy participant field changed: {name}"));
            }
        }
        let result = session.resolve(
            "oasis7_client_api::legacy_world_service",
            &syn::parse_quote!(CanonicalIntentResultV1),
        )?;
        let ConcreteFields::Struct(fields) = session.fields(&result)? else {
            return Err("legacy result is not a struct".into());
        };
        let request = fields
            .iter()
            .find(|field| field.name.as_deref() == Some("request"))
            .ok_or("missing legacy result request")?;
        if request.ty != session.legacy_submit_root()? {
            return Err("legacy result request binding changed".into());
        }
        let lookup = session.resolve(
            "oasis7_client_api::legacy_world_service",
            &syn::parse_quote!(AuthenticatedLookup),
        )?;
        let ConcreteFields::Struct(lookup_fields) = session.fields(&lookup)? else {
            return Err("legacy authenticated lookup is not a struct".into());
        };
        let lookup_request = lookup_fields
            .iter()
            .find(|field| field.name.as_deref() == Some("request"))
            .ok_or("missing legacy authenticated lookup request")?;
        let expected_lookup_request = session.resolve(
            "oasis7_client_api::world_service",
            &syn::parse_quote!(LookupIntentRequest),
        )?;
        if lookup_request.ty != expected_lookup_request {
            return Err("legacy authenticated lookup request binding changed".into());
        }
        let lookup_original = lookup_fields
            .iter()
            .find(|field| field.name.as_deref() == Some("original"))
            .ok_or("missing legacy authenticated lookup original")?;
        if lookup_original.ty != payload {
            return Err("legacy authenticated lookup original binding changed".into());
        }
        Ok(())
    }

    // A fixed diagnostic root, not a new admission or generation mode.
    pub(crate) fn inspect_legacy_concrete_serde(root: &Path) -> Result<(), String> {
        let graph = Self::load(root)?;
        let session = graph.concrete_session();
        let ty = session.legacy_submit_root()?;
        print!("{}", session.audit_serde(&ty)?.render());
        Ok(())
    }
}

impl ConcreteSession {
    fn legacy_submit_root(&self) -> Result<ConcreteType, String> {
        self.resolve(
            "oasis7_client_api::legacy_world_service",
            &syn::parse_quote!(SubmitIntentRequest<WorldServicePayloadV1>),
        )
    }

    fn verify_zero_revision(&self, owner: &Identity) -> Result<(), String> {
        let scope = module_key(&owner.package, &owner.module);
        let module = self
            .graph
            .modules
            .get(&scope)
            .ok_or("missing revision owner")?;
        let function = module
            .items
            .iter()
            .find_map(|item| match item {
                Item::Fn(function) if function.sig.ident == "is_zero_revision" => Some(function),
                _ => None,
            })
            .ok_or("missing revision predicate")?;
        verify_zero_revision_shape(function)?;
        let field = module
            .items
            .iter()
            .find_map(|item| match item {
                Item::Struct(item) if item.ident == owner.name => {
                    item.fields.iter().find(|field| {
                        field
                            .ident
                            .as_ref()
                            .is_some_and(|name| name == "task_prefix_binding_revision")
                    })
                }
                _ => None,
            })
            .ok_or("missing scheduler revision field")?;
        if self.resolve(&scope, &field.ty)? != ConcreteType::Builtin("u16".into(), Vec::new())
            || self.resolve(&scope, &syn::parse_quote!(u16))?
                != ConcreteType::Builtin("u16".into(), Vec::new())
            || self.resolve(&scope, &syn::parse_quote!(bool))?
                != ConcreteType::Builtin("bool".into(), Vec::new())
        {
            return Err("scheduler revision primitive identity changed".into());
        }
        self.graph.verify_function(&owner.file, "is_zero_revision")
    }

    fn audit_serde(&self, root: &ConcreteType) -> Result<ConcreteSerdeReport, String> {
        let closure = self.closure(root)?;
        let instances = closure.keys().map(|ty| format!("{ty:?}")).collect();
        let mut audited = BTreeSet::new();
        let mut serde_sites = Vec::new();
        let mut failures = Vec::new();
        for ty in closure.keys() {
            let ConcreteType::Definition(id, _) = ty else {
                continue;
            };
            if !audited.insert(id) {
                continue;
            }
            let scope = module_key(&id.package, &id.module);
            let module = self
                .graph
                .modules
                .get(&scope)
                .ok_or("missing concrete module")?;
            let declaration = module
                .items
                .iter()
                .find(|item| {
                    !inactive(item)
                        && (matches!(item, Item::Struct(item) if item.ident == id.name)
                            || matches!(item, Item::Enum(item) if item.ident == id.name))
                })
                .ok_or("missing audited declaration")?;
            let mut check = |site: Site<'_>, path: &str, attributes: &[syn::Attribute]| {
                // Inventory the actual source even if the existing parser
                // refuses it. Accepted syntax is not an emitter contract.
                for attr in attributes
                    .iter()
                    .filter(|attr| attr.path().is_ident("serde"))
                {
                    serde_sites.push(format!("{id:?}{path}: {}", attr.to_token_stream()));
                }
                let owner_field = is_scheduler_revision_field(id, path);
                let result = site_attrs_with_predicate(attributes, site, |predicate| {
                    owner_field && predicate == "is_zero_revision"
                })
                .and_then(|attrs| {
                    if attrs.predicate.as_deref() == Some("is_zero_revision") {
                        if attrs.default != Some(None)
                            || attrs.rename.is_some()
                            || attrs.custom.is_some()
                            || attrs.flatten
                        {
                            return Err("scheduler revision attribute contract changed".into());
                        }
                        self.verify_zero_revision(id)?;
                    }
                    Ok(())
                });
                if let Err(error) = result {
                    failures.push(format!("{id:?}{path}: {error}"));
                }
            };
            let attributes = match declaration {
                Item::Struct(item) => {
                    check(Site::Struct, "", &item.attrs);
                    for (index, field) in item.fields.iter().enumerate() {
                        let name = field
                            .ident
                            .as_ref()
                            .map_or_else(|| index.to_string(), ToString::to_string);
                        check(Site::Field, &format!(".{name}"), &field.attrs);
                    }
                    &item.attrs
                }
                Item::Enum(item) => {
                    check(Site::Enum(&id.name), "", &item.attrs);
                    for variant in &item.variants {
                        let path = format!("::{}", variant.ident);
                        check(Site::Variant, &path, &variant.attrs);
                        for (index, field) in variant.fields.iter().enumerate() {
                            let name = field
                                .ident
                                .as_ref()
                                .map_or_else(|| index.to_string(), ToString::to_string);
                            check(Site::Field, &format!("{path}.{name}"), &field.attrs);
                        }
                    }
                    &item.attrs
                }
                _ => return Err("unsupported audited declaration".into()),
            };
            if let Err(error) = self.graph.verify_module_derives(&scope, attributes) {
                failures.push(format!("{id:?}: {error}"));
            }
        }
        serde_sites.sort();
        failures.sort();
        Ok(ConcreteSerdeReport {
            instances,
            serde_sites,
            failures,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_scheduler_rejects_swapped_legacy_arguments() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let mut graph = Graph::load(root).unwrap();
        graph.verify_legacy_signed_leaf_instances().unwrap();
        let module = graph
            .modules
            .get_mut("oasis7_client_api::legacy_world_service")
            .unwrap();
        let alias = module
            .items
            .iter_mut()
            .find_map(|item| match item {
                Item::Type(alias) if alias.ident == "SchedulerOperationV1" => Some(alias),
                _ => None,
            })
            .unwrap();
        let syn::Type::Path(path) = alias.ty.as_mut() else {
            panic!("expected scheduler operation path");
        };
        let syn::PathArguments::AngleBracketed(args) =
            &mut path.path.segments.last_mut().unwrap().arguments
        else {
            panic!("expected concrete scheduler arguments");
        };
        assert_eq!(args.args.len(), 7);
        let mut arguments = args.args.iter_mut();
        std::mem::swap(arguments.next().unwrap(), arguments.next().unwrap());
        assert_eq!(
            graph.verify_legacy_signed_leaf_instances().unwrap_err(),
            "legacy signed branch changed: Scheduler"
        );
    }

    #[test]
    fn actual_legacy_root_audit_qualifies_exact_owner_predicate() {
        crate::run_on_cached_test_worker(|| {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap();
            let graph = Graph::load(root).unwrap();
            let session = graph.concrete_session();
            let ty = session.legacy_submit_root().unwrap();
            let report = session.audit_serde(&ty).unwrap();
            let failures = &report.failures;
            assert!(report.instances.iter().any(|instance| {
                instance.contains("SubmitIntentRequest")
                    && instance.contains("WorldServicePayloadV1")
            }));
            assert!(report.serde_sites.iter().any(|site| {
                site.contains("SchedulerIntentV1")
                    && site.contains("task_prefix_binding_revision")
                    && site.contains("is_zero_revision")
            }));
            let rendered = report.render();
            assert!(rendered.contains("Diagnostic only"));
            assert!(rendered.contains("serde-site\t"));
            assert_eq!(report, session.audit_serde(&ty).unwrap());
            assert_eq!(rendered, session.audit_serde(&ty).unwrap().render());
            assert!(
                !failures.iter().any(|error| {
                    error.contains("SchedulerIntentV1")
                        && error.contains("task_prefix_binding_revision")
                }),
                "{failures:#?}"
            );
            // The original parser still refuses this predicate in every other
            // profile; only the reviewed field has the additional contract.
            let attributes = [syn::parse_quote!(
                #[serde(default, skip_serializing_if = "is_zero_revision")]
            )];
            assert!(site_attrs(&attributes, Site::Field).is_err());
        });
    }

    #[test]
    fn revision_predicate_body_and_owner_cannot_drift() {
        let actual: syn::ItemFn = syn::parse_quote! {
            fn is_zero_revision(value: &u16) -> bool { *value == 0 }
        };
        assert!(verify_zero_revision_shape(&actual).is_ok());
        let drift: syn::ItemFn = syn::parse_quote! {
            fn is_zero_revision(value: &u16) -> bool { *value == 1 }
        };
        assert!(verify_zero_revision_shape(&drift).is_err());
        let foreign = Identity {
            package: "oasis7_agent_api".into(),
            module: vec!["world_service_wire".into()],
            name: "SchedulerIntentV1".into(),
            file: PathBuf::from("crates/oasis7_agent_api/src/world_service_wire.rs"),
        };
        assert!(!is_scheduler_revision_field(
            &foreign,
            ".task_prefix_binding_revision"
        ));
    }
}
