use super::*;
use crate::world::{
    World,
    cognition_expiry::{
        continuation_writes::tests::{genesis, keys, read_work, record_limits, write_work},
        originals::read_typed_originals,
        paid::tests::{policy, row},
        scheduler_writes::tests::world as mixed_world,
    },
    paged_actions::tests::{limits, pages, parent, quota, work},
};
use oasis7_formal_protocol::{
    incremental_execution::{
        ExecutionError, ExecutionFactKindV1, ExecutionFactRefV1, ExecutionTransaction,
        TransactionLimits,
    },
    incremental_state::StateScanBudget,
};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_incremental::{
    incremental_cognition_family::qualify_cognition_current_state_v1,
    incremental_cognition_json_overlay::{
        CognitionJsonPointWorkV1, CognitionTickOriginalsRequestV1, read_cognition_tick_originals_v1,
    },
    incremental_field_read::WorldFieldReadContextV1,
    incremental_json_records::{JsonChangeWorkV1, JsonScalarPathReadWorkV1},
};
use serde_json::json;

fn image_work() -> CognitionJsonPointWorkV1 {
    CognitionJsonPointWorkV1 {
        point: write_work(),
        changed: JsonChangeWorkV1 {
            json: read_work(),
            paths_remaining: 65_536,
            max_pending_pairs: 64,
        },
    }
}

fn original_work() -> JsonScalarPathReadWorkV1 {
    JsonScalarPathReadWorkV1 {
        cells_remaining: 8192,
        json_nodes_remaining: 256,
        max_depth: 16,
    }
}

fn unchanged_scheduler() -> World {
    let mut world = World::new()
        .try_with_cognition_scheduler(policy(), 1)
        .unwrap();
    world.cognition["continuations"] = json!([row("due", "already-deactivated", Some(1))]);
    world
}

