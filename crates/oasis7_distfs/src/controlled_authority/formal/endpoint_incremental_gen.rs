//! GEN reads its signed headers from the candidate and streams catalog leaves
//! from the physical ObjectStore. Both sources use the caller's remaining Work.
use super::*;
use crate::incremental_page_store::StatePageSession;
use oasis7_formal_protocol::{
    controlled_authority::formal::bounded_context::FormalBoundedContextV1,
    incremental_execution::ExecutionError,
    incremental_material::{
        CheckedCommitCore, CheckedNativeEnvironment, CoreError, ExecutionArtifactBudget,
        ExecutionArtifactReadContext, OriginalArtifactBudget, OriginalObjectStreamReader,
        verify_execution_artifacts_with_work,
    },
};
use std::{cell::RefCell, io::Write};

struct GenOriginals<'a, 'm, O> {
    signed: ClosedRecordOriginalReader<'a, 'm>,
    external: &'a mut O,
    remaining_bytes: u64,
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

impl<O: OriginalObjectStreamReader<Error = PageStoreError>> OriginalObjectStreamReader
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
        self.remaining_bytes -= max_bytes;
        self.external
            .stream_original(
                id,
                max_bytes,
                memory,
                &mut MeteredOutput {
                    output,
                    debit: self.signed.debit,
                },
            )
            .map_err(|e| FormalError::Io(format!("IWS catalog original {}: {e}", hex::encode(id))))
    }
}

pub(super) fn verify<O: OriginalObjectStreamReader<Error = PageStoreError>>(
    core: &CheckedCommitCore,
    native: &ReservedValue<CheckedNativeEnvironment>,
    source: ExecutionArtifactReadContext<'_, O, StatePageSession<'_>>,
    record: &ClosedRecord,
    core_budget: CoreBudget,
    mut bounded: Option<&mut FormalBoundedContextV1<'_>>,
    cancelled: impl FnMut() -> bool,
) -> Result<(), FormalError> {
    // Reserve exactly the manifest and two inventory descriptor occurrences.
    // GenOriginals enforces one byte allowance across interleaved header and
    // leaf reads. The verifier additionally caps each source independently.
    let leaves = core_budget
        .objects_remaining
        .checked_sub(3)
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
        if let Some(ctx) = bounded.as_deref_mut() {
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
            record,
            memory: source.memory,
            debit: &mut debit,
        },
        external: source.objects,
        remaining_bytes: bytes,
    };
    let checked = verify_execution_artifacts_with_work(
        core,
        native,
        ExecutionArtifactReadContext {
            objects: &mut originals,
            pages: source.pages,
            memory: source.memory,
        },
        &mut budget,
        &mut |steps, bytes| (pay.borrow_mut())(steps, bytes),
        cancelled,
    );
    checked.map(|_| ()).map_err(|e| {
        first_error
            .or_else(|| source.pages.take_read_error().map(page_store_formal_error))
            .unwrap_or_else(|| match e {
                CoreError::Object(error) => error,
                other => invalid(format!("IWS GEN catalogs: {other}")),
            })
    })
}
