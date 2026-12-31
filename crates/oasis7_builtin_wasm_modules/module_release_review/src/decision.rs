//! Private review steps only. The host binds actor, request, normalized role
//! and cursor to one snapshot. Keep Hot lookups lazy and Paged prepayments,
//! including the original role width and staged unbindings. Propagate read
//! errors. The host independently enforces authority, replay and publication.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Approve,
    Reject,
    Bind,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Requested,
    Shadowed,
    PartiallyApproved,
    Approved,
    Rejected,
    Applied,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Actor {
        operation: Operation,
        exists: bool,
    },
    Target {
        exists: bool,
    },
    Bind {
        roles: Vec<String>,
    },
    Approve {
        request_id: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        status: Option<Status>,
        role: String,
    },
    Binding {
        approver: String,
        role: String,
        bound: bool,
    },
    Required {
        role: String,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<String>,
    },
    Existing {
        approver: String,
        role: String,
        #[serde(deserialize_with = "Option::deserialize")]
        previous: Option<String>,
    },
    Reject {
        request_id: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        status: Option<Status>,
        reason: String,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    AgentNotFound,
    ReadRequest,
    ReadTarget,
    NormalizeRoles,
    CheckBinding { role: String },
    NextRequired,
    ReadExisting,
    ApproveRole { role: String },
    BindRoles { roles: Vec<String> },
    RejectRelease { reason: String },
    Denied { note: String },
}

fn denied(action: &str, detail: impl std::fmt::Display) -> Decision {
    Decision::Denied {
        note: format!("module release {action} rejected: {detail}"),
    }
}

