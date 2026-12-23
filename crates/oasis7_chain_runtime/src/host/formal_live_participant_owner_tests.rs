use super::*;
use oasis7_client_api::world_service::{
    VIEW_JSON_PATH,
    participant_discovery::{
        PARTICIPANT_OWNER_VIEW_PATH as PATH, ParticipantOwnerControlResponseV1 as Control,
        ParticipantOwnerViewProfileV1 as Profile, ParticipantOwnerViewRequestV1 as Access,
    },
};
use oasis7_runtime::service_admission::participant::{account_key, business_digest};

fn access(cut: &FormalReadPublication) -> Access {
    // The original owner survives both an issuer rotation and a policy that
    // closes new registrations. Only a fresh grant from the new issuer works.
    let owner = original(&identity(cut.anchor()));
    let key = account_key(&owner).unwrap();
    let registry = &cut.world().capability_revocation_state().participants;
    let binding = registry.bindings.get(&key).unwrap();
    let tick = cut.world().state().time;
    let grant = GameParticipantAdmissionV1 {
        api_rev: 1,
        business_digest: business_digest(&owner).unwrap(),
        identity_namespace: namespace(2),
        account_id: owner.account_id.clone(),
        world_id: owner.world_id.clone(),
        genesis_digest: owner.genesis_digest.clone(),
        owner_public_key: owner.owner_public_key.clone(),
        branch_id: "main".into(),
        reorg_epoch: DecimalU64(0),
        policy_generation: DecimalU64(2),
        valid_from_tick: DecimalU64(tick),
        valid_until_tick: DecimalU64(tick + 16),
    };
    let secret = fixtures::h(72);
    let mut read = read_request(cut.anchor(), &secret, None).request;
    read.scope_id = format!("agent:{}", binding.agent_id);
    Access {
        owner: sign_read_request(GAME_PARTICIPANT_REGISTER_DOMAIN, owner, &secret).unwrap(),
        admission: sign_read_request(GAME_PARTICIPANT_ADMISSION_DOMAIN, grant, &fixtures::h(73))
            .unwrap(),
        read: sign_read_request(VIEW_JSON_PATH, read, &secret).unwrap(),
        response_profile: Some(Profile::OwnerControlV1),
    }
}

fn post(service: &FormalLiveService, request: &Access) -> HttpReply {
    service.handle("POST", PATH, &serde_json::to_vec(request).unwrap())
}

#[test]
fn current_owner_observation_binds_the_complete_challenge_and_exact_publication() {
    let (world, trust, anchor) = governed(true);
    let (service, cut) = setup(world, trust, anchor);
    let request = access(&cut);
    let reply = post(&service, &request);
    assert_eq!(reply.status, 200);
    assert!(reply.body.len() <= 60 * 1024);
    let signed: SignedServiceResponse<Control> = serde_json::from_slice(&reply.body).unwrap();
    let verify = |q: &Access| {
        verify_service_response(
            PATH,
            &authority::request_digest(PATH, q).unwrap(),
            &signed,
            &fixtures::public(91),
        )
    };
    verify(&request).unwrap();
    let expected = anchor_ref(cut.anchor()).unwrap();
    signed.payload.validate_formal(&request, &expected).unwrap();
    assert_participant_owner_err(
        &signed.payload.validate(&request),
        "signed.payload.validate(&request)",
    );
    assert_eq!(
        signed.payload.view.canonical_agent_owner.public_key,
        fixtures::public(72)
    );
    assert_eq!(signed.payload.logical_tick, cut.world().state().time);
    assert!(
        signed
            .payload
            .view
            .native_delegation_authorizations
            .is_none()
    );
    assert!(signed.payload.view.ordinary_starter.is_none());
    let mut industry = request.clone();
    industry.response_profile = Some(Profile::OwnerIndustryV1);
    let extended = post(&service, &industry);
    assert_eq!(extended.status, 200);
    let extended: SignedServiceResponse<Control> = serde_json::from_slice(&extended.body).unwrap();
    verify_service_response(
        PATH,
        &authority::request_digest(PATH, &industry).unwrap(),
        &extended,
        &fixtures::public(91),
    )
    .unwrap();
    extended
        .payload
        .validate_formal(&industry, &expected)
        .unwrap();
    assert_participant_owner_err(
        &extended.payload.validate_formal(&request, &expected),
        "extended .payload .validate_formal(&request, &expected)",
    );
    assert_participant_owner_err(&verify(&industry), "verify(&industry)");
    let agent = &signed.payload.view.canonical_agent_owner.agent_id;
    assert_eq!(
        extended.payload.view.ordinary_starter,
        Some(cut.world().ordinary_starter_status(Some(agent)))
    );
    assert_eq!(
        extended.payload.view.native_delegation_authorizations,
        Some(cut.world().agent_delegation_authorizations(agent).unwrap())
    );
    assert!(extended.payload.view.native_delegation_source_id.is_some());
    let mut other = request.clone();
    other.read.request.observation_nonce = Some(fixtures::h(109));
    other.read = sign_read_request(VIEW_JSON_PATH, other.read.request, &fixtures::h(72)).unwrap();
    assert_participant_owner_err(&verify(&other), "verify(&other)");
    let mut replaced = expected;
    replaced.active_authority_id = fixtures::h(110);
    assert_participant_owner_err(
        &signed.payload.validate_formal(&request, &replaced),
        "signed.payload.validate_formal(&request, &replaced)",
    );

    *service.state.last_error.lock().unwrap() = Some("degraded".into());
    assert_eq!(post(&service, &request).status, 503);
    *service.state.last_error.lock().unwrap() = None;
    let (next, anchor, _) =
        fixtures::actual_world_successor_fixture(cut.anchor(), cut.world().clone());
    service.published.publish(next, anchor).unwrap();
    assert_eq!(post(&service, &request).status, 503);
    stop_test_node(&service.runtime);
}

