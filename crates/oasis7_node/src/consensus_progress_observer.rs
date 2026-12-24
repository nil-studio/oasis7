use std::collections::VecDeque;
use std::error::Error;
use std::fmt;
use std::fs::{self, File};
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, TryLockError, Weak};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::node_runtime_core::RuntimeState;
use crate::{NodeConsensusSnapshot, NodeError};

pub use oasis7_node_replication::NodeConsensusProgressObserverError;

pub trait NodeConsensusProgressObserver: Send {
    fn observe_consensus_progress(
        &mut self,
        snapshot: &NodeConsensusSnapshot,
        observed_at_ms: i64,
    ) -> Result<(), NodeConsensusProgressObserverError>;

    fn recreate_for_restart(&self) -> Option<Box<dyn NodeConsensusProgressObserver>> {
        None
    }

    /// Bind the generation-scoped authority used to fence durable observer work.
    /// Observers without durable side effects may ignore it.
    fn bind_lifecycle_authority(&mut self, _authority: ObserverLifecycleAuthority) {}

    fn take_restart_handoff(&mut self) -> Option<ObserverRestartHandoff> {
        None
    }
}

#[derive(Clone)]
pub struct ObserverLifecycleAuthority {
    state: Arc<ObserverLifecycleAuthorityState>,
    generation: u64,
}

struct ObserverLifecycleAuthorityState {
    active_generation: AtomicU64,
    commit_lock: Mutex<()>,
    #[cfg(any(test, feature = "test-hooks"))]
    before_final_generation_check_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    #[cfg(any(test, feature = "test-hooks"))]
    before_native_replace_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

pub struct ObserverLifecycleMutationGuard {
    authority: ObserverLifecycleAuthority,
}

#[derive(Debug)]
pub struct ObserverLifecyclePublicationError {
    code: &'static str,
    source: Option<io::Error>,
}

impl ObserverLifecyclePublicationError {
    pub fn code(&self) -> &'static str {
        self.code
    }

    fn new(code: &'static str) -> Self {
        Self { code, source: None }
    }

    fn io(code: &'static str, source: io::Error) -> Self {
        Self {
            code,
            source: Some(source),
        }
    }
}

impl fmt::Display for ObserverLifecyclePublicationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.code)
    }
}

impl Error for ObserverLifecyclePublicationError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.source
            .as_ref()
            .map(|source| source as &(dyn Error + 'static))
    }
}

