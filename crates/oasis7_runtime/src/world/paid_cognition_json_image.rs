//! Paid temporary native JSON rendering for closed Cognition and terminal outcome DTOs.
use crate::world::paged_actions::PagedActionError;
use oasis7_proto::memory_budget::{
    MemoryClass, MemoryReservation, ReservedValue, requested_btree_bytes,
};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use serde::Serialize;
use serde_json::Value;
use std::mem::size_of;

const LIMIT: &str = "tick cognition JSON after-image allocation";
type Result<T> = std::result::Result<T, PagedActionError>;

fn allocation() -> PagedActionError {
    PagedActionError::Invalid(LIMIT)
}

fn sum(left: usize, right: usize) -> Result<usize> {
    left.checked_add(right).ok_or_else(allocation)
}

fn product(left: usize, right: usize) -> Result<usize> {
    left.checked_mul(right).ok_or_else(allocation)
}

fn btree(entries: usize) -> Result<usize> {
    requested_btree_bytes::<String, Value>(entries).ok_or_else(allocation)
}

/// Call only with a closed native serde model and the repository's
/// pinned JSON allocation layout. Allow one extra small scalar map member.
pub(super) fn admit_json_render<T: Serialize, C: FnMut() -> bool>(
    source: &T,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<MemoryReservation> {
    let mut visits = 0usize;
    let mut text_bytes = 0usize;
    let walked = oasis7_client_api::world_service_correlation::prepay_json_source_scan_v1(
        source,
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
            "tick cognition native field walk",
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
    let fee = ctx.memory_budget().reserve(size, MemoryClass::Ordinary)?;
    let height = (usize::BITS - events.leading_zeros()) as usize;
    let comparisons = product(events, (height + 1) * 12)?;
    ctx.charge_work(comparisons as u64, product(comparisons, 256)? as u64)?;
    Ok(fee)
}

pub(super) fn retain_json_image<C: FnMut() -> bool>(
    mut phase: MemoryReservation,
    value: Value,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<Value>> {
    let actual = sum(size_of::<Value>(), live_children(&value, 0, ctx)?)?;
    let retained = phase.split(actual).map_err(|_| allocation())?;
    Ok(retained.retain(value))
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

pub(super) fn same_json<C: FnMut() -> bool>(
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
