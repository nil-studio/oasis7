//! Active-path governed `ActiveRuleBinding` cutover tests across `World`,
//! `TickFrame`, and `Stage S1` live execution + WAL cold recovery (`#9175`).

use std::{collections::BTreeMap, path::PathBuf, sync::atomic::AtomicBool};

use ed25519_dalek::SigningKey;
use oasis7_agent_api::world_action::GeoPos;
use oasis7_cas::{LocalCasStore, verified_retention::VerifiedAssetScope};
use oasis7_formal_protocol::incremental_execution::{ExecutionTransaction, RootSetV1};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{ModuleCallFailure, ModuleCallRequest, ModuleOutput, ModuleSandbox};
use oasis7_wasm_executor::{
    WasmExecutor, WasmExecutorConfig,
    bounded_worker::{WorkerExecutableV1, WorkerLimitsV1},
};
use oasis7_world_state::{
    agent_cell::AgentCell,
    agent_state::AgentState,
    control_page_cbor::{ControlPageContext, StageS1OriginalLimits},
};

use super::super::{
    TickFrame,
    factory_depreciation::FactoryDepreciationRoute,
    rule_plan::{
        factory_wear_shadow::tests::shadow_fixture::{
            GovernedFactoryWearFixture, attach_factory_durability_subscriber, mk_factory,
            mk_pending_job, temp_distfs_dir,
        },
        tests::{MAX_OWNED, bootstrap_paged_owner, raw_worker, with_installed_worker},
    },
};
use crate::{
    Action, DomainEvent, MaterialLedgerId, World, WorldError, WorldEventBody,
    rule_builtin_wasm_artifact::{
        RULE_FACTORY_WEAR_V1_MODULE_ID, hydrate_rule_factory_wear_v0_1_0_to_distfs,
    },
    stage_s1::{
        anchored_writer::{AnchorRecoveryWork, AnchoredWriter, WalFence, WalScope},
        dedup_table::DedupTable,
        sequencer::LocalFlockSequencer,
    },
    world::{
        ActiveRuleBinding,
        capability_authorization_command_stage::IndexedCommandControl,
        paged_actions::tests::{
            Pages, bootstrap_with_roots, limits, no_stop, pages, parent, quota, work,
        },
        rule_plan_stage_dispatch::{
            OrdinaryRuleGroupTarget, PreparedRuleStagePlan, RuleStageId, StageLogicalLedger,
            execute_ordinary_rule_plan_group,
        },
        rules::factory_wear_rule_adapter::FactoryWearDomainAdapter,
        stage_s1_batch::{
            FactoryGenesis, FactoryInput, FactoryParent, FactoryProfile, FactoryStorage,
        },
        stage_s1_paid_gameplay::tests::funded_smelter,
    },
};

struct CountingSandbox {
    inner: WasmExecutor,
    rule_plan_calls: usize,
}

impl CountingSandbox {
    fn new() -> Self {
        Self {
            inner: WasmExecutor::new_for_deterministic_replay(WasmExecutorConfig::default())
                .expect("wasm executor"),
            rule_plan_calls: 0,
        }
    }
}

impl ModuleSandbox for CountingSandbox {
    fn call(&mut self, request: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
        if request.module_id == RULE_FACTORY_WEAR_V1_MODULE_ID {
            self.rule_plan_calls += 1;
        }
        self.inner.call(request)
    }
}

struct TestStageS1Storage(Pages);

impl FactoryStorage for TestStageS1Storage {
    type Visible<'a> = Pages;
    type Sink<'a> = Pages;

    fn visible<'a>(&'a mut self, _: &'a AtomicBool) -> Self::Visible<'a> {
        self.0.clone()
    }

    fn begin<'a>(
        &'a mut self,
        _: &'a AtomicBool,
        _: &'a mut dyn FnMut() -> bool,
    ) -> std::io::Result<Self::Sink<'a>> {
        Ok(self.0.clone())
    }

    fn finish(_: Self::Sink<'_>) -> std::io::Result<()> {
        Ok(())
    }
}

