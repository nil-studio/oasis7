//! RegisterActivityContract over one paid registration view. Keys denote
//! exact byte equality classes for this request. Host pins the actor, tick,
//! command, expected hash, effective registration and reverse staged cursor.
//! Host enforces identity, governance, hashing, payment, rollback and commit.
//! Any read, charge or hash failure aborts. Only a domain failure resolving
//! a scanned *member* maps to not external. Propagate counterparty errors.
//! Preserve a pending foreign conflict through the whole staged scan, even
//! when a later lookup is missing. Stop on a duplicate and still charge the
//! persisted lookup before deciding Existing. Do not prefilter the contract.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Controller {
    player: Key,
    root: Key,
}

impl Controller {
    fn overlaps(self, other: Controller) -> bool {
        self.player == other.player || self.root == other.root
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Contract {
    id: Key,
    creator: Key,
    counterparty: Key,
    atomic_exchange: bool,
    accepted: bool,
    expires: u64,
    settlement: i64,
    stake: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pause {
    EvidenceGap,
    SourceIntegrityFailed,
    Other,
    Running,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Registration { present: bool },
    Founder { actor: Key, founder: Key },
    Binding { matches: bool },
    Staged {
        organization: Key,
        contract: Key,
        previous_organization: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        previous_contract: Option<Key>,
        conflict: bool,
    },
    Foreign {
        organization: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        embedded_organization: Option<Key>,
        conflict: bool,
    },
    Existing { staged_duplicate: bool, stored: bool },
    Cases { open: bool },
    Agreement {
        actor: Key,
        contract: Key,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        latest: Option<Contract>,
    },
    Terms { actual: Key, expected: Key, conflict: bool },
    Other { organization: Key, embedded_organization: Key },
    Usage { present: bool },
    EndRegistrations { founder_present: bool },
    Alliance { present: bool },
    Member {
        counterparty: Controller,
        #[serde(deserialize_with = "Option::deserialize")]
        owner: Option<Controller>,
    },
    EndMembers { founder: Controller, counterparty: Controller },
    Approved { now: u64, started: bool, pause: Pause },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    NotEnabled,
    LookupController,
    Denied,
    VerifyBinding,
    ScanStaged,
    NextStaged { conflict: bool },
    ReadRegistration { key: Key, conflict: bool },
    ChargeLookupAndRejectDuplicate,
    CheckCases,
    ReadContract,
    MissingContract,
    NotAdmissible,
    HashTerms,
    ScanRegistrations,
    NextRegistration,
    LookupSource,
    MissingFounderBinding,
    ResolveCounterparty,
    NotExternal,
    ScanMembers,
    NextMember,
    VerifyApproval,
    Register {
        start_observation: Option<u64>,
        reset_cursor: Option<u64>,
        set_pause: Option<&'static str>,
    },
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I};
    match input {
        I::Registration { present: false } => NotEnabled,
        I::Registration { present: true } => LookupController,
        I::Founder { actor, founder } => if actor == founder { VerifyBinding } else { Denied },
        I::Binding { matches: false } => Denied,
        I::Binding { matches: true } => ScanStaged,
        I::Staged { organization, contract, previous_organization, previous_contract, conflict } => {
            if previous_contract != Some(contract) {
                NextStaged { conflict }
            } else if previous_organization == organization {
                ChargeLookupAndRejectDuplicate
            } else {
                ReadRegistration { key: previous_organization, conflict }
            }
        }
        I::Foreign { organization, embedded_organization, conflict } => NextStaged {
            conflict: conflict || embedded_organization.is_some_and(|id| id != organization),
        },
        I::Existing { staged_duplicate, stored } => {
            if staged_duplicate || stored { Denied } else { CheckCases }
        }
        I::Cases { open: true } => Denied,
        I::Cases { open: false } => ReadContract,
        I::Agreement { latest: None, .. } => MissingContract,
        I::Agreement { actor, contract, now, latest: Some(c) } => {
            if c.id != contract || c.creator != actor || c.counterparty == actor
                || !c.atomic_exchange || !c.accepted || c.expires < now
                || c.settlement <= 0 || c.stake < 0
            {
                NotAdmissible
            } else {
                HashTerms
            }
        }
        I::Terms { actual, expected, conflict } => {
            if actual != expected || conflict { NotAdmissible } else { ScanRegistrations }
        }
        I::Other { organization, embedded_organization } => {
            if organization == embedded_organization { NextRegistration } else { LookupSource }
        }
        I::Usage { present: true } => NotAdmissible,
        I::Usage { present: false } => NextRegistration,
        I::EndRegistrations { founder_present: false } => MissingFounderBinding,
        I::EndRegistrations { founder_present: true } => ResolveCounterparty,
        I::Alliance { present: false } => NotExternal,
        I::Alliance { present: true } => ScanMembers,
        I::Member { counterparty, owner } => {
            if owner.is_none_or(|c| c.overlaps(counterparty)) { NotExternal } else { NextMember }
        }
        I::EndMembers { founder, counterparty } => {
            if founder.overlaps(counterparty) { NotExternal } else { VerifyApproval }
        }
        // Read watermark only after approval. None leaves the old field
        // unchanged. On reset also clear the close hash and prior event pair.
        I::Approved { now, started, pause } => Register {
            start_observation: (!started).then_some(now),
            reset_cursor: (!started).then_some(now.saturating_sub(1)),
            set_pause: (!matches!(pause, Pause::EvidenceGap | Pause::SourceIntegrityFailed))
                .then_some("activity_close_pending"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Contract, Controller, Decision::*, Input::*, Pause, decide};

    #[test]
    fn registration_and_founder_binding_first() {
        assert_eq!(decide(Registration { present: false }), NotEnabled);
        assert_eq!(decide(Registration { present: true }), LookupController);
        assert_eq!(decide(Founder { actor: 1, founder: 2 }), Denied);
        assert_eq!(decide(Founder { actor: 1, founder: 1 }), VerifyBinding);
        assert_eq!(decide(Binding { matches: false }), Denied);
        assert_eq!(decide(Binding { matches: true }), ScanStaged);
    }

    #[test]
    fn reverse_scan_retains_foreign_conflict_and_stops_on_duplicate() {
        let row = |previous_organization, previous_contract| decide(Staged {
            organization: 1, contract: 3, previous_organization, previous_contract, conflict: true,
        });
        assert_eq!(row(1, None), NextStaged { conflict: true });
        assert_eq!(row(2, Some(4)), NextStaged { conflict: true });
        assert_eq!(row(2, Some(3)), ReadRegistration { key: 2, conflict: true });
        assert_eq!(row(1, Some(3)), ChargeLookupAndRejectDuplicate);
        let found = |embedded_organization, conflict| decide(Foreign {
            organization: 1, embedded_organization, conflict,
        });
        assert_eq!(found(None, false), NextStaged { conflict: false });
        assert_eq!(found(Some(1), false), NextStaged { conflict: false });
        assert_eq!(found(Some(2), false), NextStaged { conflict: true });
        assert_eq!(found(None, true), NextStaged { conflict: true });
    }

    #[test]
    fn duplicates_and_open_cases_precede_contract() {
        let check = |staged_duplicate, stored| decide(Existing { staged_duplicate, stored });
        assert_eq!(check(true, false), Denied);
        assert_eq!(check(false, true), Denied);
        assert_eq!(check(false, false), CheckCases);
        assert_eq!(decide(Cases { open: true }), Denied);
        assert_eq!(decide(Cases { open: false }), ReadContract);
    }

    fn contract() -> Contract {
        Contract {
            id: 2, creator: 1, counterparty: 7, atomic_exchange: true, accepted: true,
            expires: 60, settlement: 1, stake: 0,
        }
    }

    #[test]
    fn expiry_is_inclusive_but_contract_identity_and_terms_are_strict() {
        let read = |latest| decide(Agreement { actor: 1, contract: 2, now: 60, latest });
        assert_eq!(read(None), MissingContract);
        assert_eq!(read(Some(contract())), HashTerms);
        for invalid in [
            Contract { id: 5, ..contract() },
            Contract { creator: 3, ..contract() },
            Contract { counterparty: 1, ..contract() },
            Contract { atomic_exchange: false, ..contract() },
            Contract { accepted: false, ..contract() },
            Contract { expires: 59, ..contract() },
            Contract { settlement: 0, ..contract() },
            Contract { stake: -1, ..contract() },
        ] {
            assert_eq!(read(Some(invalid)), NotAdmissible);
        }
    }

    #[test]
    fn conflict_rejects_only_after_terms_and_own_registration_skips_lookup() {
        let terms = |actual, conflict| decide(Terms { expected: 9, actual, conflict });
        assert_eq!(terms(8, false), NotAdmissible);
        assert_eq!(terms(9, true), NotAdmissible);
        assert_eq!(terms(9, false), ScanRegistrations);
        assert_eq!(decide(Other { organization: 2, embedded_organization: 2 }), NextRegistration);
        assert_eq!(decide(Other { organization: 2, embedded_organization: 4 }), LookupSource);
        assert_eq!(decide(Usage { present: true }), NotAdmissible);
        assert_eq!(decide(EndRegistrations { founder_present: false }), MissingFounderBinding);
    }

    #[test]
    fn outside_member_and_founder_roots_and_players() {
        let party = Controller { player: 3, root: 5 };
        assert_eq!(decide(Alliance { present: false }), NotExternal);
        assert_eq!(decide(Member { counterparty: party, owner: None }), NotExternal);
        for owner in [Controller { player: 3, root: 9 }, Controller { player: 1, root: 5 }] {
            assert_eq!(decide(Member { counterparty: party, owner: Some(owner) }), NotExternal);
            assert_eq!(decide(EndMembers { founder: owner, counterparty: party }), NotExternal);
        }
        let founder = Controller { player: 1, root: 2 };
        assert_eq!(decide(Member { counterparty: party, owner: Some(founder) }), NextMember);
        assert_eq!(decide(EndMembers { founder, counterparty: party }), VerifyApproval);
    }

    #[test]
    fn initial_observation_resets_once_and_does_not_clear_a_gap() {
        let check = |now, started, pause| decide(Approved { now, started, pause });
        assert_eq!(check(0, false, Pause::Running), Register {
            start_observation: Some(0), reset_cursor: Some(0),
            set_pause: Some("activity_close_pending"),
        });
        assert_eq!(check(5, false, Pause::EvidenceGap), Register {
            start_observation: Some(5), reset_cursor: Some(4), set_pause: None,
        });
        assert_eq!(check(6, true, Pause::SourceIntegrityFailed), Register {
            start_observation: None, reset_cursor: None, set_pause: None,
        });
        assert_eq!(check(6, true, Pause::Other), Register {
            start_observation: None, reset_cursor: None, set_pause: Some("activity_close_pending"),
        });
    }
}
