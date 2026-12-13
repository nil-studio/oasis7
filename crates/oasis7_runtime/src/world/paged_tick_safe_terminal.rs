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

type Result<T> = std::result::Result<T, PagedActionError>;
const TERMINAL: &str = "SafeAlternative terminal preparation";

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // dark: #8600 installs the prepared authorization alongside its sparse record.
    pub(in super::super) fn prepare_safe_terminal(
        &self,
        front: &FrontData,
        result: PublishedActionResult,
        maximum: usize,
    ) -> Result<Option<OwnedTickEvent>> {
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
            if !compatible_outcome(previous, action_id, result.id, rejection, maximum, work.ctx)? {
                return terminal_error("identity_conflict", maximum, work.ctx);
            }
            Ok(Some(work.ctx.construct_tick_event_parts(
                meta,
                WorldEventBodyParts::CapabilityAuthorization(
                    CapabilityAuthorizationEventParts::SafeAlternativeOutcomeRecorded {
                        key,
                        action_id,
                        event_id: result.id,
                    },
                ),
                maximum,
            )?))
        })
    }
}

// Match the native projected record exactly, including the complete rejection.
fn compatible_outcome<C: FnMut() -> bool>(
    previous: &serde_json::Value,
    action_id: u64,
    event_id: u64,
    reason: Option<&crate::RejectReason>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<bool> {
    use crate::world::paid_json_image::{admit_json_render, same_json};
    if previous.is_null() {
        return Ok(true);
    }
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
    let _fee = admit_json_render(&outcome, maximum, ctx)?;
    let expected =
        serde_json::to_value(outcome).map_err(|_| PagedActionError::Invalid(TERMINAL))?;
    same_json(previous, &expected, 0, ctx)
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
                    assert_eq!(Some(paid.value()), hot.journal.events.last());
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
