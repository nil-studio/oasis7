//! Exercise the formal dispatcher with a restored, governed participant
//! registry. The signing authorities and Node runtime are test-only.
use super::*;
use crate::formal_live_survivor_participant_policy::install_for_identity;
use oasis7_agent_api::game::{
    GAME_PARTICIPANT_ADMISSION_DOMAIN, GAME_PARTICIPANT_REGISTER_DOMAIN, GameIdentityNamespaceV1,
    GameParticipantAdmissionV1, GameParticipantRegisterV1,
};
use oasis7_client_api::world_service::participant_discovery::{
    FORMAL_PARTICIPANT_PATH, FormalParticipantObservationV1 as Observation,
    FormalParticipantRequestV1 as Request, FormalParticipantResponseV1, PARTICIPANT_SLOT_PATH,
    ParticipantBindingRequestV1, ParticipantBindingStateV1, ParticipantPolicyRequestV1,
    ParticipantSlotStateV1, participant_owner_key_digest,
};
use oasis7_world_service::{
    client::FormalReadTrustConfigV1, formal_participant_read::verify_at_publication,
    formal_projection::commitments_for_world, projection::WorldServiceProjection,
};

type Reply = SignedServiceResponse<FormalParticipantResponseV1<WorldServiceProjection>>;

fn namespace(generation: u64) -> GameIdentityNamespaceV1 {
    GameIdentityNamespaceV1 {
        service_id: "formal-identity".into(),
        environment_id: "integration".into(),
        instance_epoch: DecimalU64(generation),
    }
}

fn original(id: &WorldIdentity) -> GameParticipantRegisterV1 {
    GameParticipantRegisterV1 {
        api_rev: 1,
        client_operation_id: "register-existing".into(),
        identity_namespace: namespace(1),
        account_id: "account-existing".into(),
        world_id: id.world_id.clone(),
        genesis_digest: id.genesis_digest.clone(),
        owner_public_key: fixtures::public(72),
        owner_key_version: DecimalU64(1),
    }
}

fn register(world: &mut World, id: &WorldIdentity) {
    let request = original(id);
    let tick = world.state().time;
    let grant = GameParticipantAdmissionV1 {
        api_rev: 1,
        business_digest: oasis7_runtime::service_admission::participant::business_digest(&request)
            .unwrap(),
        identity_namespace: namespace(1),
        account_id: request.account_id.clone(),
        world_id: id.world_id.clone(),
        genesis_digest: id.genesis_digest.clone(),
        owner_public_key: request.owner_public_key.clone(),
        branch_id: "main".into(),
        reorg_epoch: DecimalU64(0),
        policy_generation: DecimalU64(1),
        valid_from_tick: DecimalU64(tick),
        valid_until_tick: DecimalU64(tick + 16),
    };
    world
        .apply_participant_registration(
            &sign_read_request(GAME_PARTICIPANT_REGISTER_DOMAIN, request, &fixtures::h(72))
                .unwrap(),
            &sign_read_request(GAME_PARTICIPANT_ADMISSION_DOMAIN, grant, &fixtures::h(71)).unwrap(),
            "main",
            0,
        )
        .unwrap();
}

fn governed(closed: bool) -> (World, FormalReadTrustConfigV1, VerifiedFormalReadAnchorV1) {
    let (mut world, _, anchor) = fixture_trust();
    let id = identity(&anchor);
    install_for_identity(&mut world, &id, 1, true, namespace(1), 71);
    if closed {
        register(&mut world, &id);
        install_for_identity(&mut world, &id, 2, false, namespace(2), 73);
    }
    // Restore through canonical snapshot validation and qualify the new
    // state and projection roots. Never use a synthetic public CommitRef.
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
    (world, trust, anchor)
}

fn query(cut: &FormalReadPublication, generation: u64) -> ParticipantBindingRequestV1 {
    let tick = cut.world().state().time;
    ParticipantBindingRequestV1 {
        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
        expected_world: identity(cut.anchor()),
        trust_config_ref: fixtures::public(91),
        observation_nonce: String::new(),
        identity_namespace: namespace(generation),
        account_id: "account-existing".into(),
        branch_id: "main".into(),
        reorg_epoch: DecimalU64(0),
        policy_generation: DecimalU64(generation),
        valid_from_tick: DecimalU64(tick),
        valid_until_tick: DecimalU64(tick + 16),
    }
}

