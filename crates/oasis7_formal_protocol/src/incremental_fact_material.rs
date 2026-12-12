//! Exact original bytes for the current ordered facts, without materializing
//! entire inputs/responses/events. Byte identity is not semantic validation.
use super::*;
use std::io::Write;

/// Output is provisional until the source returns successfully. Implementors
/// must honor Write's partial-write/error contract and their own IO allowances.
pub trait OriginalObjectStreamReader: OriginalObjectReader {
    /// An explicitly supplied read/write session may expose provisional writes.
    /// Existing read-only sessions keep this absent; byte persistence grants no
    /// business admission, complete closure, or acceptance authority.
    fn original_writer(
        &mut self,
    ) -> Option<&mut dyn OriginalObjectStreamWriter<Error = Self::Error>> {
        None
    }
    fn stream_original(
        &mut self,
        id: &[u8; 32],
        max_bytes: u64,
        memory: &MemoryBudget,
        output: &mut dyn Write,
    ) -> Result<u64, Self::Error>;
}
/// Provisional byte storage. Consumers still verify exact readback and the
/// complete candidate closure independently before any formal publication.
pub trait OriginalObjectStreamWriter {
    type Error;
    fn write_original(
        &mut self,
        input: &mut dyn std::io::Read,
        length: u64,
        expected_id: [u8; 32],
        memory: &MemoryBudget,
    ) -> Result<[u8; 32], Self::Error>;
}
pub struct FactBudget {
    pub facts_remaining: u64,
    pub original_bytes_remaining: u64,
    pub max_fact_bytes: u64,
}
/// Attests only raw byte identity of every occurrence in this exact FactSet.
/// No constructor/Clone/receipt/acceptance capability is exposed. Payload type,
/// business semantics and the other complete-material obligations remain.
#[derive(Debug)]
pub struct CheckedFactOriginals {
    body: [u8; 32],
    facts: [u8; 32],
    counts: [u64; 3],
    bytes: u64,
    occurrences: ReservedValue<Vec<CheckedFactOccurrence>>,
}
#[derive(Debug)]
pub(super) struct CheckedFactOccurrence {
    pub(super) kind: ExecutionFactKindV1,
    pub(super) id: [u8; 32],
    pub(super) bytes: u64,
}
impl CheckedFactOriginals {
    pub fn body_id(&self) -> [u8; 32] {
        self.body
    }
    pub fn fact_set_id(&self) -> [u8; 32] {
        self.facts
    }
    /// Ordered-kind totals: Input, Result, Event. Duplicates count as occurrences.
    pub fn counts(&self) -> [u64; 3] {
        self.counts
    }
    pub fn original_bytes(&self) -> u64 {
        self.bytes
    }
    pub(super) fn checked_occurrence(
        &self,
        ordinal: usize,
        memory: &MemoryBudget,
    ) -> Result<Option<&CheckedFactOccurrence>, &'static str> {
        let required = self
            .occurrences
            .capacity()
            .checked_mul(std::mem::size_of::<CheckedFactOccurrence>())
            .ok_or("fact observation capacity overflow")?;
        if !self.occurrences.uses_budget(memory) || self.occurrences.reserved_bytes() < required {
            return Err("fact observation memory pool/charge");
        }
        Ok(self.occurrences.get(ordinal))
    }
}
enum StreamStop {
    Observation(ExecutionError),
    Cancelled,
    Limited,
    Interrupted,
}
struct HashSink<'a, C, H> {
    observe: H,
    hash: blake3::Hasher,
    bytes: u64,
    limit: u64,
    cancelled: &'a mut C,
    stop: Option<StreamStop>,
}
impl<C: FnMut() -> bool, H: FnMut(&[u8]) -> Result<(), ExecutionError>> Write
    for HashSink<'_, C, H>
{
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.stop.is_some() {
            return Err(std::io::Error::other("original stream stopped"));
        }
        // A source can catch an unwind from either callback and retry output.
        // Keep this stream poisoned until all callback/hash work completes.
        self.stop = Some(StreamStop::Interrupted);
        if (self.cancelled)() {
            self.stop = Some(StreamStop::Cancelled);
            return Err(std::io::Error::other("original stream cancelled"));
        }
        // Bound hash/cancellation work even if an adapter passes a huge slice.
        let count = bytes.len().min(crate::incremental_value::VALUE_CHUNK_BYTES);
        if self
            .bytes
            .checked_add(count as u64)
            .is_none_or(|end| end > self.limit)
        {
            self.stop = Some(StreamStop::Limited);
            return Err(std::io::Error::other("original stream byte allowance"));
        }
        if let Err(error) = (self.observe)(&bytes[..count]) {
            self.stop = Some(StreamStop::Observation(error));
            return Err(std::io::Error::other("original stream observation stopped"));
        }
        self.hash.update(&bytes[..count]);
        self.bytes += count as u64;
        self.stop = None;
        Ok(count)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        if self.stop.is_some() {
            Err(std::io::Error::other("original stream stopped"))
        } else {
            Ok(())
        }
    }
}