#[test]
fn owner_observation_rejects_stale_issuer_scope_signer_and_anchor_without_disclosure() {
    let (world, trust, anchor) = governed(true);
    let (service, cut) = setup(world, trust, anchor);
    let request = access(&cut);
    for field in 0..15 {
        let mut q = request.clone();
        let read = &mut q.read.request;
        let mut secret = fixtures::h(72);
        match field {
            0 => read.formal_anchor = None,
            1 => read.formal_anchor.as_mut().unwrap().position += 1,
            2 => read.formal_anchor.as_mut().unwrap().record_id = fixtures::h(120),
            3 => read.formal_anchor.as_mut().unwrap().active_authority_id = fixtures::h(121),
            4 => read.scope_id = "agent:other".into(),
            5 => read.observation_nonce = None,
            6 => read.deadline_unix_ms = Some(1),
            7 => secret = fixtures::h(74),
            8 => q.response_profile = Some(Profile::OwnerSetupV1),
            9 => q.response_profile = None,
            10 => {
                q.admission = sign_read_request(
                    GAME_PARTICIPANT_ADMISSION_DOMAIN,
                    q.admission.request,
                    &fixtures::h(71),
                )
                .unwrap()
            }
            11 => q.owner.request.account_id = "wrong-account".into(),
            12 => q.admission.request.valid_until_tick.0 += 1,
            13 => read.world.world_id = "wrong-world".into(),
            _ => {}
        }
        q.read = sign_read_request(VIEW_JSON_PATH, q.read.request, &secret).unwrap();
        if field == 14 {
            q.read.request.observation_nonce = Some(fixtures::h(122));
        }
        let reply = post(&service, &q);
        assert_eq!(reply.status, 503, "field {field}");
        let body = String::from_utf8(reply.body).unwrap();
        assert!(body.contains("formal_participant_unavailable"));
        assert!(!body.contains("account-existing"));
        assert!(!body.contains(&request.read.request.scope_id));
    }
    let mut unsupported = serde_json::to_value(&request).unwrap();
    unsupported["unknown"] = serde_json::json!(true);
    assert_eq!(
        service
            .handle("POST", PATH, &serde_json::to_vec(&unsupported).unwrap())
            .status,
        400
    );
    stop_test_node(&service.runtime);
}

