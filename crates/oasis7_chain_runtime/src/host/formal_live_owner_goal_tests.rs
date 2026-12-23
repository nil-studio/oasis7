use super::*;
use oasis7_agent_api::game::{
    GAME_GOAL_PUBLISH_DOMAIN, GameGoalPrepareV1, GameGoalPublishV1, GameTaskControlV1,
    GoalContentV1, game_goal_version_digest,
};
use oasis7_runtime::service_admission::CanonicalIntentResultV1;
use oasis7_world_service::{
    private_goal_prepare::{SignedGoalPrepareV1, sign_goal_prepare},
    private_goal_read::{publication, verify_prepare_response},
    private_goal_store::{PreparedGoalReceiptV1, PrivateGoalStore},
};

fn with_task() -> (FormalLiveService, FormalReadPublication) {
    let (world, _, anchor) = governed(true);
    let base = FormalReadPublication::new(anchor, world).unwrap();
    let request = task_original(&base, &access(&base));
    let mut world = base.world().clone();
    let receipt = game_task::prepare_create(&world, &request, []).unwrap();
    world
        .record_world_service_result(CanonicalIntentResultV1 {
            receipt,
            request,
            action_id: 1,
            committed_height: 1,
            rejected: None,
        })
        .unwrap();
    let (world, initial_trust, anchor, _) =
        oasis7_runtime::formal_read_fixtures::actual_world_initial_fixture_from_world_with_projection_root(
            world, fixtures::h(50), |cut| commitments_for_world(cut).unwrap().root().unwrap(),
        );
    let checkpoint = anchor.checkpoint();
    let trust = FormalReadTrustConfigV1 {
        initial_trust,
        checkpoint_digest: checkpoint.digest().unwrap(),
        checkpoint,
    };
    setup(world, trust, anchor)
}

fn proposal(task: &GameTaskControlV1) -> SignedGoalPrepareV1 {
    let content = GoalContentV1 {
        goal_text: "confidential first map goal".into(),
        soft_constraints: vec!["private constraint".into()],
    };
    sign_goal_prepare(
        GameGoalPrepareV1 {
            api_rev: 1,
            world_id: task.world_id.clone(),
            genesis_digest: task.genesis_digest.clone(),
            task_id: task.task_id.clone(),
            agent_id: task.agent_id.clone(),
            owner_public_key: task.owner_public_key.clone(),
            owner_binding: task.owner_binding.clone(),
            owner_generation: task.owner_generation,
            branch_id: task.branch_id.clone(),
            reorg_epoch: task.reorg_epoch,
            expected_task_revision: task.task_revision,
            expected_latest_goal_revision: task.latest_goal_revision,
            goal_revision: DecimalU64(1),
            client_operation_id: "formal-map-prepare".into(),
            client_nonce: "ab".repeat(32),
            goal_digest: game_goal_version_digest(&task.task_id, DecimalU64(1), &content).unwrap(),
            content,
        },
        &fixtures::h(72),
    )
    .unwrap()
}

fn prepare(service: &FormalLiveService, grant: &Access, proof: &SignedGoalPrepareV1) -> HttpReply {
    service.handle(
        "POST",
        participant_owner::OWNER_GOAL_PREPARE_PATH,
        &serde_json::to_vec(&serde_json::json!({"access":grant, "prepare":proof})).unwrap(),
    )
}

fn submit(service: &FormalLiveService, grant: &Access, public: GameGoalPublishV1) -> HttpReply {
    let payload = WorldServicePayloadV1::GameGoalPublish(
        sign_read_request(GAME_GOAL_PUBLISH_DOMAIN, public, &fixtures::h(72)).unwrap(),
    );
    let original = SubmitIntentRequest {
        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
        correlation: correlation::derive_correlation(service.world.clone(), &payload).unwrap(),
        deadline_unix_ms: None,
        signed_payload: payload,
    };
    let bytes = serde_json::to_vec(&serde_json::json!({"access":grant,"submit":original})).unwrap();
    let reply = service.handle("POST", participant_owner::OWNER_SUBMIT_PATH, &bytes);
    if reply.status == 200 {
        let signed: SignedServiceResponse<IntentResponse<serde_json::Value>> =
            serde_json::from_slice(&reply.body).unwrap();
        verify_service_response(
            SUBMIT_PATH,
            &authority::request_digest(SUBMIT_PATH, &original).unwrap(),
            &signed,
            &fixtures::public(91),
        )
        .unwrap();
        assert_eq!(signed.payload.correlation, original.correlation);
        assert!(matches!(
            signed.payload.outcome,
            IntentOutcome::Received {
                durability: AdmissionDurability::Volatile
            }
        ));
    }
    reply
}

