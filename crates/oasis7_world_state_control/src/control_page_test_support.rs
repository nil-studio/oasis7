use crate::control_page_cbor::{ControlBudgetFloor, ControlPageContext};
use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::CanonicalCborWorkV1;

pub(crate) const fn zero_io() -> ValueIoBudget {
    io_budget(0, 0, 0)
}

pub(crate) const fn io_budget(nodes: u64, read_bytes: u64, write_bytes: u64) -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: nodes,
        read_bytes_remaining: read_bytes,
        write_bytes_remaining: write_bytes,
    }
}

pub(crate) const fn large_io() -> ValueIoBudget {
    io_budget(1_000_000, 128 << 20, 128 << 20)
}

pub(crate) const fn work_budget(
    visits: u64,
    bytes: u64,
    max_depth: usize,
    max_map_keys: usize,
    max_key_bytes: usize,
) -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: visits,
        bytes_remaining: bytes,
        max_depth,
        max_map_keys,
        max_key_bytes,
    }
}

pub(crate) const fn large_work() -> CanonicalCborWorkV1 {
    work_budget(10_000_000, 128 << 20, 64, 256, 4096)
}

pub(crate) fn protected_pool() -> MemoryBudget {
    MemoryBudget::new(65536, 4096).unwrap()
}

pub(crate) fn control_floor<C>(
    ctx: &ControlPageContext<'_, C>,
    ordinary_bytes: usize,
) -> ControlBudgetFloor {
    let work = ctx.work.as_ref().unwrap();
    ControlBudgetFloor {
        visits: work.visits_remaining,
        work_bytes: work.bytes_remaining,
        ordinary_bytes,
        nodes: ctx.io.nodes_remaining,
        read_bytes: ctx.io.read_bytes_remaining,
        write_bytes: ctx.io.write_bytes_remaining,
        operations: ctx.operations,
    }
}