pub fn verify_fact_originals<O: OriginalObjectStreamReader>(
    core: &CheckedCommitCore,
    objects: &mut O,
    memory: &MemoryBudget,
    budget: &mut FactBudget,
    cancelled: impl FnMut() -> bool,
) -> Result<ReservedValue<CheckedFactOriginals>, CoreError<O::Error>> {
    verify_fact_originals_with_work(core, objects, memory, budget, &mut |_, _| Ok(()), cancelled)
}

/// Verify every ordered original and meter observation metadata and the body
/// digest. The supplied reader continues to own streaming and physical IO.
pub fn verify_fact_originals_with_work<O: OriginalObjectStreamReader>(
    core: &CheckedCommitCore,
    objects: &mut O,
    memory: &MemoryBudget,
    budget: &mut FactBudget,
    work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
    mut cancelled: impl FnMut() -> bool,
) -> Result<ReservedValue<CheckedFactOriginals>, CoreError<O::Error>> {
    observe_fact_originals(core, objects, memory, budget, work, None, &mut cancelled)
}

/// Paid observations from the same physical FactSet streaming pass.
pub type CheckedGenFactOriginals = (
    ReservedValue<CheckedFactOriginals>,
    ReservedValue<GenRuntimeResultV1>,
);

/// Inspect only signed Result occurrences during the same original IO pass.
/// Candidate location and GEN roots must still be bound after the pass succeeds.
pub fn verify_gen_fact_originals_with_work<O: OriginalObjectStreamReader>(
    core: &CheckedCommitCore,
    objects: &mut O,
    memory: &MemoryBudget,
    budget: &mut FactBudget,
    work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
    cancelled: impl FnMut() -> bool,
) -> Result<CheckedGenFactOriginals, CoreError<O::Error>> {
    observe_runtime_history_fact_originals(
        core,
        objects,
        memory,
        budget,
        work,
        cancelled,
        |result| result,
    )
}

type ObservedRuntimeHistoryFactOriginalsV1<T> =
    (ReservedValue<CheckedFactOriginals>, ReservedValue<T>);

fn observe_runtime_history_fact_originals<O: OriginalObjectStreamReader, T>(
    core: &CheckedCommitCore,
    objects: &mut O,
    memory: &MemoryBudget,
    budget: &mut FactBudget,
    work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
    mut cancelled: impl FnMut() -> bool,
    retain: fn(GenRuntimeResultV1) -> T,
) -> Result<ObservedRuntimeHistoryFactOriginalsV1<T>, CoreError<O::Error>> {
    let charge = memory
        .reserve(std::mem::size_of::<T>(), MemoryClass::Ordinary)
        .map_err(ExecutionError::Memory)?;
    let mut result = GenRuntimeResultV1::new();
    let checked = observe_fact_originals(
        core,
        objects,
        memory,
        budget,
        work,
        Some(&mut result),
        &mut cancelled,
    )?;
    work(1, 32)?;
    result.bind_body(&checked);
    Ok((checked, charge.retain(retain(result))))
}

