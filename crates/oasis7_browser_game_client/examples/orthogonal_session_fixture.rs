//! Bounded signer for lifecycle HTTP tests, without a World, registry or Host.
use ed25519_dalek::SigningKey;
use oasis7_client_api::{
    orthogonal_control::{AuthorityRequest, ResumeRequest, decode_control},
    orthogonal_response::{
        AuthorityOperation, ControlKind, ControlResult, ExpectedResponse, IntentReceipt,
        ResumeResult, SessionAuthority, sign_response,
    },
    world_service::{WorldIdentity, private_goal},
};
use oasis7_proto::orthogonal_intent::{IntentEnvelope, SessionDelegationCert, SessionRevocation};
use serde_json::Value;
use std::io::{self, Read};
fn main() {
    let mut raw = String::new();
    io::stdin().take(65536).read_to_string(&mut raw).unwrap();
    let input: Value = serde_json::from_str(&raw).unwrap();
    let shared: Value = serde_json::from_str(include_str!(
        "../../../fixtures/orthogonal-outbox/browser-v1.json"
    ))
    .unwrap();
    if input.get("kind").is_none() {
        println!("{}", shared["partition"]);
        return;
    }
    let world: WorldIdentity =
        serde_json::from_value(shared["partition"]["world"].clone()).unwrap();
    let actor = fixture_actor(&input, &shared);
    let service = SigningKey::from_bytes(&[7; 32]);
    let request = hex::decode(input["request"].as_str().unwrap()).unwrap();
    assert!(request.len() <= 4096);
    let certificate = input["certificate"]
        .as_str()
        .map(|v| hex::decode(v).unwrap());
    let cert = certificate
        .as_ref()
        .map(|v| SessionDelegationCert::decode(v).unwrap());
    let tick = input["tick"]
        .as_str()
        .unwrap_or("100")
        .parse::<u64>()
        .unwrap();
    if input["kind"] == "view" {
        view(&request, cert.as_ref().unwrap(), world, tick, &service);
        return;
    }
    let kind = match input["kind"].as_str().unwrap() {
        "authority" => ControlKind::Authority,
        "delegate" => ControlKind::Register,
        "revoke" => ControlKind::Revoke,
        "resume" => ControlKind::Resume,
        "intent" => ControlKind::Intent,
        _ => panic!("kind"),
    };
    let mut result = match kind {
        ControlKind::Authority => authority_result(
            &input,
            &request,
            actor,
            &world,
            certificate.as_ref(),
            cert.as_ref(),
            tick,
        ),
        ControlKind::Register | ControlKind::Revoke => {
            let epoch = if kind == ControlKind::Register {
                let cert = SessionDelegationCert::decode(&request).unwrap();
                assert_eq!(cert.actor_id, actor);
                cert.verify(
                    cert.issued_at_tick,
                    cert.session_epoch,
                    cert.allowed_scope_mask,
                    0,
                )
                .unwrap();
                cert.session_epoch
            } else {
                let revoke = SessionRevocation::decode(&request).unwrap();
                assert_eq!(revoke.actor_id, actor);
                revoke.verify_signature().unwrap();
                revoke.revoked_epoch.checked_add(1).unwrap()
            };
            let operation = AuthorityOperation {
                actor_pubkey: actor,
                session_epoch: epoch,
                commit_tick: tick.into(),
                receipt_hash: [5; 32],
                repeated: input["repeated"] == true,
            };
            if kind == ControlKind::Register {
                ControlResult::Register(operation)
            } else {
                ControlResult::Revoke(operation)
            }
        }
        ControlKind::Resume | ControlKind::Intent => {
            read_result(kind, &request, &input, cert.as_ref().unwrap(), tick, actor)
        }
    };
    corrupt_result(&mut result, input["damage"].as_str());
    let expected = ExpectedResponse::new(
        kind,
        world,
        hex::encode(service.verifying_key().to_bytes()),
        &request,
    )
    .unwrap();
    let response =
        sign_response(&expected, tick, result, &hex::encode(service.to_bytes())).unwrap();
    println!("{}", serde_json::to_string(&response).unwrap());
}

fn fixture_actor(input: &Value, shared: &Value) -> [u8; 32] {
    if let Some(owner) = input["enrolledOwner"].as_str() {
        hex::decode(owner).unwrap().try_into().unwrap()
    } else {
        serde_json::from_value(shared["partition"]["actor"].clone()).unwrap()
    }
}

