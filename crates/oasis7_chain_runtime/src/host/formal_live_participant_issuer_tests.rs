use super::*;
use oasis7_client_api::world_service::participant_discovery::formal_issuer::{
    OriginalV1, PIN_PATH, PinRequestV1, PublicationV1, QUALIFY_PATH, QualificationV1, SEAL_PATH,
    SealV1, read_nonce, verify_reply,
};
use oasis7_world_service::formal_read::FormalReadStepV1;

struct Successor {
    prior: CurrentOnlyResolver,
    next: VerifiedFormalReadAnchorV1,
    history: FormalReadHistoryV1,
}
impl FormalLiveHistoryResolver for Successor {
    fn origin_publication(
        &self,
        q: &FormalReadAnchorRefV1,
    ) -> FormalReadResult<FormalReadPublication> {
        self.prior.origin_publication(q)
    }
    fn fixed_publication(&self, q: &CommitRef) -> FormalReadResult<FormalReadPublication> {
        self.prior.fixed_publication(q)
    }
    fn forward_publication(
        &self,
        _: &VerifiedFormalReadAnchorV1,
        _: &VerifiedFormalReadAnchorV1,
        _: usize,
    ) -> FormalReadResult<FormalReadPublication> {
        panic!("single-step history needs no intermediate publication")
    }
    fn history_page(
        &self,
        from: &VerifiedFormalReadAnchorV1,
        to: &VerifiedFormalReadAnchorV1,
        max: usize,
    ) -> FormalReadResult<FormalReadHistoryV1> {
        assert!(same_anchor(from, &self.prior.anchor)? && same_anchor(to, &self.next)?);
        assert!(max <= MAX_FORMAL_HISTORY_STEPS);
        Ok(self.history.clone())
    }
}

fn post<Q: Serialize>(service: &FormalLiveService, path: &str, request: &Q) -> HttpReply {
    service.handle("POST", path, &serde_json::to_vec(request).unwrap())
}

fn verified<Q: Serialize, T: Serialize + DeserializeOwned>(
    service: &FormalLiveService,
    path: &str,
    request: &Q,
) -> SignedServiceResponse<T> {
    let reply = post(service, path, request);
    assert_eq!(reply.status, 200, "{path}");
    let signed = serde_json::from_slice(&reply.body).unwrap();
    verify_reply(
        path,
        request,
        &signed,
        &hex::encode(service.signer.verifying_key().as_bytes()),
    )
    .unwrap();
    signed
}

fn pin_request(
    service: &FormalLiveService,
    issuer: u8,
    previous: Option<PublicationV1>,
) -> SignedReadRequest<PinRequestV1> {
    sign_read_request(
        PIN_PATH,
        PinRequestV1 {
            world: service.world.clone(),
            primary: fixtures::public(91),
            verifier: fixtures::public(92),
            origin_digest: service.trust.checkpoint_digest.clone(),
            nonce: fixtures::h(39),
            previous,
        },
        &fixtures::h(issuer),
    )
    .unwrap()
}

fn slot(
    primary: &FormalLiveService,
    verifier: &FormalLiveService,
    cut: &FormalReadPublication,
    issuer: u8,
    generation: u64,
) -> QualificationV1 {
    let challenge = pin_request(verifier, issuer, None);
    let publication = verified::<_, PublicationV1>(verifier, PIN_PATH, &challenge);
    let key = fixtures::h(issuer);
    let mut read = read_request(cut.anchor(), &key, None).request;
    read.observation_nonce = Some(read_nonce(&publication).unwrap());
    let read = sign_read_request(VIEW_PATH, read, &key).unwrap();
    let request = Request::slot(read, query(cut, generation), &key).unwrap();
    let original = OriginalV1 {
        challenge,
        publication,
        request,
    };
    let seal = verified::<_, SealV1>(primary, SEAL_PATH, &original);
    QualificationV1 { original, seal }
}

