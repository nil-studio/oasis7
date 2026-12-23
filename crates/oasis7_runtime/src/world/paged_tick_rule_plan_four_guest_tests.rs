//! Four-guest real `wasm32-unknown-unknown` (`A`, `B`, `C`, `D` + `C_drop_row`)
//! end-to-end `RulePlan` DAG, negative fault-injection, and crash/recovery/replay
//! verification suite (#9173, #9172).

#[path = "paged_tick_rule_plan_four_guest_fixture.rs"]
mod four_fixture;

use super::tests::{MAX_OWNED, bootstrap_paged_owner, raw_worker, with_installed_worker};
use super::*;
use crate::{
    AgentCell, AllianceState, CausedBy, DomainEvent, WorldEventBody,
    util::sha256_hex,
    world::{
        PagedCommandLimits, PagedReplayLimits, World,
        paged_actions::tests::{limits, no_stop, parent, quota, work},
        paid_rule_budget_scope::runtime_adapter::PaidRuleFailureKind,
    },
};
use four_fixture::{
    FOUR_GUEST_PROVENANCE_JSON, FourGuestPlanConfig, FourGuestPowerDomain,
    FourGuestPowerGovernedWorld, MODULE_ID_A, MODULE_ID_B, MODULE_ID_C, MODULE_ID_C_DROP_ROW,
    MODULE_ID_D, NODE_A_WASM, NODE_B_WASM, NODE_C_DROP_ROW_WASM, NODE_C_WASM, NODE_D_WASM,
    NodeCVariant, four_guest_prologue_budget,
};
use oasis7_agent_api::world_action::{GeoPos, MaterialLedgerId};
use oasis7_formal_protocol::{
    incremental_execution::ExecutionTransaction, incremental_value::ValueNodeWriter,
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use oasis7_world_state::{
    agent_state::AgentState,
    world_rules::{ORGANIZATION_CONTINUITY_POLICY_VERSION_V1, OrganizationRegistrationV1},
};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn seed_replayable_power_organization(world: &mut World) {
    let actor = "system.rule_plan";
    let org = "org-power-grid";
    let binding = world.world_rule_binding().expect("world_rule_binding");
    world.state.agents.insert(
        actor.into(),
        AgentCell::new(AgentState::new(actor, GeoPos::new(0, 0, 0)), 0),
    );
    world.state.alliances.insert(
        org.into(),
        AllianceState {
            alliance_id: org.into(),
            members: vec![actor.into()],
            charter: String::new(),
            formed_by_agent_id: actor.into(),
            formed_at: 0,
        },
    );
    let mut materials = BTreeMap::new();
    for idx in 0..4 {
        materials.insert(format!("power-g0-r{idx}"), 10_000_000);
        materials.insert(format!("power-g1-r{idx}"), 10_000_000);
    }
    world
        .state
        .material_ledgers
        .insert(MaterialLedgerId::agent(actor), materials);
    let rules = world.state.world_rules.get_or_insert_with(Default::default);
    rules.organization_continuity.registrations.insert(
        org.into(),
        OrganizationRegistrationV1 {
            organization_id: org.into(),
            founder_id: actor.into(),
            policy_version: ORGANIZATION_CONTINUITY_POLICY_VERSION_V1,
            enabled_at_world_tick: 0,
            last_accounted_world_tick: 0,
            activity_evidence_complete_through_world_tick: 0,
            activity_evidence_paused_reason: None,
            availability_paused_reason: None,
            world_binding: binding,
            charter_hash: "four-guest-charter".into(),
            registration_receipt: "four-guest-registration".into(),
            manifest_root: crate::util::hash_json(&Vec::<String>::new()).unwrap(),
            manifest_asset_refs: BTreeSet::new(),
            designated_successors: Vec::new(),
            neutral_maintainers: Vec::new(),
            appointment_authorities: BTreeSet::new(),
            remedy_adjudicators: BTreeSet::new(),
            residual_share_bps: BTreeMap::new(),
            controller_bindings: BTreeMap::new(),
            membership_controller_bindings: BTreeMap::new(),
            activity_sources: BTreeMap::new(),
            activity_observation_started_at_world_tick: None,
            activity_close_cursor_world_tick: 0,
            activity_close_hash: None,
            activity_last_closed_event_id: None,
            activity_last_closed_event_hash: None,
        },
    );
}

fn assert_zero_wasm_custom_sections(wasm: &[u8]) {
    assert!(wasm.starts_with(b"\0asm\x01\0\0\0"), "invalid WASM header");
    let mut pos = 8usize;
    while pos < wasm.len() {
        let section_id = wasm[pos];
        assert_ne!(section_id, 0, "unstripped WASM custom section found");
        pos += 1;
        let mut len = 0usize;
        let mut shift = 0u32;
        loop {
            let byte = wasm[pos];
            pos += 1;
            len |= usize::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                break;
            }
            shift += 7;
        }
        pos = pos.checked_add(len).expect("valid WASM section length");
    }
    assert_eq!(pos, wasm.len(), "WASM section boundary mismatch");
}

