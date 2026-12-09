//! Exact native scheduler expiry with authenticated ordinal and member edits.
use super::{
    json_image::{admit_json_render, retain_json_image, same_json},
    originals::PaidCognitionOriginals,
    paid::{ContinuationExpiry, ContinuationExpiryBatch},
};
use crate::{
    cognition_scheduler::{CognitionScheduler, ExpiryWakeBucket},
    world::paged_actions::PagedActionError,
};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use oasis7_world_incremental::incremental_cognition_json_overlay::CognitionTickOriginalsV1;
use oasis7_world_state::control_page_cbor::ControlPageContext;
use serde_json::{Map, Value};
use std::{cell::Cell, mem::size_of};

const LIMIT: &str = "tick scheduler expiry allocation";
const MAP_BUCKETS: [&str; 3] = ["in_flight", "backpressure", "backpressure_priority"];
type Result<T> = std::result::Result<T, PagedActionError>;

#[derive(Clone, Copy)]
enum SchedulerEdit<'a> {
    ReplaceRoot,
    Active {
        original: u64,
        after: usize,
    },
    Member {
        bucket: Option<&'static str>,
        name: &'a str,
        present: bool,
    },
}

struct SchedulerEdits<'a> {
    after: ReservedValue<Value>,
    edits: Vec<SchedulerEdit<'a>>,
    removed_active: Vec<u64>,
}

pub(in crate::world) struct PreparedSchedulerExpiry<'a> {
    raw: &'a ReservedValue<CognitionTickOriginalsV1<'a>>,
    plan: SchedulerEdits<'a>,
    used: Cell<bool>,
}

