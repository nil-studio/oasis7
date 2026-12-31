//! V1 task creation and goal publication, after owner and correlation checks.
//! The host binds this private cursor to one request and snapshot. Collect
//! and reduce the requested view first. Keep relevant rows in task map order;
//! resolve the current scope only for a nonempty agent slice. Read failures
//! abort. A decision cannot authenticate a fence, issue a receipt or write.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Pass {
    Committed,
    CreateWithStaged,
    PublishWithStaged,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Start { publish: bool },
    // One scope match fact per row, including false. Only null means end.
    Row {
        pass: Pass,
        index: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        selected: Option<u64>,
        #[serde(deserialize_with = "Option::deserialize")]
        in_scope: Option<bool>,
    },
    // Some: ensure_task_not_closed. None: reject any closed current scope.
    // Resume only on success, with the unchanged selection.
    AfterTerminalChecks {
        #[serde(deserialize_with = "Option::deserialize")]
        selected: Option<u64>,
    },
    // Exact owner, agent, world and history fence equality is host evidence.
    // It excludes task identity and both revision comparisons.
    Fence {
        owner_history_match: bool,
        task_id: String,
        requested_task_id: String,
        task_revision: u64,
        expected_task_revision: u64,
        latest_goal_revision: u64,
        expected_latest_goal_revision: u64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Scan {
        pass: Pass,
        index: u64,
        selected: Option<u64>,
    },
    CheckTerminal { selected: Option<u64> },
    ReadFence { index: u64 },
    PrepareCreate,
    PreparePublish,
    Reject { reason: &'static str },
    InvalidCursor,
}

fn begin(pass: Pass) -> Decision {
    Decision::Scan { pass, index: 0, selected: None }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Start { publish: false } => begin(Pass::Committed),
        Input::Start { publish: true } => begin(Pass::PublishWithStaged),
        Input::Row {
            pass,
            index,
            selected,
            in_scope,
        } => {
            if selected.is_some_and(|i| i >= index) {
                return InvalidCursor;
            }
            if let Some(found) = in_scope {
                if found && selected.is_some() {
                    return Reject {
                        reason: "ambiguous canonical task control",
                    };
                }
                let Some(next) = index.checked_add(1) else {
                    return InvalidCursor;
                };
                return Scan {
                    pass,
                    index: next,
                    selected: if found { Some(index) } else { selected },
                };
            }
            match (pass, selected) {
                (Pass::Committed, _) => CheckTerminal { selected },
                (Pass::CreateWithStaged, None) => PrepareCreate,
                (Pass::CreateWithStaged, Some(_)) => Reject {
                    reason: "task already exists within block",
                },
                (Pass::PublishWithStaged, None) => Reject {
                    reason: "goal publish canonical task unavailable",
                },
                (Pass::PublishWithStaged, Some(index)) => ReadFence { index },
            }
        }
        Input::AfterTerminalChecks { selected: None } => begin(Pass::CreateWithStaged),
        Input::AfterTerminalChecks { selected: Some(_) } => Reject {
            reason: "task already exists",
        },
        Input::Fence {
            owner_history_match,
            task_id,
            requested_task_id,
            task_revision,
            expected_task_revision,
            latest_goal_revision,
            expected_latest_goal_revision,
        } => {
            if owner_history_match
                && task_id == requested_task_id
                && task_revision == expected_task_revision
                && latest_goal_revision == expected_latest_goal_revision
            {
                PreparePublish
            } else {
                Reject {
                    reason: "goal publish expected control mismatch",
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Decision::*, Input, Pass, Pass::*, begin, decide};

    fn scan(pass: Pass, index: u64, selected: Option<u64>, in_scope: Option<bool>) -> Decision {
        decide(Input::Row {
            pass,
            index,
            selected,
            in_scope,
        })
    }

    #[test]
    fn committed_conflict_waits_for_terminal_checks_and_skips_staging() {
        assert_eq!(decide(Input::Start { publish: false }), begin(Committed));
        let selected = Some(0);
        assert_eq!(scan(Committed, 1, selected, None), CheckTerminal { selected });
        assert_eq!(
            decide(Input::AfterTerminalChecks { selected }),
            Reject { reason: "task already exists" }
        );
    }

    #[test]
    fn only_a_clear_committed_view_can_enter_the_combined_create_scan() {
        let selected = None;
        assert_eq!(scan(Committed, 0, selected, None), CheckTerminal { selected });
        assert_eq!(decide(Input::AfterTerminalChecks { selected }), begin(CreateWithStaged));
        assert_eq!(scan(CreateWithStaged, 0, None, None), PrepareCreate);
        assert_eq!(
            scan(CreateWithStaged, 2, Some(1), None),
            Reject { reason: "task already exists within block" }
        );
    }

    #[test]
    fn ambiguity_precedes_terminal_or_revision_checks_in_every_pass() {
        for pass in [Committed, CreateWithStaged, PublishWithStaged] {
            let selected = Some(1);
            assert_eq!(
                scan(pass, 1, None, Some(true)),
                Scan { pass, index: 2, selected }
            );
            assert_eq!(
                scan(pass, 2, selected, Some(false)),
                Scan { pass, index: 3, selected }
            );
            assert_eq!(
                scan(pass, 3, selected, Some(true)),
                Reject { reason: "ambiguous canonical task control" }
            );
        }
    }

    #[test]
    fn publish_reads_only_the_unique_combined_predecessor() {
        assert_eq!(decide(Input::Start { publish: true }), begin(PublishWithStaged));
        assert_eq!(
            scan(PublishWithStaged, 1, None, None),
            Reject { reason: "goal publish canonical task unavailable" }
        );
        assert_eq!(scan(PublishWithStaged, 3, Some(1), None), ReadFence { index: 1 });
    }

    #[test]
    fn exact_identity_and_both_revisions_are_required() {
        let check = |owner_history_match, id: &str, task_revision, latest_goal_revision| {
            decide(Input::Fence {
                owner_history_match,
                task_id: id.into(),
                requested_task_id: "A".into(),
                task_revision,
                expected_task_revision: u64::MAX - 1,
                latest_goal_revision,
                expected_latest_goal_revision: 0,
            })
        };
        let n = u64::MAX - 1;
        let denied = Reject { reason: "goal publish expected control mismatch" };
        assert_eq!(check(false, "A", n, 0), denied);
        assert_eq!(check(true, "A ", n, 0), denied);
        assert_eq!(check(true, "A", n + 1, 0), denied);
        assert_eq!(check(true, "A", n, 1), denied);
        assert_eq!(check(true, "A", n, 0), PreparePublish);
    }

    #[test]
    fn impossible_positions_never_prepare_receipts() {
        assert_eq!(scan(Committed, 0, Some(0), None), InvalidCursor);
        assert_eq!(scan(CreateWithStaged, u64::MAX, None, Some(false)), InvalidCursor);
    }
}