struct TempDirGuard(PathBuf);
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn build_cutover_base_world() -> World {
    let mut world = World::new();
    world.next_event_id = 41;
    world.state.factories = BTreeMap::from([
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
    world
        .state
        .pending_recipe_jobs
        .insert(7, mk_pending_job(7, "factory-a", 1));
    world.state.agents.insert(
        "builder".into(),
        AgentCell::new(AgentState::new("builder", GeoPos::new(0, 0, 0)), 0),
    );
    world
        .state
        .material_ledgers
        .remove(&MaterialLedgerId::World);
    world.state.materials.insert("hardware_part".into(), 3);
    attach_factory_durability_subscriber(&mut world);
    world.submit_action(Action::MaintainFactory {
        operator_agent_id: "builder".into(),
        factory_id: "factory-a".into(),
        parts: 1,
    });
    world
}

#[test]
fn ordinary_rule_group_checks_stage_before_freezing_an_empty_source() {
    with_installed_worker(|memory, _| {
        let dir = temp_distfs_dir("ordinary_stage_admission");
        hydrate_rule_factory_wear_v0_1_0_to_distfs(&dir).unwrap();
        let fx = GovernedFactoryWearFixture::build_from_distfs(&World::new(), &dir, 8, 4, 1);
        let ActiveRuleBinding::GovernedPlan(plan) = fx.mint_binding_at(memory, 1, 1) else {
            panic!("expected governed activation");
        };
        let prepared = PreparedRuleStagePlan::new(&plan).unwrap();
        let mut ledger = StageLogicalLedger::new(plan.host_usage());
        let mut sandbox = CountingSandbox::new();
        let world = fx.world_at(1);
        let forbidden =
            || -> FactoryWearDomainAdapter<'static> { panic!("rejected target opened the source") };
        let wrong = OrdinaryRuleGroupTarget {
            stage: RuleStageId::PostFifoTransit,
            group_index: 0,
            read_point_cardinality: 0,
        };

        // Manifest mismatches still take precedence over target errors.
        for other in [fx.world_at(0), fx.world_at(2)] {
            assert!(matches!(
                execute_ordinary_rule_plan_group(
                    other, &prepared, wrong, forbidden, &mut ledger, &mut sandbox,
                    |_| panic!("unexpected event count"),
                ),
                Err(WorldError::DistributedValidationFailed { reason })
                    if reason == "governed RulePlan manifest hash mismatch"
            ));
        }
        assert!(matches!(
            execute_ordinary_rule_plan_group(
                world,
                &prepared,
                wrong,
                forbidden,
                &mut ledger,
                &mut sandbox,
                |_| panic!("unexpected event count"),
            ),
            Err(WorldError::GovernancePolicyInvalid { .. })
        ));
        // Rejections leave the entire logical budget and single-use source available.
        assert_eq!(ledger, StageLogicalLedger::new(plan.host_usage()));
        let (receipt, adapter) = execute_ordinary_rule_plan_group(
            world,
            &prepared,
            OrdinaryRuleGroupTarget {
                stage: RuleStageId::PreFifo,
                ..wrong
            },
            || FactoryWearDomainAdapter::new(world, world.state.time),
            &mut ledger,
            &mut sandbox,
            |a| Ok(a.staged_event_bodies().len() as u64),
        )
        .unwrap();
        assert_eq!((receipt.calls_made, receipt.emitted_events), (0, 0));
        assert_eq!(sandbox.rule_plan_calls, 0);
        assert!(adapter.into_staged().unwrap().frozen_rows().is_empty());
    });
}

#[test]
fn ordinary_group_keeps_completed_charges_but_withholds_unfunded_results() {
    use oasis7_wasm_orchestrator::{LogicalBudgetPort, LogicalUsage};

    with_installed_worker(|memory, _| {
        let dir = temp_distfs_dir("ordinary_stage_event_limit");
        hydrate_rule_factory_wear_v0_1_0_to_distfs(&dir).unwrap();
        let mut base = build_cutover_base_world();
        base.state.time = 1;
        let fx = GovernedFactoryWearFixture::build_from_distfs(&base, &dir, 8, 4, 1);
        let ActiveRuleBinding::GovernedPlan(plan) = fx.mint_binding_at(memory, 2, 2) else {
            panic!("expected governed activation");
        };
        let prepared = PreparedRuleStagePlan::new(&plan).unwrap();
        let world = fx.world_at(2);
        let target = OrdinaryRuleGroupTarget {
            stage: RuleStageId::PreFifo,
            group_index: 0,
            read_point_cardinality: world.state.factories.len() as u64,
        };
        let limits = LogicalUsage {
            calls: 3,
            original_events: 2,
            ..plan.host_usage()
        };
        let run = |ledger: &mut StageLogicalLedger, sandbox: &mut CountingSandbox| {
            execute_ordinary_rule_plan_group(
                world,
                &prepared,
                target,
                || FactoryWearDomainAdapter::new(world, world.state.time),
                ledger,
                sandbox,
                |a| {
                    assert!(a.is_staged());
                    assert_eq!(a.staged_event_bodies().len(), 2);
                    Ok(a.staged_event_bodies().len() as u64)
                },
            )
        };

        // Earlier work consumed one event. All three batches run, but the
        // final pair of events no longer fits and no staged adapter escapes.
        let mut short = StageLogicalLedger::new(limits);
        let prior = LogicalUsage {
            original_events: 1,
            ..Default::default()
        };
        let reservation = short.reserve(prior).unwrap();
        short.settle(reservation, prior).unwrap();
        let mut sandbox = CountingSandbox::new();
        assert!(matches!(
            run(&mut short, &mut sandbox),
            Err(WorldError::DistributedValidationFailed { reason })
                if reason.contains("original_events budget exceeded")
        ));
        assert_eq!(sandbox.rule_plan_calls, 3);
        let charged = short.accounting().used();
        assert_eq!((charged.calls, charged.original_events), (3, 1));
        assert_eq!(short.accounting().outstanding(), LogicalUsage::default());

        // Replay on a fresh candidate at the exact limit. All non-event
        // debits must match the failed candidate, including wire sizes.
        let mut exact = StageLogicalLedger::new(limits);
        let (receipt, adapter) = run(&mut exact, &mut sandbox).unwrap();
        assert_eq!(sandbox.rule_plan_calls, 6);
        assert_eq!((receipt.calls_made, receipt.emitted_events), (3, 2));
        assert_eq!(
            adapter.into_staged().unwrap().staged_event_bodies().len(),
            2
        );
        assert_eq!(
            exact.accounting().used(),
            LogicalUsage {
                original_events: 2,
                ..charged
            }
        );
        assert_eq!(exact.accounting().outstanding(), LogicalUsage::default());
    });
}

#[test]
fn resumed_stage_budget_keeps_paid_calls_bytes_and_live_peak() {
    use crate::world::{
        GovernedRuleCut, GovernedRuleScope,
        rule_plan_stage_dispatch::resume::{PausedStageBudget, StageCandidate},
    };
    use oasis7_wasm_orchestrator::{LogicalBudgetPort, LogicalUsage, PortError};

    with_installed_worker(|memory, _| {
        let dir = temp_distfs_dir("ordinary_stage_pause");
        hydrate_rule_factory_wear_v0_1_0_to_distfs(&dir).unwrap();
        let mut base = build_cutover_base_world();
        base.state.time = 1;
        let fx = GovernedFactoryWearFixture::build_from_distfs(&base, &dir, 8, 4, 1);
        let ActiveRuleBinding::GovernedPlan(plan) = fx.mint_binding_at(memory, 2, 2) else {
            panic!("expected governed activation");
        };
        let prepared = PreparedRuleStagePlan::new(&plan).unwrap();
        let world = fx.world_at(2);
        let candidate = StageCandidate {
            parent: GovernedRuleCut {
                scope: GovernedRuleScope {
                    world_id: "world",
                    branch_id: "canonical",
                    profile_id: "profile-9175-factory-wear-shadow",
                },
                height: 2,
                block_hash: [0xa2; 32],
            },
            input_digest: [0x31; 32],
        };
        // Synthetic staged identity. No new on-disk record or V2 binding.
        let staged = [0x41; 32];
        let mut sandbox = CountingSandbox::new();
        let mut prefix = |ledger: &mut StageLogicalLedger| -> Result<_, WorldError> {
            let (receipt, adapter) = execute_ordinary_rule_plan_group(
                world,
                &prepared,
                OrdinaryRuleGroupTarget {
                    stage: RuleStageId::PreFifo,
                    group_index: 0,
                    read_point_cardinality: world.state.factories.len() as u64,
                },
                || FactoryWearDomainAdapter::new(world, world.state.time),
                ledger,
                &mut sandbox,
                |a| Ok(a.staged_event_bodies().len() as u64),
            )?;
            assert_eq!(
                adapter.into_staged().unwrap().staged_event_bodies().len(),
                2
            );
            Ok((receipt, staged))
        };
        let mut direct = StageLogicalLedger::new(plan.host_usage());
        let (expected, _) = prefix(&mut direct).unwrap();
        let (receipt, paused) =
            PausedStageBudget::run_prefix(&prepared, candidate, prefix).unwrap();
        assert_eq!(receipt, expected);
        let mut resumed =
            PausedStageBudget::resume_after_fifo(Some(paused), &prepared, candidate, staged)
                .unwrap();
        assert_eq!(sandbox.rule_plan_calls, 6);
        assert_eq!(direct, resumed);
        let paid = direct.accounting().used();
        assert_eq!((paid.calls, paid.original_events), (3, 2));
        assert!(paid.request_bytes > 0 && direct.accounting().reserved_live_peak() > 0);
        // The next debit would fit a fresh ledger but not the remainder.
        let remaining = plan.host_usage().calls - paid.calls;
        for ledger in [&mut direct, &mut resumed] {
            let exact = LogicalUsage {
                calls: remaining,
                ..Default::default()
            };
            assert_eq!(
                ledger.reserve(LogicalUsage {
                    calls: remaining + 1,
                    ..exact
                }),
                Err(PortError::Limit)
            );
            let reservation = ledger.reserve(exact).unwrap();
            ledger.settle(reservation, exact).unwrap();
            assert_eq!(ledger.accounting().used().calls, plan.host_usage().calls);
            assert_eq!(ledger.accounting().outstanding(), LogicalUsage::default());
        }
        assert_eq!(direct, resumed);

        // Even an empty prefix must have a complete, matching continuation.
        let pause = || {
            let (_, state) =
                PausedStageBudget::run_prefix(&prepared, candidate, |_| Ok(((), staged))).unwrap();
            Some(state)
        };
        let mut changed_parent = candidate;
        changed_parent.parent.block_hash[0] ^= 1;
        let mut changed_input = candidate;
        changed_input.input_digest[0] ^= 1;
        let ActiveRuleBinding::GovernedPlan(other) = fx.mint_binding_at(memory, 1, 1) else {
            panic!("expected earlier activation");
        };
        let other = PreparedRuleStagePlan::new(&other).unwrap();
        let ActiveRuleBinding::GovernedPlan(rebound) = fx.mint_binding_at(memory, 2, 2) else {
            panic!("expected equivalent activation");
        };
        assert_eq!(plan.plan_hash(), rebound.plan_hash());
        let rebound = PreparedRuleStagePlan::new(&rebound).unwrap();
        for (token, binding, identity, record) in [
            (pause(), &rebound, candidate, staged),
            (None, &prepared, candidate, staged),
            (pause(), &other, candidate, staged),
            (pause(), &prepared, changed_parent, staged),
            (pause(), &prepared, changed_input, staged),
            (pause(), &prepared, candidate, [0x42; 32]),
        ] {
            assert!(matches!(
                PausedStageBudget::resume_after_fifo(token, binding, identity, record),
                Err(WorldError::DistributedValidationFailed { .. })
            ));
        }
        assert!(matches!(
            PausedStageBudget::run_prefix(&prepared, candidate, |ledger| {
                let _unsettled = ledger
                    .reserve(LogicalUsage {
                        live_bytes: 1,
                        ..Default::default()
                    })
                    .unwrap();
                Ok(((), staged))
            }),
            Err(WorldError::DistributedValidationFailed { .. })
        ));
    });
}

#[test]
fn private_paid_tail_inherits_stage_remainder_across_pause() {
    check_private_paid_tail("private_paid_tail", 2, 3);
}

#[test]
fn private_paid_tail_rejects_one_missing_call_after_pause() {
    check_private_paid_tail("private_paid_tail_short_calls", 1, 3);
}

#[test]
fn private_paid_tail_rejects_one_missing_original_event_after_pause() {
    check_private_paid_tail("private_paid_tail_short_events", 2, 2);
}

fn check_private_paid_tail(fixture: &str, remaining: u64, events_left: u64) {
    use crate::world::{
        GovernedRuleCut, GovernedRuleScope,
        paid_rule_budget_scope::PaidRuleBudgetError,
        rule_plan_stage_dispatch::resume::{PausedStageBudget, StageCandidate},
        rules::transit_loss_rule_adapter::tests::paid_worker,
    };
    use oasis7_wasm_orchestrator::{LogicalBudgetPort, LogicalUsage, PortError};
    use sha2::{Digest, Sha256};

    with_installed_worker(|memory, file| {
        let dir = temp_distfs_dir(fixture);
        hydrate_rule_factory_wear_v0_1_0_to_distfs(&dir).unwrap();
        let mut base = build_cutover_base_world();
        base.state.time = 10;
        let fx = GovernedFactoryWearFixture::build_from_distfs(&base, &dir, 16, 4, 1);
        let ActiveRuleBinding::GovernedPlan(plan) = fx.mint_binding_at(memory, 2, 2) else {
            panic!("expected governed activation");
        };
        let prepared = PreparedRuleStagePlan::new(&plan).unwrap();
        let world = fx.world_at(2);
        let height = world.journal.events.len();
        // Synthetic input identity for the in-process handoff only.
        let candidate = StageCandidate {
            parent: GovernedRuleCut {
                scope: GovernedRuleScope {
                    world_id: "world",
                    branch_id: "canonical",
                    profile_id: "profile-9175-factory-wear-shadow",
                },
                height: 2,
                block_hash: [0xa2; 32],
            },
            input_digest: [0x31; 32],
        };

        let stop = AtomicBool::new(false);
        let mut worker = raw_worker(file, &stop);
        worker.limits.max_output_bytes = 65_536;
        {
            let expect_limit = remaining < 2 || events_left < 3;
            let mut sandbox = CountingSandbox::new();
            let mut prefix = |ledger: &mut StageLogicalLedger| -> Result<_, WorldError> {
                let (_, adapter) = execute_ordinary_rule_plan_group(
                    world,
                    &prepared,
                    OrdinaryRuleGroupTarget {
                        stage: RuleStageId::PreFifo,
                        group_index: 0,
                        read_point_cardinality: world.state.factories.len() as u64,
                    },
                    || FactoryWearDomainAdapter::new(world, world.state.time),
                    ledger,
                    &mut sandbox,
                    |a| Ok(a.staged_event_bodies().len() as u64),
                )?;

                let mut private = Box::new(world.clone());
                adapter
                    .into_staged()
                    .unwrap()
                    .apply_to_world_candidate(&mut private, None)?;
                assert_eq!(private.journal.events.len(), height + 2);
                let paid = ledger.accounting().used();
                assert_eq!((paid.calls, paid.original_events), (3, 2));
                // Model intervening consumption without dispatching the FIFO.
                let debit = LogicalUsage {
                    calls: plan.host_usage().calls - paid.calls - remaining,
                    original_events: plan.host_usage().original_events
                        - paid.original_events
                        - events_left,
                    ..Default::default()
                };
                let ticket = ledger.reserve(debit).unwrap();
                ledger.settle(ticket, debit).unwrap();
                // Only this private generation has due rows. Re-reading the parent
                // in the tail would silently skip the second batch.
                paid_worker::install_due_jobs(&mut private);
                let staged = (
                    &private.journal.events[height..],
                    &private.state.pending_material_transits,
                );
                let record: [u8; 32] = Sha256::digest(serde_json::to_vec(&staged).unwrap()).into();
                Ok((private, record))
            };
            let mut direct = StageLogicalLedger::new(plan.host_usage());
            let (first, record) = prefix(&mut direct).unwrap();
            let (second, paused) =
                PausedStageBudget::run_prefix(&prepared, candidate, prefix).unwrap();
            let resumed =
                PausedStageBudget::resume_after_fifo(Some(paused), &prepared, candidate, record)
                    .unwrap();
            assert_eq!(direct, resumed);
            let before = direct.accounting();
            let expected = paid_worker::run_tail(&first, &worker, memory, direct, expect_limit);
            let actual = paid_worker::run_tail(&second, &worker, memory, resumed, expect_limit);
            assert_eq!(expected, actual);
            assert_eq!(sandbox.rule_plan_calls, 6);
            if expect_limit {
                assert_eq!(actual, before);
            } else {
                assert_eq!(actual.used().calls, plan.host_usage().calls);
                assert_eq!(
                    actual.used().original_events,
                    plan.host_usage().original_events
                );
                assert_eq!(actual.reserved_live_peak(), before.reserved_live_peak());
            }
            assert_eq!(world.journal.events.len(), height);
            assert!(world.state.pending_material_transits.is_empty());
        }

        let mut io = quota();
        let mut ctx = ControlPageContext::new(memory, &mut io, work(), 2_000_000, no_stop).unwrap();
        let mut unfinished = StageLogicalLedger::new(plan.host_usage());
        let _held = unfinished
            .reserve(LogicalUsage {
                calls: 1,
                ..Default::default()
            })
            .unwrap();
        assert!(matches!(
            unfinished.into_paid_scope(&mut ctx),
            Err(PaidRuleBudgetError::Logical(PortError::Refused))
        ));
    });
}

#[test]
fn governed_cutover_executes_world_and_paged_tick_and_rolls_back_to_v0_while_failing_closed() {
    with_installed_worker(|memory, worker_file| {
        let distfs_dir = temp_distfs_dir("cutover_active_path");
        hydrate_rule_factory_wear_v0_1_0_to_distfs(&distfs_dir).unwrap();
        let base_world = build_cutover_base_world();
        let fx = GovernedFactoryWearFixture::build_from_distfs(&base_world, &distfs_dir, 8, 4, 1);

        // 1. Unactivated "v0" world executes unchanged without ActiveRuleBinding.
        let mut native_world = base_world.clone();
        let mut native_sb = CountingSandbox::new();
        native_world.step_with_modules(&mut native_sb).unwrap();
        assert_eq!(native_sb.rule_plan_calls, 0);
        assert_eq!(
            native_world.state.factories["factory-a"].durability_ppm,
            823_500
        );
        assert_eq!(
            native_world.state.factories["factory-z"].durability_ppm,
            799_000
        );

        // 2. Fail-closed checks on H=1 governed world (zero silent "v0" fallback):
        let mut unactivated_governed = fx.world_at(1).clone();
        let pre_time = unactivated_governed.state.time;
        let pre_events = unactivated_governed.journal.events.len();
        let pre_fifo = unactivated_governed.pending_actions.len();
        assert!(matches!(
            unactivated_governed.step(),
            Err(WorldError::GovernancePolicyInvalid { .. })
        ));
        let mut fail_sb = CountingSandbox::new();
        assert!(matches!(
            unactivated_governed.step_with_modules(&mut fail_sb),
            Err(WorldError::GovernancePolicyInvalid { .. })
        ));
        assert_eq!(fail_sb.rule_plan_calls, 0);
        assert_eq!(unactivated_governed.state.time, pre_time);
        assert_eq!(unactivated_governed.journal.events.len(), pre_events);
        assert_eq!(unactivated_governed.pending_actions.len(), pre_fifo);

        // Stale H=1 binding rejected on H=2 manifest:
        let stale_b1 = fx.mint_binding_at(memory, 1, 1);
        let mut world_h2 = fx.world_at(2).clone();
        assert!(matches!(
            world_h2.set_active_rule_binding(stale_b1),
            Err(WorldError::GovernancePolicyInvalid { .. })
        ));

        // 3. Governed H=1 live execution on World::step_with_modules invokes real WASM guest:
        let mut governed_world = fx.world_at(1).clone();
        governed_world.journal.events.clear();
        governed_world.next_event_id = 41;
        governed_world
            .set_active_rule_binding(fx.mint_binding_at(memory, 1, 1))
            .unwrap();
        let mut gov_sb = CountingSandbox::new();
        governed_world.step_with_modules(&mut gov_sb).unwrap();
        assert_eq!(gov_sb.rule_plan_calls, 1);
        assert_eq!(
            governed_world.state.factories["factory-a"].durability_ppm,
            823_500
        );
        assert_eq!(
            governed_world.state.factories["factory-z"].durability_ppm,
            799_000
        );
        assert_eq!(
            governed_world.ledger_material_balance(&MaterialLedgerId::World, "hardware_part"),
            2
        );
        assert!(matches!(
            &governed_world.journal.events[0].body,
            WorldEventBody::Domain(DomainEvent::FactoryDurabilityChanged { factory_id, .. })
                if factory_id == "factory-a"
        ));
        assert!(matches!(
            &governed_world.journal.events[2].body,
            WorldEventBody::ModuleEmitted(_)
        ));

        // Missing WASM artifact on governed World fails closed without consuming FIFO:
        let mut missing_blob_world = fx.world_at(1).clone();
        missing_blob_world
            .set_active_rule_binding(fx.mint_binding_at(memory, 1, 1))
            .unwrap();
        missing_blob_world
            .module_artifact_bytes
            .remove(&fx.wasm_hash_hex);
        let before_fifo = missing_blob_world.pending_actions.len();
        assert_factory_wear_cutover_err(
            &missing_blob_world.step_with_modules(&mut gov_sb),
            "missing_blob_world.step_with_modules(&mut gov_sb)",
        );
        assert_eq!(missing_blob_world.pending_actions.len(), before_fifo);

        // 4. Governed H=2 (`batch_rows = 1`, 3 rows -> 3 WASM batch calls) on PagedActionWorld
        //    via active TickFrame::begin_before_fifo:
        let mut paged_h2_world = fx.world_at(2).clone();
        paged_h2_world.journal.events.clear();
        paged_h2_world.next_event_id = 41;
        let (mut owner_h2, p_h2) = bootstrap_paged_owner(paged_h2_world, memory);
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
            assert!(matches!(
                TickFrame::begin_before_fifo(
                    &owner_h2,
                    &control,
                    FactoryDepreciationRoute::WithModules(&mut w),
                    MAX_OWNED,
                ),
                Err(
                    crate::world::capability_authorization_command_stage::event_route::EventRouteFailure::Fatal(
                        crate::world::paged_actions::PagedActionError::Invalid(
                            "governed RulePlan manifest missing VerifiedActiveRulePlan binding",
                        ),
                    )
                )
            ));
            control.with_io(|_, _, _, c| assert!(c.is_poisoned()));
        }
        owner_h2
            .set_active_rule_binding(fx.mint_binding_at(owner_h2.memory_budget(), 2, 2))
            .unwrap();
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
            let phase = TickFrame::begin_before_fifo(
                &owner_h2,
                &control,
                FactoryDepreciationRoute::WithModules(&mut w),
                MAX_OWNED,
            )
            .unwrap_or_else(|_| panic!("governed H=2 TickFrame::begin_before_fifo failed"));
            let Ok(drained) = phase.drain_native_fifo(&mut w, MAX_OWNED) else {
                panic!("governed H=2 drain_native_fifo failed");
            };
            control.with_io(|_, _, _, c| {
                assert_eq!(
                    drained
                        .frame
                        .factories
                        .read("factory-a", c)
                        .unwrap()
                        .unwrap()
                        .durability_ppm(),
                    823_500
                );
            });
        }

        // 5. Governed H=3 rollback to "v0" executes without invoking WASM factory-wear guest:
        let mut rollback_world = fx.world_at(3).clone();
        rollback_world
            .set_active_rule_binding(fx.mint_binding_at(memory, 3, 3))
            .unwrap();
        let mut rb_sb = CountingSandbox::new();
        rollback_world.step_with_modules(&mut rb_sb).unwrap();
        assert_eq!(rb_sb.rule_plan_calls, 0);
        assert_eq!(
            rollback_world.state.factories["factory-a"].durability_ppm,
            823_500
        );
    });
}

