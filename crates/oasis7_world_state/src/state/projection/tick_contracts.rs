//! Borrowed native contract and economic rows in canonical WorldState order.
use super::*;
use serde::ser::SerializeMap;

#[derive(Debug, Clone, Copy)]
pub struct TickContractFields<'a> {
    pub contracts: &'a [(&'a str, &'a EconomicContractState)],
    pub pair_times: &'a [(&'a str, &'a WorldTime)],
    pub window_started: &'a [(&'a str, &'a WorldTime)],
    pub window_accumulated: &'a [(&'a str, &'a i64)],
    pub scores: &'a [(&'a str, &'a i64)],
    pub organization_settlements: &'a [TickOrganizationSettlement<'a>],
}

impl TickContractFields<'_> {
    pub(super) fn serialize_contracts<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field(
            "economic_contracts",
            &Rows(&state.economic_contracts, self.contracts),
        )
    }

    pub(super) fn serialize_reputation<S: SerializeStruct>(
        &self,
        state: &WorldState,
        wars: Option<&TickWarFields<'_>>,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field(
            "contract_pair_last_success_settled_at",
            &Rows(
                &state.contract_pair_last_success_settled_at,
                self.pair_times,
            ),
        )?;
        out.serialize_field(
            "reputation_reward_window_started_at",
            &Rows(
                &state.reputation_reward_window_started_at,
                self.window_started,
            ),
        )?;
        out.serialize_field(
            "reputation_reward_window_accumulated",
            &Rows(
                &state.reputation_reward_window_accumulated,
                self.window_accumulated,
            ),
        )?;
        if let Some(wars) = wars.filter(|_| self.scores.is_empty()) {
            wars.serialize_reputation(state, out)
        } else {
            out.serialize_field(
                "reputation_scores",
                &Rows(&state.reputation_scores, self.scores),
            )
        }
    }
}

struct Rows<'a, V>(&'a BTreeMap<String, V>, &'a [(&'a str, &'a V)]);

impl<V: Serialize> Serialize for Rows<'_, V> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Self(base, changes) = *self;
        if !changes.windows(2).all(|pair| pair[0].0 < pair[1].0) {
            return Err(serde::ser::Error::custom(
                "contract projection keys out of order",
            ));
        }
        let new = changes
            .iter()
            .filter(|(key, _)| !base.contains_key(*key))
            .count();
        let mut output = serializer.serialize_map(Some(base.len() + new))?;
        let mut changes = changes.iter().copied().peekable();
        for (key, value) in base {
            while let Some((before, update)) = changes.next_if(|(before, _)| *before < key.as_str())
            {
                output.serialize_entry(before, update)?;
            }
            let (_, value) = changes
                .next_if(|(equal, _)| *equal == key.as_str())
                .unwrap_or((key, value));
            output.serialize_entry(key, value)?;
        }
        for (key, value) in changes {
            output.serialize_entry(key, value)?;
        }
        output.end()
    }
}
