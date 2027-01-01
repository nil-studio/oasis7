//! Run the real decision guest at both read points without activating it.
use super::super::super::build_factory::tests::with_frame;
use super::*;
use crate::domains::decision_guest;
use crate::domains::module_lifecycle::market_decision::{GuestRule, MODULE_ID, Probe, VERSION};
use crate::{AgentCell, World, agent_state::AgentState};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_wasm_abi::{ModuleCallRequest, ModuleOutput, ModuleSandbox};
use oasis7_wasm_executor::WasmExecutor;

const MAX: usize = 1 << 20;
const DATA: ResourceKind = ResourceKind::Data;

fn bid(id: &str, order_id: u64) -> Bid {
    Bid {
        order_id,
        bidder_agent_id: id.into(),
        price_kind: DATA,
        price_amount: 8,
        bid_at: 0,
    }
}

fn listing() -> Listing {
    Listing {
        order_id: 4,
        seller_agent_id: "seller".into(),
        price_kind: DATA,
        price_amount: 5,
        listed_at: 0,
    }
}

fn book() -> World {
    let mut source = World::new();
    let state = &mut source.state;
    state.resources.insert(DATA, 0);
    state
        .module_artifact_owners
        .insert("hash".into(), "seller".into());
    state
        .module_artifact_bids
        .insert("hash".into(), vec![bid("a", 3), bid("b", 1)]);
    state.next_module_market_sale_id = 42;
    for (id, amount) in [("seller", 2), ("a", 5), ("b", 8)] {
        let mut agent = AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0);
        agent.state.resources.set(DATA, amount).unwrap();
        state.agents.insert(id.into(), agent);
    }
    source
}

fn sale_event(id: &str, order: u64) -> DomainEvent {
    DomainEvent::ModuleArtifactSaleCompleted {
        buyer_agent_id: id.into(),
        seller_agent_id: "seller".into(),
        wasm_hash: "hash".into(),
        price_kind: DATA,
        price_amount: 5,
        sale_id: 42,
        listing_order_id: Some(4),
        bid_order_id: Some(order),
    }
}

struct Sandbox {
    executor: WasmExecutor,
    request: ModuleCallRequest,
    calls: usize,
}

impl Sandbox {
    fn load() -> Option<Self> {
        static REQUEST: std::sync::OnceLock<ModuleCallRequest> = std::sync::OnceLock::new();
        let (executor, request) = decision_guest::guest(MODULE_ID, &REQUEST)?;
        Some(Self {
            executor,
            request,
            calls: 0,
        })
    }

    fn call(&mut self, probe: &Probe) -> Result<ModuleOutput> {
        self.calls += 1;
        self.request.input = decision_guest::encode(&self.request, VERSION, "market", 1, probe);
        self.executor.call(&self.request).map_err(|_| invalid())
    }
}

#[test]
fn prepared_market_cancels_a_winner_and_commits_only_the_new_quote() {
    let Some(mut vm) = Sandbox::load() else {
        return;
    };
    let mut world = book();
    let state = &mut world.state;
    let frozen = state.clone();
    let event = DomainEvent::ModuleArtifactListed {
        seller_agent_id: "seller".into(),
        wasm_hash: "hash".into(),
        price_kind: DATA,
        price_amount: 5,
        order_id: 4,
        fee_kind: DATA,
        fee_amount: 2,
    };
    let mut batch = state.prepare_module_marketplace_event(&event, 1).unwrap();
    let mut rule = GuestRule {
        call: |vm: &mut Sandbox, probe: &Probe| vm.call(probe),
        invalid,
    };
    assert_eq!(batch.agents["seller"].state.resources.get(DATA), 0);
    let first = batch.matching_sale_with(state, &mut vm, &mut rule).unwrap();
    assert_eq!(first, Some(sale_event("b", 1)));
    assert_eq!(first, batch.matching_sale(state));
    assert_eq!(vm.calls, 4);
    let cancel = DomainEvent::ModuleArtifactBidCancelled {
        bidder_agent_id: "b".into(),
        wasm_hash: "hash".into(),
        order_id: 1,
        reason: "cancelled".into(),
    };
    batch.apply_event(state, &cancel, 1).unwrap();
    let quote = batch.matching_sale_with(state, &mut vm, &mut rule).unwrap();
    assert_eq!(quote, Some(sale_event("a", 3)));
    assert_eq!(quote, batch.matching_sale(state));
    assert_eq!(vm.calls, 6);
    batch.apply_event(state, &quote.unwrap(), 1).unwrap();
    assert!(*state == frozen);
    batch.install_infallible(state);
    assert_eq!(state.module_artifact_owners["hash"], "a");
    assert_eq!(state.next_module_market_sale_id, 43);
    assert_eq!(state.resources[&DATA], 2);
    for (id, expected) in [("seller", 5), ("a", 0), ("b", 8)] {
        assert_eq!(state.agents[id].state.resources.get(DATA), expected);
    }
}

