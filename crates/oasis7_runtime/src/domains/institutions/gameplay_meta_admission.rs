use crate::{Action, ActionId, DomainEvent, RejectReason, World};
pub(crate) use oasis7_runtime_paged_domain_steps::domains::institutions::gameplay_meta_admission::*;
use std::convert::Infallible;

struct Hot<'a>(&'a World);

impl Read for Hot<'_> {
    type Error = Infallible;

    fn actor_exists(&mut self, id: &str) -> Result<bool, Infallible> {
        Ok(self.0.state.agents.contains_key(id))
    }

    fn read_text(&mut self, _: &str) -> Result<(), Infallible> {
        Ok(())
    }
}

pub(crate) fn admit_hot(world: &World, action_id: ActionId, action: &Action) -> DomainEvent {
    let grant = Grant::from_action(action).expect("meta progress action");
    match admit(grant, &mut Hot(world)).unwrap_or_else(|never| match never {}) {
        Ok(grant) => DomainEvent::MetaProgressGranted {
            operator_agent_id: grant.operator.to_owned(),
            target_agent_id: grant.target.to_owned(),
            track: grant.track.to_owned(),
            points: grant.points,
            achievement_id: grant.achievement.map(str::to_owned),
        },
        Err(denial) => DomainEvent::ActionRejected {
            action_id,
            reason: match denial {
                Denial::Missing(agent_id) => RejectReason::AgentNotFound {
                    agent_id: agent_id.to_owned(),
                },
                Denial::InvalidAmount(amount) => RejectReason::InvalidAmount { amount },
                Denial::Rule(note) => RejectReason::RuleDenied {
                    notes: vec![note.to_owned()],
                },
            },
        },
    }
}
