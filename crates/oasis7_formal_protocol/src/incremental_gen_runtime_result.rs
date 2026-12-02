use super::*;
use crate::incremental_runtime_history_manifest::{
    RUNTIME_HISTORY_MAGIC_V1, RUNTIME_HISTORY_MANIFEST_BYTES_V1 as CAPSULE_BYTES,
    RuntimeHistoryManifestV1,
};

type Capsule = [u8; CAPSULE_BYTES];

/// Provisional source observation. Only an authenticated candidate occurrence
/// can bind this selected original to an actual height, ordinal and Roots.
pub struct GenRuntimeResultV1 {
    body: [u8; 32],
    selected: Option<(u64, [u8; 32], u64, Capsule)>,
    duplicate: bool,
}

impl GenRuntimeResultV1 {
    pub(super) fn new() -> Self {
        Self {
            body: [0; 32],
            selected: None,
            duplicate: false,
        }
    }

    pub(super) fn observe<O: OriginalObjectStreamReader>(
        &mut self,
        occurrence: (u64, &[u8; 32]),
        source: &mut O,
        admitted: u64,
        memory: &MemoryBudget,
        work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<u64, CoreError<O::Error>> {
        let (ordinal, id) = occurrence;
        let _scratch = memory
            .reserve(CAPSULE_BYTES, MemoryClass::Ordinary)
            .map_err(ExecutionError::Memory)?;
        work(1, CAPSULE_BYTES as u64)?;
        let mut capsule = [0; CAPSULE_BYTES];
        let mut used = 0;
        let length = verify_original_stream_observing(
            source,
            id,
            admitted,
            memory,
            MemoryClass::Ordinary,
            cancelled,
            |chunk| {
                let take = chunk.len().min(CAPSULE_BYTES - used);
                work(1, take as u64)?;
                if take != 0 {
                    capsule[used..used + take].copy_from_slice(&chunk[..take]);
                    used += take;
                }
                Ok(())
            },
        )?;
        work(1, used.min(RUNTIME_HISTORY_MAGIC_V1.len()) as u64)?;
        if capsule[..used].starts_with(RUNTIME_HISTORY_MAGIC_V1) {
            if self.selected.is_some() {
                self.duplicate = true;
            } else {
                work(1, (CAPSULE_BYTES + id.len()) as u64)?;
                self.selected = Some((ordinal, *id, length, capsule));
            }
        }
        Ok(length)
    }

    pub(super) fn bind_body(&mut self, originals: &CheckedFactOriginals) {
        self.body = originals.body_id();
    }

    pub fn selected_ordinal(&self) -> Result<u64, ExecutionError> {
        if self.duplicate {
            return Err(ExecutionError::Invalid(
                "duplicate GEN Runtime History Result",
            ));
        }
        self.selected
            .as_ref()
            .map(|v| v.0)
            .ok_or(ExecutionError::Invalid(
                "missing GEN Runtime History Result",
            ))
    }

    pub fn verify_candidate(
        selected: &ReservedValue<Self>,
        occurrence: &ReservedValue<CheckedCandidateFactOccurrenceV1>,
        memory: &MemoryBudget,
        work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
    ) -> Result<(), ExecutionError> {
        if !selected.uses_budget(memory) || !occurrence.uses_budget(memory) || selected.duplicate {
            return Err(ExecutionError::Invalid("GEN Runtime History Result owner"));
        }
        let (ordinal, id, length, capsule) = selected.selected.as_ref().ok_or(
            ExecutionError::Invalid("missing GEN Runtime History Result"),
        )?;
        let location = occurrence.location();
        work(2, (id.len() + selected.body.len()) as u64)?;
        if occurrence.body_id() != selected.body
            || occurrence.kind() != ExecutionFactKindV1::Result
            || location.height != 0
            || location.ordinal != *ordinal
            || location.original != *id
            || occurrence.original_bytes() != *length
            || *length != CAPSULE_BYTES as u64
        {
            return Err(ExecutionError::Invalid(
                "GEN Runtime History Result occurrence/length",
            ));
        }
        // Fixed-size canonical wire; four 32-byte node digests become hex
        // strings, each validated when decoded and again by the manifest.
        let _scratch = memory
            .reserve(
                std::mem::size_of::<RuntimeHistoryManifestV1>() + 4 * 64 + 256,
                MemoryClass::Ordinary,
            )
            .map_err(ExecutionError::Memory)?;
        work(1 + 4 * 3, (CAPSULE_BYTES + 4 * (32 + 2 * 64)) as u64)?;
        let manifest = RuntimeHistoryManifestV1::from_canonical_bytes(capsule)
            .map_err(|_| ExecutionError::Invalid("GEN Runtime History Result framing/window"))?;
        work(1, manifest.roots.len() as u64)?;
        if manifest.roots != occurrence.roots_id() || manifest.previous_view.is_some() {
            return Err(ExecutionError::Invalid(
                "GEN Runtime History Result roots/parent",
            ));
        }
        Ok(())
    }
}
