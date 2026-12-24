//! SafeAlternative registry replay retains its existing Hot allocation contract.
//! Only the Scheduler action graph is migrated here; this is not full-H qualification.
use super::super::capability_authorization_command_stage::IndexedCommandControl;
use super::super::control_prepare::{
    SafeAlternativePlan, SafeAlternativeWork, safe_alternative_plan,
};
use super::super::effect_event_stage::{EffectEventStage, StageError};
use super::super::paged_actions::PagedActionError;
use super::super::{World, WorldError};
use crate::{Action, ActionEnvelope, CapabilityAuthorizationEvent};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::MemoryClass;
use oasis7_runtime_paged_plan::world::paged_safe_alternative_position as position;
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, IndexedActionEdit, edit_indexed_actions, indexed_action_count,
    read_action_owner_metadata, write_action_owner_metadata,
};
use serde_json::Value;

fn size(value: usize, multiplier: usize, extra: usize) -> Result<usize, PagedActionError> {
    value
        .checked_mul(multiplier)
        .and_then(|n| n.checked_add(extra))
        .ok_or(PagedActionError::Invalid(
            "safe alternative allocation overflow",
        ))
}
// IndexedAction metadata/index decoders accept at most 8192 raw bytes. An
// unknown field can appear in serde's owned diagnostic: six escaped bytes per
// input byte, geometric String growth, plus fixed error/expected-field shells.
// No external source error is classified by its text or Tree/State wrapper.
fn scheduler<T, C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    f: impl FnOnce(
        &mut ControlPageContext<'_, C>,
    ) -> Result<T, oasis7_world_state::control_page_cbor::ControlPageError>,
) -> Result<T, PagedActionError> {
    let _diagnostic = ctx
        .memory_budget()
        .reserve(16 * 8192 + 4096, MemoryClass::Ordinary)?;
    match f(ctx) {
        Err(oasis7_world_state::control_page_cbor::ControlPageError::Decode(error)) => {
            drop(error);
            Err(PagedActionError::Invalid(
                "safe alternative Scheduler structure",
            ))
        }
        result => result.map_err(Into::into),
    }
}
pub(in crate::world) struct Work<'a, 'io, C> {
    pub(in crate::world) ctx: &'a mut ControlPageContext<'io, C>,
}
impl<C: FnMut() -> bool> SafeAlternativeWork for Work<'_, '_, C> {
    type Error = PagedActionError;
    fn field<'a>(&mut self, value: &'a Value, key: &str) -> Result<&'a Value, Self::Error> {
        let count = value.as_object().map_or(0, |map| map.len());
        let levels = usize::BITS - count.max(1).leading_zeros();
        let steps = 12 * u64::from(levels);
        self.ctx
            .charge_work(steps, steps.saturating_mul((key.len() * 2) as u64))?;
        Ok(&value[key])
    }
    fn next(&mut self) -> Result<(), Self::Error> {
        self.ctx.charge_work(1, 0)?;
        Ok(())
    }
    fn text_equal(&mut self, left: &str, right: &str) -> Result<bool, Self::Error> {
        self.ctx
            .charge_work(1, left.len().min(right.len()) as u64)?;
        Ok(left == right)
    }
    fn equal(&mut self, left: &Value, right: &Value) -> Result<bool, Self::Error> {
        EffectEventStage::json_clone_allocation(left, 0, self.ctx)?;
        EffectEventStage::json_clone_allocation(right, 0, self.ctx)?;
        Ok(left == right)
    }
    fn position(
        &mut self,
        value: &Value,
    ) -> Result<oasis7_agent_api::world_action::GeoPos, Self::Error> {
        // The borrowed adapter skips ignored graphs and never constructs untagged
        // Content for invalid coordinate children. Original root diagnostics may
        // contain a full escaped string; retain that credit with the error.
        // Only root identifiers and scalar coordinates are examined by the
        // original derive. Ignored nested values are never walked or copied.
        match value {
            Value::Object(map) => {
                self.ctx.charge_work(map.len() as u64 + 1, 0)?;
                for key in map.keys() {
                    // Both the measuring iterator and the original derive iterator
                    // traverse tree nodes; field dispatch and comparisons are additional.
                    self.ctx.charge_work(16, size(key.len(), 4, 0)? as u64)?;
                }
            }
            Value::Array(rows) => self.ctx.charge_work(rows.len().min(4) as u64 + 1, 0)?,
            _ => self.ctx.charge_work(1, 0)?,
        }
        // Debug escapes expand a byte by at most six, fmt may grow its String
        // geometrically, and WorldError::from retains that message while making
        // a second String. 32*n covers both live capacities (plus fixed shells).
        let bytes = size(value.as_str().map_or(0, str::len), 32, 4096)?;
        self.ctx.charge_work(bytes as u64, bytes as u64)?;
        let fee = self
            .ctx
            .memory_budget()
            .reserve(bytes, MemoryClass::Ordinary)?;
        match position::decode(value) {
            Ok(value) => Ok(value),
            Err(error) => Err(StageError::PaidWorld {
                error: error.into(),
                _fee: fee,
            }
            .into()),
        }
    }
    fn missing(&mut self) -> Self::Error {
        // Reserve and work precede the owned diagnostic.
        let result = (|| -> Result<Self::Error, Self::Error> {
            self.ctx.charge_work(1, 128)?;
            let fee = self
                .ctx
                .memory_budget()
                .reserve(4096, MemoryClass::Ordinary)?;
            Ok(StageError::PaidWorld {
                error: WorldError::CapabilityAuthorizationDenied {
                    reason: "safe alternative candidate missing during control preparation".into(),
                },
                _fee: fee,
            }
            .into())
        })();
        result.unwrap_or_else(|error| error)
    }
}
impl World {
    pub(in crate::world) fn apply_indexed_safe_alternative<R, W, C>(
        &mut self,
        event: &CapabilityAuthorizationEvent,
        control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        maximum_original: usize,
    ) -> Result<(), PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        control.with_io(|tx, source, sink, ctx| tx.contribute(|tx| ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let mut metadata = scheduler(ctx, |ctx| read_action_owner_metadata(tx, source, ctx))?;
                let original_metadata = metadata;
            if metadata.next_id != self.next_action_id || metadata.era != self.next_action_id_era
                || metadata.evicted != self.runtime_backpressure_stats.pending_actions_evicted {
                return Err(PagedActionError::Invalid("safe alternative Scheduler metadata"));
            }
            // Existing signed registry projection is deliberately the same Hot
            // kernel. It neither installs nor clones the World or Scheduler.
            let (key, record, outcome) = match event {
                CapabilityAuthorizationEvent::SafeAlternativeCommandRecorded { signed } => {
                    let (key, record) = self.project_safe_alternative(signed).map_err(|reason| WorldError::DistributedValidationFailed { reason })?;
                    (key, record, false)
                }
                CapabilityAuthorizationEvent::SafeAlternativeOutcomeRecorded { key, action_id, event_id } =>
                    (key.clone(), self.safe_alternative_outcome_projection(key, *action_id, *event_id)?, true),
                _ => return Err(PagedActionError::Invalid("not a safe alternative event")),
            };
            let previous = if outcome { None } else { self.capability_revocation_state.safe_alternatives.get(&key) };
            let plan = safe_alternative_plan(previous, &record, &mut Work { ctx })?;
            match plan {
                SafeAlternativePlan::None => {}
                SafeAlternativePlan::RemoveId(id) => { scheduler(ctx, |ctx| edit_indexed_actions(tx, source, sink, ctx, IndexedActionEdit::RemoveId(id), maximum_original))?; }
                SafeAlternativePlan::Move { id, agent, to } => {
                    let (expected, next, era) = Self::preview_rolling_sequence_id(metadata.next_id, metadata.era);
                    if id != expected {
                        ctx.charge_work(1, 128)?;
                        let fee = ctx.memory_budget().reserve(4096, MemoryClass::Ordinary)?;
                        return Err(StageError::PaidWorld { error: WorldError::CapabilityAuthorizationDenied { reason: "safe alternative action allocator changed during control preparation".into() }, _fee: fee }.into());
                    }
                    ctx.charge_work(1, agent.len() as u64)?;
                    let fee = ctx.memory_budget().reserve(size(agent.len(), 1, std::mem::size_of::<ActionEnvelope>())?, MemoryClass::Ordinary)?;
                    let original = ActionEnvelope { id, action: Action::MoveAgent { agent_id: agent.into(), to }, governance_authorization: None, committed_recipe_origin: None };
                    if let Action::MoveAgent { agent_id, .. } = &original.action
                        && agent_id.capacity() != agent.len() {
                        return Err(PagedActionError::Invalid("safe alternative String capacity"));
                    }
                    scheduler(ctx, |ctx| edit_indexed_actions(tx, source, sink, ctx, IndexedActionEdit::Append(&original), maximum_original))?;
                    metadata.next_id = next; metadata.era = era;
                    while scheduler(ctx, |ctx| indexed_action_count(tx, source, ctx))? > self.runtime_memory_limits.max_pending_actions.max(1) as u64 {
                        scheduler(ctx, |ctx| edit_indexed_actions(tx, source, sink, ctx, IndexedActionEdit::PopFront, maximum_original))?;
                        metadata.evicted = metadata.evicted.saturating_add(1);
                    }
                    drop(original); drop(fee);
                }
            }
            if metadata != original_metadata {
                    scheduler(ctx, |ctx| write_action_owner_metadata(tx, source, sink, ctx, metadata))?;
                }
            self.capability_revocation_state.safe_alternatives.insert(key, record);
            self.next_action_id = metadata.next_id;
            self.next_action_id_era = metadata.era;
            self.runtime_backpressure_stats.pending_actions_evicted = metadata.evicted;
            Ok(())
        })))
    }
}

