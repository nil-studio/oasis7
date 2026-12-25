//! Real-WASM (`rule_factory_wear_v0_1_0.bin` via DistFS CAS) shadow equivalence,
//! governed activation / upgrade / `"v0"` rollback, Stage S1 / resume / replay,
//! fail-closed non-fallback, and 37-module legacy compatibility suite (`#9175`,
//! `Active-Path-Impact: None`).

#![cfg_attr(not(feature = "test_tier_full"), allow(dead_code, unused_imports))]

#[path = "paged_tick_factory_wear_shadow_fixture.rs"]
pub(in crate::world) mod shadow_fixture;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::{
    incremental_execution::ExecutionTransaction, incremental_value::ValueNodeWriter,
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use oasis7_wasm_abi::rule_plan::RuleBatchLimitsV1;
use oasis7_wasm_orchestrator::PortError;
use oasis7_world_state::{
    agent_cell::AgentCell, agent_state::AgentState, control_page_cbor::ControlPageContext,
};
use shadow_fixture::{
    GENESIS_ACTIVATION, GovernedFactoryWearFixture, METERING_H1,
    attach_factory_durability_subscriber, mk_factory, mk_pending_job, shadow_prologue_budget,
    temp_distfs_dir,
};

use super::super::{
    RulePlanPrologueFailure, RulePlanPrologueMode,
    tests::{MAX_OWNED, bootstrap_paged_owner, raw_worker, with_installed_worker},
    verify_replayed_rule_plan_evidence,
};
use super::*;
use crate::{
    Action, CausedBy, DomainEvent, MaterialLedgerId, WorldEventBody,
    rule_builtin_wasm_artifact::{
        RULE_FACTORY_WEAR_RELEASE_SIGNER_NODE_ID, RULE_FACTORY_WEAR_RELEASE_SIGNER_PUBLIC_KEY_HEX,
        RULE_FACTORY_WEAR_V0_1_0_VERSION, RULE_FACTORY_WEAR_V1_MODULE_ID,
        hydrate_rule_factory_wear_v0_1_0_to_distfs, verify_rule_factory_wear_v0_1_0_in_distfs,
    },
    world::{
        ActiveRuleBinding, PagedCommandLimits, PagedReplayLimits, World,
        capability_authorization_command_stage::IndexedCommandControl,
        paged_actions::{
            commands::authorization::tick::TickFrame,
            tests::{limits, no_stop, parent, quota, work},
        },
        paid_rule_budget_scope::runtime_adapter::PaidRuleFailureKind,
        rules::factory_wear_rule_adapter::{
            FactoryWearPlanNodeConfig, build_factory_wear_v1_rule_plan,
        },
    },
};

#[test]
#[cfg(feature = "test_tier_full")]
fn paged_and_ordinary_shadow_parity_cover_fifo_823500_event_ids_41_43_duplicates_and_4500_four_tick_vector()
 {
    with_installed_worker(|memory, worker_file| {
        let distfs_dir = temp_distfs_dir("shadow_parity");
        // Seed a pre-existing historical DistFS index entry and verify hydration
        // preserves it alongside the 37 M1/M4/M5 builtin module manifests!
        fs::write(
            distfs_dir.join("module_hash_index.txt"),
            format!("m4.economy.factory {}\n", "ab".repeat(32)),
        )
        .unwrap();
        let hydrate_report = hydrate_rule_factory_wear_v0_1_0_to_distfs(&distfs_dir).unwrap();
        assert_eq!(hydrate_report.preserved_index_entries, 1);
        assert_eq!(
            verify_rule_factory_wear_v0_1_0_in_distfs(&distfs_dir).unwrap(),
            hydrate_report
        );

        let m1_ids: Vec<&str> = include_str!("artifacts/m1_builtin_module_ids.txt")
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        let m4_ids: Vec<&str> = include_str!("artifacts/m4_builtin_module_ids.txt")
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        let m5_ids: Vec<&str> = include_str!("artifacts/m5_builtin_module_ids.txt")
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        assert_eq!(m4_ids.len(), 22);
        assert_eq!(m1_ids.len() + m4_ids.len() + m5_ids.len(), 37);
        assert!(!m4_ids.contains(&RULE_FACTORY_WEAR_V1_MODULE_ID));

        // 1. Canonical paged & untouched-world shadow parity with:
        //    - `next_event_id = 41`,
        //    - `factory-a` (`800_000` ppm, 1 pending job -> `-1_500` wear, event ID `41`),
        //    - `factory-idle-exempt` (`800_000` ppm, `maintenance = 0` -> zero loss, NO event ID!),
        //    - `factory-z` (`800_000` ppm, 0 jobs -> `-1_000` wear, event ID `42`),
        //    - `post_event` subscriber emitting `ModuleEmitted` (`43` and `44`),
        //    - legacy `world.state.materials["hardware_part"] = 3` normalized during prologue,
        //    - FIFO `MaintainFactory` on `factory-a` (`800_000 - 1_500 + 25_000 = 823_500` ppm,
        //      consuming 1 `hardware_part` -> remaining balance `2`)!
        let mut untouched_native_world = World::new();
        untouched_native_world.next_event_id = 41;
        untouched_native_world.state.factories = BTreeMap::from([
            (
                "factory-z".into(),
                mk_factory("factory-z", 800_000, 1, 2, 0),
            ),
            (
                "factory-exempt".into(),
                mk_factory("factory-exempt", 800_000, 0, 2, 0),
            ),
            (
                "factory-a".into(),
                mk_factory("factory-a", 800_000, 1, 2, 0),
            ),
        ]);
        untouched_native_world
            .state
            .pending_recipe_jobs
            .insert(7, mk_pending_job(7, "factory-a", 1));
        untouched_native_world.state.agents.insert(
            "builder".into(),
            AgentCell::new(AgentState::new("builder", GeoPos::new(0, 0, 0)), 0),
        );
        untouched_native_world
            .state
            .material_ledgers
            .remove(&MaterialLedgerId::World);
        untouched_native_world
            .state
            .materials
            .insert("hardware_part".into(), 3);
        attach_factory_durability_subscriber(&mut untouched_native_world);
        untouched_native_world.submit_action(Action::MaintainFactory {
            operator_agent_id: "builder".into(),
            factory_id: "factory-a".into(),
            parts: 1,
        });

        let fx = GovernedFactoryWearFixture::build_from_distfs(
            &untouched_native_world,
            &distfs_dir,
            8,
            4,
            1,
        );
        let binding_h1 = fx.mint_binding_at(memory, 1, 1);
        let budget = shadow_prologue_budget();
        let mut exec_world_h1 = fx.world_at(1).clone();
        exec_world_h1.journal.events.clear();
        exec_world_h1.next_event_id = 41;
        let (owner, p) = bootstrap_paged_owner(exec_world_h1, memory);
        let before_roots = owner.roots().clone();
        let template_stop = AtomicBool::new(false);
        let template_worker = raw_worker(worker_file, &template_stop);
        let cfg = PagedShadowComparisonConfig {
            memory,
            io_quota: quota(),
            cbor_work: work(),
            work_visits: 8_000_000,
            tx_limits: limits(),
            budget: &budget,
            drain_fifo: true,
            maximum: MAX_OWNED,
        };
        let report =
            compare_paged_factory_wear_shadow_tick(&owner, &p, &binding_h1, &cfg, &template_worker)
                .expect("paged shadow comparison must succeed");

        assert!(report.business_equivalent);
        assert_eq!(report.prefix_state_root, report.governed_prefix_state_root);
        assert_eq!(report.events, report.governed_events);
        assert_eq!(
            report.factory_durabilities.get("factory-a"),
            Some(&823_500),
            "800_000 - 1_500 wear + 25_000 MaintainFactory repair must equal 823_500"
        );
        assert_eq!(
            report.factory_durabilities.get("factory-exempt"),
            Some(&800_000)
        );
        assert_eq!(report.factory_durabilities.get("factory-z"), Some(&799_000));
        assert_eq!(report.world_hardware_parts, 2);
        assert!(report.remaining_fifo_front.is_none());
        // Live owner remained 100% untouched (`Active-Path-Impact: None`)!
        assert_eq!(owner.roots(), &before_roots);
        assert!(owner.state().world.journal.events.is_empty());

        // Event ID allocation invariant:
        // - `41`: `factory-a` `FactoryDurabilityChanged` (`800_000 -> 798_500`, `caused_by == None`)
        // - `42`: `factory-z` `FactoryDurabilityChanged` (`800_000 -> 799_000`, `caused_by == None`)
        //   (`factory-exempt` produced 0 loss and consumed ZERO event IDs!)
        // - `43`: subscriber `ModuleEmitted` for `41` (allocated AFTER both originals `41` & `42`!)
        // - `44`: subscriber `ModuleEmitted` for `42`
        // - `45`/`46`: FIFO `MaintainFactory` (`ActionAccepted` + `FactoryMaintained { durability_ppm: 823_500 }`)
        assert_eq!(report.events[0].id, 41);
        assert!(report.events[0].caused_by.is_none());
        assert!(matches!(
            &report.events[0].body,
            WorldEventBody::Domain(DomainEvent::FactoryDurabilityChanged {
                factory_id,
                previous_durability_ppm: 800_000,
                durability_ppm: 798_500,
                ..
            }) if factory_id == "factory-a"
        ));
        assert_eq!(report.events[1].id, 42);
        assert!(report.events[1].caused_by.is_none());
        assert!(matches!(
            &report.events[1].body,
            WorldEventBody::Domain(DomainEvent::FactoryDurabilityChanged {
                factory_id,
                previous_durability_ppm: 800_000,
                durability_ppm: 799_000,
                ..
            }) if factory_id == "factory-z"
        ));
        assert_eq!(report.events[2].id, 43);
        assert!(matches!(
            &report.events[2].body,
            WorldEventBody::ModuleEmitted(_)
        ));
        assert!(report.events.iter().any(|ev| matches!(
            (&ev.caused_by, &ev.body),
            (
                Some(CausedBy::Action(_)),
                WorldEventBody::Domain(DomainEvent::FactoryMaintained {
                    durability_ppm: 823_500,
                    consumed_parts: 1,
                    consume_ledger: MaterialLedgerId::World,
                    ..
                })
            )
        )));

        // Provenance delta is strictly isolated to governed activation/execution receipt!
        assert_eq!(report.provenance_delta.activation_id, fx.h1.activation_id);
        assert_eq!(report.provenance_delta.frozen_rows, 3);
        assert_eq!(report.provenance_delta.wasm_calls, 1);
        assert!(report.provenance_delta.total_fuel_used > 0);
        assert_eq!(report.provenance_delta.original_events, 2);
        assert_eq!(report.provenance_delta.post_event_routes, 2);

        // Also compare against the untouched pre-registration `NativeV0` `World`!
        let (untouched_owner, up) = bootstrap_paged_owner(untouched_native_world.clone(), memory);
        let untouched_events = {
            let mut sink = up.clone();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut q, work(), 8_000_000, no_stop).unwrap();
            let mut tx = ExecutionTransaction::begin(
                parent(untouched_owner.roots().clone()),
                [8; 32],
                &up,
                memory,
                limits(),
            )
            .unwrap();
            let control =
                IndexedCommandControl::new(&mut tx, &up, &mut sink, &mut ctx, 8192, MAX_OWNED)
                    .unwrap();
            let stop = AtomicBool::new(false);
            let mut w = raw_worker(worker_file, &stop);
            let phase = TickFrame::begin_before_fifo(
                &untouched_owner,
                &control,
                FactoryDepreciationRoute::WithModules(&mut w),
                MAX_OWNED,
            )
            .unwrap_or_else(|_| panic!("untouched native begin_before_fifo failed"));
            let Ok(mut drained) = phase.drain_native_fifo(&mut w, MAX_OWNED) else {
                panic!("untouched native drain_native_fifo failed");
            };
            let snap = capture_frame_snapshot(&mut drained.frame, &control, MAX_OWNED).unwrap();
            assert_eq!(snap.factory_durabilities, report.factory_durabilities);
            assert_eq!(snap.world_hardware_parts, report.world_hardware_parts);
            snap.events
        };
        assert_eq!(untouched_events, report.governed_events);

        // 2. Duplicate embedded `factory_id` across batch boundaries (`batch_rows = 1` at H=2 vs `4` at H=1)!
        let mut dup_world = World::new();
        let mut dup_first = mk_factory("dup-factory", 900_000, 2, 2, 0);
        let mut dup_second = mk_factory("dup-factory", 700_000, 1, 2, 0);
        dup_first.site_id = "site-dup-1".into();
        dup_second.site_id = "site-dup-2".into();
        dup_world.state.factories = BTreeMap::from([
            ("outer-b".into(), dup_second),
            ("outer-a".into(), dup_first),
        ]);
        let dup_fx =
            GovernedFactoryWearFixture::build_from_distfs(&dup_world, &distfs_dir, 8, 4, 1);
        let dup_h1 = dup_fx.mint_binding_at(memory, 1, 2);
        let dup_h2 = dup_fx.mint_binding_at(memory, 2, 2);
        let (dup_owner1, dp1) = bootstrap_paged_owner(dup_fx.world_at(1).clone(), memory);
        let (dup_owner2, dp2) = bootstrap_paged_owner(dup_fx.world_at(2).clone(), memory);
        let no_fifo_cfg = PagedShadowComparisonConfig {
            io_quota: quota(),
            cbor_work: work(),
            drain_fifo: false,
            ..cfg
        };
        let rep_b4 = compare_paged_factory_wear_shadow_tick(
            &dup_owner1,
            &dp1,
            &dup_h1,
            &no_fifo_cfg,
            &template_worker,
        )
        .unwrap();
        let rep_b1 = compare_paged_factory_wear_shadow_tick(
            &dup_owner2,
            &dp2,
            &dup_h2,
            &no_fifo_cfg,
            &template_worker,
        )
        .unwrap();
        assert!(rep_b4.business_equivalent);
        assert!(rep_b1.business_equivalent);
        assert_eq!(rep_b4.provenance_delta.wasm_calls, 1);
        assert_eq!(rep_b1.provenance_delta.wasm_calls, 2);
        assert_eq!(rep_b4.factory_durabilities, rep_b1.factory_durabilities);
        assert_eq!(rep_b4.events.len(), 2);
        assert_eq!(rep_b1.events.len(), 2);
        let h1_base_id = dup_fx.world_at(1).journal.events.len() as u64 + 1;
        let h2_base_id = dup_fx.world_at(2).journal.events.len() as u64 + 1;
        for (idx, (ev_b4, ev_b1)) in rep_b4.events.iter().zip(&rep_b1.events).enumerate() {
            assert_eq!(ev_b4.id, h1_base_id + idx as u64);
            assert_eq!(ev_b1.id, h2_base_id + idx as u64);
            assert_eq!(ev_b4.time, ev_b1.time);
            assert_eq!(ev_b4.caused_by, ev_b1.caused_by);
            assert_eq!(ev_b4.body, ev_b1.body);
        }

        // 3. 4-tick `1000 / 1500 / 1000 / 1000 = 4500` ppm vector in BOTH paged & ordinary shadow modes!
        let mut rolling = World::new();
        rolling.state.factories.insert(
            "f-four-tick".into(),
            mk_factory("f-four-tick", 800_000, 1, 2, 0),
        );
        let expected_losses = [1_000_i64, 1_500, 1_000, 1_000];
        let mut cumulative_loss = 0_i64;
        for (tick_idx, &loss) in expected_losses.iter().enumerate() {
            rolling.state.pending_recipe_jobs.clear();
            if tick_idx == 1 {
                rolling.state.pending_recipe_jobs.insert(
                    99,
                    mk_pending_job(99, "f-four-tick", rolling.state.time + 2),
                );
            }
            let tick_fx =
                GovernedFactoryWearFixture::build_from_distfs(&rolling, &distfs_dir, 4, 4, 1);
            let tick_binding = tick_fx.mint_binding_at(memory, 1, 1);
            let (tick_owner, tp) = bootstrap_paged_owner(tick_fx.world_at(1).clone(), memory);
            let tick_rep = compare_paged_factory_wear_shadow_tick(
                &tick_owner,
                &tp,
                &tick_binding,
                &no_fifo_cfg,
                &template_worker,
            )
            .unwrap();
            assert!(tick_rep.business_equivalent);
            cumulative_loss += loss;
            let expected_ppm = 800_000 - cumulative_loss;
            assert_eq!(
                tick_rep.factory_durabilities.get("f-four-tick"),
                Some(&expected_ppm)
            );

            let staged_bodies: Vec<WorldEventBody> = tick_rep
                .governed_events
                .iter()
                .map(|e| e.body.clone())
                .collect();
            let (ord_rep, next_world) =
                compare_ordinary_factory_wear_shadow_prologue(&rolling, &staged_bodies, None, None)
                    .unwrap();
            assert!(ord_rep.business_equivalent);
            assert_eq!(
                ord_rep.governed_factory_durabilities.get("f-four-tick"),
                Some(&expected_ppm)
            );
            rolling = next_world;
        }
        assert_eq!(cumulative_loss, 4_500);
        assert_eq!(
            rolling.state.factories["f-four-tick"].durability_ppm,
            795_500
        );

        // 4. Spatially configured `FragmentMaterialKind::Metal` (`30,000` bps = `3x` wear)
        //    native-oracle shadow comparison:
        //    - `f-metal-idle` (`800_000` ppm, `maintenance = 1`, `site-metal`) loses `3,000` ppm
        //      (`800_000 -> 797_000`) in BOTH `NativeV0` and `GovernedPlan` (`rule_factory_wear_v0_1_0.bin`)!
        //    - `f-metal-low` (`2,200` ppm, `maintenance = 1`, `site-metal`) clamps cleanly to `0` ppm
        //      (`2,200 -> 0`) in BOTH `NativeV0` and `GovernedPlan`!
        let mut spatial_world = World::new();
        spatial_world
            .bind_site_fragment_environment(
                serde_json::from_str(
                    r#"{"site_id":"site-metal","location_id":"loc-metal","chunk_coord":{"x":0,"y":0,"z":0},"material":"metal","is_micro_depot":false,"manifest_version":1}"#,
                )
                .unwrap(),
            )
            .unwrap();
        let mut f_metal_idle = mk_factory("f-metal-idle", 800_000, 1, 2, 0);
        f_metal_idle.site_id = "site-metal".into();
        let mut f_metal_low = mk_factory("f-metal-low", 2_200, 1, 2, 0);
        f_metal_low.site_id = "site-metal".into();
        spatial_world.state.factories = BTreeMap::from([
            ("f-metal-idle".into(), f_metal_idle),
            ("f-metal-low".into(), f_metal_low),
        ]);
        let spatial_fx =
            GovernedFactoryWearFixture::build_from_distfs(&spatial_world, &distfs_dir, 4, 4, 1);
        let spatial_binding = spatial_fx.mint_binding_at(memory, 1, 1);
        let (spatial_owner, sp) = bootstrap_paged_owner(spatial_fx.world_at(1).clone(), memory);
        let spatial_rep = compare_paged_factory_wear_shadow_tick(
            &spatial_owner,
            &sp,
            &spatial_binding,
            &no_fifo_cfg,
            &template_worker,
        )
        .unwrap();
        assert!(spatial_rep.business_equivalent);
        assert_eq!(
            spatial_rep.factory_durabilities.get("f-metal-idle"),
            Some(&797_000),
            "idle maintenance=1 factory on metal site must lose 3,000 ppm matching native oracle"
        );
        assert_eq!(
            spatial_rep.factory_durabilities.get("f-metal-low"),
            Some(&0)
        );
        let spatial_bodies: Vec<WorldEventBody> = spatial_rep
            .governed_events
            .iter()
            .map(|e| e.body.clone())
            .collect();
        let (spatial_ord, _) = compare_ordinary_factory_wear_shadow_prologue(
            &spatial_world,
            &spatial_bodies,
            None,
            None,
        )
        .unwrap();
        assert!(spatial_ord.business_equivalent);
        assert_eq!(
            spatial_ord
                .governed_factory_durabilities
                .get("f-metal-idle"),
            Some(&797_000)
        );
        assert_eq!(
            spatial_ord.governed_factory_durabilities.get("f-metal-low"),
            Some(&0)
        );
    });
}

