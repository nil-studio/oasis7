//! Sparse native Tick ballot and tally edits in canonical outer-key order.
use super::{claims::Rows, tick_material_replay::visit_sorted};
use crate::gameplay_state::{GovernanceVoteBallotState, GovernanceVoteState};
use serde::{
    Serialize, Serializer,
    ser::{SerializeMap, SerializeStruct},
};
use std::collections::BTreeMap;

type Edit<'a, V> = (&'a str, Option<&'a V>);

#[derive(Debug)]
pub struct TickVoteRow<'a> {
    pub key: &'a str,
    pub ballots: Vec<Edit<'a, GovernanceVoteBallotState>>,
    pub tallies: Vec<Edit<'a, u64>>,
    pub total_weight: u64,
    pub last_updated_at: u64,
}

pub(super) struct TickVoteProjection<'a>(
    pub(super) &'a BTreeMap<String, GovernanceVoteState>,
    pub(super) &'a [TickVoteRow<'a>],
);

impl Serialize for TickVoteProjection<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        fn ordered<V>(rows: &[Edit<'_, V>]) -> bool {
            rows.windows(2).all(|pair| pair[0].0 < pair[1].0)
        }
        if !self.1.windows(2).all(|pair| pair[0].key < pair[1].key)
            || self
                .1
                .iter()
                .any(|row| !ordered(&row.ballots) || !ordered(&row.tallies))
        {
            return Err(serde::ser::Error::custom("invalid Tick vote row order"));
        }
        let additional = self.1.iter().filter(|edit| !self.0.contains_key(edit.key));
        let mut output = serializer.serialize_map(Some(self.0.len() + additional.count()))?;
        visit_sorted(
            self.0.iter().map(|(key, vote)| (key.as_str(), vote)),
            self.1.iter().map(|row| (row.key, row)),
            |key, retained, edit| match edit {
                Some(edit) => output.serialize_entry(key, &VoteRow { retained, edit }),
                None => output.serialize_entry(key, retained.expect("retained vote row")),
            },
        )?;
        output.end()
    }
}

struct VoteRow<'a> {
    retained: Option<&'a GovernanceVoteState>,
    edit: &'a TickVoteRow<'a>,
}

impl Serialize for VoteRow<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let empty_ballots = BTreeMap::new();
        let empty_tallies = BTreeMap::new();
        let mut output = serializer.serialize_struct("GovernanceVoteState", 5)?;
        output.serialize_field(
            "proposal_key",
            self.retained
                .map_or(self.edit.key, |row| row.proposal_key.as_str()),
        )?;
        output.serialize_field(
            "votes_by_agent",
            &Rows::new(
                self.retained
                    .map_or(&empty_ballots, |row| &row.votes_by_agent),
                &self.edit.ballots,
            ),
        )?;
        output.serialize_field(
            "tallies",
            &Rows::new(
                self.retained.map_or(&empty_tallies, |row| &row.tallies),
                &self.edit.tallies,
            ),
        )?;
        output.serialize_field("total_weight", &self.edit.total_weight)?;
        output.serialize_field("last_updated_at", &self.edit.last_updated_at)?;
        output.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{WorldState, WorldStateProjection};

    #[test]
    fn vote_projection_preserves_retained_proposal_alias_and_removed_tally() {
        let mut base = WorldState::default();
        base.governance_votes.insert(
            "outer".into(),
            GovernanceVoteState {
                proposal_key: "legacy-inner".into(),
                votes_by_agent: BTreeMap::new(),
                tallies: BTreeMap::from([("old".into(), 9)]),
                total_weight: 9,
                last_updated_at: 4,
            },
        );
        let ballot = GovernanceVoteBallotState {
            option: "new".into(),
            weight: 5,
            voted_at: 7,
        };
        let rows = [
            TickVoteRow {
                key: "outer",
                ballots: vec![("voter", Some(&ballot))],
                tallies: vec![("new", Some(&5)), ("old", None)],
                total_weight: 5,
                last_updated_at: 7,
            },
            TickVoteRow {
                key: "second",
                ballots: vec![("voter", Some(&ballot))],
                tallies: vec![("new", Some(&5))],
                total_weight: 5,
                last_updated_at: 7,
            },
        ];
        let mut expected = base.clone();
        let row = expected.governance_votes.get_mut("outer").unwrap();
        row.tallies = BTreeMap::from([("new".into(), 5)]);
        row.votes_by_agent.insert("voter".into(), ballot.clone());
        row.total_weight = 5;
        row.last_updated_at = 7;
        let mut second = row.clone();
        second.proposal_key = "second".into();
        expected.governance_votes.insert("second".into(), second);
        let projected = WorldStateProjection::borrowed(&base).with_tick_vote_rows(&rows);
        assert_eq!(
            serde_cbor::to_vec(&projected).unwrap(),
            serde_cbor::to_vec(&expected).unwrap()
        );
        let duplicate = [TickVoteRow {
            key: "outer",
            ballots: Vec::new(),
            tallies: vec![("old", None), ("old", Some(&9))],
            total_weight: 9,
            last_updated_at: 4,
        }];
        let projected = WorldStateProjection::borrowed(&base).with_tick_vote_rows(&duplicate);
        assert!(serde_cbor::to_vec(&projected).is_err());
    }
}
