use super::*;
use ed25519_dalek::SigningKey;
use oasis7_proto::{orthogonal_intent::BlobRefList, viewer::GameplayActionRequest};

const SECRET: &str = "0707070707070707070707070707070707070707070707070707070707070707";
const ACTOR: [u8; 32] = [9; 32];
fn world() -> WorldIdentity {
    WorldIdentity {
        world_id: "world".into(),
        genesis_digest: "genesis".into(),
    }
}
fn expected(kind: ControlKind, raw: &[u8]) -> ExpectedResponse {
    let key = SigningKey::from_bytes(&[7; 32]).verifying_key().to_bytes();
    ExpectedResponse::new(kind, world(), hex::encode(key), raw).unwrap()
}
fn intent(seq: u64) -> Vec<u8> {
    let mut envelope = IntentEnvelope {
        world_id: world_wire_id("world", "genesis"),
        actor_id: ACTOR,
        session_epoch: 3,
        client_seq: seq,
        max_tick_expiry: 100,
        action: GameplayActionRequest {
            action_id: "move".into(),
            target_agent_id: "agent".into(),
            actor_agent_id: None,
            player_id: "player".into(),
            public_key: None,
            auth: None,
        },
        blob_refs: BlobRefList::default(),
        signature: [0; 64],
    };
    let key = SigningKey::from_bytes(&[8; 32]);
    envelope.sign(&key).unwrap();
    envelope
        .verify_session_signature_with_key(key.verifying_key().to_bytes())
        .unwrap();
    envelope.encode().unwrap()
}
fn receipt(seq: u64) -> IntentReceipt {
    IntentReceipt {
        actor_pubkey: ACTOR,
        session_epoch: 3,
        client_seq: seq.into(),
        commit_tick: seq.into(),
        original_intent_digest: *blake3::hash(&intent(seq)).as_bytes(),
        receipt_hash: [seq as u8; 32],
        outcome_code: u16::from(seq == 41),
    }
}
fn resume(records: Vec<IntentReceipt>, last: u64) -> ControlResult {
    ControlResult::Resume(ResumeResult {
        actor_pubkey: ACTOR,
        session_epoch: 3,
        last_committed_seq: Some(last.into()),
        records,
    })
}
fn signed(
    expected: &ExpectedResponse,
    result: ControlResult,
) -> SignedServiceResponse<ControlResponse> {
    sign_response(expected, 100, result, SECRET).unwrap()
}
fn wire(response: &SignedServiceResponse<ControlResponse>) -> Vec<u8> {
    serde_json::to_vec(response).unwrap()
}
// Sign malformed payloads directly, so shape rejection cannot pass merely on a bad signature.
fn resign(
    expected: &ExpectedResponse,
    response: &SignedServiceResponse<ControlResponse>,
) -> Vec<u8> {
    wire(
        &sign_service_response(
            expected.kind.path(),
            response.request_digest.clone(),
            response.payload.clone(),
            SECRET,
        )
        .unwrap(),
    )
}
#[test]
fn raw_request_route_world_and_pinned_service_are_all_bound() {
    let e = expected(ControlKind::Resume, b"{\"nonce\":1}");
    let response = signed(&e, resume(vec![receipt(40)], 40));
    assert!(verify_response(&e, &wire(&response)).is_ok());
    for other in [
        expected(ControlKind::Resume, b"{ \"nonce\":1}"),
        expected(ControlKind::Resume, b"{\"nonce\":2}"),
        expected(ControlKind::Intent, b"{\"nonce\":1}"),
    ] {
        assert!(verify_response(&other, &wire(&response)).is_err());
    }
    for mode in 0..5 {
        let mut changed = response.clone();
        match mode {
            0 => changed.payload.world.world_id.push('x'),
            1 => changed.payload.world.genesis_digest.push('x'),
            2 => changed.payload.world_wire_id[0] ^= 1,
            3 => {
                changed.payload.service_public_key =
                    hex::encode(SigningKey::from_bytes(&[6; 32]).verifying_key().to_bytes())
            }
            _ => changed.payload.schema_revision = 2,
        }
        assert!(verify_response(&e, &resign(&e, &changed)).is_err());
    }
    let forged = sign_service_response(
        e.kind.path(),
        response.request_digest.clone(),
        response.payload.clone(),
        &"06".repeat(32),
    )
    .unwrap();
    assert!(verify_response(&e, &wire(&forged)).is_err());
    let weak = format!("01{}", "00".repeat(31));
    assert!(ExpectedResponse::new(ControlKind::Resume, world(), weak, b"request").is_err());
    let mut forged = response.clone();
    forged.signature_hex = format!("01{}", "00".repeat(63));
    assert!(verify_response(&e, &wire(&forged)).is_err());
}
#[test]
fn json_duplicate_unknown_and_noncanonical_u64_are_rejected() {
    let e = expected(ControlKind::Resume, b"request");
    let response = signed(&e, resume(vec![receipt(40)], 40));
    let original = String::from_utf8(wire(&response)).unwrap();
    let duplicate = original.replacen(
        "\"request_digest\":",
        "\"request_digest\":\"duplicate\",\"request_digest\":",
        1,
    );
    assert!(verify_response(&e, duplicate.as_bytes()).is_err());
    let nested_duplicate = original.replacen(
        "\"current_tick\":",
        "\"current_tick\":\"100\",\"current_tick\":",
        1,
    );
    assert!(verify_response(&e, nested_duplicate.as_bytes()).is_err());
    for pointer in [
        "",
        "/payload",
        "/payload/world",
        "/payload/result/value",
        "/payload/result/value/records/0",
    ] {
        let mut value = serde_json::to_value(&response).unwrap();
        value
            .pointer_mut(pointer)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert("unknown".into(), true.into());
        assert!(verify_response(&e, &serde_json::to_vec(&value).unwrap()).is_err());
    }
    for token in ["0", "1", "9007199254740993", "18446744073709551615"] {
        let encoded = format!("\"{token}\"");
        let value: DecimalU64 = serde_json::from_str(&encoded).unwrap();
        assert_eq!(serde_json::to_string(&value).unwrap(), encoded);
        assert_eq!(value.get(), token.parse::<u64>().unwrap());
    }
    for token in [
        "\"00\"",
        "\"01\"",
        "\"+1\"",
        "\"-1\"",
        "\" 1\"",
        "\"1 \"",
        "\"18446744073709551616\"",
        "1",
        "null",
        "\"1.0\"",
    ] {
        assert!(
            serde_json::from_str::<DecimalU64>(token).is_err(),
            "{token}"
        );
    }
    assert!(verify_response(&e, &vec![b' '; MAX_RESPONSE_BYTES + 1]).is_err());
}
#[test]
fn resume_bounds_order_watermark_actor_epoch_and_ticks_fail_closed() {
    let e = expected(ControlKind::Resume, b"request");
    let response = signed(&e, resume((1..=64).map(receipt).collect(), 64));
    assert!(verify_response(&e, &wire(&response)).is_ok());
    for mode in 0..9 {
        let mut changed = response.clone();
        let ControlResult::Resume(result) = &mut changed.payload.result else {
            unreachable!()
        };
        match mode {
            0 => {
                result.records.push(receipt(65));
                result.last_committed_seq = Some(65.into());
            }
            1 => result.records.swap(0, 1),
            2 => result.records[1] = result.records[0].clone(),
            3 => result.last_committed_seq = Some(63.into()),
            4 => result.records[0].actor_pubkey[0] ^= 1,
            5 => result.records[0].session_epoch += 1,
            6 => result.records[0].client_seq = 0.into(),
            7 => result.records[0].commit_tick = 0.into(),
            _ => result.records[0].commit_tick = 101.into(),
        }
        assert!(
            verify_response(&e, &resign(&e, &changed)).is_err(),
            "mode {mode}"
        );
    }
    assert!(
        verify_response(&e, &wire(&response))
            .unwrap()
            .into_resume([0; 32], 3)
            .is_err()
    );
    assert!(
        verify_response(&e, &wire(&response))
            .unwrap()
            .into_resume(ACTOR, 4)
            .is_err()
    );
}
#[test]
fn forty_expired_forty_one_and_forty_two_require_each_original_proof() {
    let e = expected(ControlKind::Resume, b"request");
    let response = signed(&e, resume((40..=42).map(receipt).collect(), 42));
    let verified = verify_response(&e, &wire(&response))
        .unwrap()
        .into_resume(ACTOR, 3)
        .unwrap();
    for seq in 40..=42 {
        assert_eq!(
            verified.proves(seq, &intent(seq)).unwrap().outcome_code,
            u16::from(seq == 41)
        );
        let mut other = IntentEnvelope::decode(&intent(seq)).unwrap();
        other.max_tick_expiry += 1;
        other.sign(&SigningKey::from_bytes(&[8; 32])).unwrap();
        assert!(verified.proves(seq, &other.encode().unwrap()).is_none());
        for mode in 0..4 {
            let mut other = IntentEnvelope::decode(&intent(seq)).unwrap();
            match mode {
                0 => other.world_id[0] ^= 1,
                1 => other.actor_id[0] ^= 1,
                2 => other.session_epoch += 1,
                _ => other.client_seq += 1,
            }
            other.sign(&SigningKey::from_bytes(&[8; 32])).unwrap();
            let original = other.encode().unwrap();
            let mut record = receipt(seq);
            record.original_intent_digest = *blake3::hash(&original).as_bytes();
            let changed = signed(&e, resume(vec![record], seq));
            let changed = verify_response(&e, &wire(&changed))
                .unwrap()
                .into_resume(ACTOR, 3)
                .unwrap();
            assert!(changed.proves(seq, &original).is_none());
        }
    }
    let missing = signed(&e, resume(vec![receipt(42)], 42));
    let missing = verify_response(&e, &wire(&missing))
        .unwrap()
        .into_resume(ACTOR, 3)
        .unwrap();
    assert!(missing.proves(40, &intent(40)).is_none());
    assert!(missing.proves(41, &intent(41)).is_none());
    assert!(missing.proves(42, &intent(42)).is_some());
    assert!(missing.proves(42, b"42").is_none());
}
#[test]
fn authority_and_mutation_variants_roundtrip_with_exhausted_counters() {
    let authority = SessionAuthority {
        active: false,
        active_session_epoch: u32::MAX,
        next_registration_epoch: None,
        next_revocation_nonce: None,
        session_pubkey: [8; 32],
        certificate_digest: [3; 32],
        allowed_scope_mask: u64::MAX.into(),
        cumulative_quota_spend: u64::MAX.into(),
        max_quota_spend: u64::MAX.into(),
    };
    let e = expected(ControlKind::Authority, b"request");
    let response = signed(
        &e,
        ControlResult::Authority {
            actor_pubkey: ACTOR,
            authority: Some(authority),
        },
    );
    assert!(
        verify_response(&e, &wire(&response))
            .unwrap()
            .into_authority(ACTOR)
            .is_ok()
    );
    assert!(
        verify_response(&e, &wire(&response))
            .unwrap()
            .into_authority([0; 32])
            .is_err()
    );
    for kind in [
        ControlKind::Register,
        ControlKind::Revoke,
        ControlKind::Intent,
    ] {
        let e = expected(kind, b"request");
        let op = AuthorityOperation {
            actor_pubkey: ACTOR,
            session_epoch: 3,
            commit_tick: 99.into(),
            receipt_hash: [5; 32],
            repeated: true,
        };
        let result = match kind {
            ControlKind::Register => ControlResult::Register(op),
            ControlKind::Revoke => ControlResult::Revoke(op),
            _ => ControlResult::Intent(receipt(42)),
        };
        let response = signed(&e, result);
        assert!(verify_response(&e, &wire(&response)).is_ok());
        assert!(
            verify_response(&e, &wire(&response))
                .unwrap()
                .into_resume(ACTOR, 3)
                .is_err()
        );
    }
}
