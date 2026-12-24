use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::*;

struct PermanentlyBlockingObserver {
    entered: mpsc::Sender<()>,
    release: mpsc::Receiver<()>,
}

impl NodeConsensusProgressObserver for PermanentlyBlockingObserver {
    fn observe_consensus_progress(
        &mut self,
        _snapshot: &NodeConsensusSnapshot,
        _observed_at_ms: i64,
    ) -> Result<(), NodeConsensusProgressObserverError> {
        let _ = self.entered.send(());
        let _ = self.release.recv();
        Ok(())
    }
}

#[test]
fn dropping_dispatcher_never_joins_a_blocked_observer() {
    let state = Arc::new(Mutex::new(RuntimeState::default()));
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let dispatcher = ConsensusProgressObserverDispatcher::spawn(
        "blocked-shutdown",
        Arc::clone(&state),
        0,
        Box::new(PermanentlyBlockingObserver {
            entered: entered_tx,
            release: release_rx,
        }),
    )
    .expect("spawn observer dispatcher");
    dispatcher
        .submitter()
        .submit(NodeConsensusSnapshot::default(), 1);
    entered_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("observer entered blocking call");

    let started = Instant::now();
    drop(dispatcher);
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "dispatcher drop waited for a blocked observer"
    );
    let _ = release_tx.send(());
}

#[test]
fn submit_waits_for_queue_bookkeeping_instead_of_losing_a_snapshot() {
    let state = Arc::new(Mutex::new(RuntimeState::default()));
    let (entered_tx, entered_rx) = mpsc::channel();
    let (_release_tx, release_rx) = mpsc::channel();
    let dispatcher = ConsensusProgressObserverDispatcher::spawn(
        "queue-lock-contention",
        Arc::clone(&state),
        0,
        Box::new(PermanentlyBlockingObserver {
            entered: entered_tx,
            release: release_rx,
        }),
    )
    .expect("spawn observer dispatcher");
    let submitter = dispatcher.submitter();
    let (started_tx, started_rx) = mpsc::channel();
    let (submitted_tx, submitted_rx) = mpsc::channel();
    let queue_guard = dispatcher.queue.0.lock().expect("lock observer queue");
    let submit_thread = thread::spawn(move || {
        started_tx.send(()).expect("signal submit start");
        submitter.submit(NodeConsensusSnapshot::default(), 1);
        submitted_tx.send(()).expect("signal submit completion");
    });

    started_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("submit thread started");
    assert!(
        submitted_rx
            .recv_timeout(Duration::from_millis(50))
            .is_err(),
        "submit unexpectedly bypassed queue bookkeeping while the queue lock was held"
    );
    drop(queue_guard);
    submitted_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("submit completed after queue lock release");
    entered_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("observer received the snapshot after queue lock release");
    submit_thread.join().expect("join submit thread");
    drop(dispatcher);
}

