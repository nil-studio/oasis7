//! Private history delta for an original AllianceJoined or AllianceLeft.
//! Run after event protection, before the Hot roster checks. Replay uses
//! the original event directly, never action admission. Unchanged skips
//! only the history edit. Keep the roster checks and publication atomic.
//!
//! The host binds all cursors to that event, prefix and clock. Keys intern
//! exact raw bytes in one frame, including the full event digest. Keep
//! the native reads, ownership checks, charges, cancellation and funding.
//! Null ends a scan, never a failed read. Hot hashes a registered event
//! before the empty-member and clock guards. Paged checks those first.
//!
//! ReadHistory retains the organization then member lookup, even before a
//! staged reset. Hot goes directly to Tail. Paged feeds Previous in reverse
//! registration order, then Initial in roster order for the latest Enable.
//! Tail uses only the selected slice. ReadInitial selects a singleton.
//! Pay the reference comparison for each Reference row through the hit.
//!
//! Paged always visits the entire prior prefix in order. Check its memory
//! owner and pay the two-key comparison before each Prior. On ReadChange
//! pay for the reference only for Join. Feed the exact prior edit. On a
//! new Join resolve the controller before allocation. Leave removes its
//! binding. CreateHistory creates only an empty history entry.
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
pub enum Subject {
    Join,
    Leave,
    Other,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registration {
    organization: Key,
    enable: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pair {
    organization: Key,
    member: Key,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum History {
    Missing {},
    Empty {},
    Last {
        #[serde(deserialize_with = "Option::deserialize")]
        left: Option<u64>,
    },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Join {
        #[serde(rename = "joined")]
        _joined: u64,
        event_ref: Key,
    },
    Leave {
        #[serde(rename = "left")]
        _left: u64,
    },
    CreateHistory {},
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    present: bool,
    open: bool,
    found: bool,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Start {
        path: Path,
        subject: Subject,
        member_empty: bool,
        now: u64,
    },
    Registration {
        found: bool,
    },
    Digest {
        path: Path,
        member_empty: bool,
        now: u64,
        reference_empty: bool,
    },
    Previous {
        organization: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Registration>,
    },
    Initial {
        member: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        current: Option<Key>,
    },
    Tail {
        path: Path,
        history: History,
    },
    Reference {
        path: Path,
        open: bool,
        event_ref: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        current: Option<Key>,
    },
    Prior {
        view: View,
        organization: Key,
        member: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Pair>,
    },
    Change {
        view: View,
        event_ref: Key,
        change: Change,
    },
    Finish {
        view: View,
        subject: Subject,
        now: u64,
        event_ref: Key,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Unchanged,
    ReadRegistration,
    HashEvent,
    ReadHistory { staged: bool },
    Previous,
    NextInitial,
    ReadRetained,
    ReadInitial,
    NextReference { open: bool },
    NextPrior { view: View },
    ReadChange { view: View },
    Finish { view: View },
    Reject { reason: &'static str },
    Join { joined: u64, event_ref: Key },
    Leave { left: u64 },
    CreateHistory,
}

fn retained(path: Path, present: bool, open: bool, found: bool) -> Decision {
    let view = View {
        present,
        open,
        found,
    };
    match path {
        Path::Hot => Decision::Finish { view },
        Path::Paged => Decision::NextPrior { view },
    }
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I, Path::*, Subject as S};

    match input {
        I::Start {
            subject: S::Other, ..
        } => Unchanged,
        I::Start {
            path: Paged,
            member_empty,
            now,
            ..
        } if member_empty || now == 0 => Unchanged,
        I::Start { .. } => ReadRegistration,
        I::Registration { found: false } => Unchanged,
        I::Registration { found: true } => HashEvent,
        I::Digest {
            path,
            member_empty,
            now,
            reference_empty,
        } => {
            if member_empty || now == 0 || reference_empty {
                Unchanged
            } else {
                ReadHistory {
                    staged: matches!(path, Paged),
                }
            }
        }
        I::Previous { organization, row } => match row {
            Some(r) if r.organization == organization && r.enable => NextInitial,
            Some(_) => Previous,
            None => ReadRetained,
        },
        I::Initial { member, current } => match current {
            Some(id) if id == member => ReadInitial,
            Some(_) => NextInitial,
            None => retained(Paged, false, false, false),
        },
        I::Tail { path, history } => match history {
            History::Missing {} => retained(path, false, false, false),
            History::Empty {} => retained(path, true, false, false),
            History::Last { left } => NextReference {
                open: left.is_none(),
            },
        },
        I::Reference {
            path,
            open,
            event_ref,
            current,
        } => match current {
            Some(id) if id == event_ref => retained(path, true, open, true),
            Some(_) => NextReference { open },
            None => retained(path, true, open, false),
        },
        I::Prior {
            view,
            organization,
            member,
            row,
        } => match row {
            Some(r) if r.organization == organization && r.member == member => ReadChange { view },
            Some(_) => NextPrior { view },
            None => Finish { view },
        },
        I::Change {
            mut view,
            event_ref,
            change,
        } => {
            view.present = true;
            match change {
                Change::Join {
                    event_ref: prior, ..
                } => {
                    view.open = true;
                    view.found |= prior == event_ref;
                }
                Change::Leave { .. } => view.open = false,
                Change::CreateHistory {} => {}
            }
            NextPrior { view }
        }
        I::Finish {
            view,
            subject,
            now,
            event_ref,
        } => match subject {
            _ if view.found => Unchanged,
            S::Join if view.open => Reject {
                reason: "organization_membership_already_open",
            },
            S::Join => Join {
                joined: now,
                event_ref,
            },
            S::Leave if view.open => Leave { left: now },
            S::Leave if !view.present => CreateHistory,
            S::Leave | S::Other => Unchanged,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Change, Decision::*, History, Input as I, Pair, Path::*, Registration};
    use super::{Subject as S, View, decide};

    const ABSENT: View = View {
        present: false,
        open: false,
        found: false,
    };
    const CLOSED: View = View {
        present: true,
        ..ABSENT
    };
    const OPEN: View = View {
        open: true,
        ..CLOSED
    };

    fn found(mut view: View) -> View {
        view.found = true;
        view
    }

    #[test]
    fn hot_hashes_before_member_and_clock_guards() {
        let start = |path, member_empty, now| {
            decide(I::Start {
                path,
                subject: S::Join,
                member_empty,
                now,
            })
        };
        for (member_empty, now) in [(true, 9), (false, 0)] {
            assert_eq!(start(Hot, member_empty, now), ReadRegistration);
            assert_eq!(start(Paged, member_empty, now), Unchanged);
            assert_eq!(
                decide(I::Digest {
                    path: Hot,
                    member_empty,
                    now,
                    reference_empty: false,
                }),
                Unchanged
            );
        }
        assert_eq!(start(Paged, false, 1), ReadRegistration);
        assert_eq!(decide(I::Registration { found: false }), Unchanged);
        assert_eq!(decide(I::Registration { found: true }), HashEvent);
    }

    #[test]
    fn irrelevant_events_do_not_read_registration() {
        for path in [Hot, Paged] {
            let start = I::Start {
                path,
                subject: S::Other,
                member_empty: false,
                now: 4,
            };
            assert_eq!(decide(start), Unchanged);
        }
        let empty = I::Digest {
            path: Hot,
            member_empty: false,
            now: 4,
            reference_empty: true,
        };
        assert_eq!(decide(empty), Unchanged);
    }

    #[test]
    fn latest_matching_enable_replaces_even_a_nonempty_base() {
        let previous = |organization, enable| {
            decide(I::Previous {
                organization: 7,
                row: Some(Registration {
                    organization,
                    enable,
                }),
            })
        };
        assert_eq!(previous(8, true), Previous);
        assert_eq!(previous(7, false), Previous);
        assert_eq!(previous(7, true), NextInitial);
        let initial = |current| decide(I::Initial { member: 2, current });
        assert_eq!(initial(Some(1)), NextInitial);
        assert_eq!(initial(Some(2)), ReadInitial);
        assert_eq!(initial(None), NextPrior { view: ABSENT });
    }

    #[test]
    fn first_reference_hit_uses_the_last_interval_for_openness() {
        for left in [None, Some(8)] {
            let open = left.is_none();
            let tail = I::Tail {
                path: Hot,
                history: History::Last { left },
            };
            assert_eq!(decide(tail), NextReference { open });
            let probe = |current| {
                decide(I::Reference {
                    path: Hot,
                    open,
                    event_ref: 3,
                    current,
                })
            };
            let view = View { open, ..CLOSED };
            assert_eq!(probe(Some(2)), NextReference { open });
            assert_eq!(probe(None), Finish { view });
            let hit = found(view);
            assert_eq!(probe(Some(3)), Finish { view: hit });
        }
    }

    #[test]
    fn found_reference_does_not_skip_prior_owner_and_key_checks() {
        let view = found(OPEN);
        let hit = I::Reference {
            path: Paged,
            open: true,
            event_ref: 4,
            current: Some(4),
        };
        assert_eq!(decide(hit), NextPrior { view });
        let prior = |organization, member| {
            decide(I::Prior {
                view,
                organization: 1,
                member: 2,
                row: Some(Pair {
                    organization,
                    member,
                }),
            })
        };
        assert_eq!(prior(2, 2), NextPrior { view });
        assert_eq!(prior(1, 1), NextPrior { view });
        assert_eq!(prior(1, 2), ReadChange { view });
    }

    #[test]
    fn ordered_prefix_retains_old_references_across_reopening() {
        let mut view = ABSENT;
        let mut observe = |change| {
            let result = decide(I::Change {
                view,
                event_ref: 9,
                change,
            });
            let NextPrior { view: updated } = result else {
                panic!("expected the next prior");
            };
            view = updated;
            view
        };
        let join = |event_ref| Change::Join {
            _joined: 5,
            event_ref,
        };
        assert_eq!(observe(Change::CreateHistory {}), CLOSED);
        assert_eq!(observe(join(9)), found(OPEN));
        let closed = found(CLOSED);
        assert_eq!(observe(Change::Leave { _left: 6 }), closed);
        assert_eq!(observe(join(10)), found(OPEN));
    }

    #[test]
    fn duplicate_precedes_open_error_and_owner_resolution() {
        let join = |view| {
            decide(I::Finish {
                view,
                subject: S::Join,
                now: u64::MAX,
                event_ref: 3,
            })
        };
        assert_eq!(join(found(OPEN)), Unchanged);
        assert_eq!(
            join(OPEN),
            Reject {
                reason: "organization_membership_already_open"
            }
        );
        for view in [CLOSED, ABSENT] {
            let expected = Join {
                joined: u64::MAX,
                event_ref: 3,
            };
            assert_eq!(join(view), expected);
        }
    }

    #[test]
    fn malformed_cursors_do_not_end_scans_or_supply_edits() {
        use serde_json::{from_value, json};

        let missing = json!({"kind":"previous","organization":1});
        let extra = json!({"kind":"initial","member":2,"current":null,"enable":false});
        let tail = json!({"kind":"tail","path":"hot","history":{"kind":"last"}});
        for action in [missing, extra, tail] {
            assert!(from_value::<I>(action).is_err());
        }
        assert!(from_value::<Change>(json!({"kind":"unchanged"})).is_err());
    }

    #[test]
    fn absent_and_closed_history_are_different_on_leave() {
        let tail = |history| decide(I::Tail { path: Hot, history });
        assert_eq!(tail(History::Missing {}), Finish { view: ABSENT });
        assert_eq!(tail(History::Empty {}), Finish { view: CLOSED });
        let leave = |view| {
            decide(I::Finish {
                view,
                subject: S::Leave,
                now: 6,
                event_ref: 8,
            })
        };
        assert_eq!(leave(ABSENT), CreateHistory);
        assert_eq!(leave(CLOSED), Unchanged);
        assert_eq!(leave(OPEN), Leave { left: 6 });
        assert_eq!(leave(found(OPEN)), Unchanged);
    }
}