fn normalize(role: &str) -> Option<String> {
    let role = role.trim();
    (!role.is_empty()).then(|| role.to_ascii_lowercase())
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I, Status::*};

    match input {
        I::Actor { exists: false, .. } | I::Target { exists: false } => AgentNotFound,
        I::Actor {
            operation: Operation::Bind,
            ..
        } => ReadTarget,
        I::Actor { .. } => ReadRequest,
        I::Target { exists: true } => NormalizeRoles,
        I::Bind { roles } => {
            // Binding an empty set clears roles. Submission defaults do not apply.
            let mut roles: Vec<_> = roles.iter().filter_map(|r| normalize(r)).collect();
            roles.sort();
            roles.dedup();
            BindRoles { roles }
        }
        I::Approve {
            request_id,
            status,
            role,
        } => {
            let Some(status) = status else {
                return denied("approve_role", format!("request not found ({request_id})"));
            };
            if !matches!(status, Shadowed | PartiallyApproved | Approved) {
                return denied(
                    "approve_role",
                    format!("invalid status {status:?} for request {request_id}"),
                );
            }
            match normalize(&role) {
                Some(role) => CheckBinding { role },
                None => denied("approve_role", "role is empty"),
            }
        }
        I::Binding {
            approver,
            role,
            bound: false,
        } => denied(
            "approve_role",
            format!("approver role binding missing for {approver} role {role}"),
        ),
        I::Binding { bound: true, .. } => NextRequired,
        // Stored roles are compared verbatim. Null ends the required list.
        I::Required { role, row } => match row {
            Some(required) if required == role => ReadExisting,
            Some(_) => NextRequired,
            None => denied("approve_role", format!("role not required ({role})")),
        },
        I::Existing {
            approver,
            role,
            previous,
        } => {
            if let Some(other) = previous
                && other != approver
            {
                return denied(
                    "approve_role",
                    format!("role {role} already approved by {other}"),
                );
            }
            // A same-actor retry still produces the approval event.
            ApproveRole { role }
        }
        I::Reject {
            request_id,
            status,
            reason,
        } => {
            let Some(status) = status else {
                return denied("reject", format!("request not found ({request_id})"));
            };
            if matches!(status, Rejected | Applied) {
                return denied(
                    "reject",
                    format!("invalid status {status:?} for request {request_id}"),
                );
            }
            let reason = reason.trim();
            if reason.is_empty() {
                denied("reject", "reason is empty")
            } else {
                RejectRelease {
                    reason: reason.to_owned(),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Decision::*, Input as I, Operation, Status, Status::*, decide};

    fn approve(status: Option<Status>, role: &str) -> Decision {
        decide(I::Approve {
            request_id: 9,
            status,
            role: role.into(),
        })
    }

    fn reject(status: Option<Status>, reason: &str) -> Decision {
        decide(I::Reject {
            request_id: 9,
            status,
            reason: reason.into(),
        })
    }

    fn note(text: &str) -> Decision {
        Denied { note: text.into() }
    }

    #[test]
    fn actor_precedes_target_or_request() {
        let actor = |operation, exists| decide(I::Actor { operation, exists });
        assert_eq!(actor(Operation::Bind, false), AgentNotFound);
        assert_eq!(actor(Operation::Bind, true), ReadTarget);
        assert_eq!(decide(I::Target { exists: false }), AgentNotFound);
        assert_eq!(decide(I::Target { exists: true }), NormalizeRoles);
        assert_eq!(actor(Operation::Approve, false), AgentNotFound);
        assert_eq!(actor(Operation::Approve, true), ReadRequest);
        assert_eq!(actor(Operation::Reject, true), ReadRequest);
    }

    #[test]
    fn binding_sorts_deduplicates_and_can_clear_every_role() {
        let bind = |values: &[&str]| {
            decide(I::Bind {
                roles: values.iter().map(|v| v.to_string()).collect(),
            })
        };
        assert_eq!(
            bind(&[" Z ", "a", "A", "", " Ä ", "ä"]),
            BindRoles {
                roles: vec!["a".into(), "z".into(), "Ä".into(), "ä".into()],
            }
        );
        assert_eq!(bind(&[" ", "\t"]), BindRoles { roles: vec![] });
    }

    #[test]
    fn approval_checks_request_and_status_before_empty_role() {
        assert_eq!(
            approve(None, ""),
            note("module release approve_role rejected: request not found (9)")
        );
        for status in [Requested, Rejected, Applied] {
            assert_eq!(
                approve(Some(status), " "),
                note(&format!(
                    "module release approve_role rejected: invalid status {status:?} for request 9"
                ))
            );
        }
        assert_eq!(
            approve(Some(Shadowed), "\t"),
            note("module release approve_role rejected: role is empty")
        );
    }

    #[test]
    fn approved_requests_still_require_a_current_binding() {
        for status in [Shadowed, PartiallyApproved, Approved] {
            assert_eq!(
                approve(Some(status), "  QA Ä "),
                CheckBinding {
                    role: "qa Ä".into()
                }
            );
        }
        let binding = |bound| {
            decide(I::Binding {
                approver: "A".into(),
                role: "qa".into(),
                bound,
            })
        };
        assert_eq!(
            binding(false),
            note(
                "module release approve_role rejected: approver role binding missing for A role qa"
            )
        );
        assert_eq!(binding(true), NextRequired);
    }

    #[test]
    fn only_an_exact_required_role_reads_approvals() {
        let step = |row: Option<&str>| {
            decide(I::Required {
                role: "qa".into(),
                row: row.map(str::to_owned),
            })
        };
        assert_eq!(step(Some("QA")), NextRequired);
        assert_eq!(step(Some(" qa ")), NextRequired);
        assert_eq!(step(Some("qa")), ReadExisting);
        assert_eq!(
            step(None),
            note("module release approve_role rejected: role not required (qa)")
        );
    }

    #[test]
    fn same_actor_retry_emits_and_different_actor_conflicts() {
        let step = |previous: Option<&str>| {
            decide(I::Existing {
                approver: "A".into(),
                role: "qa".into(),
                previous: previous.map(str::to_owned),
            })
        };
        let emit = ApproveRole { role: "qa".into() };
        assert_eq!(step(None), emit);
        assert_eq!(step(Some("A")), emit);
        assert_eq!(
            step(Some("a")),
            note("module release approve_role rejected: role qa already approved by a")
        );
    }

    #[test]
    fn terminal_rejection_precedes_reason_validation() {
        assert_eq!(
            reject(None, ""),
            note("module release reject rejected: request not found (9)")
        );
        for status in [Rejected, Applied] {
            assert_eq!(
                reject(Some(status), ""),
                note(&format!(
                    "module release reject rejected: invalid status {status:?} for request 9"
                ))
            );
        }
        assert_eq!(
            reject(Some(Approved), "  "),
            note("module release reject rejected: reason is empty")
        );
    }

    #[test]
    fn rejection_trims_only_the_ends_even_after_approval() {
        for status in [Requested, Shadowed, PartiallyApproved, Approved] {
            assert_eq!(
                reject(Some(status), "\nNo  GO \t"),
                RejectRelease {
                    reason: "No  GO".into()
                }
            );
        }
    }
}
