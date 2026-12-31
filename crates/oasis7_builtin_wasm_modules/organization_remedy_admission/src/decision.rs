//! SubmitRemedy only. The host binds the request, snapshot, paid row and
//! cursor across calls. A miss or exhausted scan requires a successful read.
//! Propagate read errors, never feed them back as absence. Keep evidence in
//! caller order, including duplicates, followed by the single fact reference.
//!
//! Use the lookup case key for scope and the embedded case ID for evidence.
//! Compare each paid stage receipt (including resumed activity). A found
//! evidence asset uses its own asset_ref for the manifest membership probe.
//! Reclaim reads the base alliance. Appeal reads the latest members and then
//! assets in native overlay order. Visit each latest remedy once, including
//! staged resolutions. No authority to resolve a request or publish an event.
use serde::{Deserialize, Serialize};

const BAD_CONTENT: &str = "organization_remedy_evidence_or_scope_invalid";
const CASE_DRIFT: &str = "organization_case_manifest_drift";
const UNAFFECTED: &str = "organization_remedy_requester_not_affected";
const FULL: &str = "organization_remedy_capacity_exhausted";
const APPEAL_TICKS: u64 = 14 * 1_440;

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
#[serde(rename_all = "snake_case")]
pub enum Remedy {
    Reclaim,
    Appeal,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lookup {
    Case,
    Registration,
    ScopeAsset,
    EvidenceAsset,
    ManifestAsset,
    StagedActivity,
    StoredActivity,
    Duplicate,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum End {
    Scopes,
    StageReceipts,
    RuleReceipts,
    Members,
    Assets,
    Remedies,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Counts {
    pending: u16,
    personal: u16,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Lookup {
        table: Lookup,
        found: bool,
    },
    End { scan: End },
    Case {
        phase: Phase,
        revision: u64,
        expected: u64,
    },
    Manifest {
        current_root: String,
        registered_root: String,
    },
    CaseManifest {
        registered_root: String,
        case_root: String,
        registered_count: u64,
        case_count: u64,
    },
    Pair {
        registered: String,
        stored: String,
        last: bool,
    },
    Request {
        id_bytes: u64,
        scope_count: u64,
    },
    Scope {
        case_key: String,
        item: String,
    },
    Evidence {
        fact_bytes: u64,
        count: u64,
    },
    Reference {
        value: String,
        case_id: String,
        registration_receipt: String,
        manifest_root: String,
    },
    StageReceipt {
        value: String,
        receipt: String,
    },
    RuleReceipt {
        value: String,
        request_id: String,
        result_id: String,
    },
    // Number of accepted references including the fact if already checked.
    Accepted {
        count: u64,
        checked: u64,
    },
    Actor {
        present: bool,
        remedy: Remedy,
    },
    Founder {
        actor: String,
        #[serde(deserialize_with = "Option::deserialize")]
        formed_by: Option<String>,
    },
    Member {
        actor: String,
        member: String,
    },
    Asset {
        organization: String,
        asset_organization: String,
        actor: String,
        contributor: String,
    },
    Outcome {
        counts: Counts,
        resolved: bool,
    },
    Requester {
        counts: Counts,
        actor: String,
        requester: String,
    },
    Clock {
        clock: u64,
        revision: u64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Denied { reason: &'static str },
    InvalidCursor,
    ReadCase,
    ReadRegistration,
    ReadManifest,
    ReadCaseManifest,
    ReadPair,
    ReadRequest,
    ReadScope,
    LookupScopeAsset,
    ReadEvidenceHeader,
    ReadEvidence { index: u64 },
    ReadFact,
    ReadStageReceipt,
    LookupEvidenceAsset,
    LookupManifestAsset,
    LookupStagedActivity,
    LookupStoredActivity,
    ReadRuleReceipt,
    AcceptReference,
    ReadActor,
    ReadBaseFounder,
    ReadLatestMember,
    ReadAsset,
    LookupDuplicate,
    ReadOutcome { counts: Counts },
    ReadRequester,
    ReadClock,
    Admit {
        admitted_at_clock: u64,
        deadline_clock: u64,
        revision: u64,
    },
}

fn deny(reason: &'static str) -> Decision {
    Decision::Denied { reason }
}

fn lookup(table: Lookup, found: bool) -> Decision {
    use self::Decision::*;
    use self::Lookup as L;
    match (table, found) {
        (L::Case, false) => deny("organization_continuity_case_missing"),
        (L::Case, true) => ReadCase,
        (L::Registration, false) => deny("organization_registration_missing"),
        (L::Registration, true) => ReadManifest,
        (L::ScopeAsset, false) => deny(BAD_CONTENT),
        (L::ScopeAsset, true) => ReadScope,
        (L::EvidenceAsset, true) => LookupManifestAsset,
        (L::EvidenceAsset, false) | (L::ManifestAsset, false) => LookupStagedActivity,
        (L::StagedActivity, false) => LookupStoredActivity,
        (L::StoredActivity, false) => ReadRuleReceipt,
        (L::ManifestAsset | L::StagedActivity | L::StoredActivity, true) => AcceptReference,
        (L::Duplicate, true) => deny("organization_remedy_request_duplicate"),
        (L::Duplicate, false) => ReadOutcome {
            counts: Counts::default(),
        },
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Lookup { table, found } => lookup(table, found),
        I::End { scan } => match scan {
            End::Scopes => ReadEvidenceHeader,
            End::StageReceipts => LookupEvidenceAsset,
            End::RuleReceipts => deny(BAD_CONTENT),
            End::Members => ReadAsset,
            End::Assets => deny(UNAFFECTED),
            End::Remedies => ReadClock,
        },
        I::Case {
            phase,
            revision,
            expected,
        } => {
            if revision != expected || matches!(phase, Phase::Resolved | Phase::Cancelled) {
                deny("organization_continuity_case_stale_or_terminal")
            } else {
                ReadRegistration
            }
        }
        I::Manifest {
            current_root,
            registered_root,
        } => {
            if current_root != registered_root {
                deny("organization_manifest_drift")
            } else {
                ReadCaseManifest
            }
        }
        I::CaseManifest {
            registered_root,
            case_root,
            registered_count,
            case_count,
        } => {
            if registered_root != case_root || registered_count != case_count {
                deny(CASE_DRIFT)
            } else if case_count == 0 {
                ReadRequest
            } else {
                ReadPair
            }
        }
        I::Pair {
            registered,
            stored,
            last,
        } => {
            if registered != stored {
                deny(CASE_DRIFT)
            } else if last {
                ReadRequest
            } else {
                ReadPair
            }
        }
        I::Request {
            id_bytes: 1..=128,
            scope_count: 1..,
        } => ReadScope,
        I::Request { .. } => deny(BAD_CONTENT),
        I::Scope { case_key, item } => {
            if item.strip_prefix("case:") == Some(case_key.as_str()) {
                ReadScope
            } else {
                LookupScopeAsset
            }
        }
        I::Evidence {
            fact_bytes: 1..,
            count: 1..=32,
        } => ReadEvidence { index: 0 },
        I::Evidence { .. } => deny(BAD_CONTENT),
        I::Reference {
            value,
            case_id,
            registration_receipt,
            manifest_root,
        } => {
            if value == case_id || value == registration_receipt || value == manifest_root {
                AcceptReference
            } else {
                ReadStageReceipt
            }
        }
        I::StageReceipt { value, receipt } if value == receipt => AcceptReference,
        I::StageReceipt { .. } => ReadStageReceipt,
        I::RuleReceipt {
            value,
            request_id,
            result_id,
        } if value == request_id || value == result_id => AcceptReference,
        I::RuleReceipt { .. } => ReadRuleReceipt,
        I::Accepted { count, checked } => {
            if !(1..=32).contains(&count) || checked == 0 || checked > count + 1 {
                InvalidCursor
            } else if checked < count {
                ReadEvidence { index: checked }
            } else if checked == count {
                ReadFact
            } else {
                ReadActor
            }
        }
        I::Actor { present: false, .. } => deny(UNAFFECTED),
        I::Actor {
            remedy: Remedy::Reclaim,
            ..
        } => ReadBaseFounder,
        I::Actor {
            remedy: Remedy::Appeal,
            ..
        } => ReadLatestMember,
        I::Founder { actor, formed_by } => {
            if formed_by.as_ref() == Some(&actor) {
                LookupDuplicate
            } else {
                deny(UNAFFECTED)
            }
        }
        I::Member { actor, member } if actor == member => LookupDuplicate,
        I::Member { .. } => ReadLatestMember,
        I::Asset {
            organization,
            asset_organization,
            actor,
            contributor,
        } if organization == asset_organization && actor == contributor => LookupDuplicate,
        I::Asset { .. } => ReadAsset,
        I::Outcome { counts, resolved } => {
            if !counts.valid() {
                InvalidCursor
            } else if resolved {
                ReadOutcome { counts }
            } else {
                ReadRequester
            }
        }
        // Even the 256th pending row pays the requester comparison first.
        I::Requester {
            counts,
            actor,
            requester,
        } => {
            if !counts.valid() {
                return InvalidCursor;
            }
            let counts = Counts {
                pending: counts.pending + 1,
                personal: counts.personal + u16::from(actor == requester),
            };
            if counts.pending >= 256 || counts.personal >= 8 {
                deny(FULL)
            } else {
                ReadOutcome { counts }
            }
        }
        I::Clock { clock, revision } => Admit {
            admitted_at_clock: clock,
            deadline_clock: clock.saturating_add(APPEAL_TICKS),
            revision: revision.saturating_add(1),
        },
    }
}

impl Counts {
    fn valid(self) -> bool {
        self.pending < 256 && self.personal < 8 && self.personal <= self.pending
    }
}

#[cfg(test)]
mod tests {
    use super::{Counts, Decision::*, End, Input as I, Lookup as L, Phase, Remedy, decide};

    #[test]
    fn terminal_and_stale_submission_stop_before_registration() {
        let case = |phase, expected| {
            decide(I::Case {
                phase,
                revision: 7,
                expected,
            })
        };
        let stale = Denied {
            reason: "organization_continuity_case_stale_or_terminal",
        };
        assert_eq!(case(Phase::Notice, 6), stale);
        assert_eq!(case(Phase::Cancelled, 7), stale);
        assert_eq!(case(Phase::Resolved, 7), stale);
        assert_eq!(case(Phase::Disposition, 7), ReadRegistration);
    }

    #[test]
    fn current_and_frozen_manifest_failures_are_distinct() {
        let roots = I::Manifest {
            current_root: "new".into(),
            registered_root: "old".into(),
        };
        assert_eq!(
            decide(roots),
            Denied {
                reason: "organization_manifest_drift"
            }
        );
        let pair = I::Pair {
            registered: "asset".into(),
            stored: "Asset".into(),
            last: true,
        };
        assert_eq!(
            decide(pair),
            Denied {
                reason: "organization_case_manifest_drift"
            }
        );
    }

    #[test]
    fn case_scope_must_match_exactly_before_skipping_asset_lookup() {
        let request = |id_bytes| {
            decide(I::Request {
                id_bytes,
                scope_count: 1,
            })
        };
        assert_eq!(request(128), ReadScope);
        assert!(matches!(request(129), Denied { .. }));
        let scope = |item: &str| {
            decide(I::Scope {
                case_key: "C".into(),
                item: item.into(),
            })
        };
        assert_eq!(scope("case:C"), ReadScope);
        assert_eq!(scope("case:C "), LookupScopeAsset);
        assert_eq!(
            decide(I::Lookup {
                table: L::ScopeAsset,
                found: false,
            }),
            Denied {
                reason: "organization_remedy_evidence_or_scope_invalid"
            }
        );
    }

    #[test]
    fn each_reference_stops_at_the_first_paid_hit() {
        let hit = |table, found| decide(I::Lookup { table, found });
        assert_eq!(hit(L::EvidenceAsset, true), LookupManifestAsset);
        assert_eq!(hit(L::ManifestAsset, true), AcceptReference);
        assert_eq!(hit(L::ManifestAsset, false), LookupStagedActivity);
        assert_eq!(hit(L::EvidenceAsset, false), LookupStagedActivity);
        assert_eq!(hit(L::StagedActivity, true), AcceptReference);
        assert_eq!(hit(L::StagedActivity, false), LookupStoredActivity);
        assert_eq!(hit(L::StoredActivity, false), ReadRuleReceipt);
        let alias = I::RuleReceipt {
            value: "x".into(),
            request_id: "other".into(),
            result_id: "x".into(),
        };
        assert_eq!(decide(alias), AcceptReference);
        let exhausted = I::End {
            scan: End::RuleReceipts,
        };
        assert!(matches!(decide(exhausted), Denied { .. }));
    }

    #[test]
    fn fact_follows_all_evidence_before_actor_access() {
        let header = |count| {
            decide(I::Evidence {
                fact_bytes: 1,
                count,
            })
        };
        assert!(matches!(header(0), Denied { .. }));
        assert!(matches!(header(33), Denied { .. }));
        assert_eq!(header(32), ReadEvidence { index: 0 });
        let cursor = |checked| decide(I::Accepted { count: 32, checked });
        assert_eq!(cursor(31), ReadEvidence { index: 31 });
        assert_eq!(cursor(32), ReadFact);
        assert_eq!(cursor(33), ReadActor);
        assert_eq!(cursor(34), InvalidCursor);
    }

    #[test]
    fn reclaim_uses_base_founder_and_appeal_can_use_an_asset() {
        let actor = |remedy| {
            decide(I::Actor {
                present: true,
                remedy,
            })
        };
        assert_eq!(actor(Remedy::Reclaim), ReadBaseFounder);
        let missing = I::Founder {
            actor: "a".into(),
            formed_by: None,
        };
        assert_eq!(
            decide(missing),
            Denied {
                reason: "organization_remedy_requester_not_affected"
            }
        );
        assert_eq!(actor(Remedy::Appeal), ReadLatestMember);
        assert_eq!(decide(I::End { scan: End::Members }), ReadAsset);
        let asset = |owner: &str| {
            decide(I::Asset {
                organization: "org".into(),
                asset_organization: owner.into(),
                actor: "a".into(),
                contributor: "a".into(),
            })
        };
        assert_eq!(asset("other"), ReadAsset);
        assert_eq!(asset("org"), LookupDuplicate);
        let duplicate = I::Lookup {
            table: L::Duplicate,
            found: true,
        };
        assert_eq!(
            decide(duplicate),
            Denied {
                reason: "organization_remedy_request_duplicate"
            }
        );
    }

    #[test]
    fn only_pending_rows_charge_the_requester_and_consume_capacity() {
        let counts = Counts {
            pending: 255,
            personal: 7,
        };
        let row = |resolved| decide(I::Outcome { counts, resolved });
        assert_eq!(row(true), ReadOutcome { counts });
        assert_eq!(row(false), ReadRequester);
        let step = |pending, requester: &str| {
            decide(I::Requester {
                counts: Counts {
                    pending,
                    personal: 7,
                },
                actor: "a".into(),
                requester: requester.into(),
            })
        };
        let full = Denied {
            reason: "organization_remedy_capacity_exhausted",
        };
        assert_eq!(step(255, "b"), full);
        assert_eq!(step(7, "a"), full);
        assert_eq!(step(254, "b"), ReadOutcome { counts });
        assert_eq!(step(6, "a"), InvalidCursor);
    }

    #[test]
    fn the_continuity_clock_and_revision_saturate_independently() {
        assert_eq!(decide(I::End { scan: End::Remedies }), ReadClock);
        for (clock, deadline, revision, next) in [
            (100, 20_260, 7, 8),
            (u64::MAX, u64::MAX, 0, 1),
            (0, 20_160, u64::MAX, u64::MAX),
        ] {
            assert_eq!(
                decide(I::Clock { clock, revision }),
                Admit {
                    admitted_at_clock: clock,
                    deadline_clock: deadline,
                    revision: next,
                }
            );
        }
    }
}
