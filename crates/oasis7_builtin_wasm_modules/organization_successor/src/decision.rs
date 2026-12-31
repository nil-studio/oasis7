//! Paid successor admission, revalidation, ranking and handoff steps.
//! The host binds each read and continuation to the same checked case,
//! registration, manifest, actor and latest row. Identity, approval, staged
//! lookups, snapshot funding and writes stay outside the guest.
use serde::{Deserialize, Serialize};

const PERIOD: u64 = 1_440;
const TENURE: u64 = 7 * PERIOD;
const GRANT: u64 = 7 * PERIOD;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    CandidateCollection,
    Protected,
    Other,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lane {
    Designated,
    Member,
    Neutral,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gate {
    Actor,
    Unblocked,
    MemberBinding,
    Tenure,
    Deliveries,
    DuplicateFree,
    Owner,
    CurrentBinding,
    CurrentDeliveries,
    CurrentActor,
    CurrentUnblocked,
    Listed,
    Controller,
    CurrentMember,
    CaseQuarantine,
    CaseRemedy,
    OrganizationQuarantine,
    OrganizationRemedy,
    Conflict,
    ScanRemedy,
    ScanOrganizationRemedy,
    ScanOrganizationQuarantine,
    Appointer,
    AppointerController,
}

// Field order is the member selection key. Use the embedded ID, not the
// iteration key, and count tenure in world ticks for this ordering only.
#[derive(Deserialize, PartialOrd, Ord, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Position {
    joined: u64,
    submission_order: u32,
    id: String,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    // After clock, controller lookup, designated then neutral scans,
    // alliance membership and the combined actor / receipt debit.
    Submit {
        phase: Phase,
        actor: String,
        candidate: String,
    },
    Check {
        gate: Gate,
        matched: bool,
    },
    SubmitController {
        controller: bool,
    },
    Eligibility {
        controller: bool,
        listed: bool,
        member: bool,
        scope_count: u64,
    },
    Scope {
        submit: bool,
        contained: bool,
        last: bool,
    },
    Evidence {
        candidate: String,
        budget_ref: String,
        receipts: u64,
        disclosures: u64,
        acceptance: String,
        require_tenure: bool,
    },
    Budget {
        #[serde(deserialize_with = "Option::deserialize")]
        positive_count: Option<u64>,
    },
    SubmitResult {
        candidate_count: u64,
        revision: u64,
    },
    // Membership history uses the notice world tick, not the case clock.
    Interval {
        notice: u64,
        joined: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        left: Option<u64>,
        #[serde(deserialize_with = "Option::deserialize")]
        latest: Option<u64>,
    },
    Tenure {
        #[serde(deserialize_with = "Option::deserialize")]
        notice_clock: Option<u64>,
        joined_clock: u64,
    },
    DeliveryCut {
        scanning: bool,
        clock: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        notice_clock: Option<u64>,
    },
    Delivery {
        complete: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        delivered: Option<u64>,
        owner: String,
        candidate: String,
        delivered_phase: bool,
        world_matches: bool,
    },
    DeliveryTime {
        covered: bool,
        delivered_clock: u64,
        cutoff: u64,
    },
    Active {
        has_scope: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        expires: Option<u64>,
        clock: u64,
    },
    Handoff {
        exists: bool,
        phase: Phase,
        scope_count: u64,
    },
    BudgetReference {
        scanning: bool,
        candidate: String,
        reference: String,
    },
    Snapshot {
        scanning: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        matches: Option<bool>,
    },
    Qualified {
        scanning: bool,
        valid: bool,
    },
    ListedMember {
        listed: bool,
    },
    ScanLookup {
        exists: bool,
    },
    ScanConflict {
        lane: Lane,
        conflicted: bool,
    },
    EndDesignated {
        notice_present: bool,
    },
    Rank {
        current: Position,
        #[serde(deserialize_with = "Option::deserialize")]
        best: Option<Position>,
    },
    EndMembers {
        has_best: bool,
    },
    Winner {
        #[serde(deserialize_with = "Option::deserialize")]
        selected: Option<String>,
        requested: String,
    },
    Appoint {
        actor: String,
        candidate: String,
    },
    Approved {
        clock: u64,
        revision: u64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Ineligible,
    ReadActor,
    ReadBlocked,
    CheckController,
    ReadMemberBinding,
    CheckEligibility,
    BeginScope { require_tenure: bool },
    ReadScope,
    ReadEvidence,
    ReadTenure,
    TenureUnverified,
    ReadDeliveries,
    QualificationUnverified,
    ReadBudget,
    BudgetMissing,
    BudgetEmpty,
    ReadDuplicate,
    AlreadySubmitted,
    ReadOwner,
    ControllerUnavailable,
    CountCandidates,
    Submit { order: u32, revision: u64 },
    Joined { latest: Option<u64> },
    Fact { valid: bool },
    Cutoff { clock: u64 },
    LookupReceipt,
    NextOrder,
    RemoveReceipt,
    ActiveHandoff,
    LookupCandidate,
    MissingCandidate,
    Denied,
    ReadCaseQuarantine,
    ReadCaseRemedy,
    ReadOrganizationQuarantine,
    ReadOrganizationRemedy,
    ReadConflict,
    ReadBudgetReference,
    ReadSnapshot,
    ReadBinding,
    ReadLists,
    ReadController,
    ReadMemberQualification,
    Qualification { valid: bool },
    SearchDesignated,
    SearchMembers,
    SearchNeutral,
    EvaluateCandidate,
    NextCandidate,
    ReadMemberSince,
    Keep,
    Replace,
    Select,
    ReadAppointment,
    ReadAppointerController,
    CompareAppointer,
    VerifyApproval,
    Commit { expires: u64, revision: u64 },
}

// A matched probe means the named fact is true, including vetoes. The
// requested scope and the full candidate scope have different veto orders.
fn check(gate: Gate, matched: bool) -> Decision {
    use self::Decision::*;
    use self::Gate as G;
    let invalid = Qualification { valid: false };
    let choose = |yes, no| if matched { yes } else { no };
    match gate {
        G::Actor => choose(ReadBlocked, Ineligible),
        G::Unblocked => choose(CheckController, Ineligible),
        G::MemberBinding => choose(CheckEligibility, Ineligible),
        G::Tenure => choose(ReadDeliveries, TenureUnverified),
        G::Deliveries => choose(ReadBudget, QualificationUnverified),
        G::DuplicateFree => choose(ReadOwner, AlreadySubmitted),
        G::Owner => choose(CountCandidates, ControllerUnavailable),
        G::CurrentBinding => choose(ReadDeliveries, invalid),
        G::CurrentDeliveries => choose(ReadActor, invalid),
        G::CurrentActor => choose(ReadBlocked, invalid),
        G::CurrentUnblocked => choose(ReadLists, invalid),
        G::Listed => choose(ReadController, ReadMemberQualification),
        G::Controller if matched => Qualification { valid: true },
        G::Controller => ReadMemberQualification,
        G::CurrentMember => Qualification { valid: matched },
        G::CaseQuarantine => choose(Denied, ReadCaseRemedy),
        G::CaseRemedy => choose(Denied, ReadOrganizationQuarantine),
        G::OrganizationQuarantine => choose(Denied, ReadOrganizationRemedy),
        G::OrganizationRemedy => choose(Denied, ReadConflict),
        G::Conflict => choose(Denied, ReadBudgetReference),
        G::ScanRemedy => choose(NextCandidate, ReadOrganizationRemedy),
        G::ScanOrganizationRemedy => choose(NextCandidate, ReadOrganizationQuarantine),
        G::ScanOrganizationQuarantine => choose(NextCandidate, ReadConflict),
        G::Appointer => choose(ReadAppointerController, Denied),
        G::AppointerController => choose(CompareAppointer, Denied),
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Submit { phase: Phase::CandidateCollection, actor, candidate } if actor == candidate => {
            ReadActor
        }
        I::Submit { .. } => Ineligible,
        I::Check { gate, matched } => check(gate, matched),
        I::SubmitController { controller: false } => ReadMemberBinding,
        I::SubmitController { controller: true } => CheckEligibility,
        I::Eligibility { controller, listed, member, scope_count } => {
            let charter = listed && controller;
            if (!member && !charter) || scope_count == 0 {
                Ineligible
            } else {
                BeginScope { require_tenure: member && !charter }
            }
        }
        I::Scope { contained: false, submit: true, .. } => Ineligible,
        I::Scope { contained: false, .. } => Denied,
        I::Scope { last: false, .. } => ReadScope,
        I::Scope { submit: true, .. } => ReadEvidence,
        I::Scope { .. } => ReadCaseQuarantine,
        I::Evidence {
            candidate,
            budget_ref,
            receipts,
            disclosures,
            acceptance,
            require_tenure,
        } => {
            if budget_ref.strip_prefix("agent:") != Some(candidate.as_str())
                || receipts < 2
                || disclosures == 0
                || acceptance.trim().is_empty()
                || acceptance.len() > 256
            {
                Ineligible
            } else if require_tenure {
                ReadTenure
            } else {
                ReadDeliveries
            }
        }
        I::Budget { positive_count: None } => BudgetMissing,
        I::Budget { positive_count: Some(0) } => BudgetEmpty,
        I::Budget { .. } => ReadDuplicate,
        I::SubmitResult { candidate_count, revision } => Submit {
            order: candidate_count.saturating_add(1) as u32,
            revision: revision.saturating_add(1),
        },
        I::Interval { notice, joined, left, latest } => {
            let active = joined <= notice && left.is_none_or(|end| notice < end);
            Joined { latest: if active { latest.max(Some(joined)) } else { latest } }
        }
        I::Tenure { notice_clock, joined_clock } => {
            let notice = notice_clock.unwrap_or(0);
            Fact { valid: joined_clock <= notice && notice - joined_clock >= TENURE }
        }
        I::DeliveryCut { scanning, clock, notice_clock } => Cutoff {
            clock: if scanning { clock } else { notice_clock.unwrap_or(clock) },
        },
        I::Delivery { complete, delivered, owner, candidate, delivered_phase, world_matches } => {
            if delivered.is_some_and(|time| time <= complete)
                && owner == candidate
                && delivered_phase
                && world_matches
            {
                LookupReceipt
            } else {
                NextOrder
            }
        }
        I::DeliveryTime { covered, delivered_clock, cutoff } => {
            if covered && delivered_clock <= cutoff && cutoff - delivered_clock <= 120 * PERIOD {
                RemoveReceipt
            } else {
                NextOrder
            }
        }
        I::Active { has_scope, expires, clock } => {
            if has_scope && expires.is_none_or(|end| clock < end) {
                ActiveHandoff
            } else {
                LookupCandidate
            }
        }
        I::Handoff { exists: false, .. } => MissingCandidate,
        I::Handoff { phase: Phase::Other, .. } | I::Handoff { scope_count: 0, .. } => Denied,
        I::Handoff { .. } => ReadScope,
        I::BudgetReference { scanning, candidate, reference } => {
            if reference.strip_prefix("agent:") == Some(candidate.as_str()) {
                ReadSnapshot
            } else if scanning {
                NextCandidate
            } else {
                Denied
            }
        }
        I::Snapshot { scanning: false, matches: None } => BudgetMissing,
        I::Snapshot { scanning: false, matches: Some(true) } => ReadBinding,
        I::Snapshot { scanning: true, matches: Some(true) } => ReadCaseRemedy,
        I::Snapshot { scanning: true, .. } => NextCandidate,
        I::Snapshot { .. } => Denied,
        I::Qualified { scanning: true, valid: false } => NextCandidate,
        I::Qualified { scanning: true, valid: true } => ReadBudgetReference,
        I::Qualified { scanning: false, valid: false } => Denied,
        I::Qualified { scanning: false, valid: true } => SearchDesignated,
        I::ListedMember { listed: true } => NextCandidate,
        I::ListedMember { listed: false } => EvaluateCandidate,
        I::ScanLookup { exists: false } => NextCandidate,
        I::ScanLookup { exists: true } => ReadBinding,
        I::ScanConflict { conflicted: true, .. } => NextCandidate,
        I::ScanConflict { lane: Lane::Member, .. } => ReadMemberSince,
        I::ScanConflict { .. } => Select,
        I::EndDesignated { notice_present: true } => SearchMembers,
        I::EndDesignated { notice_present: false } => SearchNeutral,
        I::Rank { current, best } => {
            if best.is_none_or(|prior| current < prior) {
                Replace
            } else {
                Keep
            }
        }
        I::EndMembers { has_best: true } => Select,
        I::EndMembers { has_best: false } => SearchNeutral,
        I::Winner { selected, requested } if selected.as_ref() == Some(&requested) => {
            ReadAppointment
        }
        I::Winner { .. } => Denied,
        I::Appoint { actor, candidate } if actor != candidate => VerifyApproval,
        I::Appoint { .. } => Denied,
        I::Approved { clock, revision } => Commit {
            expires: clock.saturating_add(GRANT),
            revision: revision.saturating_add(1),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Gate as G, Input as I, Lane, Phase, Position, check, decide};

    #[test]
    fn submission_requires_exact_actor_and_distinguishes_members() {
        let submit = |phase, actor: &str| decide(I::Submit {
            phase,
            actor: actor.into(),
            candidate: "c".into(),
        });
        assert_eq!(submit(Phase::Protected, "c"), Ineligible);
        assert_eq!(submit(Phase::CandidateCollection, " c"), Ineligible);
        assert_eq!(submit(Phase::CandidateCollection, "c"), ReadActor);
        assert_eq!(check(G::Actor, true), ReadBlocked);
        assert_eq!(check(G::Unblocked, false), Ineligible);
        assert_eq!(decide(I::SubmitController { controller: false }), ReadMemberBinding);
        assert_eq!(check(G::MemberBinding, false), Ineligible);
        let admit = |controller, listed, member, scope_count| decide(I::Eligibility {
            controller,
            listed,
            member,
            scope_count,
        });
        let scope = |require_tenure| BeginScope { require_tenure };
        assert_eq!(admit(false, true, false, 1), Ineligible);
        assert_eq!(admit(false, true, true, 1), scope(true));
        assert_eq!(admit(true, true, false, 1), scope(false));
        assert_eq!(admit(true, true, true, 1), scope(false));
        assert_eq!(admit(true, false, true, 0), Ineligible);
    }

    #[test]
    fn evidence_checks_bytes_before_tenure_and_budget_before_duplicates() {
        let evidence = |reference: &str, receipts, disclosures, acceptance: &str, require_tenure| {
            decide(I::Evidence {
                candidate: "id".into(),
                budget_ref: reference.into(),
                receipts,
                disclosures,
                acceptance: acceptance.into(),
                require_tenure,
            })
        };
        let id = "agent:id";
        assert_eq!(evidence("agent:id ", 2, 1, "a", true), Ineligible);
        assert_eq!(evidence(id, 1, 1, "a", true), Ineligible);
        assert_eq!(evidence(id, 2, 0, "a", true), Ineligible);
        assert_eq!(evidence(id, 2, 1, "  ", true), Ineligible);
        assert_eq!(evidence(id, 2, 1, &"é".repeat(129), true), Ineligible);
        assert_eq!(evidence(id, 2, 1, &"é".repeat(128), true), ReadTenure);
        assert_eq!(evidence(id, 2, 1, "a", false), ReadDeliveries);
        assert_eq!(check(G::Tenure, false), TenureUnverified);
        assert_eq!(check(G::Deliveries, false), QualificationUnverified);
        let budget = |positive_count| decide(I::Budget { positive_count });
        assert_eq!(budget(None), BudgetMissing);
        assert_eq!(budget(Some(0)), BudgetEmpty);
        assert_eq!(budget(Some(1)), ReadDuplicate);
        assert_eq!(check(G::DuplicateFree, false), AlreadySubmitted);
        assert_eq!(check(G::Owner, false), ControllerUnavailable);
        let result = decide(I::SubmitResult { candidate_count: 7, revision: u64::MAX });
        assert_eq!(result, Submit { order: 8, revision: u64::MAX });
    }

    #[test]
    fn intervals_are_half_open_and_tenure_uses_certified_time() {
        let interval = |joined, left| decide(I::Interval {
            notice: 12,
            joined,
            left,
            latest: Some(4),
        });
        let joined = |n| Joined { latest: Some(n) };
        assert_eq!(interval(8, Some(12)), joined(4));
        assert_eq!(interval(8, Some(13)), joined(8));
        assert_eq!(interval(2, None), joined(4));
        assert_eq!(interval(12, None), joined(12));
        assert_eq!(interval(13, None), joined(4));
        let tenure = |notice_clock| decide(I::Tenure { notice_clock, joined_clock: 3 });
        assert_eq!(tenure(None), Fact { valid: false });
        assert_eq!(tenure(Some(10_082)), Fact { valid: false });
        assert_eq!(tenure(Some(10_083)), Fact { valid: true });
    }

    #[test]
    fn scan_revalidates_delivery_age_at_current_clock() {
        let cut = |scanning, notice_clock| decide(I::DeliveryCut {
            scanning,
            clock: 300,
            notice_clock,
        });
        assert_eq!(cut(false, Some(70)), Cutoff { clock: 70 });
        assert_eq!(cut(true, Some(70)), Cutoff { clock: 300 });
        assert_eq!(cut(false, None), Cutoff { clock: 300 });
        let verify = |delivered| decide(I::Delivery {
            owner: "c".into(),
            candidate: "c".into(),
            delivered_phase: true,
            world_matches: true,
            complete: 7,
            delivered,
        });
        assert_eq!(verify(None), NextOrder);
        assert_eq!(verify(Some(8)), NextOrder);
        assert_eq!(verify(Some(7)), LookupReceipt);
        let age = |covered, delivered_clock| decide(I::DeliveryTime {
            covered,
            delivered_clock,
            cutoff: 172_801,
        });
        assert_eq!(age(false, 1), NextOrder);
        assert_eq!(age(true, 0), NextOrder);
        assert_eq!(age(true, 1), RemoveReceipt);
        assert_eq!(age(true, 172_802), NextOrder);
    }

    #[test]
    fn handoff_checks_current_scope_before_retesting_full_scope() {
        let active = |expires| decide(I::Active { has_scope: true, expires, clock: 5 });
        assert_eq!(active(None), ActiveHandoff);
        assert_eq!(active(Some(5)), LookupCandidate);
        let handoff = |exists| decide(I::Handoff { exists, phase: Phase::Other, scope_count: 0 });
        assert_eq!(handoff(false), MissingCandidate);
        assert_eq!(handoff(true), Denied);
        assert_eq!(check(G::CaseQuarantine, false), ReadCaseRemedy);
        assert_eq!(check(G::CaseRemedy, false), ReadOrganizationQuarantine);
        assert_eq!(check(G::OrganizationQuarantine, false), ReadOrganizationRemedy);
        assert_eq!(check(G::OrganizationRemedy, true), Denied);
        assert_eq!(check(G::Conflict, false), ReadBudgetReference);
        let snapshot = |scanning, matches| decide(I::Snapshot { scanning, matches });
        assert_eq!(snapshot(false, None), BudgetMissing);
        assert_eq!(snapshot(false, Some(false)), Denied);
        assert_eq!(snapshot(false, Some(true)), ReadBinding);
        assert_eq!(snapshot(true, None), NextCandidate);
        assert_eq!(snapshot(true, Some(true)), ReadCaseRemedy);
        assert_eq!(check(G::ScanRemedy, false), ReadOrganizationRemedy);
        assert_eq!(check(G::ScanOrganizationRemedy, false), ReadOrganizationQuarantine);
        assert_eq!(check(G::ScanOrganizationQuarantine, true), NextCandidate);
        assert_eq!(check(G::CurrentBinding, false), Qualification { valid: false });
        assert_eq!(check(G::Controller, false), ReadMemberQualification);
        assert_eq!(check(G::Controller, true), Qualification { valid: true });
    }

    #[test]
    fn listed_lanes_stop_at_first_hit_and_only_unlisted_members_rank() {
        let final_probe = |lane, conflicted| decide(I::ScanConflict { lane, conflicted });
        assert_eq!(final_probe(Lane::Designated, true), NextCandidate);
        assert_eq!(final_probe(Lane::Designated, false), Select);
        assert_eq!(final_probe(Lane::Neutral, false), Select);
        assert_eq!(final_probe(Lane::Member, false), ReadMemberSince);
        assert_eq!(decide(I::EndDesignated { notice_present: false }), SearchNeutral);
        assert_eq!(decide(I::EndDesignated { notice_present: true }), SearchMembers);
        assert_eq!(decide(I::ListedMember { listed: true }), NextCandidate);
        let row = |joined, submission_order, id: &str| Position {
            joined,
            submission_order,
            id: id.into(),
        };
        let rank = |current| decide(I::Rank { current, best: Some(row(8, 3, "beta")) });
        assert_eq!(rank(row(7, 4, "c")), Replace);
        assert_eq!(rank(row(9, 1, "a")), Keep);
        assert_eq!(rank(row(8, 2, "c")), Replace);
        assert_eq!(rank(row(8, 3, "alpha")), Replace);
        assert_eq!(rank(row(8, 3, "beta")), Keep);
        assert_eq!(decide(I::EndMembers { has_best: true }), Select);
        assert_eq!(decide(I::EndMembers { has_best: false }), SearchNeutral);
    }

    #[test]
    fn only_the_selected_candidate_can_reach_external_approval() {
        let choose = |selected| decide(I::Winner { selected, requested: "c".into() });
        assert_eq!(choose(None), Denied);
        assert_eq!(choose(Some(" c".into())), Denied);
        assert_eq!(choose(Some("c".into())), ReadAppointment);
        assert_eq!(check(G::Appointer, false), Denied);
        let appoint = |actor: &str| decide(I::Appoint {
            actor: actor.into(),
            candidate: "c".into(),
        });
        assert_eq!(appoint("c"), Denied);
        assert_eq!(appoint("a"), VerifyApproval);
        let approve = |clock| decide(I::Approved { clock, revision: 9 });
        assert_eq!(approve(1), Commit { expires: 10_081, revision: 10 });
        assert_eq!(approve(u64::MAX), Commit { expires: u64::MAX, revision: 10 });
    }
}
