//! Receipt closure keeps the checkpoint's map identity through tail replay.
use super::super::*;
use oasis7_world_state::commitment_envelope::{
    AuthorizationRootCommitmentView, compute_authorization_root_hex,
};
use serde_json::json;

fn assert_linked_audit_replay(alias: bool, occupied_inner_id: bool) {
    let mut world = World::new();
    world.add_capability(CapabilityGrant::allow_all("receipt-test"));
    world.set_policy(PolicySet::allow_all());
    let intent_id = world
        .emit_effect(
            "test",
            json!({"requested": true}),
            "receipt-test",
            EffectOrigin::System,
        )
        .expect("create an outstanding effect");
    let mut checkpoint = world.snapshot();
    let inner_id = if alias { "record-id" } else { "audit-key" };
    let audit: CapabilityAuthorizationAuditReceipt = serde_json::from_value(json!({
        "receipt_id": inner_id,
        "subject": {"original": ["subject"]},
        "audience": {},
        "scope_hash": "selected-audit",
        "decision": "accepted",
        "world_head_before": 1,
        "branch_id": "main",
        "finality_epoch": 0,
        "finality_status": "final",
        "state_hash_before": "state",
        "canonical_request_hash": "request",
        "canonical_result_hash": "result"
    }))
    .expect("original audit record");
    checkpoint
        .capability_authorization_receipts
        .insert("audit-key".into(), audit);
    let untouched = occupied_inner_id.then(|| {
        let mut other = checkpoint.capability_authorization_receipts["audit-key"].clone();
        other.scope_hash = "unrelated-audit".into();
        checkpoint
            .capability_authorization_receipts
            .insert(inner_id.into(), other.clone());
        other
    });
    checkpoint.capability_effect_receipt_links.insert(
        intent_id.clone(),
        CapabilityEffectReceiptLink {
            authorization_receipt_id: "audit-key".into(),
        },
    );
    checkpoint.capability_authorization_root =
        compute_authorization_root_hex(&AuthorizationRootCommitmentView {
            grants: &checkpoint.capability_grants_v2,
            revocation: &checkpoint.capability_revocation_state,
            invocation_contexts: &checkpoint.capability_invocation_contexts,
            budget_accounts: &checkpoint.capability_budget_accounts,
            nonce_records: &checkpoint.capability_nonce_records,
            receipts: &checkpoint.capability_authorization_receipts,
            effect_receipt_links: &checkpoint.capability_effect_receipt_links,
        })
        .expect("authenticate the complete checkpoint");
    let expected_count = checkpoint.capability_authorization_receipts.len();
    let mut direct = World::from_snapshot(checkpoint.clone(), world.journal().clone())
        .expect("recover the original checkpoint without normalizing either identity");
    direct
        .ingest_receipt(EffectReceipt {
            birth_era: None,
            world: None,
            intent_payload_digest: None,
            intent_id: intent_id.clone(),
            status: "ok".into(),
            payload: json!({"completed": true}),
            cost_cents: Some(1),
            signature: None,
        })
        .expect("close the linked original effect");
    let replay = World::from_snapshot(checkpoint, direct.journal().clone())
        .expect("replay the actual complete receipt tail");
    let selected = &direct.capability_authorization_receipts()["audit-key"];
    assert_eq!(selected.receipt_id, inner_id);
    assert_eq!(
        selected.committed_effect_receipt_id.as_deref(),
        Some(intent_id.as_str())
    );
    assert!(selected.committed_effect_receipt_ids.contains(&intent_id));
    assert_eq!(
        direct.capability_authorization_receipts().len(),
        expected_count
    );
    if let Some(untouched) = untouched {
        assert_eq!(
            &direct.capability_authorization_receipts()[inner_id],
            &untouched
        );
    } else if alias {
        assert!(
            !direct
                .capability_authorization_receipts()
                .contains_key(inner_id)
        );
    }
    assert_eq!(
        replay.capability_authorization_receipts(),
        direct.capability_authorization_receipts()
    );
    assert_eq!(
        replay.capability_authorization_root(),
        direct.capability_authorization_root()
    );
    assert_eq!(
        replay.capability_effect_receipt_links(),
        direct.capability_effect_receipt_links()
    );
    direct
        .commitment_envelope_v2()
        .expect("live root matches the actual installed records");
    replay
        .commitment_envelope_v2()
        .expect("replayed root matches the actual installed records");
}

#[test]
fn receipt_recovery_preserves_distinct_audit_key_and_record_id() {
    assert_linked_audit_replay(true, false);
}

#[test]
fn receipt_recovery_does_not_overwrite_an_audit_at_the_inner_id() {
    assert_linked_audit_replay(true, true);
}

#[test]
fn receipt_recovery_keeps_matching_audit_identity_behavior() {
    assert_linked_audit_replay(false, false);
}
