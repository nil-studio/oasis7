//! Current checked ProofLedger side source from the exact signed Result set.
use crate::{
    incremental_cognition_proof_ledger_genesis::{
        COGNITION_PROOF_LEDGER_MAX_BYTES, CognitionProofLedgerFieldV1,
        CognitionProofLedgerManifestV1, is_cognition_proof_ledger_length_v1,
        is_cognition_proof_ledger_original_v1, profile,
    },
    incremental_field_read::WorldFieldReadContextV1,
    incremental_json_records::{
        JsonReadWorkV1, JsonSubtreeQualificationV1, qualify_json_subtree_v1,
    },
};
use oasis7_formal_protocol::{
    controlled_authority::formal::{
        FormalError, VerifiedCandidateContextV1, VerifiedFormalCommitV1,
        bounded_context::FormalBoundedContextV1,
    },
    incremental_execution::{ExecutionFactKindV1, ExecutionFence},
    incremental_material::{
        CandidateFactRequestV1, CheckedCommitCore, CheckedFactOriginals, CoreError, FactBudget,
        OriginalObjectStreamReader, VerifiedFactOccurrenceV1, check_candidate_fact_bounded_v1,
        finish_prepared_fact_promotion_v1, prepare_candidate_fact_promotion_v1,
    },
    incremental_state::MerkleNodeReader,
    incremental_value::{VALUE_CHUNK_BYTES, ValueNodeReader, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
use std::{
    cell::RefCell,
    convert::Infallible,
    io::{self, Write},
};

#[derive(Debug)]
pub enum CognitionProofLedgerSourceErrorV1<E> {
    Formal(CoreError<Infallible>),
    Work(FormalError),
    Value(ValueTreeError),
    Original(E),
}
impl<E> From<ValueTreeError> for CognitionProofLedgerSourceErrorV1<E> {
    fn from(error: ValueTreeError) -> Self {
        Self::Value(error)
    }
}
impl<E> From<FormalError> for CognitionProofLedgerSourceErrorV1<E> {
    fn from(error: FormalError) -> Self {
        Self::Work(error)
    }
}

type ReadError<E> = CognitionProofLedgerSourceErrorV1<E>;

pub struct CognitionProofLedgerSelectionV1<'a> {
    pub head: &'a VerifiedFormalCommitV1,
    pub candidate: &'a VerifiedCandidateContextV1,
    pub core: &'a ReservedValue<CheckedCommitCore>,
    pub originals: &'a ReservedValue<CheckedFactOriginals>,
}

pub struct AcceptedCognitionProofLedgerV1 {
    occurrence: ReservedValue<VerifiedFactOccurrenceV1>,
    manifest: CognitionProofLedgerManifestV1,
    fields: [Option<ReservedValue<JsonSubtreeQualificationV1>>; 8],
}

impl AcceptedCognitionProofLedgerV1 {
    pub fn occurrence(&self) -> &VerifiedFactOccurrenceV1 {
        &self.occurrence
    }

    pub fn manifest_for_parent(
        &self,
        parent: &ExecutionFence,
        memory: &MemoryBudget,
    ) -> Result<&CognitionProofLedgerManifestV1, ValueTreeError> {
        if !self.occurrence.uses_budget(memory)
            || self.occurrence.fact_body_id() != parent.parent_commit
            || self.occurrence.roots_id() != parent.parent_roots
        {
            return Err(ValueTreeError::Invalid("Cognition ProofLedger parent/pool"));
        }
        Ok(&self.manifest)
    }

    pub fn field_for_parent(
        &self,
        field: CognitionProofLedgerFieldV1,
        parent: &ExecutionFence,
        memory: &MemoryBudget,
    ) -> Result<Option<&ReservedValue<JsonSubtreeQualificationV1>>, ValueTreeError> {
        self.manifest_for_parent(parent, memory)?
            .require_field_source(field)?;
        Ok(self.fields[field.index()].as_ref())
    }
}

/// Select exactly one independent ProofLedger profile in this accepted body.
/// Every probed Result is streamed and authenticated. Only the selected fixed
/// capsule and its separately qualified detached field roots are retained.
pub fn qualify_current_cognition_proof_ledger_v1<O, M, R, E, C>(
    request: &CognitionProofLedgerSelectionV1<'_>,
    objects: &mut O,
    budget: &mut FactBudget,
    common: &mut FormalBoundedContextV1<'_>,
    pages: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    page_work: &mut JsonReadWorkV1,
) -> Result<ReservedValue<AcceptedCognitionProofLedgerV1>, ReadError<O::Error>>
where
    O: OriginalObjectStreamReader,
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
{
    let memory = common.memory().clone();
    common.consume_steps(1)?;
    pages.check()?;
    if !request.core.uses_budget(&memory)
        || !request.originals.uses_budget(&memory)
        || request.core.body().facts != request.originals.fact_set_id()
        || !objects.allocation_budget().same_pool(&memory)
        || objects.allocation_class() != MemoryClass::Ordinary
        || !pages.values.memory.same_pool(&memory)
        || pages.values.class != MemoryClass::Ordinary
    {
        return Err(ValueTreeError::Invalid("Cognition ProofLedger source pool").into());
    }
    let _scratch = memory
        .reserve(16 << 10, MemoryClass::Ordinary)
        .map_err(ValueTreeError::Memory)?;
    let charge = memory
        .reserve(
            std::mem::size_of::<AcceptedCognitionProofLedgerV1>() + 8 * 512,
            MemoryClass::Ordinary,
        )
        .map_err(ValueTreeError::Memory)?;
    let mut selected = None;
    for (ordinal, fact) in request.core.facts().facts.iter().enumerate() {
        common.consume_steps(1)?;
        if fact.kind != ExecutionFactKindV1::Result {
            continue;
        }
        budget.facts_remaining =
            budget
                .facts_remaining
                .checked_sub(1)
                .ok_or(ValueTreeError::ResourceLimited(
                    "Cognition ProofLedger Result probes",
                ))?;
        let mut sink = ResultProbe {
            prefix: [0; COGNITION_PROOF_LEDGER_MAX_BYTES],
            copied: 0,
            seen: 0,
            digest: blake3::Hasher::new(),
            limit: budget.max_fact_bytes.min(budget.original_bytes_remaining),
            remaining: &mut budget.original_bytes_remaining,
            common: &mut *common,
            failure: None,
        };
        let observed = objects.stream_original(&fact.id, sink.limit, &memory, &mut sink);
        if let Some(failure) = sink.failure.take() {
            return Err(match failure {
                ProbeFailure::Work(error) => ReadError::Work(error),
                ProbeFailure::Value(error) => ReadError::Value(error),
            });
        }
        let observed = observed.map_err(ReadError::Original)?;
        sink.common.charge(16, 32)?;
        if observed != sink.seen || sink.digest.finalize().as_bytes() != &fact.id {
            return Err(ValueTreeError::Invalid("Cognition ProofLedger Result identity").into());
        }
        let prefix = &sink.prefix[..sink.copied];
        sink.common
            .charge(3, 3 * COGNITION_PROOF_LEDGER_MAX_BYTES as u64)?;
        if !is_cognition_proof_ledger_original_v1(prefix) {
            continue;
        }
        if selected.is_some() {
            return Err(ValueTreeError::Invalid("duplicate Cognition ProofLedger Result").into());
        }
        if observed != sink.copied as u64 || !is_cognition_proof_ledger_length_v1(sink.copied) {
            return Err(ValueTreeError::Invalid("Cognition ProofLedger Result length").into());
        }
        sink.common
            .charge(40, (COGNITION_PROOF_LEDGER_MAX_BYTES + 8 * 128) as u64)?;
        let manifest = CognitionProofLedgerManifestV1::from_canonical_bytes(prefix)?;
        selected = Some((ordinal as u64, fact.id, observed, manifest));
    }
    let (ordinal, id, observed, manifest) = selected.ok_or(ValueTreeError::Invalid(
        "missing Cognition ProofLedger Result",
    ))?;
    let (memory, work, cancelled) = common.parts();
    let cancelled = RefCell::new(cancelled);
    let mut stop = || (cancelled.borrow_mut())();
    let mut check = FormalBoundedContextV1::new(memory, work, &mut stop);
    let checked = check_candidate_fact_bounded_v1(
        &CandidateFactRequestV1 {
            kind: ExecutionFactKindV1::Result,
            candidate: request.candidate,
            core: request.core,
            originals: request.originals,
            ordinal,
        },
        &mut check,
        || (cancelled.borrow_mut())(),
    )
    .map_err(ReadError::Formal)?;
    check.charge(4, 128)?;
    if checked.location().original != id
        || checked.original_bytes() != observed
        || checked.roots_id() != manifest.roots
        || manifest.previous_record != request.core.parent_record_id()
    {
        return Err(ValueTreeError::Invalid("Cognition ProofLedger Result roots/parent").into());
    }
    let promotion = prepare_candidate_fact_promotion_v1(&checked, memory, &mut stop)
        .map_err(ReadError::Formal)?;
    let occurrence =
        finish_prepared_fact_promotion_v1(promotion, request.head).map_err(ReadError::Formal)?;
    let mut fields = std::array::from_fn(|_| None);
    for field in CognitionProofLedgerFieldV1::ALL {
        if stop() {
            return Err(ValueTreeError::Cancelled.into());
        }
        if let Some(root) = &manifest.fields[field.index()] {
            fields[field.index()] = Some(qualify_json_subtree_v1(
                profile(field),
                root,
                pages,
                page_work,
            )?);
        }
    }
    pages.check()?;
    if stop() {
        return Err(ValueTreeError::Cancelled.into());
    }
    Ok(charge.retain(AcceptedCognitionProofLedgerV1 {
        occurrence,
        manifest,
        fields,
    }))
}

enum ProbeFailure {
    Work(FormalError),
    Value(ValueTreeError),
}

struct ResultProbe<'a, 'work> {
    prefix: [u8; COGNITION_PROOF_LEDGER_MAX_BYTES],
    copied: usize,
    seen: u64,
    digest: blake3::Hasher,
    limit: u64,
    remaining: &'a mut u64,
    common: &'a mut FormalBoundedContextV1<'work>,
    failure: Option<ProbeFailure>,
}

impl Write for ResultProbe<'_, '_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.failure.is_some() {
            return Err(io::Error::other("Cognition ProofLedger Result stopped"));
        }
        self.failure = Some(ProbeFailure::Value(ValueTreeError::Invalid(
            "Cognition ProofLedger Result interrupted",
        )));
        let bytes = &bytes[..bytes.len().min(VALUE_CHUNK_BYTES)];
        let len = bytes.len() as u64;
        if len > self.limit - self.seen || len > *self.remaining {
            self.failure = Some(ProbeFailure::Value(ValueTreeError::ResourceLimited(
                "Cognition ProofLedger Result bytes",
            )));
            return Err(io::Error::other("Cognition ProofLedger Result allowance"));
        }
        let take = bytes.len().min(self.prefix.len() - self.copied);
        if let Err(error) = self.common.charge(len.div_ceil(64) + 1, len + take as u64) {
            self.failure = Some(ProbeFailure::Work(error));
            return Err(io::Error::other("Cognition ProofLedger Result work"));
        }
        *self.remaining -= len;
        self.prefix[self.copied..self.copied + take].copy_from_slice(&bytes[..take]);
        self.copied += take;
        self.seen += len;
        self.digest.update(bytes);
        self.failure = None;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.failure.is_some() {
            Err(io::Error::other("Cognition ProofLedger Result stopped"))
        } else {
            Ok(())
        }
    }
}

#[cfg(all(test, unix))]
#[path = "incremental_cognition_proof_ledger_selection_tests.rs"]
mod tests;
