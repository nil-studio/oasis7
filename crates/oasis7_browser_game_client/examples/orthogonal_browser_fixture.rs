//! Test-only signer for raw HTTP fixtures, not a running World or Host.
use ed25519_dalek::SigningKey;
use oasis7_client_api::{
    orthogonal_response::*,
    world_service::{self as ws, WorldIdentity},
};
use oasis7_proto::orthogonal_intent::*;
use serde_json::{Value, json};
use std::io::{self, Read};
fn main() {
    let mut input = String::new();
    io::stdin().take(65536).read_to_string(&mut input).unwrap();
    let input: Value = serde_json::from_str(&input).unwrap();
    let actor = SigningKey::from_bytes(&[9; 32]);
    let session = SigningKey::from_bytes(&[8; 32]);
    let service = SigningKey::from_bytes(&[7; 32]);
    let world = WorldIdentity {
        world_id: "browser-world".into(),
        genesis_digest: "genesis".into(),
    };
    let actor = actor.verifying_key().to_bytes();
    let mut cert = SessionDelegationCert {
        world_id: world_wire_id(&world.world_id, &world.genesis_digest),
        actor_id: actor,
        session_pubkey: session.verifying_key().to_bytes(),
        session_epoch: 0,
        issued_at_tick: 0,
        expires_at_tick: 1000,
        allowed_scope_mask: 1,
        max_quota_spend: 10000,
        master_signature: [0; 64],
    };
    cert.sign(&SigningKey::from_bytes(&[9; 32])).unwrap();
    let certificate = cert.encode();
    if input.get("kind").is_none() {
        let partition =
            oasis7_client_storage::operation_store::orthogonal_outbox::OutboxPartition::new(
                world,
                hex::encode(service.verifying_key().to_bytes()),
                actor,
            )
            .unwrap();
        println!(
            "{}",
            json!({"partition":partition,"certificate":hex::encode(certificate)})
        );
        return;
    }
    let kind = match input["kind"].as_str().unwrap() {
        "authority" => ControlKind::Authority,
        "resume" => ControlKind::Resume,
        "intent" => ControlKind::Intent,
        _ => panic!("fixture kind"),
    };
    let request = hex::decode(input["request"].as_str().unwrap()).unwrap();
    match kind {
        ControlKind::Authority => {
            let signed = oasis7_client_api::orthogonal_control::decode_control::<
                oasis7_client_api::orthogonal_control::AuthorityRequest,
            >(&request)
            .unwrap();
            ws::verify_read_request(kind.path(), &signed).unwrap();
            assert_eq!(signed.subject_public_key, hex::encode(actor));
            assert_eq!(signed.request.world_wire_id, cert.world_id);
        }
        ControlKind::Resume => {
            let signed = oasis7_client_api::orthogonal_control::decode_control::<
                oasis7_client_api::orthogonal_control::ResumeRequest,
            >(&request)
            .unwrap();
            ws::verify_read_request(kind.path(), &signed).unwrap();
            assert_eq!(signed.subject_public_key, hex::encode(cert.session_pubkey));
            assert_eq!(signed.request.world_wire_id, cert.world_id);
        }
        _ => (),
    }
    let mut records: Vec<IntentReceipt> = input["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|raw| {
            let raw = hex::decode(raw.as_str().unwrap()).unwrap();
            let intent = IntentEnvelope::decode(&raw).unwrap();
            intent.verify_signature(&cert).unwrap();
            IntentReceipt {
                actor_pubkey: actor,
                session_epoch: intent.session_epoch,
                client_seq: intent.client_seq.into(),
                commit_tick: 100.into(),
                original_intent_digest: *blake3::hash(&raw).as_bytes(),
                receipt_hash: [1; 32],
                outcome_code: 0,
            }
        })
        .collect();
    if input["bad_proof"] == true {
        for receipt in &mut records {
            receipt.original_intent_digest[0] ^= 1;
        }
    }
    let result = match kind {
        ControlKind::Authority => ControlResult::Authority {
            actor_pubkey: actor,
            next_registration_epoch: Some(1),
            next_revocation_nonce: Some(1.into()),
            authority: Some(SessionAuthority {
                active: true,
                active_session_epoch: 0,
                session_pubkey: cert.session_pubkey,
                certificate_digest: *blake3::hash(&certificate).as_bytes(),
                allowed_scope_mask: 1.into(),
                cumulative_quota_spend: 0.into(),
                max_quota_spend: 10000.into(),
            }),
        },
        ControlKind::Resume => ControlResult::Resume(ResumeResult {
            actor_pubkey: actor,
            session_epoch: 0,
            last_committed_seq: Some(
                input["last"]
                    .as_str()
                    .unwrap()
                    .parse::<u64>()
                    .unwrap()
                    .into(),
            ),
            records,
        }),
        ControlKind::Intent => ControlResult::Intent(records.into_iter().next().unwrap()),
        _ => unreachable!(),
    };
    let expected = ExpectedResponse::new(
        kind,
        world,
        hex::encode(service.verifying_key().to_bytes()),
        &request,
    )
    .unwrap();
    let signed = sign_response(&expected, 100, result, &hex::encode(service.to_bytes())).unwrap();
    println!("{}", serde_json::to_string(&signed).unwrap());
}