#[test]
fn governed_cutover_executes_stage_s1_batch_and_recovers_from_wal_deterministically() {
    with_installed_worker(|_, worker_file| {
        let distfs_dir = temp_distfs_dir("cutover_stage_s1");
        hydrate_rule_factory_wear_v0_1_0_to_distfs(&distfs_dir).unwrap();

        let (mut base_s1, mut intent_req) = funded_smelter();
        base_s1.state.factories.insert(
            "factory-wear-s1".into(),
            mk_factory("factory-wear-s1", 800_000, 1, 2, 0),
        );
        let fx = GovernedFactoryWearFixture::build_from_distfs(&base_s1, &distfs_dir, 8, 4, 2);
        let s1_world = fx.world_at(1).clone();

        intent_req.client_seq = 1;
        intent_req.max_tick_expiry = s1_world.state.time + 16;
        intent_req.sign(&SigningKey::from_bytes(&[90; 32])).unwrap();
        let wire_bytes = intent_req.encode().unwrap();

        let dir = TempDirGuard(std::env::temp_dir().join(format!(
            "o7-cutover-s1-{}-{}",
            std::process::id(),
            s1_world.state.time
        )));
        std::fs::create_dir_all(&dir.0).unwrap();
        let lock = LocalFlockSequencer::acquire(&dir.0).unwrap();
        let fence = || WalFence::Local(&lock);
        let wal = dir.0.join("wal");
        let world_scope = WalScope::new(
            &s1_world.chain_resource_manifest.world_id,
            s1_world
                .chain_resource_manifest
                .genesis_ref
                .as_deref()
                .unwrap(),
        )
        .unwrap();

        let memory = MemoryBudget::new(1 << 30, 0).unwrap();
        let p = pages(&memory);
        let mut storage = TestStageS1Storage(p.clone());
        let assets = VerifiedAssetScope::create_new(
            LocalCasStore::new(dir.0.join("cas")),
            &memory,
            intent_req.world_id,
        )
        .unwrap();
        let mut roots =
            RootSetV1::empty(s1_world.chain_resource_manifest.world_id.clone(), [9; 32]).unwrap();
        roots.simulation_tick = s1_world.state.time;

        let bootstrap_bound = || {
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 8_000_000, || false).unwrap();
            let mut owner = bootstrap_with_roots(s1_world.clone(), &p, &roots)
                .bootstrap_effects(&mut p.clone(), &mut ctx)
                .ok()
                .unwrap();
            let binding = fx.mint_binding_at(owner.memory_budget(), 1, 1);
            owner.set_active_rule_binding(binding).unwrap();
            owner
        };

        let mut runtime = bootstrap_bound();
        let cancelled = AtomicBool::new(false);
        let profile = || FactoryProfile {
            transaction: limits(),
            original: StageS1OriginalLimits {
                payload_bytes: 2 << 20,
                metadata_bytes: 1 << 20,
                event_bytes: 1 << 20,
            },
            maximum_owned: 8 << 20,
            executable: WorkerExecutableV1::SealedFd(worker_file),
            worker: WorkerLimitsV1 {
                address_space_bytes: 512 << 20,
                max_request_bytes: 8 << 20,
                max_output_bytes: 8 << 20,
                wall_time_ms: 10_000,
            },
            cancelled: &cancelled,
        };

        let mut writer =
            AnchoredWriter::create_genesis(&wal, world_scope, [0; 32], fence()).unwrap();
        let mut dedup_binding = writer
            .qualify_intent_append(fence(), |_, _| Ok(()))
            .unwrap()
            .tip()
            .dedup_binding();
        let mut table = DedupTable::new_paid(&memory).unwrap();

        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 16_000_000, || false).unwrap();
        let receipts = runtime
            .prepare_stage_s1_batch(
                FactoryParent {
                    append: writer
                        .qualify_intent_append(fence(), |_, _| Ok(()))
                        .unwrap(),
                    fence: fence(),
                    binding: &mut dedup_binding,
                    table: &mut table,
                },
                FactoryInput {
                    authority: &[],
                    wires: &[wire_bytes.as_slice()],
                    assets: &assets,
                },
                profile(),
                &mut storage,
                &mut ctx,
            )
            .expect("governed Stage S1 live batch must succeed");
        assert_eq!(receipts.len(), 1);
        assert_eq!(
            runtime.state().world.state.factories["factory-wear-s1"].durability_ppm,
            799_000
        );

        drop(writer);
        let mut rec_io = quota();
        let mut rec_ctx =
            ControlPageContext::new(&memory, &mut rec_io, work(), 16_000_000, || false).unwrap();
        let mut recovery_work = AnchorRecoveryWork {
            metadata_ops: 100_000,
            frames: 16,
            bytes: 32 << 20,
        };
        let recovered = bootstrap_bound()
            .recover_stage_s1_batches(
                FactoryGenesis {
                    directory: &wal,
                    scope: world_scope,
                    fence: fence(),
                    work: &mut recovery_work,
                },
                profile,
                &mut storage,
                &mut rec_ctx,
            )
            .expect("governed Stage S1 WAL cold recovery must match live commitments");
        assert_eq!(recovered.runtime.roots(), runtime.roots());
        assert_eq!(
            recovered.runtime.state().world.state.factories["factory-wear-s1"].durability_ppm,
            799_000
        );
    });
}

fn assert_factory_wear_cutover_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
