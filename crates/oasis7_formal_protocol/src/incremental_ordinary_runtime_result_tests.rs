//! Signed positive-height Runtime History Result against the existing wire oracle.
use super::*;
use crate::{
    controlled_authority::formal::bounded_context::{FormalBoundedContextV1, FormalBoundedWorkV1},
    incremental_runtime_history_manifest::RuntimeHistoryManifestV1,
};
use oasis7_formal_fixture_source::FROZEN_GEN_RUNTIME_HISTORY_V1;

fn native_manifest(roots: &RootSetV1) -> RuntimeHistoryManifestV1 {
    let mut manifest =
        RuntimeHistoryManifestV1::from_canonical_bytes(FROZEN_GEN_RUNTIME_HISTORY_V1).unwrap();
    manifest.roots = roots.digest().unwrap();
    manifest
}

fn select_originals(
    f: &mut Current,
    core: &CheckedCommitCore,
    budget: &mut FactBudget,
    mut work: impl FnMut(u64, u64) -> Result<(), ExecutionError>,
    cancelled: impl FnMut() -> bool,
) -> Result<CheckedOrdinaryRuntimeHistoryOriginalsV1, CoreError<std::io::Error>> {
    verify_ordinary_runtime_history_originals_v1(
        core,
        &mut EventStream {
            objects: &mut f.objects,
            mode: 0,
            final_cancel: &Cell::new(false),
        },
        &f.s.memory,
        budget,
        &mut work,
        cancelled,
    )
}

#[test]
fn signed_ordinary_runtime_history_retains_the_actual_current_manifest() {
    let mut f =
        current_with_result(|roots| native_manifest(roots).canonical_bytes().unwrap().to_vec());
    let memory = f.s.memory.clone();
    f.s.commit = formal::verify_formal_qualified(&f.proof, &f.s.authority, None, None).unwrap();
    let previous = f.history.facts.facts[1].id;
    let mut next_roots = f.s.roots.clone();
    next_roots.height += 1;
    next_roots.simulation_tick = 1;
    let mut manifest = native_manifest(&next_roots);
    manifest.previous_view = Some(previous);
    let original = manifest.canonical_bytes().unwrap();
    let (head, core, roots, candidate) = normal_extension_with_results(
        &mut f,
        &[b"other genuine Result".to_vec(), original.to_vec()],
    );
    assert_eq!(&*roots, &next_roots);
    let mut budget = exact_original_budget(&core, &f.objects);
    let observed = select_originals(&mut f, &core, &mut budget, |_, _| Ok(()), || false).unwrap();
    assert_eq!(budget.facts_remaining, 0);
    assert_eq!(budget.original_bytes_remaining, 0);
    let request = OrdinaryRuntimeHistoryResultRequestV1 {
        candidate: &candidate,
        core: &core,
        originals: &observed,
    };
    let prepare = |work: &FormalBoundedWorkV1, stop: &mut dyn FnMut() -> bool| {
        prepare_ordinary_runtime_history_result_v1(
            &request,
            &mut FormalBoundedContextV1::new(&memory, work, stop),
        )
    };
    let baseline = memory.used();
    let measured = FormalBoundedWorkV1::new(1 << 20, 1 << 30).unwrap();
    let prepared = prepare(&measured, &mut || false).unwrap();
    assert_ordinary_runtime_result_err(
        &finish_ordinary_runtime_history_result_v1(prepared, &f.s.commit),
        "finish_ordinary_runtime_history_result_v1(prepared, &f.s.commit)",
    );
    assert_eq!(memory.used(), baseline);
    let steps = (1 << 20) - measured.remaining_steps();
    let bytes = (1 << 30) - measured.remaining_read_bytes();
    for (steps, bytes) in [(steps - 1, bytes), (steps, bytes - 1)] {
        let short = FormalBoundedWorkV1::new(steps, bytes).unwrap();
        assert_ordinary_runtime_result_err(
            &prepare(&short, &mut || false),
            "prepare(&short, &mut || false)",
        );
        assert_eq!(memory.used(), baseline);
    }
    let exact = FormalBoundedWorkV1::new(steps, bytes).unwrap();
    let prepared = prepare(&exact, &mut || false).unwrap();
    assert_eq!(exact.remaining_steps(), 0);
    assert_eq!(exact.remaining_read_bytes(), 0);
    let accepted = finish_ordinary_runtime_history_result_v1(prepared, &head).unwrap();
    let location = accepted.occurrence().location();
    assert_eq!(location.height, 1);
    assert_eq!(location.ordinal, 2);
    assert_eq!(location.original, *blake3::hash(&original).as_bytes());
    assert_eq!(
        accepted.occurrence().fact_body_id(),
        accepted.occurrence().head_body_id()
    );
    let fence = ExecutionParent {
        roots: (*roots).clone(),
        commit: accepted.occurrence().head_body_id(),
        authority: f.history.body.authority,
    }
    .fence()
    .unwrap();
    assert_eq!(
        accepted.manifest_for_parent(&fence, &memory).unwrap(),
        &manifest
    );
    let other_pool = MemoryBudget::new(1 << 20, 0).unwrap();
    assert_ordinary_runtime_result_err(
        &accepted.manifest_for_parent(&fence, &other_pool),
        "accepted.manifest_for_parent(&fence, &other_pool)",
    );
    let mut wrong = fence;
    wrong.parent_commit[0] ^= 1;
    assert_ordinary_runtime_result_err(
        &accepted.manifest_for_parent(&wrong, &memory),
        "accepted.manifest_for_parent(&wrong, &memory)",
    );
    drop(accepted);
    assert_eq!(memory.used(), baseline);
    let ample = FormalBoundedWorkV1::new(1 << 20, 1 << 30).unwrap();
    assert!(matches!(
        prepare(&ample, &mut || true),
        Err(CoreError::Cancelled)
    ));
    assert_eq!(memory.used(), baseline);
}

