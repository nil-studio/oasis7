//! GEN reads its signed headers from the candidate and streams catalog leaves
//! from the physical ObjectStore. Both sources use the caller's remaining Work.
use super::*;
use crate::incremental_page_store::StatePageSession;
use oasis7_formal_protocol::{
    controlled_authority::formal::bounded_context::FormalBoundedContextV1,
    incremental_execution::{ExecutionError, ExecutionFactKindV1},
    incremental_material::{
        CandidateFactRequestV1, CheckedCommitCore, CheckedNativeEnvironment, CoreError,
        ExecutionArtifactBudget, ExecutionArtifactReadContext, FactBudget, GenRuntimeResultV1,
        OriginalArtifactBudget, OriginalObjectStreamReader, check_candidate_fact_bounded_v1,
        check_candidate_fact_v1, verify_execution_artifacts_with_work,
        verify_gen_fact_originals_with_work,
    },
};
use std::{cell::RefCell, io::Write};

type Reconcile<'a> = dyn FnMut(&PageIoBudget, &PageIoBudget) -> Result<(), FormalError> + 'a;

/// Only this source reaches the real retained namespace. Package headers and
/// signed fact bytes bypass it and require their own later publication.
pub(super) struct DurableOriginals<'s, 'pool, 'io, 'quota> {
    pub(super) store: &'s IncrementalObjectStore<'pool>,
    pub(super) io: &'io mut ObjectIo<'quota>,
    pub(super) reconcile: &'io mut Reconcile<'io>,
}

impl DurableOriginals<'_, '_, '_, '_> {
    fn finish<T>(
        &mut self,
        id: &[u8; 32],
        label: &str,
        before: &PageIoBudget,
        result: Result<T, PageStoreError>,
    ) -> Result<T, FormalError> {
        let paid = (self.reconcile)(before, self.io.physical);
        let value = result
            .map_err(|error| FormalError::Io(format!("{label} {}: {error}", hex::encode(id))))?;
        paid?;
        Ok(value)
    }

    fn sync(&mut self, id: &[u8; 32], length: u64, label: &str) -> Result<(), FormalError> {
        let before = self.io.physical.clone();
        let result = self.store.sync_original_durable(id, length, self.io);
        self.finish(id, label, &before, result)
    }
}

impl OriginalObjectReader for DurableOriginals<'_, '_, '_, '_> {
    type Error = FormalError;

    fn allocation_budget(&self) -> &MemoryBudget {
        self.store.allocation_budget()
    }

    fn allocation_class(&self) -> MemoryClass {
        self.io.class
    }

    fn read_original(
        &mut self,
        id: &[u8; 32],
        cap: usize,
        memory: &MemoryBudget,
    ) -> Result<Arc<ReservedValue<Vec<u8>>>, FormalError> {
        let label = "IWS native external original";
        let before = self.io.physical.clone();
        let result = self
            .store
            .original_reader(self.io)
            .read_original(id, cap, memory);
        let bytes = self.finish(id, label, &before, result)?;
        self.sync(id, bytes.len() as u64, label)?;
        Ok(bytes)
    }
}

impl OriginalObjectStreamReader for DurableOriginals<'_, '_, '_, '_> {
    fn stream_original(
        &mut self,
        id: &[u8; 32],
        cap: u64,
        memory: &MemoryBudget,
        output: &mut dyn Write,
    ) -> Result<u64, FormalError> {
        let label = "IWS GEN original";
        let before = self.io.physical.clone();
        let result = self
            .store
            .original_reader(self.io)
            .stream_original(id, cap, memory, output);
        let length = self.finish(id, label, &before, result)?;
        self.sync(id, length, label)?;
        Ok(length)
    }
}

struct GenOriginals<'a, 'm, O> {
    signed: ClosedRecordOriginalReader<'a, 'm>,
    external: &'a mut O,
    remaining_bytes: u64,
    // Catalog leaves always live in the physical object namespace. During the
    // subsequent fact pass the signed package takes precedence for supplied IDs.
    fact_input: Option<[u8; 32]>,
}

impl<O> OriginalObjectReader for GenOriginals<'_, '_, O> {
    type Error = FormalError;