fn remaining<C: FnMut() -> bool>(ctx: &ControlPageContext<'_, C>) -> (u64, u64) {
    let work = ctx.work.as_ref().unwrap();
    (work.visits_remaining, work.bytes_remaining)
}

#[test]
fn paged_market_selects_under_the_original_read_budget() {
    let Some(mut vm) = Sandbox::load() else {
        return;
    };
    let mut source = book();
    source
        .state
        .module_artifact_listings
        .insert("hash".into(), listing());
    with_frame(
        source,
        || false,
        |frame, memory| {
            let before = frame.prefix_state_root(MAX).unwrap();
            let baseline = memory.used();
            let stocks = Stocks::new();
            let chosen = frame
                .contribute(|ctx| {
                    let start = remaining(ctx);
                    let native = frame
                        .matching_market_sale("hash", &stocks, MAX, ctx, &mut NativeBidRule)?
                        .unwrap();
                    let mid = remaining(ctx);
                    assert_eq!(native.value(), &sale_event("b", 1));
                    drop(native);
                    let mut rule = GuestRule {
                        call: |_: &mut ControlPageContext<'_, _>, probe: &Probe| vm.call(probe),
                        invalid,
                    };
                    let result =
                        frame.matching_market_sale("hash", &stocks, MAX, ctx, &mut rule)?;
                    // Compare only the original control-page reads and event.
                    // These sandbox calls have their own separate fuel limit.
                    let end = remaining(ctx);
                    assert!(mid.0 < start.0 && mid.1 < start.1);
                    assert_eq!(start.0 - mid.0, mid.0 - end.0);
                    assert_eq!(start.1 - mid.1, mid.1 - end.1);
                    Ok::<_, PagedActionError>(result)
                })
                .unwrap()
                .unwrap();
            assert_eq!(chosen.value(), &sale_event("b", 1));
            assert_eq!(vm.calls, 4);
            drop(chosen);
            assert_eq!(memory.used(), baseline);
            assert_eq!(&*frame.prefix_state_root(MAX).unwrap(), &*before);
        },
    );
}

#[test]
fn interrupted_or_invalid_market_replies_cannot_expose_a_prefix() {
    let Some(mut vm) = Sandbox::load() else {
        return;
    };
    let rows = [bid("a", 3), bid("seller", 2), bid("b", 1)];
    for stop in 0..=5 {
        let mut trace = Vec::new();
        let mut rule = GuestRule {
            call: |_: &mut Vec<&str>, probe: &Probe| vm.call(probe),
            invalid,
        };
        let best = listing().matching_bid_with(
            &rows,
            &mut trace,
            |trace, _| {
                if trace.len() == stop {
                    return Err(invalid());
                }
                trace.push("visit");
                Ok(())
            },
            |trace, _, _| {
                if trace.len() == stop {
                    return Err(invalid());
                }
                trace.push("balance");
                Ok(Some(5))
            },
            &mut rule,
        );
        let expected = ["visit", "balance", "visit", "visit", "balance"];
        assert_eq!(trace, expected[..stop]);
        if stop < expected.len() {
            assert!(best.is_err());
        } else {
            assert_eq!(best.unwrap(), Some(&rows[2]));
        }
    }
    for bad in [
        serde_json::json!("need_balance"),
        serde_json::json!({"replace": {"price": 8}}),
        serde_json::json!({"replace": {"price": 5, "buyer": "b"}}),
        serde_json::json!("invalid"),
    ] {
        let mut calls = 0;
        let mut rule = GuestRule {
            call: |_: &mut (), probe: &Probe| {
                let mut out = vm.call(probe)?;
                calls += 1;
                if calls == 5 {
                    out.emits[0].payload = bad.clone();
                }
                Ok(out)
            },
            invalid,
        };
        let result = listing().matching_bid_with(
            &rows,
            &mut (),
            |_, _| Ok(()),
            |_, _, _| Ok(Some(5)),
            &mut rule,
        );
        assert!(result.is_err());
        assert_eq!(calls, 5);
    }
}

