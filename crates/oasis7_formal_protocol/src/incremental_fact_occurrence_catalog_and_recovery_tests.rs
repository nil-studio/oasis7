use super::*;

#[test]
fn generic_result_catalog_seek_and_direct_prefix_inheritance_preserve_kind() {
    let mut f = current();
    let checked = check_candidate_fact_v1(
        &CandidateFactRequestV1 {
            kind: ExecutionFactKindV1::Result,
            candidate: &f.candidate,
            core: &f.core,
            originals: &f.originals,
            ordinal: 1,
        },
        &f.s.memory,
        || false,
    )
    .unwrap();
    f.s.commit = formal::verify_formal_qualified(&f.proof, &f.s.authority, None, None).unwrap();
    let old = promote_candidate_fact_v1(&checked, &f.s.commit, &f.s.memory, || false).unwrap();
    let (head, core, roots) = normal_extension(&mut f);
    let extension = verify_fact_history_extension_v1(
        &FactHistoryExtensionRequestV1 {
            parent: &f.s.commit,
            head: &head,
            core: &core,
        },
        &f.s.memory,
        || false,
    )
    .unwrap();
    let reads = (f.objects.reads, f.pages.reads.get());
    let inherited = inherit_fact_occurrence_v1(&old, &extension, &f.s.memory, || false).unwrap();
    assert_eq!((f.objects.reads, f.pages.reads.get()), reads);
    assert_eq!(inherited.kind(), ExecutionFactKindV1::Result);
    assert_eq!(inherited.location(), old.location());
    assert_eq!(inherited.original_bytes(), old.original_bytes());
    assert_eq!(inherited.fact_body_id(), old.fact_body_id());
    assert_eq!(inherited.roots_id(), roots.digest().unwrap());
    assert_ne!(inherited.head_record_id(), old.head_record_id());
    assert!(matches!(
        inherit_fact_occurrence_v1(&inherited, &extension, &f.s.memory, || false),
        Err(CoreError::Invalid(_))
    ));
    let foreign = MemoryBudget::new(8 << 20, 4 << 20).unwrap();
    assert!(matches!(
        inherit_fact_occurrence_v1(&old, &extension, &foreign, || false),
        Err(CoreError::Invalid(_))
    ));
    for boundary in [1, 2] {
        let mut calls = 0;
        assert!(matches!(
            inherit_fact_occurrence_v1(&old, &extension, &f.s.memory, || {
                calls += 1;
                calls == boundary
            }),
            Err(CoreError::Cancelled)
        ));
    }
    let stopped = Cell::new(false);
    let mut stream = EventStream {
        objects: &mut f.objects,
        mode: 0,
        final_cancel: &stopped,
    };
    let before = f.pages.reads.get();
    let cold = verify_fact_occurrence_v1(
        &FactRequestV1 {
            kind: ExecutionFactKindV1::Result,
            head: &head,
            roots: &roots,
            location: old.location(),
        },
        &mut FactReadContextV1 {
            originals: &mut stream,
            catalog_pages: &f.pages,
            memory: &f.s.memory,
            class: MemoryClass::Ordinary,
            core_budget: &mut budget(),
            fact_budget: &mut event_budget(),
            cancelled: || false,
        },
    )
    .unwrap();
    assert!(f.pages.reads.get() > before && f.pages.reads.get() - before <= 257);
    assert_eq!(cold.kind(), inherited.kind());
    assert_eq!(cold.location(), inherited.location());
    assert_eq!(cold.fact_body_id(), inherited.fact_body_id());
    assert_eq!(cold.head_record_id(), inherited.head_record_id());
}

