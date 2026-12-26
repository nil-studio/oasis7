#[cfg(test)]
use super::incremental_body::Discard;
use super::{
    World,
    incremental_body::{BodyMutationContext, BodyMutationError},
};
use oasis7_formal_protocol::incremental_value::ValueNodeWriter;
#[cfg(test)]
use oasis7_formal_protocol::{
    incremental_execution::ExecutionTransaction, incremental_state::StateNamespaceV1 as Ns,
};
pub use oasis7_runtime_paged_domain_steps::world::incremental_clock::*;

impl World {
    /// Provisional new-world records for the same registered time field used by
    /// control setters. The receiver admits output metadata; no head is installed.
    /// Full genesis chooses one Time producer, never this helper together with
    /// the WorldState scalar-family producer, and rejects duplicate output keys.
    pub fn write_iws_clock_genesis<
        W: ValueNodeWriter,
        C: FnMut() -> bool,
        F: FnMut(&[u8], [u8; 32]) -> Result<(), BodyMutationError>,
    >(
        &self,
        context: &mut BodyMutationContext<'_, W, C>,
        emit: F,
    ) -> Result<(), BodyMutationError> {
        emit_clock(self.state.time, context, emit)
    }
}

#[cfg(test)]
#[path = "incremental_clock_tests.rs"]
mod tests;