fn task_original(
    cut: &FormalReadPublication,
    access: &Access,
) -> SubmitIntentRequest<WorldServicePayloadV1> {
    let id = identity(cut.anchor());
    let agent = access.read.request.scope_id.strip_prefix("agent:").unwrap();
    let owner = agent_chat::owner_view(cut.world(), agent).unwrap().unwrap();
    let task = GameTaskCreateV1 {
        api_rev: 1,
        client_operation_id: "browser-first-task".into(),
        world_id: id.world_id.clone(),
        genesis_digest: id.genesis_digest.clone(),
        branch_id: owner.canonical_authority.branch_id,
        reorg_epoch: DecimalU64(owner.reorg_epoch),
        agent_id: agent.into(),
        owner_binding: owner.player_id,
        owner_generation: DecimalU64(owner.canonical_authority.agent_identity_generation),
    };
    let payload = WorldServicePayloadV1::GameTaskCreate(
        sign_read_request(GAME_TASK_CREATE_DOMAIN, task, &fixtures::h(72)).unwrap(),
    );
    SubmitIntentRequest {
        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
        correlation: correlation::derive_correlation(id, &payload).unwrap(),
        deadline_unix_ms: None,
        signed_payload: payload,
    }
}

#[test]
fn formal_task_checks_current_admission_and_queues_only_the_signed_original() {
    std::thread::Builder::new()
        .stack_size(FORMAL_HTTP_THREAD_STACK_BYTES)
        .spawn(check_formal_task)
        .unwrap()
        .join()
        .unwrap();
}

fn check_formal_task() {
    let (world, trust, anchor) = governed(true);
    let (service, cut) = setup(world, trust, anchor);
    let grant = access(&cut);
    let original = task_original(&cut, &grant);
    let enqueue = |access: &Access, submit: &SubmitIntentRequest<WorldServicePayloadV1>| {
        let bytes =
            serde_json::to_vec(&serde_json::json!({"access":access,"submit":submit})).unwrap();
        service.handle("POST", participant_owner::OWNER_SUBMIT_PATH, &bytes)
    };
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

    for variant in 0..8 {
        let mut a = grant.clone();
        let mut q = original.clone();
        match variant {
            0 => a.read.signature_hex = "00".repeat(64),
            1 => a.admission.signature_hex = "00".repeat(64),
            2 => a.response_profile = None,
            3 => q.deadline_unix_ms = Some(u64::MAX),
            4 => q.correlation.key.request_id_or_nonce.push('x'),
            5 => {
                a.read.request.formal_anchor.as_mut().unwrap().position += 1;
                a.read =
                    sign_read_request(VIEW_JSON_PATH, a.read.request, &fixtures::h(72)).unwrap();
            }
            6 => {
                q.signed_payload = WorldServicePayloadV1::GameParticipantRegister {
                    owner: a.owner.clone(),
                    admission: a.admission.clone(),
                }
            }
            _ => {
                let WorldServicePayloadV1::GameTaskCreate(task) = &mut q.signed_payload else {
                    unreachable!()
                };
                task.request.agent_id = "other".into();
                *task = sign_read_request(
                    GAME_TASK_CREATE_DOMAIN,
                    task.request.clone(),
                    &fixtures::h(72),
                )
                .unwrap();
                q.correlation =
                    correlation::derive_correlation(service.world.clone(), &q.signed_payload)
                        .unwrap();
            }
        }
        assert_ne!(enqueue(&a, &q).status, 200);
        assert_eq!(queued(), 0);
    }

    let (_, pin) = service.owner_task_cut(&grant, &original).unwrap();
    service
        .published
        .publish(cut.world().clone(), cut.anchor().clone())
        .unwrap();
    assert_participant_owner_err(
        &service.published.guard_owner_enqueue(&pin),
        "service.published.guard_owner_enqueue(&pin)",
    );
    assert_eq!(queued(), 0);

    let reply = enqueue(&grant, &original);
    assert_eq!(reply.status, 200);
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
    assert_eq!(queued(), 1);
    assert_eq!(
        service.published.current().unwrap().world.snapshot(),
        cut.world().snapshot()
    );
    stop_test_node(&service.runtime);
}

#[path = "formal_live_owner_goal_tests.rs"]
mod goal_tests;

fn assert_participant_owner_err<T, E: std::fmt::Debug>(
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
