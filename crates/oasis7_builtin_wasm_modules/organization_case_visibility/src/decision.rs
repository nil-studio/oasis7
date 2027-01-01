//! Private read steps for continuity, legacy protection requests and activity
//! contract suggestions. The host binds the authenticated audience, charged
//! snapshot, cursors and sets across pages. It rechecks disclosure separately.
//! No result approves a contract, establishes authority or writes world state.
//! Exact-byte handles reserve 0 for "". Only the continuity projection uses
//! this fallback for an absent reader. Never turn a control error into absence.
//! Leave availability and consumed effects untouched. Always mask nested
//! entries independently before applying the case-level decision.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Viewer {
    #[serde(deserialize_with = "Option::deserialize")]
    reader: Option<Key>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    MembershipHistory,
    ActivityReceipts,
    Asset,
    Registration,
    Case,
    Candidate,
    Remedy,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Controller {
    root: Key,
    player: Key,
    source: Key,
    generation: u64,
}

impl Controller {
    fn complete(self) -> bool {
        self.root != 0 && self.player != 0 && self.source != 0 && self.generation != 0
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    AwaitingNotice,
    Notice,
    Protection,
    CandidateCollection,
    Protected,
    Disposition,
    Resolved,
    Cancelled,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    // Build the full role set from embedded registration organization IDs.
    Continuity { viewer: Viewer },
    Founder { reader: Key, founder: Key, organization: Key },
    Appointment { found: bool, organization: Key },
    Adjudicator { found: bool, organization: Key },
    Successor { reader: Key, id: Key, organization: Key },
    SuccessorsEnd {},
    Maintainer { reader: Key, id: Key, organization: Key },
    MaintainersEnd {},
    // Use the parent case's embedded organization for both nested bodies.
    Lookup { field: Field, outer: Key, organization: Key },
    // Authorization is membership in the completed role set for Lookup.key.
    // Asset uses its contributor only after a miss. Case uses the candidate
    // map key only after recipient and organization tests both miss.
    Entry { field: Field, authorized: bool },
    Contributor { reader: Key, contributor: Key },
    Recipient { found: bool },
    CandidateKey { found: bool },
    CandidateBody { reader: Key, candidate_id: Key },
    RemedyBody { reader: Key, requester: Key },
    // Legacy cases use Option equality, including on the delegate scan.
    LegacyFounder { viewer: Viewer, founder: Key },
    LegacyGrant { viewer: Viewer, delegate: Key },
    LegacyGrantsEnd {},
    LegacyRequest { viewer: Viewer, requester: Key },
    // Activity candidates are computed on the full, unredacted state.
    Candidates {
        viewer: Viewer,
        #[serde(deserialize_with = "Option::deserialize")]
        world: Option<Key>,
    },
    Registration {
        reader: Key,
        founder: Key,
        version: u32,
        world: Key,
        registered_world: Key,
    },
    // Lookup and owner resolution both run, even on a missing binding.
    FounderBinding {
        #[serde(deserialize_with = "Option::deserialize")]
        binding: Option<Controller>,
        #[serde(deserialize_with = "Option::deserialize")]
        current: Option<Controller>,
    },
    CaseRow { organization: Key, case_org: Key, phase: Phase },
    CasesEnd {},
    Alliance { found: bool },
    FounderAgain { found: bool },
    // Resolve the complete member list before opening the contract cursor.
    Member {
        #[serde(deserialize_with = "Option::deserialize")]
        current: Option<Controller>,
    },
    MembersEnd {},
    // Iterate values. Never compare the embedded contract ID to its map key.
    Contract {
        reader: Key,
        creator: Key,
        counterparty: Key,
        atomic_exchange: bool,
        accepted: bool,
        expires_at: u64,
        now: u64,
        settlement: i64,
        stake: i64,
    },
    OwnSource { found: bool },
    OtherRegistration { organization: Key, other: Key },
    OtherSource { found: bool },
    OthersEnd {},
    Counterparty {
        #[serde(deserialize_with = "Option::deserialize")]
        current: Option<Controller>,
    },
    // Visit resolved members first, then the re-read founder binding.
    Overlap { counterparty: Controller, other: Controller, founder: bool },
    // The host computes the canonical terms hash. Null denotes a domain
    // error, never a read or resource limit failure.
    Terms {
        organization_id: Key,
        contract_id: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        expected_terms_hash: Option<Key>,
        expires_at: u64,
    },
    CandidatesEnd {},
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    WalkRoles { reader: Key },
    AddOrganization { key: Key },
    CheckAppointment,
    CheckAdjudicator,
    NextSuccessor,
    NextMaintainer,
    SkipRole,
    CheckOrganization { key: Key },
    LookupCaseOrganization,
    LookupCandidateOrganization,
    LookupRemedyOrganization,
    CheckContributor,
    CheckCandidateKey,
    Keep,
    Remove,
    // Apply to a private copy. Clear empties the existing string or
    // collection, null removes an optional value, zero resets a number.
    Redact {
        clear: &'static [&'static str],
        null: Option<&'static str>,
        zero: Option<&'static str>,
    },
    KeepAllRequests,
    NextGrant,
    FilterRequests,
    EmptyCandidates,
    NextRegistration,
    ResolveFounder,
    NextCase,
    ReadAlliance,
    ReadFounderBinding,
    NextMember,
    StoreMember,
    NextContract,
    CheckOwnSource,
    NextOtherRegistration,
    CheckOtherSource,
    ResolveCounterparty,
    NextOverlap,
    HashTerms,
    Append {
        organization_id: Key,
        contract_id: Key,
        expected_terms_hash: Key,
        expires_at: u64,
    },
    // Compare original UTF-8 bytes, not handles. Preserve all ties.
    StableSort { keys: [&'static str; 2] },
}

fn entry(field: Field, authorized: bool) -> Decision {
    use self::Decision::*;
    if authorized {
        return Keep;
    }
    match field {
        Field::MembershipHistory | Field::ActivityReceipts => Remove,
        Field::Asset => CheckContributor,
        Field::Case => CheckCandidateKey,
        Field::Registration => Redact {
            clear: &[
                "residual_share_bps",
                "controller_bindings",
                "membership_controller_bindings",
                "activity_sources",
                "appointment_authorities",
                "remedy_adjudicators",
                "designated_successors",
                "neutral_maintainers",
            ],
            null: None,
            zero: None,
        },
        Field::Candidate => Redact {
            clear: &[
                "controller_root_id",
                "controller_player_id",
                "controller_source_id",
                "budget_ref",
                "budget_snapshot",
                "qualification_receipts",
                "conflict_disclosures",
                "acceptance_receipt",
            ],
            null: None,
            zero: Some("controller_generation"),
        },
        Field::Remedy => Redact {
            clear: &["fact_ref", "evidence_refs", "supported_scope_refs"],
            null: Some("adjudication_ref"),
            zero: None,
        },
    }
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I};
    match input {
        I::Continuity { viewer } => WalkRoles { reader: viewer.reader.unwrap_or_default() },
        I::Founder { reader, founder, organization } if reader == founder => {
            AddOrganization { key: organization }
        }
        I::Founder { .. } => CheckAppointment,
        I::Appointment { found: true, organization }
        | I::Adjudicator { found: true, organization } => AddOrganization { key: organization },
        I::Appointment { .. } => CheckAdjudicator,
        I::Adjudicator { .. } => NextSuccessor,
        I::Successor { reader, id, organization } | I::Maintainer { reader, id, organization }
            if reader == id =>
        {
            AddOrganization { key: organization }
        }
        I::Successor { .. } => NextSuccessor,
        I::SuccessorsEnd {} | I::Maintainer { .. } => NextMaintainer,
        I::MaintainersEnd {} => SkipRole,
        I::Lookup { field, outer, organization } => {
            let key = match field {
                Field::MembershipHistory | Field::ActivityReceipts | Field::Registration => outer,
                _ => organization,
            };
            CheckOrganization { key }
        }
        I::Entry { field, authorized } => entry(field, authorized),
        I::Contributor { reader, contributor } if reader == contributor => Keep,
        I::Contributor { .. } => Remove,
        // A case mask is deferred until every nested candidate and remedy
        // has been checked. Keep on the case never bypasses either pass.
        I::Recipient { found: true } | I::CandidateKey { found: true } => Keep,
        I::Recipient { found: false } => LookupCaseOrganization,
        I::CandidateKey { found: false } => Redact {
            clear: &["manifest_asset_refs", "recipients", "handoff_scope_refs"],
            null: Some("trigger_activity_receipt"),
            zero: None,
        },
        I::CandidateBody { reader, candidate_id } if reader == candidate_id => Keep,
        I::CandidateBody { .. } => LookupCandidateOrganization,
        I::RemedyBody { reader, requester } if reader == requester => Keep,
        I::RemedyBody { .. } => LookupRemedyOrganization,
        I::LegacyFounder { viewer, founder } if viewer.reader == Some(founder) => KeepAllRequests,
        I::LegacyGrant { viewer, delegate } if viewer.reader == Some(delegate) => KeepAllRequests,
        I::LegacyFounder { .. } | I::LegacyGrant { .. } => NextGrant,
        I::LegacyGrantsEnd {} => FilterRequests,
        I::LegacyRequest { viewer, requester } if viewer.reader == Some(requester) => Keep,
        I::LegacyRequest { .. } => Remove,
        I::Candidates { viewer, world } if viewer.reader.is_some() && world.is_some() => {
            NextRegistration
        }
        I::Candidates { .. } => EmptyCandidates,
        I::Registration { reader, founder, version, world, registered_world } => {
            if reader == founder && version == 1 && world == registered_world {
                ResolveFounder
            } else {
                NextRegistration
            }
        }
        I::FounderBinding { binding: Some(binding), current }
            if binding.complete() && current == Some(binding) =>
        {
            NextCase
        }
        I::FounderBinding { .. } => NextRegistration,
        I::CaseRow { organization, case_org, phase } => {
            if organization != case_org || matches!(phase, Phase::Resolved | Phase::Cancelled) {
                NextCase
            } else {
                NextRegistration
            }
        }
        I::CasesEnd {} => ReadAlliance,
        I::Alliance { found: false } | I::FounderAgain { found: false } => NextRegistration,
        I::Alliance { found: true } => ReadFounderBinding,
        I::FounderAgain { found: true } => NextMember,
        I::Member { current: Some(owner) } if owner.complete() => StoreMember,
        I::Member { .. } => NextRegistration,
        I::MembersEnd {} => NextContract,
        I::Contract {
            reader,
            creator,
            counterparty,
            atomic_exchange,
            accepted,
            expires_at,
            now,
            settlement,
            stake,
        } => {
            if creator == reader
                && counterparty != reader
                && atomic_exchange
                && accepted
                && expires_at >= now
                && settlement > 0
                && stake >= 0
            {
                CheckOwnSource
            } else {
                NextContract
            }
        }
        I::OwnSource { found: true } | I::OtherSource { found: true } => NextContract,
        I::OwnSource { found: false } | I::OtherSource { found: false } => NextOtherRegistration,
        I::OtherRegistration { organization, other } if organization == other => {
            NextOtherRegistration
        }
        I::OtherRegistration { .. } => CheckOtherSource,
        I::OthersEnd {} => ResolveCounterparty,
        I::Counterparty { current: Some(owner) } if owner.complete() => NextOverlap,
        I::Counterparty { .. } => NextContract,
        I::Overlap { counterparty, other, founder } => {
            if other.player == counterparty.player || other.root == counterparty.root {
                NextContract
            } else if founder {
                HashTerms
            } else {
                NextOverlap
            }
        }
        I::Terms { organization_id, contract_id, expected_terms_hash: Some(hash), expires_at } => {
            Append { organization_id, contract_id, expected_terms_hash: hash, expires_at }
        }
        I::Terms { .. } => NextContract,
        I::CandidatesEnd {} => StableSort { keys: ["organization_id", "contract_id"] },
    }
}

#[cfg(test)]
mod tests {
    use super::{Controller, Decision::*, Field, Input as I, Phase, Viewer, decide};
    use serde_json::json;

