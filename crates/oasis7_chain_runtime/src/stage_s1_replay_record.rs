//! Complete paid original DATA for the actual Runtime replay producer. Constructing
//! this record never installs a World or authenticates a caller-supplied floor.
use crate::stage_s1_cold_proof::{ColdOperation, ReplayProjection, build_replay};
use crate::stage_s1_host_ledger::OwnedReceipt;
use oasis7_formal_protocol::incremental_execution::{ExecutionError, RootSetV1};
use oasis7_proto::memory_budget::{MemoryClass, PaidValue, ReservedValue};
use oasis7_runtime::stage_s1::{
    command_wal::{MAX_PAYLOAD, WalFrame},
    owned_event_rows::StageS1OwnedEventRows,
    prepared_batch::{
        StageS1OperationCommitView, StageS1OperationReceipt, StageS1Original,
        StageS1OriginalCommitView, StageS1OriginalReplayView,
    },
};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
#[derive(Debug)]
pub(crate) enum ReplayRecordError {
    Page(ControlPageError),
    Root(ExecutionError),
    Ledger(std::io::Error),
    Invalid(&'static str),
}
impl From<ControlPageError> for ReplayRecordError {
    fn from(e: ControlPageError) -> Self {
        Self::Page(e)
    }
}
impl From<ExecutionError> for ReplayRecordError {
    fn from(e: ExecutionError) -> Self {
        Self::Root(e)
    }
}
impl std::fmt::Display for ReplayRecordError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Page(error) => write!(f, "{error}"),
            Self::Root(error) => write!(f, "{error}"),
            Self::Ledger(error) => write!(f, "{error}"),
            Self::Invalid(message) => f.write_str(message),
        }
    }
}
impl std::error::Error for ReplayRecordError {}
pub(crate) struct OriginalReplayRecord {
    pub(crate) projection: PaidValue<ReplayProjection>,
    pub(crate) parent: ReservedValue<RootSetV1>,
    pub(crate) next: ReservedValue<RootSetV1>,
    pub(crate) events: StageS1OwnedEventRows,
}
fn decode_roots<C: FnMut() -> bool>(
    bytes: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<RootSetV1>, ReplayRecordError> {
    let memory = ctx.memory_budget().clone();
    let mut cause = None;
    let result = RootSetV1::from_canonical_bytes_bounded_with_work(
        bytes,
        &memory,
        MemoryClass::Ordinary,
        &mut |visits, bytes| {
            ctx.charge_work(visits, bytes).map_err(|e| {
                cause = Some(e);
                ExecutionError::Aborted
            })
        },
    );
    if let Some(error) = cause {
        return Err(error.into());
    }
    result.map_err(ReplayRecordError::Root)
}
impl OriginalReplayRecord {
    pub(crate) fn decode<C: FnMut() -> bool>(
        frame: &WalFrame,
        max_event_graph: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, ReplayRecordError> {
        ctx.contribute(|ctx| {
            if frame.payload.len() > MAX_PAYLOAD {
                return Err(ReplayRecordError::Invalid("original frame bound"));
            }
            // Two disjoint copies of raw inner/value bytes; per-op fixed metadata
            // <=128; one span pair per possible inner value. Each concrete child
            // is paid by DecodeFrame before construction, including hidden fields.
            let maximum = 2 * MAX_PAYLOAD
                + 128 * std::mem::size_of::<ColdOperation>()
                + MAX_PAYLOAD * std::mem::size_of::<(usize, usize)>()
                + std::mem::size_of::<ReplayProjection>();
            let projection = ctx.decode_host_original(&frame.payload, maximum, build_replay)?;
            let data = projection.value();
            if data.sealed.tick != frame.tick || data.sealed.epoch != frame.epoch {
                return Err(ReplayRecordError::Invalid("original frame identity"));
            }
            let parent = decode_roots(&data.parent_roots, ctx)?;
            let next = decode_roots(&data.next_roots, ctx)?;
            let mut events = StageS1OwnedEventRows::new(data.event_spans.len(), ctx)?;
            for range in &data.event_spans {
                let bytes = data
                    .event_bytes(*range)
                    .ok_or(ReplayRecordError::Invalid("original event span"))?;
                // Event is at inner tuple -> events sequence -> WorldEvent depth2.
                let event = ctx.decode_world_event_original_at_depth(bytes, max_event_graph, 2)?;
                events.push(event, ctx)?;
            }
            Ok(Self {
                projection,
                parent,
                next,
                events,
            })
        })
    }
    /// Actual replay input: metadata remains borrowed only during preparation,
    /// while the same paid event graph moves by value into the Runtime producer.
    pub(crate) fn consume<C: FnMut() -> bool, T>(
        self,
        ctx: &mut ControlPageContext<'_, C>,
        f: impl FnOnce(
            StageS1OriginalReplayView<'_>,
            StageS1OwnedEventRows,
            &mut ControlPageContext<'_, C>,
        ) -> Result<T, ReplayRecordError>,
    ) -> Result<T, ReplayRecordError> {
        ctx.contribute(|ctx| {
            let Self {
                projection,
                parent,
                next,
                events,
            } = self;
            let data = projection.value();
            let operations = descriptors(data, ctx)?;
            f(
                StageS1OriginalReplayView {
                    commit_tick: data.sealed.tick,
                    deterministic_time_ms: data.time,
                    leader_epoch: data.sealed.epoch,
                    parent_roots: &parent,
                    next_roots: &next,
                    legacy_state_root: &data.state,
                    legacy_authorization_root: &data.authorization,
                    legacy_receipts_root: &data.receipts,
                    operations: &operations,
                    tail_range: data.tail.0..data.tail.1,
                    consumed: &data.consumed,
                },
                events,
                ctx,
            )
        })
    }
    /// Temporary exact descriptors borrow the paid record; no self-referential
    /// owner is created. Runtime validates before taking the owned event carrier.
    pub(crate) fn with_view<C: FnMut() -> bool, T>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
        f: impl FnOnce(
            StageS1OriginalCommitView<'_>,
            &mut ControlPageContext<'_, C>,
        ) -> Result<T, ReplayRecordError>,
    ) -> Result<T, ReplayRecordError> {
        ctx.contribute(|ctx| {
            let data = self.projection.value();
            let operations = descriptors(data, ctx)?;
            let result = f(
                StageS1OriginalCommitView {
                    commit_tick: data.sealed.tick,
                    deterministic_time_ms: data.time,
                    leader_epoch: data.sealed.epoch,
                    parent_roots: &self.parent,
                    next_roots: &self.next,
                    legacy_state_root: &data.state,
                    legacy_authorization_root: &data.authorization,
                    legacy_receipts_root: &data.receipts,
                    events: self.events.as_slice(),
                    operations: &operations,
                    tail_range: data.tail.0..data.tail.1,
                    consumed: &data.consumed,
                },
                ctx,
            );
            drop(operations);
            result
        })
    }
}

fn descriptors<'a, C: FnMut() -> bool>(
    data: &'a ReplayProjection,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<Vec<StageS1OperationCommitView<'a>>>, ReplayRecordError> {
    let count = data.sealed.operations.len();
    let fee = ctx
        .memory_budget()
        .reserve(
            count * std::mem::size_of::<StageS1OperationCommitView<'_>>(),
            MemoryClass::Ordinary,
        )
        .map_err(ControlPageError::from)?;
    let mut operations = Vec::with_capacity(count);
    if operations.capacity() != count {
        return Err(ReplayRecordError::Invalid("replay descriptor capacity"));
    }
    for op in &data.sealed.operations {
        ctx.charge_work(
            1,
            2 * std::mem::size_of::<StageS1OperationCommitView<'_>>() as u64,
        )?;
        let receipt = match &op.receipt {
            OwnedReceipt::Intent(r) => StageS1OperationReceipt::Intent(r),
            OwnedReceipt::Register(r) => StageS1OperationReceipt::Register(r),
            OwnedReceipt::Revoke(r) => StageS1OperationReceipt::Revoke(r),
        };
        operations.push(StageS1OperationCommitView {
            original: StageS1Original {
                kind: op.kind,
                bytes: &op.original,
            },
            original_digest: op.digest,
            ordinal: op.ordinal,
            actor_pubkey: op.actor,
            session_epoch: op.epoch,
            sequence_or_nonce: op.sequence,
            event_range: op.event_start..op.event_end,
            actual_spend: op.spend,
            receipt,
        });
    }
    Ok(fee.retain(operations))
}
