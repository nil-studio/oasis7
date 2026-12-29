//! Paid Worker shadow only. No active registry, event publication or candidate writes.
use super::*;
use crate::world::{
    capability_authorization_command_stage::RawCommandWorker,
    paged_actions::{
        raw_command_worker_tests::{binary, install},
        tests::{quota, work},
    },
    paid_rule_budget_scope::{
        PaidRuleBudgetScope,
        runtime_adapter::{PaidRuleFailureKind, PaidSerialRuleRunner},
    },
};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::rule_plan::RuleWireBoundsV1;
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_wasm_orchestrator::{
    BatchRange, CancellationPort, LogicalUsage, ReservedTerminalGroup, SerialCallSite,
    SerialNodeRunner, TerminalColumn, TerminalGroupLimits, TerminalSpec,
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

fn shadow(
    world: &World,
    worker: &RawCommandWorker<'_>,
    memory: &MemoryBudget,
    batch_size: usize,
    call_rate: u32,
) {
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
        binding: binding(),
        group_id: &group.group_id,
        node,
        time: 10,
        journal_height: 0,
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
    let mut adapter = TransitLossDomainAdapter::new(world, 10);
    let frozen = adapter.freeze(&site.binding, &group.source, 3, 3).unwrap();
    assert_eq!(frozen.row_count(), 3);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(memory, &mut io, work(), 2_000_000, || false).unwrap();
    let mut scope = PaidRuleBudgetScope::new(
        &mut ctx,
        LogicalUsage {
            calls: 2,
            fuel: 2 * limits.max_gas,
            input_bytes: 2 * site.effective.input_bytes,
            request_bytes: 2 * site.effective.request_bytes,
            output_bytes: 2 * limits.max_output_bytes,
            live_bytes: 256,
            ..Default::default()
        },
    )
    .unwrap();
    let mut runner = PaidSerialRuleRunner::new(worker, work()).unwrap();
    let mut verified = 0usize;
    let mut expected = LogicalUsage::default();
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
            staging.append(0, batch, &[rows.column(0).unwrap()], &mut Running)?;
        }
        staging.stage_all(&mut adapter, &mut Running)
    });

    let batches = frozen.row_count().div_ceil(batch_size);
    let ledger = scope.into_ledger();
    assert_eq!(ledger.outstanding(), LogicalUsage::default());
    if batches > call_rate as usize {
        // A poisoned runner must not expose any of the provisional receipts.
        assert_eq!(
            result.unwrap_err().kind,
            PaidRuleFailureKind::CallRateExceeded
        );
        assert_eq!(verified, call_rate as usize);
        assert!(runner.is_poisoned() && ctx.is_poisoned());
        assert!(runner.receipts().is_empty());
        assert!(runner.into_receipts().is_empty());
        assert_eq!(ledger.used(), LogicalUsage::default());
        assert!(!adapter.is_staged() && adapter.staged_event_bodies().is_empty());
        assert!(adapter.into_staged().is_err());
    } else {
        result.expect("paid shadow batches");
        assert_eq!(verified, batches);
        assert_eq!(runner.receipts().len(), batches);
        assert!(!runner.is_poisoned() && !ctx.is_poisoned());
        assert_eq!(ledger.used(), expected);
        assert_native_settlement(world, adapter.into_staged().unwrap());
    }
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
        shadow(&world, &worker, &memory, size, rate);
        assert_eq!(memory.used(), baseline);
        let after = world.prepare_due_material_transits_at(10);
        assert_eq!(after.bodies, before.bodies);
        assert_eq!(after.logistics_sla_metrics, before.logistics_sla_metrics);
    }
    drop(installed);
    assert_eq!(memory.used(), 0);
}
