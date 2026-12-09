//! The optional original Cognition runtime binding in the ProofLedger.
use crate::incremental_cognition_fields::CognitionEnvelopeRefV1;
use oasis7_formal_protocol::{
    controlled_authority::formal::{
        FormalError, VerifiedCandidateContextV1, VerifiedFormalCommitV1,
        bounded_cbor_data::{
            BoundedCborDataErrorV1, CborDataLayoutV1, CborDataLimitsV1, PaidCborDataV1,
            decode_closed_cbor_data_v1,
        },
        bounded_context::{FormalBoundedContextV1, FormalBoundedWorkV1},
    },
    incremental_execution::{
        ExecutionError, ExecutionFactKindV1, ExecutionFactRefV1, ExecutionFence, RootSetV1,
    },
    incremental_material::{
        CandidateFactRequestV1, CheckedCommitCore, CheckedFactOriginals, CoreError, FactBudget,
        OriginalObjectReader, VerifiedFactOccurrenceV1, check_candidate_fact_bounded_v1,
        finish_prepared_fact_promotion_v1, prepare_candidate_fact_promotion_v1,
    },
    incremental_value::{VALUE_CHUNK_BYTES, ValueTreeError},
};
use oasis7_proto::memory_budget::{
    MemoryBudget, MemoryClass, MemoryLimitExceeded, MemoryReservation, ReservedValue,
};
use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamContextV1, CanonicalCborStreamError,
    CanonicalCborWorkV1, compare_canonical_cbor_v1, stream_canonical_cbor_v1,
};
use serde_json::Value;
use std::{
    borrow::Borrow,
    cell::RefCell,
    convert::Infallible,
    io::{self, Write},
    mem::size_of,
};

const MAGIC: &[u8; 8] = b"O7CGBND1";
const PRESENCE: usize = MAGIC.len() + 32;
const HEADER: usize = PRESENCE + 1;
const INVALID: &str = "Cognition ProofLedger runtime binding";

#[derive(Debug)]
pub enum CognitionProofBindingErrorV1<E> {
    Value(ValueTreeError),
    Work(FormalError),
    Data(BoundedCborDataErrorV1),
    Formal(CoreError<Infallible>),
    Original(E),
}

impl<E> From<ValueTreeError> for CognitionProofBindingErrorV1<E> {
    fn from(error: ValueTreeError) -> Self {
        Self::Value(error)
    }
}

impl<E> From<FormalError> for CognitionProofBindingErrorV1<E> {
    fn from(error: FormalError) -> Self {
        Self::Work(error)
    }
}

impl<E> From<BoundedCborDataErrorV1> for CognitionProofBindingErrorV1<E> {
    fn from(error: BoundedCborDataErrorV1) -> Self {
        Self::Data(error)
    }
}

type Result<T, E = Infallible> = std::result::Result<T, CognitionProofBindingErrorV1<E>>;

pub struct CognitionProofBindingOriginalV1 {
    bytes: Vec<u8>,
    fact: ExecutionFactRefV1,
}

impl CognitionProofBindingOriginalV1 {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn fact(&self) -> ExecutionFactRefV1 {
        self.fact
    }
}

/// Encode borrows of the existing original field. The fixed prefix identifies
/// the typed ProofLedger material and binds its presence to the actual roots.
pub fn prepare_cognition_proof_binding_original_v1(
    roots: &RootSetV1,
    original: Option<CognitionEnvelopeRefV1<'_>>,
    limits: &CborDataLimitsV1,
    common: &mut FormalBoundedContextV1<'_>,
) -> Result<ReservedValue<CognitionProofBindingOriginalV1>> {
    let original = original.and_then(|envelope| envelope.field("runtime_binding"));
    encode_cognition_proof_binding(roots, original, limits, common)
}

