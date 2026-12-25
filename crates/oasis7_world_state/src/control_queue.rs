//! Stable-slot control queues. All proofs/completions here are DATA only.
use super::*;
use crate::snapshot_view::SnapshotView;
use oasis7_formal_protocol::incremental_execution::RootSetV1;
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Head(
    u8,
    u8,
    Option<u64>,
    Option<u64>,
    u64,
    u64,
    u64,
    u64,
    [u8; 32],
);
impl Head {
    fn empty(f: ControlFamilyV1, parent: [u8; 32]) -> Self {
        let mut hash = blake3::Hasher::new();
        hash.update(b"oasis7.control-queue.birth.v2\0");
        hash.update(&parent);
        hash.update(&[f.tag()]);
        Self(
            2,
            f.tag(),
            None,
            None,
            0,
            0,
            0,
            0,
            *hash.finalize().as_bytes(),
        )
    }
    fn validate(&self, f: ControlFamilyV1) -> Result<()> {
        if self.0 != 2
            || self.1 != f.tag()
            || self.5 > self.4
            || self.4 > self.5.saturating_mul(32)
            || (self.4 == 0) != (self.5 == 0)
            || (self.5 == 0) != (self.2.is_none() && self.3.is_none())
            || (self.5 > 0
                && (self.2.is_none() || self.3.is_none() || (self.5 == 1) != (self.2 == self.3)))
            || self.2.into_iter().chain(self.3).any(|id| id >= self.6)
            || self.4 > self.7
        {
            return Err(bad("queue head"));
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    slot: u8,
    sequence: u64,
    offset: u64,
    len: u64,
    hash: [u8; 32],
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Meta {
    version: u8,
    family: u8,
    page: u64,
    prev: Option<u64>,
    next: Option<u64>,
    mask: u32,
    payload_len: u64,
    #[serde(deserialize_with = "items")]
    rows: Vec<Item>,
}
fn items<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<Item>, D::Error> {
    struct Rows;
    impl<'de> serde::de::Visitor<'de> for Rows {
        type Value = Vec<Item>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("at most 32 queue rows")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut a: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            if a.size_hint().is_some_and(|n| n > 32) {
                return Err(serde::de::Error::custom("queue rows"));
            }
            let mut rows = Vec::with_capacity(32);
            while let Some(row) = a.next_element()? {
                if rows.len() == 32 {
                    return Err(serde::de::Error::custom("queue rows"));
                }
                rows.push(row)
            }
            Ok(rows)
        }
    }
    d.deserialize_seq(Rows)
}
fn bad(s: &'static str) -> ControlPageError {
    ControlPageError::Invalid(s)
}
fn key(f: ControlFamilyV1, id: Option<u64>) -> Vec<u8> {
    let mut k = b"oasis7.control-queue.v2\0".to_vec();
    k.push(f.tag());
    k.push(u8::from(id.is_some()));
    if let Some(id) = id {
        k.extend(id.to_be_bytes())
    }
    k
}
/// Stable queue-birth identity, not an authorization capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlQueueLocator {
    scope: [u8; 32],
    #[serde(
        serialize_with = "serialize_family",
        deserialize_with = "deserialize_family"
    )]
    family: ControlFamilyV1,
    page: u64,
    #[serde(deserialize_with = "deserialize_slot")]
    slot: u8,
    sequence: u64,
    hash: [u8; 32],
}
fn serialize_family<S: serde::Serializer>(
    family: &ControlFamilyV1,
    s: S,
) -> std::result::Result<S::Ok, S::Error> {
    s.serialize_u8(family.tag())
}
fn deserialize_family<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<ControlFamilyV1, D::Error> {
    match u8::deserialize(d)? {
        1 => Ok(ControlFamilyV1::PendingActions),
        2 => Ok(ControlFamilyV1::PendingEffects),
        _ => Err(serde::de::Error::custom("queue locator family")),
    }
}
fn deserialize_slot<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<u8, D::Error> {
    let slot = u8::deserialize(d)?;
    if slot >= 32 {
        return Err(serde::de::Error::custom("queue locator slot"));
    }
    Ok(slot)
}
impl ControlQueueLocator {
    pub fn page(&self) -> u64 {
        self.page
    }
    pub fn slot(&self) -> u8 {
        self.slot
    }
    pub fn sequence(&self) -> u64 {
        self.sequence
    }
    pub fn blake3(&self) -> [u8; 32] {
        self.hash
    }
}
/// Closed metadata index only, not verification of every original body.
pub struct ControlQueuePage {
    scope: [u8; 32],
    domain: [u8; 32],
    root: ValueRootV1,
    payload: u64,
    meta: Meta,
}
impl ControlQueuePage {
    pub fn next(&self) -> Option<u64> {
        self.meta.next
    }
    pub fn locators(&self) -> impl Iterator<Item = ControlQueueLocator> + '_ {
        self.meta.rows.iter().map(|r| ControlQueueLocator {
            scope: self.domain,
            family: if self.meta.family == 1 {
                ControlFamilyV1::PendingActions
            } else {
                ControlFamilyV1::PendingEffects
            },
            page: self.meta.page,
            slot: r.slot,
            sequence: r.sequence,
            hash: r.hash,
        })
    }
}
#[derive(Clone, Copy, Debug)]
pub struct ControlQueueInfo {
    pub front: Option<u64>,
    pub back: Option<u64>,
    pub records: u64,
    pub pages: u64,
}
fn info(h: &Head) -> ControlQueueInfo {
    ControlQueueInfo {
        front: h.2,
        back: h.3,
        records: h.4,
        pages: h.5,
    }
}
fn decode_head<R: ValueNodeReader, C: FnMut() -> bool>(
    source: &R,
    id: &[u8; 32],
    f: ControlFamilyV1,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Head> {
    let root = reader::root(source, id, ctx)?;
    if root.0.logical_len > 256 {
        return Err(bad("queue head bound"));
    }
    let mut b = Vec::with_capacity(256);
    reader::range(source, &root, 0, root.0.logical_len, ctx, &mut b)?;
    ctx.preflight(&b)?;
    let h: Head = serde_cbor::from_slice(&b)?;
    compare(ctx, &h, &b)?;
    h.validate(f)?;
    Ok(h)
}
fn load<R: ValueNodeReader, C: FnMut() -> bool>(
    source: &R,
    id: &[u8; 32],
    scope: [u8; 32],
    f: ControlFamilyV1,
    page: u64,
    h: &Head,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<ControlQueuePage>> {
    let charge = ctx.memory.reserve(META_MAX, MemoryClass::Ordinary)?;
    let root = reader::root(source, id, ctx)?;
    let mut prefix = Vec::with_capacity(10);
    reader::range(
        source,
        &root,
        0,
        root.0.logical_len.min(10),
        ctx,
        &mut prefix,
    )?;
    if prefix.first() != Some(&0x83) {
        return Err(bad("queue array"));
    }
    let (len, n) = parse_argument(&prefix[1..], 0)?;
    if len == 0 || len > META_MAX as u64 {
        return Err(bad("queue metadata bound"));
    }
    let start = 1 + n as u64;
    let mut bytes = Vec::with_capacity(len as usize);
    reader::range(source, &root, start, len, ctx, &mut bytes)?;
    ctx.preflight(&bytes)?;
    let m: Meta = serde_cbor::from_slice(&bytes)?;
    compare(ctx, &m, &bytes)?;
    if m.version != 2
        || m.family != f.tag()
        || m.page != page
        || page >= h.6
        || m.rows.is_empty()
        || m.rows.len() > 32
        || m.prev
            .into_iter()
            .chain(m.next)
            .any(|id| id == page || id >= h.6)
        || (m.prev.is_none()) != (h.2 == Some(page))
        || (m.next.is_none()) != (h.3 == Some(page))
        || (m.prev.is_some() && m.prev == m.next)
    {
        return Err(bad("queue page identity/links"));
    }
    let (mut offset, mut mask, mut prior) = (0u64, 0u32, None);
    for r in &m.rows {
        if r.slot >= 32
            || r.len == 0
            || r.offset != offset
            || r.sequence >= h.7
            || prior.is_some_and(|(slot, seq)| r.slot <= slot || r.sequence <= seq)
        {
            return Err(bad("queue slots/order/range"));
        }
        mask |= 1u32 << r.slot;
        offset = offset
            .checked_add(r.len)
            .ok_or_else(|| bad("queue length overflow"))?;
        prior = Some((r.slot, r.sequence));
    }
    if mask != m.mask || offset != m.payload_len {
        return Err(bad("queue mask/payload"));
    }
    let end = start
        .checked_add(len)
        .ok_or_else(|| bad("queue offset overflow"))?;
    let left = root
        .0
        .logical_len
        .checked_sub(end)
        .ok_or_else(|| bad("queue short body"))?;
    let mut b = Vec::with_capacity(9);
    reader::range(source, &root, end, left.min(9), ctx, &mut b)?;
    let (body, n) = parse_argument(&b, 2)?;
    let payload = end
        .checked_add(n as u64)
        .ok_or_else(|| bad("queue offset overflow"))?;
    if body != offset || payload.checked_add(body) != Some(root.0.logical_len) {
        return Err(bad("queue exact length"));
    }
    Ok(charge.retain(ControlQueuePage {
        scope,
        domain: h.8,
        root,
        payload,
        meta: m,
    }))
}
impl<R: MerkleNodeReader + ValueNodeReader + Send + Sync> SnapshotView<R> {
    pub fn control_queue_info<C: FnMut() -> bool>(
        &self,
        f: ControlFamilyV1,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ControlQueueInfo> {
        ctx.run(|ctx| {
            ctx.operation()?;
            let _phase = ctx.memory.reserve(PHASE_BYTES, MemoryClass::Ordinary)?;
            let id = reader::lookup(
                self.roots().state_root(f.namespace()),
                self.source(),
                &key(f, None),
                ctx,
            )?
            .ok_or_else(|| bad("missing queue head"))?;
            Ok(info(&decode_head(self.source(), &id, f, ctx)?))
        })
    }
    pub fn read_control_queue_page<C: FnMut() -> bool>(
        &self,
        f: ControlFamilyV1,
        page: u64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReservedValue<ControlQueuePage>> {
        ctx.run(|ctx| {
            ctx.operation()?;
            let _phase = ctx.memory.reserve(PHASE_BYTES, MemoryClass::Ordinary)?;
            let ns = self.roots().state_root(f.namespace());
            let id = reader::lookup(ns, self.source(), &key(f, None), ctx)?
                .ok_or_else(|| bad("missing queue head"))?;
            let h = decode_head(self.source(), &id, f, ctx)?;
            let id = reader::lookup(ns, self.source(), &key(f, Some(page)), ctx)?
                .ok_or_else(|| bad("missing queue page"))?;
            load(
                self.source(),
                &id,
                ctx.root_digest(self.roots())?,
                f,
                page,
                &h,
                ctx,
            )
        })
    }
    pub fn stream_control_queue_record<C: FnMut() -> bool>(
        &self,
        page: &ReservedValue<ControlQueuePage>,
        locator: &ControlQueueLocator,
        ctx: &mut ControlPageContext<'_, C>,
        out: &mut impl Write,
    ) -> Result<ControlRecordDataCompletion> {
        ctx.run(|ctx| {
            ctx.operation()?;
            if self.source().allocation_class() != Some(MemoryClass::Ordinary)
                || !self
                    .source()
                    .allocation_budget()
                    .is_some_and(|m| m.same_pool(ctx.memory))
            {
                return Err(bad("queue source pool/class"));
            }
            if !page.uses_budget(ctx.memory)
                || page.scope != ctx.root_digest(self.roots())?
                || locator.scope != page.domain
            {
                return Err(bad("queue record owner"));
            }
            let row = page
                .meta
                .rows
                .iter()
                .find(|r| {
                    r.slot == locator.slot
                        && r.sequence == locator.sequence
                        && r.hash == locator.hash
                })
                .ok_or_else(|| bad("queue locator"))?;
            if locator.page != page.meta.page || locator.family.tag() != page.meta.family {
                return Err(bad("queue locator family/page"));
            }
            let mut hash = Hashing::new(Some(out));
            reader::range(
                self.source(),
                &page.root,
                page.payload + row.offset,
                row.len,
                ctx,
                &mut hash,
            )?;
            if hash.bytes != row.len || hash.hash.finalize().as_bytes() != &row.hash {
                return Err(bad("queue original hash"));
            }
            Ok(ControlRecordDataCompletion {
                bytes: row.len,
                hash: row.hash,
            })
        })
    }
}
#[path = "control_queue_bootstrap.rs"]
mod bootstrap;
#[path = "control_queue_edit.rs"]
mod edit;
#[path = "control_queue_write.rs"]
mod write;
pub use bootstrap::{ControlQueueInput, bootstrap_control_queue};
pub use edit::{ControlQueueEdit, edit_control_queue};

/// Finite metadata-chain walk. This is not a World/dispatch qualification.
pub struct ControlQueueCursor {
    memory: MemoryBudget,
    _charge: MemoryReservation,
    scope: [u8; 32],
    family: ControlFamilyV1,
    head: Head,
    next: Option<u64>,
    last: Option<u64>,
    last_sequence: Option<u64>,
    pages: u64,
    records: u64,
    failed: bool,
}
impl<R: MerkleNodeReader + ValueNodeReader + Send + Sync> SnapshotView<R> {
    pub fn open_control_queue<C: FnMut() -> bool>(
        &self,
        f: ControlFamilyV1,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ControlQueueCursor> {
        ctx.run(|ctx| {
            ctx.operation()?;
            let retained = ctx.memory.reserve(1024, MemoryClass::Ordinary)?;
            let _phase = ctx.memory.reserve(PHASE_BYTES, MemoryClass::Ordinary)?;
            let id = reader::lookup(
                self.roots().state_root(f.namespace()),
                self.source(),
                &key(f, None),
                ctx,
            )?
            .ok_or_else(|| bad("missing queue head"))?;
            let head = decode_head(self.source(), &id, f, ctx)?;
            Ok(ControlQueueCursor {
                memory: ctx.memory.clone(),
                _charge: retained,
                scope: ctx.root_digest(self.roots())?,
                family: f,
                head,
                next: head.2,
                last: None,
                last_sequence: None,
                pages: 0,
                records: 0,
                failed: false,
            })
        })
    }
    pub fn next_control_queue_page<C: FnMut() -> bool>(
        &self,
        cursor: &mut ControlQueueCursor,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<ReservedValue<ControlQueuePage>>> {
        let failed = cursor.failed;
        cursor.failed = true;
        let result = ctx.run(|ctx| {
            if failed {
                return Err(bad("queue cursor failed"));
            }
            ctx.operation()?;
            if !cursor.memory.same_pool(ctx.memory)
                || cursor.scope != ctx.root_digest(self.roots())?
            {
                return Err(bad("queue cursor owner"));
            }
            let Some(page) = cursor.next else {
                if cursor.pages != cursor.head.5
                    || cursor.records != cursor.head.4
                    || cursor.last != cursor.head.3
                {
                    return Err(bad("queue chain totals"));
                }
                return Ok(None);
            };
            if cursor.pages >= cursor.head.5 {
                return Err(bad("queue cycle/page count"));
            }
            let _phase = ctx.memory.reserve(PHASE_BYTES, MemoryClass::Ordinary)?;
            let id = reader::lookup(
                self.roots().state_root(cursor.family.namespace()),
                self.source(),
                &key(cursor.family, Some(page)),
                ctx,
            )?
            .ok_or_else(|| bad("missing queue chain page"))?;
            let value = load(
                self.source(),
                &id,
                cursor.scope,
                cursor.family,
                page,
                &cursor.head,
                ctx,
            )?;
            if value.meta.prev != cursor.last
                || cursor
                    .last_sequence
                    .is_some_and(|n| n >= value.meta.rows[0].sequence)
            {
                return Err(bad("queue chain order/links"));
            }
            cursor.pages += 1;
            cursor.records = cursor
                .records
                .checked_add(value.meta.rows.len() as u64)
                .ok_or_else(|| bad("queue chain count overflow"))?;
            cursor.last = Some(page);
            cursor.last_sequence = value.meta.rows.last().map(|r| r.sequence);
            cursor.next = value.meta.next;
            Ok(Some(value))
        });
        if result.is_ok() {
            cursor.failed = false
        }
        result
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "control_queue_tests.rs"]
mod tests;

#[path = "indexed_actions.rs"]
mod indexed_actions;
pub use indexed_actions::*;
#[path = "effects_order.rs"]
mod effects_order;

pub use effects_order::{
    CommandAuthorizationOverlay, EffectBootstrapView, EffectOwnerMetadata, IndexedEffectSnapshot,
    MixedCommandAuthorizationOverlay, ReceiptClosure, StageS1AuthorizationOverlay,
    bootstrap_indexed_effects, indexed_command_authorization_root,
    indexed_effect_authorization_root, indexed_mixed_authorization_root,
    indexed_stage_s1_authorization_root,
};

pub use effects_order::{
    EffectAppendResult, EffectDispatchResult, append_indexed_effect, dispatch_indexed_effect_front,
    read_effect_owner_metadata, write_effect_owner_metadata,
};

pub use effects_order::read_indexed_effect_original;
pub use effects_order::{
    read_indexed_effect_receipt_link, remove_indexed_effect_original,
    remove_indexed_effect_receipt_link, remove_indexed_effect_receipt_state,
};

pub use effects_order::contains_indexed_effect_reference;
pub use effects_order::finalize_indexed_command_effects;