#[test]
fn issuer_pins_the_external_origin_but_qualifies_the_current_successor() {
    let (before, trust, origin) = governed(false);
    let (next, anchor, proof) = fixtures::actual_world_successor_fixture(&origin, before.clone());
    let resolver = Arc::new(Successor {
        prior: CurrentOnlyResolver::new(before, origin),
        next: anchor.clone(),
        history: FormalReadHistoryV1 {
            schema_version: 1,
            steps: vec![FormalReadStepV1::Commit(Box::new(proof))],
        },
    });
    let (primary, cut) = setup(next.clone(), trust.clone(), anchor.clone());
    let (mut verifier, _) = setup(next, trust, anchor);
    verifier.signer = fixtures::key(92);
    verifier.history = resolver;
    let q = slot(&primary, &verifier, &cut, 71, 1);
    assert!(
        matches!(&q.seal.payload.observation,Observation::Slot(value) if value.state==ParticipantSlotStateV1::Vacant)
    );
    let receipt = verified::<_, PublicationV1>(&verifier, QUALIFY_PATH, &q);
    assert_eq!(receipt.payload, q.original.publication.payload);
    assert_ne!(
        receipt.payload.checkpoint_digest,
        verifier.trust.checkpoint_digest
    );
    assert_eq!(
        receipt.payload.checkpoint_digest,
        cut.anchor().checkpoint().digest().unwrap()
    );
    // An exact durable resume does not need to read a pruned prefix.
    let resume = pin_request(&verifier, 71, Some(receipt.payload.clone()));
    assert_eq!(
        verified::<_, PublicationV1>(&verifier, PIN_PATH, &resume).payload,
        receipt.payload
    );
    let mut fork = receipt.payload;
    fork.authority_context = fixtures::h(101);
    assert_eq!(
        post(&verifier, PIN_PATH, &pin_request(&verifier, 71, Some(fork))).status,
        503
    );
    assert_eq!(post(&primary, QUALIFY_PATH, &q).status, 503);
    let (later, later_anchor, _) =
        fixtures::actual_world_successor_fixture(cut.anchor(), cut.world().clone());
    verifier.published.publish(later, later_anchor).unwrap();
    assert_eq!(post(&verifier, QUALIFY_PATH, &q).status, 503);
    stop_test_node(&primary.runtime);
    stop_test_node(&verifier.runtime);
}

#[test]
fn even_a_correctly_signed_false_vacancy_cannot_obtain_the_second_receipt() {
    let (world, trust, anchor) = governed(true);
    let (primary, cut) = setup(world.clone(), trust.clone(), anchor.clone());
    let (mut verifier, _) = setup(world, trust, anchor);
    verifier.signer = fixtures::key(92);
    let mut q = slot(&primary, &verifier, &cut, 73, 2);
    verified::<_, PublicationV1>(&verifier, QUALIFY_PATH, &q);
    let fake = &mut q.seal.payload.observation;
    let Observation::Slot(value) = fake else {
        panic!("missing slot")
    };
    assert!(matches!(value.state, ParticipantSlotStateV1::Bound { .. }));
    value.state = ParticipantSlotStateV1::Vacant;
    let req = &q.original.request;
    let raw = FormalParticipantResponseV1 {
        view: cut
            .view_at_own_anchor(&req.read.request, &req.read.subject_public_key)
            .unwrap(),
        observation: fake.clone(),
    };
    raw.validate_observation(req).unwrap();
    q.seal.payload.response_signature = authority::sign_service_response(
        FORMAL_PARTICIPANT_PATH,
        authority::request_digest(FORMAL_PARTICIPANT_PATH, req).unwrap(),
        raw,
        &fixtures::h(91),
    )
    .unwrap()
    .signature_hex;
    q.seal = authority::sign_service_response(
        SEAL_PATH,
        authority::request_digest(SEAL_PATH, &q.original).unwrap(),
        q.seal.payload,
        &fixtures::h(91),
    )
    .unwrap();
    verify_reply(SEAL_PATH, &q.original, &q.seal, &fixtures::public(91)).unwrap();
    assert_eq!(post(&verifier, QUALIFY_PATH, &q).status, 503);
    stop_test_node(&primary.runtime);
    stop_test_node(&verifier.runtime);
}

#[test]
fn registration_lookup_requires_both_the_binding_and_the_formal_business_proof() {
    // Direct dispatch bypasses the HTTP worker. Exercise the full proof
    // path with that worker's real stack budget, including the unbound case.
    std::thread::Builder::new()
        .stack_size(FORMAL_HTTP_THREAD_STACK_BYTES)
        .spawn(check_registration_lookup_proof)
        .expect("spawn formal registration lookup worker")
        .join()
        .expect("formal registration lookup worker panicked");
}

