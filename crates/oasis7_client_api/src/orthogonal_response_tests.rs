use super::*;
use ed25519_dalek::SigningKey;
use oasis7_proto::{orthogonal_intent::BlobRefList, viewer::GameplayActionRequest};

const SECRET: &str = "0707070707070707070707070707070707070707070707070707070707070707";
const ACTOR: [u8; 32] = [9; 32];
type Signed = SignedServiceResponse<ControlResponse>;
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
        max_tick_expiry: if seq == 41 { 40 } else { 100 },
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
        closed_epoch: None,
        actor_pubkey: ACTOR,
        session_epoch: 3,
        last_committed_seq: Some(last.into()),
        records,
    })
}
fn signed(expected: &ExpectedResponse, result: ControlResult) -> Signed {
    sign_response(expected, 100, result, SECRET).unwrap()
}
fn wire(response: &Signed) -> Vec<u8> {
    serde_json::to_vec(response).unwrap()
}
fn authority(
    epoch: Option<u32>,
    nonce: Option<DecimalU64>,
    state: Option<SessionAuthority>,
) -> ControlResult {
    ControlResult::Authority {
        actor_pubkey: ACTOR,
        next_registration_epoch: epoch,
        next_revocation_nonce: nonce,
        authority: state,
    }
}
fn checked(e: &ExpectedResponse, response: &[u8]) -> VerifiedResponse {
    verify_response(e, response).unwrap()
}
// Sign malformed payloads directly, so shape rejection cannot pass merely on a bad signature.
fn resign(expected: &ExpectedResponse, response: &Signed) -> Vec<u8> {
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
    assert_eq!(checked(&e, &wire(&response)).payload(), &response.payload);
    for other in [
        expected(ControlKind::Resume, b"{ \"nonce\":1}"),
        expected(ControlKind::Resume, b"{\"nonce\":2}"),
        expected(ControlKind::Intent, b"{\"nonce\":1}"),
    ] {
        assert_eq!(
            verify_response(&other, &wire(&response)).err().as_deref(),
            Some("response request mismatch")
        );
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
        assert_eq!(
            verify_response(&e, &resign(&e, &changed)).err().as_deref(),
            Some("invalid orthogonal control response")
        );
    }
    let forged = sign_service_response(
        e.kind.path(),
        response.request_digest.clone(),
        response.payload.clone(),
        &"06".repeat(32),
    )
    .unwrap();
    assert_eq!(
        verify_response(&e, &wire(&forged)).err().as_deref(),
        Some("invalid private goal owner signature")
    );
    let weak = format!("01{}", "00".repeat(31));
    assert_eq!(
        ExpectedResponse::new(ControlKind::Resume, world(), weak, b"request")
            .err()
            .as_deref(),
        Some("invalid service key")
    );
    let mut forged = response.clone();
    forged.signature_hex = format!("01{}", "00".repeat(63));
    assert_eq!(
        verify_response(&e, &wire(&forged)).err().as_deref(),
        Some("invalid private goal owner signature")
    );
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
    assert_eq!(
        verify_response(&e, duplicate.as_bytes()).err().as_deref(),
        Some("control response JSON malformed")
    );
    let nested_duplicate = original.replacen(
        "\"current_tick\":",
        "\"current_tick\":\"100\",\"current_tick\":",
        1,
    );
    assert_eq!(
        verify_response(&e, nested_duplicate.as_bytes())
            .err()
            .as_deref(),
        Some("control response JSON malformed")
    );
    for (pointer, expected_err) in [
        ("", "unknown control response field"),
        ("/payload", "control response JSON malformed"),
        ("/payload/world", "unknown control response field"),
        ("/payload/result/value", "control response JSON malformed"),
        (
            "/payload/result/value/records/0",
            "control response JSON malformed",
        ),
    ] {
        let mut value = serde_json::to_value(&response).unwrap();
        value
            .pointer_mut(pointer)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert("unknown".into(), true.into());
        assert_eq!(
            verify_response(&e, &serde_json::to_vec(&value).unwrap())
                .err()
                .as_deref(),
            Some(expected_err),
            "pointer={pointer:?}"
        );
    }
    for token in ["0", "1", "9007199254740993", "18446744073709551615"] {
        let encoded = format!("\"{token}\"");
        let value: DecimalU64 = serde_json::from_str(&encoded).unwrap();
        assert_eq!(serde_json::to_string(&value).unwrap(), encoded);
        assert_eq!(value.get(), token.parse::<u64>().unwrap());
    }
    for (token, expected_substr) in [
        ("\"00\"", "noncanonical decimal u64"),
        ("\"01\"", "noncanonical decimal u64"),
        ("\"+1\"", "noncanonical decimal u64"),
        ("\"-1\"", "invalid decimal u64"),
        ("\" 1\"", "invalid decimal u64"),
        ("\"1 \"", "invalid decimal u64"),
        ("\"18446744073709551616\"", "invalid decimal u64"),
        ("1", "expected a string"),
        ("null", "expected a string"),
        ("\"1.0\"", "invalid decimal u64"),
    ] {
        let err = serde_json::from_str::<DecimalU64>(token)
            .expect_err("noncanonical or non-string DecimalU64 must fail");
        assert!(
            err.to_string().contains(expected_substr),
            "token={token}: expected {expected_substr:?} in {err}"
        );
    }
    assert_eq!(
        verify_response(&e, &vec![b' '; MAX_RESPONSE_BYTES + 1])
            .err()
            .as_deref(),
        Some("control response JSON malformed")
    );
}
#[test]
fn resume_bounds_order_watermark_actor_epoch_and_ticks_fail_closed() {
    let e = expected(ControlKind::Resume, b"request");
    let response = signed(&e, resume((1..=64).map(receipt).collect(), 64));
    assert_eq!(checked(&e, &wire(&response)).payload(), &response.payload);
    for mode in 0..10 {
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
            8 => result.records[0].commit_tick = 101.into(),
            _ => result.last_committed_seq = None,
        }
        assert_eq!(
            verify_response(&e, &resign(&e, &changed)).err().as_deref(),
            Some("invalid orthogonal control response"),
            "mode {mode}"
        );
    }
    assert_eq!(
        checked(&e, &wire(&response))
            .into_resume([0; 32], 3)
            .err()
            .as_deref(),
        Some("invalid orthogonal control response")
    );
    assert_eq!(
        checked(&e, &wire(&response))
            .into_resume(ACTOR, 4)
            .err()
            .as_deref(),
        Some("invalid orthogonal control response")
    );
    let empty = signed(
        &e,
        ControlResult::Resume(ResumeResult {
            closed_epoch: None,
            actor_pubkey: ACTOR,
            session_epoch: 3,
            last_committed_seq: None,
            records: vec![],
        }),
    );
    assert_eq!(checked(&e, &wire(&empty)).payload(), &empty.payload);
    let mut value = serde_json::to_value(empty).unwrap();
    value["payload"]["result"]["value"]
        .as_object_mut()
        .unwrap()
        .remove("last_committed_seq");
    assert_eq!(
        verify_response(&e, &serde_json::to_vec(&value).unwrap())
            .err()
            .as_deref(),
        Some("control response JSON malformed")
    );
}
#[test]
fn forty_to_forty_two_require_each_original_proof() {
    let e = expected(ControlKind::Resume, b"request");
    let response = signed(&e, resume((40..=42).map(receipt).collect(), 42));
    let verified = checked(&e, &wire(&response)).into_resume(ACTOR, 3).unwrap();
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
            let changed = checked(&e, &wire(&changed)).into_resume(ACTOR, 3).unwrap();
            assert!(changed.proves(seq, &original).is_none());
        }
    }
    let missing = signed(&e, resume(vec![receipt(42)], 42));
    let missing = checked(&e, &wire(&missing)).into_resume(ACTOR, 3).unwrap();
    assert!(missing.proves(40, &intent(40)).is_none());
    assert!(missing.proves(41, &intent(41)).is_none());
    assert!(missing.proves(42, &intent(42)).is_some());
    assert!(missing.proves(42, b"42").is_none());
}
#[test]
fn mutation_variants_roundtrip() {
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
        assert_eq!(checked(&e, &wire(&response)).payload(), &response.payload);
        assert_eq!(
            checked(&e, &wire(&response))
                .into_resume(ACTOR, 3)
                .err()
                .as_deref(),
            Some("invalid orthogonal control response")
        );
    }
}

