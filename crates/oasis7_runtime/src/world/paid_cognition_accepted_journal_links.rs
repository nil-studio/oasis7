//! Paid expiry links from the exact accepted Journal tip, without reading old events.
use super::{CAPACITY, JournalLinks, Result, RuntimeBinding, prepare_link_rows};
use crate::world::{
    cognition_expiry::{originals::PaidCognitionOriginals, paid::ContinuationExpiryBatch},
    paged_actions::PagedActionError,
};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionError, ExecutionFence, ExecutionTransaction, PreparedGuard},
    incremental_state::MerkleNodeReader,
};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use oasis7_world_incremental::incremental_cognition_lifecycle_qualification_v2::CognitionJournalAppendParentV2;
use oasis7_world_incremental::incremental_cognition_proof_binding::AcceptedCognitionProofBindingV1;
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use serde::Serialize;
use std::mem::size_of;

pub(in crate::world) struct ExpiryJournalLinkRequest<'a> {
    pub(in crate::world) accepted: &'a ReservedValue<CognitionJournalAppendParentV2<'a>>,
    pub(in crate::world) original: &'a ReservedValue<PaidCognitionOriginals<'a>>,
    pub(in crate::world) expiry: &'a ReservedValue<ContinuationExpiryBatch<'a>>,
    pub(in crate::world) original_binding: &'a ReservedValue<AcceptedCognitionProofBindingV1>,
}

pub(in crate::world) struct PreparedExpiryJournalLinks<'a> {
    binding: RuntimeBinding<'a>,
    previous: PreviousDigest,
    links: ReservedValue<JournalLinks<'a>>,
    operation: PreparedGuard,
}

impl PreparedExpiryJournalLinks<'_> {
    pub(in crate::world) fn validate_transaction<M: MerkleNodeReader>(
        &self,
        tx: &ExecutionTransaction<'_, M>,
    ) -> std::result::Result<(), ExecutionError> {
        tx.validate_exact_transaction_identity(&self.operation)
    }

    pub(in crate::world) fn event(&self, index: usize) -> Option<impl Serialize + '_> {
        self.links
            .trace(self.binding, self.previous.text())
            .event(index)
    }

    pub(in crate::world) fn require_native_finality<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        require_native_finality(self.binding, ctx)
    }

    pub(in crate::world) fn append_count(&self) -> usize {
        self.links.links.len()
    }
}

const PREFIX: &[u8; 7] = b"blake3:";
#[derive(Clone, Copy)]
struct PreviousDigest(Option<[u8; PREFIX.len() + 64]>);

impl PreviousDigest {
    fn new(digest: Option<[u8; 32]>) -> Self {
        Self(digest.map(|digest| {
            let mut text = [0; PREFIX.len() + 64];
            text[..PREFIX.len()].copy_from_slice(PREFIX);
            text[PREFIX.len()..].copy_from_slice(blake3::Hash::from(digest).to_hex().as_bytes());
            text
        }))
    }

    fn text(&self) -> &str {
        self.0.as_ref().map_or("", |value| {
            std::str::from_utf8(value).expect("BLAKE3 text is ASCII")
        })
    }
}

pub(in crate::world) fn prepare_accepted_expiry_links<'a, M, C>(
    request: ExpiryJournalLinkRequest<'a>,
    tx: &mut ExecutionTransaction<'_, M>,
    guard: &PreparedGuard,
    live: &ExecutionFence,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<PreparedExpiryJournalLinks<'a>>>
where
    M: MerkleNodeReader,
    C: FnMut() -> bool,
{
    tx.contribute(|tx| {
        ctx.contribute(|ctx| {
            tx.validate_guard(guard, live)?;
            request.original.raw().validate_transaction(tx)?;
            let parent = tx.parent_fence();
            let original = request.original;
            let expiry = request.expiry;
            let accepted = request.accepted;
            if !tx.uses_budget(ctx.memory_budget())
                || !in_pool(original, ctx)
                || !in_pool(expiry, ctx)
                || !in_pool(accepted, ctx)
                || !in_pool(accepted.frontier(), ctx)
                || !in_pool(request.original_binding, ctx)
                || accepted.roots_id() != parent.parent_roots
                || accepted.head_body_id() != parent.parent_commit
                || !std::ptr::eq(original.scheduler(), expiry.scheduler)
                || expiry.is_empty()
            {
                return Err(PagedActionError::Invalid("Cognition expiry Journal source"));
            }
            for edit in expiry.iter() {
                ctx.charge_work(1, 0)?;
                if !original
                    .continuations()
                    .get(edit.index)
                    .is_some_and(|row| std::ptr::eq(row, edit.original))
                {
                    return Err(PagedActionError::Invalid("Cognition expiry Journal row"));
                }
            }
            // Accepted Journal locations are strictly increasing. The legacy
            // local renderer still uses its existing saturating counter.
            let count =
                u64::try_from(expiry.len()).map_err(|_| PagedActionError::Invalid(CAPACITY))?;
            accepted
                .sequence()
                .checked_add(count)
                .ok_or(PagedActionError::Invalid(
                    "Cognition expiry Journal sequence",
                ))?;
            let fee = ctx.memory_budget().reserve(
                size_of::<PreparedExpiryJournalLinks<'_>>(),
                MemoryClass::Ordinary,
            )?;
            ctx.charge_work(
                32,
                if accepted.last_event_digest().is_some() {
                    71
                } else {
                    0
                },
            )?;
            let previous = PreviousDigest::new(accepted.last_event_digest());
            let binding = read_journal_binding(request.original_binding, &parent, ctx)?;
            let links =
                prepare_link_rows(expiry, binding, accepted.sequence(), previous.text(), ctx)?;
            ctx.charge_work(1, 0)?;
            Ok(fee.retain(PreparedExpiryJournalLinks {
                binding,
                previous,
                links,
                operation: tx.guard(),
            }))
        })
    })
}

fn require_native_finality<C: FnMut() -> bool>(
    binding: RuntimeBinding<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    use serde_json::Value;
    ctx.charge_work(1, 0)?;
    let hash = match binding.finality_block_hash {
        None | Some(Value::Null) => None,
        Some(Value::String(hash)) => Some(hash.as_str()),
        Some(_) => {
            return Err(PagedActionError::Invalid(
                "Cognition Journal finality binding",
            ));
        }
    };
    let status = binding.finality_status;
    let bytes = status
        .len()
        .checked_mul(4)
        .and_then(|n| n.checked_add(hash.map_or(0, str::len)))
        .ok_or(PagedActionError::Invalid(CAPACITY))?;
    ctx.charge_work(8, bytes as u64)?;
    if !crate::cognition::finality_binding_is_legal(status, hash) {
        return Err(PagedActionError::Invalid(
            "Cognition Journal finality binding",
        ));
    }
    Ok(())
}

fn read_journal_binding<'a, C: FnMut() -> bool>(
    original: &'a ReservedValue<AcceptedCognitionProofBindingV1>,
    parent: &ExecutionFence,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<RuntimeBinding<'a>> {
    ctx.charge_work(3, 64)?;
    let binding = original
        .binding_for_parent(parent, ctx.memory_budget())
        .map_err(ControlPageError::from)?;
    RuntimeBinding::read(binding, ctx)
}

fn in_pool<T, C: FnMut() -> bool>(
    value: &ReservedValue<T>,
    ctx: &ControlPageContext<'_, C>,
) -> bool {
    value.uses_budget(ctx.memory_budget())
}

#[cfg(test)]
#[path = "paid_cognition_accepted_journal_links_tests.rs"]
mod tests;
