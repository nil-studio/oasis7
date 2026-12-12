//! Serialize native declarations plus exact settled rows and reputation edits.
use super::tick_material_replay::visit_sorted;
use super::*;
use crate::gameplay_state::WarParticipantOutcome;
use crate::world::alliance_war_publication::WarConclusionFields;
use serde::ser::SerializeMap;

#[derive(Debug)]
pub struct TickWarFields<'a> {
    pub declared: &'a [(&'a str, &'a WarState)],
    pub settled: &'a [(&'a str, WarConclusionFields<'a>)],
    pub reputation: &'a [(&'a str, &'a i64)],
}

impl TickWarFields<'_> {
    pub(super) fn serialize_wars<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field(
            "wars",
            &Wars {
                base: &state.wars,
                declared: self.declared,
                settled: self.settled,
            },
        )
    }

    pub(super) fn serialize_reputation<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field(
            "reputation_scores",
            &SparseRows(&state.reputation_scores, self.reputation),
        )
    }

    pub(super) fn ordered_keys(&self) -> bool {
        self.declared.windows(2).all(|pair| pair[0].0 < pair[1].0)
            && self.settled.windows(2).all(|pair| pair[0].0 < pair[1].0)
            && self.reputation.windows(2).all(|pair| pair[0].0 < pair[1].0)
    }
}

struct Wars<'a> {
    base: &'a BTreeMap<String, WarState>,
    declared: &'a [(&'a str, &'a WarState)],
    settled: &'a [(&'a str, WarConclusionFields<'a>)],
}

impl Serialize for Wars<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = serializer.serialize_map(Some(self.base.len() + self.declared.len()))?;
        let mut settled = self.settled.iter().copied().peekable();
        visit_sorted(
            self.base.iter().map(|(key, row)| (key.as_str(), row)),
            self.declared.iter().copied(),
            |key, retained, declared| {
                if retained.is_some() && declared.is_some() {
                    return Err(serde::ser::Error::custom("duplicate Tick war declaration"));
                }
                let declaration = declared.or(retained).expect("merged declaration exists");
                if let Some((_, conclusion)) = settled.next_if(|(settled, _)| *settled == key) {
                    out.serialize_entry(key, &ConcludedWar::new(declaration, conclusion))
                } else {
                    out.serialize_entry(key, declaration)
                }
            },
        )?;
        if settled.next().is_some() {
            return Err(serde::ser::Error::custom(
                "tick war conclusion is missing its declaration",
            ));
        }
        out.end()
    }
}

struct SparseRows<'a, V>(&'a BTreeMap<String, V>, &'a [(&'a str, &'a V)]);

impl<V: Serialize> Serialize for SparseRows<'_, V> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let new_rows = self
            .1
            .iter()
            .filter(|(key, _)| !self.0.contains_key(*key))
            .count();
        let mut out = serializer.serialize_map(Some(self.0.len() + new_rows))?;
        visit_sorted(
            self.0.iter().map(|(key, value)| (key.as_str(), value)),
            self.1.iter().copied(),
            |key, base, updated| {
                out.serialize_entry(key, updated.or(base).expect("merged gameplay row exists"))
            },
        )?;
        out.end()
    }
}

#[derive(Serialize)]
#[serde(rename = "WarState")]
struct ConcludedWar<'a> {
    war_id: &'a str,
    initiator_agent_id: &'a str,
    aggressor_alliance_id: &'a str,
    defender_alliance_id: &'a str,
    objective: &'a str,
    intensity: u32,
    active: bool,
    declared_mobilization_electricity_cost: i64,
    declared_mobilization_data_cost: i64,
    max_duration_ticks: u64,
    aggressor_score: i64,
    defender_score: i64,
    concluded_at: Option<WorldTime>,
    winner_alliance_id: Option<&'a str>,
    loser_alliance_id: Option<&'a str>,
    settlement_summary: Option<&'a str>,
    participant_outcomes: &'a [WarParticipantOutcome],
    declared_at: WorldTime,
}

impl<'a> ConcludedWar<'a> {
    fn new(war: &'a WarState, conclusion: WarConclusionFields<'a>) -> Self {
        Self {
            war_id: &war.war_id,
            initiator_agent_id: &war.initiator_agent_id,
            aggressor_alliance_id: &war.aggressor_alliance_id,
            defender_alliance_id: &war.defender_alliance_id,
            objective: &war.objective,
            intensity: war.intensity,
            active: false,
            declared_mobilization_electricity_cost: war.declared_mobilization_electricity_cost,
            declared_mobilization_data_cost: war.declared_mobilization_data_cost,
            max_duration_ticks: war.max_duration_ticks,
            aggressor_score: conclusion.aggressor_score,
            defender_score: conclusion.defender_score,
            concluded_at: Some(conclusion.at),
            winner_alliance_id: Some(conclusion.winner),
            loser_alliance_id: Some(conclusion.loser(war)),
            settlement_summary: Some(conclusion.summary),
            participant_outcomes: conclusion.outcomes,
            declared_at: war.declared_at,
        }
    }
}
