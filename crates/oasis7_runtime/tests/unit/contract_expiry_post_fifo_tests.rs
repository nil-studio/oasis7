//! Compare private decisions at the end of the ordinary action queue.
//! Only private test frames publish the candidate batch.
use super::super::super::build_factory::tests::with_frame;
use super::super::tests::{CREATOR, PEER, accept, open, settle, world};
use super::*;
use crate::domains::decision_guest;
use crate::domains::institutions::economic_contract_expiry::{
    Candidate, Expiry, VERSION,
    tests::sandbox::{guest, invoke},
};
use crate::world::capability_authorization_command_stage::{
    PaidRawModuleOutcome, run_ordinary_raw_call,
};
use crate::world::gameplay_loop::contract_candidate::Source;
use crate::world::paged_actions::tests::Pages;
use crate::{EconomicContractFulfillmentKind, WorldError, WorldEventBody};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{
    ModuleCallErrorCode, ModuleCallRequest,
    module_raw_output::{ModuleSandboxRawOutputV1, validate_module_output_limits_v1},
};
use oasis7_wasm_executor::{WasmExecutor, bounded_worker::WorkerExecutionErrorV1};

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
    exercise(Tail::Trap, false);
}

#[test]
fn guest_expiries_publish_and_replay_after_a_failed_scan() {
    exercise(Tail::Guest, false);
    exercise(Tail::Native, false);
}

enum Tail {
    Trap,
    Guest,
    Native,
}

