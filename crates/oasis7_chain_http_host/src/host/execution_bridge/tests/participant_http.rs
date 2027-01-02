//! Real loopback HTTP handlers, NodeRuntime worker and execution bridge; private fixture only.
use super::*;
use oasis7_agent_api::game::*;
use oasis7_runtime::service_admission::participant::*;
use oasis7_world_service::client::{
    RemoteWorldServiceClient, WorldServiceClientConfig, WorldServicePort,
};
use std::{
    net::TcpListener,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
#[path = "participant_binding.rs"]
mod account_binding;
#[path = "participant_http_fixture.rs"]
mod custody_fixture;
#[path = "participant_governance.rs"]
mod governance;
#[cfg(unix)]
#[path = "participant_native_delegation.rs"]
mod native_delegation;
#[cfg(unix)]
#[path = "participant_ordinary_starter.rs"]
mod ordinary_starter;
#[path = "participant_owner_view.rs"]
mod owner_view;
#[path = "participant_resource_view.rs"]
mod resource_view;
#[path = "participant_starter.rs"]
mod starter;
#[path = "participant_transport.rs"]
mod transport;

#[cfg(unix)]
pub(super) fn run_ordinary_starter_prepared_world_service(ready: &Path) {
    ordinary_starter::run_prepared_world_service(ready);
}

fn namespace() -> GameIdentityNamespaceV1 {
    GameIdentityNamespaceV1 {
        service_id: "private-fixture-identity".into(),
        environment_id: "integration".into(),
        instance_epoch: DecimalU64(1),
    }
}
fn pin_resource_identity(driver: &mut NodeRuntimeExecutionDriver) {
    let manifest = driver.execution_world.chain_resource_manifest();
    driver.resource_identity = Some(super::super::super::driver::ExecutionResourceIdentity {
        chain_id: manifest.chain_id.clone(),
        genesis_ref: manifest
            .genesis_ref
            .clone()
            .expect("fixture has trusted genesis"),
    });
}
fn empty_commit(driver: &mut NodeRuntimeExecutionDriver) {
    pin_resource_identity(driver);
    let height = driver.state.last_applied_committed_height + 1;
    driver
        .on_commit(NodeExecutionCommitContext {
            world_id: "w1".into(),
            node_id: "node-a".into(),
            proposer_id: "node-a".into(),
            height,
            slot: height,
            epoch: 0,
            node_block_hash: format!("participant-policy-h{height}"),
            action_root: compute_consensus_action_root(&[]).unwrap(),
            committed_actions: Vec::new(),
            committed_at_unix_ms: height as i64 * 1000,
        })
        .unwrap();
}
fn runtime(root: &Path, mut driver: NodeRuntimeExecutionDriver) -> oasis7_node::NodeRuntime {
    pin_resource_identity(&mut driver);
    let bootstrap = super::super::super::local_bootstrap::derive_service_execution_bootstrap(
        &root.join("world"),
        &root.join("records"),
        &root.join("store"),
        "w1",
    )
    .unwrap();
    let config = oasis7_node::NodeConfig::new("node-a", "w1", NodeRole::Sequencer)
        .unwrap()
        .with_tick_interval(Duration::from_millis(100))
        .unwrap();
    let mut node = oasis7_node::NodeRuntime::new(config)
        .with_execution_hook(driver)
        .with_local_execution_bootstrap(bootstrap);
    node.start().unwrap();
    node
}
fn pin(
    root: &Path,
    identity: &WorldIdentity,
) -> super::super::super::world_service_read::PinnedWorld {
    super::super::super::world_service_read::pin(
        &root.join("records"),
        &root.join("store"),
        identity,
        None,
    )
    .unwrap()
}
fn payload(
    root: &Path,
    identity: &WorldIdentity,
    account: &str,
    op: &str,
    key: &str,
) -> WorldServicePayloadV1 {
    let current = pin(root, identity);
    let binding = current.world.current_cognition_runtime_binding().unwrap();
    let tick = current.world.state().time;
    let policy = current
        .world
        .capability_revocation_state()
        .participants
        .policy
        .as_ref()
        .unwrap();
    let original_namespace = if matches!(op, "register-a" | "register-b") {
        namespace()
    } else {
        policy.identity_namespace.clone()
    };
    let r = GameParticipantRegisterV1 {
        api_rev: 1,
        client_operation_id: op.into(),
        identity_namespace: original_namespace,
        account_id: account.into(),
        world_id: identity.world_id.clone(),
        genesis_digest: identity.genesis_digest.clone(),
        owner_public_key: sign_read_request("fixture", (), key)
            .unwrap()
            .subject_public_key,
        owner_key_version: DecimalU64(1),
    };
    let admission = GameParticipantAdmissionV1 {
        api_rev: 1,
        business_digest: business_digest(&r).unwrap(),
        identity_namespace: policy.identity_namespace.clone(),
        account_id: account.into(),
        world_id: r.world_id.clone(),
        genesis_digest: r.genesis_digest.clone(),
        owner_public_key: r.owner_public_key.clone(),
        branch_id: binding.branch_id,
        reorg_epoch: DecimalU64(binding.reorg_epoch),
        policy_generation: DecimalU64(policy.generation),
        valid_from_tick: DecimalU64(tick),
        valid_until_tick: DecimalU64(tick + 128),
    };
    WorldServicePayloadV1::GameParticipantRegister {
        owner: sign_read_request(GAME_PARTICIPANT_REGISTER_DOMAIN, r, key).unwrap(),
        admission: sign_read_request(
            GAME_PARTICIPANT_ADMISSION_DOMAIN,
            admission,
            &hex::encode([71; 32]),
        )
        .unwrap(),
    }
}
fn client(
    endpoint: &str,
    identity: &WorldIdentity,
    signer: &crate::feedback_submit_api::FeedbackSubmitSigner,
    key: &str,
) -> RemoteWorldServiceClient {
    RemoteWorldServiceClient::new(WorldServiceClientConfig {
        endpoint: endpoint.into(),
        trusted_service_public_key: signer.public_key_hex.clone(),
        expected_world: identity.clone(),
        scope_id: "public".into(),
        read_private_key_hex: key.into(),
        timeout: Duration::from_secs(30),
        formal_read_trust: None,
        max_response_bytes: 2 * 1024 * 1024,
    })
    .unwrap()
}
fn settled(
    client: &RemoteWorldServiceClient,
    root: &Path,
    identity: &WorldIdentity,
    account: &str,
    op: &str,
    key: &str,
) -> GameParticipantReceiptV1 {
    let deadline = Instant::now() + Duration::from_secs(40);
    while Instant::now() < deadline {
        let original = payload(root, identity, account, op, key);
        let correlation = derive_correlation(identity.clone(), &original).unwrap();
        if let Ok(response) = client.lookup(
            LookupIntentRequest {
                contract_version: 1,
                key: correlation.key,
            },
            original,
        ) && let IntentOutcome::Committed { receipt, .. } = response.outcome
        {
            return serde_json::from_value(receipt).unwrap();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("participant canonical HTTP result did not settle");
}
struct Stop<'a> {
    stop: &'a AtomicBool,
    node: Arc<Mutex<oasis7_node::NodeRuntime>>,
}
impl Drop for Stop<'_> {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self
            .node
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .stop();
    }
}

