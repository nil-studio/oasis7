//! Order book edits for an admitted World event, including strict replay.
//! Never repeat admission, consult a live balance or pick a new winner here.
//! The host binds the version, event, artifact, actor and immutable current
//! book. It retains identity, ownership, price, order evidence, counters,
//! payment, conservation, event validation and atomic publication.
//!
//! Hot applies deployment after the fee and sale after both transfers.
//! Paged reads the latest book first. Deployment clears it before sizing,
//! destruction after sizing. Retain all paid scans, reservations and seller
//! checks in next_book before filtering, still before payment. Only a staged
//! listing or bid placement can lead to a separate market.matching scan.
//! Never trigger a match during replay. MissingBook and NoMatch are fatal
//! transition errors, not ordinary order_admission denials.
//!
//! Bind each Page to the preceding cursor and frozen row range. For every
//! row consume market.order_admission's Cancel probe with the event actor
//! (buyer for a sale) and order. Reuse an earlier reply only for the same
//! row and key. A replay uses the recorded bid reference, even Some(0).
//! Collect absolute removal indices privately across pages in order. Only
//! Complete permits applying the whole edit. Keep survivor order. Abort on
//! any missing reply, interruption, invalid prefix or non-success terminal.
//! Simulator settlement tolerates missing matched bids and is out of scope.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Party {
    Bidder,
    Buyer,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Target {
    party: Party,
    order: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    target: Target,
    length: u64,
    next: u64,
    removed: u64,
}