fn encode_cognition_proof_binding(
    roots: &RootSetV1,
    original: Option<&Value>,
    limits: &CborDataLimitsV1,
    common: &mut FormalBoundedContextV1<'_>,
) -> Result<ReservedValue<CognitionProofBindingOriginalV1>> {
    let roots = root_digest(roots, common)?;
    let payload = match original {
        Some(value) => canonical(value, limits, common, Wire::Write(&mut io::sink()))?,
        None => 0,
    };
    let length = HEADER
        .checked_add(payload)
        .filter(|length| *length <= limits.max_wire_bytes)
        .ok_or(ValueTreeError::ResourceLimited(INVALID))?;
    common.charge(1, length as u64)?;
    let fee = common
        .memory()
        .reserve(
            length
                .checked_add(size_of::<CognitionProofBindingOriginalV1>())
                .ok_or(ValueTreeError::ResourceLimited(INVALID))?,
            MemoryClass::Ordinary,
        )
        .map_err(ValueTreeError::Memory)?;
    let mut bytes = Vec::with_capacity(length);
    if bytes.capacity() != length {
        return Err(ValueTreeError::ResourceLimited(INVALID).into());
    }
    bytes.resize(length, 0);
    bytes[..MAGIC.len()].copy_from_slice(MAGIC);
    bytes[MAGIC.len()..PRESENCE].copy_from_slice(&roots);
    if let Some(value) = original {
        bytes[PRESENCE] = 1;
        let mut target = &mut bytes[HEADER..];
        if canonical(value, limits, common, Wire::Write(&mut target))? != payload
            || !target.is_empty()
        {
            return Err(ValueTreeError::Invalid(INVALID).into());
        }
    }
    let id = flat_digest(&bytes, common)?;
    Ok(fee.retain(CognitionProofBindingOriginalV1 {
        bytes,
        fact: ExecutionFactRefV1 {
            kind: ExecutionFactKindV1::Result,
            id,
        },
    }))
}

pub struct CognitionProofBindingRequestV1<'a> {
    pub head: &'a VerifiedFormalCommitV1,
    pub candidate: &'a VerifiedCandidateContextV1,
    pub core: &'a ReservedValue<CheckedCommitCore>,
    pub originals: &'a ReservedValue<CheckedFactOriginals>,
}

pub struct AcceptedCognitionProofBindingV1 {
    occurrence: ReservedValue<VerifiedFactOccurrenceV1>,
    binding: Option<PaidCborDataV1<Value>>,
}

impl AcceptedCognitionProofBindingV1 {
    pub fn occurrence(&self) -> &ReservedValue<VerifiedFactOccurrenceV1> {
        &self.occurrence
    }

    /// Read the raw field against the exact ordinary Tick parent and pool.
    pub fn binding_for_parent(
        &self,
        fence: &ExecutionFence,
        memory: &MemoryBudget,
    ) -> std::result::Result<Option<&Value>, ValueTreeError> {
        if self.occurrence.head_body_id() != fence.parent_commit
            || self.occurrence.roots_id() != fence.parent_roots
            || !self.occurrence.uses_budget(memory)
        {
            return Err(ValueTreeError::Invalid(
                "Cognition ProofLedger binding parent/pool",
            ));
        }
        Ok(self.binding.as_ref().map(Borrow::borrow))
    }
}

pub struct CognitionProofBindingCarryRequestV1<'a> {
    pub source: &'a ReservedValue<AcceptedCognitionProofBindingV1>,
    pub live: &'a ExecutionFence,
    pub parent: &'a RootSetV1,
    pub after: &'a RootSetV1,
}

