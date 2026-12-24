//! Original alliance decisions over borrowed current state.
use crate::World;
use crate::world::event_processing::{
    WAR_MAX_ALLIANCE_MEMBERS, WAR_MIN_ALLIANCE_MEMBERS, canonical_alliance_id,
};
use crate::{Action, ActionId, DomainEvent, RejectReason, WorldEventBody};
use std::{cmp::Ordering, convert::Infallible, fmt, mem::size_of};

pub(crate) struct FormRequest<'a> {
    pub(crate) proposer: &'a str,
    key: &'a str,
    charter: &'a str,
    members: &'a [String],
}

impl<'a> FormRequest<'a> {
    pub(crate) fn from_action(action: &'a Action) -> Option<Self> {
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

pub(crate) trait Read<'a> {
    type Error;
    fn work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error>;
    fn actor_exists(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn alliance_exists(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn current_alliance(&mut self, actor: &str) -> Result<Option<&'a str>, Self::Error>;
}

pub(crate) enum Denial<'a> {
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

pub(crate) struct AllianceRoster<'a> {
    members: [&'a str; WAR_MAX_ALLIANCE_MEMBERS],
    count: usize,
}

impl<'a> AllianceRoster<'a> {
    pub(crate) fn as_slice(&self) -> &[&'a str] {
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

pub(crate) struct Founding<'a> {
    pub(crate) key: &'a str,
    pub(crate) charter: &'a str,
    pub(crate) members: AllianceRoster<'a>,
}

pub(crate) fn evaluate<'a, R: Read<'a>>(
    request: &FormRequest<'a>,
    read: &mut R,
) -> Result<Result<Founding<'a>, Denial<'a>>, R::Error> {
    if !read.actor_exists(request.proposer)? {
        return Ok(Err(Denial::MissingActor(request.proposer)));
    }
    read.work(1, request.key.len() as u64)?;
    let key = canonical_alliance_id(request.key);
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

pub(crate) fn hot_form(world: &World, action_id: ActionId, action: &Action) -> WorldEventBody {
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

#[derive(Clone, Copy)]
pub(crate) enum MembershipChange<'a> {
    Join(&'a str),
    Leave(&'a str),
    Dissolve(&'a str),
}

pub(crate) trait MembershipRead<'a>: Read<'a> {
    fn members(&mut self, key: &str) -> Result<Option<&'a [String]>, Self::Error>;
    fn active_war(&mut self, key: &str) -> Result<bool, Self::Error>;
}

pub(crate) enum MembershipDenial<'a> {
    MissingActor(&'a str),
    EmptyKey,
    MissingAlliance(&'a str),
    OperatorOutside(&'a str, &'a str),
    AlreadyIn(&'a str, &'a str),
    AlreadyElsewhere(&'a str, &'a str),
    MemberOutside(&'a str, &'a str),
    ActiveWar(&'a str, bool),
    TooMany,
    TooFew,
    EmptyReason,
}

impl fmt::Display for MembershipDenial<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingActor(actor) => out.write_str(actor),
            Self::EmptyKey => out.write_str("alliance_id cannot be empty"),
            Self::MissingAlliance(key) => write!(out, "alliance not found: {key}"),
            Self::OperatorOutside(operator, key) => {
                write!(out, "operator {operator} is not a member of alliance {key}")
            }
            Self::AlreadyIn(member, key) => {
                write!(out, "member {member} already in alliance {key}")
            }
            Self::AlreadyElsewhere(member, key) => {
                write!(out, "member {member} already belongs to alliance {key}")
            }
            Self::MemberOutside(member, key) => {
                write!(out, "member {member} is not in alliance {key}")
            }
            Self::ActiveWar(key, dissolve) => {
                let blocked = if *dissolve {
                    "dissolve"
                } else {
                    "change members"
                };
                write!(out, "alliance {key} has active war and cannot {blocked}")
            }
            Self::TooMany => write!(
                out,
                "alliance members exceed max {WAR_MAX_ALLIANCE_MEMBERS}"
            ),
            Self::TooFew => write!(
                out,
                "alliance must keep at least {WAR_MIN_ALLIANCE_MEMBERS} members; use dissolve_alliance instead"
            ),
            Self::EmptyReason => out.write_str("dissolve reason cannot be empty"),
        }
    }
}

pub(crate) struct MembershipDecision<'a> {
    pub(crate) key: &'a str,
    pub(crate) change: MembershipChange<'a>,
    pub(crate) members: &'a [String],
}

fn contains_member<'a, R: Read<'a>>(
    members: &[String],
    actor: &str,
    read: &mut R,
) -> Result<bool, R::Error> {
    for member in members {
        read.work(1, member.len().min(actor.len()) as u64)?;
        if member == actor {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Admission only. The caller owns event construction, fees and publication.
pub(crate) fn evaluate_membership<'a, R: MembershipRead<'a>>(
    operator: &'a str,
    key: &'a str,
    change: MembershipChange<'a>,
    read: &mut R,
) -> Result<Result<MembershipDecision<'a>, MembershipDenial<'a>>, R::Error> {
    use MembershipChange as Change;
    use MembershipDenial as Refusal;

    if !read.actor_exists(operator)? {
        return Ok(Err(Refusal::MissingActor(operator)));
    }
    if let Change::Join(member) | Change::Leave(member) = change
        && !read.actor_exists(member)?
    {
        return Ok(Err(Refusal::MissingActor(member)));
    }
    read.work(1, key.len() as u64)?;
    let key = canonical_alliance_id(key);
    if key.is_empty() {
        return Ok(Err(Refusal::EmptyKey));
    }
    let Some(members) = read.members(key)? else {
        return Ok(Err(Refusal::MissingAlliance(key)));
    };
    if !contains_member(members, operator, read)? {
        return Ok(Err(Refusal::OperatorOutside(operator, key)));
    }
    match change {
        Change::Join(member) => {
            if contains_member(members, member, read)? {
                return Ok(Err(Refusal::AlreadyIn(member, key)));
            }
            if let Some(current) = read.current_alliance(member)? {
                return Ok(Err(Refusal::AlreadyElsewhere(member, current)));
            }
        }
        Change::Leave(member) => {
            if !contains_member(members, member, read)? {
                return Ok(Err(Refusal::MemberOutside(member, key)));
            }
        }
        Change::Dissolve(_) => {}
    }
    if read.active_war(key)? {
        return Ok(Err(Refusal::ActiveWar(
            key,
            matches!(change, Change::Dissolve(_)),
        )));
    }
    let change = match change {
        Change::Join(_) if members.len().saturating_add(1) > WAR_MAX_ALLIANCE_MEMBERS => {
            return Ok(Err(Refusal::TooMany));
        }
        Change::Leave(_) if members.len() <= WAR_MIN_ALLIANCE_MEMBERS => {
            return Ok(Err(Refusal::TooFew));
        }
        Change::Dissolve(reason) => {
            read.work(1, reason.len() as u64)?;
            let reason = reason.trim();
            if reason.is_empty() {
                return Ok(Err(Refusal::EmptyReason));
            }
            Change::Dissolve(reason)
        }
        change => change,
    };
    Ok(Ok(MembershipDecision {
        key,
        change,
        members,
    }))
}

impl<'a> MembershipRead<'a> for Hot<'a> {
    fn members(&mut self, key: &str) -> Result<Option<&'a [String]>, Infallible> {
        Ok(self
            .0
            .state
            .alliances
            .get(key)
            .map(|row| row.members.as_slice()))
    }

    fn active_war(&mut self, key: &str) -> Result<bool, Infallible> {
        Ok(self.0.alliance_has_active_war(key))
    }
}

pub(crate) fn hot_membership(
    world: &World,
    action_id: ActionId,
    operator: &str,
    key: &str,
    change: MembershipChange<'_>,
) -> WorldEventBody {
    use MembershipChange as Change;
    let event = match evaluate_membership(operator, key, change, &mut Hot(world))
        .unwrap_or_else(|never| match never {})
    {
        Ok(approved) => match approved.change {
            Change::Join(member) => DomainEvent::AllianceJoined {
                operator_agent_id: operator.to_owned(),
                alliance_id: approved.key.to_owned(),
                member_agent_id: member.to_owned(),
            },
            Change::Leave(member) => DomainEvent::AllianceLeft {
                operator_agent_id: operator.to_owned(),
                alliance_id: approved.key.to_owned(),
                member_agent_id: member.to_owned(),
            },
            Change::Dissolve(reason) => DomainEvent::AllianceDissolved {
                operator_agent_id: operator.to_owned(),
                alliance_id: approved.key.to_owned(),
                reason: reason.to_owned(),
                former_members: approved.members.to_vec(),
            },
        },
        Err(MembershipDenial::MissingActor(actor)) => DomainEvent::ActionRejected {
            action_id,
            reason: RejectReason::AgentNotFound {
                agent_id: actor.to_owned(),
            },
        },
        Err(denial) => DomainEvent::ActionRejected {
            action_id,
            reason: RejectReason::RuleDenied {
                notes: vec![denial.to_string()],
            },
        },
    };
    WorldEventBody::Domain(event)
}
