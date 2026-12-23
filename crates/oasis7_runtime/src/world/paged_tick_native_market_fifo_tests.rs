use super::industry_fifo::compare;
use super::*;
const HASH: &str = "market-hash";
pub(super) fn fixture_market() -> World {
    let mut world = World::new();
    for id in ["seller", "buyer", "other"] {
        world.submit_action(Action::RegisterAgent {
            agent_id: id.into(),
            pos: GeoPos::new(0, 0, 0),
        });
    }
    world.step().unwrap();
    for id in ["seller", "buyer", "other"] {
        for kind in [ResourceKind::Electricity, ResourceKind::Data] {
            world.set_agent_resource_balance(id, kind, 100).unwrap();
        }
    }
    world
        .state
        .module_artifact_owners
        .insert(HASH.into(), "seller".into());
    world.module_artifacts.insert(HASH.into());
    world.state.materials.insert("legacy".into(), 7);
    world
}
fn listing(seller: &str, price_amount: i64) -> Action {
    Action::ListModuleArtifactForSale {
        seller_agent_id: seller.into(),
        wasm_hash: HASH.into(),
        price_kind: ResourceKind::Data,
        price_amount,
    }
}
fn bid(bidder: &str, price_amount: i64) -> Action {
    Action::PlaceModuleArtifactBid {
        bidder_agent_id: bidder.into(),
        wasm_hash: HASH.into(),
        price_kind: ResourceKind::Data,
        price_amount,
    }
}
fn cancel(bid_order_id: u64) -> Action {
    Action::CancelModuleArtifactBid {
        bidder_agent_id: "buyer".into(),
        wasm_hash: HASH.into(),
        bid_order_id,
    }
}
fn buy() -> Action {
    Action::BuyModuleArtifact {
        buyer_agent_id: "buyer".into(),
        wasm_hash: HASH.into(),
    }
}
#[test]
fn listing_matches_highest_then_earliest_bid_and_retains_unmatched_orders() {
    let mut world = fixture_market();
    let first = world.state.next_module_market_order_id.max(1);
    for action in [bid("buyer", 10), bid("other", 15), bid("buyer", 15)] {
        world.submit_action(action);
    }
    let last = world.submit_action(listing("seller", 9));
    compare(world, last, |prefix, events| {
        assert_eq!(prefix.state.module_artifact_owners[HASH], "other");
        assert_eq!(prefix.state.module_artifact_bids[HASH].len(), 2);
        assert!(!prefix.state.module_artifact_listings.contains_key(HASH));
        assert!(
            matches!(events.last().unwrap().body,WorldEventBody::Domain(DomainEvent::ModuleArtifactSaleCompleted{price_amount:9,bid_order_id:Some(order),..}) if order==first+1)
        );
    });
}
#[test]
fn bid_matches_listing_and_new_owner_can_relist_in_same_fifo() {
    let mut world = fixture_market();
    world.submit_action(listing("seller", 13));
    world.submit_action(bid("buyer", 16));
    world.submit_action(listing("seller", 5));
    let last = world.submit_action(listing("buyer", 6));
    compare(world, last, |prefix, events| {
        assert_eq!(prefix.state.module_artifact_owners[HASH], "buyer");
        assert_eq!(prefix.state.module_artifact_listings[HASH].price_amount, 6);
        assert!(events.iter().any(|e| matches!(
            e.body,
            WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
        )));
    });
}
#[test]
fn market_cancellation_delist_buy_and_retirement_use_current_rows() {
    let mut world = fixture_market();
    let order = world.state.next_module_market_order_id.max(1);
    for action in [
        bid("buyer", 10),
        cancel(order),
        cancel(order),
        listing("seller", 20),
        Action::DelistModuleArtifact {
            seller_agent_id: "seller".into(),
            wasm_hash: HASH.into(),
        },
        buy(),
        listing("seller", 21),
        buy(),
        bid("other", 4),
        Action::DestroyModuleArtifact {
            owner_agent_id: "buyer".into(),
            wasm_hash: HASH.into(),
            reason: "retire".into(),
        },
    ] {
        world.submit_action(action);
    }
    let last = world.submit_action(listing("buyer", 2));
    compare(world, last, |prefix, events| {
        assert!(!prefix.state.module_artifact_owners.contains_key(HASH));
        assert!(!prefix.state.module_artifact_bids.contains_key(HASH));
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(
                    e.body,
                    WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                ))
                .count(),
            3
        );
        assert!(events.iter().any(|e| matches!(
            e.body,
            WorldEventBody::Domain(DomainEvent::ModuleArtifactSaleCompleted {
                bid_order_id: None,
                ..
            })
        )));
    });
}

#[test]
fn retained_nonpositive_listing_aborts_direct_purchase_and_bid_match() {
    let base_source = fixture_market();
    for action in [buy(), bid("buyer", 5)] {
        let mut source = base_source.clone();
        source.state.module_artifact_listings.insert(
            HASH.into(),
            oasis7_world_state::state::ModuleArtifactListingState {
                order_id: 1,
                seller_agent_id: "seller".into(),
                price_kind: ResourceKind::Data,
                price_amount: 0,
                listed_at: 0,
            },
        );
        source.state.next_module_market_order_id = 2;
        source.submit_action(action);
        let mut hot = source.clone();
        assert!(
            matches!(hot.step_with_modules(&mut NoModule),Err(crate::WorldError::ResourceBalanceInvalid{reason}) if reason=="module artifact sale price must be > 0, got 0")
        );
        with_phase(source, no_stop, |phase, worker| {
            let control = phase.frame.control;
            assert!(phase.drain_native_fifo(worker, MAX).is_err());
            assert_aborted(control);
        });
    }
}
#[path = "paged_tick_native_artifact_fifo_tests.rs"]
mod artifact_fifo;
