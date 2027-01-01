//! Reuse the real registration/restart fixture. No owner proof is sent here.
use super::*;
use oasis7_client_api::world_service::{
    SignedServiceResponse,
    participant_discovery::{
        PARTICIPANT_BINDING_PATH, PARTICIPANT_SLOT_PATH, ParticipantBindingRequestV1,
        ParticipantBindingResponseV1, ParticipantBindingStateV1, ParticipantSlotResponseV1,
        ParticipantSlotStateV1, participant_owner_key_digest,
    },
};
use serde_json::Value;

fn observation(
    root: &Path,
    identity: &WorldIdentity,
    signer: &crate::feedback_submit_api::FeedbackSubmitSigner,
    account_id: &str,
    enabled: bool,
) -> ParticipantBindingRequestV1 {
    let current = pin(root, identity);
    let policy = current
        .world
        .capability_revocation_state()
        .participants
        .policy
        .as_ref()
        .unwrap();
    assert_eq!(policy.enabled, enabled);
    let binding = &current.commit.binding;
    let tick = current.world.state().time;
    ParticipantBindingRequestV1 {
        contract_version: 1,
        expected_world: identity.clone(),
        trust_config_ref: signer.public_key_hex.clone(),
        observation_nonce: "ad".repeat(32),
        identity_namespace: policy.identity_namespace.clone(),
        account_id: account_id.into(),
        branch_id: binding.branch_id.clone(),
        reorg_epoch: DecimalU64(binding.reorg_generation),
        policy_generation: DecimalU64(policy.generation),
        valid_from_tick: DecimalU64(tick),
        valid_until_tick: DecimalU64(tick + 16),
    }
}

fn slot(
    endpoint: &str,
    request: &ParticipantBindingRequestV1,
    domain: &str,
    key: u8,
) -> Option<ParticipantSlotStateV1> {
    let signed = sign_read_request(domain, request.clone(), &hex::encode([key; 32])).unwrap();
    let response = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap()
        .post(format!("{endpoint}{PARTICIPANT_SLOT_PATH}"))
        .json(&signed)
        .send()
        .unwrap();
    if response.status().as_u16() != 200 {
        assert_eq!(response.status().as_u16(), 503);
        return None;
    }
    let bytes = response.bytes().unwrap();
    assert!(
        !std::str::from_utf8(&bytes)
            .unwrap()
            .contains(&request.account_id)
    );
    let original: SignedServiceResponse<Value> = serde_json::from_slice(&bytes).unwrap();
    Some(
        ParticipantSlotResponseV1::verify(&signed, &original, &request.trust_config_ref)
            .unwrap()
            .state,
    )
}

pub(super) fn before_registration(
    endpoint: &str,
    root: &Path,
    identity: &WorldIdentity,
    signer: &crate::feedback_submit_api::FeedbackSubmitSigner,
) {
    let request = observation(root, identity, signer, "account-a", true);
    assert_eq!(slot(endpoint, &request, PARTICIPANT_BINDING_PATH, 71), None);
    assert_eq!(slot(endpoint, &request, PARTICIPANT_SLOT_PATH, 72), None);
    let mut stale = request.clone();
    stale.reorg_epoch.0 += 1;
    assert_eq!(slot(endpoint, &stale, PARTICIPANT_SLOT_PATH, 71), None);
    assert_eq!(
        slot(endpoint, &request, PARTICIPANT_SLOT_PATH, 71),
        Some(ParticipantSlotStateV1::Vacant)
    );
}

pub(super) fn exercise(
    endpoint: &str,
    root: &Path,
    identity: &WorldIdentity,
    signer: &crate::feedback_submit_api::FeedbackSubmitSigner,
    receipt: &GameParticipantReceiptV1,
) {
    let request = observation(root, identity, signer, &receipt.account_id, false);
    assert_ne!(
        request.identity_namespace, receipt.identity_namespace,
        "fixture must have rotated the issuer instance"
    );
    let tick = request.valid_from_tick.0;
    assert_eq!(
        slot(endpoint, &request, PARTICIPANT_SLOT_PATH, 71),
        Some(ParticipantSlotStateV1::Bound {
            agent_id: receipt.agent_id.clone(),
            owner_key_digest: participant_owner_key_digest(&receipt.owner_public_key).unwrap(),
            owner_generation: receipt.owner_generation,
            control_generation: DecimalU64(0),
        }),
        "closed registration must still recover a bound participant"
    );
    let http = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let read = |q, key| {
        let signed =
            sign_read_request(PARTICIPANT_BINDING_PATH, q, &hex::encode([key; 32])).unwrap();
        let response = http
            .post(format!("{endpoint}{PARTICIPANT_BINDING_PATH}"))
            .json(&signed)
            .send()
            .unwrap();
        if response.status().as_u16() != 200 {
            assert_eq!(
                response.status().as_u16(),
                503,
                "private rejection must stay generic"
            );
            return None;
        }
        let bytes = response.bytes().unwrap();
        let original: SignedServiceResponse<Value> = serde_json::from_slice(&bytes).unwrap();
        let reply =
            ParticipantBindingResponseV1::verify(&signed, &original, &signer.public_key_hex)
                .unwrap();
        let body = std::str::from_utf8(&bytes).unwrap();
        for private in [
            receipt.account_id.as_str(),
            receipt.owner_public_key.as_str(),
            receipt.client_operation_id.as_str(),
            "starter_oc_claims",
            "game_task_control",
            "owner_binding",
        ] {
            assert!(
                !body.contains(private),
                "binding reply must exclude private fields"
            );
        }
        Some(reply.state)
    };
    let issuer = 71u8;
    assert_eq!(
        read(request.clone(), issuer),
        Some(ParticipantBindingStateV1::Bound {
            agent_id: receipt.agent_id.clone(),
            owner_key_digest: participant_owner_key_digest(&receipt.owner_public_key).unwrap(),
            owner_generation: receipt.owner_generation,
            control_generation: DecimalU64(0),
        })
    );
    assert_eq!(
        read(request.clone(), 72),
        None,
        "even the owner's key cannot sign an issuer read"
    );
    for mutation in 0..7 {
        let mut stale = request.clone();
        match mutation {
            0 => stale.identity_namespace = receipt.identity_namespace.clone(),
            1 => stale.policy_generation.0 -= 1,
            2 => stale.reorg_epoch.0 += 1,
            3 => stale.branch_id.push_str("-other"),
            4 => stale.trust_config_ref = "ab".repeat(32),
            5 => stale.expected_world.genesis_digest.push_str("-other"),
            _ => {
                stale.valid_from_tick = DecimalU64(tick + 1024);
                stale.valid_until_tick = stale.valid_from_tick;
            }
        }
        assert_eq!(
            read(stale, issuer),
            None,
            "mismatched signed context {mutation} cannot authenticate a fresh read"
        );
    }
    let mut missing = request;
    missing.observation_nonce = "ae".repeat(32);
    missing.account_id = "unregistered".into();
    assert_eq!(
        slot(endpoint, &missing, PARTICIPANT_SLOT_PATH, issuer),
        None,
        "closed registration cannot sign a vacancy"
    );
    assert_eq!(
        read(missing, issuer),
        Some(ParticipantBindingStateV1::Unknown),
        "empty registry slot cannot prove absence of an in-flight registration"
    );
}