#[test]
fn raw_recovery_fact_and_legacy_event_cannot_implicitly_become_ordinary() {
    let mut f = current();
    let _fixture =
        f.s.memory
            .reserve(128 << 10, MemoryClass::Ordinary)
            .unwrap();
    f.s.commit = formal::verify_formal_qualified(&f.proof, &f.s.authority, None, None).unwrap();
    let (head, core, _) = normal_extension(&mut f);
    let extension = verify_fact_history_extension_v1(
        &FactHistoryExtensionRequestV1 {
            parent: &f.s.commit,
            head: &head,
            core: &core,
        },
        &f.s.memory,
        || false,
    )
    .unwrap();
    // The real raw verifier must succeed exclusively from Recovery credits.
    let hold =
        f.s.memory
            .reserve((28 << 20) - f.s.memory.used(), MemoryClass::Ordinary)
            .unwrap();
    assert!(matches!(
        f.s.memory.reserve(1, MemoryClass::Ordinary),
        Err(oasis7_proto::memory_budget::MemoryLimitExceeded { .. })
    ));
    f.objects.class = MemoryClass::Recovery;
    f.pages.class = MemoryClass::Recovery;
    let stopped = Cell::new(false);
    let mut source = EventStream {
        objects: &mut f.objects,
        mode: 0,
        final_cancel: &stopped,
    };
    let location = FactLocationV1 {
        height: 0,
        ordinal: 1,
        original: *blake3::hash(RESULT).as_bytes(),
    };
    let generic = verify_fact_occurrence_v1(
        &FactRequestV1 {
            kind: ExecutionFactKindV1::Result,
            head: &f.s.commit,
            roots: &f.s.roots,
            location,
        },
        &mut FactReadContextV1 {
            originals: &mut source,
            catalog_pages: &f.pages,
            memory: &f.s.memory,
            class: MemoryClass::Recovery,
            core_budget: &mut budget(),
            fact_budget: &mut event_budget(),
            cancelled: || false,
        },
    )
    .unwrap();
    let legacy = verify_event_fact_occurrence_v1(
        &EventFactRequestV1 {
            head: &f.s.commit,
            roots: &f.s.roots,
            location: FactLocationV1 {
                ordinal: 2,
                ..location
            },
        },
        &mut FactReadContextV1 {
            originals: &mut source,
            catalog_pages: &f.pages,
            memory: &f.s.memory,
            class: MemoryClass::Recovery,
            core_budget: &mut budget(),
            fact_budget: &mut event_budget(),
            cancelled: || false,
        },
    )
    .unwrap();
    assert_eq!(generic.allocation_class(), MemoryClass::Recovery);
    assert_eq!(legacy.allocation_class(), MemoryClass::Recovery);
    let memory_before = f.s.memory.used();
    for result in [
        readmit_fact_occurrence_ordinary_v1(&generic, &f.s.commit, &f.s.roots, &f.s.memory, || {
            false
        })
        .map(|_| ()),
        readmit_event_fact_occurrence_ordinary_v1(
            &legacy,
            &f.s.commit,
            &f.s.roots,
            &f.s.memory,
            || false,
        )
        .map(|_| ()),
    ] {
        assert!(
            matches!(result, Err(CoreError::Execution(ExecutionError::Memory(_)))),
            "{result:?}"
        );
    }
    assert_eq!(f.s.memory.used(), memory_before);
    // Free ordinary space: failure must be the class boundary, not a lucky
    // allocation failure. Both paths are observed before the final assertion.
    drop(hold);
    let generic_result = inherit_fact_occurrence_v1(&generic, &extension, &f.s.memory, || false);
    let legacy_result =
        inherit_event_fact_occurrence_v1(&legacy, &extension, &f.s.memory, || false);
    assert!(
        matches!(generic_result, Err(CoreError::Invalid(_)))
            && matches!(legacy_result, Err(CoreError::Invalid(_))),
        "Recovery inheritance: generic={generic_result:?}, legacy={legacy_result:?}"
    );
    let reads = (f.objects.reads, f.pages.reads.get());
    // Distinct genuinely accepted record, but the same RootSet and body roles:
    // this must hit the exact record-ID check, not only head/root validation.
    let mut other_record = f.s.commit.record().clone();
    other_record.request_digest = hex::encode([83; 32]);
    let other_proof = fixture::proof(
        other_record,
        &f.s.authority,
        formal::FormalCompletionBranchV1::Normal,
        None,
        None,
        4,
        5,
        6,
    );
    let other_head =
        formal::verify_formal_qualified(&other_proof, &f.s.authority, None, None).unwrap();
    for role in [
        ArtifactRole::IncrementalRootSet,
        ArtifactRole::IncrementalCommitBody,
    ] {
        assert_eq!(
            other_head.record().artifact_roots.get(&role),
            f.s.commit.record().artifact_roots.get(&role)
        );
    }
    for result in [
        readmit_fact_occurrence_ordinary_v1(&generic, &other_head, &f.s.roots, &f.s.memory, || {
            false
        })
        .map(|_| ()),
        readmit_event_fact_occurrence_ordinary_v1(
            &legacy,
            &other_head,
            &f.s.roots,
            &f.s.memory,
            || false,
        )
        .map(|_| ()),
    ] {
        assert!(
            matches!(
                result,
                Err(CoreError::Invalid(
                    "fact readmission exact accepted binding"
                ))
            ),
            "{result:?}"
        );
    }
    let foreign = MemoryBudget::new(32 << 20, 4 << 20).unwrap();
    for result in [
        readmit_fact_occurrence_ordinary_v1(&generic, &f.s.commit, &f.s.roots, &foreign, || false)
            .map(|_| ()),
        readmit_event_fact_occurrence_ordinary_v1(
            &legacy,
            &f.s.commit,
            &f.s.roots,
            &foreign,
            || false,
        )
        .map(|_| ()),
        readmit_fact_occurrence_ordinary_v1(&generic, &head, &f.s.roots, &f.s.memory, || false)
            .map(|_| ()),
        readmit_event_fact_occurrence_ordinary_v1(&legacy, &head, &f.s.roots, &f.s.memory, || {
            false
        })
        .map(|_| ()),
    ] {
        assert!(matches!(result, Err(CoreError::Invalid(_))), "{result:?}");
    }
    let mut wrong_roots = f.s.roots.clone();
    wrong_roots.simulation_tick += 1;
    assert!(matches!(
        readmit_fact_occurrence_ordinary_v1(
            &generic,
            &f.s.commit,
            &wrong_roots,
            &f.s.memory,
            || false
        ),
        Err(CoreError::Invalid(_))
    ));
    assert!(matches!(
        readmit_event_fact_occurrence_ordinary_v1(
            &legacy,
            &f.s.commit,
            &wrong_roots,
            &f.s.memory,
            || false
        ),
        Err(CoreError::Invalid(_))
    ));
    let baseline = f.s.memory.used();
    for boundary in [1, 2] {
        let mut calls = 0;
        assert!(matches!(
            readmit_fact_occurrence_ordinary_v1(
                &generic,
                &f.s.commit,
                &f.s.roots,
                &f.s.memory,
                || {
                    calls += 1;
                    calls == boundary
                }
            ),
            Err(CoreError::Cancelled)
        ));
        assert_eq!(calls, boundary);
        assert_eq!(f.s.memory.used(), baseline);
        let mut calls = 0;
        assert!(matches!(
            readmit_event_fact_occurrence_ordinary_v1(
                &legacy,
                &f.s.commit,
                &f.s.roots,
                &f.s.memory,
                || {
                    calls += 1;
                    calls == boundary
                }
            ),
            Err(CoreError::Cancelled)
        ));
        assert_eq!(calls, boundary);
        assert_eq!(f.s.memory.used(), baseline);
    }
    let admitted =
        readmit_fact_occurrence_ordinary_v1(&generic, &f.s.commit, &f.s.roots, &f.s.memory, || {
            false
        })
        .unwrap();
    let event_admitted = readmit_event_fact_occurrence_ordinary_v1(
        &legacy,
        &f.s.commit,
        &f.s.roots,
        &f.s.memory,
        || false,
    )
    .unwrap();
    assert_eq!(admitted.allocation_class(), MemoryClass::Ordinary);
    assert_eq!(event_admitted.allocation_class(), MemoryClass::Ordinary);
    assert!(matches!(
        readmit_fact_occurrence_ordinary_v1(
            &admitted,
            &f.s.commit,
            &f.s.roots,
            &f.s.memory,
            || false
        ),
        Err(CoreError::Invalid(_))
    ));
    assert!(matches!(
        readmit_event_fact_occurrence_ordinary_v1(
            &event_admitted,
            &f.s.commit,
            &f.s.roots,
            &f.s.memory,
            || false
        ),
        Err(CoreError::Invalid(_))
    ));
    assert_eq!(admitted.head_record_id(), generic.head_record_id());
    assert_eq!(admitted.roots_id(), generic.roots_id());
    assert_eq!(admitted.head_body_id(), generic.head_body_id());
    assert_eq!(admitted.fact_body_id(), generic.fact_body_id());
    assert_eq!(admitted.kind(), generic.kind());
    assert_eq!(admitted.location(), generic.location());
    assert_eq!(admitted.original_bytes(), generic.original_bytes());
    assert_eq!(event_admitted.head_record_id(), legacy.head_record_id());
    assert_eq!(event_admitted.roots_id(), legacy.roots_id());
    assert_eq!(event_admitted.head_body_id(), legacy.head_body_id());
    assert_eq!(event_admitted.event_body_id(), legacy.event_body_id());
    assert_eq!(event_admitted.location(), legacy.location());
    assert_eq!(event_admitted.original_bytes(), legacy.original_bytes());
    let admitted_bytes = admitted.reserved_bytes() + event_admitted.reserved_bytes();
    assert_eq!(f.s.memory.used(), baseline + admitted_bytes);
    let old_bytes = generic.reserved_bytes() + legacy.reserved_bytes();
    drop(generic);
    drop(legacy);
    assert_eq!(f.s.memory.used(), baseline + admitted_bytes - old_bytes);
    assert_eq!(
        (f.objects.reads, f.pages.reads.get()),
        reads,
        "readmission did source IO"
    );
    let inherited =
        inherit_fact_occurrence_v1(&admitted, &extension, &f.s.memory, || false).unwrap();
    let event_inherited =
        inherit_event_fact_occurrence_v1(&event_admitted, &extension, &f.s.memory, || false)
            .unwrap();
    assert_eq!(inherited.allocation_class(), MemoryClass::Ordinary);
    assert_eq!(event_inherited.allocation_class(), MemoryClass::Ordinary);
    assert_eq!(inherited.kind(), ExecutionFactKindV1::Result);
    assert_eq!(inherited.location(), location);
    assert_eq!(event_inherited.location().ordinal, 2);
    assert_eq!((f.objects.reads, f.pages.reads.get()), reads);
}
