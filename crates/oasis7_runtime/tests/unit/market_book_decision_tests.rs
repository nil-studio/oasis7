use super::*;
use crate::domains::decision_guest;
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_wasm_abi::{ModuleCallRequest, ModuleSandbox};
use oasis7_wasm_executor::WasmExecutor;
use serde_json::json;
use std::sync::OnceLock;

type Guest = (WasmExecutor, ModuleCallRequest);

struct Pair {
    now: u64,
    order: Guest,
    book: Guest,
    calls: usize,
    stop: usize,
    replace: Option<(usize, Value)>,
}

impl Pair {
    fn new() -> Option<Self> {
        static ORDER: OnceLock<ModuleCallRequest> = OnceLock::new();
        static BOOK: OnceLock<ModuleCallRequest> = OnceLock::new();
        let modules = [(Row::MODULE, &ORDER), (Edit::MODULE, &BOOK)];
        let [order, book] = decision_guest::guests(modules)?;
        Some(Self {
            now: 9,
            order,
            book,
            calls: 0,
            stop: 0,
            replace: None,
        })
    }

    fn cancel(&mut self, rows: Option<Vec<Bid>>) -> Result<Staged, Failure<usize>> {
        let scratch = Vec::with_capacity(rows.as_ref().map_or(0, Vec::len));
        self.calls = 0;
        stage(self, 9, cancel(), rows, scratch)
    }
}

pub(crate) fn test_port(now: u64) -> Option<impl Port<Error = usize>> {
    let mut pair = Pair::new()?;
    pair.now = now;
    Some(pair)
}

impl Port for Pair {
    type Error = usize;

    fn call<D: SystemDecision>(&mut self, row: &D) -> Result<ModuleOutput, usize> {
        self.calls += 1;
        if self.calls == self.stop {
            return Err(self.calls);
        }
        let (vm, req) = if D::MODULE == Row::MODULE {
            &mut self.order
        } else {
            &mut self.book
        };
        assert_eq!(req.module_id, D::MODULE);
        assert_eq!(row.time(), self.now);
        req.input = decision_guest::encode(req, D::VERSION, D::ORIGIN, row.time(), &row.input());
        let mut out = vm.call(req).unwrap();
        if let Some((at, value)) = &self.replace
            && *at == self.calls
        {
            out.emits[0].payload = value.clone();
        }
        Ok(out)
    }
}

fn cancel() -> Event<'static> {
    Event::Cancel {
        bidder: "buyer",
        order: 7,
    }
}

fn bid(actor: &str, order_id: u64, index: u64) -> Bid {
    Bid {
        order_id,
        bidder_agent_id: actor.into(),
        price_kind: ResourceKind::Data,
        price_amount: 10,
        bid_at: index,
    }
}

fn crossing() -> Vec<Bid> {
    (0..35)
        .map(|i| match i {
            0 | 33 => bid("other", 7, i),
            31 => bid("buyer", 8, i),
            _ => bid("buyer", 7, i),
        })
        .collect()
}

#[test]
fn market_pair_keeps_survivor_order_and_applies_all_pages_at_completion() {
    let Some(mut pair) = Pair::new() else {
        return;
    };
    let mut expected = crossing();
    expected.retain(|bid| !(bid.order_id == 7 && bid.bidder_agent_id == "buyer"));
    for event in [
        cancel(),
        Event::MatchedSale {
            buyer: "buyer",
            bid_order: 7,
        },
    ] {
        let sale = matches!(event, Event::MatchedSale { .. });
        pair.calls = 0;
        let rows = Some(crossing());
        let staged = stage(&mut pair, 9, event, rows, Vec::with_capacity(35)).unwrap();
        assert_eq!(pair.calls, 39);
        assert_eq!(staged.clear_listing, sale);
        assert_eq!(staged.bids.as_ref().unwrap(), &expected);
    }

    let mut rows = vec![bid("buyer", 7, 1); 33];
    let staged = pair.cancel(Some(rows.clone())).unwrap();
    assert!(staged.bids.is_none());
    rows[32] = bid("other", 7, 2);
    let staged = pair.cancel(Some(rows)).unwrap();
    assert_eq!(staged.bids.unwrap(), vec![bid("other", 7, 2)]);

    let event = Event::MatchedSale {
        buyer: "buyer",
        bid_order: 0,
    };
    let rows = Some(vec![bid("buyer", 0, 0)]);
    let sale = stage(&mut pair, 9, event, rows, Vec::with_capacity(1)).unwrap();
    assert!(sale.clear_listing && sale.bids.is_none());
}

