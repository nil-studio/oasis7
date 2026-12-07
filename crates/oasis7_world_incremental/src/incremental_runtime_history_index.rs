//! Runtime ordered original locators and bounded hot windows. Structural only.
use crate::{
    incremental_field_member::*,
    incremental_field_presence::*,
    incremental_field_read::WorldFieldReadContextV1,
    incremental_projection::{FieldDescriptor, FieldDestination, FieldOwner, FieldShape},
    incremental_record_tree as tree,
    incremental_runtime_history_manifest::*,
    incremental_world_field_key::{WorldFieldKeyV1, WorldFieldRecordKindV1},
};
use oasis7_formal_protocol::{
    incremental_material::FactLocationV1,
    incremental_state::{MerkleNodeReader, StateNamespaceV1, StatePageWriter, StateRootV1},
    incremental_value::{ValueNodeReader, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
const LABELS: tree::RecordTreeLabelsV1 = tree::RecordTreeLabelsV1 {
    read: "Runtime History index read",
    pending: "Runtime History pending",
    tree: "Runtime History tree",
    digest: "Runtime History digest",
    read_allowance: "Runtime History read allowance",
    admission: "Runtime History source charge",
    bound: "Runtime History bound",
    producer_pool: "Runtime History producer pool",
    page: "Runtime History page",
    write_allowance: "Runtime History write allowance",
};
fn invalid() -> ValueTreeError {
    ValueTreeError::Invalid("Runtime History index")
}
fn descriptor(lane: RuntimeHistoryLaneV1) -> FieldDescriptor {
    FieldDescriptor {
        owner: FieldOwner::Runtime,
        name: lane.name(),
        destination: FieldDestination::State(StateNamespaceV1::Artifacts),
        shape: FieldShape::ByteMap,
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimeHistoryIndexRowV1 {
    pub location: FactLocationV1,
    pub encoded_bytes: u64,
}
impl RuntimeHistoryIndexRowV1 {
    fn bytes(self) -> [u8; 56] {
        let mut out = [0; 56];
        out[..32].copy_from_slice(&self.location.original);
        out[32..40].copy_from_slice(&self.encoded_bytes.to_be_bytes());
        out[40..48].copy_from_slice(&self.location.height.to_be_bytes());
        out[48..56].copy_from_slice(&self.location.ordinal.to_be_bytes());
        out
    }
    fn decode(b: [u8; 56]) -> Result<Self, ValueTreeError> {
        let result = Self {
            location: FactLocationV1 {
                original: b[..32].try_into().map_err(|_| invalid())?,
                height: u64::from_be_bytes(b[40..48].try_into().map_err(|_| invalid())?),
                ordinal: u64::from_be_bytes(b[48..56].try_into().map_err(|_| invalid())?),
            },
            encoded_bytes: u64::from_be_bytes(b[32..40].try_into().map_err(|_| invalid())?),
        };
        if result.encoded_bytes == 0 {
            return Err(invalid());
        }
        Ok(result)
    }
}
pub struct RuntimeHistoryIndexWorkV1 {
    pub cells_remaining: u64,
    pub max_pending_node_bytes: usize,
}
impl RuntimeHistoryIndexWorkV1 {
    fn step(&mut self) -> Result<(), ValueTreeError> {
        self.cells_remaining =
            self.cells_remaining
                .checked_sub(1)
                .ok_or(ValueTreeError::ResourceLimited(
                    "Runtime History index cells",
                ))?;
        Ok(())
    }
    fn policy(&self) -> tree::RecordTreeWritePolicyV1 {
        tree::RecordTreeWritePolicyV1 {
            max_pending_node_bytes: self.max_pending_node_bytes,
            labels: LABELS,
        }
    }
}
pub struct RuntimeHistoryIndexQualificationV1 {
    lane: RuntimeHistoryLaneV1,
    window: RuntimeHistoryWindowV1,
    class: MemoryClass,
    lineage: Option<(StateRootV1, u64)>,
}
impl RuntimeHistoryIndexQualificationV1 {
    pub fn lineage(&self) -> Option<(&StateRootV1, u64)> {
        self.lineage.as_ref().map(|(r, n)| (r, *n))
    }
    pub fn lane(&self) -> RuntimeHistoryLaneV1 {
        self.lane
    }
    pub fn window(&self) -> &RuntimeHistoryWindowV1 {
        &self.window
    }
    pub fn allocation_class(&self) -> MemoryClass {
        self.class
    }
}
const CARRIER: usize = std::mem::size_of::<RuntimeHistoryIndexQualificationV1>() + 512;
fn poll<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    ctx: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
) -> Result<(), ValueTreeError> {
    ctx.check()?;
    if let Some(e) = (ctx.take_state_error)() {
        return Err(e);
    }
    Ok(())
}
/// Point IO authenticates one fixed locator but does not establish provenance.
pub fn read_runtime_history_index_point_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    lane: RuntimeHistoryLaneV1,
    window: &RuntimeHistoryWindowV1,
    ordinal: u64,
    ctx: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    work: &mut RuntimeHistoryIndexWorkV1,
) -> Result<RuntimeHistoryIndexRowV1, ValueTreeError> {
    poll(ctx)?;
    window.validate()?;
    if ordinal >= window.total {
        return Err(invalid());
    }
    work.step()?;
    let _phase = ctx.values.memory.reserve(8192, ctx.values.class)?;
    let mut records = ctx.records();
    let (key, semantic) = records.key(descriptor(lane), WorldFieldRecordKindV1::Bytes, &ordinal)?;
    let id = tree::lookup(&window.root, &key, &mut records, LABELS)?.ok_or_else(invalid)?;
    let mut bytes = [0; 56];
    let info = read_member_record_profile_v1(
        &id,
        &key,
        &mut *records.values,
        MemberReadProfileV1 {
            codec: MemberPayloadCodecV1::Bytes,
            semantic_bytes: semantic,
            limits: MemberRecordLimitsV1 {
                semantic_bytes: records.semantic_bytes,
                payload_bytes: 56,
                record_bytes: records.record_bytes,
            },
        },
        &mut std::io::sink(),
        &mut &mut bytes[..],
        &mut *records.cancelled,
    )?;
    if info.payload_bytes != 56 {
        return Err(invalid());
    }
    let result = RuntimeHistoryIndexRowV1::decode(bytes)?;
    poll(ctx)?;
    Ok(result)
}
/// Full structural bootstrap. This deliberately does not mint original source
/// evidence from an observer callback. Candidate fact/type validation is separate.
pub fn qualify_runtime_history_index_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    lane: RuntimeHistoryLaneV1,
    window: &RuntimeHistoryWindowV1,
    ctx: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    work: &mut RuntimeHistoryIndexWorkV1,
) -> Result<ReservedValue<RuntimeHistoryIndexQualificationV1>, ValueTreeError> {
    poll(ctx)?;
    window.validate()?;
    let charge = ctx.values.memory.reserve(CARRIER, ctx.values.class)?;
    {
        let mut records = ctx.records();
        work.step()?;
        let key = WorldFieldKeyV1::new(descriptor(lane), WorldFieldRecordKindV1::Metadata, None)
            .map_err(ValueTreeError::Invalid)?;
        let id = tree::lookup(&window.root, &key, &mut records, LABELS)?.ok_or_else(invalid)?;
        records.presence(&id, &key, 0)?;
        work.step()?;
        let (key, semantic) = records.key(descriptor(lane), WorldFieldRecordKindV1::Entry, &())?;
        let id = tree::lookup(&window.root, &key, &mut records, LABELS)?.ok_or_else(invalid)?;
        if records.unsigned(&id, &key, semantic)? != window.total {
            return Err(invalid());
        }
    }
    for ordinal in 0..window.total {
        read_runtime_history_index_point_v1(lane, window, ordinal, ctx, work)?;
    }
    {
        let mut records = ctx.records();
        let mut cursor =
            crate::incremental_json_records::cursor::Cursor::new(&window.root, &mut records)?;
        while cursor.next(&mut records)?.is_some() {
            work.step()?;
        }
    }
    poll(ctx)?;
    Ok(charge.retain(RuntimeHistoryIndexQualificationV1 {
        lane,
        window: window.clone(),
        class: ctx.values.class,
        lineage: None,
    }))
}
/// An authenticated physical point read tied to the qualified lane and window.
/// This carrier is structural only: a locator is not an accepted source or
/// proof that its referenced original has the correct type or contents.
pub struct RuntimeHistoryIndexPointV1 {
    lane: RuntimeHistoryLaneV1,
    root: StateRootV1,
    ordinal: u64,
    row: RuntimeHistoryIndexRowV1,
    class: MemoryClass,
}
impl RuntimeHistoryIndexPointV1 {
    pub fn lane(&self) -> RuntimeHistoryLaneV1 {
        self.lane
    }
    pub fn root(&self) -> &StateRootV1 {
        &self.root
    }
    pub fn ordinal(&self) -> u64 {
        self.ordinal
    }
    pub fn row(&self) -> RuntimeHistoryIndexRowV1 {
        self.row
    }
    pub fn allocation_class(&self) -> MemoryClass {
        self.class
    }
}
const POINT_CARRIER: usize = std::mem::size_of::<RuntimeHistoryIndexPointV1>() + 256;

/// Read the real original locator through the authenticated qualified root,
/// not a caller-provided root or a copied public index row. The selected
/// window bounds the ordinal even though its underlying root is immutable.
/// The result grants no fact, GEN, Accepted or Runtime execution authority.
pub fn read_qualified_runtime_history_index_point_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    source: &ReservedValue<RuntimeHistoryIndexQualificationV1>,
    ordinal: u64,
    ctx: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    work: &mut RuntimeHistoryIndexWorkV1,
) -> Result<ReservedValue<RuntimeHistoryIndexPointV1>, ValueTreeError> {
    poll(ctx)?;
    if !source.uses_budget(ctx.values.memory)
        || source.reserved_bytes() < CARRIER
        || source.class != ctx.values.class
        || ctx.root != &source.window.root
        || ordinal < source.window.start
        || ordinal >= source.window.end()?
    {
        return Err(invalid());
    }
    let fee = ctx.values.memory.reserve(POINT_CARRIER, source.class)?;
    let row = read_runtime_history_index_point_v1(source.lane, &source.window, ordinal, ctx, work)?;
    poll(ctx)?;
    Ok(fee.retain(RuntimeHistoryIndexPointV1 {
        lane: source.lane,
        root: source.window.root.clone(),
        ordinal,
        row,
        class: source.class,
    }))
}

