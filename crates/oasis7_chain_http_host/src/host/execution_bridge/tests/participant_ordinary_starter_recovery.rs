//! Bounded fresh decisions follow verified terminal stale originals only.
use super::*;
use std::path::PathBuf;

pub(super) fn retain_stale(
    execution: &Execution<'_>,
    context: &TaskContextIdentityV1,
    original: &SubmitIntentRequest<WorldServicePayloadV1>,
) {
    let current = pin(execution.root, execution.identity);
    let key = correlation::key_digest(&original.correlation.key).unwrap();
    let canonical: CanonicalIntentResultV1 = serde_json::from_value(
        current
            .world
            .capability_revocation_state()
            .world_service_results[&key]
            .clone(),
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(&canonical.request).unwrap(),
        serde_json::to_value(original).unwrap(),
    );
    let stale = format!(
        "{:?}",
        oasis7_runtime::WorldError::DistributedValidationFailed {
            reason: "stale_base".into(),
        }
    );
    assert_eq!(canonical.rejected.as_deref(), Some(stale.as_str()));
    assert!(canonical.receipt.is_null());
    assert!(
        current.world.state().time <= context.valid_until_tick.0,
        "terminal recovery must not infer closure from an expired lease",
    );
    let repeated = execution
        .client
        .lookup(
            LookupIntentRequest {
                contract_version: 1,
                key: original.correlation.key.clone(),
            },
            original.signed_payload.clone(),
        )
        .unwrap();
    assert!(matches!(repeated.outcome, IntentOutcome::Rejected { .. }));
    let WorldServicePayloadV1::Cognition(signed) = &original.signed_payload else {
        panic!("only a terminal cognition original permits fresh preparation");
    };
    let view = execution
        .client
        .read_view(ReadWorldViewRequest {
            contract_version: 1,
            world: execution.identity.clone(),
            scope_id: format!("agent:{}", context.fence.agent_id),
            observation_nonce: None,
            formal_anchor: None,
            min_commit: None,
            fixed_commit: None,
            deadline_unix_ms: None,
        })
        .expect("verified scoped terminal feedback");
    assert_eq!(
        GameTaskFenceV1::from_control(view.projection().game_task_control.as_ref().unwrap()),
        context.fence,
        "the current task must retain the original owner, goal and executor fence",
    );
    assert!(view.projection().state.time <= context.valid_until_tick.0);
    let r = &signed.request.request;
    let matching = view
        .projection()
        .feedback_history
        .as_ref()
        .unwrap()
        .records
        .iter()
        .filter(|record| {
            let f = &record.feedback;
            f.agent_subject == r.agent_id
                && f.agent_session_id == r.agent_session_id
                && f.agent_turn_id == r.agent_turn_id
                && f.decision_request_id == r.decision_request_id
                && f.request_digest.to_string() == r.request_digest
        })
        .collect::<Vec<_>>();
    assert_eq!(
        matching.len(),
        1,
        "the exact original must have one terminal feedback"
    );
    let feedback = &matching[0].feedback;
    assert!(
        feedback.status == "rejected"
            && feedback.reject_reason.as_deref() == Some("stale_base")
            && feedback.provenance == "runtime_authoritative"
            && feedback.candidate_action_id.is_none()
            && feedback.runtime_receipt_id.is_none()
            && matching[0].receipt_lineage.is_none()
    );
    assert!(
        game_task::validate_task_context_capture(
            &current.world,
            context,
            &signed.subject_public_key,
        )
        .is_err(),
        "the old turn must be closed before a fresh Context is prepared"
    );
    let mut retained = execution.stale_originals.borrow_mut();
    retained.push(canonical);
    fs::write(
        execution.root.join("ordinary-terminal-attempts.json"),
        serde_json::to_vec_pretty(&*retained).unwrap(),
    )
    .unwrap();
    eprintln!(
        "ORDINARY_TERMINAL_STALE attempt={} original={}",
        retained.len(),
        original.correlation.key.request_id_or_nonce
    );
}

pub(super) struct OrdinaryStarterFixture {
    pub(super) dir: PathBuf,
    pub(super) root: PathBuf,
    pub(super) identity: WorldIdentity,
    pub(super) node: Arc<Mutex<oasis7_node::NodeRuntime>>,
    pub(super) signer: crate::feedback_submit_api::FeedbackSubmitSigner,
    pub(super) private: PrivateGoalStore,
}

