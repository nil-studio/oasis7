//! Isolated DATA migration for the same World owner's Effects namespace.
use super::*;
use crate::capability_authorization::CapabilityEffectReceiptLink;
use std::collections::BTreeMap;

pub(super) const SCHEMA: &[u8] = b"oasis7.effects.owner.v1";
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffectOwnerMetadata {
    pub next_id: u64,
    pub era: u64,
    pub pending_evicted: u64,
    pub inflight_evicted: u64,
    pub dispatch_blocked: u64,
    pub next_event_id: u64,
    pub next_event_era: u64,
    pub event_batch_count: u64,
    pub event_batch_hash: [u8; 32],
}
#[derive(Serialize, Deserialize)]
pub(super) struct Schema {
    pub(super) version: u8,
    pub(super) birth: [u8; 32],
    pub(super) metadata: EffectOwnerMetadata,
}

/// Borrowed Hot Effects inputs for one isolated DATA migration.
pub struct EffectBootstrapView<'a> {
    pub pending: &'a VecDeque<EffectIntent>,
    pub inflight: &'a BTreeMap<String, EffectIntent>,
    pub links: &'a BTreeMap<String, CapabilityEffectReceiptLink>,
}
/// Originals stay borrowed until every isolated page and index is complete.
/// This constructs DATA only; it does not create an execution parent or seal.
pub fn bootstrap_indexed_effects<
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    parent: &RootSetV1,
    view: EffectBootstrapView<'_>,
    metadata: EffectOwnerMetadata,
    source: &R,
    sink: &mut W,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<RootSetV1>> {
    ctx.run(|ctx| {
        let EffectBootstrapView {
            pending,
            inflight,
            links,
        } = view;
        action_reader::qualify_allocations()?;
        if parent.state_root(StateNamespaceV1::Effects).leaf_count != 0 {
            return Err(bad("Effects owner migration required"));
        }
        let charge = ctx
            .memory
            .reserve(8192 + parent.world_id.len(), MemoryClass::Ordinary)?;
        // Controller metadata only; each State delta independently retains its graph fee.
        let _workspace = ctx.memory.reserve(128 << 10, MemoryClass::Ordinary)?;
        let mut roots = (*bootstrap_control_queue(
            parent,
            ControlQueueInput::Effects(pending),
            source,
            sink,
            ctx,
        )?)
        .clone();
        let head_id = reader::lookup(
            roots.state_root(StateNamespaceV1::Effects),
            source,
            &key(ControlFamilyV1::PendingEffects, None),
            ctx,
        )?
        .ok_or_else(|| bad("Effects queue head"))?;
        let head = decode_head(source, &head_id, ControlFamilyV1::PendingEffects, ctx)?;
        for kind in [OrderKind::Links, OrderKind::Inflight, OrderKind::Pending] {
            let mut io = OrderIo::bootstrap(&mut roots, source, source, sink, ctx, kind)?;
            io.save(kind.key(None), Some(&OrderHead::default()))?;
        }
        for (sequence, intent) in pending.iter().enumerate() {
            ctx.operation()?;
            let sequence = u64::try_from(sequence).map_err(|_| bad("Effects sequence"))?;
            let part = write::fresh(
                writer::Record::Effect(intent),
                (sequence % 32) as u8,
                sequence,
                ctx,
            )?;
            let locator = ControlQueueLocator {
                scope: head.8,
                family: ControlFamilyV1::PendingEffects,
                page: sequence / 32,
                slot: (sequence % 32) as u8,
                sequence,
                hash: part.hash,
            };
            let mut io =
                OrderIo::bootstrap(&mut roots, source, source, sink, ctx, OrderKind::Links)?;
            identity::append(&mut io, intent, locator)?;
            let link_key = operations::identity_key(intent, io.ctx)?;
            operations::put_pending(&mut io, locator, !links.contains_key(&link_key.text))?;
        }
        for (key, link) in links {
            ctx.operation()?;
            let payload = writer::small(link, sink, ctx)?;
            OrderIo::bootstrap(&mut roots, source, source, sink, ctx, OrderKind::Links)?
                .put(key, payload, false)?;
        }
        for (key, intent) in inflight {
            ctx.operation()?;
            let payload = writer::small(intent, sink, ctx)?;
            OrderIo::bootstrap(&mut roots, source, source, sink, ctx, OrderKind::Inflight)?.put(
                key,
                payload,
                !links.contains_key(key),
            )?;
        }
        OrderIo::bootstrap(&mut roots, source, source, sink, ctx, OrderKind::Links)?.save(
            SCHEMA.to_vec(),
            Some(&Schema {
                version: 1,
                birth: head.8,
                metadata,
            }),
        )?;
        Ok(charge.retain(roots))
    })
}