#[test]
fn missing_payer_and_unadmitted_legacy_orders_fail_closed() {
    let Some(mut vm) = Sandbox::load() else {
        return;
    };
    let mut forged = GuestRule {
        call: |_: &mut (), probe: &Probe| {
            let mut out = vm.call(probe)?;
            if out.emits[0].payload == "keep" {
                out.emits[0].payload = serde_json::json!({"replace": {"price": 5}});
            }
            Ok(out)
        },
        invalid,
    };
    let rows = [bid("absent", 1)];
    let result = listing().matching_bid_with(
        &rows,
        &mut (),
        |_, _| Ok(()),
        |_, _, _| Ok(None),
        &mut forged,
    );
    assert!(result.is_err());

    // #11608: a historical row can fail at a different point than today's
    // native admission. Never reinterpret an invalid guest reply as a skip.
    let mut rule = GuestRule {
        call: |vm: &mut Sandbox, probe: &Probe| vm.call(probe),
        invalid,
    };
    for (ask, offer, order) in [(0, 5, 1), (5, 0, 1), (5, 5, 0)] {
        let mut item = listing();
        item.price_amount = ask;
        let mut row = bid("a", order);
        row.price_amount = offer;
        let rows = [row];
        let result = item.matching_bid_with(
            &rows,
            &mut vm,
            |_, _| Ok(()),
            |_, _, _| unreachable!("invalid input must not request a balance"),
            &mut rule,
        );
        assert!(result.is_err());
    }
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[test]
fn paired_market_events_match_hot_and_paged_books_without_publishing() {
    use crate::domains::module_lifecycle::market_book_decision::{stage_event, test_port};

    let cancel = DomainEvent::ModuleArtifactBidCancelled {
        bidder_agent_id: "b".into(),
        wasm_hash: "hash".into(),
        order_id: 1,
        reason: "cancelled".into(),
    };
    for body in [cancel, sale_event("b", 1), sale_event("b", 0)] {
        let mut source = book();
        let order = match &body {
            DomainEvent::ModuleArtifactSaleCompleted {
                bid_order_id: Some(order),
                ..
            } => *order,
            _ => 1,
        };
        let rows = (0..35)
            .map(|index| match index {
                0 | 34 => bid("a", order),
                31 => bid("b", 3),
                _ => bid("b", order),
            })
            .collect();
        let state = &mut source.state;
        state
            .module_artifact_listings
            .insert("hash".into(), listing());
        state.module_artifact_bids.insert("hash".into(), rows);
        let frozen = state.clone();
        with_frame(
            source,
            || false,
            |frame, memory| {
                let now = frame.clock.time();
                let Some(mut port) = test_port(now) else {
                    return;
                };
                let root = frame.prefix_state_root(MAX).unwrap();
                let baseline = memory.used();
                let mut hot = frozen.clone();
                let batch = hot.prepare_module_marketplace_event(&body, now).unwrap();
                batch.install_infallible(&mut hot);

                // The independent oracle and scratch live in the test. Only
                // the native reconstruction uses the original control page.
                let input = Book {
                    listing: frozen.module_artifact_listings.get("hash").cloned(),
                    bids: frozen.module_artifact_bids.get("hash").cloned(),
                };
                let scratch = Vec::with_capacity(35);
                let edit = stage_event(&mut port, now, &body, "hash", input, scratch).unwrap();
                assert_eq!(edit.bids.as_ref().unwrap().len(), 3);
                let bids = hot.module_artifact_bids.get("hash");
                let listed = hot.module_artifact_listings.get("hash");
                assert_eq!(edit.bids.as_ref(), bids);
                assert_eq!(edit.listing.as_ref(), listed);
                frame
                    .contribute(|ctx| {
                        let (_, native, _) = frame.next_book(&body, "hash", MAX, ctx)?;
                        assert_eq!(native.value().listing, edit.listing);
                        assert_eq!(native.value().bids, edit.bids);
                        Ok::<_, PagedActionError>(())
                    })
                    .unwrap();
                assert_eq!(memory.used(), baseline);
                assert_eq!(&*frame.prefix_state_root(MAX).unwrap(), &*root);
            },
        );
    }
}
