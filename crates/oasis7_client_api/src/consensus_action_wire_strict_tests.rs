use super::*;
use oasis7_proto::memory_budget::MemoryClass;
use oasis7_wasm_abi::encode_canonical_cbor;

fn allowance() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100_000_000,
        bytes_remaining: 1 << 30,
        max_depth: 64,
        max_map_keys: 4096,
        max_key_bytes: 4096,
    }
}

fn action() -> Action {
    Action::MoveAgent {
        agent_id: "strict-runtime".into(),
        to: oasis7_agent_api::world_action::GeoPos::new(10, -20, 30),
    }
}

fn roundtrip(envelope: &RuntimePayloadProjectionV1) {
    let bytes = encode_canonical_cbor(envelope).unwrap();
    let pool = MemoryBudget::new(64 << 20, 0).unwrap();
    let raw = pool.reserve(bytes.len(), MemoryClass::Ordinary).unwrap();
    let value =
        decode_strict_runtime_envelope_v1(&bytes, &pool, &mut allowance(), &mut || false, 64 << 20)
            .unwrap();
    assert_eq!(value.value(), envelope);
    assert!(value.uses_budget(&pool));
    assert_eq!(pool.used(), bytes.len() + value.reserved_bytes());
    drop(value);
    assert_eq!(pool.used(), bytes.len());
    drop(raw);
    assert_eq!(pool.used(), 0);
}

fn reject(bytes: &[u8]) {
    let pool = MemoryBudget::new(64 << 20, 0).unwrap();
    let raw = pool.reserve(bytes.len(), MemoryClass::Ordinary).unwrap();
    assert!(matches!(
        decode_strict_runtime_envelope_v1(bytes, &pool, &mut allowance(), &mut || false, 64 << 20,),
        Err(DecodeError::Invalid | DecodeError::Verify)
    ));
    assert_eq!(pool.used(), bytes.len());
    drop(raw);
    assert_eq!(pool.used(), 0);
}

#[test]
fn every_shared_action_roundtrips_inside_a_complete_runtime_envelope() {
    let mut count = 0;
    crate::action_seed::for_each_action_seed_fixture(|action| {
        roundtrip(&RuntimePayloadProjectionV1::from_runtime_action(action));
        count += 1;
    });
    assert_eq!(count, 93);
}

#[test]
fn runtime_auth_is_structurally_preserved_not_authorized() {
    for scheme in [
        MainTokenActionAuthScheme::Ed25519,
        MainTokenActionAuthScheme::ThresholdEd25519,
    ] {
        for (chain_id, controller_nonce) in [
            (None, None),
            (Some("oasis7-mainnet-1".to_string()), Some(7_u64)),
        ] {
            let proof = MainTokenActionAuthProof {
                scheme,
                account_id: "account".into(),
                chain_id,
                controller_nonce,
                public_key: Some("public-key".into()),
                signature: Some("signature".into()),
                threshold: Some(1),
                participant_signatures: vec![MainTokenActionParticipantSignature {
                    public_key: "participant".into(),
                    signature: "signature".into(),
                }],
            };
            roundtrip(&RuntimePayloadProjectionV1::from_runtime_action_with_auth(
                action(),
                ConsensusActionAuthEnvelope::MainTokenAction(proof),
            ));
        }
    }
    roundtrip(&RuntimePayloadProjectionV1::from_runtime_action_with_auth(
        action(),
        ConsensusActionAuthEnvelope::GovernanceAction(
            GovernanceAuthorizationV1::minimal_seed_fixture(),
        ),
    ));
}