impl ObserverLifecycleAuthority {
    /// Starts durable work only while this generation is still active.
    ///
    /// This deliberately does not hold the commit lock while callers write or fsync a temporary
    /// file. Restart must be able to revoke a stalled predecessor without waiting for that I/O.
    pub fn acquire_durable_mutation(&self) -> Option<ObserverLifecycleMutationGuard> {
        (self.state.active_generation.load(Ordering::SeqCst) == self.generation).then_some(
            ObserverLifecycleMutationGuard {
                authority: self.clone(),
            },
        )
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub fn set_before_final_generation_check_hook_for_test(
        &self,
        hook: Arc<dyn Fn() + Send + Sync>,
    ) {
        *self
            .state
            .before_final_generation_check_hook
            .lock()
            .expect("lock observer final generation check test hook") = Some(hook);
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub fn set_before_native_replace_hook_for_test(&self, hook: Arc<dyn Fn() + Send + Sync>) {
        *self
            .state
            .before_native_replace_hook
            .lock()
            .expect("lock observer native replace test hook") = Some(hook);
    }
}

impl ObserverLifecycleMutationGuard {
    /// Publishes `target` from a fully written and synced same-directory staging file.
    ///
    /// Callers cannot run arbitrary side effects after the authority check. The commit lock is
    /// non-blocking so a stalled publisher cannot make a successor wait; poisoned state fails
    /// closed. The only non-cancellable operation after the final generation check is the native
    /// same-directory replacement itself.
    pub fn publish_staged_file(
        &self,
        staged: &Path,
        target: &Path,
    ) -> Result<(), ObserverLifecyclePublicationError> {
        let Some(parent) = staged
            .parent()
            .filter(|parent| Some(*parent) == target.parent())
        else {
            return Err(ObserverLifecyclePublicationError::new(
                "observer_lifecycle_invalid_staging",
            ));
        };
        if staged == target {
            return Err(ObserverLifecyclePublicationError::new(
                "observer_lifecycle_invalid_staging",
            ));
        }
        let _commit_lock = match self.authority.state.commit_lock.try_lock() {
            Ok(lock) => lock,
            Err(TryLockError::WouldBlock) => {
                return Err(ObserverLifecyclePublicationError::new(
                    "observer_lifecycle_commit_busy",
                ));
            }
            Err(TryLockError::Poisoned(_)) => {
                return Err(ObserverLifecyclePublicationError::new(
                    "observer_lifecycle_commit_poisoned",
                ));
            }
        };
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(hook) = self
            .authority
            .state
            .before_final_generation_check_hook
            .lock()
            .expect("lock observer final generation check test hook")
            .take()
        {
            hook();
        }
        if self
            .authority
            .state
            .active_generation
            .load(Ordering::SeqCst)
            != self.authority.generation
        {
            return Err(ObserverLifecyclePublicationError::new(
                "observer_lifecycle_revoked",
            ));
        }
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(hook) = self
            .authority
            .state
            .before_native_replace_hook
            .lock()
            .expect("lock observer native replace test hook")
            .take()
        {
            hook();
        }
        platform_replace_staged_file(staged, target).map_err(|source| {
            ObserverLifecyclePublicationError::io("state_replace_failed", source)
        })?;
        sync_parent_dir(parent).map_err(|source| {
            ObserverLifecyclePublicationError::io("state_parent_fsync_failed", source)
        })
    }
}

#[cfg(windows)]
fn platform_replace_staged_file(staged: &Path, target: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };

    let source = staged
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let destination = target
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let flags = MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH;
    // SAFETY: both paths are owned, NUL-terminated UTF-16 buffers that remain alive for the
    // duration of the call.
    let replaced = unsafe { MoveFileExW(source.as_ptr(), destination.as_ptr(), flags) };
    if replaced == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn platform_replace_staged_file(staged: &Path, target: &Path) -> io::Result<()> {
    fs::rename(staged, target)
}

#[cfg(unix)]
fn sync_parent_dir(parent: &Path) -> io::Result<()> {
    File::open(parent)?.sync_all()
}

#[cfg(not(unix))]
fn sync_parent_dir(_parent: &Path) -> io::Result<()> {
    Ok(())
}

const CONSENSUS_PROGRESS_OBSERVER_BACKPRESSURE: &str =
    "consensus progress observer queue saturated";
const CONSENSUS_PROGRESS_OBSERVER_PENDING_LIMIT: usize = 2;
const CONSENSUS_PROGRESS_OBSERVER_COMMIT_BUSY: &str = "observer_lifecycle_commit_busy";
const CONSENSUS_PROGRESS_OBSERVER_RETRY_INITIAL_BACKOFF: Duration = Duration::from_millis(200);
const CONSENSUS_PROGRESS_OBSERVER_RETRY_MAX_BACKOFF: Duration = Duration::from_millis(400);

struct PendingConsensusProgress {
    sequence: u64,
    snapshot: NodeConsensusSnapshot,
    observed_at_ms: i64,
}

pub struct ObserverRestartHandoff {
    next_sequence: u64,
    pending: VecDeque<PendingConsensusProgress>,
    authority_state: Arc<ObserverLifecycleAuthorityState>,
}

struct RestartHandoffObserver {
    observer: Box<dyn NodeConsensusProgressObserver>,
    handoff: Option<ObserverRestartHandoff>,
}

impl NodeConsensusProgressObserver for RestartHandoffObserver {
    fn observe_consensus_progress(
        &mut self,
        snapshot: &NodeConsensusSnapshot,
        observed_at_ms: i64,
    ) -> Result<(), NodeConsensusProgressObserverError> {
        self.observer
            .observe_consensus_progress(snapshot, observed_at_ms)
    }

    fn recreate_for_restart(&self) -> Option<Box<dyn NodeConsensusProgressObserver>> {
        self.observer.recreate_for_restart()
    }

    fn bind_lifecycle_authority(&mut self, authority: ObserverLifecycleAuthority) {
        self.observer.bind_lifecycle_authority(authority);
    }

    fn take_restart_handoff(&mut self) -> Option<ObserverRestartHandoff> {
        self.handoff.take()
    }
}

#[derive(Default)]
struct ConsensusProgressObserverQueue {
    next_sequence: u64,
    revision: u64,
    pending: VecDeque<PendingConsensusProgress>,
    shutdown: bool,
}

impl ConsensusProgressObserverQueue {
    fn enqueue(&mut self, pending: PendingConsensusProgress) -> bool {
        self.revision = self.revision.saturating_add(1);
        if self.pending.len() < CONSENSUS_PROGRESS_OBSERVER_PENDING_LIMIT {
            self.pending.push_back(pending);
            return false;
        }

        let equal_head =
            pending.snapshot.committed_height == pending.snapshot.network_committed_height;
        if equal_head {
            if let Some(existing_equal_head) = self.pending.iter().position(|queued| {
                queued.snapshot.committed_height == queued.snapshot.network_committed_height
            }) {
                if existing_equal_head + 1 == self.pending.len() {
                    self.pending[existing_equal_head] = pending;
                } else if let Some(latest) = self.pending.back_mut() {
                    *latest = pending;
                }
            } else if let Some(latest) = self.pending.back_mut() {
                *latest = pending;
            }
            return true;
        }

        if let Some(equal_head) = self.pending.iter().position(|queued| {
            queued.snapshot.committed_height == queued.snapshot.network_committed_height
        }) {
            if equal_head == 0 {
                if let Some(latest) = self.pending.back_mut() {
                    *latest = pending;
                }
            } else {
                self.pending.pop_front();
                self.pending.push_back(pending);
            }
        } else if let Some(latest) = self.pending.back_mut() {
            *latest = pending;
        }
        true
    }
}

pub(super) struct ConsensusProgressObserverDispatcher {
    queue: Arc<(Mutex<ConsensusProgressObserverQueue>, Condvar)>,
    state: Weak<Mutex<RuntimeState>>,
    generation: u64,
    restart_observer: Option<Box<dyn NodeConsensusProgressObserver>>,
    authority: ObserverLifecycleAuthority,
    worker: Option<JoinHandle<()>>,
}

pub(super) struct ConsensusProgressObserverSpawnError {
    source: io::Error,
    observer: Box<dyn NodeConsensusProgressObserver>,
}

struct ConsensusProgressObserverWorkerSpawner {
    builder: thread::Builder,
    fail: bool,
}

impl ConsensusProgressObserverWorkerSpawner {
    fn spawn<F>(self, worker: F) -> io::Result<JoinHandle<()>>
    where
        F: FnOnce() + Send + 'static,
    {
        if self.fail {
            return Err(io::Error::other("injected observer worker spawn failure"));
        }
        self.builder.spawn(worker)
    }
}

impl fmt::Debug for ConsensusProgressObserverSpawnError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ConsensusProgressObserverSpawnError")
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

impl fmt::Display for ConsensusProgressObserverSpawnError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.source.fmt(formatter)
    }
}

