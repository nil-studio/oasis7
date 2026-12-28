use super::*;
use oasis7_agent_api::{
    game::{
        DecimalU64, GameExecutorBindingV1, GameGoalReferenceV1, GameTaskFenceV1, GameTaskStatusV1,
        TaskContextAuthorityModeV1, TaskContextIdentityV1,
    },
    h_v1,
    world_action::{Action, MaterialLedgerId},
    world_cognition::RuntimeCognitionBaseBindingV1,
    world_quote::{
        AgentDelegationAuthorizationV1, AgentDelegationGrantV1, BuiltinFactoryStartPreview,
        BuiltinRecipeStartPreview, FACTORY_KIND_MINER_MK1, FACTORY_KIND_RADIATION_POWER_MK1,
        FactoryBuildPowerObligationV1, FactoryConstructionPowerMode, NativeBuiltinFactoryQuote,
        NativeBuiltinRecipeQuote, RECIPE_MINER_EXTRACT_IRON_ORE,
        builtin_or_progression_factory_spec, builtin_or_progression_recipe_plan,
        progression_factory_construction_electricity_cost,
    },
};
use oasis7_client_api::{
    world_service::{
        INTENT_REJECTION_CODE_ALLOWLIST, classify_intent_rejection_code,
        decode_closed_service_response, request_digest, sign_read_request, sign_service_response,
        signing_bytes,
        task_context::{
            NativeTaskAuthorityV1, TASK_CONTEXT_LEASE_TICKS, TASK_CONTEXT_READ_PATH,
            TaskContextGetV1, TaskPublicContextV1,
        },
        task_factory_quote::{
            TASK_FACTORY_QUOTE_PATH, TaskFactoryQuoteRequestV1, TaskFactoryQuoteResponseV1,
            TaskFactoryQuoteV1,
        },
        task_recipe_quote::{
            RecipeQuoteDenialV1, TASK_RECIPE_QUOTE_PATH, TaskRecipeQuoteDeniedV1,
            TaskRecipeQuoteRequestV1, TaskRecipeQuoteResponseV1, TaskRecipeQuoteV1,
        },
        verify_service_response,
    },
    world_service_wire::AgentSignerDelegationChangeV1,
};
use std::collections::BTreeMap;

