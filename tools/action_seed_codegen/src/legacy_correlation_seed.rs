//! Owner-local seed for the actual request correlation subtree.
//! Reuse the existing emitter; do not alter the historical WorldState profile.
use super::*;

const OUTLET: &str = "crates/oasis7_client_api/src/action_seed/legacy_correlation_seed.rs";
const OWNER: &str = "crates/oasis7_client_api/src/world_service.rs";
const WIRE_OWNER: &str = "crates/oasis7_client_api/src/world_service_wire.rs";
const SAFE_OWNER: &str = "crates/oasis7_client_api/src/safe_alternative.rs";

fn owner_path(path: &str) -> String {
    path.replace(
        "oasis7_client_api::world_service_wire::WorldServicePayloadV1",
        "crate::world_service_wire::WorldServicePayloadV1",
    )
    .replace(
        "oasis7_client_api::world_service_wire::SchedulerIntentV1",
        "crate::world_service_wire::SchedulerIntentV1",
    )
    .replace(
        "oasis7_client_api::world_service_wire::SchedulerOperationV1",
        "crate::world_service_wire::SchedulerOperationV1",
    )
    .replace(
        "crate::service_admission::AgentSignerDelegationChangeV1",
        "crate::world_service_wire::AgentSignerDelegationChangeV1",
    )
    .replace(
        "crate::service_admission::FeedbackAckIntentV1",
        "crate::world_service_wire::FeedbackAckIntentV1",
    )
    .replace(
        "oasis7_client_api::world_service_wire::Cognition",
        "crate::world_service_wire::Cognition",
    )
    .replace(
        "crate::service_admission::CanonicalIntentResultV1",
        "crate::world_service_wire::CanonicalIntentResultV1",
    )
    .replace(
        "crate::service_admission::AuthenticatedLookup",
        "crate::world_service_wire::AuthenticatedLookup",
    )
    .replace("crate::service_admission::", "crate::world_service::")
    .replace(
        "oasis7_client_api::safe_alternative::",
        "crate::safe_alternative::",
    )
}

