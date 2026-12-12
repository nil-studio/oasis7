use super::*;
use std::fmt;

struct Declaration<'a> {
    initiator: &'a str,
    id: &'a str,
    aggressor: &'a str,
    defender: &'a str,
    objective: &'a str,
    intensity: u32,
}

struct PreparedDeclaration<'a> {
    declaration: Declaration<'a>,
    electricity: i64,
    data: i64,
}

impl PreparedDeclaration<'_> {
    fn into_event(self) -> DomainEvent {
        let declaration = self.declaration;
        DomainEvent::WarDeclared {
            initiator_agent_id: declaration.initiator.to_owned(),
            war_id: declaration.id.to_owned(),
            aggressor_alliance_id: declaration.aggressor.to_owned(),
            defender_alliance_id: declaration.defender.to_owned(),
            objective: declaration.objective.to_owned(),
            intensity: declaration.intensity,
            mobilization_electricity_cost: self.electricity,
            mobilization_data_cost: self.data,
        }
    }
}

enum Refusal<'a> {
    MissingActor(&'a str),
    Rule(RuleRefusal<'a>),
    Stock {
        actor: &'a str,
        kind: ResourceKind,
        requested: i64,
        available: i64,
    },
}

impl Refusal<'_> {
    fn into_reason(self) -> RejectReason {
        match self {
            Self::MissingActor(agent_id) => RejectReason::AgentNotFound {
                agent_id: agent_id.to_owned(),
            },
            Self::Rule(rule) => RejectReason::RuleDenied {
                notes: vec![rule.to_string()],
            },
            Self::Stock {
                actor,
                kind,
                requested,
                available,
            } => RejectReason::InsufficientResource {
                agent_id: actor.to_owned(),
                kind,
                requested,
                available,
            },
        }
    }
}

enum RuleRefusal<'a> {
    EmptyId,
    Duplicate(&'a str),
    EmptyAlliance,
    SameAlliance,
    MissingAggressor(&'a str),
    AggressorTooSmall,
    InitiatorOutside(&'a str, &'a str),
    MissingDefender(&'a str),
    DefenderTooSmall,
    SharedMembers,
    EmptyObjective,
    ZeroIntensity,
    ExcessIntensity,
    ActiveConflict,
}

impl fmt::Display for RuleRefusal<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyId => out.write_str("war_id cannot be empty"),
            Self::Duplicate(id) => write!(out, "war already exists: {id}"),
            Self::EmptyAlliance => {
                out.write_str("aggressor_alliance_id and defender_alliance_id cannot be empty")
            }
            Self::SameAlliance => {
                out.write_str("aggressor_alliance_id and defender_alliance_id must differ")
            }
            Self::MissingAggressor(id) => write!(out, "aggressor alliance not found: {id}"),
            Self::AggressorTooSmall => write!(
                out,
                "aggressor alliance requires at least {WAR_MIN_ALLIANCE_MEMBERS} members"
            ),
            Self::InitiatorOutside(actor, id) => {
                write!(
                    out,
                    "initiator {actor} is not a member of aggressor alliance {id}"
                )
            }
            Self::MissingDefender(id) => write!(out, "defender alliance not found: {id}"),
            Self::DefenderTooSmall => write!(
                out,
                "defender alliance requires at least {WAR_MIN_ALLIANCE_MEMBERS} members"
            ),
            Self::SharedMembers => {
                out.write_str("aggressor and defender alliances cannot share members")
            }
            Self::EmptyObjective => out.write_str("war objective cannot be empty"),
            Self::ZeroIntensity => out.write_str("war intensity must be > 0"),
            Self::ExcessIntensity => write!(out, "war intensity exceeds max {WAR_MAX_INTENSITY}"),
            Self::ActiveConflict => {
                out.write_str("aggressor or defender alliance already has an active war")
            }
        }
    }
}

