use super::super::super::factory_depreciation::native_build_fifo::{
    NativeBuildFifoFailure,
    queue::{QueueFailure, QueueInput},
};
use super::intent_session_recheck::with_writer;
use super::*;
use crate::world::{
    capability_authorization_command_stage::{IndexedCommandControl, RawCommandWorker},
    paged_actions::tests::{bootstrap_with_roots, limits, pages, parent, quota, work},
    stage_s1_paid_gameplay::{factory_action, tests::funded_smelter},
};
use oasis7_cas::{LocalCasStore, verified_retention::VerifiedAssetScope};
use oasis7_formal_protocol::incremental_execution::{
    ExecutionError, ExecutionTransaction, RootSetV1,
};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_world_state::control_page_cbor::{indexed_action_count, read_action_owner_metadata};
use std::{path::Path, sync::atomic::AtomicBool};

#[derive(Clone, Copy, Debug)]
enum Scenario {
    Mixed,
    DuplicateSite,
    NoCapacity,
    Unrelated,
    ExpiredOnly,
    ActiveModule,
    ActiveInstance,
}

#[test]
fn signed_private_fifo_assigns_only_fresh_ids_and_binds_actual_event_ranges() {
    exercise(Scenario::Mixed);
}

#[test]
fn private_queue_never_evicts_or_returns_partial_results() {
    for scenario in [
        Scenario::DuplicateSite,
        Scenario::NoCapacity,
        Scenario::Unrelated,
        Scenario::ExpiredOnly,
        Scenario::ActiveModule,
        Scenario::ActiveInstance,
    ] {
        exercise(scenario);
    }
}