fn observe_fact_originals<O: OriginalObjectStreamReader>(
    core: &CheckedCommitCore,
    objects: &mut O,
    memory: &MemoryBudget,
    budget: &mut FactBudget,
    work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
    mut runtime: Option<&mut GenRuntimeResultV1>,
    mut cancelled: impl FnMut() -> bool,
) -> Result<ReservedValue<CheckedFactOriginals>, CoreError<O::Error>> {
    let charge = memory
        .reserve(16 * 1024, MemoryClass::Ordinary)
        .map_err(ExecutionError::Memory)?;
    if objects.allocation_class() != MemoryClass::Ordinary
        || !objects.allocation_budget().same_pool(memory)
        || !core.facts.uses_budget(memory)
        || !core.catalog.uses_budget(memory)
    {
        return Err(CoreError::Invalid("fact source memory pools"));
    }
    let capacity = core.facts.facts.len();
    let observation_bytes = capacity
        .checked_mul(std::mem::size_of::<CheckedFactOccurrence>())
        .ok_or(CoreError::ResourceLimited("fact observation capacity"))?;
    let observations_charge = memory
        .reserve(observation_bytes, MemoryClass::Ordinary)
        .map_err(ExecutionError::Memory)?;
    let mut occurrences = Vec::new();
    occurrences
        .try_reserve_exact(capacity)
        .map_err(|_| CoreError::ResourceLimited("fact observation allocation"))?;
    if occurrences.capacity() > capacity {
        return Err(CoreError::ResourceLimited("fact observation capacity"));
    }
    let mut counts = [0u64; 3];
    let mut bytes = 0u64;
    for fact in &core.facts.facts {
        work(1, std::mem::size_of::<CheckedFactOccurrence>() as u64)?;
        if cancelled() {
            return Err(CoreError::Cancelled);
        }
        if budget.facts_remaining == 0 {
            return Err(CoreError::ResourceLimited("fact occurrences"));
        }
        let admitted = budget.max_fact_bytes.min(budget.original_bytes_remaining);
        budget.facts_remaining -= 1;
        budget.original_bytes_remaining -= admitted;
        let length = match runtime.as_deref_mut() {
            Some(runtime) if fact.kind == ExecutionFactKindV1::Result => runtime.observe(
                (occurrences.len() as u64, &fact.id),
                objects,
                admitted,
                memory,
                work,
                &mut cancelled,
            )?,
            _ => verify_original_stream(objects, &fact.id, admitted, memory, &mut cancelled)?,
        };
        budget.original_bytes_remaining += admitted - length;
        bytes = bytes
            .checked_add(length)
            .ok_or(CoreError::ResourceLimited("fact byte total"))?;
        let index = match fact.kind {
            ExecutionFactKindV1::Input => 0,
            ExecutionFactKindV1::Result => 1,
            ExecutionFactKindV1::Event => 2,
        };
        counts[index] += 1;
        occurrences.push(CheckedFactOccurrence {
            kind: fact.kind,
            id: fact.id,
            bytes: length,
        });
    }
    if cancelled() {
        return Err(CoreError::Cancelled);
    }
    Ok(charge.retain(CheckedFactOriginals {
        body: core.body.digest_with_work(work)?,
        facts: core.body.facts,
        counts,
        bytes,
        occurrences: observations_charge.retain(occurrences),
    }))
}

/// Caller admits fixed hash metadata and IO allowance before invoking this.
pub(super) fn verify_original_stream<O: OriginalObjectStreamReader>(
    objects: &mut O,
    id: &[u8; 32],
    admitted: u64,
    memory: &MemoryBudget,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<u64, CoreError<O::Error>> {
    verify_original_stream_observed(
        objects,
        id,
        admitted,
        memory,
        MemoryClass::Ordinary,
        cancelled,
        |_| {},
    )
}

pub(super) fn verify_original_stream_observed<O: OriginalObjectStreamReader>(
    objects: &mut O,
    id: &[u8; 32],
    admitted: u64,
    memory: &MemoryBudget,
    class: MemoryClass,
    cancelled: &mut impl FnMut() -> bool,
    mut observe: impl FnMut(&[u8]),
) -> Result<u64, CoreError<O::Error>> {
    verify_original_stream_observing(objects, id, admitted, memory, class, cancelled, |chunk| {
        observe(chunk);
        Ok(())
    })
}

fn verify_original_stream_observing<O: OriginalObjectStreamReader>(
    objects: &mut O,
    id: &[u8; 32],
    admitted: u64,
    memory: &MemoryBudget,
    class: MemoryClass,
    cancelled: &mut impl FnMut() -> bool,
    observe: impl FnMut(&[u8]) -> Result<(), ExecutionError>,
) -> Result<u64, CoreError<O::Error>> {
    if !objects.allocation_budget().same_pool(memory) || objects.allocation_class() != class {
        return Err(CoreError::Invalid("original stream source pool/class"));
    }
    let mut sink = HashSink {
        observe,
        hash: blake3::Hasher::new(),
        bytes: 0,
        limit: admitted,
        cancelled,
        stop: None,
    };
    let streamed = objects.stream_original(id, admitted, memory, &mut sink);
    match sink.stop {
        Some(StreamStop::Observation(error)) => return Err(error.into()),
        Some(StreamStop::Cancelled) => return Err(CoreError::Cancelled),
        Some(StreamStop::Limited) => {
            return Err(CoreError::ResourceLimited("original stream bytes"));
        }
        Some(StreamStop::Interrupted) => {
            return Err(CoreError::Invalid("original stream interrupted"));
        }
        None => {}
    }
    let length = streamed.map_err(CoreError::Object)?;
    if length != sink.bytes || sink.hash.finalize().as_bytes() != id {
        return Err(CoreError::Invalid("original stream length/hash"));
    }
    if cancelled() {
        return Err(CoreError::Cancelled);
    }
    Ok(length)
}

#[path = "incremental_gen_runtime_result.rs"]
mod gen_runtime_result;
pub use gen_runtime_result::GenRuntimeResultV1;

#[path = "incremental_ordinary_runtime_result.rs"]
// dark: #8600
mod ordinary_runtime_result;
pub use ordinary_runtime_result::*;
