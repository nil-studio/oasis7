use crate::{
    world_service::{
        CommitRef, ExecutionBinding, SignedReadRequest, WorldIdentity, sign_read_request,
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
    },
    world_service_wire::AgentSignerDelegationChangeV1,
};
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
use serde_json::json;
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
    let read_commit = CommitRef {
        world: WorldIdentity {
            world_id: "world-a".into(),
            genesis_digest: "genesis-a".into(),
        },
        binding: ExecutionBinding {
            provider_world_id: "provider-a".into(),
            branch_id: "main".into(),
            finality_ref: "approved-contract-a".into(),
            reorg_generation: 0,
            governing_manifest_ref: "manifest-a".into(),
            authority_generation: 1,
            permission_generation: 2,
        },
        position: 7,
        execution_block_hash: "block-7".into(),
        state_root_ref: "root-7".into(),
    };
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
        let wrapped = TaskFactoryQuoteResponseV1::Quote(Box::new(quote.clone()));
        wrapped.validate_against(&original).unwrap();
        assert_eq!(
            serde_json::to_vec(&quote).unwrap(),
            serde_json::to_vec(&wrapped).unwrap()
        );
        assert_eq!(
            signing_bytes(TASK_FACTORY_QUOTE_PATH, &quote).unwrap(),
            signing_bytes(TASK_FACTORY_QUOTE_PATH, &wrapped).unwrap()
        );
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

// Independent vectors for the pre-split canonical CBOR tuple
// ("oasis7.world-service.v1", route, rejection) and public test seed 0x49 × 32.
// Each route must reject the other one's signature domain.
#[test]
fn quote_denials_keep_the_original_signing_domains() {
    use crate::world_service::task_factory_quote::FactoryQuoteDenialV1;
    use oasis7_client_api::world_service::{SignedReadRequest, verify_read_request};

    fn check<T: serde::Serialize>(
        domain: &str,
        other: &str,
        denial: T,
        expected_bytes: &str,
        expected_signature: &str,
    ) {
        assert_eq!(
            hex::encode(signing_bytes(domain, &denial).unwrap()),
            expected_bytes
        );
        let signed: SignedReadRequest<T> =
            sign_read_request(domain, denial, &"49".repeat(32)).unwrap();
        assert_eq!(signed.signature_hex, expected_signature);
        verify_read_request(domain, &signed).unwrap();
        assert!(verify_read_request(other, &signed).is_err());
    }

    check(
        TASK_FACTORY_QUOTE_PATH,
        TASK_RECIPE_QUOTE_PATH,
        FactoryQuoteDenialV1::FactoryNotAuthorized,
        "83776f61736973372e776f726c642d736572766963652e763178242f76312f776f726c642f707269766174652d7461736b2f666163746f72792d71756f746576666163746f72795f6e6f745f617574686f72697a6564",
        "89f357870675f2baf44955eb047fcb21abd3631e2123586c7a683aef3d88139525da8aa71788205cd44de040bd2e935a6e405bce043950f83dc4de3dc95c2403",
    );

    check(
        TASK_RECIPE_QUOTE_PATH,
        TASK_FACTORY_QUOTE_PATH,
        RecipeQuoteDenialV1::RecipeNotAuthorized,
        "83776f61736973372e776f726c642d736572766963652e763178232f76312f776f726c642f707269766174652d7461736b2f7265636970652d71756f7465757265636970655f6e6f745f617574686f72697a6564",
        "63c57e8f9120e0995e5a22136bb678df78b70dfe8eba814e1e4a22b6b36ed591513e77d9ea3f6749105c0f99894e7981128f7cfad12802e63f2bd0c4dd783d0b",
    );
}