/// The window may evict a prefix or truncate a suffix without editing any old
/// page. A later append requires its end to reach the immutable accumulated tail;
/// rollback-and-append instead starts from the authenticated prefix branch root.
pub fn select_runtime_history_window_v1(
    source: &ReservedValue<RuntimeHistoryIndexQualificationV1>,
    start: u64,
    count: u64,
    memory: &MemoryBudget,
    mut cancelled: impl FnMut() -> bool,
) -> Result<ReservedValue<RuntimeHistoryIndexQualificationV1>, ValueTreeError> {
    if cancelled() {
        return Err(ValueTreeError::Cancelled);
    }
    if source.class != MemoryClass::Ordinary
        || !source.uses_budget(memory)
        || source.reserved_bytes() < CARRIER
    {
        return Err(invalid());
    }
    let charge = memory.reserve(CARRIER, MemoryClass::Ordinary)?;
    let mut window = source.window.clone();
    window.start = start;
    window.count = count;
    window.validate()?;
    if start < source.window.start || window.end()? > source.window.end()? {
        return Err(invalid());
    }
    if cancelled() {
        return Err(ValueTreeError::Cancelled);
    }
    Ok(charge.retain(RuntimeHistoryIndexQualificationV1 {
        lane: source.lane,
        window,
        class: MemoryClass::Ordinary,
        lineage: source.lineage.clone(),
    }))
}
pub fn readmit_runtime_history_index_ordinary_v1(
    source: &ReservedValue<RuntimeHistoryIndexQualificationV1>,
    expected: &RuntimeHistoryWindowV1,
    memory: &MemoryBudget,
    mut cancelled: impl FnMut() -> bool,
) -> Result<ReservedValue<RuntimeHistoryIndexQualificationV1>, ValueTreeError> {
    if cancelled() {
        return Err(ValueTreeError::Cancelled);
    }
    if source.class != MemoryClass::Recovery
        || !source.uses_budget(memory)
        || source.reserved_bytes() < CARRIER
        || &source.window != expected
    {
        return Err(invalid());
    }
    expected.validate()?;
    let charge = memory.reserve(CARRIER, MemoryClass::Ordinary)?;
    let window = source.window.clone();
    if cancelled() {
        return Err(ValueTreeError::Cancelled);
    }
    Ok(charge.retain(RuntimeHistoryIndexQualificationV1 {
        lane: source.lane,
        window,
        class: MemoryClass::Ordinary,
        lineage: source.lineage.clone(),
    }))
}
/// Explicit new GEN builds the two control leaves plus streamed original rows.
pub fn prepare_runtime_history_index_v1<
    W: StatePageWriter + ValueNodeReader,
    C: FnMut() -> bool,
    I: IntoIterator<Item = Result<RuntimeHistoryIndexRowV1, ValueTreeError>>,
