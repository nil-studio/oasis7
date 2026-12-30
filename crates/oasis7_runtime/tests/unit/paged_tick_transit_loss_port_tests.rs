//! Unit tests for `PagedTransitLossRulePort` and `MultiStagePagedRulePort`
//! over real `TickFrame` candidates (`#10362`).

use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::rule_plan::RuleDescriptorRefV1;
use oasis7_wasm_orchestrator::{ExecutionBinding, FrozenRows, PortError};
use oasis7_world_state::control_page_cbor::ControlPageContext;

use super::{MultiStagePagedRulePort, PagedTransitLossRulePort};
use crate::{
    World,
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
            tests::{Pages, limits, no_stop, parent, quota, work},
        },
        rules::{
            factory_wear_rule_adapter::factory_wear_source_descriptor_v1,
            transit_loss_rule_adapter::{
                compute_transit_loss_v1_amount, tests::sample_due_world,
                transit_loss_sink_descriptor_v1, transit_loss_source_descriptor_v1,
            },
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

fn world_with_due_jobs() -> World {
    let mut world = sample_due_world();
    world.state.time -= 1; // TickFrame::begin advances to the ordinary fixture's read point.
    world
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
    let mut port = PagedTransitLossRulePort::new(&owner.state().world, MAX_OWNED);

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
    let mut bad_port = PagedTransitLossRulePort::new(&owner.state().world, MAX_OWNED);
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
    let mut multi = MultiStagePagedRulePort::new(&owner.state().world, 1 << 20);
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

    let digest = || {
        frame
            .contribute(|c| {
                RuntimeRuleDomainPort::<Pages, Pages, _>::candidate_overlay_digest(&multi, c)
            })
            .unwrap()
    };
    assert_eq!(digest(), digest());
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
#[path = "paged_tick_transit_loss_paid_tail_tests.rs"]
mod paid_tail;