#[test]
fn participant_real_http_execution_two_accounts_lost_response_closed_policy_restart() {
    let (dir, mut driver, identity, _, _) = canonical_agent_chat::driver_fixture_without_provider();
    let original_agent = driver.execution_world.state().agents["agent-a"].clone();
    owner_view::enlarge_public_fixture(&mut driver.execution_world);
    starter::fund_fixture_reserve(&mut driver.execution_world);
    governance::install(&mut driver.execution_world, &identity, 1, true);
    empty_commit(&mut driver);
    let root = dir.canonicalize().unwrap();
    let committed_baseline = pin(&root, &identity);
    let checkpoint = committed_baseline.world.snapshot();
    let original_created_at = committed_baseline
        .world
        .chain_resource_manifest()
        .created_at_height;
    let node = Arc::new(Mutex::new(runtime(&root, driver)));
    let service_key = hex::encode([9; 32]);
    let signer = crate::feedback_submit_api::FeedbackSubmitSigner {
        public_key_hex: sign_read_request("fixture", (), &service_key)
            .unwrap()
            .subject_public_key,
        private_key_hex: service_key,
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let stop = AtomicBool::new(false);
    let dropped = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let _stop = Stop {
            stop: &stop,
            node: node.clone(),
        };
        let server =
            scope.spawn(|| transport::serve(listener, &node, &root, &signer, &stop, &dropped));
        let key_a = hex::encode([72; 32]);
        let key_b = hex::encode([73; 32]);
        let a = client(&endpoint, &identity, &signer, &key_a);
        let b = client(&endpoint, &identity, &signer, &key_b);
        account_binding::before_registration(&endpoint, &root, &identity, &signer);
        let first = request(
            &identity,
            payload(&root, &identity, "account-a", "register-a", &key_a),
        );
        assert!(
            matches!(a.submit(first.clone()).unwrap(),SubmitObservation::OutcomeUnknown(ref correlation) if correlation==&first.correlation),
            "first admitted response is deliberately lost"
        );
        let receipt_a = settled(&a, &root, &identity, "account-a", "register-a", &key_a);
        owner_view::exercise(&endpoint, &root, &identity, &signer, &receipt_a, &key_a);
        let resource_signer =
            resource_view::prepare(&endpoint, &root, &identity, &signer, &receipt_a, &key_a);
        assert!(dropped.load(Ordering::SeqCst));
        let again = a
            .submit(request(
                &identity,
                payload(&root, &identity, "account-a", "register-a", &key_a),
            ))
            .unwrap();
        assert!(
            matches!(again,SubmitObservation::Response(response) if matches!(response.outcome,IntentOutcome::Committed {..}))
        );
        b.submit(request(
            &identity,
            payload(&root, &identity, "account-b", "register-b", &key_b),
        ))
        .unwrap();
        let receipt_b = settled(&b, &root, &identity, "account-b", "register-b", &key_b);
        assert_ne!(receipt_a.agent_id, receipt_b.agent_id);
        let starter_original =
            starter::exercise(&a, &b, &root, &identity, &receipt_a, &key_a, &key_b);
        let unknown_original = payload(&root, &identity, "account-a", "never-submitted", &key_a);
        let unknown_key = derive_correlation(identity.clone(), &unknown_original)
            .unwrap()
            .key;
        let unknown = a
            .lookup(
                LookupIntentRequest {
                    contract_version: 1,
                    key: unknown_key,
                },
                unknown_original,
            )
            .unwrap();
        assert!(
            matches!(unknown.outcome, IntentOutcome::Unknown),
            "an existing account binding is not an original operation result"
        );
        assert!(
            b.submit(request(
                &identity,
                payload(&root, &identity, "account-a", "wrong-owner", &key_b)
            ))
            .is_err()
        );
        let before_close = pin(&root, &identity);
        assert_eq!(before_close.world.state().agents.len(), 3);
        for (receipt, key) in [(&receipt_a, &key_a), (&receipt_b, &key_b)] {
            assert!(
                before_close
                    .world
                    .state()
                    .agents
                    .contains_key(&receipt.agent_id)
            );
            assert_eq!(
                agent_authority::owner_public_key(&before_close.world, &receipt.agent_id).unwrap(),
                sign_read_request("fixture", (), key)
                    .unwrap()
                    .subject_public_key
            );
            assert_eq!(
                before_close
                    .world
                    .state()
                    .starter_oc_claims
                    .contains_key(&receipt.agent_id),
                receipt.agent_id == receipt_a.agent_id,
                "only the explicitly claimed account has a starter receipt"
            );
        }
        assert_eq!(
            before_close.world.state().agents["agent-a"].state.agent_id,
            original_agent.state.agent_id
        );
        assert_eq!(
            before_close
                .world
                .chain_resource_manifest()
                .created_at_height,
            original_created_at
        );
        node.lock().unwrap().stop().unwrap();
        // The resource read requires one unchanged commit through delivery.
        // Join the worker at this existing restart boundary; HTTP stays live.
        resource_view::exercise(
            &endpoint,
            &root,
            &identity,
            &signer,
            &receipt_a,
            &key_a,
            resource_signer,
        );
        let mut driver = NodeRuntimeExecutionDriver::new(
            root.join("state.json"),
            root.join("world"),
            root.join("records"),
            root.join("store"),
        )
        .unwrap();
        governance::install(&mut driver.execution_world, &identity, 2, false);
        empty_commit(&mut driver);
        let journal = driver.execution_world.journal().clone();
        let replayed = RuntimeWorld::from_snapshot(checkpoint, journal).unwrap();
        assert_eq!(
            replayed.capability_revocation_state().participants,
            driver
                .execution_world
                .capability_revocation_state()
                .participants
        );
        assert_eq!(
            replayed.state().starter_oc_claims,
            driver.execution_world.state().starter_oc_claims
        );
        assert_eq!(
            replayed.main_token_supply(),
            driver.execution_world.main_token_supply()
        );
        *node.lock().unwrap() = runtime(&root, driver);
        assert_eq!(
            starter::recovered(&a, &starter_original)["claim"]["agent_id"],
            receipt_a.agent_id
        );
        assert_eq!(
            settled(&a, &root, &identity, "account-a", "register-a", &key_a),
            receipt_a
        );
        // Looking up the exact original generation-1 registration payload after
        // policy rotation to generation 2 must still return the committed receipt.
        let historical_settled = a
            .lookup(
                LookupIntentRequest {
                    contract_version: 1,
                    key: first.correlation.key.clone(),
                },
                first.signed_payload.clone(),
            )
            .unwrap();
        assert!(
            matches!(historical_settled.outcome, IntentOutcome::Committed { ref receipt, .. } if serde_json::from_value::<GameParticipantReceiptV1>(receipt.clone()).unwrap() == receipt_a)
        );
        // A cached stale (expired tick + generation 1) registration original from a
        // mismatched owner key must return HTTP 403 participant_owner_mismatch on /lookup.
        {
            let wrong_pub = sign_read_request("fixture", (), &key_b)
                .unwrap()
                .subject_public_key;
            let stale_r = GameParticipantRegisterV1 {
                api_rev: 1,
                client_operation_id: "stale-other-device".into(),
                identity_namespace: namespace(),
                account_id: "account-a".into(),
                world_id: identity.world_id.clone(),
                genesis_digest: identity.genesis_digest.clone(),
                owner_public_key: wrong_pub.clone(),
                owner_key_version: DecimalU64(1),
            };
            let stale_adm = GameParticipantAdmissionV1 {
                api_rev: 1,
                business_digest: business_digest(&stale_r).unwrap(),
                identity_namespace: namespace(),
                account_id: "account-a".into(),
                world_id: stale_r.world_id.clone(),
                genesis_digest: stale_r.genesis_digest.clone(),
                owner_public_key: wrong_pub,
                branch_id: "main".into(),
                reorg_epoch: DecimalU64(0),
                policy_generation: DecimalU64(1),
                valid_from_tick: DecimalU64(0),
                valid_until_tick: DecimalU64(0),
            };
            let stale_payload = WorldServicePayloadV1::GameParticipantRegister {
                owner: sign_read_request(GAME_PARTICIPANT_REGISTER_DOMAIN, stale_r, &key_b)
                    .unwrap(),
                admission: sign_read_request(
                    GAME_PARTICIPANT_ADMISSION_DOMAIN,
                    stale_adm,
                    &hex::encode([71; 32]),
                )
                .unwrap(),
            };
            let stale_corr = derive_correlation(identity.clone(), &stale_payload).unwrap();
            let stale_lookup = serde_json::json!({
                "request": { "contract_version": 1, "key": stale_corr.key },
                "original": stale_payload,
            });
            let resp = reqwest::blocking::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(10))
                .build()
                .unwrap()
                .post(format!(
                    "{endpoint}{}",
                    oasis7_client_api::world_service::LOOKUP_PATH
                ))
                .json(&stale_lookup)
                .send()
                .unwrap();
            assert_eq!(resp.status().as_u16(), 403);
            let body: serde_json::Value = resp.json().unwrap();
            assert_eq!(body["error"], "participant_owner_mismatch");
        }
        let closed_unknown = payload(&root, &identity, "account-c", "register-c", &key_a);
        let closed_key = derive_correlation(identity.clone(), &closed_unknown)
            .unwrap()
            .key;
        assert!(matches!(
            a.lookup(
                LookupIntentRequest {
                    contract_version: 1,
                    key: closed_key
                },
                closed_unknown
            )
            .unwrap()
            .outcome,
            IntentOutcome::Unknown
        ));
        assert!(
            a.submit(request(
                &identity,
                payload(&root, &identity, "account-c", "register-c", &key_a)
            ))
            .is_err()
        );
        a.submit(request(
            &identity,
            payload(
                &root,
                &identity,
                "account-a",
                "recover-new-operation",
                &key_a,
            ),
        ))
        .unwrap();
        assert_eq!(
            settled(
                &a,
                &root,
                &identity,
                "account-a",
                "recover-new-operation",
                &key_a
            ),
            receipt_a
        );
        assert_eq!(pin(&root, &identity).world.state().agents.len(), 3);
        // Stabilize the tick window after restart. The HTTP reader serves
        // from the committed checkpoint independently of the runtime worker.
        node.lock().unwrap().stop().unwrap();
        account_binding::exercise(&endpoint, &root, &identity, &signer, &receipt_a);
        stop.store(true, Ordering::SeqCst);
        server.join().unwrap();
    });
    fs::remove_dir_all(root).unwrap();
}

