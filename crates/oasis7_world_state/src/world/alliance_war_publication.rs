//! Sparse atomic projection for alliance and war events.

use oasis7_agent_api::{
    world_action::ResourceKind,
    world_resource::{StockError, checked_resource_add_v1, checked_resource_remove_v1},
};
use serde::ser::SerializeStruct;
use std::collections::BTreeMap;

use super::super::{
    AgentCell, AllianceState, DomainEvent, MaterialLedgerId, WarParticipantOutcome, WarState,
    WorldError, WorldState, WorldTime,
};
use super::economy_data_publication::SparseMapProjection;

const MIN_MEMBERS: usize = 2;

/// Exact original fields of one native war declaration.
pub struct WarDeclarationFields<'a> {
    pub war_id: &'a str,
    pub initiator: &'a str,
    pub aggressor: &'a str,
    pub defender: &'a str,
    objective: &'a str,
    intensity: u32,
    pub electricity: i64,
    pub data: i64,
}

impl<'a> WarDeclarationFields<'a> {
    pub fn from_event(event: &'a DomainEvent) -> Option<Self> {
        let DomainEvent::WarDeclared {
            initiator_agent_id,
            war_id,
            aggressor_alliance_id,
            defender_alliance_id,
            objective,
            intensity,
            mobilization_electricity_cost,
            mobilization_data_cost,
        } = event
        else {
            return None;
        };
        Some(Self {
            war_id,
            initiator: initiator_agent_id,
            aggressor: aggressor_alliance_id,
            defender: defender_alliance_id,
            objective,
            intensity: *intensity,
            electricity: *mobilization_electricity_cost,
            data: *mobilization_data_cost,
        })
    }

    pub fn text(&self) -> [&'a str; 5] {
        [
            self.war_id,
            self.initiator,
            self.aggressor,
            self.defender,
            self.objective,
        ]
    }

    pub fn own(&self, now: WorldTime) -> WarState {
        WarState {
            war_id: self.war_id.to_owned(),
            initiator_agent_id: self.initiator.to_owned(),
            aggressor_alliance_id: self.aggressor.to_owned(),
            defender_alliance_id: self.defender.to_owned(),
            objective: self.objective.to_owned(),
            intensity: self.intensity,
            active: true,
            declared_mobilization_electricity_cost: self.electricity,
            declared_mobilization_data_cost: self.data,
            max_duration_ticks: 6_u64.saturating_add(u64::from(self.intensity) * 2),
            aggressor_score: 0,
            defender_score: 0,
            concluded_at: None,
            winner_alliance_id: None,
            loser_alliance_id: None,
            settlement_summary: None,
            participant_outcomes: Vec::new(),
            declared_at: now,
        }
    }
}

/// Original conclusion fields over a retained war declaration.
#[derive(Debug, Clone, Copy)]
pub struct WarConclusionFields<'a> {
    pub(crate) winner: &'a str,
    loser: &'a str,
    pub(crate) aggressor_score: i64,
    pub(crate) defender_score: i64,
    pub(crate) summary: &'a str,
    pub(crate) outcomes: &'a [WarParticipantOutcome],
    pub(crate) at: WorldTime,
}

impl<'a> WarConclusionFields<'a> {
    pub fn from_event(event: &'a DomainEvent, at: WorldTime) -> Option<(&'a str, Self)> {
        let DomainEvent::WarConcluded {
            war_id,
            winner_alliance_id,
            loser_alliance_id,
            aggressor_score,
            defender_score,
            summary,
            participant_outcomes,
        } = event
        else {
            return None;
        };
        Some((
            war_id,
            Self {
                winner: winner_alliance_id,
                loser: loser_alliance_id,
                aggressor_score: *aggressor_score,
                defender_score: *defender_score,
                summary,
                outcomes: participant_outcomes,
                at,
            },
        ))
    }

    pub(crate) fn loser<'row>(self, war: &'row WarState) -> &'row str
    where
        'a: 'row,
    {
        if !self.loser.is_empty() {
            self.loser
        } else if war.aggressor_alliance_id == self.winner {
            &war.defender_alliance_id
        } else {
            &war.aggressor_alliance_id
        }
    }

    fn apply(self, war: &mut WarState) {
        let loser = self.loser(war).to_owned();
        war.active = false;
        war.aggressor_score = self.aggressor_score;
        war.defender_score = self.defender_score;
        war.concluded_at = Some(self.at);
        war.winner_alliance_id = Some(self.winner.to_owned());
        war.loser_alliance_id = Some(loser);
        war.settlement_summary = Some(self.summary.to_owned());
        war.participant_outcomes = self.outcomes.to_vec();
    }
}