fn task_quote_fixture() -> (
    String,
    SignedReadRequest<TaskContextGetV1>,
    RuntimeCognitionBaseBindingV1,
    TaskPublicContextV1,
) {
    let key = hex::encode([73u8; 32]);
    let public = sign_read_request("key", (), &key)
        .unwrap()
        .subject_public_key;
    let native_root = format!("blake3:{}", "77".repeat(32));
    let cap_root = format!("blake3:{}", "88".repeat(32));
    let fence = GameTaskFenceV1 {
        world_id: "world-a".into(),
        genesis_digest: "genesis-a".into(),
        branch_id: "main".into(),
        reorg_epoch: DecimalU64(0),
        agent_id: "agent-a".into(),
        owner_binding: "owner-a".into(),
        owner_generation: DecimalU64(1),
        owner_public_key: public.clone(),
        task_id: "task-a".into(),
        task_revision: DecimalU64(3),
        task_status: GameTaskStatusV1::Active,
        latest_goal_revision: DecimalU64(1),
        active_goal_revision: DecimalU64(1),
        active_goal_reference: Some(GameGoalReferenceV1 {
            goal_revision: DecimalU64(1),
            goal_ref: "ab".repeat(32),
            prepare_operation_id: "prepare".into(),
            publish_operation_id: "publish".into(),
            activation_committed_height: DecimalU64(4),
        }),
        executor_epoch: DecimalU64(1),
        executor_binding: Some(GameExecutorBindingV1 {
            executor_id: "executor".into(),
            executor_public_key: public.clone(),
            delegation_generation: DecimalU64(1),
            executor_epoch: DecimalU64(1),
        }),
    };
    let mode = Some(TaskContextAuthorityModeV1::NativeExecutorV1);
    let context = TaskContextIdentityV1 {
        authority_mode: mode,
        native_authorization_root: Some(native_root.clone()),
        schema_revision: TaskContextAuthorityModeV1::schema_revision(mode),
        fence: fence.clone(),
        agent_session_id: "session".into(),
        agent_turn_id: "turn".into(),
        decision_request_id: "decision".into(),
        retry_seq: 1,
        transport_attempt: 1,
        request_commitment: format!("blake3:{}", "11".repeat(32)),
        context_commitment: format!("blake3:{}", "22".repeat(32)),
        provider_invocation_commitment: format!("blake3:{}", "33".repeat(32)),
        valid_until_tick: DecimalU64(4 + TASK_CONTEXT_LEASE_TICKS),
    };
    let context_proof = sign_read_request(
        TASK_CONTEXT_READ_PATH,
        TaskContextGetV1 {
            schema_revision: 1,
            context,
            prepare_operation_id: "prepare-context".into(),
        },
        &key,
    )
    .unwrap();
    let base = RuntimeCognitionBaseBindingV1 {
        world_id: "world-a".into(),
        branch_id: "main".into(),
        finality_epoch: 0,
        finality_block_hash: None,
        finality_status: "pending".into(),
        base_tick: 4,
        base_world_hash: format!("blake3:{}", "55".repeat(32)),
        reorg_epoch: 0,
        runtime_manifest_hash: format!("blake3:{}", "66".repeat(32)),
    };
    let mut read_commit = commit(7);
    read_commit.binding.branch_id = "main".into();
    read_commit.binding.reorg_generation = 0;
    let public_context = TaskPublicContextV1 {
        read_commit,
        captured_base_binding: base.clone(),
        provider_authority: None,
        native_authority: Some(NativeTaskAuthorityV1 {
            schema_revision: 1,
            authority_mode: TaskContextAuthorityModeV1::NativeExecutorV1,
            fence,
            signer_delegation: AgentSignerDelegationChangeV1 {
                world_id: "world-a".into(),
                branch_id: "main".into(),
                agent_id: "agent-a".into(),
                owner_binding: "owner-a".into(),
                agent_identity_generation: 1,
                generation: 1,
                delegate_public_key: public,
                revoked: false,
                nonce: 1,
            },
            capability_authorization_root: cap_root.clone(),
            capability_snapshot_hash: h_v1("oasis7.runtime.manifest.v1", &cap_root).to_string(),
            authority_context_hash: h_v1("oasis7.runtime.authority-context.v1", &cap_root)
                .to_string(),
            native_authorization_root: native_root,
            native_delegation_authorizations: vec![],
            logical_tick: 4,
            valid_until_tick: 4 + TASK_CONTEXT_LEASE_TICKS,
        }),
        actor_observation: json!({"tick": 4}),
    };
    (key, context_proof, base, public_context)
}

fn grant(object_id: &str, action_kind: &str, cost_units: u64) -> AgentDelegationAuthorizationV1 {
    AgentDelegationAuthorizationV1 {
        grant: AgentDelegationGrantV1 {
            grant_id: format!("grant-{object_id}"),
            source_id: "starter_claim:agent-a:0".into(),
            issuer_id: "owner-a".into(),
            owner_id: "owner-a".into(),
            organization_id: None,
            agent_id: "agent-a".into(),
            object_id: object_id.into(),
            action_kinds: vec![action_kind.into()],
            revision: 1,
            period_id: "p1".into(),
            valid_from_tick: 0,
            valid_until_tick: 64,
            limit_units: 32,
            resource_kind: "electricity".into(),
            revoked: false,
        },
        cost_units,
        spent_units: 0,
        remaining_units: 32,
    }
}

