//! Real signed profile-2 parent enables formal birth; no synthetic scope token.
use super::*;
use crate::formal_read_fixtures as fixtures;
use crate::{CapabilityGrant, EffectOrigin, ReceiptSigner, RuntimeCommittedTickContext};
use oasis7_formal_protocol::controlled_authority::formal::business_index::BusinessIndexNodeReader;
use oasis7_formal_protocol::controlled_authority::formal::*;
use oasis7_formal_protocol::controlled_authority::replicated_protocol::ArtifactRole;
use std::{collections::BTreeMap, sync::Arc};
struct Empty;
impl BusinessIndexNodeReader for Empty {
    fn read_node(&self, _: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(None)
    }
}
fn formal_world() -> World {
    let (mut world, trust, anchor, proof) = fixtures::actual_world_initial_fixture();
    world.initialize_empty_formal_history().unwrap();
    world
        .capabilities
        .insert("cap".into(), CapabilityGrant::allow_all("cap"));
    world.set_policy(crate::PolicySet {
        rules: vec![crate::PolicyRule {
            when: crate::PolicyWhen {
                effect_kind: Some("http.request".into()),
                origin_kind: None,
                cap_name: Some("cap".into()),
            },
            decision: crate::PolicyDecision::Allow,
        }],
    });
    world.next_intent_id = u64::MAX;
    world.next_intent_id_era = 7;
    attach_signed_profile2_parent(&mut world, trust, &anchor, &proof, Arc::new(Empty));
    let context = RuntimeCommittedTickContext {
        height: 1,
        slot: 0,
        epoch: 0,
        node_block_hash: "a".repeat(64),
        action_root: "fixture".into(),
        authority_node_id: world.tick_consensus_authority_source().into(),
        committed_at_unix_ms: 0,
    };
    world.begin_formal_execution_tick(&context).unwrap();
    world
}
fn attach_signed_profile2_parent(
    world: &mut World,
    mut trust: InitialActivationTrustV1,
    anchor: &VerifiedFormalReadAnchorV1,
    proof: &FormalQualifiedCommitProofV1,
    reader: Arc<dyn BusinessIndexNodeReader + Send + Sync>,
) {
    let bytes = serde_cbor::to_vec(&world.snapshot()).unwrap();
    let root = crate::blake3_hex(&bytes);
    let original = &proof.decision.record;
    let mut activation = SignedInitialActivationV1 {
        signature_hex: String::new(),
        body: InitialActivationBodyV1 {
            schema_version: 1,
            authority: anchor.authority().definition().clone(),
            recovery_policy: anchor.authority().policy().clone(),
            initial_state_root: root.clone(),
            runtime_manifest_digest: original.runtime_manifest_digest.clone(),
            governing_manifest_digest: original.governing_manifest_digest.clone(),
            execution_policy_digest: original.execution_policy_digest.clone(),
            artifact_roots: original.artifact_roots.clone(),
        },
    };
    activation.body.artifact_roots.remove(&ArtifactRole::Input);
    activation.body.authority.profile_version = 2;
    activation.body.initial_state_root = root.clone();
    activation
        .body
        .artifact_roots
        .insert(ArtifactRole::Snapshot, root.clone());
    activation.signature_hex = fixtures::sign(
        initial_activation_signing_bytes(&activation.body).unwrap(),
        9,
    );
    trust.initial_state_root = root.clone();
    let authority = verify_initial_activation(&activation, &trust).unwrap();
    let mut record = proof.decision.record.clone();
    record.original_authority_id = authority.authority_id().unwrap();
    record.activation_ref = authority.activation_ref().into();
    record.before_state_root = root.clone();
    record.after_state_root = root.clone();
    record.artifact_roots = activation.body.artifact_roots.clone();
    record.payload_digest =
        crate::blake3_hex(&initial_activation_input_bytes(&activation).unwrap());
    record
        .artifact_roots
        .insert(ArtifactRole::Input, record.payload_digest.clone());
    let proof = fixtures::qualified_proof(record, None, &authority, None, None, 4, 5, 6);
    let anchor = VerifiedFormalReadAnchorV1::from_initial(&activation, &trust, &proof).unwrap();
    let parent = crate::VerifiedFormalRetainedHistoryParentV1::verify(&anchor, &bytes).unwrap();
    world
        .attach_verified_formal_history(parent, reader)
        .unwrap();
}
#[test]
fn formal_effect_birth_rollover_keeps_same_payload_distinct_and_receipts_scoped() {
    let mut world = formal_world();
    let params =
        serde_json::json!({"target_id":"receiver", "receiver_contract_digest":"b".repeat(64)});
    world
        .emit_effect("http.request", params.clone(), "cap", EffectOrigin::System)
        .unwrap();
    world
        .emit_effect("http.request", params, "cap", EffectOrigin::System)
        .unwrap();
    let first = world.take_next_effect().unwrap();
    let second = world.take_next_effect().unwrap();
    assert_eq!(first.birth_era, Some(7));
    assert_eq!(second.birth_era, Some(8));
    assert_eq!(first.intent_id, format!("intent-{}", u64::MAX));
    assert_eq!(second.intent_id, "intent-1");
    let mut other_era = second.clone();
    other_era.birth_era = Some(7);
    world.pending_effects.push_back(other_era.clone());
    world.take_next_effect().unwrap();
    assert_eq!(world.inflight_effects.len(), 3);
    assert_ne!(other_era.identity_key(), second.identity_key());
    assert_ne!(
        other_era.payload_digest().unwrap(),
        second.payload_digest().unwrap()
    );
    let correct = world
        .receipt_for_effect(&second, "ok".into(), serde_json::json!({}), None)
        .unwrap();
    let key = world.effect_receipt_key(&correct).unwrap();
    assert_eq!(key, second.identity_key());
    let mut wrong = correct.clone();
    wrong.birth_era = None;
    wrong.world = None;
    wrong.intent_payload_digest = None;
    assert_effect_birth_err(
        world.effect_receipt_key(&wrong),
        "world.effect_receipt_key(&wrong)",
    );
    wrong = correct.clone();
    wrong.birth_era = Some(6);
    assert_effect_birth_err(
        world.effect_receipt_key(&wrong),
        "world.effect_receipt_key(&wrong)",
    );
    wrong = correct.clone();
    wrong.world.as_mut().unwrap().chain_id.push('x');
    assert_effect_birth_err(
        world.effect_receipt_key(&wrong),
        "world.effect_receipt_key(&wrong)",
    );
    wrong = correct.clone();
    wrong.intent_payload_digest = Some("c".repeat(64));
    assert_effect_birth_err(
        world.effect_receipt_key(&wrong),
        "world.effect_receipt_key(&wrong)",
    );
    let signer = ReceiptSigner::hmac_sha256(b"secret");
    let signature = signer.sign(&correct, 1, &"d".repeat(64)).unwrap();
    signer
        .verify(&correct, &signature, &BTreeMap::new(), 1, &"d".repeat(64))
        .unwrap();
    for wrong in [
        wrong,
        {
            let mut x = correct.clone();
            x.birth_era = Some(7);
            x
        },
        {
            let mut x = correct.clone();
            x.world.as_mut().unwrap().world_id.push('x');
            x
        },
    ] {
        assert_effect_birth_err(
            signer.verify(&wrong, &signature, &BTreeMap::new(), 1, &"d".repeat(64)),
            "signer .verify(&wrong, &signature, &BTreeMap::new(), 1, &\"d\".repeat(64))",
        );
    }
    let before = serde_cbor::to_vec(&world.snapshot()).unwrap();
    let mut legacy = correct.clone();
    legacy.birth_era = None;
    legacy.world = None;
    legacy.intent_payload_digest = None;
    assert_effect_birth_err(world.ingest_receipt(legacy), "world.ingest_receipt(legacy)");
    assert_eq!(before, serde_cbor::to_vec(&world.snapshot()).unwrap());
    world.set_receipt_signer(signer);
    let receipt_event_id = world.ingest_receipt(correct).unwrap();
    let mut completed = crate::AgentIntentV2 {
        schema_version: 2,
        agent_id: "agent".into(),
        intent_id: "agent-request".into(),
        kind: "chat_instruction".into(),
        summary: "complete".into(),
        target_id: None,
        effect_intent_id: Some(second.intent_id.clone()),
        intent_tick: Some(0),
        world_id: Some("world".into()),
        reorg_epoch: Some(0),
        authority_scope: Some("scope".into()),
        status: "completed".into(),
        source: "player_agent_chat".into(),
        logical_time: 0,
        event_seq: receipt_event_id + 1,
        updated_at: 1,
        receipt_ref: Some(format!("world-event:{receipt_event_id}")),
        reason_code: None,
        reason_summary: None,
        replaced_by: None,
        actor_id: "actor".into(),
        request_digest: "f".repeat(64),
    };
    let event = crate::DomainEvent::AgentIntentTransitioned {
        intent: completed.clone(),
    };
    assert_effect_birth_err(
        world.validate_agent_intent_receipt_reference(&event, Some(receipt_event_id + 1)),
        &format!("old raw AgentIntent reference must not bind a new-era receipt"),
    );
    completed.effect_intent_id = Some(other_era.identity_key());
    let event = crate::DomainEvent::AgentIntentTransitioned {
        intent: completed.clone(),
    };
    assert_effect_birth_err(
        world.validate_agent_intent_receipt_reference(&event, Some(receipt_event_id + 1)),
        &format!("same raw id with wrong era must not complete"),
    );
    completed.effect_intent_id = Some(second.identity_key());
    let event = crate::DomainEvent::AgentIntentTransitioned { intent: completed };
    assert_eq!(
        world
            .validate_agent_intent_receipt_reference(&event, Some(receipt_event_id + 1))
            .unwrap(),
        Some(receipt_event_id)
    );
    assert!(!world.inflight_effects.contains_key(&second.identity_key()));
    assert!(
        world
            .inflight_effects
            .contains_key(&other_era.identity_key())
    );
    let snapshot = world.snapshot();
    let restored = World::from_snapshot(snapshot.clone(), world.journal().clone()).unwrap();
    assert_eq!(
        serde_cbor::to_vec(&snapshot).unwrap(),
        serde_cbor::to_vec(&restored.snapshot()).unwrap()
    );
}
#[test]
fn legacy_effect_none_roundtrips_original_cbor_and_never_guesses_current_era() {
    #[derive(serde::Serialize)]
    struct OldIntent<'a> {
        intent_id: &'a str,
        kind: &'a str,
        params: serde_json::Value,
        cap_ref: &'a str,
        origin: EffectOrigin,
    }
    #[derive(serde::Serialize)]
    struct OldReceipt<'a> {
        intent_id: &'a str,
        status: &'a str,
        payload: serde_json::Value,
        cost_cents: Option<u64>,
        signature: Option<crate::ReceiptSignature>,
    }
    let bytes = serde_cbor::to_vec(&OldIntent {
        intent_id: "intent-1",
        kind: "http.request",
        params: serde_json::json!({}),
        cap_ref: "cap",
        origin: EffectOrigin::System,
    })
    .unwrap();
    let intent: EffectIntent = serde_cbor::from_slice(&bytes).unwrap();
    assert_eq!(intent.birth_era, None);
    assert_eq!(intent.identity_key(), "intent-1");
    assert_eq!(bytes, serde_cbor::to_vec(&intent).unwrap());
    let bytes = serde_cbor::to_vec(&OldReceipt {
        intent_id: "intent-1",
        status: "ok",
        payload: serde_json::json!({}),
        cost_cents: None,
        signature: None,
    })
    .unwrap();
    let receipt: EffectReceipt = serde_cbor::from_slice(&bytes).unwrap();
    assert_eq!(bytes, serde_cbor::to_vec(&receipt).unwrap());
    let mut world = World::new();
    world.next_intent_id_era = 9;
    assert_eq!(world.effect_birth_era_for(9), None);
    world.pending_effects.push_back(intent);
    assert_eq!(world.effect_receipt_key(&receipt).unwrap(), "intent-1");
    let signer = ReceiptSigner::hmac_sha256(b"legacy");
    let signature = signer.sign(&receipt, 1, &"e".repeat(64)).unwrap();
    signer
        .verify(&receipt, &signature, &BTreeMap::new(), 1, &"e".repeat(64))
        .unwrap();
}