fn send(service: &FormalLiveService, request: &Request) -> HttpReply {
    service.handle(
        "POST",
        FORMAL_PARTICIPANT_PATH,
        &serde_json::to_vec(request).unwrap(),
    )
}

fn verify(
    service: &FormalLiveService,
    cut: &FormalReadPublication,
    request: &Request,
    response: &Reply,
) -> Result<Observation, String> {
    let verifier =
        FormalReadVerifier::new(&service.trust.initial_trust, cut.anchor().clone()).unwrap();
    verify_at_publication(verifier, cut, request, response, &fixtures::public(91))
}

fn checked(service: &FormalLiveService, cut: &FormalReadPublication, request: &Request) -> Reply {
    let response = send(service, request);
    assert_eq!(response.status, 200);
    let reply: Reply = serde_json::from_slice(&response.body).unwrap();
    assert_eq!(
        verify(service, cut, request, &reply).unwrap(),
        reply.payload.observation
    );
    reply
}

fn setup(
    world: World,
    trust: FormalReadTrustConfigV1,
    anchor: VerifiedFormalReadAnchorV1,
) -> (FormalLiveService, FormalReadPublication) {
    let history = Arc::new(CurrentOnlyResolver::new(world.clone(), anchor.clone()));
    let node = live_node(&anchor.head().record().world.world_id);
    let (service, _, _) = live_service(
        world.clone(),
        anchor.clone(),
        trust,
        history,
        node,
        published(world.clone(), anchor.clone()),
    );
    (service, FormalReadPublication::new(anchor, world).unwrap())
}

fn policy(cut: &FormalReadPublication, issuer: &str) -> Request {
    Request::policy(
        read_request(cut.anchor(), issuer, None),
        ParticipantPolicyRequestV1 {
            contract_version: WORLD_SERVICE_CONTRACT_VERSION,
            expected_world: identity(cut.anchor()),
            trust_config_ref: fixtures::public(91),
            observation_nonce: String::new(),
        },
        issuer,
    )
    .unwrap()
}

#[test]
fn formal_governed_absence_is_not_ordinary_or_an_approval() {
    let (world, trust, anchor) = governed(false);
    let (service, cut) = setup(world, trust, anchor);
    let issuer = fixtures::h(71);
    let read = read_request(cut.anchor(), &issuer, None);
    let q = query(&cut, 1);
    let policy = policy(&cut, &issuer);
    assert!(
        matches!(checked(&service, &cut, &policy).payload.observation,
        Observation::Policy(value) if value["available"] == true)
    );
    let binding = Request::binding(read.clone(), q.clone(), &issuer).unwrap();
    assert!(
        matches!(checked(&service, &cut, &binding).payload.observation,
        Observation::Binding(value) if value.state == ParticipantBindingStateV1::Unknown)
    );
    let slot = Request::slot(read.clone(), q.clone(), &issuer).unwrap();
    assert!(matches!(checked(&service, &cut, &slot).payload.observation,
        Observation::Slot(value) if value.state == ParticipantSlotStateV1::Vacant));

    let mut drift = q.clone();
    drift.reorg_epoch.0 += 1;
    assert_eq!(
        send(
            &service,
            &Request::slot(read.clone(), drift, &issuer).unwrap()
        )
        .status,
        503
    );
    let mut wrong_branch = q.clone();
    wrong_branch.branch_id = "other".into();
    assert_eq!(
        send(
            &service,
            &Request::slot(read, wrong_branch, &issuer).unwrap()
        )
        .status,
        503
    );
    let old = sign_read_request(PARTICIPANT_SLOT_PATH, q, &issuer).unwrap();
    let bytes = serde_json::to_vec(&old).unwrap();
    assert_eq!(
        service.handle("POST", PARTICIPANT_SLOT_PATH, &bytes).status,
        404
    );
    assert_eq!(
        service
            .handle("POST", FORMAL_PARTICIPANT_PATH, &bytes)
            .status,
        400
    );
    stop_test_node(&service.runtime);
}

