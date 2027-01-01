//! #11605. Separate queues of original transfers and direct Emit actions.
//! Compare each against its own Hot prefix. No injected decisions.
use super::super::super::rule_plan::tests::{bootstrap_paged_owner, raw_worker};
use super::super::FactoryDepreciationRoute;
use super::TickFrame;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::paged_actions::{
    raw_command_worker_tests::{binary, install},
    tests::{limits, no_stop, parent, quota, work},
};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_executor::bounded_worker::enable_bounded_worker_observation_v1;
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::io::Write;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

// tier_full(slow): 10-action out-of-process debug Cranelift raw worker transfer drain exceeds 60s pr-fast ceiling; in-process Wasm parity and direct-emit worker drain remain in pr-fast
#[cfg(feature = "test_tier_full")]
#[test]
fn sealed_paged_transfer_matches_frozen_hot_fifo_through_last_result() {
    let start = Instant::now();
    let [(source, expected), _] = crate::tests::frozen_transfer_fifo();
    let hot = start.elapsed();
    let _ = writeln!(std::io::stderr(), "transfer original paired_hot={hot:?}");
    assert_paid_prefix(source, expected);
}

// Same paired Hot oracle, but a distinct queue, sealed worker and owner.
// Keep the two independent drains observable under the ordinary time limit.
#[test]
fn sealed_paged_direct_emit_matches_frozen_hot_fifo_through_last_result() {
    let start = Instant::now();
    let [_, (source, expected)] = crate::tests::frozen_transfer_fifo();
    let hot = start.elapsed();
    let _ = writeln!(std::io::stderr(), "transfer emit paired_hot={hot:?}");
    assert_paid_prefix(source, expected);
}

// tier_full(wasm_fixture): requires the materialized builtin M1 guest.
#[cfg(feature = "test_tier_full")]
#[test]
fn sealed_paged_transfer_matches_builtin_and_direct_hot_prefixes() {
    for (source, expected) in crate::tests::builtin_transfer_fifo() {
        assert_paid_prefix(source, expected);
    }
}

fn assert_paid_prefix(source: crate::World, expected: Vec<crate::WorldEvent>) {
    const MAX: usize = 8 << 20;
    // Replay just the ordinary prefix, not the Hot system tail. The M1
    // transfer fixture has no fee entries outside the recorded events.
    let start = Instant::now();
    let mut replay = source.clone();
    replay.state.time = expected[0].time;
    for event in &expected {
        replay
            .append_event(event.body.clone(), event.caused_by.clone())
            .unwrap();
    }
    let root = replay.current_state_root_hash().unwrap();
    let replay_time = start.elapsed();
    let install_start = Instant::now();
    let (file, len) = binary();
    let memory = MemoryBudget::new(len.checked_add(700 << 20).unwrap(), 0).unwrap();
    let installed = install(file, len, &memory);
    let install_time = install_start.elapsed();
    let setup = Instant::now();
    let baseline = memory.used();
    {
        let (owner, pages) = bootstrap_paged_owner(source, &memory);
        let before = owner.roots().clone();
        let retained = owner.state().world.current_state_root_hash().unwrap();
        {
            let mut sink = pages.clone();
            let mut io = quota();
            let cancel: Box<dyn FnMut() -> bool> = Box::new(no_stop);
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 1_000_000, cancel).unwrap();
            let mut tx = ExecutionTransaction::begin(
                parent(before.clone()),
                [8; 32],
                &pages,
                &memory,
                limits(),
            )
            .unwrap();
            let control =
                IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, MAX)
                    .unwrap();
            let stopped = AtomicBool::new(false);
            let mut worker = raw_worker(&installed.file, &stopped);
            worker.limits.max_request_bytes = MAX as u64;
            worker.limits.max_output_bytes = MAX as u64;
            worker.maximum_owned = MAX;
            let route = FactoryDepreciationRoute::WithModules(&mut worker);
            let phase = TickFrame::begin_before_fifo(&owner, &control, route, MAX)
                .unwrap_or_else(|_| panic!("private transfer prologue"));
            let setup_time = setup.elapsed();
            let observer = enable_bounded_worker_observation_v1();
            let begin = Instant::now();
            let result = phase.drain_native_fifo(&mut worker, MAX);
            let drain = begin.elapsed();
            let counts = observer.delta();
            drop(observer);
            // The ordinary harness captures successful test output. Record
            // stage costs even when the outer duration gate rejects the run.
            let _ = writeln!(
                std::io::stderr().lock(),
                "transfer stages replay={replay_time:?} install={install_time:?} setup={setup_time:?} drain={drain:?} worker={counts:?}"
            );
            let verify = Instant::now();
            let mut drained = result.unwrap_or_else(|failure| {
                use super::NativeBuildFifoFailure::*;
                use crate::world::capability_authorization_command_stage::{
                    event_route::EventRouteFailure as E, rule_phase::RulePhaseFailure as R,
                };
                match failure {
                    Control(err) => panic!("transfer FIFO control: {err:?}"),
                    Rule(R::Fatal(err)) => panic!("transfer FIFO rule: {err:?}"),
                    Rule(R::Vm(_)) => panic!("transfer FIFO rule VM"),
                    Rule(R::Business(_)) => panic!("transfer FIFO rule business"),
                    Event(E::Fatal(err)) => panic!("transfer FIFO event: {err:?}"),
                    Event(E::Vm(_)) => panic!("transfer FIFO event VM"),
                    Event(E::Business(_)) => panic!("transfer FIFO event business"),
                }
            });
            let frame = &mut drained.frame;
            let stage = frame.commands.stage.as_ref().unwrap();
            assert_eq!(stage.private_event_count(), expected.len());
            for (index, event) in expected.iter().enumerate() {
                let actual = stage
                    .clone_private_tick_event(frame.control, index, MAX)
                    .unwrap();
                assert_eq!(actual.value(), event, "private event {index}");
            }
            assert_eq!(&*frame.prefix_state_root(MAX).unwrap(), &root);
            let checked = verify.elapsed();
            let _ = writeln!(std::io::stderr(), "transfer verification={checked:?}");
        }
        assert_eq!(owner.roots(), &before);
        assert_eq!(
            owner.state().world.current_state_root_hash().unwrap(),
            retained
        );
    }
    assert_eq!(memory.used(), baseline);
    drop(installed);
    assert_eq!(memory.used(), 0);
}
