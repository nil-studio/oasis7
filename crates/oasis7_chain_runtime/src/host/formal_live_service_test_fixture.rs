#![cfg_attr(not(feature = "test_tier_full"), allow(dead_code, unused_imports))]
use super::*;

pub(super) struct CurrentOnlyResolver {
    pub(super) world: Mutex<World>,
    pub(super) anchor: VerifiedFormalReadAnchorV1,
    fixed: Mutex<Option<CommitRef>>,
    pub(super) business_reads: std::sync::atomic::AtomicUsize,
}
impl CurrentOnlyResolver {
    pub(super) fn new(world: World, anchor: VerifiedFormalReadAnchorV1) -> Self {
        Self {
            world: Mutex::new(world),
            anchor,
            fixed: Mutex::new(None),
            business_reads: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    pub(super) fn pin_fixed(&self, commit: CommitRef) {
        *self.fixed.lock().unwrap() = Some(commit);
    }
}
impl FormalLiveHistoryResolver for CurrentOnlyResolver {
    fn business_result_for_publication(
        &self,
        cut: FormalReadPublication,
        _correlation: &oasis7_client_api::world_service::RequestCorrelation,
        _scope: &str,
        _reader: &str,
    ) -> Result<
        Option<(
            oasis7_client_api::world_service::FormalBusinessResultProofV1,
            Option<String>,
        )>,
        FormalReadError,
    > {
        assert!(same_anchor(cut.anchor(), &self.anchor)?);
        assert_eq!(
            cut.world().snapshot(),
            self.world.lock().unwrap().snapshot()
        );
        self.business_reads.fetch_add(1, Ordering::SeqCst);
        // This fixture has no business result. It proves exact-cut selection
        // without fabricating a qualified outcome or an absence proof.
        Err(FormalReadError::HistoryUnavailable(
            "test exact fixed publication selected; business proof unavailable".into(),
        ))
    }
    fn origin_publication(
        &self,
        request: &FormalReadAnchorRefV1,
    ) -> Result<FormalReadPublication, FormalReadError> {
        validate_anchor_ref(request, &self.anchor)?;
        FormalReadPublication::new(self.anchor.clone(), self.world.lock().unwrap().clone())
    }

    fn fixed_publication(
        &self,
        commit: &CommitRef,
    ) -> Result<FormalReadPublication, FormalReadError> {
        if self.fixed.lock().unwrap().as_ref() != Some(commit) {
            return Err(FormalReadError::HistoryUnavailable(
                "HistoryUnavailable: fixed commit is not in the exact test history".into(),
            ));
        }
        FormalReadPublication::new(self.anchor.clone(), self.world.lock().unwrap().clone())
    }

    fn forward_publication(
        &self,
        origin: &VerifiedFormalReadAnchorV1,
        live: &VerifiedFormalReadAnchorV1,
        max_steps: usize,
    ) -> Result<FormalReadPublication, FormalReadError> {
        if max_steps > MAX_FORMAL_HISTORY_STEPS {
            return Err(FormalReadError::HistoryUnavailable(
                "HistoryUnavailable: test resolver page exceeds the bound".into(),
            ));
        }
        if !same_anchor(origin, &self.anchor)? || !same_anchor(live, &self.anchor)? {
            return Err(FormalReadError::HistoryUnavailable(
                "HistoryUnavailable: current-only test has no forward history".into(),
            ));
        }
        FormalReadPublication::new(self.anchor.clone(), self.world.lock().unwrap().clone())
    }

    fn history_page(
        &self,
        origin: &VerifiedFormalReadAnchorV1,
        target: &VerifiedFormalReadAnchorV1,
        max_steps: usize,
    ) -> Result<FormalReadHistoryV1, FormalReadError> {
        assert!(max_steps <= MAX_FORMAL_HISTORY_STEPS);
        if !same_anchor(origin, target)? {
            return Err(FormalReadError::HistoryUnavailable(
                "HistoryUnavailable: current-only test has no intervening proof".into(),
            ));
        }
        Ok(FormalReadHistoryV1 {
            schema_version: 1,
            steps: vec![],
        })
    }
}

pub(super) fn fixture_trust() -> (
    World,
    oasis7_world_service::client::FormalReadTrustConfigV1,
    VerifiedFormalReadAnchorV1,
) {
    let (world, initial_trust, anchor, _) = fixtures::actual_world_initial_fixture();
    let checkpoint = anchor.checkpoint();
    let trust = oasis7_world_service::client::FormalReadTrustConfigV1 {
        initial_trust,
        checkpoint_digest: checkpoint.digest().unwrap(),
        checkpoint,
    };
    (world, trust, anchor)
}

pub(super) fn identity(anchor: &VerifiedFormalReadAnchorV1) -> WorldIdentity {
    WorldIdentity {
        world_id: anchor.head().record().world.world_id.clone(),
        genesis_digest: anchor.head().record().world.genesis_digest.clone(),
    }
}

pub(super) fn live_node(world_id: &str) -> Arc<Mutex<NodeRuntime>> {
    let mut config = NodeConfig::new("formal-live-test-node", world_id, NodeRole::Sequencer)
        .unwrap()
        .with_tick_interval(Duration::from_secs(3600))
        .unwrap()
        .with_auto_attest_all_validators(false)
        .with_require_execution_on_commit(true)
        .with_require_peer_execution_hashes(false);
    config.gossip = None;
    config.replication = None;
    config.feedback_p2p = None;
    let mut runtime = NodeRuntime::new(config);
    runtime.start().unwrap();
    Arc::new(Mutex::new(runtime))
}

pub(super) fn live_service(
    world: World,
    anchor: VerifiedFormalReadAnchorV1,
    trust: oasis7_world_service::client::FormalReadTrustConfigV1,
    history: Arc<dyn FormalLiveHistoryResolver>,
    node: Arc<Mutex<NodeRuntime>>,
    published: Arc<PublishedReadState>,
) -> (FormalLiveService, FormalLiveState, SigningKey) {
    let node_signer = fixtures::key(91);
    let state = FormalLiveState::default();
    let admission_gate = Arc::new(Mutex::new(()));
    state.node_running.store(true, Ordering::Release);
    state.ready.store(true, Ordering::Release);
    let world_id = identity(&anchor);
    let service = FormalLiveService::new(
        "formal-live-test-node".into(),
        world_id,
        node_signer.clone(),
        node,
        published,
        trust,
        history,
        state.clone(),
        admission_gate,
    );
    let _ = world;
    (service, state, node_signer)
}

pub(super) fn published(
    world: World,
    anchor: VerifiedFormalReadAnchorV1,
) -> Arc<PublishedReadState> {
    let state = Arc::new(PublishedReadState::default());
    state.publish(world, anchor).unwrap();
    state
}

pub(super) fn read_request(
    anchor: &VerifiedFormalReadAnchorV1,
    reader_private: &str,
    fixed: Option<CommitRef>,
) -> SignedReadRequest<ReadWorldViewRequest> {
    sign_read_request(
        VIEW_PATH,
        ReadWorldViewRequest {
            observation_nonce: Some("07".repeat(32)),
            formal_anchor: Some(anchor_ref(anchor).unwrap()),
            contract_version: WORLD_SERVICE_CONTRACT_VERSION,
            world: identity(anchor),
            scope_id: "public".into(),
            min_commit: None,
            fixed_commit: fixed,
            deadline_unix_ms: None,
        },
        reader_private,
    )
    .unwrap()
}

pub(super) fn stop_test_node(node: &Arc<Mutex<NodeRuntime>>) {
    let _ = node.lock().unwrap().stop();
}

pub(super) fn world_with_owner() -> (World, SigningKey) {
    let owner = fixtures::key(71);
    let owner_public = hex::encode(owner.verifying_key().to_bytes());
    let mut world = oasis7_runtime_world_host::world::new_with_state(WorldState::default())
        .try_with_cognition_scheduler(
            SchedulerPolicyV1 {
                schema_version: SchedulerPolicyV1::SCHEMA_VERSION.into(),
                max_total_wakes_per_tick: 1,
                max_wakes_per_agent_per_tick: 1,
                aging_after_ticks: 1,
                max_starvation_ticks: 1,
                initial_priority: 0,
                comparator: SchedulerPolicyV1::COMPARATOR.into(),
                service_order: SchedulerPolicyV1::SERVICE_ORDER.into(),
            },
            1,
        )
        .unwrap();
    world.submit_action(Action::RegisterAgent {
        agent_id: "agent".into(),
        pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
    });
    world.step().unwrap();
    world.submit_action(Action::ClaimStarterOc {
        agent_id: "agent".into(),
        player_id: "owner".into(),
        public_key: Some(owner_public),
    });
    world.step().unwrap();
    world
        .install_capability_agent_identity("agent", "owner", 1)
        .unwrap();
    world
        .bind_cognition_runtime("formal-fixture-world", "main", 0, None, "pending", 0)
        .unwrap();
    (world, owner)
}

pub(super) fn valid_submit(owner: &SigningKey) -> SubmitIntentRequest<WorldServicePayloadV1> {
    let request = GameTaskCreateV1 {
        api_rev: 1,
        client_operation_id: "live-submit-1".into(),
        world_id: "formal-fixture-world".into(),
        genesis_digest: fixtures::h(8),
        branch_id: "main".into(),
        reorg_epoch: DecimalU64(0),
        agent_id: "agent".into(),
        owner_binding: "owner".into(),
        owner_generation: DecimalU64(1),
    };
    let payload = WorldServicePayloadV1::GameTaskCreate(
        sign_read_request(
            GAME_TASK_CREATE_DOMAIN,
            request,
            &hex::encode(owner.to_bytes()),
        )
        .unwrap(),
    );
    SubmitIntentRequest {
        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
        correlation: oasis7_world_service::correlation::derive_correlation(
            WorldIdentity {
                world_id: "formal-fixture-world".into(),
                genesis_digest: fixtures::h(8),
            },
            &payload,
        )
        .unwrap(),
        deadline_unix_ms: None,
        signed_payload: payload,
    }
}

#[cfg(unix)]
#[track_caller]
pub(super) fn assert_err_any<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    expected: &[&str],
) {
    let Some(err) = result.err() else {
        panic!("expected error");
    };
    let rendered = format!("{err:?}");
    assert!(
        expected.iter().any(|needle| rendered.contains(needle)),
        "expected error containing one of {expected:?}, got {rendered}"
    );
}

#[track_caller]
pub(super) fn assert_err_contains<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    expected: &str,
) {
    let Some(err) = result.err() else {
        panic!("expected error");
    };
    let rendered = format!("{err:?}");
    assert!(
        rendered.contains(expected),
        "expected error containing {expected:?}, got {rendered}"
    );
}

#[track_caller]
pub(super) fn assert_panic_contains<T>(result: std::thread::Result<T>, expected: &str) {
    let payload = match result {
        Ok(_) => panic!("expected panic containing {expected:?}"),
        Err(payload) => payload,
    };
    let message = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("<non-string panic>");
    assert!(
        message.contains(expected),
        "expected panic containing {expected:?}, got {message:?}"
    );
}
