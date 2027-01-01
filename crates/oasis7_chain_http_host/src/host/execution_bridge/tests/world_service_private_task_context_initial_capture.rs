use super::*;

pub(in super::super) struct InitialCaptureInputs<'a> {
    pub(in super::super) driver: &'a mut NodeRuntimeExecutionDriver,
    pub(in super::super) dir: &'a Path,
    pub(in super::super) world: &'a WorldIdentity,
    pub(in super::super) owner: &'a str,
    pub(in super::super) authority_mode: Option<oasis7_agent_api::game::TaskContextAuthorityModeV1>,
    pub(in super::super) runtime: &'a Arc<Mutex<oasis7_node::NodeRuntime>>,
    pub(in super::super) signer: &'a crate::feedback_submit_api::FeedbackSubmitSigner,
    pub(in super::super) store: &'a PrivateGoalStore,
    pub(in super::super) goal:
        &'a oasis7_client_api::world_service::private_goal::SignedGoalPrepareV1,
    pub(in super::super) create: &'a SubmitIntentRequest<WorldServicePayloadV1>,
    pub(in super::super) proof:
        &'a oasis7_client_api::world_service::SignedReadRequest<TaskContextPrepareV1>,
    pub(in super::super) delegate: &'a str,
    pub(in super::super) prepared: &'a PreparedTaskContextV1,
    pub(in super::super) original_context_file: &'a Path,
    pub(in super::super) get:
        &'a oasis7_client_api::world_service::SignedReadRequest<TaskContextGetV1>,
    pub(in super::super) cas: &'a LocalCasStore,
    pub(in super::super) prefix_revision: u16,
    pub(in super::super) age: u64,
}

struct InitialPrefixInputs<'a> {
    driver: &'a mut NodeRuntimeExecutionDriver,
    dir: &'a Path,
    world: &'a WorldIdentity,
    runtime: &'a Arc<Mutex<oasis7_node::NodeRuntime>>,
    signer: &'a crate::feedback_submit_api::FeedbackSubmitSigner,
    store: &'a PrivateGoalStore,
    goal: &'a oasis7_client_api::world_service::private_goal::SignedGoalPrepareV1,
    create: &'a SubmitIntentRequest<WorldServicePayloadV1>,
    proof: &'a oasis7_client_api::world_service::SignedReadRequest<TaskContextPrepareV1>,
    delegate: &'a str,
    prepared: &'a PreparedTaskContextV1,
    cas: &'a LocalCasStore,
    prefix_revision: u16,
    age: u64,
}

fn admit_initial_context_prefix(inputs: InitialPrefixInputs<'_>) {
    let InitialPrefixInputs {
        driver,
        dir,
        world,
        runtime,
        signer,
        store,
        goal,
        create,
        proof,
        delegate,
        prepared,
        cas: _cas,
        prefix_revision,
        age,
    } = inputs;
    let mut prefix = public_prefix(prepared).unwrap();
    prefix.task_prefix_binding_revision = prefix_revision;
    // A valid bound executor cannot extend a public context past the lease
    // simply by bypassing encrypted preparation and signing another prefix.
    let mut overlong = prefix.clone();
    let SchedulerOperationV1::TaskProviderPrefix { context } = &mut overlong.operation else {
        unreachable!()
    };
    context.valid_until_tick.0 += 1;
    let overlong = sign_read_request("scheduler", overlong, delegate).unwrap();
    assert!(
        derive_correlation(
            (*world).clone(),
            &WorldServicePayloadV1::Scheduler(overlong.clone())
        )
        .is_err(),
        "correctly signed overlong public prefix must fail correlation validation"
    );
    let before_overlong = boxed_context_value(|| driver.execution_world.snapshot());
    assert!(
        driver
            .execution_world
            .apply_authenticated_scheduler(overlong)
            .is_err()
    );
    run_context_stage(|| assert_eq!(driver.execution_world.snapshot(), *before_overlong));

    // Capture and prefix admission may straddle a real empty simulation block.
    // Preserve the original signed preparation; subsequent reads must still
    // verify its capture receipt and return a fresh public observation bundle.
    if prefix_revision == 1 {
        commit_empty_context_block(driver, age + 6);
        assert!(driver.execution_world.state().time > prefix.captured_base_binding.base_tick);
    } else {
        // Legacy exact-base admission still needs contiguous commit history,
        // but its intervening administrative block must preserve the base.
        commit(driver, age + 6, create.clone());
    }
    let public = serde_json::to_string(&prefix).unwrap();
    for secret in [
        &goal.request.content.goal_text,
        &goal.request.goal_digest.0,
        &prepared.reference_salt,
        &proof.request.client_nonce,
    ] {
        assert!(!public.contains(secret));
    }
    let submit = request(
        world,
        WorldServicePayloadV1::Scheduler(sign_read_request("scheduler", prefix, delegate).unwrap()),
    );
    commit(driver, age + 7, submit.clone());
    assert!(
        game_task_tests::recorded(driver, &submit)
            .rejected
            .is_none(),
        "canonical action rejection: {:?}",
        game_task_tests::recorded(driver, &submit).rejected
    );
    // A distinct preparation uses a fresh public base, but cannot open a second live turn.
    let mut competing = proof.request.clone();
    competing.client_operation_id = "competing-context".into();
    let competing = sign_read_request(TASK_CONTEXT_PREPARE_PATH, competing, delegate).unwrap();
    let competing = consumer(dir, runtime, signer, store, world, |client| {
        client.prepare_task_context(&competing).unwrap()
    });
    let competing_submit = request(
        world,
        WorldServicePayloadV1::Scheduler(
            sign_read_request("scheduler", public_prefix(&competing).unwrap(), delegate).unwrap(),
        ),
    );
    commit(driver, age + 8, competing_submit.clone());
    assert!(
        game_task_tests::recorded(driver, &competing_submit)
            .rejected
            .is_some()
    );
}