#[test]
fn version_two_origin_is_bound_to_the_recipe() {
    let origin = GameplaySubmissionOrigin {
        verified_player_id: "player".into(),
        public_key: "ab".repeat(32),
        auth_nonce: 1,
        hosted_registration_nonce: None,
        requester_agent_id: "agent".into(),
        factory_id: "factory".into(),
        recipe_id: "recipe".into(),
    };
    let mut envelope = RuntimePayloadProjectionV1::from_recipe_submission(
        Action::ScheduleRecipe {
            requester_agent_id: "agent".into(),
            factory_id: "factory".into(),
            recipe_id: "recipe".into(),
            plan: oasis7_agent_api::RecipeExecutionPlan::accepted(1, vec![], vec![], vec![], 0, 1),
            logistics_route_ids: vec![],
            logistics_path_ids: vec![],
        },
        origin,
    );
    roundtrip(&envelope);
    envelope
        .gameplay_submission_origin
        .as_mut()
        .unwrap()
        .factory_id = "other".into();
    reject(&encode_canonical_cbor(&envelope).unwrap());
    envelope.gameplay_submission_origin = None;
    reject(&encode_canonical_cbor(&envelope).unwrap());
}

#[test]
fn strict_root_refuses_old_encoding_and_never_drops_side_bodies() {
    let envelope = RuntimePayloadProjectionV1::from_runtime_action(action());
    let bytes = encode_canonical_cbor(&envelope).unwrap();
    let ordinary = serde_cbor::to_vec(&envelope).unwrap();
    assert_ne!(ordinary, bytes);
    reject(&ordinary);
    assert_eq!(bytes[0], 0xa2);
    let mut indefinite = bytes.clone();
    indefinite[0] = 0xbf;
    indefinite.push(0xff);
    reject(&indefinite);
    let mut duplicate = bytes.clone();
    duplicate[0] = 0xa3;
    duplicate.extend_from_slice(b"\x67version\x01");
    reject(&duplicate);
    let mut unknown = bytes.clone();
    unknown[0] = 0xa3;
    unknown.extend_from_slice(b"\x61x\xf6");
    reject(&unknown);
    let mut trailing = bytes.clone();
    trailing.push(0);
    reject(&trailing);
    reject(&bytes[..bytes.len() - 1]);
    reject(&encode_canonical_cbor(&action()).unwrap());
    let side = RuntimePayloadProjectionV1::from_simulator_action(
        IgnoredSidePayloadV1,
        IgnoredSidePayloadV1,
    );
    reject(&encode_canonical_cbor(&side).unwrap());
}

#[test]
fn actual_envelope_keeps_continuous_work_and_cancellation() {
    let bytes =
        encode_canonical_cbor(&RuntimePayloadProjectionV1::from_runtime_action(action())).unwrap();
    let pool = MemoryBudget::new(64 << 20, 0).unwrap();
    let raw = pool.reserve(bytes.len(), MemoryClass::Ordinary).unwrap();
    let mut work = allowance();
    let mut polls = 0;
    let value = decode_strict_runtime_envelope_v1(
        &bytes,
        &pool,
        &mut work,
        &mut || {
            polls += 1;
            false
        },
        64 << 20,
    )
    .unwrap();
    let owned = value.reserved_bytes();
    drop(value);
    assert_eq!(pool.used(), bytes.len());
    let used_bytes = allowance().bytes_remaining - work.bytes_remaining;
    let used_visits = allowance().visits_remaining - work.visits_remaining;
    for (byte_limit, visit_limit, accept) in [
        (used_bytes, used_visits, true),
        (used_bytes - 1, used_visits, false),
        (used_bytes, used_visits - 1, false),
    ] {
        let mut work = allowance();
        work.bytes_remaining = byte_limit;
        work.visits_remaining = visit_limit;
        assert_eq!(
            decode_strict_runtime_envelope_v1(&bytes, &pool, &mut work, &mut || false, 64 << 20,)
                .is_ok(),
            accept
        );
        assert_eq!(pool.used(), bytes.len());
    }
    assert!(matches!(
        decode_strict_runtime_envelope_v1(
            &bytes,
            &pool,
            &mut allowance(),
            &mut || false,
            owned - 1,
        ),
        Err(DecodeError::Memory)
    ));
    for at in 1..=polls {
        let mut n = 0;
        assert!(matches!(
            decode_strict_runtime_envelope_v1(
                &bytes,
                &pool,
                &mut allowance(),
                &mut || {
                    n += 1;
                    n == at
                },
                64 << 20,
            ),
            Err(DecodeError::Cancelled)
        ));
        assert_eq!(pool.used(), bytes.len());
    }
    drop(raw);
    assert_eq!(pool.used(), 0);
}
