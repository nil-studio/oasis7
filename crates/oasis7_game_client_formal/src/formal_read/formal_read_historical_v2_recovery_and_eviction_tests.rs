use super::*;
use crate::remote_world_service::{FormalReadTrustConfigV1, WorldServiceClientConfig};
use oasis7_client_api::world_service::WorldIdentity;
use std::time::Duration;

type RemoteWorldServiceClient =
    crate::remote_world_service::RemoteWorldServiceReader<WorldServiceProjection>;

#[test]
fn e2_recovery_result_remains_readable_after_e2_and_e3_normal_commits() {
    let (world, trust, anchor, _) = profile2_initial_fixture();
    let original = anchor.authority();
    let projection_root = fixtures::protocol_world::commitments_for_world(&world)
        .unwrap()
        .root()
        .unwrap();
    let frozen_body = FormalFrozenBodyV1 {
        schema_version: 1,
        world: original.definition().world.clone(),
        authority_id: original.authority_id().unwrap(),
        epoch: original.definition().epoch,
        activation_ref: original.activation_ref().to_owned(),
        parent: anchor.head().head(),
        next_position: anchor.head().record().position + 1,
        request_digest: h(60),
        payload_digest: h(61),
        runtime_manifest_digest: anchor.head().record().runtime_manifest_digest.clone(),
        governing_manifest_digest: anchor.head().record().governing_manifest_digest.clone(),
        execution_policy_digest: anchor.head().record().execution_policy_digest.clone(),
        pre_state_root: anchor.head().record().after_state_root.clone(),
        frozen_material_digest: h(62),
        handoff: None,
    };
    let reservation_id = frozen_body.reservation_id().unwrap();
    let frozen_receipt = |role, binding: &EndpointSignerBindingV1, key_id| {
        let body = FormalFrozenReceiptBodyV1 {
            authority_id: original.authority_id().unwrap(),
            role,
            instance_digest: binding.instance.digest().unwrap(),
            reservation_id: reservation_id.clone(),
        };
        FormalFrozenReceiptV1 {
            signature_hex: sign(frozen_receipt_signing_bytes(&body).unwrap(), key_id),
            body,
        }
    };
    let frozen = FormalFrozenCertificateV1 {
        reservation: SignedFormalFrozenV1 {
            signature_hex: sign(frozen_signing_bytes(&frozen_body).unwrap(), 4),
            body: frozen_body.clone(),
        },
        primary: frozen_receipt(EndpointRole::Primary, &original.definition().primary, 5),
        replica: frozen_receipt(EndpointRole::Replica, &original.definition().replica, 6),
    };
    let minimum = issuer::IssuerAnchorV1::initial(original.policy()).unwrap();
    let next2 = super::super::successor(original, 2, 13, 14, 15, 2);
    let (recovery2_step, issuer_anchor2) = super::super::recovery_step(
        original,
        anchor.head(),
        next2,
        RecoveryTailWitnessV1::Frozen(frozen.clone()),
        None,
        1,
        minimum,
        [5, 6],
    );
    let mut reader = FormalReadVerifier::new(&trust, anchor.clone()).unwrap();
    reader
        .replay_history_steps(&[FormalReadStepV1::Recovery(Box::new(recovery2_step))])
        .unwrap();
    let recovery2 = reader.pending.as_ref().unwrap().clone();

    let mut record = anchor.head().record().clone();
    record.kind = FormalRecordKindV1::Execution;
    record.position = frozen_body.next_position;
    record.parent_record_id = frozen_body.parent.record_id.clone();
    record.request_digest = frozen_body.request_digest.clone();
    record.payload_digest = frozen_body.payload_digest.clone();
    record.frozen_reservation_id = Some(reservation_id);
    record.runtime_manifest_digest = frozen_body.runtime_manifest_digest.clone();
    record.governing_manifest_digest = frozen_body.governing_manifest_digest.clone();
    record.execution_policy_digest = frozen_body.execution_policy_digest.clone();
    record.before_state_root = frozen_body.pre_state_root.clone();
    record.after_state_root = h(63);
    record.action_root = h(64);
    record.event_root = h(65);
    record.result_root = h(66);
    record.projection_root = projection_root.clone();
    record.artifact_roots.insert(
        ArtifactRole::ExecutionManifest,
        frozen_body.runtime_manifest_digest.clone(),
    );
    let candidate = SignedCanonicalCandidateV1 {
        writer_signature_hex: sign(canonical_candidate_signing_bytes(&record).unwrap(), 13),
        record,
    };
    let context = verify_formal_candidate(
        &candidate,
        Some(&frozen),
        original,
        Some(anchor.head()),
        Some(&recovery2),
        FormalCompletionBranchV1::ReplayFrozen,
    )
    .unwrap();
    let final_receipt = |role, key_id| {
        let body = context.receipt_body(role).unwrap();
        FormalFinalReceiptV1 {
            signature_hex: sign(formal_final_receipt_signing_bytes(&body).unwrap(), key_id),
            body,
        }
    };
    let decision = FormalDecisionProofV1 {
        schema_version: 1,
        record: candidate.record.clone(),
        branch: FormalCompletionBranchV1::ReplayFrozen,
        writer_signature_hex: candidate.writer_signature_hex.clone(),
        frozen: Some(frozen),
        primary: final_receipt(EndpointRole::Primary, 14),
        replica: final_receipt(EndpointRole::Replica, 15),
    };
    let verified_decision =
        verify_formal_decision(&decision, original, Some(anchor.head()), Some(&recovery2)).unwrap();
    let completion_receipt = |role, key_id| {
        let body = verified_decision.complete_receipt_body(role).unwrap();
        FormalProofCompleteReceiptV1 {
            signature_hex: sign(formal_proof_complete_signing_bytes(&body).unwrap(), key_id),
            body,
        }
    };
    let e2_recovery_proof = FormalQualifiedCommitProofV1 {
        schema_version: 1,
        decision,
        primary_complete: completion_receipt(EndpointRole::Primary, 14),
        replica_complete: completion_receipt(EndpointRole::Replica, 15),
    };
    reader
        .replay_history_steps(&[FormalReadStepV1::Commit(Box::new(
            e2_recovery_proof.clone(),
        ))])
        .unwrap();

    // Verify the original signed recovery proof against a separately pinned
    // digest and the client's actually replayed predecessor, never a DTO.
    let independent_proof_digest = formal_qualified_proof_digest(&e2_recovery_proof).unwrap();
    let cut = reader
        .verify_original_recovery_historical_cut(&e2_recovery_proof, &independent_proof_digest)
        .unwrap();
    assert_eq!(cut.cut().record(), &e2_recovery_proof.decision.record);
    assert_formal_read_historical_v2_err(
        reader.verify_original_recovery_historical_cut(&e2_recovery_proof, &h(200)),
        "reader .verify_original_recovery_historical_cut(&e2_recovery_proof, &h(2",
    );
    let mut invalid_original = e2_recovery_proof.clone();
    invalid_original.primary_complete.signature_hex = "00".repeat(64);
    let corrupted_digest = formal_qualified_proof_digest(&invalid_original).unwrap();
    assert_formal_read_historical_v2_err(
        reader.verify_original_recovery_historical_cut(&invalid_original, &corrupted_digest),
        "reader .verify_original_recovery_historical_cut(&invalid_original, &corr",
    );
    assert_formal_read_historical_v2_err(
        reader
            .verify_original_recovery_historical_cut(&invalid_original, &independent_proof_digest),
        "reader .verify_original_recovery_historical_cut(&invalid_original, &inde",
    );

    let old_cut = FormalHistoricalCutV1::from_proof(&e2_recovery_proof).unwrap();
    let leaf = old_cut.leaf().unwrap();
    let delta = BusinessIndexDeltaV1::build(
        BusinessIndexRootV1::empty().unwrap(),
        vec![leaf.clone()],
        &EmptyIndexNodes,
    )
    .unwrap();
    let descriptor = delta.new.clone();
    let result_root = descriptor.canonical_result_root().unwrap();
    let nodes = memory_index_nodes(delta.node_writes);
    let e2_normal = normal_execution_proof_with_signers(
        reader.current.authority(),
        reader.current.head(),
        67,
        result_root.clone(),
        &projection_root,
        [13, 14, 15],
    );
    reader
        .replay_history_steps(&[FormalReadStepV1::Commit(Box::new(e2_normal))])
        .unwrap();

    let next3 = super::super::successor(reader.current.authority(), 3, 23, 24, 25, 4);
    let (recovery3_step, _) = super::super::recovery_step(
        reader.current.authority(),
        reader.current.head(),
        next3,
        RecoveryTailWitnessV1::Empty,
        None,
        2,
        issuer_anchor2,
        [14, 15],
    );
    reader
        .replay_history_steps(&[FormalReadStepV1::Recovery(Box::new(recovery3_step))])
        .unwrap();
    let e3_normal = normal_execution_proof_with_signers(
        reader.current.authority(),
        reader.current.head(),
        68,
        result_root,
        &projection_root,
        [23, 24, 25],
    );
    reader
        .replay_history_steps(&[FormalReadStepV1::Commit(Box::new(e3_normal))])
        .unwrap();

    let inclusion = descriptor.prove(&leaf.key_digest, &nodes).unwrap();
    let historical = VerifiedHistoricalCutInclusionV2::verify(
        &reader.current,
        &descriptor,
        &inclusion,
        e2_recovery_proof.decision.record.position,
    )
    .unwrap();
    let contexts: Vec<_> = reader
        .verified_recovery_contexts
        .iter()
        .map(|(recovery, predecessor)| (recovery, predecessor))
        .collect();
    let committed = historical
        .qualify_with_verified_recovery_contexts(&reader.current, &contexts)
        .unwrap();
    let old_anchor = VerifiedFormalReadAnchorV1::from_committed_historical_recovery_cut(
        &reader.current,
        &committed,
    )
    .unwrap();
    let (old_request, old_response) = super::super::response(
        &world,
        &old_anchor,
        FormalReadHistoryV1 {
            schema_version: 1,
            steps: Vec::new(),
        },
    );
    let old = reader
        .verify_committed_historical_view(&historical, &old_response, &old_request, &public(7))
        .unwrap();
    assert_eq!(old.commit().record(), &e2_recovery_proof.decision.record);
    // After a later signed E3 recovery, historical E2 stays verifiable under
    // the same original source pin. No current writer authority is changed.
    assert_eq!(
        reader
            .verify_original_recovery_historical_cut(&e2_recovery_proof, &independent_proof_digest)
            .unwrap()
            .cut()
            .head(),
        old.commit().head()
    );

    let truncated_contexts = &contexts[..1];
    assert_formal_read_historical_v2_err(
        historical.qualify_with_verified_recovery_contexts(&reader.current, truncated_contexts),
        "historical .qualify_with_verified_recovery_contexts(&reader.current, tru",
    );
}