fn exercise(scenario: Scenario) {
    let (mut world, original) = funded_smelter();
    if matches!(scenario, Scenario::ActiveModule) {
        world
            .module_registry
            .active
            .insert("subscriber".into(), "1".into());
    }
    if matches!(scenario, Scenario::ActiveInstance) {
        assert!(world.module_registry.active.is_empty());
        world.state.module_instances.insert(
            "i".into(),
            oasis7_world_state::state::ModuleInstanceState {
                instance_id: "i".into(),
                module_id: "subscriber".into(),
                module_version: "1".into(),
                wasm_hash: "hash".into(),
                owner_agent_id: original.action.target_agent_id.clone(),
                install_target: oasis7_agent_api::world_action::ModuleInstallTarget::SelfAgent,
                active: true,
                installed_at: 0,
            },
        );
    }
    let register = world
        .capability_revocation_state
        .session_delegations
        .row(original.actor_id)
        .unwrap()
        .certificate_bytes
        .clone();
    let wire = |seq, expiry| {
        let mut request = original.clone();
        request.client_seq = seq;
        request.max_tick_expiry = expiry;
        request.sign(&SigningKey::from_bytes(&[90; 32])).unwrap();
        request.encode().unwrap()
    };
    let middle = if matches!(scenario, Scenario::ExpiredOnly) {
        1
    } else {
        2
    };
    let last = if matches!(scenario, Scenario::DuplicateSite | Scenario::NoCapacity) {
        2
    } else {
        1
    };
    let encoded = [wire(1, 1), wire(2, middle), wire(3, last)];
    let wires = encoded.each_ref().map(Vec::as_slice);
    if matches!(scenario, Scenario::Unrelated) {
        world.submit_action(factory_action(&original).unwrap());
    }
    if matches!(scenario, Scenario::NoCapacity) {
        world.runtime_memory_limits.max_pending_actions = 1;
    }
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = pages(&memory);
    let mut roots =
        RootSetV1::empty(world.chain_resource_manifest.world_id.clone(), [9; 32]).unwrap();
    roots.height = 1;
    roots.simulation_tick = world.state.time;
    let owner = bootstrap_with_roots(world.clone(), &pages, &roots);
    let mut sink = pages.clone();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let owner = owner.bootstrap_effects(&mut sink, &mut ctx).ok().unwrap();
    let before = owner.roots().clone();
    let directory =
        std::env::temp_dir().join(format!("o7-queue-{}-{scenario:?}", std::process::id()));
    let scope =
        VerifiedAssetScope::create_new(LocalCasStore::new(&directory), &memory, original.world_id)
            .unwrap();
    with_writer(&world, Some(&register), |writer| {
        let mut io = quota();
        let cancelled: Box<dyn FnMut() -> bool> = Box::new(|| false);
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, cancelled).unwrap();
        let mut tx =
            ExecutionTransaction::begin(parent(before.clone()), [8; 32], &pages, &memory, limits())
                .unwrap();
        let control =
            IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 8 << 20)
                .unwrap();
        let stop = AtomicBool::new(false);
        let mut worker = RawCommandWorker {
            executable: WorkerExecutableV1::FixturePath(Path::new("no-build-rule-module")),
            limits: WorkerLimitsV1 {
                address_space_bytes: LIMIT as u64,
                max_request_bytes: LIMIT as u64,
                max_output_bytes: LIMIT as u64,
                wall_time_ms: 1000,
            },
            cancelled: &stop,
            maximum_owned: LIMIT,
        };
        let result = TickFrame::execute_stage_s1_fifo(
            &owner,
            &control,
            QueueInput {
                writer,
                authority: &[],
                wires: &wires,
                assets: &scope,
            },
            &mut worker,
            8 << 20,
        );
        if !matches!(scenario, Scenario::Mixed) {
            assert!(result.is_err(), "{scenario:?}");
            if matches!(scenario, Scenario::ActiveInstance | Scenario::ActiveModule) {
                assert!(matches!(
                    result,
                    Err(QueueFailure::Execution(NativeBuildFifoFailure::Control(
                        PagedActionError::Unsupported("Stage S1 FIFO module replay")
                    )))
                ));
            }
            control.with_io(|tx, _, _, ctx| {
                assert!(ctx.is_poisoned());
                assert!(matches!(
                    tx.is_staged_branch_v1(),
                    Err(ExecutionError::Aborted)
                ));
            });
            return;
        }
        let mut done = result.unwrap_or_else(|_| panic!("mixed Stage S1 queue"));
        control.with_io(|tx, source, _, ctx| {
            assert_eq!(indexed_action_count(tx, source, ctx).unwrap(), 0);
            assert_eq!(
                read_action_owner_metadata(tx, source, ctx).unwrap(),
                done.allocator
            );
        });
        assert_eq!(done.allocator.next_id, world.next_action_id + 1);
        assert_eq!(
            done.allocator.evicted,
            world.runtime_backpressure_stats.pending_actions_evicted
        );
        let mut oracle_io = quota();
        let mut oracle_ctx =
            ControlPageContext::new(&memory, &mut oracle_io, work(), 1_000_000, || false).unwrap();
        let expected = Box::new(world.clone())
            .prepare_stage_s1_paid_group(&wires, 2, done.batch.lease.as_ref(), &mut oracle_ctx)
            .unwrap();
        let frame = &mut done.drained.frame;
        let ops = frame.stage_s1_business_operations(&done.batch).unwrap();
        assert_eq!(ops.len(), 3);
        for (actual, reference) in ops.iter().zip(expected.operations()) {
            assert_eq!(actual.original, reference.original);
            assert_eq!(actual.spend, reference.spend);
            assert_eq!(actual.digest, reference.digest);
            assert_eq!(
                (actual.event_start, actual.event_end),
                (reference.event_start, reference.event_end)
            );
            let (StageS1OriginalReceipt::Intent(a), StageS1OriginalReceipt::Intent(b)) =
                (&actual.receipt, &reference.receipt)
            else {
                panic!("intent")
            };
            assert_eq!(a, b);
        }
        let spend = ops[1].spend;
        assert!(spend > 0);
        assert_eq!(
            frame
                .with_stage_s1_session_authority(2, original.actor_id, |v| Ok(v
                    .unwrap()
                    .cumulative_quota_spend))
                .unwrap(),
            spend
        );
    });
    assert_eq!(owner.roots(), &before);
    assert_eq!(owner.state().world.state, world.state);
    assert_eq!(owner.state().world.journal, world.journal);
    assert_eq!(owner.state().world.next_action_id, world.next_action_id);
    drop(scope);
    std::fs::remove_dir_all(directory).unwrap();
}
