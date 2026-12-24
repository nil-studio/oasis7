//! Regression coverage for persisted capability authorization and replay.

use super::super::*;
use super::capability_grant_v2::*;
use oasis7_wasm_abi::{ModuleCallCaller, ModuleCallInput, ModuleEffectIntent, ModuleOutput};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

#[test]
fn authorization_nonce_same_hash_is_idempotent_but_different_hash_conflicts_without_effect() {
    let mut world = fixture_world();
    let grant = signed_grant(grant_json(json!({})));
    let (catalog, response) = prepared_invocation(
        &world,
        &grant,
        catalog_json(json!({})),
        response_json(json!({})),
    );
    install_invocation_context(&mut world, &grant, &catalog, &response);
    let mut sandbox = RecordingSandbox::default();
    let first = execute_without_invocation_context(
        &mut world,
        grant.clone(),
        catalog.clone(),
        response.clone(),
        &mut sandbox,
    )
    .expect("first exact request");
    let second = execute_without_invocation_context(
        &mut world,
        grant.clone(),
        catalog.clone(),
        response.clone(),
        &mut sandbox,
    )
    .expect("same request is idempotent");
    assert_eq!(first.receipt_id, second.receipt_id);
    assert_eq!(second.decision, "idempotent");
    assert_eq!(sandbox.calls, 1);

    let mut conflict_response = response;
    conflict_response.envelope.payload = vec![123, 34, 120, 34, 125];
    let error = execute_without_invocation_context(
        &mut world,
        grant,
        catalog,
        conflict_response,
        &mut sandbox,
    )
    .expect_err("same nonce with a different request hash must conflict");
    assert!(matches!(error, WorldError::CapabilityNonceConflict { .. }));
    assert_eq!(sandbox.calls, 1);
}

#[test]
#[allow(deprecated)]
fn capability_authority_install_rejects_unverified_finality_metadata() {
    let mut world = World::new();
    let signing_key = capability_issuer_signing_key();
    let record = CapabilityAuthorityRecord {
        issuer_id: ISSUER_ID.to_string(),
        issuer_kind: "governance".to_string(),
        key_id: "governance-key-1".to_string(),
        public_key_hex: hex::encode(signing_key.verifying_key().to_bytes()),
        issuer_key_epoch: 3,
        governance_epoch: 9,
        finalized_receipt_id: "unverified-receipt".to_string(),
        authority_rotation_receipt_id: None,
        world_id: WORLD_ID.to_string(),
        branch_id: BRANCH_ID.to_string(),
        finality_epoch: 4,
        finality_block_hash: "forged-finality-block".to_string(),
        finality_status: "finalized".to_string(),
        revocation_epoch: 2,
        revoked_grant_ids: BTreeSet::new(),
        superseded_by: BTreeMap::new(),
    };

    let error = world
        .install_capability_authority_record(record)
        .expect_err("caller-supplied finalized metadata must not create a trust root");
    assert!(matches!(
        error,
        WorldError::CapabilityAuthorizationDenied { .. }
    ));
    assert!(
        world
            .capability_revocation_state()
            .authority_records
            .is_empty()
    );
}

#[test]
fn capability_authority_install_rejects_verified_finality_metadata_mismatch() {
    let cases = [
        ("receipt", "forged-receipt", BRANCH_ID, "block-hash-4"),
        ("branch", "finality-9", "forged-branch", "block-hash-4"),
        ("block", "finality-9", BRANCH_ID, "forged-block"),
        ("issuer key epoch", "finality-9", BRANCH_ID, "block-hash-4"),
        ("governance epoch", "finality-9", BRANCH_ID, "block-hash-4"),
        ("rotated key", "finality-9", BRANCH_ID, "block-hash-4"),
    ];
    let base_world = World::new();
    for (index, (label, receipt_id, branch_id, block_hash)) in cases.into_iter().enumerate() {
        let mut world = base_world.clone();
        let error = install_test_capability_authority_with_metadata(
            &mut world,
            BTreeSet::new(),
            receipt_id,
            branch_id,
            block_hash,
            if index == 3 { 4 } else { 3 },
            if index == 4 { 10 } else { 9 },
            label == "rotated key",
        )
        .expect_err(label);
        assert!(
            matches!(error, WorldError::CapabilityAuthorizationDenied { .. }),
            "{label} mismatch must be denied, got {error:?}"
        );
    }
}