#[test]
fn progression_factory_quotes_validate_for_miner_and_zero_power_radiation_plant() {
    let (key, context_proof, base, public_context) = task_quote_fixture();
    for (factory_kind, factory_id) in [
        (FACTORY_KIND_MINER_MK1, "homestead-miner-1"),
        (FACTORY_KIND_RADIATION_POWER_MK1, "homestead-rad-power-1"),
    ] {
        let spec = builtin_or_progression_factory_spec(factory_kind, factory_id).unwrap();
        let cost = progression_factory_construction_electricity_cost(factory_kind).unwrap();
        let cost_u64 = u64::try_from(cost).unwrap();
        let mut before = BTreeMap::new();
        let mut after = BTreeMap::new();
        for item in &spec.build_cost {
            before.insert(item.kind.clone(), item.amount + 4);
            after.insert(item.kind.clone(), 4);
        }
        let original = sign_read_request(
            TASK_FACTORY_QUOTE_PATH,
            TaskFactoryQuoteRequestV1 {
                schema_revision: 1,
                context_proof: context_proof.clone(),
                expected_base_binding: base.clone(),
                factory_id: factory_id.into(),
                factory_kind: factory_kind.into(),
                site_id: "homestead-site-1".into(),
            },
            &key,
        )
        .unwrap();
        let electricity_before = 10;
        let electricity_after = electricity_before - cost;
        let quote = TaskFactoryQuoteV1 {
            schema_revision: 1,
            context: context_proof.request.context.clone(),
            read_commit: public_context.read_commit.clone(),
            current_public_context: public_context.clone(),
            quote: NativeBuiltinFactoryQuote {
                action: Action::BuildFactory {
                    builder_agent_id: "agent-a".into(),
                    site_id: "homestead-site-1".into(),
                    spec: spec.clone(),
                },
                quoted_at_tick: 4,
                authorization: grant(factory_id, "BuildFactory", cost_u64),
                electricity_before,
                electricity_after: Some(electricity_after),
                rejection: None,
                preview: Some(BuiltinFactoryStartPreview {
                    consume_ledger: MaterialLedgerId::agent("agent-a"),
                    consume: spec.build_cost,
                    duration_ticks: spec.build_time_ticks.max(1),
                    site_authority_revision: 1,
                    site_location_id: "loc-homestead-1".into(),
                    location_anchor_revision: 1,
                    construction_power_obligation: FactoryBuildPowerObligationV1 {
                        payer_agent_id: "agent-a".into(),
                        profile_key: factory_id.into(),
                        profile_revision: 1,
                        electricity_amount: cost,
                        mode: FactoryConstructionPowerMode::StartOnlySink,
                        material_ledger: Some(MaterialLedgerId::agent("agent-a")),
                        electricity_before: Some(electricity_before),
                        electricity_after: Some(electricity_after),
                        material_balances_before: Some(before),
                        material_balances_after: Some(after),
                    },
                }),
            },
        };
        quote.validate_against(&original).unwrap();
        TaskFactoryQuoteResponseV1::Quote(Box::new(quote))
            .validate_against(&original)
            .unwrap();
    }
}

