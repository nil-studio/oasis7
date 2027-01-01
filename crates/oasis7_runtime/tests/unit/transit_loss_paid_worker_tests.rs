//! Paid Worker shadow only. No active registry, event publication or candidate writes.
use super::*;
use crate::world::{
    capability_authorization_command_stage::RawCommandWorker,
    paged_actions::{
        raw_command_worker_tests::{binary, install},
        tests::{quota, work},
    },
    paid_rule_budget_scope::{
        PaidControlBacking, PaidRuleBudgetError,
        runtime_adapter::{PaidRuleFailureKind, PaidSerialRuleRunner},
        terminal::TerminalBudget,
    },
    rule_plan_stage_dispatch::StageLogicalLedger,
};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::rule_plan::RuleWireBoundsV1;
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_wasm_orchestrator::{
    BatchRange, CancellationPort, LogicalBudgetArithmetic, LogicalUsage, ReservedTerminalGroup,
    SerialCallSite, SerialNodeRunner, TerminalColumn, TerminalGroupLimits, TerminalSpec,
};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use sha2::{Digest, Sha256};
use std::{
    borrow::Borrow,
    sync::{Arc, atomic::AtomicBool},
};

struct Running;
impl CancellationPort for Running {
    fn check(&mut self) -> Result<(), PortError> {
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::world) enum FailurePoint {
    Reserve,
    Dispatch,
    Append,
    Events,
    Finish,
}

fn shadow(
    world: &World,
    worker: &RawCommandWorker<'_>,
    memory: &MemoryBudget,
    batch_size: usize,
    call_rate: u32,
    prefix: Option<StageLogicalLedger>,
    failure: Option<(PaidRuleFailureKind, FailurePoint)>,
) -> LogicalBudgetArithmetic {
    let mut adapter = TransitLossDomainAdapter::new(world, world.state.time);
    let frozen = adapter.freeze(&binding(), &src_desc(), 3, 3).unwrap();
    let should_fail = failure.is_some();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(memory, &mut io, work(), 2_000_000, || false).unwrap();
    let (ledger, accepted) = paid_batches(
        worker,
        &mut ctx,
        FrozenBatchCase {
            binding: binding(),
            time: world.state.time,
            journal_height: world.journal.events.len() as u64,
            rows: &frozen,
            batch_size,
            call_rate,
        },
        |staging, running| staging.stage_all(&mut adapter, running),
        prefix,
        failure,
    );
    assert_eq!(accepted.is_none(), should_fail);
    assert_eq!(ctx.is_poisoned(), should_fail);
    if should_fail {
        assert!(!adapter.is_staged() && adapter.staged_event_bodies().is_empty());
        assert!(adapter.into_staged().is_err());
    } else {
        assert_native_settlement(world, adapter.into_staged().unwrap());
    }
    ledger
}

// Keep the guest, terminal reservation, receipts and failure checks identical
// across ordinary and paged inputs. Each caller owns its read point and sink.
pub(in crate::world) struct FrozenBatchCase<'a> {
    pub(in crate::world) binding: ExecutionBinding,
    pub(in crate::world) time: u64,
    pub(in crate::world) journal_height: u64,
    pub(in crate::world) rows: &'a FrozenRows,
    pub(in crate::world) batch_size: usize,
    pub(in crate::world) call_rate: u32,
}