    fn allocation_budget(&self) -> &MemoryBudget {
        self.signed.memory
    }

    fn allocation_class(&self) -> MemoryClass {
        MemoryClass::Ordinary
    }

    fn read_original(
        &mut self,
        id: &[u8; 32],
        max_bytes: usize,
        memory: &MemoryBudget,
    ) -> Result<Arc<ReservedValue<Vec<u8>>>, FormalError> {
        let cap = max_bytes.min(usize::try_from(self.remaining_bytes).unwrap_or(usize::MAX));
        let bytes = self
            .signed
            .read_original(id, cap, memory)
            .map_err(invalid)?;
        (self.signed.debit)(bytes.len()).map_err(invalid)?;
        self.remaining_bytes -= bytes.len() as u64;
        Ok(bytes)
    }
}

struct MeteredOutput<'a> {
    output: &'a mut dyn Write,
    debit: &'a mut dyn FnMut(usize) -> Result<(), String>,
}

impl Write for MeteredOutput<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        (self.debit)(bytes.len()).map_err(std::io::Error::other)?;
        self.output.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.output.flush()
    }
}

impl<O: OriginalObjectStreamReader<Error = FormalError>> OriginalObjectStreamReader
    for GenOriginals<'_, '_, O>
{
    fn stream_original(
        &mut self,
        id: &[u8; 32],
        max_bytes: u64,
        memory: &MemoryBudget,
        output: &mut dyn Write,
    ) -> Result<u64, FormalError> {
        if max_bytes > self.remaining_bytes {
            return Err(invalid("IWS GEN catalog original byte allowance"));
        }
        if let Some(input) = self.fact_input {
            if let Some(bytes) = self.signed.find_bytes(id).map_err(invalid)? {
                if bytes.len() as u64 > max_bytes {
                    return Err(invalid("IWS signed GEN fact byte allowance"));
                }
                for chunk in
                    bytes.chunks(oasis7_formal_protocol::incremental_value::VALUE_CHUNK_BYTES)
                {
                    (self.signed.debit)(chunk.len()).map_err(invalid)?;
                    output
                        .write_all(chunk)
                        .map_err(|e| invalid(e.to_string()))?;
                }
                self.remaining_bytes -= bytes.len() as u64;
                return Ok(bytes.len() as u64);
            }
            if id == &input {
                return Err(invalid("IWS signed GEN activation Input absent"));
            }
        }
        let length = self.external.stream_original(
            id,
            max_bytes,
            memory,
            &mut MeteredOutput {
                output,
                debit: self.signed.debit,
            },
        )?;
        self.remaining_bytes = self
            .remaining_bytes
            .checked_sub(length)
            .filter(|_| length <= max_bytes)
            .ok_or_else(|| invalid("IWS GEN streamed original allowance"))?;
        Ok(length)
    }
}

pub(super) struct GenesisCandidate<'a> {
    pub(super) core: &'a ReservedValue<CheckedCommitCore>,
    pub(super) material: &'a ClosedRecord,
    pub(super) context: &'a VerifiedCandidateContextV1,
}

