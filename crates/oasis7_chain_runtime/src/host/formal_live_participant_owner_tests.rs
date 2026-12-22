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
    assert!(signed.payload.validate(&request).is_err());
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
    let mut other = request.clone();
    other.read.request.observation_nonce = Some(fixtures::h(109));
    other.read = sign_read_request(VIEW_JSON_PATH, other.read.request, &fixtures::h(72)).unwrap();
    assert!(verify(&other).is_err());
    let mut replaced = expected;
    replaced.active_authority_id = fixtures::h(110);
    assert!(signed.payload.validate_formal(&request, &replaced).is_err());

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
            8 => q.response_profile = Some(Profile::OwnerIndustryV1),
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
