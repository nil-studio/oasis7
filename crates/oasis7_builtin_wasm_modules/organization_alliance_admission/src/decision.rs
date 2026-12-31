//! One paid step of native alliance admission. The host owns SC-32 selection,
//! the new-form freeze before proposer lookup, authorization and publication.
//! It binds one request, roster and cursor, stopping at the first denial.
//! Legacy membership uses the stored slice, including duplicate rows.
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

const MIN: u64 = 2;
const MAX: u64 = 16;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Proposer,
    Founder,
    Operator,
    Target,
    Dissolver,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scan {
    Operator,
    Dissolver,
    Joiner,
    Leaver,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Join,
    Leave,
    Dissolve,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Actor {
        role: Role,
        exists: bool,
    },
    Key {
        raw: String,
    },
    FormLookup {
        exists: bool,
    },
    Charter {
        raw: String,
    },
    Seed {
        proposer: String,
    },
    Member {
        raw: String,
    },
    CompareFounder {
        candidate: String,
        current: String,
    },
    // At the first greater row or after exhausting the sorted prefix.
    Position {
        count: u64,
    },
    RosterComplete {
        count: u64,
    },
    FounderAlliance {
        #[serde(deserialize_with = "Option::deserialize")]
        alliance: Option<String>,
        last: bool,
    },
    MembersLookup {
        exists: bool,
    },
    Row {
        scan: Scan,
        actor: String,
        current: String,
    },
    Exhausted {
        scan: Scan,
    },
    JoinerAlliance {
        #[serde(deserialize_with = "Option::deserialize")]
        alliance: Option<String>,
    },
    War {
        change: Change,
        active: bool,
    },
    JoinCount {
        count: u64,
    },
    LeaveCount {
        count: u64,
    },
    Reason {
        raw: String,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    MissingActor,
    ReadTarget,
    ReadKey,
    EmptyKey,
    LookupAlliance { key: String },
    Duplicate,
    ReadCharter,
    EmptyCharter,
    ReadProposer { charter: String },
    SeedRoster { member: String },
    ReadMember,
    FindPosition { member: String },
    ReadNext,
    CheckCapacity,
    InsertFounder,
    TooMany,
    TooFewFounders,
    ReadFounder,
    ReadAffiliation,
    AlreadyMember { alliance: String },
    MissingAlliance,
    ScanOperator,
    OperatorOutside,
    ScanTarget,
    AlreadyIn,
    AlreadyElsewhere { alliance: String },
    MemberOutside,
    ReadWar,
    ActiveWar { dissolve: bool },
    ReadJoinCount,
    ReadLeaveCount,
    TooFewRemaining,
    ReadReason,
    EmptyReason,
    Dissolve { reason: String },
    Admit,
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Actor { exists: false, .. } => MissingActor,
        Input::Actor { role, .. } => match role {
            Role::Proposer | Role::Target | Role::Dissolver => ReadKey,
            Role::Operator => ReadTarget,
            Role::Founder => ReadAffiliation,
        },
        Input::Key { raw } => match raw.trim() {
            "" => EmptyKey,
            key => LookupAlliance { key: key.into() },
        },
        Input::FormLookup { exists: true } => Duplicate,
        Input::FormLookup { exists: false } => ReadCharter,
        Input::Charter { raw } => match raw.trim() {
            "" => EmptyCharter,
            charter => ReadProposer {
                charter: charter.into(),
            },
        },
        // Only the later roster seed is trimmed. Retain even a blank seed.
        Input::Seed { proposer } => SeedRoster {
            member: proposer.trim().into(),
        },
        Input::Member { raw } => match raw.trim() {
            "" => ReadMember,
            member => FindPosition {
                member: member.into(),
            },
        },
        Input::CompareFounder { candidate, current } => match candidate.cmp(&current) {
            Ordering::Equal => ReadMember,
            Ordering::Less => CheckCapacity,
            Ordering::Greater => ReadNext,
        },
        // Host charges count - index + 1 moves before shifting the roster.
        Input::Position { count } if count >= MAX => TooMany,
        Input::Position { .. } => InsertFounder,
        Input::RosterComplete { count } if count < MIN => TooFewFounders,
        Input::RosterComplete { .. } => ReadFounder,
        Input::FounderAlliance { alliance, last } => match alliance {
            Some(alliance) => AlreadyMember { alliance },
            None if last => Admit,
            None => ReadFounder,
        },
        Input::MembersLookup { exists: false } => MissingAlliance,
        Input::MembersLookup { exists: true } => ScanOperator,
        // Both scans compare raw IDs from index zero, stopping at equality.
        Input::Row {
            scan,
            actor,
            current,
        } => {
            if actor != current {
                return ReadNext;
            }
            match scan {
                Scan::Operator => ScanTarget,
                Scan::Dissolver | Scan::Leaver => ReadWar,
                Scan::Joiner => AlreadyIn,
            }
        }
        Input::Exhausted { scan } => match scan {
            Scan::Operator | Scan::Dissolver => OperatorOutside,
            Scan::Joiner => ReadAffiliation,
            Scan::Leaver => MemberOutside,
        },
        Input::JoinerAlliance { alliance } => match alliance {
            Some(alliance) => AlreadyElsewhere { alliance },
            None => ReadWar,
        },
        Input::War { change, active } => {
            if active {
                return ActiveWar {
                    dissolve: matches!(change, Change::Dissolve),
                };
            }
            match change {
                Change::Join => ReadJoinCount,
                Change::Leave => ReadLeaveCount,
                Change::Dissolve => ReadReason,
            }
        }
        Input::JoinCount { count } if count.saturating_add(1) > MAX => TooMany,
        Input::LeaveCount { count } if count <= MIN => TooFewRemaining,
        Input::JoinCount { .. } | Input::LeaveCount { .. } => Admit,
        Input::Reason { raw } => match raw.trim() {
            "" => EmptyReason,
            reason => Dissolve {
                reason: reason.into(),
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Change, Decision::*, Input::*, Role, Scan, decide};

    #[test]
    fn raw_proposer_lookup_precedes_key_charter_and_trimmed_seed() {
        let proposer = |exists| {
            decide(Actor {
                role: Role::Proposer,
                exists,
            })
        };
        assert_eq!(proposer(false), MissingActor);
        assert_eq!(proposer(true), ReadKey);
        let key = |raw: &str| decide(Key { raw: raw.into() });
        assert_eq!(key("\u{3000}"), EmptyKey);
        assert_eq!(key(" A "), LookupAlliance { key: "A".into() });
        assert_eq!(decide(FormLookup { exists: true }), Duplicate);
        assert_eq!(decide(FormLookup { exists: false }), ReadCharter);
        let text = |raw: &str| decide(Charter { raw: raw.into() });
        assert_eq!(text(" "), EmptyCharter);
        let charter = "a  b".into();
        assert_eq!(text(" a  b\n"), ReadProposer { charter });
        let proposer = " ".into();
        let member = String::new();
        assert_eq!(decide(Seed { proposer }), SeedRoster { member });
    }

    #[test]
    fn sorted_insertion_checks_duplicates_before_capacity() {
        let entry = |raw: &str| decide(Member { raw: raw.into() });
        assert_eq!(entry(" "), ReadMember);
        let candidate = "b".to_owned();
        let member = candidate.clone();
        assert_eq!(entry(" b "), FindPosition { member });
        let compare = |current: &str| {
            decide(CompareFounder {
                candidate: candidate.clone(),
                current: current.into(),
            })
        };
        assert_eq!(compare("a"), ReadNext);
        assert_eq!(compare("b"), ReadMember);
        assert_eq!(compare("c"), CheckCapacity);
        assert_eq!(decide(Position { count: 15 }), InsertFounder);
        assert_eq!(decide(Position { count: 16 }), TooMany);
    }

    #[test]
    fn only_a_complete_roster_checks_each_actor_then_affiliation() {
        assert_eq!(decide(RosterComplete { count: 1 }), TooFewFounders);
        assert_eq!(decide(RosterComplete { count: 2 }), ReadFounder);
        let actor = |exists| {
            decide(Actor {
                role: Role::Founder,
                exists,
            })
        };
        assert_eq!(actor(false), MissingActor);
        assert_eq!(actor(true), ReadAffiliation);
        let check = |alliance, last| decide(FounderAlliance { alliance, last });
        let alliance = String::new();
        assert_eq!(check(Some("".into()), true), AlreadyMember { alliance });
        assert_eq!(check(None, false), ReadFounder);
        assert_eq!(check(None, true), Admit);
    }

    #[test]
    fn membership_actor_and_operator_checks_before_target_scan() {
        let actor = |role, exists| decide(Actor { role, exists });
        assert_eq!(actor(Role::Operator, false), MissingActor);
        assert_eq!(actor(Role::Operator, true), ReadTarget);
        assert_eq!(actor(Role::Target, false), MissingActor);
        assert_eq!(actor(Role::Target, true), ReadKey);
        assert_eq!(actor(Role::Dissolver, true), ReadKey);
        assert_eq!(decide(MembersLookup { exists: false }), MissingAlliance);
        assert_eq!(decide(MembersLookup { exists: true }), ScanOperator);
        let row = |scan, current: &str| {
            decide(Row {
                scan,
                actor: "a".into(),
                current: current.into(),
            })
        };
        assert_eq!(row(Scan::Operator, " a"), ReadNext);
        let scan = Scan::Operator;
        assert_eq!(decide(Exhausted { scan }), OperatorOutside);
        assert_eq!(row(Scan::Operator, "a"), ScanTarget);
        assert_eq!(row(Scan::Dissolver, "a"), ReadWar);
        assert_eq!(row(Scan::Joiner, "a"), AlreadyIn);
        assert_eq!(row(Scan::Leaver, "a"), ReadWar);
    }

    #[test]
    fn only_absent_joiners_read_affiliation_then_war_before_size() {
        let exhausted = |scan| decide(Exhausted { scan });
        assert_eq!(exhausted(Scan::Leaver), MemberOutside);
        assert_eq!(exhausted(Scan::Joiner), ReadAffiliation);
        let current = |alliance| decide(JoinerAlliance { alliance });
        let alliance = " x ".into();
        assert_eq!(current(Some(" x ".into())), AlreadyElsewhere { alliance });
        assert_eq!(current(None), ReadWar);
        let war = |change, active| decide(War { change, active });
        assert_eq!(war(Change::Join, true), ActiveWar { dissolve: false });
        assert_eq!(war(Change::Join, false), ReadJoinCount);
        assert_eq!(decide(JoinCount { count: 15 }), Admit);
        assert_eq!(decide(JoinCount { count: 16 }), TooMany);
        assert_eq!(decide(JoinCount { count: u64::MAX }), TooMany);
        assert_eq!(war(Change::Leave, false), ReadLeaveCount);
        assert_eq!(decide(LeaveCount { count: 2 }), TooFewRemaining);
        assert_eq!(decide(LeaveCount { count: 3 }), Admit);
    }

    #[test]
    fn active_war_precedes_paid_dissolution_reason() {
        let war = |active| {
            decide(War {
                change: Change::Dissolve,
                active,
            })
        };
        assert_eq!(war(true), ActiveWar { dissolve: true });
        assert_eq!(war(false), ReadReason);
        let text = |raw: &str| decide(Reason { raw: raw.into() });
        assert_eq!(text("\t"), EmptyReason);
        let reason = "old  key".into();
        assert_eq!(text(" old  key "), Dissolve { reason });
    }
}