pub(super) fn verify<O: OriginalObjectStreamReader<Error = FormalError>>(
    candidate: GenesisCandidate<'_>,
    native: &ReservedValue<CheckedNativeEnvironment>,
    source: ExecutionArtifactReadContext<'_, O, StatePageSession<'_>>,
    core_budget: CoreBudget,
    bounded: &RefCell<Option<&mut FormalBoundedContextV1<'_>>>,
    mut cancelled: impl FnMut() -> bool,
) -> Result<(), FormalError> {
    // Reserve exactly the manifest and two inventory descriptor occurrences.
    // GenOriginals enforces one byte allowance across interleaved header and
    // leaf reads. The verifier additionally caps each source independently.
    let core = candidate.core;
    let fact_count =
        u64::try_from(core.facts().facts.len()).map_err(|_| invalid("IWS GEN fact count"))?;
    let leaves = core_budget
        .objects_remaining
        .checked_sub(3 + fact_count)
        .ok_or_else(|| invalid("IWS GEN catalog header allowance"))?;
    let bytes = core_budget.original_bytes_remaining;
    let mut budget = ExecutionArtifactBudget {
        structural: CoreBudget {
            objects_remaining: 3,
            ..core_budget
        },
        originals: OriginalArtifactBudget {
            objects_remaining: leaves,
            bytes_remaining: bytes,
            max_object_bytes: bytes,
        },
    };
    let mut first_error = None;
    let pay = RefCell::new(|steps, bytes| -> Result<(), ExecutionError> {
        if let Some(ctx) = bounded.borrow_mut().as_deref_mut() {
            ctx.charge(steps, bytes).map_err(|error| {
                first_error.get_or_insert(error);
                ExecutionError::ResourceLimited("IWS GEN artifact Work")
            })?;
        }
        Ok(())
    });
    let mut debit = |bytes: usize| (pay.borrow_mut())(1, bytes as u64).map_err(|e| e.to_string());
    let mut originals = GenOriginals {
        signed: ClosedRecordOriginalReader {
            record: candidate.material,
            memory: source.memory,
            debit: &mut debit,
        },
        external: source.objects,
        remaining_bytes: bytes,
        fact_input: None,
    };
    let checked = (|| -> Result<(), CoreError<FormalError>> {
        verify_execution_artifacts_with_work(
            core,
            native,
            ExecutionArtifactReadContext {
                objects: &mut originals,
                pages: source.pages,
                memory: source.memory,
            },
            &mut budget,
            &mut |steps, bytes| (pay.borrow_mut())(steps, bytes),
            &mut cancelled,
        )?;
        let mut signed_input = [0u8; 32];
        (pay.borrow_mut())(1, candidate.material.payload_digest.len() as u64)?;
        hex::decode_to_slice(&candidate.material.payload_digest, &mut signed_input)
            .map_err(|_| CoreError::Invalid("GEN package Input digest"))?;
        if signed_input != core.original_input_id() {
            return Err(CoreError::Invalid("GEN package/activation Input binding"));
        }
        originals.fact_input = Some(signed_input);
        let mut facts = FactBudget {
            facts_remaining: fact_count,
            original_bytes_remaining: originals.remaining_bytes,
            max_fact_bytes: originals.remaining_bytes,
        };
        let (observed, runtime) = verify_gen_fact_originals_with_work(
            core,
            &mut originals,
            source.memory,
            &mut facts,
            &mut |s, b| (pay.borrow_mut())(s, b),
            &mut cancelled,
        )?;
        // The authority binds the activation payload. Locate each matching Input
        // in the authenticated order, independent of the caller or package order.
        let selected = runtime.selected_ordinal()?;
        for (ordinal, fact) in core.facts().facts.iter().enumerate() {
            (pay.borrow_mut())(1, fact.id.len() as u64)?;
            let activation =
                fact.kind == ExecutionFactKindV1::Input && fact.id == core.original_input_id();
            if activation || ordinal as u64 == selected {
                let request = CandidateFactRequestV1 {
                    kind: fact.kind,
                    candidate: candidate.context,
                    core,
                    originals: &observed,
                    ordinal: ordinal as u64,
                };
                let occurrence = match bounded.borrow_mut().as_deref_mut() {
                    Some(ctx) => check_candidate_fact_bounded_v1(&request, ctx, &mut cancelled),
                    None => check_candidate_fact_v1(&request, source.memory, &mut cancelled),
                }.map_err(|error| CoreError::Object(match error {
                    CoreError::Binding(oasis7_formal_protocol::controlled_authority::formal::incremental::BindingError::Protocol(formal)) => formal,
                    other => invalid(other.to_string()),
                }))?;
                if ordinal as u64 == selected {
                    GenRuntimeResultV1::verify_candidate(
                        &runtime,
                        &occurrence,
                        source.memory,
                        &mut |s, b| (pay.borrow_mut())(s, b),
                    )?;
                } else if occurrence.location().original != signed_input {
                    return Err(CoreError::Invalid("GEN activation Input occurrence"));
                }
            }
        }
        Ok(())
    })();
    checked.map_err(|e| {
        first_error
            .or_else(|| source.pages.take_read_error().map(page_store_formal_error))
            .unwrap_or_else(|| match e {
                CoreError::Object(error) => error,
                other => invalid(format!("IWS GEN material: {other}")),
            })
    })
}