#[test]
fn formal_first_goal_recovers_encrypted_original_and_only_enqueues_matching_publication() {
    std::thread::Builder::new()
        .stack_size(FORMAL_HTTP_THREAD_STACK_BYTES)
        .spawn(check_first_goal)
        .unwrap()
        .join()
        .unwrap();
}

fn check_first_goal() {
    let (mut service, cut) = with_task();
    let grant = access(&cut);
    let agent = grant.read.request.scope_id.strip_prefix("agent:").unwrap();
    let task = game_task::current_control(cut.world(), agent)
        .unwrap()
        .unwrap();
    let proof = proposal(&task);
    let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
        "o7-formal-first-goal-{}-{}",
        std::process::id(),
        now_unix_ms()
    ));
    assert_eq!(prepare(&service, &grant, &proof).status, 503);
    let open = || Arc::new(PrivateGoalStore::open(&path, [7; 32]).unwrap());
    service.owner_goals = Some(open());

    let mut invalid = grant.clone();
    invalid.read.signature_hex = "00".repeat(64);
    let mut stale = proof.request.clone();
    stale.expected_task_revision.0 += 1;
    let stale = sign_goal_prepare(stale, &fixtures::h(72)).unwrap();
    let mut tampered = proof.clone();
    tampered.request.content.goal_text.push('!');
    for reply in [
        prepare(&service, &invalid, &proof),
        prepare(&service, &grant, &stale),
        prepare(&service, &grant, &tampered),
    ] {
        assert_eq!(reply.status, 503);
        let text = String::from_utf8(reply.body).unwrap();
        assert!(!text.contains(&proof.request.content.goal_text));
        assert!(!text.contains(&proof.signature_hex));
    }
    assert!(open().lookup_prepared(&proof).unwrap().is_none());
    let first = prepare(&service, &grant, &proof);
    assert_eq!(first.status, 200);
    service.owner_goals = None;
    service.owner_goals = Some(open());
    let replay = prepare(&service, &grant, &proof);
    assert_eq!(replay.status, 200);
    assert_eq!(first.body, replay.body);
    let signed: SignedServiceResponse<PreparedGoalReceiptV1> =
        serde_json::from_slice(&replay.body).unwrap();
    verify_prepare_response(&proof, &signed, &fixtures::public(91)).unwrap();

    let public = publication(&proof, &signed.payload, "formal-map-publish".into()).unwrap();
    let mut forged = public.clone();
    forged.goal_ref = "01".repeat(32);
    assert_eq!(submit(&service, &grant, forged).status, 503);
    assert_eq!(submit(&service, &invalid, public.clone()).status, 503);
    let mut absent = public.clone();
    absent.prepare_operation_id.push('x');
    assert_eq!(submit(&service, &grant, absent).status, 503);
    let queued = || {
        service
            .runtime
            .lock()
            .unwrap()
            .snapshot()
            .consensus
            .pending_consensus_actions
            .submit_buffer_action_count
    };
    assert_eq!(queued(), 0);
    let reply = submit(&service, &grant, public.clone());
    assert_eq!(reply.status, 200);
    assert_eq!(queued(), 1);
    let response = String::from_utf8(reply.body).unwrap();
    let public = serde_json::to_string(&public).unwrap();
    for value in [
        &proof.request.content.goal_text,
        &proof.request.goal_digest.0,
        &proof.signature_hex,
        &proof.request.client_nonce,
        &signed.payload.reference_salt,
    ] {
        assert!(!response.contains(value) && !public.contains(value));
    }
    assert_eq!(
        service.published.current().unwrap().world.snapshot(),
        cut.world().snapshot()
    );
    stop_test_node(&service.runtime);
    drop(service);
    std::fs::remove_dir_all(path).unwrap();
}
