//! Fixed-schema pending control pages and bounded reader hub (`P3-D` core in `oasis7_world_state_control`).
use crate::{effect::EffectIntent, events::ActionEnvelope};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionError, ExecutionTransaction},
    incremental_state::{MerkleNodeReader, StateNamespaceV1},
    incremental_value::{
        ValueIoBudget, ValueNodeReader, ValueNodeWriter, ValueRootV1, ValueStreamWriter,
        ValueTreeError,
    },
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue};
use oasis7_wasm_abi::{
    CanonicalCborStreamContextV1, CanonicalCborStreamError, CanonicalCborWorkV1,
    compare_canonical_cbor_v1,
};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::VecDeque,
    io::{self, Write},
    ops::{Deref, DerefMut},
};

use oasis7_world_state_control::control_page_cbor::{
    Allocator, ControlPageContext as InnerControlPageContext, Hashing, Head, META_MAX, Metadata,
    PHASE_BYTES, Result, Row, argument, canonical, compare, parse_argument,
};
pub use oasis7_world_state_control::control_page_cbor::{
    CONTROL_PAGE_RECORDS, ControlBudgetFloor, ControlFamilyV1, ControlPageError,
    RestrictedControlWork,
};

#[repr(transparent)]
pub struct ControlPageContext<'a, C>(#[doc(hidden)] pub InnerControlPageContext<'a, C>);

impl<'a, C> Deref for ControlPageContext<'a, C> {
    type Target = InnerControlPageContext<'a, C>;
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
        InnerControlPageContext::new(memory, io, work, operations, cancelled).map(Self)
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

    pub(crate) fn debit_work(
        work: &mut CanonicalCborWorkV1,
        visits: u64,
        bytes: u64,
        depth: usize,
    ) -> Result<()> {
        InnerControlPageContext::<C>::debit_work(work, visits, bytes, depth)
    }

    /// One continuous operation boundary. Errors and panic latch this context;
    /// this does not mint an execution parent, reset work, or seal a transaction.
    pub fn contribute<T, E: From<ControlPageError>>(
        &mut self,
        f: impl FnOnce(&mut Self) -> std::result::Result<T, E>,
    ) -> std::result::Result<T, E> {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.0.check().map_err(E::from)?;
            let value = f(self)?;
            self.0.check().map_err(E::from)?;
            Ok(value)
        }));
        match result {
            Ok(result) => {
                if result.is_err() {
                    self.0.poisoned = true;
                }
                result
            }
            Err(panic) => {
                self.0.poisoned = true;
                std::panic::resume_unwind(panic)
            }
        }
    }

    pub(crate) fn run<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.contribute(f)
    }

    pub(crate) fn state_data_phase<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let existing = self.0.state_data.is_some();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.run(f)));
        if !existing {
            self.0.state_data = None;
        }
        match result {
            Ok(result) => result,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }
}

#[path = "control_page_write.rs"]
mod writer;
pub use writer::{capture_pending_actions, capture_pending_effects};
#[path = "control_page_read.rs"]
mod reader;
pub use reader::{ControlPageData, ControlRecordDataCompletion};

#[cfg(test)]
#[path = "control_page_tests.rs"]
mod tests;

#[path = "control_queue.rs"]
mod queue;
pub use queue::*;

// Bounded original DATA reader, no execution authority.
#[path = "action_reader/mod.rs"]
mod action_reader;
pub use action_reader::BootstrapFieldV1;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "action_reader/cross_crate_pilot.rs"]
mod cross_crate_pilot;
#[path = "world_event_reader.rs"]
mod world_event_reader;
pub use world_event_reader::OwnedWorldEvent;
// dark: #8601
#[path = "stage_s1_original_record.rs"]
mod stage_s1_original_record;
pub use stage_s1_original_record::{
    StageS1OriginalExpectation, StageS1OriginalImage, StageS1OriginalKind, StageS1OriginalLimits,
    StageS1OriginalMetadata, StageS1OriginalOperation, StageS1OriginalReadError,
    StageS1OriginalReceipt, StageS1OriginalRecord, StageS1OriginalWrite,
};
#[path = "grant_json_reader.rs"]
mod grant_json_reader;

#[path = "module_output_wire.rs"]
mod module_output_wire;
pub use module_output_wire::PaidModuleOutput;
pub(crate) use module_output_wire::{RuleJsonValueFailure, read_rule_json_value};

#[path = "typed_owned_graph/mod.rs"]
mod typed_owned_graph;
pub use typed_owned_graph::*;
