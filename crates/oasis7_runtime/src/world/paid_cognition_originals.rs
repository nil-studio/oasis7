//! Load the native typed scheduler and original continuation ordinals.
use super::paid::{ContinuationExpiryBatch, prepare_continuation_expiry};
use crate::{
    WorldError,
    cognition_recovery::{CognitionReceiptViewV1, WorldCommitRecordV1},
    cognition_scheduler::{CognitionScheduler, SchedulerWakeV1},
    cognition_wake::{AgentContinuation, WakeConditionV1},
    world::{
        World,
        cognition_orchestration::{WAKE_BUCKETS, legacy_wake_origin, set_legacy_wake_digest},
        effect_event_stage::StageError,
        paged_actions::PagedActionError,
        paid_diagnostic,
    },
};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue, requested_btree_bytes};
use oasis7_world_incremental::incremental_cognition_json_overlay::CognitionTickOriginalsV1;
use oasis7_world_state::control_page_cbor::ControlPageContext;
use serde::Deserialize;
use serde_json::Value;
use std::{fmt, mem::size_of};

const LIMIT: &str = "tick cognition typed source allocation";
const MAXIMUM_DEPTH: usize = 64;
type Result<T> = std::result::Result<T, PagedActionError>;

pub(in crate::world) struct PaidCognitionOriginals<'a> {
    raw: &'a ReservedValue<CognitionTickOriginalsV1<'a>>,
    scheduler: ReservedValue<CognitionScheduler>,
    continuations: ReservedValue<Vec<AgentContinuation>>,
}

impl<'a> PaidCognitionOriginals<'a> {
    pub(in crate::world) fn raw(&self) -> &'a ReservedValue<CognitionTickOriginalsV1<'a>> {
        self.raw
    }

    pub(in crate::world) fn scheduler(&self) -> &CognitionScheduler {
        &self.scheduler
    }

    pub(in crate::world) fn continuations(&self) -> &[AgentContinuation] {
        &self.continuations
    }

    pub(in crate::world) fn prepare_expiry<C: FnMut() -> bool>(
        &self,
        tick: u64,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<ReservedValue<ContinuationExpiryBatch<'_>>>> {
        prepare_continuation_expiry(
            Some(&self.scheduler),
            &self.continuations,
            tick,
            maximum,
            ctx,
        )
    }
}

pub(in crate::world) fn read_typed_originals<'source, C: FnMut() -> bool>(
    raw: &'source ReservedValue<CognitionTickOriginalsV1<'source>>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<ReservedValue<PaidCognitionOriginals<'source>>>> {
    ctx.contribute(|ctx| {
        let scheduler = raw.scheduler().value();
        if !raw.uses_budget(ctx.memory_budget()) || !scheduler.uses_budget(ctx.memory_budget()) {
            return Err(PagedActionError::Invalid(LIMIT));
        }
        if scheduler.is_null() {
            return Ok(None);
        }
        let rows = raw
            .continuations()
            .ok_or(PagedActionError::Invalid(LIMIT))?
            .value();
        if !rows.uses_budget(ctx.memory_budget()) {
            return Err(PagedActionError::Invalid(LIMIT));
        }
        let fee = ctx.memory_budget().reserve(
            size_of::<PaidCognitionOriginals<'_>>(),
            MemoryClass::Ordinary,
        )?;
        let (scheduler, continuations) = read_configured(scheduler, rows, ctx)?;
        Ok(Some(fee.retain(PaidCognitionOriginals {
            raw,
            scheduler,
            continuations,
        })))
    })
}

