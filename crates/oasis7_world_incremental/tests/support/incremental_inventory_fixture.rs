#![cfg(all(unix, not(target_arch = "wasm32")))]
#![allow(dead_code, unused_imports)]

#[path = "../../src/incremental_inventory_fixture.rs"]
mod shared;

use oasis7_distfs_incremental::incremental_page_store::{IncrementalPageStore, PageIoBudget};
use oasis7_formal_protocol::incremental_state::STATE_ROOT_BYTES;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use oasis7_world_incremental::incremental_inventory_genesis::InventoryGenesisSummaryV1;
use oasis7_world_state::WorldState;

pub(crate) use shared::{
    Directory, Writes, build_from_sessions, key, ledger_token, logical, pair_token, source,
    text_token,
};

pub(crate) fn physical() -> PageIoBudget {
    PageIoBudget {
        reads_remaining: 100_000,
        read_bytes_remaining: 256 << 20,
        writes_remaining: 100_000,
        write_bytes_remaining: 256 << 20,
    }
}

pub(crate) fn build(
    source: &WorldState,
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
) -> (InventoryGenesisSummaryV1, [u8; STATE_ROOT_BYTES]) {
    let mut values = store.value_session(physical());
    let state_source = store
        .state_session(physical(), MemoryClass::Ordinary)
        .unwrap();
    build_from_sessions(source, &mut values, &state_source, memory)
}

pub(crate) fn physical_1m() -> PageIoBudget {
    PageIoBudget {
        reads_remaining: 1_000_000,
        ..physical()
    }
}

pub(crate) fn open_class_store(
    path: &std::path::Path,
    compression: oasis7_distfs_incremental::incremental_page_store::PageCompression,
    class: MemoryClass,
) -> (
    MemoryBudget,
    IncrementalPageStore,
    Option<oasis7_proto::memory_budget::MemoryReservation>,
) {
    let memory = MemoryBudget::new(
        4 << 20,
        if class == MemoryClass::Recovery {
            3 << 20
        } else {
            1 << 20
        },
    )
    .unwrap();
    let store = IncrementalPageStore::open(path, memory.clone(), compression, class).unwrap();
    let filler = (class == MemoryClass::Recovery).then(|| {
        let f = memory
            .reserve((1 << 20) - memory.used(), MemoryClass::Ordinary)
            .unwrap();
        assert!(memory.reserve(1, MemoryClass::Ordinary).is_err());
        f
    });
    (memory, store, filler)
}

pub(crate) struct TestFieldReader<'a> {
    pub(crate) store: &'a IncrementalPageStore,
    pub(crate) memory: &'a MemoryBudget,
    pub(crate) class: MemoryClass,
    pub(crate) state_io: PageIoBudget,
}

impl TestFieldReader<'_> {
    pub(crate) fn with_context<T, C: FnMut() -> bool>(
        &self,
        root: &oasis7_formal_protocol::incremental_state::StateRootV1,
        key_work_bytes: u64,
        record_bytes: u64,
        mut cancelled: C,
        f: impl for<'ctx> FnOnce(
            &mut oasis7_world_incremental::incremental_field_read::WorldFieldReadContextV1<
                'ctx,
                oasis7_distfs_incremental::incremental_page_store::StatePageSession<'ctx>,
                oasis7_distfs_incremental::incremental_page_store::ValuePageSession<'ctx>,
                &'ctx mut (
                              dyn FnMut() -> Option<
                    oasis7_formal_protocol::incremental_value::ValueTreeError,
                > + 'ctx
                          ),
                &'ctx mut C,
            >,
        )
            -> Result<T, oasis7_formal_protocol::incremental_value::ValueTreeError>,
    ) -> Result<T, oasis7_formal_protocol::incremental_value::ValueTreeError> {
        use oasis7_distfs_incremental::incremental_page_store::PageStoreError;
        use oasis7_formal_protocol::incremental_value::{ValueReadContext, ValueTreeError};
        use oasis7_world_incremental::{
            incremental_field_member::SemanticKeyBudget,
            incremental_field_read::WorldFieldReadContextV1,
        };
        let map_err = |e: PageStoreError| match e {
            PageStoreError::ResourceLimited(r) => ValueTreeError::ResourceLimited(r),
            PageStoreError::Cancelled => ValueTreeError::Cancelled,
            _ => ValueTreeError::Invalid("state page failure"),
        };
        let state = self
            .store
            .state_session(self.state_io.clone(), self.class)
            .map_err(map_err)?;
        let values = self.store.value_session(physical());
        let mut io = logical();
        let mut key_work = SemanticKeyBudget {
            bytes_remaining: key_work_bytes,
        };
        let mut take_err = || state.take_read_error().map(map_err);
        let mut ctx = WorldFieldReadContextV1 {
            root,
            state: &state,
            values: ValueReadContext {
                source: &values,
                memory: self.memory,
                class: self.class,
                io: &mut io,
            },
            key_work: &mut key_work,
            semantic_bytes: 1024,
            record_bytes,
            take_state_error: &mut take_err as &mut dyn FnMut() -> Option<ValueTreeError>,
            cancelled: &mut cancelled,
        };
        f(&mut ctx)
    }
}