#[test]
fn four_guest_wasm_fixtures_match_provenance_and_stay_excluded_from_production_releases() {
    let manifest: serde_json::Value =
        serde_json::from_str(FOUR_GUEST_PROVENANCE_JSON).expect("valid provenance JSON");
    assert_eq!(manifest["target"], "wasm32-unknown-unknown");
    assert_eq!(
        manifest["production_release_membership"],
        "excluded_test_fixture_only"
    );

    let artifacts = &manifest["artifacts"];
    for (file_name, expected_id, bytes) in [
        ("rule_plan_node_a_v1.bin", MODULE_ID_A, NODE_A_WASM),
        ("rule_plan_node_b_v1.bin", MODULE_ID_B, NODE_B_WASM),
        ("rule_plan_node_c_v1.bin", MODULE_ID_C, NODE_C_WASM),
        ("rule_plan_node_d_v1.bin", MODULE_ID_D, NODE_D_WASM),
        (
            "rule_plan_node_c_drop_row_v1.bin",
            MODULE_ID_C_DROP_ROW,
            NODE_C_DROP_ROW_WASM,
        ),
    ] {
        let entry = &artifacts[file_name];
        assert_eq!(entry["module_id"].as_str(), Some(expected_id));
        assert_eq!(entry["byte_length"].as_u64(), Some(bytes.len() as u64));
        assert_eq!(entry["sha256"].as_str(), Some(sha256_hex(bytes).as_str()));
        assert_zero_wasm_custom_sections(bytes);
        assert!(
            !bytes.windows(6).any(|w| w == b"/home/"),
            "host path leaked into {file_name}"
        );
    }

    let prod_ids: Vec<&str> = [
        include_str!("artifacts/m1_builtin_module_ids.txt"),
        include_str!("artifacts/m4_builtin_module_ids.txt"),
        include_str!("artifacts/m5_builtin_module_ids.txt"),
    ]
    .into_iter()
    .flat_map(|s| s.lines().map(str::trim).filter(|l| !l.is_empty()))
    .collect();
    for test_only_id in [
        MODULE_ID_A,
        MODULE_ID_B,
        MODULE_ID_C,
        MODULE_ID_D,
        MODULE_ID_C_DROP_ROW,
    ] {
        assert!(
            !prod_ids.contains(&test_only_id),
            "test-only 4-guest fixture {test_only_id} must not enter production builtin manifests"
        );
    }
}

