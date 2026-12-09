//! Reattach the paid scheduler edit list to its exact original operation.
use super::{LIMIT, PreparedSchedulerExpiry, SchedulerEdit, vector};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionFence, PreparedGuard},
    incremental_state::{MerkleNodeReader, StatePageWriter, StateRootV1},
    incremental_value::{ValueNodeReader, ValueReadContext, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use oasis7_world_incremental::{
    incremental_cognition_json::CognitionJsonFieldV1,
    incremental_cognition_json_overlay::{
        CognitionJsonPathReadV1, CognitionJsonPointWorkV1, CognitionJsonSubtreeBatchV1,
        CognitionJsonSubtreeEditAtPathV1, change_cognition_json_subtrees_v1,
        qualify_cognition_json_path_overlay_v1,
    },
    incremental_cognition_json_read::CognitionJsonEntryQualificationV1,
    incremental_field_member::MemberRecordWriteContext,
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1},
    incremental_json_records::{
        JsonPathSegmentV1, JsonScalarPathReadWorkV1, JsonSubtreeEditV1, JsonSubtreeQualificationV1,
    },
};
use serde_json::Value;
use std::mem::size_of;

type Result<T> = std::result::Result<T, WorldFieldOverlayErrorV1>;
type Path<'a> = [JsonPathSegmentV1<'a>; 2];
type Child = ReservedValue<JsonSubtreeQualificationV1>;
const FIELD: CognitionJsonFieldV1 = CognitionJsonFieldV1::SchedulerState;

pub(in crate::world) struct SchedulerExpiryWork {
    pub(in crate::world) original: JsonScalarPathReadWorkV1,
    pub(in crate::world) write: CognitionJsonPointWorkV1,
}

struct QualifiedEdit<'a> {
    path: Path<'a>,
    length: usize,
    original: Option<Child>,
    after: Option<&'a Value>,
    member: Option<&'a str>,
}

impl QualifiedEdit<'_> {
    fn edit(&self) -> CognitionJsonSubtreeEditAtPathV1<'_> {
        let edit = match self.member {
            Some(name) => JsonSubtreeEditV1::ObjectMember {
                name,
                expected: self.original.as_ref().map(|original| original.root()),
                after: self.after,
            },
            None => JsonSubtreeEditV1::Replace {
                expected: self
                    .original
                    .as_ref()
                    .expect("qualified replacement")
                    .root(),
                after: self.after.expect("native replacement image"),
            },
        };
        CognitionJsonSubtreeEditAtPathV1 {
            path: &self.path[..self.length],
            edit,
        }
    }
}

fn qualify<M, R, E, C>(
    original: &ReservedValue<CognitionJsonEntryQualificationV1>,
    path: &[JsonPathSegmentV1<'_>],
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    work: &mut JsonScalarPathReadWorkV1,
) -> Result<Child>
where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
{
    qualify_cognition_json_path_overlay_v1(
        CognitionJsonPathReadV1 {
            field: FIELD,
            qualification: original,
            path,
        },
        context,
        work,
    )
}

fn qualify_edit<'a, M, R, E, C>(
    edit: SchedulerEdit<'a>,
    after: &'a Value,
    original: &ReservedValue<CognitionJsonEntryQualificationV1>,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    work: &mut JsonScalarPathReadWorkV1,
) -> Result<QualifiedEdit<'a>>
where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
{
    let unused = JsonPathSegmentV1::Index(0);
    let (path, length, picked, member, present) = match edit {
        SchedulerEdit::ReplaceRoot => ([unused; 2], 0, Some(after), None, true),
        SchedulerEdit::Active {
            original,
            after: index,
        } => (
            [
                JsonPathSegmentV1::Name("active"),
                JsonPathSegmentV1::Index(original),
            ],
            2,
            after.get("active").and_then(|active| active.get(index)),
            None,
            true,
        ),
        SchedulerEdit::Member {
            bucket: Some(bucket),
            name,
            present,
        } => (
            [
                JsonPathSegmentV1::Name(bucket),
                JsonPathSegmentV1::Name(name),
            ],
            1,
            after.get(bucket).and_then(|bucket| bucket.get(name)),
            Some(name),
            present,
        ),
        SchedulerEdit::Member {
            bucket: None,
            name,
            present,
        } => (
            [JsonPathSegmentV1::Name(name), unused],
            0,
            after.get(name),
            Some(name),
            present,
        ),
    };
    let expected_length = length + usize::from(member.is_some());
    let expected = present
        .then(|| qualify(original, &path[..expected_length], context, work))
        .transpose()?;
    if member.is_none() && picked.is_none() {
        return Err(ValueTreeError::Invalid("tick scheduler expiry after-image").into());
    }
    Ok(QualifiedEdit {
        path,
        length,
        original: expected,
        after: picked,
        member,
    })
}