// Specialize only this profile's copy of the original enum. Keep the
// declaration order, wire names and fields under the shared emitter.
fn specialize_scheduler(model: &mut Model) -> Result<(), String> {
    let Some((_, Decl::Enum(en))) = model.types.get_mut("SchedulerOperationV1") else {
        return Err("missing scheduler operation".into());
    };
    let Type::Path(path) = bindings::Graph::legacy_scheduler_operation() else {
        return Err("invalid scheduler operation path".into());
    };
    let PathArguments::AngleBracketed(args) = &path.path.segments[0].arguments else {
        return Err("missing scheduler arguments".into());
    };
    if en.generics.params.len() != args.args.len()
        || en.generics.where_clause.is_some()
        || en.variants.len() != 12
    {
        return Err("scheduler declaration changed".into());
    }
    let mut types = BTreeMap::new();
    for (param, arg) in en.generics.params.iter().zip(&args.args) {
        let (syn::GenericParam::Type(param), GenericArgument::Type(ty)) = (param, arg) else {
            return Err("unexpected scheduler parameter".into());
        };
        if !param.bounds.is_empty() || !param.attrs.is_empty() {
            return Err("unexpected scheduler parameter constraints".into());
        }
        types.insert(param.ident.to_string(), ty);
    }
    for variant in &mut en.variants {
        for field in &mut variant.fields {
            if let Some(ty) = types.get(&field.ty.to_token_stream().to_string()) {
                field.ty = (*ty).clone();
            }
        }
    }
    en.generics = syn::Generics::default();
    let Some((_, Decl::Struct(intent))) = model.types.get_mut("SchedulerIntentV1") else {
        return Err("missing scheduler intent".into());
    };
    if intent.generics.to_token_stream().to_string() != "< O = TaskSchedulerOperationV1 >"
        || intent.generics.where_clause.is_some()
    {
        return Err("scheduler intent generic changed".into());
    }
    let mut operation_found = false;
    let mut revision_found = false;
    for field in &mut intent.fields {
        let Some(id) = &field.ident else {
            return Err("unnamed scheduler field".into());
        };
        if id == "operation" {
            if !matches!(&field.ty, Type::Path(p) if p.path.is_ident("O") && p.qself.is_none()) {
                return Err("scheduler operation parameter changed".into());
            }
            field.ty = bindings::Graph::legacy_scheduler_operation();
            operation_found = true;
        } else if id == "task_prefix_binding_revision" {
            let actual =
                site_attrs_with_predicate(&field.attrs, Site::Field, |p| p == "is_zero_revision")?;
            let expected = Attrs {
                default: Some(None),
                predicate: Some("is_zero_revision".into()),
                skip: true,
                ..Attrs::default()
            };
            if actual != expected {
                return Err("scheduler revision attributes changed".into());
            }
            // The concrete owner audit already proved the skip predicate and
            // primitive identity. Only the default affects decoding.
            field.attrs.retain(|attr| !attr.path().is_ident("serde"));
            field.attrs.push(syn::parse_quote!(#[serde(default)]));
            revision_found = true;
        }
    }
    if !operation_found || !revision_found {
        return Err("incomplete scheduler intent".into());
    }
    intent.generics = syn::Generics::default();
    Ok(())
}

// Only specialize the legacy alias. The default task profile keeps its
// unsupported variants and must not inherit a legacy decoder.
fn specialize_legacy_payload(model: &mut Model) -> Result<(), String> {
    let Some((_, Decl::Enum(payload))) = model.types.get_mut("WorldServicePayloadV1") else {
        return Err("missing service payload declaration".into());
    };
    if payload.generics.to_token_stream().to_string()
        != "< C = UnsupportedWireVariant , S = TaskSchedulerIntentV1 >"
        || payload.generics.where_clause.is_some()
        || payload.variants.len() != 13
    {
        return Err("service payload declaration changed".into());
    }
    let operation = bindings::Graph::legacy_scheduler_operation();
    for variant in &mut payload.variants {
        for field in &mut variant.fields {
            // The signed branch audit verifies both concrete instances
            // against the payload alias before these substitutions.
            match field.ty.to_token_stream().to_string().as_str() {
                "C" => field.ty = syn::parse_quote!(oasis7_proto::viewer::AgentChatRequest),
                "SignedReadRequest < S >" => {
                    field.ty = syn::parse_quote!(SignedReadRequest<SchedulerIntentV1<#operation>>);
                }
                _ => {}
            }
        }
    }
    payload.generics = syn::Generics::default();
    Ok(())
}

// The concrete audit binds the result request to the same legacy submit root.
fn specialize_legacy_result(model: &mut Model) -> Result<(), String> {
    let Some((_, Decl::Struct(result))) = model.types.get_mut("CanonicalIntentResultV1") else {
        return Err("missing canonical result declaration".into());
    };
    if result.generics.to_token_stream().to_string()
        != "< C = UnsupportedWireVariant , S = TaskSchedulerIntentV1 >"
        || result.generics.where_clause.is_some()
    {
        return Err("canonical result parameters changed".into());
    }
    let request = result
        .fields
        .iter_mut()
        .find(|field| field.ident.as_ref().is_some_and(|id| id == "request"))
        .ok_or("missing canonical result request")?;
    let operation = bindings::Graph::legacy_scheduler_operation();
    request.ty = syn::parse_quote!(crate::world_service::SubmitIntentRequest<WorldServicePayloadV1<oasis7_proto::viewer::AgentChatRequest, SchedulerIntentV1<#operation>>>);
    result.generics = syn::Generics::default();
    Ok(())
}

// The concrete audit binds the lookup original to the same legacy payload root.
fn specialize_legacy_lookup(model: &mut Model) -> Result<(), String> {
    let Some((_, Decl::Struct(lookup))) = model.types.get_mut("AuthenticatedLookup") else {
        return Err("missing authenticated lookup declaration".into());
    };
    if lookup.generics.to_token_stream().to_string()
        != "< C = UnsupportedWireVariant , S = TaskSchedulerIntentV1 >"
        || lookup.generics.where_clause.is_some()
    {
        return Err("authenticated lookup parameters changed".into());
    }
    let original = lookup
        .fields
        .iter_mut()
        .find(|field| field.ident.as_ref().is_some_and(|id| id == "original"))
        .ok_or("missing authenticated lookup original")?;
    let operation = bindings::Graph::legacy_scheduler_operation();
    original.ty = syn::parse_quote!(WorldServicePayloadV1<oasis7_proto::viewer::AgentChatRequest, SchedulerIntentV1<#operation>>);
    lookup.generics = syn::Generics::default();
    Ok(())
}

pub(super) fn produce(root: &Path, check: bool) -> Result<(), String> {
    let mut model = Model::load(root)?;
    // Restrict extra inventory to the exact Viewer declarations consumed by
    // this profile. Other Viewer messages must not pollute the shared model.
    for (path, names) in [
        (
            "crates/oasis7_proto/src/viewer.rs",
            &["AgentChatRequest", "PlayerAuthProof"][..],
        ),
        (
            "crates/oasis7_proto/src/viewer/negotiation.rs",
            &["PlayerAuthScheme"][..],
        ),
        (
            "crates/oasis7_proto/src/canonical_agent_chat.rs",
            &["CanonicalAgentChatAuthorityV1"][..],
        ),
        (
            "crates/oasis7_agent_api/src/legacy_economy.rs",
            &["CognitionLeaseQuoteV1", "CognitionLeaseRequestV1"][..],
        ),
        (
            "crates/oasis7_agent_api/src/legacy_scheduler.rs",
            &[
                "CognitionContextDigestsV1",
                "CognitionContinuationProposalV1",
                "CognitionContinuationResumeRequestV1",
                "CognitionWakeDispositionV1",
                "ContinuationBudgetV1",
                "ContinuationStatusV1",
                "PreconditionSubjectV1",
                "WakeConditionV1",
            ][..],
        ),
        (
            "crates/oasis7_agent_api/src/cognition.rs",
            &[
                "BudgetContractV1",
                "ContinuousAgentRequestContextV1",
                "Digest32",
                "RuntimeBindingV1",
            ][..],
        ),
        (
            "crates/oasis7_agent_api/src/world_cognition.rs",
            &[
                "RuntimeCognitionBaseBindingV1",
                "RuntimeCognitionCommitRequestV1",
                "RuntimeCognitionResponseArtifactV1",
            ][..],
        ),
    ] {
        let relative = Path::new(path);
        let source = std::fs::read_to_string(root.join(relative)).map_err(|e| e.to_string())?;
        let mut extracted = extract_model_file(relative, &source)?;
        extracted
            .types
            .retain(|(name, _)| names.contains(&name.as_str()));
        if extracted.types.len() != names.len() {
            return Err(format!("missing legacy Viewer declaration in {path}"));
        }
        extracted.aliases.clear();
        extracted.defaults.clear();
        extracted.item_semantics.clear();
        extracted
            .manual_defaults
            .retain(|name| names.contains(&name.as_str()));
        extracted
            .manual_order
            .retain(|name| names.contains(&name.as_str()));
        extracted
            .manual_drop
            .retain(|name| names.contains(&name.as_str()));
        extracted
            .manual_clone
            .retain(|name| names.contains(&name.as_str()));
        model.absorb_model_file(relative, extracted)?;
    }
    model.graph.verify_legacy_signed_leaf_instances()?;
    specialize_scheduler(&mut model)?;
    specialize_legacy_payload(&mut model)?;
    specialize_legacy_result(&mut model)?;
    specialize_legacy_lookup(&mut model)?;
    let mut closure = model.closure_from(&[
        "SignedReadRequest",
        "SubmitIntentRequest",
        "LookupIntentRequest",
        "BudgetContractV1",
        "RuntimeBindingV1",
        "ProviderObservation",
        "DecisionRequest",
        "ContinuousAgentRequestContextV1",
        "CapabilityCatalogSnapshot",
        "CapabilityInvocationContext",
        "ModuleCommandCatalogEntry",
        "ProviderExecutionMode",
        "ActionCatalogEntry",
        "AgentChatRequest",
        "CognitionCausalProposalV1",
        "CognitionContextDigestsV1",
        "CognitionLeaseRequestV1",
        "CognitionContinuationResumeRequestV1",
        "CognitionWakeDispositionV1",
        "RuntimeCognitionCommitRequestV1",
        "RuntimeCognitionResponseArtifactV1",
        "AgentSignerDelegationChangeV1",
        "FeedbackAckIntentV1",
        "SafeAlternativeCommandV1",
        "GameStarterClaimV1",
        "GameTaskCreateV1",
        "TaskContextIdentityV1",
        "GameGoalPublishV1",
        "GameExecutorControlV1",
        "GameNativeDelegationControlV1",
        "GameParticipantRegisterV1",
        "GameParticipantAdmissionV1",
    ])?;
    // The shared Action outlet already owns the Action closure. Qualify the
    // exact nested Action identity, without recursively emitting a second copy.
    let (file, _) = &model.types["Action"];
    model.graph.verify_seed_export(
        file,
        "Action",
        "oasis7_agent_api::world_action::Action",
        Path::new(OUTLET),
    )?;
    if !closure.insert("CognitionIntentV1".into()) {
        return Err("unexpected recursive Cognition root".into());
    }
    // GeoPos already has a generated sealed seed in the shared Action outlet.
    // Verify its original identity rather than generating a competing impl.
    if !closure.remove("GeoPos") {
        return Err("missing SafeAlternative position dependency".into());
    }
    let (file, _) = &model.types["GeoPos"];
    model.graph.verify_seed_export(
        file,
        "GeoPos",
        "oasis7_agent_api::world_action::GeoPos",
        Path::new(OUTLET),
    )?;
    // DecimalU64 has the existing reviewed manual seed used by Cleanup.
    // This new profile only composes it, preserving the decimal wire image.
    if !closure.remove("DecimalU64") {
        return Err("missing Game decimal dependency".into());
    }
    let (file, _) = &model.types["DecimalU64"];
    model.graph.verify_seed_export(
        file,
        "DecimalU64",
        "oasis7_agent_api::game::DecimalU64",
        Path::new(OUTLET),
    )?;
    // The shared Action support already owns the complete task fence subtree.
    for name in [
        "GameTaskFenceV1",
        "GameExecutorBindingV1",
        "GameGoalReferenceV1",
        "GameTaskStatusV1",
    ] {
        if !closure.remove(name) {
            return Err(format!("missing Game fence dependency {name}"));
        }
        let (file, _) = &model.types[name];
        model.graph.verify_seed_export(
            file,
            name,
            &format!("oasis7_agent_api::game::{name}"),
            Path::new(OUTLET),
        )?;
    }
    closure.insert("SchedulerOperationV1".into());
    closure.insert("SchedulerIntentV1".into());
    closure.insert("WorldServicePayloadV1".into());
    closure.insert("CanonicalIntentResultV1".into());
    closure.insert("AuthenticatedLookup".into());
    let mut identities = BTreeSet::new();
    for name in &closure {
        let (file, decl) = &model.types[name];
        let signed_leaf = [
            "AuthenticatedLookup",
            "CanonicalIntentResultV1",
            "WorldServicePayloadV1",
            "SchedulerIntentV1",
            "SchedulerOperationV1",
            "AgentSignerDelegationChangeV1",
            "FeedbackAckIntentV1",
            "CognitionIntentV1",
            "CognitionCausalProposalV1",
        ]
        .contains(&name.as_str());
        let safe = [
            "FineGrainedMoveRequestV1",
            "SafeAlternativeCommandV1",
            "SafeAlternativeOperationV1",
        ]
        .contains(&name.as_str());
        let game_owner = match name.as_str() {
            "GameExecutorControlV1"
            | "GameExecutorOperationV1"
            | "TaskContextIdentityV1"
            | "TaskContextAuthorityModeV1" => Some("crates/oasis7_agent_api/src/game/executor.rs"),
            "GameNativeDelegationControlV1" | "GameNativeDelegationOperationV1" => {
                Some("crates/oasis7_agent_api/src/game/native_delegation.rs")
            }
            "GameStarterClaimV1" => Some("crates/oasis7_agent_api/src/game/starter.rs"),
            "GameTaskCreateV1" => Some("crates/oasis7_agent_api/src/game/task.rs"),
            "GameGoalPublishV1" => Some("crates/oasis7_agent_api/src/game/goal_publish.rs"),
            "GameParticipantRegisterV1"
            | "GameParticipantAdmissionV1"
            | "GameIdentityNamespaceV1" => Some("crates/oasis7_agent_api/src/game/participant.rs"),
            _ => None,
        };
        let viewer_owner = match name.as_str() {
            "AgentChatRequest" | "PlayerAuthProof" => Some("crates/oasis7_proto/src/viewer.rs"),
            "PlayerAuthScheme" => Some("crates/oasis7_proto/src/viewer/negotiation.rs"),
            "RuntimeCognitionBaseBindingV1"
            | "RuntimeCognitionCommitRequestV1"
            | "RuntimeCognitionResponseArtifactV1" => {
                Some("crates/oasis7_agent_api/src/world_cognition.rs")
            }
            "CapabilityAudience"
            | "CapabilityCatalogEntry"
            | "CapabilityCatalogSnapshot"
            | "CapabilityPresenter"
            | "CapabilitySubject" => Some("crates/oasis7_wasm_abi/src/capability_v2.rs"),
            "ModuleCommandCatalogEntry" => Some("crates/oasis7_wasm_abi/src/lib.rs"),
            "ActionCatalogEntry"
            | "CapabilityInvocationContext"
            | "DecisionRequest"
            | "ObservationEnvelope"
            | "ProviderExecutionMode"
            | "ProviderInteractionTarget"
            | "ProviderMissionContext"
            | "ProviderNavigationNode"
            | "ProviderNearbyEntity"
            | "ProviderObservation"
            | "ProviderRecentEvent"
            | "ProviderSelfState" => Some("crates/oasis7_agent_api/src/provider.rs"),
            "BudgetContractV1"
            | "ContinuousAgentRequestContextV1"
            | "Digest32"
            | "RuntimeBindingV1" => Some("crates/oasis7_agent_api/src/cognition.rs"),
            "CognitionLeaseQuoteV1" | "CognitionLeaseRequestV1" => {
                Some("crates/oasis7_agent_api/src/legacy_economy.rs")
            }
            "CognitionContextDigestsV1"
            | "CognitionContinuationProposalV1"
            | "CognitionContinuationResumeRequestV1"
            | "CognitionWakeDispositionV1"
            | "ContinuationBudgetV1"
            | "ContinuationStatusV1"
            | "PreconditionSubjectV1"
            | "WakeConditionV1" => Some("crates/oasis7_agent_api/src/legacy_scheduler.rs"),
            "CanonicalAgentChatAuthorityV1" => {
                Some("crates/oasis7_proto/src/canonical_agent_chat.rs")
            }
            _ => None,
        };
        let owner = if let Some(owner) = viewer_owner {
            owner
        } else if let Some(owner) = game_owner {
            owner
        } else if safe {
            SAFE_OWNER
        } else if signed_leaf {
            WIRE_OWNER
        } else {
            OWNER
        };
        let (site, expected_attrs) = if name == "PlayerAuthScheme" {
            let Decl::Enum(variants) = decl else {
                return Err("Viewer auth scheme shape changed".into());
            };
            if !matches!(variants.variants.iter().collect::<Vec<_>>().as_slice(), [v]
                if v.ident == "Ed25519" && matches!(v.fields, Fields::Unit)
                    && v.attrs.iter().any(|a| a.path().is_ident("default")))
            {
                return Err("Viewer auth scheme default changed".into());
            }
            (
                Site::Enum(name),
                Attrs {
                    rename_all: Some("snake_case".into()),
                    ..Attrs::default()
                },
            )
        } else if [
            "ContinuationStatusV1",
            "TaskContextAuthorityModeV1",
            "ProviderExecutionMode",
        ]
        .contains(&name.as_str())
        {
            let Decl::Enum(variants) = decl else {
                return Err("continuation status shape changed".into());
            };
            if variants
                .variants
                .iter()
                .any(|v| !matches!(v.fields, Fields::Unit))
            {
                return Err("continuation status must remain a unit enum".into());
            }
            (
                Site::Enum(name),
                Attrs {
                    rename_all: Some("snake_case".into()),
                    ..Attrs::default()
                },
            )
        } else if name == "WorldServicePayloadV1" {
            (
                Site::Enum(name),
                Attrs {
                    tag: Some("kind".into()),
                    content: Some("payload".into()),
                    rename_all: Some("snake_case".into()),
                    ..Attrs::default()
                },
            )
        } else if name == "SchedulerOperationV1" {
            (
                Site::Enum(name),
                Attrs {
                    tag: Some("operation".into()),
                    content: Some("data".into()),
                    rename_all: Some("snake_case".into()),
                    ..Attrs::default()
                },
            )
        } else if name == "CapabilitySubject" {
            if !matches!(decl, Decl::Enum(_)) {
                return Err("capability subject shape changed".into());
            }
            (
                Site::Enum(name),
                Attrs {
                    tag: Some("kind".into()),
                    rename_all: Some("snake_case".into()),
                    ..Attrs::default()
                },
            )
        } else if name == "CognitionWakeDispositionV1" {
            if !matches!(decl, Decl::Enum(_)) {
                return Err("wake disposition shape changed".into());
            }
            (Site::Enum(name), Attrs::default())
        } else if name == "SafeAlternativeOperationV1" {
            if !matches!(decl, Decl::Enum(_)) {
                return Err("SafeAlternative operation shape changed".into());
            }
            (
                Site::Enum(name),
                Attrs {
                    tag: Some("operation".into()),
                    content: Some("data".into()),
                    rename_all: Some("snake_case".into()),
                    deny_unknown: true,
                    ..Attrs::default()
                },
            )
        } else if ["GameExecutorOperationV1", "GameNativeDelegationOperationV1"]
            .contains(&name.as_str())
        {
            if !matches!(decl, Decl::Enum(_)) {
                return Err(format!("Game control operation shape changed: {name}"));
            }
            (
                Site::Enum(name),
                Attrs {
                    tag: Some("operation".into()),
                    rename_all: Some("snake_case".into()),
                    deny_unknown: true,
                    ..Attrs::default()
                },
            )
        } else {
            if !matches!(decl, Decl::Struct(_)) {
                return Err(format!("unreviewed legacy declaration shape {name}"));
            }
            (
                Site::Struct,
                Attrs {
                    deny_unknown: safe
                        || game_owner.is_some()
                        || name == "FeedbackAckIntentV1"
                        || name == "CanonicalAgentChatAuthorityV1"
                        || name == "CognitionCausalProposalV1"
                        || name == "BudgetContractV1"
                        || name == "ContinuousAgentRequestContextV1",
                    ..Attrs::default()
                },
            )
        };
        let actual_attrs = if name == "Digest32" {
            emitter::verify_digest32(file, decl)?;
            Attrs::default()
        } else {
            site_attrs(decl.attributes(), site)?
        };
        if file != Path::new(owner) || actual_attrs != expected_attrs {
            return Err(format!("unreviewed legacy correlation declaration {name}"));
        }
        let generic = model.generic_struct(name)?;
        let target = owner_path(&model.name(name)?);
        identities.insert(model.graph.verify_seed_export(
            file,
            name,
            &target,
            Path::new(OUTLET),
        )?);
        for field in decl.fields() {
            let field_id = field.ident.as_ref();
            let skip_none = field_id.is_some_and(|id| match name.as_str() {
                "AgentChatRequest" => id != "agent_id" && id != "message",
                "CognitionIntentV1" => id == "causal_proposal" || id == "task_fence",
                "RuntimeBindingV1" => id == "finality_block_hash",
                "CapabilityAudience" => id == "target_id",
                "CapabilityPresenter" => id == "session_id" || id == "attestation_ref",
                "DecisionRequest" => matches!(
                    id.to_string().as_str(),
                    "provider_config_ref"
                        | "agent_profile"
                        | "fixture_id"
                        | "replay_id"
                        | "capability_catalog"
                        | "capability_invocation_context"
                ),
                "ObservationEnvelope" => {
                    id == "environment_class" || id == "fallback_reason" || id == "memory_summary"
                }
                "ProviderMissionContext" => id == "blocked_reason",
                "ProviderNearbyEntity" => id == "interaction_hint",
                "SafeAlternativeOperationV1" => id == "predecessor_request_id",
                "TaskContextIdentityV1" => {
                    id == "authority_mode" || id == "native_authorization_root"
                }
                _ => false,
            });
            let default_only = field_id.is_some_and(|id| match name.as_str() {
                "SchedulerIntentV1" => id == "task_prefix_binding_revision",
                "RuntimeCognitionBaseBindingV1" => id == "finality_block_hash",
                "PlayerAuthProof" => id == "scheme",
                "CapabilityCatalogSnapshot" => id == "entries",
                "ObservationEnvelope" => id == "recent_event_summary" || id == "action_catalog",
                "ProviderObservation" => id == "nearby_entities" || id == "recent_events",
                "ProviderSelfState" => id == "status_flags",
                "CognitionLeaseQuoteV1" => id == "payer_id" || id == "valid_until_tick",
                "CognitionContinuationProposalV1" => matches!(
                    id.to_string().as_str(),
                    "schema_version"
                        | "branch_id"
                        | "finality_epoch"
                        | "finality_block_hash"
                        | "finality_status"
                        | "reorg_epoch"
                        | "runtime_manifest_hash"
                        | "action_or_plan_kind"
                        | "action_or_envelope_digest"
                        | "baseline_observation_digest"
                        | "goal_digest"
                        | "policy_digest"
                        | "policy_revision"
                        | "precondition_summary"
                        | "next_wake_tick"
                        | "valid_until_tick"
                        | "source"
                ),
                "WakeConditionV1" => matches!(
                    id.to_string().as_str(),
                    "logical_tick"
                        | "event_digest"
                        | "receipt_id"
                        | "subject"
                        | "path_or_rule"
                        | "operator"
                        | "expected_value_bytes"
                ),
                _ => false,
            });
            let quote_default = field_id.filter(|id| {
                name == "CognitionLeaseQuoteV1"
                    && [
                        "resource_version",
                        "purpose",
                        "scope",
                        "policy_revision",
                        "authority_context",
                        "world_binding",
                    ]
                    .contains(&id.to_string().as_str())
            });
            let observation_default = field_id.and_then(|id| {
                if name != "ObservationEnvelope" {
                    return None;
                }
                match id.to_string().as_str() {
                    "mode" => Some("default_provider_execution_mode"),
                    "observation_schema_version" => Some("default_observation_schema_version"),
                    "action_schema_version" => Some("default_action_schema_version"),
                    _ => None,
                }
            });
            let empty_predicate = field_id.and_then(|id| match name.as_str() {
                "ObservationEnvelope" if id == "module_command_catalog" => Some("Vec::is_empty"),
                "CapabilityCatalogEntry" if id == "eligible_grant_ids" => Some("Vec::is_empty"),
                "ProviderSelfState" if id == "resource_summary" => Some("BTreeMap::is_empty"),
                "ProviderObservation"
                    if id == "local_navigation_graph"
                        || id == "hazard_summary"
                        || id == "interaction_targets" =>
                {
                    Some("Vec::is_empty")
                }
                _ => None,
            });
            let expected_field = if let Some(predicate) = empty_predicate {
                Attrs {
                    default: Some(None),
                    predicate: Some(predicate.into()),
                    skip: true,
                    ..Attrs::default()
                }
            } else if let Some(callback) = observation_default {
                Attrs {
                    default: Some(Some(callback.into())),
                    ..Attrs::default()
                }
            } else if let Some(id) = quote_default {
                Attrs {
                    default: Some(Some(format!("default_{id}"))),
                    ..Attrs::default()
                }
            } else if skip_none {
                Attrs {
                    default: Some(None),
                    predicate: Some("Option::is_none".into()),
                    skip: true,
                    ..Attrs::default()
                }
            } else if default_only {
                Attrs {
                    default: Some(None),
                    ..Attrs::default()
                }
            } else {
                Attrs::default()
            };
            if site_attrs(&field.attrs, Site::Field)? != expected_field {
                return Err(format!("unreviewed legacy correlation field {name}"));
            }
            // The only admitted generic parameter is the exact owner-local T.
            // Concrete arguments must themselves implement the sealed seed.
            if field.ty.to_token_stream().to_string() == "T" {
                if !generic {
                    return Err(format!("unbound legacy wrapper parameter {name}"));
                }
                continue;
            }
            let ty = owner_path(&model.ty_at(file, &field.ty)?);
            model
                .graph
                .verify_seed_type(file, &field.ty, &ty, Path::new(OUTLET))?;
        }
    }
    model.graph.audit_closed_effects(identities)?;
    let source = owner_path(&model.generate_types(closure)?);
    let source = source.replace(
        "decode_enum!(crate::world_service_wire::SchedulerOperationV1,",
        "decode_enum!(crate::legacy_world_service::SchedulerOperationV1,",
    );
    let source = source.replace(
        "decode_struct!(crate::world_service_wire::SchedulerIntentV1,",
        "decode_struct!(crate::legacy_world_service::SchedulerIntentV1,",
    );
    let operation = owner_path(&model.ty(&bindings::Graph::legacy_scheduler_operation())?);
    let source = source.replace(
        &operation,
        "crate::legacy_world_service::SchedulerOperationV1",
    );
    let source = source.replace(
        "decode_enum!(crate::world_service_wire::WorldServicePayloadV1,",
        "decode_enum!(crate::legacy_world_service::WorldServicePayloadV1,",
    ).replace(
        "crate::world_service_wire::SchedulerIntentV1<crate::legacy_world_service::SchedulerOperationV1>",
        "crate::legacy_world_service::SchedulerIntentV1",
    );
    let source = source
        .replace(
            "decode_struct!(crate::world_service_wire::CanonicalIntentResultV1,",
            "decode_struct!(crate::legacy_world_service::CanonicalIntentResultV1,",
        )
        .replace(
            "decode_struct!(crate::world_service_wire::AuthenticatedLookup,",
            "decode_struct!(crate::legacy_world_service::AuthenticatedLookup,",
        )
        .replace(
            "crate::world_service_wire::WorldServicePayloadV1<oasis7_proto::viewer::AgentChatRequest, crate::legacy_world_service::SchedulerIntentV1>",
            "crate::legacy_world_service::WorldServicePayloadV1",
        );
    let outlet_path = root.join(OUTLET);
    let directory = outlet_path
        .parent()
        .ok_or("missing legacy correlation seed directory")?;
    let mut index = String::from(
        "// Generated by tools/action_seed_codegen; do not edit.\n// Original declarations remain the sole wire ABI.\nuse super::*;\n\n",
    );
    for (shard, shard_source) in emitter::declaration_shards_with_limit(
        "legacy_correlation_seed",
        &source,
        "// Source: ",
        800,
    )? {
        let filename = format!("{shard}.rs");
        index += &format!("#[path = \"{filename}\"]\nmod {shard};\n");
        emitter::save_generated(&directory.join(&filename), &shard_source, check)?;
    }
    emitter::save_generated(&outlet_path, &index, check)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actual_correlation_outlet_matches_source_emitter() {
        crate::run_on_cached_test_worker(|| {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap();
            produce(root, true).unwrap();
        });
    }
}
