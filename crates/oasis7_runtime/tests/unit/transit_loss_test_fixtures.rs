//! Shared inputs and native oracle for the adapter and paid Worker shadow tests.
use super::{
    ExecutionBinding, RuleBatchLimitsV1, StagedTransitLossPostFifo, TransitLossPlanNodeConfig,
    World,
};
use crate::{MaterialLedgerId, MaterialTransitPriority as Prio};
use oasis7_wasm_abi::rule_plan::RulePlanLimitsV1;
use oasis7_world_state::state::MaterialTransitJobState;

pub(super) fn binding() -> ExecutionBinding {
    ExecutionBinding {
        execution: [0x11; 32],
        plan: [0x22; 32],
        candidate_read_point: [0x33; 32],
    }
}

fn mk_job(
    id: u64,
    ready: u64,
    prio: Prio,
    amt: i64,
    dist: i64,
    bps: i64,
) -> MaterialTransitJobState {
    MaterialTransitJobState {
        job_id: id,
        requester_agent_id: format!("a-{id}"),
        from_ledger: MaterialLedgerId::world(),
        to_ledger: MaterialLedgerId::site(format!("s-{id}")),
        kind: "iron_ingot".into(),
        amount: amt,
        distance_km: dist,
        loss_bps: bps,
        priority: prio,
        route_id: Some(format!("r-{id}")),
        path_id: Some(format!("p-{id}")),
        route_ids: vec![format!("r-{id}")],
        tariff_electricity_total: 5,
        reroute_count: 0,
        ready_at: ready,
    }
}

pub(in crate::world) fn sample_due_world() -> World {
    let mut w = World::new();
    w.state.time = 10;
    for j in [
        mk_job(30, 10, Prio::Standard, 1_000, 7, 333),
        mk_job(10, 10, Prio::Urgent, 99, 1, 100),
        mk_job(20, 8, Prio::Standard, 500, 100, 500),
        mk_job(40, 11, Prio::Urgent, 200, 2, 100),
    ] {
        w.state.pending_material_transits.insert(j.job_id, j);
    }
    w
}

pub(super) fn assert_native_settlement(world: &World, staged: StagedTransitLossPostFifo) {
    let native = world.prepare_due_material_transits_at(10);
    assert_eq!(staged.staged_event_bodies(), native.bodies.as_slice());
    assert_eq!(
        staged.logistics_sla_metrics(),
        &native.logistics_sla_metrics
    );
}

pub(super) fn sample_node_config() -> TransitLossPlanNodeConfig {
    TransitLossPlanNodeConfig {
        system_id: "sys.industrial".into(),
        instance_id: "inst.transit_loss".into(),
        module_version: "0.1.0".into(),
        module_manifest_hash: [0x42; 32],
        wasm_hash: [0x43; 32],
        metering_schedule_hash: [0x44; 32],
        max_rows: 32,
        batch_limits: RuleBatchLimitsV1 {
            rows: 16,
            input_bytes: 4_096,
            request_bytes: 8_192,
            output_bytes: 4_096,
            batches: 4,
        },
        plan_limits: RulePlanLimitsV1 {
            groups: 2,
            nodes: 2,
            edges: 16,
            chain: 1,
            fanout: 1,
            rows: 64,
            calls: 8,
            input_bytes: 16_384,
            request_bytes: 32_768,
            output_bytes: 16_384,
            fuel: 2_000_000,
            work: 100_000,
            live_bytes: 65_536,
            original_events: 64,
        },
    }
}

#[cfg(feature = "wasmtime")]
pub(super) const WASM: &[u8] =
    include_bytes!("../../tests/fixtures/rule_transit_loss_v1/rule_transit_loss_v1.bin");

#[cfg(feature = "wasmtime")]
pub(super) fn guest_limits() -> oasis7_wasm_abi::ModuleLimits {
    oasis7_wasm_abi::ModuleLimits {
        max_mem_bytes: 16 * 1024 * 1024,
        max_gas: 10_000_000,
        max_call_rate: 16,
        max_output_bytes: 65_536,
        max_effects: 0,
        max_emits: 1,
    }
}
