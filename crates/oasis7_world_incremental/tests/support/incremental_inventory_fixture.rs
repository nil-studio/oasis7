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
