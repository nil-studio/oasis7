//! Original founding decisions over a small borrowed, sorted alliance roster.
use super::{World, event_processing::WAR_MAX_ALLIANCE_MEMBERS};
use crate::{Action, ActionId, DomainEvent, RejectReason, WorldEventBody};
use std::{cmp::Ordering, convert::Infallible, fmt, mem::size_of};

pub(super) struct FormRequest<'a> {
    pub(super) proposer: &'a str,
    key: &'a str,
    charter: &'a str,
    members: &'a [String],
}

impl<'a> FormRequest<'a> {
    pub(super) fn from_action(action: &'a Action) -> Option<Self> {
        let Action::FormAlliance {
            proposer_agent_id,
            alliance_id,
            members,
            charter,
        } = action
        else {
            return None;
        };
        Some(Self {
            proposer: proposer_agent_id,
            key: alliance_id,
            charter,
            members,
        })
    }
}

pub(super) trait Read<'a> {
    type Error;
    fn work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error>;
    fn actor_exists(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn alliance_exists(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn current_alliance(&mut self, actor: &str) -> Result<Option<&'a str>, Self::Error>;
}

pub(super) enum Denial<'a> {
    MissingActor(&'a str),
    EmptyKey,
    Duplicate(&'a str),
    EmptyCharter,
    TooFew,
    TooMany,
    AlreadyMember { member: &'a str, alliance: &'a str },
}

impl fmt::Display for Denial<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingActor(id) => out.write_str(id),
            Self::EmptyKey => out.write_str("alliance_id cannot be empty"),
            Self::Duplicate(id) => write!(out, "alliance already exists: {id}"),
            Self::EmptyCharter => out.write_str("alliance charter cannot be empty"),
            Self::TooFew => out.write_str("alliance requires at least 2 unique members"),
            Self::TooMany => write!(
                out,
                "alliance members exceed max {WAR_MAX_ALLIANCE_MEMBERS}"
            ),
            Self::AlreadyMember { member, alliance } => {
                write!(
                    out,
                    "member {member} already belongs to alliance {alliance}"
                )
            }
        }
    }
}

pub(super) struct AllianceRoster<'a> {
    members: [&'a str; WAR_MAX_ALLIANCE_MEMBERS],
    count: usize,
}

impl<'a> AllianceRoster<'a> {
    pub(super) fn as_slice(&self) -> &[&'a str] {
        &self.members[..self.count]
    }

    fn insert<R: Read<'a>>(&mut self, member: &'a str, read: &mut R) -> Result<bool, R::Error> {
        let mut index = 0;
        for current in self.as_slice() {
            read.work(1, current.len().min(member.len()) as u64)?;
            match member.cmp(current) {
                Ordering::Equal => return Ok(true),
                Ordering::Less => break,
                Ordering::Greater => index += 1,
            }
        }
        if self.count == self.members.len() {
            return Ok(false);
        }
        let moves = self.count - index + 1;
        read.work(moves as u64, (moves * size_of::<&str>()) as u64)?;
        self.members.copy_within(index..self.count, index + 1);
        self.members[index] = member;
        self.count += 1;
        Ok(true)
    }
}

pub(super) struct Founding<'a> {
    pub(super) key: &'a str,
    pub(super) charter: &'a str,
    pub(super) members: AllianceRoster<'a>,
}

pub(super) fn evaluate<'a, R: Read<'a>>(
    request: &FormRequest<'a>,
    read: &mut R,
) -> Result<Result<Founding<'a>, Denial<'a>>, R::Error> {
    if !read.actor_exists(request.proposer)? {
        return Ok(Err(Denial::MissingActor(request.proposer)));
    }
    read.work(1, request.key.len() as u64)?;
    let key = request.key.trim();
    if key.is_empty() {
        return Ok(Err(Denial::EmptyKey));
    }
    if read.alliance_exists(key)? {
        return Ok(Err(Denial::Duplicate(key)));
    }
    read.work(1, request.charter.len() as u64)?;
    let charter = request.charter.trim();
    if charter.is_empty() {
        return Ok(Err(Denial::EmptyCharter));
    }
    read.work(1, request.proposer.len() as u64)?;
    let mut roster = AllianceRoster {
        members: [""; WAR_MAX_ALLIANCE_MEMBERS],
        count: 1,
    };
    roster.members[0] = request.proposer.trim();
    for id in request.members {
        read.work(1, id.len() as u64)?;
        let id = id.trim();
        if !id.is_empty() && !roster.insert(id, read)? {
            return Ok(Err(Denial::TooMany));
        }
    }
    if roster.count < 2 {
        return Ok(Err(Denial::TooFew));
    }
    for &member in roster.as_slice() {
        if !read.actor_exists(member)? {
            return Ok(Err(Denial::MissingActor(member)));
        }
        if let Some(alliance) = read.current_alliance(member)? {
            return Ok(Err(Denial::AlreadyMember { member, alliance }));
        }
    }
    Ok(Ok(Founding {
        key,
        charter,
        members: roster,
    }))
}

struct Hot<'a>(&'a World);

impl<'a> Read<'a> for Hot<'a> {
    type Error = Infallible;

    fn work(&mut self, _: u64, _: u64) -> Result<(), Infallible> {
        Ok(())
    }

    fn actor_exists(&mut self, actor: &str) -> Result<bool, Infallible> {
        Ok(self.0.state.agents.contains_key(actor))
    }

    fn alliance_exists(&mut self, id: &str) -> Result<bool, Infallible> {
        Ok(self.0.state.alliances.contains_key(id))
    }

    fn current_alliance(&mut self, actor: &str) -> Result<Option<&'a str>, Infallible> {
        Ok(self.0.agent_alliance_id(actor))
    }
}

pub(super) fn hot_form(world: &World, action_id: ActionId, action: &Action) -> WorldEventBody {
    let request = FormRequest::from_action(action).expect("native FormAlliance action");
    let event = match evaluate(&request, &mut Hot(world)).unwrap_or_else(|never| match never {}) {
        Ok(founding) => DomainEvent::AllianceFormed {
            proposer_agent_id: request.proposer.to_owned(),
            alliance_id: founding.key.to_owned(),
            members: founding
                .members
                .as_slice()
                .iter()
                .map(|member| (*member).to_owned())
                .collect(),
            charter: founding.charter.to_owned(),
        },
        Err(denial) => DomainEvent::ActionRejected {
            action_id,
            reason: match denial {
                Denial::MissingActor(id) => RejectReason::AgentNotFound {
                    agent_id: id.to_owned(),
                },
                denial => RejectReason::RuleDenied {
                    notes: vec![denial.to_string()],
                },
            },
        },
    };
    WorldEventBody::Domain(event)
}