#[test]
fn authority_replay_rejects_record_without_finality_proof() {
    let snapshot = World::new().snapshot();
    let record = CapabilityAuthorityRecord {
        issuer_id: ISSUER_ID.to_string(),
        issuer_kind: "governance".to_string(),
        key_id: "governance-key-1".to_string(),
        public_key_hex: "11".repeat(32),
        issuer_key_epoch: 3,
        governance_epoch: 9,
        finalized_receipt_id: "finality-9".to_string(),
        authority_rotation_receipt_id: None,
        world_id: WORLD_ID.to_string(),
        branch_id: BRANCH_ID.to_string(),
        finality_epoch: 4,
        finality_block_hash: "block-hash-4".to_string(),
        finality_status: "finalized".to_string(),
        revocation_epoch: 2,
        revoked_grant_ids: BTreeSet::new(),
        superseded_by: BTreeMap::new(),
    };
    let certificate = GovernanceFinalityCertificate {
        proposal_id: 0,
        manifest_hash: String::new(),
        consensus_height: 0,
        epoch_id: 0,
        validator_set_hash: String::new(),
        stake_root: String::new(),
        threshold_bps: 0,
        min_unique_signers: 0,
        threshold: 0,
        signatures: BTreeMap::new(),
    };
    let events = [
        (
            "record-only",
            CapabilityAuthorizationEvent::AuthorityInstalled {
                record: record.clone(),
            },
        ),
        (
            "certificate-only",
            CapabilityAuthorizationEvent::AuthorityInstalledWithFinality {
                record,
                certificate,
            },
        ),
    ];
    for (label, authorization_event) in events {
        let mut replay_snapshot = snapshot.clone();
        let mut journal = Journal::new();
        journal.append(WorldEvent {
            id: 1,
            time: 0,
            caused_by: None,
            body: WorldEventBody::CapabilityAuthorization(authorization_event),
        });
        replay_snapshot.last_event_id = 0;
        let error = World::from_snapshot(replay_snapshot, journal).expect_err(label);
        assert!(matches!(
            error,
            WorldError::CapabilityAuthorizationDenied { .. }
        ));
    }
}

#[test]
fn capability_invocation_context_allows_two_distinct_nonces_for_one_grant() {
    let mut world = fixture_world();
    let grant = signed_grant(grant_json(json!({"issued_at_tick": 0})));
    let catalog = prepared_catalog(&world, &grant, catalog_json(json!({})));
    let response = prepared_response(response_json(json!({})), &catalog);
    let mut second_response = response.clone();
    second_response.response_nonce = "response-2".to_string();

    install_invocation_context(&mut world, &grant, &catalog, &response);
    install_invocation_context(&mut world, &grant, &catalog, &second_response);

    assert_eq!(world.capability_invocation_contexts().len(), 2);
    assert!(
        world
            .capability_invocation_contexts()
            .values()
            .any(|context| context.response_nonce == "response-1")
    );
    assert!(
        world
            .capability_invocation_contexts()
            .values()
            .any(|context| context.response_nonce == "response-2")
    );
}

#[test]
fn trusted_executor_replays_stale_snapshot_authz_tail_exactly_once() {
    let mut world = fixture_world();
    let grant = signed_grant(grant_json(json!({
        "issued_at_tick": 0,
        "scope": {
            "entity_selector": null,
            "resource_selector": null
        }
    })));
    install_budget_for_grant(&mut world, &grant, 128);
    let (catalog, response) = prepared_invocation(
        &world,
        &grant,
        catalog_json(json!({})),
        response_json(json!({
            "subject": {
                "kind": "agent",
                "agent_id": SUBJECT_ID,
                "owner_binding": "owner-7",
                "generation": 1
            }
        })),
    );
    install_invocation_context(&mut world, &grant, &catalog, &response);
    let stale_snapshot = world.snapshot();
    let mut sandbox = RecordingSandbox::default();
    let first = execute_without_invocation_context(
        &mut world,
        grant.clone(),
        catalog.clone(),
        response.clone(),
        &mut sandbox,
    )
    .expect("first command should commit before the simulated crash");
    let committed_journal = world.journal().clone();

    let mut restored = World::from_snapshot(stale_snapshot, committed_journal)
        .expect("stale snapshot plus journal tail should recover");
    assert_eq!(
        restored.capability_grants_v2().get(&grant.grant_id),
        world.capability_grants_v2().get(&grant.grant_id)
    );
    assert_eq!(
        restored.capability_nonce_records(),
        world.capability_nonce_records()
    );
    assert_eq!(
        restored.capability_authorization_receipts(),
        world.capability_authorization_receipts()
    );
    assert_eq!(
        restored.capability_budget_accounts(),
        world.capability_budget_accounts()
    );

    let mut retry_sandbox = RecordingSandbox::default();
    let retry = execute_without_invocation_context(
        &mut restored,
        grant,
        catalog,
        response,
        &mut retry_sandbox,
    )
    .expect("replayed command must be idempotent, not re-executed");
    assert_eq!(retry.decision, "idempotent");
    assert_eq!(retry.receipt_id, first.receipt_id);
    assert_eq!(retry_sandbox.calls, 0);
}

