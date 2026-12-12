//! Preserve native proposal wire fields while updating only the final result.
use super::tick_material_replay::visit_sorted;
use super::*;
use serde::ser::SerializeMap;

#[derive(Debug)]
pub struct TickGameplayFinalization {
    pub status: crate::gameplay_state::GovernanceProposalStatus,
    pub finalized_at: WorldTime,
    pub winning_option: Option<String>,
    pub winning_weight: u64,
    pub total_weight: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct TickGameplayProposals<'a> {
    pub opened: &'a [(&'a str, &'a GovernanceProposalState)],
    pub finalized: &'a [(&'a str, &'a TickGameplayFinalization)],
}

impl TickGameplayProposals<'_> {
    pub(super) fn serialize_proposals<S: SerializeStruct>(
        self,
        state: &WorldState,
        output: &mut S,
    ) -> Result<(), S::Error> {
        output.serialize_field(
            "governance_proposals",
            &ProposalMap(&state.governance_proposals, self),
        )
    }
}

struct ProposalMap<'a>(
    &'a BTreeMap<String, GovernanceProposalState>,
    TickGameplayProposals<'a>,
);

impl Serialize for ProposalMap<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Self(base, edits) = *self;
        if !edits.opened.windows(2).all(|pair| pair[0].0 < pair[1].0)
            || !edits.finalized.windows(2).all(|pair| pair[0].0 < pair[1].0)
        {
            return Err(serde::ser::Error::custom("tick proposal projection order"));
        }
        let added = edits
            .opened
            .iter()
            .filter(|(key, _)| !base.contains_key(*key))
            .count();
        let mut map = serializer.serialize_map(Some(base.len() + added))?;
        let mut finalized = edits.finalized.iter().copied().peekable();
        visit_sorted(
            base.iter().map(|(key, row)| (key.as_str(), row)),
            edits.opened.iter().copied(),
            |key, base, opened| {
                let row = opened.or(base).expect("merged proposal row exists");
                if let Some((_, result)) = finalized.next_if(|(closed, _)| *closed == key) {
                    map.serialize_entry(key, &FinalProposal::new(row, result))
                } else {
                    map.serialize_entry(key, row)
                }
            },
        )?;
        if finalized.next().is_some() {
            return Err(serde::ser::Error::custom(
                "tick finalization is missing its proposal",
            ));
        }
        map.end()
    }
}

#[derive(Serialize)]
#[serde(rename = "GovernanceProposalState")]
struct FinalProposal<'a> {
    proposal_key: &'a str,
    proposer_agent_id: &'a str,
    title: &'a str,
    description: &'a str,
    options: &'a [String],
    voting_window_ticks: u64,
    quorum_weight: u64,
    pass_threshold_bps: u16,
    opened_at: WorldTime,
    closes_at: WorldTime,
    status: crate::gameplay_state::GovernanceProposalStatus,
    finalized_at: Option<WorldTime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    winning_option: Option<&'a str>,
    winning_weight: u64,
    total_weight_at_finalize: u64,
    snapshot_at_tick: WorldTime,
    vote_weight_snapshot: &'a BTreeMap<String, GovernanceVoteWeightSnapshotState>,
}

impl<'a> FinalProposal<'a> {
    fn new(base: &'a GovernanceProposalState, result: &'a TickGameplayFinalization) -> Self {
        Self {
            proposal_key: &base.proposal_key,
            proposer_agent_id: &base.proposer_agent_id,
            title: &base.title,
            description: &base.description,
            options: &base.options,
            voting_window_ticks: base.voting_window_ticks,
            quorum_weight: base.quorum_weight,
            pass_threshold_bps: base.pass_threshold_bps,
            opened_at: base.opened_at,
            closes_at: base.closes_at,
            status: result.status,
            finalized_at: Some(result.finalized_at),
            winning_option: result.winning_option.as_deref(),
            winning_weight: result.winning_weight,
            total_weight_at_finalize: result.total_weight,
            snapshot_at_tick: base.snapshot_at_tick,
            vote_weight_snapshot: &base.vote_weight_snapshot,
        }
    }
}
