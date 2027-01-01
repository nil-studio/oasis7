//! Conditional material quote only. Bind every step to the same immutable
//! request, route keys, resolver error and paid snapshot. Read failures abort.
//! Never replace an action rejection with this projection or reserve capacity.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Resolution {
    Resolved {},
    RuleDenied { has_notes: bool },
    OtherFailure {},
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Note {
    Text { value: String },
    Long { bytes: u64 },
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Route {
    Resolved,
    Suspended,
    CapacityBlocked,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Keys {
    Effective,
    Requested,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edge {
    capacity: i64,
    reserved: i64,
}

// The host retains the full plan and price, even when no units can be sent.
// Raw amounts and target fit come from material_handoff. Use dispatch ticks
// and drone_service's quote capacity, then recheck every effective edge in
// order with the original is_available predicate, stopping on a miss.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Projection {
    route: Route,
    amount: i64,
    source: i64,
    destination: i64,
    raw_loss: i64,
    raw_received: i64,
    target_stack_fits: bool,
    inflight_available: bool,
    path_available: bool,
    electricity: i64,
    tariff: i64,
    direct_colocated: bool,
    distance_km: i64,
    now: u64,
    ticks_until_arrival: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Resolve {
        result: Resolution,
    },
    // At most 54 bytes of exact text. Longer notes cannot match.
    DenialNote {
        note: Note,
        last: bool,
    },
    // Normalize again, then look up a supplied legacy ID even with a list.
    // Compare its full tuple only if the list is empty.
    Recovery {
        has_legacy: bool,
        has_list: bool,
    },
    Legacy {
        found: bool,
        has_list: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        tuple_matches: Option<bool>,
    },
    // Original requested_path with auto reroute disabled. Only structurally
    // valid paths reach the availability pass and only blocked ones get priced.
    RequestedPath {
        valid: bool,
    },
    Availability {
        all_available: bool,
    },
    BlockedPrice {
        #[serde(deserialize_with = "Option::deserialize")]
        distance_km: Option<i64>,
    },
    Suspension {
        any_suspended: bool,
    },
    // After handoff classification and source, destination and limit reads.
    Capacity {
        route: Route,
    },
    // A null row means missing key or empty list. Preserve the original
    // ordered lookup, including retries of an identical requested list.
    CapacityRow {
        keys: Keys,
        #[serde(deserialize_with = "Option::deserialize")]
        minimum: Option<i64>,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Edge>,
        last: bool,
    },
    Project {
        facts: Projection,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidInput,
    PropagateError,
    ReadNote,
    RecheckRequest,
    ReadLegacy {
        compare_tuple: bool,
    },
    ReadRequestedPath,
    CheckAvailability,
    PriceRequestedPath,
    CheckSuspension,
    // Suspended and capacity-blocked plans keep the original path, outer
    // keys, first-edge kind and priority and checked tariff, with zero reroutes.
    RetainPlan {
        route: Route,
    },
    ReadCapacity {
        keys: Keys,
        minimum: Option<i64>,
    },
    UseCapacity {
        amount: Option<i64>,
    },
    Quote {
        submission_feasible: bool,
        sent_amount: i64,
        expected_loss_amount: i64,
        expected_received_amount: i64,
        source_amount_after: i64,
        destination_expected_amount_after: i64,
        ready_at: u64,
        recommendation: &'static str,
        conditional: bool,
    },
}

fn project(p: Projection) -> Decision {
    if p.amount <= 0 {
        return Decision::InvalidInput;
    }
    let feasible = p.route == Route::Resolved
        && p.source >= p.amount
        && p.target_stack_fits
        && p.inflight_available
        && p.path_available
        && p.electricity >= p.tariff;
    let (sent, loss, received) = if feasible {
        (p.amount, p.raw_loss, p.raw_received)
    } else {
        (0, 0, 0)
    };
    let recommendation = if p.route == Route::Suspended {
        "route_unavailable"
    } else if p.source < p.amount {
        "reduce_amount_or_source_materials"
    } else if !p.target_stack_fits {
        "reduce_amount_for_target_stack_limit"
    } else if !p.path_available || !p.inflight_available {
        "wait_for_transit_capacity"
    } else if p.electricity < p.tariff {
        "restore_power_or_use_lower_tariff_route"
    } else if p.direct_colocated {
        "submit_direct_colocated_handoff"
    } else if p.distance_km == 0 {
        "submit_immediate_transfer"
    } else {
        "submit_transfer"
    };
    Decision::Quote {
        submission_feasible: feasible,
        sent_amount: sent,
        expected_loss_amount: loss,
        expected_received_amount: received,
        source_amount_after: p.source.saturating_sub(sent),
        destination_expected_amount_after: p.destination.saturating_add(received),
        ready_at: p.now.saturating_add(1).saturating_add(p.ticks_until_arrival),
        recommendation,
        conditional: true,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Resolve { result } => match result {
            Resolution::Resolved {} => RetainPlan {
                route: Route::Resolved,
            },
            Resolution::RuleDenied { has_notes: true } => ReadNote,
            _ => PropagateError,
        },
        Input::DenialNote { note, last } => {
            let matches = match note {
                Note::Text { value } if value.len() <= 54 => {
                    value == "requested logistics path is unavailable or at capacity"
                        || value == "no available logistics path to destination"
                }
                Note::Long { bytes } if bytes > 54 => false,
                _ => return InvalidInput,
            };
            match (matches, last) {
                (true, _) => RecheckRequest,
                (false, true) => PropagateError,
                (false, false) => ReadNote,
            }
        }
        Input::Recovery {
            has_legacy: true,
            has_list,
        } => ReadLegacy {
            compare_tuple: !has_list,
        },
        Input::Recovery { .. } => ReadRequestedPath,
        Input::Legacy {
            found,
            has_list,
            tuple_matches,
        } => match (found, has_list, tuple_matches) {
            (false, _, None) | (true, false, Some(false)) => PropagateError,
            (true, true, None) | (true, false, Some(true)) => ReadRequestedPath,
            _ => InvalidInput,
        },
        Input::RequestedPath { valid: false } => PropagateError,
        Input::RequestedPath { valid: true } => CheckAvailability,
        Input::Availability {
            all_available: true,
        } => PropagateError,
        Input::Availability {
            all_available: false,
        } => PriceRequestedPath,
        Input::BlockedPrice {
            distance_km: Some(km),
        } if km <= 10_000 => CheckSuspension,
        Input::BlockedPrice { .. } => PropagateError,
        Input::Suspension { any_suspended } => RetainPlan {
            route: if any_suspended {
                Route::Suspended
            } else {
                Route::CapacityBlocked
            },
        },
        Input::Capacity {
            route: Route::Suspended,
        } => UseCapacity { amount: Some(0) },
        Input::Capacity { .. } => ReadCapacity {
            keys: Keys::Effective,
            minimum: None,
        },
        Input::CapacityRow {
            keys,
            minimum,
            row,
            last,
        } => {
            let Some(row) = row else {
                return match keys {
                    Keys::Effective => ReadCapacity {
                        keys: Keys::Requested,
                        minimum: None,
                    },
                    Keys::Requested => UseCapacity { amount: None },
                };
            };
            let free = row.capacity.saturating_sub(row.reserved).max(0);
            let minimum = Some(minimum.unwrap_or(i64::MAX).min(free));
            if last {
                UseCapacity { amount: minimum }
            } else {
                ReadCapacity { keys, minimum }
            }
        }
        Input::Project { facts } => project(facts),
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::*;

    fn facts() -> Projection {
        Projection {
            route: Route::Resolved,
            amount: 20,
            source: 20,
            destination: 3,
            raw_loss: 1,
            raw_received: 19,
            target_stack_fits: true,
            inflight_available: true,
            path_available: true,
            electricity: 40,
            tariff: 40,
            direct_colocated: false,
            distance_km: 100,
            now: 7,
            ticks_until_arrival: 1,
        }
    }

    fn blocked(mut p: Projection, expected: &'static str) {
        let source = p.source;
        let destination = p.destination;
        p.now = u64::MAX - 1;
        assert_eq!(
            decide(Input::Project { facts: p }),
            Quote {
                submission_feasible: false,
                sent_amount: 0,
                expected_loss_amount: 0,
                expected_received_amount: 0,
                source_amount_after: source,
                destination_expected_amount_after: destination,
                ready_at: u64::MAX,
                recommendation: expected,
                conditional: true,
            }
        );
    }

    #[test]
    fn only_exact_denial_notes_allow_recovery() {
        let resolve = |result| decide(Input::Resolve { result });
        assert_eq!(resolve(Resolution::OtherFailure {}), PropagateError);
        assert_eq!(resolve(Resolution::RuleDenied { has_notes: true }), ReadNote);
        let note = |value: &str, last| {
            decide(Input::DenialNote {
                note: Note::Text {
                    value: value.into(),
                },
                last,
            })
        };
        assert_eq!(note("unknown", false), ReadNote);
        let missing = "no available logistics path to destination";
        assert_eq!(note(&format!("{missing} "), true), PropagateError);
        assert_eq!(note(missing, true), RecheckRequest);
        let blocked = "requested logistics path is unavailable or at capacity";
        assert_eq!(note(blocked, false), RecheckRequest);
        let long = |bytes| {
            decide(Input::DenialNote {
                note: Note::Long { bytes },
                last: true,
            })
        };
        assert_eq!(long(54), InvalidInput);
        assert_eq!(long(55), PropagateError);
    }

    #[test]
    fn list_still_requires_legacy_lookup_but_not_its_tuple() {
        assert_eq!(
            decide(Input::Recovery {
                has_legacy: true,
                has_list: true
            }),
            ReadLegacy {
                compare_tuple: false
            }
        );
        let legacy = |found, has_list, tuple_matches| {
            decide(Input::Legacy {
                found,
                has_list,
                tuple_matches,
            })
        };
        assert_eq!(legacy(false, true, None), PropagateError);
        assert_eq!(legacy(true, true, None), ReadRequestedPath);
        assert_eq!(legacy(true, false, Some(false)), PropagateError);
        assert_eq!(legacy(true, false, None), InvalidInput);
    }

    #[test]
    fn only_a_valid_blocked_and_priceable_path_can_be_retained() {
        assert_eq!(decide(Input::RequestedPath { valid: false }), PropagateError);
        let available = |all_available| decide(Input::Availability { all_available });
        assert_eq!(available(true), PropagateError);
        assert_eq!(available(false), PriceRequestedPath);
        let price = |distance_km| decide(Input::BlockedPrice { distance_km });
        assert_eq!(price(None), PropagateError);
        assert_eq!(price(Some(10_001)), PropagateError);
        assert_eq!(price(Some(10_000)), CheckSuspension);
    }

    #[test]
    fn suspension_skips_capacity_reads_but_full_paths_can_quote_smaller_amounts() {
        let cases = [(true, Route::Suspended), (false, Route::CapacityBlocked)];
        for (any_suspended, route) in cases {
            assert_eq!(decide(Input::Suspension { any_suspended }), RetainPlan { route });
        }
        let capacity = |route| decide(Input::Capacity { route });
        assert_eq!(capacity(Route::Suspended), UseCapacity { amount: Some(0) });
        assert_eq!(
            capacity(Route::CapacityBlocked),
            ReadCapacity {
                keys: Keys::Effective,
                minimum: None
            }
        );
    }

    #[test]
    fn a_missing_effective_key_discards_even_a_zero_minimum() {
        let row = |keys, minimum, row, last| {
            decide(Input::CapacityRow {
                keys,
                minimum,
                row,
                last,
            })
        };
        let edge = |capacity, reserved| Some(Edge { capacity, reserved });
        assert_eq!(
            row(Keys::Effective, None, edge(1, 3), false),
            ReadCapacity {
                keys: Keys::Effective,
                minimum: Some(0)
            }
        );
        assert_eq!(
            row(Keys::Effective, Some(0), None, false),
            ReadCapacity {
                keys: Keys::Requested,
                minimum: None
            }
        );
        assert_eq!(row(Keys::Requested, None, None, true), UseCapacity { amount: None });
        assert_eq!(
            row(Keys::Requested, Some(3), edge(i64::MAX, -1), true),
            UseCapacity { amount: Some(3) }
        );
    }

    #[test]
    fn suspension_beats_shortage_but_capacity_conflict_does_not() {
        let short = |route| Projection {
            route,
            source: 19,
            path_available: false,
            target_stack_fits: false,
            ..facts()
        };
        blocked(short(Route::Suspended), "route_unavailable");
        blocked(
            short(Route::CapacityBlocked),
            "reduce_amount_or_source_materials",
        );
    }

    #[test]
    fn stack_then_capacity_then_power() {
        let power = || Projection {
            electricity: 39,
            ..facts()
        };
        blocked(
            Projection {
                target_stack_fits: false,
                inflight_available: false,
                ..power()
            },
            "reduce_amount_for_target_stack_limit",
        );
        for (path_available, inflight_available) in [(true, false), (false, true)] {
            blocked(
                Projection {
                    path_available,
                    inflight_available,
                    ..power()
                },
                "wait_for_transit_capacity",
            );
        }
        blocked(power(), "restore_power_or_use_lower_tariff_route");
    }

    #[test]
    fn exact_funding_keeps_net_receipt_and_queue_boundary() {
        assert_eq!(
            project(facts()),
            Quote {
                submission_feasible: true,
                sent_amount: 20,
                expected_loss_amount: 1,
                expected_received_amount: 19,
                source_amount_after: 0,
                destination_expected_amount_after: 22,
                ready_at: 9,
                recommendation: "submit_transfer",
                conditional: true,
            }
        );
    }

    #[test]
    fn direct_and_zero_distance_have_distinct_hints() {
        for (direct_colocated, expected) in [
            (true, "submit_direct_colocated_handoff"),
            (false, "submit_immediate_transfer"),
        ] {
            let outcome = project(Projection {
                direct_colocated,
                tariff: 0,
                distance_km: 0,
                raw_loss: 0,
                raw_received: 20,
                ticks_until_arrival: 0,
                destination: i64::MAX,
                ..facts()
            });
            let Quote {
                recommendation,
                destination_expected_amount_after,
                ready_at,
                ..
            } = outcome
            else {
                panic!("expected quote");
            };
            assert_eq!(recommendation, expected);
            assert_eq!(destination_expected_amount_after, i64::MAX);
            assert_eq!(ready_at, 8);
        }
    }

    #[test]
    fn absence_must_be_explicit_and_extra_fields_fail() {
        let decode = |text| serde_json::from_str::<Input>(text).is_ok();
        assert!(!decode(r#"{"kind":"blocked_price"}"#));
        assert!(decode(r#"{"kind":"blocked_price","distance_km":null}"#));
        assert!(!decode(r#"{"kind":"blocked_price","distance_km":7,"extra":1}"#));
    }
}