pub(in crate::world) fn contribute_scheduler_expiry<M, R, E, C, W, D>(
    prepared: &ReservedValue<PreparedSchedulerExpiry<'_>>,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, D>,
    work: &mut SchedulerExpiryWork,
    guard: &PreparedGuard,
    live: &ExecutionFence,
) -> Result<ReservedValue<CognitionJsonEntryQualificationV1>>
where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: StatePageWriter + ValueNodeReader,
    D: FnMut() -> bool,
{
    let WorldFieldOverlayContextV1 {
        transaction,
        values,
        key_work,
        semantic_bytes,
        record_bytes,
        take_state_error,
        cancelled,
    } = context;
    transaction.contribute(|tx| {
        tx.validate_guard(guard, live)?;
        prepared.raw.validate_transaction(tx)?;
        if values.class != MemoryClass::Ordinary
            || !prepared.uses_budget(values.memory)
            || !tx.uses_budget(values.memory)
            || !tx.uses_budget(write.memory)
        {
            return Err(ValueTreeError::Invalid("tick scheduler expiry source pool/class").into());
        }
        if prepared.used.replace(true) {
            return Err(ValueTreeError::Invalid("tick scheduler expiry plan used").into());
        }
        let mut current = WorldFieldOverlayContextV1 {
            transaction: tx,
            values: ValueReadContext {
                source: values.source,
                memory: values.memory,
                class: values.class,
                io: &mut *values.io,
            },
            key_work,
            semantic_bytes: *semantic_bytes,
            record_bytes: *record_bytes,
            take_state_error,
            cancelled,
        };
        apply(prepared, &mut current, write, work, live)
    })
}

fn apply<M, R, E, C, W, D>(
    prepared: &PreparedSchedulerExpiry<'_>,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, D>,
    work: &mut SchedulerExpiryWork,
    live: &ExecutionFence,
) -> Result<ReservedValue<CognitionJsonEntryQualificationV1>>
where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: StatePageWriter + ValueNodeReader,
    D: FnMut() -> bool,
{
    let plan = &prepared.plan;
    let previous = prepared.raw.scheduler();
    let original = previous.qualification();
    let bounded = || ValueTreeError::ResourceLimited(LIMIT);
    let bytes = plan
        .edits
        .len()
        .checked_mul(
            size_of::<QualifiedEdit<'_>>() + size_of::<CognitionJsonSubtreeEditAtPathV1<'_>>(),
        )
        .and_then(|rows| {
            rows.checked_add(
                plan.removed_active
                    .len()
                    .checked_mul(size_of::<Child>() + size_of::<(u64, &StateRootV1)>())?,
            )
        })
        .and_then(|bytes| bytes.checked_add(size_of::<CognitionJsonSubtreeEditAtPathV1<'_>>()))
        .ok_or_else(bounded)?;
    let _retained = context
        .values
        .memory
        .reserve(bytes, MemoryClass::Ordinary)
        .map_err(ValueTreeError::Memory)?;
    let mut qualified = vector(plan.edits.len()).map_err(|_| bounded())?;
    for &edit in &plan.edits {
        if (context.cancelled)() {
            return Err(ValueTreeError::Cancelled.into());
        }
        qualified.push(qualify_edit(
            edit,
            &plan.after,
            original,
            context,
            &mut work.original,
        )?);
    }
    let mut selected = vector(plan.removed_active.len()).map_err(|_| bounded())?;
    for &index in &plan.removed_active {
        selected.push(qualify(
            original,
            &[
                JsonPathSegmentV1::Name("active"),
                JsonPathSegmentV1::Index(index),
            ],
            context,
            &mut work.original,
        )?);
    }
    let mut removals = vector(selected.len()).map_err(|_| bounded())?;
    for (ordinal, child) in plan.removed_active.iter().zip(&selected) {
        removals.push((*ordinal, child.root()));
    }
    let mut edits =
        vector(qualified.len().checked_add(1).ok_or_else(bounded)?).map_err(|_| bounded())?;
    edits.extend(qualified.iter().map(QualifiedEdit::edit));
    if !removals.is_empty() {
        let expected_len = previous
            .value()
            .get("active")
            .and_then(Value::as_array)
            .ok_or(ValueTreeError::Invalid("tick scheduler active original"))?
            .len();
        let expected_len = u64::try_from(expected_len).map_err(|_| bounded())?;
        edits.push(CognitionJsonSubtreeEditAtPathV1 {
            path: &[JsonPathSegmentV1::Name("active")],
            edit: JsonSubtreeEditV1::RemoveArrayMembers {
                expected_len,
                members: &removals,
            },
        });
    }
    let guard = context.transaction.guard();
    change_cognition_json_subtrees_v1(
        CognitionJsonSubtreeBatchV1 {
            field: FIELD,
            qualification: original,
            edits: &edits,
        },
        context,
        write,
        &mut work.write,
        &guard,
        live,
    )?
    .ok_or_else(|| ValueTreeError::Invalid("tick scheduler expiry write has no effect").into())
}