#[test]
fn historical_normal_lookup_survives_qualification_cache_eviction() {
    let (world, trust, anchor, _initial_proof) = profile2_initial_fixture();
    let projection_root = fixtures::protocol_world::commitments_for_world(&world)
        .unwrap()
        .root()
        .unwrap();
    let old_proof = normal_execution_proof(
        anchor.authority(),
        anchor.head(),
        60,
        h(70),
        &projection_root,
    );
    let old_commit =
        verify_formal_qualified(&old_proof, anchor.authority(), Some(anchor.head()), None).unwrap();
    let old_anchor = anchor
        .after_verified_commit(anchor.authority().clone(), old_commit)
        .unwrap();
    let old_cut = FormalHistoricalCutV1::from_proof(&old_proof).unwrap();
    let leaf = old_cut.leaf().unwrap();
    let delta = BusinessIndexDeltaV1::build(
        BusinessIndexRootV1::empty().unwrap(),
        vec![leaf.clone()],
        &EmptyIndexNodes,
    )
    .unwrap();
    let index_root = delta.new.clone();
    let final_result_root = index_root.canonical_result_root().unwrap();
    let nodes = memory_index_nodes(delta.node_writes);
    let mut live = FormalReadVerifier::new(&trust, anchor.clone()).unwrap();
    let mut reader = FormalReadVerifier::new(&trust, anchor.clone()).unwrap();
    let mut page_start = reader.replay_cursor().unwrap();
    let mut page_steps = vec![FormalReadStepV1::Commit(Box::new(old_proof.clone()))];
    let mut persisted_pages = Vec::new();
    live.replay_history_steps(&[FormalReadStepV1::Commit(Box::new(old_proof.clone()))])
        .unwrap();
    for position in 3..=130u64 {
        let result_root = if position == 130 {
            final_result_root.clone()
        } else {
            h(position as u8)
        };
        let proof = normal_execution_proof(
            live.current.authority(),
            live.current.head(),
            position as u8,
            result_root,
            &projection_root,
        );
        let step = FormalReadStepV1::Commit(Box::new(proof));
        live.replay_history_steps(std::slice::from_ref(&step))
            .unwrap();
        page_steps.push(step);
        if page_steps.len() == MAX_FORMAL_HISTORY_STEPS || position == 130 {
            let page = FormalReadHistoryPageV1 {
                schema_version: 1,
                start: page_start,
                history: FormalReadHistoryV1 {
                    schema_version: 1,
                    steps: std::mem::take(&mut page_steps),
                },
                end: live.replay_cursor().unwrap(),
            };
            let bytes = page.encode_bytes().unwrap();
            let digest = hex::encode(blake3::hash(&bytes).as_bytes());
            reader.replay_history_page(&page).unwrap();
            assert_eq!(reader.replay_cursor().unwrap(), page.end);
            persisted_pages.push((digest, bytes));
            page_start = page.end;
        }
    }
    assert_eq!(
        persisted_pages.len(),
        2,
        "129 commits remain two bounded pages"
    );
    assert_eq!(
        FormalReadHistoryPageV1::decode_bytes(&persisted_pages[0].1)
            .unwrap()
            .history
            .steps
            .len(),
        MAX_FORMAL_HISTORY_STEPS
    );
    assert_eq!(
        FormalReadHistoryPageV1::decode_bytes(&persisted_pages[1].1)
            .unwrap()
            .history
            .steps
            .len(),
        1
    );
    assert!(persisted_pages[0].1.len() <= oasis7_client_api::world_service::MAX_FORMAL_PROOF_BYTES);

    let first_page = FormalReadHistoryPageV1::decode_bytes(&persisted_pages[0].1).unwrap();
    let mut first_page_reader = FormalReadVerifier::new(&trust, anchor.clone()).unwrap();
    first_page_reader.replay_history_page(&first_page).unwrap();
    let (page_request, mut page_response) =
        super::super::response(&world, &anchor, first_page.history.clone());
    let page_commit = commit_ref(&first_page_reader.current, &page_response.view);
    page_response.version.commit = page_commit.clone();
    page_response.continuation.commit = page_commit;
    let mut page_response_reader = FormalReadVerifier::new(&trust, anchor.clone()).unwrap();
    let page_observation = page_response_reader
        .verify_view(&page_response, &page_request, &public(7))
        .unwrap();
    assert_eq!(page_observation.history_page(), Some(&first_page));

    // A fresh process starts at the same externally trusted origin and
    // reconstructs the exact cursor by replaying immutable hash-addressed
    // pages; the persisted cursor itself is only a consistency check.
    let mut restarted = FormalReadVerifier::new(&trust, anchor.clone()).unwrap();
    for (digest, bytes) in &persisted_pages {
        assert_eq!(hex::encode(blake3::hash(bytes).as_bytes()), *digest);
        let page = FormalReadHistoryPageV1::decode_bytes(bytes).unwrap();
        restarted.replay_history_page(&page).unwrap();
    }
    assert_eq!(
        restarted.replay_cursor().unwrap(),
        live.replay_cursor().unwrap()
    );
    assert_eq!(
        restarted.current.head().record(),
        live.current.head().record()
    );
    assert_eq!(
        restarted.qualified_commits.len(),
        live.qualified_commits.len()
    );
    let mut random_suffix = [0u8; 8];
    getrandom::fill(&mut random_suffix).unwrap();
    let history_store_root = std::env::temp_dir().join(format!(
        "oasis7-formal-history-pages-{}-{}",
        std::process::id(),
        hex::encode(random_suffix)
    ));
    std::fs::create_dir(&history_store_root).unwrap();
    let history_store = history_store_root.clone();
    for (digest, bytes) in &persisted_pages {
        std::fs::write(history_store.join(digest), bytes).unwrap();
    }

    let origin_checkpoint = anchor.checkpoint();
    let origin_digest = origin_checkpoint.digest().unwrap();
    let client = RemoteWorldServiceClient::new_formal(
        WorldServiceClientConfig {
            formal_read_trust: Some(FormalReadTrustConfigV1 {
                initial_trust: trust.clone(),
                checkpoint: origin_checkpoint,
                checkpoint_digest: origin_digest.clone(),
            }),
            endpoint: "http://127.0.0.1:1".into(),
            trusted_service_public_key: public(9),
            expected_world: WorldIdentity {
                world_id: trust.world.world_id.clone(),
                genesis_digest: trust.world.genesis_digest.clone(),
            },
            scope_id: "public".into(),
            read_private_key_hex: hex::encode(key(7).to_bytes()),
            timeout: Duration::from_secs(1),
            max_response_bytes: 16 * 1024 * 1024,
        },
        trust.clone(),
        anchor.clone(),
    )
    .unwrap();
    // Preserve the complete portable cursor across the same serialization
    // boundary used by a reopened external client.
    let expected_cursor: crate::formal_read::FormalReadReplayCursorV1 =
        serde_json::from_value(serde_json::to_value(live.replay_cursor().unwrap()).unwrap())
            .unwrap();
    // Boundary observation never commits a partially verified history.
    let before_boundary = client.formal_replay_cursor().unwrap();
    let mut bad_final = expected_cursor.clone();
    bad_final.checkpoint_digest = "ff".repeat(32);
    assert_formal_read_historical_v2_err(
        client.resume_formal_history_pages_at_boundary(
            &origin_digest,
            persisted_pages.iter().cloned().map(Ok),
            &bad_final,
            Some(&first_page.end.anchor),
        ),
        "client .resume_formal_history_pages_at_boundary( &origin_digest, persist",
    );
    assert_eq!(client.formal_replay_cursor().unwrap(), before_boundary);
    let mut corrupted_suffix = persisted_pages.clone();
    corrupted_suffix.last_mut().unwrap().1.push(0);
    assert_formal_read_historical_v2_err(
        client.resume_formal_history_pages_at_boundary(
            &origin_digest,
            corrupted_suffix.into_iter().map(Ok),
            &expected_cursor,
            Some(&first_page.end.anchor),
        ),
        "client .resume_formal_history_pages_at_boundary( &origin_digest, corrupt",
    );
    assert_eq!(client.formal_replay_cursor().unwrap(), before_boundary);
    // An authenticated commit inside a page is not the saved page-end cut.
    let interior = match &first_page.history.steps[0] {
        FormalReadStepV1::Commit(proof) => FormalReadAnchorRefV1 {
            position: proof.decision.record.position,
            record_id: proof.decision.record.record_id().unwrap(),
            active_authority_id: first_page.end.anchor.active_authority_id.clone(),
        },
        _ => panic!("fixture first step must be a commit"),
    };
    assert_ne!(interior, first_page.end.anchor);
    assert_formal_read_historical_v2_err(
        client.resume_formal_history_pages_at_boundary(
            &origin_digest,
            persisted_pages.iter().cloned().map(Ok),
            &expected_cursor,
            Some(&interior),
        ),
        "client .resume_formal_history_pages_at_boundary( &origin_digest, persist",
    );
    assert_eq!(client.formal_replay_cursor().unwrap(), before_boundary);
    client
        .resume_formal_history_pages(
            &origin_digest,
            persisted_pages.iter().map(|(digest, _)| {
                std::fs::read(history_store.join(digest))
                    .map(|bytes| {
                        assert_eq!(blake3::hash(&bytes).to_hex().as_str(), digest);
                        (digest.clone(), bytes)
                    })
                    .map_err(|error| format!("{error:?}"))
            }),
            &expected_cursor,
        )
        .unwrap();
    assert_eq!(client.formal_replay_cursor().unwrap(), expected_cursor);
    assert_eq!(
        serde_json::to_value(client.formal_replay_cursor().unwrap()).unwrap(),
        serde_json::to_value(live.replay_cursor().unwrap()).unwrap()
    );
    std::fs::remove_dir_all(&history_store_root).unwrap();
    reader = restarted;
    let old_key = QualifiedCommitKey {
        position: old_anchor.head().record().position,
        record_id: old_anchor.head().head().record_id.clone(),
        proof_digest: formal_qualified_proof_digest(&old_proof).unwrap(),
    };
    assert!(!reader.qualified_commits.contains_key(&old_key));
    assert!(
        reader
            .verified_authorities
            .contains_key(&anchor.authority().authority_id().unwrap())
    );
    assert_eq!(reader.current.head().record().position, 130);
    let inclusion = index_root.prove(&leaf.key_digest, &nodes).unwrap();
    let historical = VerifiedHistoricalCutInclusionV2::verify(
        &reader.current,
        &index_root,
        &inclusion,
        old_anchor.head().record().position,
    )
    .unwrap();
    let (old_request, old_response) = super::super::response(
        &world,
        &old_anchor,
        FormalReadHistoryV1 {
            schema_version: 1,
            steps: vec![],
        },
    );
    let observed = reader
        .verify_committed_historical_view(&historical, &old_response, &old_request, &public(7))
        .unwrap();
    assert_eq!(observed.commit().record(), old_anchor.head().record());
}

#[allow(dead_code)]
fn assert_formal_read_historical_v2_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected formal read historical v2 rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}
