//! Paid control-page context adapter for bottom-closed world-rule and organization reducers.

use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::CanonicalCborWorkV1;
use oasis7_world_state_owned_graph::control_page_cbor::ControlPageContext as OwnedGraphControlPageContext;
pub use oasis7_world_state_owned_graph::control_page_cbor::OwnedGraphControlContext;
use std::ops::{Deref, DerefMut};

pub use oasis7_world_state_effects::control_page_cbor::{
    ActionOwnerMetadata, BootstrapFieldV1, CONTROL_PAGE_RECORDS, CommandAuthorizationOverlay,
    ControlBudgetFloor, ControlFamilyV1, ControlPageData, ControlPageError, ControlQueueCursor,
    ControlQueueEdit, ControlQueueInfo, ControlQueueInput, ControlQueueLocator, ControlQueuePage,
    ControlRecordDataCompletion, EffectAppendResult, EffectBootstrapView, EffectDispatchResult,
    EffectOwnerMetadata, GenericPagedActionSnapshot, IndexedActionEdit, IndexedActionSnapshot,
    IndexedEffectSnapshot, MixedCommandAuthorizationOverlay, OwnedWorldEvent, PagedSnapshotTarget,
    PaidModuleOutput, ReceiptClosure, RestrictedControlWork, StageS1AuthorizationOverlay,
    StageS1OriginalExpectation, StageS1OriginalImage, StageS1OriginalKind, StageS1OriginalLimits,
    StageS1OriginalMetadata, StageS1OriginalOperation, StageS1OriginalReadError,
    StageS1OriginalReceipt, StageS1OriginalRecord, StageS1OriginalWrite,
};

type Result<T> = std::result::Result<T, ControlPageError>;

#[repr(transparent)]
pub struct ControlPageContext<'a, C>(#[doc(hidden)] pub OwnedGraphControlPageContext<'a, C>);

impl<'a, C: FnMut() -> bool> OwnedGraphControlContext<'a> for ControlPageContext<'a, C> {
    type Cancelled = C;
    fn owned_graph_ctx(&mut self) -> &mut OwnedGraphControlPageContext<'a, Self::Cancelled> {
        &mut self.0
    }
}

impl<'a, C> Deref for ControlPageContext<'a, C> {
    type Target = OwnedGraphControlPageContext<'a, C>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<'a, C> DerefMut for ControlPageContext<'a, C> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<'a, C: FnMut() -> bool> ControlPageContext<'a, C> {
    pub fn new(
        memory: &'a MemoryBudget,
        io: &'a mut ValueIoBudget,
        work: CanonicalCborWorkV1,
        operations: u64,
        cancelled: C,
    ) -> Result<Self> {
        OwnedGraphControlPageContext::new(memory, io, work, operations, cancelled).map(Self)
    }

    pub fn memory_budget(&self) -> &MemoryBudget {
        self.0.memory_budget()
    }

    pub fn is_poisoned(&self) -> bool {
        self.0.is_poisoned()
    }

    pub fn charge_work(&mut self, visits: u64, bytes: u64) -> Result<()> {
        self.0.charge_work(visits, bytes)
    }

    pub fn charge_work_at_depth(&mut self, visits: u64, bytes: u64, depth: usize) -> Result<()> {
        self.0.charge_work_at_depth(visits, bytes, depth)
    }

    /// One continuous operation boundary. Errors and panic latch this context;
    /// this does not mint an execution parent, reset work, or seal a transaction.
    pub fn contribute<T, E: From<ControlPageError>>(
        &mut self,
        f: impl FnOnce(&mut Self) -> std::result::Result<T, E>,
    ) -> std::result::Result<T, E> {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.0.0.0.check().map_err(E::from)?;
            let value = f(self)?;
            self.0.0.0.check().map_err(E::from)?;
            Ok(value)
        }));
        match result {
            Ok(result) => {
                if result.is_err() {
                    self.0.0.0.poisoned = true;
                }
                result
            }
            Err(panic) => {
                self.0.0.0.poisoned = true;
                std::panic::resume_unwind(panic)
            }
        }
    }

    pub(crate) fn run<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.contribute(f)
    }
}