>(
    lane: RuntimeHistoryLaneV1,
    count: u64,
    rows: I,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
    work: &mut RuntimeHistoryIndexWorkV1,
) -> Result<StateRootV1, MemberRecordError> {
    if (ctx.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    count.checked_add(2).ok_or_else(invalid)?;
    let _phase = ctx
        .memory
        .reserve(16384, MemoryClass::Ordinary)
        .map_err(ValueTreeError::Memory)?;
    let mut root = StateRootV1::empty(StateNamespaceV1::Artifacts).map_err(|_| invalid())?;
    work.step()?;
    let meta = write_field_metadata_v1(
        descriptor(lane),
        &mut PresenceRecordWriteContext {
            sink: &mut *ctx.sink,
            memory: ctx.memory,
            io: &mut *ctx.io,
            key_work: &mut *ctx.key_work,
            limits: PresenceRecordLimitsV1 {
                semantic_bytes: ctx.limits.semantic_bytes,
                record_bytes: ctx.limits.record_bytes,
            },
            cancelled: &mut ctx.cancelled,
        },
    )?;
    root = tree::append(root, &meta.field_key, meta.value_root, ctx, work.policy())?;
    work.step()?;
    let control = write_member_record_v1(
        descriptor(lane),
        WorldFieldRecordKindV1::Entry,
        &(),
        MemberPayloadRefV1::U64(count),
        ctx,
    )?;
    root = tree::append(
        root,
        &control.field_key,
        control.value_root,
        ctx,
        work.policy(),
    )?;
    let mut emitted = 0;
    for row in rows {
        if (ctx.cancelled)() {
            return Err(ValueTreeError::Cancelled.into());
        }
        work.step()?;
        if emitted >= count {
            return Err(invalid().into());
        }
        let row = row?;
        if row.encoded_bytes == 0 {
            return Err(invalid().into());
        }
        let bytes = row.bytes();
        let record = write_member_record_v1(
            descriptor(lane),
            WorldFieldRecordKindV1::Bytes,
            &emitted,
            MemberPayloadRefV1::Bytes(&bytes),
            ctx,
        )?;
        root = tree::append(
            root,
            &record.field_key,
            record.value_root,
            ctx,
            work.policy(),
        )?;
        emitted += 1;
    }
    if emitted != count {
        return Err(invalid().into());
    }
    if (ctx.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    Ok(root)
}

/// Append one original locator to the authenticated dense index without
/// reading or copying older rows. The returned qualification is structural:
/// it does not assert accepted-source provenance or durable promotion.
/// Callers must stage this producer in their existing transaction/commit scope.
pub fn prepare_runtime_history_index_append_v1<M, R, E, C, W, CW>(
    parent: &ReservedValue<RuntimeHistoryIndexQualificationV1>,
    row: RuntimeHistoryIndexRowV1,
    read: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    work: &mut RuntimeHistoryIndexWorkV1,
) -> Result<ReservedValue<RuntimeHistoryIndexQualificationV1>, MemberRecordError>
where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: StatePageWriter,
    CW: FnMut() -> bool,
{
    poll(read)?;
    if read.values.class != MemoryClass::Ordinary
        || parent.class != MemoryClass::Ordinary
        || !write.memory.same_pool(read.values.memory)
        || !parent.uses_budget(read.values.memory)
        || parent.reserved_bytes() < CARRIER
        || read.root != &parent.window.root
        || parent.window.end()? != parent.window.total
        || row.encoded_bytes == 0
    {
        return Err(invalid().into());
    }
    parent.window.validate()?;
    let next = parent
        .window
        .total
        .checked_add(1)
        .and_then(|count| count.checked_add(2).map(|_| count))
        .ok_or_else(invalid)?;
    let retained = write
        .memory
        .reserve(CARRIER, MemoryClass::Ordinary)
        .map_err(ValueTreeError::Memory)?;
    if (read.cancelled)() || (write.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    let (count_key, old_count) = {
        let mut records = read.records();
        work.step()?;
        let (key, semantic) =
            records.key(descriptor(parent.lane), WorldFieldRecordKindV1::Entry, &())?;
        let id =
            tree::lookup(&parent.window.root, &key, &mut records, LABELS)?.ok_or_else(invalid)?;
        if records.unsigned(&id, &key, semantic)? != parent.window.total {
            return Err(invalid().into());
        }
        work.step()?;
        let (tail, _) = records.key(
            descriptor(parent.lane),
            WorldFieldRecordKindV1::Bytes,
            &parent.window.total,
        )?;
        if tree::lookup(&parent.window.root, &tail, &mut records, LABELS)?.is_some() {
            return Err(invalid().into());
        }
        (key, id)
    };
    work.step()?;
    let bytes = row.bytes();
    let tail = write_member_record_v1(
        descriptor(parent.lane),
        WorldFieldRecordKindV1::Bytes,
        &parent.window.total,
        MemberPayloadRefV1::Bytes(&bytes),
        write,
    )?;
    let root = tree::edit(
        parent.window.root.clone(),
        &tail.field_key,
        (None, Some(tail.value_root)),
        &mut read.values,
        write,
        &mut read.cancelled,
        work.policy(),
    )?;
    work.step()?;
    let count = write_member_record_v1(
        descriptor(parent.lane),
        WorldFieldRecordKindV1::Entry,
        &(),
        MemberPayloadRefV1::U64(next),
        write,
    )?;
    let root = tree::edit(
        root,
        &count_key,
        (Some(old_count), Some(count.value_root)),
        &mut read.values,
        write,
        &mut read.cancelled,
        work.policy(),
    )?;
    if root.leaf_count != next + 2 {
        return Err(invalid().into());
    }
    if (read.cancelled)() || (write.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    let mut window = parent.window.clone();
    window.root = root;
    window.total = next;
    window.count = window.count.checked_add(1).ok_or_else(invalid)?;
    window.validate()?;
    Ok(retained.retain(RuntimeHistoryIndexQualificationV1 {
        lane: parent.lane,
        window,
        class: MemoryClass::Ordinary,
        lineage: parent.lineage.clone(),
    }))
}

#[path = "incremental_runtime_history_domain_original.rs"]
mod domain_original;
pub use domain_original::{
    RuntimeJournalDomainOriginalV1, bind_runtime_journal_domain_original_v1,
};

#[cfg(test)]
#[path = "incremental_runtime_history_index_tests.rs"]
mod tests;