fn replay_tail(mut replay: crate::World, published: &crate::World) {
    let start = replay.journal.events.len();
    let suffix = &published.journal.events[start..];
    assert_eq!(suffix.len(), 2);
    replay.journal.events.extend_from_slice(suffix);
    replay.replay_from(start).unwrap();
    assert_eq!(replay.journal.events, published.journal.events);
    assert_eq!(replay.next_event_id, published.next_event_id);
    assert_eq!(replay.next_event_id_era, published.next_event_id_era);
    assert_eq!(
        replay.state.economic_contracts,
        published.state.economic_contracts
    );
    assert_eq!(
        replay.state.reputation_scores,
        published.state.reputation_scores
    );
    assert_eq!(
        replay.current_state_root_hash().unwrap(),
        published.current_state_root_hash().unwrap()
    );
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[test]
fn sealed_worker_expiries_publish_and_replay_after_a_failed_scan() {
    exercise(Tail::Guest, true);
}

fn expiry_frame(
    source: crate::World,
    sealed: bool,
    cancelled: fn() -> bool,
    run: impl FnOnce(
        &mut TickFrame<'_, '_, '_, '_, Pages, Pages, Box<dyn FnMut() -> bool>>,
        &MemoryBudget,
        Option<&std::fs::File>,
    ),
) {
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    if sealed {
        use super::super::super::build_factory::tests::with_live_owner_frame;
        use super::super::super::rule_plan::tests::bootstrap_paged_owner;
        use crate::world::paged_actions::raw_command_worker_tests::{binary, install};

        // A standalone raw worker owns its own sealed image, pages and pool.
        // No governed plan, shared distfs setup or heavy plan fixture lock.
        let (source_file, length) = binary();
        let memory = MemoryBudget::new(length.checked_add(700 << 20).unwrap(), 0).unwrap();
        let worker = install(source_file, length, &memory);
        let baseline = memory.used();
        {
            let (owner, _pages) = bootstrap_paged_owner(source, &memory);
            with_live_owner_frame(owner, cancelled, |f, m| run(f, m, Some(&worker.file)));
        }
        assert_eq!(memory.used(), baseline);
        drop(worker);
        assert_eq!(memory.used(), 0);
        return;
    }
    assert!(!sealed);
    with_frame(source, cancelled, |f, m| run(f, m, None));
}

fn exercise(tail: Tail, sealed: bool) {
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
    expiry_frame(
        source,
        sealed,
        || false,
        |frame, memory, file| {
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

            let events = hot.prepared_economic_contract_expiry_events_for_test(now);
            assert_eq!(events.len(), 2);
            for (event, expected_id) in events.iter().zip(["a.due", "z.due"]) {
                let DomainEvent::EconomicContractExpired { contract_id, .. } = event else {
                    unreachable!()
                };
                assert_eq!(contract_id, expected_id);
            }

            let baseline = memory.used();
            // The in-process cases already check both selectors.
            // For the sealed case compare the paid results directly to Hot.
            if !sealed {
                let mut calls = 0;
                let selected = hot
                    .select_contract_expiries(|row| {
                        calls += 1;
                        decide(&mut executor, &mut req, row, now)
                    })
                    .unwrap();
                assert_eq!(calls, 4);
                assert_eq!(selected, events);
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
            }

            // Never call a provider inside frame.contribute: the raw callback
            // itself charges and decodes through this frame's indexed control.
            let fuel = req.limits.max_gas;
            // A sealed call starts a fresh process. Run the failure and
            // the complete retry without a redundant four-process warmup.
            let scans = [(None, false), (Some(2), false), (None, true)];
            for (cut, retry) in scans.into_iter().skip(usize::from(sealed)) {
                let mut attempts = 0;
                let mut selected = 0;
                #[cfg(all(
                    target_os = "linux",
                    any(target_arch = "x86_64", target_arch = "aarch64")
                ))]
                let stop = std::sync::atomic::AtomicBool::new(false);
                #[cfg(all(
                    target_os = "linux",
                    any(target_arch = "x86_64", target_arch = "aarch64")
                ))]
                let mut total = oasis7_wasm_orchestrator::LogicalUsage::default();
                #[cfg(all(
                    target_os = "linux",
                    any(target_arch = "x86_64", target_arch = "aarch64")
                ))]
                let mut batch = file.map(|_| {
                    use crate::world::paid_rule_budget_scope::decision_batch::Batch;
                    use oasis7_wasm_orchestrator::{LogicalBudgetArithmetic, LogicalUsage};

                    let ledger = LogicalBudgetArithmetic::new(LogicalUsage {
                        calls: 4,
                        fuel: fuel * 4,
                        input_bytes: 4 << 20,
                        request_bytes: 8 << 20,
                        output_bytes: req.limits.max_output_bytes * 4,
                        ..Default::default()
                    });
                    let cancelled = Batch::new(frame.control, &stop, ledger).unwrap();
                    stop.store(true, std::sync::atomic::Ordering::Release);
                    assert!(cancelled.finish().is_err());
                    stop.store(false, std::sync::atomic::Ordering::Release);
                    Batch::new(frame.control, &stop, ledger).unwrap()
                });
                let mut reader = &*frame;
                let scan = frame.contracts.select_due(MAX, &mut reader, |row, _| {
                    attempts += 1;
                    let candidate = Candidate::new(row, now);
                    req.limits.max_gas = if cut == Some(attempts) { 100 } else { fuel };
                    if !sealed {
                        req.input = decision_guest::encode(
                            &req,
                            VERSION,
                            "contract-expiry",
                            now,
                            &candidate.input(),
                        );
                    }
                    let used = memory.used();
                    let outcome = match file {
                        #[cfg(all(
                            target_os = "linux",
                            any(target_arch = "x86_64", target_arch = "aarch64")
                        ))]
                        Some(file) => {
                            use super::super::super::rule_plan::tests::raw_worker;
                            use crate::world::paid_rule_budget_scope::decision_batch::Failure;

                            let mut worker = raw_worker(file, &stop);
                            worker.limits.max_request_bytes = 2 << 20;
                            worker.limits.wall_time_ms = 30_000;
                            // An independent wire oracle only. The dispatched
                            // input is prepared inside the paid batch.
                            let expected = decision_guest::encode(
                                &req,
                                VERSION,
                                "contract-expiry",
                                now,
                                &candidate.input(),
                            );
                            let expected_size = expected.len() as u64;
                            drop(expected);
                            let result = batch.as_mut().unwrap().call(
                                &req,
                                candidate,
                                worker,
                                oasis7_wasm_abi::CanonicalCborWorkV1 {
                                    visits_remaining: 64_000_000,
                                    bytes_remaining: 64 << 20,
                                    max_depth: 32,
                                    max_map_keys: 256,
                                    max_key_bytes: 256,
                                },
                            );
                            let (decision, usage) = match result {
                                Ok(delivery) => delivery,
                                Err(Failure::Vm(failure)) => {
                                    assert_eq!(cut, Some(attempts));
                                    let code = &failure.failure().code;
                                    assert_eq!(code, &ModuleCallErrorCode::OutOfFuel);
                                    drop(failure);
                                    assert_eq!(memory.used(), used);
                                    return Err(invalid());
                                }
                                Err(other) => panic!("decision batch failed: {other:?}"),
                            };
                            assert_eq!(memory.used(), used);
                            assert_eq!(usage.calls, 1);
                            assert!(req.input.is_empty());
                            assert_eq!(usage.input_bytes, expected_size);
                            assert!((1..fuel).contains(&usage.fuel));
                            assert!(usage.output_bytes > 0);
                            assert!(usage.request_bytes > req.wasm_bytes.len() as u64);
                            total.calls += 1;
                            total.fuel += usage.fuel;
                            total.input_bytes += usage.input_bytes;
                            total.request_bytes += usage.request_bytes;
                            total.output_bytes += usage.output_bytes;
                            selected += usize::from(decision.is_some());
                            return Ok(decision);
                        }
                        #[cfg(not(all(
                            target_os = "linux",
                            any(target_arch = "x86_64", target_arch = "aarch64")
                        )))]
                        Some(_) => unreachable!(),
                        None => run_ordinary_raw_call(
                            frame.control,
                            &req,
                            MAX,
                            &mut |sink, poll, work| {
                                assert!(!poll());
                                assert!(work(1, req.input.len() as u64));
                                executor
                                    .call_to(&req, sink)
                                    .map_err(WorkerExecutionErrorV1::Vm)
                            },
                        ),
                    }
                    .unwrap();
                    assert!(memory.used() > used);
                    match outcome {
                        PaidRawModuleOutcome::Output(output) => {
                            validate_module_output_limits_v1(&req, output.output()).unwrap();
                            let decision = candidate.consume(output.output()).unwrap();
                            selected += usize::from(decision.is_some());
                            drop(output);
                            assert_eq!(memory.used(), used);
                            Ok(decision)
                        }
                        PaidRawModuleOutcome::Vm(failure) => {
                            assert_eq!(cut, Some(attempts));
                            assert_eq!(failure.failure().code, ModuleCallErrorCode::OutOfFuel);
                            drop(failure);
                            assert_eq!(memory.used(), used);
                            Err(invalid())
                        }
                    }
                });
                #[cfg(all(
                    target_os = "linux",
                    any(target_arch = "x86_64", target_arch = "aarch64")
                ))]
                if let Some(batch) = batch {
                    if cut.is_some() {
                        assert_eq!(total.calls, 1);
                        assert!(batch.finish().is_err());
                    } else {
                        let settled = batch.finish().unwrap();
                        assert_eq!(total.calls, 4);
                        assert_eq!(settled.used(), total);
                        assert_eq!(settled.outstanding(), Default::default());
                    }
                }
                if cut.is_some() {
                    assert!(scan.is_err());
                    assert_eq!((attempts, selected), (2, 1));
                } else {
                    let due = scan.unwrap();
                    assert_eq!((attempts, selected), (4, 2));
                    assert_eq!(due.len(), events.len());
                    for (item, expected) in due.iter().zip(&events) {
                        assert_eq!(&*item.event, expected);
                    }
                    if retry && !matches!(tail, Tail::Trap) {
                        // The FIFO helpers install row overlays without appending
                        // action receipts. Compare only the newly published tail.
                        let snapshot = hot.clone();
                        let start = hot.journal.events.len();
                        let stage = frame.commands.stage.as_ref().unwrap();
                        let offset = stage.private_event_count();
                        if sealed {
                            // Independent native Hot oracle for the six worker calls.
                            for event in &events {
                                let body = WorldEventBody::Domain(event.clone());
                                hot.append_event(body, None).unwrap();
                            }
                        } else {
                            let source = HotGuest {
                                executor: &mut executor,
                                request: &mut req,
                                calls: 0,
                            };
                            let emitted = hot.stage_contract_expiries(source).unwrap();
                            assert_eq!(emitted, hot.journal.events[start..]);
                        }
                        match tail {
                            Tail::Guest => frame.publish_selected_expiries(now, MAX, due).unwrap(),
                            Tail::Native => {
                                drop(due);
                                frame.publish_expiries(MAX).unwrap();
                            }
                            Tail::Trap => unreachable!(),
                        }
                        let stage = frame.commands.stage.as_ref().unwrap();
                        let published = stage.indexed_lifecycle_fields_for_test().2;
                        assert_eq!(&published[offset..], &hot.journal.events[start..]);
                        assert_eq!(
                            &*frame.prefix_state_root(MAX).unwrap(),
                            &hot.current_state_root_hash().unwrap()
                        );
                        replay_tail(snapshot, &hot);
                        return;
                    }
                }
                assert_eq!(memory.used(), baseline);
                assert_eq!(&*frame.prefix_state_root(MAX).unwrap(), &*before);
            }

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