struct InitialCaptureReadInputs<'a> {
    dir: &'a Path,
    world: &'a WorldIdentity,
    runtime: &'a Arc<Mutex<oasis7_node::NodeRuntime>>,
    signer: &'a crate::feedback_submit_api::FeedbackSubmitSigner,
    store: &'a PrivateGoalStore,
    goal: &'a oasis7_client_api::world_service::private_goal::SignedGoalPrepareV1,
    proof: &'a oasis7_client_api::world_service::SignedReadRequest<TaskContextPrepareV1>,
    delegate: &'a str,
    prepared: &'a PreparedTaskContextV1,
    original_context_file: &'a Path,
    get: &'a oasis7_client_api::world_service::SignedReadRequest<TaskContextGetV1>,
    cas: &'a LocalCasStore,
    age: u64,
}

fn read_and_verify_initial_context_capture(
    inputs: InitialCaptureReadInputs<'_>,
) -> CapturedTaskContextV1 {
    let InitialCaptureReadInputs {
        dir,
        world,
        runtime,
        signer,
        store,
        goal,
        proof,
        delegate: _delegate,
        prepared,
        original_context_file,
        get,
        cas,
        age,
    } = inputs;
    // A pending capture remains usable even when a full maintenance window excludes its height.
    checkpoint::run_execution_bridge_retention_maintenance(&dir.join("records"), cas, 1).unwrap();
    assert!(
        super::super::super::world_service_read::pin_at_height(
            &dir.join("records"),
            &dir.join("store"),
            world,
            age + 7
        )
        .is_ok()
    );
    let captured = consumer(dir, runtime, signer, store, world, |client| {
        client.read_task_context(get).unwrap()
    });
    assert_eq!(captured.capture_commit.position, age + 7);
    assert_eq!(
        captured
            .prepared
            .snapshot
            .active_goal
            .owner_proof
            .request
            .content,
        goal.request.content
    );
    // Missing historical capture evidence fails before decrypting/delivering context.
    let capture_path = checkpoint::execution_bridge_record_path(&dir.join("records"), age + 7);
    let capture_bytes = std::fs::read(&capture_path).unwrap();
    let mut missing: serde_json::Value = serde_json::from_slice(&capture_bytes).unwrap();
    missing["snapshot_ref"] = serde_json::Value::Null;
    std::fs::write(&capture_path, serde_json::to_vec(&missing).unwrap()).unwrap();
    let (status, error) = http(
        dir,
        runtime,
        signer,
        Some(store),
        TASK_CONTEXT_READ_PATH,
        &get,
        "",
    );
    assert_eq!(status, 503);
    assert_eq!(error["error"], "private_goal_recovery_required");
    assert!(error.get("payload").is_none());
    std::fs::write(&capture_path, capture_bytes).unwrap();
    // Authenticated capture cannot conceal a missing or corrupted encrypted record.
    let context_file = original_context_file;
    let encrypted = std::fs::read(context_file).unwrap();
    std::fs::write(context_file, b"corrupt").unwrap();
    assert_eq!(
        http(
            dir,
            runtime,
            signer,
            Some(store),
            TASK_CONTEXT_READ_PATH,
            &get,
            ""
        )
        .0,
        503
    );
    std::fs::write(context_file, &encrypted).unwrap();
    for field in 0..4 {
        let mut bad = prepared.clone();
        match field {
            0 => bad
                .snapshot
                .active_goal
                .owner_proof
                .request
                .content
                .goal_text
                .push('!'),
            1 => bad.reference_salt = "00".repeat(32),
            2 => {
                bad.identity.provider_invocation_commitment =
                    "blake3:".to_owned() + &"00".repeat(32)
            }
            _ => bad.prepare_proof.request.client_nonce = "12".repeat(32),
        };
        assert!(bad.validate_against(proof).is_err());
    }
    captured
}