pub(super) fn start_ordinary_starter_fixture(tick_interval: Duration) -> OrdinaryStarterFixture {
    let mut pool = None;
    let (dir, mut driver, identity, _, _) =
        canonical_agent_chat::driver_fixture_without_provider_with_resource_preload(|world| {
            pool = Some(oasis7_world_service::ordinary_starter::initialize(world).unwrap());
        });
    let pool = pool.unwrap();
    let binding = driver
        .execution_world
        .ordinary_starter_status(None)
        .world_binding
        .unwrap();
    let offer = driver
        .execution_world
        .state()
        .ordinary_starter_offer_with_batches(
            ORDINARY_STARTER_PROFILE_ID,
            &pool.supplier_agent_id,
            &binding,
            &pool.slots,
            oasis7_world_service::ordinary_starter::INPUT_BATCHES,
            driver.execution_world.state().time,
        )
        .unwrap();
    driver
        .execution_world
        .publish_ordinary_starter_offer(offer)
        .unwrap();
    governance::install(&mut driver.execution_world, &identity, 1, true);
    empty_commit(&mut driver);
    let root = dir.canonicalize().unwrap();
    // A longer private fixture slot keeps the unchanged 16-tick context lease
    // deterministic while genuine HTTP and fsync-backed commits are exercised.
    pin_resource_identity(&mut driver);
    let bootstrap =
        super::super::super::super::super::local_bootstrap::derive_service_execution_bootstrap(
            &root.join("world"),
            &root.join("records"),
            &root.join("store"),
            "w1",
        )
        .unwrap();
    let config = oasis7_node::NodeConfig::new("node-a", "w1", NodeRole::Sequencer)
        .unwrap()
        .with_tick_interval(tick_interval)
        .unwrap();
    let mut runtime = oasis7_node::NodeRuntime::new(config)
        .with_execution_hook(driver)
        .with_local_execution_bootstrap(bootstrap);
    runtime.start().unwrap();
    let node = Arc::new(Mutex::new(runtime));
    let service_key = hex::encode([9; 32]);
    let signer = crate::feedback_submit_api::FeedbackSubmitSigner {
        public_key_hex: sign_read_request("fixture", (), &service_key)
            .unwrap()
            .subject_public_key,
        private_key_hex: service_key,
    };
    let private = PrivateGoalStore::open(&root.join("ordinary-private-goals"), [8; 32]).unwrap();
    OrdinaryStarterFixture {
        dir,
        root,
        identity,
        node,
        signer,
        private,
    }
}

