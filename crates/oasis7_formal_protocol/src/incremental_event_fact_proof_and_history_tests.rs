#![allow(unused_imports, dead_code)]
use super::*;

#[test]
fn event_fact_proof_requires_exact_accepted_head_root_and_ordered_occurrence() {
    let s = setup();
    let id = *blake3::hash(b"original Event fact bytes").as_bytes();
    let history = event_history(&s, id);
    let head = accepted(&s, &history);
    let (mut objects, pages) = event_sources(&s, &history, id);
    let stopped = Cell::new(false);
    let mut stream = EventStream {
        objects: &mut objects,
        mode: 0,
        final_cancel: &stopped,
    };
    let location = EventFactLocationV1 {
        height: 0,
        ordinal: 1,
        original: id,
    };
    let mut quota = budget();
    let mut facts = event_budget();
    let result = verify_event_fact_occurrence_v1(
        &EventFactRequestV1 {
            head: &head,
            roots: &s.roots,
            location,
        },
        &mut EventFactReadContextV1 {
            originals: &mut stream,
            catalog_pages: &pages,
            memory: &s.memory,
            class: MemoryClass::Ordinary,
            core_budget: &mut quota,
            fact_budget: &mut facts,
            cancelled: || false,
        },
    )
    .unwrap();
    assert_eq!(result.roots_id(), s.roots.digest().unwrap());
    assert_eq!(result.head_body_id(), history.body.digest().unwrap());
    assert_eq!(result.event_body_id(), history.body.digest().unwrap());
    assert_eq!(result.location(), location);
    assert_eq!(result.original_bytes(), 25);
    assert_eq!(facts.facts_remaining, 0);
    assert_eq!(pages.reads.get(), 0); // current height requires no ancestor walk
    for bad in [
        EventFactLocationV1 {
            ordinal: 0,
            ..location
        },
        EventFactLocationV1 {
            original: [3; 32],
            ..location
        },
        EventFactLocationV1 {
            height: 1,
            ..location
        },
    ] {
        let result = verify_event_fact_occurrence_v1(
            &EventFactRequestV1 {
                head: &head,
                roots: &s.roots,
                location: bad,
            },
            &mut EventFactReadContextV1 {
                originals: &mut stream,
                catalog_pages: &pages,
                memory: &s.memory,
                class: MemoryClass::Ordinary,
                core_budget: &mut budget(),
                fact_budget: &mut event_budget(),
                cancelled: || false,
            },
        );
        assert!(matches!(result, Err(CoreError::Invalid(_))), "{result:?}");
    }
    let mut wrong = s.roots.clone();
    wrong.simulation_tick = 9;
    let result = verify_event_fact_occurrence_v1(
        &EventFactRequestV1 {
            head: &head,
            roots: &wrong,
            location,
        },
        &mut EventFactReadContextV1 {
            originals: &mut stream,
            catalog_pages: &pages,
            memory: &s.memory,
            class: MemoryClass::Ordinary,
            core_budget: &mut budget(),
            fact_budget: &mut event_budget(),
            cancelled: || false,
        },
    );
    assert!(matches!(result, Err(CoreError::Invalid(_))));
}
#[test]
fn event_fact_stream_failure_budget_and_final_cancellation_never_issue_proof() {
    let s = setup();
    let id = *blake3::hash(b"original Event fact bytes").as_bytes();
    let history = event_history(&s, id);
    let head = accepted(&s, &history);
    for mode in 1..=5 {
        let (mut objects, pages) = event_sources(&s, &history, id);
        let stopped = Cell::new(false);
        let mut stream = EventStream {
            objects: &mut objects,
            mode,
            final_cancel: &stopped,
        };
        let mut facts = event_budget();
        if mode == 4 {
            facts.original_bytes_remaining = 2;
        }
        if mode == 5 {
            facts.facts_remaining = 0;
        }
        let result = verify_event_fact_occurrence_v1(
            &EventFactRequestV1 {
                head: &head,
                roots: &s.roots,
                location: EventFactLocationV1 {
                    height: 0,
                    ordinal: 1,
                    original: id,
                },
            },
            &mut EventFactReadContextV1 {
                originals: &mut stream,
                catalog_pages: &pages,
                memory: &s.memory,
                class: MemoryClass::Ordinary,
                core_budget: &mut budget(),
                fact_budget: &mut facts,
                cancelled: || stopped.get(),
            },
        );
        match mode {
            1 => assert!(matches!(result, Err(CoreError::Invalid(_)))),
            2 => assert!(matches!(result, Err(CoreError::Object(_)))),
            3 => assert!(matches!(result, Err(CoreError::Cancelled))),
            4 | 5 => assert!(matches!(result, Err(CoreError::ResourceLimited(_)))),
            _ => unreachable!(),
        }
    }
}

