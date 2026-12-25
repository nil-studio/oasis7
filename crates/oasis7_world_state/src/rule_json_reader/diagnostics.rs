//! Shared rule JSON diagnostic budget helpers (`P5-D` core in `oasis7_world_state_effects`).
use crate::control_page_cbor::{ControlPageContext, ControlPageError};
use oasis7_proto::memory_budget::MemoryReservation;
pub(super) use oasis7_world_state_effects::rule_json_diagnostics::{
    RULE_SCHEMA_BYTES, SAFE_ALTERNATIVE_SCHEMA_BYTES, enum_schema, schema_words,
};
use serde_json::Value;

type ControlResult<T> = std::result::Result<T, ControlPageError>;

pub(super) fn prepare_for_schema<C: FnMut() -> bool>(
    value: &Value,
    ctx: &mut ControlPageContext<'_, C>,
    depth: usize,
    schema_bytes: usize,
) -> ControlResult<MemoryReservation> {
    oasis7_world_state_effects::rule_json_diagnostics::prepare_for_schema(
        value,
        &mut ctx.0,
        depth,
        schema_bytes,
    )
}

pub(super) fn prepare<C: FnMut() -> bool>(
    value: &Value,
    ctx: &mut ControlPageContext<'_, C>,
) -> ControlResult<MemoryReservation> {
    oasis7_world_state_effects::rule_json_diagnostics::prepare(value, &mut ctx.0)
}
