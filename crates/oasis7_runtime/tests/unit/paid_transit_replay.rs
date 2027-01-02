//! Private complete-Journal recovery. No Stage S1 operation, governance
//! binding or persisted SLA counter is inferred from these four originals.
use super::*;
use crate::world::paged_actions::tests::owner_world;
use crate::{
    ActionId, CausedBy, DomainEvent, Journal, MaterialLedgerId, PagedActionError,
    PagedCommandLimits, PagedReplayLimits, Snapshot, WorldError, WorldEvent, WorldEventBody,
};
use oasis7_formal_protocol::incremental_value::ValueNodeWriter;
use oasis7_proto::memory_budget::MemoryClass;
use oasis7_test_support::TestTempDir;
use std::path::{Path, PathBuf};

pub(super) struct Checkpoint {
    disk: TestTempDir,
    root: String,
}

pub(super) fn checkpoint(world: &World) -> Checkpoint {
    // Original events reconcile action IDs, not a saved queue containing
    // that same action. Capture the real prefix before submission.
    assert_eq!(world.state.time, 9);
    assert!(world.pending_actions.is_empty());
    let disk = TestTempDir::new("paid-transit-replay");
    world.snapshot().save_json(disk.join("base.json")).unwrap();
    world.journal.save_json(disk.join("prefix.json")).unwrap();
    Checkpoint {
        disk,
        root: world.current_state_root_hash().unwrap(),
    }
}

struct Recovery<'a> {
    disk: &'a Path,
    root: &'a str,
    cut: i32,
}

pub(super) fn check(base: Checkpoint, action: ActionId, events: &[WorldEvent], root: &str) {
    let disk = base.disk.path();
    let mut complete = Journal::load_json(disk.join("prefix.json")).unwrap();
    complete.events.extend_from_slice(events);
    complete.save_json(disk.join("complete.json")).unwrap();
    let input = Recovery {
        disk,
        root: &base.root,
        cut: 0,
    };
    let replayed = verify(&input, &complete, root);
    assert_eq!(replayed, action);
    cold_restarts(disk, &base.root, root, action);
}

fn verify(base: &Recovery<'_>, complete: &Journal, root: &str) -> ActionId {
    let disk = base.disk;
    let checkpoint = Snapshot::load_json(disk.join("base.json")).unwrap();
    let action = checkpoint.next_action_id;
    let events = &complete.events[checkpoint.journal_len..];
    assert_eq!(events.len(), 4);
    assert_eq!(events[0].caused_by, Some(CausedBy::Action(action)));
    assert!(events.iter().all(|e| e.time == 10));
    let read = || Journal::load_json(disk.join("complete.json")).unwrap();
    assert_eq!(&read(), complete);
    let mut changed = read();
    // Preserve identity, timestamp and conservation. Only the loss computed
    // from the last pending commitment can catch this on first replay.
    let last = changed.events.last_mut().unwrap();
    let WorldEventBody::Domain(DomainEvent::MaterialTransitCompleted {
        job_id: 30,
        received_amount,
        loss_amount,
        ..
    }) = &mut last.body
    else {
        panic!("missing final transit")
    };
    assert_eq!((*received_amount, *loss_amount), (767, 233));
    *received_amount -= 1;
    *loss_amount += 1;
    let snapshot = Snapshot::load_json(disk.join("base.json")).unwrap();
    let error = World::from_snapshot(snapshot, changed.clone())
        .expect_err("Hot accepted a wrong terminal loss");
    assert!(matches!(
        error,
        WorldError::ResourceBalanceInvalid { reason }
            if reason.contains("pending commitment: job_id=30")
    ));
    let hot = World::from_snapshot(checkpoint, read()).unwrap();
    assert_ne!(base.root, root);
    assert_eq!(&hot.journal, complete);
    assert_eq!(hot.next_action_id, action + 1);
    assert_eq!(hot.next_event_id, events[3].id + 1);
    assert!(hot.pending_actions.is_empty());
    check_arrivals(&hot, root);
    let memory = MemoryBudget::new(512 << 20, 0).unwrap();
    for reject_first in [true, false] {
        recover(base, &memory, &hot, &changed, reject_first);
        assert_eq!(memory.used(), 0);
        assert_eq!(&read(), complete);
    }
    action
}

