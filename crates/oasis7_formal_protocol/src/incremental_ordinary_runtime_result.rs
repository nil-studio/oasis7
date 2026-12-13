//! Exact current selection of an ordinary signed Runtime History manifest.
use super::{gen_runtime_result::RuntimeHistoryPhase, *};
use crate::{
    controlled_authority::formal::bounded_context::FormalBoundedContextV1,
    incremental_execution::ExecutionFence,
    incremental_runtime_history_manifest::RuntimeHistoryManifestV1,
};
use oasis7_proto::memory_budget::MemoryReservation;
use std::convert::Infallible;

type Error = CoreError<Infallible>;

pub struct ObservedOrdinaryRuntimeHistoryResultV1(GenRuntimeResultV1);

pub type CheckedOrdinaryRuntimeHistoryOriginalsV1 = (
    ReservedValue<CheckedFactOriginals>,
    ReservedValue<ObservedOrdinaryRuntimeHistoryResultV1>,
);

/// Observe the typed capsule in the original paid FactSet verification pass.
/// Selection still needs exact candidate occurrence and formal acceptance.
pub fn verify_ordinary_runtime_history_originals_v1<O: OriginalObjectStreamReader>(
    core: &CheckedCommitCore,
    objects: &mut O,
    memory: &MemoryBudget,
    budget: &mut FactBudget,
    work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
    cancelled: impl FnMut() -> bool,
) -> Result<CheckedOrdinaryRuntimeHistoryOriginalsV1, CoreError<O::Error>> {
    if core.roots().height == 0 || core.parent_record_id().is_none() {
        return Err(CoreError::Invalid("ordinary Runtime History parent"));
    }
    observe_runtime_history_fact_originals(
        core,
        objects,
        memory,
        budget,
        work,
        cancelled,
        ObservedOrdinaryRuntimeHistoryResultV1,
    )
}

pub struct OrdinaryRuntimeHistoryResultRequestV1<'a> {
    pub candidate: &'a VerifiedCandidateContextV1,
    pub core: &'a ReservedValue<CheckedCommitCore>,
    pub originals: &'a CheckedOrdinaryRuntimeHistoryOriginalsV1,
}

pub struct PreparedOrdinaryRuntimeHistoryResultV1 {
    occurrence: PreparedFactPromotionV1,
    manifest: RuntimeHistoryManifestV1,
    charge: MemoryReservation,
}

pub struct AcceptedOrdinaryRuntimeHistoryResultV1 {
    occurrence: ReservedValue<VerifiedFactOccurrenceV1>,
    manifest: RuntimeHistoryManifestV1,
}

impl AcceptedOrdinaryRuntimeHistoryResultV1 {
    pub fn occurrence(&self) -> &VerifiedFactOccurrenceV1 {
        &self.occurrence
    }

    /// Lend the current manifest only for the exact ordinary parent and pool.
    pub fn manifest_for_parent(
        &self,
        fence: &ExecutionFence,
        memory: &MemoryBudget,
    ) -> Result<&RuntimeHistoryManifestV1, ExecutionError> {
        if !self.occurrence.uses_budget(memory)
            || self.occurrence.head_body_id() != fence.parent_commit
            || self.occurrence.roots_id() != fence.parent_roots
        {
            return Err(ExecutionError::Invalid(
                "Runtime History Result parent/pool",
            ));
        }
        Ok(&self.manifest)
    }
}

/// Prepare the fixed occurrence refinement while admission can still fail.
/// The previous-view field remains an original link for later history proof.
pub fn prepare_ordinary_runtime_history_result_v1(
    request: &OrdinaryRuntimeHistoryResultRequestV1<'_>,
    context: &mut FormalBoundedContextV1<'_>,
) -> Result<PreparedOrdinaryRuntimeHistoryResultV1, Error> {
    let (memory, work, cancelled) = context.parts();
    let cancelled = RefCell::new(cancelled);
    let mut stop = || (cancelled.borrow_mut())();
    if stop() {
        return Err(CoreError::Cancelled);
    }
    if request.candidate.branch() != formal::FormalCompletionBranchV1::Normal {
        return Err(CoreError::Invalid(
            "ordinary Runtime History candidate branch",
        ));
    }
    let (originals, observed) = request.originals;
    if !observed.uses_budget(memory) {
        return Err(CoreError::Invalid(
            "ordinary Runtime History observation pool",
        ));
    }
    let phase = RuntimeHistoryPhase::ORDINARY;
    let ordinal = observed.0.selected_ordinal_for(phase)?;
    let mut occurrence_context = FormalBoundedContextV1::new(memory, work, &mut stop);
    let checked = check_candidate_fact_bounded_v1(
        &CandidateFactRequestV1 {
            kind: ExecutionFactKindV1::Result,
            candidate: request.candidate,
            core: request.core,
            originals,
            ordinal,
        },
        &mut occurrence_context,
        || (cancelled.borrow_mut())(),
    )?;
    let charge = memory
        .reserve(
            std::mem::size_of::<AcceptedOrdinaryRuntimeHistoryResultV1>() + 4 * 64 + 256,
            MemoryClass::Ordinary,
        )
        .map_err(ExecutionError::Memory)?;
    let manifest = observed.0.decode_candidate(
        &checked,
        memory,
        phase,
        &mut |steps, bytes| {
            if stop() {
                return Err(CoreError::Cancelled);
            }
            work.charge(steps, bytes, &mut || false)
                .map_err(|error| CoreError::Binding(BindingError::Protocol(error)))
        },
        |manifest| manifest,
    )?;
    let occurrence = prepare_candidate_fact_promotion_v1(&checked, memory, &mut stop)?;
    Ok(PreparedOrdinaryRuntimeHistoryResultV1 {
        occurrence,
        manifest,
        charge,
    })
}

/// Refine only with the genuinely accepted signature for that exact candidate.
pub fn finish_ordinary_runtime_history_result_v1(
    prepared: PreparedOrdinaryRuntimeHistoryResultV1,
    accepted: &VerifiedFormalCommitV1,
) -> Result<ReservedValue<AcceptedOrdinaryRuntimeHistoryResultV1>, Error> {
    let occurrence = finish_prepared_fact_promotion_v1(prepared.occurrence, accepted)?;
    Ok(prepared
        .charge
        .retain(AcceptedOrdinaryRuntimeHistoryResultV1 {
            occurrence,
            manifest: prepared.manifest,
        }))
}
