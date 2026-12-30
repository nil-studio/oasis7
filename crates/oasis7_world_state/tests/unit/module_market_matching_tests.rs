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

#[path = "market_wasm_matching_vectors.rs"]
mod vectors;

#[test]
fn market_vectors_match_native_selection_and_every_interrupted_prefix() {
    use vectors::Access;
    let item = Listing {
        price_amount: vectors::ASK,
        seller_agent_id: vectors::SELLER.into(),
        ..listing()
    };
    let mut books = 0;
    for book in vectors::books() {
        books += 1;
        let bids = book.rows.map(|row| Bid {
            price_kind: if row.same_currency {
                item.price_kind
            } else {
                ResourceKind::Electricity
            },
            ..bid(row.bidder, row.order, row.offer)
        });
        for budget in 0..=book.accesses.len() {
            // One unit per callback here locates each failure cut. The host
            // remains responsible for its physical and logical charges.
            let mut consumed = 0;
            let charge = |used: &mut usize, access| {
                assert_eq!(book.accesses[*used], access, "{:?}", book.rows);
                if *used == budget {
                    return Err(access);
                }
                *used += 1;
                Ok(())
            };
            let chosen = item.matching_bid(
                &bids,
                &mut consumed,
                |used, row| charge(used, Access::Visit(row.order_id)),
                |used, bidder, kind| {
                    assert_eq!(kind, item.price_kind);
                    let Access::Balance(expected) = book.accesses[*used] else {
                        panic!("unexpected balance read for {bidder}");
                    };
                    assert_eq!(bidder, expected);
                    charge(used, Access::Balance(expected))?;
                    Ok(vectors::balance(bidder))
                },
            );
            assert_eq!(consumed, budget);
            if budget == book.accesses.len() {
                assert_eq!(
                    chosen.unwrap().map(|row| row.order_id),
                    book.winner,
                    "{:?}",
                    book.rows
                );
            } else {
                assert_eq!(chosen.unwrap_err(), book.accesses[budget]);
            }
        }
    }
    assert_eq!(books, 729);
}

// Selection alone cannot settle a trade. The host binds the offer to the
// still-live listing and owner, checks funds and installs both legs together.
#[test]
fn market_prepared_quote_respects_fee_cancellation_and_atomic_install() {
    use super::{AgentCell, DomainEvent, WorldState};
    use crate::agent_state::AgentState;
    use oasis7_agent_api::world_action::GeoPos;

    let kind = ResourceKind::Data;
    let mut state = WorldState::default();
    state.resources.insert(kind, 0);
    state
        .module_artifact_owners
        .insert("hash".into(), "seller".into());
    state
        .module_artifact_bids
        .insert("hash".into(), vec![bid("a", 3, 8), bid("b", 1, 8)]);
    state.next_module_market_sale_id = 42;
    for (id, available) in [("seller", 2), ("a", 5), ("b", 8)] {
        let mut agent = AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0);
        agent.state.resources.set(kind, available).unwrap();
        state.agents.insert(id.into(), agent);
    }
    let frozen = state.clone();
    let listing_event = |fee_amount| DomainEvent::ModuleArtifactListed {
        seller_agent_id: "seller".into(),
        wasm_hash: "hash".into(),
        price_kind: kind,
        price_amount: vectors::ASK,
        order_id: 4,
        fee_kind: kind,
        fee_amount,
    };
    assert!(
        state
            .prepare_module_marketplace_event(&listing_event(3), 1)
            .is_err()
    );
    assert!(state == frozen);
    let mut batch = state
        .prepare_module_marketplace_event(&listing_event(2), 1)
        .unwrap();
    assert_eq!(batch.agents["seller"].state.resources.get(kind), 0);
    assert_eq!(batch.resources[&kind], 2);
    let sale = |buyer: &str, order| DomainEvent::ModuleArtifactSaleCompleted {
        buyer_agent_id: buyer.into(),
        seller_agent_id: "seller".into(),
        wasm_hash: "hash".into(),
        price_kind: kind,
        price_amount: vectors::ASK,
        sale_id: 42,
        listing_order_id: Some(4),
        bid_order_id: Some(order),
    };
    let stale = sale("b", 1);
    assert_eq!(batch.matching_sale(&state), Some(stale.clone()));
    let cancel = DomainEvent::ModuleArtifactBidCancelled {
        bidder_agent_id: "b".into(),
        wasm_hash: "hash".into(),
        order_id: 1,
        reason: "cancelled".into(),
    };
    batch.apply_event(&state, &cancel, 1).unwrap();
    let current = sale("a", 3);
    assert_eq!(batch.matching_sale(&state), Some(current.clone()));
    assert!(state == frozen);

    // A stale sale can fail after candidate debits. Discard that candidate;
    // reconstruct the successful path from the unmodified predecessor.
    assert!(batch.apply_event(&state, &stale, 1).is_err());
    drop(batch);
    assert!(state == frozen);
    let mut retry = state
        .prepare_module_marketplace_event(&listing_event(2), 1)
        .unwrap();
    retry.apply_event(&state, &cancel, 1).unwrap();
    assert_eq!(retry.matching_sale(&state), Some(current.clone()));
    retry.apply_event(&state, &current, 1).unwrap();
    assert!(state == frozen);
    retry.install_infallible(&mut state);
    assert_eq!(state.module_artifact_owners["hash"], "a");
    assert!(!state.module_artifact_listings.contains_key("hash"));
    assert!(!state.module_artifact_bids.contains_key("hash"));
    assert_eq!(state.next_module_market_sale_id, 43);
    assert_eq!(state.resources[&kind], 2);
    for (id, expected) in [("seller", 5), ("a", 0), ("b", 8)] {
        assert_eq!(state.agents[id].state.resources.get(kind), expected);
    }
    let committed = state.clone();
    assert!(state.prepare_module_marketplace_event(&current, 2).is_err());
    assert!(state == committed);
}
