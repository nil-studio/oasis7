//! Prepare the original terminal authorization immediately after its paid FIFO result.
use super::super::{FrontData, PublishedActionResult, TickFrame};
use crate::world::{
    control_prepare::SafeAlternativeWork, effect_event_stage::StageError,
    paged_actions::PagedActionError, paid_diagnostic, safe_alternative::terminal::inspect,
    world_service::paged_safe_alternative_replay::Work,
};
use crate::{CausedBy, WorldError};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_world_state::control_page_cbor::{
    CapabilityAuthorizationEventParts, ControlPageContext, OwnedTickEvent, WorldEventBodyParts,
};

use super::super::super::{Admitted, Update};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use serde_json::Value;
struct PreparedTerminal {
    event: OwnedTickEvent,
    update: Update<Value>,
}

type Result<T> = std::result::Result<T, PagedActionError>;
const TERMINAL: &str = "SafeAlternative terminal preparation";

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(super) fn latest_safe_terminal(&self, key: &str) -> Result<Option<&Value>> {
        self.contribute(|ctx| {
            let rows = &self.commands.updates.safe_alternatives;
            super::pay_lookup(rows.len(), key, ctx)?;
            Ok(rows.get(key).map(|v| &v.value))
        })
    }

    pub(in super::super) fn publish_safe_terminal(
        &mut self,
        front: &FrontData,
        result: &PublishedActionResult,
        maximum: usize,
    ) -> Result<()> {
        let Some(PreparedTerminal { event, update }) = self.prepare_safe_terminal(
            front,
            PublishedActionResult {
                id: result.id,
                index: result.index,
            },
            maximum,
        )?
        else {
            return Ok(());
        };
        let control = self.control;
        let updates = &mut self.commands.updates;
        control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| ctx.contribute(|ctx| updates.replace_safe(update, ctx)))
        })?;
        self.commands.refresh_root(self.base, control, maximum)?;
        self.commands
            .stage
            .as_mut()
            .ok_or(PagedActionError::Invalid(TERMINAL))?
            .append_safe_terminal(control, event)?;
        Ok(())
    }

    fn prepare_safe_terminal(
        &self,
        front: &FrontData,
        result: PublishedActionResult,
        maximum: usize,
    ) -> Result<Option<PreparedTerminal>> {
        let action_id = front.original.id;
        let source = self.base.capability_revocation_state();
        let record = self.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, 0)?;
            if !front.original.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid(TERMINAL));
            }
            let mut work = Work { ctx };
            for (key, record) in &source.safe_alternatives {
                work.next()?;
                let auth = work.field(record, "authorization")?;
                if work.field(auth, "action_id")?.as_u64() == Some(action_id) {
                    return Ok(Some((key.as_str(), record)));
                }
            }
            Ok(None)
        })?;
        let Some((key, record)) = record else {
            return Ok(None);
        };
        let record = self.latest_safe_terminal(key)?.unwrap_or(record);
        let stage = self
            .commands
            .stage
            .as_ref()
            .ok_or(PagedActionError::Invalid(TERMINAL))?;
        let meta = stage.module_event_metadata();
        stage.with_private_tick_event(self.control, result.index, |event, ctx| {
            ctx.charge_work(4, 0)?;
            if event.id != result.id
                || event.time != meta.time
                || event.caused_by != Some(CausedBy::Action(action_id))
            {
                return terminal_error("outcome_unknown", maximum, ctx);
            }
            let mut work = Work { ctx };
            let rejection = match inspect(record, action_id, event, &mut work)? {
                Ok(reason) => reason,
                Err(reason) => return terminal_error(reason, maximum, work.ctx),
            };
            let previous = work.field(record, "outcome")?;
            let (outcome, mut render) =
                render_outcome(action_id, result.id, rejection, maximum, work.ctx)?;
            if !previous.is_null()
                && !crate::world::paid_json_image::same_json(previous, &outcome, 0, work.ctx)?
            {
                return terminal_error("identity_conflict", maximum, work.ctx);
            }
            // Match the Hot substitutions in the one addressed record, keeping
            // its signed binding and the complete prior request history.
            let bytes = crate::world::effect_event_stage::EffectEventStage::json_clone_allocation(
                record, 0, work.ctx,
            )?
            .checked_add(size_of::<Value>() + 64)
            .ok_or(PagedActionError::Invalid(TERMINAL))?;
            if bytes
                .checked_add(render.bytes())
                .is_none_or(|n| n > maximum)
            {
                return Err(PagedActionError::Invalid(TERMINAL));
            }
            work.ctx
                .charge_work(bytes as u64, (bytes as u64).saturating_mul(8))?;
            let mut fee = work
                .ctx
                .memory_budget()
                .reserve(bytes, MemoryClass::Ordinary)?;
            fee.merge(&mut render).map_err(PagedActionError::Invalid)?;
            let mut next = record.clone();
            let invalid = || PagedActionError::Invalid(TERMINAL);
            *next.get_mut("outcome").ok_or_else(invalid)? = outcome;
            *next.get_mut("state").ok_or_else(invalid)? = Value::from(if rejection.is_some() {
                "rejected"
            } else {
                "applied"
            });
            *next
                .get_mut("authorization")
                .and_then(|a| a.get_mut("state"))
                .ok_or_else(invalid)? = Value::from(if rejection.is_some() {
                "revoked"
            } else {
                "consumed"
            });
            let update = Update::new(key, Admitted::new(next, fee), work.ctx)?;
            let event = work.ctx.construct_tick_event_parts(
                meta,
                WorldEventBodyParts::CapabilityAuthorization(
                    CapabilityAuthorizationEventParts::SafeAlternativeOutcomeRecorded {
                        key,
                        action_id,
                        event_id: result.id,
                    },
                ),
                maximum,
            )?;
            Ok(Some(PreparedTerminal { event, update }))
        })
    }
}

