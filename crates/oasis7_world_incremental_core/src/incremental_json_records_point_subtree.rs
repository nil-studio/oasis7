//! Subtree qualification and whole-node/container member edit operations for authenticated JSON records.

use super::*;

/// Whole-node replacement is explicit; member edits never compare a whole DTO.
#[derive(Clone, Copy)]
pub enum JsonSubtreeEditV1<'a> {
    ObjectMember {
        name: &'a str,
        expected: Option<&'a StateRootV1>,
        after: Option<&'a serde_json::Value>,
    },
    Append {
        expected_len: u64,
        values: &'a [serde_json::Value],
    },
    Truncate {
        expected_len: u64,
        len: u64,
    },
    /// Original ordinals in strictly increasing order, with their exact child roots.
    RemoveArrayMembers {
        expected_len: u64,
        members: &'a [(u64, &'a StateRootV1)],
    },
    Replace {
        expected: &'a StateRootV1,
        after: &'a serde_json::Value,
    },
}
pub type JsonPointWriteV1 = JsonScalarPointWriteV1;
/// Derive only the requested descendant from an already closed graph. This
/// inherits closure, not a RootSet/owner permission; a nested count is a bound.
pub fn qualify_json_path_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    profile: JsonRecordProfileV1,
    parent: &oasis7_proto::memory_budget::ReservedValue<JsonSubtreeQualificationV1>,
    path: &[JsonPathSegmentV1<'_>],
    context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    work: &mut JsonScalarPathReadWorkV1,
) -> Result<oasis7_proto::memory_budget::ReservedValue<JsonSubtreeQualificationV1>, MemberRecordError>
{
    context.check()?;
    qualify_json_path_records_v1(profile, parent, path, &mut context.records(), work)
}
pub fn qualify_json_path_records_v1<R: ValueNodeReader, C: FnMut() -> bool>(
    profile: JsonRecordProfileV1,
    parent: &oasis7_proto::memory_budget::ReservedValue<JsonSubtreeQualificationV1>,
    path: &[JsonPathSegmentV1<'_>],
    records: &mut InventoryValueReader<'_, '_, R, C>,
    work: &mut JsonScalarPathReadWorkV1,
) -> Result<oasis7_proto::memory_budget::ReservedValue<JsonSubtreeQualificationV1>, MemberRecordError>
{
    if (records.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    if !parent.uses_budget(records.values.memory) {
        return Err(ValueTreeError::Invalid("JSON path parent pool").into());
    }
    parent.validate_binding(profile, parent.root())?;
    let retained = records
        .values
        .memory
        .reserve(1024, records.values.class)
        .map_err(ValueTreeError::Memory)?;
    let mut resolved = ResolvedPath::new(
        parent.root(),
        path.len(),
        work.max_depth,
        records.values.memory,
        records.values.class,
    )?;
    let mut path_work = PathWork {
        cells: &mut work.cells_remaining,
        nodes: &mut work.json_nodes_remaining,
        max_depth: work.max_depth,
    };
    resolved.walk(profile, path, records, &mut path_work)?;
    path_work.node()?;
    let output = retained.retain(JsonSubtreeQualificationV1 {
        root: resolved.root,
        profile,
        nodes: parent.node_count_upper_bound(),
        exact: path.is_empty() && parent.exact,
    });
    if (records.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    Ok(output)
}
pub fn prepare_json_subtree_change_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: StatePageWriter + ValueNodeReader,
    CW: FnMut() -> bool,
>(
    profile: JsonRecordProfileV1,
    parent: &oasis7_proto::memory_budget::ReservedValue<JsonSubtreeQualificationV1>,
    path: &[JsonPathSegmentV1<'_>],
    edit: JsonSubtreeEditV1<'_>,
    context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    work: &mut JsonWriteWorkV1,
) -> Result<oasis7_proto::memory_budget::ReservedValue<JsonPointWriteV1>, MemberRecordError> {
    context.check()?;
    prepare_json_subtree_change_records_v1(
        profile,
        parent,
        path,
        edit,
        &mut context.records(),
        write,
        work,
    )
}
pub fn prepare_json_subtree_change_records_v1<
    R: ValueNodeReader,
    C: FnMut() -> bool,
    W: StatePageWriter + ValueNodeReader,
    CW: FnMut() -> bool,
>(
    profile: JsonRecordProfileV1,
    parent: &oasis7_proto::memory_budget::ReservedValue<JsonSubtreeQualificationV1>,
    path: &[JsonPathSegmentV1<'_>],
    edit: JsonSubtreeEditV1<'_>,
    read: &mut InventoryValueReader<'_, '_, R, C>,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    work: &mut JsonWriteWorkV1,
) -> Result<oasis7_proto::memory_budget::ReservedValue<JsonPointWriteV1>, MemberRecordError> {
    if (read.cancelled)() || (write.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    if read.values.class != MemoryClass::Ordinary
        || !parent.uses_budget(read.values.memory)
        || !read.values.memory.same_pool(write.memory)
    {
        return Err(ValueTreeError::Invalid("JSON subtree point pool/class").into());
    }
    parent.validate_binding(profile, parent.root())?;
    let retained = write
        .memory
        .reserve(1024, MemoryClass::Ordinary)
        .map_err(ValueTreeError::Memory)?;
    let original = parent.root().clone();
    let cancels = RefCell::new((&mut read.cancelled, &mut write.cancelled));
    let mut read_cancel = || {
        let mut c = cancels.borrow_mut();
        (c.0)() || (c.1)()
    };
    let mut write_cancel = || {
        let mut c = cancels.borrow_mut();
        (c.0)() || (c.1)()
    };
    let mut records = InventoryValueReader {
        values: read.values,
        key_work: read.key_work,
        semantic_bytes: read.semantic_bytes,
        record_bytes: read.record_bytes,
        cancelled: &mut read_cancel,
    };
    let mut write = MemberRecordWriteContext {
        sink: &mut *write.sink,
        memory: write.memory,
        io: &mut *write.io,
        key_work: &mut *write.key_work,
        limits: write.limits,
        cancelled: &mut write_cancel,
    };
    let mut resolved = ResolvedPath::new(
        parent.root(),
        path.len(),
        work.max_json_depth,
        records.values.memory,
        records.values.class,
    )?;
    resolved.walk(
        profile,
        path,
        &mut records,
        &mut PathWork {
            cells: &mut work.cells_remaining,
            nodes: &mut work.json_nodes_remaining,
            max_depth: work.max_json_depth,
        },
    )?;
    let policy = RecordTreeWritePolicyV1 {
        max_pending_node_bytes: work.max_pending_node_bytes,
        labels: LABELS,
    };
    let before = resolved.root.clone();
    let mut root = resolved.root;
    match edit {
        JsonSubtreeEditV1::Replace { expected, after } => {
            if expected != &root {
                return Err(ValueTreeError::Invalid("JSON subtree expected root").into());
            }
            root = prepare_at(profile, after, path.len(), &mut write, work)?;
        }
        JsonSubtreeEditV1::ObjectMember {
            name,
            expected,
            after,
        } => {
            let old_len = container_len(profile, &root, false, &mut records, work)?;
            let key = path_key(profile, JsonPathSegmentV1::Name(name), &mut records)?;
            let old = tree::lookup(&root, &key.0, &mut records, LABELS)?;
            let old_child = old
                .map(|id| child_reference(profile, &id, &key, &mut records))
                .transpose()?;
            if old_child.as_ref() != expected {
                return Err(ValueTreeError::Invalid("JSON member expected root").into());
            }
            let new_child = after
                .map(|value| {
                    prepare_at(
                        profile,
                        value,
                        path.len()
                            .checked_add(1)
                            .ok_or(ValueTreeError::ResourceLimited("JSON subtree depth"))?,
                        &mut write,
                        work,
                    )
                })
                .transpose()?;
            if new_child != old_child {
                let value = if let Some(child) = new_child {
                    work.cell()?;
                    Some(root_row(profile, &(((), "members"), name), child, &mut write)?.value_root)
                } else {
                    None
                };
                work.cell()?;
                root = tree::edit(
                    root,
                    &key.0,
                    (old, value),
                    records.values,
                    &mut write,
                    records.cancelled,
                    policy,
                )?;
                let new_len = match (old.is_some(), value.is_some()) {
                    (false, true) => old_len.checked_add(1),
                    (true, false) => old_len.checked_sub(1),
                    _ => Some(old_len),
                }
                .ok_or(ValueTreeError::Invalid("JSON member count"))?;
                if new_len != old_len {
                    root = write_len(
                        profile,
                        root,
                        old_len,
                        new_len,
                        &mut records,
                        &mut write,
                        work,
                    )?;
                }
            }
        }
        JsonSubtreeEditV1::Append {
            expected_len,
            values,
        } => {
            let len = container_len(profile, &root, true, &mut records, work)?;
            if len != expected_len {
                return Err(ValueTreeError::Invalid("JSON array expected length").into());
            }
            let new_len = len
                .checked_add(
                    u64::try_from(values.len())
                        .map_err(|_| ValueTreeError::ResourceLimited("JSON append length"))?,
                )
                .ok_or(ValueTreeError::ResourceLimited("JSON append length"))?;
            for (offset, value) in values.iter().enumerate() {
                let index = len
                    .checked_add(offset as u64)
                    .ok_or(ValueTreeError::ResourceLimited("JSON append index"))?;
                let child = prepare_at(
                    profile,
                    value,
                    path.len()
                        .checked_add(1)
                        .ok_or(ValueTreeError::ResourceLimited("JSON subtree depth"))?,
                    &mut write,
                    work,
                )?;
                work.cell()?;
                let row = root_row(profile, &(((), "members"), index), child, &mut write)?;
                root = tree::edit(
                    root,
                    &row.field_key,
                    (None, Some(row.value_root)),
                    records.values,
                    &mut write,
                    records.cancelled,
                    policy,
                )?;
            }
            if new_len != len {
                root = write_len(profile, root, len, new_len, &mut records, &mut write, work)?;
            }
        }
        JsonSubtreeEditV1::RemoveArrayMembers {
            expected_len,
            members,
        } => {
            root = remove_array_members(
                profile,
                root,
                expected_len,
                members,
                &mut records,
                &mut write,
                work,
            )?;
        }
        JsonSubtreeEditV1::Truncate { expected_len, len } => {
            let old = container_len(profile, &root, true, &mut records, work)?;
            if old != expected_len || len > old {
                return Err(ValueTreeError::Invalid("JSON truncate expected length").into());
            }
            for index in len..old {
                work.cell()?;
                let key = path_key(profile, JsonPathSegmentV1::Index(index), &mut records)?;
                let id = required(&root, &key.0, &mut records)?;
                root = tree::edit(
                    root,
                    &key.0,
                    (Some(id), None),
                    records.values,
                    &mut write,
                    records.cancelled,
                    policy,
                )?;
            }
            if len != old {
                root = write_len(profile, root, old, len, &mut records, &mut write, work)?;
            }
        }
    }
    if root != before {
        root = rewrite_parents(
            profile,
            root,
            &mut resolved.parents,
            &mut records,
            &mut write,
            work,
        )?;
    } else {
        root = original.clone();
    }
    let changed = root != original;
    let output = retained.retain(JsonPointWriteV1 {
        before: original,
        after: root,
        changed,
    });
    if (records.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    Ok(output)
}
fn remove_array_members<R, C, W, CW>(
    profile: JsonRecordProfileV1,
    before: StateRootV1,
    expected_len: u64,
    members: &[(u64, &StateRootV1)],
    records: &mut InventoryValueReader<'_, '_, R, C>,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    work: &mut JsonWriteWorkV1,
) -> Result<StateRootV1, MemberRecordError>
where
    R: ValueNodeReader,
    C: FnMut() -> bool,
    W: StatePageWriter,
    CW: FnMut() -> bool,
{
    let len = container_len(profile, &before, true, records, work)?;
    if len != expected_len {
        return Err(ValueTreeError::Invalid("JSON array expected length").into());
    }
    let Some(&(first, _)) = members.first() else {
        return Ok(before);
    };
    let mut previous = None;
    for &(ordinal, expected) in members {
        work.cell()?;
        if ordinal >= len || previous.is_some_and(|prior| ordinal <= prior) {
            return Err(ValueTreeError::Invalid("JSON array removal ordinals").into());
        }
        let key = path_key(profile, JsonPathSegmentV1::Index(ordinal), records)?;
        let id = required(&before, &key.0, records)?;
        if &child_reference(profile, &id, &key, records)? != expected {
            return Err(ValueTreeError::Invalid("JSON array member expected root").into());
        }
        previous = Some(ordinal);
    }
    let new_len = len
        .checked_sub(
            u64::try_from(members.len())
                .map_err(|_| ValueTreeError::Invalid("JSON array removal count"))?,
        )
        .ok_or(ValueTreeError::Invalid("JSON array removal count"))?;
    let policy = RecordTreeWritePolicyV1 {
        max_pending_node_bytes: work.max_pending_node_bytes,
        labels: LABELS,
    };
    let mut after = before.clone();
    let mut removed = members.iter().peekable();
    let mut destination = first;
    // Reads always use the qualified original root. A shifted member receives
    // the new ordinal's authenticated wrapper around its same child graph.
    for ordinal in first..len {
        if removed
            .peek()
            .is_some_and(|(removed, _)| *removed == ordinal)
        {
            removed.next();
            continue;
        }
        work.cell()?;
        let from = path_key(profile, JsonPathSegmentV1::Index(ordinal), records)?;
        let id = required(&before, &from.0, records)?;
        let child = child_reference(profile, &id, &from, records)?;
        work.cell()?;
        let moved = root_row(profile, &(((), "members"), destination), child, write)?;
        let old = required(&before, &moved.field_key, records)?;
        if old != moved.value_root {
            work.cell()?;
            after = tree::edit(
                after,
                &moved.field_key,
                (Some(old), Some(moved.value_root)),
                records.values,
                write,
                records.cancelled,
                policy,
            )?;
        }
        destination += 1;
    }
    for ordinal in new_len..len {
        work.cell()?;
        let key = path_key(profile, JsonPathSegmentV1::Index(ordinal), records)?;
        let old = required(&before, &key.0, records)?;
        after = tree::edit(
            after,
            &key.0,
            (Some(old), None),
            records.values,
            write,
            records.cancelled,
            policy,
        )?;
    }
    write_len(profile, after, len, new_len, records, write, work)
}
fn prepare_at<W: StatePageWriter + ValueNodeReader, C: FnMut() -> bool>(
    profile: JsonRecordProfileV1,
    value: &serde_json::Value,
    depth: usize,
    write: &mut MemberRecordWriteContext<'_, W, C>,
    work: &mut JsonWriteWorkV1,
) -> Result<StateRootV1, MemberRecordError> {
    let max = work.max_json_depth;
    work.max_json_depth = max
        .checked_sub(depth)
        .ok_or(ValueTreeError::ResourceLimited("JSON subtree depth"))?;
    let result = super::prepare_json_subtree_v1(profile, value, write, work);
    work.max_json_depth = max;
    result
}
fn container_len<R: ValueNodeReader, C: FnMut() -> bool>(
    profile: JsonRecordProfileV1,
    root: &StateRootV1,
    array: bool,
    records: &mut InventoryValueReader<'_, '_, R, C>,
    work: &mut JsonWriteWorkV1,
) -> Result<u64, MemberRecordError> {
    work.cell()?;
    work.json_node()?;
    let key = records.key(
        profile.field,
        WorldFieldRecordKindV1::Entry,
        &((), "json.kind"),
    )?;
    compare(
        root,
        &key,
        MemberPayloadCodecV1::Text,
        if array { b"array" } else { b"object" },
        records,
    )?;
    root.leaf_count
        .checked_sub(5)
        .ok_or(MemberRecordError::Invalid("JSON container count"))
}
fn write_len<W: StatePageWriter, R: ValueNodeReader, C: FnMut() -> bool, CW: FnMut() -> bool>(
    profile: JsonRecordProfileV1,
    root: StateRootV1,
    old: u64,
    new: u64,
    records: &mut InventoryValueReader<'_, '_, R, C>,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    work: &mut JsonWriteWorkV1,
) -> Result<StateRootV1, MemberRecordError> {
    work.cell()?;
    let key = records.key(
        profile.field,
        WorldFieldRecordKindV1::Entry,
        &((), "json.length"),
    )?;
    let before = compare(
        &root,
        &key,
        MemberPayloadCodecV1::U64,
        &old.to_be_bytes(),
        records,
    )?;
    let row = row(
        profile,
        &((), "json.length"),
        MemberPayloadRefV1::U64(new),
        write,
    )?;
    Ok(tree::edit(
        root,
        &key.0,
        (Some(before), Some(row.value_root)),
        records.values,
        write,
        records.cancelled,
        RecordTreeWritePolicyV1 {
            max_pending_node_bytes: work.max_pending_node_bytes,
            labels: LABELS,
        },
    )?)
}
