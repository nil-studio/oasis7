//! One installed Linux worker, with no fixture result or receipt injection.
use super::super::{
    raw_command_worker_tests::{binary, install},
    tests::{quota, work},
};
use super::*;
use oasis7_formal_protocol::incremental_value::ValueTreeError;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{
    CanonicalCborStreamContextV1, ModuleEmit, ModuleLimits, ModuleOutput, encode_canonical_cbor,
    rule_plan::{
        RuleBatchLimitsV1, RuleDescriptorRefV1, RuleInputRefV1, RuleNodeV1, RuleWireBoundsV1,
    },
};
use oasis7_wasm_executor::bounded_worker::WorkerExecutionErrorV1;
use oasis7_wasm_orchestrator::{BatchRange, ExecutionBinding, SerialCallSite};
use sha2::{Digest, Sha256};
use std::{cell::Cell, fs::File};

fn source<'a>(file: &'a File, stop: &'a AtomicBool) -> Source<'a> {
    Source {
        executable: WorkerExecutableV1::SealedFd(file),
        limits: WorkerLimitsV1 {
            address_space_bytes: 512 << 20,
            max_request_bytes: 1 << 20,
            max_output_bytes: 1024,
            wall_time_ms: 10_000,
        },
        cancelled: stop,
        max_decode_owned: 1 << 20,
    }
}

fn fixture(test: impl FnOnce(&MemoryBudget, &File)) {
    let (file, len) = binary();
    let memory = MemoryBudget::new(len + (600 << 20), 0).unwrap();
    let worker = install(file, len, &memory);
    let installed = memory.used();
    test(&memory, &worker.file);
    assert_eq!(memory.used(), installed);
    drop(worker);
    assert_eq!(memory.used(), 0);
}

struct Prepare<'a>(&'a MemoryBudget);
impl CanonicalCborAllocator for Prepare<'_> {
    type Charge = MemoryReservation;
    fn reserve(&self, bytes: usize) -> Result<Self::Charge, CanonicalCborStreamError> {
        self.0
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(|_| CanonicalCborStreamError::ResourceLimited("test request"))
    }
}
impl CancellationPort for Prepare<'_> {
    fn check(&mut self) -> Result<(), PortError> {
        Ok(())
    }
}

const BATCH: RuleBatchLimitsV1 = RuleBatchLimitsV1 {
    rows: 1,
    input_bytes: 4096,
    request_bytes: 16384,
    output_bytes: 1024,
    batches: 1,
};

struct Fixture {
    node: RuleNodeV1,
    limits: ModuleLimits,
    wasm: std::sync::Arc<[u8]>,
}
impl Fixture {
    fn new(wasm: Vec<u8>, gas: u64) -> Self {
        let node = RuleNodeV1 {
            node_id: "n".into(),
            system_id: "s".into(),
            instance_id: "i".into(),
            module_id: "m".into(),
            module_version: "1".into(),
            module_manifest_hash: [1; 32],
            wasm_hash: Sha256::digest(&wasm).into(),
            interface_version: "wasm-1".into(),
            metering_schedule_hash: [3; 32],
            schema: RuleDescriptorRefV1 {
                id: "fixture".into(),
                version: "1".into(),
                hash: [4; 32],
            },
            inputs: vec![RuleInputRefV1::Source(0)],
            batch_limits: BATCH,
        };
        let limits = ModuleLimits {
            max_mem_bytes: 1 << 20,
            max_gas: gas,
            max_call_rate: 4,
            max_output_bytes: 1024,
            max_effects: 0,
            max_emits: 1,
        };
        Self {
            node,
            limits,
            wasm: wasm.into(),
        }
    }
    fn prepare(&self, memory: &MemoryBudget) -> PreparedSerialCall<'_> {
        let site = SerialCallSite {
            binding: ExecutionBinding {
                execution: [5; 32],
                plan: [6; 32],
                candidate_read_point: [7; 32],
            },
            group_id: "g",
            node: &self.node,
            time: 7,
            journal_height: 8,
            world_config_hash: [9; 32],
            wasm: self.wasm.clone(),
            module_limits: &self.limits,
            effective: &BATCH,
            outputs: &[(0, 10)],
            bounds: RuleWireBoundsV1 {
                max_bytes: 16384,
                max_items: 512,
            },
        };
        let allocator = Prepare(memory);
        let mut stream = CanonicalCborStreamContextV1::new(&allocator, work(), || false);
        site.prepare(
            BatchRange { first: 7, rows: 1 },
            &[&[5]],
            &mut stream,
            &mut Prepare(memory),
        )
        .unwrap()
    }
}

