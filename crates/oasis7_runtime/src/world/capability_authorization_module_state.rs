//! Paid borrowed reads and one call-local module-state candidate on the
//! existing trusted-command stage. This never creates a second latest map.
use super::{CommandControl, TrustedCommandStage, WorldError};
use oasis7_proto::memory_budget::MemoryReservation;
use std::mem::size_of;

fn add(a: usize, b: usize) -> Result<usize, WorldError> {
    a.checked_add(b).ok_or(WorldError::JournalMismatch)
}

fn as_work(value: usize) -> Result<u64, WorldError> {
    u64::try_from(value).map_err(|_| WorldError::JournalMismatch)
}

/// One paid Factory main-state output, isolated until the caller has accepted
/// the complete business call plan. Values precede their fees on drop.
pub(in crate::world) struct FactoryStateCandidate {
    module_id: String,
    state: Vec<u8>,
    module_id_fee: MemoryReservation,
    state_fee: MemoryReservation,
}

impl TrustedCommandStage<'_> {
    /// Borrow the same latest state read by subsequent command invocations.
    /// The immutable base is consulted only when this stage has no replacement.
    pub(in crate::world) fn borrowed_module_state(
        &self,
        module_id: &str,
    ) -> Result<Option<&[u8]>, WorldError> {
        let CommandControl::Indexed(io) = self.control else {
            return Err(WorldError::JournalMismatch);
        };
        let count = self
            .module_states
            .len()
            .max(self.base.state.module_states.len())
            .max(1);
        let depth = (usize::BITS - count.leading_zeros()) as usize;
        let probes = depth
            .checked_add(2)
            .and_then(|n| n.checked_mul(24))
            .ok_or(WorldError::JournalMismatch)?;
        let bytes = probes
            .checked_mul(module_id.len())
            .and_then(|n| n.checked_mul(2))
            .ok_or(WorldError::JournalMismatch)?;
        io.charge_work_at_depth(as_work(probes)?, as_work(bytes)?, 1)?;
        Ok(self
            .module_states
            .get(module_id)
            .or_else(|| self.base.state.module_states.get(module_id))
            .map(Vec::as_slice))
    }

    /// Prepare the single state value returned by a Factory call. This method
    /// must run outside `IndexedCommandControl::with_io`; the backend borrows
    /// its one ControlPageContext internally for each charge/reservation.
    pub(in crate::world) fn prepare_factory_module_state_candidate(
        &self,
        module_id: &str,
        new_state: &[u8],
    ) -> Result<FactoryStateCandidate, WorldError> {
        let CommandControl::Indexed(io) = self.control else {
            return Err(WorldError::JournalMismatch);
        };
        let input_bytes = add(module_id.len(), new_state.len())?;
        io.charge_work_at_depth(2, as_work(input_bytes)?, 2)?;
        let module_id_fee = io.reserve_owned(module_id.len())?;
        let state_fee = io.reserve_owned(new_state.len())?;

        let mut owned_module_id = String::with_capacity(module_id.len());
        if owned_module_id.capacity() != module_id.len() {
            return Err(WorldError::JournalMismatch);
        }
        owned_module_id.push_str(module_id);
        let mut owned_state = Vec::with_capacity(new_state.len());
        if owned_state.capacity() != new_state.len() {
            return Err(WorldError::JournalMismatch);
        }
        owned_state.extend_from_slice(new_state);

        Ok(FactoryStateCandidate {
            module_id: owned_module_id,
            state: owned_state,
            module_id_fee,
            state_fee,
        })
    }

    /// Accept the state half only after the enclosing Factory plan succeeds.
    /// Historical event insertion remains on the original Stage append path;
    /// its map copy and event/counter order are therefore preserved.
    pub(in crate::world) fn accept_factory_module_state_candidate(
        &mut self,
        mut candidate: FactoryStateCandidate,
        trace_id: &str,
    ) -> Result<u64, WorldError> {
        // First prove the candidate's two charges share a pool, then prove
        // that pool is the Stage pool. No payload field moves before both.
        candidate
            .module_id_fee
            .merge(&mut candidate.state_fee)
            .map_err(|_| WorldError::JournalMismatch)?;
        self.indexed_allocations
            .as_mut()
            .ok_or(WorldError::JournalMismatch)?
            .merge(&mut candidate.module_id_fee)
            .map_err(|_| WorldError::JournalMismatch)?;

        let (trace, trace_fee, event_fee) = {
            let CommandControl::Indexed(io) = self.control else {
                return Err(WorldError::JournalMismatch);
            };
            io.charge_work_at_depth(1, as_work(trace_id.len())?, 2)?;
            let trace_fee = io.reserve_owned(trace_id.len())?;
            let trace = trace_id.to_owned();

            let event_bytes = size_of::<oasis7_wasm_abi::ModuleStateUpdate>();
            io.charge_work_at_depth(4, as_work(event_bytes)?, 3)?;
            let event_fee = io.reserve_owned(event_bytes)?;
            (trace, trace_fee, event_fee)
        };
        self.merge_indexed_fee(trace_fee)?;
        self.merge_indexed_fee(event_fee)?;

        // Move the already-admitted key/value backing into the event body.
        // `append_event` separately admits the Stage's latest-map copy.
        let FactoryStateCandidate {
            module_id, state, ..
        } = candidate;
        let body = super::WorldEventBody::ModuleStateUpdated(oasis7_wasm_abi::ModuleStateUpdate {
            module_id,
            trace_id: trace,
            state,
        });
        self.append_event(body)
    }
}