/// Carry the unchanged signed optional original into the frozen after roots
/// of the enclosing ordinary Tick. Binding replacement has its own authority.
// dark: #8600
pub fn prepare_cognition_proof_binding_carry_v1(
    request: CognitionProofBindingCarryRequestV1<'_>,
    limits: &CborDataLimitsV1,
    common: &mut FormalBoundedContextV1<'_>,
) -> Result<ReservedValue<CognitionProofBindingOriginalV1>> {
    let compared = request
        .after
        .world_id
        .len()
        .checked_add(128)
        .ok_or(ValueTreeError::ResourceLimited(INVALID))?;
    common.charge(8, compared as u64)?;
    if !request.source.uses_budget(common.memory())
        || root_digest(request.parent, common)? != request.live.parent_roots
        || request.after.world_id != request.parent.world_id
        || request.after.genesis_config != request.parent.genesis_config
        || request.parent.height.checked_add(1) != Some(request.after.height)
        || request.parent.simulation_tick.saturating_add(1) != request.after.simulation_tick
    {
        return Err(
            ValueTreeError::Invalid("Cognition ProofLedger binding carry roots/pool").into(),
        );
    }
    let original = request
        .source
        .binding_for_parent(request.live, common.memory())?;
    encode_cognition_proof_binding(request.after, original, limits, common)
}

/// Resolve exactly one typed original in the actual signed current body. Keep
/// only the matching original live while each other Result is read and verified.
pub fn qualify_cognition_proof_binding_v1<O: OriginalObjectReader>(
    request: &CognitionProofBindingRequestV1<'_>,
    objects: &mut O,
    budget: &mut FactBudget,
    limits: &CborDataLimitsV1,
    common: &mut FormalBoundedContextV1<'_>,
) -> Result<ReservedValue<AcceptedCognitionProofBindingV1>, O::Error> {
    let memory = common.memory().clone();
    common.consume_steps(1)?;
    if !request.core.uses_budget(&memory)
        || !request.originals.uses_budget(&memory)
        || !objects.allocation_budget().same_pool(&memory)
        || objects.allocation_class() != MemoryClass::Ordinary
        || request.core.body().facts != request.originals.fact_set_id()
    {
        return Err(ValueTreeError::Invalid(INVALID).into());
    }
    let mut selected = None;
    for (ordinal, fact) in request.core.facts().facts.iter().enumerate() {
        common.consume_steps(1)?;
        if fact.kind != ExecutionFactKindV1::Result {
            continue;
        }
        budget.facts_remaining = budget
            .facts_remaining
            .checked_sub(1)
            .ok_or(ValueTreeError::ResourceLimited(INVALID))?;
        let maximum = usize::try_from(budget.max_fact_bytes.min(budget.original_bytes_remaining))
            .unwrap_or(usize::MAX);
        let bytes = objects
            .read_original(&fact.id, maximum, &memory)
            .map_err(CognitionProofBindingErrorV1::Original)?;
        if bytes.len() > maximum
            || !bytes.uses_budget(&memory)
            || bytes.reserved_bytes() < bytes.capacity()
        {
            return Err(ValueTreeError::Invalid(INVALID).into());
        }
        budget.original_bytes_remaining -= bytes.len() as u64;
        if flat_digest(&bytes, common)? != fact.id {
            return Err(ValueTreeError::Invalid("Cognition ProofLedger original identity").into());
        }
        common.charge(1, MAGIC.len() as u64)?;
        if bytes.starts_with(MAGIC) {
            if selected.is_some() {
                return Err(
                    ValueTreeError::Invalid("duplicate Cognition ProofLedger binding").into(),
                );
            }
            selected = Some((
                u64::try_from(ordinal).map_err(|_| ValueTreeError::Invalid(INVALID))?,
                fact.id,
                bytes,
            ));
        }
    }
    let (ordinal, original_id, bytes) = selected.ok_or(ValueTreeError::Invalid(
        "missing Cognition ProofLedger binding",
    ))?;
    let (memory_ref, work, cancelled) = common.parts();
    let cancelled = RefCell::new(cancelled);
    let mut metered = || (cancelled.borrow_mut())();
    let mut check_context = FormalBoundedContextV1::new(memory_ref, work, &mut metered);
    let checked = check_candidate_fact_bounded_v1(
        &CandidateFactRequestV1 {
            kind: ExecutionFactKindV1::Result,
            candidate: request.candidate,
            core: request.core,
            originals: request.originals,
            ordinal,
        },
        &mut check_context,
        || (cancelled.borrow_mut())(),
    )
    .map_err(CognitionProofBindingErrorV1::Formal)?;
    let promotion =
        prepare_candidate_fact_promotion_v1(&checked, &memory, || (cancelled.borrow_mut())())
            .map_err(CognitionProofBindingErrorV1::Formal)?;
    let occurrence = finish_prepared_fact_promotion_v1(promotion, request.head)
        .map_err(CognitionProofBindingErrorV1::Formal)?;
    common.charge(1, HEADER as u64)?;
    if occurrence.allocation_class() != MemoryClass::Ordinary
        || occurrence.fact_body_id() != occurrence.head_body_id()
        || occurrence.location().original != original_id
        || occurrence.original_bytes() != bytes.len() as u64
        || bytes.get(MAGIC.len()..PRESENCE) != Some(occurrence.roots_id().as_slice())
    {
        return Err(ValueTreeError::Invalid("Cognition ProofLedger binding occurrence").into());
    }
    let binding = decode_binding(&bytes, limits, common)?;
    let fee = memory
        .reserve(
            size_of::<AcceptedCognitionProofBindingV1>(),
            MemoryClass::Ordinary,
        )
        .map_err(ValueTreeError::Memory)?;
    common.consume_steps(1)?;
    Ok(fee.retain(AcceptedCognitionProofBindingV1 {
        occurrence,
        binding,
    }))
}