fn check_registration_lookup_proof() {
    use oasis7_client_api::world_service::participant_discovery::formal_issuer::{
        REGISTRATION_LOOKUP_PATH, RegistrationLookupV1,
    };
    use oasis7_client_api::world_service_wire::{
        AuthenticatedLookup as Lookup, WorldServicePayloadV1 as Payload,
    };
    for bound in [false, true] {
        let (world, trust, anchor) = governed(bound);
        let (service, cut) = setup(world, trust, anchor);
        let id = identity(cut.anchor());
        let key = fixtures::h(72);
        let r = GameParticipantRegisterV1 {
            api_rev: 1,
            client_operation_id: "register-existing".into(),
            identity_namespace: namespace(1),
            account_id: "account-existing".into(),
            world_id: id.world_id.clone(),
            genesis_digest: id.genesis_digest.clone(),
            owner_public_key: fixtures::public(72),
            owner_key_version: DecimalU64(1),
        };
        let grant = GameParticipantAdmissionV1 {
            api_rev: 1,
            business_digest: oasis7_world_service::participant::business_digest(&r).unwrap(),
            identity_namespace: namespace(1),
            account_id: r.account_id.clone(),
            world_id: r.world_id.clone(),
            genesis_digest: r.genesis_digest.clone(),
            owner_public_key: r.owner_public_key.clone(),
            branch_id: "main".into(),
            reorg_epoch: DecimalU64(0),
            policy_generation: DecimalU64(1),
            valid_from_tick: DecimalU64(0),
            valid_until_tick: DecimalU64(16),
        };
        let account = oasis7_world_service::participant::account_key(&r).unwrap();
        let agent = cut
            .world()
            .capability_revocation_state()
            .participants
            .bindings
            .get(&account)
            .map(|b| b.agent_id.clone());
        assert_eq!(agent.is_some(), bound);
        let original = Payload::GameParticipantRegister {
            owner: sign_read_request(GAME_PARTICIPANT_REGISTER_DOMAIN, r, &key).unwrap(),
            admission: sign_read_request(
                GAME_PARTICIPANT_ADMISSION_DOMAIN,
                grant,
                &fixtures::h(71),
            )
            .unwrap(),
        };
        let correlation =
            oasis7_client_api::world_service_correlation::derive_correlation(id.clone(), &original)
                .unwrap();
        let mut read = read_request(cut.anchor(), &key, None).request;
        read.scope_id = format!("agent:{}", agent.unwrap_or_else(|| "unbound".into()));
        read.observation_nonce = Some(fixtures::h(44));
        read.deadline_unix_ms = None;
        let mut q = RegistrationLookupV1 {
            schema_version: 1,
            publication: PublicationV1 {
                anchor: read.formal_anchor.clone().unwrap(),
                checkpoint_digest: cut.anchor().checkpoint().digest().unwrap(),
                authority_context: cut.anchor().authority().context_digest().unwrap(),
            },
            read: sign_read_request(VIEW_PATH, read, &key).unwrap(),
            lookup: Lookup {
                request: LookupIntentRequest {
                    contract_version: 1,
                    key: correlation.key.clone(),
                },
                original,
            },
        };
        assert_eq!(q.verify(&id).unwrap(), correlation);
        // A manually populated registry does not manufacture a committed
        // business proof for the original. No fallback to a binding receipt.
        assert_eq!(post(&service, REGISTRATION_LOOKUP_PATH, &q).status, 503);
        q.lookup.request.key.request_id_or_nonce.push('x');
        assert!(q.verify(&id).is_err());
        assert_eq!(post(&service, REGISTRATION_LOOKUP_PATH, &q).status, 503);
        stop_test_node(&service.runtime);
    }
}

#[test]
fn owner_lookup_requires_current_scope_and_proof_of_the_exact_original() {
    std::thread::Builder::new()
        .stack_size(FORMAL_HTTP_THREAD_STACK_BYTES)
        .spawn(check_owner_lookup)
        .expect("spawn formal owner lookup worker")
        .join()
        .expect("formal owner lookup worker panicked");
}