/// Replay one original war outcome without making a temporary stock map.
pub fn war_resource_update(
    kind: ResourceKind,
    current: i64,
    delta: i64,
) -> Result<Option<i64>, StockError> {
    match delta.cmp(&0) {
        std::cmp::Ordering::Equal => Ok(None),
        std::cmp::Ordering::Greater => checked_resource_add_v1(kind, current, delta).map(Some),
        std::cmp::Ordering::Less => {
            checked_resource_remove_v1(kind, current, delta.saturating_abs()).map(Some)
        }
    }
}

#[derive(Debug)]
pub struct PreparedAllianceWarEvent {
    world_rules: Option<crate::world_rules::WorldRulesStateV1>,
    event: DomainEvent,
    agents: BTreeMap<String, AgentCell>,
    alliances: BTreeMap<String, AllianceState>,
    alliance_deletion: Option<String>,
    wars: BTreeMap<String, WarState>,
    reputation: BTreeMap<String, i64>,
    materials: BTreeMap<String, i64>,
}

impl PreparedAllianceWarEvent {
    pub fn world_rules_projection(&self) -> Option<&crate::world_rules::WorldRulesStateV1> {
        self.world_rules.as_ref()
    }
    pub fn prepare(
        state: &WorldState,
        event: &DomainEvent,
        now: WorldTime,
    ) -> Result<Self, WorldError> {
        if let DomainEvent::WarDeclared {
            aggressor_alliance_id,
            defender_alliance_id,
            ..
        } = event
            && (state.organization_risk_frozen(aggressor_alliance_id)
                || state.organization_risk_frozen(defender_alliance_id))
        {
            return Err(invalid("organization_risk_frozen"));
        }
        if state.organization_alliance_event_protected(event) {
            return Err(invalid("organization_case_required"));
        }
        let mut world_rules = None;
        if let DomainEvent::AllianceJoined {
            alliance_id,
            member_agent_id,
            ..
        }
        | DomainEvent::AllianceLeft {
            alliance_id,
            member_agent_id,
            ..
        } = event
            && let Some(mut rules) = state.world_rules.clone().filter(|r| {
                r.organization_continuity
                    .registrations
                    .contains_key(alliance_id)
            })
        {
            rules.organization_continuity.record_membership_from_event(
                state,
                alliance_id,
                member_agent_id,
                now,
                &crate::util::hash_json(event)?,
                matches!(event, DomainEvent::AllianceJoined { .. }),
            )?;
            world_rules = Some(rules);
        }
        let mut agents = BTreeMap::new();
        let mut alliances = BTreeMap::new();
        let mut alliance_deletion = None;
        let mut wars = BTreeMap::new();
        let mut reputation = BTreeMap::new();
        match event {
            DomainEvent::AllianceFormed {
                proposer_agent_id,
                alliance_id,
                members,
                charter,
            } => {
                for member in members {
                    require_agent(state, member)?;
                }
                alliances.insert(
                    alliance_id.clone(),
                    AllianceState {
                        alliance_id: alliance_id.clone(),
                        members: members.clone(),
                        charter: charter.clone(),
                        formed_by_agent_id: proposer_agent_id.clone(),
                        formed_at: now,
                    },
                );
                touch(state, &mut agents, proposer_agent_id, now, true)?;
                for member in members {
                    touch(state, &mut agents, member, now, false)?;
                }
            }
            DomainEvent::AllianceJoined {
                operator_agent_id,
                alliance_id,
                member_agent_id,
            } => {
                require_agent(state, operator_agent_id)?;
                require_agent(state, member_agent_id)?;
                if state.alliances.iter().any(|(id, alliance)| {
                    id != alliance_id
                        && alliance
                            .members
                            .iter()
                            .any(|member| member == member_agent_id)
                }) {
                    return Err(invalid(format!(
                        "member {member_agent_id} already belongs to another alliance"
                    )));
                }
                let mut alliance = alliance(state, alliance_id)?;
                if !alliance
                    .members
                    .iter()
                    .any(|member| member == operator_agent_id)
                {
                    return Err(invalid(format!(
                        "operator {operator_agent_id} is not a member of alliance {alliance_id}"
                    )));
                }
                if alliance
                    .members
                    .iter()
                    .any(|member| member == member_agent_id)
                {
                    return Err(invalid(format!(
                        "member {member_agent_id} already exists in alliance {alliance_id}"
                    )));
                }
                alliance.members.push(member_agent_id.clone());
                alliance.members.sort();
                alliance.members.dedup();
                alliances.insert(alliance_id.clone(), alliance);
                touch(state, &mut agents, operator_agent_id, now, false)?;
                touch(state, &mut agents, member_agent_id, now, false)?;
            }
            DomainEvent::AllianceLeft {
                operator_agent_id,
                alliance_id,
                member_agent_id,
            } => {
                require_agent(state, operator_agent_id)?;
                require_agent(state, member_agent_id)?;
                let mut alliance = alliance(state, alliance_id)?;
                if !alliance
                    .members
                    .iter()
                    .any(|member| member == operator_agent_id)
                {
                    return Err(invalid(format!(
                        "operator {operator_agent_id} is not a member of alliance {alliance_id}"
                    )));
                }
                let before = alliance.members.len();
                alliance.members.retain(|member| member != member_agent_id);
                if alliance.members.len() == before {
                    return Err(invalid(format!(
                        "member {member_agent_id} not found in alliance {alliance_id}"
                    )));
                }
                if alliance.members.len() < MIN_MEMBERS {
                    return Err(invalid(format!(
                        "alliance {alliance_id} member count below minimum {MIN_MEMBERS}"
                    )));
                }
                alliances.insert(alliance_id.clone(), alliance);
                touch(state, &mut agents, operator_agent_id, now, false)?;
                touch(state, &mut agents, member_agent_id, now, false)?;
            }
            DomainEvent::AllianceDissolved {
                operator_agent_id,
                alliance_id,
                former_members,
                ..
            } => {
                if state.wars.values().any(|war| {
                    war.active
                        && (war.aggressor_alliance_id == *alliance_id
                            || war.defender_alliance_id == *alliance_id)
                }) {
                    return Err(invalid(format!(
                        "cannot dissolve alliance {alliance_id} while active war exists"
                    )));
                }
                let alliance = alliance(state, alliance_id)?;
                if !alliance
                    .members
                    .iter()
                    .any(|member| member == operator_agent_id)
                {
                    return Err(invalid(format!(
                        "operator {operator_agent_id} is not a member of alliance {alliance_id}"
                    )));
                }
                touch(state, &mut agents, operator_agent_id, now, true)?;
                let members = if former_members.is_empty() {
                    &alliance.members
                } else {
                    former_members
                };
                for member in members {
                    touch(state, &mut agents, member, now, false)?;
                }
                alliance_deletion = Some(alliance_id.clone());
            }
            DomainEvent::WarDeclared {
                initiator_agent_id,
                war_id,
                aggressor_alliance_id,
                defender_alliance_id,
                mobilization_electricity_cost,
                mobilization_data_cost,
                ..
            } => {
                if !state.alliances.contains_key(aggressor_alliance_id) {
                    return Err(invalid(format!(
                        "war declare aggressor alliance missing: {aggressor_alliance_id}"
                    )));
                }
                if !state.alliances.contains_key(defender_alliance_id) {
                    return Err(invalid(format!(
                        "war declare defender alliance missing: {defender_alliance_id}"
                    )));
                }
                let mut initiator = require_agent(state, initiator_agent_id)?.clone();
                initiator.state.resources.remove(ResourceKind::Electricity, *mobilization_electricity_cost).map_err(|err| invalid(format!("war mobilization electricity debit failed for {initiator_agent_id}: {err:?}")))?;
                initiator
                    .state
                    .resources
                    .remove(ResourceKind::Data, *mobilization_data_cost)
                    .map_err(|err| {
                        invalid(format!(
                            "war mobilization data debit failed for {initiator_agent_id}: {err:?}"
                        ))
                    })?;
                initiator.last_active = now;
                agents.insert(initiator_agent_id.clone(), initiator);
                let declaration = WarDeclarationFields::from_event(event)
                    .expect("matched original war declaration");
                wars.insert(war_id.clone(), declaration.own(now));
            }
            DomainEvent::WarConcluded { .. } => {
                let (war_id, conclusion) = WarConclusionFields::from_event(event, now)
                    .expect("matched native war conclusion");
                let mut war =
                    state.wars.get(war_id).cloned().ok_or_else(|| {
                        invalid(format!("war not found for conclusion: {war_id}"))
                    })?;
                conclusion.apply(&mut war);
                for outcome in conclusion.outcomes {
                    let mut cell = agents
                        .get(&outcome.agent_id)
                        .cloned()
                        .or_else(|| state.agents.get(&outcome.agent_id).cloned())
                        .ok_or_else(|| WorldError::AgentNotFound {
                            agent_id: outcome.agent_id.clone(),
                        })?;
                    apply_delta(
                        &mut cell,
                        ResourceKind::Electricity,
                        outcome.electricity_delta,
                        &outcome.agent_id,
                        "war electricity outcome",
                    )?;
                    apply_delta(
                        &mut cell,
                        ResourceKind::Data,
                        outcome.data_delta,
                        &outcome.agent_id,
                        "war data outcome",
                    )?;
                    cell.last_active = now;
                    agents.insert(outcome.agent_id.clone(), cell);
                    if outcome.reputation_delta != 0 {
                        let current = reputation
                            .get(&outcome.agent_id)
                            .copied()
                            .or_else(|| state.reputation_scores.get(&outcome.agent_id).copied())
                            .unwrap_or(0);
                        reputation.insert(
                            outcome.agent_id.clone(),
                            current.saturating_add(outcome.reputation_delta),
                        );
                    }
                }
                wars.insert(war_id.to_owned(), war);
            }
            _ => {
                return Err(invalid(
                    "alliance/war preparation requires a supported event",
                ));
            }
        }
        Ok(Self {
            world_rules,
            event: event.clone(),
            agents,
            alliances,
            alliance_deletion,
            wars,
            reputation,
            materials: state
                .material_ledgers
                .get(&MaterialLedgerId::world())
                .filter(|value| !value.is_empty())
                .unwrap_or(&state.materials)
                .clone(),
        })
    }
    pub fn matches_event(&self, event: &DomainEvent) -> bool {
        &self.event == event
    }
    pub fn install_infallible(self, state: &mut WorldState) {
        if let Some(rules) = self.world_rules {
            state.world_rules = Some(rules);
        }
        state.agents.extend(self.agents);
        state.alliances.extend(self.alliances);
        if let Some(id) = self.alliance_deletion {
            state.alliances.remove(&id);
        }
        state.wars.extend(self.wars);
        state.reputation_scores.extend(self.reputation);
        state.materials = self.materials.clone();
        state
            .material_ledgers
            .insert(MaterialLedgerId::world(), self.materials);
    }
    pub fn serialize_agents<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let mut updates = self.agents.clone();
        if let Some(id) = self.event.agent_id()
            && let Some(cell) = updates.get_mut(id)
        {
            cell.mailbox.push_back(self.event.clone());
        }
        out.serialize_field(
            "agents",
            &SparseMapProjection {
                base: &state.agents,
                updates: &updates,
                deletion: None,
            },
        )
    }
    pub fn serialize_materials<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field("materials", &self.materials)?;
        let updates = BTreeMap::from([(MaterialLedgerId::world(), self.materials.clone())]);
        out.serialize_field(
            "material_ledgers",
            &SparseMapProjection {
                base: &state.material_ledgers,
                updates: &updates,
                deletion: None,
            },
        )
    }
    pub fn serialize_alliances<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field(
            "alliances",
            &SparseMapProjection {
                base: &state.alliances,
                updates: &self.alliances,
                deletion: self.alliance_deletion.as_ref(),
            },
        )
    }
    pub fn serialize_reputation<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field(
            "reputation_scores",
            &SparseMapProjection {
                base: &state.reputation_scores,
                updates: &self.reputation,
                deletion: None,
            },
        )
    }

    pub fn serialize_wars<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field(
            "wars",
            &SparseMapProjection {
                base: &state.wars,
                updates: &self.wars,
                deletion: None,
            },
        )
    }
}

