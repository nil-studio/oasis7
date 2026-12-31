//! One paid step of CastGovernanceVote. The host binds the steps to one
//! request and proposal, retaining the trimmed outer key and option. Stop
//! scanning at the first match. Only replay replaces ballots and tallies.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Active,
    Frozen,
    Expelled,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    status: Status,
    cap: u32,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Voter {
        exists: bool,
    },
    ProposalKey {
        raw: String,
    },
    ProposalLookup {
        exists: bool,
    },
    Proposal {
        open: bool,
        now: u64,
        closes_at: u64,
    },
    OptionText {
        raw: String,
    },
    Candidate {
        option: String,
        candidate: String,
        weight: u32,
    },
    OptionsExhausted,
    Snapshot {
        empty: bool,
    },
    SnapshotLookup {
        row_key: String,
        identity: Option<Identity>,
        weight: u32,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    MissingVoter,
    ReadKey,
    EmptyProposal,
    LookupProposal { key: String },
    MissingProposal,
    ReadProposal,
    ClosedProposal,
    ProposalExpired { closes_at: u64 },
    ReadOption,
    EmptyOption,
    ScanOptions { option: String },
    ReadNextCandidate,
    OptionUnavailable,
    ZeroWeight,
    WeightTooLarge,
    ReadSnapshot,
    LookupVoter,
    MissingSnapshot { row_key: String },
    InactiveSnapshot { row_key: String, status: Status },
    ZeroCap { row_key: String },
    AboveCap { row_key: String, limit: u32 },
    Admit,
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Voter { exists: false } => MissingVoter,
        Input::Voter { exists: true } => ReadKey,
        Input::ProposalKey { raw } => match raw.trim() {
            "" => EmptyProposal,
            key => LookupProposal { key: key.into() },
        },
        Input::ProposalLookup { exists: false } => MissingProposal,
        Input::ProposalLookup { exists: true } => ReadProposal,
        Input::Proposal {
            open,
            now,
            closes_at,
        } => {
            if !open {
                ClosedProposal
            } else if now > closes_at {
                ProposalExpired { closes_at }
            } else {
                ReadOption
            }
        }
        Input::OptionText { raw } => match raw.trim() {
            "" => EmptyOption,
            option => ScanOptions {
                option: option.into(),
            },
        },
        Input::Candidate {
            option,
            candidate,
            weight,
        } => {
            if candidate != option {
                ReadNextCandidate
            } else if weight == 0 {
                ZeroWeight
            } else if weight > 100 {
                WeightTooLarge
            } else {
                ReadSnapshot
            }
        }
        Input::OptionsExhausted => OptionUnavailable,
        Input::Snapshot { empty: true } => Admit,
        Input::Snapshot { empty: false } => LookupVoter,
        // Legacy rows can carry an inner key different from the lookup key.
        // Only snapshot diagnostics identify the proposal by that inner key.
        Input::SnapshotLookup {
            row_key,
            identity,
            weight,
        } => {
            let Some(Identity { status, cap }) = identity else {
                return MissingSnapshot { row_key };
            };
            if status != Status::Active {
                InactiveSnapshot { row_key, status }
            } else if cap == 0 {
                ZeroCap { row_key }
            } else if weight > cap {
                AboveCap {
                    row_key,
                    limit: cap,
                }
            } else {
                Admit
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Identity, Input::*, Status, decide};

    #[test]
    fn voter_and_outer_key_precede_proposal_fields() {
        assert_eq!(decide(Voter { exists: false }), MissingVoter);
        assert_eq!(decide(Voter { exists: true }), ReadKey);
        let key = |raw: &str| decide(ProposalKey { raw: raw.into() });
        assert_eq!(key("  "), EmptyProposal);
        let outer = "outer".into();
        assert_eq!(key(" outer "), LookupProposal { key: outer });
        assert_eq!(decide(ProposalLookup { exists: false }), MissingProposal);
        assert_eq!(decide(ProposalLookup { exists: true }), ReadProposal);
    }

    #[test]
    fn status_precedes_the_inclusive_deadline() {
        let check = |open, now| {
            decide(Proposal {
                open,
                now,
                closes_at: 7,
            })
        };
        assert_eq!(check(false, 8), ClosedProposal);
        assert_eq!(check(true, 8), ProposalExpired { closes_at: 7 });
        assert_eq!(check(true, 7), ReadOption);
    }

    #[test]
    fn first_exact_candidate_ends_the_scan_before_snapshot_work() {
        let text = |raw: &str| decide(OptionText { raw: raw.into() });
        assert_eq!(text(" "), EmptyOption);
        let option = "yes".into();
        assert_eq!(text(" yes "), ScanOptions { option });
        let check = |candidate: &str, weight| {
            decide(Candidate {
                option: "yes".into(),
                candidate: candidate.into(),
                weight,
            })
        };
        assert_eq!(check(" yes ", 0), ReadNextCandidate);
        assert_eq!(decide(OptionsExhausted), OptionUnavailable);
        assert_eq!(check("yes", 0), ZeroWeight);
        assert_eq!(check("yes", 101), WeightTooLarge);
        assert_eq!(check("yes", 1), ReadSnapshot);
        assert_eq!(check("yes", 100), ReadSnapshot);
    }

    #[test]
    fn nonempty_snapshot_requires_active_identity_then_positive_cap() {
        assert_eq!(decide(Snapshot { empty: true }), Admit);
        assert_eq!(decide(Snapshot { empty: false }), LookupVoter);
        let lookup = |identity| {
            decide(SnapshotLookup {
                row_key: " inner ".into(),
                identity,
                weight: 3,
            })
        };
        let row_key = " inner ".into();
        assert_eq!(lookup(None), MissingSnapshot { row_key });
        let check = |status, cap| lookup(Some(Identity { status, cap }));
        for status in [Status::Frozen, Status::Expelled] {
            let row_key = " inner ".into();
            assert_eq!(check(status, 0), InactiveSnapshot { row_key, status });
        }
        let row_key = " inner ".into();
        assert_eq!(check(Status::Active, 0), ZeroCap { row_key });
        assert_eq!(
            check(Status::Active, 2),
            AboveCap {
                row_key: " inner ".into(),
                limit: 2,
            }
        );
        assert_eq!(check(Status::Active, 3), Admit);
    }
}
