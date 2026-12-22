//! Progression factory/recipe quotes, symmetric RecipeNotAuthorized denial,
//! and bounded anti-oracle rejection_code over real private/public HTTP handlers.
use super::super::logistics_playtest::{
    bootstrap_claimed_task_agent_world, persist_local_task_driver,
};
use super::*;
use oasis7_agent_api::world_quote::{
    FACTORY_KIND_MINER_MK1, FACTORY_KIND_RADIATION_POWER_MK1, RECIPE_MINER_EXTRACT_IRON_ORE,
    builtin_or_progression_factory_spec, progression_factory_construction_electricity_cost,
};
use oasis7_client_api::world_service::task_context::verify_private_reply;

fn build_task_fixture(
    dir: PathBuf,
    mut driver: NodeRuntimeExecutionDriver,
    world: WorldIdentity,
    owner: String,
    owner_public: String,
) -> Fixture {
    let create = game_task_tests::create(&world, &owner, "progression-task");
    commit(&mut driver, 3, create.clone());
    let c = game_task::current_control(&driver.execution_world, "agent-a")
        .unwrap()
        .unwrap();
    let private = dir.canonicalize().unwrap().join("private-goals");
    let store = PrivateGoalStore::open(&private, [7; 32]).unwrap();
    let content = production_playtest::goal();
    let goal = sign_goal_prepare(
        GameGoalPrepareV1 {
            api_rev: 1,
            world_id: world.world_id.clone(),
            genesis_digest: world.genesis_digest.clone(),
            task_id: c.task_id.clone(),
            agent_id: c.agent_id.clone(),
            owner_public_key: owner_public.clone(),
            owner_binding: c.owner_binding.clone(),
            owner_generation: c.owner_generation,
            branch_id: c.branch_id.clone(),
            reorg_epoch: c.reorg_epoch,
            expected_task_revision: c.task_revision,
            expected_latest_goal_revision: c.latest_goal_revision,
            goal_revision: DecimalU64(1),
            client_operation_id: "progression-goal".into(),
            client_nonce: "ab".repeat(32),
            goal_digest: game_goal_version_digest(&c.task_id, DecimalU64(1), &content).unwrap(),
            content,
        },
        &owner,
    )
    .unwrap();
    let receipt = store.prepare(&goal).unwrap();
    let publish = publication(&goal, &receipt, "progression-publish".into()).unwrap();
    commit(
        &mut driver,
        4,
        request(
            &world,
            WorldServicePayloadV1::GameGoalPublish(
                sign_read_request(GAME_GOAL_PUBLISH_DOMAIN, publish, &owner).unwrap(),
            ),
        ),
    );
    let delegate = hex::encode([73; 32]);
    let delegate_public = sign_read_request("key", (), &delegate)
        .unwrap()
        .subject_public_key;
    commit(
        &mut driver,
        5,
        request(
            &world,
            WorldServicePayloadV1::Delegation(
                sign_read_request(
                    "delegation",
                    AgentSignerDelegationChangeV1 {
                        world_id: world.world_id.clone(),
                        branch_id: "main".into(),
                        agent_id: "agent-a".into(),
                        owner_binding: "owner-a".into(),
                        agent_identity_generation: 1,
                        delegate_public_key: delegate_public.clone(),
                        generation: 1,
                        revoked: false,
                        nonce: 1,
                    },
                    &owner,
                )
                .unwrap(),
            ),
        ),
    );
    let c = game_task::current_control(&driver.execution_world, "agent-a")
        .unwrap()
        .unwrap();
    commit(
        &mut driver,
        6,
        request(
            &world,
            WorldServicePayloadV1::GameExecutorControl(
                sign_read_request(
                    GAME_EXECUTOR_CONTROL_DOMAIN,
                    GameExecutorControlV1 {
                        api_rev: 1,
                        client_operation_id: "bind-progression".into(),
                        fence: GameTaskFenceV1::from_control(&c),
                        operation: GameExecutorOperationV1::Bind {
                            executor_id: "progression-executor".into(),
                            executor_public_key: delegate_public,
                            delegation_generation: DecimalU64(1),
                        },
                    },
                    &owner,
                )
                .unwrap(),
            ),
        ),
    );
    let signer = crate::feedback_submit_api::FeedbackSubmitSigner {
        private_key_hex: owner.clone(),
        public_key_hex: owner_public,
    };
    let runtime = Arc::new(Mutex::new(oasis7_node::NodeRuntime::new(
        oasis7_node::NodeConfig::new("node-a", "w1", NodeRole::Sequencer).unwrap(),
    )));
    let control = game_task::current_control(&driver.execution_world, "agent-a")
        .unwrap()
        .unwrap();
    let prepare = sign_read_request(
        TASK_CONTEXT_PREPARE_PATH,
        TaskContextPrepareV1 {
            authority_mode: None,
            schema_revision: 1,
            fence: GameTaskFenceV1::from_control(&control),
            client_operation_id: "progression-prepare".into(),
            client_nonce: "ef".repeat(32),
        },
        &delegate,
    )
    .unwrap();
    let (status, body) = http(
        &dir,
        &runtime,
        &signer,
        Some(&store),
        TASK_CONTEXT_PREPARE_PATH,
        &prepare,
        "",
    );
    assert_eq!(status, 200);
    let prepared: PreparedTaskContextV1 = serde_json::from_value(body["payload"].clone()).unwrap();
    let prefix = request(
        &world,
        WorldServicePayloadV1::Scheduler(
            sign_read_request("scheduler", public_prefix(&prepared).unwrap(), &delegate).unwrap(),
        ),
    );
    commit(&mut driver, 7, prefix.clone());
    assert!(
        game_task_tests::recorded(&driver, &prefix)
            .rejected
            .is_none()
    );
    let get = sign_read_request(
        TASK_CONTEXT_READ_PATH,
        TaskContextGetV1 {
            schema_revision: 1,
            context: prepared.identity,
            prepare_operation_id: prepare.request.client_operation_id,
        },
        &delegate,
    )
    .unwrap();
    let (status, _) = http(
        &dir,
        &runtime,
        &signer,
        Some(&store),
        TASK_CONTEXT_READ_PATH,
        &get,
        "",
    );
    assert_eq!(status, 200);
    Fixture {
        dir,
        driver,
        world,
        owner,
        delegate,
        store,
        signer,
        runtime,
        get,
        create,
        height: 8,
    }
}