#[test]
fn four_real_wasm_guests_diamond_dag_matches_canonical_vectors_and_is_batch_boundary_invariant() {
    with_installed_worker(|memory, worker_file| {
        let fx_b2 = FourGuestPowerGovernedWorld::build(FourGuestPlanConfig {
            batch_rows: 2,
            c_variant: NodeCVariant::Normal,
            second_group: false,
            audit_subscriber: true,
            with_rollback_at_h3: false,
        });

        // 1. Canonical single-row reference vector `[10, 3, 6, 5] -> [5, 2]` (`5 + 2 == 7`).
        {
            let binding = fx_b2.mint_binding(memory, 1);
            let (owner, p) = bootstrap_paged_owner((*fx_b2.target_world).clone(), memory);
            let before = owner.roots().clone();
            let mut sink = p.clone();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut q, work(), 8_000_000, no_stop).unwrap();
            let mut tx =
                ExecutionTransaction::begin(parent(before), [8; 32], &p, memory, limits()).unwrap();
            let control =
                IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAX_OWNED)
                    .unwrap();
            let stop = AtomicBool::new(false);
            let mut worker = raw_worker(worker_file, &stop);
            let mut domain = FourGuestPowerDomain::new(vec![[10, 3, 6, 5]]);
            let outcome = TickFrame::begin_before_fifo_with_rule_binding(
                &owner,
                &control,
                &binding,
                &four_guest_prologue_budget(),
                &mut domain,
                &mut worker,
                &stop,
                MAX_OWNED,
            )
            .unwrap();
            assert_eq!(domain.staged_g0_rows, vec![(5, 2)]);
            let ev = outcome.evidence.as_ref().unwrap();
            assert_eq!(ev.call_receipts.len(), 4);
            assert_eq!(ev.used.calls, 4);
            assert_eq!(ev.used.original_events, 1);
            for (idx, expected_node) in ["node_a", "node_b", "node_c", "node_d"]
                .into_iter()
                .enumerate()
            {
                assert_eq!(ev.call_receipts[idx].node_id, expected_node);
                assert!(ev.call_receipts[idx].delivery.usage.fuel_used > 0);
                assert_eq!(
                    ev.call_receipts[idx].logical.fuel,
                    ev.call_receipts[idx].delivery.usage.fuel_used
                );
            }
        }

        // 2. Two-row vector `[[10, 3, 6, 5], [2, 4, 7, 9]] -> [[5, 2], [0, 0]]` across
        //    1-batch (`batch_rows = 2`, 4 calls) vs 2-batch (`batch_rows = 1`, 8 calls).
        let run_for_fixture = |fx: &FourGuestPowerGovernedWorld| {
            let binding = fx.mint_binding(memory, 1);
            let (owner, p) = bootstrap_paged_owner((*fx.target_world).clone(), memory);
            let before = owner.roots().clone();
            let mut sink = p.clone();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut q, work(), 8_000_000, no_stop).unwrap();
            let mut tx =
                ExecutionTransaction::begin(parent(before), [8; 32], &p, memory, limits()).unwrap();
            let control =
                IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAX_OWNED)
                    .unwrap();
            let stop = AtomicBool::new(false);
            let mut worker = raw_worker(worker_file, &stop);
            let mut domain = FourGuestPowerDomain::new(vec![[10, 3, 6, 5], [2, 4, 7, 9]]);
            let outcome = TickFrame::begin_before_fifo_with_rule_binding(
                &owner,
                &control,
                &binding,
                &four_guest_prologue_budget(),
                &mut domain,
                &mut worker,
                &stop,
                MAX_OWNED,
            )
            .unwrap();
            let ev = outcome.evidence.as_ref().unwrap();
            let call_count = ev.call_receipts.len();
            assert_eq!(ev.groups[0].frozen_rows, 2);
            // Row 1 `[2, 4, 7, 9]` produces `[0, 0]`, consuming ZERO business event IDs!
            assert_eq!(ev.groups[0].original_events_start, 0);
            assert_eq!(ev.groups[0].original_events_end, 1);
            assert_eq!(ev.groups[0].post_event_routes, 1);
            assert_eq!(ev.groups[0].post_group_private_events, 2);
            for receipt in &ev.call_receipts {
                assert!(receipt.delivery.usage.fuel_used > 0);
            }

            let Ok(mut drained) = outcome.phase.drain_native_fifo(&mut worker, MAX_OWNED) else {
                panic!("drain_native_fifo failed");
            };
            let root = (*drained.frame.prefix_state_root(MAX_OWNED).unwrap()).clone();
            let stage = drained.frame.commands.stage.as_ref().unwrap();
            let mut events = Vec::new();
            for i in 0..stage.private_event_count() {
                events.push(
                    stage
                        .clone_private_tick_event(&control, i, MAX_OWNED)
                        .unwrap()
                        .value()
                        .clone(),
                );
            }
            (call_count, domain.staged_g0_rows, root, events)
        };

        let fx_b1 = FourGuestPowerGovernedWorld::build(FourGuestPlanConfig {
            batch_rows: 1,
            c_variant: NodeCVariant::Normal,
            second_group: false,
            audit_subscriber: true,
            with_rollback_at_h3: false,
        });

        let baseline = memory.used();
        let (calls_b2, rows_b2, root_b2, events_b2) = run_for_fixture(&fx_b2);
        assert_eq!(memory.used(), baseline);
        let _ = &root_b2;
        if cfg!(feature = "test_tier_full") {
            let (calls_b2_again, _, root_b2_again, events_b2_again) = run_for_fixture(&fx_b2);
            assert_eq!(memory.used(), baseline);
            assert_eq!(calls_b2_again, 4);
            assert_eq!(root_b2, root_b2_again);
            assert_eq!(events_b2, events_b2_again);
        }
        let (calls_b1, rows_b1, _root_b1, events_b1) = run_for_fixture(&fx_b1);
        assert_eq!(memory.used(), baseline);

        assert_eq!(calls_b2, 4);
        assert_eq!(calls_b1, 8);
        assert_eq!(rows_b2, vec![(5, 2), (0, 0)]);
        assert_eq!(rows_b1, rows_b2);
        assert_eq!(events_b1.len(), 3);
        assert_eq!(events_b2.len(), 3);
        // Domain rule event and subsequent FIFO action event are byte-for-byte identical across batch boundaries;
        // subscriber `ModuleEmitEvent` carries identical id/time/caused_by/module_id/kind/payload (only `trace_id`
        // binds the governed `world_config_hash` which commits `batch_rows = 1` vs `batch_rows = 2`).
        assert_eq!(events_b1[0], events_b2[0]);
        assert_eq!(events_b1[2], events_b2[2]);
        assert_eq!(events_b1[1].id, events_b2[1].id);
        assert_eq!(events_b1[1].time, events_b2[1].time);
        assert_eq!(events_b1[1].caused_by, events_b2[1].caused_by);
        match (&events_b1[1].body, &events_b2[1].body) {
            (WorldEventBody::ModuleEmitted(a), WorldEventBody::ModuleEmitted(b)) => {
                assert_eq!(a.module_id, b.module_id);
                assert_eq!(a.kind, b.kind);
                assert_eq!(a.payload, b.payload);
            }
            other => panic!("expected ModuleEmitted subscriber events, got {other:?}"),
        }
        assert!(matches!(
            events_b2[0].body,
            WorldEventBody::Domain(DomainEvent::WorldRuleCommitted { action_id: 0, .. })
        ));
        assert!(matches!(events_b2[2].caused_by, Some(CausedBy::Action(_))));
    });
}