#[test]
fn progression_mining_recipe_quote_and_recipe_denial_validate_and_retain_wire_compat() {
    let (key, context_proof, base, public_context) = task_quote_fixture();
    let batches = 2u32;
    let plan = builtin_or_progression_recipe_plan(RECIPE_MINER_EXTRACT_IRON_ORE, batches).unwrap();
    let cost_u64 = u64::try_from(plan.power_required).unwrap();
    let original = sign_read_request(
        TASK_RECIPE_QUOTE_PATH,
        TaskRecipeQuoteRequestV1 {
            schema_revision: 1,
            context_proof: context_proof.clone(),
            expected_base_binding: base,
            factory_id: "homestead-miner-1".into(),
            recipe_id: RECIPE_MINER_EXTRACT_IRON_ORE.into(),
            batches,
        },
        &key,
    )
    .unwrap();
    let quoted = TaskRecipeQuoteV1 {
        schema_revision: 1,
        context: context_proof.request.context.clone(),
        read_commit: public_context.read_commit.clone(),
        current_public_context: public_context.clone(),
        quote: NativeBuiltinRecipeQuote {
            action: Action::ScheduleRecipe {
                requester_agent_id: "agent-a".into(),
                factory_id: "homestead-miner-1".into(),
                recipe_id: RECIPE_MINER_EXTRACT_IRON_ORE.into(),
                plan: plan.clone(),
                logistics_route_ids: vec![],
                logistics_path_ids: vec![],
            },
            quoted_at_tick: 4,
            authorization: grant("homestead-miner-1", "ScheduleRecipe", cost_u64),
            electricity_before: 40,
            electricity_after: Some(40 - plan.power_required),
            rejection: None,
            preview: Some(BuiltinRecipeStartPreview {
                consume_ledger: MaterialLedgerId::site("homestead-site-1"),
                output_ledger: MaterialLedgerId::site("homestead-site-1"),
                consume: plan.consume,
                produce: plan.produce,
                byproducts: plan.byproducts,
                power_required: plan.power_required,
                duration_ticks: plan.duration_ticks,
            }),
        },
    };
    quoted.validate_against(&original).unwrap();
    let wrapped = TaskRecipeQuoteResponseV1::Quote(Box::new(quoted.clone()));
    wrapped.validate_against(&original).unwrap();

    // Untagged response Quote variant must keep byte-for-byte JSON and CBOR signing compatibility.
    assert_eq!(
        serde_json::to_vec(&quoted).unwrap(),
        serde_json::to_vec(&wrapped).unwrap()
    );
    assert_eq!(
        signing_bytes(TASK_RECIPE_QUOTE_PATH, &quoted).unwrap(),
        signing_bytes(TASK_RECIPE_QUOTE_PATH, &wrapped).unwrap()
    );

    let denied = TaskRecipeQuoteDeniedV1 {
        schema_revision: 1,
        context: context_proof.request.context,
        read_commit: public_context.read_commit.clone(),
        current_public_context: public_context,
        reason: RecipeQuoteDenialV1::RecipeNotAuthorized,
        no_action_submitted: true,
    };
    let denied_response = TaskRecipeQuoteResponseV1::Denied(Box::new(denied.clone()));
    denied_response.validate_against(&original).unwrap();
    let decoded: TaskRecipeQuoteResponseV1 =
        serde_json::from_slice(&serde_json::to_vec(&denied_response).unwrap()).unwrap();
    assert!(matches!(decoded, TaskRecipeQuoteResponseV1::Denied(_)));

    let mut invalid_denied = denied;
    invalid_denied.no_action_submitted = false;
    assert!(invalid_denied.validate_against(&original).is_err());
}