fn progression_fixture() -> Fixture {
    let mut state = WorldState::default();
    state.material_ledgers.insert(
        oasis7_runtime::MaterialLedgerId::agent("agent-a"),
        [("iron_ingot".into(), 24)].into_iter().collect(),
    );
    state.material_ledgers.insert(
        oasis7_runtime::MaterialLedgerId::site("homestead-site"),
        [("fragment_iron_vein".into(), 16), ("iron_ore".into(), 0)]
            .into_iter()
            .collect(),
    );
    for (kind, id) in [
        (FACTORY_KIND_RADIATION_POWER_MK1, "homestead-rad-1"),
        (FACTORY_KIND_MINER_MK1, "homestead-miner-1"),
        (FACTORY_KIND_MINER_MK1, "built-miner-1"),
    ] {
        let spec = builtin_or_progression_factory_spec(kind, id).unwrap();
        state.factory_profiles.insert(
            id.into(),
            oasis7_runtime::FactoryProfileV1 {
                factory_id: id.into(),
                tier: spec.tier,
                recipe_slots: spec.recipe_slots,
                tags: spec.tags.clone(),
            },
        );
        if id == "built-miner-1" {
            state.factories.insert(
                id.into(),
                oasis7_runtime::FactoryState {
                    factory_id: id.into(),
                    site_id: "homestead-site".into(),
                    builder_agent_id: "agent-a".into(),
                    spec,
                    input_ledger: oasis7_runtime::MaterialLedgerId::site("homestead-site"),
                    output_ledger: oasis7_runtime::MaterialLedgerId::site("homestead-site"),
                    durability_ppm: 1_000_000,
                    production: Default::default(),
                    site_authority_revision: Some(1),
                    site_location_id: Some("homestead-location".into()),
                    location_anchor_revision: Some(1),
                    construction_power_profile_key: None,
                    construction_power_profile_revision: None,
                    built_at: 0,
                },
            );
        }
    }
    let (dir, identity, owner, public, mut world) = bootstrap_claimed_task_agent_world(
        state,
        true,
        |world| {
            world
                .set_agent_resource_balance(
                    "agent-a",
                    oasis7_agent_api::world_action::ResourceKind::Electricity,
                    60,
                )
                .unwrap();
        },
        |world| {
            world
                .install_test_provider_capability_fixture_without_cognition_balance("agent-a")
                .unwrap();
        },
    );
    world
        .set_location_anchor(oasis7_runtime::LocationAnchorV1 {
            location_id: "homestead-location".into(),
            active: true,
            authority_revision: 1,
            effective_at: 0,
        })
        .unwrap();
    world
        .set_agent_location_authority(oasis7_runtime::AgentLocationAuthorityV1 {
            agent_id: "agent-a".into(),
            location_id: "homestead-location".into(),
            active: true,
            authority_revision: 1,
            effective_at: 0,
        })
        .unwrap();
    world
        .set_factory_site_authority(oasis7_runtime::FactorySiteAuthorityV1 {
            site_id: "homestead-site".into(),
            location_id: "homestead-location".into(),
            owner_agent_id: "agent-a".into(),
            authorized_agent_ids: vec![],
            chunk_ready: true,
            active: true,
            authority_revision: 1,
            registered_at: 0,
        })
        .unwrap();
    for (kind, id) in [
        (FACTORY_KIND_RADIATION_POWER_MK1, "homestead-rad-1"),
        (FACTORY_KIND_MINER_MK1, "homestead-miner-1"),
    ] {
        let cost = progression_factory_construction_electricity_cost(kind).unwrap();
        world
            .set_factory_construction_power_profile(
                oasis7_runtime::FactoryConstructionPowerProfileV1 {
                    factory_id: id.into(),
                    factory_kind: kind.into(),
                    source_module_id: None,
                    electricity_amount: cost,
                    mode: oasis7_runtime::FactoryConstructionPowerMode::StartOnlySink,
                    authority_revision: 1,
                    active: true,
                },
            )
            .unwrap();
    }
    let source_id = format!(
        "starter_claim:agent-a:{}",
        world.state().starter_oc_claims["agent-a"].claimed_at
    );
    for (grant_id, object_id, action_kind, limit_units) in [
        ("grant-build-rad", "homestead-rad-1", "BuildFactory", 8u64),
        (
            "grant-build-miner",
            "homestead-miner-1",
            "BuildFactory",
            8u64,
        ),
        ("grant-mine-iron", "built-miner-1", "ScheduleRecipe", 32u64),
    ] {
        world
            .install_test_native_delegation_grant(oasis7_runtime::AgentDelegationGrantV1 {
                grant_id: grant_id.into(),
                source_id: source_id.clone(),
                issuer_id: "owner-a".into(),
                owner_id: "owner-a".into(),
                organization_id: None,
                agent_id: "agent-a".into(),
                object_id: object_id.into(),
                action_kinds: vec![action_kind.into()],
                revision: 1,
                period_id: "progression-test".into(),
                valid_from_tick: 0,
                valid_until_tick: 1000,
                limit_units,
                resource_kind: "electricity".into(),
                revoked: false,
            })
            .unwrap();
    }
    let driver = persist_local_task_driver(&dir, &identity, &world);
    build_task_fixture(dir, driver, identity, owner, public)
}