#[test]
fn market_pair_rejects_incomplete_or_unbound_book_edits_before_install() {
    let Some(mut pair) = Pair::new() else {
        return;
    };
    let before = crossing();
    let result = stage(&mut pair, 9, cancel(), Some(before.clone()), Vec::new());
    assert_eq!(result.unwrap_err(), Failure::Capacity);
    assert_eq!(pair.calls, 0);
    assert_eq!(pair.cancel(None).unwrap_err(), Failure::MissingBook);
    assert_eq!(pair.cancel(Some(vec![])).unwrap_err(), Failure::NoMatch);
    let miss = vec![bid("other", 7, 0)];
    assert_eq!(pair.cancel(Some(miss)).unwrap_err(), Failure::NoMatch);

    for at in [1, 2, 3, 35, 36, 39] {
        pair.stop = at;
        let err = pair.cancel(Some(before.clone())).unwrap_err();
        assert_eq!(err, Failure::Call(at));
        assert_eq!(pair.calls, at);
    }
    pair.stop = 0;
    let wrong_party = json!({"kind":"inspect","target":{"party":"buyer","order":7}});
    let array_target = json!({"kind":"inspect","target":["bidder",7]});
    let array_cursor = json!({
        "kind":"continue","cursor":[{"party":"bidder","order":7},35,0,0],"remove":[]
    });
    let nested = json!({
        "kind":"continue","remove":[],
        "cursor":{"target":["bidder",7],"length":35,"next":0,"removed":0}
    });
    let stale = json!({"kind":"continue","cursor":{},"remove":[]});
    let relative = json!({
        "kind":"complete","listing":"keep","bids":"retain_survivors","remove":[0,2]
    });
    for (at, forged) in [
        (1, wrong_party),
        (1, array_target),
        (2, array_cursor),
        (2, nested),
        (3, json!({"kind":"cancel"})),
        (4, json!({"kind":"cancel","extra":0})),
        (4, json!({"kind":"next_bid"})),
        (35, stale),
        (38, json!({"kind":"next_bid"})),
        (39, relative),
    ] {
        pair.replace = Some((at, forged));
        let err = pair.cancel(Some(before.clone())).unwrap_err();
        assert_eq!(err, Failure::Invalid);
        assert_eq!(pair.calls, at);
    }
    pair.replace = None;
    assert_eq!(before, crossing());
    assert_eq!(pair.cancel(Some(before)).unwrap().bids.unwrap().len(), 3);
}

#[test]
fn market_event_rejects_wrong_artifact_or_unmatched_sale_before_calling() {
    struct Never;
    impl Port for Never {
        type Error = ();

        fn call<D: SystemDecision>(&mut self, _: &D) -> Result<ModuleOutput, ()> {
            panic!("unbound market event")
        }
    }

    let sale = |bid_order_id| DomainEvent::ModuleArtifactSaleCompleted {
        buyer_agent_id: "buyer".into(),
        seller_agent_id: "seller".into(),
        wasm_hash: "hash".into(),
        price_kind: ResourceKind::Data,
        price_amount: 5,
        sale_id: 42,
        listing_order_id: Some(4),
        bid_order_id,
    };
    for (key, body) in [("other", sale(Some(7))), ("hash", sale(None))] {
        let input = Book {
            bids: Some(crossing()),
            listing: None,
        };
        let scratch = Vec::with_capacity(35);
        let result = stage_event(&mut Never, 9, &body, key, input, scratch);
        assert!(matches!(result, Err(Failure::Invalid)));
    }
}
