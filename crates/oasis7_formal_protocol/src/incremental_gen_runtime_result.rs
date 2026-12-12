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
        self.selected_ordinal_for(RuntimeHistoryPhase::GENESIS)
    }

    pub(super) fn selected_ordinal_for(
        &self,
        phase: RuntimeHistoryPhase,
    ) -> Result<u64, ExecutionError> {
        if self.duplicate {
            return Err(ExecutionError::Invalid(phase.duplicate));
        }
        self.selected
            .as_ref()
            .map(|source| source.0)
            .ok_or(ExecutionError::Invalid(phase.missing))
    }

    pub fn verify_candidate(
        selected: &ReservedValue<Self>,
        occurrence: &ReservedValue<CheckedCandidateFactOccurrenceV1>,
        memory: &MemoryBudget,
        work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
    ) -> Result<(), ExecutionError> {
        if !selected.uses_budget(memory) {
            return Err(ExecutionError::Invalid(RuntimeHistoryPhase::GENESIS.owner));
        }
        selected.decode_candidate(occurrence, memory, RuntimeHistoryPhase::GENESIS, work, drop)
    }

    pub(super) fn decode_candidate<T, E: From<ExecutionError>>(
        &self,
        occurrence: &ReservedValue<CheckedCandidateFactOccurrenceV1>,
        memory: &MemoryBudget,
        phase: RuntimeHistoryPhase,
        work: &mut dyn FnMut(u64, u64) -> Result<(), E>,
        finish: fn(RuntimeHistoryManifestV1) -> T,
    ) -> Result<T, E> {
        if !occurrence.uses_budget(memory) || self.duplicate {
            return Err(ExecutionError::Invalid(phase.owner).into());
        }
        let (ordinal, id, length, capsule) = self
            .selected
            .as_ref()
            .ok_or(ExecutionError::Invalid(phase.missing))?;
        let location = occurrence.location();
        work(2, (id.len() + self.body.len()) as u64)?;
        if occurrence.body_id() != self.body
            || occurrence.kind() != ExecutionFactKindV1::Result
            || (location.height == 0) != phase.genesis
            || location.ordinal != *ordinal
            || location.original != *id
            || occurrence.original_bytes() != *length
            || *length != CAPSULE_BYTES as u64
        {
            return Err(ExecutionError::Invalid(phase.occurrence).into());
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
            .map_err(|_| ExecutionError::Invalid(phase.framing))?;
        work(1, manifest.roots.len() as u64)?;
        if manifest.roots != occurrence.roots_id()
            || manifest.previous_view.is_none() != phase.genesis
        {
            return Err(ExecutionError::Invalid(phase.roots).into());
        }
        Ok(finish(manifest))
    }
}

#[derive(Clone, Copy)]
pub(super) struct RuntimeHistoryPhase {
    genesis: bool,
    duplicate: &'static str,
    missing: &'static str,
    owner: &'static str,
    occurrence: &'static str,
    framing: &'static str,
    roots: &'static str,
}

impl RuntimeHistoryPhase {
    const GENESIS: Self = Self {
        genesis: true,
        duplicate: "duplicate GEN Runtime History Result",
        missing: "missing GEN Runtime History Result",
        owner: "GEN Runtime History Result owner",
        occurrence: "GEN Runtime History Result occurrence/length",
        framing: "GEN Runtime History Result framing/window",
        roots: "GEN Runtime History Result roots/parent",
    };

    pub(super) const ORDINARY: Self = Self {
        genesis: false,
        duplicate: "duplicate ordinary Runtime History Result",
        missing: "missing ordinary Runtime History Result",
        owner: "ordinary Runtime History Result owner",
        occurrence: "ordinary Runtime History Result occurrence/length",
        framing: "ordinary Runtime History Result framing/window",
        roots: "ordinary Runtime History Result roots/parent",
    };
}