fn authority_result(
    input: &Value,
    request: &[u8],
    actor: [u8; 32],
    world: &WorldIdentity,
    certificate: Option<&Vec<u8>>,
    cert: Option<&SessionDelegationCert>,
    tick: u64,
) -> ControlResult {
    let signed = decode_control::<AuthorityRequest>(request).unwrap();
    private_goal::verify_owner_signature_strict(
        ControlKind::Authority.path(),
        &signed.request,
        &signed.subject_public_key,
        &signed.signature_hex,
    )
    .unwrap();
    assert_eq!(signed.subject_public_key, hex::encode(actor));
    assert_eq!(signed.request.actor_pubkey, actor);
    assert_eq!(
        signed.request.world_wire_id,
        oasis7_proto::orthogonal_intent::world_wire_id(&world.world_id, &world.genesis_digest)
    );
    ControlResult::Authority {
        actor_pubkey: actor,
        next_registration_epoch: Some(input["nextEpoch"].as_u64().unwrap_or(1).try_into().unwrap()),
        next_revocation_nonce: Some(
            input["nextNonce"]
                .as_str()
                .unwrap_or("1")
                .parse::<u64>()
                .unwrap()
                .into(),
        ),
        authority: cert.as_ref().map(|cert| SessionAuthority {
            active: input["active"] != false && tick <= cert.expires_at_tick,
            active_session_epoch: cert.session_epoch,
            session_pubkey: cert.session_pubkey,
            certificate_digest: *blake3::hash(certificate.as_ref().unwrap()).as_bytes(),
            allowed_scope_mask: cert.allowed_scope_mask.into(),
            cumulative_quota_spend: 0.into(),
            max_quota_spend: cert.max_quota_spend.into(),
        }),
    }
}

fn read_result(
    kind: ControlKind,
    request: &[u8],
    input: &Value,
    cert: &SessionDelegationCert,
    tick: u64,
    actor: [u8; 32],
) -> ControlResult {
    cert.verify(tick, cert.session_epoch, 1, 0).unwrap();
    let epoch = if kind == ControlKind::Resume {
        let signed = decode_control::<ResumeRequest>(request).unwrap();
        private_goal::verify_owner_signature_strict(
            kind.path(),
            &signed.request,
            &signed.subject_public_key,
            &signed.signature_hex,
        )
        .unwrap();
        assert_eq!(signed.subject_public_key, hex::encode(cert.session_pubkey));
        signed.request.requested_session_epoch
    } else {
        cert.session_epoch
    };
    let rows = input["records"].as_array().unwrap();
    let records: Vec<_> = rows
        .iter()
        .map(|value| {
            let raw = hex::decode(value.as_str().unwrap()).unwrap();
            let intent = IntentEnvelope::decode(&raw).unwrap();
            intent.verify_signature(cert).unwrap();
            if input["enrolledOwner"].is_string() {
                assert_eq!(intent.action.action_id, "build_factory_smelter_mk1");
                assert_eq!(intent.action.target_agent_id, "starter-agent-0");
                assert_eq!(intent.action.player_id, "local-player");
                assert_eq!(intent.actor_id, actor);
                assert_eq!(intent.client_seq, 1);
            }
            IntentReceipt {
                actor_pubkey: actor,
                session_epoch: intent.session_epoch,
                client_seq: intent.client_seq.into(),
                commit_tick: tick.into(),
                original_intent_digest: *blake3::hash(&raw).as_bytes(),
                receipt_hash: [3; 32],
                outcome_code: 0,
            }
        })
        .collect();
    if kind == ControlKind::Intent {
        ControlResult::Intent(records.into_iter().next().unwrap())
    } else {
        ControlResult::Resume(ResumeResult {
            closed_epoch: None,
            actor_pubkey: actor,
            session_epoch: epoch,
            last_committed_seq: records
                .iter()
                .map(|v| v.client_seq.get())
                .max()
                .map(Into::into),
            records,
        })
    }
}

fn corrupt_result(result: &mut ControlResult, damage: Option<&str>) {
    match (result, damage) {
        (ControlResult::Register(v) | ControlResult::Revoke(v), Some("epoch")) => {
            v.session_epoch ^= 1;
        }
        (ControlResult::Register(v) | ControlResult::Revoke(v), Some("actor")) => {
            v.actor_pubkey[0] ^= 1;
        }
        (
            ControlResult::Authority {
                authority: Some(v), ..
            },
            Some("digest"),
        ) => v.certificate_digest[0] ^= 1,
        _ => (),
    }
}

fn view(
    request: &[u8],
    cert: &SessionDelegationCert,
    world: WorldIdentity,
    tick: u64,
    service: &SigningKey,
) {
    use oasis7_client_api::{
        orthogonal_control::{SessionView, SessionViewRequest},
        world_service::{self as ws, resource_basis::ResourceDecimalI64V1},
    };
    let signed = decode_control::<SessionViewRequest>(request).unwrap();
    ws::verify_read_request(ws::VIEW_PATH, &signed).unwrap();
    assert_eq!(signed.subject_public_key, hex::encode(cert.session_pubkey));
    let payload = SessionView {
        request: signed.request,
        world,
        commit_tick: tick.into(),
        simulation_tick: 4.into(),
        root_digest: [1; 32],
        authority: SessionAuthority {
            active: true,
            active_session_epoch: cert.session_epoch,
            session_pubkey: cert.session_pubkey,
            certificate_digest: *blake3::hash(&cert.encode()).as_bytes(),
            allowed_scope_mask: cert.allowed_scope_mask.into(),
            cumulative_quota_spend: 0.into(),
            max_quota_spend: cert.max_quota_spend.into(),
        },
        last_committed_seq: None,
        electricity: ResourceDecimalI64V1(-3),
        data: ResourceDecimalI64V1(i64::MAX),
    };
    let response = ws::sign_service_response(
        ws::VIEW_PATH,
        ws::request_digest(ws::VIEW_PATH, &request).unwrap(),
        payload,
        &hex::encode(service.to_bytes()),
    )
    .unwrap();
    println!("{}", serde_json::to_string(&response).unwrap());
}