#[test]
fn formal_effect_birth_linked_queue_survives_lowered_limit_and_replay_admission() {
    let mut world = formal_world();
    for _ in 0..2 {
        world
            .emit_effect(
                "http.request",
                serde_json::json!({}),
                "cap",
                EffectOrigin::System,
            )
            .unwrap();
    }
    let originals = world.pending_effects.clone();
    for intent in &originals {
        world.capability_effect_receipt_links.insert(
            intent.identity_key(),
            crate::CapabilityEffectReceiptLink {
                authorization_receipt_id: "original-debit".into(),
            },
        );
    }
    world.runtime_memory_limits.max_pending_effects = 1;
    world.enforce_pending_effect_limit();
    assert_eq!(
        world.pending_effects, originals,
        "qualified debit obligations cannot be evicted"
    );
    let mut extra = originals[0].clone();
    extra.intent_id = "intent-99".into();
    assert_effect_birth_err(
        world.push_pending_effect_bounded(extra),
        "world.push_pending_effect_bounded(extra)",
    );
    assert_eq!(world.pending_effects, originals);
}

#[test]
fn paid_tick_append_uses_exact_signed_archive_count_and_hot_boundary() {
    use crate::formal_retained_history::{
        FormalRetainedHistoryRootV1, retained_tick_consensus_leaves,
    };
    use crate::world::tick_consensus::EventTickBlockInputs;
    use oasis7_formal_protocol::controlled_authority::formal::business_index::{
        BusinessIndexDeltaV1, BusinessIndexRootV1,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Archive {
        nodes: BTreeMap<String, Vec<u8>>,
        reads: AtomicUsize,
    }
    impl BusinessIndexNodeReader for Archive {
        fn read_node(&self, digest: &str) -> Result<Option<Vec<u8>>, String> {
            self.reads.fetch_add(1, Ordering::Relaxed);
            Ok(self.nodes.get(digest).cloned())
        }
    }

    let (mut world, trust, anchor, proof) = fixtures::actual_world_initial_fixture();
    for time in [1, 2] {
        world.state.time = time;
        world.record_tick_consensus().unwrap();
    }
    let archived = world.tick_consensus_records.remove(0);
    world.formal_archived_tick_consensus_count = 1;
    let delta = BusinessIndexDeltaV1::build(
        BusinessIndexRootV1::empty().unwrap(),
        retained_tick_consensus_leaves(&archived).unwrap(),
        &Empty,
    )
    .unwrap();
    world.state.retained_history_root =
        Some(FormalRetainedHistoryRootV1::from_index_root(delta.new).unwrap());
    world.refresh_capability_authorization_root().unwrap();
    let archive = Arc::new(Archive {
        nodes: delta
            .node_writes
            .into_iter()
            .map(|node| (node.digest, node.bytes))
            .collect(),
        reads: AtomicUsize::new(0),
    });
    attach_signed_profile2_parent(&mut world, trust, &anchor, &proof, archive.clone());

    let snapshot = blake3::hash(&serde_cbor::to_vec(&world.snapshot()).unwrap())
        .to_hex()
        .to_string();
    let before = archive.reads.load(Ordering::Relaxed);
    let mut charge = |_, _| Ok(());
    assert_effect_birth_err(
        world.qualify_archived_tick_append("different", 3, &mut charge),
        "world .qualify_archived_tick_append(\"different\", 3, &mut charge)",
    );
    assert_effect_birth_err(
        world.qualify_archived_tick_append(&snapshot, 2, &mut charge),
        "world .qualify_archived_tick_append(&snapshot, 2, &mut charge)",
    );
    let error = world
        .qualify_archived_tick_append(&snapshot, 3, &mut |_, _| Err(WorldError::JournalMismatch));
    assert!(matches!(error, Err(WorldError::JournalMismatch)));
    let context = world.prepare_event_tick_context(3, &mut charge).unwrap();
    let candidate = world
        .build_tick_consensus_record_from_event_refs(
            EventTickBlockInputs {
                tick: 3,
                source_node_id: world.tick_consensus_authority_source(),
                submission_role: crate::TickConsensusSubmissionRole::Authority,
                committed_context: None,
                state_root: world.current_state_root_hash().unwrap(),
            },
            std::iter::empty(),
            Some(&context),
            &mut charge,
        )
        .unwrap();
    assert_eq!(candidate.certificate.consensus_height, 3);
    assert_eq!(
        candidate.block.header.parent_hash,
        world.tick_consensus_records[0].certificate.block_hash,
    );
    assert_eq!(archive.reads.load(Ordering::Relaxed), before);
    assert_eq!(world.read_tick_consensus_record(1).unwrap(), Some(archived));

    world.formal_archived_tick_consensus_count = 2;
    assert_effect_birth_err(
        world.qualify_archived_tick_append(&snapshot, 3, &mut charge),
        "world .qualify_archived_tick_append(&snapshot, 3, &mut charge)",
    );
}

fn assert_effect_birth_err<T, E: std::fmt::Display>(result: Result<T, E>, context: &str) {
    let Err(err) = result else {
        panic!("expected effect birth rejection ({context}), got Ok");
    };
    assert!(
        !err.to_string().is_empty(),
        "{context}: empty error message"
    );
}
