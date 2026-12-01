//! Paid production BusinessIndexPath RPC source; no accepted Index authority.
//! The original core path_nodes/get/verify predicates are unchanged. Each
//! immutable node is retrieved from the actual Store under the server caller's
//! existing Ordinary pool, continuing Work, and cancellation.
use super::*;
use oasis7_formal_protocol::controlled_authority::formal::business_index::{
    BUSINESS_INDEX_DEPTH, BUSINESS_INDEX_MAX_LEAF_BYTES, BusinessIndexNodeReader,
    BusinessIndexPathV1, BusinessIndexRootV1,
};
use std::{cell::RefCell, mem::size_of};

pub(super) struct PaidBusinessPathRetention {
    // Original bytes and all copy/header charges outlive signing and the
    // response. No source can be turned into a commit or execution permit.
    _originals: Vec<super::FormalArchiveReadOwnerV1>,
    _copy_fees: Vec<MemoryReservation>,
    _headers: MemoryReservation,
}

struct PaidPathReader<'store, 'budget, 'loan> {
    store: &'store Store,
    budget: RefCell<&'budget mut RpcReadBudget<'loan>>,
    originals: RefCell<Vec<super::FormalArchiveReadOwnerV1>>,
    copy_fees: RefCell<Vec<MemoryReservation>>,
    first_error: RefCell<Option<FormalError>>,
}

impl PaidPathReader<'_, '_, '_> {
    fn read_paid(&self, digest: &str) -> Result<Option<Vec<u8>>, FormalError> {
        let mut budget = self.budget.borrow_mut();
        let Some(original) =
            budget.archive_original(self.store, digest, BUSINESS_INDEX_MAX_LEAF_BYTES + 128)?
        else {
            return Ok(None);
        };
        // The canonical walker decodes the returned node and copies it into a
        // path before verifying the path a second time. Account for the
        // simultaneous read, decode, path and verification phases, not merely
        // the first Vec returned by this adapter.
        let size = original.as_slice().len();
        let held = size
            .checked_mul(6)
            .and_then(|v| v.checked_add(digest.len().checked_mul(4)?))
            .and_then(|v| v.checked_add(4096))
            .ok_or_else(|| invalid("formal RPC business path copy layout"))?;
        // The canonical path_nodes walk calls get, then path.verify calls
        // get again on the retained path. Each read_node_with traversal
        // hashes, decodes and reencodes the original (4 * bytes + digest).
        // Charge both traversals *before* returning the source node, plus
        // Recording/Ordered copies and our own wire Vec. The second legacy
        // traversal itself cannot debit this caller's continuing Work.
        let work_bytes = size
            .checked_mul(16)
            .and_then(|v| v.checked_add(digest.len().checked_mul(6)?))
            .and_then(|v| v.checked_add(1024))
            .ok_or_else(|| invalid("formal RPC business path copy work layout"))?;
        let (fee, copy) = {
            let mut context = budget.context();
            context.charge(
                12,
                u64::try_from(work_bytes)
                    .map_err(|_| invalid("formal RPC business path copy work"))?,
            )?;
            let fee = context
                .memory()
                .reserve(held, MemoryClass::Ordinary)
                .map_err(|_| invalid("formal RPC business path copy admission"))?;
            let mut copy = Vec::with_capacity(size);
            if copy.capacity() > size {
                return Err(invalid("formal RPC business path copy capacity"));
            }
            copy.extend_from_slice(original.as_slice());
            context.consume_steps(0)?;
            (fee, copy)
        };
        drop(budget);
        self.originals.borrow_mut().push(original);
        self.copy_fees.borrow_mut().push(fee);
        Ok(Some(copy))
    }
}

impl BusinessIndexNodeReader for PaidPathReader<'_, '_, '_> {
    fn read_node(&self, digest: &str) -> Result<Option<Vec<u8>>, String> {
        self.read_paid(digest).map_err(|error| {
            let message = error.to_string();
            let mut first = self.first_error.borrow_mut();
            if first.is_none() {
                *first = Some(error);
            }
            message
        })
    }
}

/// Produce exactly the original canonical signed BusinessIndexPath response
/// from physically authenticated originals, never an externally supplied path.
/// Its complete source and allocation owners must remain alive with the signed
/// RpcResponseOwner until response consumption finishes.
fn paid_path_header_allocation() -> Result<usize, FormalError> {
    const MAX_NODES: usize = BUSINESS_INDEX_DEPTH + 1;
    // The canonical walker clones its 257-entry empty-hash table even for
    // an empty path. Prepay both get and path.verify workspaces independently
    // of node reads, plus the preallocated original/copy retention vectors.
    let sentinel_table = MAX_NODES
        .checked_mul(size_of::<String>() + 64)
        .and_then(|n| n.checked_add(size_of::<Vec<String>>()))
        .and_then(|n| n.checked_mul(2))
        .ok_or_else(|| invalid("formal RPC business path sentinel layout"))?;
    MAX_NODES
        .checked_mul(
            size_of::<super::FormalArchiveReadOwnerV1>()
                + size_of::<MemoryReservation>()
                + size_of::<oasis7_formal_protocol::controlled_authority::formal::business_index::BusinessIndexNodeWriteV1>(),
        )
        .and_then(|n| n.checked_add(size_of::<BusinessIndexPathV1>() + 1024))
        .and_then(|n| n.checked_add(sentinel_table))
        .ok_or_else(|| invalid("formal RPC business path header layout"))
}

pub(super) fn paid_business_index_path(
    store: &Store,
    root: &BusinessIndexRootV1,
    key: &str,
    budget: &mut RpcReadBudget<'_>,
) -> Result<(BusinessIndexPathV1, PaidBusinessPathRetention), FormalError> {
    const MAX_NODES: usize = BUSINESS_INDEX_DEPTH + 1;
    let headers = paid_path_header_allocation()?;
    let header_fee = {
        let mut ctx = budget.context();
        // Both legacy get walks clone the complete sentinel table, even when
        // no physical node is read. Prepay that fixed Work before allocation.
        let sentinel_work = 2 * MAX_NODES * (size_of::<String>() + 64);
        ctx.charge(
            (2 * MAX_NODES + 1) as u64,
            (sentinel_work + root.node_root.len() + key.len()) as u64,
        )?;
        ctx.memory()
            .reserve(headers, MemoryClass::Ordinary)
            .map_err(|_| invalid("formal RPC business path header admission"))?
    };
    let reader = PaidPathReader {
        store,
        budget: RefCell::new(budget),
        originals: RefCell::new(Vec::with_capacity(MAX_NODES)),
        copy_fees: RefCell::new(Vec::with_capacity(MAX_NODES)),
        first_error: RefCell::new(None),
    };
    let result = root.path_nodes(key, &reader);
    // A storage/work/cancel failure must retain its original typed cause; the
    // canonical path walker transports errors as Strings for legacy callers.
    if let Some(error) = reader.first_error.borrow_mut().take() {
        return Err(error);
    }
    let path = result.map_err(invalid)?;
    reader.budget.borrow_mut().context().consume_steps(0)?;
    let originals = reader.originals.into_inner();
    let copy_fees = reader.copy_fees.into_inner();
    if originals.len() > MAX_NODES || copy_fees.len() != originals.len() {
        return Err(invalid("formal RPC business path occurrence bound"));
    }
    Ok((
        path,
        PaidBusinessPathRetention {
            _originals: originals,
            _copy_fees: copy_fees,
            _headers: header_fee,
        },
    ))
}

#[cfg(all(test, unix))]
#[path = "endpoint_rpc_business_path_paid_tests.rs"]
mod tests;