#[test]
fn two_group_four_guest_pipeline_chains_candidate_state_and_rolls_back_completely_on_real_drop_row_or_faults()
 {
    with_installed_worker(|memory, worker_file| {
        let fx = FourGuestPowerGovernedWorld::build(FourGuestPlanConfig {
            batch_rows: 2,
            c_variant: NodeCVariant::Normal,
            second_group: true,
            audit_subscriber: true,
            with_rollback_at_h3: false,
        });
        let binding = fx.mint_binding(memory, 1);

        // 1. Happy 2-group chaining: Group 0 (4-guest diamond -> `[5, 2]`) feeds Group 1
        //    (real `node_a` -> `5 - 2 = 3`), routing exact `[orig_start..orig_end)` per group.
        //    In `pr-fast`, the exact same 2-group chaining assertions are verified on the
        //    clean retry in step 3b after rollback, avoiding 5 duplicate WASM spawns.
        if cfg!(feature = "test_tier_full") {
            let (owner, p) = bootstrap_paged_owner((*fx.target_world).clone(), memory);
            let before = owner.roots().clone();
            let mut sink = p.clone();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut q, work(), 8_000_000, no_stop).unwrap();
            let mut tx =
                ExecutionTransaction::begin(parent(before), [8; 32], &p, memory, limits()).unwrap();
            let control =
                IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAX_OWNED)
                    .unwrap();
            let stop = AtomicBool::new(false);
            let mut worker = raw_worker(worker_file, &stop);
            let mut domain = FourGuestPowerDomain::new(vec![[10, 3, 6, 5], [2, 4, 7, 9]]);
            let outcome = TickFrame::begin_before_fifo_with_rule_binding(
                &owner,
                &control,
                &binding,
                &four_guest_prologue_budget(),
                &mut domain,
                &mut worker,
                &stop,
                MAX_OWNED,
            )
            .unwrap();
            assert_eq!(domain.staged_g0_rows, vec![(5, 2), (0, 0)]);
            assert_eq!(domain.staged_g1_rows, vec![3]);
            assert_eq!(domain.seen_read_points.len(), 2);
            assert_ne!(domain.seen_read_points[0], domain.seen_read_points[1]);
            let ev = outcome.evidence.as_ref().unwrap();
            assert_eq!(ev.call_receipts.len(), 5);
            assert_eq!(ev.groups[0].original_events_start, 0);
            assert_eq!(ev.groups[0].original_events_end, 1);
            assert_eq!(ev.groups[1].original_events_start, 2);
            assert_eq!(ev.groups[1].original_events_end, 3);
            assert_eq!(ev.groups[1].post_group_private_events, 4);
        }

        // 2. Real WASM `rule_plan_node_c_drop_row_v1.bin` fault injection:
        //    `A` and `B` succeed, `C_drop_row` drops 1 row -> host rejects before `D` or
        //    `stage_terminal` runs (`stage_calls == 0`), preserving roots & FIFO front.
        {
            let drop_fx = FourGuestPowerGovernedWorld::build(FourGuestPlanConfig {
                batch_rows: 2,
                c_variant: NodeCVariant::DropRow,
                second_group: false,
                audit_subscriber: true,
                with_rollback_at_h3: false,
            });
            let drop_binding = drop_fx.mint_binding(memory, 1);
            let original_pending = drop_fx.target_world.pending_actions.clone();
            let (owner, p) = bootstrap_paged_owner((*drop_fx.target_world).clone(), memory);
            let before_roots = owner.roots().clone();
            let baseline = memory.used();
            {
                let mut sink = p.clone();
                let mut q = quota();
                let mut ctx =
                    ControlPageContext::new(memory, &mut q, work(), 8_000_000, no_stop).unwrap();
                let mut tx = ExecutionTransaction::begin(
                    parent(before_roots.clone()),
                    [8; 32],
                    &p,
                    memory,
                    limits(),
                )
                .unwrap();
                let control =
                    IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAX_OWNED)
                        .unwrap();
                let stop = AtomicBool::new(false);
                let mut worker = raw_worker(worker_file, &stop);
                let mut domain = FourGuestPowerDomain::new(vec![[10, 3, 6, 5], [2, 4, 7, 9]]);
                let res = TickFrame::begin_before_fifo_with_rule_binding(
                    &owner,
                    &control,
                    &drop_binding,
                    &four_guest_prologue_budget(),
                    &mut domain,
                    &mut worker,
                    &stop,
                    MAX_OWNED,
                );
                assert!(matches!(
                    res,
                    Err(RulePlanPrologueFailure::RuleAdapter(ref e))
                        if e.kind == PaidRuleFailureKind::Logical(PortError::Limit)
                ));
                assert_eq!(domain.stage_calls, 0);
                assert!(domain.staged_g0_rows.is_empty());
            }
            assert_eq!(memory.used(), baseline);
            assert_eq!(owner.roots(), &before_roots);
            {
                let mut q = quota();
                let mut snap_ctx =
                    ControlPageContext::new(memory, &mut q, work(), 1_000_000, no_stop).unwrap();
                let snap = owner.snapshot(&mut snap_ctx, MAX_OWNED).unwrap();
                assert_eq!(
                    snap.pending_actions,
                    original_pending.into_iter().collect::<Vec<_>>()
                );
            }
            assert_eq!(memory.used(), baseline);
        }

        // 3. Missing `D` artifact, logical budget shortfall, and final-sink cancellation
        //    after Group 0's 4-guest DAG succeeded all roll back Group 0 completely,
        //    and a subsequent clean retry on the same `owner` succeeds identically.

        // 3a. Missing `node_d` artifact in live World fails closed before freezing (`freeze_calls == 0`).
        {
            let mut missing_d = (*fx.target_world).clone();
            missing_d.module_artifact_bytes.remove(&fx.node_d_wasm_hash);
            let (owner, p) = bootstrap_paged_owner(missing_d, memory);
            let before = owner.roots().clone();
            let mut sink = p.clone();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut q, work(), 8_000_000, no_stop).unwrap();
            let mut tx =
                ExecutionTransaction::begin(parent(before), [8; 32], &p, memory, limits()).unwrap();
            let control =
                IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAX_OWNED)
                    .unwrap();
            let stop = AtomicBool::new(false);
            let mut worker = raw_worker(worker_file, &stop);
            let mut domain = FourGuestPowerDomain::new(vec![[10, 3, 6, 5]]);
            let res = TickFrame::begin_before_fifo_with_rule_binding(
                &owner,
                &control,
                &binding,
                &four_guest_prologue_budget(),
                &mut domain,
                &mut worker,
                &stop,
                MAX_OWNED,
            );
            assert!(matches!(
                res,
                Err(RulePlanPrologueFailure::RuleAdapter(ref e))
                    if e.kind == PaidRuleFailureKind::Logical(PortError::Refused)
            ));
            assert_eq!(domain.freeze_calls, 0);
        }

        // 3b. Logical budget shortfall (only 3 calls permitted for a 5-call plan) &
        //     final-Group-1-sink cancellation roll back Group 0, then clean retry succeeds!
        let (owner, p) = bootstrap_paged_owner((*fx.target_world).clone(), memory);
        let before_roots = owner.roots().clone();
        let original_pending = fx.target_world.pending_actions.clone();
        let baseline = memory.used();
        {
            let mut tight_budget = four_guest_prologue_budget();
            tight_budget.logical_limit.calls = 3;
            let mut sink = p.clone();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut q, work(), 8_000_000, no_stop).unwrap();
            let mut tx = ExecutionTransaction::begin(
                parent(before_roots.clone()),
                [8; 32],
                &p,
                memory,
                limits(),
            )
            .unwrap();
            let control =
                IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAX_OWNED)
                    .unwrap();
            let stop = AtomicBool::new(false);
            let mut worker = raw_worker(worker_file, &stop);
            let mut domain = FourGuestPowerDomain::new(vec![[10, 3, 6, 5]]);
            let res = TickFrame::begin_before_fifo_with_rule_binding(
                &owner,
                &control,
                &binding,
                &tight_budget,
                &mut domain,
                &mut worker,
                &stop,
                MAX_OWNED,
            );
            assert!(
                matches!(
                    res,
                    Err(RulePlanPrologueFailure::RuleAdapter(ref e))
                        if e.kind == PaidRuleFailureKind::Logical(PortError::Limit)
                ),
                "expected logical call limit failure, got err: {:?}",
                res.as_ref().err()
            );
        }
        assert_eq!(memory.used(), baseline);
        assert_eq!(owner.roots(), &before_roots);

        if cfg!(feature = "test_tier_full") {
            let mut sink = p.clone();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut q, work(), 8_000_000, no_stop).unwrap();
            let mut tx = ExecutionTransaction::begin(
                parent(before_roots.clone()),
                [8; 32],
                &p,
                memory,
                limits(),
            )
            .unwrap();
            let control =
                IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAX_OWNED)
                    .unwrap();
            let stop = AtomicBool::new(false);
            let mut worker = raw_worker(worker_file, &stop);
            let mut domain = FourGuestPowerDomain::new(vec![[10, 3, 6, 5]]);
            domain.cancel_on_final_sink = Some(&stop);
            let res = TickFrame::begin_before_fifo_with_rule_binding(
                &owner,
                &control,
                &binding,
                &four_guest_prologue_budget(),
                &mut domain,
                &mut worker,
                &stop,
                MAX_OWNED,
            );
            assert!(matches!(
                res,
                Err(RulePlanPrologueFailure::RuleAdapter(ref e))
                    if e.kind == PaidRuleFailureKind::Logical(PortError::Cancelled)
            ));
        }
        assert_eq!(memory.used(), baseline);
        assert_eq!(owner.roots(), &before_roots);
        {
            let mut q = quota();
            let mut snap_ctx =
                ControlPageContext::new(memory, &mut q, work(), 1_000_000, no_stop).unwrap();
            let snap = owner.snapshot(&mut snap_ctx, MAX_OWNED).unwrap();
            assert_eq!(
                snap.pending_actions,
                original_pending.into_iter().collect::<Vec<_>>()
            );
        }
        assert_eq!(memory.used(), baseline);

        // Clean retry on the exact same `owner` after rolled-back failures!
        {
            let mut sink = p.clone();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut q, work(), 8_000_000, no_stop).unwrap();
            let mut tx = ExecutionTransaction::begin(
                parent(before_roots.clone()),
                [8; 32],
                &p,
                memory,
                limits(),
            )
            .unwrap();
            let control =
                IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAX_OWNED)
                    .unwrap();
            let stop = AtomicBool::new(false);
            let mut worker = raw_worker(worker_file, &stop);
            let mut domain = FourGuestPowerDomain::new(vec![[10, 3, 6, 5], [2, 4, 7, 9]]);
            let outcome = TickFrame::begin_before_fifo_with_rule_binding(
                &owner,
                &control,
                &binding,
                &four_guest_prologue_budget(),
                &mut domain,
                &mut worker,
                &stop,
                MAX_OWNED,
            )
            .unwrap();
            assert_eq!(domain.staged_g0_rows, vec![(5, 2), (0, 0)]);
            assert_eq!(domain.staged_g1_rows, vec![3]);
            assert_eq!(domain.seen_read_points.len(), 2);
            assert_ne!(domain.seen_read_points[0], domain.seen_read_points[1]);
            let ev = outcome.evidence.as_ref().unwrap();
            assert_eq!(ev.call_receipts.len(), 5);
            assert_eq!(ev.groups[0].original_events_start, 0);
            assert_eq!(ev.groups[0].original_events_end, 1);
            assert_eq!(ev.groups[1].original_events_start, 2);
            assert_eq!(ev.groups[1].original_events_end, 3);
            assert_eq!(ev.groups[1].post_group_private_events, 4);
        }
        assert_eq!(memory.used(), baseline);
    });
}