#[test]
fn task_recipe_selection_denial_is_signed_read_only_and_bound_to_exact_request() {
    let f = fixture(true);
    let base = f
        .driver
        .execution_world
        .current_cognition_base_binding()
        .unwrap();
    let results_before = f
        .driver
        .execution_world
        .capability_revocation_state()
        .world_service_results
        .clone();

    for recipe_id in [
        oasis7_runtime::STARTER_SMELTER_RECIPE_ID,
        RECIPE_MINER_EXTRACT_IRON_ORE,
    ] {
        let proof = sign_read_request(
            TASK_RECIPE_QUOTE_PATH,
            TaskRecipeQuoteRequestV1 {
                schema_revision: 1,
                context_proof: f.get.clone(),
                expected_base_binding: base.clone(),
                factory_id: "ungranted-factory-choice".into(),
                recipe_id: recipe_id.into(),
                batches: 1,
            },
            &f.delegate,
        )
        .unwrap();
        let (status, body) = http(
            &f.dir,
            &f.runtime,
            &f.signer,
            Some(&f.store),
            TASK_RECIPE_QUOTE_PATH,
            &proof,
            "",
        );
        assert_eq!(
            status, 200,
            "missing recipe grant must return 200 Denied: {body}"
        );
        let response: SignedServiceResponse<TaskRecipeQuoteResponseV1> =
            serde_json::from_value(body).unwrap();
        verify_private_reply(
            TASK_RECIPE_QUOTE_PATH,
            &proof,
            &response,
            &f.signer.public_key_hex,
        )
        .unwrap();
        response.payload.validate_against(&proof).unwrap();
        let TaskRecipeQuoteResponseV1::Denied(denial) = &response.payload else {
            panic!("expected RecipeNotAuthorized denial for {recipe_id}");
        };
        assert_eq!(denial.reason, RecipeQuoteDenialV1::RecipeNotAuthorized);
        assert!(denial.no_action_submitted);

        let mut tampered = response.clone();
        if let TaskRecipeQuoteResponseV1::Denied(d) = &mut tampered.payload {
            d.no_action_submitted = false;
        }
        assert!(tampered.payload.validate_against(&proof).is_err());
        assert!(
            verify_private_reply(
                TASK_RECIPE_QUOTE_PATH,
                &proof,
                &tampered,
                &f.signer.public_key_hex,
            )
            .is_err()
        );
    }

    // Unsupported recipe IDs outside builtin_or_progression must still fail closed with 403.
    let unknown = sign_read_request(
        TASK_RECIPE_QUOTE_PATH,
        TaskRecipeQuoteRequestV1 {
            schema_revision: 1,
            context_proof: f.get.clone(),
            expected_base_binding: base,
            factory_id: "production-factory".into(),
            recipe_id: "recipe.unknown.unobtanium".into(),
            batches: 1,
        },
        &f.delegate,
    )
    .unwrap();
    let (status, _) = http(
        &f.dir,
        &f.runtime,
        &f.signer,
        Some(&f.store),
        TASK_RECIPE_QUOTE_PATH,
        &unknown,
        "",
    );
    assert_eq!(status, 403);
    assert_eq!(
        results_before,
        f.driver
            .execution_world
            .capability_revocation_state()
            .world_service_results
    );
    drop(f.store);
    std::fs::remove_dir_all(f.dir).unwrap();
}

