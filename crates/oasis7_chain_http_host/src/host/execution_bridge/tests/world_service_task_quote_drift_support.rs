//! Shared fixture and drift helpers for read-only task quote drift tests.
use super::*;
pub(super) struct Fixture {
    pub(super) dir: PathBuf,
    pub(super) driver: NodeRuntimeExecutionDriver,
    pub(super) world: WorldIdentity,
    pub(super) owner: String,
    pub(super) delegate: String,
    pub(super) store: PrivateGoalStore,
    pub(super) signer: crate::feedback_submit_api::FeedbackSubmitSigner,
    pub(super) runtime: Arc<Mutex<oasis7_node::NodeRuntime>>,
    pub(super) get: SignedReadRequest<TaskContextGetV1>,
    pub(super) create: SubmitIntentRequest<WorldServicePayloadV1>,
    pub(super) height: u64,
}
pub(super) fn advance_one(driver: &mut NodeRuntimeExecutionDriver, height: &mut u64) {
    // Administrative intent receipts (including duplicate creates) do not
    // advance simulation time. Use the canonical empty-block path.
    let block_height = *height;
    let before = driver.execution_world.state().time;
    driver
        .on_commit(NodeExecutionCommitContext {
            world_id: "w1".into(),
            node_id: "node-a".into(),
            proposer_id: "node-a".into(),
            height: block_height,
            slot: block_height,
            epoch: 0,
            node_block_hash: format!("node-h{block_height}"),
            action_root: compute_consensus_action_root(&[]).unwrap(),
            committed_actions: vec![],
            committed_at_unix_ms: block_height as i64 * 1000,
        })
        .unwrap();
    *height += 1;
    assert!(
        driver.execution_world.state().time > before,
        "empty canonical simulation block must advance the real clock"
    );
}
pub(super) fn expire_context_until(
    driver: &mut NodeRuntimeExecutionDriver,
    height: &mut u64,
    valid_until_tick: u64,
) {
    for _ in 0..=TASK_CONTEXT_LEASE_TICKS {
        if driver.execution_world.state().time > valid_until_tick {
            break;
        }
        advance_one(driver, height);
    }
    assert!(
        driver.execution_world.state().time > valid_until_tick,
        "captured context did not expire within its actual bounded lease"
    );
}
pub(super) fn fixture(recipe: bool) -> Fixture {
    let (dir, mut driver, world, owner, owner_public) = production_playtest::fixture_kind(!recipe);
    let create = game_task_tests::create(&world, &owner, "context-task");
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
            client_operation_id: "context-goal".into(),
            client_nonce: "ab".repeat(32),
            goal_digest: game_goal_version_digest(&c.task_id, DecimalU64(1), &content).unwrap(),
            content,
        },
        &owner,
    )
    .unwrap();
    let receipt = store.prepare(&goal).unwrap();
    let publish = publication(&goal, &receipt, "context-publish".into()).unwrap();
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
                        client_operation_id: "bind-context".into(),
                        fence: GameTaskFenceV1::from_control(&c),
                        operation: GameExecutorOperationV1::Bind {
                            executor_id: "context-executor".into(),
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
            client_operation_id: "quote-classification".into(),
            client_nonce: "cd".repeat(32),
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
    assert_eq!(status, 200, "[response payload omitted]");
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
    let (status, _body) = http(
        &dir,
        &runtime,
        &signer,
        Some(&store),
        TASK_CONTEXT_READ_PATH,
        &get,
        "",
    );
    assert_eq!(status, 200, "[response payload omitted]");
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
impl Fixture {
    pub(super) fn quote(&self, recipe: bool, stale: bool) -> (&'static str, serde_json::Value) {
        let mut base = self
            .driver
            .execution_world
            .current_cognition_base_binding()
            .unwrap();
        if stale {
            base.base_tick = base.base_tick.saturating_add(1);
        }
        if recipe {
            (
                TASK_RECIPE_QUOTE_PATH,
                serde_json::to_value(
                    sign_read_request(
                        TASK_RECIPE_QUOTE_PATH,
                        TaskRecipeQuoteRequestV1 {
                            schema_revision: 1,
                            context_proof: self.get.clone(),
                            expected_base_binding: base,
                            factory_id: "production-factory".into(),
                            recipe_id: oasis7_runtime::STARTER_SMELTER_RECIPE_ID.into(),
                            batches: 1,
                        },
                        &self.delegate,
                    )
                    .unwrap(),
                )
                .unwrap(),
            )
        } else {
            (
                TASK_FACTORY_QUOTE_PATH,
                serde_json::to_value(
                    sign_read_request(
                        TASK_FACTORY_QUOTE_PATH,
                        TaskFactoryQuoteRequestV1 {
                            schema_revision: 1,
                            context_proof: self.get.clone(),
                            expected_base_binding: base,
                            factory_id: oasis7_runtime::STARTER_SMELTER_FACTORY_ID.into(),
                            factory_kind: "factory.smelter.mk1".into(),
                            site_id: "starter-site".into(),
                        },
                        &self.delegate,
                    )
                    .unwrap(),
                )
                .unwrap(),
            )
        }
    }
    pub(super) fn advance(&mut self) {
        advance_one(&mut self.driver, &mut self.height);
    }
}

pub(super) fn assert_task_quote_drift_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