#[test]
fn revoked_durable_mutation_cannot_enter_final_commit() {
    let root = std::env::temp_dir().join(format!(
        "oasis7-revoked-observer-publication-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("create revoked publication fixture");
    let staged = root.join("state.tmp");
    let target = root.join("state.json");
    fs::write(&staged, b"stale").expect("write staged stale publication");
    fs::write(&target, b"current").expect("write current publication");
    let state = Arc::new(ObserverLifecycleAuthorityState {
        active_generation: AtomicU64::new(0),
        commit_lock: Mutex::new(()),
        before_final_generation_check_hook: Mutex::new(None),
        before_native_replace_hook: Mutex::new(None),
    });
    let authority = ObserverLifecycleAuthority {
        state: Arc::clone(&state),
        generation: 0,
    };
    let mutation = authority
        .acquire_durable_mutation()
        .expect("active generation starts durable work");

    state.active_generation.store(1, Ordering::SeqCst);
    let error = mutation
        .publish_staged_file(&staged, &target)
        .expect_err("revoked generation must not publish staged state");
    assert_eq!(error.code(), "observer_lifecycle_revoked");
    assert_eq!(
        fs::read(&target).expect("read current publication"),
        b"current",
        "a generation revoked during temporary-file work reached final commit"
    );
    fs::remove_dir_all(root).expect("remove revoked publication fixture");
}

#[test]
fn poisoned_publication_state_fails_closed_without_replacing_target() {
    let root = std::env::temp_dir().join(format!(
        "oasis7-poisoned-observer-publication-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("create poisoned publication fixture");
    let staged = root.join("state.tmp");
    let target = root.join("state.json");
    fs::write(&staged, b"replacement").expect("write staged replacement");
    fs::write(&target, b"last-good").expect("write last-good publication");
    let state = Arc::new(ObserverLifecycleAuthorityState {
        active_generation: AtomicU64::new(0),
        commit_lock: Mutex::new(()),
        before_final_generation_check_hook: Mutex::new(None),
        before_native_replace_hook: Mutex::new(None),
    });
    let poison_state = Arc::clone(&state);
    let _ = thread::spawn(move || {
        let _commit = poison_state
            .commit_lock
            .lock()
            .expect("lock publication state before poison");
        panic!("poison publication state");
    })
    .join();
    let authority = ObserverLifecycleAuthority {
        state,
        generation: 0,
    };
    let mutation = authority
        .acquire_durable_mutation()
        .expect("active generation starts durable work");

    let error = mutation
        .publish_staged_file(&staged, &target)
        .expect_err("poisoned publication state must fail closed");
    assert_eq!(error.code(), "observer_lifecycle_commit_poisoned");
    assert_eq!(
        fs::read(&target).expect("read last-good publication"),
        b"last-good",
        "poisoned publication state replaced the last-good target"
    );
    fs::remove_dir_all(root).expect("remove poisoned publication fixture");
}

#[test]
fn pending_queue_is_bounded_ordered_and_preserves_equal_head_checkpoints() {
    let cases = [
        (
            "coalesces_lagging_snapshots_to_the_latest",
            &[(2, false), (3, false), (4, false)][..],
            &[(2, false), (4, false)][..],
        ),
        (
            "keeps_an_equal_head_checkpoint_before_the_latest_lag",
            &[(2, false), (3, true), (4, false)][..],
            &[(3, true), (4, false)][..],
        ),
        (
            "never_reorders_a_new_equal_head_behind_a_queued_lag",
            &[(2, true), (3, false), (4, true)][..],
            &[(2, true), (4, true)][..],
        ),
    ];

    for (name, inputs, expected) in cases {
        let mut queue = ConsensusProgressObserverQueue::default();
        for (sequence, equal_head) in inputs {
            let committed_height: u64 = *sequence;
            let network_committed_height = if *equal_head {
                committed_height
            } else {
                committed_height.saturating_sub(1)
            };
            queue.enqueue(PendingConsensusProgress {
                sequence: *sequence,
                snapshot: NodeConsensusSnapshot {
                    committed_height,
                    network_committed_height,
                    ..NodeConsensusSnapshot::default()
                },
                observed_at_ms: *sequence as i64,
            });

            assert!(
                queue.pending.len() <= CONSENSUS_PROGRESS_OBSERVER_PENDING_LIMIT,
                "{name}: queue exceeded its fixed pending bound"
            );
            assert!(
                queue
                    .pending
                    .iter()
                    .zip(queue.pending.iter().skip(1))
                    .all(|(earlier, later)| earlier.sequence < later.sequence),
                "{name}: queue reordered retained snapshots"
            );
        }

        let retained = queue
            .pending
            .iter()
            .map(|pending| {
                (
                    pending.sequence,
                    pending.snapshot.committed_height == pending.snapshot.network_committed_height,
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(retained, expected, "{name}: unexpected retained snapshots");
    }
}
