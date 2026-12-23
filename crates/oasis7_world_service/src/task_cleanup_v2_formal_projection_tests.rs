#[path = "task_cleanup_v2_formal_fixture.rs"]
mod formal_fixture;
#[test]
fn cleanup_v2_actual_closed_world_preserves_versioned_formal_publication() {
    let (world, request, _) = formal_fixture::fixture();
    assert!(
        crate::game_task::current_control(&world, "agent")
            .unwrap()
            .is_some()
    );
    let active_root = crate::formal_projection::commitments_for_world(&world)
        .unwrap()
        .root()
        .unwrap();
    let owner = request.subject_public_key.clone();
    let delegate = world.capability_revocation_state().agent_signer_delegations["agent"]
        .delegate_public_key
        .clone();
    let audiences = [
        oasis7_client_api::formal_projection::ProjectionAudienceV1::public(),
        oasis7_client_api::formal_projection::ProjectionAudienceV1::agent("agent", owner).unwrap(),
        oasis7_client_api::formal_projection::ProjectionAudienceV1::agent("agent", delegate)
            .unwrap(),
    ];
    let leaves = audiences
        .into_iter()
        .map(|audience| {
            let (agent, reader) = if audience.scope_id == "public" {
                (None, "")
            } else {
                (
                    Some("agent"),
                    audience.reader_public_key.as_deref().unwrap(),
                )
            };
            let projection =
                crate::projection::from_formal_committed_world(&world, agent, reader).unwrap();
            let leaf =
                oasis7_world_projection::codec::projection_leaf(&audience, &projection).unwrap();
            (audience, leaf)
        })
        .collect();
    assert_eq!(
        active_root,
        oasis7_client_api::formal_projection::ProjectionCommitmentsV1::from_leaves(leaves)
            .unwrap()
            .root()
            .unwrap()
    );
    let (mut world, _, active_anchor, _) =
        crate::formal_read_fixtures::actual_world_initial_fixture_from_world(
            world,
            crate::formal_read_fixtures::h(50),
        );
    crate::formal_read_service::FormalReadPublication::new(active_anchor.clone(), world.clone())
        .unwrap();
    // Actual Runtime private begun context: UTC is committed context data and
    // parent time is hash-bound by the existing local test qualification seam.
    let context = formal_fixture::begin(&mut world, 1000);
    world.apply_task_revoke_and_close_v2(&request).unwrap();
    world.finish_formal_administrative_tick(&context).unwrap();
    assert_task_cleanup_projection_err(
        &crate::game_task::current_control(&world, "agent"),
        "crate::game_task::current_control(&world, \"agent\")",
    );
    assert!(matches!(
        world.current_game_task_state_v2("agent").unwrap(),
        Some(oasis7_agent_api::game::GameTaskStateV2::Closed(_))
    ));
    // Target: do not make the formal writer impossible to commit simply
    // because the intentionally unsupported legacy task projection now errs.
    let terminal_root = crate::formal_projection::commitments_for_world(&world)
        .expect("versioned Closed formal commitment must remain constructible")
        .root()
        .unwrap();
    assert_ne!(terminal_root, active_root);
    let owner = request.subject_public_key.clone();
    let audience =
        oasis7_client_api::formal_projection::ProjectionAudienceV1::agent("agent", owner.clone())
            .unwrap();
    let Some(oasis7_agent_api::game::GameTaskStateV2::Closed(closed)) =
        world.current_game_task_state_v2("agent").unwrap()
    else {
        panic!("actual terminal state missing");
    };
    let typed = oasis7_client_api::formal_projection::ClosedTaskFormalProjectionV2 {
        api_revision: 2,
        closed,
    };
    typed.validate(&audience).unwrap();
    let proof = crate::formal_projection::commitments_for_world(&world)
        .unwrap()
        .inclusion(&audience)
        .unwrap();
    proof.verify(&audience, &typed, &terminal_root).unwrap();
    assert_task_cleanup_projection_err(
        &proof.verify(&audience, &(), &terminal_root),
        "proof.verify(&audience, &(), &terminal_root)",
    );
    assert_task_cleanup_projection_err(
        &crate::projection::from_formal_committed_world(&world, Some("agent"), &owner),
        "crate::projection::from_formal_committed_world(&world, Some(\"agent\"...",
    );
    let value = serde_json::to_value(&typed).unwrap();
    let restored: oasis7_client_api::formal_projection::ClosedTaskFormalProjectionV2 =
        serde_json::from_value(value.clone()).unwrap();
    assert_eq!(restored, typed);
    let mut extra = value;
    extra["unrecognized"] = serde_json::json!(true);
    assert_task_cleanup_projection_err(
        &serde_json::from_value::<oasis7_client_api::formal_projection::ClosedTaskFormalProjectionV2>(
            extra,
        ),
        "serde_json::from_value::<oasis7_client_api::formal_projection::Closed...",
    );
    let (closed, closed_anchor, _) =
        crate::formal_read_fixtures::actual_world_successor_fixture(&active_anchor, world);
    crate::formal_read_service::FormalReadPublication::new(closed_anchor, closed.clone()).unwrap();
    assert_task_cleanup_projection_err(
        &crate::game_task::current_control(&closed, "agent"),
        "crate::game_task::current_control(&closed, \"agent\")",
    );
}