// Closed process-fixture bridge; no production handler or authority bypass.
pub(super) fn install_live_context_fixture_identity(
    driver: &mut NodeRuntimeExecutionDriver,
    world: &WorldIdentity,
) {
    // The ordinary fixture commit must retain the already authenticated genesis.
    // Without this existing participant setup step, driver_hook serializes None.
    let manifest = driver.execution_world.chain_resource_manifest();
    assert!(
        manifest.world_id == world.world_id
            && manifest.genesis_ref.as_deref() == Some(world.genesis_digest.as_str()),
        "fixture resource identity must match the original World identity"
    );
    pin_resource_identity(driver);
    governance::install_for_identity(
        &mut driver.execution_world,
        world,
        1,
        true,
        GameIdentityNamespaceV1 {
            service_id: "model-contract".into(),
            environment_id: "test".into(),
            instance_epoch: DecimalU64(4),
        },
        95,
    );
    oasis7_runtime::service_admission::participant::validate_registry(&driver.execution_world)
        .expect("fixture participant policy must validate before the first task commit");
}
pub(super) fn serve_live_context_fixture(
    listener: TcpListener,
    node: &Arc<Mutex<oasis7_node::NodeRuntime>>,
    root: &Path,
    signer: &crate::feedback_submit_api::FeedbackSubmitSigner,
    private: &oasis7_world_service::private_goal_store::PrivateGoalStore,
    stop: &AtomicBool,
    counts: Arc<[std::sync::atomic::AtomicUsize; 2]>,
) {
    transport::observe_live_context_ports(counts);
    transport::serve_with_private(
        listener,
        node,
        root,
        signer,
        stop,
        &AtomicBool::new(true),
        Some(private),
    );
}

