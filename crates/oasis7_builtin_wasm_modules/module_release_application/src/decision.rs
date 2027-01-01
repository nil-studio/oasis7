//! Private preflight for both Apply variants. Bind each continuation to the
//! same request, path, ordered role list, cursor and state view. Intern exact
//! untrimmed bytes locally with inverse lookups for diagnostics. Do not
//! renormalize roles or replay module.release_review when applying.
//!
//! The host independently enforces identity, ownership, bindings, freezes,
//! signatures, epoch evidence and finality. Stop on host rejection, read or
//! budget failure. No decision authorizes installation or publication.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Path {
    Hot,
    Paged,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Requested,
    Shadowed,
    PartiallyApproved,
    Approved,
    Rejected,
    Applied,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    // Product, recipe and factory row counts from the original request.
    counts: [u64; 3],
    #[serde(deserialize_with = "Option::deserialize")]
    reviewed: Option<Key>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Operator {
        exists: bool,
    },
    // Paged checks the review reservation and any embedded request ID first.
    // Only after status succeeds, reserve the graph and read the freeze.
    Request {
        path: Path,
        #[serde(deserialize_with = "Option::deserialize")]
        status: Option<Status>,
    },
    Unfrozen {
        roles: u64,
    },
    Approval {
        index: u64,
        roles: u64,
        present: bool,
    },
    Artifact {
        roles: u64,
        requester: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        owner: Option<Key>,
        exists: bool,
    },
    Approver {
        path: Path,
        index: u64,
        roles: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        approver: Option<Key>,
    },
    // Both paths look up bindings first. Hot tests membership before
    // reading the agent. Paged prepays both maps and any set lookup,
    // honors staged removals, then skips membership for a missing agent.
    // bound=null only for that skip. No binding map means false otherwise.
    Binding {
        path: Path,
        index: u64,
        roles: u64,
        agent_found: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        bound: Option<bool>,
    },
    EvidenceVerified {
        path: Path,
        review: Review,
    },
    ProfilesAdmitted {
        review: Review,
    },
    // Only after a successful host shadow evaluation. Never treat an
    // evaluation error as an unequal commitment.
    Shadow {
        reviewed: Key,
        current: Key,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidStep,
    AgentNotFound,
    ReadRequest,
    MissingRequest,
    InvalidStatus,
    CheckFreeze,
    ReserveAndCheckFreeze,
    ReadApproval { index: u64 },
    MissingApproval,
    ReadOwnerThenArtifact,
    StaleOwnership,
    ReadApprover { index: u64 },
    ReadBindingThenAgent { index: u64, approver: Key },
    StaleBinding { index: u64 },
    VerifyEvidence,
    // Retain the paid scratch space through profile admission and shadow.
    PreparePagedShadow,
    ValidateProfiles,
    MissingCommitment,
    EvaluateShadow { reviewed: Key },
    ChangedCommitment,
    // Preserve the original operator for release completion and pass any
    // finality certificate unchanged to the normal installer.
    EnterInstallerAsRequester,
}

fn approval(index: u64, roles: u64) -> Decision {
    if index == roles {
        Decision::ReadOwnerThenArtifact
    } else {
        Decision::ReadApproval { index }
    }
}