fn invalid(reason: impl Into<String>) -> WorldError {
    WorldError::ResourceBalanceInvalid {
        reason: reason.into(),
    }
}
fn require_agent<'a>(state: &'a WorldState, id: &str) -> Result<&'a AgentCell, WorldError> {
    state
        .agents
        .get(id)
        .ok_or_else(|| WorldError::AgentNotFound {
            agent_id: id.into(),
        })
}
fn alliance(state: &WorldState, id: &str) -> Result<AllianceState, WorldError> {
    state
        .alliances
        .get(id)
        .cloned()
        .ok_or_else(|| invalid(format!("alliance not found: {id}")))
}
fn touch(
    state: &WorldState,
    updates: &mut BTreeMap<String, AgentCell>,
    id: &str,
    now: WorldTime,
    required: bool,
) -> Result<(), WorldError> {
    if let Some(cell) = updates.get_mut(id) {
        cell.last_active = now;
        return Ok(());
    }
    match state.agents.get(id).cloned() {
        Some(mut cell) => {
            cell.last_active = now;
            updates.insert(id.into(), cell);
            Ok(())
        }
        None if !required => Ok(()),
        None => Err(WorldError::AgentNotFound {
            agent_id: id.into(),
        }),
    }
}
fn apply_delta(
    cell: &mut AgentCell,
    kind: ResourceKind,
    delta: i64,
    id: &str,
    context: &str,
) -> Result<(), WorldError> {
    let Some(next) = war_resource_update(kind, cell.state.resources.get(kind), delta)
        .map_err(|err| invalid(format!("{context} apply failed for {id}: {err:?}")))?
    else {
        return Ok(());
    };
    cell.state
        .resources
        .set(kind, next)
        .map_err(|err| invalid(format!("{context} apply failed for {id}: {err:?}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{TickWarFields, WorldStateProjection};

    #[test]
    fn projected_war_conclusion_preserves_native_original_fields_and_reputation_order() {
        let retained = WarState {
            war_id: "war".into(),
            initiator_agent_id: "initiator".into(),
            aggressor_alliance_id: "aggressor".into(),
            defender_alliance_id: "defender".into(),
            objective: "objective".into(),
            intensity: 2,
            active: true,
            declared_mobilization_electricity_cost: 12,
            declared_mobilization_data_cost: 8,
            max_duration_ticks: 10,
            aggressor_score: 0,
            defender_score: 0,
            concluded_at: None,
            winner_alliance_id: None,
            loser_alliance_id: None,
            settlement_summary: None,
            participant_outcomes: Vec::new(),
            declared_at: 1,
        };
        let mut base = WorldState::default();
        base.wars.insert("war".into(), retained.clone());
        base.wars.insert("unchanged".into(), retained);
        base.reputation_scores.insert("active".into(), 9);
        base.reputation_scores.insert("unchanged".into(), 4);

        let event = DomainEvent::WarConcluded {
            war_id: "war".into(),
            winner_alliance_id: "aggressor".into(),
            loser_alliance_id: String::new(),
            aggressor_score: 23,
            defender_score: 21,
            summary: "native result".into(),
            participant_outcomes: vec![WarParticipantOutcome {
                agent_id: "active".into(),
                electricity_delta: 2,
                data_delta: 0,
                reputation_delta: -3,
            }],
        };
        let (key, conclusion) = WarConclusionFields::from_event(&event, 11).unwrap();
        let mut expected = base.clone();
        conclusion.apply(expected.wars.get_mut(key).unwrap());
        expected.reputation_scores.insert("active".into(), 6);
        expected.reputation_scores.insert("absent".into(), 2);

        let settled = [(key, conclusion)];
        let reputation = [("absent", &2), ("active", &6)];
        let projected = WorldStateProjection::borrowed(&base).with_tick_wars(TickWarFields {
            declared: &[],
            settled: &settled,
            reputation: &reputation,
        });
        assert_eq!(
            serde_cbor::to_vec(&projected).unwrap(),
            serde_cbor::to_vec(&expected).unwrap(),
        );
        assert_eq!(
            expected.wars[key].loser_alliance_id.as_deref(),
            Some("defender")
        );
        assert!(base.wars[key].active);
        assert!(
            serde_cbor::to_vec(&WorldStateProjection::borrowed(&base).with_tick_wars(
                TickWarFields {
                    declared: &[],
                    settled: &[("absent", conclusion)],
                    reputation: &[]
                }
            ))
            .is_err()
        );
    }

    #[test]
    fn original_war_scalar_updates_preserve_unchanged_legacy_values_and_overflow() {
        let kind = ResourceKind::Electricity;
        assert_eq!(war_resource_update(kind, -1, 0), Ok(None));
        assert_eq!(war_resource_update(kind, 4, -4), Ok(Some(0)));
        assert!(matches!(
            war_resource_update(kind, 3, -4),
            Err(StockError::Insufficient { .. })
        ));
        assert!(matches!(
            war_resource_update(kind, i64::MAX, 1),
            Err(StockError::Overflow { .. })
        ));
    }
}