pub(in crate::world) fn prepare_scheduler_expiry<'source, C: FnMut() -> bool>(
    original: &'source ReservedValue<PaidCognitionOriginals<'source>>,
    expiry: &ReservedValue<ContinuationExpiryBatch<'_>>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<ReservedValue<PreparedSchedulerExpiry<'source>>>> {
    ctx.contribute(|ctx| {
        if !original.uses_budget(ctx.memory_budget())
            || !expiry.uses_budget(ctx.memory_budget())
            || !std::ptr::eq(original.scheduler(), expiry.scheduler)
            || expiry.is_empty()
        {
            return Err(PagedActionError::Invalid(LIMIT));
        }
        let raw = original.raw();
        let (plan, fee) = prepare(
            raw.scheduler().value(),
            original.scheduler(),
            expiry,
            maximum,
            ctx,
        )?;
        if plan.edits.is_empty() && plan.removed_active.is_empty() {
            return Ok(None);
        }
        Ok(Some(fee.retain(PreparedSchedulerExpiry {
            raw,
            plan,
            used: Cell::new(false),
        })))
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

fn prepare<'a, C: FnMut() -> bool>(
    raw: &'a Value,
    scheduler: &CognitionScheduler,
    expiry: &[ContinuationExpiry<'_>],
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(
    SchedulerEdits<'a>,
    oasis7_proto::memory_budget::MemoryReservation,
)> {
    ctx.qualify_owned_control_allocations()?;
    let capacity = edit_capacity(raw, ctx)?;
    let bytes = sum(
        sum(
            product(capacity, size_of::<SchedulerEdit<'_>>())?,
            product(expiry.len(), size_of::<u64>())?,
        )?,
        size_of::<PreparedSchedulerExpiry<'_>>(),
    )?;
    let available = maximum.checked_sub(bytes).ok_or_else(allocation)?;
    let owner = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let phase = admit_json_render(scheduler, available, ctx)?;
    let mut after = scheduler.snapshot_json();
    let object = after
        .as_object_mut()
        .ok_or(PagedActionError::Invalid("tick scheduler native JSON"))?;
    let mut removed_active = vector(expiry.len())?;
    expire_native_buckets(object, expiry, &mut removed_active, ctx)?;
    let after = retain_json_image(phase, after, ctx)?;
    let mut edits = vector(capacity)?;
    if let Some(raw) = raw.as_object() {
        let after = after.as_object().expect("closed native scheduler");
        prepare_object_edits(raw, after, &removed_active, &mut edits, ctx)?;
        pay_deferred_probes(raw, after, &edits, !removed_active.is_empty(), ctx)?;
    } else {
        // Serde accepts the old positional struct form. Native snapshot
        // output is always an object, so this is one authenticated root edit.
        edits.push(SchedulerEdit::ReplaceRoot);
        removed_active.clear();
    }
    ctx.charge_work(1, 0)?;
    Ok((
        SchedulerEdits {
            after,
            edits,
            removed_active,
        },
        owner,
    ))
}

fn edit_capacity<C: FnMut() -> bool>(
    raw: &Value,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    ctx.charge_work(16, 128)?;
    let Some(raw) = raw.as_object() else {
        return Ok(1);
    };
    let mut cap = sum(raw.len(), 1)?;
    for name in MAP_BUCKETS {
        pay_lookup(raw.len(), name, ctx)?;
        cap = sum(
            cap,
            raw.get(name).and_then(Value::as_object).map_or(0, Map::len),
        )?;
    }
    pay_lookup(raw.len(), "active", ctx)?;
    sum(
        cap,
        raw.get("active")
            .and_then(Value::as_array)
            .map_or(0, Vec::len),
    )
}

fn pay_lookup<C: FnMut() -> bool>(
    count: usize,
    key: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    let height = (usize::BITS - count.max(1).leading_zeros()) as usize;
    let probes = product(height + 1, 24)?;
    ctx.charge_work(probes as u64, product(probes, key.len())? as u64)?;
    Ok(())
}

fn remove_member<C: FnMut() -> bool>(
    object: &mut Map<String, Value>,
    bucket: &str,
    key: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    pay_lookup(object.len(), bucket, ctx)?;
    let map = object
        .get_mut(bucket)
        .and_then(Value::as_object_mut)
        .ok_or(PagedActionError::Invalid("tick scheduler native bucket"))?;
    pay_lookup(map.len(), key, ctx)?;
    if map.remove(key).is_none() {
        return Err(PagedActionError::Invalid(
            "tick scheduler expiry wake source",
        ));
    }
    Ok(())
}

fn expire_native_buckets<C: FnMut() -> bool>(
    object: &mut Map<String, Value>,
    expiry: &[ContinuationExpiry<'_>],
    removed_active: &mut Vec<u64>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    for edit in expiry {
        ctx.charge_work(128, 0)?;
        match edit.removed_wake {
            None => {}
            Some((ExpiryWakeBucket::InFlight, wake)) => {
                remove_member(object, "in_flight", &wake.wake_id, ctx)?;
            }
            Some((ExpiryWakeBucket::Backpressure, wake)) => {
                remove_member(object, "backpressure", &wake.wake_id, ctx)?;
                remove_member(object, "backpressure_priority", &wake.wake_id, ctx)?;
            }
            Some((ExpiryWakeBucket::Active(index), wake)) => {
                pay_lookup(object.len(), "active", ctx)?;
                ctx.charge_work(16, 4 * wake.wake_id.len() as u64)?;
                let row = object
                    .get("active")
                    .and_then(|active| active.get(index))
                    .and_then(Value::as_object);
                if let Some(row) = row {
                    pay_lookup(row.len(), "wake_id", ctx)?;
                }
                let id = row
                    .and_then(|row| row.get("wake_id"))
                    .and_then(Value::as_str);
                if id != Some(wake.wake_id.as_str()) {
                    return Err(PagedActionError::Invalid(
                        "tick scheduler expiry active ordinal",
                    ));
                }
                let index = u64::try_from(index).map_err(|_| allocation())?;
                let height = (usize::BITS - removed_active.len().max(1).leading_zeros()) as usize;
                ctx.charge_work((height + 1) as u64, (8 * (height + 1)) as u64)?;
                let slot =
                    removed_active
                        .binary_search(&index)
                        .err()
                        .ok_or(PagedActionError::Invalid(
                            "duplicate tick scheduler expiry ordinal",
                        ))?;
                let shifted = removed_active.len() - slot;
                ctx.charge_work(
                    (shifted + 1) as u64,
                    product(shifted, size_of::<u64>())? as u64,
                )?;
                removed_active.insert(slot, index);
            }
        }
    }
    pay_lookup(object.len(), "active", ctx)?;
    let active = object
        .get_mut("active")
        .and_then(Value::as_array_mut)
        .ok_or(PagedActionError::Invalid(
            "tick scheduler native active bucket",
        ))?;
    ctx.charge_work(
        sum(active.len(), 1)? as u64,
        product(active.len(), size_of::<Value>())? as u64,
    )?;
    let mut removed = removed_active.iter().copied().peekable();
    let mut ordinal = 0u64;
    active.retain(|_| {
        let keep = removed.next_if_eq(&ordinal).is_none();
        ordinal += 1;
        keep
    });
    pay_lookup(object.len(), "backpressure", ctx)?;
    let count = object
        .get("backpressure")
        .and_then(Value::as_object)
        .ok_or(PagedActionError::Invalid(
            "tick scheduler native backpressure bucket",
        ))?
        .len();
    pay_lookup(object.len(), "backpressure_count", ctx)?;
    *object
        .get_mut("backpressure_count")
        .expect("native snapshot includes count") =
        Value::from(u64::try_from(count).map_err(|_| allocation())?);
    Ok(())
}

fn prepare_object_edits<'a, C: FnMut() -> bool>(
    raw: &'a Map<String, Value>,
    after: &Map<String, Value>,
    removed: &[u64],
    edits: &mut Vec<SchedulerEdit<'a>>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    for (name, before) in raw {
        pay_lookup(after.len(), name, ctx)?;
        match (name.as_str(), after.get(name)) {
            ("active", Some(after)) => {
                prepare_active_edits(before, after, removed, edits, ctx)?;
            }
            (_, Some(after)) if MAP_BUCKETS.contains(&name.as_str()) => {
                let bucket = MAP_BUCKETS
                    .iter()
                    .copied()
                    .find(|bucket| *bucket == name.as_str())
                    .expect("named scheduler bucket");
                prepare_bucket_edits(bucket, before, after, edits, ctx)?;
            }
            (_, Some(after)) if same_json(before, after, 0, ctx)? => {}
            _ => edits.push(SchedulerEdit::Member {
                bucket: None,
                name,
                present: true,
            }),
        }
    }
    // This is the only top-level field not required by typed deserialization.
    pay_lookup(raw.len(), "backpressure_count", ctx)?;
    if !raw.contains_key("backpressure_count") {
        edits.push(SchedulerEdit::Member {
            bucket: None,
            name: "backpressure_count",
            present: false,
        });
    }
    Ok(())
}

// The overlay will revisit the immutable private image after these graph
// edits are planned. Account for each exact target, including absent members.
fn pay_deferred_probes<C: FnMut() -> bool>(
    raw: &Map<String, Value>,
    after: &Map<String, Value>,
    edits: &[SchedulerEdit<'_>],
    removes_active: bool,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    for edit in edits {
        ctx.charge_work(1, 0)?;
        match *edit {
            SchedulerEdit::ReplaceRoot => {}
            SchedulerEdit::Active { .. } => {
                pay_lookup(after.len(), "active", ctx)?;
                ctx.charge_work(1, 0)?;
            }
            SchedulerEdit::Member {
                bucket: Some(bucket),
                name,
                ..
            } => {
                // This pass finds the bucket size. The second lookup is the
                // overlay's lookup, followed by the actual member comparison.
                pay_lookup(after.len(), bucket, ctx)?;
                let entries = after
                    .get(bucket)
                    .and_then(Value::as_object)
                    .map_or(0, Map::len);
                pay_lookup(after.len(), bucket, ctx)?;
                pay_lookup(entries, name, ctx)?;
            }
            SchedulerEdit::Member {
                bucket: None, name, ..
            } => {
                pay_lookup(after.len(), name, ctx)?;
            }
        }
    }
    if removes_active {
        pay_lookup(raw.len(), "active", ctx)?;
    }
    Ok(())
}

fn prepare_active_edits<'a, C: FnMut() -> bool>(
    raw: &Value,
    after: &Value,
    removed: &[u64],
    edits: &mut Vec<SchedulerEdit<'a>>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    let raw = raw
        .as_array()
        .ok_or(PagedActionError::Invalid("tick scheduler original active"))?;
    let after = after
        .as_array()
        .ok_or(PagedActionError::Invalid("tick scheduler resulting active"))?;
    let mut removed = removed.iter().copied().peekable();
    let mut survivors = after.iter().enumerate();
    for (index, value) in raw.iter().enumerate() {
        ctx.charge_work(1, 0)?;
        let original = u64::try_from(index).map_err(|_| allocation())?;
        if removed.next_if_eq(&original).is_some() {
            continue;
        }
        let (index, after) = survivors.next().ok_or(PagedActionError::Invalid(
            "tick scheduler survivor sequence",
        ))?;
        if !same_json(value, after, 0, ctx)? {
            edits.push(SchedulerEdit::Active {
                original,
                after: index,
            });
        }
    }
    if survivors.next().is_some() || removed.next().is_some() {
        return Err(PagedActionError::Invalid("tick scheduler survivor length"));
    }
    Ok(())
}

fn prepare_bucket_edits<'a, C: FnMut() -> bool>(
    bucket: &'static str,
    raw: &'a Value,
    after: &Value,
    edits: &mut Vec<SchedulerEdit<'a>>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    let raw = raw
        .as_object()
        .ok_or(PagedActionError::Invalid("tick scheduler original bucket"))?;
    let after = after
        .as_object()
        .ok_or(PagedActionError::Invalid("tick scheduler resulting bucket"))?;
    for (name, before) in raw {
        pay_lookup(after.len(), name, ctx)?;
        if let Some(after) = after.get(name)
            && same_json(before, after, 0, ctx)?
        {
            continue;
        }
        // Normalizing the typed bucket can discard raw wake fields, but
        // expiry never creates a new outer wake or priority entry.
        edits.push(SchedulerEdit::Member {
            bucket: Some(bucket),
            name,
            present: true,
        });
    }
    Ok(())
}

#[path = "paid_cognition_scheduler_write_overlay.rs"]
pub(in crate::world) mod overlay;

#[cfg(test)]
#[path = "paid_cognition_scheduler_writes_tests.rs"]
pub(super) mod tests;