    fn named() -> Viewer {
        Viewer { reader: Some(4) }
    }

    fn owner(root: u64, player: u64) -> Controller {
        Controller { root, player, source: 3, generation: 1 }
    }

    #[test]
    fn anonymous_empty_fallback_is_confined_to_continuity() {
        let anonymous = || Viewer { reader: None };
        assert_eq!(decide(I::Continuity { viewer: anonymous() }), WalkRoles { reader: 0 });
        assert_eq!(decide(I::LegacyFounder { viewer: anonymous(), founder: 0 }), NextGrant);
        assert_eq!(decide(I::LegacyRequest { viewer: anonymous(), requester: 0 }), Remove);
        assert_eq!(decide(I::Candidates { viewer: anonymous(), world: Some(0) }), EmptyCandidates);
        assert_eq!(decide(I::Candidates { viewer: named(), world: None }), EmptyCandidates);
        assert_eq!(decide(I::Candidates { viewer: named(), world: Some(0) }), NextRegistration);
        assert!(serde_json::from_value::<Viewer>(json!({})).is_err());
    }

    #[test]
    fn role_scan_adds_embedded_organization_but_registration_uses_outer_key() {
        assert_eq!(decide(I::Founder { reader: 4, founder: 1, organization: 9 }), CheckAppointment);
        assert_eq!(decide(I::Appointment { found: false, organization: 9 }), CheckAdjudicator);
        assert_eq!(decide(I::Adjudicator { found: false, organization: 9 }), NextSuccessor);
        assert_eq!(decide(I::SuccessorsEnd {}), NextMaintainer);
        let role = I::Maintainer { reader: 4, id: 4, organization: 9 };
        assert_eq!(decide(role), AddOrganization { key: 9 });
        let lookup = |field| decide(I::Lookup { field, outer: 5, organization: 9 });
        assert_eq!(lookup(Field::Registration), CheckOrganization { key: 5 });
        assert_eq!(lookup(Field::ActivityReceipts), CheckOrganization { key: 5 });
        assert_eq!(lookup(Field::Asset), CheckOrganization { key: 9 });
        assert_eq!(lookup(Field::Candidate), CheckOrganization { key: 9 });
    }