#[test]
fn initial_authority_counters_are_explicit_and_expiry_does_not_infer_next() {
    let e = expected(ControlKind::Authority, b"request");
    let initial = signed(&e, authority(Some(0), Some(1.into()), None));
    assert_eq!(checked(&e, &wire(&initial)).payload(), &initial.payload);
    for (epoch, nonce) in [
        (None, Some(1.into())),
        (Some(0), None),
        (Some(1), Some(1.into())),
        (Some(0), Some(0.into())),
    ] {
        let mut bad = initial.clone();
        bad.payload.result = authority(epoch, nonce, None);
        assert_eq!(
            verify_response(&e, &resign(&e, &bad)).err().as_deref(),
            Some("invalid orthogonal control response")
        );
    }
    let expired = signed(
        &e,
        authority(
            Some(4),
            Some(u64::MAX.into()),
            Some(SessionAuthority {
                active: false,
                active_session_epoch: 3,
                session_pubkey: [8; 32],
                certificate_digest: [3; 32],
                allowed_scope_mask: u64::MAX.into(),
                cumulative_quota_spend: u64::MAX.into(),
                max_quota_spend: u64::MAX.into(),
            }),
        ),
    );
    assert_eq!(checked(&e, &wire(&expired)).payload(), &expired.payload);
    let mut exhausted = expired.clone();
    if let ControlResult::Authority {
        next_registration_epoch,
        next_revocation_nonce,
        authority,
        ..
    } = &mut exhausted.payload.result
    {
        authority.as_mut().unwrap().active_session_epoch = u32::MAX;
        *next_registration_epoch = None;
        *next_revocation_nonce = None;
    }
    let exhausted = resign(&e, &exhausted);
    assert_eq!(
        checked(&e, &exhausted)
            .into_authority(ACTOR)
            .expect("matching actor authority must succeed")
            .payload()
            .current_tick
            .get(),
        100
    );
    assert_eq!(
        checked(&e, &exhausted)
            .into_authority([0; 32])
            .err()
            .as_deref(),
        Some("invalid orthogonal control response")
    );
    for original in [wire(&initial), exhausted] {
        for field in [
            "next_registration_epoch",
            "next_revocation_nonce",
            "authority",
        ] {
            let mut value: serde_json::Value = serde_json::from_slice(&original).unwrap();
            value
                .pointer_mut("/payload/result/value")
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove(field);
            assert_eq!(
                verify_response(&e, &serde_json::to_vec(&value).unwrap())
                    .err()
                    .as_deref(),
                Some("control response JSON malformed")
            );
        }
    }
    let maximum = sign_response(&e, u64::MAX, initial.payload.result, SECRET).unwrap();
    assert_eq!(
        checked(&e, &wire(&maximum)).payload().current_tick.get(),
        u64::MAX
    );
}