#[test]
fn paid_expiry_pair_matches_native_and_cannot_seal_a_partial_prefix() {
    run_paid_expiry_cases(&[(60, 2, 2, true), (61, 2, 1, true)]);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn paid_expiry_pair_rejects_forged_clock_and_stale_journal_guards() {
    run_paid_expiry_cases(&[(64, 2, 2, true), (65, 2, 2, true), (66, 2, 2, true)]);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn paid_expiry_pair_handles_pending_noop_and_saturated_tick_bounds() {
    run_paid_expiry_cases(&[(62, 1, 0, true), (67, u64::MAX, 2, true)]);
}

#[test]
fn paid_expiry_pair_updates_continuations_only_when_scheduler_is_unchanged() {
    run_paid_expiry_cases(&[(63, 2, 1, false)]);
}

fn shared_mixed_expiry_genesis() -> (
    MemoryBudget,
    crate::world::paged_actions::tests::Pages,
    World,
    RootSetV1,
) {
    static SHARED: std::sync::OnceLock<
        std::sync::Mutex<(
            MemoryBudget,
            crate::world::paged_actions::tests::Pages,
            World,
            RootSetV1,
        )>,
    > = std::sync::OnceLock::new();
    let guard = SHARED
        .get_or_init(|| {
            let memory = MemoryBudget::new(256 << 20, 0).unwrap();
            let shared_pages = pages(&memory);
            let world = mixed_world(false);
            let roots = genesis(&world.cognition, &shared_pages);
            std::sync::Mutex::new((memory, shared_pages, world, roots))
        })
        .lock()
        .expect("lock shared mixed expiry genesis");
    (
        guard.0.clone(),
        guard.1.clone(),
        guard.2.clone(),
        guard.3.clone(),
    )
}

fn run_paid_expiry_cases(cases: &[(u8, u64, usize, bool)]) {
    let need_mixed = cases.iter().any(|&(_, _, _, wake_changes)| wake_changes);
    let need_unchanged = cases.iter().any(|&(_, _, _, wake_changes)| !wake_changes);
    let (memory, pages, mixed, mixed_roots) = if need_mixed {
        let (memory, shared_pages, world, roots) = shared_mixed_expiry_genesis();
        (memory, shared_pages, Some(world), Some(roots))
    } else {
        let memory = MemoryBudget::new(128 << 20, 0).unwrap();
        let local_pages = pages(&memory);
        (memory, local_pages, None, None)
    };
    let unchanged = need_unchanged.then(unchanged_scheduler);
    let unchanged_roots = unchanged
        .as_ref()
        .map(|world| genesis(&world.cognition, &pages));

    // RootSets with different authentic prior clocks still need independent
    // Current qualifications, even when their actual raw field trees match.
    let qualify = |base: &World, mut roots: RootSetV1, tick: u64| {
        roots.simulation_tick = if tick == u64::MAX { u64::MAX } else { tick - 1 };
        let mut io = quota();
        let mut read_keys = keys();
        let family = qualify_cognition_current_state_v1(
            &roots,
            &mut WorldFieldReadContextV1 {
                root: &roots.state[0],
                state: &pages,
                values: ValueReadContext {
                    source: &pages,
                    memory: &memory,
                    class: MemoryClass::Ordinary,
                    io: &mut io,
                },
                key_work: &mut read_keys,
                semantic_bytes: 4096,
                record_bytes: 128 << 10,
                take_state_error: || None,
                cancelled: || false,
            },
            &mut StateScanBudget {
                nodes_remaining: 100_000,
                read_bytes_remaining: 64 << 20,
                leaves_remaining: 1000,
            },
            &mut read_work(),
            &mut 1000,
        )
        .unwrap();
        let mut expected = base.clone();
        expected
            .expire_cognition_continuations_at_tick(tick)
            .unwrap();
        (expected, roots, io, read_keys, family)
    };
    let mixed_due = cases
        .iter()
        .any(|&(_, tick, _, wake_changes)| wake_changes && tick != 1 && tick != u64::MAX)
        .then(|| {
            qualify(
                mixed.as_ref().unwrap(),
                mixed_roots.as_ref().unwrap().clone(),
                2,
            )
        });
    let mixed_pending = cases
        .iter()
        .any(|&(_, tick, _, wake_changes)| wake_changes && tick == 1)
        .then(|| {
            qualify(
                mixed.as_ref().unwrap(),
                mixed_roots.as_ref().unwrap().clone(),
                1,
            )
        });
    let mixed_saturated = cases
        .iter()
        .any(|&(_, tick, _, wake_changes)| wake_changes && tick == u64::MAX)
        .then(|| {
            qualify(
                mixed.as_ref().unwrap(),
                mixed_roots.as_ref().unwrap().clone(),
                u64::MAX,
            )
        });
    let unchanged_due = need_unchanged.then(|| {
        qualify(
            unchanged.as_ref().unwrap(),
            unchanged_roots.as_ref().unwrap().clone(),
            2,
        )
    });

    for &(case, tick, capacity, wake_changes) in cases {
        let (base, qualified) = match (wake_changes, tick) {
            (true, 1) => (mixed.as_ref().unwrap(), mixed_pending.as_ref().unwrap()),
            (true, u64::MAX) => (mixed.as_ref().unwrap(), mixed_saturated.as_ref().unwrap()),
            (true, _) => (mixed.as_ref().unwrap(), mixed_due.as_ref().unwrap()),
            (false, _) => (unchanged.as_ref().unwrap(), unchanged_due.as_ref().unwrap()),
        };
        let (expected, roots, io, read_keys, family) = qualified;
        // Keep each independent overlay at the same remaining allowances as
        // its paid Current qualification left the original execution fixture.
        let mut io = io.clone();
        let mut read_keys = read_keys.clone();
        let parent = parent(roots.clone());
        let live = parent.fence().unwrap();
        let mut tx = ExecutionTransaction::begin(
            parent.clone(),
            [case; 32],
            &pages,
            &memory,
            TransactionLimits {
                max_writes: capacity,
                ..limits()
            },
        )
        .unwrap();
        let mut overlay = WorldFieldOverlayContextV1 {
            transaction: &mut tx,
            values: ValueReadContext {
                source: &pages,
                memory: &memory,
                class: MemoryClass::Ordinary,
                io: &mut io,
            },
            key_work: &mut read_keys,
            semantic_bytes: 4096,
            record_bytes: 128 << 10,
            take_state_error: || None,
            cancelled: || false,
        };
        let request = CognitionTickOriginalsRequestV1 {
            current: family,
            latest_scheduler: None,
            latest_continuations: None,
            scheduler_heap_bytes: 1 << 20,
            continuations_heap_bytes: 1 << 20,
        };
        let guard = overlay.transaction.guard();
        let raw = read_cognition_tick_originals_v1(
            request,
            &mut overlay,
            &mut read_work(),
            &guard,
            &live,
        )
        .unwrap();
        let mut control_io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut control_io, work(), 8192, || false).unwrap();
        let original = read_typed_originals(&raw, &mut ctx).unwrap().unwrap();
        let guard = overlay.transaction.guard();
        if case == 64 {
            let mut forged = roots.clone();
            forged.simulation_tick = tick;
            assert!(matches!(
                prepare_expiry_fields(
                    &original,
                    &forged,
                    overlay.transaction,
                    &live,
                    8 << 20,
                    &mut ctx,
                ),
                Err(PagedActionError::Invalid(
                    "tick cognition expiry clock parent"
                ))
            ));
            assert!(ctx.is_poisoned());
            assert!(matches!(
                overlay.transaction.validate_guard(&guard, &live),
                Err(ExecutionError::Aborted)
            ));
            continue;
        }
        let pair = prepare_expiry_fields(
            &original,
            roots,
            overlay.transaction,
            &live,
            8 << 20,
            &mut ctx,
        )
        .unwrap();
        if tick == 1 {
            assert!(pair.is_none());
            overlay.transaction.validate_guard(&guard, &live).unwrap();
            assert_eq!(expected.cognition, base.cognition);
            continue;
        }
        let prepared = pair.unwrap();
        assert_eq!(prepared.expiry.len(), if wake_changes { 4 } else { 1 });
        let result = contribute_expiry_fields(
            &prepared,
            &mut overlay,
            &mut MemberRecordWriteContext {
                sink: &mut pages.clone(),
                memory: &memory,
                io: &mut quota(),
                key_work: &mut keys(),
                limits: record_limits(),
                cancelled: || false,
            },
            &mut ExpiryFieldsWork {
                continuations: ContinuationRewriteWork {
                    original: original_work(),
                    write: image_work(),
                },
                scheduler: SchedulerExpiryWork {
                    original: original_work(),
                    write: image_work(),
                },
            },
            &guard,
            &live,
        );
        if capacity == 1 && wake_changes {
            assert!(matches!(
                result,
                Err(WorldFieldOverlayErrorV1::Execution(
                    ExecutionError::ResourceLimited("write-set entries")
                ))
            ));
            assert!(matches!(
                tx.seal(&guard, &live, tick),
                Err(ExecutionError::Aborted)
            ));
            continue;
        }
        let written = result.unwrap();
        assert_eq!(written.scheduler().is_some(), wake_changes);
        written
            .with_journal_source(
                overlay.transaction,
                &live,
                &mut ctx,
                |applied_tick, batch, _, _| {
                    assert_eq!(applied_tick, tick);
                    assert!(std::ptr::eq(batch, &prepared.expiry));
                    Ok(())
                },
            )
            .unwrap();
        let guard = overlay.transaction.guard();
        let verified = read_cognition_tick_originals_v1(
            CognitionTickOriginalsRequestV1 {
                current: family,
                latest_scheduler: written.scheduler(),
                latest_continuations: Some(written.continuations()),
                scheduler_heap_bytes: 1 << 20,
                continuations_heap_bytes: 1 << 20,
            },
            &mut overlay,
            &mut read_work(),
            &guard,
            &live,
        )
        .unwrap();
        assert_eq!(
            &**verified.scheduler().value(),
            &expected.cognition["scheduler_state"]
        );
        assert_eq!(
            &**verified.continuations().unwrap().value(),
            &expected.cognition["continuations"]
        );
        if case == 65 {
            let mut twin =
                ExecutionTransaction::begin(parent, [case; 32], &pages, &memory, limits()).unwrap();
            let twin_guard = twin.guard();
            assert!(matches!(
                written.with_journal_source(
                    &mut twin,
                    &live,
                    &mut ctx,
                    |_, _, _, _| -> Result<(), PagedActionError> {
                        panic!("twin never reaches Journal evidence")
                    }
                ),
                Err(PagedActionError::Execution(ExecutionError::StaleGuard))
            ));
            assert!(matches!(
                twin.validate_guard(&twin_guard, &live),
                Err(ExecutionError::Aborted)
            ));
            assert!(ctx.is_poisoned());
            overlay
                .transaction
                .validate_guard(&overlay.transaction.guard(), &live)
                .unwrap();
        }
        if case == 66 {
            overlay
                .transaction
                .append_fact(ExecutionFactRefV1 {
                    kind: ExecutionFactKindV1::Event,
                    id: [99; 32],
                })
                .unwrap();
            assert!(matches!(
                written.with_journal_source(
                    overlay.transaction,
                    &live,
                    &mut ctx,
                    |_, _, _, _| -> Result<(), PagedActionError> {
                        panic!("stale batch never reaches Journal evidence")
                    }
                ),
                Err(PagedActionError::Execution(ExecutionError::StaleGuard))
            ));
            assert!(ctx.is_poisoned());
            assert!(matches!(
                overlay
                    .transaction
                    .validate_guard(&overlay.transaction.guard(), &live),
                Err(ExecutionError::Aborted)
            ));
        }
    }
}
