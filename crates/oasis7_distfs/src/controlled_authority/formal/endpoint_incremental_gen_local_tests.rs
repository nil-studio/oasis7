use super::*;

pub(super) struct LocalGenOriginals<'a> {
    pub(super) chunk: &'a [u8],
    pub(super) wasm_original: &'a [u8],
    pub(super) rule_originals: [&'a [u8]; 2],
    pub(super) fact: &'a [u8],
    pub(super) native: &'a [u8],
    pub(super) external_fact: [u8; 32],
}

#[allow(clippy::too_many_arguments)]
pub(super) fn exercise_local_gen_catalog_prepare(
    case: GenCase,
    fixture: &Fixture,
    authority: &oasis7_formal_protocol::controlled_authority::formal::VerifiedAuthorityV1,
    candidate: FormalCandidateMaterialV1,
    pages: IncrementalPageStore,
    budgets: IwsEndpointVerificationBudgetsV1,
    paid_pool: &MemoryBudget,
    originals: LocalGenOriginals<'_>,
    original_physical: &mut PageIoBudget,
    original_logical: &mut ValueIoBudget,
    install: &dyn Fn(&[u8], &mut PageIoBudget, &mut ValueIoBudget),
) {
    let digest = |b: &[u8]| *blake3::hash(b).as_bytes();
    let mut endpoint = FileFormalEndpoint::open_inner(
        &fixture.pdir,
        FormalEndpointAuthorizationV1 {
            authority: authority.clone(),
            original: authority.clone(),
            recovery: None,
            parent: None,
        },
        EndpointRole::Primary,
        key(5),
        fixture.provider.clone(),
        true,
        None,
    )
    .unwrap();
    let request = candidate.candidate.record.request_digest.clone();
    assert!(
        endpoint
            .prepare_with_cancel(candidate.clone(), || true)
            .unwrap_err()
            .to_string()
            .contains("cancelled before verification")
    );
    assert!(matches!(
        endpoint.query(&request).unwrap(),
        FormalQueryOutcomeV1::NotRecorded
    ));
    assert!(
        endpoint
            .prepare(candidate.clone())
            .unwrap_err()
            .to_string()
            .contains("page-store capability missing")
    );
    endpoint
        .install_iws_page_store(IwsPageStoreCapabilityV1::new(pages, budgets).unwrap())
        .unwrap();

    // This valid signed GEN candidate has a descriptor in the declared
    // closure and physical ObjectStore, but its external original is missing.
    // The native verifier must fail *before* the incomplete owner guard.
    let baseline_used = paid_pool.used();
    let missing_work = FormalBoundedWorkV1::new(100_000_000, 1 << 34).unwrap();
    let absent = endpoint
        .prepare_iws_with_bounded_context(
            candidate.clone(),
            &mut FormalBoundedContextV1::new(paid_pool, &missing_work, &mut || false),
            || false,
        )
        .unwrap_err();
    assert!(
        absent.to_string().contains("IWS native external original"),
        "{absent}"
    );
    assert!(missing_work.remaining_steps() < 100_000_000);
    assert!(!missing_work.is_child_active());
    assert_eq!(paid_pool.used(), baseline_used);
    assert!(matches!(
        endpoint.query(&request).unwrap(),
        FormalQueryOutcomeV1::NotRecorded
    ));
    // Each retry uses the same signed candidate and physical store. Install
    // its missing originals in catalog traversal order, one at a time.
    install(originals.chunk, original_physical, original_logical);
    let mut cancel_at = None;
    for bytes in [
        originals.wasm_original,
        originals.rule_originals[0],
        originals.rule_originals[1],
    ] {
        let work = FormalBoundedWorkV1::new(100_000_000, 1 << 34).unwrap();
        let error = endpoint
            .prepare_iws_with_bounded_context(
                candidate.clone(),
                &mut FormalBoundedContextV1::new(paid_pool, &work, &mut || false),
                || false,
            )
            .unwrap_err();
        assert_eq!(paid_pool.used(), baseline_used);
        assert!(!work.is_child_active());
        assert!(matches!(
            endpoint.query(&request).unwrap(),
            FormalQueryOutcomeV1::NotRecorded
        ));
        if case == GenCase::MissingWasmPage {
            assert!(
                matches!(&error, FormalError::Io(note) if note.contains("Missing")),
                "{error}"
            );
            return;
        }
        if case == GenCase::WrongParent {
            assert!(
                error
                    .to_string()
                    .contains("execution manifest mode/parent/input"),
                "{error}"
            );
            return;
        }
        if case == GenCase::Complete {
            assert!(
                matches!(&error, FormalError::Io(note) if note.contains(&hex::encode(digest(bytes)))),
                "{error}"
            );
            cancel_at.get_or_insert(work.remaining_steps());
        }
        install(bytes, original_physical, original_logical);
    }
    if case == GenCase::OneShort {
        let error = endpoint.prepare(candidate).unwrap_err();
        assert!(
            error.to_string().contains("execution original allowance"),
            "{error}"
        );
        assert!(matches!(
            endpoint.query(&request).unwrap(),
            FormalQueryOutcomeV1::NotRecorded
        ));
        return;
    }
    if case == GenCase::Complete {
        let mut changed = candidate.clone();
        let other = hex::encode(digest(originals.native));
        changed
            .material
            .roots
            .insert(ArtifactRole::Input, other.clone());
        changed.material.payload_digest = other;
        changed.material.validate_iws().unwrap();
        let error = endpoint.prepare(changed).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("GEN package/activation Input binding"),
            "{error}"
        );
    }
    // The activation Input is supplied only in the signed package. The other
    // two authenticated ordinals share one physical object, still absent.
    let missing_fact = endpoint.prepare(candidate.clone()).unwrap_err();
    assert!(
        matches!(&missing_fact, FormalError::Io(note) if note.contains(&hex::encode(originals.external_fact))),
        "{missing_fact}"
    );
    assert!(matches!(
        endpoint.query(&request).unwrap(),
        FormalQueryOutcomeV1::NotRecorded
    ));
    install(originals.fact, original_physical, original_logical);
    let runtime_error = match case {
        GenCase::MissingRuntime => Some("missing GEN Runtime History Result"),
        GenCase::DuplicateRuntime => Some("duplicate GEN Runtime History Result"),
        GenCase::WrongRuntimeRoots | GenCase::RuntimeParent => {
            Some("GEN Runtime History Result roots/parent")
        }
        GenCase::LongRuntime => Some("GEN Runtime History Result occurrence/length"),
        _ => None,
    };
    if let Some(expected) = runtime_error {
        let work = FormalBoundedWorkV1::new(100_000_000, 1 << 34).unwrap();
        let error = endpoint
            .prepare_iws_with_bounded_context(
                candidate,
                &mut FormalBoundedContextV1::new(paid_pool, &work, &mut || false),
                || false,
            )
            .unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
        assert_eq!(paid_pool.used(), baseline_used);
        assert!(!work.is_child_active());
        assert!(matches!(
            endpoint.query(&request).unwrap(),
            FormalQueryOutcomeV1::NotRecorded
        ));
        return;
    }
    if case == GenCase::LastSyncShort {
        let work = FormalBoundedWorkV1::new(100_000_000, 1 << 34).unwrap();
        let error = endpoint
            .prepare_iws_with_bounded_context(
                candidate,
                &mut FormalBoundedContextV1::new(paid_pool, &work, &mut || false),
                || false,
            )
            .unwrap_err();
        assert!(
            matches!(&error, FormalError::Io(reason)
            if reason.contains(&hex::encode(originals.external_fact)) && reason.contains("physical write allowance")),
            "{error}"
        );
        assert!(work.remaining_steps() < 100_000_000);
        assert!(!work.is_child_active());
        assert_eq!(paid_pool.used(), baseline_used);
        assert!(matches!(
            endpoint.query(&request).unwrap(),
            FormalQueryOutcomeV1::NotRecorded
        ));
        return;
    }
    if case == GenCase::OneFactByteShort {
        let short = endpoint.prepare(candidate).unwrap_err();
        assert!(
            matches!(&short, FormalError::Io(note) if note.contains(&hex::encode(originals.external_fact))),
            "{short}"
        );
        assert_eq!(paid_pool.used(), baseline_used);
        assert!(matches!(
            endpoint.query(&request).unwrap(),
            FormalQueryOutcomeV1::NotRecorded
        ));
        return;
    }
    // Poll the caller's own cancellation after reaching the measured work of
    // the first failed catalog stream on the same, now complete, candidate.
    let late = FormalBoundedWorkV1::new(100_000_000, 1 << 34).unwrap();
    let cutoff = cancel_at.unwrap();
    assert!(cutoff < 100_000_000);
    let late_error = endpoint
        .prepare_iws_with_bounded_context(
            candidate.clone(),
            &mut FormalBoundedContextV1::new(paid_pool, &late, &mut || {
                late.remaining_steps() <= cutoff
            }),
            || false,
        )
        .unwrap_err();
    assert!(
        late_error
            .to_string()
            .contains("bounded archive read cancelled"),
        "{late_error}"
    );
    assert!(!late.is_child_active());
    assert_eq!(paid_pool.used(), baseline_used);
    assert!(matches!(
        endpoint.query(&request).unwrap(),
        FormalQueryOutcomeV1::NotRecorded
    ));
    // The now-complete native descriptor/chunks still do not grant a GEN
    // Prepare receipt while the typed owner registry is incomplete.
    let work = FormalBoundedWorkV1::new(100_000_000, 1 << 34).unwrap();
    let paid_error = endpoint
        .prepare_iws_with_bounded_context(
            candidate.clone(),
            &mut FormalBoundedContextV1::new(paid_pool, &work, &mut || false),
            || false,
        )
        .unwrap_err();
    assert!(
        paid_error.to_string().contains("IWS typed owner coverage"),
        "{paid_error}"
    );
    assert!(work.remaining_steps() < 100_000_000);
    assert!(work.remaining_read_bytes() < (1 << 34));
    assert!(!work.is_child_active());
    assert_eq!(paid_pool.used(), baseline_used);
    assert!(matches!(
        endpoint.query(&request).unwrap(),
        FormalQueryOutcomeV1::NotRecorded
    ));

    // The package predicate must spend real common Work before any original
    // object source IO. Leave just one extra step after its measured charge:
    // the first actual physical source walk then exhausts that same Work.
    let package_probe = FormalBoundedWorkV1::new(100_000_000, 1 << 34).unwrap();
    candidate
        .material
        .validate_iws_bounded(&mut FormalBoundedContextV1::new(
            paid_pool,
            &package_probe,
            &mut || false,
        ))
        .unwrap();
    let spent = 100_000_000 - package_probe.remaining_steps();
    assert!(spent > 0);
    let source_limited = FormalBoundedWorkV1::new(spent + 1, 1 << 34).unwrap();
    let error = endpoint
        .prepare_iws_with_bounded_context(
            candidate.clone(),
            &mut FormalBoundedContextV1::new(paid_pool, &source_limited, &mut || false),
            || false,
        )
        .unwrap_err();
    assert!(
        error.to_string().contains("bounded archive read steps"),
        "{error}"
    );
    assert_eq!(source_limited.remaining_steps(), 0);
    assert_eq!(paid_pool.used(), baseline_used);
    assert!(matches!(
        endpoint.query(&request).unwrap(),
        FormalQueryOutcomeV1::NotRecorded
    ));

    let depleted = FormalBoundedWorkV1::new(0, 0).unwrap();
    let error = endpoint
        .prepare_iws_with_bounded_context(
            candidate.clone(),
            &mut FormalBoundedContextV1::new(paid_pool, &depleted, &mut || false),
            || false,
        )
        .unwrap_err();
    assert!(
        error.to_string().contains("bounded archive read steps"),
        "{error}"
    );
    assert_eq!(paid_pool.used(), baseline_used);

    let foreign = MemoryBudget::new(64 << 20, 0).unwrap();
    let foreign_work = FormalBoundedWorkV1::new(1_000_000, 1 << 28).unwrap();
    let error = endpoint
        .prepare_iws_with_bounded_context(
            candidate.clone(),
            &mut FormalBoundedContextV1::new(&foreign, &foreign_work, &mut || false),
            || false,
        )
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("IWS original package foreign pool"),
        "{error}"
    );
    assert_eq!(foreign.used(), 0);
    assert_eq!(paid_pool.used(), baseline_used);

    let cancelled_work = FormalBoundedWorkV1::new(1_000_000, 1 << 28).unwrap();
    let error = endpoint
        .prepare_iws_with_bounded_context(
            candidate.clone(),
            &mut FormalBoundedContextV1::new(paid_pool, &cancelled_work, &mut || true),
            || false,
        )
        .unwrap_err();
    assert!(
        error.to_string().contains("bounded archive read cancelled"),
        "{error}"
    );
    assert_eq!(paid_pool.used(), baseline_used);

    let rejected = endpoint.prepare(candidate).unwrap_err();
    assert!(
        rejected.to_string().contains("IWS typed owner coverage"),
        "{rejected}"
    );
    assert!(matches!(
        endpoint.query(&request).unwrap(),
        FormalQueryOutcomeV1::NotRecorded
    ));
}
