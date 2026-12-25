//! Explicit paid Effects DATA projection. Other Hot fields keep their contract.
use super::super::{identity, owner_bootstrap};
use super::*;
use crate::commitment_envelope::AuthorizationRootCommitmentView;
use crate::snapshot_view::SnapshotView;
use crate::{capability_authorization::CapabilityEffectReceiptLink, snapshot::Snapshot};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::mem::size_of;

/// Complete selected Effects DTO; every owned child dies before its fee.
/// No execution, actor, Host or complete Hot qualification is conveyed.
pub struct IndexedEffectSnapshot {
    pending: Vec<EffectIntent>,
    inflight: BTreeMap<String, EffectIntent>,
    links: BTreeMap<String, CapabilityEffectReceiptLink>,
    metadata: EffectOwnerMetadata,
    root: [u8; 32],
    fee: MemoryReservation,
}
impl IndexedEffectSnapshot {
    pub fn pending(&self) -> &[EffectIntent] {
        &self.pending
    }
    pub fn inflight(&self) -> &BTreeMap<String, EffectIntent> {
        &self.inflight
    }
    pub fn links(&self) -> &BTreeMap<String, CapabilityEffectReceiptLink> {
        &self.links
    }
    pub fn metadata(&self) -> EffectOwnerMetadata {
        self.metadata
    }
    pub(in super::super::super) fn root_digest(&self) -> [u8; 32] {
        self.root
    }
    pub(in super::super::super) fn install_into(
        mut self,
        snapshot: &mut Snapshot,
        fee: &mut MemoryReservation,
    ) -> Result<()> {
        fee.merge(&mut self.fee)
            .map_err(ControlPageError::Invalid)?;
        snapshot.pending_effects = std::mem::take(&mut self.pending);
        snapshot.inflight_effects = std::mem::take(&mut self.inflight);
        snapshot.capability_effect_receipt_links = std::mem::take(&mut self.links);
        snapshot.next_intent_id = self.metadata.next_id;
        snapshot.intent_id_era = self.metadata.era;
        snapshot.runtime_backpressure_stats.pending_effects_evicted = self.metadata.pending_evicted;
        snapshot.runtime_backpressure_stats.inflight_effects_evicted =
            self.metadata.inflight_evicted;
        snapshot
            .runtime_backpressure_stats
            .inflight_effect_dispatch_blocked = self.metadata.dispatch_blocked;
        // Journal/event fields come from the actual event owner, never inferred
        // from the batch DATA counters retained in metadata().
        Ok(())
    }
    fn remaining(&self, maximum: usize) -> Result<usize> {
        maximum
            .checked_sub(self.fee.bytes())
            .ok_or_else(|| bad("Effects snapshot output limit"))
    }
}
struct PaidKey {
    value: Option<String>,
    fee: MemoryReservation,
}
impl PaidKey {
    fn insert<T>(
        mut self,
        body: action_reader::PaidAction<T>,
        map: &mut BTreeMap<String, T>,
        fee: &mut MemoryReservation,
    ) -> Result<()> {
        fee.merge(&mut self.fee)
            .map_err(ControlPageError::Invalid)?;
        body.insert(self.value.take().expect("paid key"), map, fee)
    }
}
fn add(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b)
        .ok_or_else(|| bad("Effects output overflow"))
}
fn mul(a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b)
        .ok_or_else(|| bad("Effects output overflow"))
}
fn comparisons<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    n: usize,
    key: usize,
) -> Result<()> {
    let height = n.checked_ilog2().map_or(1, |n| n as usize + 2);
    let visits = mul(22, height)?; // duplicate lookup plus insertion, before either.
    ctx.charge_work(visits as u64, mul(visits, add(key, 1)?)? as u64)
}
fn owned_key<M: MerkleNodeReader, R: MerkleNodeReader + ValueNodeReader, C: FnMut() -> bool>(
    order: &mut FrozenOrder<'_, '_, '_, '_, M, R, C>,
    node: Node,
    maximum: usize,
) -> Result<PaidKey> {
    let length = usize::try_from(node.key_bytes).map_err(|_| bad("Effects output key length"))?;
    let header = match node.key_bytes {
        0..=23 => 1,
        24..=255 => 2,
        256..=65535 => 3,
        65536..=4294967295 => 5,
        _ => 9,
    };
    let full = add(length, header)?;
    let bytes = add(full, size_of::<String>())?;
    if bytes > maximum {
        return Err(bad("Effects snapshot output limit"));
    }
    let fee = order
        .prefix
        .ctx
        .memory
        .reserve(bytes, MemoryClass::Ordinary)?;
    let mut encoded = Vec::new();
    encoded
        .try_reserve_exact(full)
        .map_err(|_| bad("Effects output key allocation"))?;
    if encoded.capacity() > full {
        return Err(bad("Effects output key capacity"));
    }
    struct Exact<'a> {
        bytes: &'a mut Vec<u8>,
        max: usize,
    }
    impl Write for Exact<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len() > self.max - self.bytes.len() {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    order.stream_key(
        node,
        &mut Exact {
            bytes: &mut encoded,
            max: full,
        },
    )?;
    if encoded.len() != full {
        return Err(bad("Effects output key size"));
    }
    // Preserve the paid backing while removing the already validated canonical
    // text header. Shift and the final UTF8 check are separate charged passes.
    order.prefix.ctx.charge_work(2, mul(length, 2)? as u64)?;
    encoded.copy_within(header.., 0);
    encoded.truncate(length);
    let value = String::from_utf8(encoded).map_err(|_| bad("Effects output key UTF8"))?;
    Ok(PaidKey {
        value: Some(value),
        fee,
    })
}