fn read_configured<C: FnMut() -> bool>(
    scheduler: &Value,
    rows: &Value,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(
    ReservedValue<CognitionScheduler>,
    ReservedValue<Vec<AgentContinuation>>,
)> {
    ctx.qualify_owned_control_allocations()?;
    let continuations = decode_continuations(rows, ctx)?;
    // Hot first deserializes the entire record list, then validates only the
    // nonterminal entries in original order before hydrating the scheduler.
    for row in continuations.iter() {
        ctx.charge_work(1, 0)?;
        if !World::is_terminal_continuation_status(row.status)
            && let Err(error) = ctx.validate_tick_cognition_continuation(row)?
        {
            return Err(validation_error(
                "cognition validation failed",
                error.code(),
                ctx,
            ));
        }
    }
    let scheduler = decode_scheduler(scheduler, &continuations, ctx)?;
    Ok((scheduler, continuations))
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

fn btree<K, V>(entries: usize) -> Result<usize> {
    requested_btree_bytes::<K, V>(entries).ok_or_else(allocation)
}

// The pinned Vec visitor may use the wire size hint, then may grow with
// both its previous and current backing buffers live. Cover that peak.
fn vec_backing<T>(count: usize) -> Result<usize> {
    if count == 0 {
        return Ok(0);
    }
    product(product(count, 3)?.max(8), size_of::<T>())
}

#[derive(Default)]
struct Shape {
    text: usize,
    largest_text: usize,
    array_slots: usize,
    legacy_copy: usize,
}

impl Shape {
    fn string<C: FnMut() -> bool>(
        &mut self,
        text: &str,
        depth: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        let n = text.len();
        for fragment in text.as_bytes().chunks(8192) {
            let bytes = fragment.len() as u64;
            ctx.charge_work_at_depth(1 + bytes * 8, bytes * 8, depth)?;
        }
        self.text = sum(self.text, n)?;
        self.largest_text = self.largest_text.max(n);
        self.legacy_copy = sum(self.legacy_copy, n)?;
        Ok(())
    }

    fn inspect<C: FnMut() -> bool>(
        &mut self,
        value: &Value,
        depth: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        if depth > MAXIMUM_DEPTH {
            return Err(allocation());
        }
        ctx.charge_work_at_depth(16, 0, depth)?;
        match value {
            Value::String(text) => self.string(text, depth, ctx)?,
            Value::Array(values) => {
                self.array_slots = sum(self.array_slots, values.len())?;
                self.legacy_copy = sum(self.legacy_copy, vec_backing::<Value>(values.len())?)?;
                for value in values {
                    self.inspect(value, depth + 1, ctx)?;
                }
            }
            Value::Object(values) => {
                // Legacy may create a single request_digest member in a wake
                // object. Include one spare member in the copied map bound.
                self.legacy_copy = sum(
                    self.legacy_copy,
                    btree::<String, Value>(sum(values.len(), 1)?)?,
                )?;
                for (key, value) in values {
                    self.string(key, depth, ctx)?;
                    self.inspect(value, depth + 1, ctx)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn diagnostics(&self) -> Result<usize> {
        // The original Serde error carries at most one formatted raw string
        // or number, plus the closed continuation/scheduler field schema.
        // Bound UTF-8 debug escaping, growth, Boxing and message coexistence.
        sum(32 << 10, product(self.largest_text, 32)?)
    }
}

pub(in crate::world) fn decode_cognition_marker<C: FnMut() -> bool>(
    source: &Value,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<WorldCommitRecordV1>> {
    decode_flat_original(source, maximum, ctx)
}

pub(in crate::world) fn decode_cognition_receipt<C: FnMut() -> bool>(
    source: &Value,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<CognitionReceiptViewV1>> {
    decode_flat_original(source, maximum, ctx)
}

// Only the two flat native schemas above use this bound: their sole
// indirect allocations are owned String fields.
fn decode_flat_original<T: serde::de::DeserializeOwned, C: FnMut() -> bool>(
    source: &Value,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<T>> {
    ctx.qualify_owned_control_allocations()?;
    let mut shape = Shape::default();
    shape.inspect(source, 0, ctx)?;
    let output = sum(size_of::<T>(), shape.text)?;
    let diagnostics = shape.diagnostics()?;
    if sum(output, diagnostics)? > maximum {
        return Err(allocation());
    }
    let memory = ctx.memory_budget();
    let owner = memory.reserve(output, MemoryClass::Ordinary)?;
    let _diagnostics = memory.reserve(diagnostics, MemoryClass::Ordinary)?;
    let value = T::deserialize(source).map_err(|error| {
        diagnostic(
            |reason| WorldError::DistributedValidationFailed { reason },
            format_args!("invalid_cognition_projection: {error}"),
            ctx,
        )
    })?;
    ctx.charge_work(1, 0)?;
    Ok(owner.retain(value))
}

fn decode_continuations<C: FnMut() -> bool>(
    source: &Value,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<Vec<AgentContinuation>>> {
    let mut shape = Shape::default();
    shape.inspect(source, 0, ctx)?;
    let mut backing = vec_backing::<AgentContinuation>(array_len(source))?;
    for row in source.as_array().into_iter().flatten() {
        let wake_conditions = row
            .get("wake_conditions")
            .or_else(|| row.as_array().and_then(|values| values.get(19)));
        let slots = wake_conditions.map_or(0, array_len);
        backing = sum(backing, vec_backing::<WakeConditionV1>(slots)?)?;
    }
    // The remaining variable Seq field in each condition is expected byte
    // data. Array slots also bound any Value-derived borrowed Seq size hint.
    let bytes = sum(
        sum(size_of::<Vec<AgentContinuation>>(), backing)?,
        sum(shape.text, product(shape.array_slots, 8)?)?,
    )?;
    let owner = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let _diagnostics = ctx
        .memory_budget()
        .reserve(shape.diagnostics()?, MemoryClass::Ordinary)?;
    let result = Vec::<AgentContinuation>::deserialize(source)
        .map_err(|error| diagnostic(WorldError::Serde, format_args!("{error}"), ctx))?;
    ctx.charge_work(1, 0)?;
    Ok(owner.retain(result))
}

fn source_member<'a>(source: &'a Value, name: &str, position: usize) -> &'a Value {
    source
        .get(name)
        .or_else(|| source.as_array().and_then(|values| values.get(position)))
        .unwrap_or(&Value::Null)
}

fn array_len(value: &Value) -> usize {
    value.as_array().map_or(0, Vec::len)
}

fn map_len(value: &Value) -> usize {
    value.as_object().map_or(0, serde_json::Map::len)
}

fn find_legacy_origin<'a, C: FnMut() -> bool>(
    wake: &Value,
    rows: &'a [AgentContinuation],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<&'a str>> {
    ctx.charge_work(1, 0)?;
    let Some(id) = legacy_wake_origin(wake) else {
        return Ok(None);
    };
    for row in rows {
        ctx.charge_work(1, id.len().min(row.continuation_id.len()) as u64)?;
        if !World::is_terminal_continuation_status(row.status) && row.continuation_id == id {
            return Ok(Some(&row.origin_request_digest));
        }
    }
    Ok(None)
}

fn legacy_wake_values(state: &Value) -> impl Iterator<Item = &Value> {
    WAKE_BUCKETS
        .iter()
        .filter_map(|name| state.get(*name))
        .flat_map(|list| {
            list.as_array().into_iter().flatten().chain(
                list.as_object()
                    .into_iter()
                    .flat_map(serde_json::Map::values),
            )
        })
}

fn hydrate<C: FnMut() -> bool>(
    source: &Value,
    rows: &[AgentContinuation],
    shape: &Shape,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<ReservedValue<Value>>> {
    let mut extension = 0;
    for wake in legacy_wake_values(source) {
        if let Some(digest) = find_legacy_origin(wake, rows, ctx)? {
            extension = sum(extension, sum("request_digest".len(), digest.len())?)?;
        }
    }
    if extension == 0 {
        return Ok(None);
    }
    // Native-authored modern states are borrowed directly. Only an actual
    // legacy repair uses a temporary copy of this single authenticated child.
    let heap = sum(sum(shape.legacy_copy, extension)?, size_of::<Value>())?;
    let fee = ctx.memory_budget().reserve(heap, MemoryClass::Ordinary)?;
    let mut value = source.clone();
    for name in WAKE_BUCKETS {
        let Some(bucket) = value.get_mut(name) else {
            continue;
        };
        let wakes = match bucket {
            Value::Array(rows) => EitherWakes::Array(rows.iter_mut()),
            Value::Object(rows) => EitherWakes::Object(rows.values_mut()),
            _ => continue,
        };
        for wake in wakes {
            if let Some(digest) = find_legacy_origin(wake, rows, ctx)? {
                ctx.charge_work(1, digest.len() as u64)?;
                set_legacy_wake_digest(wake, digest);
            }
        }
    }
    Ok(Some(fee.retain(value)))
}

enum EitherWakes<'a> {
    Array(std::slice::IterMut<'a, Value>),
    Object(serde_json::map::ValuesMut<'a>),
}
impl<'a> Iterator for EitherWakes<'a> {
    type Item = &'a mut Value;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Array(rows) => rows.next(),
            Self::Object(rows) => rows.next(),
        }
    }
}

fn decode_scheduler<C: FnMut() -> bool>(
    original: &Value,
    rows: &[AgentContinuation],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<CognitionScheduler>> {
    let mut shape = Shape::default();
    shape.inspect(original, 0, ctx)?;
    let hydrated = hydrate(original, rows, &shape, ctx)?;
    let source = if let Some(value) = &hydrated {
        shape = Shape::default();
        shape.inspect(value, 0, ctx)?;
        &**value
    } else {
        original
    };

    let active = array_len(source_member(source, "active", 2));
    let backpressure = map_len(source_member(source, "backpressure", 3));
    let priorities = map_len(source_member(source, "backpressure_priority", 4));
    let recovered = array_len(source_member(source, "recovered_wakes", 5));
    let in_flight = map_len(source_member(source, "in_flight", 6));
    let wakes = sum(sum(active, backpressure)?, in_flight)?;
    let entries = sum(wakes, sum(priorities, recovered)?)?;
    let largest_tree = wakes.max(priorities).max(recovered).max(1);
    let height = (usize::BITS - largest_tree.leading_zeros() + 1) as usize;
    // Serde inserts into the three scheduler maps and the recovered set. The
    // native validator also builds a wake-ID set and looks up priority and
    // recovered keys. Charge all comparisons before decoding, including on
    // inputs that the decoder or scheduler header will reject. Each search
    // compares at most the incoming key's bytes per node slot; allow six
    // searches at 16 comparisons per level, including long common prefixes.
    let comparisons = product(sum(shape.text, entries)?, product(height, 96)?)?;
    ctx.charge_work(comparisons as u64, comparisons as u64)?;
    let arrays = vec_backing::<SchedulerWakeV1>(active)?;
    let wake_maps = sum(
        btree::<String, SchedulerWakeV1>(backpressure)?,
        btree::<String, SchedulerWakeV1>(in_flight)?,
    )?;
    let auxiliary = sum(
        btree::<String, i64>(priorities)?,
        btree::<String, ()>(recovered)?,
    )?;
    let heap = [arrays, wake_maps, auxiliary, shape.text]
        .into_iter()
        .try_fold(size_of::<CognitionScheduler>(), sum)?;
    let fee = ctx.memory_budget().reserve(heap, MemoryClass::Ordinary)?;
    let _decode_scratch = ctx
        .memory_budget()
        .reserve(shape.diagnostics()?, MemoryClass::Ordinary)?;
    let value = CognitionScheduler::decode_snapshot(source)
        .map_err(|error| validation_error("cognition scheduler failed", error.code(), ctx))?;
    let count = source.get("backpressure_count").and_then(Value::as_u64);
    value
        .validate_snapshot_header(count)
        .map_err(|error| validation_error("cognition scheduler failed", error.code(), ctx))?;
    let digest = ctx.canonical_blake3(&value.policy().policy_config_digest_preimage(), None)?;
    // The native duplicate set and identifier normalization need temporary storage.
    let _validation = ctx
        .memory_budget()
        .reserve(sum(8192, btree::<&str, ()>(wakes)?)?, MemoryClass::Ordinary)?;
    value
        .validate_snapshot_bindings(digest.as_str())
        .map_err(|error| validation_error("cognition scheduler failed", error.code(), ctx))?;
    ctx.charge_work(1, 0)?;
    Ok(fee.retain(value))
}

pub(in crate::world) fn validation_error<C: FnMut() -> bool>(
    prefix: &str,
    code: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> PagedActionError {
    diagnostic(
        |reason| WorldError::DistributedValidationFailed { reason },
        format_args!("{prefix}: {code}"),
        ctx,
    )
}

fn diagnostic<C: FnMut() -> bool>(
    kind: impl FnOnce(String) -> WorldError,
    args: fmt::Arguments<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> PagedActionError {
    match paid_diagnostic::prepare(args, size_of::<WorldError>(), usize::MAX, LIMIT, ctx) {
        Ok((reason, fee)) => StageError::PaidWorld {
            error: kind(reason),
            _fee: fee,
        }
        .into(),
        Err(cause) => cause,
    }
}

#[cfg(test)]
#[path = "paid_cognition_originals_tests.rs"]
mod tests;
