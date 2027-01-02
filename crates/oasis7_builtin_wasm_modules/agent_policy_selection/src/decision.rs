//! Private standing_policy_submission selection on a single paid snapshot.
//! Keys are injective handles for exact strings. Preserve the explicit ID
//! even with an override. Only ReadScope asks the host for current owner
//! and action scope. For a usable pair, resolve the recipe (including an
//! industrial start root), then enumerate the complete world/owner/agent
//! ledger index in native order. Never source candidates from the caller.
//!
//! Start Row with no first hit and ambiguous=false. Carry both fields
//! unchanged from Next, even after ambiguity. Only null ends the scan.
//! Bind all reads to the same action and snapshot. Fail on read errors.
//! Selected is not authority. The host still checks scope, owner, record,
//! grant, budgets, authentication and replay at their original boundaries.
//!
//! For the reservation probe only, no selection succeeds and a missing
//! selected record fails. Otherwise use Probe with the actual context ID,
//! including null for inferred policies. For admission use Preview after
//! the host has loaded the selected record. Never write the preview back.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Active,
    PausedByOwner,
    Escalated,
    Completed,
    Revoked,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    object: Key,
    action: String,
    #[serde(deserialize_with = "Option::deserialize")]
    recipe: Option<Key>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    id: Key,
    status: Status,
    object: Key,
    allowed: Vec<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    recipe: Option<Key>,
}