fn decode_binding<E>(
    bytes: &[u8],
    limits: &CborDataLimitsV1,
    common: &mut FormalBoundedContextV1<'_>,
) -> Result<Option<PaidCborDataV1<Value>>, E> {
    let payload = bytes
        .get(HEADER..)
        .ok_or(ValueTreeError::Invalid(INVALID))?;
    if bytes.len() > limits.max_wire_bytes {
        return Err(ValueTreeError::ResourceLimited(INVALID).into());
    }
    match bytes[PRESENCE] {
        0 if payload.is_empty() => Ok(None),
        1 if !payload.is_empty() => {
            let decoded = decode_closed_cbor_data_v1::<Value>(
                payload,
                CborDataLayoutV1 {
                    root: size_of::<Value>(),
                    sequence_element: size_of::<Value>(),
                    map_pair: size_of::<(String, Value)>(),
                    set_element: 0,
                    box_pointee: 0,
                    default_heap_per_value: 0,
                    symbols_bytes: 0,
                    visits: 0,
                    missing: None,
                },
                limits,
                common,
            )?
            .map_err(|_| ValueTreeError::Invalid(INVALID))?;
            canonical(decoded.borrow(), limits, common, Wire::Compare(payload))?;
            Ok(Some(decoded))
        }
        _ => Err(ValueTreeError::Invalid(INVALID).into()),
    }
}

fn root_digest(roots: &RootSetV1, common: &mut FormalBoundedContextV1<'_>) -> Result<[u8; 32]> {
    let memory = common.memory().clone();
    let mut failed = None;
    let result =
        roots.digest_bounded_with_work(&memory, MemoryClass::Ordinary, &mut |steps, bytes| {
            common.charge(steps, bytes).map_err(|error| {
                failed = Some(error);
                ExecutionError::Aborted
            })
        });
    if let Some(error) = failed {
        return Err(error.into());
    }
    result.map_err(|error| CognitionProofBindingErrorV1::Formal(CoreError::Execution(error)))
}

fn flat_digest<E>(bytes: &[u8], common: &mut FormalBoundedContextV1<'_>) -> Result<[u8; 32], E> {
    let mut hasher = blake3::Hasher::new();
    for chunk in bytes.chunks(VALUE_CHUNK_BYTES) {
        common.charge(chunk.len().div_ceil(64) as u64 + 1, chunk.len() as u64)?;
        hasher.update(chunk);
    }
    common.charge(16, 32)?;
    Ok(*hasher.finalize().as_bytes())
}

