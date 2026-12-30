//! Compare private decisions at the end of the ordinary action queue.
//! No registry changes and no publication from the candidate scan.
use super::super::super::build_factory::tests::with_frame;
use super::super::tests::{CREATOR, PEER, accept, open, settle, world};
use super::*;
use crate::domains::institutions::economic_contract_expiry::{
    Candidate, Expiry,
    tests::sandbox::{guest, invoke},
};
use crate::{EconomicContractFulfillmentKind, WorldEventBody};
use oasis7_wasm_abi::ModuleCallRequest;
use oasis7_wasm_executor::WasmExecutor;

const MAX: usize = 1 << 20;

fn decide<'a>(
    executor: &mut WasmExecutor,
    req: &mut ModuleCallRequest,
    row: &'a EconomicContractState,
    now: u64,
) -> Result<Option<Expiry<'a>>> {
    let candidate = Candidate::new(row, now);
    let output = invoke(executor, req, &candidate).map_err(|_| invalid())?;
    candidate.consume(&output).map_err(|_| invalid())
}

fn contract(id: &str) -> EconomicContractState {
    EconomicContractState {
        contract_id: id.into(),
        creator_agent_id: CREATOR.into(),
        counterparty_agent_id: PEER.into(),
        fulfillment_kind: EconomicContractFulfillmentKind::AtomicExchange,
        settlement_kind: ResourceKind::Electricity,
        settlement_amount: 20,
        reputation_stake: 5,
        expires_at: 1,
        description: "delivery".into(),
        status: EconomicContractStatus::Open,
        accepted_at: None,
        settled_at: None,
        settlement_success: None,
        transfer_amount: 0,
        tax_amount: 0,
        settlement_notes: None,
    }
}

#[test]
fn guest_sees_settled_and_new_rows_before_expiry_on_both_paths() {
    let Some((mut executor, mut req)) = guest() else {
        return;
    };
    let mut source = world(ResourceKind::Electricity);
    source.chain_resource_manifest.world_id = "economic-world".into();
    source.chain_resource_manifest.chain_id = "economic-chain".into();
    source.chain_resource_manifest.genesis_ref = Some("a".repeat(64));
    source.state.gameplay_policy.max_open_contracts_per_agent = 8;
    source.state.resources.insert(ResourceKind::Electricity, 11);
    for id in ["a.due", "contract.fixture", "z.due"] {
        source
            .state
            .economic_contracts
            .insert(id.into(), contract(id));
    }
    let mut fresh = open(ResourceKind::Electricity);
    let Action::OpenEconomicContract { contract_id, .. } = &mut fresh else {
        unreachable!()
    };
    *contract_id = "b.future".into();
    for action in [accept(), settle(), fresh] {
        source.submit_action(action);
    }
    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, memory| {
            let now = frame.clock.time();
            assert_eq!(now, 1);
            hot.state.time = now;
            for index in 0..3 {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let expected = hot.action_to_event(&front.original).unwrap();
                let event = if index == 1 {
                    frame.contribute_contract_settlement(&front, &[], MAX, |_, _| Ok(true))
                } else {
                    frame.contribute_contract_open_or_accept(&front, MAX, |_, _| Ok(true))
                }
                .unwrap()
                .unwrap();
                assert_eq!(expected, WorldEventBody::Domain(event.value().clone()));
                hot.state.apply_domain_event(event.value(), now).unwrap();
            }
            let before = frame.prefix_state_root(MAX).unwrap();
            assert_eq!(&*before, &hot.current_state_root_hash().unwrap());
            let contracts = &hot.state.economic_contracts;
            assert_eq!(contracts.len(), 4);
            let settled = &contracts["contract.fixture"];
            assert_eq!(settled.status, EconomicContractStatus::Settled);
            assert_eq!(settled.expires_at, now);
            assert!(contracts["b.future"].expires_at > now);

            let mut calls = 0;
            let events = hot
                .select_contract_expiries(|row| {
                    calls += 1;
                    decide(&mut executor, &mut req, row, now)
                })
                .unwrap();
            assert_eq!(calls, 4);
            assert_eq!(events.len(), 2);
            let native = hot.prepared_economic_contract_expiry_events_for_test(now);
            assert_eq!(events, native);
            for (event, expected_id) in events.iter().zip(["a.due", "z.due"]) {
                let DomainEvent::EconomicContractExpired { contract_id, .. } = event else {
                    unreachable!()
                };
                assert_eq!(contract_id, expected_id);
            }

            let baseline = memory.used();
            let mut seen = std::collections::BTreeSet::new();
            let staged = frame
                .contribute(|ctx| {
                    frame.contracts.select_due(MAX, ctx, |row, _| {
                        assert_eq!(row, &contracts[&row.contract_id]);
                        assert!(seen.insert(row.contract_id.clone()));
                        decide(&mut executor, &mut req, row, now)
                    })
                })
                .unwrap();
            assert_eq!(seen.len(), 4);
            assert_eq!(staged.len(), events.len());
            for (due, expected) in staged.iter().zip(&events) {
                assert_eq!(&*due.event, expected);
            }
            drop(staged);
            assert_eq!(memory.used(), baseline);
            assert_eq!(&*frame.prefix_state_root(MAX).unwrap(), &*before);

            // Trap after one selected event. No partial vector may escape.
            let mut attempted = 0;
            let failed = frame.contribute(|ctx| {
                frame.contracts.select_due(MAX, ctx, |row, _| {
                    attempted += 1;
                    if attempted == 2 {
                        req.limits.max_gas = 100;
                        let candidate = Candidate::new(row, now);
                        let fault = invoke(&mut executor, &mut req, &candidate).unwrap_err();
                        assert_eq!(fault.code, oasis7_wasm_abi::ModuleCallErrorCode::OutOfFuel);
                        return Err(invalid());
                    }
                    decide(&mut executor, &mut req, row, now)
                })
            });
            assert!(failed.is_err());
            assert_eq!(attempted, 2);
            assert_eq!(memory.used(), baseline);
        },
    );
}