    #[test]
    fn contributor_exception_does_not_expose_history_or_charter() {
        let private = |field| decide(I::Entry { field, authorized: false });
        assert_eq!(private(Field::MembershipHistory), Remove);
        assert_eq!(private(Field::ActivityReceipts), Remove);
        assert_eq!(private(Field::Asset), CheckContributor);
        assert_eq!(decide(I::Contributor { reader: 4, contributor: 4 }), Keep);
        let Redact { clear, .. } = private(Field::Registration) else {
            panic!("expected registration mask")
        };
        assert_eq!(clear.len(), 8);
        assert!(clear.contains(&"membership_controller_bindings"));
        assert!(!clear.contains(&"manifest_asset_refs"));
    }

    #[test]
    fn candidate_map_key_is_not_the_embedded_candidate_identity() {
        assert_eq!(decide(I::Recipient { found: false }), LookupCaseOrganization);
        assert_eq!(decide(I::Entry { field: Field::Case, authorized: false }), CheckCandidateKey);
        assert_eq!(decide(I::CandidateKey { found: true }), Keep);
        assert_eq!(
            decide(I::CandidateBody { reader: 4, candidate_id: 5 }),
            LookupCandidateOrganization
        );
        let mask = decide(I::Entry { field: Field::Candidate, authorized: false });
        let Redact { clear, zero, .. } = mask else {
            panic!("expected candidate mask")
        };
        assert!(clear.contains(&"budget_snapshot"));
        assert!(!clear.contains(&"scope_refs"));
        assert_eq!(zero, Some("controller_generation"));
        assert_eq!(decide(I::CandidateBody { reader: 4, candidate_id: 4 }), Keep);
    }