impl<R: MerkleNodeReader + ValueNodeReader + Send + Sync> SnapshotView<R> {
    pub fn indexed_effect_snapshot<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
        maximum: usize,
    ) -> Result<IndexedEffectSnapshot> {
        ctx.state_data_phase(|ctx| {
            action_reader::qualify_allocations()?;
            let _phase = ctx.memory.reserve(PHASE_BYTES, MemoryClass::Ordinary)?;
            let result = (|| {
                if size_of::<IndexedEffectSnapshot>() > maximum {
                    return Err(bad("Effects snapshot output limit"));
                }
                let fee = ctx
                    .memory
                    .reserve(size_of::<IndexedEffectSnapshot>(), MemoryClass::Ordinary)?;
                let mut selected = SnapshotOrder::new(self.roots(), self.source(), ctx)?;
                let (schema, head) = {
                    let mut order = selected.order(OrderKind::Links);
                    let schema: owner_bootstrap::Schema = order
                        .small(owner_bootstrap::SCHEMA)?
                        .ok_or_else(|| bad("Effects snapshot schema"))?;
                    let head: Head = order
                        .small(&key(ControlFamilyV1::PendingEffects, None))?
                        .ok_or_else(|| bad("Effects snapshot queue head"))?;
                    head.validate(ControlFamilyV1::PendingEffects)?;
                    if schema.version != 1 || schema.birth != head.8 {
                        return Err(bad("Effects snapshot schema/birth"));
                    }
                    (schema, head)
                };
                let pending = usize::try_from(head.4).map_err(|_| bad("Effects output count"))?;
                if selected.order(OrderKind::Pending).head()?.count != head.4 {
                    return Err(bad("Effects pending index count"));
                }
                let inflight = usize::try_from(selected.order(OrderKind::Inflight).head()?.count)
                    .map_err(|_| bad("Effects output count"))?;
                let links = usize::try_from(selected.order(OrderKind::Links).head()?.count)
                    .map_err(|_| bad("Effects output count"))?;
                let backing = add(
                    mul(pending, size_of::<EffectIntent>())?,
                    add(
                        action_reader::tree_charge::<String, EffectIntent>(inflight)?,
                        action_reader::tree_charge::<String, CapabilityEffectReceiptLink>(links)?,
                    )?,
                )?;
                if add(fee.bytes(), backing)? > maximum {
                    return Err(bad("Effects snapshot output limit"));
                }
                let mut out = IndexedEffectSnapshot {
                    pending: Vec::new(),
                    inflight: BTreeMap::new(),
                    links: BTreeMap::new(),
                    metadata: schema.metadata,
                    root: [0; 32],
                    fee,
                };
                let mut backing = selected
                    .order(OrderKind::Links)
                    .prefix
                    .ctx
                    .memory
                    .reserve(backing, MemoryClass::Ordinary)?;
                out.fee
                    .merge(&mut backing)
                    .map_err(ControlPageError::Invalid)?;
                out.pending
                    .try_reserve_exact(pending)
                    .map_err(|_| bad("Effects output vector"))?;
                if out.pending.capacity() > pending {
                    return Err(bad("Effects output vector capacity"));
                }
                {
                    let mut order = selected.order(OrderKind::Inflight);
                    order.inorder(|order, node| {
                        let key = owned_key(order, node, out.remaining(maximum)?)?;
                        let remaining = out
                            .remaining(maximum)?
                            .checked_sub(key.fee.bytes())
                            .ok_or_else(|| bad("Effects snapshot output limit"))?;
                        let id = order.anchor(node, true)?;
                        let body = reader::read_effect_value_owned(
                            order.prefix.source,
                            &id,
                            order.prefix.ctx,
                            remaining,
                        )?;
                        comparisons(
                            order.prefix.ctx,
                            out.inflight.len(),
                            node.key_bytes as usize,
                        )?;
                        key.insert(body, &mut out.inflight, &mut out.fee)
                    })?;
                }
                {
                    let mut order = selected.order(OrderKind::Links);
                    order.inorder(|order, node| {
                        let key = owned_key(order, node, out.remaining(maximum)?)?;
                        let remaining = out
                            .remaining(maximum)?
                            .checked_sub(key.fee.bytes())
                            .ok_or_else(|| bad("Effects snapshot output limit"))?;
                        let body = order.link(node, remaining)?;
                        comparisons(order.prefix.ctx, out.links.len(), node.key_bytes as usize)?;
                        key.insert(body, &mut out.links, &mut out.fee)
                    })?;
                }
                // Zip the two actual representations: FIFO pages and the sorted
                // sequence index. Count equality alone cannot bind their locators.
                let mut cursor = self.open_control_queue(
                    ControlFamilyV1::PendingEffects,
                    selected.order(OrderKind::Pending).prefix.ctx,
                )?;
                out.root = cursor.scope;
                let mut page: Option<ReservedValue<ControlQueuePage>> = None;
                let mut position = 0;
                {
                    let mut order = selected.order(OrderKind::Pending);
                    order.inorder(|order, node| {
                        if page.as_ref().is_none_or(|p| position == p.meta.rows.len()) {
                            drop(page.take());
                            page = self.next_control_queue_page(&mut cursor, order.prefix.ctx)?;
                            position = 0;
                        }
                        let p = page
                            .as_ref()
                            .ok_or_else(|| bad("Effects snapshot missing FIFO row"))?;
                        order
                            .prefix
                            .ctx
                            .charge_work(1, 32 * size_of::<ControlQueueLocator>() as u64)?;
                        let loc = p
                            .locators()
                            .nth(position)
                            .ok_or_else(|| bad("Effects snapshot FIFO position"))?;
                        position += 1;
                        let id = order.anchor(node, true)?;
                        let indexed: ControlQueueLocator =
                            identity::decode(self.source(), &id, order.prefix.ctx)?;
                        if indexed != loc || node.key_bytes != 16 {
                            return Err(bad("Effects snapshot pending locator"));
                        }
                        let mut expected = [0u8; 17];
                        expected[0] = 0x70;
                        expected[1..]
                            .copy_from_slice(&super::super::operations::sequence_key(loc.sequence));
                        struct Sequence {
                            expected: [u8; 17],
                            at: usize,
                        }
                        impl Write for Sequence {
                            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                                if bytes.len() > 17 - self.at
                                    || self.expected[self.at..self.at + bytes.len()] != *bytes
                                {
                                    return Err(std::io::ErrorKind::InvalidData.into());
                                }
                                self.at += bytes.len();
                                Ok(bytes.len())
                            }
                            fn flush(&mut self) -> std::io::Result<()> {
                                Ok(())
                            }
                        }
                        order.prefix.ctx.charge_work(1, 17)?;
                        let mut sequence = Sequence { expected, at: 0 };
                        order.stream_key(node, &mut sequence)?;
                        if sequence.at != 17 {
                            return Err(bad("Effects snapshot sequence key"));
                        }
                        let body = indexed_actions::effect_original(
                            self.source(),
                            p,
                            &loc,
                            order.prefix.ctx,
                            out.remaining(maximum)?,
                        )?;
                        let id = identity::identity_parts(
                            body.value().birth_era,
                            &body.value().intent_id,
                            order.prefix.ctx,
                        )?;
                        let head_id = order
                            .prefix
                            .lookup(&identity::key(&id, None))?
                            .ok_or_else(|| bad("Effects snapshot identity"))?;
                        let ih: identity::Head =
                            identity::decode(self.source(), &head_id, order.prefix.ctx)?;
                        identity::head_valid(&ih)?;
                        let bucket_id = order
                            .prefix
                            .lookup(&identity::key(&id, Some(loc.sequence / 32)))?
                            .ok_or_else(|| bad("Effects snapshot identity bucket"))?;
                        let bucket: identity::Bucket =
                            identity::decode(self.source(), &bucket_id, order.prefix.ctx)?;
                        identity::bucket_valid(&bucket, loc.sequence / 32, &ih, head.8)?;
                        if !bucket.rows.contains(&Some(loc)) {
                            return Err(bad("Effects snapshot identity locator"));
                        }
                        body.append(&mut out.pending, &mut out.fee)
                    })?;
                }
                if page.as_ref().is_some_and(|p| position != p.meta.rows.len()) {
                    return Err(bad("Effects snapshot extra FIFO row"));
                }
                drop(page);
                if self
                    .next_control_queue_page(
                        &mut cursor,
                        selected.order(OrderKind::Pending).prefix.ctx,
                    )?
                    .is_some()
                {
                    return Err(bad("Effects snapshot extra FIFO page"));
                }
                selected.finish()?;
                if out.pending.len() != pending
                    || out.inflight.len() != inflight
                    || out.links.len() != links
                {
                    return Err(bad("Effects snapshot count"));
                }
                Ok(out)
            })();
            result.map_err(metadata_error)
        })
    }
    /// SHA256 of the original seven-field authorization bytes. Other fields
    /// remain borrowed Hot inputs; caller-supplied link rows are ignored.
    pub fn effect_authorization_root_data<C: FnMut() -> bool>(
        &self,
        view: &AuthorizationRootCommitmentView<'_>,
        ctx: &mut ControlPageContext<'_, C>,
        maximum: usize,
    ) -> Result<[u8; 32]> {
        ctx.state_data_phase(|ctx| {
            action_reader::qualify_allocations()?;
            let _phase = ctx.memory.reserve(PHASE_BYTES, MemoryClass::Ordinary)?;
            let result = (|| {
                let mut selected = SnapshotOrder::new(self.roots(), self.source(), ctx)?;
                struct Hash(Sha256);
                impl Write for Hash {
                    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                        self.0.update(bytes);
                        Ok(bytes.len())
                    }
                    fn flush(&mut self) -> std::io::Result<()> {
                        Ok(())
                    }
                }
                let mut hash = Hash(Sha256::new());
                stream_cold_authorization_root(
                    &mut selected.order(OrderKind::Links),
                    view,
                    maximum,
                    &mut hash,
                )?;
                selected.finish()?;
                Ok(hash.0.finalize().into())
            })();
            result.map_err(metadata_error)
        })
    }
}

// These two entrypoints have a boolean cancellation callback and library-owned
// sinks. Dynamic metadata diagnostics are not their public DATA wire. Destroy
// those errors before scratch admission ends; resource/cancel/memory and actual
// IO error identities remain unchanged. Do not use this on arbitrary callbacks.
fn metadata_error(error: ControlPageError) -> ControlPageError {
    match error {
        ControlPageError::Decode(_)
        | ControlPageError::State(_)
        | ControlPageError::Execution(ExecutionError::Tree(_)) => {
            bad("Effects snapshot metadata codec")
        }
        other => other,
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "effects_snapshot_output_tests.rs"]
mod tests;
