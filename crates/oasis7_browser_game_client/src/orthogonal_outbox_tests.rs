use super::*;
use ed25519_dalek::SigningKey;
use oasis7_client_api::{orthogonal_response::*, world_service::WorldIdentity};
use oasis7_proto::{orthogonal_intent::*, viewer::GameplayActionRequest};
use serde_json::json;
use std::fmt::Write;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, value| {
        write!(text, "{value:02x}").unwrap();
        text
    })
}
#[allow(clippy::too_many_lines)] // One fixed, independently signed browser corpus.
fn fixture() -> serde_json::Value {
    let actor = SigningKey::from_bytes(&[9; 32]);
    let session = SigningKey::from_bytes(&[8; 32]);
    let service = SigningKey::from_bytes(&[7; 32]);
    let part = OutboxPartition::new(
        WorldIdentity {
            world_id: "browser-world".into(),
            genesis_digest: "genesis".into(),
        },
        hex(&service.verifying_key().to_bytes()),
        actor.verifying_key().to_bytes(),
    )
    .unwrap();
    let mut cert = SessionDelegationCert {
        world_id: world_wire_id("browser-world", "genesis"),
        actor_id: part.actor(),
        session_pubkey: session.verifying_key().to_bytes(),
        session_epoch: 0,
        issued_at_tick: 0,
        expires_at_tick: 1000,
        allowed_scope_mask: 1,
        max_quota_spend: 10000,
        master_signature: [0; 64],
    };
    cert.sign(&actor).unwrap();
    let cert = cert.encode();
    let packets: Vec<Vec<u8>> = (40..105)
        .map(|seq| {
            let mut intent = IntentEnvelope {
                world_id: world_wire_id("browser-world", "genesis"),
                actor_id: part.actor(),
                session_epoch: 0,
                client_seq: seq,
                max_tick_expiry: if seq == 41 { 40 } else { 1000 },
                action: GameplayActionRequest {
                    action_id: "move".into(),
                    target_agent_id: "agent".into(),
                    actor_agent_id: None,
                    player_id: "p".repeat(3500),
                    public_key: None,
                    auth: None,
                },
                blob_refs: BlobRefList::default(),
                signature: [0; 64],
            };
            let extra = 4096 - intent.encode().unwrap().len();
            intent.action.player_id.push_str(&"p".repeat(extra));
            intent.sign(&session).unwrap();
            let raw = intent.encode().unwrap();
            assert_eq!(raw.len(), 4096);
            raw
        })
        .collect();
    let mut conflict = IntentEnvelope::decode(&packets[0]).unwrap();
    conflict.action.player_id.replace_range(..1, "q");
    conflict.sign(&session).unwrap();
    let request = b"fixture original signed request";
    let signed = |kind, tick, result| {
        let expected =
            ExpectedResponse::new(kind, part.world().clone(), part.service().into(), request)
                .unwrap();
        let signed = sign_response(&expected, tick, result, &"07".repeat(32)).unwrap();
        let bytes = serde_json::to_vec(&signed).unwrap();
        verify_response(&expected, &bytes).unwrap();
        hex(&bytes)
    };
    let authority = |tick| {
        signed(
            ControlKind::Authority,
            tick,
            ControlResult::Authority {
                actor_pubkey: part.actor(),
                next_registration_epoch: Some(1),
                next_revocation_nonce: Some(1.into()),
                authority: Some(SessionAuthority {
                    active: true,
                    active_session_epoch: 0,
                    session_pubkey: session.verifying_key().to_bytes(),
                    certificate_digest: *blake3::hash(&cert).as_bytes(),
                    allowed_scope_mask: 1.into(),
                    cumulative_quota_spend: 0.into(),
                    max_quota_spend: 10000.into(),
                }),
            },
        )
    };
    let receipt = |seq: u64| IntentReceipt {
        actor_pubkey: part.actor(),
        session_epoch: 0,
        client_seq: seq.into(),
        commit_tick: seq.into(),
        original_intent_digest: *blake3::hash(&packets[usize::try_from(seq - 40).unwrap()])
            .as_bytes(),
        receipt_hash: [u8::try_from(seq).unwrap(); 32],
        outcome_code: u16::from(seq == 41),
    };
    let resume = |tick, watermark: Option<u64>, records| {
        signed(
            ControlKind::Resume,
            tick,
            ControlResult::Resume(ResumeResult {
                closed_epoch: None,
                actor_pubkey: part.actor(),
                session_epoch: 0,
                last_committed_seq: watermark.map(Into::into),
                records,
            }),
        )
    };
    json!({ "partition": part, "request": hex(request), "certificate": hex(&cert),
        "packets": packets.iter().map(|p|hex(p)).collect::<Vec<_>>(), "conflict": hex(&conflict.encode().unwrap()),
        "authority": authority(100), "authority_high": authority(300), "authority_low": authority(200),
        "resume_initial": resume(39,Some(39_u64),vec![]), "resume_bare": resume(200,Some(41),vec![]),
        "resume_partial": resume(201,Some(41),vec![receipt(40)]),
        "resume_complete": resume(202,Some(42),vec![receipt(40),receipt(41),receipt(42)]),
        "resume_max": resume(u64::MAX,Some(u64::MAX),vec![]) })
}

#[test]
fn browser_outbox_corpus_uses_strict_real_service_proofs() {
    let data = fixture();
    let part = partition(&data["partition"].to_string()).unwrap();
    assert_eq!(part.actor().len(), 32);
    assert!(partition("{\"world\":{},\"world\":{}}").is_err());
    for value in ["00", "-1", "4294967296", "1.0"] {
        assert!(epoch(value).is_err());
    }
    let decode = |s: &str| {
        s.as_bytes()
            .chunks_exact(2)
            .map(|b| u8::from_str_radix(std::str::from_utf8(b).unwrap(), 16).unwrap())
            .collect::<Vec<_>>()
    };
    let request = decode(data["request"].as_str().unwrap());
    let proof = verified(
        &part,
        ControlKind::Resume,
        &request,
        &decode(data["resume_max"].as_str().unwrap()),
    )
    .unwrap()
    .into_resume(part.actor(), 0)
    .unwrap();
    let state = OutboxState::initialize(part.clone(), &proof).unwrap();
    assert_eq!(state.next_sequence(0).unwrap(), None);
    assert_eq!(state.last_service_tick(), u64::MAX);
    assert!(
        verified(
            &part,
            ControlKind::Resume,
            b"different request",
            &decode(data["resume_max"].as_str().unwrap())
        )
        .is_err()
    );
    if let Ok(path) = std::env::var("OASIS7_BROWSER_OUTBOX_CORPUS") {
        std::fs::write(path, serde_json::to_vec_pretty(&data).unwrap()).unwrap();
    } else {
        let stored: serde_json::Value = serde_json::from_str(include_str!(
            "../../../fixtures/orthogonal-outbox/browser-v1.json"
        ))
        .unwrap();
        assert_eq!(stored, data);
    }
}