#[test]
fn governed_upgrade_v0_rollback_stage_s1_resume_replay_and_fail_closed_non_fallback_hold() {
    with_installed_worker(|memory, worker_file| {
        let distfs_dir = temp_distfs_dir("lifecycle_and_faults");
        hydrate_rule_factory_wear_v0_1_0_to_distfs(&distfs_dir).unwrap();

        let mut base = World::new();
        base.state.factories = BTreeMap::from([
            (
                "factory-1".into(),
                mk_factory("factory-1", 500_000, 1, 2, 0),
            ),
            (
                "factory-2".into(),
                mk_factory("factory-2", 600_000, 2, 2, 0),
            ),
        ]);
        base.submit_action(Action::RegisterAgent {
            agent_id: "replay-agent".into(),
            pos: GeoPos::new(100, 200, 0),
        });

        let fx = GovernedFactoryWearFixture::build_from_distfs(&base, &distfs_dir, 8, 4, 1);

        // 1. H=0 (`NativeV0`), H=1 (`RulePlanV1` 1 call), H=2 (`RulePlanV1` upgrade 2 calls),
        //    H=3 (`"v0"` `NativeV0` rollback 0 WASM rule calls).
        assert!(matches!(
            fx.mint_binding_at(memory, 0, 3),
            ActiveRuleBinding::NativeV0 { activation_id, .. } if activation_id == GENESIS_ACTIVATION
        ));
        let b_h1 = fx.mint_binding_at(memory, 1, 3);
        let b_h2 = fx.mint_binding_at(memory, 2, 3);
        let b_h3 = fx.mint_binding_at(memory, 3, 3);
        assert!(matches!(
            b_h3,
            ActiveRuleBinding::NativeV0 { activation_id, .. }
                if activation_id == fx.h3_rollback.activation_id
        ));

        // 2. Skip modes (`SkipProductValidationResume` & `SkipNonAdvancingOrCommittedReplay`)
        //    invoke ZERO WASM calls even when `GovernedPlan` is active and worker points at a
        //    non-existent executable!
        let (owner_h2, p_h2) = bootstrap_paged_owner(fx.world_at(2).clone(), memory);
        let budget = shadow_prologue_budget();
        for skip_mode in [
            RulePlanPrologueMode::SkipProductValidationResume,
            RulePlanPrologueMode::SkipNonAdvancingOrCommittedReplay,
        ] {
            let mut sink = p_h2.clone();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut q, work(), 4_000_000, no_stop).unwrap();
            let mut tx = ExecutionTransaction::begin(
                parent(owner_h2.roots().clone()),
                [8; 32],
                &p_h2,
                memory,
                limits(),
            )
            .unwrap();
            let control =
                IndexedCommandControl::new(&mut tx, &p_h2, &mut sink, &mut ctx, 8192, MAX_OWNED)
                    .unwrap();
            let stop = AtomicBool::new(false);
            let mut broken_worker = RawCommandWorker {
                executable: oasis7_wasm_executor::bounded_worker::WorkerExecutableV1::FixturePath(
                    Path::new("/nonexistent/must_not_spawn_on_skip_mode"),
                ),
                ..raw_worker(worker_file, &stop)
            };
            let mut port = PagedFactoryWearRulePort::new(&owner_h2.state().world);
            let skipped = execute_paged_factory_wear_with_mode(
                &owner_h2,
                &control,
                &b_h2,
                skip_mode,
                &budget,
                &mut port,
                &mut broken_worker,
                &stop,
                MAX_OWNED,
            )
            .unwrap();
            assert!(skipped.evidence.is_none());
            assert_eq!(port.freeze_calls, 0);
            assert_eq!(port.stage_calls, 0);
            let mut frame = skipped.phase.into_tick();
            assert_eq!(frame.clock.time(), owner_h2.state().world.state.time);
            assert_eq!(
                *frame.prefix_state_root(MAX_OWNED).unwrap(),
                owner_h2.state().world.current_state_root_hash().unwrap()
            );
            assert!(
                frame
                    .commands
                    .stage
                    .as_ref()
                    .is_none_or(|s| s.private_event_count() == 0)
            );
        }

        // 3. Execute H=2 advancing tick, verify snapshot + journal suffix replay
        //    (`World::from_snapshot` & `PagedActionWorld::prepare_replay` with ZERO WASM),
        //    and verify historical Stage S1 re-execution (`target = 2, covered_through = 3`)
        //    after H=3 `"v0"` rollback reproduces the exact H=2 `evidence_digest` & `prefix_state_root`!
        let baseline_world = fx.world_at(2).clone();
        let baseline_snapshot = baseline_world.snapshot();
        let (digest_h2, plan_hash_h2, root_h2, tick_events) = {
            let mut sink = p_h2.clone();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut q, work(), 8_000_000, no_stop).unwrap();
            let mut tx = ExecutionTransaction::begin(
                parent(owner_h2.roots().clone()),
                [8; 32],
                &p_h2,
                memory,
                limits(),
            )
            .unwrap();
            let control =
                IndexedCommandControl::new(&mut tx, &p_h2, &mut sink, &mut ctx, 8192, MAX_OWNED)
                    .unwrap();
            let stop = AtomicBool::new(false);
            let mut w = raw_worker(worker_file, &stop);
            let mut port = PagedFactoryWearRulePort::new(&owner_h2.state().world);
            let out = execute_paged_factory_wear_with_mode(
                &owner_h2,
                &control,
                &b_h2,
                RulePlanPrologueMode::ExecuteAdvancingTick,
                &budget,
                &mut port,
                &mut w,
                &stop,
                MAX_OWNED,
            )
            .unwrap();
            let ev = out.evidence.as_ref().unwrap();
            assert_eq!(ev.used.calls, 2);
            let digest = ev.evidence_digest();
            let plan_hash = ev.plan_hash;
            let Ok(mut drained) = out.phase.drain_native_fifo(&mut w, MAX_OWNED) else {
                panic!("H=2 drain_native_fifo failed");
            };
            let snap = capture_frame_snapshot(&mut drained.frame, &control, MAX_OWNED).unwrap();
            (digest, plan_hash, snap.prefix_state_root, snap.events)
        };

        let mut committed_journal = baseline_world.journal.clone();
        for ev in &tick_events {
            committed_journal.events.push(ev.clone());
        }
        let from_snap = World::from_snapshot(baseline_snapshot, committed_journal.clone()).unwrap();
        assert_eq!(
            from_snap.state.factories["factory-1"].durability_ppm,
            499_000
        );
        assert_eq!(
            from_snap.state.factories["factory-2"].durability_ppm,
            598_000
        );
        assert!(from_snap.state.agents.contains_key("replay-agent"));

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
                replayed_owner.state().world.state.factories["factory-1"].durability_ppm,
                499_000
            );
            assert_eq!(
                replayed_owner.state().world.state.factories["factory-2"].durability_ppm,
                598_000
            );
        }

        // Historical Stage S1 re-execution at `target = 2, covered_through = 3` (after H=3 `"v0"` rollback):
        {
            let mut sink = p_h2.clone();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut q, work(), 8_000_000, no_stop).unwrap();
            let mut tx = ExecutionTransaction::begin(
                parent(owner_h2.roots().clone()),
                [8; 32],
                &p_h2,
                memory,
                limits(),
            )
            .unwrap();
            let control =
                IndexedCommandControl::new(&mut tx, &p_h2, &mut sink, &mut ctx, 8192, MAX_OWNED)
                    .unwrap();
            let stop = AtomicBool::new(false);
            let mut w = raw_worker(worker_file, &stop);
            let mut port = PagedFactoryWearRulePort::new(&owner_h2.state().world);
            let replayed = execute_paged_factory_wear_with_mode(
                &owner_h2,
                &control,
                &b_h2,
                RulePlanPrologueMode::ExecuteAdvancingTick,
                &budget,
                &mut port,
                &mut w,
                &stop,
                MAX_OWNED,
            )
            .unwrap();
            verify_replayed_rule_plan_evidence(
                &digest_h2,
                &plan_hash_h2,
                replayed.evidence.as_ref().unwrap(),
            )
            .unwrap();
            let Ok(mut drained) = replayed.phase.drain_native_fifo(&mut w, MAX_OWNED) else {
                panic!("replayed H=2 drain_native_fifo failed");
            };
            assert_eq!(
                *drained.frame.prefix_state_root(MAX_OWNED).unwrap(),
                root_h2
            );
        }

        // 4. Fail-closed non-fallback under missing artifact (`PortError::Refused`),
        //    logical budget shortfall (`PortError::Limit`), and cancellation (`PortError::Cancelled`)
        //    — poisoning `tx` & `ctx` and leaving zero partial state/events on `owner`!
        let mut missing_blob_world = fx.world_at(1).clone();
        missing_blob_world
            .module_artifacts
            .remove(&fx.wasm_hash_hex);
        missing_blob_world
            .module_artifact_bytes
            .remove(&fx.wasm_hash_hex);
        let (bad_owner, bp) = bootstrap_paged_owner(missing_blob_world, memory);
        {
            let before = bad_owner.roots().clone();
            let mut sink = bp.clone();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut q, work(), 4_000_000, no_stop).unwrap();
            let mut tx =
                ExecutionTransaction::begin(parent(before.clone()), [8; 32], &bp, memory, limits())
                    .unwrap();
            let control =
                IndexedCommandControl::new(&mut tx, &bp, &mut sink, &mut ctx, 8192, MAX_OWNED)
                    .unwrap();
            let stop = AtomicBool::new(false);
            let mut w = raw_worker(worker_file, &stop);
            let mut port = PagedFactoryWearRulePort::new(&bad_owner.state().world);
            let err = execute_paged_factory_wear_with_mode(
                &bad_owner,
                &control,
                &b_h1,
                RulePlanPrologueMode::ExecuteAdvancingTick,
                &budget,
                &mut port,
                &mut w,
                &stop,
                MAX_OWNED,
            )
            .err()
            .expect("missing WASM artifact must fail closed without NativeV0 fallback");
            assert!(matches!(
                err,
                RulePlanPrologueFailure::RuleAdapter(a)
                    if a.kind == PaidRuleFailureKind::Logical(PortError::Refused)
            ));
            control.with_io(|_, _, _, c| assert!(c.is_poisoned()));
            assert_eq!(bad_owner.roots(), &before);
        }

        // Budget shortfall (`calls = 1` cannot satisfy `later_bounds.fifo.calls = 2` + `1` rule call):
        {
            let mut starved = shadow_prologue_budget();
            starved.logical_limit.calls = 2;
            let mut sink = p_h2.clone();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut q, work(), 4_000_000, no_stop).unwrap();
            let mut tx = ExecutionTransaction::begin(
                parent(owner_h2.roots().clone()),
                [8; 32],
                &p_h2,
                memory,
                limits(),
            )
            .unwrap();
            let control =
                IndexedCommandControl::new(&mut tx, &p_h2, &mut sink, &mut ctx, 8192, MAX_OWNED)
                    .unwrap();
            let stop = AtomicBool::new(false);
            let mut w = raw_worker(worker_file, &stop);
            let mut port = PagedFactoryWearRulePort::new(&owner_h2.state().world);
            let err = execute_paged_factory_wear_with_mode(
                &owner_h2,
                &control,
                &b_h2,
                RulePlanPrologueMode::ExecuteAdvancingTick,
                &starved,
                &mut port,
                &mut w,
                &stop,
                MAX_OWNED,
            )
            .err()
            .expect("starved logical call budget must fail closed");
            assert!(matches!(
                err,
                RulePlanPrologueFailure::RuleAdapter(a)
                    if a.kind == PaidRuleFailureKind::Logical(PortError::Limit)
            ));
            control.with_io(|_, _, _, c| assert!(c.is_poisoned()));
        }

        // Cancellation (`stop = true` before prologue):
        {
            let mut sink = p_h2.clone();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut q, work(), 4_000_000, no_stop).unwrap();
            let mut tx = ExecutionTransaction::begin(
                parent(owner_h2.roots().clone()),
                [8; 32],
                &p_h2,
                memory,
                limits(),
            )
            .unwrap();
            let control =
                IndexedCommandControl::new(&mut tx, &p_h2, &mut sink, &mut ctx, 8192, MAX_OWNED)
                    .unwrap();
            let stop = AtomicBool::new(true);
            let mut w = raw_worker(worker_file, &stop);
            let mut port = PagedFactoryWearRulePort::new(&owner_h2.state().world);
            let err = execute_paged_factory_wear_with_mode(
                &owner_h2,
                &control,
                &b_h2,
                RulePlanPrologueMode::ExecuteAdvancingTick,
                &budget,
                &mut port,
                &mut w,
                &stop,
                MAX_OWNED,
            )
            .err()
            .expect("cancelled prologue must fail closed");
            assert!(matches!(
                err,
                RulePlanPrologueFailure::RuleAdapter(a)
                    if a.kind == PaidRuleFailureKind::Logical(PortError::Cancelled)
            ));
            control.with_io(|_, _, _, c| assert!(c.is_poisoned()));
        }

        // 5. Runtime plan-exclusivity refusal & poisoning (`execute_paged_factory_wear_with_mode`):
        //    Passing a valid non-`factory-wear` `GovernedPlan` binding refuses with
        //    `PaidRuleFailureKind::Logical(PortError::Refused)` and poisons `tx` & `ctx`.
        {
            let non_fw_fx = super::super::tests::fixture::TwoGroupGovernedWorld::build(
                super::super::tests::fixture::RuleGuestKind::AddDelta(1),
                super::super::tests::fixture::SubscriberMode::None,
            );
            let non_fw_binding = non_fw_fx.mint_binding(memory, 2);
            assert!(matches!(non_fw_binding, ActiveRuleBinding::GovernedPlan(_)));
            let mut sink = p_h2.clone();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut q, work(), 4_000_000, no_stop).unwrap();
            let mut tx = ExecutionTransaction::begin(
                parent(owner_h2.roots().clone()),
                [8; 32],
                &p_h2,
                memory,
                limits(),
            )
            .unwrap();
            let control =
                IndexedCommandControl::new(&mut tx, &p_h2, &mut sink, &mut ctx, 8192, MAX_OWNED)
                    .unwrap();
            let stop = AtomicBool::new(false);
            let mut w = raw_worker(worker_file, &stop);
            let mut port = PagedFactoryWearRulePort::new(&owner_h2.state().world);
            let err = execute_paged_factory_wear_with_mode(
                &owner_h2,
                &control,
                &non_fw_binding,
                RulePlanPrologueMode::ExecuteAdvancingTick,
                &budget,
                &mut port,
                &mut w,
                &stop,
                MAX_OWNED,
            )
            .err()
            .expect("non-factory-wear GovernedPlan must fail closed on exclusivity check");
            assert!(matches!(
                err,
                RulePlanPrologueFailure::RuleAdapter(a)
                    if a.kind == PaidRuleFailureKind::Logical(PortError::Refused)
            ));
            control.with_io(|t, _, _, c| {
                assert!(t.is_staged_branch_v1().is_err());
                assert!(c.is_poisoned());
            });
        }

        // 5e. Paid workload collection budget shortfall: 1 eligible factory + 16,384 pending
        //     recipe jobs under a tight `CanonicalCborWorkV1` visit cap (`30_000` visits)
        //     leaves `prepare_verified_plan_groups` well above `floor.visits` (`1_000`) and
        //     fails closed with `PortError::Limit` on `add_pending_workload` (`walk_visits > 32_768`)!
        {
            let mut heavy_workload = fx.world_at(2).clone();
            for i in 0..16_384u64 {
                let job_id = 10_000 + i;
                heavy_workload
                    .state
                    .pending_recipe_jobs
                    .insert(job_id, mk_pending_job(job_id, "factory-1", 99));
            }
            let (owner_heavy, p_heavy) = bootstrap_paged_owner(heavy_workload, memory);
            let mut sink = p_heavy.clone();
            let mut q = quota();
            let mut tight_work = work();
            tight_work.visits_remaining = 30_000;
            let mut ctx =
                ControlPageContext::new(memory, &mut q, tight_work, 100_000, no_stop).unwrap();
            let mut tx = ExecutionTransaction::begin(
                parent(owner_heavy.roots().clone()),
                [8; 32],
                &p_heavy,
                memory,
                limits(),
            )
            .unwrap();
            let control =
                IndexedCommandControl::new(&mut tx, &p_heavy, &mut sink, &mut ctx, 8192, MAX_OWNED)
                    .unwrap();
            let stop = AtomicBool::new(false);
            let mut w = raw_worker(worker_file, &stop);
            let mut port = PagedFactoryWearRulePort::new(&owner_heavy.state().world);
            let err = execute_paged_factory_wear_with_mode(
                &owner_heavy,
                &control,
                &b_h2,
                RulePlanPrologueMode::ExecuteAdvancingTick,
                &budget,
                &mut port,
                &mut w,
                &stop,
                MAX_OWNED,
            )
            .err()
            .expect("paid workload collection must exhaust tight visit budget");
            assert!(
                matches!(
                    err,
                    RulePlanPrologueFailure::RuleAdapter(ref a)
                        if a.kind == PaidRuleFailureKind::Logical(PortError::Limit)
                        || a.kind == PaidRuleFailureKind::Control
                ) || matches!(err, RulePlanPrologueFailure::Control(_))
            );
            assert_eq!(port.freeze_calls, 0);
            assert_eq!(port.stage_calls, 0);
        }

        // Unused helper touch check for `build_factory_wear_v1_rule_plan` exclusivity invariant:
        let plan_check = build_factory_wear_v1_rule_plan(FactoryWearPlanNodeConfig {
            system_id: FACTORY_WEAR_SYSTEM_ID.into(),
            instance_id: FACTORY_WEAR_INSTANCE_ID.into(),
            module_version: RULE_FACTORY_WEAR_V0_1_0_VERSION.into(),
            module_manifest_hash: [0x11; 32],
            wasm_hash: [0x22; 32],
            metering_schedule_hash: METERING_H1,
            max_rows: 4,
            batch_limits: RuleBatchLimitsV1 {
                rows: 4,
                input_bytes: 16_384,
                request_bytes: 524_288,
                output_bytes: 4_096,
                batches: 1,
            },
            plan_limits: fx.h1.plan_limits.clone().unwrap(),
        });
        assert_eq!(
            validate_factory_wear_plan_exclusivity(&plan_check, |_| true),
            Ok(0)
        );
        assert_eq!(
            fx.genesis_world
                .node_identity_public_key(RULE_FACTORY_WEAR_RELEASE_SIGNER_NODE_ID),
            Some(RULE_FACTORY_WEAR_RELEASE_SIGNER_PUBLIC_KEY_HEX)
        );
    });
}
