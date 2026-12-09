//! Native personal progression admission over an existing current Actor view.
use crate::{Action, ActionId, DomainEvent, RejectReason, World};
use std::convert::Infallible;

pub(super) struct Grant<'a> {
    pub(super) operator: &'a str,
    pub(super) target: &'a str,
    pub(super) track: &'a str,
    pub(super) points: i64,
    pub(super) achievement: Option<&'a str>,
}

impl<'a> Grant<'a> {
    pub(super) fn from_action(action: &'a Action) -> Option<Self> {
        let Action::GrantMetaProgress {
            operator_agent_id,
            target_agent_id,
            track,
            points,
            achievement_id,
        } = action
        else {
            return None;
        };
        Some(Self {
            operator: operator_agent_id,
            target: target_agent_id,
            track,
            points: *points,
            achievement: achievement_id.as_deref(),
        })
    }
}

pub(super) enum Denial<'a> {
    Missing(&'a str),
    InvalidAmount(i64),
    Rule(&'static str),
}

pub(super) trait Read {
    type Error;
    fn actor_exists(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn read_text(&mut self, text: &str) -> Result<(), Self::Error>;
}

pub(super) fn admit<'a, R: Read>(
    mut grant: Grant<'a>,
    read: &mut R,
) -> Result<Result<Grant<'a>, Denial<'a>>, R::Error> {
    for id in [grant.operator, grant.target] {
        if !read.actor_exists(id)? {
            return Ok(Err(Denial::Missing(id)));
        }
    }
    read.read_text(grant.track)?;
    grant.track = grant.track.trim();
    if grant.track.is_empty() {
        return Ok(Err(Denial::Rule("meta progression track cannot be empty")));
    }
    if grant.points == 0 {
        return Ok(Err(Denial::InvalidAmount(grant.points)));
    }
    if let Some(achievement) = grant.achievement {
        read.read_text(achievement)?;
        let achievement = achievement.trim();
        if achievement.is_empty() {
            return Ok(Err(Denial::Rule("achievement_id cannot be empty")));
        }
        grant.achievement = Some(achievement);
    }
    Ok(Ok(grant))
}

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

pub(super) fn admit_hot(world: &World, action_id: ActionId, action: &Action) -> DomainEvent {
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
