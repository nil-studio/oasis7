//! Private steps for the Wave 2 journal adapter. Use one atomic, paid
//! snapshot. Bind exact raw IDs to injective handles, including ledger
//! variants and untrimmed route and material strings. IDs on the wire
//! cannot authorize access. Abort on any failed read, mismatch or trap.
//!
//! Replay enters logistics.corridor_settlement with current time and the
//! exact original fingerprint fields. Return the old receipt on a match,
//! without paying, checking the new evidence ID or rewriting any map.
//!
//! Material reads the consumed map before branching on the proof ID. A
//! persisted hit is definitive. Only a miss permits the first matching
//! original journal event. Direct evidence has no alternate routes. Transit
//! uses received quantity and searches the entire route list in order.
//! On SettleEvidence pass tick to logistics.corridor_settlement. Only after
//! success store next_used against that exact event. On a fresh transfer
//! bind the provider, receiver, route and material, allocate the action ID,
//! use the native admission sequence with zero distance and no reroute,
//! then settle before appending and recording all units consumed.
//!
//! Electricity settles at current time before looking up both location
//! authorities and the anchor. Check positions even with valid authorities.
//! If the provider is absent, skip the receiver position read and pass null.
//! Read the provider balance only after a match. Stage the electricity
//! transfer before payout. For both paths pay the provider from escrow,
//! persist the corridor, then credit the request at the current tick.
//! Host retains authenticated evidence, original error data, identity,
//! conservation and atomic publication. No Paged guard is relaxed here.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transfer {
    Rejected,
    Started,
    Transferred,
    Other,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    Completed {},
    Direct { identified: bool, distance: i64 },
    Other {},
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Authority {
    active: bool,
    location: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Receipt {
        recorded: bool,
    },
    Request {
        found: bool,
        start: u64,
        end: u64,
        electricity: bool,
        has_event: bool,
    },
    Consumed {
        has_event: bool,
    },
    Persisted {
        found: bool,
    },
    Journal {
        #[serde(deserialize_with = "Option::deserialize")]
        event: Option<Event>,
    },
    Match {
        from: u64,
        to: u64,
        material: u64,
        expected: [u64; 3],
        route: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        primary: Option<u64>,
    },
    Route {
        route: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        next: Option<u64>,
    },
    Units {
        tick: u64,
        arrived: i64,
        used: u64,
        units: u64,
    },
    Fresh {
        event: Transfer,
    },
    Location {
        location: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        anchor: Option<bool>,
        #[serde(deserialize_with = "Option::deserialize")]
        provider: Option<Authority>,
        #[serde(deserialize_with = "Option::deserialize")]
        receiver: Option<Authority>,
    },
    Position {
        #[serde(deserialize_with = "Option::deserialize")]
        provider: Option<u64>,
        #[serde(deserialize_with = "Option::deserialize")]
        receiver: Option<u64>,
    },
    Power {
        balance: i64,
        units: i64,
    },
    Payout {
        paid: u64,
        released: u64,
        now: u64,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ReplaySettlement,
    ReadCorridor,
    CorridorNotFound,
    InvalidDeliveryUnitRange,
    DeliveryUnitsExceedI64,
    ElectricityCorridorRejectsLogisticsEventId,
    SettlePower {
        units: i64,
    },
    ReadConsumed {
        units: i64,
    },
    ReadPersisted,
    StartDirect,
    ReadJournal,
    SettledLogisticsEventNotFound,
    SettledLogisticsEventMismatch,
    CheckEvidence,
    ScanRoutes,
    ReadUsed,
    SettledLogisticsReceiptUnitsExhausted,
    SettleEvidence {
        tick: u64,
        next_used: u64,
    },
    NativeLogisticsRejected,
    RequiresSettledTransitReceipt,
    SettleDirect,
    UnexpectedNativeLogisticsEvent,
    PrincipalsNotColocatedAtCorridorLocation,
    ReadProviderPosition,
    PrincipalsNotColocatedInSpace,
    ReadElectricity,
    InsufficientElectricity,
    TransferElectricity {
        units: i64,
    },
    PayoutExceedsI64,
    PayProvider {
        data: i64,
        credited_at: u64,
    },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Receipt { recorded: true } => ReplaySettlement,
        I::Receipt { recorded: false } => ReadCorridor,
        I::Request { found: false, .. } => CorridorNotFound,
        I::Request {
            start,
            end,
            electricity,
            has_event,
            ..
        } => {
            if end <= start {
                return InvalidDeliveryUnitRange;
            }
            let Ok(units) = i64::try_from(end - start) else {
                return DeliveryUnitsExceedI64;
            };
            match (electricity, has_event) {
                (true, true) => ElectricityCorridorRejectsLogisticsEventId,
                (true, false) => SettlePower { units },
                (false, _) => ReadConsumed { units },
            }
        }
        I::Consumed { has_event: true } => ReadPersisted,
        I::Consumed { has_event: false } => StartDirect,
        I::Persisted { found: true } => CheckEvidence,
        I::Persisted { found: false } => ReadJournal,
        I::Journal { event } => match event {
            None => SettledLogisticsEventNotFound,
            Some(Event::Completed {})
            | Some(Event::Direct {
                identified: true,
                distance: 0,
            }) => CheckEvidence,
            _ => SettledLogisticsEventMismatch,
        },
        I::Match {
            from,
            to,
            material,
            expected,
            route,
            primary,
        } => {
            if [from, to, material] != expected {
                SettledLogisticsEventMismatch
            } else if primary == Some(route) {
                ReadUsed
            } else {
                ScanRoutes
            }
        }
        I::Route { route, next } => match next {
            Some(id) if id == route => ReadUsed,
            Some(_) => ScanRoutes,
            None => SettledLogisticsEventMismatch,
        },
        I::Units {
            tick,
            arrived,
            used,
            units,
        } => {
            if units == 0 {
                return InvalidDeliveryUnitRange;
            }
            if units > i64::MAX as u64 {
                return DeliveryUnitsExceedI64;
            }
            match used.checked_add(units) {
                Some(next_used) if next_used <= arrived.max(0) as u64 => {
                    SettleEvidence { tick, next_used }
                }
                _ => SettledLogisticsReceiptUnitsExhausted,
            }
        }
        I::Fresh { event } => match event {
            Transfer::Rejected => NativeLogisticsRejected,
            Transfer::Started => RequiresSettledTransitReceipt,
            Transfer::Transferred => SettleDirect,
            Transfer::Other => UnexpectedNativeLogisticsEvent,
        },
        I::Location {
            location,
            anchor,
            provider,
            receiver,
        } => {
            let present = anchor.is_some() || provider.is_some() || receiver.is_some();
            let colocated = |a: Authority| a.active && a.location == location;
            if present
                && (anchor == Some(false)
                    || !provider.is_some_and(colocated)
                    || !receiver.is_some_and(colocated))
            {
                PrincipalsNotColocatedAtCorridorLocation
            } else {
                ReadProviderPosition
            }
        }
        I::Position { provider, receiver } => {
            if provider.is_some() && provider == receiver {
                ReadElectricity
            } else {
                PrincipalsNotColocatedInSpace
            }
        }
        I::Power { units, .. } if units <= 0 => InvalidDeliveryUnitRange,
        I::Power { balance, units } if balance < units => InsufficientElectricity,
        I::Power { units, .. } => TransferElectricity { units },
        I::Payout {
            paid,
            released,
            now,
        } => match i64::try_from(u128::from(paid) + u128::from(released)) {
            Ok(data) => PayProvider {
                data,
                credited_at: now,
            },
            Err(_) => PayoutExceedsI64,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Authority, Decision::*, Event, Input as I, Transfer, decide};

    #[test]
    fn replay_uses_the_original_settlement_before_new_proofs() {
        assert_eq!(decide(I::Receipt { recorded: true }), ReplaySettlement);
        assert_eq!(decide(I::Receipt { recorded: false }), ReadCorridor);
        let check = |found, end| {
            decide(I::Request {
                found,
                start: 1,
                end,
                electricity: true,
                has_event: true,
            })
        };
        assert_eq!(check(false, 0), CorridorNotFound);
        assert_eq!(check(true, 1), InvalidDeliveryUnitRange);
        assert_eq!(check(true, u64::MAX), DeliveryUnitsExceedI64);
        assert_eq!(check(true, 2), ElectricityCorridorRejectsLogisticsEventId);
    }

    #[test]
    fn only_missing_persisted_evidence_opens_the_journal() {
        assert_eq!(decide(I::Persisted { found: true }), CheckEvidence);
        assert_eq!(decide(I::Persisted { found: false }), ReadJournal);
        let event = |event| decide(I::Journal { event });
        assert_eq!(event(None), SettledLogisticsEventNotFound);
        assert_eq!(event(Some(Event::Other {})), SettledLogisticsEventMismatch);
        assert_eq!(event(Some(Event::Completed {})), CheckEvidence);
        let direct = |identified, distance| event(Some(Event::Direct { identified, distance }));
        assert_eq!(direct(false, 0), SettledLogisticsEventMismatch);
        assert_eq!(direct(true, -1), SettledLogisticsEventMismatch);
        assert_eq!(direct(true, 1), SettledLogisticsEventMismatch);
        assert_eq!(direct(true, 0), CheckEvidence);
    }

    #[test]
    fn ledger_direction_and_kind_precede_any_alternate_route() {
        let proof = |expected, primary| {
            decide(I::Match {
                from: 1,
                to: 2,
                material: 3,
                expected,
                route: 4,
                primary,
            })
        };
        let mismatch = SettledLogisticsEventMismatch;
        assert_eq!(proof([2, 1, 3], Some(4)), mismatch);
        assert_eq!(proof([1, 2, 5], Some(4)), mismatch);
        assert_eq!(proof([1, 2, 3], Some(4)), ReadUsed);
        assert_eq!(proof([1, 2, 3], None), ScanRoutes);
        let next = |next| decide(I::Route { route: 4, next });
        assert_eq!(next(Some(5)), ScanRoutes);
        assert_eq!(next(Some(4)), ReadUsed);
        assert_eq!(next(None), mismatch);
    }

    #[test]
    fn consumption_is_bounded_by_actual_receipt_and_uses_its_time() {
        let consume = |arrived, used| {
            decide(I::Units {
                tick: 7,
                arrived,
                used,
                units: 5,
            })
        };
        let exhausted = SettledLogisticsReceiptUnitsExhausted;
        assert_eq!(consume(-1, 0), exhausted);
        assert_eq!(consume(6, 2), exhausted);
        assert_eq!(consume(7, u64::MAX), exhausted);
        assert_eq!(
            consume(7, 2),
            SettleEvidence {
                tick: 7,
                next_used: 7,
            }
        );
    }

    #[test]
    fn a_transit_start_is_never_a_completed_delivery() {
        let fresh = |event| decide(I::Fresh { event });
        assert_eq!(fresh(Transfer::Rejected), NativeLogisticsRejected);
        assert_eq!(fresh(Transfer::Started), RequiresSettledTransitReceipt);
        assert_eq!(fresh(Transfer::Transferred), SettleDirect);
        assert_eq!(fresh(Transfer::Other), UnexpectedNativeLogisticsEvent);
    }

    #[test]
    fn a_partial_authority_set_disables_the_legacy_location_fallback() {
        let place = |anchor, provider, receiver| {
            decide(I::Location {
                location: 2,
                anchor,
                provider,
                receiver,
            })
        };
        let live = Some(Authority {
            active: true,
            location: 2,
        });
        let denied = PrincipalsNotColocatedAtCorridorLocation;
        assert_eq!(place(None, None, None), ReadProviderPosition);
        assert_eq!(place(None, live, None), denied);
        assert_eq!(place(Some(false), live, live), denied);
        assert_eq!(place(None, live, live), ReadProviderPosition);
    }

    #[test]
    fn missing_positions_never_match_and_balance_is_checked_last() {
        let position = |provider, receiver| decide(I::Position { provider, receiver });
        assert_eq!(position(None, None), PrincipalsNotColocatedInSpace);
        assert_eq!(position(Some(1), Some(1)), ReadElectricity);
        let balance = |balance| decide(I::Power { balance, units: 7 });
        assert_eq!(balance(6), InsufficientElectricity);
        assert_eq!(balance(7), TransferElectricity { units: 7 });
    }

    #[test]
    fn escrow_payout_uses_the_processing_clock_and_full_width_sum() {
        let pay = |paid| {
            decide(I::Payout {
                paid,
                released: 10,
                now: 15,
            })
        };
        assert_eq!(pay(u64::MAX), PayoutExceedsI64);
        assert_eq!(pay(i64::MAX as u64), PayoutExceedsI64);
        assert_eq!(
            pay(25),
            PayProvider {
                data: 35,
                credited_at: 15,
            }
        );
    }

    #[test]
    fn unobserved_route_is_distinct_from_exhaustion() {
        let decode = serde_json::from_str::<I>;
        assert!(decode(r#"{"kind":"route","route":4}"#).is_err());
        let end = decode(r#"{"kind":"route","route":4,"next":null}"#).unwrap();
        assert_eq!(decide(end), SettledLogisticsEventMismatch);
    }
}
