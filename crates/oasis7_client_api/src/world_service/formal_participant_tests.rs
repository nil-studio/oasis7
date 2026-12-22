use super::*;
use crate::world_service::{
    FormalReadAnchorRefV1, WORLD_SERVICE_CONTRACT_VERSION,
    participant_discovery::{PARTICIPANT_BINDING_PATH, PARTICIPANT_SLOT_PATH},
};
use oasis7_agent_api::game::{DecimalU64, GameIdentityNamespaceV1};

fn issuer() -> String {
    "04".repeat(32)
}
fn pin() -> String {
    "09".repeat(32)
}
fn world() -> WorldIdentity {
    WorldIdentity {
        world_id: "world".into(),
        genesis_digest: "genesis".into(),
    }
}
fn read(position: u64) -> SignedReadRequest<ReadWorldViewRequest> {
    sign_read_request(
        VIEW_PATH,
        ReadWorldViewRequest {
            observation_nonce: Some("01".repeat(32)),
            formal_anchor: Some(FormalReadAnchorRefV1 {
                position,
                record_id: "02".repeat(32),
                active_authority_id: "03".repeat(32),
            }),
            contract_version: WORLD_SERVICE_CONTRACT_VERSION,
            world: world(),
            scope_id: "public".into(),
            min_commit: None,
            fixed_commit: None,
            deadline_unix_ms: None,
        },
        &issuer(),
    )
    .unwrap()
}
fn query() -> ParticipantBindingRequestV1 {
    ParticipantBindingRequestV1 {
        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
        expected_world: world(),
        trust_config_ref: pin(),
        observation_nonce: String::new(),
        identity_namespace: GameIdentityNamespaceV1 {
            service_id: "service".into(),
            environment_id: "test".into(),
            instance_epoch: DecimalU64(2),
        },
        account_id: "account".into(),
        branch_id: "main".into(),
        reorg_epoch: DecimalU64(4),
        policy_generation: DecimalU64(5),
        valid_from_tick: DecimalU64(100),
        valid_until_tick: DecimalU64(116),
    }
}

#[test]
fn all_formal_queries_round_trip_and_bind_the_entire_signed_public_read() {
    let q = ParticipantPolicyRequestV1 {
        expected_world: world(),
        trust_config_ref: pin(),
        observation_nonce: String::new(),
        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
    };
    for request in [
        FormalParticipantRequestV1::policy(read(11), q, &issuer()).unwrap(),
        FormalParticipantRequestV1::binding(read(11), query(), &issuer()).unwrap(),
        FormalParticipantRequestV1::slot(read(11), query(), &issuer()).unwrap(),
    ] {
        let wire = serde_json::to_vec(&request).unwrap();
        let mut parsed: FormalParticipantRequestV1 = serde_json::from_slice(&wire).unwrap();
        assert_eq!(parsed, request);
        parsed.verify(&world(), &pin()).unwrap();
        assert_formal_participant_err(
            parsed.verify(&world(), &"08".repeat(32)),
            "parsed.verify(&world(), &\"08\".repeat(32))",
        );
        let mut other = world();
        other.genesis_digest = "another".into();
        assert_formal_participant_err(
            parsed.verify(&other, &pin()),
            "parsed.verify(&other, &pin())",
        );
        // Same reader, nonce and world, but another validly signed anchor.
        parsed.read = read(12);
        assert_formal_participant_err(
            parsed.verify(&world(), &pin()),
            "parsed.verify(&world(), &pin())",
        );
        let mut extra = serde_json::to_value(&request).unwrap();
        extra["fallback"] = serde_json::json!(true);
        assert_formal_participant_err(
            serde_json::from_value::<FormalParticipantRequestV1>(extra),
            "serde_json::from_value::<FormalParticipantRequestV1>(extra)",
        );
    }
}

#[test]
fn formal_binding_is_not_an_ordinary_or_slot_signature() {
    let mut request = FormalParticipantRequestV1::binding(read(1), query(), &issuer()).unwrap();
    let FormalParticipantQueryV1::Binding(original) = request.query.clone() else {
        panic!()
    };
    for domain in [PARTICIPANT_SLOT_PATH, PARTICIPANT_BINDING_PATH] {
        assert_formal_participant_err(
            verify_owner_signature_strict(
                domain,
                &original.request,
                &original.subject_public_key,
                &original.signature_hex,
            ),
            "verify_owner_signature_strict( domain, &original.request, &original.subj",
        );
        let ordinary = sign_read_request(domain, original.request.clone(), &issuer()).unwrap();
        request.query = FormalParticipantQueryV1::Binding(ordinary);
        assert_formal_participant_err(
            request.verify(&world(), &pin()),
            "request.verify(&world(), &pin())",
        );
    }
    request.query = FormalParticipantQueryV1::Slot(original);
    assert_formal_participant_err(
        request.verify(&world(), &pin()),
        "request.verify(&world(), &pin())",
    );
}