// Exact private replies accepted from the existing per-row predicate.
#[derive(Clone, Copy, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Reply {
    Cancel {},
    NextBid {},
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Deployed {},
    Destroyed {},
    Listed {},
    Delisted {},
    BidPlaced {},
    BidCancelled {
        order: u64,
    },
    Sale {
        #[serde(deserialize_with = "Option::deserialize")]
        bid_order: Option<u64>,
    },
    Book {
        target: Target,
        #[serde(deserialize_with = "Option::deserialize")]
        length: Option<u64>,
    },
    Page {
        cursor: Cursor,
        start: u64,
        replies: Vec<Reply>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Listing {
    Keep,
    Clear,
    Replace,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Bids {
    Keep,
    Clear,
    Append,
    RetainSurvivors,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Inspect {
        target: Target,
    },
    Continue {
        cursor: Cursor,
        remove: Vec<u64>,
    },
    Complete {
        listing: Listing,
        bids: Bids,
        remove: Vec<u64>,
    },
    MissingBook {
        target: Target,
    },
    NoMatch {
        target: Target,
    },
    InvalidPrefix,
}

fn page(mut cursor: Cursor, start: u64, replies: Vec<Reply>) -> Decision {
    use self::Decision::*;

    if start != cursor.next
        || cursor.removed > start
        || start >= cursor.length
        || replies.is_empty()
        || replies.len() > 32
        || replies.len() as u64 > cursor.length - start
    {
        return InvalidPrefix;
    }
    let mut remove = Vec::new();
    for reply in replies {
        if matches!(reply, Reply::Cancel {}) {
            remove.push(cursor.next);
            cursor.removed += 1;
        }
        cursor.next += 1;
    }
    if cursor.next < cursor.length {
        return Continue { cursor, remove };
    }
    if cursor.removed == 0 {
        return NoMatch {
            target: cursor.target,
        };
    }
    Complete {
        listing: match cursor.target.party {
            Party::Bidder => Listing::Keep,
            Party::Buyer => Listing::Clear,
        },
        bids: if cursor.removed == cursor.length {
            Bids::Clear
        } else {
            Bids::RetainSurvivors
        },
        remove,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;

    let edit = |listing, bids| Complete {
        listing,
        bids,
        remove: Vec::new(),
    };
    match input {
        Input::Deployed {} | Input::Destroyed {} => edit(Listing::Clear, Bids::Clear),
        Input::Listed {} => edit(Listing::Replace, Bids::Keep),
        Input::Delisted {} | Input::Sale { bid_order: None } => edit(Listing::Clear, Bids::Keep),
        Input::BidPlaced {} => edit(Listing::Keep, Bids::Append),
        Input::BidCancelled { order } => Inspect {
            target: Target {
                party: Party::Bidder,
                order,
            },
        },
        Input::Sale {
            bid_order: Some(order),
        } => Inspect {
            target: Target {
                party: Party::Buyer,
                order,
            },
        },
        Input::Book { target, length } => match length {
            None => MissingBook { target },
            Some(0) => NoMatch { target },
            Some(length) => Continue {
                cursor: Cursor {
                    target,
                    length,
                    next: 0,
                    removed: 0,
                },
                remove: Vec::new(),
            },
        },
        Input::Page {
            cursor,
            start,
            replies,
        } => page(cursor, start, replies),
    }
}

#[cfg(test)]
mod tests {
    use super::{Bids, Cursor, Decision, Decision::*, Input, Listing, Party, Reply, Target, decide};
    use serde_json::json;

    const HIT: Reply = Reply::Cancel {};
    const MISS: Reply = Reply::NextBid {};
    const SALE: Target = Target {
        party: Party::Buyer,
        order: 7,
    };
    const CANCEL: Target = Target {
        party: Party::Bidder,
        order: 7,
    };

    fn open(target: Target, length: u64) -> Cursor {
        let Continue { cursor, remove } = decide(Input::Book {
            target,
            length: Some(length),
        }) else {
            panic!("nonempty book must request rows");
        };
        assert!(remove.is_empty());
        cursor
    }

    fn run(cursor: Cursor, replies: Vec<Reply>) -> Decision {
        decide(Input::Page {
            cursor,
            start: cursor.next,
            replies,
        })
    }

    #[test]
    fn deployment_and_retirement_clear_both_sides() {
        for event in [Input::Deployed {}, Input::Destroyed {}] {
            assert_eq!(
                decide(event),
                Complete {
                    listing: Listing::Clear,
                    bids: Bids::Clear,
                    remove: vec![],
                }
            );
        }
    }

    #[test]
    fn listing_and_bid_placement_preserve_the_other_side() {
        assert_eq!(
            decide(Input::Listed {}),
            Complete {
                listing: Listing::Replace,
                bids: Bids::Keep,
                remove: vec![],
            }
        );
        assert_eq!(
            decide(Input::BidPlaced {}),
            Complete {
                listing: Listing::Keep,
                bids: Bids::Append,
                remove: vec![],
            }
        );
    }

    #[test]
    fn direct_purchase_and_delisting_never_filter_bids() {
        for event in [Input::Delisted {}, Input::Sale { bid_order: None }] {
            assert_eq!(
                decide(event),
                Complete {
                    listing: Listing::Clear,
                    bids: Bids::Keep,
                    remove: vec![],
                }
            );
        }
    }

    #[test]
    fn an_explicit_legacy_zero_bid_reference_is_not_a_direct_purchase() {
        assert_eq!(
            decide(Input::Sale { bid_order: Some(0) }),
            Inspect {
                target: Target { order: 0, ..SALE },
            }
        );
        assert_eq!(
            decide(Input::BidCancelled { order: 7 }),
            Inspect { target: CANCEL }
        );
        assert!(serde_json::from_value::<Input>(json!({"kind":"sale"})).is_err());
    }

    #[test]
    fn absent_empty_and_exhausted_books_report_the_original_operation() {
        for target in [CANCEL, SALE] {
            let inspect = |length| decide(Input::Book { target, length });
            assert_eq!(inspect(None), MissingBook { target });
            assert_eq!(inspect(Some(0)), NoMatch { target });
            assert_eq!(run(open(target, 2), vec![MISS, MISS]), NoMatch { target });
        }
    }

    #[test]
    fn cancellation_removes_all_duplicate_keys_and_keeps_the_listing() {
        let Continue { cursor, remove } = run(open(CANCEL, 4), vec![HIT, MISS]) else {
            panic!("first match must not end the scan");
        };
        assert_eq!(remove, [0]);
        assert_eq!((cursor.next, cursor.removed), (2, 1));
        assert_eq!(
            run(cursor, vec![MISS, HIT]),
            Complete {
                listing: Listing::Keep,
                bids: Bids::RetainSurvivors,
                remove: vec![3],
            }
        );
    }

    #[test]
    fn sale_clears_only_a_completely_consumed_book() {
        let Continue { cursor, .. } = run(open(SALE, 33), vec![HIT; 32]) else {
            panic!("last row is still required");
        };
        assert_eq!(
            run(cursor, vec![HIT]),
            Complete {
                listing: Listing::Clear,
                bids: Bids::Clear,
                remove: vec![32],
            }
        );
        assert_eq!(
            run(cursor, vec![MISS]),
            Complete {
                listing: Listing::Clear,
                bids: Bids::RetainSurvivors,
                remove: vec![],
            }
        );
    }

    #[test]
    fn invalid_or_replayed_page_ranges_do_not_complete() {
        let cursor = open(CANCEL, 40);
        assert_eq!(run(cursor, vec![]), InvalidPrefix);
        assert_eq!(run(cursor, vec![HIT; 33]), InvalidPrefix);
        let inconsistent = Cursor {
            removed: 1,
            ..cursor
        };
        assert_eq!(run(inconsistent, vec![HIT]), InvalidPrefix);
        assert_eq!(run(Cursor { next: 40, ..cursor }, vec![HIT]), InvalidPrefix);
        let last = Cursor { next: 39, ..cursor };
        assert_eq!(run(last, vec![HIT, MISS]), InvalidPrefix);
        assert_eq!(
            decide(Input::Page {
                cursor: last,
                start: 0,
                replies: vec![HIT],
            }),
            InvalidPrefix
        );
    }

    #[test]
    fn index_arithmetic_never_advances_beyond_the_frozen_length() {
        let cursor = Cursor {
            length: u64::MAX,
            next: u64::MAX - 1,
            removed: u64::MAX - 1,
            target: CANCEL,
        };
        assert_eq!(run(cursor, vec![HIT, MISS]), InvalidPrefix);
        assert_eq!(
            run(cursor, vec![HIT]),
            Complete {
                listing: Listing::Keep,
                bids: Bids::Clear,
                remove: vec![u64::MAX - 1],
            }
        );
    }

    #[test]
    fn json_and_cbor_bind_only_cancel_predicate_replies() {
        let mut action = json!({
            "kind":"page","start":2,
            "cursor":{"target":{"party":"buyer","order":7},"length":5,"next":2,"removed":1},
            "replies":[{"kind":"cancel"},{"kind":"next_bid"},{"kind":"cancel"}]
        });
        let expected = json!({
            "kind":"complete","listing":"clear","bids":"retain_survivors","remove":[2,4]
        });
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let result = decide(serde_cbor::from_slice(&bytes).unwrap());
        assert_eq!(serde_json::to_value(result).unwrap(), expected);
        let input = serde_json::from_value(action.clone()).unwrap();
        assert_eq!(serde_json::to_value(decide(input)).unwrap(), expected);
        action["replies"][0] = json!({"kind":"buy"});
        assert!(serde_json::from_value::<Input>(action).is_err());
    }
}