type HotResult<T> = std::result::Result<T, WorldError>;

struct HotGuest<'a> {
    executor: &'a mut WasmExecutor,
    request: &'a mut ModuleCallRequest,
    calls: usize,
}

impl Source for HotGuest<'_> {
    fn decide<'a>(&mut self, row: Candidate<'a>) -> HotResult<Option<Expiry<'a>>> {
        self.calls += 1;
        let result = invoke(self.executor, self.request, &row);
        let output = result.map_err(|_| WorldError::JournalMismatch)?;
        row.consume(&output)
            .map_err(|_| WorldError::JournalMismatch)
    }

    fn finish(self) -> HotResult<()> {
        assert_eq!(self.calls, 4);
        Ok(())
    }
}

// A deliberately different private result distinguishes direct consumption
// from re-running the native selector or copying the other engine's events.
struct Probe {
    calls: usize,
    fail_on: Option<usize>,
    close: bool,
}

impl Source for Probe {
    fn decide<'a>(&mut self, row: Candidate<'a>) -> HotResult<Option<Expiry<'a>>> {
        self.calls += 1;
        if self.fail_on == Some(self.calls) {
            return Err(WorldError::JournalMismatch);
        }
        let output = oasis7_wasm_abi::ModuleOutput {
            output_bytes: 1,
            new_state: None,
            effects: vec![],
            tick_lifecycle: None,
            emits: vec![oasis7_wasm_abi::ModuleEmit {
                kind: "economic.contract_expiry.decision.v1".into(),
                payload: serde_json::json!({
                    "kind": "expire",
                    "creator_reputation_delta": -7,
                    "counterparty_reputation_delta": -9
                }),
            }],
        };
        row.consume(&output)
            .map_err(|_| WorldError::JournalMismatch)
    }

    fn finish(self) -> HotResult<()> {
        assert!(self.fail_on.is_none());
        if self.close {
            Ok(())
        } else {
            Err(WorldError::JournalMismatch)
        }
    }
}

