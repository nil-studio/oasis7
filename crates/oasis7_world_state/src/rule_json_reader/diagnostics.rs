//! Same-pool funding for the pinned Serde diagnostic graph and bridge errors.
//! No error is constructed before this phase has been admitted.
use super::*;
use crate::control_page_cbor::{ControlPageContext, ControlPageError};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use std::mem::size_of;
type ControlResult<T> = std::result::Result<T, ControlPageError>;
fn limited() -> ControlPageError {
    oasis7_formal_protocol::incremental_value::ValueTreeError::ResourceLimited(
        "rule diagnostic allocation",
    )
    .into()
}
fn add(a: usize, b: usize) -> ControlResult<usize> {
    a.checked_add(b).ok_or_else(limited)
}
fn mul(a: usize, b: usize) -> ControlResult<usize> {
    a.checked_mul(b).ok_or_else(limited)
}

// ErrorImpl is { ErrorCode, usize line, usize column }. In the qualified
// serde_json source the largest non-I/O code is Message(Box<str>), plus its
// discriminant. IO is not produced by this closed in-memory Rule reader.
const ERROR_ROOT_BYTES: usize = size_of::<Box<str>>() + 3 * size_of::<usize>();
// Decimal/u64/i64 formatting is <=20 bytes; finite f64 Display is <=327.
// Three scalar/coordinate wrappers and their fixed explanatory text fit here.
// Arbitrary guest strings and schema lists are added separately, not hidden in it.
const SCALAR_TEXT_BYTES: usize = 1024;

// Both ceilings are checked for every generated or local schema declaration
// by the reader macros. A future schema expansion cannot silently exceed them.
pub(super) const RULE_SCHEMA_BYTES: usize = 12_602;
pub(super) const SAFE_ALTERNATIVE_SCHEMA_BYTES: usize = 932;

pub(super) const fn schema_words(names: &[&str]) -> usize {
    let mut total = 0;
    let mut index = 0;
    while index < names.len() {
        total += 6 * names[index].len() + 4;
        index += 1;
    }
    total
}

pub(super) const fn enum_schema(
    name: &str,
    tag: &str,
    content: &str,
    variants: &[&str],
    payloads: &[usize],
) -> usize {
    let mut maximum = schema_words(variants);
    let mut index = 0;
    while index < payloads.len() {
        if payloads[index] > maximum {
            maximum = payloads[index];
        }
        index += 1;
    }
    6 * name.len()
        + 64
        + maximum
        + if tag.is_empty() { 0 } else { 6 * tag.len() + 4 }
        + if content.is_empty() {
            0
        } else {
            6 * content.len() + 4
        }
}

fn source_max<C: FnMut() -> bool>(
    value: &Value,
    ctx: &mut ControlPageContext<'_, C>,
    depth: usize,
) -> ControlResult<usize> {
    ctx.charge_work_at_depth(1, 0, depth)?;
    match value {
        Value::String(s) => {
            // Bound debug escaping and the possible formatting/copy passes,
            // in addition to this traversal. Length is read before content.
            ctx.charge_work_at_depth(1, mul(s.len(), 24)? as u64, depth)?;
            Ok(s.len())
        }
        Value::Array(values) => {
            ctx.charge_work_at_depth(add(values.len(), 1)? as u64, 0, depth)?;
            let mut maximum = 0;
            for value in values {
                maximum = maximum.max(source_max(value, ctx, add(depth, 1)?)?);
            }
            Ok(maximum)
        }
        Value::Object(values) => {
            let h = (usize::BITS - values.len().max(1).leading_zeros()) as usize;
            let steps = add(add(mul(values.len(), 2)?, mul(h, 2)?)?, 1)?;
            ctx.charge_work_at_depth(steps as u64, 0, depth)?;
            let mut maximum = 0;
            for (key, value) in values {
                ctx.charge_work_at_depth(1, mul(key.len(), 24)? as u64, depth)?;
                maximum = maximum
                    .max(key.len())
                    .max(source_max(value, ctx, add(depth, 1)?)?);
            }
            Ok(maximum)
        }
        _ => Ok(0),
    }
}

pub(crate) fn prepare_at_depth<C: FnMut() -> bool>(
    value: &Value,
    ctx: &mut ControlPageContext<'_, C>,
    depth: usize,
) -> ControlResult<MemoryReservation> {
    prepare_for_schema(value, ctx, depth, RULE_SCHEMA_BYTES)
}
pub(super) fn prepare_for_schema<C: FnMut() -> bool>(
    value: &Value,
    ctx: &mut ControlPageContext<'_, C>,
    depth: usize,
    schema_bytes: usize,
) -> ControlResult<MemoryReservation> {
    let maximum = source_max(value, ctx, depth)?;
    // One input-bearing scalar + the largest real schema field/variant list.
    // Debug UTF-8/control escaping has at most six output bytes/input byte.
    let text = add(add(mul(maximum, 6)?, schema_bytes)?, SCALAR_TEXT_BYTES)?;
    // String amortized growth + into_boxed_str shrinking can retain old/new
    // allocations, while a fixed Serde bridge marker coexists with the first
    // original error. Both ErrorImpl roots and four text capacities are held.
    let bytes = add(mul(text, 4)?, mul(ERROR_ROOT_BYTES, 2)?)?;
    ctx.memory_budget()
        .reserve(bytes, MemoryClass::Ordinary)
        .map_err(Into::into)
}

pub(super) fn prepare<C: FnMut() -> bool>(
    value: &Value,
    ctx: &mut ControlPageContext<'_, C>,
) -> ControlResult<MemoryReservation> {
    prepare_at_depth(value, ctx, 0)
}
