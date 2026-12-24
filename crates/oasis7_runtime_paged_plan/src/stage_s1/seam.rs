//! Deterministic ordering seam. Intent verification belongs to the gateway.
use oasis7_world_state::{events::DomainEvent, snapshot_view::SnapshotView};

pub struct OrderedBatch<I> {
    pub tick: u64,
    pub deterministic_time_ms: u64,
    pub leader_epoch: u64,
    pub intents: Vec<I>,
}
pub struct BatchCommitOutput {
    pub tick: u64,
    pub state_root: [u8; 32],
    pub receipts_root: [u8; 32],
    pub events: Vec<DomainEvent>,
}
/// An implementation must not acknowledge before its durable group commit.
pub trait SequencerBackend<I>: Send {
    type Error;
    fn poll_next_batch(
        &mut self,
        max_intents: usize,
    ) -> Result<Option<OrderedBatch<I>>, Self::Error>;
    fn commit_batch(
        &mut self,
        batch: &OrderedBatch<I>,
        out: &BatchCommitOutput,
    ) -> Result<(), Self::Error>;
}
pub trait RuntimeEngine<I> {
    type Source;
    type Error;
    fn apply_ordered_batch(
        &mut self,
        batch: &OrderedBatch<I>,
    ) -> Result<BatchCommitOutput, Self::Error>;
    fn snapshot_view(&self) -> SnapshotView<Self::Source>;
}