fn check_owner_lookup() {
    use oasis7_agent_api::game::{GAME_GOAL_PUBLISH_DOMAIN, GameGoalPublishV1};
    use oasis7_client_api::world_service::participant_discovery::formal_issuer::{
        OWNER_LOOKUP_PATH, OwnerLookupV1, REGISTRATION_LOOKUP_PATH,
    };
    use oasis7_client_api::world_service_wire::{
        AuthenticatedLookup as Lookup, WorldServicePayloadV1 as Payload,
    };
    let (world, trust, anchor) = governed(true);
    let id = identity(&anchor);
    let key = fixtures::h(72);
    let account = oasis7_world_service::participant::account_key(&original(&id)).unwrap();
    let agent = world.capability_revocation_state().participants.bindings[&account]
        .agent_id
        .clone();
    let owner = agent_chat::owner_view(&world, &agent).unwrap().unwrap();
    let task = GameTaskCreateV1 {
        api_rev: 1,
        client_operation_id: "browser-task-1".into(),
        world_id: id.world_id.clone(),
        genesis_digest: id.genesis_digest.clone(),
        branch_id: owner.canonical_authority.branch_id,
        reorg_epoch: DecimalU64(owner.reorg_epoch),
        agent_id: agent.clone(),
        owner_binding: owner.player_id,
        owner_generation: DecimalU64(owner.canonical_authority.agent_identity_generation),
    };
    let payload =
        Payload::GameTaskCreate(sign_read_request(GAME_TASK_CREATE_DOMAIN, task, &key).unwrap());
    let correlation =
        oasis7_client_api::world_service_correlation::derive_correlation(id.clone(), &payload)
            .unwrap();
    let mut read = read_request(&anchor, &key, None).request;
    read.scope_id = format!("agent:{agent}");
    let query = OwnerLookupV1 {
        schema_version: 1,
        publication: PublicationV1 {
            anchor: read.formal_anchor.clone().unwrap(),
            checkpoint_digest: anchor.checkpoint().digest().unwrap(),
            authority_context: anchor.authority().context_digest().unwrap(),
        },
        read: sign_read_request(VIEW_PATH, read, &key).unwrap(),
        lookup: Lookup {
            request: LookupIntentRequest {
                contract_version: 1,
                key: correlation.key.clone(),
            },
            original: payload,
        },
    };
    assert_eq!(query.verify(&id).unwrap(), correlation);
    let history = Arc::new(CurrentOnlyResolver::new(world.clone(), anchor.clone()));
    let (service, _, _) = live_service(
        world.clone(),
        anchor.clone(),
        trust,
        history.clone(),
        live_node(&id.world_id),
        published(world, anchor),
    );
    // The resolver sees the exact authorized World but has no proof. Neither
    // the role nor an existing task can substitute for the terminal receipt.
    assert_eq!(post(&service, OWNER_LOOKUP_PATH, &query).status, 503);
    assert_eq!(history.business_reads.load(Ordering::SeqCst), 1);
    assert_eq!(post(&service, REGISTRATION_LOOKUP_PATH, &query).status, 503);
    for variant in 0..8 {
        let mut q = query.clone();
        match variant {
            0 => q.lookup.request.key.request_id_or_nonce.push('x'),
            1 => q.publication.checkpoint_digest = fixtures::h(53),
            2 => q.publication.authority_context = fixtures::h(54),
            3 => q.publication.anchor.position += 1,
            4 => q.read = sign_read_request(VIEW_PATH, q.read.request, &fixtures::h(74)).unwrap(),
            5 => {
                q.read.request.scope_id = "agent:other".into();
                q.read = sign_read_request(VIEW_PATH, q.read.request, &key).unwrap();
            }
            6 => q.read.signature_hex = "00".repeat(64),
            _ => {
                let Payload::GameTaskCreate(s) = &mut q.lookup.original else {
                    unreachable!()
                };
                s.request.owner_generation.0 += 1;
                *s = sign_read_request(GAME_TASK_CREATE_DOMAIN, s.request.clone(), &key).unwrap();
                // Same lookup key and valid signature, different generation.
                assert!(q.verify(&id).is_ok());
            }
        }
        assert_eq!(post(&service, OWNER_LOOKUP_PATH, &q).status, 503);
        assert_eq!(history.business_reads.load(Ordering::SeqCst), 1);
    }
    let Payload::GameTaskCreate(task) = &query.lookup.original else {
        unreachable!()
    };
    let task = &task.request;
    let goal = GameGoalPublishV1 {
        api_rev: 1,
        world_id: task.world_id.clone(),
        genesis_digest: task.genesis_digest.clone(),
        task_id: "browser-task".into(),
        agent_id: task.agent_id.clone(),
        owner_public_key: owner.public_key,
        owner_binding: task.owner_binding.clone(),
        owner_generation: task.owner_generation,
        branch_id: task.branch_id.clone(),
        reorg_epoch: task.reorg_epoch,
        expected_task_revision: DecimalU64(1),
        expected_latest_goal_revision: DecimalU64(0),
        goal_revision: DecimalU64(1),
        client_operation_id: "browser-goal-1".into(),
        prepare_operation_id: "browser-prepare-1".into(),
        goal_ref: fixtures::h(45),
    };
    let mut q = query;
    q.lookup.original =
        Payload::GameGoalPublish(sign_read_request(GAME_GOAL_PUBLISH_DOMAIN, goal, &key).unwrap());
    assert!(q.verify(&id).is_err());
    q.lookup.request.key = oasis7_client_api::world_service_correlation::derive_correlation(
        id.clone(),
        &q.lookup.original,
    )
    .unwrap()
    .key;
    q.verify(&id).unwrap();
    assert_eq!(post(&service, OWNER_LOOKUP_PATH, &q).status, 503);
    assert_eq!(history.business_reads.load(Ordering::SeqCst), 2);
    stop_test_node(&service.runtime);
}