#[test]
fn historical_event_uses_authenticated_catalog_path_without_replaying_ancestors() {
    use crate::incremental_execution::{ExecutionTransaction, TransactionLimits};
    let mut s = setup();
    let id = *blake3::hash(b"original Event fact bytes").as_bytes();
    let old = event_history(&s, id);
    s.commit = accepted(&s, &old);
    let (mut objects, mut pages) = event_sources(&s, &old, id);
    let old_occurrence = {
        let stopped = Cell::new(false);
        let mut source = EventStream {
            objects: &mut objects,
            mode: 0,
            final_cancel: &stopped,
        };
        verify_event_fact_occurrence_v1(
            &EventFactRequestV1 {
                head: &s.commit,
                roots: &s.roots,
                location: EventFactLocationV1 {
                    height: 0,
                    ordinal: 1,
                    original: id,
                },
            },
            &mut EventFactReadContextV1 {
                originals: &mut source,
                catalog_pages: &pages,
                memory: &s.memory,
                class: MemoryClass::Ordinary,
                core_budget: &mut budget(),
                fact_budget: &mut event_budget(),
                cancelled: || false,
            },
        )
        .unwrap()
    };
    let catalog = old
        .body
        .catalog_before
        .extend(&old.body, &pages, &s.memory, 4 << 20)
        .unwrap();
    let authority = old.body.authority;
    let parent = ExecutionParent {
        roots: s.roots.clone(),
        commit: old.body.digest().unwrap(),
        authority,
    };
    let live = parent.fence().unwrap();
    let mut transaction = ExecutionTransaction::begin(
        parent,
        [60; 32],
        &pages,
        &s.memory,
        TransactionLimits {
            max_reads: 4,
            max_writes: 4,
            max_facts: 4,
            max_pending_node_bytes: 4 << 20,
        },
    )
    .unwrap();
    let input = *blake3::hash(b"next original input").as_bytes();
    transaction
        .append_fact(ExecutionFactRefV1 {
            kind: ExecutionFactKindV1::Input,
            id: input,
        })
        .unwrap();
    transaction
        .append_fact(ExecutionFactRefV1 {
            kind: ExecutionFactKindV1::Event,
            id,
        })
        .unwrap();
    let guard = transaction.guard();
    let sealed = transaction.seal(&guard, &live, 1).unwrap();
    let next = HeaderPreparation {
        config: &s.config,
        catalog: &catalog.after,
        roots: &sealed.record.after,
        parent: Some(&old.body),
        parent_history: Some(&old.prefix),
        transition: Some(&sealed.record),
        genesis_facts: &[],
        operation: [60; 32],
        authority,
        execution_environment: s.config.execution_environment,
        checkpoint: false,
    }
    .prepare(&s.memory)
    .unwrap();
    let mut frozen = fixture::incremental::frozen(&s);
    frozen.reservation.body.runtime_manifest_digest =
        s.commit.record().runtime_manifest_digest.clone();
    frozen.reservation.body.payload_digest = hex::encode(input);
    frozen.reservation.signature_hex = fixture::sign(
        formal::frozen_signing_bytes(&frozen.reservation.body).unwrap(),
        4,
    );
    let reservation = frozen.reservation.body.reservation_id().unwrap();
    for (receipt, key) in [(&mut frozen.primary, 5), (&mut frozen.replica, 6)] {
        receipt.body.reservation_id = reservation.clone();
        receipt.signature_hex = fixture::sign(
            formal::frozen_receipt_signing_bytes(&receipt.body).unwrap(),
            key,
        );
    }
    let mut record = fixture::execution(&s.authority, &frozen);
    record.schema_version = formal::incremental::IWS_RECORD_SCHEMA;
    record.after_state_root = hex::encode(sealed.record.after.digest().unwrap());
    record.artifact_roots = s.commit.record().artifact_roots.clone();
    for (role, value) in [
        (ArtifactRole::Input, input),
        (
            ArtifactRole::IncrementalRootSet,
            sealed.record.after.digest().unwrap(),
        ),
        (
            ArtifactRole::IncrementalCommitBody,
            next.body.digest().unwrap(),
        ),
        (
            ArtifactRole::IncrementalHistoryPrefix,
            next.prefix.digest().unwrap(),
        ),
    ] {
        record.artifact_roots.insert(role, hex::encode(value));
    }
    let proof = fixture::proof(
        record,
        &s.authority,
        formal::FormalCompletionBranchV1::Normal,
        None,
        Some(frozen),
        4,
        5,
        6,
    );
    let head =
        formal::verify_formal_qualified(&proof, &s.authority, Some(&s.commit), None).unwrap();
    let _metadata = s.memory.reserve(64 << 10, MemoryClass::Ordinary).unwrap();
    for bytes in [
        next.body.canonical_bytes().unwrap(),
        next.prefix.canonical_bytes().unwrap(),
        next.segment.canonical_bytes().unwrap(),
        next.facts.canonical_bytes(&s.memory).unwrap().to_vec(),
    ] {
        let hash = *blake3::hash(&bytes).as_bytes();
        let charge = s
            .memory
            .reserve(bytes.capacity(), MemoryClass::Ordinary)
            .unwrap();
        objects.values.insert(hash, Arc::new(charge.retain(bytes)));
    }
    let stop = Cell::new(false);
    let mut stream = EventStream {
        objects: &mut objects,
        mode: 0,
        final_cancel: &stop,
    };
    let request = EventFactRequestV1 {
        head: &head,
        roots: &sealed.record.after,
        location: EventFactLocationV1 {
            height: 0,
            ordinal: 1,
            original: id,
        },
    };
    let mut quota = budget();
    let result = verify_event_fact_occurrence_v1(
        &request,
        &mut EventFactReadContextV1 {
            originals: &mut stream,
            catalog_pages: &pages,
            memory: &s.memory,
            class: MemoryClass::Ordinary,
            core_budget: &mut quota,
            fact_budget: &mut event_budget(),
            cancelled: || false,
        },
    )
    .unwrap();
    assert_eq!(result.head_body_id(), next.body.digest().unwrap());
    assert_eq!(result.event_body_id(), old.body.digest().unwrap());
    assert!(pages.reads.get() > 0 && pages.reads.get() <= 257);

    // The same raw Event can occur again in the genuinely signed Normal
    // successor. Current binding must identify this occurrence at height one,
    // not silently reuse its older occurrence at height zero.
    let signed = formal::SignedCanonicalCandidateV1 {
        record: proof.decision.record.clone(),
        writer_signature_hex: proof.decision.writer_signature_hex.clone(),
    };
    let candidate = formal::verify_formal_candidate(
        &signed,
        proof.decision.frozen.as_ref(),
        &s.authority,
        Some(&s.commit),
        None,
        formal::FormalCompletionBranchV1::Normal,
    )
    .unwrap();
    let next_catalog = next
        .body
        .catalog_before
        .extend(&next.body, &pages, &s.memory, 4 << 20)
        .unwrap();
    for node in &next_catalog.new_nodes {
        let charge = s
            .memory
            .reserve(node.bytes.capacity() + 128, MemoryClass::Ordinary)
            .unwrap();
        pages.values.insert(
            node.digest.clone(),
            Arc::new(charge.retain(node.bytes.clone())),
        );
    }
    for bytes in [
        sealed.record.after.canonical_bytes().unwrap(),
        next.transition_bytes.as_ref().unwrap().to_vec(),
        next_catalog.after.canonical_bytes().unwrap(),
        b"next original input".to_vec(),
    ] {
        let id = *blake3::hash(&bytes).as_bytes();
        let charge = s
            .memory
            .reserve(bytes.capacity(), MemoryClass::Ordinary)
            .unwrap();
        stream
            .objects
            .values
            .insert(id, Arc::new(charge.retain(bytes)));
    }
    let checked = verify_commit_core(
        &CoreRequest {
            candidate: &candidate,
            original_authority: &s.authority,
            parent: Some(&s.commit),
            max_pending_node_bytes: 4 << 20,
        },
        &mut stream,
        &pages,
        &s.memory,
        &mut budget(),
        || false,
    )
    .unwrap();
    let observed = verify_fact_originals(
        &checked,
        &mut stream,
        &s.memory,
        &mut FactBudget {
            facts_remaining: 2,
            original_bytes_remaining: 1 << 20,
            max_fact_bytes: 1 << 20,
        },
        || false,
    )
    .unwrap();
    let current = bind_checked_current_event_fact_v1(
        &CurrentEventFactRequestV1 {
            head: &head,
            core: &checked,
            originals: &observed,
            ordinal: 1,
        },
        &s.memory,
        || false,
    )
    .unwrap();
    assert_eq!(
        current.location(),
        EventFactLocationV1 {
            height: 1,
            ordinal: 1,
            original: id
        }
    );
    assert_eq!(current.event_body_id(), next.body.digest().unwrap());
    assert_eq!(current.original_bytes(), 25);
    assert_ne!(current.event_body_id(), result.event_body_id());

    // A real direct accepted extension inherits the original occurrence,
    // without looking up its old catalog entry or reading its original again.
    let reads = (stream.objects.reads, pages.reads.get());
    let extension_request = EventHistoryExtensionRequestV1 {
        parent: &s.commit,
        head: &head,
        core: &checked,
    };
    let extension =
        verify_event_history_extension_v1(&extension_request, &s.memory, || false).unwrap();
    let inherited =
        inherit_event_fact_occurrence_v1(&old_occurrence, &extension, &s.memory, || false).unwrap();
    assert_eq!(inherited.head_record_id(), current.head_record_id());
    assert_eq!(inherited.roots_id(), current.roots_id());
    assert_eq!(inherited.head_body_id(), current.head_body_id());
    assert_eq!(inherited.event_body_id(), old_occurrence.event_body_id());
    assert_eq!(inherited.location(), old_occurrence.location());
    assert_eq!(inherited.original_bytes(), old_occurrence.original_bytes());
    assert_eq!((stream.objects.reads, pages.reads.get()), reads);
    let other_history = event_history(&s, [77; 32]);
    let sibling = accepted(&s, &other_history);
    assert_eq!(sibling.record().position, s.commit.record().position);
    assert_ne!(sibling.head().record_id, s.commit.head().record_id);
    assert!(matches!(
        verify_event_history_extension_v1(
            &EventHistoryExtensionRequestV1 {
                parent: &sibling,
                ..extension_request
            },
            &s.memory,
            || false,
        ),
        Err(CoreError::Invalid(_))
    ));
    // The successor's own occurrence is not a predecessor witness.
    assert!(matches!(
        inherit_event_fact_occurrence_v1(&current, &extension, &s.memory, || false,),
        Err(CoreError::Invalid(_))
    ));
    let foreign = MemoryBudget::new(8 << 20, 4 << 20).unwrap();
    assert!(matches!(
        verify_event_history_extension_v1(&extension_request, &foreign, || false,),
        Err(CoreError::Invalid(_))
    ));
    assert!(matches!(
        inherit_event_fact_occurrence_v1(&old_occurrence, &extension, &foreign, || false,),
        Err(CoreError::Invalid(_))
    ));
    for final_boundary in [false, true] {
        let used = s.memory.used();
        let mut calls = 0;
        let mut cancel = || {
            calls += 1;
            calls == if final_boundary { 2 } else { 1 }
        };
        assert!(matches!(
            verify_event_history_extension_v1(&extension_request, &s.memory, &mut cancel,),
            Err(CoreError::Cancelled)
        ));
        let mut calls = 0;
        assert!(matches!(
            inherit_event_fact_occurrence_v1(&old_occurrence, &extension, &s.memory, || {
                calls += 1;
                calls == if final_boundary { 2 } else { 1 }
            },),
            Err(CoreError::Cancelled)
        ));
        assert_eq!(s.memory.used(), used);
    }
    assert!(matches!(
        verify_event_history_extension_v1(
            &EventHistoryExtensionRequestV1 {
                parent: &head,
                ..extension_request
            },
            &s.memory,
            || false,
        ),
        Err(CoreError::Invalid(_))
    ));
    assert!(matches!(
        verify_event_history_extension_v1(
            &EventHistoryExtensionRequestV1 {
                head: &s.commit,
                ..extension_request
            },
            &s.memory,
            || false,
        ),
        Err(CoreError::Invalid(_))
    ));
    // Neither binding nor inheritance may borrow Recovery's reserved capacity.
    let ordinary_limit = s
        .memory
        .reserve(usize::MAX, MemoryClass::Ordinary)
        .err()
        .unwrap()
        .admission_limit;
    let held = s
        .memory
        .reserve(ordinary_limit - s.memory.used(), MemoryClass::Ordinary)
        .unwrap();
    assert!(matches!(
        verify_event_history_extension_v1(&extension_request, &s.memory, || false,),
        Err(CoreError::Execution(ExecutionError::Memory(_)))
    ));
    assert!(matches!(
        inherit_event_fact_occurrence_v1(&old_occurrence, &extension, &s.memory, || false,),
        Err(CoreError::Execution(ExecutionError::Memory(_)))
    ));
    drop(held);

    let mut exhausted = budget();
    exhausted.merkle_reads_remaining = 0;
    let result = verify_event_fact_occurrence_v1(
        &request,
        &mut EventFactReadContextV1 {
            originals: &mut stream,
            catalog_pages: &pages,
            memory: &s.memory,
            class: MemoryClass::Ordinary,
            core_budget: &mut exhausted,
            fact_budget: &mut event_budget(),
            cancelled: || false,
        },
    );
    assert!(matches!(
        result,
        Err(CoreError::ResourceLimited("Merkle read allowance"))
    ));
    assert!(
        pages
            .values
            .remove(&next.body.catalog_before.node_root)
            .is_some()
    );
    let result = verify_event_fact_occurrence_v1(
        &request,
        &mut EventFactReadContextV1 {
            originals: &mut stream,
            catalog_pages: &pages,
            memory: &s.memory,
            class: MemoryClass::Ordinary,
            core_budget: &mut budget(),
            fact_budget: &mut event_budget(),
            cancelled: || false,
        },
    );
    assert!(
        matches!(result, Err(CoreError::Execution(_))),
        "missing prefix page: {result:?}"
    );
}