// The native decision follows the caller's outer action guards and reads
// the current Hot World. It neither stages a paid source nor publishes.
fn evaluate_declaration<'a>(
    world: &World,
    mut declaration: Declaration<'a>,
) -> Result<PreparedDeclaration<'a>, Refusal<'a>> {
    let rule = Refusal::Rule;
    let Some(initiator) = world.state.agents.get(declaration.initiator) else {
        return Err(Refusal::MissingActor(declaration.initiator));
    };
    declaration.id = declaration.id.trim();
    if declaration.id.is_empty() {
        return Err(rule(RuleRefusal::EmptyId));
    }
    if world.state.wars.contains_key(declaration.id) {
        return Err(rule(RuleRefusal::Duplicate(declaration.id)));
    }
    declaration.aggressor = canonical_alliance_id(declaration.aggressor);
    declaration.defender = canonical_alliance_id(declaration.defender);
    if declaration.aggressor.is_empty() || declaration.defender.is_empty() {
        return Err(rule(RuleRefusal::EmptyAlliance));
    }
    if declaration.aggressor == declaration.defender {
        return Err(rule(RuleRefusal::SameAlliance));
    }
    let Some(aggressor) = world.state.alliances.get(declaration.aggressor) else {
        return Err(rule(RuleRefusal::MissingAggressor(declaration.aggressor)));
    };
    if aggressor.members.len() < WAR_MIN_ALLIANCE_MEMBERS {
        return Err(rule(RuleRefusal::AggressorTooSmall));
    }
    if !aggressor
        .members
        .iter()
        .any(|member| member == declaration.initiator)
    {
        return Err(rule(RuleRefusal::InitiatorOutside(
            declaration.initiator,
            declaration.aggressor,
        )));
    }
    let Some(defender) = world.state.alliances.get(declaration.defender) else {
        return Err(rule(RuleRefusal::MissingDefender(declaration.defender)));
    };
    if defender.members.len() < WAR_MIN_ALLIANCE_MEMBERS {
        return Err(rule(RuleRefusal::DefenderTooSmall));
    }
    let aggressor_members: BTreeSet<&str> = aggressor.members.iter().map(String::as_str).collect();
    if defender
        .members
        .iter()
        .any(|member| aggressor_members.contains(member.as_str()))
    {
        return Err(rule(RuleRefusal::SharedMembers));
    }
    declaration.objective = declaration.objective.trim();
    if declaration.objective.is_empty() {
        return Err(rule(RuleRefusal::EmptyObjective));
    }
    if declaration.intensity == 0 {
        return Err(rule(RuleRefusal::ZeroIntensity));
    }
    if declaration.intensity > WAR_MAX_INTENSITY {
        return Err(rule(RuleRefusal::ExcessIntensity));
    }

    if world.state.wars.values().any(|war| {
        war.active
            && (war.aggressor_alliance_id == declaration.aggressor
                || war.defender_alliance_id == declaration.aggressor
                || war.aggressor_alliance_id == declaration.defender
                || war.defender_alliance_id == declaration.defender)
    }) {
        return Err(rule(RuleRefusal::ActiveConflict));
    }
    let (electricity, data) = World::war_mobilization_costs(declaration.intensity);
    let stock = &initiator.state.resources;
    for (kind, requested) in [
        (ResourceKind::Electricity, electricity),
        (ResourceKind::Data, data),
    ] {
        let available = stock.get(kind);
        if available < requested {
            return Err(Refusal::Stock {
                actor: declaration.initiator,
                kind,
                requested,
                available,
            });
        }
    }
    Ok(PreparedDeclaration {
        declaration,
        electricity,
        data,
    })
}

impl World {
    pub(super) fn action_to_event_gameplay_war(
        &self,
        action_id: ActionId,
        action: &Action,
    ) -> Result<WorldEventBody, WorldError> {
        let Action::DeclareWar {
            initiator_agent_id,
            war_id,
            aggressor_alliance_id,
            defender_alliance_id,
            objective,
            intensity,
        } = action
        else {
            unreachable!("unsupported variant reached its specialized dispatcher");
        };
        let declaration = Declaration {
            initiator: initiator_agent_id,
            id: war_id,
            aggressor: aggressor_alliance_id,
            defender: defender_alliance_id,
            objective,
            intensity: *intensity,
        };
        Ok(WorldEventBody::Domain(
            match evaluate_declaration(self, declaration) {
                Ok(prepared) => prepared.into_event(),
                Err(refusal) => DomainEvent::ActionRejected {
                    action_id,
                    reason: refusal.into_reason(),
                },
            },
        ))
    }
}