#[test]
fn trusted_executor_replays_effect_receipt_ack_after_closure_window_exactly_once() {
    let mut world = fixture_world();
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
                kind: "weather.publish".to_string(),
                params: json!({"station": "station-1"}),
                cap_ref: effect_grant.grant_id.clone(),
                cap_slot: None,
            }],
            emits: Vec::new(),
            tick_lifecycle: None,
            output_bytes: 64,
        },
    };

    let authorization =
        execute_without_invocation_context(&mut world, grant, catalog, response, &mut sandbox)
            .expect("effect-producing command should commit before the receipt window");
    let intent = world
        .take_next_effect()
        .expect("committed effect should be dispatched before receipt acknowledgement");
    let stale_snapshot = world.snapshot();
    let journal_before_receipt = world.journal().clone();
    let receipt = EffectReceipt {
        birth_era: None,
        world: None,
        intent_payload_digest: None,
        intent_id: intent.intent_id.clone(),
        status: "ok".to_string(),
        payload: json!({"published": true}),
        cost_cents: Some(1),
        signature: None,
    };

    world
        .ingest_receipt(receipt.clone())
        .expect("live receipt ingestion should close authorization and acknowledge effect");
    let mut closure_only_journal = world.journal().clone();
    let acknowledgement = closure_only_journal
        .events
        .pop()
        .expect("receipt acknowledgement event should be journaled last");
    let signed_receipt = match acknowledgement.body {
        WorldEventBody::ReceiptAppended(receipt) => receipt,
        body => panic!("expected receipt acknowledgement, got {body:?}"),
    };
    assert_eq!(
        closure_only_journal.events.len(),
        journal_before_receipt.events.len() + 1,
        "the simulated crash preserves the authorization closure but not receipt acknowledgement"
    );
    assert!(closure_only_journal.events.iter().any(|event| matches!(
        &event.body,
        WorldEventBody::CapabilityAuthorization(
            CapabilityAuthorizationEvent::EffectReceiptCommitted { intent_id, .. }
        ) if intent_id == &intent.intent_id
    )));

    let mut recovered = World::from_snapshot(stale_snapshot, closure_only_journal)
        .expect("recovery should replay the durable authorization closure");
    recovered.set_receipt_signer(signer);
    let recovered_audit = recovered
        .capability_authorization_receipts()
        .get(&authorization.receipt_id)
        .expect("authorization audit receipt survives the crash window");
    assert_eq!(
        recovered_audit.committed_effect_receipt_id.as_deref(),
        Some(intent.intent_id.as_str())
    );
    assert!(
        !recovered
            .capability_effect_receipt_links()
            .contains_key(&intent.intent_id)
    );

    recovered
        .ingest_receipt(signed_receipt)
        .expect("receipt acknowledgement should remain retryable after closure replay");
    assert_eq!(
        recovered
            .journal()
            .events
            .iter()
            .filter(|event| matches!(
                &event.body,
                WorldEventBody::CapabilityAuthorization(
                    CapabilityAuthorizationEvent::EffectReceiptCommitted { intent_id, .. }
                ) if intent_id == &intent.intent_id
            ))
            .count(),
        1,
        "receipt retry must not duplicate authorization closure"
    );
    assert_eq!(
        recovered
            .journal()
            .events
            .iter()
            .filter(|event| matches!(
                &event.body,
                WorldEventBody::ReceiptAppended(receipt) if receipt.intent_id == intent.intent_id
            ))
            .count(),
        1,
        "receipt acknowledgement is appended exactly once"
    );
    assert!(
        !recovered
            .capability_effect_receipt_links()
            .contains_key(&intent.intent_id)
    );
}