    #[test]
    fn recipient_and_remedy_requester_are_independent() {
        assert_eq!(decide(I::Recipient { found: true }), Keep);
        assert_eq!(decide(I::RemedyBody { reader: 4, requester: 5 }), LookupRemedyOrganization);
        assert_eq!(
            decide(I::Entry { field: Field::Remedy, authorized: false }),
            Redact {
                clear: &["fact_ref", "evidence_refs", "supported_scope_refs"],
                null: Some("adjudication_ref"),
                zero: None,
            }
        );
        assert_eq!(decide(I::RemedyBody { reader: 4, requester: 4 }), Keep);
        assert_eq!(
            decide(I::CandidateKey { found: false }),
            Redact {
                clear: &["manifest_asset_refs", "recipients", "handoff_scope_refs"],
                null: Some("trigger_activity_receipt"),
                zero: None,
            }
        );
    }

    #[test]
    fn legacy_custody_is_a_founder_or_any_delegate() {
        assert_eq!(decide(I::LegacyFounder { viewer: named(), founder: 4 }), KeepAllRequests);
        assert_eq!(decide(I::LegacyGrant { viewer: named(), delegate: 3 }), NextGrant);
        assert_eq!(decide(I::LegacyGrant { viewer: named(), delegate: 4 }), KeepAllRequests);
        assert_eq!(decide(I::LegacyRequest { viewer: named(), requester: 3 }), Remove);
        assert_eq!(decide(I::LegacyRequest { viewer: named(), requester: 4 }), Keep);
    }

