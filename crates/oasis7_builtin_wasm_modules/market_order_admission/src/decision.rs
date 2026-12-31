//! Buy and bid admission precede automatic matching. Preserve historical
//! listing amounts here: the host checks a retained sale at settlement.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Read {
    Seller(bool),
    Artifact(bool),
    Owner(Option<String>),
    UnbuiltLease(bool),
    Balance(i64),
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Buy {
        buyer: String,
        seller: String,
        ask: i64,
        reads: Vec<Read>,
    },
    NoListing,
    Bid {
        bidder: String,
        offer: i64,
        reads: Vec<Read>,
    },
    Cancel {
        actor: String,
        requested: u64,
        bidder: String,
        order: u64,
    },
    End {
        book_present: bool,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    MissingListing,
    OwnListing,
    MissingSeller,
    InvalidAmount,
    MissingArtifact,
    MissingOwner,
    OwnArtifact,
    PioneerLease,
    InvalidPrefix,
    ReadSeller,
    ReadArtifact,
    ReadOwner,
    ReadLease,
    ReadBalance,
    Insufficient { requested: i64, available: i64 },
    Buy,
    Bid,
    Cancel,
    NextBid,
    NoBids,
    NotFound,
}

fn funding(reads: &[Read], requested: i64, success: Decision) -> Decision {
    match reads {
        [] => Decision::ReadLease,
        [Read::UnbuiltLease(true)] => Decision::PioneerLease,
        [Read::UnbuiltLease(false)] => Decision::ReadBalance,
        [Read::UnbuiltLease(false), Read::Balance(available)] => {
            if *available < requested {
                Decision::Insufficient {
                    requested,
                    available: *available,
                }
            } else {
                success
            }
        }
        _ => Decision::InvalidPrefix,
    }
}

pub fn decide(input: Input) -> Decision {
    use Read::{Artifact, Owner, Seller};
    match input {
        Input::NoListing => Decision::MissingListing,
        Input::Buy {
            buyer,
            seller,
            ask,
            reads,
        } => match reads.as_slice() {
            [] if buyer == seller => Decision::OwnListing,
            _ if buyer == seller => Decision::InvalidPrefix,
            [] => Decision::ReadSeller,
            [Seller(false)] => Decision::MissingSeller,
            [Seller(true), rest @ ..] => funding(rest, ask, Decision::Buy),
            _ => Decision::InvalidPrefix,
        },
        Input::Bid {
            bidder,
            offer,
            reads,
        } => match reads.as_slice() {
            [] if offer <= 0 => Decision::InvalidAmount,
            _ if offer <= 0 => Decision::InvalidPrefix,
            [] => Decision::ReadArtifact,
            [Artifact(false)] => Decision::MissingArtifact,
            [Artifact(true)] => Decision::ReadOwner,
            [Artifact(true), Owner(None)] => Decision::MissingOwner,
            [Artifact(true), Owner(Some(id))] if id == &bidder => Decision::OwnArtifact,
            [Artifact(true), Owner(Some(id)), rest @ ..] if id != &bidder => {
                funding(rest, offer, Decision::Bid)
            }
            _ => Decision::InvalidPrefix,
        },
        Input::Cancel {
            actor,
            requested,
            bidder,
            order,
        } => {
            if requested == order && actor == bidder {
                Decision::Cancel
            } else {
                Decision::NextBid
            }
        }
        Input::End { book_present: true } => Decision::NotFound,
        Input::End { book_present: false } => Decision::NoBids,
    }
}

#[cfg(test)]
mod tests {
    use super::Read::{Artifact, Balance, Owner, Seller, UnbuiltLease};
    use super::{Decision, Input, decide};

    #[test]
    fn buyer_preserves_listing_and_lease_priority() {
        let buy = |seller: &str, ask, reads| {
            decide(Input::Buy {
                buyer: "a".into(),
                seller: seller.into(),
                ask,
                reads,
            })
        };
        assert_eq!(buy("a", 5, vec![]), Decision::OwnListing);
        assert_eq!(buy("b", 5, vec![Seller(false)]), Decision::MissingSeller);
        assert_eq!(
            buy("b", 5, vec![Seller(true), UnbuiltLease(true)]),
            Decision::PioneerLease
        );
        let paid = || vec![Seller(true), UnbuiltLease(false), Balance(5)];
        assert_eq!(buy("b", 0, paid()), Decision::Buy);
        assert_eq!(buy("b", 5, paid()), Decision::Buy);
    }

    #[test]
    fn bid_admission_requires_the_offer_even_when_the_ask_is_lower() {
        let bid = |offer, reads| {
            decide(Input::Bid {
                bidder: "a".into(),
                offer,
                reads,
            })
        };
        assert_eq!(bid(0, vec![]), Decision::InvalidAmount);
        assert_eq!(bid(8, vec![Artifact(true)]), Decision::ReadOwner);
        assert_eq!(bid(8, vec![Owner(None)]), Decision::InvalidPrefix);
        assert_eq!(
            bid(8, vec![Artifact(true), Owner(Some("a".into()))]),
            Decision::OwnArtifact
        );
        let reads = vec![
            Artifact(true),
            Owner(Some("b".into())),
            UnbuiltLease(false),
            Balance(5),
        ];
        assert_eq!(
            bid(8, reads),
            Decision::Insufficient {
                requested: 8,
                available: 5,
            }
        );
    }

    #[test]
    fn cancel_requires_both_order_and_actor() {
        let check = |order, bidder: &str| {
            decide(Input::Cancel {
                actor: "a".into(),
                requested: 0,
                bidder: bidder.into(),
                order,
            })
        };
        assert_eq!(check(1, "a"), Decision::NextBid);
        assert_eq!(check(0, "b"), Decision::NextBid);
        assert_eq!(check(0, "a"), Decision::Cancel);
    }
}