pub(in crate::world) fn paid_batches<B: PaidControlBacking, T>(
    worker: &RawCommandWorker<'_>,
    backing: &mut B,
    case: FrozenBatchCase<'_>,
    finish: impl FnOnce(
        ReservedTerminalGroup<'_, TerminalBudget<'_, '_, '_, B>>,
        &mut dyn CancellationPort,
    ) -> Result<T, PortError>,
    prefix: Option<StageLogicalLedger>,
    failure: Option<(PaidRuleFailureKind, FailurePoint)>,
) -> (LogicalBudgetArithmetic, Option<T>) {
    let FrozenBatchCase {
        binding,
        time,
        journal_height,
        rows: frozen,
        batch_size,
        call_rate,
    } = case;
    let mut cfg = sample_node_config();
    cfg.wasm_hash = Sha256::digest(WASM).into();
    cfg.max_rows = 3;
    cfg.batch_limits = RuleBatchLimitsV1 {
        rows: batch_size as u64,
        input_bytes: 65_536,
        request_bytes: 1 << 20,
        output_bytes: 65_536,
        batches: 2,
    };
    let group = build_transit_loss_v1_group(&cfg);
    let node = &group.nodes[0];
    let mut limits = guest_limits();
    limits.max_call_rate = call_rate;
    let ranges = transit_loss_output_column_ranges_v1();
    let site = SerialCallSite {
        binding,
        group_id: &group.group_id,
        node,
        time,
        journal_height,
        world_config_hash: [9; 32],
        wasm: Arc::from(WASM),
        module_limits: &limits,
        effective: &node.batch_limits,
        outputs: &ranges,
        bounds: RuleWireBoundsV1 {
            max_bytes: 65_536,
            max_items: 32_768,
        },
    };
    assert_eq!(group.source, src_desc());
    assert_eq!(frozen.row_count(), 3);
    let stage = prefix.unwrap_or_else(|| {
        StageLogicalLedger::new(LogicalUsage {
            calls: 2,
            original_events: 3,
            fuel: 2 * limits.max_gas,
            input_bytes: 2 * site.effective.input_bytes,
            request_bytes: 2 * site.effective.request_bytes,
            output_bytes: 2 * limits.max_output_bytes,
            live_bytes: 256,
            ..Default::default()
        })
    });
    let before = stage.accounting();
    let mut scope = stage.into_paid_scope(backing).unwrap();
    let mut runner = PaidSerialRuleRunner::new(worker, work()).unwrap();
    let mut verified = 0usize;
    let mut point = FailurePoint::Reserve;
    let mut expected = before.used();
    let result = runner.stage_with_scope(&mut scope, worker.cancelled, |runner, budget| {
        let columns = ranges.map(|(min, max)| TerminalColumn { min, max });
        let specs = [TerminalSpec {
            descriptor: &group.sinks[0].adapter,
            columns: &columns,
        }];
        let mut staging = ReservedTerminalGroup::new(
            budget,
            site.binding,
            &specs,
            frozen.row_count(),
            TerminalGroupLimits {
                max_rows: 3,
                max_terminals: 1,
                max_columns: 1,
                live_bytes: 256,
            },
            &mut Running,
        )?;
        for first in (0..frozen.row_count()).step_by(batch_size) {
            let end = (first + batch_size).min(frozen.row_count());
            let batch = BatchRange {
                first: first as u64,
                rows: (end - first) as u64,
            };
            let inputs = [0, 1, 2].map(|c| &frozen.column(c).unwrap()[first..end]);
            point = FailurePoint::Dispatch;
            let retained = staging
                .with_budget(|paid| runner.run_node(paid, &site, batch, &inputs, &mut Running))?;
            // Observe each paid prefix before a later failure revokes it.
            assert_eq!(runner.receipts().len(), verified + 1);
            let receipt = &runner.receipts()[verified];
            assert_eq!(receipt.batch.first, first as u64);
            assert_eq!(receipt.batch.rows, batch_size.min(3 - first) as u64);
            let usage = receipt.logical;
            assert_eq!(usage.calls, 1);
            assert_eq!(usage.fuel, receipt.delivery.usage.fuel_used);
            assert_eq!(usage.output_bytes, receipt.delivery.usage.output_bytes);
            assert!(usage.fuel > 0 && usage.request_bytes > WASM.len() as u64);
            expected.calls += usage.calls;
            expected.fuel += usage.fuel;
            expected.input_bytes += usage.input_bytes;
            expected.request_bytes += usage.request_bytes;
            expected.output_bytes += usage.output_bytes;
            verified += 1;
            let rows: &FrozenRows = retained.borrow();
            point = FailurePoint::Append;
            staging.append(0, batch, &[rows.column(0).unwrap()], &mut Running)?;
        }
        // Transit has exactly one original completion per frozen job.
        // Never charge per batch or include subscriber-generated events.
        point = FailurePoint::Events;
        staging.with_budget(|paid| paid.charge_row_events(frozen.row_count(), cfg.max_rows))?;
        expected.original_events += frozen.row_count() as u64;
        point = FailurePoint::Finish;
        finish(staging, &mut Running)
    });

    let batches = frozen.row_count().div_ceil(batch_size);
    let ledger = scope.into_ledger();
    assert_eq!(ledger.outstanding(), LogicalUsage::default());
    if let Some((kind, expected_point)) = failure {
        // A poisoned runner must not expose any of the provisional receipts.
        let error = result.err().expect("expected paid failure");
        let prefix = match expected_point {
            FailurePoint::Dispatch => 1,
            FailurePoint::Events | FailurePoint::Finish => batches,
            _ => panic!("unexpected failure fixture"),
        };
        let budget = match &error.budget {
            PaidRuleBudgetError::Control(_) => PaidRuleFailureKind::Control,
            PaidRuleBudgetError::Logical(port) => PaidRuleFailureKind::Logical(*port),
        };
        assert_eq!(
            (error.kind, point, verified),
            (kind, expected_point, prefix),
            "budget {budget:?}, delivery audit {}, worker failure cause {:?}",
            error.delivery_audit.is_some(),
            error.failure_audit.as_ref().map(|audit| &audit.cause),
        );
        drop(error);
        assert!(runner.is_poisoned());
        assert!(runner.receipts().is_empty());
        assert!(runner.into_receipts().is_empty());
        assert_eq!(ledger, before);
        (ledger, None)
    } else {
        let accepted = result.expect("paid shadow batches");
        assert_eq!(verified, batches);
        assert_eq!(runner.receipts().len(), batches);
        assert!(!runner.is_poisoned());
        assert_eq!(ledger.used(), expected);
        (ledger, Some(accepted))
    }
}