#[derive(Clone, Copy)]
enum Guest {
    Good,
    WrongTrace,
    WrongRow,
    WrongColumn,
    Trap,
    Exhaust,
}

fn call(memory: &MemoryBudget, guest: Guest, gas: u64) -> Fixture {
    // Locate the trace in this exact input layout. The installed guest copies
    // it from linear memory at runtime. Its output_bytes field lies deliberately.
    let placeholder = Fixture::new(vec![1], gas);
    let layout = placeholder.prepare(memory);
    let request = layout.request();
    let offset = request
        .input
        .windows(64)
        .position(|s| s == request.trace_id.as_bytes())
        .unwrap();
    let trace = "x".repeat(64);
    let ordinal = if matches!(guest, Guest::WrongRow) {
        8
    } else {
        7
    };
    let value = if matches!(guest, Guest::WrongColumn) {
        11
    } else {
        5
    };
    let raw = encode_canonical_cbor(&ModuleOutput {
        new_state: None,
        effects: vec![],
        tick_lifecycle: None,
        output_bytes: 0,
        emits: vec![ModuleEmit {
            kind: "runtime.rule_result.v1".into(),
            payload: serde_json::json!([1, trace, [[ordinal, [value]]]]),
        }],
    })
    .unwrap();
    let target = 16 + raw.windows(64).position(|s| s == trace.as_bytes()).unwrap();
    let escaped = raw.iter().map(|b| format!("\\{b:02x}")).collect::<String>();
    let op = match guest {
        Guest::Good | Guest::WrongRow | Guest::WrongColumn => format!(
            "i32.const {target} local.get 0 i32.const {offset} i32.add i32.const 64 memory.copy"
        ),
        Guest::WrongTrace => String::new(),
        Guest::Trap => "unreachable".into(),
        Guest::Exhaust => "(loop $again br $again)".into(),
    };
    let wasm = format!(
        r#"(module (memory (export "memory") 1 1)
        (data (i32.const 16) "{escaped}")
        (func (export "alloc") (param i32) (result i32) i32.const 4096)
        (func (export "call") (param i32 i32) (result i32 i32)
           {op} i32.const 16 i32.const {}))"#,
        raw.len()
    );
    let actual = Fixture::new(wasm.into_bytes(), gas);
    assert_eq!(request.input, actual.prepare(memory).request().input);
    actual
}

fn once(
    memory: &MemoryBudget,
    worker: Source<'_>,
    fixture: &Fixture,
    limit: LogicalUsage,
    cancel: impl FnMut() -> bool,
) -> Attempt {
    let mut io = quota();
    let mut ctx = ControlPageContext::new(memory, &mut io, work(), 100_000, cancel).unwrap();
    let mut budget = PaidRuleBudgetScope::new(&mut ctx, limit).unwrap();
    let outcome = worker.run(&mut budget, fixture.prepare(memory));
    match &outcome.settlement {
        Ok(actual) => assert_eq!(budget.used(), *actual),
        Err(_) => assert_eq!(budget.used(), LogicalUsage::default()),
    }
    drop(budget);
    assert_eq!(ctx.is_poisoned(), outcome.settlement.is_err());
    outcome
}