// The positive custody schedule must be based on actual installation, not the
// Worker's fixed 250 ms lookup delay. Other HTTP fixtures remain asynchronous.
#[test]
fn custody_happy_submit_barrier_preserves_unknown_and_settles_exact_originals() {
    let (dir, mut driver, identity, _, _) = canonical_agent_chat::driver_fixture_without_provider();
    governance::install(&mut driver.execution_world, &identity, 1, true);
    empty_commit(&mut driver);
    let root = dir.canonicalize().unwrap();
    let node = Arc::new(Mutex::new(runtime(&root, driver)));
    let signer = crate::feedback_submit_api::FeedbackSubmitSigner {
        public_key_hex: sign_read_request("fixture", (), &hex::encode([9; 32]))
            .unwrap()
            .subject_public_key,
        private_key_hex: hex::encode([9; 32]),
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let stop = AtomicBool::new(false);
    let dropped = AtomicBool::new(true);
    std::thread::scope(|scope| {
        let _stop = Stop {
            stop: &stop,
            node: node.clone(),
        };
        scope.spawn(|| {
            transport::serve_with_private_settlement(
                listener, &node, &root, &signer, &stop, &dropped, None, true, None,
            )
        });
        for (account, operation, key_byte) in [
            ("account-a", "register-a", 72),
            ("account-b", "register-b", 73),
        ] {
            let key = hex::encode([key_byte; 32]);
            let api = client(&endpoint, &identity, &signer, &key);
            let original = request(
                &identity,
                payload(&root, &identity, account, operation, &key),
            );
            let lookup = LookupIntentRequest {
                contract_version: 1,
                key: original.correlation.key.clone(),
            };
            let before = api
                .lookup(lookup.clone(), original.signed_payload.clone())
                .unwrap();
            assert!(
                matches!(before.outcome, IntentOutcome::Unknown),
                "barrier cannot manufacture an unsubmitted result"
            );
            let response = api.submit(original.clone()).unwrap();
            assert!(
                matches!(response, SubmitObservation::Response(ref reply) if matches!(reply.outcome, IntentOutcome::Received { .. })),
                "fixture must preserve the real submit response"
            );
            // One lookup, without sleeping, retrying or replacing its original.
            let after = api.lookup(lookup, original.signed_payload.clone()).unwrap();
            assert_eq!(after.correlation, original.correlation);
            assert!(matches!(after.outcome, IntentOutcome::Committed { .. }));
            let current = pin(&root, &identity);
            let digest = correlation::key_digest(&original.correlation.key).unwrap();
            let result: CanonicalIntentResultV1 = serde_json::from_value(
                current
                    .world
                    .capability_revocation_state()
                    .world_service_results[&digest]
                    .clone(),
            )
            .unwrap();
            assert_eq!(result.request, original);
            assert!(result.rejected.is_none());
        }
    });
    baseline_barrier_disables_before_pending_original();
}

fn baseline_barrier_disables_before_pending_original() {
    let (dir, mut driver, identity, _, _) = canonical_agent_chat::driver_fixture_without_provider();
    governance::install(&mut driver.execution_world, &identity, 1, true);
    empty_commit(&mut driver);
    let root = dir.canonicalize().unwrap();
    let node = Arc::new(Mutex::new(runtime(&root, driver)));
    let signer = crate::feedback_submit_api::FeedbackSubmitSigner {
        public_key_hex: sign_read_request("fixture", (), &hex::encode([9; 32]))
            .unwrap()
            .subject_public_key,
        private_key_hex: hex::encode([9; 32]),
    };
    let marker = root.join("baseline-only-settlement");
    {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&marker)
            .unwrap();
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let stop = AtomicBool::new(false);
    let dropped = AtomicBool::new(true);
    std::thread::scope(|scope| {
        let _stop = Stop {
            stop: &stop,
            node: node.clone(),
        };
        scope.spawn(|| {
            transport::serve_with_private_settlement(
                listener,
                &node,
                &root,
                &signer,
                &stop,
                &dropped,
                None,
                false,
                Some(&marker),
            )
        });
        let key = hex::encode([74; 32]);
        let api = client(&endpoint, &identity, &signer, &key);
        let baseline = request(
            &identity,
            payload(
                &root,
                &identity,
                "baseline-account",
                "baseline-register",
                &key,
            ),
        );
        assert!(
            matches!(api.submit(baseline.clone()).unwrap(), SubmitObservation::Response(ref reply) if matches!(reply.outcome, IntentOutcome::Received { .. }))
        );
        let lookup = |original: &SubmitIntentRequest<WorldServicePayloadV1>| LookupIntentRequest {
            contract_version: 1,
            key: original.correlation.key.clone(),
        };
        let committed = api
            .lookup(lookup(&baseline), baseline.signed_payload.clone())
            .unwrap();
        assert!(matches!(committed.outcome, IntentOutcome::Committed { .. }));
        // Freeze real consensus before the target original is admitted. A
        // baseline barrier accidentally left enabled must not turn it green.
        fs::remove_file(&marker).unwrap();
        node.lock().unwrap().stop().unwrap();
        let bootstrap = super::super::super::local_bootstrap::derive_service_execution_bootstrap(
            &root.join("world"),
            &root.join("records"),
            &root.join("store"),
            "w1",
        )
        .unwrap();
        {
            let mut stopped = node.lock().unwrap();
            let previous = std::mem::replace(
                &mut *stopped,
                oasis7_node::NodeRuntime::new(
                    oasis7_node::NodeConfig::new("node-a", "w1", NodeRole::Sequencer).unwrap(),
                ),
            );
            *stopped = previous.with_local_execution_bootstrap(bootstrap);
        }
        let key = hex::encode([75; 32]);
        let api = client(&endpoint, &identity, &signer, &key);
        let original = request(
            &identity,
            payload(
                &root,
                &identity,
                "pending-account",
                "pending-register",
                &key,
            ),
        );
        let response = api.submit(original.clone()).unwrap();
        assert!(
            matches!(response, SubmitObservation::Response(ref reply) if matches!(reply.outcome, IntentOutcome::Received { .. }))
        );
        let pending = api
            .lookup(lookup(&original), original.signed_payload.clone())
            .unwrap();
        assert_eq!(pending.correlation, original.correlation);
        assert!(
            matches!(pending.outcome, IntentOutcome::Unknown),
            "disabled baseline scheduling must preserve the actual uncommitted original"
        );
        // A late real commit is allowed without another Submit or new key.
        node.lock().unwrap().start().unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let digest = correlation::key_digest(&original.correlation.key).unwrap();
        loop {
            let current = pin(&root, &identity);
            if let Some(value) = current
                .world
                .capability_revocation_state()
                .world_service_results
                .get(&digest)
            {
                let result: CanonicalIntentResultV1 =
                    serde_json::from_value(value.clone()).unwrap();
                assert_eq!(result.request, original);
                assert!(result.rejected.is_none());
                break;
            }
            assert!(
                Instant::now() < deadline,
                "same pending original must eventually commit"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    });
}
