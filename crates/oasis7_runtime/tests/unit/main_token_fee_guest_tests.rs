use super::*;
use crate::domains::decision_guest;
use oasis7_wasm_abi::{ModuleCallErrorCode, ModuleCallRequest, ModuleEmit, ModuleSandbox};
use serde_json::json;

fn request() -> FeeRequest {
    FeeRequest {
        now: 9,
        base_fee: 12,
        priority_tip: Some(2),
        max_fee: Some(14),
        gas_base_fee_burn_bps: 5000,
    }
}

fn preview() -> ModuleOutput {
    ModuleOutput {
        output_bytes: 1,
        new_state: None,
        effects: vec![],
        tick_lifecycle: None,
        emits: vec![ModuleEmit {
            kind: "currency.tx_fee.decision.v1".into(),
            payload: json!({
                "kind": "quoted",
                "required_fee": "14",
                "base_fee": "12",
                "priority_tip": "2",
                "burn_amount": "1",
                "treasury_amount": "13"
            }),
        }],
    }
}

#[test]
fn consume_the_private_split_without_native_repricing() {
    // Deliberately different from the native 50% split.
    let event = request().accept(&preview()).unwrap().unwrap();
    assert_eq!(event.fee_paid, Some(14));
    assert_eq!(event.fee_burned, Some(1));
    assert_eq!(event.fee_treasury, Some(13));
}

#[test]
fn reject_unbound_or_nonconserving_private_quotes() {
    for limit in [None, Some(0), Some(13)] {
        let mut row = request();
        row.max_fee = limit;
        assert_eq!(row.accept(&preview()), None);
    }
    for (key, value) in [
        ("priority_tip", "3"),
        ("base_fee", "11"),
        ("burn_amount", "01"),
        ("burn_amount", "+1"),
        ("required_fee", "15"),
        ("treasury_amount", "14"),
        ("treasury_amount", "340282366920938463463374607431768211455"),
        ("unexpected", "0"),
    ] {
        let mut out = preview();
        out.emits[0].payload[key] = json!(value);
        assert_eq!(request().accept(&out), None);
    }
    let mut out = preview();
    out.emits[0].payload["burn_amount"] = json!("13");
    out.emits[0].payload["treasury_amount"] = json!("1");
    assert_eq!(request().accept(&out), None);
}

#[test]
fn malformed_response_is_not_a_business_denial() {
    for payload in [
        json!({"kind":"overflow","extra":1}),
        json!({"kind":"invalid_amount"}),
        json!({"kind":"quoted"}),
    ] {
        let mut out = preview();
        out.emits[0].payload = payload;
        assert_eq!(request().accept(&out), None);
    }
    let mut out = preview();
    out.effects.push(oasis7_wasm_abi::ModuleEffectIntent {
        kind: "unexpected".into(),
        params: json!({}),
        cap_ref: "unexpected".into(),
        cap_slot: None,
    });
    assert_eq!(request().accept(&out), None);
    let mut out = preview();
    out.tick_lifecycle = Some(oasis7_wasm_abi::ModuleTickLifecycleDirective::Suspend);
    assert_eq!(request().accept(&out), None);
    let mut out = preview();
    out.new_state = Some(vec![]);
    assert_eq!(request().accept(&out), None);
    let mut out = preview();
    out.emits[0].kind = "other.decision.v1".into();
    assert_eq!(request().accept(&out), None);
    let mut out = preview();
    out.emits.push(out.emits[0].clone());
    assert_eq!(request().accept(&out), None);
    out.emits.clear();
    assert_eq!(request().accept(&out), None);
}

fn oracle(row: FeeRequest) -> Result<FeeEvent, Denied> {
    let q = oasis7_world_state::quote_main_token_tx_fee(
        row.base_fee,
        row.priority_tip,
        row.max_fee,
        row.gas_base_fee_burn_bps,
    )
    .map_err(|s| {
        if s.starts_with("main token transaction fee overflow:") {
            Denied::Overflow
        } else if s.starts_with("main token max_fee is required") {
            Denied::MissingLimit
        } else if s.starts_with("main token max_fee below required_fee:") {
            Denied::BelowRequired
        } else if s == "main token max_fee must be > 0 when specified" {
            Denied::ZeroLimit
        } else if s.starts_with("main token gas_base_fee_burn_bps must be") {
            Denied::InvalidRate
        } else {
            panic!("unknown protocol denial: {s}")
        }
    })?;
    Ok(if q.required_fee > 0 {
        FeeEvent {
            fee_paid: Some(q.required_fee),
            fee_burned: Some(q.burn_amount),
            fee_treasury: Some(q.treasury_amount),
        }
    } else {
        FeeEvent {
            fee_paid: None,
            fee_burned: None,
            fee_treasury: None,
        }
    })
}

fn encode(req: &ModuleCallRequest, row: FeeRequest, version: &str) -> Vec<u8> {
    decision_guest::encode(req, version, FeeRequest::ORIGIN, row.time(), &row.input())
}

#[test]
fn protocol_fee_wasm_matches_native_quote_and_event_fields() {
    static REQUEST: std::sync::OnceLock<ModuleCallRequest> = std::sync::OnceLock::new();
    let Some((mut executor, mut req)) = decision_guest::guest(FeeRequest::MODULE, &REQUEST) else {
        return;
    };
    let mut count = 0;
    for base_fee in [0, 1, 10_003, 1 << 64, u128::MAX - 1, u128::MAX] {
        for priority_tip in [None, Some(0), Some(1), Some(u128::MAX)] {
            for max_fee in [None, Some(0), Some(1), Some(10_003), Some(u128::MAX)] {
                for gas_base_fee_burn_bps in [0, 1, 5000, 9999, 10_000, 10_001] {
                    let row = FeeRequest {
                        now: 42,
                        base_fee,
                        priority_tip,
                        max_fee,
                        gas_base_fee_burn_bps,
                    };
                    req.input = encode(&req, row, FeeRequest::VERSION);
                    let out = executor.call(&req).unwrap();
                    assert_eq!(row.accept(&out).unwrap(), oracle(row));
                    count += 1;
                }
            }
        }
    }
    assert_eq!(count, 720);
    req.input = encode(&req, request(), "wrong");
    let error = executor.call(&req).unwrap_err();
    assert_eq!(error.code, ModuleCallErrorCode::Trap);
    req.limits.max_gas = 100;
    req.input = encode(&req, request(), FeeRequest::VERSION);
    let error = executor.call(&req).unwrap_err();
    assert_eq!(error.code, ModuleCallErrorCode::OutOfFuel);
}