#[test]
fn serial_budget_measures_and_releases_only_unused_reservation() {
    fixture(|memory, file| {
        let stop = AtomicBool::new(false);
        let good = call(memory, Guest::Good, 1024);
        let first = good.prepare(memory);
        let limit = upper(&first);
        assert_eq!(
            limit.request_bytes,
            encode_canonical_cbor(first.request()).unwrap().len() as u64
        );
        let paid = once(memory, source(file, &stop), &good, limit, || false);
        let used = paid.settlement.unwrap();
        let frame = paid.delivery_audit.unwrap();
        assert!(used.fuel > 0 && used.fuel < limit.fuel);
        assert!(used.output_bytes > 0 && used.output_bytes < limit.output_bytes);
        assert_eq!(used.fuel, frame.usage.fuel_used);
        assert_eq!(used.output_bytes, frame.usage.output_bytes);
        for small in [
            LogicalUsage { calls: 0, ..limit },
            LogicalUsage {
                fuel: limit.fuel - 1,
                ..limit
            },
            LogicalUsage {
                input_bytes: limit.input_bytes - 1,
                ..limit
            },
            LogicalUsage {
                request_bytes: limit.request_bytes - 1,
                ..limit
            },
            LogicalUsage {
                output_bytes: limit.output_bytes - 1,
                ..limit
            },
        ] {
            let result = once(memory, source(file, &stop), &good, small, || false);
            assert!(matches!(
                result.settlement,
                Err(PaidRuleBudgetError::Logical(PortError::Limit))
            ));
            assert!(result.delivery_audit.is_none() && result.failure_audit.is_none());
        }
        // Two full reservations cannot fit concurrently. The first settles
        // once, releasing only its unused fuel and output allowance.
        let total = LogicalUsage {
            calls: 2,
            fuel: used.fuel + limit.fuel,
            input_bytes: 2 * limit.input_bytes,
            request_bytes: 2 * limit.request_bytes,
            output_bytes: used.output_bytes + limit.output_bytes,
            ..Default::default()
        };
        let mut io = quota();
        let mut ctx = ControlPageContext::new(memory, &mut io, work(), 100_000, || false).unwrap();
        let mut budget = PaidRuleBudgetScope::new(&mut ctx, total).unwrap();
        for count in 1..=2 {
            let attempt = source(file, &stop).run(&mut budget, good.prepare(memory));
            assert_eq!(attempt.settlement.unwrap(), used);
            assert_eq!(attempt.delivery_audit.unwrap(), frame);
            assert_eq!(budget.used().calls, count);
            assert_eq!(budget.used().fuel, count * used.fuel);
        }
        let third = source(file, &stop).run(&mut budget, good.prepare(memory));
        assert!(third.settlement.is_err() && third.delivery_audit.is_none());
        assert_eq!(budget.used().calls, 2);
        let retry = source(file, &stop).run(&mut budget, good.prepare(memory));
        assert!(matches!(
            retry.settlement,
            Err(PaidRuleBudgetError::Control(ControlPageError::Poisoned))
        ));
        drop(budget);
        assert!(ctx.is_poisoned());
    });
}

