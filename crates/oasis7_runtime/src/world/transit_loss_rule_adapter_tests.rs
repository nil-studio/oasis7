//! Unit and real Wasmtime parity tests for `TransitLossDomainAdapter` (`#10362` M4 Wave 2).

use oasis7_runtime_paged_domain_steps::domains::industrial::logistics_helpers::material_transit_loss_amount;
use oasis7_wasm_abi::rule_plan::{RuleBatchLimitsV1, RulePlanLimitsV1};
use oasis7_wasm_orchestrator::{ExecutionBinding, FrozenRows, PortError, SinkPort, SourcePort};
use oasis7_world_state::state::MaterialTransitJobState;

use super::*;
use crate::{
    MaterialLedgerId, MaterialTransitPriority as Prio, World,
    world::rule_plan_stage_dispatch::{
        KnownRuleGroupKind, RuleStageId, RuleStagePolicy, StageRuleAuthority,
        resolve_rule_stage_plan, transit_loss_sink_descriptor_v1 as sink_desc,
        transit_loss_source_descriptor_v1 as src_desc,
    },
};

fn binding() -> ExecutionBinding {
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

fn sample_due_world() -> World {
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

#[cfg(feature = "wasmtime")]
fn source_rows(f: &FrozenRows) -> Vec<Vec<u64>> {
    (0..f.row_count())
        .map(|i| {
            (0..f.column_count())
                .map(|c| f.column(c).unwrap()[i])
                .collect()
        })
        .collect()
}

fn assert_native_settlement(world: &World, staged: StagedTransitLossPostFifo) {
    let native = world.prepare_due_material_transits_at(10);
    assert_eq!(staged.staged_event_bodies(), native.bodies.as_slice());
    assert_eq!(
        staged.logistics_sla_metrics(),
        &native.logistics_sla_metrics
    );
}

fn sample_node_config() -> TransitLossPlanNodeConfig {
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

#[test]
fn canonical_plan_oracle_ordering_empty_and_fail_closed_checks() {
    let plan = build_transit_loss_v1_rule_plan(sample_node_config());
    let policy = RuleStagePolicy::MultiStagePreFifoAndPostFifoTransit;
    let res = resolve_rule_stage_plan(&plan, policy).expect("canonical plan");
    assert_eq!(
        res.authority_for(RuleStageId::PreFifo),
        StageRuleAuthority::Native
    );
    assert_eq!(
        res.authority_for(RuleStageId::PostFifoTransit),
        StageRuleAuthority::GovernedGroup {
            group_index: 0,
            rule_kind: KnownRuleGroupKind::TransitLossV1,
        }
    );
    for (a, d, b) in [
        (0_i64, 10_i64, 500_i64),
        (99, 1, 100),
        (100, 1, 100),
        (1_000, 7, 333),
        (500, 100, 500),
        (77, 1, 10_000),
        (1_000_000, 0, 10_000),
    ] {
        let got = compute_transit_loss_v1_amount(a as u64, d as u64, b as u64).unwrap();
        assert_eq!(got, material_transit_loss_amount(a, d, b) as u64);
    }
    assert_eq!(
        compute_transit_loss_v1_amount(100, 1, 10_001),
        Err(PortError::InvalidData)
    );
    assert_eq!(
        compute_transit_loss_v1_amount(u64::MAX, 1, 100),
        Err(PortError::InvalidData)
    );

    let (world, b, src, sink) = (sample_due_world(), binding(), src_desc(), sink_desc());
    let mut ad = TransitLossDomainAdapter::new(&world, 10);
    assert_eq!(ad.freeze(&b, &src, 2, 8), Err(PortError::Limit));
    assert!(ad.frozen_binding.is_none() && ad.frozen_jobs.is_empty());
    let f = ad.freeze(&b, &src, 3, 8).unwrap();
    let pending = &world.state.pending_material_transits;
    for &job in &ad.frozen_jobs {
        assert!(std::ptr::eq(job, pending.get(&job.job_id).unwrap()));
    }
    assert_eq!(f.row_count(), 3);
    assert_eq!(f.column_count(), TRANSIT_LOSS_SOURCE_COLUMNS);
    // Fixed oracle independent of the domain adapter's own loss function.
    let out = FrozenRows::try_new(3, vec![vec![500, 0, 233]], 16, 4).unwrap();
    ad.stage(&b, &sink, &out).unwrap();
    assert_native_settlement(&world, ad.into_staged().unwrap());

    let empty_world = World::new();
    let mut empty_ad = TransitLossDomainAdapter::new(&empty_world, 10);
    assert_eq!(empty_ad.freeze(&b, &src, 16, 8).unwrap().row_count(), 0);
    assert_native_settlement(&empty_world, empty_ad.into_staged().unwrap());

    let mut bad = TransitLossDomainAdapter::new(&world, 10);
    let _ = bad.freeze(&b, &src, 16, 8).unwrap();
    // Out of range, swapped rows or wrong rounding. Even a wrong final row
    // cannot leave behind the first two events or update any SLA metric.
    for values in [[501, 0, 233], [0, 0, 500], [500, 0, 232]] {
        let wrong = FrozenRows::try_new(3, vec![values.to_vec()], 16, 4).unwrap();
        assert_eq!(bad.stage(&b, &sink, &wrong), Err(PortError::InvalidData));
        assert!(!bad.is_staged() && bad.staged_event_bodies().is_empty());
        assert!(bad.staged_sla_metrics.is_none());
    }
    let mut wrong = b;
    wrong.plan[0] ^= 0xff;
    assert_eq!(bad.stage(&wrong, &sink, &out), Err(PortError::Refused));
    let mut corrupt = sample_due_world();
    let jobs = &mut corrupt.state.pending_material_transits;
    jobs.get_mut(&30).unwrap().loss_bps = 10_001;
    assert_eq!(
        TransitLossDomainAdapter::new(&corrupt, 10).freeze(&b, &src, 16, 8),
        Err(PortError::InvalidData)
    );
}

#[cfg(feature = "wasmtime")]
const WASM: &[u8] =
    include_bytes!("../../tests/fixtures/rule_transit_loss_v1/rule_transit_loss_v1.bin");

#[cfg(feature = "wasmtime")]
fn guest_limits() -> oasis7_wasm_abi::ModuleLimits {
    oasis7_wasm_abi::ModuleLimits {
        max_mem_bytes: 16 * 1024 * 1024,
        max_gas: 10_000_000,
        max_call_rate: 16,
        max_output_bytes: 65_536,
        max_effects: 0,
        max_emits: 1,
    }
}

#[cfg(feature = "wasmtime")]
fn guest_losses(exec: &mut dyn ModuleSandbox, first: u64, rows: Vec<Vec<u64>>) -> Vec<u64> {
    use oasis7_wasm_abi::{
        ModuleCallCaller, ModuleCallInput, ModuleCallOrigin, ModuleCallRequest, ModuleContext,
        encode_canonical_cbor,
        rule_plan::{
            RuleBatchInputV1, RuleResultExpectationV1, RuleWireBoundsV1, decode_rule_result_v1,
            encode_rule_batch_input_v1,
        },
    };

    let trace_id = format!("{first:032x}{:032x}", rows.len());
    let bounds = RuleWireBoundsV1 {
        max_bytes: 65_536,
        max_items: 32_768,
    };
    let batch_in = RuleBatchInputV1 {
        group_id: TRANSIT_LOSS_V1_GROUP_ID.into(),
        node_id: TRANSIT_LOSS_V1_NODE_ID.into(),
        first,
        rows,
    };
    let limits = guest_limits();
    let input = ModuleCallInput {
        ctx: ModuleContext {
            v: "wasm-1".into(),
            module_id: TRANSIT_LOSS_V1_MODULE_ID.into(),
            trace_id: trace_id.clone(),
            time: 10,
            origin: ModuleCallOrigin {
                kind: "rule_plan".into(),
                id: "rule_plan_v1".into(),
            },
            caller: ModuleCallCaller::default(),
            limits: limits.clone(),
            stage: Some("rule_plan_v1".into()),
            world_config_hash: None,
            manifest_hash: None,
            journal_height: Some(0),
            module_version: Some("0.1.0".into()),
            module_kind: Some("pure".into()),
            module_role: Some("domain".into()),
        },
        event: None,
        action: Some(encode_rule_batch_input_v1(&batch_in, bounds).unwrap()),
        state: None,
    };
    let req = ModuleCallRequest {
        module_id: TRANSIT_LOSS_V1_MODULE_ID.into(),
        wasm_hash: "6f4ab3f88af73c8391da82e78deeae36702a22b30f70d1f469d8b0ce1fee9fed".into(),
        wasm_bytes: std::sync::Arc::from(WASM),
        trace_id,
        entrypoint: "call".into(),
        input: encode_canonical_cbor(&input).unwrap(),
        limits,
    };
    let raw = encode_canonical_cbor(&exec.call(&req).expect("guest")).unwrap();
    let ranges = transit_loss_output_column_ranges_v1();
    let exp = RuleResultExpectationV1 {
        first,
        rows: batch_in.rows.len(),
        columns: &ranges,
    };
    decode_rule_result_v1(&raw, &req, exp, bounds)
        .unwrap()
        .rows
        .into_iter()
        .map(|r| r[0])
        .collect()
}

#[cfg(feature = "wasmtime")]
#[test]
fn real_wasmtime_transit_loss_v1_fixture_matches_native_settlement() {
    use oasis7_wasm_executor::{WasmExecutor, WasmExecutorConfig};
    let mut exec =
        WasmExecutor::new_for_deterministic_replay(WasmExecutorConfig::default()).unwrap();
    let (world, b) = (sample_due_world(), binding());
    let mut ad = TransitLossDomainAdapter::new(&world, 10);
    let f = ad.freeze(&b, &src_desc(), 16, 8).unwrap();
    let rows = source_rows(&f);
    let mut losses = Vec::new();
    for batch in rows.chunks(2) {
        losses.extend(guest_losses(&mut exec, losses.len() as u64, batch.to_vec()));
    }
    assert_eq!(losses, [500, 0, 233]);
    assert_eq!(losses, guest_losses(&mut exec, 0, rows));
    let out = FrozenRows::try_new(3, vec![losses], 16, 4).unwrap();
    ad.stage(&b, &sink_desc(), &out).unwrap();
    assert_native_settlement(&world, ad.into_staged().unwrap());
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
#[path = "transit_loss_paid_worker_tests.rs"]
mod paid_worker;
