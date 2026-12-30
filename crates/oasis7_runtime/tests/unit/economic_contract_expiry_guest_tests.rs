use super::*;
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_wasm_abi::{ModuleEffectIntent, ModuleEmit, ModuleTickLifecycleDirective};
use serde_json::json;

fn sample(status: EconomicContractStatus, stake: i64) -> EconomicContractState {
    EconomicContractState {
        contract_id: "deal".into(),
        creator_agent_id: "creator".into(),
        counterparty_agent_id: "partner".into(),
        fulfillment_kind: EconomicContractFulfillmentKind::AtomicExchange,
        settlement_kind: ResourceKind::Data,
        settlement_amount: 5,
        reputation_stake: stake,
        expires_at: 10,
        description: "sample".into(),
        status,
        accepted_at: (status == EconomicContractStatus::Accepted).then_some(3),
        settled_at: None,
        settlement_success: None,
        transfer_amount: 0,
        tax_amount: 0,
        settlement_notes: None,
    }
}

fn output() -> ModuleOutput {
    ModuleOutput {
        output_bytes: 1,
        new_state: None,
        effects: vec![],
        tick_lifecycle: None,
        emits: vec![ModuleEmit {
            kind: format!("{MODULE_ID}.decision.v1"),
            payload: json!({"kind": "skip"}),
        }],
    }
}

#[test]
fn malformed_private_messages_never_become_a_skip() {
    let row = sample(EconomicContractStatus::Accepted, 9);
    let read = |out: &ModuleOutput| Candidate::new(&row, 10).consume(out);
    assert!(read(&output()).unwrap().is_none());
    let mut out = output();
    out.emits.clear();
    assert!(read(&out).is_err());
    let mut out = output();
    out.emits.push(out.emits[0].clone());
    assert!(read(&out).is_err());
    let mut out = output();
    out.emits[0].kind = "other.decision.v1".into();
    assert!(read(&out).is_err());
    let mut out = output();
    out.effects.push(ModuleEffectIntent {
        kind: "unexpected".into(),
        params: json!({}),
        cap_ref: "unexpected".into(),
        cap_slot: None,
    });
    assert!(read(&out).is_err());
    let mut out = output();
    out.new_state = Some(vec![]);
    assert!(read(&out).is_err());
    let mut out = output();
    out.tick_lifecycle = Some(ModuleTickLifecycleDirective::Suspend);
    assert!(read(&out).is_err());
    let mut out = output();
    for payload in [
        json!({"kind": "skip", "contract_id": "other"}),
        json!({"kind": "expire"}),
        json!({"kind": "unknown"}),
    ] {
        out.emits[0].payload = payload;
        assert!(read(&out).is_err());
    }
}

#[test]
fn host_owns_identity_but_does_not_recompute_deltas() {
    let row = sample(EconomicContractStatus::Open, 17);
    let mut out = output();
    out.emits[0].payload = json!({
        "kind": "expire",
        "creator_reputation_delta": -3,
        "counterparty_reputation_delta": 0
    });
    let expiry = Candidate::new(&row, 10).consume(&out).unwrap().unwrap();
    let expected = DomainEvent::EconomicContractExpired {
        contract_id: row.contract_id.clone(),
        creator_agent_id: row.creator_agent_id.clone(),
        counterparty_agent_id: row.counterparty_agent_id.clone(),
        creator_reputation_delta: -3,
        counterparty_reputation_delta: 0,
    };
    assert_eq!(expiry.event(), expected);
}

#[cfg(feature = "wasmtime")]
pub(crate) mod sandbox {
    use super::*;
    use crate::domains::decision_guest;
    use oasis7_wasm_abi::{ModuleCallErrorCode, ModuleCallRequest, ModuleSandbox};
    use oasis7_wasm_executor::WasmExecutor;
    use oasis7_world_state::world::economic_contract_publication::AtomicContractExpiry;

    pub(crate) fn guest() -> Option<(WasmExecutor, ModuleCallRequest)> {
        static REQUEST: std::sync::OnceLock<ModuleCallRequest> = std::sync::OnceLock::new();
        decision_guest::guest(MODULE_ID, &REQUEST)
    }

    fn encode(request: &ModuleCallRequest, candidate: &Candidate<'_>, version: &str) -> Vec<u8> {
        decision_guest::encode(
            request,
            version,
            "contract-expiry",
            candidate.now,
            &candidate.input(),
        )
    }

    pub(crate) fn invoke(
        executor: &mut WasmExecutor,
        req: &mut ModuleCallRequest,
        candidate: &Candidate<'_>,
    ) -> Result<ModuleOutput, oasis7_wasm_abi::ModuleCallFailure> {
        req.input = encode(req, candidate, VERSION);
        executor.call(req)
    }

    #[test]
    fn expiry_wasm_matches_native_contract_rows_and_fails_closed() {
        use EconomicContractFulfillmentKind::{AtomicExchange, Service};
        use EconomicContractStatus::{Accepted, Expired, Open, Settled};

        let Some((mut executor, mut req)) = guest() else {
            return;
        };
        for status in [Open, Accepted, Settled, Expired] {
            for kind in [AtomicExchange, Service] {
                for stake in [i64::MIN, 0, 1, 5, i64::MAX] {
                    let mut row = sample(status, stake);
                    row.fulfillment_kind = kind;
                    for now in [9, 10, 11] {
                        let candidate = Candidate::new(&row, now);
                        let out = invoke(&mut executor, &mut req, &candidate).unwrap();
                        let actual = candidate.consume(&out).unwrap().map(Expiry::event);
                        let native = AtomicContractExpiry::due_at(&row, now);
                        assert_eq!(actual, native.map(AtomicContractExpiry::event));
                    }
                }
            }
        }
        let row = sample(Accepted, 5);
        let candidate = Candidate::new(&row, 10);
        req.input = encode(&req, &candidate, "other");
        let fault = executor.call(&req).unwrap_err();
        assert_eq!(fault.code, ModuleCallErrorCode::Trap);
        req.input = encode(&req, &candidate, VERSION);
        let out = executor.call(&req).unwrap();
        req.limits.max_output_bytes = out.output_bytes - 1;
        req.input = encode(&req, &candidate, VERSION);
        let fault = executor.call(&req).unwrap_err();
        assert_eq!(fault.code, ModuleCallErrorCode::OutputTooLarge);
        req.limits.max_output_bytes = 4096;
        req.limits.max_gas = 100;
        req.input = encode(&req, &candidate, VERSION);
        let fault = executor.call(&req).unwrap_err();
        assert_eq!(fault.code, ModuleCallErrorCode::OutOfFuel);
    }
}