pub(in crate::world) fn install_due_jobs(world: &mut World) {
    let sample = sample_due_world();
    assert_eq!(world.state.time, sample.state.time);
    assert!(world.state.pending_material_transits.is_empty());
    world
        .state
        .pending_material_transits
        .clone_from(&sample.state.pending_material_transits);
}

// The test binding is independent of the governed prefix. No new plan authority.
pub(in crate::world) fn run_tail(
    world: &World,
    worker: &RawCommandWorker<'_>,
    memory: &MemoryBudget,
    ledger: StageLogicalLedger,
    shortfall: Option<FailurePoint>,
) -> LogicalBudgetArithmetic {
    let baseline = memory.used();
    let failure = shortfall.map(|point| (PaidRuleFailureKind::Logical(PortError::Limit), point));
    let result = shadow(world, worker, memory, 2, 2, Some(ledger), failure);
    assert_eq!(memory.used(), baseline);
    result
}

#[test]
fn sealed_worker_single_split_and_failed_tail_preserve_shadow_boundaries() {
    let (file, len) = binary();
    let memory = MemoryBudget::new(len + (700 << 20), 0).unwrap();
    let installed = install(file, len, &memory);
    let baseline = memory.used();
    let stop = AtomicBool::new(false);
    let worker = RawCommandWorker {
        executable: WorkerExecutableV1::SealedFd(&installed.file),
        limits: WorkerLimitsV1 {
            address_space_bytes: 512 << 20,
            max_request_bytes: 1 << 20,
            max_output_bytes: 65_536,
            wall_time_ms: 10_000,
        },
        cancelled: &stop,
        maximum_owned: 1 << 20,
    };
    let world = sample_due_world();
    let before = world.prepare_due_material_transits_at(10);
    for (size, rate) in [(3, 2), (2, 1), (2, 2)] {
        let failure = (rate == 1).then_some((
            PaidRuleFailureKind::CallRateExceeded,
            FailurePoint::Dispatch,
        ));
        shadow(&world, &worker, &memory, size, rate, None, failure);
        assert_eq!(memory.used(), baseline);
        let after = world.prepare_due_material_transits_at(10);
        assert_eq!(after.bodies, before.bodies);
        assert_eq!(after.logistics_sla_metrics, before.logistics_sla_metrics);
    }
    drop(installed);
    assert_eq!(memory.used(), 0);
}
