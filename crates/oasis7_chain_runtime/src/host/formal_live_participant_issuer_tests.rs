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
