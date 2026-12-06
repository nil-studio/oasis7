//! Call-local Factory module-state candidate helpers over the one existing
//! `TrustedCommandStage.module_states` latest map.
use crate::world::WorldError;
use crate::world::capability_authorization_command_stage::{
    FactoryStateCandidate, TrustedCommandStage,
};

/// Isolated output of at most one Factory main-state result. It never owns a
/// parent map and only reaches the Stage after the full caller plan accepts.
pub(super) struct FactoryStateBranch {
    candidate: Option<FactoryStateCandidate>,
}

impl FactoryStateBranch {
    pub(super) fn new() -> Self {
        Self { candidate: None }
    }

    /// Read the same Stage latest/base value subsequent commands consume.
    /// Callers perform this read before contributing the call's output.
    pub(super) fn read<'a>(
        &self,
        stage: &'a TrustedCommandStage<'_>,
        module_id: &str,
    ) -> Result<Option<&'a [u8]>, WorldError> {
        if self.candidate.is_some() {
            return Err(WorldError::JournalMismatch);
        }
        stage.borrowed_module_state(module_id)
    }

    /// Consume this branch to prepare its one actual main-state output. An
    /// error drops the candidate and its fees; no parent latest value changes.
    pub(super) fn contribute_state(
        mut self,
        stage: &TrustedCommandStage<'_>,
        module_id: &str,
        new_state: &[u8],
    ) -> Result<Self, WorldError> {
        if self.candidate.is_some() {
            return Err(WorldError::JournalMismatch);
        }
        self.candidate = Some(stage.prepare_factory_module_state_candidate(module_id, new_state)?);
        Ok(self)
    }

    pub(super) fn finish(self) -> Option<FactoryStateCandidate> {
        self.candidate
    }
}

#[cfg(test)]
#[path = "paged_tick_module_states_tests.rs"]
mod tests;