fn approver(index: u64, roles: u64) -> Decision {
    if index == roles {
        Decision::VerifyEvidence
    } else {
        Decision::ReadApprover { index }
    }
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I, Path::*, Status::*};

    match input {
        I::Operator { exists: false } => AgentNotFound,
        I::Operator { exists: true } => ReadRequest,
        I::Request { path, status } => match (path, status) {
            (_, None) => MissingRequest,
            (Hot, Some(Approved | PartiallyApproved)) => CheckFreeze,
            (Paged, Some(Approved)) => ReserveAndCheckFreeze,
            _ => InvalidStatus,
        },
        I::Unfrozen { roles } => approval(0, roles),
        I::Approval {
            index,
            roles,
            present,
        } => {
            if index >= roles {
                InvalidStep
            } else if !present {
                MissingApproval
            } else {
                approval(index + 1, roles)
            }
        }
        I::Artifact {
            roles,
            requester,
            owner,
            exists,
        } => {
            if !exists || owner != Some(requester) {
                StaleOwnership
            } else {
                approver(0, roles)
            }
        }
        I::Approver {
            path,
            index,
            roles,
            approver: row,
        } => {
            if index >= roles {
                return InvalidStep;
            }
            match (path, row) {
                (_, Some(approver)) => ReadBindingThenAgent { index, approver },
                (Hot, None) => approver(index + 1, roles),
                (Paged, None) => InvalidStep,
            }
        }
        I::Binding {
            path,
            index,
            roles,
            agent_found,
            bound,
        } => {
            let skipped = matches!(path, Paged) && !agent_found;
            if index >= roles || bound.is_none() != skipped {
                InvalidStep
            } else if !agent_found || bound != Some(true) {
                StaleBinding { index }
            } else {
                approver(index + 1, roles)
            }
        }
        // Hot runs industrial.release_profile_admission directly. Paged
        // first obtains the manifest and validation registry and prepays
        // all base and staged profile lookups, then runs the same guest.
        I::EvidenceVerified { path, review } => match path {
            Hot => ValidateProfiles,
            Paged if review.reviewed.is_none() && review.counts == [0; 3] => {
                EnterInstallerAsRequester
            }
            Paged => PreparePagedShadow,
        },
        I::ProfilesAdmitted { review } => match review.reviewed {
            Some(reviewed) => EvaluateShadow { reviewed },
            None if review.counts == [0; 3] => EnterInstallerAsRequester,
            None => MissingCommitment,
        },
        I::Shadow { reviewed, current } if current == reviewed => EnterInstallerAsRequester,
        I::Shadow { .. } => ChangedCommitment,
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input as I, Path::*, Review, Status::*, decide};

    #[test]
    fn partial_approval_reaches_freeze_only_on_hot() {
        let request = |path, status| decide(I::Request { path, status });
        assert_eq!(decide(I::Operator { exists: false }), AgentNotFound);
        assert_eq!(request(Hot, None), MissingRequest);
        assert_eq!(request(Paged, Some(PartiallyApproved)), InvalidStatus);
        assert_eq!(request(Hot, Some(PartiallyApproved)), CheckFreeze);
        assert_eq!(request(Paged, Some(Approved)), ReserveAndCheckFreeze);
        for status in [Requested, Shadowed, Rejected, Applied] {
            assert_eq!(request(Hot, Some(status)), InvalidStatus);
            assert_eq!(request(Paged, Some(status)), InvalidStatus);
        }
    }

    #[test]
    fn all_approvals_precede_any_owner_read() {
        let check = |index, present| {
            decide(I::Approval {
                index,
                roles: 2,
                present,
            })
        };
        assert_eq!(decide(I::Unfrozen { roles: 0 }), ReadOwnerThenArtifact);
        assert_eq!(decide(I::Unfrozen { roles: 2 }), ReadApproval { index: 0 });
        assert_eq!(check(0, true), ReadApproval { index: 1 });
        assert_eq!(check(1, false), MissingApproval);
        assert_eq!(check(1, true), ReadOwnerThenArtifact);
        assert_eq!(check(u64::MAX, true), InvalidStep);
    }

    #[test]
    fn no_implicit_owner_or_missing_artifact() {
        let check = |roles, owner, exists| {
            decide(I::Artifact {
                roles,
                requester: 7,
                owner,
                exists,
            })
        };
        assert_eq!(check(1, None, true), StaleOwnership);
        assert_eq!(check(1, Some(9), true), StaleOwnership);
        assert_eq!(check(1, Some(7), false), StaleOwnership);
        assert_eq!(check(1, Some(7), true), ReadApprover { index: 0 });
        assert_eq!(check(0, Some(7), true), VerifyEvidence);
    }

    #[test]
    fn second_pass_uses_required_order_and_native_missing_row_behavior() {
        let read = |path, approver| {
            decide(I::Approver {
                path,
                index: 0,
                roles: 2,
                approver,
            })
        };
        assert_eq!(read(Hot, None), ReadApprover { index: 1 });
        assert_eq!(read(Paged, None), InvalidStep);
        assert_eq!(
            read(Paged, Some(3)),
            ReadBindingThenAgent {
                index: 0,
                approver: 3,
            }
        );
    }

    #[test]
    fn missing_agent_short_circuits_membership_only_on_paged() {
        let check = |path, agent_found, bound| {
            decide(I::Binding {
                path,
                index: 1,
                roles: 2,
                agent_found,
                bound,
            })
        };
        let denied = StaleBinding { index: 1 };
        assert_eq!(check(Paged, false, None), denied);
        assert_eq!(check(Paged, false, Some(true)), InvalidStep);
        assert_eq!(check(Hot, false, Some(true)), denied);
        assert_eq!(check(Hot, false, None), InvalidStep);
        assert_eq!(check(Paged, true, Some(false)), denied);
        assert_eq!(check(Hot, true, Some(true)), VerifyEvidence);
    }

    #[test]
    fn legacy_empty_profiles_skip_paged_shadow_preparation() {
        let review = Review {
            counts: [0; 3],
            reviewed: None,
        };
        let evidence = |path| decide(I::EvidenceVerified { path, review });
        assert_eq!(evidence(Hot), ValidateProfiles);
        assert_eq!(evidence(Paged), EnterInstallerAsRequester);
        assert_eq!(
            decide(I::ProfilesAdmitted { review }),
            EnterInstallerAsRequester
        );
    }

    #[test]
    fn profile_errors_precede_missing_commitment() {
        for counts in [[1, 0, 0], [0, 1, 0], [0, 0, 1]] {
            let review = Review {
                counts,
                reviewed: None,
            };
            let verified = |path| decide(I::EvidenceVerified { path, review });
            assert_eq!(verified(Hot), ValidateProfiles);
            assert_eq!(verified(Paged), PreparePagedShadow);
            assert_eq!(decide(I::ProfilesAdmitted { review }), MissingCommitment);
        }
    }

    #[test]
    fn even_an_empty_release_rechecks_a_recorded_shadow() {
        let review = Review {
            counts: [0; 3],
            reviewed: Some(7),
        };
        let step = I::EvidenceVerified {
            path: Paged,
            review,
        };
        assert_eq!(decide(step), PreparePagedShadow);
        assert_eq!(
            decide(I::ProfilesAdmitted { review }),
            EvaluateShadow { reviewed: 7 }
        );
        let shadow = |current| {
            decide(I::Shadow {
                reviewed: 7,
                current,
            })
        };
        assert_eq!(shadow(8), ChangedCommitment);
        assert_eq!(shadow(7), EnterInstallerAsRequester);
    }
}