fn check_arrivals(world: &World, root: &str) {
    assert_eq!(world.current_state_root_hash().unwrap(), root);
    let state = &world.state;
    assert_eq!(state.time, 10);
    assert!(state.agents.contains_key("post-fifo"));
    assert_eq!(state.pending_material_transits.len(), 1);
    assert_eq!(state.pending_material_transits[&40].ready_at, 11);
    assert_eq!(state.settled_logistics_transit_ids.len(), 3);
    assert_eq!(state.completed_logistics_paths.len(), 3);
    assert_eq!(state.logistics_settlement_receipts.len(), 3);
    assert_eq!(state.industry_progress.completed_material_transits, 3);
    for (id, amount) in [(20, 0), (10, 99), (30, 767)] {
        assert!(state.settled_logistics_transit_ids.contains(&id));
        let path = &state.completed_logistics_paths[&format!("p-{id}")];
        assert_eq!(path.settled_amount, amount);
        let site = MaterialLedgerId::site(format!("s-{id}"));
        let credit = state
            .material_ledgers
            .get(&site)
            .and_then(|row| row.get("iron_ingot"))
            .copied()
            .unwrap_or(0);
        assert_eq!(credit, amount);
    }
}

fn recover(
    base: &Recovery<'_>,
    memory: &MemoryBudget,
    hot: &World,
    changed: &Journal,
    reject_first: bool,
) {
    let snapshot = Snapshot::load_json(base.disk.join("base.json")).unwrap();
    let prefix = Journal::load_json(base.disk.join("prefix.json")).unwrap();
    let restored = World::from_snapshot(snapshot, prefix).unwrap();
    assert_eq!(restored.current_state_root_hash().unwrap(), base.root);
    let (mut cold, pages) = bootstrap_paged_owner(restored, memory);
    let profile = PagedReplayLimits {
        maximum_event_encoded_bytes: 2 << 20,
        maximum_event_owned_bytes: 8 << 20,
        command: PagedCommandLimits {
            maximum_grant_owned_bytes: 8 << 20,
            maximum_effect_original_bytes: 2 << 20,
        },
    };
    // Failure consumes the candidate. Start over from disk, install the
    // real suffix twice, then challenge the now-retained prefix.
    for pass in 0..3 {
        let head = parent(cold.roots().clone());
        let fence = head.fence().unwrap();
        let tick = head.roots.simulation_tick;
        let mut tx = ExecutionTransaction::begin(head, [8; 32], &pages, memory, limits()).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(memory, &mut io, work(), 4_000_000, no_stop).unwrap();
        let mut sink = pages.clone();
        if reject_first || pass == 2 {
            let error = cold
                .prepare_replay(&mut tx, &mut sink, &mut ctx, changed, profile)
                .err()
                .expect("Paged accepted a changed journal");
            if reject_first {
                assert!(matches!(
                    error,
                    PagedActionError::World(WorldError::ResourceBalanceInvalid { reason })
                        if reason.contains("pending commitment: job_id=30")
                ));
            } else {
                assert!(matches!(
                    error,
                    PagedActionError::World(WorldError::JournalMismatch)
                ));
            }
            assert!(ctx.is_poisoned());
            let guard = tx.guard();
            assert!(tx.seal_with_binding(&guard, &fence, tick).is_err());
            return;
        }
        let original = Journal::load_json(base.disk.join("complete.json")).unwrap();
        let prepared = cold
            .prepare_replay(&mut tx, &mut sink, &mut ctx, &original, profile)
            .unwrap();
        assert_eq!(prepared.simulation_tick(), 10);
        let guard = tx.guard();
        let sealed = tx
            .seal_with_binding(&guard, &fence, prepared.simulation_tick())
            .unwrap();
        for node in &sealed.transition().new_nodes {
            sink.put_node(
                *blake3::hash(&node.bytes).as_bytes(),
                memory
                    .reserve(node.bytes.len(), MemoryClass::Ordinary)
                    .unwrap()
                    .retain(node.bytes.clone()),
            )
            .unwrap();
        }
        if pass == 0 && base.cut == BEFORE_INSTALL {
            std::process::exit(BEFORE_INSTALL);
        }
        cold = prepared
            .qualify(
                sealed.binding(),
                &sealed.transition().record.after,
                &mut ctx,
            )
            .unwrap()
            .install();
        let live = owner_world(&cold);
        assert_eq!(live.journal, hot.journal);
        assert_eq!(live.next_action_id, hot.next_action_id);
        assert_eq!(live.next_action_id_era, hot.next_action_id_era);
        assert_eq!(live.next_event_id, hot.next_event_id);
        assert_eq!(live.next_event_id_era, hot.next_event_id_era);
        check_arrivals(live, &hot.current_state_root_hash().unwrap());
        let indexed = cold.snapshot(&mut ctx, MAX_OWNED).unwrap();
        assert!(indexed.pending_actions.is_empty());
        assert_eq!(indexed.next_action_id, hot.next_action_id);
        assert_eq!(indexed.action_id_era, hot.next_action_id_era);
        if pass == 0 && base.cut == AFTER_INSTALL {
            std::process::exit(AFTER_INSTALL);
        }
    }
}

