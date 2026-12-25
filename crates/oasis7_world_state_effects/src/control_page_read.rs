use super::*;
use crate::snapshot_view::SnapshotView;
use oasis7_formal_protocol::incremental_state::{
    PaidStateDeltaV1, StateDataWorkspaceV1, StateRootV1,
};

/// Retained range index bound to one complete SnapshotView root digest.
/// This verifies metadata, not all original payloads or any execution authority.
pub struct ControlPageData {
    snapshot: [u8; 32],
    root: ValueRootV1,
    payload: u64,
    metadata: Metadata,
}
impl ControlPageData {
    pub fn record_count(&self) -> usize {
        self.metadata.rows.len()
    }
}
/// Selected original byte integrity only; not decoded Action, authorization or a commit.
pub struct ControlRecordDataCompletion {
    pub(super) bytes: u64,
    pub(super) hash: [u8; 32],
}
impl ControlRecordDataCompletion {
    pub fn byte_len(&self) -> u64 {
        self.bytes
    }
    pub fn blake3(&self) -> [u8; 32] {
        self.hash
    }
}

struct Metered<'a, 'b, R, C> {
    source: &'a R,
    io: RefCell<&'b mut ValueIoBudget>,
    cancelled: &'a RefCell<C>,
    error: RefCell<Option<ControlPageError>>,
}
impl<R: MerkleNodeReader, C: FnMut() -> bool> MerkleNodeReader for Metered<'_, '_, R, C> {
    type Node = R::Node;
    fn allocation_budget(&self) -> Option<&MemoryBudget> {
        self.source.allocation_budget()
    }
    fn allocation_class(&self) -> Option<MemoryClass> {
        self.source.allocation_class()
    }
    fn read_node(&self, id: &str, max: usize) -> std::result::Result<Option<Self::Node>, String> {
        let result = (|| {
            if (self.cancelled.borrow_mut())() {
                return Err(ValueTreeError::Cancelled.into());
            }
            let mut io = self.io.borrow_mut();
            io.nodes_remaining = io
                .nodes_remaining
                .checked_sub(1)
                .ok_or(ValueTreeError::ResourceLimited("state nodes"))?;
            io.read_bytes_remaining = io
                .read_bytes_remaining
                .checked_sub(max as u64)
                .ok_or(ValueTreeError::ResourceLimited("state bytes"))?;
            drop(io);
            let result = self
                .source
                .read_node(id, max)
                .map_err(ControlPageError::State)?;
            if (self.cancelled.borrow_mut())() {
                return Err(ValueTreeError::Cancelled.into());
            }
            Ok(result)
        })();
        result.map_err(|e| {
            let mut error = self.error.borrow_mut();
            if error.is_none() {
                *error = Some(e);
            }
            "control state read failed".into()
        })
    }
}
type StateWork<'a> = dyn FnMut(u64, u64) -> std::result::Result<(), ExecutionError> + 'a;
fn state_operation<R: MerkleNodeReader, C: FnMut() -> bool, T>(
    source: &R,
    ctx: &mut ControlPageContext<'_, C>,
    run: impl FnOnce(
        &mut StateDataWorkspaceV1,
        &Metered<'_, '_, R, C>,
        &mut StateWork<'_>,
    ) -> std::result::Result<T, ExecutionError>,
) -> Result<T> {
    ctx.run(|ctx| {
        if source.allocation_class() != Some(MemoryClass::Ordinary)
            || !source
                .allocation_budget()
                .is_some_and(|m| m.same_pool(ctx.0.memory))
        {
            return Err(ControlPageError::Invalid("snapshot source pool/class"));
        }
        if ctx.0.state_data.is_none() {
            let memory = ctx.0.memory.clone();
            let mut cause = None;
            let result =
                StateDataWorkspaceV1::new(&memory, MemoryClass::Ordinary, &mut |visits, bytes| {
                    ctx.charge_work(visits, bytes).map_err(|error| {
                        if cause.is_none() {
                            cause = Some(error);
                        }
                        ExecutionError::Aborted
                    })
                });
            if let Some(error) = cause {
                return Err(error);
            }
            ctx.0.state_data = Some(result?);
        }
        let mut counter = ctx.0.work.take().ok_or(ControlPageError::Poisoned)?;
        let mut cause = None;
        let metered = Metered {
            source,
            io: RefCell::new(&mut *ctx.0.io),
            cancelled: &ctx.0.cancelled,
            error: RefCell::new(None),
        };
        let workspace = ctx
            .0
            .state_data
            .as_mut()
            .ok_or(ControlPageError::Poisoned)?;
        let result = run(workspace, &metered, &mut |visits, bytes| {
            let result = (|| {
                if (ctx.0.cancelled.borrow_mut())() {
                    return Err(ValueTreeError::Cancelled.into());
                }
                ControlPageContext::<C>::debit_work(&mut counter, visits, bytes, 0)?;
                if (ctx.0.cancelled.borrow_mut())() {
                    return Err(ValueTreeError::Cancelled.into());
                }
                Ok(())
            })();
            result.map_err(|error| {
                if cause.is_none() {
                    cause = Some(error);
                }
                ExecutionError::Aborted
            })
        });
        let source_error = metered.error.into_inner();
        ctx.0.work = Some(counter);
        if let Some(error) = source_error {
            return Err(error);
        }
        if let Some(error) = cause {
            return Err(error);
        }
        result.map_err(ControlPageError::Execution)
    })
}
pub(super) fn lookup<R: MerkleNodeReader, C: FnMut() -> bool>(
    root: &StateRootV1,
    source: &R,
    key: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<[u8; 32]>> {
    state_operation(source, ctx, |workspace, source, work| {
        workspace.get(root, key, source, work)
    })
}
pub(super) fn root<R: ValueNodeReader, C: FnMut() -> bool>(
    source: &R,
    id: &[u8; 32],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ValueRootV1> {
    ctx.check()?;
    Ok(
        oasis7_formal_protocol::incremental_value::ValueReadContext {
            source,
            memory: ctx.0.memory,
            class: MemoryClass::Ordinary,
            io: &mut *ctx.0.io,
        }
        .load_root(id)?,
    )
}
pub(super) fn range<R: ValueNodeReader, C: FnMut() -> bool>(
    source: &R,
    root: &ValueRootV1,
    start: u64,
    len: u64,
    ctx: &mut ControlPageContext<'_, C>,
    out: &mut impl Write,
) -> Result<()> {
    ctx.check()?;
    let n = oasis7_formal_protocol::incremental_value::ValueReadContext {
        source,
        memory: ctx.0.memory,
        class: MemoryClass::Ordinary,
        io: &mut *ctx.0.io,
    }
    .read_range(root, start, len, out, || (ctx.0.cancelled.borrow_mut())())?;
    if n != len {
        return Err(ControlPageError::Invalid("short control range"));
    }
    ctx.check()
}
pub(super) fn head<R: ValueNodeReader, C: FnMut() -> bool>(
    source: &R,
    id: &[u8; 32],
    family: ControlFamilyV1,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Head> {
    let root = root(source, id, ctx)?;
    if root.0.logical_len > 64 {
        return Err(ControlPageError::Invalid("head bound"));
    }
    let mut bytes = Vec::with_capacity(root.0.logical_len as usize);
    range(source, &root, 0, root.0.logical_len, ctx, &mut bytes)?;
    ctx.preflight(&bytes)?;
    let value: Head = serde_cbor::from_slice(&bytes)?;
    value.validate(family)?;
    compare(ctx, &value, &bytes)?;
    Ok(value)
}
impl<R: MerkleNodeReader + ValueNodeReader + Send + Sync> SnapshotView<R> {
    /// Read a complete closed metadata index under this immutable root set.
    pub fn read_control_page<C: FnMut() -> bool>(
        &self,
        family: ControlFamilyV1,
        index: u64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReservedValue<ControlPageData>> {
        ctx.run(|ctx| {
            ctx.operation()?;
            let _phase = ctx.0.memory.reserve(PHASE_BYTES, MemoryClass::Ordinary)?;
            let retained = ctx.0.memory.reserve(META_MAX, MemoryClass::Ordinary)?;
            let ns = self.roots().state_root(family.namespace());
            let head_id = lookup(ns, self.source(), &family.key(None), ctx)?
                .ok_or(ControlPageError::Invalid("missing control head"))?;
            let current = head(self.source(), &head_id, family, ctx)?;
            if index >= current.3 {
                return Err(ControlPageError::Invalid("page outside head"));
            }
            let id = lookup(ns, self.source(), &family.key(Some(index)), ctx)?
                .ok_or(ControlPageError::Invalid("missing current page"))?;
            let root = root(self.source(), &id, ctx)?;
            let mut prefix = Vec::with_capacity(10);
            range(
                self.source(),
                &root,
                0,
                root.0.logical_len.min(10),
                ctx,
                &mut prefix,
            )?;
            if prefix.first() != Some(&0x83) {
                return Err(ControlPageError::Invalid("control outer array"));
            }
            let (len, arg_len) = parse_argument(&prefix[1..], 0)?;
            if len == 0 || len > META_MAX as u64 {
                return Err(ControlPageError::Invalid("metadata bound"));
            }
            let start = 1 + arg_len as u64;
            let mut bytes = Vec::with_capacity(len as usize);
            range(self.source(), &root, start, len, ctx, &mut bytes)?;
            ctx.preflight(&bytes)?;
            let metadata: Metadata = serde_cbor::from_slice(&bytes)?;
            compare(ctx, &metadata, &bytes)?;
            let wanted = if index + 1 < current.3 {
                32
            } else {
                (current.2 - 1) % 32 + 1
            };
            if metadata.version != 1
                || metadata.family != family.tag()
                || metadata.page != index
                || metadata.rows.len() as u64 != wanted
            {
                return Err(ControlPageError::Invalid("control metadata address/count"));
            }
            let mut total = 0u64;
            for (slot, row) in metadata.rows.iter().enumerate() {
                if row.slot as usize != slot || row.offset != total || row.len == 0 {
                    return Err(ControlPageError::Invalid("control range layout"));
                }
                total = total
                    .checked_add(row.len)
                    .ok_or(ControlPageError::Invalid("range overflow"))?;
            }
            if metadata.payload_len != total {
                return Err(ControlPageError::Invalid("payload count"));
            }
            let end = start
                .checked_add(len)
                .ok_or(ControlPageError::Invalid("metadata overflow"))?;
            let left = root
                .0
                .logical_len
                .checked_sub(end)
                .ok_or(ControlPageError::Invalid("short body"))?;
            let mut header = Vec::with_capacity(9);
            range(self.source(), &root, end, left.min(9), ctx, &mut header)?;
            let (body, body_header) = parse_argument(&header, 2)?;
            let payload = end
                .checked_add(body_header as u64)
                .ok_or(ControlPageError::Invalid("body offset"))?;
            if body != total || payload.checked_add(body) != Some(root.0.logical_len) {
                return Err(ControlPageError::Invalid("exact control length"));
            }
            let digest = ctx.root_digest(self.roots())?;
            Ok(retained.retain(ControlPageData {
                snapshot: digest,
                root,
                payload,
                metadata,
            }))
        })
    }
    fn bound_control_row<'a, C: FnMut() -> bool>(
        &self,
        page: &'a ReservedValue<ControlPageData>,
        slot: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<&'a Row> {
        if !page.uses_budget(ctx.0.memory) || page.snapshot != ctx.root_digest(self.roots())? {
            return Err(ControlPageError::Invalid("record snapshot/pool"));
        }
        if self.source().allocation_class() != Some(MemoryClass::Ordinary)
            || !self
                .source()
                .allocation_budget()
                .is_some_and(|m| m.same_pool(ctx.0.memory))
        {
            return Err(ControlPageError::Invalid("record source pool/class"));
        }
        page.metadata
            .rows
            .get(slot)
            .ok_or(ControlPageError::Invalid("record slot"))
    }
    fn stream_bound_control_row<C: FnMut() -> bool>(
        &self,
        page: &ControlPageData,
        row: &Row,
        ctx: &mut ControlPageContext<'_, C>,
        out: &mut impl Write,
    ) -> Result<ControlRecordDataCompletion> {
        let start = page
            .payload
            .checked_add(row.offset)
            .ok_or(ControlPageError::Invalid("record offset"))?;
        let mut hash = Hashing::new(Some(out));
        range(self.source(), &page.root, start, row.len, ctx, &mut hash)?;
        if hash.bytes != row.len || hash.hash.finalize().as_bytes() != &row.hash {
            return Err(ControlPageError::Invalid("original bytes hash"));
        }
        Ok(ControlRecordDataCompletion {
            bytes: hash.bytes,
            hash: row.hash,
        })
    }

    /// Decode one Action original as DATA under the same immutable snapshot.
    /// This does not grant FIFO position, execution authority or a commit.
    pub fn read_action_original<C: FnMut() -> bool>(
        &self,
        page: &ReservedValue<ControlPageData>,
        slot: usize,
        max_original_bytes: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReservedValue<ActionEnvelope>> {
        ctx.run(|ctx| {
            action_reader::qualify_allocations()?;
            if page.metadata.family != ControlFamilyV1::PendingActions.tag() {
                return Err(ControlPageError::Invalid("Action original family"));
            }
            ctx.operation()?;
            let row = self.bound_control_row(page, slot, ctx)?;
            let len = usize::try_from(row.len)
                .map_err(|_| ControlPageError::Invalid("Action original length"))?;
            if len > max_original_bytes {
                return Err(ControlPageError::Invalid("Action original bound"));
            }
            let _raw_charge = ctx.0.memory.reserve(len, MemoryClass::Ordinary)?;
            let mut bytes = Vec::new();
            bytes
                .try_reserve_exact(len)
                .map_err(|_| ControlPageError::Invalid("Action original buffer"))?;
            let mut bounded = ExactOriginal {
                bytes: &mut bytes,
                limit: len,
            };
            self.stream_bound_control_row(page, row, ctx, &mut bounded)?;
            action_reader::decode(&bytes, ctx)
        })
    }

    /// Decode one Effect original as DATA under the same immutable snapshot.
    /// This grants neither dispatch authority nor a committed receipt.
    pub fn read_effect_original<C: FnMut() -> bool>(
        &self,
        page: &ReservedValue<ControlPageData>,
        slot: usize,
        max_original_bytes: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReservedValue<crate::effect::EffectIntent>> {
        ctx.run(|ctx| {
            action_reader::qualify_allocations()?;
            if page.metadata.family != ControlFamilyV1::PendingEffects.tag() {
                return Err(ControlPageError::Invalid("Effect original family"));
            }
            ctx.operation()?;
            let row = self.bound_control_row(page, slot, ctx)?;
            let len = usize::try_from(row.len)
                .map_err(|_| ControlPageError::Invalid("Effect original length"))?;
            if len > max_original_bytes {
                return Err(ControlPageError::Invalid("Effect original bound"));
            }
            let _raw_charge = ctx.0.memory.reserve(len, MemoryClass::Ordinary)?;
            let mut bytes = Vec::new();
            bytes
                .try_reserve_exact(len)
                .map_err(|_| ControlPageError::Invalid("Effect original buffer"))?;
            let mut bounded = ExactOriginal {
                bytes: &mut bytes,
                limit: len,
            };
            self.stream_bound_control_row(page, row, ctx, &mut bounded)?;
            Ok(action_reader::decode_effect_owned(&bytes, ctx, usize::MAX)?.retain())
        })
    }

    /// Stream one selected original. Every byte remains provisional until success.
    pub fn stream_control_record<C: FnMut() -> bool>(
        &self,
        page: &ReservedValue<ControlPageData>,
        slot: usize,
        ctx: &mut ControlPageContext<'_, C>,
        out: &mut impl Write,
    ) -> Result<ControlRecordDataCompletion> {
        ctx.run(|ctx| {
            ctx.operation()?;
            let row = self.bound_control_row(page, slot, ctx)?;
            self.stream_bound_control_row(page, row, ctx, out)
        })
    }
}

// A Value root is DATA only. The actual Effects tree owns its schema/identity
// association; these readers grant no family, FIFO or execution authority.
pub(super) fn read_effect_value_owned<R, C>(
    source: &R,
    id: &[u8; 32],
    ctx: &mut ControlPageContext<'_, C>,
    maximum: usize,
) -> Result<action_reader::PaidAction<crate::effect::EffectIntent>>
where
    R: ValueNodeReader,
    C: FnMut() -> bool,
{
    read_value_owned(source, id, ctx, maximum, action_reader::decode_effect_owned)
}
pub(super) fn read_link_value_owned<R, C>(
    source: &R,
    id: &[u8; 32],
    ctx: &mut ControlPageContext<'_, C>,
    maximum: usize,
) -> Result<action_reader::PaidAction<crate::capability_authorization::CapabilityEffectReceiptLink>>
where
    R: ValueNodeReader,
    C: FnMut() -> bool,
{
    read_value_owned(source, id, ctx, maximum, action_reader::decode_link_owned)
}
pub(super) type OriginalDecoder<C, T> =
    fn(&[u8], &mut ControlPageContext<'_, C>, usize) -> Result<action_reader::PaidAction<T>>;
fn read_value_owned<R, C, T>(
    source: &R,
    id: &[u8; 32],
    ctx: &mut ControlPageContext<'_, C>,
    maximum: usize,
    decode: OriginalDecoder<C, T>,
) -> Result<action_reader::PaidAction<T>>
where
    R: ValueNodeReader,
    C: FnMut() -> bool,
{
    ctx.run(|ctx| {
        action_reader::qualify_allocations()?;
        ctx.check()?;
        ctx.operation()?;
        let value = root(source, id, ctx)?;
        let len = usize::try_from(value.0.logical_len)
            .map_err(|_| ControlPageError::Invalid("original value length"))?;
        if len > maximum {
            return Err(ControlPageError::Invalid("original value bound"));
        }
        let _raw_charge = ctx.0.memory.reserve(len, MemoryClass::Ordinary)?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(len)
            .map_err(|_| ControlPageError::Invalid("original value buffer"))?;
        let mut bounded = ExactOriginal {
            bytes: &mut bytes,
            limit: len,
        };
        range(source, &value, 0, value.0.logical_len, ctx, &mut bounded)?;
        decode(&bytes, ctx, maximum)
    })
}

pub(super) fn build_state_delta<R: MerkleNodeReader, C: FnMut() -> bool>(
    source: &R,
    before: StateRootV1,
    writes: Vec<oasis7_formal_protocol::incremental_state::StateWriteV1>,
    pending: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PaidStateDeltaV1> {
    state_operation(source, ctx, |workspace, source, work| {
        workspace.build_delta(before, writes, source, pending, work)
    })
}

// A malformed source cannot grow the pre-admitted original buffer before the
// stream hash/length rejection. The existing Value reader also checks ranges.
pub(super) struct ExactOriginal<'a> {
    pub(super) bytes: &'a mut Vec<u8>,
    pub(super) limit: usize,
}
impl Write for ExactOriginal<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit.saturating_sub(self.bytes.len()) {
            return Err(io::Error::other("Action original exceeds admitted buffer"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