impl ConsensusProgressObserverSpawnError {
    pub(super) fn into_observer(self) -> Box<dyn NodeConsensusProgressObserver> {
        self.observer
    }
}

#[derive(Clone)]
pub(super) struct ConsensusProgressObserverSubmitter {
    queue: Arc<(Mutex<ConsensusProgressObserverQueue>, Condvar)>,
    state: Weak<Mutex<RuntimeState>>,
    generation: u64,
}

impl ConsensusProgressObserverDispatcher {
    #[cfg(test)]
    pub(super) fn fail_spawn_for_test(
        node_id: &str,
        state: Arc<Mutex<RuntimeState>>,
        generation: u64,
        observer: Box<dyn NodeConsensusProgressObserver>,
    ) -> Result<Self, ConsensusProgressObserverSpawnError> {
        Self::spawn_inner(node_id, state, generation, observer, true)
    }

    pub(super) fn spawn(
        node_id: &str,
        state: Arc<Mutex<RuntimeState>>,
        generation: u64,
        observer: Box<dyn NodeConsensusProgressObserver>,
    ) -> Result<Self, ConsensusProgressObserverSpawnError> {
        Self::spawn_inner(node_id, state, generation, observer, false)
    }

    fn spawn_inner(
        node_id: &str,
        state: Arc<Mutex<RuntimeState>>,
        generation: u64,
        mut observer: Box<dyn NodeConsensusProgressObserver>,
        fail_worker_spawn: bool,
    ) -> Result<Self, ConsensusProgressObserverSpawnError> {
        let handoff = observer.take_restart_handoff();
        let authority_state = handoff.as_ref().map_or_else(
            || {
                Arc::new(ObserverLifecycleAuthorityState {
                    active_generation: AtomicU64::new(generation),
                    commit_lock: Mutex::new(()),
                    #[cfg(any(test, feature = "test-hooks"))]
                    before_final_generation_check_hook: Mutex::new(None),
                    #[cfg(any(test, feature = "test-hooks"))]
                    before_native_replace_hook: Mutex::new(None),
                })
            },
            |handoff| Arc::clone(&handoff.authority_state),
        );
        authority_state
            .active_generation
            .store(generation, Ordering::SeqCst);
        let authority = ObserverLifecycleAuthority {
            state: Arc::clone(&authority_state),
            generation,
        };
        observer.bind_lifecycle_authority(authority.clone());
        let restart_observer = observer.recreate_for_restart();
        // The dispatcher owns observer generation identity.  Publishing the new identity before
        // its worker starts fences a detached predecessor without requiring callers to infer or
        // synchronize observer lifecycle state themselves.
        lock_state_generation(&state, generation);
        let (next_sequence, pending) = handoff.map_or_else(
            || (0, VecDeque::new()),
            |handoff| (handoff.next_sequence, handoff.pending),
        );
        let queue = Arc::new((
            Mutex::new(ConsensusProgressObserverQueue {
                next_sequence,
                pending,
                ..ConsensusProgressObserverQueue::default()
            }),
            Condvar::new(),
        ));
        let worker_queue = Arc::clone(&queue);
        let worker_state = Arc::downgrade(&state);
        let observer_cell = Arc::new(Mutex::new(Some(observer)));
        let worker_observer = Arc::clone(&observer_cell);
        let worker = match (ConsensusProgressObserverWorkerSpawner {
            builder: thread::Builder::new().name(format!("aw-node-observer-{node_id}")),
            fail: fail_worker_spawn,
        })
        .spawn(move || {
            let mut observer = worker_observer
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take()
                .expect("observer worker owns configured observer");
            'worker: loop {
                let pending = {
                    let (queue_lock, signal) = &*worker_queue;
                    let mut queue = queue_lock
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    while queue.pending.is_empty() && !queue.shutdown {
                        queue = signal
                            .wait(queue)
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                    }
                    if queue.shutdown {
                        break;
                    }
                    queue
                        .pending
                        .pop_front()
                        .expect("pending observer snapshot")
                };

                let mut retry_attempt = 0_u32;
                loop {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        observer
                            .observe_consensus_progress(&pending.snapshot, pending.observed_at_ms)
                    }))
                    .unwrap_or_else(|_| {
                        Err(NodeConsensusProgressObserverError::new(
                            "consensus progress observer panicked",
                        ))
                    });
                    let commit_busy = result.as_ref().is_err_and(|error| {
                        error.code.as_deref() == Some(CONSENSUS_PROGRESS_OBSERVER_COMMIT_BUSY)
                    });
                    let current_is_equal_head = pending.snapshot.committed_height
                        == pending.snapshot.network_committed_height;
                    let (has_newer_snapshot, queued_equal_head) = {
                        let (queue_lock, _) = &*worker_queue;
                        let queue = queue_lock
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        if queue.shutdown {
                            break 'worker;
                        }
                        let has_newer_snapshot = queue
                            .pending
                            .back()
                            .is_some_and(|next| next.sequence > pending.sequence);
                        let queued_equal_head = queue.pending.iter().any(|next| {
                            next.snapshot.committed_height == next.snapshot.network_committed_height
                        });
                        (has_newer_snapshot, queued_equal_head)
                    };
                    let Some(current_state) = worker_state.upgrade() else {
                        break 'worker;
                    };
                    let mut current = current_state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if current.generation != generation {
                        break 'worker;
                    }
                    match result {
                        Ok(()) if !has_newer_snapshot => {
                            current.consensus_progress_observer_error = None;
                        }
                        Ok(()) => {}
                        Err(error) => {
                            current.consensus_progress_observer_error = Some(error);
                        }
                    }
                    drop(current);
                    let retry_commit_busy = should_retry_consensus_progress_observer_commit(
                        commit_busy,
                        current_is_equal_head,
                        has_newer_snapshot,
                        queued_equal_head,
                    );
                    if !retry_commit_busy {
                        break;
                    }
                    let backoff = consensus_progress_observer_retry_backoff(retry_attempt);
                    retry_attempt = retry_attempt.saturating_add(1);
                    if !wait_for_consensus_progress_observer_retry(&worker_queue, backoff) {
                        break 'worker;
                    }
                    let retry_still_required = {
                        let (queue_lock, _) = &*worker_queue;
                        let queue = queue_lock
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        if queue.shutdown {
                            break 'worker;
                        }
                        let has_newer_snapshot = queue
                            .pending
                            .back()
                            .is_some_and(|next| next.sequence > pending.sequence);
                        let queued_equal_head = queue.pending.iter().any(|next| {
                            next.snapshot.committed_height == next.snapshot.network_committed_height
                        });
                        should_retry_consensus_progress_observer_commit(
                            true,
                            current_is_equal_head,
                            has_newer_snapshot,
                            queued_equal_head,
                        )
                    };
                    if !retry_still_required {
                        break;
                    }
                }
            }
        }) {
            Ok(worker) => worker,
            Err(source) => {
                if authority_state.active_generation.load(Ordering::SeqCst) == generation {
                    authority_state
                        .active_generation
                        .store(u64::MAX, Ordering::SeqCst);
                }
                let observer = observer_cell
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .take()
                    .expect("failed thread spawn must retain configured observer");
                return Err(ConsensusProgressObserverSpawnError { source, observer });
            }
        };
        Ok(Self {
            queue,
            state: Arc::downgrade(&state),
            generation,
            restart_observer,
            authority,
            worker: Some(worker),
        })
    }

    pub(super) fn submitter(&self) -> ConsensusProgressObserverSubmitter {
        ConsensusProgressObserverSubmitter {
            queue: Arc::clone(&self.queue),
            state: Weak::clone(&self.state),
            generation: self.generation,
        }
    }

    pub(super) fn shutdown(&mut self) -> Option<Box<dyn NodeConsensusProgressObserver>> {
        let (queue_lock, signal) = &*self.queue;
        let mut queue = queue_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        queue.shutdown = true;
        queue.revision = queue.revision.saturating_add(1);
        let next_sequence = queue.next_sequence;
        let pending = std::mem::take(&mut queue.pending);
        drop(queue);
        if self
            .authority
            .state
            .active_generation
            .load(Ordering::SeqCst)
            == self.generation
        {
            self.authority
                .state
                .active_generation
                .store(u64::MAX, Ordering::SeqCst);
        }
        signal.notify_all();

        if self.worker.as_ref().is_some_and(JoinHandle::is_finished) {
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        } else {
            // External observer code can block forever; detaching keeps stop bounded.
            let _ = self.worker.take();
        }
        self.restart_observer.take().map(|observer| {
            Box::new(RestartHandoffObserver {
                observer,
                handoff: Some(ObserverRestartHandoff {
                    next_sequence,
                    pending,
                    authority_state: Arc::clone(&self.authority.state),
                }),
            }) as Box<dyn NodeConsensusProgressObserver>
        })
    }
}