#[test]
fn trusted_executor_replays_multi_effect_receipt_closure_exactly_once() {
    let effect_grant = signed_effect_grant_with_selectors();
    let mut world = fixture_world_with_revocations_and_budget_and_effect_grant(
        BTreeSet::new(),
        128,
        effect_grant.clone(),
    );
    let grant = signed_grant(grant_json(json!({})));
    let (catalog, response) = prepared_invocation(
        &world,
        &grant,
        catalog_json(json!({})),
        response_json(json!({})),
    );
    install_invocation_context(&mut world, &grant, &catalog, &response);
    let mut sandbox = ConfiguredSandbox {
        calls: 0,
        output: ModuleOutput {
            new_state: Some(vec![0x9a]),
            effects: vec![
                ModuleEffectIntent {
                    kind: "weather.publish".to_string(),
                    params: json!({"entity_id": "station-1", "resource_id": "weather.read"}),
                    cap_ref: effect_grant.grant_id.clone(),
                    cap_slot: None,
                },
                ModuleEffectIntent {
                    kind: "weather.publish".to_string(),
                    params: json!({"entity_id": "station-1", "resource_id": "weather.read"}),
                    cap_ref: effect_grant.grant_id,
                    cap_slot: None,
                },
            ],
            emits: Vec::new(),
            tick_lifecycle: None,
            output_bytes: 0,
        },
    };

    let authorization =
        execute_without_invocation_context(&mut world, grant, catalog, response, &mut sandbox)
            .expect("multi-effect command should commit");
    let first = world.take_next_effect().expect("first effect is queued");
    let second = world.take_next_effect().expect("second effect is queued");
    assert_ne!(first.intent_id, second.intent_id);
    assert_eq!(
        world
            .capability_effect_receipt_links()
            .values()
            .filter(|link| link.authorization_receipt_id == authorization.receipt_id)
            .count(),
        2,
        "both effects remain linked until their own receipts arrive"
    );

    let stale_snapshot = world.snapshot();
    let journal_before_receipt = world.journal().clone();
    let first_receipt = EffectReceipt {
        birth_era: None,
        world: None,
        intent_payload_digest: None,
        intent_id: first.intent_id.clone(),
        status: "ok".to_string(),
        payload: json!({"published": true, "effect": 1}),
        cost_cents: Some(1),
        signature: None,
    };
    let second_receipt = EffectReceipt {
        birth_era: None,
        world: None,
        intent_payload_digest: None,
        intent_id: second.intent_id.clone(),
        status: "ok".to_string(),
        payload: json!({"published": true, "effect": 2}),
        cost_cents: Some(1),
        signature: None,
    };

    world
        .ingest_receipt(first_receipt.clone())
        .expect("first linked effect receipt should close independently");
    let mut closure_only_journal = world.journal().clone();
    let signed_first_receipt = match closure_only_journal
        .events
        .pop()
        .expect("first receipt acknowledgement event")
        .body
    {
        WorldEventBody::ReceiptAppended(receipt) => receipt,
        body => panic!("expected first receipt acknowledgement, got {body:?}"),
    };
    assert_eq!(
        closure_only_journal.events.len(),
        journal_before_receipt.events.len() + 1,
        "the crash window preserves one closure but not its external acknowledgement"
    );

    let mut recovered = World::from_snapshot(stale_snapshot, closure_only_journal)
        .expect("replay should preserve the first effect closure and second pending link");
    let recovered_audit = recovered
        .capability_authorization_receipts()
        .values()
        .next()
        .expect("authorization audit receipt survives replay");
    assert_eq!(
        recovered_audit.committed_effect_receipt_ids,
        BTreeSet::from([first.intent_id.clone()]),
        "replayed closure records exactly the first effect"
    );
    assert!(
        !recovered
            .capability_effect_receipt_links()
            .contains_key(&first.intent_id)
    );
    assert!(
        recovered
            .capability_effect_receipt_links()
            .contains_key(&second.intent_id)
    );

    recovered
        .ingest_receipt(signed_first_receipt)
        .expect("receipt acknowledgement should remain retryable after closure replay");
    recovered
        .ingest_receipt(second_receipt)
        .expect("second linked effect receipt should close independently");
    assert!(
        recovered
            .capability_effect_receipt_links()
            .values()
            .all(|link| link.authorization_receipt_id != authorization.receipt_id),
        "all links for one authorization receipt must close"
    );
    let recovered_audit = recovered
        .capability_authorization_receipts()
        .get(&authorization.receipt_id)
        .expect("authorization audit receipt remains durable");
    assert_eq!(
        recovered_audit.committed_effect_receipt_ids,
        BTreeSet::from([first.intent_id.clone(), second.intent_id.clone()]),
        "replay records every effect closure without overwriting prior receipts"
    );
    assert_eq!(
        recovered
            .journal()
            .events
            .iter()
            .filter(|event| matches!(
                &event.body,
                WorldEventBody::CapabilityAuthorization(
                    CapabilityAuthorizationEvent::EffectReceiptCommitted { intent_id, .. }
                ) if intent_id == &first.intent_id || intent_id == &second.intent_id
            ))
            .count(),
        2,
        "each effect gets exactly one durable authorization closure"
    );
}

#[path = "capability_grant_v2_regressions_tail.rs"]
mod tail;
