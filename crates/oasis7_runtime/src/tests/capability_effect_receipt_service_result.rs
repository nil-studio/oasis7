//! Public receipt closure must preserve the canonical authority-root contract.
use super::super::*;
use super::capability_grant_v2::*;
use crate::service_admission::*;
use oasis7_client_api::world_service::sign_read_request;
use oasis7_proto::player_auth::sign_agent_chat_auth_proof;
use oasis7_proto::viewer::AgentChatRequest;
use oasis7_wasm_abi::{ModuleEffectIntent, ModuleOutput};
use serde_json::json;

fn record_chat_result(world: &mut World) -> String {
    let private = hex::encode([71u8; 32]);
    let public = sign_read_request("fixture", (), &private)
        .unwrap()
        .subject_public_key;
    world.submit_action(Action::ClaimStarterOc {
        agent_id: SUBJECT_ID.into(),
        player_id: "owner-7".into(),
        public_key: Some(public.clone()),
        sybil_attestation: None,
    });
    world.step().unwrap();
    world
        .bind_cognition_runtime(WORLD_ID, BRANCH_ID, 0, None, "pending", 0)
        .unwrap();
    let mut request = AgentChatRequest {
        agent_id: SUBJECT_ID.into(),
        message: "observe the station".into(),
        player_id: Some("owner-7".into()),
        public_key: Some(public.clone()),
        auth: None,
        intent_tick: Some(world.state().time),
        intent_seq: Some(1),
        world_id: Some(WORLD_ID.into()),
        reorg_epoch: Some(0),
        authority_scope: Some("player_agent_chat".into()),
        replaces_intent_id: None,
        canonical_authority: Some(oasis7_proto::viewer::CanonicalAgentChatAuthorityV1 {
            branch_id: BRANCH_ID.into(),
            agent_identity_generation: 1,
        }),
    };
    request.auth = Some(sign_agent_chat_auth_proof(&request, 1, &public, &private).unwrap());
    let payload = WorldServicePayloadV1::AgentChat(request.clone());
    let correlation = derive_correlation(
        WorldIdentity {
            world_id: WORLD_ID.into(),
            genesis_digest: "fixture".into(),
        },
        &payload,
    )
    .unwrap();
    let key = correlation::key_digest(&correlation.key).unwrap();
    let receipt = world.apply_authenticated_agent_chat(&request).unwrap();
    world
        .record_world_service_result(CanonicalIntentResultV1 {
            request: SubmitIntentRequest {
                contract_version: 1,
                correlation,
                deadline_unix_ms: None,
                signed_payload: payload,
            },
            action_id: 1,
            committed_height: 1,
            receipt,
            rejected: None,
        })
        .unwrap();
    key
}

#[test]
fn linked_receipt_after_service_result_keeps_authority_root_and_replays_once() {
    let mut world = fixture_world();
    let result_key = record_chat_result(&mut world);
    let result = world.capability_revocation_state().world_service_results[&result_key].clone();
    world
        .commitment_envelope_v2()
        .expect("valid service result before effect closure");
    let signer = ReceiptSigner::hmac_sha256(b"capability-receipt-test-key");
    world.set_receipt_signer(signer.clone());
    let grant = signed_grant(grant_json(json!({})));
    let (catalog, response) = prepared_invocation(
        &world,
        &grant,
        catalog_json(json!({})),
        response_json(json!({})),
    );
    install_invocation_context(&mut world, &grant, &catalog, &response);
    let effect_grant = signed_effect_grant();
    let mut sandbox = ConfiguredSandbox {
        calls: 0,
        output: ModuleOutput {
            new_state: Some(vec![0x99]),
            effects: vec![ModuleEffectIntent {
                kind: "weather.publish".into(),
                params: json!({"station":"station-1"}),
                cap_ref: effect_grant.grant_id,
                cap_slot: None,
            }],
            emits: Vec::new(),
            tick_lifecycle: None,
            output_bytes: 64,
        },
    };
    let authorization =
        execute_without_invocation_context(&mut world, grant, catalog, response, &mut sandbox)
            .unwrap();
    let intent = world.take_next_effect().unwrap();
    let before_receipt = world.snapshot();
    world
        .ingest_receipt(EffectReceipt {
            birth_era: None,
            world: None,
            intent_payload_digest: None,
            intent_id: intent.intent_id.clone(),
            status: "ok".into(),
            payload: json!({"published":true}),
            cost_cents: Some(1),
            signature: None,
        })
        .expect("linked receipt must commit with a service result present");
    let committed = world
        .commitment_envelope_v2()
        .expect("receipt closure must use the canonical authority root");
    assert_eq!(
        world.capability_revocation_state().world_service_results[&result_key],
        result
    );
    assert!(
        !world
            .capability_effect_receipt_links()
            .contains_key(&intent.intent_id)
    );
    assert_eq!(
        world.capability_authorization_receipts()[&authorization.receipt_id]
            .committed_effect_receipt_id
            .as_deref(),
        Some(intent.intent_id.as_str())
    );
    let signed_receipt = match &world.journal().events.last().unwrap().body {
        WorldEventBody::ReceiptAppended(receipt) => receipt.clone(),
        body => panic!("expected receipt acknowledgement, got {body:?}"),
    };
    let journal = world.journal().clone();
    let fully_recovered = World::from_snapshot(before_receipt.clone(), journal.clone())
        .expect("replay the actual linked receipt events");
    assert_eq!(fully_recovered.commitment_envelope_v2().unwrap(), committed);
    // Retry the existing supported crash window: the authorization closure is
    // durable, while ReceiptAppended has not yet reached the journal.
    let mut closure_only = journal;
    assert!(matches!(
        closure_only.events.pop().unwrap().body,
        WorldEventBody::ReceiptAppended(_)
    ));
    let mut recovered = World::from_snapshot(before_receipt, closure_only)
        .expect("replay the authorization closure before acknowledgement");
    recovered.set_receipt_signer(signer);
    recovered
        .ingest_receipt(signed_receipt)
        .expect("retry original acknowledgement");
    assert_eq!(recovered.commitment_envelope_v2().unwrap(), committed);
    assert_eq!(
        recovered
            .capability_revocation_state()
            .world_service_results[&result_key],
        result
    );
    assert_eq!(
        recovered
            .journal()
            .events
            .iter()
            .filter(|event| matches!(
                &event.body, WorldEventBody::CapabilityAuthorization(
                    CapabilityAuthorizationEvent::EffectReceiptCommitted { intent_id, .. }
                ) if intent_id == &intent.intent_id
            ))
            .count(),
        1
    );
    assert_eq!(recovered.journal().events.iter().filter(|event| matches!(
        &event.body, WorldEventBody::ReceiptAppended(receipt) if receipt.intent_id == intent.intent_id
    )).count(), 1);
}
