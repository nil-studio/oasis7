//! Native DeclareWar validation, shared by Hot and the paid ordinary Tick.
use crate::World;
use crate::world::event_processing::{WAR_MAX_INTENSITY, WAR_MIN_ALLIANCE_MEMBERS};
use crate::{Action, ActionId, DomainEvent, RejectReason, WorldEventBody};
use oasis7_agent_api::world_action::ResourceKind;
use std::{convert::Infallible, fmt};

pub(crate) struct Request<'a> {
    pub(crate) initiator: &'a str,
    id: &'a str,
    pub(crate) aggressor: &'a str,
    pub(crate) defender: &'a str,
    objective: &'a str,
    intensity: u32,
}

impl<'a> Request<'a> {
    pub(crate) fn from_action(action: &'a Action) -> Option<Self> {
        let Action::DeclareWar {
            initiator_agent_id,
            war_id,
            aggressor_alliance_id,
            defender_alliance_id,
            objective,
            intensity,
        } = action
        else {
            return None;
        };
        Some(Self {
            initiator: initiator_agent_id,
            id: war_id,
            aggressor: aggressor_alliance_id,
            defender: defender_alliance_id,
            objective,
            intensity: *intensity,
        })
    }
}

pub(crate) struct Declaration<'a> {
    pub(crate) id: &'a str,
    pub(crate) aggressor: &'a str,
    pub(crate) defender: &'a str,
    pub(crate) objective: &'a str,
    pub(crate) intensity: u32,
    pub(crate) electricity: i64,
    pub(crate) data: i64,
}

pub(crate) enum Denial<'a> {
    MissingActor,
    Reason(&'static str),
    Duplicate(&'a str),
    MissingAlliance {
        role: &'static str,
        alliance: &'a str,
    },
    TooSmall(&'static str),
    WrongInitiator(&'a str),
    Intensity,
    Insufficient {
        kind: ResourceKind,
        required: i64,
        available: i64,
    },
}

impl Denial<'_> {
    pub(crate) fn display(&self, initiator: &str, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingActor => out.write_str(initiator),
            Self::Reason(reason) => out.write_str(reason),
            Self::Duplicate(id) => write!(out, "war already exists: {id}"),
            Self::MissingAlliance { role, alliance } => {
                write!(out, "{role} alliance not found: {alliance}")
            }
            Self::TooSmall(role) => write!(
                out,
                "{role} alliance requires at least {WAR_MIN_ALLIANCE_MEMBERS} members"
            ),
            Self::WrongInitiator(alliance) => write!(
                out,
                "initiator {initiator} is not a member of aggressor alliance {alliance}"
            ),
            Self::Intensity => write!(out, "war intensity exceeds max {WAR_MAX_INTENSITY}"),
            Self::Insufficient { .. } => unreachable!("stock refusals use the native typed reason"),
        }
    }
}

pub(crate) struct DenialNote<'a, 'b>(pub(crate) &'a Denial<'b>, pub(crate) &'b str);

impl fmt::Display for DenialNote<'_, '_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.display(self.1, out)
    }
}