#[test]
fn signed_epoch_close_binds_the_successor_and_never_proves_a_missing_packet() {
    let e = expected(ControlKind::Resume, b"old epoch");
    let mut result = resume(vec![receipt(40)], 42);
    let ControlResult::Resume(r) = &mut result else {
        unreachable!()
    };
    r.closed_epoch = Some(ClosedEpoch {
        registration_digest: [1; 32],
        original_digest: [2; 32],
        cause: EpochClosure::Revoked { nonce: 5.into() },
        receipt: AuthorityOperation {
            actor_pubkey: ACTOR,
            session_epoch: 4,
            commit_tick: 43.into(),
            receipt_hash: [3; 32],
            repeated: false,
        },
    });
    let signed = signed(&e, result);
    let verified = checked(&e, &wire(&signed)).into_resume(ACTOR, 3).unwrap();
    assert_eq!(
        verified.closed_epoch().unwrap().receipt.commit_tick.get(),
        43
    );
    assert!(verified.proves(40, &intent(40)).is_some());
    assert!(verified.proves(41, &intent(41)).is_none());
    for case in 0..7 {
        let mut changed = signed.clone();
        let ControlResult::Resume(r) = &mut changed.payload.result else {
            unreachable!()
        };
        let proof = r.closed_epoch.as_mut().unwrap();
        match case {
            0 => proof.receipt.actor_pubkey[0] ^= 1,
            1 => proof.receipt.session_epoch = 3,
            2 => proof.receipt.commit_tick = 39.into(),
            3 => proof.receipt.commit_tick = 101.into(),
            4 => proof.receipt.repeated = true,
            5 => proof.cause = EpochClosure::Revoked { nonce: 0.into() },
            _ => {
                proof.original_digest[0] ^= 1;
                assert!(verify_response(&e, &wire(&changed)).is_err());
                continue;
            }
        }
        assert_eq!(
            verify_response(&e, &resign(&e, &changed)).err().as_deref(),
            Some("invalid orthogonal control response")
        );
    }
    let mut omitted = serde_json::to_value(&signed).unwrap();
    omitted["payload"]["result"]["value"]
        .as_object_mut()
        .unwrap()
        .remove("closed_epoch");
    assert_eq!(
        verify_response(&e, &serde_json::to_vec(&omitted).unwrap())
            .err()
            .as_deref(),
        Some("control response JSON malformed")
    );
}