#[test]
fn ordinary_runtime_history_rejects_duplicate_wrong_roots_and_missing_previous() {
    for (duplicate, wrong_roots, missing_previous, expected) in [
        (
            true,
            false,
            false,
            "duplicate ordinary Runtime History Result",
        ),
        (
            false,
            true,
            false,
            "ordinary Runtime History Result roots/parent",
        ),
        (
            false,
            false,
            true,
            "ordinary Runtime History Result roots/parent",
        ),
    ] {
        let mut f = current();
        f.s.commit = formal::verify_formal_qualified(&f.proof, &f.s.authority, None, None).unwrap();
        let mut next_roots = f.s.roots.clone();
        next_roots.height += 1;
        next_roots.simulation_tick = 1;
        let mut manifest = native_manifest(&next_roots);
        if !missing_previous {
            manifest.previous_view = Some(f.history.facts.facts[1].id);
        }
        if wrong_roots {
            manifest.roots[0] ^= 1;
        }
        let bytes = manifest.canonical_bytes().unwrap().to_vec();
        let results = if duplicate {
            vec![bytes.clone(), bytes]
        } else {
            vec![bytes]
        };
        let (_, core, _, candidate) = normal_extension_with_results(&mut f, &results);
        let baseline = f.s.memory.used();
        let mut short = FactBudget {
            facts_remaining: 1,
            ..exact_original_budget(&core, &f.objects)
        };
        assert!(matches!(
            select_originals(&mut f, &core, &mut short, |_, _| Ok(()), || false),
            Err(CoreError::ResourceLimited("fact occurrences"))
        ));
        assert_eq!(f.s.memory.used(), baseline);
        let mut cancelled_allowance = exact_original_budget(&core, &f.objects);
        assert!(matches!(
            select_originals(
                &mut f,
                &core,
                &mut cancelled_allowance,
                |_, _| Ok(()),
                || true
            ),
            Err(CoreError::Cancelled)
        ));
        let mut exact = exact_original_budget(&core, &f.objects);
        let originals =
            select_originals(&mut f, &core, &mut exact, |_, _| Ok(()), || false).unwrap();
        assert_eq!(exact.original_bytes_remaining, 0);
        let request = OrdinaryRuntimeHistoryResultRequestV1 {
            candidate: &candidate,
            core: &core,
            originals: &originals,
        };
        let work = FormalBoundedWorkV1::new(1 << 20, 1 << 30).unwrap();
        let result = prepare_ordinary_runtime_history_result_v1(
            &request,
            &mut FormalBoundedContextV1::new(&f.s.memory, &work, &mut || false),
        );
        assert!(
            matches!(result, Err(CoreError::Execution(ExecutionError::Invalid(actual))) if actual == expected)
        );
        drop(originals);
        assert_eq!(f.s.memory.used(), baseline);
    }
}

fn assert_ordinary_runtime_result_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
