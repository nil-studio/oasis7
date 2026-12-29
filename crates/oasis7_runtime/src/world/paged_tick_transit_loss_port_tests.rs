//! Unit tests for `PagedTransitLossRulePort` and `MultiStagePagedRulePort`
//! over real `TickFrame` candidates (`#10362`).

use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::rule_plan::RuleDescriptorRefV1;
use oasis7_wasm_orchestrator::{ExecutionBinding, FrozenRows, PortError};
use oasis7_world_state::{control_page_cbor::ControlPageContext, state::MaterialTransitJobState};

use super::{MultiStagePagedRulePort, PagedTransitLossRulePort};
use crate::{
    MaterialLedgerId, MaterialTransitPriority as Prio, World,
    world::{
        capability_authorization_command_stage::IndexedCommandControl,
        paged_actions::{
            commands::authorization::tick::{
                TickFrame,
                rule_plan::{
                    RuntimeRuleDomainPort,
                    tests::{MAX_OWNED, bootstrap_paged_owner},
                },
            },
            tests::{limits, no_stop, parent, quota, work},
        },
        rule_plan_stage_dispatch::{
            transit_loss_sink_descriptor_v1, transit_loss_source_descriptor_v1,
        },
        rules::{
            factory_wear_rule_adapter::factory_wear_source_descriptor_v1,
            transit_loss_rule_adapter::compute_transit_loss_v1_amount,
        },
    },
};

fn sample_binding() -> ExecutionBinding {
    ExecutionBinding {
        execution: [0x21; 32],
        plan: [0x22; 32],
        candidate_read_point: [0x23; 32],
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

fn world_with_due_jobs() -> World {
    let mut w = World::new();
    w.state.time = 9;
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

#[test]
fn paged_transit_loss_port_matches_native_and_enforces_fail_closed_guards() {
    let memory = MemoryBudget::new(64 * 1024 * 1024, 0).unwrap();
    let world = world_with_due_jobs();
    let native = world.prepare_due_material_transits_at(10);
    let (owner, p) = bootstrap_paged_owner(world, &memory);
    let before = owner.roots().clone();
    let mut sink = p.clone();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 2_000_000, no_stop).unwrap();
    let mut tx =
        ExecutionTransaction::begin(parent(before), [9; 32], &p, &memory, limits()).unwrap();
    let control =
        IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAX_OWNED).unwrap();
    let mut frame = TickFrame::begin(&owner, &control).unwrap();

    let b = sample_binding();
    let src = transit_loss_source_descriptor_v1();
    let sink_desc = transit_loss_sink_descriptor_v1();
    let mut port = PagedTransitLossRulePort::new(frame.agents.projection_base());

    let frozen = port.freeze_group(&frame, &b, &src, 16, 8).expect("freeze");
    assert_eq!((frozen.row_count(), frozen.column_count()), (3, 3));
    assert_eq!(port.freeze_calls, 1);
    assert_eq!(
        port.freeze_group(&frame, &b, &src, 16, 8),
        Err(PortError::Refused)
    );

    let losses: Vec<u64> = (0..3)
        .map(|i| {
            compute_transit_loss_v1_amount(
                frozen.column(0).unwrap()[i],
                frozen.column(1).unwrap()[i],
                frozen.column(2).unwrap()[i],
            )
            .unwrap()
        })
        .collect();
    let out = FrozenRows::try_new(3, vec![losses], 16, 4).unwrap();
    port.stage_terminal(&mut frame, &b, &sink_desc, &out, MAX_OWNED)
        .expect("stage");
    assert_eq!((port.stage_calls, port.staged_original_events), (1, 3));
    let staged = port.into_staged().expect("into_staged");
    assert_eq!(staged.staged_event_bodies(), native.bodies.as_slice());
    assert_eq!(
        staged.logistics_sla_metrics(),
        &native.logistics_sla_metrics
    );

    // Over-limit loss must fail closed without staging.
    let mut bad_port = PagedTransitLossRulePort::new(frame.agents.projection_base());
    let _ = bad_port.freeze_group(&frame, &b, &src, 16, 8).unwrap();
    let over = FrozenRows::try_new(3, vec![vec![501, 0, 0]], 16, 4).unwrap();
    assert_eq!(
        bad_port.stage_terminal(&mut frame, &b, &sink_desc, &over, MAX_OWNED),
        Err(PortError::InvalidData)
    );
    assert_eq!(bad_port.stage_calls, 0);
}

#[test]
fn multi_stage_paged_port_routes_by_descriptor_and_rejects_unknown() {
    let memory = MemoryBudget::new(64 * 1024 * 1024, 0).unwrap();
    let (owner, p) = bootstrap_paged_owner(world_with_due_jobs(), &memory);
    let before = owner.roots().clone();
    let mut sink = p.clone();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 2_000_000, no_stop).unwrap();
    let mut tx =
        ExecutionTransaction::begin(parent(before), [7; 32], &p, &memory, limits()).unwrap();
    let control =
        IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAX_OWNED).unwrap();
    let frame = TickFrame::begin(&owner, &control).unwrap();

    let b = sample_binding();
    let mut multi = MultiStagePagedRulePort::new(frame.agents.projection_base(), 1 << 20);
    let fw_rows = multi
        .freeze_group(&frame, &b, &factory_wear_source_descriptor_v1(), 16, 8)
        .expect("factory-wear freeze");
    assert_eq!(fw_rows.row_count(), 0);
    assert_eq!(multi.factory_wear.freeze_calls, 1);
    assert_eq!(multi.transit_loss.freeze_calls, 0);

    let tl_rows = multi
        .freeze_group(&frame, &b, &transit_loss_source_descriptor_v1(), 16, 8)
        .expect("transit-loss freeze");
    assert_eq!(tl_rows.row_count(), 3);
    assert_eq!(multi.transit_loss.freeze_calls, 1);

    let unknown = RuleDescriptorRefV1 {
        id: "domain.unknown".into(),
        version: "v1".into(),
        hash: [0x99; 32],
    };
    assert_eq!(
        multi.freeze_group(&frame, &b, &unknown, 16, 8),
        Err(PortError::Refused)
    );

    let d1 = frame
        .contribute(|c| {
            RuntimeRuleDomainPort::<
                crate::world::paged_actions::tests::Pages,
                crate::world::paged_actions::tests::Pages,
                _,
            >::candidate_overlay_digest(&multi, c)
        })
        .unwrap();
    let d2 = frame
        .contribute(|c| {
            RuntimeRuleDomainPort::<
                crate::world::paged_actions::tests::Pages,
                crate::world::paged_actions::tests::Pages,
                _,
            >::candidate_overlay_digest(&multi, c)
        })
        .unwrap();
    assert_eq!(d1, d2);
}