fn consensus_progress_observer_retry_backoff(attempt: u32) -> Duration {
    let multiplier = 1_u32 << attempt.min(3);
    CONSENSUS_PROGRESS_OBSERVER_RETRY_INITIAL_BACKOFF
        .saturating_mul(multiplier)
        .min(CONSENSUS_PROGRESS_OBSERVER_RETRY_MAX_BACKOFF)
}

fn should_retry_consensus_progress_observer_commit(
    commit_busy: bool,
    current_is_equal_head: bool,
    has_newer_snapshot: bool,
    queued_equal_head: bool,
) -> bool {
    commit_busy && (!has_newer_snapshot || (current_is_equal_head && !queued_equal_head))
}

fn wait_for_consensus_progress_observer_retry(
    queue: &Arc<(Mutex<ConsensusProgressObserverQueue>, Condvar)>,
    backoff: Duration,
) -> bool {
    let (queue_lock, signal) = &**queue;
    let current = queue_lock
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let revision = current.revision;
    let (current, _) = signal
        .wait_timeout_while(current, backoff, |current| {
            !current.shutdown && current.revision == revision
        })
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    !current.shutdown
}

fn lock_state_generation(state: &Arc<Mutex<RuntimeState>>, generation: u64) {
    let mut current = state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    current.generation = generation;
}

