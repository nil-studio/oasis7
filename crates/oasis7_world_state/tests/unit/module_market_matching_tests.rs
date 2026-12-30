use super::{ModuleArtifactBidState as Bid, ModuleArtifactListingState as Listing, ResourceKind};

fn listing() -> Listing {
    Listing {
        order_id: 1,
        seller_agent_id: "seller".into(),
        price_kind: ResourceKind::Data,
        price_amount: 10,
        listed_at: 0,
    }
}

fn bid(bidder: &str, order_id: u64, price_amount: i64) -> Bid {
    Bid {
        order_id,
        bidder_agent_id: bidder.into(),
        price_kind: ResourceKind::Data,
        price_amount,
        bid_at: 0,
    }
}

#[test]
fn matching_charges_before_filtering_and_reads_balances_in_book_order() {
    let bids = [
        bid("seller", 1, 100),
        Bid {
            price_kind: ResourceKind::Electricity,
            ..bid("other", 2, 100)
        },
        bid("below", 3, 9),
        bid("missing", 4, 100),
        bid("poor", 5, 100),
        bid("lower", 6, 11),
        bid("later", 8, 20),
        bid("winner", 7, 20),
        bid("tied", 7, 20),
    ];
    let mut trace = Vec::new();
    let winner = listing()
        .matching_bid(
            &bids,
            &mut trace,
            |trace, row| {
                trace.push(format!("visit {}", row.bidder_agent_id));
                Ok::<_, ()>(())
            },
            |trace, bidder, kind| {
                assert_eq!(kind, ResourceKind::Data);
                trace.push(format!("read {bidder}"));
                Ok(match bidder {
                    "missing" => None,
                    "poor" => Some(9),
                    _ => Some(10),
                })
            },
        )
        .unwrap();
    assert_eq!(winner, Some(&bids[7]));
    assert_eq!(
        trace,
        [
            "visit seller",
            "visit other",
            "visit below",
            "visit missing",
            "read missing",
            "visit poor",
            "read poor",
            "visit lower",
            "read lower",
            "visit later",
            "read later",
            "visit winner",
            "read winner",
            "visit tied",
            "read tied",
        ]
    );
}

#[test]
fn late_charge_or_balance_failure_never_returns_an_earlier_winner() {
    let bids = [bid("first", 1, 30), bid("next", 2, 10), bid("last", 3, 40)];
    for fail_visit in [true, false] {
        let mut reads = 0;
        let result = listing().matching_bid(
            &bids,
            &mut reads,
            |_, row| match row.order_id {
                1 => Ok(()),
                2 if fail_visit => Err("charge"),
                2 => Ok(()),
                _ => panic!("visited past the first error"),
            },
            |reads, bidder, _| {
                *reads += 1;
                if bidder == "first" {
                    Ok(Some(10))
                } else {
                    Err("balance")
                }
            },
        );
        assert_eq!(result, Err(if fail_visit { "charge" } else { "balance" }));
        assert_eq!(reads, if fail_visit { 1 } else { 2 });
    }
}
