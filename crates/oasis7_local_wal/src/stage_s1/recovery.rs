//! Production replay applies original events; no module executor is exposed.
use super::{command_wal::recover_segment, commit_record::CommitRecord};
use std::{io, path::Path};
pub trait OriginalEventReplay {
    /// Apply canonical events/migrations without publishing historical external effects.
    fn apply_original(
        &mut self,
        tick: u64,
        epoch: u64,
        record: &CommitRecord,
    ) -> io::Result<([u8; 32], [u8; 32])>;
}
pub fn replay_segment(
    path: &Path,
    newest: bool,
    durable_floor: u64,
    previous_tick: u64,
    target: &mut impl OriginalEventReplay,
) -> io::Result<u64> {
    recover_segment(path, newest, durable_floor, previous_tick, |frame| {
        let record = CommitRecord::decode(&frame.payload)?;
        let (state, receipts) = target.apply_original(frame.tick, frame.epoch, &record)?;
        record.verify_roots(state, receipts)
    })
}