#[test]
fn restored_closed_policy_preserves_owner_and_rejects_signed_false_vacancy() {
    let (world, trust, anchor) = governed(true);
    let (service, cut) = setup(world, trust, anchor);
    let issuer = fixtures::h(73);
    let read = read_request(cut.anchor(), &issuer, None);
    let q = query(&cut, 2);
    let old = policy(&cut, &fixtures::h(71));
    assert_eq!(send(&service, &old).status, 503);
    let current = policy(&cut, &issuer);
    assert!(
        matches!(checked(&service, &cut, &current).payload.observation,
        Observation::Policy(value) if value["available"] == false)
    );
    let mut other = q.clone();
    other.account_id = "no-binding".into();
    assert_eq!(
        send(
            &service,
            &Request::slot(read.clone(), other, &issuer).unwrap()
        )
        .status,
        503
    );

    let request = Request::slot(read, q, &issuer).unwrap();
    let actual = checked(&service, &cut, &request);
    let mut payload = actual.payload;
    let Observation::Slot(slot) = &mut payload.observation else {
        panic!("missing slot")
    };
    assert!(
        matches!(&slot.state, ParticipantSlotStateV1::Bound { owner_key_digest, .. }
        if owner_key_digest == &participant_owner_key_digest(&fixtures::public(72)).unwrap())
    );
    // A real service signature and a valid public inclusion cannot authenticate
    // an invented private fact. The independent publication must disagree.
    slot.state = ParticipantSlotStateV1::Vacant;
    payload.validate_observation(&request).unwrap();
    let forged = authority::sign_service_response(
        FORMAL_PARTICIPANT_PATH,
        actual.request_digest,
        payload,
        &fixtures::h(91),
    )
    .unwrap();
    assert!(verify(&service, &cut, &request, &forged).is_err());
    stop_test_node(&service.runtime);
}

#[test]
fn no_policy_stale_origin_degradation_and_intermediate_cuts_fail_closed() {
    let (world, trust, anchor) = fixture_trust();
    let (service, cut) = setup(world, trust, anchor);
    let issuer = fixtures::h(71);
    assert_eq!(send(&service, &policy(&cut, &issuer)).status, 503);
    stop_test_node(&service.runtime);

    let (world, trust, anchor) = governed(false);
    let (service, cut) = setup(world, trust, anchor);
    let query = policy(&cut, &issuer);
    let mut original = query.read.request.clone();
    original.formal_anchor.as_mut().unwrap().record_id = fixtures::h(110);
    let stale_read = sign_read_request(VIEW_PATH, original, &issuer).unwrap();
    let oasis7_client_api::world_service::participant_discovery::FormalParticipantQueryV1::Policy(
        signed,
    ) = &query.query
    else {
        panic!("missing policy")
    };
    let stale = Request::policy(stale_read, signed.request.clone(), &issuer).unwrap();
    assert_eq!(send(&service, &stale).status, 503);

    *service.state.last_error.lock().unwrap() = Some("degraded".into());
    assert_eq!(send(&service, &query).status, 503);
    *service.state.last_error.lock().unwrap() = None;
    service
        .require_current_participant_cut(cut.anchor())
        .unwrap();
    let (next, next_anchor, _) =
        fixtures::actual_world_successor_fixture(cut.anchor(), cut.world().clone());
    service.published.publish(next, next_anchor).unwrap();
    assert!(
        service
            .require_current_participant_cut(cut.anchor())
            .is_err()
    );
    assert_eq!(send(&service, &query).status, 503);
    stop_test_node(&service.runtime);
}

#[test]
fn a_pinned_world_reader_does_not_block_publication_or_restore_a_retired_cut() {
    let (world, _, anchor) = fixture_trust();
    let state = published(world.clone(), anchor.clone());
    let (world, successor, _) = fixtures::actual_world_successor_fixture(&anchor, world);
    let expected = successor.head().record().position;
    let pinned = state.pin().unwrap();
    let copying = pinned.lock().unwrap();
    assert!(state.current.try_lock().is_ok());
    std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let publisher = state.clone();
        scope.spawn(move || tx.send(publisher.publish(world, successor)).unwrap());
        let published = rx.recv_timeout(Duration::from_secs(10));
        drop(copying);
        published.unwrap().unwrap();
    });
    assert!(!Arc::ptr_eq(&pinned, &state.pin().unwrap()));
    state
        .observe(|cut| {
            assert!(state.current.try_lock().is_err());
            assert_eq!(cut.anchor.head().record().position, expected);
            Ok(())
        })
        .unwrap();
    assert_eq!(
        state.current().unwrap().anchor.head().record().position,
        expected
    );
}

#[path = "formal_live_participant_issuer_tests.rs"]
mod qualification;

#[path = "formal_live_participant_owner_tests.rs"]
mod owner_reads;