#[test]
fn event_fact_metadata_and_summary_can_use_recovery_only_admission() {
    let s = setup();
    let id = *blake3::hash(b"original Event fact bytes").as_bytes();
    let history = event_history(&s, id);
    let head = accepted(&s, &history);
    let (source, pages) = event_sources(&s, &history, id);
    // No Ordinary allocation is possible in this independent consumer pool.
    let memory = MemoryBudget::new(1 << 20, 1 << 20).unwrap();
    assert!(matches!(
        memory.reserve(1, MemoryClass::Ordinary),
        Err(oasis7_proto::memory_budget::MemoryLimitExceeded { .. })
    ));
    let metadata = memory.reserve(64 << 10, MemoryClass::Recovery).unwrap();
    let mut objects = Objects {
        memory: memory.clone(),
        class: MemoryClass::Recovery,
        values: BTreeMap::new(),
        reads: 0,
        _metadata: metadata,
    };
    for (id, original) in &source.values {
        let charge = memory
            .reserve(original.len(), MemoryClass::Recovery)
            .unwrap();
        objects
            .values
            .insert(*id, Arc::new(charge.retain(original.to_vec())));
    }
    let page_metadata = memory.reserve(64 << 10, MemoryClass::Recovery).unwrap();
    let mut recovery_pages = Pages {
        memory: memory.clone(),
        values: BTreeMap::new(),
        reads: Cell::new(0),
        class: MemoryClass::Recovery,
        _metadata: page_metadata,
    };
    for (id, original) in &pages.values {
        let charge = memory
            .reserve(original.len(), MemoryClass::Recovery)
            .unwrap();
        recovery_pages
            .values
            .insert(id.clone(), Arc::new(charge.retain(original.to_vec())));
    }
    let stop = Cell::new(false);
    let mut stream = EventStream {
        objects: &mut objects,
        mode: 0,
        final_cancel: &stop,
    };
    let result = verify_event_fact_occurrence_v1(
        &EventFactRequestV1 {
            head: &head,
            roots: &s.roots,
            location: EventFactLocationV1 {
                height: 0,
                ordinal: 1,
                original: id,
            },
        },
        &mut EventFactReadContextV1 {
            originals: &mut stream,
            catalog_pages: &recovery_pages,
            memory: &memory,
            class: MemoryClass::Recovery,
            core_budget: &mut budget(),
            fact_budget: &mut event_budget(),
            cancelled: || false,
        },
    )
    .unwrap();
    assert!(result.uses_budget(&memory));
    assert_eq!(result.location().original, id);
}
