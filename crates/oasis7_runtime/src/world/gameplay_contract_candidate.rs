//! Hot post-FIFO delivery on an unpublished candidate world. No source
//! lookup, native fallback or authority to install this world.
use super::{World, WorldError, WorldEvent};
use crate::domains::institutions::economic_contract_expiry::{Candidate, Expiry};

/// An already admitted source owns the invocation and its budgets. Each
/// decision borrows its current row. Closing consumes the source even when
/// there were no rows. Dropping the source on failure aborts the scan.
pub(in crate::world) trait Source {
    fn decide<'a>(&mut self, row: Candidate<'a>) -> Result<Option<Expiry<'a>>, WorldError>;
    fn finish(self) -> Result<(), WorldError>;
}

impl World {
    /// The caller must discard the entire candidate on any error, including
    /// an append failure. Do not run alongside another lifecycle source.
    pub(in crate::world) fn stage_contract_expiries(
        &mut self,
        mut source: impl Source,
    ) -> Result<Vec<WorldEvent>, WorldError> {
        let now = self.state.time;
        let due = self.select_contract_expiries(|row| source.decide(Candidate::new(row, now)))?;
        source.finish()?;
        let mut emitted = Vec::new();
        for event in due {
            self.append_gameplay_domain_event(event, &mut emitted)?;
        }
        Ok(emitted)
    }
}
