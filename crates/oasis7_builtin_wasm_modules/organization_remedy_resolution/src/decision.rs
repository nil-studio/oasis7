//! ResolveRemedy. Bind every continuation to the same paid snapshot, actor,
//! case, request, outcome and cursor. A failed read is never an absent row.
//! The host independently verifies controller bindings, current identities,
//! recusal and the exact governance proposal. Approved is reachable only on
//! success. These decisions grant no authority to write or publish.
//!
//! Check adjudication evidence against manifest_rules, but resolve the
//! disputed fact against read.rules. Keep original receipt order and aliases.
//! Repeat the entire party walk (including lookups) for owners. Each walk
//! ends with receipt actor, requester, then any handoff candidate.
//! Preserve both quarantine passes, reserving nodes before the second.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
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

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Rejected,
    Withdrawn,
    Supported,
    PartiallySupported,
}

impl Outcome {
    fn supported(self) -> bool {
        matches!(self, Self::Supported | Self::PartiallySupported)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Probe {
    Case,
    Registration,
    Remedy,
    StageReceipt,
    EvidenceAsset,
    ManifestAsset,
    StagedActivity,
    StoredActivity,
    Scope,
    EstateAssetInManifest,
    DispositionAssetInManifest,
    PriorRemedy,
    ReviewerOwner,
    HandoffScope,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    CommitHandoff,
    SubmitSuccessor,
    SettleEstateAsset,
    AdvanceDisposition,
    PublishNotice,
    ResolveRemedy,
    Other,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Lookup {
        probe: Probe,
        found: bool,
    },
    Case {
        revision: u64,
        expected: u64,
        phase: Phase,
    },
    // Charge the adjudicator lookup and both actor comparisons even if resolved.
    Reviewer {
        resolved: bool,
        listed: bool,
    },
    Controller {
        current: bool,
        actor: String,
        requester: String,
        #[serde(deserialize_with = "Option::deserialize")]
        candidate: Option<String>,
        reference: String,
    },
    Evidence {
        reference: String,
        case_id: String,
        registration_receipt: String,
        manifest_root: String,
    },
    RuleReceipt {
        reference: String,
        request: String,
        result: String,
    },
    ReceiptsEnd {},
    ScopesEnd {
        outcome: Outcome,
        count: u64,
    },
    Dispute {
        reference: String,
        key: String,
        request: String,
        result: String,
        seen: bool,
    },
    DisputesEnd { seen: bool },
    Parties {
        case_id: String,
        receipt_case: String,
        command: Command,
    },
    Party {
        actor: String,
        party: String,
    },
    PartiesEnd { owner_pass: bool },
    // The host resolves both identities and supplies equality facts only.
    Owner {
        present: bool,
        same_primary: bool,
        same_player: bool,
    },
    Approved {
        outcome: Outcome,
        reclaim: bool,
        phase: Phase,
    },
    Founder {
        requester: String,
        founder: String,
        phase: Phase,
    },
    WholeCase {
        case_id: String,
        item: String,
    },
    WholeCaseEnd {},
    HandoffEnd {},
    Funded { outcome: Outcome },
    Quarantine {
        reference: String,
        prior: String,
    },
    PriorEnd { insert_pass: bool },
    QuarantineEnd { insert_pass: bool },
    Finish { revision: u64 },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Denied { reason: &'static str },
    ReadCase,
    ReadRegistration,
    ReadRemedy,
    ReadReviewer,
    VerifyController,
    ReadEvidence,
    LookupStageReceipt,
    LookupEvidenceAsset,
    LookupManifestAsset,
    LookupStagedActivity,
    LookupStoredActivity,
    ReadRuleReceipt,
    ReadScope,
    ScanDisputes,
    NextDispute,
    RememberDispute,
    ReadParties,
    VisitCandidate,
    CheckEstateAsset,
    VisitAllocationsThenContributor,
    VisitRecipientsCandidatesAssets,
    VisitContributor,
    SkipAsset,
    VisitNoticeRecipients,
    LookupPriorRemedy,
    VisitPriorRequester,
    NextParty,
    ReadReviewerOwner,
    VerifyApproval,
    ReadFounder,
    Reclaim { phase: &'static str },
    NextWholeCase,
    ReadHandoffScope,
    ClearHandoff,
    RetainUncovered,
    FundResolution,
    CountQuarantine,
    NextPrior,
    NextReference,
    CountNew,
    ReserveQuarantine,
    InsertNew,
    Ready,
    Resolve { revision: u64 },
}

fn deny(reason: &'static str) -> Decision {
    Decision::Denied { reason }
}

const INVALID: &str = "organization_remedy_adjudication_invalid";
const BLOCKED: &str = "organization_remedy_review_blocked";
const STALE: &str = "organization_continuity_case_stale_or_terminal";

fn lookup(probe: Probe, found: bool) -> Decision {
    use self::Decision::*;
    use self::Probe as P;
    match (probe, found) {
        (P::Case, false) => deny("organization_continuity_case_missing"),
        (P::Case, true) => ReadCase,
        (P::Registration, false) => deny("organization_registration_missing"),
        (P::Registration, true) => ReadRemedy,
        (P::Remedy, false) => deny("organization_remedy_missing"),
        (P::Remedy, true) => ReadReviewer,
        (P::StageReceipt, false) => LookupEvidenceAsset,
        (P::EvidenceAsset, true) => LookupManifestAsset,
        (P::EvidenceAsset | P::ManifestAsset, false) => LookupStagedActivity,
        (P::StagedActivity, false) => LookupStoredActivity,
        (P::StoredActivity, false) => ReadRuleReceipt,
        (P::StageReceipt | P::ManifestAsset | P::StagedActivity | P::StoredActivity, true) => {
            ReadScope
        }
        (P::Scope, false) => deny(INVALID),
        (P::Scope, true) => ReadScope,
        (P::EstateAssetInManifest | P::PriorRemedy | P::ReviewerOwner, false) => deny(BLOCKED),
        (P::EstateAssetInManifest, true) => VisitAllocationsThenContributor,
        (P::DispositionAssetInManifest, true) => VisitContributor,
        (P::DispositionAssetInManifest, false) => SkipAsset,
        (P::PriorRemedy, true) => VisitPriorRequester,
        (P::ReviewerOwner, true) => ReadParties,
        (P::HandoffScope, true) => ReadHandoffScope,
        (P::HandoffScope, false) => RetainUncovered,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Lookup { probe, found } => lookup(probe, found),
        I::Case { revision, expected, phase } => {
            if revision != expected || phase == Phase::Resolved {
                deny(STALE)
            } else {
                ReadRegistration
            }
        }
        I::Reviewer { resolved: false, listed: true } => VerifyController,
        I::Reviewer { .. } => deny(INVALID),
        I::Controller { current, actor, requester, candidate, reference } => {
            if !current
                || actor == requester
                || candidate.as_ref() == Some(&actor)
                || reference.is_empty()
            {
                deny(INVALID)
            } else {
                ReadEvidence
            }
        }
        I::Evidence { reference, case_id, registration_receipt, manifest_root } => {
            if reference == case_id
                || reference == registration_receipt
                || reference == manifest_root
            {
                ReadScope
            } else {
                LookupStageReceipt
            }
        }
        I::RuleReceipt { reference, request, result } => {
            if reference == request || reference == result {
                ReadScope
            } else {
                ReadRuleReceipt
            }
        }
        I::ReceiptsEnd {} => deny(INVALID),
        I::ScopesEnd { outcome, count: 0 } if outcome.supported() => deny(INVALID),
        I::ScopesEnd { .. } => ScanDisputes,
        // One row can match all three names. Only a second row is ambiguous.
        I::Dispute { reference, key, request, result, seen } => {
            if reference != key && reference != request && reference != result {
                NextDispute
            } else if seen {
                deny(BLOCKED)
            } else {
                RememberDispute
            }
        }
        I::DisputesEnd { seen: false } => deny(BLOCKED),
        I::DisputesEnd { seen: true } => ReadParties,
        I::Parties { case_id, receipt_case, command } => {
            if case_id != receipt_case {
                return deny(BLOCKED);
            }
            match command {
                Command::CommitHandoff | Command::SubmitSuccessor => VisitCandidate,
                Command::SettleEstateAsset => CheckEstateAsset,
                Command::AdvanceDisposition => VisitRecipientsCandidatesAssets,
                Command::PublishNotice => VisitNoticeRecipients,
                Command::ResolveRemedy => LookupPriorRemedy,
                Command::Other => deny(BLOCKED),
            }
        }
        I::Party { actor, party } if actor == party => deny(BLOCKED),
        I::Party { .. } => NextParty,
        I::PartiesEnd { owner_pass: false } => ReadReviewerOwner,
        I::Owner { present: true, same_primary: false, same_player: false } => NextParty,
        I::Owner { .. } => deny(BLOCKED),
        I::PartiesEnd { owner_pass: true } => VerifyApproval,
        I::Approved { phase: Phase::Resolved, .. } => deny(STALE),
        I::Approved { outcome, reclaim, phase } => {
            if outcome.supported() && reclaim && phase != Phase::Cancelled {
                ReadFounder
            } else {
                FundResolution
            }
        }
        I::Founder { phase: Phase::Cancelled, .. } => FundResolution,
        I::Founder { phase: Phase::Resolved, .. } => deny(STALE),
        I::Founder { requester, founder, phase } => {
            if requester != founder {
                deny("organization_reclaim_requires_current_founder")
            } else if phase == Phase::Notice {
                Reclaim { phase: "cancelled" }
            } else {
                Reclaim { phase: "protected" }
            }
        }
        // After Reclaim scan supported scope first. Only then probe the
        // effective handoff scopes remaining after earlier staged reclaims.
        I::WholeCase { case_id, item } if item.strip_prefix("case:") == Some(case_id.as_str()) => {
            ClearHandoff
        }
        I::WholeCase { .. } => NextWholeCase,
        I::WholeCaseEnd {} => ReadHandoffScope,
        I::HandoffEnd {} => ClearHandoff,
        // Clear unappoints the current candidate. Otherwise retain only
        // the uncovered scopes. Fund the reclaim before the resolution.
        I::Funded { outcome } if outcome.supported() => CountQuarantine,
        I::Funded { .. } => Ready,
        I::Quarantine { reference, prior } if reference == prior => NextReference,
        I::Quarantine { .. } => NextPrior,
        I::PriorEnd { insert_pass: false } => CountNew,
        I::PriorEnd { insert_pass: true } => InsertNew,
        I::QuarantineEnd { insert_pass: false } => ReserveQuarantine,
        I::QuarantineEnd { insert_pass: true } => Ready,
        I::Finish { revision } => Resolve {
            revision: revision.saturating_add(1),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input as I, Outcome::*, Phase::*, Probe::*, decide};

    #[test]
    fn cancelled_cases_keep_review_and_quarantine_but_not_reclaim() {
        let case = |phase| decide(I::Case { revision: 4, expected: 4, phase });
        assert_eq!(case(Cancelled), ReadRegistration);
        assert!(matches!(case(Resolved), Denied { .. }));
        let approved = |phase, outcome| decide(I::Approved { outcome, reclaim: true, phase });
        assert_eq!(approved(Cancelled, Supported), FundResolution);
        assert_eq!(approved(Notice, PartiallySupported), ReadFounder);
        assert_eq!(approved(Notice, Withdrawn), FundResolution);
        assert_eq!(decide(I::Funded { outcome: Supported }), CountQuarantine);
        assert_eq!(decide(I::Funded { outcome: Rejected }), Ready);
    }

    #[test]
    fn eligibility_precedes_evidence_and_scope_checks() {
        let reviewer = |resolved| decide(I::Reviewer { resolved, listed: true });
        assert!(matches!(reviewer(true), Denied { .. }));
        assert_eq!(reviewer(false), VerifyController);
        let control = |current, actor: &str| {
            decide(I::Controller {
                current,
                actor: actor.into(),
                requester: "r".into(),
                candidate: Some("c".into()),
                reference: "e".into(),
            })
        };
        for (current, actor) in [(false, "a"), (true, "r"), (true, "c")] {
            assert!(matches!(control(current, actor), Denied { .. }));
        }
        assert_eq!(control(true, "a"), ReadEvidence);
        let probe = |probe, found| decide(I::Lookup { probe, found });
        assert_eq!(probe(StageReceipt, false), LookupEvidenceAsset);
        assert_eq!(probe(EvidenceAsset, true), LookupManifestAsset);
        assert_eq!(probe(ManifestAsset, false), LookupStagedActivity);
        assert_eq!(probe(StagedActivity, true), ReadScope);
        assert!(matches!(probe(Scope, false), Denied { .. }));
        let empty = |outcome| decide(I::ScopesEnd { outcome, count: 0 });
        assert!(matches!(empty(PartiallySupported), Denied { .. }));
        assert_eq!(empty(Rejected), ScanDisputes);
    }

    #[test]
    fn one_receipt_can_match_many_aliases_but_two_receipts_block() {
        let receipt = |seen| {
            decide(I::Dispute {
                reference: "x".into(),
                key: "x".into(),
                request: "x".into(),
                result: "x".into(),
                seen,
            })
        };
        let blocked = Denied { reason: "organization_remedy_review_blocked" };
        assert_eq!(receipt(false), RememberDispute);
        assert_eq!(receipt(true), blocked);
        assert_eq!(decide(I::DisputesEnd { seen: false }), blocked);
        assert_eq!(decide(I::DisputesEnd { seen: true }), ReadParties);
    }

    #[test]
    fn estate_and_disposition_handle_outside_assets_differently() {
        let miss = |probe| decide(I::Lookup { probe, found: false });
        assert!(matches!(miss(EstateAssetInManifest), Denied { .. }));
        assert_eq!(miss(DispositionAssetInManifest), SkipAsset);
        assert!(matches!(miss(PriorRemedy), Denied { .. }));
        let prior = I::Parties {
            case_id: "c".into(),
            receipt_case: "c".into(),
            command: super::Command::ResolveRemedy,
        };
        assert_eq!(decide(prior), LookupPriorRemedy);
    }

    #[test]
    fn both_recusal_passes_precede_independent_approval() {
        let party = I::Party { actor: "a".into(), party: "a".into() };
        assert!(matches!(decide(party), Denied { .. }));
        let done = |owner_pass| decide(I::PartiesEnd { owner_pass });
        assert_eq!(done(false), ReadReviewerOwner);
        let owner = |present, same_primary, same_player| {
            decide(I::Owner { present, same_primary, same_player })
        };
        assert!(matches!(owner(false, false, false), Denied { .. }));
        assert!(matches!(owner(true, true, false), Denied { .. }));
        assert!(matches!(owner(true, false, true), Denied { .. }));
        assert_eq!(owner(true, false, false), NextParty);
        assert_eq!(done(true), VerifyApproval);
    }

    #[test]
    fn full_and_partial_reclaim_diverge_after_the_founder_check() {
        let step = |phase, requester: &str| {
            decide(I::Founder { requester: requester.into(), founder: "f".into(), phase })
        };
        assert!(matches!(step(Notice, "x"), Denied { .. }));
        assert_eq!(step(Notice, "f"), Reclaim { phase: "cancelled" });
        assert_eq!(step(Protection, "f"), Reclaim { phase: "protected" });
        let item = |s: &str| decide(I::WholeCase { case_id: "c".into(), item: s.into() });
        assert_eq!(item("case:c"), ClearHandoff);
        assert_eq!(item("case:c "), NextWholeCase);
        assert_eq!(decide(I::WholeCaseEnd {}), ReadHandoffScope);
        let covered = |found| decide(I::Lookup { probe: HandoffScope, found });
        assert_eq!(covered(false), RetainUncovered);
        assert_eq!(covered(true), ReadHandoffScope);
        assert_eq!(decide(I::HandoffEnd {}), ClearHandoff);
    }

    #[test]
    fn quarantine_counts_then_reserves_before_inserting_only_new_scopes() {
        let prior = |s: &str| decide(I::Quarantine { reference: "x".into(), prior: s.into() });
        assert_eq!(prior("x"), NextReference);
        assert_eq!(prior("y"), NextPrior);
        let missing = |insert_pass| decide(I::PriorEnd { insert_pass });
        let done = |insert_pass| decide(I::QuarantineEnd { insert_pass });
        assert_eq!(missing(false), CountNew);
        assert_eq!(done(false), ReserveQuarantine);
        assert_eq!(missing(true), InsertNew);
        assert_eq!(done(true), Ready);
        let revision = u64::MAX;
        assert_eq!(decide(I::Finish { revision }), Resolve { revision });
    }
}
