//! Native continuation after-images under one authenticated field write.
use super::{
    originals::PaidCognitionOriginals,
    paid::{ContinuationExpiry, ContinuationExpiryBatch},
};
use crate::world::paged_actions::PagedActionError;
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionFence, PreparedGuard},
    incremental_state::{MerkleNodeReader, StatePageWriter},
    incremental_value::{ValueNodeReader, ValueReadContext, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue, requested_btree_bytes};
use oasis7_world_incremental::{
    incremental_cognition_json::CognitionJsonFieldV1,
    incremental_cognition_json_overlay::{
        CognitionJsonPathReadV1, CognitionJsonPointWorkV1, CognitionJsonSubtreeBatchV1,
        CognitionJsonSubtreeEditAtPathV1, CognitionTickOriginalsV1,
        change_cognition_json_subtrees_v1, qualify_cognition_json_path_overlay_v1,
    },
    incremental_cognition_json_read::CognitionJsonEntryQualificationV1,
    incremental_field_member::MemberRecordWriteContext,
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1},
    incremental_json_records::{
        JsonPathSegmentV1, JsonScalarPathReadWorkV1, JsonSubtreeEditV1, JsonSubtreeQualificationV1,
    },
};
use oasis7_world_state::{
    cognition_wake::AgentContinuation, control_page_cbor::ControlPageContext,
};
use serde_json::Value;
use std::mem::size_of;

const LIMIT: &str = "tick continuation write allocation";
type Result<T> = std::result::Result<T, PagedActionError>;

struct RowRewrite {
    ordinal: u64,
    image: ReservedValue<Value>,
}

pub(in crate::world) struct PreparedContinuationRewrites<'a> {
    source: &'a ReservedValue<CognitionTickOriginalsV1<'a>>,
    rows: Vec<RowRewrite>,
}

pub(in crate::world) fn prepare_continuation_rewrites<'source, C: FnMut() -> bool>(
    original: &'source ReservedValue<PaidCognitionOriginals<'source>>,
    expiry: &ReservedValue<ContinuationExpiryBatch<'_>>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<PreparedContinuationRewrites<'source>>> {
    ctx.contribute(|ctx| {
        if !original.uses_budget(ctx.memory_budget())
            || !expiry.uses_budget(ctx.memory_budget())
            || !std::ptr::eq(original.scheduler(), expiry.scheduler)
            || expiry.is_empty()
        {
            return Err(PagedActionError::Invalid(LIMIT));
        }
        let source = original.raw();
        let raw = source
            .continuations()
            .and_then(|rows| rows.value().as_array())
            .ok_or(PagedActionError::Invalid(LIMIT))?;
        let (rows, fee) = plan_rows(raw, original.continuations(), expiry, maximum, ctx)?;
        Ok(fee.retain(PreparedContinuationRewrites { source, rows }))
    })
}

fn allocation() -> PagedActionError {
    PagedActionError::Invalid(LIMIT)
}

fn sum(left: usize, right: usize) -> Result<usize> {
    left.checked_add(right).ok_or_else(allocation)
}

fn product(left: usize, right: usize) -> Result<usize> {
    left.checked_mul(right).ok_or_else(allocation)
}

fn vector<T>(count: usize) -> Result<Vec<T>> {
    let mut output = Vec::new();
    output.try_reserve_exact(count).map_err(|_| allocation())?;
    if output.capacity() != count {
        return Err(allocation());
    }
    Ok(output)
}