pub(crate) trait Read<'a> {
    type Error;
    fn work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error>;
    fn actor_exists(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn war_exists(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn members(&mut self, id: &str) -> Result<Option<&'a [String]>, Self::Error>;
    fn conflict(&mut self, aggressor: &str, defender: &str) -> Result<bool, Self::Error>;
    fn stock(&mut self, actor: &str, kind: ResourceKind) -> Result<i64, Self::Error>;
}

pub(crate) fn evaluate<'a, R: Read<'a>>(
    request: &Request<'a>,
    read: &mut R,
) -> Result<Result<Declaration<'a>, Denial<'a>>, R::Error> {
    if !read.actor_exists(request.initiator)? {
        return Ok(Err(Denial::MissingActor));
    }
    read.work(1, request.id.len() as u64)?;
    let id = request.id.trim();
    if id.is_empty() {
        return Ok(Err(Denial::Reason("war_id cannot be empty")));
    }
    if read.war_exists(id)? {
        return Ok(Err(Denial::Duplicate(id)));
    }
    read.work(
        2,
        (request.aggressor.len() as u64).saturating_add(request.defender.len() as u64),
    )?;
    let aggressor = request.aggressor.trim();
    let defender = request.defender.trim();
    if aggressor.is_empty() || defender.is_empty() {
        return Ok(Err(Denial::Reason(
            "aggressor_alliance_id and defender_alliance_id cannot be empty",
        )));
    }
    read.work(1, aggressor.len().min(defender.len()) as u64)?;
    if aggressor == defender {
        return Ok(Err(Denial::Reason(
            "aggressor_alliance_id and defender_alliance_id must differ",
        )));
    }
    let Some(attackers) = read.members(aggressor)? else {
        return Ok(Err(Denial::MissingAlliance {
            role: "aggressor",
            alliance: aggressor,
        }));
    };
    if attackers.len() < WAR_MIN_ALLIANCE_MEMBERS {
        return Ok(Err(Denial::TooSmall("aggressor")));
    }
    if !contains(attackers, request.initiator, read)? {
        return Ok(Err(Denial::WrongInitiator(aggressor)));
    }
    let Some(defenders) = read.members(defender)? else {
        return Ok(Err(Denial::MissingAlliance {
            role: "defender",
            alliance: defender,
        }));
    };
    if defenders.len() < WAR_MIN_ALLIANCE_MEMBERS {
        return Ok(Err(Denial::TooSmall("defender")));
    }
    for member in defenders {
        if contains(attackers, member, read)? {
            return Ok(Err(Denial::Reason(
                "aggressor and defender alliances cannot share members",
            )));
        }
    }
    read.work(1, request.objective.len() as u64)?;
    let objective = request.objective.trim();
    if objective.is_empty() {
        return Ok(Err(Denial::Reason("war objective cannot be empty")));
    }
    if request.intensity == 0 {
        return Ok(Err(Denial::Reason("war intensity must be > 0")));
    }
    if request.intensity > WAR_MAX_INTENSITY {
        return Ok(Err(Denial::Intensity));
    }
    if read.conflict(aggressor, defender)? {
        return Ok(Err(Denial::Reason(
            "aggressor or defender alliance already has an active war",
        )));
    }
    let (electricity, data) = World::war_mobilization_costs(request.intensity);
    for (kind, required) in [
        (ResourceKind::Electricity, electricity),
        (ResourceKind::Data, data),
    ] {
        let available = read.stock(request.initiator, kind)?;
        if available < required {
            return Ok(Err(Denial::Insufficient {
                kind,
                required,
                available,
            }));
        }
    }
    Ok(Ok(Declaration {
        id,
        aggressor,
        defender,
        objective,
        intensity: request.intensity,
        electricity,
        data,
    }))
}

fn contains<'a, R: Read<'a>>(
    members: &[String],
    expected: &str,
    read: &mut R,
) -> Result<bool, R::Error> {
    for member in members {
        read.work(1, member.len().min(expected.len()) as u64)?;
        if member == expected {
            return Ok(true);
        }
    }
    Ok(false)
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

    fn war_exists(&mut self, id: &str) -> Result<bool, Infallible> {
        Ok(self.0.state.wars.contains_key(id))
    }

    fn members(&mut self, id: &str) -> Result<Option<&'a [String]>, Infallible> {
        Ok(self
            .0
            .state
            .alliances
            .get(id)
            .map(|row| row.members.as_slice()))
    }

    fn conflict(&mut self, aggressor: &str, defender: &str) -> Result<bool, Infallible> {
        Ok(self.0.alliance_has_active_war(aggressor) || self.0.alliance_has_active_war(defender))
    }

    fn stock(&mut self, actor: &str, kind: ResourceKind) -> Result<i64, Infallible> {
        Ok(self
            .0
            .state
            .agents
            .get(actor)
            .map_or(0, |cell| cell.state.resources.get(kind)))
    }
}

pub(crate) fn hot_declaration(
    world: &World,
    action_id: ActionId,
    action: &Action,
) -> WorldEventBody {
    let request = Request::from_action(action).expect("native DeclareWar action");
    let event = match evaluate(&request, &mut Hot(world)).unwrap_or_else(|never| match never {}) {
        Ok(declaration) => DomainEvent::WarDeclared {
            initiator_agent_id: request.initiator.to_owned(),
            war_id: declaration.id.to_owned(),
            aggressor_alliance_id: declaration.aggressor.to_owned(),
            defender_alliance_id: declaration.defender.to_owned(),
            objective: declaration.objective.to_owned(),
            intensity: declaration.intensity,
            mobilization_electricity_cost: declaration.electricity,
            mobilization_data_cost: declaration.data,
        },
        Err(denial) => DomainEvent::ActionRejected {
            action_id,
            reason: match denial {
                Denial::MissingActor => RejectReason::AgentNotFound {
                    agent_id: request.initiator.to_owned(),
                },
                Denial::Insufficient {
                    kind,
                    required,
                    available,
                } => RejectReason::InsufficientResource {
                    agent_id: request.initiator.to_owned(),
                    kind,
                    requested: required,
                    available,
                },
                denial => RejectReason::RuleDenied {
                    notes: vec![DenialNote(&denial, request.initiator).to_string()],
                },
            },
        },
    };
    WorldEventBody::Domain(event)
}