struct CapturedActionInputs<'a> {
    driver: &'a mut NodeRuntimeExecutionDriver,
    dir: &'a Path,
    world: &'a WorldIdentity,
    runtime: &'a Arc<Mutex<oasis7_node::NodeRuntime>>,
    signer: &'a crate::feedback_submit_api::FeedbackSubmitSigner,
    store: &'a PrivateGoalStore,
    goal: &'a oasis7_client_api::world_service::private_goal::SignedGoalPrepareV1,
    proof: &'a oasis7_client_api::world_service::SignedReadRequest<TaskContextPrepareV1>,
    delegate: &'a str,
    prepared: &'a PreparedTaskContextV1,
    get: &'a oasis7_client_api::world_service::SignedReadRequest<TaskContextGetV1>,
    cas: &'a LocalCasStore,
    owner: &'a str,
    authority_mode: Option<oasis7_agent_api::game::TaskContextAuthorityModeV1>,
    age: u64,
    captured: CapturedTaskContextV1,
}

fn apply_captured_context_and_publish_replacement(
    inputs: CapturedActionInputs<'_>,
) -> ReplacementTaskContext {
    let CapturedActionInputs {
        driver,
        dir,
        world,
        runtime,
        signer,
        store,
        goal,
        proof,
        delegate,
        prepared,
        get,
        cas,
        owner,
        authority_mode,
        age,
        captured,
    } = inputs;
    let action = cognition_intent(
        &captured,
        Action::MoveAgent {
            agent_id: "agent-a".into(),
            to: oasis7_agent_api::world_action::GeoPos::new(1, 0, 0),
        },
    )
    .unwrap();
    let sign = |intent| {
        request(
            world,
            WorldServicePayloadV1::Cognition(
                sign_read_request("cognition", intent, delegate).unwrap(),
            ),
        )
    };
    let base_tick = action.request.captured_base_binding.base_tick;
    let until = prepared.valid_until_tick.0;
    assert!(base_tick < until);
    let stale = sign(with_other_finality_epoch(action.clone()));
    let submit = sign(action);
    // Run the same signed request at capture, after a tick, at the inclusive
    // lease boundary and after expiry. Isolate authority drift on a live lease.
    for (original, tick, rejection) in [
        (&submit, base_tick, None),
        (&submit, base_tick + 1, None),
        (&submit, until, None),
        (
            &submit,
            until + 1,
            Some("task context expired or exceeds canonical grant expiry"),
        ),
        (&stale, base_tick + 1, Some("stale_base")),
    ] {
        let original_bytes = serde_json::to_vec(original).unwrap();
        let mut fork = driver.execution_world.clone();
        assert_eq!(fork.state().time, base_tick);
        for _ in base_tick..tick {
            fork.step().unwrap();
        }
        assert_eq!(fork.state().time, tick);
        let before_state = serde_json::to_value(fork.state()).unwrap();
        let before_pending = serde_json::to_value(fork.snapshot().pending_actions).unwrap();
        let context = NodeExecutionCommitContext {
            world_id: world.world_id.clone(),
            node_id: "node-a".into(),
            proposer_id: "node-a".into(),
            height: age + 9,
            slot: age + 9,
            epoch: 0,
            node_block_hash: "execution-seam-original".into(),
            action_root: "execution-seam-root".into(),
            committed_actions: vec![],
            committed_at_unix_ms: 9000,
        };
        let staged = super::super::super::super::world_service_execution::apply_intents(
            &mut fork,
            &context,
            Some(world),
            vec![(9, original.clone())],
        )
        .unwrap();
        super::super::super::super::world_service_execution::finalize_intents(&mut fork, staged)
            .unwrap();
        let key = correlation::key_digest(&original.correlation.key).unwrap();
        let canonical: CanonicalIntentResultV1 = serde_json::from_value(
            fork.capability_revocation_state().world_service_results[&key].clone(),
        )
        .unwrap();
        assert_eq!(
            serde_json::to_vec(&canonical.request).unwrap(),
            original_bytes
        );
        if let Some(expected) = rejection {
            assert!(
                canonical
                    .rejected
                    .as_deref()
                    .is_some_and(|reason| reason.contains(expected)),
                "expected {expected} at tick {tick}, got {:?}",
                canonical.rejected
            );
            assert!(canonical.receipt.is_null());
            assert_eq!(serde_json::to_value(fork.state()).unwrap(), before_state);
            assert_eq!(
                serde_json::to_value(fork.snapshot().pending_actions).unwrap(),
                before_pending
            );
        } else {
            assert!(
                canonical.rejected.is_none(),
                "fresh original: {:?}",
                canonical.rejected
            );
            assert!(!canonical.receipt.is_null());
            assert_eq!(
                fork.state().agents["agent-a"].state.pos,
                oasis7_agent_api::world_action::GeoPos::new(1, 0, 0)
            );
        }
    }
    super::queue::assert_queued_original_across_tick(dir, world, &submit, &stale);
    commit(driver, age + 9, submit.clone());
    assert!(
        game_task_tests::recorded(driver, &submit)
            .rejected
            .is_none(),
        "canonical action rejection: {:?}",
        game_task_tests::recorded(driver, &submit).rejected
    );
    assert_eq!(
        driver.execution_world.state().agents["agent-a"].state.pos,
        oasis7_agent_api::world_action::GeoPos::new(1, 0, 0)
    );
    assert_eq!(
        http(
            dir,
            runtime,
            signer,
            Some(store),
            TASK_CONTEXT_READ_PATH,
            &get,
            ""
        )
        .0,
        409
    );
    let canonical =
        boxed_context_value(|| serde_json::to_string(&driver.execution_world.snapshot()).unwrap());
    for secret in [
        &goal.request.content.goal_text,
        &goal.request.goal_digest.0,
        &prepared.reference_salt,
        &proof.request.client_nonce,
    ] {
        assert!(!canonical.contains(secret));
    }

    publish_replacement_goal(ReplacementGoalInputs {
        driver,
        dir,
        world,
        owner,
        runtime,
        signer,
        store,
        get,
        cas,
        prepared,
        goal,
        authority_mode,
        delegate,
        age,
    })
}