#[test]
fn recovery_resume_committed_journal_replay_and_historical_stage_s1_reexecution_preserve_zero_duplicate_wasm()
 {
    with_installed_worker(|memory, worker_file| {
        let fx = FourGuestPowerGovernedWorld::build(FourGuestPlanConfig {
            batch_rows: 2,
            c_variant: NodeCVariant::Normal,
            second_group: false,
            audit_subscriber: true,
            with_rollback_at_h3: true,
        });

        // 1. ProductValidationResume (`resume_after_product_validation_intent == true`) and
        //    non-advancing Stage S1 / committed replay (`advance_tick == false` / `replaying == true`)
        //    must invoke ZERO WASM calls and ZERO domain freeze/stage even when artifacts are absent!
        {
            let binding_h1 = fx.mint_binding(memory, 1);
            let mut stripped_world = (*fx.target_world).clone();
            stripped_world
                .module_artifact_bytes
                .remove(&fx.node_a_wasm_hash);
            let (owner, p) = bootstrap_paged_owner(stripped_world, memory);
            for mode in [
                RulePlanPrologueMode::select(true, true, false),
                RulePlanPrologueMode::select(false, false, false),
                RulePlanPrologueMode::select(true, false, true),
            ] {
                assert!(!mode.should_execute_prologue());
                let before = owner.roots().clone();
                let mut sink = p.clone();
                let mut q = quota();
                let mut ctx =
                    ControlPageContext::new(memory, &mut q, work(), 4_000_000, no_stop).unwrap();
                let mut tx =
                    ExecutionTransaction::begin(parent(before), [8; 32], &p, memory, limits())
                        .unwrap();
                let control =
                    IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAX_OWNED)
                        .unwrap();
                let stop = AtomicBool::new(false);
                let mut worker = raw_worker(worker_file, &stop);
                let mut domain = FourGuestPowerDomain::new(vec![[10, 3, 6, 5]]);
                let outcome = TickFrame::begin_before_fifo_with_rule_binding_and_mode(
                    &owner,
                    &control,
                    &binding_h1,
                    mode,
                    &four_guest_prologue_budget(),
                    &mut domain,
                    &mut worker,
                    &stop,
                    MAX_OWNED,
                )
                .unwrap();
                assert!(outcome.evidence.is_none());
                assert_eq!(domain.freeze_calls, 0);
                assert_eq!(domain.stage_calls, 0);
                let mut frame = outcome.phase.into_tick();
                assert_eq!(frame.clock.time(), owner.state().world.state.time);
                assert_eq!(
                    *frame.prefix_state_root(MAX_OWNED).unwrap(),
                    owner.state().world.current_state_root_hash().unwrap()
                );
                assert!(
                    frame
                        .commands
                        .stage
                        .as_ref()
                        .is_none_or(|s| s.private_event_count() == 0)
                );
            }
        }

        // 2. Committed Snapshot + Journal Suffix Replay (`World::from_snapshot` &
        //    `PagedActionWorld::prepare_replay`): execute the 4-guest tick at height 2,
        //    record the committed journal suffix, then replay from the pre-tick baseline
        //    snapshot with ZERO WASM worker and prove identical state & journal!
        let binding_h2 = fx.mint_binding(memory, 2);
        assert!(matches!(binding_h2, ActiveRuleBinding::GovernedPlan(_)));

        let baseline_world = (*fx.target_world).clone();
        let baseline_snapshot = baseline_world.snapshot();

        let (digest_h2, plan_hash_h2, root_h2, tick_events) = {
            let (owner, p) = bootstrap_paged_owner(baseline_world.clone(), memory);
            let before = owner.roots().clone();
            let mut sink = p.clone();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut q, work(), 8_000_000, no_stop).unwrap();
            let mut tx =
                ExecutionTransaction::begin(parent(before), [8; 32], &p, memory, limits()).unwrap();
            let control =
                IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAX_OWNED)
                    .unwrap();
            let stop = AtomicBool::new(false);
            let mut worker = raw_worker(worker_file, &stop);
            let mut domain = FourGuestPowerDomain::new(vec![[10, 3, 6, 5], [2, 4, 7, 9]]);
            let outcome = TickFrame::begin_before_fifo_with_rule_binding(
                &owner,
                &control,
                &binding_h2,
                &four_guest_prologue_budget(),
                &mut domain,
                &mut worker,
                &stop,
                MAX_OWNED,
            )
            .unwrap();
            let ev = outcome.evidence.as_ref().unwrap();
            let digest = ev.evidence_digest();
            let plan_hash = ev.plan_hash;
            let Ok(mut drained) = outcome.phase.drain_native_fifo(&mut worker, MAX_OWNED) else {
                panic!("drain_native_fifo failed");
            };
            let root = (*drained.frame.prefix_state_root(MAX_OWNED).unwrap()).clone();
            let stage = drained.frame.commands.stage.as_ref().unwrap();
            let mut events = Vec::new();
            for i in 0..stage.private_event_count() {
                events.push(
                    stage
                        .clone_private_tick_event(&control, i, MAX_OWNED)
                        .unwrap()
                        .value()
                        .clone(),
                );
            }
            (digest, plan_hash, root, events)
        };

        // Materialize the committed tick journal onto a hot reference `World` via
        // `World::from_snapshot` (zero WASM calls!) and via `PagedActionWorld::prepare_replay`!
        let mut committed_journal = baseline_world.journal.clone();
        for ev in &tick_events {
            committed_journal.events.push(ev.clone());
        }
        let recovered_from_snapshot =
            World::from_snapshot(baseline_snapshot.clone(), committed_journal.clone()).unwrap();
        assert!(
            recovered_from_snapshot
                .state
                .agents
                .contains_key("fifo-four-guest-alice")
        );
        assert_eq!(recovered_from_snapshot.journal, committed_journal);

        {
            let replay_mem = MemoryBudget::new(256 << 20, 0).unwrap();
            let (cold, rp) = bootstrap_paged_owner(baseline_world.clone(), &replay_mem);
            let p_tx = parent(cold.roots().clone());
            let fence = p_tx.fence().unwrap();
            let mut tx =
                ExecutionTransaction::begin(p_tx, [8; 32], &rp, &replay_mem, limits()).unwrap();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(&replay_mem, &mut q, work(), 4_000_000, no_stop).unwrap();
            let prepared = cold
                .prepare_replay(
                    &mut tx,
                    &mut rp.clone(),
                    &mut ctx,
                    &committed_journal,
                    PagedReplayLimits {
                        maximum_event_encoded_bytes: 2 << 20,
                        maximum_event_owned_bytes: 8 << 20,
                        command: PagedCommandLimits {
                            maximum_grant_owned_bytes: 8 << 20,
                            maximum_effect_original_bytes: 2 << 20,
                        },
                    },
                )
                .unwrap();
            let guard = tx.guard();
            let sealed = tx
                .seal_with_binding(&guard, &fence, prepared.simulation_tick())
                .unwrap();
            for node in &sealed.transition().new_nodes {
                rp.clone()
                    .put_node(
                        *blake3::hash(&node.bytes).as_bytes(),
                        replay_mem
                            .reserve(node.bytes.len(), MemoryClass::Ordinary)
                            .unwrap()
                            .retain(node.bytes.clone()),
                    )
                    .unwrap();
            }
            let replayed_owner = prepared
                .qualify(
                    sealed.binding(),
                    &sealed.transition().record.after,
                    &mut ctx,
                )
                .unwrap()
                .install();
            assert_eq!(replayed_owner.state().world.journal, committed_journal);
            assert_eq!(
                replayed_owner.state().world.state.agents,
                recovered_from_snapshot.state.agents
            );
            assert_eq!(
                replayed_owner.state().world.state.world_rules,
                recovered_from_snapshot.state.world_rules
            );
        }

        // 3. Governance announces a `RulePlanV1 -> NativeV0` rollback included at height 2
        //    and effective at height 3: height 3 resolves to `NativeV0`, while crash / Stage S1
        //    physical re-execution of historical height 2 (with the rollback transition already
        //    present in history!) stays pinned to historical Activation V1 (`fx.activation_id`)
        //    and reproduces `digest_h2` & `root_h2`!
        let binding_h3 = fx.mint_binding(memory, 3);
        assert!(matches!(
            binding_h3,
            ActiveRuleBinding::NativeV0 { activation_id, .. }
                if Some(activation_id) == fx.rollback_activation_id()
        ));

        let historical_binding_h2 = fx.mint_binding(memory, 2);
        match &historical_binding_h2 {
            ActiveRuleBinding::GovernedPlan(plan) => {
                assert_eq!(plan.activation_id(), fx.activation_id);
                assert_eq!(plan.plan_hash(), plan_hash_h2);
            }
            ActiveRuleBinding::NativeV0 { .. } => {
                panic!("historical height 2 must not drift to height 3 NativeV0 rollback");
            }
        }

        let (owner, p) = bootstrap_paged_owner(baseline_world, memory);
        let before = owner.roots().clone();
        let mut sink = p.clone();
        let mut q = quota();
        let mut ctx = ControlPageContext::new(memory, &mut q, work(), 8_000_000, no_stop).unwrap();
        let mut tx =
            ExecutionTransaction::begin(parent(before), [8; 32], &p, memory, limits()).unwrap();
        let control =
            IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAX_OWNED).unwrap();
        let stop = AtomicBool::new(false);
        let mut worker = raw_worker(worker_file, &stop);
        let mut domain = FourGuestPowerDomain::new(vec![[10, 3, 6, 5], [2, 4, 7, 9]]);
        let replayed = TickFrame::begin_before_fifo_with_rule_binding(
            &owner,
            &control,
            &historical_binding_h2,
            &four_guest_prologue_budget(),
            &mut domain,
            &mut worker,
            &stop,
            MAX_OWNED,
        )
        .unwrap();
        let replayed_ev = replayed.evidence.as_ref().unwrap();
        verify_replayed_rule_plan_evidence(&digest_h2, &plan_hash_h2, replayed_ev).unwrap();
        let Ok(mut replayed_drained) = replayed.phase.drain_native_fifo(&mut worker, MAX_OWNED)
        else {
            panic!("replayed drain_native_fifo failed");
        };
        let replayed_root = (*replayed_drained.frame.prefix_state_root(MAX_OWNED).unwrap()).clone();
        assert_eq!(replayed_root, root_h2);
    });
}