    #[test]
    fn founder_version_world_and_complete_current_binding_precede_cases() {
        let step = |version, world| {
            decide(I::Registration { reader: 4, founder: 4, version, world, registered_world: 8 })
        };
        assert_eq!(step(0, 8), NextRegistration);
        assert_eq!(step(1, 9), NextRegistration);
        assert_eq!(step(1, 8), ResolveFounder);
        let frozen = owner(1, 2);
        let check = |row| decide(I::FounderBinding { binding: Some(frozen), current: Some(row) });
        assert_eq!(check(Controller { generation: 2, ..frozen }), NextRegistration);
        assert_eq!(check(frozen), NextCase);
        let case = |phase| decide(I::CaseRow { organization: 1, case_org: 1, phase });
        assert_eq!(case(Phase::Resolved), NextCase);
        assert_eq!(case(Phase::Cancelled), NextCase);
        assert_eq!(case(Phase::Disposition), NextRegistration);
        assert_eq!(decide(I::Alliance { found: true }), ReadFounderBinding);
        assert_eq!(decide(I::Member { current: Some(owner(0, 2)) }), NextRegistration);
        assert_eq!(decide(I::Counterparty { current: None }), NextContract);
    }

    #[test]
    fn inclusive_expiry_and_source_conflicts_before_counterparty_resolution() {
        let step = |expires_at, settlement, stake| {
            decide(I::Contract {
                reader: 4,
                creator: 4,
                counterparty: 2,
                atomic_exchange: true,
                accepted: true,
                expires_at,
                now: 60,
                settlement,
                stake,
            })
        };
        assert_eq!(step(59, 1, 0), NextContract);
        assert_eq!(step(60, 0, 0), NextContract);
        assert_eq!(step(60, 1, -1), NextContract);
        assert_eq!(step(60, 1, 0), CheckOwnSource);
        assert_eq!(decide(I::OwnSource { found: true }), NextContract);
        let other = |other| decide(I::OtherRegistration { organization: 8, other });
        assert_eq!(other(8), NextOtherRegistration);
        assert_eq!(other(9), CheckOtherSource);
        assert_eq!(decide(I::OtherSource { found: true }), NextContract);
        assert_eq!(decide(I::OthersEnd {}), ResolveCounterparty);
    }

    #[test]
    fn exclude_both_root_and_player_before_hashing_and_sorting() {
        let step = |other, founder| {
            decide(I::Overlap { counterparty: owner(1, 2), other, founder })
        };
        assert_eq!(step(owner(1, 5), false), NextContract);
        assert_eq!(step(owner(8, 2), true), NextContract);
        assert_eq!(step(owner(8, 5), false), NextOverlap);
        assert_eq!(step(owner(8, 5), true), HashTerms);
        let terms = |expected_terms_hash| {
            decide(I::Terms {
                organization_id: 7,
                contract_id: 3,
                expected_terms_hash,
                expires_at: 60,
            })
        };
        assert_eq!(terms(None), NextContract);
        assert_eq!(
            terms(Some(9)),
            Append { organization_id: 7, contract_id: 3, expected_terms_hash: 9, expires_at: 60 }
        );
        assert_eq!(
            decide(I::CandidatesEnd {}),
            StableSort { keys: ["organization_id", "contract_id"] }
        );
    }
}