fn plan_rows<C: FnMut() -> bool>(
    raw: &[Value],
    typed: &[AgentContinuation],
    expiry: &[ContinuationExpiry<'_>],
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(
    Vec<RowRewrite>,
    oasis7_proto::memory_budget::MemoryReservation,
)> {
    ctx.qualify_owned_control_allocations()?;
    ctx.charge_work(1, 0)?;
    if raw.len() != typed.len() {
        return Err(PagedActionError::Invalid(
            "tick continuation original ordinals",
        ));
    }
    let bytes = sum(
        product(typed.len(), size_of::<RowRewrite>())?,
        size_of::<PreparedContinuationRewrites<'_>>(),
    )?;
    if bytes > maximum {
        return Err(allocation());
    }
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let mut edits = expiry.iter().peekable();
    let mut rows = vector(typed.len())?;
    let mut retained = bytes;
    for (index, (raw, row)) in raw.iter().zip(typed).enumerate() {
        ctx.charge_work(1, 0)?;
        let edit = if edits.peek().is_some_and(|edit| edit.index == index) {
            let edit = edits.next().expect("matching ordinal was peeked");
            if !std::ptr::eq(edit.original, row) {
                return Err(PagedActionError::Invalid("tick continuation original row"));
            }
            Some(edit)
        } else {
            None
        };
        // Hot saves the whole typed list once it expires any row. Round-trip
        // survivors individually so legacy defaults and unknown raw fields have
        // their exact native after-image while canonical survivors remain shared.
        if let Some(image) = rewrite_row(row, raw, edit, maximum - retained, ctx)? {
            retained = sum(retained, image.reserved_bytes())?;
            rows.push(RowRewrite {
                ordinal: u64::try_from(index).map_err(|_| allocation())?,
                image,
            });
        }
    }
    if edits.next().is_some() || rows.is_empty() {
        return Err(PagedActionError::Invalid(
            "tick continuation expiry sequence",
        ));
    }
    Ok((rows, fee))
}

fn btree(entries: usize) -> Result<usize> {
    requested_btree_bytes::<String, Value>(entries).ok_or_else(allocation)
}

fn rewrite_row<C: FnMut() -> bool>(
    row: &AgentContinuation,
    raw: &Value,
    expiry: Option<&ContinuationExpiry<'_>>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<ReservedValue<Value>>> {
    let mut visits = 0usize;
    let mut text_bytes = 0usize;
    let walked = oasis7_client_api::world_service_correlation::prepay_json_source_scan_v1(
        row,
        &mut |steps, bytes| {
            ctx.charge_work(steps, bytes)?;
            visits = sum(visits, 1)?;
            text_bytes = sum(
                text_bytes,
                usize::try_from(bytes).map_err(|_| allocation())?,
            )?;
            Ok::<_, PagedActionError>(())
        },
    )?;
    if !walked {
        return Err(PagedActionError::Invalid(
            "tick continuation native field walk",
        ));
    }
    // The concrete native schema derives Serialize from scalars, strings,
    // arrays and named fields. The field walk counts all of those plus their
    // keys/container edges. Fund the pinned Value's combined possible trees,
    // Vec growth peak and optional digest insertion before the original codec.
    let events = sum(visits, 8)?;
    let size = sum(
        sum(btree(events)?, product(events, 8 * size_of::<Value>())?)?,
        sum(text_bytes, 1024)?,
    )?;
    if size > maximum {
        return Err(allocation());
    }
    let mut fee = ctx.memory_budget().reserve(size, MemoryClass::Ordinary)?;
    let height = (usize::BITS - events.leading_zeros()) as usize;
    let comparisons = product(events, (height + 1) * 12)?;
    ctx.charge_work(comparisons as u64, product(comparisons, 48)? as u64)?;
    let mut value = serde_json::to_value(row)
        .map_err(|_| PagedActionError::Invalid("tick continuation native JSON"))?;
    if let Some(expired) = expiry {
        value["status"] = serde_json::to_value(expired.status)
            .map_err(|_| PagedActionError::Invalid("tick continuation expiry status"))?;
        value["logical_tick"] = Value::from(expired.logical_tick);
        value["terminal_disposition"] = Value::from(expired.terminal_disposition);
        value["continuation_status_digest"] = Value::from(expired.status_digest.as_str());
    }
    if same_json(raw, &value, 0, ctx)? {
        return Ok(None);
    }
    let actual = sum(size_of::<Value>(), live_children(&value, 0, ctx)?)?;
    let retained = fee.split(actual).map_err(|_| allocation())?;
    Ok(Some(retained.retain(value)))
}

fn live_children<C: FnMut() -> bool>(
    value: &Value,
    depth: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    ctx.charge_work_at_depth(1, 0, depth)?;
    match value {
        Value::String(text) => Ok(text.capacity()),
        Value::Array(list) => {
            let mut bytes = product(list.capacity(), size_of::<Value>())?;
            for item in list {
                bytes = sum(bytes, live_children(item, depth + 1, ctx)?)?;
            }
            Ok(bytes)
        }
        Value::Object(map) => {
            let mut bytes = btree(map.len())?;
            for (key, item) in map {
                bytes = sum(
                    sum(bytes, key.capacity())?,
                    live_children(item, depth + 1, ctx)?,
                )?;
            }
            Ok(bytes)
        }
        _ => Ok(0),
    }
}

fn same_json<C: FnMut() -> bool>(
    raw: &Value,
    native: &Value,
    depth: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<bool> {
    ctx.charge_work_at_depth(1, 0, depth)?;
    match (raw, native) {
        (Value::Array(raw), Value::Array(native)) if raw.len() == native.len() => {
            for (raw, native) in raw.iter().zip(native) {
                if !same_json(raw, native, depth + 1, ctx)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        (Value::Object(raw), Value::Object(native)) if raw.len() == native.len() => {
            for ((raw_key, raw), (native_key, native)) in raw.iter().zip(native) {
                ctx.charge_work_at_depth(1, raw_key.len().min(native_key.len()) as u64, depth)?;
                if raw_key != native_key || !same_json(raw, native, depth + 1, ctx)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        (Value::Array(_) | Value::Object(_), _) => Ok(false),
        (Value::String(raw), Value::String(native)) => {
            ctx.charge_work_at_depth(1, raw.len().min(native.len()) as u64, depth)?;
            Ok(raw == native)
        }
        _ => Ok(raw == native),
    }
}

pub(in crate::world) struct ContinuationRewriteWork {
    pub(in crate::world) original: JsonScalarPathReadWorkV1,
    pub(in crate::world) write: CognitionJsonPointWorkV1,
}

pub(in crate::world) fn contribute_continuation_rewrites<M, R, E, C, W, D>(
    prepared: &ReservedValue<PreparedContinuationRewrites<'_>>,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, D>,
    work: &mut ContinuationRewriteWork,
    guard: &PreparedGuard,
    live: &ExecutionFence,
) -> std::result::Result<ReservedValue<CognitionJsonEntryQualificationV1>, WorldFieldOverlayErrorV1>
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
        prepared.source.validate_transaction(tx)?;
        if !prepared.uses_budget(values.memory) || !tx.uses_budget(values.memory) {
            return Err(ValueTreeError::Invalid("tick continuation write source pool").into());
        }
        let qualification = prepared
            .source
            .continuations()
            .ok_or(ValueTreeError::Invalid("tick continuation source"))
            .map(|source| source.qualification())?;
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
        apply_rows(
            &prepared.rows,
            qualification,
            &mut current,
            write,
            work,
            live,
        )
    })
}

fn apply_rows<M, R, E, C, W, D>(
    rows: &[RowRewrite],
    qualification: &ReservedValue<CognitionJsonEntryQualificationV1>,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, D>,
    work: &mut ContinuationRewriteWork,
    live: &ExecutionFence,
) -> std::result::Result<ReservedValue<CognitionJsonEntryQualificationV1>, WorldFieldOverlayErrorV1>
where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: StatePageWriter + ValueNodeReader,
    D: FnMut() -> bool,
{
    type Original = (
        [JsonPathSegmentV1<'static>; 1],
        ReservedValue<JsonSubtreeQualificationV1>,
    );
    let bytes = rows
        .len()
        .checked_mul(size_of::<Original>() + size_of::<CognitionJsonSubtreeEditAtPathV1<'_>>())
        .ok_or(ValueTreeError::ResourceLimited(LIMIT))?;
    let _scratch = context
        .values
        .memory
        .reserve(bytes, MemoryClass::Ordinary)
        .map_err(ValueTreeError::Memory)?;
    let capacity = |_: PagedActionError| ValueTreeError::ResourceLimited(LIMIT);
    let mut originals = vector::<Original>(rows.len()).map_err(capacity)?;
    for row in rows {
        let path = [JsonPathSegmentV1::Index(row.ordinal)];
        let original = qualify_cognition_json_path_overlay_v1(
            CognitionJsonPathReadV1 {
                field: CognitionJsonFieldV1::Continuations,
                qualification,
                path: &path,
            },
            context,
            &mut work.original,
        )?;
        originals.push((path, original));
    }
    let mut edits = vector(rows.len()).map_err(capacity)?;
    for (row, (path, original)) in rows.iter().zip(&originals) {
        edits.push(CognitionJsonSubtreeEditAtPathV1 {
            path,
            edit: JsonSubtreeEditV1::Replace {
                expected: original.root(),
                after: &row.image,
            },
        });
    }
    let guard = context.transaction.guard();
    change_cognition_json_subtrees_v1(
        CognitionJsonSubtreeBatchV1 {
            field: CognitionJsonFieldV1::Continuations,
            qualification,
            edits: &edits,
        },
        context,
        write,
        &mut work.write,
        &guard,
        live,
    )?
    .ok_or_else(|| ValueTreeError::Invalid("tick continuation write has no effect").into())
}

#[cfg(test)]
#[path = "paid_cognition_continuation_writes_tests.rs"]
pub(in crate::world) mod tests;