#[test]
fn refuses_cross_reader_unanchored_or_ineligible_observations() {
    let make = |r| FormalParticipantRequestV1::slot(r, query(), &issuer());
    let mut r = read(2).request;
    r.formal_anchor = None;
    assert_formal_participant_err(
        make(sign_read_request(VIEW_PATH, r, &issuer()).unwrap()),
        "make(sign_read_request(VIEW_PATH, r, &issuer()).unwrap())",
    );
    let mut r = read(2).request;
    r.scope_id = "agent:private".into();
    assert_formal_participant_err(
        make(sign_read_request(VIEW_PATH, r, &issuer()).unwrap()),
        "make(sign_read_request(VIEW_PATH, r, &issuer()).unwrap())",
    );
    let mut r = read(2).request;
    r.observation_nonce = None;
    assert_formal_participant_err(
        make(sign_read_request(VIEW_PATH, r, &issuer()).unwrap()),
        "make(sign_read_request(VIEW_PATH, r, &issuer()).unwrap())",
    );
    let mut r = read(2);
    r.signature_hex = "00".repeat(64);
    assert_formal_participant_err(make(r), "make(r)");
    assert_formal_participant_err(
        FormalParticipantRequestV1::slot(read(2), query(), &"05".repeat(32)),
        "FormalParticipantRequestV1::slot(read(2), query(), &\"05\".repeat(32))",
    );
    let mut q = query();
    q.valid_until_tick.0 += 1;
    assert_formal_participant_err(
        FormalParticipantRequestV1::binding(read(2), q, &issuer()),
        "FormalParticipantRequestV1::binding(read(2), q, &issuer())",
    );
    let mut request = make(read(2)).unwrap();
    let FormalParticipantQueryV1::Slot(ref mut signed) = request.query else {
        panic!()
    };
    signed.request.account_id = "another".into();
    assert_formal_participant_err(
        request.verify(&world(), &pin()),
        "request.verify(&world(), &pin())",
    );
}

fn view(request: &FormalParticipantRequestV1) -> ReadWorldViewResponse<()> {
    use crate::world_service::{
        CommitRef, EventCursor, ExecutionBinding, FormalProjectionAudienceV1,
        FormalProjectionInclusionV1, FormalReadProfileV1, FormalReadSidecarV1, ProjectionVersion,
    };
    let commit = CommitRef {
        world: world(),
        position: 11,
        execution_block_hash: "block".into(),
        state_root_ref: "root".into(),
        binding: ExecutionBinding {
            provider_world_id: "world".into(),
            branch_id: "main".into(),
            reorg_generation: 4,
            finality_ref: "finality".into(),
            governing_manifest_ref: "manifest".into(),
            authority_generation: 1,
            permission_generation: 1,
        },
    };
    ReadWorldViewResponse {
        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
        formal_profile: Some(FormalReadProfileV1::controlled()),
        formal_proof: Some(FormalReadSidecarV1 {
            schema_version: 1,
            profile: FormalReadProfileV1::controlled(),
            anchor: request.read.request.formal_anchor.clone().unwrap(),
            history_cbor_hex: "80".into(),
            projection: FormalProjectionInclusionV1 {
                schema_version: 1,
                audience: FormalProjectionAudienceV1 {
                    scope_id: "public".into(),
                    reader_public_key: None,
                },
                leaf_index: 0,
                leaf_count: 1,
                siblings: vec![],
            },
        }),
        execution_evidence_scope: None,
        logical_tick: 101,
        version: ProjectionVersion {
            commit: commit.clone(),
            projection_revision: "revision".into(),
            visibility_scope: "public".into(),
        },
        continuation: EventCursor {
            stream_id: "stream".into(),
            era: 1,
            sequence: 1,
            scope_id: "public".into(),
            commit,
        },
        view: (),
    }
}

#[test]
fn signed_request_and_response_must_select_the_same_branch_and_kind() {
    use crate::world_service::participant_discovery::ParticipantSlotStateV1;
    let request = FormalParticipantRequestV1::slot(read(11), query(), &issuer()).unwrap();
    let FormalParticipantQueryV1::Slot(q) = &request.query else {
        panic!()
    };
    let slot =
        ParticipantSlotResponseV1::from_pin(q, DecimalU64(101), ParticipantSlotStateV1::Vacant)
            .unwrap();
    let reply = FormalParticipantResponseV1 {
        view: view(&request),
        observation: FormalParticipantObservationV1::Slot(slot),
    };
    // This only checks correlation. A fabricated public proof must still be
    // rejected by the independent World verifier.
    reply.validate_observation(&request).unwrap();
    let binding = FormalParticipantRequestV1::binding(read(11), query(), &issuer()).unwrap();
    assert_formal_participant_err(
        reply.validate_observation(&binding),
        "reply.validate_observation(&binding)",
    );
    let mut stale = reply.clone();
    stale.view.logical_tick += 1;
    assert_formal_participant_err(
        stale.validate_observation(&request),
        "stale.validate_observation(&request)",
    );
    let mut stale = reply.clone();
    stale.view.version.commit.binding.reorg_generation += 1;
    stale.view.continuation.commit = stale.view.version.commit.clone();
    assert_formal_participant_err(
        stale.validate_observation(&request),
        "stale.validate_observation(&request)",
    );
    let mut stale = reply.clone();
    stale.view.formal_proof = None;
    assert_formal_participant_err(
        stale.validate_observation(&request),
        "stale.validate_observation(&request)",
    );
    let mut stale = reply;
    stale.view.formal_proof.as_mut().unwrap().anchor.position += 1;
    assert_formal_participant_err(
        stale.validate_observation(&request),
        "stale.validate_observation(&request)",
    );
}

#[test]
fn rejects_fixed_or_minimum_reads_even_with_an_authentic_signature() {
    let request = FormalParticipantRequestV1::binding(read(11), query(), &issuer()).unwrap();
    for fixed in [true, false] {
        let mut r = request.read.request.clone();
        let commit = view(&request).version.commit;
        if fixed {
            r.fixed_commit = Some(commit);
        } else {
            r.min_commit = Some(commit);
        }
        r.validate_formal_shape().unwrap();
        let signed = sign_read_request(VIEW_PATH, r, &issuer()).unwrap();
        assert_formal_participant_err(
            FormalParticipantRequestV1::binding(signed, query(), &issuer()),
            "FormalParticipantRequestV1::binding(signed, query(), &issuer())",
        );
    }
}

#[allow(dead_code)]
fn assert_formal_participant_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected formal participant rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}