#[test]
fn task_progression_factory_and_mining_recipe_quotes_succeed_over_private_routes() {
    let f = progression_fixture();
    let base = f
        .driver
        .execution_world
        .current_cognition_base_binding()
        .unwrap();

    for (factory_kind, factory_id, expected_cost) in [
        (FACTORY_KIND_RADIATION_POWER_MK1, "homestead-rad-1", 0u64),
        (FACTORY_KIND_MINER_MK1, "homestead-miner-1", 4u64),
    ] {
        let proof = sign_read_request(
            TASK_FACTORY_QUOTE_PATH,
            TaskFactoryQuoteRequestV1 {
                schema_revision: 1,
                context_proof: f.get.clone(),
                expected_base_binding: base.clone(),
                factory_id: factory_id.into(),
                factory_kind: factory_kind.into(),
                site_id: "homestead-site".into(),
            },
            &f.delegate,
        )
        .unwrap();
        let (status, body) = http(
            &f.dir,
            &f.runtime,
            &f.signer,
            Some(&f.store),
            TASK_FACTORY_QUOTE_PATH,
            &proof,
            "",
        );
        assert_eq!(status, 200, "{factory_kind} quote failed: {body}");
        let response: SignedServiceResponse<TaskFactoryQuoteResponseV1> =
            serde_json::from_value(body).unwrap();
        verify_private_reply(
            TASK_FACTORY_QUOTE_PATH,
            &proof,
            &response,
            &f.signer.public_key_hex,
        )
        .unwrap();
        response.payload.validate_against(&proof).unwrap();
        let TaskFactoryQuoteResponseV1::Quote(quoted) = response.payload else {
            panic!("expected authorized progression factory quote for {factory_kind}");
        };
        assert!(quoted.quote.rejection.is_none());
        assert_eq!(quoted.quote.authorization.cost_units, expected_cost);
    }

    let recipe_proof = sign_read_request(
        TASK_RECIPE_QUOTE_PATH,
        TaskRecipeQuoteRequestV1 {
            schema_revision: 1,
            context_proof: f.get.clone(),
            expected_base_binding: base,
            factory_id: "built-miner-1".into(),
            recipe_id: RECIPE_MINER_EXTRACT_IRON_ORE.into(),
            batches: 1,
        },
        &f.delegate,
    )
    .unwrap();
    let (status, body) = http(
        &f.dir,
        &f.runtime,
        &f.signer,
        Some(&f.store),
        TASK_RECIPE_QUOTE_PATH,
        &recipe_proof,
        "",
    );
    assert_eq!(status, 200, "mining recipe quote failed: {body}");
    // Verify both TaskRecipeQuoteResponseV1 and legacy TaskRecipeQuoteV1 decode and authenticate identically.
    let typed_response: SignedServiceResponse<TaskRecipeQuoteResponseV1> =
        serde_json::from_value(body.clone()).unwrap();
    verify_private_reply(
        TASK_RECIPE_QUOTE_PATH,
        &recipe_proof,
        &typed_response,
        &f.signer.public_key_hex,
    )
    .unwrap();
    typed_response
        .payload
        .validate_against(&recipe_proof)
        .unwrap();
    let legacy_response: SignedServiceResponse<TaskRecipeQuoteV1> =
        serde_json::from_value(body).unwrap();
    verify_private_reply(
        TASK_RECIPE_QUOTE_PATH,
        &recipe_proof,
        &legacy_response,
        &f.signer.public_key_hex,
    )
    .unwrap();
    legacy_response
        .payload
        .validate_against(&recipe_proof)
        .unwrap();
    assert!(legacy_response.payload.quote.rejection.is_none());

    drop(f.store);
    std::fs::remove_dir_all(f.dir).unwrap();
}

