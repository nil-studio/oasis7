use super::*;
use crate::domains::decision_guest;
use oasis7_wasm_abi::{ModuleCallRequest, ModuleEmit, ModuleSandbox};
use oasis7_wasm_executor::WasmExecutor;
use serde_json::json;
use std::sync::OnceLock;

struct Stocks {
    present: bool,
    leased: bool,
    electricity: i64,
    data: i64,
    fail: usize,
    reads: Vec<&'static str>,
}

impl Stocks {
    fn new(electricity: i64, data: i64) -> Self {
        Self {
            present: true,
            leased: false,
            electricity,
            data,
            fail: 0,
            reads: vec![],
        }
    }

    fn visit(&mut self, name: &'static str) -> Result<(), usize> {
        self.reads.push(name);
        if self.reads.len() == self.fail {
            return Err(self.fail);
        }
        Ok(())
    }
}

impl Reads for Stocks {
    type Error = usize;

    fn collector(&mut self) -> Result<bool, usize> {
        self.visit("collector")?;
        Ok(self.present)
    }

    fn unbuilt_lease(&mut self) -> Result<bool, usize> {
        self.visit("lease")?;
        Ok(self.leased)
    }

    fn electricity(&mut self) -> Result<i64, usize> {
        self.visit("power")?;
        Ok(self.electricity)
    }

    fn data(&mut self) -> Result<i64, usize> {
        self.visit("data")?;
        Ok(self.data)
    }
}

fn invoke<D: SystemDecision>(vm: &mut (WasmExecutor, ModuleCallRequest), row: D) -> D::Output {
    let (executor, req) = vm;
    assert_eq!(req.module_id, D::MODULE);
    assert_eq!(row.time(), 37);
    req.input = decision_guest::encode(req, D::VERSION, D::ORIGIN, row.time(), &row.input());
    row.accept(&executor.call(req).unwrap()).unwrap()
}

fn walk(
    vm: &mut (WasmExecutor, ModuleCallRequest),
    stocks: &mut Stocks,
    cost: i64,
    amount: i64,
) -> Result<Result<Settlement, Rejection>, usize> {
    let mut row = Admission::start(37, cost, amount);
    for _ in 0..4 {
        let next = match invoke(vm, row) {
            Ok(next) => next,
            Err(e) => return Ok(Err(e)),
        };
        match next.read(stocks)? {
            Step::Admit(admission) => row = admission,
            Step::Settle(pair) => return Ok(Ok(pair)),
        }
    }
    panic!("collection did not terminate")
}

static ADMISSION: OnceLock<ModuleCallRequest> = OnceLock::new();

#[test]
fn paid_read_errors_and_denials_stop_the_guest_walk() {
    let Some(mut vm) = decision_guest::guest(Admission::MODULE, &ADMISSION) else {
        return;
    };
    let order = ["collector", "lease", "power", "data"];
    for fail in 1..=4 {
        let mut stocks = Stocks::new(2, 7);
        stocks.fail = fail;
        assert_eq!(walk(&mut vm, &mut stocks, 2, 3).unwrap_err(), fail);
        assert_eq!(stocks.reads, order[..fail]);
    }
    let insufficient = Rejection::Insufficient {
        requested: 3,
        available: 2,
    };
    for (present, leased, cost, amount, reads, reason) in [
        (false, true, 0, -1, 1, Rejection::Missing),
        (true, true, 0, -1, 1, Rejection::Amount(0)),
        (true, true, 2, -1, 1, Rejection::Amount(-1)),
        (true, true, 2, 3, 2, Rejection::Escrow),
        (true, false, 3, 4, 3, insufficient),
    ] {
        let mut stocks = Stocks::new(2, i64::MAX);
        stocks.present = present;
        stocks.leased = leased;
        let result = walk(&mut vm, &mut stocks, cost, amount).unwrap();
        assert_eq!(result.unwrap_err(), reason);
        assert_eq!(stocks.reads, order[..reads]);
    }
}

#[test]
fn bound_collection_guests_match_shared_stock_oracle() {
    static SETTLEMENT: OnceLock<ModuleCallRequest> = OnceLock::new();
    let Some(mut admission) = decision_guest::guest(Admission::MODULE, &ADMISSION) else {
        return;
    };
    let Some(mut settlement) = decision_guest::guest(Settlement::MODULE, &SETTLEMENT) else {
        return;
    };
    let mut count = 0;
    for electricity in [2, 9, i64::MAX] {
        for data in [i64::MIN, -3, -2, 0, i64::MAX - 3, i64::MAX] {
            for amount in [1, 3, i64::MAX] {
                let mut stocks = Stocks::new(electricity, data);
                let pair = walk(&mut admission, &mut stocks, 2, amount)
                    .unwrap()
                    .unwrap();
                let actual = invoke(&mut settlement, pair);
                let before = CollectionBalances { electricity, data };
                assert_eq!(actual, before.settle(2, amount));
                assert_eq!(stocks.reads, ["collector", "lease", "power", "data"]);
                count += 1;
            }
        }
    }
    assert_eq!(count, 54);
}

fn output(kind: &str, payload: serde_json::Value) -> ModuleOutput {
    ModuleOutput {
        output_bytes: 1,
        new_state: None,
        effects: vec![],
        tick_lifecycle: None,
        emits: vec![ModuleEmit {
            kind: kind.into(),
            payload,
        }],
    }
}

#[test]
fn an_invalid_debit_cannot_be_skipped_to_read_or_deny_the_credit() {
    let found = || Admission {
        prefix: Prefix::Collector(true),
        ..Admission::start(37, 0, -1)
    };
    let name = "data.collection.decision.v1";
    let read = output(name, json!({"kind":"read_lease"}));
    assert!(found().accept(&read).is_none());
    let invalid = |amount: i64| output(name, json!({"kind":"invalid_amount","amount":amount}));
    assert!(found().accept(&invalid(-1)).is_none());
    let error = found().accept(&invalid(0)).unwrap().unwrap_err();
    assert_eq!(error, Rejection::Amount(0));
}

#[test]
fn malformed_or_unbound_outputs_cannot_advance_or_publish_one_stock() {
    let name = "data.collection.decision.v1";
    let start = || Admission::start(37, 2, 3);
    for kind in ["collect", "read_lease", "invalid_prefix", "agent_not_found"] {
        assert!(
            start()
                .accept(&output(name, json!({"kind":kind})))
                .is_none()
        );
    }
    let mut duplicate = output(name, json!({"kind":"read_collector"}));
    duplicate.emits.push(duplicate.emits[0].clone());
    assert!(start().accept(&duplicate).is_none());
    let pair = || Settlement {
        now: 37,
        before: CollectionBalances {
            electricity: 4,
            data: 7,
        },
        cost: 2,
        amount: 3,
    };
    let kind = "data.collection_settlement.decision.v1";
    for invalid in [
        json!({"kind":"settled","electricity":2}),
        json!({"kind":"settled","electricity":3,"data":10}),
        json!({"kind":"settled","electricity":2,"data":9}),
        json!({"kind":"settled","electricity":2,"data":10,"extra":0}),
        json!({"kind":"data_overflow","current":7,"delta":3}),
        json!({"kind":"negative_data_credit","amount":-1}),
    ] {
        assert!(pair().accept(&output(kind, invalid)).is_none());
    }
    let mut ok = output(kind, json!({"kind":"settled","electricity":2,"data":10}));
    assert!(pair().accept(&ok).unwrap().is_ok());
    ok.new_state = Some(vec![]);
    assert!(pair().accept(&ok).is_none());
}
