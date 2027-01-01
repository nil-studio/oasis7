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
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    let fixture = sealed.then(|| {
        use crate::world::paid_rule_budget_scope::decision_batch::release::tests::install;
        install::<Candidate<'_>>(&mut source, &mut req)
    });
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

            #[cfg(all(
                target_os = "linux",
                any(target_arch = "x86_64", target_arch = "aarch64")
            ))]
            if let Some(file) = file {
                let fixture = fixture.as_ref().unwrap();
                exercise_sealed(frame, memory, file, fixture, req, hot, events);
                return;
            }
            assert!(file.is_none());
            let fuel = req.limits.max_gas;
            let scans = [(None, false), (Some(2), false), (None, true)];
            for (cut, retry) in scans {
                let mut attempts = 0;
                let mut selected = 0;
                let mut reader = &*frame;
                let scan = frame.contracts.select_due(MAX, &mut reader, |row, _| {
                    attempts += 1;
                    let candidate = Candidate::new(row, now);
                    req.limits.max_gas = if cut == Some(attempts) { 100 } else { fuel };
                    req.input = decision_guest::encode(
                        &req,
                        VERSION,
                        "contract-expiry",
                        now,
                        &candidate.input(),
                    );
                    let used = memory.used();
                    let outcome =
                        run_ordinary_raw_call(frame.control, &req, MAX, &mut |sink, poll, work| {
                            assert!(!poll());
                            assert!(work(1, req.input.len() as u64));
                            executor
                                .call_to(&req, sink)
                                .map_err(WorkerExecutionErrorV1::Vm)
                        })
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
                        let source = HotGuest {
                            executor: &mut executor,
                            request: &mut req,
                            calls: 0,
                        };
                        let emitted = hot.stage_contract_expiries(source).unwrap();
                        assert_eq!(emitted, hot.journal.events[start..]);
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

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[test]
fn decision_batch_reopens_on_the_current_overlay_before_any_row() {
    use super::super::super::rule_plan::tests::raw_worker;
    use crate::world::paid_rule_budget_scope::PaidRuleBudgetError;
    use crate::world::paid_rule_budget_scope::decision_batch::{
        Batch, Failure,
        history::tests::{COMMIT_BYTES, commit_bound, fixture as evidence, fork},
        release::tests::{install, template},
    };
    use oasis7_wasm_orchestrator::{LogicalBudgetArithmetic, LogicalUsage};
    use std::sync::atomic::AtomicBool;

    type Row = Candidate<'static>;
    let mut source = world(ResourceKind::Electricity);
    source.chain_resource_manifest.world_id = "economic-world".into();
    source.chain_resource_manifest.chain_id = "economic-chain".into();
    source.chain_resource_manifest.genesis_ref = Some("a".repeat(64));
    let mut req = template::<Row>();
    let fixture = install::<Row>(&mut source, &mut req);
    let pin = fixture.pin::<Row>(req.wasm_bytes.len());
    let release = fixture.release();
    let stop = AtomicBool::new(false);
    expiry_frame(
        source,
        true,
        || false,
        |frame, memory, file| {
            let control = frame.control;
            for version in [Some(VERSION), None, Some("stale"), Some(VERSION)] {
                control
                    .with_io(|tx, _, _, ctx| {
                        tx.contribute(|_| {
                            frame
                                .modules
                                .contribute_active(pin.module, version, MAX, ctx)
                        })
                    })
                    .unwrap();
                let baseline = memory.used();
                let ledger = LogicalBudgetArithmetic::new(LogicalUsage::default());
                let current = frame.decision_source();
                let opened = Batch::new::<Row>(current, &stop, ledger, pin, release, &req);
                if version == Some(VERSION) {
                    let receipt = opened.unwrap().finish().unwrap();
                    assert_eq!(receipt.used(), LogicalUsage::default());
                } else {
                    assert!(matches!(opened, Err(Failure::Invalid)));
                    drop(opened);
                }
                assert_eq!(memory.used(), baseline);
            }

            // Once the correct version is back, even an empty selection must
            // settle. Cancel after scanning and retry on the very same frame.
            let before = frame.prefix_state_root(MAX).unwrap();
            let baseline = memory.used();
            let stale = paid::Delivery {
                evidence: fork(evidence(&fixture, MAX)),
                request: &req,
                worker: raw_worker(file.unwrap(), &stop),
            };
            let ledger = LogicalBudgetArithmetic::new(LogicalUsage::default());
            let mut probe = PaidProbe::new(memory, None, &req);
            let result = frame.stage_paid_expiries(MAX, ledger, stale, &mut probe);
            let denied = matches!(result, Err(paid::Error::Decision(Failure::Invalid)));
            assert!(denied);
            assert_eq!(probe.attempts, 0);
            assert_eq!(memory.used(), baseline);
            assert_eq!(&*frame.prefix_state_root(MAX).unwrap(), &*before);
            for cancel in [true, false] {
                stop.store(false, std::sync::atomic::Ordering::Release);
                let delivery = paid::Delivery {
                    evidence: evidence(&fixture, MAX),
                    request: &req,
                    worker: raw_worker(file.unwrap(), &stop),
                };
                let ledger = LogicalBudgetArithmetic::new(commit_bound());
                let mut probe = PaidProbe::new(memory, None, &req);
                probe.cancel_before_finish = cancel;
                let result = frame.stage_paid_expiries(MAX, ledger, delivery, &mut probe);
                assert_eq!(probe.attempts, 0);
                if cancel {
                    let expected = oasis7_wasm_orchestrator::PortError::Cancelled;
                    assert!(matches!(
                        result,
                        Err(paid::Error::Decision(Failure::Budget(
                            PaidRuleBudgetError::Logical(code)
                        ))) if code == expected
                    ));
                } else {
                    let settled = result.unwrap();
                    assert!(settled.uses_budget(memory));
                    assert_eq!(settled.reserved_bytes(), COMMIT_BYTES);
                    assert_eq!(memory.used(), baseline + COMMIT_BYTES);
                    assert_eq!(settled.used(), LogicalUsage::default());
                    assert_eq!(settled.outstanding(), commit_bound());
                }
                assert_eq!(memory.used(), baseline);
                assert_eq!(&*frame.prefix_state_root(MAX).unwrap(), &*before);
            }

            // An empty candidate still crosses the publication boundary.
            // Unlike the pre-finish stop above, this invalidates both owners.
            let delivery = paid::Delivery {
                evidence: evidence(&fixture, MAX),
                request: &req,
                worker: raw_worker(file.unwrap(), &stop),
            };
            let ledger = LogicalBudgetArithmetic::new(commit_bound());
            let mut probe = PaidProbe::new(memory, None, &req);
            probe.cancel_after_publication = true;
            let result = frame.stage_paid_expiries(MAX, ledger, delivery, &mut probe);
            let expected = oasis7_wasm_orchestrator::PortError::Cancelled;
            assert!(matches!(
                result,
                Err(paid::Error::AfterPublication(Failure::Budget(
                    PaidRuleBudgetError::Logical(code)
                ))) if code == expected
            ));
            drop(result);
            assert_eq!(probe.attempts, 0);
            assert_eq!(memory.used(), baseline);
            stop.store(false, std::sync::atomic::Ordering::Release);
            control.with_io(|tx, _, _, ctx| {
                use oasis7_world_state::control_page_cbor::ControlPageError;
                assert!(ctx.is_poisoned());
                let retry = tx.contribute(|_| Ok::<_, ControlPageError>(()));
                assert!(retry.is_err());
            });
        },
    );
}

type HotResult<T> = std::result::Result<T, WorldError>;

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub(in super::super::super) struct PaidProbe<'a> {
    memory: &'a MemoryBudget,
    pub(super) cancel_before_finish: bool,
    pub(super) cancel_after_publication: bool,
    cut: Option<usize>,
    attempts: usize,
    selected: usize,
    used: usize,
    encoded: u64,
    fuel: u64,
    wasm_bytes: u64,
    total: oasis7_wasm_orchestrator::LogicalUsage,
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
impl<'a> PaidProbe<'a> {
    fn new(memory: &'a MemoryBudget, cut: Option<usize>, req: &ModuleCallRequest) -> Self {
        Self {
            memory,
            cancel_before_finish: false,
            cancel_after_publication: false,
            cut,
            attempts: 0,
            selected: 0,
            used: 0,
            encoded: 0,
            fuel: req.limits.max_gas,
            wasm_bytes: req.wasm_bytes.len() as u64,
            total: Default::default(),
        }
    }

    pub(super) fn before(
        &mut self,
        req: &ModuleCallRequest,
        now: u64,
        candidate: &Candidate<'_>,
    ) -> u64 {
        self.attempts += 1;
        self.used = self.memory.used();
        assert!(req.input.is_empty());
        let cap = if self.cut == Some(self.attempts) {
            100
        } else {
            self.fuel
        };
        // Independent wire oracle. Never supply a decision or change the row.
        let mut oracle = req.clone();
        oracle.limits.max_gas = cap;
        self.encoded =
            decision_guest::encode(&oracle, VERSION, "contract-expiry", now, &candidate.input())
                .len() as u64;
        cap
    }

    pub(super) fn delivered(
        &mut self,
        usage: oasis7_wasm_orchestrator::LogicalUsage,
        selected: bool,
    ) {
        assert_eq!(self.memory.used(), self.used);
        assert_eq!(usage.calls, 1);
        assert_eq!(usage.input_bytes, self.encoded);
        assert!((1..self.fuel).contains(&usage.fuel));
        assert!(usage.output_bytes > 0);
        assert!(usage.request_bytes > self.wasm_bytes);
        self.total.calls += 1;
        self.total.fuel += usage.fuel;
        self.total.input_bytes += usage.input_bytes;
        self.total.request_bytes += usage.request_bytes;
        self.total.output_bytes += usage.output_bytes;
        self.selected += usize::from(selected);
    }
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn exercise_sealed(
    frame: &mut TickFrame<'_, '_, '_, '_, Pages, Pages, Box<dyn FnMut() -> bool>>,
    memory: &MemoryBudget,
    file: &std::fs::File,
    fixture: &crate::world::paid_rule_budget_scope::decision_batch::release::tests::Fixture,
    req: ModuleCallRequest,
    mut hot: crate::World,
    events: Vec<DomainEvent>,
) {
    use super::super::super::rule_plan::tests::raw_worker;
    use crate::world::paid_rule_budget_scope::decision_batch::history::tests::{
        COMMIT_BYTES, commit_bound, fixture as evidence,
    };
    use crate::world::paid_rule_budget_scope::decision_batch::{Batch, Failure};
    use oasis7_wasm_orchestrator::{LogicalBudgetArithmetic, LogicalUsage};
    use std::sync::atomic::{AtomicBool, Ordering};

    let before = frame.prefix_state_root(MAX).unwrap();
    let baseline = memory.used();
    let stage = frame.commands.stage.as_ref().unwrap();
    let offset = stage.private_event_count();
    let fuel = req.limits.max_gas;
    let admission = fixture.pin::<Candidate<'_>>(MAX);
    // Two calls through the fuel fault and four on the same-frame retry.
    for cut in [Some(2), None] {
        let stop = AtomicBool::new(false);
        let ledger = LogicalBudgetArithmetic::new(LogicalUsage {
            calls: 4 + commit_bound().calls,
            fuel: fuel * 4,
            input_bytes: 4 << 20,
            request_bytes: 8 << 20,
            output_bytes: req.limits.max_output_bytes * 4,
            ..commit_bound()
        });
        let release = fixture.release();
        let current = &*frame;
        let open = || {
            let source = current.decision_source();
            Batch::new::<Candidate<'_>>(source, &stop, ledger, admission, release, &req)
        };
        let cancelled = open().unwrap();
        stop.store(true, Ordering::Release);
        assert!(cancelled.finish().is_err());
        stop.store(false, Ordering::Release);
        let mut worker = raw_worker(file, &stop);
        worker.limits.max_request_bytes = 2 << 20;
        worker.limits.wall_time_ms = 30_000;
        let delivery = paid::Delivery {
            evidence: evidence(fixture, MAX),
            request: &req,
            worker,
        };
        let mut probe = PaidProbe::new(memory, cut, &req);
        let result = frame.stage_paid_expiries(MAX, ledger, delivery, &mut probe);
        let PaidProbe {
            attempts,
            selected,
            total,
            ..
        } = probe;
        if cut.is_some() {
            match result {
                Err(paid::Error::Decision(Failure::Vm(failure))) => {
                    let code = &failure.failure().code;
                    assert_eq!(code, &ModuleCallErrorCode::OutOfFuel);
                }
                Err(error) => panic!("expected paid fuel failure: {error:?}"),
                Ok(_) => panic!("expected paid fuel failure"),
            }
            assert_eq!((attempts, selected, total.calls), (2, 1, 1));
            assert_eq!(memory.used(), baseline);
            let stage = frame.commands.stage.as_ref().unwrap();
            assert_eq!(stage.private_event_count(), offset);
            assert_eq!(&*frame.prefix_state_root(MAX).unwrap(), &*before);
        } else {
            let settled = result.unwrap();
            assert_eq!((attempts, selected, total.calls), (4, 2, 4));
            assert!(settled.uses_budget(memory));
            assert_eq!(settled.reserved_bytes(), COMMIT_BYTES);
            assert_eq!(settled.used(), total);
            assert_eq!(settled.outstanding(), commit_bound());
        }
    }

    // Independent Hot oracle. No Paged output is copied into Hot.
    let snapshot = hot.clone();
    let start = hot.journal.events.len();
    for event in events {
        hot.append_event(WorldEventBody::Domain(event), None)
            .unwrap();
    }
    let stage = frame.commands.stage.as_ref().unwrap();
    let published = stage.indexed_lifecycle_fields_for_test().2;
    assert_eq!(&published[offset..], &hot.journal.events[start..]);
    assert_eq!(
        &*frame.prefix_state_root(MAX).unwrap(),
        &hot.current_state_root_hash().unwrap()
    );
    replay_tail(snapshot, &hot);
}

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

#[test]
fn paged_delivery_settles_even_empty_scans_and_preserves_private_deltas() {
    for empty in [true, false] {
        let mut source = world(ResourceKind::Electricity);
        source.chain_resource_manifest.world_id = "economic-world".into();
        source.chain_resource_manifest.chain_id = "economic-chain".into();
        source.chain_resource_manifest.genesis_ref = Some("a".repeat(64));
        if !empty {
            for id in ["z.future", "a.future"] {
                let mut row = contract(id);
                row.expires_at = 10;
                source.state.economic_contracts.insert(id.into(), row);
            }
        }
        let mut hot = source.clone();
        expiry_frame(
            source,
            false,
            || false,
            |frame, memory, _| {
                hot.state.time = frame.clock.time();
                let before = frame.prefix_state_root(MAX).unwrap();
                let baseline = memory.used();
                let stage = frame.commands.stage.as_ref().unwrap();
                let offset = stage.private_event_count();
                let expected = if empty { 0 } else { 2 };
                for close in [false, true] {
                    let mut finished = false;
                    let probe = Probe {
                        calls: 0,
                        fail_on: None,
                        close,
                    };
                    let result = frame.stage_contract_expiries(
                        MAX,
                        probe,
                        |source, row| source.decide(row).map_err(|_| invalid()),
                        |source| {
                            finished = true;
                            assert_eq!(source.calls, expected);
                            source.finish().map_err(|_| invalid())
                        },
                    );
                    assert!(finished);
                    if !close {
                        assert!(result.is_err());
                        assert_eq!(memory.used(), baseline);
                        let stage = frame.commands.stage.as_ref().unwrap();
                        assert_eq!(stage.private_event_count(), offset);
                        assert_eq!(&*frame.prefix_state_root(MAX).unwrap(), &*before);
                    } else {
                        result.unwrap();
                    }
                }
                let snapshot = hot.clone();
                let emitted = hot
                    .stage_contract_expiries(Probe {
                        calls: 0,
                        fail_on: None,
                        close: true,
                    })
                    .unwrap();
                assert_eq!(emitted.len(), expected);
                let stage = frame.commands.stage.as_ref().unwrap();
                let published = stage.indexed_lifecycle_fields_for_test().2;
                assert_eq!(&published[offset..], emitted.as_slice());
                assert_eq!(
                    &*frame.prefix_state_root(MAX).unwrap(),
                    &hot.current_state_root_hash().unwrap()
                );
                if !empty {
                    replay_tail(snapshot, &hot);
                }
            },
        );
    }
}

#[test]
fn guest_expiry_retry_discards_a_partly_published_private_frame() {
    use super::super::super::build_factory::tests::{with_frame_owner, with_live_owner_frame};

    let Some((mut executor, mut req)) = guest() else {
        return;
    };
    let mut source = world(ResourceKind::Electricity);
    source.chain_resource_manifest.world_id = "economic-world".into();
    source.chain_resource_manifest.chain_id = "economic-chain".into();
    source.chain_resource_manifest.genesis_ref = Some("a".repeat(64));
    let first = contract("a.due");
    let mut last = contract("z.due");
    // Description is absent from the decision and the event. It is charged
    // when reserving the terminal row, after the first private append.
    last.description = "z".repeat(16 << 10);
    let exact = size_of::<EconomicContractState>()
        + last.contract_id.len()
        + last.creator_agent_id.len()
        + last.counterparty_agent_id.len()
        + last.description.len()
        + AtomicContractExpiry::NOTES.len();
    for row in [last, first] {
        source
            .state
            .economic_contracts
            .insert(row.contract_id.clone(), row);
    }
    let mut hot = source.clone();
    hot.state.time = 1;
    let before = hot.current_state_root_hash().unwrap();
    let snapshot = hot.clone();
    let start = hot.journal.events.len();
    let events = hot.prepared_economic_contract_expiry_events_for_test(1);
    assert_eq!(events.len(), 2);
    for event in events {
        hot.append_event(WorldEventBody::Domain(event), None)
            .unwrap();
    }
    let expected = &hot.journal.events[start..];
    type Stop = Box<dyn FnMut() -> bool>;
    let mut run = |frame: &mut TickFrame<'_, '_, '_, '_, Pages, Pages, Stop>, limit| {
        assert_eq!(frame.clock.time(), 1);
        assert_eq!(&*frame.prefix_state_root(MAX).unwrap(), &before);
        let offset = frame.commands.stage.as_ref().unwrap().private_event_count();
        let mut finished = false;
        let result = frame.stage_contract_expiries(
            limit,
            0,
            |calls, row| {
                *calls += 1;
                let output = invoke(&mut executor, &mut req, &row).map_err(|_| invalid())?;
                row.consume(&output).map_err(|_| invalid())
            },
            |calls| {
                assert_eq!(calls, 2);
                finished = true;
                Ok(())
            },
        );
        assert!(finished);
        let stage = frame.commands.stage.as_ref().unwrap();
        let published = stage.indexed_lifecycle_fields_for_test().2;
        if limit < exact {
            assert!(result.is_err());
            assert_eq!(&published[offset..], &expected[..1]);
        } else {
            result.unwrap();
            assert_eq!(&published[offset..], expected);
            assert_eq!(
                &*frame.prefix_state_root(MAX).unwrap(),
                &hot.current_state_root_hash().unwrap()
            );
        }
    };
    let (owner, ()) = with_frame_owner(source, || false, |frame, _| run(frame, exact - 1));
    // The failing frame was dropped. Retry against the same original owner.
    let _ = with_live_owner_frame(owner, || false, |frame, _| run(frame, exact));
    replay_tail(snapshot, &hot);
}