#[test]
fn ordinary_participant_http_factory_build_diagnostics_pinpoint_mismatch_and_recover_from_stale_base()
 {
    let diagnostics = crate::cognition_authority_diagnostic::subscribe();
    let OrdinaryStarterFixture {
        dir,
        root,
        identity,
        node,
        signer,
        private,
    } = start_ordinary_starter_fixture(Duration::from_millis(500));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let stop = AtomicBool::new(false);
    let dropped = AtomicBool::new(true);
    let owner = hex::encode([72; 32]);
    let delegate = hex::encode([79; 32]);
    let tampered_world_hash = format!("blake3:{}", "dd".repeat(32));
    let tampered_manifest = format!("blake3:{}", "ee".repeat(32));

    let (
        selected_factory_id,
        build,
        claim,
        register,
        stale_originals,
        attempt_commitments,
        quoted_tick_attempt1,
    ) = std::thread::scope(|scope| {
        let guard = Stop {
            stop: &stop,
            node: node.clone(),
        };
        let server = scope.spawn(|| {
            transport::serve_with_private(
                listener,
                &node,
                &root,
                &signer,
                &stop,
                &dropped,
                Some(&private),
            )
        });
        let bootstrap_client = client(&endpoint, &identity, &signer, &owner);
        let register = request(
            &identity,
            payload(
                &root,
                &identity,
                "ordinary-account",
                "ordinary-register",
                &owner,
            ),
        );
        let participant: GameParticipantReceiptV1 =
            serde_json::from_value(settle(&bootstrap_client, &register)).unwrap();
        let owner_client =
            agent_client(&endpoint, &identity, &signer, &owner, &participant.agent_id);
        let read = owner_read(&endpoint, &root, &identity, &signer, &participant, &owner);
        let offer = read
            .view
            .ordinary_starter
            .unwrap()
            .offers
            .into_values()
            .next()
            .unwrap();
        let selected = offer.offer.slots[&offer.available_slots[0]].clone();
        let fence = configure_task(
            &owner_client,
            &identity,
            &participant,
            &owner,
            &root,
            &delegate,
            false,
        );
        let executor_client = agent_client(
            &endpoint,
            &identity,
            &signer,
            &delegate,
            &participant.agent_id,
        );
        let execution = Execution {
            root: &root,
            identity: &identity,
            client: &executor_client,
            owner_client: &owner_client,
            owner: &owner,
            delegate: &delegate,
            fence: &fence,
            stale_originals: RefCell::new(Vec::new()),
        };
        execution.grant(
            "ordinary-claim-grant",
            &offer.offer.offer_id,
            "WorldRule",
            1,
        );
        let claim = execution.action("ordinary-claim", |_, _| Action::WorldRule {
            actor_id: participant.agent_id.clone(),
            request_id: "ordinary-claim-domain".into(),
            command: WorldRuleCommandV1::OrdinaryStarter {
                command: Box::new(OrdinaryStarterCommandV1::Claim {
                    offer_id: offer.offer.offer_id.clone(),
                    offer_revision: offer.offer.revision,
                    slot_id: selected.slot_id.clone(),
                    offer_digest: offer.offer_digest.clone(),
                    owner_binding: participant.owner_binding.clone(),
                    owner_generation: participant.owner_generation.0,
                }),
            },
        });
        execution.grant(
            "ordinary-build-grant",
            &selected.factory_id,
            "BuildFactory",
            selected.construction_electricity as u64,
        );

        let mut attempt_commitments = Vec::new();
        let mut quoted_tick_attempt1 = None;
        let build = execution.action("ordinary-build", |get, captured| {
            let action = loop {
                let proof = sign_read_request(
                    TASK_FACTORY_QUOTE_PATH,
                    TaskFactoryQuoteRequestV1 {
                        schema_revision: 1,
                        context_proof: get.clone(),
                        expected_base_binding: captured
                            .current_public_context
                            .captured_base_binding
                            .clone(),
                        factory_id: selected.factory_id.clone(),
                        factory_kind: ORDINARY_STARTER_FACTORY_KIND.into(),
                        site_id: selected.site_id.clone(),
                    },
                    &delegate,
                )
                .unwrap();
                match executor_client.quote_task_factory(&proof) {
                    Ok(quote) => {
                        assert!(quote.quote.rejection.is_none());
                        captured.current_public_context = quote.current_public_context;
                        break quote.quote.action;
                    }
                    Err(oasis7_world_service::client::WorldServiceClientError::Rejected {
                        status: 409,
                        ..
                    }) => {
                        *captured = read_context_with_delivery_retry(get, |original| {
                            executor_client.read_task_context(original)
                        })
                        .unwrap();
                    }
                    Err(error) => panic!("ordinary factory quote: {error}"),
                }
            };
            let attempt_index = attempt_commitments.len();
            attempt_commitments.push(get.request.context.request_commitment.clone());
            if attempt_index == 0 {
                // Simulate a post-quote stale base binding while the 16-tick lease
                // remains active: HTTP admission admits the signed request, diagnostics
                // flag the first mismatch at admission, execution settles stale_base
                // with no receipt, and retain_stale verifies closed old-turn + fence.
                captured
                    .current_public_context
                    .captured_base_binding
                    .base_world_hash = tampered_world_hash.clone();
                captured
                    .current_public_context
                    .captured_base_binding
                    .runtime_manifest_hash = tampered_manifest.clone();
            } else {
                // Force a genuine sequencer tick advance between quote_delivery and
                // HTTP submit within the unchanged 16-tick context lease.
                let quoted_tick = captured
                    .current_public_context
                    .captured_base_binding
                    .base_tick;
                let valid_until_tick = get.request.context.valid_until_tick.0;
                assert!(
                    quoted_tick < valid_until_tick,
                    "16-tick context lease must leave headroom after quote delivery"
                );
                let until = Instant::now() + Duration::from_secs(30);
                while pin(&root, &identity).world.state().time <= quoted_tick {
                    assert!(
                        Instant::now() < until,
                        "sequencer must advance at least one tick after factory quote"
                    );
                    std::thread::sleep(Duration::from_millis(50));
                }
                let advanced_tick = pin(&root, &identity).world.state().time;
                assert!(
                    advanced_tick <= valid_until_tick,
                    "post-quote tick advance must stay within the unchanged 16-tick lease"
                );
                quoted_tick_attempt1 = Some(quoted_tick);
            }
            action
        });

        let until = Instant::now() + Duration::from_secs(120);
        while !pin(&root, &identity)
            .world
            .state()
            .factories
            .contains_key(&selected.factory_id)
        {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(200));
        }

        drop(guard);
        server.join().unwrap();
        (
            selected.factory_id,
            build,
            claim,
            register,
            execution.stale_originals.into_inner(),
            attempt_commitments,
            quoted_tick_attempt1.expect("second attempt must record post-quote tick"),
        )
    });

    assert_eq!(attempt_commitments.len(), 2);
    assert_eq!(stale_originals.len(), 1);

    let all_records = diagnostics.drain_all();
    for record in &all_records {
        let serialized = record.to_string();
        for forbidden in [
            owner.as_str(),
            delegate.as_str(),
            signer.private_key_hex.as_str(),
            signer.public_key_hex.as_str(),
            identity.world_id.as_str(),
            identity.genesis_digest.as_str(),
            tampered_world_hash.as_str(),
            tampered_manifest.as_str(),
        ] {
            assert!(
                !serialized.contains(forbidden),
                "diagnostic output must never disclose keys, signatures, or raw authority bindings"
            );
        }
    }

    let digest_0 = crate::cognition_authority_diagnostic::context_digest_for_commitment(
        &attempt_commitments[0],
    );
    let digest_1 = crate::cognition_authority_diagnostic::context_digest_for_commitment(
        &attempt_commitments[1],
    );
    assert_ne!(digest_0, digest_1);

    let stale_action_digest = crate::cognition_authority_diagnostic::action_digest_for_correlation(
        &stale_originals[0].request.correlation,
    )
    .unwrap();
    let build_action_digest =
        crate::cognition_authority_diagnostic::action_digest_for_correlation(&build.correlation)
            .unwrap();
    assert_ne!(stale_action_digest, build_action_digest);

    let attempt_0: Vec<_> = all_records
        .iter()
        .filter(|record| record["context_digest"].as_str() == Some(digest_0.as_str()))
        .collect();
    let quote_0: Vec<_> = attempt_0
        .iter()
        .filter(|record| record["stage"] == "quote_delivery")
        .collect();
    assert_eq!(quote_0.len(), 1);
    assert_eq!(
        quote_0[0]["captured_tick"], quote_0[0]["current_tick"],
        "quote_delivery must pin a consistent read/fresh tick"
    );
    assert_eq!(quote_0[0]["base_hash_equal"], serde_json::json!(true));
    assert_eq!(quote_0[0]["base_lineage_equal"], serde_json::json!(true));
    for stage in ["admission", "execution"] {
        let stage_records: Vec<_> = attempt_0
            .iter()
            .filter(|record| record["stage"] == stage)
            .collect();
        assert_eq!(
            stage_records.len(),
            1,
            "expected single {stage} diagnostic on attempt 0"
        );
        assert_eq!(
            stage_records[0]["action_digest"].as_str(),
            Some(stale_action_digest.as_str())
        );
        assert_eq!(
            stage_records[0]["base_hash_equal"],
            serde_json::json!(false)
        );
        assert_eq!(
            stage_records[0]["base_lineage_equal"],
            serde_json::json!(false)
        );
    }

    let attempt_1: Vec<_> = all_records
        .iter()
        .filter(|record| record["context_digest"].as_str() == Some(digest_1.as_str()))
        .collect();
    let quote_1: Vec<_> = attempt_1
        .iter()
        .filter(|record| record["stage"] == "quote_delivery")
        .collect();
    assert_eq!(quote_1.len(), 1);
    assert_eq!(
        quote_1[0]["captured_tick"],
        serde_json::json!(quoted_tick_attempt1)
    );
    assert_eq!(
        quote_1[0]["current_tick"],
        serde_json::json!(quoted_tick_attempt1)
    );
    assert_eq!(quote_1[0]["base_hash_equal"], serde_json::json!(true));
    assert_eq!(quote_1[0]["base_lineage_equal"], serde_json::json!(true));
    for stage in ["admission", "execution"] {
        let stage_records: Vec<_> = attempt_1
            .iter()
            .filter(|record| record["stage"] == stage)
            .collect();
        assert_eq!(
            stage_records.len(),
            1,
            "expected single {stage} diagnostic on attempt 1"
        );
        assert_eq!(
            stage_records[0]["action_digest"].as_str(),
            Some(build_action_digest.as_str())
        );
        assert_eq!(
            stage_records[0]["captured_tick"].as_u64(),
            Some(quoted_tick_attempt1)
        );
        assert!(
            stage_records[0]["current_tick"].as_u64().unwrap() > quoted_tick_attempt1,
            "{stage} must observe the post-quote tick advance"
        );
        assert_eq!(
            stage_records[0]["base_hash_equal"],
            serde_json::json!(false)
        );
        assert_eq!(
            stage_records[0]["base_lineage_equal"],
            serde_json::json!(true),
            "lease-bounded tick advance preserves canonical authority lineage"
        );
    }

    let restored = NodeRuntimeExecutionDriver::new(
        root.join("state.json"),
        root.join("world"),
        root.join("records"),
        root.join("store"),
    )
    .unwrap();
    assert!(
        restored
            .execution_world
            .state()
            .factories
            .contains_key(&selected_factory_id)
    );
    assert_eq!(
        serde_json::to_value(game_task_tests::recorded(
            &restored,
            &stale_originals[0].request
        ))
        .unwrap(),
        serde_json::to_value(&stale_originals[0]).unwrap(),
        "stale_base rejection must persist across restart without receipt",
    );
    for original in [register, claim, build] {
        let recorded = game_task_tests::recorded(&restored, &original);
        assert!(recorded.rejected.is_none());
        assert!(!recorded.receipt.is_null());
    }
    fs::remove_dir_all(dir).unwrap();
}