#[test]
fn serial_budget_refuses_vm_host_and_semantic_failures() {
    fixture(|memory, file| {
        let stop = AtomicBool::new(false);
        // Re-run a valid guest with exactly its measured high-headroom fuel.
        // A saturated success must fail at the worker before decoding.
        let good = call(memory, Guest::Good, 1024);
        let limit = upper(&good.prepare(memory));
        let measured = once(memory, source(file, &stop), &good, limit, || false)
            .settlement
            .unwrap();
        for (guest, gas) in [
            (Guest::Good, measured.fuel),
            (Guest::Trap, 1024),
            (Guest::Exhaust, 1024),
        ] {
            let f = call(memory, guest, gas);
            let result = once(
                memory,
                source(file, &stop),
                &f,
                upper(&f.prepare(memory)),
                || false,
            );
            assert!(result.settlement.is_err() && result.delivery_audit.is_none());
            let failure = result.failure_audit.unwrap();
            assert!(failure.undelivered.is_none());
            assert_eq!(failure.trap_fuel.is_some(), matches!(guest, Guest::Trap));
            match (&failure.cause, guest) {
                (WorkerExecutionErrorV1::Host(host), Guest::Good) => assert_eq!(
                    host.legacy_failure().detail,
                    "saturated fuel usage evidence"
                ),
                (WorkerExecutionErrorV1::Vm(vm), Guest::Trap) => {
                    assert_eq!(vm.code, ModuleCallErrorCode::Trap)
                }
                (WorkerExecutionErrorV1::Vm(vm), Guest::Exhaust) => {
                    assert_eq!(vm.code, ModuleCallErrorCode::OutOfFuel)
                }
                _ => panic!("wrong worker failure {failure:?}"),
            }
        }
        for guest in [Guest::WrongTrace, Guest::WrongRow, Guest::WrongColumn] {
            let f = call(memory, guest, 1024);
            let result = once(
                memory,
                source(file, &stop),
                &f,
                upper(&f.prepare(memory)),
                || false,
            );
            assert!(matches!(
                result.settlement,
                Err(PaidRuleBudgetError::Logical(PortError::InvalidData))
            ));
            assert!(result.delivery_audit.is_some() && result.failure_audit.is_none());
        }
        // Force the worker allocator to fail after successful budget admission.
        let pressure = memory.reserve(100 << 20, MemoryClass::Ordinary).unwrap();
        let denied = once(memory, source(file, &stop), &good, limit, || false);
        assert!(matches!(
            denied.settlement,
            Err(PaidRuleBudgetError::Control(ControlPageError::Value(
                ValueTreeError::Memory(_)
            )))
        ));
        assert!(matches!(&denied.failure_audit.unwrap().cause,
            WorkerExecutionErrorV1::Host(host) if host.legacy_failure().code == ModuleCallErrorCode::SandboxUnavailable));
        drop(pressure);
        // An Interrupted wrapper must not erase the first host callback failure.
        let baseline = memory.used();
        let interrupted = once(memory, source(file, &stop), &good, limit, || {
            memory.used() >= baseline + (512 << 20)
        });
        assert!(matches!(
            interrupted.settlement,
            Err(PaidRuleBudgetError::Control(ControlPageError::Value(
                ValueTreeError::Cancelled
            )))
        ));
        assert!(matches!(&interrupted.failure_audit.unwrap().cause,
            WorkerExecutionErrorV1::Host(host) if host.legacy_failure().code == ModuleCallErrorCode::Interrupted));
        let mut worker = source(file, &stop);
        worker.max_decode_owned = 1;
        let result = once(memory, worker, &good, limit, || false);
        assert!(matches!(
            result.settlement,
            Err(PaidRuleBudgetError::Control(ControlPageError::Invalid(
                "rule output ownership limit"
            )))
        ));
        let failure = result.failure_audit.unwrap();
        assert!(matches!(&failure.cause, WorkerExecutionErrorV1::Host(_)));
        assert!(failure.undelivered.is_some() && failure.trap_fuel.is_none());
    });
}

#[test]
fn serial_budget_late_cancellation_discards_delivered_usage() {
    fixture(|memory, file| {
        let good = call(memory, Guest::Good, 1024);
        let limit = upper(&good.prepare(memory));
        let baseline = memory.used();
        for atomic in [true, false] {
            let stop = AtomicBool::new(false);
            let running = Cell::new(false);
            // Wait for the last context callback, after the ledger scratch
            // and request have retired. Do not assume a fixed poll count.
            let held = Cell::new(usize::MAX);
            let mut io = quota();
            let mut ctx = ControlPageContext::new(memory, &mut io, work(), 100_000, || {
                if memory.used() >= baseline + (512 << 20) {
                    running.set(true);
                } else if running.get() && memory.used() == held.get() {
                    stop.store(atomic, Ordering::Release);
                    return !atomic;
                }
                false
            })
            .unwrap();
            let mut budget = PaidRuleBudgetScope::new(&mut ctx, limit).unwrap();
            held.set(memory.used());
            let result = source(file, &stop).run(&mut budget, good.prepare(memory));
            assert!(running.get() && result.delivery_audit.is_some());
            assert_eq!(budget.used(), LogicalUsage::default());
            drop(budget);
            assert!(ctx.is_poisoned());
            drop(ctx);
            if atomic {
                assert!(matches!(
                    result.settlement,
                    Err(PaidRuleBudgetError::Logical(PortError::Cancelled))
                ));
            } else {
                assert!(matches!(
                    result.settlement,
                    Err(PaidRuleBudgetError::Control(ControlPageError::Value(
                        ValueTreeError::Cancelled
                    )))
                ));
            }
            assert_eq!(memory.used(), baseline);
        }
    });
}