// Match the native projected record exactly, including the complete rejection.
#[cfg(test)]
fn compatible_outcome<C: FnMut() -> bool>(
    previous: &serde_json::Value,
    action_id: u64,
    event_id: u64,
    reason: Option<&crate::RejectReason>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<bool> {
    let (expected, _fee) = render_outcome(action_id, event_id, reason, maximum, ctx)?;
    crate::world::paid_json_image::same_json(previous, &expected, 0, ctx)
}
fn render_outcome<C: FnMut() -> bool>(
    action_id: u64,
    event_id: u64,
    reason: Option<&crate::RejectReason>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(Value, MemoryReservation)> {
    use crate::world::paid_json_image::admit_json_render;
    #[derive(serde::Serialize)]
    struct Outcome<'a> {
        status: &'static str,
        action_id: u64,
        event_id: u64,
        reason: Option<&'a crate::RejectReason>,
    }
    let outcome = Outcome {
        status: if reason.is_some() {
            "rejected"
        } else {
            "applied"
        },
        action_id,
        event_id,
        reason,
    };
    let fee = admit_json_render(&outcome, maximum, ctx)?;
    let expected =
        serde_json::to_value(outcome).map_err(|_| PagedActionError::Invalid(TERMINAL))?;
    Ok((expected, fee))
}

fn terminal_error<T, C: FnMut() -> bool>(
    reason: &'static str,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<T> {
    let (reason, fee) = paid_diagnostic::prepare(
        format_args!("{reason}"),
        std::mem::size_of::<WorldError>(),
        maximum,
        TERMINAL,
        ctx,
    )?;
    Err(StageError::PaidWorld {
        error: WorldError::DistributedValidationFailed { reason },
        _fee: fee,
    }
    .into())
}

#[cfg(test)]
mod tests {
    use super::super::super::build_factory::tests::with_frame;
    use super::{CausedBy, PublishedActionResult};
    use crate::world::safe_alternative::guard::tests::bound_fixture;
    use crate::{DomainEvent, RejectReason, WorldEventBody};

    #[test]
    fn terminal_retry_requires_the_exact_prior_result() {
        let (source, original) = bound_fixture();
        with_frame(
            source,
            || false,
            |frame, _| {
                let reason = RejectReason::RuleDenied {
                    notes: vec!["changed".into()],
                };
                for denied in [false, true] {
                    let rejection = denied.then_some(&reason);
                    let mut previous = serde_json::json!({
                        "status": if denied { "rejected" } else { "applied" },
                        "action_id": original.id, "event_id": 7, "reason": rejection,
                    });
                    frame
                        .contribute(|ctx| {
                            assert!(super::compatible_outcome(
                                &previous,
                                original.id,
                                7,
                                rejection,
                                1 << 20,
                                ctx
                            )?);
                            assert!(!super::compatible_outcome(
                                &previous,
                                original.id,
                                8,
                                rejection,
                                1 << 20,
                                ctx
                            )?);
                            previous["reason"] = serde_json::json!({"unexpected": true});
                            assert!(!super::compatible_outcome(
                                &previous,
                                original.id,
                                7,
                                rejection,
                                1 << 20,
                                ctx
                            )?);
                            Ok(())
                        })
                        .unwrap();
                }
            },
        );
    }

    #[test]
    fn paid_terminal_preparation_matches_native_applied_and_denied_events() {
        const MAXIMUM: usize = 8 << 20;
        for refused in [false, true] {
            let (source, original) = bound_fixture();
            let mut hot = source.clone();
            with_frame(
                source,
                || false,
                |frame, _| {
                    let front = frame
                        .next_governance_front(MAXIMUM, MAXIMUM)
                        .unwrap()
                        .unwrap();
                    assert_eq!(*front.original, original);
                    hot.state.time = frame.clock.time();
                    hot.append_action_accepted_event(&original).unwrap();
                    let crate::Action::MoveAgent { to, .. } = &original.action else {
                        panic!("expected a movement candidate")
                    };
                    let forbidden = ["20:0:0".to_owned()];
                    let locations: &[String] = if refused { &forbidden } else { &[] };
                    let event = frame
                        .prepare_actor(&front, None, locations, MAXIMUM)
                        .unwrap()
                        .unwrap();
                    let published = frame.publish_actor_action(&front, event, MAXIMUM).unwrap();
                    let reference = if refused {
                        let note = crate::world::movement_plan::with_forbidden_movement_note(
                            *to,
                            std::fmt::format,
                        );
                        WorldEventBody::Domain(DomainEvent::ActionRejected {
                            action_id: original.id,
                            reason: RejectReason::RuleDenied { notes: vec![note] },
                        })
                    } else {
                        hot.action_to_event(&original).unwrap()
                    };
                    assert_eq!(
                        frame
                            .commands
                            .stage
                            .as_ref()
                            .unwrap()
                            .indexed_lifecycle_fields_for_test()
                            .2[published.index]
                            .body,
                        reference
                    );
                    let hot_id = hot
                        .append_event(reference, Some(CausedBy::Action(original.id)))
                        .unwrap();
                    assert_eq!(published.id, hot_id);
                    hot.finalize_safe_alternative(&original, hot_id).unwrap();
                    let invalid_slot = PublishedActionResult {
                        id: hot_id,
                        index: usize::MAX,
                    };
                    let paid = frame
                        .prepare_safe_terminal(&front, published, MAXIMUM)
                        .unwrap()
                        .unwrap();
                    assert_eq!(Some(paid.event.value()), hot.journal.events.last());
                    assert!(
                        frame
                            .prepare_safe_terminal(&front, invalid_slot, MAXIMUM)
                            .is_err()
                    );
                },
            );
        }
    }
}