// The parent owns the only temporary directory. Child roots are comparison
// witnesses from the producer, never inputs to reconstruction or installation.
const CHILD: &str = "__oasis7_transit_cold_reader__";
const DISK: &str = "OASIS7_TEST_TRANSIT_REPLAY_DIR";
const STOP: &str = "OASIS7_TEST_TRANSIT_REPLAY_CUT";
const BEFORE: &str = "OASIS7_TEST_TRANSIT_PREFIX_ROOT";
const AFTER: &str = "OASIS7_TEST_TRANSIT_FRAME_ROOT";
const BEFORE_INSTALL: i32 = 75;
const AFTER_INSTALL: i32 = 76;

pub(super) fn cold_reader() -> bool {
    let args: Vec<_> = std::env::args_os().collect();
    if !args
        .windows(2)
        .any(|pair| pair[0] == "--skip" && pair[1] == CHILD)
    {
        return false;
    }
    let disk = PathBuf::from(std::env::var_os(DISK).unwrap());
    let cut = std::env::var(STOP).unwrap().parse::<i32>().unwrap();
    assert!(matches!(cut, 0 | BEFORE_INSTALL | AFTER_INSTALL));
    let before = std::env::var(BEFORE).unwrap();
    let after = std::env::var(AFTER).unwrap();
    let input = Recovery {
        disk: &disk,
        root: &before,
        cut,
    };
    let complete = Journal::load_json(disk.join("complete.json")).unwrap();
    let action = verify(&input, &complete, &after);
    assert_eq!(cut, 0);
    eprintln!("transit replay verified {before} {after} {action}");
    true
}

fn cold_restarts(disk: &Path, before: &str, after: &str, action: ActionId) {
    let current = std::thread::current();
    let name = current.name().expect("named exact-test thread");
    let paths = ["base.json", "prefix.json", "complete.json"];
    let read = || paths.map(|file| std::fs::read(disk.join(file)).unwrap());
    let originals = read();
    for cut in [BEFORE_INSTALL, AFTER_INSTALL, 0] {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                name,
                "--nocapture",
                "--test-threads=1",
                "--skip",
                CHILD,
            ])
            .env(DISK, disk)
            .env(STOP, cut.to_string())
            .env(BEFORE, before)
            .env(AFTER, after)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(output.status.code(), Some(cut), "{stdout}\n{stderr}");
        assert!(stdout.contains("running 1 test"), "{stdout}");
        if cut == 0 {
            let receipt = format!("transit replay verified {before} {after} {action}");
            assert!(stderr.lines().any(|line| line == receipt), "{stderr}");
        }
        assert_eq!(read(), originals);
    }
}