#[cfg(test)]
mod guard_work_tests {
    use super::*;
    use crate::world::safe_alternative::guard::{
        GuardFailure, GuardReadError, ordered_guard_with_work,
    };
    use oasis7_formal_protocol::incremental_value::ValueIoBudget;
    use oasis7_proto::memory_budget::MemoryBudget;
    use oasis7_wasm_abi::CanonicalCborWorkV1;
    use serde_json::json;
    use std::cell::Cell;

    #[test]
    fn guard_stops_on_paid_read_failure_and_keeps_static_refusal_distinct() {
        let cancelled = Cell::new(false);
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        };
        let mut ctx = ControlPageContext::new(
            &memory,
            &mut io,
            CanonicalCborWorkV1 {
                visits_remaining: 1_000_000,
                bytes_remaining: 1 << 20,
                max_depth: 64,
                max_map_keys: 4096,
                max_key_bytes: 1024,
            },
            1000,
            || cancelled.get(),
        )
        .unwrap();
        let expired = json!({
            "authorization": {"action_id": 7, "state": "bound"},
            "state": "execution_bound",
            "confirmation": {"valid_until_tick": 9},
        });
        let run = |ctx: &mut ControlPageContext<'_, _>| {
            ordered_guard_with_work(
                [&expired],
                7,
                9,
                &mut Work { ctx },
                |_, _, _| -> Result<(), ()> { panic!("expired scope read") },
                |_, _, _| -> Result<(), ()> { panic!("expired typed action read") },
            )
        };
        assert!(matches!(
            run(&mut ctx),
            Err(GuardReadError::Decision(GuardFailure::Static(
                "authorization_expired_or_revoked"
            )))
        ));
        assert!(!ctx.is_poisoned());
        cancelled.set(true);
        assert!(matches!(run(&mut ctx), Err(GuardReadError::Work(_))));
    }
}