#[test]
fn signed_cleanup_v2_requires_synchronized_canonical_cutover() {
    use crate::consensus_action_payload::{
        ConsensusActionPayloadBody, ConsensusActionPayloadEnvelope,
        decode_consensus_action_payload_envelope, encode_paid_canonical_consensus_payload_v1,
    };
    use oasis7_client_api::world_service::{WorldIdentity, task_cleanup_v2::TaskCleanupSubmitV2};
    use oasis7_wasm_abi::{CanonicalCborWorkV1, encode_canonical_cbor};

    let (_, original, _) = formal_fixture::fixture();
    let fence = &original.request.permitted_branches.exact_initial_active;
    let request = TaskCleanupSubmitV2 {
        api_revision: 2,
        expected_world: WorldIdentity {
            world_id: fence.world_id.clone(),
            genesis_digest: fence.genesis_digest.clone(),
        },
        original,
    };
    request.verify_owner_signature().unwrap();
    let original_digest = request.original_digest().unwrap();
    let old = crate::correlation::encode_cleanup_consensus_v2(&request).unwrap();
    let envelope = ConsensusActionPayloadEnvelope {
        version: 1,
        gameplay_submission_origin: None,
        auth: None,
        body: ConsensusActionPayloadBody::WorldCleanupV2 {
            request: request.clone(),
        },
    };
    assert_eq!(
        decode_consensus_action_payload_envelope(&old).unwrap(),
        envelope
    );

    use crate::consensus_action_payload::catalog_tests;
    let memory = catalog_tests::pool();
    let mut work = CanonicalCborWorkV1 {
        visits_remaining: 1_000_000,
        bytes_remaining: 16 << 20,
        max_depth: 64,
        max_map_keys: 256,
        max_key_bytes: 4096,
    };
    let paid = encode_paid_canonical_consensus_payload_v1(
        &envelope,
        &memory,
        &mut work,
        &mut || false,
        16 << 20,
    )
    .unwrap();
    catalog_tests::assert_refunds(&paid, &memory, &work, 16 << 20);
    let unified = crate::consensus_action_payload::decode_paid_consensus_catalog_v1(
        &paid,
        &memory,
        &mut work,
        &mut || false,
        16 << 20,
    )
    .unwrap();
    assert_eq!(unified.value(), &envelope);
    assert_eq!(
        memory.used(),
        paid.reserved_bytes() + unified.reserved_bytes()
    );
    drop(unified);
    assert_eq!(memory.used(), paid.reserved_bytes());
    let canonical = paid.as_slice();
    assert_eq!(
        canonical,
        encode_canonical_cbor(&envelope).unwrap().as_slice()
    );
    assert_eq!(memory.used(), paid.reserved_bytes());
    assert_ne!(old.as_slice(), canonical);
    assert_ne!(blake3::hash(&old), blake3::hash(canonical));
    let decoded: ConsensusActionPayloadEnvelope = serde_cbor::from_slice(canonical).unwrap();
    assert_eq!(decoded, envelope);
    assert_eq!(
        encode_canonical_cbor(&decoded).unwrap().as_slice(),
        canonical
    );
    let ConsensusActionPayloadBody::WorldCleanupV2 { request: decoded } = decoded.body else {
        panic!("expected full cleanup request");
    };
    decoded.verify_owner_signature().unwrap();
    assert_eq!(decoded.original, request.original);
    assert_eq!(decoded.original_digest().unwrap(), original_digest);

    // The current production decoder compares the exact legacy encoder
    // bytes for this signed catalog. Typed equivalence alone is not enough
    // to switch either producer or consumer independently.
    assert_task_cleanup_projection_err(
        &decode_consensus_action_payload_envelope(canonical),
        "decode_consensus_action_payload_envelope(canonical)",
    );
    assert_eq!(
        crate::correlation::encode_cleanup_consensus_v2(&request).unwrap(),
        old
    );
    drop(paid);
    assert_eq!(memory.used(), 0);
}

fn assert_task_cleanup_projection_err<T, E: std::fmt::Debug>(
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