impl Policy {
    fn matches(&self, scope: &Scope) -> bool {
        self.status != Status::Revoked
            && self.object == scope.object
            && self.allowed.contains(&scope.action)
            && match (self.recipe, scope.recipe) {
                (Some(expected), Some(actual)) => expected == actual,
                (Some(_), None) => scope.action != "ScheduleRecipe",
                (None, _) => true,
            }
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    Pending,
    OutcomeUnknown,
    Applied,
    RejectedNoEffect,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    id: Key,
    planned: u64,
    disposition: Disposition,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    status: Status,
    #[serde(deserialize_with = "Option::deserialize")]
    last: Option<Request>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Resolve {
        #[serde(deserialize_with = "Option::deserialize")]
        explicit: Option<Key>,
        override_present: bool,
    },
    Scope {
        owner_present: bool,
        supported: bool,
    },
    Row {
        scope: Scope,
        #[serde(deserialize_with = "Option::deserialize")]
        first: Option<Key>,
        ambiguous: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        policy: Option<Policy>,
    },
    Probe {
        #[serde(deserialize_with = "Option::deserialize")]
        selected: Option<Key>,
        #[serde(deserialize_with = "Option::deserialize")]
        explicit: Option<Key>,
        request: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        expected: Option<u64>,
        #[serde(deserialize_with = "Option::deserialize")]
        record: Option<Record>,
    },
    Preview {
        allow_same_pending: bool,
        request: Key,
        reserved: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        last: Option<Request>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Selected { id: Key },
    Unbound,
    ReadScope,
    ReadCandidates,
    Next { first: Option<Key>, ambiguous: bool },
    PolicySelectionAmbiguous,
    Checked { satisfied: bool },
    Previewed { reserved: u64, clear_last: bool },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Resolve {
            explicit: Some(id), ..
        } => Selected { id },
        I::Resolve {
            override_present: true,
            ..
        } => Unbound,
        I::Resolve { .. } => ReadScope,
        I::Scope {
            owner_present: true,
            supported: true,
        } => ReadCandidates,
        I::Scope { .. } => Unbound,
        I::Row {
            scope,
            first,
            ambiguous,
            policy,
        } => match policy {
            Some(row) if row.matches(&scope) => Next {
                first: first.or(Some(row.id)),
                ambiguous: ambiguous || first.is_some(),
            },
            Some(_) => Next { first, ambiguous },
            None if ambiguous => PolicySelectionAmbiguous,
            None => first.map_or(Unbound, |id| Selected { id }),
        },
        I::Probe {
            selected,
            explicit,
            request,
            expected,
            record,
        } => {
            let satisfied = selected.is_none()
                || (selected == explicit
                    && record.is_some_and(|p| {
                        p.status == Status::Active
                            && p.last.is_some_and(|r| {
                                r.id == request
                                    && expected.is_none_or(|exp| exp == r.planned)
                                    && matches!(
                                        r.disposition,
                                        Disposition::Pending | Disposition::Applied
                                    )
                            })
                    }));
            Checked { satisfied }
        }
        I::Preview {
            allow_same_pending,
            request,
            reserved,
            last,
        } => match last {
            Some(r)
                if allow_same_pending
                    && request == r.id
                    && matches!(r.disposition, Disposition::Pending) =>
            {
                Previewed {
                    reserved: reserved.saturating_sub(r.planned),
                    clear_last: true,
                }
            }
            _ => Previewed {
                reserved,
                clear_last: false,
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Disposition::*, Input::*, Status::*};
    use super::{Decision, Disposition, Input, Key, Policy, Record, Request, Status, decide};

    fn candidate(id: Key, status: Status) -> Policy {
        Policy {
            id,
            status,
            object: 7,
            allowed: vec!["ScheduleRecipe".into(), "WorldRule".into()],
            recipe: Some(9),
        }
    }

    fn step(first: Option<Key>, ambiguous: bool, policy: Option<Policy>) -> Decision {
        decide(Row {
            first,
            ambiguous,
            scope: super::Scope {
                action: "ScheduleRecipe".into(),
                object: 7,
                recipe: Some(9),
            },
            policy,
        })
    }

    #[test]
    fn explicit_precedes_override_and_all_reads() {
        for override_present in [false, true] {
            assert_eq!(
                decide(Resolve {
                    explicit: Some(0),
                    override_present,
                }),
                Selected { id: 0 }
            );
            assert_eq!(
                decide(Resolve {
                    explicit: None,
                    override_present,
                }),
                if override_present { Unbound } else { ReadScope }
            );
        }
    }

    #[test]
    fn both_owner_and_scope_needed_to_read_ledger() {
        for owner_present in [false, true] {
            for supported in [false, true] {
                let result = decide(Input::Scope {
                    owner_present,
                    supported,
                });
                assert_eq!(
                    result,
                    if owner_present && supported {
                        ReadCandidates
                    } else {
                        Unbound
                    }
                );
            }
        }
    }

    #[test]
    fn only_revocation_prevents_a_scope_match() {
        for status in [Active, PausedByOwner, Escalated, Completed] {
            assert_eq!(
                step(None, false, Some(candidate(4, status))),
                Next {
                    first: Some(4),
                    ambiguous: false
                }
            );
        }
        assert_eq!(
            step(None, false, Some(candidate(4, Revoked))),
            Next {
                first: None,
                ambiguous: false
            }
        );
        assert_eq!(step(None, false, None), Unbound);
        assert_eq!(step(Some(4), false, None), Selected { id: 4 });
    }

    #[test]
    fn ambiguity_is_sticky_until_exhaustion() {
        let hit = Next {
            first: Some(4),
            ambiguous: true,
        };
        assert_eq!(step(Some(4), false, Some(candidate(5, PausedByOwner))), hit);
        assert_eq!(step(Some(4), true, Some(candidate(6, Revoked))), hit);
        assert_eq!(step(Some(4), true, None), PolicySelectionAmbiguous);
    }

    #[test]
    fn absent_recipe_is_specific_to_schedule_recipe() {
        let mut p = candidate(1, Active);
        let mut scope = super::Scope {
            object: 7,
            action: "ScheduleRecipe".into(),
            recipe: None,
        };
        assert!(!p.matches(&scope));
        scope.action = "WorldRule".into();
        assert!(p.matches(&scope));
        scope.recipe = Some(8);
        assert!(!p.matches(&scope));
        p.recipe = None;
        assert!(p.matches(&scope));
        scope.object = 8;
        assert!(!p.matches(&scope));
        scope.object = 7;
        scope.action = "MoveAgent".into();
        assert!(!p.matches(&scope));
    }

    fn last(disposition: Disposition) -> Request {
        Request {
            id: 2,
            planned: 6,
            disposition,
        }
    }

    fn check(selected: Option<Key>, explicit: Option<Key>, record: Option<Record>) -> Decision {
        decide(Probe {
            selected,
            explicit,
            record,
            expected: None,
            request: 2,
        })
    }

    #[test]
    fn unbound_missing_and_inferred_are_distinct() {
        let yes = Checked { satisfied: true };
        let no = Checked { satisfied: false };
        assert_eq!(check(None, None, None), yes);
        assert_eq!(check(Some(1), Some(1), None), no);
        for (explicit, status) in [(None, Active), (Some(1), Completed), (Some(3), Active)] {
            let record = Record {
                status,
                last: Some(last(Pending)),
            };
            assert_eq!(check(Some(1), explicit, Some(record)), no);
        }
    }

    #[test]
    fn probe_checks_id_delta_and_disposition() {
        for disposition in [Pending, Applied, OutcomeUnknown, RejectedNoEffect] {
            for expected in [None, Some(5), Some(6)] {
                for request in [2, 3] {
                    let result = decide(Probe {
                        selected: Some(1),
                        explicit: Some(1),
                        record: Some(Record {
                            status: Active,
                            last: Some(last(disposition)),
                        }),
                        request,
                        expected,
                    });
                    let satisfied = request == 2
                        && expected != Some(5)
                        && matches!(disposition, Pending | Applied);
                    assert_eq!(result, Checked { satisfied });
                }
            }
        }
    }

    #[test]
    fn retry_backs_out_only_the_same_pending_submission() {
        for disposition in [Pending, Applied, OutcomeUnknown, RejectedNoEffect] {
            for (allow_same_pending, request) in [(false, 2), (true, 3), (true, 2)] {
                for reserved in [3_u64, 9] {
                    let result = decide(Preview {
                        allow_same_pending,
                        request,
                        reserved,
                        last: Some(last(disposition)),
                    });
                    let clear_last =
                        request == 2 && allow_same_pending && matches!(disposition, Pending);
                    let remaining = if clear_last {
                        reserved.saturating_sub(6)
                    } else {
                        reserved
                    };
                    assert_eq!(
                        result,
                        Previewed {
                            reserved: remaining,
                            clear_last
                        }
                    );
                }
            }
        }
    }

    #[test]
    fn nulls_are_explicit_and_unknown_fields_rejected() {
        use serde_json::{from_str, json};
        for value in [
            json!({"kind":"resolve","override_present":false}),
            json!({"kind":"resolve","override_present":false,"explicit":null,"grant":1}),
            json!({"kind":"preview","allow_same_pending":true,"request":2,"reserved":9}),
        ] {
            assert!(from_str::<Input>(&value.to_string()).is_err());
        }
    }
}