#[test]
fn rejected_intent_lookup_returns_bounded_anti_oracle_rejection_code() {
    let mut f = progression_fixture();
    let (status, body) = http(
        &f.dir,
        &f.runtime,
        &f.signer,
        Some(&f.store),
        TASK_CONTEXT_READ_PATH,
        &f.get,
        "",
    );
    assert_eq!(status, 200);
    let captured: CapturedTaskContextV1 = serde_json::from_value(body["payload"].clone()).unwrap();
    let plan = oasis7_runtime::builtin_or_progression_recipe_plan(RECIPE_MINER_EXTRACT_IRON_ORE, 1)
        .unwrap();
    let ungranted_action = Action::ScheduleRecipe {
        requester_agent_id: "agent-a".into(),
        factory_id: "other-owner-private-miner".into(),
        recipe_id: RECIPE_MINER_EXTRACT_IRON_ORE.into(),
        plan,
        logistics_route_ids: vec![],
        logistics_path_ids: vec![],
    };
    let intent = cognition_intent(&captured, ungranted_action).unwrap();
    let submit = request(
        &f.world,
        WorldServicePayloadV1::Cognition(
            sign_read_request("cognition", intent, &f.delegate).unwrap(),
        ),
    );
    commit(&mut f.driver, f.height, submit.clone());

    let lookup = oasis7_world_service::AuthenticatedLookup {
        request: LookupIntentRequest {
            contract_version: 1,
            key: submit.correlation.key.clone(),
        },
        original: submit.signed_payload.clone(),
    };
    let (status, body) = http(
        &f.dir,
        &f.runtime,
        &f.signer,
        Some(&f.store),
        LOOKUP_PATH,
        &lookup,
        "",
    );
    assert_eq!(status, 200);
    let signed: SignedServiceResponse<IntentResponse<serde_json::Value>> =
        serde_json::from_value(body).unwrap();
    let digest = request_digest(LOOKUP_PATH, &lookup).unwrap();
    verify_service_response(LOOKUP_PATH, &digest, &signed, &f.signer.public_key_hex).unwrap();
    signed.payload.validate(&submit.correlation).unwrap();
    assert_eq!(
        signed.payload.outcome,
        IntentOutcome::Rejected {
            reason: WorldServiceErrorKind::Conflict,
            rejection_code: Some("grant_required".into()),
        }
    );

    drop(f.store);
    std::fs::remove_dir_all(f.dir).unwrap();
}
