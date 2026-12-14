//! Opt-in Host boundary for signed factory batches on a retained page owner.
//! The caller owns one writer and its matching paid stream table exclusively.
use super::PagedActionError;
use crate::stage_s1::{
    anchored_writer::{AnchorRecoveryWork, PreparedAppendError, QualifiedIntentAppend, WalFence},
    dedup_table::{DedupCheckpointBinding, DedupTable, SequenceDecision},
};
use oasis7_cas::verified_retention::VerifiedAssetScope;
use oasis7_formal_protocol::incremental_execution::TransactionLimits;
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_world_state::{
    control_page_cbor::{StageS1OriginalExpectation, StageS1OriginalLimits, StageS1OriginalRecord},
    session_delegation::SessionAuthorityOriginal,
};
use std::sync::atomic::AtomicBool;

pub struct FactoryProfile<'a> {
    pub transaction: TransactionLimits,
    pub original: StageS1OriginalLimits,
    pub maximum_owned: usize,
    pub executable: WorkerExecutableV1<'a>,
    pub worker: WorkerLimitsV1,
    pub cancelled: &'a AtomicBool,
}

pub struct FactoryParent<'a, 'lock> {
    pub append: QualifiedIntentAppend<'lock>,
    pub fence: WalFence<'a>,
    pub binding: &'a mut DedupCheckpointBinding,
    pub table: &'a mut DedupTable,
}

pub enum FactoryInput<'a, 'wire> {
    Live {
        authority: &'a [SessionAuthorityOriginal<'a>],
        wires: &'a [&'wire [u8]],
        assets: &'wire VerifiedAssetScope,
    },
    Replay {
        identity: StageS1OriginalExpectation,
        original: &'wire StageS1OriginalRecord,
        work: &'a mut AnchorRecoveryWork,
    },
}

#[derive(Debug)]
pub enum FactoryError {
    Runtime(PagedActionError),
    Sequence(usize, SequenceDecision),
    History(std::io::Error),
    Append(PreparedAppendError),
}
impl From<PagedActionError> for FactoryError {
    fn from(value: PagedActionError) -> Self {
        Self::Runtime(value)
    }
}
