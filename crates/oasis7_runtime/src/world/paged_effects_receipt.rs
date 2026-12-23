//! Receipt contribution to the sole cold Effects frame; no independent commit.
use super::*;
#[path = "paged_effects_receipt_allocations.rs"]
mod allocations;
pub(in super::super) use allocations::{PreparedAuditBatch, PreparedAuditData, ReadyAuditBatch};
use oasis7_world_state::{
    commitment_envelope::AuthorizationRootCommitmentView,
    control_page_cbor::{ReceiptClosure, indexed_effect_authorization_root},
};
use std::collections::BTreeSet;

/// The caller's existing transaction I/O; this borrows, allocates nothing,
/// and is not a source qualification, guard or durable confirmation.
pub(super) struct ReceiptIo<'a, 'tx, 'io, R: MerkleNodeReader, W, C> {
    pub(super) tx: &'a mut ExecutionTransaction<'tx, R>,
    pub(super) source: &'a R,
    pub(super) sink: &'a mut W,
    pub(super) ctx: &'a mut ControlPageContext<'io, C>,
    pub(super) maximum: usize,
}
struct Slot {
    id: String,
    _key: MemoryReservation,
    data: Option<MemoryReservation>,
}
/// Must outlive the World values it pays for.
#[derive(Default)]
pub(in crate::world) struct ReceiptAllocations {
    slots: Vec<Slot>,
    capacity: Option<MemoryReservation>,
    root: Option<MemoryReservation>,
}
struct Candidate {
    closure: ReceiptClosure,
    key: MemoryReservation,
    data: MemoryReservation,
}
pub(in crate::world::paged_actions) struct ReceiptFrameState {
    changes: Vec<Candidate>,
    root: Option<String>,
    root_fee: Option<MemoryReservation>,
    _capacity: MemoryReservation,
    maximum: usize,
    ordered: bool,
}
/// The actual closure fields precede the batch that owns their funders in the
/// mixed Ready carrier. No audit body or signature is reconstructed here.
pub(in crate::world::paged_actions) struct ReadyMixedReceiptChanges {
    state: ReceiptFrameState,
}
pub(super) struct ReadyReceiptFrame {
    state: ReceiptFrameState,
    slots: Vec<Slot>,
    capacity: MemoryReservation,
}
fn add(a: usize, b: usize) -> Result<usize, PagedActionError> {
    a.checked_add(b)
        .ok_or(PagedActionError::Invalid("receipt allocation overflow"))
}
fn mul(a: usize, b: usize) -> Result<usize, PagedActionError> {
    a.checked_mul(b)
        .ok_or(PagedActionError::Invalid("receipt allocation overflow"))
}
fn search_work<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    keys: impl ExactSizeIterator<Item = usize>,
    id: &str,
) -> Result<(), PagedActionError> {
    let count = keys.len();
    let height = (usize::BITS - count.max(1).leading_zeros()) as usize;
    ctx.charge_work(add(add(mul(count, 2)?, height)?, 1)? as u64, 0)?;
    for len in keys {
        ctx.charge_work(1, add(len, id.len())? as u64)?;
    }
    Ok(())
}
impl ReceiptFrameState {
    pub(super) fn new<C: FnMut() -> bool>(
        _world: &World,
        _ledger: &ReceiptAllocations,
        ctx: &mut ControlPageContext<'_, C>,
        maximum: usize,
    ) -> Result<Self, PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        if maximum == 0 || maximum > 64 {
            return Err(PagedActionError::Invalid("receipt batch bound"));
        }
        Self::allocate(ctx, maximum, false)
    }
    pub(in crate::world::paged_actions) fn new_mixed<C: FnMut() -> bool>(
        ctx: &mut ControlPageContext<'_, C>,
        maximum: usize,
    ) -> Result<Self, PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        if maximum == 0 {
            return Err(PagedActionError::Invalid("receipt batch bound"));
        }
        Self::allocate(ctx, maximum, true)
    }
    fn allocate<C: FnMut() -> bool>(
        ctx: &mut ControlPageContext<'_, C>,
        maximum: usize,
        ordered: bool,
    ) -> Result<Self, PagedActionError> {
        let capacity = ctx
            .memory_budget()
            .reserve(mul(maximum, size_of::<Candidate>())?, MemoryClass::Ordinary)?;
        let changes = Vec::with_capacity(maximum);
        if changes.capacity() != maximum {
            return Err(PagedActionError::Invalid("receipt Vec capacity"));
        }
        Ok(Self {
            changes,
            root: None,
            root_fee: None,
            _capacity: capacity,
            maximum,
            ordered,
        })
    }
    pub(in crate::world::paged_actions) fn closures<'a, C: FnMut() -> bool>(
        &'a self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<
        impl ExactSizeIterator<Item = &'a ReceiptClosure> + Clone + use<'a, C>,
        PagedActionError,
    > {
        ctx.charge_work(add(mul(self.changes.len(), 2)?, 1)? as u64, 0)?;
        Ok(self.changes.iter().map(|c| &c.closure))
    }
    pub(in crate::world::paged_actions) fn discard_replaced_audit<C: FnMut() -> bool>(
        &mut self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        search_work(
            ctx,
            self.changes.iter().map(|c| c.closure.receipt_id.len()),
            key,
        )?;
        if let Some(index) = self
            .changes
            .iter()
            .position(|c| c.closure.receipt_id == key)
        {
            ctx.charge_work((self.changes.len() - index) as u64, 0)?;
            drop(self.changes.remove(index));
        }
        Ok(())
    }
    fn candidate<C: FnMut() -> bool>(
        &mut self,
        world: &World,
        audit_id: &str,
        identity: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        search_work(
            ctx,
            self.changes.iter().map(|c| c.closure.receipt_id.len()),
            audit_id,
        )?;
        let previous = self
            .changes
            .iter()
            .position(|c| c.closure.receipt_id == audit_id);
        if previous.is_none() && self.changes.len() == self.maximum {
            return Err(PagedActionError::Invalid("receipt audit batch bound"));
        }
        // Prepay the map lookup's comparisons, including long common prefixes.
        search_work(
            ctx,
            world
                .capability_authorization_receipts
                .keys()
                .map(String::len),
            audit_id,
        )?;
        let Some(audit) = world.capability_authorization_receipts.get(audit_id) else {
            return Err(denied(
                ctx,
                "effect receipt authorization link has no audit receipt",
            )?);
        };
        self.candidate_from_audit(previous, audit, audit_id, identity, ctx)
    }
    pub(in crate::world::paged_actions) fn candidate_in_view<C: FnMut() -> bool>(
        &mut self,
        view: &crate::world::paged_actions::commands::authorization::read_view::CommandReadView<'_>,
        audit_id: &str,
        identity: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        search_work(
            ctx,
            self.changes.iter().map(|c| c.closure.receipt_id.len()),
            audit_id,
        )?;
        let previous = self
            .changes
            .iter()
            .position(|c| c.closure.receipt_id == audit_id);
        if previous.is_none() && self.changes.len() == self.maximum {
            return Err(PagedActionError::Invalid("receipt audit batch bound"));
        }
        let Some(audit) = view.paid_audit(audit_id, ctx)? else {
            return Err(denied(
                ctx,
                "effect receipt authorization link has no audit receipt",
            )?);
        };
        self.candidate_from_audit(previous, audit, audit_id, identity, ctx)
    }
    fn candidate_from_audit<C: FnMut() -> bool>(
        &mut self,
        previous: Option<usize>,
        audit: &crate::CapabilityAuthorizationAuditReceipt,
        audit_id: &str,
        identity: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        let (first, ids) = previous.map_or(
            (
                &audit.committed_effect_receipt_id,
                &audit.committed_effect_receipt_ids,
            ),
            |i| {
                (
                    &self.changes[i].closure.first,
                    &self.changes[i].closure.committed,
                )
            },
        );
        let n = add(ids.len(), 1)?;
        // String/String nodes are a conservative bound for String/unit Set
        // nodes, using the existing qualified unique standard-library model.
        let tree = ctx.event_signature_map_allocation_bytes(n)?;
        let mut bytes = add(tree, first.as_ref().map_or(identity.len(), String::len))?;
        let mut longest = identity.len();
        for id in ids {
            bytes = add(bytes, id.len())?;
            longest = longest.max(id.len());
            ctx.charge_work(1, id.len() as u64)?;
        }
        bytes = add(bytes, identity.len())?;
        // Qualified std BTree nodes contain at most 11 keys. Every internal
        // node has at least two children, so bit_length(n)+1 bounds all visited
        // levels while these n insertions grow the tree. Each String comparison
        // reads at most both longest ranges, including common prefixes.
        let levels = add((usize::BITS - n.max(1).leading_zeros()) as usize, 1)?;
        let comparisons = mul(mul(n, levels)?, 11)?;
        ctx.charge_work(
            comparisons as u64,
            mul(comparisons, mul(longest, 2)?)? as u64,
        )?;
        ctx.charge_work(1, identity.len() as u64)?;
        ctx.charge_work(
            1,
            add(
                first.as_ref().map_or(identity.len(), String::len),
                audit_id.len(),
            )? as u64,
        )?;
        let data = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let key = ctx
            .memory_budget()
            .reserve(audit_id.len(), MemoryClass::Ordinary)?;
        let mut committed = BTreeSet::new();
        for id in ids {
            committed.insert(id.clone());
        }
        committed.insert(identity.to_owned());
        let closure = ReceiptClosure {
            receipt_id: audit_id.to_owned(),
            first: Some(first.as_ref().map_or(identity, String::as_str).to_owned()),
            committed,
        };
        let candidate = Candidate { closure, key, data };
        if let Some(i) = previous {
            self.changes[i] = candidate;
        } else if self.ordered {
            // Only the new mixed constructor selects ordered storage. Original
            // single-Effects candidates retain their existing append order.
            let levels = (usize::BITS - self.changes.len().max(1).leading_zeros()) as usize;
            let comparisons = mul(add(levels, 1)?, 2)?;
            ctx.charge_work(
                comparisons as u64,
                mul(comparisons, mul(audit_id.len(), 2)?)? as u64,
            )?;
            let index = self
                .changes
                .binary_search_by(|c| c.closure.receipt_id.as_str().cmp(audit_id))
                .expect_err("new mixed closure key");
            ctx.charge_work((self.changes.len() - index) as u64, 0)?;
            self.changes.insert(index, candidate);
        } else {
            self.changes.push(candidate);
        }
        Ok(())
    }
    pub(super) fn push<R, W, C>(
        &mut self,
        world: &World,
        io: &mut ReceiptIo<'_, '_, '_, R, W, C>,
        stage: &mut EffectEventStage,
        receipt: &crate::EffectReceipt,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let source = io.source;
        let maximum = io.maximum;
        let tx = &mut *io.tx;
        let sink = &mut *io.sink;
        let ctx = &mut *io.ctx;
        let original = read_indexed_effect_original(
            tx,
            source,
            sink,
            ctx,
            receipt.birth_era,
            &receipt.intent_id,
            maximum,
        )?;
        let Some(original) = original else {
            return Err(paid_world_error(ctx, receipt.intent_id.len(), || {
                WorldError::ReceiptUnknownIntent {
                    intent_id: receipt.intent_id.clone(),
                }
            })?);
        };
        validate_binding(world, &original, receipt, ctx)?;
        let identity_bytes = add(
            receipt.intent_id.len(),
            receipt
                .birth_era
                .map_or(0, |v| 11 + v.checked_ilog10().map_or(1, |v| v as usize + 1)),
        )?;
        let _identity_fee = ctx
            .memory_budget()
            .reserve(identity_bytes, MemoryClass::Ordinary)?;
        ctx.charge_work(1, identity_bytes as u64)?;
        let identity = original.identity_key();
        let link = read_indexed_effect_receipt_link(
            tx,
            source,
            sink,
            ctx,
            receipt.birth_era,
            &receipt.intent_id,
            maximum,
        )?;
        if let Some(link) = &link {
            ctx.charge_work(1, link.authorization_receipt_id.len() as u64)?;
            if link.authorization_receipt_id.trim().is_empty() {
                return Err(denied(
                    ctx,
                    "effect receipt authorization link is missing its receipt id",
                )?);
            }
            self.candidate(world, &link.authorization_receipt_id, &identity, ctx)?;
        }
        remove_indexed_effect_receipt_state(
            tx,
            source,
            sink,
            ctx,
            receipt.birth_era,
            &receipt.intent_id,
            maximum,
        )?;
        if let Some(link) = &link {
            let view = AuthorizationRootCommitmentView {
                grants: &world.capability_grants_v2,
                revocation: &world.capability_revocation_state,
                invocation_contexts: &world.capability_invocation_contexts,
                budget_accounts: &world.capability_budget_accounts,
                nonce_records: &world.capability_nonce_records,
                receipts: &world.capability_authorization_receipts,
                effect_receipt_links: &world.capability_effect_receipt_links,
            };
            // Borrow a bounded stack array rather than cloning candidate sets.
            let closures: [&ReceiptClosure; 64] =
                std::array::from_fn(|i| &self.changes[i.min(self.changes.len() - 1)].closure);
            let digest = indexed_effect_authorization_root(
                tx,
                source,
                ctx,
                &view,
                &closures[..self.changes.len()],
                maximum,
            )?;
            let root_fee = ctx.memory_budget().reserve(64, MemoryClass::Ordinary)?;
            ctx.charge_work(1, 64)?;
            let root = hex::encode(digest);
            drop(self.root.take());
            drop(self.root_fee.take());
            self.root = Some(root);
            self.root_fee = Some(root_fee);
            let bytes = add(mul(identity.len(), 3)?, link.authorization_receipt_id.len())?;
            let _event_fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
            ctx.charge_work(1, bytes as u64)?;
            let body = crate::WorldEventBody::CapabilityAuthorization(
                crate::CapabilityAuthorizationEvent::EffectReceiptCommitted {
                    intent_id: identity.clone(),
                    authorization_receipt_id: link.authorization_receipt_id.clone(),
                    effect_receipt_id: identity.clone(),
                },
            );
            stage
                .push(
                    world,
                    &body,
                    &Some(crate::CausedBy::Effect {
                        intent_id: identity.clone(),
                    }),
                    ctx,
                )
                .map_err(stage_error)?;
        }
        stage.push_receipt(world, receipt, ctx).map_err(stage_error)
    }
    pub(in crate::world::paged_actions) fn prepare_mixed<C: FnMut() -> bool>(
        mut self,
        audit_bound: usize,
        ledger: &mut PreparedAuditBatch,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReadyMixedReceiptChanges, PagedActionError> {
        let levels = (usize::BITS - audit_bound.max(1).leading_zeros()) as usize;
        let comparisons = mul(add(levels, 1)?, 12)?;
        ctx.charge_work(add(self.changes.len(), 1)? as u64, 0)?;
        for candidate in &mut self.changes {
            ctx.charge_work(
                comparisons as u64,
                mul(comparisons, mul(candidate.closure.receipt_id.len(), 2)?)? as u64,
            )?;
            ledger.adopt(&candidate.closure.receipt_id, &mut candidate.data, ctx)?;
        }
        Ok(ReadyMixedReceiptChanges { state: self })
    }
    pub(super) fn finish<C: FnMut() -> bool>(
        self,
        world: &World,
        ledger: &ReceiptAllocations,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReadyReceiptFrame, PagedActionError> {
        let n = add(ledger.slots.len(), self.changes.len())?;
        let capacity = ctx
            .memory_budget()
            .reserve(mul(n, size_of::<Slot>())?, MemoryClass::Ordinary)?;
        let slots = Vec::with_capacity(n);
        if slots.capacity() != n {
            return Err(PagedActionError::Invalid("receipt ledger capacity"));
        }
        // Installation only moves slots; all key comparisons are prepaid here.
        ctx.charge_work(n as u64, 0)?;
        let longest = ledger
            .slots
            .iter()
            .map(|s| s.id.len())
            .chain(self.changes.iter().map(|s| s.closure.receipt_id.len()))
            .max()
            .unwrap_or(0);
        ctx.charge_work(
            mul(n, self.changes.len())? as u64,
            mul(mul(n, self.changes.len())?, mul(longest, 2)?)? as u64,
        )?;
        for c in &self.changes {
            search_work(
                ctx,
                world
                    .capability_authorization_receipts
                    .keys()
                    .map(String::len),
                &c.closure.receipt_id,
            )?;
        }
        Ok(ReadyReceiptFrame {
            state: self,
            slots,
            capacity,
        })
    }
}
impl ReadyMixedReceiptChanges {
    pub(in crate::world::paged_actions) fn install(mut self, world: &mut World) {
        for candidate in self.state.changes.drain(..) {
            let Candidate { closure, key, data } = candidate;
            let audit = world
                .capability_authorization_receipts
                .get_mut(&closure.receipt_id)
                .expect("prepared mixed audit key");
            let old_first =
                std::mem::replace(&mut audit.committed_effect_receipt_id, closure.first);
            let old_set =
                std::mem::replace(&mut audit.committed_effect_receipt_ids, closure.committed);
            drop((old_first, old_set));
            // The real data reservation was already adopted by the final batch.
            // These zero-sized source funders/key temporaries die only now.
            drop(closure.receipt_id);
            drop(key);
            drop(data);
        }
    }
}
impl ReadyReceiptFrame {
    pub(super) fn install(mut self, world: &mut World, ledger: &mut ReceiptAllocations) {
        self.slots.append(&mut ledger.slots);
        for candidate in self.state.changes.drain(..) {
            let Candidate { closure, key, data } = candidate;
            let audit = world
                .capability_authorization_receipts
                .get_mut(&closure.receipt_id)
                .expect("prepared existing audit");
            let old_first =
                std::mem::replace(&mut audit.committed_effect_receipt_id, closure.first);
            let old_set =
                std::mem::replace(&mut audit.committed_effect_receipt_ids, closure.committed);
            drop((old_first, old_set));
            if let Some(slot) = self
                .slots
                .iter_mut()
                .find(|slot| slot.id == closure.receipt_id)
            {
                drop(slot.data.replace(data));
                drop(closure.receipt_id);
                drop(key);
            } else {
                self.slots.push(Slot {
                    id: closure.receipt_id,
                    _key: key,
                    data: Some(data),
                });
            }
        }
        ledger.slots = self.slots;
        ledger.capacity = Some(self.capacity);
        if let Some(root) = self.state.root.take() {
            drop(std::mem::replace(
                &mut world.capability_authorization_root,
                root,
            ));
            ledger.root = self.state.root_fee.take();
        }
    }
}
pub(in crate::world::paged_actions) fn validate_binding<C: FnMut() -> bool>(
    world: &World,
    intent: &crate::EffectIntent,
    receipt: &crate::EffectReceipt,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PagedActionError> {
    let valid = match intent.birth_era {
        None => receipt.world.is_none() && receipt.intent_payload_digest.is_none(),
        Some(_) => {
            let mut bytes = 0usize;
            for scope in [receipt.world.as_ref(), world.effect_world_scope()]
                .into_iter()
                .flatten()
            {
                let oasis7_formal_protocol::controlled_authority::formal::FormalWorldIdentityV1 {
                    world_id,
                    chain_id,
                    genesis_digest,
                } = scope;
                for text in [world_id, chain_id, genesis_digest] {
                    bytes = add(bytes, text.len())?;
                }
            }
            ctx.charge_work(6, bytes as u64)?;
            if receipt.world.as_ref() != world.effect_world_scope() || receipt.world.is_none() {
                false
            } else {
                struct Hash<'a, 'io, C> {
                    ctx: &'a mut ControlPageContext<'io, C>,
                    hash: blake3::Hasher,
                    error: Option<ControlPageError>,
                }
                impl<C: FnMut() -> bool> std::io::Write for Hash<'_, '_, C> {
                    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                        if let Err(e) = self.ctx.charge_work(1, b.len() as u64) {
                            self.error = Some(e);
                            return Err(std::io::Error::from(std::io::ErrorKind::Other));
                        }
                        self.hash.update(b);
                        Ok(b.len())
                    }
                    fn flush(&mut self) -> std::io::Result<()> {
                        Ok(())
                    }
                }
                let mut hash = Hash {
                    ctx,
                    hash: blake3::Hasher::new(),
                    error: None,
                };
                let result =
                    serde_cbor::to_writer(&mut hash, &("oasis7.effect.intent-payload.v2", intent));
                if let Some(error) = hash.error {
                    return Err(error.into());
                }
                result.map_err(|_| PagedActionError::Invalid("effect binding encoding"))?;
                let digest = hash.hash.finalize().to_hex();
                let bytes = add(
                    receipt
                        .intent_payload_digest
                        .as_ref()
                        .map_or(0, String::len),
                    digest.len(),
                )?;
                hash.ctx.charge_work(1, bytes as u64)?;
                receipt.intent_payload_digest.as_deref() == Some(digest.as_str())
            }
        }
    };
    if valid {
        Ok(())
    } else {
        let reason = "effect receipt world/birth/payload binding";
        Err(paid_world_error(ctx, reason.len(), || {
            WorldError::ResourceBalanceInvalid {
                reason: reason.into(),
            }
        })?)
    }
}

fn denied<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    reason: &'static str,
) -> Result<PagedActionError, PagedActionError> {
    paid_world_error(ctx, reason.len(), || {
        WorldError::CapabilityAuthorizationDenied {
            reason: reason.into(),
        }
    })
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_effects_receipt_tests.rs"]
mod tests;

impl ReceiptAllocations {
    /// The original EffectReceiptCommitted verifier has already established
    /// the external audit key and closure identity. This installs only the
    /// same two mutable fields; it neither validates nor removes a link and
    /// does not substitute the audit's inner receipt_id for its map key.
    pub(in crate::world::paged_actions) fn apply_recorded_closure<C: FnMut() -> bool>(
        &mut self,
        world: &mut World,
        external_audit_key: &str,
        effect_receipt_id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.contribute(|ctx| {
            let mut frame = ReceiptFrameState::new(world, self, ctx, 1)?;
            frame.candidate(world, external_audit_key, effect_receipt_id, ctx)?;
            let ready = frame.finish(world, self, ctx)?;
            ready.install(world, self);
            Ok(())
        })
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_effects_receipt_binding_tests.rs"]
mod binding_work_tests;
