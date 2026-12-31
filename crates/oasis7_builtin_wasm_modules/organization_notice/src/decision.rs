//! PublishNotice decisions. The host binds the case, registration, actor,
//! latest member / asset rows and cursors, charges each read and owns the
//! recipient index. No signing, access to storage or lifecycle scheduling.
use serde::{Deserialize, Serialize};

const ALLOWED: &[&str] = &["submit_successor", "submit_reclaim", "submit_appeal"];
const RESTRICTED: &[&str] = &[
    "new_long_term_obligation",
    "asset_sale_or_encumbrance",
    "residual_distribution",
    "scope_expansion",
];

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Dormancy,
    VoluntaryDissolution,
    VoluntaryReorganization,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Terminal,
    AwaitingNotice,
    Other,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    CaseLookup {
        exists: bool,
    },
    Case {
        revision: u64,
        expected: u64,
        phase: Phase,
    },
    Asset {
        organization: String,
        target: String,
        held_in_trust: bool,
        disposed: bool,
    },
    Recipient {
        included: bool,
    },
    RecipientsDone {
        seen: u64,
        expected: u64,
    },
    Scope {
        supplied: u64,
        manifest: u64,
    },
    ScopeRow {
        supplied: String,
        expected: String,
        last: bool,
    },
    Reason {
        origin: Origin,
        reason: String,
        trigger: String,
        #[serde(deserialize_with = "Option::deserialize")]
        activity: Option<String>,
        registration: String,
        evidence_count: u64,
    },
    Evidence {
        registration_pass: bool,
        reference: String,
        candidate: String,
        last: bool,
    },
    ActionCount {
        restricted: bool,
        count: u64,
    },
    ActionLookup {
        restricted: bool,
        index: u64,
        present: bool,
    },
    Registration {
        exists: bool,
    },
    Appointment {
        listed: bool,
    },
    Controller {
        current: bool,
    },
    Holder {
        appointed_controller: bool,
        holder: bool,
    },
    Clock {
        revision: u64,
        clock: u64,
        now: u64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    MissingCase,
    ReadCase,
    StaleOrTerminal,
    AlreadyPublished,
    ChargeReasonAndTrigger,
    ReadContributor,
    NextAsset,
    RememberRecipient,
    Incomplete,
    ReadScopeLengths,
    ReadScopePair,
    ReadReason,
    ScanManifest,
    ScanRegistration,
    NextEvidence,
    ReadAllowedCount,
    ReadRestrictedCount,
    Lookup { action: &'static str },
    ReadRegistration,
    MissingRegistration,
    ReadAppointment,
    ReadController,
    ReadHolder { appointed_controller: bool },
    AuthorityRequired,
    ReadClock,
    Publish { revision: u64, clock: u64, now: u64 },
}

fn actions(restricted: bool) -> &'static [&'static str] {
    if restricted { RESTRICTED } else { ALLOWED }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::CaseLookup { exists: false } => MissingCase,
        Input::CaseLookup { exists: true } => ReadCase,
        Input::Case {
            revision,
            expected,
            phase,
        } => match phase {
            Phase::Terminal => StaleOrTerminal,
            _ if revision != expected => StaleOrTerminal,
            Phase::AwaitingNotice => ChargeReasonAndTrigger,
            Phase::Other => AlreadyPublished,
        },
        // Members go straight to Recipient. Select contributors only from
        // the latest paid version of a relevant undisposed trust asset.
        Input::Asset {
            organization,
            target,
            held_in_trust,
            disposed,
        } if organization == target && held_in_trust && !disposed => ReadContributor,
        Input::Asset { .. } => NextAsset,
        Input::Recipient { included: true } => RememberRecipient,
        Input::Recipient { included: false } => Incomplete,
        Input::RecipientsDone { seen, expected } if seen == expected => ReadScopeLengths,
        Input::RecipientsDone { .. } => Incomplete,
        Input::Scope { supplied, manifest } if supplied != manifest => Incomplete,
        Input::Scope { supplied: 0, .. } => ReadReason,
        Input::Scope { .. } => ReadScopePair,
        Input::ScopeRow {
            supplied, expected, ..
        } if supplied != expected => Incomplete,
        Input::ScopeRow { last: true, .. } => ReadReason,
        Input::ScopeRow { .. } => ReadScopePair,
        Input::Reason {
            origin,
            reason,
            trigger,
            activity,
            registration,
            evidence_count,
        } => {
            let expected = match origin {
                Origin::Dormancy => "organization_dormancy_continuity",
                Origin::VoluntaryDissolution => "organization_voluntary_dissolution",
                Origin::VoluntaryReorganization => "organization_voluntary_reorganization",
            };
            if reason != expected
                || trigger != activity.unwrap_or(registration)
                || !(1..=32).contains(&evidence_count)
            {
                Incomplete
            } else {
                ScanManifest
            }
        }
        // Both searches start at zero, even for identical references.
        Input::Evidence {
            registration_pass,
            reference,
            candidate,
            last,
        } => {
            if candidate == reference {
                if registration_pass {
                    ReadAllowedCount
                } else {
                    ScanRegistration
                }
            } else if last {
                Incomplete
            } else {
                NextEvidence
            }
        }
        Input::ActionCount { restricted, count } => {
            let required = actions(restricted);
            if count != required.len() as u64 {
                Incomplete
            } else {
                Lookup { action: required[0] }
            }
        }
        Input::ActionLookup {
            restricted,
            index,
            present,
        } => {
            let required = actions(restricted);
            if !present || index >= required.len() as u64 {
                return Incomplete;
            }
            match required.get(index as usize + 1) {
                Some(action) => Lookup { action },
                None if restricted => ReadRegistration,
                None => ReadRestrictedCount,
            }
        }
        Input::Registration { exists: false } => MissingRegistration,
        Input::Registration { exists: true } => ReadAppointment,
        Input::Appointment { listed: true } => ReadController,
        Input::Appointment { listed: false } => ReadHolder {
            appointed_controller: false,
        },
        // The holder lookup is charged even for an appointed controller.
        Input::Controller { current } => ReadHolder {
            appointed_controller: current,
        },
        Input::Holder {
            appointed_controller: false,
            holder: false,
        } => AuthorityRequired,
        Input::Holder { .. } => ReadClock,
        Input::Clock {
            revision,
            clock,
            now,
        } => Publish {
            revision: revision.saturating_add(1),
            clock,
            now,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input::*, Origin, Phase, decide};

    #[test]
    fn stale_precedes_wrong_phase_and_terminal_never_reopens() {
        let case = |expected, phase| {
            decide(Case {
                revision: 3,
                expected,
                phase,
            })
        };
        assert_eq!(decide(CaseLookup { exists: false }), MissingCase);
        assert_eq!(case(2, Phase::Other), StaleOrTerminal);
        assert_eq!(case(3, Phase::Terminal), StaleOrTerminal);
        assert_eq!(case(3, Phase::Other), AlreadyPublished);
        assert_eq!(case(3, Phase::AwaitingNotice), ChargeReasonAndTrigger);
    }

    #[test]
    fn recipient_index_counts_distinct_members_and_live_contributors() {
        let asset = |target: &str, held_in_trust, disposed| {
            decide(Asset {
                organization: "a".into(),
                target: target.into(),
                held_in_trust,
                disposed,
            })
        };
        assert_eq!(asset("a", true, false), ReadContributor);
        assert_eq!(asset(" a", true, false), NextAsset);
        assert_eq!(asset("a", false, false), NextAsset);
        assert_eq!(asset("a", true, true), NextAsset);
        assert_eq!(decide(Recipient { included: false }), Incomplete);
        assert_eq!(decide(Recipient { included: true }), RememberRecipient);
        let done = |seen| decide(RecipientsDone { seen, expected: 2 });
        assert_eq!(done(1), Incomplete);
        assert_eq!(done(2), ReadScopeLengths);
        let scope = |supplied, manifest| decide(Scope { supplied, manifest });
        assert_eq!(scope(0, 1), Incomplete);
        assert_eq!(scope(0, 0), ReadReason);
        assert_eq!(scope(2, 2), ReadScopePair);
        let pair = |actual: &str, last| {
            decide(ScopeRow {
                supplied: actual.into(),
                expected: "id".into(),
                last,
            })
        };
        assert_eq!(pair("id", false), ReadScopePair);
        assert_eq!(pair("id ", true), Incomplete);
        assert_eq!(pair("id", true), ReadReason);
    }

    #[test]
    fn exact_trigger_falls_back_only_when_absent() {
        let check = |origin, reason: &str, activity, evidence_count| {
            decide(Reason {
                origin,
                reason: reason.into(),
                trigger: "r".into(),
                activity,
                registration: "r".into(),
                evidence_count,
            })
        };
        let dormant = |activity, count| {
            check(
                Origin::Dormancy,
                "organization_dormancy_continuity",
                activity,
                count,
            )
        };
        assert_eq!(dormant(None, 32), ScanManifest);
        assert_eq!(dormant(None, 33), Incomplete);
        assert_eq!(dormant(None, 0), Incomplete);
        assert_eq!(dormant(Some(String::new()), 1), Incomplete);
        assert_eq!(dormant(Some("r".into()), 1), ScanManifest);
        let reason = "organization_voluntary_dissolution";
        assert_eq!(check(Origin::VoluntaryDissolution, reason, None, 1), ScanManifest);
        assert_eq!(check(Origin::VoluntaryReorganization, reason, None, 1), Incomplete);
    }

    #[test]
    fn evidence_restarts_even_for_identical_references() {
        let scan = |registration_pass, candidate: &str, last| {
            decide(Evidence {
                registration_pass,
                reference: "proof".into(),
                candidate: candidate.into(),
                last,
            })
        };
        assert_eq!(scan(false, "Proof", false), NextEvidence);
        assert_eq!(scan(false, "proof", true), ScanRegistration);
        assert_eq!(scan(true, " proof", true), Incomplete);
        assert_eq!(scan(true, "proof", true), ReadAllowedCount);
    }

    #[test]
    fn required_actions_use_declaration_order_and_exact_cardinality() {
        let count = |restricted, count| decide(ActionCount { restricted, count });
        let lookup = |restricted, index, present| {
            decide(ActionLookup {
                restricted,
                index,
                present,
            })
        };
        let key = |action| Lookup { action };
        assert_eq!(count(false, 4), Incomplete);
        assert_eq!(count(false, 3), key("submit_successor"));
        assert_eq!(lookup(false, 0, true), key("submit_reclaim"));
        assert_eq!(lookup(false, 1, true), key("submit_appeal"));
        assert_eq!(lookup(false, 2, false), Incomplete);
        assert_eq!(lookup(false, 2, true), ReadRestrictedCount);
        assert_eq!(count(true, 4), key("new_long_term_obligation"));
        assert_eq!(lookup(true, 0, true), key("asset_sale_or_encumbrance"));
        assert_eq!(lookup(true, 1, true), key("residual_distribution"));
        assert_eq!(lookup(true, 2, true), key("scope_expansion"));
        assert_eq!(lookup(true, 3, true), ReadRegistration);
        assert_eq!(lookup(true, u64::MAX, true), Incomplete);
    }

    #[test]
    fn holder_read_is_required_before_clock_and_revision_saturates() {
        assert_eq!(decide(Registration { exists: false }), MissingRegistration);
        assert_eq!(decide(Appointment { listed: true }), ReadController);
        let holder_read = |appointed_controller| ReadHolder { appointed_controller };
        assert_eq!(decide(Controller { current: true }), holder_read(true));
        assert_eq!(decide(Appointment { listed: false }), holder_read(false));
        let result = |appointed_controller, holder| {
            decide(Holder {
                appointed_controller,
                holder,
            })
        };
        assert_eq!(result(false, false), AuthorityRequired);
        assert_eq!(result(true, false), ReadClock);
        assert_eq!(result(false, true), ReadClock);
        let publish = |revision| {
            decide(Clock {
                revision,
                clock: 7,
                now: 8,
            })
        };
        assert_eq!(
            publish(u64::MAX),
            Publish {
                revision: u64::MAX,
                clock: 7,
                now: 8,
            }
        );
    }
}
