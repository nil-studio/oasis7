//! Prepare the paid original meta progression grant or typed refusal.
use super::{FrontData, TickFrame, agents::AgentRows};
use crate::world::{
    gameplay_meta_admission::{Denial, Grant, Read, admit},
    paged_actions::PagedActionError,
};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, DomainEventParts, OwnedTickDomainEvent, OwnedTickEnvelope,
    RejectReasonParts, TickTextList,
};

type Result<T> = std::result::Result<T, PagedActionError>;

struct Current<'a, 'world, 'ctx, C> {
    actors: &'a AgentRows<'world>,
    ctx: &'a mut ControlPageContext<'ctx, C>,
}

impl<C: FnMut() -> bool> Read for Current<'_, '_, '_, C> {
    type Error = PagedActionError;

    fn actor_exists(&mut self, id: &str) -> Result<bool> {
        self.actors.build_actor_exists(id, self.ctx)
    }

    fn read_text(&mut self, text: &str) -> Result<()> {
        Ok(self.ctx.charge_work(1, text.len() as u64)?)
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(super) fn prepare_meta_progress(
        &self,
        front: &FrontData,
        selected: Option<&OwnedTickEnvelope>,
        maximum: usize,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        self.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(2, 0)?;
            let action_id = front.original.id;
            if !front.original.uses_budget(ctx.memory_budget())
                || selected.is_some_and(|selected| {
                    !selected.uses_budget(ctx.memory_budget())
                        || selected.envelope().id != action_id
                })
            {
                return Err(PagedActionError::Invalid("ordinary meta progress source"));
            }
            let action = selected.map_or(&front.original.action, |selected| {
                &selected.envelope().action
            });
            let Some(grant) = Grant::from_action(action) else {
                return Ok(None);
            };
            let behavior = admit(
                grant,
                &mut Current {
                    actors: &self.agents,
                    ctx,
                },
            )?;
            let notes;
            let parts = match behavior {
                Ok(grant) => DomainEventParts::MetaProgressGranted {
                    operator_agent_id: grant.operator,
                    target_agent_id: grant.target,
                    track: grant.track,
                    points: grant.points,
                    achievement_id: grant.achievement,
                },
                Err(denial) => DomainEventParts::ActionRejected {
                    action_id,
                    reason: match denial {
                        Denial::Missing(agent_id) => RejectReasonParts::AgentNotFound { agent_id },
                        Denial::InvalidAmount(amount) => {
                            RejectReasonParts::InvalidAmount { amount }
                        }
                        Denial::Rule(note) => {
                            notes = [note];
                            RejectReasonParts::RuleDenied {
                                notes: TickTextList::Texts(&notes),
                            }
                        }
                    },
                },
            };
            Ok(Some(ctx.construct_tick_domain_event_body(parts, maximum)?))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::build_factory::tests::with_frame;
    use crate::{Action, AgentCell, DomainEvent, World, WorldEventBody, agent_state::AgentState};
    use oasis7_agent_api::world_action::GeoPos;

    #[test]
    fn meta_progress_preserves_native_first_rejection_and_negative_grant() {
        const CAP: usize = 1 << 20;
        let mut world = World::new();
        for id in ["operator", "recipient"] {
            world.state.agents.insert(
                id.into(),
                AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0),
            );
        }
        for (operator, target, track, points, achievement) in [
            ("missing", "not-there", "", 0, Some(" ")),
            ("operator", "not-there", "", 0, Some(" ")),
            ("operator", "recipient", " ", 0, Some(" ")),
            ("operator", "recipient", "track", 0, Some(" ")),
            ("operator", "recipient", "track", 1, Some(" ")),
            (
                "operator",
                "recipient",
                " track ",
                i64::MIN,
                Some(" milestone "),
            ),
        ] {
            world.submit_action(Action::GrantMetaProgress {
                operator_agent_id: operator.into(),
                target_agent_id: target.into(),
                track: track.into(),
                points,
                achievement_id: achievement.map(str::to_owned),
            });
        }
        let mut hot = world.clone();
        with_frame(
            world,
            || false,
            |frame, _| {
                hot.state.time = frame.clock.time();
                for index in 0..6 {
                    let front = frame.next_governance_front(CAP, CAP).unwrap().unwrap();
                    let paid = frame
                        .prepare_meta_progress(&front, None, CAP)
                        .unwrap()
                        .unwrap();
                    assert_eq!(
                        WorldEventBody::Domain(paid.value().clone()),
                        hot.action_to_event(&front.original).unwrap(),
                    );
                    if index == 5 {
                        assert!(matches!(
                            paid.value(),
                            DomainEvent::MetaProgressGranted { track, points: i64::MIN, achievement_id: Some(id), .. }
                                if track == "track" && id == "milestone"
                        ));
                    }
                }
            },
        );
    }
}