pub(in super::super) fn verify_initial_context_capture(
    inputs: InitialCaptureInputs<'_>,
) -> ReplacementTaskContext {
    let InitialCaptureInputs {
        driver,
        dir,
        world,
        owner,
        authority_mode,
        runtime,
        signer,
        store,
        goal,
        create,
        proof,
        delegate,
        prepared,
        original_context_file,
        get,
        cas,
        prefix_revision,
        age,
    } = inputs;
    admit_initial_context_prefix(InitialPrefixInputs {
        driver: &mut *driver,
        dir,
        world,
        runtime,
        signer,
        store,
        goal,
        create,
        proof,
        delegate,
        prepared,
        cas,
        prefix_revision,
        age,
    });
    let captured = read_and_verify_initial_context_capture(InitialCaptureReadInputs {
        dir,
        world,
        runtime,
        signer,
        store,
        goal,
        proof,
        delegate,
        prepared,
        original_context_file,
        get,
        cas,
        age,
    });
    apply_captured_context_and_publish_replacement(CapturedActionInputs {
        driver: &mut *driver,
        dir,
        world,
        runtime,
        signer,
        store,
        goal,
        proof,
        delegate,
        prepared,
        get,
        cas,
        owner,
        authority_mode,
        age,
        captured,
    })
}