#[path = "paid_rule_column_tests.rs"]
mod columns;

#[path = "paid_rule_segment_tests.rs"]
mod segment;

#[test]
fn serial_budget_worker_keeps_the_terminal_hold_until_release() {
    use oasis7_wasm_orchestrator::LogicalBudgetPort;
    fixture(|memory, file| {
        let good = call(memory, Guest::Good, 1024);
        let stop = AtomicBool::new(false);
        let mut io = quota();
        let mut ctx = ControlPageContext::new(memory, &mut io, work(), 100_000, || false).unwrap();
        let mut limit = upper(&good.prepare(memory));
        limit.live_bytes = 56;
        let mut ledger = PaidRuleBudgetScope::new(&mut ctx, limit).unwrap();
        let mut measured = None;
        ledger
            .with_terminal_budget(&stop, |port| {
                let baseline = memory.used();
                let ticket = port.reserve(LogicalUsage {
                    live_bytes: 56,
                    ..Default::default()
                })?;
                port.with_call(|scope| {
                    let result = source(file, &stop).run(scope, good.prepare(memory));
                    let actual = result.settlement?;
                    assert_eq!(actual.fuel, result.delivery_audit.unwrap().usage.fuel_used);
                    measured = Some(actual);
                    Ok(())
                })?;
                assert_eq!(memory.used(), baseline + 112);
                port.release(ticket);
                assert_eq!(memory.used(), baseline);
                Ok(())
            })
            .unwrap();
        assert_eq!(ledger.used(), measured.unwrap());
        assert_eq!(ledger.reserved_live_peak(), 56);
    });
}

#[test]
fn serial_budget_keeps_interruption_and_control_failure_distinct() {
    fixture(|memory, file| {
        let good = call(memory, Guest::Good, 1024);
        let limit = upper(&good.prepare(memory));
        let baseline = memory.used();
        let stop = AtomicBool::new(true);
        let stopped = once(memory, source(file, &stop), &good, limit, || false);
        assert!(stopped.delivery_audit.is_none());
        let audit = stopped.failure_audit.unwrap();
        assert!(matches!(&audit.cause,
            WorkerExecutionErrorV1::Host(host) if host.legacy_failure().code == ModuleCallErrorCode::Interrupted));
        assert!(audit.undelivered.is_none() && audit.trap_fuel.is_none());
        assert!(matches!(
            stopped.settlement,
            Err(PaidRuleBudgetError::Logical(PortError::Cancelled))
        ));
        drop(audit);
        assert_eq!(memory.used(), baseline);

        // A stop flag alone cannot reclassify an unsupported executable.
        let mut unsupported = source(file, &stop);
        unsupported.executable = WorkerExecutableV1::FixturePath(std::path::Path::new("unused"));
        let refused = once(memory, unsupported, &good, limit, || false);
        assert!(matches!(
            refused.settlement,
            Err(PaidRuleBudgetError::Logical(PortError::Refused))
        ));
        assert!(matches!(&refused.failure_audit.unwrap().cause,
            WorkerExecutionErrorV1::Host(host) if host.legacy_failure().code == ModuleCallErrorCode::SandboxUnavailable));
        assert_eq!(memory.used(), baseline);

        // The callback records a control error as it sets the independent flag.
        stop.store(false, Ordering::Release);
        let both = once(memory, source(file, &stop), &good, limit, || {
            if memory.used() >= baseline + (512 << 20) {
                stop.store(true, Ordering::Release);
                return true;
            }
            false
        });
        assert!(stop.load(Ordering::Acquire));
        assert!(matches!(
            both.settlement,
            Err(PaidRuleBudgetError::Control(ControlPageError::Value(
                ValueTreeError::Cancelled
            )))
        ));
        assert!(matches!(&both.failure_audit.unwrap().cause,
            WorkerExecutionErrorV1::Host(host) if host.legacy_failure().code == ModuleCallErrorCode::Interrupted));
        assert_eq!(memory.used(), baseline);
    });
}
