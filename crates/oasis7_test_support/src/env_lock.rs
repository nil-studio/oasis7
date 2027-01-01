use std::cell::RefCell;
use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard, OnceLock};

static PROCESS_ENV_MUTEX: OnceLock<Mutex<()>> = OnceLock::new();

struct ThreadEnvLockState {
    depth: usize,
    guard: Option<MutexGuard<'static, ()>>,
}

std::thread_local! {
    static HELD_ENV_LOCK: RefCell<ThreadEnvLockState> = const {
        RefCell::new(ThreadEnvLockState {
            depth: 0,
            guard: None,
        })
    };
}

/// Returns the process-wide [`Mutex`] used to serialize test mutations of process
/// environment variables across modules and crates within the same test binary.
#[must_use]
pub fn process_env_mutex() -> &'static Mutex<()> {
    PROCESS_ENV_MUTEX.get_or_init(|| Mutex::new(()))
}

/// Thread-reentrant RAII guard over [`process_env_mutex`].
///
/// Nested calls to [`env_lock`] on the same thread share a thread-local [`MutexGuard`]
/// and reference count without deadlocking, retaining mutex ownership until the last
/// active guard on the owning thread drops (even when dropped out of order). Poisoned
/// mutex state from an earlier test panic is cleared automatically so subsequent tests
/// do not cascade-fail.
#[derive(Debug)]
pub struct EnvLockGuard {
    _not_send: PhantomData<Rc<()>>,
}

impl Drop for EnvLockGuard {
    fn drop(&mut self) {
        let _ = HELD_ENV_LOCK.try_with(|cell| {
            let to_release = {
                let mut state = cell.borrow_mut();
                debug_assert!(state.depth > 0, "EnvLockGuard dropped at depth 0");
                state.depth = state.depth.saturating_sub(1);
                if state.depth == 0 {
                    state.guard.take()
                } else {
                    None
                }
            };
            drop(to_release);
        });
    }
}

/// Acquires the process-wide test environment lock reentrantly on the current thread.
#[must_use]
pub fn env_lock() -> EnvLockGuard {
    HELD_ENV_LOCK.with(|cell| {
        let need_acquire = cell.borrow().depth == 0;
        let acquired = if need_acquire {
            let mutex = process_env_mutex();
            Some(mutex.lock().unwrap_or_else(|poison| {
                mutex.clear_poison();
                poison.into_inner()
            }))
        } else {
            None
        };
        let mut state = cell.borrow_mut();
        if let Some(guard) = acquired {
            state.guard = Some(guard);
        }
        state.depth += 1;
    });
    EnvLockGuard {
        _not_send: PhantomData,
    }
}