enum Wire<'a> {
    Write(&'a mut dyn Write),
    Compare(&'a [u8]),
}

struct CanonicalLoan<'a, 'stop> {
    memory: &'a MemoryBudget,
    work: &'a FormalBoundedWorkV1,
    cancelled: &'a RefCell<&'stop mut dyn FnMut() -> bool>,
    memory_error: RefCell<Option<MemoryLimitExceeded>>,
    work_error: RefCell<Option<FormalError>>,
}

impl CanonicalCborAllocator for CanonicalLoan<'_, '_> {
    type Charge = MemoryReservation;

    fn reserve(&self, bytes: usize) -> std::result::Result<Self::Charge, CanonicalCborStreamError> {
        self.memory
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(|error| {
                *self.memory_error.borrow_mut() = Some(error);
                CanonicalCborStreamError::ResourceLimited(INVALID)
            })
    }

    fn charge_work(
        &self,
        steps: u64,
        bytes: u64,
    ) -> std::result::Result<(), CanonicalCborStreamError> {
        self.work
            .charge(steps, bytes, &mut **self.cancelled.borrow_mut())
            .map_err(|error| {
                *self.work_error.borrow_mut() = Some(error);
                CanonicalCborStreamError::ResourceLimited(INVALID)
            })
    }
}

fn canonical<E>(
    value: &Value,
    limits: &CborDataLimitsV1,
    common: &mut FormalBoundedContextV1<'_>,
    output: Wire<'_>,
) -> Result<usize, E> {
    let (memory, work, cancelled) = common.parts();
    let cancelled = RefCell::new(cancelled);
    let allocator = CanonicalLoan {
        memory,
        work,
        cancelled: &cancelled,
        memory_error: RefCell::new(None),
        work_error: RefCell::new(None),
    };
    // The allocator debits every actual ABI visit, output and key comparison
    // directly to the same Formal work used by the original reader and codec.
    let work = CanonicalCborWorkV1 {
        visits_remaining: u64::MAX,
        bytes_remaining: u64::MAX,
        max_depth: limits.max_depth,
        max_map_keys: limits.max_wire_bytes,
        max_key_bytes: limits.max_wire_bytes,
    };
    let result = {
        let mut ctx =
            CanonicalCborStreamContextV1::new(&allocator, work, || (cancelled.borrow_mut())());
        match output {
            Wire::Write(w) => {
                stream_canonical_cbor_v1(value, &mut ctx, w).map(|summary| summary.encoded_bytes)
            }
            Wire::Compare(expected) => compare_canonical_cbor_v1(value, expected, &mut ctx)
                .and_then(|same| {
                    if same {
                        Ok(expected.len() as u64)
                    } else {
                        Err(CanonicalCborStreamError::Invalid(INVALID))
                    }
                }),
        }
    };
    if let Some(error) = allocator.work_error.into_inner() {
        return Err(error.into());
    }
    if let Some(error) = allocator.memory_error.into_inner() {
        return Err(ValueTreeError::Memory(error).into());
    }
    result
        .map_err(|error| match error {
            CanonicalCborStreamError::Cancelled => ValueTreeError::Cancelled,
            CanonicalCborStreamError::ResourceLimited(label) => {
                ValueTreeError::ResourceLimited(label)
            }
            CanonicalCborStreamError::Io(error) => ValueTreeError::Io(error),
            CanonicalCborStreamError::Invalid(_) | CanonicalCborStreamError::Poisoned => {
                ValueTreeError::Invalid(INVALID)
            }
        })
        .and_then(|length| {
            usize::try_from(length).map_err(|_| ValueTreeError::ResourceLimited(INVALID))
        })
        .map_err(Into::into)
}

#[cfg(any(test, feature = "test-support"))]
#[path = "incremental_cognition_proof_binding_fixture.rs"]
pub mod test_support;

#[cfg(test)]
#[path = "incremental_cognition_proof_binding_tests.rs"]
mod tests;