#[test]
fn hot_delivery_closes_before_writes_and_replays_only_the_selected_deltas() {
    let mut hot = world(ResourceKind::Electricity);
    hot.chain_resource_manifest.world_id = "economic-world".into();
    hot.chain_resource_manifest.chain_id = "economic-chain".into();
    hot.chain_resource_manifest.genesis_ref = Some("a".repeat(64));
    hot.state.time = 1;
    let probe = |fail_on, close| Probe {
        calls: 0,
        fail_on,
        close,
    };
    assert!(hot.stage_contract_expiries(probe(None, false)).is_err());
    for id in ["z.future", "a.future"] {
        let mut row = contract(id);
        row.expires_at = 10;
        hot.state.economic_contracts.insert(id.into(), row);
    }
    let before = hot.clone();
    let start = hot.journal.events.len();
    let native = hot.prepared_economic_contract_expiry_events_for_test(1);
    assert!(native.is_empty());
    for source in [probe(Some(2), true), probe(None, false)] {
        assert!(hot.stage_contract_expiries(source).is_err());
        assert_eq!(hot.journal.events, before.journal.events);
        assert_eq!(hot.next_event_id, before.next_event_id);
        assert_eq!(
            hot.current_state_root_hash().unwrap(),
            before.current_state_root_hash().unwrap()
        );
    }
    let emitted = hot.stage_contract_expiries(probe(None, true)).unwrap();
    assert_eq!(emitted.len(), 2);
    assert_eq!(emitted, hot.journal.events[start..]);
    assert_eq!(hot.state.reputation_scores[CREATOR], -14);
    assert_eq!(hot.state.reputation_scores[PEER], -18);
    replay_tail(before, &hot);
}