#[test]
fn rejected_outcome_rejection_code_wire_compatibility_and_anti_oracle_allowlist() {
    let legacy_json = json!({
        "contract_version": 1,
        "correlation": correlation(),
        "outcome": {
            "status": "rejected",
            "reason": "conflict"
        }
    });
    let legacy: IntentResponse<Value> = serde_json::from_value(legacy_json.clone()).unwrap();
    assert_eq!(
        legacy.outcome,
        IntentOutcome::Rejected {
            reason: WorldServiceErrorKind::Conflict,
            rejection_code: None,
        }
    );
    legacy.validate(&correlation()).unwrap();
    assert_eq!(serde_json::to_value(&legacy).unwrap(), legacy_json);

    let service_secret = hex::encode([55u8; 32]);
    let service_pub = sign_read_request("svc", (), &service_secret)
        .unwrap()
        .subject_public_key;
    for &code in INTENT_REJECTION_CODE_ALLOWLIST {
        let with_code = IntentResponse::<Value> {
            gameplay_submit_tick: None,
            terminal_recovery_authority: None,
            formal_profile: None,
            execution_evidence_scope: None,
            contract_version: 1,
            correlation: correlation(),
            outcome: IntentOutcome::Rejected {
                reason: WorldServiceErrorKind::Conflict,
                rejection_code: Some(code.into()),
            },
        };
        with_code.validate(&correlation()).unwrap();
        let digest = request_digest("lookup", &"req").unwrap();
        let signed =
            sign_service_response("lookup", digest.clone(), with_code, &service_secret).unwrap();
        let closed: oasis7_client_api::world_service::SignedServiceResponse<IntentResponse<Value>> =
            decode_closed_service_response(serde_json::to_value(&signed).unwrap()).unwrap();
        verify_service_response("lookup", &digest, &closed, &service_pub).unwrap();
        assert_eq!(
            closed.payload.outcome,
            IntentOutcome::Rejected {
                reason: WorldServiceErrorKind::Conflict,
                rejection_code: Some(code.into()),
            }
        );
    }

    let oracle_leak = IntentResponse::<Value> {
        gameplay_submit_tick: None,
        terminal_recovery_authority: None,
        formal_profile: None,
        execution_evidence_scope: None,
        contract_version: 1,
        correlation: correlation(),
        outcome: IntentOutcome::Rejected {
            reason: WorldServiceErrorKind::Conflict,
            rejection_code: Some("factory:alice-private-smelter not found".into()),
        },
    };
    assert_eq!(
        oracle_leak.validate(&correlation()),
        Err(ContractError("unsupported intent rejection code"))
    );

    assert_eq!(classify_intent_rejection_code(None), None);
    for (raw, expected) in [
        (
            "DistributedValidationFailed { reason: \"stale_base\" }",
            "stale_base",
        ),
        (
            "ResourceBalanceInvalid { reason: \"agent_delegation:grant_scope_mismatch\" }",
            "grant_required",
        ),
        (
            "ResourceBalanceInvalid { reason: \"agent_delegation:budget_exhausted\" }",
            "grant_required",
        ),
        (
            "ResourceBalanceInvalid { reason: \"agent_delegation:asset_source_unsupported\" }",
            "asset_source_unauthorized",
        ),
        (
            "InsufficientMaterial { material_kind: \"iron_ore\", requested: 8, available: 0 }",
            "insufficient_material",
        ),
        (
            "InsufficientResource { agent_id: \"a\", kind: Electricity, requested: 8, available: 2 }",
            "insufficient_electricity",
        ),
        (
            "MaterialTransferDistanceExceeded { distance_km: 50, max_distance_km: 10 }",
            "route_unavailable",
        ),
        (
            "FactoryBusy { factory_id: \"f\", active_jobs: 2, recipe_slots: 2 }",
            "capacity_exceeded",
        ),
        ("lease_not_found", "task_fenced"),
        (
            "ResourceBalanceInvalid { reason: \"agent_delegation:action_unsupported\" }",
            "grant_required",
        ),
        (
            "ResourceBalanceInvalid { reason: \"agent_delegation:quote_units_mismatch\" }",
            "grant_required",
        ),
        (
            "ResourceBalanceInvalid { reason: \"agent_delegation:owner_source_unavailable\" }",
            "grant_required",
        ),
        (
            "colocated direct handoff denied: source ledger outside requester owner scope",
            "asset_source_unauthorized",
        ),
        (
            "colocated direct handoff denied: target ledger outside requester owner scope",
            "asset_source_unauthorized",
        ),
        (
            "maker `agent-a` lacks authority on site `site-private`",
            "asset_source_unauthorized",
        ),
        (
            "agent `agent-a` lacks write authority on ledger Site(\"site-private\")",
            "asset_source_unauthorized",
        ),
        (
            "pioneer_lease_escrow_requires_starter_factory_built",
            "asset_source_unauthorized",
        ),
        (
            "cross-location material transfer cannot use zero-distance direct handoff",
            "route_unavailable",
        ),
        (
            "colocated direct handoff denied: source spatial authority inactive or unready",
            "route_unavailable",
        ),
        (
            "colocated direct handoff denied: target spatial authority inactive or unready",
            "route_unavailable",
        ),
        (
            "site `site-a` spatial authority inactive: location_anchor_inactive",
            "route_unavailable",
        ),
        (
            "site `site-a` has no active spatial authority configured",
            "route_unavailable",
        ),
        (
            "agent `agent-a` is not co-located at `loc-depot`",
            "route_unavailable",
        ),
        (
            "target material ledger stack_limit exceeded",
            "capacity_exceeded",
        ),
        (
            "site `depot-0` active escrow beacon cap reached (4/4)",
            "capacity_exceeded",
        ),
        (
            "FactoryNotFound { factory_id: \"alice-private-factory\" }",
            "action_rejected",
        ),
    ] {
        let code = classify_intent_rejection_code(Some(raw));
        assert_eq!(code, Some(expected), "raw diagnostic: {raw}");
        assert!(INTENT_REJECTION_CODE_ALLOWLIST.contains(&code.unwrap()));
    }
}