impl ConsensusProgressObserverSubmitter {
    #[cfg(test)]
    pub(super) fn current_sequence_for_test(&self) -> u64 {
        let (queue_lock, _) = &*self.queue;
        queue_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .next_sequence
    }

    pub(super) fn submit(&self, snapshot: NodeConsensusSnapshot, observed_at_ms: i64) {
        let (queue_lock, signal) = &*self.queue;
        // This lock covers only bounded queue bookkeeping. Waiting for a concurrent worker
        // dequeue must not discard a semantic snapshot during startup; observer and state work
        // remain outside this critical section.
        let mut queue = queue_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if queue.shutdown {
            return;
        }
        queue.next_sequence = queue.next_sequence.saturating_add(1);
        let sequence = queue.next_sequence;
        let coalesced = queue.enqueue(PendingConsensusProgress {
            sequence,
            snapshot,
            observed_at_ms,
        });
        drop(queue);
        if coalesced {
            self.record_backpressure();
        }
        signal.notify_one();
    }

    fn record_backpressure(&self) {
        let Some(state) = self.state.upgrade() else {
            return;
        };
        let mut current = state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if current.generation != self.generation {
            return;
        }
        current.consensus_progress_observer_error =
            Some(NodeConsensusProgressObserverError::coded(
                "consensus_progress_observer_backpressure",
                CONSENSUS_PROGRESS_OBSERVER_BACKPRESSURE,
            ));
    }
}

impl Drop for ConsensusProgressObserverDispatcher {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

pub(super) fn publish_runtime_progress_snapshot(
    state: &Arc<Mutex<RuntimeState>>,
    observer: Option<&ConsensusProgressObserverSubmitter>,
    snapshot: NodeConsensusSnapshot,
    observed_at_ms: i64,
) -> Result<(), NodeError> {
    {
        let mut current = state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        current.consensus = snapshot.clone();
        current.last_tick_unix_ms = Some(observed_at_ms);
    }
    if let Some(observer) = observer {
        observer.submit(snapshot, observed_at_ms);
    }
    Ok(())
}

#[cfg(test)]
#[path = "consensus_progress_observer_tests.rs"]
mod tests;
