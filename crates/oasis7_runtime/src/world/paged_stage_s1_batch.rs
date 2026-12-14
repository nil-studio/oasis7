//! Opt-in Host boundary for signed factory batches on a retained page owner.
//! The caller owns one writer and its matching paid stream table exclusively.
use super::PagedActionError;
use crate::stage_s1::{
    anchored_writer::{
        AnchorRecoveryWork, AnchoredWriter, PreparedAppendError, QualifiedIntentAppend, WalFence,
        WalScope,
    },
    dedup_table::{DedupCheckpointBinding, DedupTable, SequenceDecision},
};
use oasis7_cas::verified_retention::VerifiedAssetScope;
use oasis7_formal_protocol::incremental_execution::TransactionLimits;
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_world_state::{
    control_page_cbor::StageS1OriginalLimits, session_delegation::SessionAuthorityOriginal,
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

pub struct FactoryInput<'a, 'wire> {
    pub authority: &'a [SessionAuthorityOriginal<'a>],
    pub wires: &'a [&'wire [u8]],
    pub assets: &'wire VerifiedAssetScope,
}

pub struct FactoryGenesis<'a> {
    pub directory: &'a std::path::Path,
    pub scope: WalScope,
    pub fence: WalFence<'a>,
    pub work: &'a mut AnchorRecoveryWork,
}

pub struct RecoveredFactory<R> {
    pub runtime: super::PagedActionWorld<R>,
    pub writer: AnchoredWriter,
    pub table: DedupTable,
    pub binding: DedupCheckpointBinding,
}

/// Each frame publishes immutable pages before a later frame can read them.
pub trait FactoryStorage {
    /// Bootstrap and execution read their own value writes before sealing.
    type Visible<'a>: oasis7_formal_protocol::incremental_value::ValueNodeWriter
    where
        Self: 'a;
    fn visible<'a>(&'a mut self, cancel: &'a AtomicBool) -> Self::Visible<'a>;
    /// Only the sealed Merkle node batch may defer publication to finish.

    type Sink<'a>: oasis7_formal_protocol::incremental_value::ValueNodeWriter
    where
        Self: 'a;
    fn begin<'a>(
        &'a mut self,
        cancel: &'a AtomicBool,
        poll: &'a mut dyn FnMut() -> bool,
    ) -> std::io::Result<Self::Sink<'a>>;
    fn finish(sink: Self::Sink<'_>) -> std::io::Result<()>;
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
